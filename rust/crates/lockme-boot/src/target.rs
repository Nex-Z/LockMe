use crate::binding::Target;
use lockme_core::{Mode, Phase, Policy, Presence};

use sha2::{Digest, Sha256};
use std::time::Duration;

pub const PER_MS: i64 = 10_000; // FILETIME and WinRT DateTime use 100 ns intervals.
pub const TTL_MS: u64 = 5_000;
const TTL: i64 = TTL_MS as i64 * PER_MS;

pub struct Detector {
    target: Target,
    presence: Presence,
    since: i64,
    clock: i64,
    last: Option<i64>,
    raw: i16,
    pub samples: u32,
}

impl Detector {
    fn away(rules: Policy) -> Presence {
        Presence::new(rules, Mode::LockedReplay).expect("validated policy")
    }

    pub fn new(target: Target) -> Self {
        Self {
            presence: Self::away(target.rules),
            target,
            since: i64::MAX,
            clock: 0,
            last: None,
            raw: -127,
            samples: 0,
        }
    }

    pub fn begin(&mut self, since: i64) {
        self.since = since;
    }
    pub fn threshold(&self) -> i16 {
        self.target.rules.threshold
    }
    pub fn near(&self) -> bool {
        self.presence.snapshot().phase == Phase::Present
    }

    pub fn fresh(&self, now: i64) -> Option<i64> {
        let last = self.last?;
        (self.near()
            && self.raw >= self.threshold()
            && self.presence.snapshot().filtered? >= self.threshold()
            && (0..TTL).contains(&now.checked_sub(last)?))
        .then_some(last)
    }

    fn recheck(&mut self, now: i64) {
        if self.target.enrollment.is_some() && self.near() && self.fresh(now).is_none() {
            self.presence = Self::away(self.target.rules);
        }
    }

    fn elapsed(&self, time: i64) -> Duration {
        let ticks = time.saturating_sub(self.since).max(0) as u64;
        Duration::from_nanos(ticks.saturating_mul(100))
    }

    pub fn observe(&mut self, address: u64, dbm: i16, stamp: i64, now: i64) {
        if (self.near() && self.target.enrollment.is_none())
            || stamp < self.since
            || stamp < self.clock
            || stamp <= 0
            || stamp > now
            || now - stamp > TTL
            || self
                .last
                .is_some_and(|last| stamp.saturating_sub(last) < 1000 * PER_MS)
            || !(-126..=20).contains(&dbm)
            || !(1..0xffff_ffff_ffff).contains(&address)
        {
            return;
        }
        let id: [u8; 32] = Sha256::digest(address.to_le_bytes()).into();
        if !self.target.ids.contains(&id) {
            return;
        }
        self.recheck(now);
        self.clock = stamp;
        self.last = Some(stamp);
        self.raw = dbm;
        self.samples += 1;
        self.presence.advance(self.elapsed(stamp), Some(dbm), None);
        self.recheck(now);
    }

    pub fn tick(&mut self, now: i64) {
        // Don't move the detector's clock ahead of callbacks unless a hold is due.
        let elapsed = self.elapsed(now);
        if !self.near()
            && self
                .presence
                .snapshot()
                .next_deadline
                .is_some_and(|due| due <= elapsed)
        {
            self.clock = now;
            self.presence.advance(elapsed, None, None);
        }
        self.recheck(now);
    }
}
