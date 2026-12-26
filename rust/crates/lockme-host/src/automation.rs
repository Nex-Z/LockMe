//! This is the only desktop boundary that can initiate Windows session actions.
use crate::{package, tray};
use lockme_core::{
    group::{GroupGuard as Guard, Member, Strategies},
    protection::{Action, Behavior, Console},
};
use lockme_platform::{APPROVAL, Handle, exchange::Client, reg::Key, session, vault::Binding};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{
            Power::*,
            Shutdown::LockWorkStation,
            SystemInformation::{GetTickCount, GetTickCount64},
            Threading::*,
        },
        UI::Input::KeyboardAndMouse::*,
    },
    core::w,
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP: &str = "LockMe Rust";
fn command() -> Option<String> {
    let path = std::env::current_exe().ok()?;
    Some(format!("\"{}\" --login", path.to_str()?))
}
pub fn startup() -> bool {
    Key::user(RUN, false)
        .and_then(|k| k.text(APP))
        .is_some_and(|s| Some(s) == command())
}
pub fn set_startup(enable: bool) -> bool {
    let (Some(k), Some(cmd)) = (Key::user(RUN, true), command()) else {
        return false;
    };
    if let Some(value) = k.text(APP)
        && value != cmd
    {
        return false;
    }
    if enable {
        k.set_text(APP, &cmd)
    } else {
        k.delete(APP)
    }
}
pub(crate) fn ms() -> u64 {
    unsafe { GetTickCount64() }
}

// RustService remains set after a successful installation. Boot belongs to
// the enrolled device, even when the desktop is monitoring another one.
fn boot_status(
    service: bool,
    recorded: bool,
    boot: Option<u32>,
    selected_approved: bool,
) -> &'static str {
    match (service, boot) {
        (true, Some(1)) if selected_approved => "已配置开机登录",
        (true, Some(1)) => "已配置开机登录，未确认当前设备授权",
        (false, _) | (true, Some(0)) if recorded => "服务配置未完成，请先移除再试",
        (true, _) => "已安装服务，未确认当前设备授权",
        (false, _) => "未配置开机登录",
    }
}

fn console(display: Option<bool>) -> Console {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    let idle = unsafe {
        (GetLastInputInfo(&mut last) != 0).then(|| GetTickCount().wrapping_sub(last.dwTime))
    }
    .filter(|v| *v <= i32::MAX as u32);
    Console {
        locked: if tray::available() {
            session::locked()
        } else {
            None
        },
        idle,
        display,
    }
}
struct Lease(Handle);
impl Lease {
    fn acquire() -> Option<Self> {
        unsafe {
            let h = Handle::take(CreateMutexW(
                std::ptr::null(),
                0,
                w!("Local\\LockMe.WindowsLock"),
            ))?;
            if !matches!(
                WaitForSingleObject(h.raw(), 0),
                WAIT_OBJECT_0 | WAIT_ABANDONED
            ) {
                return None;
            }
            Some(Self(h))
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0.raw());
        }
    }
}
#[derive(Default)]
pub struct Automation {
    lease: Option<Lease>,
    client: Option<Client>,
    guard: Guard,
    mode: Behavior,
    pub display: Option<bool>,
    message: Option<&'static str>,
    progress: u32,
    info: serde_json::Value,
    checked: u64,
    can_protect: bool,
    can_unlock: bool,
    old_owner: bool,
}
pub type Event = (&'static str, &'static str);
impl Automation {
    pub fn link_status(&self, id: &str) -> Option<&'static str> {
        self.guard.link_status(id)
    }

    pub fn enabled(&self) -> bool {
        self.lease.is_some()
    }
    pub fn adaptive_return(&self) -> bool {
        self.enabled() && self.guard.adaptive_return()
    }
    pub fn effective(&self, desired: Behavior) -> Behavior {
        if self.enabled() {
            self.mode
        } else if desired.unlock_only() {
            Behavior::Simulate
        } else {
            desired
        }
    }
    // Authorization loss must never introduce permission to lock the desktop.
    fn disable_unlock(&mut self) {
        if !self.mode.locks() {
            self.block("自动解锁不可用，请手动登录，当前仅模拟");
            return;
        }
        self.client = None;
        self.mode = Behavior::Lock;
        self.guard = Guard::start(Behavior::Lock);
        self.progress = 0;
        self.message = Some("保留离开锁屏，本次请手动登录");
        self.invalidate();
    }
    pub fn pending(&self) -> bool {
        self.client.as_ref().is_some_and(Client::pending)
    }
    pub fn status(&self) -> &'static str {
        self.message.unwrap_or_else(|| {
            if self.old_owner && !self.enabled() {
                "其他版本保护中，本程序仅模拟"
            } else {
                self.guard.status()
            }
        })
    }
    pub fn invalidate(&mut self) {
        self.checked = 0;
    }
    pub fn stop(&mut self) {
        self.client = None;
        self.lease = None;
        self.mode = Behavior::Simulate;
        self.guard = Guard::default();
        self.checked = 0;
        self.progress = 0;
        self.message = None;
    }
    fn block(&mut self, msg: &'static str) -> bool {
        self.stop();
        self.message = Some(msg);
        false
    }
    pub fn start(&mut self, mode: Behavior, id: &str) -> bool {
        self.stop();
        if mode == Behavior::Simulate {
            return true;
        }
        let c = console(self.display);
        if c.locked != Some(false) || c.idle.is_none() {
            return self.block("请在已解锁的本机控制台启用");
        }
        self.lease = Lease::acquire();
        if !self.enabled() {
            return self.block("其他版本保护中，本程序仅模拟");
        }
        if mode.automatic() {
            if mode.needs_lit_display() && c.display.is_none() {
                return self.block("屏幕状态未知，未启用亮屏解锁");
            }
            if !package::installed() && !package::legacy() {
                return self.block("登录组件未安装或校验未通过");
            }
            self.client = Client::arm(id);
            if self.client.is_none() {
                return self.block("此设备或账户尚未授权，当前仅模拟");
            }
        }
        self.guard = Guard::start(mode);
        self.mode = mode;
        true
    }
    pub fn reconfirm(&mut self) {
        self.guard.reset();
        if let Some(c) = &mut self.client {
            c.end();
        }
    }
    pub fn on_display(&mut self, value: Option<bool>) {
        let prev = self.display;
        self.display = value;
        if self.enabled() && prev != value {
            if self.mode.needs_lit_display()
                && value != Some(true)
                && let Some(c) = &mut self.client
            {
                c.end();
            }
            self.guard.display(ms(), console(value));
        }
    }
    pub fn session(&mut self, locked: bool) -> Option<Event> {
        self.invalidate();
        if !self.enabled() {
            return None;
        }
        let c = console(self.display);
        if c.locked != Some(locked) {
            self.block("会话状态无法核对，已停止保护");
            return None;
        }
        let confirmed = self.client.as_mut().is_some_and(Client::end);
        if !locked {
            self.message = None
        }
        self.guard.session(ms(), c);
        self.progress = 0;
        (!locked && confirmed).then_some(("unlock_accepted", "Windows 确认本次授权成功"))
    }
    pub fn tick(
        &mut self,
        strategies: Strategies,
        members: &[Member<'_>],
        healthy: bool,
    ) -> Option<Event> {
        if !self.enabled() {
            return None;
        }
        if !healthy {
            self.reconfirm();
            return None;
        }
        let now = ms();
        let c = console(self.display);
        if c.locked.is_none() {
            self.block("本机会话中断，保护已停止");
            return Some(("interrupt", "会话中断"));
        }
        let old = self.guard.status();
        let (action, near) = self.guard.tick(now, c, strategies, members);
        match action {
            Action::Lock => {
                let os = console(self.display);
                if !self.mode.locks()
                    || os.locked != Some(false)
                    || os.idle.is_none_or(|age| age < 15000)
                    || unsafe { LockWorkStation() } == 0
                {
                    self.guard.fail()
                }
            }
            Action::Request { wake } => {
                if !self.mode.automatic()
                    || !tray::available()
                    || session::locked() != Some(true)
                    || (!package::installed() && !package::legacy())
                {
                    self.disable_unlock();
                    return Some(("refused", "未通过登录组件校验"));
                }
                if wake {
                    unsafe {
                        SetThreadExecutionState(ES_DISPLAY_REQUIRED);
                    }
                }
                if !self.client.as_mut().is_some_and(Client::begin) {
                    self.disable_unlock();
                    return Some(("refused", "授权不可用，请手动登录"));
                }
            }
            Action::None => {}
        }
        if self.pending()
            && let Some(link) = &mut self.client
        {
            let safe = tray::available()
                && near
                && c.locked == Some(true)
                && (!self.mode.needs_lit_display() || self.display == Some(true));
            match link.poll(safe) {
                Err(error) => {
                    self.disable_unlock();
                    return Some(("refused", error));
                }
                Ok(p) if p != self.progress => {
                    self.progress = p;
                    return Some((
                        "request",
                        match p {
                            1 => "请求已加密发送",
                            2 => "组件已接收",
                            3 => "由 Windows 验证",
                            _ => "等待会话确认",
                        },
                    ));
                }
                _ => {}
            }
        }
        let tag = match self.mode {
            Behavior::Active if self.guard.armed() => "active_ready",
            Behavior::Wake if self.guard.armed() => "wake_ready",
            Behavior::UnlockActive if self.guard.armed() => "unlock_ready",
            Behavior::UnlockWake if self.guard.armed() => "unlockwake_ready",
            Behavior::Lock if self.guard.armed() => "lock_ready",
            _ => "protection",
        };
        (old != self.guard.status()).then_some((tag, self.guard.status()))
    }

    fn refresh(&mut self, id: &str) {
        self.checked = ms().max(1);
        self.old_owner = !self.enabled()
            && unsafe {
                Handle::take(OpenMutexW(0x100000, 0, w!("Local\\LockMe.WindowsLock"))).is_some()
            };
        let c = console(self.display);
        self.can_protect = !self.old_owner && c.locked == Some(false) && c.idle.is_some();
        let account = session::Account::interactive_for_cleanup();
        let key = Key::machine(APPROVAL, false);
        let owned = key.as_ref().is_some_and(|k| {
            k.text("RustProduct").as_deref() == Some(package::TITLE)
                && account
                    .as_ref()
                    .is_some_and(|a| k.text("Owner").as_ref() == Some(&a.sid))
        });
        let installed = package::installed();
        let legacy = !installed && package::legacy();
        let binding = Binding::approved(id);
        let service = lockme_boot::installed();
        let recorded = owned
            && key
                .as_ref()
                .is_some_and(|k| k.number("RustService") == Some(1));
        self.can_unlock = (installed || legacy) && binding.is_some();
        let component = match (installed, legacy, self.can_unlock) {
            (true, _, true) => "Rust 登录组件已授权",
            (_, true, true) => "原版登录组件已验证，可沿用授权",
            (true, _, false) | (_, true, false) => "当前账户或设备未通过授权检查",
            _ if key.is_some() => "已有授权，组件版本未通过校验",
            _ if package::PROVIDER.is_empty() => "开发版未附带登录组件",
            _ => "尚未授权，可使用手动登录",
        };
        let boot = boot_status(
            service,
            recorded,
            key.as_ref().and_then(|k| k.number("Boot")),
            binding.is_some_and(|b| b.boot),
        );
        let manage = self.can_protect
            && !self.enabled()
            && account.is_some()
            && !package::PROVIDER.is_empty();
        self.info = serde_json::json!({
            "component":component,"boot_status":boot,"startup":startup(),
            "can_enroll":manage&&!installed&&!legacy&&key.is_none()&&account.is_some_and(|a|a.kind==1||session::hello_allows_password()),
            "can_revoke":manage&&owned,
            "can_boot":manage&&owned&&installed&&self.can_unlock&&!service&&!recorded,
            "can_boot_remove":manage&&owned&&(service||recorded),
        });
    }
    pub fn view(&mut self, id: &str, monitoring: bool, managing: bool) -> serde_json::Value {
        if self.checked == 0 || ms().saturating_sub(self.checked) > 10000 {
            self.refresh(id)
        }
        let mut v = self.info.clone();
        if managing {
            for cmd in ["can_enroll", "can_revoke", "can_boot", "can_boot_remove"] {
                v[cmd] = false.into();
            }
        }
        v["armed"] = self.enabled().into();
        v["can_protect"] = (monitoring && self.can_protect && !managing).into();
        v["can_unlock"] = (monitoring && self.can_unlock && !managing).into();
        v["protection"] = self.status().into();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_devices_preserves_the_enrolled_boot_status() {
        for recorded in [true, false] {
            let status = |selected: &str| boot_status(true, recorded, Some(1), selected == "A");
            assert_eq!(status("A"), "已配置开机登录");
            assert_eq!(status("B"), "已配置开机登录，未确认当前设备授权");
            assert_eq!(status(""), status("B"));
        }
    }

    #[test]
    fn only_known_incomplete_service_records_prompt_for_cleanup() {
        let recovery = "服务配置未完成，请先移除再试";
        assert_eq!(boot_status(false, true, Some(1), true), recovery);
        assert_eq!(boot_status(false, true, Some(0), false), recovery);
        assert_eq!(boot_status(true, true, Some(0), false), recovery);
        for (recorded, boot) in [(false, Some(0)), (true, None), (true, Some(2))] {
            assert_eq!(
                boot_status(true, recorded, boot, false),
                "已安装服务，未确认当前设备授权"
            );
        }
        assert_eq!(boot_status(false, false, None, false), "未配置开机登录");
    }

    #[test]
    fn unlock_only_fails_closed_without_retaining_a_lock_permit() {
        for mode in [Behavior::UnlockActive, Behavior::UnlockWake] {
            let handle =
                unsafe { Handle::take(CreateMutexW(std::ptr::null(), 1, std::ptr::null())) }
                    .unwrap();
            let mut a = Automation {
                mode,
                guard: Guard::start(mode),
                lease: Some(Lease(handle)),
                ..Default::default()
            };
            assert_eq!(a.effective(mode), mode);
            a.disable_unlock();
            assert_eq!(a.effective(mode), Behavior::Simulate);
            assert!(!a.enabled() && !a.pending());
            assert!(a.status().contains("手动登录"));
        }
    }

    #[test]
    fn rejected_request_retains_lock_only_and_releases_on_stop() {
        // A private, unnamed handle cannot collide with the live application's mutex.
        let handle =
            unsafe { Handle::take(CreateMutexW(std::ptr::null(), 1, std::ptr::null())) }.unwrap();
        let mut a = Automation {
            mode: Behavior::Wake,
            guard: Guard::start(Behavior::Wake),
            lease: Some(Lease(handle)),
            ..Default::default()
        };
        assert!(a.enabled());
        a.disable_unlock();
        assert_eq!(a.effective(Behavior::Wake), Behavior::Lock);
        assert!(a.enabled() && !a.pending());
        assert_eq!(
            a.guard
                .tick(
                    7000,
                    Console {
                        locked: Some(true),
                        display: Some(true),
                        idle: Some(10)
                    },
                    Strategies::default(),
                    &[]
                )
                .0,
            Action::None
        );
        a.stop();
        assert!(!a.enabled());
    }
}
