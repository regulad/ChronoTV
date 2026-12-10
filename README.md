# ChronoTV for OBS

An OBS Studio plugin that stamps every video frame OBS streams or records
with the wall-clock time OBS rendered it, as a MISB ST 0604 Precision Time Stamp in the
H.264 or HEVC bitstream. A receiver can then line up streams from separate OBS
machines by time.

- Made for OBS's SRT output. RTMP may work, but isn't supported.
- H.264 and HEVC.
- OBS's status bar shows how far off Windows Time reckons this computer's
  clock is: green within half a frame, yellow within a frame, red beyond. It
  shows `PENDING` in blue until Windows Time first syncs, and `AUX. CLOCK`
  in blue where another time client keeps the clock. To its left go the time
  of the frame OBS is rendering, in UTC, and how far that frame falls from
  its place on the frame grid (below), in milliseconds: green on it, within
  one line of the output's video by VESA's GTF timing, and red off it.
- A source, ChronoTV Clock, shows each frame's stamp as text, in UTC: OBS's
  Text (GDI+), with a date format in place of its text.

![OBS with a ChronoTV Clock source in its preview, showing the time in UTC,
and the clock's offset at the right of its status
bar](screenshots/obs-clock.png)

It's in early development.

## Standards

- **The stamp** is MISB ST 0604's Precision Time Stamp, in ST 0603's MISP
  time.
- **The frame grid** is SMPTE ST 2059-1's: frame `n` belongs `n` frame
  periods after the SMPTE Epoch, 1970-01-01T00:00:00 TAI, at any frame rate,
  59.94 (60000/1001) included. It's the project's reference for when frames
  occur, on a machine that publishes and on one that composites alike. A
  stream's frames can be counted on it from their stamps, and ChronoTV
  steers OBS's clock, which paces its audio too, until OBS renders its frames
  on it, to within about 0.2 ms, in the first half minute after OBS starts.

## Requirements

- **An x86-64 PC whose processor has AVX2** (the x86-64-v3 level). Most
  processors that Windows 11 supports have it, but some Intel Celeron and
  Pentium models don't, and the installer won't install on those. PCs with
  Arm processors aren't supported, even running OBS's x64 build under
  emulation.
- **Windows 11.**
- **OBS Studio 33.0 or later,** its x64 build.
- **The Microsoft Visual C++ v14 Redistributable (x64),** recent enough for
  the plugin; the installer names the version it needs if yours is older.

## Installing

Download `ChronoTV-<version>-x64.msi` from the
[latest release](https://github.com/regulad/ChronoTV/releases/latest)
and run it; OBS loads the plugin the next time it starts. Unless you clear
`Keep this computer's clock accurate`, it sets Windows Time to keep the clock
synchronized, since the stamps are only as accurate as the clock.

## Privacy

Releases send crash reports and diagnostics to Sentry, and nothing that
identifies you; a build from source sends none.
[PRIVACY.md](./PRIVACY.md) says what's sent, and how to turn it off with
`DO_NOT_TRACK`.

## License

All original work in this repository is licensed under the GNU Affero
General Public License, version 3 or (at your option) any later version; see
[LICENSE.md](./LICENSE.md). The build system and the stubs in `src/` come
from [`obs-plugintemplate`](https://github.com/obsproject/obs-plugintemplate),
under the GNU General Public License, version 2 or later.
[`sentry-native`](https://github.com/getsentry/sentry-native), in
`third_party/`, is under the MIT License, as is the code it vendors; the
installer installs their licenses as `THIRD-PARTY-NOTICES.txt`.
