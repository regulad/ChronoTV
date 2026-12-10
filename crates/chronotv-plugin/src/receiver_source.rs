// SPDX-License-Identifier: AGPL-3.0-or-later

//! The receiver source, an experiment (AGENTS.md, "Receiving"): **ChronoTV
//! Receiver** (`chronotv_receiver`) takes a stamped stream in, and shows, in
//! each frame OBS renders, the stream's frame of the same place on the frame
//! grid, by OBS's clock slid back by how late the stream comes (AGENTS.md,
//! "The clock slide"). Its only setting is the stream's URL: the slide is
//! the only control of how far behind real time it shows the stream, as
//! Parker decided (2026-12-10).
//!
//! It's a synchronous source, which draws what it chooses for each frame:
//! libobs shows an asynchronous source's frames from whenever the first one
//! came. As libobs ticks it, `obs_get_video_frame_time()` is the `cts` of the
//! frame about to be rendered, the instant that frame's stamp will carry if
//! OBS streams it. Through the pairing of clocks that the stamps use
//! (`chronotv_obs::clock`), the slide included, that's a frame `n` of the
//! grid, and the source shows the stream's frame `n`, or keeps the frame
//! before where that one hasn't come.
//!
//! `chronotv-receive` reads and decodes the stream, with the FFmpeg that OBS
//! ships, which `chronotv.dll` links, on two threads of its own. They run
//! outside the diagnostics' crash filter, and the source leaves out the
//! stream's audio, decoding on the GPU, and any color but 8-bit SDR.
//!
//! Its log lines name the stream's URL, which can hold an SRT passphrase:
//! they stay in OBS's log, and none goes to the diagnostics.
//!
//! It warns over OBS's window, as Parker asked (2026-12-10), where the stream
//! comes too late for OBS's frames, with the clock slide that would take it
//! in; where it has no MISB ST 0604 stamps; and where its frames are off the
//! frame grid by more than a line of their video (`chronotv_receive::judge`,
//! [`Judging`]). The warnings name the source, not its URL.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::{Arc, Mutex};

use chronotv_core::{FrameRate, grid};
use chronotv_receive::judge::{self, Judge, Recent, Warning};
use chronotv_receive::{Counts, Picture, Receiver};

use crate::{clock, diagnostics, dialog, obs, sys};

const S_URL: &CStr = c"url";

/// How many frames of OBS's go between the source's lines in the log.
const REPORT_FRAMES: u64 = 600;

/// How many frames of OBS's go into each judgment of the stream
/// ([`Judging`]): 2 s at 60 frames per second.
const JUDGE_FRAMES: u64 = 120;

/// The stream's frame on the GPU: a texture, and the frame's size.
struct Drawn {
    texture: *mut sys::gs_texture_t,
    width: u32,
    height: u32,
}

/// The texture the stream's frame is drawn from.
///
/// It's made, filled and destroyed inside the graphics context, and drawn
/// from in `render()`, which libobs calls inside it, on whichever thread
/// renders the source: OBS's graphics thread, or one that enters the context
/// to render the source itself, as obs-websocket's `GetSourceScreenshot` and
/// `SaveSourceScreenshot` do (`TakeSourceScreenshot`, in its
/// `RequestHandler_Sources.cpp`). So the context comes first, then this
/// texture's lock, and nothing enters the context holding the source's other
/// state (`Source::showing`), which `render()` used to lock inside it.
/// libobs ticks a source outside the context (`obs_graphics_thread_loop` in
/// `libobs/obs-video.c`), and a tick that held that state while it waited for
/// the context, as a screenshot's thread held the context and waited in
/// `render()` for that state, stopped OBS's graphics thread for good: its
/// preview and its stream froze, while its window still answered (OBS 33.0.3,
/// Windows Sandbox, 2026-12-09).
struct Texture(Mutex<Drawn>);

impl Texture {
    const fn new() -> Self {
        Self(Mutex::new(Drawn { texture: ptr::null_mut(), width: 0, height: 0 }))
    }

    /// Puts a picture in the texture, which is made again for a picture of
    /// another size.
    fn show(&self, picture: &Picture) {
        let Ok(stride) = u32::try_from(picture.stride()) else { return };
        let (width, height) = (picture.width(), picture.height());

        // SAFETY: between entering and leaving the graphics context, which a
        // tick doesn't hold, and with its lock taken inside it (see the type's
        // docs). The texture is null or one made here, and libobs copies
        // `height` rows of `stride` bytes from the picture, which has them
        // (`Picture::data`).
        unsafe {
            sys::obs_enter_graphics();
            let mut drawn = obs::lock(&self.0);

            if drawn.texture.is_null() || (drawn.width, drawn.height) != (width, height) {
                if !drawn.texture.is_null() {
                    sys::gs_texture_destroy(drawn.texture);
                }
                drawn.texture =
                    sys::gs_texture_create(width, height, sys::GS_BGRA, 1, ptr::null_mut(), sys::GS_DYNAMIC);
                (drawn.width, drawn.height) = (width, height);
            }
            if !drawn.texture.is_null() {
                sys::gs_texture_set_image(drawn.texture, picture.data().as_ptr(), stride, false);
            }
            drop(drawn);
            sys::obs_leave_graphics();
        }
    }

    /// The texture, for a thread inside the graphics context, where it stays
    /// as it is until that thread leaves.
    fn texture(&self) -> *mut sys::gs_texture_t {
        obs::lock(&self.0).texture
    }

    /// The frame's size, which any thread may ask for, inside the graphics
    /// context or not: the lock is let go before anything else is waited for.
    fn size(&self) -> (u32, u32) {
        let drawn = obs::lock(&self.0);

        (drawn.width, drawn.height)
    }

    fn free(&self) {
        if self.texture().is_null() {
            return;
        }
        // SAFETY: as in show(); nothing draws from a source being destroyed.
        unsafe {
            sys::obs_enter_graphics();
            let mut drawn = obs::lock(&self.0);

            sys::gs_texture_destroy(drawn.texture);
            *drawn = Drawn { texture: ptr::null_mut(), width: 0, height: 0 };
            drop(drawn);
            sys::obs_leave_graphics();
        }
    }
}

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

struct Showing {
    url: String,
    receiver: Option<Receiver>,
    /// The clocks' last pairing, kept through a failed one.
    offset_ns: Option<i64>,
    tally: Tally,
    judging: Judging,
}

struct Source {
    /// libobs's source, which outlives this.
    source: *mut sys::obs_source_t,
    /// Never held while the graphics context is entered (see [`Texture`]).
    showing: Mutex<Showing>,
    texture: Texture,
}

/// Judges the window, once it's [`JUDGE_FRAMES`] long, and warns of what the
/// judge finds.
fn judge(judging: &mut Judging, receiver: &Receiver, rate: FrameRate, url: &str, source: *mut sys::obs_source_t) {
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
        warn(warning, &recent, slide_ns, url, source);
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
        showing.url,
        clock::slide_ns() as f64 / 1e9,
        counts.connections,
        counts.packets,
        counts.stamped,
        counts.unstamped,
        counts.late,
    )
}

/// Starts receiving a URL, or nothing for an empty one.
fn receive(url: &str) -> Option<Receiver> {
    if url.is_empty() {
        return None;
    }
    obs::info(&format!("a receiver source takes {url} in"));
    Some(Receiver::start(url, Box::new(|line| obs::info(&format!("receiver: {line}")))))
}

/// A source's URL, from its settings. A latency that a scene saved from an
/// earlier build gives it is left alone, and does nothing.
///
/// # Safety
///
/// `settings` must be a source's settings.
unsafe fn url_of(settings: *mut sys::obs_data_t) -> String {
    // SAFETY: the name is terminated, and libobs returns a terminated string,
    // which is copied before the settings change.
    let url = unsafe { obs::string(sys::obs_data_get_string(settings, S_URL.as_ptr())) };

    url.unwrap_or_default().trim().to_owned()
}

/// Asks the stream for the frame that belongs to the frame OBS is about to
/// render, and counts what it got.
fn take(source: &Source) -> Option<Arc<Picture>> {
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
    let utc_ns = unsafe { sys::obs_get_video_frame_time() }.cast_signed().wrapping_add(offset_ns);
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
    judge(&mut showing.judging, receiver, rate, &showing.url, source.source);
    picture
}

fn tick(source: &Source) {
    // The source's state is let go first: showing the picture enters the
    // graphics context (see Texture).
    if let Some(picture) = take(source) {
        source.texture.show(&picture);
    }
}

unsafe extern "C" fn on_tick(data: *mut c_void, _seconds: f32) {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || tick(source));
}

unsafe extern "C" fn name(_type_data: *mut c_void) -> *const c_char {
    obs::text_ptr(c"ReceiverSource.Name")
}

unsafe extern "C" fn create(settings: *mut sys::obs_data_t, source: *mut sys::obs_source_t) -> *mut c_void {
    diagnostics::guard(ptr::null_mut(), || {
        // SAFETY: libobs passes the new source's settings.
        let url = unsafe { url_of(settings) };
        let receiver = receive(&url);
        let showing = Showing { url, receiver, offset_ns: None, tally: Tally::default(), judging: Judging::default() };

        Box::into_raw(Box::new(Source { source, showing: Mutex::new(showing), texture: Texture::new() })).cast()
    })
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    diagnostics::guard((), || {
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
        source.texture.free();
    });
}

/// libobs defers it to the source's own tick, on the graphics thread.
unsafe extern "C" fn update(data: *mut c_void, settings: *mut sys::obs_data_t) {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        // SAFETY: libobs passes the source's settings.
        let url = unsafe { url_of(settings) };
        let mut showing = obs::lock(&source.showing);

        if url != showing.url {
            // The old stream's threads end before the new one's start, so a
            // port is free to listen on again.
            drop(showing.receiver.take());
            showing.receiver = receive(&url);
            showing.url = url;
            showing.tally = Tally::default();
            showing.judging = Judging::default();
        }
    });
}

unsafe extern "C" fn defaults(settings: *mut sys::obs_data_t) {
    // SAFETY: libobs passes the settings to fill in, and the name and the
    // string are terminated.
    unsafe { sys::obs_data_set_default_string(settings, S_URL.as_ptr(), c"".as_ptr()) };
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
            properties
        }
    })
}

/// libobs calls it inside its default effect's pass, which a source that
/// doesn't draw for itself (`OBS_SOURCE_CUSTOM_DRAW`) is rendered in.
unsafe extern "C" fn render(data: *mut c_void, _effect: *mut sys::gs_effect_t) {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard((), || {
        let texture = source.texture.texture();

        if !texture.is_null() {
            // SAFETY: the texture is one show() filled, which can't destroy
            // it while this thread is inside the graphics context; zeros for
            // the size draw it at its own.
            unsafe { sys::obs_source_draw(texture, 0, 0, 0, 0, false) };
        }
    });
}

unsafe extern "C" fn width(data: *mut c_void) -> u32 {
    // SAFETY: data is the source create() made, alive until destroy().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard(0, || source.texture.size().0)
}

unsafe extern "C" fn height(data: *mut c_void) -> u32 {
    // SAFETY: as in width().
    let source = unsafe { &*data.cast::<Source>() };

    diagnostics::guard(0, || source.texture.size().1)
}

/// Registers the source with libobs, as the module loads.
pub fn register() {
    let info = sys::obs_source_info {
        id: c"chronotv_receiver".as_ptr(),
        type_: sys::OBS_SOURCE_TYPE_INPUT,
        output_flags: sys::OBS_SOURCE_VIDEO,
        icon_type: sys::OBS_ICON_TYPE_MEDIA,
        get_name: Some(name),
        create: Some(create),
        destroy: Some(destroy),
        update: Some(update),
        get_defaults: Some(defaults),
        get_properties: Some(properties),
        video_tick: Some(on_tick),
        video_render: Some(render),
        get_width: Some(width),
        get_height: Some(height),
        ..Default::default()
    };

    // SAFETY: libobs copies the info, as much of it as the size says, and
    // the ID it keeps a pointer to is static. obs_register_source() is this
    // call, as a macro.
    unsafe { sys::obs_register_source_s(&raw const info, size_of::<sys::obs_source_info>()) };
}
