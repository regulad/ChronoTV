// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the status bar shows of the clock (AGENTS.md, "The status bar"): its
//! level, which is its color, and its figures.

use crate::peers::{Sources, sources};
use crate::state::State;
use crate::verdict::{Advice, advice, problems};

/// How the status bar colors the clock (AGENTS.md, "The status bar").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Gray: nothing to judge it by, such as Windows Time's figures where
    /// they can't be read.
    Unknown,
    /// Green: within half a frame, so that two computers that both are agree
    /// within one.
    Good,
    /// Yellow: within a frame.
    Fair,
    /// Red: a frame or more off, or the clock fails the check.
    Bad,
    /// Blue: nothing wrong, and nothing to measure yet or here: Windows Time
    /// is set up but hasn't synced ([`Advice::NotSynced`]), or another time
    /// client keeps the clock ([`Sources::THIRD_PARTY`]).
    Info,
}

/// Room for [`figures`]'s longest result as a C string, with its terminator.
pub const FIGURES_SIZE: usize = 64;

/// A figure of Windows Time's, if it's known: one below zero isn't, any more
/// than one that couldn't be read.
fn known(figure: Option<i64>) -> Option<u64> {
    figure.and_then(|figure| u64::try_from(figure).ok())
}

/// The level of a clock `offset_us` off, give or take half of `roundtrip_us`,
/// against a frame of the video at `fps_num / fps_den` frames a second:
/// [`Level::Info`] where Windows Time hasn't synced yet or another time client
/// keeps the clock, [`Level::Bad`] wherever else the clock fails the check,
/// and [`Level::Unknown`] where the check passes but a figure or the frame
/// rate is unknown.
pub fn level(state: &State, fps_num: u32, fps_den: u32) -> Level {
    if advice(state) == Advice::NotSynced || sources(state) == Sources::THIRD_PARTY {
        return Level::Info;
    }
    if !problems(state).is_empty() {
        return Level::Bad;
    }
    let (Some(offset_us), Some(roundtrip_us)) = (known(state.offset_us), known(state.roundtrip_us)) else {
        return Level::Unknown;
    };
    if fps_num == 0 || fps_den == 0 {
        return Level::Unknown;
    }

    // Twice the error, offset + roundtrip / 2, in whole microseconds, against
    // a frame, 1e6 * fps_den / fps_num of them, without dividing: within half
    // a frame is twice the error times fps_num under 1e6 * fps_den. Twice an
    // offset that was an i64 fits.
    let twice = (2 * offset_us).saturating_add(roundtrip_us);
    let half_frame = 1_000_000 * u64::from(fps_den);

    // An error too large to multiply is many frames off.
    let Some(error) = twice.checked_mul(u64::from(fps_num)) else {
        return Level::Bad;
    };
    if error < half_frame {
        Level::Good
    } else if error < 2 * half_frame {
        Level::Fair
    } else {
        Level::Bad
    }
}

/// The offset and half the round trip as the status bar shows them:
/// "1234.0us +/- 8.2ms", with a mu for the u and a plus-minus sign for the
/// +/-: the offset in microseconds, and half the round trip in milliseconds,
/// the unit a round trip is measured in, as Parker asked (2026-12-08). `None`
/// where either is unknown.
pub fn figures(state: &State) -> Option<String> {
    let (offset_us, roundtrip_us) = (known(state.offset_us)?, known(state.roundtrip_us)?);

    // U+03BC GREEK SMALL LETTER MU and U+00B1 PLUS-MINUS SIGN.
    Some(format!("{:.1}\u{3bc}s \u{b1} {:.1}ms", offset_us as f64, roundtrip_us as f64 / 2000.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_is_the_error_against_a_frame() {
        // A clock that passes the check, 1 ms off, give or take 2.5 ms.
        let passing = State {
            steered: true,
            w32time_running: true,
            w32time_automatic: true,
            poll_s: 64,
            offset_us: Some(1000),
            roundtrip_us: Some(5000),
            ..State::default()
        };
        let mut s = passing.clone();

        // 3.5 ms against half a 60 fps frame, 8.33 ms.
        assert_eq!(level(&s, 60, 1), Level::Good);

        // The edges at 60 fps, in twice the error, 2 * offset + round trip,
        // against a frame, 16666.67 us: under it is good, and under twice it
        // fair.
        s.offset_us = Some(0);
        s.roundtrip_us = Some(16666);
        assert_eq!(level(&s, 60, 1), Level::Good);
        s.roundtrip_us = Some(16667);
        assert_eq!(level(&s, 60, 1), Level::Fair);
        s.roundtrip_us = Some(33333);
        assert_eq!(level(&s, 60, 1), Level::Fair);
        s.roundtrip_us = Some(33334);
        assert_eq!(level(&s, 60, 1), Level::Bad);

        // A frame at 59.94 fps is longer, 16683.35 us.
        s.roundtrip_us = Some(16680);
        assert_eq!(level(&s, 60, 1), Level::Fair);
        assert_eq!(level(&s, 60000, 1001), Level::Good);

        // The offset counts in full: 214 ms off, as Windows Time slewed out
        // after a boot (AGENTS.md, The bitstream contract).
        let mut s = passing.clone();
        s.offset_us = Some(214000);
        assert_eq!(level(&s, 60, 1), Level::Bad);
        // Too large to multiply.
        s.offset_us = Some(i64::MAX / 2);
        assert_eq!(level(&s, 240, 1), Level::Bad);

        // Failing the check is red, whatever the figures, but for a Windows
        // Time that's set up and hasn't synced yet, which is blue.
        let mut s = passing.clone();
        s.steered = false;
        assert_eq!(level(&s, 60, 1), Level::Info);
        s.w32time_running = false;
        assert_eq!(level(&s, 60, 1), Level::Bad);
        let mut s = passing.clone();
        s.steered = false;
        s.poll_s = 604800;
        assert_eq!(level(&s, 60, 1), Level::Bad);

        // Nothing to judge by: a figure, or the frame rate.
        let mut s = passing.clone();
        s.roundtrip_us = None;
        assert_eq!(level(&s, 60, 1), Level::Unknown);
        let mut s = passing.clone();
        s.offset_us = None;
        assert_eq!(level(&s, 60, 1), Level::Unknown);
        let s = passing.clone();
        assert_eq!(level(&s, 0, 1), Level::Unknown);
        assert_eq!(level(&s, 60, 0), Level::Unknown);
        // Another client steers, with w32time stopped: it passes, Windows Time
        // publishes nothing, and it's blue.
        let s = State { steered: true, offset_us: None, roundtrip_us: None, ..State::default() };
        assert_eq!(level(&s, 60, 1), Level::Info);
    }

    #[test]
    fn the_figures_are_the_offset_and_half_the_round_trip() {
        // "1234.0" MU "s " PLUS-MINUS " 8.2ms": the offset in microseconds,
        // half the round trip in milliseconds, each to a tenth.
        let mut s = State { offset_us: Some(1234), roundtrip_us: Some(16400), ..State::default() };
        assert_eq!(figures(&s).as_deref(), Some("1234.0\u{3bc}s \u{b1} 8.2ms"));
        // In UTF-8, the mu is CE BC and the plus-minus sign C2 B1.
        assert_eq!(figures(&s).unwrap().as_bytes(), b"1234.0\xCE\xBCs \xC2\xB1 8.2ms");
        s.offset_us = Some(40);
        s.roundtrip_us = Some(200);
        assert_eq!(figures(&s).as_deref(), Some("40.0\u{3bc}s \u{b1} 0.1ms"));

        // The longest figures fit.
        s.offset_us = Some(i64::MAX);
        s.roundtrip_us = Some(i64::MAX);
        assert!(figures(&s).unwrap().len() < FIGURES_SIZE - 1);

        s.roundtrip_us = None;
        assert_eq!(figures(&s), None);
    }

    // The tests above came over from the C's (test/unit.c, up to 0.2.0). The
    // one below is of where a figure is neither read nor unread, and of sums
    // the C let wrap.

    #[test]
    fn a_figure_below_zero_is_unknown_and_one_too_large_is_bad() {
        let passing = State {
            steered: true,
            w32time_running: true,
            w32time_automatic: true,
            poll_s: 64,
            offset_us: Some(1000),
            roundtrip_us: Some(5000),
            ..State::default()
        };

        let mut s = passing.clone();
        s.offset_us = Some(-2);
        assert_eq!(level(&s, 60, 1), Level::Unknown);
        assert_eq!(figures(&s), None);

        // Twice the offset and the round trip come to 2^64, which is no error
        // at all once it wraps.
        let mut s = passing.clone();
        s.offset_us = Some(i64::MAX);
        s.roundtrip_us = Some(2);
        assert_eq!(level(&s, 1, 1), Level::Bad);
        assert_eq!(level(&s, 60, 1), Level::Bad);
    }
}
