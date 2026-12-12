// SPDX-License-Identifier: AGPL-3.0-or-later

//! On Windows: the Universal C Runtime's `_wcsftime_l`, in the `"C"` locale.

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

use crate::EXPANDED_MAX;

/// The C runtime's `struct tm` (`<time.h>`).
#[repr(C)]
#[derive(Default)]
struct Tm {
    sec: c_int,
    min: c_int,
    hour: c_int,
    mday: c_int,
    mon: c_int,
    year: c_int,
    wday: c_int,
    yday: c_int,
    isdst: c_int,
}

/// The C runtime's `_invalid_parameter_handler` (`<stdlib.h>`).
type InvalidParameterHandler = Option<unsafe extern "C" fn(*const u16, *const u16, *const u16, c_uint, usize)>;

/// `LC_ALL` (`<locale.h>`).
const LC_ALL: c_int = 0;

// The Universal C Runtime's own, which every Rust program for Windows' MSVC
// targets links: `<locale.h>`, `<time.h>`, `<wchar.h>` and `<stdlib.h>`.
unsafe extern "C" {
    fn _create_locale(category: c_int, locale: *const c_char) -> *mut c_void;
    fn _gmtime64_s(tm: *mut Tm, time: *const i64) -> c_int;
    fn _wcsftime_l(out: *mut u16, max: usize, format: *const u16, tm: *const Tm, locale: *mut c_void) -> usize;
    fn _set_thread_local_invalid_parameter_handler(handler: InvalidParameterHandler) -> InvalidParameterHandler;
}

/// The C runtime's `"C"` locale, which lives as long as the process does.
struct CLocale(*mut c_void);

// SAFETY: a `_locale_t` isn't changed once it's created, and the C runtime's
// `_l` functions only read the one they're given, so threads may share it.
unsafe impl Send for CLocale {}
// SAFETY: as above.
unsafe impl Sync for CLocale {}

/// The `"C"` locale, so that `%a` and `%b` are English whatever OBS's locale,
/// or `None` if the C runtime couldn't make it.
fn c_locale() -> Option<&'static CLocale> {
    static LOCALE: OnceLock<Option<CLocale>> = OnceLock::new();

    LOCALE
        .get_or_init(|| {
            // SAFETY: the name is a NUL-terminated string, and LC_ALL a
            // category.
            let locale = unsafe { _create_locale(LC_ALL, c"C".as_ptr()) };
            (!locale.is_null()).then_some(CLocale(locale))
        })
        .as_ref()
}

/// Returns, so that a function given an invalid parameter, as `strftime` is a
/// directive it doesn't know, returns its error rather than ending the
/// process, as the C runtime's default handler does.
unsafe extern "C" fn ignore_invalid_parameter(
    _expression: *const u16,
    _function: *const u16,
    _file: *const u16,
    _line: c_uint,
    _reserved: usize,
) {
}

/// Replaces this thread's invalid parameter handler with one that returns,
/// until it's dropped.
struct IgnoreInvalidParameters {
    previous: InvalidParameterHandler,
}

impl IgnoreInvalidParameters {
    fn new() -> Self {
        // SAFETY: the handler is a function of the C runtime's own type for
        // them, which lives as long as the process does.
        Self { previous: unsafe { _set_thread_local_invalid_parameter_handler(Some(ignore_invalid_parameter)) } }
    }
}

impl Drop for IgnoreInvalidParameters {
    fn drop(&mut self) {
        // SAFETY: the handler is the one this thread had before, or none.
        unsafe { _set_thread_local_invalid_parameter_handler(self.previous) };
    }
}

/// `seconds` since 1970-01-01, in UTC, as `strftime` writes them by
/// `expanded`, a format that isn't empty, with GNU `date`'s directives
/// written out already.
pub fn strftime(expanded: &str, seconds: i64) -> Option<String> {
    let locale = c_locale()?;
    // No longer than its UTF-8, so within EXPANDED_MAX with its NUL.
    let wide_format: Vec<u16> = expanded.encode_utf16().chain([0]).collect();

    let mut tm = Tm::default();
    // SAFETY: both point at values of the types the function takes, which
    // live through the call.
    if unsafe { _gmtime64_s(&mut tm, &seconds) } != 0 {
        return None;
    }

    // strftime returns 0 for a directive it refuses, which can't be told from
    // a result that doesn't fit; a format that isn't empty never makes an
    // empty result in the "C" locale.
    let mut wide = [0u16; EXPANDED_MAX];
    let len = {
        let _ignoring = IgnoreInvalidParameters::new();
        // SAFETY: `wide` holds the EXPANDED_MAX characters it's said to,
        // `wide_format` ends in a NUL, `tm` was filled in above, and the
        // locale is the C runtime's own, never freed.
        unsafe { _wcsftime_l(wide.as_mut_ptr(), wide.len(), wide_format.as_ptr(), &tm, locale.0) }
    };
    if len == 0 {
        return None;
    }
    String::from_utf16(&wide[..len]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format;

    /// 2026-12-08T21:04:05Z.
    const INSTANT_NS: i64 = 1_796_763_845 * 1_000_000_000;

    #[test]
    fn a_refused_directive_is_no_text_and_not_fatal() {
        // Directives the C runtime doesn't know, a width on one that takes
        // none, and a % at the end.
        assert_eq!(format("%Q", INSTANT_NS), None);
        assert_eq!(format("%5d", INSTANT_NS), None);
        assert_eq!(format("%H%", INSTANT_NS), None);

        // The thread's own handler is back: none, as a thread starts with.
        // SAFETY: setting no handler is what the thread already has.
        assert!(unsafe { _set_thread_local_invalid_parameter_handler(None) }.is_none());
        // And the next format is written as ever.
        assert_eq!(format("%H", INSTANT_NS).as_deref(), Some("21"));
    }
}
