#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# ChronoTV's test publisher (docker/Dockerfile): OBS under a virtual X
# server, streaming the card over SRT as a listener on 9000/udp, from as soon
# as it has loaded.
set -eu

# After a run that didn't shut down cleanly, OBS asks whether to start in
# safe mode, which nobody here can answer (OBSApp::checkForUncleanShutdown in
# OBS 33.0.0's frontend/OBSApp.cpp). The sentinel it goes by is this folder's.
rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/obs-studio/.sentinel"

# Xvfb, started here rather than through xvfb-run, which waits for the
# server's SIGUSR1 and never got it as the container's first process. The
# server is up once its socket is. A container that's started again keeps
# the last run's lock and socket, which would stop Xvfb and pass for it, so
# they go first: OBS then started without a server, and crashed.
display=99
rm -f "/tmp/.X${display}-lock" "/tmp/.X11-unix/X${display}"
Xvfb ":${display}" -screen 0 1920x1080x24 -nolisten tcp &
tries=0
until [ -S "/tmp/.X11-unix/X${display}" ]; do
	tries=$((tries + 1))
	if [ "${tries}" -gt 100 ]; then
		echo "Xvfb didn't start" >&2
		exit 1
	fi
	sleep 0.1
done
export DISPLAY=":${display}"

# The stream's encoder, at 12 Mbit/s with a keyframe every 2 s: H.264 on the
# GPU through VA-API, where a render node is passed in and its driver encodes
# H.264 (Mesa's d3d12 in WSL, or the GPU's own), as Parker asked
# (2026-12-12), and x264 on the CPU otherwise. OBS registers its VA-API
# encoders only where they work (obs-ffmpeg.c), and a profile naming one it
# hasn't registered fails to stream, so it's chosen here.
profile="${XDG_CONFIG_HOME:-$HOME/.config}/obs-studio/basic/profiles/ChronoTV_Publisher"
device=/dev/dri/renderD128
if [ -r "${device}" ] && vainfo --display drm --device "${device}" 2>/dev/null \
	| grep -Eq 'VAProfileH264High[[:space:]]*:[[:space:]]*VAEntrypointEncSlice'; then
	encoder=ffmpeg_vaapi
	settings="{\"vaapi_device\": \"${device}\", \"profile\": 100, \"rate_control\": \"CBR\", \"bitrate\": 12000, \"keyint_sec\": 2, \"bf\": 0}"
else
	encoder=obs_x264
	settings='{"rate_control": "CBR", "bitrate": 12000, "preset": "veryfast", "keyint_sec": 2}'
fi
sed -i "s/^Encoder=.*/Encoder=${encoder}/" "${profile}/basic.ini"
printf '%s\n' "${settings}" > "${profile}/streamEncoder.json"
echo "chronotv-publisher: encoding with ${encoder}"

exec obs --profile "ChronoTV Publisher" --collection "ChronoTV Publisher" --startstreaming "$@"
