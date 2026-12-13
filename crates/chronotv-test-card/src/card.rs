// SPDX-License-Identifier: AGPL-3.0-or-later

//! The card's frames, from its filtergraph, on a thread of their own.
//!
//! The graph is FFmpeg's, with its video on an output labeled `[out0]` and
//! its audio on one labeled `[out1]`, as FFmpeg's `lavfi` input names them,
//! which the Media Source opened it through before this module was written.
//! libavfilter runs it, with its video in I420 and its audio in planar float,
//! and the thread takes one frame of video at a time from it, with the
//! frame's share of the audio: the audio's samples a second over the video's
//! frames a second, which has to be a whole number.
//!
//! The thread keeps a few frames ahead of the one showing ([`AHEAD`]), and
//! drops the pictures of those whose turn has passed by the latest frame of
//! the grid the source asked for, so that, as the card starts, it gets to the
//! frame due at the speed it makes them.
//!
//! Their audio is kept, and handed out late, where it follows the audio
//! handed out last ([`Card::take`]): libobs closes a gap of under 70 ms in an
//! asynchronous source's audio by moving what follows it earlier
//! (`TS_SMOOTHING_THRESHOLD` in `source_output_audio_data`, `obs-source.c`,
//! OBS 33.0.0), so the beep would come before its flash for good after the
//! card had fallen behind for a frame or two.

use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use chronotv_core::cycle;
use chronotv_obs as obs;
use ffmpeg_next::{self as ffmpeg, filter, frame};

/// How many frames the thread makes ahead of the one showing: 100 ms at
/// 59.94 frames a second, as many as OBS may render while it waits for one
/// that took longer to make.
const AHEAD: usize = 6;

/// [`Shared::index`] before the source has asked for any frame.
const NO_INDEX: i64 = i64::MIN;

/// One frame of the card, with its share of the audio. `number` counts the
/// card's frames from its first, 0. Its picture is dropped where its turn
/// had passed as it was made.
struct Frame {
    number: u64,
    video: Option<frame::Video>,
    audio: frame::Audio,
}

/// What the card hands the source for a frame of the grid.
pub struct Due {
    /// The card's picture for it, where it's been made in time.
    pub video: Option<frame::Video>,
    /// The audio due by then, in order, each block with the frame of the
    /// grid it belongs to.
    pub audio: Vec<(i64, frame::Audio)>,
}

/// What the thread and the source share.
struct Shared {
    /// The frames made, in order, whose turn hadn't passed when they were.
    queue: Mutex<VecDeque<Frame>>,
    /// Notified when the queue has room again, and when the thread is to end.
    room: Condvar,
    stop: AtomicBool,
    /// The grid's frame the source last asked for, or [`NO_INDEX`].
    index: AtomicI64,
}

/// A card's filtergraph running on a thread of its own, which ends as this
/// is dropped.
pub struct Card {
    shared: Arc<Shared>,
    cycle: NonZeroU32,
    thread: Option<JoinHandle<()>>,
    /// The frame of the grid whose audio was handed out last.
    heard: Option<i64>,
}

impl Card {
    /// Starts the thread that runs `graph`, a card that repeats itself every
    /// `cycle` frames.
    pub fn start(graph: String, cycle: NonZeroU32) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::with_capacity(AHEAD)),
            room: Condvar::new(),
            stop: AtomicBool::new(false),
            index: AtomicI64::new(NO_INDEX),
        });
        let thread = {
            let shared = Arc::clone(&shared);

            thread::Builder::new()
                .name("chronotv-test-card".to_owned())
                .spawn(move || run(&graph, &shared, cycle))
                .inspect_err(|error| obs::warning(&format!("the card's thread didn't start: {error}")))
                .ok()
        };

        Self { shared, cycle, thread, heard: None }
    }

    /// The card's picture for the grid's frame `index`, where it's been made,
    /// and the audio due by then. The picture is `None` where it hasn't been
    /// made, or where the next frame's turn is still to come, as when OBS
    /// renders one frame of the grid twice: the picture before then stays.
    ///
    /// The audio of a frame whose turn has passed is handed out where it
    /// follows the audio handed out last, and is at most `late` frames late,
    /// and dropped otherwise, as it is as the card starts. A frame's own audio
    /// always is: after a gap of more than `late` frames, which the source
    /// makes longer than libobs closes, its audio is heard from its own time.
    pub fn take(&mut self, index: i64, late: u32) -> Due {
        self.shared.index.store(index, Ordering::Relaxed);
        let mut queue = obs::lock(&self.shared.queue);
        let mut due = Due { video: None, audio: Vec::new() };

        while let Some(front) = queue.front() {
            let lead = cycle::lead(front.number, index, self.cycle);
            if lead > 0 {
                break;
            }
            let Some(frame) = queue.pop_front() else { break };
            let at = index.saturating_add(lead);
            let follows = self.heard.is_some_and(|heard| heard.saturating_add(1) == at);

            if lead == 0 || (follows && lead >= -i64::from(late)) {
                due.audio.push((at, frame.audio));
                self.heard = Some(at);
            }
            if lead == 0 {
                due.video = frame.video;
                break;
            }
        }
        drop(queue);
        self.shared.room.notify_one();
        due
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // Under the queue's lock, so that the thread can't miss it between
        // checking and waiting.
        drop(obs::lock(&self.shared.queue));
        self.shared.room.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The filtergraph, configured, with its sinks.
struct Graph {
    /// Kept for the sinks, which are its filters.
    _graph: filter::Graph,
    video: filter::Context,
    audio: filter::Context,
    /// How many of the audio's samples go with each frame of the video.
    samples: usize,
}

impl Graph {
    /// Configures `description`, the card's filtergraph, with sinks for its
    /// `[out0]` and `[out1]`.
    fn open(description: &str) -> Result<Self, String> {
        let find = |name: &str| filter::find(name).ok_or_else(|| format!("FFmpeg has no {name} filter"));
        let failed = |what: &'static str| move |error: ffmpeg::Error| format!("{what}: {error}");
        let mut graph = filter::Graph::new();

        // Each label's filter takes its name, by which the graph's own
        // `[out0]` and `[out1]` find it as it's parsed.
        let mut format = graph.add(&find("format")?, "out0", "pix_fmts=yuv420p").map_err(failed("format"))?;
        let mut video = graph.add(&find("buffersink")?, "video", "").map_err(failed("buffersink"))?;
        let mut aformat = graph.add(&find("aformat")?, "out1", "sample_fmts=fltp").map_err(failed("aformat"))?;
        let mut audio = graph.add(&find("abuffersink")?, "audio", "").map_err(failed("abuffersink"))?;

        format.link(0, &mut video, 0);
        aformat.link(0, &mut audio, 0);
        graph
            .input("out0", 0)
            .and_then(|parser| parser.input("out1", 0))
            .and_then(|parser| parser.parse(description))
            .map_err(failed("the card's filtergraph"))?;
        graph.validate().map_err(failed("configuring the card's filtergraph"))?;

        // SAFETY: both are sinks of the graph, which validate() configured.
        let (rate, sample_rate) = unsafe {
            (
                ffmpeg::ffi::av_buffersink_get_frame_rate(video.as_ptr()),
                ffmpeg::ffi::av_buffersink_get_sample_rate(audio.as_ptr()),
            )
        };
        let samples = i64::from(sample_rate) * i64::from(rate.den);
        let samples = (rate.num > 0 && samples % i64::from(rate.num) == 0)
            .then(|| usize::try_from(samples / i64::from(rate.num)).ok())
            .flatten()
            .filter(|&samples| samples > 0)
            .ok_or_else(|| {
                format!(
                    "the card's audio, at {sample_rate} Hz, doesn't come to a whole number of samples in each of its \
                     frames, at {}/{} a second",
                    rate.num, rate.den
                )
            })?;

        Ok(Self { _graph: graph, video, audio, samples })
    }

    /// The graph's next frame of video, and its share of the audio.
    fn next(&mut self) -> Result<(frame::Video, frame::Audio), ffmpeg::Error> {
        let mut video = frame::Video::empty();
        let mut audio = frame::Audio::empty();

        self.video.sink().frame(&mut video)?;
        self.audio.sink().samples(&mut audio, self.samples)?;
        Ok((video, audio))
    }
}

/// The thread's body: makes the card's frames, and queues them, without the
/// pictures of those whose turn has passed, until it's told to end, or the
/// graph fails. It waits while [`AHEAD`] pictures are queued, and never for
/// a frame without one: its audio takes little room, and waiting for room
/// for it would hold the thread to the source's pace as it catches up.
fn run(description: &str, shared: &Shared, cycle: NonZeroU32) {
    let mut graph = match Graph::open(description) {
        Ok(graph) => graph,
        Err(error) => return obs::warning(&format!("the card shows nothing: {error}")),
    };
    obs::info(&format!(
        "the card runs: {} samples of audio with each frame, in a cycle of {cycle} frames",
        graph.samples
    ));

    for number in 0_u64.. {
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let (video, audio) = match graph.next() {
            Ok(frame) => frame,
            Err(error) => return obs::warning(&format!("the card stopped at its frame {number}: {error}")),
        };
        let index = shared.index.load(Ordering::Relaxed);
        let video = (index == NO_INDEX || cycle::lead(number, index, cycle) >= 0).then_some(video);

        let mut queue = obs::lock(&shared.queue);
        while video.is_some()
            && queue.iter().filter(|frame| frame.video.is_some()).count() >= AHEAD
            && !shared.stop.load(Ordering::Relaxed)
        {
            queue = shared.room.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        queue.push_back(Frame { number, video, audio });
    }
}
