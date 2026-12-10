// SPDX-License-Identifier: AGPL-3.0-or-later

//! The time side of the contract in AGENTS.md ("The bitstream contract" and
//! "What the time means"): MISP time, the HEVC `time_code`'s fields, and the
//! status byte.

use crate::FrameRate;
use crate::bitstream::TimeCode;

const NS_PER_S: i64 = 1_000_000_000;
const S_PER_DAY: i64 = 86_400;

/// TAI - UTC since 2017-01-01, in seconds, from IERS Bulletin C 72
/// (2026-07-06), which announced no leap second for the end of December 2026.
/// A new leap second needs a release.
pub const TAI_MINUS_UTC_S: i64 = 37;

/// TAI - MISP time, in microseconds: MISP time is TAI - 8.000082 s (ST 0603.5,
/// section 6, as `misb-rs` cites it).
pub const TAI_MINUS_MISP_US: i64 = 8_000_082;

/// MISP time - POSIX time, in microseconds: 28.999918 s.
pub const MISP_MINUS_POSIX_US: i64 = TAI_MINUS_UTC_S * 1_000_000 - TAI_MINUS_MISP_US;

/// The bits of ST 0603's Precision Time Stamp Status.
pub mod status {
    /// Bit 7: whether the clock is locked to a reference isn't known.
    pub const LOCK_UNKNOWN: u8 = 0x80;
    /// Bit 6: the clock offset stepped before this frame.
    pub const DISCONTINUITY: u8 = 0x40;
    /// Bit 5, with bit 6: the step was backward.
    pub const REVERSE: u8 = 0x20;
    /// Bits 4-0: reserved, set to 1.
    pub const RESERVED: u8 = 0x1f;
    /// The status byte when nothing has happened: `0x9F`.
    pub const NORMAL: u8 = LOCK_UNKNOWN | RESERVED;
}

/// A change of the clock offset by more than this, in nanoseconds, is a
/// discontinuity.
pub const DISCONTINUITY_NS: i64 = 1_000_000;

/// The MISP time, in microseconds, of a UTC time in nanoseconds since
/// 1970-01-01 (POSIX time). Microseconds are floored.
pub const fn misp_us(utc_ns: i64) -> u64 {
    (utc_ns.div_euclid(1000) + MISP_MINUS_POSIX_US).cast_unsigned()
}

/// The UTC time of day of `utc_ns`, labeled at `rate`, or `None` if the rate
/// is above the 512 frames per second that `n_frames` can count.
pub fn time_code(utc_ns: i64, rate: FrameRate, discontinuity: bool) -> Option<TimeCode> {
    let (num, den) = (u64::from(rate.num()), u64::from(rate.den()));

    // The largest n_frames at this rate: ceil(fps) - 1.
    let max_n = num.div_ceil(den) - 1;
    if max_n > 511 {
        return None;
    }

    let time_of_day = utc_ns.div_euclid(NS_PER_S).rem_euclid(S_PER_DAY);

    // The position within the second in units of 1 / (den * 1e9) of a frame,
    // so that frame boundaries are exact: a frame is den * 1e9 units, a
    // second num * 1e9. With 32-bit rates, none of these, nor
    // position + second, can reach 2^64.
    let frame = den * NS_PER_S.cast_unsigned();
    let second = num * NS_PER_S.cast_unsigned();
    let position = utc_ns.rem_euclid(NS_PER_S).cast_unsigned() * num;
    let n = position / frame;

    Some(TimeCode {
        // Labels come from the time, so at a rate that isn't a whole number
        // of frames per second, some second has one frame fewer and its last
        // value is skipped: counting_type 5, "dropping of unspecified
        // individual n_frames count values". At a whole rate, none are:
        // counting_type 0.
        counting_type: if num % den == 0 { 0 } else { 5 },
        discontinuity,
        // Within a second, the frame before this one is always n - 1; a value
        // is skipped only when this is the second's first frame and the
        // previous frame, a frame earlier in the previous second, wasn't
        // labeled max_n. Below one frame per second, frames don't share
        // seconds, and nothing is skipped.
        cnt_dropped: n == 0 && second >= frame && (position + second - frame) / frame < max_n,
        // Each fits its type: n <= max_n <= 511, and the rest are a time of
        // day's parts.
        n_frames: n as u16,
        seconds: (time_of_day % 60) as u8,
        minutes: (time_of_day / 60 % 60) as u8,
        hours: (time_of_day / 3600) as u8,
    })
}

/// Follows the offset between UTC and the monotonic clock, and the status
/// bits that its steps call for.
#[derive(Clone, Copy, Debug, Default)]
pub struct OffsetTracker {
    offset_ns: Option<i64>,
    /// Status bits for the next stamped frame.
    pending: u8,
}

impl OffsetTracker {
    /// Records a new offset, UTC - monotonic, and flags a discontinuity if it
    /// moved by more than [`DISCONTINUITY_NS`] since the last one.
    pub fn update(&mut self, offset_ns: i64) {
        if let Some(last) = self.offset_ns {
            let step = offset_ns.saturating_sub(last);
            if step > DISCONTINUITY_NS {
                self.pending |= status::DISCONTINUITY;
            } else if step < -DISCONTINUITY_NS {
                self.pending |= status::DISCONTINUITY | status::REVERSE;
            }
        }
        self.offset_ns = Some(offset_ns);
    }

    /// The status byte for the next stamped frame. Clears the pending bits.
    pub fn take_status(&mut self) -> u8 {
        status::NORMAL | std::mem::take(&mut self.pending)
    }

    /// The offset as last recorded, if any was.
    pub const fn offset_ns(&self) -> Option<i64> {
        self.offset_ns
    }

    /// Whether a discontinuity waits for the next stamped frame.
    pub const fn discontinuity_pending(&self) -> bool {
        self.pending & status::DISCONTINUITY != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-03T00:00:00Z: 20790 days after 1970-01-01.
    const DAY_2026_12_03_NS: i64 = 20790 * 86400 * 1_000_000_000;

    fn rate(num: u32, den: u32) -> FrameRate {
        FrameRate::new(num, den).unwrap()
    }

    #[test]
    fn misp_time_is_posix_time_plus_28_999918_s() {
        assert_eq!(MISP_MINUS_POSIX_US, 28_999_918);
        assert_eq!(misp_us(0), 28_999_918);
        // Microseconds are floored.
        assert_eq!(misp_us(1_000_000_999), 1_000_000 + 28_999_918);
        assert_eq!(misp_us(DAY_2026_12_03_NS), 1_796_256_000_000_000 + 28_999_918);
    }

    #[test]
    fn a_time_code_labels_the_time_of_day() {
        // 23:59:59.960 at 25 fps: the last frame of the day.
        let tc = time_code(DAY_2026_12_03_NS + 86_399_960_000_000, rate(25, 1), false).unwrap();
        assert_eq!((tc.hours, tc.minutes, tc.seconds, tc.n_frames), (23, 59, 59, 24));
        assert_eq!((tc.counting_type, tc.cnt_dropped, tc.discontinuity), (0, false, false));

        // The next frame is midnight, frame 0, with nothing skipped.
        let tc = time_code(DAY_2026_12_03_NS + 86_400_000_000_000, rate(25, 1), true).unwrap();
        assert_eq!((tc.hours, tc.minutes, tc.seconds, tc.n_frames), (0, 0, 0, 0));
        assert_eq!((tc.cnt_dropped, tc.discontinuity), (false, true));
    }

    #[test]
    fn a_time_code_marks_the_values_a_fractional_rate_skips() {
        // 29.97 fps: a frame at .967 s is labeled 28, so the next one, at
        // 1.000366667 s, skips 29.
        let tc = time_code(DAY_2026_12_03_NS + 967_000_000, rate(30000, 1001), false).unwrap();
        assert_eq!((tc.seconds, tc.n_frames, tc.counting_type, tc.cnt_dropped), (0, 28, 5, false));
        let tc = time_code(DAY_2026_12_03_NS + 1_000_366_667, rate(30000, 1001), false).unwrap();
        assert_eq!((tc.seconds, tc.n_frames, tc.cnt_dropped), (1, 0, true));

        // A frame at .9677 s is labeled 29, so the next one skips nothing.
        let tc = time_code(DAY_2026_12_03_NS + 967_700_000, rate(30000, 1001), false).unwrap();
        assert_eq!(tc.n_frames, 29);
        let tc = time_code(DAY_2026_12_03_NS + 1_001_066_667, rate(30000, 1001), false).unwrap();
        assert_eq!((tc.n_frames, tc.cnt_dropped), (0, false));
    }

    #[test]
    fn a_time_code_counts_up_to_512_frames_per_second() {
        assert!(time_code(0, rate(513, 1), false).is_none());
        assert!(time_code(0, rate(512, 1), false).is_some());
    }

    #[test]
    fn a_time_before_1970_is_labeled_within_its_day() {
        // One nanosecond before the epoch: 23:59:59, the second's last frame.
        let tc = time_code(-1, rate(25, 1), false).unwrap();
        assert_eq!((tc.hours, tc.minutes, tc.seconds, tc.n_frames), (23, 59, 59, 24));
    }

    #[test]
    fn the_offset_tracker_flags_steps_once() {
        let mut t = OffsetTracker::default();

        t.update(5_000_000);
        assert_eq!(t.take_status(), 0x9f);
        // Slewing: under 1 ms per pairing.
        t.update(5_900_000);
        assert_eq!(t.take_status(), 0x9f);
        // A step forward.
        t.update(7_000_000);
        assert_eq!(t.take_status(), 0xdf);
        assert_eq!(t.take_status(), 0x9f);
        // A step backward.
        t.update(-2_000_000);
        assert_eq!(t.take_status(), 0xff);
        assert_eq!(t.take_status(), 0x9f);
    }
}
