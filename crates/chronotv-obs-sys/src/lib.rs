// SPDX-License-Identifier: AGPL-3.0-or-later

//! What ChronoTV calls of libobs and OBS's frontend API, as bindgen reads it
//! from the headers of the OBS that `buildspec.json` pins (`build.rs`), so
//! that every structure is laid out as that OBS lays it out. Nothing here
//! links OBS: the plugin's DLL does (`CMakeLists.txt`).
//!
//! The crates that already declare OBS for Rust don't fit: `obs-sys` 0.3.0,
//! of `bennetthardwick/rust-obs-plugins`, was last released in 2022, before
//! OBS 31's packet callbacks, and has no frontend API; `libobs`, of
//! `libobs-rs`, ships declarations made from OBS 32's headers, for programs
//! that run libobs themselves (crates.io, 2026-12-09).

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]
#![allow(clippy::all)]

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("ChronoTV is an OBS plugin for Windows and Linux (AGENTS.md, \"Scope\")");

include!(concat!(env!("OUT_DIR"), "/obs.rs"));
