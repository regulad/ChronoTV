# Container builds for ChronoTV on Linux (AGENTS.md, "Linux"). The build
# context is the repository's root, and .dockerignore keeps it small:
#
#   podman build -f docker/Dockerfile --target publisher -t chronotv-publisher .
#
# Its targets:
# - `obs`: OBS Studio, built from source (below);
# - `plugin`: ChronoTV, built against it, and tested;
# - `release`: the plugin's files, for Linux's release tarball;
# - `publisher`: the test publisher, OBS with ChronoTV streaming a test card
#   over SRT (AGENTS.md, "The test publisher").
#
# The `obs` stage builds OBS Studio from the source tag that buildspec.json
# pins, and installs it under /staging with the prefix /usr, so that a later
# stage takes it whole with `COPY --from=obs /staging/ /`: the `obs`
# program, libobs and obs-frontend-api with their headers and CMake
# packages, and OBS's own modules and data.

# Ubuntu 26.04, by its multi-arch index's digest (amd64 and arm64 among its
# platforms), read from Docker Hub's registry on 2026-12-12 UTC. It's the
# release OBS 33.0.0 builds its own Ubuntu packages on (`runs-on:
# ubuntu-26.04` in its .github/workflows/build-project.yaml). Ubuntu 24.04
# can't build it from its packages: libobs, the frontend and media-playback
# require FFmpeg 8.0 and obs-outputs mbedTLS 3, where 24.04 has FFmpeg 6.1.1
# and mbedTLS 2.28.8.
ARG UBUNTU_IMAGE=docker.io/library/ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd

FROM ${UBUNTU_IMAGE} AS obs-deps

# Every RUN is POSIX sh, its commands chained with `&&` so that the first
# failure stops it: Podman's default image format, OCI, ignores SHELL, and
# runs each RUN with /bin/sh (dash) where Docker would run SHELL's.

# OBS's build dependencies, from what its own CI installs on Ubuntu
# (.github/scripts/utils.zsh/setup_ubuntu), less what the modules and
# features turned off in the `obs` stage need. Line by line, from what
# requires each in OBS 33.0.0's CMake:
#   1. the build, and fetching and checking the sources; ECM provides the
#      finders for XCB and X11_XCB (cmake/linux/ecmconfig.cmake)
#   2. FFmpeg 8.0's libraries, for libobs, the frontend, obs-ffmpeg and its
#      Media Source (shared/media-playback, which takes avdevice for inputs
#      such as lavfi)
#   3. libobs (libobs/CMakeLists.txt, libobs/cmake/os-linux.cmake)
#   4. libobs-opengl and glad: GL, EGL and DRM
#   5. linux-capture, a core module without an option of its own
#   6. obs-ffmpeg: VA-API, which it requires on Linux, and the native
#      MPEG-TS output's SRT and RIST (cmake/dependencies.cmake). SRT is
#      the GnuTLS build, which Ubuntu's FFmpeg links (libavformat62
#      depends on libsrt1.5-gnutls), so that OBS's output and FFmpeg's
#      srt:// share one libsrt. OBS's CI installs the OpenSSL build, which
#      left both loaded in one process (ldd of obs-ffmpeg.so). The two
#      conflict as -dev packages.
#   7. obs-x264, and obs-outputs' mbedTLS 3
#   8. text-freetype2
#   9. the Qt 6 frontend, its plugin manager's nlohmann_json, and libcurl,
#      which the frontend and rtmp-services' file-updater link
#  10. Lua scripting: LuaJIT, and SWIG 4 (shared/obs-scripting)
# libobs's optional Gio (GLib), for D-Bus and the desktop portal, and XCB's
# XInput aren't installed: nothing here uses them, and libobs builds
# without them.
ARG DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential cmake ninja-build pkg-config extra-cmake-modules ca-certificates curl jq \
      libavcodec-dev libavdevice-dev libavfilter-dev libavformat-dev libavutil-dev libswresample-dev libswscale-dev \
      libjansson-dev zlib1g-dev uthash-dev libsimde-dev uuid-dev libx11-dev libx11-xcb-dev libxcb1-dev \
      libglvnd-dev libdrm-dev \
      libxcb-xfixes0-dev libxcb-randr0-dev libxcb-shm0-dev libxcb-xinerama0-dev libxcb-composite0-dev \
      libva-dev libpci-dev libsrt-gnutls-dev librist-dev \
      libx264-dev libmbedtls-dev \
      libfreetype-dev libfontconfig-dev \
      qt6-base-dev qt6-svg-dev nlohmann-json3-dev libcurl4-openssl-dev \
      libluajit-5.1-dev swig \
 && rm -rf /var/lib/apt/lists/*

# Only OBS's entry of buildspec.json goes on to the `obs` stage. A change
# elsewhere in the file, such as ChronoTV's own version at every release,
# then leaves OBS's build cached, since a COPY is cached by its content.
FROM obs-deps AS obs-spec
COPY buildspec.json /tmp/buildspec.json
RUN jq '.dependencies["obs-studio"]' /tmp/buildspec.json > /tmp/obs-studio.json

FROM obs-deps AS obs

# Set by BuildKit and by Buildah (Podman) to the platform being built for.
ARG TARGETARCH

COPY --from=obs-spec /tmp/obs-studio.json /tmp/obs-studio.json

WORKDIR /usr/src/obs-studio

# OBS's GitHub tag archive, `<baseUrl>/<version>.tar.gz`, checked against
# buildspec.json's hash of it. That's under the `macos` key: the plugin
# template's macOS build downloads the .tar.gz archive, and its Windows
# build the .zip, whose hash is under `windows-x64`.
#
# A tag archive has none of OBS's submodules, and plugins/CMakeLists.txt
# stops with FATAL_ERROR where obs-browser's or obs-websocket's
# CMakeLists.txt is missing, with no option in front of the check. An empty
# one stands in for each: add_core_module() then finds no target, and lists
# the module as disabled.
RUN version="$(jq -r .version /tmp/obs-studio.json)" \
 && url="$(jq -r .baseUrl /tmp/obs-studio.json)/${version}.tar.gz" \
 && hash="$(jq -r .hashes.macos /tmp/obs-studio.json)" \
 && curl -fsSL --retry 3 -o /tmp/obs-studio.tar.gz "${url}" \
 && echo "${hash}  /tmp/obs-studio.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/obs-studio.tar.gz --strip-components=1 \
 && rm /tmp/obs-studio.tar.gz \
 && for module in obs-browser obs-websocket; do \
      mkdir -p "plugins/${module}" \
      && echo "# Empty: the submodule ${module} isn't in OBS's tag archive." > "plugins/${module}/CMakeLists.txt" \
      || exit 1; \
    done

# Configure, build and install OBS. The options, all from OBS 33.0.0's own
# CMake:
# - OBS_VERSION_OVERRIDE: OBS takes its version from `git describe`, and
#   falls back to 0.0.1 without a .git, as in a tag archive
#   (cmake/common/versionconfig.cmake), which libobs, its log and every
#   plugin built against its headers would then report.
# - CMAKE_COMPILE_WARNING_AS_ERROR: OBS defaults it on
#   (cmake/common/compiler_common.cmake). OBS is built here only to link
#   against and run, so a newer compiler's warning shouldn't stop it, as in
#   the Windows bootstrap (cmake/common/buildspec_common.cmake).
# - Release: OBS turns on interprocedural optimization for it, and leaves
#   out debug information.
# - The library directory is GNUInstallDirs' default for the prefix /usr on
#   Debian and Ubuntu, the multiarch one (/usr/lib/x86_64-linux-gnu), as in
#   OBS's own `ubuntu` preset.
# - Libsrt_LIBRARY: OBS's finder (cmake/finders/FindLibsrt.cmake) looks for
#   libsrt.so, which only the OpenSSL build has, and links a name that isn't
#   a path as -l<name>. The GnuTLS build's is libsrt-gnutls.so, with the
#   same headers.
# Turned on, as the later stages need them:
# - ENABLE_FRONTEND: the Qt 6 program, which runs under Xvfb.
# - ENABLE_NEW_MPEGTS_OUTPUT: obs-ffmpeg's native MPEG-TS output over SRT
#   (and RIST), which OBS's SRT streaming uses. Its default, set to say so.
# - ENABLE_FREETYPE: text-freetype2. Its default too.
# - ENABLE_SCRIPTING, with Lua alone: the test publisher's
#   restart-stream.lua, which frontend-tools loads.
# - obs-x264, image-source, obs-filters and obs-ffmpeg with its Media
#   Source have no options: they're built as core modules.
# Turned off, as nothing here needs them:
# - ENABLE_SCRIPTING_PYTHON.
# - ENABLE_WAYLAND: Xvfb is an X server, and libobs-opengl uses EGL on X11
#   without it.
# - ENABLE_PULSEAUDIO, ENABLE_ALSA, ENABLE_PIPEWIRE, ENABLE_V4L2: capture
#   devices. Without PulseAudio, libobs monitors audio through its null
#   backend. JACK and sndio are off by default.
# - ENABLE_VLC, ENABLE_AJA, ENABLE_DECKLINK, ENABLE_WEBRTC, ENABLE_NVENC,
#   ENABLE_QSV11 (Intel's libvpl), ENABLE_VST: sources, outputs and encoders
#   with SDKs or hardware of their own. FDK AAC is off by default.
# - ENABLE_RNNOISE, ENABLE_SPEEXDSP: obs-filters' noise suppression.
# - ENABLE_WHATSNEW, ENABLE_SERVICE_UPDATES: what fetches from OBS's servers
#   at runtime.
# - The browser and obs-websocket are absent (above), so are their options.
# On amd64, OBS is compiled for x86-64-v3, as ChronoTV is on Windows; on
# arm64, for the compiler's baseline.
RUN case "${TARGETARCH}" in \
      amd64) export CFLAGS=-march=x86-64-v3 CXXFLAGS=-march=x86-64-v3 ;; \
      arm64) ;; \
      *) echo "Unsupported TARGETARCH: '${TARGETARCH}'" >&2; exit 1 ;; \
    esac \
 && cmake -S . -B /tmp/obs-build -G Ninja \
      -DCMAKE_BUILD_TYPE=Release \
      -DCMAKE_INSTALL_PREFIX=/usr \
      -DOBS_VERSION_OVERRIDE="$(jq -r .version /tmp/obs-studio.json)" \
      -DCMAKE_COMPILE_WARNING_AS_ERROR=OFF \
      -DLibsrt_LIBRARY=srt-gnutls \
      -DENABLE_FRONTEND=ON \
      -DENABLE_NEW_MPEGTS_OUTPUT=ON \
      -DENABLE_FREETYPE=ON \
      -DENABLE_SCRIPTING=ON \
      -DENABLE_SCRIPTING_LUA=ON \
      -DENABLE_SCRIPTING_PYTHON=OFF \
      -DENABLE_WAYLAND=OFF \
      -DENABLE_PULSEAUDIO=OFF \
      -DENABLE_ALSA=OFF \
      -DENABLE_PIPEWIRE=OFF \
      -DENABLE_V4L2=OFF \
      -DENABLE_VLC=OFF \
      -DENABLE_AJA=OFF \
      -DENABLE_DECKLINK=OFF \
      -DENABLE_WEBRTC=OFF \
      -DENABLE_NVENC=OFF \
      -DENABLE_QSV11=OFF \
      -DENABLE_VST=OFF \
      -DENABLE_RNNOISE=OFF \
      -DENABLE_SPEEXDSP=OFF \
      -DENABLE_WHATSNEW=OFF \
      -DENABLE_SERVICE_UPDATES=OFF \
 && cmake --build /tmp/obs-build \
 && DESTDIR=/staging cmake --install /tmp/obs-build \
 && rm -rf /tmp/obs-build

# Rust's toolchain, ChronoTV's own (AGENTS.md, "Building"): the official
# image's, by its multi-arch index's digest, read from Docker Hub's registry
# on 2026-12-12 UTC. Only its toolchain is taken (the `plugin` stage), which
# runs on any glibc this new.
FROM docker.io/library/rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS rust

# ChronoTV, built against the OBS of the `obs` stage as CMake builds it on
# Windows: Corrosion has cargo build the crates (AGENTS.md, "Building"). It's
# installed under /staging with the prefix /usr, as OBS is: the plugin in
# OBS's plugin folder, and its data beside OBS's modules', and so is the test
# publisher's test card (CHRONOTV_TEST_CARD), which only the `publisher`
# stage takes.
FROM obs-deps AS plugin

ARG TARGETARCH
ARG DEBIAN_FRONTEND=noninteractive

# libclang, which bindgen reads OBS's and FFmpeg's headers with.
RUN apt-get update \
 && apt-get install -y --no-install-recommends libclang-dev \
 && rm -rf /var/lib/apt/lists/*

COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:${PATH}

COPY --from=obs /staging/ /

WORKDIR /usr/src/chronotv
COPY . .

# Cargo's downloads are cached between builds; the build itself isn't kept.
# The tests run as CTest runs them (test/CMakeLists.txt), with the plugin's
# warnings as errors, as the windows-ci-x64 preset has them.
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/usr/local/cargo/git \
    case "${TARGETARCH}" in \
      amd64|arm64) ;; \
      *) echo "Unsupported TARGETARCH: '${TARGETARCH}'" >&2; exit 1 ;; \
    esac \
 && cmake -S . -B /tmp/chronotv-build -G Ninja \
      -DCMAKE_BUILD_TYPE=RelWithDebInfo \
      -DCMAKE_INSTALL_PREFIX=/usr \
      -DCMAKE_COMPILE_WARNING_AS_ERROR=ON \
      -DCHRONOTV_TEST_CARD=ON \
 && cmake --build /tmp/chronotv-build \
 && ctest --test-dir /tmp/chronotv-build --output-on-failure \
 && DESTDIR=/staging cmake --install /tmp/chronotv-build \
 && rm -rf /tmp/chronotv-build /usr/src/chronotv/target

# The plugin's files for Linux's release tarball (AGENTS.md, "Pipeline"), to
# export with `--output type=local`: laid out as OBS 33 loads a user's
# plugin, `chronotv/chronotv.so` beside `chronotv/data` (AGENTS.md, "Linux").
# build.yml adds the license, the privacy policy and the third-party notices.
FROM scratch AS release
COPY --from=plugin /staging/usr/lib/*/obs-plugins/chronotv.so /chronotv/chronotv.so
COPY --from=plugin /staging/usr/share/obs/obs-plugins/chronotv/ /chronotv/data/

# ChronoTV's test publisher (AGENTS.md, "The test publisher"): OBS with
# ChronoTV under a virtual X server, streaming the card at 1080p59.94 over SRT
# as a listener on 9000/udp, from as soon as it has loaded.
#
#   podman build -f docker/Dockerfile --target publisher -t chronotv-publisher .
#   podman run --rm -p 9000:9000/udp chronotv-publisher
#
# OBS's libraries are its build's, so it runs on obs-deps, with what OBS
# needs to run on no display: Xvfb, and Mesa's software OpenGL. Liberation
# Mono is the clock's face, and the card's labels'. Xvfb is started by the
# entry point itself, so xvfb-run and xauth aren't needed. The VA-API
# drivers (below) and vainfo are for the GPU's H.264 encoder, which the entry
# point takes where there's a GPU to encode on. Mesa's OpenGL renders on a GPU too
# where one is passed in, which the README's "Test publisher" says how to do.
FROM obs-deps AS publisher

# Every VA-API driver Ubuntu 26.04 ships, as Parker asked (2026-12-12):
# va-driver-all, Mesa's (AMD's among them, in mesa-libgallium, for which
# mesa-va-drivers is now a transitional package) and NVIDIA's NVDEC-backed
# one, which only decodes. Intel's are built for amd64 alone (Launchpad,
# 2026-12-12), of which the more capable of each pair that va-driver-all
# takes either of: the non-free iHD, and i965 with its shaders.
ARG TARGETARCH
ARG DEBIAN_FRONTEND=noninteractive
RUN case "${TARGETARCH}" in \
      amd64) intel="intel-media-va-driver-non-free i965-va-driver-shaders" ;; \
      *) intel="" ;; \
    esac \
 && apt-get update \
 && apt-get install -y --no-install-recommends xvfb libgl1-mesa-dri libegl-mesa0 libglx-mesa0 qt6-qpa-plugins fonts-liberation \
      vainfo va-driver-all mesa-va-drivers nvidia-vaapi-driver ${intel} \
 && rm -rf /var/lib/apt/lists/*

COPY --from=obs /staging/ /
COPY --from=plugin /staging/ /

# The folders the COPYs below land in, made first, each named so that each
# gets the mode and the owner: BuildKit gives a folder that a COPY makes the
# COPY's --chmod, which made them 644, so that OBS couldn't open its settings
# or the script. This is a workaround for
# https://github.com/moby/buildkit/issues/5943.
RUN useradd --create-home --shell /usr/sbin/nologin obs \
 && install -d -m 755 -o obs -g obs /home/obs/.config /home/obs/.config/obs-studio \
      /home/obs/.config/obs-studio/basic /home/obs/.config/obs-studio/basic/profiles \
      /home/obs/.config/obs-studio/basic/profiles/ChronoTV_Publisher \
      /home/obs/.config/obs-studio/basic/scenes \
 && install -d -m 755 /usr/local/share/chronotv-publisher

# OBS's settings, as OBS 33.0.0 lays them out (frontend/OBSApp.cpp): its
# user settings, a profile, and a scene collection, whose ChronoTV Test Card
# (crates/chronotv-test-card) plays the card (docker/publisher/card.lavfi),
# one filtergraph on one line, which libavfilter runs live inside OBS, so
# that it never loops. The card repeats itself every 180 frames, and the test
# card shows each of OBS's frames the card's frame of the same place in that
# cycle on the frame grid, so that every publisher shows the same frame at
# the same instant. The graph makes the card at 60 frames a second, not OBS's
# 59.94: AGENTS.md's "The test publisher" says why, and what that costs.
COPY --chown=obs:obs --chmod=644 docker/publisher/user.ini /home/obs/.config/obs-studio/user.ini
COPY --chown=obs:obs --chmod=644 docker/publisher/basic.ini docker/publisher/service.json /home/obs/.config/obs-studio/basic/profiles/ChronoTV_Publisher/
COPY docker/publisher/scene.json docker/publisher/card.lavfi /tmp/publisher/
RUN jq --rawfile card /tmp/publisher/card.lavfi \
      '(.sources[] | select(.name == "Card") | .settings.graph) = ($card | gsub("\n"; ""))' \
      /tmp/publisher/scene.json > /home/obs/.config/obs-studio/basic/scenes/ChronoTV_Publisher.json \
 && chown -R obs:obs /home/obs/.config \
 && rm -rf /tmp/publisher

# The script that starts the stream again once a caller leaves, which the
# scene collection loads ("modules").
COPY --chmod=644 docker/publisher/restart-stream.lua /usr/local/share/chronotv-publisher/restart-stream.lua

# Executable whatever the checkout: Windows' keeps no file modes.
COPY --chmod=755 docker/publisher/entrypoint.sh /usr/local/bin/chronotv-publisher

USER obs
WORKDIR /home/obs
EXPOSE 9000/udp
ENTRYPOINT ["/usr/local/bin/chronotv-publisher"]
