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
	struct oci_timesync_state state;
	const ULONGLONG started = GetTickCount64();
	const bool ok = oci_timesync_read(&state);
	const ULONGLONG took = GetTickCount64() - started;
	const uint32_t problems = oci_timesync_problems(&state);
	const uint32_t sources = oci_timesync_sources(&state);
	char names[OCI_TIMESYNC_SOURCE_NAMES_SIZE];

	printf("read:              %s, in %llu ms\n", ok ? "complete" : "incomplete", took);
	printf("steered:           %d\n", state.steered);
	printf("w32time running:   %d\n", state.w32time_running);
	printf("w32time automatic: %d\n", state.w32time_automatic);
	printf("w32time triggered: %d\n", state.w32time_triggered);
	printf("poll:              %" PRIu32 " s\n", state.poll_s);
	printf("policy managed:    %d\n", state.policy_managed);
	printf("problems:          0x%" PRIx32 "%s\n", problems, problems ? "" : " (disciplined)");
	printf("advice:            %s\n", oci_timesync_advice_name(oci_timesync_advice(&state)));
	printf("NTP sources:       %" PRId32 "%s\n", state.ntp_sources,
	       state.ntp_sources == OCI_TIMESYNC_UNKNOWN ? " (unknown)" : "");
	printf("offset:            %" PRId64 " us%s\n", state.offset_us,
	       state.offset_us == OCI_TIMESYNC_UNKNOWN ? " (unknown)" : "");
	printf("Type:              %ls\n", state.type);
	printf("NtpServer:         %ls\n", state.ntp_server);
	printf("sources:           %s%s\n", oci_timesync_source_names(sources, names),
	       oci_timesync_sources_public(sources) ? " (public)" : "");
	return ok ? 0 : 1;
}
