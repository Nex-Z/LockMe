//! Deterministic signal processing shared by future LockMe front ends.
//! Callers supply elapsed time and accepted BLE samples. This crate has no
//! platform dependencies or authority to decide Windows authentication.

mod evidence;
pub mod group;
pub mod learning;
mod presence;
pub mod protection;

use std::time::Duration;

pub use presence::Presence;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Passive,
    Mixed,
    /// Start away, without assuming a previous sighting of the device.
    LockedReplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Waiting,
    Present,
    Leaving,
    Away,
    Returning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub leave_s: u32,
    pub threshold: i16,
    pub window_s: u32,
    pub hits: usize,
    pub unlock_s: u32,
    pub weak_threshold: i16,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            leave_s: 15,
            threshold: -65,
            window_s: 10,
            hits: 2,
            unlock_s: 3,
            weak_threshold: -80,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyError {
    EmptyWindow,
    CrossedThresholds,
    Busy,
}

impl Policy {
    /// Lowest signal that can bridge a single dip in return evidence.
    /// Use a wider type for the difference between two i16 thresholds.
    fn dip_floor(self) -> i32 {
        let threshold = i32::from(self.threshold);
        threshold - 6.min((threshold - i32::from(self.weak_threshold)) / 2)
    }

    fn validate(self) -> Result<Self, PolicyError> {
        if self.leave_s == 0 || self.window_s == 0 || self.hits == 0 {
            return Err(PolicyError::EmptyWindow);
        }
        if self.weak_threshold >= self.threshold {
            return Err(PolicyError::CrossedThresholds);
        }
        Ok(self)
    }
}

/// All countdowns are in whole seconds. Deadlines use the caller's time origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: Phase,
    pub filtered: Option<i16>,
    pub weak_count: usize,
    pub weak_span_s: u64,
    pub weak_lock: bool,
    pub strong_count: usize,
    pub has_success: bool,
    pub has_failure: bool,
    pub leave_remaining: Option<u64>,
    pub return_remaining: Option<u64>,
    pub unlock_remaining: Option<u64>,
    pub next_deadline: Option<Duration>,
}

impl Snapshot {
    /// Simulated lock state, independent of the actual Windows session.
    pub fn locked(self) -> bool {
        matches!(self.phase, Phase::Away | Phase::Returning)
    }

    pub fn can_retune(self) -> bool {
        self.phase == Phase::Present && self.weak_count == 0
    }
}

#[test]
fn return_dip_uses_half_the_gap_capped_at_six_db() {
    for (weak_threshold, threshold, floor) in [
        (-70, -65, -67),
        (-75, -65, -70),
        (-80, -65, -71),
        (i16::MIN, i16::MAX, i32::from(i16::MAX) - 6),
    ] {
        let policy = Policy {
            weak_threshold,
            threshold,
            ..Policy::default()
        };
        assert_eq!(policy.dip_floor(), floor);
    }
}
