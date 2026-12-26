#![cfg_attr(windows, windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod chart;
mod controls;
mod demo;
mod group;
mod keyboard;
mod ui;

use controls::{Page, Request};
use gpui::{
    App, AppContext, Application, Bounds, Context, ScrollHandle, Timer, TitlebarOptions,
    WindowBounds, WindowOptions, px, size,
};
use serde::Deserialize;
use std::{
    io::{self, BufRead, Write},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize, Default, PartialEq)]
struct Snapshot {
    device: String,
    devices: Vec<String>,
    selected: i32,
    phase: String,
    status: String,
    raw: Option<i16>,
    filtered: Option<i16>,
    samples: u64,
    near: i16,
    weak: i16,
    leaves: u64,
    returns: u64,
    paused: bool,
    #[serde(default = "monitoring_default")]
    monitoring: bool,
    learning: bool,
    learn_status: String,
    desk_count: u64,
    away_count: u64,
    #[serde(default)]
    near_count: u64,
    mark: String,
    can_undo: bool,
    history: Vec<(u64, i16, i16)>,
    events: Vec<String>,
    #[serde(flatten)]
    options: Options,
    #[serde(skip)]
    demo_connection_locks: Vec<bool>,
}

#[derive(Deserialize, Default, PartialEq)]
#[serde(default)]
struct Options {
    quality: String,
    quality_hint: String,
    quality_warning: bool,
    learning_detail: String,
    device_key: String,
    connections: Vec<String>,
    signals: Vec<Option<i16>>,
    radio_notice: String,
    refreshing: bool,
    // None means the host predates the connection and pairing commands.
    connection_lock: Option<bool>,
    members: Vec<group::Member>,
    lock_policy: String,
    unlock_policy: String,
    group_status: String,
    group_damaged: bool,
    group_issue: bool,
    mode: String,
    saved_mode: String,
    supports_unlock_only: bool,
    protection: String,
    can_protect: bool,
    can_unlock: bool,
    can_enroll: bool,
    can_revoke: bool,
    can_boot: bool,
    can_boot_remove: bool,
    armed: bool,
    component: String,
    boot_status: String,
    startup: bool,
    background: bool,
    keep_days: u64,
    leave_s: u64,
    window_s: u64,
    hits: u64,
    unlock_s: u64,
    pace: u64,
    classic: bool,
    probe: String,
    probe_ms: Option<u64>,
    auto_weak: bool,
    auto_near: bool,
    calibration: String,
    cal_ready: bool,
    cal_done: bool,
    calibrating: bool,
    export_count: u64,
    history_lines: Vec<String>,
    stats: String,
    feedback: String,
}

fn monitoring_default() -> bool {
    true // Legacy hosts did not send this field.
}

struct Panel {
    state: Snapshot,
    demo: bool,
    page: Page,
    back: Page,
    notice: Option<&'static str>,
    request: Option<Request>,
    scroll: ScrollHandle,
    keyboard: keyboard::Keyboard,
}

impl Snapshot {
    fn can_mark(&self) -> bool {
        self.selected >= 0
            && self.monitoring
            && self.learning
            && !self.paused
            && self.mark.is_empty()
            && !self.options.calibrating
    }

    fn waiting(message: &str) -> Self {
        Self {
            selected: -1,
            phase: "待检测".into(),
            status: message.into(),
            near: -65,
            weak: -80,
            ..Default::default()
        }
    }
}

#[derive(Default)]
struct Mailbox {
    latest: Option<Snapshot>,
    closed: bool,
    invalid: bool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn read_host() -> Arc<Mutex<Mailbox>> {
    let slot = Arc::new(Mutex::new(Mailbox::default()));
    let writer = slot.clone();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            // Keep only the latest complete snapshot even when rendering is blocked.
            let value = serde_json::from_str::<Snapshot>(line.trim_start_matches('\u{feff}'));
            let mut queue = writer.lock().unwrap();
            queue.invalid = value.is_err();
            queue.latest = value.ok();
        }
        writer.lock().unwrap().closed = true;
    });
    slot
}

impl Panel {
    fn new(cx: &mut Context<Self>, demo: bool) -> Self {
        let input = (!demo).then(read_host);
        cx.spawn(async move |this, cx| {
            let mut ticks = 0u8;
            let mut listing = false;
            loop {
                Timer::after(Duration::from_millis(250)).await;
                if let Some(input) = &input {
                    let msg = std::mem::take(&mut *input.lock().unwrap());
                    if msg.closed {
                        let _ = cx.update(|cx| cx.quit());
                        break;
                    }
                    if this
                        .update(cx, |panel, cx| {
                            let latest = msg.latest.or_else(|| {
                                msg.invalid.then(|| {
                                    Snapshot::waiting("数据格式不兼容，请检查两个组件的版本")
                                })
                            });
                            // A live chart scrolls with time. A paused or empty panel
                            // only needs repainting when the displayed values change.
                            if let Some(latest) = latest
                                && (latest != panel.state
                                    || (matches!(panel.page, Page::Live | Page::Signal)
                                        && !latest.paused
                                        && !latest.history.is_empty()))
                            {
                                if panel
                                    .request
                                    .as_ref()
                                    .is_some_and(|req| !req.still_valid(&latest))
                                {
                                    panel.request = None;
                                    panel.notice =
                                        Some("设备或设置已变化，本次确认已取消。请核对后重试。");
                                }
                                panel.state = latest;
                                cx.notify();
                            }
                            // Also follow keyboard navigation, first launch and dialogs
                            // when the host has no changed snapshot to send.
                            let visible = panel.page.shows_devices(&panel.state)
                                && panel.request.is_none()
                                && panel.state.options.connection_lock.is_some();
                            if visible != listing {
                                listing = visible;
                                panel.submit(if visible { "list:on" } else { "list:off" }, cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                } else {
                    ticks = (ticks + 1) % 4;
                    if ticks == 0
                        && this
                            .update(cx, |panel, cx| {
                                if !panel.state.paused {
                                    panel.state.demo_sample(now_ms());
                                    cx.notify();
                                }
                            })
                            .is_err()
                    {
                        break;
                    }
                }
            }
        })
        .detach();
        Self {
            state: if demo {
                Snapshot::demo()
            } else {
                Snapshot::waiting("等待后台数据")
            },
            demo,
            page: Page::Live,
            back: Page::Live,
            notice: None,
            request: None,
            scroll: ScrollHandle::new(),
            keyboard: keyboard::Keyboard::new(cx),
        }
    }

    fn submit(&mut self, command: &str, cx: &mut Context<Self>) {
        if matches!(command, "away" | "near") && !self.state.can_mark() {
            return;
        }
        if self.demo {
            self.state.demo_action(command);
            cx.notify();
            return;
        }
        let mut output = io::stdout().lock();
        if writeln!(output, "{command}")
            .and_then(|()| output.flush())
            .is_err()
        {
            cx.quit();
        }
    }
}

#[derive(Debug, PartialEq)]
enum Launch {
    Host,
    Stdio,
    Demo,
}

fn launch_mode(
    args: impl Iterator<Item = std::ffi::OsString>,
    has_host: impl FnOnce() -> bool,
) -> Launch {
    let mut explicit = false;
    for arg in args {
        explicit = true;
        if arg == "--demo" {
            return Launch::Demo;
        }
    }
    if !explicit && has_host() {
        Launch::Host
    } else {
        Launch::Stdio
    }
}

// Optional page for layout checks. Only the isolated demo uses this route.
fn demo_page(args: impl Iterator<Item = std::ffi::OsString>) -> Page {
    let mut args = args.skip_while(|s| s != "--demo").skip(1);
    match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("protection") => Page::Protection,
        Some("devices") => Page::Devices,
        Some("signal") => Page::Signal,
        Some("learning") => Page::Learning,
        Some("rules") => Page::Rules,
        Some("history") => Page::History,
        Some("settings") => Page::Settings,
        Some("help") => Page::Help,
        _ => Page::Live,
    }
}

fn main() {
    let host = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("lockme-host.exe"));
    let mode = launch_mode(std::env::args_os().skip(1), || {
        host.as_ref().is_some_and(|p| p.is_file())
    });
    // Only a direct double-click can launch the sibling host. The host starts
    // the panel with --stdio, so this cannot recurse through a managed panel.
    if mode == Launch::Host
        && let Some(host) = host
    {
        if std::process::Command::new(host).spawn().is_err() {
            std::process::exit(1)
        }
        return;
    }
    let demo = mode == Launch::Demo;
    Application::new().run(move |cx: &mut App| {
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let mut initial = size(px(864.), px(626.));
        let minimum = size(px(760.), px(420.));
        if let Some(display) = cx.primary_display() {
            let area = display.bounds().size;
            initial.width = initial.width.min(area.width - px(28.)).max(minimum.width);
            initial.height = initial
                .height
                .min(area.height - px(100.))
                .max(minimum.height);
        }
        let bounds = Bounds::centered(None, initial, cx);
        let title = if demo {
            "LockMe · 演示数据"
        } else {
            "LockMe · 蓝牙在场检测"
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            window_min_size: Some(minimum),
            ..Default::default()
        };
        cx.open_window(options, move |_, cx| {
            cx.new(|cx| {
                let mut panel = Panel::new(cx, demo);
                if demo {
                    panel.page = demo_page(std::env::args_os().skip(1));
                }
                panel
            })
        })
        .expect("Unable to create panel window");
        cx.activate(true);
    });
}

#[test]
fn preview_routes_are_isolated_from_live_controls() {
    for (input, page) in [
        ("signal", Page::Signal),
        ("devices", Page::Devices),
        ("protection", Page::Protection),
        ("settings", Page::Settings),
        ("unknown", Page::Live),
        ("mode:active", Page::Live),
    ] {
        assert_eq!(demo_page(["--demo".into(), input.into()].into_iter()), page);
        assert_eq!(
            demo_page(["--stdio".into(), input.into()].into_iter()),
            Page::Live
        );
    }
}
#[test]
fn only_a_bare_launch_with_a_sibling_host_delegates() {
    assert_eq!(launch_mode(std::iter::empty(), || true), Launch::Host);
    assert_eq!(launch_mode(std::iter::empty(), || false), Launch::Stdio);
    for (arg, mode) in [
        ("--stdio", Launch::Stdio),
        ("--demo", Launch::Demo),
        ("--unknown", Launch::Stdio),
    ] {
        assert_eq!(
            launch_mode([arg.into()].into_iter(), || panic!(
                "should not inspect host"
            )),
            mode
        );
    }
}
