// SPDX-License-Identifier: AGPL-3.0-or-later

//! What surrounds each entry point into ChronoTV's code: a crash in it is
//! reported, then goes on to whoever handles it; a panic in it is reported,
//! and stops there.

use std::any::Any;
use std::ffi::{c_int, c_void};
use std::panic::{self, AssertUnwindSafe};
use std::ptr;
use std::sync::Once;

use windows_sys::Win32::Foundation::{EXCEPTION_BREAKPOINT, EXCEPTION_SINGLE_STEP, EXCEPTION_STACK_OVERFLOW};
use windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_CONTINUE_SEARCH;

use crate::{on, raw, sys, value};

/// What MSVC's `throw` raises: a C++ exception, which code above the entry
/// point may yet catch. A Rust panic is one too.
const CPP_EXCEPTION: u32 = 0xE06D_7363;

unsafe extern "C" {
    /// `shim.c`'s: runs `body(context)` under an `__except` whose filter is
    /// `crashed`.
    fn chronotv_diagnostics_guard(
        body: unsafe extern "C" fn(*mut c_void),
        context: *mut c_void,
        crashed: unsafe extern "C" fn(*const sys::EXCEPTION_POINTERS) -> c_int,
    );
}

/// The filter of the `__except` around an entry point: reports the crash,
/// then returns `EXCEPTION_CONTINUE_SEARCH`, so that it goes on to whoever
/// handles it, OBS's crash handler or Windows Installer.
unsafe extern "C" fn crashed(exception: *const sys::EXCEPTION_POINTERS) -> c_int {
    // SAFETY: an __except's filter gets the exception it's asked about, which
    // stays where it is while the filter runs.
    let (pointers, code) = unsafe { (*exception, (*(*exception).ExceptionRecord).ExceptionCode) };

    // Breakpoints and single steps are a debugger's, and code above may yet
    // catch a C++ exception. A stack overflow leaves too little stack to
    // report it: the crash goes on to OBS's handler unreported.
    if !on()
        || code == CPP_EXCEPTION
        || [EXCEPTION_BREAKPOINT, EXCEPTION_SINGLE_STEP, EXCEPTION_STACK_OVERFLOW].contains(&code.cast_signed())
    {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let context = sys::sentry_ucontext_t { exception_ptrs: pointers };
    // SAFETY: the SDK reads the exception while this filter runs.
    unsafe { sys::sentry_handle_exception(&raw const context) };
    EXCEPTION_CONTINUE_SEARCH
}

/// Runs `body` as an entry point into ChronoTV's code, and returns what it
/// returns. Only what happens within such entry points is reported:
///
/// - a crash, such as an access violation, which then goes on to whoever
///   handles it, as if this weren't here. Nothing of `body` is dropped;
/// - a panic, where [`report_panics`] is in place, which stops here: `body`
///   is unwound, and this returns `default`, so that OBS carries on without
///   what `body` was doing.
///
/// Code that runs other programs' code while it waits, as `MessageBoxW` runs
/// OBS's windows, stays outside, or their crashes would be reported as ours.
pub fn guard<R, F: FnOnce() -> R>(default: R, body: F) -> R {
    struct Call<R, F> {
        body: Option<F>,
        result: Option<R>,
    }

    unsafe extern "C" fn run<R, F: FnOnce() -> R>(context: *mut c_void) {
        // SAFETY: guard() hands the C guard its own Call<R, F>, which nothing
        // else touches until the C guard returns.
        let call = unsafe { &mut *context.cast::<Call<R, F>>() };

        if let Some(body) = call.body.take() {
            // A panic can't cross the C guard above this.
            call.result = panic::catch_unwind(AssertUnwindSafe(body)).ok();
        }
    }

    let mut call = Call { body: Some(body), result: None };

    // SAFETY: the C guard calls run() once, with the Call it's given, which
    // outlives the call.
    unsafe { chronotv_diagnostics_guard(run::<R, F>, (&raw mut call).cast(), crashed) };
    call.result.unwrap_or(default)
}

/// What a panic said.
fn payload_text(payload: &(dyn Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text
    } else {
        "a panic without a message"
    }
}

/// A panic as an error, with the stack it happened on. It's handled: the
/// [`guard`] around it keeps it from ending the process.
fn capture_panic(text: &str) {
    if !on() {
        return;
    }
    let (kind, kind_len) = raw("panic");
    let (message, message_len) = raw(text);
    let mechanism = value::object();

    value::set(mechanism, "type", value::text("panic"));
    value::set(mechanism, "handled", value::flag(true));
    // SAFETY: the SDK copies both strings, reads this thread's stack for a
    // null list of addresses, and takes the exception and the event.
    unsafe {
        let exception = sys::sentry_value_new_exception_n(kind, kind_len, message, message_len);
        let event = sys::sentry_value_new_event();

        sys::sentry_value_set_stacktrace(exception, ptr::null_mut(), 0);
        value::set(exception, "mechanism", mechanism);
        value::set(event, "level", value::text("error"));
        value::set(event, "logger", value::text("chronotv"));
        sys::sentry_event_add_exception(event, exception);
        sys::sentry_capture_event(event);
    }
}

/// What Sentry gets of a panic's message. Only a message the code holds whole
/// is the code's own, and identifies no one. A formatted one may quote what
/// the code was working on, as a slice's error quotes its string, which may
/// be a time server's name or what someone typed into a clock source: that
/// stays in the log, on the computer it's about.
fn reported(payload: &(dyn Any + Send)) -> &str {
    if payload.is::<String>() { "a panic, its message kept to the log" } else { payload_text(payload) }
}

/// `message`, and where the panic happened, in ChronoTV's source as it was
/// built.
fn placed(message: &str, place: Option<&panic::Location<'_>>) -> String {
    match place {
        Some(place) => format!("{message}, at {}:{}", place.file(), place.line()),
        None => message.to_owned(),
    }
}

/// Has every panic in this module's Rust said to `log`, and reported as an
/// error, with where it happened: once, for the process's whole run. A panic
/// is a fault of ChronoTV's own. `log` gets its message whole, and Sentry
/// only what [`reported`] lets through.
pub fn report_panics(log: fn(&str)) {
    static ONCE: Once = Once::new();

    ONCE.call_once(|| {
        let previous = panic::take_hook();

        panic::set_hook(Box::new(move |info| {
            previous(info);
            log(&format!("panicked: {}", placed(payload_text(info.payload()), info.location())));
            capture_panic(&placed(reported(info.payload()), info.location()));
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_point_returns_what_its_body_does() {
        assert_eq!(guard(0, || 7), 7);
    }

    #[test]
    fn a_panic_stops_at_its_entry_point() {
        let kept = String::from("what the body borrowed");

        assert_eq!(guard("the default", || -> &str { panic!("{kept}: a panic, for the test") }), "the default");
        assert_eq!(guard(1, || 2), 2, "the next entry point");
    }

    #[test]
    fn a_panic_says_what_it_was() {
        assert_eq!(payload_text(&"static"), "static");
        assert_eq!(payload_text(&String::from("formatted")), "formatted");
        assert_eq!(payload_text(&7), "a panic without a message");
    }

    #[test]
    fn only_the_codes_own_message_is_reported() {
        assert_eq!(reported(&"static"), "static");
        assert_eq!(reported(&String::from("quoting ntp.example.org")), "a panic, its message kept to the log");
        assert_eq!(reported(&7), "a panic without a message");
    }
}
