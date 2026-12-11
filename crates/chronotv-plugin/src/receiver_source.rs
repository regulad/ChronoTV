// SPDX-License-Identifier: AGPL-3.0-or-later

//! The receiver source (AGENTS.md, "Receiving"): **ChronoTV Receiver**
//! (`chronotv_receiver`) takes a stamped stream in, and shows, in each frame
//! OBS renders, the stream's frame of the same place on the frame grid, by
//! OBS's clock slid back by how late the stream comes (AGENTS.md, "The clock
//! slide"). Its settings are the stream's URL, its format, as FFmpeg names
//! it ([`S_INPUT_FORMAT`]), and whether to decode on the GPU: the slide is
//! the only control of how far behind real time it shows the stream, as
//! Parker decided (2026-12-10).
//!
//! It's an asynchronous source, whose frames libobs converts and draws as it
//! does a Media Source's, but one that libobs shows unbuffered: each frame
//! OBS renders shows the last frame the source handed it, whatever its
//! timestamp (`ready_async_frame` in `libobs/obs-source.c`). The source
//! hands it one from a tick callback, which libobs runs before it ticks any
//! source (`tick_sources` in `libobs/obs-video.c`), so the frame shows in the
//! frame OBS is about to render, whose `cts` is `obs_get_video_frame_time()`:
//! the instant that frame's stamp will carry if OBS streams it. Through the
//! pairing of clocks that the stamps use (`chronotv_obs::clock`), the slide
//! included, that's a frame `n` of the grid, and the source hands libobs the
//! stream's frame `n`, or nothing, which keeps the frame before, where that
//! one hasn't come.
//!
//! `chronotv-receive` reads and decodes the stream, with the FFmpeg that OBS
//! ships, which `chronotv.dll` links, as OBS's Media Source decodes, on two
//! threads of its own, which run outside the diagnostics' crash filter. The
//! source leaves out the stream's audio.
//!
//! Its log lines name the stream's URL, which can hold an SRT passphrase:
//! they stay in OBS's log, and none goes to the diagnostics.
//!
//! It warns over OBS's window, as Parker asked (2026-12-10), where the stream
//! comes too late for OBS's frames, with the clock slide that would take it
//! in; where it has no MISB ST 0604 stamps; and where its frames are off the
//! frame grid by more than a line of their video (`chronotv_receive::judge`,
//! [`Judging`]). As Parker asked (2026-12-10), it warns too where the
//! stream's codec is one ChronoTV doesn't stamp ([`warn_codec`]), and where
//! hardware decoding is on and the stream is decoded in software all the
//! same ([`warn_software`]). The warnings name the source, not its URL.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::{Arc, Mutex};

use chronotv_core::{FrameRate, grid};
use chronotv_receive::judge::{self, Judge, Recent, Warning};
use chronotv_receive::{Counts, Layout, Picture, Receiver, Space, Transfer};

use crate::{clock, diagnostics, dialog, obs, sys};

const S_URL: &CStr = c"url";
/// FFmpeg's name for the stream's format, as the Media Source names the same
/// setting: `mpegts` by default, which SRT carries, as Parker asked, so that
/// FFmpeg reads a stream as that from its first byte, rather than tell its
/// format from those bytes as each stream starts. Empty, it tells.
const S_INPUT_FORMAT: &CStr = c"input_format";
const DEFAULT_INPUT_FORMAT: &CStr = c"mpegts";
/// The Media Source's name for the same setting.
const S_HW_DECODE: &CStr = c"hw_decode";

/// How many frames of OBS's go between the source's lines in the log.
const REPORT_FRAMES: u64 = 600;

/// How many frames of OBS's go into each judgment of the stream
/// ([`Judging`]): 2 s at 60 frames per second.
const JUDGE_FRAMES: u64 = 120;

/// What the source counts of its own frames: those it asked the stream for,
/// those it got, and those it held the frame before for, since the first one
/// it got.
#[derive(Clone, Copy, Default)]
struct Tally {
    asked: u64,
    shown: u64,
    held: u64,
    /// The least and the most that a frame it showed was stamped before the
    /// frame of OBS's it was shown in, in nanoseconds: the latency, give or
    /// take where the stream's frames and OBS's fall on the grid.
    behind_ns: Option<(i64, i64)>,
}

impl Tally {
    /// Counts a frame shown, stamped `behind_ns` before OBS's.
    fn show(&mut self, behind_ns: Option<i64>) {
        self.shown += 1;
        if let Some(behind_ns) = behind_ns {
            let (least, most) = self.behind_ns.unwrap_or((behind_ns, behind_ns));

            self.behind_ns = Some((least.min(behind_ns), most.max(behind_ns)));
        }
    }
}

/// The stream, judged over a window of [`JUDGE_FRAMES`] of OBS's at a time
/// (`chronotv_receive::judge`). A new clock slide starts the window over,
/// since the frames' turns move with it, and lateness is warned of once under
/// each slide: a slide that's still too little is warned of again.
#[derive(Default)]
struct Judging {
    /// OBS's frames in the window so far.
    frames: u64,
    /// The clock slide the window is under, in nanoseconds.
    slide_ns: Option<i64>,
    judge: Judge,
}

/// What the source is set to receive.
#[derive(Clone, PartialEq, Eq)]
struct Settings {
    url: String,
    /// FFmpeg's name for the stream's format, or empty, for FFmpeg to tell.
    format: String,
    /// Whether to decode on the GPU where it can.
    hardware: bool,
}

struct Showing {
    settings: Settings,
    receiver: Option<Receiver>,
    /// The clocks' last pairing, kept through a failed one.
    offset_ns: Option<i64>,
    tally: Tally,
    judging: Judging,
    /// Whether it warned that the stream is decoded in software although
    /// hardware decoding is on: once for the stream.
    warned_software: bool,
    /// Whether it warned that the stream's codec is one ChronoTV doesn't
    /// stamp: once for the stream.
    warned_codec: bool,
}

struct Source {
    /// libobs's source, which outlives this.
    source: *mut sys::obs_source_t,
    showing: Mutex<Showing>,
}

/// Judges the window, once it's [`JUDGE_FRAMES`] long, and warns of what the
/// judge finds. A stream whose codec was warned of has no stamps for that
/// reason, which isn't warned of again.
fn judge(
    judging: &mut Judging,
    receiver: &Receiver,
    rate: FrameRate,
    codec_warned: bool,
    url: &str,
    source: *mut sys::obs_source_t,
) {
    let slide_ns = clock::slide_ns();

    if judging.slide_ns != Some(slide_ns) {
        if judging.slide_ns.is_some() {
            judging.judge.restart_late();
        }
        (judging.slide_ns, judging.frames) = (Some(slide_ns), 0);
        // Judged by the turns before the change.
        receiver.recent();
        return;
    }
    judging.frames += 1;
    if judging.frames < JUDGE_FRAMES {
        return;
    }
    judging.frames = 0;
    let recent = receiver.recent();
    let span_ns =
        i64::try_from(i128::from(JUDGE_FRAMES) * i128::from(rate.den()) * 1_000_000_000 / i128::from(rate.num()))
            .unwrap_or(i64::MAX);
    for warning in judging.judge.window(&recent, span_ns) {
        if !(codec_warned && matches!(warning, Warning::Unstamped)) {
            warn(warning, &recent, slide_ns, url, source);
        }
    }
}

/// Warns of what the judge found, in OBS's log, by the stream's URL, and over
/// OBS's window, by the source's name.
fn warn(warning: Warning, recent: &Recent, slide_ns: i64, url: &str, source: *mut sys::obs_source_t) {
    // SAFETY: libobs's source outlives this one's data, and its name is a
    // terminated string, copied before anything can rename it.
    let name = unsafe { obs::string(sys::obs_source_get_name(source)) }.unwrap_or_default();

    match warning {
        Warning::Late { behind_ns } => {
            let suggested_ns = judge::slide_for(slide_ns, behind_ns, clock::SLIDE_MIN_NS);
            let behind = format!("{:.2} s", behind_ns as f64 / 1e9);
            // How far back, without its sign, which the text puts before it.
            let back = format!("{:.1} s", -(suggested_ns as f64) / 1e9);
            obs::warning(&format!(
                "the receiver of {url} gets its stream too late: {} of its last {} frames came after their turn, the \
                 latest {behind} after it, under a clock slide of {:+.3} s; a slide of {:+.1} s would take them in",
                recent.late,
                recent.stamped,
                slide_ns as f64 / 1e9,
                suggested_ns as f64 / 1e9,
            ));
            dialog::warn(c"ReceiverSource.LateWarning", &[&name, &behind, &back]);
        }
        Warning::Unstamped => {
            obs::warning(&format!(
                "the receiver of {url} gets frames without MISB ST 0604 stamps, which have no place on the grid: {} of \
                 its last {}",
                recent.unstamped,
                recent.unstamped + recent.stamped,
            ));
            dialog::warn(c"ReceiverSource.UnstampedWarning", &[&name]);
        }
        Warning::OffGrid { farthest_ns } => {
            let farthest = format!("{:.3} ms", farthest_ns as f64 / 1e6);
            obs::warning(&format!(
                "the receiver of {url} gets frames off ST 2059-1's frame grid: most of them, for {} s straight, were \
                 rendered more than a line of their video from their alignment points, by their stamps, up to \
                 {farthest}",
                judge::OFF_GRID_NS / 1_000_000_000,
            ));
            dialog::warn(c"ReceiverSource.OffGridWarning", &[&name, &farthest]);
        }
    }
}

/// Warns, once for the stream, where hardware decoding is on and the stream
/// is decoded in software all the same: no GPU on this computer decodes its
/// codec, or FFmpeg fell back to software for it, as for a profile the GPU
/// lacks (`chronotv_receive::Decoder::refused_hardware`).
fn warn_software(warned: &mut bool, receiver: &Receiver, url: &str, source: *mut sys::obs_source_t) {
    // A stream of a codec ChronoTV doesn't stamp shows no frames, however
    // it's decoded (warn_codec()).
    if *warned || receiver.unstamped_codec().is_some() {
        return;
    }
    let Some(codec) = receiver.software_instead() else { return };
    *warned = true;
    // SAFETY: as in warn().
    let name = unsafe { obs::string(sys::obs_source_get_name(source)) }.unwrap_or_default();

    obs::warning(&format!(
        "the receiver of {url} decodes its {codec} stream in software: hardware decoding is on, but no GPU here decodes \
         it"
    ));
    dialog::warn(c"ReceiverSource.SoftwareWarning", &[&name, codec]);
}

/// Warns, once for the stream, as Parker asked (2026-12-10), where its codec
/// is one that ChronoTV doesn't stamp, H.264 and HEVC's being the only ones
/// it does (AGENTS.md, "Scope"): its frames carry no stamp, so none has a
/// place on the grid, and the source shows none.
fn warn_codec(warned: &mut bool, receiver: &Receiver, url: &str, source: *mut sys::obs_source_t) {
    if *warned {
        return;
    }
    let Some(codec) = receiver.unstamped_codec() else { return };
    *warned = true;
    // SAFETY: as in warn().
    let name = unsafe { obs::string(sys::obs_source_get_name(source)) }.unwrap_or_default();

    obs::warning(&format!(
        "the receiver of {url} gets a stream in {codec}, which ChronoTV doesn't stamp: it shows none of its frames"
    ));
    dialog::warn(c"ReceiverSource.CodecWarning", &[&name, codec]);
}

/// A line for the log: how the source's frames came.
fn report(showing: &Showing, counts: Counts) -> String {
    let Tally { asked, shown, held, behind_ns } = showing.tally;
    let behind = behind_ns.map_or_else(String::new, |(least, most)| {
        format!(
            ", stamped {:.3} to {:.3} ms before the frames they were shown in",
            least as f64 / 1e6,
            most as f64 / 1e6
        )
    });
    let margin = counts.margin_ns.map_or_else(String::new, |(least, most)| {
        format!("; they came {:.1} to {:.1} ms before their turn", least as f64 / 1e6, most as f64 / 1e6)
    });

    format!(
        "the receiver of {} asked for {asked} frames, under a clock slide of {:+.3} s: it showed {shown}{behind}, and \
         held the frame before for {held} since its first; the stream opened {} times, and had {} packets, {} frames \
         with a stamp and {} without, {} of them too late{margin}",
        showing.settings.url,
        clock::slide_ns() as f64 / 1e9,
        counts.connections,
        counts.packets,
        counts.stamped,
        counts.unstamped,
        counts.late,
    )
}

/// Starts receiving what the settings name, or nothing for an empty URL.
fn receive(settings: &Settings) -> Option<Receiver> {
    if settings.url.is_empty() {
        return None;
    }
    obs::info(&format!(
        "a receiver source takes {} in, {}, decoding on the GPU {}",
        settings.url,
        if settings.format.is_empty() {
            "in the format FFmpeg tells".to_owned()
        } else {
            format!("in FFmpeg's input format {:?}", settings.format)
        },
        if settings.hardware { "where it can" } else { "never" }
    ));
    let log = Box::new(|line: String| obs::info(&format!("receiver: {line}")));
    Some(Receiver::start(&settings.url, &settings.format, settings.hardware, log))
}

/// A source's settings. A latency that a scene saved from an earlier build
/// gives it is left alone, and does nothing.
///
/// # Safety
///
/// `settings` must be a source's settings.
unsafe fn settings_of(settings: *mut sys::obs_data_t) -> Settings {
    // SAFETY: the names are terminated, and libobs returns a terminated
    // string, which is copied before the settings change.
    let (url, format, hardware) = unsafe {
        (
            obs::string(sys::obs_data_get_string(settings, S_URL.as_ptr())),
            obs::string(sys::obs_data_get_string(settings, S_INPUT_FORMAT.as_ptr())),
            sys::obs_data_get_bool(settings, S_HW_DECODE.as_ptr()),
        )
    };

    Settings {
        url: url.unwrap_or_default().trim().to_owned(),
        format: format.unwrap_or_default().trim().to_owned(),
        hardware,
    }
}

/// OBS's name for a picture's layout (`enum video_format`).
const fn video_format(layout: Layout) -> sys::video_format {
    match layout {
        Layout::I420 => sys::VIDEO_FORMAT_I420,
        Layout::Yuy2 => sys::VIDEO_FORMAT_YUY2,
        Layout::I422 => sys::VIDEO_FORMAT_I422,
        Layout::I210 => sys::VIDEO_FORMAT_I210,
        Layout::I444 => sys::VIDEO_FORMAT_I444,
        Layout::I412 => sys::VIDEO_FORMAT_I412,
        Layout::Uyvy => sys::VIDEO_FORMAT_UYVY,
        Layout::Yvyu => sys::VIDEO_FORMAT_YVYU,
        Layout::Nv12 => sys::VIDEO_FORMAT_NV12,
        Layout::Rgba => sys::VIDEO_FORMAT_RGBA,
        Layout::Bgra => sys::VIDEO_FORMAT_BGRA,
        Layout::I40a => sys::VIDEO_FORMAT_I40A,
        Layout::I010 => sys::VIDEO_FORMAT_I010,
        Layout::I42a => sys::VIDEO_FORMAT_I42A,
        Layout::Yuva => sys::VIDEO_FORMAT_YUVA,
        Layout::Ya2l => sys::VIDEO_FORMAT_YA2L,
        Layout::Bgrx => sys::VIDEO_FORMAT_BGRX,
        Layout::P010 => sys::VIDEO_FORMAT_P010,
    }
}

/// OBS's name for a picture's color space (`enum video_colorspace`).
const fn video_colorspace(space: Space) -> sys::video_colorspace {
    match space {
        Space::Default => sys::VIDEO_CS_DEFAULT,
        Space::Bt601 => sys::VIDEO_CS_601,
        Space::Bt709 => sys::VIDEO_CS_709,
        Space::Srgb => sys::VIDEO_CS_SRGB,
        Space::Bt2100Pq => sys::VIDEO_CS_2100_PQ,
        Space::Bt2100Hlg => sys::VIDEO_CS_2100_HLG,
    }
}

/// OBS's name for a picture's transfer (`enum video_trc`), as the byte a
/// frame holds it in.
const fn video_trc(transfer: Transfer) -> u8 {
    (match transfer {
        Transfer::Default => sys::VIDEO_TRC_DEFAULT,
        Transfer::Srgb => sys::VIDEO_TRC_SRGB,
        Transfer::Pq => sys::VIDEO_TRC_PQ,
        Transfer::Hlg => sys::VIDEO_TRC_HLG,
    }) as u8
}

/// Hands libobs a picture, to show in the frame it's about to render, which
/// is `timestamp`: it copies the planes at once, and converts them to RGB on
/// the GPU, by the matrix and range OBS's media pipeline gives such a frame
/// (`mp_media_next_video` in `shared/media-playback/media-playback/media.c`).
/// Its peak brightness is left unknown, as that pipeline leaves it for a
/// stream that MPEG-TS carries (`chronotv_receive`'s `decode.rs`).
fn output(source: *mut sys::obs_source_t, picture: &Picture, timestamp: u64) {
    let color = picture.color();
    let mut frame = sys::obs_source_frame {
        width: picture.width(),
        height: picture.height(),
        timestamp,
        format: video_format(picture.layout()),
        full_range: color.full_range,
        trc: video_trc(color.transfer),
        ..Default::default()
    };
    for (plane, (rows, stride)) in picture.planes().take(sys::MAX_AV_PLANES as usize).enumerate() {
        let Ok(stride) = u32::try_from(stride) else { return };

        frame.data[plane] = rows.as_ptr().cast_mut();
        frame.linesize[plane] = stride;
    }
    let range = if color.full_range { sys::VIDEO_RANGE_FULL } else { sys::VIDEO_RANGE_DEFAULT };
    // SAFETY: libobs fills the frame's arrays, of the sizes it declares them
    // with. It reads the planes, which the picture keeps until this returns,
    // as it copies them into a frame of its own (`cache_video`), and keeps
    // no pointer into them; the source is libobs's, alive until destroy()
    // has removed the callback that calls this.
    unsafe {
        let known = sys::video_format_get_parameters_for_format(
            video_colorspace(color.space),
            range,
            frame.format,
            frame.color_matrix.as_mut_ptr(),
            frame.color_range_min.as_mut_ptr(),
            frame.color_range_max.as_mut_ptr(),
        );
        if known {
            sys::obs_source_output_video(source, &raw const frame);
        }
    }
}

/// Asks the stream for the frame that belongs to the frame OBS is about to
/// render, and counts what it got: the picture, and that frame's time.
fn take(source: &Source) -> Option<(Arc<Picture>, u64)> {
    let mut showing = obs::lock(&source.showing);
    let showing = &mut *showing;

    // Paired on every frame, as the stamps are (the plugin's hook.rs).
    if let Some(offset_ns) = clock::offset() {
        showing.offset_ns = Some(offset_ns);
    }
    let (Some(offset_ns), Some(rate), Some(receiver)) = (showing.offset_ns, obs::frame_rate(), &showing.receiver)
    else {
        return None;
    };
    // SAFETY: it takes no arguments, and reads the frame's time.
    let cts = unsafe { sys::obs_get_video_frame_time() };
    let utc_ns = cts.cast_signed().wrapping_add(offset_ns);
    let ptp_ns = grid::ptp_ns_from_utc(utc_ns);
    let want = grid::index(rate, ptp_ns);

    showing.tally.asked += 1;
    let picture = receiver.take(rate, want);
    match &picture {
        Some(picture) => {
            let stamped = grid::ptp_ns_from_misp(picture.stamp().misp_us);

            showing.tally.show(stamped.map(|stamped| ptp_ns.saturating_sub(stamped)));
        }
        None if showing.tally.shown > 0 => showing.tally.held += 1,
        None => {}
    }
    if showing.tally.asked.is_multiple_of(REPORT_FRAMES) {
        obs::info(&report(showing, receiver.counts()));
    }
    warn_codec(&mut showing.warned_codec, receiver, &showing.settings.url, source.source);
    judge(&mut showing.judging, receiver, rate, showing.warned_codec, &showing.settings.url, source.source);
    warn_software(&mut showing.warned_software, receiver, &showing.settings.url, source.source);
    picture.map(|picture| (picture, cts))
}

/// libobs's tick callback, before it ticks any source.
unsafe extern "C" fn on_tick(data: *mut c_void, _seconds: f32) {
    // SAFETY: data is the source create() made, alive until destroy() has
    // removed this callback.
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        // The source's state is let go before libobs takes the picture.
        if let Some((picture, cts)) = take(source) {
            output(source.source, &picture, cts);
        }
    });
}

unsafe extern "C" fn name(_type_data: *mut c_void) -> *const c_char {
    obs::text_ptr(c"ReceiverSource.Name")
}

unsafe extern "C" fn create(settings: *mut sys::obs_data_t, source: *mut sys::obs_source_t) -> *mut c_void {
    diagnostics::guard(ptr::null_mut(), || {
        // SAFETY: libobs passes the new source's settings.
        let settings = unsafe { settings_of(settings) };
        let receiver = receive(&settings);
        let showing = Showing {
            settings,
            receiver,
            offset_ns: None,
            tally: Tally::default(),
            judging: Judging::default(),
            warned_software: false,
            warned_codec: false,
        };
        let data: *mut Source = Box::into_raw(Box::new(Source { source, showing: Mutex::new(showing) }));

        // SAFETY: the source is the one libobs is creating, and the data
        // stays where it is until destroy() has removed the callback.
        unsafe {
            sys::obs_source_set_async_unbuffered(source, true);
            sys::obs_add_tick_callback(Some(on_tick), data.cast());
        }
        data.cast()
    })
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    diagnostics::guard((), || {
        // SAFETY: the callback and data create() added it with. libobs takes
        // the lock that its tick callbacks run under, so none is running once
        // this returns, and none runs after.
        unsafe { sys::obs_remove_tick_callback(Some(on_tick), data) };
        // SAFETY: data is the source create() made, which nothing uses after
        // this.
        let source = unsafe { Box::from_raw(data.cast::<Source>()) };
        let receiver = {
            let mut showing = obs::lock(&source.showing);
            let receiver = showing.receiver.take();

            if let Some(receiver) = &receiver {
                obs::info(&report(&showing, receiver.counts()));
            }
            receiver
        };

        // Its threads end here.
        drop(receiver);
    });
}

/// libobs defers it to the source's own tick, on the graphics thread.
unsafe extern "C" fn update(data: *mut c_void, settings: *mut sys::obs_data_t) {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        // SAFETY: libobs passes the source's settings.
        let settings = unsafe { settings_of(settings) };
        let mut showing = obs::lock(&source.showing);

        if settings != showing.settings {
            // The old stream's threads end before the new one's start, so a
            // port is free to listen on again.
            drop(showing.receiver.take());
            showing.receiver = receive(&settings);
            showing.settings = settings;
            showing.tally = Tally::default();
            showing.judging = Judging::default();
            showing.warned_software = false;
            showing.warned_codec = false;
        }
    });
}

unsafe extern "C" fn defaults(settings: *mut sys::obs_data_t) {
    // SAFETY: libobs passes the settings to fill in, and the names and the
    // string are terminated.
    unsafe {
        sys::obs_data_set_default_string(settings, S_URL.as_ptr(), c"".as_ptr());
        sys::obs_data_set_default_string(settings, S_INPUT_FORMAT.as_ptr(), DEFAULT_INPUT_FORMAT.as_ptr());
        sys::obs_data_set_default_bool(settings, S_HW_DECODE.as_ptr(), true);
    }
}

unsafe extern "C" fn properties(_data: *mut c_void) -> *mut sys::obs_properties_t {
    diagnostics::guard(ptr::null_mut(), || {
        // SAFETY: the properties are made here and returned to libobs, which
        // frees them; every string is terminated, and copied.
        unsafe {
            let properties = sys::obs_properties_create();
            let url = sys::obs_properties_add_text(
                properties,
                S_URL.as_ptr(),
                obs::text_ptr(c"ReceiverSource.Url"),
                sys::OBS_TEXT_DEFAULT,
            );

            sys::obs_property_set_long_description(url, obs::text_ptr(c"ReceiverSource.UrlHelp"));
            let format = sys::obs_properties_add_text(
                properties,
                S_INPUT_FORMAT.as_ptr(),
                obs::text_ptr(c"ReceiverSource.InputFormat"),
                sys::OBS_TEXT_DEFAULT,
            );

            sys::obs_property_set_long_description(format, obs::text_ptr(c"ReceiverSource.InputFormatHelp"));
            sys::obs_properties_add_bool(
                properties,
                S_HW_DECODE.as_ptr(),
                obs::text_ptr(c"ReceiverSource.HardwareDecode"),
            );
            properties
        }
    })
}

/// Registers the source with libobs, as the module loads.
pub fn register() {
    let info = sys::obs_source_info {
        id: c"chronotv_receiver".as_ptr(),
        type_: sys::OBS_SOURCE_TYPE_INPUT,
        output_flags: sys::OBS_SOURCE_ASYNC_VIDEO,
        icon_type: sys::OBS_ICON_TYPE_MEDIA,
        get_name: Some(name),
        create: Some(create),
        destroy: Some(destroy),
        update: Some(update),
        get_defaults: Some(defaults),
        get_properties: Some(properties),
        ..Default::default()
    };

    // SAFETY: libobs copies the info, as much of it as the size says, and
    // the ID it keeps a pointer to is static. obs_register_source() is this
    // call, as a macro.
    unsafe { sys::obs_register_source_s(&raw const info, size_of::<sys::obs_source_info>()) };
}
