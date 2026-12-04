// SPDX-License-Identifier: AGPL-3.0-or-later

/* Hooks OBS's stream output and stamps every video packet it sends (AGENTS.md,
 * "The hook"). The frontend's events run on the UI thread, which alone
 * hooks and unhooks; the packet callback runs on the output's interleave
 * thread, which alone touches a hook's tracker. */

#include "bitstream.h"
#include "clock.h"
#include "timestamp.h"
#include "timesync-warning.h"

#include <obs-frontend-api.h>
#include <obs-module.h>
#include <plugin-support.h>

OBS_DECLARE_MODULE()
OBS_MODULE_USE_DEFAULT_LOCALE(PLUGIN_NAME, "en-US")

struct hook {
	obs_output_t *output; /* a strong reference */
	struct oci_offset_tracker tracker;
	bool warned_codec;
	bool warned_timing;
	bool warned_slice;
	bool warned_clock;
};

static struct hook *current;

static bool packet_codec(const struct encoder_packet *pkt, enum oci_codec *codec, const char **name)
{
	*name = pkt->encoder ? obs_encoder_get_codec(pkt->encoder) : NULL;
	if (!*name)
		return false;
	if (strcmp(*name, "h264") == 0)
		*codec = OCI_CODEC_H264;
	else if (strcmp(*name, "hevc") == 0)
		*codec = OCI_CODEC_HEVC;
	else
		return false;
	return true;
}

static void stamp_packet(obs_output_t *output, struct encoder_packet *pkt, struct encoder_packet_time *pkt_time,
			 void *param)
{
	struct hook *hook = param;
	enum oci_codec codec;
	const char *name;
	int64_t offset_ns;
	size_t sei_offset;

	UNUSED_PARAMETER(output);

	if (pkt->type != OBS_ENCODER_VIDEO || !pkt->data || !pkt->size)
		return;

	if (!packet_codec(pkt, &codec, &name)) {
		if (!hook->warned_codec)
			obs_log(LOG_WARNING, "not stamping video encoded as %s: only H.264 and HEVC are stamped",
				name ? name : "an unknown codec");
		hook->warned_codec = true;
		return;
	}

	/* libobs passes no timing when it finds none for the packet's PTS. */
	if (!pkt_time) {
		if (!hook->warned_timing)
			obs_log(LOG_WARNING, "a video packet came without its render time, and isn't stamped");
		hook->warned_timing = true;
		return;
	}

	if (!oci_annexb_sei_offset(codec, pkt->data, pkt->size, &sei_offset)) {
		if (!hook->warned_slice)
			obs_log(LOG_WARNING, "a video packet has no Annex B slice to stamp");
		hook->warned_slice = true;
		return;
	}

	/* Paired on every frame: a few microseconds of work, which follows the
	 * system clock as NTP or an operator moves it. A failed pairing keeps
	 * the last offset. */
	if (oci_clock_offset(&offset_ns)) {
		oci_offset_tracker_update(&hook->tracker, offset_ns);
	} else if (!hook->warned_clock) {
		obs_log(LOG_WARNING, "couldn't pair the clocks within %d ns; keeping the last offset",
			OCI_CLOCK_MAX_BRACKET_NS);
		hook->warned_clock = true;
	}
	if (!hook->tracker.have_offset)
		return;

	const int64_t utc_ns = (int64_t)pkt_time->cts + hook->tracker.offset_ns;
	struct oci_stamp stamp = {
		.status = oci_offset_tracker_take_status(&hook->tracker),
		.misp_us = oci_misp_us(utc_ns),
	};

	if (codec == OCI_CODEC_HEVC) {
		const struct video_output_info *info = video_output_get_info(obs_encoder_video(pkt->encoder));

		if (info)
			stamp.has_time_code = oci_time_code(utc_ns, info->fps_num, info->fps_den,
							    (stamp.status & OCI_STATUS_DISCONTINUITY) != 0,
							    &stamp.time_code);
	}

	/* The packet's data is shared with every other output of its encoder,
	 * so it is replaced, never written: one block holding the reference
	 * count libobs expects, then the stamped access unit. libobs frees it
	 * with obs_encoder_packet_release(). add_caption() in
	 * libobs/obs-output.c replaces a packet the same way. */
	long *block = bmalloc(sizeof(long) + pkt->size + OCI_SEI_NAL_MAX);
	uint8_t *data = (uint8_t *)(block + 1);
	const size_t size = oci_annexb_stamp(codec, &stamp, pkt->data, pkt->size, data);
	struct encoder_packet backup = *pkt;

	if (!size) {
		bfree(block);
		return;
	}
	*block = 1;
	obs_encoder_packet_release(pkt);
	*pkt = backup;
	pkt->data = data;
	pkt->size = size;
}

static void unhook(void)
{
	if (!current)
		return;
	/* libobs calls packet callbacks holding the mutex that removing one
	 * takes, so none is running once this returns. */
	obs_output_remove_packet_callback(current->output, stamp_packet, current);
	obs_log(LOG_INFO, "stopped stamping output '%s'", obs_output_get_name(current->output));
	obs_output_release(current->output);
	bfree(current);
	current = NULL;
}

static void hook_streaming_output(void)
{
	obs_output_t *output = obs_frontend_get_streaming_output();

	if (!output)
		return;
	if (current && current->output == output) {
		obs_output_release(output);
		return;
	}
	unhook();

	current = bzalloc(sizeof(*current));
	current->output = output;
	obs_output_add_packet_callback(output, stamp_packet, current);
	obs_log(LOG_INFO, "stamping output '%s'", obs_output_get_name(output));
}

static void on_frontend_event(enum obs_frontend_event event, void *param)
{
	UNUSED_PARAMETER(param);

	switch (event) {
	case OBS_FRONTEND_EVENT_FINISHED_LOADING:
		oci_timesync_warn();
		break;
	/* After the frontend has set up the output, before it starts it. */
	case OBS_FRONTEND_EVENT_STREAMING_STARTING:
		hook_streaming_output();
		break;
	case OBS_FRONTEND_EVENT_STREAMING_STOPPED:
	case OBS_FRONTEND_EVENT_EXIT:
		unhook();
		break;
	default:
		break;
	}
}

bool obs_module_load(void)
{
	obs_frontend_add_event_callback(on_frontend_event, NULL);
	obs_log(LOG_INFO, "loaded (version %s)", PLUGIN_VERSION);
	return true;
}

void obs_module_unload(void)
{
	obs_frontend_remove_event_callback(on_frontend_event, NULL);
	unhook();
}
