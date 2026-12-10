// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the actions ask of Windows, and change in it: the processor, the
//! temporary folder, Windows Time's settings in the registry, its service,
//! and w32tm (AGENTS.md, "Keeping the clock accurate" and "Building"). What
//! is written where, and what's said of it, is for `actions.rs`, `profile.rs`
//! and `report.rs`: this only does it, and says how Windows answered.
//!
//! Everything from [`set_number`] down changes the computer it runs on, and
//! takes the rights of the deferred actions, which run as SYSTEM. None of it
//! is ever to run in a test.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_NOT_ACTIVE, ERROR_SUCCESS, GetLastError, HANDLE,
    HANDLE_FLAG_INHERIT, MAX_PATH, SetHandleInformation, WAIT_OBJECT_0, WIN32_ERROR,
};
use windows_sys::Win32::Globalization::{CP_OEMCP, MultiByteToWideChar};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{GetTempPath2W, ReadFile};
use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RegSetKeyValueW};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatus, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_AUTO_START,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_TRIGGER_INFO, SERVICE_CONTROL_STOP, SERVICE_FAILURE_ACTIONSW,
    SERVICE_NO_CHANGE, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_TRIGGER_INFO, StartServiceW,
};
use windows_sys::Win32::System::SystemInformation::{
    GetSystemDirectoryW, IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_UNKNOWN,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, GetCurrentProcess, GetExitCodeProcess, IsProcessorFeaturePresent,
    IsWow64Process2, PF_AVX2_INSTRUCTIONS_AVAILABLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};
use windows_sys::core::{BOOL, w};

use crate::report::NotRun;
use crate::{profile, wide};

/// Why the call this thread just made failed.
fn last_error() -> WIN32_ERROR {
    // SAFETY: it takes no arguments, and only reads what this thread's last
    // call left.
    unsafe { GetLastError() }
}

/// What a call that returns whether it succeeded says: nothing, or why it
/// failed. Nothing may run between the call and this.
fn done(succeeded: BOOL) -> Result<(), WIN32_ERROR> {
    if succeeded != 0 { Ok(()) } else { Err(last_error()) }
}

/// Whether the processor has AVX2, which the plugin is compiled for (AGENTS.md,
/// "Building"). On an Arm PC it's the answer for the processor that Windows'
/// x64 emulation shows this DLL, so [`native_machine`] is asked too.
pub(crate) fn has_avx2() -> bool {
    // Documented for Windows 10 2004 and later, which Windows 11 is.
    //
    // SAFETY: it takes any feature's number.
    unsafe { IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE) != 0 }
}

/// The PC's own machine, an `IMAGE_FILE_MACHINE_*`, or why Windows wouldn't
/// say. On an Arm PC, this DLL runs under Windows' x64 emulation, which shows
/// it the processor it emulates, AVX2 included from Windows 11 24H2 on; only
/// `IsWow64Process2` reports the PC's own (Microsoft Learn, "How emulation
/// works on Arm" and "Adjust emulation settings on Arm").
pub(crate) fn native_machine() -> Result<IMAGE_FILE_MACHINE, WIN32_ERROR> {
    let (mut process, mut native) = (IMAGE_FILE_MACHINE_UNKNOWN, IMAGE_FILE_MACHINE_UNKNOWN);
    // SAFETY: it takes no arguments, and returns a pseudo-handle, which
    // isn't to be closed.
    let this = unsafe { GetCurrentProcess() };

    // SAFETY: this process's handle, and two locals of the type the function
    // writes.
    done(unsafe { IsWow64Process2(this, &mut process, &mut native) })?;
    Ok(native)
}

/// Room for the temporary folder, in UTF-16 code units: `MAX_PATH` and a
/// terminator, the most `GetTempPath2W` returns (Microsoft Learn).
const TEMP_UNITS: u32 = MAX_PATH + 1;

/// The temporary folder of the account this runs as, with its closing
/// backslash and no terminator: `C:\Windows\SystemTemp\` for SYSTEM, which
/// the deferred actions run as. `None` if Windows wouldn't give it.
pub(crate) fn temp_folder() -> Option<Vec<u16>> {
    let mut path = [0u16; TEMP_UNITS as usize];
    // SAFETY: path is writable for the code units it's said to hold.
    let length = unsafe { GetTempPath2W(TEMP_UNITS, path.as_mut_ptr()) } as usize;

    // 0 is a failure, and more than fits is the room a longer one needs.
    (length != 0 && length < path.len()).then(|| path[..length].to_vec())
}

/// Sets `name` under `HKEY_LOCAL_MACHINE\key` to `data`, of the type `kind`.
fn set_value(key: &str, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<(), WIN32_ERROR> {
    let (key, name) = (wide(key), wide(name));
    let size = u32::try_from(data.len()).unwrap_or(u32::MAX);

    // SAFETY: the key's and the value's names are terminated, and data is
    // readable for the bytes it's said to hold, or fewer.
    match unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), kind, data.as_ptr().cast(), size) }
    {
        ERROR_SUCCESS => Ok(()),
        error => Err(error),
    }
}

/// Sets `name` under `HKEY_LOCAL_MACHINE\key` to the number `value`, or says
/// why it couldn't.
pub(crate) fn set_number(key: &str, name: &str, value: u32) -> Result<(), WIN32_ERROR> {
    set_value(key, name, REG_DWORD, &value.to_ne_bytes())
}

/// Sets `name` under `HKEY_LOCAL_MACHINE\key` to the string `value`, or says
/// why it couldn't.
pub(crate) fn set_text(key: &str, name: &str, value: &str) -> Result<(), WIN32_ERROR> {
    // With its terminator, as a string in the registry has one.
    let data: Vec<u8> = wide(value).into_iter().flat_map(u16::to_ne_bytes).collect();

    set_value(key, name, REG_SZ, &data)
}

/// A handle of the service control manager's, closed as it's dropped.
struct ServiceHandle(SC_HANDLE);

impl ServiceHandle {
    /// The handle an open returned, or why it returned none. Nothing may run
    /// between the open and this.
    fn new(handle: SC_HANDLE) -> Result<Self, WIN32_ERROR> {
        if handle.is_null() { Err(last_error()) } else { Ok(Self(handle)) }
    }
}

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is open, since it isn't null, and nothing uses
        // it after this.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// This computer's service control manager.
pub(crate) struct Manager(ServiceHandle);

impl Manager {
    /// Connects to it, or says why it couldn't.
    pub(crate) fn connect() -> Result<Self, WIN32_ERROR> {
        // SAFETY: null names are this computer's and its active database's.
        ServiceHandle::new(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) }).map(Self)
    }

    /// Opens Windows Time's service with the rights `access` (`SERVICE_*`),
    /// or says why it couldn't.
    pub(crate) fn windows_time(&self, access: u32) -> Result<Service, WIN32_ERROR> {
        // SAFETY: the manager is open, and the service's name is terminated.
        ServiceHandle::new(unsafe { OpenServiceW(self.0.0, w!("W32Time"), access) }).map(Service)
    }
}

/// Windows Time's service, open with the rights it was asked for: a call
/// that takes another fails, and says so.
pub(crate) struct Service(ServiceHandle);

impl Service {
    /// Makes it start with Windows (`SERVICE_AUTO_START`), and leaves the
    /// rest of its configuration as it is.
    pub(crate) fn start_with_windows(&self) -> Result<(), WIN32_ERROR> {
        // SAFETY: the service is open, and each null leaves the setting it
        // stands for unchanged, as SERVICE_NO_CHANGE does.
        done(unsafe {
            ChangeServiceConfigW(
                self.0.0,
                SERVICE_NO_CHANGE,
                SERVICE_AUTO_START,
                SERVICE_NO_CHANGE,
                null(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
                null(),
            )
        })
    }

    /// Removes its start triggers. Fails, with `ERROR_INVALID_PARAMETER`,
    /// when it has none.
    pub(crate) fn remove_triggers(&self) -> Result<(), WIN32_ERROR> {
        let none = SERVICE_TRIGGER_INFO::default();

        // SAFETY: the service is open, and the structure is the one this
        // level takes: no triggers, so none to point to.
        done(unsafe { ChangeServiceConfig2W(self.0.0, SERVICE_CONFIG_TRIGGER_INFO, (&raw const none).cast()) })
    }

    /// Has Windows restart it when it fails: after each of `delays_ms`, in
    /// milliseconds, for its first failures, and the last of them for every
    /// one after, counting failures again from none after `reset_s` seconds
    /// without one. Its reboot message and its command stay as they are.
    pub(crate) fn restart_when_it_fails(&self, reset_s: u32, delays_ms: &[u32]) -> Result<(), WIN32_ERROR> {
        let mut actions: Vec<SC_ACTION> =
            delays_ms.iter().map(|&delay| SC_ACTION { Type: SC_ACTION_RESTART, Delay: delay }).collect();
        let failure = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: reset_s,
            lpRebootMsg: null_mut(),
            lpCommand: null_mut(),
            cActions: u32::try_from(actions.len()).unwrap_or(u32::MAX),
            lpsaActions: actions.as_mut_ptr(),
        };

        // SAFETY: the service is open, and the structure is the one this
        // level takes: it points to as many actions as it says, or more,
        // which outlive the call, and its nulls leave what they stand for
        // unchanged.
        done(unsafe { ChangeServiceConfig2W(self.0.0, SERVICE_CONFIG_FAILURE_ACTIONS, (&raw const failure).cast()) })
    }

    /// Asks it to stop, which it does in its own time ([`Service::state`]).
    /// Not running, it has nothing to stop, and this succeeds.
    pub(crate) fn stop(&self) -> Result<(), WIN32_ERROR> {
        let mut status = SERVICE_STATUS::default();

        // SAFETY: the service is open, and status is a local of the type the
        // function writes.
        match done(unsafe { ControlService(self.0.0, SERVICE_CONTROL_STOP, &mut status) }) {
            Err(ERROR_SERVICE_NOT_ACTIVE) => Ok(()),
            asked => asked,
        }
    }

    /// Asks it to start, which it does in its own time ([`Service::state`]).
    /// Running already, it has nothing to start, and this succeeds.
    pub(crate) fn start(&self) -> Result<(), WIN32_ERROR> {
        // SAFETY: the service is open, and it's given no arguments.
        match done(unsafe { StartServiceW(self.0.0, 0, null()) }) {
            Err(ERROR_SERVICE_ALREADY_RUNNING) => Ok(()),
            asked => asked,
        }
    }

    /// Its state now, such as `SERVICE_RUNNING`, or `None` if Windows
    /// wouldn't say.
    pub(crate) fn state(&self) -> Option<SERVICE_STATUS_CURRENT_STATE> {
        let mut status = SERVICE_STATUS::default();

        // SAFETY: the service is open, and status is a local of the type the
        // function writes.
        (unsafe { QueryServiceStatus(self.0.0, &mut status) } != 0).then_some(status.dwCurrentState)
    }
}

/// A handle of the kernel's, closed as it's dropped.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open, since the call that made it succeeded,
        // and nothing uses it after this.
        unsafe { CloseHandle(self.0) };
    }
}

/// Room in the pipe for what w32tm prints, in bytes.
const PIPE_SIZE: u32 = 65536;

/// The most of what w32tm prints that is read, in bytes: what the C's buffer
/// of 4096 held before its terminator.
const OUTPUT_MAX: u32 = 4095;

/// How `w32tm` went.
pub(crate) struct Ran {
    /// It was still running after the wait, and was stopped.
    pub(crate) stopped: bool,
    /// What it exited with, or `u32::MAX` if Windows wouldn't say.
    pub(crate) code: u32,
    /// The first [`OUTPUT_MAX`] bytes of what it printed, to its output and
    /// its errors alike.
    pub(crate) output: String,
}

/// `bytes` as text. They're in the OEM code page, which console programs
/// print in when redirected.
fn from_oem(bytes: &[u8]) -> String {
    let mut text = [0u16; OUTPUT_MAX as usize];
    let (Ok(length), Ok(room)) = (i32::try_from(bytes.len()), i32::try_from(text.len())) else {
        return String::new();
    };

    if length == 0 {
        return String::new();
    }
    // SAFETY: bytes is readable for the bytes it's said to hold, and text
    // writable for the code units it's said to hold.
    let converted = unsafe { MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), length, text.as_mut_ptr(), room) };

    // 0 is a failure, which leaves no text.
    String::from_utf16_lossy(text.get(..usize::try_from(converted).unwrap_or(0)).unwrap_or(&[]))
}

/// Runs `%SystemRoot%\System32\w32tm.exe` with `arguments`, waits for it for
/// `wait_ms` milliseconds at most, and stops it if it's still running then.
/// Says how it went, or why it wasn't run and the error Windows gave.
pub(crate) fn w32tm(arguments: &str, wait_ms: u32) -> Result<Ran, (NotRun, WIN32_ERROR)> {
    let mut folder = [0u16; MAX_PATH as usize];
    // SAFETY: folder is writable for the code units it's said to hold.
    let length = unsafe { GetSystemDirectoryW(folder.as_mut_ptr(), MAX_PATH) };

    // 0 is a failure, and more than fits is the room a longer one needs. The
    // C also refused a folder that left its buffer of MAX_PATH no room for
    // w32tm's file and a terminator, and so does this.
    if length == 0 || length >= MAX_PATH - 11 {
        return Err((NotRun::NoSystemFolder, last_error()));
    }
    let (program, mut command) = profile::w32tm(&folder[..length as usize], arguments);

    // Both ends are made inheritable, and the reading end then kept back.
    let inherit = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut read, mut write): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // Its output fits the pipe's buffer, so it never waits on us to read.
    //
    // SAFETY: two locals for the handles, and attributes that say their own
    // size and have no descriptor to point to.
    if unsafe { CreatePipe(&mut read, &mut write, &inherit, PIPE_SIZE) } == 0 {
        return Err((NotRun::NoPipe, last_error()));
    }
    let (read, write) = (Handle(read), Handle(write));
    // SAFETY: the reading end is open.
    unsafe { SetHandleInformation(read.0, HANDLE_FLAG_INHERIT, 0) };

    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdOutput: write.0,
        hStdError: write.0,
        ..STARTUPINFOW::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: program and command are terminated, and command is writable,
    // as the function may change it; startup says its own size, and the
    // handles in it are open; process is a local of the type the function
    // writes. The nulls are the defaults: no attributes, and this process's
    // environment and folder.
    let started = unsafe {
        CreateProcessW(
            program.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW,
            null(),
            null(),
            &startup,
            &mut process,
        )
    };
    if started == 0 {
        // Read before the pipe's ends are closed, as this returns.
        return Err((NotRun::NotStarted, last_error()));
    }
    let (process, _thread) = (Handle(process.hProcess), Handle(process.hThread));
    // w32tm holds the only writing end now.
    drop(write);

    // SAFETY: the process's handle is open.
    let stopped = unsafe { WaitForSingleObject(process.0, wait_ms) } != WAIT_OBJECT_0;
    if stopped {
        // SAFETY: the process's handle is open.
        unsafe { TerminateProcess(process.0, 1) };
    }
    let mut code = u32::MAX;
    // SAFETY: the process's handle is open, and code is a local of the type
    // the function writes.
    unsafe { GetExitCodeProcess(process.0, &mut code) };

    let mut output = [0u8; OUTPUT_MAX as usize];
    let (mut length, mut available) = (0, 0);
    // SAFETY: the reading end is open, no buffer is given to peek into, and
    // available is a local for the count asked for; the others aren't.
    let peeked = unsafe { PeekNamedPipe(read.0, null_mut(), 0, null_mut(), &mut available, null_mut()) } != 0;
    if peeked && available > 0 {
        // SAFETY: the reading end is open, and synchronous, so it takes no
        // OVERLAPPED; output is writable for the bytes asked for, which are
        // its length at most; length is a local for the count.
        unsafe { ReadFile(read.0, output.as_mut_ptr(), available.min(OUTPUT_MAX), &mut length, null_mut()) };
    }
    Ok(Ran { stopped, code, output: from_oem(output.get(..length as usize).unwrap_or(&output)) })
}
