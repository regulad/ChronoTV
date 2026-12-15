// SPDX-License-Identifier: AGPL-3.0-or-later

//! The actions themselves: what each finds, changes and reports (AGENTS.md,
//! "Keeping the clock accurate" and "Diagnostics"). `lib.rs` says when
//! Windows Installer runs each, and has their entry points.
//!
//! None fails the install: what one can't do it says in the install's log
//! (`msiexec /l*v`) and to the diagnostics, and goes on.
//!
//! [`apply_clock`], [`apply_server`] and [`reset_clock`] change the computer
//! they run on: Windows Time's settings, its service and its triggers. None of
//! them is ever to run in a test.

use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use chronotv_diagnostics::{self as diagnostics, Data, Options, Status, Transaction};
use chronotv_timesync::{SERVER, State, problems, read, server_offered, server_replaceable};
use windows_sys::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, WIN32_ERROR};
use windows_sys::Win32::System::Services::{
    SERVICE_CHANGE_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_STATUS_CURRENT_STATE,
    SERVICE_STOP, SERVICE_STOPPED,
};

use crate::install::Install;
use crate::profile::{FAILURE_RESET_S, NTP_SERVER, PARAMETERS_KEY, POLL_MS, PROFILE, RESTART_DELAYS_MS, WAIT_MS};
use crate::properties::{
    AVX2_FOUND, CLOCK_OK, CLOCK_POLICY, CLOUDFLARE_OFFER, Conditions, FACTS, FIX_CLOCK, INSTALLED, NEWER_FOUND,
    OBS_FOUND, OLDER_FOUND, REMOVE, RUNTIME_FOUND, UI_LEVEL, VERSION_NT64, X64_FOUND, refusals,
};
use crate::report::{
    CUSTOM_ACTION, Failure, INSTALL, Outcome, action_status, ended_line, failed_text, is_x86_64, processor_line,
    state_line, w32tm_line,
};
use crate::windows::{Manager, Service};
use crate::{DSN, ENVIRONMENT, RELEASE, properties, report, windows};

/// The install in whose log a panic is said: the handle of the one whose
/// action is under way, and 0 between actions.
static PANICS_IN: AtomicU32 = AtomicU32::new(0);

/// Says a panic in the log of the install whose action it happened in.
fn say_panic(text: &str) {
    let handle = PANICS_IN.load(Ordering::SeqCst);

    if handle != 0 {
        Install::new(handle).say(text);
    }
}

/// An action under way: the install it runs in, its transaction, and how
/// many things it has failed at, which make its transaction's status an
/// internal error.
///
/// Dropped, it finishes the transaction and stops the diagnostics, however
/// the action ended: Windows Installer may unload this DLL between actions,
/// so each starts and stops the diagnostics itself.
struct Action<'a> {
    install: &'a Install,
    transaction: Option<Transaction>,
    failures: u32,
}

impl<'a> Action<'a> {
    /// Starts the diagnostics for an action, keeping what isn't sent yet in
    /// the temporary folder of the account it runs as, and its transaction.
    /// Deferred actions read no properties, so theirs has no install context.
    fn begin(install: &'a Install, name: &str, operation: &str, deferred: bool) -> Self {
        // From here on, dropping it stops the diagnostics.
        let mut action = Self { install, transaction: None, failures: 0 };

        PANICS_IN.store(install.handle(), Ordering::SeqCst);
        diagnostics::report_panics(say_panic);
        if let Some(database) = windows::temp_folder().and_then(|temp| report::database(&temp)) {
            diagnostics::start(Options {
                dsn: DSN,
                release: RELEASE,
                environment: ENVIRONMENT,
                database: &database,
                log: None,
                transport: None,
            });
        }
        action.say(&format!("{name}: {}", diagnostics::state(DSN)));
        if !deferred {
            set_install_context(install);
        }
        action.transaction = Some(diagnostics::begin(name, operation));
        action
    }

    /// A line in the install's log.
    fn say(&self, text: &str) {
        self.install.say(text);
    }

    /// A failure: a line in the install's log, and an error in the
    /// diagnostics.
    fn fail(&mut self, failure: Failure<'_>) {
        let text = failure.to_string();

        self.failures += 1;
        self.say(&text);
        diagnostics::error(&text);
    }

    /// Sets `key` of the action's transaction to `value`.
    fn set<'d>(&mut self, key: &str, value: impl Into<Data<'d>>) {
        if let Some(transaction) = &mut self.transaction {
            transaction.set(key, value);
        }
    }

    /// Finishes the action's transaction, an internal error if it failed at
    /// something, and stops the diagnostics.
    fn end(mut self, status: Status) {
        if let Some(transaction) = self.transaction.take() {
            transaction.end(action_status(status, self.failures));
        }
        // Dropped here, which stops the diagnostics.
    }

    /// Reads the clock, and says its state in the log, as the plugin logs
    /// it: `whose` says which reading it is. Comes with whether every setting
    /// could be read.
    fn read_clock(&self, whose: &str) -> (State, bool) {
        let (state, complete) = read();

        self.say(&state_line(whose, &state, complete));
        (state, complete)
    }

    fn set_number(&mut self, key: &str, name: &str, value: u32) {
        if let Err(error) = windows::set_number(key, name, value) {
            self.fail(Failure::SetNumber { key, name, value, error });
        }
    }

    /// Whether it was set.
    fn set_text(&mut self, key: &str, name: &str, value: &str) -> bool {
        match windows::set_text(key, name, value) {
            Ok(()) => true,
            Err(error) => {
                self.fail(Failure::SetText { key, name, value, error });
                false
            }
        }
    }

    /// Stops the service, if it's running, and waits for it to stop.
    fn stop(&mut self, service: &Service) {
        match service.stop() {
            Err(error) => self.fail(Failure::Stopping(error)),
            Ok(()) if !reaches(service, SERVICE_STOPPED) => self.fail(Failure::NotStopped),
            Ok(()) => {}
        }
    }

    /// Starts the service and waits for it to run.
    fn start(&mut self, service: &Service) {
        match service.start() {
            Err(error) => self.fail(Failure::Starting(error)),
            Ok(()) if !reaches(service, SERVICE_RUNNING) => self.fail(Failure::NotRunning),
            Ok(()) => {}
        }
    }

    /// Windows Time as a service: Automatic, without its start triggers,
    /// restarted when it fails (as regulad/dotfiles sets it), and started
    /// again.
    ///
    /// It's stopped first if it's running: Windows Time schedules its next
    /// sync by the settings it had, and syncs as it starts. On a Windows
    /// Sandbox after Windows' reset, a running Windows Time sent
    /// `w32tm /config /update` instead kept the sync it had scheduled 16384 s
    /// ahead, and the clock still failed the check 270 s later. Restarted, it
    /// passed within 90 s, as it does when it starts from stopped
    /// (2026-12-04). `w32tm /resync` isn't run: from Windows Installer's
    /// custom-action server it's refused, "Access is denied" (0x80070005).
    fn keep_running(&mut self, triggered: bool) {
        let manager = Manager::connect();
        let access = SERVICE_CHANGE_CONFIG | SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS;
        let service = match windows_time(&manager, access) {
            Ok(service) => service,
            Err(error) => return self.fail(Failure::Opening(error)),
        };

        if let Err(error) = service.start_with_windows() {
            self.fail(Failure::StartingWithWindows(error));
        }
        // Deleting triggers fails (87) when there are none.
        if triggered && let Err(error) = service.remove_triggers() {
            self.fail(Failure::RemovingTriggers(error));
        }
        if let Err(error) = service.restart_when_it_fails(FAILURE_RESET_S, &RESTART_DELAYS_MS) {
            self.fail(Failure::RestartingWhenItFails(error));
        }
        self.stop(&service);
        self.start(&service);
    }

    /// Restarts Windows Time, for it to take a new server: running, it keeps
    /// the sync it scheduled ([`Action::keep_running`]).
    fn restart(&mut self) {
        let manager = Manager::connect();

        match windows_time(&manager, SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS) {
            Ok(service) => {
                self.stop(&service);
                self.start(&service);
            }
            Err(error) => self.fail(Failure::Opening(error)),
        }
    }

    /// Runs `%SystemRoot%\System32\w32tm.exe` with `arguments`, logging what
    /// it printed and how it exited. Only how it exited goes to the
    /// diagnostics.
    fn w32tm(&mut self, arguments: &str) {
        match windows::w32tm(arguments, WAIT_MS) {
            Err((why, error)) => self.fail(Failure::W32tmNotRun { arguments, why, error }),
            Ok(ran) => {
                if ran.stopped {
                    self.fail(Failure::W32tmStopped { arguments });
                }
                self.say(&w32tm_line(arguments, ran.code, &ran.output));
                if ran.code != 0 {
                    self.fail(Failure::W32tmExit { arguments, code: ran.code });
                }
            }
        }
    }
}

impl Drop for Action<'_> {
    fn drop(&mut self) {
        // Left only where the action panicked, which is a fault of its own.
        if let Some(transaction) = self.transaction.take() {
            transaction.end(Status::InternalError);
        }
        diagnostics::stop();
        PANICS_IN.store(0, Ordering::SeqCst);
    }
}

/// Windows Time's service, opened with the rights `access` through `manager`,
/// or why whichever of the two couldn't be opened.
fn windows_time(manager: &Result<Manager, WIN32_ERROR>, access: u32) -> Result<Service, WIN32_ERROR> {
    match manager {
        Ok(manager) => manager.windows_time(access),
        Err(error) => Err(*error),
    }
}

/// Whether Windows Time's service is missing, as `w32tm /unregister` leaves
/// it: that "unregisters W32Time and removes all its configuration
/// information from the registry," and `w32tm /register` "registers W32Time to
/// run as a service and adds its default configuration information to the
/// registry" (Microsoft Learn, "Windows Time service tools and settings").
fn unregistered() -> bool {
    matches!(windows_time(&Manager::connect(), SERVICE_QUERY_STATUS), Err(ERROR_SERVICE_DOES_NOT_EXIST))
}

/// Waits for the service to reach `state`, or for [`WAIT_MS`].
fn reaches(service: &Service, state: SERVICE_STATUS_CURRENT_STATE) -> bool {
    for _ in (0..=WAIT_MS).step_by(POLL_MS as usize) {
        match service.state() {
            None => return false,
            Some(now) if now == state => return true,
            Some(_) => thread::sleep(Duration::from_millis(u64::from(POLL_MS))),
        }
    }
    false
}

/// What kind of install this is.
fn kind(install: &Install) -> &'static str {
    properties::kind(install.short(REMOVE).as_deref(), install.has(INSTALLED), install.has(OLDER_FOUND))
}

/// How much of its UI it shows.
fn ui(install: &Install) -> &'static str {
    properties::ui(install.short(UI_LEVEL).as_deref())
}

/// The install's kind, its UI, the options chosen and what the searches
/// found, as the `install` context, and the first two as tags: none of it
/// identifying.
fn set_install_context(install: &Install) {
    if !diagnostics::on() {
        return;
    }
    let (kind, ui) = (kind(install), ui(install));
    let mut fields = vec![("kind", Data::Text(kind)), ("ui", Data::Text(ui))];

    fields.extend(FACTS.map(|(field, property)| (field, Data::Flag(install.has(property)))));
    diagnostics::context("install", &fields);
    diagnostics::tag("install.kind", kind);
    diagnostics::tag("install.ui", ui);
}

/// Finds whether this is an x86-64 PC, and whether its processor has AVX2,
/// for the launch conditions.
pub(crate) fn check_processor(install: &Install) {
    let mut action = Action::begin(install, "CheckProcessor", CUSTOM_ACTION, false);
    let avx2 = windows::has_avx2();
    let native = match windows::native_machine() {
        Ok(native) => Some(native),
        Err(error) => {
            action.fail(Failure::NativeMachine(error));
            None
        }
    };
    let x64 = is_x86_64(native);

    action.say(&processor_line(native, avx2));
    install.set(X64_FOUND, x64);
    install.set(AVX2_FOUND, avx2);
    action.set("x64", x64);
    action.set("avx2", avx2);
    action.end(Status::Ok);
}

/// Checks the clock, for the pages.
pub(crate) fn check_clock(install: &Install) {
    let mut action = Action::begin(install, "CheckClock", CUSTOM_ACTION, false);
    let (state, complete) = action.read_clock("CheckClock");
    let found = problems(&state);

    install.set(CLOCK_OK, found.is_empty());
    install.set(CLOCK_POLICY, state.policy_managed);
    // The pages gray the checkbox out where the clock passes already or
    // Group Policy manages it, and there it shows whether the clock is kept
    // accurate: ticked where it passes, unticked where Group Policy keeps it
    // from passing. ApplyClock changes nothing in either.
    if state.policy_managed && !found.is_empty() {
        install.set(FIX_CLOCK, false);
    }
    // What ApplyClock would give a clock that fails, offered where it passes
    // already, as after an upgrade from a version that left Windows' own
    // server (Parker, 2026-12-08).
    install.set(CLOUDFLARE_OFFER, server_offered(&state));
    diagnostics::clock(&state, complete);
    action.set("clock.problems", i64::from(found.bits()));
    action.end(Status::Ok);
}

/// Microsoft's high-accuracy profile for Windows Time, and Cloudflare's time
/// server, unless the clock passes the check already, or Group Policy manages
/// it.
pub(crate) fn apply_clock(install: &Install) {
    let mut action = Action::begin(install, "ApplyClock", CUSTOM_ACTION, true);
    let (state, complete) = action.read_clock("ApplyClock, before");
    let before = problems(&state);

    diagnostics::clock(&state, complete);
    action.set("clock.problems_before", i64::from(before.bits()));
    if before.is_empty() {
        action.say("ApplyClock: the clock passes the check already, so nothing is changed");
        action.set("changed", "nothing: the clock passes");
        return action.end(Status::Ok);
    }
    if state.policy_managed {
        action.say("ApplyClock: Group Policy manages Windows Time, so nothing is changed");
        action.set("changed", "nothing: Group Policy manages it");
        return action.end(Status::Ok);
    }

    // Windows Time that w32tm unregistered has neither a service nor settings
    // to change, so it's registered first, with Windows' defaults, which the
    // rest then changes, as Parker asked. ChronoTV 33.2026.12.13_1's
    // ApplyClock couldn't open the service on a computer whose Windows Time
    // was unregistered (error 1060), so it never ran.
    let registered = unregistered();
    let state = if registered {
        action.say("ApplyClock: Windows Time isn't registered, so w32tm registers it");
        action.w32tm("/register");
        action.read_clock("ApplyClock, registered").0
    } else {
        state
    };

    // Cloudflare's server in place of Windows' own, or of another public
    // service, as Parker decided (2026-12-08): nearer, so its round trip, by
    // half of which an offset can be off, is shorter. An organization's
    // server stays, and so does Type.
    if server_replaceable(&state) {
        action.set_text(PARAMETERS_KEY, NTP_SERVER, SERVER);
    } else {
        action.say("ApplyClock: NtpServer names an organization's server, or isn't used, so it stays");
    }
    for (key, name, value) in PROFILE {
        action.set_number(key, name, value);
    }
    action.keep_running(state.w32time_triggered);

    let (state, complete) = action.read_clock("ApplyClock, after");
    diagnostics::clock(&state, complete);
    action.set("changed", if registered { "registered and applied" } else { "applied" });
    // Windows Time may not have synced yet: not a failure.
    action.set("clock.problems_after", i64::from(problems(&state).bits()));
    action.end(Status::Ok);
}

/// Cloudflare's time server where the clock passes the check already, but
/// Windows Time doesn't use it, and could (`chronotv_timesync::server_offered`):
/// what ApplyClock gives a clock that fails, for an upgrade from a version
/// that left Windows' own server, as Parker asked (2026-12-08). It checks the
/// offer again, since a silent install never ran CheckClock.
pub(crate) fn apply_server(install: &Install) {
    let mut action = Action::begin(install, "ApplyServer", CUSTOM_ACTION, true);
    let (state, _) = action.read_clock("ApplyServer, before");

    if !server_offered(&state) {
        action.say("ApplyServer: Cloudflare's server isn't offered here, so nothing is changed");
        action.set("changed", "nothing: not offered");
        return action.end(Status::Ok);
    }
    if action.set_text(PARAMETERS_KEY, NTP_SERVER, SERVER) {
        action.restart();
    }

    let (state, complete) = action.read_clock("ApplyServer, after");
    diagnostics::clock(&state, complete);
    action.set("changed", "applied");
    // Windows Time may not have synced from it yet: not a failure.
    action.set("clock.problems_after", i64::from(problems(&state).bits()));
    action.end(Status::Ok);
}

/// Windows' own reset of Windows Time.
pub(crate) fn reset_clock(install: &Install) {
    let mut action = Action::begin(install, "ResetClock", CUSTOM_ACTION, true);
    let (state, _) = action.read_clock("ResetClock, before");

    action.set("clock.problems_before", i64::from(problems(&state).bits()));

    // Microsoft's reset: stop it, unregister and register it, start it. One
    // that w32tm unregistered already is only registered.
    let manager = Manager::connect();
    match windows_time(&manager, SERVICE_STOP | SERVICE_QUERY_STATUS) {
        Ok(service) => {
            action.stop(&service);
            action.w32tm("/unregister");
        }
        Err(ERROR_SERVICE_DOES_NOT_EXIST) => {
            action.say("ResetClock: Windows Time isn't registered, so w32tm registers it")
        }
        Err(error) => {
            action.fail(Failure::Opening(error));
            action.w32tm("/unregister");
        }
    }
    action.w32tm("/register");
    // Registering makes a new service, so it's opened again.
    match windows_time(&manager, SERVICE_START | SERVICE_QUERY_STATUS) {
        Ok(service) => action.start(&service),
        Err(error) => action.fail(Failure::OpeningAgain(error)),
    }
    drop(manager);

    let (state, complete) = action.read_clock("ResetClock, after");
    diagnostics::clock(&state, complete);
    action.set("clock.problems_after", i64::from(problems(&state).bits()));
    action.end(Status::Ok);
}

/// How the install ended, as a transaction named by its kind, with why it
/// refused to go on, if it did, and the clock as it was left; a failure as an
/// error too, unless it was a refusal (`Outcome::status`).
pub(crate) fn ended(install: &Install, outcome: Outcome) {
    let kind = kind(install);
    let mut action = Action::begin(install, kind, INSTALL, false);
    let (state, complete) = read();

    diagnostics::clock(&state, complete);
    let refused = refusals(Conditions {
        windows_64_bit: install.has(VERSION_NT64),
        newer_found: install.has(NEWER_FOUND),
        installed: install.has(INSTALLED),
        runtime_found: install.has(RUNTIME_FOUND),
        x64_found: install.has(X64_FOUND),
        avx2_found: install.has(AVX2_FOUND),
        obs_found: install.has(OBS_FOUND),
    });
    let status = outcome.status(&refused);

    action.say(&ended_line(kind, outcome, &refused));
    action.set("outcome", outcome.name());
    action.set("refused", refused.as_str());
    if status == Status::InternalError {
        diagnostics::error(&failed_text(kind, &refused));
    }
    action.end(status);
}
