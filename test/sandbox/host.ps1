# What run.ps1 and screenshots.ps1 share on the host, in PowerShell 7:
# dot-sourced by both, after their parameters.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path

# The MSI and the clock probe the sandbox takes: -Msi, or the newest from
# `cargo run -p chronotv-msi`, and the probe, an example of the clock check's
# crate, which cargo builds here, as CTest's timesync-read does. Returns both
# as full paths.
function Resolve-Kit([string] $Msi) {
    if (-not $Msi) {
        $Msi = (Get-ChildItem (Join-Path $repo 'target\msi') -Filter 'ChronoTV-*-x64.msi' |
            Sort-Object LastWriteTime | Select-Object -Last 1).FullName
    }
    if (-not $Msi -or -not (Test-Path $Msi)) { throw 'No MSI: build it, or name one with -Msi.' }
    $name = 'chronotv-timesync-probe'
    cargo build --locked --manifest-path (Join-Path $repo 'Cargo.toml') --package chronotv-timesync --example $name | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'The clock probe failed to build.' }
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
    try {
        $setup = "C:\kit\setup.ps1 -Obs $($Installer.File) -Msi $(Split-Path $Kit.Msi -Leaf)$($From ? " -From $From" : '')$($Interactive ? ' -Interactive' : '')"
        wsb exec --id $id -r System -c "powershell.exe -NoProfile -ExecutionPolicy Bypass -File $setup" | Out-Null
        if (-not (Wait-File "$Out\setup.done" 12)) { throw 'Setup never finished.' }
        Get-Content "$Out\setup.txt" |
            Select-String -Pattern '^(CiTool|vc_redist|OBS installer|obs64|msiexec|older msiexec) |CheckProcessor|diagnostics$|problems:|plugins\\chronotv\\|clock passed|setup finished|FAILED' |
            Out-Host
        if (Select-String -Path "$Out\setup.txt" -Pattern '^FAILED' -Quiet) { throw 'Setup failed.' }

        # What runs as the sandbox's user needs a desktop session.
        Start-Process wsb -ArgumentList 'connect', '--id', $id -WindowStyle Hidden
        $sw = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Seconds 5
            wsb exec --id $id -r ExistingLogin -c 'cmd.exe /c exit 0' *> $null
        } until ($LASTEXITCODE -eq 0 -or $sw.Elapsed.TotalSeconds -gt 120)
    } catch {
        wsb stop --id $id | Out-Null
        throw
    }
    $id
}
