# run.ps1's check, on the host (PowerShell 7). Reads every ST 0604 stamp back
# from the captured MPEG-TS with FFmpeg's trace_headers, as check-ffmpeg.ps1
# does, and checks that every video packet has one, in the right layout.
# Exits 1 if not.
param([Parameter(Mandatory)] [string] $Out)

$ts = Join-Path $Out 'stream.ts'
if (-not (Test-Path $ts)) { 'verdict: FAIL: nothing was captured'; exit 1 }
$uuid = [byte[]][char[]]'MISPmicrosectime'
$packets = [int](& ffprobe -v error -select_streams v:0 -count_packets -show_entries stream=nb_read_packets -of csv=p=0 $ts)
$codec = & ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height,r_frame_rate -of csv=p=0 $ts

$records = [System.Collections.Generic.List[hashtable]]::new()
$current = $null
foreach ($line in (& ffmpeg -hide_banner -i $ts -map 0:v:0 -c:v copy -bsf:v trace_headers -f null - 2>&1)) {
    if ("$line" -notmatch '\]\s+\d+\s+(\S+)\s+[01]+\s+=\s+(-?\d+)\s*$') { continue }
    $field = $Matches[1]; $value = [int64]$Matches[2]
    if ($field -eq 'uuid_iso_iec_11578[0]') {
        $current = @{ Uuid = [System.Collections.Generic.List[byte]]::new(); Payload = [System.Collections.Generic.List[byte]]::new() }
        $records.Add($current)
    }
    if (-not $current) { continue }
    if ($field -match '^uuid_iso_iec_11578\[') { $current.Uuid.Add([byte]$value) }
    elseif ($field -match '^user_data_payload_byte\[') { $current.Payload.Add([byte]$value) }
}

$ours = @($records | Where-Object { [Linq.Enumerable]::SequenceEqual([byte[]]$_.Uuid.ToArray(), $uuid) })
$bad = 0
$status = @{}
$times = foreach ($r in $ours) {
    $p = $r.Payload
    if ($p.Count -ne 12 -or $p[3] -ne 0xff -or $p[6] -ne 0xff -or $p[9] -ne 0xff) { $bad++; continue }
    $status['0x{0:X2}' -f $p[0]]++
    [uint64]$misp = 0
    foreach ($i in 1, 2, 4, 5, 7, 8, 10, 11) { $misp = $misp * 256 + $p[$i] }
    $misp
}

# MISP time runs (TAI - UTC) - 8.000082 s = 28.999918 s ahead of POSIX time
# (AGENTS.md, "The bitstream contract").
$sorted = @($times | Sort-Object)
$utc = { param($m) [DateTimeOffset]::FromUnixTimeMilliseconds([int64](($m - 28999918) / 1000)).UtcDateTime.ToString('o') }
$steps = for ($k = 1; $k -lt $sorted.Count; $k++) { ($sorted[$k] - $sorted[$k - 1]) / 1000.0 }
$m = $steps | Measure-Object -Minimum -Maximum -Average

"video: $codec, $packets packets"
"stamps: $($ours.Count) with the ST 0604 UUID, $bad with the wrong layout; status bytes: $(($status.GetEnumerator() | ForEach-Object { "$($_.Key) x$($_.Value)" }) -join ', ')"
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
