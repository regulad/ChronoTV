// SPDX-License-Identifier: AGPL-3.0-or-later

//! Declares what each module's `plugin-support.c` has, the plugin template's
//! (`src/plugin-support.c.in`), from its header, so that it's declared once.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let header = manifest.join("../../src/plugin-support.h");

    println!("cargo::rerun-if-changed={}", header.display());
    // Forward slashes, so that no backslash escapes anything in the #include's
    // string.
    let path = fs::canonicalize(&header).expect("plugin-support.h").display().to_string().replace('\\', "/");

    bindgen::Builder::default()
        .header_contents("chronotv-support.h", &format!("#include \"{path}\"\n"))
        .allowlist_function("obs_log")
        .allowlist_var("PLUGIN_VERSION")
        .layout_tests(false)
        .generate()
        .expect("the support library's declarations")
        .write_to_file(out.join("support.rs"))
        .expect("writing support.rs");
}
