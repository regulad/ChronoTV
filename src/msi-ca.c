// SPDX-License-Identifier: AGPL-3.0-or-later

/* The installer's custom actions, which Windows Installer runs from this DLL
 * (AGENTS.md, "Keeping the clock accurate"): the installer's half of keeping
 * the clock accurate, which takes the administrator rights only it has, and
 * a check of the processor.
 *
 * - CheckProcessor, before the launch conditions: whether this is an x86-64
 *   PC, and whether its processor has AVX2, which the plugin is compiled for
 *   (AGENTS.md, "Scope" and "Building"). This DLL is compiled without AVX2
 *   (CMakeLists.txt), so that it runs where the plugin can't, and setup can
 *   say so.
 * - CheckClock, before the pages: whether the clock passes the plugin's own
 *   check (timesync.c), and whether Group Policy manages Windows Time, for
 *   the pages to say so. Where either holds, the pages gray out "Keep this
 *   computer's clock accurate," which it unticks where Group Policy
 *   manages a clock that fails. Where the clock passes but Windows Time
 *   doesn't use Cloudflare's server, and could
 *   (chronotv_timesync_server_offered), the Clock page offers it.
 * - ApplyClock, when "Keep this computer's clock accurate" is ticked, at
 *   install or repair: Microsoft's high-accuracy profile for Windows Time,
 *   and Windows Time kept running. It changes nothing on a computer that
 *   passes the check already, or whose time settings Group Policy manages.
 * - ApplyServer, when "Use Cloudflare's time server" is ticked, at install
 *   or upgrade: Cloudflare's server where the offer holds, which it checks
 *   again, so that an upgrade from a version that left Windows' own server
 *   gets it too, though its clock passes and ApplyClock changes nothing.
 * - ResetClock, when "Reset time settings (not recommended)" is ticked as
 *   ChronoTV is removed: Windows' own reset of Windows Time.
 *
 * ApplyClock, ApplyServer and ResetClock run deferred, as SYSTEM, and check
 * for themselves: they read no properties. None fails the install: what one
 * can't do it says in the install's log (msiexec /l*v), and the plugin warns
 * at OBS's start while the clock still fails the check.
 *
 * ApplyClock and ApplyServer have no rollback action: they're the last
 * actions before InstallFinalize, so only cancelling during one would roll
 * the install back around it, and its settings are then left as it made
 * them.
 *
 * Diagnostics (AGENTS.md, "Diagnostics"; PRIVACY.md): every action reports
 * to Sentry's chronotv-installer project (diagnostics.h), as
 * Warlock's custom actions do, unless DO_NOT_TRACK is set in its own
 * environment:
 * - each action as a transaction, with what it found and did, and its
 *   failures as errors; the crashes of its own code;
 * - the install's kind (install, upgrade, repair, uninstall), its UI, and
 *   the options chosen, which immediate actions read from its properties
 *   (deferred ones can't);
 * - how the install ended: Finished after InstallFinalize; Failed and
 *   Cancelled from the Failed and Cancelled pages' Finish, or, without the
 *   full UI, as the execute sequence's ending actions; and why it refused
 *   to install, if it did, from the launch conditions' properties, which
 *   makes a failure a failed precondition rather than an error.
 * Windows Installer may unload this DLL between actions, so each starts
 * and stops the diagnostics itself. */

#include "diagnostics.h"
#include "timesync.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <msi.h>
#include <msiquery.h>

/* The installer's Sentry project, regulad/chronotv-installer
 * (platform native, from regulad/homelab's tofu/sentry), built in only for a
 * release (CHRONOTV_DSNS, CMakeLists.txt). A DSN only lets a client send events,
 * so it isn't a secret. */
#if CHRONOTV_DSNS
#define DSN "https://74beb885dbd243f6d0c68f8c96475e96@o4506961510596608.ingest.us.sentry.io/4512545198047232"
#else
#define DSN ""
#endif

/* The properties CheckProcessor sets, which the launch conditions read; the
 * MSI builder (installer/src/main.rs) names them too. */
#define X64_FOUND L"X64FOUND"
#define AVX2_FOUND L"AVX2FOUND"
/* The properties CheckClock sets, which the pages' conditions read; the MSI
 * builder names them too. */
#define CLOCK_OK L"CLOCKOK"
#define CLOCK_POLICY L"CLOCKPOLICY"
#define CLOUDFLARE_OFFER L"CLOUDFLAREOFFER"
/* The checkbox "Keep this computer's clock accurate", ticked by default. */
#define FIX_CLOCK L"FIXCLOCK"
/* For the diagnostics: the offer's checkbox, "Use Cloudflare's time
 * server", ticked by default; the MSI builder names it too. */
#define USE_CLOUDFLARE L"USECLOUDFLARE"
/* For the diagnostics: the remove path's "Reset time settings (not
 * recommended)", and what the launch conditions' searches set; the MSI
 * builder names them too. */
#define RESET_CLOCK L"RESETCLOCK"
#define OBS_FOUND L"OBSFOUND"
#define RUNTIME_FOUND L"VCRUNTIME140"

#define W32TIME L"W32Time"
#define PARAMETERS_KEY L"SYSTEM\\CurrentControlSet\\Services\\W32Time\\Parameters"
#define CONFIG_KEY L"SYSTEM\\CurrentControlSet\\Services\\W32Time\\Config"
#define NTP_CLIENT_KEY L"SYSTEM\\CurrentControlSet\\Services\\W32Time\\TimeProviders\\NtpClient"

/* How long to wait for Windows Time to start or stop, and for w32tm. */
#define WAIT_MS 30000

static void say_text(MSIHANDLE install, const wchar_t *text)
{
	const MSIHANDLE record = MsiCreateRecord(0);

	if (!record)
		return;
	MsiRecordSetStringW(record, 0, text);
	MsiProcessMessage(install, INSTALLMESSAGE_INFO, record);
	MsiCloseHandle(record);
}

/* A line in the install's log. */
static void say(MSIHANDLE install, const wchar_t *format, ...)
{
	wchar_t text[2048];
	va_list args;

	va_start(args, format);
	_vsnwprintf_s(text, _countof(text), _TRUNCATE, format, args);
	va_end(args);
	say_text(install, text);
}

/* The current action's failures, which make its transaction's status an
 * internal error. */
static unsigned failures;

/* A failure: a line in the install's log, and an error in the diagnostics.
 * They name only Windows Time's own keys, its service and w32tm. */
static void fail(MSIHANDLE install, const wchar_t *format, ...)
{
	wchar_t text[2048];
	char utf8[4096];
	va_list args;

	va_start(args, format);
	_vsnwprintf_s(text, _countof(text), _TRUNCATE, format, args);
	va_end(args);
	failures++;
	say_text(install, text);
	if (WideCharToMultiByte(CP_UTF8, 0, text, -1, utf8, sizeof(utf8), NULL, NULL) > 0)
		chronotv_diagnostics_error(utf8);
}

/* Whether property is set to anything. Deferred actions see none. */
static bool has(MSIHANDLE install, const wchar_t *property)
{
	wchar_t value[2];
	DWORD size = _countof(value);
	const UINT rc = MsiGetPropertyW(install, property, value, &size);

	return rc == ERROR_MORE_DATA || (rc == ERROR_SUCCESS && size > 0);
}

/* What kind of install this is. */
static const char *install_kind(MSIHANDLE install)
{
	wchar_t remove[8];
	DWORD size = _countof(remove);

	if (MsiGetPropertyW(install, L"REMOVE", remove, &size) == ERROR_SUCCESS && _wcsicmp(remove, L"ALL") == 0)
		return "uninstall";
	if (has(install, L"Installed"))
		return "repair";
	if (has(install, L"OLDERFOUND"))
		return "upgrade";
	return "install";
}

/* How much of its UI it shows. */
static const char *install_ui(MSIHANDLE install)
{
	wchar_t level[8];
	DWORD size = _countof(level);

	if (MsiGetPropertyW(install, L"UILevel", level, &size) != ERROR_SUCCESS)
		return "unknown";
	switch (_wtoi(level)) {
	case 2:
		return "none";
	case 3:
		return "basic";
	case 4:
		return "reduced";
	case 5:
		return "full";
	default:
		return "unknown";
	}
}

static void set_bool(sentry_value_t object, const char *key, bool value)
{
	sentry_value_set_by_key(object, key, sentry_value_new_bool(value));
}

/* The install's kind, its UI, the options chosen and what the searches
 * found, as the "install" context: none of it identifying. The clock's state
 * is the clock context's (chronotv_diagnostics_clock), not CheckClock's
 * properties, which the execute sequence doesn't get. */
static void set_install_context(MSIHANDLE install)
{
	const char *kind = install_kind(install);
	const char *ui = install_ui(install);
	sentry_value_t facts;

	if (!chronotv_diagnostics_on())
		return;
	facts = sentry_value_new_object();
	sentry_value_set_by_key(facts, "kind", sentry_value_new_string(kind));
	sentry_value_set_by_key(facts, "ui", sentry_value_new_string(ui));
	/* This version, removed by a newer one's install. */
	set_bool(facts, "upgrading", has(install, L"UPGRADINGPRODUCTCODE"));
	set_bool(facts, "fix_clock", has(install, FIX_CLOCK));
	set_bool(facts, "cloudflare_offered", has(install, CLOUDFLARE_OFFER));
	set_bool(facts, "use_cloudflare", has(install, USE_CLOUDFLARE));
	set_bool(facts, "reset_clock", has(install, RESET_CLOCK));
	set_bool(facts, "x64_found", has(install, X64_FOUND));
	set_bool(facts, "avx2_found", has(install, AVX2_FOUND));
	set_bool(facts, "obs_found", has(install, OBS_FOUND));
	set_bool(facts, "runtime_found", has(install, RUNTIME_FOUND));
	set_bool(facts, "older_found", has(install, L"OLDERFOUND"));
	set_bool(facts, "newer_found", has(install, L"NEWERFOUND"));
	sentry_set_context("install", facts);
	chronotv_diagnostics_tag("install.kind", kind);
	chronotv_diagnostics_tag("install.ui", ui);
}

/* Starts the diagnostics for an action, keeping what isn't sent yet in the
 * temporary folder of the account it runs as, and its transaction. Deferred
 * actions read no properties, so theirs has no install context. */
static sentry_transaction_t *begin(MSIHANDLE install, const char *name, const char *operation, bool deferred)
{
	wchar_t database[MAX_PATH + 1];
	const DWORD n = GetTempPath2W(_countof(database), database);

	failures = 0;
	if (n && n < _countof(database) && wcscat_s(database, _countof(database), L"ChronoTV-installer") == 0)
		chronotv_diagnostics_start(DSN, database, NULL, NULL);
	say(install, L"%hs: %hs", name, chronotv_diagnostics_state(DSN));
	if (!deferred)
		set_install_context(install);
	return chronotv_diagnostics_begin(name, operation);
}

/* Finishes the action's transaction, an internal error if it failed at
 * something, and stops the diagnostics. */
static void end(sentry_transaction_t *transaction, sentry_span_status_t status)
{
	chronotv_diagnostics_end(
		transaction, status == SENTRY_SPAN_STATUS_OK && failures ? SENTRY_SPAN_STATUS_INTERNAL_ERROR : status);
	chronotv_diagnostics_stop();
}

/* The state, as the plugin logs it. */
static void say_state(MSIHANDLE install, const wchar_t *action, const struct chronotv_timesync_state *state,
		      bool complete)
{
	char names[CHRONOTV_TIMESYNC_SOURCE_NAMES_SIZE];

	chronotv_timesync_source_names(chronotv_timesync_sources(state), names);
	say(install,
	    L"%ls: problems 0x%x (steered %d, Windows Time running %d, automatic %d, triggered %d, polls every %lu s, "
	    L"at most %u allowed), set by Group Policy %d, sources %hs, Type \"%ls\", NtpServer \"%ls\"; Windows Time's "
	    L"NTP sources %ld, offset %lld us (-1 unknown); advice %hs%ls",
	    action, chronotv_timesync_problems(state), state->steered, state->w32time_running, state->w32time_automatic,
	    state->w32time_triggered, (unsigned long)state->poll_s, CHRONOTV_TIMESYNC_MAX_POLL_S, state->policy_managed,
	    names, state->type, state->ntp_server, (long)state->ntp_sources, (long long)state->offset_us,
	    chronotv_timesync_advice_name(chronotv_timesync_advice(state)),
	    complete ? L"" : L"; some settings couldn't be read");
}

/* Finds whether this is an x86-64 PC, and whether its processor has AVX2.
 * On an Arm PC, this DLL runs under Windows' x64 emulation, which shows it
 * the processor it emulates, AVX2 included from Windows 11 24H2 on; only
 * IsWow64Process2 reports the PC's own (Microsoft Learn, "How emulation
 * works on Arm" and "Adjust emulation settings on Arm"). */
static void check_processor(MSIHANDLE install)
{
	sentry_transaction_t *t = begin(install, "CheckProcessor", "msi.custom_action", false);
	USHORT process = IMAGE_FILE_MACHINE_UNKNOWN;
	USHORT native = IMAGE_FILE_MACHINE_UNKNOWN;
	/* Documented for Windows 10 2004 and later, which Windows 11 is. */
	const bool avx2 = IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE);
	bool x64 = true;

	if (IsWow64Process2(GetCurrentProcess(), &process, &native))
		x64 = native == IMAGE_FILE_MACHINE_AMD64;
	else
		/* Not refused for want of an answer: on an Arm PC, OBS would only
		 * decline to load the plugin. */
		fail(install, L"CheckProcessor: IsWow64Process2 failed (%lu)", GetLastError());
	say(install, L"CheckProcessor: native machine 0x%04x, x86-64 %d, AVX2 %d", native, x64, avx2);
	MsiSetPropertyW(install, X64_FOUND, x64 ? L"1" : L"");
	MsiSetPropertyW(install, AVX2_FOUND, avx2 ? L"1" : L"");
	chronotv_diagnostics_data(t, "x64", sentry_value_new_bool(x64));
	chronotv_diagnostics_data(t, "avx2", sentry_value_new_bool(avx2));
	end(t, SENTRY_SPAN_STATUS_OK);
}

UINT __declspec(dllexport) __stdcall CheckProcessor(MSIHANDLE install)
{
	__try {
		check_processor(install);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return ERROR_SUCCESS;
}

/* Checks the clock, for the pages. */
static void check_clock(MSIHANDLE install)
{
	sentry_transaction_t *t = begin(install, "CheckClock", "msi.custom_action", false);
	struct chronotv_timesync_state state;
	const bool complete = chronotv_timesync_read(&state);
	const uint32_t problems = chronotv_timesync_problems(&state);

	say_state(install, L"CheckClock", &state, complete);
	MsiSetPropertyW(install, CLOCK_OK, problems == 0 ? L"1" : L"");
	MsiSetPropertyW(install, CLOCK_POLICY, state.policy_managed ? L"1" : L"");
	/* The pages gray the checkbox out where the clock passes already or
	 * Group Policy manages it, and there it shows whether the clock is kept
	 * accurate: ticked where it passes, unticked where Group Policy keeps
	 * it from passing. ApplyClock changes nothing in either. */
	if (state.policy_managed && problems)
		MsiSetPropertyW(install, FIX_CLOCK, L"");
	/* What ApplyClock would give a clock that fails, offered where it passes
	 * already, as after an upgrade from a version that left Windows' own
	 * server (Parker, 2026-12-08). */
	MsiSetPropertyW(install, CLOUDFLARE_OFFER, chronotv_timesync_server_offered(&state) ? L"1" : L"");
	chronotv_diagnostics_clock(&state, complete);
	chronotv_diagnostics_data(t, "clock.problems", sentry_value_new_int64(problems));
	end(t, SENTRY_SPAN_STATUS_OK);
}

UINT __declspec(dllexport) __stdcall CheckClock(MSIHANDLE install)
{
	__try {
		check_clock(install);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return ERROR_SUCCESS;
}

static bool set_dword(MSIHANDLE install, const wchar_t *key, const wchar_t *name, DWORD value)
{
	const LSTATUS rc = RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, name, REG_DWORD, &value, sizeof(value));

	if (rc != ERROR_SUCCESS)
		fail(install, L"setting %ls\\%ls to %lu: error %ld", key, name, value, rc);
	return rc == ERROR_SUCCESS;
}

static bool set_string(MSIHANDLE install, const wchar_t *key, const wchar_t *name, const wchar_t *value)
{
	const DWORD size = (DWORD)((wcslen(value) + 1) * sizeof(*value));
	const LSTATUS rc = RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, name, REG_SZ, value, size);

	if (rc != ERROR_SUCCESS)
		fail(install, L"setting %ls\\%ls to \"%ls\": error %ld", key, name, value, rc);
	return rc == ERROR_SUCCESS;
}

/* Waits for the service to reach state, or for WAIT_MS. */
static bool wait_for(SC_HANDLE service, DWORD state)
{
	SERVICE_STATUS status;

	for (DWORD waited = 0; waited <= WAIT_MS; waited += 250) {
		if (!QueryServiceStatus(service, &status))
			return false;
		if (status.dwCurrentState == state)
			return true;
		Sleep(250);
	}
	return false;
}

/* Runs %SystemRoot%\System32\w32tm.exe with arguments, logging what it
 * printed and how it exited. Only how it exited goes to the diagnostics. */
static void w32tm(MSIHANDLE install, const wchar_t *arguments)
{
	wchar_t program[MAX_PATH];
	wchar_t command[MAX_PATH + 128];
	SECURITY_ATTRIBUTES inherit = {sizeof(inherit), NULL, TRUE};
	HANDLE read = NULL;
	HANDLE write = NULL;
	STARTUPINFOW startup = {sizeof(startup)};
	PROCESS_INFORMATION process = {0};
	char output[4096];
	DWORD length = 0;
	DWORD available = 0;
	DWORD code = (DWORD)-1;
	wchar_t text[4096];
	int converted;

	const UINT folder = GetSystemDirectoryW(program, MAX_PATH);
	if (!folder || folder >= MAX_PATH - 11) {
		fail(install, L"w32tm %ls: no system folder (error %lu)", arguments, GetLastError());
		return;
	}
	wcscat_s(program, MAX_PATH, L"\\w32tm.exe");
	swprintf_s(command, _countof(command), L"\"%ls\" %ls", program, arguments);

	/* Its output fits the pipe's buffer, so it never waits on us to read. */
	if (!CreatePipe(&read, &write, &inherit, 65536)) {
		fail(install, L"w32tm %ls: no pipe (error %lu)", arguments, GetLastError());
		return;
	}
	SetHandleInformation(read, HANDLE_FLAG_INHERIT, 0);
	startup.dwFlags = STARTF_USESTDHANDLES;
	startup.hStdOutput = write;
	startup.hStdError = write;
	if (!CreateProcessW(program, command, NULL, NULL, TRUE, CREATE_NO_WINDOW, NULL, NULL, &startup, &process)) {
		fail(install, L"w32tm %ls: didn't start (error %lu)", arguments, GetLastError());
		CloseHandle(read);
		CloseHandle(write);
		return;
	}
	CloseHandle(write);
	if (WaitForSingleObject(process.hProcess, WAIT_MS) != WAIT_OBJECT_0) {
		TerminateProcess(process.hProcess, 1);
		fail(install, L"w32tm %ls: still running after %u s, stopped", arguments, WAIT_MS / 1000);
	}
	GetExitCodeProcess(process.hProcess, &code);
	if (PeekNamedPipe(read, NULL, 0, NULL, &available, NULL) && available)
		ReadFile(read, output, min(available, (DWORD)sizeof(output) - 1), &length, NULL);
	/* Console programs print in the OEM code page when redirected. */
	converted = MultiByteToWideChar(CP_OEMCP, 0, output, (int)length, text, _countof(text) - 1);
	text[converted > 0 ? converted : 0] = L'\0';
	say(install, L"w32tm %ls: exit %lu: %ls", arguments, code, text);
	if (code != 0)
		fail(install, L"w32tm %ls: exit %lu", arguments, code);
	CloseHandle(process.hProcess);
	CloseHandle(process.hThread);
	CloseHandle(read);
}

/* Stops the service, if it's running, and waits for it to stop. */
static void stop(MSIHANDLE install, SC_HANDLE service)
{
	SERVICE_STATUS status;

	if (!ControlService(service, SERVICE_CONTROL_STOP, &status) && GetLastError() != ERROR_SERVICE_NOT_ACTIVE)
		fail(install, L"stopping Windows Time: error %lu", GetLastError());
	else if (!wait_for(service, SERVICE_STOPPED))
		fail(install, L"Windows Time didn't stop in %u s", WAIT_MS / 1000);
}

/* Starts the service and waits for it to run. */
static void start(MSIHANDLE install, SC_HANDLE service)
{
	if (!StartServiceW(service, 0, NULL) && GetLastError() != ERROR_SERVICE_ALREADY_RUNNING)
		fail(install, L"starting Windows Time: error %lu", GetLastError());
	else if (!wait_for(service, SERVICE_RUNNING))
		fail(install, L"Windows Time didn't reach running in %u s", WAIT_MS / 1000);
}

/* Windows Time as a service: Automatic, without its start triggers,
 * restarted when it fails (as regulad/dotfiles sets it), and started again.
 *
 * It's stopped first if it's running: Windows Time schedules its next sync
 * by the settings it had, and syncs as it starts. On a Windows Sandbox
 * after Windows' reset, a running Windows Time sent w32tm /config /update
 * instead kept the sync it had scheduled 16384 s ahead, and the clock still
 * failed the check 270 s later. Restarted, it passed within 90 s, as it does
 * when it starts from stopped (2026-12-04). w32tm /resync isn't run: from
 * Windows Installer's custom-action server it's refused, "Access is denied"
 * (0x80070005). */
static void keep_running(MSIHANDLE install, bool triggered)
{
	const DWORD access = SERVICE_CHANGE_CONFIG | SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS;
	SC_HANDLE manager = OpenSCManagerW(NULL, NULL, SC_MANAGER_CONNECT);
	SC_HANDLE service = manager ? OpenServiceW(manager, W32TIME, access) : NULL;
	SERVICE_TRIGGER_INFO no_triggers = {0};
	SC_ACTION restart[3] = {
		{SC_ACTION_RESTART, 60000},
		{SC_ACTION_RESTART, 60000},
		{SC_ACTION_RESTART, 60000},
	};
	SERVICE_FAILURE_ACTIONSW failure = {86400, NULL, NULL, _countof(restart), restart};

	if (!service) {
		fail(install, L"opening Windows Time's service: error %lu", GetLastError());
		goto done;
	}
	if (!ChangeServiceConfigW(service, SERVICE_NO_CHANGE, SERVICE_AUTO_START, SERVICE_NO_CHANGE, NULL, NULL, NULL,
				  NULL, NULL, NULL, NULL))
		fail(install, L"making Windows Time start with Windows: error %lu", GetLastError());
	/* Deleting triggers fails (87) when there are none. */
	if (triggered && !ChangeServiceConfig2W(service, SERVICE_CONFIG_TRIGGER_INFO, &no_triggers))
		fail(install, L"removing Windows Time's start triggers: error %lu", GetLastError());
	if (!ChangeServiceConfig2W(service, SERVICE_CONFIG_FAILURE_ACTIONS, &failure))
		fail(install, L"restarting Windows Time when it fails: error %lu", GetLastError());
	stop(install, service);
	start(install, service);

done:
	if (service)
		CloseServiceHandle(service);
	if (manager)
		CloseServiceHandle(manager);
}

/* Microsoft's high-accuracy profile for Windows Time, and Cloudflare's time
 * server, unless the clock passes the check already, or Group Policy manages
 * it. */
static void apply_clock(MSIHANDLE install)
{
	sentry_transaction_t *t = begin(install, "ApplyClock", "msi.custom_action", true);
	struct chronotv_timesync_state state;
	bool complete = chronotv_timesync_read(&state);
	const uint32_t before = chronotv_timesync_problems(&state);

	say_state(install, L"ApplyClock, before", &state, complete);
	chronotv_diagnostics_clock(&state, complete);
	chronotv_diagnostics_data(t, "clock.problems_before", sentry_value_new_int64(before));
	if (before == 0) {
		say(install, L"ApplyClock: the clock passes the check already, so nothing is changed");
		chronotv_diagnostics_data(t, "changed", sentry_value_new_string("nothing: the clock passes"));
		end(t, SENTRY_SPAN_STATUS_OK);
		return;
	}
	if (state.policy_managed) {
		say(install, L"ApplyClock: Group Policy manages Windows Time, so nothing is changed");
		chronotv_diagnostics_data(t, "changed", sentry_value_new_string("nothing: Group Policy manages it"));
		end(t, SENTRY_SPAN_STATUS_OK);
		return;
	}

	/* Cloudflare's server in place of Windows' own, or of another public
	 * service, as Parker decided (2026-12-08): nearer, so its round trip, by
	 * half of which an offset can be off, is shorter. An organization's
	 * server stays, and so does Type. */
	if (chronotv_timesync_server_replaceable(&state))
		set_string(install, PARAMETERS_KEY, L"NtpServer", CHRONOTV_TIMESYNC_SERVER);
	else
		say(install, L"ApplyClock: NtpServer names an organization's server, or isn't used, so it stays");

	/* Microsoft's "Configuring systems for high accuracy", with
	 * MaxAllowedPhaseOffset 1 for 1-second accuracy. UtilizeSslTimeData takes
	 * effect at Windows' next start. */
	set_dword(install, CONFIG_KEY, L"MinPollInterval", 6);
	set_dword(install, CONFIG_KEY, L"MaxPollInterval", 6);
	set_dword(install, CONFIG_KEY, L"UpdateInterval", 100);
	set_dword(install, CONFIG_KEY, L"FrequencyCorrectRate", 2);
	set_dword(install, CONFIG_KEY, L"UtilizeSslTimeData", 0);
	set_dword(install, CONFIG_KEY, L"MaxAllowedPhaseOffset", 1);
	set_dword(install, NTP_CLIENT_KEY, L"SpecialPollInterval", 64);

	keep_running(install, state.w32time_triggered);

	complete = chronotv_timesync_read(&state);
	say_state(install, L"ApplyClock, after", &state, complete);
	chronotv_diagnostics_clock(&state, complete);
	chronotv_diagnostics_data(t, "changed", sentry_value_new_string("applied"));
	/* Windows Time may not have synced yet: not a failure. */
	chronotv_diagnostics_data(t, "clock.problems_after",
				  sentry_value_new_int64(chronotv_timesync_problems(&state)));
	end(t, SENTRY_SPAN_STATUS_OK);
}

UINT __declspec(dllexport) __stdcall ApplyClock(MSIHANDLE install)
{
	__try {
		apply_clock(install);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return ERROR_SUCCESS;
}

/* Restarts Windows Time, for it to take a new server: running, it keeps the
 * sync it scheduled (keep_running). */
static void restart(MSIHANDLE install)
{
	SC_HANDLE manager = OpenSCManagerW(NULL, NULL, SC_MANAGER_CONNECT);
	SC_HANDLE service =
		manager ? OpenServiceW(manager, W32TIME, SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS) : NULL;

	if (service) {
		stop(install, service);
		start(install, service);
		CloseServiceHandle(service);
	} else {
		fail(install, L"opening Windows Time's service: error %lu", GetLastError());
	}
	if (manager)
		CloseServiceHandle(manager);
}

/* Cloudflare's time server where the clock passes the check already, but
 * Windows Time doesn't use it, and could (chronotv_timesync_server_offered): what
 * ApplyClock gives a clock that fails, for an upgrade from a version that
 * left Windows' own server, as Parker asked (2026-12-08). It checks the
 * offer again, since a silent install never ran CheckClock. */
static void apply_server(MSIHANDLE install)
{
	sentry_transaction_t *t = begin(install, "ApplyServer", "msi.custom_action", true);
	struct chronotv_timesync_state state;
	bool complete = chronotv_timesync_read(&state);

	say_state(install, L"ApplyServer, before", &state, complete);
	if (!chronotv_timesync_server_offered(&state)) {
		say(install, L"ApplyServer: Cloudflare's server isn't offered here, so nothing is changed");
		chronotv_diagnostics_data(t, "changed", sentry_value_new_string("nothing: not offered"));
		end(t, SENTRY_SPAN_STATUS_OK);
		return;
	}
	if (set_string(install, PARAMETERS_KEY, L"NtpServer", CHRONOTV_TIMESYNC_SERVER))
		restart(install);

	complete = chronotv_timesync_read(&state);
	say_state(install, L"ApplyServer, after", &state, complete);
	chronotv_diagnostics_clock(&state, complete);
	chronotv_diagnostics_data(t, "changed", sentry_value_new_string("applied"));
	/* Windows Time may not have synced from it yet: not a failure. */
	chronotv_diagnostics_data(t, "clock.problems_after",
				  sentry_value_new_int64(chronotv_timesync_problems(&state)));
	end(t, SENTRY_SPAN_STATUS_OK);
}

UINT __declspec(dllexport) __stdcall ApplyServer(MSIHANDLE install)
{
	__try {
		apply_server(install);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return ERROR_SUCCESS;
}

/* Windows' own reset of Windows Time. */
static void reset_clock(MSIHANDLE install)
{
	sentry_transaction_t *t = begin(install, "ResetClock", "msi.custom_action", true);
	struct chronotv_timesync_state state;
	bool complete = chronotv_timesync_read(&state);
	SC_HANDLE manager;
	SC_HANDLE service;

	say_state(install, L"ResetClock, before", &state, complete);
	chronotv_diagnostics_data(t, "clock.problems_before",
				  sentry_value_new_int64(chronotv_timesync_problems(&state)));

	/* Microsoft's reset: stop it, unregister and register it, start it. */
	manager = OpenSCManagerW(NULL, NULL, SC_MANAGER_CONNECT);
	service = manager ? OpenServiceW(manager, W32TIME, SERVICE_STOP | SERVICE_QUERY_STATUS) : NULL;
	if (service)
		stop(install, service);
	else
		fail(install, L"opening Windows Time's service: error %lu", GetLastError());
	if (service)
		CloseServiceHandle(service);

	w32tm(install, L"/unregister");
	w32tm(install, L"/register");

	/* Registering makes a new service, so it's opened again. */
	service = manager ? OpenServiceW(manager, W32TIME, SERVICE_START | SERVICE_QUERY_STATUS) : NULL;
	if (service)
		start(install, service);
	else
		fail(install, L"opening Windows Time's service again: error %lu", GetLastError());
	if (service)
		CloseServiceHandle(service);
	if (manager)
		CloseServiceHandle(manager);

	complete = chronotv_timesync_read(&state);
	say_state(install, L"ResetClock, after", &state, complete);
	chronotv_diagnostics_clock(&state, complete);
	chronotv_diagnostics_data(t, "clock.problems_after",
				  sentry_value_new_int64(chronotv_timesync_problems(&state)));
	end(t, SENTRY_SPAN_STATUS_OK);
}

UINT __declspec(dllexport) __stdcall ResetClock(MSIHANDLE install)
{
	__try {
		reset_clock(install);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return ERROR_SUCCESS;
}

/* Why the install refused to go on, from the properties the launch
 * conditions read (installer/src/main.rs): their names, joined by "+", or
 * "none". */
static void refusals(MSIHANDLE install, char *out, size_t size)
{
	const bool installed = has(install, L"Installed");
	const struct {
		bool refused;
		const char *name;
	} reasons[] = {
		{!has(install, L"VersionNT64"), "not-64-bit"},
		{has(install, L"NEWERFOUND"), "newer-installed"},
		{!installed && !has(install, RUNTIME_FOUND), "no-runtime"},
		{!installed && !has(install, X64_FOUND), "not-x86-64"},
		{!installed && has(install, X64_FOUND) && !has(install, AVX2_FOUND), "no-avx2"},
		{!installed && !has(install, OBS_FOUND), "no-obs"},
	};

	out[0] = '\0';
	for (size_t i = 0; i < _countof(reasons); i++) {
		if (!reasons[i].refused)
			continue;
		if (out[0])
			strcat_s(out, size, "+");
		strcat_s(out, size, reasons[i].name);
	}
	if (!out[0])
		strcpy_s(out, size, "none");
}

/* How the install ended, as a transaction named by its kind, with why it
 * refused to go on, if it did, and the clock as it was left; a failure as an
 * error too. A refusal isn't one: the launch conditions said what's missing,
 * as they should, so it ends as a failed precondition, as Parker decided
 * (2026-12-06). */
static void ended(MSIHANDLE install, const char *outcome, sentry_span_status_t status)
{
	const char *kind = install_kind(install);
	sentry_transaction_t *t = begin(install, kind, "msi.install", false);
	struct chronotv_timesync_state state;
	const bool complete = chronotv_timesync_read(&state);
	char refused[96];
	char text[160];

	chronotv_diagnostics_clock(&state, complete);
	refusals(install, refused, sizeof(refused));
	if (status == SENTRY_SPAN_STATUS_INTERNAL_ERROR && strcmp(refused, "none") != 0)
		status = SENTRY_SPAN_STATUS_FAILED_PRECONDITION;
	say(install, L"the %hs %hs; refused for: %hs", kind, outcome, refused);
	chronotv_diagnostics_data(t, "outcome", sentry_value_new_string(outcome));
	chronotv_diagnostics_data(t, "refused", sentry_value_new_string(refused));
	if (status == SENTRY_SPAN_STATUS_INTERNAL_ERROR) {
		snprintf(text, sizeof(text), "the %s failed; refused for: %s", kind, refused);
		chronotv_diagnostics_error(text);
	}
	end(t, status);
}

/* After InstallFinalize, in the execute sequence, whatever the UI. */
UINT __declspec(dllexport) __stdcall Finished(MSIHANDLE install)
{
	__try {
		ended(install, "finished", SENTRY_SPAN_STATUS_OK);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return ERROR_SUCCESS;
}

/* The Failed page's Finish, or without the full UI the execute sequence's
 * ending action. */
UINT __declspec(dllexport) __stdcall Failed(MSIHANDLE install)
{
	__try {
		ended(install, "failed", SENTRY_SPAN_STATUS_INTERNAL_ERROR);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return ERROR_SUCCESS;
}

/* The Cancelled page's Finish, or without the full UI the execute
 * sequence's ending action. */
UINT __declspec(dllexport) __stdcall Cancelled(MSIHANDLE install)
{
	__try {
		ended(install, "cancelled", SENTRY_SPAN_STATUS_CANCELLED);
	} __except (chronotv_diagnostics_crashed(GetExceptionInformation())) {
	}
	return ERROR_SUCCESS;
}
