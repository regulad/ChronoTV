// SPDX-License-Identifier: AGPL-3.0-or-later
//! Third-party notices: the licenses of the code built into ChronoTV's
//! binaries that isn't its own, which the package installs as
//! `THIRD-PARTY-NOTICES.txt`, as Warlock's does. fe-msi-kit's `notices`
//! writes them, as the package is built.
//!
//! **The crates** linked into the plugin's DLL and the custom actions'
//! ([`SHIPPED`]), and into the receiver's module where the package has it
//! ([`RECEIVER`]), which no release does (AGENTS.md, "Receiving"). FFmpeg's
//! own DLLs, which the receiver's module loads, are OBS's. The kit has
//! cargo-about read each crate's license from its own files, so
//! `cargo-about` has to be on `PATH`. `about.toml`, in the root, is its
//! configuration: the licenses ChronoTV accepts, which are `deny.toml`'s, and
//! where a crate's license is when cargo-about doesn't find it. ChronoTV's
//! own crates aren't third parties, and what only builds or tests it (bindgen,
//! cc) isn't built in.
//!
//! **What isn't a crate** ([`LINKED`]): sentry-native
//! (`third_party/sentry-native`), and the code it vendors that its Windows
//! build compiles in: mpack (`sentry_mpack.c` includes `vendor/mpack.c`) and
//! jsmn (`sentry_json.c` includes `vendor/jsmn.h`). Its `stb_sprintf` is
//! compiled for Linux only, and its libunwind isn't built on Windows (its
//! `CMakeLists.txt`, 0.17.7). Their texts are the submodule's own files, so
//! that they have one copy. Updating sentry-native means reading its
//! `CMakeLists.txt` again for what it compiles in.
//!
//! OBS's libraries and Qt are OBS's own, which the plugin links to and
//! doesn't ship, and the C runtime linked into the custom actions is
//! Microsoft's, which needs no notice.

use std::path::{Path, PathBuf};

use fe_msi_kit::Result;
use fe_msi_kit::notices as kit;

/// The file's name, as installed.
pub const FILE: &str = "THIRD-PARTY-NOTICES.txt";

/// cargo-about's configuration, in the root.
const CONFIG: &str = "about.toml";

/// The crates whose binaries every package installs: the plugin, which CMake
/// links into `chronotv.dll`, and the custom actions' DLL.
const SHIPPED: [&str; 2] = ["crates/chronotv-plugin/Cargo.toml", "crates/chronotv-msi-ca/Cargo.toml"];

/// The crate CMake links into `chronotv-receiver.dll`, in a package that has
/// the receiver's module.
const RECEIVER: &str = "crates/chronotv-receiver-plugin/Cargo.toml";

/// What the list opens with.
const INTRO: &str = "\
ChronoTV's OBS modules and its installer's custom actions are built
with the following free software: Rust crates, each taken under the
license its entry names first, and Sentry's SDK for C, which sends
ChronoTV's diagnostics (PRIVACY.md). Each license follows, by number,
after the list. ChronoTV's own license is in LICENSE.md.";

/// Where a license's text is.
enum Text {
    File(&'static str),
    /// A source file's first comment, which holds its license.
    Header(&'static str),
}

/// A component: its name, license, where it comes from, and its text,
/// under the submodule.
struct Linked {
    name: &'static str,
    license: &'static str,
    source: &'static str,
    text: Text,
}

const SUBMODULE: &str = "third_party/sentry-native";

const LINKED: [Linked; 3] = [
    Linked {
        name: "sentry-native",
        license: "MIT",
        source: "https://github.com/getsentry/sentry-native",
        text: Text::File("LICENSE"),
    },
    Linked {
        name: "MPack, in sentry-native",
        license: "MIT",
        source: "https://github.com/ludocode/mpack",
        text: Text::Header("vendor/mpack.h"),
    },
    Linked {
        name: "jsmn, in sentry-native",
        license: "MIT",
        source: "https://github.com/zserge/jsmn",
        text: Text::Header("vendor/jsmn.h"),
    },
];

/// A C file's first comment, without its `/*`, `*/` and leading ` * `.
fn header(source: &str) -> Option<String> {
    let start = source.find("/*")?;
    let end = start + source[start..].find("*/")?;
    let body = source[start + 2..end].trim_start_matches('*');
    let lines: Vec<&str> = body
        .lines()
        .map(|l| {
            let l = l.trim_start();
            l.strip_prefix("* ").or_else(|| l.strip_prefix('*')).unwrap_or(l)
        })
        .collect();
    Some(lines.join("\n"))
}

/// [`LINKED`], each with the version of the submodule and its text.
fn components(root: &Path) -> Result<Vec<kit::Component>> {
    let submodule = root.join(SUBMODULE);
    // From its header, not git: a shallow checkout of the submodule, as CI
    // makes, has no tags to describe it by.
    let header_file = submodule.join("include/sentry.h");
    let sentry_h = std::fs::read_to_string(&header_file)
        .map_err(|e| format!("{}: {e} (git submodule update --init)", header_file.display()))?;
    let version = sentry_h
        .lines()
        .find_map(|l| l.trim_start_matches(['#', ' ']).strip_prefix("define SENTRY_SDK_VERSION \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .ok_or_else(|| format!("{}: no SENTRY_SDK_VERSION", header_file.display()))?;
    let mut components = Vec::new();
    for l in &LINKED {
        let (path, header_only) = match l.text {
            Text::File(f) => (f, false),
            Text::Header(f) => (f, true),
        };
        let raw = std::fs::read_to_string(submodule.join(path)).map_err(|e| format!("{SUBMODULE}/{path}: {e}"))?;
        let text = if header_only { header(&raw).ok_or(format!("{SUBMODULE}/{path}: no comment"))? } else { raw };
        components.push(kit::Component {
            name: l.name.to_owned(),
            version: version.to_owned(),
            license: l.license.to_owned(),
            source: l.source.to_owned(),
            text,
            text_from: Some(format!("{SUBMODULE}/{path}")),
        });
    }
    Ok(components)
}

/// The receiver's crates that have no license file, whose text is the SPDX
/// license list's own: `ffmpeg-sys-next` states the WTFPL in its manifest,
/// and has no file of it, in the crate (8.1.0) or in its repository at the
/// commit it was published from (`zmwangx/rust-ffmpeg-sys` at `6ab3d0d`,
/// read 2026-12-09). The WTFPL asks for no notice to be kept.
const RECEIVER_WITHOUT_FILES: [&str; 1] = ["ffmpeg-sys-next"];

/// The notices, as installed: the crates, with the receiver's module's where
/// the package has it, then [`LINKED`].
pub fn generate(root: &Path, receiver: bool) -> Result<String> {
    let manifests: Vec<PathBuf> =
        SHIPPED.iter().copied().chain(receiver.then_some(RECEIVER)).map(|m| root.join(m)).collect();
    kit::generate(&kit::Notices {
        title: "Third-party software in ChronoTV",
        intro: INTRO,
        manifests: &manifests,
        config: &root.join(CONFIG),
        components: &components(root)?,
        without_files: if receiver { &RECEIVER_WITHOUT_FILES } else { &[] },
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::process::Command;

    use super::*;

    /// What the notices list: each entry's first line, its name and version.
    fn listed(notices: &str) -> BTreeSet<String> {
        let lines: Vec<&str> = notices.lines().collect();
        lines.windows(2).filter(|w| w[1].starts_with("  License: ")).map(|w| w[0].to_owned()).collect()
    }

    /// The third-party crates linked into what the package installs, as
    /// `cargo tree` has them, each as its name and version: the normal
    /// dependencies on Windows of `packages`, without ChronoTV's own, which
    /// `cargo tree` gives with their folders.
    fn linked_crates(packages: &[&str]) -> BTreeSet<String> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = Command::new(cargo)
            .current_dir(crate::root())
            .args(["tree", "--locked"])
            .args(packages.iter().flat_map(|p| ["-p", p]))
            .args(["--target", "x86_64-pc-windows-msvc", "-e", "normal", "--prefix", "none", "-f", "{p}"])
            .output()
            .unwrap();
        assert!(out.status.success(), "cargo tree: {}", String::from_utf8_lossy(&out.stderr));
        let mut crates = BTreeSet::new();
        for line in String::from_utf8(out.stdout).unwrap().lines() {
            // `name v1.2.3`, then `(<folder>)` for a crate of the
            // workspace, `(<URL>)` for one from git, `(proc-macro)`, or
            // `(*)` for one given before.
            let mut words = line.split_whitespace();
            let (Some(name), Some(version)) = (words.next(), words.next()) else { continue };
            let own = words.next().is_some_and(|w| w != "(*)" && w != "(proc-macro)" && !w.contains("://"));
            if !own {
                crates.insert(format!("{name} {}", version.trim_start_matches('v')));
            }
        }
        crates
    }

    /// The licenses in the array that `opening` opens, a line for each, in
    /// order.
    fn licenses(file: &str, opening: &str) -> Vec<String> {
        let text = std::fs::read_to_string(crate::root().join(file)).unwrap();
        let mut lines = text.lines().skip_while(|l| *l != opening).skip(1);
        let list: Vec<String> = lines
            .by_ref()
            .take_while(|l| *l != "]")
            .map(str::trim)
            .filter(|l| !l.starts_with('#'))
            .map(|l| l.trim_end_matches(',').trim_matches('"').to_owned())
            .collect();
        assert!(!list.is_empty(), "{file}: no `{opening}`");
        list
    }

    /// What the notices list for each package, against what `packages` link
    /// and [`LINKED`]: nothing missing, and nothing else, so neither
    /// ChronoTV's own crates nor what only builds them.
    fn lists_what_is_linked(receiver: bool, packages: &[&str]) -> BTreeSet<String> {
        let notices = generate(&crate::root(), receiver).unwrap();
        let crates = linked_crates(packages);
        assert!(!crates.iter().any(|c| c.starts_with("chronotv")), "{crates:?}");
        let mut expected = crates.clone();
        let version = components(&crate::root()).unwrap()[0].version.clone();
        expected.extend(LINKED.iter().map(|l| format!("{} {version}", l.name)));
        assert_eq!(listed(&notices), expected);
        crates
    }

    /// Every crate linked into the plugin and the custom actions has its
    /// notice, and so does each of [`LINKED`].
    #[test]
    fn every_linked_crate_has_a_notice() {
        let crates = lists_what_is_linked(false, &["chronotv-plugin", "chronotv-msi-ca"]);
        // Both DLLs call Windows through it.
        assert!(crates.iter().any(|c| c.starts_with("windows-sys ")), "{crates:?}");
    }

    /// A package with the receiver's module lists what that links too.
    #[test]
    fn the_receivers_crates_have_notices_where_it_is_packed() {
        let packages = ["chronotv-plugin", "chronotv-msi-ca", "chronotv-receiver-plugin"];
        let crates = lists_what_is_linked(true, &packages);
        assert!(crates.iter().any(|c| c.starts_with("ffmpeg-next ")), "{crates:?}");
    }

    /// Every component of [`LINKED`], with its copyright and permission
    /// notice, as MIT asks, out of its file's comment.
    #[test]
    fn every_notice_is_there() {
        let notices = generate(&crate::root(), false).unwrap();
        for copyright in [
            "Copyright (c) 2019 Sentry (https://sentry.io) and individual contributors.",
            "Copyright (c) 2015-2018 Nicholas Fraser",
            "Copyright (c) 2010 Serge Zaitsev",
        ] {
            assert!(notices.contains(copyright), "no {copyright:?}");
        }
        for l in &LINKED {
            let entry = format!("\n{} 0.", l.name);
            let at = notices.find(&entry).unwrap_or_else(|| panic!("no {}", l.name));
            let entry: Vec<&str> = notices[at + 1..].lines().take(4).collect();
            assert_eq!(entry[1], format!("  License: {}", l.license));
            assert_eq!(entry[2], format!("  Source: {}", l.source));
            assert!(
                entry[3].starts_with("  Text: [") && entry[3].contains(&format!("], from {SUBMODULE}/")),
                "{entry:?}"
            );
        }
        // Each text whole, without what made it a comment in its file.
        let permission = "The above copyright notice and this permission notice shall be included";
        for c in components(&crate::root()).unwrap() {
            assert!(c.text.contains(permission), "{}", c.name);
            assert!(c.text.is_ascii() && !c.text.contains("/*") && !c.text.contains("*/"), "{}", c.name);
            assert!(!c.text.contains("\n * ") && !c.text.starts_with(" * "), "{}", c.name);
        }
    }

    /// No text is a template nobody filled in, which would name nobody. The
    /// kit refuses one; this is the same check, on what it wrote.
    #[test]
    fn no_text_is_a_template() {
        for receiver in [false, true] {
            let notices = generate(&crate::root(), receiver).unwrap();
            assert_eq!(kit::placeholder(&notices), None);
        }
    }

    /// `about.toml` accepts the licenses `deny.toml` allows, no more and no
    /// fewer, with MIT first: a crate that offers a choice is taken under
    /// the first of them it offers, and cargo-about doesn't carry the NOTICE
    /// file Apache-2.0 would ask for.
    #[test]
    fn cargo_about_accepts_what_cargo_deny_allows() {
        let accepted = licenses(CONFIG, "accepted = [");
        let allowed = licenses("deny.toml", "allow = [");
        assert_eq!(accepted[0], "MIT");
        assert_eq!(accepted.iter().collect::<BTreeSet<_>>(), allowed.iter().collect::<BTreeSet<_>>());
        // Neither names one twice.
        assert_eq!(accepted.len(), allowed.len());
    }

    /// What's listed is what sentry-native's Windows build compiles in.
    #[test]
    fn the_vendored_code_is_what_windows_builds() {
        let src = crate::root().join(SUBMODULE).join("src");
        let read = |f: &str| std::fs::read_to_string(src.join(f)).unwrap();
        assert!(read("sentry_mpack.c").contains("#include \"../vendor/mpack.c\""));
        assert!(read("sentry_json.c").contains("#include \"../vendor/jsmn.h\""));
        // stb_sprintf is the one source file of its own, behind a condition.
        let lists = std::fs::read_to_string(crate::root().join(SUBMODULE).join("CMakeLists.txt")).unwrap();
        let before = &lists[..lists.find("vendor/stb_sprintf.c").unwrap()];
        assert!(before[before.rfind("if(").unwrap()..].starts_with("if(LINUX)"), "stb_sprintf");
    }
}
