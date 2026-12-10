// SPDX-License-Identifier: AGPL-3.0-or-later

//! Transactions, which count what happened: a stream, a custom action, an
//! installation. And contexts, which say what every event that follows
//! happened in.

use std::ptr::NonNull;

use crate::value::{self, Value};
use crate::{on, raw, sys};

/// A value of a transaction or a context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Data<'a> {
    Text(&'a str),
    Flag(bool),
    Count(u64),
    Int(i64),
    Reals(&'a [f64]),
}

impl<'a> From<&'a str> for Data<'a> {
    fn from(text: &'a str) -> Self {
        Self::Text(text)
    }
}

impl From<bool> for Data<'_> {
    fn from(flag: bool) -> Self {
        Self::Flag(flag)
    }
}

impl From<u64> for Data<'_> {
    fn from(count: u64) -> Self {
        Self::Count(count)
    }
}

impl From<i64> for Data<'_> {
    fn from(int: i64) -> Self {
        Self::Int(int)
    }
}

impl<'a> From<&'a [f64]> for Data<'a> {
    fn from(reals: &'a [f64]) -> Self {
        Self::Reals(reals)
    }
}

impl Data<'_> {
    fn value(self) -> Value {
        match self {
            Self::Text(text) => value::text(text),
            Self::Flag(flag) => value::flag(flag),
            Self::Count(count) => value::count(count),
            Self::Int(int) => value::int(int),
            Self::Reals(reals) => {
                let list = value::list();

                for &real in reals {
                    value::append(list, value::real(real));
                }
                list
            }
        }
    }
}

/// How a transaction ended, among Sentry's span statuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Cancelled,
    FailedPrecondition,
    Unimplemented,
    InternalError,
}

impl Status {
    const fn sdk(self) -> sys::sentry_span_status_t {
        match self {
            Self::Ok => sys::SENTRY_SPAN_STATUS_OK,
            Self::Cancelled => sys::SENTRY_SPAN_STATUS_CANCELLED,
            Self::FailedPrecondition => sys::SENTRY_SPAN_STATUS_FAILED_PRECONDITION,
            Self::Unimplemented => sys::SENTRY_SPAN_STATUS_UNIMPLEMENTED,
            Self::InternalError => sys::SENTRY_SPAN_STATUS_INTERNAL_ERROR,
        }
    }
}

/// A transaction under way, or nothing, where diagnostics were off as it
/// began: then everything here does nothing. Dropped without [`end`], it's
/// sent without a status.
///
/// [`end`]: Transaction::end
#[derive(Debug, Default)]
pub struct Transaction(Option<NonNull<sys::sentry_transaction_t>>);

// SAFETY: the SDK counts a transaction's references atomically, and sends it
// from whichever thread finishes it. This holds the only reference there is
// outside the SDK, and changes the transaction only through `&mut`.
unsafe impl Send for Transaction {}

/// Starts a transaction.
pub fn begin(name: &str, operation: &str) -> Transaction {
    if !on() {
        return Transaction(None);
    }
    let (name, name_len) = raw(name);
    let (operation, operation_len) = raw(operation);

    // SAFETY: the SDK copies both strings, and takes the context it made and
    // the null in place of a sampling context.
    Transaction(unsafe {
        let context = sys::sentry_transaction_context_new_n(name, name_len, operation, operation_len);

        if context.is_null() { None } else { NonNull::new(sys::sentry_transaction_start(context, value::null())) }
    })
}

impl Transaction {
    /// Sets `key` to `value`.
    pub fn set<'a>(&mut self, key: &str, value: impl Into<Data<'a>>) {
        if let Some(transaction) = self.0 {
            let (key, key_len) = raw(key);

            // SAFETY: a transaction the SDK started and hasn't finished; it
            // copies the key and takes the value.
            unsafe { sys::sentry_transaction_set_data_n(transaction.as_ptr(), key, key_len, value.into().value()) };
        }
    }

    /// Finishes the transaction with `status`, and sends it.
    pub fn end(mut self, status: Status) {
        if let Some(transaction) = self.0.take() {
            // SAFETY: a transaction the SDK started, which finishing takes.
            unsafe {
                sys::sentry_transaction_set_status(transaction.as_ptr(), status.sdk());
                sys::sentry_transaction_finish(transaction.as_ptr());
            }
        }
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if let Some(transaction) = self.0.take() {
            // SAFETY: a transaction the SDK started, which finishing takes:
            // the SDK has no other call that gives one back.
            unsafe { sys::sentry_transaction_finish(transaction.as_ptr()) };
        }
    }
}

/// What every event that follows happened in, as its context `name`.
pub fn context(name: &str, fields: &[(&str, Data<'_>)]) {
    if !on() {
        return;
    }
    let object = value::object();
    let (name, name_len) = raw(name);

    for &(key, data) in fields {
        value::set(object, key, data.value());
    }
    // SAFETY: the SDK copies the name and takes the object.
    unsafe { sys::sentry_set_context_n(name, name_len, object) };
}
