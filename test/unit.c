// SPDX-License-Identifier: AGPL-3.0-or-later

/* Unit tests of the bitstream and time code, against values worked out by
 * hand. check-ffmpeg.ps1 checks the same code against FFmpeg's parsers. */

#include "bitstream.h"
#include "timestamp.h"

#include <inttypes.h>
#include <stdio.h>
#include <string.h>

static int failures;

#define CHECK(cond)                                                                \
	do {                                                                       \
		if (!(cond)) {                                                     \
			fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #cond); \
			failures++;                                                \
		}                                                                  \
	} while (0)

static void check_bytes(const char *what, const uint8_t *got, size_t got_size, const uint8_t *want, size_t want_size)
{
	if (got_size == want_size && memcmp(got, want, want_size) == 0)
		return;

	fprintf(stderr, "%s: got", what);
	for (size_t i = 0; i < got_size; i++)
		fprintf(stderr, " %02x", got[i]);
	fprintf(stderr, ", want");
	for (size_t i = 0; i < want_size; i++)
		fprintf(stderr, " %02x", want[i]);
	fprintf(stderr, "\n");
	failures++;
}

/* 2026-12-03T00:00:00Z: 20790 days after 1970-01-01. */
#define DAY_2026_12_03_NS (20790LL * 86400 * 1000000000)

static void test_st0604_payload(void)
{
	static const uint8_t want[] = {0x9f, 0x01, 0x23, 0xff, 0x45, 0x67, 0xff, 0x89, 0xab, 0xff, 0xcd, 0xef};
	uint8_t got[OCI_ST0604_PAYLOAD_SIZE];

	oci_st0604_payload(0x9f, 0x0123456789abcdefULL, got);
	check_bytes("st0604 payload", got, sizeof(got), want, sizeof(want));
}

static void test_emulation_prevention(void)
{
	static const uint8_t rbsp[] = {0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x02,
				       0x00, 0x00, 0x03, 0x00, 0x00, 0x04, 0x05, 0x00, 0x00};
	static const uint8_t want[] = {0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x00, 0x03, 0x02,
				       0x00, 0x00, 0x03, 0x03, 0x00, 0x00, 0x04, 0x05, 0x00, 0x00, 0x03};
	uint8_t got[sizeof(rbsp) * 3 / 2 + 1];

	const size_t size = oci_rbsp_to_ebsp(rbsp, sizeof(rbsp), got);
	check_bytes("emulation prevention", got, size, want, sizeof(want));
}

static void test_misp(void)
{
	CHECK(OCI_MISP_MINUS_POSIX_US == 28999918);
	CHECK(oci_misp_us(0) == 28999918);
	/* Microseconds are floored. */
	CHECK(oci_misp_us(1000000999) == 1000000 + 28999918);
	CHECK(oci_misp_us(DAY_2026_12_03_NS) == 1796256000000000ULL + 28999918);
}

static void test_time_code(void)
{
	struct oci_time_code tc;

	/* 23:59:59.960 at 25 fps: the last frame of the day. */
	CHECK(oci_time_code(DAY_2026_12_03_NS + 86399960000000LL, 25, 1, false, &tc));
	CHECK(tc.hours == 23 && tc.minutes == 59 && tc.seconds == 59 && tc.n_frames == 24);
	CHECK(tc.counting_type == 0 && !tc.cnt_dropped && !tc.discontinuity);

	/* The next frame is midnight, frame 0, with nothing skipped. */
	CHECK(oci_time_code(DAY_2026_12_03_NS + 86400000000000LL, 25, 1, true, &tc));
	CHECK(tc.hours == 0 && tc.minutes == 0 && tc.seconds == 0 && tc.n_frames == 0);
	CHECK(!tc.cnt_dropped && tc.discontinuity);

	/* 29.97 fps: a frame at .967 s is labeled 28, so the next one, at
	 * 1.000366667 s, skips 29. */
	CHECK(oci_time_code(DAY_2026_12_03_NS + 967000000, 30000, 1001, false, &tc));
	CHECK(tc.seconds == 0 && tc.n_frames == 28 && tc.counting_type == 5 && !tc.cnt_dropped);
	CHECK(oci_time_code(DAY_2026_12_03_NS + 1000366667, 30000, 1001, false, &tc));
	CHECK(tc.seconds == 1 && tc.n_frames == 0 && tc.cnt_dropped);

	/* A frame at .9677 s is labeled 29, so the next one skips nothing. */
	CHECK(oci_time_code(DAY_2026_12_03_NS + 967700000, 30000, 1001, false, &tc));
	CHECK(tc.n_frames == 29);
	CHECK(oci_time_code(DAY_2026_12_03_NS + 1001066667, 30000, 1001, false, &tc));
	CHECK(tc.n_frames == 0 && !tc.cnt_dropped);

	/* Rates that n_frames can't count. */
	CHECK(!oci_time_code(0, 0, 1, false, &tc));
	CHECK(!oci_time_code(0, 513, 1, false, &tc));
	CHECK(oci_time_code(0, 512, 1, false, &tc));
}

static void test_offset_tracker(void)
{
	struct oci_offset_tracker t = {0};

	oci_offset_tracker_update(&t, 5000000);
	CHECK(oci_offset_tracker_take_status(&t) == 0x9f);
	/* Slewing: under 1 ms per pairing. */
	oci_offset_tracker_update(&t, 5900000);
	CHECK(oci_offset_tracker_take_status(&t) == 0x9f);
	/* A step forward. */
	oci_offset_tracker_update(&t, 7000000);
	CHECK(oci_offset_tracker_take_status(&t) == 0xdf);
	CHECK(oci_offset_tracker_take_status(&t) == 0x9f);
	/* A step backward. */
	oci_offset_tracker_update(&t, -2000000);
	CHECK(oci_offset_tracker_take_status(&t) == 0xff);
	CHECK(oci_offset_tracker_take_status(&t) == 0x9f);
}

static void test_sei_h264(void)
{
	/* The same payload as test_st0604_payload, whose two zero bytes
	 * nothing needs to escape. */
	static const uint8_t want[] = {0x00, 0x00, 0x00, 0x01, 0x06, 0x05, 0x1c, 'M',  'I',  'S',  'P',  'm',
				       'i',  'c',  'r',  'o',  's',  'e',  'c',  't',  'i',  'm',  'e',  0x9f,
				       0x01, 0x23, 0xff, 0x45, 0x67, 0xff, 0x89, 0xab, 0xff, 0xcd, 0xef, 0x80};
	const struct oci_stamp stamp = {.status = 0x9f, .misp_us = 0x0123456789abcdefULL};
	uint8_t got[OCI_SEI_NAL_MAX];

	const size_t size = oci_sei_write(OCI_CODEC_H264, &stamp, got);
	check_bytes("h264 sei", got, size, want, sizeof(want));
}

static void test_sei_hevc(void)
{
	/* The MISP time's bytes are 00 00 00 01 00 00 00 00, but each pair of
	 * zeros is followed by ST 0604's 0xFF or by the next message's type,
	 * so nothing is escaped. The time_code is num_clock_ts 01,
	 * clock_timestamp_flag 1, units_field_based_flag 0, counting_type
	 * 00000, full_timestamp_flag 1, discontinuity_flag 0, cnt_dropped_flag
	 * 0, n_frames 000011000 (24), seconds 111011 (59), minutes 111011 (59),
	 * hours 10111 (23), time_offset_length 00000, then a 1 and four zeros:
	 * 01100000 01000000 11000111 01111101 11011100 00010000. */
	static const uint8_t want[] = {
		0x00, 0x00, 0x00, 0x01, 0x4e, 0x01,                         /* start code, prefix SEI */
		0x05, 0x1c,                                                 /* payloadType 5, payloadSize 28 */
		0xa8, 0x68, 0x7d, 0xd4, 0xd7, 0x59, 0x37, 0x58, 0xa5, 0xce, /* UUID */
		0xf0, 0x33, 0x8b, 0x65, 0x45, 0xf1,                         /* UUID */
		0x9f, 0x00, 0x00, 0xff, 0x00, 0x01, 0xff, 0x00, 0x00, 0xff, /* status, time */
		0x00, 0x00,                                                 /* time */
		0x88, 0x06,                                                 /* payloadType 136, payloadSize 6 */
		0x60, 0x40, 0xc7, 0x7d, 0xdc, 0x10,                         /* time_code */
		0x80,                                                       /* rbsp_trailing_bits */
	};
	struct oci_stamp stamp = {
		.status = 0x9f,
		.misp_us = 0x0000000100000000ULL,
		.has_time_code = true,
		.time_code = {.n_frames = 24, .seconds = 59, .minutes = 59, .hours = 23},
	};
	uint8_t got[OCI_SEI_NAL_MAX];

	size_t size = oci_sei_write(OCI_CODEC_HEVC, &stamp, got);
	check_bytes("hevc sei", got, size, want, sizeof(want));

	/* At midnight, frame 0, the time_code is 60 40 00 00 00 10, and its
	 * zeros are escaped. */
	static const uint8_t want_midnight[] = {0x88, 0x06, 0x60, 0x40, 0x00, 0x00, 0x03, 0x00, 0x10, 0x80};
	stamp.time_code = (struct oci_time_code){0};
	size = oci_sei_write(OCI_CODEC_HEVC, &stamp, got);
	check_bytes("hevc sei at midnight", got + size - sizeof(want_midnight), sizeof(want_midnight), want_midnight,
		    sizeof(want_midnight));
	CHECK(size == sizeof(want) + 1);
}

static void test_annexb(void)
{
	/* AUD, SPS, PPS, an existing SEI, then two IDR slices, with three- and
	 * four-byte start codes. */
	static const uint8_t au[] = {0x00, 0x00, 0x00, 0x01, 0x09, 0xf0, 0x00, 0x00, 0x00, 0x01, 0x67, 0x42,
				     0x00, 0x00, 0x01, 0x68, 0xce, 0x00, 0x00, 0x01, 0x06, 0x05, 0x80, 0x00,
				     0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x00, 0x00, 0x01, 0x65, 0x11};
	const struct oci_stamp stamp = {.status = 0x9f, .misp_us = 1};
	uint8_t sei[OCI_SEI_NAL_MAX];
	uint8_t out[sizeof(au) + OCI_SEI_NAL_MAX];
	size_t offset = 0;

	CHECK(oci_annexb_sei_offset(OCI_CODEC_H264, au, sizeof(au), &offset));
	CHECK(offset == 23); /* the zero_byte before the first IDR slice */

	const size_t sei_size = oci_sei_write(OCI_CODEC_H264, &stamp, sei);
	const size_t size = oci_annexb_stamp(OCI_CODEC_H264, &stamp, au, sizeof(au), out);
	CHECK(size == sizeof(au) + sei_size);
	check_bytes("annexb before", out, 23, au, 23);
	check_bytes("annexb sei", out + 23, sei_size, sei, sei_size);
	check_bytes("annexb after", out + 23 + sei_size, sizeof(au) - 23, au + 23, sizeof(au) - 23);

	/* No VCL NAL unit: nothing to stamp. */
	CHECK(!oci_annexb_sei_offset(OCI_CODEC_H264, au, 23, &offset));
	CHECK(oci_annexb_stamp(OCI_CODEC_H264, &stamp, au, 23, out) == 0);

	/* HEVC: VPS (32), then a TRAIL_R slice (1), three-byte start code. */
	static const uint8_t hevc[] = {0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0c, 0x00, 0x00, 0x01, 0x02, 0x01, 0xd0};
	CHECK(oci_annexb_sei_offset(OCI_CODEC_HEVC, hevc, sizeof(hevc), &offset));
	CHECK(offset == 7);
}

int main(void)
{
	test_st0604_payload();
	test_emulation_prevention();
	test_misp();
	test_time_code();
	test_offset_tracker();
	test_sei_h264();
	test_sei_hevc();
	test_annexb();

	if (failures) {
		fprintf(stderr, "%d failure(s)\n", failures);
		return 1;
	}
	printf("all unit tests passed\n");
	return 0;
}
