# SPDX-License-Identifier: AGPL-3.0-or-later

# Checks the SEI the plugin writes against FFmpeg's parsers. Encodes short
# H.264 and HEVC streams with B-frames, stamps them with stamp-file, and
# compares what stamp-file wrote with what FFmpeg's trace_headers bitstream
# filter (its coded bitstream library) reads back, frame by frame. Each
# stamped stream must also decode without an error. Exits 77, which CTest
# counts as skipped, when FFmpeg isn't installed.

param(
    [Parameter(Mandatory)] [string] $StampFile,
    [Parameter(Mandatory)] [string] $WorkDir
)

$ErrorActionPreference = 'Stop'
if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) {
    Write-Host 'ffmpeg is not on PATH; skipping'
    exit 77
}
New-Item -ItemType Directory -Force $WorkDir | Out-Null

$uuids = @{
    h264 = [byte[]][char[]]'MISPmicrosectime'
    hevc = [byte[]](0xa8, 0x68, 0x7d, 0xd4, 0xd7, 0x59, 0x37, 0x58, 0xa5, 0xce, 0xf0, 0x33, 0x8b, 0x65, 0x45, 0xf1)
}

# 2026-12-03T23:59:58Z: the HEVC time codes cross midnight.
$start = (20790L * 86400 + 86398) * 1000000000
$frames = 90
$discontinuity = 30

$cases = @(
    @{ Name = 'h264-25'; Codec = 'h264'; Encoder = 'libx264'; Options = @('-x264-params', 'aud=1:bframes=3'); Num = 25; Den = 1 }
    @{ Name = 'hevc-25'; Codec = 'hevc'; Encoder = 'libx265'; Options = @('-x265-params', 'aud=1:bframes=3:log-level=error'); Num = 25; Den = 1 }
    @{ Name = 'hevc-2997'; Codec = 'hevc'; Encoder = 'libx265'; Options = @('-x265-params', 'aud=1:bframes=3:log-level=error'); Num = 30000; Den = 1001 }
)

$failures = 0
function Fail([string] $message) {
    Write-Host "FAIL $message"
    $script:failures++
}

foreach ($case in $cases) {
    $plain = Join-Path $WorkDir "$($case.Name).$($case.Codec)"
    $stamped = Join-Path $WorkDir "$($case.Name).stamped.$($case.Codec)"

    & ffmpeg -hide_banner -v error -y -f lavfi -i "testsrc2=size=320x240:rate=$($case.Num)/$($case.Den)" `
        -frames:v $frames -c:v $case.Encoder @($case.Options) -f $case.Codec $plain
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg couldn't encode $($case.Name)" }

    $expected = @(& $StampFile $case.Codec $plain $stamped $case.Num $case.Den $start $discontinuity)
    if ($LASTEXITCODE -ne 0) { throw "stamp-file failed on $($case.Name)" }

    # Every syntax element trace_headers prints ends in "<bits> = <value>".
    $records = [System.Collections.Generic.List[hashtable]]::new()
    $current = $null
    $trace = & ffmpeg -hide_banner -i $stamped -c:v copy -bsf:v trace_headers -f null - 2>&1
    foreach ($line in $trace) {
        if ("$line" -notmatch '\]\s+\d+\s+(\S+)\s+[01]+\s+=\s+(-?\d+)\s*$') { continue }
        $field = $Matches[1]
        $value = [int64]$Matches[2]
        if ($field -eq 'uuid_iso_iec_11578[0]') {
            $current = @{ Uuid = [System.Collections.Generic.List[byte]]::new(); Payload = [System.Collections.Generic.List[byte]]::new() }
            $records.Add($current)
        }
        if (-not $current) { continue }
        if ($field -match '^uuid_iso_iec_11578\[') { $current.Uuid.Add([byte]$value) }
        elseif ($field -match '^user_data_payload_byte\[') { $current.Payload.Add([byte]$value) }
        elseif ($field -match '^(counting_type|discontinuity_flag|cnt_dropped_flag|n_frames|seconds_value|minutes_value|hours_value)\[0\]$') {
            $current[$Matches[1]] = $value
        }
    }

    $ours = @($records | Where-Object { [Linq.Enumerable]::SequenceEqual([byte[]]$_.Uuid.ToArray(), [byte[]]$uuids[$case.Codec]) })
    if ($ours.Count -ne $expected.Count -or $ours.Count -ne $frames) {
        Fail "$($case.Name): $($ours.Count) stamps read back, $($expected.Count) written, $frames frames"
        continue
    }

    for ($k = 0; $k -lt $ours.Count; $k++) {
        $want = $expected[$k] -split ' '
        $p = $ours[$k].Payload
        if ($p.Count -ne 12 -or $p[3] -ne 0xff -or $p[6] -ne 0xff -or $p[9] -ne 0xff) {
            Fail "$($case.Name) frame ${k}: payload $($p -join ',') isn't ST 0604's layout"
            continue
        }
        [uint64]$misp = 0
        foreach ($i in 1, 2, 4, 5, 7, 8, 10, 11) { $misp = $misp * 256 + $p[$i] }
        if ($p[0] -ne [int]$want[0] -or $misp -ne [uint64]$want[1]) {
            Fail "$($case.Name) frame ${k}: read status $($p[0]) time $misp, wrote $($want[0]) $($want[1])"
        }
        if ($case.Codec -eq 'hevc') {
            $r = $ours[$k]
            $got = "$($r.hours_value) $($r.minutes_value) $($r.seconds_value) $($r.n_frames) $($r.counting_type) $($r.discontinuity_flag) $($r.cnt_dropped_flag)"
            if ($got -ne ($want[2..8] -join ' ')) {
                Fail "$($case.Name) frame ${k}: read time_code $got, wrote $($want[2..8] -join ' ')"
            }
        }
    }

    $errors = & ffmpeg -hide_banner -v error -i $stamped -f null - 2>&1
    if ($LASTEXITCODE -ne 0 -or $errors) { Fail "$($case.Name): decoding gave $errors" }

    $dropped = @($expected | Where-Object { ($_ -split ' ')[8] -eq '1' }).Count
    Write-Host "$($case.Name): $($ours.Count) stamps read back and matched; $dropped with cnt_dropped_flag"
}

if ($failures) { Write-Host "$failures failure(s)"; exit 1 }
Write-Host 'all FFmpeg checks passed'
