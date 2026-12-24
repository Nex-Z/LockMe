use lockme_core::Policy;

const STEP: u64 = 30_000;
const MOVE: u64 = 15_000;

#[derive(Default)]
pub(super) struct Calibration {
    start: u64,
    retry: Option<usize>,
    last: Option<u64>,
    points: [Vec<i16>; 2],
}

impl Calibration {
    pub fn new(start: u64) -> Self {
        Self {
            start,
            ..Self::default()
        }
    }

    pub fn retry(&mut self, start: u64, away: bool) {
        let index = usize::from(away);
        self.start = start;
        self.retry = Some(index);
        self.last = None;
        self.points[index].clear();
    }

    fn duration(&self) -> u64 {
        match self.retry {
            Some(0) => STEP,
            Some(_) => MOVE + STEP,
            None => 2 * STEP + MOVE,
        }
    }

    pub fn done(&self, now: u64) -> bool {
        now.saturating_sub(self.start) >= self.duration()
    }

    // Classify by Windows' sample timestamp, so delivery jitter cannot move a
    // desk reading into the away sample or vice versa.
    pub fn observe(&mut self, now: u64, stamp: u64, dbm: i16) {
        if !(-126..=20).contains(&dbm)
            || stamp < self.start
            || stamp > now
            || now - stamp > 5000
            || self.done(stamp)
            || self.last.is_some_and(|t| stamp.saturating_sub(t) < 1000)
        {
            return;
        }
        let elapsed = stamp - self.start;
        let part = if self.retry != Some(1) && elapsed < STEP {
            0
        } else if elapsed >= self.duration() - STEP {
            1
        } else {
            return;
        };
        self.points[part].push(dbm);
        self.last = Some(stamp);
    }

    pub fn proposal(&self, p: Policy) -> Result<Policy, &'static str> {
        if self.points[0].len() < 6 {
            return Err("桌前需要至少 6 个有效样本");
        }
        if self.points[1].len() < 6 {
            return Err("离开位置需要至少 6 个有效样本");
        }
        let [near, _, _] = summary(&self.points[0]);
        let [_, _, far] = summary(&self.points[1]);
        let low = (far + 2).max(-100);
        let high = (near - 2).min(-40);
        if low > -50 || high - low < 5 {
            return Err("信号区间重叠或超出范围，请保留原参数并补测");
        }
        let spare = (high - low - 5) / 3;
        Ok(Policy {
            weak_threshold: (low + spare).min(-50),
            threshold: high - spare,
            ..p
        })
    }

    pub fn status(&self, now: u64, rules: Policy) -> String {
        let elapsed = now.saturating_sub(self.start);
        let counts = format!(
            "桌前 {} · 离开 {}",
            self.points[0].len(),
            self.points[1].len()
        );
        if self.done(now) {
            return match self.proposal(rules) {
                Ok(p) => format!(
                    "{counts} · 建议离开 {} / 返回 {} dBm",
                    p.weak_threshold, p.threshold
                ),
                Err(reason) => format!("{counts} · {reason}"),
            };
        }
        let (stage, end) = if self.retry != Some(1) && elapsed < STEP {
            ("桌前正常使用", STEP)
        } else if elapsed < self.duration() - STEP {
            ("请带手机前往锁屏位置", self.duration() - STEP)
        } else {
            ("在锁屏位置停留", self.duration())
        };
        format!(
            "{stage} · 剩余 {} 秒 · {counts}",
            (end - elapsed).div_ceil(1000)
        )
    }

    pub fn csv(&self) -> String {
        let mut text = String::from(
            "采集场景,有效样本数,中位数_dBm,P10_dBm,P90_dBm,建议离开_dBm,建议返回_dBm,说明\r\n",
        );
        let note = match self.proposal(Policy::default()) {
            Ok(p) => format!("{},{},信号可区分", p.weak_threshold, p.threshold),
            Err(reason) => format!(",,{reason}"),
        };
        for (name, points) in ["桌前", "离开"].iter().zip(&self.points) {
            let stats = if points.is_empty() {
                ",,".to_string()
            } else {
                let [lo, mid, hi] = summary(points);
                format!("{mid},{lo},{hi}")
            };
            text.push_str(&format!("{name},{},{stats},{note}\r\n", points.len()));
        }
        text
    }
}

// Same nearest-rank tails and round-half-away-from-zero median as Calibration.cs.
fn summary(points: &[i16]) -> [i16; 3] {
    let mut sorted = points.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let tail = (n - 1 + 5) / 10;
    let mid = sorted[(n - 1) / 2] + sorted[n / 2];
    [sorted[tail], (mid + mid.signum()) / 2, sorted[n - 1 - tail]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_distribution_limits_and_overlap() {
        let mut c = Calibration::new(0);
        c.points = [vec![-47, -52, -56, -49, -50, -51], vec![-84; 6]];
        assert_eq!(summary(&c.points[0]), [-52, -51, -49]);
        let p = Policy {
            hits: 4,
            ..Policy::default()
        };
        assert_eq!(
            c.proposal(p),
            Ok(Policy {
                threshold: -61,
                weak_threshold: -75,
                ..p
            })
        );
        c.points = [
            vec![-126, -52, -52, -52, -52, -52],
            vec![-84, -84, -84, -84, -84, 20],
        ];
        assert_eq!(c.proposal(p).unwrap().threshold, -61);
        for (near, far, expected) in [
            (-65, -73, None),
            (-94, -110, None),
            (-30, -51, None),
            (-65, -74, Some((-72, -67))),
            (-93, -102, Some((-100, -95))),
            (-43, -52, Some((-50, -45))),
        ] {
            c.points = [vec![near; 6], vec![far; 6]];
            assert_eq!(
                c.proposal(p).ok().map(|r| (r.weak_threshold, r.threshold)),
                expected
            );
        }
        c.points[0].pop();
        assert!(c.proposal(p).is_err());
    }

    #[test]
    fn clock_boundaries_drop_transit_and_retry_one_side() {
        let mut c = Calibration::new(0);
        for at in [0, 900, 29900, 30000, 44900, 45000, 74900, 75000] {
            c.observe(at + 1000, at, -70);
        }
        c.observe(75000, 65000, -65);
        assert_eq!(c.points, [vec![-70; 2], vec![-70; 2]]);
        assert!(c.done(75000));
        c.retry(80000, false);
        c.observe(80000, 80000, -55);
        c.observe(110000, 110000, -55);
        assert_eq!(c.points, [vec![-55], vec![-70; 2]]);
        c.retry(110000, true);
        c.observe(124900, 124900, -80);
        c.observe(125000, 125000, -85);
        c.observe(155000, 155000, -80);
        assert_eq!(c.points, [vec![-55], vec![-85]]);
        assert!(c.done(155000));
    }
}
