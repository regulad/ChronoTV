// SPDX-License-Identifier: AGPL-3.0-or-later

/* The plugin's half of keeping the clock accurate (AGENTS.md, "Keeping the
 * clock accurate"): the installer fixes Windows Time's settings, with the
 * one elevation it already has, and the plugin only reads them and warns. */

#include "timesync-warning.h"
#include "diagnostics.h"
#include "dialog.h"
#include "timesync.h"

#include <inttypes.h>
#include <stdio.h>

#include <obs-module.h>
#include <plugin-support.h>
#include <util/dstr.h>
#include <util/platform.h>
#include <util/task.h>
#include <util/threading.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

/* Where Windows Time runs with the right settings but nothing steers the
 * clock yet, the check looks again this often, for this long after OBS has
 * loaded, before it warns. Windows Time steered the clock about 90 s after a
 * restart (Windows Sandbox, 2026-12-06), and an operator's OBS checked 19 s
 * and 39 s after Windows Time started, too soon (2026-12-07). */
#define RETRY_S 10
#define PATIENCE_S 180

/* The check's thread, OBS's own task queue, from the first reading until the
 * plugin unloads, which waits for it. */
static os_task_queue_t *queue;
/* Wakes the check while it waits for Windows Time: for a stream's reading,
 * or to stop. */
static os_event_t *wake;
static volatile bool stopping;
/* os_gettime_ns() when OBS had loaded. */
static uint64_t loaded_ns;
/* The check's thread's: it has logged that it waits. */
static bool waiting;

struct reading {
	struct chronotv_timesync_state state;
	bool complete;
	uint32_t problems;
	enum chronotv_timesync_advice advice;
};

static void take_reading(struct reading *r)
{
	r->complete = chronotv_timesync_read(&r->state);
	r->problems = chronotv_timesync_problems(&r->state);
	r->advice = chronotv_timesync_advice(&r->state);
}

const char *chronotv_timesync_warning_key(enum chronotv_timesync_advice advice)
{
	switch (advice) {
	case CHRONOTV_TIMESYNC_ADVICE_MANAGED:
		return "ClockWarning.Managed";
	case CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED:
		return "ClockWarning.NotSynced";
	default:
		return "ClockWarning.Repair";
	}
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
static void log_sources(const struct chronotv_timesync_state *state)
{
	const uint32_t sources = chronotv_timesync_sources(state);
	char names[CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE];
	char *type = NULL;
	char *servers = NULL;

	chronotv_timesync_source_names(sources, names);
	if (sources == CHRONOTV_TIMESYNC_SOURCE_THIRD_PARTY) {
		obs_log(LOG_INFO, "time source: %s (another time client steers the clock, so its servers aren't known)",
			names);
		return;
	}

	os_wcs_to_utf8_ptr(state->type, 0, &type);
	os_wcs_to_utf8_ptr(state->ntp_server, 0, &servers);
	if (chronotv_timesync_sources_public(sources))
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

/* A line in OBS's log: what the reading says, then when it was read and
 * what it read. */
static void log_reading(int level, const char *verdict, const char *when, const struct reading *r)
{
	const struct chronotv_timesync_state *state = &r->state;
	char sources[16] = "unknown";
	char offset[32] = "unknown";
	char roundtrip[32] = "unknown";

	if (state->ntp_sources != CHRONOTV_TIMESYNC_UNKNOWN)
		snprintf(sources, sizeof(sources), "%" PRId32, state->ntp_sources);
	if (state->offset_us != CHRONOTV_TIMESYNC_UNKNOWN)
		snprintf(offset, sizeof(offset), "%.1f ms", (double)state->offset_us / 1000.0);
	if (state->roundtrip_us != CHRONOTV_TIMESYNC_UNKNOWN)
		snprintf(roundtrip, sizeof(roundtrip), "%.1f ms", (double)state->roundtrip_us / 1000.0);

	obs_log(level,
		"clock %s (%s; steered %d, Windows Time running %d, automatic %d, triggered %d, polls every %" PRIu32
		" s, at most %u allowed, set by Group Policy %d; Windows Time's NTP sources %s, offset %s, round trip "
		"%s; advice %s%s)",
		verdict, when, state->steered, state->w32time_running, state->w32time_automatic,
		state->w32time_triggered, state->poll_s, CHRONOTV_TIMESYNC_MAX_POLL_S, state->policy_managed, sources,
		offset, roundtrip, chronotv_timesync_advice_name(r->advice),
		r->complete ? "" : "; some settings couldn't be read");
}

/* A reading to OBS's log and the diagnostics: the clock's context and tags,
 * which every later event and transaction carries, and the problems as a
 * warning. */
static void report(const struct reading *r, const char *when)
{
	struct dstr why = {0};
	struct dstr verdict = {0};

	append_problem(&why, r->problems, CHRONOTV_TIMESYNC_NOT_STEERED, "nothing is steering the clock");
	append_problem(&why, r->problems, CHRONOTV_TIMESYNC_NOT_AUTOMATIC, "Windows Time doesn't start with Windows");
	append_problem(&why, r->problems, CHRONOTV_TIMESYNC_TRIGGERED, "Windows Time stops itself between syncs");
	append_problem(&why, r->problems, CHRONOTV_TIMESYNC_POLL_TOO_LONG, "Windows Time polls too rarely");
	if (r->problems)
		dstr_printf(&verdict, "not disciplined: %s", why.array ? why.array : "");
	else
		dstr_copy(&verdict, "disciplined");
	log_reading(r->problems ? LOG_WARNING : LOG_INFO, verdict.array, when, r);
	/* Where the time comes from goes as the public services' names only,
	 * not as log_sources() logs it, with NtpServer as it is. */
	chronotv_diagnostics_clock(&r->state, r->complete);
	if (r->problems) {
		dstr_insert(&verdict, 0, "clock ");
		chronotv_diagnostics_warning(verdict.array);
	}
	dstr_free(&verdict);
	dstr_free(&why);
}

static void check_task(void *param);

/* The check once OBS has loaded. Where Windows Time runs with the right
 * settings but nothing steers the clock yet, it waits for Windows Time on its
 * own thread, queuing itself again after each look, so that a stream's
 * reading needn't wait for it. Run inline, without that thread, it doesn't
 * wait. */
static void check(void)
{
	const bool may_wait = queue && os_task_queue_inside(queue);
	struct reading r;
	char when[48] = "when OBS loaded";

	if (os_atomic_load_bool(&stopping))
		return;
	take_reading(&r);

	const uint64_t waited_s = (os_gettime_ns() - loaded_ns) / 1000000000;

	if (may_wait && r.advice == CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED && waited_s < PATIENCE_S) {
		if (!waiting) {
			char verdict[96];

			waiting = true;
			snprintf(verdict, sizeof(verdict),
				 "not steered yet, so looking again every %d s, for up to %d s, before warning",
				 RETRY_S, PATIENCE_S);
			log_reading(LOG_INFO, verdict, when, &r);
		}
		os_event_timedwait(wake, RETRY_S * 1000);
		if (os_atomic_load_bool(&stopping) || os_task_queue_queue_task(queue, check_task, NULL))
			return;
	}
	if (waiting)
		snprintf(when, sizeof(when), "%" PRIu64 " s after OBS loaded", waited_s);
	report(&r, when);
	log_sources(&r.state);

	if (r.problems)
		chronotv_dialog_warn(chronotv_timesync_warning_key(r.advice), NULL);
}

/* A task on the check's thread, so an entry point. */
static void check_task(void *param)
{
	UNUSED_PARAMETER(param);

	__try {
		check();
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}

/* A stream's reading, for the log and the diagnostics, without a dialog. */
static void check_stream(void)
{
	struct reading r;

	if (os_atomic_load_bool(&stopping))
		return;
	take_reading(&r);
	report(&r, "as the stream starts");
}

/* A task on the check's thread, so an entry point. */
static void stream_task(void *param)
{
	UNUSED_PARAMETER(param);

	__try {
		check_stream();
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}

/* The check's thread, and what wakes it, once. */
static bool start(void)
{
	if (queue)
		return true;
	if (!wake && os_event_init(&wake, OS_EVENT_TYPE_AUTO) != 0) {
		wake = NULL;
		return false;
	}
	queue = os_task_queue_create();
	return queue != NULL;
}

void chronotv_timesync_warn(void)
{
	loaded_ns = os_gettime_ns();
	/* Without a thread, here, holding up OBS's window. */
	if (!start() || !os_task_queue_queue_task(queue, check_task, NULL))
		check_task(NULL);
}

void chronotv_timesync_stream_starting(void)
{
	/* Without a thread, the reading would hold up OBS's window, so there's
	 * none. */
	if (!start() || !os_task_queue_queue_task(queue, stream_task, NULL))
		return;
	/* Ahead of the check, if it's waiting for Windows Time. */
	os_event_signal(wake);
}

void chronotv_timesync_warn_stop(void)
{
	os_atomic_set_bool(&stopping, true);
	if (wake)
		os_event_signal(wake);
	/* Runs what's queued, which returns at once, then ends its thread. */
	os_task_queue_destroy(queue);
	queue = NULL;
	os_event_destroy(wake);
	wake = NULL;
}
