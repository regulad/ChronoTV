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
//! ships, which `chronotv.dll` links, as OBS's Media Source decodes, on
//! three threads of its own, which run outside the diagnostics' crash filter.
//!
//! The stream's audio plays with its frames: each block is heard as far from
//! the latest frame as its timestamp is from that frame's
//! (`chronotv_receive`'s `audio.rs`), and the source hands libobs the blocks
//! due with each frame it asks for, each timestamped with the instant of
//! OBS's clock it falls at ([`audio_timestamp`]). libobs mixes an
//! asynchronous source's audio at that timestamp, where it's within 2 s of
//! now (`source_output_audio_data` in `libobs/obs-source.c`, OBS 33.0.0), and
//! an output pairs it with the frame of the same time, so the audio stays
//! with the frames it was sent with.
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
//!
//! A stream too late for the clock slide is held back past it, as a failsafe,
//! as Parker asked, once it's warned of: it plays, out of step, as close to
//! its turns as it comes, rather than freezing ([`hold_back`]).
//!
//! A stream without stamps, or in a codec ChronoTV doesn't stamp, plays all
//! the same, as a failsafe, as Parker asked: from when its first frame
//! arrives, paced by its timestamps, as OBS's Media Source plays a stream,
//! and out of step with OBS's own frames, where it would stay black
//! (`chronotv_receive`'s "Without stamps").
//!
//! **Receiving bypass**, for evaluation only, as Parker asked, shows the stream
//! from when its first frame arrives, paced by its stamps, as OBS's Media
//! Source shows a stream, with the same reading and decoding as sync, so that
//! the two can be compared with nothing else changed (`Shelf::bypassed` in
//! `chronotv-receive`). It asks by this computer's own time, so the clock
//! slide doesn't move it, and it warns only of a stream without stamps, which
//! it paces by the stream's timestamps instead. It changes nothing that this
//! OBS publishes. The diagnostics'
//! scope carries whether the receivers are bypassed ([`count_receiving`]).

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::{Arc, Mutex};

use chronotv_core::{FrameRate, grid};
use chronotv_receive::judge::{self, Judge, Recent, Warning};
use chronotv_receive::{Counts, Layout, Options, Picture, Receiver, Samples, Sound, Space, Transfer};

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
/// Receiving bypass: the stream shown from when its first frame arrives,
/// rather than by the frame grid, for evaluation only. Off by default.
const S_RECEIVING_BYPASS: &CStr = c"receiving_bypass";
/// The Media Source's names for the same settings, with its values and
/// defaults (`obs-ffmpeg-source.c`, OBS 33.0.0): Auto, and off.
const S_COLOR_RANGE: &CStr = c"color_range";
const S_LINEAR_ALPHA: &CStr = c"linear_alpha";
/// The Media Source's name for the same setting: FFmpeg's options, which
/// can hold a passphrase, as the URL can, so they stay out of the
/// diagnostics too.
const S_FFMPEG_OPTIONS: &CStr = c"ffmpeg_options";

/// The Media Source's names for its hotkeys, so that the bindings of one
/// converted to a receiver carry over (`convert.rs`).
const HOTKEY_RESTART: &CStr = c"MediaSource.Restart";
const HOTKEY_PLAY: &CStr = c"MediaSource.Play";
const HOTKEY_PAUSE: &CStr = c"MediaSource.Pause";
const HOTKEY_STOP: &CStr = c"MediaSource.Stop";

/// The diagnostics' tag for whether the receiver sources that take a stream
/// in are bypassed: `on`, `off`, or `mixed` ([`count_receiving`]).
const TAG_RECEIVING_BYPASS: &str = "receiving_bypass";

/// How many receiver sources take a stream in, and how many of those are
/// bypassed.
static RECEIVING: Mutex<(u32, u32)> = Mutex::new((0, 0));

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

/// What the source is set to receive, and how it shows it.
#[derive(Clone, PartialEq, Eq)]
struct Settings {
    url: String,
    /// Its format, FFmpeg's options, its decoding, and whether it's
    /// bypassed: a change to any of them opens the stream again.
    options: Options,
    /// How its frames are shown, which changes without opening it again.
    look: Look,
}

/// How a source shows its frames, as the Media Source's settings of the same
/// names do (`mp_media_next_video` in `media.c`, OBS 33.0.0).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    /// `color_range`: Auto, each frame's own range, or Limited or Full in
    /// its place (the Media Source's `force_range`).
    range: sys::video_range_type,
    /// `linear_alpha`: its frames flagged `OBS_SOURCE_FRAME_LINEAR_ALPHA`,
    /// which has OBS apply their alpha in linear space.
    linear_alpha: bool,
}

/// Where OBS's media controls and the source's hotkeys have left it, as the
/// Media Source's are: playing, paused, which freezes its picture while the
/// stream keeps coming, so that playing again goes back to the stream's live
/// frame, or stopped, which lets the stream go, and clears the picture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Playing,
    Paused,
    Stopped,
}

struct Showing {
    settings: Settings,
    control: Control,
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

impl Showing {
    /// Starts receiving what the settings name, where there's a URL, from a
    /// fresh count of its frames and warnings, and counts it as receiving
    /// ([`count_receiving`]).
    fn start(&mut self) {
        self.receiver = receive(&self.settings);
        if self.receiver.is_some() {
            count_receiving(self.settings.options.bypass, true);
        }
        self.tally = Tally::default();
        self.judging = Judging::default();
        self.warned_software = false;
        self.warned_codec = false;
    }

    /// Lets the stream go, and counts it out. Its threads end before this
    /// returns, so a port is free to listen on again.
    fn end(&mut self) {
        if let Some(receiver) = self.receiver.take() {
            count_receiving(self.settings.options.bypass, false);
            drop(receiver);
        }
    }
}

struct Source {
    /// libobs's source, which outlives this.
    source: *mut sys::obs_source_t,
    showing: Mutex<Showing>,
    /// Its hotkeys, as the Media Source's: Restart, Play and Pause, and Stop.
    hotkeys: (sys::obs_hotkey_id, sys::obs_hotkey_pair_id, sys::obs_hotkey_id),
}

/// Judges the window, once it's [`JUDGE_FRAMES`] long, and warns of what the
/// judge finds. A stream whose codec was warned of has no stamps for that
/// reason, which isn't warned of again.
///
/// Bypassed, only a stream without stamps is warned of: the rest is judged
/// against the frame grid, which a bypassed stream isn't shown by.
fn judge(
    judging: &mut Judging,
    receiver: &Receiver,
    rate: FrameRate,
    (codec_warned, bypass): (bool, bool),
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
        let unstamped = matches!(warning, Warning::Unstamped);
        if !(codec_warned && unstamped) && (unstamped || !bypass) {
            warn(warning, &recent, slide_ns, url, source);
        }
    }
    // After the warning, as Parker asked.
    if !bypass {
        hold_back(receiver, &recent, rate, url);
    }
}

/// Holds a stream that comes too late for the clock slide back past it, as a
/// failsafe, as Parker asked (`judge::hold_back`): it plays as close to its
/// turns as it comes, rather than freezing, until the slide takes it in. The
/// log says how far, whenever that changes.
fn hold_back(receiver: &Receiver, recent: &Recent, rate: FrameRate, url: &str) {
    let held = receiver.held_back();
    let frames = judge::hold_back(held, recent, rate);

    if frames == held {
        return;
    }
    receiver.hold_back(frames);
    if frames == 0 {
        obs::info(&format!(
            "the receiver of {url} no longer holds its stream back: it comes in time for the clock slide"
        ));
    } else {
        obs::warning(&format!(
            "the receiver of {url} holds its stream back {frames} frames ({:.3} s) past the clock slide, which it comes \
             too late for, so that it plays",
            grid::alignment_ns(rate, frames) as f64 / 1e9,
        ));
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
                "the receiver of {url} gets frames without MISB ST 0604 stamps, which have no place on the grid, so it \
                 shows them by their timestamps, out of step: {} of its last {}",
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
/// lacks (`chronotv_receive::Decoder::refused_hardware`). A stream of a codec
/// ChronoTV doesn't stamp is warned of too, since it's shown all the same.
fn warn_software(warned: &mut bool, receiver: &Receiver, url: &str, source: *mut sys::obs_source_t) {
    if *warned {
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
/// place on the grid, and the source shows them by their timestamps instead,
/// out of step.
fn warn_codec(warned: &mut bool, receiver: &Receiver, url: &str, source: *mut sys::obs_source_t) {
    if *warned {
        return;
    }
    let Some(codec) = receiver.unstamped_codec() else { return };
    *warned = true;
    // SAFETY: as in warn().
    let name = unsafe { obs::string(sys::obs_source_get_name(source)) }.unwrap_or_default();

    obs::warning(&format!(
        "the receiver of {url} gets a stream in {codec}, which ChronoTV doesn't stamp: it shows its frames by their \
         timestamps, out of step"
    ));
    dialog::warn(c"ReceiverSource.CodecWarning", &[&name, codec]);
}

/// A line for the log: how the source's frames came, and how many frames its
/// stream is held back past the clock slide (`Receiver::held_back`).
fn report(showing: &Showing, counts: Counts, held_back: i64) -> String {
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
    // Frames without a stamp take their turns by their timestamps.
    let starts = match counts.unstamped {
        0 => String::new(),
        _ => format!(", whose turns by their timestamps started {} times", counts.unstamped_starts),
    };

    // Bypassed, the frames were asked for by this computer's own time.
    let turns = if showing.settings.options.bypass {
        "bypassing the frame grid and the clock slide".to_owned()
    } else {
        let held_back = match held_back {
            0 => String::new(),
            frames => format!(", held back {frames} frames more"),
        };
        format!("under a clock slide of {:+.3} s{held_back}", clock::slide_ns() as f64 / 1e9)
    };

    format!(
        "the receiver of {} asked for {asked} frames, {turns}: it showed {shown}{behind}, and held the frame before for \
         {held} since its first; the stream opened {} times, and had {} packets, {} frames with a stamp and {} \
         without{starts}, {} of them too late for the slide, {} of those shown held back{margin}; its audio had {} \
         packets, and {} blocks, of which {} were let go",
        showing.settings.url,
        counts.connections,
        counts.packets,
        counts.stamped,
        counts.unstamped,
        counts.late,
        counts.shown_late,
        counts.audio_packets,
        counts.sounds,
        counts.late_sounds,
    )
}

/// Starts receiving what the settings name, or nothing for an empty URL.
fn receive(settings: &Settings) -> Option<Receiver> {
    if settings.url.is_empty() {
        return None;
    }
    let options = &settings.options;
    obs::info(&format!(
        "a receiver source takes {} in, {}, decoding on the GPU {}{}",
        settings.url,
        if options.format.is_empty() {
            "in the format FFmpeg tells".to_owned()
        } else {
            format!("in FFmpeg's input format {:?}", options.format)
        },
        if options.hardware { "where it can" } else { "never" },
        if options.bypass {
            ", and bypassed: it shows the stream from when its first frame arrives, not by the frame grid"
        } else {
            ""
        }
    ));
    let log = Box::new(|line: String| obs::info(&format!("receiver: {line}")));
    Some(Receiver::start(&settings.url, options, log))
}

/// Whether a receiver source that takes a stream in is bypassed, which the
/// status bar shows (`frame_status.rs`).
pub fn bypassed() -> bool {
    obs::lock(&RECEIVING).1 > 0
}

/// Counts a source's receiver, `bypass`ed or not, as it starts (`started`)
/// or stops, and tags the diagnostics' scope with whether the sources that
/// take a stream in are bypassed: `on`, `off`, or `mixed`, and with nothing
/// while none does. Sentry merges the scope's tags into each output's
/// transaction as it finishes (AGENTS.md, "Diagnostics"), so a stream or a
/// recording made while the receivers were bypassed says so, as an A/B test
/// of them needs.
fn count_receiving(bypass: bool, started: bool) {
    let mut counts = obs::lock(&RECEIVING);
    let (receiving, bypassed) = &mut *counts;
    let step = |count: &mut u32| *count = if started { count.saturating_add(1) } else { count.saturating_sub(1) };

    step(receiving);
    if bypass {
        step(bypassed);
    }
    match (*receiving, *bypassed) {
        (0, _) => diagnostics::untag(TAG_RECEIVING_BYPASS),
        (_, 0) => diagnostics::tag(TAG_RECEIVING_BYPASS, "off"),
        (receiving, bypassed) if bypassed >= receiving => diagnostics::tag(TAG_RECEIVING_BYPASS, "on"),
        _ => diagnostics::tag(TAG_RECEIVING_BYPASS, "mixed"),
    }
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
    let (url, format, ffmpeg_options, hardware, bypass, range, linear_alpha) = unsafe {
        (
            obs::string(sys::obs_data_get_string(settings, S_URL.as_ptr())),
            obs::string(sys::obs_data_get_string(settings, S_INPUT_FORMAT.as_ptr())),
            obs::string(sys::obs_data_get_string(settings, S_FFMPEG_OPTIONS.as_ptr())),
            sys::obs_data_get_bool(settings, S_HW_DECODE.as_ptr()),
            sys::obs_data_get_bool(settings, S_RECEIVING_BYPASS.as_ptr()),
            sys::obs_data_get_int(settings, S_COLOR_RANGE.as_ptr()),
            sys::obs_data_get_bool(settings, S_LINEAR_ALPHA.as_ptr()),
        )
    };
    // Anything but Limited or Full is Auto, as the Media Source has it.
    let range = [sys::VIDEO_RANGE_PARTIAL, sys::VIDEO_RANGE_FULL]
        .into_iter()
        .find(|known| i64::from(*known) == range)
        .unwrap_or(sys::VIDEO_RANGE_DEFAULT);

    Settings {
        url: url.unwrap_or_default().trim().to_owned(),
        options: Options {
            format: format.unwrap_or_default().trim().to_owned(),
            ffmpeg_options: ffmpeg_options.unwrap_or_default().trim().to_owned(),
            hardware,
            bypass,
        },
        look: Look { range, linear_alpha },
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
/// stream that MPEG-TS carries (`chronotv_receive`'s `decode.rs`). Its range
/// is the frame's own, or the one `look` puts in its place, and it's flagged
/// for linear alpha where `look` asks, as that pipeline does both.
fn output(source: *mut sys::obs_source_t, picture: &Picture, timestamp: u64, look: Look) {
    let color = picture.color();
    let full_range = match look.range {
        sys::VIDEO_RANGE_FULL => true,
        sys::VIDEO_RANGE_PARTIAL => false,
        _ => color.full_range,
    };
    let mut frame = sys::obs_source_frame {
        width: picture.width(),
        height: picture.height(),
        timestamp,
        format: video_format(picture.layout()),
        full_range,
        trc: video_trc(color.transfer),
        // A frame's flags are a byte, and the flag, 1 << 0, a #define's int.
        flags: if look.linear_alpha { sys::OBS_SOURCE_FRAME_LINEAR_ALPHA as u8 } else { 0 },
        ..Default::default()
    };
    for (plane, (rows, stride)) in picture.planes().take(sys::MAX_AV_PLANES as usize).enumerate() {
        let Ok(stride) = u32::try_from(stride) else { return };

        frame.data[plane] = rows.as_ptr().cast_mut();
        frame.linesize[plane] = stride;
    }
    let range = if full_range { sys::VIDEO_RANGE_FULL } else { sys::VIDEO_RANGE_DEFAULT };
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

/// OBS's name for a block's samples (`enum audio_format`).
const fn audio_format(samples: Samples) -> sys::audio_format {
    match samples {
        Samples::U8 => sys::AUDIO_FORMAT_U8BIT,
        Samples::S16 => sys::AUDIO_FORMAT_16BIT,
        Samples::S32 => sys::AUDIO_FORMAT_32BIT,
        Samples::Float => sys::AUDIO_FORMAT_FLOAT,
        Samples::U8Planar => sys::AUDIO_FORMAT_U8BIT_PLANAR,
        Samples::S16Planar => sys::AUDIO_FORMAT_16BIT_PLANAR,
        Samples::S32Planar => sys::AUDIO_FORMAT_32BIT_PLANAR,
        Samples::FloatPlanar => sys::AUDIO_FORMAT_FLOAT_PLANAR,
    }
}

/// The instant of OBS's clock a block is heard at: as far from `cts`, the
/// time of the frame about to be rendered, as the block's time is from
/// `now_ptp_ns`, the time that frame was asked for by.
fn audio_timestamp(sound: &Sound, cts: u64, now_ptp_ns: i64) -> u64 {
    cts.saturating_add_signed(sound.at_ptp_ns().saturating_sub(now_ptp_ns))
}

/// Hands libobs a block of audio, heard at `timestamp`, as the Media Source
/// hands one over (`mp_media_next_audio` in `media.c`). libobs copies its
/// samples at once, and converts them to OBS's own format.
fn output_audio(source: *mut sys::obs_source_t, sound: &Sound, timestamp: u64) {
    let mut audio = sys::obs_source_audio {
        frames: sound.frames(),
        speakers: obs::speakers(sound.channels()),
        format: audio_format(sound.samples()),
        samples_per_sec: sound.rate(),
        timestamp,
        ..Default::default()
    };
    for (plane, samples) in sound.planes().take(sys::MAX_AV_PLANES as usize).enumerate() {
        audio.data[plane] = samples.as_ptr();
    }
    // SAFETY: libobs reads the planes, which the block keeps until this
    // returns, as it copies them (`process_audio` in `obs-source.c`), and
    // keeps no pointer into them; the source is libobs's, alive until
    // destroy() has removed the callback that calls this.
    unsafe { sys::obs_source_output_audio(source, &raw const audio) };
}

/// What [`take`] got for the frame OBS is about to render: the picture, that
/// frame's time, and how to show it; the blocks of audio due, each with the
/// instant it's heard at; and whether the picture is the first the stream
/// showed since it was taken in.
struct Taken {
    frame: Option<(Arc<Picture>, u64, Look)>,
    sounds: Vec<(Sound, u64)>,
    first: bool,
}

/// Asks the stream for the frame that belongs to the frame OBS is about to
/// render, and for the audio due, and counts what it got. Paused, it asks all
/// the same, so that the stream's frames and audio are let go as their turns
/// pass and playing again goes on from the live ones, but it plays and counts
/// none.
fn take(source: &Source) -> Taken {
    let nothing = Taken { frame: None, sounds: Vec::new(), first: false };
    let mut showing = obs::lock(&source.showing);
    let showing = &mut *showing;

    // Paired on every frame, as the stamps are (the plugin's hook.rs).
    if let Some(offset_ns) = clock::offset() {
        showing.offset_ns = Some(offset_ns);
    }
    let (Some(offset_ns), Some(rate), Some(receiver)) = (showing.offset_ns, obs::frame_rate(), &showing.receiver)
    else {
        return nothing;
    };
    // SAFETY: it takes no arguments, and reads the frame's time.
    let cts = unsafe { sys::obs_get_video_frame_time() };
    let utc_ns = cts.cast_signed().wrapping_add(offset_ns);
    let bypass = showing.settings.options.bypass;
    // Bypassed, by this computer's own time: the slide, which the pairing of
    // clocks adds, is taken back out, so that changing it moves nothing.
    let ptp_ns = grid::ptp_ns_from_utc(if bypass { utc_ns.saturating_sub(clock::slide_ns()) } else { utc_ns });
    let want = grid::index(rate, ptp_ns);

    let picture = receiver.take(rate, want);
    let sounds = receiver.sounds(ptp_ns);
    if showing.control == Control::Paused {
        return nothing;
    }
    let sounds = sounds.into_iter().map(|sound| {
        let timestamp = audio_timestamp(&sound, cts, ptp_ns);
        (sound, timestamp)
    });
    let first = picture.is_some() && showing.tally.shown == 0;
    showing.tally.asked += 1;
    match &picture {
        Some(picture) => {
            let stamped = picture.stamp().and_then(|stamp| grid::ptp_ns_from_misp(stamp.misp_us));

            showing.tally.show(stamped.map(|stamped| ptp_ns.saturating_sub(stamped)));
        }
        None if showing.tally.shown > 0 => showing.tally.held += 1,
        None => {}
    }
    if showing.tally.asked.is_multiple_of(REPORT_FRAMES) {
        obs::info(&report(showing, receiver.counts(), receiver.held_back()));
    }
    warn_codec(&mut showing.warned_codec, receiver, &showing.settings.url, source.source);
    judge(&mut showing.judging, receiver, rate, (showing.warned_codec, bypass), &showing.settings.url, source.source);
    warn_software(&mut showing.warned_software, receiver, &showing.settings.url, source.source);
    Taken { frame: picture.map(|picture| (picture, cts, showing.settings.look)), sounds: sounds.collect(), first }
}

/// libobs's tick callback, before it ticks any source.
unsafe extern "C" fn on_tick(data: *mut c_void, _seconds: f32) {
    // SAFETY: data is the source create() made, alive until destroy() has
    // removed this callback.
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        // The source's state is let go before libobs takes the picture and
        // the audio, and before it tells OBS's media controls the stream has
        // started, whose handlers ask the source's state.
        let taken = take(source);
        if let Some((picture, cts, look)) = taken.frame {
            output(source.source, &picture, cts, look);
        }
        for (sound, timestamp) in &taken.sounds {
            output_audio(source.source, sound, *timestamp);
        }
        if taken.first {
            // SAFETY: libobs's source, alive until destroy() has removed
            // this callback; the controls show the stream playing from here.
            unsafe { sys::obs_source_media_started(source.source) };
        }
    });
}

/// OBS's media controls and the hotkeys: plays, or pauses, which freezes the
/// picture ([`Control`]). Playing a stopped source takes its stream in
/// again. libobs runs it in the source's own tick, on the graphics thread
/// (`process_media_actions` in `obs-source.c`).
unsafe extern "C" fn media_play_pause(data: *mut c_void, pause: bool) {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        let mut showing = obs::lock(&source.showing);
        match (pause, showing.control) {
            (true, Control::Playing) => showing.control = Control::Paused,
            (false, Control::Paused) => showing.control = Control::Playing,
            (false, Control::Stopped) => {
                showing.control = Control::Playing;
                showing.start();
            }
            _ => {}
        }
    });
}

/// Takes the stream in again, as a new connection, as the Media Source's
/// Restart does.
unsafe extern "C" fn media_restart(data: *mut c_void) {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        let mut showing = obs::lock(&source.showing);
        showing.end();
        showing.control = Control::Playing;
        showing.start();
    });
}

/// Lets the stream go, and clears the picture, until Play or Restart.
unsafe extern "C" fn media_stop(data: *mut c_void) {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        {
            let mut showing = obs::lock(&source.showing);
            showing.end();
            showing.control = Control::Stopped;
        }
        // SAFETY: a null frame clears the source's picture, outside its
        // state's lock, as on_tick() hands one over.
        unsafe { sys::obs_source_output_video(source.source, ptr::null()) };
    });
}

/// Where the controls have left it: opening until its first frame shows,
/// and nothing without a URL.
unsafe extern "C" fn media_get_state(data: *mut c_void) -> sys::obs_media_state {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard(sys::OBS_MEDIA_STATE_NONE, || {
        let showing = obs::lock(&source.showing);
        match showing.control {
            Control::Stopped => sys::OBS_MEDIA_STATE_STOPPED,
            Control::Paused => sys::OBS_MEDIA_STATE_PAUSED,
            Control::Playing if showing.receiver.is_none() => sys::OBS_MEDIA_STATE_NONE,
            Control::Playing if showing.tally.shown == 0 => sys::OBS_MEDIA_STATE_OPENING,
            Control::Playing => sys::OBS_MEDIA_STATE_PLAYING,
        }
    })
}

/// Whether a hotkey of the source's should act: pressed, while the source
/// shows, as the Media Source's hotkeys act (`obs-ffmpeg-source.c`).
fn acts(source: &Source, pressed: bool) -> bool {
    // SAFETY: libobs's source outlives this one's data.
    pressed && unsafe { sys::obs_source_showing(source.source) }
}

unsafe extern "C" fn restart_hotkey(
    data: *mut c_void,
    _id: sys::obs_hotkey_id,
    _hotkey: *mut sys::obs_hotkey_t,
    pressed: bool,
) {
    // SAFETY: data is the source create() made, whose hotkeys destroy()
    // unregisters before it goes.
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        if acts(source, pressed) {
            // SAFETY: libobs's source, which queues the restart for its tick.
            unsafe { sys::obs_source_media_restart(source.source) };
        }
    });
}

unsafe extern "C" fn play_hotkey(
    data: *mut c_void,
    _id: sys::obs_hotkey_pair_id,
    _hotkey: *mut sys::obs_hotkey_t,
    pressed: bool,
) -> bool {
    // SAFETY: as restart_hotkey()'s.
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard(false, || {
        let playing = obs::lock(&source.showing).control == Control::Playing;
        if playing || !acts(source, pressed) {
            return false;
        }
        // SAFETY: libobs's source, which queues the play for its tick.
        unsafe { sys::obs_source_media_play_pause(source.source, false) };
        true
    })
}

unsafe extern "C" fn pause_hotkey(
    data: *mut c_void,
    _id: sys::obs_hotkey_pair_id,
    _hotkey: *mut sys::obs_hotkey_t,
    pressed: bool,
) -> bool {
    // SAFETY: as restart_hotkey()'s.
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard(false, || {
        let playing = obs::lock(&source.showing).control == Control::Playing;
        if !playing || !acts(source, pressed) {
            return false;
        }
        // SAFETY: libobs's source, which queues the pause for its tick.
        unsafe { sys::obs_source_media_play_pause(source.source, true) };
        true
    })
}

unsafe extern "C" fn stop_hotkey(
    data: *mut c_void,
    _id: sys::obs_hotkey_id,
    _hotkey: *mut sys::obs_hotkey_t,
    pressed: bool,
) {
    // SAFETY: as restart_hotkey()'s.
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        if acts(source, pressed) {
            // SAFETY: libobs's source, which queues the stop for its tick.
            unsafe { sys::obs_source_media_stop(source.source) };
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
        let mut showing = Showing {
            settings,
            control: Control::Playing,
            receiver: None,
            offset_ns: None,
            tally: Tally::default(),
            judging: Judging::default(),
            warned_software: false,
            warned_codec: false,
        };
        showing.start();
        let data: *mut Source =
            Box::into_raw(Box::new(Source { source, showing: Mutex::new(showing), hotkeys: (0, 0, 0) }));

        // SAFETY: the source is the one libobs is creating, and the data
        // stays where it is until destroy() has removed the callback and
        // unregistered the hotkeys; nothing else has it yet. The hotkeys'
        // names and descriptions are terminated, and libobs copies them.
        unsafe {
            (*data).hotkeys = (
                sys::obs_hotkey_register_source(
                    source,
                    HOTKEY_RESTART.as_ptr(),
                    obs::text_ptr(c"ReceiverSource.Restart"),
                    Some(restart_hotkey),
                    data.cast(),
                ),
                sys::obs_hotkey_pair_register_source(
                    source,
                    HOTKEY_PLAY.as_ptr(),
                    obs::text_ptr(c"ReceiverSource.Play"),
                    HOTKEY_PAUSE.as_ptr(),
                    obs::text_ptr(c"ReceiverSource.Pause"),
                    Some(play_hotkey),
                    Some(pause_hotkey),
                    data.cast(),
                    data.cast(),
                ),
                sys::obs_hotkey_register_source(
                    source,
                    HOTKEY_STOP.as_ptr(),
                    obs::text_ptr(c"ReceiverSource.Stop"),
                    Some(stop_hotkey),
                    data.cast(),
                ),
            );
            sys::obs_source_set_async_unbuffered(source, true);
            // The module's tick, not one of libobs's own: a source created
            // from inside a tick callback, as a script's timer creates one,
            // would otherwise have libobs skip another callback that frame
            // (chronotv_obs::ticks).
            obs::ticks::add(on_tick, data.cast());
        }
        data.cast()
    })
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    diagnostics::guard((), || {
        // The tick and data create() added. Removing it waits for a pass
        // that may be calling it, so none is running once this returns, and
        // none runs after.
        obs::ticks::remove(on_tick, data);
        // SAFETY: data is the source create() made, which nothing uses after
        // this: its hotkeys go first, as the Media Source's do, and libobs
        // calls a hotkey under the lock that unregistering it takes.
        let source = unsafe {
            let (restart, play_pause, stop) = (*data.cast::<Source>()).hotkeys;
            sys::obs_hotkey_unregister(restart);
            sys::obs_hotkey_pair_unregister(play_pause);
            sys::obs_hotkey_unregister(stop);
            Box::from_raw(data.cast::<Source>())
        };
        let mut showing = obs::lock(&source.showing);

        if let Some(receiver) = &showing.receiver {
            obs::info(&report(&showing, receiver.counts(), receiver.held_back()));
        }
        // Its threads end here.
        showing.end();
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

        if settings.url != showing.settings.url || settings.options != showing.settings.options {
            // The old stream's threads end before the new one's start, so a
            // port is free to listen on again. New settings play, as the
            // Media Source's restart it.
            showing.end();
            showing.settings = settings;
            showing.control = Control::Playing;
            showing.start();
        } else {
            showing.settings.look = settings.look;
        }
    });
}

unsafe extern "C" fn defaults(settings: *mut sys::obs_data_t) {
    // SAFETY: libobs passes the settings to fill in, and the names and the
    // string are terminated.
    unsafe {
        sys::obs_data_set_default_string(settings, S_URL.as_ptr(), c"".as_ptr());
        sys::obs_data_set_default_string(settings, S_INPUT_FORMAT.as_ptr(), DEFAULT_INPUT_FORMAT.as_ptr());
        sys::obs_data_set_default_bool(settings, S_RECEIVING_BYPASS.as_ptr(), false);
        sys::obs_data_set_default_bool(settings, S_HW_DECODE.as_ptr(), true);
        sys::obs_data_set_default_int(settings, S_COLOR_RANGE.as_ptr(), i64::from(sys::VIDEO_RANGE_DEFAULT));
        sys::obs_data_set_default_bool(settings, S_LINEAR_ALPHA.as_ptr(), false);
        sys::obs_data_set_default_string(settings, S_FFMPEG_OPTIONS.as_ptr(), c"".as_ptr());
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
            // In the Media Source's order, with its values.
            let range = sys::obs_properties_add_list(
                properties,
                S_COLOR_RANGE.as_ptr(),
                obs::text_ptr(c"ReceiverSource.ColorRange"),
                sys::OBS_COMBO_TYPE_LIST,
                sys::OBS_COMBO_FORMAT_INT,
            );
            for (text, value) in [
                (c"ReceiverSource.ColorRange.Auto", sys::VIDEO_RANGE_DEFAULT),
                (c"ReceiverSource.ColorRange.Partial", sys::VIDEO_RANGE_PARTIAL),
                (c"ReceiverSource.ColorRange.Full", sys::VIDEO_RANGE_FULL),
            ] {
                sys::obs_property_list_add_int(range, obs::text_ptr(text), i64::from(value));
            }
            sys::obs_properties_add_bool(
                properties,
                S_LINEAR_ALPHA.as_ptr(),
                obs::text_ptr(c"ReceiverSource.LinearAlpha"),
            );
            let options = sys::obs_properties_add_text(
                properties,
                S_FFMPEG_OPTIONS.as_ptr(),
                obs::text_ptr(c"ReceiverSource.FFmpegOptions"),
                sys::OBS_TEXT_DEFAULT,
            );

            sys::obs_property_set_long_description(options, obs::text_ptr(c"ReceiverSource.FFmpegOptionsHelp"));
            let bypass = sys::obs_properties_add_bool(
                properties,
                S_RECEIVING_BYPASS.as_ptr(),
                obs::text_ptr(c"ReceiverSource.ReceivingBypass"),
            );

            sys::obs_property_set_long_description(bypass, obs::text_ptr(c"ReceiverSource.ReceivingBypassHelp"));
            properties
        }
    })
}

/// Registers the source with libobs, as the module loads.
pub fn register() {
    let info = sys::obs_source_info {
        id: c"chronotv_receiver".as_ptr(),
        type_: sys::OBS_SOURCE_TYPE_INPUT,
        // With OBS's media controls, as the Media Source has them: a live
        // stream has no duration, so their slider and timer stay off.
        output_flags: sys::OBS_SOURCE_ASYNC_VIDEO | sys::OBS_SOURCE_AUDIO | sys::OBS_SOURCE_CONTROLLABLE_MEDIA,
        icon_type: sys::OBS_ICON_TYPE_MEDIA,
        get_name: Some(name),
        create: Some(create),
        destroy: Some(destroy),
        update: Some(update),
        get_defaults: Some(defaults),
        get_properties: Some(properties),
        media_play_pause: Some(media_play_pause),
        media_restart: Some(media_restart),
        media_stop: Some(media_stop),
        media_get_state: Some(media_get_state),
        ..Default::default()
    };

    // SAFETY: libobs copies the info, as much of it as the size says, and
    // the ID it keeps a pointer to is static. obs_register_source() is this
    // call, as a macro.
    unsafe { sys::obs_register_source_s(&raw const info, size_of::<sys::obs_source_info>()) };
}
