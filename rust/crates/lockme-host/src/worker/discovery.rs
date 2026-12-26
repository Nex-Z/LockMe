//! Windows connection state is a time-limited observation. Only explicit,
//! repeated changes may contribute to departure. Preview RSSI never enters
//! the detector, learning history, or authentication pipeline.
use super::*;
use lockme_core::group::Link;
use std::sync::mpsc::{TryRecvError, sync_channel};
use windows_sys::{
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    core::w,
};

const INTERVAL: u64 = 4000;
const FRESH: u64 = 8000;

struct Job {
    started: u64,
    obsolete: bool,
    rx: Receiver<Result<Vec<Device>, String>>,
}

#[derive(Default)]
pub(super) struct Discovery {
    pub(super) list: bool,
    preview: Option<Monitor>,
    previewing: bool,
    pending: Option<Job>,
    next: u64,
    observed: Option<u64>,
    manual: bool,
    notice: String,
    until: u64,
}

impl Discovery {
    pub(super) fn invalidate(&mut self, monitor: Option<&Monitor>) {
        if let Some(m) = monitor {
            m.preview(&[]);
        }
        if let Some(job) = &mut self.pending {
            job.obsolete = true;
        }
        self.next = 0;
        self.observed = None;
        self.preview = None;
        self.previewing = false;
        self.manual = false;
    }

    pub(super) fn refresh(&mut self) {
        self.manual = true;
        self.next = 0;
        self.until = 0;
    }

    fn show(&mut self, message: impl Into<String>, now: u64) {
        self.notice = message.into();
        self.until = now + 8000;
    }

    fn start(&mut self, now: u64) {
        self.next = now + INTERVAL;
        let (tx, rx) = sync_channel(1);
        // The driver's AEP query can block. Bound concurrency to one, even
        // when a configuration or session change invalidates an in-flight job.
        let started = std::thread::Builder::new()
            .name("LockMe connection survey".into())
            .spawn(move || {
                let result = if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok() {
                    let result = radio::survey();
                    unsafe { RoUninitialize() };
                    result
                } else {
                    Err("无法初始化蓝牙查询".into())
                };
                let _ = tx.send(result);
            });
        if started.is_ok() {
            self.pending = Some(Job {
                started: now,
                obsolete: false,
                rx,
            });
        } else {
            self.failure("无法启动蓝牙查询", now);
        }
    }

    fn failure(&mut self, message: &str, now: u64) {
        self.observed = None;
        self.manual = false;
        self.show(message, now);
    }

    fn observation(&self, device: &Device, now: u64) -> Option<bool> {
        self.observed
            .filter(|&at| now.checked_sub(at).is_some_and(|age| age <= FRESH))?;
        if device.addresses.is_empty() {
            None
        } else {
            device.connected
        }
    }
}

fn same_route(a: &Device, b: &Device) -> bool {
    a.id == b.id
        && a.classic == b.classic
        && a.addresses.len() == b.addresses.len()
        && a.addresses.iter().all(|v| b.addresses.contains(v))
}

impl Host {
    pub(super) fn open_pairing(&mut self) {
        if lockme_platform::session::locked() != Some(false) || self.suspended {
            return;
        }
        // Delegate device selection and PIN confirmation to Windows.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                w!("open"),
                w!("ms-settings:bluetooth"),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        self.discovery.show(
            if result > 32 && self.paused {
                "请在 Windows 中添加设备，返回后点刷新"
            } else if result > 32 {
                "请在 Windows 中添加设备，完成后列表会自动更新"
            } else {
                "打开失败，请在 Windows 设置中选择蓝牙和设备"
            },
            automation::ms(),
        );
    }

    pub(super) fn set_connection_lock(&mut self, cmd: &str, unlocked: bool) {
        let Some((action, key)) = cmd.rsplit_once(':') else {
            return;
        };
        let on = match action {
            "link:on" => true,
            "link:off" => false,
            _ => return,
        };
        if !unlocked
            || key.is_empty()
            || self.key != key
            || self.group.damaged
            || self.current.profile.damaged
            || self.selected().is_none()
            || !self.group.members.iter().any(|m| m.id == self.current.id)
        {
            self.feedback = "设备或会话已变化，请重新选择".into();
            return;
        }
        let previous = self.current.profile.connection_lock;
        if on == previous {
            return;
        }
        self.current.profile.connection_lock = on;
        self.save();
        if self.current.failed {
            self.current.profile.connection_lock = previous;
            self.feedback = "连接辅助设置未保存，已恢复原值".into();
            return;
        }
        self.automation.reconfirm();
        self.discovery.invalidate(self.monitor.as_ref());
        self.feedback = if on {
            "已开启连接辅助锁屏，解锁仍需有效信号"
        } else {
            "已关闭这台设备的连接辅助锁屏"
        }
        .into();
    }

    pub(super) fn link(&self, t: &Track, mono: u64) -> Option<Link> {
        t.profile.connection_lock.then(|| Link {
            connected: self
                .devices
                .iter()
                .find(|d| d.id == t.id)
                .and_then(|d| self.discovery.observation(d, mono)),
            observed_ms: self.discovery.observed.unwrap_or(0),
            delay_s: t.profile.rules.leave_s,
        })
    }

    // Reviewing the list must not discard dwell timers, learning samples,
    // a pending unlock, or a protection lease. Only an explicit refresh may
    // rebind a changed route for a device currently used for protection.
    pub(super) fn merge_survey(&mut self, list: Vec<Device>, started: u64, edit: bool, now: u64) {
        let manual = self.discovery.manual;
        self.discovery.manual = false;
        let changed = self.tracks().filter(|t| !t.id.is_empty()).any(|t| {
            let find = |d: &&Device| d.id == t.id && !d.addresses.is_empty();
            match (self.devices.iter().find(find), list.iter().find(find)) {
                (Some(a), Some(b)) => !same_route(a, b),
                (None, None) => false,
                _ => true,
            }
        });
        if !edit || (changed && !manual) {
            for d in &mut self.devices {
                d.connected = list
                    .iter()
                    .find(|v| same_route(d, v))
                    .and_then(|v| v.connected);
            }
            if edit && changed {
                self.discovery
                    .show("监测设备的配对信息已变更，请刷新列表", now);
            }
            self.discovery.observed = Some(started);
            return;
        }

        let added = list
            .iter()
            .filter(|d| {
                !self
                    .devices
                    .iter()
                    .any(|v| v.id == d.id && !v.addresses.is_empty())
            })
            .count();
        let count = list.len();
        let connected = list.iter().filter(|d| d.connected == Some(true)).count();
        let known = list.iter().filter(|d| d.connected.is_some()).count();
        let old = std::mem::replace(&mut self.devices, list);
        self.include_missing();
        if old.len() != self.devices.len()
            || !old
                .iter()
                .zip(&self.devices)
                .all(|(a, b)| same_route(a, b) && a.name == b.name)
        {
            self.renew_key();
            self.discovery.previewing = false;
        }
        if manual
            && (changed
                || (self.monitor.is_none() && !self.paused && !self.group.anchor().is_empty()))
        {
            self.connect(false);
        } else {
            self.discovery.observed = Some(started);
        }
        if manual || added > 0 {
            let prefix = if added > 0 {
                format!("新增 {added} 台")
            } else {
                "刷新完成".to_string()
            };
            let suffix = if known == count {
                format!("已连接 {connected} 台")
            } else {
                format!("状态未知 {} 台", count - known)
            };
            self.discovery
                .show(format!("{prefix} · 已配对 {count} 台 · {suffix}"), now);
        }
    }

    pub(super) fn poll_discovery(&mut self) {
        if self.suspended {
            return;
        }
        let now = automation::ms();
        let visible = self.discovery.list && self.panel.as_mut().is_some_and(|p| !p.hidden());
        let preview = visible && !self.paused;
        let need_link = self.automation.enabled()
            && self.behavior.locks()
            && self
                .tracks()
                .any(|t| t.profile.connection_lock && t.model.snapshot().filtered.is_none())
            && lockme_platform::session::locked() == Some(false);

        if let Some(job) = &self.discovery.pending {
            let result = job.rx.try_recv();
            if !matches!(result, Err(TryRecvError::Empty)) {
                let job = self.discovery.pending.take().unwrap();
                if !job.obsolete {
                    let edit = (visible || self.discovery.manual)
                        && !self.managing
                        && lockme_platform::session::locked() == Some(false);
                    match result {
                        _ if now.saturating_sub(job.started) > FRESH => self
                            .discovery
                            .failure("蓝牙查询超时，暂时无法确认连接", now),
                        Ok(Ok(list)) => self.merge_survey(list, job.started, edit, now),
                        Ok(Err(reason)) => self.discovery.failure(&reason, now),
                        Err(_) => self.discovery.failure("蓝牙查询中断", now),
                    }
                }
            } else if now.saturating_sub(job.started) > FRESH && self.discovery.manual {
                self.discovery.failure("蓝牙查询超时，请检查适配器", now);
            }
        }
        if self.discovery.pending.is_none()
            && now >= self.discovery.next
            && (self.discovery.manual || preview || need_link)
        {
            if self.group.anchor().is_empty()
                && self.discovery.preview.as_ref().is_none_or(|m| !m.healthy())
            {
                self.discovery.preview = None;
                self.discovery.previewing = false;
            }
            self.discovery.start(now);
        }
        if !preview {
            if self.discovery.previewing
                && let Some(m) = &self.monitor
            {
                m.preview(&[]);
            }
            self.discovery.preview = None;
            self.discovery.previewing = false;
        } else if !self.discovery.previewing {
            let devices: Vec<_> = self
                .devices
                .iter()
                .filter(|d| !d.addresses.is_empty())
                .collect();
            if let Some(m) = self.monitor.as_ref().or(self.discovery.preview.as_ref()) {
                m.preview(&devices);
            } else if !devices.is_empty() && self.group.anchor().is_empty() {
                self.discovery.preview = Monitor::preview_only(&devices, self.tx.clone()).ok();
            }
            self.discovery.previewing = true;
        }
    }

    pub(super) fn discovery_view(&self, payload: &mut serde_json::Value, now: u64) {
        let mono = automation::ms();
        let obs = &self.discovery;
        let mut connections = Vec::with_capacity(self.devices.len());
        let mut signals = Vec::with_capacity(self.devices.len());
        for d in &self.devices {
            connections.push(if d.addresses.is_empty() {
                "未配对"
            } else {
                match obs.observation(d, mono) {
                    Some(true) => "已连接",
                    Some(false) => "未连接",
                    None => "状态未知",
                }
            });
            // The first frame is rendered before list:on arrives. Already
            // monitored devices have a fresh sample on every page.
            let signal = if self.paused || d.addresses.is_empty() {
                None
            } else if let Some(t) = self.tracks().find(|t| t.id == d.id) {
                t.recent_signal(self.monitor.is_some(), now)
            } else if obs.list {
                self.monitor
                    .as_ref()
                    .or(obs.preview.as_ref())
                    .and_then(|m| m.recent(&d.id, now))
            } else {
                None
            };
            signals.push(signal);
        }
        payload["connections"] = connections.into();
        payload["signals"] = signals.into();
        payload["connection_lock"] = self.current.profile.connection_lock.into();
        payload["refreshing"] = obs.manual.into();
        payload["radio_notice"] = if mono < obs.until {
            obs.notice.as_str()
        } else {
            ""
        }
        .into();
    }
}
