// SPDX-License-Identifier: AGPL-3.0-or-later

//! w32time's peers, by its `Type` and `NtpServer` as configured: where the
//! time comes from, whether Cloudflare's server may take their place, and what
//! diagnostics may say of them.

use crate::state::State;
use crate::verdict::problems;

bitflags::bitflags! {
    /// Where the time comes from, as bits: one for each kind of server among
    /// w32time's peers.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct Sources: u32 {
        /// `time.windows.com`.
        const MICROSOFT = 1 << 0;
        /// `time.cloudflare.com`.
        const CLOUDFLARE = 1 << 1;
        /// `pool.ntp.org` and its zones.
        const NTP_POOL = 1 << 2;
        /// `time.nist.gov` and NIST's `time-*` servers.
        const NIST = 1 << 3;
        /// The domain hierarchy, under `Type` `NT5DS` or `AllSync`: the
        /// organization's domain controllers.
        const DOMAIN = 1 << 4;
        /// Any other peer: an organization's server, a public one not above,
        /// or any server given by its address.
        const OTHER = 1 << 5;
        /// Another time client steers the clock, with w32time stopped; its
        /// servers aren't known.
        const THIRD_PARTY = 1 << 6;
    }
}

impl Sources {
    /// The public time services the stamps are known to agree on (AGENTS.md,
    /// "Keeping the clock accurate").
    pub const PUBLIC: Self = Self::MICROSOFT.union(Self::CLOUDFLARE).union(Self::NTP_POOL).union(Self::NIST);
}

/// Room for [`source_names`]'s longest result as a C string, with its
/// terminator.
pub const SOURCE_NAMES_SIZE: usize = 64;

/// The time server ApplyClock gives Windows Time (AGENTS.md, "Keeping the
/// clock accurate"): Cloudflare's, as a client (`0x8`) polled every
/// `SpecialPollInterval` (`0x1`), with the flags of Windows' own default.
pub const SERVER: &str = "time.cloudflare.com,0x9";

/// One of `NtpServer`'s peers.
struct Peer<'a> {
    /// Its name or address: empty where the peer starts with a comma.
    host: &'a str,
    /// Its flags, if it has any.
    flags: Option<u32>,
}

/// What separates peers: a space as the C runtime's `iswspace` has it, which
/// this parser called while it was C. That's `char::is_whitespace` and
/// U+180E, MONGOLIAN VOWEL SEPARATOR (every UTF-16 code unit tried against
/// `ucrtbase.dll` 10.0.26100.9711, 2026-12-09).
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{180e}'
}

/// A hexadecimal digit's value as the C runtime's `wcstoul` takes it: ASCII's
/// digits, and the decimal digits of the other scripts it knows, by each
/// one's zero (every UTF-16 code unit tried against `ucrtbase.dll`
/// 10.0.26100.9711, 2026-12-09).
fn hex_digit(c: char) -> Option<u32> {
    const ZEROS: [char; 17] = [
        '\u{660}', '\u{6f0}', '\u{966}', '\u{9e6}', '\u{a66}', '\u{ae6}', '\u{b66}', '\u{c66}', '\u{ce6}', '\u{d66}',
        '\u{e50}', '\u{ed0}', '\u{f20}', '\u{1040}', '\u{17e0}', '\u{1810}', '\u{ff10}',
    ];

    c.to_digit(16).or_else(|| {
        ZEROS.iter().find_map(|&zero| u32::from(c).checked_sub(u32::from(zero)).filter(|&digit| digit < 10))
    })
}

/// A peer's flags, from what follows its comma, as the C runtime's `wcstoul`
/// reads them in base 16, which this parser called while it was C: a sign or
/// none, `0x` or none, then digits, up to the first character that isn't one.
/// `None` where there's no digit. Flags that don't fit 32 bits are `u32::MAX`,
/// and a minus sign negates the ones that do (`ucrtbase.dll` 10.0.26100.9711,
/// 2026-12-09).
fn parse_flags(text: &str) -> Option<u32> {
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };

    // `0x` counts after any script's zero, and the zero before it isn't a
    // digit read: `0x` alone is no flags.
    let mut chars = text.chars();
    let digits = match (chars.next().and_then(hex_digit), chars.next()) {
        (Some(0), Some('x' | 'X')) => chars.as_str(),
        _ => text,
    };

    // Kept to 2^32 at most, which says that it overflowed.
    let mut flags = None;
    for digit in digits.chars().map_while(hex_digit) {
        flags = Some((flags.unwrap_or(0u64) * 16 + u64::from(digit)).min(1 << 32));
    }
    Some(match u32::try_from(flags?) {
        Ok(flags) if negative => flags.wrapping_neg(),
        Ok(flags) => flags,
        Err(_) => u32::MAX,
    })
}

/// `NtpServer` lists peers separated by spaces, each a DNS name or an address,
/// optionally followed by ",flags" in hexadecimal (Microsoft Learn, "Windows
/// Time service tools and settings").
fn peers(servers: &str) -> impl Iterator<Item = Peer<'_>> {
    servers.split(is_space).filter(|peer| !peer.is_empty()).map(|peer| match peer.split_once(',') {
        Some((host, flags)) => Peer { host, flags: parse_flags(flags) },
        None => Peer { host: peer, flags: None },
    })
}

/// Whether any of `NtpServer`'s peers is flagged `0x1`, to be polled every
/// `SpecialPollInterval`.
pub(crate) fn any_special_interval(servers: &str) -> bool {
    peers(servers).any(|peer| peer.flags.is_some_and(|flags| flags & 0x1 != 0))
}

/// `host` is `zone`, or a name under it.
fn name_in(host: &str, zone: &str) -> bool {
    let host = host.as_bytes();
    let Some(label) = host.len().checked_sub(zone.len()) else {
        return false;
    };

    host[label..].eq_ignore_ascii_case(zone.as_bytes()) && (label == 0 || host[label - 1] == b'.')
}

/// `time.nist.gov`, and the `time-*` servers NIST lists beside it
/// (<https://tf.nist.gov/tf-cgi/servers.cgi>, read 2026-12-04). Not the rest
/// of `nist.gov`: `ut1-wwv.nist.gov` "transmits UT1 rather than UTC(NIST)",
/// and the `ntp-*` servers answer only clients that hold a key.
fn name_is_nist_time(host: &str) -> bool {
    const SUFFIX: &[u8] = b".nist.gov";
    let host = host.as_bytes();
    let Some(label) = host.len().checked_sub(SUFFIX.len()).filter(|&label| label > 0) else {
        return false;
    };
    let (label, suffix) = host.split_at(label);

    if !suffix.eq_ignore_ascii_case(SUFFIX) || label.contains(&b'.') {
        return false;
    }
    label.len() >= 4 && label[..4].eq_ignore_ascii_case(b"time") && (label.len() == 4 || label[4] == b'-')
}

/// A fully qualified name may end with the root's dot.
fn without_root(host: &str) -> &str {
    host.strip_suffix('.').unwrap_or(host)
}

/// By name only: each service asks to be reached by name, and its addresses
/// can change. Case folds ASCII only: folded by the current locale, as
/// `_wcsnicmp` folds it, a name outside ASCII could pass for one of the
/// services'.
fn classify_peer(host: &str) -> Sources {
    let host = without_root(host);

    if host.eq_ignore_ascii_case("time.windows.com") {
        Sources::MICROSOFT
    } else if host.eq_ignore_ascii_case("time.cloudflare.com") {
        Sources::CLOUDFLARE
    } else if name_in(host, "pool.ntp.org") {
        // 0-3.pool.ntp.org and the continent, country and vendor zones under
        // it (https://www.ntppool.org/en/use.html and /en/vendors.html).
        Sources::NTP_POOL
    } else if name_is_nist_time(host) {
        Sources::NIST
    } else {
        Sources::OTHER
    }
}

fn classify_peers(servers: &str) -> Sources {
    peers(servers)
        .filter(|peer| !peer.host.is_empty())
        .fold(Sources::empty(), |sources, peer| sources | classify_peer(peer.host))
}

/// `NtpServer` as diagnostics may report it: each public service's peer by
/// name, lowercase, with its flags; "other" in place of every other peer, so
/// that an organization's server never leaves the computer. Peers are
/// separated by spaces.
///
/// The result is `max_len` bytes at most, and comes with whether every peer
/// fit in that: `false` if they didn't all fit, with the ones that did, a
/// whole peer at a time.
pub fn ntp_server_redacted(ntp_server: &str, max_len: usize) -> (String, bool) {
    let mut redacted = String::new();

    for peer in peers(ntp_server) {
        let host = without_root(peer.host);
        if host.is_empty() {
            continue;
        }
        let token = if classify_peer(peer.host).intersects(Sources::PUBLIC) {
            // Rebuilt from what matched, not copied: lowercase, and the flags
            // reformatted. Only ASCII can match a service's own name. A label
            // under pool.ntp.org, or one of NIST's after its `time-`, can be
            // anything, and stays as it is but for ASCII's case.
            match peer.flags {
                Some(flags) => format!("{},0x{flags:x}", host.to_ascii_lowercase()),
                None => host.to_ascii_lowercase(),
            }
        } else {
            "other".to_owned()
        };
        let separator = usize::from(!redacted.is_empty());
        if redacted.len() + separator + token.len() > max_len {
            return (redacted, false);
        }
        if separator > 0 {
            redacted.push(' ');
        }
        redacted.push_str(&token);
    }
    (redacted, true)
}

/// Where w32time takes the time from, from its configuration: no documented
/// API reports the peer it's using now. Empty if it has none, under `Type`
/// `NoSync` or with an empty `NtpServer`.
pub fn sources(state: &State) -> Sources {
    if state.steered && !state.w32time_running {
        Sources::THIRD_PARTY
    } else if state.type_is("NT5DS") {
        Sources::DOMAIN
    } else if state.type_is("NTP") {
        classify_peers(&state.ntp_server)
    } else if state.type_is("AllSync") {
        // "All the available synchronization mechanisms" (Microsoft Learn):
        // the domain hierarchy and NtpServer both.
        Sources::DOMAIN | classify_peers(&state.ntp_server)
    } else {
        Sources::empty()
    }
}

/// Whether every source is one of [`Sources::PUBLIC`], and there's at least
/// one.
pub fn sources_public(sources: Sources) -> bool {
    !sources.is_empty() && Sources::PUBLIC.contains(sources)
}

/// Whether ApplyClock gives Windows Time [`SERVER`]: where it takes the time
/// from `NtpServer` alone (`Type` `NTP`), and `NtpServer` names only public
/// services, or nothing. An organization's server stays, and so does the
/// domain hierarchy.
pub fn server_replaceable(state: &State) -> bool {
    if !state.type_is("NTP") {
        return false;
    }
    // NtpServer as configured, whether or not anything steers the clock now:
    // not sources(), which reports a third-party client then.
    let peers = classify_peers(&state.ntp_server);
    peers.is_empty() || sources_public(peers)
}

/// Whether setup offers [`SERVER`] where ApplyClock changes nothing: the
/// clock passes the check, Windows Time keeps it, Group Policy doesn't set
/// it, and `NtpServer` is replaceable but isn't Cloudflare's alone, as after
/// an upgrade from a version that left Windows' own server.
pub fn server_offered(state: &State) -> bool {
    // A clock that passes with Windows Time stopped is another client's.
    if !problems(state).is_empty() || !state.w32time_running || state.policy_managed {
        return false;
    }
    server_replaceable(state) && classify_peers(&state.ntp_server) != Sources::CLOUDFLARE
}

/// The sources' names, joined by "+" in the order of [`Sources`]' bits
/// ("microsoft", "cloudflare", "ntp-pool", "nist", "domain", "other",
/// "third-party"), or "none".
pub fn source_names(sources: Sources) -> String {
    // In the order of Sources' bits.
    const NAMES: [(Sources, &str); 7] = [
        (Sources::MICROSOFT, "microsoft"),
        (Sources::CLOUDFLARE, "cloudflare"),
        (Sources::NTP_POOL, "ntp-pool"),
        (Sources::NIST, "nist"),
        (Sources::DOMAIN, "domain"),
        (Sources::OTHER, "other"),
        (Sources::THIRD_PARTY, "third-party"),
    ];
    let names: Vec<_> = NAMES.iter().filter(|(source, _)| sources.contains(*source)).map(|&(_, name)| name).collect();

    if names.is_empty() { "none".to_owned() } else { names.join("+") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::NTP_SERVER_MAX;
    use crate::verdict::Problems;

    /// The sources of a running w32time with this Type and NtpServer.
    fn sources_of(r#type: &str, ntp_server: &str) -> Sources {
        sources(&State {
            steered: true,
            w32time_running: true,
            r#type: r#type.to_owned(),
            ntp_server: ntp_server.to_owned(),
            ..State::default()
        })
    }

    #[test]
    fn the_sources_are_the_kinds_of_server_among_the_peers() {
        // Windows' defaults (Microsoft Learn).
        assert_eq!(sources_of("NTP", "time.windows.com,0x9"), Sources::MICROSOFT);
        assert_eq!(sources_of("NTP", "time.windows.com,0x1"), Sources::MICROSOFT);
        // Names ignore case and may end with the root's dot.
        assert_eq!(sources_of("ntp", "TIME.Windows.COM.,0x8"), Sources::MICROSOFT);
        assert_eq!(sources_of("NTP", "time.cloudflare.com"), Sources::CLOUDFLARE);

        // The pool's numbered, country and vendor zones.
        assert_eq!(sources_of("NTP", "0.pool.ntp.org,0x9  1.pool.ntp.org,0x9\t2.pool.ntp.org,0x9"), Sources::NTP_POOL);
        assert_eq!(sources_of("NTP", "pool.ntp.org 0.ch.pool.ntp.org 2.debian.pool.ntp.org"), Sources::NTP_POOL);
        assert_eq!(sources_of("NTP", "notpool.ntp.org"), Sources::OTHER);

        // NIST's UTC servers, not its UT1 or keyed ones.
        assert_eq!(sources_of("NTP", "time.nist.gov,0x8 time-a-g.nist.gov time-e-wwv.nist.gov"), Sources::NIST);
        assert_eq!(sources_of("NTP", "ut1-wwv.nist.gov"), Sources::OTHER);
        assert_eq!(sources_of("NTP", "ntp-b.nist.gov"), Sources::OTHER);
        assert_eq!(sources_of("NTP", "timex.nist.gov"), Sources::OTHER);

        // A lookalike, an organization's server, and an address, even one of
        // Cloudflare's.
        assert_eq!(sources_of("NTP", "time.windows.com.example.net,0x9"), Sources::OTHER);
        assert_eq!(sources_of("NTP", "ntp.corp.example,0x9 time.windows.com,0x9"), Sources::OTHER | Sources::MICROSOFT);
        assert_eq!(sources_of("NTP", "162.159.200.1"), Sources::OTHER);

        // No peers.
        assert_eq!(sources_of("NTP", ""), Sources::empty());
        assert_eq!(sources_of("NTP", "   "), Sources::empty());
        assert_eq!(sources_of("NoSync", "time.windows.com,0x9"), Sources::empty());

        // The domain hierarchy, alone or with NtpServer.
        assert_eq!(sources_of("NT5DS", "time.windows.com,0x9"), Sources::DOMAIN);
        assert_eq!(sources_of("AllSync", "time.windows.com,0x9"), Sources::DOMAIN | Sources::MICROSOFT);

        // Another client steers, with w32time stopped.
        let mut s = State {
            steered: true,
            r#type: "NTP".to_owned(),
            ntp_server: "time.windows.com,0x9".to_owned(),
            ..State::default()
        };
        assert_eq!(sources(&s), Sources::THIRD_PARTY);
        // Stock w32time between its syncs: what it will sync from.
        s.steered = false;
        assert_eq!(sources(&s), Sources::MICROSOFT);

        assert!(sources_public(Sources::MICROSOFT | Sources::NTP_POOL));
        assert!(!sources_public(Sources::empty()));
        assert!(!sources_public(Sources::DOMAIN | Sources::MICROSOFT));
        assert!(!sources_public(Sources::THIRD_PARTY));

        assert_eq!(source_names(Sources::empty()), "none");
        assert_eq!(source_names(Sources::NTP_POOL | Sources::MICROSOFT), "microsoft+ntp-pool");
        // Every name at once fits.
        let every = source_names(Sources::from_bits_retain(0x7f));
        assert_eq!(every, "microsoft+cloudflare+ntp-pool+nist+domain+other+third-party");
        assert!(every.len() < SOURCE_NAMES_SIZE);

        // A name outside ASCII never passes for a service's. U+0130, capital I
        // with dot above, lowercases to i in some locales.
        assert_eq!(sources_of("NTP", "t\u{130}me.windows.com"), Sources::OTHER);
    }

    /// Whether ApplyClock gives Windows Time Cloudflare's server, under this
    /// Type and NtpServer.
    fn replaceable(r#type: &str, ntp_server: &str) -> bool {
        server_replaceable(&State { r#type: r#type.to_owned(), ntp_server: ntp_server.to_owned(), ..State::default() })
    }

    #[test]
    fn only_public_servers_are_replaceable() {
        // Windows' default, the other public services, Cloudflare's own, and
        // none at all.
        assert!(replaceable("NTP", "time.windows.com,0x9"));
        assert!(replaceable("ntp", "0.pool.ntp.org,0x9 1.pool.ntp.org,0x9"));
        assert!(replaceable("NTP", "time.nist.gov time.windows.com,0x8"));
        assert!(replaceable("NTP", SERVER));
        assert!(replaceable("NTP", ""));

        // An organization's server, alone or among public ones, and an
        // address.
        assert!(!replaceable("NTP", "ntp.corp.example,0x9"));
        assert!(!replaceable("NTP", "ntp.corp.example,0x9 time.windows.com,0x9"));
        assert!(!replaceable("NTP", "162.159.200.1"));

        // The domain hierarchy, alone or with NtpServer; no sync at all; and a
        // Type that couldn't be read.
        assert!(!replaceable("NT5DS", "time.windows.com,0x9"));
        assert!(!replaceable("AllSync", "time.windows.com,0x9"));
        assert!(!replaceable("NoSync", "time.windows.com,0x9"));
        assert!(!replaceable("", "time.windows.com,0x9"));

        // What it gives is Cloudflare's, by name.
        assert_eq!(sources_of("NTP", SERVER), Sources::CLOUDFLARE);
    }

    /// A clock that passes the check, with Windows Time keeping it under Type
    /// NTP from `ntp_server`: Microsoft's high-accuracy profile, as ApplyClock
    /// leaves it.
    fn passing(ntp_server: &str) -> State {
        State {
            steered: true,
            w32time_running: true,
            w32time_automatic: true,
            poll_s: 64,
            r#type: "NTP".to_owned(),
            ntp_server: ntp_server.to_owned(),
            ..State::default()
        }
    }

    #[test]
    fn cloudflare_is_offered_where_apply_clock_changes_nothing() {
        // An upgrade from a version that left Windows' own server, or another
        // public service; and none at all.
        assert!(server_offered(&passing("time.windows.com,0x9")));
        assert!(server_offered(&passing("0.pool.ntp.org,0x9 time.cloudflare.com,0x9")));
        assert!(server_offered(&passing("")));

        // Cloudflare's alone already, whatever its flags or case.
        assert!(!server_offered(&passing(SERVER)));
        assert!(!server_offered(&passing("TIME.Cloudflare.com.,0x8")));

        // An organization's server, or the domain hierarchy.
        assert!(!server_offered(&passing("ntp.corp.example,0x9")));
        let mut s = passing("time.windows.com,0x9");
        s.r#type = "NT5DS".to_owned();
        assert!(!server_offered(&s));

        // Group Policy sets it.
        let mut s = passing("time.windows.com,0x9");
        s.policy_managed = true;
        assert!(!server_offered(&s));

        // The clock fails the check, where ApplyClock gives Cloudflare's
        // server itself; or another client keeps it, with Windows Time
        // stopped.
        let mut s = passing("time.windows.com,0x9");
        s.poll_s = 604800;
        assert!(!server_offered(&s));
        let mut s = passing("time.windows.com,0x9");
        s.w32time_running = false;
        assert_eq!(problems(&s), Problems::empty());
        assert!(!server_offered(&s));
    }

    /// Checks that `NtpServer` redacts to `want`, all of it.
    #[track_caller]
    fn redacts_to(ntp_server: &str, want: &str) {
        assert_eq!(ntp_server_redacted(ntp_server, NTP_SERVER_MAX - 1), (want.to_owned(), true), "{ntp_server:?}");
    }

    #[test]
    fn redaction_names_only_the_public_services() {
        redacts_to("time.windows.com,0x9", "time.windows.com,0x9");
        redacts_to("0.pool.ntp.org,0x9  1.pool.ntp.org,0x9", "0.pool.ntp.org,0x9 1.pool.ntp.org,0x9");
        // Public names are rebuilt: lowercase, without the root's dot, flags
        // reformatted.
        redacts_to("TIME.Cloudflare.COM.,0X08 time.nist.gov", "time.cloudflare.com,0x8 time.nist.gov");
        // Everything else is a sentinel, flags and all.
        redacts_to("ntp.corp.example,0x9 time.windows.com,0x9", "other time.windows.com,0x9");
        redacts_to("10.0.0.1,0x8 ut1-wwv.nist.gov", "other other");
        // Text that isn't flags isn't copied.
        redacts_to("time.windows.com,acme-corp", "time.windows.com,0xac");
        redacts_to("time.windows.com,xyz", "time.windows.com");
        redacts_to("", "");
        redacts_to("  ", "");

        // What doesn't fit is left off, a whole peer at a time: 23 bytes are
        // what the C's buffer of 24 held.
        assert_eq!(
            ntp_server_redacted("time.windows.com,0x9 time.cloudflare.com", 23),
            ("time.windows.com,0x9".to_owned(), false)
        );
        assert_eq!(ntp_server_redacted("x", 0), (String::new(), false));
    }

    // The tests above came over from the C's (test/unit.c, up to 0.2.0). The
    // ones below are of what the C left to its runtime.

    #[test]
    fn flags_are_read_as_wcstoul_read_them() {
        // What ucrtbase.dll 10.0.26100.9711's wcstoul made of each, in base
        // 16, and whether it read anything (2026-12-09).
        for (text, want) in [
            ("0x9", Some(0x9)),
            ("0X08", Some(0x8)),
            ("9,1", Some(0x9)),
            ("1g", Some(0x1)),
            ("acme-corp", Some(0xac)),
            ("ffffffff", Some(0xffff_ffff)),
            ("0", Some(0)),
            ("xyz", None),
            ("", None),
            // 0x with no digit after it isn't even the zero.
            ("0x", None),
            ("0xg", None),
            ("0x 9", None),
            ("x1", None),
            // And it counts once, at the start.
            ("00x1", Some(0)),
            ("0x0x9", Some(0)),
            // A sign, once, before the 0x.
            ("+9", Some(0x9)),
            ("-1", Some(0xffff_ffff)),
            ("-0x1", Some(0xffff_ffff)),
            ("-0", Some(0)),
            ("+", None),
            ("-", None),
            ("- 1", None),
            ("--1", None),
            ("+-1", None),
            ("0x-1", None),
            ("0x+1", None),
            // Past 32 bits, whatever the sign.
            ("100000000", Some(0xffff_ffff)),
            ("0x123456789", Some(0xffff_ffff)),
            ("-0x123456789", Some(0xffff_ffff)),
            // Other scripts' digits: Arabic-Indic one, fullwidth one, and
            // Arabic-Indic zero before the x.
            ("\u{661}", Some(0x1)),
            ("0x\u{ff11}f", Some(0x1f)),
            ("\u{660}x9", Some(0x9)),
        ] {
            assert_eq!(parse_flags(text), want, "{text:?}");
        }
    }

    #[test]
    fn peers_are_separated_as_iswspace_separated_them() {
        // U+180E is a space to the C runtime and not to Rust; U+200B, ZERO
        // WIDTH SPACE, is one to neither.
        assert_eq!(sources_of("NTP", "time.windows.com\u{180e}ntp.corp.example"), Sources::MICROSOFT | Sources::OTHER);
        assert_eq!(sources_of("NTP", "time.windows.com\u{200b}time.nist.gov"), Sources::OTHER);
        assert_eq!(sources_of("NTP", "time.windows.com\u{a0}time.nist.gov"), Sources::MICROSOFT | Sources::NIST);

        // A peer with flags and no name isn't a source, nor is it reported,
        // but its flags count; the root alone is a source, and isn't reported.
        assert_eq!(sources_of("NTP", ",0x1"), Sources::empty());
        assert_eq!(sources_of("NTP", "."), Sources::OTHER);
        redacts_to(",0x1 . time.nist.gov", "time.nist.gov");
        assert!(any_special_interval(",0x1"));
        assert!(any_special_interval("time.windows.com,0x8 time.nist.gov,0x9"));
        assert!(!any_special_interval("time.windows.com,0x8 time.nist.gov"));
        // A comma before a space, or at the end, has no flags after it.
        assert!(!any_special_interval("time.windows.com, 0x1"));
        assert!(!any_special_interval("time.windows.com,"));
    }

    #[test]
    fn a_label_outside_ascii_keeps_its_characters() {
        // Under the pool, and after NIST's `time-`. The C wrote the low byte
        // of each UTF-16 code unit.
        redacts_to("B\u{fc}ro.Pool.NTP.org,0x9", "b\u{fc}ro.pool.ntp.org,0x9");
        redacts_to("Time-B\u{fc}ro.NIST.gov", "time-b\u{fc}ro.nist.gov");
    }
}
