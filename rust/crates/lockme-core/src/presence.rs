use super::{
    Mode, Phase, Policy, PolicyError, Snapshot,
    evidence::{Median, ReturnTiming, StrongEvidence},
};
use std::{collections::VecDeque, time::Duration};

const WEAK_WINDOW: Duration = Duration::from_secs(20);
const WEAK_HITS: usize = 3;
const WEAK_SPAN_S: u64 = 10;

fn seconds(n: u32) -> Duration {
    Duration::from_secs(n.into())
}

pub struct Presence {
    policy: Policy,
    mode: Mode,
    phase: Phase,
    clock: Option<Duration>,
    last_evidence: Option<Duration>,
    last_ble: Option<Duration>,
    last_probe: Option<Duration>,
    last_success: Option<Duration>,
    has_failure: bool,
    weak: VecDeque<Duration>,
    weak_lock: bool,
    strong: StrongEvidence,
    median: Median,
    filtered: Option<i16>,
    confirmation_start: Option<Duration>,
    timing: ReturnTiming,
    accelerated: bool,
    leave_remaining: Option<u64>,
}

impl Presence {
    /// Resume only a completed simulated departure. Never restore hits or OS authorization.
    pub fn resume(policy: Policy, mode: Mode, away: bool) -> Result<Self, PolicyError> {
        let mut detector = Self::new(policy, mode)?;
        if away {
            detector.phase = Phase::Away;
        }
        Ok(detector)
    }

    pub fn new(policy: Policy, mode: Mode) -> Result<Self, PolicyError> {
        Ok(Self {
            policy: policy.validate()?,
            mode,
            phase: if mode == Mode::LockedReplay {
                Phase::Away
            } else {
                Phase::Waiting
            },
            clock: None,
            last_evidence: None,
            last_ble: None,
            last_probe: None,
            last_success: None,
            has_failure: false,
            weak: VecDeque::new(),
            weak_lock: false,
            strong: StrongEvidence::default(),
            median: Median::default(),
            filtered: None,
            confirmation_start: None,
            timing: ReturnTiming::default(),
            accelerated: false,
            leave_remaining: None,
        })
    }

    pub fn retune(&mut self, policy: Policy) -> Result<(), PolicyError> {
        if !self.snapshot().can_retune() {
            return Err(PolicyError::Busy);
        }
        self.policy = policy.validate()?;
        Ok(())
    }

    fn weak_span_s(&self) -> u64 {
        self.weak
            .back()
            .zip(self.weak.front())
            .map_or(0, |(last, first)| (*last - *first).as_secs())
    }

    fn ready(&self) -> bool {
        self.strong.count() >= self.policy.hits
            && self.filtered.is_some_and(|v| v >= self.policy.threshold)
            && (self.mode != Mode::Mixed || self.last_success.is_some())
    }

    /// True only on the transition that used a shorter confirmation.
    pub fn accelerated(&self) -> bool {
        self.accelerated
    }

    fn wait_s(&self) -> u32 {
        self.timing.delay_s.unwrap_or(self.policy.unlock_s)
    }

    pub fn snapshot(&self) -> Snapshot {
        let now = self.clock.unwrap_or_default();
        let next_deadline = if let Some(start) = self.confirmation_start {
            start.checked_add(seconds(self.wait_s()))
        } else if self.leave_remaining.is_some_and(|s| s > 0) {
            self.last_evidence
                .and_then(|at| at.checked_add(seconds(self.policy.leave_s)))
        } else {
            None
        };
        Snapshot {
            phase: self.phase,
            filtered: self.filtered,
            weak_count: self.weak.len(),
            weak_span_s: self.weak_span_s(),
            weak_lock: self.weak_lock,
            strong_count: self.strong.count(),
            has_success: self.last_success.is_some(),
            has_failure: self.has_failure,
            leave_remaining: self.leave_remaining,
            return_remaining: self.strong.remaining(now, self.policy),
            unlock_remaining: self
                .confirmation_start
                .map(|at| u64::from(self.wait_s()).saturating_sub((now - at).as_secs())),
            next_deadline,
        }
    }

    /// Opt in only for an owned desktop lock. Packet and arrival times must
    /// share the same clock. Queued readings get the ordinary confirmation.
    pub fn advance_adaptive(&mut self, now: Duration, sample: Option<(Duration, i16)>) -> Snapshot {
        let adaptive = self.mode == Mode::Passive
            && self.policy.hits == 2
            && self.policy.unlock_s == 3
            && sample.is_none_or(|(at, _)| {
                now.checked_sub(at)
                    .is_some_and(|age| age <= Duration::from_millis(250))
            });
        self.step(now, sample, None, adaptive)
    }

    /// Pass neither input for a timer tick. Out-of-order events are ignored.
    /// Each source can contribute once at a given timestamp.
    pub fn advance(&mut self, now: Duration, rssi: Option<i16>, probe: Option<bool>) -> Snapshot {
        self.step(now, rssi.map(|r| (now, r)), probe, false)
    }

    fn step(
        &mut self,
        now: Duration,
        sample: Option<(Duration, i16)>,
        probe: Option<bool>,
        adaptive: bool,
    ) -> Snapshot {
        self.accelerated = false;
        if self.clock.is_some_and(|prev| now < prev) {
            return self.snapshot();
        }
        self.clock = Some(now);
        self.expire(now);
        let raw = sample
            .map(|(_, v)| v)
            .filter(|v| (-126..=20).contains(v) && self.last_ble != Some(now));
        if !adaptive || (sample.is_some() && raw.is_none()) {
            self.timing = ReturnTiming::default();
        }
        if let Some(dbm) = raw {
            self.last_ble = Some(now);
            self.filtered = Some(self.median.push(now, dbm));
        }
        let probe = probe.filter(|_| self.mode == Mode::Mixed && self.last_probe != Some(now));
        if let Some(ok) = probe {
            self.last_probe = Some(now);
            self.last_success = ok.then_some(now);
        }
        if raw.is_some() || probe == Some(true) {
            self.last_evidence = Some(now);
            self.has_failure = false;
        } else if probe == Some(false) && self.last_evidence.is_some_and(|last| now > last) {
            self.has_failure = true;
        }

        if let Some(last) = self.last_evidence {
            let away = matches!(self.phase, Phase::Away | Phase::Returning);
            let stamp = sample.filter(|_| adaptive).map(|(t, _)| t);
            if !away || self.check_return(now, raw, stamp) {
                self.check_departure(now, now - last, raw, away);
            }
        }
        self.snapshot()
    }

    fn expire(&mut self, now: Duration) {
        if self
            .last_success
            .is_some_and(|at| now - at > seconds(self.policy.window_s))
        {
            self.last_success = None;
        }
        while self.weak.front().is_some_and(|at| now - *at > WEAK_WINDOW) {
            self.weak.pop_front();
        }
        self.strong.expire(now, self.policy);
        // A new packet cannot repair a gap during confirmation.
        if self.strong.count() == 0 || (self.confirmation_start.is_some() && !self.ready()) {
            self.confirmation_start = None;
            self.timing = ReturnTiming::default();
        }
    }

    fn check_return(&mut self, now: Duration, raw: Option<i16>, stamp: Option<Duration>) -> bool {
        if let (Some(dbm), Some(filtered)) = (raw, self.filtered) {
            self.strong.observe(now, self.policy, dbm, filtered);
            if let Some(at) = stamp {
                self.timing.observe(
                    at,
                    dbm,
                    filtered,
                    self.policy,
                    self.strong.count(),
                    self.confirmation_start.is_some(),
                );
            }
        }
        self.phase = if self.strong.count() == 0 {
            Phase::Away
        } else {
            Phase::Returning
        };
        if !self.ready() {
            self.confirmation_start = None;
            return false;
        }
        let start = *self.confirmation_start.get_or_insert(now);
        if now - start < seconds(self.wait_s()) {
            return false;
        }
        self.accelerated = now - start < seconds(self.policy.unlock_s);
        self.timing = ReturnTiming::default();
        self.confirmation_start = None;
        self.strong.clear();
        true
    }

    fn check_departure(
        &mut self,
        now: Duration,
        silence: Duration,
        raw: Option<i16>,
        just_returned: bool,
    ) {
        let threshold = self.policy.weak_threshold;
        if !just_returned && let Some(dbm) = raw {
            if dbm <= threshold {
                self.weak.push_back(now);
            } else if self.filtered.is_some_and(|v| v > threshold) {
                self.weak.clear();
            }
        }
        let remaining = u64::from(self.policy.leave_s).saturating_sub(silence.as_secs());
        self.weak_lock = raw.is_some_and(|v| v <= threshold)
            && self.filtered.is_some_and(|v| v <= threshold)
            && self.weak.len() >= WEAK_HITS
            && self.weak_span_s() >= WEAK_SPAN_S;
        if self.weak_lock || (remaining == 0 && (self.mode != Mode::Mixed || self.has_failure)) {
            self.phase = Phase::Away;
            self.leave_remaining = None;
            self.weak.clear();
            if !self.weak_lock {
                self.median.clear();
            }
        } else {
            self.leave_remaining = Some(remaining);
            self.phase = if self.weak.len() >= 2 || silence >= seconds(self.policy.leave_s) / 2 {
                Phase::Leaving
            } else {
                Phase::Present
            };
        }
    }
}
