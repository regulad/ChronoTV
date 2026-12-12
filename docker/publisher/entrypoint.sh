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

exec obs --profile "ChronoTV Publisher" --collection "ChronoTV Publisher" --startstreaming "$@"
