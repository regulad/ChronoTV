// SPDX-License-Identifier: AGPL-3.0-or-later

//! sentry-native's declarations, as bindgen reads them from
//! `third_party/sentry-native/include/sentry.h` (`build.rs`): only the
//! functions this crate calls, and the types they take.

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code)]
#![allow(clippy::all)]

include!(concat!(env!("OUT_DIR"), "/sentry.rs"));
