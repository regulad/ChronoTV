# run.ps1's -Receive, as the sandbox's signed-in user (Windows PowerShell
# 5.1): one OBS takes its own stream in. Its scene has the clock source, and
# under it the receiver source, listening for SRT where OBS streams to. So OBS's
# picture shows the clock, in the receiver's the clock as it was $Latency
# frames before, and in that one's receiver the clock twice as long before.
# Keeps pictures of the scene, which OBS renders for them, and OBS's logs, in
# C:\out.
param(
    # How long OBS streams, after its first 15 s.
    [int] $Seconds = 60,
    # The receiver source's latency, in frames.
    [int] $Latency = 120,
    # How many times OBS starts, streams to itself and closes, in this
    # sandbox: for what happens only now and then, such as a crash as OBS
    # closes. OBS's crash reports are all kept.
    [int] $Cycles = 1,
    # For how many seconds of each stream, after its four pictures, the scene
    # is rendered for obs-websocket again and again (GetSourceScreenshot), on
    # its thread rather than OBS's graphics thread: for what happens only now
    # and then, such as a deadlock between the two (the receiver's source.rs).
    [int] $Stress = 0
)

. C:\kit\guest.ps1
Start-Transcript -Path "$out\loopback.txt" | Out-Null
try {
    # So that a release's plugin reports nothing to Sentry (setup.ps1).
    $env:DO_NOT_TRACK = '1'
    Initialize-Obs
    # Each cycle starts from the empty scene OBS made, as the first does: a
    # scene loaded with the sources has none selected, where the first cycle
    # has the receiver selected, which the preview draws guides around.
    $scenes = "$env:APPDATA\obs-studio\basic\scenes\Untitled.json"
    $empty = [IO.File]::ReadAllBytes($scenes)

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
        # The receiver under it, at 0.6 of the stream's size, 768 x 432, where
        # the stream's own clock is still read. It listens where service.json
        # has OBS stream to (setup.ps1), from now on.
        $taken = @{ url = 'srt://127.0.0.1:9000?mode=listener'; latency = $Latency }
        $item = (Send-Obs 'CreateInput' @{ sceneName = $scene; inputName = 'ChronoTV Receiver'; inputKind = 'chronotv_receiver'; inputSettings = $taken }).sceneItemId
        Send-Obs 'SetSceneItemTransform' @{ sceneName = $scene; sceneItemId = $item; sceneItemTransform = @{ positionX = 256; positionY = 200; scaleX = 0.6; scaleY = 0.6 } } | Out-Null
        Start-Sleep -Seconds 3

        Send-Obs 'StartStream' | Out-Null
        "stream started at $((Get-Date).ToUniversalTime().ToString('o'))"
        Start-Sleep -Seconds 15
        Save-Screen "screen-streaming$tag"
        # Four pictures of the scene, spread over the stream.
        foreach ($shot in 1..4) {
            Start-Sleep -Seconds ([math]::Max(1, [int] ($Seconds / 4)))
            Send-Obs 'SaveSourceScreenshot' @{ sourceName = $scene; imageFormat = 'png'; imageFilePath = "$out\loopback$tag-$shot.png" } | Out-Null
            "loopback$tag-$shot.png at $((Get-Date).ToUniversalTime().ToString('o'))"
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

        "GetStreamStatus: $(Invoke-Obs 'GetStreamStatus')"
        "StopStream: $(Invoke-Obs 'StopStream')"
        Start-Sleep -Seconds 5
        Stop-Obs $obs 'OBS' "screen-OBS-stuck$tag"
        "OBS exited at $((Get-Date).ToUniversalTime().ToString('o'))"
    }
    'loopback finished'
} catch {
    "FAILED: $_"
    try { Save-Screen 'screen-failed' } catch {}
    Stop-HungObs $obs
} finally {
    Save-ObsLogs
    Stop-Transcript | Out-Null
    New-Item -ItemType File -Force "$out\loopback.done" | Out-Null
}
