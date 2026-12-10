// SPDX-License-Identifier: AGPL-3.0-or-later

use std::num::NonZeroU32;

/// A frame rate in frames per second, as the fraction OBS keeps it in
/// (`fps_num` and `fps_den` in `obs_video_info`): 60000/1001 for 59.94.
/// Neither part is ever zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRate {
    num: NonZeroU32,
    den: NonZeroU32,
}

impl FrameRate {
    /// `num / den` frames per second, or `None` if either is zero.
    pub const fn new(num: u32, den: u32) -> Option<Self> {
        match (NonZeroU32::new(num), NonZeroU32::new(den)) {
            (Some(num), Some(den)) => Some(Self { num, den }),
            _ => None,
        }
    }

    /// Frames, per [`den`](Self::den) seconds.
    pub const fn num(self) -> u32 {
        self.num.get()
    }

    /// Seconds, per [`num`](Self::num) frames.
    pub const fn den(self) -> u32 {
        self.den.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_has_no_zero_part() {
        assert!(FrameRate::new(0, 1).is_none());
        assert!(FrameRate::new(60, 0).is_none());
        let rate = FrameRate::new(60000, 1001).unwrap();
        assert_eq!((rate.num(), rate.den()), (60000, 1001));
    }
}
