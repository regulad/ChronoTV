// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#ifdef __cplusplus
extern "C" {
#endif

/* Checks the clock once OBS has loaded, on a thread of its own: reading
 * Windows Time's counters takes up to half a second. A line in OBS's log
 * always, and a dialog over OBS's window when the clock isn't disciplined,
 * saying what the computer needs. Call it on the UI thread. */
void oci_timesync_warn(void);

/* Waits for the check to finish, if it's running, as the plugin unloads:
 * before the diagnostics stop. */
void oci_timesync_warn_stop(void);

#ifdef __cplusplus
}
#endif
