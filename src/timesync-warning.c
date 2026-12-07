// SPDX-License-Identifier: AGPL-3.0-or-later

/* The plugin's half of keeping the clock accurate (AGENTS.md, "Keeping the
 * clock accurate"): the installer fixes Windows Time's settings, with the
 * one elevation it already has, and the plugin only reads them and warns. */

#include "timesync-warning.h"
#include "diagnostics.h"
#include "timesync.h"

#include <inttypes.h>
#include <stdio.h>

#include <obs-frontend-api.h>
#include <obs-module.h>
#include <plugin-support.h>
#include <util/dstr.h>
#include <util/platform.h>
#include <util/task.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

/* The check's thread, OBS's own task queue: from when OBS has loaded until
 * the plugin unloads, which waits for it. */
static os_task_queue_t *queue;

/* The warning's text for what the computer needs (data/locale). */
static const char *message(enum oci_timesync_advice advice)
{
	switch (advice) {
	case OCI_TIMESYNC_ADVICE_MANAGED:
		return "ClockWarning.Managed";
	case OCI_TIMESYNC_ADVICE_NOT_SYNCED:
		return "ClockWarning.NotSynced";
	default:
		return "ClockWarning.Repair";
	}
}

/* A task on OBS's UI thread, so an entry point: under the diagnostics' crash
 * filter, but for MessageBoxW, which runs OBS's windows while it waits.
 * param is the text's key (message()). */
static void show_dialog(void *param)
{
	const char *key = param;
	HWND window = NULL;
	wchar_t *title = NULL;
	wchar_t *text = NULL;

	__try {
		os_utf8_to_wcs_ptr(obs_module_text("ClockWarning.Title"), 0, &title);
		os_utf8_to_wcs_ptr(obs_module_text(key), 0, &text);
		window = (HWND)obs_frontend_get_main_window_handle();
	} __except (oci_diagnostics_crashed(GetExceptionInformation())) {
	}
	if (title && text)
		MessageBoxW(window, text, title, MB_OK | MB_ICONWARNING);
	bfree(title);
	bfree(text);
}

static void append_problem(struct dstr *out, uint32_t problems, uint32_t problem, const char *text)
{
	if (!(problems & problem))
		return;
	if (!dstr_is_empty(out))
		dstr_cat(out, "; ");
	dstr_cat(out, text);
}

/* Where the time comes from, as a warning unless it's only the public
 * services, so that a computer on an organization's time server shows up as
 * one in its log. It isn't a problem in itself, so there's no dialog. */
static void log_sources(const struct oci_timesync_state *state)
{
	const uint32_t sources = oci_timesync_sources(state);
	char names[OCI_TIMESYNC_SOURCE_NAMES_SIZE];
	char *type = NULL;
	char *servers = NULL;

	oci_timesync_source_names(sources, names);
	if (sources == OCI_TIMESYNC_SOURCE_THIRD_PARTY) {
		obs_log(LOG_INFO, "time source: %s (another time client steers the clock, so its servers aren't known)",
			names);
		return;
	}

	os_wcs_to_utf8_ptr(state->type, 0, &type);
	os_wcs_to_utf8_ptr(state->ntp_server, 0, &servers);
	if (oci_timesync_sources_public(sources))
		obs_log(LOG_INFO, "time source: %s (Windows Time's Type %s, NtpServer \"%s\")", names, type, servers);
	else
		obs_log(LOG_WARNING,
			"time source not recognized (only Microsoft, Cloudflare, the NTP Pool and NIST are), so its "
			"accuracy is up to whoever runs it, such as an organization: %s (Windows Time's Type %s, "
			"NtpServer \"%s\")",
			names, type, servers);
	bfree(type);
	bfree(servers);
}

static void check(void)
{
	struct oci_timesync_state state;
	const bool complete = oci_timesync_read(&state);
	const uint32_t problems = oci_timesync_problems(&state);
	const enum oci_timesync_advice advice = oci_timesync_advice(&state);
	char sources[16] = "unknown";
	char offset[32] = "unknown";
	struct dstr why = {0};

	append_problem(&why, problems, OCI_TIMESYNC_NOT_STEERED, "nothing is steering the clock");
	append_problem(&why, problems, OCI_TIMESYNC_NOT_AUTOMATIC, "Windows Time doesn't start with Windows");
	append_problem(&why, problems, OCI_TIMESYNC_TRIGGERED, "Windows Time stops itself between syncs");
	append_problem(&why, problems, OCI_TIMESYNC_POLL_TOO_LONG, "Windows Time polls too rarely");
	if (state.ntp_sources != OCI_TIMESYNC_UNKNOWN)
		snprintf(sources, sizeof(sources), "%" PRId32, state.ntp_sources);
	if (state.offset_us != OCI_TIMESYNC_UNKNOWN)
		snprintf(offset, sizeof(offset), "%.1f ms", (double)state.offset_us / 1000.0);

	obs_log(problems ? LOG_WARNING : LOG_INFO,
		"clock %s%s (steered %d, Windows Time running %d, automatic %d, triggered %d, polls every %" PRIu32
		" s, at most %u allowed, set by Group Policy %d; Windows Time's NTP sources %s, offset %s; advice %s%s)",
		problems ? "not disciplined: " : "disciplined", problems ? why.array : "", state.steered,
		state.w32time_running, state.w32time_automatic, state.w32time_triggered, state.poll_s,
		OCI_TIMESYNC_MAX_POLL_S, state.policy_managed, sources, offset, oci_timesync_advice_name(advice),
		complete ? "" : "; some settings couldn't be read");
	/* The readings go to the diagnostics as the clock's context and tags,
	 * where the time comes from only as the public services' names; the
	 * problems as a warning. Not the source's log line, which names
	 * NtpServer as it is. */
	oci_diagnostics_clock(&state, complete);
	if (problems) {
		dstr_insert(&why, 0, "clock not disciplined: ");
		oci_diagnostics_warning(why.array);
	}
	dstr_free(&why);
	log_sources(&state);

	if (problems)
		obs_queue_task(OBS_TASK_UI, show_dialog, (void *)message(advice), false);
}

/* A task on the check's thread, so an entry point. */
static void check_task(void *param)
{
	UNUSED_PARAMETER(param);

	__try {
		check();
	} __except (oci_diagnostics_crashed(GetExceptionInformation())) {
	}
}

void oci_timesync_warn(void)
{
	if (!queue)
		queue = os_task_queue_create();
	/* Without a thread, here, holding up OBS's window. */
	if (!queue || !os_task_queue_queue_task(queue, check_task, NULL))
		check_task(NULL);
}

void oci_timesync_warn_stop(void)
{
	/* Runs what's queued, then ends its thread. */
	os_task_queue_destroy(queue);
	queue = NULL;
}
