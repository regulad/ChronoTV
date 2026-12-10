// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the check goes by: Windows Time's settings, whether anything steers
//! the clock, and Windows Time's own figures.

/// The longest interval between polls that still counts as disciplined, in
/// seconds: 2^10 s, `MaxPollInterval` 10. Windows' standalone default polls
/// once a week (`SpecialPollInterval` 604800); Microsoft's high-accuracy
/// profile polls every 64 s.
pub const MAX_POLL_S: u32 = 1024;

/// Room for Parameters' `NtpServer`, in UTF-16 code units, its terminator
/// among them: a longer one counts as a reading that failed.
pub const NTP_SERVER_MAX: usize = 1024;

/// What the check reads. Its default has everything off, zero, empty or
/// unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// `GetSystemTimeAdjustmentPrecise`: a time client, w32time or another, is
    /// slewing the clock right now.
    pub steered: bool,
    /// w32time is running now (`SERVICE_RUNNING`).
    pub w32time_running: bool,
    /// Starts with Windows (`SERVICE_AUTO_START`).
    pub w32time_automatic: bool,
    /// Has start triggers: it starts when asked and stops itself again, as a
    /// standalone Windows ships it.
    pub w32time_triggered: bool,
    /// The longest w32time waits between polls, in seconds:
    /// `SpecialPollInterval` for peers flagged `0x1` under `Type` `NTP` or
    /// `AllSync`, 2^`MaxPollInterval` otherwise, `u32::MAX` for `Type`
    /// `NoSync`.
    pub poll_s: u32,
    /// Group Policy sets Windows Time's settings, under
    /// `HKLM\SOFTWARE\Policies\Microsoft\W32Time`.
    pub policy_managed: bool,
    /// Parameters' `Type` (`NTP`, `NT5DS`, `AllSync` or `NoSync`), as
    /// configured; empty if absent.
    pub r#type: String,
    /// Parameters' `NtpServer`, as configured; empty if absent.
    pub ntp_server: String,
    /// Windows Time's own view, in this and the two below, from the
    /// performance counters it publishes while it runs, for the logs, the
    /// diagnostics and the status bar; `None` where they can't be read. They
    /// aren't part of the check, and not one of them tells a Windows Time that
    /// started a minute ago from one that can't reach its server (Windows
    /// Sandbox, 2026-12-06).
    ///
    /// `NTP Client Time Source Count`, which Microsoft Learn calls the time
    /// servers "responding to this client's requests": with NTP blocked, it
    /// read 1, and after a restart on a working network, 0 until the clock
    /// was steered.
    pub ntp_sources: Option<i32>,
    /// `Computed Time Offset`: how far it reckons the clock is from its time
    /// source, in microseconds, without a sign. 0 until it first syncs.
    pub offset_us: Option<i64>,
    /// `NTP Roundtrip Delay`: how long its last request to its time server
    /// took to be answered, in microseconds. An uneven path can put the offset
    /// off by up to half of it (Microsoft Learn, "Time accuracy improvements
    /// for Windows Server 2016," Network considerations). Not in the
    /// diagnostics.
    pub roundtrip_us: Option<i64>,
}

impl State {
    /// Whether Parameters' `Type` is this one, whatever its case in ASCII.
    pub(crate) fn type_is(&self, name: &str) -> bool {
        self.r#type.eq_ignore_ascii_case(name)
    }
}
