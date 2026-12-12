// SPDX-License-Identifier: AGPL-3.0-or-later
//! Third-party notices: the licenses of the code built into ChronoTV's
//! binaries that isn't its own, which the package installs as
//! `THIRD-PARTY-NOTICES.txt`, as Warlock's does. fe-msi-kit's `notices`
//! writes them, as the package is built.
//!
//! **The crates** linked into the plugin's DLL and the custom actions'
//! ([`PLUGIN`], [`CUSTOM_ACTIONS`]), the receiver's FFmpeg bindings among the plugin's (AGENTS.md,
//! "Receiving"). FFmpeg's own DLLs, which the plugin loads, are OBS's. The kit has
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
//!
//! **Linux's tarball** has notices of its own ([`Product::Linux`]): the
//! plugin's crates as they're linked on Linux, where it calls `libc` and
//! `plt-rs` in Windows' place, and no sentry-native (AGENTS.md, "Linux").
//! They're written here too, on Windows, since only this builder has
//! fe-msi-kit's `notices`.

use std::path::{Path, PathBuf};

use fe_msi_kit::Result;
use fe_msi_kit::notices as kit;

/// The file's name, as installed.
pub const FILE: &str = "THIRD-PARTY-NOTICES.txt";

/// cargo-about's configuration, in the root.
const CONFIG: &str = "about.toml";

/// The plugin's crate, which CMake links into `chronotv.dll` and
/// `chronotv.so`.
const PLUGIN: &str = "crates/chronotv-plugin/Cargo.toml";

/// The custom actions' crate, their DLL.
const CUSTOM_ACTIONS: &str = "crates/chronotv-msi-ca/Cargo.toml";

/// The targets Linux's tarballs are built for (AGENTS.md, "Scope").
const LINUX_TARGETS: [&str; 2] = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"];

/// What a set of notices is for.
#[derive(Clone, Copy, Debug)]
pub enum Product {
    /// The MSI: the plugin's DLL and the custom actions', for about.toml's
    /// `targets`.
    Windows,
    /// Linux's tarball: the plugin's `.so`, for [`LINUX_TARGETS`].
    Linux,
}

impl Product {
    /// The crates whose binaries it ships.
    fn manifests(self) -> &'static [&'static str] {
        match self {
            Product::Windows => &[PLUGIN, CUSTOM_ACTIONS],
            Product::Linux => &[PLUGIN],
        }
    }

    /// What isn't a crate.
    fn linked(self) -> &'static [Linked] {
        match self {
            Product::Windows => &LINKED,
            Product::Linux => &[],
        }
    }

    /// What the list opens with.
    fn intro(self) -> &'static str {
        match self {
            Product::Windows => {
                "\
ChronoTV's OBS modules and its installer's custom actions are built
with the following free software: Rust crates, each taken under the
license its entry names first, and Sentry's SDK for C, which sends
ChronoTV's diagnostics (PRIVACY.md). Each license follows, by number,
after the list. ChronoTV's own license is in LICENSE.md."
            }
            Product::Linux => {
                "\
ChronoTV's OBS plugin for Linux is built with the following free
software: Rust crates, each taken under the license its entry names
first. Each license follows, by number, after the list. ChronoTV's own
license is in LICENSE.md."
            }
        }
    }

    /// cargo-about's configuration for it: about.toml, or for Linux a copy
    /// with Linux's targets in place of its `targets`, under `target/`. The
    /// kit passes cargo-about no targets of its own, so they're the
    /// configuration's.
    fn config(self, root: &Path) -> Result<PathBuf> {
        let config = root.join(CONFIG);
        let Product::Linux = self else { return Ok(config) };
        let text = std::fs::read_to_string(&config).map_err(|e| format!("{CONFIG}: {e}"))?;
        let quoted: Vec<String> = LINUX_TARGETS.iter().map(|t| format!("\"{t}\"")).collect();
        let targets = format!("targets = [{}]", quoted.join(", "));
        let mut replaced = 0;
        let lines: Vec<&str> = text
            .lines()
            .map(|l| {
                if l.starts_with("targets = [") {
                    replaced += 1;
                    targets.as_str()
                } else {
                    l
                }
            })
            .collect();
        if replaced != 1 {
            return Err(format!("{CONFIG}: {replaced} lines start with `targets = [`, not one").into());
        }
        let out = crate::target(root).join("notices").join("about-linux.toml");
        std::fs::create_dir_all(out.parent().ok_or("no folder for the configuration")?)?;
        std::fs::write(&out, lines.join("\n") + "\n")?;
        Ok(out)
    }
}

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

/// What `product` links that isn't a crate, each with the version of the
/// submodule and its text.
fn components(root: &Path, product: Product) -> Result<Vec<kit::Component>> {
    let linked = product.linked();
    if linked.is_empty() {
        return Ok(Vec::new());
    }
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
    for l in linked {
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

/// The crates that have no license file, whose text is the SPDX license
/// list's own: the receiver's `ffmpeg-sys-next` states the WTFPL in its
/// manifest, and has no file of it, in the crate (8.1.0) or in its repository
/// at the commit it was published from (`zmwangx/rust-ffmpeg-sys` at
/// `6ab3d0d`, read 2026-12-09). The WTFPL asks for no notice to be kept.
const WITHOUT_FILES: [&str; 1] = ["ffmpeg-sys-next"];

/// `product`'s notices, as it ships them: the crates, then what it links
/// that isn't one.
pub fn generate(root: &Path, product: Product) -> Result<String> {
    let manifests: Vec<PathBuf> = product.manifests().iter().map(|m| root.join(m)).collect();
    kit::generate(&kit::Notices {
        title: "Third-party software in ChronoTV",
        intro: product.intro(),
        manifests: &manifests,
        config: &product.config(root)?,
        components: &components(root, product)?,
        without_files: &WITHOUT_FILES,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::process::Command;

    use super::*;

    /// A crate's name, its manifest's folder's: `crates/<name>/Cargo.toml`.
    fn package_of(manifest: &str) -> &str {
        manifest.strip_suffix("/Cargo.toml").and_then(|d| d.rsplit('/').next()).unwrap()
    }

    /// What the notices list: each entry's first line, its name and version.
    fn listed(notices: &str) -> BTreeSet<String> {
        let lines: Vec<&str> = notices.lines().collect();
        lines.windows(2).filter(|w| w[1].starts_with("  License: ")).map(|w| w[0].to_owned()).collect()
    }

    /// The third-party crates linked into what `product` ships, as `cargo
    /// tree` has them, each as its name and version: the normal dependencies
    /// of its crates on its targets, without ChronoTV's own, which `cargo
    /// tree` gives with their folders.
    fn linked_crates(product: Product) -> BTreeSet<String> {
        let targets: &[&str] = match product {
            Product::Windows => &["x86_64-pc-windows-msvc"],
            Product::Linux => &LINUX_TARGETS,
        };
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = Command::new(cargo)
            .current_dir(crate::root())
            .args(["tree", "--locked"])
            .args(product.manifests().iter().flat_map(|m| ["-p", package_of(m)]))
            .args(targets.iter().flat_map(|t| ["--target", t]))
            .args(["-e", "normal", "--prefix", "none", "-f", "{p}"])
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

    /// What `product`'s notices list, against what it links: nothing
    /// missing, and nothing else, so neither ChronoTV's own crates nor what
    /// only builds them.
    fn lists_what_is_linked(product: Product) -> BTreeSet<String> {
        let notices = generate(&crate::root(), product).unwrap();
        let crates = linked_crates(product);
        assert!(!crates.iter().any(|c| c.starts_with("chronotv")), "{crates:?}");
        let mut expected = crates.clone();
        expected
            .extend(components(&crate::root(), product).unwrap().iter().map(|c| format!("{} {}", c.name, c.version)));
        assert_eq!(listed(&notices), expected);
        crates
    }

    /// Every crate linked into the plugin and the custom actions has its
    /// notice, the receiver's among the plugin's, and so does each of
    /// [`LINKED`].
    #[test]
    fn every_linked_crate_has_a_notice() {
        let crates = lists_what_is_linked(Product::Windows);
        // Both DLLs call Windows through it, and the plugin decodes with
        // FFmpeg through this.
        assert!(crates.iter().any(|c| c.starts_with("windows-sys ")), "{crates:?}");
        assert!(crates.iter().any(|c| c.starts_with("ffmpeg-next ")), "{crates:?}");
    }

    /// Linux's are the plugin's crates as Linux links them: `libc` and
    /// `plt-rs` in Windows' place, and nothing of sentry-native.
    #[test]
    fn linux_lists_what_linux_links() {
        let crates = lists_what_is_linked(Product::Linux);
        for name in ["libc ", "plt-rs ", "ffmpeg-next "] {
            assert!(crates.iter().any(|c| c.starts_with(name)), "no {name}in {crates:?}");
        }
        assert!(!crates.iter().any(|c| c.starts_with("windows-")), "{crates:?}");
        let notices = generate(&crate::root(), Product::Linux).unwrap();
        assert!(!notices.contains("sentry-native"));
        assert_eq!(kit::placeholder(&notices), None);
    }

    /// Every component of [`LINKED`], with its copyright and permission
    /// notice, as MIT asks, out of its file's comment.
    #[test]
    fn every_notice_is_there() {
        let notices = generate(&crate::root(), Product::Windows).unwrap();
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
        for c in components(&crate::root(), Product::Windows).unwrap() {
            assert!(c.text.contains(permission), "{}", c.name);
            assert!(c.text.is_ascii() && !c.text.contains("/*") && !c.text.contains("*/"), "{}", c.name);
            assert!(!c.text.contains("\n * ") && !c.text.starts_with(" * "), "{}", c.name);
        }
    }

    /// No text is a template nobody filled in, which would name nobody. The
    /// kit refuses one; this is the same check, on what it wrote.
    #[test]
    fn no_text_is_a_template() {
        let notices = generate(&crate::root(), Product::Windows).unwrap();
        assert_eq!(kit::placeholder(&notices), None);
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
