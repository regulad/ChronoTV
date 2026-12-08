// SPDX-License-Identifier: AGPL-3.0-or-later

/* Writes a UTC time as the clock source's format directs (AGENTS.md, "The
 * clock source"): the C runtime's strftime directives, in UTC, and GNU
 * date's for what strftime lacks or gets wrong in UTC, as `date -u` writes
 * them. Nothing here depends on libobs, so the tests build it on its own. */

#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The clock source's format until one is set: 2026-12-08 21:04:05.117Z. */
#define CHRONOTV_CLOCK_DEFAULT_FORMAT "%Y-%m-%d %H:%M:%S.%3NZ"

/* Writes utc_ns, UTC in nanoseconds since 1970-01-01, into out, a buffer of
 * size bytes, as UTF-8 ending in a NUL, as format, UTF-8, directs:
 * - strftime's directives as the C runtime has them, in the "C" locale, so
 *   that %a and %b are English whatever OBS's locale;
 * - GNU date's %N, the second's nanoseconds, and %<width>N, its first width
 *   digits, truncated, not rounded: %3N for milliseconds (gnulib's
 *   lib/strftime.c, case 'N');
 * - GNU date's %s, the seconds since 1970-01-01;
 * - %z as +0000, %:z as +00:00 and %Z as UTC, as `date -u` writes them: the
 *   C runtime's give the local zone, whatever the time.
 * Returns false, leaving out empty, if format holds a directive the C runtime
 * refuses, utc_ns is before 1970, or the text doesn't fit. A refused
 * directive is never fatal: the C runtime's invalid parameter handler is
 * replaced, on this thread, while it formats. */
bool chronotv_clock_format(const char *format, int64_t utc_ns, char *out, size_t size);

#ifdef __cplusplus
}
#endif
