// SPDX-License-Identifier: AGPL-3.0-or-later

//! The receiving side's reader (AGENTS.md, "Receiving"): it takes a stream
//! in with FFmpeg, reads the ST 0604 stamp of each frame it decodes, and
//! hands a compositor the frame that belongs to each frame of the
//! compositor's own grid.
//!
//! A compositor shows, in its frame `n`, a stream's frame `n`, by a clock it
//! slid back by how late its streams arrive (AGENTS.md, "The frame grid" and
//! "The clock slide"). So it asks a [`Receiver`] for one frame of the grid at
//! a time, by its index ([`Receiver::take`]), and gets that frame or nothing:
//! never a neighbor.
//!
//! FFmpeg is the one OBS ships, which the plugin links as OBS's own plugins
//! do, through `ffmpeg-next`, as Koala links its FFmpeg, and it decodes as
//! OBS's Media Source does ([`Decoder`]). Nothing here uses libobs, so it
//! runs without OBS: `examples/probe.rs`.
//!
//! # Decoding just in time
//!
//! A stream's frames arrive as far ahead of their turn as the clock slide,
//! less the time they took to come, and a decoded frame is large: 3 MB at
//! 1080p in 8-bit 4:2:0. So frames
//! wait as packets, as they came, and are decoded only a few frames ahead of
//! the one asked for ([`AHEAD`]). One thread reads the stream, so that
//! nothing backs up into the network, and another decodes.

mod decode;
pub mod judge;
mod shelf;

use std::collections::VecDeque;
use std::ffi::CString;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chronotv_core::FrameRate;
use ffmpeg_next as ffmpeg;
use ffmpeg_next::codec::Parameters;
use ffmpeg_next::ffi::{
    AV_DICT_IGNORE_SUFFIX, AVDictionary, AVInputFormat, av_dict_free, av_dict_get, av_dict_parse_string,
    av_find_input_format, avformat_alloc_context, avformat_close_input, avformat_find_stream_info, avformat_open_input,
};
use ffmpeg_next::format::context::Input;
use ffmpeg_next::util::interrupt;
use ffmpeg_next::{Packet, media};

pub use crate::decode::{Color, Decoder, Layout, Picture, Space, Transfer};
pub use crate::shelf::Counts;
use crate::shelf::Shelf;

/// How many frames past the one asked for are decoded ahead of time. A
/// decoder gives its frames out in bursts as it reorders them, and the
/// compositor mustn't wait on it, so this is more than x264's 3 B-frames and
/// a frame of slack; it holds 8 decoded frames at most, 25 MB at 1080p in
/// 8-bit 4:2:0.
pub const AHEAD: i64 = 8;

/// How many packets wait to be decoded, at most: 50 s of video at 60 frames
/// per second, far past any latency worth asking for. Past it, the stream is
/// decoded again from its next keyframe.
const QUEUE_MAX: usize = 3000;

/// How long the reader waits before it opens a stream again that ended or
/// wouldn't open.
const RETRY: Duration = Duration::from_millis(500);

/// What the receiver says of its stream, for its user's log.
pub type Log = Box<dyn Fn(String) + Send + Sync>;

/// How a receiver takes its stream in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// FFmpeg's name for the stream's format, as `mpegts`, or empty, for
    /// FFmpeg to tell it from the stream's first bytes ([`demuxer`]).
    pub format: String,
    /// Options for FFmpeg as it opens the stream, `key=value` pairs
    /// separated by spaces, as OBS's Media Source takes them ([`open`]).
    pub ffmpeg_options: String,
    /// Whether to decode on the GPU where it can ([`Decoder::new`]).
    pub hardware: bool,
    /// Whether to show the stream from when its first frame arrives, paced
    /// by its stamps, as OBS's Media Source shows a stream, rather than each
    /// frame in its own frame of the grid: for evaluation only
    /// ([`Shelf::bypassed`]).
    pub bypass: bool,
}

/// What the reader hands the decoder.
enum Item {
    /// A stream opened: what its video is, to decode it by.
    Open(Parameters),
    /// One of its packets, and when it came.
    Packet(Packet, Instant),
}

struct State {
    queue: VecDeque<Item>,
    shelf: Shelf<Arc<Picture>>,
    /// The stream's codec, as a person calls it, once it's decoded in
    /// software although the receiver was asked to decode on the GPU
    /// ([`Decoder::refused_hardware`]).
    software_instead: Option<&'static str>,
    /// The codec of the stream last opened, as a person calls it, where it's
    /// one that ChronoTV doesn't stamp ([`decode::stamped`]).
    unstamped_codec: Option<&'static str>,
}

struct Shared {
    state: Mutex<State>,
    /// Wakes the decoder for a packet or for room on the shelf, and either
    /// thread to stop.
    wake: Condvar,
    /// Shared with FFmpeg's interrupt callback too, which holds only this
    /// (`session()`).
    stop: Arc<AtomicBool>,
    /// Whether to decode on the GPU where it can ([`Decoder::new`]).
    hardware: bool,
    log: Log,
}

impl Shared {
    /// The state, even after a thread panicked while it held it: every
    /// change to it is whole before its lock is let go.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Puts an item in the decoder's queue. Past [`QUEUE_MAX`], which only a
    /// stream nobody asks frames of reaches, everything waiting goes, and the
    /// stream is opened for the decoder again, to start from its next
    /// keyframe.
    fn queue(&self, item: Item, parameters: &Parameters) {
        let mut state = self.state();
        if state.queue.len() >= QUEUE_MAX {
            let dropped = state.queue.iter().filter(|item| matches!(item, Item::Packet(..))).count();
            state.shelf.counts.overflowed += dropped as u64;
            state.queue.clear();
            state.queue.push_back(Item::Open(parameters.clone()));
        }
        state.queue.push_back(item);
        drop(state);
        self.wake.notify_all();
    }
}

/// A stream being received, until it's dropped.
pub struct Receiver {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Receiver {
    /// Starts receiving `url`, which is anything FFmpeg opens: for SRT,
    /// `srt://host:port`, with `?mode=listener` to wait for the publisher's
    /// call. It keeps trying until the stream opens, and opens it again when
    /// it ends, as its `options` say.
    pub fn start(url: &str, options: &Options, log: Log) -> Self {
        // Registers nothing since FFmpeg 5; the network is Winsock's start-up.
        let _ = ffmpeg::init();
        ffmpeg::format::network::init();

        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                shelf: if options.bypass { Shelf::bypassed() } else { Shelf::default() },
                software_instead: None,
                unstamped_codec: None,
            }),
            wake: Condvar::new(),
            stop: Arc::new(AtomicBool::new(false)),
            hardware: options.hardware,
            log,
        });
        let reader = {
            let (shared, url, options) = (Arc::clone(&shared), url.to_owned(), options.clone());
            thread::Builder::new().name("chronotv receive: read".into()).spawn(move || read(&shared, &url, &options))
        };
        let decoder = {
            let shared = Arc::clone(&shared);
            thread::Builder::new().name("chronotv receive: decode".into()).spawn(move || decode(&shared))
        };
        let threads = [reader, decoder]
            .into_iter()
            .filter_map(|thread| thread.map_err(|error| (shared.log)(format!("no thread: {error}"))).ok())
            .collect();
        Self { shared, threads }
    }

    /// The stream's frame for one frame of the grid at `rate`, by its index,
    /// if it has come and been decoded. Meant to be called once for each
    /// frame the compositor renders, with rising indices: frames of the
    /// stream before `index` are let go, and the decoder is told how far to
    /// go on.
    pub fn take(&self, rate: FrameRate, index: i64) -> Option<Arc<Picture>> {
        let picture = self.shared.state().shelf.ask(rate, index, Instant::now());
        self.shared.wake.notify_all();
        picture
    }

    /// The stream's codec, as a person calls it, where the receiver was asked
    /// to decode on the GPU and has decoded it in software: from when that's
    /// first known on.
    pub fn software_instead(&self) -> Option<&'static str> {
        self.shared.state().software_instead
    }

    /// The stream's codec, as a person calls it, where it's one that ChronoTV
    /// doesn't stamp, so that its frames carry no MISB ST 0604 stamp: from
    /// when the stream opens.
    pub fn unstamped_codec(&self) -> Option<&'static str> {
        self.shared.state().unstamped_codec
    }

    /// What has come of the stream so far.
    pub fn counts(&self) -> Counts {
        self.shared.state().shelf.counts
    }

    /// What has come of the stream since this was last called, or since it
    /// started: a window to judge it by ([`judge`]).
    pub fn recent(&self) -> judge::Recent {
        std::mem::take(&mut self.shared.state().shelf.recent)
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
        for thread in self.threads.drain(..) {
            // A panic there has been reported already, by the panic hook.
            let _ = thread.join();
        }
    }
}

/// The reader's thread: opens the stream, and again whenever it ends.
fn read(shared: &Arc<Shared>, url: &str, options: &Options) {
    let demuxer = demuxer(shared, &options.format);
    // Said once, rather than at every opening.
    let mut said = false;
    while !shared.stopped() {
        let ffmpeg_options = FfmpegOptions::parse(&options.ffmpeg_options, &mut |line| {
            if !said {
                (shared.log)(line);
            }
        });
        let result = session(shared, url, demuxer, ffmpeg_options, &mut |line| {
            if !said {
                (shared.log)(line);
            }
        });
        said = true;
        match result {
            Ok(()) => (shared.log)(format!("{url} ended")),
            Err(ffmpeg::Error::Exit) => {}
            Err(error) => (shared.log)(format!("{url}: {error}")),
        }
        let state = shared.state();
        let _ = shared.wake.wait_timeout_while(state, RETRY, |_| !shared.stopped());
    }
}

/// FFmpeg's demuxer for the format it calls `format`, as `mpegts`, which OBS's
/// Media Source takes as its Input Format (`init_avformat` in
/// `shared/media-playback/media-playback/media.c`, OBS 33.0.0), so that FFmpeg
/// reads the stream as that from its first byte. Or none, for FFmpeg to tell
/// the format from the stream's first bytes: for an empty name, and for one
/// FFmpeg doesn't know, which is logged, as the Media Source does.
fn demuxer(shared: &Shared, format: &str) -> *const AVInputFormat {
    if format.is_empty() {
        return ptr::null();
    }
    // SAFETY: a terminated name; FFmpeg's demuxers are static.
    let found = CString::new(format).map_or(ptr::null(), |name| unsafe { av_find_input_format(name.as_ptr()) });
    if found.is_null() {
        (shared.log)(format!("FFmpeg has no input format {format:?}, so it tells the stream's from its first bytes"));
    }
    found
}

/// FFmpeg's options for opening a stream, as the Media Source parses them
/// (`init_avformat` in `media.c`, OBS 33.0.0): `key=value` pairs separated by
/// spaces, through `av_dict_parse_string`. A string it can't parse whole is
/// logged, and what it parsed of it is used, as there.
struct FfmpegOptions(*mut AVDictionary);

impl FfmpegOptions {
    fn parse(text: &str, log: &mut dyn FnMut(String)) -> Self {
        let mut options = Self(ptr::null_mut());
        if text.trim().is_empty() {
            return options;
        }
        let Ok(pairs) = CString::new(text) else {
            log("its FFmpeg options hold a NUL character, so none is used".to_owned());
            return options;
        };
        // SAFETY: terminated strings; FFmpeg allocates the dictionary, which
        // drop() frees.
        let parsed = unsafe { av_dict_parse_string(&mut options.0, pairs.as_ptr(), c"=".as_ptr(), c" ".as_ptr(), 0) };
        if parsed < 0 {
            log(format!("its FFmpeg options aren't all key=value pairs: {}", ffmpeg::Error::from(parsed)));
        }
        options
    }

    /// The keys left, which FFmpeg didn't take.
    fn keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        let mut entry = ptr::null();
        loop {
            // SAFETY: the dictionary is FFmpeg's, or null, and `entry` is one
            // of its entries or null; the empty key with IGNORE_SUFFIX matches
            // every entry in turn.
            entry = unsafe { av_dict_get(self.0, c"".as_ptr(), entry, AV_DICT_IGNORE_SUFFIX) };
            if entry.is_null() {
                return keys;
            }
            // SAFETY: an entry's key is a terminated string.
            keys.push(unsafe { std::ffi::CStr::from_ptr((*entry).key) }.to_string_lossy().into_owned());
        }
    }
}

impl Drop for FfmpegOptions {
    fn drop(&mut self) {
        // SAFETY: FFmpeg's dictionary, or null, which it takes too.
        unsafe { av_dict_free(&mut self.0) };
    }
}

/// Opens `url` as ffmpeg-next's `input_with_interrupt()` does (8.1.0's
/// `src/format/mod.rs`), but in `demuxer`'s format, where there's one, and
/// with `options`, neither of which that can take. FFmpeg asks `interrupt`
/// while it waits. Options FFmpeg didn't take are logged.
fn open(
    url: &str,
    demuxer: *const AVInputFormat,
    mut options: FfmpegOptions,
    log: &mut dyn FnMut(String),
    interrupt: impl FnMut() -> bool,
) -> Result<Input, ffmpeg::Error> {
    let path = CString::new(url).map_err(|_| ffmpeg::Error::InvalidData)?;
    // SAFETY: as input_with_interrupt() does: the context is FFmpeg's, which
    // avformat_open_input() frees where it fails, and the closure is FFmpeg's
    // for good (`session()`). `demuxer` is null or one of FFmpeg's, and the
    // options are FFmpeg's dictionary, which it leaves what it didn't take
    // in.
    unsafe {
        let mut context = avformat_alloc_context();
        if context.is_null() {
            return Err(ffmpeg::Error::Other { errno: ffmpeg::util::error::ENOMEM });
        }
        (*context).interrupt_callback = interrupt::new(Box::new(interrupt)).interrupt;
        let opened = avformat_open_input(&mut context, path.as_ptr(), demuxer, &mut options.0);
        let unused = options.keys();
        if !unused.is_empty() {
            log(format!("FFmpeg didn't take these of its FFmpeg options: {}", unused.join(", ")));
        }
        match opened {
            0 => match avformat_find_stream_info(context, ptr::null_mut()) {
                found if found >= 0 => Ok(Input::wrap(context)),
                error => {
                    avformat_close_input(&mut context);
                    Err(ffmpeg::Error::from(error))
                }
            },
            error => Err(ffmpeg::Error::from(error)),
        }
    }
}

/// One connection: every packet of its video goes to the decoder, until the
/// stream ends or fails, or the receiver stops.
fn session(
    shared: &Arc<Shared>,
    url: &str,
    demuxer: *const AVInputFormat,
    ffmpeg_options: FfmpegOptions,
    log: &mut dyn FnMut(String),
) -> Result<(), ffmpeg::Error> {
    // FFmpeg asks this while it waits, on the network above all, and gives
    // up with `Exit` once it's true. ffmpeg-next never frees it: its
    // `interrupt::new()` hands FFmpeg the closure with `Box::into_raw`, and
    // nothing takes it back (`src/util/interrupt.rs`, 8.1.0). So it holds the
    // flag alone, a few bytes for each time the stream opens; holding the
    // receiver's state, it would keep that and its decoded frames forever.
    // TODO(#11): 9.0.0 frees it (`InterruptGuard`, from zmwangx/rust-ffmpeg's
    // `c0abdc3611`), but builds only on FFmpeg 9, and OBS 33's is 8.1.
    let interrupt = {
        let stop = Arc::clone(&shared.stop);
        move || stop.load(Ordering::SeqCst)
    };
    let mut input = open(url, demuxer, ffmpeg_options, log, interrupt)?;
    let (index, parameters) = {
        let stream = input.streams().best(media::Type::Video).ok_or(ffmpeg::Error::StreamNotFound)?;
        (stream.index(), stream.parameters())
    };
    (shared.log)(format!("{url} opened: its video is {:?}", parameters.id()));
    let unstamped_codec = (!decode::stamped(parameters.id())).then(|| decode::spoken(parameters.id()));
    if let Some(codec) = unstamped_codec {
        (shared.log)(format!("its video is in {codec}, which ChronoTV doesn't stamp"));
    }
    {
        let mut state = shared.state();
        state.shelf.counts.connections += 1;
        state.unstamped_codec = unstamped_codec;
    }
    shared.queue(Item::Open(parameters.clone()), &parameters);

    while !shared.stopped() {
        let mut packet = Packet::empty();
        match packet.read(&mut input) {
            Ok(()) if packet.stream() == index => {
                shared.state().shelf.counts.packets += 1;
                shared.queue(Item::Packet(packet, Instant::now()), &parameters);
            }
            Ok(()) => {}
            Err(ffmpeg::Error::Eof) => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// The decoder's thread: decodes what the reader queued, as far ahead as the
/// shelf wants, and shelves each stamped frame by its place on the grid.
fn decode(shared: &Shared) {
    let mut decoder: Option<Decoder> = None;
    loop {
        let item = {
            let mut state = shared.state();
            loop {
                if shared.stopped() {
                    return;
                }
                // A newly opened stream is taken up at once: its packets'
                // frames are placed against it, not the one before.
                let ready = match state.queue.front() {
                    Some(Item::Open(_)) => true,
                    Some(Item::Packet(..)) => state.shelf.wants_more(),
                    None => false,
                };
                if ready && let Some(item) = state.queue.pop_front() {
                    break item;
                }
                state = shared.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
        };
        match item {
            Item::Open(parameters) => {
                shared.state().shelf.restart();
                decoder = Decoder::new(parameters, shared.hardware)
                    .map_err(|error| (shared.log)(format!("no decoder: {error}")))
                    .ok();
                if let Some(decoder) = &decoder {
                    (shared.log)(format!("decoding in {}", decoder.place()));
                    refused_hardware(shared, decoder);
                }
            }
            Item::Packet(packet, arrived) => {
                let Some(decoder) = decoder.as_mut() else { continue };
                if let Err(error) = frames(shared, decoder, &packet, arrived) {
                    shared.state().shelf.counts.refused += 1;
                    (shared.log)(format!("a packet wouldn't decode: {error}"));
                }
                refused_hardware(shared, decoder);
            }
        }
    }
}

/// Notes, once, that the stream is decoded in software although the receiver
/// was asked to decode on the GPU.
fn refused_hardware(shared: &Shared, decoder: &Decoder) {
    let Some(codec) = decoder.refused_hardware() else { return };
    let mut state = shared.state();

    if state.software_instead.is_none() {
        state.software_instead = Some(codec);
        drop(state);
        (shared.log)(format!("no GPU here decodes this {codec} stream: decoding it in software"));
    }
}

/// Decodes one packet, and shelves the frames that come of it.
fn frames(shared: &Shared, decoder: &mut Decoder, packet: &Packet, arrived: Instant) -> Result<(), ffmpeg::Error> {
    decoder.feed(
        packet,
        // Only a frame that's still to be shown is converted: one whose turn
        // has passed is counted, and left.
        |stamp, size| shared.state().shelf.place(stamp, size, arrived),
        |picture| shared.state().shelf.put(picture.index(), Arc::new(picture)),
    )
}
