// SPDX-License-Identifier: AGPL-3.0-or-later

//! The install, as Windows Installer hands it to an action: its log
//! (`msiexec /l*v`), and its properties, which only immediate actions see
//! (AGENTS.md, "Keeping the clock accurate"). `properties.rs` names them.

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLMESSAGE_INFO, MSIHANDLE, MsiCloseHandle, MsiCreateRecord, MsiGetPropertyW, MsiProcessMessage,
    MsiRecordSetStringW, MsiSetPropertyW,
};
use windows_sys::core::w;

use crate::{report, wide};

/// Room for a property that [`Install::short`] reads, in UTF-16 code units,
/// its terminator among them.
const SHORT_UNITS: u32 = 8;

/// A record of Windows Installer's, closed as it's dropped.
struct Record(MSIHANDLE);

impl Drop for Record {
    fn drop(&mut self) {
        // SAFETY: the record is open, since it isn't 0, and nothing uses it
        // after this.
        unsafe { MsiCloseHandle(self.0) };
    }
}

/// The install an action runs in, by the handle Windows Installer called the
/// action with, which stays open until the action returns.
///
/// A handle of Windows Installer's is a number that it looks up for itself,
/// and refuses if it doesn't know it (`ERROR_INVALID_HANDLE`): with one that
/// isn't an install's, everything here does nothing, and finds nothing.
pub(crate) struct Install(MSIHANDLE);

impl Install {
    pub(crate) const fn new(handle: MSIHANDLE) -> Self {
        Self(handle)
    }

    /// The handle it was made from.
    pub(crate) const fn handle(&self) -> MSIHANDLE {
        self.0
    }

    /// Writes `text` to the install's log, as one line of
    /// `report::LINE_MAX` UTF-16 code units at most.
    pub(crate) fn say(&self, text: &str) {
        let text = report::line(text);
        // SAFETY: it takes a count of fields, and field 0 needs none.
        let record = unsafe { MsiCreateRecord(0) };

        if record == 0 {
            return;
        }
        let record = Record(record);
        // SAFETY: the record is open, and the text is terminated.
        unsafe { MsiRecordSetStringW(record.0, 0, text.as_ptr()) };
        // SAFETY: the record is open, and the install's handle is a number
        // that Windows Installer checks.
        unsafe { MsiProcessMessage(self.0, INSTALLMESSAGE_INFO, record.0) };
    }

    /// Whether `property` is set to anything. Deferred actions see none.
    pub(crate) fn has(&self, property: &str) -> bool {
        let property = wide(property);
        // Room for one character, which says all that's asked: a longer
        // value is refused for want of room, and is set all the same.
        let mut value = [0u16; 2];
        let mut size = 2;
        // SAFETY: the property's name is terminated, and value is writable
        // for the code units that size says it holds.
        let status = unsafe { MsiGetPropertyW(self.0, property.as_ptr(), value.as_mut_ptr(), &mut size) };

        status == ERROR_MORE_DATA || (status == ERROR_SUCCESS && size > 0)
    }

    /// The value of `property`, if it's shorter than [`SHORT_UNITS`], as the
    /// ones read this way are: `REMOVE`'s `ALL` and `UILevel`'s digit. Empty
    /// if it isn't set, and `None` if it's longer or couldn't be read.
    pub(crate) fn short(&self, property: &str) -> Option<String> {
        let property = wide(property);
        let mut value = [0u16; SHORT_UNITS as usize];
        let mut size = SHORT_UNITS;
        // SAFETY: the property's name is terminated, and value is writable
        // for the code units that size says it holds.
        let status = unsafe { MsiGetPropertyW(self.0, property.as_ptr(), value.as_mut_ptr(), &mut size) };

        // Up to its terminator, as the C read it.
        (status == ERROR_SUCCESS)
            .then(|| String::from_utf16_lossy(value.split(|&unit| unit == 0).next().unwrap_or_default()))
    }

    /// Sets `property` to `1`, or takes it away: Windows Installer has no
    /// property that's set and empty.
    pub(crate) fn set(&self, property: &str, set: bool) {
        let property = wide(property);
        let value = if set { w!("1") } else { w!("") };

        // SAFETY: the property's name and its value are terminated.
        unsafe { MsiSetPropertyW(self.0, property.as_ptr(), value) };
    }
}
