# run.ps1's -Receive, as the sandbox's signed-in user (Windows PowerShell
# 5.1): OBS takes in a stream that FFmpeg sends it, as another OBS with
# ChronoTV would, with its clock slid back $Slide seconds (AGENTS.md, "The
# clock slide"). OBS can't take its own stream in: its slide moves its own
# stamps as far as its frames, so they'd always come as late as the stream
# takes. The stream is x264's at OBS's frame rate, stamped by
# chronotv-stamp-file on the frame grid from a moment ahead, and sent over SRT
# at the pace of its stamps, as test/check-receive.ps1 sends one. OBS's scene
# has the clock source and, under it, the receiver source, listening for it.
# With -Convert, the receiver source is a Media Source first, which the Tools
# menu's conversion makes one, and what it left is kept in convert.json.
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
    [switch] $Bypass,
    # The receiver made from a Media Source, by the Tools menu's conversion
    # (convert.rs), rather than as one.
    [switch] $Convert
)

. C:\kit\guest.ps1

# The name of the Tools menu's conversion, and its dialog's.
$conversion = 'Convert Media Sources to ChronoTV Receivers'

# Converts the Media Sources as the Tools menu's conversion does, with each
# ticked as the dialog ticks it: it opens the Tools menu through UI
# Automation, which Qt's widgets answer, by expanding it, since Qt invokes a
# menu bar's item by triggering its action, which opens nothing
# (`QAccessibleMenuItem` in Qt's `qaccessiblemenu.cpp`). It picks the item by
# keys posted to the menu's window, Down to it and Enter, so that Qt
# triggers it from its own event loop: invoked through UI Automation, the
# dialog's modal loop would run inside that call, and Qt's accessibility
# would answer nothing of the dialog until it closed. Then it presses the
# dialog's Convert button through UI Automation.
function Convert-MediaSources([IntPtr] $Main) {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    if (-not ('ChronoTV.Keys' -as [type])) {
        Add-Type -Name Keys -Namespace ChronoTV -MemberDefinition '[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);'
    }
    $A = [Windows.Automation.AutomationElement]
    $named = { param($Name) New-Object Windows.Automation.PropertyCondition ($A::NameProperty), $Name }
    $typed = { param($Type) New-Object Windows.Automation.PropertyCondition ($A::ControlTypeProperty), $Type }
    # A key's press and release, as Windows posts them (WM_KEYDOWN, WM_KEYUP).
    $press = {
        param([IntPtr] $Window, [int] $Key)
        [ChronoTV.Keys]::PostMessageW($Window, 0x100, [IntPtr] $Key, [IntPtr] 1) | Out-Null
        [ChronoTV.Keys]::PostMessageW($Window, 0x101, [IntPtr] $Key, [IntPtr] ([long] 0xC0000001)) | Out-Null
        Start-Sleep -Milliseconds 100
    }

    $tools = $A::FromHandle($Main).FindFirst('Descendants', (& $named 'Tools'))
    if (-not $tools) { throw 'OBS has no Tools menu that UI Automation sees' }
    $tools.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $sw = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 250
        $entry = $A::RootElement.FindFirst('Descendants', (New-Object Windows.Automation.AndCondition (& $typed ([Windows.Automation.ControlType]::MenuItem)), (& $named $conversion)))
    } until ($entry -or $sw.Elapsed.TotalSeconds -gt 20)
    if (-not $entry) { throw "the Tools menu has no $conversion" }
    # The menu, and its window, which the keys go to.
    $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
    $menu = $walker.GetParent($entry)
    $popup = $menu
    while ($popup -and $popup.Current.NativeWindowHandle -eq 0) { $popup = $walker.GetParent($popup) }
    if (-not $popup) { throw 'the Tools menu has no window' }
    # Down moves past separators and disabled items, onto each enabled one.
    $before = 0
    for ($item = $walker.GetFirstChild($menu); $item -and -not $item.Equals($entry); $item = $walker.GetNextSibling($item)) {
        if ($item.Current.ControlType -eq [Windows.Automation.ControlType]::MenuItem -and $item.Current.IsEnabled) { $before++ }
    }
    $window = [IntPtr] $popup.Current.NativeWindowHandle
    foreach ($step in 0..$before) { & $press $window 0x28 }
    & $press $window 0x0D
    "picked $conversion, $($before + 1) down the Tools menu"

    $dialogNamed = New-Object Windows.Automation.AndCondition (& $typed ([Windows.Automation.ControlType]::Window)), (& $named $conversion)
    $buttonNamed = New-Object Windows.Automation.AndCondition (& $typed ([Windows.Automation.ControlType]::Button)), (& $named 'Convert')
    $sw = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 500
        $button = $A::RootElement.FindFirst('Descendants', $buttonNamed)
    } until ($button -or $sw.Elapsed.TotalSeconds -gt 30)
    Save-Screen 'screen-convert'
    if (-not $button) {
        $dialog = $A::RootElement.FindFirst('Descendants', $dialogNamed)
        throw "no Convert button in a $conversion dialog ($(if ($dialog) { 'which is open' } else { 'which never opened' }))"
    }
    $button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    "converting at $((Get-Date).ToUniversalTime().ToString('o'))"
}
Start-Transcript -Path "$out\receive.txt" | Out-Null
$send = $null
try {
    # So that a release's plugin reports nothing to Sentry (setup.ps1).
    $env:DO_NOT_TRACK = '1'
    Initialize-Obs
    # The slide, in the profile OBS runs on (setup.ps1), which the plugin
    # applies as it loads (settings.rs), in whole milliseconds. OBS rewrote the
    # profile as the first run closed, so it goes in after.
    [IO.File]::AppendAllText("$env:APPDATA\obs-studio\basic\profiles\ChronoTV\basic.ini",
        "`n[ChronoTV]`nClockSlideMs=$(-1000 * $Slide)`n")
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
        $url = 'srt://127.0.0.1:9000?mode=listener'
        $placed = @{ positionX = 256; positionY = 200; scaleX = 0.6; scaleY = 0.6 }
        if ($Convert) {
            # A Media Source in its place, with a range of its own, a crop,
            # a video filter, and a second scene it's in, which the
            # conversion carries over.
            $media = @{ is_local_file = $false; input = $url; color_range = 1 }
            $item = (Send-Obs 'CreateInput' @{ sceneName = $scene; inputName = 'ChronoTV Receiver'; inputKind = 'ffmpeg_source'; inputSettings = $media }).sceneItemId
            Send-Obs 'SetSceneItemTransform' @{ sceneName = $scene; sceneItemId = $item; sceneItemTransform = $placed + @{ cropLeft = 16; cropBottom = 8 } } | Out-Null
            Send-Obs 'CreateSourceFilter' @{ sourceName = 'ChronoTV Receiver'; filterName = 'Color Correction'; filterKind = 'color_filter_v2'; filterSettings = @{} } | Out-Null
            Send-Obs 'CreateScene' @{ sceneName = 'Second' } | Out-Null
            Send-Obs 'CreateSceneItem' @{ sceneName = 'Second'; sourceName = 'ChronoTV Receiver' } | Out-Null
            Start-Sleep -Seconds 2
            Convert-MediaSources $main
            $sw = [Diagnostics.Stopwatch]::StartNew()
            do {
                Start-Sleep -Milliseconds 500
                $kind = (Send-Obs 'GetInputList').inputs | Where-Object inputName -EQ 'ChronoTV Receiver' | ForEach-Object inputKind
            } until ($kind -eq 'chronotv_receiver' -or $sw.Elapsed.TotalSeconds -gt 20)
            # What the conversion left, for analyze-receive.ps1.
            $converted = [ordered] @{
                kind = $kind
                settings = (Send-Obs 'GetInputSettings' @{ inputName = 'ChronoTV Receiver' }).inputSettings
                filters = @((Send-Obs 'GetSourceFilterList' @{ sourceName = 'ChronoTV Receiver' }).filters | ForEach-Object filterName)
                scenes = @(foreach ($name in $scene, 'Second') {
                        $found = (Send-Obs 'GetSceneItemList' @{ sceneName = $name }).sceneItems | Where-Object sourceName -EQ 'ChronoTV Receiver'
                        if ($found) { $name }
                    })
                transform = (Send-Obs 'GetSceneItemTransform' @{ sceneName = $scene; sceneItemId = (Send-Obs 'GetSceneItemId' @{ sceneName = $scene; sourceName = 'ChronoTV Receiver' }).sceneItemId }).sceneItemTransform
                media_sources = @((Send-Obs 'GetInputList' @{ inputKind = 'ffmpeg_source' }).inputs | ForEach-Object inputName)
            }
            $converted | ConvertTo-Json -Depth 6 | Set-Content "$out\convert$tag.json"
            "converted to: $kind"
        } else {
            $taken = @{ url = $url; receiving_bypass = [bool] $Bypass }
            $item = (Send-Obs 'CreateInput' @{ sceneName = $scene; inputName = 'ChronoTV Receiver'; inputKind = 'chronotv_receiver'; inputSettings = $taken }).sceneItemId
            Send-Obs 'SetSceneItemTransform' @{ sceneName = $scene; sceneItemId = $item; sceneItemTransform = $placed } | Out-Null
        }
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
        if ($Convert) {
            # OBS's media controls on the receiver, through obs-websocket,
            # which calls what the controls do (TriggerMediaInputAction), and
            # the state each leaves it in, for analyze-receive.ps1.
            $states = [ordered] @{ before = (Send-Obs 'GetMediaInputStatus' @{ inputName = 'ChronoTV Receiver' }).mediaState }
            foreach ($action in 'PAUSE', 'PLAY', 'STOP', 'PLAY', 'RESTART') {
                Send-Obs 'TriggerMediaInputAction' @{ inputName = 'ChronoTV Receiver'; mediaAction = "OBS_WEBSOCKET_MEDIA_INPUT_ACTION_$action" } | Out-Null
                Start-Sleep -Milliseconds 500
                $states["$($states.Count) $action"] = (Send-Obs 'GetMediaInputStatus' @{ inputName = 'ChronoTV Receiver' }).mediaState
            }
            $states | ConvertTo-Json | Set-Content "$out\controls$tag.json"
            "controls: $(($states.GetEnumerator() | ForEach-Object { "$($_.Key) -> $($_.Value)" }) -join ', ')"
        }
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
