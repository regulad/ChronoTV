// SPDX-License-Identifier: AGPL-3.0-or-later

//! A stream's audio (AGENTS.md, "Receiving"), decoded in software as OBS's
//! Media Source decodes it (`mp_media_next_audio` in
//! `shared/media-playback/media-playback/media.c`, OBS 33.0.0), and timed by
//! the stream's video.
//!
//! The sender's audio and video share one clock, their timestamps, and each
//! video frame says when its timestamp is shown: a stamped frame's at its
//! stamp, by the grid, or, bypassed, where its turn moved it, and any other
//! frame's as far from the latest stamped frame's as its timestamp is from
//! that one's, or from when it arrived (`Shelf::shown_ptp_ns`). So each
//! block of audio is timed by the latest frame: as far from it as its
//! timestamp is from the frame's ([`Sounds::clock`]). The audio carries
//! nothing of ChronoTV's own.
//!
//! Audio waits as packets, as video does, and each packet is decoded half a
//! second before its time ([`DECODE_AHEAD_NS`]): a slide can hold a stream's
//! packets for as long as an hour, which decoded audio would take a gigabyte
//! for.

use std::collections::VecDeque;

use ffmpeg_next as ffmpeg;
use ffmpeg_next::codec::Parameters;
use ffmpeg_next::format::Sample;
use ffmpeg_next::format::sample::Type;
use ffmpeg_next::{Packet, Rational, frame};

/// How far ahead of the frame last asked for a packet of audio is decoded.
/// OBS has to have each block before its audio thread mixes it, which it does
/// up to about a second behind real time, by how late its sources' audio
/// comes (`audio_callback` in `libobs/obs-audio.c`): before it, at all, so
/// that it doesn't wait longer for every source's audio.
pub const DECODE_AHEAD_NS: i64 = 500_000_000;

/// How far ahead of now a block is handed out at most ([`Sounds::take`]). OBS
/// takes an asynchronous source's audio at its own timestamp only within 2 s
/// of now (`MAX_TS_VAR` in `libobs/obs-internal.h`, and
/// `source_output_audio_data` in `libobs/obs-source.c`, OBS 33.0.0), and moves
/// anything else to now.
pub const HAND_AHEAD_NS: i64 = 1_000_000_000;

/// How many decoded blocks wait at most, which only a stream nobody takes the
/// audio of reaches: AAC's blocks of 1024 samples, at 48 kHz, for 5.5 s. Past
/// it, the oldest go.
const SOUNDS_MAX: usize = 256;

/// A block's samples, as OBS takes them (`convert_sample_format` in
/// `media.c`): the Media Source passes on no others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Samples {
    U8,
    S16,
    S32,
    Float,
    U8Planar,
    S16Planar,
    S32Planar,
    FloatPlanar,
}

impl Samples {
    const fn of(format: Sample) -> Option<Self> {
        Some(match format {
            Sample::U8(Type::Packed) => Self::U8,
            Sample::I16(Type::Packed) => Self::S16,
            Sample::I32(Type::Packed) => Self::S32,
            Sample::F32(Type::Packed) => Self::Float,
            Sample::U8(Type::Planar) => Self::U8Planar,
            Sample::I16(Type::Planar) => Self::S16Planar,
            Sample::I32(Type::Planar) => Self::S32Planar,
            Sample::F32(Type::Planar) => Self::FloatPlanar,
            _ => return None,
        })
    }

    const fn planar(self) -> bool {
        matches!(self, Self::U8Planar | Self::S16Planar | Self::S32Planar | Self::FloatPlanar)
    }
}

/// A decoded block of the stream's audio, and when it's heard.
pub struct Sound {
    at_ptp_ns: i64,
    frame: frame::Audio,
    samples: Samples,
}

impl Sound {
    /// Its first sample's time, in nanoseconds of the PTP time that frames
    /// are asked for by ([`crate::Receiver::take`]).
    pub const fn at_ptp_ns(&self) -> i64 {
        self.at_ptp_ns
    }

    /// Samples in each channel.
    pub fn frames(&self) -> u32 {
        u32::try_from(self.frame.samples()).unwrap_or(0)
    }

    pub fn rate(&self) -> u32 {
        self.frame.rate()
    }

    pub fn channels(&self) -> u16 {
        self.frame.channels()
    }

    pub const fn samples(&self) -> Samples {
        self.samples
    }

    /// Its planes: one for each channel where its samples are planar, else
    /// one with the channels interleaved.
    pub fn planes(&self) -> impl Iterator<Item = &[u8]> {
        let planes = if self.samples.planar() { usize::from(self.channels()) } else { 1 };
        (0..planes).map(|plane| self.frame.data(plane))
    }
}

/// A block as it's decoded, before it's timed.
pub struct Heard {
    /// Its timestamp, in nanoseconds of the sender's clock.
    pts_ns: i64,
    frame: frame::Audio,
    samples: Samples,
}

/// A timestamp in a stream's time base, in nanoseconds.
pub fn ns(timestamp: i64, base: Rational) -> i64 {
    let (num, den) = (i128::from(base.numerator()), i128::from(base.denominator()));
    if den == 0 {
        return 0;
    }
    let ns = i128::from(timestamp) * num * 1_000_000_000 / den;
    i64::try_from(ns).unwrap_or(if ns < 0 { i64::MIN } else { i64::MAX })
}

/// When a timestamp of a stream's is heard, by the latest video frame
/// ([`Sounds::at`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing {
    /// In nanoseconds of the PTP time that frames are asked for by.
    At(i64),
    /// No frame of its connection has been placed yet.
    Unknown,
    /// It's of a connection that a newer one has replaced.
    Stale,
}

/// The latest video frame: its connection, its timestamp, and when it's
/// shown, both in nanoseconds.
#[derive(Clone, Copy, Debug)]
struct Clock {
    connection: u64,
    pts_ns: i64,
    ptp_ns: i64,
}

/// The stream's decoded audio, each block timed, until it's taken.
#[derive(Default)]
pub struct Sounds {
    clock: Option<Clock>,
    waiting: VecDeque<Sound>,
    /// Blocks decoded and timed.
    pub timed: u64,
    /// Blocks let go: whose time passed before they were taken, decoded
    /// without a time, or let go for room.
    pub late: u64,
}

impl Sounds {
    /// A video frame of `connection`, whose timestamp is `pts_ns`, is shown
    /// at `ptp_ns`: the stream's audio is timed by it from here on.
    pub const fn clock(&mut self, connection: u64, pts_ns: i64, ptp_ns: i64) {
        self.clock = Some(Clock { connection, pts_ns, ptp_ns });
    }

    /// The video's turns moved by `by_ns` (`Shelf::hold_back`), and the
    /// audio moves with them: what's timed of it, and what's timed from here
    /// on, until the next frame times it.
    pub fn shift(&mut self, by_ns: i64) {
        if let Some(clock) = &mut self.clock {
            clock.ptp_ns = clock.ptp_ns.saturating_add(by_ns);
        }
        for sound in &mut self.waiting {
            sound.at_ptp_ns = sound.at_ptp_ns.saturating_add(by_ns);
        }
    }

    /// When a timestamp of `connection`'s is heard: as far from the latest
    /// video frame as it is from that frame's timestamp.
    pub fn at(&self, connection: u64, pts_ns: i64) -> Timing {
        match self.clock {
            Some(clock) if clock.connection == connection => {
                Timing::At(clock.ptp_ns.saturating_add(pts_ns.saturating_sub(clock.pts_ns)))
            }
            Some(clock) if clock.connection > connection => Timing::Stale,
            _ => Timing::Unknown,
        }
    }

    /// Times a block of `connection`'s, and keeps it until it's taken.
    pub fn put(&mut self, connection: u64, heard: Heard) {
        let Timing::At(at_ptp_ns) = self.at(connection, heard.pts_ns) else {
            self.late += 1;
            return;
        };
        self.timed += 1;
        self.waiting.push_back(Sound { at_ptp_ns, frame: heard.frame, samples: heard.samples });
        while self.waiting.len() > SOUNDS_MAX {
            self.waiting.pop_front();
            self.late += 1;
        }
    }

    /// The blocks to hand on at `now_ptp_ns`, the time the frame about to be
    /// shown is asked for by: those from now to [`HAND_AHEAD_NS`] past it. A
    /// block whose time has passed goes, since OBS would wait longer for
    /// every source's audio to take it.
    pub fn take(&mut self, now_ptp_ns: i64) -> Vec<Sound> {
        let mut taken = Vec::new();
        while let Some(sound) = self.waiting.front() {
            if sound.at_ptp_ns >= now_ptp_ns.saturating_add(HAND_AHEAD_NS) {
                break;
            }
            let sound = self.waiting.pop_front().expect("the block just looked at");
            if sound.at_ptp_ns < now_ptp_ns {
                self.late += 1;
            } else {
                taken.push(sound);
            }
        }
        taken
    }
}

/// A stream's audio decoder, in software, as the Media Source decodes audio.
pub struct Decoder {
    codec: ffmpeg::decoder::Audio,
    /// The connection whose audio it decodes.
    connection: u64,
    /// The time base its packets' timestamps are in.
    time_base: Rational,
    /// Whether a block in samples OBS doesn't take was logged: once.
    refused: bool,
}

impl Decoder {
    pub fn new(parameters: Parameters, time_base: Rational, connection: u64) -> Result<Self, ffmpeg::Error> {
        let codec = ffmpeg::codec::Context::from_parameters(parameters)?.decoder().audio()?;
        Ok(Self { codec, connection, time_base, refused: false })
    }

    pub const fn connection(&self) -> u64 {
        self.connection
    }

    /// A packet's timestamp, in nanoseconds, where it has one.
    pub fn pts_ns(&self, packet: &Packet) -> Option<i64> {
        packet.pts().map(|pts| ns(pts, self.time_base))
    }

    /// Decodes a packet, and hands each block that comes of it to `put`. A
    /// block without a timestamp goes, and so does one in samples OBS doesn't
    /// take, which is logged once.
    pub fn feed(
        &mut self,
        packet: &Packet,
        log: &dyn Fn(String),
        mut put: impl FnMut(Heard),
    ) -> Result<(), ffmpeg::Error> {
        self.codec.send_packet(packet)?;
        let mut decoded = frame::Audio::empty();
        while self.codec.receive_frame(&mut decoded).is_ok() {
            let Some(timestamp) = decoded.timestamp().or_else(|| decoded.pts()) else { continue };
            let Some(samples) = Samples::of(decoded.format()) else {
                if !self.refused {
                    self.refused = true;
                    log(format!(
                        "its audio is in samples OBS doesn't take, {:?}, so none of it plays",
                        decoded.format()
                    ));
                }
                continue;
            };
            let frame = std::mem::replace(&mut decoded, frame::Audio::empty());
            put(Heard { pts_ns: ns(timestamp, self.time_base), frame, samples });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block with the timestamp `pts_ns`, and no samples.
    fn heard(pts_ns: i64) -> Heard {
        Heard { pts_ns, frame: frame::Audio::empty(), samples: Samples::FloatPlanar }
    }

    fn times(sounds: &[Sound]) -> Vec<i64> {
        sounds.iter().map(Sound::at_ptp_ns).collect()
    }

    /// OBS takes the samples the Media Source passes on, and no others.
    #[test]
    fn samples_are_the_media_sources() {
        assert_eq!(Samples::of(Sample::F32(Type::Planar)), Some(Samples::FloatPlanar));
        assert_eq!(Samples::of(Sample::I16(Type::Packed)), Some(Samples::S16));
        assert_eq!(Samples::of(Sample::F64(Type::Planar)), None);
        assert_eq!(Samples::of(Sample::I64(Type::Packed)), None);
    }

    /// MPEG-TS's 90 kHz, and a sample rate's own base.
    #[test]
    fn timestamps_are_nanoseconds() {
        assert_eq!(ns(90_000, Rational::new(1, 90_000)), 1_000_000_000);
        assert_eq!(ns(48_000, Rational::new(1, 48_000)), 1_000_000_000);
        assert_eq!(ns(-90, Rational::new(1, 90_000)), -1_000_000);
        assert_eq!(ns(1, Rational::new(1, 0)), 0);
    }

    /// A block is heard as far from the latest frame as its timestamp is
    /// from the frame's, and only by a frame of its own connection.
    #[test]
    fn audio_is_timed_by_the_latest_frame_of_its_connection() {
        let mut sounds = Sounds::default();
        assert_eq!(sounds.at(1, 0), Timing::Unknown);
        sounds.clock(1, 5_000_000_000, 90_000_000_000);
        assert_eq!(sounds.at(1, 5_021_333_333), Timing::At(90_021_333_333));
        assert_eq!(sounds.at(1, 4_900_000_000), Timing::At(89_900_000_000));
        // The stream opened again: its new audio waits for its own frames,
        // and the old connection's is stale.
        assert_eq!(sounds.at(2, 0), Timing::Unknown);
        sounds.clock(2, 0, 95_000_000_000);
        assert_eq!(sounds.at(1, 5_000_000_000), Timing::Stale);
        assert_eq!(sounds.at(2, 40_000_000), Timing::At(95_040_000_000));
    }

    /// Blocks go out from now to a second ahead; a block whose time has
    /// passed goes, and one further ahead waits.
    #[test]
    fn blocks_go_out_from_now_and_late_ones_go() {
        let mut sounds = Sounds::default();
        sounds.clock(1, 0, 0);
        for pts_ns in [0, 100_000_000, 200_000_000, 1_150_000_000] {
            sounds.put(1, heard(pts_ns));
        }
        assert_eq!(times(&sounds.take(100_000_000)), [100_000_000, 200_000_000]);
        assert_eq!((sounds.timed, sounds.late), (4, 1));
        // A block HAND_AHEAD_NS ahead, to the nanosecond, waits.
        assert!(sounds.take(150_000_000).is_empty());
        assert_eq!(times(&sounds.take(150_000_001)), [1_150_000_000]);
    }

    /// Where the video's turns move, the audio moves with them: what's timed,
    /// and what's timed by the same frame from then on.
    #[test]
    fn audio_moves_with_the_videos_turns() {
        let mut sounds = Sounds::default();
        sounds.shift(1_000);
        assert_eq!(sounds.at(1, 0), Timing::Unknown);
        sounds.clock(1, 0, 0);
        sounds.put(1, heard(100_000_000));
        sounds.shift(66_666_667);
        assert_eq!(sounds.at(1, 200_000_000), Timing::At(266_666_667));
        sounds.shift(-33_333_334);
        assert_eq!(times(&sounds.take(0)), [133_333_333]);
    }

    /// A block decoded without a time goes, and so do the oldest past the
    /// limit.
    #[test]
    fn blocks_without_a_time_and_those_past_the_limit_go() {
        let mut sounds = Sounds::default();
        sounds.put(1, heard(0));
        assert_eq!((sounds.timed, sounds.late), (0, 1));
        sounds.clock(1, 0, 0);
        let past = i64::try_from(SOUNDS_MAX).unwrap() + 3;
        for k in 0..past {
            sounds.put(1, heard(k));
        }
        assert_eq!(sounds.late, 1 + 3);
        assert_eq!(sounds.take(0).first().map(Sound::at_ptp_ns), Some(3));
    }
}
