// SPDX-License-Identifier: AGPL-3.0-or-later

//! What's taken out of an event before it's sent.

use std::ffi::{CStr, c_void};

use crate::sys;
use crate::value;

/// The fields of a module the SDK lists in `debug_meta`.
const IMAGE_KEYS: [&str; 8] =
    ["type", "arch", "image_addr", "image_size", "code_file", "code_id", "debug_file", "debug_id"];

/// Cuts the paths of the modules an event lists to their file names. The
/// SDK's list is shared and frozen, so it's rebuilt, each module copied field
/// by field, as Warlock's `before_send` does.
pub(crate) unsafe extern "C" fn before_send(
    event: sys::sentry_value_t,
    _hint: *mut sys::sentry_hint_t,
    _data: *mut c_void,
) -> sys::sentry_value_t {
    let images = value::get(value::get(event, "debug_meta"), "images");
    // SAFETY: the SDK's own values, here and below, which it checks the kind
    // of before it reads them; a value's string is its own, terminated, and
    // empty for a value that isn't one.
    let count = unsafe { sys::sentry_value_get_length(images) };
    if count == 0 {
        return event;
    }

    let rebuilt = value::list();
    for index in 0..count {
        let image = unsafe { sys::sentry_value_get_by_index(images, index) };
        let copy = value::object();

        for key in IMAGE_KEYS {
            let field = value::get(image, key);

            if unsafe { sys::sentry_value_is_null(field) } != 0 {
                continue;
            }
            if matches!(key, "code_file" | "debug_file") {
                let path = unsafe { CStr::from_ptr(sys::sentry_value_as_string(field)) }.to_bytes();
                let name = path.rsplit(|&byte| byte == b'\\' || byte == b'/').next().unwrap_or(path);

                value::set(copy, key, unsafe { sys::sentry_value_new_string_n(name.as_ptr().cast(), name.len()) });
            } else {
                value::set(copy, key, unsafe { sys::sentry_value_incref(field) });
            }
        }
        value::append(rebuilt, copy);
    }

    let meta = value::object();
    value::set(meta, "images", rebuilt);
    value::set(event, "debug_meta", meta);
    event
}
