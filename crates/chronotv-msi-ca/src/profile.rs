// SPDX-License-Identifier: AGPL-3.0-or-later

//! What ApplyClock and ApplyServer write, and where (AGENTS.md, "Keeping the
//! clock accurate"): Microsoft's high-accuracy profile for Windows Time, how
//! its service is kept running, and how w32tm is run for ResetClock's reset.
//! `windows.rs` does the writing.

/// Windows Time's own keys, under `HKEY_LOCAL_MACHINE`: the service's, not
/// Group Policy's, which ApplyClock leaves alone.
pub(crate) const PARAMETERS_KEY: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters";
pub(crate) const CONFIG_KEY: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\Config";
pub(crate) const NTP_CLIENT_KEY: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\TimeProviders\NtpClient";

/// Parameters' value that names Windows Time's peers, which gets
/// `chronotv_timesync::SERVER` where it's replaceable.
pub(crate) const NTP_SERVER: &str = "NtpServer";

/// Microsoft's "Configuring systems for high accuracy", with
/// `MaxAllowedPhaseOffset` 1 for 1-second accuracy: each value's key, its name
/// and what it's set to, in the order they're written. `UtilizeSslTimeData`
/// takes effect at Windows' next start.
pub(crate) const PROFILE: [(&str, &str, u32); 7] = [
    (CONFIG_KEY, "MinPollInterval", 6),
    (CONFIG_KEY, "MaxPollInterval", 6),
    (CONFIG_KEY, "UpdateInterval", 100),
    (CONFIG_KEY, "FrequencyCorrectRate", 2),
    (CONFIG_KEY, "UtilizeSslTimeData", 0),
    (CONFIG_KEY, "MaxAllowedPhaseOffset", 1),
    (NTP_CLIENT_KEY, "SpecialPollInterval", 64),
];

/// How long to wait for Windows Time to start or stop, and for w32tm, in
/// milliseconds.
pub(crate) const WAIT_MS: u32 = 30_000;

/// How long to wait between two looks at whether Windows Time has started or
/// stopped, in milliseconds.
pub(crate) const POLL_MS: u32 = 250;

/// Windows Time restarted when it fails, as regulad/dotfiles sets it: a
/// minute after each failure, the first, the second and every one after, with
/// their count starting again after a day without one, in seconds.
pub(crate) const RESTART_DELAYS_MS: [u32; 3] = [60_000; 3];
pub(crate) const FAILURE_RESET_S: u32 = 86_400;

/// w32tm's file, under the system folder.
const W32TM: &str = r"\w32tm.exe";

/// w32tm's path under `system_folder`, and the command line that runs it with
/// `arguments`, the path in quotes before them: both in UTF-16, with their
/// terminators, as `CreateProcessW` takes them.
pub(crate) fn w32tm(system_folder: &[u16], arguments: &str) -> (Vec<u16>, Vec<u16>) {
    let mut program = system_folder.to_vec();
    program.extend(W32TM.encode_utf16());

    let mut command: Vec<u16> = "\"".encode_utf16().collect();
    command.extend(&program);
    command.extend("\" ".encode_utf16());
    command.extend(arguments.encode_utf16());

    program.push(0);
    command.push(0);
    (program, command)
}

#[cfg(test)]
mod tests {
    use chronotv_timesync::{MAX_POLL_S, Problems, SERVER, State, problems, server_offered};

    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// What the profile sets `name` to.
    fn profile(name: &str) -> u32 {
        let mut values = PROFILE.iter().filter(|(_, value, _)| *value == name);
        let &(_, _, set_to) = values.next().unwrap_or_else(|| panic!("the profile has no {name}"));

        assert!(values.next().is_none(), "the profile sets {name} twice");
        set_to
    }

    #[test]
    fn the_profile_is_the_one_microsoft_gives_for_high_accuracy() {
        // AGENTS.md, "Keeping the clock accurate".
        assert_eq!(profile("MinPollInterval"), 6);
        assert_eq!(profile("MaxPollInterval"), 6);
        assert_eq!(profile("SpecialPollInterval"), 64);
        assert_eq!(profile("UpdateInterval"), 100);
        assert_eq!(profile("FrequencyCorrectRate"), 2);
        assert_eq!(profile("UtilizeSslTimeData"), 0);
        assert_eq!(profile("MaxAllowedPhaseOffset"), 1);
        assert_eq!(PROFILE.len(), 7);
    }

    #[test]
    fn each_value_is_written_where_windows_time_reads_it() {
        // The NTP client's own interval in its provider's key, the rest in
        // Config (Microsoft Learn, "Windows Time service tools and
        // settings"), and the peers in Parameters: the service's keys, never
        // Group Policy's, under SOFTWARE\Policies.
        const SERVICE: &str = r"SYSTEM\CurrentControlSet\Services\W32Time";

        for (key, name, _) in PROFILE {
            let subkey = if name == "SpecialPollInterval" { r"TimeProviders\NtpClient" } else { "Config" };
            assert_eq!(key, format!(r"{SERVICE}\{subkey}"), "{name}");
        }
        assert_eq!(PARAMETERS_KEY, format!(r"{SERVICE}\Parameters"));
        assert_eq!(NTP_SERVER, "NtpServer");
    }

    #[test]
    fn a_clock_on_the_profile_passes_the_check_once_it_is_steered() {
        // Whichever of the two the check reads: SpecialPollInterval for a
        // peer flagged 0x1, as ApplyClock's server is, and 2^MaxPollInterval
        // otherwise.
        assert!(profile("SpecialPollInterval") <= MAX_POLL_S);
        assert!(1 << profile("MaxPollInterval") <= MAX_POLL_S);
        assert!(SERVER.ends_with(",0x9"));

        // As ApplyClock leaves a standalone Windows, once Windows Time has
        // synced: nothing left to fix, and nothing left to offer.
        let applied = State {
            steered: true,
            w32time_running: true,
            w32time_automatic: true,
            w32time_triggered: false,
            poll_s: profile("SpecialPollInterval"),
            r#type: "NTP".to_owned(),
            ntp_server: SERVER.to_owned(),
            ..State::default()
        };
        assert_eq!(problems(&applied), Problems::empty());
        assert!(!server_offered(&applied));
    }

    #[test]
    fn windows_time_is_waited_for_and_restarted_as_the_c_did() {
        // 30 s, looked at every 250 ms: 121 looks, the last at 30 s.
        assert_eq!((0..=WAIT_MS).step_by(POLL_MS as usize).count(), 121);
        assert_eq!(WAIT_MS / 1000, 30);
        // Restarted a minute after every failure, counted over a day.
        assert_eq!(RESTART_DELAYS_MS, [60_000, 60_000, 60_000]);
        assert_eq!(FAILURE_RESET_S, 24 * 60 * 60);
    }

    #[test]
    fn w32tm_runs_from_the_system_folder() {
        let (program, command) = w32tm(&utf16(r"C:\WINDOWS\system32"), "/unregister");

        assert_eq!(program, utf16("C:\\WINDOWS\\system32\\w32tm.exe\0"));
        assert_eq!(command, utf16("\"C:\\WINDOWS\\system32\\w32tm.exe\" /unregister\0"));

        // A folder with a space in it stays one argument.
        let (program, command) = w32tm(&utf16(r"D:\Win dows\System32"), "/register");
        assert_eq!(program, utf16("D:\\Win dows\\System32\\w32tm.exe\0"));
        assert_eq!(command, utf16("\"D:\\Win dows\\System32\\w32tm.exe\" /register\0"));
    }
}
