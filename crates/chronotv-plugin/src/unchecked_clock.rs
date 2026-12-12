// SPDX-License-Identifier: AGPL-3.0-or-later

//! On Linux, ChronoTV doesn't check the computer's clock: the check, and the
//! status bar's figures for it, read Windows Time (AGENTS.md, "Keeping the
//! clock accurate"). This stands in for `timesync_warning.rs` and
//! `clock_status.rs` with the calls the plugin makes of them, and says once,
//! in OBS's log, that the clock isn't checked.

use crate::obs;

/// As OBS has loaded.
pub fn warn() {
    obs::info(
        "ChronoTV doesn't check this computer's clock on Linux: keep it synchronized, with chrony or \
         systemd-timesyncd, since the frame grid and the stamps are only as accurate as it is",
    );
}

/// As a stream starts.
pub const fn stream_starting() {}

/// As OBS has loaded: there's no clock label in the status bar.
pub const fn start() {}

pub const fn stop() {}
