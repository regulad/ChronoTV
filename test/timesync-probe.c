// SPDX-License-Identifier: AGPL-3.0-or-later

/* Prints what the clock check reads on this computer, and its verdict: what
 * the plugin would say about it. Exits 0 when every reading succeeded,
 * whatever the verdict. */

#include "timesync.h"

#include <inttypes.h>
#include <stdio.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

int main(void)
{
	struct chronotv_timesync_state state;
	const ULONGLONG started = GetTickCount64();
	const bool ok = chronotv_timesync_read(&state);
	const ULONGLONG took = GetTickCount64() - started;
	const uint32_t problems = chronotv_timesync_problems(&state);
	const uint32_t sources = chronotv_timesync_sources(&state);
	char names[CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE];

	printf("read:              %s, in %llu ms\n", ok ? "complete" : "incomplete", took);
	printf("steered:           %d\n", state.steered);
	printf("w32time running:   %d\n", state.w32time_running);
	printf("w32time automatic: %d\n", state.w32time_automatic);
	printf("w32time triggered: %d\n", state.w32time_triggered);
	printf("poll:              %" PRIu32 " s\n", state.poll_s);
	printf("policy managed:    %d\n", state.policy_managed);
	printf("problems:          0x%" PRIx32 "%s\n", problems, problems ? "" : " (disciplined)");
	printf("advice:            %s\n", chronotv_timesync_advice_name(chronotv_timesync_advice(&state)));
	printf("NTP sources:       %" PRId32 "%s\n", state.ntp_sources,
	       state.ntp_sources == CHRONOTV_TIMESYNC_UNKNOWN ? " (unknown)" : "");
	printf("offset:            %" PRId64 " us%s\n", state.offset_us,
	       state.offset_us == CHRONOTV_TIMESYNC_UNKNOWN ? " (unknown)" : "");
	printf("round trip:        %" PRId64 " us%s\n", state.roundtrip_us,
	       state.roundtrip_us == CHRONOTV_TIMESYNC_UNKNOWN ? " (unknown)" : "");
	printf("Type:              %ls\n", state.type);
	printf("NtpServer:         %ls\n", state.ntp_server);
	printf("sources:           %s%s\n", chronotv_timesync_source_names(sources, names),
	       chronotv_timesync_sources_public(sources) ? " (public)" : "");

	/* What the status bar would show at 60 fps (its figures in UTF-8), and
	 * how long its once-a-second reading takes with the counters open. */
	static const char *const levels[] = {"unknown", "good", "fair", "bad", "info"};
	char figures[CHRONOTV_TIMESYNC_FIGURES_SIZE];
	struct chronotv_timesync_counters *counters = chronotv_timesync_counters_open();
	struct chronotv_timesync_state again;
	LARGE_INTEGER frequency, before, after;

	chronotv_timesync_figures(&state, figures);
	printf("status bar:        %s (%s at 60 fps)\n", figures[0] ? figures : "(no figures)",
	       levels[chronotv_timesync_level(&state, 60, 1)]);
	QueryPerformanceFrequency(&frequency);
	QueryPerformanceCounter(&before);
	chronotv_timesync_read_settings(&again);
	if (counters)
		chronotv_timesync_counters_read(counters, &again);
	QueryPerformanceCounter(&after);
	printf("status reading:    %.2f ms, counters %s\n",
	       (double)(after.QuadPart - before.QuadPart) * 1000.0 / (double)frequency.QuadPart,
	       counters ? "open" : "unavailable");
	chronotv_timesync_counters_close(counters);
	return ok ? 0 : 1;
}
