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
. (Join-Path $PSScriptRoot 'read-stamps.ps1')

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

    $ours = @(Read-ChronoTVStamps $stamped $case.Codec)
    if ($ours.Count -ne $expected.Count -or $ours.Count -ne $frames) {
        Fail "$($case.Name): $($ours.Count) stamps read back, $($expected.Count) written, $frames frames"
        continue
    }

    for ($k = 0; $k -lt $ours.Count; $k++) {
        $want = $expected[$k] -split ' '
        $stamp = ConvertFrom-ChronoTVPayload $ours[$k].Payload
        if (-not $stamp) {
            Fail "$($case.Name) frame ${k}: payload $($ours[$k].Payload -join ',') isn't ST 0604's layout"
            continue
        }
        if ($stamp.Status -ne [int]$want[0] -or $stamp.Misp -ne [uint64]$want[1]) {
            Fail "$($case.Name) frame ${k}: read status $($stamp.Status) time $($stamp.Misp), wrote $($want[0]) $($want[1])"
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
