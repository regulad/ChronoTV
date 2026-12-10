// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hooks OBS's stream output and stamps every video packet it sends
//! (AGENTS.md, "The hook"). The frontend's events run on the UI thread, which
//! alone hooks and unhooks; the packet callback runs on the output's
//! interleave thread, which alone touches a stream's tracker and counts while
//! it's hooked. Each stream is a transaction (AGENTS.md, "Diagnostics").

use std::ffi::{CStr, c_long, c_void};
use std::sync::Mutex;
use std::{mem, ptr, slice};

use chronotv_core::FrameRate;
use chronotv_core::bitstream::{self, Codec, Stamp};
use chronotv_core::grid::{Measured, Meter};
use chronotv_core::timestamp::{self, OffsetTracker, status};

use crate::diagnostics::{self, Status, Transaction};
use crate::{clock, dialog, obs, sys};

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

/// Their names in the stream's transaction, in [`Unstamped`]'s order.
const UNSTAMPED_DATA: [&str; 5] = [
    "frames.unstamped.codec",
    "frames.unstamped.timing",
    "frames.unstamped.slice",
    "frames.unstamped.clock",
    "frames.unstamped.failed",
];

/// The clock's jumps a stream's transaction lists; it counts them all.
const MAX_JUMPS: usize = 64;

/// A stream's stamping: the interleave thread's while the output is hooked.
struct Stream {
    tracker: OffsetTracker,
    /// For the diagnostics: the stream's transaction, and what it carries.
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

impl Stream {
    fn new() -> Self {
        Self {
            tracker: OffsetTracker::default(),
            transaction: diagnostics::begin("stream", "obs.stream"),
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

    /// Counts a frame that went unstamped. The first of a stream for each
    /// reason goes in OBS's log, and to the diagnostics: as an error if it's
    /// a fault, as a warning if not. What `text` makes names nothing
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
    /// A strong reference.
    output: *mut sys::obs_output_t,
    /// `os_gettime_ns()` as the stream started.
    started_ns: u64,
    stream: Mutex<Stream>,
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

/// The stream under way: the UI thread's.
static CURRENT: Mutex<Option<Box<Hook>>> = Mutex::new(None);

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
    let mut stream = obs::lock(&hook.stream);
    let stream = &mut *stream;

    if stream.encoder.is_empty() && !pkt.encoder.is_null() {
        // SAFETY: the packet's encoder is alive while its packet is sent, and
        // each name is null or a terminated string.
        let (id, codec) = unsafe {
            (obs::string(sys::obs_encoder_get_id(pkt.encoder)), obs::string(sys::obs_encoder_get_codec(pkt.encoder)))
        };

        stream.encoder = id.unwrap_or_else(|| "unknown".to_owned());
        stream.codec = codec.unwrap_or_else(|| "unknown".to_owned());
        // Before any error of the stream's, so that each names them, until
        // unhook() takes them off. Once a stream: setting a tag allocates.
        diagnostics::tag("encoder", &stream.encoder);
        diagnostics::tag("codec", &stream.codec);
    }

    // SAFETY: the packet's encoder is alive while its packet is sent.
    let name = unsafe { encoder_codec(pkt.encoder) };
    let Some(codec) = name.and_then(stamped_codec) else {
        stream.unstamped(Unstamped::Codec, false, || {
            let name = name.map_or_else(|| "an unknown codec".into(), CStr::to_string_lossy);

            format!("not stamping video encoded as {name}: only H.264 and HEVC are stamped")
        });
        return;
    };

    // libobs passes no timing when it finds none for the packet's PTS.
    let Some(time) = time else {
        stream.unstamped(Unstamped::Timing, true, || {
            "a video packet came without its render time, and isn't stamped".to_owned()
        });
        return;
    };

    // SAFETY: the packet's data is that many bytes, which nothing writes
    // while libobs sends the packet: its data is shared, never written.
    let au = unsafe { slice::from_raw_parts(pkt.data, pkt.size) };

    if bitstream::sei_offset(codec, au).is_none() {
        stream.unstamped(Unstamped::Slice, true, || "a video packet has no Annex B slice to stamp".to_owned());
        return;
    }

    // Paired on every frame: a few microseconds of work, which follows the
    // system clock as NTP or an operator moves it. A failed pairing keeps the
    // last offset.
    if let Some(offset_ns) = clock::offset() {
        let last_ns = stream.tracker.offset_ns().unwrap_or(0);

        stream.tracker.update(offset_ns);
        // The tracker's pending bits are taken with every stamped frame, so a
        // discontinuity pending now is this step's.
        if stream.tracker.discontinuity_pending() {
            if stream.jump_ms.len() < MAX_JUMPS {
                // SAFETY: it takes no arguments, and reads a clock.
                let now_ns = unsafe { sys::os_gettime_ns() };

                stream.jump_ms.push(offset_ns.saturating_sub(last_ns) as f64 / 1e6);
                stream.jump_at_s.push(now_ns.saturating_sub(hook.started_ns) as f64 / 1e9);
            }
            stream.jumps = stream.jumps.saturating_add(1);
        }
    } else {
        stream.pairings_failed += 1;
        if stream.pairings_failed == 1 {
            let text = format!("couldn't pair the clocks within {} ns; keeping the last offset", clock::MAX_BRACKET_NS);

            obs::warning(&text);
            diagnostics::warning(&text);
        }
    }
    let Some(offset_ns) = stream.tracker.offset_ns() else {
        stream.unstamped(Unstamped::Clock, false, || {
            "a video packet came before the clocks could be paired, and isn't stamped".to_owned()
        });
        return;
    };

    let utc_ns = time.cts.cast_signed().wrapping_add(offset_ns);
    let status = stream.tracker.take_status();
    // SAFETY: the packet's encoder is alive while its packet is sent, and
    // isn't null, since it has a codec.
    let rate = unsafe { frame_rate(pkt.encoder) };
    let time_code = match codec {
        Codec::Hevc => rate.and_then(|rate| timestamp::time_code(utc_ns, rate, status & status::DISCONTINUITY != 0)),
        Codec::H264 => None,
    };
    let stamp = Stamp { status, misp_us: timestamp::misp_us(utc_ns), time_code };

    let Some(stamped) = bitstream::stamp_access_unit(codec, &stamp, au) else {
        stream.unstamped(Unstamped::Failed, true, || "writing a video packet's stamp failed".to_owned());
        return;
    };
    let size = stamped.size();

    // The packet's data is shared with every other output of its encoder, so
    // it is replaced, never written: one block holding the reference count
    // libobs expects, then the stamped access unit. libobs frees it with
    // obs_encoder_packet_release(). add_caption() in libobs/obs-output.c
    // replaces a packet the same way.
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
    stream.stamped += 1;
    // Where the instant just stamped falls on the frame grid: a few integer
    // divisions.
    if let Some(rate) = rate {
        stream.meter.get_or_insert_with(|| Meter::new(rate)).frame(time.cts, utc_ns);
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

/// The stream's transaction, finished: what the stream was, and how its
/// stamping went.
fn finish_transaction(hook: &Hook, stream: &mut Stream) {
    let mut transaction = mem::take(&mut stream.transaction);
    // SAFETY: the hook's output is alive, by its reference, and its ID is
    // null or a terminated string.
    let output = unsafe { obs::string(sys::obs_output_get_id(hook.output)) }.unwrap_or_default();
    let or_none = |text: &'_ String| if text.is_empty() { "none".to_owned() } else { text.clone() };
    let count = |why: Unstamped| stream.unstamped[why as usize];

    transaction.set("output", output.as_str());
    transaction.set("codec", or_none(&stream.codec).as_str());
    transaction.set("encoder", or_none(&stream.encoder).as_str());
    transaction.set("frames.stamped", stream.stamped);
    for (key, &frames) in UNSTAMPED_DATA.iter().zip(&stream.unstamped) {
        transaction.set(key, frames);
    }
    transaction.set("clock.pairings_failed", stream.pairings_failed);
    transaction.set("clock.jumps", u64::from(stream.jumps));
    transaction.set("clock.jump_ms", stream.jump_ms.as_slice());
    transaction.set("clock.jump_at_s", stream.jump_at_s.as_slice());
    if let Some((rate, measured)) = stream.measured() {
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

/// How a stream's frames fell on the frame grid, for OBS's log.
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

/// Stops stamping the stream under way, if there is one.
pub fn unhook() {
    let Some(hook) = obs::lock(&CURRENT).take() else {
        return;
    };

    // libobs calls packet callbacks holding the mutex that removing one
    // takes, so none is running once this returns, and the counts are the UI
    // thread's.
    //
    // SAFETY: the output is alive, by the hook's reference, and the callback
    // and its param are the ones it was added with.
    unsafe { sys::obs_output_remove_packet_callback(hook.output, Some(stamp_packet), hook.param()) };

    let mut stream = obs::lock(&hook.stream);
    // SAFETY: the output is alive, and its name is null or a terminated
    // string.
    let name = unsafe { obs::string(sys::obs_output_get_name(hook.output)) }.unwrap_or_default();

    obs::info(&format!("stopped stamping output '{name}': {} frames stamped", stream.stamped));
    if let Some((rate, measured)) = stream.measured() {
        obs::info(&grid_text(rate, &measured));
    }
    finish_transaction(&hook, &mut stream);
    diagnostics::untag("encoder");
    diagnostics::untag("codec");
    drop(stream);
    // SAFETY: the hook's own reference, which nothing uses after this.
    unsafe { sys::obs_output_release(hook.output) };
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

/// Starts stamping OBS's stream output, as the stream starts.
pub fn hook_streaming_output() {
    // SAFETY: it takes no arguments, and returns null or a new reference.
    let output = unsafe { sys::obs_frontend_get_streaming_output() };

    if output.is_null() {
        let text = "the stream is starting without a stream output, so it isn't stamped";

        obs::warning(text);
        diagnostics::error(text);
        return;
    }
    check_codecs(output);
    if obs::lock(&CURRENT).as_ref().is_some_and(|hook| hook.output == output) {
        // SAFETY: the reference just taken, which the hook has its own of.
        unsafe { sys::obs_output_release(output) };
        return;
    }
    unhook();

    // SAFETY: it takes no arguments, and reads a clock.
    let started_ns = unsafe { sys::os_gettime_ns() };
    let hook = Box::new(Hook { output, started_ns, stream: Mutex::new(Stream::new()) });

    // SAFETY: the output is alive, by the reference the hook now has, and the
    // hook stays where it is, in its box, until unhook() has removed the
    // callback.
    unsafe { sys::obs_output_add_packet_callback(output, Some(stamp_packet), hook.param()) };
    // SAFETY: the output is alive, and its name is null or a terminated
    // string.
    let name = unsafe { obs::string(sys::obs_output_get_name(output)) }.unwrap_or_default();

    obs::info(&format!("stamping output '{name}'"));
    *obs::lock(&CURRENT) = Some(hook);
}
