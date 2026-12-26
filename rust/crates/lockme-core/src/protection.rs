//! Physical-console lock coordinator. Time is monotonic, in milliseconds.
//! No Windows calls or authorization material belong in this state machine.
use crate::{Phase, Policy, Snapshot, evidence::StrongEvidence};
use std::time::Duration;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Behavior {
    #[default]
    Simulate,
    Lock,
    Active,
    Wake,
    UnlockActive,
    UnlockWake,
}
impl Behavior {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "simulate" => Self::Simulate,
            "lock" => Self::Lock,
            "active" => Self::Active,
            "wake" => Self::Wake,
            "unlock" => Self::UnlockActive,
            "unlockwake" => Self::UnlockWake,
            _ => return None,
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Simulate => "simulate",
            Self::Lock => "lock",
            Self::Active => "active",
            Self::Wake => "wake",
            Self::UnlockActive => "unlock",
            Self::UnlockWake => "unlockwake",
        }
    }
    pub fn automatic(self) -> bool {
        matches!(self, Self::Active | Self::Wake) || self.unlock_only()
    }
    pub fn unlock_only(self) -> bool {
        matches!(self, Self::UnlockActive | Self::UnlockWake)
    }
    pub fn locks(self) -> bool {
        matches!(self, Self::Lock | Self::Active | Self::Wake)
    }
    pub fn needs_lit_display(self) -> bool {
        matches!(self, Self::Wake | Self::UnlockWake)
    }
}
#[derive(Debug, Default, Clone, Copy)]
pub struct Console {
    pub locked: Option<bool>, // None includes remote and unknown
    pub idle: Option<u32>,
    pub display: Option<bool>,
}
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Action {
    None,
    Lock,
    Request { wake: bool },
}
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
enum Screen {
    #[default]
    Unknown,
    Lit,
    Dark,
    AfterWake(u64),
}
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
enum State {
    #[default]
    Waiting,
    Armed,
    Idle(u64),
    Requested(u64),
    // Last observed unlocked console after qualifying BLE presence.
    Monitoring(u64),
    AwaitingNotice(u64),
    OwnLock(Screen),
    Manual,
}
#[derive(Default)]
pub struct Guard {
    mode: Behavior,
    state: State,
    signal: RadioEvidence,
    departed: bool,
    status: Option<&'static str>,
}

/// One radio identity. Never merge measurements from different devices.
#[derive(Default)]
pub(super) struct RadioEvidence {
    strong: StrongEvidence,
    latest: Option<u64>,
}
impl Guard {
    pub fn start(mode: Behavior) -> Self {
        Self {
            mode,
            ..Default::default()
        }
    }
    pub fn armed(&self) -> bool {
        matches!(self.state, State::Armed | State::Monitoring(_))
    }
    pub(super) fn waiting(&self) -> bool {
        self.state == State::Waiting
    }
    pub(super) fn owns_lock(&self) -> bool {
        matches!(self.state, State::OwnLock(_))
    }
    pub(super) fn needs_lit_display(&self) -> bool {
        self.mode.needs_lit_display()
    }
    pub(super) fn unlock_only(&self) -> bool {
        self.mode.unlock_only()
    }
    pub(super) fn locks(&self) -> bool {
        self.mode.locks()
    }
    /// Permission to vary BLE timing only. Session and wake checks still
    /// run in tick(), including the requirement for a new post-wake packet.
    pub fn adaptive_return(&self) -> bool {
        matches!(
            (self.mode, self.state),
            (Behavior::Active | Behavior::UnlockActive, State::OwnLock(_))
                | (
                    Behavior::Wake | Behavior::UnlockWake,
                    State::OwnLock(Screen::Lit | Screen::AfterWake(_))
                )
        )
    }
    pub fn status(&self) -> &'static str {
        self.status.unwrap_or(if self.mode == Behavior::Simulate {
            "仅模拟"
        } else {
            "等待新信号确认在场"
        })
    }
    fn change(&mut self, state: State, status: &'static str) {
        self.state = state;
        self.status = Some(status)
    }
    fn clear(&mut self) {
        self.signal.clear();
    }
    pub fn reset(&mut self) {
        *self = Self::start(self.mode)
    }
    pub fn fail(&mut self) {
        self.clear();
        self.change(State::Waiting, "请求失败，等待再次确认在场")
    }
    pub fn session(&mut self, now: u64, console: Console) {
        self.clear();
        if console.locked == Some(false) {
            self.reset();
            return;
        }
        let recent = |at| now.checked_sub(at).is_some_and(|age| age < 5000);
        let confirmed = match self.state {
            State::Requested(at) => recent(at) && matches!(console.idle, Some(15000..)),
            State::Monitoring(at) | State::AwaitingNotice(at) => {
                self.unlock_only()
                    && recent(at)
                    && console.idle.is_some()
                    && (!self.needs_lit_display() || console.display.is_some())
            }
            _ => false,
        };
        if console.locked != Some(true) || !self.mode.automatic() || !confirmed {
            self.change(State::Manual, "非本轮锁定或确认失效，请手动登录");
            return;
        }
        let screen = match console.display {
            Some(true) => Screen::Lit,
            Some(false) => Screen::Dark,
            None => Screen::Unknown,
        };
        self.change(
            State::OwnLock(screen),
            if self.needs_lit_display() && screen != Screen::Lit {
                "已锁定，等待手动亮屏"
            } else if self.unlock_only() {
                "Windows 已锁定，等待设备离开并返回"
            } else {
                "已锁定，等待设备返回"
            },
        );
    }
    pub fn display(&mut self, now: u64, console: Console) {
        if !self.needs_lit_display() || console.locked != Some(true) {
            return;
        }
        let State::OwnLock(prev) = self.state else {
            return;
        };
        let (next, text) = match console.display {
            None => (Screen::Unknown, "屏幕状态未知，请手动登录"),
            Some(false) => (Screen::Dark, "等待手动亮屏"),
            Some(true) if prev == Screen::Dark && matches!(console.idle, Some(0..=2000)) => {
                (Screen::AfterWake(now), "手动亮屏，等待新信号")
            }
            Some(true) if prev == Screen::Dark => (Screen::Unknown, "自动亮屏，等待下次手动亮屏"),
            _ => return,
        };
        if matches!(next, Screen::AfterWake(_)) {
            self.signal.invalidate_latest()
        }
        self.change(State::OwnLock(next), text)
    }
    pub fn observe(&mut self, now: u64, rules: Policy, s: Snapshot, raw: Option<i16>) {
        self.observe_delayed(now, rules, s, raw, 0);
    }
    /// Queueing time counts against freshness. A timer tick must never
    /// renew the most recent packet or disguise a weaker measurement.
    pub fn observe_delayed(
        &mut self,
        now: u64,
        rules: Policy,
        s: Snapshot,
        raw: Option<i16>,
        age_ms: u64,
    ) {
        self.signal.observe_delayed(now, rules, s, raw, age_ms);
    }
    pub fn near(&self, now: u64, rules: Policy, s: Snapshot) -> bool {
        self.signal.near_stamp(now, rules, s).is_some()
    }
}

impl RadioEvidence {
    pub(super) fn invalidate_latest(&mut self) {
        self.latest = None;
    }
    pub(super) fn clear(&mut self) {
        self.strong.clear();
        self.latest = None;
    }
    pub(super) fn observe_delayed(
        &mut self,
        now: u64,
        rules: Policy,
        s: Snapshot,
        raw: Option<i16>,
        age_ms: u64,
    ) {
        if !matches!(s.phase, Phase::Present | Phase::Returning) {
            self.clear();
            return;
        }
        let rules = Policy {
            hits: rules.hits.max(2),
            ..rules
        };
        let t = Duration::from_millis(now);
        self.strong.expire(t, rules);
        if let (Some(v), Some(m)) = (raw, s.filtered) {
            let Some(stamp) = now.checked_sub(age_ms).filter(|_| age_ms <= 5000) else {
                self.clear();
                return;
            };
            if v <= rules.weak_threshold {
                self.clear();
                return;
            }
            self.strong
                .observe(Duration::from_millis(stamp), rules, v, m);
            self.latest = (v >= rules.threshold).then_some(stamp);
        }
    }
    pub(super) fn near_stamp(&self, now: u64, rules: Policy, s: Snapshot) -> Option<u64> {
        let stamp = self.latest?;
        (s.phase == Phase::Present
            && self.strong.count() >= rules.hits.max(2)
            && s.filtered.is_some_and(|m| m >= rules.threshold)
            && now.checked_sub(stamp).is_some_and(|d| d < 6000))
        .then_some(stamp)
    }
}

impl Guard {
    pub fn tick(&mut self, now: u64, c: Console, away: bool, near: bool) -> Action {
        // Single-device callers supply presence and departure separately.
        // GroupGuard instead verifies the complete departure/return proof
        // for each individual device before calling tick_with_stamp.
        let near = if self.unlock_only() {
            if c.locked == Some(false) {
                self.departed = self.armed() && !near && (away || self.departed);
                near && !away
            } else {
                self.departed |= self.owns_lock() && away;
                near && self.departed
            }
        } else {
            near
        };
        self.tick_with_stamp(now, c, away, near, self.signal.latest)
    }
    pub(super) fn tick_with_stamp(
        &mut self,
        now: u64,
        c: Console,
        away: bool,
        near: bool,
        latest: Option<u64>,
    ) -> Action {
        use Action::*;
        if self.mode == Behavior::Simulate {
            return None;
        }
        let Some(locked) = c.locked else {
            self.reset();
            return None;
        };
        if let State::Requested(at) = self.state {
            if !away || near || now.checked_sub(at).is_none_or(|d| d >= 5000) {
                self.fail()
            }
            return None;
        }
        if locked {
            // A poll can precede the actual WTS notification. Freeze the
            // previous desk timestamp; polling cannot extend this interval.
            if let State::Monitoring(at) | State::AwaitingNotice(at) = self.state
                && now.checked_sub(at).is_some_and(|age| age < 5000)
            {
                self.change(State::AwaitingNotice(at), "等待 Windows 确认锁定");
                return None;
            }
            let State::OwnLock(screen) = self.state else {
                self.change(State::Manual, "Windows 已锁定，请手动登录");
                return None;
            };
            if self.needs_lit_display() {
                if c.display != Some(true) {
                    self.display(now, c);
                    return None;
                }
                match screen {
                    Screen::Lit => {}
                    Screen::AfterWake(at) => {
                        if now.checked_sub(at).is_none_or(|d| d > 8000) {
                            self.change(
                                State::OwnLock(Screen::Unknown),
                                "确认超时，等待再次手动亮屏",
                            );
                            return None;
                        }
                        if latest.is_none_or(|sample| sample < at) {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            if near && !away && self.mode.automatic() {
                self.change(State::Manual, "等待 Windows 验证，本轮不再重试");
                return Request {
                    wake: !self.needs_lit_display(),
                };
            }
            return None;
        }
        if matches!(
            self.state,
            State::Manual | State::OwnLock(_) | State::AwaitingNotice(_)
        ) {
            self.reset();
            return None;
        }
        if !self.mode.locks() {
            if c.idle.is_none() {
                self.reset();
            } else if near || self.armed() {
                self.change(State::Monitoring(now), "仅自动解锁 · 等待 Windows 锁定");
            }
            return None;
        }
        if !away {
            if matches!(self.state, State::Idle(_)) {
                self.reset()
            }
            if near && self.state == State::Waiting {
                self.change(State::Armed, "保护中 · 离开且空闲 15 秒后锁定")
            }
            return None;
        }
        if !matches!(self.state, State::Armed | State::Idle(_)) {
            return None;
        }
        let idle = c.idle.unwrap_or_default() as u64;
        if near
            || idle < 3000
            || matches!(self.state,State::Idle(at) if now.checked_sub(at).is_none_or(|d|d>15000||idle<=d+1000))
        {
            self.change(State::Waiting, "已取消本次离开，等待设备返回");
            return None;
        }
        if idle < 15000 {
            if self.state == State::Armed {
                self.change(State::Idle(now), "等待空闲满 15 秒，操作电脑将取消")
            }
            return None;
        }
        self.change(State::Requested(now), "等待 Windows 确认锁屏");
        Lock
    }
}
