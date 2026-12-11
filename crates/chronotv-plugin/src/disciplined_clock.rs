// SPDX-License-Identifier: AGPL-3.0-or-later

//! The disciplined clock in OBS (AGENTS.md, "The frame grid"), always on, as
//! Parker decided (2026-12-09). libobs is shown a counter of ChronoTV's in
//! `QueryPerformanceCounter`'s place, steered once a frame until OBS renders
//! its frames on the frame grid, and stays there.
//! `chronotv_core::discipline` is that counter and what steers it; this
//! module puts the counter where libobs reads it, and steers it from OBS's
//! graphics thread.
//!
//! OBS has no API that paces its frames on a clock of a plugin's choosing.
//! Parker asked for one on OBS's ideas board, a genlock API for plugins
//! (2026-12-09), which would take this module's place:
//! <https://ideas.obsproject.com/posts/3447/genlock-api-for-plugins>.
//!
//! # Where the counter goes
//!
//! libobs reads `QueryPerformanceCounter` (QPC) only in
//! `libobs/util/platform-windows.c`: in `os_gettime_ns()`, and in the
//! functions that sleep until a time on that clock. So `obs.dll`'s import of
//! QPC is the clock of everything that paces itself through libobs: its
//! render loop, its audio thread, and every plugin that calls
//! `os_gettime_ns()`. The counter goes in that import's slot
//! (`chronotv_imports`). A module that reads QPC for itself, as Qt does, keeps
//! the raw counter.
//!
//! The counter shows the raw one until it's first steered, so putting it in
//! changes nothing by itself, whichever thread is reading the clock
//! meanwhile.
//!
//! # It stays for the life of the process
//!
//! Put back while OBS runs, QPC would step OBS's clock by all that the counter
//! had gained or lost on it, backward if it had gained, and libobs subtracts
//! readings as unsigned numbers. So the counter stays in the slot, and only
//! stops being steered as the plugin unloads: it runs on at QPC's rate, from
//! where it was. This module is kept loaded with it, pinned, or libobs would
//! call into a module that's gone.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use chronotv_core::discipline::{Discipline, Rate, Steered, Steering};
use chronotv_imports::Slot;
use windows_sys::Win32::Foundation::{HMODULE, TRUE};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW, GetModuleHandleW,
};
use windows_sys::core::BOOL;
use windows_sys::w;

use crate::{clock, diagnostics, obs, sys};

// The clock counts as locked once a frame is on the grid, within a line of its
// raster's active video of its alignment point (`obs::Video::line_ns()`), as
// the status bar's figure goes green: 11.122 us at 3840x1080 and 59.94 fps.
// It loses its lock when a frame falls more than twice that from it, so that a
// frame at the edge doesn't say so twice.

/// How many lines a frame has to fall from its alignment point for a locked
/// clock to count as having lost its lock.
const LOST_LINES: u64 = 2;

/// How often the log says how far off a clock that isn't locked is, in frames
/// steered.
const PROGRESS_FRAMES: u64 = 300;

/// `QueryPerformanceCounter()`'s type.
type Counter = unsafe extern "system" fn(*mut i64) -> BOOL;

/// The counter libobs is shown.
static STEERED: Steered = Steered::new();

/// The counter libobs read before: what was in the slot, QPC unless something
/// else had stood in for it already. Set before [`shown`] goes in the slot.
static RAW: OnceLock<Counter> = OnceLock::new();

/// Whether the tick callback that steers is registered.
static STEERING: AtomicBool = AtomicBool::new(false);

/// What the log is told of the steering: the graphics thread's, but for
/// [`stop`], on the UI thread, once the tick callback is gone.
#[derive(Default)]
struct Progress {
    /// Frames steered since the clock was turned on.
    frames: u64,
    /// Frames that weren't steered by, since the clocks couldn't be paired.
    unpaired: u64,
    locked: bool,
    /// The furthest a frame fell before and after its alignment point since
    /// the lock, in nanoseconds.
    locked_min_ns: i64,
    locked_max_ns: i64,
    last: Option<Steering>,
    /// The servo, and what it has learned, from the first frame steered.
    discipline: Option<Discipline>,
}

static PROGRESS: Mutex<Progress> = Mutex::new(Progress {
    frames: 0,
    unpaired: 0,
    locked: false,
    locked_min_ns: 0,
    locked_max_ns: 0,
    last: None,
    discipline: None,
});

/// The raw counter.
fn raw() -> i64 {
    let mut count = 0;

    if let Some(counter) = RAW.get() {
        // SAFETY: the function libobs called for QPC, with a local for it to
        // write.
        unsafe { counter(&mut count) };
    }
    count
}

/// What libobs calls for `QueryPerformanceCounter()`, from any thread, in its
/// loops that wait out the last of a sleep too.
///
/// An entry point that isn't under the diagnostics' crash filter: it reads
/// atomics and multiplies, and nothing in it can panic. It can fault only
/// where QPC itself would, on a pointer of the caller's that's bad.
unsafe extern "system" fn shown(count: *mut i64) -> BOOL {
    let value = STEERED.read(raw);

    // SAFETY: the caller's own `LARGE_INTEGER`, as QPC takes it.
    unsafe { count.write(value) };
    // QPC always succeeds, on Windows XP and later (Microsoft Learn).
    TRUE
}

/// Keeps this module loaded until the process ends, whatever unloads it, for
/// a function of its own in another module's import slot: here, and in
/// `socket_inheritance.rs`.
pub(crate) fn pin() -> bool {
    let mut module: HMODULE = ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS;

    // SAFETY: with that flag, the name is an address in the module meant, and
    // the handle is a local of the type the function writes.
    unsafe { GetModuleHandleExW(flags, (shown as Counter as usize) as *const u16, &mut module) != 0 }
}

/// Puts [`shown`] in the slot of libobs's import of QPC, once for the process.
fn install() -> Result<(), String> {
    if RAW.get().is_some() {
        return Ok(());
    }
    // SAFETY: the name is terminated. libobs is loaded: it's what loaded this
    // module.
    let libobs = unsafe { GetModuleHandleW(w!("obs.dll")) };
    if libobs.is_null() {
        return Err("obs.dll isn't loaded under that name".to_owned());
    }
    // SAFETY: libobs stays loaded for as long as this module runs.
    let slot = unsafe { Slot::find(libobs, c"QueryPerformanceCounter") }
        .ok_or("obs.dll doesn't import QueryPerformanceCounter by name")?;
    if !pin() {
        return Err("this module couldn't be kept loaded".to_owned());
    }

    // SAFETY: what the loader, or whatever stood in for QPC before, put in
    // the slot of an import with QPC's type; never null, in a loaded module.
    let before =
        unsafe { std::mem::transmute::<usize, Option<Counter>>(slot.get()) }.ok_or("the import's slot is empty")?;
    // Before the slot changes: shown() reads it from the first call.
    let _ = RAW.set(before);
    // SAFETY: shown() has QPC's type, and this module is pinned.
    unsafe { slot.replace(shown as Counter as usize) }
        .map_err(|error| format!("its slot couldn't be written: {error}"))?;
    Ok(())
}

fn ms(ns: i64) -> f64 {
    ns as f64 / 1e6
}

fn ppm_of(rate: Rate) -> f64 {
    rate.ppb() as f64 / 1e3
}

fn ppm(steering: Steering) -> f64 {
    ppm_of(steering.rate)
}

/// Tells the log when the clock locks and when it loses its lock, and now and
/// then how far off it is until it locks. `line_ns` is a line of the video's
/// active pixels.
fn note(progress: &mut Progress, steering: Steering, line_ns: u64) {
    let phase_ns = steering.phase_ns;

    progress.frames += 1;
    progress.last = Some(steering);
    if progress.locked {
        progress.locked_min_ns = progress.locked_min_ns.min(phase_ns);
        progress.locked_max_ns = progress.locked_max_ns.max(phase_ns);
        if phase_ns.unsigned_abs() > LOST_LINES * line_ns {
            progress.locked = false;
            obs::warning(&format!(
                "the disciplined clock lost its lock: a frame fell {:+.3} ms from its alignment point, after {} frames",
                ms(phase_ns),
                progress.frames
            ));
        }
    } else if phase_ns.unsigned_abs() <= line_ns {
        progress.locked = true;
        progress.locked_min_ns = phase_ns;
        progress.locked_max_ns = phase_ns;
        obs::info(&format!(
            "the disciplined clock locked: after {} frames, a frame fell {:+.3} ms from its alignment point, within a \
             line of {:.3} us, with OBS's clock run {:+.1} ppm against QPC",
            progress.frames,
            ms(phase_ns),
            line_ns as f64 / 1e3,
            ppm(steering)
        ));
    } else if progress.frames % PROGRESS_FRAMES == 1 {
        obs::info(&format!(
            "the disciplined clock is steering: after {} frames, a frame fell {:+.3} ms from its alignment point, and \
             OBS's clock runs {:+.1} ppm against QPC",
            progress.frames,
            ms(phase_ns),
            ppm(steering)
        ));
    }
}

/// Steers by the frame OBS is about to render.
fn tick() {
    // SAFETY: it takes no arguments, and returns the time of the frame being
    // rendered, on the clock libobs is shown: the frame's `cts`.
    let cts = unsafe { sys::obs_get_video_frame_time() };
    let Some(video) = obs::video() else {
        return;
    };
    let mut progress = obs::lock(&PROGRESS);

    // The pairing the stamps use, taken again for this frame: it follows the
    // counter libobs is shown, however that's steered. Without one, the rate
    // holds until the next frame.
    let Some(offset_ns) = clock::offset() else {
        progress.unpaired += 1;
        return;
    };
    let utc_ns = cts.cast_signed().wrapping_add(offset_ns);
    let steering = progress.discipline.get_or_insert_with(Discipline::new).frame(&STEERED, video.rate, utc_ns, raw);

    note(&mut progress, steering, video.line_ns());
}

/// libobs's tick callback, which it runs before any source ticks: an entry
/// point, on the graphics thread.
unsafe extern "C" fn on_tick(_param: *mut c_void, _seconds: f32) {
    diagnostics::guard((), tick);
}

/// Turns the disciplined clock on.
pub fn start() {
    if STEERING.load(Ordering::SeqCst) {
        return;
    }
    if let Err(why) = install() {
        obs::warning(&format!("the disciplined clock stays off: {why}"));
        return;
    }
    *obs::lock(&PROGRESS) = Progress::default();
    // SAFETY: the callback is removed, with the same null param, in stop().
    unsafe { sys::obs_add_tick_callback(Some(on_tick), ptr::null_mut()) };
    STEERING.store(true, Ordering::SeqCst);
    obs::info("the disciplined clock is on: it steers OBS's clock so that its frames fall on ST 2059-1's frame grid");
}

/// Stops steering. The counter stays where libobs reads it, at QPC's rate from
/// here on (see the module's docs).
pub fn stop() {
    if !STEERING.swap(false, Ordering::SeqCst) {
        return;
    }
    // libobs runs tick callbacks holding the mutex that removing one takes,
    // so none is running once this returns.
    //
    // SAFETY: the callback and param it was added with.
    unsafe { sys::obs_remove_tick_callback(Some(on_tick), ptr::null_mut()) };

    let mut progress = obs::lock(&PROGRESS);
    let mut discipline = progress.discipline.take().unwrap_or_default();
    // What the servo found OBS's clock had to run at against QPC.
    let integral = ppm_of(discipline.integral());

    discipline.stop(&STEERED, raw);
    let locked = if progress.locked {
        format!(
            "locked, its frames within {:+.3} to {:+.3} ms of their alignment points since",
            ms(progress.locked_min_ns),
            ms(progress.locked_max_ns)
        )
    } else {
        match progress.last {
            Some(last) => format!("not locked, its last frame {:+.3} ms from its alignment point", ms(last.phase_ns)),
            None => "not locked".to_owned(),
        }
    };

    obs::info(&format!(
        "the disciplined clock stopped steering after {} frames, and {} it couldn't pair the clocks for: {locked}; \
         its servo had OBS's clock run {integral:+.3} ppm against QPC",
        progress.frames, progress.unpaired
    ));
}
