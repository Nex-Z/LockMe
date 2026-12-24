//! The hidden window only handles shell messages. No BLE, disk or panel work runs here.
use crate::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::System::Power::*;
static SESSION_READY: AtomicBool = AtomicBool::new(false);
pub fn available() -> bool {
    SESSION_READY.load(Ordering::Acquire)
}
const DISPLAY: windows_sys::core::GUID =
    windows_sys::core::GUID::from_u128(0x2b84c20e_ad23_4ddf_93db_05ffbd7efca5);
fn subscribe_display(hwnd: HWND) -> Option<HPOWERNOTIFY> {
    let handle =
        unsafe { RegisterPowerSettingNotification(hwnd, &DISPLAY, DEVICE_NOTIFY_WINDOW_HANDLE) };
    (handle != 0).then_some(handle)
}
unsafe fn power(data: *const std::ffi::c_void) {
    if !data.is_null() {
        let value = unsafe { &*data.cast::<POWERBROADCAST_SETTING>() };
        if value.DataLength == 4
            && value.PowerSetting.data1 == DISPLAY.data1
            && value.PowerSetting.data2 == DISPLAY.data2
            && value.PowerSetting.data3 == DISPLAY.data3
            && value.PowerSetting.data4 == DISPLAY.data4
        {
            let state = match unsafe { value.Data.as_ptr().cast::<u32>().read_unaligned() } {
                0 => Some(false),
                1 | 2 => Some(true),
                _ => None,
            };
            #[cfg(test)]
            if state.is_some() {
                DISPLAY_OBSERVED.store(true, Ordering::Release)
            }
            send(Command::Display(state));
        }
    }
}
use std::{
    mem::size_of,
    ptr::null_mut,
    sync::{Mutex, OnceLock, mpsc::SyncSender},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, RemoteDesktop::*, Threading::CreateMutexW},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CLASS: *const u16 = w!("LockMe.Rust.Observer.09");
const OPEN: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
const UPDATE: u32 = WM_APP + 3;
const QUIT: u32 = WM_APP + 4;
const DISPLAY_REFRESH: u32 = WM_APP + 5;

pub fn refresh_display() {
    if let Some(shell) = SHELL.get() {
        unsafe {
            PostMessageW(shell.window as HWND, DISPLAY_REFRESH, 0, 0);
        }
    }
}

fn renew_display(hwnd: HWND, token: &mut Option<HPOWERNOTIFY>) {
    if let Some(old) = token.take() {
        unsafe {
            UnregisterPowerSettingNotification(old);
        }
    }
    *token = subscribe_display(hwnd);
}

pub struct Info {
    pub tip: String,
    pub paused: bool,
    pub selected: bool,
    pub monitoring: bool,
    pub marking: bool,
    pub learning: bool,
    pub undo: bool,
}

struct Shell {
    tx: SyncSender<Command>,
    window: usize,
    icon: usize,
    taskbar_created: u32,
    info: Mutex<Info>,
}

static SHELL: OnceLock<Shell> = OnceLock::new();

pub fn update(status: Info) {
    let Some(shell) = SHELL.get() else { return };
    if let Ok(mut guard) = shell.info.lock() {
        let changed = status.tip != guard.tip;
        *guard = status;
        if changed {
            unsafe {
                PostMessageW(shell.window as HWND, UPDATE, 0, 0);
            }
        }
    }
}

// Give the observer its own teal radio symbol so it can sit next to the
// production lock icon. The shell scales this 32-bit icon for the taskbar.
fn make_icon() -> HICON {
    let mut mask = [0u8; 128];
    let mut pixels = [0u32; 1024];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let x = (i % 32) as f32 - 15.5;
        let y = ((i / 32) as f32 - 15.5).abs();
        if x * x + y * y > 248. {
            mask[i / 8] |= 0x80 >> (i % 8);
        } else {
            let spine = x.abs() <= 1.5 && y < 11.;
            let diagonals = x.abs() <= 8. && (x.abs() * 0.75 - y).abs() < 1.7;
            let corner = (0.0..8.0).contains(&x) && (x * 0.75 + y - 10.).abs() < 1.7;
            *pixel = if spine || diagonals || corner {
                0xffff_ffff
            } else {
                0xff07_8678
            };
        }
    }
    unsafe {
        CreateIcon(
            GetModuleHandleW(null_mut()),
            32,
            32,
            1,
            32,
            mask.as_ptr(),
            pixels.as_ptr().cast(),
        )
    }
}

fn notify(action: u32) -> bool {
    let Some(shell) = SHELL.get() else {
        return false;
    };
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: shell.window as HWND,
        uID: 9,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: shell.icon as HICON,
        ..Default::default()
    };
    if let Ok(info) = shell.info.lock() {
        for (c, out) in info.tip.encode_utf16().zip(data.szTip.iter_mut().take(127)) {
            *out = c;
        }
    }
    unsafe { Shell_NotifyIconW(action, &data) != 0 }
}

fn send(command: Command) {
    if let Some(shell) = SHELL.get() {
        enqueue(&shell.tx, command, &SESSION_READY);
    }
}

// A lost power/session transition invalidates even a previously lit screen.
// Keep the window thread nonblocking. A fresh subscription requires a restart.
fn enqueue(tx: &SyncSender<Command>, command: Command, ready: &AtomicBool) {
    if let Err(e) = tx.try_send(command) {
        use std::sync::mpsc::TrySendError::*;
        let (Full(c) | Disconnected(c)) = e;
        if matches!(
            c,
            Command::Display(_) | Command::Session(_) | Command::Suspend | Command::Resume
        ) {
            ready.store(false, Ordering::Release);
        }
    }
}

#[test]
fn dropped_power_or_session_events_disable_automation() {
    for cmd in [
        Command::Display(Some(false)),
        Command::Session(true),
        Command::Suspend,
        Command::Resume,
    ] {
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        let ready = AtomicBool::new(true);
        enqueue(&tx, Command::User("open".into()), &ready);
        enqueue(&tx, Command::User("open".into()), &ready);
        assert!(ready.load(Ordering::Acquire));
        enqueue(&tx, cmd, &ready);
        assert!(!ready.load(Ordering::Acquire));
    }
}

fn menu(hwnd: HWND) {
    let Some(shell) = SHELL.get() else { return };
    let (paused, learning, selected, markable, undo) = match shell.info.lock() {
        Ok(state) => (
            state.paused,
            state.learning,
            state.selected,
            state.monitoring && state.learning && !state.marking,
            state.undo,
        ),
        Err(_) => return,
    };
    let rows = [
        ("LockMe Rust · 打开控制面板", "open", true),
        (
            if paused {
                "继续检测"
            } else {
                "暂停检测"
            },
            "pause",
            true,
        ),
        ("暂停 15 分钟后自动恢复", "pause15", selected && !paused),
        ("", "", false),
        ("标记离开（10 秒后采样）", "away", markable),
        ("标记已返回", "near", markable),
        (
            if learning {
                "暂停自动学习"
            } else {
                "启用自动学习"
            },
            "learning",
            selected,
        ),
        ("撤销阈值调整并暂停学习", "undo", selected && undo),
        ("", "", false),
        ("打开本地日志", "logs", true),
        ("打开导出目录", "exports", true),
        ("刷新已配对设备", "refresh", true),
        ("退出 LockMe Rust", "exit", true),
    ];
    // TrackPopupMenu runs a nested message loop. Never hold a mutex across it.
    unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return;
        }
        for (idx, (name, _, enabled)) in rows.iter().enumerate() {
            let text: Vec<_> = name.encode_utf16().chain([0]).collect();
            let flags = if name.is_empty() {
                MF_SEPARATOR
            } else if *enabled {
                MF_STRING
            } else {
                MF_GRAYED
            };
            AppendMenuW(popup, flags, idx + 1, text.as_ptr());
        }
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            popup,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        DestroyMenu(popup);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        if choice > 0
            && let Some((_, cmd, true)) = rows.get(choice as usize - 1)
        {
            if *cmd == "exit" {
                DestroyWindow(hwnd);
            } else {
                send(Command::User(cmd.to_string()));
            }
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        TRAY => match l as u32 {
            WM_LBUTTONUP => send(Command::User("open".into())),
            WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
            _ => {}
        },
        OPEN => send(Command::User("open".into())),
        QUIT | WM_CLOSE => unsafe {
            DestroyWindow(hwnd);
        },
        UPDATE => {
            if !notify(NIM_MODIFY) {
                notify(NIM_ADD);
            }
        }
        WM_POWERBROADCAST => {
            match w {
                x if x == PBT_POWERSETTINGCHANGE as usize => unsafe { power(l as _) },
                4 => send(Command::Suspend),
                6 | 7 | 18 => send(Command::Resume),
                _ => {}
            }
            return 1;
        }
        WM_WTSSESSION_CHANGE => match w {
            2 | 3 | 4 | 6 | 9 | 11 => send(Command::Suspend),
            1 | 5 => send(Command::Resume),
            7 | 8 if lockme_platform::session::console() == Some(l as u32) => {
                send(Command::Session(w == 7))
            }
            _ => {}
        },
        WM_DESTROY => unsafe {
            notify(NIM_DELETE);
            WTSUnRegisterSessionNotification(hwnd);
            if let Some(shell) = SHELL.get() {
                let _ = shell.tx.send(Command::Exit);
            }
            PostQuitMessage(0);
        },
        m if SHELL
            .get()
            .is_some_and(|s| m == s.taskbar_created && m != 0) =>
        {
            notify(NIM_ADD);
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    0
}

pub fn run(
    tx: SyncSender<Command>,
    start: impl FnOnce(),
    headless: bool,
    quit: bool,
) -> Result<(), String> {
    // One instance per interactive Windows session. A second launch just opens the panel.
    unsafe {
        let mutex = CreateMutexW(null_mut(), 0, w!("Local\\LockMe.Rust.Observer.09.Once"));
        if mutex.is_null() {
            return Err("无法创建本机会话锁".into());
        }
        if GetLastError() == ERROR_ALREADY_EXISTS || quit {
            let existing = FindWindowW(CLASS, null_mut());
            if !existing.is_null() && (quit || !headless) {
                PostMessageW(existing, if quit { QUIT } else { OPEN }, 0, 0);
            }
            CloseHandle(mutex);
            return Ok(());
        }
        let instance = GetModuleHandleW(null_mut());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err("托盘窗口注册失败".into());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("LockMe Rust"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null_mut(),
        );
        if hwnd.is_null() {
            return Err("托盘窗口初始化失败".into());
        }
        let icon = make_icon();
        if icon.is_null() {
            return Err("无法载入图标".into());
        }
        let info = Info {
            tip: "LockMe Rust · 正在读取设备".into(),
            paused: false,
            selected: false,
            monitoring: false,
            marking: false,
            learning: false,
            undo: false,
        };
        SHELL
            .set(Shell {
                tx,
                window: hwnd as usize,
                icon: icon as usize,
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
                info: Mutex::new(info),
            })
            .map_err(|_| "托盘已就绪")?;
        SESSION_READY.store(
            WTSRegisterSessionNotification(hwnd, 0) != 0,
            Ordering::Release,
        );
        let mut power_token = subscribe_display(hwnd);
        // At logon Explorer may still be starting.
        let mut added = notify(NIM_ADD);
        for _ in 0..10 {
            if added {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
            added = notify(NIM_ADD);
        }
        if !added {
            return Err("Windows 未接受托盘图标".into());
        }
        start();
        if !headless {
            send(Command::User("open".into()));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.hwnd == hwnd && msg.message == DISPLAY_REFRESH {
                renew_display(hwnd, &mut power_token);
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SESSION_READY.store(false, Ordering::Release);
        if let Some(token) = power_token {
            UnregisterPowerSettingNotification(token);
        }
        DestroyIcon(icon);
        CloseHandle(mutex);
        Ok(())
    }
}

#[cfg(test)]
static DISPLAY_OBSERVED: AtomicBool = AtomicBool::new(false);
#[test]
#[ignore = "Requires an interactive Windows session with a display"]
fn local_display_check() {
    let name = w!("LockMe.Test.Session.Display");
    let hwnd = unsafe {
        let instance = GetModuleHandleW(null_mut());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name,
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&class), 0);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            name,
            name,
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null_mut(),
        )
    };
    assert!(!hwnd.is_null());
    assert_ne!(unsafe { WTSRegisterSessionNotification(hwnd, 0) }, 0);
    let mut handle = None;
    for _ in 0..2 {
        DISPLAY_OBSERVED.store(false, Ordering::Release);
        renew_display(hwnd, &mut handle);
        assert!(handle.is_some());
        for _ in 0..50 {
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
            }
            if DISPLAY_OBSERVED.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(
            DISPLAY_OBSERVED.load(Ordering::Acquire),
            "display status did not arrive after subscription"
        );
    }
    unsafe {
        assert_ne!(UnregisterPowerSettingNotification(handle.unwrap()), 0);
        DestroyWindow(hwnd);
    }
}
