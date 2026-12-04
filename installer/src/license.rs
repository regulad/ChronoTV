// SPDX-License-Identifier: AGPL-3.0-or-later
//! The license page's text: what OpenClockInject is licensed under, then the
//! license itself, from the repository's `LICENSE.md`, which
//! `fe_msi_kit::rtf` makes the RTF a ScrollableText control shows.

use std::path::Path;

use fe_msi_kit::{Result, rtf};

/// What the page says before the license.
const INTRO: [&str; 3] = [
    "**OpenClockInject is free software.**",
    "`openclockinject.dll`, the plugin, and this installer's own code are licensed under the GNU Affero General \
     Public License, version 3 or (at your option) any later version. Its source code is at \
     https://github.com/regulad/OpenClockInject.",
    "The license follows, and is installed with the plugin.",
];

/// The licenses, in the order the page shows them.
const FILES: [&str; 1] = ["LICENSE.md"];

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
}
