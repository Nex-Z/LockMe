//! Windows connection observations are for departure only. They are never
//! converted into BLE packets or supplied to the return detector.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    /// None means the query failed or the endpoint was missing.
    pub connected: Option<bool>,
    /// Original acquisition time on the same monotonic clock as GroupGuard.
    pub observed_ms: u64,
    /// The host may require a longer delay than the BLE departure policy.
    pub delay_s: u32,
}

// Normal polling takes 3–5 s. A duplicate snapshot, a burst of notifications
// or a long pause must not count as multiple consecutive observations.
const MAX_GAP_MS: u64 = 8_000;
const CONFIRM_MS: u64 = 2_000;

#[derive(Default)]
enum State {
    #[default]
    Waiting,
    Confirming(u64),
    Connected,
    Unknown,
    Leaving(u64),
    Away,
}

#[derive(Default)]
pub(super) struct Tracker {
    state: State,
    last: Option<Link>,
}

impl Tracker {
    pub(super) fn armed(&self) -> bool {
        !matches!(self.state, State::Waiting | State::Confirming(_))
    }
    pub(super) fn connected(&self) -> bool {
        matches!(self.state, State::Connected)
    }
    pub(super) fn away(&self) -> bool {
        matches!(self.state, State::Away)
    }
    pub(super) fn status(&self) -> &'static str {
        match self.state {
            State::Waiting => "连接辅助 · 等待连接",
            State::Confirming(_) => "连接辅助 · 确认连接中",
            State::Connected => "连接辅助 · 已布防",
            State::Unknown => "连接辅助 · 状态未知",
            State::Leaving(_) => "连接辅助 · 确认断开中",
            State::Away => "连接辅助 · 已断开",
        }
    }

    fn interrupt(&mut self) {
        // Keep a previously confirmed device in the Any vote. Losing the
        // ability to query it must not turn another device's exit into a lock.
        self.state = if self.armed() {
            State::Unknown
        } else {
            State::Waiting
        };
    }

    pub(super) fn observe(&mut self, now: u64, sample: Link, leave_s: u32) {
        use State::*;
        let at = sample.observed_ms;
        if now.checked_sub(at).is_none_or(|age| age > MAX_GAP_MS) {
            self.interrupt();
            return;
        }
        if let Some(prev) = self.last {
            if sample == prev {
                return;
            }
            if at <= prev.observed_ms {
                self.interrupt();
                return;
            }
            if at - prev.observed_ms > MAX_GAP_MS {
                self.interrupt();
            }
        }
        self.last = Some(sample);
        let Some(connected) = sample.connected else {
            self.interrupt();
            return;
        };
        let delay_ms = u64::from(leave_s.max(sample.delay_s)) * 1_000;
        self.state = match (&self.state, connected) {
            (Waiting, true) => Confirming(at),
            (Confirming(start), true) if at - start < CONFIRM_MS => Confirming(*start),
            (_, true) => Connected,
            (Waiting | Confirming(_), false) => Waiting,
            (Connected | Unknown, false) => Leaving(at),
            (Leaving(start), false) if at - start < delay_ms => Leaving(*start),
            (Leaving(_) | Away, false) => Away,
        };
    }
}
