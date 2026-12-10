// SPDX-License-Identifier: AGPL-3.0-or-later

//! This computer, without anything that identifies it.

use std::ptr;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount};

use crate::{raw, sys, value};

const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const PROCESSOR: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A string value of `HKLM\key\name`.
fn registry_string(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut value = [0u16; 256];
    let mut bytes = u32::try_from(size_of_val(&value)).ok()?;

    // SAFETY: both names are terminated, and the value is written within the
    // size given, in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &raw mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = value.iter().position(|&unit| unit == 0).unwrap_or(value.len());
    Some(String::from_utf16_lossy(&value[..length]))
}

/// A number value of `HKLM\key\name`.
fn registry_number(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let mut value = 0u32;
    let mut bytes = u32::try_from(size_of_val(&value)).ok()?;

    // SAFETY: both names are terminated, and the value is written within the
    // size given, in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&raw mut value).cast(),
            &raw mut bytes,
        )
    };
    (status == ERROR_SUCCESS).then_some(value)
}

/// The memory installed, in GiB, rounded.
fn memory_gib() -> Option<f64> {
    const GIB: f64 = (1u64 << 30) as f64;
    // SAFETY: a structure of integers, for which zero is a value.
    let mut memory: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };

    memory.dwLength = u32::try_from(size_of::<MEMORYSTATUSEX>()).ok()?;
    // SAFETY: the structure says its own size.
    if unsafe { GlobalMemoryStatusEx(&raw mut memory) } == 0 {
        return None;
    }
    // More bytes than a double counts exactly are more than any computer has.
    Some((memory.ullTotalPhys as f64 / GIB).round())
}

/// Sets the `system` context: Windows' version and build, the processor, its
/// threads, the memory in GiB, and the architecture, as Warlock's `system()`
/// has them.
pub(crate) fn set_context() {
    let system = value::object();
    let (name, name_len) = raw("system");

    if let Some(version) = registry_string(VERSION, "DisplayVersion") {
        value::set(system, "windows_version", value::text(&version));
    }
    if let Some(build) = registry_string(VERSION, "CurrentBuild") {
        let build = match registry_number(VERSION, "UBR") {
            Some(revision) => format!("{build}.{revision}"),
            None => build,
        };
        value::set(system, "windows_build", value::text(&build));
    }
    if let Some(cpu) = registry_string(PROCESSOR, "ProcessorNameString") {
        value::set(system, "cpu", value::text(cpu.trim_matches(' ')));
    }
    // SAFETY: Windows', which takes any group number.
    let threads = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    value::set(system, "cpu_threads", value::int(i64::from(threads)));
    if let Some(memory) = memory_gib() {
        value::set(system, "memory_gib", value::real(memory));
    }
    value::set(system, "arch", value::text("x86_64"));
    // SAFETY: the SDK copies the name and takes the object.
    unsafe { sys::sentry_set_context_n(name, name_len, system) };
}
