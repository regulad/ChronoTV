// SPDX-License-Identifier: AGPL-3.0-or-later

/* The clock in OBS's status bar (AGENTS.md, "The status bar"): read every
 * second on a thread of its own, and shown on the UI thread by
 * status-bar.cpp. The check's thread (timesync-warning.c) can't take it: it
 * waits on Windows Time for up to 10 s at a time while OBS starts. */

#include "clock-status.h"
#include "diagnostics.h"
#include "status-bar.h"
#include "timesync-warning.h"
#include "timesync.h"

#include <errno.h>

#include <obs-module.h>
#include <plugin-support.h>
#include <util/bmem.h>
#include <util/platform.h>
#include <util/threading.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

/* How often the clock is read. Windows Time updates its offset between its
 * samples, as it slews the clock (Microsoft Learn, "Time accuracy
 * improvements for Windows Server 2016," Monitoring). */
#define PERIOD_MS 1000

static pthread_t thread;
static bool running;
static os_event_t *stop;

/* A reading, from the thread to the UI thread. */
struct reading {
	enum chronotv_timesync_level level;
	enum chronotv_timesync_advice advice;
	/* Another time client keeps the clock, with Windows Time stopped. */
	bool third_party;
	bool has_figures;
	char figures[CHRONOTV_TIMESYNC_FIGURES_SIZE];
};

/* The words shown in place of the figures, and their tooltip: the check's
 * own warning where it fails, which says what to do (data/locale). */
static void words(const struct reading *r, const char **text, const char **tooltip)
{
	if (r->advice == CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED) {
		*text = obs_module_text("ClockStatus.Pending");
		*tooltip = obs_module_text(chronotv_timesync_warning_key(r->advice));
	} else if (r->advice != CHRONOTV_TIMESYNC_ADVICE_NONE) {
		*text = obs_module_text("ClockStatus.NotDisciplined");
		*tooltip = obs_module_text(chronotv_timesync_warning_key(r->advice));
	} else if (r->third_party) {
		*text = obs_module_text("ClockStatus.Aux");
		*tooltip = obs_module_text("ClockStatus.AuxTooltip");
	} else {
		*text = obs_module_text("ClockStatus.Unknown");
		*tooltip = obs_module_text("ClockStatus.UnknownTooltip");
	}
}

static void show_reading(const struct reading *r)
{
	const char *text;
	const char *tooltip;

	/* Figures only for a clock that passes the check: Windows Time's offset
	 * reads 0 until it first syncs. */
	if (r->advice == CHRONOTV_TIMESYNC_ADVICE_NONE && r->has_figures) {
		text = r->figures;
		tooltip = obs_module_text("ClockStatus.Tooltip");
	} else {
		words(r, &text, &tooltip);
	}
	chronotv_status_bar_set(r->level, text, tooltip);
}

/* A task on OBS's UI thread, so an entry point. */
static void show(void *param)
{
	__try {
		show_reading(param);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	bfree(param);
}

/* One reading, queued to the UI thread. The counters are kept open between
 * readings, and opened again whenever Windows Time has been stopped or has
 * none to give. */
static void read_clock(struct chronotv_timesync_counters **counters)
{
	struct reading *r = bzalloc(sizeof(*r));
	struct chronotv_timesync_state state;
	struct obs_video_info ovi = {0};

	chronotv_timesync_read_settings(&state);
	/* Windows Time publishes its counters only while it runs (AGENTS.md,
	 * "Keeping the clock accurate"). */
	if (!state.w32time_running) {
		chronotv_timesync_counters_close(*counters);
		*counters = NULL;
	} else {
		if (!*counters)
			*counters = chronotv_timesync_counters_open();
		if (*counters && (!chronotv_timesync_counters_read(*counters, &state) || state.offset_us < 0)) {
			chronotv_timesync_counters_close(*counters);
			*counters = NULL;
		}
	}
	/* The frame the levels are measured against: the video OBS renders. */
	if (!obs_get_video_info(&ovi))
		ovi.fps_num = ovi.fps_den = 0;

	r->level = chronotv_timesync_level(&state, ovi.fps_num, ovi.fps_den);
	r->advice = chronotv_timesync_advice(&state);
	r->third_party = chronotv_timesync_sources(&state) == CHRONOTV_TIMESYNC_SOURCE_THIRD_PARTY;
	r->has_figures = chronotv_timesync_figures(&state, r->figures);
	obs_queue_task(OBS_TASK_UI, show, r, false);
}

/* The thread: a reading at once, then one every PERIOD_MS until stopped. */
static void *run(void *param)
{
	struct chronotv_timesync_counters *counters = NULL;

	UNUSED_PARAMETER(param);
	os_set_thread_name("chronotv: clock status");
	do {
		__try {
			read_clock(&counters);
		} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
		}
	} while (os_event_timedwait(stop, PERIOD_MS) == ETIMEDOUT);
	chronotv_timesync_counters_close(counters);
	return NULL;
}

void chronotv_clock_status_start(void)
{
	if (running || !chronotv_status_bar_create())
		return;
	if (!stop && os_event_init(&stop, OS_EVENT_TYPE_MANUAL) != 0) {
		stop = NULL;
		return;
	}
	os_event_reset(stop);
	running = pthread_create(&thread, NULL, run, NULL) == 0;
	if (!running)
		obs_log(LOG_WARNING, "couldn't start the status bar's clock");
}

void chronotv_clock_status_stop(void)
{
	if (running) {
		os_event_signal(stop);
		pthread_join(thread, NULL);
		running = false;
	}
	os_event_destroy(stop);
	stop = NULL;
	/* What's still queued for the UI thread finds no label, and does
	 * nothing. */
	chronotv_status_bar_destroy();
}
