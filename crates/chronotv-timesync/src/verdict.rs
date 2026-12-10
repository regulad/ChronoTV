// SPDX-License-Identifier: AGPL-3.0-or-later

//! The check's verdict: why a computer fails it, and what the computer needs.

use crate::state::{MAX_POLL_S, State};

bitflags::bitflags! {
    /// Why a computer fails the check, as bits.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct Problems: u32 {
        /// Nothing is slewing the clock right now.
        const NOT_STEERED = 1 << 0;
        /// w32time doesn't start with Windows.
        const NOT_AUTOMATIC = 1 << 1;
        /// w32time has start triggers.
        const TRIGGERED = 1 << 2;
        /// w32time waits longer than [`MAX_POLL_S`] between polls.
        const POLL_TOO_LONG = 1 << 3;
    }
}

/// What the computer needs, which the plugin's warning says where it fails
/// the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advice {
    /// It passes.
    None,
    /// Windows Time's settings: the installer's Repair fixes them.
    Repair,
    /// Windows Time's settings, which Group Policy sets: IT fixes them.
    Managed,
    /// The settings pass and Windows Time runs, but it hasn't synced yet, so
    /// Repair would change nothing. It steered the clock 19 s to about 90 s
    /// after it started on a working network. If it can't look its server up,
    /// it tries again 15 minutes later (`ResolvePeerBackoffMinutes`), unless
    /// the network changes first; and a network that blocks NTP keeps it from
    /// ever syncing.
    NotSynced,
}

impl Advice {
    /// The advice's name: "none", "repair", "managed" or "not-synced".
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Repair => "repair",
            Self::Managed => "managed",
            Self::NotSynced => "not-synced",
        }
    }
}

/// Empty if the clock is disciplined, else the problems. A clock something
/// other than w32time steers, with w32time stopped, passes: that client's
/// settings aren't ours to judge.
pub fn problems(state: &State) -> Problems {
    let mut problems = Problems::empty();

    if !state.steered {
        problems |= Problems::NOT_STEERED;
    } else if !state.w32time_running {
        return Problems::empty();
    }
    if !state.w32time_automatic {
        problems |= Problems::NOT_AUTOMATIC;
    }
    if state.w32time_triggered {
        problems |= Problems::TRIGGERED;
    }
    if state.poll_s > MAX_POLL_S {
        problems |= Problems::POLL_TOO_LONG;
    }
    problems
}

/// What the computer needs, by its problems and whether Windows Time runs.
pub fn advice(state: &State) -> Advice {
    let problems = problems(state);

    if problems.is_empty() {
        Advice::None
    } else if problems == Problems::NOT_STEERED && state.w32time_running {
        Advice::NotSynced
    } else if state.policy_managed {
        Advice::Managed
    } else {
        Advice::Repair
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_problems_are_what_keeps_a_clock_from_passing() {
        // A standalone Windows as it ships: w32time starts on a trigger,
        // syncs, stops, and polls once a week.
        let stock = State { w32time_triggered: true, poll_s: 604800, ..State::default() };
        // regulad/dotfiles' w32time: resident, polling every 900 s.
        let dotfiles =
            State { steered: true, w32time_running: true, w32time_automatic: true, poll_s: 900, ..State::default() };

        assert_eq!(
            problems(&stock),
            Problems::NOT_STEERED | Problems::TRIGGERED | Problems::NOT_AUTOMATIC | Problems::POLL_TOO_LONG
        );
        assert_eq!(problems(&dotfiles), Problems::empty());

        // Microsoft's high-accuracy profile polls every 64 s.
        let mut s = dotfiles.clone();
        s.poll_s = 64;
        assert_eq!(problems(&s), Problems::empty());

        // The limit itself passes.
        s.poll_s = MAX_POLL_S;
        assert_eq!(problems(&s), Problems::empty());
        s.poll_s = MAX_POLL_S + 1;
        assert_eq!(problems(&s), Problems::POLL_TOO_LONG);

        // Stock w32time caught mid-sync: steering, but it will stop again.
        let mut s = stock.clone();
        s.steered = true;
        s.w32time_running = true;
        assert_eq!(problems(&s), Problems::TRIGGERED | Problems::NOT_AUTOMATIC | Problems::POLL_TOO_LONG);

        // Another client steers, with w32time stopped: its settings aren't
        // ours to judge.
        let mut s = stock.clone();
        s.steered = true;
        assert_eq!(problems(&s), Problems::empty());

        // Nothing steers, however well w32time is set up.
        let mut s = dotfiles.clone();
        s.steered = false;
        assert_eq!(problems(&s), Problems::NOT_STEERED);
    }

    #[test]
    fn the_advice_is_what_the_computer_needs() {
        // After the installer's ApplyClock: set up, running, not steering yet,
        // as the operators' computers were on 2026-12-06.
        let applied = State {
            w32time_running: true,
            w32time_automatic: true,
            poll_s: 64,
            ntp_sources: None,
            offset_us: None,
            ..State::default()
        };
        let mut s = applied.clone();

        // Repair would change nothing, whoever sets the settings.
        assert_eq!(advice(&s), Advice::NotSynced);
        s.policy_managed = true;
        assert_eq!(advice(&s), Advice::NotSynced);

        // Steering: it passes.
        s.steered = true;
        assert_eq!(advice(&s), Advice::None);

        // The settings fail too: those come first.
        let mut s = applied.clone();
        s.poll_s = 604800;
        assert_eq!(advice(&s), Advice::Repair);
        s.policy_managed = true;
        assert_eq!(advice(&s), Advice::Managed);

        // Stopped, though set to start with Windows: Repair starts it.
        let mut s = applied.clone();
        s.w32time_running = false;
        assert_eq!(advice(&s), Advice::Repair);

        assert_eq!(Advice::NotSynced.name(), "not-synced");
    }
}
