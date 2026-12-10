// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hooks OBS's outputs that carry encoded video, the stream, the recording
//! and the replay buffer, and stamps every video packet each sends, the same
//! way (AGENTS.md, "The hook"). The frontend's events run on the UI thread,
//! which alone hooks and unhooks; the packet callback runs on an output's
//! interleave thread, which alone touches that output's run while it's
//! hooked. Each run of an output is a transaction (AGENTS.md, "Diagnostics").

use std::ffi::{CStr, c_long, c_void};
use std::sync::Mutex;
use std::{mem, ptr, slice};

use chronotv_core::FrameRate;
use chronotv_core::bitstream::{self, Codec, Stamp};
use chronotv_core::grid::{Measured, Meter};
use chronotv_core::timestamp::{self, OffsetTracker, status};

use crate::diagnostics::{self, Status, Transaction};
use crate::{clock, dialog, obs, sys};

/// The frontend's outputs that are stamped: those of OBS's own that carry
/// encoded video. The virtual camera's is raw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Stream,
    Recording,
    ReplayBuffer,
}

impl Output {
    const ALL: [Self; 3] = [Self::Stream, Self::Recording, Self::ReplayBuffer];

    /// What it's called in OBS's log, and its transaction's name.
    const fn name(self) -> &'static str {
        match self {
            Self::Stream => "stream",
            Self::Recording => "recording",
            Self::ReplayBuffer => "replay buffer",
        }
    }

    /// Its transaction's operation.
    const fn operation(self) -> &'static str {
        match self {
            Self::Stream => "obs.stream",
            Self::Recording => "obs.recording",
            Self::ReplayBuffer => "obs.replay_buffer",
        }
    }

    /// The frontend's output of this kind: null, or a new reference.
    fn get(self) -> *mut sys::obs_output_t {
        // SAFETY: each takes no arguments, and returns null or a new
        // reference.
        unsafe {
            match self {
                Self::Stream => sys::obs_frontend_get_streaming_output(),
                Self::Recording => sys::obs_frontend_get_recording_output(),
                Self::ReplayBuffer => sys::obs_frontend_get_replay_buffer_output(),
            }
        }
    }
}

/// Why a video frame went unstamped.
#[derive(Clone, Copy)]
enum Unstamped {
    /// Neither H.264 nor HEVC.
    Codec,
    /// libobs passed no render time.
    Timing,
    /// No Annex B slice to put the SEI before.
    Slice,
    /// The clocks hadn't been paired yet.
    Clock,
    /// Writing the SEI failed.
    Failed,
}

/// Their names in a run's transaction, in [`Unstamped`]'s order.
const UNSTAMPED_DATA: [&str; 5] = [
    "frames.unstamped.codec",
    "frames.unstamped.timing",
    "frames.unstamped.slice",
    "frames.unstamped.clock",
    "frames.unstamped.failed",
];

/// The clock's jumps a run's transaction lists; it counts them all.
const MAX_JUMPS: usize = 64;

/// An output's run, from its start to its stop: the interleave thread's while
/// the output is hooked.
struct Run {
    tracker: OffsetTracker,
    /// For the diagnostics: the run's transaction, and what it carries.
    transaction: Transaction,
    codec: String,
    encoder: String,
    stamped: u64,
    unstamped: [u64; UNSTAMPED_DATA.len()],
    pairings_failed: u64,
    jumps: u32,
    jump_ms: Vec<f64>,
    jump_at_s: Vec<f64>,
    /// How the stamped frames fall on the frame grid (AGENTS.md, "The frame
    /// grid"), from the first of them, which gives the rate.
    meter: Option<Meter>,
}

impl Run {
    fn new(output: Output) -> Self {
        Self {
            tracker: OffsetTracker::default(),
            transaction: diagnostics::begin(output.name(), output.operation()),
            codec: String::new(),
            encoder: String::new(),
            stamped: 0,
            unstamped: [0; UNSTAMPED_DATA.len()],
            pairings_failed: 0,
            jumps: 0,
            // Room for all it lists, so that the interleave thread never
            // waits on the allocator for them.
            jump_ms: Vec::with_capacity(MAX_JUMPS),
            jump_at_s: Vec::with_capacity(MAX_JUMPS),
            meter: None,
        }
    }

    /// The grid's rate, and how the frames stamped so far fall on it, once
    /// one has been.
    fn measured(&self) -> Option<(FrameRate, Measured)> {
        let meter = self.meter.as_ref()?;

        Some((meter.rate(), meter.measured()?))
    }

    /// Counts a frame that went unstamped. The first of a run for each reason
    /// goes in OBS's log, and to the diagnostics: as an error if it's a
    /// fault, as a warning if not. What `text` makes names nothing
    /// identifying.
    fn unstamped(&mut self, why: Unstamped, fault: bool, text: impl FnOnce() -> String) {
        let count = &mut self.unstamped[why as usize];

        *count += 1;
        if *count > 1 {
            return;
        }
        let text = text();

        obs::warning(&text);
        if fault {
            diagnostics::error(&text);
        } else {
            diagnostics::warning(&text);
        }
    }
}

struct Hook {
    kind: Output,
    /// A strong reference.
    output: *mut sys::obs_output_t,
    /// `os_gettime_ns()` as the run started.
    started_ns: u64,
    run: Mutex<Run>,
}

// SAFETY: the output is a reference of the hook's own to an OBS output, which
// libobs's functions take from any thread, and the rest is behind a mutex.
unsafe impl Send for Hook {}

impl Hook {
    /// What the packet callback is registered with, and gets back.
    fn param(&self) -> *mut c_void {
        ptr::from_ref(self).cast_mut().cast()
    }
}

/// The outputs under way, one at most of each kind: the UI thread's. Each is
/// boxed, since its address is its packet callback's param, which mustn't
/// move as the list grows.
#[allow(clippy::vec_box)]
static HOOKS: Mutex<Vec<Box<Hook>>> = Mutex::new(Vec::new());

/// Whether frames of an encoder's codec (`obs_encoder_get_codec()`) are
/// stamped: H.264 and HEVC.
fn stamped_codec(name: &CStr) -> Option<Codec> {
    match name.to_bytes() {
        b"h264" => Some(Codec::H264),
        b"hevc" => Some(Codec::Hevc),
        _ => None,
    }
}

/// An encoder's codec, as libobs names it.
///
/// # Safety
///
/// `encoder` must be null, or an encoder that lives through `'a`.
unsafe fn encoder_codec<'a>(encoder: *const sys::obs_encoder_t) -> Option<&'a CStr> {
    if encoder.is_null() {
        return None;
    }
    // SAFETY: the caller vouches for the encoder.
    let name = unsafe { sys::obs_encoder_get_codec(encoder) };

    // SAFETY: the name is null, or the terminated string of the encoder's
    // registration, which outlives the encoder.
    (!name.is_null()).then(|| unsafe { CStr::from_ptr(name) })
}

/// The frame rate of the video an encoder encodes.
///
/// # Safety
///
/// `encoder` must be an encoder that's alive.
unsafe fn frame_rate(encoder: *const sys::obs_encoder_t) -> Option<FrameRate> {
    // SAFETY: the caller vouches for the encoder; the video it encodes, if
    // any, lives as long, and so does its info.
    let info = unsafe { sys::video_output_get_info(sys::obs_encoder_video(encoder)).as_ref() }?;

    FrameRate::new(info.fps_num, info.fps_den)
}

fn stamp(hook: &Hook, pkt: &mut sys::encoder_packet, time: Option<&sys::encoder_packet_time>) {
    if pkt.type_ != sys::OBS_ENCODER_VIDEO || pkt.data.is_null() || pkt.size == 0 {
        return;
    }
    let mut run = obs::lock(&hook.run);
    let run = &mut *run;

    if run.encoder.is_empty() && !pkt.encoder.is_null() {
        // SAFETY: the packet's encoder is alive while its packet is sent, and
        // each name is null or a terminated string.
        let (id, codec) = unsafe {
            (obs::string(sys::obs_encoder_get_id(pkt.encoder)), obs::string(sys::obs_encoder_get_codec(pkt.encoder)))
        };

        run.encoder = id.unwrap_or_else(|| "unknown".to_owned());
        run.codec = codec.unwrap_or_else(|| "unknown".to_owned());
        // The stream's, before any error of its own, so that each names them,
        // until unhook() takes them off. They're the scope's, so one output's
        // alone has them. Once a run: setting a tag allocates.
        if hook.kind == Output::Stream {
            diagnostics::tag("encoder", &run.encoder);
            diagnostics::tag("codec", &run.codec);
        }
    }

    // SAFETY: the packet's encoder is alive while its packet is sent.
    let name = unsafe { encoder_codec(pkt.encoder) };
    let Some(codec) = name.and_then(stamped_codec) else {
        run.unstamped(Unstamped::Codec, false, || {
            let name = name.map_or_else(|| "an unknown codec".into(), CStr::to_string_lossy);

            format!("not stamping the {}'s video, encoded as {name}: only H.264 and HEVC are stamped", hook.kind.name())
        });
        return;
    };

    // libobs passes no timing when it finds none for the packet's PTS.
    let Some(time) = time else {
        run.unstamped(Unstamped::Timing, true, || {
            format!("a video packet of the {} came without its render time, and isn't stamped", hook.kind.name())
        });
        return;
    };

    // SAFETY: the packet's data is that many bytes, which nothing writes
    // while libobs sends the packet: its data is shared, never written.
    let au = unsafe { slice::from_raw_parts(pkt.data, pkt.size) };

    if bitstream::sei_offset(codec, au).is_none() {
        run.unstamped(Unstamped::Slice, true, || {
            format!("a video packet of the {} has no Annex B slice to stamp", hook.kind.name())
        });
        return;
    }

    // Paired on every frame: a few microseconds of work, which follows the
    // system clock as NTP or an operator moves it. A failed pairing keeps the
    // last offset.
    if let Some(offset_ns) = clock::offset() {
        let last_ns = run.tracker.offset_ns().unwrap_or(0);

        run.tracker.update(offset_ns);
        // The tracker's pending bits are taken with every stamped frame, so a
        // discontinuity pending now is this step's.
        if run.tracker.discontinuity_pending() {
            if run.jump_ms.len() < MAX_JUMPS {
                // SAFETY: it takes no arguments, and reads a clock.
                let now_ns = unsafe { sys::os_gettime_ns() };

                run.jump_ms.push(offset_ns.saturating_sub(last_ns) as f64 / 1e6);
                run.jump_at_s.push(now_ns.saturating_sub(hook.started_ns) as f64 / 1e9);
            }
            run.jumps = run.jumps.saturating_add(1);
        }
    } else {
        run.pairings_failed += 1;
        if run.pairings_failed == 1 {
            let text = format!("couldn't pair the clocks within {} ns; keeping the last offset", clock::MAX_BRACKET_NS);

            obs::warning(&text);
            diagnostics::warning(&text);
        }
    }
    let Some(offset_ns) = run.tracker.offset_ns() else {
        run.unstamped(Unstamped::Clock, false, || {
            format!(
                "a video packet of the {} came before the clocks could be paired, and isn't stamped",
                hook.kind.name()
            )
        });
        return;
    };

    let utc_ns = time.cts.cast_signed().wrapping_add(offset_ns);
    let status = run.tracker.take_status();
    // SAFETY: the packet's encoder is alive while its packet is sent, and
    // isn't null, since it has a codec.
    let rate = unsafe { frame_rate(pkt.encoder) };
    let time_code = match codec {
        Codec::Hevc => rate.and_then(|rate| timestamp::time_code(utc_ns, rate, status & status::DISCONTINUITY != 0)),
        Codec::H264 => None,
    };
    let stamp = Stamp { status, misp_us: timestamp::misp_us(utc_ns), time_code };

    let Some(stamped) = bitstream::stamp_access_unit(codec, &stamp, au) else {
        run.unstamped(Unstamped::Failed, true, || format!("writing the stamp of a {} packet failed", hook.kind.name()));
        return;
    };
    let size = stamped.size();

    // The packet's data is shared with every other output of its encoder, so
    // it is replaced, never written: one block holding the reference count
    // libobs expects, then the stamped access unit. libobs frees it with
    // obs_encoder_packet_release(). add_caption() in libobs/obs-output.c
    // replaces a packet the same way. Each output of the encoder has its own
    // packet, which its own hook stamps.
    //
    // SAFETY: bmalloc() returns a block of the size asked for, aligned for
    // any type, or ends the process.
    let block = unsafe { sys::bmalloc(size_of::<c_long>() + size) }.cast::<c_long>();

    // SAFETY: the block has room for the count and `size` bytes after it,
    // which the parts fill exactly; they're the packet's old data and a
    // buffer of `stamped`'s own, neither of them in the new block. The old
    // data is read for the last time before the packet is released, which may
    // free it. The packet is libobs's own for the call, and is given back
    // whole: as it was, but for its data.
    unsafe {
        block.write(1);
        let data = block.add(1).cast::<u8>();
        let mut at = data;

        for part in stamped.parts() {
            ptr::copy_nonoverlapping(part.as_ptr(), at, part.len());
            at = at.add(part.len());
        }

        let backup = *pkt;

        sys::obs_encoder_packet_release(pkt);
        *pkt = backup;
        pkt.data = data;
        pkt.size = size;
    }
    run.stamped += 1;
    // Where the instant just stamped falls on the frame grid: a few integer
    // divisions.
    if let Some(rate) = rate {
        run.meter.get_or_insert_with(|| Meter::new(rate)).frame(time.cts, utc_ns);
    }
}

/// libobs's packet callback: an entry point, on the output's interleave
/// thread.
unsafe extern "C" fn stamp_packet(
    _output: *mut sys::obs_output_t,
    pkt: *mut sys::encoder_packet,
    pkt_time: *mut sys::encoder_packet_time,
    param: *mut c_void,
) {
    diagnostics::guard((), || {
        // SAFETY: param is the hook this callback was added with, which
        // unhook() frees only once the callback is removed. libobs passes a
        // packet that's its own for the call, and a time that's null or
        // valid for it.
        let (hook, pkt, time) = unsafe { (&*param.cast::<Hook>(), pkt.as_mut(), pkt_time.as_ref()) };

        if let Some(pkt) = pkt {
            stamp(hook, pkt, time);
        }
    });
}

/// The run's transaction, finished: what the output was, and how its stamping
/// went.
fn finish_transaction(hook: &Hook, run: &mut Run) {
    let mut transaction = mem::take(&mut run.transaction);
    // SAFETY: the hook's output is alive, by its reference, and its ID is
    // null or a terminated string.
    let output = unsafe { obs::string(sys::obs_output_get_id(hook.output)) }.unwrap_or_default();
    let or_none = |text: &'_ String| if text.is_empty() { "none".to_owned() } else { text.clone() };
    let count = |why: Unstamped| run.unstamped[why as usize];

    transaction.set("output", output.as_str());
    transaction.set("codec", or_none(&run.codec).as_str());
    transaction.set("encoder", or_none(&run.encoder).as_str());
    transaction.set("frames.stamped", run.stamped);
    for (key, &frames) in UNSTAMPED_DATA.iter().zip(&run.unstamped) {
        transaction.set(key, frames);
    }
    transaction.set("clock.pairings_failed", run.pairings_failed);
    // The clock slide as the run ended, so that stamps meant to be that far
    // behind aren't taken for a clock that far off (AGENTS.md, "The clock
    // slide").
    transaction.set("clock.slide_ms", clock::slide_ns() / 1_000_000);
    transaction.set("clock.jumps", u64::from(run.jumps));
    transaction.set("clock.jump_ms", run.jump_ms.as_slice());
    transaction.set("clock.jump_at_s", run.jump_at_s.as_slice());
    if let Some((rate, measured)) = run.measured() {
        transaction.set("grid.rate", format!("{}/{}", rate.num(), rate.den()).as_str());
        transaction.set("grid.frames", measured.grid_frames);
        transaction.set("grid.phase_first_ns", measured.first.phase_ns);
        transaction.set("grid.phase_last_ns", measured.last.phase_ns);
        transaction.set("grid.phase_min_ns", measured.phase_min_ns);
        transaction.set("grid.phase_max_ns", measured.phase_max_ns);
        if let Some(drift_ppb) = measured.drift_ppb {
            transaction.set("clock.drift_ppb", drift_ppb);
        }
    }

    // A codec that isn't stamped, and a clock not yet paired, aren't faults.
    let fault = [Unstamped::Timing, Unstamped::Slice, Unstamped::Failed].into_iter().any(|why| count(why) > 0);

    transaction.end(if fault {
        Status::InternalError
    } else if count(Unstamped::Codec) > 0 {
        Status::Unimplemented
    } else {
        Status::Ok
    });
}

/// How a run's frames fell on the frame grid, for OBS's log.
fn grid_text(rate: FrameRate, measured: &Measured) -> String {
    let ms = |ns: i64| ns as f64 / 1e6;
    let drift = measured
        .drift_ppb
        .map_or_else(String::new, |ppb| format!("; the clock ran {:+.3} ppm against OBS's", ppb as f64 / 1e3));

    format!(
        "against ST 2059-1's frame grid at {}/{} fps: {} frames over {} of the grid's; the first {:+.3} ms from its \
         alignment point, the last {:+.3} ms, all within {:+.3} to {:+.3} ms{drift}",
        rate.num(),
        rate.den(),
        measured.frames,
        measured.grid_frames,
        ms(measured.first.phase_ns),
        ms(measured.last.phase_ns),
        ms(measured.phase_min_ns),
        ms(measured.phase_max_ns)
    )
}

/// Stops stamping the output of a kind, if one is under way.
pub fn unhook(kind: Output) {
    let hook = {
        let mut hooks = obs::lock(&HOOKS);
        let Some(at) = hooks.iter().position(|hook| hook.kind == kind) else {
            return;
        };

        hooks.swap_remove(at)
    };

    // libobs calls packet callbacks holding the mutex that removing one
    // takes, so none is running once this returns, and the run is the UI
    // thread's.
    //
    // SAFETY: the output is alive, by the hook's reference, and the callback
    // and its param are the ones it was added with.
    unsafe { sys::obs_output_remove_packet_callback(hook.output, Some(stamp_packet), hook.param()) };

    let mut run = obs::lock(&hook.run);
    // SAFETY: the output is alive, and its name is null or a terminated
    // string.
    let name = unsafe { obs::string(sys::obs_output_get_name(hook.output)) }.unwrap_or_default();

    obs::info(&format!("stopped stamping the {}, output '{name}': {} frames stamped", kind.name(), run.stamped));
    if let Some((rate, measured)) = run.measured() {
        obs::info(&grid_text(rate, &measured));
    }
    finish_transaction(&hook, &mut run);
    if kind == Output::Stream {
        diagnostics::untag("encoder");
        diagnostics::untag("codec");
    }
    drop(run);
    // SAFETY: the hook's own reference, which nothing uses after this.
    unsafe { sys::obs_output_release(hook.output) };
}

/// Stops stamping every output under way.
pub fn unhook_all() {
    for kind in Output::ALL {
        unhook(kind);
    }
}

/// Warns over OBS's window, as the stream starts, if a video encoder of its
/// output makes a codec that isn't stamped, naming the first such; the packet
/// callback only logs it, at its first frame. The frontend has set the
/// encoders by `STREAMING_STARTING` (`OBSBasic::StartStreaming`).
fn check_codecs(output: *const sys::obs_output_t) {
    let mut first: Option<String> = None;

    for index in 0..sys::MAX_OUTPUT_VIDEO_ENCODERS as usize {
        // SAFETY: the caller's output is alive, and has an encoder or null at
        // every index below the most it can have.
        let encoder = unsafe { sys::obs_output_get_video_encoder2(output, index) };
        // SAFETY: the output's encoder, if it has one, lives as long as the
        // output keeps it, which is through the stream's start.
        let name = unsafe { encoder_codec(encoder) };

        if encoder.is_null() || name.and_then(stamped_codec).is_some() {
            continue;
        }
        // SAFETY: the encoder is alive, and its ID is null or a terminated
        // string of its registration.
        let id = unsafe { sys::obs_encoder_get_id(encoder) };
        // SAFETY: as above.
        let id_text = unsafe { obs::string(id) };

        obs::warning(&format!(
            "the stream's video encoder {} makes {}, which isn't stamped: only H.264 and HEVC are",
            id_text.as_deref().unwrap_or("unknown"),
            name.map_or_else(|| "an unknown codec".into(), CStr::to_string_lossy)
        ));
        if first.is_none() {
            // SAFETY: the ID is a terminated string, and the display name
            // libobs returns for it is null or one.
            let display =
                if id.is_null() { None } else { unsafe { obs::string(sys::obs_encoder_get_display_name(id)) } };

            first = Some(display.or(id_text).unwrap_or_else(|| "unknown".to_owned()));
        }
    }
    if let Some(first) = first {
        dialog::warn(c"CodecWarning", Some(&first));
    }
}

/// Starts stamping the frontend's output of a kind, as it starts: the
/// frontend sends its `..._STARTING` event before it starts the output. A
/// stream whose codec isn't stamped gets a warning over OBS's window, since
/// its stamps are what a receiver lines it up by; any other output, only a
/// line in the log.
pub fn hook(kind: Output) {
    let output = kind.get();

    if output.is_null() {
        let text = format!("the {} is starting without an output, so it isn't stamped", kind.name());

        obs::warning(&text);
        diagnostics::error(&text);
        return;
    }
    if kind == Output::Stream {
        check_codecs(output);
    }
    if obs::lock(&HOOKS).iter().any(|hook| hook.kind == kind && hook.output == output) {
        // SAFETY: the reference just taken, which the hook has its own of.
        unsafe { sys::obs_output_release(output) };
        return;
    }
    unhook(kind);

    // SAFETY: it takes no arguments, and reads a clock.
    let started_ns = unsafe { sys::os_gettime_ns() };
    let hook = Box::new(Hook { kind, output, started_ns, run: Mutex::new(Run::new(kind)) });

    // SAFETY: the output is alive, by the reference the hook now has, and the
    // hook stays where it is, in its box, until unhook() has removed the
    // callback.
    unsafe { sys::obs_output_add_packet_callback(output, Some(stamp_packet), hook.param()) };
    // SAFETY: the output is alive, and its name is null or a terminated
    // string.
    let name = unsafe { obs::string(sys::obs_output_get_name(output)) }.unwrap_or_default();

    obs::info(&format!("stamping the {}, output '{name}'", kind.name()));
    obs::lock(&HOOKS).push(hook);
}
