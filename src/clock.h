// SPDX-License-Identifier: AGPL-3.0-or-later

/* Pairs libobs's monotonic clock, os_gettime_ns(), with the system's UTC
 * clock, to convert a frame's cts to UTC (AGENTS.md, "What the time
 * means"). */

#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* A pairing is accepted only if the two os_gettime_ns() readings around the
 * UTC reading are at most this far apart, so that the offset is good to half
 * of it. Typically they are a few hundred nanoseconds apart; a wider bracket
 * means the thread was preempted between them. */
#define CHRONOTV_CLOCK_MAX_BRACKET_NS 20000

/* Reads UTC between two readings of os_gettime_ns(), a few times, and sets
 * offset_ns to UTC - os_gettime_ns() at the midpoint of the narrowest
 * bracket. Returns false, leaving offset_ns as it was, if no bracket was
 * narrow enough. */
bool chronotv_clock_offset(int64_t *offset_ns);

#ifdef __cplusplus
}
#endif
