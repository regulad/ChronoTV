// SPDX-License-Identifier: AGPL-3.0-or-later

//! Stamps every access unit of an Annex B elementary stream, as the plugin
//! stamps OBS's packets, so that FFmpeg can check the result
//! (`test/check-ffmpeg.ps1`). Access units are split at their AUDs, so the
//! stream needs them (x264's and x265's `aud=1`). Access unit `k`, in decode
//! order, is stamped with the time start + `k` frames, and gets a
//! discontinuity, as after a backward clock step, if `k` is the given index.
//! For each access unit it prints what it wrote:
//!
//! ```text
//! status misp_us hours minutes seconds n_frames counting_type discontinuity cnt_dropped
//! ```
//!
//! with the `time_code` fields only for HEVC.
//!
//! `START_UTC_NS` as `grid:START_UTC_NS` starts at the first alignment point
//! of the frame grid after it instead, and stamps every access unit at its
//! own, as a sender on the grid renders them (AGENTS.md, "The frame grid"):
//! for the release test's receiving OBS (`test/sandbox/receive.ps1`).
//!
//! Usage: `chronotv-stamp-file h264|hevc IN OUT FPS_NUM FPS_DEN [grid:]START_UTC_NS DISCONTINUITY_INDEX`

use std::fmt::Write as _;
use std::process::ExitCode;
use std::str::FromStr;
use std::{env, fs};

use chronotv_core::bitstream::{Codec, Stamp, stamp_access_unit};
use chronotv_core::timestamp::{misp_us, status, time_code};
use chronotv_core::{FrameRate, grid};

const fn is_aud(codec: Codec, header: u8) -> bool {
    match codec {
        Codec::H264 => header & 0x1f == 9,
        Codec::Hevc => (header >> 1) & 0x3f == 35,
    }
}

/// The offset of the next AUD's start code at or after `from`, or the
/// stream's length.
fn next_aud(codec: Codec, data: &[u8], from: usize) -> usize {
    data.get(from..)
        .and_then(|rest| rest.windows(4).position(|nal| nal[..3] == [0, 0, 1] && is_aud(codec, nal[3])))
        // A four-byte start code's first zero is the start code's too.
        .map_or(data.len(), |at| if at > 0 && data[from + at - 1] == 0 { from + at - 1 } else { from + at })
}

fn number<T: FromStr>(text: &str, what: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{what} isn't a number it can take: {text}"))
}

fn run(args: &[String]) -> Result<(), String> {
    let [codec, input, output, fps_num, fps_den, start_ns, discontinuity_index] = args else {
        return Err(String::new());
    };
    let codec = if codec == "hevc" { Codec::Hevc } else { Codec::H264 };
    let rate = FrameRate::new(number(fps_num, "FPS_NUM")?, number(fps_den, "FPS_DEN")?)
        .ok_or("the frame rate has a zero in it")?;
    // UTC is PTP time less this (TAI - UTC).
    let ptp_minus_utc_ns = grid::ptp_ns_from_utc(0);
    let at: Box<dyn Fn(i64) -> i64> = match start_ns.strip_prefix("grid:") {
        Some(start_ns) => {
            let first = grid::next_index(rate, grid::ptp_ns_from_utc(number(start_ns, "START_UTC_NS")?));
            Box::new(move |k| grid::alignment_ns(rate, first + k) - ptp_minus_utc_ns)
        }
        None => {
            let start_ns: i64 = number(start_ns, "START_UTC_NS")?;
            Box::new(move |k| start_ns + k * i64::from(rate.den()) * 1_000_000_000 / i64::from(rate.num()))
        }
    };
    let discontinuity_index: i64 = number(discontinuity_index, "DISCONTINUITY_INDEX")?;

    let data = fs::read(input).map_err(|error| format!("can't read {input}: {error}"))?;
    let mut stamped = Vec::with_capacity(data.len());
    let mut wrote = String::new();

    let mut begin = next_aud(codec, &data, 0);
    stamped.extend_from_slice(&data[..begin]);

    for k in 0.. {
        if begin >= data.len() {
            break;
        }
        // Skip this AUD's own start code before looking for the next.
        let end = next_aud(codec, &data, begin + 4);
        let discontinuity = k == discontinuity_index;
        let utc_ns = at(k);
        let stamp = Stamp {
            status: status::NORMAL | if discontinuity { status::DISCONTINUITY | status::REVERSE } else { 0 },
            misp_us: misp_us(utc_ns),
            time_code: if codec == Codec::Hevc { time_code(utc_ns, rate, discontinuity) } else { None },
        };
        let unit = stamp_access_unit(codec, &stamp, &data[begin..end])
            .ok_or_else(|| format!("access unit {k} has no VCL NAL unit"))?;

        stamped.extend_from_slice(&unit.to_vec());

        // Writing to a String doesn't fail.
        let _ = write!(wrote, "{} {}", stamp.status, stamp.misp_us);
        if let Some(tc) = stamp.time_code {
            let _ = write!(
                wrote,
                " {} {} {} {} {} {} {}",
                tc.hours,
                tc.minutes,
                tc.seconds,
                tc.n_frames,
                tc.counting_type,
                u8::from(tc.discontinuity),
                u8::from(tc.cnt_dropped)
            );
        }
        wrote.push('\n');
        begin = end;
    }

    fs::write(output, stamped).map_err(|error| format!("can't write {output}: {error}"))?;
    print!("{wrote}");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();

    match run(args.get(1..).unwrap_or_default()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(usage) if usage.is_empty() => {
            eprintln!(
                "usage: {} h264|hevc IN OUT FPS_NUM FPS_DEN [grid:]START_UTC_NS DISCONTINUITY_INDEX",
                args.first().map_or("chronotv-stamp-file", String::as_str)
            );
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
