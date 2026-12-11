// SPDX-License-Identifier: AGPL-3.0-or-later

//! One import of a loaded module: the slot of its import address table that
//! the module calls the import through, and how to put another function
//! there. ChronoTV's disciplined clock stands in for libobs's import of
//! `QueryPerformanceCounter` this way (AGENTS.md, "The frame grid"), so that
//! libobs alone reads the clock it's shown, and no other module of the
//! process; and the plugin stands in for libsrt's import of Winsock's
//! `socket`, which libsrt imports by its ordinal (AGENTS.md, "Receiving").
//!
//! A module's import directory has an entry for each DLL it imports from,
//! which names two tables, entry for entry: the import lookup table, which
//! says what is imported, by name or by ordinal, and the import address
//! table, whose slots the loader fills with the functions' addresses as it
//! loads the module (Microsoft Learn, "PE Format," The .idata Section). The
//! module's code calls through the slots.
//!
//! # Prior art
//!
//! - Windows' `ImageDirectoryEntryToDataEx()` finds a module's import
//!   directory, but it's DbgHelp's, and "All DbgHelp functions, such as this
//!   one, are single threaded" (Microsoft Learn): OBS's crash handler and
//!   other plugins call DbgHelp on threads that nothing here can wait for. The
//!   directory is two headers from the module's base, so it's read here.
//! - On crates.io (2026-12-09): `pelite` 0.10.0 reads a loaded module's
//!   imports, was last released in 2022, and would leave the write to its
//!   caller. `wraith-rs` 0.1.8 replaces imports among much else, for security
//!   research: far more than one slot needs. `min_hook_rs` 1.2.3 and its like
//!   patch the imported function's own code, which would show every module of
//!   the process the replacement.

#[cfg(not(all(windows, target_pointer_width = "64")))]
compile_error!("ChronoTV is for 64-bit Windows (AGENTS.md, \"Scope\")");

use std::ffi::CStr;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::Diagnostics::Debug::{
    IMAGE_DIRECTORY_ENTRY_IMPORT, IMAGE_NT_HEADERS64, IMAGE_NT_OPTIONAL_HDR64_MAGIC,
};
use windows_sys::Win32::System::Memory::{
    MEMORY_BASIC_INFORMATION, PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY,
    PAGE_READWRITE, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::SystemServices::{
    IMAGE_DOS_HEADER, IMAGE_DOS_SIGNATURE, IMAGE_IMPORT_BY_NAME, IMAGE_IMPORT_DESCRIPTOR, IMAGE_NT_SIGNATURE,
    IMAGE_ORDINAL_FLAG64,
};
use windows_sys::Win32::System::WindowsProgramming::IMAGE_THUNK_DATA64;

/// The protections of a page that code runs from.
const EXECUTABLE: u32 = PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;

/// The slot of a loaded module's import address table that the module calls
/// one of its imports through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot(*const AtomicUsize);

impl Slot {
    /// The slot that `module` calls its import named `name` through, from
    /// whichever DLL it imports it. `None` if it imports nothing by that name:
    /// an import by ordinal has no name ([`Slot::find_ordinal`]), and a
    /// delay-loaded one is in another table.
    ///
    /// # Safety
    ///
    /// `module` must be the handle of a module that Windows loaded as an image,
    /// which stays loaded for as long as the slot is used.
    pub unsafe fn find(module: HMODULE, name: &CStr) -> Option<Self> {
        let named = |base: *const u8, _: &CStr, import: u64| {
            if import & IMAGE_ORDINAL_FLAG64 != 0 {
                return false;
            }
            let Ok(offset) = usize::try_from(import) else { return false };
            // SAFETY: an import by name is the offset, from the module's base,
            // of its hint and terminated name.
            let by_name = unsafe { base.add(offset) }.cast::<IMAGE_IMPORT_BY_NAME>();
            // SAFETY: as above.
            unsafe { CStr::from_ptr((&raw const (*by_name).Name).cast()) == name }
        };
        // SAFETY: as this function's.
        unsafe { Self::search(module, named) }
    }

    /// The slot that `module` calls the function that `dll` exports as
    /// `ordinal` through, where it imports it by that ordinal, as libsrt
    /// imports Winsock's functions. The DLL's name is matched as Windows
    /// matches it, without regard to ASCII case.
    ///
    /// # Safety
    ///
    /// As [`Slot::find`]'s.
    pub unsafe fn find_ordinal(module: HMODULE, dll: &CStr, ordinal: u16) -> Option<Self> {
        // SAFETY: as this function's.
        unsafe {
            Self::search(module, |_, from, import| {
                import & IMAGE_ORDINAL_FLAG64 != 0
                    && import & 0xFFFF == u64::from(ordinal)
                    && from.to_bytes().eq_ignore_ascii_case(dll.to_bytes())
            })
        }
    }

    /// The first import of `module` for which `wanted` is true, given the
    /// module's base, the name of the DLL it's from, and the import lookup
    /// table's entry for it: an ordinal with `IMAGE_ORDINAL_FLAG64`, or the
    /// offset of its name.
    ///
    /// # Safety
    ///
    /// As [`Slot::find`]'s.
    unsafe fn search(module: HMODULE, mut wanted: impl FnMut(*const u8, &CStr, u64) -> bool) -> Option<Self> {
        let base = module.cast::<u8>().cast_const();

        // SAFETY: the caller vouches for a loaded image, whose headers and
        // import tables are mapped, and stay as the loader left them. Every
        // offset is read from them, and each table ends where it says it does.
        unsafe {
            let dos = base.cast::<IMAGE_DOS_HEADER>().read_unaligned();
            if dos.e_magic != IMAGE_DOS_SIGNATURE {
                return None;
            }
            let nt = base.add(usize::try_from(dos.e_lfanew).ok()?).cast::<IMAGE_NT_HEADERS64>().read_unaligned();
            if nt.Signature != IMAGE_NT_SIGNATURE || nt.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC {
                return None;
            }
            let directory = nt.OptionalHeader.DataDirectory[usize::from(IMAGE_DIRECTORY_ENTRY_IMPORT)];
            if directory.VirtualAddress == 0 {
                return None;
            }

            let mut dll = base.add(directory.VirtualAddress as usize).cast::<IMAGE_IMPORT_DESCRIPTOR>();
            loop {
                let entry = dll.read_unaligned();
                // The directory ends with an entry of zeros.
                if entry.Name == 0 && entry.FirstThunk == 0 {
                    return None;
                }
                let from = if entry.Name == 0 { c"" } else { CStr::from_ptr(base.add(entry.Name as usize).cast()) };
                // Without a lookup table, which old linkers left out, the
                // names were in the slots until the loader filled them in.
                let lookup_table = entry.Anonymous.OriginalFirstThunk;
                if lookup_table != 0 {
                    let mut lookup = base.add(lookup_table as usize).cast::<IMAGE_THUNK_DATA64>();
                    let mut slot = base.add(entry.FirstThunk as usize).cast::<AtomicUsize>();

                    // Each table ends with a zero.
                    loop {
                        let import = lookup.read_unaligned().u1.AddressOfData;
                        if import == 0 {
                            break;
                        }
                        if wanted(base, from, import) {
                            return Some(Self(slot));
                        }
                        lookup = lookup.add(1);
                        slot = slot.add(1);
                    }
                }
                dll = dll.add(1);
            }
        }
    }

    /// The address in the slot: the function the module calls for the import.
    pub fn get(self) -> usize {
        // SAFETY: find()'s caller vouched for the module the slot is in. A
        // slot is one aligned pointer, which threads read as they call
        // through it.
        unsafe { (*self.0).load(Ordering::SeqCst) }
    }

    /// Puts `function` in the slot, and returns the address it held. A thread
    /// that calls through the slot meanwhile calls one or the other.
    ///
    /// # Safety
    ///
    /// `function` must be the address of a function that takes and returns
    /// what the import does, by its calling convention, and that stays loaded
    /// for as long as the module may call it.
    pub unsafe fn replace(self, function: usize) -> io::Result<usize> {
        let mut page = MEMORY_BASIC_INFORMATION::default();
        let mut protection = 0;

        // SAFETY: find()'s caller vouched for the module the slot is in, and
        // the page and the protection are locals of the types the functions
        // write. The caller vouches for what the module then calls.
        unsafe {
            if VirtualQuery(self.0.cast(), &mut page, size_of::<MEMORY_BASIC_INFORMATION>()) == 0 {
                return Err(io::Error::last_os_error());
            }
            // The table is in a section that the loader leaves read-only,
            // with read-only data. A linker that put it among code instead
            // has threads running from its page, which must stay executable.
            let writable = if page.Protect & EXECUTABLE == 0 { PAGE_READWRITE } else { PAGE_EXECUTE_READWRITE };

            if VirtualProtect(self.0.cast(), size_of::<usize>(), writable, &mut protection) == 0 {
                return Err(io::Error::last_os_error());
            }
            let held = (*self.0).swap(function, Ordering::SeqCst);

            // If this fails, the page stays writable, which nothing that reads
            // it minds.
            VirtualProtect(self.0.cast(), size_of::<usize>(), protection, &mut protection);
            Ok(held)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    use windows_sys::w;

    use super::*;

    /// This test program, which imports `GetTickCount64` for the calls below.
    fn this_program() -> HMODULE {
        // SAFETY: null names the program itself.
        unsafe { GetModuleHandleW(ptr::null()) }
    }

    extern "system" fn forty_two() -> u64 {
        42
    }

    /// `forty_two()`'s address, as a slot holds it.
    fn replacement() -> usize {
        forty_two as extern "system" fn() -> u64 as usize
    }

    /// One test, since both halves use the same slot.
    #[test]
    fn an_import_is_found_and_replaced() {
        // SAFETY: the program stays loaded while it runs.
        let slot = unsafe { Slot::find(this_program(), c"GetTickCount64") }.expect("the program's import");
        // SAFETY: both names are terminated, and kernel32 is always loaded.
        let function =
            unsafe { GetProcAddress(GetModuleHandleW(w!("kernel32.dll")), c"GetTickCount64".as_ptr().cast()) }
                .expect("kernel32's export") as usize;

        assert_eq!(slot.get(), function, "the slot holds what the loader found for the import");

        // SAFETY: the replacement takes and returns what GetTickCount64() does,
        // and is this program's own.
        let held = unsafe { slot.replace(replacement()) }.expect("replacing it");
        // SAFETY: it takes no arguments.
        let through = unsafe { GetTickCount64() };
        // SAFETY: the function that was there.
        let replaced = unsafe { slot.replace(held) }.expect("putting it back");

        assert_eq!(held, function);
        assert_eq!(through, 42, "a call through the slot reaches the replacement");
        assert_eq!(replaced, replacement());
        assert_eq!(slot.get(), function);
    }

    // The Windows SDK's import library, as libsrt's `srt.dll` was linked
    // with, which imports `socket` by its ordinal, 23. With `raw-dylib` and
    // `#[link_ordinal(23)]` in its place, the test passed with MSVC 14.50, and
    // found no such import with 14.52, on GitHub's runner (2026-12-10).
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn socket(af: i32, kind: i32, protocol: i32) -> usize;
    }

    #[test]
    fn an_import_by_ordinal_is_found_by_its_dll_and_ordinal() {
        // Referenced, so that the program imports it.
        std::hint::black_box(socket as unsafe extern "system" fn(i32, i32, i32) -> usize);
        // SAFETY: the program stays loaded while it runs. It names the DLL
        // `ws2_32.dll`, and srt.dll `WS2_32.dll`.
        let slot = unsafe { Slot::find_ordinal(this_program(), c"WS2_32.dll", 23) }.expect("the program's import");
        // SAFETY: both names are terminated, and the program loaded ws2_32 for
        // its import.
        let function = unsafe { GetProcAddress(GetModuleHandleW(w!("ws2_32.dll")), c"socket".as_ptr().cast()) }
            .expect("ws2_32's export") as usize;

        assert_eq!(slot.get(), function, "the slot holds what the loader found for ordinal 23: socket");
        // SAFETY: as above.
        assert_eq!(unsafe { Slot::find_ordinal(this_program(), c"kernel32.dll", 23) }, None, "another DLL's");
        // SAFETY: as above.
        assert_eq!(unsafe { Slot::find_ordinal(this_program(), c"ws2_32.dll", 24) }, None, "another ordinal");
        // SAFETY: as above.
        assert_eq!(unsafe { Slot::find(this_program(), c"socket") }, None, "an import by ordinal has no name");
    }

    #[test]
    fn what_a_module_does_not_import_has_no_slot() {
        // SAFETY: the program stays loaded while it runs.
        assert_eq!(unsafe { Slot::find(this_program(), c"ChronoTVImportsNothingByThisName") }, None);
    }
}
