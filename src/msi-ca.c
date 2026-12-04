// SPDX-License-Identifier: AGPL-3.0-or-later

/* The installer's custom actions, which Windows Installer runs from this DLL
 * (AGENTS.md, "Keeping the clock accurate"): the installer's half of keeping
 * the clock accurate, which takes the administrator rights only it has, and
 * a check of the processor.
 *
 * - CheckProcessor, before the launch conditions: whether the processor has
 *   AVX2, which the plugin is compiled for (AGENTS.md, "Building"). This DLL
 *   is compiled without it (CMakeLists.txt), so that it runs where the
 *   plugin can't, and setup can say so.
 * - CheckClock, before the pages: whether the clock passes the plugin's own
 *   check (timesync.c), and whether Group Policy manages Windows Time, for
 *   the pages to say so.
 * - ApplyClock, when "Keep this computer's clock accurate" is ticked, at
 *   install or repair: Microsoft's high-accuracy profile for Windows Time,
 *   and Windows Time kept running. It changes nothing on a computer that
 *   passes the check already, or whose time settings Group Policy manages.
 * - ResetClock, when "Reset time settings (not recommended)" is ticked as
 *   OpenClockInject is removed: Windows' own reset of Windows Time.
 *
 * ApplyClock and ResetClock run deferred, as SYSTEM, and check for
 * themselves: they read no properties. None fails the install: what one
 * can't do it says in the install's log (msiexec /l*v), and the plugin warns
 * at OBS's start while the clock still fails the check.
 *
 * ApplyClock has no rollback action: it's the last action before
 * InstallFinalize, so only cancelling during it would roll the install back
 * around it, and its settings are then left as it made them. */

#include "timesync.h"

#include <stdarg.h>
#include <stdlib.h>
#include <wchar.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <msi.h>
#include <msiquery.h>

/* The property CheckProcessor sets, which a launch condition reads; the MSI
 * builder (installer/src/main.rs) names it too. */
#define AVX2_FOUND L"AVX2FOUND"
/* The properties CheckClock sets, which the pages' conditions read; the MSI
 * builder names them too. */
#define CLOCK_OK L"CLOCKOK"
#define CLOCK_POLICY L"CLOCKPOLICY"
/* The checkbox "Keep this computer's clock accurate", ticked by default. */
#define FIX_CLOCK L"FIXCLOCK"

#define W32TIME L"W32Time"
#define CONFIG_KEY L"SYSTEM\\CurrentControlSet\\Services\\W32Time\\Config"
#define NTP_CLIENT_KEY L"SYSTEM\\CurrentControlSet\\Services\\W32Time\\TimeProviders\\NtpClient"

/* How long to wait for Windows Time to start or stop, and for w32tm. */
#define WAIT_MS 30000

/* A line in the install's log. */
static void say(MSIHANDLE install, const wchar_t *format, ...)
{
	wchar_t text[2048];
	va_list args;
	MSIHANDLE record;

	va_start(args, format);
	_vsnwprintf_s(text, _countof(text), _TRUNCATE, format, args);
	va_end(args);

	record = MsiCreateRecord(0);
	if (!record)
		return;
	MsiRecordSetStringW(record, 0, text);
	MsiProcessMessage(install, INSTALLMESSAGE_INFO, record);
	MsiCloseHandle(record);
}

/* The state, as the plugin logs it. */
static void say_state(MSIHANDLE install, const wchar_t *action, const struct oci_timesync_state *state, bool complete)
{
	char names[OCI_TIMESYNC_SOURCE_NAMES_SIZE];

	oci_timesync_source_names(oci_timesync_sources(state), names);
	say(install,
	    L"%ls: problems 0x%x (steered %d, Windows Time running %d, automatic %d, triggered %d, polls every %lu s, "
	    L"at most %u allowed), set by Group Policy %d, sources %hs, Type \"%ls\", NtpServer \"%ls\"%ls",
	    action, oci_timesync_problems(state), state->steered, state->w32time_running, state->w32time_automatic,
	    state->w32time_triggered, (unsigned long)state->poll_s, OCI_TIMESYNC_MAX_POLL_S, state->policy_managed,
	    names, state->type, state->ntp_server, complete ? L"" : L"; some settings couldn't be read");
}

UINT __declspec(dllexport) __stdcall CheckProcessor(MSIHANDLE install)
{
	/* Documented for Windows 10 2004 and later, which Windows 11 is. */
	const bool avx2 = IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE);

	say(install, L"CheckProcessor: AVX2 %d", avx2);
	MsiSetPropertyW(install, AVX2_FOUND, avx2 ? L"1" : L"");
	return ERROR_SUCCESS;
}

UINT __declspec(dllexport) __stdcall CheckClock(MSIHANDLE install)
{
	struct oci_timesync_state state;
	const bool complete = oci_timesync_read(&state);
	const bool ok = oci_timesync_problems(&state) == 0;

	say_state(install, L"CheckClock", &state, complete);
	MsiSetPropertyW(install, CLOCK_OK, ok ? L"1" : L"");
	MsiSetPropertyW(install, CLOCK_POLICY, state.policy_managed ? L"1" : L"");
	/* Grayed out, the checkbox shows what will happen: nothing. */
	if (state.policy_managed && !ok)
		MsiSetPropertyW(install, FIX_CLOCK, L"");
	return ERROR_SUCCESS;
}

static bool set_dword(MSIHANDLE install, const wchar_t *key, const wchar_t *name, DWORD value)
{
	const LSTATUS rc = RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, name, REG_DWORD, &value, sizeof(value));

	if (rc != ERROR_SUCCESS)
		say(install, L"setting %ls\\%ls to %lu: error %ld", key, name, value, rc);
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
 * printed and how it exited. */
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
		say(install, L"w32tm %ls: no system folder (error %lu)", arguments, GetLastError());
		return;
	}
	wcscat_s(program, MAX_PATH, L"\\w32tm.exe");
	swprintf_s(command, _countof(command), L"\"%ls\" %ls", program, arguments);

	/* Its output fits the pipe's buffer, so it never waits on us to read. */
	if (!CreatePipe(&read, &write, &inherit, 65536)) {
		say(install, L"w32tm %ls: no pipe (error %lu)", arguments, GetLastError());
		return;
	}
	SetHandleInformation(read, HANDLE_FLAG_INHERIT, 0);
	startup.dwFlags = STARTF_USESTDHANDLES;
	startup.hStdOutput = write;
	startup.hStdError = write;
	if (!CreateProcessW(program, command, NULL, NULL, TRUE, CREATE_NO_WINDOW, NULL, NULL, &startup, &process)) {
		say(install, L"w32tm %ls: didn't start (error %lu)", arguments, GetLastError());
		CloseHandle(read);
		CloseHandle(write);
		return;
	}
	CloseHandle(write);
	if (WaitForSingleObject(process.hProcess, WAIT_MS) != WAIT_OBJECT_0) {
		TerminateProcess(process.hProcess, 1);
		say(install, L"w32tm %ls: still running after %u s, stopped", arguments, WAIT_MS / 1000);
	}
	GetExitCodeProcess(process.hProcess, &code);
	if (PeekNamedPipe(read, NULL, 0, NULL, &available, NULL) && available)
		ReadFile(read, output, min(available, (DWORD)sizeof(output) - 1), &length, NULL);
	/* Console programs print in the OEM code page when redirected. */
	converted = MultiByteToWideChar(CP_OEMCP, 0, output, (int)length, text, _countof(text) - 1);
	text[converted > 0 ? converted : 0] = L'\0';
	say(install, L"w32tm %ls: exit %lu: %ls", arguments, code, text);
	CloseHandle(process.hProcess);
	CloseHandle(process.hThread);
	CloseHandle(read);
}

/* Stops the service, if it's running, and waits for it to stop. */
static void stop(MSIHANDLE install, SC_HANDLE service)
{
	SERVICE_STATUS status;

	if (!ControlService(service, SERVICE_CONTROL_STOP, &status) && GetLastError() != ERROR_SERVICE_NOT_ACTIVE)
		say(install, L"stopping Windows Time: error %lu", GetLastError());
	else if (!wait_for(service, SERVICE_STOPPED))
		say(install, L"Windows Time didn't stop in %u s", WAIT_MS / 1000);
}

/* Starts the service and waits for it to run. */
static void start(MSIHANDLE install, SC_HANDLE service)
{
	if (!StartServiceW(service, 0, NULL) && GetLastError() != ERROR_SERVICE_ALREADY_RUNNING)
		say(install, L"starting Windows Time: error %lu", GetLastError());
	else if (!wait_for(service, SERVICE_RUNNING))
		say(install, L"Windows Time didn't reach running in %u s", WAIT_MS / 1000);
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
		say(install, L"opening Windows Time's service: error %lu", GetLastError());
		goto done;
	}
	if (!ChangeServiceConfigW(service, SERVICE_NO_CHANGE, SERVICE_AUTO_START, SERVICE_NO_CHANGE, NULL, NULL, NULL,
				  NULL, NULL, NULL, NULL))
		say(install, L"making Windows Time start with Windows: error %lu", GetLastError());
	/* Deleting triggers fails (87) when there are none. */
	if (triggered && !ChangeServiceConfig2W(service, SERVICE_CONFIG_TRIGGER_INFO, &no_triggers))
		say(install, L"removing Windows Time's start triggers: error %lu", GetLastError());
	if (!ChangeServiceConfig2W(service, SERVICE_CONFIG_FAILURE_ACTIONS, &failure))
		say(install, L"restarting Windows Time when it fails: error %lu", GetLastError());
	stop(install, service);
	start(install, service);

done:
	if (service)
		CloseServiceHandle(service);
	if (manager)
		CloseServiceHandle(manager);
}

UINT __declspec(dllexport) __stdcall ApplyClock(MSIHANDLE install)
{
	struct oci_timesync_state state;
	bool complete = oci_timesync_read(&state);

	say_state(install, L"ApplyClock, before", &state, complete);
	if (oci_timesync_problems(&state) == 0) {
		say(install, L"ApplyClock: the clock passes the check already, so nothing is changed");
		return ERROR_SUCCESS;
	}
	if (state.policy_managed) {
		say(install, L"ApplyClock: Group Policy manages Windows Time, so nothing is changed");
		return ERROR_SUCCESS;
	}

	/* Microsoft's "Configuring systems for high accuracy", with
	 * MaxAllowedPhaseOffset 1 for 1-second accuracy. NtpServer and Type stay
	 * as they are. UtilizeSslTimeData takes effect at Windows' next start. */
	set_dword(install, CONFIG_KEY, L"MinPollInterval", 6);
	set_dword(install, CONFIG_KEY, L"MaxPollInterval", 6);
	set_dword(install, CONFIG_KEY, L"UpdateInterval", 100);
	set_dword(install, CONFIG_KEY, L"FrequencyCorrectRate", 2);
	set_dword(install, CONFIG_KEY, L"UtilizeSslTimeData", 0);
	set_dword(install, CONFIG_KEY, L"MaxAllowedPhaseOffset", 1);
	set_dword(install, NTP_CLIENT_KEY, L"SpecialPollInterval", 64);

	keep_running(install, state.w32time_triggered);

	complete = oci_timesync_read(&state);
	say_state(install, L"ApplyClock, after", &state, complete);
	return ERROR_SUCCESS;
}

UINT __declspec(dllexport) __stdcall ResetClock(MSIHANDLE install)
{
	struct oci_timesync_state state;
	bool complete = oci_timesync_read(&state);
	SC_HANDLE manager;
	SC_HANDLE service;

	say_state(install, L"ResetClock, before", &state, complete);

	/* Microsoft's reset: stop it, unregister and register it, start it. */
	manager = OpenSCManagerW(NULL, NULL, SC_MANAGER_CONNECT);
	service = manager ? OpenServiceW(manager, W32TIME, SERVICE_STOP | SERVICE_QUERY_STATUS) : NULL;
	if (service)
		stop(install, service);
	else
		say(install, L"opening Windows Time's service: error %lu", GetLastError());
	if (service)
		CloseServiceHandle(service);

	w32tm(install, L"/unregister");
	w32tm(install, L"/register");

	/* Registering makes a new service, so it's opened again. */
	service = manager ? OpenServiceW(manager, W32TIME, SERVICE_START | SERVICE_QUERY_STATUS) : NULL;
	if (service)
		start(install, service);
	else
		say(install, L"opening Windows Time's service again: error %lu", GetLastError());
	if (service)
		CloseServiceHandle(service);
	if (manager)
		CloseServiceHandle(manager);

	complete = oci_timesync_read(&state);
	say_state(install, L"ResetClock, after", &state, complete);
	return ERROR_SUCCESS;
}
