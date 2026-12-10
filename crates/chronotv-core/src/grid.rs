// SPDX-License-Identifier: AGPL-3.0-or-later

//! SMPTE ST 2059-1:2021's frame grid, which says when frames occur (AGENTS.md,
//! "The frame grid").
//!
//! A signal's alignment points fall at `n x period` from the SMPTE Epoch,
//! 1970-01-01T00:00:00 TAI, which is the PTP epoch (sections 6.1 and 6.2), and
//! a video signal's period is exactly `1 / R` (section 7). So, at a rate of
//! `num / den` frames per second, frame `n` is the one at `n x den / num`
//! seconds of PTP time.
//!
//! MXL (`dmf-mxl/mxl`, Apache-2.0) counts the same way, and is the oracle for
//! the arithmetic here: `timestampToIndex()` and `indexToTimestamp()` in
//! `lib/internal/include/mxl-internal/IndexConversion.hpp` (at `da0474e`,
//! 2026-12-08), which `mxlTimestampToIndex()` and `mxlIndexToTimestamp()`
//! call. Both round to the nearest, so a frame off the grid, as OBS's are,
//! counts as the frame whose alignment point is nearest to it.

use crate::FrameRate;
use crate::timestamp::{TAI_MINUS_MISP_US, TAI_MINUS_UTC_S};

const NS_PER_S: i128 = 1_000_000_000;

/// PTP time, in nanoseconds since the SMPTE Epoch, of a UTC time in
/// nanoseconds since 1970-01-01 (POSIX time).
pub const fn ptp_ns_from_utc(utc_ns: i64) -> i64 {
    utc_ns.saturating_add(TAI_MINUS_UTC_S * 1_000_000_000)
}

/// PTP time, in nanoseconds since the SMPTE Epoch, of a stamp's MISP time in
/// microseconds, or `None` for one past what 64 bits of nanoseconds reach,
/// the year 2262.
pub fn ptp_ns_from_misp(misp_us: u64) -> Option<i64> {
    i64::try_from(misp_us).ok()?.checked_add(TAI_MINUS_MISP_US)?.checked_mul(1000)
}

/// Where a time falls on a rate's grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// The frame whose alignment point is nearest to the time.
    pub index: i64,
    /// How far the time is from that alignment point, in nanoseconds: positive
    /// after it and negative before, from half a period before up to, but not
    /// including, half a period after.
    pub phase_ns: i64,
}

/// The nearest value an index or a time can take. Only a time or a rate far
/// from any real one gets there.
pub(crate) fn saturate(value: i128) -> i64 {
    i64::try_from(value).unwrap_or(if value < 0 { i64::MIN } else { i64::MAX })
}

/// The frame whose alignment point is nearest to a PTP time in nanoseconds,
/// as MXL's `timestampToIndex()` gives it: half a period after an alignment
/// point counts as the next frame.
pub fn index(rate: FrameRate, ptp_ns: i64) -> i64 {
    let (num, den) = (i128::from(rate.num()), i128::from(rate.den()));
    saturate((i128::from(ptp_ns) * num + NS_PER_S / 2 * den).div_euclid(NS_PER_S * den))
}

/// A frame's alignment point, in nanoseconds of PTP time, to the nearest
/// nanosecond, as MXL's `indexToTimestamp()` gives it.
pub fn alignment_ns(rate: FrameRate, index: i64) -> i64 {
    let (num, den) = (i128::from(rate.num()), i128::from(rate.den()));
    saturate((i128::from(index) * den * NS_PER_S + num / 2).div_euclid(num))
}

/// Where a PTP time in nanoseconds falls on the grid: its nearest frame, and
/// how far it is from that frame's alignment point.
pub fn position(rate: FrameRate, ptp_ns: i64) -> Position {
    let index = index(rate, ptp_ns);
    Position { index, phase_ns: ptp_ns.saturating_sub(alignment_ns(rate, index)) }
}

/// The first frame whose alignment point comes after a PTP time in
/// nanoseconds: ST 2059-1's `(floor(t / period) + 1) x period` (section 6.2,
/// and Annex A).
pub fn next_index(rate: FrameRate, ptp_ns: i64) -> i64 {
    let (num, den) = (i128::from(rate.num()), i128::from(rate.den()));
    saturate((i128::from(ptp_ns) * num).div_euclid(NS_PER_S * den) + 1)
}

/// A phase as OBS's status bar shows it (AGENTS.md, "The status bar"), and
/// whether that's on the grid: in milliseconds to two places, as Parker
/// asked (2026-12-09), signed, `+` after the alignment point and `-` before,
/// and `±0.00ms`, on the grid, within 5 us of it either way.
pub fn phase_figure(phase_ns: i64) -> (String, bool) {
    // Hundredths of a millisecond, 10 us each, the nearest, with half of one
    // away from zero.
    let hundredths = (phase_ns.unsigned_abs() + 5_000) / 10_000;

    if hundredths == 0 {
        // U+00B1 PLUS-MINUS SIGN.
        return ("\u{b1}0.00ms".to_owned(), true);
    }
    let sign = if phase_ns < 0 { '-' } else { '+' };

    (format!("{sign}{}.{:02}ms", hundredths / 100, hundredths % 100), false)
}

/// One frame of a stream: when it was rendered, on the clock that paces
/// rendering, and the time its stamp carries, with where that falls on the
/// grid.
#[derive(Clone, Copy, Debug)]
struct Metered {
    cts_ns: u64,
    ptp_ns: i64,
    position: Position,
}

/// Measures how a stream's frames fall on a rate's grid, and how the clock
/// their stamps are read from runs against the one that paces them: OBS
/// renders on neither the grid's phase nor its rate (AGENTS.md, "The frame
/// grid").
#[derive(Clone, Copy, Debug)]
pub struct Meter {
    rate: FrameRate,
    frames: u64,
    /// The frames rendered first and last. Frames come in the order they're
    /// decoded in, which with B-frames isn't the order they were rendered in.
    ends: Option<(Metered, Metered)>,
    phase_min_ns: i64,
    phase_max_ns: i64,
}

/// What a [`Meter`] measured of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Measured {
    /// The frames counted.
    pub frames: u64,
    /// The grid's frames from the first frame rendered to the last, counting
    /// both: more than `frames` by the frames the renderer skipped, and by any
    /// that the two clocks drifted or stepped apart.
    pub grid_frames: i64,
    /// Where the first frame rendered falls on the grid.
    pub first: Position,
    /// Where the last frame rendered falls on the grid.
    pub last: Position,
    /// The earliest any frame was against its alignment point.
    pub phase_min_ns: i64,
    /// The latest any frame was against its alignment point.
    pub phase_max_ns: i64,
    /// How much faster the stamps' clock ran than the clock that paces
    /// rendering, from the first frame rendered to the last, in parts per
    /// billion. A step of the stamps' clock counts in it. `None` for a
    /// stream of one instant.
    pub drift_ppb: Option<i64>,
}

impl Meter {
    /// A meter for a stream at `rate`.
    pub const fn new(rate: FrameRate) -> Self {
        Self { rate, frames: 0, ends: None, phase_min_ns: 0, phase_max_ns: 0 }
    }

    /// The rate whose grid the frames are measured against.
    pub const fn rate(&self) -> FrameRate {
        self.rate
    }

    /// Counts a frame rendered at `cts_ns` on the clock that paces rendering,
    /// whose stamp carries the UTC time `utc_ns`, in nanoseconds since
    /// 1970-01-01.
    pub fn frame(&mut self, cts_ns: u64, utc_ns: i64) {
        let ptp_ns = ptp_ns_from_utc(utc_ns);
        let frame = Metered { cts_ns, ptp_ns, position: position(self.rate, ptp_ns) };
        let phase_ns = frame.position.phase_ns;

        self.frames += 1;
        if let Some((first, last)) = &mut self.ends {
            if cts_ns < first.cts_ns {
                *first = frame;
            }
            if cts_ns >= last.cts_ns {
                *last = frame;
            }
            self.phase_min_ns = self.phase_min_ns.min(phase_ns);
            self.phase_max_ns = self.phase_max_ns.max(phase_ns);
        } else {
            self.ends = Some((frame, frame));
            self.phase_min_ns = phase_ns;
            self.phase_max_ns = phase_ns;
        }
    }

    /// What the frames counted so far measure, or `None` before the first.
    pub fn measured(&self) -> Option<Measured> {
        let (first, last) = self.ends?;
        let rendered_ns = i128::from(last.cts_ns - first.cts_ns);
        let stamped_ns = i128::from(last.ptp_ns) - i128::from(first.ptp_ns);

        Some(Measured {
            frames: self.frames,
            grid_frames: last.position.index.saturating_sub(first.position.index).saturating_add(1),
            first: first.position,
            last: last.position,
            phase_min_ns: self.phase_min_ns,
            phase_max_ns: self.phase_max_ns,
            drift_ppb: (rendered_ns > 0).then(|| saturate((stamped_ns - rendered_ns) * NS_PER_S / rendered_ns)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timestamp::misp_us;

    /// 2026-12-09T00:00:00Z, in seconds: 20796 days after 1970-01-01.
    const DAY_2026_12_09_S: i64 = 20796 * 86400;

    fn rate(num: u32, den: u32) -> FrameRate {
        FrameRate::new(num, den).unwrap()
    }

    /// MXL's "Index 0 and 1" (`lib/tests/test_time.cpp`).
    #[test]
    fn the_first_two_frames_are_where_mxl_puts_them() {
        let r = rate(30000, 1001);
        // (1001 * 1e9 + 30000 / 2) / 30000, as MXL's test works it out.
        let second = 33_366_667;

        assert_eq!(index(r, 0), 0);
        assert_eq!(index(r, second), 1);
        assert_eq!(alignment_ns(r, 0), 0);
        assert_eq!(alignment_ns(r, 1), second);
    }

    /// MXL's "Index <-> Timestamp roundtrip (others)", over a sample of its
    /// range, and at the rates OBS offers.
    #[test]
    fn a_frame_is_nearest_to_its_own_alignment_point() {
        for r in [rate(30000, 1001), rate(60000, 1001), rate(24000, 1001), rate(25, 1), rate(48, 1), rate(60, 1)] {
            for i in (30_000_000..60_000_000).step_by(9973) {
                let position = position(r, alignment_ns(r, i));
                assert_eq!(position.index, i, "{r:?}");
                // The alignment point was rounded to a nanosecond.
                assert_eq!(position.phase_ns, 0, "{r:?}");
            }
        }
    }

    #[test]
    fn half_a_period_counts_as_the_next_frame() {
        // 60 fps: a period is 16666666.67 ns, and half of one 8333333.33.
        assert_eq!(index(rate(60, 1), 8_333_333), 0);
        assert_eq!(index(rate(60, 1), 8_333_334), 1);
        // 25 fps: exactly half of 40 ms.
        assert_eq!(position(rate(25, 1), 19_999_999), Position { index: 0, phase_ns: 19_999_999 });
        assert_eq!(position(rate(25, 1), 20_000_000), Position { index: 1, phase_ns: -20_000_000 });
    }

    #[test]
    fn at_60_fps_the_grid_falls_on_whole_seconds_of_utc() {
        let utc_ns = DAY_2026_12_09_S * 1_000_000_000;
        let ptp_ns = ptp_ns_from_utc(utc_ns);

        assert_eq!(ptp_ns, (DAY_2026_12_09_S + 37) * 1_000_000_000);
        assert_eq!(position(rate(60, 1), ptp_ns), Position { index: (DAY_2026_12_09_S + 37) * 60, phase_ns: 0 });
        assert_eq!(next_index(rate(60, 1), ptp_ns), (DAY_2026_12_09_S + 37) * 60 + 1);
    }

    #[test]
    fn at_59_94_fps_the_epoch_counts() {
        let r = rate(60000, 1001);
        let ptp_ns = ptp_ns_from_utc(DAY_2026_12_09_S * 1_000_000_000);

        // 1796774437 s * 60000 / 1001 is 107698767452 frames and 548/1001 of
        // one, which is nearer the next: 453/1001 of a frame before it, and a
        // frame is 1001/60000 s, so 453/60000 s, 7.55 ms.
        assert_eq!(position(r, ptp_ns), Position { index: 107_698_767_453, phase_ns: -7_550_000 });
        assert_eq!(next_index(r, ptp_ns), 107_698_767_453);

        // The grid repeats every 1001 s, 60000 frames.
        let later = position(r, ptp_ns + 1001 * 1_000_000_000);
        assert_eq!(later, Position { index: 107_698_767_453 + 60000, phase_ns: -7_550_000 });
    }

    /// AGENTS.md, "The frame grid": counted from MISP time's own zero, the
    /// grid would be 0.525 frame off at 59.94, and 0.082 ms at 60.
    #[test]
    fn misp_times_zero_is_off_the_grid() {
        let zero = ptp_ns_from_misp(0).unwrap();
        assert_eq!(zero, 8_000_082_000);

        // 8.000082 s is 479.525 frames: 8.765 ms past frame 479, which is
        // 7.918 ms before frame 480, at 8.008 s.
        let r = rate(60000, 1001);
        assert_eq!(zero - alignment_ns(r, 479), 8_765_333);
        assert_eq!(position(r, zero), Position { index: 480, phase_ns: -7_918_000 });
        assert_eq!(next_index(r, zero), 480);

        assert_eq!(position(rate(60, 1), zero), Position { index: 480, phase_ns: 82_000 });
        assert_eq!(next_index(rate(60, 1), zero), 481);
    }

    #[test]
    fn a_stamp_and_its_utc_time_are_the_same_ptp_time() {
        // To the microsecond, which is all a stamp holds.
        let utc_ns = DAY_2026_12_09_S * 1_000_000_000 + 123_456_000;
        assert_eq!(ptp_ns_from_misp(misp_us(utc_ns)), Some(ptp_ns_from_utc(utc_ns)));
        assert_eq!(ptp_ns_from_misp(misp_us(utc_ns + 999)), Some(ptp_ns_from_utc(utc_ns)));
    }

    #[test]
    fn a_time_before_the_epoch_counts_backward() {
        // 25 fps: 30 ms before the epoch is 10 ms after frame -1, at -40 ms.
        assert_eq!(position(rate(25, 1), -30_000_000), Position { index: -1, phase_ns: 10_000_000 });
        assert_eq!(next_index(rate(25, 1), -30_000_000), 0);
        assert_eq!(next_index(rate(25, 1), -40_000_000), 0);
        assert_eq!(next_index(rate(25, 1), -40_000_001), -1);
    }

    /// 2026-12-09T00:00:00Z in nanoseconds, which falls on the grid at 60 fps.
    const DAY_2026_12_09_NS: i64 = DAY_2026_12_09_S * 1_000_000_000;

    #[test]
    fn a_meter_measures_nothing_before_its_first_frame() {
        let mut meter = Meter::new(rate(60, 1));
        assert_eq!(meter.measured(), None);

        // 5 ms after an alignment point.
        meter.frame(1_000, DAY_2026_12_09_NS + 5_000_000);
        let measured = meter.measured().unwrap();
        assert_eq!((measured.frames, measured.grid_frames), (1, 1));
        assert_eq!(measured.first, measured.last);
        assert_eq!((measured.phase_min_ns, measured.phase_max_ns), (5_000_000, 5_000_000));
        assert_eq!(measured.drift_ppb, None);
    }

    /// A stream rendered on the grid, by a clock at UTC's rate: what the
    /// disciplined clock is to give.
    #[test]
    fn frames_on_the_grid_stay_on_it() {
        let r = rate(60000, 1001);
        let start = index(r, ptp_ns_from_utc(DAY_2026_12_09_NS));
        let at = |k: i64| alignment_ns(r, start + k);
        let mut meter = Meter::new(r);

        for k in 0..3600 {
            let ptp_ns = at(k);
            meter.frame((ptp_ns - at(0)).cast_unsigned() + 7_000, ptp_ns - TAI_MINUS_UTC_S * 1_000_000_000);
        }
        let measured = meter.measured().unwrap();
        assert_eq!((measured.frames, measured.grid_frames), (3600, 3600));
        assert_eq!((measured.phase_min_ns, measured.phase_max_ns), (0, 0));
        assert_eq!(measured.drift_ppb, Some(0));
    }

    /// AGENTS.md, "The frame grid": a system clock 24.8 ppm fast against QPC
    /// slides OBS's frames one frame against UTC every 11 minutes. At 25 ppm
    /// and 60 fps, 11 minutes are 16.5 ms, a sixth of a millisecond short of
    /// a frame.
    #[test]
    fn a_fast_clock_slides_the_frames_along_the_grid() {
        let mut meter = Meter::new(rate(60, 1));

        for k in 0..=39_600_u64 {
            let cts_ns = k * 1_000_000_000 / 60;
            meter.frame(cts_ns, DAY_2026_12_09_NS + (cts_ns + cts_ns / 40_000).cast_signed());
        }
        let measured = meter.measured().unwrap();
        assert_eq!(measured.frames, 39_601);
        // One more of the grid's frames than were rendered.
        assert_eq!(measured.grid_frames, 39_602);
        assert_eq!(measured.first.phase_ns, 0);
        assert_eq!(measured.last.phase_ns, 16_500_000 - 16_666_667);
        // Every phase on the way, half a period each side, to within the
        // 417 ns that one frame slides.
        assert!((-8_333_334..-8_332_900).contains(&measured.phase_min_ns), "{measured:?}");
        assert!((8_332_900..8_333_334).contains(&measured.phase_max_ns), "{measured:?}");
        assert_eq!(measured.drift_ppb, Some(25_000));
    }

    /// With B-frames, frames come out of the order they were rendered in.
    #[test]
    fn the_first_and_last_frames_are_the_ones_rendered_first_and_last() {
        let mut meter = Meter::new(rate(25, 1));

        // Rendered 40 ms apart, 1 ms after their alignment points, by a clock
        // that gains 1 us a frame; decoded as I P B B.
        for k in [0_u64, 3, 1, 2] {
            meter.frame(500 + k * 40_000_000, DAY_2026_12_09_NS + 1_000_000 + (k * 40_001_000).cast_signed());
        }
        let measured = meter.measured().unwrap();
        assert_eq!((measured.frames, measured.grid_frames), (4, 4));
        assert_eq!((measured.first.phase_ns, measured.last.phase_ns), (1_000_000, 1_003_000));
        assert_eq!((measured.phase_min_ns, measured.phase_max_ns), (1_000_000, 1_003_000));
        assert_eq!(measured.drift_ppb, Some(25_000));
    }

    #[test]
    fn a_phase_is_shown_in_hundredths_of_a_millisecond() {
        let on = |text: &str| (text.to_owned(), true);
        let off = |text: &str| (text.to_owned(), false);

        // On the grid: within 5 us either way.
        assert_eq!(phase_figure(0), on("\u{b1}0.00ms"));
        assert_eq!(phase_figure(4_999), on("\u{b1}0.00ms"));
        assert_eq!(phase_figure(-4_999), on("\u{b1}0.00ms"));
        // Off it from 5 us, which rounds away from zero.
        assert_eq!(phase_figure(5_000), off("+0.01ms"));
        assert_eq!(phase_figure(-5_000), off("-0.01ms"));
        // The disciplined clock's bounds once locked, in OBS (AGENTS.md, "The
        // frame grid"), and where its first frame there fell.
        assert_eq!(phase_figure(-148_000), off("-0.15ms"));
        assert_eq!(phase_figure(3_000), on("\u{b1}0.00ms"));
        assert_eq!(phase_figure(-10_378_000), off("-10.38ms"));
        // Half a 30 fps frame.
        assert_eq!(phase_figure(16_666_667), off("+16.67ms"));
        // Nothing out of range panics.
        assert_eq!(phase_figure(i64::MIN), off("-9223372036854.78ms"));
        assert_eq!(phase_figure(i64::MAX), off("+9223372036854.78ms"));
    }

    #[test]
    fn times_and_rates_out_of_range_saturate() {
        let fastest = rate(u32::MAX, 1);
        assert_eq!(index(fastest, i64::MAX), i64::MAX);
        assert_eq!(index(fastest, i64::MIN), i64::MIN);
        assert_eq!(alignment_ns(rate(1, u32::MAX), i64::MAX), i64::MAX);
        assert_eq!(ptp_ns_from_utc(i64::MAX), i64::MAX);
        assert_eq!(ptp_ns_from_misp(u64::MAX), None);
        assert_eq!(ptp_ns_from_misp(i64::MAX as u64 / 1000), None);
    }
}
