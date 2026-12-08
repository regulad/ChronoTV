// SPDX-License-Identifier: AGPL-3.0-or-later

/* The plugin's warnings over OBS's window: the clock's (timesync-warning.c)
 * and the stream codec's (plugin-main.c). */

#include "dialog.h"
#include "diagnostics.h"

#include <obs-frontend-api.h>
#include <obs-module.h>
#include <util/bmem.h>
#include <util/dstr.h>
#include <util/platform.h>
#include <util/task.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

struct dialog {
	const char *key;
	char *arg;
};

/* A thread that a dialog asked for on OBS's UI thread is queued from. OBS's
 * UI task handler runs a task queued from the UI thread at once
 * (ui_task_handler in UI/obs-app.cpp: QMetaObject::invokeMethod with
 * Qt::AutoConnection), so the dialog's modal loop would hold up whatever
 * asked for it: the codec warning held the stream back, as it was starting,
 * until the dialog was dismissed (Windows Sandbox, 2026-12-07). The UI
 * thread's own. */
static os_task_queue_t *hop;

/* A task on OBS's UI thread, so an entry point: under the diagnostics' crash
 * filter, but for MessageBoxW, which runs OBS's windows while it waits. */
static void show(void *param)
{
	struct dialog *dialog = param;
	struct dstr text = {0};
	HWND window = NULL;
	wchar_t *title = NULL;
	wchar_t *body = NULL;

	__try {
		dstr_copy(&text, obs_module_text(dialog->key));
		if (dialog->arg)
			dstr_replace(&text, "%1", dialog->arg);
		os_utf8_to_wcs_ptr(obs_module_text("Warning.Title"), 0, &title);
		os_utf8_to_wcs_ptr(text.array, 0, &body);
		window = (HWND)obs_frontend_get_main_window_handle();
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	if (title && body)
		MessageBoxW(window, body, title, MB_OK | MB_ICONWARNING);
	bfree(title);
	bfree(body);
	dstr_free(&text);
	bfree(dialog->arg);
	bfree(dialog);
}

/* A task on the hop's thread, so an entry point. */
static void queue_show(void *param)
{
	__try {
		obs_queue_task(OBS_TASK_UI, show, param, false);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}

void chronotv_dialog_warn(const char *key, const char *arg)
{
	struct dialog *dialog = bzalloc(sizeof(*dialog));

	dialog->key = key;
	dialog->arg = arg ? bstrdup(arg) : NULL;
	if (obs_in_task_thread(OBS_TASK_UI)) {
		if (!hop)
			hop = os_task_queue_create();
		if (hop && os_task_queue_queue_task(hop, queue_show, dialog))
			return;
	}
	/* From another thread, queued; without the hop's thread, at once. */
	obs_queue_task(OBS_TASK_UI, show, dialog, false);
}

void chronotv_dialog_stop(void)
{
	/* Runs what's queued, then ends its thread. */
	os_task_queue_destroy(hop);
	hop = NULL;
}
