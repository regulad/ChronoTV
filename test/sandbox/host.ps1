# What run.ps1 and screenshots.ps1 share on the host, in PowerShell 7:
# dot-sourced by both, after their parameters, and by stop.ps1.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
. (Join-Path $PSScriptRoot 'hidden-desktop.ps1')

# The desktop a run is on, which nothing shows (hidden-desktop.ps1).
$desktop = 'chronotv-sandbox'
# Windows Sandbox's programs: its server, and the window of a sandbox.
$sandboxServer = 'WindowsSandboxServer'
$sandboxWindow = 'WindowsSandboxRemoteSession'
# A run's record, while it lasts: when it started, then the ID of each sandbox
# it started, a line each. Whatever stops a run's leftovers stops only these.
$record = Join-Path $repo 'target\sandbox-run.txt'

# One word of a command line, as CommandLineToArgvW reads it back.
function Format-Word([string] $word) {
    '"' + ($word -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}

# The IDs of the sandboxes that Windows Sandbox's server runs.
function Get-Sandboxes {
    @((wsb list --raw | ConvertFrom-Json).WindowsSandboxEnvironments | ForEach-Object Id)
}

# The programs of the sandboxes' windows, for the IDs given: `wsb connect`
# starts each with its sandbox's ID.
function Get-SandboxWindows([string[]] $ids) {
    Get-CimInstance Win32_Process -Filter "Name = '$sandboxWindow.exe'" | Where-Object {
        $line = $_.CommandLine
        $ids | Where-Object { $line -like "*$_*" }
    }
}

# Closes a sandbox's window, by ending its program.
function Close-SandboxWindow([string] $id) {
    Get-SandboxWindows $id | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction Ignore }
}

# Stops a sandbox, through its server, and closes its window, whose program
# stays when its sandbox stops (2026-12-09).
function Stop-Sandbox([string] $id) {
    wsb stop --id $id | Out-Null
    Close-SandboxWindow $id
}

# Opens a sandbox's window, which gives its user the desktop session that
# what runs as them needs, and waits for them to be signed in. The window
# opens on this desktop, where nothing shows it (Enter-HiddenDesktop); should
# a later Windows Sandbox open it on the desktop the screen shows instead,
# it's closed there, and this throws.
#
# A window may never sign its user in: one of three didn't within 120 s,
# opened 17 s after its sandbox started, where the others took 12 and 20 s
# (2026-12-09). So a window that hasn't after a minute is closed, and another
# opened, three times at most.
function Connect-Sandbox([string] $id) {
    foreach ($attempt in 1..3) {
        Start-Process wsb -ArgumentList 'connect', '--id', $id -WindowStyle Hidden
        $sw = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 250
            $windows = @(Get-SandboxWindows $id | ForEach-Object { "$($_.ProcessId)`t" })
            $on = @{}
            foreach ($name in 'Default', $desktop) {
                $on[$name] = [ChronoTVHiddenDesktop]::Windows($name) | Where-Object { $line = $_; $windows | Where-Object { $line.StartsWith($_) } }
            }
            if ($on['Default']) {
                Close-SandboxWindow $id
                throw 'Windows Sandbox opened its window on the desktop the screen shows, where it was closed.'
            }
        } until ($on[$desktop] -or $sw.Elapsed.TotalSeconds -gt 30)

        $sw.Restart()
        do {
            Start-Sleep -Seconds 5
            wsb exec --id $id -r ExistingLogin -c 'cmd.exe /c exit 0' *> $null
        } until ($LASTEXITCODE -eq 0 -or $sw.Elapsed.TotalSeconds -gt 60)
        if ($LASTEXITCODE -eq 0) { return }
        # Nothing can answer a dialog on this desktop, so name its windows.
        $left = [ChronoTVHiddenDesktop]::Windows($desktop) -join '; '
        "Window $attempt of the sandbox didn't sign its user in. This desktop's windows: $left" | Out-Host
        Close-SandboxWindow $id
    }
    throw "The sandbox's user never signed in."
}

# Stops what a run started and left: its sandboxes, their windows, and
# Windows Sandbox's server, then checks that its desktop is gone, which says
# that nothing is left on it, as a list of processes can't. A run ends with
# this, and stop.ps1 is this, for a run that was ended before it could.
#
# The sandboxes go first, through the server (`wsb stop`), which is the only
# thing that can stop one: a server ended while a sandbox runs leaves the
# sandbox's virtual machine running, which no later server lists, and only an
# administrator can end (AGENTS.md, "Where things are"). So the server is
# ended only once it runs nothing, and stays if it runs a sandbox that no run
# recorded: someone else's.
function Stop-HiddenRun {
    if (-not (Test-Path $record) -and -not [ChronoTVHiddenDesktop]::Exists($desktop)) { return }
    $lines = @(if (Test-Path $record) { Get-Content $record | Where-Object { $_ } })
    $ids = @($lines | Select-Object -Skip 1)
    if (Get-Process -Name $sandboxServer -ErrorAction Ignore) {
        $running = Get-Sandboxes
        foreach ($id in $ids | Where-Object { $_ -in $running }) { Stop-Sandbox $id }
        $others = Get-Sandboxes
        if ($others) {
            throw "Windows Sandbox's server runs what no run recorded ($($others -join ', ')), so it stays, and WinSta0\$desktop may with it."
        }
        Get-Process -Name $sandboxServer -ErrorAction Ignore | Stop-Process -Force
    } elseif ($lines) {
        $orphans = Get-CimInstance Win32_Process -Filter "Name = 'vmmemWindowsSandbox'" |
            Where-Object CreationDate -GT ([datetime] $lines[0])
        if ($orphans) {
            "A sandbox's virtual machine outlived its server ($(($orphans | ForEach-Object { "vmmemWindowsSandbox $($_.ProcessId)" }) -join ', ')): only an administrator's ``hcsdiag kill`` ends it."
        }
    }
    if ($ids) { Get-SandboxWindows $ids | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction Ignore } }

    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ([ChronoTVHiddenDesktop]::Exists($desktop) -and $sw.Elapsed.TotalSeconds -lt 30) { Start-Sleep -Milliseconds 250 }
    if ([ChronoTVHiddenDesktop]::Exists($desktop)) {
        throw "WinSta0\$desktop is still there. Its windows: $([ChronoTVHiddenDesktop]::Windows($desktop) -join '; ')"
    }
    Remove-Item -Force $record -ErrorAction Ignore
}

# Runs the calling script again, with the parameters it was given, on a
# desktop that nothing shows, and exits with its exit code; there, it returns,
# and the script carries on. So Windows Sandbox's window, which `wsb connect`
# opens and the sandbox's user needs for a session, never covers the screen:
# `wsb` starts that window's program, and the first `wsb` command the
# sandbox's server, as processes of its own with no desktop named, which land
# on the desktop of the one that starts them (`RemoteSessionHandler` in
# wsb.dll and `GrpcServer.Start` in SandboxCommon.dll, Windows Sandbox
# 0.8.114.0).
#
# It refuses to start over what an earlier run left, and while Windows
# Sandbox runs: afterward, it couldn't tell that server from its own.
# Whichever way the run ends, Stop-HiddenRun stops what it left.
function Enter-HiddenDesktop([string] $Script, [Collections.IDictionary] $Bound) {
    if ([ChronoTVHiddenDesktop]::Current() -eq $desktop) { return }
    if ([ChronoTVHiddenDesktop]::Exists($desktop) -or (Test-Path $record)) {
        throw "An earlier run left something behind (WinSta0\$desktop, or $record). Stop it: pwsh test/sandbox/stop.ps1"
    }
    $running = Get-Process -Name $sandboxServer, $sandboxWindow -ErrorAction Ignore
    if ($running) {
        throw "Windows Sandbox is running ($(($running | ForEach-Object { "$($_.Name) $($_.Id)" }) -join ', ')). Close it first; its server stays a few minutes after its last sandbox."
    }

    $pwsh = (Get-Process -Id $PID).Path
    $words = @((Format-Word $pwsh), '-NoProfile', '-File', (Format-Word $Script))
    foreach ($entry in $Bound.GetEnumerator()) {
        if ($entry.Value -is [switch]) {
            if ($entry.Value) { $words += "-$($entry.Key)" }
        } else {
            # -File takes a list as one word: the script splits it at commas.
            $words += "-$($entry.Key)", (Format-Word (@($entry.Value) -join ','))
        }
    }

    New-Item -ItemType File -Force $record | Out-Null
    Set-Content $record (Get-Date -Format o)
    $run = $null
    $code = 1
    try {
        $run = [ChronoTVHiddenDesktop]::Run($desktop, $pwsh, ($words -join ' '), (Get-Location).Path)
        while (-not $run.Wait(250)) {}
        $code = $run.ExitCode
    } finally {
        if ($run) { $run.Dispose() }
        Stop-HiddenRun
    }
    exit $code
}

# The MSI and the clock probe the sandbox takes: -Msi, or the newest from
# `cargo run -p chronotv-msi`, and the probe, an example of the clock check's
# crate, which cargo builds here, as CTest's timesync-read does. Returns both
# as full paths. Beside the probe, in the folder the sandbox takes, cargo
# builds chronotv-stamp-file too, an example of chronotv-core, which stamps
# the stream receive.ps1 sends.
function Resolve-Kit([string] $Msi) {
    if (-not $Msi) {
        $Msi = (Get-ChildItem (Join-Path $repo 'target\msi') -Filter 'ChronoTV-*-x64.msi' |
            Sort-Object LastWriteTime | Select-Object -Last 1).FullName
    }
    if (-not $Msi -or -not (Test-Path $Msi)) { throw 'No MSI: build it, or name one with -Msi.' }
    $name = 'chronotv-timesync-probe'
    cargo build --locked --manifest-path (Join-Path $repo 'Cargo.toml') --package chronotv-timesync --example $name | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'The clock probe failed to build.' }
    cargo build --locked --manifest-path (Join-Path $repo 'Cargo.toml') --package chronotv-core --example chronotv-stamp-file | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'chronotv-stamp-file failed to build.' }
    $probe = Join-Path $repo "target\debug\examples\$name.exe"
    Get-Command wsb -CommandType Application | Out-Null
    [pscustomobject]@{ Msi = (Resolve-Path $Msi).Path; Probe = $probe }
}

function Find-FFmpeg {
    $exe = (Get-Command ffmpeg -CommandType Application | Select-Object -First 1).Source
    # A Scoop shim names the program it runs in a .shim file beside it.
    $shim = [IO.Path]::ChangeExtension($exe, '.shim')
    if (Test-Path $shim) {
        $exe = (Select-String -Path $shim -Pattern '^path\s*=\s*"?([^"]+)"?\s*$').Matches[0].Groups[1].Value
    }
    Split-Path $exe
}

# Downloads a file, and checks its signer, and its SHA-256 where one is given.
function Save-Signed([string] $uri, [string] $path, [string] $signer, [string] $sha256) {
    Invoke-WebRequest $uri -OutFile $path
    if ($sha256 -and (Get-FileHash $path -Algorithm SHA256).Hash -ne $sha256) { throw "$path doesn't match its SHA-256." }
    $sig = Get-AuthenticodeSignature $path
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch "^CN=`"?$([regex]::Escape($signer))`"?,") {
        throw "$path isn't signed by $signer."
    }
}

# Microsoft's permanent link to the latest supported Visual C++ runtime,
# which moves with each release, so it's checked by its signature only.
function Save-Runtime([string] $dl) {
    Save-Signed 'https://aka.ms/vc14/vc_redist.x64.exe' (Join-Path $dl 'vc_redist.x64.exe') 'Microsoft Corporation'
}

# OBS's x64 installer for a release, checked against GitHub's digest where
# the asset has one, and by its signature.
function Save-Obs([string] $version, [string] $dl) {
    $api = 'https://api.github.com/repos/obsproject/obs-studio/releases/'
    $release = Invoke-RestMethod ($version -eq 'latest' ? "${api}latest" : "${api}tags/$version")
    # OBS 33.0.0 names it -Windows-x64-Installer.exe; up to 31.0, it was
    # -Windows-Installer.exe.
    $asset = $release.assets | Where-Object name -Match '^OBS-Studio-[\d.]+-Windows(-x64)?-Installer\.exe$' | Select-Object -First 1
    if (-not $asset) { throw "OBS $($release.tag_name) has no x64 installer." }
    Save-Signed $asset.browser_download_url (Join-Path $dl $asset.name) 'OBS Project, LLC' ("$($asset.digest)" -replace '^sha256:', '')
    [pscustomobject]@{ Version = $release.tag_name; File = $asset.name }
}

function Wait-File([string] $path, [int] $minutes) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Test-Path $path) -and $sw.Elapsed.TotalMinutes -lt $minutes) { Start-Sleep -Seconds 5 }
    Test-Path $path
}

# A fresh sandbox with this folder at C:\kit, $Dl's downloads at C:\dl, the
# MSI's folder at C:\msi, the probe's at C:\probe, FFmpeg's at C:\ffmpeg if
# given, and $Out at C:\out, the only one it can write to. setup.ps1 runs in
# it as SYSTEM, with -Interactive if given, and with -From, the name in $Dl
# of an older MSI to upgrade from, if given; then its user signs in, for a
# script that runs as them. Returns its ID; if setup fails, stops it and
# throws.
function Start-ChronoTVSandbox {
    param(
        [Parameter(Mandatory)] $Installer,
        [Parameter(Mandatory)] $Kit,
        [Parameter(Mandatory)] [string] $Dl,
        [Parameter(Mandatory)] [string] $Out,
        [string] $FFmpeg,
        [string] $From,
        [switch] $Interactive
    )
    $map = [Collections.Generic.List[object]]::new()
    $map.Add(@($PSScriptRoot, 'C:\kit', 'true'))
    $map.Add(@($Dl, 'C:\dl', 'true'))
    $map.Add(@((Split-Path $Kit.Msi), 'C:\msi', 'true'))
    if ($FFmpeg) { $map.Add(@($FFmpeg, 'C:\ffmpeg', 'true')) }
    $map.Add(@((Split-Path $Kit.Probe), 'C:\probe', 'true'))
    $map.Add(@($Out, 'C:\out', 'false'))
    $folders = ($map | ForEach-Object {
            "<MappedFolder><HostFolder>$([Security.SecurityElement]::Escape($_[0]))</HostFolder><SandboxFolder>$($_[1])</SandboxFolder><ReadOnly>$($_[2])</ReadOnly></MappedFolder>"
        }) -join ''
    # Networking, for Windows Time to sync; vGPU, for OBS's Direct3D 11.
    $xml = "<Configuration><vGPU>Enable</vGPU><Networking>Enable</Networking><MemoryInMB>8192</MemoryInMB><MappedFolders>$folders</MappedFolders></Configuration>"

    $id = (wsb start --config $xml --raw | ConvertFrom-Json).Id
    # For whatever stops this run, if this script can't (Stop-HiddenRun).
    Add-Content $record $id
    try {
        $setup = "C:\kit\setup.ps1 -Obs $($Installer.File) -Msi $(Split-Path $Kit.Msi -Leaf)$($From ? " -From $From" : '')$($Interactive ? ' -Interactive' : '')"
        wsb exec --id $id -r System -c "powershell.exe -NoProfile -ExecutionPolicy Bypass -File $setup" | Out-Null
        if (-not (Wait-File "$Out\setup.done" 12)) { throw 'Setup never finished.' }
        Get-Content "$Out\setup.txt" |
            Select-String -Pattern '^(CiTool|vc_redist|OBS installer|obs64|msiexec|older msiexec) |CheckProcessor|diagnostics$|problems:|plugins\\chronotv|clock passed|setup finished|FAILED' |
            Out-Host
        if (Select-String -Path "$Out\setup.txt" -Pattern '^FAILED' -Quiet) { throw 'Setup failed.' }

        # What runs as the sandbox's user needs a desktop session.
        Connect-Sandbox $id
    } catch {
        Stop-Sandbox $id
        throw
    }
    $id
}
