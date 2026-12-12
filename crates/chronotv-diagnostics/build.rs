// SPDX-License-Identifier: AGPL-3.0-or-later

//! Declares sentry-native's functions from its own header, compiles the C
//! that Rust can't be (`src/shim.c`), and, for this crate's tests, links
//! sentry-native as CMake built it.

use std::env;
use std::path::PathBuf;

/// What sentry-native's `CMakeLists.txt` links on Windows
/// (`_SENTRY_PLATFORM_LIBS`), and advapi32, which it reads the registry with.
const SENTRY_NEEDS: [&str; 6] = ["dbghelp", "shlwapi", "version", "winhttp", "synchronization", "advapi32"];

/// The functions of sentry-native that `lib.rs` calls. Their types come with
/// them.
const FUNCTIONS: &str = "sentry_(\
    options_(new|set_(dsn_n|release_n|environment_n|database_pathw_n|traces_sample_rate|auto_session_tracking\
    |shutdown_timeout|before_send|debug|logger|logger_level|logger_enabled_when_crashed|transport))\
    |init|close|set_user|start_session|handle_exception|add_breadcrumb|capture_event\
    |set_tag_n|remove_tag_n|set_context_n\
    |transaction_(context_new_n|start|set_data_n|set_status|finish)\
    |transport_(new|free|set_state|set_free_func)\
    |envelope_(serialize|free)|free\
    |event_add_exception\
    |value_(new_(null|int64|uint64|double|bool|string_n|list|object|event|message_event_n|breadcrumb_n|exception_n)\
    |set_by_key_n|get_by_key_n|get_by_index|get_length|append|incref|is_null|as_string|set_stacktrace)\
    )";

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let header = manifest.join("../../third_party/sentry-native/include/sentry.h");

    // The crate is Windows' alone, and empty elsewhere (`lib.rs`).
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo::rerun-if-changed={}", header.display());
    println!("cargo::rerun-if-changed=src/shim.c");
    println!("cargo::rerun-if-changed=tests/crash.c");
    println!("cargo::rerun-if-env-changed=CHRONOTV_SENTRY_LIB_DIR");
    assert!(header.exists(), "third_party/sentry-native is missing: run git submodule update --init");

    bindgen::Builder::default()
        .header(header.to_str().expect("a UTF-8 path"))
        // As CMakeLists.txt builds it: a static library.
        .clang_arg("-DSENTRY_BUILD_STATIC")
        .allowlist_function(FUNCTIONS)
        // Windows' own, of which the diagnostics read only the exception's
        // code: the rest is Windows' to lay out.
        .opaque_type("_CONTEXT")
        // An enum's values as constants, under the names the header gives
        // them.
        .default_enum_style(bindgen::EnumVariation::Consts)
        .prepend_enum_name(false)
        .layout_tests(false)
        .generate()
        .expect("sentry.h's declarations")
        .write_to_file(out.join("sentry.rs"))
        .expect("writing sentry.rs");

    // The tests' C goes in the same library, as an object of its own, which a
    // linker takes only where something calls it: the tests.
    cc::Build::new().file("src/shim.c").file("tests/crash.c").compile("chronotv-diagnostics-shim");

    // sentry-native itself is CMake's to build (CMakeLists.txt), twice: once
    // as the plugin is built, once as the custom actions are. CMake names the
    // one to take; without it, as for `cargo test` by hand, it's the plugin's
    // from the windows-x64 preset's build.
    let built = manifest.join("../../build_x64/chronotv-sentry/RelWithDebInfo");
    let dir = env::var_os("CHRONOTV_SENTRY_LIB_DIR").map(PathBuf::from).unwrap_or(built);
    // Also while it's missing, so that this runs again once it's there.
    println!("cargo::rerun-if-changed={}", dir.join("sentry.lib").display());
    if dir.join("sentry.lib").exists() {
        println!("cargo::rustc-link-search=native={}", dir.display());
        println!("cargo::rustc-link-lib=static=sentry");
        for lib in SENTRY_NEEDS {
            println!("cargo::rustc-link-lib={lib}");
        }
    } else {
        println!("cargo::warning=no sentry.lib in {}: build with CMake first, or nothing here links", dir.display());
    }
}
