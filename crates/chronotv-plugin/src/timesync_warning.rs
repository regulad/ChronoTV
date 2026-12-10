// SPDX-License-Identifier: AGPL-3.0-or-later

//! The plugin's half of keeping the clock accurate (AGENTS.md, "Keeping the
//! clock accurate"): the installer fixes Windows Time's settings, with the one
//! elevation it already has, and the plugin only reads them and warns.

use std::ffi::{CStr, c_int};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use chronotv_timesync::{self as timesync, Advice, Problems, Sources, State};

use crate::{diagnostics, dialog, obs, sys};

/// Where Windows Time runs with the right settings but nothing steers the
/// clock yet, the check looks again this often, for this long after OBS has
/// loaded, before it warns. Windows Time steered the clock about 90 s after a
/// restart (Windows Sandbox, 2026-12-06), and an operator's OBS checked 19 s
/// and 39 s after Windows Time started, too soon (2026-12-07).
const RETRY: Duration = Duration::from_secs(10);
const PATIENCE: Duration = Duration::from_secs(180);

/// What the check's thread is asked for.
enum Task {
    /// The check once OBS has loaded, which was at this instant.
    Check(Instant),
    /// A stream's reading.
    Stream,
}

/// The check's thread, from the first reading until the plugin unloads, which
/// waits for it: a reading takes 200 to 500 ms, too long for OBS's UI thread.
struct Worker {
    tasks: mpsc::Sender<Task>,
    thread: thread::JoinHandle<()>,
}

static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
static STOPPING: AtomicBool = AtomicBool::new(false);

struct Reading {
    state: State,
    complete: bool,
    problems: Problems,
    advice: Advice,
}

impl Reading {
    fn take() -> Self {
        let (state, complete) = timesync::read();

        Self { problems: timesync::problems(&state), advice: timesync::advice(&state), state, complete }
    }
}

/// The key, in the plugin's locale, of the warning that says what a computer
/// that fails the check needs.
pub const fn warning_key(advice: Advice) -> &'static CStr {
    match advice {
        Advice::Managed => c"ClockWarning.Managed",
        Advice::NotSynced => c"ClockWarning.NotSynced",
        Advice::None | Advice::Repair => c"ClockWarning.Repair",
    }
}

/// What's wrong, for the log.
fn why(problems: Problems) -> String {
    [
        (Problems::NOT_STEERED, "nothing is steering the clock"),
        (Problems::NOT_AUTOMATIC, "Windows Time doesn't start with Windows"),
        (Problems::TRIGGERED, "Windows Time stops itself between syncs"),
        (Problems::POLL_TOO_LONG, "Windows Time polls too rarely"),
    ]
    .into_iter()
    .filter(|&(problem, _)| problems.contains(problem))
    .map(|(_, text)| text)
    .collect::<Vec<_>>()
    .join("; ")
}

/// Where the time comes from, as a warning unless it's only the public
/// services, so that a computer on an organization's time server shows up as
/// one in its log. It isn't a problem in itself, so there's no dialog.
fn log_sources(state: &State) {
    let sources = timesync::sources(state);
    let names = timesync::source_names(sources);

    if sources == Sources::THIRD_PARTY {
        obs::info(&format!("time source: {names} (another time client steers the clock, so its servers aren't known)"));
        return;
    }

    let (r#type, servers) = (&state.r#type, &state.ntp_server);

    if timesync::sources_public(sources) {
        obs::info(&format!("time source: {names} (Windows Time's Type {type}, NtpServer \"{servers}\")"));
    } else {
        obs::warning(&format!(
            "time source not recognized (only Microsoft, Cloudflare, the NTP Pool and NIST are), so its accuracy is \
             up to whoever runs it, such as an organization: {names} (Windows Time's Type {type}, NtpServer \
             \"{servers}\")"
        ));
    }
}

/// A line in OBS's log: what the reading says, then when it was read and what
/// it read.
fn log_reading(level: c_int, verdict: &str, when: &str, reading: &Reading) {
    let state = &reading.state;
    let unknown = || "unknown".to_owned();
    let ms = |us: Option<i64>| us.map_or_else(unknown, |us| format!("{:.1} ms", us as f64 / 1000.0));

    obs::log(
        level,
        &format!(
            "clock {verdict} ({when}; steered {}, Windows Time running {}, automatic {}, triggered {}, polls every \
             {} s, at most {} allowed, set by Group Policy {}; Windows Time's NTP sources {}, offset {}, round trip \
             {}; advice {}{})",
            u8::from(state.steered),
            u8::from(state.w32time_running),
            u8::from(state.w32time_automatic),
            u8::from(state.w32time_triggered),
            state.poll_s,
            timesync::MAX_POLL_S,
            u8::from(state.policy_managed),
            state.ntp_sources.map_or_else(unknown, |sources| sources.to_string()),
            ms(state.offset_us),
            ms(state.roundtrip_us),
            reading.advice.name(),
            if reading.complete { "" } else { "; some settings couldn't be read" }
        ),
    );
}

/// A reading to OBS's log and the diagnostics: the clock's context and tags,
/// which every later event and transaction carries, and the problems as a
/// warning.
fn report(reading: &Reading, when: &str) {
    let failed = !reading.problems.is_empty();
    let verdict = if failed { format!("not disciplined: {}", why(reading.problems)) } else { "disciplined".to_owned() };

    log_reading(if failed { sys::LOG_WARNING } else { sys::LOG_INFO }, &verdict, when, reading);
    // Where the time comes from goes as the public services' names only, not
    // as log_sources() logs it, with NtpServer as it is.
    diagnostics::clock(&reading.state, reading.complete);
    if failed {
        diagnostics::warning(&format!("clock {verdict}"));
    }
}

/// The check once OBS has loaded, which was at `loaded`. `true` if it's to
/// look again after [`RETRY`]: where Windows Time runs with the right
/// settings but nothing steers the clock yet, it waits for Windows Time,
/// which only its own thread may (`may_wait`). `waiting` says whether it has
/// logged that it waits.
fn check(loaded: Instant, may_wait: bool, waiting: &mut bool) -> bool {
    let reading = Reading::take();
    let waited = loaded.elapsed();

    if may_wait && reading.advice == Advice::NotSynced && waited < PATIENCE {
        if !*waiting {
            *waiting = true;
            log_reading(
                sys::LOG_INFO,
                &format!(
                    "not steered yet, so looking again every {} s, for up to {} s, before warning",
                    RETRY.as_secs(),
                    PATIENCE.as_secs()
                ),
                "when OBS loaded",
                &reading,
            );
        }
        return true;
    }

    let when = if *waiting { format!("{} s after OBS loaded", waited.as_secs()) } else { "when OBS loaded".to_owned() };

    report(&reading, &when);
    log_sources(&reading.state);
    if !reading.problems.is_empty() {
        dialog::warn(warning_key(reading.advice), None);
    }
    false
}

/// A stream's reading, for the log and the diagnostics, without a dialog.
fn check_stream() {
    report(&Reading::take(), "as the stream starts");
}

/// The check's thread. While the check waits for Windows Time, the thread
/// waits for its next task no longer than [`RETRY`], so that a stream's
/// reading never waits more than a moment behind the check.
fn run(tasks: &mpsc::Receiver<Task>) {
    // When OBS had loaded, while the check waits for Windows Time.
    let mut pending: Option<Instant> = None;
    let mut waiting = false;

    loop {
        let task = match pending {
            Some(loaded) => match tasks.recv_timeout(RETRY) {
                Ok(task) => task,
                Err(mpsc::RecvTimeoutError::Timeout) => Task::Check(loaded),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match tasks.recv() {
                Ok(task) => task,
                Err(mpsc::RecvError) => break,
            },
        };

        if STOPPING.load(Ordering::Relaxed) {
            break;
        }
        let loaded = match task {
            Task::Check(loaded) => loaded,
            Task::Stream => {
                // Each task is an entry point.
                diagnostics::guard((), check_stream);
                // A check that was waiting looks again now, behind the
                // stream's reading.
                match pending {
                    Some(loaded) if !STOPPING.load(Ordering::Relaxed) => loaded,
                    _ => continue,
                }
            }
        };

        pending = diagnostics::guard(false, || check(loaded, true, &mut waiting)).then_some(loaded);
    }
}

/// Hands the check's thread a task, starting the thread at the first.
/// `false` if there's no thread to take it.
fn send(task: Task) -> bool {
    let mut worker = obs::lock(&WORKER);

    if worker.is_none() {
        let (tasks, queued) = mpsc::channel();

        *worker = thread::Builder::new()
            .name("chronotv: clock check".to_owned())
            .spawn(move || run(&queued))
            .ok()
            .map(|thread| Worker { tasks, thread });
    }
    worker.as_ref().is_some_and(|worker| worker.tasks.send(task).is_ok())
}

/// Checks the clock, once OBS has loaded, and warns over OBS's window if it
/// fails the check.
pub fn warn() {
    let loaded = Instant::now();

    if !send(Task::Check(loaded)) {
        // Without a thread, here, holding up OBS's window, and without
        // waiting for Windows Time.
        check(loaded, false, &mut false);
    }
}

/// Reads the clock as a stream starts, for the log and the diagnostics.
pub fn stream_starting() {
    // Ahead of the check, if it's waiting for Windows Time. Without a thread,
    // the reading would hold up OBS's window, so there's none.
    send(Task::Stream);
}

/// Ends the check's thread, without the readings it was still to take.
pub fn stop() {
    STOPPING.store(true, Ordering::Relaxed);

    let worker = obs::lock(&WORKER).take();

    if let Some(Worker { tasks, thread }) = worker {
        // Wakes it, if it waits.
        drop(tasks);
        // A panic in it was caught and reported where it happened.
        let _ = thread.join();
    }
}
