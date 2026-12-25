# What the scripts in the sandbox share, in Windows PowerShell 5.1:
# dot-sourced by stream.ps1 and shots.ps1, as the sandbox's signed-in user,
# and by setup.ps1, as SYSTEM, for Wait-Clock.

$ErrorActionPreference = 'Stop'
$out = 'C:\out'
$ObsBin = 'C:\Program Files\obs-studio\bin\64bit'
# The profile setup.ps1 seeds.
$ObsArgs = @('--profile', 'ChronoTV', '--disable-updater', '--disable-shutdown-check')

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
# Windows' own calls, for driving and capturing other processes' windows.
# Windows PowerShell compiles it as C# 5.
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class Win {
    public delegate bool EnumProc(IntPtr hwnd, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumProc proc, IntPtr lParam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint attach, uint attachTo, bool on);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr hwnd);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "SendMessageW")]
    static extern IntPtr SendMessageText(IntPtr hwnd, uint msg, IntPtr wParam, StringBuilder lParam);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr hwnd, int attribute, out RECT value, int size);

    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetParent(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd, int command);
    [DllImport("user32.dll")] public static extern bool RedrawWindow(IntPtr hwnd, IntPtr rect, IntPtr region, uint flags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();

    public static List<IntPtr> TopLevel() {
        List<IntPtr> found = new List<IntPtr>();
        EnumWindows(delegate (IntPtr h, IntPtr l) { found.Add(h); return true; }, IntPtr.Zero);
        return found;
    }

    public static List<IntPtr> Children(IntPtr parent) {
        List<IntPtr> found = new List<IntPtr>();
        EnumChildWindows(parent, delegate (IntPtr h, IntPtr l) { found.Add(h); return true; }, IntPtr.Zero);
        return found;
    }

    public static uint Pid(IntPtr hwnd) {
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        return pid;
    }

    // Brings a window to the foreground, which Windows lets only the
    // foreground's own input do, so this thread joins it for the call.
    // Returns whether the window is in the foreground.
    public static bool Activate(IntPtr hwnd) {
        IntPtr foreground = GetForegroundWindow();
        if (foreground == hwnd) return true;
        uint pid;
        uint theirs = foreground == IntPtr.Zero ? 0 : GetWindowThreadProcessId(foreground, out pid);
        uint mine = GetCurrentThreadId();
        bool attached = theirs != 0 && theirs != mine && AttachThreadInput(mine, theirs, true);
        try {
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
        } finally {
            if (attached) AttachThreadInput(mine, theirs, false);
        }
        return GetForegroundWindow() == hwnd;
    }

    // WM_GETTEXT, which reads a control's text in another process, where
    // GetWindowText reads only a window's caption.
    public static string Text(IntPtr hwnd) {
        int length = SendMessage(hwnd, 0x000E, IntPtr.Zero, IntPtr.Zero).ToInt32();
        StringBuilder text = new StringBuilder(length + 1);
        SendMessageText(hwnd, 0x000D, new IntPtr(length + 1), text);
        return text.ToString();
    }

    // The window as it's drawn, without the borders it resizes by
    // (DWMWA_EXTENDED_FRAME_BOUNDS), in physical pixels.
    public static RECT Frame(IntPtr hwnd) {
        RECT r;
        int hr = DwmGetWindowAttribute(hwnd, 9, out r, Marshal.SizeOf(typeof(RECT)));
        if (hr != 0) throw new Win32Exception(hr);
        return r;
    }
}
'@
# Physical pixels everywhere, as the frame's bounds are.
[Win]::SetProcessDPIAware() | Out-Null

# The whole screen, for whoever reads a run afterward. It isn't what a run
# tests, so a failure is only reported: one run in six, with the sandbox's
# window out of sight, failed here at its first screenshot, `The handle is
# invalid` (2026-12-09), which is what a session with no screen to copy gives.
function Save-Screen([string] $Name) {
    try {
        $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds
        $bmp = New-Object Drawing.Bitmap $b.Width, $b.Height
        $g = [Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size)
        $bmp.Save("$out\$Name.png", [Drawing.Imaging.ImageFormat]::Png)
        $g.Dispose(); $bmp.Dispose()
    } catch {
        "no screenshot ${Name}: $_"
    }
}

# A window as it's drawn, brought to the front, with the pointer off it and
# without keyboard cues (focus rectangles and underlined access keys), as
# someone using a mouse sees it.
function Save-Window([IntPtr] $Window, [string] $Name) {
    if (-not [Win]::Activate($Window)) { "$Name isn't in the foreground, so it may be drawn inactive" }
    [Win]::SetCursorPos(0, 0) | Out-Null
    # UIS_SET, UISF_HIDEFOCUS | UISF_HIDEACCEL: WM_CHANGEUISTATE to the
    # window, and WM_UPDATEUISTATE to each control, in case a dialog keeps the
    # first from them. A control takes the state without drawing itself
    # again, so all of them are drawn again (RDW_INVALIDATE | RDW_ERASE |
    # RDW_ALLCHILDREN | RDW_UPDATENOW).
    $hide = [IntPtr]0x30001
    [Win]::SendMessage($Window, 0x0127, $hide, [IntPtr]::Zero) | Out-Null
    foreach ($c in [Win]::Children($Window)) { [Win]::SendMessage($c, 0x0128, $hide, [IntPtr]::Zero) | Out-Null }
    [Win]::RedrawWindow($Window, [IntPtr]::Zero, [IntPtr]::Zero, 0x0185) | Out-Null
    Start-Sleep -Milliseconds 500
    $r = [Win]::Frame($Window)
    $size = New-Object Drawing.Size ($r.Right - $r.Left), ($r.Bottom - $r.Top)
    $bmp = New-Object Drawing.Bitmap $size.Width, $size.Height
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($r.Left, $r.Top, 0, 0, $size)
    $bmp.Save("$out\$Name.png", [Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    "$Name.png: $($size.Width) x $($size.Height)"
}

# A visible top-level window of a process whose title is like $Title, or
# $null.
function Find-Window([int] $ProcessId, [string] $Title) {
    foreach ($w in [Win]::TopLevel()) {
        if ([Win]::Pid($w) -eq $ProcessId -and [Win]::IsWindowVisible($w) -and [Win]::Text($w) -like $Title) { return $w }
    }
}

# A control's text as it reads: without its access key's ampersand or the
# style Windows Installer names in braces ({\ChronoTVUI_Title}).
function Get-ControlText([IntPtr] $Control) {
    ([Win]::Text($Control) -replace '^\{[\\&][^}]*\}', '') -replace '&', ''
}

# A visible control of $Window whose text is like $Text, or $null.
function Find-Control([IntPtr] $Window, [string] $Text) {
    foreach ($c in [Win]::Children($Window)) {
        if ([Win]::IsWindowVisible($c) -and (Get-ControlText $c) -like $Text) { return $c }
    }
}

# Presses a button as a click does: BN_CLICKED, in WM_COMMAND, to its
# parent.
function Push-Button([IntPtr] $Window, [string] $Text) {
    $button = Find-Control $Window $Text
    if ($null -eq $button) { throw "no $Text button" }
    if (-not [Win]::IsWindowEnabled($button)) { throw "$Text is grayed out" }
    [Win]::PostMessage([Win]::GetParent($button), 0x0111, [IntPtr][Win]::GetDlgCtrlID($button), $button) | Out-Null
}

# Waits up to $Minutes for the clock to pass the plugin's check, which the
# probe reports as disciplined, and says whether it did.
function Wait-Clock([int] $Minutes = 6) {
    $deadline = (Get-Date).AddMinutes($Minutes)
    do {
        Start-Sleep -Seconds 10
        $probe = & C:\probe\chronotv-timesync-probe.exe
    } until (($probe -match '\(disciplined\)') -or (Get-Date) -gt $deadline)
    $probe | Out-Host
    $passed = [bool]($probe -match '\(disciplined\)')
    if ($passed) { "clock passed at $((Get-Date).ToUniversalTime().ToString('o'))" | Out-Host }
    $passed
}

function Start-Obs([string[]] $Arguments = @()) {
    Start-Process "$ObsBin\obs64.exe" -WorkingDirectory $ObsBin -PassThru -ArgumentList ($ObsArgs + $Arguments)
}

# The host fails a run whose OBS had to be killed (run.ps1), by this line.
function Stop-Obs([Diagnostics.Process] $Obs, [string] $Name, [string] $Shot = "screen-$Name-stuck") {
    $Obs.CloseMainWindow() | Out-Null
    if (-not $Obs.WaitForExit(30000)) { "$Name did not exit; killing it"; Save-Screen $Shot; $Obs.Kill() }
}

# OBS's logs, and its crash reports where it crashed, for the host to read.
# OBS's crash dialog says it saves the report whatever the answer, so it
# should be there while the dialog waits, which no run has shown yet.
function Save-ObsLogs {
    Copy-Item "$env:APPDATA\obs-studio\logs\*.txt" $out -ErrorAction SilentlyContinue
    Copy-Item "$env:APPDATA\obs-studio\crashes\*.txt" $out -ErrorAction SilentlyContinue
}

# First start: OBS makes its default scene collection, then closes. It acts
# on --startstreaming only when it loads one from a file (OBSBasic::LoadData).
function Initialize-Obs {
    $first = Start-Obs
    $scenes = "$env:APPDATA\obs-studio\basic\scenes\Untitled.json"
    $deadline = (Get-Date).AddSeconds(90)
    while (-not (Test-Path $scenes) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
    Start-Sleep -Seconds 5
    Save-Screen 'screen-first'
    "scene collection made: $(Test-Path $scenes)"
    Stop-Obs $first 'first'
}

# Waits for a step of an obs-websocket request, and fails it if OBS doesn't
# answer in 30 s. Without a limit, an OBS whose graphics thread had stopped
# held the script until the host gave up on the run and stopped the sandbox,
# with OBS's logs still in it (2026-12-09).
function Wait-Obs([Threading.Tasks.Task] $Task, [string] $What) {
    if (-not $Task.Wait(30000)) { throw "OBS didn't answer $What in 30 s" }
}

# One obs-websocket 5 request, with no events subscribed. Returns the
# response's JSON.
function Invoke-Obs([string] $RequestType, [hashtable] $RequestData = @{}) {
    $ct = [Threading.CancellationToken]::None
    $ws = New-Object System.Net.WebSockets.ClientWebSocket
    Wait-Obs ($ws.ConnectAsync([Uri]'ws://127.0.0.1:4455', $ct)) "$RequestType's connection"
    $buf = New-Object byte[] 65536
    $receive = {
        $text = ''
        do {
            $task = $ws.ReceiveAsync([ArraySegment[byte]]::new($buf), $ct)
            Wait-Obs $task $RequestType
            $r = $task.Result
            $text += [Text.Encoding]::UTF8.GetString($buf, 0, $r.Count)
        } until ($r.EndOfMessage)
        $text
    }
    $send = {
        param([string] $s)
        $b = [Text.Encoding]::UTF8.GetBytes($s)
        Wait-Obs ($ws.SendAsync([ArraySegment[byte]]::new($b), 'Text', $true, $ct)) $RequestType
    }
    & $receive | Out-Null
    & $send '{"op":1,"d":{"rpcVersion":1,"eventSubscriptions":0}}'
    & $receive | Out-Null
    $request = @{ op = 6; d = @{ requestType = $RequestType; requestId = '1'; requestData = $RequestData } }
    & $send (ConvertTo-Json $request -Compress -Depth 10)
    $response = & $receive
    Wait-Obs ($ws.CloseAsync('NormalClosure', '', $ct)) "$RequestType's closing"
    $response
}

# A full dump of a process, $Name.dmp in C:\out, for its threads' stacks:
# OBS's crash handler writes a report but no dump, and a hung OBS writes
# nothing. Windows' own MiniDumpWriteDump, as procdump uses.
function Save-Dump([Diagnostics.Process] $Process, [string] $Name) {
    if (-not ('ChronoTVDump' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class ChronoTVDump {
    [DllImport("dbghelp.dll", SetLastError = true)]
    public static extern bool MiniDumpWriteDump(IntPtr process, uint processId, SafeHandle file, uint type, IntPtr exception, IntPtr userStream, IntPtr callback);
}
'@
    }
    $file = [IO.File]::Create("$out\$Name.dmp")
    try {
        # MiniDumpWithFullMemory, MiniDumpWithHandleData,
        # MiniDumpWithUnloadedModules and MiniDumpWithThreadInfo.
        if (-not [ChronoTVDump]::MiniDumpWriteDump($Process.Handle, [uint32] $Process.Id, $file.SafeFileHandle, 0x1026, [IntPtr]::Zero, [IntPtr]::Zero, [IntPtr]::Zero)) {
            throw "MiniDumpWriteDump failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())"
        }
    } finally {
        $file.Dispose()
    }
    "$Name.dmp written"
}

# After a failure: an OBS still running is dumped, then ended, which the host
# fails the run for (run.ps1).
function Stop-HungObs([Diagnostics.Process] $Obs) {
    if (-not $Obs -or $Obs.HasExited) { return }
    try { Save-Dump $Obs 'obs-hung' } catch { "no dump: $_" }
    'OBS hung; killing it'
    $Obs.Kill()
}

# One obs-websocket request, which has to succeed. Returns its data.
function Send-Obs([string] $RequestType, [hashtable] $RequestData = @{}) {
    $d = (Invoke-Obs $RequestType $RequestData | ConvertFrom-Json).d
    if (-not $d.requestStatus.result) { throw "$RequestType failed: $($d.requestStatus.code) $($d.requestStatus.comment)" }
    $d.responseData
}

# Waits for a visible top-level window of a process, whose title is like
# $Title.
function Wait-Window([int] $ProcessId, [string] $Title, [int] $Seconds = 60) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    do {
        $w = Find-Window $ProcessId $Title
        if ($null -ne $w) { return $w }
        Start-Sleep -Milliseconds 500
    } while ($sw.Elapsed.TotalSeconds -lt $Seconds)
    throw "no window like $Title"
}

# OBS, started, once its main window shows and obs-websocket answers.
# Returns the process and its main window.
function Open-Obs {
    $obs = Start-Obs
    $main = Wait-Window $obs.Id 'OBS *'
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        try { Send-Obs 'GetVersion' | Out-Null; break } catch { if ($sw.Elapsed.TotalSeconds -gt 60) { throw } }
        Start-Sleep -Seconds 2
    }
    $obs, $main
}

# The name of the Tools menu's conversion, and its dialog's.
$conversion = 'Convert Media Sources to ChronoTV Receivers'

# The first element of a type, such as 'Button', with the given name, once UI
# Automation sees one in any window, or nothing after $Seconds: for Qt's
# widgets, which have no windows of their own to find.
function Find-Element([string] $Type, [string] $Name, [int] $Seconds = 30) {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $A = [Windows.Automation.AutomationElement]
    $wanted = New-Object Windows.Automation.AndCondition `
    (New-Object Windows.Automation.PropertyCondition ($A::ControlTypeProperty), ([Windows.Automation.ControlType]::$Type)),
    (New-Object Windows.Automation.PropertyCondition ($A::NameProperty), $Name)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    do {
        $found = $A::RootElement.FindFirst('Descendants', $wanted)
        if ($found) { return $found }
        Start-Sleep -Milliseconds 500
    } while ($sw.Elapsed.TotalSeconds -lt $Seconds)
}

# Picks $Name in the Tools menu of OBS's main window, $Main. It opens the menu
# through UI Automation, which Qt's widgets answer, by expanding it, since Qt
# invokes a menu bar's item by triggering its action, which opens nothing
# (`QAccessibleMenuItem` in Qt's `qaccessiblemenu.cpp`). It picks the item by
# keys posted to the menu's window, Down to it and Enter, so that Qt triggers
# it from its own event loop: invoked through UI Automation, a dialog's modal
# loop would run inside that call, and Qt's accessibility would answer nothing
# of the dialog until it closed.
function Select-ToolsItem([IntPtr] $Main, [string] $Name) {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $A = [Windows.Automation.AutomationElement]
    $named = New-Object Windows.Automation.PropertyCondition ($A::NameProperty), 'Tools'
    $tools = $A::FromHandle($Main).FindFirst('Descendants', $named)
    if (-not $tools) { throw 'OBS has no Tools menu that UI Automation sees' }
    $tools.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $entry = Find-Element 'MenuItem' $Name 20
    if (-not $entry) { throw "the Tools menu has no $Name" }
    # The menu, and its window, which the keys go to.
    $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
    $menu = $walker.GetParent($entry)
    $popup = $menu
    while ($popup -and $popup.Current.NativeWindowHandle -eq 0) { $popup = $walker.GetParent($popup) }
    if (-not $popup) { throw 'the Tools menu has no window' }
    # Down moves past separators and disabled items, onto each enabled one.
    $before = 0
    for ($item = $walker.GetFirstChild($menu); $item -and -not $item.Equals($entry); $item = $walker.GetNextSibling($item)) {
        if ($item.Current.ControlType -eq [Windows.Automation.ControlType]::MenuItem -and $item.Current.IsEnabled) { $before++ }
    }
    $window = [IntPtr] $popup.Current.NativeWindowHandle
    # VK_DOWN as far as the item, then VK_RETURN, each pressed and released
    # (WM_KEYDOWN, WM_KEYUP), as Windows posts them.
    foreach ($key in @(foreach ($step in 0..$before) { 0x28 }) + 0x0D) {
        [Win]::PostMessage($window, 0x100, [IntPtr] $key, [IntPtr] 1) | Out-Null
        [Win]::PostMessage($window, 0x101, [IntPtr] $key, [IntPtr] ([long] 0xC0000001)) | Out-Null
        Start-Sleep -Milliseconds 100
    }
    "picked $Name, $($before + 1) down the Tools menu"
}
