// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the actions say: the lines they write to the install's log
//! (`msiexec /l*v`), and what they send to the diagnostics (AGENTS.md,
//! "Diagnostics"; PRIVACY.md). Sentry groups errors by their text, and
//! transactions by their name and status, so each stays as the C wrote it,
//! and so do the log's lines.
//!
//! Nothing here names anything but Windows Time's own keys, its service and
//! w32tm: what goes to the diagnostics identifies no one.

use std::ffi::OsString;
use std::fmt;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use chronotv_diagnostics::Status;
use chronotv_timesync::{MAX_POLL_S, State, advice, problems, source_names, sources};
use windows_sys::Win32::Foundation::MAX_PATH;
use windows_sys::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_UNKNOWN,
};

use crate::profile::WAIT_MS;
use crate::properties::NO_REFUSAL;

/// The operation of an action's transaction, and of the whole install's.
pub(crate) const CUSTOM_ACTION: &str = "msi.custom_action";
pub(crate) const INSTALL: &str = "msi.install";

/// The most of a line that the install's log gets, in UTF-16 code units: what
/// the C's buffer of 2048 held before its terminator.
pub(crate) const LINE_MAX: usize = 2047;

/// `text` as a line of the install's log: in UTF-16, cut to [`LINE_MAX`] code
/// units, with a terminator. A NUL in it ends it, as it ended the C's string.
pub(crate) fn line(text: &str) -> Vec<u16> {
    text.encode_utf16().take_while(|&unit| unit != 0).take(LINE_MAX).chain([0]).collect()
}

/// The folder that keeps what the diagnostics haven't sent yet, in the
/// temporary folder of the account an action runs as.
const DATABASE: &str = "ChronoTV-installer";

/// The diagnostics' database: [`DATABASE`] right after `temp`, the temporary
/// folder as `GetTempPath2W` gives it, which ends with a backslash. `None`
/// where there's no temporary folder, or the two don't fit the `MAX_PATH`
/// code units that the C's buffer held before its terminator.
pub(crate) fn database(temp: &[u16]) -> Option<PathBuf> {
    if temp.is_empty() || temp.len() + DATABASE.len() > MAX_PATH as usize {
        return None;
    }
    let mut path = OsString::from_wide(temp);

    path.push(DATABASE);
    Some(PathBuf::from(path))
}

/// Whether this is an x86-64 PC, by its own machine, which only
/// `IsWow64Process2` reports: `None` where it wouldn't say. That isn't
/// refused for want of an answer: on an Arm PC, OBS would only decline to load
/// the plugin.
pub(crate) fn is_x86_64(native: Option<IMAGE_FILE_MACHINE>) -> bool {
    native.is_none_or(|native| native == IMAGE_FILE_MACHINE_AMD64)
}

/// What CheckProcessor found, for the log.
pub(crate) fn processor_line(native: Option<IMAGE_FILE_MACHINE>, avx2: bool) -> String {
    format!(
        "CheckProcessor: native machine 0x{:04x}, x86-64 {}, AVX2 {}",
        native.unwrap_or(IMAGE_FILE_MACHINE_UNKNOWN),
        u8::from(is_x86_64(native)),
        u8::from(avx2)
    )
}

/// The clock's state, as the plugin logs it, for the log: `action` says whose
/// reading it is, and `complete` whether every setting could be read.
pub(crate) fn state_line(action: &str, state: &State, complete: bool) -> String {
    format!(
        "{action}: problems 0x{:x} (steered {}, Windows Time running {}, automatic {}, triggered {}, polls every {} s, \
         at most {MAX_POLL_S} allowed), set by Group Policy {}, sources {}, Type \"{}\", NtpServer \"{}\"; Windows \
         Time's NTP sources {}, offset {} us (-1 unknown); advice {}{}",
        problems(state).bits(),
        u8::from(state.steered),
        u8::from(state.w32time_running),
        u8::from(state.w32time_automatic),
        u8::from(state.w32time_triggered),
        state.poll_s,
        u8::from(state.policy_managed),
        source_names(sources(state)),
        state.r#type,
        state.ntp_server,
        state.ntp_sources.map_or(-1, i64::from),
        state.offset_us.unwrap_or(-1),
        advice(state).name(),
        if complete { "" } else { "; some settings couldn't be read" }
    )
}

/// What w32tm printed and how it exited, for the log. Only how it exited goes
/// to the diagnostics ([`Failure::W32tmExit`]).
pub(crate) fn w32tm_line(arguments: &str, code: u32, output: &str) -> String {
    format!("w32tm {arguments}: exit {code}: {output}")
}

/// Why w32tm wasn't run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotRun {
    /// Windows wouldn't say where its system folder is, or it's too long a
    /// path to hold w32tm's.
    NoSystemFolder,
    /// There was no pipe for what it prints.
    NoPipe,
    /// Windows wouldn't start it.
    NotStarted,
}

/// What an action couldn't do: a line in the install's log, and an error in
/// the diagnostics, by its `Display`. None fails the install. Each `u32` is
/// the error Windows gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure<'a> {
    /// `IsWow64Process2` wouldn't say what the PC's own processor is.
    NativeMachine(u32),
    /// A number of Windows Time's settings couldn't be written.
    SetNumber { key: &'a str, name: &'a str, value: u32, error: u32 },
    /// A string of Windows Time's settings couldn't be written.
    SetText { key: &'a str, name: &'a str, value: &'a str, error: u32 },
    /// w32tm wasn't run.
    W32tmNotRun { arguments: &'a str, why: NotRun, error: u32 },
    /// w32tm was still running after [`WAIT_MS`], and was stopped.
    W32tmStopped { arguments: &'a str },
    /// w32tm exited with a code other than 0.
    W32tmExit { arguments: &'a str, code: u32 },
    /// Windows Time's service couldn't be opened.
    Opening(u32),
    /// Nor opened again, once w32tm had registered it anew.
    OpeningAgain(u32),
    /// It couldn't be made to start with Windows.
    StartingWithWindows(u32),
    /// Its start triggers couldn't be removed.
    RemovingTriggers(u32),
    /// It couldn't be set to restart when it fails.
    RestartingWhenItFails(u32),
    /// It couldn't be asked to stop.
    Stopping(u32),
    /// It hadn't stopped after [`WAIT_MS`].
    NotStopped,
    /// It couldn't be asked to start.
    Starting(u32),
    /// It wasn't running after [`WAIT_MS`].
    NotRunning,
}

impl fmt::Display for Failure<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let wait_s = WAIT_MS / 1000;

        match *self {
            Self::NativeMachine(error) => write!(f, "CheckProcessor: IsWow64Process2 failed ({error})"),
            // The registry's errors are signed, as its functions return them.
            Self::SetNumber { key, name, value, error } => {
                write!(f, "setting {key}\\{name} to {value}: error {}", error.cast_signed())
            }
            Self::SetText { key, name, value, error } => {
                write!(f, "setting {key}\\{name} to \"{value}\": error {}", error.cast_signed())
            }
            Self::W32tmNotRun { arguments, why, error } => {
                let why = match why {
                    NotRun::NoSystemFolder => "no system folder",
                    NotRun::NoPipe => "no pipe",
                    NotRun::NotStarted => "didn't start",
                };
                write!(f, "w32tm {arguments}: {why} (error {error})")
            }
            Self::W32tmStopped { arguments } => {
                write!(f, "w32tm {arguments}: still running after {wait_s} s, stopped")
            }
            Self::W32tmExit { arguments, code } => write!(f, "w32tm {arguments}: exit {code}"),
            Self::Opening(error) => write!(f, "opening Windows Time's service: error {error}"),
            Self::OpeningAgain(error) => write!(f, "opening Windows Time's service again: error {error}"),
            Self::StartingWithWindows(error) => write!(f, "making Windows Time start with Windows: error {error}"),
            Self::RemovingTriggers(error) => write!(f, "removing Windows Time's start triggers: error {error}"),
            Self::RestartingWhenItFails(error) => write!(f, "restarting Windows Time when it fails: error {error}"),
            Self::Stopping(error) => write!(f, "stopping Windows Time: error {error}"),
            Self::NotStopped => write!(f, "Windows Time didn't stop in {wait_s} s"),
            Self::Starting(error) => write!(f, "starting Windows Time: error {error}"),
            Self::NotRunning => write!(f, "Windows Time didn't reach running in {wait_s} s"),
        }
    }
}

/// The status of an action's transaction as it ends: an internal error if the
/// action failed at something, though it went on, and `status` otherwise.
pub(crate) fn action_status(status: Status, failures: u32) -> Status {
    if status == Status::Ok && failures > 0 { Status::InternalError } else { status }
}

/// How the install ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Finished,
    Failed,
    Cancelled,
}

impl Outcome {
    /// What the log and the install's transaction call it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// The status of the install's transaction, by why the launch conditions
    /// refused to go on (`properties::refusals`). A refusal isn't an error:
    /// the launch conditions said what's missing, as they should, so it ends
    /// as a failed precondition, as Parker decided (2026-12-06).
    pub(crate) fn status(self, refused: &str) -> Status {
        match self {
            Self::Finished => Status::Ok,
            Self::Cancelled => Status::Cancelled,
            Self::Failed if refused != NO_REFUSAL => Status::FailedPrecondition,
            Self::Failed => Status::InternalError,
        }
    }
}

/// How the install of this `kind` ended, for the log.
pub(crate) fn ended_line(kind: &str, outcome: Outcome, refused: &str) -> String {
    format!("the {kind} {}; refused for: {refused}", outcome.name())
}

/// An install of this `kind` that failed without a refusal, as the error the
/// diagnostics get.
pub(crate) fn failed_text(kind: &str, refused: &str) -> String {
    format!("the {kind} failed; refused for: {refused}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn a_line_is_cut_to_what_the_c_s_buffer_held() {
        assert_eq!(line("CheckClock"), utf16("CheckClock\0"));
        assert_eq!(line(""), [0]);

        let long = "a".repeat(LINE_MAX + 1);
        let cut = line(&long);
        assert_eq!(cut.len(), LINE_MAX + 1, "with its terminator");
        assert_eq!(cut[LINE_MAX - 1], u16::from(b'a'));
        assert_eq!(cut[LINE_MAX], 0);
        assert_eq!(line(&long[1..]).len(), LINE_MAX + 1, "exactly as long as fits");

        // Counted in UTF-16 code units, as the C counted them: U+1F552 is
        // two.
        assert_eq!(line(&"\u{1f552}".repeat(LINE_MAX)).len(), LINE_MAX + 1);

        // What w32tm printed can hold anything.
        assert_eq!(line("exit 0: done\0more"), utf16("exit 0: done\0"));
    }

    #[test]
    fn the_database_is_in_the_temporary_folder() {
        // SYSTEM's, where the deferred actions run (Windows 11).
        assert_eq!(
            database(&utf16("C:\\WINDOWS\\SystemTemp\\")),
            Some(PathBuf::from(r"C:\WINDOWS\SystemTemp\ChronoTV-installer"))
        );
        assert_eq!(
            database(&utf16("C:\\Users\\operator\\AppData\\Local\\Temp\\")),
            Some(PathBuf::from(r"C:\Users\operator\AppData\Local\Temp\ChronoTV-installer"))
        );
        // Right after it, as the C's wcscat_s put it.
        assert_eq!(database(&utf16("T:")), Some(PathBuf::from("T:ChronoTV-installer")));

        // The C's buffer held MAX_PATH code units and a terminator.
        let longest = MAX_PATH as usize - DATABASE.len();
        assert_eq!(longest, 242);
        assert!(database(&utf16(&"t".repeat(longest))).is_some());
        assert_eq!(database(&utf16(&"t".repeat(longest + 1))), None);
        assert_eq!(database(&[]), None);
    }

    #[test]
    fn only_an_x86_64_pc_is_one() {
        // IMAGE_FILE_MACHINE_AMD64, _ARM64 and _I386 (Windows SDK's
        // `winnt.h`).
        assert!(is_x86_64(Some(0x8664)));
        assert!(!is_x86_64(Some(0xaa64)));
        assert!(!is_x86_64(Some(0x014c)));
        // Not refused for want of an answer.
        assert!(is_x86_64(None));

        assert_eq!(processor_line(Some(0x8664), true), "CheckProcessor: native machine 0x8664, x86-64 1, AVX2 1");
        assert_eq!(processor_line(Some(0x8664), false), "CheckProcessor: native machine 0x8664, x86-64 1, AVX2 0");
        // An Arm PC, whose x64 emulation has AVX2 from Windows 11 24H2 on.
        assert_eq!(processor_line(Some(0xaa64), true), "CheckProcessor: native machine 0xaa64, x86-64 0, AVX2 1");
        assert_eq!(processor_line(Some(0x014c), false), "CheckProcessor: native machine 0x014c, x86-64 0, AVX2 0");
        assert_eq!(processor_line(None, true), "CheckProcessor: native machine 0x0000, x86-64 1, AVX2 1");
    }

    #[test]
    fn the_state_is_logged_as_the_c_logged_it() {
        // A fresh Windows Sandbox (AGENTS.md, "Keeping the clock accurate",
        // 2026-12-04): nothing steers, and Windows Time is stopped, starts on
        // demand, has start triggers, and polls every 16384 s.
        let sandbox = State {
            w32time_triggered: true,
            poll_s: 16384,
            r#type: "NTP".to_owned(),
            ntp_server: "time.windows.com,0x9".to_owned(),
            ..State::default()
        };
        assert_eq!(
            state_line("CheckClock", &sandbox, true),
            "CheckClock: problems 0xf (steered 0, Windows Time running 0, automatic 0, triggered 1, polls every \
             16384 s, at most 1024 allowed), set by Group Policy 0, sources microsoft, Type \"NTP\", NtpServer \
             \"time.windows.com,0x9\"; Windows Time's NTP sources -1, offset -1 us (-1 unknown); advice repair"
        );

        // As ApplyClock leaves it, once Windows Time has synced.
        let applied = State {
            steered: true,
            w32time_running: true,
            w32time_automatic: true,
            poll_s: 64,
            r#type: "NTP".to_owned(),
            ntp_server: "time.cloudflare.com,0x9".to_owned(),
            ntp_sources: Some(1),
            offset_us: Some(2458),
            ..State::default()
        };
        assert_eq!(
            state_line("ApplyClock, after", &applied, true),
            "ApplyClock, after: problems 0x0 (steered 1, Windows Time running 1, automatic 1, triggered 0, polls \
             every 64 s, at most 1024 allowed), set by Group Policy 0, sources cloudflare, Type \"NTP\", NtpServer \
             \"time.cloudflare.com,0x9\"; Windows Time's NTP sources 1, offset 2458 us (-1 unknown); advice none"
        );

        // A domain member whose policy polls too rarely.
        let managed = State {
            steered: true,
            w32time_running: true,
            w32time_automatic: true,
            poll_s: 32768,
            policy_managed: true,
            r#type: "NT5DS".to_owned(),
            ntp_sources: Some(1),
            offset_us: Some(0),
            ..State::default()
        };
        assert_eq!(
            state_line("ApplyClock, before", &managed, true),
            "ApplyClock, before: problems 0x8 (steered 1, Windows Time running 1, automatic 1, triggered 0, polls \
             every 32768 s, at most 1024 allowed), set by Group Policy 1, sources domain, Type \"NT5DS\", NtpServer \
             \"\"; Windows Time's NTP sources 1, offset 0 us (-1 unknown); advice managed"
        );

        // Nothing could be read: each at its worst, as the check leaves it.
        let unread = State { w32time_triggered: true, poll_s: u32::MAX, ..State::default() };
        assert_eq!(
            state_line("ResetClock, after", &unread, false),
            "ResetClock, after: problems 0xf (steered 0, Windows Time running 0, automatic 0, triggered 1, polls \
             every 4294967295 s, at most 1024 allowed), set by Group Policy 0, sources none, Type \"\", NtpServer \
             \"\"; Windows Time's NTP sources -1, offset -1 us (-1 unknown); advice repair; some settings couldn't \
             be read"
        );
    }

    #[test]
    fn each_failure_says_what_the_c_said() {
        const CONFIG: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\Config";
        const PARAMETERS: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters";
        // ERROR_ACCESS_DENIED.
        const DENIED: u32 = 5;

        for (failure, want) in [
            (Failure::NativeMachine(DENIED), "CheckProcessor: IsWow64Process2 failed (5)"),
            (
                Failure::SetNumber { key: CONFIG, name: "MaxPollInterval", value: 6, error: DENIED },
                r"setting SYSTEM\CurrentControlSet\Services\W32Time\Config\MaxPollInterval to 6: error 5",
            ),
            (
                Failure::SetText {
                    key: PARAMETERS,
                    name: "NtpServer",
                    value: "time.cloudflare.com,0x9",
                    error: DENIED,
                },
                "setting SYSTEM\\CurrentControlSet\\Services\\W32Time\\Parameters\\NtpServer to \
                 \"time.cloudflare.com,0x9\": error 5",
            ),
            (
                Failure::W32tmNotRun { arguments: "/unregister", why: NotRun::NoSystemFolder, error: 0 },
                "w32tm /unregister: no system folder (error 0)",
            ),
            (
                Failure::W32tmNotRun { arguments: "/unregister", why: NotRun::NoPipe, error: 8 },
                "w32tm /unregister: no pipe (error 8)",
            ),
            (
                Failure::W32tmNotRun { arguments: "/register", why: NotRun::NotStarted, error: 2 },
                "w32tm /register: didn't start (error 2)",
            ),
            (Failure::W32tmStopped { arguments: "/register" }, "w32tm /register: still running after 30 s, stopped"),
            // An exit code was printed unsigned: this one is 0x80070005.
            (Failure::W32tmExit { arguments: "/register", code: 0x8007_0005 }, "w32tm /register: exit 2147942405"),
            (Failure::Opening(DENIED), "opening Windows Time's service: error 5"),
            // ERROR_SERVICE_DOES_NOT_EXIST, where registering it failed.
            (Failure::OpeningAgain(1060), "opening Windows Time's service again: error 1060"),
            (Failure::StartingWithWindows(DENIED), "making Windows Time start with Windows: error 5"),
            // ERROR_INVALID_PARAMETER, as deleting triggers fails when there
            // are none.
            (Failure::RemovingTriggers(87), "removing Windows Time's start triggers: error 87"),
            (Failure::RestartingWhenItFails(DENIED), "restarting Windows Time when it fails: error 5"),
            // ERROR_SERVICE_CANNOT_ACCEPT_CTRL.
            (Failure::Stopping(1061), "stopping Windows Time: error 1061"),
            (Failure::NotStopped, "Windows Time didn't stop in 30 s"),
            // ERROR_SERVICE_DISABLED.
            (Failure::Starting(1058), "starting Windows Time: error 1058"),
            (Failure::NotRunning, "Windows Time didn't reach running in 30 s"),
        ] {
            assert_eq!(failure.to_string(), want);
        }

        // The registry's errors were printed signed.
        assert_eq!(
            Failure::SetNumber { key: "K", name: "N", value: u32::MAX, error: u32::MAX }.to_string(),
            r"setting K\N to 4294967295: error -1"
        );

        assert_eq!(
            w32tm_line("/register", 0, "W32Time successfully registered.\r\n"),
            "w32tm /register: exit 0: W32Time successfully registered.\r\n"
        );
        assert_eq!(w32tm_line("/register", u32::MAX, ""), "w32tm /register: exit 4294967295: ");
    }

    #[test]
    fn an_action_that_failed_at_something_ends_as_an_internal_error() {
        assert_eq!(action_status(Status::Ok, 0), Status::Ok);
        assert_eq!(action_status(Status::Ok, 1), Status::InternalError);
        assert_eq!(action_status(Status::Ok, 3), Status::InternalError);
        // What it ended as otherwise stays.
        assert_eq!(action_status(Status::Cancelled, 1), Status::Cancelled);
        assert_eq!(action_status(Status::FailedPrecondition, 1), Status::FailedPrecondition);
        assert_eq!(action_status(Status::InternalError, 0), Status::InternalError);
    }

    #[test]
    fn a_refusal_is_a_failed_precondition_and_not_an_error() {
        assert_eq!(Outcome::Finished.status("none"), Status::Ok);
        assert_eq!(Outcome::Cancelled.status("none"), Status::Cancelled);
        assert_eq!(Outcome::Failed.status("none"), Status::InternalError);
        assert_eq!(Outcome::Failed.status("no-obs"), Status::FailedPrecondition);
        assert_eq!(Outcome::Failed.status("no-runtime+no-obs"), Status::FailedPrecondition);
        // Only a failure is one: cancelled at the refusal's message, or
        // finished, it stays what it was.
        assert_eq!(Outcome::Cancelled.status("no-obs"), Status::Cancelled);
        assert_eq!(Outcome::Finished.status("no-obs"), Status::Ok);

        assert_eq!(ended_line("install", Outcome::Finished, "none"), "the install finished; refused for: none");
        assert_eq!(ended_line("upgrade", Outcome::Failed, "no-avx2"), "the upgrade failed; refused for: no-avx2");
        assert_eq!(ended_line("uninstall", Outcome::Cancelled, "none"), "the uninstall cancelled; refused for: none");
        assert_eq!(failed_text("repair", "none"), "the repair failed; refused for: none");
    }
}
