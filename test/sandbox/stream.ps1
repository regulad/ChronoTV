# run.ps1's stream, as the sandbox's signed-in user (Windows PowerShell 5.1).
# Listens for SRT with FFmpeg, starts OBS streaming to it, lets it run, stops
# the stream and closes OBS, and keeps FFmpeg's capture, OBS's logs and
# screenshots in C:\out.
param([int] $Seconds = 30)

. C:\kit\guest.ps1
Start-Transcript -Path "$out\stream.txt" | Out-Null
try {
    # So that a release's plugin reports nothing to Sentry (setup.ps1).
    $env:DO_NOT_TRACK = '1'
    Initialize-Obs

    $ff = Start-Process C:\ffmpeg\ffmpeg.exe -PassThru -WindowStyle Hidden -RedirectStandardError "$out\ffmpeg.txt" `
        -ArgumentList '-hide_banner', '-y', '-i', 'srt://127.0.0.1:9000?mode=listener', '-c', 'copy', '-f', 'mpegts', "$out\stream.ts"
    # Without its handle taken while it runs, its ExitCode stays empty.
    $null = $ff.Handle
    Start-Sleep -Seconds 2
    $obs = Start-Obs '--startstreaming'
    "OBS started at $((Get-Date).ToUniversalTime().ToString('o'))"
    Start-Sleep -Seconds 15
    Save-Screen 'screen-streaming'
    Start-Sleep -Seconds $Seconds

    # Stop the stream, which the plugin logs, then close OBS.
    "StopStream: $(Invoke-Obs 'StopStream')"
    Start-Sleep -Seconds 5
    "GetStreamStatus: $(Invoke-Obs 'GetStreamStatus')"
    Stop-Obs $obs 'OBS'
    "OBS exited at $((Get-Date).ToUniversalTime().ToString('o'))"
    if (-not $ff.WaitForExit(30000)) { 'FFmpeg did not exit; killing it'; $ff.Kill() }
    "FFmpeg exit $($ff.ExitCode)"
    'stream finished'
} catch {
    "FAILED: $_"
    try { Save-Screen 'screen-failed' } catch {}
} finally {
    Copy-Item "$env:APPDATA\obs-studio\logs\*.txt" $out -ErrorAction SilentlyContinue
    Stop-Transcript | Out-Null
    New-Item -ItemType File -Force "$out\stream.done" | Out-Null
}
