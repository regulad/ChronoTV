// SPDX-License-Identifier: AGPL-3.0-or-later

//! The install's properties: what the package calls them, which the MSI
//! builder (`installer/src/main.rs`) names too, and what they say of the
//! install, for the diagnostics (AGENTS.md, "Diagnostics"; PRIVACY.md).
//!
//! Only immediate actions read them: deferred ones see none.

/// Set by CheckProcessor, which the launch conditions read: this is an
/// x86-64 PC, and its processor has AVX2.
pub(crate) const X64_FOUND: &str = "X64FOUND";
pub(crate) const AVX2_FOUND: &str = "AVX2FOUND";

/// Set by CheckClock, which the pages' conditions read: the clock passes the
/// check, Group Policy manages Windows Time, and the Clock page offers
/// Cloudflare's server.
pub(crate) const CLOCK_OK: &str = "CLOCKOK";
pub(crate) const CLOCK_POLICY: &str = "CLOCKPOLICY";
pub(crate) const CLOUDFLARE_OFFER: &str = "CLOUDFLAREOFFER";

/// The checkbox "Keep this computer's clock accurate", ticked by default.
pub(crate) const FIX_CLOCK: &str = "FIXCLOCK";

/// For the diagnostics: the offer's checkbox, "Use Cloudflare's time server",
/// ticked by default.
pub(crate) const USE_CLOUDFLARE: &str = "USECLOUDFLARE";

/// For the diagnostics: the remove path's "Reset time settings (not
/// recommended)", and what the launch conditions' searches set.
pub(crate) const RESET_CLOCK: &str = "RESETCLOCK";
pub(crate) const OBS_FOUND: &str = "OBSFOUND";
pub(crate) const RUNTIME_FOUND: &str = "VCRUNTIME140";

/// Set by the package's Upgrade table: an older version to replace, and a
/// newer one, which refuses the install.
pub(crate) const OLDER_FOUND: &str = "OLDERFOUND";
pub(crate) const NEWER_FOUND: &str = "NEWERFOUND";

/// Windows Installer's own: the product is installed already; the features to
/// remove, `ALL` to uninstall; how much UI it shows; 64-bit Windows; and this
/// version is being removed by a newer one's install.
pub(crate) const INSTALLED: &str = "Installed";
pub(crate) const REMOVE: &str = "REMOVE";
pub(crate) const UI_LEVEL: &str = "UILevel";
pub(crate) const VERSION_NT64: &str = "VersionNT64";
pub(crate) const UPGRADING: &str = "UPGRADINGPRODUCTCODE";

/// The `install` context's fields after its kind and its UI, in their order,
/// each with the property whose being set it reports: the options chosen and
/// what the searches found, none of it identifying. The clock's state is the
/// `clock` context's (`chronotv_diagnostics::clock`), not CheckClock's
/// properties, which the execute sequence doesn't get.
pub(crate) const FACTS: [(&str, &str); 11] = [
    ("upgrading", UPGRADING),
    ("fix_clock", FIX_CLOCK),
    ("cloudflare_offered", CLOUDFLARE_OFFER),
    ("use_cloudflare", USE_CLOUDFLARE),
    ("reset_clock", RESET_CLOCK),
    ("x64_found", X64_FOUND),
    ("avx2_found", AVX2_FOUND),
    ("obs_found", OBS_FOUND),
    ("runtime_found", RUNTIME_FOUND),
    ("older_found", OLDER_FOUND),
    ("newer_found", NEWER_FOUND),
];

/// What a refusal is called where the launch conditions refused nothing.
pub(crate) const NO_REFUSAL: &str = "none";

/// What kind of install this is, by `REMOVE`'s value and whether `Installed`
/// and `OLDERFOUND` are set: `uninstall`, `repair`, `upgrade` or `install`.
pub(crate) fn kind(remove: Option<&str>, installed: bool, older_found: bool) -> &'static str {
    // ASCII's case only, as the C runtime's `_wcsicmp` folds it in the C
    // locale, the one the C this was ran in.
    if remove.is_some_and(|remove| remove.eq_ignore_ascii_case("ALL")) {
        "uninstall"
    } else if installed {
        "repair"
    } else if older_found {
        "upgrade"
    } else {
        "install"
    }
}

/// The number a text starts with, as the C runtime's `_wtoi` read `UILevel`
/// while this was C: spaces, a sign or none, then digits, up to the first
/// character that isn't one; 0 where there's no digit. Windows Installer
/// writes `UILevel` itself, in ASCII's digits, so those are all this reads.
fn leading_int(text: &str) -> i64 {
    let text = text.trim_start();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let value = digits
        .chars()
        .map_while(|digit| digit.to_digit(10))
        .fold(0i64, |value, digit| value.saturating_mul(10).saturating_add(i64::from(digit)));

    if negative { -value } else { value }
}

/// How much of its UI the install shows, by `UILevel`: `none`, `basic`,
/// `reduced` or `full`, and `unknown` for anything else.
pub(crate) fn ui(level: Option<&str>) -> &'static str {
    match level.map(leading_int) {
        Some(2) => "none",
        Some(3) => "basic",
        Some(4) => "reduced",
        Some(5) => "full",
        _ => "unknown",
    }
}

/// What the launch conditions go by (`installer/src/main.rs`): whether each
/// of their properties is set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Conditions {
    /// `VersionNT64`.
    pub(crate) windows_64_bit: bool,
    pub(crate) newer_found: bool,
    pub(crate) installed: bool,
    pub(crate) runtime_found: bool,
    pub(crate) x64_found: bool,
    pub(crate) avx2_found: bool,
    pub(crate) obs_found: bool,
}

/// Why the install refused to go on: the names of the launch conditions that
/// failed, joined by `+`, or [`NO_REFUSAL`]. Repairing and removing need
/// neither the runtime, the processor nor OBS.
pub(crate) fn refusals(found: Conditions) -> String {
    let fresh = !found.installed;
    let reasons = [
        (!found.windows_64_bit, "not-64-bit"),
        (found.newer_found, "newer-installed"),
        (fresh && !found.runtime_found, "no-runtime"),
        (fresh && !found.x64_found, "not-x86-64"),
        // Only one is about the processor: on an Arm PC, the one above,
        // whatever its emulation offers.
        (fresh && found.x64_found && !found.avx2_found, "no-avx2"),
        (fresh && !found.obs_found, "no-obs"),
    ];
    let refused: Vec<_> = reasons.iter().filter(|(refused, _)| *refused).map(|&(_, name)| name).collect();

    if refused.is_empty() { NO_REFUSAL.to_owned() } else { refused.join("+") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PC that the launch conditions let through.
    const SUITABLE: Conditions = Conditions {
        windows_64_bit: true,
        newer_found: false,
        installed: false,
        runtime_found: true,
        x64_found: true,
        avx2_found: true,
        obs_found: true,
    };

    #[test]
    fn the_kind_is_the_first_that_holds() {
        assert_eq!(kind(None, false, false), "install");
        assert_eq!(kind(None, false, true), "upgrade");
        assert_eq!(kind(None, true, false), "repair");
        // A repair of a product that FindRelatedProducts also found.
        assert_eq!(kind(None, true, true), "repair");
        // Removing comes first, whatever else is set, and whatever its case.
        assert_eq!(kind(Some("ALL"), true, false), "uninstall");
        assert_eq!(kind(Some("all"), true, true), "uninstall");
        assert_eq!(kind(Some("All"), false, false), "uninstall");
        // Removing a feature by name isn't removing the product.
        assert_eq!(kind(Some("ChronoTV"), true, false), "repair");
        assert_eq!(kind(Some("ALLX"), true, false), "repair");
        assert_eq!(kind(Some(""), false, false), "install");
    }

    #[test]
    fn the_ui_is_named_by_its_level() {
        // INSTALLUILEVEL_NONE, _BASIC, _REDUCED and _FULL (Windows SDK's
        // `Msi.h`).
        assert_eq!(ui(Some("2")), "none");
        assert_eq!(ui(Some("3")), "basic");
        assert_eq!(ui(Some("4")), "reduced");
        assert_eq!(ui(Some("5")), "full");
        // INSTALLUILEVEL_DEFAULT and anything else.
        assert_eq!(ui(Some("1")), "unknown");
        assert_eq!(ui(Some("6")), "unknown");
        assert_eq!(ui(Some("")), "unknown");
        assert_eq!(ui(Some("full")), "unknown");
        // The property couldn't be read.
        assert_eq!(ui(None), "unknown");
    }

    #[test]
    fn a_level_is_read_as_wtoi_read_it() {
        for (text, want) in [
            ("5", 5),
            ("05", 5),
            (" \t5", 5),
            ("+5", 5),
            ("-5", -5),
            ("5 ", 5),
            ("5x", 5),
            ("52", 52),
            ("", 0),
            ("x5", 0),
            ("+", 0),
            ("- 5", 0),
            ("--5", 0),
        ] {
            assert_eq!(leading_int(text), want, "{text:?}");
        }
        // Too many digits never come back around to a level.
        assert_eq!(ui(Some("18446744073709551621")), "unknown");
        assert_eq!(ui(Some("4294967301")), "unknown");
    }

    #[test]
    fn the_refusals_are_the_launch_conditions_that_failed() {
        assert_eq!(refusals(SUITABLE), "none");

        assert_eq!(refusals(Conditions { windows_64_bit: false, ..SUITABLE }), "not-64-bit");
        assert_eq!(refusals(Conditions { newer_found: true, ..SUITABLE }), "newer-installed");
        // An operator's PC with OBS and no Visual C++ runtime (Sentry,
        // 2026-12-06).
        assert_eq!(refusals(Conditions { runtime_found: false, ..SUITABLE }), "no-runtime");
        assert_eq!(refusals(Conditions { obs_found: false, ..SUITABLE }), "no-obs");

        // A processor without AVX2, such as Gemini Lake's Celeron N4000.
        assert_eq!(refusals(Conditions { avx2_found: false, ..SUITABLE }), "no-avx2");
        // An Arm PC: only that reason, whether or not its emulation has
        // AVX2.
        assert_eq!(refusals(Conditions { x64_found: false, ..SUITABLE }), "not-x86-64");
        assert_eq!(refusals(Conditions { x64_found: false, avx2_found: false, ..SUITABLE }), "not-x86-64");

        // Every one that can fail at once, in the conditions' order.
        assert_eq!(
            refusals(Conditions { newer_found: true, ..Conditions::default() }),
            "not-64-bit+newer-installed+no-runtime+not-x86-64+no-obs"
        );
        assert_eq!(
            refusals(Conditions { x64_found: true, ..Conditions::default() }),
            "not-64-bit+no-runtime+no-avx2+no-obs"
        );

        // Repairing and removing need neither the runtime, the processor nor
        // OBS; a newer version still refuses.
        assert_eq!(refusals(Conditions { installed: true, windows_64_bit: true, ..Conditions::default() }), "none");
        assert_eq!(
            refusals(Conditions { installed: true, windows_64_bit: true, newer_found: true, ..Conditions::default() }),
            "newer-installed"
        );
    }

    #[test]
    fn the_install_context_has_the_fields_the_c_gave_it() {
        assert_eq!(
            FACTS.map(|(field, _)| field),
            [
                "upgrading",
                "fix_clock",
                "cloudflare_offered",
                "use_cloudflare",
                "reset_clock",
                "x64_found",
                "avx2_found",
                "obs_found",
                "runtime_found",
                "older_found",
                "newer_found",
            ]
        );
        assert_eq!(
            FACTS.map(|(_, property)| property),
            [
                "UPGRADINGPRODUCTCODE",
                "FIXCLOCK",
                "CLOUDFLAREOFFER",
                "USECLOUDFLARE",
                "RESETCLOCK",
                "X64FOUND",
                "AVX2FOUND",
                "OBSFOUND",
                "VCRUNTIME140",
                "OLDERFOUND",
                "NEWERFOUND",
            ]
        );
    }
}
