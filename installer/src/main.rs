// SPDX-License-Identifier: AGPL-3.0-or-later
//! chronotv-msi: builds ChronoTV's Windows Installer package,
//! for winget as `Regulad.ChronoTV`, as Warlock's and Koala's are
//! built: with Windows' own tools only, the Windows Installer API (`msi.dll`)
//! writing the database and `makecab` packing the files, through
//! `fe-msi-kit`.
//!
//! ```text
//! cmake --preset windows-x64 && cmake --build --preset windows-x64
//! cargo run -p chronotv-msi [-- --arch x64|arm64] [--build-dir DIR] [--config NAME] [--out PATH]
//! cargo run -p chronotv-msi -- winget [--x64 MSI URL] [--arm64 MSI URL] [--out DIR]
//! ```
//!
//! Packages what CMake built for a processor (`build_x64`'s RelWithDebInfo
//! by default, or the `windows-arm64` preset's `build_arm64` for `--arch
//! arm64`) as `target/msi/ChronoTV-<version>-<x64|arm64>.msi`, the version the
//! plugin's own (`buildspec.json`, which CMake writes into the DLL's version
//! resource as text): OBS's major and the release's date, as `33.2026.12.10`,
//! with `_1` and so on for a later release of the day (AGENTS.md,
//! "Versioning"). Windows Installer can't hold a year in its version, so the
//! package's ProductVersion is fe-msi-kit's `date_product_version` of it,
//! `33.26.12101` for `33.2026.12.10_1`, which Settings' installed apps show.
//! The version itself is the package's [`VERSION_PROPERTY`], which winget's
//! manifests carry, with `.1` for `_1` (`date_package_version`). It
//! installs, for every user of the computer, into
//! `C:\ProgramData\obs-studio\plugins\chronotv`, where OBS loads
//! plugins from for all its users, in the layout OBS 33.0 reads there first
//! (`PluginManager::loadPlugins` in its
//! `frontend/plugin-manager/PluginModuleLoader_Windows.cpp`): the DLL in the
//! plugin's folder, beside `data`.
//! - `chronotv.dll`, the plugin, the receiver source included, and its text
//!   (`data\locale`);
//! - the license, `LICENSE.md`;
//! - the privacy policy, `PRIVACY.md`, which the pages show too, and which
//!   winget's manifests link as of the release's tag;
//! - the third-party notices, `THIRD-PARTY-NOTICES.txt`, written as it
//!   packages ([`notices`]): the licenses of the crates linked into the
//!   plugin and the custom actions, which `cargo-about` reads, so it has to
//!   be on `PATH`, and those of `third_party/sentry-native`.
//!
//! Up to 0.2.0 the DLL went in `bin\64bit` under that folder, the only
//! layout OBS 31 and 32 load, which OBS 33.0 calls legacy and loads second
//! (`PluginManager::loadLegacyPlugins`). An upgrade removes that copy with
//! the version that installed it, since the plugin's component is a new one
//! ([`COMPONENT_PLUGIN`]).
//!
//! It installs only where the plugin can run, and says what's missing
//! otherwise:
//! - **OBS Studio** [`OBS_MIN`] or later, found by the folder its installer
//!   records and the version of `obs.dll` in it;
//! - the Visual C++ runtime the plugin links to, at least as new as the
//!   toolset that linked it, as Warlock's and Koala's packages check;
//! - for the x64 package, an x86-64 PC whose processor has AVX2, which the
//!   plugin is compiled for (AGENTS.md, "Scope" and "Building"), as the
//!   custom actions' `CheckProcessor` finds: not an Arm PC, though it would
//!   run OBS's x64 build under emulation, and which the ARM64 package is for;
//!   Windows Installer itself installs the ARM64 package only on an Arm PC
//!   (its template, `Arm64;1033`). Each checks its own processor's Visual
//!   C++ runtime, and winget's manifests list both, each with its own.
//!
//! winget installs both first: the manifests [`winget`] writes depend on
//! them. A newer version replaces an older one, and a rebuild of the same
//! version replaces itself; an older one won't install over a newer one.
//!
//! **The clock** (AGENTS.md, "Keeping the clock accurate"): the custom
//! actions' DLL (`crates/chronotv-msi-ca`, which CMake builds) checks the clock before
//! the pages, and, with "Keep this computer's clock accurate" ticked, as it
//! is by default, makes Windows Time keep it accurate at install and repair,
//! unless it passes the check already or Group Policy manages it. Silent
//! installs take that default too; `FIXCLOCK=""` on msiexec's command line
//! leaves the clock alone. Removing with "Reset time settings (not
//! recommended)" ticked (`RESETCLOCK=1`) resets Windows Time's settings.
//!
//! Started by hand, it shows its own pages ([`ui`]); silent installs,
//! winget's among them, show none. After an install or upgrade, its Done
//! page offers to open OBS, ticked (`Open OBS Studio`, [`LAUNCH_OBS`]): its
//! Finish starts `obs64.exe` from OBS's `bin\64bit` ([`LAUNCH`]), as OBS's
//! own updater starts it (`LaunchOBS` in `frontend/updater/updater.cpp`),
//! without waiting for it. It runs as setup's pages do: as the user who
//! started setup, elevated only where setup was started elevated.

mod license;
mod notices;
mod ui;

use std::path::{Path, PathBuf};

use fe_msi_kit::winget::{self, Dependency, Manifest};
use fe_msi_kit::{
    Architecture, CA_CONTINUE, CA_DEFERRED, CA_DLL, CA_NO_IMPERSONATE, COMPONENT_64BIT, Database, HKLM, LOCATOR_64BIT,
    LOCATOR_DIRECTORY, Payload, Result, Search, Summary, Table, UPGRADE_MAX_INCLUSIVE, UPGRADE_MIGRATE_FEATURES,
    UPGRADE_ONLY_DETECT, VcRuntime, date_product_version, file_table, media_table, n, new_guid, package_properties,
    runtime_min, s, schema, sequence, version_string, with_sizes,
};

// GUIDs that never change, each generated with PowerShell 7.6.10's
// `[guid]::NewGuid()`.
// - The upgrade code ties every version together, OpenClockInject's, as
//   ChronoTV was named until 0.1.3, included: Windows Installer finds an
//   installed one to replace by it. Generated 2026-12-04, while writing this
//   builder.
// - A component's GUID is how Windows Installer counts that component
//   across versions and products, so each stays with its key file's path
//   for good. A new file that isn't one of these goes in a new component
//   with a new GUID, generated the same way and noted here. All five were
//   generated again on 2026-12-08, when the rename moved every key file from
//   `plugins\openclockinject` to `plugins\chronotv`, and the plugin's once
//   more on 2026-12-09, when its key file moved out of `bin\64bit`.
// - Two were retired: `{25F2DAEA-C007-418D-B75B-8C09149A816E}` and
//   `{EB782D37-73E3-4EBE-B18D-283F70374B3F}`, the receiver's module and its
//   text in `plugins\chronotv-receiver`, from 2026-12-09 until the receiver
//   joined the plugin on 2026-12-10. No release had them; an upgrade from a
//   package that did removes them.
// The product code and package code are new for every build (`new_guid`).
const UPGRADE_CODE: &str = "{0DA830C2-3DA3-4F26-9745-2BC42233EDFB}";
/// Key file `chronotv.dll`, in the plugin's folder. Up to 0.2.0 it was
/// `{B9B98F8A-A008-474A-883F-CC0DFB5C2F45}`, with its key file in `bin\64bit`
/// under that folder.
const COMPONENT_PLUGIN: &str = "{C5D5A38D-FFD7-4EC8-BA1B-40BB54BFD094}";
/// Key file `en-US.ini`; with the plugin's other locales, if it gets any.
const COMPONENT_LOCALE: &str = "{0B69E89F-E6B6-4A9F-B4F5-C1BD0C2B4FCC}";
/// Key file `LICENSE.md`.
const COMPONENT_LICENSE: &str = "{303AC801-FCF3-4F2E-88BC-65E5FFECA74D}";
/// Key file `PRIVACY.md`.
const COMPONENT_PRIVACY: &str = "{F4B5ED85-7360-412A-88DB-54575BF8575E}";
/// Key file `THIRD-PARTY-NOTICES.txt` ([`notices`]).
const COMPONENT_NOTICES: &str = "{39865D26-468C-4CD2-A3D6-6969D78E8285}";

/// The least OBS: 33.0.0, the first that loads a plugin from the layout this
/// installs (AGENTS.md, "Scope").
const OBS_MIN: &str = "33.0.0";
/// [`OBS_MIN`] for the file search, which a file at exactly its floor
/// passes only if its language matches (`Search::file`): one below it.
const OBS_FLOOR: &str = "32.65535.65535.65535";
/// Set by AppSearch when OBS is installed at [`OBS_MIN`] or later: `obs.dll`
/// in `bin\64bit` under the folder its installer records in
/// `HKLM\SOFTWARE\OBS Studio` (OBS 32.0.1's, 2026-12-04).
pub const OBS_FOUND: &str = "OBSFOUND";
const OBS_PACKAGE: &str = "OBSProject.OBSStudio";
/// Set by AppSearch to OBS's `bin\64bit`, where `obs64.exe` is; and the
/// Directory entry of that name, which [`LAUNCH`] runs OBS from.
const OBS_BIN: &str = "OBSBIN";

/// Done's "Open OBS Studio", ticked by default.
pub const LAUNCH_OBS: &str = "LAUNCHOBS";
/// The custom action that opens OBS, which Done's Finish runs.
pub const LAUNCH: &str = "LaunchObs";
/// Custom action type 34, `msidbCustomActionTypeExe` +
/// `msidbCustomActionTypeDirectory`: an EXE run with a Directory entry as its
/// working directory (Microsoft Learn, "Custom Action Type 34"), for which
/// fe-msi-kit has no constant.
const CA_EXE_IN_DIRECTORY: i32 = 34;
/// `msidbCustomActionTypeAsync`: with [`CA_CONTINUE`], an EXE that setup
/// doesn't wait for, which runs on after setup ends (Microsoft Learn,
/// "Custom Action Return Processing Options").
const CA_ASYNC: i32 = 128;

/// Set by `CheckProcessor` when this is an x86-64 PC, not an Arm PC running
/// setup under emulation.
const X64_FOUND: &str = "X64FOUND";
/// Set by `CheckProcessor` when the processor has AVX2, or an Arm PC's
/// emulation of one does.
const AVX2_FOUND: &str = "AVX2FOUND";

/// "Keep this computer's clock accurate", ticked by default.
pub const FIX_CLOCK: &str = "FIXCLOCK";
/// "Reset time settings (not recommended)", on removal.
pub const RESET_CLOCK: &str = "RESETCLOCK";
/// Set by `CheckClock` when the clock passes the check.
pub const CLOCK_OK: &str = "CLOCKOK";
/// Set by `CheckClock` when Group Policy manages Windows Time.
pub const CLOCK_POLICY: &str = "CLOCKPOLICY";
/// Set by `CheckClock` where the clock passes but Windows Time could use
/// Cloudflare's server and doesn't (`chronotv_timesync_server_offered`).
pub const CLOUDFLARE_OFFER: &str = "CLOUDFLAREOFFER";
/// "Use Cloudflare's time server", the offer's checkbox, ticked by default.
pub const USE_CLOUDFLARE: &str = "USECLOUDFLARE";

/// The Visual C++ runtime DLL the plugin imports, with the property its
/// search sets and its `short|long` name.
const RUNTIME_DLLS: [(&str, &str); 1] = [("VCRUNTIME140", "VCRT140.DLL|vcruntime140.dll")];
/// The property recording the least runtime version, for `winget`.
const RUNTIME_MIN_PROPERTY: &str = "ChronoTVVcRuntimeMin";
/// The property recording ChronoTV's version, for `winget`: the
/// ProductVersion can't be it (`date_product_version`), as Koala's
/// `KoalaVersion` records Koala's.
const VERSION_PROPERTY: &str = "ChronoTVVersion";

/// As the winget package's publisher, as Warlock's and Koala's.
const MANUFACTURER: &str = "Regulad";
const PACKAGE: &str = "Regulad.ChronoTV";
const REPOSITORY: &str = "https://github.com/regulad/ChronoTV";
const DESCRIPTION: &str = "Stamps every video frame OBS Studio streams with the time OBS rendered it";
const CABINET: &str = "chronotv.cab";
/// The custom actions' DLL, in the Binary table.
const CUSTOM_ACTIONS: &str = "ChronoTVCustomActions";
/// How setup ended, for the diagnostics (`crates/chronotv-msi-ca`): the custom
/// actions' entry points, which `ui` names too.
pub const FINISHED: &str = "Finished";
pub const FAILED: &str = "Failed";
pub const CANCELLED: &str = "Cancelled";
/// An install without the full UI (`UILevel` 5), whose own pages report how
/// it ended: silent (2), basic (3) or reduced (4).
const NO_FULL_UI: &str = "UILevel < 5";

/// The repository.
fn root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    // Without the `\\?\` prefix canonicalize adds, which makecab can't read.
    let root = root.canonicalize().unwrap_or(root);
    PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"))
}

/// Cargo's folder for what it builds, the workspace's, at the repository's
/// root: the package goes there too, and what's written on the way to it.
fn target(root: &Path) -> PathBuf {
    root.join("target")
}

/// The plugin's locales, `locale\*.ini` in its `data`: (name, source), en-US's
/// first, its locale component's key file. Anything else in `data` is
/// refused, so that a new kind of file isn't left out unnoticed.
fn locales(data: &Path) -> Result<Vec<(String, PathBuf)>> {
    for entry in std::fs::read_dir(data)? {
        let name = entry?.file_name();
        if name != "locale" {
            return Err(format!("{}: {name:?} isn't packaged (only locale is)", data.display()).into());
        }
    }
    let mut ini: Vec<(String, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(data.join("locale"))? {
        let path = entry?.path();
        let name = path.file_name().and_then(|n| n.to_str()).ok_or("a locale's name isn't text")?.to_string();
        if !name.ends_with(".ini") {
            return Err(format!("{}: isn't a locale", path.display()).into());
        }
        ini.push((name, path));
    }
    ini.sort_by_key(|(name, _)| (name != "en-US.ini", name.clone()));
    if ini.first().is_none_or(|(name, _)| name != "en-US.ini") {
        return Err(format!("{}: no locale/en-US.ini", data.display()).into());
    }
    Ok(ini)
}

/// A File key from a file's name: Windows Installer's identifiers take no
/// hyphens.
fn file_key(file_name: &str) -> String {
    file_name.replace('-', "_")
}

/// Every table, filled in, for a package for `arch`. `version` is the
/// plugin's, and `product_version` the package's, mapped from it;
/// `runtime_min` the least Visual C++ runtime (`14.50`) the plugin needs;
/// `license` and `privacy` the license and privacy pages' RTF.
fn tables(
    arch: Architecture,
    (version, product_version): (&str, &str),
    product_code: &str,
    runtime_min: &str,
    (license, privacy): (&str, &str),
    files: &[(Payload, u64)],
) -> Vec<Table> {
    let ui = ui::build(license, privacy);
    let ui_properties = ui.properties();
    let mut all = ui.into_tables();
    let runtime = VcRuntime { dlls: &RUNTIME_DLLS, min: runtime_min.to_string() };

    let mut property = schema::property();
    // Set in the UI (FindRelatedProducts, AppSearch, the checkboxes), used
    // by the elevated part.
    let secure = format!("OLDERFOUND;NEWERFOUND;{OBS_FOUND};{FIX_CLOCK};{USE_CLOUDFLARE};{RESET_CLOCK}");
    for (k, v) in [
        (RUNTIME_MIN_PROPERTY, runtime_min),
        (VERSION_PROPERTY, version),
        ("ProductCode", product_code),
        ("UpgradeCode", UPGRADE_CODE),
        ("ProductName", "ChronoTV for OBS"),
        ("ProductVersion", product_version),
        ("Manufacturer", MANUFACTURER),
        ("ProductLanguage", "1033"),
        ("ALLUSERS", "1"),
        // ARPNOMODIFY is left unset, unlike Warlock's and Koala's: Settings'
        // Modify opens Repair, which the plugin's clock warning points at.
        ("ARPCOMMENTS", DESCRIPTION),
        ("ARPURLINFOABOUT", REPOSITORY),
        (FIX_CLOCK, "1"),
        (USE_CLOUDFLARE, "1"),
        (LAUNCH_OBS, "1"),
        ("SecureCustomProperties", &secure),
    ] {
        property.row(vec![s(k), s(v)]);
    }
    for (k, v) in &ui_properties {
        property.row(vec![s(k), s(v)]);
    }
    all.push(property);

    // C:\ProgramData\obs-studio\plugins\chronotv, with the plugin in it and
    // its data under it. Short names only count where long names don't.
    let directories = [
        ("CommonAppDataFolder", "TARGETDIR", "."),
        ("ObsStudio", "CommonAppDataFolder", "OBSSTUDI|obs-studio"),
        ("ObsPlugins", "ObsStudio", "plugins"),
        ("PLUGINDIR", "ObsPlugins", "CHRONOTV|chronotv"),
        ("Data", "PLUGINDIR", "data"),
        ("Locale", "Data", "locale"),
    ];
    let components = [
        ("Plugin", COMPONENT_PLUGIN, "PLUGINDIR", "chronotv.dll"),
        ("Locale", COMPONENT_LOCALE, "Locale", "en_US.ini"),
        ("License", COMPONENT_LICENSE, "PLUGINDIR", "LICENSE.md"),
        ("Privacy", COMPONENT_PRIVACY, "PLUGINDIR", "PRIVACY.md"),
        ("Notices", COMPONENT_NOTICES, "PLUGINDIR", "THIRD_PARTY_NOTICES.txt"),
    ];

    let mut directory = schema::directory();
    for (dir, parent, name) in directories {
        directory.row(vec![s(dir), s(parent), s(name)]);
    }
    directory.row(vec![s("TARGETDIR"), None, s("SourceDir")]);
    // OBS's `bin\64bit`, for LAUNCH to run OBS from: AppSearch sets the
    // property of its name before CostFinalize, which takes that as its path.
    // No component is in it, so nothing is installed or created there.
    directory.row(vec![s(OBS_BIN), s("TARGETDIR"), s(".")]);
    all.push(directory);

    let mut component = schema::component();
    for &(name, guid, dir, key) in &components {
        component.row(vec![s(name), s(guid), s(dir), n(COMPONENT_64BIT), None, s(key)]);
    }
    all.push(component);

    let mut feature = schema::feature();
    feature.row(vec![s("ChronoTV"), None, s("ChronoTV for OBS"), s(DESCRIPTION), n(1), n(1), None, n(0)]);
    all.push(feature);

    let mut feature_components = schema::feature_components();
    for (name, ..) in components {
        feature_components.row(vec![s("ChronoTV"), s(name)]);
    }
    all.push(feature_components);

    all.push(file_table(files));
    all.push(media_table(CABINET, files.len()));
    // The custom actions' DLL; Database::binary adds its row.
    all.push(schema::binary());

    let mut custom_action = schema::custom_action();
    let elevated = CA_DLL | CA_DEFERRED | CA_NO_IMPERSONATE;
    for (action, kind) in [
        ("CheckProcessor", CA_DLL),
        ("CheckClock", CA_DLL),
        ("ApplyClock", elevated),
        ("ApplyServer", elevated),
        ("ResetClock", elevated),
    ] {
        custom_action.row(vec![s(action), n(kind), s(CUSTOM_ACTIONS), s(action), None]);
    }
    // Their return value isn't checked: a report never fails setup.
    for action in [FINISHED, FAILED, CANCELLED] {
        custom_action.row(vec![s(action), n(CA_DLL | CA_CONTINUE), s(CUSTOM_ACTIONS), s(action), None]);
    }
    custom_action.row(vec![
        s(LAUNCH),
        n(CA_EXE_IN_DIRECTORY | CA_CONTINUE | CA_ASYNC),
        s(OBS_BIN),
        s(&format!("\"[{OBS_BIN}]obs64.exe\"")),
        None,
    ]);
    all.push(custom_action);

    let mut upgrade = schema::upgrade();
    upgrade
        // Up to and including this version: replaced.
        .row(vec![
            s(UPGRADE_CODE),
            None,
            s(product_version),
            None,
            n(UPGRADE_MIGRATE_FEATURES | UPGRADE_MAX_INCLUSIVE),
            None,
            s("OLDERFOUND"),
        ])
        // Newer: only noticed, to refuse the install.
        .row(vec![s(UPGRADE_CODE), s(product_version), None, None, n(UPGRADE_ONLY_DETECT), None, s("NEWERFOUND")]);
    all.push(upgrade);

    // The Visual C++ runtime, by its DLL in System32; OBS, by `obs.dll`
    // under the folder its installer records.
    let mut search = Search::new();
    runtime.search(&mut search);
    let folder = LOCATOR_DIRECTORY | LOCATOR_64BIT;
    search.registry("SigObsFolder", HKLM, r"SOFTWARE\OBS Studio", "", folder, &[]).file_under(
        "SigObs",
        "obs.dll",
        Some(OBS_FLOOR),
        "SigObsFolder",
        r"bin\64bit",
        &[OBS_FOUND],
    );
    // And that folder itself: a DrLocator signature with no Signature row is
    // a folder (Microsoft Learn, "DrLocator Table").
    search.dr_locator.row(vec![s("SigObsBin"), s("SigObsFolder"), s(r"bin\64bit"), n(0)]);
    search.app_search.row(vec![s(OBS_BIN), s("SigObsBin")]);
    all.extend(search.into_tables());

    let (runtime_found, runtime_missing) = runtime.launch_condition_for(arch, "ChronoTV");
    let mut launch = schema::launch_condition();
    launch
        .row(vec![s("VersionNT64"), s("ChronoTV needs 64-bit Windows.")])
        .row(vec![s("NOT NEWERFOUND"), s("A newer version of ChronoTV is already installed.")])
        .row(vec![s(&runtime_found), s(&runtime_missing)]);
    // The processor's, for the x64 package alone, which Windows Installer
    // would install on an Arm PC under its emulation: Windows Installer
    // itself refuses an Arm64 package anywhere but on Arm (Microsoft Learn,
    // "Template Summary"). Neither is needed to repair or remove it, and
    // only one is about the processor: on an Arm PC, the first, whatever its
    // emulation offers.
    if arch == Architecture::X64 {
        launch
            .row(vec![
                s(&format!("Installed OR {X64_FOUND}")),
                s("This is ChronoTV's package for x86-64 (Intel or AMD) PCs, and this one has an Arm processor: \
                   install ChronoTV's ARM64 package instead."),
            ])
            .row(vec![
                s(&format!("Installed OR {AVX2_FOUND} OR NOT {X64_FOUND}")),
                s("ChronoTV needs a processor with AVX2, and this one doesn't have it."),
            ]);
    }
    launch.row(vec![
        s(&format!("Installed OR {OBS_FOUND}")),
        s(&format!(
            "ChronoTV needs OBS Studio {OBS_MIN} or later. Install it first (winget install \
                 {OBS_PACKAGE}, or https://obsproject.com), then run this again."
        )),
    ]);
    all.push(launch);

    let ui_sequence: Vec<(&str, Option<&str>, i32)> = [
        ("FindRelatedProducts", None, 25),
        ("AppSearch", None, 50),
        // In both sequences, as AppSearch is: silent installations skip this one.
        ("CheckProcessor", None, 75),
        ("LaunchConditions", None, 100),
        // After LaunchConditions, before the pages, which show what it found.
        ("CheckClock", None, 150),
        ("CostInitialize", None, 800),
        ("FileCost", None, 900),
        ("CostFinalize", None, 1000),
        ("MigrateFeatureStates", None, 1200),
        ("ExecuteAction", None, 1300),
    ]
    .into_iter()
    .chain(fe_msi_kit::ui::sequence(ui::FIRST))
    .collect();
    all.push(sequence("InstallUISequence", &ui_sequence));
    let apply = format!("{FIX_CLOCK} AND NOT REMOVE~=\"ALL\"");
    // At install or upgrade, where the Clock page offers it; not at repair,
    // whose page doesn't.
    let server = format!("{USE_CLOUDFLARE} AND NOT Installed");
    // Not when an upgrade removes the old version.
    let reset = format!("{RESET_CLOCK} AND REMOVE~=\"ALL\" AND NOT UPGRADINGPRODUCTCODE");
    all.push(sequence(
        "InstallExecuteSequence",
        &[
            ("FindRelatedProducts", None, 25),
            ("AppSearch", None, 50),
            ("CheckProcessor", None, 75),
            ("LaunchConditions", None, 100),
            ("ValidateProductID", None, 700),
            ("CostInitialize", None, 800),
            ("FileCost", None, 900),
            ("CostFinalize", None, 1000),
            ("MigrateFeatureStates", None, 1200),
            ("InstallValidate", None, 1400),
            ("InstallInitialize", None, 1500),
            ("ProcessComponents", None, 1600),
            ("UnpublishFeatures", None, 1800),
            ("RemoveFiles", None, 3500),
            ("RemoveFolders", None, 3600),
            ("CreateFolders", None, 3700),
            ("InstallFiles", None, 4000),
            ("RegisterUser", None, 6000),
            ("RegisterProduct", None, 6100),
            ("PublishFeatures", None, 6300),
            ("PublishProduct", None, 6400),
            // The old version goes after the new is in, as Koala's does: a
            // component both have keeps its files.
            ("InstallExecute", None, 6500),
            ("RemoveExistingProducts", None, 6550),
            // Last, so that nothing after it can roll the install back
            // (crates/chronotv-msi-ca).
            ("ResetClock", Some(&reset), 6580),
            ("ApplyClock", Some(&apply), 6590),
            // After ApplyClock, which gives a clock that fails Cloudflare's
            // server itself.
            ("ApplyServer", Some(&server), 6595),
            ("InstallFinalize", None, 6600),
            // How it ended, for the diagnostics, as Warlock's: finished,
            // whatever the UI; with no full UI, failed or cancelled as the
            // ending actions (with one, the Failed and Cancelled pages' Finish
            // reports it, `ui`).
            (FINISHED, None, 6650),
            (CANCELLED, Some(NO_FULL_UI), -2),
            (FAILED, Some(NO_FULL_UI), -3),
        ],
    ));
    all.push(sequence(
        "AdminUISequence",
        &[
            ("CostInitialize", None, 800),
            ("FileCost", None, 900),
            ("CostFinalize", None, 1000),
            ("ExecuteAction", None, 1300),
        ],
    ));
    all.push(sequence(
        "AdminExecuteSequence",
        &[
            ("CostInitialize", None, 800),
            ("FileCost", None, 900),
            ("CostFinalize", None, 1000),
            ("InstallValidate", None, 1400),
            ("InstallInitialize", None, 1500),
            ("InstallAdminPackage", None, 3900),
            ("InstallFiles", None, 4000),
            ("InstallFinalize", None, 6600),
        ],
    ));
    all.push(sequence(
        "AdvtExecuteSequence",
        &[
            ("CostInitialize", None, 800),
            ("CostFinalize", None, 1000),
            ("InstallValidate", None, 1400),
            ("InstallInitialize", None, 1500),
            ("PublishFeatures", None, 6300),
            ("PublishProduct", None, 6400),
            ("InstallFinalize", None, 6600),
        ],
    ));
    all
}

/// The version of the plugin DLL at `plugin`, from its version resource's
/// `ProductVersion` text, which CMake writes from `buildspec.json`, and the
/// ProductVersion it maps to: `33.2026.12.10_1` and `33.26.12101`. The text,
/// since the resource's numbers, `33.2026.1210.1`, aren't the version as
/// written (`CMakeLists.txt`).
fn versions_of(plugin: &Path) -> Result<(String, String)> {
    let version = version_string(plugin, "ProductVersion")
        .ok_or_else(|| format!("{}: no ProductVersion in its version resource", plugin.display()))?;
    let product_version = date_product_version(&version)?;
    Ok((version, product_version))
}

fn build(root: &Path, arch: Architecture, build_dir: &Path, config: &str, out: Option<PathBuf>) -> Result<()> {
    let built = build_dir.join(config);
    let plugin = built.join("chronotv.dll");
    // Cargo's name for the library of `chronotv-msi-ca`.
    let custom_actions = built.join("chronotv_msi_ca.dll");
    let (version, product_version) = versions_of(&plugin)?;
    let notices = target(root).join(notices::FILE);
    std::fs::create_dir_all(notices.parent().ok_or("no folder for the notices")?)?;
    std::fs::write(&notices, notices::generate(root, notices::Product::Windows)?)?;
    // The File key, the component, the `short|long` name, the source, and
    // whether it's vital.
    let mut payload = vec![
        ("chronotv.dll".to_string(), "Plugin", "CHRONOTV.DLL|chronotv.dll".to_string(), plugin.clone(), true),
        ("LICENSE.md".into(), "License", "LICENSE.MD|LICENSE.md".into(), root.join("LICENSE.md"), false),
        ("PRIVACY.md".into(), "Privacy", "PRIVACY.MD|PRIVACY.md".into(), root.join("PRIVACY.md"), false),
        (file_key(notices::FILE), "Notices", format!("NOTICES.TXT|{}", notices::FILE), notices, false),
    ];
    for (i, (name, source)) in locales(&root.join("data"))?.into_iter().enumerate() {
        payload.push((file_key(&name), "Locale", format!("LOCALE{i}.INI|{name}"), source, true));
    }
    let files = with_sizes(payload.into_iter().map(|(key, component, name, source, vital)| Payload {
        key,
        component: component.to_string(),
        name,
        source,
        vital,
    }))?;

    let runtime_min = runtime_min(&[plugin.as_path()])?;
    let license = license::page(root)?;
    let privacy = license::privacy(root)?;
    let out = out.unwrap_or_else(|| target(root).join("msi").join(package_name(&version, arch)));
    // Absolute: Windows Installer's import refuses a relative path (161).
    let out = std::path::absolute(out)?;
    std::fs::create_dir_all(out.parent().ok_or("no folder for --out")?)?;

    let product_code = new_guid()?;
    let package_code = new_guid()?;
    let db = Database::create(&out)?;
    for t in tables(arch, (&version, &product_version), &product_code, &runtime_min, (&license, &privacy), &files) {
        db.import(&t)?;
    }
    db.cabinet(CABINET, &files)?;
    db.binary(CUSTOM_ACTIONS, &custom_actions)?;
    db.summary(&Summary {
        subject: "ChronoTV for OBS",
        author: MANUFACTURER,
        keywords: "Installer, OBS Studio, plugin, timestamps",
        comments: "This installer database contains the logic and data required to install ChronoTV for OBS.",
        // Its processor, and English.
        template: &format!("{};1033", arch.platform()),
        package_code: &package_code,
        application: "chronotv-msi (Windows Installer API)",
    })?;
    db.commit()?;
    println!(
        "{} (ChronoTV for OBS {version}, ProductVersion {product_version}, product code {product_code}, Visual C++ \
         runtime {runtime_min} or later)",
        out.display()
    );
    Ok(())
}

/// The package's file name, which build.yml and winget's manifests take it by.
fn package_name(version: &str, arch: Architecture) -> String {
    format!("ChronoTV-{version}-{}.msi", arch.winget())
}

/// Writes winget's three manifests (version, installer, default locale) for
/// the `packages`, one for each processor, each with where it's downloaded
/// from, into `out` (by default `target/msi/winget/<version>`). Each depends on
/// its processor's Visual C++ runtime, and all on OBS Studio.
fn winget(packages: &[(Architecture, PathBuf, String)], out: Option<PathBuf>) -> Result<()> {
    let mut read = Vec::new();
    for (arch, msi, url) in packages {
        let p = package_properties(msi)?;
        let get = |k: &str| p.get(k).cloned().ok_or_else(|| format!("{}: no {k} property", msi.display()));
        let runtime = VcRuntime { dlls: &RUNTIME_DLLS, min: get(RUNTIME_MIN_PROPERTY)? };
        read.push((*arch, msi, url, get(VERSION_PROPERTY)?, [runtime.dependency_for(*arch)], p));
    }
    let version = read.first().map(|r| r.3.clone()).ok_or(USAGE)?;
    if let Some(other) = read.iter().find(|r| r.3 != version) {
        return Err(format!("{} is ChronoTV {}, not {version}", other.1.display(), other.3).into());
    }
    // ChronoTV's version, which winget carries as its own, with `.1` for `_1`
    // (`date_package_version`); winget knows the installed product by its
    // ProductVersion.
    let package_version = winget::date_package_version(&version);
    let dependencies = [Dependency { package: OBS_PACKAGE, min_version: Some(OBS_MIN.into()) }];
    let manifest = Manifest {
        package: PACKAGE,
        name: "ChronoTV for OBS",
        generator: "chronotv-msi",
        license: "AGPL-3.0-or-later",
        short_description: DESCRIPTION,
        // The privacy policy as of this version's tag, as Warlock's: build.yml
        // tags `v<version>`.
        privacy_url: Some(format!("{REPOSITORY}/blob/v{version}/PRIVACY.md")),
        dependencies_note: Some("OBS Studio, which loads the plugin, and the Visual C++ runtime it links to."),
        dependencies: &dependencies,
        package_version: Some(&package_version),
    };
    let installers: Vec<winget::Installer> = read
        .iter()
        .map(|(architecture, msi, url, _, runtime, properties)| winget::Installer {
            architecture: *architecture,
            msi,
            properties,
            url,
            dependencies: runtime,
        })
        .collect();
    let manifests = winget::manifests_for(&manifest, &installers)?;
    let dir = out.unwrap_or_else(|| target(&root()).join("msi").join("winget").join(&version));
    std::fs::create_dir_all(&dir)?;
    for (name, text) in manifests {
        std::fs::write(dir.join(&name), text)?;
        println!("{}", dir.join(name).display());
    }
    Ok(())
}

/// The processor `--arch` and `winget` name, as winget does.
fn architecture(name: &str) -> Result<Architecture> {
    Architecture::ALL.into_iter().find(|a| a.winget() == name).ok_or_else(|| format!("no processor {name}").into())
}
const USAGE: &str = "usage: chronotv-msi [--arch x64|arm64] [--build-dir DIR] [--config NAME] [--out PATH]\n       \
                     chronotv-msi winget [--x64 MSI URL] [--arm64 MSI URL] [--out DIR]\n       \
                     chronotv-msi linux-notices [--out PATH]";

/// Writes Linux's tarball's third-party notices to `out` (by default
/// `target/notices/linux/THIRD-PARTY-NOTICES.txt`), which build.yml packs
/// into each tarball.
fn linux_notices(root: &Path, out: Option<PathBuf>) -> Result<()> {
    let out = out.unwrap_or_else(|| target(root).join("notices").join("linux").join(notices::FILE));
    std::fs::create_dir_all(out.parent().ok_or("no folder for --out")?)?;
    std::fs::write(&out, notices::generate(root, notices::Product::Linux)?)?;
    println!("{}", out.display());
    Ok(())
}

fn main() -> Result<()> {
    let root = root();
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().is_some_and(|a| a == "linux-notices") {
        args.next();
        let mut out = None;
        while let Some(a) = args.next() {
            match a.as_str() {
                "--out" => out = Some(PathBuf::from(args.next().ok_or("--out needs a path")?)),
                _ => return Err(format!("unknown argument {a}\n{USAGE}").into()),
            }
        }
        return linux_notices(&root, out);
    }
    if args.peek().is_some_and(|a| a == "winget") {
        args.next();
        let (mut packages, mut out) = (Vec::new(), None);
        while let Some(a) = args.next() {
            match a.as_str() {
                "--x64" | "--arm64" => {
                    let arch = architecture(&a[2..])?;
                    let msi = PathBuf::from(args.next().ok_or_else(|| format!("{a} needs a package and its URL"))?);
                    let url = args.next().ok_or_else(|| format!("{a} needs a URL: where winget downloads it from"))?;
                    packages.push((arch, msi, url));
                }
                "--out" => out = Some(PathBuf::from(args.next().ok_or("--out needs a folder")?)),
                _ => return Err(format!("unknown argument {a}\n{USAGE}").into()),
            }
        }
        return winget(&packages, out);
    }
    // The windows-x64 or windows-arm64 preset's folder and configuration
    // (CMakePresets.json).
    let (mut arch, mut build_dir, mut config, mut out) = (Architecture::X64, None, "RelWithDebInfo".to_string(), None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--arch" => arch = architecture(&args.next().ok_or("--arch needs x64 or arm64")?)?,
            "--build-dir" => build_dir = Some(PathBuf::from(args.next().ok_or("--build-dir needs a folder")?)),
            "--config" => config = args.next().ok_or("--config needs a configuration")?,
            "--out" => out = Some(PathBuf::from(args.next().ok_or("--out needs a path")?)),
            _ => return Err(format!("unknown argument {a}\n{USAGE}").into()),
        }
    }
    let build_dir = build_dir.unwrap_or_else(|| root.join(format!("build_{}", arch.winget())));
    build(&root, arch, &build_dir, &config, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Table> {
        let versions = ("33.2026.12.10_1", "33.26.12101");
        tables(
            Architecture::X64,
            versions,
            "{00000000-0000-0000-0000-000000000000}",
            "14.50",
            ("{\\rtf1 x}", "{\\rtf1 y}"),
            &[],
        )
    }

    /// The package records ChronoTV's version, OBS's major and the date, for
    /// winget, and the ProductVersion it maps to, which the upgrades compare,
    /// and which is above 0.2.0's, the last before the dates.
    #[test]
    fn the_version_is_obs_major_and_the_date() {
        let all = all();
        let property = rows(&all, "Property");
        let value = |k: &str| property.iter().find(|r| r[0] == s(k)).and_then(|r| r[1].clone());
        assert_eq!(value(VERSION_PROPERTY).as_deref(), Some("33.2026.12.10_1"));
        assert_eq!(value("ProductVersion").as_deref(), Some("33.26.12101"));
        let upgrade = rows(&all, "Upgrade");
        assert!(upgrade.iter().all(|r| r[1] == s("33.26.12101") || r[2] == s("33.26.12101")));
        // The plugin's version is buildspec.json's own, at the top level, two
        // spaces in; OBS's is the first under its dependencies.
        let spec = std::fs::read_to_string(root().join("buildspec.json")).unwrap().replace("\r\n", "\n");
        let version = spec.split("\n  \"version\": \"").nth(1).and_then(|rest| rest.split('"').next()).unwrap();
        let obs = spec.split("\"obs-studio\"").nth(1).and_then(|rest| rest.split("\"version\": \"").nth(1));
        let obs_major = obs.and_then(|rest| rest.split('.').next()).unwrap();
        assert!(version.starts_with(&format!("{obs_major}.")), "{version} isn't after OBS {obs_major}'s major");
        assert!(date_product_version(version).is_ok(), "{version}");
        // Above the first date's, 33.2026.12.10, which recorded 33.26.1210
        // before fe-msi-kit 0.4.0, and so above 0.2.0's.
        let as_numbers = |v: &str| v.split('.').map(|p| p.parse::<u32>().unwrap()).collect::<Vec<_>>();
        assert!(as_numbers(&date_product_version(version).unwrap()) > as_numbers("33.26.1210"));
    }

    fn rows<'a>(all: &'a [Table], name: &str) -> &'a [Vec<fe_msi_kit::Cell>] {
        &all.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no {name}")).rows
    }

    /// The custom actions name the properties as the package does.
    #[test]
    fn the_custom_actions_share_the_properties() {
        let crate_source = root().join("crates/chronotv-msi-ca/src");
        let properties = std::fs::read_to_string(crate_source.join("properties.rs")).unwrap();
        let entry_points = std::fs::read_to_string(crate_source.join("lib.rs")).unwrap();
        for p in [
            X64_FOUND,
            AVX2_FOUND,
            FIX_CLOCK,
            CLOCK_OK,
            CLOCK_POLICY,
            CLOUDFLARE_OFFER,
            USE_CLOUDFLARE,
            RESET_CLOCK,
            OBS_FOUND,
            RUNTIME_DLLS[0].0,
        ] {
            assert!(properties.contains(&format!("\"{p}\"")), "properties.rs doesn't name {p}");
        }
        let custom_action = rows(&all(), "CustomAction").to_vec();
        for action in
            ["CheckProcessor", "CheckClock", "ApplyClock", "ApplyServer", "ResetClock", FINISHED, FAILED, CANCELLED]
        {
            assert!(
                entry_points.contains(&format!("extern \"system\" fn {action}(install: MSIHANDLE)")),
                "no {action}"
            );
            assert!(custom_action.iter().any(|r| r[0] == s(action) && r[3] == s(action)), "{action}");
        }
    }

    /// How setup ended reaches the diagnostics once, whatever the UI:
    /// finished after InstallFinalize; failed or cancelled from the Failed
    /// and Cancelled pages' Finish with the full UI, and as the execute
    /// sequence's ending actions without it. None can fail setup.
    #[test]
    fn how_setup_ended_is_reported() {
        let all = all();
        let execute = rows(&all, "InstallExecuteSequence");
        let at = |action: &str| execute.iter().find(|r| r[0] == s(action)).unwrap_or_else(|| panic!("no {action}"));
        let number = |action: &str| -> i32 { at(action)[2].as_deref().unwrap().parse().unwrap() };
        assert!(number(FINISHED) > number("InstallFinalize"));
        assert_eq!(at(FINISHED)[1], None);
        assert_eq!((at(CANCELLED)[1].as_deref(), number(CANCELLED)), (Some(NO_FULL_UI), -2));
        assert_eq!((at(FAILED)[1].as_deref(), number(FAILED)), (Some(NO_FULL_UI), -3));
        for action in [FINISHED, FAILED, CANCELLED] {
            let row = rows(&all, "CustomAction").iter().find(|r| r[0] == s(action)).unwrap();
            assert_eq!(row[1], n(CA_DLL | CA_CONTINUE), "{action}");
        }
        let events = rows(&all, "ControlEvent");
        for (dialog, action) in [("UserExitDlg", CANCELLED), ("FatalErrorDlg", FAILED)] {
            let finish: Vec<_> = events
                .iter()
                .filter(|r| r[0] == s(dialog) && r[1] == s("Finish"))
                .map(|r| (r[2].clone(), r[3].clone()))
                .collect();
            assert!(finish.contains(&(s("DoAction"), s(action))), "{dialog}: {finish:?}");
        }
    }

    /// The clock is kept accurate by default, at install and repair;
    /// Cloudflare's server is offered by default, at install and upgrade; and
    /// the clock is reset only when asked, on removal, never an upgrade's.
    #[test]
    fn the_clock_actions_run_when_asked() {
        let all = all();
        let property = rows(&all, "Property");
        for p in [FIX_CLOCK, USE_CLOUDFLARE] {
            assert!(property.iter().any(|r| r[0] == s(p) && r[1] == s("1")), "{p} isn't ticked");
        }
        assert!(!property.iter().any(|r| r[0] == s(RESET_CLOCK)));
        let secure = property.iter().find(|r| r[0] == s("SecureCustomProperties")).unwrap();
        for p in [FIX_CLOCK, USE_CLOUDFLARE, RESET_CLOCK, OBS_FOUND] {
            assert!(secure[1].as_deref().unwrap().split(';').any(|x| x == p), "{p} isn't secure");
        }
        let execute = rows(&all, "InstallExecuteSequence");
        let at = |action: &str| execute.iter().find(|r| r[0] == s(action)).unwrap_or_else(|| panic!("no {action}"));
        assert_eq!(at("ApplyClock")[1], Some(format!("{FIX_CLOCK} AND NOT REMOVE~=\"ALL\"")));
        assert_eq!(at("ApplyServer")[1], Some(format!("{USE_CLOUDFLARE} AND NOT Installed")));
        assert!(at("ResetClock")[1].as_deref().unwrap().contains("NOT UPGRADINGPRODUCTCODE"));
        // The last actions before InstallFinalize.
        let number = |action: &str| -> i32 { at(action)[2].as_deref().unwrap().parse().unwrap() };
        let later: Vec<&str> = execute
            .iter()
            .filter(|r| {
                let at = r[2].as_deref().unwrap().parse::<i32>().unwrap();
                at > number("RemoveExistingProducts") && at <= number("InstallFinalize")
            })
            .map(|r| r[0].as_deref().unwrap())
            .collect();
        assert_eq!(later, ["ResetClock", "ApplyClock", "ApplyServer", "InstallFinalize"]);
        // CheckClock runs before the pages, in the UI only.
        let ui = rows(&all, "InstallUISequence");
        let check = ui.iter().find(|r| r[0] == s("CheckClock")).unwrap();
        let first = ui.iter().find(|r| r[0] == s(ui::FIRST)).unwrap();
        assert!(check[2].as_deref().unwrap().parse::<i32>().unwrap() < first[2].as_deref().unwrap().parse().unwrap());
        assert!(!execute.iter().any(|r| r[0] == s("CheckClock")));
    }

    /// OBS is found by its folder in the registry, then `obs.dll` under it;
    /// without it, a fresh install stops.
    #[test]
    fn obs_is_required_to_install() {
        let all = all();
        let reg = rows(&all, "RegLocator");
        let folder = reg.iter().find(|r| r[0] == s("SigObsFolder")).unwrap();
        assert_eq!((folder[2].clone(), folder[3].clone()), (s(r"SOFTWARE\OBS Studio"), s("")));
        let dr = rows(&all, "DrLocator").iter().find(|r| r[0] == s("SigObs")).unwrap().clone();
        assert_eq!(dr[1..3], [s("SigObsFolder"), s(r"bin\64bit")]);
        let launch = rows(&all, "LaunchCondition");
        assert!(launch.iter().any(|r| r[0] == Some(format!("Installed OR {OBS_FOUND}"))));
    }

    /// Done opens OBS, ticked by default: `obs64.exe` from the `bin\64bit`
    /// that AppSearch finds as a folder, through a Directory entry of its
    /// property's name, without waiting for it.
    #[test]
    fn done_opens_obs_from_its_folder() {
        let all = all();
        assert!(rows(&all, "Property").iter().any(|r| r[0] == s(LAUNCH_OBS) && r[1] == s("1")));
        let search = rows(&all, "AppSearch").iter().find(|r| r[0] == s(OBS_BIN)).unwrap();
        let folder = rows(&all, "DrLocator").iter().find(|r| r[0] == search[1]).unwrap();
        assert_eq!(folder[1..4], [s("SigObsFolder"), s(r"bin\64bit"), n(0)]);
        // A folder, not a file.
        assert!(!rows(&all, "Signature").iter().any(|r| r[0] == search[1]));
        let directory = rows(&all, "Directory").iter().find(|r| r[0] == s(OBS_BIN)).unwrap();
        assert_eq!(directory[1..3], [s("TARGETDIR"), s(".")]);
        assert!(!rows(&all, "Component").iter().any(|r| r[2] == s(OBS_BIN)));
        let action = rows(&all, "CustomAction").iter().find(|r| r[0] == s(LAUNCH)).unwrap();
        assert_eq!(action[1..4], [n(226), s(OBS_BIN), s("\"[OBSBIN]obs64.exe\"")]);
        // Only Done's Finish runs it, in neither sequence.
        for name in ["InstallUISequence", "InstallExecuteSequence"] {
            assert!(!rows(&all, name).iter().any(|r| r[0] == s(LAUNCH)), "{name}");
        }
    }

    /// The processor is checked before the launch conditions, in both
    /// sequences; on a PC that isn't x86-64, or without AVX2, a fresh
    /// install stops, with only the first reason on an Arm PC.
    #[test]
    fn an_x86_64_processor_with_avx2_is_required_to_install() {
        let all = all();
        for name in ["InstallUISequence", "InstallExecuteSequence"] {
            let at = |action: &str| -> i32 {
                let row = rows(&all, name).iter().find(|r| r[0] == s(action)).unwrap_or_else(|| panic!("{name}"));
                row[2].as_deref().unwrap().parse().unwrap()
            };
            assert!(at("CheckProcessor") < at("LaunchConditions"), "{name}");
        }
        let launch = rows(&all, "LaunchCondition");
        for condition in [format!("Installed OR {X64_FOUND}"), format!("Installed OR {AVX2_FOUND} OR NOT {X64_FOUND}")]
        {
            assert!(launch.iter().any(|r| r[0] == Some(condition.clone())), "{condition}");
        }
    }

    /// The ARM64 package asks nothing of the processor, which Windows
    /// Installer checks for it, and checks ARM64's Visual C++ runtime, where
    /// the x64 package checks x64's.
    #[test]
    fn the_arm64_package_checks_arm64s_runtime() {
        let versions = ("33.2026.12.10_1", "33.26.12101");
        let arm64 =
            tables(Architecture::Arm64, versions, "{00000000-0000-0000-0000-000000000000}", "14.50", ("x", "y"), &[]);
        let launch = rows(&arm64, "LaunchCondition");
        let conditions: Vec<String> = launch.iter().filter_map(|r| r[0].clone()).collect();
        assert!(!conditions.iter().any(|c| c.contains(X64_FOUND) || c.contains(AVX2_FOUND)), "{conditions:?}");
        let runtime = VcRuntime { dlls: &RUNTIME_DLLS, min: "14.50".into() };
        for (arch, all) in [(Architecture::Arm64, &arm64), (Architecture::X64, &all())] {
            let (condition, message) = runtime.launch_condition_for(arch, "ChronoTV");
            let row = rows(all, "LaunchCondition").iter().find(|r| r[0] == Some(condition.clone())).unwrap();
            assert_eq!(row[1], Some(message), "{arch:?}");
        }
        assert_eq!(package_name("33.2026.12.10_1", Architecture::Arm64), "ChronoTV-33.2026.12.10_1-arm64.msi");
        assert_eq!(package_name("33.2026.12.10_1", Architecture::X64), "ChronoTV-33.2026.12.10_1-x64.msi");
    }

    /// The plugin goes in its own folder, beside `data`, where OBS 33.0
    /// looks first, and nothing goes in the legacy `bin\64bit`.
    #[test]
    fn the_plugin_is_beside_its_data() {
        let all = all();
        let plugin = rows(&all, "Component").iter().find(|r| r[0] == s("Plugin")).unwrap().clone();
        assert_eq!((plugin[2].clone(), plugin[5].clone()), (s("PLUGINDIR"), s("chronotv.dll")));
        let directory = rows(&all, "Directory");
        let data = directory.iter().find(|r| r[0] == s("Data")).unwrap();
        assert_eq!((data[1].clone(), data[2].clone()), (s("PLUGINDIR"), s("data")));
        assert!(!directory.iter().any(|r| r[2] == s("bin") || r[2] == s("64bit")));
    }

    /// The receiver is the plugin's, since 2026-12-10: nothing of a module of
    /// its own is left, and no component reuses a GUID, the retired ones
    /// included.
    #[test]
    fn the_receiver_is_the_plugins() {
        let all = all();
        for (table, column) in [("Directory", 0), ("Directory", 2), ("Component", 0), ("FeatureComponents", 1)] {
            let named = |r: &&Vec<fe_msi_kit::Cell>| {
                r[column].as_deref().is_some_and(|name| name.contains("Receiver") || name.contains("chronotv-receiver"))
            };
            assert!(!rows(&all, table).iter().any(|r| named(&r)), "{table}");
        }
        let ids: Vec<_> = rows(&all, "Component").iter().map(|r| r[1].clone()).collect();
        assert!(ids.iter().enumerate().all(|(i, id)| !ids[..i].contains(id)), "a GUID is used twice");
        for retired in ["{25F2DAEA-C007-418D-B75B-8C09149A816E}", "{EB782D37-73E3-4EBE-B18D-283F70374B3F}"] {
            assert!(!ids.contains(&s(retired)), "{retired}");
        }
    }

    /// Every component is the feature's.
    #[test]
    fn every_component_is_installed() {
        let all = all();
        let components: Vec<&str> = rows(&all, "Component").iter().map(|r| r[0].as_deref().unwrap()).collect();
        let featured: Vec<&str> = rows(&all, "FeatureComponents").iter().map(|r| r[1].as_deref().unwrap()).collect();
        assert_eq!(components, featured);
    }

    /// The plugin's locales: en-US's first, and nothing else in its `data`,
    /// with the receiver source's text among the rest.
    #[test]
    fn the_locales_are_packaged() {
        let ini = locales(&root().join("data")).unwrap();
        assert_eq!(ini[0].0, "en-US.ini");
        assert_eq!(file_key(&ini[0].0), "en_US.ini");
        let text = std::fs::read_to_string(&ini[0].1).unwrap();
        assert!(text.lines().any(|line| line.starts_with("ReceiverSource.Name=")));
        assert!(text.lines().any(|line| line.starts_with("ClockSource.Name=")));
    }
}
