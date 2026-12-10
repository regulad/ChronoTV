// SPDX-License-Identifier: AGPL-3.0-or-later

//! The plugin's warnings over OBS's window: the clock's
//! (`timesync_warning.rs`), the stream codec's (`hook.rs`), and a receiver
//! source's whose stream comes too late (`receiver_source.rs`).

use std::ffi::{CStr, c_void};
use std::sync::{Mutex, mpsc};
use std::thread;

use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};

use crate::{diagnostics, obs, sys};

struct Dialog {
    /// The text's key in the plugin's locale.
    key: &'static CStr,
    /// What stands for `%1`, `%2` and on in the text, in order.
    args: Vec<String>,
}

/// A thread that a dialog asked for on OBS's UI thread is queued from. OBS's
/// UI task handler runs a task queued from the UI thread at once
/// (`ui_task_handler` in `UI/obs-app.cpp`: `QMetaObject::invokeMethod` with
/// `Qt::AutoConnection`), so the dialog's modal loop would hold up whatever
/// asked for it: the codec warning held the stream back, as it was starting,
/// until the dialog was dismissed (Windows Sandbox, 2026-12-07).
struct Hop {
    dialogs: mpsc::Sender<Box<Dialog>>,
    thread: thread::JoinHandle<()>,
}

static HOP: Mutex<Option<Hop>> = Mutex::new(None);

/// A task on OBS's UI thread, so an entry point: under the diagnostics' crash
/// filter, but for `MessageBoxW`, which runs OBS's windows while it waits.
unsafe extern "C" fn show(param: *mut c_void) {
    // SAFETY: param is the dialog that queue() gave up to this task.
    let dialog = unsafe { Box::from_raw(param.cast::<Dialog>()) };
    let texts = diagnostics::guard(None, || {
        let mut body = obs::text(dialog.key);

        for (i, arg) in dialog.args.iter().enumerate() {
            body = body.replace(&format!("%{}", i + 1), arg);
        }
        // SAFETY: it takes no arguments, and returns OBS's main window's
        // handle, or null.
        let window = unsafe { sys::obs_frontend_get_main_window_handle() };

        Some((window, obs::wide(&body), obs::wide(&obs::text(c"Warning.Title"))))
    });

    if let Some((window, body, title)) = texts {
        // SAFETY: the window is OBS's or null, for no owner, and both texts
        // are terminated.
        unsafe { MessageBoxW(window.cast(), body.as_ptr(), title.as_ptr(), MB_OK | MB_ICONWARNING) };
    }
}

fn queue(dialog: Box<Dialog>) {
    // SAFETY: show() takes the dialog back, on the UI thread, which OBS runs
    // until after it has unloaded its modules' callers.
    unsafe { sys::obs_queue_task(sys::OBS_TASK_UI, Some(show), Box::into_raw(dialog).cast(), false) };
}

/// The hop's thread: each dialog it's sent, queued to the UI thread, until
/// [`stop`] hangs up.
fn hop(dialogs: &mpsc::Receiver<Box<Dialog>>) {
    for dialog in dialogs {
        // An entry point, as each task on a thread of the plugin's is.
        diagnostics::guard((), || queue(dialog));
    }
}

fn start_hop() -> Option<Hop> {
    let (dialogs, queued) = mpsc::channel();
    let thread = thread::Builder::new().name("chronotv: dialogs".to_owned()).spawn(move || hop(&queued)).ok()?;

    Some(Hop { dialogs, thread })
}

/// Warns over OBS's window with the locale's text for `key`, in which `args`
/// stand for `%1`, `%2` and on. It returns at once, whichever thread asks.
pub fn warn(key: &'static CStr, args: &[&str]) {
    let mut dialog = Box::new(Dialog { key, args: args.iter().map(|&arg| arg.to_owned()).collect() });

    // SAFETY: it takes a task type, and reads which thread this is.
    if unsafe { sys::obs_in_task_thread(sys::OBS_TASK_UI) } {
        let mut hop = obs::lock(&HOP);

        if hop.is_none() {
            *hop = start_hop();
        }
        if let Some(hop) = hop.as_ref() {
            match hop.dialogs.send(dialog) {
                Ok(()) => return,
                Err(mpsc::SendError(unsent)) => dialog = unsent,
            }
        }
    }
    // From another thread, queued; without the hop's thread, at once.
    queue(dialog);
}

/// Ends the hop's thread, once it has queued what it was sent.
pub fn stop() {
    let hop = obs::lock(&HOP).take();

    if let Some(Hop { dialogs, thread }) = hop {
        drop(dialogs);
        // A panic in it was caught and reported where it happened.
        let _ = thread.join();
    }
}
