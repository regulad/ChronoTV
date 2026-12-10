# run.ps1's and screenshots.ps1's setup, as SYSTEM in Windows Sandbox
# (Windows PowerShell 5.1). Turns Smart App Control off, sets DO_NOT_TRACK,
# installs the Visual C++ runtime, OBS and ChronoTV's MSI, waits for the
# clock to pass the plugin's check, and seeds OBS's settings for the
# sandbox's user: an SRT stream to a local listener, x264, no wizard.
param(
    # The file names of OBS's installer, in C:\dl, and of the MSI, in C:\msi.
    [Parameter(Mandatory)] [string] $Obs,
    [Parameter(Mandatory)] [string] $Msi,
    # The file name, in C:\dl, of an older release's MSI, installed before
    # the MSI, which then upgrades it.
    [string] $From,
    # For screenshots.ps1: leaves the MSI and the clock to shots.ps1, which
    # installs it through its pages as the sandbox's user.
    [switch] $Interactive
)

$ErrorActionPreference = 'Stop'
$out = 'C:\out'
Start-Transcript -Path "$out\setup.txt" | Out-Null
try {
    # Smart App Control blocks a build that isn't signed, and the probe
    # (VerifiedAndReputablePolicyState 0, then a policy refresh).
    Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -Name VerifiedAndReputablePolicyState -Value 0 -Type DWord
    & CiTool.exe -r | Out-Null
    "CiTool exit $LASTEXITCODE"

    # A release's MSI has Sentry's DSNs built in, and the test reports
    # nothing: DO_NOT_TRACK for the installer's custom actions, in Windows
    # Installer's service's environment, which it reads as it starts (so
    # before the Visual C++ runtime's installer starts it), and in the
    # machine's. stream.ps1 sets it for OBS.
    Stop-Service msiserver
    Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\msiserver' -Name Environment -Value @('DO_NOT_TRACK=1') -Type MultiString
    [Environment]::SetEnvironmentVariable('DO_NOT_TRACK', '1', 'Machine')

    $p = Start-Process C:\dl\vc_redist.x64.exe -ArgumentList '/install', '/quiet', '/norestart' -Wait -PassThru
    "vc_redist exit $($p.ExitCode)"
    $p = Start-Process "C:\dl\$Obs" -ArgumentList '/S' -Wait -PassThru
    "OBS installer exit $($p.ExitCode)"
    $bin = 'C:\Program Files\obs-studio\bin\64bit'
    "obs64.exe $((Get-Item "$bin\obs64.exe").VersionInfo.ProductVersion)"
    # obs-websocket listens on every interface, and Windows Firewall would
    # ask over OBS whether to let the network in, in front of its windows.
    # Without the question, its default, blocking, holds, as it did while the
    # question went unanswered; the scripts reach OBS over loopback.
    Set-NetFirewallProfile -All -NotifyOnListen False

    if (-not $Interactive) {
        $plugin = 'C:\ProgramData\obs-studio\plugins\chronotv'
        if ($From) {
            $p = Start-Process msiexec.exe -ArgumentList '/i', "`"C:\dl\$From`"", '/qn', '/l*v', "`"$out\msi-older.log`"" -Wait -PassThru
            "older msiexec exit $($p.ExitCode)"
            if ($p.ExitCode -ne 0) { throw "the older MSI's msiexec failed ($($p.ExitCode))" }
            Get-ChildItem -Recurse -File $plugin | ForEach-Object { "older: $($_.FullName)" }
        }
        $p = Start-Process msiexec.exe -ArgumentList '/i', "`"C:\msi\$Msi`"", '/qn', '/l*v', "`"$out\msi.log`"" -Wait -PassThru
        "msiexec exit $($p.ExitCode)"
        if ($p.ExitCode -ne 0) { throw "msiexec failed ($($p.ExitCode))" }
        Select-String -Path "$out\msi.log" -Pattern 'CheckProcessor: native|CheckClock: problems|ApplyClock: |diagnostics$' | ForEach-Object { $_.Line }
        # Every module the MSI has: the receiver's too, in a folder of its own
        # beside the plugin's, where the MSI was built with it.
        Get-ChildItem -Recurse (Split-Path $plugin) | ForEach-Object { $_.FullName }
        # Where OBS 33.0 looks first: the DLL in the plugin's folder, beside
        # `data`. Up to 0.2.0 it was in `bin\64bit`, which an upgrade removes
        # with the version that installed it.
        if (-not (Test-Path "$plugin\chronotv.dll")) { throw "the plugin isn't in its folder" }
        if (Test-Path "$plugin\bin") { throw "the older layout's bin is still there" }

        # Until the clock passes, the plugin shows a modal warning as OBS
        # starts.
        . C:\kit\guest.ps1
        if (-not (Wait-Clock)) { throw 'the clock never passed the check' }
    }

    $cfg = 'C:\Users\WDAGUtilityAccount\AppData\Roaming\obs-studio'
    New-Item -ItemType Directory -Force "$cfg\basic\profiles\ChronoTV" | Out-Null
    # Without this, OBS 31 moves global.ini to user.ini, and refuses with an
    # error box when user.ini exists (OBSApp::MigrateGlobalSettings).
    Set-Content -Encoding ascii "$cfg\global.ini" @('[General]', 'Pre31Migrated=true')
    Set-Content -Encoding ascii "$cfg\user.ini" @(
        '[General]', 'FirstRun=true', '',
        '[BasicWindow]', 'WarnBeforeStoppingStream=false', 'WarnBeforeStartingStream=false', '',
        '[Basic]', 'Profile=ChronoTV', 'ProfileDir=ChronoTV'
    )
    Set-Content -Encoding ascii "$cfg\basic\profiles\ChronoTV\basic.ini" @(
        '[General]', 'Name=ChronoTV', '',
        '[Output]', 'Mode=Simple', '',
        '[SimpleOutput]', 'StreamEncoder=x264', 'VBitrate=2500', 'ABitrate=160', 'Preset=veryfast', '',
        '[Video]', 'BaseCX=1280', 'BaseCY=720', 'OutputCX=1280', 'OutputCY=720', 'FPSType=0', 'FPSCommon=30'
    )
    Set-Content -Encoding ascii "$cfg\basic\profiles\ChronoTV\service.json" `
        '{"type":"rtmp_custom","settings":{"server":"srt://127.0.0.1:9000?mode=caller","key":"","use_auth":false,"bwtest":false}}'
    # obs-websocket, local and without a password, so that stream.ps1 can stop
    # the stream before closing OBS, which otherwise asks "Exit OBS?", and
    # shots.ps1 can add the clock source and open its properties.
    New-Item -ItemType Directory -Force "$cfg\plugin_config\obs-websocket" | Out-Null
    Set-Content -Encoding ascii "$cfg\plugin_config\obs-websocket\config.json" `
        '{"alerts_enabled":false,"auth_required":false,"first_load":false,"server_enabled":true,"server_password":"","server_port":4455}'
    'setup finished'
} catch {
    "FAILED: $_"
} finally {
    Stop-Transcript | Out-Null
    New-Item -ItemType File -Force "$out\setup.done" | Out-Null
}
