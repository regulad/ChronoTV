// SPDX-License-Identifier: AGPL-3.0-or-later
//! The package's own pages, for an install started by hand (winget's silent
//! installs never show them): fe-msi-kit's standard ones in ChronoTV's
//! words, and the clock's.
//!
//! - License ([`crate::license`]). It asks nothing: the AGPL needn't be
//!   accepted to install or run a program.
//! - Privacy: the privacy policy, `PRIVACY.md`, as it's installed, as
//!   Warlock's installer shows its own. It asks nothing either: the policy
//!   says how to turn diagnostics off.
//! - Clock, then Install: whether to keep this computer's clock accurate
//!   (AGENTS.md, "Keeping the clock accurate"), as Parker laid it out
//!   (2026-12-04). The checkbox starts ticked. Unticked where the clock
//!   fails the check, a bold warning says Windows' defaults are too loose.
//!   It's grayed out where setup changes nothing: where Group Policy manages
//!   Windows Time, where a note says so, and where the clock passes, where a
//!   note in italics says its settings are sufficient (2026-12-05). Grayed
//!   out, it's ticked where the clock passes, and unticked where it fails,
//!   with the warning (2026-12-06). `CheckClock` (`crates/chronotv-msi-ca`) finds
//!   which, before the pages, and unticks it. Where the clock passes but
//!   Windows Time doesn't use Cloudflare's server, and could, as after an
//!   upgrade from a version that left Windows' own, a second checkbox,
//!   ticked, offers it (2026-12-08).
//! - Repair or remove: the same checkbox under Repair, which the plugin's
//!   warning points at, and "Reset time settings (not recommended)" under
//!   Remove.
//! - Progress, then Done, Cancelled or Failed, whose Finish reports how setup
//!   ended to the diagnostics; a confirmation before cancelling; the error
//!   dialog Windows Installer reports through.
//! - Done, after an install or upgrade, has "Open OBS Studio", ticked, as
//!   Parker asked (2026-12-10), whose Finish opens OBS (`main.rs`). Not after
//!   a repair, which the plugin's clock warning sends people to from an OBS
//!   that's running.

use fe_msi_kit::ui::{Ends, Step, Ui, VISIBLE};
use fe_msi_kit::{n, s};

use crate::{
    CANCELLED, CLOCK_OK, CLOCK_POLICY, CLOUDFLARE_OFFER, FAILED, FIX_CLOCK, LAUNCH, LAUNCH_OBS, OBS_FOUND, RESET_CLOCK,
    USE_CLOUDFLARE,
};

/// The first page of an install.
pub const FIRST: &str = "LicenseDlg";

/// The clock's checkbox, whose words the plugin's warning repeats
/// (`data/locale/en-US.ini`).
pub const KEEP: &str = "&Keep this computer's clock accurate";

/// What a computer that passes the check is told, in Parker's words
/// (2026-12-04).
const SUFFICIENT: &str = "The settings on this host are sufficient for precise and accurate timekeeping, so long as the NTP remote is \
     trustworthy.";

/// The warning's first sentence, which the Repair page shows alone.
const TOO_LOOSE: &str = "WARNING: Windows' default time settings are too loose for ChronoTV.";

/// Where the clock fails the check and the checkbox is unticked.
fn warning() -> String {
    format!("NOT {FIX_CLOCK} AND NOT {CLOCK_OK}")
}

/// Where the checkbox is grayed out: setup changes nothing there.
fn grayed() -> String {
    format!("{CLOCK_POLICY} OR {CLOCK_OK}")
}

/// Where Done offers to open OBS: after an install or upgrade, where the
/// launch conditions found OBS.
fn offers_obs() -> String {
    format!("NOT Installed AND {OBS_FOUND}")
}

/// Shows `control` only while `condition` holds, starting hidden, as
/// [`Ui::shown_if`] shows a text: for a checkbox.
fn show_only_if(ui: &mut Ui, dialog: &str, control: &str, condition: &str) {
    let row = ui
        .control
        .rows
        .iter_mut()
        .find(|r| r[0].as_deref() == Some(dialog) && r[1].as_deref() == Some(control))
        .unwrap_or_else(|| panic!("{dialog} has no control {control}"));
    let attributes: i32 = row[7].as_deref().and_then(|a| a.parse().ok()).unwrap();
    row[7] = n(attributes & !VISIBLE);
    ui.condition.row(vec![s(dialog), s(control), s("Show"), s(condition)]);
    ui.condition.row(vec![s(dialog), s(control), s("Hide"), s(&format!("NOT ({condition})"))]);
}

/// The pages. `license` and `privacy` are the license and privacy pages'
/// RTF.
pub fn build(license: &str, privacy: &str) -> Ui {
    let mut ui = Ui::new("ChronoTV for OBS");

    let step = Step {
        dialog: FIRST,
        title: "License",
        description: "ChronoTV is free software, under this license.",
        back: None,
        next: Some("PrivacyDlg"),
        before: &[],
    };
    let note = "You don't have to accept this license to install or use ChronoTV. It says what you may do \
                when you copy, change or share it.";
    ui.document_page(&step, "LicenseText", license, note);

    let step = Step {
        dialog: "PrivacyDlg",
        title: "Privacy",
        description: "What ChronoTV sends to find and fix problems, and how to turn it off.",
        back: Some(FIRST),
        next: Some("ClockDlg"),
        before: &[],
    };
    let note = "This is ChronoTV's privacy policy, which is installed with it. Nothing on this page changes \
                your computer.";
    ui.document_page(&step, "PrivacyText", privacy, note);

    clock(&mut ui);
    maintenance(&mut ui);
    ui.progress_page();
    // The Cancelled and Failed pages' Finish reports how setup ended, for the
    // diagnostics (`crates/chronotv-msi-ca`), then ends it. Done's opens OBS
    // first where it's ticked.
    let launch = format!("{LAUNCH_OBS} AND {}", offers_obs());
    ui.ends(&Ends {
        installed: "ChronoTV is installed. OBS loads it the next time it starts, and from then on stamps \
                    every frame it streams with this computer's time.",
        removed: "ChronoTV is removed.",
        finish: &[("DoAction", LAUNCH, &launch), ("EndDialog", "Return", "1")],
        cancelled: Some(CANCELLED),
        failed: Some(FAILED),
    });
    ui.check_box("ExitDlg", "Launch", (20, 126, 330, 14), LAUNCH_OBS, "&Open OBS Studio", None);
    ui.tab_after("ExitDlg", "Finish", "Launch");
    show_only_if(&mut ui, "ExitDlg", "Launch", &offers_obs());
    ui.cancel_dialog();
    ui.error_dialog();

    // What the progress page says during the custom actions.
    ui.action_text
        .row(vec![s("ApplyClock"), s("Setting Windows Time to keep the clock accurate"), None])
        .row(vec![s("ApplyServer"), s("Pointing Windows Time at Cloudflare's time server"), None])
        .row(vec![s("ResetClock"), s("Resetting Windows Time's settings"), None]);
    ui
}

/// The clock, then Install.
fn clock(ui: &mut Ui) {
    let d = "ClockDlg";
    let step = Step {
        dialog: d,
        title: "Clock",
        description: "The stamps are only as accurate as this computer's clock.",
        back: Some("PrivacyDlg"),
        next: None,
        before: &[],
    };
    ui.step(&step, "Keep", "Keep");
    ui.text(
        d,
        "Intro",
        (20, 52, 330, 38),
        "ChronoTV stamps every frame OBS streams with this computer's time. Streams from different \
         computers line up only as well as their clocks agree, so Windows has to keep this one accurate.",
    );
    ui.check_box(d, "Keep", (20, 94, 330, 14), FIX_CLOCK, KEEP, Some("Cloudflare"));
    ui.disabled_if(d, "Keep", &grayed());
    ui.text(
        d,
        "KeepNote",
        (34, 108, 316, 38),
        "Sets Windows Time to Microsoft's high-accuracy settings: it runs all the time, and checks Cloudflare's \
         time server, unless your organization set its own, every 64 seconds. Nothing changes if the clock is \
         kept accurate already.",
    );
    ui.shown_if(
        d,
        "Policy",
        (20, 150, 330, 26),
        "Your organization manages this computer's time settings through Group Policy, so setup can't change \
         them. If the clock isn't kept accurate, your IT department can fix it.",
        CLOCK_POLICY,
    );
    // Where Group Policy's note would be: the offer holds only where the
    // clock passes and Group Policy doesn't set it.
    ui.check_box(d, "Cloudflare", (20, 150, 330, 14), USE_CLOUDFLARE, "&Use Cloudflare's time server", Some("Back"));
    show_only_if(ui, d, "Cloudflare", CLOUDFLARE_OFFER);
    ui.shown_if(
        d,
        "CloudflareNote",
        (34, 164, 316, 14),
        "Windows Time uses another server; Cloudflare's is nearer, so more accurate.",
        CLOUDFLARE_OFFER,
    );
    let warning_text = ui.bold(&format!(
        "{TOO_LOOSE} As Windows ships, Windows Time runs only now and then, and sets the clock as rarely as \
         once a week, so this computer's clock can drift seconds away from others', and its stream won't line \
         up with theirs."
    ));
    ui.shown_if(d, "Warning", (20, 180, 330, 50), &warning_text, &warning());
    let sufficient = ui.italic(SUFFICIENT);
    ui.shown_if(d, "Sufficient", (20, 180, 330, 26), &sufficient, CLOCK_OK);
}

/// Repair or remove, each with its checkbox and a line about it.
fn maintenance(ui: &mut Ui) {
    let d = "MaintenanceDlg";
    let [(x, y), (rx, ry)] = ui.maintenance_page_with_room(
        "Puts ChronoTV's files back as installed.",
        "Removes ChronoTV. Windows Time keeps its settings unless they're reset.",
        56,
    );

    ui.check_box(d, "Keep", (x, y, 240, 14), FIX_CLOCK, KEEP, None);
    ui.tab_after(d, "Repair", "Keep");
    ui.disabled_if(d, "Keep", &grayed());
    // One note under it: Group Policy's, the clock's, or the warning. The
    // clock's takes three lines at this width.
    let note = (x, y + 14, 240, 40);
    let policy = "Your organization manages this computer's time settings, so setup can't change them.";
    ui.shown_if(d, "Policy", note, policy, CLOCK_POLICY);
    let sufficient = ui.italic(SUFFICIENT);
    ui.shown_if(d, "Sufficient", note, &sufficient, &format!("{CLOCK_OK} AND NOT {CLOCK_POLICY}"));
    let too_loose = ui.bold(TOO_LOOSE);
    ui.shown_if(d, "Warning", note, &too_loose, &format!("{} AND NOT {CLOCK_POLICY}", warning()));

    ui.check_box(d, "Reset", (rx, ry, 240, 14), RESET_CLOCK, "Re&set time settings (not recommended)", None);
    ui.tab_after(d, "Remove", "Reset");
    ui.text(
        d,
        "ResetNote",
        (rx, ry + 14, 240, 26),
        "Puts Windows Time back as Windows ships it, which is too loose for ChronoTV.",
    );
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use fe_msi_kit::{Cell, Table};

    use super::*;

    fn tables() -> Vec<Table> {
        build("{\\rtf1 x}", "{\\rtf1 y}").into_tables()
    }

    fn rows<'a>(tables: &'a [Table], name: &str) -> &'a [Vec<Cell>] {
        &tables.iter().find(|t| t.name == name).unwrap().rows
    }

    /// One tab cycle a dialog, controls that exist, one change of dialog a
    /// press.
    #[test]
    fn every_dialog_is_well_formed() {
        fe_msi_kit::ui::check(&tables()).unwrap();
    }

    /// The plugin's warning names the checkbox as the pages do.
    #[test]
    fn the_plugin_names_the_checkbox() {
        let locale = std::fs::read_to_string(crate::root().join("data/locale/en-US.ini")).unwrap();
        assert!(locale.contains(&format!("\\\"{}\\\"", KEEP.replace('&', ""))), "{locale}");
    }

    /// A state of the clock and the checkbox: (passes the check, Group Policy
    /// manages it, ticked, Cloudflare's server offered).
    type State = (bool, bool, bool, bool);

    /// Which of a dialog's notes and offers show in a state, as Windows
    /// Installer would evaluate their conditions.
    fn shown(tables: &[Table], dialog: &str, (ok, policy, ticked, offer): State) -> Vec<String> {
        let values =
            BTreeMap::from([(CLOCK_OK, ok), (CLOCK_POLICY, policy), (FIX_CLOCK, ticked), (CLOUDFLARE_OFFER, offer)]);
        let mut shown: Vec<String> = rows(tables, "ControlCondition")
            .iter()
            .filter(|r| r[0].as_deref() == Some(dialog) && r[2].as_deref() == Some("Show"))
            .filter(|r| evaluate(r[3].as_deref().unwrap(), &values))
            .map(|r| r[1].clone().unwrap())
            .collect();
        shown.sort();
        shown
    }

    /// The clock page shows what Parker laid out, and its Hide conditions
    /// are its Show conditions' opposites.
    #[test]
    fn the_clock_page_says_what_the_clock_needs() {
        let tables = tables();
        // A state, and the notes it shows. Where the clock passes, the
        // checkbox stays ticked; where Group Policy keeps it from passing,
        // CheckClock has unticked it.
        // Cloudflare's server is offered only where the clock passes and
        // Group Policy doesn't set it (`chronotv_timesync_server_offered`).
        let cases: [(State, &[&str]); 6] = [
            ((false, false, true, false), &[]),
            ((false, false, false, false), &["Warning"]),
            ((true, false, true, false), &["Sufficient"]),
            ((true, false, true, true), &["Cloudflare", "CloudflareNote", "Sufficient"]),
            // The warning stays.
            ((false, true, false, false), &["Policy", "Warning"]),
            ((true, true, true, false), &["Policy", "Sufficient"]),
        ];
        for (state, expected) in cases {
            assert_eq!(shown(&tables, "ClockDlg", state), expected, "{state:?}");
        }
        for r in rows(&tables, "ControlCondition").iter().filter(|r| r[2].as_deref() == Some("Show")) {
            let hide = rows(&tables, "ControlCondition")
                .iter()
                .find(|h| h[0] == r[0] && h[1] == r[1] && h[2].as_deref() == Some("Hide"))
                .unwrap();
            assert_eq!(hide[3], Some(format!("NOT ({})", r[3].as_deref().unwrap())));
        }
    }

    /// Under Repair, at most one line at a time, in the one place.
    #[test]
    fn the_repair_page_has_one_line_at_a_time() {
        let tables = tables();
        for state in (0..16).map(|i| (i & 1 != 0, i & 2 != 0, i & 4 != 0, i & 8 != 0)) {
            let shown = shown(&tables, "MaintenanceDlg", state);
            assert!(shown.len() <= 1, "{state:?}: {shown:?}");
        }
        assert_eq!(shown(&tables, "MaintenanceDlg", (false, false, false, false)), ["Warning"]);
    }

    /// The offer's checkbox starts hidden, as a note shown under a condition
    /// does, and sets its property, ticked by default (`main.rs`).
    #[test]
    fn the_offer_starts_hidden() {
        let tables = tables();
        let control = rows(&tables, "Control")
            .iter()
            .find(|r| r[0].as_deref() == Some("ClockDlg") && r[1].as_deref() == Some("Cloudflare"))
            .unwrap();
        let attributes: i32 = control[7].as_deref().unwrap().parse().unwrap();
        assert_eq!(attributes & VISIBLE, 0);
        assert_eq!(control[8].as_deref(), Some(USE_CLOUDFLARE));
    }

    /// Done's "Open OBS Studio" starts hidden, shows after an install or
    /// upgrade, and sets its property; Finish opens OBS where it's ticked
    /// there, then ends setup.
    #[test]
    fn done_offers_to_open_obs() {
        let tables = tables();
        let control = rows(&tables, "Control")
            .iter()
            .find(|r| r[0].as_deref() == Some("ExitDlg") && r[1].as_deref() == Some("Launch"))
            .unwrap();
        let attributes: i32 = control[7].as_deref().unwrap().parse().unwrap();
        assert_eq!(attributes & VISIBLE, 0);
        assert_eq!(control[8].as_deref(), Some(LAUNCH_OBS));
        let show = rows(&tables, "ControlCondition")
            .iter()
            .find(|r| r[0].as_deref() == Some("ExitDlg") && r[1].as_deref() == Some("Launch") && r[2] == s("Show"))
            .unwrap();
        assert_eq!(show[3], Some(format!("NOT Installed AND {OBS_FOUND}")));
        let finish: Vec<_> = rows(&tables, "ControlEvent")
            .iter()
            .filter(|r| r[0].as_deref() == Some("ExitDlg") && r[1].as_deref() == Some("Finish"))
            .map(|r| (r[2].clone().unwrap(), r[3].clone().unwrap(), r[4].clone().unwrap(), r[5].clone().unwrap()))
            .collect();
        let launch = format!("{LAUNCH_OBS} AND NOT Installed AND {OBS_FOUND}");
        assert_eq!(
            finish,
            [
                ("DoAction".into(), LAUNCH.into(), launch, "1".into()),
                ("EndDialog".into(), "Return".into(), "1".into(), "2".into())
            ]
        );
    }

    /// Both pages gray the checkbox out where the clock passes or Group
    /// Policy manages it, and only there.
    #[test]
    fn the_checkbox_is_grayed_out_where_setup_changes_nothing() {
        let tables = tables();
        for d in ["ClockDlg", "MaintenanceDlg"] {
            let disable = rows(&tables, "ControlCondition").iter().find(|r| {
                r[0].as_deref() == Some(d) && r[1].as_deref() == Some("Keep") && r[2].as_deref() == Some("Disable")
            });
            let condition = disable.and_then(|r| r[3].as_deref()).unwrap_or_else(|| panic!("{d}"));
            for (ok, policy) in [(false, false), (true, false), (false, true), (true, true)] {
                let values = BTreeMap::from([(CLOCK_OK, ok), (CLOCK_POLICY, policy)]);
                assert_eq!(evaluate(condition, &values), ok || policy, "{d} {ok} {policy}");
            }
        }
    }

    /// Enough of Windows Installer's condition syntax for these tests:
    /// properties, `NOT`, `AND`, `OR` and parentheses, `NOT` binding
    /// tightest and `AND` before `OR`.
    fn evaluate(condition: &str, values: &BTreeMap<&str, bool>) -> bool {
        let spaced = condition.replace('(', " ( ").replace(')', " ) ");
        let tokens: Vec<&str> = spaced.split_whitespace().collect();
        fn or(t: &[&str], i: &mut usize, v: &BTreeMap<&str, bool>) -> bool {
            let mut x = and(t, i, v);
            while t.get(*i) == Some(&"OR") {
                *i += 1;
                x |= and(t, i, v);
            }
            x
        }
        fn and(t: &[&str], i: &mut usize, v: &BTreeMap<&str, bool>) -> bool {
            let mut x = not(t, i, v);
            while t.get(*i) == Some(&"AND") {
                *i += 1;
                x &= not(t, i, v);
            }
            x
        }
        fn not(t: &[&str], i: &mut usize, v: &BTreeMap<&str, bool>) -> bool {
            *i += 1;
            match t[*i - 1] {
                "NOT" => !not(t, i, v),
                "(" => {
                    let x = or(t, i, v);
                    assert_eq!(t[*i], ")");
                    *i += 1;
                    x
                }
                name => *v.get(name).unwrap_or_else(|| panic!("no value for {name}")),
            }
        }
        let mut i = 0;
        let x = or(&tokens, &mut i, values);
        assert_eq!(i, tokens.len(), "{condition}");
        x
    }
}
