# A Win32 desktop that nothing shows, for host.ps1 to run a test on, so that
# Windows Sandbox's window doesn't cover the screen of whoever is working on
# the host. It's a desktop object (`CreateDesktopW`), not one of Task View's
# virtual desktops, which have no API to put another program's window on.
#
# A process started on a desktop passes it on: every process it starts with
# `CreateProcessW` and no desktop of its own lands on the same one. So one
# process is started there, and what it starts follows. It's in a job, too,
# which ends it and what it started when the run is disposed of. A packaged
# app's processes follow it to the desktop but not into the job, as Windows
# Sandbox's showed (2026-12-09): those are host.ps1's to stop.

if (-not ('ChronoTVHiddenDesktop' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

// A process running on a desktop that nothing shows, in a job with what it
// starts.
public sealed class ChronoTVHiddenRun : IDisposable {
    internal IntPtr desktop, job, process;

    public int ProcessId { get; internal set; }

    // Whether the process has exited, waiting up to that long for it.
    public bool Wait(int milliseconds) {
        return ChronoTVHiddenDesktop.WaitForSingleObject(process, (uint)milliseconds) == 0;
    }

    public int ExitCode {
        get {
            uint code;
            if (!ChronoTVHiddenDesktop.GetExitCodeProcess(process, out code))
                throw new Win32Exception(Marshal.GetLastWin32Error(), "GetExitCodeProcess");
            return unchecked((int)code);
        }
    }

    // Ends every process still in the job, and lets go of the desktop, which
    // is gone once nothing else holds it and no thread is left on it.
    public void Dispose() {
        if (job != IntPtr.Zero) {
            ChronoTVHiddenDesktop.TerminateJobObject(job, 1);
            ChronoTVHiddenDesktop.CloseHandle(job);
            job = IntPtr.Zero;
        }
        if (process != IntPtr.Zero) {
            ChronoTVHiddenDesktop.CloseHandle(process);
            process = IntPtr.Zero;
        }
        if (desktop != IntPtr.Zero) {
            // CloseHandle fails on a desktop, and leaves it open.
            ChronoTVHiddenDesktop.CloseDesktop(desktop);
            desktop = IntPtr.Zero;
        }
    }
}

public static class ChronoTVHiddenDesktop {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct STARTUPINFO {
        public int cb; public string lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
        public short wShowWindow, cbReserved2; public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    delegate bool EnumWindowsProc(IntPtr window, IntPtr parameter);

    [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, uint flags, uint access, IntPtr attributes);
    [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr OpenDesktopW(string name, uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] internal static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32.dll")] static extern IntPtr GetThreadDesktop(uint thread);
    [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool GetUserObjectInformationW(IntPtr handle, int index, StringBuilder information, int length, out int needed);
    [DllImport("user32.dll")] static extern bool EnumDesktopWindows(IntPtr desktop, EnumWindowsProc callback, IntPtr parameter);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int count);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int count);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out int processId);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int which);
    [DllImport("kernel32.dll")] static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool CreateProcessW(string application, StringBuilder commandLine, IntPtr processAttributes,
        IntPtr threadAttributes, bool inheritHandles, uint flags, IntPtr environment, string directory,
        ref STARTUPINFO startup, out PROCESS_INFORMATION information);
    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateJobObjectW(IntPtr attributes, IntPtr name);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll")] internal static extern bool TerminateJobObject(IntPtr job, uint exitCode);
    [DllImport("kernel32.dll")] static extern bool TerminateProcess(IntPtr process, uint exitCode);
    [DllImport("kernel32.dll")] static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll")] internal static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError = true)] internal static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    [DllImport("kernel32.dll")] internal static extern bool CloseHandle(IntPtr handle);

    const uint GENERIC_ALL = 0x10000000;
    const uint DESKTOP_READOBJECTS = 0x0001, DESKTOP_ENUMERATE = 0x0040;
    const int UOI_NAME = 2;
    const int STARTF_USESTDHANDLES = 0x100;
    const uint HANDLE_FLAG_INHERIT = 1;
    const uint CREATE_SUSPENDED = 0x4;

    // The name of the desktop this thread is on: `Default` for the one the
    // screen shows.
    public static string Current() {
        var name = new StringBuilder(256);
        int needed;
        if (!GetUserObjectInformationW(GetThreadDesktop(GetCurrentThreadId()), UOI_NAME, name, name.Capacity * 2, out needed))
            throw new Win32Exception(Marshal.GetLastWin32Error(), "GetUserObjectInformationW");
        return name.ToString();
    }

    // Makes the desktop and starts the command on it, with this process's
    // standard input, output and error, in a job that ends whatever is left
    // of it when the run is disposed of. The desktop's handle is held until
    // then too: a desktop that nothing holds, and no thread has reached yet,
    // is destroyed, and a console program reaches it only once it first calls
    // into user32. The job isn't one that ends its processes with this one:
    // if this process is ended first, the command runs on to its own end,
    // and cleans up after itself.
    public static ChronoTVHiddenRun Run(string desktop, string application, string commandLine, string directory) {
        var run = new ChronoTVHiddenRun();
        bool started = false;
        try {
            run.desktop = CreateDesktopW(desktop, IntPtr.Zero, IntPtr.Zero, 0, GENERIC_ALL, IntPtr.Zero);
            if (run.desktop == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateDesktopW");
            run.job = CreateJobObjectW(IntPtr.Zero, IntPtr.Zero);
            if (run.job == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateJobObjectW");

            var startup = new STARTUPINFO();
            startup.cb = Marshal.SizeOf(typeof(STARTUPINFO));
            startup.lpDesktop = @"WinSta0\" + desktop;
            startup.dwFlags = STARTF_USESTDHANDLES;
            startup.hStdInput = GetStdHandle(-10);
            startup.hStdOutput = GetStdHandle(-11);
            startup.hStdError = GetStdHandle(-12);
            foreach (var handle in new[] { startup.hStdInput, startup.hStdOutput, startup.hStdError })
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            PROCESS_INFORMATION information;
            // Suspended, so that it's in the job before it starts anything.
            if (!CreateProcessW(application, new StringBuilder(commandLine), IntPtr.Zero, IntPtr.Zero,
                    true, CREATE_SUSPENDED, IntPtr.Zero, directory, ref startup, out information))
                throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateProcessW");
            run.process = information.hProcess;
            run.ProcessId = information.dwProcessId;
            if (!AssignProcessToJobObject(run.job, information.hProcess)) {
                int error = Marshal.GetLastWin32Error();
                TerminateProcess(information.hProcess, 1);
                CloseHandle(information.hThread);
                throw new Win32Exception(error, "AssignProcessToJobObject");
            }
            ResumeThread(information.hThread);
            CloseHandle(information.hThread);
            started = true;
            return run;
        } finally {
            if (!started) run.Dispose();
        }
    }

    // Whether anything still holds the desktop: a handle to it, or a thread
    // on it.
    public static bool Exists(string desktop) {
        IntPtr handle = OpenDesktopW(desktop, 0, false, DESKTOP_READOBJECTS);
        if (handle == IntPtr.Zero) return false;
        CloseDesktop(handle);
        return true;
    }

    // Its visible windows, as "<process ID>\t<class>\t<title>".
    public static List<string> Windows(string desktop) {
        var found = new List<string>();
        IntPtr handle = OpenDesktopW(desktop, 0, false, DESKTOP_READOBJECTS | DESKTOP_ENUMERATE);
        if (handle == IntPtr.Zero) return found;
        try {
            EnumDesktopWindows(handle, (window, parameter) => {
                if (!IsWindowVisible(window)) return true;
                int id; GetWindowThreadProcessId(window, out id);
                var title = new StringBuilder(256); GetWindowTextW(window, title, title.Capacity);
                var type = new StringBuilder(256); GetClassNameW(window, type, type.Capacity);
                found.Add(id + "\t" + type + "\t" + title);
                return true;
            }, IntPtr.Zero);
        } finally {
            CloseDesktop(handle);
        }
        return found;
    }
}
'@
}
