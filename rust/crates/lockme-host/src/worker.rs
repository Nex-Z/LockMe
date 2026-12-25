use crate::{
    Command, active_desktop,
    automation::{self, Automation},
    features::{Action, Features},
    now_ms,
    panel::Panel,
    radio::{self, Device, Monitor},
    setup,
    store::{self, Journal, Profile},
    tray,
};
use lockme_core::{Mode, Phase, Presence, learning::Label, protection::Behavior};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender},
    time::{Duration, Instant},
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
mod quality;
#[cfg(test)]
mod tests;
const DAMAGED: &str = "设备配置无法读取，仅模拟。请备份并修复配置后刷新";
const UNSAVED: &str = "仅本次生效，重启可能恢复原保护。请检查磁盘权限和空间，点击刷新重试";

fn report_mode(
    payload: &mut serde_json::Value,
    effective: Behavior,
    saved: Behavior,
    status: &str,
) {
    payload["mode"] = effective.label().into();
    payload["saved_mode"] = saved.label().into();
    if effective != saved {
        payload["protection"] = format!("自动解锁已暂停 · {status}").into();
    }
}

fn detector(profile: &Profile) -> Presence {
    // Keep confirmed absence, never old packets, pending hits or confirmation timers.
    let mode = if profile.pace > 0 {
        Mode::Mixed
    } else {
        Mode::Passive
    };
    Presence::resume(profile.rules, mode, profile.away).expect("profile validated on load")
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
    detail: String,
    detail_at: u64,
}

fn mark_label(mark: Option<(Label, u64)>, now: u64, active: bool) -> Option<Label> {
    match mark {
        Some((Label::Away, start)) if (10000..50000).contains(&now.saturating_sub(start)) => {
            Some(Label::Away)
        }
        Some((Label::Near, start)) if now.checked_sub(start).is_some_and(|age| age < 40000) => {
            Some(Label::Near)
        }
        Some(_) => None,
        None if active => Some(Label::Active),
        _ => None,
    }
}

struct Host {
    boot_check: Option<crate::boot_report::Check>,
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
    resume_at: Option<u64>,
    suspended: bool,
    model: Presence,
    round: Round,
    panel: Option<Panel>,
    events: VecDeque<String>,
    status: String,
    journal: Journal,
    automation: Automation,
    features: Features,
    settings: store::Settings,
    key: String,
    managing: bool,
    feedback: String,
    wait_display: bool,
    wait_unlock: bool,
}

impl Host {
    fn new(tx: SyncSender<Command>, root: PathBuf) -> Self {
        let (id, keep) = store::preferences(&root);
        let profile = Profile::load(&root, &id, now_ms());
        let model = detector(&profile);
        let settings = store::Settings::load(&root, keep);
        let journal = Journal::new(&root, settings.keep_days);
        Self {
            boot_check: None,
            settings,
            automation: Automation::default(),
            features: Features::default(),
            key: String::new(),
            managing: false,
            feedback: String::new(),
            wait_display: false,
            wait_unlock: false,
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
            resume_at: None,
            suspended: false,
            round: Round::default(),
            panel: None,
            events: VecDeque::new(),
            status: String::new(),
        }
    }
    fn log(&mut self, now: u64, tag: &str, summary: &str) {
        self.features.note(now, tag);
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
        self.round.detail_at = 0;
        if self.profile.damaged {
            self.dirty = false;
            self.failed = false;
            return;
        }
        // Commit the profile last. In particular a failed selection import
        // must never report a cancelled reset after erasing samples on disk.
        self.failed = self.persist().is_err();
        self.dirty = self.failed;
        if !self.failed && self.feedback == UNSAVED {
            self.feedback = "设置已保存".into();
        }
    }
    fn persist(&self) -> std::io::Result<()> {
        if !self.id.is_empty() && !self.root.join("selected.json").try_exists()? {
            store::select(&self.root, &self.id)?;
        }
        self.profile.save(&self.root, &self.id)
    }
    fn selected(&self) -> Option<usize> {
        self.devices.iter().position(|d| d.id == self.id)
    }
    fn detach(&mut self) {
        self.automation.stop();
        self.features.detach();
        self.wait_display = false;
        self.wait_unlock = false;
        self.key = lockme_platform::vault::random::<8>()
            .map(|v| format!("{:016X}", u64::from_le_bytes(v)))
            .unwrap_or_default();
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
        if self.profile.pace > 0 && self.classic().is_none() {
            self.status = "经典蓝牙端点不可用，请切换到纯 BLE".into();
            return;
        }
        self.since = now_ms();
        match Monitor::start(&self.devices[index].addresses, self.tx.clone()) {
            Ok(m) => {
                self.monitor = Some(m);
                self.last_check = now_ms();
                self.status = if self.profile.pace == 0 {
                    "Windows BLE · 被动监听"
                } else {
                    "BLE 与经典蓝牙混合检测"
                }
                .into();
                self.log(now_ms(), "start", "已开始监听");
                self.wait_display =
                    self.profile.behavior == Behavior::Wake && self.automation.display.is_none();
                if !self.managing && self.profile.behavior != Behavior::Simulate {
                    self.restore(now_ms());
                }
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
                self.automation.on_display(None);
                self.detach();
                self.status = "会话暂停".into();
                self.log(now, "suspend", "会话暂停，清除旧信号");
                self.save();
            }
            Command::Resume => {
                if self.suspended {
                    self.suspended = false;
                    // Display may not have changed during suspend. Request a
                    // fresh initial notification instead of reusing stale state.
                    tray::refresh_display();
                    self.connect(true);
                }
            }
            Command::Session(locked) => {
                if let Some((tag, msg)) = self.automation.session(locked) {
                    self.log(now, tag, msg)
                }
                if lockme_platform::session::locked() == Some(locked) {
                    if let Some(panel) = &mut self.panel {
                        panel.session(locked);
                    }
                    if locked {
                        if self.automation.enabled() {
                            self.since = now;
                        }
                        self.log(now, "system_lock", "Windows 已锁定")
                    } else {
                        self.log(now, "system_unlock", "Windows 已解锁");
                        if self.wait_unlock && self.monitor.is_some() && !self.managing {
                            self.restore(now);
                        }
                    }
                }
            }
            Command::Display(value) => {
                if self.automation.enabled()
                    && self.profile.behavior == Behavior::Wake
                    && self.automation.display == Some(false)
                    && value == Some(true)
                {
                    // Windows may deliver a buffered advertisement after a wake.
                    self.since = now;
                }
                self.automation.on_display(value);
                if value.is_some() && self.wait_display && self.monitor.is_some() && !self.managing
                {
                    self.wait_display = false;
                    self.restore(now);
                }
            }
            Command::Managed(result) => {
                self.managing = false;
                self.automation.invalidate();
                let message = result.err().unwrap_or_else(|| "系统设置已更新".into());
                self.log(now, "setup", &message);
                self.feedback = message;
            }
            Command::User(cmd) => self.user(&cmd, now),
            Command::Exit => {}
        }
    }

    fn classic(&self) -> Option<u64> {
        self.devices.get(self.selected()?)?.classic
    }
    fn restore(&mut self, now: u64) {
        self.wait_unlock = lockme_platform::session::locked() == Some(true);
        if self.wait_unlock {
            self.log(now, "protection", "手动登录后恢复保护");
            return;
        }
        self.since = now;
        let desired = if self.wait_display {
            Behavior::Lock
        } else {
            self.profile.behavior
        };
        if !self.automation.start(desired, &self.id) && desired.automatic() {
            self.log(now, "refused", self.automation.status());
            self.automation.start(Behavior::Lock, &self.id);
        }
        self.log(now, "protection", self.automation.status());
    }
    fn edit_rules(&mut self, next: lockme_core::Policy, now: u64) {
        self.profile
            .learner
            .manual_edit(self.profile.rules, next, now);
        self.profile.rules = next;
        self.model = detector(&self.profile);
        self.round.history.clear();
        self.since = now;
        self.automation.reconfirm();
    }
    fn user(&mut self, cmd: &str, now: u64) {
        if self.profile.damaged
            && !matches!(
                cmd,
                "open"
                    | "help"
                    | "logs"
                    | "exports"
                    | "history"
                    | "export"
                    | "pause"
                    | "pause15"
                    | "refresh"
                    | "revoke"
                    | "boot_remove"
                    | "startup"
                    | "background"
            )
            && !cmd.starts_with("select:")
            && !cmd.starts_with("keep_days:")
        {
            self.feedback = DAMAGED.into();
            return;
        }
        // A panel snapshot may be out of date by the time confirmation arrives.
        // Reject unbound or stale actions even if the selected names are equal.
        let cmd = match cmd.split_once(':') {
            Some((action @ ("reset_learning" | "boot" | "enroll" | "cal_apply"), key))
                if !key.is_empty() && key == self.key && self.selected().is_some() =>
            {
                action
            }
            _ if matches!(
                cmd.split(':').next(),
                Some("reset_learning" | "boot" | "enroll" | "cal_apply")
            ) =>
            {
                self.feedback = "设备已变化，请重新确认".into();
                return;
            }
            _ => cmd,
        };
        if self.managing && !matches!(cmd, "open" | "logs" | "help") {
            return;
        }
        if !matches!(cmd, "open" | "logs" | "help") {
            self.feedback.clear();
        }
        if self.automation.enabled()
            && !matches!(cmd, "open" | "logs" | "help")
            && lockme_platform::session::locked() != Some(false)
        {
            return;
        }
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
            "help" => {
                if let Ok(exe) = std::env::current_exe() {
                    let file = exe.with_file_name("GUIDE.md");
                    if file.is_file()
                        && std::process::Command::new("notepad.exe")
                            .arg(file)
                            .spawn()
                            .is_ok()
                    {
                        return;
                    }
                }
                self.feedback = "未找到配套的 GUIDE.md".into();
            }
            "logs" | "exports" => {
                let dir = self.root.join(cmd);
                if std::fs::create_dir_all(&dir).is_ok() {
                    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
                }
            }
            "pause" | "pause15" => {
                self.resume_at = (cmd == "pause15").then(|| now.saturating_add(900_000));
                self.paused = self.resume_at.is_some() || !self.paused;
                self.log(
                    now,
                    "pause",
                    if self.resume_at.is_some() {
                        "已暂停检测 15 分钟"
                    } else if self.paused {
                        "已暂停检测"
                    } else {
                        "继续检测"
                    },
                );
                self.connect(!self.paused);
            }
            "refresh" => {
                if self.profile.damaged {
                    self.profile = Profile::load(&self.root, &self.id, now);
                    self.round = Round::default();
                    self.features = Features::default();
                    self.feedback = if self.profile.damaged {
                        DAMAGED
                    } else {
                        "已重新加载设备配置"
                    }
                    .into();
                } else if self.failed {
                    self.save();
                    self.feedback = if self.failed {
                        UNSAVED
                    } else {
                        "设置已保存"
                    }
                    .into();
                }
                self.connect(true);
            }
            _ if cmd.starts_with("select:") => {
                let Some((index, key)) = cmd[7..].split_once(':') else {
                    return;
                };
                if key.is_empty() || key != self.key {
                    self.feedback = "设备列表已变化，请重新选择".into();
                    return;
                }
                if let Ok(idx) = index.parse::<usize>()
                    && let Some(d) = self.devices.get(idx)
                    && d.id != self.id
                {
                    let id = d.id.clone();
                    self.save();
                    if self.failed || store::select(&self.root, &id).is_err() {
                        self.failed = true;
                        self.feedback = "无法保存，设备未切换".into();
                        return;
                    }
                    self.id = id;
                    self.profile = Profile::load(&self.root, &self.id, now);
                    self.features = Features::default();
                    self.round = Round::default();
                    self.events.clear();
                    self.paused = false;
                    self.resume_at = None;
                    self.connect(false);
                }
            }
            "startup" => {
                self.feedback = if automation::set_startup(!automation::startup()) {
                    "已更新登录后自启设置"
                } else {
                    "设置失败，请检查自启项是否由其他路径管理"
                }
                .into();
                self.automation.invalidate();
            }
            "background" | "keep_days:0" | "keep_days:7" | "keep_days:14" | "keep_days:30"
            | "keep_days:60" | "keep_days:90" => {
                let mut next = store::Settings { ..self.settings };
                if cmd == "background" {
                    next.background = !next.background
                } else if let Ok(n) = cmd[10..].parse() {
                    next.keep_days = n
                }
                if next.save(&self.root) {
                    if self.settings.keep_days != next.keep_days {
                        self.journal.set_retention(next.keep_days)
                    }
                    self.settings = next;
                    self.feedback = "设置已保存".into();
                } else {
                    self.feedback = "无法写入本地设置".into()
                }
            }
            "enroll" | "revoke" | "boot" | "boot_remove" => {
                self.automation.invalidate();
                let info = self
                    .automation
                    .view(&self.id, self.monitor.is_some(), self.managing);
                if info[format!("can_{cmd}")] != true {
                    return;
                }
                let device = match self.selected() {
                    Some(i) => self.devices[i].clone(),
                    None if matches!(cmd, "revoke" | "boot_remove") => Device {
                        id: String::new(),
                        name: String::new(),
                        classic: None,
                        addresses: vec![],
                    },
                    None => return,
                };
                let tx = self.tx.clone();
                let cmd = cmd.to_string();
                let rules = self.profile.rules;
                self.managing = std::thread::Builder::new()
                    .name("LockMe setup".into())
                    .spawn(move || {
                        let _ = tx.send(Command::Managed(setup::launch(&cmd, &device, rules)));
                    })
                    .is_ok();
                self.feedback = if self.managing {
                    "请在系统对话框中确认操作"
                } else {
                    "无法启动设置"
                }
                .into();
            }
            _ if cmd.starts_with("mode:") => {
                let Some((value, key)) = cmd[5..].split_once(':') else {
                    return;
                };
                let Some(mode) = Behavior::parse(value) else {
                    return;
                };
                if self.id.is_empty() || key.is_empty() || self.key != key {
                    return;
                }
                if mode != Behavior::Simulate
                    && (self.monitor.is_none()
                        || self.round.mark.is_some()
                        || self.features.calibrating(now))
                {
                    return;
                }
                let was_protected = self.automation.enabled();
                self.wait_display = false;
                self.wait_unlock = false;
                if self.automation.start(mode, &self.id) {
                    self.since = now;
                    self.profile.behavior = mode;
                    self.features.detach();
                    self.model = detector(&self.profile);
                    self.save();
                } else {
                    self.log(now, "refused", self.automation.status());
                    if was_protected {
                        self.automation.start(Behavior::Lock, &self.id);
                    }
                }
                self.feedback = if self.failed {
                    UNSAVED
                } else {
                    self.automation.status()
                }
                .into();
                self.log(now, "protection", self.automation.status());
            }
            _ if self.selected().is_none() && !matches!(cmd, "history" | "export") => {}
            "reset_learning" => {
                if self.round.mark.is_some() || self.features.calibrating(now) {
                    self.feedback = "请先结束标记或校准，再清空样本".into();
                    return;
                }
                let mut fresh = lockme_core::learning::Learner::default();
                fresh.set_desk_reference(self.profile.base);
                fresh.set_last_updates(self.profile.learner.last_updates());
                let old = std::mem::replace(&mut self.profile.learner, fresh);
                let undo = self.profile.undo.take();
                self.save();
                if self.failed {
                    self.profile.learner = old;
                    self.profile.undo = undo;
                    self.feedback = "清空失败，已保留原有样本".into();
                } else {
                    self.feedback = "已清空本设备的学习样本，当前阈值保持不变".into();
                    self.log(now, "reset_learning", "已清空学习样本");
                }
            }
            "auto_weak" | "auto_near" => {
                let pin = if cmd == "auto_weak" {
                    &mut self.profile.auto_weak
                } else {
                    &mut self.profile.auto_near
                };
                *pin = !*pin;
                self.save();
            }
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
                if self.profile.learning
                    && self.monitor.is_some()
                    && self.round.mark.is_none()
                    && !self.features.calibrating(now) =>
            {
                let away = cmd == "away";
                self.features.mark(now, away);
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
                self.edit_rules(rules, now);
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
            _ => {
                if cmd == "cal_start" && self.round.mark.is_some() {
                    return;
                }
                let sim = self.monitor.is_some()
                    && !self.automation.enabled()
                    && self.profile.behavior == Behavior::Simulate;
                match self.features.user(
                    cmd,
                    now,
                    &self.root,
                    self.profile.rules,
                    sim,
                    self.classic(),
                ) {
                    Some(Action::Pace(pace)) if self.profile.pace != pace => {
                        self.profile.pace = pace;
                        self.save();
                        self.connect(false);
                    }
                    Some(Action::Apply(p)) if p != self.profile.rules && store::valid(p) => {
                        self.profile.undo = Some(self.profile.rules);
                        self.edit_rules(p, now);
                        self.log(now, "edit", "已更新判定参数");
                        self.save();
                    }
                    _ => {}
                }
            }
        }
    }

    fn advance(&mut self, now: u64, sample: Option<(u64, i16)>) {
        let before = self.model.snapshot();
        let probe = if sample.is_none() && self.monitor.is_some() {
            self.features
                .poll_probe(now, self.profile.pace, self.classic())
        } else {
            None
        };
        let state = self
            .model
            .advance(Duration::from_millis(now), sample.map(|(_, d)| d), probe);
        self.features
            .observe(now, sample, before, state, self.profile.rules);
        if let Some((stamp, dbm)) = sample {
            self.round.samples += 1;
            self.round
                .history
                .push_back((now, dbm, state.filtered.unwrap_or(dbm)));
            self.journal
                .record(now, "sample", sample, state, self.profile.rules);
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
        if self.automation.enabled() {
            let healthy = self.monitor.as_ref().is_some_and(Monitor::healthy);
            let pending = self.automation.pending();
            let event = self
                .automation
                .tick(self.profile.rules, state, sample, healthy);
            if !pending && self.automation.pending() {
                self.log(now, "unlock_begin", "已触发返回验证");
            }
            if let Some((tag, text)) = event {
                self.log(now, tag, text)
            }
        }
    }

    fn tick(&mut self, now: u64) {
        if let Some(check) = &mut self.boot_check {
            let current = if self.automation.enabled() {
                self.automation.effective(self.profile.behavior).label()
            } else {
                "inactive"
            };
            if let Some((tag, summary)) = check.poll(&self.root, &self.id, current) {
                self.log(now, tag, summary);
            }
        }
        if let Some(deadline) = self.resume_at {
            if now >= deadline {
                self.resume_at = None;
                self.paused = false;
                self.log(now, "resume", "暂停结束，恢复检测");
                self.connect(true);
                return;
            }
            let minutes = (deadline - now).div_ceil(60_000);
            self.status = format!("已暂停，{minutes} 分钟内恢复检测");
        }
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
                && !self.features.calibrating(now)
                && (!self.automation.enabled() || active_desktop())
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
                self.automation.reconfirm();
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
        let status = if self.profile.damaged {
            DAMAGED
        } else if self.failed || self.journal.failed {
            "存储失败，请检查本地权限或剩余空间"
        } else {
            &self.status
        };
        let tip =
            if self.monitor.is_none() || self.failed || self.journal.failed || self.profile.damaged
            {
                status.to_owned()
            } else {
                format!("{title} · {} · 单击打开面板", self.automation.status())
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
        // The next tick publishes a complete fresh snapshot when restored.
        // Keep detection, logging and the tray active without driving a hidden chart.
        if self.suspended || self.panel.as_mut().is_none_or(Panel::hidden) {
            return;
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
        let status = if self.failed
            || self.journal.failed
            || self.monitor.is_none()
            || self.profile.damaged
        {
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
                    format!(
                        "{} · {} 秒前收到信号",
                        self.status,
                        now.saturating_sub(*at) / 1000
                    )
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
        if self.round.detail_at == 0 || now.abs_diff(self.round.detail_at) >= 10000 {
            self.round.detail_at = now;
            self.round.detail = self.profile.learner.detail(
                now,
                self.profile.rules,
                self.profile.auto_weak,
                self.profile.auto_near,
            );
        }
        let (quality, quality_hint, quality_warning) = if self.monitor.is_some() {
            quality::signal(
                &self.round.history,
                now,
                self.since,
                self.profile.rules.leave_s,
            )
        } else {
            (String::new(), "", false)
        };
        let mut payload = serde_json::json!({
            "quality_warning":quality_warning,
            "learning_detail":self.round.detail,"quality":quality,"quality_hint":quality_hint,
            "device_key":self.key,
            "background":self.settings.background,"keep_days":self.settings.keep_days,
            "auto_weak":self.profile.auto_weak,"auto_near":self.profile.auto_near,
            "device":idx.map_or("请选择设备",|i|&names[i]),"devices":names,
            "selected":idx.map_or(-1,|i|i as i32),"phase":title,"status":status,"raw":raw,
            "filtered":raw.and(snapshot.filtered),"samples":self.round.samples,
            "near":self.profile.rules.threshold,"weak":self.profile.rules.weak_threshold,
            "leaves":self.round.leaves,"returns":self.round.returns,"paused":self.paused,
            "monitoring":self.monitor.is_some(),"learning":self.profile.learning,"learn_status":learn_status,
            "desk_count":desk,"near_count":near,"away_count":away,"mark":mark,"can_undo":self.profile.undo.is_some(),
            "history":self.round.history,"events":self.events,
        });
        for extra in [
            self.features
                .view(now, self.profile.rules, self.profile.pace, self.classic()),
            self.automation
                .view(&self.id, self.monitor.is_some(), self.managing),
        ] {
            if let serde_json::Value::Object(fields) = extra {
                payload.as_object_mut().unwrap().extend(fields);
            }
        }
        if let Some(check) = &self.boot_check {
            let boot = payload["boot_status"].as_str().unwrap_or_default();
            payload["boot_status"] = format!("{boot} · {}", check.status()).into();
        }
        report_mode(
            &mut payload,
            self.automation.effective(self.profile.behavior),
            self.profile.behavior,
            self.automation.status(),
        );
        if self.wait_display {
            payload["protection"] = if self.automation.enabled() {
                "等待屏幕状态，保留离开锁屏"
            } else {
                "等待屏幕状态，当前仅模拟"
            }
            .into();
        } else if self.wait_unlock {
            payload["protection"] = "手动登录后恢复保护".into();
        }
        if self.profile.damaged {
            for k in ["can_protect", "can_enroll", "can_boot", "can_unlock"] {
                payload[k] = false.into();
            }
            payload["protection"] = DAMAGED.into();
            payload["feedback"] = DAMAGED.into();
        } else if self.failed {
            payload["feedback"] = UNSAVED.into();
        }
        if !self.feedback.is_empty() {
            payload["feedback"] = self.feedback.as_str().into()
        }
        ui.send(&payload);
    }
}

fn event_loop(tx: SyncSender<Command>, rx: Receiver<Command>, root: PathBuf) {
    let mut host = Host::new(tx, root);
    host.boot_check = crate::boot_report::Check::load(
        &host.root,
        std::env::args().nth(1).as_deref() == Some("--login"),
    );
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
        let timeout = if host.automation.pending() {
            timeout.min(Duration::from_millis(120))
        } else {
            timeout
        };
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
