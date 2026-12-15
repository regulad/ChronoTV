# run.ps1 -Receive's verdict, on the host, from what receive.ps1 kept in
# $Out: OBS's log, with the receiver source's own account of its frames, and
# the pictures of the scene. It passes when:
# - OBS took its clock slide from its settings;
# - the source showed nearly every frame of the stream, each stamped within a
#   frame of the frame it was shown in, by OBS's slid clock: the same frame of
#   the grid, as near as OBS's own frames are to it before the disciplined
#   clock has locked;
# - it warned of nothing: the stream came in time, stamped, and on the grid
#   (AGENTS.md, "The receiver source").
# With -Bypass, its receiving bypass was on, and in place of the second: it
# says it was bypassed, and showed nearly every frame, each as long after its
# stamp as the others, give or take a frame, and less long than the slide,
# which it ignores.
# With -Convert, the receiver source was a Media Source first, which the
# conversion must have made a receiver of, with its stream and color range,
# its crop and filter, in both its scenes, leaving no Media Source behind.
# The frames it held the one before for aren't counted: once the stream
# stops, it holds its last until OBS closes. Whether the pictures look right
# is for whoever looks at them.
param(
    [Parameter(Mandatory)] [string] $Out,
    # What receive.ps1 was given.
    [int] $Seconds = 60,
    [int] $Slide = 8,
    [switch] $Bypass,
    [switch] $Convert
)

$ErrorActionPreference = 'Stop'
# What setup.ps1 has OBS render, and receive.ps1 has FFmpeg send.
$fps = 30
$logs = @(Get-ChildItem $Out -Filter '20*.txt')
$failed = @()

# As settings.rs logs it as the plugin loads.
$slid = "the clock slide is -$Slide.000 s, from the profile 'ChronoTV'"
if (-not ($logs | Select-String -SimpleMatch $slid)) { $failed += "OBS never logged: $slid" }

# The receiver source logs under the plugin's name, chronotv: its fullest
# account, which is its last, unless the media controls started it over
# (-Convert).
$account = $logs | Select-String -Pattern '\[chronotv\].*the receiver of .* asked for' |
    Sort-Object { [int] [regex]::Match($_.Line, 'it showed (\d+)').Groups[1].Value } |
    Select-Object -Last 1
if (-not $account) {
    "FAIL: the receiver source logged nothing. Did OBS load the plugin, which links OBS's FFmpeg by its major versions?"
    exit 1
}
$account.Line
$read = [regex]::Match($account.Line, 'it showed (\d+)(?:, stamped (-?[\d.]+) to (-?[\d.]+) ms before the frames they were shown in)?, and held .* (\d+) frames with a stamp')
if (-not $read.Success) { "FAIL: the receiver source's line isn't as expected"; exit 1 }
$shown = [int] $read.Groups[1].Value
$stamped = [int] $read.Groups[4].Value
"It showed $shown of the stream's $stamped frames."

$least = [int] ($Seconds * $fps * 0.9)
if ($stamped -lt $least) { $failed += "the stream had $stamped frames, fewer than $least" }
if ($shown * 100 -lt $stamped * 99) { $failed += "it showed $shown of the stream's $stamped frames, fewer than 99%" }
$bypassed = $account.Line -match 'bypassing the frame grid and the clock slide'
if ($Bypass -ne $bypassed) { $failed += "its line says it was $(if (-not $bypassed) { 'not ' })bypassed" }
if ($read.Groups[2].Success) {
    $period = 1000 / $fps
    $from, $to = [double] $read.Groups[2].Value, [double] $read.Groups[3].Value
    if ($Bypass) {
        # By OBS's own time, which the slide doesn't move.
        "Bypassed, under a slide of -$Slide s: the frames shown were stamped $from to $to ms before OBS's own time."
        if ($to - $from -ge $period) { $failed += "its frames were shown $from to $to ms after their stamps, more than a frame apart" }
        if ($to -ge $Slide * 1000) { $failed += "its frames were shown $to ms after their stamps, as late as the slide, which it ignores" }
    } else {
        "Slide: -$Slide s; the frames shown were stamped $('{0:n3}' -f ($from / $period)) to $('{0:n3}' -f ($to / $period)) frames before OBS's, by its slid clock."
        if ([math]::Abs($from) -ge $period -or [math]::Abs($to) -ge $period) {
            $failed += "its frames were stamped $from to $to ms before OBS's, a frame or more from its own"
        }
    }
} else {
    $failed += "it didn't say how long before OBS's frames the ones it showed were stamped"
}
# The receiver source's warnings (receiver_source.rs), none of which this
# stream should set off.
foreach ($warning in $logs | Select-String -Pattern 'gets its stream too late|without MISB ST 0604 stamps|off ST 2059-1''s frame grid') {
    $failed += "it warned: $($warning.Line)"
}
if ($Convert) {
    $file = Join-Path $Out 'convert.json'
    if (-not (Test-Path $file)) {
        $failed += 'receive.ps1 kept no convert.json: the conversion never ran'
    } else {
        $converted = Get-Content $file -Raw | ConvertFrom-Json
        "Converted: $($converted.kind), in $($converted.scenes -join ', '), with filters $($converted.filters -join ', ')."
        if ($converted.kind -ne 'chronotv_receiver') { $failed += "the source is $($converted.kind) after the conversion" }
        if ($converted.settings.url -ne 'srt://127.0.0.1:9000?mode=listener') { $failed += "its URL is $($converted.settings.url)" }
        if ($converted.settings.color_range -ne 1) { $failed += "its color range is $($converted.settings.color_range), not Limited's 1" }
        if ($converted.filters -notcontains 'Color Correction') { $failed += 'its video filter is gone' }
        if (@($converted.scenes).Count -ne 2) { $failed += "it's in $(@($converted.scenes).Count) scenes, not 2" }
        if ($converted.transform.cropLeft -ne 16 -or $converted.transform.cropBottom -ne 8) { $failed += 'its crop is gone' }
        if ([math]::Abs($converted.transform.scaleX - 0.6) -gt 0.001) { $failed += "its scale is $($converted.transform.scaleX)" }
        if (@($converted.media_sources).Count) { $failed += "Media Sources are left: $($converted.media_sources -join ', ')" }
    }
    if (-not ($logs | Select-String -SimpleMatch 'converted the Media Source "ChronoTV Receiver"')) {
        $failed += "OBS never logged the conversion"
    }
    # OBS's media controls: playing once it showed frames, paused and
    # playing again, stopped, and opening once played or restarted without
    # a sender.
    $file = Join-Path $Out 'controls.json'
    if (-not (Test-Path $file)) {
        $failed += 'receive.ps1 kept no controls.json: the media controls were never tried'
    } else {
        $states = @((Get-Content $file -Raw | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $_.Value -replace '^OBS_MEDIA_STATE_', '' })
        $expected = 'PLAYING', 'PAUSED', 'PLAYING', 'STOPPED', 'OPENING', 'OPENING'
        "Media controls: $($states -join ', ')."
        if (($states -join ',') -ne ($expected -join ',')) { $failed += "the media controls left it $($states -join ', '), not $($expected -join ', ')" }
    }
}
$pictures = @(Get-ChildItem $Out -Filter 'receive-*.png')
"Pictures of the scene: $($pictures.Count), in $Out"
if ($pictures.Count -lt 4) { $failed += "only $($pictures.Count) of 4 pictures" }

if ($failed) {
    $failed | ForEach-Object { "FAIL: $_" }
    exit 1
}
'PASS'
