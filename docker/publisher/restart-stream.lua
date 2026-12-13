-- The test publisher's stream, started again a second after it stops, once
-- its output has deactivated (docker/Dockerfile; AGENTS.md, "The test
-- publisher"), so that the SRT listener takes the next caller. OBS reports a
-- stream stopped before its output has deactivated
-- (obs_output_end_data_capture_internal in libobs/obs-output.c, OBS 33.0.0),
-- and OBSBasic::StartStreaming does nothing while the output is still
-- active. obs_frontend_streaming_active() can't tell: the frontend clears it
-- at the output's stop signal (OBSStopStreaming in
-- frontend/utility/BasicOutputHandler.cpp), so the script asks the output.
--
-- OBS's SRT output reconnects only where the caller's connection broke: a
-- caller that closes its connection leaves the socket in another state, the
-- output stops with OBS_OUTPUT_ERROR, and OBS doesn't reconnect
-- (write_thread in plugins/obs-ffmpeg/obs-ffmpeg-mpegts.c, OBS 33.0.0).
--
-- Where it reconnects, the script reconnects it in libobs's place: libobs
-- retries the output once, RetryDelay after the connection broke, and a
-- retry made before the output has deactivated fails without a stop, so the
-- output stays reconnecting. This is a workaround for
-- https://github.com/obsproject/obs-studio/issues/14326. So RetryDelay is
-- long (basic.ini), and once the output has deactivated, the script stops
-- the stream, which cancels libobs's retry, and starts it again. A stream
-- stopped after libobs's own retry, while its output listens, stops only
-- once someone calls (https://github.com/obsproject/obs-studio/issues/12250),
-- so where the output deactivates within MARGIN_NS of libobs's retry, the
-- script leaves the stream to that retry.
--
-- The script's stop also frees the packets that the broken connection left
-- queued, which libobs's own retry writes to the next caller ahead of the
-- stream's header, crashing OBS
-- (https://github.com/obsproject/obs-studio/issues/14327). Where OBS stops
-- the output rather than reconnecting it, the script starts it again
-- without that stop.
--
-- The scene collection loads this script ("modules", "scripts-tool").

obs = obslua

local DELAY_NS = 1000000000
local CHECK_MS = 250
-- How long before libobs's own retry the script still stops a stream.
local MARGIN_NS = 2 * 1000000000

local exiting = false
-- When the script may start the stream again, by os_gettime_ns, once it has
-- stopped.
local restart_at = nil
-- The stream's output, whose signals the script follows, with a reference.
local watched = nil
-- Whether the output is active, by its signals.
local active = false
-- When libobs retries the output, by os_gettime_ns, while it reconnects.
local retry_at = nil

local function on_activate(cd)
	active = true
end

local function on_deactivate(cd)
	active = false
end

local function on_reconnect(cd)
	retry_at = obs.os_gettime_ns() + obs.calldata_int(cd, "timeout_sec") * 1000000000
end

local function on_settled(cd)
	retry_at = nil
end

local SIGNALS = {
	activate = on_activate,
	deactivate = on_deactivate,
	reconnect = on_reconnect,
	reconnect_success = on_settled,
	stop = on_settled,
}

local function stop_watching()
	if watched ~= nil then
		local handler = obs.obs_output_get_signal_handler(watched)
		for name, callback in pairs(SIGNALS) do
			obs.signal_handler_disconnect(handler, name, callback)
		end
		obs.obs_output_release(watched)
		watched = nil
	end
	active, retry_at = false, nil
end

local function watch()
	stop_watching()
	watched = obs.obs_frontend_get_streaming_output()
	if watched ~= nil then
		active = obs.obs_output_active(watched)
		local handler = obs.obs_output_get_signal_handler(watched)
		for name, callback in pairs(SIGNALS) do
			obs.signal_handler_connect(handler, name, callback)
		end
	end
end

-- Whether the stream's output is active or reconnecting, as
-- OBSBasic::StartStreaming checks it.
local function output_busy()
	local output = obs.obs_frontend_get_streaming_output()
	local busy = output ~= nil and obs.obs_output_active(output)
	obs.obs_output_release(output)
	return busy
end

local function check()
	if exiting then
		return
	end
	local now = obs.os_gettime_ns()
	if restart_at ~= nil then
		if now >= restart_at and not output_busy() then
			restart_at = nil
			obs.obs_frontend_streaming_start()
		end
		return
	end
	if watched == nil or retry_at == nil or active then
		return
	end
	local near = now > retry_at - MARGIN_NS
	retry_at = nil
	if not near and obs.obs_output_reconnecting(watched) then
		obs.script_log(obs.LOG_INFO, "the output has deactivated: reconnecting the stream")
		obs.obs_frontend_streaming_stop()
	end
end

local function on_event(event)
	if event == obs.OBS_FRONTEND_EVENT_EXIT or event == obs.OBS_FRONTEND_EVENT_SCRIPTING_SHUTDOWN then
		exiting = true
		obs.timer_remove(check)
		stop_watching()
	elseif event == obs.OBS_FRONTEND_EVENT_STREAMING_STARTED then
		restart_at = nil
		watch()
	elseif event == obs.OBS_FRONTEND_EVENT_STREAMING_STOPPED and not exiting then
		restart_at = obs.os_gettime_ns() + DELAY_NS
	end
end

function script_description()
	return "Starts the stream again once it has stopped, and reconnects it in libobs's place."
end

function script_load(settings)
	obs.obs_frontend_add_event_callback(on_event)
	obs.timer_add(check, CHECK_MS)
end

function script_unload()
	obs.timer_remove(check)
	stop_watching()
end
