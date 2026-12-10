// SPDX-License-Identifier: AGPL-3.0-or-later

//! Declares the plugin's own C and C++ (`src/`), which CMake links this crate
//! beside, from their headers, so that each is declared once.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let headers = ["status-bar.h", "plugin-support.h"].map(|header| manifest.join("../../src").join(header));
    let mut includes = String::new();

    for header in &headers {
        println!("cargo::rerun-if-changed={}", header.display());
        // Forward slashes, so that no backslash escapes anything in the
        // #include's string.
        let path = fs::canonicalize(header).expect("the plugin's header");
        includes.push_str(&format!("#include \"{}\"\n", path.display().to_string().replace('\\', "/")));
    }

    bindgen::Builder::default()
        .header_contents("chronotv-shell.h", &includes)
        .allowlist_function("chronotv_status_bar_.*|obs_log")
        .allowlist_var("PLUGIN_VERSION")
        // An enum's values as constants, under the names the headers give
        // them.
        .default_enum_style(bindgen::EnumVariation::Consts)
        .prepend_enum_name(false)
        .layout_tests(false)
        .generate()
        .expect("the shell's declarations")
        .write_to_file(out.join("shell.rs"))
        .expect("writing shell.rs");
}
