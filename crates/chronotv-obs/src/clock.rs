// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pairs libobs's monotonic clock, `os_gettime_ns()`, with the system's UTC
//! clock, to convert a frame's `cts` to UTC (AGENTS.md, "What the time
//! means").

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;

use chronotv_obs_sys as sys;

/// A pairing is accepted only if the two `os_gettime_ns()` readings around the
/// UTC reading are at most this far apart, so that the offset is good to half
/// of it. Typically they are a few hundred nanoseconds apart; a wider bracket
/// means the thread was preempted between them.
pub const MAX_BRACKET_NS: u64 = 20_000;

const ATTEMPTS: u32 = 4;

/// 100-nanosecond intervals from 1601-01-01, `FILETIME`'s epoch, to
/// 1970-01-01: from Microsoft Learn's "Converting a `time_t` value to a
/// `FILETIME`".
const FILETIME_UNIX_EPOCH: i64 = 116_444_736_000_000_000;

fn monotonic_ns() -> u64 {
    // SAFETY: it takes no arguments, and reads a clock.
    unsafe { sys::os_gettime_ns() }
}

/// UTC in nanoseconds since 1970-01-01. `GetSystemTimePreciseAsFileTime()`
/// reads the system time "with the highest possible level of precision
/// (<1us)" (Microsoft Learn).
fn utc_now_ns() -> i64 {
    let mut time = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };

    // SAFETY: time is a local of the type the function writes.
    unsafe { GetSystemTimePreciseAsFileTime(&mut time) };
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);

    (ticks.cast_signed() - FILETIME_UNIX_EPOCH) * 100
}

/// UTC - `os_gettime_ns()`, in nanoseconds: UTC is read between two readings
/// of `os_gettime_ns()`, a few times, and the offset is taken at the midpoint
/// of the narrowest bracket. `None` if no bracket was narrow enough.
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
    (narrowest <= MAX_BRACKET_NS).then_some(offset_ns)
}
