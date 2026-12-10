// SPDX-License-Identifier: AGPL-3.0-or-later

//! What ChronoTV's OBS modules share for talking to OBS: its log, a module's
//! text in OBS's language, strings to and from C, the frame rate OBS renders
//! at, and the pairing of its clock with UTC ([`clock`]).
//!
//! Each module is a DLL of its own: the plugin, `chronotv.dll`, and the
//! receiver, `chronotv-receiver.dll` (AGENTS.md, "Where things are"). CMake
//! links this crate into each, beside that module's own C, so what's called
//! here is the module's own:
//!
//! - its `module.c`, whose macros from libobs define the lookup of its text
//!   ([`text_ptr`]);
//! - its `plugin-support.c`, the plugin template's, configured with the
//!   module's name, which has `obs_log()`, for OBS's log under that name
//!   ([`log`]), and the version, `buildspec.json`'s ([`version`]).

#[cfg(not(windows))]
compile_error!("ChronoTV's OBS modules are for Windows (AGENTS.md, \"Scope\")");

pub mod clock;

use std::ffi::{CStr, CString, c_char, c_int};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chronotv_core::FrameRate;
use chronotv_obs_sys as sys;

/// The module's `plugin-support.c`, as bindgen reads it from its header
/// (`build.rs`).
mod support {
    #![allow(non_upper_case_globals)]
    #![allow(clippy::all)]

    include!(concat!(env!("OUT_DIR"), "/support.rs"));
}

/// The module's version, `buildspec.json`'s.
pub fn version() -> String {
    // SAFETY: plugin-support.c sets it once, to a string that lives as long
    // as the module, and nothing writes it afterward.
    unsafe { string(support::PLUGIN_VERSION) }.unwrap_or_default()
}

/// `text` as a C string. A C string ends at its first NUL, so that's where
/// this one ends, though none of the modules' text has one.
pub fn c_string(text: &str) -> CString {
    let end = text.find('\0').unwrap_or(text.len());

    CString::new(&text[..end]).unwrap_or_default()
}

/// `text` in UTF-16, with a terminator.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The string `text` points to, or `None` for null. What isn't UTF-8 in it
/// comes as U+FFFD.
///
/// # Safety
///
/// `text` must be null, or point to a terminated string that stays as it is
/// through the call.
pub unsafe fn string(text: *const c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller vouches for a terminated string.
    Some(unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned())
}

/// The module's text for `key` in OBS's language (its `data/locale`), as
/// the module keeps it: the key itself where there's none.
pub fn text_ptr(key: &CStr) -> *const c_char {
    // SAFETY: the key is terminated. The module's lookup returns a string
    // that lives as long as the module, or the key.
    unsafe { sys::obs_module_text(key.as_ptr()) }
}

/// [`text_ptr`], copied.
pub fn text(key: &CStr) -> String {
    // SAFETY: text_ptr() returns a terminated string.
    unsafe { string(text_ptr(key)) }.unwrap_or_default()
}

/// A line in OBS's log, under the module's name.
pub fn log(level: c_int, text: &str) {
    let text = c_string(text);

    // SAFETY: obs_log() takes a printf format and what it names: one
    // terminated string.
    unsafe { support::obs_log(level, c"%s".as_ptr(), text.as_ptr()) };
}

pub fn info(text: &str) {
    log(sys::LOG_INFO, text);
}

pub fn warning(text: &str) {
    log(sys::LOG_WARNING, text);
}

/// Locks `mutex`, whatever a panic left of it: a panic in one of a module's
/// entry points is caught and reported (`chronotv_diagnostics::guard`), and
/// OBS carries on, so what it held is used again.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The frame rate OBS renders at.
pub fn frame_rate() -> Option<FrameRate> {
    let mut video = sys::obs_video_info::default();

    // SAFETY: video is a local of the type the function fills in.
    unsafe { sys::obs_get_video_info(&mut video) }.then(|| FrameRate::new(video.fps_num, video.fps_den)).flatten()
}
