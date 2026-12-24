//! Deterministic signal processing shared by future LockMe front ends.
//! Callers supply elapsed time and accepted BLE samples. This crate has no
//! platform dependencies or authority to decide Windows authentication.

mod evidence;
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
