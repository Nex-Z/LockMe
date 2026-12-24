//! Independent observations from one paired device, for offline shadow evaluation.
//! Never infer a label from the detector or an automated Windows action.

use crate::{Mode, Policy, Presence};
use std::time::Duration;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const RETENTION: u64 = 14 * DAY;
const HOURLY_LIMIT: usize = 60;
const LABEL_LIMIT: usize = 720;
const MIN_GAP: i16 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    /// Recent, real local input on an unlocked desktop. No arrival implied.
    Active,
    /// Explicit user return mark, during a short observation window.
    Near,
    /// Explicit user departure mark, after allowing time to walk away.
    Away,
}

type Sample = (u64, i16, Label);

#[derive(Debug, Clone, Default)]
pub struct Learner {
    history: Vec<Sample>,
    desk_reference: Option<i16>,
    last_update: Option<u64>,
    previous: Option<Policy>,
    applied: Option<Policy>,
    frozen: bool,
    message: Option<&'static str>,
}

impl Learner {
    /// Use the imported per-device reference, never yesterday's learned value.
    /// This bounds cumulative desk-only drift across process restarts.
    pub fn set_desk_reference(&mut self, policy: Policy) {
        self.desk_reference = valid(policy).then_some(policy.weak_threshold);
    }

    pub fn observe(&mut self, unix_ms: u64, dbm: i16, label: Label) {
        if self.frozen
            || !(-126..=20).contains(&dbm)
            || self
                .history
                .last()
                .is_some_and(|s| unix_ms.saturating_sub(s.0) < 1000)
        {
            return;
        }
        self.prune(unix_ms);
        // Keep a busy desk from evicting every marked walk or dominating the fit.
        let mut seen = 0;
        let evict = self.history.iter().rposition(|&(t, _, kind)| {
            if kind != label {
                return false;
            }
            seen += 1;
            seen == LABEL_LIMIT || (seen == HOURLY_LIMIT && t / HOUR == unix_ms / HOUR)
        });
        if let Some(index) = evict {
            self.history.remove(index);
        }
        self.history.push((unix_ms, dbm, label));
    }

    fn prune(&mut self, now: u64) {
        let n = self
            .history
            .partition_point(|s| now.saturating_sub(s.0) >= RETENTION);
        if n > 0 {
            self.history.drain(..n);
        }
    }

    pub fn counts(&self) -> (usize, usize) {
        let [desk, near, away] = self.label_counts();
        (desk + near, away)
    }

    pub fn label_counts(&self) -> [usize; 3] {
        let mut counts = [0; 3];
        for &(_, _, label) in &self.history {
            counts[match label {
                Label::Active => 0,
                Label::Near => 1,
                Label::Away => 2,
            }] += 1;
        }
        counts
    }

    pub fn samples(&self) -> Vec<Sample> {
        self.history.clone()
    }

    pub fn restore(&mut self, unix_ms: u64, samples: &[Sample]) {
        self.clear();
        for &(at, dbm, label) in samples {
            if at <= unix_ms && unix_ms - at < RETENTION {
                self.observe(at, dbm, label);
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn frozen(&self) -> bool {
        self.frozen
    }
    pub fn pause_after_rollback(&mut self) {
        self.set_previous(None);
        self.frozen = true;
        self.message = Some("新增样本出现误判，已回退并暂停调整");
    }

    /// A user may resume after reviewing a rollback. Keep the cooldown and history.
    pub fn unfreeze(&mut self) {
        if self.frozen {
            self.frozen = false;
            self.message = Some("已恢复学习，等待新的独立样本");
        }
    }

    pub fn last_update(&self) -> Option<u64> {
        self.last_update
    }
    pub fn set_last_update(&mut self, at: Option<u64>) {
        self.last_update = at;
    }
    pub fn previous(&self) -> Option<Policy> {
        self.previous
    }
    pub fn set_previous(&mut self, previous: Option<Policy>) {
        self.previous = previous;
        self.applied = None;
    }

    pub fn status(&self) -> &'static str {
        self.message.unwrap_or("正在收集独立的桌前、返回和离开样本")
    }

    /// Call only at a safe retune point. The caller owns consent and persistence.
    pub fn evaluate(&mut self, unix_ms: u64, policy: Policy) -> Option<Policy> {
        self.evaluate_enabled(unix_ms, policy, true, true)
    }
    pub fn evaluate_enabled(
        &mut self,
        unix_ms: u64,
        policy: Policy,
        weak: bool,
        near: bool,
    ) -> Option<Policy> {
        if self.frozen || self.history.last().is_some_and(|s| s.0 > unix_ms) || !valid(policy) {
            return None;
        }
        self.prune(unix_ms);
        let windows: Vec<_> = self
            .history
            .chunk_by(|a, b| a.2 == b.2 && b.0 - a.0 <= 5000 && a.0 / HOUR == b.0 / HOUR)
            .filter(|w| w.len() >= 3 && w[w.len() - 1].0 - w[0].0 >= 10_000)
            .collect();

        // A manual edit supersedes the undo record. Never replay an unrelated policy.
        if let Some(old) = self.previous {
            if self.applied.is_some_and(|new| new != policy) || !small_step(old, policy) {
                self.set_previous(None);
                self.message = Some("参数已手动更改，取消自动回退");
                return None;
            }
            if worse(&windows, old, policy) {
                self.last_update = Some(unix_ms);
                self.pause_after_rollback();
                return Some(old);
            }
        }
        if self
            .last_update
            .is_some_and(|t| unix_ms.saturating_sub(t) < DAY)
        {
            self.message = Some("已调整，观察 24 小时后再评估");
            return None;
        }
        let desk_floor = self.desk_reference.map(|t| (t - 4).max(-100));
        let mut candidate = match suggest(&windows, policy, self.last_update, desk_floor) {
            Err(reason) => {
                self.message = Some(reason);
                return None;
            }
            Ok(suggestion) => suggestion,
        };
        if !weak {
            candidate.weak_threshold = policy.weak_threshold
        }
        if !near {
            candidate.threshold = policy.threshold
        }
        if candidate == policy || !small_step(policy, candidate) {
            self.message = Some("当前参数稳定，继续观察");
            return None;
        }
        if worse(&windows, policy, candidate) {
            self.message = Some("回放发现新增误判，保留当前参数");
            return None;
        }
        self.previous = Some(policy);
        self.applied = Some(candidate);
        self.last_update = Some(unix_ms);
        self.message = Some("独立样本回放通过，已小幅调整");
        Some(candidate)
    }
}

fn valid(p: Policy) -> bool {
    (-100..=-50).contains(&p.weak_threshold)
        && (-95..=-40).contains(&p.threshold)
        && p.threshold - p.weak_threshold >= MIN_GAP
        && p.validate().is_ok()
}

fn small_step(from: Policy, to: Policy) -> bool {
    valid(from)
        && valid(to)
        && from != to
        && from.threshold.abs_diff(to.threshold) <= 2
        && from.weak_threshold.abs_diff(to.weak_threshold) <= 2
        && Policy {
            threshold: to.threshold,
            weak_threshold: to.weak_threshold,
            ..from
        } == to
}

// Use the weak tail at the desk and the strong tail away. Desk activity
// confirms presence, but cannot say how strong a genuine return should be.
fn tail(windows: &[&[Sample]], include: impl Fn(Label) -> bool, far: bool) -> Option<i16> {
    let mut readings = vec![];
    let mut first = None;
    let mut repeated = false;
    for w in windows.iter().filter(|w| include(w[0].2)) {
        // One 40-second mark can straddle a clock hour or a temporary radio gap.
        // Multiple fragments of the same mark are still one observation.
        let start = *first.get_or_insert(w[0].0);
        repeated |= w[0].0 - start > 40_000;
        readings.extend(w.iter().map(|s| s.1));
    }
    if !repeated || readings.len() < 20 {
        return None;
    }
    readings.sort_unstable();
    let k = (readings.len() - 1 + 5) / 10;
    Some(readings[if far { readings.len() - 1 - k } else { k }])
}

fn suggest(
    windows: &[&[Sample]],
    policy: Policy,
    last: Option<u64>,
    desk_floor: Option<i16>,
) -> Result<Policy, &'static str> {
    let near = tail(windows, |l| l != Label::Away, false)
        .ok_or("需要两段稳定的桌前或返回记录，共至少 20 个样本")?;
    let Some(far) = tail(windows, |l| l == Label::Away, true) else {
        if (last.is_none() || desk_floor.is_some()) && near <= policy.weak_threshold {
            return desk_only(windows, policy, last, desk_floor.unwrap_or(-100));
        }
        return Err("需要两段稳定的离开记录，共至少 20 个样本");
    };
    let fresh = |away| {
        windows
            .iter()
            .any(|w| (w[0].2 == Label::Away) == away && last.is_none_or(|at| w[0].0 > at))
    };
    if !fresh(true) || !fresh(false) {
        return Err("等待上次调整后的新桌前和离开记录");
    }
    let lower = (far + 2).max(-100);
    let target = |desk: i16| {
        let upper = (desk - 2).min(-40);
        let margin = upper - lower - MIN_GAP;
        (lower <= -50 && margin >= 0).then(|| ((lower + margin / 3).min(-50), upper - margin / 3))
    };
    let (weak, _) = target(near).ok_or("两类信号难以区分，保留当前参数")?;
    let step = |current: i16, ideal: i16| current + (ideal - current).clamp(-2, 2);
    let mut next = policy;
    next.weak_threshold = step(policy.weak_threshold, weak).min(policy.threshold - MIN_GAP);
    if windows
        .iter()
        .any(|w| w[0].2 == Label::Near && last.is_none_or(|t| w[0].0 > t))
        && let Some((_, arrival)) = tail(windows, |l| l == Label::Near, false).and_then(target)
    {
        next.threshold = step(policy.threshold, arrival).max(next.weak_threshold + MIN_GAP);
    }
    Ok(next)
}

// Desk-only changes require three NEW hours of independently supported false
// departures per iteration. Never change the return threshold from desk activity.
fn desk_only(
    windows: &[&[Sample]],
    policy: Policy,
    since: Option<u64>,
    floor: i16,
) -> Result<Policy, &'static str> {
    for delta in 1..=2 {
        if policy.weak_threshold - delta < floor {
            return Err("桌前修正已到上限，需补充离开样本");
        }
        let next = Policy {
            weak_threshold: policy.weak_threshold - delta,
            ..policy
        };
        let mut hours = 0;
        let mut last = None;
        for w in windows {
            let hour = w[0].0 / HOUR;
            if w[0].2 == Label::Active
                && since.is_none_or(|t| w[0].0 > t)
                && last != Some(hour)
                && changes(w, policy, Mode::Passive)
                && !changes(w, next, Mode::Passive)
            {
                last = Some(hour);
                hours += 1;
                if hours >= 3 {
                    return Ok(next);
                }
            }
        }
    }
    Err("仅凭桌前样本，需三个不同时段重复出现可修正的误锁")
}

fn worse(windows: &[&[Sample]], old: Policy, new: Policy) -> bool {
    windows.iter().any(|w| {
        let away = w[0].2 == Label::Away;
        (old.weak_threshold != new.weak_threshold
            && changes(w, old, Mode::Passive) == away
            && changes(w, new, Mode::Passive) != away)
            || (old.threshold != new.threshold
                && w[0].2 != Label::Active
                && changes(w, old, Mode::LockedReplay) != away
                && changes(w, new, Mode::LockedReplay) == away)
    })
}

fn changes(window: &[Sample], policy: Policy, mode: Mode) -> bool {
    let locked = mode == Mode::LockedReplay;
    let mut detector = Presence::new(policy, mode).expect("validated policy");
    for &(at, dbm, _) in window {
        let time = Duration::from_millis(at - window[0].0);
        if let Some(due) = detector.snapshot().next_deadline
            && due < time
            && detector.advance(due, None, None).locked() != locked
        {
            return true;
        }
        if detector.advance(time, Some(dbm), None).locked() != locked {
            return true;
        }
    }
    locked
        && detector
            .snapshot()
            .next_deadline
            .is_some_and(|due| !detector.advance(due, None, None).locked())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Label::{Active, Away, Near};

    fn segment(model: &mut Learner, at: u64, label: Label, dbm: i16) {
        for i in 0..=20 {
            model.observe(at + i * 1000, dbm, label);
        }
    }

    fn pair(model: &mut Learner, at: u64, label: Label, near: i16, far: i16) {
        segment(model, at, label, near);
        segment(model, at + 40_000, Away, far);
    }

    #[test]
    fn rejects_bursts_bad_signals_reordered_and_expired_samples() {
        let mut m = Learner::default();
        for at in 0..=999 {
            m.observe(at, -60, Near);
        }
        m.observe(1000, -127, Away);
        m.observe(1000, 21, Away);
        m.observe(1000, -81, Away);
        m.observe(100, -50, Near);
        assert_eq!(m.counts(), (1, 1));
        let mut copy = Learner::default();
        copy.restore(999, &m.samples());
        assert_eq!(copy.counts(), (1, 0));
        copy.restore(RETENTION + 1000, &m.samples());
        assert_eq!(copy.counts(), (0, 0));
        for h in 0..24 {
            for s in 0..180 {
                copy.observe(h * HOUR + s * 1000, -60, Active);
            }
        }
        assert_eq!(copy.samples().len(), LABEL_LIMIT);
        assert_eq!(
            copy.samples().iter().filter(|x| x.0 / HOUR == 23).count(),
            HOURLY_LIMIT
        );
        copy.clear();
        assert_eq!(copy.counts(), (0, 0));
    }

    #[test]
    fn active_only_corrects_repeated_false_locks_once() {
        let mut m = Learner::default();
        let initial = Policy::default();
        for h in 0..2 {
            segment(&mut m, h * HOUR, Active, -80);
        }
        assert_eq!(m.evaluate(2 * HOUR, initial), None);
        segment(&mut m, 2 * HOUR, Active, -80);
        let next = m.evaluate(3 * HOUR, initial).unwrap();
        assert!((-82..=-81).contains(&next.weak_threshold));
        assert_eq!(
            next,
            Policy {
                weak_threshold: next.weak_threshold,
                ..initial
            }
        );
        for h in 0..3 {
            segment(&mut m, DAY + h * HOUR, Active, next.weak_threshold);
        }
        assert_eq!(m.evaluate(2 * DAY, next), None);
        assert_eq!(m.previous(), Some(initial));
        segment(&mut m, 2 * DAY + HOUR, Away, -80);
        assert_eq!(m.evaluate(2 * DAY + 2 * HOUR, next), Some(initial));
        assert_eq!(m.previous(), None);
    }

    #[test]
    fn fresh_hours_can_correct_drift_without_relaxing_arrivals_or_following_noise() {
        let base = Policy::default();
        let mut m = Learner::default();
        m.set_desk_reference(base);
        let mut policy = base;
        for day in 0..3 {
            let start = day * 2 * DAY;
            for h in 0..2 {
                segment(&mut m, start + h * HOUR, Active, policy.weak_threshold - 1);
            }
            assert_eq!(m.evaluate(start + 2 * HOUR, policy), None);
            segment(&mut m, start + 2 * HOUR, Active, policy.weak_threshold - 1);
            let result = m.evaluate(start + 3 * HOUR, policy);
            if day == 2 {
                assert_eq!(result, None);
                assert_eq!(policy.weak_threshold, base.weak_threshold - 4);
                assert!(m.status().contains("上限"));
            } else {
                policy = result.unwrap();
                assert_eq!(policy.threshold, base.threshold);
                assert_eq!(
                    policy.weak_threshold,
                    base.weak_threshold - 2 * (day as i16 + 1)
                );
                assert_eq!(m.evaluate(start + 3 * HOUR + DAY, policy), None);
            }
        }
    }

    #[test]
    fn short_or_overlapping_traces_and_single_outliers_are_inconclusive() {
        let mut m = Learner::default();
        for h in 0..4 {
            let t = h * HOUR;
            for i in 0..10 {
                m.observe(t + i * 1000, -58, Near);
                m.observe(t + i * 1000 + 500, -90, Away);
            }
            for i in 0..10 {
                m.observe(t + 30_000 + i * 1000, -90, Away);
            }
        }
        assert_eq!(m.evaluate(DAY, Policy::default()), None);
        m.clear();
        for h in 0..3 {
            let t = h * HOUR;
            m.observe(t, -98, Active);
            segment(&mut m, t + 1000, Active, -63);
        }
        assert_eq!(m.evaluate(DAY, Policy::default()), None);
        m.clear();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Near, -68, -74);
        }
        assert_eq!(m.evaluate(DAY, Policy::default()), None);
    }

    #[test]
    fn desktop_is_not_arrival_and_adjustments_need_fresh_data() {
        let mut m = Learner::default();
        let initial = Policy::default();
        pair(&mut m, 0, Active, -56, -78);
        assert_eq!(m.evaluate(HOUR, initial), None);
        pair(&mut m, HOUR, Active, -56, -78);
        let at = 2 * HOUR;
        let next = m.evaluate(at, initial).unwrap();
        assert_eq!(
            next,
            Policy {
                weak_threshold: -78,
                ..initial
            }
        );
        let mut copy = Learner::default();
        copy.restore(at, &m.samples());
        copy.set_last_update(m.last_update());
        copy.set_previous(m.previous());
        assert_eq!(copy.evaluate(at + DAY, next), None);
        pair(&mut copy, at + DAY, Active, -56, -78);
        let third = copy.evaluate(at + DAY + HOUR, next).unwrap();
        assert!(third.weak_threshold - next.weak_threshold <= 2);
        assert!(third.threshold - third.weak_threshold >= MIN_GAP);
    }

    #[test]
    fn independent_threshold_switches_do_not_train_a_pinned_parameter() {
        let p = Policy::default();
        for (weak, near) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut m = Learner::default();
            for h in 0..2 {
                pair(&mut m, h * HOUR, Near, -66, -90);
            }
            let next = m.evaluate_enabled(2 * HOUR, p, weak, near).unwrap_or(p);
            assert_eq!(p.threshold != next.threshold, near);
            assert_eq!(p.weak_threshold != next.weak_threshold, weak);
            assert_eq!(m.last_update().is_some(), weak || near);
        }
    }

    #[test]
    fn rollback_survives_restore_and_precedes_cooldown() {
        let mut m = Learner::default();
        let initial = Policy::default();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Near, -66, -90);
        }
        let at = 2 * HOUR;
        let next = m.evaluate(at, initial).unwrap();
        assert_eq!(next.threshold, -67);
        let mut copy = Learner::default();
        copy.restore(at, &m.samples());
        copy.set_last_update(m.last_update());
        copy.set_previous(m.previous());
        pair(&mut copy, at + HOUR, Near, -66, -90);
        assert_eq!(copy.evaluate(at + 2 * HOUR, next), None);
        segment(&mut copy, at + 3 * HOUR, Away, -66);
        assert_eq!(copy.evaluate(at + 4 * HOUR, next), Some(initial));
        assert!(copy.status().contains("回退"));
        assert!(copy.frozen());
        let counts = copy.counts();
        segment(&mut copy, at + 5 * HOUR, Active, -63);
        assert_eq!(counts, copy.counts());
        assert_eq!(copy.evaluate(at + 2 * DAY + HOUR, initial), None);
        copy.unfreeze();
        assert!(!copy.frozen());
        assert_eq!(copy.last_update(), Some(at + 4 * HOUR));
        assert_eq!(copy.previous(), None);
    }

    #[test]
    fn replay_vetoes_rare_false_lock_and_false_return_outside_percentiles() {
        for (kind, rare, near, far) in [(Active, -79, -56, -78), (Away, -66, -66, -90)] {
            let mut m = Learner::default();
            for h in 0..6 {
                pair(&mut m, h * HOUR, Near, near, far);
            }
            for i in 0..=10 {
                m.observe(7 * HOUR + i * 1000, rare, kind);
            }
            assert_eq!(m.evaluate(8 * HOUR, Policy::default()), None);
            assert!(m.status().contains("回放"));
            assert_eq!(m.last_update(), None);
        }
    }

    #[test]
    fn one_fragmented_mark_cannot_supply_two_away_episodes() {
        let mut m = Learner::default();
        for h in 0..2 {
            segment(&mut m, h * HOUR, Active, -56);
        }
        for i in 0..=10 {
            m.observe(2 * HOUR + 1000 * i, -78, Away);
        }
        for i in 20..=30 {
            m.observe(2 * HOUR + 1000 * i, -78, Away);
        }
        assert_eq!(m.evaluate(3 * HOUR, Policy::default()), None);
    }

    #[test]
    fn respects_exact_cooldown_boundary_and_user_edits() {
        let mut m = Learner::default();
        let initial = Policy::default();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Active, -56, -78);
        }
        let at = 2 * HOUR;
        let next = m.evaluate(at, initial).unwrap();
        pair(&mut m, at + HOUR, Active, -56, -78);
        assert_eq!(m.evaluate(at + DAY - 1, next), None);
        let updated = m.evaluate(at + DAY, next).unwrap();
        assert!(small_step(next, updated));
        segment(&mut m, at + DAY + HOUR, Active, -77);
        let manual = Policy { hits: 3, ..updated };
        assert_eq!(m.evaluate(at + DAY + 2 * HOUR, manual), None);
        assert_eq!(m.previous(), None);
        assert!(!m.frozen());
    }

    #[test]
    fn narrow_hysteresis_and_invalid_policy_do_not_advance() {
        let mut m = Learner::default();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Active, -45, -67);
        }
        let tight = Policy {
            weak_threshold: -70,
            ..Policy::default()
        };
        assert_eq!(m.evaluate(2 * HOUR, tight), None);
        assert_eq!(
            m.evaluate(
                2 * HOUR,
                Policy {
                    threshold: i16::MAX,
                    ..tight
                }
            ),
            None
        );
        assert_eq!(m.last_update(), None);
    }
}
