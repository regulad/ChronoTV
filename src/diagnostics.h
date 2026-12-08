// SPDX-License-Identifier: AGPL-3.0-or-later

/* Diagnostics: crash reports, errors and usage statistics, sent to Sentry
 * through its SDK for C, sentry-native, with nothing that identifies anyone
 * (AGENTS.md, "Diagnostics"; PRIVACY.md). The plugin and the installer's
 * custom actions share this, each with its own Sentry project. Nothing here
 * depends on libobs.
 *
 * Everything does nothing while diagnostics are off, so callers needn't
 * check. */

#pragma once

#include "timesync.h"

#include <stdbool.h>
#include <wchar.h>

#include <sentry.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Where what sentry-native says of itself goes, from warnings up: never
 * while crashing. */
typedef void (*chronotv_diagnostics_log_t)(const char *text);

/* Starts diagnostics, sending to dsn and keeping what isn't sent yet (a
 * crash, until the next start) in database, unless dsn is empty or
 * DO_NOT_TRACK says not to. The SDK's log goes to log, if given. transport
 * is NULL, for WinHTTP, but in the tests, which take what would be sent.
 * Leaves the process's unhandled-exception filter, SIGABRT handler and error
 * mode as they were. Returns whether diagnostics are on. */
bool chronotv_diagnostics_start(const char *dsn, const wchar_t *database, chronotv_diagnostics_log_t log,
				sentry_transport_t *transport);

/* Ends the session, if one started, sends what's left, for at most 2 s, and
 * stops. */
void chronotv_diagnostics_stop(void);

bool chronotv_diagnostics_on(void);

/* Why diagnostics are on or off, for a log: dsn as given to
 * chronotv_diagnostics_start(). */
const char *chronotv_diagnostics_state(const char *dsn);

/* Whether a DO_NOT_TRACK of value asks for no tracking: set to anything but
 * empty, 0 or false. NULL is unset. */
bool chronotv_do_not_track(const wchar_t *value);

/* Starts a session, for release health: the plugin's runs are sessions, the
 * custom actions' aren't. */
void chronotv_diagnostics_session(void);

/* The filter of the __except around an entry point into ChronoTV's
 * code: reports the crash, then returns EXCEPTION_CONTINUE_SEARCH, so that
 * it goes on to whoever handles it, OBS's crash handler or Windows
 * Installer. Only what happens within those entry points is reported:
 *
 *	__try {
 *		...
 *	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
 *	}
 *
 * Code that runs other programs' code while it waits, as MessageBoxW runs
 * OBS's windows, stays outside, or their crashes would be reported as
 * ours. */
int chronotv_diagnostics_crashed(const EXCEPTION_POINTERS *exception);

/* A warning, as a breadcrumb that the next event carries. Never anything
 * identifying. */
void chronotv_diagnostics_warning(const char *text);

/* An error, as an event. Never anything identifying. */
void chronotv_diagnostics_error(const char *text);

/* A tag on every event that follows. */
void chronotv_diagnostics_tag(const char *key, const char *value);

/* Takes key's tag off the events that follow. */
void chronotv_diagnostics_untag(const char *key);

/* The clock as the check read it, as the "clock" context and tags: where the
 * time comes from only as the public services' names, or "other"
 * (chronotv_timesync_ntp_server_redacted()); Windows Time's counters, and what
 * the computer needs (chronotv_timesync_advice()). */
void chronotv_diagnostics_clock(const struct chronotv_timesync_state *state, bool complete);

/* Starts a transaction, or returns NULL while diagnostics are off. */
sentry_transaction_t *chronotv_diagnostics_begin(const char *name, const char *operation);

/* Sets key of transaction to value, which it takes: freed if transaction is
 * NULL. */
void chronotv_diagnostics_data(sentry_transaction_t *transaction, const char *key, sentry_value_t value);

/* Finishes transaction, which may be NULL, with status. */
void chronotv_diagnostics_end(sentry_transaction_t *transaction, sentry_span_status_t status);

#ifdef __cplusplus
}
#endif
