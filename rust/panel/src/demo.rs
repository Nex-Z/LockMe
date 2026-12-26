use crate::{
    Options, Snapshot,
    group::{Edit, Member},
    now_ms,
};

fn demo_member(index: usize, name: &str, anchor: bool) -> Member {
    Member {
        index,
        name: name.to_owned(),
        available: true,
        anchor,
        primary: anchor,
        unlock: anchor,
        phase: "在场".into(),
        reason: "信号稳定，已确认在场".into(),
        ..Default::default()
    }
}

impl Snapshot {
    pub(super) fn demo() -> Self {
        let mut state = Self {
            device: "演示手机".into(),
            devices: vec!["演示手机".into(), "演示手表".into(), "备用设备".into()],
            selected: 0,
            demo_connection_locks: vec![false; 3],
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
            options: Options {
                device_key: "demo0".into(),
                connection_lock: Some(false),
                connections: vec!["未连接".into(), "已连接".into(), "已连接".into()],
                signals: vec![None; 3],
                members: vec![
                    demo_member(0, "演示手机", true),
                    demo_member(1, "演示手表", false),
                ],
                lock_policy: "primary".into(),
                unlock_policy: "primary".into(),
                group_status: "演示数据，设备与策略的修改仅在本次演示中有效。".into(),
                quality: "最近 2 分钟  ·  120 次采样  ·  最长间隔 1 秒".into(),
                quality_hint: "广播稳定".into(),
                learning_detail:
                    "本设备已积累三类样本。信号变化达到调整条件时，会分别更新离开和返回阈值。"
                        .into(),
                mode: "simulate".into(),
                saved_mode: "simulate".into(),
                supports_unlock_only: true,
                protection: "仅模拟 · 不执行系统锁屏或解锁".into(),
                can_protect: true,
                can_unlock: true,
                can_revoke: true,
                can_boot: true,
                component: "本机授权已就绪 · 演示状态".into(),
                boot_status: "开机检测尚未配置 · 演示状态".into(),
                keep_days: 14,
                leave_s: 15,
                window_s: 10,
                hits: 2,
                unlock_s: 3,
                auto_near: true,
                auto_weak: true,
                classic: true,
                export_count: 120,
                probe: "有响应".into(),
                probe_ms: Some(147),
                history_lines: vec![
                    "12-25 14:20 · 样本 325 · 离开 1 · 返回 1".into(),
                    "12-24 19:30 · 样本 781 · 离开 2 · 返回 2 · 系统锁/解 2/2 · 请求后解锁 1"
                        .into(),
                    "12-24 10:45 · 样本 409 · 离开 2 · 返回 2".into(),
                ],
                stats: "本轮判定离开 1 次，返回 1 次。".into(),
                ..Default::default()
            },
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
        for m in &mut self.options.members {
            let offset = m.index as i16 * 3;
            m.raw = Some(raw - offset);
            m.filtered = Some(filtered - offset);
            self.options.signals[m.index] = m.raw;
        }
        let offset = self.selected.max(0) as i16 * 3;
        let (filtered, raw) = (filtered - offset, raw - offset);
        self.history
            .retain(|(t, _, _)| *t >= now.saturating_sub(120000));
        self.history.push((now, raw, filtered));
        self.raw = Some(raw);
        self.filtered = Some(filtered);
        self.samples += 1;
        self.options.export_count = self.samples;
    }

    pub(super) fn demo_action(&mut self, cmd: &str) {
        let cmd = cmd
            .strip_suffix(&format!(":{}", self.options.device_key))
            .unwrap_or(cmd);
        if let Some(change) = Edit::parse(cmd) {
            if change.allowed(self) {
                self.demo_group(change);
            }
            return;
        }
        let o = &mut self.options;
        o.feedback = "演示数据 · 不会更改任何系统设置".into();
        match cmd {
            "pause" => {
                self.paused = !self.paused;
                if self.paused {
                    o.signals.fill(None);
                }
            }
            "link:on" | "link:off" => {
                if let Some(saved) = self.demo_connection_locks.get_mut(self.selected as usize) {
                    *saved = cmd == "link:on";
                    o.connection_lock = Some(*saved);
                    o.feedback = "演示数据 · 当前设备的连接辅助锁屏设置已更新".into();
                }
            }
            "learning" => self.learning = !self.learning,
            "auto_weak" => o.auto_weak = !o.auto_weak,
            "auto_near" => o.auto_near = !o.auto_near,
            "reset_learning" => {
                self.desk_count = 0;
                self.near_count = 0;
                self.away_count = 0;
                self.can_undo = false;
                self.learn_status = "等待新的走动样本".into();
                o.learning_detail = "已清空本设备的学习记录，当前阈值保持不变。".into();
                o.feedback = o.learning_detail.clone();
            }
            "startup" => o.startup = !o.startup,
            "background" => o.background = !o.background,
            "cal_start" | "cal_retry_near" | "cal_retry_away" => {
                o.calibration =
                    "演示校准结果 · 桌前 18 条，离开 15 条。建议返回 −64 dBm，离开 −79 dBm。"
                        .into();
                o.cal_ready = true;
                o.cal_done = true;
            }
            "cal_apply" => {
                self.near = -64;
                self.weak = -79;
                o.cal_ready = false;
                o.feedback = "演示数据 · 已应用建议阈值".into();
            }
            "cal_export" | "export" => o.feedback = "演示模式不写入真实文件".into(),
            "revoke" | "enroll" => {
                o.can_unlock = cmd == "enroll";
                o.can_revoke = o.can_unlock;
                o.can_enroll = !o.can_unlock;
                o.component = if o.can_unlock {
                    "演示授权已就绪"
                } else {
                    "演示授权已撤销"
                }
                .into();
            }
            "boot" | "boot_remove" => {
                o.can_boot = cmd == "boot_remove";
                o.can_boot_remove = !o.can_boot;
                o.boot_status = if o.can_boot {
                    "演示开机检测已关闭"
                } else {
                    "演示开机检测已开启"
                }
                .into();
            }
            _ if cmd.starts_with("mode:") => {
                o.mode = cmd.split(':').nth(1).unwrap_or("simulate").to_owned();
                o.saved_mode.clone_from(&o.mode);
                o.armed = o.mode != "simulate";
                o.protection = format!(
                    "演示 · {} · 不执行系统操作",
                    crate::controls::mode_title(&o.mode)
                );
            }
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
            "pair" => o.radio_notice = "演示模式不会打开 Windows 蓝牙设置".into(),
            "refresh" => o.radio_notice = format!("已刷新 {} 台演示设备", self.devices.len()),
            other => {
                if let Some((key, value)) = other.split_once(':') {
                    let adjust = |n: u64, min, max| {
                        (if value == "+1" {
                            n + 1
                        } else {
                            n.saturating_sub(1)
                        })
                        .clamp(min, max)
                    };
                    match key {
                        "keep_days" => o.keep_days = value.parse().unwrap_or(o.keep_days),
                        "pace" => o.pace = value.parse().unwrap_or(o.pace),
                        "leave_s" => o.leave_s = adjust(o.leave_s, 5, 60),
                        "window_s" => o.window_s = adjust(o.window_s, 6, 30),
                        "hits" => o.hits = adjust(o.hits, 1, 5),
                        "unlock_s" => o.unlock_s = adjust(o.unlock_s, 0, 5),
                        _ => {}
                    }
                }
                if let Some((index, device)) = other
                    .strip_prefix("select:")
                    .and_then(|s| s.parse::<usize>().ok())
                    .and_then(|i| self.devices.get(i).map(|d| (i, d.clone())))
                {
                    self.selected = index as i32;
                    self.device = device;
                    o.device_key = format!("demo{index}");
                    o.connection_lock = self.demo_connection_locks.get(index).copied();
                }
            }
        }
    }

    fn demo_group(&mut self, edit: Edit) {
        let o = &mut self.options;
        let members = &mut o.members;
        match edit {
            Edit::Add(i) => members.push(demo_member(i, &self.devices[i], false)),
            Edit::Remove(i) => {
                members.retain(|m| m.index != i);
                let primary_missing = !members.iter().any(|m| m.primary);
                if let Some(anchor) = members.iter_mut().find(|m| m.anchor) {
                    if primary_missing {
                        anchor.primary = true;
                    }
                    if self.selected == i as i32 {
                        self.selected = anchor.index as i32;
                    }
                }
            }
            Edit::Single(i) => {
                *members = vec![demo_member(i, &self.devices[i], true)];
                self.selected = i as i32;
                o.lock_policy = "primary".into();
                o.unlock_policy = "primary".into();
            }
            Edit::Trust(i) | Edit::Untrust(i) => {
                if let Some(m) = members.iter_mut().find(|m| m.index == i) {
                    m.unlock = matches!(edit, Edit::Trust(_));
                }
            }
            Edit::Primary(i) => {
                for m in members {
                    m.primary = m.index == i
                }
            }
            Edit::Lock(p) => o.lock_policy = p.id.into(),
            Edit::Unlock(p) => o.unlock_policy = p.id.into(),
        }
        self.device = self.devices[self.selected as usize].clone();
        o.device_key = format!("demo{}", self.selected);
        o.connection_lock = self
            .demo_connection_locks
            .get(self.selected as usize)
            .copied();
        o.group_issue = !o
            .members
            .iter()
            .any(|m| m.unlock && (o.unlock_policy != "primary" || m.primary));
        o.group_status = if o.group_issue {
            "没有符合策略且允许解锁的设备，须手动登录。"
        } else {
            "演示数据，设备与策略的修改仅在本次演示中有效。"
        }
        .into();
        o.feedback = "已更新演示设备与策略，不执行系统操作。".into();
    }
}
