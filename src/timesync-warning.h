// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#ifdef __cplusplus
extern "C" {
#endif

/* Checks the clock once OBS has loaded: a line in OBS's log always, and a
 * dialog over OBS's window when the clock isn't disciplined. Call it on the
 * UI thread. */
void oci_timesync_warn(void);

#ifdef __cplusplus
}
#endif
