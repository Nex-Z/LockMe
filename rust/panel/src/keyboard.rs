use crate::{Page, Panel};
use gpui::{Context, FocusHandle, ScrollHandle, Window};

fn navigation(key: &str) -> Option<&'static str> {
    match key {
        "," => Some("@settings"),
        "d" => Some("@devices"),
        n => {
            let i = n.parse::<usize>().ok()?.checked_sub(1)?;
            crate::ui::SECTIONS.get(i).map(|entry| entry.0)
        }
    }
}

#[test]
fn navigation_keys_only_change_views() {
    for (i, (command, _, _)) in crate::ui::SECTIONS.iter().enumerate() {
        assert_eq!(navigation(&(i + 1).to_string()), Some(*command));
    }
    assert_eq!(navigation(","), Some("@settings"));
    assert_eq!(navigation("d"), Some("@devices"));
    for invalid in ["0", "6", "@confirm", "pause", "enter"] {
        assert_eq!(navigation(invalid), None);
    }
}

pub(super) struct Keyboard {
    pub nav_focus: FocusHandle,
    pub cancel: FocusHandle,
    pub confirm: FocusHandle,
    pub devices: Vec<FocusHandle>,
    pub member_actions: Vec<[FocusHandle; 4]>,
    pub device_scroll: ScrollHandle,
}

impl Keyboard {
    pub fn new(cx: &mut Context<Panel>) -> Self {
        // The panel owns one window. A div listener alone misses the first
        // Tab, and any key after the previously focused control disappears.
        cx.observe_keystrokes(|panel, event, window, cx| {
            let key = &event.keystroke;
            let m = key.modifiers;
            if m.alt || m.platform || m.function {
                return;
            }
            if m.control {
                if !m.shift
                    && panel.request.is_none()
                    && let Some(cmd) = navigation(&key.key)
                {
                    panel.send(cmd, cx);
                    window.focus(&panel.keyboard.nav_focus);
                    cx.stop_propagation();
                }
                return;
            }
            match key.key.as_str() {
                "f1" if panel.request.is_none() => {
                    panel.send("@help", cx);
                    window.focus(&panel.keyboard.nav_focus);
                }
                "tab" => {
                    if m.shift {
                        window.focus_prev();
                    } else {
                        window.focus_next();
                    }
                    if panel.request.is_none()
                        && let Some(i) = panel
                            .keyboard
                            .devices
                            .iter()
                            .position(|h| h.is_focused(window))
                            .or_else(|| {
                                panel.keyboard.member_actions.iter().position(|actions| {
                                    actions.iter().any(|h| h.is_focused(window))
                                })
                            })
                    {
                        panel.keyboard.device_scroll.scroll_to_item(i);
                    } else if panel.request.is_none() && panel.page != Page::Live {
                        let path = window.context_stack();
                        if path.iter().any(|c| c.contains("PageScroll")) {
                            // History commands stay above the list. On smaller screens
                            // keep the corresponding group of actions in the viewport.
                            let lower = panel.page != Page::History
                                && path.iter().any(|c| c.contains("LowerActions"));
                            let mut offset = panel.scroll.offset();
                            offset.y = if lower {
                                -panel.scroll.max_offset().height
                            } else {
                                gpui::px(0.)
                            };
                            panel.scroll.set_offset(offset);
                        }
                    }
                }
                "home" | "end"
                    if panel.request.is_none()
                        && (panel.page != Page::Live || panel.state.selected < 0) =>
                {
                    let scroll = if panel.page.shows_devices(&panel.state) {
                        &panel.keyboard.device_scroll
                    } else {
                        &panel.scroll
                    };
                    let mut offset = scroll.offset();
                    offset.y = if key.key == "end" {
                        -scroll.max_offset().height
                    } else {
                        gpui::px(0.)
                    };
                    scroll.set_offset(offset);
                    cx.notify();
                }
                "pageup" | "pagedown"
                    if panel.request.is_none()
                        && (panel.page != Page::Live || panel.state.selected < 0) =>
                {
                    panel.send(if key.key == "pageup" { "@up" } else { "@down" }, cx);
                }
                "escape" => {
                    panel.send("@escape", cx);
                    window.focus(&panel.keyboard.nav_focus);
                }
                _ => return,
            }
            cx.stop_propagation();
        })
        .detach();
        Self {
            nav_focus: cx.focus_handle().tab_stop(true),
            cancel: cx.focus_handle().tab_stop(true),
            confirm: cx.focus_handle().tab_stop(true),
            devices: Vec::new(),
            member_actions: Vec::new(),
            device_scroll: ScrollHandle::new(),
        }
    }

    pub fn prepare(
        &mut self,
        window: &mut Window,
        cx: &Context<Panel>,
        prompt: bool,
        count: usize,
    ) {
        self.devices
            .resize_with(count, || cx.focus_handle().tab_stop(true));
        self.member_actions.resize_with(count, || {
            std::array::from_fn(|_| cx.focus_handle().tab_stop(true))
        });
        let in_prompt = self.cancel.is_focused(window) || self.confirm.is_focused(window);
        if prompt && !in_prompt {
            window.focus(&self.cancel);
        } else if !prompt && in_prompt {
            window.focus(&self.nav_focus);
        }
    }
}
