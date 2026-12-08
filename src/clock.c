// SPDX-License-Identifier: AGPL-3.0-or-later

#include "clock.h"

#include <util/platform.h>

#ifndef _WIN32
#error "The clock pairing reads Windows' UTC clock; ChronoTV supports only Windows (AGENTS.md, Scope)."
#endif

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

/* 100-nanosecond intervals from 1601-01-01, FILETIME's epoch, to 1970-01-01:
 * from Microsoft Learn's "Converting a time_t value to a FILETIME". */
#define FILETIME_UNIX_EPOCH 116444736000000000LL

#define ATTEMPTS 4

/* UTC in nanoseconds since 1970-01-01. GetSystemTimePreciseAsFileTime() reads
 * the system time "with the highest possible level of precision (<1us)"
 * (Microsoft Learn). */
static int64_t utc_now_ns(void)
{
	FILETIME ft;
	ULARGE_INTEGER t;

	GetSystemTimePreciseAsFileTime(&ft);
	/* Copied, not cast: Microsoft Learn warns that casting a FILETIME
	 * pointer to ULARGE_INTEGER * can cause alignment faults. */
	t.LowPart = ft.dwLowDateTime;
	t.HighPart = ft.dwHighDateTime;
	return ((int64_t)t.QuadPart - FILETIME_UNIX_EPOCH) * 100;
}

bool chronotv_clock_offset(int64_t *offset_ns)
{
	uint64_t narrowest = CHRONOTV_CLOCK_MAX_BRACKET_NS + 1;

	for (int i = 0; i < ATTEMPTS; i++) {
		const uint64_t before = os_gettime_ns();
		const int64_t utc = utc_now_ns();
		const uint64_t after = os_gettime_ns();
		const uint64_t width = after - before;

		if (width < narrowest) {
			narrowest = width;
			*offset_ns = utc - (int64_t)(before + width / 2);
		}
	}
	return narrowest <= CHRONOTV_CLOCK_MAX_BRACKET_NS;
}
