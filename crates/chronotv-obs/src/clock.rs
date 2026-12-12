// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pairs libobs's monotonic clock, `os_gettime_ns()`, with the system's UTC
//! clock, to convert a frame's `cts` to UTC (AGENTS.md, "What the time
//! means"), with the clock slide added (AGENTS.md, "The clock slide").
//!
//! Everything ChronoTV dates goes through [`offset`]: the stamps, the frame
//! grid the disciplined clock steers to, the clock source and the status
//! bar's time, and the frames the receiver source asks for. So the slide
//! moves them all at once, and nothing else needs to know of it.

use std::sync::atomic::{AtomicI64, Ordering};

#[cfg(windows)]
use windows_sys::Win32::Foundation::FILETIME;
#[cfg(windows)]
use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;

use chronotv_obs_sys as sys;

/// The least clock slide, in nanoseconds: an hour behind the system clock,
/// as Parker set it (2026-12-10), so that nobody slides it absurdly far. It
/// was 10 s at first, the same day.
pub const SLIDE_MIN_NS: i64 = -3_600_000_000_000;

/// The most: none. ChronoTV's time never runs ahead of the system clock.
pub const SLIDE_MAX_NS: i64 = 0;

/// The clock slide, in nanoseconds, from [`SLIDE_MIN_NS`] to [`SLIDE_MAX_NS`].
static SLIDE_NS: AtomicI64 = AtomicI64::new(0);

/// The clock slide: how far ChronoTV's time runs from the system clock's, in
/// nanoseconds, 0 or less.
pub fn slide_ns() -> i64 {
    SLIDE_NS.load(Ordering::Relaxed)
}

/// Sets the clock slide, to within its limits, and returns what it set. The
/// next pairing takes it, so a stamp marks the step (its status byte's
/// discontinuity), and the disciplined clock steers OBS's frames to where the
/// grid has moved.
pub fn set_slide_ns(slide_ns: i64) -> i64 {
    let slide_ns = slide_ns.clamp(SLIDE_MIN_NS, SLIDE_MAX_NS);

    SLIDE_NS.store(slide_ns, Ordering::Relaxed);
    slide_ns
}

/// A pairing is accepted only if the two `os_gettime_ns()` readings around the
/// UTC reading are at most this far apart, so that the offset is good to half
/// of it. Typically they are a few hundred nanoseconds apart; a wider bracket
/// means the thread was preempted between them.
pub const MAX_BRACKET_NS: u64 = 20_000;

const ATTEMPTS: u32 = 4;

/// 100-nanosecond intervals from 1601-01-01, `FILETIME`'s epoch, to
/// 1970-01-01: from Microsoft Learn's "Converting a `time_t` value to a
/// `FILETIME`".
#[cfg(windows)]
const FILETIME_UNIX_EPOCH: i64 = 116_444_736_000_000_000;

fn monotonic_ns() -> u64 {
    // SAFETY: it takes no arguments, and reads a clock.
    unsafe { sys::os_gettime_ns() }
}

/// UTC in nanoseconds since 1970-01-01. `GetSystemTimePreciseAsFileTime()`
/// reads the system time "with the highest possible level of precision
/// (<1us)" (Microsoft Learn).
#[cfg(windows)]
fn utc_now_ns() -> i64 {
    let mut time = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };

    // SAFETY: time is a local of the type the function writes.
    unsafe { GetSystemTimePreciseAsFileTime(&mut time) };
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);

    (ticks.cast_signed() - FILETIME_UNIX_EPOCH) * 100
}

/// UTC in nanoseconds since 1970-01-01, from `CLOCK_REALTIME`, the system
/// clock, to the nanosecond.
#[cfg(unix)]
fn utc_now_ns() -> i64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };

    // SAFETY: time is a local of the type the function writes; the clock is
    // one every Linux has.
    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut time) };
    time.tv_sec.saturating_mul(1_000_000_000).saturating_add(time.tv_nsec)
}

/// UTC + the clock slide - `os_gettime_ns()`, in nanoseconds: UTC is read
/// between two readings of `os_gettime_ns()`, a few times, and the offset is
/// taken at the midpoint of the narrowest bracket. `None` if no bracket was
/// narrow enough.
pub fn offset() -> Option<i64> {
    let mut narrowest = MAX_BRACKET_NS + 1;
    let mut offset_ns = 0;

    for _ in 0..ATTEMPTS {
        let before = monotonic_ns();
        let utc = utc_now_ns();
        let width = monotonic_ns().wrapping_sub(before);

        if width < narrowest {
            narrowest = width;
            offset_ns = utc - (before + width / 2).cast_signed();
        }
    }
    (narrowest <= MAX_BRACKET_NS).then_some(offset_ns.saturating_add(slide_ns()))
}
