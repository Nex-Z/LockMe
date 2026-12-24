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
            let threshold = i32::from(rules.threshold);
            let floor = threshold - 6.min((threshold - i32::from(rules.weak_threshold)) / 2);
            if self.dip.is_none()
                && i32::from(raw.min(filtered)) >= floor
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
