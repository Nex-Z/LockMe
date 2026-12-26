use super::*;
use lockme_core::group::{Strategies, Strategy};
use lockme_platform::vault::{self, Binding};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io, path::Path};

const LIMIT: usize = 8;

// Detect accidental file damage, including changes to the envelope. The
// Windows user protection and current enrollment checks authorize use.
fn file_digest(blob: &[u8]) -> String {
    format!("{:x}", Sha256::digest(blob))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Slot {
    pub id: String,
    pub unlock: bool,
    // Extra devices require explicit consent for this enrollment. Changing
    // accounts or re-enrolling must never inherit a previous delegation.
    enrollment: Option<[u8; 16]>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Group {
    pub members: Vec<Slot>,
    pub primary: String,
    lock_policy: String,
    unlock_policy: String,
    #[serde(skip)]
    pub damaged: bool,
}

impl Group {
    pub fn single(id: String) -> Self {
        Self {
            members: vec![Slot {
                id: id.clone(),
                unlock: true,
                enrollment: None,
            }],
            primary: id,
            lock_policy: "primary".into(),
            unlock_policy: "primary".into(),
            damaged: false,
        }
    }
    pub fn anchor(&self) -> &str {
        &self.members[0].id
    }
    pub fn policies(&self) -> Strategies {
        Strategies {
            lock: Strategy::parse(&self.lock_policy).expect("verified policy"),
            unlock: Strategy::parse(&self.unlock_policy).expect("verified policy"),
        }
    }
    fn valid(&self, anchor: &str) -> bool {
        (1..=LIMIT).contains(&self.members.len())
            && self.anchor() == anchor
            && self.members.iter().enumerate().all(|(i, m)| {
                store::valid_id(&m.id)
                    && self.members[..i]
                        .iter()
                        .all(|p| !p.id.eq_ignore_ascii_case(&m.id))
                    && (m.enrollment.is_none() || i > 0 && m.unlock)
            })
            && self.members.iter().any(|s| s.id == self.primary)
            && Strategy::parse(&self.lock_policy).is_some()
            && Strategy::parse(&self.unlock_policy).is_some()
    }
    pub fn load(root: &Path, anchor: String) -> Self {
        let mut single = Self::single(anchor);
        let path = root.join("selected.json");
        if matches!(path.try_exists(), Ok(false)) {
            return single;
        }
        let data = store::read(&path).unwrap_or_default();
        if data.as_str() == Some(single.anchor()) && store::valid_id(single.anchor()) {
            return single;
        }
        if let Some(config) = data
            .get("group")
            .and_then(|v| serde_json::from_value::<Vec<u8>>(v.clone()).ok())
            .filter(|blob| data["checksum"] == file_digest(blob))
            .and_then(|blob| vault::open_group(&blob))
            .and_then(|json| serde_json::from_slice::<Group>(&json).ok())
            .filter(|g| g.valid(single.anchor()))
        {
            return config;
        }
        single.damaged = true;
        single
    }
    pub(super) fn save(&self, root: &Path) -> io::Result<()> {
        if self.damaged || !self.valid(self.anchor()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if self.members.len() == 1
            && self.members[0].unlock
            && self.lock_policy == "primary"
            && self.unlock_policy == "primary"
        {
            return store::select(root, self.anchor());
        }
        let blob =
            vault::seal_group(&serde_json::to_vec(self)?).ok_or(io::ErrorKind::PermissionDenied)?;
        store::write(
            &root.join("selected.json"),
            &serde_json::json!({"anchor":self.anchor(),"group":blob,"checksum":file_digest(&blob)}),
        )
    }
    pub fn automatic_issue(&self, binding: Option<[u8; 16]>) -> Option<&'static str> {
        if self.damaged {
            return Some("设备组配置损坏，请重新选择单台设备");
        }
        if !self.members.iter().any(|m| m.unlock) {
            return Some("没有允许解锁的设备，需手动登录");
        }
        if self.unlock_policy == "primary"
            && !self
                .members
                .iter()
                .any(|m| m.id == self.primary && m.unlock)
        {
            return Some("主设备未获准解锁，需手动登录");
        }
        if self
            .members
            .iter()
            .skip(1)
            .any(|m| m.unlock && (binding.is_none() || m.enrollment != binding))
        {
            return Some("账户授权已变化，请取消并重新允许其他设备解锁");
        }
        None
    }
    pub fn issue(&self) -> Option<&'static str> {
        // Only called on startup or configuration changes, never per packet.
        let binding = if self.members.iter().skip(1).any(|m| m.unlock) {
            Binding::approved(self.anchor()).map(|b| b.id)
        } else {
            None
        };
        self.automatic_issue(binding)
    }
    fn change(
        &mut self,
        op: &str,
        value: &str,
        devices: &[Device],
    ) -> Result<&'static str, &'static str> {
        if matches!(op, "ul" | "lk") {
            Strategy::parse(value).ok_or("策略无效")?;
            if op == "ul" {
                self.unlock_policy = value.into()
            } else {
                self.lock_policy = value.into()
            }
            return Ok("设备策略已保存");
        }
        let device = devices
            .get(value.parse::<usize>().map_err(|_| "设备列表已变化")?)
            .ok_or("设备列表已变化")?;
        let id = &device.id;
        let available = !device.addresses.is_empty();
        let slot = self.members.iter().position(|m| m.id == *id);
        match (op, slot) {
            ("add", None) if available => {
                if self.members.len() >= LIMIT {
                    return Err("最多同时监测 8 台设备");
                }
                self.members.push(Slot {
                    id: id.clone(),
                    unlock: false,
                    enrollment: None,
                });
                Ok("已加入监测，默认不参与解锁")
            }
            ("remove", Some(0)) => Err("保留授权设备。如需替换，请选择仅监测另一台设备"),
            ("remove", Some(i)) => {
                self.members.remove(i);
                if *id == self.primary {
                    self.primary = self.anchor().to_owned()
                }
                Ok("已移出监测，保留此设备的学习数据")
            }
            ("primary", Some(_)) if available => {
                self.primary = id.clone();
                Ok("已设为主设备")
            }
            ("trust", Some(i)) if available => {
                self.members[i].unlock = true;
                if i != 0 {
                    let approval = Binding::approved(self.anchor())
                        .ok_or("请先在初始设备上完成 Windows 授权")?;
                    self.members[i].enrollment = Some(approval.id);
                }
                Ok("已允许参与桌面解锁")
            }
            ("untrust", Some(i)) => {
                self.members[i].unlock = false;
                self.members[i].enrollment = None;
                Ok("已取消参与解锁")
            }
            _ => Err("操作无效，请刷新设备列表"),
        }
    }
}

pub(super) fn is_command(cmd: &str) -> bool {
    matches!(
        cmd.split(':').next(),
        Some(
            "select" | "single" | "add" | "remove" | "primary" | "trust" | "untrust" | "lk" | "ul"
        )
    )
}

impl Host {
    pub(super) fn include_missing(&mut self) {
        self.devices.retain(|d| !d.addresses.is_empty());
        for (i, m) in self.group.members.iter().enumerate() {
            if !m.id.is_empty() && !self.devices.iter().any(|d| d.id == m.id) {
                self.devices.push(Device {
                    id: m.id.clone(),
                    name: format!("未找到设备 {}", i + 1),
                    classic: None,
                    connected: None,
                    addresses: vec![],
                });
            }
        }
    }

    fn focus(&mut self, id: &str) {
        if let Some(t) = self.others.iter_mut().find(|t| t.id == id) {
            std::mem::swap(&mut self.current, t);
            self.renew_key();
        }
    }

    pub(super) fn group_command(&mut self, cmd: &str, now: u64, unlocked: bool) {
        let Some((op, tail)) = cmd.split_once(':') else {
            return;
        };
        let Some((value, key)) = tail.split_once(':') else {
            return;
        };
        if key.is_empty() || key != self.key {
            self.feedback = "设备列表已变化，请重新选择".into();
            return;
        }
        let device = value
            .parse::<usize>()
            .ok()
            .and_then(|i| self.devices.get(i));
        if op == "select"
            && let Some(d) = device
            && self.group.members.iter().any(|m| m.id == d.id)
        {
            let id = d.id.clone();
            self.focus(&id);
            return;
        }
        // A stale or unsolicited group edit must never change protection
        // on the lock screen, including when simulation was previously on.
        if !unlocked {
            self.feedback = "请先在本机登录".into();
            return;
        }
        let (next, focus, notice) = if matches!(op, "select" | "single") {
            let Some(d) = device else { return };
            if d.addresses.is_empty() || (op == "select" && !self.group.anchor().is_empty()) {
                return;
            }
            (
                Group::single(d.id.clone()),
                d.id.clone(),
                "已切换为单设备检测",
            )
        } else {
            if self.group.damaged || self.group.anchor().is_empty() {
                self.feedback = "请先选择单台设备".into();
                return;
            }
            let mut g = self.group.clone();
            let notice = match g.change(op, value, &self.devices) {
                Ok(msg) => msg,
                Err(msg) => {
                    self.feedback = msg.into();
                    return;
                }
            };
            let focus = if g.members.iter().any(|m| m.id == self.current.id) {
                self.current.id.clone()
            } else {
                g.anchor().to_owned()
            };
            (g, focus, notice)
        };
        if !self.save_all() {
            self.feedback = "无法保存原设备配置，未切换".into();
            return;
        }
        let mut tracks: Vec<_> = next
            .members
            .iter()
            .enumerate()
            .map(|(i, m)| Track::new(&self.root, m.id.clone(), i, now))
            .collect();
        if tracks.len() > 1 && tracks.iter().any(|t| t.profile.damaged) && op != "remove" {
            self.feedback = "设备配置损坏，请先修复或移出该设备".into();
            return;
        }
        if next.save(&self.root).is_err() {
            self.feedback = "设备配置未能保存，已保留原策略".into();
            return;
        }
        self.group = next;
        self.current = tracks.remove(0);
        self.behavior = self.current.profile.behavior;
        self.others = tracks;
        self.focus(&focus);
        self.group_issue = self.group.issue();
        self.feedback = notice.into();
        self.connect(false);
    }

    pub(super) fn group_view(&self, payload: &mut serde_json::Value, now: u64, names: &[String]) {
        let mut rows = Vec::new();
        for (i, slot) in self.group.members.iter().enumerate() {
            let Some(index) = self.devices.iter().position(|d| d.id == slot.id) else {
                continue;
            };
            let Some(t) = self.tracks().find(|t| t.slot == i) else {
                continue;
            };
            let available = !self.devices[index].addresses.is_empty();
            let missing_classic = t.profile.pace > 0 && self.devices[index].classic.is_none();
            let snap = t.model.snapshot();
            let age = t
                .round
                .history
                .back()
                .map(|(at, ..)| now.saturating_sub(*at));
            let raw = t.recent_signal(available && self.monitor.is_some(), now);
            let title = if !available {
                "未配对"
            } else if self.paused {
                "已暂停"
            } else if self.monitor.is_none() || missing_classic {
                "等待连接"
            } else {
                phase(snap.phase)
            };
            let reason = if t.profile.damaged {
                "配置损坏".into()
            } else if t.failed {
                "设置保存失败".into()
            } else if !available {
                "未找到配对记录，不能解锁".into()
            } else if missing_classic {
                "缺少经典蓝牙端点，请切换到纯 BLE".into()
            } else if self.paused || self.monitor.is_none() {
                title.to_string()
            } else if let Some(status) = self.automation.link_status(&t.id) {
                status.to_string()
            } else if snap.phase == Phase::Returning {
                snap.unlock_remaining.map_or_else(
                    || format!("强信号 {} / {}", snap.strong_count, t.profile.rules.hits),
                    |s| format!("确认还需 {s} 秒"),
                )
            } else if snap.phase == Phase::Leaving {
                format!(
                    "弱信号 {} 次 · {} 秒前收到",
                    snap.weak_count,
                    age.unwrap_or_default() / 1000
                )
            } else if let Some(age) = age {
                format!(
                    "{} 秒前 · 返回 ≥ {} dBm",
                    age / 1000,
                    t.profile.rules.threshold
                )
            } else {
                "等待新广播".into()
            };
            rows.push(serde_json::json!({"index":index,"name":names[index],"primary":slot.id==self.group.primary,"unlock":slot.unlock,
                "anchor":i==0,"available":available,"raw":raw,"filtered":raw.and(snap.filtered),"phase":title,"reason":reason}));
        }
        let issue = if self.group.damaged {
            Some("设备组配置损坏，请重新选择单台设备")
        } else if self.tracks().any(|t| t.profile.damaged) {
            Some("设备配置损坏，请修复或移出设备")
        } else {
            self.group_issue
        };
        let msg = issue.map(str::to_owned).unwrap_or_else(|| {
            if rows.len() < 2 {
                String::new()
            } else {
                let allowed = self.group.members.iter().filter(|s| s.unlock).count();
                format!("{} 台设备 · {} 台允许解锁", rows.len(), allowed)
            }
        });
        payload["members"] = rows.into();
        payload["group_damaged"] = self.group.damaged.into();
        payload["group_issue"] = issue.is_some().into();
        payload["lock_policy"] = self.group.lock_policy.clone().into();
        payload["unlock_policy"] = self.group.unlock_policy.clone().into();
        payload["group_status"] = msg.as_str().into();
        if self.current.slot != 0
            || self
                .devices
                .get(self.selected().unwrap_or(usize::MAX))
                .is_none_or(|d| d.addresses.is_empty())
        {
            payload["can_enroll"] = false.into();
            payload["can_boot"] = false.into();
        }
        if issue.is_some() {
            payload["can_unlock"] = false.into();
            if self.behavior.automatic() {
                payload["protection"] = msg.into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn additional_devices_are_tied_to_the_confirmed_enrollment() {
        let mut group = Group::single("A".repeat(64));
        group.unlock_policy = "any".into();
        group.members.push(Slot {
            id: "B".repeat(64),
            unlock: true,
            enrollment: Some([3; 16]),
        });
        assert!(group.automatic_issue(None).is_some());
        assert!(group.automatic_issue(Some([4; 16])).is_some());
        assert!(group.automatic_issue(Some([3; 16])).is_none());
        group.members[1].id = "a".repeat(64);
        assert!(!group.valid(group.anchor()));
    }
}
