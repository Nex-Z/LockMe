use crate::{Panel, Snapshot, group::Edit};
use gpui::{Context, px};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Live,
    Signal,
    Devices,
    Protection,
    Learning,
    History,
    Settings,
    Rules,
    Help,
}

impl Page {
    pub fn shows_devices(self, s: &Snapshot) -> bool {
        self == Self::Devices || (self == Self::Live && s.selected < 0)
    }

    pub fn is_auxiliary(self) -> bool {
        matches!(
            self,
            Self::Rules | Self::Settings | Self::Devices | Self::Help
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Live => "概览",
            Self::Signal => "实时信号",
            Self::Devices => "配对设备",
            Self::Protection => "保护与登录",
            Self::Learning => "学习与校准",
            Self::History => "历史记录",
            Self::Settings => "设置",
            Self::Rules => "判定参数",
            Self::Help => "使用帮助",
        }
    }
}

pub const MODES: [(&str, &str, &str); 6] = [
    ("simulate", "仅模拟", "记录离开和返回，不操作 Windows。"),
    (
        "lock",
        "离开锁屏 · 手动登录",
        "回来时用 Windows 登录选项手动登录。",
    ),
    (
        "active",
        "主动解锁",
        "离开后锁屏，设备稳定返回时尝试亮屏并解锁。",
    ),
    (
        "wake",
        "亮屏解锁",
        "离开后锁屏。亮屏时返回即尝试解锁，熄屏后等你亮屏。",
    ),
    (
        "unlock",
        "仅解锁 · 主动",
        "由你或 Windows 锁屏。设备离开再返回时尝试亮屏并解锁。",
    ),
    (
        "unlockwake",
        "仅解锁 · 亮屏",
        "由你或 Windows 锁屏。设备离开再返回后，熄屏时等你亮屏。",
    ),
];

pub fn unlock_only(mode: &str) -> bool {
    matches!(mode, "unlock" | "unlockwake")
}

pub fn mode_title(mode: &str) -> &'static str {
    MODES
        .into_iter()
        .find(|m| m.0 == mode)
        .map_or("仅模拟", |m| m.1)
}

impl Snapshot {
    pub fn unlock_only_unavailable(&self) -> bool {
        !self.options.armed && unlock_only(&self.options.saved_mode)
    }
    // Keep a failed preference selectable for retry, without treating it
    // as the effective, running mode on the overview.
    pub fn preferred_mode(&self) -> &str {
        if self.offline_downgrade() || self.unlock_only_unavailable() {
            &self.options.saved_mode
        } else {
            &self.options.mode
        }
    }
    pub fn unlock_only_selected(&self) -> bool {
        unlock_only(self.preferred_mode())
    }

    pub fn temporary_lock(&self) -> bool {
        let o = &self.options;
        o.armed && o.mode == "lock" && matches!(o.saved_mode.as_str(), "active" | "wake")
    }
    pub fn protection_notice(&self) -> Option<&str> {
        let o = &self.options;
        if self.unlock_only_unavailable()
            && !self.paused
            && (o.protection.is_empty() || o.protection == "仅模拟")
        {
            return Some("自动解锁未启用，请手动登录。LockMe 不会自动锁屏。");
        }
        if o.mode.is_empty() || o.protection.is_empty() {
            return None;
        }
        // The host may fall back to simulation after an unsuccessful request.
        // Keep the reason visible even when the saved preference is simulate.
        if !o.armed && o.protection == "仅模拟" {
            return match o.mode.as_str() {
                "simulate" => None,
                _ if self.paused => Some("已暂停保护，继续检测后将重新确认在场"),
                _ if !self.monitoring => Some("保护未启用，等待检测恢复"),
                "wake" | "unlockwake" => Some("保护未启用，等待屏幕状态确认"),
                _ => Some("保护未启用，请在「保护与登录」页核对设置"),
            };
        }
        Some(&o.protection)
    }

    pub(crate) fn valid_key(&self) -> bool {
        let key = &self.options.device_key;
        (1..=16).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric())
    }

    pub fn select_command(&self, index: usize) -> Option<String> {
        self.devices.get(index)?;
        if !self.options.members.is_empty()
            && (!self.has_group()
                || self.member(index).is_none()
                || self.options.calibrating
                || !self.mark.is_empty())
        {
            return None;
        }
        let command = if self.valid_key() {
            format!("select:{index}:{}", self.options.device_key)
        } else if self.options.mode.is_empty() && self.options.device_key.is_empty() {
            format!("select:{index}")
        } else {
            return None;
        };
        (command.len() <= 32).then_some(command)
    }

    pub fn offline_downgrade(&self) -> bool {
        self.valid_key()
            && !self.valid_device()
            && (matches!(self.options.saved_mode.as_str(), "active" | "lock" | "wake")
                || unlock_only(&self.options.saved_mode))
    }

    pub fn valid_device(&self) -> bool {
        self.selected >= 0
            && self.devices.get(self.selected as usize) == Some(&self.device)
            && self.valid_key()
    }

    pub fn can_calibrate(&self) -> bool {
        self.valid_device()
            && self.monitoring
            && !self.paused
            && self.mark.is_empty()
            && !self.options.calibrating
            && !self.options.armed
            && self.options.mode == "simulate"
    }

    pub fn can_request(&self, action: &str) -> bool {
        let opts = &self.options;
        match action {
            "link:on" | "link:off" => {
                self.valid_device()
                    && !self.unlock_only_selected()
                    && opts.connection_lock == Some(action == "link:off")
                    && !opts.group_damaged
                    && !opts.calibrating
                    && self.mark.is_empty()
                    && (opts.members.is_empty()
                        || (self.has_group()
                            && self
                                .member(self.selected as usize)
                                .is_some_and(|m| m.available)))
            }
            "mode:simulate" => self.valid_device() || self.offline_downgrade(),
            "mode:unlock" | "mode:unlockwake" if !opts.supports_unlock_only => false,
            "mode:lock" | "mode:active" | "mode:wake" | "mode:unlock" | "mode:unlockwake" => {
                self.valid_device()
                    && (opts.members.is_empty() || self.has_group())
                    && !opts.group_damaged
                    && self.monitoring
                    && !self.paused
                    && !opts.calibrating
                    && self.mark.is_empty()
                    && opts.can_protect
                    && (action == "mode:lock"
                        || (opts.can_unlock
                            && !opts.group_issue
                            && (opts.members.is_empty() || self.has_unlock_member())))
            }
            "enroll" => !opts.armed && self.at_anchor() && self.valid_device() && opts.can_enroll,
            "revoke" => !opts.armed && self.at_anchor() && opts.can_revoke,
            "boot" => !opts.armed && self.at_anchor() && self.valid_device() && opts.can_boot,
            "boot_remove" => !opts.armed && self.at_anchor() && opts.can_boot_remove,
            "cal_apply" => self.can_calibrate() && opts.cal_done && opts.cal_ready,
            "reset_learning" => {
                self.valid_device()
                    && !opts.calibrating
                    && self.mark.is_empty()
                    && (self.can_undo
                        || self.desk_count > 0
                        || self.near_count > 0
                        || self.away_count > 0)
            }
            "startup" | "background" => !opts.mode.is_empty(),
            "keep_days:0" | "keep_days:7" | "keep_days:14" | "keep_days:30" | "keep_days:60"
            | "keep_days:90" => !opts.mode.is_empty(),
            _ => {
                action.len() + 1 + opts.device_key.len() <= 32
                    && Edit::parse(action).is_some_and(|edit| edit.allowed(self))
            }
        }
    }
}

pub(crate) struct Request {
    pub action: String,
    group: GroupContext,
    key: String,
    device: String,
    selected: i32,
    armed: bool,
    mode: String,
    saved_mode: String,
    keep_days: u64,
    startup: bool,
    background: bool,
}

// Bind a confirmation to membership, identity and trust, but not to transient
// RSSI and phase changes. The host also verifies the rotating device key.
#[derive(PartialEq)]
struct GroupContext {
    names: Vec<String>,
    members: Vec<(usize, bool, bool, bool, bool)>,
    lock: String,
    unlock: String,
    damaged: bool,
    issue: bool,
    connection_lock: Option<bool>,
}
impl GroupContext {
    fn capture(s: &Snapshot) -> Self {
        let o = &s.options;
        Self {
            names: s.devices.clone(),
            members: o
                .members
                .iter()
                .map(|m| (m.index, m.anchor, m.primary, m.unlock, m.available))
                .collect(),
            lock: o.lock_policy.clone(),
            unlock: o.unlock_policy.clone(),
            damaged: o.group_damaged,
            issue: o.group_issue,
            connection_lock: o.connection_lock,
        }
    }
}

impl Request {
    fn new(action: &str, s: &Snapshot) -> Option<Self> {
        let o = &s.options;
        s.can_request(action).then(|| Self {
            action: action.to_string(),
            group: GroupContext::capture(s),
            key: o.device_key.clone(),
            device: s.device.clone(),
            selected: s.selected,
            armed: o.armed,
            mode: o.mode.clone(),
            saved_mode: o.saved_mode.clone(),
            keep_days: o.keep_days,
            startup: o.startup,
            background: o.background,
        })
    }

    pub fn still_valid(&self, s: &Snapshot) -> bool {
        let o = &s.options;
        self.key == o.device_key
            && self.group == GroupContext::capture(s)
            && self.device == s.device
            && self.selected == s.selected
            && self.armed == o.armed
            && self.mode == o.mode
            && self.saved_mode == o.saved_mode
            && self.keep_days == o.keep_days
            && self.startup == o.startup
            && self.background == o.background
            && s.can_request(&self.action)
    }

    fn confirmed(&self, s: &Snapshot) -> Option<String> {
        self.still_valid(s).then(|| {
            if self.action.starts_with("mode:")
                || self.action.starts_with("link:")
                || Edit::parse(&self.action).is_some()
                || matches!(
                    self.action.as_str(),
                    "reset_learning" | "cal_apply" | "enroll" | "boot"
                )
            {
                format!("{}:{}", self.action, self.key)
            } else {
                self.action.clone()
            }
        })
    }
}

impl Panel {
    pub fn send(&mut self, command: &str, cx: &mut Context<Self>) {
        self.notice = None;
        if let Some(req) = self.request.take() {
            if command == "@confirm"
                && let Some(cmd) = req.confirmed(&self.state)
            {
                if matches!(
                    Edit::parse(&req.action),
                    Some(Edit::Add(_) | Edit::Single(_))
                ) {
                    self.keyboard.device_scroll.set_offset(Default::default());
                }
                self.submit(&cmd, cx);
            }
            cx.notify();
            return;
        }
        if let Some(action) = command.strip_prefix("@ask/") {
            self.request = Request::new(action, &self.state);
            cx.notify();
            return;
        }
        if matches!(command, "@up" | "@down") {
            let scroll = if self.page.shows_devices(&self.state) {
                &self.keyboard.device_scroll
            } else {
                &self.scroll
            };
            let mut position = scroll.offset();
            let step = scroll.bounds().size.height * 0.85;
            position.y = (position.y + if command == "@up" { step } else { -step })
                .clamp(-scroll.max_offset().height, px(0.));
            scroll.set_offset(position);
            cx.notify();
            return;
        }
        let previous = self.page;
        self.page = match command {
            "@live" => Page::Live,
            "@signal" => Page::Signal,
            "@devices" => Page::Devices,
            select if select.starts_with("select:") => {
                let valid = select
                    .split(':')
                    .nth(1)
                    .and_then(|v| v.parse::<usize>().ok())
                    .and_then(|i| self.state.select_command(i));
                if valid.as_deref() == Some(select) {
                    self.submit(select, cx);
                    Page::Live
                } else {
                    self.notice = Some("设备已变化，请重新选择。");
                    self.page
                }
            }
            "@protection" => Page::Protection,
            "@learning" => Page::Learning,
            "@history" => {
                self.submit("history", cx);
                Page::History
            }
            "@settings" => Page::Settings,
            "@rules" => Page::Rules,
            "@help" => Page::Help,
            "refresh" if self.state.options.refreshing => return,
            "pair" if self.state.options.connection_lock.is_none() => return,
            "@escape" => {
                if self.page.is_auxiliary() {
                    self.back
                } else {
                    Page::Live
                }
            }
            _ => {
                if !command.starts_with('@')
                    && !command.starts_with("keep_days:")
                    && !command.starts_with("mode:")
                    && !matches!(
                        command.split(':').next(),
                        Some(
                            "add"
                                | "link"
                                | "list"
                                | "remove"
                                | "single"
                                | "primary"
                                | "trust"
                                | "untrust"
                                | "lk"
                                | "ul"
                        )
                    )
                    && !matches!(
                        command,
                        "enroll"
                            | "revoke"
                            | "boot"
                            | "boot_remove"
                            | "cal_apply"
                            | "reset_learning"
                            | "startup"
                            | "background"
                    )
                {
                    self.submit(command, cx);
                }
                return;
            }
        };
        if self.page.is_auxiliary() && !previous.is_auxiliary() {
            self.back = previous;
        }
        self.scroll.set_offset(Default::default());
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlock_only_requires_explicit_support_authorization_and_the_same_group() {
        for id in ["unlock", "unlockwake"] {
            let mut s = Snapshot::demo();
            let action = format!("mode:{id}");
            let request = Request::new(&action, &s).unwrap();
            assert_eq!(request.confirmed(&s), Some(format!("{action}:demo0")));
            s.options.supports_unlock_only = false;
            assert!(request.confirmed(&s).is_none());
            s.options.supports_unlock_only = true;
            s.options.can_unlock = false;
            assert!(request.confirmed(&s).is_none());
            s.options.can_unlock = true;
            s.options.group_issue = true;
            assert!(request.confirmed(&s).is_none());
            s.options.group_issue = false;
            s.options.device_key = "rotated".into();
            assert!(request.confirmed(&s).is_none());
            s.options.device_key = "demo0".into();
            s.options.members[0].unlock = false;
            assert!(!s.can_request(&action));
            assert!(request.confirmed(&s).is_none());
        }
    }

    #[test]
    fn unlock_only_preserves_lock_settings_without_applying_them() {
        let mut s = Snapshot::demo();
        for id in ["unlock", "unlockwake"] {
            let req = Request::new(&format!("mode:{id}"), &s).unwrap();
            s.demo_action(&req.confirmed(&s).unwrap());
            assert!(s.unlock_only_selected());
            assert!(!s.unlock_only_unavailable());
            assert!(!s.temporary_lock());
            assert_eq!(s.options.saved_mode, id);
            assert!(s.policy_summary().contains("不自动锁屏"));
            assert!(!s.can_request("link:on"));
            assert!(!s.can_request("lk:any"));
            assert!(s.can_request("ul:any"));
            assert!(s.policy_summary_for("active").contains("主设备离开"));
            assert!(s.policy_summary_for("simulate").contains("不执行"));
        }
        s.demo_action("mode:wake:demo0");
        assert!(s.can_request("lk:any"));
        assert!(s.can_request("link:on"));
        assert!(!s.unlock_only_selected());
    }

    #[test]
    fn failed_unlock_only_preferences_can_be_retried_or_reset_while_offline() {
        let mut s = Snapshot::demo();
        s.options.saved_mode = "unlockwake".into();
        s.options.mode = "simulate".into();
        s.options.protection = "仅模拟".into();
        assert!(s.unlock_only_unavailable());
        assert_eq!(s.preferred_mode(), "unlockwake");
        assert!(!s.temporary_lock());
        assert!(s.protection_notice().unwrap().contains("手动登录"));
        let req = Request::new("mode:unlockwake", &s).unwrap();
        s.selected = -1;
        assert!(req.confirmed(&s).is_none());
        assert!(s.offline_downgrade());
        assert_eq!(
            Request::new("mode:simulate", &s)
                .unwrap()
                .confirmed(&s)
                .as_deref(),
            Some("mode:simulate:demo0")
        );
    }

    #[test]
    fn connection_lock_is_confirmed_for_just_the_viewed_device() {
        let mut s = Snapshot::demo();
        s.options.device_key = "0123456789ABCDEF".into();
        s.options.armed = true;
        s.options.mode = "wake".into();
        s.paused = true;
        let request = Request::new("link:on", &s).unwrap();
        assert!(!s.can_request("link:off"));
        assert!(!s.can_request("link:on:other"));
        s.options.signals[0] = None;
        s.options.connections[0] = "已连接".into();
        let cmd = request.confirmed(&s).unwrap();
        assert_eq!(cmd, "link:on:0123456789ABCDEF");
        assert!(cmd.len() <= 32);
        s.demo_action(&cmd);
        assert_eq!(s.options.connection_lock, Some(true));
        assert!(request.confirmed(&s).is_none());
        let off = Request::new("link:off", &s).unwrap();
        assert_eq!(off.confirmed(&s).unwrap(), "link:off:0123456789ABCDEF");
        s.demo_action("select:1:0123456789ABCDEF");
        assert!(off.confirmed(&s).is_none());
        assert_eq!(s.options.connection_lock, Some(false));
        s.demo_action("select:0:demo1");
        assert_eq!(s.options.connection_lock, Some(true));
        s.options.members[0].available = false;
        assert!(!s.can_request("link:off"));
        s.options.members[0].available = true;
        s.options.group_damaged = true;
        assert!(!s.can_request("link:off"));
    }

    #[test]
    fn missing_broadcast_and_disconnection_are_independent() {
        let mut s = Snapshot::demo();
        s.options.signals = vec![Some(-45), None, Some(-67)];
        assert_eq!(s.radio_summary(0), "未连接  ·  BLE -45 dBm");
        assert_eq!(s.radio_summary(1), "已连接  ·  暂无广播");
        assert_eq!(s.radio_summary(2), "已连接  ·  BLE -67 dBm");
        s.paused = true;
        assert_eq!(s.radio_summary(2), "已连接  ·  监听暂停");
        s.paused = false;
        s.options.signals[0] = Some(-127);
        s.options.connections[0] = "invalid".into();
        assert_eq!(s.radio_summary(0), "状态未知  ·  暂无广播");
        s.options.members[1].available = false;
        assert_eq!(s.radio_summary(1), "未配对  ·  暂无广播");
        s.options.signals.remove(0);
        s.options.connections.remove(0);
        assert_eq!(s.radio_summary(0), "状态未知  ·  暂无广播");
    }

    #[test]
    fn radio_snapshot_reads_parallel_arrays_and_explicit_false() {
        let s: Snapshot = serde_json::from_value(serde_json::json!({
            "device":"手机","devices":["手机","手表"], "selected":0, "phase":"在场",
            "status":"仅模拟","samples":5,"near":-65,"weak":-80,"leaves":0,
            "returns":0,"paused":false,"learning":true,"learn_status":"等待",
            "desk_count":2,"away_count":0,"mark":"","can_undo":false,
            "history":[],"events":[], "device_key":"demo0",
            "connections":["已连接","状态未知"], "signals":[null,-62],
            "connection_lock":false, "refreshing":true, "radio_notice":"正在读取设备"
        }))
        .unwrap();
        assert_eq!(s.options.connection_lock, Some(false));
        assert!(s.options.refreshing);
        assert_eq!(s.options.radio_notice, "正在读取设备");
        assert_eq!(s.radio_summary(0), "已连接  ·  暂无广播");
        assert_eq!(s.radio_summary(1), "状态未知  ·  BLE -62 dBm");
        assert!(s.can_request("link:on"));
    }

    #[test]
    fn first_launch_picker_and_pairing_feedback_work_without_a_selected_device() {
        let mut s = Snapshot::demo();
        assert!(!Page::Live.shows_devices(&s));
        assert!(Page::Devices.shows_devices(&s));
        s.selected = -1;
        assert!(Page::Live.shows_devices(&s));
        assert!(!Page::Rules.shows_devices(&s));
        assert!(!s.can_request("link:on"));
        s.demo_action("pair");
        assert!(s.options.radio_notice.contains("Windows"));
        s.demo_action("refresh");
        assert!(s.options.radio_notice.contains("3 台"));
    }

    #[test]
    fn desktop_policies_are_independent_and_bound_to_the_device_key() {
        let mut s = Snapshot::demo();
        for action in [
            "lk:any",
            "ul:all",
            "lk:all",
            "ul:any",
            "lk:primary",
            "ul:primary",
        ] {
            s.options.device_key = "0123456789ABCDEF".into();
            let before = (
                s.options.lock_policy.clone(),
                s.options.unlock_policy.clone(),
            );
            let request = Request::new(action, &s).unwrap();
            let cmd = request.confirmed(&s).unwrap();
            assert_eq!(cmd, format!("{action}:0123456789ABCDEF"));
            assert!(cmd.len() <= 32);
            s.demo_action(&cmd);
            if let Some(new) = action.strip_prefix("lk:") {
                assert_eq!(s.options.lock_policy, new);
                assert_eq!(s.options.unlock_policy, before.1);
            } else {
                assert_eq!(s.options.unlock_policy, &action[3..]);
                assert_eq!(s.options.lock_policy, before.0);
            }
            assert!(request.confirmed(&s).is_none());
        }
    }

    #[test]
    fn membership_and_unlock_permissions_require_separate_confirmation() {
        let mut s = Snapshot::demo();
        assert!(s.select_command(2).is_none());
        assert!(!s.can_request("trust:2"));
        assert!(!s.can_request("remove:0"));
        assert!(!s.can_request("add:0"));
        for action in [
            "add:2",
            "primary:2",
            "trust:2",
            "untrust:2",
            "remove:2",
            "single:1",
        ] {
            let req = Request::new(action, &s).unwrap();
            let cmd = req.confirmed(&s).unwrap();
            assert_eq!(cmd, format!("{action}:demo0"));
            s.demo_action(&cmd);
            assert!(!s.can_request(action));
            match action {
                "add:2" => {
                    assert!(!s.member(2).unwrap().unlock);
                    assert!(s.select_command(2).is_some());
                }
                "primary:2" | "untrust:2" => assert!(!s.has_unlock_member()),
                "trust:2" => assert!(s.has_unlock_member()),
                "remove:2" => assert!(s.member(0).unwrap().primary),
                "single:1" => {
                    assert!(s.member(1).unwrap().anchor);
                    assert_eq!(s.options.members.len(), 1);
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn group_dialog_ignores_signal_changes_but_cancels_on_changed_trust_or_identity() {
        let mut s = Snapshot::demo();
        let req = Request::new("ul:all", &s).unwrap();
        s.options.members[1].filtered = Some(-59);
        s.options.members[1].phase = "返回确认".into();
        assert!(req.still_valid(&s));
        s.options.members[1].unlock = true;
        assert!(!req.still_valid(&s));
        let req = Request::new("remove:1", &s).unwrap();
        s.options.device_key = "changed".into();
        assert!(!req.still_valid(&s));
        let req = Request::new("add:2", &s).unwrap();
        s.devices[2] = "列表已变化".into();
        assert!(!req.still_valid(&s));
        let req = Request::new("lk:any", &s).unwrap();
        s.options.members.swap(0, 1);
        assert!(!req.still_valid(&s));
    }

    #[test]
    fn unavailable_or_inconsistent_devices_never_gain_unlock_rights() {
        let mut s = Snapshot::demo();
        for bad in [
            "add:99",
            "primary:0",
            "ul:all:demo0",
            "remove:-1",
            "trust:01",
            "trust:1\nrevoke",
            "lk:other",
            "lk:primary",
            "single:3",
        ] {
            assert!(Request::new(bad, &s).is_none(), "{bad}");
        }
        s.options.members[1].available = false;
        for denied in ["trust:1", "single:1", "primary:1"] {
            assert!(!s.can_request(denied));
        }
        assert!(s.can_request("remove:1"));
        s.options.members[1].index = 0;
        assert!(!s.has_group());
        assert!(!s.can_request("lk:any"));
        assert!(s.select_command(1).is_none());
    }

    #[test]
    fn viewing_another_member_never_retargets_windows_setup() {
        let mut s = Snapshot::demo();
        s.demo_action("select:1:demo0");
        s.options.can_enroll = true;
        s.options.can_boot_remove = true;
        for action in ["boot", "enroll", "revoke", "boot_remove"] {
            assert!(!s.can_request(action));
        }
        assert!(s.member(0).unwrap().anchor);
        assert_eq!(s.selected, 1);
        assert!(s.can_request("mode:active"));
        s.options.group_damaged = true;
        assert!(!s.can_request("add:2"));
        assert!(s.can_request("single:0"));
    }

    #[test]
    fn a_group_issue_blocks_automatic_modes_but_allows_recovery() {
        let mut s = Snapshot::demo();
        let req = Request::new("mode:active", &s).unwrap();
        s.options.group_issue = true;
        assert!(req.confirmed(&s).is_none());
        assert!(!s.can_request("mode:wake"));
        assert!(s.can_request("mode:simulate"));
        assert!(s.can_request("remove:1"));
        s.options.group_damaged = true;
        assert!(!s.can_request("mode:lock"));
        assert!(!s.can_request("remove:1"));
        assert!(s.can_request("single:0"));
    }

    #[test]
    fn missing_device_still_allows_only_a_key_bound_downgrade() {
        let mut s = Snapshot::demo();
        s.selected = -1;
        assert_eq!(s.select_command(1).as_deref(), Some("select:1:demo0"));
        assert!(s.select_command(999).is_none());
        assert!(!s.can_request("mode:simulate"));
        s.options.saved_mode = "active".into();
        assert!(!s.can_request("mode:active"));
        let req = Request::new("mode:simulate", &s).unwrap();
        assert_eq!(req.confirmed(&s).as_deref(), Some("mode:simulate:demo0"));
        s.options.device_key.clear();
        assert!(req.confirmed(&s).is_none());
        assert!(s.select_command(1).is_none());
    }

    #[test]
    fn temporary_lock_can_be_saved_as_manual_login_and_any_mode_change_cancels_it() {
        let mut s = Snapshot::demo();
        s.options.mode = "lock".into();
        s.options.saved_mode = "wake".into();
        s.options.armed = true;
        assert!(s.temporary_lock());
        let req = Request::new("mode:lock", &s).unwrap();
        assert_eq!(req.confirmed(&s).as_deref(), Some("mode:lock:demo0"));
        s.options.saved_mode = "lock".into();
        assert!(!s.temporary_lock());
        assert!(req.confirmed(&s).is_none());
    }

    #[test]
    fn saved_mode_cannot_hide_a_failed_start_or_imply_live_protection() {
        let mut s = Snapshot::demo();
        s.options.protection = "仅模拟".into();
        assert_eq!(s.protection_notice(), None);
        s.options.protection = "登录组件未安装或校验未通过".into();
        assert_eq!(s.protection_notice(), Some("登录组件未安装或校验未通过"));
        s.options.mode = "wake".into();
        s.options.protection = "仅模拟".into();
        assert!(s.protection_notice().unwrap().contains("屏幕状态"));
        s.paused = true;
        assert!(s.protection_notice().unwrap().contains("暂停"));
    }

    #[test]
    fn active_protection_blocks_setup_even_with_stale_capability_flags() {
        let mut s = Snapshot::demo();
        s.options.can_enroll = true;
        s.options.can_boot_remove = true;
        for command in ["enroll", "revoke", "boot", "boot_remove"] {
            assert!(s.can_request(command));
            s.options.armed = true;
            assert!(!s.can_request(command));
            s.options.armed = false;
        }
    }

    #[test]
    fn all_mode_requests_fit_the_hosts_line_limit() {
        let mut s = Snapshot::demo();
        s.options.device_key = "0123456789ABCDEF".into();
        for (name, _, _) in MODES {
            let req = Request::new(&format!("mode:{name}"), &s).unwrap();
            let cmd = req.confirmed(&s).unwrap();
            assert_eq!(cmd, format!("mode:{name}:0123456789ABCDEF"));
            assert!(cmd.len() <= 32);
        }
        s.options.cal_done = true;
        s.options.cal_ready = true;
        s.options.can_enroll = true;
        for command in ["cal_apply", "enroll", "boot", "reset_learning"] {
            let r = Request::new(command, &s).unwrap();
            let cmd = r.confirmed(&s).unwrap();
            assert_eq!(cmd, format!("{command}:0123456789ABCDEF"));
            assert!(cmd.len() <= 32);
            s.options.device_key = "new".into();
            assert!(r.confirmed(&s).is_none());
            s.options.device_key = "0123456789ABCDEF".into();
        }
    }

    #[test]
    fn protection_challenges_are_bound_to_current_device_and_mode() {
        let mut s = Snapshot::demo();
        let request = Request::new("mode:wake", &s).unwrap();
        assert_eq!(request.confirmed(&s).as_deref(), Some("mode:wake:demo0"));
        s.options.device_key = "rotated".into();
        assert!(request.confirmed(&s).is_none());
        s.options.device_key = "demo0".into();
        s.options.mode = "active".into();
        assert!(request.confirmed(&s).is_none());
        s.options.mode = "simulate".into();
        s.options.armed = true;
        assert!(request.confirmed(&s).is_none());
        s.options.armed = false;
        s.devices[0] = "替换后的设备".into();
        assert!(request.confirmed(&s).is_none());
    }

    #[test]
    fn unavailable_capabilities_and_invalid_commands_fail_closed() {
        let mut s = Snapshot::demo();
        let req = Request::new("mode:active", &s).unwrap();
        s.options.can_unlock = false;
        assert!(req.confirmed(&s).is_none());
        assert!(s.can_request("mode:lock"));
        assert!(!s.can_request("mode:wake"));
        s.options.can_protect = false;
        assert!(!s.can_request("mode:lock"));
        for name in [
            "mode:wake:demo0",
            "mode:unknown",
            "keep_days:1",
            "boot\nrevoke",
            "enroll",
        ] {
            assert!(Request::new(name, &s).is_none());
        }
        s.options.can_protect = true;
        s.options.device_key = "x\nboot".into();
        assert!(!s.can_request("mode:lock"));
    }

    #[test]
    fn calibration_requires_monitoring_and_simulation_even_when_disarmed() {
        let mut s = Snapshot::demo();
        assert!(s.can_calibrate());
        assert!(!s.can_request("cal_apply"));
        s.options.cal_done = true;
        s.options.cal_ready = true;
        let req = Request::new("cal_apply", &s).unwrap();
        s.monitoring = false;
        assert!(!s.can_calibrate());
        s.monitoring = true;
        s.options.mode = "lock".into();
        assert!(!s.can_calibrate());
        assert!(req.confirmed(&s).is_none());
    }

    #[test]
    fn legacy_snapshot_is_usable_but_cannot_request_protection() {
        let s: Snapshot = serde_json::from_value(serde_json::json!({
            "device":"旧设备","devices":["旧设备"], "selected":0, "phase":"在场",
            "status":"仅模拟","samples":5,"near":-65,"weak":-80,"leaves":0,
            "returns":0,"paused":false,"learning":true,"learn_status":"等待",
            "desk_count":2,"away_count":0,"mark":"","can_undo":false,
            "history":[],"events":[]
        }))
        .unwrap();
        assert!(s.can_mark());
        assert!(s.options.connection_lock.is_none());
        assert!(!s.can_request("link:on"));
        assert!(!s.can_request("mode:lock"));
        assert!(!s.can_request("enroll"));
    }
}
