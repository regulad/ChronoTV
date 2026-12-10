// SPDX-License-Identifier: AGPL-3.0-or-later

//! The bitstream side of the contract in AGENTS.md ("The bitstream contract"
//! and "Where the SEI goes"): the SEI NAL unit that carries a stamp, and its
//! insertion into an Annex B access unit.
//!
//! Nothing here allocates but [`Stamped::to_vec`] and [`rbsp_to_ebsp`], which
//! the tests and tools use: the plugin stamps on OBS's interleave thread, into
//! a block it allocates itself.

/// The `user_data_unregistered` UUID of ST 0604's Precision Time Stamp, in
/// microseconds, for H.264: the ASCII bytes `MISPmicrosectime`, as GStreamer's
/// `gst-libs/gst/video/video-sei.h` defines it.
pub const UUID_H264: [u8; 16] = *b"MISPmicrosectime";

/// The same for HEVC: `a8687dd4-d759-3758-a5ce-f0338b6545f1`, from the same
/// header.
pub const UUID_HEVC: [u8; 16] =
    [0xa8, 0x68, 0x7d, 0xd4, 0xd7, 0x59, 0x37, 0x58, 0xa5, 0xce, 0xf0, 0x33, 0x8b, 0x65, 0x45, 0xf1];

/// SEI `payloadType` values (H.264 D.1, H.265 D.2.1).
const SEI_USER_DATA_UNREGISTERED: u32 = 5;
const SEI_TIME_CODE: u32 = 136;

/// NAL unit types: H.264 Table 7-1, H.265 Table 7-1.
const H264_NAL_SEI: u8 = 6;
const HEVC_NAL_PREFIX_SEI: u8 = 39;

/// The size of ST 0604's `user_data_payload_byte` array: the status byte and
/// the eight bytes of the time with a `0xFF` after every two.
pub const ST0604_PAYLOAD_SIZE: usize = 12;

/// The `time_code` payload: 43 bits (see [`time_code_payload`]), padded to 6
/// bytes.
const TIME_CODE_PAYLOAD_SIZE: usize = 6;

/// An upper bound on the size of the SEI's RBSP: both messages, each with its
/// two header bytes, and the trailing bits come to 39 bytes.
const RBSP_MAX: usize = 64;

/// An upper bound on the size of the SEI NAL unit, start code included.
pub const SEI_NAL_MAX: usize = 128;

// A four-byte start code, up to two bytes of NAL unit header, and the RBSP
// with as many emulation-prevention bytes as it could ever take: one for every
// two bytes, and a last one.
const _: () = assert!(SEI_NAL_MAX > 4 + 2 + RBSP_MAX * 3 / 2);

/// The codecs a stamp can go into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
}

/// One clock timestamp of H.265's `time_code` SEI message (D.2.27), always
/// written as a full timestamp without a time offset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeCode {
    /// 0-6.
    pub counting_type: u8,
    pub discontinuity: bool,
    pub cnt_dropped: bool,
    /// 0-511.
    pub n_frames: u16,
    /// 0-59.
    pub seconds: u8,
    /// 0-59.
    pub minutes: u8,
    /// 0-23.
    pub hours: u8,
}

/// What one frame is stamped with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// ST 0603's Precision Time Stamp Status.
    pub status: u8,
    /// MISP time, in microseconds.
    pub misp_us: u64,
    /// HEVC only; ignored for H.264.
    pub time_code: Option<TimeCode>,
}

/// A byte buffer of a fixed capacity, which its users never exceed (see
/// [`SEI_NAL_MAX`]'s assertion).
#[derive(Clone, Copy)]
struct Buf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Buf<N> {
    const fn new() -> Self {
        Self { bytes: [0; N], len: 0 }
    }

    fn push(&mut self, byte: u8) {
        self.bytes[self.len] = byte;
        self.len += 1;
    }

    fn extend(&mut self, bytes: &[u8]) {
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// An SEI NAL unit, with its four-byte start code.
#[derive(Clone, Copy)]
pub struct SeiNal(Buf<SEI_NAL_MAX>);

impl std::ops::Deref for SeiNal {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

/// ST 0604's 12-byte payload for a status and a MISP time: the status byte,
/// then the time, 64-bit big-endian, with a `0xFF` after every two bytes but
/// the last two.
pub const fn st0604_payload(status: u8, misp_us: u64) -> [u8; ST0604_PAYLOAD_SIZE] {
    let t = misp_us.to_be_bytes();
    [status, t[0], t[1], 0xff, t[2], t[3], 0xff, t[4], t[5], 0xff, t[6], t[7]]
}

/// The stamp that a `user_data_unregistered` message carries, or `None` if the
/// message isn't ST 0604's. `user_data` is the message's payload without its
/// emulation-prevention bytes, the UUID first: what FFmpeg's decoders attach
/// to a frame as `AV_FRAME_DATA_SEI_UNREGISTERED` (`libavutil/frame.h`).
///
/// It takes either codec's UUID and any payload of 12 bytes or more, and
/// doesn't check the `0xFF` bytes, as GStreamer's
/// `gst_video_sei_user_data_unregistered_parse_precision_time_stamp` doesn't
/// (`gst-libs/gst/video/video-sei.c`).
pub fn st0604_stamp(user_data: &[u8]) -> Option<Stamp> {
    let (uuid, payload) = user_data.split_at_checked(16)?;
    if uuid != UUID_H264 && uuid != UUID_HEVC {
        return None;
    }
    let p = payload.first_chunk::<ST0604_PAYLOAD_SIZE>()?;
    let misp_us = u64::from_be_bytes([p[1], p[2], p[4], p[5], p[7], p[8], p[10], p[11]]);
    Some(Stamp { status: p[0], misp_us, time_code: None })
}

/// Passes an RBSP to `put` with emulation-prevention bytes inserted (H.264
/// 7.4.1, H.265 7.4.2).
fn escape(rbsp: &[u8], mut put: impl FnMut(u8)) {
    let mut zeros = 0;

    for &byte in rbsp {
        if zeros >= 2 && byte <= 0x03 {
            put(0x03);
            zeros = 0;
        }
        put(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }

    // An RBSP that ends in 0x00 gets a final 0x03.
    if zeros > 0 {
        put(0x03);
    }
}

/// An RBSP with emulation-prevention bytes inserted.
pub fn rbsp_to_ebsp(rbsp: &[u8]) -> Vec<u8> {
    let mut ebsp = Vec::with_capacity(rbsp.len() * 3 / 2 + 1);
    escape(rbsp, |byte| ebsp.push(byte));
    ebsp
}

/// Bits written most significant first, up to 64 of them.
#[derive(Default)]
struct Bits {
    value: u64,
    count: u32,
}

impl Bits {
    /// Appends the low `count` bits of `value`.
    fn put(&mut self, value: u32, count: u32) {
        self.value = self.value << count | u64::from(value) & ((1 << count) - 1);
        self.count += count;
    }
}

/// `time_code( payloadSize )`, H.265 D.2.27, with one clock timestamp; the
/// field widths follow FFmpeg's `sei_time_code` in
/// `libavcodec/cbs_h265_syntax_template.c`. It comes to 43 bits, so the
/// message ends with a 1 bit and zero bits up to the byte boundary
/// (`sei_payload`, H.265 D.2.1), as FFmpeg's writer does.
fn time_code_payload(tc: &TimeCode) -> [u8; TIME_CODE_PAYLOAD_SIZE] {
    let mut bits = Bits::default();

    bits.put(1, 2); // num_clock_ts
    bits.put(1, 1); // clock_timestamp_flag
    bits.put(0, 1); // units_field_based_flag
    bits.put(tc.counting_type.into(), 5);
    bits.put(1, 1); // full_timestamp_flag
    bits.put(tc.discontinuity.into(), 1);
    bits.put(tc.cnt_dropped.into(), 1);
    bits.put(tc.n_frames.into(), 9);
    bits.put(tc.seconds.into(), 6);
    bits.put(tc.minutes.into(), 6);
    bits.put(tc.hours.into(), 5);
    bits.put(0, 5); // time_offset_length
    bits.put(1, 1); // bit_equal_to_one; the rest stays zero

    const BITS: u32 = TIME_CODE_PAYLOAD_SIZE as u32 * 8;
    debug_assert!(bits.count <= BITS);
    let bytes = (bits.value << (BITS - bits.count)).to_be_bytes();
    let mut payload = [0; TIME_CODE_PAYLOAD_SIZE];
    payload.copy_from_slice(&bytes[bytes.len() - TIME_CODE_PAYLOAD_SIZE..]);
    payload
}

/// Appends a `payloadType` or `payloadSize`: a run of `0xFF`, each worth 255,
/// and a last byte (H.264 7.3.2.3.1, H.265 7.3.5).
fn put_ff_coded(rbsp: &mut Buf<RBSP_MAX>, mut value: u32) {
    while value >= 255 {
        rbsp.push(0xff);
        value -= 255;
    }
    rbsp.push(value as u8);
}

/// Appends one `sei_message()`: its type, its size, then the payload.
fn put_sei_message(rbsp: &mut Buf<RBSP_MAX>, payload_type: u32, payload: &[u8]) {
    put_ff_coded(rbsp, payload_type);
    put_ff_coded(rbsp, payload.len() as u32);
    rbsp.extend(payload);
}

/// The SEI NAL unit for a stamp.
pub fn sei(codec: Codec, stamp: &Stamp) -> SeiNal {
    let mut user_data = [0; 16 + ST0604_PAYLOAD_SIZE];
    user_data[..16].copy_from_slice(match codec {
        Codec::H264 => &UUID_H264,
        Codec::Hevc => &UUID_HEVC,
    });
    user_data[16..].copy_from_slice(&st0604_payload(stamp.status, stamp.misp_us));

    let mut rbsp = Buf::new();
    put_sei_message(&mut rbsp, SEI_USER_DATA_UNREGISTERED, &user_data);
    if let (Codec::Hevc, Some(tc)) = (codec, &stamp.time_code) {
        put_sei_message(&mut rbsp, SEI_TIME_CODE, &time_code_payload(tc));
    }
    rbsp.push(0x80); // rbsp_trailing_bits: the messages end byte-aligned

    let mut nal = Buf::new();
    nal.extend(&[0x00, 0x00, 0x00, 0x01]);
    match codec {
        // forbidden_zero_bit 0, nal_ref_idc 0, nal_unit_type 6
        Codec::H264 => nal.push(H264_NAL_SEI),
        // forbidden_zero_bit 0, nal_unit_type 39, nuh_layer_id 0,
        // nuh_temporal_id_plus1 1
        Codec::Hevc => nal.extend(&[HEVC_NAL_PREFIX_SEI << 1, 0x01]),
    }
    escape(rbsp.as_slice(), |byte| nal.push(byte));
    SeiNal(nal)
}

/// Whether a NAL unit whose header starts with this byte is a VCL NAL unit.
fn is_vcl(codec: Codec, header: u8) -> bool {
    match codec {
        Codec::H264 => (1..=5).contains(&(header & 0x1f)),
        Codec::Hevc => (header >> 1) & 0x3f <= 31,
    }
}

/// Where the SEI NAL unit goes in an Annex B access unit: at the start code of
/// its first VCL NAL unit, after any AUD, parameter sets and other SEI. `None`
/// if the access unit has no VCL NAL unit.
pub fn sei_offset(codec: Codec, au: &[u8]) -> Option<usize> {
    let mut i = 0;

    while i + 3 < au.len() {
        if au[i..i + 3] != [0, 0, 1] {
            i += 1;
        } else if is_vcl(codec, au[i + 3]) {
            // Include the zero_byte of a four-byte start code.
            return Some(if i > 0 && au[i - 1] == 0 { i - 1 } else { i });
        } else {
            i += 3;
        }
    }
    None
}

/// An access unit with a stamp's SEI NAL unit to go into it.
#[derive(Clone, Copy)]
pub struct Stamped<'a> {
    au: &'a [u8],
    offset: usize,
    sei: SeiNal,
}

impl Stamped<'_> {
    /// The stamped access unit's parts, in order: what comes before the SEI,
    /// the SEI, and what comes after.
    pub fn parts(&self) -> [&[u8]; 3] {
        let (before, after) = self.au.split_at(self.offset);
        [before, &self.sei, after]
    }

    /// The stamped access unit's size.
    pub fn size(&self) -> usize {
        self.au.len() + self.sei.len()
    }

    /// Writes the stamped access unit to `dst`, which must be exactly
    /// [`size`](Self::size) bytes.
    pub fn copy_to(&self, dst: &mut [u8]) {
        assert_eq!(dst.len(), self.size());
        let mut at = 0;
        for part in self.parts() {
            dst[at..at + part.len()].copy_from_slice(part);
            at += part.len();
        }
    }

    /// The stamped access unit.
    pub fn to_vec(&self) -> Vec<u8> {
        self.parts().concat()
    }
}

/// Stamps an Annex B access unit, or returns `None` if it has no VCL NAL
/// unit, and so nothing to stamp.
pub fn stamp_access_unit<'a>(codec: Codec, stamp: &Stamp, au: &'a [u8]) -> Option<Stamped<'a>> {
    let offset = sei_offset(codec, au)?;
    Some(Stamped { au, offset, sei: sei(codec, stamp) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_st0604_payload_has_an_ff_byte_after_every_two_bytes() {
        assert_eq!(
            st0604_payload(0x9f, 0x0123_4567_89ab_cdef),
            [0x9f, 0x01, 0x23, 0xff, 0x45, 0x67, 0xff, 0x89, 0xab, 0xff, 0xcd, 0xef]
        );
    }

    #[test]
    fn a_stamp_reads_back_from_either_codecs_message() {
        let stamp = Stamp { status: 0xdf, misp_us: 0x0123_4567_89ab_cdef, time_code: None };
        for uuid in [UUID_H264, UUID_HEVC] {
            let mut user_data = uuid.to_vec();
            user_data.extend(st0604_payload(stamp.status, stamp.misp_us));
            assert_eq!(st0604_stamp(&user_data), Some(stamp));
            // Too short by a byte, and another message's UUID.
            assert_eq!(st0604_stamp(&user_data[..user_data.len() - 1]), None);
            user_data[0] ^= 1;
            assert_eq!(st0604_stamp(&user_data), None);
        }
        assert_eq!(st0604_stamp(&[]), None);
    }

    #[test]
    fn emulation_prevention_escapes_every_start_code_lookalike() {
        let rbsp = [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x02, 0x00, 0x00, 0x03, 0x00, 0x00, 0x04, 0x05, 0x00, 0x00,
        ];
        let want = [
            0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x00, 0x03, 0x02, 0x00, 0x00, 0x03, 0x03, 0x00, 0x00,
            0x04, 0x05, 0x00, 0x00, 0x03,
        ];
        assert_eq!(rbsp_to_ebsp(&rbsp), want);
    }

    #[test]
    fn the_h264_sei_is_a_user_data_unregistered_message() {
        // The same payload as the ST 0604 payload's test, whose two zero bytes
        // nothing needs to escape.
        let mut want = vec![0x00, 0x00, 0x00, 0x01, 0x06, 0x05, 0x1c];
        want.extend(b"MISPmicrosectime");
        want.extend([0x9f, 0x01, 0x23, 0xff, 0x45, 0x67, 0xff, 0x89, 0xab, 0xff, 0xcd, 0xef, 0x80]);

        let stamp = Stamp { status: 0x9f, misp_us: 0x0123_4567_89ab_cdef, time_code: None };
        assert_eq!(*sei(Codec::H264, &stamp), *want);
    }

    #[test]
    fn the_h264_sei_carries_no_time_code() {
        let mut stamp = Stamp { status: 0x9f, misp_us: 1, time_code: None };
        let without = sei(Codec::H264, &stamp);
        stamp.time_code = Some(TimeCode::default());
        assert_eq!(*sei(Codec::H264, &stamp), *without);
    }

    #[test]
    fn the_hevc_sei_adds_a_time_code_message() {
        // The MISP time's bytes are 00 00 00 01 00 00 00 00, but each pair of
        // zeros is followed by ST 0604's 0xFF or by the next message's type,
        // so nothing is escaped. The time_code is num_clock_ts 01,
        // clock_timestamp_flag 1, units_field_based_flag 0, counting_type
        // 00000, full_timestamp_flag 1, discontinuity_flag 0, cnt_dropped_flag
        // 0, n_frames 000011000 (24), seconds 111011 (59), minutes 111011 (59),
        // hours 10111 (23), time_offset_length 00000, then a 1 and four zeros:
        // 01100000 01000000 11000111 01111101 11011100 00010000.
        #[rustfmt::skip]
        let want = [
            0x00, 0x00, 0x00, 0x01, 0x4e, 0x01,                         // start code, prefix SEI
            0x05, 0x1c,                                                 // payloadType 5, payloadSize 28
            0xa8, 0x68, 0x7d, 0xd4, 0xd7, 0x59, 0x37, 0x58, 0xa5, 0xce, // UUID
            0xf0, 0x33, 0x8b, 0x65, 0x45, 0xf1,                         // UUID
            0x9f, 0x00, 0x00, 0xff, 0x00, 0x01, 0xff, 0x00, 0x00, 0xff, // status, time
            0x00, 0x00,                                                 // time
            0x88, 0x06,                                                 // payloadType 136, payloadSize 6
            0x60, 0x40, 0xc7, 0x7d, 0xdc, 0x10,                         // time_code
            0x80,                                                       // rbsp_trailing_bits
        ];
        let mut stamp = Stamp {
            status: 0x9f,
            misp_us: 0x0000_0001_0000_0000,
            time_code: Some(TimeCode { n_frames: 24, seconds: 59, minutes: 59, hours: 23, ..TimeCode::default() }),
        };
        assert_eq!(*sei(Codec::Hevc, &stamp), want);

        // At midnight, frame 0, the time_code is 60 40 00 00 00 10, and its
        // zeros are escaped.
        stamp.time_code = Some(TimeCode::default());
        let midnight = sei(Codec::Hevc, &stamp);
        assert!(midnight.ends_with(&[0x88, 0x06, 0x60, 0x40, 0x00, 0x00, 0x03, 0x00, 0x10, 0x80]));
        assert_eq!(midnight.len(), want.len() + 1);
    }

    #[test]
    fn the_sei_goes_before_the_first_slice() {
        // AUD, SPS, PPS, an existing SEI, then two IDR slices, with three- and
        // four-byte start codes.
        let au = [
            0x00, 0x00, 0x00, 0x01, 0x09, 0xf0, 0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x00, 0x01, 0x68, 0xce, 0x00,
            0x00, 0x01, 0x06, 0x05, 0x80, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x00, 0x00, 0x01, 0x65, 0x11,
        ];
        let stamp = Stamp { status: 0x9f, misp_us: 1, time_code: None };

        // The zero_byte before the first IDR slice.
        assert_eq!(sei_offset(Codec::H264, &au), Some(23));

        let nal = sei(Codec::H264, &stamp);
        let stamped = stamp_access_unit(Codec::H264, &stamp, &au).unwrap();
        assert_eq!(stamped.size(), au.len() + nal.len());
        assert_eq!(stamped.parts(), [&au[..23], &nal[..], &au[23..]]);

        let mut copy = vec![0xaa; stamped.size()];
        stamped.copy_to(&mut copy);
        assert_eq!(copy, stamped.to_vec());
        assert_eq!(copy, [&au[..23], &nal[..], &au[23..]].concat());

        // No VCL NAL unit: nothing to stamp.
        assert_eq!(sei_offset(Codec::H264, &au[..23]), None);
        assert!(stamp_access_unit(Codec::H264, &stamp, &au[..23]).is_none());
    }

    #[test]
    fn the_hevc_sei_goes_before_the_first_slice_segment() {
        // VPS (32), then a TRAIL_R slice (1), three-byte start code.
        let hevc = [0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0c, 0x00, 0x00, 0x01, 0x02, 0x01, 0xd0];
        assert_eq!(sei_offset(Codec::Hevc, &hevc), Some(7));
    }

    #[test]
    fn an_access_unit_too_short_for_a_nal_unit_has_nowhere_for_the_sei() {
        assert_eq!(sei_offset(Codec::H264, &[]), None);
        assert_eq!(sei_offset(Codec::H264, &[0x00, 0x00, 0x01]), None);
        assert_eq!(sei_offset(Codec::H264, &[0x00, 0x00, 0x01, 0x65]), Some(0));
    }

    #[test]
    fn the_largest_sei_fits_its_buffers() {
        // Zeros everywhere they can be: the most emulation-prevention bytes.
        let stamp = Stamp { status: 0x00, misp_us: 0, time_code: Some(TimeCode::default()) };
        assert!(sei(Codec::Hevc, &stamp).len() <= SEI_NAL_MAX);
        let stamp = Stamp { status: 0xff, misp_us: u64::MAX, time_code: Some(TimeCode::default()) };
        assert!(sei(Codec::Hevc, &stamp).len() <= SEI_NAL_MAX);
    }
}
