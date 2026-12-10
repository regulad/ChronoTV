# run.ps1 -Receive's verdict, on the host, from what loopback.ps1 kept in
# $Out: the receiver source's own account of its frames, in OBS's log, and
# the pictures of the scene. It passes when the source showed nearly every
# frame of the stream, each stamped its latency before the frame it was shown
# in, to within a frame, which is as near as two frames off the grid can be
# told to be (AGENTS.md, "Receiving"). The frames it held the one before for
# aren't counted: once the stream stops, it holds its last until OBS closes.
# Whether the pictures show what the stamps say, the clocks that far apart,
# is for whoever looks at them.
param(
    [Parameter(Mandatory)] [string] $Out,
    # What loopback.ps1 was given.
    [int] $Seconds = 60,
    [int] $Latency = 120
)

$ErrorActionPreference = 'Stop'
# What setup.ps1 has OBS render.
$fps = 30

# The receiver's module logs under its own name, chronotv-receiver.
$account = Get-ChildItem $Out -Filter '20*.txt' | Select-String -Pattern '\[chronotv-receiver\].*the receiver of .* asked for' | Select-Object -Last 1
if (-not $account) {
    "FAIL: the receiver source logged nothing. Does the MSI have the receiver's module, from a build with -DCHRONOTV_RECEIVER=ON?"
    exit 1
}
$account.Line
$read = [regex]::Match($account.Line, 'it showed (\d+)(?:, stamped (-?[\d.]+) to (-?[\d.]+) ms before the frames they were shown in)?, and held .* (\d+) frames with a stamp')
if (-not $read.Success) { "FAIL: the receiver source's line isn't as expected"; exit 1 }
$shown = [int] $read.Groups[1].Value
$stamped = [int] $read.Groups[4].Value
"It showed $shown of the stream's $stamped frames."

$failed = @()
$least = [int] ($Seconds * $fps * 0.9)
if ($stamped -lt $least) { $failed += "the stream had $stamped frames, fewer than $least" }
if ($shown * 100 -lt $stamped * 99) { $failed += "it showed $shown of the stream's $stamped frames, fewer than 99%" }
if ($read.Groups[2].Success) {
    $period = 1000 / $fps
    $from, $to = [double] $read.Groups[2].Value, [double] $read.Groups[3].Value
    "Latency: $Latency frames, $('{0:n3}' -f ($Latency * $period)) ms; the frames shown were stamped $('{0:n3}' -f ($from / $period)) to $('{0:n3}' -f ($to / $period)) frames before OBS's."
    if ($from -le ($Latency - 1) * $period -or $to -ge ($Latency + 1) * $period) {
        $failed += "its frames were stamped $from to $to ms before OBS's, a frame or more from $Latency frames"
    }
} else {
    $failed += "it didn't say how long before OBS's frames the ones it showed were stamped"
}
$pictures = @(Get-ChildItem $Out -Filter 'loopback-*.png')
"Pictures of the scene: $($pictures.Count), in $Out"
if ($pictures.Count -lt 4) { $failed += "only $($pictures.Count) of 4 pictures" }

if ($failed) {
    $failed | ForEach-Object { "FAIL: $_" }
    exit 1
}
'PASS'
