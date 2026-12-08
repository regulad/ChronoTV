# run.ps1's check, on the host (PowerShell 7). Reads every ST 0604 stamp back
# from the captured MPEG-TS, H.264 or HEVC, with ../read-stamps.ps1, and
# checks that every video packet has one, in the right layout. Exits 1 if
# not.
param([Parameter(Mandatory)] [string] $Out)

. (Join-Path $PSScriptRoot '..\read-stamps.ps1')
$ts = Join-Path $Out 'stream.ts'
if (-not (Test-Path $ts)) { 'verdict: FAIL: nothing was captured'; exit 1 }
$packets = [int](& ffprobe -v error -select_streams v:0 -count_packets -show_entries stream=nb_read_packets -of csv=p=0 $ts)
$codec = & ffprobe -v error -select_streams v:0 -show_entries stream=codec_name -of csv=p=0 $ts
$video = & ffprobe -v error -select_streams v:0 -show_entries stream=width,height,r_frame_rate -of csv=p=0 $ts
if (-not $ChronoTVUuids.ContainsKey("$codec")) { "verdict: FAIL: the video is $codec, not H.264 or HEVC"; exit 1 }

$ours = @(Read-ChronoTVStamps $ts $codec)
$bad = 0
$status = @{}
$times = foreach ($r in $ours) {
    $stamp = ConvertFrom-ChronoTVPayload $r.Payload
    if (-not $stamp) { $bad++; continue }
    $status['0x{0:X2}' -f $stamp.Status]++
    $stamp.Misp
}

# MISP time runs (TAI - UTC) - 8.000082 s = 28.999918 s ahead of POSIX time
# (AGENTS.md, "The bitstream contract").
$sorted = @($times | Sort-Object)
$utc = { param($m) [DateTimeOffset]::FromUnixTimeMilliseconds([int64](($m - 28999918) / 1000)).UtcDateTime.ToString('o') }
$steps = for ($k = 1; $k -lt $sorted.Count; $k++) { ($sorted[$k] - $sorted[$k - 1]) / 1000.0 }
$m = $steps | Measure-Object -Minimum -Maximum -Average

"video: $codec, $video, $packets packets"
"stamps: $($ours.Count) with the ST 0604 UUID, $bad with the wrong layout; status bytes: $(($status.GetEnumerator() | ForEach-Object { "$($_.Key) x$($_.Value)" }) -join ', ')"
if ($codec -eq 'hevc') { "time_code SEI: $(@($ours | Where-Object { $_.ContainsKey('hours_value') }).Count) of the stamps" }
if ($sorted.Count) {
    "first stamp $(& $utc $sorted[0]) UTC, last $(& $utc $sorted[-1]) UTC"
    'steps between stamps, in render order: min {0:N3} ms, max {1:N3} ms, mean {2:N3} ms' -f $m.Minimum, $m.Maximum, $m.Average
}
if ($ours.Count -gt 0 -and $ours.Count -eq $packets -and $bad -eq 0) {
    'verdict: PASS: every video packet carries a well-formed stamp'
    exit 0
} else {
    'verdict: FAIL'
    exit 1
}
