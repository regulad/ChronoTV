// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#include "timesync.h"

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The clock's label in OBS's status bar, after its FPS, hidden until it's
 * first set. False if OBS has no main window. Every function here is called
 * on the UI thread. */
bool chronotv_status_bar_create(void);

/* Shows text, UTF-8, in the level's color, with tooltip as its tooltip.
 * Does nothing once the label is gone. */
void chronotv_status_bar_set(enum chronotv_timesync_level level, const char *text, const char *tooltip);

/* Takes the label out of the status bar, if OBS hasn't already deleted it
 * with its window. */
void chronotv_status_bar_destroy(void);

#ifdef __cplusplus
}
#endif
