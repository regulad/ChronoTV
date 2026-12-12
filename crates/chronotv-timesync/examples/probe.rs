// SPDX-License-Identifier: AGPL-3.0-or-later

//! Prints what the clock check reads on this computer, and its verdict: what
//! the plugin would say about it. Exits 0 when every reading succeeded,
//! whatever the verdict. The check is Windows', so elsewhere it does nothing.

#[cfg(windows)]
use std::process::ExitCode;
#[cfg(windows)]
use std::time::Instant;

#[cfg(windows)]
use chronotv_timesync::{
    Counters, Level, advice, figures, level, problems, read, read_settings, source_names, sources, sources_public,
};

#[cfg(not(windows))]
fn main() {}

/// A counter of Windows Time's with its unit: -1 where it couldn't be read.
#[cfg(windows)]
fn counter(value: Option<i64>, unit: &str) -> String {
    match value {
        Some(value) => format!("{value}{unit}"),
        None => format!("-1{unit} (unknown)"),
    }
}

#[cfg(windows)]
fn main() -> ExitCode {
    let started = Instant::now();
    let (state, ok) = read();
    let took = started.elapsed();
    let problems = problems(&state);
    let sources = sources(&state);

    println!("read:              {}, in {} ms", if ok { "complete" } else { "incomplete" }, took.as_millis());
    println!("steered:           {}", u8::from(state.steered));
    println!("w32time running:   {}", u8::from(state.w32time_running));
    println!("w32time automatic: {}", u8::from(state.w32time_automatic));
    println!("w32time triggered: {}", u8::from(state.w32time_triggered));
    println!("poll:              {} s", state.poll_s);
    println!("policy managed:    {}", u8::from(state.policy_managed));
    println!("problems:          {:#x}{}", problems.bits(), if problems.is_empty() { " (disciplined)" } else { "" });
    println!("advice:            {}", advice(&state).name());
    println!("NTP sources:       {}", counter(state.ntp_sources.map(i64::from), ""));
    println!("offset:            {}", counter(state.offset_us, " us"));
    println!("round trip:        {}", counter(state.roundtrip_us, " us"));
    println!("Type:              {}", state.r#type);
    println!("NtpServer:         {}", state.ntp_server);
    println!("sources:           {}{}", source_names(sources), if sources_public(sources) { " (public)" } else { "" });

    // What the status bar would show at 60 fps, and how long its
    // once-a-second reading takes with the counters open.
    let mut counters = Counters::open();
    let level = match level(&state, 60, 1) {
        Level::Unknown => "unknown",
        Level::Good => "good",
        Level::Fair => "fair",
        Level::Bad => "bad",
        Level::Info => "info",
    };

    println!("status bar:        {} ({level} at 60 fps)", figures(&state).as_deref().unwrap_or("(no figures)"));
    let before = Instant::now();
    let (mut again, _) = read_settings();
    if let Some(counters) = &mut counters {
        counters.read(&mut again);
    }
    let took = before.elapsed();
    println!(
        "status reading:    {:.2} ms, counters {}",
        took.as_secs_f64() * 1000.0,
        if counters.is_some() { "open" } else { "unavailable" }
    );
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
