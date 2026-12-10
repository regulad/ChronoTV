// SPDX-License-Identifier: AGPL-3.0-or-later

//! The clock in OBS's status bar (AGENTS.md, "The status bar"): read every
//! second on a thread of its own, and shown on the UI thread by
//! `src/status-bar.cpp`. The check's thread (`timesync_warning.rs`) can't
//! take it: it waits on Windows Time for up to 10 s at a time while OBS
//! starts.
//!
//! [`stop`] takes all of the plugin's labels out of the status bar, the
//! frame's (`frame_status.rs`) too, so it comes after that one's own stop.

use std::ffi::{CStr, CString, c_void};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

use chronotv_timesync::{self as timesync, Advice, Counters, Level, Sources};

use crate::timesync_warning::warning_key;
use crate::{diagnostics, obs, shell, sys};

/// How often the clock is read. Windows Time updates its offset between its
/// samples, as it slews the clock (Microsoft Learn, "Time accuracy
/// improvements for Windows Server 2016," Monitoring).
const PERIOD: Duration = Duration::from_millis(1000);

/// The clock's thread, and what stops it: the UI thread's.
struct Running {
    stop: mpsc::Sender<()>,
    thread: thread::JoinHandle<()>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// A reading, from the thread to the UI thread.
struct Reading {
    level: Level,
    advice: Advice,
    /// Another time client keeps the clock, with Windows Time stopped.
    third_party: bool,
    figures: Option<CString>,
}

/// The status bar's color for a level (`src/status-bar.h`).
const fn bar_level(level: Level) -> shell::chronotv_status_bar_level {
    match level {
        Level::Unknown => shell::CHRONOTV_STATUS_BAR_UNKNOWN,
        Level::Good => shell::CHRONOTV_STATUS_BAR_GOOD,
        Level::Fair => shell::CHRONOTV_STATUS_BAR_FAIR,
        Level::Bad => shell::CHRONOTV_STATUS_BAR_BAD,
        Level::Info => shell::CHRONOTV_STATUS_BAR_INFO,
    }
}

/// The keys, in the plugin's locale, of the words shown in place of the
/// figures, and of their tooltip: the check's own warning where it fails,
/// which says what to do.
const fn words(reading: &Reading) -> (&'static CStr, &'static CStr) {
    match reading.advice {
        Advice::NotSynced => (c"ClockStatus.Pending", warning_key(reading.advice)),
        Advice::Repair | Advice::Managed => (c"ClockStatus.NotDisciplined", warning_key(reading.advice)),
        Advice::None if reading.third_party => (c"ClockStatus.Aux", c"ClockStatus.AuxTooltip"),
        Advice::None => (c"ClockStatus.Unknown", c"ClockStatus.UnknownTooltip"),
    }
}

fn show_reading(reading: &Reading) {
    // Figures only for a clock that passes the check: Windows Time's offset
    // reads 0 until it first syncs.
    let (text, tooltip) = match (&reading.figures, reading.advice) {
        (Some(figures), Advice::None) => (figures.as_ptr(), obs::text_ptr(c"ClockStatus.Tooltip")),
        _ => {
            let (text, tooltip) = words(reading);

            (obs::text_ptr(text), obs::text_ptr(tooltip))
        }
    };

    // SAFETY: this is the UI thread, and both texts are terminated and live
    // through the call, which copies them.
    unsafe {
        shell::chronotv_status_bar_set(shell::CHRONOTV_STATUS_BAR_CLOCK, bar_level(reading.level), text, tooltip)
    };
}

/// A task on OBS's UI thread, so an entry point.
unsafe extern "C" fn show(param: *mut c_void) {
    // SAFETY: param is the reading that read_clock() gave up to this task.
    let reading = unsafe { Box::from_raw(param.cast::<Reading>()) };

    diagnostics::guard((), || show_reading(&reading));
}

/// One reading, queued to the UI thread. The counters are kept open between
/// readings, and opened again whenever Windows Time has been stopped or has
/// none to give.
fn read_clock(counters: &mut Option<Counters>) {
    let (mut state, _) = timesync::read_settings();

    // Windows Time publishes its counters only while it runs (AGENTS.md,
    // "Keeping the clock accurate").
    if state.w32time_running {
        if counters.is_none() {
            *counters = Counters::open();
        }
        if let Some(open) = counters.as_mut()
            && (!open.read(&mut state) || state.offset_us.is_none())
        {
            *counters = None;
        }
    } else {
        *counters = None;
    }

    // The frame the levels are measured against: the video OBS renders.
    let mut video = sys::obs_video_info::default();
    // SAFETY: video is a local of the type the function writes.
    let (fps_num, fps_den) =
        if unsafe { sys::obs_get_video_info(&mut video) } { (video.fps_num, video.fps_den) } else { (0, 0) };

    let reading = Box::new(Reading {
        level: timesync::level(&state, fps_num, fps_den),
        advice: timesync::advice(&state),
        third_party: timesync::sources(&state) == Sources::THIRD_PARTY,
        figures: timesync::figures(&state).map(|figures| obs::c_string(&figures)),
    });

    // SAFETY: show() takes the reading back, on the UI thread.
    unsafe { sys::obs_queue_task(sys::OBS_TASK_UI, Some(show), Box::into_raw(reading).cast(), false) };
}

/// The thread: a reading at once, then one every [`PERIOD`] until stopped.
fn run(stop: &mpsc::Receiver<()>) {
    let mut counters = None;

    loop {
        // Each reading is an entry point.
        diagnostics::guard((), || read_clock(&mut counters));
        if !matches!(stop.recv_timeout(PERIOD), Err(mpsc::RecvTimeoutError::Timeout)) {
            break;
        }
    }
}

/// Puts the clock in OBS's status bar, once OBS has loaded.
pub fn start() {
    let mut running = obs::lock(&RUNNING);

    // SAFETY: this is the UI thread, which the status bar's functions are
    // called on.
    if running.is_some() || !unsafe { shell::chronotv_status_bar_create() } {
        return;
    }

    let (stop, stopped) = mpsc::channel();

    match thread::Builder::new().name("chronotv: clock status".to_owned()).spawn(move || run(&stopped)) {
        Ok(thread) => *running = Some(Running { stop, thread }),
        Err(_) => obs::warning("couldn't start the status bar's clock"),
    }
}

/// Takes the clock, and the plugin's other labels, out of the status bar,
/// while OBS's window is still there or as the plugin unloads.
pub fn stop() {
    let running = obs::lock(&RUNNING).take();

    if let Some(Running { stop, thread }) = running {
        drop(stop);
        // A panic in it was caught and reported where it happened.
        let _ = thread.join();
    }
    // What's still queued for the UI thread, of either module, finds no
    // label, and does nothing.
    //
    // SAFETY: this is the UI thread.
    unsafe { shell::chronotv_status_bar_destroy() };
}
