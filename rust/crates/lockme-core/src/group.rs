//! Independent BLE evidence per selected device, one physical console owner.
//! The host supplies a full snapshot each tick, including silent devices.
use crate::{
    Phase, Policy, Snapshot,
    protection::{Action, Behavior, Console, Guard, RadioEvidence},
};
use std::collections::BTreeMap;

mod link;
pub use link::Link;

/// Both rules describe presence: Any keeps the desktop open until all leave;
/// All needs every armed member to stay. Primary uses the designated device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Strategy {
    Any,
    All,
    #[default]
    Primary,
}

impl Strategy {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "any" => Some(Self::Any),
            "all" => Some(Self::All),
            "primary" => Some(Self::Primary),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::All => "all",
            Self::Primary => "primary",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Strategies {
    pub lock: Strategy,
    pub unlock: Strategy,
}

#[derive(Clone, Copy, Debug)]
pub struct Member<'a> {
    pub id: &'a str,
    pub primary: bool,
    pub unlock: bool,
    pub rules: Policy,
    pub snapshot: Snapshot,
    /// New measurement only: raw dBm and age in milliseconds at delivery.
    pub reading: Option<(i16, u64)>,
    /// Opt-in departure fallback. Keep Some even when the query fails.
    pub link: Option<Link>,
}

struct Track {
    primary: bool,
    unlock: bool,
    rules: Policy,
    link_delay_s: Option<u32>,
    link: Option<link::Tracker>,
    signal: RadioEvidence,
    near: Option<u64>,
    armed: bool,
    away: bool,
    can_witness: bool,
    departed: bool,
}

impl Track {
    fn new(m: &Member<'_>) -> Self {
        Self {
            primary: m.primary,
            unlock: m.unlock,
            rules: m.rules,
            link_delay_s: m.link.map(|s| s.delay_s),
            link: None,
            signal: RadioEvidence::default(),
            near: None,
            armed: false,
            away: false,
            can_witness: false,
            departed: false,
        }
    }
    fn matches(&self, m: &Member<'_>) -> bool {
        self.primary == m.primary
            && self.unlock == m.unlock
            && self.rules == m.rules
            && self.link_delay_s == m.link.map(|s| s.delay_s)
    }

    fn observe_link(&mut self, now: u64, m: &Member<'_>) {
        // A successful classic SDP probe can leave Waiting without any BLE.
        // Only the first actual BLE sample retires the connection fallback.
        if let Some(sample) = m.link
            && m.snapshot.filtered.is_none()
            && m.reading.is_none()
        {
            self.link
                .get_or_insert_default()
                .observe(now, sample, m.rules.leave_s);
        } else if let Some(link) = self.link.take() {
            // Preserve an existing departure vote across the hand-off. In
            // Any, losing it on the first packet could lock the desktop
            // before this device delivers its second strong packet.
            self.armed |= link.armed() && m.snapshot.filtered.is_some();
        }
    }
    fn observe(&mut self, now: u64, locked_since: Option<u64>, m: &Member<'_>) {
        // A disconnected link or silent SDP endpoint alone is not a BLE
        // departure that a later packet can turn into a return proof.
        self.away =
            m.snapshot.phase == Phase::Away && (m.link.is_none() || m.snapshot.filtered.is_some());
        let (raw, age) = m.reading.map_or((None, 0), |(r, a)| (Some(r), a));
        if let Some(v) = raw
            && (!(-126..=20).contains(&v)
                || m.snapshot.filtered.is_none()
                || locked_since.is_some_and(|since| now.saturating_sub(since) < age))
        {
            self.signal.clear();
        } else {
            self.signal
                .observe_delayed(now, self.rules, m.snapshot, raw, age);
        }
        self.near = self.signal.near_stamp(now, self.rules, m.snapshot);
        if locked_since.is_some() {
            self.departed |= self.away && self.can_witness;
        } else {
            self.armed |= self.near.is_some();
        }
    }
}

#[derive(Default)]
pub struct GroupGuard {
    console: Guard,
    strategies: Strategies,
    tracks: BTreeMap<String, Track>,
    locked_since: Option<u64>,
    witness: Option<String>,
    last: u64,
}

impl GroupGuard {
    pub fn start(mode: Behavior) -> Self {
        Self {
            console: Guard::start(mode),
            ..Self::default()
        }
    }
    pub fn armed(&self) -> bool {
        self.console.armed()
    }
    pub fn adaptive_return(&self) -> bool {
        self.console.adaptive_return()
    }
    pub fn status(&self) -> &'static str {
        self.console.status()
    }
    /// Only populated for a selected lock participant using the fallback.
    pub fn link_status(&self, id: &str) -> Option<&'static str> {
        Some(self.tracks.get(id)?.link.as_ref()?.status())
    }
    pub fn reset(&mut self) {
        self.console.reset();
        self.tracks.clear();
        self.locked_since = None;
        self.witness = None;
        self.last = 0;
    }
    pub fn fail(&mut self) {
        self.reset();
        self.console.fail();
    }
    pub fn display(&mut self, now: u64, c: Console) {
        if self.console.unlock_only() {
            if now < self.last || c.locked.is_none() || c.idle.is_none() {
                self.reset();
                return;
            }
            self.last = now;
        }
        self.console.display(now, c);
        if self.locked_since.is_some() && self.console.needs_lit_display() {
            // A pre-wake reading can share the notification's millisecond.
            // Keep the hit count but require a newly delivered packet too.
            for t in self.tracks.values_mut() {
                t.signal.invalidate_latest();
                t.near = None;
            }
            self.witness = None;
        }
    }
    pub fn session(&mut self, now: u64, c: Console) {
        if self.console.unlock_only() {
            if now < self.last {
                self.reset();
                return;
            }
            self.last = now;
        }
        self.console.session(now, c);
        self.witness = None;
        self.locked_since = self.console.owns_lock().then_some(now);
        for track in self.tracks.values_mut() {
            // For external locks the returning identity must have confirmed
            // its own presence before the notification. Link-only devices
            // cannot arm in either unlock-only mode.
            track.can_witness = !self.console.unlock_only() || track.armed;
            track.signal.clear();
            track.link = None;
            track.near = None;
            track.armed = false;
            track.departed = self.locked_since.is_some() && track.can_witness && track.away;
        }
    }

    fn configure(&mut self, rules: Strategies, members: &[Member<'_>]) {
        if rules != self.strategies
            || members.len() != self.tracks.len()
            || members
                .iter()
                .any(|m| self.tracks.get(m.id).is_none_or(|t| !t.matches(m)))
        {
            // Never inherit lock ownership or evidence across authorization,
            // policy or identity changes. Enumeration order is immaterial.
            self.reset();
            self.strategies = rules;
            self.tracks = members
                .iter()
                .map(|m| (m.id.to_owned(), Track::new(m)))
                .collect();
        }
    }

    fn departure(&self) -> (bool, bool) {
        // Only devices previously confirmed nearby can produce a departure.
        // A watch without either a BLE confirmation or a stable connection
        // cannot lock at startup or block the phone's departure.
        let policy = self.strategies.lock;
        let mut any_away = false;
        let mut remaining = false;
        let mut can_arm = false;
        for t in self
            .tracks
            .values()
            .filter(|t| policy != Strategy::Primary || t.primary)
        {
            if t.armed {
                any_away |= t.away;
                remaining |= !t.away;
                can_arm |= t.near.is_some();
            } else if let Some(link) = &t.link
                && link.armed()
            {
                any_away |= link.away();
                remaining |= !link.away();
                can_arm |= link.connected();
            }
        }
        let away = any_away && (policy != Strategy::Any || !remaining);
        (away, can_arm && !away)
    }

    /// The second value must stay true during a pending Windows request.
    /// Recheck the very same device(s), never hand a request to another ID.
    pub fn tick(
        &mut self,
        now: u64,
        c: Console,
        strategies: Strategies,
        members: &[Member<'_>],
    ) -> (Action, bool) {
        if now < self.last
            || c.locked.is_none()
            || (self.console.unlock_only() && c.idle.is_none())
            || (self.locked_since.is_some() && c.locked != Some(true))
            || members.is_empty()
            || members.iter().filter(|m| m.primary).count() > 1
            || members.iter().enumerate().any(|(i, m)| {
                m.id.is_empty()
                    || m.rules.validate().is_err()
                    || members[..i].iter().any(|other| m.id == other.id)
            })
        {
            self.reset();
            return (Action::None, false);
        }
        self.configure(strategies, members);
        self.last = now;
        let external = self.console.unlock_only();
        if external && self.locked_since.is_none() && c.locked == Some(true) {
            // The WTS event can arrive after the first locked poll. Freeze
            // pre-lock qualifications; never count samples from this gap.
            for track in self.tracks.values_mut() {
                track.signal.clear();
                track.near = None;
            }
            return (self.console.tick(now, c, false, false), false);
        }
        for m in members {
            let t = self.tracks.get_mut(m.id).unwrap();
            t.observe(now, self.locked_since, m);
            // Keep a pending lock's vote until the session notification.
            // A locked desktop can never start new connection tracking.
            if self.console.locks()
                && self.locked_since.is_none()
                && (c.locked == Some(false) || t.link.is_some())
                && (strategies.lock != Strategy::Primary || t.primary)
            {
                t.observe_link(now, m);
            }
        }
        if self.locked_since.is_some() {
            let proof = return_proof(&self.tracks, strategies.unlock, self.witness.as_deref());
            let action = self.console.tick_with_stamp(
                now,
                c,
                false,
                proof.is_some(),
                proof.map(|(_, at)| at),
            );
            if proof.is_none() || (self.console.needs_lit_display() && c.display != Some(true)) {
                self.witness = None;
            } else if let Action::Request { .. } = action {
                self.witness = proof.map(|(id, _)| id.to_owned());
            }
            return (action, self.witness.is_some());
        }
        let (away, can_arm) = if external {
            let authorized = self.tracks.values().any(|t| {
                t.unlock
                    && (strategies.unlock != Strategy::Primary || t.primary)
                    && t.near.is_some()
            });
            (false, authorized)
        } else {
            self.departure()
        };
        let action = self.console.tick(now, c, away, can_arm);
        if self.console.waiting() {
            // An idle cancellation consumes the departure. A different
            // device can still re-arm the next cycle with fresh evidence.
            for t in self.tracks.values_mut() {
                t.armed = false;
                if t.link.as_ref().is_some_and(link::Tracker::armed) {
                    t.link = None;
                }
            }
        }
        (action, false)
    }
}

/// Even if the lock and unlock rules differ, a stationary phone left on the
/// desk must not undo a lock triggered by the owner leaving with their watch.
/// At least one eligible witness must actually return. All requires a fresh
/// proof for each eligible member, including a post-wake sample from each.
fn return_proof<'a>(
    tracks: &'a BTreeMap<String, Track>,
    policy: Strategy,
    pending: Option<&str>,
) -> Option<(&'a str, u64)> {
    let mut oldest = u64::MAX;
    let mut witness = None;
    for (id, t) in tracks {
        if !t.unlock || (policy == Strategy::Primary && !t.primary) {
            continue;
        }
        if policy == Strategy::All {
            oldest = oldest.min(t.near?);
        }
        if t.departed
            && pending.is_none_or(|p| p == id)
            && let Some(stamp) = t.near
            && witness.is_none_or(|(_, previous)| stamp > previous)
        {
            witness = Some((id.as_str(), stamp));
        }
    }
    witness.map(|(id, stamp)| (id, stamp.min(oldest)))
}
