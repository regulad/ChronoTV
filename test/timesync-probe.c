// SPDX-License-Identifier: AGPL-3.0-or-later

/* Prints what the clock check reads on this computer, and its verdict: what
 * the plugin would say about it. Exits 0 when every reading succeeded,
 * whatever the verdict. */

#include "timesync.h"

#include <inttypes.h>
#include <stdio.h>

int main(void)
{
	struct oci_timesync_state state;
	const bool ok = oci_timesync_read(&state);
	const uint32_t problems = oci_timesync_problems(&state);
	const uint32_t sources = oci_timesync_sources(&state);
	char names[OCI_TIMESYNC_SOURCE_NAMES_SIZE];

	printf("read:              %s\n", ok ? "complete" : "incomplete");
	printf("steered:           %d\n", state.steered);
	printf("w32time running:   %d\n", state.w32time_running);
	printf("w32time automatic: %d\n", state.w32time_automatic);
	printf("w32time triggered: %d\n", state.w32time_triggered);
	printf("poll:              %" PRIu32 " s\n", state.poll_s);
	printf("policy managed:    %d\n", state.policy_managed);
	printf("problems:          0x%" PRIx32 "%s\n", problems, problems ? "" : " (disciplined)");
	printf("Type:              %ls\n", state.type);
	printf("NtpServer:         %ls\n", state.ntp_server);
	printf("sources:           %s%s\n", oci_timesync_source_names(sources, names),
	       oci_timesync_sources_public(sources) ? " (public)" : "");
	return ok ? 0 : 1;
}
