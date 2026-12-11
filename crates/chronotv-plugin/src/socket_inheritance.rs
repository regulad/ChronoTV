// SPDX-License-Identifier: AGPL-3.0-or-later

//! Keeps libsrt's sockets out of the processes OBS starts, which OBS passes
//! every inheritable handle on to (AGENTS.md, "Receiving").
//!
//! This is a workaround for <https://github.com/obsproject/obs-studio/issues/13506>.
//!
//! OBS starts a recording's muxer, `obs-ffmpeg-mux.exe`, with every
//! inheritable handle of its own: `os_process_pipe_create` in
//! `libobs/util/pipe-windows.c` passes `CreateProcessW` true for
//! `bInheritHandles`, with no list of the handles meant. A socket that
//! Winsock's `socket()` makes is inheritable. So the muxer holds a copy of
//! each socket open as the recording starts, and keeps its port bound after
//! the socket is closed, until the recording stops: an SRT listener, the
//! receiver source or OBS's own Media Source, can't listen on its port again
//! after a sender leaves, and every caller after is refused.
//!
//! libsrt (`srt.dll`, which FFmpeg's `avformat` loads) makes its sockets with
//! Winsock's `socket`, which it imports by ordinal, 23. As the plugin loads,
//! [`start`] puts [`socket_not_inherited`] in that import's slot, as the
//! disciplined clock stands in for libobs's import of QPC (`chronotv-imports`):
//! the same socket, made not to be inherited. It stays for the life of the
//! process, with this module pinned, and covers every user of libsrt in OBS,
//! OBS's own SRT output and Media Source among them.

use std::ptr;

use chronotv_imports::Slot;
use windows_sys::Win32::Networking::WinSock::{SOCKET, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSASocketW};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::w;

use crate::{disciplined_clock, obs};

/// Winsock's ordinal for `socket`, by which libsrt imports it.
const SOCKET_ORDINAL: u16 = 23;

/// What `socket` takes and returns.
type Socket = unsafe extern "system" fn(af: i32, kind: i32, protocol: i32) -> SOCKET;

/// Winsock's `socket`, but for a socket that no process OBS starts inherits.
/// `socket()` makes a socket for overlapped I/O, as `WSASocketW` does with
/// `WSA_FLAG_OVERLAPPED` and no protocol information (Microsoft Learn,
/// "socket function"); `WSA_FLAG_NO_HANDLE_INHERIT` makes it non-inheritable
/// (Microsoft Learn, "WSASocketW function").
unsafe extern "system" fn socket_not_inherited(af: i32, kind: i32, protocol: i32) -> SOCKET {
    // SAFETY: no protocol information, no group, and Winsock's own flags.
    unsafe { WSASocketW(af, kind, protocol, ptr::null(), 0, WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT) }
}

/// Puts [`socket_not_inherited`] in the slot of libsrt's import of `socket`.
fn install() -> Result<(), String> {
    // SAFETY: the names are terminated. FFmpeg's avformat, which this module
    // imports, loaded srt.dll, and Winsock with it, before this module ran.
    let (srt, winsock) = unsafe { (GetModuleHandleW(w!("srt.dll")), GetModuleHandleW(w!("ws2_32.dll"))) };
    if srt.is_null() || winsock.is_null() {
        return Err("srt.dll or ws2_32.dll isn't loaded under that name".to_owned());
    }
    // SAFETY: Winsock is loaded, and the name is terminated.
    let socket = unsafe { GetProcAddress(winsock, c"socket".as_ptr().cast()) }.ok_or("ws2_32.dll exports no socket")?;
    // SAFETY: srt.dll stays loaded for as long as this module runs.
    let slot = unsafe { Slot::find_ordinal(srt, c"WS2_32.dll", SOCKET_ORDINAL) }
        .ok_or("srt.dll doesn't import Winsock's socket by its ordinal")?;
    if slot.get() != socket as usize {
        return Err("srt.dll's import of socket holds something other than Winsock's".to_owned());
    }
    if !disciplined_clock::pin() {
        return Err("this module couldn't be kept loaded".to_owned());
    }
    // SAFETY: socket_not_inherited() has socket()'s type, and this module is
    // pinned.
    unsafe { slot.replace(socket_not_inherited as Socket as usize) }
        .map_err(|error| format!("its slot couldn't be written: {error}"))?;
    Ok(())
}

/// Keeps libsrt's sockets from now on out of the processes OBS starts.
pub fn start() {
    match install() {
        Ok(()) => obs::info(
            "libsrt's sockets are no longer inherited by the processes OBS starts, so a recording's muxer doesn't hold \
             an SRT listener's port (obsproject/obs-studio#13506)",
        ),
        Err(why) => obs::warning(&format!(
            "libsrt's sockets stay inheritable, so an SRT listener can't listen on its port again during a recording \
             (obsproject/obs-studio#13506): {why}"
        )),
    }
}
