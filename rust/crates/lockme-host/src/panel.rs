//! The UI is optional. A slow renderer cannot stall detection or grow a queue.
use crate::Command;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Stdio},
    sync::mpsc::{SyncSender, sync_channel},
    thread,
    time::{Duration, Instant},
};

pub struct Panel {
    process: Child,
    frames: SyncSender<Vec<u8>>,
    locked_since: Option<Instant>,
}

impl Panel {
    pub fn start(tx: SyncSender<Command>) -> std::io::Result<Self> {
        let exe = std::env::current_exe()?.with_file_name("lockme-panel.exe");
        let mut process = std::process::Command::new(exe)
            .arg("--stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = process.stdin.take().unwrap();
        let output = process.stdout.take().unwrap();
        let (frames, rx) = sync_channel::<Vec<u8>>(1);
        thread::spawn(move || {
            while let Ok(mut bytes) = rx.recv() {
                bytes.push(b'\n');
                if input.write_all(&bytes).and_then(|_| input.flush()).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            for cmd in BufReader::new(output).lines().map_while(Result::ok) {
                if cmd.len() <= 32 && tx.send(Command::User(cmd)).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            process,
            frames,
            locked_since: (lockme_platform::session::locked() == Some(true)).then(Instant::now),
        })
    }

    pub fn send(&self, value: &serde_json::Value) {
        if let Ok(bytes) = serde_json::to_vec(value) {
            let _ = self.frames.try_send(bytes);
        }
    }

    pub fn running(&mut self) -> bool {
        matches!(self.process.try_wait(), Ok(None))
    }

    fn window(&self) -> Option<windows_sys::Win32::Foundation::HWND> {
        use windows_sys::{Win32::UI::WindowsAndMessaging::*, core::w};
        unsafe {
            let window = FindWindowW(std::ptr::null(), w!("LockMe · 蓝牙在场检测"));
            let mut pid = 0;
            (!window.is_null()
                && GetWindowThreadProcessId(window, &mut pid) != 0
                && pid == self.process.id())
            .then_some(window)
        }
    }
    pub fn session(&mut self, locked: bool) {
        self.locked_since = locked.then(Instant::now);
    }
    pub fn hidden(&mut self) -> bool {
        if let Some(since) = self.locked_since {
            // Recover even if WTS dropped the unlock notification.
            if since.elapsed() >= Duration::from_secs(3) {
                self.session(lockme_platform::session::locked() == Some(true));
            }
            if self.locked_since.is_some() {
                return true;
            }
        }
        self.window().is_some_and(|w| unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(w) != 0
        })
    }
    pub fn focus(&self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let Some(window) = self.window() else { return };
        unsafe {
            if IsIconic(window) != 0 {
                ShowWindowAsync(window, SW_RESTORE);
            }
            SetForegroundWindow(window);
        }
    }
}
