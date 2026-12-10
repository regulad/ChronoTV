// SPDX-License-Identifier: AGPL-3.0-or-later

//! Declares the plugin's own C++ (`src/status-bar.cpp`), which CMake links
//! this crate beside, from its header, so that it's declared once.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let header = manifest.join("../../src/status-bar.h");

    println!("cargo::rerun-if-changed={}", header.display());
    // Forward slashes, so that no backslash escapes anything in the #include's
    // string.
    let path = fs::canonicalize(&header).expect("status-bar.h").display().to_string().replace('\\', "/");

    bindgen::Builder::default()
        .header_contents("chronotv-shell.h", &format!("#include \"{path}\"\n"))
        .allowlist_function("chronotv_status_bar_.*")
        // An enum's values as constants, under the names the header gives
        // them.
        .default_enum_style(bindgen::EnumVariation::Consts)
        .prepend_enum_name(false)
        .layout_tests(false)
        .generate()
        .expect("the shell's declarations")
        .write_to_file(out.join("shell.rs"))
        .expect("writing shell.rs");
}
