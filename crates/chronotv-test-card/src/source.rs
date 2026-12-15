// SPDX-License-Identifier: AGPL-3.0-or-later

//! **ChronoTV Test Card** (`chronotv_test_card`): plays the card's frames, one
//! in each frame OBS renders, in step with the frame grid (`lib.rs`). Its
//! settings are the card's filtergraph ([`S_GRAPH`]) and how many frames it
//! repeats itself in ([`S_CYCLE`]).
//!
//! It's an asynchronous source that libobs shows unbuffered, as the plugin's
//! receiver source is (its `receiver_source.rs`): each frame OBS renders
//! shows the last frame the source handed it. The source hands it one from a
//! tick callback, which libobs runs before it ticks any source, so the frame
//! shows in the frame OBS is about to render, whose `cts` is
//! `obs_get_video_frame_time()`. Through the pairing of clocks that the stamps
//! use (`chronotv_obs::clock`), the clock slide included, that's a frame `n`
//! of the grid, and the source hands libobs the card's frame for `n`, or
//! nothing, which keeps the frame before.
//!
//! Each frame's share of the audio goes with it, timestamped with the same
//! `cts`, at the rate that fits it into one of OBS's frames: its samples
//! times OBS's frames a second. A card made at another frame rate than OBS's
//! is played faster or slower, its sound with it, as AGENTS.md's "The test
//! publisher" says of the test publisher's. The audio of frames whose
//! pictures came too late goes with the next picture, timestamped with its
//! own frames' times, up to [`late`] frames late (`card.rs` says why).

use std::ffi::{CStr, c_char, c_void};
use std::num::NonZeroU32;
use std::ptr;
use std::sync::Mutex;

use chronotv_core::{FrameRate, grid};
use chronotv_obs::{self as obs, clock};
use chronotv_obs_sys as sys;
use ffmpeg_next::frame;
use ffmpeg_next::util::color;

use crate::card::{Card, Due};
use crate::guard;

/// The card's filtergraph, with its video on `[out0]` and its audio on
/// `[out1]` (`card.rs`).
const S_GRAPH: &CStr = c"graph";
/// How many frames the card repeats itself in: 1, where it doesn't, by
/// default.
const S_CYCLE: &CStr = c"cycle";

/// The source's settings.
#[derive(Clone, PartialEq, Eq)]
struct Settings {
    graph: String,
    cycle: NonZeroU32,
}

impl Settings {
    /// The card these settings make, or none without a graph.
    fn start(&self) -> Option<Card> {
        (!self.graph.is_empty()).then(|| Card::start(self.graph.clone(), self.cycle))
    }
}

/// The source's state, which its tick callback and libobs's calls share.
struct State {
    settings: Settings,
    card: Option<Card>,
    /// The latest pairing of OBS's clock with UTC, the clock slide added.
    offset_ns: Option<i64>,
}

/// What libobs keeps as the source's data.
struct Source {
    source: *mut sys::obs_source_t,
    state: Mutex<State>,
}

/// The source's settings, as libobs keeps them.
///
/// # Safety
///
/// `settings` must be a live `obs_data_t`.
unsafe fn settings_of(settings: *mut sys::obs_data_t) -> Settings {
    // SAFETY: the caller vouches for the settings, and the names are
    // terminated. The string lives as long as the settings, and is copied.
    let (graph, cycle) = unsafe {
        (
            obs::string(sys::obs_data_get_string(settings, S_GRAPH.as_ptr())),
            sys::obs_data_get_int(settings, S_CYCLE.as_ptr()),
        )
    };
    let cycle = u32::try_from(cycle).ok().and_then(NonZeroU32::new).unwrap_or(NonZeroU32::MIN);

    Settings { graph: graph.unwrap_or_default().trim().to_owned(), cycle }
}

/// Hands libobs the card's picture, to show in the frame it's about to
/// render, which is `timestamp`: it copies the planes at once. The card's
/// frames carry no color space, which the Media Source took as OBS's default,
/// Rec. 709 (`convert_color_space` in `media.c`, and `VIDEO_CS_DEFAULT` in
/// libobs's `video-matrices.c`), and so does this, with the frame's range.
fn output_video(source: *mut sys::obs_source_t, video: &frame::Video, timestamp: u64) {
    let full_range = video.color_range() == color::Range::JPEG;
    let mut picture = sys::obs_source_frame {
        width: video.width(),
        height: video.height(),
        timestamp,
        format: sys::VIDEO_FORMAT_I420,
        full_range,
        ..Default::default()
    };
    // I420's three planes (`card.rs`).
    for plane in 0..3 {
        let Ok(stride) = u32::try_from(video.stride(plane)) else { return };

        picture.data[plane] = video.data(plane).as_ptr().cast_mut();
        picture.linesize[plane] = stride;
    }
    let range = if full_range { sys::VIDEO_RANGE_FULL } else { sys::VIDEO_RANGE_DEFAULT };
    // SAFETY: libobs fills the frame's arrays, of the sizes it declares them
    // with. It reads the planes, which the frame keeps until this returns, as
    // it copies them, and keeps no pointer into them; the source is libobs's,
    // alive until destroy() has removed the callback that calls this.
    unsafe {
        let known = sys::video_format_get_parameters_for_format(
            sys::VIDEO_CS_DEFAULT,
            range,
            picture.format,
            picture.color_matrix.as_mut_ptr(),
            picture.color_range_min.as_mut_ptr(),
            picture.color_range_max.as_mut_ptr(),
        );
        if known {
            sys::obs_source_output_video(source, &raw const picture);
        }
    }
}

/// Hands libobs a frame's share of the audio, heard from `timestamp`, the
/// frame's, at the rate that fits it into one of OBS's frames at `rate`.
fn output_audio(source: *mut sys::obs_source_t, audio: &frame::Audio, timestamp: u64, rate: FrameRate) {
    let (Ok(frames), Ok(samples_per_sec)) = (
        u32::try_from(audio.samples()),
        u32::try_from(
            (audio.samples() as u64 * u64::from(rate.num()) + u64::from(rate.den()) / 2) / u64::from(rate.den()),
        ),
    ) else {
        return;
    };
    let mut block = sys::obs_source_audio {
        frames,
        speakers: obs::speakers(audio.channels()),
        // Planar float (`card.rs`).
        format: sys::AUDIO_FORMAT_FLOAT_PLANAR,
        samples_per_sec,
        timestamp,
        ..Default::default()
    };
    for (plane, data) in block.data.iter_mut().enumerate().take(audio.planes()) {
        *data = audio.data(plane).as_ptr();
    }
    // SAFETY: libobs reads the planes, which the frame keeps until this
    // returns, as it copies them, and keeps no pointer into them; the source
    // is libobs's, alive until destroy() has removed the callback that calls
    // this.
    unsafe { sys::obs_source_output_audio(source, &raw const block) };
}

/// How many frames late the audio of a frame whose picture came too late
/// may still be handed out: as many as fit in 100 ms at `rate`, rounded
/// down. A gap of one more frame is then longer than 100 ms, so longer than
/// the 70 ms that libobs closes (`card.rs`), and it keeps the gap.
const fn late(rate: FrameRate) -> u32 {
    rate.num() / rate.den().saturating_mul(10)
}

/// What the card has for the frame OBS is about to render, that frame of the
/// grid, its time and OBS's frame rate.
fn take(source: &Source) -> Option<(Due, i64, u64, FrameRate)> {
    let mut state = obs::lock(&source.state);

    // Paired on every frame, as the stamps are.
    if let Some(offset_ns) = clock::offset() {
        state.offset_ns = Some(offset_ns);
    }
    let (Some(offset_ns), Some(rate)) = (state.offset_ns, obs::frame_rate()) else {
        return None;
    };
    let card = state.card.as_mut()?;
    // SAFETY: it takes no arguments, and reads the frame's time.
    let cts = unsafe { sys::obs_get_video_frame_time() };
    let index = grid::index(rate, grid::ptp_ns_from_utc(cts.cast_signed().wrapping_add(offset_ns)));

    Some((card.take(index, late(rate)), index, cts, rate))
}

/// libobs's tick callback, before it ticks any source.
unsafe extern "C" fn on_tick(data: *mut c_void, _seconds: f32) {
    // SAFETY: data is the source create() made, alive until destroy() has
    // removed this callback.
    let source = unsafe { &*data.cast::<Source>() };

    guard((), || {
        // The source's state is let go before libobs takes the frame.
        let Some((due, index, cts, rate)) = take(source) else { return };

        if let Some(video) = &due.video {
            output_video(source.source, video, cts);
        }
        for (at, audio) in &due.audio {
            // As far before this frame's time as its frame's alignment point
            // is before this one's.
            let early = grid::alignment_ns(rate, index).saturating_sub(grid::alignment_ns(rate, *at));
            output_audio(source.source, audio, cts.saturating_sub(early.unsigned_abs()), rate);
        }
    });
}

unsafe extern "C" fn name(_type_data: *mut c_void) -> *const c_char {
    obs::text_ptr(c"TestCard.Name")
}

unsafe extern "C" fn create(settings: *mut sys::obs_data_t, source: *mut sys::obs_source_t) -> *mut c_void {
    guard(ptr::null_mut(), || {
        // SAFETY: libobs passes the new source's settings.
        let settings = unsafe { settings_of(settings) };
        let card = settings.start();
        let data: *mut Source =
            Box::into_raw(Box::new(Source { source, state: Mutex::new(State { settings, card, offset_ns: None }) }));

        // SAFETY: the source is the one libobs is creating, and the data stays
        // where it is until destroy() has removed the tick, the module's and
        // not one of libobs's own, so that a card created from inside a tick
        // callback has libobs skip nothing (chronotv_obs::ticks).
        unsafe {
            sys::obs_source_set_async_unbuffered(source, true);
            obs::ticks::add(on_tick, data.cast());
        }
        data.cast()
    })
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    guard((), || {
        // The tick and data create() added. Removing it waits for a pass
        // that may be calling it, so none is running once this returns, and
        // none runs after.
        obs::ticks::remove(on_tick, data);
        // SAFETY: data is the source create() made, which nothing uses after
        // this. The card's thread ends as it's dropped.
        drop(unsafe { Box::from_raw(data.cast::<Source>()) });
    });
}

/// libobs defers it to the source's own tick, on the graphics thread.
unsafe extern "C" fn update(data: *mut c_void, settings: *mut sys::obs_data_t) {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    guard((), || {
        // SAFETY: libobs passes the source's settings.
        let settings = unsafe { settings_of(settings) };
        let mut state = obs::lock(&source.state);

        if settings != state.settings {
            // The old card's thread ends before the new one's starts.
            state.card = None;
            state.card = settings.start();
            state.settings = settings;
        }
    });
}

unsafe extern "C" fn defaults(settings: *mut sys::obs_data_t) {
    // SAFETY: libobs passes the settings to fill in, and the names and the
    // string are terminated.
    unsafe {
        sys::obs_data_set_default_string(settings, S_GRAPH.as_ptr(), c"".as_ptr());
        sys::obs_data_set_default_int(settings, S_CYCLE.as_ptr(), 1);
    }
}

unsafe extern "C" fn properties(_data: *mut c_void) -> *mut sys::obs_properties_t {
    guard(ptr::null_mut(), || {
        // SAFETY: the properties are made here and returned to libobs, which
        // frees them; every string is terminated, and copied.
        unsafe {
            let properties = sys::obs_properties_create();
            let graph = sys::obs_properties_add_text(
                properties,
                S_GRAPH.as_ptr(),
                obs::text_ptr(c"TestCard.Graph"),
                sys::OBS_TEXT_MULTILINE,
            );

            sys::obs_property_set_long_description(graph, obs::text_ptr(c"TestCard.GraphHelp"));
            let cycle = sys::obs_properties_add_int(
                properties,
                S_CYCLE.as_ptr(),
                obs::text_ptr(c"TestCard.Cycle"),
                1,
                i32::MAX,
                1,
            );

            sys::obs_property_set_long_description(cycle, obs::text_ptr(c"TestCard.CycleHelp"));
            properties
        }
    })
}

/// Registers the source with libobs, as the module loads.
pub fn register() {
    let info = sys::obs_source_info {
        id: c"chronotv_test_card".as_ptr(),
        type_: sys::OBS_SOURCE_TYPE_INPUT,
        output_flags: sys::OBS_SOURCE_ASYNC_VIDEO | sys::OBS_SOURCE_AUDIO,
        get_name: Some(name),
        create: Some(create),
        destroy: Some(destroy),
        update: Some(update),
        get_defaults: Some(defaults),
        get_properties: Some(properties),
        ..Default::default()
    };

    // SAFETY: libobs copies the info, as much of it as the size says, and the
    // ID it keeps a pointer to is static. obs_register_source() is this call,
    // as a macro.
    unsafe { sys::obs_register_source_s(&raw const info, size_of::<sys::obs_source_info>()) };
}
