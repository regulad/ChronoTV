// SPDX-License-Identifier: AGPL-3.0-or-later

//! What ChronoTV's OBS module needs for talking to OBS: its log, its text in
//! OBS's language, strings to and from C, the video OBS renders, the
//! pairing of its clock with UTC ([`clock`]), and one tick callback for all
//! of its sources ([`ticks`]).
//!
//! It's apart from the plugin's crate so that it can serve another module,
//! as it served the receiver's while that was a DLL of its own (AGENTS.md,
//! "Where things are"). CMake links it into `chronotv.dll`, beside the
//! module's own C, so what's called here is the module's own:
//!
//! - its `module.c`, whose macros from libobs define the lookup of its text
//!   ([`text_ptr`]);
//! - its `plugin-support.c`, the plugin template's, configured with the
//!   module's name, which has `obs_log()`, for OBS's log under that name
//!   ([`log`]), and the version, `buildspec.json`'s ([`version`]).

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("ChronoTV's OBS modules are for Windows and Linux (AGENTS.md, \"Scope\")");

pub mod clock;
pub mod ticks;

use std::ffi::{CStr, CString, c_char, c_int};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chronotv_core::{FrameRate, gtf};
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

/// A line in OBS's log, under the module's name, at `level`, one of libobs's
/// `LOG_*`. Those are an anonymous enum's, whose type is the compiler's to
/// choose: MSVC's `int` on Windows, and GCC's and Clang's `unsigned int` on
/// Linux, where all its values are positive. So any integer will do, and
/// `obs_log()` gets it as its `int`.
pub fn log(level: impl Into<i64>, text: &str) {
    let level = c_int::try_from(level.into()).unwrap_or(c_int::MAX);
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

/// The video OBS renders: its frame rate, and the size it's scaled to for
/// its outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Video {
    pub rate: FrameRate,
    pub output_width: u32,
    pub output_height: u32,
}

impl Video {
    /// How near its alignment point a frame of this video has to be to be on
    /// the frame grid, in nanoseconds: one line of its active pixels, at the
    /// pixel clock VESA's GTF gives its output's raster at its frame rate, as
    /// Parker asked (2026-12-09): 11,122 ns at 3840x1080 and 59.94 fps. 0
    /// for a raster GTF has no timing for.
    pub fn line_ns(&self) -> u64 {
        gtf::timing(self.output_width, self.output_height, self.rate).map_or(0, |timing| timing.active_line_ns())
    }
}

/// The video OBS renders.
pub fn video() -> Option<Video> {
    let mut video = sys::obs_video_info::default();

    // SAFETY: video is a local of the type the function fills in.
    if !unsafe { sys::obs_get_video_info(&mut video) } {
        return None;
    }
    Some(Video {
        rate: FrameRate::new(video.fps_num, video.fps_den)?,
        output_width: video.output_width,
        output_height: video.output_height,
    })
}

/// The frame rate OBS renders at.
pub fn frame_rate() -> Option<FrameRate> {
    video().map(|video| video.rate)
}

/// OBS's speakers for a block of audio's channels, as the Media Source has
/// them (`convert_speaker_layout` in `media.c`, OBS 33.0.0): unknown for a
/// count it doesn't name.
pub const fn speakers(channels: u16) -> sys::speaker_layout {
    match channels {
        1 => sys::SPEAKERS_MONO,
        2 => sys::SPEAKERS_STEREO,
        3 => sys::SPEAKERS_2POINT1,
        4 => sys::SPEAKERS_4POINT0,
        5 => sys::SPEAKERS_4POINT1,
        6 => sys::SPEAKERS_5POINT1,
        8 => sys::SPEAKERS_7POINT1,
        _ => sys::SPEAKERS_UNKNOWN,
    }
}
