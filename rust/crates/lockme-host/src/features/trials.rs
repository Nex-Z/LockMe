//! Score only explicit walk marks. They never change the presence detector.
#[derive(Default)]
struct Score {
    hits: u64,
    extras: u64,
    delay_ms: u64,
}

impl Score {
    fn average(&self) -> String {
        if self.hits == 0 {
            "—".into()
        } else {
            format!("{:.1}s", self.delay_ms as f64 / self.hits as f64 / 1000.)
        }
    }
}

#[derive(Default)]
pub(super) struct Stats {
    marks: u64,
    finished: bool,
    pending: Option<(u64, bool)>,
    leave: Score,
    back: Score,
}

impl Stats {
    pub fn mark(&mut self, at: u64, away: bool) -> bool {
        if self.finished && away {
            *self = Self::default();
        }
        if self.finished {
            return false;
        }
        if self.marks.is_multiple_of(2) != away {
            return false;
        }
        self.pending = Some((at, away));
        self.marks += 1;
        true
    }

    // The caller supplies actual state transitions, never periodic snapshots.
    pub fn transition(&mut self, at: u64, away: bool) {
        if self.finished {
            return;
        }
        let score = if away {
            &mut self.leave
        } else {
            &mut self.back
        };
        match self.pending {
            Some((marked, target)) if target == away && marked <= at => {
                score.hits += 1;
                score.delay_ms = score.delay_ms.saturating_add(at - marked);
                self.pending = None;
            }
            _ => score.extras += 1,
        }
    }

    pub fn finish(&mut self) {
        self.pending = None;
        self.finished = true;
    }

    fn misses(&self) -> u64 {
        self.marks - self.leave.hits - self.back.hits - u64::from(self.pending.is_some())
    }

    pub fn summary(&self) -> String {
        if self.marks == 0 {
            return "尚未标记走动，暂不评分".into();
        }
        let status = match self.pending {
            Some((_, true)) => " · 待离开",
            Some((_, false)) => " · 待返回",
            None => "",
        };
        format!(
            "{} 趟 · 误离/返 {}/{} · 漏判 {} · 平均 {}/{}{status}",
            self.marks / 2,
            self.leave.extras,
            self.back.extras,
            self.misses(),
            self.leave.average(),
            self.back.average()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alternating_marks_and_latency() {
        let mut s = Stats::default();
        assert!(!s.mark(0, false));
        for (away, mark, event) in [
            (true, 1000, 25250),
            (false, 80000, 90000),
            (true, 100000, 120750),
            (false, 150000, 153000),
        ] {
            assert!(s.mark(mark, away));
            assert!(!s.mark(mark, away));
            s.transition(event, away);
        }
        assert_eq!(s.misses(), 0);
        assert_eq!(s.leave.average(), "22.5s");
        assert_eq!(s.back.average(), "6.5s");
    }

    #[test]
    fn early_extras_do_not_consume_future_marks() {
        let mut s = Stats::default();
        s.transition(10000, true);
        assert!(s.summary().contains("暂不评分"));
        s.mark(13000, true);
        s.transition(19000, false);
        s.mark(23000, false);
        assert_eq!(s.misses(), 1);
        s.finish();
        s.finish();
        assert_eq!((s.misses(), s.leave.extras, s.back.extras), (2, 1, 1));
    }

    #[test]
    fn an_interrupted_leave_can_be_restarted() {
        let mut s = Stats::default();
        assert!(s.mark(0, true));
        s.finish();
        assert_eq!(s.misses(), 1);
        assert!(!s.mark(1000, false));
        assert!(s.mark(5000, true));
        s.transition(8000, true);
        assert_eq!((s.marks, s.leave.hits, s.misses()), (1, 1, 0));
    }
}
