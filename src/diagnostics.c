// SPDX-License-Identifier: AGPL-3.0-or-later

/* Diagnostics, through sentry-native 0.17 (third_party/sentry-native, MIT),
 * built with its in-process crash backend and WinHTTP (CMakeLists.txt), as
 * Warlock's daemon uses it (crates/warlock/src/diagnostics.rs there), whose
 * choices these follow:
 *
 * - Only in releases: the plugin's and the installer's DSNs are built in
 *   only for a tag's build, or a trial's (CHRONOTV_DSNS, CMakeLists.txt). Any
 *   other build passes "" and sends nothing.
 * - Off when the process's environment has DO_NOT_TRACK set to anything but
 *   empty, 0 or false: OBS's for the plugin, Windows Installer's for the
 *   custom actions.
 * - The same user, "anonymous", on every computer, set before any session:
 *   otherwise sentry-native puts the installation ID it keeps in its
 *   database on every event and session.
 * - The modules an event lists keep only their file names (before_send):
 *   their paths can name the user's folder.
 * - Crashes only in ChronoTV's code. Starting, the in-process backend
 *   makes itself the process's unhandled-exception filter and the C
 *   runtime's SIGABRT handler, and sets the error mode to
 *   SEM_FAILCRITICALERRORS (startup_inproc_backend in
 *   src/backends/sentry_backend_inproc.c, alike in 0.17.6 and 0.17.7). In
 *   OBS it would report every crash of the process as ours, OBS's and its
 *   other plugins' too, and its filter never calls the one it replaced, so
 *   OBS's crash log and dialog would be gone. So all three are put back
 *   right after sentry_init(), and each entry point into ChronoTV's
 *   code reports its own crashes (chronotv_diagnostics_crashed()) through
 *   sentry_handle_exception(), the SDK's call for exceptions handled by hand.
 *   The backend's handler thread writes the crash to the database, and the
 *   next start sends it. Updating sentry-native means reading
 *   startup_inproc_backend again. */

#include "diagnostics.h"

#include <inttypes.h>
#include <math.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

#ifndef CHRONOTV_RELEASE
#error "CMakeLists.txt defines CHRONOTV_RELEASE and CHRONOTV_ENVIRONMENT"
#endif

/* How long stopping waits for what's left to be sent. */
#define SHUTDOWN_TIMEOUT_MS 2000

/* What MSVC's throw raises: a C++ exception, which code above the entry
 * point may yet catch. */
#define CPP_EXCEPTION 0xE06D7363u

static volatile LONG running;
static chronotv_diagnostics_log_t sdk_log;

/* The unhandled-exception filter the backend replaces. */
static LPTOP_LEVEL_EXCEPTION_FILTER replaced_filter;

/* Stands in for the replaced filter while sentry_init() runs, so that the
 * process is never without one: it hands everything on. */
static LONG WINAPI forward(EXCEPTION_POINTERS *exception)
{
	return replaced_filter ? replaced_filter(exception) : EXCEPTION_CONTINUE_SEARCH;
}

static bool is_space(wchar_t c)
{
	return c == L' ' || c == L'\t' || c == L'\r' || c == L'\n';
}

/* Whether the n characters at a are b, a lowercase ASCII string, ignoring
 * ASCII case only: _wcsnicmp folds by the current locale. */
static bool ascii_iequal(const wchar_t *a, size_t n, const char *b)
{
	for (size_t i = 0; i < n; i++) {
		wchar_t c = a[i];

		if (c >= L'A' && c <= L'Z')
			c += L'a' - L'A';
		if (!b[i] || c != (wchar_t)(unsigned char)b[i])
			return false;
	}
	return b[n] == '\0';
}

bool chronotv_do_not_track(const wchar_t *value)
{
	size_t n;

	if (!value)
		return false;
	while (is_space(*value))
		value++;
	n = wcslen(value);
	while (n && is_space(value[n - 1]))
		n--;
	return n && !ascii_iequal(value, n, "0") && !ascii_iequal(value, n, "false");
}

/* Whether this process's environment asks for no tracking. */
static bool turned_off(void)
{
	wchar_t value[64];
	const DWORD n = GetEnvironmentVariableW(L"DO_NOT_TRACK", value, _countof(value));

	/* Unset or empty; or longer than any of the values that don't count. */
	if (n == 0)
		return false;
	if (n >= _countof(value))
		return true;
	return chronotv_do_not_track(value);
}

static void logger(sentry_level_t level, const char *message, va_list args, void *userdata)
{
	const chronotv_diagnostics_log_t log = sdk_log;
	char text[1024];

	UNREFERENCED_PARAMETER(level);
	UNREFERENCED_PARAMETER(userdata);
	if (!log)
		return;
	vsnprintf(text, sizeof(text), message, args);
	log(text);
}

static const char *file_name(const char *path)
{
	const char *name = path;

	for (const char *p = path; *p; p++)
		if (*p == '\\' || *p == '/')
			name = p + 1;
	return name;
}

/* The fields of a module the SDK lists in debug_meta. */
static const char *const IMAGE_KEYS[] = {
	"type", "arch", "image_addr", "image_size", "code_file", "code_id", "debug_file", "debug_id",
};

/* Cuts the paths of the modules an event lists to their file names. The
 * SDK's list is shared and frozen, so it's rebuilt, each module copied field
 * by field, as Warlock's before_send does. */
static sentry_value_t before_send(sentry_value_t event, sentry_hint_t *hint, void *data)
{
	const sentry_value_t images = sentry_value_get_by_key(sentry_value_get_by_key(event, "debug_meta"), "images");
	const size_t count = sentry_value_get_length(images);
	sentry_value_t rebuilt;
	sentry_value_t meta;

	UNREFERENCED_PARAMETER(hint);
	UNREFERENCED_PARAMETER(data);
	if (!count)
		return event;
	rebuilt = sentry_value_new_list();
	for (size_t i = 0; i < count; i++) {
		const sentry_value_t image = sentry_value_get_by_index(images, i);
		const sentry_value_t copy = sentry_value_new_object();

		for (size_t k = 0; k < _countof(IMAGE_KEYS); k++) {
			const char *key = IMAGE_KEYS[k];
			const sentry_value_t field = sentry_value_get_by_key(image, key);

			if (sentry_value_is_null(field))
				continue;
			if (strcmp(key, "code_file") == 0 || strcmp(key, "debug_file") == 0)
				sentry_value_set_by_key(
					copy, key, sentry_value_new_string(file_name(sentry_value_as_string(field))));
			else
				sentry_value_set_by_key(copy, key, sentry_value_incref(field));
		}
		sentry_value_append(rebuilt, copy);
	}
	meta = sentry_value_new_object();
	sentry_value_set_by_key(meta, "images", rebuilt);
	sentry_value_set_by_key(event, "debug_meta", meta);
	return event;
}

/* A string value of HKLM\key\name, in UTF-8. */
static bool registry_string(const wchar_t *key, const wchar_t *name, char *out, int size)
{
	wchar_t value[256];
	DWORD bytes = sizeof(value);

	if (RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_SZ, NULL, value, &bytes) != ERROR_SUCCESS)
		return false;
	return WideCharToMultiByte(CP_UTF8, 0, value, -1, out, size, NULL, NULL) > 0;
}

static void set_string(sentry_value_t object, const char *key, const char *value)
{
	sentry_value_set_by_key(object, key, sentry_value_new_string(value));
}

/* This computer, without anything that identifies it, as the "system"
 * context: Windows' version and build, the processor, its threads, the
 * memory in GiB, and the architecture, as Warlock's system() has them. */
static void set_system_context(void)
{
	static const wchar_t VERSION[] = L"SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
	const sentry_value_t system = sentry_value_new_object();
	char text[256];
	char cpu[256];
	DWORD ubr;
	DWORD bytes = sizeof(ubr);
	MEMORYSTATUSEX memory = {sizeof(memory)};

	if (registry_string(VERSION, L"DisplayVersion", text, sizeof(text)))
		set_string(system, "windows_version", text);
	if (registry_string(VERSION, L"CurrentBuild", text, sizeof(text))) {
		char build[300];

		if (RegGetValueW(HKEY_LOCAL_MACHINE, VERSION, L"UBR", RRF_RT_REG_DWORD, NULL, &ubr, &bytes) ==
		    ERROR_SUCCESS)
			snprintf(build, sizeof(build), "%s.%lu", text, (unsigned long)ubr);
		else
			snprintf(build, sizeof(build), "%s", text);
		set_string(system, "windows_build", build);
	}
	if (registry_string(L"HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0", L"ProcessorNameString", cpu,
			    sizeof(cpu))) {
		char *start = cpu;
		size_t n;

		while (*start == ' ')
			start++;
		n = strlen(start);
		while (n && start[n - 1] == ' ')
			start[--n] = '\0';
		set_string(system, "cpu", start);
	}
	sentry_value_set_by_key(system, "cpu_threads",
				sentry_value_new_int32((int32_t)GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)));
	if (GlobalMemoryStatusEx(&memory))
		sentry_value_set_by_key(system, "memory_gib",
					sentry_value_new_double(round((double)memory.ullTotalPhys / (1ull << 30))));
	set_string(system, "arch", "x86_64");
	sentry_set_context("system", system);
}

bool chronotv_diagnostics_start(const char *dsn, const wchar_t *database, chronotv_diagnostics_log_t log,
				sentry_transport_t *transport)
{
	sentry_options_t *options;
	sentry_value_t user;
	UINT error_mode;
	_crt_signal_t abort_handler;
	int failed;

	if (running || !dsn || !*dsn || turned_off()) {
		if (transport)
			sentry_transport_free(transport);
		return running != 0;
	}

	options = sentry_options_new();
	sentry_options_set_dsn(options, dsn);
	sentry_options_set_release(options, CHRONOTV_RELEASE);
	sentry_options_set_environment(options, CHRONOTV_ENVIRONMENT);
	sentry_options_set_database_pathw(options, database);
	sentry_options_set_traces_sample_rate(options, 1.0);
	/* A session starts by hand (chronotv_diagnostics_session()), once the user is
	 * set: the SDK's own would carry its installation ID. */
	sentry_options_set_auto_session_tracking(options, 0);
	sentry_options_set_shutdown_timeout(options, SHUTDOWN_TIMEOUT_MS);
	sentry_options_set_before_send(options, before_send, NULL);
	if (log) {
		/* What the SDK says of itself, from warnings up; not while
		 * crashing, when the log's locks may be held. */
		sdk_log = log;
		sentry_options_set_debug(options, 1);
		sentry_options_set_logger_level(options, SENTRY_LEVEL_WARNING);
		sentry_options_set_logger_enabled_when_crashed(options, 0);
		sentry_options_set_logger(options, logger, NULL);
	}
	if (transport)
		sentry_options_set_transport(options, transport);

	/* What the backend replaces, put back once it has started. SIG_GET
	 * reads the handler without changing it. */
	error_mode = GetErrorMode();
	abort_handler = signal(SIGABRT, SIG_GET);
	replaced_filter = SetUnhandledExceptionFilter(forward);
	failed = sentry_init(options);
	SetUnhandledExceptionFilter(replaced_filter);
	if (abort_handler != SIG_ERR)
		signal(SIGABRT, abort_handler);
	SetErrorMode(error_mode);
	if (failed) {
		sdk_log = NULL;
		return false;
	}

	/* The same user on every computer, in place of the installation ID. */
	user = sentry_value_new_object();
	set_string(user, "id", "anonymous");
	sentry_set_user(user);
	InterlockedExchange(&running, 1);
	set_system_context();
	return true;
}

void chronotv_diagnostics_stop(void)
{
	_crt_signal_t abort_handler;

	if (!InterlockedExchange(&running, 0))
		return;
	/* Closing, the backend puts back the SIGABRT handler it found at
	 * start, which may since have changed. The filter it puts back only if
	 * its own is still there. */
	abort_handler = signal(SIGABRT, SIG_GET);
	sentry_close();
	if (abort_handler != SIG_ERR)
		signal(SIGABRT, abort_handler);
	sdk_log = NULL;
}

bool chronotv_diagnostics_on(void)
{
	return running != 0;
}

const char *chronotv_diagnostics_state(const char *dsn)
{
	if (running)
		return "ChronoTV sends diagnostics (PRIVACY.md)";
	if (!dsn || !*dsn)
		return "this build of ChronoTV isn't a release, so it sends no diagnostics";
	if (turned_off())
		return "DO_NOT_TRACK is set, so ChronoTV sends no diagnostics";
	return "Sentry's SDK wouldn't start, so ChronoTV sends no diagnostics";
}

void chronotv_diagnostics_session(void)
{
	if (running)
		sentry_start_session();
}

int chronotv_diagnostics_crashed(const EXCEPTION_POINTERS *exception)
{
	const DWORD code = exception->ExceptionRecord->ExceptionCode;
	sentry_ucontext_t context;

	/* Breakpoints and single steps are a debugger's, and code above may yet
	 * catch a C++ exception. A stack overflow leaves too little stack to
	 * report it: the crash goes on to OBS's handler unreported. */
	if (!running || code == EXCEPTION_BREAKPOINT || code == EXCEPTION_SINGLE_STEP || code == CPP_EXCEPTION ||
	    code == EXCEPTION_STACK_OVERFLOW)
		return EXCEPTION_CONTINUE_SEARCH;
	memset(&context, 0, sizeof(context));
	context.exception_ptrs = *exception;
	sentry_handle_exception(&context);
	return EXCEPTION_CONTINUE_SEARCH;
}

void chronotv_diagnostics_warning(const char *text)
{
	sentry_value_t breadcrumb;

	if (!running)
		return;
	breadcrumb = sentry_value_new_breadcrumb("default", text);
	set_string(breadcrumb, "level", "warning");
	sentry_add_breadcrumb(breadcrumb);
}

void chronotv_diagnostics_error(const char *text)
{
	if (running)
		sentry_capture_event(sentry_value_new_message_event(SENTRY_LEVEL_ERROR, "chronotv", text));
}

void chronotv_diagnostics_tag(const char *key, const char *value)
{
	if (running)
		sentry_set_tag(key, value);
}

void chronotv_diagnostics_untag(const char *key)
{
	if (running)
		sentry_remove_tag(key);
}

/* The names of enum chronotv_timesync_problem's bits, in order. */
static const char *const PROBLEMS[] = {"not-steered", "not-automatic", "triggered", "poll-too-long"};

/* Windows Time's Type, as it documents it; anything else is "other". */
static const char *type_name(const wchar_t *type)
{
	static const char *const TYPES[][2] = {{"ntp", "NTP"},
					       {"nt5ds", "NT5DS"},
					       {"allsync", "AllSync"},
					       {"nosync", "NoSync"}};

	if (!*type)
		return "none";
	for (size_t i = 0; i < _countof(TYPES); i++)
		if (ascii_iequal(type, wcslen(type), TYPES[i][0]))
			return TYPES[i][1];
	return "other";
}

/* A counter of Windows Time's, or null if it couldn't be read. */
static sentry_value_t counter(int64_t value)
{
	return value == CHRONOTV_TIMESYNC_UNKNOWN ? sentry_value_new_null() : sentry_value_new_int64(value);
}

void chronotv_diagnostics_clock(const struct chronotv_timesync_state *state, bool complete)
{
	const uint32_t problems = chronotv_timesync_problems(state);
	const char *advice = chronotv_timesync_advice_name(chronotv_timesync_advice(state));
	char names[CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE];
	char servers[512];
	char why[64] = "";
	char sources[16] = "unknown";
	char offset_ms[32] = "unknown";
	sentry_value_t clock;

	if (!running)
		return;
	for (size_t i = 0; i < _countof(PROBLEMS); i++) {
		if (!(problems & (1u << i)))
			continue;
		if (*why)
			strcat_s(why, sizeof(why), "+");
		strcat_s(why, sizeof(why), PROBLEMS[i]);
	}
	chronotv_timesync_source_names(chronotv_timesync_sources(state), names);
	/* What fit, if not all of it. */
	chronotv_timesync_ntp_server_redacted(state->ntp_server, servers, sizeof(servers));

	clock = sentry_value_new_object();
	sentry_value_set_by_key(clock, "disciplined", sentry_value_new_bool(problems == 0));
	set_string(clock, "problems", *why ? why : "none");
	sentry_value_set_by_key(clock, "steered", sentry_value_new_bool(state->steered));
	sentry_value_set_by_key(clock, "w32time_running", sentry_value_new_bool(state->w32time_running));
	sentry_value_set_by_key(clock, "w32time_automatic", sentry_value_new_bool(state->w32time_automatic));
	sentry_value_set_by_key(clock, "w32time_triggered", sentry_value_new_bool(state->w32time_triggered));
	sentry_value_set_by_key(clock, "poll_s", sentry_value_new_int64(state->poll_s));
	sentry_value_set_by_key(clock, "policy_managed", sentry_value_new_bool(state->policy_managed));
	set_string(clock, "type", type_name(state->type));
	set_string(clock, "sources", names);
	set_string(clock, "ntp_server", servers);
	sentry_value_set_by_key(clock, "ntp_sources", counter(state->ntp_sources));
	sentry_value_set_by_key(clock, "offset_us", counter(state->offset_us));
	set_string(clock, "advice", advice);
	sentry_value_set_by_key(clock, "complete", sentry_value_new_bool(complete));
	sentry_set_context("clock", clock);
	/* Sentry keeps tags on transactions, not contexts, so what says why a
	 * clock fails is a tag too. */
	if (state->ntp_sources != CHRONOTV_TIMESYNC_UNKNOWN)
		snprintf(sources, sizeof(sources), "%" PRId32, state->ntp_sources);
	if (state->offset_us != CHRONOTV_TIMESYNC_UNKNOWN)
		snprintf(offset_ms, sizeof(offset_ms), "%" PRId64, (state->offset_us + 500) / 1000);
	sentry_set_tag("clock.disciplined", problems ? "no" : "yes");
	sentry_set_tag("clock.problems", *why ? why : "none");
	sentry_set_tag("clock.advice", advice);
	sentry_set_tag("clock.ntp_sources", sources);
	sentry_set_tag("clock.offset_ms", offset_ms);
	sentry_set_tag("clock.sources", names);
}

sentry_transaction_t *chronotv_diagnostics_begin(const char *name, const char *operation)
{
	sentry_transaction_context_t *context;

	if (!running)
		return NULL;
	context = sentry_transaction_context_new(name, operation);
	return context ? sentry_transaction_start(context, sentry_value_new_null()) : NULL;
}

void chronotv_diagnostics_data(sentry_transaction_t *transaction, const char *key, sentry_value_t value)
{
	if (transaction)
		sentry_transaction_set_data(transaction, key, value);
	else
		sentry_value_decref(value);
}

void chronotv_diagnostics_end(sentry_transaction_t *transaction, sentry_span_status_t status)
{
	if (!transaction)
		return;
	sentry_transaction_set_status(transaction, status);
	sentry_transaction_finish(transaction);
}
