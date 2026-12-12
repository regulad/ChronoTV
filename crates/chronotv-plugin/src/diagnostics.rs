// SPDX-License-Identifier: AGPL-3.0-or-later

//! On Linux, ChronoTV sends no diagnostics (AGENTS.md, "Diagnostics"): its
//! diagnostics are sentry-native's Windows build, behind C's `__try` and
//! `__except` (`chronotv-diagnostics`). This stands in for that crate with
//! the calls the plugin makes of it, so that the plugin's code is the same on
//! both: a panic at an entry point still stops there and goes to OBS's log,
//! and nothing else is done.

use std::convert::Infallible;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::Once;

/// What starting takes, as `chronotv-diagnostics` takes it. The plugin fills
/// it in as it does on Windows, and nothing here reads it.
#[allow(dead_code)]
pub struct Options<'a> {
    pub dsn: &'a str,
    pub release: &'a str,
    pub environment: &'a str,
    pub database: &'a Path,
    pub log: Option<fn(&str)>,
    /// There's no transport to give.
    pub transport: Option<Infallible>,
}

/// How a transaction ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Unimplemented,
    InternalError,
}

/// A transaction that goes nowhere.
#[derive(Debug, Default)]
pub struct Transaction;

impl Transaction {
    pub fn set<T>(&mut self, _key: &str, _value: T) {}

    pub fn end(self, _status: Status) {}
}

/// Runs `body` as an entry point into ChronoTV's code, and returns what it
/// returns, or `default` where it panics: a panic can't unwind into OBS's C.
pub fn guard<R, F: FnOnce() -> R>(default: R, body: F) -> R {
    panic::catch_unwind(AssertUnwindSafe(body)).unwrap_or(default)
}

/// Has every panic say what and where to `log`, once for the process's run.
pub fn report_panics(log: fn(&str)) {
    static ONCE: Once = Once::new();

    ONCE.call_once(|| {
        let previous = panic::take_hook();

        panic::set_hook(Box::new(move |info| {
            previous(info);
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("a panic without a message");
            match info.location() {
                Some(place) => log(&format!("panicked: {message}, at {}:{}", place.file(), place.line())),
                None => log(&format!("panicked: {message}")),
            }
        }));
    });
}

pub fn start(_options: Options<'_>) -> bool {
    false
}

pub fn stop() {}

/// Why diagnostics are off, for the log.
pub fn state(_dsn: &str) -> &'static str {
    "ChronoTV sends no diagnostics on Linux"
}

pub fn session() {}

pub fn warning(_text: &str) {}

pub fn error(_text: &str) {}

pub fn tag(_key: &str, _value: &str) {}

pub fn untag(_key: &str) {}

pub fn begin(_name: &str, _operation: &str) -> Transaction {
    Transaction
}
