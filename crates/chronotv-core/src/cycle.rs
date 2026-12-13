// SPDX-License-Identifier: AGPL-3.0-or-later

//! A card's frames kept in step with the frame grid, as the test publisher's
//! test card keeps them (AGENTS.md, "The test publisher"): where the card
//! repeats itself every `cycle` frames, its frame `k` shows in the grid's
//! frame `n` that falls at the same place in the cycle, `k` and `n` equal
//! modulo `cycle`. So publishers that count by the same grid show the same
//! frame of the card in the same frame, whenever each of them started.
//!
//! A card's frames come in order, from its first, 0, so each frame is either
//! the one for the grid's frame being rendered, one whose turn has passed,
//! or one still to come ([`lead`]).

use std::num::NonZeroU32;

/// How far a card's frame `frame` stands from its turn at the grid's frame
/// `index`, in a cycle of `cycle` frames: 0 where this is its turn, positive
/// by the frames until its turn comes, up to half a cycle, and negative by
/// the frames since its turn passed, less than half a cycle.
pub fn lead(frame: u64, index: i64, cycle: NonZeroU32) -> i64 {
    let cycle = i64::from(cycle.get());
    // Both within the cycle first, so that nothing overflows. A cycle fits
    // in an i64, and so does what's left of the frame's number.
    let place = i64::try_from(frame % cycle.unsigned_abs()).unwrap_or_default();
    let ahead = (place - index.rem_euclid(cycle)).rem_euclid(cycle);

    if ahead > cycle / 2 { ahead - cycle } else { ahead }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;
    use std::collections::VecDeque;

    use super::*;

    /// The test publisher's: avsynctest's 3 s, at the card's 60 frames a
    /// second.
    const CYCLE: NonZeroU32 = NonZeroU32::new(180).unwrap();

    #[test]
    fn a_frame_in_step_has_its_turn() {
        for index in [0, 1, 179, 180, 181, -1, -180, -181, 1_000_000_007, i64::MAX, i64::MIN] {
            let frame = u64::try_from(index.rem_euclid(180)).unwrap();

            assert_eq!(lead(frame, index, CYCLE), 0, "frame {frame} at index {index}");
            assert_eq!(lead(frame + 180 * 7, index, CYCLE), 0, "frame {frame} a few cycles on, at index {index}");
        }
    }

    #[test]
    fn a_frame_out_of_step_leads_or_lags_by_less_than_half_a_cycle() {
        // Frame 0 is the next cycle's first, at index 180.
        assert_eq!(lead(0, 179, CYCLE), 1);
        assert_eq!(lead(1, 0, CYCLE), 1);
        assert_eq!(lead(0, 1, CYCLE), -1);
        assert_eq!(lead(90, 0, CYCLE), 90);
        assert_eq!(lead(91, 0, CYCLE), -89);
        // 2^64 - 1 is at place 15 of the cycle, and -2^63 at place 172.
        assert_eq!(lead(u64::MAX, i64::MIN, CYCLE), 23);
        for index in -400..400 {
            for frame in 0..400 {
                let lead = lead(frame, index, CYCLE);

                assert!((-89..=90).contains(&lead), "frame {frame} at index {index} leads by {lead}");
                assert_eq!((i64::try_from(frame).unwrap() - index - lead).rem_euclid(180), 0);
            }
        }
    }

    #[test]
    fn a_cycle_of_one_frame_shows_every_frame() {
        let one = NonZeroU32::new(1).unwrap();

        assert_eq!(lead(0, 12_345, one), 0);
        assert_eq!(lead(6789, -3, one), 0);
    }

    /// A publisher's card, as the test card runs it: its frames made in
    /// order, a few ahead, those whose turn has passed dropped, and the one
    /// for each of OBS's frames shown, where it's been made. Returns the
    /// frame shown in each of `indexes`, the grid's frames that OBS renders,
    /// or `None` where it showed the frame before.
    fn run(indexes: &[i64], ahead: usize) -> Vec<Option<u64>> {
        let mut queue = VecDeque::new();
        let mut next = 0;

        indexes
            .iter()
            .map(|&index| {
                // The card makes its frames until it's `ahead` frames ahead,
                // dropping those whose turn has passed as it goes.
                while queue.len() < ahead {
                    if lead(next, index, CYCLE) >= 0 {
                        queue.push_back(next);
                    }
                    next += 1;
                }
                while let Some(&frame) = queue.front() {
                    match lead(frame, index, CYCLE).cmp(&0) {
                        Ordering::Less => {
                            queue.pop_front();
                        }
                        Ordering::Equal => return queue.pop_front(),
                        Ordering::Greater => return None,
                    }
                }
                None
            })
            .collect()
    }

    #[test]
    fn publishers_started_apart_show_the_same_frame() {
        // One started at the grid's frame 1,000,003, another 7,919 frames
        // (2 minutes and 12 s) later.
        let first: Vec<i64> = (1_000_003..1_010_003).collect();
        let second: Vec<i64> = (1_007_922..1_010_003).collect();
        let first = run(&first, 6);
        let second = run(&second, 6);

        // Once each shows a frame, every frame it shows is in step, and they
        // match.
        let start = second.iter().position(Option::is_some).unwrap();
        assert!(start <= 90, "the second took {start} frames to show one");
        for (offset, shown) in second.iter().enumerate().skip(start) {
            let index = 1_007_922 + i64::try_from(offset).unwrap();
            let shown = shown.expect("a frame for each of OBS's frames");

            assert_eq!(lead(shown, index, CYCLE), 0);
            assert_eq!(shown % 180, first[first.len() - second.len() + offset].unwrap() % 180);
        }
    }

    #[test]
    fn a_frame_obs_skips_is_skipped_and_one_it_repeats_is_held() {
        // OBS skips the grid's frame 12, and renders 20 twice.
        let indexes: Vec<i64> = (0..12).chain(13..21).chain(20..30).collect();
        let shown = run(&indexes, 6);

        assert!(!shown.contains(&Some(12)));
        let repeated = indexes.iter().rposition(|&index| index == 20).unwrap();
        assert_eq!(shown[repeated - 1], Some(20));
        assert_eq!(shown[repeated], None, "the frame before stays");
        assert_eq!(shown[repeated + 1], Some(21));
    }
}
