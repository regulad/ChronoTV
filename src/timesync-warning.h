// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#ifdef __cplusplus
extern "C" {
#endif

/* Checks the clock once OBS has loaded, on a thread of its own: reading
 * Windows Time's counters takes up to half a second. A line in OBS's log
 * always, and a dialog over OBS's window when the clock isn't disciplined,
 * saying what the computer needs. Where Windows Time runs with the right
 * settings but hasn't steered the clock yet, it looks again for a few
 * minutes first. Call it on the UI thread. */
void oci_timesync_warn(void);

/* Reads the clock again as a stream starts, on the check's thread, for OBS's
 * log and the diagnostics, which the stream's transaction carries. Call it on
 * the UI thread. */
void oci_timesync_stream_starting(void);

/* Stops the check's waiting, and waits for its thread, as the plugin
 * unloads: before the diagnostics stop. */
void oci_timesync_warn_stop(void);

#ifdef __cplusplus
}
#endif
