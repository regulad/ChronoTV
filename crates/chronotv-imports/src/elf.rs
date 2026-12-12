// SPDX-License-Identifier: AGPL-3.0-or-later

//! On Linux: the entries of a library's global offset table (GOT) that the
//! library calls an imported function through. The disciplined clock stands
//! in for libobs's import of `clock_gettime` this way.
//!
//! The dynamic linker fills in each entry with the function's address where
//! a relocation of the library says: a `JUMP_SLOT` in `.rela.plt` for a call
//! through the procedure linkage table, and a `GLOB_DAT` in `.rela.dyn` for a
//! call that goes through the GOT directly, as a library built with
//! `-fno-plt` makes, or for the function's address taken (System V ABI, and
//! its AMD64 and AArch64 supplements). A library can have both for one
//! function, so every such entry is found.
//!
//! The GOT can be read-only: where the library was linked with `-z relro`,
//! the dynamic linker protects it once it has filled it in, and with
//! `-z now`, all of it. So an entry is written with its page made writable
//! for the moment, and given back the protection it had, which
//! `/proc/self/maps` says. A writable GOT, which the dynamic linker fills in
//! lazily, as each function is first called, stays writable.
//!
//! # Prior art
//!
//! `plt-rs` 0.4.1 (MIT) finds the loaded libraries, and their tables. Its
//! `try_find_function` stops at a function's first relocation, and its
//! `patch` leaves a page read-only whatever it was, which would fault the
//! dynamic linker as it fills in a lazy GOT. `plthook` 0.3.0 binds a C
//! library, `kubo/plthook`, that was archived in October 2025 (crates.io and
//! GitHub, 2026-12-11).

use std::fs;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

use plt_rs::{DynamicLibrary, RelocationTable, collect_modules};

use crate::Slot;

/// The relocations that fill in a GOT entry with a function's address:
/// `R_X86_64_GLOB_DAT` and `R_X86_64_JUMP_SLOT` (System V ABI's AMD64
/// supplement, Table 4.10), and `R_AARCH64_GLOB_DAT` and
/// `R_AARCH64_JUMP_SLOT` (Arm's "ELF for the Arm 64-bit Architecture,"
/// Dynamic relocations).
#[cfg(target_arch = "x86_64")]
const FILLED: [u32; 2] = [6, 7];
#[cfg(target_arch = "aarch64")]
const FILLED: [u32; 2] = [1025, 1026];

impl Slot {
    /// Every GOT entry that the loaded library calls its import named `name`
    /// through, from whichever library it imports it. The library is the
    /// first whose path `library` takes, as the dynamic linker gives it: the
    /// program itself has an empty one. Empty where the library has no such
    /// import, or isn't loaded.
    ///
    /// # Safety
    ///
    /// The library must stay loaded for as long as the slots are used.
    pub unsafe fn find_all(library: impl Fn(&str) -> bool, name: &str) -> Vec<Self> {
        let Some(loaded) = collect_modules().into_iter().find(|loaded| library(loaded.name())) else {
            return Vec::new();
        };
        let base = loaded.addr();
        let Ok(dynamic) = DynamicLibrary::initialize(loaded) else {
            return Vec::new();
        };
        let (Some(symbols), strings) = (dynamic.symbols(), dynamic.string_table()) else {
            return Vec::new();
        };
        let named = |symbol: u32| symbols.resolve_name(symbol as usize, strings).is_some_and(|found| found == name);

        let mut offsets: Vec<u64> = Vec::new();
        let mut take = |kind: u32, symbol: u32, offset: u64| {
            if FILLED.contains(&kind) && named(symbol) && !offsets.contains(&offset) {
                offsets.push(offset);
            }
        };
        for relocation in dynamic.addend_relocs().map(|table| table.entries()).unwrap_or_default() {
            take(relocation.symbol_type(), relocation.symbol_index(), relocation.r_offset);
        }
        match dynamic.plt() {
            Some(RelocationTable::WithAddend(table)) => {
                for relocation in table.entries() {
                    take(relocation.symbol_type(), relocation.symbol_index(), relocation.r_offset);
                }
            }
            Some(RelocationTable::WithoutAddend(table)) => {
                for relocation in table.entries() {
                    take(relocation.symbol_type(), relocation.symbol_index(), relocation.r_offset);
                }
            }
            None => {}
        }
        // A relocation's offset is from the library's base.
        offsets
            .into_iter()
            .filter_map(|offset| usize::try_from(offset).ok())
            .map(|offset| Self(base.wrapping_add(offset) as *const AtomicUsize))
            .collect()
    }

    /// Puts `function` in the slot, and returns the address it held. A thread
    /// that calls through the slot meanwhile calls one or the other.
    ///
    /// The address it held is the function only where the dynamic linker
    /// has filled in the slot: in a lazy GOT, it's the linker's own until the
    /// function is first called, which mustn't be called but through the
    /// procedure linkage table.
    ///
    /// # Safety
    ///
    /// `function` must be the address of a function that takes and returns
    /// what the import does, by its calling convention, and that stays loaded
    /// for as long as the library may call it.
    pub unsafe fn replace(self, function: usize) -> io::Result<usize> {
        let address = self.0 as usize;
        let writable = writable(address)?;
        // SAFETY: sysconf() takes any name.
        let page_size =
            usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).map_err(|_| io::Error::last_os_error())?;
        let page = (address / page_size * page_size) as *mut libc::c_void;

        // SAFETY: find_all()'s caller vouched for the library the slot is in,
        // whose page this is, mapped as one of its own. The caller vouches for
        // what the library then calls.
        unsafe {
            if !writable && libc::mprotect(page, page_size, libc::PROT_READ | libc::PROT_WRITE) != 0 {
                return Err(io::Error::last_os_error());
            }
            let held = (*self.0).swap(function, Ordering::SeqCst);

            // If this fails, the page stays writable, which nothing that reads
            // it minds.
            if !writable {
                libc::mprotect(page, page_size, libc::PROT_READ);
            }
            Ok(held)
        }
    }
}

/// Whether the mapping that holds `address` is writable, by
/// `/proc/self/maps`: a line for each mapping, as `start-end perms ...`, in
/// hexadecimal, and perms as `rw-p` (proc(5)).
fn writable(address: usize) -> io::Result<bool> {
    let maps = fs::read_to_string("/proc/self/maps")?;
    maps.lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let (start, end) = fields.next()?.split_once('-')?;
            let (start, end) = (usize::from_str_radix(start, 16).ok()?, usize::from_str_radix(end, 16).ok()?);
            (start..end)
                .contains(&address)
                .then(|| fields.next().is_some_and(|perms| perms.as_bytes().get(1) == Some(&b'w')))
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no mapping holds the slot"))
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn forty_two() -> libc::pid_t {
        42
    }

    /// `forty_two()`'s address, as a slot holds it.
    fn replacement() -> usize {
        forty_two as extern "C" fn() -> libc::pid_t as usize
    }

    /// The test program itself, whose path the dynamic linker leaves empty.
    fn this_program(path: &str) -> bool {
        path.is_empty()
    }

    /// The test program calls `getppid` through its GOT, which Rust's linker
    /// arguments make read-only (`-z relro -z now`), so this writes a
    /// protected page, and puts its protection back.
    #[test]
    fn an_import_is_found_and_replaced() {
        // SAFETY: it takes no arguments.
        let parent = unsafe { libc::getppid() };
        // SAFETY: the program stays loaded while it runs.
        let slots = unsafe { Slot::find_all(this_program, "getppid") };
        assert!(!slots.is_empty(), "the program's import");
        let protected: Vec<bool> = slots.iter().map(|slot| writable(slot.0 as usize).expect("its mapping")).collect();

        // SAFETY: the replacement takes and returns what getppid() does, and
        // is this program's own.
        let held: Vec<usize> =
            slots.iter().map(|slot| unsafe { slot.replace(replacement()) }.expect("replacing it")).collect();
        // SAFETY: it takes no arguments.
        let through = unsafe { libc::getppid() };
        for (slot, held) in slots.iter().zip(&held) {
            // SAFETY: the function that was there.
            assert_eq!(unsafe { slot.replace(*held) }.expect("putting it back"), replacement());
        }

        assert_eq!(through, 42, "a call through the slot reaches the replacement");
        // SAFETY: it takes no arguments.
        assert_eq!(unsafe { libc::getppid() }, parent);
        for (slot, was) in slots.iter().zip(protected) {
            assert_eq!(writable(slot.0 as usize).expect("its mapping"), was, "the page's protection is put back");
        }
    }

    #[test]
    fn what_a_library_does_not_import_has_no_slot() {
        // SAFETY: the program stays loaded while it runs.
        assert!(unsafe { Slot::find_all(this_program, "chronotv_imports_nothing_by_this_name") }.is_empty());
        // SAFETY: as above.
        assert!(unsafe { Slot::find_all(|path| path.ends_with("/no-such-library.so"), "getppid") }.is_empty());
    }
}
