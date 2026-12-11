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
# The frames it held the one before for aren't counted: once the stream
# stops, it holds its last until OBS closes. Whether the pictures look right
# is for whoever looks at them.
param(
    [Parameter(Mandatory)] [string] $Out,
    # What receive.ps1 was given.
    [int] $Seconds = 60,
    [int] $Slide = 8,
    [switch] $Bypass
)

$ErrorActionPreference = 'Stop'
# What setup.ps1 has OBS render, and receive.ps1 has FFmpeg send.
$fps = 30
$logs = @(Get-ChildItem $Out -Filter '20*.txt')
$failed = @()

# As settings.rs logs it as the plugin loads.
$slid = "the clock slide is -$Slide.000 s, from ChronoTV's settings"
if (-not ($logs | Select-String -SimpleMatch $slid)) { $failed += "OBS never logged: $slid" }

# The receiver source logs under the plugin's name, chronotv.
$account = $logs | Select-String -Pattern '\[chronotv\].*the receiver of .* asked for' | Select-Object -Last 1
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
$pictures = @(Get-ChildItem $Out -Filter 'receive-*.png')
"Pictures of the scene: $($pictures.Count), in $Out"
if ($pictures.Count -lt 4) { $failed += "only $($pictures.Count) of 4 pictures" }

if ($failed) {
    $failed | ForEach-Object { "FAIL: $_" }
    exit 1
}
'PASS'
