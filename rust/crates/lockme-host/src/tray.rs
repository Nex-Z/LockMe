//! The hidden window only handles shell messages. No BLE, disk or panel work runs here.
use crate::Command;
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
        let _ = shell.tx.try_send(command);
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
        ("LockMe Rust · 打开模拟面板", "open", true),
        (
            if paused {
                "继续检测"
            } else {
                "暂停检测"
            },
            "pause",
            true,
        ),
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
        ("打开对照日志", "logs", true),
        ("刷新已配对设备", "refresh", true),
        ("退出 Rust 对照版", "exit", true),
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
                4 => send(Command::Suspend),
                6 | 7 | 18 => send(Command::Resume),
                _ => {}
            }
            return 1;
        }
        WM_WTSSESSION_CHANGE => match w {
            2 | 3 | 4 | 6 => send(Command::Suspend),
            1 | 5 | 8 => send(Command::Resume),
            _ => {}
        },
        WM_DESTROY => unsafe {
            notify(NIM_DELETE);
            WTSUnRegisterSessionNotification(hwnd);
            send(Command::Exit);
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
            w!("LockMe Rust 对照版"),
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
        WTSRegisterSessionNotification(hwnd, 0);
        if !notify(NIM_ADD) {
            return Err("Windows 未接受托盘图标".into());
        }
        start();
        if !headless {
            send(Command::User("open".into()));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        DestroyIcon(icon);
        CloseHandle(mutex);
        Ok(())
    }
}
