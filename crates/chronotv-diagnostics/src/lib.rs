// SPDX-License-Identifier: AGPL-3.0-or-later

//! Diagnostics: crash reports, errors and usage statistics, sent to Sentry
//! through its SDK for C, sentry-native, with nothing that identifies anyone
//! (AGENTS.md, "Diagnostics"; PRIVACY.md). The plugin and the installer's
//! custom actions share this, each with its own Sentry project. Nothing here
//! depends on libobs.
//!
//! Everything does nothing while diagnostics are off, so callers needn't
//! check.
//!
//! sentry-native 0.17 (`third_party/sentry-native`, MIT) is built with its
//! in-process crash backend and WinHTTP (`CMakeLists.txt`), as Warlock's
//! daemon uses it (`crates/warlock/src/diagnostics.rs` there), whose choices
//! these follow:
//!
//! - Only in releases: the plugin's and the installer's DSNs are built in
//!   only for a tag's build, or a trial's (`CHRONOTV_DSNS`, `CMakeLists.txt`).
//!   Any other build passes an empty one and sends nothing.
//! - Off when the process's environment has `DO_NOT_TRACK` set to anything
//!   but empty, `0` or `false`: OBS's for the plugin, Windows Installer's for
//!   the custom actions.
//! - The same user, `anonymous`, on every computer, set before any session:
//!   otherwise sentry-native puts the installation ID it keeps in its
//!   database on every event and session.
//! - The modules an event lists keep only their file names (`scrub.rs`):
//!   their paths can name the user's folder.
//! - Crashes only in ChronoTV's code. Starting, the in-process backend makes
//!   itself the process's unhandled-exception filter and the C runtime's
//!   SIGABRT handler, and sets the error mode to `SEM_FAILCRITICALERRORS`
//!   (`startup_inproc_backend` in `src/backends/sentry_backend_inproc.c`,
//!   alike in 0.17.6 and 0.17.7). In OBS it would report every crash of the
//!   process as ours, OBS's and its other plugins' too, and its filter never
//!   calls the one it replaced, so OBS's crash log and dialog would be gone.
//!   So all three are put back right after `sentry_init()`, and each entry
//!   point into ChronoTV's code reports its own crashes ([`guard`]) through
//!   `sentry_handle_exception()`, the SDK's call for exceptions handled by
//!   hand. The backend's handler thread writes the crash to the database, and
//!   the next start sends it. Updating sentry-native means reading
//!   `startup_inproc_backend` again.

// Windows' alone: on Linux, ChronoTV sends no diagnostics, and the plugin has
// a stand-in for this crate (`diagnostics.rs` in `chronotv-plugin`).
#![cfg(windows)]

mod clock;
mod guard;
mod scrub;
mod sys;
mod system;
mod transaction;
mod transport;
mod value;

use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem;
use std::os::windows::ffi::OsStrExt;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};

use windows_sys::Win32::System::Diagnostics::Debug::{
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, GetErrorMode, LPTOP_LEVEL_EXCEPTION_FILTER, SetErrorMode,
    SetUnhandledExceptionFilter,
};

pub use clock::clock;
pub use guard::{guard, report_panics};
pub use transaction::{Data, Status, Transaction, begin, context};
pub use transport::Transport;

/// How long stopping waits for what's left to be sent, in milliseconds.
const SHUTDOWN_TIMEOUT_MS: u64 = 2000;

/// The C runtime's SIGABRT, and what its `signal()` takes to read a handler
/// without changing it, and returns when it fails: `SIGABRT`, `SIG_GET` and
/// `SIG_ERR` in the Windows SDK's `ucrt/signal.h` (10.0.26100.0).
const SIGABRT: c_int = 22;
const SIG_GET: usize = 2;
const SIG_ERR: usize = usize::MAX;

unsafe extern "C" {
    /// The C runtime's. A handler is a `void (*)(int)`, or one of the
    /// values above.
    fn signal(signal: c_int, handler: usize) -> usize;

    /// `shim.c`'s, which formats what the SDK says, and hands it to the
    /// function `userdata` points to.
    fn chronotv_diagnostics_logger(
        level: sys::sentry_level_t,
        message: *const c_char,
        args: sys::va_list,
        userdata: *mut c_void,
    );
}

static RUNNING: AtomicBool = AtomicBool::new(false);

/// Held while starting and stopping, which change what the whole process
/// shares.
static LIFECYCLE: Mutex<()> = Mutex::new(());

/// Where what the SDK says of itself goes.
static SDK_LOG: RwLock<Option<fn(&str)>> = RwLock::new(None);

/// The unhandled-exception filter the backend replaces.
static REPLACED_FILTER: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// What `chronotv_diagnostics_logger` gets as its `userdata`.
static SAID: unsafe extern "C" fn(*const c_char) = sdk_said;

/// What starting takes.
pub struct Options<'a> {
    /// Where to send. Empty in any build but a release, which then sends
    /// nothing.
    pub dsn: &'a str,
    /// The release every event names: `chronotv@<version>`, with `+<commit>`
    /// for any build but a tag's.
    pub release: &'a str,
    /// `production` for a tag's build, `development` for any other.
    pub environment: &'a str,
    /// The folder that keeps what isn't sent yet: a crash, until the next
    /// start.
    pub database: &'a Path,
    /// Where what sentry-native says of itself goes, from warnings up: never
    /// while crashing.
    pub log: Option<fn(&str)>,
    /// `None`, for WinHTTP, but in the tests, which take what would be sent.
    pub transport: Option<Transport>,
}

/// A string as the SDK's `_n` functions take one: they copy that many bytes,
/// and need no terminator.
pub(crate) fn raw(text: &str) -> (*const c_char, usize) {
    (text.as_ptr().cast(), text.len())
}

/// Stands in for the replaced filter while `sentry_init()` runs, so that the
/// process is never without one: it hands everything on.
unsafe extern "system" fn forward(exception: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: null, or a filter that SetUnhandledExceptionFilter() returned,
    // which is all that start() stores there.
    let replaced: LPTOP_LEVEL_EXCEPTION_FILTER = unsafe { mem::transmute(REPLACED_FILTER.load(Ordering::SeqCst)) };

    match replaced {
        // SAFETY: Windows gave this filter the exception, which the replaced
        // one takes as it would have.
        Some(filter) => unsafe { filter(exception) },
        None => EXCEPTION_CONTINUE_SEARCH,
    }
}

/// What the SDK says of itself, from `shim.c`'s logger.
unsafe extern "C" fn sdk_said(text: *const c_char) {
    let log = *SDK_LOG.read().unwrap_or_else(PoisonError::into_inner);

    if let Some(log) = log
        && !text.is_null()
    {
        // SAFETY: the logger's own buffer, which vsnprintf() terminated.
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        // A panic can't cross into the SDK's C.
        let _ = panic::catch_unwind(AssertUnwindSafe(|| log(&text)));
    }
}

/// Whether a `DO_NOT_TRACK` of `value` asks for no tracking: set to anything
/// but empty, `0` or `false`. `None` is unset.
pub fn do_not_track(value: Option<&str>) -> bool {
    let value = value.unwrap_or_default().trim_matches([' ', '\t', '\r', '\n']);

    !(value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false"))
}

/// Whether this process's environment asks for no tracking.
fn turned_off() -> bool {
    match std::env::var_os("DO_NOT_TRACK") {
        None => false,
        // What isn't Unicode is none of the values that don't count.
        Some(value) => value.to_str().is_none_or(|value| do_not_track(Some(value))),
    }
}

/// Starts diagnostics, sending to `options.dsn` and keeping what isn't sent
/// yet in `options.database`, unless the DSN is empty or `DO_NOT_TRACK` says
/// not to. Leaves the process's unhandled-exception filter, SIGABRT handler
/// and error mode as they were. Returns whether diagnostics are on.
pub fn start(options: Options<'_>) -> bool {
    let _lifecycle = LIFECYCLE.lock().unwrap_or_else(PoisonError::into_inner);

    if on() || options.dsn.is_empty() || turned_off() {
        // Dropped with the rest, a transport is freed.
        return on();
    }

    let (dsn, dsn_len) = raw(options.dsn);
    let (release, release_len) = raw(options.release);
    let (environment, environment_len) = raw(options.environment);
    let database: Vec<u16> = options.database.as_os_str().encode_wide().collect();

    // SAFETY: the SDK's own calls on the options it made, with strings it
    // copies; and Windows' and the C runtime's, which take any value they
    // returned.
    let failed = unsafe {
        let sdk = sys::sentry_options_new();
        if sdk.is_null() {
            return false;
        }
        sys::sentry_options_set_dsn_n(sdk, dsn, dsn_len);
        sys::sentry_options_set_release_n(sdk, release, release_len);
        sys::sentry_options_set_environment_n(sdk, environment, environment_len);
        sys::sentry_options_set_database_pathw_n(sdk, database.as_ptr(), database.len());
        sys::sentry_options_set_traces_sample_rate(sdk, 1.0);
        // A session starts by hand (session()), once the user is set: the
        // SDK's own would carry its installation ID.
        sys::sentry_options_set_auto_session_tracking(sdk, 0);
        sys::sentry_options_set_shutdown_timeout(sdk, SHUTDOWN_TIMEOUT_MS);
        sys::sentry_options_set_before_send(sdk, Some(scrub::before_send), ptr::null_mut());
        if let Some(log) = options.log {
            // What the SDK says of itself, from warnings up; not while
            // crashing, when the log's locks may be held.
            *SDK_LOG.write().unwrap_or_else(PoisonError::into_inner) = Some(log);
            sys::sentry_options_set_debug(sdk, 1);
            sys::sentry_options_set_logger_level(sdk, sys::SENTRY_LEVEL_WARNING);
            sys::sentry_options_set_logger_enabled_when_crashed(sdk, 0);
            sys::sentry_options_set_logger(sdk, Some(chronotv_diagnostics_logger), (&raw const SAID).cast_mut().cast());
        }
        if let Some(transport) = options.transport {
            sys::sentry_options_set_transport(sdk, transport.into_raw());
        }

        // What the backend replaces, put back once it has started. SIG_GET
        // reads the handler without changing it.
        let error_mode = GetErrorMode();
        let abort_handler = signal(SIGABRT, SIG_GET);
        let replaced = SetUnhandledExceptionFilter(Some(forward));
        REPLACED_FILTER.store(replaced.map_or(ptr::null_mut(), |filter| filter as *mut c_void), Ordering::SeqCst);
        let failed = sys::sentry_init(sdk) != 0;
        SetUnhandledExceptionFilter(replaced);
        if abort_handler != SIG_ERR {
            signal(SIGABRT, abort_handler);
        }
        SetErrorMode(error_mode);
        failed
    };
    if failed {
        *SDK_LOG.write().unwrap_or_else(PoisonError::into_inner) = None;
        return false;
    }

    // The same user on every computer, in place of the installation ID.
    let user = value::object();
    value::set(user, "id", value::text("anonymous"));
    // SAFETY: the SDK takes the value.
    unsafe { sys::sentry_set_user(user) };
    RUNNING.store(true, Ordering::SeqCst);
    system::set_context();
    true
}

/// Ends the session, if one started, sends what's left, for at most 2 s, and
/// stops.
pub fn stop() {
    let _lifecycle = LIFECYCLE.lock().unwrap_or_else(PoisonError::into_inner);

    if !RUNNING.swap(false, Ordering::SeqCst) {
        return;
    }
    // SAFETY: the C runtime's and the SDK's, which take no arguments of ours
    // but a handler the C runtime returned.
    unsafe {
        // Closing, the backend puts back the SIGABRT handler it found at
        // start, which may since have changed. The filter it puts back only
        // if its own is still there.
        let abort_handler = signal(SIGABRT, SIG_GET);
        sys::sentry_close();
        if abort_handler != SIG_ERR {
            signal(SIGABRT, abort_handler);
        }
    }
    *SDK_LOG.write().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Whether diagnostics are on.
pub fn on() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Why diagnostics are on or off, for a log: `dsn` as given to [`start`].
pub fn state(dsn: &str) -> &'static str {
    if on() {
        "ChronoTV sends diagnostics (PRIVACY.md)"
    } else if dsn.is_empty() {
        "this build of ChronoTV isn't a release, so it sends no diagnostics"
    } else if turned_off() {
        "DO_NOT_TRACK is set, so ChronoTV sends no diagnostics"
    } else {
        "Sentry's SDK wouldn't start, so ChronoTV sends no diagnostics"
    }
}

/// Starts a session, for release health: the plugin's runs are sessions, the
/// custom actions' aren't.
pub fn session() {
    if on() {
        // SAFETY: the SDK's, which takes nothing.
        unsafe { sys::sentry_start_session() };
    }
}

/// A warning, as a breadcrumb that the next event carries. Never anything
/// identifying.
pub fn warning(text: &str) {
    if !on() {
        return;
    }
    let (kind, kind_len) = raw("default");
    let (message, message_len) = raw(text);
    // SAFETY: the SDK copies both strings, and takes the breadcrumb.
    unsafe {
        let breadcrumb = sys::sentry_value_new_breadcrumb_n(kind, kind_len, message, message_len);
        value::set(breadcrumb, "level", value::text("warning"));
        sys::sentry_add_breadcrumb(breadcrumb);
    }
}

/// An error, as an event. Never anything identifying.
pub fn error(text: &str) {
    if !on() {
        return;
    }
    let (logger, logger_len) = raw("chronotv");
    let (message, message_len) = raw(text);
    // SAFETY: the SDK copies both strings, and takes the event.
    unsafe {
        sys::sentry_capture_event(sys::sentry_value_new_message_event_n(
            sys::SENTRY_LEVEL_ERROR,
            logger,
            logger_len,
            message,
            message_len,
        ));
    }
}

/// A tag on every event that follows.
pub fn tag(key: &str, value: &str) {
    if !on() {
        return;
    }
    let (key, key_len) = raw(key);
    let (value, value_len) = raw(value);
    // SAFETY: the SDK copies both strings.
    unsafe { sys::sentry_set_tag_n(key, key_len, value, value_len) };
}

/// Takes `key`'s tag off the events that follow.
pub fn untag(key: &str) {
    if !on() {
        return;
    }
    let (key, key_len) = raw(key);
    // SAFETY: the SDK only reads the string.
    unsafe { sys::sentry_remove_tag_n(key, key_len) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn do_not_track_counts_when_set_to_anything_but_empty_0_or_false() {
        assert!(!do_not_track(None), "unset");
        assert!(!do_not_track(Some("")), "empty");
        assert!(!do_not_track(Some(" 0 ")), "0");
        assert!(!do_not_track(Some("FALSE")), "false");
        assert!(do_not_track(Some("1")), "1");
        assert!(do_not_track(Some("no")), "anything else");
    }
}
