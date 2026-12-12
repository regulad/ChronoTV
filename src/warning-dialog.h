// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#ifdef __cplusplus
extern "C" {
#endif

/* One of the plugin's warnings, over OBS's main window, on Linux, where
 * Windows' MessageBoxW isn't: a Qt message box with title and text, UTF-8,
 * and an OK button. It doesn't wait: it shows the box, and returns, and the
 * box deletes itself once it's closed. Called on the UI thread. */
void chronotv_warning_dialog(const char *title, const char *text);

#ifdef __cplusplus
}
#endif
