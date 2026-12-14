//! The waiting and back-off rules shared by every lock.

use std::collections::VecDeque;

use crate::types::LockMode;

/// An app that never stops moving a value must not postpone the fix forever.
const MAX_WAIT_MS: u64 = 1_000;
/// Aggressive locks correct at most this often once an app is fighting them.
const FIGHT_GAP_MS: u64 = 500;
/// Contested periods this close together count as "in a row".
const STREAK_GAP_MS: u64 = 60_000;
const STREAK_LIMIT: u32 = 3;

#[derive(Clone, Copy, Debug)]
pub struct GuardConfig {
    pub wait_ms: u64,
    pub max_reverts: usize,
    pub window_ms: u64,
    pub back_off_ms: u64,
    pub mode: LockMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Normal,
    Contested {
        until: u64,
    },
    /// Three contested periods in a row: wait for the situation to change.
    Parked,
    Fighting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Revert,
    /// Aggressive lock is being fought. `started` is true the first time.
    RevertFighting {
        started: bool,
    },
    BackOff,
}

#[derive(Debug)]
pub struct RevertGuard {
    /// (first change, when to check)
    pending: Option<(u64, u64)>,
    reverts: VecDeque<u64>,
    phase: Phase,
    streak: u32,
    contest_ended: Option<u64>,
}

impl Default for RevertGuard {
    fn default() -> Self {
        Self {
            pending: None,
            reverts: VecDeque::new(),
            phase: Phase::Normal,
            streak: 0,
            contest_ended: None,
        }
    }
}

impl RevertGuard {
    /// Something changed. Restarts the settling wait.
    pub fn on_change(&mut self, now: u64, cfg: &GuardConfig) {
        if self.contested() {
            return;
        }
        let first = self.pending.map_or(now, |(first, _)| first);
        let mut due = (now + cfg.wait_ms).min(first + MAX_WAIT_MS.max(cfg.wait_ms));
        if self.phase == Phase::Fighting {
            if let Some(last) = self.reverts.back() {
                due = due.max(last + FIGHT_GAP_MS);
            }
        }
        self.pending = Some((first, due));
    }

    /// Schedules a check at an exact time, replacing any earlier one.
    pub fn check_at(&mut self, now: u64, due: u64) {
        if !self.contested() {
            self.pending = Some((now, due));
        }
    }

    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }

    pub fn contested(&self) -> bool {
        matches!(self.phase, Phase::Contested { .. } | Phase::Parked)
    }

    pub fn parked(&self) -> bool {
        self.phase == Phase::Parked
    }

    pub fn fighting(&self) -> bool {
        self.phase == Phase::Fighting
    }

    pub fn next_deadline(&self, cfg: &GuardConfig) -> Option<u64> {
        let phase = match self.phase {
            Phase::Contested { until } => Some(until),
            Phase::Fighting => self.reverts.back().map(|t| t + cfg.window_ms),
            _ => None,
        };
        let pending = self.pending.map(|(_, due)| due);
        [phase, pending].into_iter().flatten().min()
    }

    /// Returns true when the caller should read the real value now and, if it
    /// drifted, ask for a `verdict`.
    pub fn poll(&mut self, now: u64, cfg: &GuardConfig) -> bool {
        match self.phase {
            Phase::Contested { until } if now >= until => {
                self.phase = Phase::Normal;
                self.contest_ended = Some(now);
                self.pending = None;
                return true;
            }
            Phase::Contested { .. } | Phase::Parked => return false,
            Phase::Fighting => {
                let quiet = self
                    .reverts
                    .back()
                    .is_none_or(|last| now >= last + cfg.window_ms);
                if quiet {
                    self.phase = Phase::Normal;
                    self.reverts.clear();
                }
            }
            Phase::Normal => {}
        }
        match self.pending {
            Some((_, due)) if now >= due => {
                self.pending = None;
                true
            }
            _ => false,
        }
    }

    fn forget_old(&mut self, now: u64, cfg: &GuardConfig) {
        let old = |t: &u64| now.saturating_sub(*t) >= cfg.window_ms;
        while self.reverts.front().is_some_and(old) {
            self.reverts.pop_front();
        }
    }

    /// A value is about to be set after a device change. Not a fight, but it
    /// counts toward the same limit. False when the limit is reached.
    pub fn count_quiet(&mut self, now: u64, cfg: &GuardConfig) -> bool {
        self.forget_old(now, cfg);
        let room = self.reverts.len() < cfg.max_reverts;
        if room {
            self.reverts.push_back(now);
        }
        room
    }

    /// The value drifted and the caller wants to put it back.
    pub fn verdict(&mut self, now: u64, cfg: &GuardConfig) -> Verdict {
        self.forget_old(now, cfg);
        if self.reverts.len() < cfg.max_reverts {
            self.reverts.push_back(now);
            return if self.phase == Phase::Fighting {
                Verdict::RevertFighting { started: false }
            } else {
                Verdict::Revert
            };
        }
        if cfg.mode == LockMode::Aggressive {
            let started = self.phase != Phase::Fighting;
            self.phase = Phase::Fighting;
            self.reverts.pop_front();
            self.reverts.push_back(now);
            return Verdict::RevertFighting { started };
        }
        let in_a_row = self
            .contest_ended
            .is_some_and(|end| now.saturating_sub(end) <= STREAK_GAP_MS);
        self.streak = if in_a_row { self.streak + 1 } else { 1 };
        self.reverts.clear();
        self.pending = None;
        self.phase = if self.streak >= STREAK_LIMIT {
            Phase::Parked
        } else {
            Phase::Contested {
                until: now + cfg.back_off_ms,
            }
        };
        Verdict::BackOff
    }

    /// The user acted, or whoever was fighting left. Start fresh.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(mode: LockMode) -> GuardConfig {
        GuardConfig {
            wait_ms: 150,
            max_reverts: 5,
            window_ms: 10_000,
            back_off_ms: 60_000,
            mode,
        }
    }

    #[test]
    fn waits_for_a_ramp_to_end() {
        let c = cfg(LockMode::Normal);
        let mut g = RevertGuard::default();
        g.on_change(0, &c);
        g.on_change(100, &c);
        assert!(!g.poll(150, &c));
        assert!(g.poll(250, &c));
        assert_eq!(g.next_deadline(&c), None);
    }

    #[test]
    fn an_endless_ramp_is_still_checked() {
        let c = cfg(LockMode::Normal);
        let mut g = RevertGuard::default();
        for t in (0..=1_000).step_by(50) {
            g.on_change(t, &c);
        }
        assert!(g.poll(1_000, &c));
    }

    #[test]
    fn sixth_attempt_in_the_window_backs_off() {
        let c = cfg(LockMode::Normal);
        let mut g = RevertGuard::default();
        for t in 0..5 {
            assert_eq!(g.verdict(t * 1_000, &c), Verdict::Revert);
        }
        assert_eq!(g.verdict(5_000, &c), Verdict::BackOff);
        assert!(g.contested());
        assert!(!g.poll(64_999, &c));
        assert!(g.poll(65_000, &c));
        assert!(!g.contested());
    }

    #[test]
    fn slow_changes_never_back_off() {
        let c = cfg(LockMode::Normal);
        let mut g = RevertGuard::default();
        for t in 0..50 {
            assert_eq!(g.verdict(t * 2_001, &c), Verdict::Revert);
        }
    }

    #[test]
    fn three_contests_in_a_row_park_the_lock() {
        let c = cfg(LockMode::Normal);
        let mut g = RevertGuard::default();
        let mut now = 0;
        for round in 1..=3 {
            while g.verdict(now, &c) != Verdict::BackOff {
                now += 200;
            }
            assert_eq!(g.parked(), round == 3);
            if round < 3 {
                now = g.next_deadline(&c).unwrap();
                assert!(g.poll(now, &c));
            }
        }
        assert_eq!(g.next_deadline(&c), None);
        g.reset();
        assert!(!g.contested());
    }

    #[test]
    fn contests_far_apart_do_not_park() {
        let c = cfg(LockMode::Normal);
        let mut g = RevertGuard::default();
        let mut now = 0;
        for _ in 0..6 {
            while g.verdict(now, &c) != Verdict::BackOff {
                now += 200;
            }
            assert!(!g.parked());
            now = g.next_deadline(&c).unwrap();
            assert!(g.poll(now, &c));
            now += 120_000;
        }
    }

    #[test]
    fn aggressive_keeps_fighting_at_a_capped_rate() {
        let c = cfg(LockMode::Aggressive);
        let mut g = RevertGuard::default();
        let (mut now, mut reverts, mut starts) = (0, 0, 0);
        while now < 60_000 {
            g.on_change(now, &c);
            now += 10;
            if g.poll(now, &c) {
                reverts += 1;
                if let Verdict::RevertFighting { started: true } = g.verdict(now, &c) {
                    starts += 1;
                }
            }
        }
        assert_eq!(starts, 1);
        assert!(g.fighting() && !g.contested());
        assert!((50..=125).contains(&reverts), "{reverts} reverts");
        let calm = g.next_deadline(&c).unwrap().max(now + c.window_ms);
        g.cancel_pending();
        g.poll(calm, &c);
        assert!(!g.fighting());
    }
}
