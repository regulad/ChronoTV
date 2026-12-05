// SPDX-License-Identifier: AGPL-3.0-or-later
//! Third-party notices: the licenses of the code built into
//! OpenClockInject's binaries that isn't its own, which the package installs
//! as `THIRD-PARTY-NOTICES.txt`, as Warlock's does. Each is MIT, which asks
//! for its notice to go with the program.
//!
//! That's sentry-native (`third_party/sentry-native`), and the code it
//! vendors that its Windows build compiles in: mpack (`sentry_mpack.c`
//! includes `vendor/mpack.c`) and jsmn (`sentry_json.c` includes
//! `vendor/jsmn.h`). Its `stb_sprintf` is compiled for Linux only, and its
//! libunwind isn't built on Windows (its `CMakeLists.txt`, 0.17.7). OBS's
//! libraries are OBS's own, which the plugin links to and doesn't ship, and
//! the C runtime linked into the custom actions is Microsoft's, which needs
//! no notice.
//!
//! Written when the package is built, from the submodule's own files, so
//! that the texts have one copy: the submodule's. Updating sentry-native
//! means reading its `CMakeLists.txt` again for what it compiles in.

use std::path::Path;

use fe_msi_kit::Result;

/// The file's name, as installed.
pub const FILE: &str = "THIRD-PARTY-NOTICES.txt";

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

/// A license text as kept: Unix line ends, no BOM, no trailing spaces, no
/// blank lines around it.
fn tidy(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let text = text.trim_start_matches('\u{feff}');
    text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_matches('\n').to_owned()
}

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
    Some(tidy(&lines.join("\n")))
}

/// The notices, as installed.
pub fn generate(root: &Path) -> Result<String> {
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
    let mut out = vec![
        "Third-party software in OpenClockInject".to_owned(),
        String::new(),
        "OpenClockInject's plugin and its installer's custom actions are built with".to_owned(),
        "the following free software, Sentry's SDK for C among it, which sends".to_owned(),
        "OpenClockInject's diagnostics (PRIVACY.md). Each license follows, by".to_owned(),
        "number, after the list. OpenClockInject's own license is in LICENSE.md.".to_owned(),
        String::new(),
    ];
    let mut texts = Vec::new();
    for (i, l) in LINKED.iter().enumerate() {
        let (path, header_only) = match l.text {
            Text::File(f) => (f, false),
            Text::Header(f) => (f, true),
        };
        let raw = std::fs::read_to_string(submodule.join(path)).map_err(|e| format!("{SUBMODULE}/{path}: {e}"))?;
        let text =
            if header_only { header(&raw).ok_or(format!("{SUBMODULE}/{path}: no comment"))? } else { tidy(&raw) };
        out.push(format!("{} {version}", l.name));
        out.push(format!("  License: {}", l.license));
        out.push(format!("  Source: {}", l.source));
        out.push(format!("  Text: [{}], from {SUBMODULE}/{path}", i + 1));
        out.push(String::new());
        texts.push(text);
    }
    out.extend([String::new(), "License texts".to_owned(), String::new()]);
    for (i, text) in texts.iter().enumerate() {
        out.extend([format!("[{}]", i + 1), String::new(), text.clone(), String::new(), String::new()]);
    }
    Ok(out.join("\n").trim_end().to_owned() + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every component, with its copyright and permission notice, as MIT
    /// asks.
    #[test]
    fn every_notice_is_there() {
        let notices = generate(&crate::root()).unwrap();
        for copyright in [
            "Copyright (c) 2019 Sentry (https://sentry.io) and individual contributors.",
            "Copyright (c) 2015-2018 Nicholas Fraser",
            "Copyright (c) 2010 Serge Zaitsev",
        ] {
            assert!(notices.contains(copyright), "no {copyright:?}");
        }
        let permission = "The above copyright notice and this permission notice shall be included";
        assert_eq!(notices.matches(permission).count(), LINKED.len());
        assert!(notices.contains("\nsentry-native 0."), "{notices}");
        assert!(notices.is_ascii() && !notices.contains("/*") && !notices.contains("*/"));
        assert!(!notices.contains("\n * "), "{notices}");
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
