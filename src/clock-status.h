// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#ifdef __cplusplus
extern "C" {
#endif

/* Shows the clock in OBS's status bar, after its FPS, read every second on a
 * thread of its own (AGENTS.md, "The status bar"). Call it on the UI thread
 * once OBS has loaded. */
void chronotv_clock_status_start(void);

/* Stops the reading, waiting for its thread, and takes the label away. Call
 * it on the UI thread, as OBS exits and as the plugin unloads. */
void chronotv_clock_status_stop(void);

#ifdef __cplusplus
}
#endif
