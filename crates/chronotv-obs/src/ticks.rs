// SPDX-License-Identifier: AGPL-3.0-or-later

//! One tick callback of libobs's for each of the module's sources, in place of
//! one each (AGENTS.md, "Where things are"): a source adds its tick here as
//! it's created ([`add`]), and this calls it, once each frame, from the one
//! callback the module added as it loaded ([`start`]).
//!
//! A source is created wherever something asks for one, from inside another
//! tick callback too: a script's timer is one (`lua_tick`, in OBS 33.0.0's
//! `obs-scripting-lua.c`). libobs walks its tick callbacks by index, from the
//! last down, holding a recursive mutex (`tick_sources` in
//! `libobs/obs-video.c`), and `obs_add_tick_callback()` inserts the new one at
//! index 0, under the same mutex (`libobs/obs.c`). So a callback added from
//! inside a tick runs at once, in the same pass, and the callback after the
//! one that added it is skipped for that frame: the disciplined clock, the
//! status bar, another source, or another plugin's. Adding to this module's
//! own list never touches libobs's. This is a workaround for
//! <https://github.com/obsproject/obs-studio/issues/14338>.
//!
//! A pass calls a copy of the list, so a tick that adds or removes one
//! changes nothing of the pass under way: one added runs from the next pass,
//! and one removed in this pass is skipped. [`remove`] waits for the pass
//! under way, as `obs_remove_tick_callback()` does, so that its caller can
//! free what the tick's parameter points to.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr;
use std::sync::Mutex;

use chronotv_obs_sys as sys;

use crate::lock;

/// A tick callback, as libobs takes one.
pub type Tick = unsafe extern "C" fn(*mut c_void, f32);

/// A tick and its parameter.
#[derive(Clone, Copy)]
struct Entry {
    tick: Tick,
    param: *mut c_void,
}

// SAFETY: the parameter is only handed back to the tick it came with, on
// libobs's graphics thread, as libobs does with its own; nothing here reads
// what it points to.
unsafe impl Send for Entry {}

impl Entry {
    fn is(&self, other: &Self) -> bool {
        ptr::fn_addr_eq(self.tick, other.tick) && self.param == other.param
    }
}

/// The ticks to call, in the order they were added.
static ENTRIES: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// Held through each pass, which [`remove`] waits for.
static PASS: Mutex<()> = Mutex::new(());

thread_local! {
    /// Whether this thread is in a pass: a tick that removes a tick waits for
    /// no pass, since the one under way is its own.
    static IN_PASS: Cell<bool> = const { Cell::new(false) };
}

/// libobs's tick callback, before it ticks any source: calls each tick added.
/// Each tick is an entry point of its own, under its own guard.
unsafe extern "C" fn dispatch(_param: *mut c_void, seconds: f32) {
    let _pass = lock(&PASS);
    let entries = lock(&ENTRIES).clone();

    IN_PASS.set(true);
    for entry in entries {
        // Removed by a tick earlier in this pass.
        if !lock(&ENTRIES).iter().any(|added| added.is(&entry)) {
            continue;
        }
        // SAFETY: the tick and the parameter it was added with, which stays
        // valid until remove() has returned, and remove() waits for this
        // pass, or, called from a tick in it, took the entry out before it
        // came to it.
        unsafe { (entry.tick)(entry.param, seconds) };
    }
    IN_PASS.set(false);
}

/// Adds the module's one tick callback to libobs's, as the module loads.
pub fn start() {
    // SAFETY: the callback is removed, with the same null param, as the
    // module unloads.
    unsafe { sys::obs_add_tick_callback(Some(dispatch), ptr::null_mut()) };
}

/// Removes it, as the module unloads, once libobs has destroyed every source.
pub fn stop() {
    // SAFETY: the callback and param start() added it with. libobs takes the
    // mutex its tick callbacks run under, so none is running once this
    // returns.
    unsafe { sys::obs_remove_tick_callback(Some(dispatch), ptr::null_mut()) };
}

/// Has `tick` called with `param` once each frame, on libobs's graphics
/// thread, before libobs ticks any source, from the next frame on. Safe to
/// call from anywhere, a tick callback included.
///
/// # Safety
///
/// `param` must stay valid for `tick` until [`remove`] has returned for it.
pub unsafe fn add(tick: Tick, param: *mut c_void) {
    lock(&ENTRIES).push(Entry { tick, param });
}

/// Stops calling `tick` with `param`, and waits for a pass that may be
/// calling it, so that the caller can free what `param` points to once this
/// returns. libobs destroys a source on a thread of its own
/// (`obs_source_destroy` in `libobs/obs-source.c`), never in a tick.
pub fn remove(tick: Tick, param: *mut c_void) {
    let entry = Entry { tick, param };

    lock(&ENTRIES).retain(|added| !added.is(&entry));
    if !IN_PASS.get() {
        drop(lock(&PASS));
    }
}
