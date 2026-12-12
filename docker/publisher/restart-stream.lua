-- The test publisher's stream, started again a second after it stops
-- (docker/Dockerfile; AGENTS.md, "The test publisher"), so that the SRT
-- listener takes the next caller.
--
-- OBS's SRT output reconnects only where the caller's connection broke: a
-- caller that closes its connection leaves the socket in another state, the
-- output stops with OBS_OUTPUT_ERROR, and OBS doesn't reconnect
-- (write_thread in plugins/obs-ffmpeg/obs-ffmpeg-mpegts.c, OBS 33.0.0).
-- The scene collection loads this script ("modules", "scripts-tool").

obs = obslua

local DELAY_MS = 1000
local exiting = false

local function restart()
	obs.timer_remove(restart)
	if not exiting and not obs.obs_frontend_streaming_active() then
		obs.obs_frontend_streaming_start()
	end
end

local function on_event(event)
	if event == obs.OBS_FRONTEND_EVENT_EXIT or event == obs.OBS_FRONTEND_EVENT_SCRIPTING_SHUTDOWN then
		exiting = true
		obs.timer_remove(restart)
	elseif event == obs.OBS_FRONTEND_EVENT_STREAMING_STOPPED and not exiting then
		obs.timer_add(restart, DELAY_MS)
	end
end

function script_description()
	return "Starts the stream again a second after it stops."
end

function script_load(settings)
	obs.obs_frontend_add_event_callback(on_event)
end
