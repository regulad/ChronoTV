// SPDX-License-Identifier: AGPL-3.0-or-later

//! The diagnostics, end to end through sentry-native, with a transport that
//! keeps what would be sent instead of sending it (AGENTS.md,
//! "Diagnostics"):
//!
//! - starting and stopping leave the process's unhandled-exception filter,
//!   SIGABRT handler and error mode as they were;
//! - a crash inside an entry point goes on to the handler above it, and the
//!   next start sends it, with the module that crashed;
//! - a panic inside an entry point stops there, and is sent as an error;
//! - a stream's encoder and codec are on its errors, and gone after it;
//! - nothing identifying leaves: neither this computer's name, nor the
//!   user's, nor the SDK's installation ID, nor any module's folder, nor an
//!   organization's time server.
//!
//! It's one test, in a program of its own, since what it changes is the whole
//! process's. With `CHRONOTV_SHOW_DIAGNOSTICS=1` it prints what would have
//! been sent.

// The diagnostics are Windows' alone.
#![cfg(windows)]

use std::ffi::{c_int, c_void};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::{env, fs, ptr};

use chronotv_diagnostics::{self as diagnostics, Options, Status, Transport};
use chronotv_timesync::State;
use windows_sys::Win32::System::Diagnostics::Debug::{
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, GetErrorMode, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX,
    SetErrorMode, SetUnhandledExceptionFilter,
};

/// Never reached: the transport is the test's.
const DSN: &str = "https://00000000000000000000000000000000@o0.ingest.invalid/0";

/// As `lib.rs` has them, from the Windows SDK's `ucrt/signal.h`.
const SIGABRT: c_int = 22;
const SIG_GET: usize = 2;

unsafe extern "C" {
    /// The C runtime's.
    fn signal(signal: c_int, handler: usize) -> usize;

    /// `crash.c`'s: an access violation.
    fn chronotv_diagnostics_test_crash();

    /// `crash.c`'s: whether a crash in `body(context)` got to its handler.
    fn chronotv_diagnostics_test_crashes_above(body: unsafe extern "C" fn(*mut c_void), context: *mut c_void) -> c_int;
}

/// What failed, so that one failure doesn't hide the next.
#[derive(Default)]
struct Checks(Vec<String>);

impl Checks {
    fn check(&mut self, passed: bool, what: &str) {
        if !passed {
            eprintln!("FAIL: {what}");
            self.0.push(what.to_owned());
        }
    }
}

fn sdk_log(text: &str) {
    eprintln!("Sentry's SDK: {text}");
}

fn test_log(text: &str) {
    eprintln!("ChronoTV: {text}");
}

unsafe extern "system" fn test_filter(_exception: *const EXCEPTION_POINTERS) -> i32 {
    EXCEPTION_CONTINUE_SEARCH
}

extern "C" fn test_abort(_signal: c_int) {}

/// `test_abort`, as the C runtime's `signal()` takes and returns a handler.
fn abort_handler_of_the_test() -> usize {
    test_abort as *const () as usize
}

/// An access violation in an entry point, as the plugin's are guarded.
unsafe extern "C" fn guarded_crash(_context: *mut c_void) {
    // SAFETY: it crashes, which is the test.
    diagnostics::guard((), || unsafe { chronotv_diagnostics_test_crash() });
}

/// Whether the crash went on past the entry point's filter, to a handler
/// above it.
fn crash_reaches_the_handler_above() -> bool {
    // SAFETY: crash.c's handler takes the crash, and nothing of Rust's is on
    // the stack it unwinds but what needs no dropping.
    unsafe { chronotv_diagnostics_test_crashes_above(guarded_crash, ptr::null_mut()) != 0 }
}

fn contains_ignoring_case(haystack: &str, needle: &str) -> bool {
    !needle.is_empty() && haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// Whether the line of what was sent that holds `needle`, one item's payload,
/// also holds `other`.
fn on_the_line_of(sent: &str, needle: &str, other: &str) -> bool {
    sent.lines().find(|line| line.contains(needle)).is_some_and(|line| line.contains(other))
}

/// Whether every value of `key` in what was sent is a file's name, without a
/// folder.
fn only_file_names(sent: &str, key: &str) -> bool {
    let key = format!("\"{key}\":\"");

    sent.match_indices(&key).all(|(at, _)| {
        let value = &sent[at + key.len()..];
        let value = &value[..value.find('"').unwrap_or(value.len())];

        !value.contains(['\\', '/'])
    })
}

/// The handlers are as the test set them: the filter, the SIGABRT handler
/// and the error mode.
fn check_handlers(checks: &mut Checks, when: &str, mode: u32) {
    // SAFETY: Windows' and the C runtime's, with a filter of the test's own.
    let (filter, abort_handler, now) =
        unsafe { (SetUnhandledExceptionFilter(Some(test_filter)), signal(SIGABRT, SIG_GET), GetErrorMode()) };

    checks.check(
        filter.map(|filter| filter as *const ()) == Some(test_filter as *const ()),
        &format!("{when}: the unhandled-exception filter changed"),
    );
    checks.check(abort_handler == abort_handler_of_the_test(), &format!("{when}: the SIGABRT handler changed"));
    checks.check(now == mode, &format!("{when}: the error mode changed to {now:#x}"));
}

#[test]
fn diagnostics_send_what_happened_and_nothing_that_identifies_anyone() {
    let mode = SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX;
    // Cargo's folder for a test's files, with the SDK's database emptied
    // first.
    let database = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sentry");
    let sent = Arc::new(Mutex::new(Vec::new()));
    let mut checks = Checks::default();
    let options = |dsn| Options {
        dsn,
        release: "chronotv@0.0.0+test",
        environment: "development",
        database: &database,
        log: Some(sdk_log),
        transport: Transport::capture({
            let sent = Arc::clone(&sent);
            move |envelope| {
                let mut sent = sent.lock().unwrap_or_else(PoisonError::into_inner);

                sent.extend_from_slice(envelope);
                sent.push(b'\n');
            }
        }),
    };

    let _ = fs::remove_dir_all(&database);

    // Off while DO_NOT_TRACK says so, and with no DSN.
    // SAFETY: this program's only test, so nothing else reads the environment
    // meanwhile.
    unsafe { env::set_var("DO_NOT_TRACK", "1") };
    checks.check(!diagnostics::start(options(DSN)), "started with DO_NOT_TRACK=1");
    // SAFETY: as above.
    unsafe { env::remove_var("DO_NOT_TRACK") };
    checks.check(!diagnostics::start(options("")), "started with no DSN");

    // SAFETY: Windows' and the C runtime's, with handlers of the test's own.
    unsafe {
        SetUnhandledExceptionFilter(Some(test_filter));
        signal(SIGABRT, abort_handler_of_the_test());
        SetErrorMode(mode);
    }

    checks.check(diagnostics::start(options(DSN)), "didn't start");
    check_handlers(&mut checks, "started", mode);
    diagnostics::report_panics(test_log);
    diagnostics::session();
    diagnostics::tag("obs_version", "33.0.0");
    diagnostics::warning("a video packet came without its render time, and isn't stamped");
    diagnostics::clock(
        &State {
            steered: true,
            w32time_running: true,
            w32time_automatic: true,
            poll_s: 900,
            r#type: "NTP".to_owned(),
            ntp_server: "time.windows.com,0x9 ntp.corp.example.org,0x1 192.0.2.7,0x9".to_owned(),
            ntp_sources: Some(2),
            offset_us: Some(1405),
            ..State::default()
        },
        true,
    );
    // As the plugin does for a stream, from its first packet to its end.
    diagnostics::tag("encoder", "jim_nvenc");
    diagnostics::tag("codec", "h264");
    diagnostics::error("writing a video packet's stamp failed");
    let mut stream = diagnostics::begin("stream", "obs.stream");
    stream.set("frames.stamped", 1800u64);
    stream.set("clock.jump_ms", &[1.5, -2.5][..]);
    stream.end(Status::Ok);
    diagnostics::untag("encoder");
    diagnostics::untag("codec");
    diagnostics::error("after the stream");

    checks.check(
        diagnostics::guard("stopped", || -> &str { panic!("a panic, for the test") }) == "stopped",
        "the panic didn't stop at its entry point",
    );
    checks.check(crash_reaches_the_handler_above(), "the crash stopped at the entry point");
    diagnostics::stop();
    check_handlers(&mut checks, "stopped", mode);

    // The next start sends the crash.
    checks.check(diagnostics::start(options(DSN)), "didn't start again");
    check_handlers(&mut checks, "started again", mode);
    diagnostics::stop();

    let sent = String::from_utf8_lossy(&sent.lock().unwrap_or_else(PoisonError::into_inner)).into_owned();
    if env::var_os("CHRONOTV_SHOW_DIAGNOSTICS").is_some() {
        eprintln!("{}", if sent.is_empty() { "(nothing)" } else { &sent });
    }

    let error = "writing a video packet's stamp failed";
    checks.check(sent.contains(r#""id":"anonymous""#), "the fixed user");
    checks.check(sent.contains(r#""did":"anonymous""#), "the session's user");
    checks.check(sent.contains(error), "the error");
    checks.check(
        on_the_line_of(&sent, error, r#""encoder":"jim_nvenc""#) && on_the_line_of(&sent, error, r#""codec":"h264""#),
        "the stream's encoder and codec on its error",
    );
    checks.check(
        sent.contains("after the stream")
            && !on_the_line_of(&sent, "after the stream", "jim_nvenc")
            && !on_the_line_of(&sent, "after the stream", r#""codec""#),
        "an encoder or codec left on an error after the stream",
    );
    checks.check(sent.contains("without its render time"), "the warning before it");
    checks.check(sent.contains(r#""transaction":"stream""#), "the stream's transaction");
    checks.check(sent.contains(r#""clock.jump_ms":[1.5,-2.5]"#), "a list among the transaction's counts");
    checks.check(sent.contains(r#""ntp_server":"time.windows.com,0x9 other other""#), "the redacted servers");
    // Sentry keeps tags on transactions, not contexts. The transaction's name
    // is in its envelope's header too, its counts only in it.
    checks.check(
        [r#""clock.advice":"none""#, r#""clock.ntp_sources":"2""#, r#""clock.offset_ms":"1""#]
            .iter()
            .all(|tag| on_the_line_of(&sent, r#""frames.stamped""#, tag)),
        "Windows Time's counters on the stream's transaction",
    );
    checks.check(sent.contains(r#""windows_build""#), "the system context");
    checks.check(
        on_the_line_of(&sent, "a panic, for the test", r#""type":"panic""#)
            && on_the_line_of(&sent, "a panic, for the test", "end_to_end.rs")
            && on_the_line_of(&sent, "a panic, for the test", r#""handled":true"#),
        "the panic, as an error that was handled, with where it happened",
    );
    checks.check(sent.contains("AccessViolation"), "the crash");
    checks.check(sent.contains(r#""status":"crashed""#), "the crashed session");

    let program = env::current_exe().expect("this program's path");
    let name = program.file_name().and_then(|name| name.to_str()).expect("this program's name");
    let folder = program.parent().and_then(|folder| folder.to_str()).expect("this program's folder");
    checks.check(sent.contains(&format!(r#""code_file":"{name}""#)), "the module that crashed, by its file name");
    checks.check(
        only_file_names(&sent, "code_file")
            && only_file_names(&sent, "debug_file")
            && !contains_ignoring_case(&sent, "system32")
            && !contains_ignoring_case(&sent, &folder.replace('\\', r"\\")),
        "a module's folder leaked",
    );

    // The installation ID the SDK keeps in its database.
    let installation = fs::read_to_string(database.join("installation_id")).unwrap_or_default();
    let installation = installation.trim();
    checks.check(installation.is_empty() || !sent.contains(installation), "the installation ID leaked");
    let computer = env::var("COMPUTERNAME").unwrap_or_default();
    let user = env::var("USERNAME").unwrap_or_default();
    checks.check(computer.len() < 2 || !contains_ignoring_case(&sent, &computer), "the computer's name leaked");
    checks.check(user.len() < 2 || !contains_ignoring_case(&sent, &user), "the user's name leaked");
    checks.check(!contains_ignoring_case(&sent, "corp.example") && !sent.contains("192.0.2.7"), "a time server leaked");

    assert!(checks.0.is_empty(), "{} failed: {:#?}", checks.0.len(), checks.0);
}
