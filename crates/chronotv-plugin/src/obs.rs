// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the plugin's modules share for talking to OBS: its log, the plugin's
//! text in OBS's language, strings to and from C, and the frame rate it
//! renders at.

use std::ffi::{CStr, CString, c_char, c_int};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chronotv_core::FrameRate;

use crate::{shell, sys};

/// `text` as a C string. A C string ends at its first NUL, so that's where
/// this one ends, though none of the plugin's text has one.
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

/// The plugin's text for `key` in OBS's language (`data/locale`), as the
/// module keeps it: the key itself where there's none.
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

/// A line in OBS's log, under the plugin's name.
pub fn log(level: c_int, text: &str) {
    let text = c_string(text);

    // SAFETY: obs_log() takes a printf format and what it names: one
    // terminated string.
    unsafe { shell::obs_log(level, c"%s".as_ptr(), text.as_ptr()) };
}

pub fn info(text: &str) {
    log(sys::LOG_INFO, text);
}

pub fn warning(text: &str) {
    log(sys::LOG_WARNING, text);
}

/// Locks `mutex`, whatever a panic left of it: a panic in one of the plugin's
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
