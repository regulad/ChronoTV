// SPDX-License-Identifier: AGPL-3.0-or-later

/* The diagnostics, end to end through sentry-native, with a transport that
 * keeps what would be sent instead of sending it (AGENTS.md,
 * "Diagnostics"):
 *
 * - starting and stopping leave the process's unhandled-exception filter,
 *   SIGABRT handler and error mode as they were;
 * - a crash inside an entry point's __except goes on to the handler above
 *   it, and the next start sends it, with the module that crashed;
 * - a stream's encoder and codec are on its errors, and gone after it;
 * - nothing identifying leaves: neither this computer's name, nor the
 *   user's, nor the SDK's installation ID, nor any module's folder, nor an
 *   organization's time server.
 *
 * Its argument is a folder for the SDK's database, emptied first. With
 * CHRONOTV_SHOW_DIAGNOSTICS=1 it prints what would have been sent. */

#include "diagnostics.h"

#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <shellapi.h>

/* Never reached: the transport is the test's. */
#define DSN "https://00000000000000000000000000000000@o0.ingest.invalid/0"

static int failures;

#define CHECK(cond, ...)                                       \
	do {                                                   \
		if (!(cond)) {                                 \
			fprintf(stderr, "FAIL %s:%d: ", __FILE__, __LINE__); \
			fprintf(stderr, __VA_ARGS__);          \
			fputc('\n', stderr);                   \
			failures++;                            \
		}                                              \
	} while (0)

/* Everything the transport was handed, envelope after envelope. */
static char *sent;
static size_t sent_length;

static void capture(sentry_envelope_t *envelope, void *state)
{
	size_t length = 0;
	char *text = sentry_envelope_serialize(envelope, &length);
	char *grown = realloc(sent, sent_length + length + 2);

	(void)state;
	if (text && grown) {
		sent = grown;
		memcpy(sent + sent_length, text, length);
		sent_length += length;
		sent[sent_length++] = '\n';
		sent[sent_length] = '\0';
	}
	sentry_free(text);
	sentry_envelope_free(envelope);
}

static void sdk_log(const char *text)
{
	fprintf(stderr, "Sentry's SDK: %s\n", text);
}

static LONG WINAPI test_filter(EXCEPTION_POINTERS *exception)
{
	(void)exception;
	return EXCEPTION_CONTINUE_SEARCH;
}

static void test_abort(int signal)
{
	(void)signal;
}

/* An access violation in an entry point, as the plugin's are guarded. */
static __declspec(noinline) void guarded_crash(void)
{
	volatile int *volatile nowhere = NULL;

	__try {
		*nowhere = 1;
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
}

/* Whether the crash went on past the entry point's filter, to here. */
static bool crash_reaches_the_handler_above(void)
{
	__try {
		guarded_crash();
	} __except (EXCEPTION_EXECUTE_HANDLER) {
		return true;
	}
	return false;
}

static bool contains_ignoring_case(const char *haystack, const char *needle)
{
	const size_t n = strlen(needle);

	if (!haystack || !n)
		return false;
	for (const char *p = haystack; *p; p++)
		if (_strnicmp(p, needle, n) == 0)
			return true;
	return false;
}

/* Whether the line of what was sent that holds needle, one item's payload,
 * also holds other. */
static bool on_the_line_of(const char *needle, const char *other)
{
	const char *at = sent ? strstr(sent, needle) : NULL;
	const char *start = at;
	const char *end;
	const size_t n = strlen(other);

	if (!at)
		return false;
	while (start > sent && start[-1] != '\n')
		start--;
	end = strchr(at, '\n');
	if (!end)
		end = at + strlen(at);
	for (const char *p = start; p + n <= end; p++)
		if (strncmp(p, other, n) == 0)
			return true;
	return false;
}

/* The handlers are as the test set them: the filter, the SIGABRT handler
 * and the error mode. */
static void check_handlers(const char *when, UINT mode)
{
	const LPTOP_LEVEL_EXCEPTION_FILTER filter = SetUnhandledExceptionFilter(test_filter);
	const _crt_signal_t abort_handler = signal(SIGABRT, SIG_GET);

	CHECK(filter == test_filter, "%s: the unhandled-exception filter changed", when);
	CHECK(abort_handler == test_abort, "%s: the SIGABRT handler changed", when);
	CHECK(GetErrorMode() == mode, "%s: the error mode changed to 0x%x", when, GetErrorMode());
}

static void empty_folder(const wchar_t *folder)
{
	/* SHFileOperationW takes a list ending in two NULs. */
	wchar_t from[MAX_PATH + 2] = {0};
	SHFILEOPSTRUCTW op = {0};

	if (wcslen(folder) >= MAX_PATH)
		return;
	wcscpy_s(from, MAX_PATH, folder);
	op.wFunc = FO_DELETE;
	op.pFrom = from;
	op.fFlags = FOF_NO_UI;
	SHFileOperationW(&op);
}

/* The installation ID the SDK keeps in its database. */
static void installation_id(const wchar_t *database, char *out, size_t size)
{
	wchar_t path[MAX_PATH];
	FILE *f;

	out[0] = '\0';
	swprintf_s(path, _countof(path), L"%ls\\installation_id", database);
	if (_wfopen_s(&f, path, L"rb") != 0)
		return;
	if (fgets(out, (int)size, f))
		out[strcspn(out, "\r\n")] = '\0';
	fclose(f);
}

int wmain(int argc, wchar_t **argv)
{
	const UINT mode = SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX;
	const wchar_t *database;
	struct chronotv_timesync_state clock = {0};
	sentry_transaction_t *stream;
	char computer[MAX_COMPUTERNAME_LENGTH + 1] = "";
	char user[256] = "";
	char installation[64];
	char folder[MAX_PATH] = "";
	DWORD n;

	if (argc != 2) {
		fprintf(stderr, "usage: %ls <database folder>\n", argv[0]);
		return 2;
	}
	database = argv[1];
	empty_folder(database);
	SetEnvironmentVariableW(L"DO_NOT_TRACK", NULL);

	CHECK(!chronotv_do_not_track(NULL), "unset");
	CHECK(!chronotv_do_not_track(L""), "empty");
	CHECK(!chronotv_do_not_track(L" 0 "), "0");
	CHECK(!chronotv_do_not_track(L"FALSE"), "false");
	CHECK(chronotv_do_not_track(L"1"), "1");
	CHECK(chronotv_do_not_track(L"no"), "anything else");

	/* Off while DO_NOT_TRACK says so, and with no DSN. */
	SetEnvironmentVariableW(L"DO_NOT_TRACK", L"1");
	CHECK(!chronotv_diagnostics_start(DSN, database, sdk_log, sentry_transport_new(capture)), "DO_NOT_TRACK=1");
	SetEnvironmentVariableW(L"DO_NOT_TRACK", NULL);
	CHECK(!chronotv_diagnostics_start("", database, sdk_log, sentry_transport_new(capture)), "no DSN");

	SetUnhandledExceptionFilter(test_filter);
	signal(SIGABRT, test_abort);
	SetErrorMode(mode);

	CHECK(chronotv_diagnostics_start(DSN, database, sdk_log, sentry_transport_new(capture)), "didn't start");
	check_handlers("started", mode);
	chronotv_diagnostics_session();
	chronotv_diagnostics_tag("obs_version", "31.0.0");
	chronotv_diagnostics_warning("a video packet came without its render time, and isn't stamped");
	clock.steered = true;
	clock.w32time_running = true;
	clock.w32time_automatic = true;
	clock.poll_s = 900;
	wcscpy_s(clock.type, _countof(clock.type), L"NTP");
	wcscpy_s(clock.ntp_server, _countof(clock.ntp_server),
		 L"time.windows.com,0x9 ntp.corp.example.org,0x1 192.0.2.7,0x9");
	clock.ntp_sources = 2;
	clock.offset_us = 1405;
	chronotv_diagnostics_clock(&clock, true);
	/* As plugin-main.c does for a stream, from its first packet to its end. */
	chronotv_diagnostics_tag("encoder", "jim_nvenc");
	chronotv_diagnostics_tag("codec", "h264");
	chronotv_diagnostics_error("writing a video packet's stamp failed");
	stream = chronotv_diagnostics_begin("stream", "obs.stream");
	CHECK(stream != NULL, "no transaction");
	chronotv_diagnostics_data(stream, "frames.stamped", sentry_value_new_uint64(1800));
	chronotv_diagnostics_end(stream, SENTRY_SPAN_STATUS_OK);
	chronotv_diagnostics_untag("encoder");
	chronotv_diagnostics_untag("codec");
	chronotv_diagnostics_error("after the stream");

	CHECK(crash_reaches_the_handler_above(), "the crash stopped at the entry point");
	chronotv_diagnostics_stop();
	check_handlers("stopped", mode);

	/* The next start sends the crash. */
	CHECK(chronotv_diagnostics_start(DSN, database, sdk_log, sentry_transport_new(capture)), "didn't start again");
	check_handlers("started again", mode);
	chronotv_diagnostics_stop();

	if (getenv("CHRONOTV_SHOW_DIAGNOSTICS"))
		fprintf(stderr, "%s\n", sent ? sent : "(nothing)");

	CHECK(sent && strstr(sent, "\"id\":\"anonymous\""), "the fixed user");
	CHECK(sent && strstr(sent, "\"did\":\"anonymous\""), "the session's user");
	CHECK(sent && strstr(sent, "writing a video packet's stamp failed"), "the error");
	CHECK(on_the_line_of("writing a video packet's stamp failed", "\"encoder\":\"jim_nvenc\"") &&
		      on_the_line_of("writing a video packet's stamp failed", "\"codec\":\"h264\""),
	      "the stream's encoder and codec on its error");
	CHECK(sent && strstr(sent, "after the stream") && !on_the_line_of("after the stream", "jim_nvenc") &&
		      !on_the_line_of("after the stream", "\"codec\""),
	      "an encoder or codec left on an error after the stream");
	CHECK(sent && strstr(sent, "without its render time"), "the warning before it");
	CHECK(sent && strstr(sent, "\"transaction\":\"stream\""), "the stream's transaction");
	CHECK(sent && strstr(sent, "\"ntp_server\":\"time.windows.com,0x9 other other\""), "the redacted servers");
	/* Sentry keeps tags on transactions, not contexts. The transaction's
	 * name is in its envelope's header too, its counts only in it. */
	CHECK(on_the_line_of("\"frames.stamped\"", "\"clock.advice\":\"none\"") &&
		      on_the_line_of("\"frames.stamped\"", "\"clock.ntp_sources\":\"2\"") &&
		      on_the_line_of("\"frames.stamped\"", "\"clock.offset_ms\":\"1\""),
	      "Windows Time's counters on the stream's transaction");
	CHECK(sent && strstr(sent, "\"windows_build\""), "the system context");
	CHECK(sent && strstr(sent, "AccessViolation"), "the crash");
	CHECK(sent && strstr(sent, "\"status\":\"crashed\""), "the crashed session");
	CHECK(sent && strstr(sent, "\"code_file\":\"chronotv-diagnostics-test.exe\""),
	      "the module that crashed, by its file name");

	installation_id(database, installation, sizeof(installation));
	CHECK(!*installation || !strstr(sent ? sent : "", installation), "the installation ID leaked");
	n = _countof(computer);
	GetComputerNameA(computer, &n);
	n = _countof(user);
	GetUserNameA(user, &n);
	CHECK(strlen(computer) < 2 || !contains_ignoring_case(sent, computer), "the computer's name leaked");
	CHECK(strlen(user) < 2 || !contains_ignoring_case(sent, user), "the user's name leaked");
	GetModuleFileNameA(NULL, folder, _countof(folder));
	*strrchr(folder, '\\') = '\0';
	CHECK(!contains_ignoring_case(sent, strrchr(folder, '\\') + 1), "a module's folder leaked");
	CHECK(!contains_ignoring_case(sent, "corp.example") && !strstr(sent ? sent : "", "192.0.2.7"),
	      "a time server leaked");

	free(sent);
	if (failures)
		fprintf(stderr, "%d failed\n", failures);
	else
		printf("diagnostics: ok\n");
	return failures ? 1 : 0;
}
