use super::*;
use std::path::Path;

pub(super) struct Track {
    pub id: String,
    pub slot: usize,
    pub profile: Profile,
    pub model: Presence,
    pub features: Features,
    pub round: Round,
    pub dirty: bool,
    pub failed: bool,
    pub events: VecDeque<String>,
}

pub(super) struct Context<'a> {
    pub live: bool,
    pub adaptive: bool,
    pub journal: &'a mut Journal,
    pub root: &'a Path,
}

impl Track {
    pub(super) fn recent_signal(&self, live: bool, now: u64) -> Option<i16> {
        let (at, raw, _) = *self.round.history.back()?;
        (live && now.checked_sub(at)? <= 8_000).then_some(raw)
    }

    pub fn new(root: &Path, id: String, slot: usize, now: u64) -> Self {
        let profile = Profile::load(root, &id, now);
        let model = detector(&profile);
        Self {
            id,
            slot,
            profile,
            model,
            features: Features::default(),
            round: Round::default(),
            dirty: false,
            failed: false,
            events: VecDeque::new(),
        }
    }
    pub fn detach(&mut self, paused: bool) {
        self.features.detach();
        self.round.mark = None;
        if !paused {
            self.round.history.clear();
        }
        self.model = detector(&self.profile);
    }
    pub fn save(&mut self, root: &Path) {
        self.round.detail_at = 0;
        self.failed = !self.profile.damaged && self.profile.save(root, &self.id).is_err();
        self.dirty = self.failed;
    }
    fn record(&self, journal: &mut Journal, now: u64, tag: &str, sample: Option<(u64, i16)>) {
        let tagged;
        let event = if self.slot == 0 {
            tag
        } else {
            tagged = format!("d{}_{}", self.slot + 1, tag);
            &tagged
        };
        journal.record(
            now,
            event,
            sample,
            self.model.snapshot(),
            self.profile.rules,
        );
    }
    pub fn log(&mut self, journal: &mut Journal, now: u64, tag: &str, summary: &str) {
        self.record(journal, now, tag, None);
        self.note(now, tag, summary);
    }
    pub fn note(&mut self, now: u64, tag: &str, summary: &str) {
        self.features.note(now, tag);
        let mut time = windows_sys::Win32::Foundation::SYSTEMTIME::default();
        unsafe {
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time);
        }
        self.events.push_front(format!(
            "{:02}:{:02}:{:02}  {summary}",
            time.wHour, time.wMinute, time.wSecond
        ));
        self.events.truncate(5);
    }

    pub fn advance(
        &mut self,
        cx: &mut Context<'_>,
        now: u64,
        sample: Option<(u64, i16)>,
        classic: Option<u64>,
    ) {
        let before = self.model.snapshot();
        let probe = if sample.is_none() && cx.live {
            self.features.poll_probe(now, self.profile.pace, classic)
        } else {
            None
        };
        let time = Duration::from_millis(now);
        let state = if before.locked()
            && cx.adaptive
            && self.profile.pace == 0
            && self.profile.learning
            && self.profile.auto_near
            && self.round.mark.is_none()
            && !self.features.calibrating(now)
            && self
                .profile
                .learner
                .allows_shorter_wait(now, self.profile.rules)
        {
            self.model
                .advance_adaptive(time, sample.map(|(t, dbm)| (Duration::from_millis(t), dbm)))
        } else {
            self.model.advance(time, sample.map(|(_, d)| d), probe)
        };
        self.features
            .observe(now, sample, before, state, self.profile.rules);
        if let Some((stamp, dbm)) = sample {
            self.round.samples += 1;
            self.round
                .history
                .push_back((now, dbm, state.filtered.unwrap_or(dbm)));
            self.record(cx.journal, now, "sample", sample);
            if self.profile.learning
                && !self.features.calibrating(now)
                && stamp <= now
                && let Some(label) = mark_label(
                    self.round.mark,
                    stamp,
                    self.round.mark.is_none() && now - stamp < 1500 && active_desktop(),
                )
            {
                self.profile.learner.observe(stamp, dbm, label);
                self.dirty = true;
            }
        }
        if before.phase != state.phase {
            if self.model.accelerated() {
                self.log(cx.journal, now, "return_fast", "稳定信号，提前确认返回");
            }
            if before.locked() != state.locked() {
                self.profile.away = state.locked();
                if self.profile.away {
                    self.round.leaves += 1;
                } else {
                    self.round.returns += 1;
                }
                self.save(cx.root);
            }
            self.log(cx.journal, now, "phase", phase(state.phase));
        }
    }
    pub fn checkpoint(
        &mut self,
        root: &Path,
        journal: &mut Journal,
        now: u64,
        can_learn: bool,
    ) -> bool {
        let mut retuned = false;
        if self.profile.learning
            && self.round.mark.is_none()
            && self.model.snapshot().can_retune()
            && !self.features.calibrating(now)
            && can_learn
            && let Some(policy) = self.profile.learner.evaluate_enabled(
                now,
                self.profile.rules,
                self.profile.auto_weak,
                self.profile.auto_near,
            )
            && self.model.retune(policy).is_ok()
        {
            let frozen = self.profile.learner.frozen();
            self.profile.learning = !frozen;
            self.profile.undo = (!frozen).then_some(self.profile.rules);
            self.profile.rules = policy;
            retuned = true;
            self.dirty = true;
            self.log(
                journal,
                now,
                "adapt",
                &format!(
                    "{} · {} / {} dBm",
                    self.profile.learner.status(),
                    policy.weak_threshold,
                    policy.threshold
                ),
            );
        }
        if self.dirty {
            self.save(root);
        }
        retuned
    }
}
