# ChronoTV for OBS privacy policy

*Effective 11 December 2026. Publisher: Parker Wahle, regulad@regulad.xyz.*

ChronoTV is a plugin for OBS Studio. It writes into the video OBS streams and records the time at which OBS made each frame, by this computer's clock, so that streams from several computers can be lined up. It comes as two programs: the plugin, which OBS runs, and its installer.

## The video goes only where OBS sends it

ChronoTV reads the video OBS encodes only to add the time to each frame. It doesn't keep the video or send it anywhere else. The time it adds goes with the stream or the recording, so whoever receives the stream, or has the recording, can read when OBS made each frame.

## Diagnostics

To find and fix problems, ChronoTV's releases for Windows send crash reports and diagnostics (a build of ChronoTV from its source code sends none, and ChronoTV on Linux sends nothing at all) to Sentry (Functional Software, Inc., sentry.io), a service that stores them on our behalf, in the United States:

- **Errors and crash reports:** what went wrong and where in ChronoTV's code, with the warnings that came before, during a stream its codec and which of OBS's encoders made the video, and the names (not the folders) of the program files that were loaded. A crash is reported only if it happens while OBS or the installer is running ChronoTV's code: the plugin's the next time OBS starts, the installer's at its next step or the next time it runs. Crashes elsewhere in OBS, or in its other plugins, aren't.
- **Usage statistics:** when OBS loads and unloads the plugin, and each stream, recording, and replay buffer it stamps: when it started and stopped, the kind of output (such as SRT, RTMP, or a file), the codec, and which of OBS's encoders made the video. For each of them, also how many frames it stamped, how many it couldn't and why, and each time the clock jumped, and by how much. With them go the video's frame rate, how early or late its frames were against the frame grid that streams are lined up on, how fast this computer's clock ran against the one OBS paces its frames by, and how far ChronoTV's settings run its clock behind this computer's (the clock slide), and whether ChronoTV Receiver sources were taking streams in with their receiving bypass, a setting for evaluation, on. And each install, upgrade, repair, or removal: its steps, how it ended, whether it showed its pages, and the options chosen. For each, also whether it found what ChronoTV needs (OBS, the Visual C++ runtime, and an x86-64 processor with AVX2), and why it refused to install, if it did.
- **This computer:** ChronoTV's and OBS's versions, the Windows version, the processor, and the amount of memory.
- **This computer's clock:** whether something keeps it on time; if that's Windows Time, how it starts, how often it checks the time, whether Group Policy sets it, how many time sources it counts, and how far off it reckons the clock is; and where the time comes from: one of the public time services by name (Microsoft, Cloudflare, the NTP Pool, or NIST), or only that it's another server, the organization's domain, or another program.

ChronoTV doesn't send names (yours, this computer's, or your servers'), user, account, or device IDs, network (MAC or IP) addresses, the stream's address and key, or anything else that identifies you or your organization, and our diagnostics service is set not to store IP addresses. It does note roughly where each report came from (the city, region, and country), which it works out from the connection before discarding the address.

This is used only to diagnose and improve ChronoTV. It isn't sold, shared for advertising, or combined with other data. Sentry keeps it for up to 90 days.

## Turning diagnostics off

Set the environment variable `DO_NOT_TRACK` to `1` (any value but empty, `0`, or `false` will do), and a program that sees it sends nothing. Each reads its own environment:

- **The plugin** reads OBS's: `setx DO_NOT_TRACK 1` for your account is enough, then start OBS again.
- **The installer** reads what Windows Installer runs it with: set `DO_NOT_TRACK` system-wide before installing, for instance with `setx /M DO_NOT_TRACK 1` as an administrator, and it sends nothing either.

Set system-wide, it turns off both.

## Children

ChronoTV isn't directed at children and doesn't knowingly collect children's personal information.

## Contact

Questions: regulad@regulad.xyz.

## Changes

We'll update this page, and its effective date, if any of it changes.
