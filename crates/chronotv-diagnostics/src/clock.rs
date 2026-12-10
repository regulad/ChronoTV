// SPDX-License-Identifier: AGPL-3.0-or-later

//! The clock as the check read it (AGENTS.md, "Keeping the clock accurate").

use chronotv_timesync::{Problems, State, advice, ntp_server_redacted, problems, source_names, sources};

use crate::value::{self, Value};
use crate::{on, raw, sys, tag};

/// The names of the check's problems, in the order of their bits.
const PROBLEMS: [(Problems, &str); 4] = [
    (Problems::NOT_STEERED, "not-steered"),
    (Problems::NOT_AUTOMATIC, "not-automatic"),
    (Problems::TRIGGERED, "triggered"),
    (Problems::POLL_TOO_LONG, "poll-too-long"),
];

/// The most of `NtpServer`, redacted, that the context holds, in bytes: what
/// fit, if not all of it.
const SERVERS_MAX: usize = 511;

/// Windows Time's `Type`, as it documents it; anything else is "other".
fn type_name(r#type: &str) -> &'static str {
    const TYPES: [&str; 4] = ["NTP", "NT5DS", "AllSync", "NoSync"];

    if r#type.is_empty() {
        return "none";
    }
    TYPES.into_iter().find(|name| name.eq_ignore_ascii_case(r#type)).unwrap_or("other")
}

/// A counter of Windows Time's, or null if it couldn't be read.
fn counter(counter: Option<i64>) -> Value {
    counter.map_or_else(value::null, value::int)
}

/// The same, as a tag's text.
fn counter_text(counter: Option<i64>) -> String {
    counter.map_or_else(|| "unknown".to_owned(), |counter| counter.to_string())
}

/// The clock as the check read it, as the `clock` context and tags: where the
/// time comes from only as the public services' names, or `other`
/// (`chronotv_timesync::ntp_server_redacted()`); Windows Time's counters; and
/// what the computer needs (`chronotv_timesync::advice()`).
pub fn clock(state: &State, complete: bool) {
    if !on() {
        return;
    }
    let found = problems(state);
    let why: Vec<_> = PROBLEMS.iter().filter(|(problem, _)| found.contains(*problem)).map(|&(_, name)| name).collect();
    let why = if why.is_empty() { "none".to_owned() } else { why.join("+") };
    let advice = advice(state).name();
    let names = source_names(sources(state));
    let (servers, _) = ntp_server_redacted(&state.ntp_server, SERVERS_MAX);
    let ntp_sources = state.ntp_sources.map(i64::from);
    let clock = value::object();
    let (name, name_len) = raw("clock");

    value::set(clock, "disciplined", value::flag(found.is_empty()));
    value::set(clock, "problems", value::text(&why));
    value::set(clock, "steered", value::flag(state.steered));
    value::set(clock, "w32time_running", value::flag(state.w32time_running));
    value::set(clock, "w32time_automatic", value::flag(state.w32time_automatic));
    value::set(clock, "w32time_triggered", value::flag(state.w32time_triggered));
    value::set(clock, "poll_s", value::int(i64::from(state.poll_s)));
    value::set(clock, "policy_managed", value::flag(state.policy_managed));
    value::set(clock, "type", value::text(type_name(&state.r#type)));
    value::set(clock, "sources", value::text(&names));
    value::set(clock, "ntp_server", value::text(&servers));
    value::set(clock, "ntp_sources", counter(ntp_sources));
    value::set(clock, "offset_us", counter(state.offset_us));
    value::set(clock, "advice", value::text(advice));
    value::set(clock, "complete", value::flag(complete));
    // SAFETY: the SDK copies the name and takes the object.
    unsafe { sys::sentry_set_context_n(name, name_len, clock) };

    // Sentry keeps tags on transactions, not contexts, so what says why a
    // clock fails is a tag too.
    tag("clock.disciplined", if found.is_empty() { "yes" } else { "no" });
    tag("clock.problems", &why);
    tag("clock.advice", advice);
    tag("clock.ntp_sources", &counter_text(ntp_sources));
    // To the nearest millisecond.
    tag("clock.offset_ms", &counter_text(state.offset_us.map(|offset| offset.saturating_add(500) / 1000)));
    tag("clock.sources", &names);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_is_named_as_windows_time_documents_it() {
        assert_eq!(type_name(""), "none");
        assert_eq!(type_name("ntp"), "NTP");
        assert_eq!(type_name("nt5ds"), "NT5DS");
        assert_eq!(type_name("ALLSYNC"), "AllSync");
        assert_eq!(type_name("NoSync"), "NoSync");
        assert_eq!(type_name("ntp.corp.example.org"), "other");
    }
}
