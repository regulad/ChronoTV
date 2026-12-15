// SPDX-License-Identifier: AGPL-3.0-or-later

//! What a compositor is warned of about a stream it takes in, judged a window
//! of its own frames at a time (AGENTS.md, "The receiver source"):
//! - frames that come after their turn, which can't be shown in step with
//!   the compositor's own whatever their stamps say, with the clock slide
//!   that would take them in (AGENTS.md, "The clock slide");
//! - frames without a MISB ST 0604 stamp, which have no place on the grid;
//! - frames rendered more than a line of their own video off the frame grid,
//!   by their stamps: the sender isn't genlocked, or runs at another frame
//!   rate than the compositor. A sender whose clock is off but whose frames
//!   are on the grid by it isn't: that shows as lateness, or not at all.
//!
//! A stream too late for the clock slide is held back past it, as a failsafe,
//! so that it plays rather than freezes ([`hold_back`]).

use chronotv_core::gtf;
use chronotv_core::{FrameRate, grid};

/// What came of a stream since it was last judged ([`crate::Receiver::recent`]):
/// a window of its own, apart from [`crate::Counts`], which count from the
/// stream's start, so that a window can start over when the compositor's
/// clock slide changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recent {
    /// Frames decoded with a stamp.
    pub stamped: u64,
    /// Frames decoded without one.
    pub unstamped: u64,
    /// Stamped frames that came after their turn.
    pub late: u64,
    /// How long after its turn the latest of them came, in nanoseconds:
    /// negative where even the latest came before it.
    pub latest_ns: Option<i64>,
    /// Stamped frames rendered more than a line of their video from their
    /// alignment point.
    pub off_grid: u64,
    /// The farthest a stamped frame was rendered from its alignment point,
    /// either way, in nanoseconds.
    pub farthest_ns: u64,
}

/// The fewest frames a window is judged by.
pub const LEAST_FRAMES: u64 = 10;

/// What a suggested slide adds to how late the stream came, for the jitter a
/// window of a few seconds doesn't see, and the step it's rounded back to.
pub const HEADROOM_NS: i64 = 100_000_000;

/// How long a stream stays off the grid before it's warned of: longer than a
/// ChronoTV sender's disciplined clock takes to bring its frames onto it from
/// half a frame off, 33 s at 30 frames per second at its 500 ppm, and to
/// settle (AGENTS.md, "The frame grid").
pub const OFF_GRID_NS: i64 = 90_000_000_000;

/// How long a line of a `width` by `height` frame's active pixels takes at
/// `rate`, by VESA's GTF, in nanoseconds: how far off the grid a genlocked
/// sender's frames may be (AGENTS.md, "The status bar").
pub fn line_ns(width: u32, height: u32, rate: FrameRate) -> Option<u64> {
    gtf::timing(width, height, rate).map(|timing| timing.active_line_ns())
}

/// Most of `whole`, if it's enough to judge by.
const fn mostly(part: u64, whole: u64) -> bool {
    whole >= LEAST_FRAMES && part * 2 > whole
}

impl Recent {
    /// Counts a frame without a stamp.
    pub fn count_unstamped(&mut self) {
        self.unstamped += 1;
    }

    /// Counts a stamped frame that came `late_ns` after its turn (negative
    /// for one that came before it), and was `late`: its turn had been asked
    /// for. It was rendered `phase_ns` from its alignment point, which is
    /// off the grid past `line_ns`, where that's known.
    pub fn count(&mut self, late: bool, late_ns: i64, phase_ns: i64, line_ns: Option<u64>) {
        let off_ns = phase_ns.unsigned_abs();

        self.stamped += 1;
        self.late += u64::from(late);
        self.latest_ns = Some(self.latest_ns.map_or(late_ns, |latest| latest.max(late_ns)));
        self.off_grid += u64::from(line_ns.is_some_and(|line_ns| off_ns > line_ns));
        self.farthest_ns = self.farthest_ns.max(off_ns);
    }

    /// How late the stream comes, in nanoseconds: how long after its turn
    /// the latest frame came, where most of the window's came after theirs.
    /// `None` where most came in time, or the window had too few to say.
    pub fn behind_ns(&self) -> Option<i64> {
        mostly(self.late, self.stamped).then(|| self.latest_ns.unwrap_or(0).max(0))
    }

    /// Whether most of the window's frames had no stamp.
    pub fn unstamped(&self) -> bool {
        mostly(self.unstamped, self.stamped + self.unstamped)
    }

    /// Whether most of the window's stamped frames were off the grid, or
    /// `None` where it had too few to say.
    pub fn off_grid(&self) -> Option<bool> {
        (self.stamped >= LEAST_FRAMES).then(|| mostly(self.off_grid, self.stamped))
    }
}

/// The clock slide that would take in a stream that comes `behind_ns` late
/// under the slide `slide_ns`: that much further back, and [`HEADROOM_NS`]
/// more, rounded back to [`HEADROOM_NS`], and no further back than `min_ns`.
pub fn slide_for(slide_ns: i64, behind_ns: i64, min_ns: i64) -> i64 {
    let back = slide_ns.saturating_sub(behind_ns).saturating_sub(HEADROOM_NS);

    (back.div_euclid(HEADROOM_NS).saturating_mul(HEADROOM_NS)).max(min_ns)
}

/// How many frames more than its latest frame needs a stream is held back by
/// ([`hold_back`]), for the jitter a window doesn't see.
pub const HOLD_MARGIN_FRAMES: i64 = 1;

/// How many frames to hold a stream back past its turns by the clock slide
/// (`Receiver::hold_back`), as a failsafe, as Parker asked: so that a stream
/// too late for the slide still plays, as close to its turns as it comes,
/// rather than freezing on the last frame that came in time. `held` is how
/// many frames it's held back by now, and `rate` the compositor's.
///
/// - Not held back, a stream is held back from a window in which most of its
///   frames came late ([`Recent::behind_ns`], which is warned of too): by as
///   many frames as the latest came late by, and [`HOLD_MARGIN_FRAMES`] more.
/// - Held back, it's held back further as soon as a window's latest frame
///   needs it, and less once that needs two frames fewer, so that a frame of
///   jitter doesn't move it back and forth; and not at all once every frame
///   of a window came more than a frame before its turn.
/// - A window with too few frames to judge by changes nothing.
pub fn hold_back(held: i64, recent: &Recent, rate: FrameRate) -> i64 {
    let period_ns = grid::alignment_ns(rate, 1);
    let Some(latest_ns) = recent.latest_ns.filter(|_| recent.stamped >= LEAST_FRAMES && period_ns > 0) else {
        return held;
    };
    // The frames the latest needed, rounded up: a frame that came after its
    // turn by any of a frame needs a whole one.
    let needed = latest_ns
        .div_euclid(period_ns)
        .saturating_add(i64::from(latest_ns.rem_euclid(period_ns) != 0))
        .saturating_add(HOLD_MARGIN_FRAMES)
        .max(0);

    if held == 0 {
        if recent.behind_ns().is_some() { needed } else { 0 }
    } else if latest_ns < -period_ns {
        0
    } else if needed > held || needed.saturating_add(1) < held {
        needed
    } else {
        held
    }
}

/// What the compositor's user is warned of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    /// Most of a window's frames came after their turn, the latest
    /// `behind_ns` after it.
    Late { behind_ns: i64 },
    /// Most of a window's frames had no stamp.
    Unstamped,
    /// Most of each window's frames were off the grid for [`OFF_GRID_NS`]
    /// straight, the farthest `farthest_ns` from its alignment point.
    OffGrid { farthest_ns: u64 },
}

/// Judges a stream window by window, and gives each warning once: lateness
/// once under each clock slide ([`Judge::restart_late`]), the others once for
/// the stream.
#[derive(Clone, Copy, Debug, Default)]
pub struct Judge {
    late_warned: bool,
    unstamped_warned: bool,
    off_grid_warned: bool,
    /// How long the stream has been off the grid, window after window.
    off_grid_for_ns: i64,
    /// The farthest a frame was off it in that time.
    farthest_ns: u64,
}

impl Judge {
    /// The clock slide changed, and the frames' turns with it: lateness is
    /// judged afresh, and warned of again.
    pub fn restart_late(&mut self) {
        self.late_warned = false;
    }

    /// Judges a window that took `span_ns` of the compositor's frames, and
    /// says what to warn of.
    pub fn window(&mut self, recent: &Recent, span_ns: i64) -> Vec<Warning> {
        let mut warnings = Vec::new();

        if let Some(behind_ns) = recent.behind_ns().filter(|_| !self.late_warned) {
            self.late_warned = true;
            warnings.push(Warning::Late { behind_ns });
        }
        if recent.unstamped() && !self.unstamped_warned {
            self.unstamped_warned = true;
            warnings.push(Warning::Unstamped);
        }
        match recent.off_grid() {
            Some(true) => {
                self.off_grid_for_ns = self.off_grid_for_ns.saturating_add(span_ns);
                self.farthest_ns = self.farthest_ns.max(recent.farthest_ns);
            }
            Some(false) => (self.off_grid_for_ns, self.farthest_ns) = (0, 0),
            // A window without enough frames says nothing either way.
            None => {}
        }
        if self.off_grid_for_ns >= OFF_GRID_NS && !self.off_grid_warned {
            self.off_grid_warned = true;
            warnings.push(Warning::OffGrid { farthest_ns: self.farthest_ns });
        }
        warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line at 1280x720 and 30 frames per second, 37.896 us, as the
    /// release test's OBS logs it, and well under it.
    const LINE_NS: u64 = 37_896;
    const ON_GRID_NS: i64 = 3_000;

    fn window(late_ns: impl IntoIterator<Item = i64>) -> Recent {
        let mut recent = Recent::default();
        for late in late_ns {
            recent.count(late > 0, late, ON_GRID_NS, Some(LINE_NS));
        }
        recent
    }

    /// `frames` stamped frames in time, `phase_ns` from the grid.
    fn at_phase(frames: u64, phase_ns: i64) -> Recent {
        let mut recent = Recent::default();
        for _ in 0..frames {
            recent.count(false, -1_000_000, phase_ns, Some(LINE_NS));
        }
        recent
    }

    #[test]
    fn a_line_is_as_long_as_gtf_makes_it() {
        let rate = FrameRate::new(30, 1).unwrap();
        assert_eq!(line_ns(1280, 720, rate), Some(LINE_NS));
    }

    #[test]
    fn a_stream_is_behind_where_most_of_its_frames_came_late() {
        // Every frame 1.9 to 2.5 s late, as with no slide.
        let all = window([1_900_000_000; 9].into_iter().chain([2_500_000_000]));
        assert_eq!(all.behind_ns(), Some(2_500_000_000));
        // Six of ten late.
        let most = window([10_000_000, 20_000_000, 5_000_000, 1, 1, 1, -1, -1, -1, -1]);
        assert_eq!(most.behind_ns(), Some(20_000_000));
    }

    #[test]
    fn a_stream_is_in_time_where_most_of_its_frames_came_in_time() {
        // Half late is not most.
        assert_eq!(window([30_000_000; 5].into_iter().chain([-1; 5])).behind_ns(), None);
        assert_eq!(window([-2_000_000_000; 20]).behind_ns(), None);
        // Too few to say.
        assert_eq!(window([2_000_000_000; 9]).behind_ns(), None);
        assert_eq!(Recent::default().behind_ns(), None);
    }

    #[test]
    fn the_slide_suggested_takes_the_stream_in_with_headroom() {
        const HOUR: i64 = -3_600_000_000_000;
        // 2.5 s late with no slide: -2.6 s.
        assert_eq!(slide_for(0, 2_500_000_000, HOUR), -2_600_000_000);
        // Rounded back to a tenth: 1.93 s late under -1.4 s, -3.43 s, -3.5 s.
        assert_eq!(slide_for(-1_400_000_000, 1_930_000_000, HOUR), -3_500_000_000);
        // No further back than the least slide.
        assert_eq!(slide_for(-3_599_000_000_000, 5_000_000_000, HOUR), HOUR);
    }

    /// 1/30 s, to the nanosecond, as the grid rounds it.
    const PERIOD_NS: i64 = 33_333_333;

    fn thirty() -> FrameRate {
        FrameRate::new(30, 1).unwrap()
    }

    #[test]
    fn a_stream_too_late_for_the_slide_is_held_back_by_as_much_as_it_needs() {
        // Every frame 1.9 to 2.5 s late: 75.000_000_75 frames, so 76, and one
        // more.
        let late = window([1_900_000_000; 9].into_iter().chain([2_500_000_000]));
        assert_eq!(hold_back(0, &late, thirty()), 77);
        // Measured by its turns by the slide, not as it's held back, so it
        // needs as much again.
        assert_eq!(hold_back(77, &late, thirty()), 77);
        // A stream late now and then isn't: those frames are let go.
        assert_eq!(hold_back(0, &window([30_000_000; 5].into_iter().chain([-1; 5])), thirty()), 0);
        // Too few to judge by changes nothing.
        assert_eq!(hold_back(0, &window([2_000_000_000; 9]), thirty()), 0);
        assert_eq!(hold_back(5, &window([2_000_000_000; 9]), thirty()), 5);
    }

    #[test]
    fn a_stream_held_back_follows_its_latest_frame_with_a_frame_to_spare() {
        // Later by any of a frame: a whole one more, at once.
        assert_eq!(hold_back(10, &window([10 * PERIOD_NS + 1; 10]), thirty()), 12);
        // Needing a frame fewer, it stays; two fewer, it follows.
        assert_eq!(hold_back(12, &window([10 * PERIOD_NS; 10]), thirty()), 12);
        assert_eq!(hold_back(12, &window([9 * PERIOD_NS; 10]), thirty()), 10);
        // In time for the slide by less than a frame, still a frame back.
        assert_eq!(hold_back(1, &window([-PERIOD_NS / 2; 10]), thirty()), 1);
        // Every frame more than a frame before its turn: not at all.
        assert_eq!(hold_back(1, &window([-PERIOD_NS - 1; 10]), thirty()), 0);
        assert_eq!(hold_back(30, &window([-PERIOD_NS - 1; 10]), thirty()), 0);
    }

    #[test]
    fn a_stream_without_stamps_is_unstamped() {
        let mut recent = Recent::default();
        for _ in 0..30 {
            recent.count_unstamped();
        }
        assert!(recent.unstamped());
        assert!(!window([-1; 30]).unstamped());
        // A few without, among many with, aren't most.
        let mut some = window([-1; 30]);
        some.count_unstamped();
        assert!(!some.unstamped());
    }

    #[test]
    fn a_frame_is_off_the_grid_past_a_line() {
        assert_eq!(at_phase(30, 37_896).off_grid(), Some(false));
        assert_eq!(at_phase(30, -37_897).off_grid(), Some(true));
        assert_eq!(at_phase(30, 15_200_000).farthest_ns, 15_200_000);
        assert_eq!(at_phase(9, 15_200_000).off_grid(), None);
        // Without a line to go by, never.
        let mut unknown = Recent::default();
        unknown.count(false, -1, 15_200_000, None);
        assert_eq!(unknown.off_grid, 0);
    }

    #[test]
    fn each_warning_is_given_once() {
        let mut judge = Judge::default();
        let late = window([2_000_000_000; 30]);
        assert_eq!(judge.window(&late, 2_000_000_000), [Warning::Late { behind_ns: 2_000_000_000 }]);
        assert_eq!(judge.window(&late, 2_000_000_000), []);
        // Again under a new slide.
        judge.restart_late();
        assert_eq!(judge.window(&late, 2_000_000_000), [Warning::Late { behind_ns: 2_000_000_000 }]);

        let mut unstamped = Recent::default();
        for _ in 0..30 {
            unstamped.count_unstamped();
        }
        assert_eq!(judge.window(&unstamped, 2_000_000_000), [Warning::Unstamped]);
        judge.restart_late();
        assert_eq!(judge.window(&unstamped, 2_000_000_000), []);
    }

    #[test]
    fn a_stream_is_warned_of_once_off_the_grid_for_long_enough() {
        let mut judge = Judge::default();
        let (off, on) = (at_phase(60, 4_000_000), at_phase(60, ON_GRID_NS));
        let span = 2_000_000_000;
        // A sender locking on: off for 80 s, then on.
        for _ in 0..40 {
            assert_eq!(judge.window(&off, span), []);
        }
        assert_eq!(judge.window(&on, span), []);
        // Off for 90 s straight, through a window too short to judge.
        for _ in 0..44 {
            assert_eq!(judge.window(&off, span), []);
        }
        assert_eq!(judge.window(&Recent::default(), span), []);
        assert_eq!(judge.window(&off, span), [Warning::OffGrid { farthest_ns: 4_000_000 }]);
        assert_eq!(judge.window(&off, span), []);
    }
}
