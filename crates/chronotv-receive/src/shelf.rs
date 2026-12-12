// SPDX-License-Identifier: AGPL-3.0-or-later

//! Where a stream's decoded frames wait for their turn: each under the frame
//! of the compositor's grid that it belongs to, by its stamp, or, bypassed,
//! under the compositor's frame it comes to from when the first arrived
//! ([`Turns`]).

use std::collections::BTreeMap;
use std::time::Instant;

use chronotv_core::FrameRate;
use chronotv_core::bitstream::Stamp;
use chronotv_core::grid;

use crate::AHEAD;
use crate::judge::{self, Recent};

/// What has come of a stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Times the stream opened.
    pub connections: u64,
    /// Video packets read.
    pub packets: u64,
    /// Audio packets read.
    pub audio_packets: u64,
    /// Packets let go because they piled up: video while nobody asked for
    /// frames, and audio while no stamped frame said when it's heard.
    pub overflowed: u64,
    /// Packets the decoder refused.
    pub refused: u64,
    /// Frames decoded with a stamp.
    pub stamped: u64,
    /// Frames decoded without one, which have no place on the grid.
    pub unstamped: u64,
    /// Stamped frames decoded after their frame of the grid was asked for:
    /// they came too late for the latency asked of them.
    pub late: u64,
    /// Frames shelved that were never asked for: the compositor skipped
    /// their frame of the grid, or two of the stream's frames fell on one.
    pub unasked: u64,
    /// The least and the most time, in nanoseconds, between a frame's
    /// arrival and its turn, over every stamped frame: negative for a late
    /// one. The latency asked for could come down by the least of them.
    pub margin_ns: Option<(i64, i64)>,
    /// Blocks of audio decoded and timed.
    pub sounds: u64,
    /// Blocks of audio let go: whose time passed before they were taken, as
    /// a block's does that came too late, decoded without a time, or let go
    /// for room.
    pub late_sounds: u64,
}

/// How a stream's frames are given their turns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Turns {
    /// By their stamps: the frame of the grid each belongs to.
    #[default]
    Grid,
    /// From when the first frame arrives, and on by the stamps after it, as
    /// OBS's Media Source plays a stream from when it first decoded a frame,
    /// paced by its timestamps (AGENTS.md, "Receiving"), for evaluation: the
    /// first frame's turn comes [`AHEAD`] frames after the frame last asked
    /// for, which gives the decoder its room, and each frame's after it, by
    /// its place on the grid. Holds how far the stream's frames of the grid
    /// are from their turns, once the first has come.
    Arrival(Option<i64>),
}

/// A stream's decoded frames, by the frame of the grid each belongs to, or,
/// bypassed, by their turns ([`Turns`]).
pub struct Shelf<T> {
    frames: BTreeMap<i64, T>,
    turns: Turns,
    rate: Option<FrameRate>,
    /// The frame of the grid last asked for, and when.
    asked: Option<(i64, Instant)>,
    /// The newest frame decoded since the stream opened.
    newest: Option<i64>,
    pub counts: Counts,
    /// What came since the stream was last judged.
    pub recent: Recent,
}

impl<T> Default for Shelf<T> {
    fn default() -> Self {
        Self {
            frames: BTreeMap::new(),
            turns: Turns::Grid,
            rate: None,
            asked: None,
            newest: None,
            counts: Counts::default(),
            recent: Recent::default(),
        }
    }
}

/// `later - earlier`, in nanoseconds.
fn since(earlier: Instant, later: Instant) -> i64 {
    let ns = |d: std::time::Duration| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX);
    if later >= earlier { ns(later - earlier) } else { -ns(earlier - later) }
}

impl<T> Shelf<T> {
    /// A shelf that gives frames their turns from when the first arrives,
    /// rather than by their stamps ([`Turns::Arrival`]).
    pub fn bypassed() -> Self {
        Self { turns: Turns::Arrival(None), ..Self::default() }
    }

    /// The frame for one frame of the grid at `rate`, asked for at `now`.
    /// Every frame before it is let go.
    pub fn ask(&mut self, rate: FrameRate, index: i64, now: Instant) -> Option<T> {
        if self.rate != Some(rate) {
            // Frames placed on another rate's grid have no place on this one.
            self.frames.clear();
            self.newest = None;
            self.rate = Some(rate);
            self.start_turns_again();
        }
        self.asked = Some((index, now));
        let kept = self.frames.split_off(&index);
        self.counts.unasked += self.frames.len() as u64;
        self.frames = kept;
        self.frames.remove(&index)
    }

    /// Whether the decoder should go on: until it's [`AHEAD`] frames past
    /// the one last asked for, and not at all before the first is.
    pub fn wants_more(&self) -> bool {
        match (self.asked, self.newest) {
            (Some((asked, _)), Some(newest)) => newest < asked.saturating_add(AHEAD),
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    /// Where a frame of `size` that arrived at `arrived` goes, by its stamp:
    /// the frame of the grid it belongs to, or `None` for a frame without a
    /// stamp, and for one whose turn has passed.
    pub fn place(&mut self, stamp: Option<&Stamp>, (width, height): (u32, u32), arrived: Instant) -> Option<i64> {
        let (Some(rate), Some((asked, asked_at))) = (self.rate, self.asked) else { return None };
        let Some(ptp_ns) = stamp.and_then(|stamp| grid::ptp_ns_from_misp(stamp.misp_us)) else {
            self.counts.unstamped += 1;
            self.recent.count_unstamped();
            return None;
        };
        let grid::Position { index, phase_ns } = grid::position(rate, ptp_ns);
        let index = match &mut self.turns {
            Turns::Grid => index,
            Turns::Arrival(shift) => index.saturating_sub(*shift.get_or_insert(index - asked.saturating_add(AHEAD))),
        };
        self.counts.stamped += 1;
        self.newest = Some(self.newest.map_or(index, |newest| newest.max(index)));

        // Its turn comes as many frames after the one last asked for as its
        // index is past that one's.
        let period_ns = i128::from(rate.den()) * 1_000_000_000 / i128::from(rate.num());
        let turn_ns = i64::try_from(i128::from(index.saturating_sub(asked)) * period_ns).unwrap_or(i64::MAX);
        let margin = turn_ns.saturating_sub(since(asked_at, arrived));
        self.counts.margin_ns =
            Some(self.counts.margin_ns.map_or((margin, margin), |(least, most)| (least.min(margin), most.max(margin))));

        let late = index <= asked;
        self.recent.count(late, margin.saturating_neg(), phase_ns, judge::line_ns(width, height, rate));
        if late {
            self.counts.late += 1;
            return None;
        }
        Some(index)
    }

    /// The alignment point of the frame of the grid last asked for, in
    /// nanoseconds of the PTP time that frames are asked for by.
    pub fn asked_ptp_ns(&self) -> Option<i64> {
        Some(grid::alignment_ns(self.rate?, self.asked?.0))
    }

    /// When the instant a stamp carries is shown, in nanoseconds of the PTP
    /// time that frames are asked for by: at the stamp, by the grid, or,
    /// bypassed, as many frames from it as the stream's frames are from their
    /// turns. `None` before a frame is asked for, and, bypassed, before the
    /// first is placed.
    pub fn shown_ptp_ns(&self, stamp: &Stamp) -> Option<i64> {
        let rate = self.rate?;
        let ptp_ns = grid::ptp_ns_from_misp(stamp.misp_us)?;
        match self.turns {
            Turns::Grid => Some(ptp_ns),
            Turns::Arrival(shift) => Some(ptp_ns.saturating_sub(grid::alignment_ns(rate, shift?))),
        }
    }

    /// Shelves a frame. A second for the same frame of the grid takes the
    /// first's place.
    pub fn put(&mut self, index: i64, frame: T) {
        if self.frames.insert(index, frame).is_some() {
            self.counts.unasked += 1;
        }
    }

    /// The stream opened again: what's decoded from here on is counted from
    /// its own first frame. Bypassed, its turns start again from that frame,
    /// and the frames shelved for the old ones go.
    pub fn restart(&mut self) {
        self.newest = None;
        if matches!(self.turns, Turns::Arrival(_)) {
            self.counts.unasked += self.frames.len() as u64;
            self.frames.clear();
            self.start_turns_again();
        }
    }

    /// Bypassed, the next frame placed sets the turns again.
    fn start_turns_again(&mut self) {
        if let Turns::Arrival(shift) = &mut self.turns {
            *shift = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chronotv_core::timestamp::TAI_MINUS_MISP_US;

    use super::*;

    fn rate() -> FrameRate {
        FrameRate::new(30, 1).unwrap()
    }

    /// The stamp of a frame rendered `off_us` after the alignment point of
    /// the grid's frame `index`, at 30 frames per second.
    fn stamp(index: i64, off_us: i64) -> Stamp {
        let ptp_us = index * 1_000_000 / 30 + off_us;
        Stamp { status: 0x9f, misp_us: u64::try_from(ptp_us - TAI_MINUS_MISP_US).unwrap(), time_code: None }
    }

    const FIRST: i64 = 53_000_000_000;

    /// A stream's frame size.
    const SIZE: (u32, u32) = (640, 360);

    #[test]
    fn nothing_is_decoded_until_a_frame_is_asked_for() {
        let mut shelf = Shelf::<u8>::default();
        let now = Instant::now();
        assert!(!shelf.wants_more());
        assert_eq!(shelf.place(Some(&stamp(FIRST, 0)), SIZE, now), None);
        assert_eq!(shelf.counts, Counts::default());

        assert_eq!(shelf.ask(rate(), FIRST, now), None);
        assert!(shelf.wants_more());
    }

    #[test]
    fn each_frame_is_handed_out_for_its_own_frame_of_the_grid_only() {
        let mut shelf = Shelf::default();
        let start = Instant::now();
        assert_eq!(shelf.ask(rate(), FIRST, start), None);

        // Frames up to a third of a frame off the grid, either way.
        for (k, off_us) in [(1, 0), (2, 11_000), (3, -11_000)] {
            let index = shelf.place(Some(&stamp(FIRST + k, off_us)), SIZE, start).unwrap();
            assert_eq!(index, FIRST + k);
            shelf.put(index, k);
        }
        let frame = Duration::from_nanos(33_333_333);
        assert_eq!(shelf.ask(rate(), FIRST + 1, start + frame), Some(1));
        assert_eq!(shelf.ask(rate(), FIRST + 1, start + frame), None);
        assert_eq!(shelf.ask(rate(), FIRST + 3, start + 3 * frame), Some(3));
        // Frame 2's turn was skipped.
        assert_eq!(shelf.counts.unasked, 1);
        assert_eq!(shelf.counts.stamped, 3);
        assert_eq!(shelf.counts.late, 0);
    }

    #[test]
    fn the_decoder_stays_a_few_frames_ahead() {
        let mut shelf = Shelf::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        for k in 1..=AHEAD {
            assert!(shelf.wants_more(), "before frame {k}");
            let index = shelf.place(Some(&stamp(FIRST + k, 0)), SIZE, now).unwrap();
            shelf.put(index, ());
        }
        assert!(!shelf.wants_more());
        shelf.ask(rate(), FIRST + 1, now);
        assert!(shelf.wants_more());
    }

    #[test]
    fn a_frame_that_comes_after_its_turn_is_late_and_one_without_a_stamp_has_no_place() {
        let mut shelf = Shelf::<()>::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        assert_eq!(shelf.place(Some(&stamp(FIRST, 0)), SIZE, now), None);
        assert_eq!(shelf.place(Some(&stamp(FIRST - 5, 0)), SIZE, now), None);
        assert_eq!(shelf.place(None, SIZE, now), None);
        assert_eq!((shelf.counts.late, shelf.counts.unstamped, shelf.counts.stamped), (2, 1, 2));
        // The window counts them too, by how late they came.
        assert_eq!((shelf.recent.stamped, shelf.recent.late, shelf.recent.latest_ns), (2, 2, Some(5 * 33_333_333)));
    }

    #[test]
    fn the_margin_is_the_time_between_a_frames_arrival_and_its_turn() {
        let mut shelf = Shelf::<()>::default();
        let asked_at = Instant::now();
        shelf.ask(rate(), FIRST, asked_at);
        // Three frames ahead, arrived 10 ms after the last frame was asked
        // for: 100 ms to its turn, less those 10.
        shelf.place(Some(&stamp(FIRST + 3, 0)), SIZE, asked_at + Duration::from_millis(10));
        // Two frames behind, arrived then too.
        shelf.place(Some(&stamp(FIRST - 2, 0)), SIZE, asked_at + Duration::from_millis(10));
        let (least, most) = shelf.counts.margin_ns.unwrap();
        assert_eq!(most, 3 * 33_333_333 - 10_000_000);
        assert_eq!(least, -2 * 33_333_333 - 10_000_000);
    }

    /// Bypassed, the first frame's turn comes AHEAD frames after the frame
    /// last asked for, wherever it falls on the grid, and each one after it
    /// comes by its stamp's distance from the first.
    #[test]
    fn bypassed_frames_take_their_turns_from_the_first_to_arrive() {
        let mut shelf = Shelf::bypassed();
        let now = Instant::now();
        // The compositor's frames are nowhere near the stream's on the grid.
        let asked = 1_000;
        assert_eq!(shelf.ask(rate(), asked, now), None);
        assert!(shelf.wants_more());
        for (k, off_us) in [(0, 0), (1, 9_000), (2, -9_000)] {
            let index = shelf.place(Some(&stamp(FIRST + k, off_us)), SIZE, now).unwrap();
            assert_eq!(index, asked + AHEAD + k);
            shelf.put(index, k);
        }
        assert_eq!(shelf.ask(rate(), asked + AHEAD, now), Some(0));
        assert_eq!(shelf.ask(rate(), asked + AHEAD + 2, now), Some(2));
        assert_eq!((shelf.counts.late, shelf.counts.unasked), (0, 1));
    }

    /// Bypassed, a stream that opens again takes its turns from its new first
    /// frame, and a new rate does too.
    #[test]
    fn a_bypassed_stream_that_opens_again_starts_its_turns_again() {
        let mut shelf = Shelf::bypassed();
        let now = Instant::now();
        shelf.ask(rate(), 1_000, now);
        let index = shelf.place(Some(&stamp(FIRST, 0)), SIZE, now).unwrap();
        shelf.put(index, ());
        shelf.restart();
        shelf.ask(rate(), 2_000, now);
        assert_eq!(shelf.place(Some(&stamp(FIRST + 500, 0)), SIZE, now), Some(2_000 + AHEAD));
        assert_eq!(shelf.counts.unasked, 1);
        shelf.ask(FrameRate::new(60, 1).unwrap(), 3_000, now);
        assert_eq!(shelf.place(Some(&stamp(FIRST + 900, 0)), SIZE, now), Some(3_000 + AHEAD));
    }

    /// By the grid, a stamp's instant is shown at the stamp; bypassed, as
    /// far from it as the frames are moved to their turns.
    #[test]
    fn a_stamp_is_shown_at_its_own_time_or_where_its_turn_moved_it() {
        let ptp_ns = |index: i64, off_us: i64| (index * 1_000_000 / 30 + off_us) * 1000;
        let now = Instant::now();

        let mut shelf = Shelf::<()>::default();
        assert_eq!(shelf.shown_ptp_ns(&stamp(FIRST, 0)), None);
        shelf.ask(rate(), FIRST, now);
        assert_eq!(shelf.asked_ptp_ns(), Some(grid::alignment_ns(rate(), FIRST)));
        assert_eq!(shelf.shown_ptp_ns(&stamp(FIRST + 3, 250)), Some(ptp_ns(FIRST + 3, 250)));

        let mut shelf = Shelf::<()>::bypassed();
        let asked = 1_000;
        shelf.ask(rate(), asked, now);
        assert_eq!(shelf.shown_ptp_ns(&stamp(FIRST, 0)), None);
        shelf.place(Some(&stamp(FIRST, 0)), SIZE, now);
        // The first frame's turn is AHEAD frames past the one asked for. A
        // stamp holds whole microseconds, which the grid's 30 fps doesn't.
        let shown = shelf.shown_ptp_ns(&stamp(FIRST + 3, 250)).unwrap();
        assert!((shown - (grid::alignment_ns(rate(), asked + AHEAD + 3) + 250_000)).abs() < 1000, "{shown}");
    }

    #[test]
    fn another_rate_starts_the_shelf_over() {
        let mut shelf = Shelf::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        let index = shelf.place(Some(&stamp(FIRST + 1, 0)), SIZE, now).unwrap();
        shelf.put(index, ());
        assert_eq!(shelf.ask(FrameRate::new(60, 1).unwrap(), FIRST + 1, now), None);
        assert!(shelf.wants_more());
    }
}
