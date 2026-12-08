// SPDX-License-Identifier: AGPL-3.0-or-later

/* Stamps every access unit of an Annex B elementary stream, as the plugin
 * stamps OBS's packets, so that FFmpeg can check the result
 * (check-ffmpeg.ps1). Access units are split at their AUDs, so the stream
 * needs them (x264 and x265's aud=1). Access unit k, in decode order, is
 * stamped with the time start + k frames, and gets a discontinuity, as after
 * a backward clock step, if k is the given index. For each access unit it
 * prints what it wrote:
 *
 *   status misp_us hours minutes seconds n_frames counting_type discontinuity cnt_dropped
 *
 * with the time_code fields only for HEVC.
 *
 * Usage: stamp-file h264|hevc IN OUT FPS_NUM FPS_DEN START_UTC_NS DISCONTINUITY_INDEX */

#include "bitstream.h"
#include "timestamp.h"

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static uint8_t *read_file(const char *path, size_t *size)
{
	FILE *f = fopen(path, "rb");
	uint8_t *data = NULL;
	long length;

	if (!f)
		return NULL;
	if (fseek(f, 0, SEEK_END) == 0 && (length = ftell(f)) >= 0 && fseek(f, 0, SEEK_SET) == 0) {
		data = malloc((size_t)length);
		if (data && fread(data, 1, (size_t)length, f) != (size_t)length) {
			free(data);
			data = NULL;
		}
		*size = (size_t)length;
	}
	fclose(f);
	return data;
}

static bool is_aud(enum chronotv_codec codec, uint8_t header)
{
	return codec == CHRONOTV_CODEC_H264 ? (header & 0x1f) == 9 : ((header >> 1) & 0x3f) == 35;
}

/* The offset of the next AUD's start code at or after from, or size. */
static size_t next_aud(enum chronotv_codec codec, const uint8_t *data, size_t size, size_t from)
{
	for (size_t i = from; i + 3 < size; i++) {
		if (data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 && is_aud(codec, data[i + 3]))
			return i > from && data[i - 1] == 0 ? i - 1 : i;
	}
	return size;
}

int main(int argc, char **argv)
{
	if (argc != 8) {
		fprintf(stderr, "usage: %s h264|hevc IN OUT FPS_NUM FPS_DEN START_UTC_NS DISCONTINUITY_INDEX\n",
			argv[0]);
		return 2;
	}

	const enum chronotv_codec codec = strcmp(argv[1], "hevc") == 0 ? CHRONOTV_CODEC_HEVC : CHRONOTV_CODEC_H264;
	const uint32_t fps_num = (uint32_t)strtoul(argv[4], NULL, 10);
	const uint32_t fps_den = (uint32_t)strtoul(argv[5], NULL, 10);
	const int64_t start_ns = strtoll(argv[6], NULL, 10);
	const long long discontinuity_index = strtoll(argv[7], NULL, 10);

	size_t size = 0;
	uint8_t *data = read_file(argv[2], &size);
	if (!data) {
		fprintf(stderr, "can't read %s\n", argv[2]);
		return 1;
	}

	FILE *out = fopen(argv[3], "wb");
	uint8_t *stamped = malloc(size + CHRONOTV_SEI_NAL_MAX);
	if (!out || !stamped) {
		fprintf(stderr, "can't write %s\n", argv[3]);
		return 1;
	}

	size_t begin = next_aud(codec, data, size, 0);
	if (begin > 0)
		fwrite(data, 1, begin, out);

	for (long long k = 0; begin < size; k++) {
		/* Skip this AUD's own start code before looking for the next. */
		const size_t end = next_aud(codec, data, size, begin + 4);
		const bool discontinuity = k == discontinuity_index;
		const int64_t utc_ns = start_ns + (int64_t)(k * fps_den * 1000000000LL / fps_num);
		struct chronotv_stamp stamp = {
			.status = CHRONOTV_STATUS_NORMAL |
				  (discontinuity ? CHRONOTV_STATUS_DISCONTINUITY | CHRONOTV_STATUS_REVERSE : 0),
			.misp_us = chronotv_misp_us(utc_ns),
		};

		if (codec == CHRONOTV_CODEC_HEVC)
			stamp.has_time_code =
				chronotv_time_code(utc_ns, fps_num, fps_den, discontinuity, &stamp.time_code);

		const size_t n = chronotv_annexb_stamp(codec, &stamp, data + begin, end - begin, stamped);
		if (n == 0) {
			fprintf(stderr, "access unit %lld has no VCL NAL unit\n", k);
			return 1;
		}
		fwrite(stamped, 1, n, out);

		printf("%u %" PRIu64, stamp.status, stamp.misp_us);
		if (stamp.has_time_code) {
			const struct chronotv_time_code *tc = &stamp.time_code;

			printf(" %u %u %u %u %u %d %d", tc->hours, tc->minutes, tc->seconds, tc->n_frames,
			       tc->counting_type, tc->discontinuity, tc->cnt_dropped);
		}
		printf("\n");
		begin = end;
	}

	fclose(out);
	free(stamped);
	free(data);
	return 0;
}
