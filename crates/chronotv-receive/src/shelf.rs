// SPDX-License-Identifier: AGPL-3.0-or-later

//! Where a stream's decoded frames wait for their turn: each under the frame
//! of the compositor's grid that it belongs to, by its stamp, or, bypassed,
//! under the compositor's frame it comes to from when the first arrived
//! ([`Turns`]). A stream too late for the compositor's clock slide is held
//! back past its turns by the grid, so that it plays all the same
//! ([`Shelf::hold_back`]). A frame without a stamp is shown all the same, by
//! its timestamp, as the audio is timed ([`Shelf::origin_ns`]).

use std::collections::BTreeMap;
use std::time::Instant;

use chronotv_core::FrameRate;
use chronotv_core::bitstream::Stamp;
use chronotv_core::grid;

use crate::AHEAD;
use crate::judge::{self, Recent};

/// How long after it arrived a frame without a stamp may take its turn, at
/// most: past it, the frames' turns start again from that frame
/// ([`Shelf::origin_ns`]). It's libobs's `MAX_TS_VAR`, 2 s, past which
/// libobs starts an asynchronous source's timing over
/// (`libobs/obs-source.c`).
const RESTART_NS: i64 = 2_000_000_000;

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
    /// frames, and audio while no frame said when it's heard.
    pub overflowed: u64,
    /// Packets the decoder refused.
    pub refused: u64,
    /// Frames decoded with a stamp.
    pub stamped: u64,
    /// Frames decoded without one, which have no place on the grid, and take
    /// their turns by their timestamps instead ([`Shelf::origin_ns`]).
    pub unstamped: u64,
    /// Times the turns of frames without a stamp started from a frame's
    /// arrival: at the first, where no stamped frame had come, and at each
    /// that came after its turn or too long before it.
    pub unstamped_starts: u64,
    /// Stamped frames decoded after their frame of the grid was asked for:
    /// they came too late for the latency asked of them.
    pub late: u64,
    /// Of those, the frames shown all the same, as the stream was held back
    /// past its turns ([`Shelf::hold_back`]).
    pub shown_late: u64,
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
    /// How many frames the stream is held back past its turns by the grid
    /// ([`Shelf::hold_back`]): each frame is shown in the compositor's frame
    /// that many after the one it belongs to.
    held: i64,
    rate: Option<FrameRate>,
    /// The frame of the grid last asked for, and when.
    asked: Option<(i64, Instant)>,
    /// The newest frame decoded since the stream opened.
    newest: Option<i64>,
    /// When a timestamp of 0 is shown, in nanoseconds of the PTP time that
    /// frames are asked for by, so that a timestamp is shown at this plus
    /// itself: where the latest stamped frame's timestamp was shown, or,
    /// without one, from when a frame without a stamp arrived. A frame
    /// without a stamp takes its turn by it, as the audio does
    /// (`audio::Sounds`), so a stream without stamps plays as OBS's Media
    /// Source plays one, from when its first frame arrived, paced by its
    /// timestamps (AGENTS.md, "Receiving"). `None` until a frame is placed,
    /// and again once the stream opens again.
    origin_ns: Option<i64>,
    pub counts: Counts,
    /// What came since the stream was last judged.
    pub recent: Recent,
}

impl<T> Default for Shelf<T> {
    fn default() -> Self {
        Self {
            frames: BTreeMap::new(),
            turns: Turns::Grid,
            held: 0,
            rate: None,
            asked: None,
            newest: None,
            origin_ns: None,
            counts: Counts::default(),
            recent: Recent::default(),
        }
    }
}

/// A frame's period at `rate`, in nanoseconds.
fn period_ns(rate: FrameRate) -> i128 {
    i128::from(rate.den()) * 1_000_000_000 / i128::from(rate.num())
}

/// How long from the frame last asked for, at `rate`, until the turn of the
/// one `frames` after it, in nanoseconds.
fn turn_ns(rate: FrameRate, frames: i64) -> i64 {
    i64::try_from(i128::from(frames) * period_ns(rate)).unwrap_or(i64::MAX)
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

    /// The frame for one frame of the grid at `rate`, asked for at `now`:
    /// the stream's frame of that index, or, held back, of the one as many
    /// frames before it. Every frame before it is let go.
    pub fn ask(&mut self, rate: FrameRate, index: i64, now: Instant) -> Option<T> {
        if self.rate != Some(rate) {
            // Frames placed on another rate's grid have no place on this one,
            // and a count of another rate's frames holds nothing back.
            self.frames.clear();
            self.newest = None;
            self.held = 0;
            self.rate = Some(rate);
            self.start_turns_again();
        }
        self.asked = Some((index, now));
        let shown = index.saturating_sub(self.held);
        let kept = self.frames.split_off(&shown);
        self.counts.unasked += self.frames.len() as u64;
        self.frames = kept;
        self.frames.remove(&shown)
    }

    /// Whether the decoder should go on: until it's [`AHEAD`] frames past
    /// the one shown in the frame last asked for, and not at all before the
    /// first is.
    pub fn wants_more(&self) -> bool {
        match (self.asked, self.newest) {
            (Some((asked, _)), Some(newest)) => newest < asked.saturating_sub(self.held).saturating_add(AHEAD),
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    /// Holds the stream back `frames` frames past its turns by the grid, or
    /// not at all for 0: a stream that comes too late for the compositor's
    /// clock slide is shown all the same, as close to its turns as it comes
    /// (`judge::hold_back`). Each frame is still shown in a frame of its own,
    /// in order, so the picture holds as the stream is held back further,
    /// and skips as it's let forward. Bypassed, it does nothing, since the
    /// frames take their turns from the first to arrive, and so it does
    /// before a frame is asked for. Comes with how far the frames' turns
    /// moved, in nanoseconds, for the audio to move with them, as the turns
    /// of frames without a stamp do.
    pub fn hold_back(&mut self, frames: i64) -> i64 {
        let Some(rate) = self.rate.filter(|_| self.turns == Turns::Grid) else { return 0 };
        let frames = frames.max(0);
        let moved = grid::alignment_ns(rate, frames).saturating_sub(grid::alignment_ns(rate, self.held));

        self.held = frames;
        if let Some(origin_ns) = &mut self.origin_ns {
            *origin_ns = origin_ns.saturating_add(moved);
        }
        moved
    }

    /// How many frames the stream is held back past its turns by the grid
    /// ([`Shelf::hold_back`]).
    pub const fn held_back(&self) -> i64 {
        self.held
    }

    /// Where a frame of `size`, with the timestamp `pts_ns` in nanoseconds,
    /// that arrived at `arrived` goes, by its stamp: the frame of the grid it
    /// belongs to, or `None` for one whose turn has passed, unless the stream
    /// is held back far enough that the frame it's shown in hasn't. Its
    /// lateness is counted by its turn alone, held back or not, since that's
    /// what the clock slide answers for. A frame without a stamp goes by its
    /// timestamp instead ([`Shelf::origin_ns`]), and `None` without either.
    pub fn place(
        &mut self,
        stamp: Option<&Stamp>,
        pts_ns: Option<i64>,
        (width, height): (u32, u32),
        arrived: Instant,
    ) -> Option<i64> {
        let (Some(rate), Some((asked, asked_at))) = (self.rate, self.asked) else { return None };
        let Some(ptp_ns) = stamp.and_then(|stamp| grid::ptp_ns_from_misp(stamp.misp_us)) else {
            self.counts.unstamped += 1;
            self.recent.count_unstamped();
            return self.place_unstamped(rate, (asked, asked_at), pts_ns?, arrived);
        };
        let grid::Position { index, phase_ns } = grid::position(rate, ptp_ns);
        let index = match &mut self.turns {
            Turns::Grid => index,
            Turns::Arrival(shift) => index.saturating_sub(*shift.get_or_insert(index - asked.saturating_add(AHEAD))),
        };
        self.counts.stamped += 1;
        self.newest = Some(self.newest.map_or(index, |newest| newest.max(index)));
        // Its timestamp is shown where its stamp is, late or not.
        if let (Some(pts_ns), Some(shown_ns)) = (pts_ns, self.shown_at(rate, ptp_ns)) {
            self.origin_ns = Some(shown_ns.saturating_sub(pts_ns));
        }

        // Its turn comes as many frames after the one last asked for as its
        // index is past that one's.
        let margin = turn_ns(rate, index.saturating_sub(asked)).saturating_sub(since(asked_at, arrived));
        self.counts.margin_ns =
            Some(self.counts.margin_ns.map_or((margin, margin), |(least, most)| (least.min(margin), most.max(margin))));

        let late = index <= asked;
        self.recent.count(late, margin.saturating_neg(), phase_ns, judge::line_ns(width, height, rate));
        if late {
            self.counts.late += 1;
        }
        // Held back, the frame it's shown in may still be to come.
        if index <= asked.saturating_sub(self.held) {
            return None;
        }
        if late {
            self.counts.shown_late += 1;
        }
        Some(index)
    }

    /// Where a frame without a stamp goes, by its timestamp, `pts_ns`: the
    /// compositor's frame nearest to where it's shown ([`Shelf::origin_ns`]),
    /// less as many frames as the stream is held back. Where nothing has
    /// said where timestamps are shown yet, or the frame's turn has passed,
    /// or would come more than [`RESTART_NS`] after it arrived, as when the
    /// stream's timestamps jump, or its clock runs slower or faster than the
    /// compositor's, its turn comes [`AHEAD`] frames after the frame last
    /// asked for, as the first stamped frame's does bypassed, and the frames
    /// after it take theirs from it.
    fn place_unstamped(
        &mut self,
        rate: FrameRate,
        (asked, asked_at): (i64, Instant),
        pts_ns: i64,
        arrived: Instant,
    ) -> Option<i64> {
        // The compositor's frame it's shown in, if that's still to come, and
        // not too long after it arrived.
        let fits = |origin_ns: i64| {
            let shown_in = grid::position(rate, origin_ns.saturating_add(pts_ns)).index;
            let margin = turn_ns(rate, shown_in.saturating_sub(asked)).saturating_sub(since(asked_at, arrived));
            (shown_in > asked && margin <= RESTART_NS).then_some(shown_in)
        };
        let shown_in = self.origin_ns.and_then(fits).unwrap_or_else(|| {
            let shown_in = asked.saturating_add(AHEAD);
            self.origin_ns = Some(grid::alignment_ns(rate, shown_in).saturating_sub(pts_ns));
            self.counts.unstamped_starts += 1;
            shown_in
        });
        let index = shown_in.saturating_sub(self.held);
        self.newest = Some(self.newest.map_or(index, |newest| newest.max(index)));
        Some(index)
    }

    /// The alignment point of the frame of the grid last asked for, in
    /// nanoseconds of the PTP time that frames are asked for by.
    pub fn asked_ptp_ns(&self) -> Option<i64> {
        Some(grid::alignment_ns(self.rate?, self.asked?.0))
    }

    /// When the instant `ptp_ns`, a stamp's, is shown, in nanoseconds of the
    /// PTP time that frames are asked for by: at itself, by the grid, as many
    /// frames after it as the stream is held back, or, bypassed, as many
    /// frames from it as the stream's frames are from their turns. `None`,
    /// bypassed, before the first stamped frame is placed.
    fn shown_at(&self, rate: FrameRate, ptp_ns: i64) -> Option<i64> {
        match self.turns {
            Turns::Grid => Some(ptp_ns.saturating_add(grid::alignment_ns(rate, self.held))),
            Turns::Arrival(shift) => Some(ptp_ns.saturating_sub(grid::alignment_ns(rate, shift?))),
        }
    }

    /// When the timestamp `pts_ns` of the frame last placed is shown, in
    /// nanoseconds of the PTP time that frames are asked for by, for the
    /// audio to be timed by ([`Shelf::origin_ns`]). `None` until a frame is
    /// placed.
    pub fn shown_ptp_ns(&self, pts_ns: i64) -> Option<i64> {
        Some(self.origin_ns?.saturating_add(pts_ns))
    }

    /// Shelves a frame. A second for the same frame of the grid takes the
    /// first's place.
    pub fn put(&mut self, index: i64, frame: T) {
        if self.frames.insert(index, frame).is_some() {
            self.counts.unasked += 1;
        }
    }

    /// The stream opened again: what's decoded from here on is counted from
    /// its own first frame, and its timestamps start over. Bypassed, its
    /// turns start again from that frame, and the frames shelved for the old
    /// ones go.
    pub fn restart(&mut self) {
        self.newest = None;
        self.origin_ns = None;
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
        assert_eq!(shelf.place(Some(&stamp(FIRST, 0)), None, SIZE, now), None);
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
            let index = shelf.place(Some(&stamp(FIRST + k, off_us)), None, SIZE, start).unwrap();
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
            let index = shelf.place(Some(&stamp(FIRST + k, 0)), None, SIZE, now).unwrap();
            shelf.put(index, ());
        }
        assert!(!shelf.wants_more());
        shelf.ask(rate(), FIRST + 1, now);
        assert!(shelf.wants_more());
    }

    #[test]
    fn a_frame_that_comes_after_its_turn_is_late_and_one_without_a_stamp_or_a_timestamp_has_no_place() {
        let mut shelf = Shelf::<()>::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        assert_eq!(shelf.place(Some(&stamp(FIRST, 0)), None, SIZE, now), None);
        assert_eq!(shelf.place(Some(&stamp(FIRST - 5, 0)), None, SIZE, now), None);
        assert_eq!(shelf.place(None, None, SIZE, now), None);
        assert_eq!((shelf.counts.late, shelf.counts.unstamped, shelf.counts.stamped), (2, 1, 2));
        // The window counts them too, by how late they came.
        assert_eq!((shelf.recent.stamped, shelf.recent.late, shelf.recent.latest_ns), (2, 2, Some(5 * 33_333_333)));
    }

    /// Held back, a frame that came after its turn is shown all the same, as
    /// many frames after it as the stream is held back, and still counted
    /// late, as the clock slide answers for its turn.
    #[test]
    fn a_stream_held_back_shows_frames_that_came_after_their_turn() {
        let mut shelf = Shelf::default();
        let now = Instant::now();
        // Nothing is held back before a frame is asked for.
        assert_eq!(shelf.hold_back(3), 0);
        assert_eq!(shelf.held_back(), 0);
        shelf.ask(rate(), FIRST, now);
        assert_eq!(shelf.hold_back(3), grid::alignment_ns(rate(), 3));
        assert_eq!(shelf.held_back(), 3);

        // Two frames after its turn: shown three on, in the frame after the
        // one asked for.
        assert_eq!(shelf.place(Some(&stamp(FIRST - 2, 0)), None, SIZE, now), Some(FIRST - 2));
        shelf.put(FIRST - 2, 'a');
        // Three after: the frame it'd be shown in is the one asked for.
        assert_eq!(shelf.place(Some(&stamp(FIRST - 3, 0)), None, SIZE, now), None);
        assert_eq!((shelf.counts.late, shelf.counts.shown_late, shelf.recent.late), (2, 1, 2));
        assert_eq!(shelf.ask(rate(), FIRST + 1, now), Some('a'));

        // The decoder stays AHEAD frames past the frame shown, not the one
        // asked for.
        for k in -1..=AHEAD - 2 {
            assert!(shelf.wants_more(), "before frame {k}");
            let index = shelf.place(Some(&stamp(FIRST + k, 0)), None, SIZE, now).unwrap();
            shelf.put(index, 'b');
        }
        assert!(!shelf.wants_more());
    }

    /// Held back further, the picture holds; let forward, it skips; and
    /// either way, the frames' turns move by as much as it's said.
    #[test]
    fn holding_back_further_holds_the_picture_and_less_skips_it() {
        let mut shelf = Shelf::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        for k in 1..=5 {
            let index = shelf.place(Some(&stamp(FIRST + k, 0)), None, SIZE, now).unwrap();
            shelf.put(index, k);
        }
        assert_eq!(shelf.ask(rate(), FIRST + 1, now), Some(1));
        assert_eq!(shelf.hold_back(2), grid::alignment_ns(rate(), 2));
        assert_eq!(shelf.ask(rate(), FIRST + 2, now), None);
        assert_eq!(shelf.ask(rate(), FIRST + 3, now), None);
        assert_eq!(shelf.ask(rate(), FIRST + 4, now), Some(2));
        // A frame less: frame 3's turn is skipped.
        assert_eq!(shelf.hold_back(1), grid::alignment_ns(rate(), 1) - grid::alignment_ns(rate(), 2));
        assert_eq!(shelf.ask(rate(), FIRST + 5, now), Some(4));
        assert_eq!(shelf.counts.unasked, 1);
        // Never less than not at all.
        assert_eq!(shelf.hold_back(-4), -grid::alignment_ns(rate(), 1));
        assert_eq!(shelf.ask(rate(), FIRST + 5, now), Some(5));
        // Another rate starts it over, held back by nothing.
        shelf.hold_back(7);
        shelf.ask(FrameRate::new(60, 1).unwrap(), FIRST, now);
        assert_eq!(shelf.held_back(), 0);
    }

    /// Bypassed, frames take their turns from the first to arrive, which
    /// nothing holds back.
    #[test]
    fn a_bypassed_stream_is_never_held_back() {
        let mut shelf = Shelf::<()>::bypassed();
        shelf.ask(rate(), 1_000, Instant::now());
        assert_eq!(shelf.hold_back(5), 0);
        assert_eq!(shelf.held_back(), 0);
    }

    #[test]
    fn the_margin_is_the_time_between_a_frames_arrival_and_its_turn() {
        let mut shelf = Shelf::<()>::default();
        let asked_at = Instant::now();
        shelf.ask(rate(), FIRST, asked_at);
        // Three frames ahead, arrived 10 ms after the last frame was asked
        // for: 100 ms to its turn, less those 10.
        shelf.place(Some(&stamp(FIRST + 3, 0)), None, SIZE, asked_at + Duration::from_millis(10));
        // Two frames behind, arrived then too.
        shelf.place(Some(&stamp(FIRST - 2, 0)), None, SIZE, asked_at + Duration::from_millis(10));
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
            let index = shelf.place(Some(&stamp(FIRST + k, off_us)), None, SIZE, now).unwrap();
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
        let index = shelf.place(Some(&stamp(FIRST, 0)), None, SIZE, now).unwrap();
        shelf.put(index, ());
        shelf.restart();
        shelf.ask(rate(), 2_000, now);
        assert_eq!(shelf.place(Some(&stamp(FIRST + 500, 0)), None, SIZE, now), Some(2_000 + AHEAD));
        assert_eq!(shelf.counts.unasked, 1);
        shelf.ask(FrameRate::new(60, 1).unwrap(), 3_000, now);
        assert_eq!(shelf.place(Some(&stamp(FIRST + 900, 0)), None, SIZE, now), Some(3_000 + AHEAD));
    }

    /// A stream's timestamps, in nanoseconds: its frame `k`'s, at 30 frames
    /// per second, counted from anything at all.
    fn pts_ns(k: i64) -> i64 {
        7_000_000_000 + k * 33_333_333
    }

    /// By the grid, a stamped frame's timestamp is shown at its stamp, and
    /// any other as far from it; held back, as many frames later; bypassed,
    /// as far from it as the frames are moved to their turns.
    #[test]
    fn a_timestamp_is_shown_where_the_latest_stamped_frame_puts_it() {
        let ptp_ns = |index: i64, off_us: i64| (index * 1_000_000 / 30 + off_us) * 1000;
        let now = Instant::now();

        let mut shelf = Shelf::<()>::default();
        assert_eq!(shelf.shown_ptp_ns(pts_ns(0)), None);
        shelf.ask(rate(), FIRST, now);
        assert_eq!(shelf.asked_ptp_ns(), Some(grid::alignment_ns(rate(), FIRST)));
        shelf.place(Some(&stamp(FIRST + 3, 250)), Some(pts_ns(3)), SIZE, now);
        assert_eq!(shelf.shown_ptp_ns(pts_ns(3)), Some(ptp_ns(FIRST + 3, 250)));
        assert_eq!(shelf.shown_ptp_ns(pts_ns(5)), Some(ptp_ns(FIRST + 3, 250) + 2 * 33_333_333));
        // Held back, as many frames after it, as the stamped frames placed
        // from then on say too.
        shelf.hold_back(2);
        let held_ns = grid::alignment_ns(rate(), 2);
        assert_eq!(shelf.shown_ptp_ns(pts_ns(3)), Some(ptp_ns(FIRST + 3, 250) + held_ns));
        shelf.place(Some(&stamp(FIRST + 4, 250)), Some(pts_ns(4)), SIZE, now);
        assert_eq!(shelf.shown_ptp_ns(pts_ns(4)), Some(ptp_ns(FIRST + 4, 250) + held_ns));

        let mut shelf = Shelf::<()>::bypassed();
        let asked = 1_000;
        shelf.ask(rate(), asked, now);
        shelf.place(Some(&stamp(FIRST, 0)), Some(pts_ns(0)), SIZE, now);
        // The first frame's turn is AHEAD frames past the one asked for. A
        // stamp holds whole microseconds, which the grid's 30 fps doesn't.
        let shown = shelf.shown_ptp_ns(pts_ns(3)).unwrap();
        assert!((shown - grid::alignment_ns(rate(), asked + AHEAD + 3)).abs() < 1000, "{shown}");
    }

    /// Without stamps, the first frame's turn comes AHEAD frames after the
    /// frame last asked for, and each one after it comes by its timestamp's
    /// distance from the first, to the nearest frame; a frame with neither
    /// has no place.
    #[test]
    fn frames_without_a_stamp_take_their_turns_by_their_timestamps() {
        let mut shelf = Shelf::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        assert!(shelf.wants_more());
        for (k, jitter_ns) in [(0, 0), (1, 9_000_000), (2, -9_000_000)] {
            let index = shelf.place(None, Some(pts_ns(k) + jitter_ns), SIZE, now).unwrap();
            assert_eq!(index, FIRST + AHEAD + k);
            shelf.put(index, k);
        }
        assert!(!shelf.wants_more());
        assert_eq!(shelf.place(None, None, SIZE, now), None);
        assert_eq!((shelf.counts.unstamped, shelf.counts.unstamped_starts, shelf.counts.stamped), (4, 1, 0));
        assert_eq!((shelf.recent.unstamped, shelf.recent.stamped), (4, 0));
        assert_eq!(shelf.ask(rate(), FIRST + AHEAD, now), Some(0));
        assert_eq!(shelf.ask(rate(), FIRST + AHEAD + 2, now), Some(2));
        // The audio is timed by the same timestamps.
        assert_eq!(shelf.shown_ptp_ns(pts_ns(0)), Some(grid::alignment_ns(rate(), FIRST + AHEAD)));
    }

    /// A frame without a stamp that comes after its turn, or too long before
    /// it, starts the turns again from itself, and so does the first after
    /// the stream opens again.
    #[test]
    fn frames_without_a_stamp_start_their_turns_again_where_they_fall_out_of_step() {
        let mut shelf = Shelf::<()>::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        assert_eq!(shelf.place(None, Some(pts_ns(0)), SIZE, now), Some(FIRST + AHEAD));
        // Twenty frames on, frame 1's turn has passed.
        shelf.ask(rate(), FIRST + 20, now);
        assert_eq!(shelf.place(None, Some(pts_ns(1)), SIZE, now), Some(FIRST + 20 + AHEAD));
        assert_eq!(shelf.place(None, Some(pts_ns(2)), SIZE, now), Some(FIRST + 20 + AHEAD + 1));
        // A jump of 10 s ahead would come more than RESTART_NS after it
        // arrived.
        assert_eq!(shelf.place(None, Some(pts_ns(3) + 10_000_000_000), SIZE, now), Some(FIRST + 20 + AHEAD));
        assert_eq!(shelf.counts.unstamped_starts, 3);
        shelf.restart();
        shelf.ask(rate(), FIRST + 40, now);
        assert_eq!(shelf.place(None, Some(pts_ns(0)), SIZE, now), Some(FIRST + 40 + AHEAD));
        assert_eq!(shelf.counts.unstamped_starts, 4);
    }

    /// In a stream with stamps, a frame without one takes its turn as far
    /// from the latest stamped frame's as its timestamp is from that one's,
    /// held back with the rest.
    #[test]
    fn a_frame_without_a_stamp_follows_the_stamped_frames() {
        let mut shelf = Shelf::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        assert_eq!(shelf.place(Some(&stamp(FIRST + 3, 0)), Some(pts_ns(3)), SIZE, now), Some(FIRST + 3));
        assert_eq!(shelf.place(None, Some(pts_ns(4)), SIZE, now), Some(FIRST + 4));
        shelf.hold_back(2);
        let index = shelf.place(None, Some(pts_ns(5)), SIZE, now).unwrap();
        assert_eq!(index, FIRST + 5);
        shelf.put(index, 'a');
        assert_eq!(shelf.ask(rate(), FIRST + 7, now), Some('a'));
        assert_eq!(shelf.counts.unstamped_starts, 0);
    }

    #[test]
    fn another_rate_starts_the_shelf_over() {
        let mut shelf = Shelf::default();
        let now = Instant::now();
        shelf.ask(rate(), FIRST, now);
        let index = shelf.place(Some(&stamp(FIRST + 1, 0)), None, SIZE, now).unwrap();
        shelf.put(index, ());
        assert_eq!(shelf.ask(FrameRate::new(60, 1).unwrap(), FIRST + 1, now), None);
        assert!(shelf.wants_more());
    }
}
