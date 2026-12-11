// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#include <stdbool.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The Tools menu's conversion of Media Sources to ChronoTV Receivers
 * (AGENTS.md, "Converting Media Sources"), in a dialog over OBS's main
 * window, modal: intro, then a check box for each of count sources, labeled
 * labels[i] and ticked where ticked[i] is, which it sets to what's ticked
 * where the dialog is accepted, by its button labeled convert. With none, it
 * says none, and offers only Close. The texts are UTF-8, in OBS's language.
 * False where it's cancelled, there's none, or OBS has no main window. Called
 * on the UI thread. */
bool chronotv_convert_dialog(const char *title, const char *intro, const char *none, const char *convert,
			     const char *const *labels, bool *ticked, size_t count);

#ifdef __cplusplus
}
#endif
