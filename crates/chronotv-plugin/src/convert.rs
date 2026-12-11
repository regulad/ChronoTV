// SPDX-License-Identifier: AGPL-3.0-or-later

//! Converts OBS's Media Sources that play a network stream to ChronoTV
//! Receivers, from the Tools menu, as Parker asked (AGENTS.md, "Converting
//! Media Sources"). Its dialog lists them, each ticked where it plays SRT,
//! and only asks (`src/convert-dialog.cpp`); this finds them, and puts a
//! receiver in each one's place:
//!
//! - of the same name, with its settings of the receiver's (`input`,
//!   `input_format`, `hw_decode`, `color_range`, `linear_alpha` and
//!   `ffmpeg_options`), those it left at the Media Source's defaults at the
//!   receiver's own, and with its hotkeys' bindings, under the names the
//!   receiver registers its own by (`receiver_source.rs`);
//! - in each scene and group it's in, where it was, as it was: its transform,
//!   crop, visibility, lock, blending, scale filter, and the transitions it's
//!   shown and hidden with;
//! - with its video filters, as `obs_source_copy_filters` copies them
//!   (`duplicate_filters` in `libobs/obs-source.c`, OBS 33.0.0), but for its
//!   audio filters, which a source without audio has no use for.
//!
//! Its audio and what only the Media Source does go: its mixer's settings,
//! network buffering, reconnect delay, and the rest. OBS's undo history has
//! nothing for a source that changes its kind, so the dialog says it can't be
//! undone.

use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

use crate::{diagnostics, obs, shell, sys};

/// The Media Source's ID (`obs-ffmpeg-source.c`).
const MEDIA_SOURCE: &CStr = c"ffmpeg_source";
/// The receiver source's (`receiver_source.rs`).
const RECEIVER: &CStr = c"chronotv_receiver";

/// The Media Source's settings that the receiver takes under the same names,
/// but for its stream's, which is the receiver's `url`.
const CARRIED: [&CStr; 5] = [c"input_format", c"hw_decode", c"color_range", c"linear_alpha", c"ffmpeg_options"];

/// A Media Source that plays a network stream, held by a reference.
struct Found {
    source: *mut sys::obs_source_t,
    name: String,
    url: String,
}

impl Drop for Found {
    fn drop(&mut self) {
        // SAFETY: the reference candidates() took.
        unsafe { sys::obs_source_release(self.source) };
    }
}

/// A source's settings, held until it goes.
struct Data(*mut sys::obs_data_t);

impl Drop for Data {
    fn drop(&mut self) {
        // SAFETY: a reference of libobs's, or null, which it takes too.
        unsafe { sys::obs_data_release(self.0) };
    }
}

/// A source's name, ID and setting, as strings.
///
/// # Safety
///
/// `text` must be null or a terminated string.
unsafe fn string(text: *const c_char) -> String {
    // SAFETY: as the caller says.
    unsafe { obs::string(text) }.unwrap_or_default()
}

/// Every Media Source that plays a network stream: one set to anything but a
/// local file, with an input.
fn candidates() -> Vec<Found> {
    unsafe extern "C" fn each(param: *mut c_void, source: *mut sys::obs_source_t) -> bool {
        // SAFETY: the list candidates() passes, while libobs enumerates.
        let found = unsafe { &mut *param.cast::<Vec<Found>>() };

        diagnostics::guard(true, || {
            // SAFETY: libobs's source, alive while it's enumerated; its ID,
            // name and settings are its own, read before it goes on.
            unsafe {
                if string(sys::obs_source_get_unversioned_id(source)).as_bytes() != MEDIA_SOURCE.to_bytes() {
                    return true;
                }
                let settings = Data(sys::obs_source_get_settings(source));
                let url = string(sys::obs_data_get_string(settings.0, c"input".as_ptr())).trim().to_owned();
                if sys::obs_data_get_bool(settings.0, c"is_local_file".as_ptr()) || url.is_empty() {
                    return true;
                }
                let held = sys::obs_source_get_ref(source);
                if !held.is_null() {
                    found.push(Found { source: held, name: string(sys::obs_source_get_name(source)), url });
                }
            }
            true
        })
    }

    let mut found: Vec<Found> = Vec::new();
    // SAFETY: each() takes the list, which outlives the enumeration.
    unsafe { sys::obs_enum_sources(Some(each), (&raw mut found).cast()) };
    found
}

/// A name no source has yet: `name`, with ` 2`, ` 3` and on after it where
/// it's taken.
fn free_name(name: &str) -> CString {
    (1..)
        .map(|n| if n == 1 { name.to_owned() } else { format!("{name} {n}") })
        .map(|name| obs::c_string(&name))
        .find(|name| {
            // SAFETY: a terminated name; libobs returns a reference, or null.
            let taken = unsafe { sys::obs_get_source_by_name(name.as_ptr()) };
            // SAFETY: the reference it returned, or null.
            unsafe { sys::obs_source_release(taken) };
            taken.is_null()
        })
        .expect("a name that's free")
}

/// The receiver's settings for the Media Source's: its stream, and each
/// setting both have that the Media Source was given. One it was left at
/// its default is left at the receiver's: `input_format`'s `mpegts`, and
/// hardware decoding on.
///
/// # Safety
///
/// `media` must be a source's settings.
unsafe fn receiver_settings(media: *mut sys::obs_data_t, url: &str) -> Data {
    // SAFETY: as the caller says; the names are terminated, and libobs copies
    // what's set.
    unsafe {
        let settings = Data(sys::obs_data_create());
        sys::obs_data_set_string(settings.0, c"url".as_ptr(), obs::c_string(url).as_ptr());
        for name in CARRIED {
            if !sys::obs_data_has_user_value(media, name.as_ptr()) {
                continue;
            }
            match name.to_bytes() {
                b"hw_decode" | b"linear_alpha" => {
                    sys::obs_data_set_bool(settings.0, name.as_ptr(), sys::obs_data_get_bool(media, name.as_ptr()));
                }
                b"color_range" => {
                    sys::obs_data_set_int(settings.0, name.as_ptr(), sys::obs_data_get_int(media, name.as_ptr()));
                }
                _ => {
                    sys::obs_data_set_string(settings.0, name.as_ptr(), sys::obs_data_get_string(media, name.as_ptr()))
                }
            }
        }
        settings
    }
}

/// Every scene item, in every scene and group, that shows `source`, each
/// held by a reference.
fn items_of(source: *mut sys::obs_source_t) -> Vec<*mut sys::obs_sceneitem_t> {
    struct Search {
        source: *mut sys::obs_source_t,
        items: Vec<*mut sys::obs_sceneitem_t>,
    }

    unsafe extern "C" fn each_item(
        _scene: *mut sys::obs_scene_t,
        item: *mut sys::obs_sceneitem_t,
        param: *mut c_void,
    ) -> bool {
        // SAFETY: the search items_of() passes, while libobs enumerates.
        let search = unsafe { &mut *param.cast::<Search>() };

        // SAFETY: libobs's item, alive while it's enumerated, which the
        // reference keeps.
        unsafe {
            if sys::obs_sceneitem_get_source(item) == search.source {
                sys::obs_sceneitem_addref(item);
                search.items.push(item);
            }
        }
        true
    }

    // Groups are scenes too, which obs_enum_scenes() enumerates with them
    // (`obs_canvas_enum_scenes` in `libobs/obs.c`).
    unsafe extern "C" fn each_scene(param: *mut c_void, scene: *mut sys::obs_source_t) -> bool {
        // SAFETY: libobs's scene or group, alive while it's enumerated.
        unsafe {
            let mut found = sys::obs_scene_from_source(scene);
            if found.is_null() {
                found = sys::obs_group_from_source(scene);
            }
            if !found.is_null() {
                sys::obs_scene_enum_items(found, Some(each_item), param);
            }
        }
        true
    }

    let mut search = Search { source, items: Vec::new() };
    // SAFETY: the callbacks take the search, which outlives the enumeration.
    unsafe { sys::obs_enum_scenes(Some(each_scene), (&raw mut search).cast()) };
    search.items
}

/// Puts `receiver` in `old`'s place in its scene, as `old` was, and takes
/// `old` out.
///
/// # Safety
///
/// `old` must be a scene item, held by a reference, which this lets go, and
/// `receiver` a source.
unsafe fn replace(old: *mut sys::obs_sceneitem_t, receiver: *mut sys::obs_source_t) {
    // SAFETY: as the caller says; the scene holds the new item.
    unsafe {
        let scene = sys::obs_sceneitem_get_scene(old);
        let position = sys::obs_sceneitem_get_order_position(old);
        let new = sys::obs_scene_add(scene, receiver);
        if !new.is_null() {
            let mut info = sys::obs_transform_info::default();
            sys::obs_sceneitem_get_info2(old, &raw mut info);
            sys::obs_sceneitem_set_info2(new, &raw const info);
            let mut crop = sys::obs_sceneitem_crop::default();
            sys::obs_sceneitem_get_crop(old, &raw mut crop);
            sys::obs_sceneitem_set_crop(new, &raw const crop);
            sys::obs_sceneitem_set_visible(new, sys::obs_sceneitem_visible(old));
            sys::obs_sceneitem_set_locked(new, sys::obs_sceneitem_locked(old));
            sys::obs_sceneitem_set_blending_method(new, sys::obs_sceneitem_get_blending_method(old));
            sys::obs_sceneitem_set_blending_mode(new, sys::obs_sceneitem_get_blending_mode(old));
            sys::obs_sceneitem_set_scale_filter(new, sys::obs_sceneitem_get_scale_filter(old));
            for show in [true, false] {
                // set_transition() takes a reference of its own.
                sys::obs_sceneitem_set_transition(new, show, sys::obs_sceneitem_get_transition(old, show));
                sys::obs_sceneitem_set_transition_duration(
                    new,
                    show,
                    sys::obs_sceneitem_get_transition_duration(old, show),
                );
            }
            sys::obs_sceneitem_set_order_position(new, position);
        }
        sys::obs_sceneitem_remove(old);
        sys::obs_sceneitem_release(old);
    }
}

/// Copies `from`'s video filters to `to`, in their order, as
/// `obs_source_copy_filters` copies a source's filters.
fn copy_video_filters(from: *mut sys::obs_source_t, to: *mut sys::obs_source_t) {
    unsafe extern "C" fn each(_parent: *mut sys::obs_source_t, filter: *mut sys::obs_source_t, param: *mut c_void) {
        // SAFETY: the list copy_video_filters() passes, while libobs
        // enumerates; the filter is libobs's, which the reference keeps.
        unsafe {
            let filters = &mut *param.cast::<Vec<*mut sys::obs_source_t>>();
            if sys::obs_source_get_output_flags(filter) & sys::OBS_SOURCE_VIDEO != 0 {
                let held = sys::obs_source_get_ref(filter);
                if !held.is_null() {
                    filters.push(held);
                }
            }
        }
    }

    let mut filters: Vec<*mut sys::obs_source_t> = Vec::new();
    // SAFETY: each() takes the list, which outlives the enumeration. Each
    // filter is held, and duplicated under its own name, which no filter of
    // the receiver's has, as a public one, as the receiver is, then let go.
    unsafe {
        sys::obs_source_enum_filters(from, Some(each), (&raw mut filters).cast());
        for filter in filters {
            let copy = sys::obs_source_duplicate(filter, sys::obs_source_get_name(filter), false);
            if !copy.is_null() {
                sys::obs_source_set_enabled(copy, sys::obs_source_enabled(filter));
                sys::obs_source_filter_add(to, copy);
                sys::obs_source_release(copy);
            }
            sys::obs_source_release(filter);
        }
    }
}

/// Puts a receiver in the Media Source's place. The Media Source takes a
/// name of its own first, so that the receiver can take its name, and goes
/// once nothing shows it.
fn convert(found: &Found) -> Result<usize, String> {
    // SAFETY: libobs's source, which `found` holds; the names are
    // terminated, the settings and hotkeys' bindings are references of
    // libobs's, which `Data` lets go, and the receiver is a reference too.
    unsafe {
        let media = Data(sys::obs_source_get_settings(found.source));
        let settings = receiver_settings(media.0, &found.url);
        let hotkeys = Data(sys::obs_hotkeys_save_source(found.source));
        let name = obs::c_string(&found.name);
        sys::obs_source_set_name(found.source, free_name(&format!("{} (Media Source)", found.name)).as_ptr());
        let receiver = sys::obs_source_create(RECEIVER.as_ptr(), name.as_ptr(), settings.0, hotkeys.0);
        if receiver.is_null() {
            sys::obs_source_set_name(found.source, name.as_ptr());
            return Err("libobs made no receiver".to_owned());
        }
        let items = items_of(found.source);
        let shown = items.len();
        for item in items {
            replace(item, receiver);
        }
        copy_video_filters(found.source, receiver);
        sys::obs_source_remove(found.source);
        sys::obs_source_release(receiver);
        Ok(shown)
    }
}

/// The Tools menu's item: an entry point, on the UI thread.
unsafe extern "C" fn on_menu(_param: *mut c_void) {
    let found = diagnostics::guard(Vec::new(), candidates);
    let labels: Vec<CString> = found.iter().map(|f| obs::c_string(&format!("{}: {}", f.name, f.url))).collect();
    let pointers: Vec<*const c_char> = labels.iter().map(|label| label.as_ptr()).collect();
    let mut ticked: Vec<bool> = found.iter().map(|f| f.url.to_ascii_lowercase().starts_with("srt://")).collect();

    // Outside the guard: the dialog's modal loop runs OBS's windows, whose
    // crashes aren't ChronoTV's, as with the settings' dialog.
    //
    // SAFETY: this is the UI thread, the texts are terminated strings of the
    // module's and the labels', which outlive the call, and ticked is as
    // long as the labels.
    let accepted = unsafe {
        shell::chronotv_convert_dialog(
            obs::text_ptr(c"Convert.Title"),
            obs::text_ptr(c"Convert.Intro"),
            obs::text_ptr(c"Convert.None"),
            obs::text_ptr(c"Convert.Convert"),
            if pointers.is_empty() { ptr::null() } else { pointers.as_ptr() },
            if ticked.is_empty() { ptr::null_mut() } else { ticked.as_mut_ptr() },
            found.len(),
        )
    };
    if !accepted {
        return;
    }
    diagnostics::guard((), || {
        for (found, _) in found.iter().zip(&ticked).filter(|(_, ticked)| **ticked) {
            match convert(found) {
                Ok(shown) => obs::info(&format!(
                    "converted the Media Source {:?}, which played {}, to a ChronoTV Receiver, shown in {shown} places",
                    found.name, found.url
                )),
                Err(why) => obs::warning(&format!("couldn't convert the Media Source {:?}: {why}", found.name)),
            }
        }
    });
}

/// Puts the conversion in OBS's Tools menu, as the plugin loads.
pub fn add_menu_item() {
    // SAFETY: the text is a terminated string of the module's, which the
    // frontend copies, and the callback takes nothing from its param.
    unsafe {
        sys::obs_frontend_add_tools_menu_item(obs::text_ptr(c"Convert.MenuItem"), Some(on_menu), ptr::null_mut())
    };
}
