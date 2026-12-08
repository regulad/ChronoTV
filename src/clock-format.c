// SPDX-License-Identifier: AGPL-3.0-or-later

#include "clock-format.h"

#include <limits.h>
#include <locale.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wchar.h>

#ifndef _WIN32
#error "The clock's format uses the Windows C runtime's strftime; ChronoTV supports only Windows (AGENTS.md, Scope)."
#endif

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#define NS_PER_S 1000000000LL

/* Room for a format once GNU date's directives are written out, and for what
 * strftime makes of it, in characters. */
#define EXPANDED_MAX 1024

/* A %N's width counts digits up to this; more are padded only as far. */
#define MAX_WIDTH 64

static INIT_ONCE c_locale_once = INIT_ONCE_STATIC_INIT;
static _locale_t c_locale;

static BOOL CALLBACK create_c_locale(PINIT_ONCE once, PVOID param, PVOID *context)
{
	(void)once;
	(void)param;
	(void)context;
	c_locale = _create_locale(LC_ALL, "C");
	return c_locale != NULL;
}

/* Returns, so that a function given an invalid parameter, as strftime is a
 * directive it doesn't know, returns its error rather than ending the
 * process, as the C runtime's default handler does. */
static void ignore_invalid_parameter(const wchar_t *expression, const wchar_t *function, const wchar_t *file,
				     unsigned int line, uintptr_t reserved)
{
	(void)expression;
	(void)function;
	(void)file;
	(void)line;
	(void)reserved;
}

struct expansion {
	char *text;
	size_t len;
	size_t size;
	bool overflow;
};

static void put(struct expansion *e, const char *s, size_t n)
{
	if (e->overflow || e->len + n >= e->size) {
		e->overflow = true;
		return;
	}
	memcpy(e->text + e->len, s, n);
	e->len += n;
	e->text[e->len] = '\0';
}

/* Writes format into out with GNU date's directives written out, and
 * everything else, the C runtime's directives and %% among them, left for
 * strftime. '%' never occurs inside a UTF-8 sequence, so bytes will do. */
static bool expand(const char *format, int64_t seconds, uint32_t ns, char *out, size_t size)
{
	struct expansion e = {out, 0, size, false};

	out[0] = '\0';
	for (const char *f = format; *f; f++) {
		const char *d = f + 1;
		bool has_width = false;
		int width = 0;

		if (*f != '%') {
			put(&e, f, 1);
			continue;
		}
		while (*d >= '0' && *d <= '9') {
			if (width < MAX_WIDTH)
				width = width * 10 + (*d - '0');
			has_width = true;
			d++;
		}
		if (*d == 'N') {
			char digits[16];
			const int w = width > MAX_WIDTH ? MAX_WIDTH : width > 0 ? width : 9;

			snprintf(digits, sizeof(digits), "%09u", ns);
			put(&e, digits, w < 9 ? (size_t)w : 9);
			for (int i = 9; i < w; i++)
				put(&e, "0", 1);
			f = d;
		} else if (has_width) {
			/* Only %N takes a width: the rest goes to strftime as
			 * written, which refuses it. */
			put(&e, f, (size_t)(d - f));
			f = d - 1;
		} else if (*d == 's') {
			char text[24];
			const int n = snprintf(text, sizeof(text), "%lld", (long long)seconds);

			put(&e, text, (size_t)n);
			f = d;
		} else if (*d == 'z') {
			put(&e, "+0000", 5);
			f = d;
		} else if (*d == ':' && d[1] == 'z') {
			put(&e, "+00:00", 6);
			f = d + 1;
		} else if (*d == 'Z') {
			put(&e, "UTC", 3);
			f = d;
		} else if (*d == '#' && d[1]) {
			/* The C runtime's flag, with its directive. */
			put(&e, f, 3);
			f = d + 1;
		} else if (*d) {
			put(&e, f, 2);
			f = d;
		} else {
			/* A % at the end, which strftime refuses. */
			put(&e, f, 1);
		}
	}
	return !e.overflow;
}

bool chronotv_clock_format(const char *format, int64_t utc_ns, char *out, size_t size)
{
	char expanded[EXPANDED_MAX];
	wchar_t wide_format[EXPANDED_MAX];
	wchar_t wide[EXPANDED_MAX];
	struct tm tm;

	if (!size)
		return false;
	out[0] = '\0';
	if (utc_ns < 0 || !InitOnceExecuteOnce(&c_locale_once, create_c_locale, NULL, NULL))
		return false;

	const __time64_t seconds = utc_ns / NS_PER_S;
	const uint32_t ns = (uint32_t)(utc_ns % NS_PER_S);

	if (!expand(format, seconds, ns, expanded, sizeof(expanded)))
		return false;
	if (!expanded[0])
		return true;
	if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, expanded, -1, wide_format, EXPANDED_MAX))
		return false;
	if (_gmtime64_s(&tm, &seconds) != 0)
		return false;

	/* strftime returns 0 for a directive it refuses, which can't be told
	 * from a result that doesn't fit; a format that isn't empty never makes
	 * an empty result in the "C" locale. */
	const _invalid_parameter_handler previous =
		_set_thread_local_invalid_parameter_handler(ignore_invalid_parameter);
	const size_t n = _wcsftime_l(wide, EXPANDED_MAX, wide_format, &tm, c_locale);

	_set_thread_local_invalid_parameter_handler(previous);
	if (!n)
		return false;
	if (!WideCharToMultiByte(CP_UTF8, 0, wide, -1, out, size > INT_MAX ? INT_MAX : (int)size, NULL, NULL)) {
		out[0] = '\0';
		return false;
	}
	return true;
}
