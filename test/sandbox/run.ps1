# The release test that AGENTS.md asks for ("Scope"): ChronoTV's MSI,
# installed in a fresh Windows Sandbox for each version of OBS, which must
# load the plugin and stamp every frame of a stream. By default, the version
# buildspec.json pins and the newest release. Run on the host, in PowerShell
# 7:
#
#   pwsh test/sandbox/run.ps1 [-Obs 33.0.0,latest] [-Msi <path>] [-From <path>]
#       [-Seconds 30] [-Receive [-Slide 8] [-Bypass] [-Convert]]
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
# With -Receive, OBS takes a stream in instead (AGENTS.md, "Receiving"):
# receive.ps1 slides OBS's clock back -Slide seconds, puts the clock source
# and the receiver source in its scene, and has FFmpeg send that source a
# stream stamped on the frame grid. analyze-receive.ps1 goes by the source's
# own account of its frames, in OBS's log, and fails where it warned of the
# stream. Nothing is captured, so no stamp is read back. Give it a minute or
# more: -Seconds 60. With -Bypass, the receiver source's receiving bypass is
# on: it must show the stream from when its first frame came, whatever the
# slide, each frame as long after its stamp as the one before. With
# -Convert, the receiver source starts as a Media Source, in two scenes, which
# the Tools menu's conversion, driven through UI Automation, must make a
# receiver of, with its settings, crop, filter and scenes.
#
# It needs:
# - Windows Sandbox, with its `wsb` command (Windows 11 24H2 or later);
# - FFmpeg on PATH. Its folder is mapped into the sandbox, so a build that
#   needs DLLs must have them beside it;
# - cargo, which builds the clock probe and chronotv-stamp-file (host.ps1);
# - the MSI, from `cargo run -p chronotv-msi`, unless -Msi names another,
#   such as a release's.
param(
    # Versions of OBS: a release's tag, or `latest`.
    [string[]] $Obs,
    [string] $Msi,
    # An older release's MSI, to upgrade from.
    [string] $From,
    # How long OBS streams, or FFmpeg sends with -Receive, after its first
    # 15 s.
    [int] $Seconds = 30,
    # OBS takes a stream in from FFmpeg, with the receiver source.
    [switch] $Receive,
    # With -Receive: how far OBS's clock is slid back, in seconds.
    [int] $Slide = 8,
    # With -Receive: the receiver source's receiving bypass on, under a slide
    # of 30 s unless -Slide says otherwise: a bypassed stream is as late as
    # what FFmpeg read as it opened it, which was 8.6 s once, so the slide
    # it ignores has to be longer than that to tell them apart.
    [switch] $Bypass,
    # With -Receive: the receiver source made from a Media Source, by the
    # Tools menu's conversion.
    [switch] $Convert,
    # How many times OBS starts, streams or takes a stream in, and closes, in
    # one sandbox (receive.ps1, stream.ps1).
    [int] $Cycles = 1,
    # Without -Receive: the clock source in OBS's scene too (stream.ps1).
    [switch] $Clock,
    # With -Receive: for how many seconds of each stream obs-websocket renders
    # the scene again and again (receive.ps1).
    [int] $Stress = 0
)

. (Join-Path $PSScriptRoot 'host.ps1')
Enter-HiddenDesktop $PSCommandPath $PSBoundParameters
if ($Bypass -and -not $PSBoundParameters.ContainsKey('Slide')) { $Slide = 30 }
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
    $name, $arguments = $Receive ? ('receive', "-Seconds $Seconds -Slide $Slide -Cycles $Cycles -Stress $Stress$($Bypass ? ' -Bypass' : '')$($Convert ? ' -Convert' : '')") :('stream', "-Seconds $Seconds -Cycles $Cycles$($Clock ? ' -Clock' : '')")
    # A cycle after the first takes OBS's start, its stream and its close.
    $minutes = [math]::Ceiling($Seconds / 60) + 6 + ($Cycles - 1) * [math]::Ceiling(($Seconds + 60) / 60)
    # Encoding the stream, and in each cycle, the slide twice over: before its
    # first frame shows, and after its last is sent.
    if ($Receive) { $minutes += 2 + $Cycles * ([math]::Ceiling($Stress / 60) + [math]::Ceiling((2 * $Slide + 20) / 60)) }
    try {
        wsb exec --id $id -r ExistingLogin -c "powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\kit\$name.ps1 $arguments" | Out-Null
        if (-not (Wait-File "$out\$name.done" $minutes)) { throw 'The stream never finished.' }
        Get-Content "$out\$name.txt" |
            Select-String -Pattern 'OBS |FFmpeg|scene collection|killing|StopStream|GetStreamStatus|receive-|sending|cycle |stress:|\.dmp |no dump|(stream|receive) finished|FAILED' |
            Out-Host
        # The plugin's lines, and libobs's own if it couldn't load it, as where
        # OBS's FFmpeg isn't the one it links.
        Get-ChildItem $out -Filter '20*.txt' | Select-String -Pattern "\[chronotv\]|Module '.*chronotv.*' not loaded|==== Streaming (Start|Stop)" |
            ForEach-Object { "$($_.Filename): $($_.Line)" } | Out-Host
    } finally {
        Stop-Sandbox $id
    }
    $(if ($Receive) {
            & (Join-Path $PSScriptRoot 'analyze-receive.ps1') -Out $out -Seconds $Seconds -Slide $Slide -Bypass:$Bypass -Convert:$Convert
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
