use crate::{Panel, Snapshot};
use gpui::{Context, px};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Live,
    Protection,
    Learning,
    History,
    Settings,
    Rules,
    Help,
}

impl Page {
    pub fn name(self) -> &'static str {
        match self {
            Self::Live => "实时检测",
            Self::Protection => "保护",
            Self::Learning => "学习校准",
            Self::History => "历史",
            Self::Settings => "设置",
            Self::Rules => "判定参数",
            Self::Help => "使用帮助",
        }
    }
}

pub const MODES: [(&str, &str, &str); 4] = [
    ("simulate", "仅模拟", "记录离开和返回，不操作 Windows。"),
    (
        "lock",
        "手动登录",
        "离开后锁屏，回来时使用 Windows 登录选项。",
    ),
    (
        "active",
        "主动解锁",
        "离开后锁屏，设备稳定返回时尝试亮屏并解锁。",
    ),
    (
        "wake",
        "亮屏解锁",
        "屏幕亮着时直接尝试解锁。熄屏后，等手动亮屏再确认。",
    ),
];

pub fn mode_title(mode: &str) -> &'static str {
    MODES
        .into_iter()
        .find(|m| m.0 == mode)
        .map_or("仅模拟", |m| m.1)
}

impl Snapshot {
    pub fn protection_notice(&self) -> Option<&str> {
        let o = &self.options;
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
                "wake" => Some("保护未启用，等待屏幕状态确认"),
                _ => Some("保护未启用，请在保护页核对设置"),
            };
        }
        Some(&o.protection)
    }

    pub fn valid_device(&self) -> bool {
        let key = &self.options.device_key;
        self.selected >= 0
            && self.devices.get(self.selected as usize) == Some(&self.device)
            && (1..=16).contains(&key.len())
            && key.bytes().all(|b| b.is_ascii_alphanumeric())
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
            "mode:simulate" => self.valid_device(),
            "mode:lock" | "mode:active" | "mode:wake" => {
                self.valid_device()
                    && self.monitoring
                    && !self.paused
                    && !opts.calibrating
                    && self.mark.is_empty()
                    && opts.can_protect
                    && (action == "mode:lock" || opts.can_unlock)
            }
            "enroll" => !opts.armed && self.valid_device() && opts.can_enroll,
            "revoke" => !opts.armed && opts.can_revoke,
            "boot" => !opts.armed && self.valid_device() && opts.can_boot,
            "boot_remove" => !opts.armed && opts.can_boot_remove,
            "cal_apply" => self.can_calibrate() && opts.cal_done && opts.cal_ready,
            "startup" | "background" => !opts.mode.is_empty(),
            "keep_days:0" | "keep_days:7" | "keep_days:14" | "keep_days:30" | "keep_days:60"
            | "keep_days:90" => !opts.mode.is_empty(),
            _ => false,
        }
    }
}

pub(crate) struct Request {
    pub action: String,
    key: String,
    device: String,
    selected: i32,
    armed: bool,
    mode: String,
    keep_days: u64,
    startup: bool,
    background: bool,
}

impl Request {
    fn new(action: &str, s: &Snapshot) -> Option<Self> {
        let o = &s.options;
        s.can_request(action).then(|| Self {
            action: action.to_string(),
            key: o.device_key.clone(),
            device: s.device.clone(),
            selected: s.selected,
            armed: o.armed,
            mode: o.mode.clone(),
            keep_days: o.keep_days,
            startup: o.startup,
            background: o.background,
        })
    }

    pub fn still_valid(&self, s: &Snapshot) -> bool {
        let o = &s.options;
        self.key == o.device_key
            && self.device == s.device
            && self.selected == s.selected
            && self.armed == o.armed
            && self.mode == o.mode
            && self.keep_days == o.keep_days
            && self.startup == o.startup
            && self.background == o.background
            && s.can_request(&self.action)
    }

    fn confirmed(&self, s: &Snapshot) -> Option<String> {
        self.still_valid(s).then(|| {
            if self.action.starts_with("mode:") {
                format!("{}:{}", self.action, self.key)
            } else {
                self.action.clone()
            }
        })
    }
}

impl Panel {
    pub fn send(&mut self, command: &str, cx: &mut Context<Self>) {
        if let Some(req) = self.request.take() {
            if command == "@confirm"
                && let Some(cmd) = req.confirmed(&self.state)
            {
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
            let mut position = self.scroll.offset();
            let step = self.scroll.bounds().size.height * 0.85;
            position.y = (position.y + if command == "@up" { step } else { -step })
                .clamp(-self.scroll.max_offset().height, px(0.));
            self.scroll.set_offset(position);
            cx.notify();
            return;
        }
        self.page = match command {
            "@live" => Page::Live,
            "@protection" => Page::Protection,
            "@learning" => Page::Learning,
            "@history" => {
                self.submit("history", cx);
                Page::History
            }
            "@settings" => Page::Settings,
            "@rules" => Page::Rules,
            "@help" => Page::Help,
            "@escape" => {
                if self.page == Page::Rules || self.page == Page::Help {
                    Page::Settings
                } else {
                    Page::Live
                }
            }
            _ => {
                if !command.starts_with('@')
                    && !command.starts_with("keep_days:")
                    && !command.starts_with("mode:")
                    && !matches!(
                        command,
                        "enroll"
                            | "revoke"
                            | "boot"
                            | "boot_remove"
                            | "cal_apply"
                            | "startup"
                            | "background"
                    )
                {
                    self.submit(command, cx);
                }
                return;
            }
        };
        self.scroll.set_offset(Default::default());
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!s.can_request("mode:lock"));
        assert!(!s.can_request("enroll"));
    }
}
