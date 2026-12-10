// SPDX-License-Identifier: AGPL-3.0-or-later

//! ChronoTV's receiver, an experiment (AGENTS.md, "Receiving"): an OBS module
//! of its own, `chronotv-receiver.dll`, with one source, **ChronoTV
//! Receiver** (`source.rs`).
//!
//! It's apart from the plugin, `chronotv.dll`, because it links OBS's FFmpeg,
//! whose DLLs carry FFmpeg's major versions in their names. An OBS that has
//! moved on to another FFmpeg can't load this module, and says so as it
//! starts; it loads the plugin all the same, which stamps its stream as
//! before.
//!
//! CMake builds it only where it's asked to, with its `CHRONOTV_RECEIVER`
//! option, and links this crate into the DLL beside `module.c`, the module
//! libobs loads, which calls [`chronotv_receiver_load`].
//!
//! Every entry point from OBS runs its body under the diagnostics' guard
//! (`chronotv_diagnostics::guard`), which stops a panic there. The module
//! doesn't start the diagnostics, so nothing of it is sent anywhere: a panic
//! goes to OBS's log, and a crash to OBS's own handler.

#[cfg(not(windows))]
compile_error!("ChronoTV is an OBS plugin for Windows (AGENTS.md, \"Scope\")");

mod source;

use chronotv_diagnostics as diagnostics;
use chronotv_obs::{self as obs, clock};
use chronotv_obs_sys as sys;

/// A panic of the module's own, to OBS's log.
fn panic_log(text: &str) {
    obs::log(sys::LOG_ERROR, text);
}

fn load() {
    diagnostics::report_panics(panic_log);
    source::register();
    obs::info(&format!("loaded (version {}), an experiment: the receiver source", obs::version()));
}

/// `obs_module_load()`'s body: `module.c` calls it as libobs loads the module.
#[unsafe(no_mangle)]
pub extern "C" fn chronotv_receiver_load() -> bool {
    diagnostics::guard((), load);
    true
}
