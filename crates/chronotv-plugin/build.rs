// SPDX-License-Identifier: AGPL-3.0-or-later

//! Declares the plugin's own C++ (`src/status-bar.cpp`,
//! `src/settings-dialog.cpp`, `src/title-bar.cpp`, `src/convert-dialog.cpp`
//! and, on Linux, `src/warning-dialog.cpp`), which CMake links this crate
//! beside, from their headers, so that each is declared once.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let mut includes = String::new();
    let mut headers = vec!["status-bar.h", "settings-dialog.h", "title-bar.h", "convert-dialog.h"];

    // Windows' warnings are MessageBoxW's (`dialog.rs`).
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        headers.push("warning-dialog.h");
    }
    for name in headers {
        let header = manifest.join("../../src").join(name);

        println!("cargo::rerun-if-changed={}", header.display());
        // Forward slashes, so that no backslash escapes anything in the
        // #include's string.
        let path = fs::canonicalize(&header).expect(name).display().to_string().replace('\\', "/");
        includes.push_str(&format!("#include \"{path}\"\n"));
    }

    bindgen::Builder::default()
        .header_contents("chronotv-shell.h", &includes)
        .allowlist_function("chronotv_(status_bar|settings|title_bar|convert|warning)_.*")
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
