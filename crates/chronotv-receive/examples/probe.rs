// SPDX-License-Identifier: AGPL-3.0-or-later

//! Receives a stream without OBS, and says how its frames came.
//!
//! ```text
//! chronotv-receive-probe [--software] list URL FPS_NUM FPS_DEN
//! chronotv-receive-probe [--software] [--format NAME] [--bypass] live URL FPS_NUM FPS_DEN LATENCY_FRAMES SECONDS
//! ```
//!
//! Each decodes on the GPU where it can, as the receiver source does by
//! default, and says where it decoded; `--software` decodes in software.
//! `live` reads the stream in FFmpeg's input format `NAME`, as `mpegts`, as
//! the receiver source does by default, and tells the stream's format from
//! its first bytes without one. `--bypass` shows the stream from when its
//! first frame arrives, as the source's receiving bypass does, where
//! `LATENCY_FRAMES` changes nothing.
//!
//! `list` decodes a whole file, or a stream until it ends, and says what
//! stamps its frames carried and where they fall on the grid, as
//! `test/sandbox/analyze.ps1` says of the same file from FFmpeg's trace of
//! its headers.
//!
//! `live` does what a compositing OBS would (AGENTS.md, "Receiving"): it
//! counts its own frames on from the grid's frame as it starts, by this
//! computer's clock, and for each one asks for the stream's frame
//! `LATENCY_FRAMES` before it, and counts the frames it got. With each, it
//! takes the stream's audio due, and says how far each block's start is from
//! the end of the one before, which is none for audio timed as it was sent.
//!
//! Both need FFmpeg's DLLs, obs-deps', on `PATH`.

use std::process::ExitCode;
use std::str::FromStr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, thread};

use chronotv_core::FrameRate;
use chronotv_core::bitstream::Stamp;
use chronotv_core::grid;
use chronotv_receive::{Decoder, Layout, Options, Receiver};
use ffmpeg_next as ffmpeg;
use ffmpeg_next::{Packet, media};

fn number<T: FromStr>(text: &str, what: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{what} isn't a number it can take: {text}"))
}

fn rate(num: &str, den: &str) -> Result<FrameRate, String> {
    FrameRate::new(number(num, "FPS_NUM")?, number(den, "FPS_DEN")?)
        .ok_or_else(|| "the frame rate has a zero in it".into())
}

/// What `list` gathers from the frames' stamps, in the order the decoder
/// gave them out, which is the order they were rendered in.
#[derive(Default)]
struct Listed {
    stamps: Vec<Stamp>,
    unstamped: u64,
    pictures: u64,
    /// The size and layout of the last.
    shape: Option<(u32, u32, Layout)>,
}

fn list(url: &str, rate: FrameRate, hardware: bool) -> Result<(), String> {
    let failed = |error: ffmpeg::Error| format!("{url}: {error}");
    ffmpeg::init().map_err(failed)?;
    ffmpeg::format::network::init();
    let mut input = ffmpeg::format::input(url).map_err(failed)?;
    let (video, parameters) = {
        let stream = input.streams().best(media::Type::Video).ok_or("no video in it")?;
        (stream.index(), stream.parameters())
    };
    let mut decoder = Decoder::new(parameters, hardware).map_err(failed)?;
    println!("decoding in {}", decoder.place());

    let mut listed = Listed::default();
    let (mut packets, mut refused) = (0_u64, 0_u64);
    let mut packet = Packet::empty();
    loop {
        // Split borrows: one closure counts the stamps, the other the
        // pictures, each frame's place being its number.
        let Listed { stamps, unstamped, pictures, shape } = &mut listed;
        let place = |stamp: Option<&Stamp>, _timestamp: Option<i64>, _size: (u32, u32)| match stamp {
            Some(stamp) => {
                stamps.push(*stamp);
                Some(stamps.len() as i64)
            }
            None => {
                *unstamped += 1;
                None
            }
        };
        let put = |picture: chronotv_receive::Picture| {
            *pictures += 1;
            *shape = Some((picture.width(), picture.height(), picture.layout()));
            // Every row of every plane is there to read.
            assert!(picture.planes().all(|(rows, stride)| stride > 0 && rows.len().is_multiple_of(stride)));
        };
        match packet.read(&mut input) {
            Ok(()) if packet.stream() == video => {
                packets += 1;
                if decoder.feed(&packet, place, put).is_err() {
                    refused += 1;
                }
            }
            Ok(()) => {}
            Err(ffmpeg::Error::Eof) => {
                decoder.finish(place, put).map_err(failed)?;
                break;
            }
            Err(error) => return Err(failed(error)),
        }
    }

    let Listed { stamps, unstamped, pictures, shape } = listed;
    println!("decoded in {}", decoder.place());
    if let Some(codec) = decoder.refused_hardware() {
        println!("asked to decode on the GPU, it decoded this {codec} stream in software");
    }
    println!("packets: {packets}, of which {refused} wouldn't decode");
    println!(
        "frames: {} with a stamp, {unstamped} without; {pictures} made pictures, the last {}",
        stamps.len(),
        shape.map_or("of none".into(), |(width, height, layout)| format!("{width}x{height} in {layout:?}"))
    );
    let mut statuses = std::collections::BTreeMap::<u8, u64>::new();
    for stamp in &stamps {
        *statuses.entry(stamp.status).or_default() += 1;
    }
    let statuses: Vec<String> = statuses.iter().map(|(status, count)| format!("0x{status:02X} x{count}")).collect();
    println!("status bytes: {}", statuses.join(", "));
    let backward = stamps.windows(2).filter(|pair| pair[1].misp_us <= pair[0].misp_us).count();
    println!("stamps that don't come after the one before, as the decoder gave them out: {backward}");

    let positions: Vec<grid::Position> = stamps
        .iter()
        .filter_map(|stamp| grid::ptp_ns_from_misp(stamp.misp_us))
        .map(|ptp_ns| grid::position(rate, ptp_ns))
        .collect();
    if let (Some(first), Some(last)) = (positions.first(), positions.last()) {
        let ms = |ns: i64| ns as f64 / 1e6;
        let least = positions.iter().map(|position| position.phase_ns).min().unwrap_or_default();
        let most = positions.iter().map(|position| position.phase_ns).max().unwrap_or_default();
        let repeated = positions.windows(2).filter(|pair| pair[1].index == pair[0].index).count();
        let skipped: i64 = positions.windows(2).map(|pair| (pair[1].index - pair[0].index - 1).max(0)).sum();
        println!(
            "on the grid at {}/{}: frames {} to {}, {repeated} of them on the frame before's, {skipped} of the grid's \
             skipped; the first {:+.3} ms from its alignment point, all within {:+.3} to {:+.3} ms",
            rate.num(),
            rate.den(),
            first.index,
            last.index,
            ms(first.phase_ns),
            ms(least),
            ms(most),
        );
    }
    Ok(())
}

/// This computer's clock, as PTP time in nanoseconds.
fn ptp_now_ns() -> i64 {
    let utc = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    grid::ptp_ns_from_utc(i64::try_from(utc.as_nanos()).unwrap_or(i64::MAX))
}

fn live(url: &str, rate: FrameRate, latency: i64, seconds: u64, options: &Options) -> Result<(), String> {
    let receiver = Receiver::start(url, options, Box::new(|line| eprintln!("receiver: {line}")));
    let period = Duration::from_nanos(u64::from(rate.den()) * 1_000_000_000 / u64::from(rate.num()));
    let started = Instant::now();

    // Frames asked for, got, and not got since the first one came; and
    // whether each frame got was the one asked for.
    let (mut asked, mut got, mut missed, mut wrong) = (0_u64, 0_u64, 0_u64, 0_u64);
    let mut first: Option<(Duration, u32, u32)> = None;
    // Blocks of audio taken, their length in seconds, the end of the last,
    // and the least and most that a block started after the one before
    // ended, in nanoseconds.
    let (mut blocks, mut heard_s) = (0_u64, 0.0_f64);
    let mut end_ns: Option<i64> = None;
    let mut gaps_ns: Option<(i64, i64)> = None;
    let mut tick = started;
    // Its frames are counted from the grid's frame now, as OBS counts its
    // own from its first, and not read from the clock again for each: a
    // wake-up a frame late would then ask for one frame twice and skip the
    // next, which says nothing of the receiver.
    let mut frame = grid::index(rate, ptp_now_ns());
    while started.elapsed() < Duration::from_secs(seconds) {
        let want = frame - latency;
        frame += 1;
        asked += 1;
        match receiver.take(rate, want) {
            Some(picture) => {
                got += 1;
                wrong += u64::from(picture.index() != want);
                first.get_or_insert((started.elapsed(), picture.width(), picture.height()));
            }
            None if first.is_some() => missed += 1,
            None => {}
        }
        for sound in receiver.sounds(grid::alignment_ns(rate, want)) {
            let length_ns = i64::from(sound.frames()) * 1_000_000_000 / i64::from(sound.rate().max(1));
            if let Some(end_ns) = end_ns {
                let gap = sound.at_ptp_ns() - end_ns;
                gaps_ns = Some(gaps_ns.map_or((gap, gap), |(least, most)| (least.min(gap), most.max(gap))));
            }
            end_ns = Some(sound.at_ptp_ns() + length_ns);
            blocks += 1;
            heard_s += length_ns as f64 / 1e9;
        }
        tick += period;
        thread::sleep(tick.saturating_duration_since(Instant::now()));
    }

    let counts = receiver.counts();
    drop(receiver);
    println!("asked for {asked} frames, {latency} behind the grid's, over {seconds} s");
    match first {
        Some((after, width, height)) => println!(
            "the first came {:.1} s in, at {width}x{height}; from then on, got {got}, of which {wrong} weren't the one \
             asked for, and missed {missed}",
            after.as_secs_f64()
        ),
        None => println!("none came"),
    }
    match gaps_ns {
        Some((least, most)) => println!(
            "took {blocks} blocks of audio, {heard_s:.2} s of it, each starting {:.3} to {:.3} ms after the one before \
             ended",
            least as f64 / 1e6,
            most as f64 / 1e6
        ),
        None => println!("took {blocks} blocks of audio"),
    }
    println!("{counts:?}");
    if let Some((least, most)) = counts.margin_ns {
        println!(
            "frames arrived {:.1} to {:.1} ms before their turn: the latency could come down by {:.1} frames",
            least as f64 / 1e6,
            most as f64 / 1e6,
            (least as f64 / period.as_nanos() as f64).floor()
        );
    }
    Ok(())
}

fn run(mut args: &[String]) -> Result<(), String> {
    let mut options = Options { hardware: true, ..Options::default() };
    loop {
        match args {
            [flag, rest @ ..] if flag == "--software" => (options.hardware, args) = (false, rest),
            [flag, name, rest @ ..] if flag == "--format" => (options.format, args) = (name.clone(), rest),
            [flag, rest @ ..] if flag == "--bypass" => (options.bypass, args) = (true, rest),
            _ => break,
        }
    }
    match args {
        [mode, url, num, den] if mode == "list" && options.format.is_empty() && !options.bypass => {
            list(url, rate(num, den)?, options.hardware)
        }
        [mode, url, num, den, latency, seconds] if mode == "live" => {
            live(url, rate(num, den)?, number(latency, "LATENCY_FRAMES")?, number(seconds, "SECONDS")?, &options)
        }
        _ => Err(String::new()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.is_empty() => {
            eprintln!("usage: chronotv-receive-probe [--software] list URL FPS_NUM FPS_DEN");
            eprintln!(
                "       chronotv-receive-probe [--software] [--format NAME] [--bypass] live URL FPS_NUM FPS_DEN \
                 LATENCY_FRAMES SECONDS"
            );
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
