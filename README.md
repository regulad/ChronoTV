# ChronoTV for OBS

OBS Studio plugin containing chronometry features for productions crossing
latency-variable networks: genlock to the SMPTE ST 2059-1 frame grid, stamp
outgoing streams with MISB ST 0604 timestamps, and align incoming streams
containing compatible stamps.

OBS streams from separate computers reach the one that composites them over
networks with different and varying delays, so frames rendered at the same
moment arrive at different times, and nothing in an ordinary stream says when
each was rendered. ChronoTV writes that time into every frame, and renders
every OBS's frames on the same grid of instants, so the compositing OBS can
show each stream's frame `n` in its own frame `n`, however late each stream
arrives.

![OBS with a ChronoTV Clock source in its preview, showing the time in UTC,
and the clock's offset at the right of its status
bar](screenshots/obs-clock.png)

## Features

- **Genlock.** ChronoTV steers OBS's clock, and its audio with it, until
  every frame renders in its slot of the grid: frame `n` falls `n` frame
  periods after the SMPTE Epoch, 1970-01-01T00:00:00 TAI, at any frame rate,
  59.94 included. It locks within half a minute of OBS starting. From then
  on, the time OBS gives each frame, which its stamp carries, stays within a
  microsecond of the frame's slot, by ChronoTV's own measure. The grid
  follows the computer's clock, so two computers line up only as closely as
  their clocks agree, which the status bar shows.
- **Clock slide.** ChronoTV Settings, in OBS's Tools menu, runs ChronoTV's
  time up to an hour behind this computer's clock, so that an OBS that takes
  streams in shows them in step with its own frames.
- **Timestamps.** Each frame carries a MISB ST 0604 Precision Time Stamp, in
  ST 0603's MISP time, in its H.264 or HEVC bitstream. Made for OBS's SRT
  output; RTMP may work, but isn't supported.
- **Status bar.** How far the frame being rendered is from its slot, green
  within one line of video by VESA's GTF timing; the frame's time, in UTC,
  with the clock slide after it; and how far off Windows Time reckons the
  clock is, green within half a frame, yellow within a frame, red beyond,
  `PENDING` in blue until Windows Time first syncs, and `AUX. CLOCK` where
  another time client keeps the clock.
- **ChronoTV Clock,** a source that shows each frame's stamp as text: OBS's
  Text (GDI+), with a date format in place of its text.
- **ChronoTV Receiver,** a source that takes in a stream another OBS with
  ChronoTV sends, and shows each of its frames in its slot of the grid (see
  [Receiving streams](#receiving-streams)).

## Requirements

- **An x86-64 processor with AVX2** (x86-64-v3). Some Intel Celeron and
  Pentium models that run Windows 11 lack it, and the installer refuses
  them. Arm PCs aren't supported, even under emulation.
- **Windows 11.**
- **OBS Studio 33.0 or later,** x64.
- **The Microsoft Visual C++ v14 Redistributable (x64);** the installer
  names the version it needs.

## Installing

Run `ChronoTV-<version>-x64.msi` from the
[latest release](https://github.com/regulad/ChronoTV/releases/latest); OBS
loads the plugin at its next start. Unless you clear
`Keep this computer's clock accurate`, it sets Windows Time to keep the clock
synchronized, since the genlock and the stamps are only as accurate as the
clock.

## Versions

A version is the OBS major version it's built for, then its release date:
33.2026.12.10 runs on OBS 33.0 and later, and came out on 2026-12-10. A
later release on the same day adds `_1`, then `_2`: 33.2026.12.10_1.
Earlier releases were numbered 0.1.0 to 0.2.0, and through 0.1.3 the
plugin was called OpenClockInject. Installing a newer release replaces any
of them.

## Receiving streams

ChronoTV Receiver takes in a stream that includes MISB ST 0604 timestamps, and
shows each of its frames in the frame of this OBS's that has its slot of the
grid, by this OBS's clock slid back. So every stream it takes in plays in step
with the others, and with this OBS's own sources.

It shows video only. It decodes as OBS's Media Source does, on the GPU where
it can, unless you clear `Use hardware decoding when available` in its
properties, and OBS shows the stream's colors as it shows a Media Source's,
HDR included. Its `Input Format`, `mpegts` by default, has FFmpeg read the
stream as MPEG-TS, which SRT carries; leave it empty for FFmpeg to tell the
format from the stream. Its YUV color range, linear alpha and FFmpeg options
are the Media Source's, and so are its controls and hotkeys: Restart
connects again, Stop lets the stream go, and Pause freezes the picture
until Play, which shows the live frame again. Tools > Convert Media Sources
to ChronoTV Receivers puts one in the place of each Media Source you tick,
with its settings, scenes and video filters. For an A/B test, `Receiving
bypass` has it show the stream as OBS's Media Source would, from when its
first frame arrives, while the status bar shows `RECEIVING BYPASS` in purple;
it changes nothing that this OBS publishes.

On each OBS that sends:

1. Install ChronoTV, and wait for the status bar's offset from the grid to
   turn green.
2. In Settings, under Output, choose an H.264 or HEVC encoder; under Video,
   the same frame rate as the OBS that receives.
3. Under Stream, set the service to `Custom...`, and the server to the
   receiving computer's address and a port for this stream alone, as
   `srt://192.0.2.10:9000`. Leave the stream key empty.

On the OBS that receives:

1. Add a ChronoTV Receiver source for each stream, its URL set to listen on
   that stream's port: `srt://0.0.0.0:9000?mode=listener`. Windows Firewall
   has to let UDP in on each port. The URL can be anything FFmpeg opens.
2. In Tools > ChronoTV Settings, slide the clock back by more than the
   streams take to arrive, as `-2` seconds. A frame then shows that long
   after it was rendered. Where the slide is too little, the source says so,
   and suggests one that would take its stream in.
3. Start the streams.

The source also warns where a stream is in a codec other than H.264 or HEVC;
where it has no MISB ST 0604 timestamps, as from an OBS without ChronoTV;
where its frames aren't on the grid, as from an OBS with ChronoTV 0.2.0, which
predates the genlock, or at another frame rate; and where hardware decoding is
on, but no GPU on this computer can decode the stream. What the receiving OBS
streams and records is stamped with its slid time.

## Samples

Three recordings of one A/B test, as the receiving OBS recorded them: two
OBS machines with ChronoTV capture the same match of a game and stream it over
SRT to a third, which shows them side by side, each with its ChronoTV Clock
burned in, over its own clock. Only the source that takes the streams in
changes. The figures are the clocks as they read at a few moments in each
recording.

The players show copies 1920 px wide at 29.97 fps. Each full recording,
3840x1186 HEVC at 59.94 fps, without audio, is in Git LFS, which GitHub
offers to download.

### OBS's Media Source

The two streams' clocks read 1.822 to 1.831 s apart.
[Full recording](samples/stockObsSource.noAudio.mkv).

<!-- Player: stockObsSource.noAudio.mp4, uploaded through GitHub's editor, its github.com/user-attachments URL alone on this line. -->

### ChronoTV Receiver, with receiving bypass

The two streams' clocks read 77 to 86 ms apart.
[Full recording](samples/chronoReceiverBypass.noAudio.mkv).

<!-- Player: chronoReceiverBypass.noAudio.mp4, uploaded through GitHub's editor, its github.com/user-attachments URL alone on this line. -->

### ChronoTV Receiver

The two streams' clocks read 1 to 8 ms apart, and one frame from the
receiving OBS's own clock.
[Full recording](samples/chronoReceiverSyncing.noAudio.mkv).

<!-- Player: chronoReceiverSyncing.noAudio.mp4, uploaded through GitHub's editor, its github.com/user-attachments URL alone on this line. -->


## Privacy

Releases send crash reports and diagnostics to Sentry, with roughly where
each came from (its city, region, and country) and nothing else that
identifies you; builds from source send none. [PRIVACY.md](./PRIVACY.md)
says what's sent, and how to turn it off with `DO_NOT_TRACK`.

## License

All original work in this repository is licensed under the GNU Affero
General Public License, version 3 or (at your option) any later version; see
[LICENSE.md](./LICENSE.md). The build system and the stubs in `src/` come
from [`obs-plugintemplate`](https://github.com/obsproject/obs-plugintemplate),
under the GNU General Public License, version 2 or later.
[`sentry-native`](https://github.com/getsentry/sentry-native), in
`third_party/`, is under the MIT License, as is the code it vendors; the
installer installs their licenses as `THIRD-PARTY-NOTICES.txt`.
