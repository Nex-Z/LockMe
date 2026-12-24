use crate::{
    Command, active_desktop, now_ms,
    panel::Panel,
    radio::{self, Device, Monitor},
    store::{self, Journal, Profile},
    tray,
};
use lockme_core::{Mode, Phase, Presence, learning::Label};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender},
    time::{Duration, Instant},
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
#[cfg(test)]
mod tests;

fn detector(profile: &Profile) -> Presence {
    // Keep confirmed absence, never old packets, pending hits or confirmation timers.
    let mode = if profile.away {
        Mode::LockedReplay
    } else {
        Mode::Passive
    };
    Presence::new(profile.rules, mode).expect("profile validated on load")
}

fn phase(p: Phase) -> &'static str {
    match p {
        Phase::Waiting => "等待信号",
        Phase::Present => "在场",
        Phase::Leaving => "可能离开",
        Phase::Away => "已离开",
        Phase::Returning => "返回确认",
    }
}

#[derive(Default)]
struct Round {
    samples: u64,
    leaves: u64,
    returns: u64,
    history: VecDeque<(u64, i16, i16)>,
    mark: Option<(Label, u64)>,
}

fn mark_label(mark: Option<(Label, u64)>, now: u64, active: bool) -> Option<Label> {
    match mark {
        Some((Label::Away, start)) if (10000..50000).contains(&now.saturating_sub(start)) => {
            Some(Label::Away)
        }
        Some((Label::Near, start)) if now.saturating_sub(start) < 40000 => Some(Label::Near),
        Some(_) => None,
        None if active => Some(Label::Active),
        _ => None,
    }
}

struct Host {
    tx: SyncSender<Command>,
    root: PathBuf,
    profile: Profile,
    id: String,
    devices: Vec<Device>,
    monitor: Option<Monitor>,
    since: u64,
    retry: u64,
    last_check: u64,
    checkpoint: u64,
    dirty: bool,
    failed: bool,
    paused: bool,
    suspended: bool,
    model: Presence,
    round: Round,
    panel: Option<Panel>,
    events: VecDeque<String>,
    status: String,
    journal: Journal,
}

impl Host {
    fn new(tx: SyncSender<Command>, root: PathBuf) -> Self {
        let (id, keep) = store::preferences(&root);
        let profile = Profile::load(&root, &id, now_ms());
        let model = detector(&profile);
        let journal = Journal::new(&root, keep);
        Self {
            tx,
            root,
            profile,
            id,
            model,
            journal,
            devices: Vec::new(),
            monitor: None,
            since: 0,
            retry: 0,
            last_check: 0,
            checkpoint: now_ms(),
            dirty: false,
            failed: false,
            paused: false,
            suspended: false,
            round: Round::default(),
            panel: None,
            events: VecDeque::new(),
            status: String::new(),
        }
    }
    fn log(&mut self, now: u64, tag: &str, summary: &str) {
        self.journal
            .record(now, tag, None, self.model.snapshot(), self.profile.rules);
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
    fn save(&mut self) {
        self.failed = self.profile.save(&self.root, &self.id).is_err();
        self.dirty = self.failed;
    }
    fn selected(&self) -> Option<usize> {
        self.devices.iter().position(|d| d.id == self.id)
    }
    fn detach(&mut self) {
        self.monitor = None;
        self.round.mark = None;
        if !self.paused {
            self.round.history.clear();
        }
        self.model = detector(&self.profile);
    }
    fn connect(&mut self, refresh: bool) {
        self.detach();
        if self.suspended {
            return;
        }
        self.retry = now_ms() + 15000;
        if refresh {
            match radio::devices() {
                Ok(list) => self.devices = list,
                Err(reason) => {
                    self.status = reason;
                    self.devices.clear();
                    return;
                }
            }
        }
        if self.paused {
            self.status = "已暂停检测".into();
            return;
        }
        let Some(index) = self.selected() else {
            self.status = if self.id.is_empty() {
                "请选择配对设备"
            } else {
                "找不到已选设备，等待重新连接"
            }
            .into();
            if self.id.is_empty() {
                self.retry = u64::MAX;
            }
            return;
        };
        self.since = now_ms();
        match Monitor::start(&self.devices[index].addresses, self.tx.clone()) {
            Ok(m) => {
                self.monitor = Some(m);
                self.last_check = now_ms();
                self.status = "Windows BLE · 被动监听".into();
                self.log(now_ms(), "start", "已开始被动监听");
                if self.profile.away {
                    self.log(
                        now_ms(),
                        "resume_away",
                        "沿用已离开状态，等待新信号确认返回",
                    );
                }
            }
            Err(reason) => self.status = reason,
        }
    }
    fn lost(&mut self, now: u64) {
        self.detach();
        self.status = "监听中断，等待蓝牙恢复".into();
        self.log(now, "lost", "监听中断，已清除旧信号");
        self.retry = now + 5000;
    }
    fn handle(&mut self, c: Command) {
        let now = now_ms();
        match c {
            Command::Reading { unix_ms, dbm } => {
                if self.monitor.is_some() && unix_ms >= self.since && now.abs_diff(unix_ms) <= 5000
                {
                    self.advance(now, Some((unix_ms, dbm)));
                }
            }
            Command::RadioLost => {
                if self.monitor.as_ref().is_some_and(|m| !m.healthy()) {
                    self.lost(now);
                }
            }
            Command::Suspend => {
                self.suspended = true;
                self.detach();
                self.status = "会话暂停".into();
                self.log(now, "suspend", "会话暂停，清除旧信号");
                self.save();
            }
            Command::Resume => {
                if self.suspended {
                    self.suspended = false;
                    self.connect(true);
                }
            }
            Command::User(cmd) => self.user(&cmd, now),
            Command::Exit => {}
        }
    }

    fn user(&mut self, cmd: &str, now: u64) {
        match cmd {
            "open" => {
                if let Some(ui) = &mut self.panel
                    && ui.running()
                {
                    ui.focus();
                    return;
                }
                match Panel::start(self.tx.clone()) {
                    Ok(ui) => self.panel = Some(ui),
                    Err(_) => self.log(now, "panel", "未找到配套实时面板"),
                }
            }
            "logs" => {
                let dir = self.root.join("logs");
                if std::fs::create_dir_all(&dir).is_ok() {
                    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
                }
            }
            "pause" => {
                self.paused = !self.paused;
                self.log(
                    now,
                    "pause",
                    if self.paused {
                        "已暂停检测"
                    } else {
                        "继续检测"
                    },
                );
                self.connect(!self.paused);
            }
            "refresh" => self.connect(true),
            _ if cmd.starts_with("select:") => {
                if let Ok(idx) = cmd[7..].parse::<usize>()
                    && let Some(d) = self.devices.get(idx)
                    && d.id != self.id
                {
                    let id = d.id.clone();
                    self.save();
                    if self.failed || store::select(&self.root, &id).is_err() {
                        self.failed = true;
                        return;
                    }
                    self.id = id;
                    self.profile = Profile::load(&self.root, &self.id, now);
                    self.round = Round::default();
                    self.events.clear();
                    self.paused = false;
                    self.connect(false);
                }
            }
            _ if self.selected().is_none() => {}
            "learning" => {
                self.round.mark = None;
                self.profile.learning = !self.profile.learning;
                if self.profile.learning {
                    self.profile.learner.unfreeze();
                }
                self.log(
                    now,
                    "learning",
                    if self.profile.learning {
                        "已恢复学习"
                    } else {
                        "学习已暂停，已有样本保留"
                    },
                );
                self.save();
            }
            "away" | "near"
                if self.profile.learning && self.monitor.is_some() && self.round.mark.is_none() =>
            {
                let away = cmd == "away";
                self.round.mark = Some((if away { Label::Away } else { Label::Near }, now));
                self.log(
                    now,
                    cmd,
                    if away {
                        "已标记离开，10 秒后采集"
                    } else {
                        "已标记返回，开始采集桌前信号"
                    },
                );
            }
            "near:+1" | "near:-1" | "weak:+1" | "weak:-1" | "undo" | "reset" => {
                let old = self.profile.rules;
                let mut rules = old;
                if cmd == "undo" {
                    let Some(prev) = self.profile.undo.take() else {
                        return;
                    };
                    rules = prev;
                    self.profile.learning = false;
                    self.round.mark = None;
                } else {
                    let delta = if cmd.ends_with("+1") { 1 } else { -1 };
                    if cmd == "reset" {
                        rules = self.profile.base;
                    } else if cmd.starts_with("near:") {
                        rules.threshold += delta;
                    } else {
                        rules.weak_threshold += delta;
                    }
                    if !store::valid(rules) || rules == old {
                        self.log(
                            now,
                            "limit",
                            if old == rules {
                                "已是原参数"
                            } else {
                                "已到范围边界，两个阈值应相隔至少 5 dB"
                            },
                        );
                        return;
                    }
                    self.profile.undo = Some(old);
                }
                self.profile.rules = rules;
                self.profile.learner.set_previous(None);
                self.profile.learner.set_last_update(Some(now));
                self.model = detector(&self.profile);
                self.round.history.clear();
                let action = if cmd == "undo" {
                    "已撤销并暂停学习"
                } else {
                    "已更新阈值"
                };
                self.log(
                    now,
                    "edit",
                    &format!(
                        "{action} · {} / {} dBm",
                        rules.weak_threshold, rules.threshold
                    ),
                );
                self.save();
            }
            _ => {}
        }
    }

    fn advance(&mut self, now: u64, sample: Option<(u64, i16)>) {
        let before = self.model.snapshot();
        let state = self
            .model
            .advance(Duration::from_millis(now), sample.map(|(_, d)| d), None);
        if let Some((stamp, dbm)) = sample {
            self.round.samples += 1;
            self.round
                .history
                .push_back((now, dbm, state.filtered.unwrap_or(dbm)));
            self.journal
                .record(now, "sample", sample, state, self.profile.rules);
            if self.profile.learning
                && let Some(label) = mark_label(self.round.mark, now, active_desktop())
            {
                self.profile.learner.observe(stamp, dbm, label);
                self.dirty = true;
            }
        }
        if before.phase != state.phase {
            if before.locked() != state.locked() {
                self.profile.away = state.locked();
                if self.profile.away {
                    self.round.leaves += 1;
                } else {
                    self.round.returns += 1;
                }
                self.save();
            }
            self.log(now, "phase", phase(state.phase));
        }
    }

    fn tick(&mut self, now: u64) {
        if let Some((label, start)) = self.round.mark
            && now.saturating_sub(start) >= if label == Label::Near { 40000 } else { 50000 }
        {
            self.round.mark = None;
            self.log(now, "marked", "本次标记采样结束");
        }
        if self.monitor.is_none() {
            if now >= self.retry && !self.paused && !self.suspended {
                self.connect(true);
            }
            return;
        }
        if now.saturating_sub(self.last_check) >= 5000 {
            self.last_check = now;
            if self.monitor.as_ref().is_none_or(|m| !m.healthy()) {
                self.lost(now);
                return;
            }
        }
        while self
            .round
            .history
            .front()
            .is_some_and(|r| now.saturating_sub(r.0) > 120000)
        {
            self.round.history.pop_front();
        }
        self.advance(now, None);
        if now.saturating_sub(self.checkpoint) >= 60000 {
            self.checkpoint = now;
            if self.profile.learning
                && self.round.mark.is_none()
                && self.model.snapshot().can_retune()
                && let Some(policy) = self.profile.learner.evaluate(now, self.profile.rules)
                && self.model.retune(policy).is_ok()
            {
                let frozen = self.profile.learner.frozen();
                self.profile.learning = !frozen;
                self.profile.undo = (!frozen).then_some(self.profile.rules);
                self.profile.rules = policy;
                self.dirty = true;
                self.log(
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
                self.save();
            }
        }
    }

    fn publish(&mut self, now: u64) {
        let snapshot = self.model.snapshot();
        let title = if self.paused {
            "已暂停"
        } else if self.suspended {
            "会话暂停"
        } else if self.monitor.is_none() {
            "等待连接"
        } else if self.round.history.is_empty() && self.profile.away {
            "等待返回"
        } else {
            phase(snapshot.phase)
        };
        let status = if self.failed || self.journal.failed {
            "存储失败，请检查本地权限或剩余空间"
        } else {
            &self.status
        };
        let tip = if self.monitor.is_none() || self.failed || self.journal.failed {
            status.to_owned()
        } else {
            format!("{title} · 仅模拟 · 单击打开面板")
        };
        tray::update(tray::Info {
            tip: format!("LockMe Rust · {tip}"),
            paused: self.paused,
            monitoring: self.monitor.is_some(),
            selected: self.selected().is_some(),
            marking: self.round.mark.is_some(),
            learning: self.profile.learning,
            undo: self.profile.undo.is_some(),
        });
        if self.panel.as_mut().is_some_and(|ui| !ui.running()) {
            self.panel = None;
        }
        let Some(ui) = &self.panel else { return };
        let raw = self
            .round
            .history
            .back()
            .filter(|p| self.monitor.is_some() && now.saturating_sub(p.0) <= 8000)
            .map(|p| p.1);
        let [desk, near, away] = self.profile.learner.label_counts();
        let learn_status = if self.selected().is_none() {
            "请选择配对设备，学习记录按设备保存"
        } else if !self.profile.learning && !self.profile.learner.frozen() {
            "学习已暂停，现有样本和参数保留"
        } else {
            self.profile.learner.status()
        };
        let status = if self.failed || self.journal.failed {
            status.to_owned()
        } else {
            match snapshot.phase {
                Phase::Returning => match snapshot.unlock_remaining {
                    Some(t) => format!("持续在场 {t} 秒后确认返回"),
                    None => format!(
                        "强信号 {} / {} 次，等待确认",
                        snapshot.strong_count, self.profile.rules.hits
                    ),
                },
                Phase::Leaving if snapshot.weak_count >= 2 => format!(
                    "弱信号 {} 次，持续 {} 秒",
                    snapshot.weak_count, snapshot.weak_span_s
                ),
                Phase::Leaving => format!(
                    "持续无信号 {} 秒后判定离开",
                    snapshot.leave_remaining.unwrap_or_default()
                ),
                Phase::Waiting if self.monitor.is_some() => "正在等待所选设备的 BLE 广播".into(),
                Phase::Away if self.monitor.is_some() && self.round.history.is_empty() => {
                    "上次已离开，需新的信号确认返回".into()
                }
                Phase::Present if let Some((at, ..)) = self.round.history.back() => {
                    format!("被动监听 · {} 秒前收到信号", now.saturating_sub(*at) / 1000)
                }
                Phase::Present | Phase::Away | Phase::Waiting => status.to_owned(),
            }
        };
        let mark = self
            .round
            .mark
            .map(|(label, start)| {
                let sec = now.saturating_sub(start) / 1000;
                match label {
                    Label::Away if sec < 10 => format!("请带设备离开 · {} 秒后采样", 10 - sec),
                    Label::Away => format!("离开采样 · 剩余 {} 秒", 50_u64.saturating_sub(sec)),
                    _ => format!("桌前采样 · 剩余 {} 秒", 40_u64.saturating_sub(sec)),
                }
            })
            .unwrap_or_default();
        let idx = self.selected();
        let names: Vec<_> = self
            .devices
            .iter()
            .map(|d| {
                d.name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(80)
                    .collect::<String>()
            })
            .collect();
        ui.send(&serde_json::json!({
            "device":idx.map_or("请选择设备",|i|&names[i]),"devices":names,
            "selected":idx.map_or(-1,|i|i as i32),"phase":title,"status":status,"raw":raw,
            "filtered":raw.and(snapshot.filtered),"samples":self.round.samples,
            "near":self.profile.rules.threshold,"weak":self.profile.rules.weak_threshold,
            "leaves":self.round.leaves,"returns":self.round.returns,"paused":self.paused,
            "monitoring":self.monitor.is_some(),"learning":self.profile.learning,"learn_status":learn_status,
            "desk_count":desk,"near_count":near,"away_count":away,"mark":mark,"can_undo":self.profile.undo.is_some(),
            "history":self.round.history,"events":self.events,
        }));
    }
}

fn event_loop(tx: SyncSender<Command>, rx: Receiver<Command>, root: PathBuf) {
    let mut host = Host::new(tx, root);
    host.connect(true);
    let mut tick = Instant::now();
    let mut last = now_ms();
    loop {
        let deadline = host
            .model
            .snapshot()
            .next_deadline
            .map(|d| d.saturating_sub(Duration::from_millis(now_ms())));
        let wait = tick.saturating_duration_since(Instant::now());
        let timeout = deadline.map_or(wait, |d| d.min(wait));
        let pending = rx.recv_timeout(timeout);
        let now = now_ms();
        // Clear stale evidence after a long sleep, clock jump or blocked driver.
        if (now < last || now - last > 12000) && host.monitor.is_some() {
            host.lost(now);
        }
        last = now;
        let due = matches!(&pending, Err(RecvTimeoutError::Timeout));
        match pending {
            Ok(Command::Exit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(cmd) => host.handle(cmd),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if due || tick <= Instant::now() {
            host.tick(now_ms());
            tick = Instant::now() + Duration::from_secs(1);
        }
        host.publish(now_ms());
    }
    host.detach();
    host.save();
}

pub fn run(tx: SyncSender<Command>, rx: Receiver<Command>) {
    let Ok(root) = store::root() else { return };
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        let _ = std::fs::write(root.join("startup-error.txt"), "Windows 蓝牙运行时不可用");
        return;
    }
    event_loop(tx, rx, root);
    unsafe {
        RoUninitialize();
    }
}

#[test]
#[ignore = "requires a paired device and a local Windows Bluetooth adapter"]
fn local_radio_check() {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED).unwrap();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(16);
    let mut host = Host::new(tx, store::root().unwrap());
    eprintln!("Selected a target: {}", !host.id.is_empty());
    host.devices = radio::devices().unwrap();
    eprintln!(
        "Paired groups: {}, matching target: {}",
        host.devices.len(),
        host.selected().is_some()
    );
    let idx = host.selected().unwrap();
    let mon = Monitor::start(&host.devices[idx].addresses, host.tx.clone()).unwrap();
    assert!(mon.healthy());
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(20)),
        Ok(Command::Reading { .. })
    ));
    drop(mon);
    unsafe {
        RoUninitialize();
    }
}
