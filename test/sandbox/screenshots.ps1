# Screenshots of ChronoTV, in screenshots/ at the repository's root, which
# the README shows, and pages elsewhere use, such as the dl30rock post on
# regulad.net: the installer's pages as someone installing it by hand sees
# them, the clock source in OBS, and what someone directing a match uses (the
# settings dialog, the conversion's dialog and a receiver's properties), taken
# in a fresh Windows Sandbox. Run on the host, in PowerShell 7:
#
#   pwsh test/sandbox/screenshots.ps1 [-Obs latest] [-Msi <path>]
#
# setup.ps1 installs the Visual C++ runtime and OBS as SYSTEM, and seeds
# OBS's settings; shots.ps1 then installs the MSI through its pages as the
# sandbox's user, removes it once the clock passes and installs it again, then
# shows OBS's windows, saving each window as a PNG. If every page is as
# expected, it copies those into screenshots/, and prints their paths;
# otherwise it exits 1, and copies nothing. The run's MSI and OBS logs, and
# full screens, stay in a temporary folder, whose path it prints. It needs
# what run.ps1 needs, but for FFmpeg, and runs out of sight as run.ps1 does:
# the pages are the sandbox's own screen's, which it draws whether or not
# anything shows its window.
param(
    # A version of OBS: a release's tag, or `latest`.
    [string] $Obs = 'latest',
    [string] $Msi
)

. (Join-Path $PSScriptRoot 'host.ps1')
Enter-HiddenDesktop $PSCommandPath $PSBoundParameters
$kit = Resolve-Kit $Msi

$work = [IO.Directory]::CreateTempSubdirectory('chronotv-screenshots-').FullName
$dl = (New-Item -ItemType Directory (Join-Path $work 'dl')).FullName
$out = (New-Item -ItemType Directory (Join-Path $work 'out')).FullName
"MSI: $($kit.Msi)"
"kept in: $out"
try {
    Save-Runtime $dl
    $installer = Save-Obs $Obs $dl
    "=== OBS $($installer.Version)"
    $id = Start-ChronoTVSandbox -Installer $installer -Kit $kit -Dl $dl -Out $out -Interactive
    try {
        wsb exec --id $id -r ExistingLogin -c "powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\kit\shots.ps1 -Msi $(Split-Path $kit.Msi -Leaf)" | Out-Null
        if (-not (Wait-File "$out\shots.done" 20)) { throw 'The screenshots never finished.' }
        Get-Content "$out\shots.txt" |
            Select-String -Pattern '\.png|foreground|installed|removed|offers|clock passed|scene collection|picked|converted|killing|finished|FAILED' |
            Out-Host
    } finally {
        Stop-Sandbox $id
    }
} finally {
    # OBS's installer is 170 MB or more, and is downloaded again.
    Remove-Item -Recurse -Force $dl
}
''
if (Select-String -Path "$out\shots.txt" -Pattern '^FAILED' -Quiet) {
    Get-ChildItem $out -Filter '*.png' | ForEach-Object { $_.FullName }
    exit 1
}
# The windows' PNGs; the full screens (screen-*.png) are for finding out
# what went wrong, and stay with the logs.
$shots = New-Item -ItemType Directory -Force (Join-Path $repo 'screenshots')
Get-ChildItem $out -Filter '*.png' | Where-Object Name -NotLike 'screen-*' |
    Copy-Item -Destination $shots -PassThru | ForEach-Object { $_.FullName }
