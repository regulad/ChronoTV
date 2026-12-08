// SPDX-License-Identifier: AGPL-3.0-or-later

/* Hooks OBS's stream output and stamps every video packet it sends (AGENTS.md,
 * "The hook"). The frontend's events run on the UI thread, which alone
 * hooks and unhooks; the packet callback runs on the output's interleave
 * thread, which alone touches a hook's tracker and counts. The clock is
 * read on a thread of its own (timesync-warning.c), once OBS has loaded and
 * as each stream starts.
 *
 * Every entry point from OBS runs under the diagnostics' crash filter
 * (diagnostics.h), and each stream is a transaction (AGENTS.md,
 * "Diagnostics"). */

#include "bitstream.h"
#include "clock-source.h"
#include "clock-status.h"
#include "clock.h"
#include "diagnostics.h"
#include "dialog.h"
#include "timestamp.h"
#include "timesync-warning.h"

#include <obs-frontend-api.h>
#include <obs-module.h>
#include <plugin-support.h>
#include <util/platform.h>

OBS_DECLARE_MODULE()
OBS_MODULE_USE_DEFAULT_LOCALE(PLUGIN_NAME, "en-US")

/* The plugin's Sentry project, regulad/chronotv (platform native,
 * from regulad/homelab's tofu/sentry), built in only for a release
 * (CHRONOTV_DSNS, CMakeLists.txt). A DSN only lets a client send events, so it
 * isn't a secret. */
#if CHRONOTV_DSNS
#define DSN "https://1ed718fac9156bdaa35da5e33a58bdd3@o4506961510596608.ingest.us.sentry.io/4512545198047233"
#else
#define DSN ""
#endif

/* Why a video frame went unstamped. */
enum unstamped {
	UNSTAMPED_CODEC,  /* neither H.264 nor HEVC */
	UNSTAMPED_TIMING, /* libobs passed no render time */
	UNSTAMPED_SLICE,  /* no Annex B slice to put the SEI before */
	UNSTAMPED_CLOCK,  /* the clocks hadn't been paired yet */
	UNSTAMPED_FAILED, /* writing the SEI failed */
	UNSTAMPED_COUNT,
};

/* Their names in the stream's transaction. */
static const char *const UNSTAMPED_DATA[UNSTAMPED_COUNT] = {
	"frames.unstamped.codec", "frames.unstamped.timing", "frames.unstamped.slice",
	"frames.unstamped.clock", "frames.unstamped.failed",
};

/* The clock's jumps a stream's transaction lists; it counts them all. */
#define MAX_JUMPS 64

struct hook {
	obs_output_t *output; /* a strong reference */
	struct chronotv_offset_tracker tracker;

	/* For the diagnostics: the stream's transaction, and what it carries. */
	sentry_transaction_t *transaction;
	uint64_t started_ns; /* os_gettime_ns() as the stream started */
	char codec[16];
	char encoder[64];
	uint64_t stamped;
	uint64_t unstamped[UNSTAMPED_COUNT];
	uint64_t pairings_failed;
	uint32_t jumps;
	double jump_ms[MAX_JUMPS];
	double jump_at_s[MAX_JUMPS];
};

static struct hook *current;

/* Whether frames of an encoder's codec (obs_encoder_get_codec()) are
 * stamped: H.264 and HEVC. */
static bool stamped_codec(const char *name, enum chronotv_codec *codec)
{
	if (!name)
		return false;
	if (strcmp(name, "h264") == 0)
		*codec = CHRONOTV_CODEC_H264;
	else if (strcmp(name, "hevc") == 0)
		*codec = CHRONOTV_CODEC_HEVC;
	else
		return false;
	return true;
}

static bool packet_codec(const struct encoder_packet *pkt, enum chronotv_codec *codec, const char **name)
{
	*name = pkt->encoder ? obs_encoder_get_codec(pkt->encoder) : NULL;
	return stamped_codec(*name, codec);
}

/* Counts a frame that went unstamped. The first of a stream for each reason
 * goes in OBS's log, and to the diagnostics: as an error if it's a fault, as
 * a warning if not. text names nothing identifying. */
static void unstamped(struct hook *hook, enum unstamped why, const char *text, bool fault)
{
	if (hook->unstamped[why]++)
		return;
	obs_log(LOG_WARNING, "%s", text);
	if (fault)
		chronotv_diagnostics_error(text);
	else
		chronotv_diagnostics_warning(text);
}

static void stamp(struct hook *hook, struct encoder_packet *pkt, struct encoder_packet_time *pkt_time)
{
	enum chronotv_codec codec;
	const char *name;
	int64_t offset_ns;
	size_t sei_offset;

	if (pkt->type != OBS_ENCODER_VIDEO || !pkt->data || !pkt->size)
		return;

	if (!hook->encoder[0] && pkt->encoder) {
		const char *id = obs_encoder_get_id(pkt->encoder);
		const char *codec_name = obs_encoder_get_codec(pkt->encoder);

		strncpy_s(hook->encoder, sizeof(hook->encoder), id ? id : "unknown", _TRUNCATE);
		strncpy_s(hook->codec, sizeof(hook->codec), codec_name ? codec_name : "unknown", _TRUNCATE);
		/* Before any error of the stream's, so that each names them, until
		 * unhook() takes them off. Once a stream: setting a tag allocates. */
		chronotv_diagnostics_tag("encoder", hook->encoder);
		chronotv_diagnostics_tag("codec", hook->codec);
	}

	if (!packet_codec(pkt, &codec, &name)) {
		char text[128];

		snprintf(text, sizeof(text), "not stamping video encoded as %s: only H.264 and HEVC are stamped",
			 name ? name : "an unknown codec");
		unstamped(hook, UNSTAMPED_CODEC, text, false);
		return;
	}

	/* libobs passes no timing when it finds none for the packet's PTS. */
	if (!pkt_time) {
		unstamped(hook, UNSTAMPED_TIMING, "a video packet came without its render time, and isn't stamped",
			  true);
		return;
	}

	if (!chronotv_annexb_sei_offset(codec, pkt->data, pkt->size, &sei_offset)) {
		unstamped(hook, UNSTAMPED_SLICE, "a video packet has no Annex B slice to stamp", true);
		return;
	}

	/* Paired on every frame: a few microseconds of work, which follows the
	 * system clock as NTP or an operator moves it. A failed pairing keeps
	 * the last offset. */
	if (chronotv_clock_offset(&offset_ns)) {
		const int64_t step_ns = offset_ns - hook->tracker.offset_ns;

		chronotv_offset_tracker_update(&hook->tracker, offset_ns);
		/* The tracker's pending bits are taken with every stamped frame,
		 * so a discontinuity pending now is this step's. */
		if (hook->tracker.pending & CHRONOTV_STATUS_DISCONTINUITY) {
			if (hook->jumps < MAX_JUMPS) {
				hook->jump_ms[hook->jumps] = (double)step_ns / 1e6;
				hook->jump_at_s[hook->jumps] = (double)(os_gettime_ns() - hook->started_ns) / 1e9;
			}
			hook->jumps++;
		}
	} else if (!hook->pairings_failed++) {
		char text[96];

		snprintf(text, sizeof(text), "couldn't pair the clocks within %d ns; keeping the last offset",
			 CHRONOTV_CLOCK_MAX_BRACKET_NS);
		obs_log(LOG_WARNING, "%s", text);
		chronotv_diagnostics_warning(text);
	}
	if (!hook->tracker.have_offset) {
		unstamped(hook, UNSTAMPED_CLOCK,
			  "a video packet came before the clocks could be paired, and isn't stamped", false);
		return;
	}

	const int64_t utc_ns = (int64_t)pkt_time->cts + hook->tracker.offset_ns;
	struct chronotv_stamp stamp = {
		.status = chronotv_offset_tracker_take_status(&hook->tracker),
		.misp_us = chronotv_misp_us(utc_ns),
	};

	if (codec == CHRONOTV_CODEC_HEVC) {
		const struct video_output_info *info = video_output_get_info(obs_encoder_video(pkt->encoder));

		if (info)
			stamp.has_time_code = chronotv_time_code(utc_ns, info->fps_num, info->fps_den,
								 (stamp.status & CHRONOTV_STATUS_DISCONTINUITY) != 0,
								 &stamp.time_code);
	}

	/* The packet's data is shared with every other output of its encoder,
	 * so it is replaced, never written: one block holding the reference
	 * count libobs expects, then the stamped access unit. libobs frees it
	 * with obs_encoder_packet_release(). add_caption() in
	 * libobs/obs-output.c replaces a packet the same way. */
	long *block = bmalloc(sizeof(long) + pkt->size + CHRONOTV_SEI_NAL_MAX);
	uint8_t *data = (uint8_t *)(block + 1);
	const size_t size = chronotv_annexb_stamp(codec, &stamp, pkt->data, pkt->size, data);
	struct encoder_packet backup = *pkt;

	if (!size) {
		bfree(block);
		unstamped(hook, UNSTAMPED_FAILED, "writing a video packet's stamp failed", true);
		return;
	}
	*block = 1;
	obs_encoder_packet_release(pkt);
	*pkt = backup;
	pkt->data = data;
	pkt->size = size;
	hook->stamped++;
}

static void stamp_packet(obs_output_t *output, struct encoder_packet *pkt, struct encoder_packet_time *pkt_time,
			 void *param)
{
	UNUSED_PARAMETER(output);

	__try {
		stamp(param, pkt, pkt_time);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}

/* The stream's transaction, finished: what the stream was, and how its
 * stamping went. */
static void finish_transaction(struct hook *hook)
{
	sentry_transaction_t *t = hook->transaction;
	const uint32_t listed = hook->jumps < MAX_JUMPS ? hook->jumps : MAX_JUMPS;
	sentry_value_t jump_ms;
	sentry_value_t jump_at_s;
	bool fault = false;

	if (!t)
		return;
	chronotv_diagnostics_data(t, "output", sentry_value_new_string(obs_output_get_id(hook->output)));
	chronotv_diagnostics_data(t, "codec", sentry_value_new_string(hook->codec[0] ? hook->codec : "none"));
	chronotv_diagnostics_data(t, "encoder", sentry_value_new_string(hook->encoder[0] ? hook->encoder : "none"));
	chronotv_diagnostics_data(t, "frames.stamped", sentry_value_new_uint64(hook->stamped));
	for (int i = 0; i < UNSTAMPED_COUNT; i++) {
		chronotv_diagnostics_data(t, UNSTAMPED_DATA[i], sentry_value_new_uint64(hook->unstamped[i]));
		if (i != UNSTAMPED_CODEC && i != UNSTAMPED_CLOCK && hook->unstamped[i])
			fault = true;
	}
	chronotv_diagnostics_data(t, "clock.pairings_failed", sentry_value_new_uint64(hook->pairings_failed));
	chronotv_diagnostics_data(t, "clock.jumps", sentry_value_new_uint64(hook->jumps));
	jump_ms = sentry_value_new_list();
	jump_at_s = sentry_value_new_list();
	for (uint32_t i = 0; i < listed; i++) {
		sentry_value_append(jump_ms, sentry_value_new_double(hook->jump_ms[i]));
		sentry_value_append(jump_at_s, sentry_value_new_double(hook->jump_at_s[i]));
	}
	chronotv_diagnostics_data(t, "clock.jump_ms", jump_ms);
	chronotv_diagnostics_data(t, "clock.jump_at_s", jump_at_s);
	chronotv_diagnostics_end(t, fault                              ? SENTRY_SPAN_STATUS_INTERNAL_ERROR
				    : hook->unstamped[UNSTAMPED_CODEC] ? SENTRY_SPAN_STATUS_UNIMPLEMENTED
								       : SENTRY_SPAN_STATUS_OK);
	hook->transaction = NULL;
}

static void unhook(void)
{
	if (!current)
		return;
	/* libobs calls packet callbacks holding the mutex that removing one
	 * takes, so none is running once this returns, and the counts are the
	 * UI thread's. */
	obs_output_remove_packet_callback(current->output, stamp_packet, current);
	obs_log(LOG_INFO, "stopped stamping output '%s': %llu frames stamped", obs_output_get_name(current->output),
		(unsigned long long)current->stamped);
	finish_transaction(current);
	chronotv_diagnostics_untag("encoder");
	chronotv_diagnostics_untag("codec");
	obs_output_release(current->output);
	bfree(current);
	current = NULL;
}

/* Warns over OBS's window, as the stream starts, if a video encoder of its
 * output makes a codec that isn't stamped, naming the first such; the packet
 * callback only logs it, at its first frame. The frontend has set the
 * encoders by STREAMING_STARTING (OBSBasic::StartStreaming). */
static void check_codecs(const obs_output_t *output)
{
	const char *first = NULL;

	for (size_t i = 0; i < MAX_OUTPUT_VIDEO_ENCODERS; i++) {
		obs_encoder_t *encoder = obs_output_get_video_encoder2(output, i);
		const char *name = encoder ? obs_encoder_get_codec(encoder) : NULL;
		const char *id = encoder ? obs_encoder_get_id(encoder) : NULL;
		enum chronotv_codec codec;

		if (!encoder || stamped_codec(name, &codec))
			continue;
		obs_log(LOG_WARNING,
			"the stream's video encoder %s makes %s, which isn't stamped: only H.264 and HEVC are",
			id ? id : "unknown", name ? name : "an unknown codec");
		if (!first && id)
			first = obs_encoder_get_display_name(id);
		if (!first)
			first = id ? id : "unknown";
	}
	if (first)
		chronotv_dialog_warn("CodecWarning", first);
}

static void hook_streaming_output(void)
{
	obs_output_t *output = obs_frontend_get_streaming_output();

	if (!output) {
		obs_log(LOG_WARNING, "the stream is starting without a stream output, so it isn't stamped");
		chronotv_diagnostics_error("the stream is starting without a stream output, so it isn't stamped");
		return;
	}
	check_codecs(output);
	if (current && current->output == output) {
		obs_output_release(output);
		return;
	}
	unhook();

	current = bzalloc(sizeof(*current));
	current->output = output;
	current->started_ns = os_gettime_ns();
	current->transaction = chronotv_diagnostics_begin("stream", "obs.stream");
	obs_output_add_packet_callback(output, stamp_packet, current);
	obs_log(LOG_INFO, "stamping output '%s'", obs_output_get_name(output));
}

static void frontend_event(enum obs_frontend_event event)
{
	switch (event) {
	case OBS_FRONTEND_EVENT_FINISHED_LOADING:
		chronotv_timesync_warn();
		chronotv_clock_status_start();
		break;
	/* After the frontend has set up the output, before it starts it. */
	case OBS_FRONTEND_EVENT_STREAMING_STARTING:
		hook_streaming_output();
		chronotv_timesync_stream_starting();
		break;
	case OBS_FRONTEND_EVENT_STREAMING_STOPPED:
		unhook();
		break;
	/* While OBS's window, and the status bar the clock is in, still exist
	 * (OBSBasic::closeEvent). */
	case OBS_FRONTEND_EVENT_EXIT:
		unhook();
		chronotv_clock_status_stop();
		break;
	default:
		break;
	}
}

static void on_frontend_event(enum obs_frontend_event event, void *param)
{
	UNUSED_PARAMETER(param);

	__try {
		frontend_event(event);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}

/* What Sentry's SDK says of itself, to OBS's log. */
static void sdk_log(const char *text)
{
	obs_log(LOG_WARNING, "Sentry's SDK: %s", text);
}

/* Starts the diagnostics, keeping what isn't sent yet in the plugin's
 * folder of OBS's settings; each run of OBS with the plugin is a session. */
static void start_diagnostics(void)
{
	char *path = obs_module_config_path("sentry");
	wchar_t *database = NULL;

	if (path && os_utf8_to_wcs_ptr(path, 0, &database) &&
	    chronotv_diagnostics_start(DSN, database, sdk_log, NULL)) {
		chronotv_diagnostics_tag("obs_version", obs_get_version_string());
		chronotv_diagnostics_session();
	}
	bfree(database);
	bfree(path);
}

static void load(void)
{
	start_diagnostics();
	chronotv_clock_source_register();
	obs_frontend_add_event_callback(on_frontend_event, NULL);
	obs_log(LOG_INFO, "loaded (version %s); %s", PLUGIN_VERSION, chronotv_diagnostics_state(DSN));
}

bool obs_module_load(void)
{
	__try {
		load();
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return true;
}

static void unload(void)
{
	obs_frontend_remove_event_callback(on_frontend_event, NULL);
	unhook();
	chronotv_clock_status_stop();
	chronotv_timesync_warn_stop();
	chronotv_dialog_stop();
	chronotv_diagnostics_stop();
}

void obs_module_unload(void)
{
	__try {
		unload();
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}
