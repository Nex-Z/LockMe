//! The host owns monitoring, policy decisions and authorization. These types only
//! describe its current device group and a proposed, key-bound edit.
use crate::Snapshot;
use serde::Deserialize;

#[derive(Deserialize, Default, PartialEq)]
pub struct Member {
    pub index: usize,
    pub name: String,
    pub primary: bool,
    pub unlock: bool,
    pub anchor: bool,
    pub available: bool,
    pub raw: Option<i16>,
    pub filtered: Option<i16>,
    pub phase: String,
    pub reason: String,
}

pub struct Policy {
    pub id: &'static str,
    pub lock: &'static str,
    pub unlock: &'static str,
    pub lock_note: &'static str,
    pub unlock_note: &'static str,
}

pub const POLICIES: [Policy; 3] = [
    Policy {
        id: "any",
        lock: "全部离开",
        unlock: "任一返回",
        lock_note: "任一设备在场即可。全部设备离开后才锁屏。",
        unlock_note: "允许解锁的设备中，任一台返回即可尝试解锁。",
    },
    Policy {
        id: "all",
        lock: "任一离开",
        unlock: "全部返回",
        lock_note: "全部设备都须在场。任意一台离开就锁屏。",
        unlock_note: "所有允许解锁的设备都在场时才尝试解锁。",
    },
    Policy {
        id: "primary",
        lock: "主设备离开",
        unlock: "主设备返回",
        lock_note: "仅在主设备离开后锁屏，其他设备不影响锁屏。",
        unlock_note: "仅主设备返回可触发解锁，主设备须允许解锁。",
    },
];

pub fn policy(id: &str) -> Option<&'static Policy> {
    POLICIES.iter().find(|p| p.id == id)
}

#[derive(Clone, Copy)]
pub enum Edit {
    Add(usize),
    Remove(usize),
    Single(usize),
    Primary(usize),
    Trust(usize),
    Untrust(usize),
    Lock(&'static Policy),
    Unlock(&'static Policy),
}

impl Edit {
    pub fn parse(command: &str) -> Option<Self> {
        let (op, value) = command.split_once(':')?;
        let index = || {
            let i = value.parse::<usize>().ok()?;
            (value == i.to_string()).then_some(i)
        };
        Some(match op {
            "add" => Self::Add(index()?),
            "remove" => Self::Remove(index()?),
            "single" => Self::Single(index()?),
            "primary" => Self::Primary(index()?),
            "trust" => Self::Trust(index()?),
            "untrust" => Self::Untrust(index()?),
            "lk" => Self::Lock(policy(value)?),
            "ul" => Self::Unlock(policy(value)?),
            _ => return None,
        })
    }

    pub fn target(self) -> Option<usize> {
        match self {
            Self::Add(i)
            | Self::Remove(i)
            | Self::Single(i)
            | Self::Primary(i)
            | Self::Trust(i)
            | Self::Untrust(i) => Some(i),
            Self::Lock(_) | Self::Unlock(_) => None,
        }
    }

    pub fn allowed(self, s: &Snapshot) -> bool {
        let o = &s.options;
        if !s.valid_key()
            || !s.has_group()
            || o.calibrating
            || !s.mark.is_empty()
            || self.target().is_some_and(|i| i >= s.devices.len())
        {
            return false;
        }
        let damaged = o.group_damaged;
        if damaged && !matches!(self, Self::Single(_)) {
            return false;
        }
        match self {
            Self::Add(i) => o.members.len() < 8 && s.member(i).is_none(),
            Self::Single(i) => s
                .member(i)
                .is_none_or(|m| m.available && (o.members.len() > 1 || damaged)),
            Self::Remove(i) => s.member(i).is_some_and(|m| !m.anchor),
            Self::Primary(i) => s.member(i).is_some_and(|m| m.available && !m.primary),
            Self::Trust(i) => s.member(i).is_some_and(|m| m.available && !m.unlock),
            Self::Untrust(i) => s.member(i).is_some_and(|m| m.unlock),
            Self::Lock(p) => !s.unlock_only_selected() && p.id != o.lock_policy,
            Self::Unlock(p) => p.id != o.unlock_policy,
        }
    }
}

impl Snapshot {
    pub fn radio_summary(&self, index: usize) -> String {
        let o = &self.options;
        let member = self.member(index);
        let connection = if member.is_some_and(|m| !m.available) {
            "未配对"
        } else if o.connections.len() == self.devices.len() {
            o.connections
                .get(index)
                .map(String::as_str)
                .filter(|value| matches!(*value, "已连接" | "未连接" | "未配对"))
                .unwrap_or("状态未知")
        } else {
            "状态未知"
        };
        if self.paused {
            return format!("{connection}  ·  监听暂停");
        }
        let signal = if connection == "未配对" {
            None
        } else if o.signals.len() == self.devices.len() {
            o.signals.get(index).copied().flatten()
        } else if o.connection_lock.is_none() {
            // Legacy hosts only reported RSSI for a monitored device. Never
            // replace a new host's missing fresh sample with an old reading.
            member.and_then(|m| m.raw)
        } else {
            None
        };
        match signal {
            Some(dbm @ -126..=20) => format!("{connection}  ·  BLE {dbm} dBm"),
            _ => format!("{connection}  ·  暂无广播"),
        }
    }

    pub fn member(&self, i: usize) -> Option<&Member> {
        self.options.members.iter().find(|m| m.index == i)
    }

    pub fn has_group(&self) -> bool {
        let o = &self.options;
        policy(&o.lock_policy).is_some()
            && policy(&o.unlock_policy).is_some()
            && (1..=8).contains(&o.members.len())
            && o.members.iter().filter(|m| m.anchor).count() == 1
            && o.members.iter().filter(|m| m.primary).count() == 1
            && o.members.iter().enumerate().all(|(k, m)| {
                self.devices.get(m.index) == Some(&m.name)
                    && !o.members[..k].iter().any(|other| other.index == m.index)
            })
    }

    pub fn has_unlock_member(&self) -> bool {
        let o = &self.options;
        o.members
            .iter()
            .any(|m| m.unlock && (o.unlock_policy != "primary" || m.primary))
    }

    pub fn at_anchor(&self) -> bool {
        let o = &self.options;
        o.members.is_empty()
            || (self.has_group()
                && self
                    .member(self.selected as usize)
                    .is_some_and(|m| m.anchor))
    }

    pub fn policy_summary(&self) -> String {
        self.policy_summary_for(self.preferred_mode())
    }

    pub fn policy_summary_for(&self, mode: &str) -> String {
        let o = &self.options;
        let count = o.members.len();
        let lock = policy(&o.lock_policy).map_or("待确认", |p| p.lock);
        let unlock = if self.has_unlock_member() {
            policy(&o.unlock_policy).map_or("待确认", |p| p.unlock)
        } else {
            "仅手动登录"
        };
        match mode {
            "lock" => format!("检测 {count} 台    ·    锁屏  {lock}    ·    手动登录"),
            "simulate" => format!("模拟检测 {count} 台    ·    不执行系统锁屏或解锁"),
            _ if crate::controls::unlock_only(mode) => {
                format!("检测 {count} 台    ·    不自动锁屏    ·    解锁  {unlock}")
            }
            _ => format!("检测 {count} 台    ·    锁屏  {lock}    ·    解锁  {unlock}"),
        }
    }
}
