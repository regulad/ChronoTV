// SPDX-License-Identifier: AGPL-3.0-or-later

/* The clock source (AGENTS.md, "The clock source"): OBS's own Text (GDI+), as
 * a private child, whose text is the time of the frame being rendered, the
 * same instant that frame's stamp carries.
 *
 * A tick callback, which libobs runs before any source ticks
 * (tick_sources() in libobs/obs-video.c), sets the child's text from
 * obs_get_video_frame_time(): the frame's cts once it's encoded. libobs
 * defers a video source's update to its own tick, later in the same pass, so
 * the child draws that text in this frame. Everything here runs on OBS's
 * graphics thread but create(), destroy() and the properties.
 *
 * Every entry point runs ChronoTV's own work under the diagnostics' crash
 * filter (diagnostics.h), and calls into the GDI+ source outside it, so that
 * its crashes aren't reported as ChronoTV's. */

#include "clock-source.h"

#include "clock-format.h"
#include "clock.h"
#include "diagnostics.h"

#include <obs-module.h>
#include <plugin-support.h>

#include <stdio.h>
#include <string.h>

/* OBS's Text (GDI+), as obs-text registers it (plugins/obs-text/gdiplus). */
#define TEXT_ID "text_gdiplus_v3"

#define S_FORMAT "format"
#define S_STYLE "style"
/* The GDI+ source's font, an object with its face, style, size and flags
 * (S_FONT in plugins/obs-text/gdiplus/obs-text.cpp). */
#define S_FONT "font"

/* The face the clock's font defaults to, in place of the GDI+ source's Arial:
 * monospace, as Parker asked (2026-12-08), and TrueType, which GDI+ needs
 * (AGENTS.md, "The clock source"). Windows has shipped it since Vista. */
#define DEFAULT_FACE "Consolas"

/* The GDI+ source's settings that the clock sets itself, and so leaves out of
 * its properties and defaults: S_TEXT, S_USE_FILE, S_FILE, S_CHATLOG_MODE and
 * S_CHATLOG_LINES in plugins/obs-text/gdiplus/obs-text.cpp. */
static const char *const TEXT_OWN[] = {"text", "read_from_file", "file", "chatlog", "chatlog_lines"};

#define SHOWN_MAX 256

struct clock_source {
	obs_source_t *text; /* the private Text (GDI+), or NULL without obs-text */
	char *format;
	bool refused; /* whether the format's refusal was logged */
	bool have_offset;
	int64_t offset_ns; /* UTC - os_gettime_ns(), as last paired */
	char shown[SHOWN_MAX];
};

static bool own_setting(const char *name)
{
	for (size_t i = 0; i < sizeof(TEXT_OWN) / sizeof(TEXT_OWN[0]); i++) {
		if (strcmp(name, TEXT_OWN[i]) == 0)
			return true;
	}
	return false;
}

/* The child's settings: the clock's, which are the GDI+ source's but for the
 * format, with what the clock sets itself turned off. Its text stays as the
 * last tick set it. */
static obs_data_t *text_settings(obs_data_t *settings)
{
	obs_data_t *s = obs_data_create();

	obs_data_apply(s, settings);
	obs_data_erase(s, S_FORMAT);
	obs_data_set_bool(s, "read_from_file", false);
	obs_data_set_bool(s, "chatlog", false);
	return s;
}

static void tick(struct clock_source *c)
{
	const char *format = c->format ? c->format : "";
	char text[SHOWN_MAX];
	int64_t offset_ns;

	if (!c->text)
		return;
	/* Paired on every frame, as the stamps are (plugin-main.c), so the
	 * clock follows the system clock as NTP moves it. A failed pairing keeps
	 * the last offset. */
	if (chronotv_clock_offset(&offset_ns)) {
		c->offset_ns = offset_ns;
		c->have_offset = true;
	}
	if (!c->have_offset)
		return;

	const int64_t utc_ns = (int64_t)obs_get_video_frame_time() + c->offset_ns;

	if (!chronotv_clock_format(format, utc_ns, text, sizeof(text))) {
		if (!c->refused) {
			c->refused = true;
			obs_log(LOG_WARNING,
				"a clock source's format, \"%s\", has a directive the C runtime refuses, or makes "
				"text too long, so it shows the format as written",
				format);
		}
		snprintf(text, sizeof(text), "%s", format);
	}
	if (strcmp(text, c->shown) == 0)
		return;
	strcpy_s(c->shown, sizeof(c->shown), text);

	obs_data_t *s = obs_data_create();

	obs_data_set_string(s, "text", text);
	obs_source_update(c->text, s);
	obs_data_release(s);
}

static void on_tick(void *param, float seconds)
{
	UNUSED_PARAMETER(seconds);

	__try {
		tick(param);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}

static const char *clock_name(void *type_data)
{
	UNUSED_PARAMETER(type_data);
	return obs_module_text("ClockSource.Name");
}

static void *clock_create(obs_data_t *settings, obs_source_t *source)
{
	struct clock_source *c = bzalloc(sizeof(*c));
	obs_data_t *s = NULL;

	UNUSED_PARAMETER(source);

	__try {
		c->format = bstrdup(obs_data_get_string(settings, S_FORMAT));
		s = text_settings(settings);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	c->text = obs_source_create_private(TEXT_ID, "ChronoTV Clock text", s);
	obs_data_release(s);
	if (!c->text)
		obs_log(LOG_WARNING, "a clock source found no Text (GDI+) source to draw with, so it draws nothing");
	/* After the rest, so that the first tick finds it whole. */
	obs_add_tick_callback(on_tick, c);
	return c;
}

static void clock_destroy(void *data)
{
	struct clock_source *c = data;

	/* libobs runs tick callbacks holding the mutex that removing one takes,
	 * so none is running once this returns. */
	obs_remove_tick_callback(on_tick, c);
	obs_source_release(c->text);
	bfree(c->format);
	bfree(c);
}

/* libobs defers it to the source's own tick, on the graphics thread, so it
 * never runs alongside tick(). */
static void clock_update(void *data, obs_data_t *settings)
{
	struct clock_source *c = data;

	__try {
		bfree(c->format);
		c->format = bstrdup(obs_data_get_string(settings, S_FORMAT));
		c->refused = false;
		c->shown[0] = '\0';
		if (c->text) {
			obs_data_t *s = text_settings(settings);

			/* Deferred too: no GDI+ code runs here. */
			obs_source_update(c->text, s);
			obs_data_release(s);
		}
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}

/* Copies the defaults of from into to, but for what the clock sets itself. */
static void copy_defaults(obs_data_t *to, obs_data_t *from)
{
	for (obs_data_item_t *item = obs_data_first(from); item; obs_data_item_next(&item)) {
		const char *name = obs_data_item_get_name(item);

		if (!obs_data_item_has_default_value(item) || own_setting(name))
			continue;
		switch (obs_data_item_gettype(item)) {
		case OBS_DATA_STRING:
			obs_data_set_default_string(to, name, obs_data_item_get_default_string(item));
			break;
		case OBS_DATA_NUMBER:
			if (obs_data_item_numtype(item) == OBS_DATA_NUM_DOUBLE)
				obs_data_set_default_double(to, name, obs_data_item_get_default_double(item));
			else
				obs_data_set_default_int(to, name, obs_data_item_get_default_int(item));
			break;
		case OBS_DATA_BOOLEAN:
			obs_data_set_default_bool(to, name, obs_data_item_get_default_bool(item));
			break;
		case OBS_DATA_OBJECT: {
			obs_data_t *obj = obs_data_item_get_default_obj(item);

			obs_data_set_default_obj(to, name, obj);
			obs_data_release(obj);
			break;
		}
		case OBS_DATA_ARRAY: {
			obs_data_array_t *array = obs_data_item_get_default_array(item);

			obs_data_set_default_array(to, name, array);
			obs_data_array_release(array);
			break;
		}
		default:
			break;
		}
	}
}

/* The GDI+ source's default font, in DEFAULT_FACE: its size and the rest stay
 * the GDI+ source's. The object is the one obs_get_source_defaults() made for
 * this call alone, so changing it changes no other source's. */
static void default_face(obs_data_t *settings)
{
	obs_data_t *font = obs_data_get_default_obj(settings, S_FONT);

	if (font)
		obs_data_set_default_string(font, "face", DEFAULT_FACE);
	obs_data_release(font);
}

static void clock_defaults(obs_data_t *settings)
{
	/* The GDI+ source's own defaults, made by its code. */
	obs_data_t *text = obs_get_source_defaults(TEXT_ID);

	__try {
		if (text)
			copy_defaults(settings, text);
		default_face(settings);
		obs_data_set_default_string(settings, S_FORMAT, CHRONOTV_CLOCK_DEFAULT_FORMAT);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	obs_data_release(text);
}

/* The format, then the GDI+ source's properties, but for what the clock sets
 * itself, in a group: libobs adds properties only at the end, and finds and
 * calls back those in a group as it does the rest (obs_properties_get(),
 * obs_property_modified()). */
static obs_properties_t *properties(obs_properties_t *text)
{
	obs_properties_t *props = obs_properties_create();
	obs_property_t *p;

	p = obs_properties_add_text(props, S_FORMAT, obs_module_text("ClockSource.Format"), OBS_TEXT_DEFAULT);
	obs_property_set_long_description(p, obs_module_text("ClockSource.FormatHelp"));
	if (text) {
		for (size_t i = 0; i < sizeof(TEXT_OWN) / sizeof(TEXT_OWN[0]); i++)
			obs_properties_remove_by_name(text, TEXT_OWN[i]);
		obs_properties_add_group(props, S_STYLE, obs_module_text("ClockSource.Style"), OBS_GROUP_NORMAL, text);
	}
	return props;
}

static obs_properties_t *clock_properties(void *data)
{
	struct clock_source *c = data;
	obs_properties_t *props = NULL;
	/* The GDI+ source's own, made by its code: its child's, which know its
	 * file, or its type's. */
	obs_properties_t *text = c && c->text ? obs_source_properties(c->text) : obs_get_source_properties(TEXT_ID);

	__try {
		props = properties(text);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return props;
}

/* These only call the GDI+ source, so they stay outside the crash filter. */

static void clock_render(void *data, gs_effect_t *effect)
{
	struct clock_source *c = data;

	UNUSED_PARAMETER(effect);
	if (c->text)
		obs_source_video_render(c->text);
}

static uint32_t clock_width(void *data)
{
	struct clock_source *c = data;

	return c->text ? obs_source_get_width(c->text) : 0;
}

static uint32_t clock_height(void *data)
{
	struct clock_source *c = data;

	return c->text ? obs_source_get_height(c->text) : 0;
}

void chronotv_clock_source_register(void)
{
	/* The GDI+ source's flags, which it draws by. */
	const struct obs_source_info info = {
		.id = "chronotv_clock",
		.type = OBS_SOURCE_TYPE_INPUT,
		.output_flags = OBS_SOURCE_VIDEO | OBS_SOURCE_CUSTOM_DRAW | OBS_SOURCE_SRGB,
		.icon_type = OBS_ICON_TYPE_TEXT,
		.get_name = clock_name,
		.create = clock_create,
		.destroy = clock_destroy,
		.update = clock_update,
		.get_defaults = clock_defaults,
		.get_properties = clock_properties,
		.video_render = clock_render,
		.get_width = clock_width,
		.get_height = clock_height,
	};

	obs_register_source(&info);
}
