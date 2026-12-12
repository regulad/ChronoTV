// SPDX-License-Identifier: AGPL-3.0-or-later

//! On Linux: glibc's `strftime_l`, in the `"C"` locale, with Microsoft's `#`
//! flag made glibc's.
//!
//! In Microsoft's C runtime, `#` drops a number's leading zeros (`%#d` is
//! `8`), and is ignored on a name or a zone; on `%c` and `%x` it asks for the
//! long date, which glibc's `"C"` locale has no form of (Microsoft Learn,
//! "strftime, wcsftime"). glibc's `#` swaps a name's case, and its `-` drops
//! the zeros (strftime(3)). So a format saved on Windows means what it did,
//! but for a long date, which is the short one here.

use std::ffi::{CString, c_char};
use std::ptr;
use std::sync::OnceLock;

use crate::EXPANDED_MAX;

unsafe extern "C" {
    // POSIX.1-2008's, which glibc has (strftime(3)).
    fn strftime_l(
        out: *mut c_char,
        max: usize,
        format: *const c_char,
        tm: *const libc::tm,
        locale: libc::locale_t,
    ) -> usize;
}

/// The directives whose number Microsoft's `#` writes without its leading
/// zeros.
const NUMBERS: &[u8] = b"dHIjmMSUwWyY";

/// glibc's `"C"` locale, which lives as long as the process does.
struct CLocale(libc::locale_t);

// SAFETY: a locale isn't changed once it's made, and the `_l` functions only
// read the one they're given, so threads may share it.
unsafe impl Send for CLocale {}
// SAFETY: as above.
unsafe impl Sync for CLocale {}

/// The `"C"` locale, so that `%a` and `%b` are English whatever OBS's locale,
/// or `None` if glibc couldn't make it.
fn c_locale() -> Option<&'static CLocale> {
    static LOCALE: OnceLock<Option<CLocale>> = OnceLock::new();

    LOCALE
        .get_or_init(|| {
            // SAFETY: the name is a NUL-terminated string, and the base null,
            // for a locale of its own.
            let locale = unsafe { libc::newlocale(libc::LC_ALL_MASK, c"C".as_ptr(), ptr::null_mut()) };
            (!locale.is_null()).then_some(CLocale(locale))
        })
        .as_ref()
}

/// `format` with Microsoft's `#` flag as glibc writes the same: `-` on a
/// number, and nothing on anything else.
fn glibc_flags(format: &str) -> String {
    let f = format.as_bytes();
    let mut out = Vec::with_capacity(f.len());
    let mut i = 0;

    while i < f.len() {
        match (f[i], f.get(i + 1), f.get(i + 2)) {
            (b'%', Some(b'#'), Some(directive)) => {
                out.push(b'%');
                if NUMBERS.contains(directive) {
                    out.push(b'-');
                }
                out.push(*directive);
                i += 3;
            }
            // `%%` is a percent sign, and nothing after it is a directive.
            (b'%', Some(&next), _) => {
                out.extend([b'%', next]);
                i += 2;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    // Only ASCII was replaced, so it's still UTF-8.
    String::from_utf8(out).unwrap_or_default()
}

/// `seconds` since 1970-01-01, in UTC, as `strftime` writes them by
/// `expanded`, a format that isn't empty, with GNU `date`'s directives
/// written out already.
pub fn strftime(expanded: &str, seconds: i64) -> Option<String> {
    let locale = c_locale()?;
    let format = CString::new(glibc_flags(expanded)).ok()?;

    // SAFETY: a struct of integers, and a pointer glibc leaves alone.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both point at values of the types the function takes, which
    // live through the call.
    if unsafe { libc::gmtime_r(&seconds, &mut tm) }.is_null() {
        return None;
    }

    // strftime returns 0 for a result that doesn't fit; a format that isn't
    // empty never makes an empty result in the "C" locale.
    let mut out = [0u8; EXPANDED_MAX];
    // SAFETY: `out` holds the EXPANDED_MAX bytes it's said to, `format` ends
    // in a NUL, `tm` was filled in above, and the locale is glibc's own, never
    // freed.
    let len = unsafe { strftime_l(out.as_mut_ptr().cast(), out.len(), format.as_ptr(), &tm, locale.0) };
    if len == 0 {
        return None;
    }
    String::from_utf8(out[..len].to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format;

    /// 2026-12-08T21:04:05Z, a Tuesday.
    const INSTANT_NS: i64 = 1_796_763_845 * 1_000_000_000;

    #[test]
    fn the_hash_flag_means_what_it_does_on_windows() {
        assert_eq!(glibc_flags("%#d %#H %#a %#Z %%#d"), "%-d %-H %a %Z %%#d");
        assert_eq!(format("%#d.%#m.%Y %#I %#a", INSTANT_NS).as_deref(), Some("8.12.2026 9 Tue"));
    }

    #[test]
    fn a_directive_glibc_does_not_know_is_written_as_it_is() {
        assert_eq!(format("%Q", INSTANT_NS).as_deref(), Some("%Q"));
    }
}
