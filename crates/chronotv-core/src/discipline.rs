// SPDX-License-Identifier: AGPL-3.0-or-later

//! The disciplined clock's arithmetic: a counter steered so that OBS renders
//! its frames on the frame grid (AGENTS.md, "The frame grid").
//!
//! OBS paces its frames on `QueryPerformanceCounter` (QPC), which it reads
//! through `os_gettime_ns()` as `count x 1e9 / frequency`. Frame `k`'s `cts`
//! is `start + k x interval` on that clock, where `start` is the clock's
//! reading as the graphics thread started, and `interval` a whole number of
//! nanoseconds (`obs_graphics_thread()` and `video_sleep()` in
//! `libobs/obs-video.c`, OBS 33.0.0). So its frames fall wherever `start` put
//! them against the grid, and slide along it as fast as the system clock is
//! steered against QPC, which nothing disciplines.
//!
//! The disciplined clock shows OBS a counter of ChronoTV's in QPC's place,
//! and steers it until the frames' `cts` values fall on the grid's alignment
//! points in PTP time, and stay there. This module is that counter and what
//! steers it.
//! It calls nothing of Windows or of libobs, so that a simulation of OBS's
//! render loop can prove it, as the tests here do: the plugin supplies the raw
//! counter and each frame's time.
//!
//! Standing in for QPC is what's left to a plugin: OBS has no API that paces
//! its frames on a clock of the plugin's choosing. Parker asked OBS for one on
//! its ideas board, a genlock API for plugins (2026-12-09), which would take
//! the counter's place:
//! <https://ideas.obsproject.com/posts/3447/genlock-api-for-plugins>.
//!
//! - [`Steered`] is the counter OBS is shown: the raw counter, run faster or
//!   slower by a [`Rate`]. Any thread reads it, and one steers it.
//! - [`Discipline`] steers it, once a frame, by how far that frame fell from
//!   its alignment point, and keeps what it has learned of the rate the
//!   counter has to keep.
//!
//! # What steering does to the frames
//!
//! OBS renders frame `k + 1` when the counter it's shown has gained one
//! interval on frame `k`. A counter that runs faster gets there sooner, so the
//! next frame comes earlier against the grid, and one that runs slower puts it
//! later. Everything else that paces itself on `os_gettime_ns()` follows, the
//! audio thread included, so audio and video stay together (AGENTS.md, "The
//! frame grid").
//!
//! The plugin reads each frame's UTC time through the same pairing of clocks
//! that its stamps use, of `os_gettime_ns()` with the system clock, taken
//! again every frame: it follows the counter OBS is shown, however that is
//! steered. So a step of the system clock, a new `start` from
//! `obs_reset_video()`, and the fraction of a nanosecond that OBS's interval
//! is short of the true period (a third at 60000/1001, two thirds at 60) all
//! show up as a frame off the grid, and are steered out the same way.
//!
//! # Prior art
//!
//! [`Discipline`] is a PI servo: `pidgeon`'s PID controller (`pid_compute()`,
//! MIT OR Apache-2.0), with no derivative term. Its gains follow rtime-core's
//! PI servo (`PiServo` in `servo.rs`, rTime 0.17.0, MIT), which steers a clock
//! by `freq = theta / Tp + I`, with `dI/dt = theta / Ti^2` and `Ti = 2 Tp` (see
//! [`TIME_CONSTANT`] and [`INTEGRAL_TIME`]). Until 2026-12-09 it was
//! proportional alone, which left the frames the rate the counter has to keep,
//! times the time constant, off the grid: 25 us at 25 ppm.
//!
//! Crates looked at for the servo, and not used (crates.io, 2026-12-09):
//!
//! - `pid` 4.1.0 and `discrete_pid` 0.3.0 bound the integral only by clamping
//!   it, so a slew at [`MAX_RATE`], which lasts up to 17 s, winds it up, and
//!   the frames overshoot the grid by as much again. So does rtime-core's own
//!   `PiServo`, which comes with a time daemon's core.
//! - `gnssdo` 0.1.0's PLL corrects phase by stepping, which OBS's clock can't
//!   take.
//! - statime's filters are made for its own clock types.
//!
//! `pidgeon` (1.0.1) stops the integral instead, while the output is at a
//! limit and integrating would push it further (its `Conditional`
//! anti-windup). The references for the kind, which no code here is taken
//! from: linuxptp's PI servo (`pi_sample()` in `pi.c`, GPL-2.0-or-later), and
//! chrony's generic clock driver (`update_slew()` in `sys_generic.c`,
//! GPL-2.0-only), which also takes an offset out by running the clock fast or
//! slow, no faster than a limit.

use std::hint;
use std::ops::Neg;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use pidgeon::{AntiWindupMode, ControllerConfig, PidState, pid_compute};

use crate::FrameRate;
use crate::grid::{position, ptp_ns_from_utc, saturate};

/// The bits of a count's fraction that a [`Rate`] and a [`Steered`] counter
/// keep.
const FRACTION_BITS: u32 = 32;

/// One count, in the fractions of one that they keep.
const ONE: i128 = 1 << FRACTION_BITS;

/// A billion, for parts per billion.
const BILLION: i128 = 1_000_000_000;

/// How much faster than the raw counter a [`Steered`] one runs, as a fraction
/// of the raw counter's rate: positive for faster and negative for slower, in
/// steps of 2^-32, which are 0.23 parts per billion.
///
/// A rate is always more than -1 and less than 1, so that a steered counter
/// never stands still, and never runs backward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rate(i64);

impl Rate {
    /// The raw counter's own rate.
    pub const ZERO: Self = Self(0);

    /// The fastest: one step under twice the raw counter's rate.
    pub const FASTEST: Self = Self((1 << FRACTION_BITS) - 1);

    /// The slowest: one step above standing still.
    pub const SLOWEST: Self = Self(-Self::FASTEST.0);

    /// `numerator / denominator`, to the nearest step, or the nearest rate
    /// there is to it. The denominator is more than zero.
    const fn from_ratio(numerator: i128, denominator: i128) -> Self {
        let steps = (numerator * ONE * 2 + denominator).div_euclid(denominator * 2);
        let (slowest, fastest) = (Self::SLOWEST.0 as i128, Self::FASTEST.0 as i128);

        Self(if steps < slowest {
            slowest
        } else if steps > fastest {
            fastest
        } else {
            steps
        } as i64)
    }

    /// `ppb` parts per billion, to the nearest step, or the nearest rate there
    /// is to it.
    pub const fn from_ppb(ppb: i64) -> Self {
        Self::from_ratio(ppb as i128, BILLION)
    }

    /// The rate in parts per billion, to the nearest.
    pub const fn ppb(self) -> i64 {
        (self.0 as i128 * BILLION * 2 + ONE).div_euclid(ONE * 2) as i64
    }
}

impl Neg for Rate {
    type Output = Self;

    /// As much slower as it was faster, or the other way around.
    fn neg(self) -> Self {
        Self(-self.0)
    }
}

/// How every load and store of a [`Steered`] counter is ordered: all of them
/// in one order, which is what its reasoning goes by. On x86-64 such a load
/// costs what any load does, and only the stores cost more, a handful a
/// frame.
const ORDER: Ordering = Ordering::SeqCst;

/// How many times a reader looks again at a counter that's being steered
/// before it lets other threads run between looks. Steering takes one raw
/// reading and four stores, so a reader waits longer only when the thread
/// that steers was taken off its processor in the middle.
const SPINS: u32 = 64;

/// The counter OBS is shown in the raw counter's place: the raw counter, run
/// faster or slower by a [`Rate`] from the reading at which that rate was set.
///
/// ```text
/// shown = base_shown + (raw - base_raw) x (1 + rate)
/// ```
///
/// It starts as the raw counter itself, at a rate of zero, so showing it to
/// OBS changes nothing until the rate is first set. The fraction of a count
/// that a rate leaves over is carried from one base to the next: dropped each
/// time the rate is set, once a frame, it would slow the counter by up to
/// 6 ppm at 60 fps and 10 MHz, a count each frame.
///
/// Any thread reads it, without ever waiting on a lock: the hook that stands
/// in for QPC runs on every thread that reads OBS's clock. One thread at a
/// time sets its rate, OBS's graphics thread once a frame.
///
/// # Why a reading never goes backward
///
/// If one reading returns before another begins, the second is never smaller.
/// QPC promises that of its own readings, and libobs counts on it: it
/// subtracts readings as unsigned numbers, so a step back of one count would
/// read as 584 years. Three things give it:
///
/// - Under one base and rate, the counter shown never falls as the raw one
///   rises. A rate is more than -1, so each raw count adds more than nothing,
///   and the counter shown is the floor of the sum.
/// - Setting the rate moves the base to a raw reading, and to exactly what the
///   old base and rate made of that reading, with the fraction left over. So
///   the counter is continuous there.
/// - A base and rate are applied only to raw readings taken while they were
///   current. A reader takes its raw reading between two looks at a sequence
///   number, and keeps it only if both looks saw the same even number;
///   [`set_rate`](Self::set_rate) takes its own raw reading after it has made
///   the number odd. So every raw reading that the old base and rate mapped
///   was taken before the new base's, and every one that the new map was
///   taken after it.
///
/// Were a reader's raw reading taken before its first look instead, a reader
/// held up after taking it could map it by a base and rate set since, backward
/// from that base, and so to less than a reading that had already returned.
#[derive(Debug)]
pub struct Steered {
    /// Held by the thread that sets the rate, so that two never do at once.
    /// Readers don't take it.
    steering: Mutex<()>,
    /// Even while the four below agree with each other, and odd while
    /// [`set_rate`](Self::set_rate) changes them.
    sequence: AtomicU64,
    /// The raw reading at which the rate was last set.
    base_raw: AtomicI64,
    /// What the counter showed at that reading.
    base_shown: AtomicI64,
    /// The fraction of a count beyond it, in steps of 2^-32.
    base_fraction: AtomicU64,
    /// The [`Rate`] since, in its steps.
    rate: AtomicI64,
}

/// Makes a [`Steered`] counter's sequence number even again as it's dropped,
/// however [`Steered::set_rate`] ends: were it left odd by a raw counter that
/// panicked, every reader would wait forever.
struct Changing<'a> {
    sequence: &'a AtomicU64,
    after: u64,
}

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        self.sequence.store(self.after, ORDER);
    }
}

impl Steered {
    /// A counter that shows the raw one, until its rate is set.
    pub const fn new() -> Self {
        Self {
            steering: Mutex::new(()),
            sequence: AtomicU64::new(0),
            base_raw: AtomicI64::new(0),
            base_shown: AtomicI64::new(0),
            base_fraction: AtomicU64::new(0),
            rate: AtomicI64::new(0),
        }
    }

    /// What the base and rate as they're found make of `raw`: the counter
    /// shown, and the fraction of a count beyond it. Only a caller that knows
    /// they agreed with each other throughout may keep the answer.
    fn map(&self, raw: i64) -> (i64, u64) {
        let delta = i128::from(raw) - i128::from(self.base_raw.load(ORDER));
        // Under 2^96: a delta is under 2^64, and a rate under 2^32.
        let scaled = delta * i128::from(self.rate.load(ORDER)) + i128::from(self.base_fraction.load(ORDER));
        // The floor, for a negative sum too.
        let shown = i128::from(self.base_shown.load(ORDER)) + delta + (scaled >> FRACTION_BITS);

        (saturate(shown), u64::try_from(scaled & (ONE - 1)).unwrap_or_default())
    }

    /// The counter to show, for a reading of the raw counter that `raw` takes.
    ///
    /// `raw` is called here, and again if the rate was being set meanwhile,
    /// so that the reading is one the base and rate applied to it were current
    /// for (see [`Steered`]). It must be a counter whose own readings never go
    /// backward, as QPC is.
    pub fn read(&self, raw: impl Fn() -> i64) -> i64 {
        let mut looks = 0_u32;

        loop {
            let sequence = self.sequence.load(ORDER);

            if sequence & 1 == 0 {
                let (shown, _) = self.map(raw());

                if self.sequence.load(ORDER) == sequence {
                    return shown;
                }
            }
            if looks < SPINS {
                looks += 1;
                hint::spin_loop();
            } else {
                thread::yield_now();
            }
        }
    }

    /// The rate it runs at.
    pub fn rate(&self) -> Rate {
        Rate(self.rate.load(ORDER))
    }

    /// Runs the counter at `rate` from a reading of the raw counter that `raw`
    /// takes, and returns what it shows at that reading, which is what it
    /// showed there at the rate before: it doesn't jump.
    ///
    /// `raw` is called once, while readers wait, so that every reading they
    /// take afterward is a later one (see [`Steered`]).
    pub fn set_rate(&self, rate: Rate, raw: impl FnOnce() -> i64) -> i64 {
        // A thread that panicked here left the counter whole (`Changing`).
        let _steering = self.steering.lock().unwrap_or_else(PoisonError::into_inner);
        let sequence = self.sequence.load(ORDER);

        self.sequence.store(sequence.wrapping_add(1), ORDER);
        let _changing = Changing { sequence: &self.sequence, after: sequence.wrapping_add(2) };

        let raw = raw();
        let (shown, fraction) = self.map(raw);

        self.base_raw.store(raw, ORDER);
        self.base_shown.store(shown, ORDER);
        self.base_fraction.store(fraction, ORDER);
        self.rate.store(rate.0, ORDER);
        shown
    }
}

impl Default for Steered {
    fn default() -> Self {
        Self::new()
    }
}

/// The servo's proportional term: the rate it sets for a frame is, first, the
/// frame's distance from its alignment point over this.
///
/// Alone, it would shrink the distance each frame to `1 - T / TIME_CONSTANT`
/// of itself, where `T` is a frame's period: to 0.983 of it at 60 fps. And a
/// counter that must run faster or slower than the raw one by some rate to
/// keep up with the grid would settle that rate times the constant from it:
/// 25 us at 25 ppm, which QPC was off the system clock on one PC (AGENTS.md,
/// "The frame grid"). The integral term takes that out ([`INTEGRAL_TIME`]).
pub const TIME_CONSTANT: Duration = Duration::from_secs(1);

/// The servo's integral term: each second, the integral gains the frame's
/// distance from its alignment point over the square of this, and the rate
/// is the proportional term plus the integral.
///
/// The integral settles at the rate the counter has to keep against the raw
/// one, so the frames settle on their alignment points. With both terms, a
/// frame's distance `theta` follows `theta'' = -theta' / Tp - theta / Ti^2`,
/// whose damping is `Ti / (2 Tp)`. So, at twice [`TIME_CONSTANT`], the loop is
/// critically damped: it settles as fast as it can without ringing. From half
/// a frame off, at 60 and 59.94 fps on a raw counter 25 ppm off UTC, the
/// frames came within 100 us of the grid 16.1 to 17.8 s on, overshot it by
/// 53 to 81 us, came within 11 us 25.7 to 26.6 s on and within 1 us 31.6 to
/// 32.7 s on (this module's tests' simulation, 2026-12-09). That's
/// rtime-core's choice too (the module's "Prior art"). Updated once a frame,
/// the loop is stable at any frame rate over 0.5 fps.
pub const INTEGRAL_TIME: Duration = Duration::from_secs(2);

/// [`TIME_CONSTANT`] in nanoseconds.
const TIME_CONSTANT_NS: i128 = TIME_CONSTANT.as_nanos().cast_signed();

/// The most [`Discipline`] runs the counter faster or slower than the raw
/// one: 500 ppm, half a millisecond a second.
///
/// It's NTP's customary limit on slewing a clock: ntpd's manual gives the
/// slew rate of typical Unix kernels as 0.5 ms/s. At it, half a frame at
/// 60 fps, 8.3 ms, the furthest a frame can be from the grid, is 16.7 s'
/// worth. The rate eases off under half a millisecond, so on a raw counter
/// 25 ppm off UTC, such a frame is within 100 us of the grid 16.1 to 17.8 s
/// on (see [`INTEGRAL_TIME`]), by when OBS has rendered half a frame more or
/// fewer than it would have.
pub const MAX_RATE: Rate = Rate::from_ppb(500_000);

/// The servo, `pidgeon`'s PID controller without a derivative term. Its
/// reading is a frame's distance from its alignment point, in nanoseconds,
/// negated: it steers toward its setpoint, 0, and a late frame needs the
/// counter faster. Its output is the rate, in parts per billion:
///
/// - proportional, 1 ppb a nanosecond at a [`TIME_CONSTANT`] of 1 s;
/// - integral, 0.25 ppb a nanosecond a second at an [`INTEGRAL_TIME`] of 2 s;
/// - within [`MAX_RATE`] either way, with its `Conditional` anti-windup, so
///   that a slew at the limit leaves the integral where it was.
fn servo() -> &'static ControllerConfig {
    static SERVO: OnceLock<ControllerConfig> = OnceLock::new();

    SERVO.get_or_init(|| {
        let max_ppb = MAX_RATE.ppb() as f64;
        let integral_s = INTEGRAL_TIME.as_secs_f64();

        ControllerConfig::builder()
            .with_kp(BILLION as f64 / TIME_CONSTANT_NS as f64)
            .with_ki(1.0 / (integral_s * integral_s))
            .with_kd(0.0)
            .with_output_limits(-max_ppb, max_ppb)
            .with_anti_windup_mode(AntiWindupMode::Conditional)
            .build()
            .expect("the servo's gains and limits are finite, and its limits apart")
    })
}

/// What [`Discipline::frame`] made of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Steering {
    /// How far the frame was from its alignment point, in nanoseconds:
    /// positive after it and negative before (`grid::Position`).
    pub phase_ns: i64,
    /// The rate the counter runs at from here on.
    pub rate: Rate,
}

/// Steers a [`Steered`] counter so that the frames OBS paces on it fall on
/// their rate's grid: a PI servo (see [`TIME_CONSTANT`], [`INTEGRAL_TIME`] and
/// [`MAX_RATE`], and the module's "Prior art").
///
/// What it keeps from one frame to the next is the servo's state, its
/// integral above all. A frame that is missed, repeated or far off costs
/// nothing more than a frame's worth of it. A step of the frames' phase, from
/// `obs_reset_video()` or a step of the system clock, leaves the integral
/// where it was: the rate the counter has to keep is the same after it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Discipline {
    servo: PidState,
}

impl Discipline {
    /// A discipline that has steered nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Steers `steered` by one frame, at `frame_rate`, whose `cts` is the UTC
    /// time `utc_ns`, in nanoseconds since 1970-01-01, by the plugin's pairing
    /// of the clock OBS is shown with the system clock. The new rate holds from
    /// a reading of the raw counter that `raw` takes (see
    /// [`Steered::set_rate`]).
    pub fn frame(
        &mut self,
        steered: &Steered,
        frame_rate: FrameRate,
        utc_ns: i64,
        raw: impl FnOnce() -> i64,
    ) -> Steering {
        let phase_ns = position(frame_rate, ptp_ns_from_utc(utc_ns)).phase_ns;
        // A frame's period, in seconds, which the integral is taken over.
        let period_s = f64::from(frame_rate.den()) / f64::from(frame_rate.num());
        let rate = match pid_compute(servo(), &self.servo, -(phase_ns as f64), period_s) {
            Ok((ppb, servo)) => {
                self.servo = servo;
                Rate::from_ppb(ppb.round() as i64).clamp(-MAX_RATE, MAX_RATE)
            }
            // It refuses only a reading that isn't finite and a period that
            // isn't more than zero, neither of which a frame has. The rate
            // holds.
            Err(_) => steered.rate(),
        };

        steered.set_rate(rate, raw);
        Steering { phase_ns, rate }
    }

    /// The servo's integral: the rate it has found the counter has to keep
    /// against the raw one.
    pub fn integral(&self) -> Rate {
        Rate::from_ppb(self.servo.integral_contribution.round() as i64)
    }

    /// Stops steering `steered`, from a reading of the raw counter that `raw`
    /// takes: the counter runs at the raw counter's rate from there, and keeps
    /// what it has gained or lost on it, so it doesn't jump. The servo starts
    /// over.
    pub fn stop(&mut self, steered: &Steered, raw: impl FnOnce() -> i64) {
        steered.set_rate(Rate::ZERO, raw);
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::grid::{alignment_ns, index};
    use crate::timestamp::TAI_MINUS_UTC_S;

    const NS_PER_S: i64 = 1_000_000_000;

    /// The simulation's raw counter runs at QPC's frequency on Windows 10 and
    /// later, 10 MHz: 100 ns a count.
    const NS_PER_COUNT: i64 = 100;

    /// The raw counter as the simulation starts: three hours after boot, and
    /// a little.
    const RAW_START: i64 = 108_000_123_457;

    /// 2026-12-09T00:00:00Z, in nanoseconds: 20796 days after 1970-01-01.
    const DAY_2026_12_09_NS: i64 = 20796 * 86400 * NS_PER_S;

    /// How near the grid a locked frame is: 100 us, 0.6% of a frame at 60 fps.
    const LOCKED_NS: i64 = 100_000;

    /// How near a settled frame is to what the frames should settle at: the
    /// raw counter's 100 ns, and as much again for the pairing of clocks, which
    /// reads the clock OBS is shown to a count.
    const SETTLED_WITHIN_NS: i64 = 250;

    fn frame_rate(num: u32, den: u32) -> FrameRate {
        FrameRate::new(num, den).unwrap()
    }

    /// Half a frame's period, in nanoseconds.
    fn half_period_ns(frame_rate: FrameRate) -> i64 {
        NS_PER_S * i64::from(frame_rate.den()) / (2 * i64::from(frame_rate.num()))
    }

    /// One frame of a simulation.
    #[derive(Clone, Copy, Debug)]
    struct Frame {
        /// The raw counter as OBS rendered it.
        raw: i64,
        /// How far its `cts` was from the grid, as the plugin found it.
        phase_ns: i64,
    }

    /// OBS's render loop on a steered counter, with the plugin steering it
    /// from a tick callback, in whole numbers throughout.
    ///
    /// Time is the raw counter: UTC is worked out from it, and so is the clock
    /// OBS is shown. Every reading of the shown counter is checked against the
    /// readings around it.
    struct Simulation {
        steered: Steered,
        discipline: Discipline,
        frame_rate: FrameRate,
        /// OBS's interval between frames, in nanoseconds of its clock, cut to
        /// a whole number as `util_mul_div64(1000000000, fps_den, fps_num)`
        /// cuts it.
        interval_ns: i64,
        /// How many parts per million UTC gains on the raw counter: positive
        /// for a raw counter that runs slow.
        drift_ppm: i64,
        /// UTC at [`RAW_START`], in nanoseconds since 1970-01-01.
        utc_start_ns: i64,
        /// The raw counter now, and what the counter showed for it: no later
        /// reading is ever less.
        raw: i64,
        shown: i64,
        /// OBS's `start`, on its clock, and the frames it has rendered since.
        start_ns: i64,
        frames: i64,
    }

    impl Simulation {
        /// OBS starting at `frame_rate`, where the raw counter is off UTC by
        /// `drift_ppm`, at a moment that puts its first frame `phase_ns` from
        /// the grid.
        fn new(frame_rate: FrameRate, drift_ppm: i64, phase_ns: i64) -> Self {
            let (num, den) = (i64::from(frame_rate.num()), i64::from(frame_rate.den()));
            let on_grid_ns = alignment_ns(frame_rate, index(frame_rate, ptp_ns_from_utc(DAY_2026_12_09_NS)));

            Self {
                steered: Steered::new(),
                discipline: Discipline::new(),
                frame_rate,
                interval_ns: NS_PER_S * den / num,
                drift_ppm,
                utc_start_ns: on_grid_ns - TAI_MINUS_UTC_S * NS_PER_S + phase_ns,
                raw: RAW_START,
                shown: RAW_START,
                start_ns: RAW_START * NS_PER_COUNT,
                frames: 0,
            }
        }

        /// UTC at a raw count.
        fn utc_ns(&self, raw: i64) -> i64 {
            let nominal_ns = i128::from(raw - RAW_START) * i128::from(NS_PER_COUNT);
            let elapsed_ns = (nominal_ns * i128::from(1_000_000 + self.drift_ppm)).div_euclid(1_000_000);

            self.utc_start_ns + i64::try_from(elapsed_ns).unwrap()
        }

        /// The rate the counter has to keep against the raw one, in parts per
        /// billion, which the integral settles at: what UTC gains on the raw
        /// counter, less what OBS's whole-nanosecond interval is short of the
        /// period, `(1 + drift) x interval / period - 1`.
        fn kept_ppb(&self) -> i64 {
            let (num, den) = (i128::from(self.frame_rate.num()), i128::from(self.frame_rate.den()));
            let a_million_periods = 1_000_000 * i128::from(NS_PER_S) * den;
            let gained = i128::from(1_000_000 + self.drift_ppm) * i128::from(self.interval_ns) * num;

            i64::try_from((BILLION * (gained - a_million_periods)).div_euclid(a_million_periods)).unwrap()
        }

        /// The shown counter at `raw`, which is now or later: never less than
        /// it showed before.
        fn read(&mut self, raw: i64) -> i64 {
            assert!(raw >= self.raw, "the simulation reads in order");
            let shown = self.steered.read(|| raw);
            assert!(shown >= self.shown, "the counter went backward: {} at {}, {shown} at {raw}", self.shown, self.raw);
            (self.raw, self.shown) = (raw, shown);
            shown
        }

        /// The first raw count, from now on, at which OBS's clock has reached
        /// `time_ns`: where `os_sleepto_ns_fast()` returns, were it exact.
        fn sleep_until(&mut self, time_ns: i64) -> i64 {
            let reached = |shown: i64| shown * NS_PER_COUNT >= time_ns;
            if reached(self.shown) {
                return self.raw;
            }
            // Two intervals on: further than any rate puts the next frame.
            let far = self.raw + 2 * self.interval_ns / NS_PER_COUNT + 2;
            let (mut before, mut after) = ((self.raw, self.shown), (far, self.steered.read(|| far)));
            assert!(reached(after.1), "OBS's clock never gets to {time_ns}");

            while after.0 - before.0 > 1 {
                let raw = before.0 + (after.0 - before.0) / 2;
                let shown = self.steered.read(|| raw);
                assert!(before.1 <= shown && shown <= after.1, "the counter went backward around {raw}");
                if reached(shown) {
                    after = (raw, shown);
                } else {
                    before = (raw, shown);
                }
            }
            after.0
        }

        /// One turn of OBS's render loop: it sleeps until its clock reaches
        /// the frame's `cts`, and the plugin's tick callback steers by it.
        fn frame(&mut self) -> Frame {
            let cts_ns = self.start_ns + self.frames * self.interval_ns;
            let rendered = self.sleep_until(cts_ns);
            self.read(rendered);

            // The tick comes a little after, 200 to 480 us here. The plugin
            // pairs the clock OBS is shown with the system clock there, as it
            // does for a stamp, and the frame's UTC time is its `cts` by that
            // pairing.
            let paired = rendered + 2_000 + self.frames % 5 * 700;
            let clock_ns = self.read(paired) * NS_PER_COUNT;
            let utc_ns = cts_ns + (self.utc_ns(paired) - clock_ns);

            // Then it steers, a few microseconds on.
            let steered_at = paired + 30;
            let before = self.read(steered_at);
            let steering = self.discipline.frame(&self.steered, self.frame_rate, utc_ns, || steered_at);
            assert_eq!(self.read(steered_at), before, "the counter jumped as its rate was set");
            assert!((-MAX_RATE..=MAX_RATE).contains(&steering.rate), "{steering:?}");
            assert_eq!(self.steered.rate(), steering.rate);

            self.frames += 1;
            Frame { raw: rendered, phase_ns: steering.phase_ns }
        }

        /// Renders frames for `seconds` of the raw counter.
        fn run(&mut self, seconds: i64) -> Vec<Frame> {
            let until = self.raw + seconds * NS_PER_S / NS_PER_COUNT;
            let mut frames = Vec::new();

            while self.raw < until {
                frames.push(self.frame());
            }
            frames
        }

        /// `obs_reset_video()`: OBS's graphics thread starts over, `later_ns`
        /// of its clock after the last frame's `cts`, from whatever its clock
        /// reads then.
        fn restart(&mut self, later_ns: i64) {
            let last_ns = self.start_ns + (self.frames - 1) * self.interval_ns;
            let raw = self.sleep_until(last_ns + later_ns);

            self.start_ns = self.read(raw) * NS_PER_COUNT;
            self.frames = 0;
        }

        /// The system clock is stepped: UTC is `step_ns` later from here on.
        fn step_utc(&mut self, step_ns: i64) {
            self.utc_start_ns += step_ns;
        }
    }

    /// How long after the raw count `from` a frame was last further than
    /// [`LOCKED_NS`] from the grid, in nanoseconds: the next frame was locked,
    /// and so was every one after it.
    fn locked_after_ns(frames: &[Frame], from: i64) -> i64 {
        let last_off = frames.iter().rev().find(|frame| frame.phase_ns.abs() > LOCKED_NS);

        last_off.map_or(0, |frame| (frame.raw - from) * NS_PER_COUNT)
    }

    /// The least time the servo can take to bring frames from `phase_ns` off
    /// the grid to within [`LOCKED_NS`] of it, in nanoseconds: at [`MAX_RATE`],
    /// against the raw counter's drift at its most, down to the half a
    /// millisecond from which the rate eases off.
    fn at_the_limit_ns(phase_ns: i64, drift_ppm: i64) -> i64 {
        let eases_at_ns = i128::from(MAX_RATE.ppb()) * TIME_CONSTANT_NS / BILLION;
        let fastest_ppb = i128::from(MAX_RATE.ppb() + drift_ppm.abs() * 1_000);

        i64::try_from((i128::from(phase_ns.abs()) - eases_at_ns) * BILLION / fastest_ppb).unwrap()
    }

    #[test]
    fn a_counter_starts_as_the_raw_one() {
        let steered = Steered::new();

        assert_eq!(steered.rate(), Rate::ZERO);
        for raw in [0, 1, -1, RAW_START, i64::MAX, i64::MIN] {
            assert_eq!(steered.read(|| raw), raw);
        }
        // Setting the rate it has changes nothing either.
        assert_eq!(steered.set_rate(Rate::ZERO, || RAW_START), RAW_START);
        assert_eq!(steered.read(|| RAW_START + 1), RAW_START + 1);
        assert_eq!(Steered::default().read(|| 7), 7);
    }

    #[test]
    fn a_rate_stays_between_standing_still_and_twice_as_fast() {
        assert_eq!(Rate::from_ppb(0), Rate::ZERO);
        assert_eq!(Rate::default(), Rate::ZERO);
        assert_eq!((MAX_RATE.ppb(), (-MAX_RATE).ppb()), (500_000, -500_000));
        // A step is 0.23 ppb.
        assert_eq!((Rate(1).ppb(), Rate(4).ppb(), Rate(-4).ppb()), (0, 1, -1));
        assert_eq!((Rate::from_ppb(1), Rate::from_ppb(-1)), (Rate(4), Rate(-4)));
        assert_eq!(Rate::from_ppb(25_000).ppb(), 25_000);

        // Twice as fast and standing still are both out of reach.
        assert_eq!(Rate::from_ppb(1_000_000_000), Rate::FASTEST);
        assert_eq!(Rate::from_ppb(i64::MAX), Rate::FASTEST);
        assert_eq!(Rate::from_ppb(-1_000_000_000), Rate::SLOWEST);
        assert_eq!(Rate::from_ppb(i64::MIN), Rate::SLOWEST);
        assert_eq!(-Rate::FASTEST, Rate::SLOWEST);

        // At its fastest, a counter gains all but a step of a count on each
        // raw count.
        let fastest = Steered::new();
        fastest.set_rate(Rate::FASTEST, || 0);
        assert_eq!(fastest.read(|| 1 << 20), (1 << 21) - 1);
        assert_eq!(fastest.read(|| 1 << 32), (1 << 33) - 1);

        // At its slowest, it still gains a count every 2^32, and never loses
        // one.
        let slowest = Steered::new();
        slowest.set_rate(Rate::SLOWEST, || 0);
        let mut last = 0;
        for raw in (0..=1_i64 << 34).step_by(1 << 20) {
            let shown = slowest.read(|| raw);
            assert!(shown >= last, "{shown} after {last}, at {raw}");
            last = shown;
        }
        assert_eq!(last, 4);
        // Nor before its base, where a reader's raw counter should never be.
        assert_eq!((slowest.read(|| -1), slowest.read(|| -(1 << 32)), slowest.read(|| -(1 << 32) - 1)), (-1, -1, -2));
    }

    #[test]
    fn no_fraction_of_a_count_is_lost_as_the_rate_is_set() {
        for rate in [MAX_RATE, -MAX_RATE, Rate::from_ppb(25_000), Rate(1), Rate(-1)] {
            let steered = Steered::new();
            let mut raw = 0_i64;

            steered.set_rate(rate, || 0);
            // A million frames at 60 fps and 10 MHz, more or less: 166667
            // counts each, and up to a dozen more.
            for update in 0..1_000_000 {
                raw += 166_667 + update % 13;
                steered.set_rate(rate, || raw);
            }

            // `raw x (1 + rate)`, to the count: 4.6 hours of it. At a step of
            // rate, the least there is, that's 38 counts gained, and every one
            // of them from fractions that no single frame had a whole count
            // of.
            let exact = i128::from(raw) + ((i128::from(raw) * i128::from(rate.0)) >> FRACTION_BITS);
            assert_eq!(i128::from(steered.read(|| raw)), exact, "{rate:?}");
            if rate == Rate(1) {
                assert_eq!(steered.read(|| raw) - raw, 38);
            }
        }
    }

    /// A servo's first frame at 60 fps, `phase_ns` from its alignment point:
    /// at 60 fps, UTC's whole seconds are on the grid.
    fn first_frame(phase_ns: i64) -> (Steering, Discipline) {
        let mut discipline = Discipline::new();
        let steering = discipline.frame(&Steered::new(), frame_rate(60, 1), DAY_2026_12_09_NS + phase_ns, || 0);

        (steering, discipline)
    }

    #[test]
    fn a_late_frame_speeds_the_counter_up_and_an_early_one_slows_it() {
        assert_eq!(first_frame(0).0, Steering { phase_ns: 0, rate: Rate::ZERO });

        // 100 us over a second is 100 ppm, and a 60th of a second's worth of
        // the integral, 100 us over 4 s squared, is 0.42 ppm more.
        let (late, discipline) = first_frame(100_000);
        assert_eq!(late, Steering { phase_ns: 100_000, rate: Rate::from_ppb(100_417) });
        assert_eq!(discipline.integral(), Rate::from_ppb(417));
        let (early, discipline) = first_frame(-100_000);
        assert_eq!(early, Steering { phase_ns: -100_000, rate: Rate::from_ppb(-100_417) });
        assert_eq!(discipline.integral(), Rate::from_ppb(-417));
        assert!(first_frame(1).0.rate > Rate::ZERO && first_frame(-1).0.rate < Rate::ZERO);

        // No faster than the limit, which half a millisecond reaches; and at
        // the limit, the integral is left where it was.
        assert!(first_frame(490_000).0.rate < MAX_RATE);
        // Half a frame at 60 fps is 8333333.33 ns either way.
        for (phase_ns, limit) in [(500_000, MAX_RATE), (8_333_333, MAX_RATE), (-8_333_333, -MAX_RATE)] {
            let (steering, discipline) = first_frame(phase_ns);
            assert_eq!(steering.rate, limit, "{phase_ns} ns");
            assert_eq!(discipline.integral(), Rate::ZERO, "{phase_ns} ns");
        }

        // By the frame's own grid: at 59.94, that instant is 7.55 ms before a
        // frame (`grid`'s tests).
        let steered = Steered::new();
        let early = Discipline::new().frame(&steered, frame_rate(60000, 1001), DAY_2026_12_09_NS, || 0);
        assert_eq!(early, Steering { phase_ns: -7_550_000, rate: -MAX_RATE });
        assert_eq!(steered.rate(), -MAX_RATE);
    }

    /// From as far off the grid as a frame can be, half a frame late and half
    /// a frame early, on a raw counter 25 ppm slow and one 25 ppm fast.
    #[test]
    fn obs_locks_to_the_grid_and_stays_on_it() {
        for frame_rate in [frame_rate(60, 1), frame_rate(60000, 1001)] {
            // A microsecond short of half a frame, so that the first frame's
            // phase has the sign it's given.
            let furthest_ns = half_period_ns(frame_rate) - 1_000;

            for drift_ppm in [25, -25] {
                for phase_ns in [furthest_ns, -furthest_ns] {
                    let mut obs = Simulation::new(frame_rate, drift_ppm, phase_ns);
                    let case = format!("{frame_rate:?}, {drift_ppm} ppm, from {phase_ns} ns");
                    let frames = obs.run(600);

                    // The first frame is as far off as it was put, to the
                    // few nanoseconds UTC gains before the tick.
                    assert!((frames[0].phase_ns - phase_ns).abs() < 20, "{case}: {:?}", frames[0]);
                    // 10 minutes of them, 36000 at 60 fps, and up to three more
                    // or one fewer: the frame it starts with, the 0.9 of a
                    // frame that UTC gains or loses on the raw counter
                    // meanwhile, and the half that steering put in or took
                    // out.
                    let expected = 600 * i64::from(frame_rate.num()) / i64::from(frame_rate.den());
                    assert!((-1..=3).contains(&(frames.len() as i64 - expected)), "{case}: {} frames", frames.len());

                    // Locked within 20 s, for good, and no sooner than the
                    // limit allows.
                    let locked_ns = locked_after_ns(&frames, RAW_START);
                    assert!(locked_ns <= 20 * NS_PER_S, "{case}: locked after {locked_ns} ns");
                    assert!(locked_ns >= at_the_limit_ns(phase_ns, drift_ppm), "{case}: locked after {locked_ns} ns");

                    // Settled on the grid a minute in, with the integral at
                    // the rate the counter has to keep: the drift, less 0.04
                    // ppm at 60 fps, whose interval is two thirds of a
                    // nanosecond short, and 0.02 ppm at 59.94, a third short.
                    for frame in frames.iter().filter(|frame| frame.raw >= RAW_START + 60 * NS_PER_S / NS_PER_COUNT) {
                        assert!(frame.phase_ns.abs() <= SETTLED_WITHIN_NS, "{case}: {frame:?}");
                    }
                    let kept_ppb = obs.kept_ppb();
                    assert!((kept_ppb.abs() - 25_000).abs() <= 41, "{case}: keeps {kept_ppb} ppb");
                    assert!((obs.discipline.integral().ppb() - kept_ppb).abs() <= 2, "{case}: {:?}", obs.discipline);
                }
            }
        }
    }

    #[test]
    fn obs_locks_again_after_its_video_starts_over() {
        for drift_ppm in [25, -25] {
            let frame_rate = frame_rate(60000, 1001);
            let mut obs = Simulation::new(frame_rate, drift_ppm, 0);

            // Started on the grid, it stays within a lock of it while the
            // integral learns the drift, and settles on it.
            let frames = obs.run(60);
            assert_eq!(locked_after_ns(&frames, RAW_START), 0, "it started on the grid");
            assert!(frames.last().unwrap().phase_ns.abs() <= SETTLED_WITHIN_NS);
            let integral = obs.discipline.integral();

            // Half an interval on: as far off the grid as it can start.
            let restarted = obs.raw;
            obs.restart(obs.interval_ns / 2);
            let frames = obs.run(60);
            assert!(frames[0].phase_ns.abs() > half_period_ns(frame_rate) - 100_000, "{:?}", frames[0]);

            let locked_ns = locked_after_ns(&frames, restarted);
            assert!(locked_ns <= 20 * NS_PER_S, "{drift_ppm} ppm: locked after {locked_ns} ns");
            assert!(locked_ns >= at_the_limit_ns(frames[0].phase_ns, drift_ppm), "{drift_ppm} ppm: {locked_ns} ns");
            assert!(frames.last().unwrap().phase_ns.abs() <= SETTLED_WITHIN_NS);
            // The rate the counter has to keep didn't change.
            assert!((obs.discipline.integral().ppb() - integral.ppb()).abs() <= 2, "{:?}", obs.discipline);
        }
    }

    #[test]
    fn obs_locks_again_after_the_system_clock_steps() {
        let frame_rate = frame_rate(60, 1);
        // 200 ms, which is twelve frames at 60 fps, so the frames stay where
        // they were; 214 ms, as Windows Time slewed out of an operator's PC
        // after a boot (AGENTS.md, "The bitstream contract"), back and forth;
        // and 200 ms and half a frame, the furthest a step can put them.
        let steps_ns = [200_000_000, 214_000_000, -214_000_000, 200_000_000 + half_period_ns(frame_rate)];

        for drift_ppm in [25, -25] {
            let mut obs = Simulation::new(frame_rate, drift_ppm, 0);
            obs.run(60);

            for step_ns in steps_ns {
                let stepped = obs.raw;
                obs.step_utc(step_ns);
                let frames = obs.run(60);

                // The frames are off by what the step is past a whole number
                // of them.
                let moved_ns = position(frame_rate, step_ns).phase_ns;
                let (half_ns, period_ns) = (half_period_ns(frame_rate), 2 * half_period_ns(frame_rate));
                let off_ns = (frames[0].phase_ns - moved_ns + half_ns).rem_euclid(period_ns) - half_ns;
                assert!(off_ns.abs() <= SETTLED_WITHIN_NS + 2, "{drift_ppm} ppm, {step_ns} ns: {off_ns} ns off");

                let locked_ns = locked_after_ns(&frames, stepped);
                assert!(locked_ns <= 20 * NS_PER_S, "{drift_ppm} ppm, {step_ns} ns: locked after {locked_ns} ns");
                assert_eq!(locked_ns == 0, step_ns == 200_000_000, "{drift_ppm} ppm, {step_ns} ns: {locked_ns} ns");
                assert!(frames.last().unwrap().phase_ns.abs() <= SETTLED_WITHIN_NS);
            }
        }
    }

    #[test]
    fn stopping_keeps_what_the_counter_gained_and_steers_no_more() {
        let steered = Steered::new();
        let mut discipline = Discipline::new();

        // A frame 5 ms late at 60 fps: as fast as it goes, from a tenth of a
        // second after the raw counter's zero.
        let steering = discipline.frame(&steered, frame_rate(60, 1), DAY_2026_12_09_NS + 5_000_000, || 1_000_000);
        assert_eq!(steering, Steering { phase_ns: 5_000_000, rate: MAX_RATE });
        // A second later, 10 million counts, it's 500 ppm of them ahead.
        assert_eq!(steered.read(|| 11_000_000), 11_005_000);

        discipline.stop(&steered, || 11_000_000);
        assert_eq!(steered.rate(), Rate::ZERO);
        // Where it was, and as far ahead from there on.
        assert_eq!(steered.read(|| 11_000_000), 11_005_000);
        assert_eq!(steered.read(|| 11_000_001), 11_005_001);
        assert_eq!(steered.read(|| 21_000_000), 21_005_000);
    }

    #[test]
    fn a_raw_counter_that_panics_leaves_the_counter_as_it_was() {
        let steered = Steered::new();
        steered.set_rate(MAX_RATE, || 1_000);
        let before = steered.read(|| 10_001_000);
        assert_eq!(before, 10_006_000);

        let panicked = panic::catch_unwind(AssertUnwindSafe(|| steered.set_rate(-MAX_RATE, || panic!("no reading"))));
        assert!(panicked.is_err());

        // No reader is left waiting, and nothing changed.
        assert_eq!(steered.read(|| 10_001_000), before);
        assert_eq!(steered.rate(), MAX_RATE);
        // It can be steered again.
        assert_eq!(steered.set_rate(Rate::ZERO, || 10_001_000), before);
        assert_eq!(steered.read(|| 10_001_001), before + 1);
    }

    /// Readers on four threads, while a fifth sets the rate back and forth
    /// between the fastest and the slowest there are, and the discipline's
    /// own limits.
    #[test]
    fn a_reading_is_never_less_than_one_that_returned_before_it_began() {
        const READERS: usize = 4;
        const READINGS: u64 = 400_000;
        const UPDATES: u64 = 20_000;
        const RATES: [Rate; 4] = [Rate::FASTEST, Rate::SLOWEST, MAX_RATE, Rate::from_ppb(-500_000)];

        let steered = Steered::new();
        // A raw counter that every reading advances, so that no two readings
        // of it are the same, and a later one is always more.
        let raw = AtomicI64::new(RAW_START);
        let tick = || raw.fetch_add(7, ORDER);
        // The most that any reading that has returned was.
        let returned = AtomicI64::new(i64::MIN);
        let readings = AtomicU64::new(0);
        let done = AtomicBool::new(false);
        // What went backward, if anything did. Whichever thread finds it says
        // so here, and every thread stops, where a panic would leave the
        // others running.
        let backward = Mutex::new(Vec::new());
        let went_backward = |what: String| {
            backward.lock().unwrap().push(what);
            done.store(true, ORDER);
        };

        thread::scope(|scope| {
            for _ in 0..READERS {
                scope.spawn(|| {
                    let mut own = i64::MIN;

                    while !done.load(ORDER) {
                        // Whatever returned this had returned before the
                        // reading below began.
                        let before = returned.load(ORDER);
                        let shown = steered.read(tick);

                        if shown < own {
                            went_backward(format!("{shown} after this thread's own {own}"));
                        }
                        if shown < before {
                            went_backward(format!("{shown} after another thread's {before}"));
                        }
                        own = shown;
                        returned.fetch_max(shown, ORDER);
                        readings.fetch_add(1, ORDER);
                    }
                });
            }

            let mut updates = 0;
            while !done.load(ORDER) && (updates < UPDATES || readings.load(ORDER) < READINGS) {
                let before = returned.load(ORDER);
                let shown = steered.set_rate(RATES[(updates % 4) as usize], tick);

                if shown < before {
                    went_backward(format!("{shown} as the rate was set, after a reading of {before}"));
                }
                returned.fetch_max(shown, ORDER);
                updates += 1;
            }
            done.store(true, ORDER);
        });

        let backward = backward.into_inner().unwrap();
        assert!(backward.is_empty(), "{backward:?}");
        assert!(readings.load(ORDER) >= READINGS);
    }
}
