// SPDX-License-Identifier: AGPL-3.0-or-later

//! What ChronoTV writes and counts, with no libobs and no Windows in it:
//!
//! - [`timestamp`]: MISP time, the status byte, and the HEVC `time_code`'s
//!   fields;
//! - [`bitstream`]: the SEI NAL unit that carries a stamp, and where it goes
//!   in an Annex B access unit;
//! - [`grid`]: SMPTE ST 2059-1's frame grid, which says when frames occur;
//! - [`gtf`]: a raster's timing under VESA's GTF, for how long a line of it
//!   takes, which is how near the grid a frame counts as on it;
//! - [`discipline`]: a counter steered so that OBS renders its frames on that
//!   grid, and what steers it;
//! - [`cycle`]: a card that repeats itself, kept in step with the grid, for
//!   the test publisher's test card.
//!
//! AGENTS.md's "The bitstream contract" and "The frame grid" say why each is
//! as it is. The plugin, its tests and the receivers all build on this crate,
//! so that a publisher and a receiver count the same way.

#![forbid(unsafe_code)]

pub mod bitstream;
pub mod cycle;
pub mod discipline;
pub mod grid;
pub mod gtf;
pub mod timestamp;

mod rate;

pub use rate::FrameRate;
