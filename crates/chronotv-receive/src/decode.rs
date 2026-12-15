// SPDX-License-Identifier: AGPL-3.0-or-later

//! Decoding: a packet in, and out of it the frames that are still to be
//! shown, each with its stamp, if it has one, as OBS's asynchronous video
//! takes them.
//!
//! It decodes as OBS's own media pipeline does, the Media Source's
//! (`decode.c` and `media.c` in `shared/media-playback/media-playback/`, OBS
//! 33.0.0): on the GPU, where the stream's codec has a decoder there on a
//! device FFmpeg can open, tried in OBS's order ([`DEVICES`]), with each frame
//! copied back to memory; otherwise in software, on as many threads as FFmpeg
//! chooses. A frame keeps its own pixel format where OBS takes it, and is
//! converted to the nearest one OBS does where it doesn't ([`nearest`]); its
//! colors are described as OBS's pipeline describes them ([`Color`]), and
//! libobs converts it to RGB on the GPU.
//!
//! The pipeline also takes the peak brightness of HDR video from the stream's
//! parameters, which come from its container (`get_max_luminance` in
//! `decode.c`). MPEG-TS, which SRT carries, has none, so OBS's Media Source
//! leaves it unknown for such a stream, as this does for every stream.

use chronotv_core::bitstream::{Stamp, st0604_stamp};
use ffmpeg_next as ffmpeg;
use ffmpeg_next::codec::{Id, Parameters};
use ffmpeg_next::ffi::{
    AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX, AVBufferRef, AVCodec, AVColorPrimaries, AVColorRange, AVColorSpace,
    AVColorTransferCharacteristic, AVFrameSideDataType, AVHWDeviceType, AVPixelFormat, SWS_CS_BT2020, SWS_CS_FCC,
    SWS_CS_ITU624, SWS_CS_ITU709, SWS_CS_SMPTE170M, SWS_CS_SMPTE240M, av_frame_copy_props, av_frame_move_ref,
    av_hwdevice_ctx_create, av_hwdevice_get_type_name, av_hwframe_transfer_data, avcodec_descriptor_get,
    avcodec_get_hw_config, sws_getCoefficients, sws_setColorspaceDetails,
};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::software::scaling;
use ffmpeg_next::{Packet, color, frame};

/// The devices that decoding on the GPU is tried on, in OBS's order
/// (`hw_priority` in `decode.c`). The first that the stream's decoder can
/// decode on from a device alone, and that FFmpeg can open on this computer,
/// is taken: on Windows, CUDA where there's an NVIDIA GPU, else Direct3D 11.
const DEVICES: [AVHWDeviceType; 7] = [
    AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA,
    AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA,
    AVHWDeviceType::AV_HWDEVICE_TYPE_DXVA2,
    AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
    AVHWDeviceType::AV_HWDEVICE_TYPE_VDPAU,
    AVHWDeviceType::AV_HWDEVICE_TYPE_QSV,
    AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX,
];

/// How a picture's pixels lie in memory: the formats of OBS's asynchronous
/// video (`enum video_format`, `libobs/media-io/video-io.h`) that OBS's media
/// pipeline gives FFmpeg's frames as (`convert_pixel_format` in `media.c`),
/// each named as OBS names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    I420,
    Yuy2,
    I422,
    I210,
    I444,
    I412,
    Uyvy,
    Yvyu,
    Nv12,
    Rgba,
    Bgra,
    I40a,
    I010,
    I42a,
    Yuva,
    Ya2l,
    Bgrx,
    P010,
}

impl Layout {
    /// The layout of a pixel format that OBS takes as it is.
    pub const fn of(format: AVPixelFormat) -> Option<Self> {
        use AVPixelFormat as F;

        Some(match format {
            F::AV_PIX_FMT_YUV420P => Self::I420,
            F::AV_PIX_FMT_YUYV422 => Self::Yuy2,
            F::AV_PIX_FMT_YUV422P => Self::I422,
            F::AV_PIX_FMT_YUV422P10LE => Self::I210,
            F::AV_PIX_FMT_YUV444P => Self::I444,
            F::AV_PIX_FMT_YUV444P12LE => Self::I412,
            F::AV_PIX_FMT_UYVY422 => Self::Uyvy,
            F::AV_PIX_FMT_YVYU422 => Self::Yvyu,
            F::AV_PIX_FMT_NV12 => Self::Nv12,
            F::AV_PIX_FMT_RGBA => Self::Rgba,
            F::AV_PIX_FMT_BGRA => Self::Bgra,
            F::AV_PIX_FMT_YUVA420P => Self::I40a,
            F::AV_PIX_FMT_YUV420P10LE => Self::I010,
            F::AV_PIX_FMT_YUVA422P => Self::I42a,
            F::AV_PIX_FMT_YUVA444P => Self::Yuva,
            F::AV_PIX_FMT_YUVA444P12LE => Self::Ya2l,
            F::AV_PIX_FMT_BGR0 => Self::Bgrx,
            F::AV_PIX_FMT_P010LE => Self::P010,
            _ => return None,
        })
    }
}

/// The format OBS's media pipeline converts a pixel format to, one that OBS
/// takes ([`Layout::of`]), as `closest_format` in `closest-format.h` does:
/// the same chroma at as many bits as OBS has for it, and BGRA for the rest.
pub const fn nearest(format: AVPixelFormat) -> AVPixelFormat {
    use AVPixelFormat as F;

    match format {
        F::AV_PIX_FMT_YUYV422 => F::AV_PIX_FMT_YUYV422,
        F::AV_PIX_FMT_YUV444P12LE => F::AV_PIX_FMT_YUV444P12LE,
        F::AV_PIX_FMT_YUV444P
        | F::AV_PIX_FMT_YUV444P16LE
        | F::AV_PIX_FMT_YUV444P16BE
        | F::AV_PIX_FMT_YUV444P9BE
        | F::AV_PIX_FMT_YUV444P9LE
        | F::AV_PIX_FMT_YUV444P10BE
        | F::AV_PIX_FMT_YUV444P10LE
        | F::AV_PIX_FMT_YUV444P12BE
        | F::AV_PIX_FMT_YUV444P14BE
        | F::AV_PIX_FMT_YUV444P14LE => F::AV_PIX_FMT_YUV444P,
        F::AV_PIX_FMT_YUV422P
        | F::AV_PIX_FMT_YUVJ422P
        | F::AV_PIX_FMT_YUV422P16LE
        | F::AV_PIX_FMT_YUV422P16BE
        | F::AV_PIX_FMT_YUV422P10BE
        | F::AV_PIX_FMT_YUV422P9BE
        | F::AV_PIX_FMT_YUV422P9LE
        | F::AV_PIX_FMT_YUV422P12BE
        | F::AV_PIX_FMT_YUV422P12LE
        | F::AV_PIX_FMT_YUV422P14BE
        | F::AV_PIX_FMT_YUV422P14LE => F::AV_PIX_FMT_YUV422P,
        F::AV_PIX_FMT_YUV422P10LE => F::AV_PIX_FMT_YUV422P10LE,
        F::AV_PIX_FMT_UYVY422 => F::AV_PIX_FMT_UYVY422,
        F::AV_PIX_FMT_YVYU422 => F::AV_PIX_FMT_YVYU422,
        F::AV_PIX_FMT_NV12 | F::AV_PIX_FMT_NV21 => F::AV_PIX_FMT_NV12,
        F::AV_PIX_FMT_YUV420P
        | F::AV_PIX_FMT_YUV410P
        | F::AV_PIX_FMT_YUV411P
        | F::AV_PIX_FMT_YUVJ420P
        | F::AV_PIX_FMT_UYYVYY411 => F::AV_PIX_FMT_YUV420P,
        F::AV_PIX_FMT_YUV420P16LE
        | F::AV_PIX_FMT_YUV420P16BE
        | F::AV_PIX_FMT_YUV420P9BE
        | F::AV_PIX_FMT_YUV420P9LE
        | F::AV_PIX_FMT_YUV420P10BE
        | F::AV_PIX_FMT_YUV420P10LE
        | F::AV_PIX_FMT_YUV420P12BE
        | F::AV_PIX_FMT_YUV420P12LE
        | F::AV_PIX_FMT_YUV420P14BE
        | F::AV_PIX_FMT_YUV420P14LE => F::AV_PIX_FMT_YUV420P10LE,
        F::AV_PIX_FMT_YUVA420P => F::AV_PIX_FMT_YUVA420P,
        F::AV_PIX_FMT_YUVA422P => F::AV_PIX_FMT_YUVA422P,
        F::AV_PIX_FMT_YUVA444P
        | F::AV_PIX_FMT_YUVA444P9BE
        | F::AV_PIX_FMT_YUVA444P9LE
        | F::AV_PIX_FMT_YUVA444P10BE
        | F::AV_PIX_FMT_YUVA444P10LE
        | F::AV_PIX_FMT_YUVA444P16BE
        | F::AV_PIX_FMT_YUVA444P16LE
        | F::AV_PIX_FMT_YUVA444P12BE => F::AV_PIX_FMT_YUVA444P,
        F::AV_PIX_FMT_YUVA444P12LE => F::AV_PIX_FMT_YUVA444P12LE,
        F::AV_PIX_FMT_P010LE => F::AV_PIX_FMT_P010LE,
        F::AV_PIX_FMT_RGBA | F::AV_PIX_FMT_BGRA | F::AV_PIX_FMT_BGR0 => format,
        _ => F::AV_PIX_FMT_BGRA,
    }
}

/// Which matrix and primaries a picture's colors are in, as OBS names them
/// (`enum video_colorspace`, `libobs/media-io/video-io.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    /// Whatever OBS takes by default.
    Default,
    Bt601,
    Bt709,
    Srgb,
    Bt2100Pq,
    Bt2100Hlg,
}

/// A picture's transfer function, as OBS names it (`enum video_trc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Default,
    Srgb,
    Pq,
    Hlg,
}

/// How OBS is to read a picture's colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub space: Space,
    /// Whether its YUV uses every code value, where limited range is the
    /// default.
    pub full_range: bool,
    pub transfer: Transfer,
}

impl Color {
    /// What OBS's media pipeline makes of a frame's colors: its
    /// `convert_color_space`, `convert_color_range` and the transfer that
    /// `mp_media_next_video` in `media.c` gives a frame.
    pub const fn of(
        space: AVColorSpace,
        range: AVColorRange,
        transfer: AVColorTransferCharacteristic,
        primaries: AVColorPrimaries,
    ) -> Self {
        use AVColorSpace as S;
        use AVColorTransferCharacteristic as T;

        let hlg = matches!(transfer, T::AVCOL_TRC_ARIB_STD_B67);
        let bt2100 = if hlg { Space::Bt2100Hlg } else { Space::Bt2100Pq };
        let space = match space {
            S::AVCOL_SPC_BT709 if matches!(transfer, T::AVCOL_TRC_IEC61966_2_1) => Space::Srgb,
            S::AVCOL_SPC_BT709 => Space::Bt709,
            S::AVCOL_SPC_FCC | S::AVCOL_SPC_BT470BG | S::AVCOL_SPC_SMPTE170M | S::AVCOL_SPC_SMPTE240M => Space::Bt601,
            S::AVCOL_SPC_BT2020_NCL => bt2100,
            _ if matches!(primaries, AVColorPrimaries::AVCOL_PRI_BT2020) => bt2100,
            _ => Space::Default,
        };
        let transfer = match transfer {
            T::AVCOL_TRC_BT709
            | T::AVCOL_TRC_GAMMA22
            | T::AVCOL_TRC_GAMMA28
            | T::AVCOL_TRC_SMPTE170M
            | T::AVCOL_TRC_SMPTE240M
            | T::AVCOL_TRC_IEC61966_2_1 => Transfer::Srgb,
            T::AVCOL_TRC_SMPTE2084 => Transfer::Pq,
            T::AVCOL_TRC_ARIB_STD_B67 => Transfer::Hlg,
            _ => Transfer::Default,
        };

        Self { space, full_range: matches!(range, AVColorRange::AVCOL_RANGE_JPEG), transfer }
    }

    /// A decoded frame's.
    fn of_frame(frame: &frame::Video) -> Self {
        Self::of(
            frame.color_space().into(),
            frame.color_range().into(),
            frame.color_transfer_characteristic().into(),
            frame.color_primaries().into(),
        )
    }
}

/// A decoded frame of a stream, in a layout OBS takes, with the stamp it came
/// with, if any, and the frame of the grid it belongs to.
pub struct Picture {
    index: i64,
    stamp: Option<Stamp>,
    frame: frame::Video,
    layout: Layout,
    color: Color,
}

impl Picture {
    /// The frame of the grid it belongs to, or, without a stamp, the one its
    /// timestamp gave it (`Shelf::place`).
    pub const fn index(&self) -> i64 {
        self.index
    }

    pub const fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }

    pub fn width(&self) -> u32 {
        self.frame.width()
    }

    pub fn height(&self) -> u32 {
        self.frame.height()
    }

    pub const fn layout(&self) -> Layout {
        self.layout
    }

    pub const fn color(&self) -> Color {
        self.color
    }

    /// Its planes, as many as its layout has: each its rows from the top, and
    /// the bytes from one row's start to the next's, which FFmpeg pads.
    pub fn planes(&self) -> impl Iterator<Item = (&[u8], usize)> {
        (0..self.frame.planes()).map(|plane| (self.frame.data(plane), self.frame.stride(plane)))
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

/// Whether ChronoTV stamps a codec: only H.264 and HEVC (AGENTS.md,
/// "Scope").
pub const fn stamped(id: Id) -> bool {
    matches!(id, Id::H264 | Id::HEVC)
}

/// A codec's name, as a person calls it: H.264 and HEVC as ChronoTV's own
/// texts name them, and any other by FFmpeg's description, as `ffprobe`
/// gives it, or its short name where it has none.
pub fn spoken(id: Id) -> &'static str {
    match id {
        Id::H264 => "H.264",
        Id::HEVC => "HEVC",
        other => {
            // SAFETY: FFmpeg's codec descriptors are static, and so are the
            // terminated names in them.
            unsafe { avcodec_descriptor_get(other.into()).as_ref() }
                .filter(|descriptor| !descriptor.long_name.is_null())
                // SAFETY: as above.
                .and_then(|descriptor| unsafe { std::ffi::CStr::from_ptr(descriptor.long_name) }.to_str().ok())
                .unwrap_or_else(|| other.name())
        }
    }
}

/// FFmpeg's result, as an error where it's one.
fn check(result: i32) -> Result<(), ffmpeg::Error> {
    if result < 0 { Err(ffmpeg::Error::from(result)) } else { Ok(()) }
}

/// A device the decoder decodes on: its type, and the pixel format of the
/// frames it leaves there.
#[derive(Clone, Copy)]
struct Device {
    kind: AVHWDeviceType,
    format: AVPixelFormat,
}

/// The pixel format of a decoder's frames on a type of device, where it can
/// decode there from a device alone (`has_hw_type` in `decode.c`).
///
/// # Safety
///
/// `codec` must be one of FFmpeg's decoders.
unsafe fn on_device(codec: *const AVCodec, kind: AVHWDeviceType) -> Option<AVPixelFormat> {
    (0..)
        .map_while(|index| {
            // SAFETY: FFmpeg returns its own static configurations, and null
            // past the last.
            unsafe { avcodec_get_hw_config(codec, index).as_ref() }
        })
        .find(|config| {
            config.methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0 && config.device_type == kind
        })
        .map(|config| config.pix_fmt)
}

/// Opens the first of [`DEVICES`] that the decoder can decode on, and gives
/// the context a reference to it (`init_hw_decoder` in `decode.c`).
///
/// # Safety
///
/// `codec` must be one of FFmpeg's decoders, and `context` a codec context
/// for it that isn't open yet.
unsafe fn open_device(codec: *const AVCodec, context: &mut ffmpeg::codec::Context) -> Option<Device> {
    DEVICES.into_iter().find_map(|kind| {
        // SAFETY: as this function's.
        let format = unsafe { on_device(codec, kind) }?;
        let mut device: *mut AVBufferRef = std::ptr::null_mut();
        // SAFETY: FFmpeg makes the device, and gives its only reference to
        // the context, which unreferences it as it's freed.
        unsafe {
            if av_hwdevice_ctx_create(&raw mut device, kind, std::ptr::null(), std::ptr::null_mut(), 0) < 0 {
                return None;
            }
            (*context.as_mut_ptr()).hw_device_ctx = device;
        }
        Some(Device { kind, format })
    })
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

/// A stream's video decoder.
pub struct Decoder {
    codec: ffmpeg::decoder::Video,
    /// The stream's codec, as a person calls it.
    codec_name: &'static str,
    /// Whether it was asked to decode on the GPU.
    hardware: bool,
    /// The device it decodes on, where it opened one.
    device: Option<Device>,
    /// Whether the decoder gave a frame out in software although it has a
    /// device: FFmpeg falls back to software for a stream that the GPU
    /// can't decode, such as one of a profile it lacks.
    fell_back: bool,
    /// Until the stream's first keyframe, there's nothing to decode from.
    keyed: bool,
    /// Converts frames of a format OBS doesn't take to the nearest one it
    /// does.
    scaler: Option<(Shape, scaling::Context)>,
}

impl Decoder {
    /// A decoder for a stream's video, by its parameters: on the GPU where
    /// `hardware` asks for it and it can, as OBS's Media Source's "Use
    /// hardware decoding when available", else in software.
    pub fn new(parameters: Parameters, hardware: bool) -> Result<Self, ffmpeg::Error> {
        let mut context = ffmpeg::codec::Context::from_parameters(parameters)?;
        let codec = ffmpeg::decoder::find(context.id()).ok_or(ffmpeg::Error::DecoderNotFound)?;
        // SAFETY: the codec is FFmpeg's decoder for the context's codec, and
        // the context isn't open yet.
        let device = if hardware { unsafe { open_device(codec.as_ptr(), &mut context) } } else { None };
        // FFmpeg chooses how many threads, as OBS has it do for all but a
        // few codecs that have trouble with them (`mp_open_codec`).
        if !matches!(context.id(), Id::PNG | Id::TIFF | Id::JPEG2000 | Id::MPEG4 | Id::WEBP) {
            // SAFETY: the context isn't open yet, and FFmpeg reads this as
            // it opens.
            unsafe { (*context.as_mut_ptr()).thread_count = 0 };
        }
        let codec_name = spoken(context.id());
        let codec = context.decoder().open_as(codec)?.video()?;
        Ok(Self { codec, codec_name, hardware, device, fell_back: false, keyed: false, scaler: None })
    }

    /// The stream's codec, as a person calls it, where the decoder was asked
    /// to decode on the GPU and decodes in software: it could open no device
    /// for the codec, or FFmpeg fell back to software for the stream. That's
    /// known from the start for the first, and once the first frame is out
    /// for the second.
    pub fn refused_hardware(&self) -> Option<&'static str> {
        (self.hardware && (self.device.is_none() || self.fell_back)).then_some(self.codec_name)
    }

    /// Where it decodes, for its user's log: the GPU's device type, as FFmpeg
    /// names it, or software.
    pub fn place(&self) -> String {
        self.device.filter(|_| !self.fell_back).map_or_else(
            || "software".to_owned(),
            |device| {
                // SAFETY: FFmpeg's name for a type it opened a device of, a
                // static terminated string.
                let name = unsafe { av_hwdevice_get_type_name(device.kind) };
                if name.is_null() {
                    "the GPU".to_owned()
                } else {
                    // SAFETY: as above.
                    unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy().into_owned()
                }
            },
        )
    }

    /// Decodes a packet. Each frame that comes of it goes to `place` as its
    /// stamp, or `None` without one, its timestamp in the stream's time base,
    /// where it has one, and its width and height, and `place` says which
    /// frame of the grid it's for, if it's wanted at all; a wanted one is made
    /// into a [`Picture`], and goes to `put`.
    pub fn feed(
        &mut self,
        packet: &Packet,
        mut place: impl FnMut(Option<&Stamp>, Option<i64>, (u32, u32)) -> Option<i64>,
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
        mut place: impl FnMut(Option<&Stamp>, Option<i64>, (u32, u32)) -> Option<i64>,
        mut put: impl FnMut(Picture),
    ) -> Result<(), ffmpeg::Error> {
        self.codec.send_eof()?;
        self.receive(&mut place, &mut put)
    }

    fn receive(
        &mut self,
        place: &mut impl FnMut(Option<&Stamp>, Option<i64>, (u32, u32)) -> Option<i64>,
        put: &mut impl FnMut(Picture),
    ) -> Result<(), ffmpeg::Error> {
        let mut decoded = frame::Video::empty();
        while self.codec.receive_frame(&mut decoded).is_ok() {
            if self.device.is_some_and(|device| AVPixelFormat::from(decoded.format()) != device.format) {
                self.fell_back = true;
            }
            let stamp = stamp(&decoded);
            let timestamp = decoded.timestamp().or(decoded.pts());
            let size = (decoded.width(), decoded.height());
            if let Some(index) = place(stamp.as_ref(), timestamp, size) {
                put(self.picture(index, stamp, &mut decoded)?);
            }
        }
        Ok(())
    }

    /// A decoded frame, which this takes, as a picture: copied from the GPU
    /// where it's there (`mp_decode_frame` in `decode.c`), and converted to
    /// the nearest format OBS takes where OBS doesn't take its own.
    fn picture(
        &mut self,
        index: i64,
        stamp: Option<Stamp>,
        decoded: &mut frame::Video,
    ) -> Result<Picture, ffmpeg::Error> {
        let mut frame = frame::Video::empty();
        let on_device = self.device.is_some_and(|device| AVPixelFormat::from(decoded.format()) == device.format);
        // FFmpeg gives out a frame it decoded in software as any other, in
        // memory, even with a device.
        // SAFETY: both frames are valid. A frame on the device is copied to
        // memory, with its properties, its side data among them; any other
        // is moved, leaving the decoded frame empty for the next.
        unsafe {
            if on_device {
                check(av_hwframe_transfer_data(frame.as_mut_ptr(), decoded.as_ptr(), 0))?;
                check(av_frame_copy_props(frame.as_mut_ptr(), decoded.as_ptr()))?;
            } else {
                av_frame_move_ref(frame.as_mut_ptr(), decoded.as_mut_ptr());
            }
        }
        let color = Color::of_frame(&frame);
        let format = AVPixelFormat::from(frame.format());
        let (frame, layout) = match Layout::of(format) {
            Some(layout) => (frame, layout),
            None => {
                let to = nearest(format);
                (self.scale(&frame, to)?, Layout::of(to).ok_or(ffmpeg::Error::InvalidData)?)
            }
        };
        // A row stride FFmpeg gives as negative runs the rows bottom up,
        // which no decoder, copy or scaler here does.
        // SAFETY: the frame is valid.
        if (0..frame.planes()).any(|plane| unsafe { (*frame.as_ptr()).linesize[plane] } < 0) {
            return Err(ffmpeg::Error::InvalidData);
        }
        Ok(Picture { index, stamp, frame, layout, color })
    }

    /// A frame converted to another format, at its own size and in its own
    /// colors, as OBS's pipeline converts one (`mp_media_init_scaling` in
    /// `media.c`).
    fn scale(&mut self, frame: &frame::Video, to: AVPixelFormat) -> Result<frame::Video, ffmpeg::Error> {
        let shape = Shape {
            format: frame.format(),
            width: frame.width(),
            height: frame.height(),
            space: frame.color_space(),
            range: frame.color_range(),
        };
        let scaler = match &mut self.scaler {
            Some((made_for, scaler)) if *made_for == shape => scaler,
            scaler => &mut scaler.insert((shape, scaler_for(shape, to)?)).1,
        };
        let mut scaled = frame::Video::empty();
        scaler.run(frame, &mut scaled)?;
        Ok(scaled)
    }
}

/// swscale's name for a frame's matrix (`get_sws_colorspace` in `media.c`).
const fn sws_space(space: color::Space) -> i32 {
    match space {
        color::Space::FCC => SWS_CS_FCC,
        color::Space::BT470BG => SWS_CS_ITU624,
        color::Space::SMPTE170M => SWS_CS_SMPTE170M,
        color::Space::SMPTE240M => SWS_CS_SMPTE240M,
        color::Space::BT2020NCL => SWS_CS_BT2020,
        _ => SWS_CS_ITU709,
    }
}

/// A scaler that converts frames of a shape to another format, at their own
/// size, keeping their matrix and range.
fn scaler_for(shape: Shape, to: AVPixelFormat) -> Result<scaling::Context, ffmpeg::Error> {
    let mut scaler = scaling::Context::get(
        shape.format,
        shape.width,
        shape.height,
        Pixel::from(to),
        shape.width,
        shape.height,
        scaling::Flags::POINT,
    )?;
    let range = i32::from(shape.range == color::Range::JPEG);
    // SAFETY: the scaler is valid, and the coefficients are swscale's own
    // tables, which it copies. The last three are brightness, contrast and
    // saturation, unchanged, in 16.16 fixed point.
    unsafe {
        let coefficients = sws_getCoefficients(sws_space(shape.space));
        sws_setColorspaceDetails(scaler.as_mut_ptr(), coefficients, range, coefficients, range, 0, 1 << 16, 1 << 16);
    }
    Ok(scaler)
}

#[cfg(test)]
mod tests {
    use super::*;
    use AVColorPrimaries as P;
    use AVColorRange as R;
    use AVColorSpace as S;
    use AVColorTransferCharacteristic as T;
    use AVPixelFormat as F;

    #[test]
    fn what_decoders_give_is_taken_as_it_is() {
        // H.264 and HEVC at 8 bits, in software and from the GPU, and at 10.
        assert_eq!(Layout::of(F::AV_PIX_FMT_YUV420P), Some(Layout::I420));
        assert_eq!(Layout::of(F::AV_PIX_FMT_NV12), Some(Layout::Nv12));
        assert_eq!(Layout::of(F::AV_PIX_FMT_YUV420P10LE), Some(Layout::I010));
        assert_eq!(Layout::of(F::AV_PIX_FMT_P010LE), Some(Layout::P010));
        assert_eq!(Layout::of(F::AV_PIX_FMT_YUV444P12LE), Some(Layout::I412));
    }

    #[test]
    fn the_rest_goes_to_the_nearest_that_obs_takes() {
        assert_eq!(Layout::of(F::AV_PIX_FMT_NV21), None);
        assert_eq!(nearest(F::AV_PIX_FMT_NV21), F::AV_PIX_FMT_NV12);
        assert_eq!(nearest(F::AV_PIX_FMT_YUVJ420P), F::AV_PIX_FMT_YUV420P);
        assert_eq!(nearest(F::AV_PIX_FMT_YUV420P12LE), F::AV_PIX_FMT_YUV420P10LE);
        assert_eq!(nearest(F::AV_PIX_FMT_YUV444P10LE), F::AV_PIX_FMT_YUV444P);
        assert_eq!(nearest(F::AV_PIX_FMT_GBRP), F::AV_PIX_FMT_BGRA);
        // Whatever it converts to, OBS takes.
        for format in [F::AV_PIX_FMT_NV21, F::AV_PIX_FMT_YUV422P14BE, F::AV_PIX_FMT_YUVA444P16LE, F::AV_PIX_FMT_GBRP] {
            assert!(Layout::of(nearest(format)).is_some(), "{format:?}");
        }
    }

    #[test]
    fn codecs_are_named_as_people_name_them() {
        assert_eq!(spoken(Id::H264), "H.264");
        assert_eq!(spoken(Id::HEVC), "HEVC");
        assert_eq!(spoken(Id::AV1), "Alliance for Open Media AV1");
        assert!(stamped(Id::H264) && stamped(Id::HEVC) && !stamped(Id::AV1) && !stamped(Id::VP9));
    }

    #[test]
    fn colors_are_read_as_obs_reads_them() {
        let unspecified = (T::AVCOL_TRC_UNSPECIFIED, P::AVCOL_PRI_UNSPECIFIED);
        let sdr = Color::of(S::AVCOL_SPC_BT709, R::AVCOL_RANGE_MPEG, T::AVCOL_TRC_BT709, P::AVCOL_PRI_BT709);
        assert_eq!(sdr, Color { space: Space::Bt709, full_range: false, transfer: Transfer::Srgb });
        assert_eq!(
            Color::of(S::AVCOL_SPC_BT709, R::AVCOL_RANGE_JPEG, T::AVCOL_TRC_IEC61966_2_1, P::AVCOL_PRI_BT709).space,
            Space::Srgb
        );
        assert_eq!(
            Color::of(S::AVCOL_SPC_SMPTE170M, R::AVCOL_RANGE_MPEG, unspecified.0, unspecified.1).space,
            Space::Bt601
        );
        let pq = Color::of(S::AVCOL_SPC_BT2020_NCL, R::AVCOL_RANGE_MPEG, T::AVCOL_TRC_SMPTE2084, P::AVCOL_PRI_BT2020);
        assert_eq!(pq, Color { space: Space::Bt2100Pq, full_range: false, transfer: Transfer::Pq });
        let hlg =
            Color::of(S::AVCOL_SPC_BT2020_NCL, R::AVCOL_RANGE_MPEG, T::AVCOL_TRC_ARIB_STD_B67, P::AVCOL_PRI_BT2020);
        assert_eq!(hlg, Color { space: Space::Bt2100Hlg, full_range: false, transfer: Transfer::Hlg });
        // Without a matrix, BT.2020 primaries still say BT.2100.
        let primaries =
            Color::of(S::AVCOL_SPC_UNSPECIFIED, R::AVCOL_RANGE_MPEG, T::AVCOL_TRC_SMPTE2084, P::AVCOL_PRI_BT2020);
        assert_eq!(primaries.space, Space::Bt2100Pq);
        let unknown = Color::of(S::AVCOL_SPC_UNSPECIFIED, R::AVCOL_RANGE_UNSPECIFIED, unspecified.0, unspecified.1);
        assert_eq!(unknown, Color { space: Space::Default, full_range: false, transfer: Transfer::Default });
    }
}
