//! Independent observations from one paired device. Replay decisions before retuning.
//! Never infer a label from the detector or an automated Windows action.

use crate::{Mode, Policy, Presence};
use std::time::Duration;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const RETENTION: u64 = 14 * DAY;
const HOURLY_LIMIT: usize = 60;
const LABEL_LIMIT: usize = 720;
const MIN_GAP: i16 = 5;
const MAX_SCATTER: i16 = 12; // P90 minus P10 in a stable training interval.
const WEAK: usize = 0;
const NEAR: usize = 1;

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
    updates: [Option<u64>; 2],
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
        if let Some(mut index) = evict {
            if seen == HOURLY_LIMIT {
                index += discard(&self.history[index..], label);
            }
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

    /// One explicitly marked away packet at the return threshold is enough
    /// to veto a shorter wait, even in a segment too noisy to fit thresholds.
    /// Neither automatic unlocks nor inferred absences are training labels.
    pub fn allows_shorter_wait(&self, now: u64, policy: Policy) -> bool {
        !self.frozen
            && !self
                .history
                .iter()
                .rev()
                .take_while(|(at, _, _)| now.saturating_sub(*at) < RETENTION)
                .any(|&(at, dbm, label)| {
                    at > now || (label == Label::Away && dbm >= policy.threshold)
                })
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
        self.updates.into_iter().max().flatten()
    }
    pub fn set_last_update(&mut self, at: Option<u64>) {
        self.set_last_updates([at; 2]);
    }
    /// Per-threshold cooldowns, in departure then return order.
    pub fn last_updates(&self) -> [Option<u64>; 2] {
        self.updates
    }
    pub fn set_last_updates(&mut self, updates: [Option<u64>; 2]) {
        self.updates = updates;
    }
    pub fn previous(&self) -> Option<Policy> {
        self.previous
    }
    pub fn set_previous(&mut self, previous: Option<Policy>) {
        self.previous = previous;
        self.applied = None;
    }

    /// A manual edit supersedes any pending rollback. Only the thresholds
    /// that actually changed start a new cooldown.
    pub fn manual_edit(&mut self, old: Policy, next: Policy, now: u64) {
        self.stamp(now, old, next);
        self.set_previous(None);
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
        self.prune(unix_ms);
        match self.review(unix_ms, policy, [weak, near]).decision {
            Decision::Hold(reason) => {
                self.message = Some(reason);
                None
            }
            Decision::Edit => {
                self.set_previous(None);
                self.message = Some("参数已手动更改，取消自动回退");
                None
            }
            Decision::Revert(old) => {
                self.stamp(unix_ms, policy, old);
                self.pause_after_rollback();
                Some(old)
            }
            Decision::Apply(next) => {
                // Each side keeps its own last known setting, even when the
                // other side gets enough evidence to change on a later day.
                let mut baseline = self.previous.unwrap_or(policy);
                if policy.threshold != next.threshold {
                    baseline.threshold = policy.threshold;
                }
                if policy.weak_threshold != next.weak_threshold {
                    baseline.weak_threshold = policy.weak_threshold;
                }
                self.previous = Some(if small_step(baseline, next) {
                    baseline
                } else {
                    policy
                });
                self.applied = Some(next);
                self.stamp(unix_ms, policy, next);
                self.message = Some("独立样本回放通过，已小幅调整");
                Some(next)
            }
        }
    }

    fn stamp(&mut self, now: u64, old: Policy, new: Policy) {
        if old.weak_threshold != new.weak_threshold {
            self.updates[WEAK] = Some(now);
        }
        if old.threshold != new.threshold {
            self.updates[NEAR] = Some(now);
        }
    }

    /// Read-only explanation using the exact same evidence and rules as evaluation.
    pub fn detail(&self, now: u64, policy: Policy, weak: bool, near: bool) -> String {
        let review = self.review(now, policy, [weak, near]);
        let [active, returns, away] = review.counts;
        let mut text = format!("稳定样本 桌前 {active} · 返回 {returns} · 离开 {away}");
        let mut describe = |side: usize, label: &str| {
            text.push('｜');
            text.push_str(label);
            if review.notes[side] == COOLING {
                let minutes = self.updates[side]
                    .unwrap_or(0)
                    .saturating_add(DAY)
                    .saturating_sub(now)
                    .div_ceil(60_000);
                let remaining = match (minutes / 60, minutes % 60) {
                    (0, m) => format!("{m} 分"),
                    (h, 0) => format!("{h} 小时"),
                    (h, m) => format!("{h} 小时 {m} 分"),
                };
                text.push_str(&format!("冷却 {remaining}"));
            } else {
                text.push_str(review.notes[side]);
            }
        };
        describe(WEAK, "离开");
        describe(NEAR, "返回");
        text
    }
}

const COOLING: &str = "冷却中";
const FIXED: &str = "固定";
const STABLE: &str = "已稳定";
const READY: &str = "待在场时调整";
enum Decision {
    Hold(&'static str),
    Edit,
    Revert(Policy),
    Apply(Policy),
}
struct Review {
    counts: [usize; 3],
    notes: [&'static str; 2],
    decision: Decision,
}

impl Learner {
    fn review(&self, now: u64, policy: Policy, enabled: [bool; 2]) -> Review {
        let start = self
            .history
            .partition_point(|s| now.saturating_sub(s.0) >= RETENTION);
        let end = self.history.partition_point(|s| s.0 <= now);
        let samples = &self.history[start..end];
        // Hourly limits apply to retention, not to a continuous observation.
        let fit: Vec<_> = samples.chunk_by(contiguous).filter(|w| stable(w)).collect();
        let mut counts = [0; 3];
        for w in &fit {
            counts[match w[0].2 {
                Label::Active => 0,
                Label::Near => 1,
                Label::Away => 2,
            }] += w.len();
        }
        let stop = |reason, decision| Review {
            counts,
            notes: enabled.map(|on| if on { reason } else { FIXED }),
            decision,
        };
        let hold = |reason| stop(reason, Decision::Hold(reason));
        if self.frozen {
            return hold("已回退，暂停调整");
        }
        if !enabled.contains(&true) {
            return hold("两项均已固定");
        }
        if !valid(policy) {
            return hold("参数超出范围");
        }
        if end < self.history.len() || self.last_update().is_some_and(|t| t > now) {
            return hold("请核对系统时间");
        }
        // Fitting requires long, stable windows. A much shorter or noisier
        // trace can still disprove a proposed setting. Include the complete
        // confirmation window across clock-hour and sampling boundaries.
        let replay: Vec<_> = samples
            .chunk_by(|a, b| a.2 == b.2 && b.0 - a.0 <= u64::from(policy.window_s.max(10)) * 1000)
            .collect();
        if let Some(old) = self.previous {
            if self.applied.is_some_and(|new| new != policy) || !small_step(old, policy) {
                return stop("已手动修改", Decision::Edit);
            }
            let mut prior = rollback(&replay, old, policy, enabled, self.updates);
            if prior != policy {
                // New evidence can disprove both versions on opposite sides.
                // Do not fix false locks by restoring a now unsafe return.
                let unsafe_return = |p| {
                    relaxes_return(policy, p)
                        && replay
                            .iter()
                            .any(|w| w[0].2 == Label::Away && changes(w, p, Mode::LockedReplay))
                };
                if unsafe_return(prior) {
                    prior.threshold = policy.threshold;
                    prior.weak_threshold = prior.weak_threshold.min(policy.threshold - MIN_GAP);
                    if prior == policy || unsafe_return(prior) {
                        return hold("回退可能误判返回，保留当前值");
                    }
                }
                let mut result = stop("新增误判，待回退", Decision::Revert(prior));
                if enabled[WEAK] && prior.weak_threshold == policy.weak_threshold {
                    result.notes[WEAK] = "保留当前值";
                }
                if enabled[NEAR] && prior.threshold == policy.threshold {
                    result.notes[NEAR] = "保留当前值";
                }
                return result;
            }
        }

        let mut next = policy;
        let mut notes = [FIXED; 2];
        let floor = self.desk_reference.map(|t| (t - 4).max(-100));
        for side in [WEAK, NEAR] {
            if !enabled[side] {
                continue;
            }
            let last = self.updates[side];
            if last.is_some_and(|t| now.saturating_sub(t) < DAY) {
                notes[side] = COOLING;
                continue;
            }
            notes[side] = match suggest(&fit, policy, last, floor, side) {
                Err(reason) => reason,
                Ok(v) if side == WEAK && v != policy.weak_threshold => {
                    next.weak_threshold = v;
                    READY
                }
                Ok(v) if side == NEAR && v != policy.threshold => {
                    next.threshold = v;
                    READY
                }
                _ => STABLE,
            };
        }
        // StrongEvidence permits a single dip based on *both* thresholds.
        // Do not silently widen that tolerance through a desk-only correction.
        let decision = if next == policy {
            Decision::Hold(
                notes
                    .into_iter()
                    .find(|&r| r != FIXED && r != STABLE)
                    .unwrap_or("当前参数稳定，继续观察"),
            )
        } else if !small_step(policy, next) {
            return hold("需保留 5 dBm 间隔");
        } else if next.threshold == policy.threshold && next.dip_floor() < policy.dip_floor() {
            notes[WEAK] = "保留返回判定强度";
            Decision::Hold("避免放宽返回判定，保留当前参数")
        } else if worse(&replay, policy, next) {
            for note in &mut notes {
                if *note == READY {
                    *note = "回放有误判风险";
                }
            }
            Decision::Hold("回放发现新增误判，保留当前参数")
        } else {
            Decision::Apply(next)
        };
        Review {
            counts,
            notes,
            decision,
        }
    }
}

fn contiguous(a: &Sample, b: &Sample) -> bool {
    a.2 == b.2 && b.0 - a.0 <= 5000
}

fn stable(w: &[Sample]) -> bool {
    if w.len() < 3 || w[w.len() - 1].0 - w[0].0 < 10_000 {
        return false;
    }
    let mut readings: Vec<_> = w.iter().map(|s| s.1).collect();
    readings.sort_unstable();
    let k = (readings.len() - 1 + 5) / 10;
    readings[readings.len() - 1 - k] - readings[k] <= MAX_SCATTER
}

// A busy hour has room for three stable 15-sample excerpts plus the latest
// 15 readings. Keep the first usable excerpt in each 20-minute period before
// discarding the oldest unprotected sample. The per-label cap still applies.
fn discard(hour: &[Sample], label: Label) -> usize {
    const PERIOD: u64 = HOUR / 3;
    let mut retained = None;
    let mut index = 0;
    for w in hour.chunk_by(|a, b| contiguous(a, b) && a.0 / PERIOD == b.0 / PERIOD) {
        if w[0].2 == label {
            let period = w[0].0 / PERIOD;
            let keep = w.len().min(15);
            if retained == Some(period) || !stable(&w[..keep]) {
                return index;
            }
            if w.len() > keep {
                return index + keep;
            }
            retained = Some(period);
        }
        index += w.len();
    }
    0
}

fn valid(p: Policy) -> bool {
    (-100..=-50).contains(&p.weak_threshold)
        && (-95..=-40).contains(&p.threshold)
        && p.threshold - p.weak_threshold >= MIN_GAP
        && (5..=60).contains(&p.leave_s)
        && (6..=30).contains(&p.window_s)
        && (1..=5).contains(&p.hits)
        && p.unlock_s <= 5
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
        repeated |= w[0].0 - start >= 40_000;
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
    side: usize,
) -> Result<i16, &'static str> {
    let eligible = |l| l == Label::Near || (side == WEAK && l == Label::Active);
    let near = tail(windows, eligible, false).ok_or(if side == NEAR {
        "需手动返回 2 段共 20 条"
    } else {
        "需桌前或返回 2 段共 20 条"
    })?;
    let Some(far) = tail(windows, |l| l == Label::Away, true) else {
        if side == WEAK && (last.is_none() || desk_floor.is_some()) && near <= policy.weak_threshold
        {
            return desk_only(windows, policy, last, desk_floor.unwrap_or(-100))
                .map(|p| p.weak_threshold);
        }
        return Err("需手动离开 2 段共 20 条");
    };
    let mut fresh = windows.iter().filter(|w| last.is_none_or(|at| w[0].0 > at));
    if !fresh.clone().any(|w| w[0].2 == Label::Away) {
        return Err("需新离开记录");
    }
    if !fresh.any(|w| eligible(w[0].2)) {
        return Err(if side == NEAR {
            "需新手动返回记录"
        } else {
            "需新桌前或返回记录"
        });
    }
    let lower = (far + 2).max(-100);
    let upper = (near - 2).min(-40);
    let margin = upper - lower - MIN_GAP;
    if lower > -50 || margin < 0 {
        return Err("近远信号重叠");
    }
    let step = |current: i16, ideal: i16| current + (ideal - current).clamp(-2, 2);
    Ok(if side == WEAK {
        step(policy.weak_threshold, (lower + margin / 3).min(-50)).min(policy.threshold - MIN_GAP)
    } else {
        step(policy.threshold, upper - margin / 3).max(policy.weak_threshold + MIN_GAP)
    })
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
    Err("需在 3 个不同小时观察到可修正的误锁")
}

fn rollback(
    windows: &[&[Sample]],
    old: Policy,
    current: Policy,
    enabled: [bool; 2],
    updates: [Option<u64>; 2],
) -> Policy {
    // A joint update forms one rollback unit. Staggered updates must not
    // sacrifice a separately validated setting or move an explicitly pinned one.
    if enabled == [true, true] && updates[WEAK] == updates[NEAR] {
        return if worse(windows, old, current) {
            old
        } else {
            current
        };
    }
    let mut result = current;
    if enabled[WEAK] && old.weak_threshold != current.weak_threshold {
        let prior = Policy {
            weak_threshold: old.weak_threshold.min(current.threshold - MIN_GAP),
            ..current
        };
        if worse(windows, prior, current) {
            result.weak_threshold = prior.weak_threshold;
        }
    }
    if enabled[NEAR] && old.threshold != current.threshold {
        let prior = Policy {
            threshold: old.threshold.max(current.weak_threshold + MIN_GAP),
            ..current
        };
        if worse(windows, prior, current) {
            result.threshold = prior.threshold;
        }
    }
    result
}

fn relaxes_return(old: Policy, new: Policy) -> bool {
    new.threshold < old.threshold || new.dip_floor() < old.dip_floor()
}

fn worse(windows: &[&[Sample]], old: Policy, new: Policy) -> bool {
    let relaxes = relaxes_return(old, new);
    windows.iter().any(|w| {
        let away = w[0].2 == Label::Away;
        (old.weak_threshold != new.weak_threshold
            && changes(w, old, Mode::Passive) == away
            && changes(w, new, Mode::Passive) != away)
            || ((old.threshold != new.threshold || old.dip_floor() != new.dip_floor())
                && w[0].2 != Label::Active
                // A known false return also rules out loosening the threshold
                // further even when the old setting would have failed too.
                && ((away && relaxes) || changes(w, old, Mode::LockedReplay) != away)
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
    fn manual_edits_cancel_rollback_and_only_cool_changed_thresholds() {
        let mut m = Learner::default();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Near, -66, -90);
        }
        let initial = Policy::default();
        let learned = m.evaluate(2 * HOUR, initial).unwrap();
        assert_eq!(m.previous(), Some(initial));
        let history = m.samples();
        let timing = Policy {
            leave_s: learned.leave_s + 1,
            ..learned
        };
        m.manual_edit(learned, timing, 3 * HOUR);
        assert_eq!(m.previous(), None);
        assert_eq!(m.last_updates(), [Some(2 * HOUR); 2]);

        let departure = Policy {
            weak_threshold: initial.weak_threshold,
            ..timing
        };
        m.manual_edit(timing, departure, 4 * HOUR);
        assert_eq!(m.last_updates(), [Some(4 * HOUR), Some(2 * HOUR)]);
        m.manual_edit(departure, initial, 5 * HOUR);
        assert_eq!(m.last_updates(), [Some(4 * HOUR), Some(5 * HOUR)]);
        assert_eq!(m.samples(), history);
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

    #[test]
    fn a_brief_confirmable_departure_vetoes_a_looser_return() {
        let mut m = Learner::default();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Near, -66, -90);
        }
        // These two packets do not constitute a training interval, but with
        // the proposed threshold they would complete a return on the timer.
        m.observe(2 * HOUR, -66, Away);
        m.observe(2 * HOUR + 1000, -66, Away);
        assert_eq!(
            m.evaluate_enabled(3 * HOUR, Policy::default(), false, true),
            None
        );
        assert!(m.status().contains("回放"));
    }

    #[test]
    fn bursts_of_unrelated_activity_do_not_erase_every_stable_interval() {
        let mut m = Learner::default();
        for h in 0..3 {
            segment(&mut m, h * HOUR, Active, -80);
            for s in 0..65 {
                m.observe(h * HOUR + 30_000 + s * 6000, -80, Active);
            }
        }
        assert_eq!(m.counts(), (3 * HOURLY_LIMIT, 0));
        assert!(m.evaluate(3 * HOUR, Policy::default()).is_some());
    }

    #[test]
    fn a_pinned_return_never_rolls_back_even_when_new_evidence_conflicts() {
        let mut m = Learner::default();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Near, -66, -90);
        }
        let next = m.evaluate(2 * HOUR, Policy::default()).unwrap();
        segment(&mut m, 3 * HOUR, Away, -66);
        assert_eq!(m.evaluate_enabled(4 * HOUR, next, true, false), None);
        assert_eq!(m.evaluate_enabled(4 * HOUR, next, false, false), None);
        assert!(!m.frozen());
        // -81 triggered departure before weakening the boundary to -82.
        segment(&mut m, 5 * HOUR, Away, -81);
        let rollback = m.evaluate_enabled(6 * HOUR, next, true, false).unwrap();
        assert_eq!(rollback.threshold, next.threshold);
        assert_eq!(rollback.weak_threshold, Policy::default().weak_threshold);
        assert!(m.frozen());
    }

    #[test]
    fn a_desk_only_adjustment_cannot_make_return_dips_more_permissive() {
        let mut m = Learner::default();
        let policy = Policy {
            weak_threshold: -74,
            ..Policy::default()
        };
        for h in 0..3 {
            segment(&mut m, h * HOUR, Active, -74);
        }
        assert_eq!(m.evaluate(3 * HOUR, policy), None);
    }

    #[test]
    fn moving_or_oscillating_signals_are_not_stable_training_data() {
        let mut m = Learner::default();
        for h in 0..2 {
            for s in 0..20 {
                m.observe(
                    h * HOUR + s * 1000,
                    if s % 2 == 0 { -65 } else { -40 },
                    Near,
                );
            }
            segment(&mut m, h * HOUR + 40_000, Away, -90);
        }
        assert_eq!(m.evaluate(2 * HOUR, Policy::default()), None);
    }

    #[test]
    fn updating_one_side_does_not_cool_or_undo_the_other_after_restore() {
        let mut m = Learner::default();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Near, -66, -90);
        }
        let initial = Policy::default();
        let changed = m.evaluate_enabled(2 * HOUR, initial, true, false).unwrap();
        assert_eq!(m.last_updates(), [Some(2 * HOUR), None]);
        let mut copy = Learner::default();
        copy.restore(3 * HOUR, &m.samples());
        copy.set_last_updates(m.last_updates());
        copy.set_previous(m.previous());
        let info = copy.detail(3 * HOUR, changed, true, true);
        assert!(info.contains("离开冷却 23 小时"));
        assert!(info.contains("返回待在场时调整"));
        let next = copy.evaluate(3 * HOUR, changed).unwrap();
        assert_eq!(next.weak_threshold, changed.weak_threshold);
        assert_eq!(copy.last_updates(), [Some(2 * HOUR), Some(3 * HOUR)]);
        assert_eq!(copy.last_update(), Some(3 * HOUR));
        // The return setting failed, but the separately learned departure
        // setting remains valid and keeps its own cooldown on rollback.
        segment(&mut copy, 4 * HOUR, Away, -66);
        assert_eq!(copy.evaluate(5 * HOUR, next), Some(changed));
        assert_eq!(copy.last_updates(), [Some(2 * HOUR), Some(5 * HOUR)]);
        assert!(copy.frozen());
        assert!(
            copy.detail(6 * HOUR, changed, true, true)
                .contains("已回退")
        );
    }

    #[test]
    fn brief_gaps_and_a_known_bad_return_block_further_relaxation() {
        for signal in [-66, -63] {
            let mut m = Learner::default();
            for h in 0..2 {
                pair(&mut m, h * HOUR, Near, -66, -90);
            }
            // Even with a 7s gap, a final timer tick may confirm the return.
            m.observe(2 * HOUR - 1000, signal, Away);
            m.observe(2 * HOUR + 6000, signal, Away);
            assert_eq!(
                m.evaluate_enabled(3 * HOUR, Policy::default(), false, true),
                None
            );
            assert!(m.status().contains("回放"));
        }
    }

    #[test]
    fn explanation_is_read_only_and_omits_expired_and_incomplete_data() {
        let mut m = Learner::default();
        let p = Policy::default();
        segment(&mut m, 0, Active, -56);
        segment(&mut m, HOUR, Near, -58);
        m.observe(2 * HOUR, -86, Away);
        let history = m.samples();
        let now = RETENTION + 20_000;
        let t = m.detail(now, p, false, true);
        assert!(t.contains("桌前 0 · 返回 21 · 离开 0"));
        assert!(t.contains("离开固定"));
        assert!(t.contains("手动返回"));
        assert_eq!(m.samples(), history);
        assert_eq!(m.last_update(), None);
        assert_eq!(m.previous(), None);
        m.set_last_update(Some(now));
        assert_eq!(m.last_updates(), [Some(now); 2]);
        assert!(m.detail(now + DAY - 1, p, true, false).contains("1 分"));
        assert!(!m.detail(now + DAY, p, true, false).contains("冷却"));
        assert!(m.detail(now - 1, p, true, true).contains("系统时间"));
    }

    #[test]
    fn a_continuous_mark_is_not_lost_at_the_top_of_the_hour() {
        let mut m = Learner::default();
        for h in 1..=2 {
            segment(&mut m, h * HOUR - 50_000, Near, -66);
            for i in 0..13 {
                m.observe(h * HOUR - 6000 + i * 1000, -90, Away);
            }
        }
        let p = Policy::default();
        assert!(m.detail(3 * HOUR, p, true, true).contains("离开 26"));
        assert!(m.evaluate(3 * HOUR, p).is_some());
    }

    #[test]
    fn rolling_back_false_locks_must_not_reintroduce_a_known_false_return() {
        let mut m = Learner::default();
        for h in 0..2 {
            pair(&mut m, h * HOUR, Near, -45, -77);
        }
        let initial = Policy::default();
        let next = m.evaluate(2 * HOUR, initial).unwrap();
        assert_eq!((next.weak_threshold, next.threshold), (-78, -63));
        segment(&mut m, 3 * HOUR, Active, -79); // Only the newer setting locks.
        segment(&mut m, 4 * HOUR, Away, -64); // Only the earlier setting returns.
        let safe = m.evaluate(5 * HOUR, next).unwrap();
        assert_eq!(safe.weak_threshold, initial.weak_threshold);
        assert_eq!(safe.threshold, next.threshold);
        assert!(m.frozen());
    }
}
