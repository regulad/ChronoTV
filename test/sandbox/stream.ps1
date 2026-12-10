# run.ps1's stream, as the sandbox's signed-in user (Windows PowerShell 5.1).
# Listens for SRT with FFmpeg, starts OBS streaming to it, lets it run, stops
# the stream and closes OBS, and keeps FFmpeg's capture, OBS's logs and
# screenshots in C:\out.
param(
    [int] $Seconds = 30,
    # How many times OBS starts, streams and closes, in this sandbox, as in
    # loopback.ps1. Only the first cycle's capture is stream.ts, which
    # analyze.ps1 reads.
    [int] $Cycles = 1,
    # Puts the clock source in OBS's scene, as loopback.ps1 does, before the
    # first stream.
    [switch] $Clock
)

. C:\kit\guest.ps1
Start-Transcript -Path "$out\stream.txt" | Out-Null
try {
    # So that a release's plugin reports nothing to Sentry (setup.ps1).
    $env:DO_NOT_TRACK = '1'
    Initialize-Obs
    if ($Clock) {
        # OBS saves the scene with it as it closes.
        $obs, $main = Open-Obs
        $scene = (Send-Obs 'GetCurrentProgramScene').currentProgramSceneName
        $font = @{ font = @{ face = 'Consolas'; size = 72; style = 'Regular'; flags = 0 } }
        $item = (Send-Obs 'CreateInput' @{ sceneName = $scene; inputName = 'ChronoTV Clock'; inputKind = 'chronotv_clock'; inputSettings = $font }).sceneItemId
        Send-Obs 'SetSceneItemTransform' @{ sceneName = $scene; sceneItemId = $item; sceneItemTransform = @{ alignment = 0; positionX = 640; positionY = 90 } } | Out-Null
        Start-Sleep -Seconds 3
        Stop-Obs $obs 'OBS' 'screen-OBS-stuck-clock'
        "clock source added; OBS exited at $((Get-Date).ToUniversalTime().ToString('o'))"
    }

    foreach ($cycle in 1..$Cycles) {
        # Each cycle's files are named for it, but the first's.
        $tag = if ($cycle -gt 1) { "-$cycle" } else { '' }
        if ($Cycles -gt 1) { "cycle $cycle of $Cycles at $((Get-Date).ToUniversalTime().ToString('o'))" }
        $ff = Start-Process C:\ffmpeg\ffmpeg.exe -PassThru -WindowStyle Hidden -RedirectStandardError "$out\ffmpeg$tag.txt" `
            -ArgumentList '-hide_banner', '-y', '-i', 'srt://127.0.0.1:9000?mode=listener', '-c', 'copy', '-f', 'mpegts', "$out\stream$tag.ts"
        # Without its handle taken while it runs, its ExitCode stays empty.
        $null = $ff.Handle
        Start-Sleep -Seconds 2
        $obs = Start-Obs '--startstreaming'
        "OBS started at $((Get-Date).ToUniversalTime().ToString('o'))"
        Start-Sleep -Seconds 15
        Save-Screen "screen-streaming$tag"
        Start-Sleep -Seconds $Seconds

        # Stop the stream, which the plugin logs, then close OBS.
        "StopStream: $(Invoke-Obs 'StopStream')"
        Start-Sleep -Seconds 5
        "GetStreamStatus: $(Invoke-Obs 'GetStreamStatus')"
        Stop-Obs $obs 'OBS' "screen-OBS-stuck$tag"
        "OBS exited at $((Get-Date).ToUniversalTime().ToString('o'))"
        if (-not $ff.WaitForExit(30000)) { 'FFmpeg did not exit; killing it'; $ff.Kill() }
        "FFmpeg exit $($ff.ExitCode)"
    }
    'stream finished'
} catch {
    "FAILED: $_"
    try { Save-Screen 'screen-failed' } catch {}
    Stop-HungObs $obs
} finally {
    Save-ObsLogs
    Stop-Transcript | Out-Null
    New-Item -ItemType File -Force "$out\stream.done" | Out-Null
}
