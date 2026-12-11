// SPDX-License-Identifier: AGPL-3.0-or-later

//! The frame OBS renders, in its status bar (AGENTS.md, "The status bar"):
//! how far it falls from its alignment point on the frame grid, which the
//! disciplined clock steers to zero (`disciplined_clock.rs`), and its time,
//! in UTC, in the clock source's default format.
//!
//! A tick callback reads both for every frame, on OBS's graphics thread, from
//! the frame's `cts` and the pairing of clocks that the stamps use, as the
//! clock source does (`clock_source.rs`). The UI thread shows the latest: one
//! task for it is queued at a time, so a busy UI thread skips frames rather
//! than fall behind them.
//!
//! With them goes whether a receiver source is bypassed, which shows as
//! `RECEIVING BYPASS`, in bold purple, as Parker asked, for as long as one is
//! (`receiver_source::bypassed`): read with each frame, so that it shows from
//! when the status bar does, whenever the source was made.

use std::ffi::{CString, c_void};
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use chronotv_clock_format as clock_format;
use chronotv_core::grid;

use crate::{clock, diagnostics, obs, receiver_source, shell, sys};

/// A frame's figures, from the graphics thread to the UI thread.
struct Reading {
    genlock: CString,
    /// Within a line of its raster's active video of its alignment point
    /// (`obs::Video::line_ns()`).
    on_grid: bool,
    /// The genlock figure's tooltip, which says how long that line is.
    genlock_tooltip: CString,
    time: CString,
    /// Whether a receiver source is bypassed.
    bypassed: bool,
}

/// The latest frame's, until the UI thread takes them.
static LATEST: Mutex<Option<Reading>> = Mutex::new(None);

/// What the bypass's label shows, so that it's changed only when that does:
/// [`UNSET`] until it's first shown or hidden.
static BYPASS_LABEL: AtomicU8 = AtomicU8::new(UNSET);
const UNSET: u8 = 0;
const SHOWN: u8 = 1;
const HIDDEN: u8 = 2;

/// Whether a task that shows them is queued.
static QUEUED: AtomicBool = AtomicBool::new(false);

/// Whether the tick callback is registered.
static TICKING: AtomicBool = AtomicBool::new(false);

fn show_reading(reading: &Reading) {
    let level = if reading.on_grid { shell::CHRONOTV_STATUS_BAR_GOOD } else { shell::CHRONOTV_STATUS_BAR_BAD };

    // SAFETY: this is the UI thread, and the texts are terminated and live
    // through the calls, which copy them.
    unsafe {
        shell::chronotv_status_bar_set(
            shell::CHRONOTV_STATUS_BAR_GENLOCK,
            level,
            reading.genlock.as_ptr(),
            reading.genlock_tooltip.as_ptr(),
        );
        shell::chronotv_status_bar_set(
            shell::CHRONOTV_STATUS_BAR_TIME,
            shell::CHRONOTV_STATUS_BAR_PLAIN,
            reading.time.as_ptr(),
            obs::text_ptr(c"TimeStatus.Tooltip"),
        );
        let bypass = if reading.bypassed { SHOWN } else { HIDDEN };
        if BYPASS_LABEL.swap(bypass, Ordering::SeqCst) != bypass {
            if reading.bypassed {
                shell::chronotv_status_bar_set(
                    shell::CHRONOTV_STATUS_BAR_BYPASS,
                    shell::CHRONOTV_STATUS_BAR_EVALUATION,
                    obs::text_ptr(c"BypassStatus"),
                    obs::text_ptr(c"BypassStatus.Tooltip"),
                );
            } else {
                shell::chronotv_status_bar_hide(shell::CHRONOTV_STATUS_BAR_BYPASS);
            }
        }
    }
}

/// A task on OBS's UI thread, so an entry point.
unsafe extern "C" fn show(_param: *mut c_void) {
    diagnostics::guard((), || {
        // Before the reading is taken, so that a frame read from here on
        // queues a task of its own.
        QUEUED.store(false, Ordering::SeqCst);
        if let Some(reading) = obs::lock(&LATEST).take() {
            show_reading(&reading);
        }
    });
}

/// Reads the frame OBS is about to render.
fn tick() {
    // SAFETY: it takes no arguments, and returns the time of the frame being
    // rendered: the frame's `cts`.
    let cts = unsafe { sys::obs_get_video_frame_time() };
    // Without a pairing or the video's settings, the last frame's figures
    // stay.
    let (Some(offset_ns), Some(video)) = (clock::offset(), obs::video()) else {
        return;
    };
    let utc_ns = cts.cast_signed().wrapping_add(offset_ns);
    // This computer's own time, with the clock slide after the Z, where
    // there's one (AGENTS.md, "The clock slide"), as Parker asked: the
    // pairing of clocks adds the slide, which is taken back out here, so
    // that `...Z-10s` reads as this computer's time, 10 s back, which is
    // the time ChronoTV dates the frame with.
    let slide_ns = clock::slide_ns();
    let Some(mut time) = clock_format::format(clock_format::DEFAULT_FORMAT, utc_ns.saturating_sub(slide_ns)) else {
        return;
    };
    time.push_str(&clock_format::slide_suffix(slide_ns));
    let phase_ns = grid::position(video.rate, grid::ptp_ns_from_utc(utc_ns)).phase_ns;
    let line_ns = video.line_ns();
    // U+03BC GREEK SMALL LETTER MU.
    let line = format!("{:.3}\u{3bc}s", line_ns as f64 / 1e3);

    *obs::lock(&LATEST) = Some(Reading {
        genlock: obs::c_string(&grid::phase_figure(phase_ns)),
        on_grid: phase_ns.unsigned_abs() <= line_ns,
        genlock_tooltip: obs::c_string(&obs::text(c"GenlockStatus.Tooltip").replace("%1", &line)),
        time: obs::c_string(&time),
        bypassed: receiver_source::bypassed(),
    });
    if !QUEUED.swap(true, Ordering::SeqCst) {
        // SAFETY: show() takes nothing from its param.
        unsafe { sys::obs_queue_task(sys::OBS_TASK_UI, Some(show), ptr::null_mut(), false) };
    }
}

/// libobs's tick callback, which it runs before any source ticks: an entry
/// point, on the graphics thread.
unsafe extern "C" fn on_tick(_param: *mut c_void, _seconds: f32) {
    diagnostics::guard((), tick);
}

/// Puts the frame's figures in OBS's status bar, once OBS has loaded.
pub fn start() {
    // SAFETY: this is the UI thread, which the status bar's functions are
    // called on.
    if TICKING.load(Ordering::SeqCst) || !unsafe { shell::chronotv_status_bar_create() } {
        return;
    }
    // SAFETY: the callback is removed, with the same null param, in stop().
    unsafe { sys::obs_add_tick_callback(Some(on_tick), ptr::null_mut()) };
    TICKING.store(true, Ordering::SeqCst);
}

/// Stops reading frames, while OBS's window is still there or as the plugin
/// unloads. `clock_status::stop()` takes the labels out.
pub fn stop() {
    if !TICKING.swap(false, Ordering::SeqCst) {
        return;
    }
    // libobs runs tick callbacks holding the mutex that removing one takes,
    // so none is running once this returns.
    //
    // SAFETY: the callback and param it was added with.
    unsafe { sys::obs_remove_tick_callback(Some(on_tick), ptr::null_mut()) };
    *obs::lock(&LATEST) = None;
    BYPASS_LABEL.store(UNSET, Ordering::SeqCst);
}
