// SPDX-License-Identifier: AGPL-3.0-or-later

//! ChronoTV's OBS plugin: it genlocks OBS to the frame grid, stamps every
//! video frame that OBS streams or records with the wall-clock time at which
//! OBS rendered it, and shows stamped streams in step with its own frames
//! (AGENTS.md).
//!
//! CMake links this crate into `chronotv.dll`, or `chronotv.so` on Linux,
//! beside a little C and C++ (`shell.rs`), whose `module.c` is the module
//! libobs loads, and calls [`chronotv_plugin_load`] and
//! [`chronotv_plugin_unload`]. From there:
//!
//! - `hook.rs` stamps the packets of the stream, the recording and the replay
//!   buffer (AGENTS.md, "The hook");
//! - `clock_source.rs` is the clock source (AGENTS.md, "The clock source");
//! - `timesync_warning.rs` checks the clock once OBS has loaded and as each
//!   stream starts, and `clock_status.rs` shows it in OBS's status bar
//!   (AGENTS.md, "Keeping the clock accurate" and "The status bar"), beside
//!   the frame's time and its place on the frame grid (`frame_status.rs`);
//! - `dialog.rs` shows the plugin's warnings over OBS's window;
//! - `disciplined_clock.rs` steers OBS's clock until its frames fall on the
//!   frame grid (AGENTS.md, "The frame grid");
//! - `receiver_source.rs` is the receiver source (AGENTS.md, "Receiving"),
//!   and `socket_inheritance.rs` keeps libsrt's sockets out of the processes
//!   OBS starts, so that a recording doesn't keep its port;
//! - `settings.rs` is ChronoTV's settings, the clock slide, which the Tools
//!   menu opens and each OBS profile keeps (AGENTS.md, "The clock slide").
//!
//! What it needs of OBS beyond its bindings is `chronotv-obs`: OBS's log, the
//! module's text, and the pairing of OBS's clock with UTC.
//!
//! Every entry point from OBS, and every thread of the plugin's own, runs
//! its body under the diagnostics' crash filter
//! (`chronotv_diagnostics::guard`), which also stops a panic there (AGENTS.md,
//! "Diagnostics").
//!
//! On Linux, three of these are Windows' alone, and modules of the same
//! calls stand in for them: the diagnostics (`diagnostics.rs`), which send
//! nothing; the clock's check and its figures in the status bar
//! (`unchecked_clock.rs`), which read Windows Time; and keeping libsrt's
//! sockets out of other processes, which Windows' handle inheritance needs.

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("ChronoTV is an OBS plugin for Windows and Linux (AGENTS.md, \"Scope\")");

mod clock_source;
#[cfg(windows)]
mod clock_status;
mod convert;
#[cfg(not(windows))]
mod diagnostics;
mod dialog;
mod disciplined_clock;
mod frame_status;
mod hook;
mod receiver_source;
mod settings;
mod shell;
#[cfg(windows)]
mod socket_inheritance;
#[cfg(windows)]
mod timesync_warning;
#[cfg(not(windows))]
mod unchecked_clock;

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr;

#[cfg(windows)]
use chronotv_diagnostics as diagnostics;
use chronotv_obs::{self as obs, clock};
use chronotv_obs_sys as sys;
use hook::Output;
#[cfg(not(windows))]
use unchecked_clock as clock_status;
#[cfg(not(windows))]
use unchecked_clock as timesync_warning;

/// The release every event names, as CMake composes it (`CMakeLists.txt`):
/// `chronotv@<version>`, with `+<commit>` for any build but a tag's.
const RELEASE: &str = match option_env!("CHRONOTV_RELEASE") {
    Some(release) => release,
    None => "chronotv@dev",
};

/// `production` for a tag's build, `development` for any other.
const ENVIRONMENT: &str = match option_env!("CHRONOTV_ENVIRONMENT") {
    Some(environment) => environment,
    None => "development",
};

/// The plugin's Sentry project, `regulad/chronotv` (platform native, from
/// regulad/homelab's `tofu/sentry`), used only in a release (`CHRONOTV_DSNS`,
/// `CMakeLists.txt`). A DSN only lets a client send events, so it isn't a
/// secret.
fn dsn() -> &'static str {
    if option_env!("CHRONOTV_DSNS") == Some("1") {
        "https://1ed718fac9156bdaa35da5e33a58bdd3@o4506961510596608.ingest.us.sentry.io/4512545198047233"
    } else {
        ""
    }
}

fn frontend_event(event: sys::obs_frontend_event) {
    match event {
        sys::OBS_FRONTEND_EVENT_FINISHED_LOADING => {
            settings::warn_moved();
            timesync_warning::warn();
            clock_status::start();
            frame_status::start();
            let version = obs::c_string(&obs::version());
            // SAFETY: this is the UI thread, as the frontend's events are, and
            // the version is a terminated string, which the title bar copies.
            unsafe { shell::chronotv_title_bar_start(version.as_ptr()) };
        }
        // Each before the frontend starts its output.
        sys::OBS_FRONTEND_EVENT_STREAMING_STARTING => {
            hook::hook(Output::Stream);
            timesync_warning::stream_starting();
        }
        sys::OBS_FRONTEND_EVENT_STREAMING_STOPPED => hook::unhook(Output::Stream),
        sys::OBS_FRONTEND_EVENT_RECORDING_STARTING => hook::hook(Output::Recording),
        sys::OBS_FRONTEND_EVENT_RECORDING_STOPPED => hook::unhook(Output::Recording),
        sys::OBS_FRONTEND_EVENT_REPLAY_BUFFER_STARTING => hook::hook(Output::ReplayBuffer),
        sys::OBS_FRONTEND_EVENT_REPLAY_BUFFER_STOPPED => hook::unhook(Output::ReplayBuffer),
        // Whatever the outputs are doing (AGENTS.md, "The clock slide").
        sys::OBS_FRONTEND_EVENT_PROFILE_CHANGED => settings::profile_changed(),
        // While OBS's window, and the status bar the clock is in, still exist
        // (`OBSBasic::closeEvent`).
        sys::OBS_FRONTEND_EVENT_EXIT => {
            hook::unhook_all();
            frame_status::stop();
            clock_status::stop();
            // SAFETY: this is the UI thread.
            unsafe { shell::chronotv_title_bar_stop() };
            disciplined_clock::stop();
        }
        _ => {}
    }
}

/// The frontend's event callback: an entry point, on the UI thread.
unsafe extern "C" fn on_frontend_event(event: sys::obs_frontend_event, _param: *mut c_void) {
    diagnostics::guard((), || frontend_event(event));
}

/// What Sentry's SDK says of itself, to OBS's log.
fn sdk_log(text: &str) {
    obs::warning(&format!("Sentry's SDK: {text}"));
}

/// A panic of the plugin's own, to OBS's log.
fn panic_log(text: &str) {
    obs::log(sys::LOG_ERROR, text);
}

/// Starts the diagnostics, keeping what isn't sent yet in the plugin's folder
/// of OBS's settings; each run of OBS with the plugin is a session.
fn start_diagnostics() {
    // obs_module_config_path(), which is a macro.
    //
    // SAFETY: the module is this one, the file's name is terminated, and the
    // path is null or a terminated string that's this function's to free.
    let database = unsafe {
        let path = sys::obs_module_get_config_path(sys::obs_current_module(), c"sentry".as_ptr());
        let database = obs::string(path);

        sys::bfree(path.cast());
        database
    };
    let Some(database) = database.map(PathBuf::from) else {
        return;
    };

    diagnostics::report_panics(panic_log);
    if diagnostics::start(diagnostics::Options {
        dsn: dsn(),
        release: RELEASE,
        environment: ENVIRONMENT,
        database: &database,
        log: Some(sdk_log),
        transport: None,
    }) {
        // SAFETY: it takes no arguments, and returns a terminated string that
        // lives as long as libobs.
        let version = unsafe { obs::string(sys::obs_get_version_string()) }.unwrap_or_default();

        diagnostics::tag("obs_version", &version);
        diagnostics::session();
    }
}

fn load() {
    start_diagnostics();
    // Before any source or output opens an SRT socket: OBS loads its scenes
    // and starts its outputs after every module has loaded.
    #[cfg(windows)]
    socket_inheritance::start();
    // Before anything is dated: the clock slide, from the profile OBS has
    // already activated.
    settings::load();
    // Before any source is made: the one tick callback the sources share.
    obs::ticks::start();
    clock_source::register();
    receiver_source::register();
    settings::add_menu_item();
    convert::add_menu_item();
    // SAFETY: the callback is removed, with the same null param, as the
    // module unloads.
    unsafe { sys::obs_frontend_add_event_callback(Some(on_frontend_event), ptr::null_mut()) };
    obs::info(&format!("loaded (version {}); {}", obs::version(), diagnostics::state(dsn())));
    disciplined_clock::start();
}

fn unload() {
    // SAFETY: the callback and param it was added with.
    unsafe { sys::obs_frontend_remove_event_callback(Some(on_frontend_event), ptr::null_mut()) };
    hook::unhook_all();
    frame_status::stop();
    clock_status::stop();
    // SAFETY: OBS unloads its modules on its UI thread.
    unsafe { shell::chronotv_title_bar_stop() };
    // After libobs's graphics thread has stopped, when OBS's own frontend
    // sent no exit event: the tick callbacks outlive the modules
    // (`obs_shutdown()` in `libobs/obs.c`).
    disciplined_clock::stop();
    // Every source is gone by now.
    obs::ticks::stop();
    timesync_warning::stop();
    dialog::stop();
    diagnostics::stop();
}

/// `obs_module_load()`'s body: `src/module.c` calls it as libobs loads the
/// module.
#[unsafe(no_mangle)]
pub extern "C" fn chronotv_plugin_load() -> bool {
    diagnostics::guard((), load);
    true
}

/// `obs_module_unload()`'s body.
#[unsafe(no_mangle)]
pub extern "C" fn chronotv_plugin_unload() {
    diagnostics::guard((), unload);
}
