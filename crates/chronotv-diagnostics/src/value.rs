// SPDX-License-Identifier: AGPL-3.0-or-later

//! sentry-native's values, made from Rust's. A value comes only from the SDK,
//! which counts its references, checks what kind it is before it reads it,
//! and copies every string it's handed with its length: so these are safe
//! with any value and any text.

use std::ffi::c_int;

use crate::sys;

pub(crate) type Value = sys::sentry_value_t;

pub(crate) fn null() -> Value {
    // SAFETY: as the module says, for this and every call below.
    unsafe { sys::sentry_value_new_null() }
}

pub(crate) fn text(text: &str) -> Value {
    unsafe { sys::sentry_value_new_string_n(text.as_ptr().cast(), text.len()) }
}

pub(crate) fn flag(flag: bool) -> Value {
    unsafe { sys::sentry_value_new_bool(c_int::from(flag)) }
}

pub(crate) fn int(int: i64) -> Value {
    unsafe { sys::sentry_value_new_int64(int) }
}

pub(crate) fn count(count: u64) -> Value {
    unsafe { sys::sentry_value_new_uint64(count) }
}

pub(crate) fn real(real: f64) -> Value {
    unsafe { sys::sentry_value_new_double(real) }
}

pub(crate) fn object() -> Value {
    unsafe { sys::sentry_value_new_object() }
}

pub(crate) fn list() -> Value {
    unsafe { sys::sentry_value_new_list() }
}

/// Sets `key` of `object` to `value`, which it takes.
pub(crate) fn set(object: Value, key: &str, value: Value) {
    unsafe {
        sys::sentry_value_set_by_key_n(object, key.as_ptr().cast(), key.len(), value);
    }
}

/// `key` of `object`, borrowed from it, or null.
pub(crate) fn get(object: Value, key: &str) -> Value {
    unsafe { sys::sentry_value_get_by_key_n(object, key.as_ptr().cast(), key.len()) }
}

/// Appends `value` to `list`, which takes it.
pub(crate) fn append(list: Value, value: Value) {
    unsafe {
        sys::sentry_value_append(list, value);
    }
}
