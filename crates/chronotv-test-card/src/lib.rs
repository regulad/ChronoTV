// SPDX-License-Identifier: AGPL-3.0-or-later

//! The test publisher's test card (AGENTS.md, "The test publisher"): an OBS
//! module of its own, `chronotv-test-card.so`, which only the test
//! publisher's image builds and installs, beside the plugin. CMake links this
//! crate into it, beside `src/test-card.c`, the module libobs loads, which
//! calls [`chronotv_test_card_load`].
//!
//! Its one source, **ChronoTV Test Card** (`chronotv_test_card`), plays an
//! FFmpeg filtergraph's frames and audio, one frame of the graph's in each
//! frame OBS renders, in step with the frame grid: where the graph repeats
//! itself every `cycle` frames, the frame OBS renders at the grid's frame `n`
//! shows the graph's frame of the same place in the cycle
//! (`chronotv_core::cycle`). So every publisher shows the same frame of the
//! card at the same instant, however long apart they started, as Parker
//! asked. `card.rs` makes the frames, and `source.rs` is the source.
//!
//! What it needs of OBS is `chronotv-obs`'s, as the plugin's is: its log,
//! under this module's name, its text, and the pairing of clocks that the
//! stamps use.

mod card;
mod source;

use std::panic::{self, AssertUnwindSafe};

use chronotv_obs as obs;

/// Runs `body` as an entry point from OBS, and returns what it returns, or
/// `default` where it panics: a panic can't unwind into OBS's C. The plugin
/// does the same on Linux, where it has no diagnostics (its
/// `diagnostics.rs`).
fn guard<R, F: FnOnce() -> R>(default: R, body: F) -> R {
    panic::catch_unwind(AssertUnwindSafe(body)).unwrap_or(default)
}

/// `obs_module_load()`'s body: `src/test-card.c` calls it as libobs loads the
/// module.
#[unsafe(no_mangle)]
pub extern "C" fn chronotv_test_card_load() -> bool {
    guard((), || {
        obs::ticks::start();
        source::register();
        obs::info(&format!("loaded (version {})", obs::version()));
    });
    true
}

/// `obs_module_unload()`'s body. Each source's thread ends as libobs destroys
/// the source, before it unloads the module.
#[unsafe(no_mangle)]
pub extern "C" fn chronotv_test_card_unload() {
    guard((), obs::ticks::stop);
}
