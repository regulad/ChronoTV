// SPDX-License-Identifier: AGPL-3.0-or-later

//! The readings, from Windows: whether the clock is steered, Windows Time's
//! service, its settings in the registry, and its performance counters.
//! Nothing here writes, and reading needs no privileges. All of the crate's
//! `unsafe` is here.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, GetLastError, WIN32_ERROR,
};
use windows_sys::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT, PDH_FMT_COUNTERVALUE, PDH_FMT_LARGE, PDH_HCOUNTER,
    PDH_HQUERY, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey,
    RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfig2W, QueryServiceConfigW,
    QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_AUTO_START, SERVICE_CONFIG_TRIGGER_INFO,
    SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_TRIGGER_INFO,
};
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAdjustmentPrecise;
use windows_sys::core::w;

use crate::peers::any_special_interval;
use crate::state::{NTP_SERVER_MAX, State};

/// Group Policy's values take precedence over the service's own, value by
/// value (Microsoft Learn, "Windows Time service tools and settings").
const ROOTS: [&str; 2] = ["SOFTWARE\\Policies\\Microsoft\\W32Time", "SYSTEM\\CurrentControlSet\\Services\\W32Time"];

const PARAMETERS: &str = "Parameters";
const CONFIG: &str = "Config";
const NTP_CLIENT: &str = "TimeProviders\\NtpClient";

/// Room for Parameters' `Type`, in UTF-16 code units, its terminator among
/// them: a longer one counts as a reading that failed.
const TYPE_MAX: usize = 16;

/// `PDH_FMT_NOCAP100`, from `Pdh.h` in Windows SDK 10.0.26100.0: windows-sys
/// 0.61.2 has `PDH_FMT_LARGE`, and not this.
const PDH_FMT_NOCAP100: PDH_FMT = 0x0000_8000;

/// `text` in UTF-16, with a terminator.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn read_steered(state: &mut State) -> bool {
    let (mut adjustment, mut increment, mut disabled) = (0, 0, 0);

    // kernel32.dll doesn't export it. Windows SDK 10.0.26100's mincore.lib
    // imports it from the API set api-ms-win-core-sysinfo-l1-2-4.dll, and
    // linking that would bind every other kernel32 import through API sets
    // too. windows-sys imports this one function from the API set, and the
    // rest stay kernel32.dll's (`dumpbin /imports` on this crate's probe,
    // 2026-12-09), so nothing loads the API set at run time, as the C did.
    //
    // SAFETY: each pointer is to a local of the type the function writes
    // there.
    if unsafe { GetSystemTimeAdjustmentPrecise(&mut adjustment, &mut increment, &mut disabled) } == 0 {
        return false;
    }
    // "FALSE indicates that periodic, programmed time adjustment is being
    // used", by a time client; TRUE leaves the clock to jump "to the
    // 'correct time'" now and then (Microsoft Learn).
    state.steered = disabled == 0;
    true
}

/// Reads a value into `data`. `ERROR_SUCCESS`, `ERROR_FILE_NOT_FOUND` if no
/// root has the value, or why a root that has it couldn't be read: a policy's
/// value is never passed over for the service's own.
fn read_value(subkey: &str, name: &str, flags: REG_ROUTINE_FLAGS, data: &mut [u8]) -> WIN32_ERROR {
    let name = wide(name);

    for root in ROOTS {
        let key = wide(&format!("{root}\\{subkey}"));
        let mut got = u32::try_from(data.len()).unwrap_or(u32::MAX);
        // SAFETY: the key's and the value's names are terminated, data is
        // writable for the `got` bytes it's said to hold, and the type isn't
        // asked for.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                flags,
                null_mut(),
                data.as_mut_ptr().cast(),
                &mut got,
            )
        };
        if status != ERROR_FILE_NOT_FOUND {
            return status;
        }
    }
    ERROR_FILE_NOT_FOUND
}

fn read_dword(subkey: &str, name: &str) -> Result<u32, WIN32_ERROR> {
    let mut data = [0; 4];

    match read_value(subkey, name, RRF_RT_REG_DWORD, &mut data) {
        ERROR_SUCCESS => Ok(u32::from_ne_bytes(data)),
        status => Err(status),
    }
}

/// A string of fewer than `room` UTF-16 code units. One that isn't valid
/// UTF-16 comes with U+FFFD in place of what isn't.
fn read_string(subkey: &str, name: &str, room: usize) -> Result<String, WIN32_ERROR> {
    let mut data = vec![0; room * 2];

    match read_value(subkey, name, RRF_RT_REG_SZ, &mut data) {
        ERROR_SUCCESS => {
            let units = data.as_chunks().0.iter().map(|&unit| u16::from_ne_bytes(unit)).take_while(|&unit| unit != 0);
            Ok(char::decode_utf16(units).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)).collect())
        }
        status => Err(status),
    }
}

fn read_peers(state: &mut State) -> bool {
    let Ok(r#type) = read_string(PARAMETERS, "Type", TYPE_MAX) else {
        return false;
    };
    state.r#type = r#type;
    // Domain members have none (Microsoft Learn), so absent is no peers.
    match read_string(PARAMETERS, "NtpServer", NTP_SERVER_MAX) {
        Ok(ntp_server) => {
            state.ntp_server = ntp_server;
            true
        }
        Err(status) => status == ERROR_FILE_NOT_FOUND,
    }
}

fn read_poll_s(state: &State) -> Option<u32> {
    if state.r#type.is_empty() {
        return None;
    }
    if state.type_is("NoSync") {
        return Some(u32::MAX);
    }
    if (state.type_is("NTP") || state.type_is("AllSync")) && any_special_interval(&state.ntp_server) {
        return read_dword(NTP_CLIENT, "SpecialPollInterval").ok();
    }
    // MaxPollInterval is log2 seconds.
    let value = read_dword(CONFIG, "MaxPollInterval").ok()?;
    Some(1u32.checked_shl(value).unwrap_or(u32::MAX))
}

fn read_policy_managed() -> bool {
    let mut managed = false;

    for subkey in [PARAMETERS, CONFIG, NTP_CLIENT] {
        let key = wide(&format!("{}\\{subkey}", ROOTS[0]));
        let mut handle: HKEY = null_mut();
        let mut values = 0;

        // SAFETY: the key's name is terminated, and handle is a local for the
        // key it opens.
        if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut handle) } != ERROR_SUCCESS
        {
            continue;
        }
        // SAFETY: handle is the key just opened, values a local for the count
        // of its values, and nothing else is asked for: the rest may be null.
        let status = unsafe {
            RegQueryInfoKeyW(
                handle,
                null_mut(),
                null_mut(),
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if status == ERROR_SUCCESS && values > 0 {
            managed = true;
        }
        // SAFETY: handle is open, and isn't used again.
        unsafe { RegCloseKey(handle) };
    }
    managed
}

/// A handle of the service control manager's, closed as it's dropped.
struct ServiceHandle(SC_HANDLE);

impl ServiceHandle {
    /// `None` for the null handle that a failed open returns.
    fn new(handle: SC_HANDLE) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is open, since it isn't null, and nothing uses
        // it after this.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// How many start triggers a service has: `QueryServiceConfig2W`'s result in
/// a buffer of the size it asks for.
fn count_triggers(service: &ServiceHandle) -> Option<u32> {
    let mut needed = 0;

    // SAFETY: service is open, and with no buffer the function writes only
    // the size it needs, to a local.
    if unsafe { QueryServiceConfig2W(service.0, SERVICE_CONFIG_TRIGGER_INFO, null_mut(), 0, &mut needed) } != 0 {
        return None;
    }
    // SAFETY: it takes no arguments, and nothing has run on this thread since
    // the call that failed.
    if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return None;
    }

    // In u64s, so that it's aligned for the structure, as malloc's block was
    // in C.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    // SAFETY: service is open, and buffer is writable for the `needed` bytes
    // it's said to hold.
    if unsafe {
        QueryServiceConfig2W(service.0, SERVICE_CONFIG_TRIGGER_INFO, buffer.as_mut_ptr().cast(), needed, &mut needed)
    } == 0
    {
        return None;
    }
    if size_of_val(buffer.as_slice()) < size_of::<SERVICE_TRIGGER_INFO>() {
        return None;
    }
    // SAFETY: the buffer is at least the structure's size, is aligned for it,
    // and holds one, which the call wrote. Only its count is read, not what
    // its pointers point to.
    Some(unsafe { (*buffer.as_ptr().cast::<SERVICE_TRIGGER_INFO>()).cTriggers })
}

/// `QUERY_SERVICE_CONFIGW` is at most 8 KB (Microsoft Learn).
const CONFIG_SIZE: u32 = 8192;

/// A `QUERY_SERVICE_CONFIGW`, in a buffer of the most it takes.
#[repr(C)]
union ConfigBuffer {
    config: QUERY_SERVICE_CONFIGW,
    bytes: [u8; CONFIG_SIZE as usize],
}

fn read_service(state: &mut State) -> bool {
    // SAFETY: null names are this computer's and its active database's.
    let Some(manager) = ServiceHandle::new(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) }) else {
        return false;
    };
    // SAFETY: manager is open, and the service's name is terminated.
    let Some(service) = ServiceHandle::new(unsafe {
        OpenServiceW(manager.0, w!("W32Time"), SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS)
    }) else {
        return false;
    };

    let Some(triggers) = count_triggers(&service) else {
        return false;
    };
    let mut status = SERVICE_STATUS::default();
    // SAFETY: service is open, and status is a local of the type the function
    // writes.
    if unsafe { QueryServiceStatus(service.0, &mut status) } == 0 {
        return false;
    }
    let mut config = ConfigBuffer { bytes: [0; CONFIG_SIZE as usize] };
    let mut needed = 0;
    // SAFETY: service is open, and config is writable for the bytes it's said
    // to hold, and aligned for the structure, which is one of its fields.
    if unsafe { QueryServiceConfigW(service.0, (&raw mut config).cast(), CONFIG_SIZE, &mut needed) } == 0 {
        return false;
    }

    state.w32time_running = status.dwCurrentState == SERVICE_RUNNING;
    // SAFETY: the call wrote the structure, and the field is an integer, which
    // any bits are valid for.
    state.w32time_automatic = unsafe { config.config.dwStartType } == SERVICE_AUTO_START;
    state.w32time_triggered = triggers > 0;
    true
}

/// A counter's value, if it has one.
///
/// # Safety
///
/// `counter` must be a counter of a query that's open.
unsafe fn counter_value(counter: PDH_HCOUNTER) -> Option<i64> {
    let mut formatted = PDH_FMT_COUNTERVALUE::default();

    // SAFETY: the caller vouches for counter, the counter's type isn't asked
    // for, and formatted is a local of the type the function writes.
    if unsafe { PdhGetFormattedCounterValue(counter, PDH_FMT_LARGE | PDH_FMT_NOCAP100, null_mut(), &mut formatted) }
        != ERROR_SUCCESS
    {
        return None;
    }
    if formatted.CStatus != PDH_CSTATUS_VALID_DATA && formatted.CStatus != PDH_CSTATUS_NEW_DATA {
        return None;
    }
    // SAFETY: PDH_FMT_LARGE asked for largeValue, an integer, which any bits
    // are valid for.
    Some(unsafe { formatted.Anonymous.largeValue })
}

/// Windows Time's counters, kept open to be read again and again: adding them
/// to a query takes 200 to 500 ms the first time in a process, nearly all of
/// a read, as PDH loads the counters' names (the C's probe, up to 0.2.0
/// `test/timesync-probe.c`, 2026-12-06). Dropping them closes the query.
///
/// They're Windows Time's performance counters (Microsoft Learn, "Time
/// accuracy improvements for Windows Server 2016," Monitoring), by their
/// English names, which every language's Windows takes. All are raw counts,
/// so one collection reads them. Each is added on its own, so that one
/// missing doesn't take the others with it.
///
/// They're `Send`, to be opened on one thread and read on another, and not
/// `Sync`.
pub struct Counters {
    query: PDH_HQUERY,
    sources: Option<PDH_HCOUNTER>,
    offset: Option<PDH_HCOUNTER>,
    roundtrip: Option<PDH_HCOUNTER>,
}

// SAFETY: a query isn't tied to the thread that opened it, and neither are its
// counters: PDH itself collects one's data from another, since
// `PdhCollectQueryDataEx` "uses a separate thread to collect the current raw
// data value for all counters in the specified query" (Microsoft Learn). The
// handles are all `Counters` holds, and no copy of them leaves it.
unsafe impl Send for Counters {}

impl Counters {
    /// `None` if none of them could be added, as while Windows Time isn't
    /// running.
    pub fn open() -> Option<Self> {
        let mut query = null_mut();

        // SAFETY: a null data source is the live counters, and query is a
        // local for the handle.
        if unsafe { PdhOpenQueryW(null(), 0, &mut query) } != ERROR_SUCCESS {
            return None;
        }
        // From here on, dropping `counters` closes the query, as it does where
        // none of them could be added.
        let mut counters = Self { query, sources: None, offset: None, roundtrip: None };
        counters.sources = counters.add("\\Windows Time Service\\NTP Client Time Source Count");
        counters.offset = counters.add("\\Windows Time Service\\Computed Time Offset");
        counters.roundtrip = counters.add("\\Windows Time Service\\NTP Roundtrip Delay");
        (counters.sources.is_some() || counters.offset.is_some() || counters.roundtrip.is_some()).then_some(counters)
    }

    fn add(&mut self, path: &str) -> Option<PDH_HCOUNTER> {
        let path = wide(path);
        let mut counter = null_mut();

        // SAFETY: the query is open, the path is terminated, and counter is a
        // local for the handle.
        (unsafe { PdhAddEnglishCounterW(self.query, path.as_ptr(), 0, &mut counter) } == ERROR_SUCCESS)
            .then_some(counter)
    }

    /// Reads them into `state`'s `ntp_sources`, `offset_us` and
    /// `roundtrip_us`, leaving each that has no value as it was. `false` if
    /// nothing could be collected.
    pub fn read(&mut self, state: &mut State) -> bool {
        // SAFETY: the query is open until `self` is dropped.
        if unsafe { PdhCollectQueryData(self.query) } != ERROR_SUCCESS {
            return false;
        }
        let value = |counter: Option<PDH_HCOUNTER>| {
            // SAFETY: each counter it's given is one of the query's, which is
            // open until `self` is dropped.
            counter.and_then(|counter| unsafe { counter_value(counter) }).filter(|&value| value >= 0)
        };

        if let Some(sources) = value(self.sources).and_then(|sources| i32::try_from(sources).ok()) {
            state.ntp_sources = Some(sources);
        }
        if let Some(offset_us) = value(self.offset) {
            state.offset_us = Some(offset_us);
        }
        if let Some(roundtrip_us) = value(self.roundtrip) {
            state.roundtrip_us = Some(roundtrip_us);
        }
        true
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: the query is open, and neither it nor its counters are used
        // after this.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// [`read`] but for Windows Time's counters, which it leaves `None`: the
/// settings and whether the clock is steered, which take a few milliseconds
/// to read, for a caller that keeps the counters open ([`Counters`]).
pub fn read_settings() -> (State, bool) {
    // Each at its worst, until it's read.
    let mut state = State { w32time_triggered: true, poll_s: u32::MAX, ..State::default() };
    let mut ok = true;

    ok &= read_steered(&mut state);
    ok &= read_service(&mut state);
    ok &= read_peers(&mut state);
    match read_poll_s(&state) {
        Some(poll_s) => state.poll_s = poll_s,
        None => ok = false,
    }
    state.policy_managed = read_policy_managed();
    (state, ok)
}

/// Reads the state. It comes with whether every reading succeeded: `false` if
/// one failed, and what couldn't be read is left at its worst (not steered,
/// not running, polling never, no peers). Windows Time's counters don't
/// count: it publishes them only while it runs.
pub fn read() -> (State, bool) {
    let (mut state, ok) = read_settings();

    if let Some(mut counters) = Counters::open() {
        counters.read(&mut state);
    }
    (state, ok)
}
