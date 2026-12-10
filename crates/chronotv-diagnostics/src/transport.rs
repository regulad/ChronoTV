// SPDX-License-Identifier: AGPL-3.0-or-later

//! A transport in place of WinHTTP, for the tests: it keeps what would be
//! sent instead of sending it.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::panic::{self, AssertUnwindSafe};
use std::ptr::NonNull;
use std::slice;

use crate::sys;

/// What takes each envelope, serialized.
type Sink = Box<dyn Fn(&[u8]) + Send + Sync>;

/// Where what's sent goes instead of Sentry.
pub struct Transport(NonNull<sys::sentry_transport_t>);

impl Transport {
    /// A transport that hands `sink` each envelope, as it would be sent, and
    /// sends nothing. `None` if the SDK can't make one.
    pub fn capture(sink: impl Fn(&[u8]) + Send + Sync + 'static) -> Option<Self> {
        // SAFETY: the SDK makes the transport, and frees the sink with it,
        // through free_sink().
        unsafe {
            let transport = NonNull::new(sys::sentry_transport_new(Some(send)))?;
            let sink: *mut Sink = Box::into_raw(Box::new(Box::new(sink)));

            sys::sentry_transport_set_state(transport.as_ptr(), sink.cast());
            sys::sentry_transport_set_free_func(transport.as_ptr(), Some(free_sink));
            Some(Self(transport))
        }
    }

    /// The SDK's transport, for the SDK to take.
    pub(crate) fn into_raw(self) -> *mut sys::sentry_transport_t {
        ManuallyDrop::new(self).0.as_ptr()
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        // SAFETY: a transport the SDK made, and never took.
        unsafe { sys::sentry_transport_free(self.0.as_ptr()) };
    }
}

unsafe extern "C" fn send(envelope: *mut sys::sentry_envelope_t, state: *mut c_void) {
    let mut length = 0;

    // SAFETY: the SDK hands a transport's send function an envelope to take,
    // and the state capture() set, a Sink.
    unsafe {
        let text = sys::sentry_envelope_serialize(envelope, &raw mut length);

        if !text.is_null() && !state.is_null() {
            let sink = &*state.cast::<Sink>();
            let text = slice::from_raw_parts(text.cast::<u8>(), length);
            // A panic can't cross into the SDK's C.
            let _ = panic::catch_unwind(AssertUnwindSafe(|| sink(text)));
        }
        sys::sentry_free(text.cast());
        sys::sentry_envelope_free(envelope);
    }
}

unsafe extern "C" fn free_sink(state: *mut c_void) {
    if !state.is_null() {
        // SAFETY: the Sink that capture() boxed, freed once, with its
        // transport.
        drop(unsafe { Box::from_raw(state.cast::<Sink>()) });
    }
}
