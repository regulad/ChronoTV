# run.ps1's stream, as the sandbox's signed-in user (Windows PowerShell 5.1).
# Listens for SRT with FFmpeg, starts OBS streaming to it, lets it run, stops
# the stream and closes OBS, and keeps FFmpeg's capture, OBS's logs and
# screenshots in C:\out.
param([int] $Seconds = 30)

$ErrorActionPreference = 'Stop'
$out = 'C:\out'
Start-Transcript -Path "$out\stream.txt" | Out-Null

function Save-Screen([string] $name) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object Drawing.Bitmap $b.Width, $b.Height
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size)
    $bmp.Save("$out\$name.png")
    $g.Dispose(); $bmp.Dispose()
}

# One obs-websocket 5 request, with no events subscribed.
function Invoke-Obs([string] $requestType) {
    $ct = [Threading.CancellationToken]::None
    $ws = New-Object System.Net.WebSockets.ClientWebSocket
    $ws.ConnectAsync([Uri]'ws://127.0.0.1:4455', $ct).Wait()
    $buf = New-Object byte[] 65536
    $receive = {
        $r = $ws.ReceiveAsync([ArraySegment[byte]]::new($buf), $ct).Result
        [Text.Encoding]::UTF8.GetString($buf, 0, $r.Count)
    }
    $send = {
        param([string] $s)
        $b = [Text.Encoding]::UTF8.GetBytes($s)
        $ws.SendAsync([ArraySegment[byte]]::new($b), 'Text', $true, $ct).Wait()
    }
    & $receive | Out-Null
    & $send '{"op":1,"d":{"rpcVersion":1,"eventSubscriptions":0}}'
    & $receive | Out-Null
    & $send "{`"op`":6,`"d`":{`"requestType`":`"$requestType`",`"requestId`":`"1`"}}"
    $response = & $receive
    $ws.CloseAsync('NormalClosure', '', $ct).Wait()
    $response
}

try {
    # So that a release's plugin reports nothing to Sentry (setup.ps1).
    $env:DO_NOT_TRACK = '1'
    $bin = 'C:\Program Files\obs-studio\bin\64bit'
    $common = @('--profile', 'ChronoTV', '--disable-updater', '--disable-shutdown-check')

    # First start: OBS makes its default scene collection. It acts on
    # --startstreaming only when it loads one from a file (OBSBasic::LoadData).
    $first = Start-Process "$bin\obs64.exe" -WorkingDirectory $bin -PassThru -ArgumentList $common
    $scenes = "$env:APPDATA\obs-studio\basic\scenes\Untitled.json"
    $deadline = (Get-Date).AddSeconds(90)
    while (-not (Test-Path $scenes) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
    Start-Sleep -Seconds 5
    Save-Screen 'screen-first'
    "scene collection made: $(Test-Path $scenes)"
    $first.CloseMainWindow() | Out-Null
    if (-not $first.WaitForExit(30000)) { 'first OBS did not exit; killing it'; Save-Screen 'screen-first-stuck'; $first.Kill() }

    $ff = Start-Process C:\ffmpeg\ffmpeg.exe -PassThru -WindowStyle Hidden -RedirectStandardError "$out\ffmpeg.txt" `
        -ArgumentList '-hide_banner', '-y', '-i', 'srt://127.0.0.1:9000?mode=listener', '-c', 'copy', '-f', 'mpegts', "$out\stream.ts"
    # Without its handle taken while it runs, its ExitCode stays empty.
    $null = $ff.Handle
    Start-Sleep -Seconds 2
    $obs = Start-Process "$bin\obs64.exe" -WorkingDirectory $bin -PassThru -ArgumentList ($common + '--startstreaming')
    "OBS started at $((Get-Date).ToUniversalTime().ToString('o'))"
    Start-Sleep -Seconds 15
    Save-Screen 'screen-streaming'
    Start-Sleep -Seconds $Seconds

    # Stop the stream, which the plugin logs, then close OBS.
    "StopStream: $(Invoke-Obs 'StopStream')"
    Start-Sleep -Seconds 5
    "GetStreamStatus: $(Invoke-Obs 'GetStreamStatus')"
    $obs.CloseMainWindow() | Out-Null
    if (-not $obs.WaitForExit(30000)) { 'OBS did not exit; killing it'; Save-Screen 'screen-stuck'; $obs.Kill() }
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
