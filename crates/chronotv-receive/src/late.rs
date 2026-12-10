// SPDX-License-Identifier: AGPL-3.0-or-later

//! Whether a stream comes in time for the frames a compositor asks of it, and
//! how far back the compositor's clock would have to slide for it to
//! (AGENTS.md, "The clock slide"): a stream whose frames arrive after their
//! turn can't be shown in step with the compositor's own frames, whatever
//! its stamps say.

/// What came of a stream since it was last judged ([`crate::Receiver::recent`]):
/// a window of its own, apart from [`crate::Counts`], which count from its
/// start, so that a window can start over when the compositor's clock slide or
/// latency changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recent {
    /// Frames decoded with a stamp.
    pub stamped: u64,
    /// Those that came after their turn.
    pub late: u64,
    /// How long after its turn the latest of them came, in nanoseconds:
    /// negative where even the latest came before it.
    pub latest_ns: Option<i64>,
}

/// The fewest stamped frames a window is judged by.
pub const LEAST_STAMPED: u64 = 10;

/// What a suggested slide adds to how late the stream came, for the jitter a
/// window of a few seconds doesn't see, and the step it's rounded back to.
pub const HEADROOM_NS: i64 = 100_000_000;

impl Recent {
    /// Counts a frame that came `late_ns` after its turn (negative for one
    /// that came before it), and was `late`: its turn had been asked for.
    pub fn count(&mut self, late: bool, late_ns: i64) {
        self.stamped += 1;
        self.late += u64::from(late);
        self.latest_ns = Some(self.latest_ns.map_or(late_ns, |latest| latest.max(late_ns)));
    }

    /// How late the stream comes, in nanoseconds: how long after its turn
    /// the latest frame came, where most of the window's came after theirs.
    /// `None` where most came in time, or the window had too few to say.
    pub fn behind_ns(&self) -> Option<i64> {
        let most_late = self.stamped >= LEAST_STAMPED && self.late * 2 > self.stamped;

        most_late.then(|| self.latest_ns.unwrap_or(0).max(0))
    }
}

/// The clock slide that would take in a stream that comes `behind_ns` late
/// under the slide `slide_ns`: that much further back, and [`HEADROOM_NS`]
/// more, rounded back to [`HEADROOM_NS`], and no further back than `min_ns`.
pub fn slide_for(slide_ns: i64, behind_ns: i64, min_ns: i64) -> i64 {
    let back = slide_ns.saturating_sub(behind_ns).saturating_sub(HEADROOM_NS);

    (back.div_euclid(HEADROOM_NS).saturating_mul(HEADROOM_NS)).max(min_ns)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(late_ns: impl IntoIterator<Item = i64>) -> Recent {
        let mut recent = Recent::default();
        for late in late_ns {
            recent.count(late > 0, late);
        }
        recent
    }

    #[test]
    fn a_stream_is_behind_where_most_of_its_frames_came_late() {
        // Every frame 1.9 to 2.5 s late, as with no slide and no latency.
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
}
