use crate::{Snapshot, now_ms};

impl Snapshot {
    pub(super) fn demo() -> Self {
        let mut state = Self {
            device: "演示手机".into(),
            devices: vec!["演示手机".into(), "演示手表".into(), "备用设备".into()],
            selected: 0,
            phase: "在场".into(),
            leaves: 1,
            returns: 1,
            learning: true,
            monitoring: true,
            desk_count: 52,
            away_count: 15,
            near_count: 21,
            can_undo: true,
            learn_status: "已记录三组样本，继续观察信号变化".into(),
            events: vec![
                "14:23:18   信号稳定，模拟解锁".into(),
                "14:23:14   检测到设备返回".into(),
                "14:22:58   离开已确认，模拟锁屏".into(),
                "14:22:43   信号持续低于离开阈值".into(),
                "14:22:07   开始检测演示手机".into(),
            ],
            ..Snapshot::waiting("演示数据 · 没有连接蓝牙设备")
        };
        let now = now_ms();
        for i in (0..=119).rev() {
            state.demo_sample(now - i * 1000);
        }
        state
    }

    pub(super) fn demo_sample(&mut self, now: u64) {
        let n = self.samples as f64;
        let fade = (1.0 - ((n - 71.).abs() - 11.) / 11.).clamp(0., 1.);
        let filtered = (-54. + 4.0 * (n * 0.24).sin() + 1.5 * (n * 0.7).cos() - 34. * fade) as i16;
        let raw = filtered + (4.0 * (n * 2.51).sin()) as i16;
        self.history
            .retain(|(t, _, _)| *t >= now.saturating_sub(120000));
        self.history.push((now, raw, filtered));
        self.raw = Some(raw);
        self.filtered = Some(filtered);
        self.samples += 1;
    }

    pub(super) fn demo_action(&mut self, cmd: &str) {
        match cmd {
            "pause" => self.paused = !self.paused,
            "learning" => self.learning = !self.learning,
            "near:+1" => self.near = (self.near + 1).min(-40),
            "near:-1" => self.near = (self.near - 1).max(self.weak + 5),
            "weak:+1" => self.weak = (self.weak + 1).min(self.near - 5),
            "weak:-1" => self.weak = (self.weak - 1).max(-100),
            "undo" => {
                self.learning = false;
                self.can_undo = false;
            }
            "reset" => (self.near, self.weak) = (-65, -80),
            "near" => {
                self.near_count += 1;
                self.learn_status = "演示 · 已增加一个回来样本".into();
            }
            "away" => {
                self.away_count += 1;
                self.learn_status = "演示 · 已增加一个离开样本".into();
            }
            "logs" => self.status = "演示模式不写入日志".into(),
            "refresh" => self.status = "演示设备已刷新".into(),
            other => {
                if let Some((index, device)) = other
                    .strip_prefix("select:")
                    .and_then(|s| s.parse::<usize>().ok())
                    .and_then(|i| self.devices.get(i).map(|d| (i, d.clone())))
                {
                    self.selected = index as i32;
                    self.device = device;
                }
            }
        }
    }
}
