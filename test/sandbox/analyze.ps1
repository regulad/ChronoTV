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

# Where a stamp falls on ST 2059-1's frame grid, as a receiver would count it
# (AGENTS.md, "The frame grid"): in milliseconds after its nearest alignment
# point, which is a whole number of frames of PTP time, MISP time + 8.000082 s.
$num, $den = [decimal[]](("$video" -split ',')[-1] -split '/')
$phase = {
    param($m)
    $ptp = [decimal]$m + 8000082
    $index = [decimal]::Round($ptp * $num / ($den * 1000000))
    [double](($ptp - $index * $den * 1000000 / $num) / 1000)
}

"video: $codec, $video, $packets packets"
"stamps: $($ours.Count) with the ST 0604 UUID, $bad with the wrong layout; status bytes: $(($status.GetEnumerator() | ForEach-Object { "$($_.Key) x$($_.Value)" }) -join ', ')"
if ($codec -eq 'hevc') { "time_code SEI: $(@($ours | Where-Object { $_.ContainsKey('hours_value') }).Count) of the stamps" }
if ($sorted.Count) {
    "first stamp $(& $utc $sorted[0]) UTC, last $(& $utc $sorted[-1]) UTC"
    'steps between stamps, in render order: min {0:N3} ms, max {1:N3} ms, mean {2:N3} ms' -f $m.Minimum, $m.Maximum, $m.Average
    if ($num -gt 0 -and $den -gt 0) {
        $all = $sorted | ForEach-Object { & $phase $_ } | Measure-Object -Minimum -Maximum
        $end = $sorted | Where-Object { $_ + 10000000 -ge $sorted[-1] } | ForEach-Object { & $phase $_ } | Measure-Object -Minimum -Maximum
        $signed = '{0:+0.000;-0.000}'
        "on ST 2059-1's frame grid at $num/$den fps, from each stamp's alignment point: " +
        "the first $($signed -f (& $phase $sorted[0])) ms, all within $($signed -f $all.Minimum) to $($signed -f $all.Maximum) ms, " +
        "the last 10 s within $($signed -f $end.Minimum) to $($signed -f $end.Maximum) ms"
    }
}
if ($ours.Count -gt 0 -and $ours.Count -eq $packets -and $bad -eq 0) {
    'verdict: PASS: every video packet carries a well-formed stamp'
    exit 0
} else {
    'verdict: FAIL'
    exit 1
}
