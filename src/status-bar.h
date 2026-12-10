// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The colors the clock is shown in (AGENTS.md, "The status bar"). The
 * plugin's Rust reads this header for them (build.rs in
 * crates/chronotv-plugin), so they're defined here alone. */
enum chronotv_status_bar_level {
	CHRONOTV_STATUS_BAR_UNKNOWN, /* gray */
	CHRONOTV_STATUS_BAR_GOOD,    /* green */
	CHRONOTV_STATUS_BAR_FAIR,    /* yellow */
	CHRONOTV_STATUS_BAR_BAD,     /* red */
	CHRONOTV_STATUS_BAR_INFO,    /* blue */
};

/* The clock's label in OBS's status bar, after its FPS, hidden until it's
 * first set. False if OBS has no main window. Every function here is called
 * on the UI thread. */
bool chronotv_status_bar_create(void);

/* Shows text, UTF-8, in the level's color, with tooltip as its tooltip.
 * Does nothing once the label is gone. */
void chronotv_status_bar_set(enum chronotv_status_bar_level level, const char *text, const char *tooltip);

/* Takes the label out of the status bar, if OBS hasn't already deleted it
 * with its window. */
void chronotv_status_bar_destroy(void);

#ifdef __cplusplus
}
#endif
