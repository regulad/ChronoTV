// SPDX-License-Identifier: AGPL-3.0-or-later

//! The installer's custom actions, which Windows Installer runs from this DLL
//! (AGENTS.md, "Keeping the clock accurate"): the installer's half of keeping
//! the clock accurate, which takes the administrator rights only it has, and
//! a check of the processor. The package's `CustomAction` table
//! (`installer/src/main.rs`) names each by its entry point here.
//!
//! - [`CheckProcessor`], before the launch conditions: whether this is an
//!   x86-64 PC, and whether its processor has AVX2, which the plugin is
//!   compiled for (AGENTS.md, "Scope" and "Building"). This DLL is built
//!   without AVX2, so that it runs where the plugin can't, and setup can say
//!   so.
//! - [`CheckClock`], before the pages: whether the clock passes the plugin's
//!   own check (`chronotv-timesync`), and whether Group Policy manages
//!   Windows Time, for the pages to say so. Where either holds, the pages
//!   gray out "Keep this computer's clock accurate," which it unticks where
//!   Group Policy manages a clock that fails. Where the clock passes but
//!   Windows Time doesn't use Cloudflare's server, and could
//!   (`chronotv_timesync::server_offered`), the Clock page offers it.
//! - [`ApplyClock`], when "Keep this computer's clock accurate" is ticked, at
//!   install or repair: Microsoft's high-accuracy profile for Windows Time,
//!   and Windows Time kept running. It changes nothing on a computer that
//!   passes the check already, or whose time settings Group Policy manages.
//!   Where Windows Time isn't registered as a service, it registers it first
//!   (`w32tm /register`), which also gives it Windows' default settings.
//! - [`ApplyServer`], when "Use Cloudflare's time server" is ticked, at
//!   install or upgrade: Cloudflare's server where the offer holds, which it
//!   checks again, so that an upgrade from a version that left Windows' own
//!   server gets it too, though its clock passes and ApplyClock changes
//!   nothing.
//! - [`ResetClock`], when "Reset time settings (not recommended)" is ticked
//!   as ChronoTV is removed: Windows' own reset of Windows Time, or only its
//!   registration where it isn't registered.
//!
//! ApplyClock, ApplyServer and ResetClock run deferred, as SYSTEM, and check
//! for themselves: they read no properties. None fails the install: what one
//! can't do it says in the install's log (`msiexec /l*v`), and the plugin
//! warns at OBS's start while the clock still fails the check.
//!
//! ApplyClock and ApplyServer have no rollback action: they're the last
//! actions before `InstallFinalize`, so only cancelling during one would roll
//! the install back around it, and its settings are then left as it made
//! them.
//!
//! Diagnostics (AGENTS.md, "Diagnostics"; PRIVACY.md): every action reports
//! to Sentry's `chronotv-installer` project (`chronotv-diagnostics`), as
//! Warlock's custom actions do, unless `DO_NOT_TRACK` is set in its own
//! environment:
//!
//! - each action as a transaction, with what it found and did, and its
//!   failures as errors; the crashes of its own code, and its panics;
//! - the install's kind (install, upgrade, repair, uninstall), its UI, and
//!   the options chosen, which immediate actions read from its properties
//!   (deferred ones can't);
//! - how the install ended: [`Finished`] after `InstallFinalize`; [`Failed`]
//!   and [`Cancelled`] from the Failed and Cancelled pages' Finish, or,
//!   without the full UI, as the execute sequence's ending actions; and why
//!   it refused to install, if it did, from the launch conditions'
//!   properties, which makes a failure a failed precondition rather than an
//!   error.
//!
//! Windows Installer may unload this DLL between actions, so each starts and
//! stops the diagnostics itself.
//!
//! The build decides three things, by the environment `rustc` runs in, as it
//! does for the plugin (AGENTS.md, "Diagnostics"): `CHRONOTV_RELEASE` and
//! `CHRONOTV_ENVIRONMENT`, which every event names, and `CHRONOTV_DSNS`, `1`
//! where the DSN is built in, for a release. It also links the C runtime in
//! (`-C target-feature=+crt-static`) and names no processor (`target-cpu`):
//! Windows Installer loads this DLL as ChronoTV is removed too, when the
//! Visual C++ runtime may be gone, and on a processor without AVX2, where it
//! refuses the install (AGENTS.md, "Building"). So nothing here may need
//! either.
//!
//! Only `install.rs`, which calls Windows Installer, and `windows.rs`, which
//! calls Windows, have `unsafe`.

// Windows Installer's alone, so empty on any other platform.
#![cfg(windows)]

#[forbid(unsafe_code)]
mod actions;
mod install;
#[forbid(unsafe_code)]
mod profile;
#[forbid(unsafe_code)]
mod properties;
#[forbid(unsafe_code)]
mod report;
mod windows;

use chronotv_diagnostics as diagnostics;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::ApplicationInstallationAndServicing::MSIHANDLE;

use crate::install::Install;
use crate::report::Outcome;

/// The installer's Sentry project, `regulad/chronotv-installer` (platform
/// native, from regulad/homelab's `tofu/sentry`), built in only for a release
/// (`CHRONOTV_DSNS`, `CMakeLists.txt`), and empty otherwise, which sends
/// nothing. A DSN only lets a client send events, so it isn't a secret.
const DSN: &str = match option_env!("CHRONOTV_DSNS") {
    // By its bytes: a constant can't compare strings yet.
    Some(built_in) if matches!(built_in.as_bytes(), b"1") => {
        "https://74beb885dbd243f6d0c68f8c96475e96@o4506961510596608.ingest.us.sentry.io/4512545198047232"
    }
    _ => "",
};

/// The release every event names: `chronotv@<version>`, with `+<commit>` for
/// any build but a tag's (`CMakeLists.txt`).
const RELEASE: &str = match option_env!("CHRONOTV_RELEASE") {
    Some(release) => release,
    None => "chronotv@dev",
};

/// `production` for a tag's build, `development` for any other.
const ENVIRONMENT: &str = match option_env!("CHRONOTV_ENVIRONMENT") {
    Some(environment) => environment,
    None => "development",
};

/// `text` in UTF-16, with a terminator.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Runs `action` as an entry point into ChronoTV's code, in the install that
/// Windows Installer called it with: a crash in it is reported, then goes on
/// to Windows Installer; a panic in it is reported, and stops here
/// (`chronotv_diagnostics::guard`). Always succeeds, so that no action fails
/// the install.
fn run(install: MSIHANDLE, action: fn(&Install)) -> u32 {
    diagnostics::guard((), || action(&Install::new(install)));
    ERROR_SUCCESS
}

/// Before the launch conditions, in both sequences: sets `X64FOUND` where
/// this is an x86-64 PC, and `AVX2FOUND` where its processor has AVX2.
///
/// # Safety
///
/// Windows Installer calls it, with the install's handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CheckProcessor(install: MSIHANDLE) -> u32 {
    run(install, actions::check_processor)
}

/// Before the pages, in the UI sequence: sets `CLOCKOK`, `CLOCKPOLICY` and
/// `CLOUDFLAREOFFER` by the clock's state, and unticks `FIXCLOCK` where Group
/// Policy manages a clock that fails.
///
/// # Safety
///
/// Windows Installer calls it, with the install's handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CheckClock(install: MSIHANDLE) -> u32 {
    run(install, actions::check_clock)
}

/// Deferred, as SYSTEM: Microsoft's high-accuracy profile for Windows Time,
/// and Windows Time kept running, on a clock that fails the check.
///
/// # Safety
///
/// Windows Installer calls it, with the install's handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ApplyClock(install: MSIHANDLE) -> u32 {
    run(install, actions::apply_clock)
}

/// Deferred, as SYSTEM, after ApplyClock: Cloudflare's time server, where
/// the offer holds.
///
/// # Safety
///
/// Windows Installer calls it, with the install's handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ApplyServer(install: MSIHANDLE) -> u32 {
    run(install, actions::apply_server)
}

/// Deferred, as SYSTEM, as ChronoTV is removed: Windows' own reset of Windows
/// Time.
///
/// # Safety
///
/// Windows Installer calls it, with the install's handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ResetClock(install: MSIHANDLE) -> u32 {
    run(install, actions::reset_clock)
}

/// After `InstallFinalize`, in the execute sequence, whatever the UI.
///
/// # Safety
///
/// Windows Installer calls it, with the install's handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Finished(install: MSIHANDLE) -> u32 {
    run(install, |install| actions::ended(install, Outcome::Finished))
}

/// The Failed page's Finish, or without the full UI the execute sequence's
/// ending action.
///
/// # Safety
///
/// Windows Installer calls it, with the install's handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Failed(install: MSIHANDLE) -> u32 {
    run(install, |install| actions::ended(install, Outcome::Failed))
}

/// The Cancelled page's Finish, or without the full UI the execute
/// sequence's ending action.
///
/// # Safety
///
/// Windows Installer calls it, with the install's handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Cancelled(install: MSIHANDLE) -> u32 {
    run(install, |install| actions::ended(install, Outcome::Cancelled))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_decides_what_is_sent_and_as_what() {
        // The DSN only where the build says 1, as CMake does for a release;
        // any other build sends nothing, and names itself a development one.
        assert_eq!(DSN.is_empty(), option_env!("CHRONOTV_DSNS") != Some("1"));
        assert!(DSN.is_empty() || DSN.starts_with("https://"));
        assert_eq!(RELEASE, option_env!("CHRONOTV_RELEASE").unwrap_or("chronotv@dev"));
        assert_eq!(ENVIRONMENT, option_env!("CHRONOTV_ENVIRONMENT").unwrap_or("development"));
    }
}
