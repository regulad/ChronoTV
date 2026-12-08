// SPDX-License-Identifier: AGPL-3.0-or-later

/* Unit tests of the bitstream and time code, against values worked out by
 * hand, of the clock check's verdicts, and of the clock source's format.
 * check-ffmpeg.ps1 checks the same bitstream code against FFmpeg's parsers. */

#include "bitstream.h"
#include "clock-format.h"
#include "timestamp.h"
#include "timesync.h"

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
	uint8_t got[CHRONOTV_ST0604_PAYLOAD_SIZE];

	chronotv_st0604_payload(0x9f, 0x0123456789abcdefULL, got);
	check_bytes("st0604 payload", got, sizeof(got), want, sizeof(want));
}

static void test_emulation_prevention(void)
{
	static const uint8_t rbsp[] = {0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x02,
				       0x00, 0x00, 0x03, 0x00, 0x00, 0x04, 0x05, 0x00, 0x00};
	static const uint8_t want[] = {0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x00, 0x03, 0x02,
				       0x00, 0x00, 0x03, 0x03, 0x00, 0x00, 0x04, 0x05, 0x00, 0x00, 0x03};
	uint8_t got[sizeof(rbsp) * 3 / 2 + 1];

	const size_t size = chronotv_rbsp_to_ebsp(rbsp, sizeof(rbsp), got);
	check_bytes("emulation prevention", got, size, want, sizeof(want));
}

static void test_misp(void)
{
	CHECK(CHRONOTV_MISP_MINUS_POSIX_US == 28999918);
	CHECK(chronotv_misp_us(0) == 28999918);
	/* Microseconds are floored. */
	CHECK(chronotv_misp_us(1000000999) == 1000000 + 28999918);
	CHECK(chronotv_misp_us(DAY_2026_12_03_NS) == 1796256000000000ULL + 28999918);
}

static void test_time_code(void)
{
	struct chronotv_time_code tc;

	/* 23:59:59.960 at 25 fps: the last frame of the day. */
	CHECK(chronotv_time_code(DAY_2026_12_03_NS + 86399960000000LL, 25, 1, false, &tc));
	CHECK(tc.hours == 23 && tc.minutes == 59 && tc.seconds == 59 && tc.n_frames == 24);
	CHECK(tc.counting_type == 0 && !tc.cnt_dropped && !tc.discontinuity);

	/* The next frame is midnight, frame 0, with nothing skipped. */
	CHECK(chronotv_time_code(DAY_2026_12_03_NS + 86400000000000LL, 25, 1, true, &tc));
	CHECK(tc.hours == 0 && tc.minutes == 0 && tc.seconds == 0 && tc.n_frames == 0);
	CHECK(!tc.cnt_dropped && tc.discontinuity);

	/* 29.97 fps: a frame at .967 s is labeled 28, so the next one, at
	 * 1.000366667 s, skips 29. */
	CHECK(chronotv_time_code(DAY_2026_12_03_NS + 967000000, 30000, 1001, false, &tc));
	CHECK(tc.seconds == 0 && tc.n_frames == 28 && tc.counting_type == 5 && !tc.cnt_dropped);
	CHECK(chronotv_time_code(DAY_2026_12_03_NS + 1000366667, 30000, 1001, false, &tc));
	CHECK(tc.seconds == 1 && tc.n_frames == 0 && tc.cnt_dropped);

	/* A frame at .9677 s is labeled 29, so the next one skips nothing. */
	CHECK(chronotv_time_code(DAY_2026_12_03_NS + 967700000, 30000, 1001, false, &tc));
	CHECK(tc.n_frames == 29);
	CHECK(chronotv_time_code(DAY_2026_12_03_NS + 1001066667, 30000, 1001, false, &tc));
	CHECK(tc.n_frames == 0 && !tc.cnt_dropped);

	/* Rates that n_frames can't count. */
	CHECK(!chronotv_time_code(0, 0, 1, false, &tc));
	CHECK(!chronotv_time_code(0, 513, 1, false, &tc));
	CHECK(chronotv_time_code(0, 512, 1, false, &tc));
}

static void test_offset_tracker(void)
{
	struct chronotv_offset_tracker t = {0};

	chronotv_offset_tracker_update(&t, 5000000);
	CHECK(chronotv_offset_tracker_take_status(&t) == 0x9f);
	/* Slewing: under 1 ms per pairing. */
	chronotv_offset_tracker_update(&t, 5900000);
	CHECK(chronotv_offset_tracker_take_status(&t) == 0x9f);
	/* A step forward. */
	chronotv_offset_tracker_update(&t, 7000000);
	CHECK(chronotv_offset_tracker_take_status(&t) == 0xdf);
	CHECK(chronotv_offset_tracker_take_status(&t) == 0x9f);
	/* A step backward. */
	chronotv_offset_tracker_update(&t, -2000000);
	CHECK(chronotv_offset_tracker_take_status(&t) == 0xff);
	CHECK(chronotv_offset_tracker_take_status(&t) == 0x9f);
}

static void test_sei_h264(void)
{
	/* The same payload as test_st0604_payload, whose two zero bytes
	 * nothing needs to escape. */
	static const uint8_t want[] = {0x00, 0x00, 0x00, 0x01, 0x06, 0x05, 0x1c, 'M',  'I',  'S',  'P',  'm',
				       'i',  'c',  'r',  'o',  's',  'e',  'c',  't',  'i',  'm',  'e',  0x9f,
				       0x01, 0x23, 0xff, 0x45, 0x67, 0xff, 0x89, 0xab, 0xff, 0xcd, 0xef, 0x80};
	const struct chronotv_stamp stamp = {.status = 0x9f, .misp_us = 0x0123456789abcdefULL};
	uint8_t got[CHRONOTV_SEI_NAL_MAX];

	const size_t size = chronotv_sei_write(CHRONOTV_CODEC_H264, &stamp, got);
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
	struct chronotv_stamp stamp = {
		.status = 0x9f,
		.misp_us = 0x0000000100000000ULL,
		.has_time_code = true,
		.time_code = {.n_frames = 24, .seconds = 59, .minutes = 59, .hours = 23},
	};
	uint8_t got[CHRONOTV_SEI_NAL_MAX];

	size_t size = chronotv_sei_write(CHRONOTV_CODEC_HEVC, &stamp, got);
	check_bytes("hevc sei", got, size, want, sizeof(want));

	/* At midnight, frame 0, the time_code is 60 40 00 00 00 10, and its
	 * zeros are escaped. */
	static const uint8_t want_midnight[] = {0x88, 0x06, 0x60, 0x40, 0x00, 0x00, 0x03, 0x00, 0x10, 0x80};
	stamp.time_code = (struct chronotv_time_code){0};
	size = chronotv_sei_write(CHRONOTV_CODEC_HEVC, &stamp, got);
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
	const struct chronotv_stamp stamp = {.status = 0x9f, .misp_us = 1};
	uint8_t sei[CHRONOTV_SEI_NAL_MAX];
	uint8_t out[sizeof(au) + CHRONOTV_SEI_NAL_MAX];
	size_t offset = 0;

	CHECK(chronotv_annexb_sei_offset(CHRONOTV_CODEC_H264, au, sizeof(au), &offset));
	CHECK(offset == 23); /* the zero_byte before the first IDR slice */

	const size_t sei_size = chronotv_sei_write(CHRONOTV_CODEC_H264, &stamp, sei);
	const size_t size = chronotv_annexb_stamp(CHRONOTV_CODEC_H264, &stamp, au, sizeof(au), out);
	CHECK(size == sizeof(au) + sei_size);
	check_bytes("annexb before", out, 23, au, 23);
	check_bytes("annexb sei", out + 23, sei_size, sei, sei_size);
	check_bytes("annexb after", out + 23 + sei_size, sizeof(au) - 23, au + 23, sizeof(au) - 23);

	/* No VCL NAL unit: nothing to stamp. */
	CHECK(!chronotv_annexb_sei_offset(CHRONOTV_CODEC_H264, au, 23, &offset));
	CHECK(chronotv_annexb_stamp(CHRONOTV_CODEC_H264, &stamp, au, 23, out) == 0);

	/* HEVC: VPS (32), then a TRAIL_R slice (1), three-byte start code. */
	static const uint8_t hevc[] = {0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0c, 0x00, 0x00, 0x01, 0x02, 0x01, 0xd0};
	CHECK(chronotv_annexb_sei_offset(CHRONOTV_CODEC_HEVC, hevc, sizeof(hevc), &offset));
	CHECK(offset == 7);
}

static void test_timesync_problems(void)
{
	/* A standalone Windows as it ships: w32time starts on a trigger, syncs,
	 * stops, and polls once a week. */
	const struct chronotv_timesync_state stock = {
		.w32time_triggered = true,
		.poll_s = 604800,
	};
	/* regulad/dotfiles' w32time: resident, polling every 900 s. */
	const struct chronotv_timesync_state dotfiles = {
		.steered = true,
		.w32time_running = true,
		.w32time_automatic = true,
		.poll_s = 900,
	};
	struct chronotv_timesync_state s;

	CHECK(chronotv_timesync_problems(&stock) ==
	      (CHRONOTV_TIMESYNC_NOT_STEERED | CHRONOTV_TIMESYNC_TRIGGERED | CHRONOTV_TIMESYNC_NOT_AUTOMATIC |
	       CHRONOTV_TIMESYNC_POLL_TOO_LONG));
	CHECK(chronotv_timesync_problems(&dotfiles) == 0);

	/* Microsoft's high-accuracy profile polls every 64 s. */
	s = dotfiles;
	s.poll_s = 64;
	CHECK(chronotv_timesync_problems(&s) == 0);

	/* The limit itself passes. */
	s.poll_s = CHRONOTV_TIMESYNC_MAX_POLL_S;
	CHECK(chronotv_timesync_problems(&s) == 0);
	s.poll_s = CHRONOTV_TIMESYNC_MAX_POLL_S + 1;
	CHECK(chronotv_timesync_problems(&s) == CHRONOTV_TIMESYNC_POLL_TOO_LONG);

	/* Stock w32time caught mid-sync: steering, but it will stop again. */
	s = stock;
	s.steered = true;
	s.w32time_running = true;
	CHECK(chronotv_timesync_problems(&s) ==
	      (CHRONOTV_TIMESYNC_TRIGGERED | CHRONOTV_TIMESYNC_NOT_AUTOMATIC | CHRONOTV_TIMESYNC_POLL_TOO_LONG));

	/* Another client steers, with w32time stopped: its settings aren't
	 * ours to judge. */
	s = stock;
	s.steered = true;
	CHECK(chronotv_timesync_problems(&s) == 0);

	/* Nothing steers, however well w32time is set up. */
	s = dotfiles;
	s.steered = false;
	CHECK(chronotv_timesync_problems(&s) == CHRONOTV_TIMESYNC_NOT_STEERED);
}

static void test_timesync_advice(void)
{
	/* After the installer's ApplyClock: set up, running, not steering yet,
	 * as the operators' computers were on 2026-12-06. */
	const struct chronotv_timesync_state applied = {
		.w32time_running = true,
		.w32time_automatic = true,
		.poll_s = 64,
		.ntp_sources = CHRONOTV_TIMESYNC_UNKNOWN,
		.offset_us = CHRONOTV_TIMESYNC_UNKNOWN,
	};
	struct chronotv_timesync_state s = applied;

	/* Repair would change nothing, whoever sets the settings. */
	CHECK(chronotv_timesync_advice(&s) == CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED);
	s.policy_managed = true;
	CHECK(chronotv_timesync_advice(&s) == CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED);

	/* Steering: it passes. */
	s.steered = true;
	CHECK(chronotv_timesync_advice(&s) == CHRONOTV_TIMESYNC_ADVICE_NONE);

	/* The settings fail too: those come first. */
	s = applied;
	s.poll_s = 604800;
	CHECK(chronotv_timesync_advice(&s) == CHRONOTV_TIMESYNC_ADVICE_REPAIR);
	s.policy_managed = true;
	CHECK(chronotv_timesync_advice(&s) == CHRONOTV_TIMESYNC_ADVICE_MANAGED);

	/* Stopped, though set to start with Windows: Repair starts it. */
	s = applied;
	s.w32time_running = false;
	CHECK(chronotv_timesync_advice(&s) == CHRONOTV_TIMESYNC_ADVICE_REPAIR);

	CHECK(strcmp(chronotv_timesync_advice_name(CHRONOTV_TIMESYNC_ADVICE_NOT_SYNCED), "not-synced") == 0);
}

static void test_timesync_level(void)
{
	/* A clock that passes the check, 1 ms off, give or take 2.5 ms. */
	const struct chronotv_timesync_state passing = {
		.steered = true,
		.w32time_running = true,
		.w32time_automatic = true,
		.poll_s = 64,
		.offset_us = 1000,
		.roundtrip_us = 5000,
	};
	struct chronotv_timesync_state s = passing;

	/* 3.5 ms against half a 60 fps frame, 8.33 ms. */
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_GOOD);

	/* The edges at 60 fps, in twice the error, 2 * offset + round trip,
	 * against a frame, 16666.67 us: under it is good, and under twice it
	 * fair. */
	s.offset_us = 0;
	s.roundtrip_us = 16666;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_GOOD);
	s.roundtrip_us = 16667;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_FAIR);
	s.roundtrip_us = 33333;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_FAIR);
	s.roundtrip_us = 33334;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_BAD);

	/* A frame at 59.94 fps is longer, 16683.35 us. */
	s.roundtrip_us = 16680;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_FAIR);
	CHECK(chronotv_timesync_level(&s, 60000, 1001) == CHRONOTV_TIMESYNC_LEVEL_GOOD);

	/* The offset counts in full: 214 ms off, as Windows Time slewed out
	 * after a boot (AGENTS.md, The bitstream contract). */
	s = passing;
	s.offset_us = 214000;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_BAD);
	/* Too large to multiply. */
	s.offset_us = INT64_MAX / 2;
	CHECK(chronotv_timesync_level(&s, 240, 1) == CHRONOTV_TIMESYNC_LEVEL_BAD);

	/* Failing the check is red, whatever the figures, but for a Windows
	 * Time that's set up and hasn't synced yet, which is blue. */
	s = passing;
	s.steered = false;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_INFO);
	s.w32time_running = false;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_BAD);
	s = passing;
	s.steered = false;
	s.poll_s = 604800;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_BAD);

	/* Nothing to judge by: a figure, or the frame rate. */
	s = passing;
	s.roundtrip_us = CHRONOTV_TIMESYNC_UNKNOWN;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_UNKNOWN);
	s = passing;
	s.offset_us = CHRONOTV_TIMESYNC_UNKNOWN;
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_UNKNOWN);
	s = passing;
	CHECK(chronotv_timesync_level(&s, 0, 1) == CHRONOTV_TIMESYNC_LEVEL_UNKNOWN);
	CHECK(chronotv_timesync_level(&s, 60, 0) == CHRONOTV_TIMESYNC_LEVEL_UNKNOWN);
	/* Another client steers, with w32time stopped: it passes, Windows Time
	 * publishes nothing, and it's blue. */
	s = (struct chronotv_timesync_state){
		.steered = true,
		.offset_us = CHRONOTV_TIMESYNC_UNKNOWN,
		.roundtrip_us = CHRONOTV_TIMESYNC_UNKNOWN,
	};
	CHECK(chronotv_timesync_level(&s, 60, 1) == CHRONOTV_TIMESYNC_LEVEL_INFO);
}

static void test_timesync_figures(void)
{
	/* "1234.0" MU "s " PLUS-MINUS " 8.2ms", in UTF-8: the offset in
	 * microseconds, half the round trip in milliseconds, each to a tenth. */
	static const char want[] = "1234.0\xCE\xBC"
				   "s \xC2\xB1 8.2ms";
	static const char small[] = "40.0\xCE\xBC"
				    "s \xC2\xB1 0.1ms";
	struct chronotv_timesync_state s = {.offset_us = 1234, .roundtrip_us = 16400};
	char got[CHRONOTV_TIMESYNC_FIGURES_SIZE];

	CHECK(chronotv_timesync_figures(&s, got));
	check_bytes("figures", (const uint8_t *)got, strlen(got), (const uint8_t *)want, sizeof(want) - 1);
	s.offset_us = 40;
	s.roundtrip_us = 200;
	CHECK(chronotv_timesync_figures(&s, got));
	check_bytes("small figures", (const uint8_t *)got, strlen(got), (const uint8_t *)small, sizeof(small) - 1);

	/* The longest figures fit. */
	s.offset_us = INT64_MAX;
	s.roundtrip_us = INT64_MAX;
	CHECK(chronotv_timesync_figures(&s, got));
	CHECK(strlen(got) < CHRONOTV_TIMESYNC_FIGURES_SIZE - 1);

	s.roundtrip_us = CHRONOTV_TIMESYNC_UNKNOWN;
	CHECK(!chronotv_timesync_figures(&s, got));
	CHECK(got[0] == '\0');
}

/* The sources of a running w32time with this Type and NtpServer. */
static uint32_t sources_of(const wchar_t *type, const wchar_t *ntp_server)
{
	struct chronotv_timesync_state s = {.steered = true, .w32time_running = true};

	wcscpy_s(s.type, sizeof(s.type) / sizeof(s.type[0]), type);
	wcscpy_s(s.ntp_server, CHRONOTV_TIMESYNC_NTP_SERVER_MAX, ntp_server);
	return chronotv_timesync_sources(&s);
}

static void test_timesync_sources(void)
{
	struct chronotv_timesync_state s = {0};
	char names[CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE];

	/* Windows' defaults (Microsoft Learn). */
	CHECK(sources_of(L"NTP", L"time.windows.com,0x9") == CHRONOTV_TIMESYNC_SOURCE_MICROSOFT);
	CHECK(sources_of(L"NTP", L"time.windows.com,0x1") == CHRONOTV_TIMESYNC_SOURCE_MICROSOFT);
	/* Names ignore case and may end with the root's dot. */
	CHECK(sources_of(L"ntp", L"TIME.Windows.COM.,0x8") == CHRONOTV_TIMESYNC_SOURCE_MICROSOFT);
	CHECK(sources_of(L"NTP", L"time.cloudflare.com") == CHRONOTV_TIMESYNC_SOURCE_CLOUDFLARE);

	/* The pool's numbered, country and vendor zones. */
	CHECK(sources_of(L"NTP", L"0.pool.ntp.org,0x9  1.pool.ntp.org,0x9\t2.pool.ntp.org,0x9") ==
	      CHRONOTV_TIMESYNC_SOURCE_NTP_POOL);
	CHECK(sources_of(L"NTP", L"pool.ntp.org 0.ch.pool.ntp.org 2.debian.pool.ntp.org") ==
	      CHRONOTV_TIMESYNC_SOURCE_NTP_POOL);
	CHECK(sources_of(L"NTP", L"notpool.ntp.org") == CHRONOTV_TIMESYNC_SOURCE_OTHER);

	/* NIST's UTC servers, not its UT1 or keyed ones. */
	CHECK(sources_of(L"NTP", L"time.nist.gov,0x8 time-a-g.nist.gov time-e-wwv.nist.gov") ==
	      CHRONOTV_TIMESYNC_SOURCE_NIST);
	CHECK(sources_of(L"NTP", L"ut1-wwv.nist.gov") == CHRONOTV_TIMESYNC_SOURCE_OTHER);
	CHECK(sources_of(L"NTP", L"ntp-b.nist.gov") == CHRONOTV_TIMESYNC_SOURCE_OTHER);
	CHECK(sources_of(L"NTP", L"timex.nist.gov") == CHRONOTV_TIMESYNC_SOURCE_OTHER);

	/* A lookalike, an organization's server, and an address, even one of
	 * Cloudflare's. */
	CHECK(sources_of(L"NTP", L"time.windows.com.example.net,0x9") == CHRONOTV_TIMESYNC_SOURCE_OTHER);
	CHECK(sources_of(L"NTP", L"ntp.corp.example,0x9 time.windows.com,0x9") ==
	      (CHRONOTV_TIMESYNC_SOURCE_OTHER | CHRONOTV_TIMESYNC_SOURCE_MICROSOFT));
	CHECK(sources_of(L"NTP", L"162.159.200.1") == CHRONOTV_TIMESYNC_SOURCE_OTHER);

	/* No peers. */
	CHECK(sources_of(L"NTP", L"") == 0);
	CHECK(sources_of(L"NTP", L"   ") == 0);
	CHECK(sources_of(L"NoSync", L"time.windows.com,0x9") == 0);

	/* The domain hierarchy, alone or with NtpServer. */
	CHECK(sources_of(L"NT5DS", L"time.windows.com,0x9") == CHRONOTV_TIMESYNC_SOURCE_DOMAIN);
	CHECK(sources_of(L"AllSync", L"time.windows.com,0x9") ==
	      (CHRONOTV_TIMESYNC_SOURCE_DOMAIN | CHRONOTV_TIMESYNC_SOURCE_MICROSOFT));

	/* Another client steers, with w32time stopped. */
	s.steered = true;
	wcscpy_s(s.type, sizeof(s.type) / sizeof(s.type[0]), L"NTP");
	wcscpy_s(s.ntp_server, CHRONOTV_TIMESYNC_NTP_SERVER_MAX, L"time.windows.com,0x9");
	CHECK(chronotv_timesync_sources(&s) == CHRONOTV_TIMESYNC_SOURCE_THIRD_PARTY);
	/* Stock w32time between its syncs: what it will sync from. */
	s.steered = false;
	CHECK(chronotv_timesync_sources(&s) == CHRONOTV_TIMESYNC_SOURCE_MICROSOFT);

	CHECK(chronotv_timesync_sources_public(CHRONOTV_TIMESYNC_SOURCE_MICROSOFT | CHRONOTV_TIMESYNC_SOURCE_NTP_POOL));
	CHECK(!chronotv_timesync_sources_public(0));
	CHECK(!chronotv_timesync_sources_public(CHRONOTV_TIMESYNC_SOURCE_DOMAIN | CHRONOTV_TIMESYNC_SOURCE_MICROSOFT));
	CHECK(!chronotv_timesync_sources_public(CHRONOTV_TIMESYNC_SOURCE_THIRD_PARTY));

	CHECK(strcmp(chronotv_timesync_source_names(0, names), "none") == 0);
	CHECK(strcmp(chronotv_timesync_source_names(
			     CHRONOTV_TIMESYNC_SOURCE_NTP_POOL | CHRONOTV_TIMESYNC_SOURCE_MICROSOFT, names),
		     "microsoft+ntp-pool") == 0);
	/* Every name at once fits. */
	CHECK(strcmp(chronotv_timesync_source_names(0x7f, names),
		     "microsoft+cloudflare+ntp-pool+nist+domain+other+third-party") == 0);

	/* A name outside ASCII never passes for a service's. U+0130, capital I
	 * with dot above, lowercases to i in some locales. */
	wchar_t lookalike[32];
	swprintf(lookalike, sizeof(lookalike) / sizeof(lookalike[0]), L"t%lcme.windows.com", (wchar_t)0x130);
	CHECK(sources_of(L"NTP", lookalike) == CHRONOTV_TIMESYNC_SOURCE_OTHER);
}

/* Whether ApplyClock gives Windows Time Cloudflare's server, under this Type
 * and NtpServer. */
static bool replaceable(const wchar_t *type, const wchar_t *ntp_server)
{
	struct chronotv_timesync_state s = {0};

	wcscpy_s(s.type, sizeof(s.type) / sizeof(s.type[0]), type);
	wcscpy_s(s.ntp_server, CHRONOTV_TIMESYNC_NTP_SERVER_MAX, ntp_server);
	return chronotv_timesync_server_replaceable(&s);
}

static void test_timesync_server_replaceable(void)
{
	/* Windows' default, the other public services, Cloudflare's own, and
	 * none at all. */
	CHECK(replaceable(L"NTP", L"time.windows.com,0x9"));
	CHECK(replaceable(L"ntp", L"0.pool.ntp.org,0x9 1.pool.ntp.org,0x9"));
	CHECK(replaceable(L"NTP", L"time.nist.gov time.windows.com,0x8"));
	CHECK(replaceable(L"NTP", CHRONOTV_TIMESYNC_SERVER));
	CHECK(replaceable(L"NTP", L""));

	/* An organization's server, alone or among public ones, and an address. */
	CHECK(!replaceable(L"NTP", L"ntp.corp.example,0x9"));
	CHECK(!replaceable(L"NTP", L"ntp.corp.example,0x9 time.windows.com,0x9"));
	CHECK(!replaceable(L"NTP", L"162.159.200.1"));

	/* The domain hierarchy, alone or with NtpServer; no sync at all; and a
	 * Type that couldn't be read. */
	CHECK(!replaceable(L"NT5DS", L"time.windows.com,0x9"));
	CHECK(!replaceable(L"AllSync", L"time.windows.com,0x9"));
	CHECK(!replaceable(L"NoSync", L"time.windows.com,0x9"));
	CHECK(!replaceable(L"", L"time.windows.com,0x9"));

	/* What it gives is Cloudflare's, by name. */
	CHECK(sources_of(L"NTP", CHRONOTV_TIMESYNC_SERVER) == CHRONOTV_TIMESYNC_SOURCE_CLOUDFLARE);
}

/* A clock that passes the check, with Windows Time keeping it under Type NTP
 * from ntp_server: Microsoft's high-accuracy profile, as ApplyClock leaves
 * it. */
static struct chronotv_timesync_state passing(const wchar_t *ntp_server)
{
	struct chronotv_timesync_state s = {
		.steered = true,
		.w32time_running = true,
		.w32time_automatic = true,
		.poll_s = 64,
	};

	wcscpy_s(s.type, sizeof(s.type) / sizeof(s.type[0]), L"NTP");
	wcscpy_s(s.ntp_server, CHRONOTV_TIMESYNC_NTP_SERVER_MAX, ntp_server);
	return s;
}

static void test_timesync_server_offered(void)
{
	struct chronotv_timesync_state s;

	/* An upgrade from a version that left Windows' own server, or another
	 * public service; and none at all. */
	s = passing(L"time.windows.com,0x9");
	CHECK(chronotv_timesync_server_offered(&s));
	s = passing(L"0.pool.ntp.org,0x9 time.cloudflare.com,0x9");
	CHECK(chronotv_timesync_server_offered(&s));
	s = passing(L"");
	CHECK(chronotv_timesync_server_offered(&s));

	/* Cloudflare's alone already, whatever its flags or case. */
	s = passing(CHRONOTV_TIMESYNC_SERVER);
	CHECK(!chronotv_timesync_server_offered(&s));
	s = passing(L"TIME.Cloudflare.com.,0x8");
	CHECK(!chronotv_timesync_server_offered(&s));

	/* An organization's server, or the domain hierarchy. */
	s = passing(L"ntp.corp.example,0x9");
	CHECK(!chronotv_timesync_server_offered(&s));
	s = passing(L"time.windows.com,0x9");
	wcscpy_s(s.type, sizeof(s.type) / sizeof(s.type[0]), L"NT5DS");
	CHECK(!chronotv_timesync_server_offered(&s));

	/* Group Policy sets it. */
	s = passing(L"time.windows.com,0x9");
	s.policy_managed = true;
	CHECK(!chronotv_timesync_server_offered(&s));

	/* The clock fails the check, where ApplyClock gives Cloudflare's server
	 * itself; or another client keeps it, with Windows Time stopped. */
	s = passing(L"time.windows.com,0x9");
	s.poll_s = 604800;
	CHECK(!chronotv_timesync_server_offered(&s));
	s = passing(L"time.windows.com,0x9");
	s.w32time_running = false;
	CHECK(chronotv_timesync_problems(&s) == 0);
	CHECK(!chronotv_timesync_server_offered(&s));
}

/* Whether NtpServer redacts to want. */
static bool redacts_to(const wchar_t *ntp_server, const char *want)
{
	char got[CHRONOTV_TIMESYNC_NTP_SERVER_MAX];

	if (!chronotv_timesync_ntp_server_redacted(ntp_server, got, sizeof(got)))
		return false;
	if (strcmp(got, want) != 0) {
		fprintf(stderr, "redacted \"%ls\": got \"%s\", want \"%s\"\n", ntp_server, got, want);
		return false;
	}
	return true;
}

static void test_timesync_redaction(void)
{
	char small[24];

	CHECK(redacts_to(L"time.windows.com,0x9", "time.windows.com,0x9"));
	CHECK(redacts_to(L"0.pool.ntp.org,0x9  1.pool.ntp.org,0x9", "0.pool.ntp.org,0x9 1.pool.ntp.org,0x9"));
	/* Public names are rebuilt: lowercase, without the root's dot, flags
	 * reformatted. */
	CHECK(redacts_to(L"TIME.Cloudflare.COM.,0X08 time.nist.gov", "time.cloudflare.com,0x8 time.nist.gov"));
	/* Everything else is a sentinel, flags and all. */
	CHECK(redacts_to(L"ntp.corp.example,0x9 time.windows.com,0x9", "other time.windows.com,0x9"));
	CHECK(redacts_to(L"10.0.0.1,0x8 ut1-wwv.nist.gov", "other other"));
	/* Text that isn't flags isn't copied. */
	CHECK(redacts_to(L"time.windows.com,acme-corp", "time.windows.com,0xac"));
	CHECK(redacts_to(L"time.windows.com,xyz", "time.windows.com"));
	CHECK(redacts_to(L"", ""));
	CHECK(redacts_to(L"  ", ""));

	/* What doesn't fit is left off, a whole peer at a time. */
	CHECK(!chronotv_timesync_ntp_server_redacted(L"time.windows.com,0x9 time.cloudflare.com", small,
						     sizeof(small)));
	CHECK(strcmp(small, "time.windows.com,0x9") == 0);
	CHECK(!chronotv_timesync_ntp_server_redacted(L"x", small, 0));
}

/* 2026-12-08T21:04:05.117999999Z, a Tuesday: 1796763845 s after 1970-01-01. */
#define CLOCK_INSTANT_NS (1796763845LL * 1000000000 + 117999999)

static bool formats_to(const char *format, const char *want)
{
	char got[128];

	if (!chronotv_clock_format(format, CLOCK_INSTANT_NS, got, sizeof(got))) {
		fprintf(stderr, "clock format \"%s\": refused, want \"%s\"\n", format, want);
		return false;
	}
	if (strcmp(got, want) != 0) {
		fprintf(stderr, "clock format \"%s\": got \"%s\", want \"%s\"\n", format, got, want);
		return false;
	}
	return true;
}

static void test_clock_format(void)
{
	char small[8];

	CHECK(formats_to(CHRONOTV_CLOCK_DEFAULT_FORMAT, "2026-12-08 21:04:05.117Z"));
	/* GNU date's %N: nanoseconds, truncated to a width, zeros past 9. */
	CHECK(formats_to("%N", "117999999"));
	CHECK(formats_to("%1N|%3N|%6N|%0N", "1|117|117999|117999999"));
	CHECK(formats_to("%12N", "117999999000"));
	CHECK(formats_to("%s", "1796763845"));
	/* UTC, as `date -u` writes it, not the local zone. */
	CHECK(formats_to("%z %:z %Z", "+0000 +00:00 UTC"));
	/* The C runtime's directives, in the "C" locale, and its # flag. */
	CHECK(formats_to("%a %b %#d %j", "Tue Dec 8 342"));
	CHECK(formats_to("100%% at %H%%N", "100% at 21%N"));
	/* UTF-8 text around the directives. */
	CHECK(formats_to("Zeit \xc2\xb7 %H:%M \xe2\x8c\x9a", "Zeit \xc2\xb7 21:04 \xe2\x8c\x9a"));
	CHECK(formats_to("", ""));

	/* Refused, without ending the process: directives the C runtime doesn't
	 * know, a width on one that takes none, and a % at the end. */
	CHECK(!chronotv_clock_format("%Q", CLOCK_INSTANT_NS, small, sizeof(small)) && !small[0]);
	CHECK(!chronotv_clock_format("%5d", CLOCK_INSTANT_NS, small, sizeof(small)));
	CHECK(!chronotv_clock_format("%H%", CLOCK_INSTANT_NS, small, sizeof(small)));
	/* What doesn't fit, and times before 1970. */
	CHECK(!chronotv_clock_format("%Y-%m-%d", CLOCK_INSTANT_NS, small, sizeof(small)) && !small[0]);
	CHECK(!chronotv_clock_format("%Y", -1, small, sizeof(small)));
	CHECK(chronotv_clock_format("%Y", 0, small, sizeof(small)) && strcmp(small, "1970") == 0);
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
	test_timesync_problems();
	test_timesync_advice();
	test_timesync_level();
	test_timesync_figures();
	test_timesync_sources();
	test_timesync_server_replaceable();
	test_timesync_server_offered();
	test_timesync_redaction();
	test_clock_format();

	if (failures) {
		fprintf(stderr, "%d failure(s)\n", failures);
		return 1;
	}
	printf("all unit tests passed\n");
	return 0;
}
