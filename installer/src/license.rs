// SPDX-License-Identifier: AGPL-3.0-or-later
//! The license page's text: what OpenClockInject is licensed under, then the
//! license itself, from the repository's `LICENSE.md`; and the privacy page's,
//! `PRIVACY.md`, as Warlock's are. `fe_msi_kit::rtf` makes them the RTF a
//! ScrollableText control shows.

use std::path::Path;

use fe_msi_kit::{Result, rtf};

/// What the page says before the license.
const INTRO: [&str; 4] = [
    "**OpenClockInject is free software.**",
    "`openclockinject.dll`, the plugin, and this installer's own code are licensed under the GNU Affero General \
     Public License, version 3 or (at your option) any later version. Its source code is at \
     https://github.com/regulad/OpenClockInject.",
    "The license follows, and is installed with the plugin.",
    "The plugin and the installer are built with other free software, Sentry's SDK for C among it, which sends OpenClockInject's \
     diagnostics (PRIVACY.md says what, and how to turn them off): THIRD-PARTY-NOTICES.txt, installed with the \
     plugin, has its licenses.",
];

/// The licenses, in the order the page shows them.
const FILES: [&str; 1] = ["LICENSE.md"];

/// The privacy page's RTF, on one line: `PRIVACY.md`, as it's installed.
pub fn privacy(root: &Path) -> Result<String> {
    let text = std::fs::read_to_string(root.join("PRIVACY.md")).map_err(|e| format!("PRIVACY.md: {e}"))?;
    Ok(rtf::document(&text))
}

/// The license page's RTF, on one line.
pub fn page(root: &Path) -> Result<String> {
    let mut texts = Vec::new();
    for f in FILES {
        texts.push(std::fs::read_to_string(root.join(f)).map_err(|e| format!("{f}: {e}"))?);
    }
    Ok(rtf::page(&INTRO, &texts.iter().map(String::as_str).collect::<Vec<_>>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_one_ascii_line() {
        let rtf = page(&crate::root()).unwrap();
        assert!(rtf.is_ascii() && !rtf.contains(['\n', '\r', '\t', '[', ']']));
        assert!(rtf.contains("GNU AFFERO GENERAL PUBLIC LICENSE"), "{rtf}");
    }

    #[test]
    fn the_privacy_page_is_the_policy() {
        let rtf = privacy(&crate::root()).unwrap();
        assert!(rtf.is_ascii() && !rtf.contains(['\n', '\r', '\t', '[', ']']));
        assert!(rtf.contains("privacy policy") && rtf.contains("DO_NOT_TRACK"), "{rtf}");
        assert!(!rtf.contains('*'), "{rtf}");
    }
}
