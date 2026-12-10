// SPDX-License-Identifier: AGPL-3.0-or-later

//! The plugin's own C++ (`src/`), which CMake links this crate beside into
//! `chronotv.dll`, as bindgen reads it from its header (`build.rs`):
//! `status-bar.cpp` puts the clock in OBS's status bar, through Qt, which is
//! C++ (AGENTS.md, "The status bar").
//!
//! The rest of what's linked there is C: `module.c`, the module libobs loads,
//! which calls this crate, and `plugin-support.c`, which `chronotv-obs`
//! declares, for the receiver's module too.

#![allow(non_camel_case_types, non_upper_case_globals)]
#![allow(clippy::all)]

include!(concat!(env!("OUT_DIR"), "/shell.rs"));
