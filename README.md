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

See it in action [below](#chronotv-receiver).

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
  streams in shows them in step with its own frames. Each OBS profile keeps
  its own.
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
  own text source (GDI+ on Windows, FreeType 2 on Linux), with a date format
  in place of its text.
- **ChronoTV Receiver,** a source that takes in a stream another OBS with
  ChronoTV sends, and shows each of its frames in its slot of the grid (see
  [Receiving streams](#receiving-streams)).

## Requirements

ChronoTV runs on Windows and Linux, on x86-64 and ARM64, and Windows on
x86-64 is the priority at this time: it's what ChronoTV is tested on before
each release, and Windows is where its clock check, its status bar's clock
and its diagnostics work. The ARM64 and Linux versions are built from the
same code, but get less testing and less attention.

On Windows:

- **An x86-64 processor with AVX2** (x86-64-v3), **or an ARM64 processor.**
  Some Intel Celeron and Pentium models that run Windows 11 lack AVX2, and
  the installer refuses them. On an Arm PC, ChronoTV runs in OBS's ARM64
  build, not its x64 build under emulation.
- **Windows 11.**
- **OBS Studio 33.0 or later,** for the same processor.
- **The Microsoft Visual C++ v14 Redistributable,** for the same processor;
  the installer names the version it needs.

On Linux:

- **An x86-64 processor with AVX2, or an ARM64 processor.**
- **OBS Studio 33.0 or later,** with FFmpeg 8 and Qt 6.10, as Ubuntu 26.04
  has them.

## Installing

On Windows, run `ChronoTV-<version>-x64.msi`, or `-arm64.msi` on an Arm PC,
from the [latest release](https://github.com/regulad/ChronoTV/releases/latest);
OBS loads the plugin at its next start. Unless you clear
`Keep this computer's clock accurate`, it sets Windows Time to keep the clock
synchronized, since the genlock and the stamps are only as accurate as the
clock.

On Linux, unpack `ChronoTV-<version>-linux-x86_64.tar.xz`, or `-aarch64`
for ARM64, from the same release into OBS's plugin folder:

```sh
mkdir -p ~/.local/share/obs-studio/plugins
tar -xJf ChronoTV-<version>-linux-x86_64.tar.xz -C ~/.local/share/obs-studio/plugins
```

That's `$XDG_DATA_HOME/obs-studio/plugins` where `XDG_DATA_HOME` is set.
The plugin is built against OBS 33.0.0 on Ubuntu 26.04, and `docker/Dockerfile`
builds it from source. ChronoTV doesn't check the clock on Linux, so keep it
synchronized yourself, with `chronyd` or `systemd-timesyncd`, and it sends no
diagnostics there.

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
with the others, and with this OBS's own frames.

If the computer that takes the streams in runs vMix rather than OBS, use
[srtrelay-sync-frontend](https://github.com/regulad/srtrelay-sync-frontend)
there instead. That program relays the SRT streams of OBS machines running
ChronoTV to vMix, lined up by the time each frame carries, though vMix's
inputs can still be a few frames apart.

It plays the stream's audio with its frames, which OBS's mixer shows as it
does a Media Source's. It decodes as OBS's Media Source does, on the GPU where
it can, unless you clear `Use hardware decoding when available` in its
properties, and OBS shows the stream's colors as it shows a Media Source's,
HDR included. Its `Input Format`, `mpegts` by default, has FFmpeg read the
stream as MPEG-TS, which SRT carries; leave it empty for FFmpeg to tell the
format from the stream. Its YUV color range, linear alpha and FFmpeg options
are the Media Source's, and so are its controls and hotkeys: Restart
connects again, Stop lets the stream go, and Pause freezes the picture
until Play, which shows the live frame again. Tools > Convert Media Sources
to ChronoTV Receivers puts one in the place of each Media Source you tick,
with its settings, scenes, filters, and mixer settings. For an A/B test, `Receiving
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
   and suggests one that would take its stream in. Until then, it holds its
   stream back by as much as the stream needs, so that it keeps playing,
   though out of step with the others.
3. Start the streams.

**The clock slide delays only the streams that ChronoTV Receivers take in.**
This OBS's local inputs, such as a camera, a capture card or a microphone,
still show what they capture as it happens, while each stream shows what was
rendered as long ago as the slide. So where you mix remote inputs under a
clock slide with local ones, the local ones can be out of step with them, by
as much as the slide.

The source also warns where a stream is in a codec other than H.264 or HEVC;
where it has no MISB ST 0604 timestamps, as from an OBS without ChronoTV;
where its frames aren't on the grid, as from an OBS with ChronoTV 0.2.0, which
predates the genlock, or at another frame rate; and where hardware decoding is
on, but no GPU on this computer can decode the stream. A stream in another
codec, or without timestamps, still plays, as OBS's Media Source would play
it: from when its first frame arrives, out of step with the others. What the
receiving OBS streams and records is stamped with its slid time.

## Test publisher

For checking a receiving OBS, a container runs OBS with ChronoTV, and
streams a test card at 1080p59.94 over SRT, as a listener on port
`9000/udp`, with the ChronoTV Clock over it. It starts streaming as soon as
OBS has loaded, and once a caller leaves, it listens for the next. Each
release publishes its image, for x86-64 and ARM64, tagged with the release's
version and `latest`:

```sh
podman run --rm -p 9000:9000/udp ghcr.io/regulad/chronotv-publisher
```

Then point a ChronoTV Receiver at `srt://<host>:9000`. On x86-64, the image
requires a processor with AVX2, as ChronoTV does. To build it yourself, from
a clone of this repository, under the same name, so that the commands here
run your build:

```sh
podman build -f docker/Dockerfile --target publisher -t ghcr.io/regulad/chronotv-publisher .
```

Docker takes the same commands.

### On a GPU

Give the container a GPU wherever you can. Without one, OBS renders in
software, which takes about ten CPU cores and still can't keep up with
1080p59.94: OBS repeats frames, the card stutters, and the stream backs up.
With a GPU, the container renders on it, and encodes H.264 on it through
VA-API where its driver can. The container's output names the encoder it
took: `encoding with ffmpeg_vaapi` for the GPU, or `encoding with obs_x264`
for the CPU.

On a Linux host with an AMD or Intel GPU, pass its device nodes, and the
groups that may open them, since OBS runs as the user `obs` inside the
container:

```sh
# Podman
podman run -d --restart=always -p 9000:9000/udp \
  --device /dev/dri --group-add keep-groups ghcr.io/regulad/chronotv-publisher
# Docker
docker run -d --restart=always -p 9000:9000/udp \
  --device /dev/dri --group-add "$(stat -c %g /dev/dri/renderD128)" \
  ghcr.io/regulad/chronotv-publisher
```

Podman's `keep-groups` needs the user who runs it to be in the group that
owns `/dev/dri/renderD128` (usually `render`). The image carries every
VA-API driver Ubuntu 26.04 ships: Mesa's, which encode on AMD's GPUs, and
on x86-64 Intel's. NVIDIA's VA-API driver only decodes, and this OBS is
built without NVENC, so an NVIDIA GPU renders, but the stream is encoded
with x264.

In WSL, the container renders on the GPU through Direct3D 12, but encodes
with x264: Mesa's VA-API driver for Direct3D 12 doesn't start there.

Be warned when attempting to use hardware video encoding acceleration
under WSL. On AMD's GPUs, AMD's driver for WSL corrupts the memory of the
program that asks Direct3D 12 for video, so that `vainfo`, OBS, and
anything else that opens Mesa's VA-API driver for Direct3D 12 abort
([`microsoft/WSL#41733`](https://github.com/microsoft/WSL/issues/41733),
[`mesa/mesa#16456`](https://gitlab.freedesktop.org/mesa/mesa/-/work_items/16456)).
Encoding video through Direct3D 12 in WSL has also crashed the GPU's driver
on the Windows side: on an AMD GPU with FFmpeg, and on Intel's
([`microsoft/wslg#1458`](https://github.com/microsoft/wslg/issues/1458)).

```sh
podman run --rm -p 9000:9000/udp --device /dev/dxg \
  -v /usr/lib/wsl:/usr/lib/wsl:ro -e LD_LIBRARY_PATH=/usr/lib/wsl/lib \
  -e GALLIUM_DRIVER=d3d12 ghcr.io/regulad/chronotv-publisher
```

The card is ChronoTV's own, and a very non-standard one: it's meant for
visual calibration, for checking by eye, and not for machine calibration,
for measuring with instruments. From the top:

- **The ChronoTV Clock:** when OBS rendered the frame, in UTC.
- **A white flash, with a beep in the same frame,** every 180 frames
  (3.003 s), and readouts of the frame's number and time: whether sound and
  picture stay together.
- **A runner,** a row of ticks with a marker.
- **SMPTE RP 219 HD color bars,** but for their bottom row, squeezed below
  the runner: whether the receiving end shows the colors and the range
  right.
- **Guides for action safe (yellow, 93%) and title safe (cyan, 90%),** as OBS's
  own preview draws them.

Every publisher shows the same frame of the card at the same instant,
whenever each was started: each frame OBS renders shows the card's frame for
that frame's place on the frame grid, so several publishers flash together,
and their runners agree. A source that only the image has, the ChronoTV Test
Card, does this.

Its picture and sound are FFmpeg's generators' (`avsynctest` and
`smptehdbars`), which the source runs live inside OBS, so the card never
loops. They're made at 60 frames a second and played at 59.94, one frame in
each of OBS's, so that the card repeats itself every 180 frames: its
readouts say `FPS: 60/1`, its seconds run 0.1% slow, and its beep is
799.2 Hz, not 800 Hz. They're dedicated to the public domain
([CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)).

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

https://github.com/user-attachments/assets/a386d5c3-409b-40b9-8ba8-ebc5a1892f6c

### ChronoTV Receiver, with receiving bypass

The two streams' clocks read 77 to 86 ms apart.
[Full recording](samples/chronoReceiverBypass.noAudio.mkv).

https://github.com/user-attachments/assets/015f0602-d67f-4eb1-aa29-7a6f038477a4

### ChronoTV Receiver

The two streams' clocks read 1 to 8 ms apart, and one frame from the
receiving OBS's own clock.
[Full recording](samples/chronoReceiverSyncing.noAudio.mkv).

https://github.com/user-attachments/assets/7fd37129-0b32-45ff-b9dc-7ab7a39939f5

## Privacy

Releases send crash reports and diagnostics to Sentry, with roughly where
each came from (its city, region, and country) and nothing else that
identifies you; builds from source send none. [PRIVACY.md](./PRIVACY.md)
says what's sent, and how to turn it off with `DO_NOT_TRACK`.

## LLM usage

<!--AI_USAGE_DISCLOSED-->
Anthropic's Claude Code using the models Claude Opus 5.5, Claude Fable 5.2, and Claude Sonnet 5.6
was used to accelerate the iteration of this project.

## License

All original work in this repository is licensed under the GNU Affero
General Public License, version 3 or (at your option) any later version; see
[LICENSE.md](./LICENSE.md). The build system and the stubs in `src/` come
from [`obs-plugintemplate`](https://github.com/obsproject/obs-plugintemplate),
under the GNU General Public License, version 2 or later.
[`sentry-native`](https://github.com/getsentry/sentry-native), in
`third_party/`, is under the MIT License, as is the code it vendors; the
installer installs their licenses as `THIRD-PARTY-NOTICES.txt`.
