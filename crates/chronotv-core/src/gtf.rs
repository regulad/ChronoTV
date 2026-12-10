// SPDX-License-Identifier: AGPL-3.0-or-later

//! A raster's timing under VESA's Generalized Timing Formula (GTF 1.1), for
//! how long one line of its active video takes: how near the grid a frame has
//! to be to count as on it (AGENTS.md, "The status bar").
//!
//! GTF gives a raster of a size, at a frame rate, its blanking, and so its
//! pixel clock. This is its "Stage 1" from the vertical refresh rate, for
//! progressive video without margins, as the GTF spreadsheet
//! (`GTF_V1R1.xls`, VESA's definitive implementation) works it, ROUND for
//! ROUND. X.Org's `gtf` (`hw/xfree86/utils/gtf/gtf.c`, `vert_refresh()`,
//! NVIDIA's BSD-style license) is the reference it was checked against, step
//! by step; no code is taken from it. It rounds ties to even, as C's `rint()`
//! does, where the spreadsheet's ROUND, and this, round them away from zero.
//!
//! GTF is no maintained Rust crate's (crates.io, 2026-12-09): `cvt-utils`
//! 0.1.2 has CVT and lists GTF only as a possible addition, and
//! `display-types` only estimates CVT's reduced-blanking pixel clocks.

use crate::FrameRate;

/// The character cell, in pixels, that horizontal sizes are rounded to.
const CELL_GRAN: f64 = 8.0;

/// The vertical front porch, in lines.
const MIN_PORCH: f64 = 1.0;

/// The vertical sync and back porch's least time, in microseconds.
const MIN_VSYNC_PLUS_BP_US: f64 = 550.0;

/// The blanking formula's gradient (%/kHz), offset (%), scaling factor and
/// scaling offset: GTF's default `M`, `C`, `K` and `J`.
const M: f64 = 600.0;
const C: f64 = 40.0;
const K: f64 = 128.0;
const J: f64 = 20.0;

/// `C'` and `M'`, which the duty cycle is worked out with.
const C_PRIME: f64 = (C - J) * K / 256.0 + J;
const M_PRIME: f64 = K / 256.0 * M;

/// A raster's timing under GTF.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// The active pixels of a line: the width, to the nearest character cell.
    pub h_active: u32,
    /// The pixels of a whole line, its blanking included.
    pub h_total: u32,
    /// The lines of a whole frame, its blanking included.
    pub v_total: u32,
    /// A whole line's period, in seconds.
    pub h_period_s: f64,
}

impl Timing {
    /// The pixel clock, in hertz.
    pub fn pixel_hz(&self) -> f64 {
        f64::from(self.h_total) / self.h_period_s
    }

    /// How long a line's active pixels take, in seconds.
    pub fn active_line_s(&self) -> f64 {
        f64::from(self.h_active) / self.pixel_hz()
    }

    /// How long a line's active pixels take, in whole nanoseconds, the
    /// nearest.
    pub fn active_line_ns(&self) -> u64 {
        (self.active_line_s() * 1e9).round() as u64
    }
}

/// GTF's timing for a progressive raster of `width` by `height` at
/// `frame_rate`, without margins. `None` for a raster of no pixels, or a
/// frame shorter than GTF's least vertical blanking, 550 us: past 1,800 fps.
///
/// GTF was made for monitors, and its blanking goes to nothing as a line's
/// period nears 100 us, as at 240 lines and 30 fps. There a line is taken to
/// have no blanking, rather than less than none.
pub fn timing(width: u32, height: u32, frame_rate: FrameRate) -> Option<Timing> {
    // 1. The width, to the nearest character cell.
    let h_pixels = (f64::from(width) / CELL_GRAN).round() * CELL_GRAN;
    // 2. The lines.
    let v_lines = f64::from(height);
    // 3. The field rate, which progressive video's frame rate is.
    let v_field_rate = f64::from(frame_rate.num()) / f64::from(frame_rate.den());

    if h_pixels <= 0.0 || v_lines <= 0.0 {
        return None;
    }
    // 7. The line's period, estimated, in microseconds: margins (4, 5) and
    // interlace (6) are none.
    let h_period_est = (1.0 / v_field_rate - MIN_VSYNC_PLUS_BP_US / 1e6) / (v_lines + MIN_PORCH) * 1e6;

    if h_period_est <= 0.0 {
        return None;
    }
    // 8. The vertical sync and back porch, in lines.
    let vsync_plus_bp = (MIN_VSYNC_PLUS_BP_US / h_period_est).round();
    // 10. The frame's lines.
    let v_total = v_lines + vsync_plus_bp + MIN_PORCH;
    // 11, 12. The field rate the estimate gives, and the line's period that
    // gives the field rate asked for instead.
    let v_field_rate_est = 1.0 / h_period_est / v_total * 1e6;
    let h_period = h_period_est / (v_field_rate / v_field_rate_est);
    // 18. The ideal blanking duty cycle, in percent.
    let duty = C_PRIME - M_PRIME * h_period / 1000.0;
    // 19. The blanking, to the nearest double character cell; margins (15,
    // 16) are none, so the active pixels (17) are the width.
    let h_blank = (h_pixels * duty / (100.0 - duty) / (2.0 * CELL_GRAN)).round() * (2.0 * CELL_GRAN);
    // 20. The line's pixels.
    let h_total = h_pixels + h_blank.max(0.0);

    Some(Timing {
        h_active: h_pixels as u32,
        h_total: h_total as u32,
        v_total: v_total as u32,
        h_period_s: h_period / 1e6,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rate(num: u32, den: u32) -> FrameRate {
        FrameRate::new(num, den).unwrap()
    }

    /// `gtf 1920 1080 60`'s modeline, which X.Org's `gtf` prints:
    /// `"1920x1080_60.00" 172.80 1920 2040 2248 2576 1080 1081 1084 1118`.
    #[test]
    fn full_hd_at_60_is_the_modeline_xorg_prints() {
        let timing = timing(1920, 1080, rate(60, 1)).unwrap();

        assert_eq!((timing.h_active, timing.h_total, timing.v_total), (1920, 2576, 1118));
        assert_eq!((timing.pixel_hz() / 10_000.0).round(), 17_280.0, "{timing:?}");
        // A line's 1920 pixels at 172.80 MHz.
        assert_eq!(timing.active_line_ns(), 11_111);
    }

    /// Parker's figure for his own output (2026-12-09): 32:9 at 1080 lines,
    /// 59.94 fps, 11.122 us.
    #[test]
    fn a_line_of_3840_by_1080_at_59_94_takes_11_122_us() {
        let timing = timing(3840, 1080, rate(60000, 1001)).unwrap();

        assert_eq!((timing.h_active, timing.h_total, timing.v_total), (3840, 5152, 1118));
        assert_eq!(timing.active_line_ns(), 11_122);
    }

    #[test]
    fn a_width_is_rounded_to_a_character_cell() {
        assert_eq!(timing(1366, 768, rate(60, 1)).unwrap().h_active, 1368);
        assert_eq!(timing(1363, 768, rate(60, 1)).unwrap().h_active, 1360);
    }

    #[test]
    fn a_line_too_long_for_blanking_has_none_and_an_impossible_raster_no_timing() {
        // 240 lines at 30 fps: a line takes 136 us, past GTF's blanking.
        let low = timing(320, 240, rate(30, 1)).unwrap();
        assert_eq!(low.h_total, low.h_active);
        assert!((low.active_line_s() - low.h_period_s).abs() < 1e-12);

        assert_eq!(timing(0, 1080, rate(60, 1)), None);
        assert_eq!(timing(1920, 0, rate(60, 1)), None);
        assert_eq!(timing(3, 1080, rate(60, 1)), None);
        // A frame shorter than the vertical blanking's 550 us.
        assert_eq!(timing(1920, 1080, rate(2000, 1)), None);
    }
}
