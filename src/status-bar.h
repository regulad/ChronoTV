// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The plugin's labels in OBS's status bar, in the order they're shown, after
 * its FPS (AGENTS.md, "The status bar"). The plugin's Rust reads this header
 * for them and the levels (build.rs in crates/chronotv-plugin), so they're
 * defined here alone. */
enum chronotv_status_bar_item {
	CHRONOTV_STATUS_BAR_GENLOCK, /* the frame's place on the frame grid */
	CHRONOTV_STATUS_BAR_TIME,    /* the frame's time */
	CHRONOTV_STATUS_BAR_CLOCK,   /* how far off the clock is */
	CHRONOTV_STATUS_BAR_BYPASS,  /* that a receiver source is bypassed */
	CHRONOTV_STATUS_BAR_ITEMS,   /* how many there are */
};

/* The colors a label is shown in. */
enum chronotv_status_bar_level {
	CHRONOTV_STATUS_BAR_UNKNOWN,    /* gray */
	CHRONOTV_STATUS_BAR_GOOD,       /* green */
	CHRONOTV_STATUS_BAR_FAIR,       /* yellow */
	CHRONOTV_STATUS_BAR_BAD,        /* red */
	CHRONOTV_STATUS_BAR_INFO,       /* blue */
	CHRONOTV_STATUS_BAR_PLAIN,      /* the theme's own text color */
	CHRONOTV_STATUS_BAR_EVALUATION, /* bold purple: set for evaluation */
};

/* Puts the labels in OBS's status bar, after its FPS, each hidden until it's
 * first set. True where they're there already; false if OBS has no main
 * window. Every function here is called on the UI thread. */
bool chronotv_status_bar_create(void);

/* Shows text, UTF-8, in an item's label, in the level's color, with tooltip as
 * its tooltip. Does nothing once the labels are gone. */
void chronotv_status_bar_set(enum chronotv_status_bar_item item, enum chronotv_status_bar_level level, const char *text,
			     const char *tooltip);

/* Hides an item's label again. Does nothing once the labels are gone. */
void chronotv_status_bar_hide(enum chronotv_status_bar_item item);

/* Takes the labels out of the status bar, if OBS hasn't already deleted them
 * with its window. */
void chronotv_status_bar_destroy(void);

#ifdef __cplusplus
}
#endif
