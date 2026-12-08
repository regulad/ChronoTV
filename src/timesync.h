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

/* A counter of Windows Time's that couldn't be read. */
#define OCI_TIMESYNC_UNKNOWN (-1)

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
	/* Windows Time's own view, from the performance counters it publishes
	 * while it runs, for the logs, the diagnostics and the status bar;
	 * OCI_TIMESYNC_UNKNOWN where they can't be read. None is part of the
	 * check, nor tells a Windows Time that started a minute ago from one that
	 * can't reach its server (Windows Sandbox, 2026-12-06).
	 *
	 * NTP Client Time Source Count, which Microsoft Learn calls the time
	 * servers "responding to this client's requests": with NTP blocked, it
	 * read 1, and after a restart on a working network, 0 until the clock
	 * was steered. */
	int32_t ntp_sources;
	/* Computed Time Offset: how far it reckons the clock is from its time
	 * source, in microseconds, without a sign. 0 until it first syncs. */
	int64_t offset_us;
	/* NTP Roundtrip Delay: how long its last request to its time server took
	 * to be answered, in microseconds. An uneven path can put the offset off
	 * by up to half of it (Microsoft Learn, "Time accuracy improvements for
	 * Windows Server 2016," Network considerations). Not in the diagnostics. */
	int64_t roundtrip_us;
};

/* Why a computer fails the check, as bits. */
enum oci_timesync_problem {
	OCI_TIMESYNC_NOT_STEERED = 1u << 0,
	OCI_TIMESYNC_NOT_AUTOMATIC = 1u << 1,
	OCI_TIMESYNC_TRIGGERED = 1u << 2,
	OCI_TIMESYNC_POLL_TOO_LONG = 1u << 3,
};

/* What the computer needs, which the plugin's warning says where it fails
 * the check. */
enum oci_timesync_advice {
	/* It passes. */
	OCI_TIMESYNC_ADVICE_NONE,
	/* Windows Time's settings: the installer's Repair fixes them. */
	OCI_TIMESYNC_ADVICE_REPAIR,
	/* Windows Time's settings, which Group Policy sets: IT fixes them. */
	OCI_TIMESYNC_ADVICE_MANAGED,
	/* The settings pass and Windows Time runs, but it hasn't synced yet,
	 * so Repair would change nothing. It steered the clock 19 s to about
	 * 90 s after it started on a working network. If it can't look its
	 * server up, it tries again 15 minutes later
	 * (ResolvePeerBackoffMinutes), unless the network changes first; and a
	 * network that blocks NTP keeps it from ever syncing. */
	OCI_TIMESYNC_ADVICE_NOT_SYNCED,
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
 * peers). Windows Time's counters don't count: it publishes them only while
 * it runs. */
bool oci_timesync_read(struct oci_timesync_state *state);

/* oci_timesync_read() but for Windows Time's counters, which it leaves
 * OCI_TIMESYNC_UNKNOWN: the settings and whether the clock is steered, which
 * take a few milliseconds to read, for a caller that keeps the counters open
 * (below). */
bool oci_timesync_read_settings(struct oci_timesync_state *state);

/* Windows Time's counters, kept open to be read again and again: adding them
 * to a query takes 200 to 500 ms the first time in a process. */
struct oci_timesync_counters;

/* NULL if none of them could be added, as while Windows Time isn't running. */
struct oci_timesync_counters *oci_timesync_counters_open(void);

/* Reads them into state's ntp_sources, offset_us and roundtrip_us, leaving
 * each that has no value as it was. False if nothing could be collected. */
bool oci_timesync_counters_read(struct oci_timesync_counters *counters, struct oci_timesync_state *state);

/* Takes NULL. */
void oci_timesync_counters_close(struct oci_timesync_counters *counters);

/* How the status bar colors the clock (AGENTS.md, "The status bar"). */
enum oci_timesync_level {
	/* Gray: nothing to judge it by, such as Windows Time's figures where
	 * another time client keeps the clock. */
	OCI_TIMESYNC_LEVEL_UNKNOWN,
	/* Green: within half a frame, so that two computers that both are agree
	 * within one. */
	OCI_TIMESYNC_LEVEL_GOOD,
	/* Yellow: within a frame. */
	OCI_TIMESYNC_LEVEL_FAIR,
	/* Red: a frame or more off, or the clock fails the check. */
	OCI_TIMESYNC_LEVEL_BAD,
};

/* The level of a clock offset_us off, give or take half of roundtrip_us,
 * against a frame of the video at fps_num / fps_den frames a second:
 * OCI_TIMESYNC_LEVEL_BAD whenever the clock fails the check, and
 * OCI_TIMESYNC_LEVEL_UNKNOWN where the check passes but a figure or the
 * frame rate is unknown. */
enum oci_timesync_level oci_timesync_level(const struct oci_timesync_state *state, uint32_t fps_num, uint32_t fps_den);

/* Room for oci_timesync_figures()'s longest result. */
#define OCI_TIMESYNC_FIGURES_SIZE 64

/* The offset and half the round trip as the status bar shows them, in UTF-8:
 * "1234.0us +/- 8.2ms", with a mu for the u and a plus-minus sign for the
 * +/-: the offset in microseconds, and half the round trip in milliseconds,
 * the unit a round trip is measured in, as Parker asked (2026-12-08). False,
 * and buffer empty, where either is unknown. */
bool oci_timesync_figures(const struct oci_timesync_state *state, char buffer[OCI_TIMESYNC_FIGURES_SIZE]);

/* 0 if the clock is disciplined, else the problems. A clock something other
 * than w32time steers, with w32time stopped, passes: that client's settings
 * aren't ours to judge. */
uint32_t oci_timesync_problems(const struct oci_timesync_state *state);

/* What the computer needs, by its problems and whether Windows Time runs. */
enum oci_timesync_advice oci_timesync_advice(const struct oci_timesync_state *state);

/* The advice's name: "none", "repair", "managed" or "not-synced". */
const char *oci_timesync_advice_name(enum oci_timesync_advice advice);

/* Where w32time takes the time from (enum oci_timesync_source), from its
 * configuration: no documented API reports the peer it's using now. 0 if
 * it has none, under Type NoSync or with an empty NtpServer. */
uint32_t oci_timesync_sources(const struct oci_timesync_state *state);

/* Whether every source is one of OCI_TIMESYNC_SOURCES_PUBLIC, and there's at
 * least one. */
bool oci_timesync_sources_public(uint32_t sources);

/* The time server ApplyClock gives Windows Time (AGENTS.md, "Keeping the
 * clock accurate"): Cloudflare's, as a client (0x8) polled every
 * SpecialPollInterval (0x1), with the flags of Windows' own default. */
#define OCI_TIMESYNC_SERVER L"time.cloudflare.com,0x9"

/* Whether ApplyClock gives Windows Time OCI_TIMESYNC_SERVER: where it takes
 * the time from NtpServer alone (Type NTP), and NtpServer names only public
 * services, or nothing. An organization's server stays, and so does the
 * domain hierarchy. */
bool oci_timesync_server_replaceable(const struct oci_timesync_state *state);

/* Whether setup offers OCI_TIMESYNC_SERVER where ApplyClock changes nothing:
 * the clock passes the check, Windows Time keeps it, Group Policy doesn't
 * set it, and NtpServer is replaceable but isn't Cloudflare's alone, as
 * after an upgrade from a version that left Windows' own server. */
bool oci_timesync_server_offered(const struct oci_timesync_state *state);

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
