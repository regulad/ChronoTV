// SPDX-License-Identifier: AGPL-3.0-or-later

//! Whether this computer keeps its clock disciplined well enough for the
//! stamps (AGENTS.md, "Keeping the clock accurate"). The plugin checks it when
//! OBS starts, and the installer's custom actions check it before offering to
//! fix it, with this same code. Reading needs no privileges.
//!
//! - [`read`], [`read_settings`] and [`Counters`] read a [`State`] from
//!   Windows;
//! - [`problems`] and [`advice`] are the check's verdict on one;
//! - [`sources`] says where its time comes from, [`server_replaceable`] and
//!   [`server_offered`] whether setup may put Cloudflare's server in their
//!   place, and [`ntp_server_redacted`] what diagnostics may report of them;
//! - [`level`] and [`figures`] are what the status bar shows (AGENTS.md, "The
//!   status bar").
//!
//! Only the readings call Windows. Everything else works on a [`State`], in
//! modules that forbid `unsafe`.

// Windows' alone: the check reads Windows Time, and on Linux the clock isn't
// checked (`unchecked_clock.rs` in `chronotv-plugin`).
#![cfg(windows)]

#[forbid(unsafe_code)]
mod peers;
#[forbid(unsafe_code)]
mod state;
#[forbid(unsafe_code)]
mod status_bar;
#[forbid(unsafe_code)]
mod verdict;
mod windows;

pub use peers::{
    SERVER, SOURCE_NAMES_SIZE, Sources, ntp_server_redacted, server_offered, server_replaceable, source_names, sources,
    sources_public,
};
pub use state::{MAX_POLL_S, NTP_SERVER_MAX, State};
pub use status_bar::{FIGURES_SIZE, Level, figures, level};
pub use verdict::{Advice, Problems, advice, problems};
pub use windows::{Counters, read, read_settings};
