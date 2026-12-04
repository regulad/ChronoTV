// SPDX-License-Identifier: AGPL-3.0-or-later

/* The time side of the contract in AGENTS.md ("The bitstream contract" and
 * "What the time means"): MISP time, the HEVC time_code fields, and the
 * status byte. Nothing here depends on libobs or Windows, so the tests build
 * it on its own. */

#pragma once

#include "bitstream.h"

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* TAI - UTC since 2017-01-01, from IERS Bulletin C 72 (2026-07-06), which
 * announced no leap second for the end of December 2026. A new leap second
 * needs a release. */
#define OCI_TAI_MINUS_UTC_S 37

/* TAI - MISP time: MISP time is TAI - 8.000082 s (ST 0603.5, section 6, as
 * misb-rs cites it). */
#define OCI_TAI_MINUS_MISP_US 8000082

/* MISP time - POSIX time, in microseconds: 28.999918 s. */
#define OCI_MISP_MINUS_POSIX_US ((int64_t)OCI_TAI_MINUS_UTC_S * 1000000 - OCI_TAI_MINUS_MISP_US)

/* The bits of ST 0603's Precision Time Stamp Status. */
#define OCI_STATUS_LOCK_UNKNOWN 0x80
#define OCI_STATUS_DISCONTINUITY 0x40
#define OCI_STATUS_REVERSE 0x20
#define OCI_STATUS_RESERVED 0x1f

/* The status byte when nothing has happened: 0x9F. */
#define OCI_STATUS_NORMAL (OCI_STATUS_LOCK_UNKNOWN | OCI_STATUS_RESERVED)

/* A change of the clock offset by more than this is a discontinuity. */
#define OCI_DISCONTINUITY_NS 1000000

/* The MISP time, in microseconds, of a UTC time in nanoseconds since
 * 1970-01-01 (POSIX time). */
uint64_t oci_misp_us(int64_t utc_ns);

/* Fills tc with the UTC time of day of utc_ns, labeled at the frame rate
 * fps_num / fps_den. Returns false if the frame rate can't be labeled: zero,
 * or above the 512 frames per second n_frames can count. */
bool oci_time_code(int64_t utc_ns, uint32_t fps_num, uint32_t fps_den, bool discontinuity, struct oci_time_code *tc);

/* Follows the offset between UTC and the monotonic clock, and the status
 * bits that its steps call for. */
struct oci_offset_tracker {
	bool have_offset;
	int64_t offset_ns;
	uint8_t pending; /* status bits for the next stamped frame */
};

/* Records a new offset, UTC - monotonic, and flags a discontinuity if it
 * moved by more than OCI_DISCONTINUITY_NS since the last one. */
void oci_offset_tracker_update(struct oci_offset_tracker *tracker, int64_t offset_ns);

/* Returns the status byte for the next stamped frame, and clears the
 * pending bits. */
uint8_t oci_offset_tracker_take_status(struct oci_offset_tracker *tracker);

#ifdef __cplusplus
}
#endif
