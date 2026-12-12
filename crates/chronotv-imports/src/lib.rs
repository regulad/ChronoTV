// SPDX-License-Identifier: AGPL-3.0-or-later

//! One import of a loaded module: the slot that the module calls the import
//! through, and how to put another function there. ChronoTV's disciplined
//! clock stands in for libobs's import of its clock this way (AGENTS.md, "The
//! frame grid"), so that libobs alone reads the clock it's shown, and no other
//! module of the process; and on Windows, the plugin stands in for libsrt's
//! import of Winsock's `socket`, which libsrt imports by its ordinal
//! (AGENTS.md, "Receiving").
//!
//! - On Windows, a module calls its imports through its import address table
//!   (`pe.rs`).
//! - On Linux, a library calls them through its global offset table, whose
//!   entries the dynamic linker fills in, each where a relocation says
//!   (`elf.rs`).

#[cfg(not(all(any(windows, target_os = "linux"), target_pointer_width = "64")))]
compile_error!("ChronoTV is for 64-bit Windows and Linux (AGENTS.md, \"Scope\")");

#[cfg(target_os = "linux")]
mod elf;
#[cfg(windows)]
mod pe;

use std::sync::atomic::{AtomicUsize, Ordering};

/// The slot that a loaded module calls one of its imports through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot(*const AtomicUsize);

impl Slot {
    /// The address in the slot: the function the module calls for the import.
    pub fn get(self) -> usize {
        // SAFETY: find()'s caller vouched for the module the slot is in. A
        // slot is one aligned pointer, which threads read as they call
        // through it.
        unsafe { (*self.0).load(Ordering::SeqCst) }
    }
}
