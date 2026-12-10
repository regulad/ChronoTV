// SPDX-License-Identifier: AGPL-3.0-or-later

//! Writes a UTC time as the clock source's format directs (AGENTS.md, "The
//! clock source"): the C runtime's `strftime` directives, in UTC, and GNU
//! `date`'s for what `strftime` lacks or gets wrong in UTC, as `date -u`
//! writes them. Nothing here depends on libobs, so its tests run on their
//! own.
//!
//! The directives stay the C runtime's, through its `_wcsftime_l`, rather
//! than a Rust library's own reading of them: a format that someone saved in a
//! scene, the C runtime's `#` flag in it for example, means what it did.

#[cfg(not(windows))]
compile_error!("The clock's format uses the Windows C runtime's strftime; ChronoTV supports only Windows.");

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

/// The clock source's format until one is set: `2026-12-08 21:04:05.117Z`.
pub const DEFAULT_FORMAT: &str = "%Y-%m-%d %H:%M:%S.%3NZ";

/// The clock slide as the status bar writes it after the time's `Z`, as
/// Parker asked (2026-12-10; AGENTS.md, "The clock slide"): nothing where
/// there's none, and otherwise the seconds, signed, to the millisecond and no
/// further than it takes, as `-10s`, `-4.5s` and `-0.25s`.
pub fn slide_suffix(slide_ns: i64) -> String {
    let ms = slide_ns / 1_000_000;

    if ms == 0 {
        return String::new();
    }
    let sign = if ms < 0 { '-' } else { '+' };
    let (seconds, fraction) = (ms.unsigned_abs() / 1000, ms.unsigned_abs() % 1000);

    if fraction == 0 {
        format!("{sign}{seconds}s")
    } else {
        let digits = format!("{fraction:03}");

        format!("{sign}{seconds}.{}s", digits.trim_end_matches('0'))
    }
}

const NS_PER_S: i64 = 1_000_000_000;

/// Room for a format once GNU `date`'s directives are written out, and for
/// what `strftime` makes of it, in characters, with the NUL that ends each.
const EXPANDED_MAX: usize = 1024;

/// A `%N`'s width counts digits up to this; more are padded only as far.
const MAX_WIDTH: usize = 64;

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

/// `format` with GNU `date`'s directives written out, and everything else,
/// the C runtime's directives and `%%` among them, left for `strftime`. `None`
/// if it comes to [`EXPANDED_MAX`] bytes or more. `%` never occurs inside a
/// UTF-8 sequence, so bytes will do.
fn expand(format: &str, seconds: i64, ns: u32) -> Option<String> {
    let f = format.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < f.len() {
        if out.len() >= EXPANDED_MAX {
            return None;
        }
        if f[i] != b'%' {
            out.push(f[i]);
            i += 1;
            continue;
        }

        // The directive's letter, past any width.
        let mut d = i + 1;
        let mut width = 0;
        while let Some(digit) = f.get(d).filter(|byte| byte.is_ascii_digit()) {
            if width < MAX_WIDTH {
                width = width * 10 + usize::from(digit - b'0');
            }
            d += 1;
        }
        let has_width = d > i + 1;

        match f.get(d) {
            Some(b'N') => {
                let width = if width == 0 { 9 } else { width.min(MAX_WIDTH) };
                let digits = format!("{ns:09}");
                out.extend(&digits.as_bytes()[..width.min(9)]);
                out.extend(std::iter::repeat_n(b'0', width.saturating_sub(9)));
                i = d + 1;
            }
            // Only %N takes a width: the rest goes to strftime as written,
            // which refuses it.
            _ if has_width => {
                out.extend(&f[i..d]);
                i = d;
            }
            Some(b's') => {
                out.extend(seconds.to_string().bytes());
                i = d + 1;
            }
            Some(b'z') => {
                out.extend(b"+0000");
                i = d + 1;
            }
            Some(b':') if f.get(d + 1) == Some(&b'z') => {
                out.extend(b"+00:00");
                i = d + 2;
            }
            Some(b'Z') => {
                out.extend(b"UTC");
                i = d + 1;
            }
            // The C runtime's flag, with its directive.
            Some(b'#') if d + 1 < f.len() => {
                out.extend(&f[i..d + 2]);
                i = d + 2;
            }
            Some(_) => {
                out.extend(&f[i..d + 1]);
                i = d + 1;
            }
            // A % at the end, which strftime refuses.
            None => {
                out.push(b'%');
                i += 1;
            }
        }
    }

    if out.len() >= EXPANDED_MAX {
        return None;
    }
    // Whole directives were replaced, each of them ASCII, so it's still UTF-8.
    String::from_utf8(out).ok()
}

/// `utc_ns`, UTC in nanoseconds since 1970-01-01, as `format` directs:
/// - `strftime`'s directives as the C runtime has them, in the `"C"` locale,
///   so that `%a` and `%b` are English whatever OBS's locale;
/// - GNU `date`'s `%N`, the second's nanoseconds, and `%<width>N`, its first
///   `width` digits, truncated, not rounded: `%3N` for milliseconds (gnulib's
///   `lib/strftime.c`, case `'N'`);
/// - GNU `date`'s `%s`, the seconds since 1970-01-01;
/// - `%z` as `+0000`, `%:z` as `+00:00` and `%Z` as `UTC`, as `date -u`
///   writes them: the C runtime's give the local zone, whatever the time.
///
/// `None` if `format` holds a directive the C runtime refuses, `utc_ns` is
/// before 1970, or the format written out or the text comes to 1024
/// characters or more. A refused directive is never fatal: the C runtime's
/// invalid parameter handler is replaced, on this thread, while it formats.
pub fn format(format: &str, utc_ns: i64) -> Option<String> {
    if utc_ns < 0 {
        return None;
    }
    let locale = c_locale()?;

    let seconds = utc_ns / NS_PER_S;
    let ns = u32::try_from(utc_ns % NS_PER_S).ok()?;

    let expanded = expand(format, seconds, ns)?;
    if expanded.is_empty() {
        return Some(expanded);
    }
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

    /// 2026-12-08T21:04:05.117999999Z, a Tuesday: 1796763845 s after
    /// 1970-01-01.
    const INSTANT_NS: i64 = 1_796_763_845 * 1_000_000_000 + 117_999_999;

    fn formatted(directives: &str) -> Option<String> {
        format(directives, INSTANT_NS)
    }

    #[test]
    fn the_default_format_is_iso_8601_to_the_millisecond() {
        assert_eq!(formatted(DEFAULT_FORMAT).as_deref(), Some("2026-12-08 21:04:05.117Z"));
    }

    #[test]
    fn a_slide_is_written_in_seconds_to_the_millisecond() {
        assert_eq!(slide_suffix(0), "");
        assert_eq!(slide_suffix(-999_999), "", "under a millisecond");
        assert_eq!(slide_suffix(-10_000_000_000), "-10s");
        assert_eq!(slide_suffix(-4_500_000_000), "-4.5s");
        assert_eq!(slide_suffix(-250_000_000), "-0.25s");
        assert_eq!(slide_suffix(-4_004_000_000), "-4.004s");
        assert_eq!(slide_suffix(-1_000_000), "-0.001s");
        // A slide is never ahead, but the sign says so if it is.
        assert_eq!(slide_suffix(2_000_000_000), "+2s");
        // After the default format's Z, as the status bar shows it.
        let shown = formatted(DEFAULT_FORMAT).unwrap() + &slide_suffix(-10_000_000_000);
        assert_eq!(shown, "2026-12-08 21:04:05.117Z-10s");
    }

    #[test]
    fn gnu_dates_directives_are_written_out() {
        // %N: nanoseconds, truncated to a width, zeros past 9.
        assert_eq!(formatted("%N").as_deref(), Some("117999999"));
        assert_eq!(formatted("%1N|%3N|%6N|%0N").as_deref(), Some("1|117|117999|117999999"));
        assert_eq!(formatted("%12N").as_deref(), Some("117999999000"));
        assert_eq!(formatted("%s").as_deref(), Some("1796763845"));
        // UTC, as `date -u` writes it, not the local zone.
        assert_eq!(formatted("%z %:z %Z").as_deref(), Some("+0000 +00:00 UTC"));
        // A width past the most that counts is padded only as far.
        assert_eq!(formatted("%999N").map(|text| text.len()), Some(MAX_WIDTH));
    }

    #[test]
    fn the_c_runtimes_directives_are_its_own() {
        // In the "C" locale, and with its # flag.
        assert_eq!(formatted("%a %b %#d %j").as_deref(), Some("Tue Dec 8 342"));
        assert_eq!(formatted("100%% at %H%%N").as_deref(), Some("100% at 21%N"));
        // UTF-8 text around the directives: a middle dot and a watch.
        assert_eq!(formatted("Time \u{b7} %H:%M \u{231a}").as_deref(), Some("Time \u{b7} 21:04 \u{231a}"));
        assert_eq!(formatted("").as_deref(), Some(""));
    }

    #[test]
    fn a_refused_directive_is_no_text_and_not_fatal() {
        // Directives the C runtime doesn't know, a width on one that takes
        // none, and a % at the end.
        assert_eq!(formatted("%Q"), None);
        assert_eq!(formatted("%5d"), None);
        assert_eq!(formatted("%H%"), None);

        // The thread's own handler is back: none, as a thread starts with.
        // SAFETY: setting no handler is what the thread already has.
        assert!(unsafe { _set_thread_local_invalid_parameter_handler(None) }.is_none());
        // And the next format is written as ever.
        assert_eq!(formatted("%H").as_deref(), Some("21"));
    }

    #[test]
    fn text_of_1024_characters_or_more_does_not_fit() {
        // Four characters for each %Y.
        assert_eq!(formatted(&"%Y".repeat(255)).map(|text| text.len()), Some(1020));
        assert_eq!(formatted(&"%Y".repeat(256)), None);
        // The format itself, written out.
        assert_eq!(formatted(&"a".repeat(1023)).map(|text| text.len()), Some(1023));
        assert_eq!(formatted(&"a".repeat(1024)), None);
        // What GNU date's directives come to counts, not their own length.
        assert_eq!(formatted(&"%64N".repeat(15)).map(|text| text.len()), Some(960));
        assert_eq!(formatted(&"%64N".repeat(16)), None);
    }

    #[test]
    fn a_time_before_1970_has_no_text() {
        assert_eq!(format("%Y", -1), None);
        assert_eq!(format("%Y", 0).as_deref(), Some("1970"));
    }
}
