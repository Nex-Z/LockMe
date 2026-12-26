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
mod discovery;
mod group;
mod quality;
mod track;
use group::Group;
use track::Track;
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
    payload["supports_unlock_only"] = true.into();
    if effective != saved {
        payload["protection"] = format!("自动解锁已暂停 · {status}").into();
    }
}

// A missing display state or enrollment must only remove capabilities.
fn fallback(mode: Behavior) -> Behavior {
    if mode.locks() {
        Behavior::Lock
    } else {
        Behavior::Simulate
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
    current: Track,
    others: Vec<Track>,
    group: Group,
    behavior: Behavior,
    group_issue: Option<&'static str>,
    boot_check: Option<crate::boot_report::Check>,
    tx: SyncSender<Command>,
    root: PathBuf,
    devices: Vec<Device>,
    monitor: Option<Monitor>,
    discovery: discovery::Discovery,
    since: u64,
    retry: u64,
    last_check: u64,
    checkpoint: u64,
    paused: bool,
    resume_at: Option<u64>,
    suspended: bool,
    panel: Option<Panel>,
    status: String,
    journal: Journal,
    automation: Automation,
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
        let group = Group::load(&root, id);
        let now = now_ms();
        let current = Track::new(&root, group.anchor().to_owned(), 0, now);
        let behavior = current.profile.behavior;
        let others = group
            .members
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, m)| Track::new(&root, m.id.clone(), i, now))
            .collect();
        let settings = store::Settings::load(&root, keep);
        let journal = Journal::new(&root, settings.keep_days);
        Self {
            boot_check: None,
            group,
            current,
            others,
            behavior,
            group_issue: None,
            settings,
            automation: Automation::default(),
            key: String::new(),
            managing: false,
            feedback: String::new(),
            wait_display: false,
            wait_unlock: false,
            tx,
            root,
            journal,
            devices: Vec::new(),
            monitor: None,
            discovery: discovery::Discovery::default(),
            since: 0,
            retry: 0,
            last_check: 0,
            checkpoint: now_ms(),
            paused: false,
            resume_at: None,
            suspended: false,
            panel: None,
            status: String::new(),
        }
    }
    fn log(&mut self, now: u64, tag: &str, summary: &str) {
        if matches!(
            tag,
            "adapt" | "edit" | "reset_learning" | "learning" | "away" | "near" | "marked"
        ) {
            self.current.log(&mut self.journal, now, tag, summary);
            return;
        }
        for t in std::iter::once(&mut self.current).chain(&mut self.others) {
            if t.slot == 0 {
                t.log(&mut self.journal, now, tag, summary);
            } else {
                t.note(now, tag, summary);
            }
        }
    }
    fn save(&mut self) {
        if !self.group.anchor().is_empty()
            && !self.group.damaged
            && matches!(self.root.join("selected.json").try_exists(), Ok(false))
            && self.group.save(&self.root).is_err()
        {
            self.current.failed = true;
            self.current.dirty = true;
            return;
        }
        self.current.save(&self.root);
        if !self.current.failed && self.feedback == UNSAVED {
            self.feedback = "设置已保存".into();
        }
    }
    fn save_all(&mut self) -> bool {
        self.save();
        for t in &mut self.others {
            if t.dirty {
                t.save(&self.root);
            }
        }
        !self.tracks().any(|t| t.failed)
    }
    fn tracks(&self) -> impl Iterator<Item = &Track> {
        std::iter::once(&self.current).chain(self.others.iter())
    }
    fn selected(&self) -> Option<usize> {
        self.devices.iter().position(|d| d.id == self.current.id)
    }
    fn renew_key(&mut self) {
        self.key = lockme_platform::vault::random::<8>()
            .map(|v| format!("{:016X}", u64::from_le_bytes(v)))
            .unwrap_or_default();
    }
    fn detach(&mut self) {
        self.discovery.invalidate(self.monitor.as_ref());
        self.automation.stop();
        self.monitor = None;
        self.wait_display = false;
        self.wait_unlock = false;
        self.renew_key();
        for t in std::iter::once(&mut self.current).chain(&mut self.others) {
            t.detach(self.paused);
        }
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
        self.include_missing();
        if self.paused {
            self.status = "已暂停检测".into();
            return;
        }
        if self.group.anchor().is_empty() {
            self.status = "请选择配对设备".into();
            self.retry = u64::MAX;
            return;
        }
        let selected: Vec<_> = self
            .devices
            .iter()
            .filter(|d| {
                !d.addresses.is_empty()
                    && self
                        .tracks()
                        .any(|t| t.id == d.id && (t.profile.pace == 0 || d.classic.is_some()))
            })
            .collect();
        if selected.is_empty() {
            self.status = if self.tracks().any(|t| t.profile.pace > 0) {
                "经典蓝牙端点不可用，请切换到纯 BLE"
            } else {
                "找不到已选设备，等待重新连接"
            }
            .into();
            return;
        }
        self.group_issue = self.group.issue();
        self.since = now_ms();
        match Monitor::start(&selected, self.tx.clone()) {
            Ok(m) => {
                self.monitor = Some(m);
                self.last_check = now_ms();
                self.status = if self.current.profile.pace == 0 {
                    "Windows BLE · 被动监听"
                } else {
                    "BLE 与经典蓝牙混合检测"
                }
                .into();
                self.log(now_ms(), "start", "已开始监听");
                self.wait_display =
                    self.behavior.needs_lit_display() && self.automation.display.is_none();
                if !self.managing && self.behavior != Behavior::Simulate {
                    self.restore(now_ms());
                }
                if self.current.profile.away {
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
            Command::Reading {
                id,
                generation,
                unix_ms,
                dbm,
            } => {
                if self
                    .monitor
                    .as_ref()
                    .is_some_and(|m| m.generation() == generation)
                    && unix_ms >= self.since
                    && now.abs_diff(unix_ms) <= 5000
                {
                    self.process(now, Some((id, unix_ms, dbm)));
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
                    self.discovery.invalidate(self.monitor.as_ref());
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
                    && self.behavior.needs_lit_display()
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
                self.group_issue = self.group.issue();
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
        self.group_issue = self.group.issue();
        if self.group.damaged || self.tracks().any(|t| t.profile.damaged) {
            self.feedback = "设备或组配置损坏，当前仅模拟".into();
            return;
        }
        let desired =
            if self.wait_display || self.group_issue.is_some() && self.behavior.automatic() {
                fallback(self.behavior)
            } else {
                self.behavior
            };
        if !self.automation.start(desired, self.group.anchor()) && desired.automatic() {
            self.log(now, "refused", self.automation.status());
            if desired.locks() {
                self.automation.start(Behavior::Lock, self.group.anchor());
            }
        }
        self.log(now, "protection", self.automation.status());
    }
    fn edit_rules(&mut self, next: lockme_core::Policy, now: u64) {
        self.current
            .profile
            .learner
            .manual_edit(self.current.profile.rules, next, now);
        self.current.profile.rules = next;
        self.current.model = detector(&self.current.profile);
        self.current.round.history.clear();
        self.since = now;
        self.automation.reconfirm();
    }
    fn user(&mut self, cmd: &str, now: u64) {
        if matches!(cmd, "list:on" | "list:off") {
            self.discovery.list = cmd == "list:on";
            return;
        }
        if self.current.profile.damaged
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
                    | "pair"
                    | "revoke"
                    | "boot_remove"
                    | "startup"
                    | "background"
            )
            && !group::is_command(cmd)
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
            "pair" => self.open_pairing(),
            _ if cmd.starts_with("link:") => {
                self.set_connection_lock(cmd, lockme_platform::session::locked() == Some(false));
            }
            "refresh" => {
                if self.current.profile.damaged {
                    self.current.profile = Profile::load(&self.root, &self.current.id, now);
                    self.current.round = Round::default();
                    self.current.features = Features::default();
                    self.connect(false);
                    self.feedback = if self.current.profile.damaged {
                        DAMAGED
                    } else {
                        "已重新加载设备配置"
                    }
                    .into();
                } else if self.current.failed {
                    self.save();
                    self.feedback = if self.current.failed {
                        UNSAVED
                    } else {
                        "设置已保存"
                    }
                    .into();
                }
                self.discovery.refresh();
            }
            _ if group::is_command(cmd) => {
                self.group_command(cmd, now, lockme_platform::session::locked() == Some(false))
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
                if matches!(cmd, "enroll" | "boot")
                    && (self.current.slot != 0
                        || self
                            .selected()
                            .is_none_or(|i| self.devices[i].addresses.is_empty()))
                {
                    return;
                }
                self.automation.invalidate();
                let info = self.automation.view(
                    self.group.anchor(),
                    self.monitor.is_some(),
                    self.managing,
                );
                if info[format!("can_{cmd}")] != true {
                    return;
                }
                let device = match self.selected() {
                    Some(i) => self.devices[i].clone(),
                    None if matches!(cmd, "revoke" | "boot_remove") => Device {
                        id: String::new(),
                        name: String::new(),
                        classic: None,
                        connected: None,
                        addresses: vec![],
                    },
                    None => return,
                };
                let tx = self.tx.clone();
                let cmd = cmd.to_string();
                let rules = self.current.profile.rules;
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
                if self.current.id.is_empty() || key.is_empty() || self.key != key {
                    return;
                }
                if mode.automatic() {
                    self.group_issue = self.group.issue();
                    if let Some(reason) = self.group_issue {
                        self.feedback = reason.into();
                        return;
                    }
                }
                if mode != Behavior::Simulate
                    && (self.monitor.is_none()
                        || self.group.damaged
                        || self.tracks().any(|t| {
                            t.profile.damaged
                                || t.round.mark.is_some()
                                || t.features.calibrating(now)
                        }))
                {
                    return;
                }
                let was_protected = self.automation.enabled();
                self.wait_display = false;
                self.wait_unlock = false;
                if self.automation.start(mode, self.group.anchor()) {
                    self.since = now;
                    self.behavior = mode;
                    for t in std::iter::once(&mut self.current).chain(&mut self.others) {
                        t.features.detach();
                        t.model = detector(&t.profile);
                        if t.slot == 0 {
                            t.profile.behavior = mode;
                            t.dirty = true;
                        }
                    }
                    if !self.save_all() {
                        self.feedback = UNSAVED.into();
                        self.log(now, "protection", UNSAVED);
                        return;
                    }
                } else {
                    self.log(now, "refused", self.automation.status());
                    if was_protected && self.behavior.locks() && mode.locks() {
                        self.automation.start(Behavior::Lock, self.group.anchor());
                    }
                }
                self.feedback = if self.current.failed {
                    UNSAVED
                } else {
                    self.automation.status()
                }
                .into();
                self.log(now, "protection", self.automation.status());
            }
            _ if self.selected().is_none() && !matches!(cmd, "history" | "export") => {}
            "reset_learning" => {
                if self.current.round.mark.is_some() || self.current.features.calibrating(now) {
                    self.feedback = "请先结束标记或校准，再清空样本".into();
                    return;
                }
                let mut fresh = lockme_core::learning::Learner::default();
                fresh.set_desk_reference(self.current.profile.base);
                fresh.set_last_updates(self.current.profile.learner.last_updates());
                let old = std::mem::replace(&mut self.current.profile.learner, fresh);
                let undo = self.current.profile.undo.take();
                self.save();
                if self.current.failed {
                    self.current.profile.learner = old;
                    self.current.profile.undo = undo;
                    self.feedback = "清空失败，已保留原有样本".into();
                } else {
                    self.feedback = "已清空本设备的学习样本，当前阈值保持不变".into();
                    self.log(now, "reset_learning", "已清空学习样本");
                }
            }
            "auto_weak" | "auto_near" => {
                let pin = if cmd == "auto_weak" {
                    &mut self.current.profile.auto_weak
                } else {
                    &mut self.current.profile.auto_near
                };
                *pin = !*pin;
                self.save();
            }
            "learning" => {
                self.current.round.mark = None;
                self.current.profile.learning = !self.current.profile.learning;
                if self.current.profile.learning {
                    self.current.profile.learner.unfreeze();
                }
                self.log(
                    now,
                    "learning",
                    if self.current.profile.learning {
                        "已恢复学习"
                    } else {
                        "学习已暂停，已有样本保留"
                    },
                );
                self.save();
            }
            "away" | "near"
                if self.current.profile.learning
                    && self.monitor.is_some()
                    && self.current.round.mark.is_none()
                    && !self.current.features.calibrating(now) =>
            {
                let away = cmd == "away";
                self.current.features.mark(now, away);
                self.current.round.mark = Some((if away { Label::Away } else { Label::Near }, now));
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
                let old = self.current.profile.rules;
                let mut rules = old;
                if cmd == "undo" {
                    let Some(prev) = self.current.profile.undo.take() else {
                        return;
                    };
                    rules = prev;
                    self.current.profile.learning = false;
                    self.current.round.mark = None;
                } else {
                    let delta = if cmd.ends_with("+1") { 1 } else { -1 };
                    if cmd == "reset" {
                        rules = self.current.profile.base;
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
                    self.current.profile.undo = Some(old);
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
                if cmd == "cal_start" && self.current.round.mark.is_some() {
                    return;
                }
                let sim = self.monitor.is_some()
                    && !self.automation.enabled()
                    && self.behavior == Behavior::Simulate;
                match self.current.features.user(
                    cmd,
                    now,
                    &self.root,
                    self.current.profile.rules,
                    sim,
                    self.classic(),
                ) {
                    Some(Action::Pace(pace)) if self.current.profile.pace != pace => {
                        self.current.profile.pace = pace;
                        self.save();
                        self.connect(false);
                    }
                    Some(Action::Apply(p))
                        if p != self.current.profile.rules && store::valid(p) =>
                    {
                        self.current.profile.undo = Some(self.current.profile.rules);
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
        let reading = sample.map(|(t, v)| (self.current.id.clone(), t, v));
        self.process(now, reading);
    }

    fn process(&mut self, now: u64, reading: Option<(String, u64, i16)>) {
        if let Some((id, _, _)) = &reading
            && !self.tracks().any(|t| &t.id == id)
        {
            return;
        }
        let mut cx = track::Context {
            live: self.monitor.is_some(),
            adaptive: self.automation.adaptive_return(),
            journal: &mut self.journal,
            root: &self.root,
        };
        let mut ordered = Vec::new();
        let tracks = std::iter::once(&mut self.current).chain(&mut self.others);
        let mut advance = |t: &mut Track| {
            let sample = match &reading {
                Some((id, stamp, v)) if *id == t.id => Some((*stamp, *v)),
                Some(_) => return,
                None => None,
            };
            let classic = if t.profile.pace > 0 {
                self.devices
                    .iter()
                    .find(|d| d.id == t.id)
                    .and_then(|d| d.classic)
            } else {
                None
            };
            t.advance(&mut cx, now, sample, classic);
        };
        for t in tracks {
            if reading.is_none() && t.profile.pace > 0 {
                ordered.push(t);
            } else {
                advance(t)
            }
        }
        // An older pending query has priority regardless of panel focus.
        ordered.sort_unstable_by_key(|t| (t.features.probe_due(), t.slot));
        for t in ordered {
            advance(t)
        }
        if self.automation.enabled() {
            let healthy = self.monitor.as_ref().is_some_and(Monitor::healthy);
            let pending = self.automation.pending();
            let received = now_ms();
            let mono = automation::ms();
            let members: Vec<_> =
                std::iter::once(&self.current)
                    .chain(&self.others)
                    .map(|t| {
                        let slot = &self.group.members[t.slot];
                        let reading = reading.as_ref().filter(|(id, _, _)| t.id == *id).map(
                            |(_, stamp, v)| (*v, received.checked_sub(*stamp).unwrap_or(u64::MAX)),
                        );
                        lockme_core::group::Member {
                            id: &t.id,
                            link: self.link(t, mono),
                            primary: self.group.primary == t.id,
                            unlock: slot.unlock,
                            rules: t.profile.rules,
                            snapshot: t.model.snapshot(),
                            reading,
                        }
                    })
                    .collect();
            let event = self
                .automation
                .tick(self.group.policies(), &members, healthy);
            if !pending && self.automation.pending() {
                self.log(now, "unlock_begin", "已触发返回验证");
            }
            if let Some((tag, text)) = event {
                self.log(now, tag, text)
            }
        }
    }
    fn tick(&mut self, now: u64) {
        self.poll_discovery();
        if let Some(check) = &mut self.boot_check {
            let current = if self.automation.enabled() {
                self.automation.effective(self.behavior).label()
            } else {
                "inactive"
            };
            if let Some((tag, summary)) = check.poll(&self.root, self.group.anchor(), current) {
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
        for t in std::iter::once(&mut self.current).chain(&mut self.others) {
            if let Some((label, start)) = t.round.mark
                && now.saturating_sub(start) >= if label == Label::Near { 40000 } else { 50000 }
            {
                t.round.mark = None;
                t.log(&mut self.journal, now, "marked", "本次标记采样结束");
            }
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
        for t in std::iter::once(&mut self.current).chain(&mut self.others) {
            while t
                .round
                .history
                .front()
                .is_some_and(|r| now.saturating_sub(r.0) > 120000)
            {
                t.round.history.pop_front();
            }
        }
        self.advance(now, None);
        if now.saturating_sub(self.checkpoint) >= 60000 {
            self.checkpoint = now;
            let can_learn = !self.automation.enabled() || active_desktop();
            for t in std::iter::once(&mut self.current).chain(&mut self.others) {
                if t.checkpoint(&self.root, &mut self.journal, now, can_learn) {
                    self.automation.reconfirm()
                }
            }
        }
    }
    fn publish(&mut self, now: u64) {
        let snapshot = self.current.model.snapshot();
        let title = if self.paused {
            "已暂停"
        } else if self.suspended {
            "会话暂停"
        } else if self.monitor.is_none() {
            "等待连接"
        } else if self.current.round.history.is_empty() && self.current.profile.away {
            "等待返回"
        } else {
            phase(snapshot.phase)
        };
        let status = if self.current.profile.damaged {
            DAMAGED
        } else if self.current.failed || self.journal.failed {
            "存储失败，请检查本地权限或剩余空间"
        } else {
            &self.status
        };
        let tip = if self.monitor.is_none()
            || self.current.failed
            || self.journal.failed
            || self.current.profile.damaged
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
            marking: self.current.round.mark.is_some(),
            learning: self.current.profile.learning,
            undo: self.current.profile.undo.is_some(),
        });
        if self.panel.as_mut().is_some_and(|ui| !ui.running()) {
            self.panel = None;
            self.discovery.list = false;
        }
        // The next tick publishes a complete fresh snapshot when restored.
        // Keep detection, logging and the tray active without driving a hidden chart.
        if self.suspended || self.panel.as_mut().is_none_or(Panel::hidden) {
            return;
        }
        let Some(ui) = &self.panel else { return };
        let raw = self.current.recent_signal(self.monitor.is_some(), now);
        let [desk, near, away] = self.current.profile.learner.label_counts();
        let learn_status = if self.selected().is_none() {
            "请选择配对设备，学习记录按设备保存"
        } else if !self.current.profile.learning && !self.current.profile.learner.frozen() {
            "学习已暂停，现有样本和参数保留"
        } else {
            self.current.profile.learner.status()
        };
        let status = if self.current.failed
            || self.journal.failed
            || self.monitor.is_none()
            || self.current.profile.damaged
        {
            status.to_owned()
        } else {
            match snapshot.phase {
                Phase::Returning => match snapshot.unlock_remaining {
                    Some(t) => format!("持续在场 {t} 秒后确认返回"),
                    None => format!(
                        "强信号 {} / {} 次，等待确认",
                        snapshot.strong_count, self.current.profile.rules.hits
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
                Phase::Waiting if self.monitor.is_some() => self
                    .automation
                    .link_status(&self.current.id)
                    .unwrap_or("正在等待所选设备的 BLE 广播")
                    .into(),
                Phase::Away if self.monitor.is_some() && self.current.round.history.is_empty() => {
                    "上次已离开，需新的信号确认返回".into()
                }
                Phase::Present if let Some((at, ..)) = self.current.round.history.back() => {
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
            .current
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
        let mut names: Vec<_> = self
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
        // Paired devices frequently share a factory name. Only disambiguate
        // those names, without sending a raw radio address to the panel.
        let mut counts = std::collections::HashMap::new();
        for name in &names {
            *counts.entry(name.clone()).or_insert(0usize) += 1;
        }
        for (name, dev) in names.iter_mut().zip(&self.devices) {
            if counts[name] > 1
                && let Some(suffix) = dev.id.get(..4)
            {
                name.insert_str(0, &format!("{suffix} · "));
            }
        }
        if self.current.round.detail_at == 0 || now.abs_diff(self.current.round.detail_at) >= 10000
        {
            self.current.round.detail_at = now;
            self.current.round.detail = self.current.profile.learner.detail(
                now,
                self.current.profile.rules,
                self.current.profile.auto_weak,
                self.current.profile.auto_near,
            );
        }
        let (quality, quality_hint, quality_warning) = if self.monitor.is_some() {
            quality::signal(
                &self.current.round.history,
                now,
                self.since,
                self.current.profile.rules.leave_s,
            )
        } else {
            (String::new(), "", false)
        };
        let mut payload = serde_json::json!({
            "quality_warning":quality_warning,
            "learning_detail":self.current.round.detail,"quality":quality,"quality_hint":quality_hint,
            "device_key":self.key,
            "background":self.settings.background,"keep_days":self.settings.keep_days,
            "auto_weak":self.current.profile.auto_weak,"auto_near":self.current.profile.auto_near,
            "device":idx.map_or("请选择设备",|i|&names[i]),"devices":names,
            "selected":idx.map_or(-1,|i|i as i32),"phase":title,"status":status,"raw":raw,
            "filtered":raw.and(snapshot.filtered),"samples":self.current.round.samples,
            "near":self.current.profile.rules.threshold,"weak":self.current.profile.rules.weak_threshold,
            "leaves":self.current.round.leaves,"returns":self.current.round.returns,"paused":self.paused,
            "monitoring":self.monitor.is_some(),"learning":self.current.profile.learning,"learn_status":learn_status,
            "desk_count":desk,"near_count":near,"away_count":away,"mark":mark,"can_undo":self.current.profile.undo.is_some(),
            "history":self.current.round.history,"events":self.current.events,
        });
        for extra in [
            self.current.features.view(
                now,
                self.current.profile.rules,
                self.current.profile.pace,
                self.classic(),
            ),
            self.automation
                .view(self.group.anchor(), self.monitor.is_some(), self.managing),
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
            self.automation.effective(self.behavior),
            self.behavior,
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
        if self.current.profile.damaged {
            for k in ["can_protect", "can_enroll", "can_boot", "can_unlock"] {
                payload[k] = false.into();
            }
            payload["protection"] = DAMAGED.into();
            payload["feedback"] = DAMAGED.into();
        } else if self.current.failed {
            payload["feedback"] = UNSAVED.into();
        }
        if !self.feedback.is_empty() {
            payload["feedback"] = self.feedback.as_str().into()
        }
        self.group_view(&mut payload, now, &names);
        self.discovery_view(&mut payload, now);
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
            .tracks()
            .filter_map(|t| t.model.snapshot().next_deadline)
            .min()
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
    host.save_all();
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
    eprintln!("Selected a target: {}", !host.current.id.is_empty());
    host.devices = radio::devices().unwrap();
    eprintln!(
        "Paired groups: {}, matching target: {}",
        host.devices.len(),
        host.selected().is_some()
    );
    let idx = host.selected().unwrap();
    let mon = Monitor::start(&[&host.devices[idx]], host.tx.clone()).unwrap();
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
