// SPDX-License-Identifier: AGPL-3.0-or-later

//! ChronoTV's settings (AGENTS.md, "The clock slide"): the clock slide, which
//! the dialog that the Tools menu opens sets (`src/settings-dialog.cpp`).
//! Each OBS profile keeps its own, in its `basic.ini`, as `[ChronoTV]`'s
//! `ClockSlideMs`. It's applied as the plugin loads, before anything is
//! stamped or steered, and again as OBS switches profiles, whatever its
//! outputs are doing: the stamp after the switch marks it (its status byte's
//! discontinuity), as for any change of the slide.
//!
//! ChronoTV 33.2026.12.13_1 and earlier kept the slide in `settings.json`, in
//! the plugin's folder of OBS's settings, for every profile alike. A slide
//! found there moves into the profile active as the plugin loads and leaves
//! the file, and a warning says where it went once OBS has loaded.

use std::ffi::{CStr, CString, c_void};
use std::ptr;
use std::sync::Mutex;

use crate::{clock, diagnostics, dialog, obs, shell, sys};

/// The file that kept the slide for every profile alike, in the plugin's
/// folder of OBS's settings.
const FILE: &CStr = c"settings.json";

/// The slide's key in it, in whole milliseconds.
const S_CLOCK_SLIDE_MS: &CStr = c"clock_slide_ms";

/// The profile's section for ChronoTV's settings, in its `basic.ini`.
const SECTION: &CStr = c"ChronoTV";

/// The clock slide's key in it, in whole milliseconds.
const KEY_CLOCK_SLIDE_MS: &CStr = c"ClockSlideMs";

/// A slide moved out of `settings.json` as the plugin loaded, which the
/// warning names once OBS has loaded.
struct Moved {
    slide_ns: i64,
    profile: String,
}

static MOVED: Mutex<Option<Moved>> = Mutex::new(None);

/// `settings.json`, or `None` where OBS gives the plugin no folder.
fn path() -> Option<CString> {
    // obs_module_config_path(), which is a macro.
    //
    // SAFETY: the module is this one, the file's name is terminated, and the
    // path is null or a terminated string that's this function's to free.
    unsafe {
        let path = sys::obs_module_get_config_path(sys::obs_current_module(), FILE.as_ptr());
        let owned = (!path.is_null()).then(|| CStr::from_ptr(path).to_owned());

        sys::bfree(path.cast());
        owned
    }
}

/// The active profile's settings, or null where there's no frontend to give
/// them. OBS activates a profile before it loads any module
/// (`OBSBasic::OBSInit`).
fn profile() -> *mut sys::config_t {
    // SAFETY: it takes no arguments, and returns the frontend's own settings,
    // alive while the profile is active, or null.
    unsafe { sys::obs_frontend_get_profile_config() }
}

/// The active profile's name, for the log and the warning.
fn profile_name() -> String {
    // SAFETY: it takes no arguments, and returns null or a terminated copy
    // that's this function's to free.
    let name = unsafe {
        let name = sys::obs_frontend_get_current_profile();
        let owned = obs::string(name);

        sys::bfree(name.cast());
        owned
    };
    name.unwrap_or_default()
}

/// A slide, for OBS's log and the warning.
fn described(slide_ns: i64) -> String {
    format!("{:+.3} s", slide_ns as f64 / 1e9)
}

/// The slide the active profile keeps, in whole milliseconds: 0 where it
/// keeps none.
fn kept_ms() -> i64 {
    let profile = profile();
    if profile.is_null() {
        return 0;
    }
    // SAFETY: the settings are the frontend's, read on the UI thread, as
    // every caller is, and both names are terminated; a value that isn't
    // there reads 0.
    unsafe { sys::config_get_int(profile, SECTION.as_ptr(), KEY_CLOCK_SLIDE_MS.as_ptr()) }
}

/// Keeps the slide in the active profile, in whole milliseconds. False where
/// it couldn't.
fn keep_ms(slide_ms: i64) -> bool {
    let profile = profile();
    if profile.is_null() {
        return false;
    }
    // SAFETY: as in kept_ms(); libobs writes the file through a temporary
    // one, as OBS saves a profile (`OBSBasic::ActivateProfile`).
    unsafe {
        sys::config_set_int(profile, SECTION.as_ptr(), KEY_CLOCK_SLIDE_MS.as_ptr(), slide_ms);
        sys::config_save_safe(profile, c"tmp".as_ptr(), ptr::null()) == sys::CONFIG_SUCCESS.cast_signed()
    }
}

/// Moves a slide still in `settings.json` into the active profile, and takes
/// it out of the file and its backup. A slide of 0 only leaves the file.
fn migrate() {
    let Some(path) = path() else {
        return;
    };
    // Nowhere to move it: it stays in the file.
    if profile().is_null() {
        return;
    }
    // SAFETY: both names are terminated; the data is null where neither the
    // file nor its backup is there, and is this function's to release.
    let data = unsafe { sys::obs_data_create_from_json_file_safe(path.as_ptr(), c"bak".as_ptr()) };
    if data.is_null() {
        return;
    }
    // SAFETY: the data is alive until it's released, and the name is
    // terminated.
    let found = unsafe { sys::obs_data_has_user_value(data, S_CLOCK_SLIDE_MS.as_ptr()) };
    if found {
        // SAFETY: as above.
        let slide_ms = unsafe { sys::obs_data_get_int(data, S_CLOCK_SLIDE_MS.as_ptr()) }
            .clamp(clock::SLIDE_MIN_NS / 1_000_000, clock::SLIDE_MAX_NS / 1_000_000);

        // The profile first, so that a failure loses nothing.
        if slide_ms != 0 && !keep_ms(slide_ms) {
            obs::warning("couldn't move the clock slide from settings.json into the profile, so it stays there");
        } else {
            take_out(data, &path);
            let profile = profile_name();

            if slide_ms != 0 {
                let slide_ns = slide_ms * 1_000_000;

                obs::info(&format!(
                    "moved the clock slide, {}, from settings.json into the profile '{profile}'",
                    described(slide_ns)
                ));
                *obs::lock(&MOVED) = Some(Moved { slide_ns, profile });
            }
        }
    }
    // SAFETY: the reference this function holds.
    unsafe { sys::obs_data_release(data) };
}

/// Saves `settings.json` without the slide, keeping no backup, and removes
/// the backup an earlier save kept, which still holds it.
fn take_out(data: *mut sys::obs_data_t, path: &CStr) {
    // SAFETY: the data is the caller's, alive until it releases it, and every
    // name is terminated. Without a backup's extension, libobs replaces the
    // file through a temporary one and keeps no backup.
    let saved = unsafe {
        sys::obs_data_erase(data, S_CLOCK_SLIDE_MS.as_ptr());
        sys::obs_data_save_json_safe(data, path.as_ptr(), c"tmp".as_ptr(), ptr::null())
    };
    if !saved {
        obs::warning("couldn't take the clock slide out of settings.json");
        return;
    }
    let backup = format!("{}.bak", path.to_string_lossy());

    match std::fs::remove_file(&backup) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            obs::warning(&format!("couldn't remove settings.json's backup: {e}"));
        }
        _ => {}
    }
}

/// Applies the slide the active profile keeps, and returns it.
fn apply() -> i64 {
    clock::set_slide_ns(kept_ms().saturating_mul(1_000_000))
}

/// Applies the settings kept, as the plugin loads.
pub fn load() {
    migrate();
    let slide_ns = apply();

    if slide_ns != 0 {
        obs::info(&format!("the clock slide is {}, from the profile '{}'", described(slide_ns), profile_name()));
    }
}

/// Applies the slide of the profile OBS has switched to
/// (`OBS_FRONTEND_EVENT_PROFILE_CHANGED`, which OBS sends once the profile's
/// settings are in), on the UI thread.
pub fn profile_changed() {
    let before = clock::slide_ns();
    let slide_ns = apply();

    if slide_ns != before {
        obs::info(&format!("the clock slide is now {}, from the profile '{}'", described(slide_ns), profile_name()));
    }
}

/// Says where a slide moved out of `settings.json` went, once OBS has
/// loaded, on the UI thread.
pub fn warn_moved() {
    let moved = obs::lock(&MOVED).take();

    if let Some(Moved { slide_ns, profile }) = moved {
        dialog::warn(c"Settings.Moved", &[&described(slide_ns), &profile]);
    }
}

/// Applies a slide the dialog was given, and keeps it in the active profile.
fn chosen(slide_s: f64) {
    let slide_ns = clock::set_slide_ns((slide_s * 1000.0).round() as i64 * 1_000_000);

    obs::info(&format!(
        "the clock slide is now {}, from ChronoTV's settings, for the profile '{}'",
        described(slide_ns),
        profile_name()
    ));
    if !keep_ms(slide_ns / 1_000_000) {
        obs::warning("couldn't keep the clock slide in the profile");
    }
}

/// The Tools menu's item: an entry point, on the UI thread.
unsafe extern "C" fn on_menu(_param: *mut c_void) {
    let mut slide_s = clock::slide_ns() as f64 / 1e9;

    // Outside the guard: the dialog's modal loop runs OBS's windows, whose
    // crashes aren't ChronoTV's, as with the warnings' (AGENTS.md,
    // "Diagnostics").
    //
    // SAFETY: this is the UI thread, the texts are terminated strings of the
    // module's, and slide_s is a local the dialog may write.
    let accepted = unsafe {
        shell::chronotv_settings_dialog(
            obs::text_ptr(c"Settings.Title"),
            obs::text_ptr(c"Settings.ClockSlide"),
            obs::text_ptr(c"Settings.ClockSlideHelp"),
            clock::SLIDE_MIN_NS as f64 / 1e9,
            clock::SLIDE_MAX_NS as f64 / 1e9,
            &mut slide_s,
        )
    };
    if accepted {
        diagnostics::guard((), || chosen(slide_s));
    }
}

/// Puts ChronoTV's settings in OBS's Tools menu, as the plugin loads.
pub fn add_menu_item() {
    // SAFETY: the text is a terminated string of the module's, which the
    // frontend copies, and the callback takes nothing from its param.
    unsafe {
        sys::obs_frontend_add_tools_menu_item(obs::text_ptr(c"Settings.MenuItem"), Some(on_menu), ptr::null_mut())
    };
}
