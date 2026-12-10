// SPDX-License-Identifier: AGPL-3.0-or-later

//! The plugin's own C++ (`src/`), which CMake links this crate beside into
//! `chronotv.dll`, as bindgen reads it from its header (`build.rs`):
//! `status-bar.cpp` puts the plugin's labels in OBS's status bar, through Qt,
//! which is C++ (AGENTS.md, "The status bar"); `settings-dialog.cpp` is the
//! settings dialog (AGENTS.md, "The clock slide"); and `title-bar.cpp` puts
//! the plugin's version in OBS's title bar (AGENTS.md, "Versioning").
//!
//! The rest of what's linked there is C: `module.c`, the module libobs loads,
//! which calls this crate, and `plugin-support.c`, which `chronotv-obs`
//! declares.

#![allow(non_camel_case_types, non_upper_case_globals)]
#![allow(clippy::all)]
// Not every declaration is the crate's to use: `CHRONOTV_STATUS_BAR_ITEMS`
// counts the labels for the C++.
#![allow(dead_code)]

include!(concat!(env!("OUT_DIR"), "/shell.rs"));
