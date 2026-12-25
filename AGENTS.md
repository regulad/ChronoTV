# Agent notes for `regulad/ChronoTV`

ChronoTV is an OBS Studio plugin. It stamps every video frame that OBS
streams or records with the wall-clock time at which OBS rendered it, inside
the H.264 or HEVC bitstream. A sister project, a fork of `srtrelay`, reads those
stamps to line up streams from separate OBS machines.

## Name

- It was OpenClockInject until 0.1.3, and Parker renamed it ChronoTV
  (2026-12-08): OCI, its short form, clashed with Oracle Cloud
  Infrastructure and the Open Container Initiative, and the name had to
  outgrow clocks, as the project is to put a timestamp source in the stream
  too.
- **ChronoTV is the brand, with no short form:** CTV, CMTV and OBC each
  name something else already. Code uses `chronotv_` and `CHRONOTV_` as
  its prefix.
- **The product is `ChronoTV for OBS`** where it's named as a title: the
  MSI's product name, the README's and privacy policy's titles, the
  release's title and the winget package's name. OBS's Forum Resource and
  IP Policy (last edited 2026-07-29) forbids OBS's name as part of a
  plugin's, as in `OBS CoolPlugin`, and allows `CoolPlugin for OBS` at its
  discretion, for any plugin, not only those on its forum.
- **The winget package is `Regulad.ChronoTV`, and the MSI
  `ChronoTV-<version>-x64.msi`,** named by the brand alone, as Parker
  decided (2026-12-09).
- The MSI keeps OpenClockInject's upgrade code, so it replaces an
  installed OpenClockInject, whose folder, `plugins\openclockinject`, goes
  with it. The plugin's own Sentry database moves with its module name, to
  `plugin_config\chronotv`, and the old one is left behind.

## Scope

- **Publishing and receiving: OBS only,** as Parker decided (2026-12-09).
  Each compositing node lines the streams up itself, behind real time by
  its [clock slide](#the-clock-slide), by their stamps and
  [the frame grid](#the-frame-grid). The relay, which lined them up
  before, failed in production on two counts: the receivers that pulled its
  streams didn't start them at the same moment, and each stream came over a
  UDP socket of its own, so the jitter between them undid the alignment. The
  receiving side is the receiver source (see [Receiving](#receiving)).
  - vMix ingest synchronization is a project of its own, as Parker decided
    (2026-12-09), and it reads the same stamps, so
    [the bitstream contract](#the-bitstream-contract) is its interface too.
- **Target: OBS's SRT output.** RTMP gets the same bitstream, but isn't
  supported.
- **Codecs: H.264 and HEVC.** AV1 is out of scope: OBS's SRT output doesn't
  offer it. Its `encoded_video_codecs` is `h264;hevc`, in the native
  output that OBS builds by default (`ENABLE_NEW_MPEGTS_OUTPUT`,
  `plugins/obs-ffmpeg/obs-ffmpeg-mpegts.c`), and OBS's Settings flag any
  other encoder for it. A stream whose video encoder makes another codec,
  as over RTMP with AV1, gets a warning as it starts (see
  [The hook](#the-hook)).
- **Platforms: Windows 11 and Linux, each on x86-64 and ARM64,** as Parker
  decided (2026-12-11), widening the first scope, Windows 11 on x64 alone
  (2026-12-05):
  - **Windows 11 on x64, at the x86-64-v3 level** (see
    [Building](#building)), which the README states as a requirement: an
    x86-64 PC whose processor has AVX2; and **on ARM64, natively,** for
    OBS's Windows ARM64 build, which OBS has had since 31.1.0. OBS's x64
    build under emulation on an Arm PC stays out of scope. Each has an MSI
    of its own.
  - **Linux, on x86-64-v3 and aarch64,** with a release of its own, a
    tarball for OBS's per-user plugin folder (see [Linux](#linux)), as
    Parker decided (2026-12-11). The test publisher runs it (see
    [The test publisher](#the-test-publisher)).
  - **Windows on x64 comes first,** over Linux and over ARM64, as Parker
    decided (2026-12-12), and the README says so, "at this time." The
    release test runs only on Windows on x64, and the clock check and
    diagnostics are Windows' alone.
  - The template's macOS build files stay, so the template can still be
    updated from upstream, but nothing is built or tested there.
- **Minimum OBS: 33.0.0,** as Parker decided (2026-12-09): the first that
  loads a plugin from where the MSI puts it, the DLL in the plugin's own
  folder, beside `data`, in `C:\ProgramData\obs-studio\plugins\<name>`
  (`PluginManager::loadPlugins` in OBS's
  `frontend/plugin-manager/PluginModuleLoader_Windows.cpp`, from
  `11a8445aa4`). One build serves every OBS from there on, as Parker decided
  for the first minimum (2026-12-05):
  - OBS 31 and 32 load a plugin's DLL only from `bin\64bit` under that
    folder, where 0.2.0 and earlier put it. From 33.0, OBS loads a plugin
    there after the others
    (`PluginManager::loadLegacyPlugins`), flags it as legacy, and says it
    will load one "until at least OBS Studio 34.0," due around August 2027
    (`obsproject.com/kb/legacy-plugin-locations` and
    `/kb/legacy-plugin-developer-info`, both dated 2026-09-21).
  - An upgrade from 0.2.0 or earlier leaves nothing in `bin\64bit`: the
    plugin's component has a new GUID with its new place, so Windows
    Installer removes the old one's file and folders with the version that
    installed them.
  - The build pins 33.0.0 so that nothing newer creeps in. libobs refuses a
    plugin built against a newer major or minor version than its own, never
    an older one (`obs_open_module` in `libobs/obs-module.c`, since 32.0.0's
    `505b76e8a7`). It always pins a major's first release, X.0.0, whose
    major begins ChronoTV's version (see [Versioning](#versioning)).
  - What the plugin shares with OBS by layout was unchanged from 31.0.0
    through 33.0.3: `struct encoder_packet` and `encoder_packet_time`
    (`libobs/obs-encoder.h`), and the frontend events' numbers, since new
    events are appended (`420f9e5490`).
  - Before a release, it's loaded and stamps a stream in OBS 33.0.0 and in
    the newest OBS: `test/sandbox/run.ps1` installs the MSI in a fresh
    Windows Sandbox for each, streams over SRT, and reads every stamp back.
    With `-From`, it installs an older release's MSI first, and fails
    unless the upgrade leaves the plugin in its folder and no `bin` there.

## The bitstream contract

The contract with the relay is what the plugin writes, so a change to it is
a breaking change (see [Versioning](#versioning)).

- **Authoritative: MISB ST 0604's Precision Time Stamp,** in a
  `user_data_unregistered` SEI message (`payloadType` 5), on every video
  frame.
  - H.264 UUID: the ASCII bytes `MISPmicrosectime`.
  - HEVC UUID: `a8687dd4-d759-3758-a5ce-f0338b6545f1` (the microseconds
    variant; ST 0604 also defines a nanoseconds one, which we don't emit).
  - Payload, 12 bytes: a status byte, then MISP time in microseconds,
    64-bit big-endian, with a `0xFF` byte after every two bytes to prevent
    start-code emulation.
  - MISP time is TAI - 8.000082 s: SI microseconds since 1970-01-01, without
    leap seconds (ST 0603.5, section 6, as `misb-rs` cites it). It runs
    (TAI - UTC) - 8.000082 s ahead of POSIX time: 28.999918 s since
    2017-01-01, when TAI - UTC became 37 s. ST 0604.3 cites ST 0603.2,
    whose time reference was UTC, which is why some writers, `strand-braid`
    among them, put POSIX time here. The current ST 0603 replaced it, and
    the relay follows the current one.
  - The status byte is ST 0603's Precision Time Stamp Status:
    - Bit 7, lock: set, for "lock unknown." The plugin doesn't query
      whether Windows' clock is synchronized, and Parker kept it so
      (2026-12-07): no reading it can take says whether the clock is
      right at a given frame. Windows Time reported steering while it
      slewed out a 214 ms error after a boot, and not steering 27 s after
      it had stepped the clock right (an operator's PC, 2026-12-07). Parker
      takes lock to mean a pulse-per-second (PPS) lock to a reference.
    - Bit 6, discontinuity: set on the first frame after re-pairing (see
      [What the time means](#what-the-time-means)) moves the clock offset
      by more than 1 ms, and clear otherwise.
    - Bit 5, reverse: set with bit 6 when the offset moved backward.
    - Bits 4-0: reserved, set to 1.

    So `0x9F` normally, `0xDF` after a forward step and `0xFF` after a
    backward one. 1 ms is above the jitter of re-pairing and NTP's slewing,
    and below the 50 ms at which the relay corrects a stream. The relay
    reads only bit 6.
  - The UUIDs and layout are taken from GStreamer's parser,
    `gst_video_sei_user_data_unregistered_parse_precision_time_stamp` in
    `gst-libs/gst/video/video-sei.c` (with the UUIDs in `video-sei.h`), and
    from ST 0604.3's text (Table 2), extracted from its PDF, and agree with
    ST 0604.4's requirement 0604.4-12, as a search result quoted it.
  - The SEI doesn't depend on the SPS, so no SPS or VUI flag needs to be
    set. (H.264's own timecode, in the `pic_timing` SEI, would need
    `pic_struct_present_flag` set in the SPS, which a plugin can't change
    after the encoder.)
- **Secondary, HEVC only: the `time_code` SEI** (`payloadType` 136, H.265
  D.2.27), for tools that display timecode. It carries the same instant as
  a UTC time of day, derived from UTC, not from the MISP value. It's a label
  for people, frame-quantized and without a date; the relay syncs on
  ST 0604.

### What the time means

- The stamp is the frame's `cts`: when OBS composited the frame, read on
  `os_gettime_ns()`. It isn't when a camera captured it; each source's
  capture latency is invisible to the plugin.
- `os_gettime_ns()` is a monotonic clock (`QueryPerformanceCounter` on
  Windows, `CLOCK_MONOTONIC` elsewhere). The plugin converts it to UTC with
  its own pairing of `os_gettime_ns()` and
  `GetSystemTimePreciseAsFileTime()` (`clock.rs` in `chronotv-obs`),
  taken again for every frame, so a step of the system clock reaches the
  next frame's stamp and its status byte. libobs's `os_nstime_to_timespec()` takes its reading
  once per process (`libobs/util/platform.c`, `init_timespec_offset`), so
  it drifts from a disciplined system clock as the process runs, and isn't
  used.
- From UTC, the plugin gets MISP time by adding (TAI - UTC) - 8.000082 s.
  TAI - UTC is a constant in the plugin: 37 s, from IERS Bulletin C 72
  (2026-07-06), which announced no leap second for the end of 2026. A new
  leap second needs a release. Until then the stamps are 1 s off, which the
  relay's +/-10 s clock check tolerates, and alignment between streams
  isn't affected.
- How close two machines agree is set by how well each one's clock is
  synchronized (NTP, PTP), which the plugin checks but doesn't do (below).
- The time is the system clock's plus the clock slide, where one is set
  (below).

### The clock slide

- **ChronoTV's time can run behind the system clock,** by up to an hour,
  as Parker asked (2026-12-10): `Clock slide`, in the dialog that OBS's
  Tools menu opens, `ChronoTV Settings` (`settings.rs` in the plugin's
  crate, `src/settings-dialog.cpp`). It's for an OBS that takes streams in.
  Slid back by how late they arrive, its own frames fall where theirs were
  stamped, so the streams show in step with its own genlock (see
  [Receiving](#receiving)).
  - The limit is an hour, as Parker set it, so that nobody slides it
    absurdly far.
  - A stream slid back more than 10 s is outside the relay's +/-10 s clock
    check (see [What the time means](#what-the-time-means)).
- **It's added to the system clock before anything is dated,** in the
  pairing of clocks (`offset()` in `clock.rs`, `SLIDE_MIN_NS` and
  `SLIDE_MAX_NS` there), which everything ChronoTV dates goes by: the
  stamps, the frame grid that the disciplined clock steers to, the clock
  source, the status bar's time and the receiver source. So an OBS slid back
  stamps its outputs with the slid time, and renders on the grid as the slid
  time counts it.
- **It delays only what the receiver sources take in.** OBS's other inputs,
  a camera, a capture card or a microphone among them, show what they
  capture as it happens, so mixed with streams under a slide, they're out of
  step with them by as much as the slide. The README warns of it, as Parker
  asked.
- A change takes effect at the next frame. The stamp after it has its
  discontinuity bit set, and its reverse bit where the clock slid back (see
  [The bitstream contract](#the-bitstream-contract)), and the disciplined
  clock steers OBS's frames to where the grid moved, at up to 500 ppm,
  unless the change is a whole number of frames.
- The status bar's time shows it after its `Z`, as Parker asked:
  `2026-12-10 05:04:48.942Z-10s` (`slide_suffix()` in
  `crates/chronotv-clock-format`). The time before it is this computer's
  own, the slide not taken off, as Parker asked, so that it reads as that
  time less the slide, the time ChronoTV dates the frame with. The clock
  source shows the slid time without it.
- **Each OBS profile keeps its own,** as Parker decided: to the
  millisecond, in the profile's `basic.ini`, as `[ChronoTV]`'s
  `ClockSlideMs`, through `obs_frontend_get_profile_config()`. It's applied
  as the plugin loads, from the profile OBS activated before it loaded any
  module (`OBSBasic::OBSInit` in OBS 33.0.0). It's applied again at
  `OBS_FRONTEND_EVENT_PROFILE_CHANGED`, which OBS sends once the new
  profile's settings are in (`OBSBasic::ActivateProfile`): on a switch, and
  as a profile is created, duplicated or deleted. A duplicated profile keeps
  its slide, and a new one starts at 0.
  - **A switch applies the new slide at once, whatever the outputs are
    doing,** as Parker decided, and the stamp after it marks it, as for any
    change (above). OBS's Profile menu is grayed out while an output is
    active, but `obs_frontend_set_current_profile()` switches all the same,
    as `obs-websocket`'s `SetCurrentProfile` does.
  - OBS's frontend API lets a plugin add nothing to OBS's own Settings, only
    to its Tools menu (`obs_frontend_add_tools_menu_item`), and docks, so the
    slide is set in ChronoTV's own dialog.
  - **ChronoTV 33.2026.12.13_1 and earlier kept it in `settings.json`,** in
    the plugin's folder of OBS's settings (`plugin_config\chronotv`), for
    every profile alike. As the plugin loads, a slide found there moves into
    the active profile and its key leaves the file, as Parker decided, along
    with the backup libobs kept of it (`settings.json.bak`), which still
    holds it. Once OBS has loaded, a warning says where it went, and that
    other profiles start at 0 (`Settings.Moved`). A slide of 0 leaves the
    file with no warning. Where the profile can't be saved, the slide stays
    in the file, and moves at the next load.
- Each output's transaction carries it, `clock.slide_ms` (see
  [Diagnostics](#diagnostics)), so that stamps meant to be behind aren't
  taken for a clock that far off.

### Keeping the clock accurate

- A stamp is only as good as the clock it's read from, and Windows as it
  ships doesn't keep that clock disciplined. Outside a domain, `w32time`
  starts on a trigger, syncs and stops again, and polls once a week
  (`SpecialPollInterval` 604800 s; Microsoft Learn, "W32Time: Sync:
  `SpecialPollInterval` may be ignored on workgroup computers").
- The check (`crates/chronotv-timesync`) passes a computer when something
  steers its clock now, and, if that's `w32time`, the service starts with
  Windows, has no start triggers, and polls at least every 1024 s
  (`MAX_POLL_S`). A clock that another time client steers, with `w32time`
  stopped, passes: that client's settings aren't ours to judge.
  - "Steers" is `GetSystemTimeAdjustmentPrecise()` reporting time
    adjustment enabled. `kernel32.dll` doesn't export it: both DLLs import it
    from the API set `api-ms-win-core-sysinfo-l1-2-4`, as `windows-sys`
    declares it (`dumpbin /imports`, 2026-12-09). Linking `mincore.lib`,
    which the Windows SDK has for it, would bind every other `kernel32`
    import through API sets too.
  - Group Policy's values (`HKLM\SOFTWARE\Policies\Microsoft\W32Time`)
    take precedence over the service's own, value by value.
  - Parker's machine, on regulad/dotfiles' settings, passes: steered,
    automatic without triggers, polling every 900 s (2026-12-04).
  - A fresh Windows Sandbox on Windows 11 build 26300 fails all four:
    nothing steers, and `w32time` is stopped, starts on demand, has two
    start triggers, and polls every 16384 s, not the 604800 that Microsoft
    Learn gives (2026-12-04). The probe's readings matched `sc`, `reg` and
    `w32tm` there. Its Smart App Control blocked the unsigned probe until
    it was turned off in the sandbox.
  - Three of Windows Time's performance counters (Microsoft Learn, "Time
    accuracy improvements for Windows Server 2016," Monitoring) aren't part
    of the check. `NTP Client Time Source Count`, and how far off Windows
    Time reckons the clock is (`Computed Time Offset`, in microseconds, 0
    until it first syncs), go to the logs and the diagnostics. How long its
    last request to its server took to be answered (`NTP Roundtrip Delay`,
    in microseconds) goes to the logs and the status bar (see
    [The status bar](#the-status-bar)), but not the diagnostics.
    Microsoft Learn says the first counts the servers that respond, but
    in Windows Sandbox, with NTP blocked, it read 1, and after a restart
    on a working network, 0 until the clock was steered (2026-12-06).
    Neither of the first two tells a Windows Time that started a minute ago
    from one that can't reach its server, so the plugin's warning doesn't
    go by them (below). Windows Time publishes them only while it runs. PDH
    reads them by their English names, without elevation; adding the first
    counter in a process takes 200 to 500 ms, so the plugin checks on a
    thread of its own (`timesync_warning.rs`), which it waits for as it
    unloads, and the status bar keeps its counters open.
<!-- LTeX: rules-=EN_UNPAIRED_QUOTES rules-=EN_COMPOUNDS_TIME_SERVER -->
- Fixing it takes administrator rights, which only the installer has, so
  it's the installer's job, behind a checkbox. It applies Microsoft's
  profile from "Configuring systems for high accuracy" (`MinPollInterval`
  and `MaxPollInterval` 6, `SpecialPollInterval` 64, `UpdateInterval` 100,
  `FrequencyCorrectRate` 2, `UtilizeSslTimeData` 0, the service
  Automatic), `MaxAllowedPhaseOffset` 1 from Microsoft's guidance for
  1-second accuracy, and Cloudflare's time server where it may (below),
  and, as regulad/dotfiles does, removes the service's start triggers and
  restarts it on failure, so that it stays running. On a computer that
  already passes the check, it changes nothing, so that settings someone
  chose, such as regulad/dotfiles', stay as they are.
  <!-- LTeX: rules#=EN_UNPAIRED_QUOTES rules#=EN_COMPOUNDS_TIME_SERVER -->
- The checkbox is `Keep this computer's clock accurate` (`FIXCLOCK`), on
  the installer's Clock page and under Repair (`installer/src/ui.rs`), as
  Parker laid them out. It's ticked by default, and a silent installation
  takes the default too; `FIXCLOCK=""` opts out. Where setup changes
  nothing, it's grayed out, as Parker decided (2026-12-05): where Group
  Policy manages Windows Time, and the page says so, and on a computer that
  passes the check, where an italic note says its settings are sufficient.
  Grayed out, it shows whether the clock is kept accurate: ticked where the
  clock passes, as Parker asked (2026-12-06), so `ApplyClock` runs and
  changes nothing, and unticked where Group Policy keeps it from passing.
  Unticked on a computer that fails the check, the page shows a bold
  warning that Windows' defaults are too loose.
- `crates/chronotv-msi-ca` does the work: `CheckClock` before the pages, then
  `ApplyClock`, `ApplyServer` and `ResetClock` deferred, as SYSTEM, last before
  `InstallFinalize`. None fails the installation. `ApplyClock` restarts Windows
  Time after changing its settings, since Windows Time schedules its next
  sync by the settings it had: a running service sent
  `w32tm /config /update` instead kept a sync 16384 s ahead, and the clock
  still failed the check 270 s later. Restarted, it passed within 90 s
  (Windows Sandbox, 2026-12-04). `w32tm /resync` is refused from Windows
  Installer's custom-action server: `Access is denied` (0x80070005).
  - **Where Windows Time isn't registered as a service, `ApplyClock`
    registers it first,** `w32tm /register`, as Parker asked: a computer
    whose Windows Time was unregistered (`w32tm /unregister`, which removes
    its settings from the registry too) failed to open the service, error
    1060 (`ERROR_SERVICE_DOES_NOT_EXIST`), and its clock stayed
    undisciplined (`CHRONOTV-INSTALLER-2`, ChronoTV 33.2026.12.13_1).
    Registering gives it Windows' default settings, which `ApplyClock` then
    reads again and judges as it would any. Its transaction's `changed` says
    `registered and applied`. `ResetClock` registers it too, without
    unregistering a service that isn't there.
  - In Windows Sandbox, Windows Time also takes the host's time through
    Hyper-V (`VM IC Time Synchronization Provider`), which steered the
    clock 20 s after a restart, even with NTP blocked (2026-12-06). With
    that provider off (`TimeProviders\VMICTimeProvider`'s `Enabled` 0),
    NTP alone steered it about 90 s after a restart, at Windows Time's
    second answer from `time.windows.com`, and never while NTP was
    blocked. The release test leaves the provider on, so its clock passing
    doesn't exercise NTP.
<!-- LTeX: rules-=EN_COMPOUNDS_TIME_SERVER -->
- `ApplyClock` points Windows Time at Cloudflare's server,
  `time.cloudflare.com,0x9` (`SERVER` in the check's `peers.rs`), as Parker
  decided (2026-12-08), where Windows Time takes the time from `NtpServer`
  alone (`Type` `NTP`) and `NtpServer` names only public services, or nothing
  (`server_replaceable()`). An organization's server stays,
  alone or among public ones, as Group Policy's settings do, and so do the
  domain hierarchy (`NT5DS`, `AllSync`) and `Type`. The Clock page says so.
  - Public servers agree: on 2026-12-04, `time.windows.com` and four NTP
    Pool servers were all within 5 ms of `time.nist.gov`, far inside the
    relay's 50 ms. Cloudflare's is chosen for its round trip, since an offset
    can be off by half of it, which the status bar shows (see
    [The status bar](#the-status-bar)): on eduroam (`w32tm /stripchart`,
    2026-12-08), Cloudflare's anycast answered in a steady 17 ms,
    `time.windows.com` in 38 to 55 ms, and the pool's servers in 36 to
    145 ms.
  - Cloudflare's Time Services docs set no terms for software that ships it
    (read 2026-12-08), and "Cloudflare does not implement leap smearing,"
    which would put MISP time off around a leap second. The NTP Pool is
    ruled out for that: it forbids its default zone in distributed software
    (its vendor page: "You must absolutely not use the default pool.ntp.org
    zone names").
  - `0x9` are the flags of Windows' own default, `time.windows.com,0x9`: a
    client (`0x8`) polled every `SpecialPollInterval` (`0x1`), which
    `ApplyClock` sets to 64 s.
  - 0.1.3 and earlier left `NtpServer` alone, so an upgrade from one passes
    the check already, and `ApplyClock` changes nothing there. So the Clock
    page offers
    Cloudflare's server, as Parker asked (2026-12-08), with a second
    checkbox, `Use Cloudflare's time server` (`USECLOUDFLARE`), ticked by
    default. It shows wherever the clock passes, Windows Time keeps it,
    Group Policy doesn't set it, and `NtpServer` is replaceable but isn't
    Cloudflare's alone (`server_offered()`, by which `CheckClock` sets
    `CLOUDFLAREOFFER`). `ApplyServer`, after `ApplyClock`, sets it
    and restarts Windows Time, at install or upgrade (`NOT Installed`), not
    at repair, whose page doesn't offer it. It checks the offer again for
    itself, so a silent installation, which never runs `CheckClock`, takes
    the default too, as it does `FIXCLOCK`'s; `USECLOUDFLARE=""` opts out.
- The plugin names where the time comes from, so that a computer
  on an organization's time server shows up as one when troubleshooting
  (`sources()`).
  <!-- LTeX: rules#=EN_COMPOUNDS_TIME_SERVER -->
  Parker named the public services that count:
  - Microsoft, `time.windows.com`, Windows' default;
  - Cloudflare, `time.cloudflare.com`;
  - the NTP Pool, `pool.ntp.org` and every zone under it (its use and
    vendor pages);
  - NIST, `time.nist.gov` and the `time-` servers its list gives
    (`tf.nist.gov/tf-cgi/servers.cgi`, 2026-12-04), not the rest of
    `nist.gov`: `ut1-wwv.nist.gov` serves UT1, not UTC, and the `ntp-`
    servers answer only clients that hold a key.

  Anything else is `other`, and the domain hierarchy (`Type` `NT5DS`, or
  `AllSync`) is `domain`. Names are matched, not addresses, since each
  service asks to be reached by name. The source is read from `Type` and
  `NtpServer` as configured: no documented API reports the peer `w32time`
  is using, and Microsoft Learn names only `w32tm /query /source`. When
  another client steers with `w32time` stopped, the source is
  `third-party`, and not judged.
- The OBS log shows `NtpServer` as it is. Diagnostics get it through
  `ntp_server_redacted()`, as Parker decided: a public service's peer by
  name, and `other` in place of anything else, so that an organization's
  server names and addresses stay on its computers. The public names are
  rebuilt from what matched, lowercase and with their flags reformatted,
  never copied, and names are compared as ASCII, whatever the locale
  (`eq_ignore_ascii_case`).
- Uninstalling leaves the settings in place, unless the remove path's
  `Reset time settings (not recommended)` is checked. That runs Windows'
  own reset instead: `w32tm /unregister`, then `w32tm /register`.
<!-- LTeX: rules-=EN_COMPOUNDS_TIME_SERVER -->
- The plugin only reads. When OBS has loaded
  (`OBS_FRONTEND_EVENT_FINISHED_LOADING`), it logs the state, and if the
  check fails it shows a dialog over OBS's window that says what the
  computer needs (`advice()`, and `timesync_warning.rs` in the plugin's
  crate), as Parker asked (2026-12-06):
  - Windows Time's settings: the installer's Repair, or IT where Group
    Policy sets them;
  - Windows Time runs with the right settings, but hasn't synced yet: the
    network, since the check waits for it first, as Parker decided
    (2026-12-07). It looks again every 10 s, for up to 3 minutes after OBS
    has loaded, and warns only if it's still the case, so that an OBS
    started with Windows, or just after the installer, doesn't warn: an
    operator's OBS warned after checking 19 s and 39 s after Windows Time
    started. Windows Time steered the clock about 90 s after a restart on a
    working network (Windows Sandbox, NTP only, 2026-12-06), and 19 s
    after it started with Windows on that operator's PC (2026-12-07). If it
    can't look its time server up, it tries again 15 minutes later, then
    doubles the wait (`ResolvePeerBackoffMinutes`; Microsoft Learn's
    article on `w32tm /resync`'s "no time data was available," event
    134), unless the network changes first. On that PC, event 134 at boot
    was followed in the same second by a rediscovery for a network change
    (event 266, reason code 2) and by time data. `ApplyClock` leaves that
    wait at its default, as Parker decided (2026-12-07). A network that
    blocks NTP keeps it from ever syncing.

  The advice differs by cause, since Repair can't help a computer whose
  settings are already right. It logs the source too, as a warning
  unless it's only the public services, but shows no dialog for it: an
  organization's server isn't a problem in itself. It reads the clock
  again as each stream starts (`OBS_FRONTEND_EVENT_STREAMING_STARTING`),
  for the log and the diagnostics, without a dialog, as Parker decided
  (2026-12-07). While the check waits for Windows Time, its thread waits
  for its next task no longer than those 10 s, so a stream's reading never
  waits more than a moment behind it.
<!-- LTeX: rules#=EN_COMPOUNDS_TIME_SERVER -->

### The status bar

<!-- LTeX: rules-=EN_COMPOUNDS_TIME_SERVER -->
- **The plugin shows three labels in OBS's status bar, right after the
  FPS,** in this order (`chronotv_status_bar_item` in `src/status-bar.h`):
  the frame's place on [the frame grid](#the-frame-grid) and the frame's
  time, both as Parker asked (2026-12-09), then the clock, as he asked first
  (2026-12-08). A fourth, `RECEIVING BYPASS`, shows after them, in bold
  purple, as Parker asked, while any receiver source has its receiving
  bypass on (see [Receiving](#receiving)), and hides again when none does
  (`frame_status.rs`, which reads it with each frame). Purple has no class
  or palette role in OBS's themes, so it's Yami's `--purple1`, `#997FDC`
  (`level_style()` in `src/status-bar.cpp`).
  - The frame's place is how far the frame OBS renders falls from its
    alignment point, in milliseconds to two places, as Parker asked: `+`
    after it and `-` before, and `+/-0.00ms`, with a plus-minus sign for the
    `+/-`, within 5 us either way (`phase_figure()` in `grid.rs`). It's
    there to watch the disciplined clock, and to steer by when genlock
    comes.
  - **It's green on the grid, within one line of the video's active pixels,
    and red off it,** as Parker asked (2026-12-09): how long the output's
    width takes at the pixel clock that VESA's Generalized Timing Formula
    (GTF) gives its raster at its frame rate, with GTF's blanking
    (`line_ns()` in `chronotv-obs`, `gtf.rs` in `crates/chronotv-core`).
    That's 11.122 us at 3840x1080 and 59.94 fps, Parker's figure, and
    11.111 us at 1920x1080 and 60. Its tooltip gives the line's length.
    The log calls the disciplined clock locked by the same line, and the lock
    lost past two (see [The frame grid](#the-frame-grid)).
  - The line is the output's, `obs_video_info`'s `output_width` and
    `output_height`, which the stream and the recording are encoded at, not
    the canvas's. GTF's steps are the spreadsheet's, `GTF_V1R1.xls`, checked
    against the X server's `gtf` tool (`vert_refresh()` in
    `hw/xfree86/utils/gtf/gtf.c`); the crates looked at for it are in
    `gtf.rs`'s docs. The servo doesn't stop at the line: it steers on toward
    zero, since a band it left alone would leave the frames wandering within
    it.
  - The frame's time is in UTC, in the clock source's default format (see
    [The clock source](#the-clock-source)), in the theme's own text color,
    never a level's, as Parker asked. The clock slide follows its `Z` where
    there's one, and the time before it is this computer's own (see
    [The clock slide](#the-clock-slide)).
  - Both are read for every frame, by a tick callback (`frame_status.rs`),
    from the frame's `cts` through the pairing of clocks the stamps use, as
    the clock source reads its time. The UI thread shows the latest frame's:
    one task for it is queued at a time, so a busy UI thread skips frames
    rather than fall behind.
- The clock's label shows how far Windows Time reckons the clock is off
  (`Computed Time Offset`), plus or minus half of its last round trip to its
  time server (`NTP Roundtrip Delay`). It reads `1234.0us +/- 8.2ms`, with a
  `μ` for the `u` and a plus-minus sign for the `+/-` (`figures()` in the
  check's `status_bar.rs`). The offset is in microseconds, and half the
  round trip in milliseconds, the unit a round trip is measured in, as
  `ping` gives it, as Parker asked (2026-12-08). Half the round trip is as far as an uneven network path can
  throw the offset off: variation in the delay "can cause
  noise as large as one half of the round trip time" (Microsoft Learn,
  "Time accuracy improvements for Windows Server 2016," Network
  considerations). No name goes before the figures, by Parker's format;
  their tooltip (`ClockStatus.Tooltip`) says what they are.
- Its color is the reading's level (`level()`), against a frame of the video
  OBS renders, whose frame rate is read with each reading, as Parker agreed
  (2026-12-08):
  - green, when the offset plus half the round trip is under half a frame,
    so that two computers in the green agree within a frame;
  - yellow, under a frame;
  - red, a frame or more, or when the clock fails the check;
  - blue, where there's nothing wrong and nothing to measure: Windows Time
    is set up and hasn't synced yet, or another time client keeps the clock,
    as Parker asked (2026-12-08);
  - gray, where a figure or the frame rate is unknown.

  The colors are the theme's classes that OBS's own stats window colors its
  figures with (`text-success`, `text-warning`, `text-danger` and
  `text-muted`, in `UI/window-basic-stats.cpp`), so they follow the theme.
  The theme has no blue class, so blue is the label's own style sheet,
  `color: palette(link)`: the theme's link color, which OBS sets in Qt's
  palette from the theme's `palette_` variables (`PreparePalette` in
  `UI/obs-app-theming.cpp`), Yami's `blue2`.
- The figures show only for a clock that passes the check, since Windows
  Time's offset reads 0 until it first syncs. In their place:
  - `PENDING`, blue, while Windows Time is set up and waits for its first
    sync, and `Clock not disciplined`, red, for a clock that fails the check
    otherwise, each with the check's own warning as its tooltip;
  - `AUX. CLOCK`, blue, where another time client keeps the clock, with
    Windows Time stopped, which then publishes no figures;
  - `Clock offset unknown`, gray, where the figures can't be read otherwise.

  `PENDING` and `AUX. CLOCK` are Parker's words (2026-12-08). The words are
  in `data/locale/en-US.ini`.
- The level is the worst case, so internet NTP easily reads red at 60 fps,
  where a settled clock is green only with a round trip under a frame,
  16.7 ms: from Parker's machine, `pool.ntp.org`'s was 41.7 ms, and
  `time.cloudflare.com`'s 16.5 ms (2026-12-08). Microsoft Learn calls a
  round trip over 10 ms a network latency problem, which a closer time
  source fixes (the same table).
- `clock_status.rs`, in the plugin's crate, reads the clock every second
  (`PERIOD`), on a thread of its own rather than the check's, which waits on
  Windows Time for up to 10 s at a time while OBS starts. It keeps Windows
  Time's counters open between readings (`Counters::open()`), and opens them
  again whenever Windows Time has stopped or has none to give: a reading
  took 1.09 ms with them open, against 343 ms for one that opens them (the
  C's probe, Parker's machine, 2026-12-08). Each reading goes to OBS's UI
  thread through `obs_queue_task(OBS_TASK_UI)`.
- `src/status-bar.cpp`, the plugin's only C++, puts the labels in the
  status bar, a `QLabel` each, for `clock_status.rs` and `frame_status.rs`,
  which call it through the declarations `bindgen` reads from
  `src/status-bar.h`. OBS's frontend API has nothing
  for the status bar, so it goes through Qt's own API on OBS's main window,
  which `obs_frontend_get_main_window()` returns. OBS's own status widget, a
  `StatusBarWidget`, holds each of its labels in a `QFrame`, the FPS's last
  (`UI/forms/StatusBarWidget.ui`, OBS 31.0.0, unchanged in 33.0.3), which
  the theme draws with a separator and padding (`StatusBarWidget > QFrame`
  in `Yami.obt`). So each label goes in a frame of its own at the end of
  that widget's layout, and the theme draws it as OBS's own (2026-12-08),
  its digits in line with the FPS's. `addPermanentWidget()` would put it
  after the widget, with neither: it touches a maximized window's right
  edge, and sits 3 px above the FPS (OBS 33.0.3). An OBS laid out otherwise
  still gets them that way. Each grows to fit its text but never shrinks, so
  the status bar doesn't shift as the digits change, as OBS keeps its FPS.
- They start when OBS has loaded, and stop at `OBS_FRONTEND_EVENT_EXIT`,
  which OBS sends from its main window's `closeEvent`, while the window is
  still there: the tick callback is removed, the clock's thread joined, and
  the labels deleted. Unloading stops them again, which does nothing by
  then. Each label is held by a `QPointer`, so a reading queued before the
  stop finds no label, and does nothing.
- The plugin is built against Qt 6.11.1, the `qt6` download that
  `buildspec.json` pins, which is the one OBS 33.0.0 pins for itself, and
  runs on the Qt that OBS loads. Qt's minor releases keep binary
  compatibility with earlier ones in their major version, so a later OBS's
  Qt runs it too.
<!-- LTeX: rules#=EN_COMPOUNDS_TIME_SERVER -->

## The frame grid

- **SMPTE ST 2059-1:2021 says when frames occur,** on every node: it's the
  project's standard for that, as Parker decided (2026-12-09). It's
  "Generation and Alignment of Interface Signals to the SMPTE Epoch," read
  from `pub.smpte.org` (2026-12-09).
  - The SMPTE Epoch is 1970-01-01T00:00:00 TAI, the PTP epoch (section 6.1).
  - A signal's alignment points fall at `n x period` from the epoch, and the
    next one after time `t` at `(floor(t / period) + 1) x period`
    (section 6.2, and Annex A).
  - A video signal's period is exactly `1 / R`: 1001/60000 s at 59.94
    (section 7). Its alignment point is the start of vertical sync. OBS has
    no such signal; the plugin's counterpart is the frame's `cts`, the
    instant its stamp carries.
- **Frame `n` is the one at `n x fps_den / fps_num` seconds of PTP time,**
  which is UTC + (TAI - UTC), or MISP time + 8.000082 s
  (`TAI_MINUS_MISP_US`). `grid.rs`, in `crates/chronotv-core`, counts by it.
  - At 60, the grid falls on UTC's whole seconds. At 59.94, it repeats only
    every 1001 s, so the epoch counts: counted from MISP time's own zero, the
    grid would be 0.525 frame (8.765 ms) off at 59.94, and 0.082 ms at 60.
  - A frame off the grid is still nearest to one alignment time, so a
    receiver can count any stream's frames from its stamps, with nothing new
    in the bitstream, before any publisher renders on the grid.
- **It's every node's grid, publishing or compositing.** An OBS that
  composites shows, in its frame `n`, each stream's frame `n`, by its own
  clock slid back by how late the streams arrive (see
  [The clock slide](#the-clock-slide)).
- **OBS doesn't render on it, and has no API that would make it** (libobs
  31.0.0; `master` at `d6101e1`, 2026-12-03, is the same, and so are
  33.0.0's render loop and its calls to QPC):
  - The render loop's phase is whatever `os_gettime_ns()` read as the
    graphics thread started (`obs_graphics_thread()` in
    `libobs/obs-video.c`). A late frame advances it by whole frames
    (`video_sleep()`), so it never moves afterward.
  - Its rate is that of `QueryPerformanceCounter` (QPC), which
    `os_gettime_ns()` reads and nothing disciplines: Windows Time steers the
    system clock against it. On Parker's machine the system clock ran
    24.8 ppm faster (`GetSystemTimeAdjustmentPrecise()`, one reading,
    2026-12-09), which slides OBS's frames one frame against UTC every
    11 minutes.
  - Audio counts on the same clock. The audio thread paces itself on
    `os_gettime_ns()` from its own start (`audio_thread()` in
    `libobs/media-io/audio-io.c`), and a video packet's PTS is a count of
    frames (`libobs/obs-encoder.c`). Video moved alone onto UTC's rate would
    pull away from audio by that difference: 89 ms an hour at 24.8 ppm.
  - `obs_reset_video()` starts the thread again, at a new phase and rate,
    but refuses while any output is active.
  - libobs's only calls to QPC are in `libobs/util/platform-windows.c`, and
    `obs.dll` imports it by name from `KERNEL32.dll` (`dumpbin`, OBS 32.0.1,
    2026-12-09).
  - A source's capture device runs on a clock of its own, so a camera's
    frames stay up to a frame off the grid, whatever OBS does.
- **Parker asked OBS for that API,** a genlock API for plugins, on its ideas
  board (2026-12-09):
  `https://ideas.obsproject.com/posts/3447/genlock-api-for-plugins`.
- **Each stream is measured against the grid** (`Meter` in `grid.rs`, fed by
  the packet callback): where its first and last frames fell, the earliest
  and latest any frame was against its alignment point, the grid's frames it
  spanned, and how much faster the stamps' clock ran than QPC, in parts per
  billion. They go with the stream's transaction (see
  [Diagnostics](#diagnostics)).
- **The disciplined clock is always on,** as Parker decided (2026-12-09), so
  every release has it: a counter shown to libobs in QPC's place, run faster
  or slower until the frames' `cts` values fall on the grid and stay there.
  Everything that paces itself on `os_gettime_ns()` follows it, audio
  included.
  - Its arithmetic is `discipline.rs`, in `crates/chronotv-core`, a PI
    servo, as Parker asked (2026-12-09): the rate is the frame's distance
    from its alignment point over a time constant of 1 s (`TIME_CONSTANT`),
    plus an integral, which gains that distance over (2 s)^2 a second
    (`INTEGRAL_TIME`), at most 500 ppm either way (`MAX_RATE`). Twice the
    time constant damps the loop critically, as `rtime-core`'s NTP and PTP
    servo does (`PiServo`, rTime 0.17.0). The integral settles at the rate
    the counter has to keep against QPC, so the frames settle on the grid.
  - The servo is `pidgeon`'s PID controller (1.0.1, MIT OR Apache-2.0)
    without its derivative. Its `Conditional` anti-windup stops the integral
    while the rate is at the limit and integrating would push it further, so
    a slew at the limit, up to 17 s long, doesn't wind it up. The crates
    passed over, and why, are in `discipline.rs`'s docs.
  - Proportional alone would leave the frames off the grid by the rate the
    counter has to keep, times the time constant: 25 us at 25 ppm. The
    integral takes that up.
  - Its tests run it against a simulation of OBS's render loop (2026-12-09).
    From half a frame off, at 60 and 59.94 fps on a raw counter 25 ppm off
    UTC, the frames came within 100 us of the grid 16.1 to 17.8 s on, and
    overshot it by 53 to 81 us. They came within 11 us 25.7 to 26.6 s on, and
    within 1 us 31.6 to 32.7 s on. It locks again after `obs_reset_video()`
    and after a step of UTC, with the integral where it was. Late frames and
    the pairing's noise aren't in the simulation.
  - `disciplined_clock.rs`, in the plugin's crate, puts the counter in the
    slot of `obs.dll`'s import address table that libobs calls QPC through
    (`crates/chronotv-imports`), as the plugin loads. So only what reads the
    clock through libobs is shown it: a module that reads QPC for itself, as
    Qt does, keeps the raw counter. A tick callback steers it, once a frame,
    by the frame's `cts`, through the pairing of clocks that the stamps use,
    which follows the counter libobs is shown.
  - A counter put back to raw QPC while OBS runs would step OBS's clock,
    backward if the counter was ahead. So the counter stays in the slot for
    the life of the process, with `chronotv.dll` pinned so that it's never
    unloaded from under libobs, and only stops being steered, as OBS exits
    or the plugin unloads.
  - In OBS 33.0.3 at 59.94 fps (3840x1080, Parker's machine), from 2.777 ms
    off, it holds every frame within a line of the grid from 14.8 s after OBS
    starts. A recording's stamps all fall within `-1.000` to `+0.333` us of
    the grid, all that a stamp's microsecond resolves. Steering moves the
    pairing 17 us a frame at most at 30 fps, far under the 1 ms that sets the
    stamps' discontinuity bit. Its log can call the lock lost once, in the
    first overshoot, as at frame 464 after a lock at 429.
  - The slot is found by reading the module's own headers. DbgHelp's
    `ImageDirectoryEntryToDataEx()` finds an import directory, but "All
    DbgHelp functions, such as this one, are single threaded" (Microsoft
    Learn), and OBS's crash handler calls DbgHelp too. The crates looked at
    (crates.io, 2026-12-09) are in `chronotv-imports`'s docs.
- ST 2110-10:2022 points the same way. An RTP clock is zero at its reference
  clock's epoch (section 7.3), and the timestamp of video made "via synthetic
  means," as a compositor's is, should represent a point in time of
  `N x TFRAME` (section 7.6.3).
- No counterpart from MISB was found: ST 0603 and ST 0604 say how a frame is
  stamped, not when frames occur. A requirement trace of ST 0604.6
  (`stanag4609.readthedocs.io`) lists nothing on frame rate or alignment.
- The HEVC `time_code` SEI isn't ST 2059-1's time code, which takes
  ST 2059-2's daily jam and local offset (section 9).
- Prior art, and a test oracle: MXL (`dmf-mxl/mxl`, Apache-2.0) counts by the
  same rule, in `mxlTimestampToIndex()` (`lib/include/mxl/time.h`), whose
  index 0 is at "the beginning of the epoch as defined by SMPTE ST 2059."

## Receiving

The receiving side is a source of ChronoTV's own, in the plugin (below).
How OBS 33.0.0 plays a stream, read from its sources (2026-12-09), says why its Media Source can't line streams up,
however well their stamps agree, and what such a source has to go by:

- **The Media Source plays each stream from when it first decoded a
  frame.** Its thread reads `os_gettime_ns()` once that frame is decoded
  (`play_sys_ts`, in `mp_media_reset()`, in
  `shared/media-playback/media-playback/media.c`), paces the rest by the
  steps between their PTS values (`mp_media_calc_next_ns()`), and hands
  libobs each frame with a timestamp of its PTS, less the first one, plus
  that reading (`mp_media_next_video()`).
- **libobs shows an asynchronous source's first frame at the first tick
  that finds one queued,** whatever its timestamp (`get_closest_frame()` in
  `libobs/obs-source.c`), and counts on from there by the render loop's own
  steps (`ready_async_frame()`), until a gap of more than 2 s (`MAX_TS_VAR`)
  starts it over. So the timestamps a source hands it set only how far
  apart its frames are shown.
- Neither reads a time the stream carries, so two Media Sources stay as
  far apart as they happened to start: the first count on which the relay
  failed (see [Scope](#scope)).
- **A synchronous source draws what it chooses for each frame.** As
  libobs ticks it, `obs_get_video_frame_time()` is the `cts` of the frame
  about to be rendered, which the clock source goes by already (see
  [The clock source](#the-clock-source)), so such a source can show each
  stream's frame `n` in frame `n` (see
  [The frame grid](#the-frame-grid)). `test/test-input/sync-pair-vid.c`, in
  OBS's sources, picks what it draws that way.
- **An asynchronous source shown unbuffered shows the newest frame it handed
  libobs,** whatever its timestamp (`obs_source_set_async_unbuffered`;
  `ready_async_frame` in `libobs/obs-source.c`), and libobs runs its tick
  callbacks before it ticks any source (`tick_sources` in
  `libobs/obs-video.c`), so a frame handed over from one shows in the frame
  about to be rendered. libobs converts and draws it as it does a Media
  Source's: any of its YUV formats, by the frame's matrix, range, and
  transfer, on the GPU.
- **FFmpeg is there for a plugin to link,** in obs-deps, the package that
  `buildspec.json` pins: n8.1.2, with headers and import libraries, built
  with libsrt 1.5.2 (`avformat-62.dll`, `avcodec-62.dll`, `avutil-60.dll`,
  `swscale-9.dll`, `srt.dll`). A decoded frame's `user_data_unregistered`
  SEI is its `AV_FRAME_DATA_SEI_UNREGISTERED` side data, UUID first
  (`libavutil/frame.h`); no packet side data carries one. Its H.264 decoder
  attaches each such message unasked, as side data of its own, so a frame
  with x264's own message has it before the one with the stamp (the probe,
  2026-12-09). The DLLs' names carry FFmpeg's
  major versions, which a later OBS may move on from.

### The receiver source

- **It's in the plugin, `chronotv.dll`, in every build, release included,**
  as Parker decided (2026-12-10).
- **So the plugin links OBS's FFmpeg, and loads only where OBS has those
  major versions,** which Parker accepted (2026-12-10): when OBS moves to
  another FFmpeg, a release follows. `chronotv.dll` imports
  `avformat-62.dll`, `avcodec-62.dll`, `swscale-9.dll` and `avutil-60.dll` by
  those names, which OBS 33.0.0 and 33.0.3 ship.
  - OBS takes a module that Windows can't load as failed, not as absent
    (read from 33.0.0's sources, 2026-12-09). libobs logs `Module '<path>'
    not loaded` (`load_all_callback` in `libobs/obs-module.c`), and nothing
    more where an import is missing (`os_dlopen` in
    `libobs/util/platform-windows.c`). The frontend then names the module in
    a dialog as it starts, `Plugin Load Error`, which says to update or
    remove it (`PluginsFailedToLoad.Text`).
- **Its diagnostics are the plugin's** (see [Diagnostics](#diagnostics)):
  its entry points run under the plugin's `guard()`, and a crash or panic
  there goes to the `chronotv` project, as any of the plugin's does. It
  sends nothing of its own, and its log lines, which name the stream's URL,
  stay in OBS's log, since an SRT URL can hold a passphrase.
- **ChronoTV Receiver** (`chronotv_receiver`, `receiver_source.rs` in the
  plugin's crate) is an asynchronous source that libobs shows unbuffered,
  with the stream's audio (below), which OBS's mixer shows as it does a Media
  Source's. Its settings are the stream's URL; `Input Format`
  (`input_format`), as the Media Source names it, `mpegts` by default, as
  Parker asked; and
  `Use hardware decoding when available` (`hw_decode`, the Media Source's
  name for it), on by default, as Parker decided (2026-12-10). After them
  come the Media Source's own `YUV Color Range` (`color_range`), `Apply alpha
  in linear space` (`linear_alpha`) and `FFmpeg Options` (`ffmpeg_options`),
  under its names, with its values and defaults and in its order, as Parker
  asked (see [The Media Source's settings](#the-media-sources-settings)).
  From a tick callback, the one the plugin's sources share (see
  [The sources' tick callback](#the-sources-tick-callback)), it takes the
  `cts` of the frame about to be rendered to UTC through the pairing of clocks that
  the stamps use, the [clock slide](#the-clock-slide) included, counts it on
  [the frame grid](#the-frame-grid) as frame `n`, and hands libobs the
  stream's frame `n`. Where that one hasn't come, it hands over nothing, and
  the frame before stays; it never hands over a neighbor in its place.
  - **The clock slide is the only control** of how far behind real time it
    shows a stream, as Parker decided (2026-12-10). A scene saved by a build
    that had a latency in frames keeps it in its settings, where it does
    nothing. Holding a stream back (below) is no control: it only keeps a
    stream that the slide is too little for playing.
- **It warns of a stream it can't show as it should,** as Parker asked
  (2026-12-10), over OBS's window, naming itself, not the URL (`judge.rs` in
  `crates/chronotv-receive`). It judges a window of 120 of OBS's frames at a
  time (`JUDGE_FRAMES`), which needs 10 frames of the stream to judge by,
  and warns of three things, each where most of a window's frames have it:
  - **Late:** they came after their turn. It suggests a clock slide that
    would take them in: back by as much as the latest came late, and 0.1 s
    more for jitter that a window doesn't see, rounded back to 0.1 s. A new
    slide moves the frames' turns, so it starts the window over, and the
    source warns once under each, again where a new slide is still too
    little. A stream late now and then, in half a window's frames or fewer,
    shows only in the log's count of frames too late.
  - **Unstamped:** they had no MISB ST 0604 stamp, so no place on the grid,
    and the source shows them by their timestamps, out of step (below). Once
    for the stream.
  - **Off the grid:** they were rendered more than a line of their own video
    off the grid, by their stamps, by GTF at their size and OBS's frame
    rate, as the status bar's line is (see [The status bar](#the-status-bar)),
    for 90 s straight (`OFF_GRID_NS`). That's a sender that isn't on the
    grid, as ChronoTV 0.2.0 and earlier aren't, or one at another
    frame rate. A window with too few frames to judge doesn't break the 90 s,
    which is longer than a ChronoTV sender takes to lock from half a frame
    off, 33 s at 30 fps at 500 ppm, and to settle. Once for the stream.

  A sender whose clock is wrong renders on the grid by that clock, so its
  frames are on the grid: its error shows as frames that come late or
  early, by the error, and only lateness is warned of.
- **A stream too late for the slide is held back past it,** as a failsafe,
  as Parker asked: after the window's warning, the source shows each frame
  as many of the grid's frames after its turn as the window's latest frame
  came late, rounded up, and one more for jitter (`hold_back()` in
  `judge.rs`, `HOLD_MARGIN_FRAMES`). So the stream keeps playing, as close
  to its turn as it can, where it would freeze on frames it never shows.
  - The shelf keeps each frame under its own turn, and looks it up that many
    frames later (`Shelf::hold_back`), and the audio moves with the frames
    (`Sounds::shift`).
  - It follows each window: raised at once where it's too little, lowered
    where two frames fewer would do, and dropped where the latest frame came
    more than a frame before its turn, as under a slide that takes the
    stream in. Raising it holds the picture for as many frames as it rose,
    and lowering it skips as many. A new frame rate drops it, and a
    bypassed stream is never held back.
  - Lateness is still judged against the slide's own turns, so the warning
    and the slide it suggests don't move with it. The source's line in the
    log says how far it's held back, and how many of the frames too late for
    the slide it showed held back (`Counts::shown_late`).
- **A stream without stamps plays all the same,** as a failsafe, as Parker
  asked: one from an OBS without ChronoTV, or in a codec ChronoTV doesn't
  stamp, which would stay black. With no place on the grid, the source shows
  it as OBS's Media Source shows a stream: from when its first frame
  arrives, paced by its timestamps, out of step with OBS's own frames, and
  with its audio (`Shelf::origin_ns` in the crate's `shelf.rs`).
  - The first frame's turn comes 8 frames (`AHEAD`) after the frame asked
    for as it's placed, as a bypassed stream's does, and each frame after it
    comes by its timestamp's distance from the first.
  - The turns start again from a frame that comes after its turn, or more
    than 2 s before it (`RESTART_NS`), libobs's `MAX_TS_VAR`, past which
    libobs starts an asynchronous source's timing over: a stream that opened
    again, jumped, or fell behind. The source's line in the log counts the
    starts (`Counts::unstamped_starts`).
  - A frame without a stamp in a stream with stamps takes its turn by its
    timestamp from the latest stamped frame, as the audio does.
  - Over SRT, H.264 without stamps and MPEG-2, each with AAC, showed every
    frame asked for from the first, from one start, and their audio played
    without a gap (the probe, 2026-12-14).
- **It warns of two more things, once for the stream,** as Parker asked
  (2026-12-10), in the same way:
  - **Codec:** the stream's video is in a codec other than H.264 or HEVC,
    which ChronoTV doesn't stamp, named as FFmpeg describes it (`spoken()` in
    `decode.rs`), as soon as the stream opens. Such a stream isn't warned of
    as unstamped too, and it's shown as a stream without stamps is (above).
  - **Software:** hardware decoding is on, and the stream is decoded in
    software all the same. Either no device opened for its codec, or FFmpeg
    fell back to software for the stream, as it does for H.264 4:4:4, which
    Direct3D 11 doesn't decode (OBS 33.0.3, Parker's machine), and for
    MPEG-2 there.
- **`crates/chronotv-receive` reads and decodes the stream,** with no libobs
  in it. One thread reads, so that nothing backs up into the network, and
  queues the video's packets; another decodes them, only 8 frames past the
  one last asked for (`AHEAD`), since a stream's frames come as much as the
  clock slide before their turn, and a decoded 1080p frame is 3 MB in 8-bit
  4:2:0. Each decoded frame goes on a shelf under the grid's frame that its
  stamp is nearest to, or, without a stamp, the one its timestamp comes to
  (`shelf.rs`).
- **The stream's audio plays with its frames,** as Parker asked
  (2026-12-11). The sender's audio and video share one clock, their
  timestamps, and each frame says when its timestamp is shown: at its stamp,
  or, bypassed, where its turn moved it, or, without a stamp, at its turn
  by its timestamp (`Shelf::shown_ptp_ns`). So
  each block of audio is heard as far from the latest frame as its
  timestamp is from that frame's (`Sounds` in the crate's `audio.rs`). With a
  stream that FFmpeg sent over SRT, every block began within 1 us of the end
  of the one before, and the first fell 21.333 ms before the first frame,
  where the stream's timestamps put AAC's encoder delay of 1024 samples (the
  probe, 2026-12-11).
  - Audio waits as packets, as video does, for a third thread, which decodes
    each in software, as the Media Source decodes audio, half a second before
    its time (`DECODE_AHEAD_NS`): a slide can hold a stream's packets for as
    long as an hour, which decoded audio would take a gigabyte for. A packet
    waits for a frame to time it by.
  - The source hands libobs the blocks due with each frame it asks for
    (`Receiver::sounds`), each timestamped with the instant of OBS's clock it
    falls at: as far from the frame's `cts` as the block's time is from the
    time the frame was asked for by (`audio_timestamp` in
    `receiver_source.rs`). libobs mixes an asynchronous source's audio at its
    timestamp only within 2 s of now (`MAX_TS_VAR`, and
    `source_output_audio_data` in `libobs/obs-source.c`), and moves anything
    else to now, so a block goes at most a second ahead (`HAND_AHEAD_NS`). One
    whose time has passed goes, since libobs would hold every source's audio
    back longer to take it (`audio_callback` in `libobs/obs-audio.c`).
  - Its samples and speakers are the Media Source's (`convert_sample_format`
    and `convert_speaker_layout` in `media.c`).
  - Paused, the source lets the audio go with the frames, so that Play goes
    on from the live audio.
  - Lateness is judged by the frames alone. The blocks let go are counted in
    the source's line in the log.
- **It decodes as OBS's Media Source does** (`decode.rs`, after `decode.c`
  and `media.c` in OBS 33.0.0's `shared/media-playback/media-playback/`). It
  can't call that library: it's built into the Media Source's own module,
  plays each stream from when it first decoded a frame, and hands its frames
  on without their side data, the stamp among it.
  - With hardware decoding on, the decoder opens the first device FFmpeg can
    of OBS's order (CUDA, Direct3D 11, DXVA2 and on), and copies each frame
    back to memory. Otherwise, or where none opens, it decodes in software,
    on as many threads as FFmpeg chooses.
  - A frame keeps its own pixel format where OBS takes it, NV12 or P010 from
    the GPU, and is converted to the nearest one OBS does where it doesn't
    (`closest_format`). Its matrix, range, and transfer are OBS's pipeline's
    reading of the frame's.
  - Its peak brightness is unknown: OBS's pipeline takes it from the
    container, and MPEG-TS, which SRT carries, has none.
  - `ffmpeg-next` doesn't wrap FFmpeg's hardware devices, so those calls are
    `ffmpeg-sys-next`'s.
- **It links FFmpeg through `ffmpeg-next`,** as Koala does: 8.1.0, for the
  FFmpeg 8.1 in obs-deps, pinned exactly, since its version is FFmpeg's and
  not SemVer, and moved with `buildspec.json`'s `prebuilt`. Its license,
  WTFPL, is on `deny.toml`'s list as it is on Koala's (Parker, 2026-11-20,
  for Koala). `rsmpeg`, the other maintained binding, depends on `paste`,
  which an advisory marks unmaintained (crates.io, 2026-12-09).
  `ffmpeg-next`'s `Frame::side_data()` gives only a frame's first side data
  of a type, so the stamp is read from the frame's own list (`decode.rs`).
  Its `interrupt::new()` (`src/util/interrupt.rs`) never frees the interrupt
  callback's closure, so the reader's holds only the receiver's stop flag
  (`session()` in the crate's `lib.rs`): holding the receiver's state, it
  would keep that and its decoded frames after the receiver is dropped.
  9.0.0 frees the closure (`InterruptGuard`, from `zmwangx/rust-ffmpeg`'s
  `c0abdc3611`, 2026-07-01), but builds only on FFmpeg 9.
- **It reads a stream in the format that `Input Format` names,** `mpegts` by
  default, as Parker asked, so that FFmpeg reads the stream as MPEG-TS from
  its first byte, rather than first telling its format from those bytes.
  Empty, FFmpeg tells, as it does for a Media Source whose field is empty
  (`init_avformat` in `shared/media-playback/media-playback/media.c`); a
  name FFmpeg doesn't know is logged, and FFmpeg tells, as there.
  `ffmpeg-next` 8.1.0 opens an input in a format or with an interrupt
  callback, never both, so the reader opens it as `input_with_interrupt()`
  does, but in the format (`open()` in the crate's `lib.rs`).
- **`Receiving bypass`** (`receiving_bypass`, off by default) is for
  evaluation only, as Parker asked: an A/B test of sync against no sync,
  with the same source on both sides. It shows the stream from when its
  first frame arrives, paced by its stamps, as the Media Source shows a
  stream from when it first decoded a frame, paced by its timestamps.
  - The first frame's turn comes 8 frames (`AHEAD`) after the frame asked
    for as it's placed, which gives the decoder its room, and each frame
    after it comes by its stamp's distance from the first; a stream that
    opens again, or a new frame rate, starts its turns again (`Turns` in the
    crate's `shelf.rs`). So each stream's offset is its own delay, as a
    Media Source's is, without the Media Source's own buffering. Its audio
    moves with its frames.
  - The source asks by this computer's own time, the clock slide taken back
    out, so a slide moves nothing. It warns only of a stream without stamps,
    which it paces by the stream's timestamps instead, as it does without
    the bypass.
  - It changes nothing that this OBS publishes: the stamps and the
    disciplined clock are as they are without it, which its name says.
  - While any receiver source is bypassed, the status bar shows it (see
    [The status bar](#the-status-bar)), and the diagnostics' scope carries
    it (see [Diagnostics](#diagnostics)).
  - A bypassed stream is as late as its first decoded frame was old: what
    FFmpeg read of it as it opened it, and the decoder's start, as a Media
    Source's is. In Windows Sandbox, on OBS 33.0.3 at 30 fps, that was
    0.93 s in one run, 1.30 s in another, and 8.63 s in a third, where the
    GPU decoder took 3.15 s to start (2026-12-11); each run's latency held
    within 7 ms.
  - The release test's `-Receive -Bypass` has it on (`test/sandbox/`), under
    a slide of 30 s, longer than such a latency, so that the slide it
    ignores shows, and the probe's `--bypass` does what it does.
- **A stream takes 1.4 to 2.1 s to arrive over SRT on one computer,**
  encoded, sent and decoded, at 720p and 30 fps with x264 (OBS 33.0.0,
  Windows Sandbox).
- **A frame half a frame off the grid has two nearest frames.** While the
  frames of a stream that isn't on the grid pass the half, each counts as
  either neighbor, by the pairing's noise, so the source shows one frame
  twice and skips the next: counting by the nearest frame is good to within
  a frame and no closer for such a stream. Frames on the grid are never near
  the half, which is what the disciplined clock is for.
- **It never enters the graphics context:** libobs converts and draws its
  frames. libobs ticks a source outside the context, and renders it inside,
  on whichever thread renders: OBS's graphics thread, or one that enters the
  context to render a source itself, as `obs-websocket`'s
  `GetSourceScreenshot` and `SaveSourceScreenshot` do
  (`TakeSourceScreenshot` in its `RequestHandler_Sources.cpp`). A lock that
  a tick holds as it enters the context, and that is taken inside the
  context too, deadlocks against such a thread, which holds the context and
  waits for the lock: OBS's graphics thread stops for good, its preview and
  stream frozen while its window still answers (OBS 33.0.3, Windows Sandbox,
  2026-12-09, a full dump's stacks). Nothing in the plugin takes a lock both
  outside and inside the context.
- **A recording keeps every socket that's open as it starts**
  (`obsproject/obs-studio#13506`). libobs starts the recording's muxer,
  `obs-ffmpeg-mux.exe`, with every inheritable handle of its own
  (`os_process_pipe_create` in `libobs/util/pipe-windows.c` passes
  `CreateProcessW` true for `bInheritHandles`), and Winsock's `socket()`
  makes inheritable sockets. So the muxer keeps an SRT listener's port bound
  after its socket closes, until the recording stops: once a sender left,
  cleanly or not, the receiver source and OBS's own Media Source couldn't
  listen on the port again, and every caller was refused (OBS 33.0.3, with
  no third-party plugin).
  - So the plugin stands in for libsrt's import of `socket`, which `srt.dll`
    imports from `ws2_32.dll` by ordinal 23, with one that makes the socket
    with `WSA_FLAG_NO_HANDLE_INHERIT` (`socket_inheritance.rs`), as it loads,
    for every user of libsrt in OBS, its own SRT output and Media Source
    included. With it, both listen again during a recording (2026-12-10).
  - It covers libsrt's sockets alone: FFmpeg's own, for `udp://`, `tcp://`
    and the rest, are `avformat-62.dll`'s, whose imports it leaves alone.
- **What it doesn't do:** stop decoding while the source isn't shown. It
  stays connected off program, as a Video
  Capture Device does with its option to stop left off, so that it's in step
  as soon as it's cut to, where a Media Source restarts as it's shown again
  (`ffmpeg_source_deactivate` in `obs-ffmpeg-source.c`, OBS 33.0.0).

### The Media Source's settings

- **Color range and linear alpha change only how its frames are shown,** as
  the Media Source's do (`mp_media_next_video` in `media.c`): Auto takes
  each frame's own range, and Limited or Full takes its place; linear alpha
  flags each frame `OBS_SOURCE_FRAME_LINEAR_ALPHA`. Neither opens the stream
  again (`Look` in `receiver_source.rs`). H.264 and HEVC from OBS have no
  alpha, so linear alpha changes nothing for ChronoTV's own streams.
- **FFmpeg's options are parsed as the Media Source parses them,** `key=value`
  pairs separated by spaces through `av_dict_parse_string`, and passed to
  `avformat_open_input` (`FfmpegOptions` in `crates/chronotv-receive`). A
  string that doesn't parse whole is logged, and what parsed is used, as
  there, and an option FFmpeg doesn't take is logged too, once for the
  source. They can hold a passphrase, as the URL can, so they stay in OBS's
  log.
- **OBS's media controls and the Media Source's hotkeys work on it,** as
  Parker asked: it's controllable media (`OBS_SOURCE_CONTROLLABLE_MEDIA`),
  and registers its hotkeys under the Media Source's names
  (`MediaSource.Restart`, `MediaSource.Play` and `MediaSource.Pause`, and
  `MediaSource.Stop`), acting only while it's shown, as those do. A live
  stream has no duration, so the controls' slider and timer stay off.
  - Restart takes the stream in again, as a new connection.
  - Stop lets the stream go and clears the picture, until Play or Restart.
  - Pause freezes the picture while the stream keeps coming, as Parker
    decided: the source keeps asking for each frame's turn, so frames go as
    their turns pass, and Play shows the live one again, with no delay left
    behind.

## Converting Media Sources

- **`Convert Media Sources to ChronoTV Receivers`,** in OBS's Tools menu, as
  Parker asked, puts a ChronoTV Receiver in the place of each Media Source
  that plays a network stream that's ticked in its dialog, ticked by default
  for `srt://` (`convert.rs` in the plugin's crate, and
  `src/convert-dialog.cpp`, which only asks).
- **It carries over** the name; the stream, `input_format`, `hw_decode`,
  `color_range`, `linear_alpha` and `ffmpeg_options`, where the Media Source
  was given them, and the receiver's defaults where it wasn't; the hotkeys'
  bindings (`obs_hotkeys_save_source`), under the names both register; each
  scene item in every scene and group, with its transform, crop, visibility,
  lock, blending, scale filter, show and hide transitions and order; the
  filters, through libobs's `obs_source_copy_filters`; and the audio's
  settings in OBS's mixer: volume, muting, balance, sync offset, monitoring,
  tracks, `Mono`, and push-to-mute and push-to-talk with their
  delays (`copy_audio`). OBS 33 keeps monitoring as on or off
  (`obs_source_set_monitoring_enabled`), and has no Monitor Only.
- **What only the Media Source does doesn't:** network buffering, reconnect
  delay, and the rest. The dialog says so.
- **There's no undo:** OBS's undo history has nothing for a source whose
  kind changes, so the dialog asks first, and says so.
- The Media Source takes a free name first, `<name> (Media Source)`, so that
  the receiver can take its name, and goes once nothing shows it. Until it's
  gone, a receiver listening on its port retries, every 0.5 s.

## The hook

- `obs_output_add_packet_callback()` (`libobs/obs.h`) registers a function
  that libobs calls for every packet of one output, in `send_interleaved()`
  (`libobs/obs-output.c`), just before the packet reaches the output's
  muxer. It runs synchronously on the output's interleave thread, so it
  stays cheap.
- Video packets come with a `struct encoder_packet_time`
  (`libobs/obs-encoder.h`), whose `cts` is the render time. Both the CPU and
  the GPU-texture encode paths fill it in. It may be `NULL`, which libobs
  logs at debug level.
- Both arrived in OBS 31.0.0: the callback in commit `0a36ed1164`, the
  timing in `6a53b8928f` (both 2024-09-05).
- Callbacks run only where libobs interleaves packets: in outputs with both
  video and audio (`interleave_packets` in `libobs/obs-output.c`). OBS's
  stream output has both.
- The callback is registered per output object. The plugin stamps the
  frontend's three that carry encoded video alike, as Parker asked
  (2026-12-09), so that a recording can be checked as a stream would be:
  - the stream, `obs_frontend_get_streaming_output()`, hooked on
    `OBS_FRONTEND_EVENT_STREAMING_STARTING` and unhooked on
    `STREAMING_STOPPED`;
  - the recording, `obs_frontend_get_recording_output()`, on
    `RECORDING_STARTING` and `RECORDING_STOPPED`;
  - the replay buffer, `obs_frontend_get_replay_buffer_output()`, on
    `REPLAY_BUFFER_STARTING` and `REPLAY_BUFFER_STOPPED`.

  All are unhooked on `EXIT`. The frontend sends each `..._STARTING` event
  before it starts the output (`OBSBasic::StartRecording` and
  `OBSBasic::StartReplayBuffer` in OBS 33.0.0's
  `frontend/widgets/OBSBasic_Recording.cpp` and `OBSBasic_ReplayBuffer.cpp`),
  so the first frame is stamped too. It makes those outputs with its output
  handler (`SimpleOutput` and `AdvancedOutput` in `frontend/utility/`), not
  when it starts one, so the object hooked is the one that runs.
- What the plugin can't reach isn't stamped: Enhanced Broadcasting's
  multitrack output and other plugins' outputs, which the frontend's API
  doesn't name, and the custom FFmpeg recording output (`ffmpeg_output`),
  which encodes for itself, so no encoded packet of it passes through
  libobs. The virtual camera's frames are raw. A Matroska recording
  (`ffmpeg_muxer`) keeps every frame's stamp (2026-12-10; see
  [The frame grid](#the-frame-grid)).
- The frontend has set the stream output's encoders by then
  (`OBSBasic::StartStreaming` in `UI/window-basic-main.cpp`), so the plugin
  also checks each video encoder's codec there
  (`obs_output_get_video_encoder2()`), and if one isn't H.264 or HEVC,
  warns over OBS's window, naming it, as Parker asked (2026-12-07). The
  packet callback only logs such a stream, at its first frame, and leaves
  it unstamped. A recording or replay buffer gets only that line: its stamps
  are for checking, not for a receiver to line it up by.
- A dialog asked for on OBS's UI thread is queued from a thread of
  `dialog.rs`'s own: OBS runs a UI task queued from the UI thread at
  once (`ui_task_handler` in `UI/obs-app.cpp`, with `Qt::AutoConnection`),
  so the codec warning's modal loop held the stream back, as it was
  starting, until the dialog was dismissed (Windows Sandbox, 2026-12-07).

### Changing a packet

- Packet data is shared, by reference count, with every output fed by the
  same encoder, a recording included. Never write into it.
- Instead, replace it, as OBS's own caption code (`add_caption()` in
  `libobs/obs-output.c`) and BPM (`process_metrics()` in
  `shared/bpm/bpm.c`) do: allocate one `bmalloc` block with a `long`
  reference count of 1 in front of the new data, copy the packet in with the
  SEI added, `obs_encoder_packet_release()` the original, and point the
  packet at the new data. libobs frees that block with
  `obs_encoder_packet_release()`, which expects exactly that layout.
- OBS's H.264 and HEVC encoders all emit Annex B (start codes). The SRT
  output copies packets unchanged into FFmpeg's MPEG-TS muxer; the RTMP
  output rewrites start codes to length prefixes and keeps every NAL unit
  (`serialize_avc_data()` in `libobs/obs-avc.c`). An SEI survives both.

### Where the SEI goes

- **H.264:** after any AUD, SPS and PPS, before the first slice of the
  access unit, as the standard requires. OBS's caption code and BPM append
  theirs after the slices instead (a known TODO in `add_caption()`); don't
  copy that.
- **HEVC:** a prefix SEI (NAL type 39) before the first slice. OBS's caption
  code appended a prefix SEI after the slices until `659163e0e8`
  (2025-12-17) switched it to a suffix SEI (type 40), so OBS 31.0's version
  is wrong; don't copy it either.
- Every SEI payload gets emulation-prevention bytes.

## The sources' tick callback

- **The plugin's sources share one tick callback,** registered with libobs
  as the module loads and removed as it unloads (`ticks.rs` in
  `chronotv-obs`). Each source adds itself to its list as it's created
  (`ticks::add`), and takes itself off as it's destroyed (`ticks::remove`):
  the receiver source, the clock source, and the test card's source, whose
  module has one of its own.
- **libobs's own list of tick callbacks can't take one added during a
  tick,** and a source can be created during one, as a Lua script's timer
  creates one: `obslua`'s timers are tick callbacks. `obs_add_tick_callback()`
  inserts at the list's front (`da_insert` at 0, `libobs/obs.c`), which
  `tick_sources()` walks from its end by index, under a recursive mutex that
  the creating thread already holds (`libobs/obs-video.c`, OBS 33.0.0). So
  every entry moved up by one: the callback after the creator's was skipped
  for that frame, and the new one ran in the same pass
  ([`obsproject/obs-studio#14338`](https://github.com/obsproject/obs-studio/issues/14338)).
- The shared callback calls each source from a copy of its list taken as
  the pass starts. So a source created during a pass ticks from the next
  one, and one taken off during a pass isn't called from then on.
  `ticks::remove` waits for a pass in progress on another thread, so that no
  source's tick runs after its destroy has returned. A source's destroy runs on libobs's
  destruction task thread (`obs_source_destroy` in `libobs/obs-source.c`),
  never during a tick.
- The status bar's and the disciplined clock's tick callbacks stay
  libobs's own: they're added from OBS's UI thread as OBS finishes loading,
  never during a tick.

## The clock source

- **ChronoTV Clock** (`chronotv_clock`, `clock_source.rs` in the plugin's
  crate) is a source that shows each frame's time as text, in UTC: the
  instant that frame's stamp carries, as Parker asked (2026-12-08). Its
  format defaults to `%Y-%m-%d %H:%M:%S.%3NZ` (`DEFAULT_FORMAT`), the `Z`
  marking UTC, by Parker's choice.
- **It's OBS's own Text (GDI+) without its text and file options,** as
  Parker chose (2026-12-08): obs-text's `text_gdiplus_v3`, as a private
  child, which the clock gives its text. The GDI+ source takes its text only
  as typed or from a file, so it has nothing a template could fill in. The
  clock's properties are the format, then the GDI+ source's own, in a group,
  from its own code, so that a newer OBS's options come with it, but for
  those the clock sets itself (`TEXT_OWN`: `text`, `read_from_file`,
  `file`, `chatlog` and `chatlog_lines`). Its defaults are the GDI+
  source's, from `obs_get_source_defaults()`, but for its font's face,
  Courier New in place of Arial (`DEFAULT_FACE`), monospace as Parker asked
  (2026-12-08), and TrueType (below). It's one of Windows' core fonts, as
  Parker chose: Consolas, the default before it, was missing from computers
  he tested on. A clock whose font was never set follows the default, and
  one whose font was set keeps the face it saved. Its settings are the GDI+
  source's too, but for the format, and go to the child as they are. libobs
  calls a property's callback with the topmost properties, and
  `obs_properties_get()` searches groups, so the GDI+ source's callbacks
  work in the group, and find nothing for the properties left out.
- OBS builds obs-text only on Windows, all that ChronoTV runs on. Without
  it, the clock draws nothing and logs a warning. `text_gdiplus_v3` is still
  obs-text's newest version on OBS's `master` (2026-12-08).
- **It's the frame's time, to the frame.** A tick callback, the one the
  plugin's sources share (see
  [The sources' tick callback](#the-sources-tick-callback)), which libobs
  runs before any source ticks (`tick_sources()` in `libobs/obs-video.c`),
  sets the child's text from
  `obs_get_video_frame_time()`, the frame's `cts` once it's encoded, through
  the pairing of clocks that the stamps use (`offset()` in `clock.rs`, see
  [What the time means](#what-the-time-means)), taken again for every frame.
  libobs defers a video source's update to its own tick, later in the same
  pass, so the child draws the text in that frame. The stamp's pairing is
  taken again as the packet is stamped, so the two differ only across a step
  of the system clock in between. A frame that OBS repeats when it falls
  behind gets a later `cts` than the time drawn in it.
- The child is updated only when the text changes: every frame for a format
  with milliseconds, and once a second for one without. Each update has the
  GDI+ source draw the text again and upload it, on OBS's graphics thread.
- GDI+ draws only TrueType and OpenType fonts, and OBS's font dialog offers
  Windows' raster fonts too, such as `Courier` (`COURE.FON`), unlike
  `Courier New`. The GDI+ source falls back to Arial only where
  `CreateFontIndirect()` fails (`TextSource::UpdateFont`), which it doesn't
  for a raster font: GDI+ refuses the font, and every `MeasureString` and
  `DrawString` fails with status 2, so the source draws nothing, and logs
  four warnings for each update, every frame for the clock (Parker's OBS,
  2026-12-08). .NET's `Font.FromHfont` on it says "Only TrueType fonts are
  supported. This is not a TrueType font."
- **The format** is a crate of its own, `crates/chronotv-clock-format`,
  which doesn't use libobs, so its tests run without OBS. It's
  `strftime`'s, through the C runtime's `_wcsftime_l` in the `C` locale, so
  that names of days and months are English whatever Windows' locale, and
  GNU `date`'s `%N`, the second's nanoseconds, or `%<width>N`, truncated to
  that width, as gnulib's `lib/strftime.c` does. The directives are the C
  runtime's, rather than a Rust library's own reading of them, so that a
  format saved in a scene by 0.2.0 or earlier, which were C, means what it
  did. The C runtime gives `%z`
  and `%Z` the local zone, so they're written out for UTC: `+0000`, with
  `%:z` `+00:00`, as GNU's, and `UTC`. So is `%s`, which the C runtime
  lacks. A directive the C runtime refuses reaches its invalid parameter
  handler, which a thread-local one in its place turns into a failure
  rather than ending OBS. Then, or when the text would be too long, the
  clock shows the format as written, and logs that once.

## Diagnostics

- **What and where:** crash reports and diagnostics go to Sentry, through
  its SDK for C, sentry-native (`third_party/sentry-native`, a submodule at
  0.17.7, MIT), as Warlock's do. The plugin reports to the
  `chronotv` project, the installer's custom actions to
  `chronotv-installer`, both from regulad/homelab's `tofu/sentry`,
  which stores no IP addresses. `PRIVACY.md` says what's sent, and a change
  to what's sent changes it, with its effective date.
  `crates/chronotv-diagnostics` is the only code that calls the SDK, through
  declarations that `bindgen` reads from its `sentry.h`: the plugin and the
  custom actions call the crate.
- **On Linux, nothing is sent** (see [Linux](#linux)): `PRIVACY.md` says
  so, and the plugin's stand-in for the crate only stops a panic at its
  entry point and logs it.
- **Only a release sends anything.** The DSNs are built in for a tag's build
  on GitHub (`GITHUB_REF_TYPE` is `tag`) and for a trial
  (`-DCHRONOTV_DIAGNOSTICS=ON`), as in Warlock (`CHRONOTV_DSNS`, which CMake
  gives cargo). Any other build has an empty DSN, at which `start()` returns
  before it calls the SDK. The SDK is linked in all the same, and the plugin
  imports WinHTTP. The release is
  `chronotv@<version>`, with `+<commit>` (12 characters) for any
  build but a tag's, and the environment `production` for a tag's build,
  `development` for any other.
- **Nothing that identifies anyone:** a fixed user, `anonymous`, set before
  the session starts, so that sentry-native never sends the installation ID
  it keeps in its database; module paths cut to file names (`before_send`,
  in `scrub.rs`); Windows Time's server through `ntp_server_redacted()`; and
  `DO_NOT_TRACK`, which counts when set to anything but empty, `0` or
  `false`.
- **Crashes only in ChronoTV's own code.** Each entry point (the
  packet callback, the frontend's events, the module's load and unload, the
  clock source's callbacks, each task on a thread of the plugin's own, each
  custom action) runs its body under `guard()`. Its `__try` and `__except`
  are C's, which Rust has no syntax for, so they're the crate's `shim.c`,
  with a filter in Rust (`crashed()` in `guard.rs`). The filter reports the
  crash through `sentry_handle_exception()` and returns
  `EXCEPTION_CONTINUE_SEARCH`, so OBS's own crash handler still runs. It
  skips breakpoints, single steps, C++ exceptions and stack overflows. The
  warnings' `MessageBoxW` (`dialog.rs`) stays outside its guard: its
  modal loop runs OBS's windows, whose crashes aren't ours, and so do the
  clock source's calls into the GDI+ source. The disciplined clock's
  counter, which libobs calls for every reading of its clock, has no guard
  either: it reads atomics and multiplies, can't panic, and faults only
  where `QueryPerformanceCounter` itself would, on its caller's pointer
  (`shown()` in `disciplined_clock.rs`). Nor has libsrt's stand-in for
  `socket`, which only calls `WSASocketW` (`socket_not_inherited()` in
  `socket_inheritance.rs`). A crash is written to the SDK's
  database (`sentry` in the plugin's folder of OBS's settings,
  `ChronoTV-installer` in the installer's temporary folder) and sent
  at the next start.
<!-- LTeX: rules-=EN_COMPOUNDS_TIME_SERVER -->
- **A panic stops at its entry point.** `guard()` catches it, since one
  can't unwind into OBS's C or Windows Installer's, and returns the default
  its caller gave, so that OBS carries on without what the entry point was
  doing. It's logged, and reported as a handled error, with where it
  happened (`report_panics()`). Sentry gets a panic's message only where
  the code holds it whole. A formatted one may quote what the code was
  working on, a time server's name or what someone typed into a clock
  source, so it stays in the log (`reported()`).
  <!-- LTeX: rules#=EN_COMPOUNDS_TIME_SERVER -->
- **The SDK's in-process backend takes over the process** as it starts
  (`startup_inproc_backend` in
  `src/backends/sentry_backend_inproc.c`): the unhandled-exception filter,
  without ever calling the one it replaced, the error mode
  (`SEM_FAILCRITICALERRORS`), and the C runtime's SIGABRT handler. In OBS
  and in Windows Installer's custom-action server, those are the host's, so
  `start()` puts all three back right after `sentry_init()`,
  with a stand-in filter in between so that there's never none, and SIGABRT
  again around `sentry_close()`. The crate's `tests/end_to_end.rs` checks
  them. Updating sentry-native means reading `startup_inproc_backend` again.
- **Built twice,** as each DLL that links it is built (`_chronotv_sentry_native`
  in `CMakeLists.txt`, through `ExternalProject`): the plugin's with the C
  runtime's DLL and `/arch:AVX2`, the custom actions' with the runtime
  linked in and without AVX2. CMake names the one each crate links
  (`CHRONOTV_SENTRY_LIB_DIR`, which the crate's `build.rs` reads). Only the
  in-process backend and WinHTTP, so none of sentry-native's own submodules.
  Its debug information goes in its objects (`/Z7`), and from them into each
  DLL's PDB, which `build.yml` uploads for a tag.
  `SENTRY_THREAD_STACK_GUARANTEE_AUTO_INIT` is off: the threads that start it
  are OBS's and Windows Installer's.
- **The receiver source reports as the plugin,** to the `chronotv` project,
  since it's in `chronotv.dll`, whose one copy of sentry-native has one DSN:
  a crash or panic at one of its entry points, as any of the plugin's. Its
  three threads, which read the stream and decode its video and its audio,
  run outside the crash filter.
- **What each sends:**
  - the plugin: a session for each run of OBS; a transaction for each run
    of an output it stamps (`finish_transaction()` in `hook.rs`), `stream`
    (`obs.stream`), `recording` (`obs.recording`) or `replay buffer`
    (`obs.replay_buffer`), with its counts, where its frames fell on
    [the frame grid](#the-frame-grid), and the
    [clock slide](#the-clock-slide); its faults as errors, other trouble
    as breadcrumbs; the stream's encoder and codec as tags, from its first
    packet until it's unhooked, so that its errors name them (the scope's
    tags hold one value each, so the stream's alone); and the
    clock's state as a context (`timesync_warning.rs`), with what says
    why a clock fails (its problems, Windows Time's counters and the
    advice) as tags too, since Sentry keeps a transaction's tags but not
    its contexts (2026-12-06). Sentry merges the scope's tags into a
    transaction as it finishes, so a stream's carries the latest reading:
    the one made as it started, or one the start-up check made later. The
    scope's `receiving_bypass` says whether the receiver sources taking a
    stream in are bypassed: `on`, `off`, or `mixed`. It's gone while none
    takes one in (`count_receiving()` in `receiver_source.rs`). So a
    recording made for an A/B test of them says which side it was;
  - the custom actions: a transaction for each, and one for the whole
    install, named by its kind, from `Finished`, `Failed` and `Cancelled`
    (`crates/chronotv-msi-ca`). `Finished` runs after `InstallFinalize`. With the full
    UI, `Failed` and `Cancelled` run from their pages' Finish; without it,
    as the execute sequence's ending actions (`installer/src/main.rs`, as
    in Warlock). A failure is an error too, as in Warlock, but not a
    refusal by the launch conditions, which ends with the status
    `failed_precondition` and no error, as Parker decided (2026-12-06): it
    told the user what's missing, as it should.
- **Third-party notices:** the licenses of what's built into the DLLs the
  package installs, written as the package is built, by the `notices` of
  `regulad/fe-msi-kit` (`installer/src/notices.rs`), and installed as
  `THIRD-PARTY-NOTICES.txt`:
  - the crates linked into the plugin and the custom actions, as
    cargo-about 0.9.3 reads their licenses: `bitflags`, `pidgeon`,
    `windows-link` and `windows-sys`, and the receiver's `ffmpeg-next`,
    `ffmpeg-sys-next` and `libc` (`cargo tree`, 2026-12-10). FFmpeg's own
    DLLs are OBS's;
  - sentry-native's license, and those of the vendored code its Windows
    build compiles in, MPack and jsmn, from the submodule's files. Updating
    sentry-native means reading its `CMakeLists.txt` again for what it
    compiles in.

  Linux's tarballs carry notices of their own, which the same builder
  writes, on Windows (`chronotv-msi linux-notices`): the plugin's crates as
  Linux links them, `plt-rs` and `libc` in Windows' place, and no
  sentry-native (`Product::Linux`). The kit hands cargo-about no targets of
  its own, so it's given a copy of `about.toml` with Linux's
  (`target/notices/about-linux.toml`).

  `about.toml` configures cargo-about. Its `accepted` is
  `deny.toml`'s `allow`, MIT first, which a test holds equal. The kit
  refuses a text that names nobody: a template nobody filled in, or the
  SPDX list's own text, which cargo-about writes, without failing, where it
  finds no license file (`EmbarkStudios/cargo-about#334`). `windows-sys`
  and `windows-link` name theirs `license-mit`, which cargo-about doesn't
  take for one
  (`EmbarkStudios/cargo-about#330` and `#206`), so `about.toml` names it
  (`clarify`). `ffmpeg-sys-next` 8.1.0 has none, in the crate or its
  repository, so the WTFPL's SPDX text is its, and the installer names it
  to the kit as such (`WITHOUT_FILES`); the WTFPL asks for no
  notice to be kept. `cargo run -p chronotv-msi` and `cargo test -p
  chronotv-msi` need `cargo-about` on `PATH`, which `check.yml` and
  `build.yml`'s Package job download, pinned by SHA-256.
- **Dependabot proposes its releases,** two weeks after each: its
  `gitsubmodule` ecosystem moves a submodule to the newest SemVer tag on its
  branch, sentry-native's `master`, where its releases are tagged
  (`dependabot/dependabot-core#13052`). Its 1.0 betas are on another branch
  (2026-12-05). Merging one needs the reading above.

## Prior art

- **OBS's BPM** (`shared/bpm/`) already writes UTC wall-clock stamps into
  H.264 and HEVC SEI and AV1 metadata OBUs through the same callback. We
  don't reuse it:
  - OBS attaches it only to Enhanced Broadcasting's multitrack output and to
    MP4 recordings with the `enable_bpm=1` muxer option, never to an SRT or
    plain RTMP stream;
  - it stamps keyframes only, as millisecond RFC 3339 strings under its own
    UUIDs, not ST 0604;
  - it converts through `os_nstime_to_timespec()` (see above);
  - it's built into OBS's own binaries and isn't plugin API.
- **The SEI writer is ours.** It's a few dozen lines: NAL header, payload
  type and size, payload, emulation prevention, trailing bits. What was
  checked:
  - libcaption, which OBS uses for this, isn't part of OBS's plugin API, and
    is a caption library;
  - FFmpeg's coded bitstream library (CBS) can write any SEI, but it's
    internal to libavcodec, not public API;
  - FFmpeg's `h264_metadata` bitstream filter takes one fixed string at
    setup, for H.264 only.

### Test oracles

- GStreamer 1.22 or later: `h264parse` and `h265parse` expose
  `user_data_unregistered` SEI as `GstVideoSEIUserDataUnregisteredMeta`,
  which `gst_video_sei_user_data_unregistered_parse_precision_time_stamp()`
  decodes.
- `strawlab/strand-braid` (Apache-2.0): `show-timestamps
  --timestamp-source misp-microsectime` prints H.264 `MISPmicrosectime`
  stamps. It reads them as POSIX time, as its own writer
  (`timestamp_to_sei_payload` in `media-utils/mp4-writer/src/lib.rs`)
  writes them, so it shows ours 28.999918 s late.
- FFmpeg's `trace_headers` bitstream filter (`ffmpeg -i out.ts -c copy
  -bsf:v trace_headers -f null -`) prints each SEI's UUID and payload bytes
  with its packet's PTS.
- FFmpeg's HEVC SEI parser reads `time_code` (`libavcodec/hevc/sei.c`).
- The relay's own reader: `misb.FromAccessUnit` in `regulad/srtrelay`'s
  `misb/misb.go`.

## Where things are

- **The plugin is Rust,** as Parker decided (2026-12-09), by his rule for
  new low-level code, calling libobs through FFI. Four things aren't Rust:
  what goes through Qt, which is C++
  (`status-bar.cpp`, `settings-dialog.cpp`, `title-bar.cpp`,
  `convert-dialog.cpp`, and on Linux `warning-dialog.cpp`); the `__try`
  and `__except` around each entry point (see [Diagnostics](#diagnostics)),
  which Rust has no syntax for; the module's `module.c`, and the test card's
  `test-card.c`, since OBS's macros that declare a module are C's; and
  sentry-native, another project's C.
- `crates/` holds it, a crate for each part:
  - `chronotv-core` is what the plugin writes and counts by, with no libobs
    and no Windows in it, for the receivers to build on too: the SEI and
    where it goes (`bitstream.rs`), MISP time, the status byte and the
    `time_code` (`timestamp.rs`), and [the frame grid](#the-frame-grid)
    (`grid.rs`, `discipline.rs`), how long a line of a raster takes under
    VESA's GTF (`gtf.rs`), and which frame of a card that repeats itself
    each frame of the grid shows (`cycle.rs`), for the test publisher's test
    card;
  - `chronotv-timesync` is the clock check, and what the status bar shows
    of it (see [Keeping the clock accurate](#keeping-the-clock-accurate)),
    Windows' alone, and empty elsewhere;
  - `chronotv-clock-format` is the clock source's format, through each
    platform's C runtime (`windows.rs`, `linux.rs`);
  - `chronotv-diagnostics` is the diagnostics (see
    [Diagnostics](#diagnostics)), Windows' alone, and empty elsewhere, as
    `chronotv-msi-ca` is;
  - `chronotv-imports` finds one import of a loaded module, in its import
    address table, by its name, or by its DLL and ordinal (`pe.rs`), or on
    Linux in its global offset table, by its name (`elf.rs`), and puts
    another function in its place, for the disciplined clock (see
    [The frame grid](#the-frame-grid) and [Linux](#linux)) and libsrt's
    sockets (see [Receiving](#receiving)), with no libobs in it, so its
    tests run on the test program's own imports;
  - `chronotv-receive` is the receiving side's reader: it takes a stream in
    and decodes it with OBS's FFmpeg, as OBS's Media Source decodes, and
    hands out the frame that belongs to each frame of the grid, and the audio
    due with it, with no libobs in it, so it's tried without OBS (see
    [Receiving](#receiving));
  - `chronotv-obs-sys` declares libobs and OBS's frontend API, as `bindgen`
    reads them from the headers of the OBS that `buildspec.json` pins, so
    that every structure is laid out as that OBS lays it out. The crates
    that declare OBS for Rust don't fit: `obs-sys` 0.3.0, of
    `bennetthardwick/rust-obs-plugins`, was last released in 2022, before
    OBS 31's packet callbacks, and has no frontend API; `libobs`, of
    `libobs-rs`, ships declarations made from OBS 32's headers, for
    programs that run libobs themselves (crates.io, 2026-12-09);
  - `chronotv-obs` is what the module needs of OBS: its log, under the
    module's own name, the module's text and version, strings to and from
    C, the video's frame rate and output size, and with them a line's length
    by GTF, the speaker layout of a count of audio channels, the pairing
    of clocks that the stamps use (`clock.rs`), and the tick callback that
    a module's sources share (`ticks.rs`, see
    [The sources' tick callback](#the-sources-tick-callback)). It
    declares `obs_log()` and the version from `src/plugin-support.h`, with
    `bindgen`;
  - `chronotv-plugin` is the plugin, a static library that CMake links into
    `chronotv.dll`. `hook.rs` hooks the frontend's outputs and stamps their
    packets, and `clock_source.rs` is the clock source (see
    [The clock source](#the-clock-source)). `timesync_warning.rs` reports
    the check in OBS, `clock_status.rs` reads the clock for the status bar,
    and `frame_status.rs` the frame's time and its place on the frame grid
    (see [The status bar](#the-status-bar)), and `dialog.rs` shows the
    plugin's warnings over OBS's window. `disciplined_clock.rs` is the
    disciplined clock (see [The frame grid](#the-frame-grid)),
    `receiver_source.rs` the receiver source, and `socket_inheritance.rs`
    keeps libsrt's sockets out of the processes OBS starts (see
    [Receiving](#receiving)). `convert.rs` converts Media Sources to
    receivers (see [Converting Media Sources](#converting-media-sources));
  - `chronotv-msi-ca` is the installer's custom actions, a DLL of their own,
    `chronotv_msi_ca.dll`. Windows Installer loads it as ChronoTV is removed
    too, when the Visual C++ runtime may be gone, so it links the C runtime
    in, with a build of sentry-native of its own;
  - `chronotv-test-card` is the test publisher's test card (see
    [The test publisher](#the-test-publisher)), a static library that CMake
    links into a module of its own, `chronotv-test-card.so`, only where
    `CHRONOTV_TEST_CARD` asks for it (see [Building](#building)). `card.rs`
    runs the card's filtergraph with libavfilter, on a thread of its own,
    and `source.rs` is its source.
- `src/` is the C and C++ that CMake links beside the plugin's crate, into
  `chronotv.dll`: `module.c`, the module libobs loads, which calls the
  crate's `chronotv_plugin_load()` and `chronotv_plugin_unload()`; the
  template's `plugin-support.c.in`, which has a module's name and version
  and `obs_log()`, and which CMake configures; and
  `status-bar.cpp`. The crates call them through declarations that
  `bindgen` reads from their headers (`shell.rs` for the status bar,
  `chronotv-obs` for `plugin-support.h`). `test-card.c` is the test card's
  module, which CMake links with the test card's crate and a
  `plugin-support.c` of its own, configured under the module's name, so that
  its log lines and texts are its own.
- `third_party/` holds other projects' code, as submodules: sentry-native,
  which is built in, and Corrosion (`corrosion-rs/corrosion`, MIT, at
  v0.6), which has cargo build the crates as targets of CMake's build, as
  Parker approved (2026-12-09).
- `docker/` builds on Linux (see [Linux](#linux)): its `Dockerfile` builds
  OBS and the plugin, and the test publisher, whose settings and card are
  `docker/publisher/` (see [The test publisher](#the-test-publisher)).
  `.dockerignore` is at the root, beside the context it trims, where Docker
  and Podman read it.
- `installer/` builds the MSI: a Rust crate on `regulad/fe-msi-kit`, as
  Warlock's and Koala's installers are. Its module docs
  (`installer/src/main.rs`) say how to run it, what it installs where, and
  what it requires; `installer/src/ui.rs` holds its pages. Its Done page
  offers to open OBS after an installation or upgrade, as Parker asked
  (2026-12-10): `Open OBS Studio` (`LAUNCHOBS`), ticked. It starts
  `obs64.exe` from its `bin\64bit` as OBS's own updater does, through
  Windows Installer's own action for an EXE (type 34), not the custom
  actions' DLL, so it sends nothing to Sentry.
- **The Rust is one Cargo workspace,** the root's `Cargo.toml`: the crates
  in `crates/`, and the installer's builder in `installer/`. So one
  `Cargo.lock`, one `rustfmt.toml` and one `deny.toml` hold for all of it,
  and what Cargo builds goes in the root's `target/`, the MSI among it.
- `data/locale/en-US.ini` holds the text the plugin shows: the clock and
  codec warnings, the receiver source's, the status bar's words and
  tooltips, and the clock and receiver sources' names and properties.
- `PRIVACY.md` is the privacy policy: what the plugin and the installer send
  to Sentry, and how to turn it off, as Koala's and Warlock's say for
  theirs. The installer shows it on its Privacy page, installs it beside the
  plugin, and links it from winget's manifests as of the tag. A change to
  what's collected changes it in the same commit, with its effective date.
- **The tests are cargo's,** in the crates, and work without OBS. CTest runs
  them (`test/CMakeLists.txt`), so that one command runs every test there
  is.
  - The crates' own check what is written against fixed bytes, the clock
    check's verdicts, the status bar's levels and figures, the clock
    source's format, the frame grid and the disciplined clock, and the
    installer's builder its tables and pages.
  - `chronotv-diagnostics`'s `tests/end_to_end.rs` runs the diagnostics
    through sentry-native with its own transport, which keeps what would be
    sent, and checks that the host's handlers stay, that a crash and a
    panic are reported, and that nothing identifying leaves;
    `CHRONOTV_SHOW_DIAGNOSTICS=1` prints what it kept.
  - `test/check-ffmpeg.ps1` encodes H.264 and HEVC with B-frames, stamps
    them with `chronotv-stamp-file`, an example of `chronotv-core`, and
    reads every stamp back through FFmpeg's `trace_headers`, with
    `read-stamps.ps1`, which the release test's `sandbox/analyze.ps1` reads
    H.264 and HEVC stamps with too. FFmpeg's `filter_units` passes
    `trace_headers` only the SEI and the parameter sets: it prints every
    syntax element of every NAL unit, and the whole trace of a 129 s
    capture, held in PowerShell, took 59 GB (2026-12-09), against 272 MB
    for the SEI's alone, read a line at a time.
  - `test/check-receive.ps1` has FFmpeg send a stamped stream over SRT, at
    the pace of its stamps, to `chronotv-receive-probe`, an example of the
    receiver's crate. The probe asks for one frame of the grid in each frame
    of its own, a set number of frames behind, as the receiver source does
    in OBS under a clock slide. It decodes on the GPU where it can, as the
    source does by default, and `--software` has it decode in software. The
    check passes when it got the frame it asked for, every time. It
    counts its frames on from the grid's frame as it starts, as OBS counts
    its own: while it read the clock for each, a wake-up a frame late asked
    for one frame twice and skipped the next, which failed a run with 2 of
    its 401 frames missed (2026-12-09). The FFmpeg on `PATH` sends, so it
    has to have libx264 and SRT; the probe runs on the one in obs-deps.
    With each frame, the probe takes the audio due, and says how far each
    block began from the end of the one before; the check's stream has no
    audio. A stream with AAC for it is muxed before it's sent, with the
    video's timestamps set (`-bsf:v setts=ts=N/(30*TB)` at 30 fps) and
    `-max_interleave_delta 0`: raw H.264 has no timestamps, and without both,
    FFmpeg put all the audio after the video. An FFmpeg that sent raw H.264
    with a `lavfi` sine at `-re` stopped sending audio 0.12 s in
    (2026-12-11).
  - `chronotv-timesync-probe`, an example of the clock check's crate, prints
    what the check reads on the computer it runs on, and what the status
    bar would show there. CTest's `timesync-read` runs it, and the release
    test takes it into its sandbox.
- `test/sandbox/` is the release test (see [Scope](#scope)), started by hand
  rather than by CTest or CI, since it needs Windows Sandbox and downloads
  OBS; `run.ps1` says how to run it and what it depends on. A run fails
  where OBS crashed, or had to be killed when it was closed, whatever its
  stream did, and the sandbox copies OBS's crash reports out with its logs
  (`Save-ObsLogs` in `guest.ps1`). OBS's crash dialog says it saves the
  report whatever the answer. Its `analyze.ps1` also says where the
  stamps fell on [the frame grid](#the-frame-grid), as a receiver would
  count them. With `-Receive`, OBS takes a stream in instead
  (`receive.ps1`, `analyze-receive.ps1`; see [Receiving](#receiving)), with
  its clock slid back 8 s (`-Slide`), from FFmpeg: x264's, stamped on the
  grid by `chronotv-stamp-file` (its `grid:` start), and sent at the pace of
  its stamps, as `check-receive.ps1` sends one. It passes where the source
  showed nearly every frame, each within a frame of its turn, and warned of
  nothing. OBS took its own stream in there until the receiver's latency
  went (2026-12-10): a clock slide moves OBS's own stamps as far as its
  frames, so they'd always come as late as the stream takes. And
  with `-Stress`, `obs-websocket` renders the scene on a thread of its own
  again and again, which is how the receiver's deadlock was found (see
  [Receiving](#receiving)). `-Cycles` starts, streams with and closes OBS
  that many times in one sandbox. With `-Convert`, the receiver starts as a
  Media Source, in two scenes, with a crop, a range and a video filter,
  which the conversion in the Tools menu turns into a receiver
  (`Convert-MediaSources` in `receive.ps1`). UI Automation, which Qt's
  widgets answer, opens the `Tools` menu by expanding it: Qt invokes a menu
  bar's item by triggering its action, which opens nothing. The item is
  picked by keys posted to the menu's window, since invoking it through UI
  Automation runs the dialog's modal loop inside that call, and Qt's
  accessibility then answers nothing of the dialog until it closes
  (`Select-ToolsItem` in `guest.ps1`). UI Automation presses the dialog's
  Convert button. An OBS that stops answering
  `obs-websocket` is dumped in full (`Save-Dump` in `guest.ps1`) and killed,
  and fails the run.
  `screenshots.ps1` takes the screenshots in `screenshots/`, in the same
  sandbox: the installer's pages, which it drives through Windows' own
  messages, since Windows Installer's controls offer UI Automation nothing
  to press, the clock source in OBS, and then, with the clock slid back 10 s,
  ChronoTV's settings, the conversion's dialog with the replay operator's
  Media Source unticked, and a converted receiver's properties. It takes the
  clock source's picture once OBS's log says the disciplined clock has held
  its lock for 5 s, so that the status bar shows the frame's place on the
  grid in green (`Wait-Locked` in `shots.ps1`). Both share `host.ps1` on the
  host and `guest.ps1` in the sandbox. The sandbox runs everything elevated,
  a scheduled task asked for a limited token included, so its setup shows no
  UAC shield on Install (2026-12-08).
- **The sandbox runs out of sight,** as Parker asked (2026-12-09), after
  its window covered his screen: on a Win32 desktop that nothing shows
  (`hidden-desktop.ps1`), where `run.ps1` and `screenshots.ps1` start
  themselves again (`Enter-HiddenDesktop` in `host.ps1`). What it rests on
  was found with Windows Sandbox 0.8.114.0, on Windows 11 build 26300
  (2026-12-09):
  - A sandbox's user gets a desktop session only from its window, which
    `wsb connect` opens. `wsb` starts the window's program
    (`WindowsSandboxRemoteSession.exe`), and the first `wsb` command the
    server (`WindowsSandboxServer.exe`), as processes with no desktop
    named, which land on the desktop of what starts them
    (`RemoteSessionHandler` in `wsb.dll` and `GrpcServer.Start` in
    `SandboxCommon.dll`, read from their .NET metadata). Started from the
    hidden desktop, the window opened there, its user was signed in 12 to
    20 s later, and the sandbox drew its screen all the same: a screenshot
    taken in it showed its desktop.
  - Both are packaged apps, whose processes follow a run to its desktop but
    leave its job: ending the job doesn't end them. So a run records the
    sandboxes it starts (`target/sandbox-run.txt`), and what stops it stops
    those, by their IDs (`Stop-HiddenRun`).
  - A server ended while a sandbox runs leaves the sandbox's virtual machine
    running (`vmwp.exe` and `vmmemWindowsSandbox`): a new server doesn't
    list it, and `hcsdiag` ends it only for an administrator. One left so
    was gone 12 minutes later; what ended it wasn't found. So a sandbox is
    stopped through its server (`wsb stop`, which returned in 1.3 s, the
    machine gone), and the server is ended only once it lists none.
  - The server stays for minutes after its last sandbox, one for more than
    8, and the desktop lasts as long as it does. A run ends it, 7 ms after
    which the desktop was gone. A window's program stays when its sandbox
    stops, so it's ended too.
  - A run refuses to start while Windows Sandbox runs, since it couldn't
    tell that server from its own afterward, and over what an earlier run
    left, which `stop.ps1` stops. It ends by checking that the desktop is
    gone, which says that nothing is left on it, as a list of processes
    can't.
  - One window of three never signed its user in, in 120 s, so
    `Connect-Sandbox` closes one that hasn't after a minute, and opens
    another.
  - One sandbox of six couldn't copy its screen: its first screenshot
    failed, `The handle is invalid`, and with it the run (2026-12-09). A
    screenshot of the whole screen is only for whoever reads a run
    afterward, so `Save-Screen` reports a failure and goes on.
- `screenshots/` holds the screenshots that `test/sandbox/screenshots.ps1`
  takes, committed at its root as Parker asked (2026-12-08): the README
  shows `obs-clock.png`, and pages elsewhere, such as the dl30rock post on
  regulad.net, use the rest. A change to what they show takes them again. The
  harness doesn't set the sandbox's display scaling, so a retake's pictures
  can come out another size than the committed ones, as the installer's Clock
  page, committed at 898 x 697, did at 495 x 387: compare the sizes before
  committing a retake.
- `samples/` holds the README's sample recordings of an A/B test of the
  receiver, which Parker recorded, in Git LFS (`.gitattributes`): his MKVs
  with their AAC tracks dropped, the video copied as it was, so every frame
  keeps its stamp (`*.noAudio.mkv`). The README links them: GitHub plays a
  video inline only as an attachment uploaded through its editor, in MP4,
  MOV or WebM, not one from the repository, and these are HEVC in
  Matroska. Git LFS's own hooks aren't installed beside pre-commit's,
  which hold `pre-push`, so an LFS file is pushed with `git lfs push origin
  <branch>` before `git push`. CI's checkout fetches no LFS files.
- `cmake/`, `CMakeLists.txt`, `CMakePresets.json`, `.clang-format`,
  `.gersemirc` and `src/`'s `plugin-support.c.in` and `plugin-support.h`
  come from `obsproject/obs-plugintemplate` at `3e7d7ac`. Changes from it:
  - `ENABLE_FRONTEND_API` is on, in `CMakeLists.txt` and
    `CMakePresets.json`, for `obs_frontend_get_streaming_output()`;
  - `ENABLE_QT` is on, in both, for the status bar, and Qt is `REQUIRED`
    where `CMakeLists.txt` looks for it, so that a missing Qt fails there;
  - the `windows-x64` preset uses Visual Studio 2026 (`Visual Studio 18
    2026`) and Windows SDK 10.0.26100.0, the toolchain on Parker's machine,
    where the template pins Visual Studio 2022 and SDK 10.0.22621. OBS's
    CMake accepts any SDK from 10.0.20348 on
    (`cmake/windows/compilerconfig.cmake`);
  - `CMakeLists.txt` compiles the plugin's C and C++ with `/arch:AVX2`, and
    adds the two builds of sentry-native, Corrosion and the crates it has
    cargo build, FFmpeg's import libraries, the tests, and the
    `CHRONOTV_DIAGNOSTICS` option (see [Building](#building),
    [Diagnostics](#diagnostics) and [Receiving](#receiving));
  - the template's `plugin-main.c` gave way to `module.c`, and the
    placeholder license headers in `src/` are gone;
  - `cmake/common/buildspec_common.cmake` builds OBS with its warnings left
    as warnings, and installs it in a folder for each architecture. It
    builds OBS in `build_bootstrap_<arch>` in its sources: the template's
    `build_<arch>` is a folder that an ARM64 configure of OBS takes for its
    x64 helpers' (OBS's `cmake/windows/architecture.cmake`). It passes OBS's
    configure `ARM64` in the case OBS's check takes, and `QT_HOST_PATH`,
    which `cmake/windows/buildspec.cmake` sets up for a build for another
    architecture (see [Building](#building));
  - `cmake/windows/helpers.cmake` installs the plugin beside its `data`,
    where the template puts it in `bin/64bit` under it (see
    [Scope](#scope)). That's for `cmake --install`: the MSI takes its files
    from the build's folder;
  - `cmake/windows/resources/resource.rc.in` puts a fourth number in the
    DLL's version resource, where the template puts 0, and the version as
    it's written in its text, where the template puts the numbers (see
    [Versioning](#versioning));
  - `src/plugin-support.c.in` gives the plugin the version as it's written,
    `PLUGIN_VERSION`, where the template gives it `project()`'s numbers;
  - its CI (`.github/`) and format scripts (`build-aux/`) weren't taken:
    this project's own workflows and pre-commit replace them (see
    [Pipeline](#pipeline)).
- `cmake/` is marked `linguist-vendored` in `.gitattributes`: Linguist has
  no rule for it, and would count it as this project's CMake.
- **What stays in the root, and why:** `CMakeLists.txt` and
  `CMakePresets.json` (CMake reads them there); `buildspec.json`
  (`cmake/common/bootstrap.cmake` reads it from the source root);
  `.clang-format` and `.gersemirc` (both formatters search upward from each
  file, and they cover `src/`, the crates' C and `cmake/` alike);
  `git-conventional-commits.yaml` (the hook requires it there);
  `.gitmodules` (git reads it there); `Cargo.toml` and `Cargo.lock` (Cargo
  finds a workspace by going up from each member's folder, and `crates/` and
  `installer/` share only the root); `rustfmt.toml` (rustfmt searches upward
  from each file, as the formatters above do); `deny.toml` (beside
  `Cargo.toml`, where `cargo deny` looks for it, as it is in Koala and
  Warlock); `about.toml` (where cargo-about looks for it, beside the
  manifest, and beside `deny.toml`, whose `allow` its `accepted` repeats);
  `.cargo/config.toml` (Cargo reads it from the folder it runs in
  and those above it; it names the folder of obs-deps for
  `ffmpeg-sys-next`, as Koala's names its FFmpeg, see
  [Building](#building)); and
  `PRIVACY.md`, beside `LICENSE.md` and `README.md`, where GitHub shows it
  and the installer and winget's `PrivacyUrl` take it from.
- `.gitignore` is an allowlist, as the template's is. A new top-level file
  or folder needs its own `!` line.
- `.github/` is this project's own, not the template's: `settings.yml`
  holds the repository's description and topics, auto-merge and `master`'s
  protection for the Settings app, which takes everything else from
  `regulad/.github` (`_extends`), and `workflows/` and `dependabot.yml` the
  pipeline (see [Pipeline](#pipeline)).

## Building

- `buildspec.json` pins what the Windows and macOS builds download: OBS's
  sources (from which libobs and `obs-frontend-api` are built), obs-deps and
  Qt 6, which the plugin links for the status bar. JSON can't hold comments,
  so the provenance of its hashes is here:
  - `obs-studio` 33.0.0: SHA-256 of GitHub's tag archives `33.0.0.zip`
    (Windows) and `33.0.0.tar.gz` (macOS), downloaded 2026-12-09 and hashed
    with PowerShell 7's `Get-FileHash -Algorithm SHA256`. The tag points at
    commit `72e86655715d9a25d69ce446aa4dd44ba58e10d2`.
  - `prebuilt` and `qt6` 2026-10-23, with the Qt debug symbols: versions and
    hashes copied from `CMakePresets.json` in `obsproject/obs-studio` at tag
    33.0.0, its `dependencies` preset, where OBS pins them now that it has
    no `buildspec.json`. Its `macos-universal` key is the template's `macos`.
  - The template pins OBS 31.1.1, and its bootstrap built 33.0.0's libobs
    and `obs-frontend-api` as it is (2026-12-09).
  - Windows ARM64's (`windows-arm64`), as Parker decided (2026-12-11):
    `prebuilt`'s, `qt6`'s and its debug symbols' copied from the same
    preset; `obs-studio`'s is the `.zip`'s, as for x64, since the
    bootstrap looks a hash up by platform (`_check_dependencies` in
    `cmake/common/buildspec_common.cmake`).
  - Linux's container build takes the `.tar.gz`'s hash, the `macos` key's,
    from `buildspec.json` itself (`docker/Dockerfile`'s `obs-spec` stage).
- **On Linux, the build is the Dockerfile's,** on Ubuntu 26.04 (see
  [Linux](#linux)): `podman build -f docker/Dockerfile --target plugin .`
  builds OBS 33.0.0 from its sources, then ChronoTV with CMake, its warnings
  as errors, and runs CTest, from the repository's root as the context,
  which `.dockerignore` keeps small. Rust's toolchain is the official
  `rust` image's, by its digest. On amd64, OBS and the plugin are compiled
  for x86-64-v3; on arm64, for the compilers' baseline. CMake's Linux path
  takes FFmpeg from `pkg-config`, and gives `ffmpeg-sys-next` a folder of its
  own of links to its headers and libraries, since a distribution's
  multiarch layout has no one folder with both, and Cargo would otherwise
  take `.cargo/config.toml`'s.
  - GNU `ld` looks in a static library only for what's still missing as it
    gets to it, so the Rust's static library has to come before
    `plugin-support`, which defines the `obs_log()` it calls:
    `corrosion_link_libraries` makes the one depend on the other. Without
    it, `chronotv.so` didn't load: `undefined symbol: obs_log`.
  - The `plugin` stage configures with `-DCHRONOTV_TEST_CARD=ON`, which
    builds the test publisher's test card too, a module that links
    libavfilter, and which the `release` stage leaves out (see
    [The test publisher](#the-test-publisher)). Corrosion has cargo build
    each crate in a run of its own (`cargo rustc --package`), and Cargo
    merges a dependency's features only across what one run builds, so
    `chronotv.so` doesn't link libavfilter. `cargo test --workspace` and
    Clippy take every crate in one run, so there `ffmpeg-sys-next` reads
    libavfilter's headers and links it, on Windows too, where obs-deps has
    both.
- `git submodule update --init` first, for sentry-native and Corrosion,
  without `--recursive`: sentry-native's own submodules are for backends the
  build doesn't use.
- `cmake --preset windows-x64`, then `cmake --build --preset windows-x64`.
  The first configure downloads the pinned dependencies into `.deps/` and
  builds libobs and `obs-frontend-api` from OBS's sources there, and
  installs them in `.deps/obs-studio-install-<arch>`, a folder for each
  architecture, where the template installs them in `.deps` itself, so
  that one checkout builds for both.
- **Windows on ARM64 is cross-compiled on x64,** as Parker decided
  (2026-12-12): `cmake --preset windows-arm64`, into `build_arm64`, with
  Visual Studio's ARM64 build tools and Rust's `aarch64-pc-windows-msvc`
  target, which regulad/dotfiles installs. Qt's code generators have to
  run on the computer that builds, so the bootstrap also downloads x64's Qt,
  by its `windows-x64` hash, and names it `QT_HOST_PATH`, for the plugin's
  configure and OBS's alike (`_chronotv_qt_host_tools` in
  `cmake/windows/buildspec.cmake`), as OBS's own bootstrap does
  (`_handle_qt_cross_compile`). OBS's ARM64 Qt was built on ARM64, not
  cross-compiled, so Qt takes its tools from `QT_HOST_PATH` only with
  `QT_REQUIRE_HOST_PATH_CHECK` set, which the bootstrap sets too: without
  it, CMake's `AUTOMOC` ran ARM64's `moc.exe` on x64 (2026-12-11). Nothing built for
  ARM64 runs on x64, so its tests are the x64 build's: the code is the same.
  - On ARM64, libobs's `util/sse-intrin.h` takes SSE from SIMDe, whose
    `simde_mm_sfence` calls C11's `atomic_thread_fence` without including
    `<stdatomic.h>` where clang reads it for MSVC's ABI, as `bindgen` does,
    so `chronotv-obs-sys`'s `build.rs` includes it first for that target.
    MSVC itself never reaches that branch.
  - Both DLLs built for ARM64 (`0xAA64`), and the plugin imports the same
    DLLs as on x64, FFmpeg's by the same names (`dumpbin /dependents`,
    2026-12-11).
- **CMake's build has cargo build the crates,** through Corrosion
  (`corrosion_import_crate` in `CMakeLists.txt`), in a folder of cargo's
  under the build's, and puts `chronotv_plugin.lib` and
  `chronotv_msi_ca.dll` beside the rest. So the build needs a Rust toolchain
  (stable, 1.100.1 on Parker's machine) and libclang, which `bindgen` reads
  OBS's and sentry-native's headers with, and found in `C:\Program
  Files\LLVM` there. CMake tells the crates' build scripts where OBS's
  headers and each build of sentry-native are (`CHRONOTV_OBS_INCLUDE`,
  `CHRONOTV_SENTRY_LIB_DIR`). Cargo by hand, from the root and into
  `target/`, takes them from where the `windows-x64` preset leaves them, so
  CMake's build comes first.
- **The receiver's crate is built on the FFmpeg in obs-deps** (see
  [Receiving](#receiving)): `ffmpeg-sys-next`'s build script takes its
  folder from `FFMPEG_DIR`, reads its headers with `bindgen` and links its
  import libraries. `.cargo/config.toml` sets `FFMPEG_DIR` for cargo by
  hand, to the folder in `.deps` that `buildspec.json`'s `prebuilt` names,
  and CMake sets it for the plugin's crate, and the test card's, and links
  `chronotv.dll` to its import libraries.
  Both move with `prebuilt`. What's built on it loads FFmpeg's DLLs as it
  starts, so the crate's tests and its probe need that folder's `bin` on
  `PATH`: CTest puts it there, and `cargo test` by hand needs it put there.
- OBS builds itself with warnings as errors
  (`cmake/common/compiler_common.cmake` in its sources), and compilers newer
  than its release warn in it: MSVC 14.52 (Visual Studio 18.12, on GitHub's
  `windows-2025` image) gave C4244 at `libobs/obs-properties.c:1252` in OBS
  31.0, where 14.50 (Visual Studio 18.5) gave nothing (2026-12-04), and the
  bootstrap hides OBS's build output. libobs is built only to link
  against, so the bootstrap configures OBS with
  `CMAKE_COMPILE_WARNING_AS_ERROR` off (`_setup_obs_studio` in
  `cmake/common/buildspec_common.cmake`). The plugin's own warnings stay
  errors in the `windows-ci-x64` preset.
- Tests, after the build: `ctest --test-dir build_x64 -C RelWithDebInfo`,
  which runs `cargo test --workspace` and the rest (see
  [Where things are](#where-things-are)). The FFmpeg check requires
  PowerShell 7, and FFmpeg with libx264 and libx265 on `PATH`; without
  FFmpeg, CTest reports it as skipped.
- The plugin is compiled for x86-64-v3: its Rust with
  `-Ctarget-cpu=x86-64-v3`, and its C and C++ with `/arch:AVX2`. MSVC has no
  switch named for x86-64-v3, and `/arch:AVX2` is its nearest level: AVX2
  and FMA, and BMI where the compiler chooses (Microsoft's `/arch (x64)`
  reference). Not every CPU that Windows 11 supports has AVX2: some Intel
  Celeron and Pentium models on its list lack it, such as Gemini Lake's
  Celeron N4000. On such a CPU the plugin can crash OBS with an illegal
  instruction, so the MSI won't install there, as Parker decided: before
  its launch conditions, its custom actions ask
  `IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE)`. On an Arm
  PC, they'd get the answer for the processor that Windows' x64 emulation
  shows them, which has AVX2 from Windows 11 24H2 on (Microsoft Learn,
  "Adjust emulation settings on Arm"). So they also ask `IsWow64Process2`
  for the PC's own, and the x64 MSI refuses anything but x86-64 (see
  [Scope](#scope)), with only that reason on an Arm PC, which it sends to
  the ARM64 MSI. Arm hardware wasn't
  at hand to try it on. They're compiled without either flag, so that they
  run on such a CPU too. In their DLL, only the static C runtime's `log10`,
  `memcpy`, `memset`, `wcslen`, `wcsnlen` and `strnlen` have AVX code, which
  they pick only after checking the CPU themselves (`dumpbin /disasm`,
  2026-12-09). A plugin copied into OBS by hand isn't checked.
- The MSI, after the CMake build: `cargo run -p chronotv-msi`, which writes
  `target/msi/ChronoTV-<version>-x64.msi`, or with `--arch arm64`, from
  `build_arm64`, `ChronoTV-<version>-arm64.msi`. The ARM64 package's
  template is `Arm64;1033`, so Windows Installer installs it only on an Arm
  PC, and it has no processor's launch conditions of its own; it checks
  ARM64's Visual C++ runtime, and winget's manifests give each package its
  own (`fe-msi-kit` 0.6's `launch_condition_for` and `dependency_for`).
  `cargo test -p chronotv-msi`
  checks its tables and pages, and the notices. Both need `cargo-about` on `PATH`
  (see [Diagnostics](#diagnostics)).
- The plugin links the Visual C++ runtime's DLL, so the MSI requires the
  runtime of the toolset that built it, 14.50 for Visual Studio 2026, and
  refuses to install without it, saying what to install. An operator's PC
  with OBS installed was refused this way (Sentry, 2026-12-06). Parker
  decided to keep it a prerequisite (2026-12-06), rather than link Visual
  C++'s part in, as Koala's camera DLL does: the refusal says what's
  missing, and operators install it.
- A build doesn't replace an installed build of the same version: Windows
  Installer keeps an existing file of equal version (`Existing file is of an
  equal version` in its log), and `RemoveExistingProducts` runs after the
  new files are in. Uninstall the old build first, or reinstall with
  `msiexec /fa`. A release raises the version, so its upgrade replaces the
  files. Found when the MSI was installed over a build copied in by hand
  (2026-12-05).
- Formatters, at the versions OBS's own tooling requires: clang-format
  19.1.1 exactly (`build-aux/.run-format.zsh` in the template refuses any
  other) and gersemi 0.21.0 (what `obsproject/homebrew-tools` installs).
  The Rust goes through `cargo fmt`, `cargo clippy` and `cargo deny`, as
  Koala's and Warlock's does. Clippy builds the workspace's build scripts,
  which read what CMake's configure and build leave: OBS's headers in
  `.deps`, which libobs's bindings are generated from, and sentry-native's
  library.

## Linux

- **The plugin is the same code on Linux,** as `chronotv.so`, built against
  OBS 33.0.0 from its sources in a container (`docker/Dockerfile`'s `obs`
  and `plugin` stages; see [Building](#building)). Where Windows has an API
  of its own, a module of the same calls stands in (`lib.rs` in the plugin's
  crate):
  - **The disciplined clock** stands in for `CLOCK_MONOTONIC` in libobs's
    calls of `clock_gettime`, in the global offset table of `libobs.so`, and
    passes any other clock through (`disciplined_clock.rs`; `elf.rs` in
    `chronotv-imports`). libobs reads `CLOCK_MONOTONIC` only in
    `os_gettime_ns()`, its one other call reads `CLOCK_REALTIME`, and it
    sleeps for a span, never until a time (`libobs/util/platform-nix.c` and
    `util/threading-posix.c`, OBS 33.0.0). `plt-rs` finds the entries, each
    `GLOB_DAT` and `JUMP_SLOT` for the function, and an entry is written
    with its page made writable for the moment, and given back the
    protection `/proc/self/maps` says it had. In the test publisher, it
    locked within 2 to 15 s of OBS starting, as on Windows (2026-12-12).
  - **The clock source** draws with OBS's Text (FreeType 2),
    `text_ft2_source_v2`, in Liberation Mono, which has Courier New's
    metrics (`clock_source.rs`). Its format goes through glibc's
    `strftime_l` in the `"C"` locale, with Microsoft's `#` flag, which drops
    a number's leading zeros, made glibc's `-` (`linux.rs` in
    `chronotv-clock-format`).
  - **The warnings** are Qt's message box, over OBS's window, which doesn't
    wait (`src/warning-dialog.cpp`).
  - **Windows' alone:** the diagnostics, sentry-native's Windows build
    behind C's `__try`, so Linux sends nothing (`diagnostics.rs`, which
    only stops a panic at its entry point and logs it); the clock check and
    its figures in the status bar, which read Windows Time, so the clock
    isn't checked, and the log says so once (`unchecked_clock.rs`); and
    keeping libsrt's sockets out of the processes OBS starts, Windows'
    handle inheritance's bug (`socket_inheritance.rs`).
- **OBS 33.0.0 needs Ubuntu 26.04 to build from its packages:** its libobs,
  frontend and media playback require FFmpeg 8.0, and obs-outputs mbedTLS 3,
  where 24.04 has FFmpeg 6.1.1 and mbedTLS 2.28.8. OBS's own CI builds
  Ubuntu on `ubuntu-26.04` (`.github/workflows/build-project.yaml`). So the
  plugin is built there, against 26.04's FFmpeg 8.0.1, which `ffmpeg-next`
  8.1.0 builds against, and its Qt 6.10.
- **libsrt is 26.04's GnuTLS build,** which Ubuntu's FFmpeg links, so that
  OBS's SRT output and FFmpeg's `srt://` share one libsrt: with the OpenSSL
  build that OBS's CI installs, both were loaded in one process. OBS's
  finder looks only for `libsrt.so`, so the `obs` stage names
  `srt-gnutls`.
- **A user installs it in OBS's plugin folder,**
  `$XDG_DATA_HOME/obs-studio/plugins/chronotv/`, which is
  `~/.local/share/obs-studio/plugins/chronotv/` by default, `chronotv.so`
  beside `data`, where OBS 33 looks first for a user's plugins
  (`PluginModuleLoader_Linux.cpp` in OBS's `frontend/plugin-manager`).
  `~/.config/obs-studio/plugins/<name>/bin/64bit/` is the legacy folder,
  which 33 still loads from, as on Windows (see [Scope](#scope)). The
  release's tarball unpacks into the first (see [Pipeline](#pipeline)).

## The test publisher

- **`docker/Dockerfile`'s `publisher` target is OBS with ChronoTV,
  streaming a test card,** as Parker asked (2026-12-11): 1080p at 59.94 fps
  (`60000/1001`), x264 at 12 Mbit/s, and 48 kHz stereo AAC, over SRT as a
  listener on `9000/udp`, from as soon as OBS has loaded, under Xvfb with
  Mesa's software OpenGL. Its settings are `docker/publisher/`: the
  profile, the user settings, which skip the first-run wizard and the
  preview, and the scene collection.
- **Each release publishes its image** as `ghcr.io/regulad/chronotv-publisher`,
  tagged with the version, as `33.2026.12.12`, and `latest`, for
  `linux/amd64` and `linux/arm64` (see [Pipeline](#pipeline)). The amd64
  image is compiled for x86-64-v3, as the plugin is, but labeled plain
  `linux/amd64`, as Parker decided: neither Docker nor Podman picks a
  `linux/amd64/v3` image unless asked for it. `DefaultSpec` in
  `containerd/platforms` leaves amd64's variant empty, and `WantedPlatforms`
  in containers/image knows no amd64 variants.
- **BuildKit gives a folder that a COPY makes the COPY's `--chmod`**
  ([`moby/buildkit#5943`](https://github.com/moby/buildkit/issues/5943)),
  where Podman's builder makes it 755. So 33.2026.12.12's image, which CI
  built, had OBS's settings folders and the script's at 644, which OBS's
  user couldn't open, and its entry point failed at once. The `publisher`
  stage makes those folders first, with their modes and owners, and Check
  runs the image (see [Pipeline](#pipeline)).
- **The card is ChronoTV's own, and very non-standard,** for checking by eye,
  not for measuring with instruments, as Parker asked the README to say
  (2026-12-11). It's FFmpeg's `avsynctest`, a flash and a beep every 180
  frames with a runner and readouts, with SMPTE RP 219's HD bars, but for their
  bottom row, below the runner, OBS's own action-safe and title-safe guides
  (3.5% and 5%, `display-helpers.hpp`), and the ChronoTV Clock in the band
  above the flash, as Parker laid it out. It's dedicated to the public
  domain, as he asked of it (CC0 1.0).
- **The ChronoTV Test Card plays it** (`chronotv_test_card`, in
  `crates/chronotv-test-card`), a source in a module of its own,
  `chronotv-test-card.so`, which only the image builds
  (`CHRONOTV_TEST_CARD`), so that the plugin that's released never carries
  it. libavfilter runs the card's filtergraph (`card.lavfi`, which the
  `publisher` stage puts on one line in the scene collection's `graph`)
  live, inside OBS, so it never loops, and has no seam, on a thread of its
  own that keeps a few frames ahead.
- **Every publisher shows the same frame of the card at the same instant,**
  as Parker asked. The card repeats itself every 180 frames (the source's
  `cycle`). The frame OBS is about to render is frame `n` of the grid, by
  the stamps' pairing of clocks, the clock slide included, and it shows the
  card's frame of the same place in its cycle, `n mod 180` (`cycle.rs` in
  `chronotv-core`). As the card starts, the source drops the frames whose
  turn has passed, and keeps the frame before until the next one's turn. A
  frame OBS skips is skipped, and one it renders twice holds. The Media
  Source played the card from whenever it opened it, so publishers' flashes
  and runners were apart though their clocks agreed. In three publishers
  started 7 and 11 s apart, all 10 flashes of each in 30 s came at frames of
  the grid that are multiples of 180. In all 1,798 frames of the grid that
  the three streams had in common, the runner's marker was at the same place
  in each (2026-12-13).
- **Where the card's thread falls behind, OBS holds its last picture** until
  the thread has caught up, and the card goes on in step. The audio of the
  frames whose pictures it skips is still heard, up to 100 ms late, so that
  the audio has no gap (`card.rs`). libobs closes a gap of under 70 ms in an
  asynchronous source's audio by moving what follows it earlier. Without
  that, a hold of 3 frames moved the beep 50 ms before its flash for the
  rest of the run. With it, a publisher's CPU was throttled three times, so
  that the card held its picture in 663 of 2,699 frames. Its beep stayed
  within 0.5 ms of where it was against its flash at 10 flashes of 11, and
  came 21 ms earlier at the other (2026-12-13). A longer gap stays a gap.
- **The card is made at 60 frames a second, and played at OBS's 59.94,**
  one frame of it in each of OBS's, as Parker decided, since at 59.94,
  `avsynctest` doesn't repeat itself in 180 frames. It flashes at the frame
  nearest each third second of its own time, and its marker steps by frames
  from the nearest whole second (`src_avsynctest.c`). So at `60000/1001`,
  its flashes came 180 or 179 frames apart, at frames 180, 360, 539, 719 and
  so on. Its runner was somewhere else 180 frames later in 183 frames of
  1,320: it repeats itself only every 180,000 frames, 3,003 s. At 60, it
  flashes every 180 frames, and its runner repeats with it. What that
  costs, all of it slight:
  - its readouts say `FPS: 60/1`, and its `SEC` runs 0.1% slow, reading
    `3.000` at 3.003 s;
  - its beep plays at 799.2 Hz, not 800 Hz: each frame's 800 samples go to
    OBS at 47,952 Hz, 800 times OBS's frames a second, rounded, which OBS
    resamples to 48 kHz (`source.rs`).
- **The safe-area guides are drawn as four thin filled boxes each,** not
  one outlined box. FFmpeg's `drawbox` visits every pixel inside a box to
  draw its edge, which cost 5.3 ms of the card's 6.6 ms a frame. The thin
  boxes give the same pixels, and the card then takes 1.6 ms a frame
  (FFmpeg 9.1's `framemd5`, on Parker's machine, 2026-12-13), so its thread
  catches up four times as fast where it falls behind.
- **Over SRT from Windows to Podman in WSL, the receiver's probe got every
  frame it asked for,** 1,618 of them, 180 frames behind the grid, each the
  one asked for, and 27.5 s of audio, each block within 6 us of the end of
  the one before; the frames came 1.67 to 1.73 s before their turn
  (2026-12-12).
- **The entry point starts Xvfb itself** (`docker/publisher/entrypoint.sh`):
  `xvfb-run` waits for Xvfb's `SIGUSR1`, which never came with it as the
  container's first process. It also clears OBS's crash sentinel, since OBS
  asks whether to start in safe mode after a run that didn't shut down
  cleanly, and nobody can answer, and Xvfb's lock and socket, which a
  container started again keeps from its last run: with them, Xvfb didn't
  start, OBS found the stale socket and no server, and crashed
  (2026-12-12). OBS saves and quits on `SIGTERM`
  (`OBSApp::processSigTerm`), but took longer than `podman stop`'s 10 s to
  end, twice, so Podman killed it (2026-12-12).
- **It needs a GPU,** as the README says how to give it one. In software
  (Mesa's llvmpipe), OBS lagged on 25 to 48% of its frames at 1080p59.94,
  the container took 10.5 of 32 cores, the card's clock changed on only 246
  of 429 frames, and the stream backed up until a receiver under a 10 s
  slide got its frames late (2026-12-12). In WSL, with `/dev/dxg`, WSL's
  libraries and `GALLIUM_DRIVER=d3d12`, OBS rendered on the Radeon through
  Mesa's d3d12 driver, and the clock changed on all 361 frames captured.
- **The entry point chooses the encoder** (`entrypoint.sh`): OBS's
  `ffmpeg_vaapi` where `vainfo` shows H.264 encoding on
  `/dev/dri/renderD128`, as Parker asked (2026-12-12), and `obs_x264`
  otherwise, writing the profile's `Encoder` and `streamEncoder.json`. OBS
  registers its VA-API encoders only where they work (`obs-ffmpeg.c`), and a
  profile naming one it hasn't fails to stream. The profile is Advanced,
  since Simple has no VA-API encoder on Linux. In WSL, Mesa 26.2.4's VA-API
  driver for d3d12 failed to start (`vaInitialize`: resource allocation
  failed), and with `LIBVA_DRIVER_NAME=d3d12`, OBS's own probe of it
  aborted OBS (`malloc(): invalid size (unsorted)`), so WSL encodes with
  x264. VA-API on a Linux host's GPU (Mesa's radeonsi) hasn't been tried.
- **AMD's driver for WSL breaks Direct3D 12's video,** which the README
  warns of: asked for the video device, `amdxc64.so` loads
  `libamdenc64.so` from the driver store, which uses `libstdc++` without
  linking it, and then corrupts the heap of the program it's loaded in,
  Mesa or not (`microsoft/WSL#41733`, and Mesa's work item 16456). With
  `LIBVA_DRIVER_NAME=d3d12`, `vainfo` aborted in the image
  (`malloc(): corrupted top size`), on the Radeon 8060S with AMD's driver
  32.0.31032.1003, whose `libamdenc64.so` links no `libstdc++`. Encoding
  through Direct3D 12 in WSL has also crashed the GPU's driver on the
  Windows side, on Parker's AMD GPU with FFmpeg, as `microsoft/wslg#1458`
  reports on Intel's.
- **The image carries every VA-API driver Ubuntu 26.04 ships,** as Parker
  asked (2026-12-12), for whatever GPU it's deployed on, his own an AMD
  one: `va-driver-all`, Mesa's (in `mesa-libgallium`), NVIDIA's, which only
  decodes, and on amd64, Intel's, which Ubuntu builds for amd64 alone, the
  more capable of each pair (`intel-media-va-driver-non-free`,
  `i965-va-driver-shaders`).
- **A Lua script starts the stream again a second after it stops**
  (`docker/publisher/restart-stream.lua`), so that the listener takes the
  next caller, as OBS's own reconnecting doesn't always: OBS's SRT output
  reconnects only where the caller's connection broke (`SRTS_BROKEN` or
  `SRTS_NONEXIST`). A caller that hung up within a second of calling, as
  the receiver's probe did, left the output failing with `Invalid socket
  ID`, as did 1 or 2 in 100 that called for longer, and OBS stopped
  streaming for good (`write_thread` in `obs-ffmpeg-mpegts.c`, OBS 33.0.0).
  OBS reports a stream stopped before its output has deactivated, and
  doesn't start one whose output is still active, so the script also waits
  until the output has deactivated, by `obs_output_active`:
  `obs_frontend_streaming_active` turns false at the output's stop signal,
  before then. The scene collection loads it (its `modules`,
  `scripts-tool`, which `frontend-tools` reads), so the `obs` stage builds
  OBS with Lua scripting.
- **The same script reconnects the stream in libobs's place** where a
  caller's connection broke. libobs retries the output once, `RetryDelay`
  after the connection broke, and a retry made before the output has
  deactivated fails without a stop, so the output reconnects for good
  ([`obsproject/obs-studio#14326`](https://github.com/obsproject/obs-studio/issues/14326),
  OBS 33.0.0). So the profile's `RetryDelay` is 30 s (`basic.ini`), and
  once the output has deactivated (its `deactivate` signal), the script
  stops the stream, which cancels libobs's retry, and starts it again a
  second later. A stream stopped while its output listens for a caller
  stops only once someone calls
  ([`obsproject/obs-studio#12250`](https://github.com/obsproject/obs-studio/issues/12250)),
  so where the output deactivates within `MARGIN_NS` of libobs's retry,
  the script leaves the stream to that retry. The script's stop also frees
  the packets that the broken connection left queued, which libobs's own
  retry writes to the next caller ahead of the stream's header, crashing
  OBS
  ([`obsproject/obs-studio#14327`](https://github.com/obsproject/obs-studio/issues/14327),
  OBS 33.0.0). Where OBS stops the output rather than reconnecting it, the
  script starts it again without that stop.

## Pipeline

- `.github/workflows/check.yml` checks every pull request and every push to
  `master`: the hooks over the whole tree, but for Clippy; the
  `windows-ci-x64` preset's build, in which cargo builds the crates; the
  tests, through CTest, the FFmpeg check and the receiver's among them;
  Clippy, which needs that build (see [Building](#building)); and the
  installer's package. The FFmpeg it downloads for those two checks has to
  have libx264, libx265 and SRT: the Tools step fails, naming what's
  missing, before a check could fail for want of it.
  LTeX+ and Codebook are skipped (`SKIP=ltex-plus,codebook`): CI doesn't
  have the settings they run with.
  - Linux's jobs, `Linux (amd64)` and `Linux (arm64)`, build
    `docker/Dockerfile`'s `publisher`, and with it the plugin and its
    tests, on each architecture's own runner (`ubuntu-24.04` and
    `ubuntu-24.04-arm`), and run the image until OBS has loaded
    `restart-stream.lua` and started the stream, which ChronoTV logs
    (`stamping the stream`). Their layers go to GitHub Actions' cache, a scope
    for each architecture, which only `master` saves:
    `publisher-linux-amd64` and `publisher-linux-arm64`, named as
    `docker/github-builder` names them, so that the image's job in
    `build.yml` reads them too. BuildKit's cache keys include the platform,
    so both name it as that job does. `master` requires them, as it does
    `Hooks and tests`.
  - `Windows (arm64)` builds the `windows-ci-arm64` preset, cross-compiled
    on `windows-2025`, and packages it. Nothing it builds runs there, so the
    tests are `Hooks and tests`'s. Its `.deps` is a cache of its own.
    `master` requires it too.
- `.github/workflows/build.yml` builds, signs and packages, as Warlock's and
  Koala's `build.yml` do. Releases sign everything: Azure Artifact Signing
  signs every binary built here, the plugin DLL and the installer's
  custom-action DLL, before they're packaged, and then the MSI, for x64 and
  for ARM64 alike, in a job for each. Smart App Control blocks unsigned code,
  a DLL that OBS loads included (see [Keeping the clock
  accurate](#keeping-the-clock-accurate)). The MSI's check exports the
  custom-action DLL from its `Binary` table and its cabinet with the
  Windows SDK's `msidb.exe`, whose `-x` writes a stream into the folder it
  runs in, and unpacks the plugin from the cabinet with `expand.exe`: an
  administrative install (`msiexec /a`) would refuse the ARM64 package on
  x64.
  - A run started by hand signs from the `testing` environment, with a test
    certificate, `CN=Parker Wahle(TEST ONLY)`, which Windows doesn't trust.
    A `v*` tag signs from `release` and publishes a GitHub release with the
    two packages, winget's manifests, which list both, and Linux's tarballs, the
    annotated tag's message as its notes. The tag names `buildspec.json`'s version:
    `v33.2026.12.10` for `ChronoTV-33.2026.12.10-x64.msi` (see
    [Versioning](#versioning)).
  - Linux's tarballs, `ChronoTV-<version>-linux-x86_64.tar.xz` and
    `-linux-aarch64.tar.xz`, hold the folder `chronotv/` that a user's
    plugin folder takes (see [Linux](#linux)): the Dockerfile's `release`
    stage, built on each architecture's own runner, with `LICENSE.md`,
    `PRIVACY.md`, and Linux's third-party notices (see
    [Diagnostics](#diagnostics)). An artifact keeps no file modes, so the
    job that packs them sets them. Nothing on Linux is signed.
  - A tag also publishes the test publisher's image (see [The test
    publisher](#the-test-publisher)), through `docker/github-builder`'s
    reusable workflow, as `regulad/aameterd`'s image is published: each
    architecture on its own runner, with its provenance signed through
    Sigstore. That job builds, and holds `packages: write` and
    `id-token: write`, but the Dockerfile's steps run in BuildKit's
    containers, which get neither the token nor the credentials, and the
    signing account's federated credentials trust only the `release` and
    `testing` environments, which that job doesn't run in (homelab's
    `tofu/azure/chronotv.tf`). A run started by hand builds the image
    without pushing it. The release doesn't wait for it.
  - `master`'s `build.yml` doesn't submit the manifests to winget (#1). The
    `winget-pipeline` branch's does, as regubot, with Komac, as Koala's and
    Warlock's do.
  - A tag's build has the Sentry DSNs built in. Its debug files go to
    Sentry from a job of their own, and once the release is published,
    another makes it a release in Sentry, with its commits and a `deploy`
    (Sentry's term) to `production`, as Warlock's `build.yml` does (see
    [Diagnostics](#diagnostics)). Both take `SENTRY_AUTH_TOKEN` from the
    `release` environment.
- Both run on `windows-2025`, which has had Visual Studio 2026 since June
  2026 (actions/runner-images#14016), as the presets' generator needs.
- Only Check on `master` saves the caches; pull requests and Build read
  them: `.deps`, Cargo's (rust-cache), the hooks' environments, and
  cargo-deny, cargo-about and FFmpeg. The image's job is the exception:
  `docker/github-builder` saves the layers it built, which only that tag's
  runs can read. `.deps` is 1.1 GB compressed, 3 GB on disk, half of
  it the second copy of obs-deps and Qt that OBS's own configure downloads
  into its sources. It saves little: the template's bootstrap configures
  OBS and builds libobs and `obs-frontend-api` again on every fresh
  configure. Restoring it and configuring took 53 to 54 seconds, against 67
  to 98 without it (six runs, 2026-12-04).
- `.github/dependabot.yml` updates the workspace's crates, the actions, the
  hooks, sentry-native (see [Diagnostics](#diagnostics)) and Corrosion
  weekly, after two weeks, as Koala's and Warlock's does. What `buildspec.json` pins and
  the tools the workflows download by hash are moved by hand, and so are
  clang-format and gersemi, which follow OBS's tooling.
- **Dependabot's minor and patch updates of the crates merge by themselves
  once Check passes,** and so do its security updates, as Koala's and
  Warlock's updates do (#3): `.github/workflows/dependabot-auto-merge.yml`
  turns on GitHub's auto-merge for them, with the `DEPENDABOT_MERGE_TOKEN`
  Dependabot secret, from homelab's `tofu/github`. `master`
  requires Check's job, `Hooks and tests` (`settings.yml`), and the workflow
  refuses to turn auto-merge on where it doesn't, which would merge
  unchecked. GitHub Actions, hook and submodule updates and major updates
  wait for Parker.

## Versioning

- **The version is OBS's major version and the release's date,** as
  `33.2026.12.10`, in `buildspec.json`, as Parker decided (2026-12-10).
  ChronoTV has no API of its own: OBS calls it through OBS's own module API,
  nothing calls it, and what it writes is MISB ST 0604 and ST 0603's and
  SMPTE ST 2059-1's, which carry their own revisions. So it takes its
  release's date, as Koala does, under Parker's rule for a plugin with no
  API of its own.
  - **OBS's major comes first,** the OBS it's built against
    (`buildspec.json`'s `obs-studio`), and the oldest it runs on. It's
    always a major's first release, X.0.0, as Parker decided, so that the
    major alone says which: libobs refuses a plugin built against a newer
    minor too (see [Scope](#scope)). A test holds the two equal
    (`installer/src/main.rs`).
  - **A change to what the plugin writes** that a reader built for the old
    stamps would misread is called out in the release's notes, since no
    number says so.
  - **A later release of the same day takes `_1`, then `_2`,** as
    `33.2026.12.10_1`, by Parker's rule for date versions, as he decided.
    It goes up to `_9`, all the package's `ProductVersion` has room for
    (below).
- **The same string everywhere:** the tag, `v33.2026.12.10_1`; the package,
  `ChronoTV-33.2026.12.10_1-x64.msi`, and Linux's tarballs; Sentry's release,
  `chronotv@33.2026.12.10_1`; OBS's log; OBS's title bar; and the DLL's
  version resource, as its `FileVersion` and `ProductVersion` text. Three
  places can't take it as it's written:
  - The DLL's version resource holds four numbers too, which Windows
    Installer compares to decide whether to replace an installed DLL. It
    leaves one of an equal version in place. So they rise with every
    release: OBS's major, the year, the month times 100 plus the day, and
    the later release's number, as `33.2026.1210.1` (`CMakeLists.txt`,
    before `project()`, which takes only numbers). The first date's,
    `33.2026.12.10`, is below them all.
  - Windows Installer can't hold a year in its version, so the package's
    `ProductVersion` is `33.26.12101` (`date_product_version` in
    `fe-msi-kit`): the major, the year less 2000, and the month times 100
    plus the day, times 10, plus the later release's number. Settings'
    installed apps show it. The first date's recorded `33.26.1210`, below
    them all, and 0.2.0's is below that. The version itself is the
    package's `ChronoTVVersion` property, which the installer reads from
    the DLL's `ProductVersion` text.
  - winget ranks `10_1` below `10`, as it ranks a pre-release, so its
    manifests carry `33.2026.12.10.1` (`date_package_version` in
    `fe-msi-kit`), as Koala's manifests do.
- **OBS's title bar shows it after OBS's own,** as Parker asked
  (2026-12-10): `OBS 33.0.3 - ChronoTV 33.2026.12.10 - Profile: ... -
  Scenes: ...` (`src/title-bar.cpp`). OBS's frontend API has nothing for the
  title, so it goes through Qt, as the status bar does, and OBS sets its
  title again whenever the profile or the scene collection changes
  (`OBSBasic::UpdateTitleBar` in 33.0.0's
  `frontend/widgets/OBSBasic.cpp`): a filter on the window's events puts
  the version back each time. A title laid out otherwise gets it at its
  end.

## Commits

Conventional commits: `<type>(<scope>): <summary>`. The scope is the area
changed: `sei`, `plugin`, `installer` (`installer/` and
`crates/chronotv-msi-ca`),
`test`, `cmake`, `buildspec`, `pre-commit`, `github` for `.github/`,
`agents` for this file, or `readme`. The types are
`git-conventional-commits.yaml`'s, which has no `ci`: a change to the
pipeline is `build`.

## License

AGPL-3.0-or-later. OBS is GPL-2.0-or-later, so the plugin can link it. The
template's files in `src/` are GPL-2.0-or-later too; its `cmake/` files
build the plugin and aren't part of it.
