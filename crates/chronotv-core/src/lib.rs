// SPDX-License-Identifier: AGPL-3.0-or-later

//! What ChronoTV writes, with no libobs and no Windows in it:
//!
//! - [`timestamp`]: MISP time, the status byte, and the HEVC `time_code`'s
//!   fields;
//! - [`bitstream`]: the SEI NAL unit that carries a stamp, and where it goes
//!   in an Annex B access unit.
//!
//! AGENTS.md's "The bitstream contract" says why each is as it is. The
//! plugin, its tests and the receivers all build on this crate.

#![forbid(unsafe_code)]

pub mod bitstream;
pub mod timestamp;

mod rate;

pub use rate::FrameRate;
