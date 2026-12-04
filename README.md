# OpenClockInject

An OBS Studio plugin that stamps every video frame OBS streams with the
wall-clock time OBS rendered it, as a MISB ST 0604 Precision Time Stamp in the
H.264 or HEVC bitstream. A receiver can then line up streams from separate OBS
machines by time.

- Made for OBS's SRT output. RTMP may work, but isn't supported.
- H.264 and HEVC.
- OBS Studio 31.0 or later, on Windows 11 (x64), on a CPU with AVX2
  (x86-64-v3). Most CPUs that Windows 11 supports have it, but some Intel
  Celeron and Pentium models don't.

It's in early development: nothing is implemented yet.

## License

All original work in this repository is licensed under the GNU Affero
General Public License, version 3 or (at your option) any later version; see
[LICENSE.md](./LICENSE.md). The build system and the stubs in `src/` come
from [`obs-plugintemplate`](https://github.com/obsproject/obs-plugintemplate),
under the GNU General Public License, version 2 or later.
