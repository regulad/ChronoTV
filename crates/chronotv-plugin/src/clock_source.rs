// SPDX-License-Identifier: AGPL-3.0-or-later

//! The clock source (AGENTS.md, "The clock source"): OBS's own Text (GDI+) on
//! Windows, or Text (FreeType 2) on Linux, as a private child, whose text is
//! the time of the frame being rendered, the same instant that frame's stamp
//! carries. Below, "the GDI+ source" is that child on either.
//!
//! A tick callback, which libobs runs before any source ticks
//! (`tick_sources()` in `libobs/obs-video.c`), sets the child's text from
//! `obs_get_video_frame_time()`: the frame's `cts` once it's encoded. libobs
//! defers a video source's update to its own tick, later in the same pass, so
//! the child draws that text in this frame. Everything here runs on OBS's
//! graphics thread but `create()`, `destroy()` and the properties.
//!
//! Every entry point runs ChronoTV's own work under the diagnostics' crash
//! filter (`chronotv_diagnostics::guard`), and calls into the GDI+ source
//! outside it, so that its crashes aren't reported as ChronoTV's.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::Mutex;

use chronotv_clock_format as clock_format;

use crate::{clock, diagnostics, obs, sys};

/// OBS's Text (GDI+), as obs-text registers it (`plugins/obs-text/gdiplus`).
#[cfg(windows)]
const TEXT_ID: &CStr = c"text_gdiplus_v3";
/// OBS's Text (FreeType 2), its second version, as text-freetype2 registers
/// it (`plugins/text-freetype2/text-freetype2.c`), and libobs names it.
#[cfg(not(windows))]
const TEXT_ID: &CStr = c"text_ft2_source_v2";

const S_FORMAT: &CStr = c"format";
const S_STYLE: &CStr = c"style";
/// The GDI+ source's font, an object with its face, style, size and flags
/// (`S_FONT` in `plugins/obs-text/gdiplus/obs-text.cpp`).
const S_FONT: &CStr = c"font";

/// The face the clock's font defaults to, in place of the GDI+ source's Arial:
/// monospace, as Parker asked (2026-12-08), and TrueType, which GDI+ needs
/// (AGENTS.md, "The clock source"). It's one of Windows' core fonts, as
/// Parker chose: Consolas, the default before it, was missing from computers
/// he tested on.
#[cfg(windows)]
const DEFAULT_FACE: &CStr = c"Courier New";
/// On Linux, Liberation Mono, which has Courier New's metrics, so that a
/// clock lays out as it does on Windows.
#[cfg(not(windows))]
const DEFAULT_FACE: &CStr = c"Liberation Mono";

/// The GDI+ source's settings that the clock sets itself, and so leaves out of
/// its properties and defaults: `S_TEXT`, `S_USE_FILE`, `S_FILE`,
/// `S_CHATLOG_MODE` and `S_CHATLOG_LINES` in
/// `plugins/obs-text/gdiplus/obs-text.cpp`.
#[cfg(windows)]
const TEXT_OWN: [&CStr; 5] = [c"text", c"read_from_file", c"file", c"chatlog", c"chatlog_lines"];
/// The FreeType 2 source's: its text, whether it's from a file, the file, and
/// its chat log mode and lines (`ft2_source_properties` in
/// `text-freetype2.c`).
#[cfg(not(windows))]
const TEXT_OWN: [&CStr; 5] = [c"text", c"from_file", c"text_file", c"log_mode", c"log_lines"];

/// The longest text the clock shows, in bytes, with the NUL that ends it.
const SHOWN_MAX: usize = 256;

struct Clock {
    /// The private Text (GDI+), or null without obs-text. Set as the source
    /// is made, and released as it's destroyed.
    text: *mut sys::obs_source_t,
    /// The graphics thread's, once the source is made.
    ticking: Mutex<Ticking>,
}

struct Ticking {
    format: String,
    /// Whether the format's refusal was logged.
    refused: bool,
    /// UTC - `os_gettime_ns()`, as last paired.
    offset_ns: Option<i64>,
    shown: String,
}

fn own_setting(name: &CStr) -> bool {
    TEXT_OWN.contains(&name)
}

/// The format in a source's settings.
///
/// # Safety
///
/// `settings` must be the settings libobs passed.
unsafe fn format_of(settings: *mut sys::obs_data_t) -> String {
    // SAFETY: the caller's settings are alive, the name is terminated, and
    // libobs returns a terminated string, empty where there's none.
    unsafe { obs::string(sys::obs_data_get_string(settings, S_FORMAT.as_ptr())) }.unwrap_or_default()
}

/// The child's settings: the clock's, which are the GDI+ source's but for the
/// format, with what the clock sets itself turned off. Its text stays as the
/// last tick set it. The caller releases them.
///
/// # Safety
///
/// `settings` must be the settings libobs passed.
unsafe fn text_settings(settings: *mut sys::obs_data_t) -> *mut sys::obs_data_t {
    // SAFETY: the caller's settings are alive, the new ones are this
    // function's until it returns them, and each name is terminated.
    unsafe {
        let text = sys::obs_data_create();

        sys::obs_data_apply(text, settings);
        sys::obs_data_erase(text, S_FORMAT.as_ptr());
        sys::obs_data_set_bool(text, c"read_from_file".as_ptr(), false);
        sys::obs_data_set_bool(text, c"chatlog".as_ptr(), false);
        text
    }
}

fn tick(clock: &Clock) {
    if clock.text.is_null() {
        return;
    }
    let mut ticking = obs::lock(&clock.ticking);
    let ticking = &mut *ticking;

    // Paired on every frame, as the stamps are (hook.rs), so the clock
    // follows the system clock as NTP moves it. A failed pairing keeps the
    // last offset.
    if let Some(offset_ns) = clock::offset() {
        ticking.offset_ns = Some(offset_ns);
    }
    let Some(offset_ns) = ticking.offset_ns else {
        return;
    };
    // SAFETY: it takes no arguments, and reads the frame's time.
    let utc_ns = unsafe { sys::obs_get_video_frame_time() }.cast_signed().wrapping_add(offset_ns);

    let text = match clock_format::format(&ticking.format, utc_ns) {
        Some(text) if text.len() < SHOWN_MAX => text,
        _ => {
            if !ticking.refused {
                ticking.refused = true;
                obs::warning(&format!(
                    "a clock source's format, \"{}\", has a directive the C runtime refuses, or makes text too \
                     long, so it shows the format as written",
                    ticking.format
                ));
            }
            ticking.format[..ticking.format.floor_char_boundary(SHOWN_MAX - 1)].to_owned()
        }
    };

    if text == ticking.shown {
        return;
    }

    let c_text = obs::c_string(&text);

    ticking.shown = text;
    // SAFETY: the child is alive until the source is destroyed, which removes
    // this tick first. The settings are made, used and released here, and
    // both strings are terminated. libobs defers the update to the child's
    // own tick, so no GDI+ code runs here.
    unsafe {
        let settings = sys::obs_data_create();

        sys::obs_data_set_string(settings, c"text".as_ptr(), c_text.as_ptr());
        sys::obs_source_update(clock.text, settings);
        sys::obs_data_release(settings);
    }
}

/// libobs's tick callback: an entry point, on the graphics thread.
unsafe extern "C" fn on_tick(param: *mut c_void, _seconds: f32) {
    // SAFETY: param is the clock this callback was added with, which
    // destroy() frees only once the callback is removed.
    let clock = unsafe { &*param.cast::<Clock>() };

    diagnostics::guard((), || tick(clock));
}

unsafe extern "C" fn name(_type_data: *mut c_void) -> *const c_char {
    obs::text_ptr(c"ClockSource.Name")
}

unsafe extern "C" fn create(settings: *mut sys::obs_data_t, _source: *mut sys::obs_source_t) -> *mut c_void {
    let (format, text_settings) = diagnostics::guard((String::new(), ptr::null_mut()), || {
        // SAFETY: libobs passes the new source's settings.
        unsafe { (format_of(settings), text_settings(settings)) }
    });
    // SAFETY: both names are terminated, the settings are null or the ones
    // just made, and are released once the child has its own reference.
    let text = unsafe {
        let text = sys::obs_source_create_private(TEXT_ID.as_ptr(), c"ChronoTV Clock text".as_ptr(), text_settings);

        sys::obs_data_release(text_settings);
        text
    };

    if text.is_null() {
        obs::warning(&format!(
            "a clock source found no {} source to draw with, so it draws nothing",
            TEXT_ID.to_string_lossy()
        ));
    }

    let clock = Box::into_raw(Box::new(Clock {
        text,
        ticking: Mutex::new(Ticking { format, refused: false, offset_ns: None, shown: String::new() }),
    }));

    // After the rest, so that the first tick finds it whole. The module's
    // tick, not one of libobs's own, so that a clock created from inside a
    // tick callback has libobs skip nothing (chronotv_obs::ticks).
    //
    // SAFETY: the clock stays where it is until destroy() has removed the
    // tick.
    unsafe { obs::ticks::add(on_tick, clock.cast()) };
    clock.cast()
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    // Removing the tick waits for a pass that may be calling it, so none is
    // running once this returns.
    obs::ticks::remove(on_tick, data);
    // SAFETY: data is the clock create() made, with the tick it added, and
    // nothing uses either after this.
    unsafe {
        let clock = Box::from_raw(data.cast::<Clock>());

        sys::obs_source_release(clock.text);
    }
}

/// libobs defers it to the source's own tick, on the graphics thread, so it
/// never runs alongside `tick()`.
unsafe extern "C" fn update(data: *mut c_void, settings: *mut sys::obs_data_t) {
    // SAFETY: data is the clock create() made, alive until destroy().
    let clock = unsafe { &*data.cast::<Clock>() };

    diagnostics::guard((), || {
        let mut ticking = obs::lock(&clock.ticking);

        // SAFETY: libobs passes the source's settings.
        ticking.format = unsafe { format_of(settings) };
        ticking.refused = false;
        ticking.shown.clear();
        if !clock.text.is_null() {
            // SAFETY: libobs passes the source's settings, the child is alive
            // until destroy(), and its settings are made, used and released
            // here. Deferred too: no GDI+ code runs here.
            unsafe {
                let text_settings = text_settings(settings);

                sys::obs_source_update(clock.text, text_settings);
                sys::obs_data_release(text_settings);
            }
        }
    });
}

/// Copies the defaults of `from` into `to`, but for what the clock sets
/// itself.
///
/// # Safety
///
/// Both must be settings that are alive.
unsafe fn copy_defaults(to: *mut sys::obs_data_t, from: *mut sys::obs_data_t) {
    // SAFETY: the caller's settings are alive. Each item is alive from where
    // libobs hands it over until obs_data_item_next() takes it back, which
    // sets it to the next or to null; its name and default string are
    // terminated strings of its own; and each default object or array is a
    // new reference, released here.
    unsafe {
        let mut item = sys::obs_data_first(from);

        while !item.is_null() {
            let name = sys::obs_data_item_get_name(item);

            if sys::obs_data_item_has_default_value(item) && !own_setting(CStr::from_ptr(name)) {
                match sys::obs_data_item_gettype(item) {
                    sys::OBS_DATA_STRING => {
                        sys::obs_data_set_default_string(to, name, sys::obs_data_item_get_default_string(item));
                    }
                    sys::OBS_DATA_NUMBER if sys::obs_data_item_numtype(item) == sys::OBS_DATA_NUM_DOUBLE => {
                        sys::obs_data_set_default_double(to, name, sys::obs_data_item_get_default_double(item));
                    }
                    sys::OBS_DATA_NUMBER => {
                        sys::obs_data_set_default_int(to, name, sys::obs_data_item_get_default_int(item));
                    }
                    sys::OBS_DATA_BOOLEAN => {
                        sys::obs_data_set_default_bool(to, name, sys::obs_data_item_get_default_bool(item));
                    }
                    sys::OBS_DATA_OBJECT => {
                        let object = sys::obs_data_item_get_default_obj(item);

                        sys::obs_data_set_default_obj(to, name, object);
                        sys::obs_data_release(object);
                    }
                    sys::OBS_DATA_ARRAY => {
                        let array = sys::obs_data_item_get_default_array(item);

                        sys::obs_data_set_default_array(to, name, array);
                        sys::obs_data_array_release(array);
                    }
                    _ => {}
                }
            }
            sys::obs_data_item_next(&mut item);
        }
    }
}

/// The GDI+ source's default font, in [`DEFAULT_FACE`]: its size and the rest
/// stay the GDI+ source's. The object is the one `obs_get_source_defaults()`
/// made for this call alone, so changing it changes no other source's.
///
/// # Safety
///
/// `settings` must be settings that are alive.
unsafe fn default_face(settings: *mut sys::obs_data_t) {
    // SAFETY: the caller's settings are alive, each name is terminated, and
    // the font is null or a new reference, released here.
    unsafe {
        let font = sys::obs_data_get_default_obj(settings, S_FONT.as_ptr());

        if !font.is_null() {
            sys::obs_data_set_default_string(font, c"face".as_ptr(), DEFAULT_FACE.as_ptr());
        }
        sys::obs_data_release(font);
    }
}

unsafe extern "C" fn defaults(settings: *mut sys::obs_data_t) {
    // The GDI+ source's own defaults, made by its code.
    //
    // SAFETY: the ID is terminated; libobs returns null or new settings.
    let text = unsafe { sys::obs_get_source_defaults(TEXT_ID.as_ptr()) };

    diagnostics::guard((), || {
        let format = obs::c_string(clock_format::DEFAULT_FORMAT);

        // SAFETY: libobs passes the settings to fill in, the GDI+ source's
        // are alive until released below, and both strings are terminated.
        unsafe {
            if !text.is_null() {
                copy_defaults(settings, text);
            }
            default_face(settings);
            sys::obs_data_set_default_string(settings, S_FORMAT.as_ptr(), format.as_ptr());
        }
    });
    // SAFETY: null or the reference taken above.
    unsafe { sys::obs_data_release(text) };
}

/// The format, then the GDI+ source's properties, but for what the clock sets
/// itself, in a group: libobs adds properties only at the end, and finds and
/// calls back those in a group as it does the rest (`obs_properties_get()`,
/// `obs_property_modified()`).
///
/// # Safety
///
/// `text` must be null or properties that are the caller's to give away.
unsafe fn properties_with(text: *mut sys::obs_properties_t) -> *mut sys::obs_properties_t {
    // SAFETY: the new properties are this function's until it returns them,
    // every name and text is terminated, and the group takes the caller's
    // properties.
    unsafe {
        let properties = sys::obs_properties_create();
        let format = sys::obs_properties_add_text(
            properties,
            S_FORMAT.as_ptr(),
            obs::text_ptr(c"ClockSource.Format"),
            sys::OBS_TEXT_DEFAULT,
        );

        sys::obs_property_set_long_description(format, obs::text_ptr(c"ClockSource.FormatHelp"));
        if !text.is_null() {
            for own in TEXT_OWN {
                sys::obs_properties_remove_by_name(text, own.as_ptr());
            }
            sys::obs_properties_add_group(
                properties,
                S_STYLE.as_ptr(),
                obs::text_ptr(c"ClockSource.Style"),
                sys::OBS_GROUP_NORMAL,
                text,
            );
        }
        properties
    }
}

unsafe extern "C" fn properties(data: *mut c_void) -> *mut sys::obs_properties_t {
    // SAFETY: data is null or the clock create() made, alive until destroy().
    let child = unsafe { data.cast::<Clock>().as_ref() }.map_or(ptr::null_mut(), |clock| clock.text);
    // The GDI+ source's own, made by its code: its child's, which know its
    // file, or its type's.
    //
    // SAFETY: the child is alive until destroy(), and the ID is terminated.
    let text = unsafe {
        if child.is_null() {
            sys::obs_get_source_properties(TEXT_ID.as_ptr())
        } else {
            sys::obs_source_properties(child)
        }
    };

    // SAFETY: the GDI+ source's properties are this call's to give away.
    diagnostics::guard(ptr::null_mut(), || unsafe { properties_with(text) })
}

// These only call the GDI+ source, so they stay outside the crash filter.

unsafe extern "C" fn render(data: *mut c_void, _effect: *mut sys::gs_effect_t) {
    // SAFETY: data is the clock create() made, alive until destroy(), and so
    // is its child.
    unsafe {
        let clock = &*data.cast::<Clock>();

        if !clock.text.is_null() {
            sys::obs_source_video_render(clock.text);
        }
    }
}

unsafe extern "C" fn width(data: *mut c_void) -> u32 {
    // SAFETY: as in render().
    unsafe {
        let clock = &*data.cast::<Clock>();

        if clock.text.is_null() { 0 } else { sys::obs_source_get_width(clock.text) }
    }
}

unsafe extern "C" fn height(data: *mut c_void) -> u32 {
    // SAFETY: as in render().
    unsafe {
        let clock = &*data.cast::<Clock>();

        if clock.text.is_null() { 0 } else { sys::obs_source_get_height(clock.text) }
    }
}

/// Registers the source with libobs, as the module loads.
pub fn register() {
    let info = sys::obs_source_info {
        id: c"chronotv_clock".as_ptr(),
        type_: sys::OBS_SOURCE_TYPE_INPUT,
        // The GDI+ source's flags, which it draws by.
        output_flags: sys::OBS_SOURCE_VIDEO | sys::OBS_SOURCE_CUSTOM_DRAW | sys::OBS_SOURCE_SRGB,
        icon_type: sys::OBS_ICON_TYPE_TEXT,
        get_name: Some(name),
        create: Some(create),
        destroy: Some(destroy),
        update: Some(update),
        get_defaults: Some(defaults),
        get_properties: Some(properties),
        video_render: Some(render),
        get_width: Some(width),
        get_height: Some(height),
        ..Default::default()
    };

    // SAFETY: libobs copies the info, as much of it as the size says, and
    // the ID it keeps a pointer to is static. obs_register_source() is this
    // call, as a macro.
    unsafe { sys::obs_register_source_s(&raw const info, size_of::<sys::obs_source_info>()) };
}
