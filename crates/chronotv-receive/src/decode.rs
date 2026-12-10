// SPDX-License-Identifier: AGPL-3.0-or-later

//! Decoding: a packet in, and out of it the frames that are still to be
//! shown, each with its stamp, as BGRA.

use chronotv_core::bitstream::{Stamp, st0604_stamp};
use ffmpeg_next as ffmpeg;
use ffmpeg_next::codec::Parameters;
use ffmpeg_next::ffi::{
    AVFrameSideDataType, SWS_CS_DEFAULT, SWS_CS_ITU601, SWS_CS_ITU709, sws_getCoefficients, sws_setColorspaceDetails,
};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::software::scaling;
use ffmpeg_next::{Packet, color, frame};

/// A decoded frame of a stream, as BGRA, with the stamp it came with and the
/// frame of the grid it belongs to.
pub struct Picture {
    index: i64,
    stamp: Stamp,
    bgra: frame::Video,
}

impl Picture {
    /// The frame of the grid it belongs to.
    pub const fn index(&self) -> i64 {
        self.index
    }

    pub const fn stamp(&self) -> Stamp {
        self.stamp
    }

    pub fn width(&self) -> u32 {
        self.bgra.width()
    }

    pub fn height(&self) -> u32 {
        self.bgra.height()
    }

    /// The bytes from one row's start to the next's, which FFmpeg pads past
    /// the row's own four a pixel.
    pub fn stride(&self) -> usize {
        self.bgra.stride(0)
    }

    /// The rows, top first, each [`stride`](Self::stride) bytes.
    pub fn data(&self) -> &[u8] {
        self.bgra.data(0)
    }
}

/// The ST 0604 stamp among a decoded frame's `user_data_unregistered`
/// messages. An encoder's own, as x264 writes on a stream's first frame,
/// comes before the plugin's (AGENTS.md, "Where the SEI goes"), and
/// `ffmpeg-next`'s `Frame::side_data()` returns only the first of a kind, so
/// this reads FFmpeg's list itself.
fn stamp(frame: &frame::Video) -> Option<Stamp> {
    // SAFETY: the frame holds a valid `AVFrame`, whose `side_data` points at
    // `nb_side_data` pointers to side data, each with `size` bytes at `data`
    // (`libavutil/frame.h`), which nothing changes while the frame is
    // borrowed.
    unsafe {
        let raw = &*frame.as_ptr();
        if raw.side_data.is_null() {
            return None;
        }
        std::slice::from_raw_parts(raw.side_data, usize::try_from(raw.nb_side_data).ok()?).iter().find_map(|&side| {
            let side = side.as_ref()?;
            if side.type_ != AVFrameSideDataType::AV_FRAME_DATA_SEI_UNREGISTERED || side.data.is_null() {
                return None;
            }
            st0604_stamp(std::slice::from_raw_parts(side.data, side.size))
        })
    }
}

/// What a scaler was made for.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    format: Pixel,
    width: u32,
    height: u32,
    space: color::Space,
    range: color::Range,
}
/// A stream's video decoder, and the scaler that makes its frames BGRA.
pub struct Decoder {
    codec: ffmpeg::decoder::Video,
    /// Until the stream's first keyframe, there's nothing to decode from.
    keyed: bool,
    scaler: Option<(Shape, scaling::Context)>,
}

impl Decoder {
    /// A decoder for a stream's video, by its parameters. It decodes on one
    /// thread, and in software: this is an experiment.
    pub fn new(parameters: Parameters) -> Result<Self, ffmpeg::Error> {
        let codec = ffmpeg::codec::Context::from_parameters(parameters)?.decoder().video()?;
        Ok(Self { codec, keyed: false, scaler: None })
    }

    /// Decodes a packet. Each frame that comes of it goes to `place` as its
    /// stamp, or `None` without one, and its width and height, and `place`
    /// says which frame of the grid it's for, if it's wanted at all; a wanted
    /// one is converted, and goes to `put`.
    pub fn feed(
        &mut self,
        packet: &Packet,
        mut place: impl FnMut(Option<&Stamp>, (u32, u32)) -> Option<i64>,
        mut put: impl FnMut(Picture),
    ) -> Result<(), ffmpeg::Error> {
        if !self.keyed && !packet.is_key() {
            return Ok(());
        }
        self.keyed = true;
        self.codec.send_packet(packet)?;
        self.receive(&mut place, &mut put)
    }

    /// Has the decoder give out the frames it still holds, at a stream's end.
    pub fn finish(
        &mut self,
        mut place: impl FnMut(Option<&Stamp>, (u32, u32)) -> Option<i64>,
        mut put: impl FnMut(Picture),
    ) -> Result<(), ffmpeg::Error> {
        self.codec.send_eof()?;
        self.receive(&mut place, &mut put)
    }

    fn receive(
        &mut self,
        place: &mut impl FnMut(Option<&Stamp>, (u32, u32)) -> Option<i64>,
        put: &mut impl FnMut(Picture),
    ) -> Result<(), ffmpeg::Error> {
        let mut decoded = frame::Video::empty();
        while self.codec.receive_frame(&mut decoded).is_ok() {
            let stamp = stamp(&decoded);
            if let (Some(index), Some(stamp)) = (place(stamp.as_ref(), (decoded.width(), decoded.height())), stamp) {
                put(Picture { index, stamp, bgra: self.bgra(&decoded)? });
            }
        }
        Ok(())
    }
    /// A decoded frame as BGRA, at its own size.
    fn bgra(&mut self, decoded: &frame::Video) -> Result<frame::Video, ffmpeg::Error> {
        let shape = Shape {
            format: decoded.format(),
            width: decoded.width(),
            height: decoded.height(),
            space: decoded.color_space(),
            range: decoded.color_range(),
        };
        let scaler = match &mut self.scaler {
            Some((made_for, scaler)) if *made_for == shape => scaler,
            scaler => &mut scaler.insert((shape, convert(shape)?)).1,
        };
        let mut bgra = frame::Video::empty();
        scaler.run(decoded, &mut bgra)?;
        Ok(bgra)
    }
}

/// A scaler that makes frames of a shape BGRA, at their own size.
fn convert(shape: Shape) -> Result<scaling::Context, ffmpeg::Error> {
    let mut scaler = scaling::Context::get(
        shape.format,
        shape.width,
        shape.height,
        Pixel::BGRA,
        shape.width,
        shape.height,
        scaling::Flags::BILINEAR,
    )?;
    // swscale takes every YUV for BT.601 unless told. OBS encodes BT.709 by
    // default, and a stream says which it is in its VUI, which each frame
    // carries: only BT.601's own two are taken for it.
    let matrix = match shape.space {
        color::Space::BT470BG | color::Space::SMPTE170M => SWS_CS_ITU601,
        _ => SWS_CS_ITU709,
    };
    // SAFETY: the scaler is valid, and the coefficients are swscale's own
    // tables, which it copies. The destination is full-range RGB, whose table
    // isn't read. The last three are brightness, contrast and saturation,
    // unchanged, in 16.16 fixed point.
    unsafe {
        sws_setColorspaceDetails(
            scaler.as_mut_ptr(),
            sws_getCoefficients(matrix),
            i32::from(shape.range == color::Range::JPEG),
            sws_getCoefficients(SWS_CS_DEFAULT),
            1,
            0,
            1 << 16,
            1 << 16,
        );
    }
    Ok(scaler)
}
