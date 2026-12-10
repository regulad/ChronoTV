// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ChronoTV's settings, in a dialog over OBS's main window, modal: the clock
 * slide, in seconds from min_s to max_s, from *slide_s, which it sets where
 * the dialog is accepted (AGENTS.md, "The clock slide"). The texts are UTF-8,
 * in OBS's language. False where it's cancelled, or OBS has no main window.
 * Called on the UI thread. */
bool chronotv_settings_dialog(const char *title, const char *slide_label, const char *slide_help, double min_s,
			      double max_s, double *slide_s);

#ifdef __cplusplus
}
#endif
