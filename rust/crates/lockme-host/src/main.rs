#![windows_subsystem = "windows"]
mod automation;
mod boot_report;
mod boot_time;
mod features;
mod package;
mod panel;
mod radio;
mod setup;
mod store;
mod tray;
mod worker;

use std::{
    ptr::null_mut,
    sync::mpsc,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    System::{RemoteDesktop::*, StationsAndDesktops::*, SystemInformation::GetTickCount},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

enum Command {
    Reading {
        id: String,
        generation: u64,
        unix_ms: u64,
        dbm: i16,
    },
    RadioLost,
    Session(bool),
    Display(Option<bool>),
    Managed(Result<(), String>),
    User(String),
    Suspend,
    Resume,
    Exit,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// Use only the aggregate age of local input. No hooks or key codes.
fn active_desktop() -> bool {
    unsafe {
        let mut last = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let mut session = 0;
        if GetLastInputInfo(&mut last) == 0
            || GetTickCount().wrapping_sub(last.dwTime) > 8000
            || ProcessIdToSessionId(std::process::id(), &mut session) == 0
            || session == 0
            || session != WTSGetActiveConsoleSessionId()
            || GetSystemMetrics(SM_REMOTESESSION) != 0
            || GetSystemMetrics(SM_REMOTECONTROL) != 0
        {
            return false;
        }
        let desk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desk.is_null() {
            return false;
        }
        let mut name = [0u16; 32];
        let ok = GetUserObjectInformationW(
            desk,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of_val(&name) as u32,
            null_mut(),
        );
        CloseDesktop(desk);
        ok != 0
            && name
                .iter()
                .copied()
                .take_while(|c| *c != 0)
                .eq("Default".encode_utf16())
    }
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|cmd| cmd == "--setup") {
        std::process::exit(setup::run(&args[1..]))
    }
    let login = args.as_slice() == ["--login"];
    let headless = args.as_slice() == ["--background"]
        || login && store::root().is_ok_and(|r| store::Settings::load(&r, 14).background);
    let quit = std::env::args().any(|arg| arg == "--quit");
    let (tx, rx) = mpsc::sync_channel(128);
    let mut handle = None;
    let result = tray::run(
        tx.clone(),
        || {
            handle = Some(std::thread::spawn(move || worker::run(tx, rx)));
        },
        headless,
        quit,
    );
    if let Some(h) = handle {
        let _ = h.join();
    }
    if let Err(e) = result {
        if let Ok(root) = store::root() {
            let _ = std::fs::write(root.join("startup-error.txt"), e);
        }
        std::process::exit(1);
    }
}
