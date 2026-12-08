// SPDX-License-Identifier: AGPL-3.0-or-later

#include "bitstream.h"

#include <string.h>

/* The user_data_unregistered UUIDs of ST 0604's Precision Time Stamp, in
 * microseconds, as GStreamer's gst-libs/gst/video/video-sei.h defines them:
 * for H.264 the ASCII bytes of "MISPmicrosectime", for HEVC
 * a8687dd4-d759-3758-a5ce-f0338b6545f1. */
static const uint8_t uuid_h264[16] = {'M', 'I', 'S', 'P', 'm', 'i', 'c', 'r', 'o', 's', 'e', 'c', 't', 'i', 'm', 'e'};
static const uint8_t uuid_hevc[16] = {0xa8, 0x68, 0x7d, 0xd4, 0xd7, 0x59, 0x37, 0x58,
				      0xa5, 0xce, 0xf0, 0x33, 0x8b, 0x65, 0x45, 0xf1};

/* SEI payloadType values (H.264 D.1, H.265 D.2.1). */
#define SEI_USER_DATA_UNREGISTERED 5
#define SEI_TIME_CODE 136

/* NAL unit types: H.264 Table 7-1, H.265 Table 7-1. */
#define H264_NAL_SEI 6
#define HEVC_NAL_PREFIX_SEI 39

/* The time_code payload: 43 bits (see write_time_code), padded to 6 bytes. */
#define TIME_CODE_PAYLOAD_SIZE 6

void chronotv_st0604_payload(uint8_t status, uint64_t misp_us, uint8_t out[CHRONOTV_ST0604_PAYLOAD_SIZE])
{
	size_t o = 0;

	out[o++] = status;
	for (int i = 0; i < 8; i++) {
		out[o++] = (uint8_t)(misp_us >> (56 - 8 * i));
		/* A 0xFF after every two bytes of the time, but not after the
		 * last two. */
		if (i % 2 == 1 && i < 7)
			out[o++] = 0xff;
	}
}

size_t chronotv_rbsp_to_ebsp(const uint8_t *rbsp, size_t size, uint8_t *dst)
{
	size_t o = 0;
	int zeros = 0;

	for (size_t i = 0; i < size; i++) {
		if (zeros >= 2 && rbsp[i] <= 0x03) {
			dst[o++] = 0x03;
			zeros = 0;
		}
		dst[o++] = rbsp[i];
		zeros = rbsp[i] == 0 ? zeros + 1 : 0;
	}

	/* An RBSP that ends in 0x00 gets a final 0x03. */
	if (zeros > 0)
		dst[o++] = 0x03;

	return o;
}

struct bit_writer {
	uint8_t *buf; /* zeroed by the caller */
	size_t bit;
};

static void put_bits(struct bit_writer *w, uint32_t value, int count)
{
	for (int i = count - 1; i >= 0; i--) {
		if ((value >> i) & 1)
			w->buf[w->bit / 8] |= (uint8_t)(0x80 >> (w->bit % 8));
		w->bit++;
	}
}

/* time_code( payloadSize ), H.265 D.2.27, with one clock timestamp; the field
 * widths follow FFmpeg's sei_time_code in libavcodec/cbs_h265_syntax_template.c.
 * It comes to 43 bits, so the message ends with a 1 bit and zero bits up to
 * the byte boundary (sei_payload, H.265 D.2.1), as FFmpeg's writer does. */
static void write_time_code(const struct chronotv_time_code *tc, uint8_t out[TIME_CODE_PAYLOAD_SIZE])
{
	struct bit_writer w = {out, 0};

	memset(out, 0, TIME_CODE_PAYLOAD_SIZE);
	put_bits(&w, 1, 2); /* num_clock_ts */
	put_bits(&w, 1, 1); /* clock_timestamp_flag */
	put_bits(&w, 0, 1); /* units_field_based_flag */
	put_bits(&w, tc->counting_type, 5);
	put_bits(&w, 1, 1); /* full_timestamp_flag */
	put_bits(&w, tc->discontinuity, 1);
	put_bits(&w, tc->cnt_dropped, 1);
	put_bits(&w, tc->n_frames, 9);
	put_bits(&w, tc->seconds, 6);
	put_bits(&w, tc->minutes, 6);
	put_bits(&w, tc->hours, 5);
	put_bits(&w, 0, 5); /* time_offset_length */
	put_bits(&w, 1, 1); /* bit_equal_to_one; the rest stays zero */
}

/* Appends one sei_message(): payloadType and payloadSize as runs of 0xFF and
 * a last byte (H.264 7.3.2.3.1, H.265 7.3.5), then the payload. */
static size_t put_sei_message(uint8_t *dst, unsigned type, const uint8_t *payload, size_t size)
{
	size_t o = 0;

	for (; type >= 255; type -= 255)
		dst[o++] = 0xff;
	dst[o++] = (uint8_t)type;
	for (size_t s = size; s >= 255; s -= 255)
		dst[o++] = 0xff;
	dst[o++] = (uint8_t)(size % 255);
	memcpy(dst + o, payload, size);
	return o + size;
}

size_t chronotv_sei_write(enum chronotv_codec codec, const struct chronotv_stamp *stamp, uint8_t *dst)
{
	uint8_t udu[16 + CHRONOTV_ST0604_PAYLOAD_SIZE];
	uint8_t rbsp[64];
	size_t r = 0;
	size_t o = 0;

	memcpy(udu, codec == CHRONOTV_CODEC_H264 ? uuid_h264 : uuid_hevc, 16);
	chronotv_st0604_payload(stamp->status, stamp->misp_us, udu + 16);
	r += put_sei_message(rbsp + r, SEI_USER_DATA_UNREGISTERED, udu, sizeof(udu));

	if (codec == CHRONOTV_CODEC_HEVC && stamp->has_time_code) {
		uint8_t tc[TIME_CODE_PAYLOAD_SIZE];

		write_time_code(&stamp->time_code, tc);
		r += put_sei_message(rbsp + r, SEI_TIME_CODE, tc, sizeof(tc));
	}

	rbsp[r++] = 0x80; /* rbsp_trailing_bits: the messages end byte-aligned */

	dst[o++] = 0x00;
	dst[o++] = 0x00;
	dst[o++] = 0x00;
	dst[o++] = 0x01;
	if (codec == CHRONOTV_CODEC_H264) {
		/* forbidden_zero_bit 0, nal_ref_idc 0, nal_unit_type 6 */
		dst[o++] = H264_NAL_SEI;
	} else {
		/* forbidden_zero_bit 0, nal_unit_type 39, nuh_layer_id 0,
		 * nuh_temporal_id_plus1 1 */
		dst[o++] = (uint8_t)(HEVC_NAL_PREFIX_SEI << 1);
		dst[o++] = 0x01;
	}
	return o + chronotv_rbsp_to_ebsp(rbsp, r, dst + o);
}

static bool is_vcl(enum chronotv_codec codec, uint8_t header)
{
	if (codec == CHRONOTV_CODEC_H264) {
		const uint8_t type = header & 0x1f;

		return type >= 1 && type <= 5;
	}
	return ((header >> 1) & 0x3f) <= 31;
}

bool chronotv_annexb_sei_offset(enum chronotv_codec codec, const uint8_t *au, size_t size, size_t *offset)
{
	for (size_t i = 0; i + 3 < size; i++) {
		if (au[i] != 0 || au[i + 1] != 0 || au[i + 2] != 1)
			continue;

		if (is_vcl(codec, au[i + 3])) {
			/* Include the zero_byte of a four-byte start code. */
			*offset = i > 0 && au[i - 1] == 0 ? i - 1 : i;
			return true;
		}
		i += 2;
	}
	return false;
}

size_t chronotv_annexb_stamp(enum chronotv_codec codec, const struct chronotv_stamp *stamp, const uint8_t *au,
			     size_t size, uint8_t *dst)
{
	uint8_t sei[CHRONOTV_SEI_NAL_MAX];
	size_t offset;
	size_t sei_size;

	if (!chronotv_annexb_sei_offset(codec, au, size, &offset))
		return 0;

	sei_size = chronotv_sei_write(codec, stamp, sei);
	memcpy(dst, au, offset);
	memcpy(dst + offset, sei, sei_size);
	memcpy(dst + offset + sei_size, au + offset, size - offset);
	return size + sei_size;
}
