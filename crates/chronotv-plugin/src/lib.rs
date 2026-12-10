// SPDX-License-Identifier: AGPL-3.0-or-later

//! ChronoTV's OBS plugin: it stamps every video frame that OBS streams with
//! the wall-clock time at which OBS rendered it (AGENTS.md).
//!
//! CMake links this crate into `chronotv.dll` beside a little C and C++
//! (`shell.rs`), whose `module.c` is the module libobs loads, and calls
//! [`chronotv_plugin_load`] and [`chronotv_plugin_unload`]. From there:
//!
//! - `hook.rs` stamps the stream's packets (AGENTS.md, "The hook");
//! - `clock_source.rs` is the clock source (AGENTS.md, "The clock source");
//! - `timesync_warning.rs` checks the clock once OBS has loaded and as each
//!   stream starts, and `clock_status.rs` shows it in OBS's status bar
//!   (AGENTS.md, "Keeping the clock accurate" and "The status bar");
//! - `dialog.rs` shows the plugin's warnings over OBS's window;
//! - `disciplined_clock.rs` is a prototype that steers OBS's clock until its
//!   frames fall on the frame grid, in a DLL built with CMake's
//!   `CHRONOTV_DISCIPLINED_CLOCK` option only (AGENTS.md, "The frame grid");
//! - `receiver_source.rs` is a prototype of a source that shows a stamped
//!   stream's frames by their stamps, in a DLL built with CMake's
//!   `CHRONOTV_RECEIVER` option only, which gives this crate its `receiver`
//!   feature (AGENTS.md, "Receiving").
//!
//! Every entry point from OBS, and every thread of the plugin's own, runs
//! its body under the diagnostics' crash filter
//! (`chronotv_diagnostics::guard`), which also stops a panic there (AGENTS.md,
//! "Diagnostics").

#[cfg(not(windows))]
compile_error!("ChronoTV is an OBS plugin for Windows (AGENTS.md, \"Scope\")");

mod clock;
mod clock_source;
mod clock_status;
mod dialog;
mod disciplined_clock;
mod hook;
mod obs;
#[cfg(feature = "receiver")]
mod receiver_source;
mod shell;
mod timesync_warning;

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr;

use chronotv_diagnostics as diagnostics;
use chronotv_obs_sys as sys;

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
            timesync_warning::warn();
            clock_status::start();
        }
        // After the frontend has set up the output, before it starts it.
        sys::OBS_FRONTEND_EVENT_STREAMING_STARTING => {
            hook::hook_streaming_output();
            timesync_warning::stream_starting();
        }
        sys::OBS_FRONTEND_EVENT_STREAMING_STOPPED => hook::unhook(),
        // While OBS's window, and the status bar the clock is in, still exist
        // (`OBSBasic::closeEvent`).
        sys::OBS_FRONTEND_EVENT_EXIT => {
            hook::unhook();
            clock_status::stop();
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
    clock_source::register();
    #[cfg(feature = "receiver")]
    receiver_source::register();
    // SAFETY: the callback is removed, with the same null param, as the
    // module unloads.
    unsafe { sys::obs_frontend_add_event_callback(Some(on_frontend_event), ptr::null_mut()) };
    obs::info(&format!("loaded (version {}); {}", shell::version(), diagnostics::state(dsn())));
    disciplined_clock::start();
}

fn unload() {
    // SAFETY: the callback and param it was added with.
    unsafe { sys::obs_frontend_remove_event_callback(Some(on_frontend_event), ptr::null_mut()) };
    hook::unhook();
    clock_status::stop();
    // After libobs's graphics thread has stopped, when OBS's own frontend
    // sent no exit event: the tick callbacks outlive the modules
    // (`obs_shutdown()` in `libobs/obs.c`).
    disciplined_clock::stop();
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
