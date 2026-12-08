// SPDX-License-Identifier: AGPL-3.0-or-later

#include "timesync.h"

#ifndef _WIN32
#error "The check reads Windows Time's settings; ChronoTV supports only Windows (AGENTS.md, Scope)."
#endif

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <pdh.h>
#include <pdhmsg.h>

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wctype.h>

/* Group Policy's values take precedence over the service's own, value by
 * value (Microsoft Learn, "Windows Time service tools and settings"). */
static const wchar_t *const roots[] = {
	L"SOFTWARE\\Policies\\Microsoft\\W32Time",
	L"SYSTEM\\CurrentControlSet\\Services\\W32Time",
};

#define PARAMETERS L"Parameters"
#define CONFIG L"Config"
#define NTP_CLIENT L"TimeProviders\\NtpClient"

uint32_t chronotv_timesync_problems(const struct chronotv_timesync_state *state)
{
	uint32_t problems = 0;

	if (!state->steered)
		problems |= CHRONOTV_TIMESYNC_NOT_STEERED;
	else if (!state->w32time_running)
		return 0;
	if (!state->w32time_automatic)
		problems |= CHRONOTV_TIMESYNC_NOT_AUTOMATIC;
	if (state->w32time_triggered)
		problems |= CHRONOTV_TIMESYNC_TRIGGERED;
	if (state->poll_s > CHRONOTV_TIMESYNC_MAX_POLL_S)
		problems |= CHRONOTV_TIMESYNC_POLL_TOO_LONG;
	return problems;
}

enum chronotv_timesync_advice chronotv_timesync_advice(const struct chronotv_timesync_state *state)
{
	const uint32_t problems = chronotv_timesync_problems(state);

	if (problems == 0)
		return CHRONOTV_TIMESYNC_ADVICE_NONE;
	if (problems == CHRONOTV_TIMESYNC_NOT_STEERED && state->w32time_running)
		return CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED;
	return state->policy_managed ? CHRONOTV_TIMESYNC_ADVICE_MANAGED : CHRONOTV_TIMESYNC_ADVICE_REPAIR;
}

const char *chronotv_timesync_advice_name(enum chronotv_timesync_advice advice)
{
	switch (advice) {
	case CHRONOTV_TIMESYNC_ADVICE_NONE:
		return "none";
	case CHRONOTV_TIMESYNC_ADVICE_REPAIR:
		return "repair";
	case CHRONOTV_TIMESYNC_ADVICE_MANAGED:
		return "managed";
	case CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED:
		return "not-synced";
	}
	return "unknown";
}

struct peer {
	const wchar_t *host;
	size_t length;
	bool has_flags;
	unsigned long flags;
};

/* NtpServer lists peers separated by spaces, each a DNS name or an address,
 * optionally followed by ",flags" in hexadecimal (Microsoft Learn, "Windows
 * Time service tools and settings"). Takes the next one from *cursor; false
 * at the end. */
static bool next_peer(const wchar_t **cursor, struct peer *peer)
{
	const wchar_t *p = *cursor;

	while (iswspace(*p))
		p++;
	if (*p == L'\0')
		return false;
	peer->host = p;
	while (*p != L'\0' && *p != L',' && !iswspace(*p))
		p++;
	peer->length = (size_t)(p - peer->host);
	peer->has_flags = false;
	peer->flags = 0;
	if (*p == L',' && !iswspace(p[1])) {
		wchar_t *end;

		peer->flags = wcstoul(p + 1, &end, 16);
		peer->has_flags = end != p + 1;
		p = end;
	}
	while (*p != L'\0' && !iswspace(*p))
		p++;
	*cursor = p;
	return true;
}

static wchar_t ascii_lower(wchar_t c)
{
	return c >= L'A' && c <= L'Z' ? c - L'A' + L'a' : c;
}

/* Case folds ASCII only: _wcsnicmp folds by the current locale, which could
 * let a name outside ASCII pass for one of the services'. */
static bool ascii_equal(const wchar_t *a, const wchar_t *b, size_t length)
{
	for (size_t i = 0; i < length; i++)
		if (ascii_lower(a[i]) != b[i])
			return false;
	return true;
}

/* name is lowercase. */
static bool name_is(const wchar_t *host, size_t length, const wchar_t *name)
{
	return length == wcslen(name) && ascii_equal(host, name, length);
}

/* host is zone, or a name under it; zone is lowercase. */
static bool name_in(const wchar_t *host, size_t length, const wchar_t *zone)
{
	const size_t zone_length = wcslen(zone);

	if (length < zone_length || !ascii_equal(host + length - zone_length, zone, zone_length))
		return false;
	return length == zone_length || host[length - zone_length - 1] == L'.';
}

/* time.nist.gov, and the time-* servers NIST lists beside it
 * (https://tf.nist.gov/tf-cgi/servers.cgi, read 2026-12-04). Not the rest of
 * nist.gov: ut1-wwv.nist.gov "transmits UT1 rather than UTC(NIST)", and the
 * ntp-* servers answer only clients that hold a key. */
static bool name_is_nist_time(const wchar_t *host, size_t length)
{
	static const wchar_t suffix[] = L".nist.gov";
	const size_t suffix_length = sizeof(suffix) / sizeof(suffix[0]) - 1;
	size_t label;

	if (length <= suffix_length || !ascii_equal(host + length - suffix_length, suffix, suffix_length))
		return false;
	label = length - suffix_length;
	if (wmemchr(host, L'.', label) != NULL)
		return false;
	return label >= 4 && ascii_equal(host, L"time", 4) && (label == 4 || host[4] == L'-');
}

/* A fully qualified name may end with the root's dot. */
static size_t without_root(const wchar_t *host, size_t length)
{
	return length > 0 && host[length - 1] == L'.' ? length - 1 : length;
}

/* By name only: each service asks to be reached by name, and its addresses
 * can change. */
static uint32_t classify_peer(const wchar_t *host, size_t length)
{
	length = without_root(host, length);
	if (name_is(host, length, L"time.windows.com"))
		return CHRONOTV_TIMESYNC_SOURCE_MICROSOFT;
	if (name_is(host, length, L"time.cloudflare.com"))
		return CHRONOTV_TIMESYNC_SOURCE_CLOUDFLARE;
	/* 0-3.pool.ntp.org and the continent, country and vendor zones under it
	 * (https://www.ntppool.org/en/use.html and /en/vendors.html). */
	if (name_in(host, length, L"pool.ntp.org"))
		return CHRONOTV_TIMESYNC_SOURCE_NTP_POOL;
	if (name_is_nist_time(host, length))
		return CHRONOTV_TIMESYNC_SOURCE_NIST;
	return CHRONOTV_TIMESYNC_SOURCE_OTHER;
}

static uint32_t classify_peers(const wchar_t *servers)
{
	struct peer peer;
	uint32_t sources = 0;

	for (const wchar_t *p = servers; next_peer(&p, &peer);)
		if (peer.length > 0)
			sources |= classify_peer(peer.host, peer.length);
	return sources;
}

bool chronotv_timesync_ntp_server_redacted(const wchar_t *ntp_server, char *buffer, size_t size)
{
	struct peer peer;
	size_t used = 0;

	if (size == 0)
		return false;
	buffer[0] = '\0';
	for (const wchar_t *p = ntp_server; next_peer(&p, &peer);) {
		/* The longest name that can match, with ",0x" and eight digits. */
		char token[CHRONOTV_TIMESYNC_NTP_SERVER_MAX + 16];
		const size_t length = without_root(peer.host, peer.length);
		size_t n = 0;

		if (length == 0)
			continue;
		if ((classify_peer(peer.host, peer.length) & CHRONOTV_TIMESYNC_SOURCES_PUBLIC) != 0) {
			/* Rebuilt from what matched, not copied: only ASCII
			 * can match, and the flags are reformatted. */
			for (; n < length; n++)
				token[n] = (char)ascii_lower(peer.host[n]);
			if (peer.has_flags)
				n += (size_t)snprintf(token + n, sizeof(token) - n, ",0x%lx", peer.flags);
			token[n] = '\0';
		} else {
			n = (size_t)snprintf(token, sizeof(token), "other");
		}
		if (used + (used > 0) + n + 1 > size)
			return false;
		if (used > 0)
			buffer[used++] = ' ';
		memcpy(buffer + used, token, n + 1);
		used += n;
	}
	return true;
}

uint32_t chronotv_timesync_sources(const struct chronotv_timesync_state *state)
{
	if (state->steered && !state->w32time_running)
		return CHRONOTV_TIMESYNC_SOURCE_THIRD_PARTY;
	if (_wcsicmp(state->type, L"NT5DS") == 0)
		return CHRONOTV_TIMESYNC_SOURCE_DOMAIN;
	if (_wcsicmp(state->type, L"NTP") == 0)
		return classify_peers(state->ntp_server);
	/* "All the available synchronization mechanisms" (Microsoft Learn): the
	 * domain hierarchy and NtpServer both. */
	if (_wcsicmp(state->type, L"AllSync") == 0)
		return CHRONOTV_TIMESYNC_SOURCE_DOMAIN | classify_peers(state->ntp_server);
	return 0;
}

bool chronotv_timesync_sources_public(uint32_t sources)
{
	return sources != 0 && (sources & ~(uint32_t)CHRONOTV_TIMESYNC_SOURCES_PUBLIC) == 0;
}

bool chronotv_timesync_server_replaceable(const struct chronotv_timesync_state *state)
{
	uint32_t peers;

	if (_wcsicmp(state->type, L"NTP") != 0)
		return false;
	/* NtpServer as configured, whether or not anything steers the clock now:
	 * not chronotv_timesync_sources(), which reports a third-party client then. */
	peers = classify_peers(state->ntp_server);
	return peers == 0 || chronotv_timesync_sources_public(peers);
}

bool chronotv_timesync_server_offered(const struct chronotv_timesync_state *state)
{
	/* A clock that passes with Windows Time stopped is another client's. */
	if (chronotv_timesync_problems(state) != 0 || !state->w32time_running || state->policy_managed)
		return false;
	return chronotv_timesync_server_replaceable(state) &&
	       classify_peers(state->ntp_server) != CHRONOTV_TIMESYNC_SOURCE_CLOUDFLARE;
}

const char *chronotv_timesync_source_names(uint32_t sources, char buffer[CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE])
{
	/* In the order of enum chronotv_timesync_source's bits. */
	static const char *const names[] = {
		"microsoft", "cloudflare", "ntp-pool", "nist", "domain", "other", "third-party",
	};

	buffer[0] = '\0';
	for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
		if (!(sources & (1u << i)))
			continue;
		if (buffer[0] != '\0')
			strcat_s(buffer, CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE, "+");
		strcat_s(buffer, CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE, names[i]);
	}
	if (buffer[0] == '\0')
		strcpy_s(buffer, CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE, "none");
	return buffer;
}

typedef BOOL(WINAPI *adjustment_fn)(PDWORD64, PDWORD64, PBOOL);

static bool read_steered(bool *steered)
{
	/* kernel32.dll doesn't export it. Windows SDK 10.0.26100's mincore.lib
	 * imports it from this API set, and Microsoft Learn's "Windows API sets"
	 * says "You can pass an API set name to LoadLibrary". Linking mincore.lib
	 * instead would bind every other kernel32 import through it too. */
	HMODULE module = LoadLibraryExW(L"api-ms-win-core-sysinfo-l1-2-4.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
	DWORD64 adjustment, increment;
	BOOL disabled;
	bool ok = false;

	if (!module)
		return false;
	adjustment_fn get = (adjustment_fn)GetProcAddress(module, "GetSystemTimeAdjustmentPrecise");
	if (get && get(&adjustment, &increment, &disabled)) {
		/* "FALSE indicates that periodic, programmed time adjustment is being
		 * used", by a time client; TRUE leaves the clock to jump "to the
		 * 'correct time'" now and then (Microsoft Learn). */
		*steered = !disabled;
		ok = true;
	}
	FreeLibrary(module);
	return ok;
}

/* ERROR_SUCCESS, ERROR_FILE_NOT_FOUND if no root has the value, or why a
 * root that has it couldn't be read: a policy's value is never passed over
 * for the service's own. */
static LSTATUS read_value(const wchar_t *subkey, const wchar_t *name, DWORD type, void *data, DWORD size)
{
	for (size_t i = 0; i < sizeof(roots) / sizeof(roots[0]); i++) {
		wchar_t key[128];
		DWORD got = size;
		LSTATUS status;

		swprintf(key, sizeof(key) / sizeof(key[0]), L"%ls\\%ls", roots[i], subkey);
		status = RegGetValueW(HKEY_LOCAL_MACHINE, key, name, type, NULL, data, &got);
		if (status != ERROR_FILE_NOT_FOUND)
			return status;
	}
	return ERROR_FILE_NOT_FOUND;
}

static bool any_special_interval(const wchar_t *servers)
{
	struct peer peer;

	for (const wchar_t *p = servers; next_peer(&p, &peer);)
		if (peer.flags & 0x1)
			return true;
	return false;
}

static bool read_peers(struct chronotv_timesync_state *state)
{
	LSTATUS status;

	if (read_value(PARAMETERS, L"Type", RRF_RT_REG_SZ, state->type, sizeof(state->type)) != ERROR_SUCCESS) {
		state->type[0] = L'\0';
		return false;
	}
	/* Domain members have none (Microsoft Learn), so absent is no peers. */
	status = read_value(PARAMETERS, L"NtpServer", RRF_RT_REG_SZ, state->ntp_server, sizeof(state->ntp_server));
	if (status != ERROR_SUCCESS)
		state->ntp_server[0] = L'\0';
	return status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND;
}

static bool read_poll_s(const struct chronotv_timesync_state *state, uint32_t *poll_s)
{
	DWORD value;

	if (state->type[0] == L'\0')
		return false;
	if (_wcsicmp(state->type, L"NoSync") == 0) {
		*poll_s = UINT32_MAX;
		return true;
	}
	if ((_wcsicmp(state->type, L"NTP") == 0 || _wcsicmp(state->type, L"AllSync") == 0) &&
	    any_special_interval(state->ntp_server)) {
		if (read_value(NTP_CLIENT, L"SpecialPollInterval", RRF_RT_REG_DWORD, &value, sizeof(value)) !=
		    ERROR_SUCCESS)
			return false;
		*poll_s = value;
		return true;
	}
	/* MaxPollInterval is log2 seconds. */
	if (read_value(CONFIG, L"MaxPollInterval", RRF_RT_REG_DWORD, &value, sizeof(value)) != ERROR_SUCCESS)
		return false;
	*poll_s = value < 32 ? 1u << value : UINT32_MAX;
	return true;
}

static bool read_policy_managed(bool *managed)
{
	static const wchar_t *const subkeys[] = {PARAMETERS, CONFIG, NTP_CLIENT};

	*managed = false;
	for (size_t i = 0; i < sizeof(subkeys) / sizeof(subkeys[0]); i++) {
		wchar_t key[128];
		HKEY handle;
		DWORD values = 0;

		swprintf(key, sizeof(key) / sizeof(key[0]), L"%ls\\%ls", roots[0], subkeys[i]);
		if (RegOpenKeyExW(HKEY_LOCAL_MACHINE, key, 0, KEY_QUERY_VALUE, &handle) != ERROR_SUCCESS)
			continue;
		if (RegQueryInfoKeyW(handle, NULL, NULL, NULL, NULL, NULL, NULL, &values, NULL, NULL, NULL, NULL) ==
			    ERROR_SUCCESS &&
		    values > 0)
			*managed = true;
		RegCloseKey(handle);
	}
	return true;
}

/* QueryServiceConfig2W's result in a buffer of the size it asks for; the
 * caller frees it. */
static void *query_config2(SC_HANDLE service, DWORD level)
{
	DWORD needed = 0;
	void *buffer;

	if (QueryServiceConfig2W(service, level, NULL, 0, &needed) || GetLastError() != ERROR_INSUFFICIENT_BUFFER)
		return NULL;
	buffer = malloc(needed);
	if (buffer && !QueryServiceConfig2W(service, level, buffer, needed, &needed)) {
		free(buffer);
		buffer = NULL;
	}
	return buffer;
}

static bool read_service(struct chronotv_timesync_state *state)
{
	SC_HANDLE manager = OpenSCManagerW(NULL, NULL, SC_MANAGER_CONNECT);
	SC_HANDLE service;
	bool ok = false;

	if (!manager)
		return false;
	service = OpenServiceW(manager, L"W32Time", SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS);
	if (service) {
		/* QUERY_SERVICE_CONFIGW is at most 8 KB (Microsoft Learn). */
		union {
			QUERY_SERVICE_CONFIGW config;
			BYTE bytes[8192];
		} config;
		SERVICE_STATUS status;
		SERVICE_TRIGGER_INFO *triggers = query_config2(service, SERVICE_CONFIG_TRIGGER_INFO);
		DWORD needed;

		if (triggers && QueryServiceStatus(service, &status) &&
		    QueryServiceConfigW(service, &config.config, sizeof(config), &needed)) {
			state->w32time_running = status.dwCurrentState == SERVICE_RUNNING;
			state->w32time_automatic = config.config.dwStartType == SERVICE_AUTO_START;
			state->w32time_triggered = triggers->cTriggers > 0;
			ok = true;
		}
		free(triggers);
		CloseServiceHandle(service);
	}
	CloseServiceHandle(manager);
	return ok;
}

/* A counter's value, if it has one. */
static bool counter_value(PDH_HCOUNTER counter, LONGLONG *value)
{
	PDH_FMT_COUNTERVALUE formatted;

	if (PdhGetFormattedCounterValue(counter, PDH_FMT_LARGE | PDH_FMT_NOCAP100, NULL, &formatted) != ERROR_SUCCESS)
		return false;
	if (formatted.CStatus != PDH_CSTATUS_VALID_DATA && formatted.CStatus != PDH_CSTATUS_NEW_DATA)
		return false;
	*value = formatted.largeValue;
	return true;
}

/* Windows Time's performance counters (Microsoft Learn, "Time accuracy
 * improvements for Windows Server 2016," Monitoring), by their English
 * names, which every language's Windows takes. All are raw counts, so one
 * collection reads them. Adding the first counter in a process takes 200 to
 * 500 ms, nearly all of the read, as PDH loads the counters' names
 * (test/timesync-probe.c, 2026-12-06). Each is added on its own, so that one
 * missing doesn't take the others with it. */
struct chronotv_timesync_counters {
	PDH_HQUERY query;
	PDH_HCOUNTER sources;
	PDH_HCOUNTER offset;
	PDH_HCOUNTER roundtrip;
};

static PDH_HCOUNTER add_counter(PDH_HQUERY query, const wchar_t *path)
{
	PDH_HCOUNTER counter;

	return PdhAddEnglishCounterW(query, path, 0, &counter) == ERROR_SUCCESS ? counter : NULL;
}

struct chronotv_timesync_counters *chronotv_timesync_counters_open(void)
{
	struct chronotv_timesync_counters *counters = calloc(1, sizeof(*counters));

	if (!counters)
		return NULL;
	if (PdhOpenQueryW(NULL, 0, &counters->query) != ERROR_SUCCESS) {
		free(counters);
		return NULL;
	}
	counters->sources = add_counter(counters->query, L"\\Windows Time Service\\NTP Client Time Source Count");
	counters->offset = add_counter(counters->query, L"\\Windows Time Service\\Computed Time Offset");
	counters->roundtrip = add_counter(counters->query, L"\\Windows Time Service\\NTP Roundtrip Delay");
	if (!counters->sources && !counters->offset && !counters->roundtrip) {
		chronotv_timesync_counters_close(counters);
		return NULL;
	}
	return counters;
}

bool chronotv_timesync_counters_read(struct chronotv_timesync_counters *counters, struct chronotv_timesync_state *state)
{
	LONGLONG value;

	if (PdhCollectQueryData(counters->query) != ERROR_SUCCESS)
		return false;
	if (counters->sources && counter_value(counters->sources, &value) && value >= 0 && value <= INT32_MAX)
		state->ntp_sources = (int32_t)value;
	if (counters->offset && counter_value(counters->offset, &value) && value >= 0)
		state->offset_us = value;
	if (counters->roundtrip && counter_value(counters->roundtrip, &value) && value >= 0)
		state->roundtrip_us = value;
	return true;
}

void chronotv_timesync_counters_close(struct chronotv_timesync_counters *counters)
{
	if (!counters)
		return;
	PdhCloseQuery(counters->query);
	free(counters);
}

bool chronotv_timesync_read_settings(struct chronotv_timesync_state *state)
{
	bool ok = true;

	memset(state, 0, sizeof(*state));
	state->w32time_triggered = true;
	state->poll_s = UINT32_MAX;
	state->ntp_sources = CHRONOTV_TIMESYNC_UNKNOWN;
	state->offset_us = CHRONOTV_TIMESYNC_UNKNOWN;
	state->roundtrip_us = CHRONOTV_TIMESYNC_UNKNOWN;

	ok &= read_steered(&state->steered);
	ok &= read_service(state);
	ok &= read_peers(state);
	ok &= read_poll_s(state, &state->poll_s);
	ok &= read_policy_managed(&state->policy_managed);
	return ok;
}

bool chronotv_timesync_read(struct chronotv_timesync_state *state)
{
	const bool ok = chronotv_timesync_read_settings(state);
	struct chronotv_timesync_counters *counters = chronotv_timesync_counters_open();

	if (counters)
		chronotv_timesync_counters_read(counters, state);
	chronotv_timesync_counters_close(counters);
	return ok;
}

enum chronotv_timesync_level chronotv_timesync_level(const struct chronotv_timesync_state *state, uint32_t fps_num,
						     uint32_t fps_den)
{
	if (chronotv_timesync_advice(state) == CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED ||
	    chronotv_timesync_sources(state) == CHRONOTV_TIMESYNC_SOURCE_THIRD_PARTY)
		return CHRONOTV_TIMESYNC_LEVEL_INFO;
	if (chronotv_timesync_problems(state))
		return CHRONOTV_TIMESYNC_LEVEL_BAD;
	if (state->offset_us < 0 || state->roundtrip_us < 0 || fps_num == 0 || fps_den == 0)
		return CHRONOTV_TIMESYNC_LEVEL_UNKNOWN;

	/* Twice the error, offset + roundtrip / 2, in whole microseconds, against
	 * a frame, 1e6 * fps_den / fps_num of them, without dividing: within
	 * half a frame is twice the error times fps_num under 1e6 * fps_den. */
	const uint64_t twice = 2 * (uint64_t)state->offset_us + (uint64_t)state->roundtrip_us;
	const uint64_t half_frame = 1000000ULL * fps_den;

	/* An error too large to multiply is many frames off. */
	if (twice > UINT64_MAX / fps_num)
		return CHRONOTV_TIMESYNC_LEVEL_BAD;
	if (twice * fps_num < half_frame)
		return CHRONOTV_TIMESYNC_LEVEL_GOOD;
	if (twice * fps_num < 2 * half_frame)
		return CHRONOTV_TIMESYNC_LEVEL_FAIR;
	return CHRONOTV_TIMESYNC_LEVEL_BAD;
}

bool chronotv_timesync_figures(const struct chronotv_timesync_state *state, char buffer[CHRONOTV_TIMESYNC_FIGURES_SIZE])
{
	/* U+03BC GREEK SMALL LETTER MU and U+00B1 PLUS-MINUS SIGN, in UTF-8. */
	static const char format[] = "%.1f\xCE\xBC"
				     "s \xC2\xB1 %.1fms";

	buffer[0] = '\0';
	if (state->offset_us < 0 || state->roundtrip_us < 0)
		return false;
	return snprintf(buffer, CHRONOTV_TIMESYNC_FIGURES_SIZE, format, (double)state->offset_us,
			(double)state->roundtrip_us / 2000.0) > 0;
}
