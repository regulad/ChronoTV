// SPDX-License-Identifier: AGPL-3.0-or-later

/* Whether this computer keeps its clock disciplined well enough for the
 * stamps (AGENTS.md, "Keeping the clock accurate"). The plugin checks it when
 * OBS starts, and the installer's custom actions check it before offering to
 * fix it, with this same code. Reading needs no privileges. */

#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <wchar.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The longest interval between polls that still counts as disciplined:
 * 2^10 s, MaxPollInterval 10. Windows' standalone default polls once a week
 * (SpecialPollInterval 604800); Microsoft's high-accuracy profile polls
 * every 64 s. */
#define OCI_TIMESYNC_MAX_POLL_S 1024u

/* Room for Parameters' NtpServer, in characters. */
#define OCI_TIMESYNC_NTP_SERVER_MAX 1024

struct oci_timesync_state {
	/* GetSystemTimeAdjustmentPrecise: a time client, w32time or another, is
	 * slewing the clock right now. */
	bool steered;
	bool w32time_running;
	/* Starts with Windows (SERVICE_AUTO_START). */
	bool w32time_automatic;
	/* Has start triggers: it starts when asked and stops itself again, as a
	 * standalone Windows ships it. */
	bool w32time_triggered;
	/* The longest w32time waits between polls, in seconds: SpecialPollInterval
	 * for peers flagged 0x1 under Type NTP or AllSync, 2^MaxPollInterval
	 * otherwise, UINT32_MAX for Type NoSync. */
	uint32_t poll_s;
	/* Group Policy sets Windows Time's settings, under
	 * HKLM\SOFTWARE\Policies\Microsoft\W32Time. */
	bool policy_managed;
	/* Parameters' Type (NTP, NT5DS, AllSync or NoSync) and NtpServer, as
	 * configured; empty if absent. */
	wchar_t type[16];
	wchar_t ntp_server[OCI_TIMESYNC_NTP_SERVER_MAX];
};

/* Why a computer fails the check, as bits. */
enum oci_timesync_problem {
	OCI_TIMESYNC_NOT_STEERED = 1u << 0,
	OCI_TIMESYNC_NOT_AUTOMATIC = 1u << 1,
	OCI_TIMESYNC_TRIGGERED = 1u << 2,
	OCI_TIMESYNC_POLL_TOO_LONG = 1u << 3,
};

/* Where the time comes from, as bits: one for each kind of server among
 * w32time's peers. */
enum oci_timesync_source {
	OCI_TIMESYNC_SOURCE_MICROSOFT = 1u << 0,  /* time.windows.com */
	OCI_TIMESYNC_SOURCE_CLOUDFLARE = 1u << 1, /* time.cloudflare.com */
	OCI_TIMESYNC_SOURCE_NTP_POOL = 1u << 2,   /* pool.ntp.org and its zones */
	OCI_TIMESYNC_SOURCE_NIST = 1u << 3,       /* time.nist.gov and NIST's time-* servers */
	/* The domain hierarchy, under Type NT5DS or AllSync: the organization's
	 * domain controllers. */
	OCI_TIMESYNC_SOURCE_DOMAIN = 1u << 4,
	/* Any other peer: an organization's server, a public one not above, or
	 * any server given by its address. */
	OCI_TIMESYNC_SOURCE_OTHER = 1u << 5,
	/* Another time client steers the clock, with w32time stopped; its
	 * servers aren't known. */
	OCI_TIMESYNC_SOURCE_THIRD_PARTY = 1u << 6,
};

/* The public time services the stamps are known to agree on (AGENTS.md,
 * "Keeping the clock accurate"). */
#define OCI_TIMESYNC_SOURCES_PUBLIC                                                                  \
	(OCI_TIMESYNC_SOURCE_MICROSOFT | OCI_TIMESYNC_SOURCE_CLOUDFLARE | OCI_TIMESYNC_SOURCE_NTP_POOL | \
	 OCI_TIMESYNC_SOURCE_NIST)

/* Room for oci_timesync_source_names()'s longest result. */
#define OCI_TIMESYNC_SOURCE_NAMES_SIZE 64

/* Reads the state. Returns false if a reading failed; what couldn't be read
 * is left at its worst (not steered, not running, polling never, no
 * peers). */
bool oci_timesync_read(struct oci_timesync_state *state);

/* 0 if the clock is disciplined, else the problems. A clock something other
 * than w32time steers, with w32time stopped, passes: that client's settings
 * aren't ours to judge. */
uint32_t oci_timesync_problems(const struct oci_timesync_state *state);

/* Where w32time takes the time from (enum oci_timesync_source), from its
 * configuration: no documented API reports the peer it's using now. 0 if
 * it has none, under Type NoSync or with an empty NtpServer. */
uint32_t oci_timesync_sources(const struct oci_timesync_state *state);

/* Whether every source is one of OCI_TIMESYNC_SOURCES_PUBLIC, and there's at
 * least one. */
bool oci_timesync_sources_public(uint32_t sources);

/* The sources' names, joined by "+" in the order of enum
 * oci_timesync_source ("microsoft", "cloudflare", "ntp-pool", "nist",
 * "domain", "other", "third-party"), or "none". Returns buffer. */
const char *oci_timesync_source_names(uint32_t sources, char buffer[OCI_TIMESYNC_SOURCE_NAMES_SIZE]);

/* NtpServer as diagnostics may report it: each public service's peer by
 * name, lowercase, with its flags; "other" in place of every other peer, so
 * that an organization's server never leaves the computer. Peers are
 * separated by spaces. False if they didn't all fit in size, with the ones
 * that did. */
bool oci_timesync_ntp_server_redacted(const wchar_t *ntp_server, char *buffer, size_t size);

#ifdef __cplusplus
}
#endif
