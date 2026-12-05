# The release test that AGENTS.md asks for ("Scope"): OpenClockInject's MSI,
# installed in a fresh Windows Sandbox for each version of OBS, which must
# load the plugin and stamp every frame of a stream. By default, the version
# buildspec.json pins and the newest release. Run on the host, in PowerShell
# 7:
#
#   pwsh test/sandbox/run.ps1 [-Obs 31.0.0, latest] [-Msi <path>]
#
# In each sandbox, setup.ps1 installs the Visual C++ runtime, OBS and the MSI
# as SYSTEM, and seeds OBS's settings; stream.ps1 streams over SRT to FFmpeg
# as the sandbox's user; then analyze.ps1 reads every stamp back, here on the
# host. Both scripts in the sandbox set DO_NOT_TRACK, so that a release's MSI
# reports nothing to Sentry. It exits 1 unless every version passes, and
# leaves what each run kept (the capture, OBS's logs, the MSI's log,
# screenshots) in a temporary folder, whose path it prints.
#
# It needs:
# - Windows Sandbox, with its `wsb` command (Windows 11 24H2 or later);
# - FFmpeg on PATH. Its folder is mapped into the sandbox, so a build that
#   needs DLLs must have them beside it;
# - the build configured with -DENABLE_TESTS=ON, for the clock probe;
# - the MSI, from `cargo run --manifest-path installer/Cargo.toml`, unless
#   -Msi names another, such as a release's.
param(
    # Versions of OBS: a release's tag, or `latest`.
    [string[]] $Obs,
    [string] $Msi,
    [string] $BuildDir,
    [int] $Seconds = 30
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
if (-not $Obs) {
    $pinned = (Get-Content (Join-Path $repo 'buildspec.json') -Raw | ConvertFrom-Json).dependencies.'obs-studio'.version
    $Obs = @($pinned, 'latest')
}
if (-not $BuildDir) { $BuildDir = Join-Path $repo 'build_x64' }
if (-not $Msi) {
    $Msi = (Get-ChildItem (Join-Path $repo 'installer\target\msi') -Filter 'OpenClockInject-*-x64.msi' |
        Sort-Object LastWriteTime | Select-Object -Last 1).FullName
}
if (-not $Msi -or -not (Test-Path $Msi)) { throw 'No MSI: build it, or name one with -Msi.' }
$Msi = (Resolve-Path $Msi).Path
$probe = Join-Path $BuildDir 'test\RelWithDebInfo\openclockinject-timesync-probe.exe'
if (-not (Test-Path $probe)) { throw "No clock probe at $probe`: build with -DENABLE_TESTS=ON." }
Get-Command wsb -CommandType Application | Out-Null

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

# OBS's x64 installer for a release, checked against GitHub's digest where
# the asset has one, and by its signature.
function Save-Obs([string] $version, [string] $dl) {
    $api = 'https://api.github.com/repos/obsproject/obs-studio/releases/'
    $release = Invoke-RestMethod ($version -eq 'latest' ? "${api}latest" : "${api}tags/$version")
    # OBS 31.0.0 names it -Windows-Installer.exe, 33.0.3 -Windows-x64-Installer.exe.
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

# One version of OBS in a fresh sandbox. Returns whether it passed.
function Test-Obs($installer, [string] $out) {
    New-Item -ItemType Directory $out | Out-Null
    $map = @(
        @($PSScriptRoot, 'C:\kit', 'true'),
        @($dl, 'C:\dl', 'true'),
        @((Split-Path $Msi), 'C:\msi', 'true'),
        @($ffmpeg, 'C:\ffmpeg', 'true'),
        @((Split-Path $probe), 'C:\probe', 'true'),
        @($out, 'C:\out', 'false')
    )
    $folders = ($map | ForEach-Object {
            "<MappedFolder><HostFolder>$([Security.SecurityElement]::Escape($_[0]))</HostFolder><SandboxFolder>$($_[1])</SandboxFolder><ReadOnly>$($_[2])</ReadOnly></MappedFolder>"
        }) -join ''
    # Networking, for Windows Time to sync; vGPU, for OBS's Direct3D 11.
    $xml = "<Configuration><vGPU>Enable</vGPU><Networking>Enable</Networking><MemoryInMB>8192</MemoryInMB><MappedFolders>$folders</MappedFolders></Configuration>"

    $id = (wsb start --config $xml --raw | ConvertFrom-Json).Id
    try {
        wsb exec --id $id -r System -c "powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\kit\setup.ps1 -Obs $($installer.File) -Msi $(Split-Path $Msi -Leaf)" | Out-Null
        if (-not (Wait-File "$out\setup.done" 12)) { throw 'Setup never finished.' }
        Get-Content "$out\setup.txt" |
            Select-String -Pattern '^(CiTool|vc_redist|OBS installer|obs64|msiexec) |CheckProcessor|diagnostics$|problems:|clock passed|setup finished|FAILED' |
            Out-Host
        if (Select-String -Path "$out\setup.txt" -Pattern '^FAILED' -Quiet) { return $false }

        # The stream runs as the sandbox's user, which needs a desktop session.
        Start-Process wsb -ArgumentList 'connect', '--id', $id -WindowStyle Hidden
        $sw = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Seconds 5
            wsb exec --id $id -r ExistingLogin -c 'cmd.exe /c exit 0' *> $null
        } until ($LASTEXITCODE -eq 0 -or $sw.Elapsed.TotalSeconds -gt 120)

        wsb exec --id $id -r ExistingLogin -c "powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\kit\stream.ps1 -Seconds $Seconds" | Out-Null
        if (-not (Wait-File "$out\stream.done" ([math]::Ceiling($Seconds / 60) + 6))) { throw 'The stream never finished.' }
        Get-Content "$out\stream.txt" |
            Select-String -Pattern 'OBS |FFmpeg|scene collection|killing|StopStream|GetStreamStatus|stream finished|FAILED' |
            Out-Host
        Get-ChildItem $out -Filter '20*.txt' | Select-String -Pattern '\[openclockinject\]|==== Streaming (Start|Stop)' |
            ForEach-Object { "$($_.Filename): $($_.Line)" } | Out-Host
    } finally {
        wsb stop --id $id | Out-Null
    }
    & (Join-Path $PSScriptRoot 'analyze.ps1') -Out $out | Tee-Object (Join-Path $out 'analysis.txt') | Out-Host
    $LASTEXITCODE -eq 0
}

$work = [IO.Directory]::CreateTempSubdirectory('oci-sandbox-').FullName
$dl = (New-Item -ItemType Directory (Join-Path $work 'dl')).FullName
$ffmpeg = Find-FFmpeg
"MSI: $Msi"
"kept in: $work"
$results = [ordered]@{}
try {
    # Microsoft's permanent link to the latest supported Visual C++ runtime,
    # which moves with each release, so it's checked by its signature only.
    Save-Signed 'https://aka.ms/vc14/vc_redist.x64.exe' (Join-Path $dl 'vc_redist.x64.exe') 'Microsoft Corporation'
    foreach ($version in $Obs) {
        $installer = Save-Obs $version $dl
        "=== OBS $($installer.Version)"
        try {
            $results[$installer.Version] = Test-Obs $installer (Join-Path $work "obs-$($installer.Version)")
        } catch {
            "FAILED: $_"
            $results[$installer.Version] = $false
        }
    }
} finally {
    # The installers are 170 MB or more each, and are downloaded again.
    Remove-Item -Recurse -Force $dl
}
''
$results.GetEnumerator() | ForEach-Object { "OBS $($_.Key): $($_.Value ? 'PASS' : 'FAIL')" }
"kept in: $work"
if ($results.Count -eq 0 -or $results.Values -contains $false) { exit 1 }
