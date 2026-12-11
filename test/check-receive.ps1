# SPDX-License-Identifier: AGPL-3.0-or-later

# Checks the receiver (crates/chronotv-receive) against a live stream, without
# OBS. Encodes a short H.264 stream, stamps it with stamp-file as if OBS
# rendered it from a moment a few seconds ahead, and has FFmpeg send it over
# SRT at its own pace from that moment on, as OBS would. The receiver's probe
# takes the call, and asks for the stream's frame a fixed number of frames
# behind the grid's, once a frame, as a compositing OBS would (AGENTS.md,
# "Receiving"). From the first frame it gets, every frame it asks for must
# come, and be the one asked for. Exits 77, which CTest counts as skipped,
# when FFmpeg isn't installed.
#
# The stream has no B-frames: stamp-file stamps access units in decode order,
# where OBS stamps each frame with its own time, so with B-frames the stamps
# wouldn't follow the pictures.

param(
    [Parameter(Mandatory)] [string] $StampFile,
    [Parameter(Mandatory)] [string] $Probe,
    # FFmpeg's DLLs, which the probe loads: obs-deps' bin.
    [Parameter(Mandatory)] [string] $FFmpegBin,
    [Parameter(Mandatory)] [string] $WorkDir,
    # How far behind the grid the probe asks, in frames. The stream's first
    # frames come late whatever it is: FFmpeg reads a few seconds of a stream
    # before it says what's in it.
    [int] $Latency = 90,
    [int] $Seconds = 20
)

$ErrorActionPreference = 'Stop'
# The FFmpeg that encodes and sends is PATH's, by its full path: the folder
# of the probe's DLLs has an ffmpeg.exe of its own.
$ffmpeg = (Get-Command ffmpeg -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (-not $ffmpeg) {
    Write-Host 'ffmpeg is not on PATH; skipping'
    exit 77
}
New-Item -ItemType Directory -Force $WorkDir | Out-Null
$plain = Join-Path $WorkDir 'live.h264'
$stamped = Join-Path $WorkDir 'live.stamped.h264'
$fps = 30
# The stream outlasts the probe, so that the probe never asks past its end:
# the probe starts $lead before the stream's first frame.
$lead = 4
$frames = ($Seconds + 6) * $fps

& $ffmpeg -hide_banner -v error -y -f lavfi -i "testsrc2=size=640x360:rate=$fps" -frames:v $frames `
    -c:v libx264 -preset veryfast -x264-params "aud=1:bframes=0:keyint=$fps" -f h264 $plain
if ($LASTEXITCODE -ne 0) { throw "ffmpeg couldn't encode the stream" }

# A port nothing listens on, which Windows picks.
$udp = [Net.Sockets.UdpClient]::new([Net.IPEndPoint]::new([Net.IPAddress]::Loopback, 0))
$port = $udp.Client.LocalEndPoint.Port
$udp.Close()

$first = [DateTimeOffset]::UtcNow.AddSeconds($lead)
$startNs = $first.ToUnixTimeMilliseconds() * 1000000
& $StampFile h264 $plain $stamped $fps 1 $startNs -1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'stamp-file failed' }

$out = Join-Path $WorkDir 'probe.txt'
# The probe alone gets its DLLs' folder ahead on PATH.
$path = $env:PATH
$env:PATH = "$FFmpegBin;$path"
try {
    # In MPEG-TS, named, as the receiver source reads a stream by default.
    $probing = Start-Process $Probe -ArgumentList '--format', 'mpegts', 'live', "srt://127.0.0.1:${port}?mode=listener", `
        $fps, 1, $Latency, $Seconds -RedirectStandardOutput $out -RedirectStandardError "$out.log" -NoNewWindow -PassThru
} finally {
    $env:PATH = $path
}
$sending = $null
try {
    # FFmpeg takes a moment to start, and sends its first frame as it does.
    $wait = ($first - [DateTimeOffset]::UtcNow).TotalMilliseconds - 300
    if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
    $sending = Start-Process $ffmpeg -ArgumentList '-hide_banner', '-v', 'error', '-re', '-f', 'h264', '-framerate', $fps, '-i', "`"$stamped`"",
        '-c', 'copy', '-f', 'mpegts', "srt://127.0.0.1:${port}?mode=caller" `
        -RedirectStandardError (Join-Path $WorkDir 'ffmpeg.log') -NoNewWindow -PassThru
    if (-not $probing.WaitForExit(($Seconds + 20) * 1000)) { throw 'the probe never finished' }
} finally {
    # The probe hangs up first, so FFmpeg is ended here, whatever it says,
    # with what it started: Scoop's ffmpeg.exe is a shim that runs the real
    # one as its child, which outlived the shim when only the shim was
    # stopped, still calling (2026-12-09).
    foreach ($process in $sending, $probing) {
        if ($process -and -not $process.HasExited) { $process.Kill($true) }
    }
}

Get-Content "$out.log", $out | Write-Host
$report = Get-Content $out -Raw
if ($probing.ExitCode -ne 0) { Write-Host "FAIL the probe exited $($probing.ExitCode)"; exit 1 }
if ($report -notmatch 'got (\d+), of which (\d+) weren''t the one\s+asked for, and missed (\d+)') {
    Write-Host 'FAIL no frame came'
    exit 1
}
$got, $wrong, $missed = [int]$Matches[1], [int]$Matches[2], [int]$Matches[3]
# The stream's first seconds come too late, and the probe leads it by $lead.
$least = ($Seconds - $lead - 8) * $fps
if ($wrong -ne 0 -or $missed -ne 0 -or $got -lt $least) {
    Write-Host "FAIL got $got frames (at least $least expected), $wrong that weren't the one asked for, missed $missed"
    exit 1
}
Write-Host "PASS every frame asked for came, from the first on: $got of them"
