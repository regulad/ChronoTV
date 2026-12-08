// SPDX-License-Identifier: AGPL-3.0-or-later

#include "timestamp.h"

#define NS_PER_S 1000000000LL
#define S_PER_DAY 86400LL

static int64_t floor_div(int64_t a, int64_t b)
{
	const int64_t q = a / b;

	return (a % b != 0 && (a < 0) != (b < 0)) ? q - 1 : q;
}

uint64_t chronotv_misp_us(int64_t utc_ns)
{
	return (uint64_t)(floor_div(utc_ns, 1000) + CHRONOTV_MISP_MINUS_POSIX_US);
}

bool chronotv_time_code(int64_t utc_ns, uint32_t fps_num, uint32_t fps_den, bool discontinuity,
			struct chronotv_time_code *tc)
{
	if (fps_num == 0 || fps_den == 0)
		return false;

	/* The largest n_frames at this rate: ceil(fps) - 1. */
	const uint64_t max_n = ((uint64_t)fps_num + fps_den - 1) / fps_den - 1;
	if (max_n > 511)
		return false;

	const int64_t seconds = floor_div(utc_ns, NS_PER_S);
	const int64_t time_of_day = seconds - floor_div(seconds, S_PER_DAY) * S_PER_DAY;

	/* The position within the second in units of 1 / (fps_den * 1e9) of a
	 * frame, so that frame boundaries are exact: a frame is fps_den * 1e9
	 * units, a second fps_num * 1e9. With 32-bit rates, none of these, nor
	 * position + second, can reach 2^64. */
	const uint64_t frame = (uint64_t)fps_den * NS_PER_S;
	const uint64_t second = (uint64_t)fps_num * NS_PER_S;
	const uint64_t position = (uint64_t)(utc_ns - seconds * NS_PER_S) * fps_num;
	const uint64_t n = position / frame;

	tc->n_frames = (uint16_t)n;
	tc->seconds = (uint8_t)(time_of_day % 60);
	tc->minutes = (uint8_t)(time_of_day / 60 % 60);
	tc->hours = (uint8_t)(time_of_day / 3600);
	tc->discontinuity = discontinuity;

	/* Labels come from the time, so at a rate that isn't a whole number
	 * of frames per second, some second has one frame fewer and its last
	 * value is skipped: counting_type 5, "dropping of unspecified
	 * individual n_frames count values". At a whole rate, none are:
	 * counting_type 0. Within a second, the frame before this one is
	 * always n - 1; a value is skipped only when this is the second's
	 * first frame and the previous frame, a frame earlier in the previous
	 * second, wasn't labeled max_n. Below one frame per second, frames
	 * don't share seconds, and nothing is skipped. */
	tc->counting_type = fps_num % fps_den == 0 ? 0 : 5;
	tc->cnt_dropped = n == 0 && second >= frame && (position + second - frame) / frame < max_n;
	return true;
}

void chronotv_offset_tracker_update(struct chronotv_offset_tracker *tracker, int64_t offset_ns)
{
	if (tracker->have_offset) {
		const int64_t step = offset_ns - tracker->offset_ns;

		if (step > CHRONOTV_DISCONTINUITY_NS)
			tracker->pending |= CHRONOTV_STATUS_DISCONTINUITY;
		else if (step < -CHRONOTV_DISCONTINUITY_NS)
			tracker->pending |= CHRONOTV_STATUS_DISCONTINUITY | CHRONOTV_STATUS_REVERSE;
	}
	tracker->have_offset = true;
	tracker->offset_ns = offset_ns;
}

uint8_t chronotv_offset_tracker_take_status(struct chronotv_offset_tracker *tracker)
{
	const uint8_t status = CHRONOTV_STATUS_NORMAL | tracker->pending;

	tracker->pending = 0;
	return status;
}
