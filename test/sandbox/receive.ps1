# run.ps1's -Receive, as the sandbox's signed-in user (Windows PowerShell
# 5.1): OBS takes in a stream that FFmpeg sends it, as another OBS with
# ChronoTV would, with its clock slid back $Slide seconds (AGENTS.md, "The
# clock slide"). OBS can't take its own stream in: its slide moves its own
# stamps as far as its frames, so they'd always come as late as the stream
# takes. The stream is x264's at OBS's frame rate, stamped by
# chronotv-stamp-file on the frame grid from a moment ahead, and sent over SRT
# at the pace of its stamps, as test/check-receive.ps1 sends one. OBS's scene
# has the clock source and, under it, the receiver source, listening for it.
# Keeps pictures of the scene, and OBS's logs and FFmpeg's, in C:\out.
param(
    # How long FFmpeg sends, after its first 15 s and the slide.
    [int] $Seconds = 60,
    # How far OBS's clock is slid back, in seconds: more than the stream takes
    # to come, which FFmpeg's reading of its first seconds, before it says
    # what's in it, makes a few seconds at first (check-receive.ps1).
    [int] $Slide = 8,
    # How many times OBS starts, takes the stream in and closes, in this
    # sandbox: for what happens only now and then, such as a crash as OBS
    # closes. OBS's crash reports are all kept.
    [int] $Cycles = 1,
    # For how many seconds of each stream, after its four pictures, the scene
    # is rendered for obs-websocket again and again (GetSourceScreenshot), on
    # its thread rather than OBS's graphics thread: for what happens only now
    # and then, such as a deadlock between the two (`receiver_source.rs`).
    [int] $Stress = 0,
    # The receiver source's receiving bypass on: it shows the stream from when
    # its first frame comes, not by the frame grid.
    [switch] $Bypass
)

. C:\kit\guest.ps1
Start-Transcript -Path "$out\receive.txt" | Out-Null
$send = $null
try {
    # So that a release's plugin reports nothing to Sentry (setup.ps1).
    $env:DO_NOT_TRACK = '1'
    Initialize-Obs
    # The slide, in the plugin's settings, which it applies as it loads
    # (settings.rs), in whole milliseconds.
    $config = "$env:APPDATA\obs-studio\plugin_config\chronotv"
    New-Item -ItemType Directory -Force $config | Out-Null
    [IO.File]::WriteAllText("$config\settings.json", "{`"clock_slide_ms`": $(-1000 * $Slide)}")
    # Each cycle starts from the empty scene OBS made, as the first does: a
    # scene loaded with the sources has none selected, where the first cycle
    # has the receiver selected, which the preview draws guides around.
    $scenes = "$env:APPDATA\obs-studio\basic\scenes\Untitled.json"
    $empty = [IO.File]::ReadAllBytes($scenes)

    # At OBS's frame rate (setup.ps1), without B-frames, since stamp-file
    # stamps access units in decode order (check-receive.ps1), and long enough
    # for any cycle's sending.
    $fps = 30
    $plain = (New-TemporaryFile).FullName
    $stamped = (New-TemporaryFile).FullName
    $frames = ($Seconds + $Stress + 60) * $fps
    & C:\ffmpeg\ffmpeg.exe -hide_banner -v error -y -f lavfi -i "testsrc2=size=1280x720:rate=$fps" -frames:v $frames `
        -c:v libx264 -preset veryfast -x264-params "aud=1:bframes=0:keyint=$fps" -f h264 $plain
    if ($LASTEXITCODE -ne 0) { throw "FFmpeg couldn't encode the stream" }

    foreach ($cycle in 1..$Cycles) {
        # Each cycle's files are named for it, but for a single one.
        $tag = if ($Cycles -gt 1) { "-$cycle" } else { '' }
        if ($Cycles -gt 1) { "cycle $cycle of $Cycles at $((Get-Date).ToUniversalTime().ToString('o'))" }
        [IO.File]::WriteAllBytes($scenes, $empty)
        $obs, $main = Open-Obs
        $scene = (Send-Obs 'GetCurrentProgramScene').currentProgramSceneName
        # The clock across the top of OBS's canvas (1280 x 720, setup.ps1),
        # whose alignment 0 is its middle.
        $font = @{ font = @{ face = 'Consolas'; size = 72; style = 'Regular'; flags = 0 } }
        $item = (Send-Obs 'CreateInput' @{ sceneName = $scene; inputName = 'ChronoTV Clock'; inputKind = 'chronotv_clock'; inputSettings = $font }).sceneItemId
        Send-Obs 'SetSceneItemTransform' @{ sceneName = $scene; sceneItemId = $item; sceneItemTransform = @{ alignment = 0; positionX = 640; positionY = 90 } } | Out-Null
        # The receiver under it, at 0.6 of the stream's size, 768 x 432,
        # listening for FFmpeg's call.
        $taken = @{ url = 'srt://127.0.0.1:9000?mode=listener'; receiving_bypass = [bool] $Bypass }
        $item = (Send-Obs 'CreateInput' @{ sceneName = $scene; inputName = 'ChronoTV Receiver'; inputKind = 'chronotv_receiver'; inputSettings = $taken }).sceneItemId
        Send-Obs 'SetSceneItemTransform' @{ sceneName = $scene; sceneItemId = $item; sceneItemTransform = @{ positionX = 256; positionY = 200; scaleX = 0.6; scaleY = 0.6 } } | Out-Null
        Start-Sleep -Seconds 3

        # Stamped on the grid from a moment ahead, and sent from then on.
        $first = [DateTimeOffset]::UtcNow.AddSeconds(5)
        & C:\probe\chronotv-stamp-file.exe h264 $plain $stamped $fps 1 "grid:$($first.ToUnixTimeMilliseconds() * 1000000)" -1 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'chronotv-stamp-file failed' }
        # FFmpeg takes a moment to start, and sends its first frame as it does.
        $wait = ($first - [DateTimeOffset]::UtcNow).TotalMilliseconds - 300
        if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
        $send = Start-Process C:\ffmpeg\ffmpeg.exe -PassThru -WindowStyle Hidden -RedirectStandardError "$out\ffmpeg-send$tag.txt" `
            -ArgumentList '-hide_banner', '-v', 'error', '-re', '-f', 'h264', '-framerate', $fps, '-i', "`"$stamped`"", '-c', 'copy', '-f', 'mpegts', 'srt://127.0.0.1:9000?mode=caller'
        "sending started at $((Get-Date).ToUniversalTime().ToString('o'))"
        # Its frames show the slide after they're stamped.
        Start-Sleep -Seconds (15 + $Slide)
        Save-Screen "screen-receiving$tag"
        # Four pictures of the scene, spread over the stream.
        foreach ($shot in 1..4) {
            Start-Sleep -Seconds ([math]::Max(1, [int] ($Seconds / 4)))
            Send-Obs 'SaveSourceScreenshot' @{ sourceName = $scene; imageFormat = 'png'; imageFilePath = "$out\receive$tag-$shot.png" } | Out-Null
            "receive$tag-$shot.png at $((Get-Date).ToUniversalTime().ToString('o'))"
        }
        if ($Stress -gt 0) {
            $shots = 0
            $sw = [Diagnostics.Stopwatch]::StartNew()
            while ($sw.Elapsed.TotalSeconds -lt $Stress) {
                Send-Obs 'GetSourceScreenshot' @{ sourceName = $scene; imageFormat = 'jpg'; imageWidth = 320 } | Out-Null
                $shots++
            }
            "stress: $shots screenshots in $([int] $sw.Elapsed.TotalSeconds) s"
        }

        if (-not $send.HasExited) { $send.Kill() }
        $send = $null
        "stopped sending at $((Get-Date).ToUniversalTime().ToString('o'))"
        # Every frame sent gets its turn, the slide after it's stamped, before
        # OBS closes.
        Start-Sleep -Seconds ($Slide + 3)
        Stop-Obs $obs 'OBS' "screen-OBS-stuck$tag"
        "OBS exited at $((Get-Date).ToUniversalTime().ToString('o'))"
    }
    'receive finished'
} catch {
    "FAILED: $_"
    try { Save-Screen 'screen-failed' } catch {}
    Stop-HungObs $obs
} finally {
    if ($send -and -not $send.HasExited) { $send.Kill() }
    Save-ObsLogs
    Stop-Transcript | Out-Null
    New-Item -ItemType File -Force "$out\receive.done" | Out-Null
}
