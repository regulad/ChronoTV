// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#ifdef __cplusplus
extern "C" {
#endif

/* Shows the text data/locale holds under key as a warning over OBS's window,
 * with "%1" in it replaced by arg unless arg is NULL. It's a task on OBS's UI
 * thread, queued behind what that thread is doing, so it can be called from
 * any thread, and returns at once. key must outlive the task: a literal. */
void chronotv_dialog_warn(const char *key, const char *arg);

/* Waits for the dialogs still being queued, as the plugin unloads: on the
 * UI thread, before the diagnostics stop. */
void chronotv_dialog_stop(void);

#ifdef __cplusplus
}
#endif
