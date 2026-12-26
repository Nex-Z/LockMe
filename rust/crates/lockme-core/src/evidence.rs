use super::Policy;
use std::{collections::VecDeque, time::Duration};

const FILTER_WINDOW: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Median {
    recent: VecDeque<(Duration, i16)>,
}

impl Median {
    pub fn clear(&mut self) {
        self.recent.clear();
    }

    pub fn push(&mut self, now: Duration, raw: i16) -> i16 {
        while self
            .recent
            .front()
            .is_some_and(|(at, _)| now - *at > FILTER_WINDOW)
        {
            self.recent.pop_front();
        }
        self.recent.push_back((now, raw));
        if self.recent.len() < 3 {
            return raw;
        }
        let (_, a) = self.recent.pop_front().unwrap();
        let (_, b) = self.recent[0];
        raw.clamp(a.min(b), a.max(b))
    }
}

/// Only shortens an existing confirmation. Never supplies a hit to either
/// Presence or Guard. A new reading always replaces the earlier time credit.
#[derive(Default)]
pub(super) struct ReturnTiming {
    first: Option<(Duration, i16)>,
    previous: Option<(Duration, i16)>,
    pub delay_s: Option<u32>,
}

impl ReturnTiming {
    pub fn observe(
        &mut self,
        stamp: Duration,
        raw: i16,
        filtered: i16,
        policy: Policy,
        hits: usize,
        confirming: bool,
    ) {
        let previous_delay = self.delay_s.take();
        let floor = policy.threshold.max(-65);
        let prev = self.previous.take();
        if hits == 0 {
            self.first = None;
            return;
        }
        // A single dip bridged by StrongEvidence breaks the consecutive
        // pair. It cannot make the second reading sufficient on its own.
        if hits == 1 {
            if raw >= policy.threshold {
                self.first = (raw > floor).then_some((stamp, raw));
                self.previous = self.first;
            }
            return;
        }
        let Some((first, initial)) = self.first else {
            return;
        };
        let span = stamp.saturating_sub(first);
        if raw < floor
            || filtered < floor
            || raw.abs_diff(initial) > 3
            || !(Duration::from_secs(1)..=Duration::from_secs(policy.window_s.into()))
                .contains(&span)
        {
            self.first = None;
            return;
        }
        self.previous = (raw > floor).then_some((stamp, raw));
        let Some((at, dbm)) = prev else { return };
        let gap = stamp.saturating_sub(at);
        if raw.abs_diff(dbm) > 3
            || !(Duration::from_secs(1)..=Duration::from_secs(3)).contains(&gap)
        {
            self.first = None;
            return;
        }
        // A third hit can finish confirmation. If a packet arrives exactly
        // on the timer, keep the existing deadline only while still stable.
        if confirming && gap >= Duration::from_millis(1500) && span >= Duration::from_secs(3) {
            self.delay_s = Some(0);
        } else if raw > floor && filtered > floor {
            let margin = raw.min(dbm).min(filtered) - floor;
            let delay = if margin >= 6 { 1 } else { 2 };
            self.delay_s = if confirming {
                previous_delay.map(|s| s.max(delay))
            } else {
                Some(delay)
            };
        }
    }
}

#[derive(Default)]
pub(super) struct StrongEvidence {
    hits: VecDeque<Duration>,
    dip: Option<Duration>,
}

impl StrongEvidence {
    pub fn count(&self) -> usize {
        self.hits.len()
    }

    pub fn clear(&mut self) {
        self.hits.clear();
        self.dip = None;
    }

    fn window(&self, rules: Policy) -> Duration {
        let normal = Duration::from_secs(rules.window_s.into());
        if self.dip.is_some() {
            normal.min(FILTER_WINDOW)
        } else {
            normal
        }
    }

    pub fn remaining(&self, now: Duration, rules: Policy) -> Option<u64> {
        let first = *self.hits.front()?;
        Some(
            self.window(rules)
                .as_secs()
                .saturating_sub((now - first).as_secs()),
        )
    }

    pub fn expire(&mut self, now: Duration, rules: Policy) {
        let window = self.window(rules);
        while self.hits.front().is_some_and(|at| now - *at > window) {
            self.hits.pop_front();
        }
        if self.hits.is_empty() {
            self.dip = None;
        }
    }

    pub fn observe(&mut self, now: Duration, rules: Policy, raw: i16, filtered: i16) {
        let last = self.hits.back().copied();
        if self.dip.or(last).is_some_and(|at| now <= at) {
            return;
        }
        if raw >= rules.threshold {
            if self.dip.take().is_some() && filtered < rules.threshold {
                self.clear();
            }
            self.hits.push_back(now);
            if self.hits.len() > rules.hits {
                self.hits.pop_front();
            }
        } else if self.count() == 1 && rules.hits > 1 {
            // Bridge one small dip. It never counts as a hit or shifts the deadline.
            if self.dip.is_none()
                && i32::from(raw.min(filtered)) >= rules.dip_floor()
                && now - self.hits[0] <= FILTER_WINDOW
            {
                self.dip = Some(now);
            } else {
                self.clear();
            }
        } else if filtered < rules.threshold {
            self.clear();
        }
    }
}
