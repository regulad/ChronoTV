// SPDX-License-Identifier: AGPL-3.0-or-later

//! ChronoTV's settings (AGENTS.md, "The clock slide"): the clock slide, which
//! the dialog that the Tools menu opens sets (`src/settings-dialog.cpp`).
//! They're kept in `settings.json`, in the plugin's folder of OBS's settings,
//! for every profile and scene collection alike, and applied as the plugin
//! loads, before anything is stamped or steered.

use std::ffi::{CStr, CString, c_void};
use std::path::PathBuf;
use std::ptr;

use crate::{clock, diagnostics, obs, shell, sys};

/// The file, in the plugin's folder of OBS's settings.
const FILE: &CStr = c"settings.json";

/// The clock slide, in whole milliseconds, as the dialog sets it.
const S_CLOCK_SLIDE_MS: &CStr = c"clock_slide_ms";

/// The settings file, or `None` where OBS gives the plugin no folder.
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

/// A slide, for OBS's log.
fn described(slide_ns: i64) -> String {
    format!("{:+.3} s", slide_ns as f64 / 1e9)
}

/// Applies the settings kept, as the plugin loads.
pub fn load() {
    let Some(path) = path() else {
        return;
    };
    // SAFETY: both names are terminated; the data is null where neither the
    // file nor its backup is there, and is this function's to release.
    let data = unsafe { sys::obs_data_create_from_json_file_safe(path.as_ptr(), c"bak".as_ptr()) };
    if data.is_null() {
        return;
    }
    // SAFETY: the data is alive until it's released, and the name is
    // terminated; a setting that isn't there reads 0.
    let slide_ms = unsafe { sys::obs_data_get_int(data, S_CLOCK_SLIDE_MS.as_ptr()) };
    // SAFETY: the reference this function holds.
    unsafe { sys::obs_data_release(data) };

    let slide_ns = clock::set_slide_ns(slide_ms.saturating_mul(1_000_000));
    if slide_ns != 0 {
        obs::info(&format!("the clock slide is {}, from ChronoTV's settings", described(slide_ns)));
    }
}

/// Keeps the slide, in whole milliseconds. False where it couldn't.
fn save(slide_ms: i64) -> bool {
    let Some(path) = path() else {
        return false;
    };
    // The plugin's folder, which OBS makes only for a plugin that asks.
    if let Some(folder) = path.to_str().ok().map(PathBuf::from).as_deref().and_then(|p| p.parent()) {
        let _ = std::fs::create_dir_all(folder);
    }
    // SAFETY: the data is this function's until it's released, and every
    // name is terminated. libobs writes the file through a temporary one,
    // and keeps the one before as a backup.
    unsafe {
        let data = sys::obs_data_create();

        sys::obs_data_set_int(data, S_CLOCK_SLIDE_MS.as_ptr(), slide_ms);
        let saved = sys::obs_data_save_json_safe(data, path.as_ptr(), c"tmp".as_ptr(), c"bak".as_ptr());

        sys::obs_data_release(data);
        saved
    }
}

/// Applies a slide the dialog was given, and keeps it.
fn chosen(slide_s: f64) {
    let slide_ns = clock::set_slide_ns((slide_s * 1000.0).round() as i64 * 1_000_000);

    obs::info(&format!("the clock slide is now {}, from ChronoTV's settings", described(slide_ns)));
    if !save(slide_ns / 1_000_000) {
        obs::warning("couldn't keep the clock slide in ChronoTV's settings");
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
