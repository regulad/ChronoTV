# screenshots.ps1's screenshots, as the sandbox's signed-in user (Windows
# PowerShell 5.1). Installs the MSI through its pages, as someone installing
# it by hand does, on a computer as Windows ships it, then removes it once
# the clock passes and installs it again, for the page that computer then
# sees, and adds the clock source in OBS. Saves each window it shows as a
# PNG in C:\out, with the MSI's logs and OBS's.
param(
    # The MSI's file name, in C:\msi.
    [Parameter(Mandatory)] [string] $Msi
)

. C:\kit\guest.ps1
Start-Transcript -Path "$out\shots.txt" | Out-Null

$package = "C:\msi\$Msi"
# What the clock's checkbox and the note under it say (installer/src/ui.rs).
$keep = "Keep this computer's clock accurate"
$sufficient = 'The settings on this host are sufficient*'

# msiexec with its pages, logging to C:\out\$Log. It runs elevated, as
# everything the sandbox's user starts does, a scheduled task asked for a
# limited token included (2026-12-08), so Install shows no UAC shield, as it
# does where UAC is on.
function Start-Setup([string] $Log) {
    $p = Start-Process msiexec.exe -PassThru -ArgumentList '/i', "`"$package`"", '/l*v', "`"$out\$Log`""
    # Without its handle taken while it runs, its ExitCode stays empty.
    $null = $p.Handle
    $p
}

# The page of setup whose title is $Title, once it shows.
function Wait-Page([Diagnostics.Process] $Setup, [string] $Title, [int] $Seconds = 120) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $Seconds) {
        foreach ($w in [Win]::TopLevel()) {
            if ([Win]::Pid($w) -eq $Setup.Id -and [Win]::IsWindowVisible($w) -and $null -ne (Find-Control $w $Title)) {
                # Drawn whole.
                Start-Sleep -Seconds 1
                return $w
            }
        }
        if ($Setup.HasExited) { throw "setup ended ($($Setup.ExitCode)) before its $Title page" }
        Start-Sleep -Milliseconds 500
    }
    throw "setup never showed its $Title page"
}

# The License and Privacy pages, to the Clock page.
function Open-Clock([Diagnostics.Process] $Setup) {
    foreach ($title in 'License', 'Privacy') { Push-Button (Wait-Page $Setup $title) 'Next' }
    Wait-Page $Setup 'Clock'
}

# Checks that the clock's checkbox is ticked, and grayed out or not.
function Assert-Keep([IntPtr] $Page, [bool] $Grayed) {
    $box = Find-Control $Page $keep
    if ($null -eq $box) { throw 'the Clock page has no checkbox' }
    # BM_GETCHECK, which is 1 where it's ticked.
    if ([Win]::SendMessage($box, 0x00F0, [IntPtr]::Zero, [IntPtr]::Zero).ToInt32() -ne 1) { throw 'the checkbox is unticked' }
    $enabled = [Win]::IsWindowEnabled($box)
    if ($Grayed -and $enabled) { throw "the checkbox isn't grayed out" }
    if (-not $Grayed -and -not $enabled) { throw 'the checkbox is grayed out' }
}

# Waits up to $Seconds for the disciplined clock to lock, by OBS's log, and
# to hold its lock for 5 s, so that the status bar shows the frame's place on
# the grid in green (AGENTS.md, "The status bar"): at 30 fps, it can take
# half a minute. Says whether it did.
function Wait-Locked([int] $Seconds = 120) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $since = $null
    while ($sw.Elapsed.TotalSeconds -lt $Seconds) {
        $log = Get-ChildItem "$env:APPDATA\obs-studio\logs" -Filter '*.txt' | Sort-Object LastWriteTime | Select-Object -Last 1
        $last = $null
        if ($log) { $last = Select-String -LiteralPath $log.FullName -Pattern 'the disciplined clock (locked|lost its lock)' | Select-Object -Last 1 }
        if ($last -and $last.Matches[0].Groups[1].Value -eq 'locked') {
            if ($null -eq $since) { $since = $sw.Elapsed.TotalSeconds }
            if ($sw.Elapsed.TotalSeconds - $since -ge 5) { return $true }
        } else {
            $since = $null
        }
        Start-Sleep -Seconds 1
    }
    $false
}

# Install, then Done, then Finish, which ends setup. Done's "Open OBS
# Studio" is ticked, and unticked before Finish: this script starts OBS
# itself, with guest.ps1's arguments (Start-Obs).
function Complete-Setup([Diagnostics.Process] $Setup, [IntPtr] $Clock, [string] $Done) {
    Push-Button $Clock 'Install'
    $page = Wait-Page $Setup 'Done' 600
    if ($null -eq (Find-Control $page 'ChronoTV is installed.*')) { throw "the Done page doesn't say ChronoTV is installed" }
    $open = Find-Control $page 'Open OBS Studio'
    if ($null -eq $open) { throw 'the Done page has no Open OBS Studio' }
    # BM_GETCHECK, which is 1 where it's ticked.
    if ([Win]::SendMessage($open, 0x00F0, [IntPtr]::Zero, [IntPtr]::Zero).ToInt32() -ne 1) { throw 'Open OBS Studio is unticked' }
    if ($Done) { Save-Window $page $Done }
    # BM_CLICK, as a click on it.
    [Win]::SendMessage($open, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 500
    if ([Win]::SendMessage($open, 0x00F0, [IntPtr]::Zero, [IntPtr]::Zero).ToInt32() -ne 0) { throw "Open OBS Studio didn't untick" }
    Push-Button $page 'Finish'
    if (-not $Setup.WaitForExit(60000)) { throw "setup didn't end" }
    if ($Setup.ExitCode -ne 0) { throw "setup ended with $($Setup.ExitCode)" }
    Start-Sleep -Seconds 3
    if (Get-Process obs64 -ErrorAction SilentlyContinue) { throw 'OBS started, though Open OBS Studio was unticked' }
}

try {
    # So that a release's plugin reports nothing to Sentry (setup.ps1).
    $env:DO_NOT_TRACK = '1'

    # A dialog starts with keyboard cues where the last input was the
    # keyboard's: setup's pages did until the pointer had moved, and none did
    # after (2026-12-08).
    [Win]::SetCursorPos(0, 0) | Out-Null

    # As Windows ships, the clock fails the check, so the checkbox is
    # ticked, and can be unticked.
    $setup = Start-Setup 'msi-install.log'
    $page = Open-Clock $setup
    Assert-Keep $page -Grayed $false
    Save-Window $page 'installer-clock'
    Complete-Setup $setup $page 'installer-done'
    'installed'

    if (-not (Wait-Clock)) { throw 'the clock never passed the check' }

    # Removed without RESET_CLOCK, so Windows Time keeps the settings setup
    # gave it.
    $remove = Start-Process msiexec.exe -PassThru -ArgumentList '/x', "`"$package`"", '/qn', '/l*v', "`"$out\msi-remove.log`""
    $null = $remove.Handle
    if (-not $remove.WaitForExit(300000)) { throw "the removal didn't end" }
    if ($remove.ExitCode -ne 0) { throw "the removal ended with $($remove.ExitCode)" }
    'removed'

    # Now the clock passes: the checkbox is grayed out, ticked, over the note
    # that the settings are sufficient.
    $setup = Start-Setup 'msi-reinstall.log'
    $page = Open-Clock $setup
    Assert-Keep $page -Grayed $true
    if ($null -eq (Find-Control $page $sufficient)) { throw "the Clock page doesn't say the settings are sufficient" }
    if ($null -ne (Find-Control $page "Use Cloudflare's time server")) { "the Clock page offers Cloudflare's time server" }
    Save-Window $page 'installer-clock-sufficient'
    Complete-Setup $setup $page $null
    'installed again'

    # The clock source, in the middle of OBS's canvas (1280 x 720,
    # setup.ps1), in its default face, at size 72.
    Initialize-Obs
    $obs, $main = Open-Obs
    $scene = (Send-Obs 'GetCurrentProgramScene').currentProgramSceneName
    $settings = @{ font = @{ face = 'Consolas'; size = 72; style = 'Regular'; flags = 0 } }
    $item = (Send-Obs 'CreateInput' @{ sceneName = $scene; inputName = 'ChronoTV Clock'; inputKind = 'chronotv_clock'; inputSettings = $settings }).sceneItemId
    # Alignment 0 is the middle.
    Send-Obs 'SetSceneItemTransform' @{ sceneName = $scene; sceneItemId = $item; sceneItemTransform = @{ alignment = 0; positionX = 640; positionY = 360 } } | Out-Null
    # OBS selects a source it adds, and draws a box around it in the preview.
    # libobs doesn't save which items are selected (obs-scene.c), so OBS
    # started again shows the clock alone.
    Stop-Obs $obs 'OBS'
    $obs, $main = Open-Obs
    # SW_MAXIMIZE, for a preview as big as the screen allows.
    [Win]::ShowWindow($main, 3) | Out-Null
    Start-Sleep -Seconds 5
    if (-not (Wait-Locked)) { throw 'the disciplined clock never held its lock' }
    Save-Window $main 'obs-clock'

    Send-Obs 'OpenInputPropertiesDialog' @{ inputName = 'ChronoTV Clock' } | Out-Null
    $properties = Wait-Window $obs.Id "Properties for 'ChronoTV Clock'"
    Start-Sleep -Seconds 2
    Save-Window $properties 'obs-clock-properties'
    # WM_CLOSE, as its title bar's close button sends.
    [Win]::PostMessage($properties, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Seconds 2
    Stop-Obs $obs 'OBS'
    'screenshots finished'
} catch {
    "FAILED: $_"
    try { Save-Screen 'screen-failed' } catch {}
} finally {
    Save-ObsLogs
    Stop-Transcript | Out-Null
    New-Item -ItemType File -Force "$out\shots.done" | Out-Null
}
