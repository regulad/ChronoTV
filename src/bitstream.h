// SPDX-License-Identifier: AGPL-3.0-or-later

/* The bitstream side of the contract in AGENTS.md ("The bitstream contract"
 * and "Where the SEI goes"): the SEI NAL unit that carries a stamp, and its
 * insertion into an Annex B access unit. Nothing here depends on libobs, so
 * the tests build it on its own. */

#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum chronotv_codec {
	CHRONOTV_CODEC_H264,
	CHRONOTV_CODEC_HEVC,
};

/* One clock timestamp of the H.265 time_code SEI message (D.2.27), always
 * written as a full timestamp without a time offset. */
struct chronotv_time_code {
	uint8_t counting_type; /* 0-6 */
	bool discontinuity;
	bool cnt_dropped;
	uint16_t n_frames; /* 0-511 */
	uint8_t seconds;   /* 0-59 */
	uint8_t minutes;   /* 0-59 */
	uint8_t hours;     /* 0-23 */
};

struct chronotv_stamp {
	uint8_t status;     /* ST 0603's Precision Time Stamp Status */
	uint64_t misp_us;   /* MISP time, in microseconds */
	bool has_time_code; /* HEVC only; ignored for H.264 */
	struct chronotv_time_code time_code;
};

/* The size of ST 0604's user_data_payload_byte array: the status byte and the
 * eight bytes of the time with a 0xFF after every two. */
#define CHRONOTV_ST0604_PAYLOAD_SIZE 12

/* An upper bound on the size of the SEI NAL unit, start code included. */
#define CHRONOTV_SEI_NAL_MAX 128

/* Writes ST 0604's 12-byte payload for the given status and MISP time. */
void chronotv_st0604_payload(uint8_t status, uint64_t misp_us, uint8_t out[CHRONOTV_ST0604_PAYLOAD_SIZE]);

/* Copies an RBSP to dst with emulation-prevention bytes inserted (H.264
 * 7.4.1, H.265 7.4.2). dst must hold size * 3 / 2 + 1 bytes. Returns the
 * number of bytes written. */
size_t chronotv_rbsp_to_ebsp(const uint8_t *rbsp, size_t size, uint8_t *dst);

/* Writes the SEI NAL unit for the stamp, with a four-byte start code, to dst,
 * which must hold CHRONOTV_SEI_NAL_MAX bytes. Returns the number of bytes
 * written. */
size_t chronotv_sei_write(enum chronotv_codec codec, const struct chronotv_stamp *stamp, uint8_t *dst);

/* Finds where the SEI NAL unit goes in an Annex B access unit: at the start
 * code of its first VCL NAL unit, after any AUD, parameter sets and other SEI.
 * Returns false if the access unit has no VCL NAL unit. */
bool chronotv_annexb_sei_offset(enum chronotv_codec codec, const uint8_t *au, size_t size, size_t *offset);

/* Writes the access unit to dst with the stamp's SEI NAL unit inserted. dst
 * must hold size + CHRONOTV_SEI_NAL_MAX bytes. Returns the new size, or 0 if the
 * access unit has no VCL NAL unit. */
size_t chronotv_annexb_stamp(enum chronotv_codec codec, const struct chronotv_stamp *stamp, const uint8_t *au,
			     size_t size, uint8_t *dst);

#ifdef __cplusplus
}
#endif
