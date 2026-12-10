// SPDX-License-Identifier: AGPL-3.0-or-later

//! The plugin's own C and C++ (`src/`), which CMake links this crate beside
//! into `chronotv.dll`, as bindgen reads them from their headers (`build.rs`):
//!
//! - `module.c` is the module libobs loads: OBS's macros that declare one, and
//!   its locale, are C's;
//! - `plugin-support.c`, the plugin template's, has the plugin's name and
//!   version, from `buildspec.json`, and `obs_log()`, which writes to OBS's
//!   log under the name;
//! - `status-bar.cpp` puts the clock in OBS's status bar, through Qt, which is
//!   C++ (AGENTS.md, "The status bar").

#![allow(non_camel_case_types, non_upper_case_globals)]
#![allow(clippy::all)]

use crate::obs;

include!(concat!(env!("OUT_DIR"), "/shell.rs"));

/// The plugin's version, `buildspec.json`'s.
pub fn version() -> String {
    // SAFETY: plugin-support.c sets it once, to a string that lives as long
    // as the module, and nothing writes it afterward.
    unsafe { obs::string(PLUGIN_VERSION) }.unwrap_or_default()
}
