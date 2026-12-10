# The release test that AGENTS.md asks for ("Scope"): ChronoTV's MSI,
# installed in a fresh Windows Sandbox for each version of OBS, which must
# load the plugin and stamp every frame of a stream. By default, the version
# buildspec.json pins and the newest release. Run on the host, in PowerShell
# 7:
#
#   pwsh test/sandbox/run.ps1 [-Obs 33.0.0,latest] [-Msi <path>] [-From <path>]
#       [-Seconds 30] [-Receive [-Latency 120]]
#
# It runs out of sight: it starts itself again on a desktop that nothing
# shows, where Windows Sandbox's window opens too (host.ps1), and stops what
# it started there however it ends. If it's ended before it can, stop.ps1
# does. It refuses to start while Windows Sandbox runs.
#
# In each sandbox, setup.ps1 installs the Visual C++ runtime, OBS and the MSI
# as SYSTEM, and seeds OBS's settings; stream.ps1 streams over SRT to FFmpeg
# as the sandbox's user; then analyze.ps1 reads every stamp back, here on the
# host. Both scripts in the sandbox set DO_NOT_TRACK, so that a release's MSI
# reports nothing to Sentry. It exits 1 unless every version passes, and
# leaves what each run kept (the capture, OBS's logs, the MSI's log,
# screenshots) in a temporary folder, whose path it prints.
#
# With -From, an older release's MSI, setup.ps1 installs that one first, so
# that the MSI under test upgrades it: 0.2.0's, for one, whose plugin was in
# `bin\64bit`, which the upgrade must leave nothing of.
#
# analyze.ps1 also says where the stamps fell on the frame grid (AGENTS.md,
# "The frame grid"). The disciplined clock takes up to half a minute to lock
# at 30 fps, so where the grid matters, give the stream longer: -Seconds 120.
#
# With -Receive, OBS takes its own stream in instead (AGENTS.md,
# "Receiving"): loopback.ps1 puts the clock source and the receiver source in
# its scene and streams to that source, and analyze-loopback.ps1 goes by the
# source's own account of its frames, in OBS's log. Nothing is captured, so
# no stamp is read back. Give it a minute or more: -Seconds 60.
#
# It needs:
# - Windows Sandbox, with its `wsb` command (Windows 11 24H2 or later);
# - FFmpeg on PATH. Its folder is mapped into the sandbox, so a build that
#   needs DLLs must have them beside it;
# - cargo, which builds the clock probe (host.ps1);
# - the MSI, from `cargo run -p chronotv-msi`, unless -Msi names another,
#   such as a release's.
param(
    # Versions of OBS: a release's tag, or `latest`.
    [string[]] $Obs,
    [string] $Msi,
    # An older release's MSI, to upgrade from.
    [string] $From,
    # How long OBS streams, after its first 15 s.
    [int] $Seconds = 30,
    # OBS takes its own stream in, with the receiver source.
    [switch] $Receive,
    # The receiver source's latency, in frames.
    [int] $Latency = 120,
    # How many times OBS starts, streams and closes, in one sandbox
    # (loopback.ps1, stream.ps1).
    [int] $Cycles = 1,
    # Without -Receive: the clock source in OBS's scene too (stream.ps1).
    [switch] $Clock,
    # With -Receive: for how many seconds of each stream obs-websocket renders
    # the scene again and again (loopback.ps1).
    [int] $Stress = 0
)

. (Join-Path $PSScriptRoot 'host.ps1')
Enter-HiddenDesktop $PSCommandPath $PSBoundParameters
# `pwsh -File` passes a list as one word.
$Obs = @($Obs -split ',' | ForEach-Object Trim | Where-Object { $_ })
if (-not $Obs) {
    $pinned = (Get-Content (Join-Path $repo 'buildspec.json') -Raw | ConvertFrom-Json).dependencies.'obs-studio'.version
    $Obs = @($pinned, 'latest')
}
$kit = Resolve-Kit $Msi

# One version of OBS in a fresh sandbox. Returns whether it passed.
function Test-Obs($installer, [string] $out) {
    New-Item -ItemType Directory $out | Out-Null
    $id = Start-ChronoTVSandbox -Installer $installer -Kit $kit -Dl $dl -Out $out -FFmpeg $ffmpeg -From $older
    $name, $arguments = $Receive ? ('loopback', "-Seconds $Seconds -Latency $Latency -Cycles $Cycles -Stress $Stress") : ('stream', "-Seconds $Seconds -Cycles $Cycles$($Clock ? ' -Clock' : '')")
    # A cycle after the first takes OBS's start, its stream and its close.
    $minutes = [math]::Ceiling($Seconds / 60) + 6 + ($Cycles - 1) * [math]::Ceiling(($Seconds + 60) / 60)
    if ($Receive) { $minutes += $Cycles * [math]::Ceiling($Stress / 60) }
    try {
        wsb exec --id $id -r ExistingLogin -c "powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\kit\$name.ps1 $arguments" | Out-Null
        if (-not (Wait-File "$out\$name.done" $minutes)) { throw 'The stream never finished.' }
        Get-Content "$out\$name.txt" |
            Select-String -Pattern 'OBS |FFmpeg|scene collection|killing|StopStream|GetStreamStatus|loopback-|cycle |stress:|\.dmp |no dump|(stream|loopback) finished|FAILED' |
            Out-Host
        # The plugin's lines, and libobs's own if it couldn't load it, as where
        # OBS's FFmpeg isn't the one it links.
        Get-ChildItem $out -Filter '20*.txt' | Select-String -Pattern "\[chronotv\]|Module '.*chronotv.*' not loaded|==== Streaming (Start|Stop)" |
            ForEach-Object { "$($_.Filename): $($_.Line)" } | Out-Host
    } finally {
        Stop-Sandbox $id
    }
    $(if ($Receive) {
            & (Join-Path $PSScriptRoot 'analyze-loopback.ps1') -Out $out -Seconds $Seconds -Latency $Latency
        } else {
            & (Join-Path $PSScriptRoot 'analyze.ps1') -Out $out
        }) | Tee-Object (Join-Path $out 'analysis.txt') | Out-Host
    $passed = $LASTEXITCODE -eq 0
    # An OBS that crashed, or had to be killed, fails whatever its stream did:
    # one crashed as it closed, after a stream that passed (2026-12-09).
    foreach ($crash in Get-ChildItem $out -Filter 'Crash *.txt') {
        "FAIL: OBS crashed ($($crash.Name)):" | Out-Host
        Get-Content $crash.FullName -TotalCount 60 | Out-Host
        $passed = $false
    }
    if (Select-String -Path "$out\$name.txt" -Pattern '^(OBS|first) did not exit' -Quiet) {
        "FAIL: OBS didn't exit when it was closed, and was killed" | Out-Host
        $passed = $false
    }
    # OBS stopped answering obs-websocket, and was dumped (obs-hung.dmp) and
    # killed (guest.ps1's Stop-HungObs).
    if (Select-String -Path "$out\$name.txt" -Pattern '^OBS hung' -Quiet) {
        "FAIL: OBS hung, and was killed" | Out-Host
        $passed = $false
    }
    $passed
}

$work = [IO.Directory]::CreateTempSubdirectory('chronotv-sandbox-').FullName
$dl = (New-Item -ItemType Directory (Join-Path $work 'dl')).FullName
$ffmpeg = Find-FFmpeg
"MSI: $($kit.Msi)"
# The older MSI's file name in $dl, which the sandbox sees as C:\dl.
$older = ''
if ($From) {
    $older = "from-$(Split-Path $From -Leaf)"
    Copy-Item (Resolve-Path $From).Path (Join-Path $dl $older)
    "upgrading from: $From"
}
"kept in: $work"
$results = [ordered]@{}
try {
    Save-Runtime $dl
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
