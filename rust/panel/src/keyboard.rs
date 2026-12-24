use crate::{Page, Panel};
use gpui::{Context, FocusHandle, ScrollHandle, Window};

pub(super) struct Keyboard {
    pub active_tab: FocusHandle,
    pub cancel: FocusHandle,
    pub confirm: FocusHandle,
    pub devices: Vec<FocusHandle>,
    pub device_scroll: ScrollHandle,
}

impl Keyboard {
    pub fn new(cx: &mut Context<Panel>) -> Self {
        // The panel owns one window. A div listener alone misses the first
        // Tab, and any key after the previously focused control disappears.
        cx.observe_keystrokes(|panel, event, window, cx| {
            let key = &event.keystroke;
            let m = key.modifiers;
            if m.alt || m.platform || m.control || m.function {
                return;
            }
            match key.key.as_str() {
                "f1" if panel.request.is_none() => {
                    panel.send("@help", cx);
                    window.focus(&panel.keyboard.active_tab);
                }
                "tab" => {
                    if m.shift {
                        window.focus_prev();
                    } else {
                        window.focus_next();
                    }
                    if panel.page == Page::Live
                        && panel.request.is_none()
                        && let Some(i) = panel
                            .keyboard
                            .devices
                            .iter()
                            .position(|h| h.is_focused(window))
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
                "home" | "end" if panel.request.is_none() && panel.page != Page::Live => {
                    let mut offset = panel.scroll.offset();
                    offset.y = if key.key == "end" {
                        -panel.scroll.max_offset().height
                    } else {
                        gpui::px(0.)
                    };
                    panel.scroll.set_offset(offset);
                    cx.notify();
                }
                "pageup" | "pagedown" if panel.request.is_none() && panel.page != Page::Live => {
                    panel.send(if key.key == "pageup" { "@up" } else { "@down" }, cx);
                }
                "escape" => {
                    panel.send("@escape", cx);
                    window.focus(&panel.keyboard.active_tab);
                }
                _ => return,
            }
            cx.stop_propagation();
        })
        .detach();
        Self {
            active_tab: cx.focus_handle().tab_stop(true),
            cancel: cx.focus_handle().tab_stop(true),
            confirm: cx.focus_handle().tab_stop(true),
            devices: Vec::new(),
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
        let in_prompt = self.cancel.is_focused(window) || self.confirm.is_focused(window);
        if prompt && !in_prompt {
            window.focus(&self.cancel);
        } else if !prompt && in_prompt {
            window.focus(&self.active_tab);
        }
    }
}
