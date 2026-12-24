mod learning;
mod live;
mod pages;
mod protection;
use crate::{
    Panel, chart,
    controls::{Page, mode_title},
};
use gpui::{Context, Div, FontWeight, SharedString, Stateful, Window, div, prelude::*, px, rgb};

pub(super) const BLUE: u32 = 0x215dce;
pub(super) const TEAL: u32 = 0x08796b;
pub(super) const AMBER: u32 = 0xa45209;
pub(super) const MUTED: u32 = 0x526982;
const INK: u32 = 0x152b46;
const LINE: u32 = 0xdce5ef;
const LIGHT: u32 = 0xedf4ff;

struct Hint(String);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(350.))
            .px(px(11.))
            .py(px(7.))
            .rounded(px(6.))
            .bg(rgb(INK))
            .shadow_md()
            .text_color(rgb(0xffffff))
            .font_family("Microsoft YaHei UI")
            .text_size(px(13.))
            .line_height(px(19.))
            .child(self.0.clone())
    }
}

pub(super) fn row() -> Div {
    div().flex().items_center()
}

pub(super) fn label(text: impl Into<SharedString>, pts: f32, color: u32) -> Div {
    div()
        .text_size(px(pts))
        .line_height(px(pts + 6.))
        .text_color(rgb(color))
        .truncate()
        .child(text.into())
}

fn strong(text: impl Into<SharedString>, pts: f32) -> Div {
    label(text, pts, INK).font_weight(FontWeight::SEMIBOLD)
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .bg(rgb(0xffffff))
        .rounded(px(11.))
        .border_1()
        .border_color(rgb(0xe0e7f0))
        .shadow_sm()
        .p(px(15.))
}

fn icon(code: &'static str, color: u32) -> Div {
    label(code, 16., color)
        .font_family("Segoe MDL2 Assets")
        .flex_none()
}

fn status_chip(text: impl Into<SharedString>, fg: u32, bg: u32) -> Div {
    row()
        .flex_none()
        .gap(px(6.))
        .h(px(26.))
        .px(px(10.))
        .rounded(px(7.))
        .bg(rgb(bg))
        .child(div().size(px(7.)).rounded_full().bg(rgb(fg)))
        .child(label(text, 12., fg).font_weight(FontWeight::SEMIBOLD))
}

fn interactive(cx: &mut Context<Panel>, cmd: String, enabled: bool) -> Stateful<Div> {
    let base = row()
        .id(SharedString::from(cmd.clone()))
        .justify_center()
        .rounded(px(7.))
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(0xffffff))
        .text_size(px(13.))
        .text_color(rgb(INK));
    if !enabled {
        return base.opacity(0.59);
    }
    // GPUI translates Enter and Space into clicks on key-up. Dispatching
    // these manually on key-down would toggle the same option twice.
    let area = match cmd.as_str() {
        "@ask/mode:active"
        | "@ask/mode:wake"
        | "@ask/boot"
        | "@ask/boot_remove"
        | "cal_start"
        | "cal_cancel"
        | "cal_retry_near"
        | "cal_retry_away"
        | "cal_export"
        | "@ask/cal_apply"
        | "@ask/reset_learning"
        | "logs"
        | "exports"
        | "@history" => "LowerActions",
        c if c.starts_with("pace:") || c.starts_with("@ask/keep_days:") => "LowerActions",
        _ => "UpperActions",
    };
    base.focusable()
        .key_context(area)
        .tab_stop(true)
        .cursor_pointer()
        .shadow_xs()
        .hover(|s| s.bg(rgb(LIGHT)).border_color(rgb(0xabcaef)))
        .active(|s| s.opacity(0.77))
        .focus(|s| s.border_2().border_color(rgb(0x112d60)))
        .on_click(cx.listener(move |panel, _, window, cx| {
            let page = panel.page;
            panel.send(&cmd, cx);
            if page != panel.page {
                window.focus(&panel.keyboard.active_tab);
            }
        }))
}

fn button(cx: &mut Context<Panel>, cmd: &str, text: &'static str, enabled: bool) -> Stateful<Div> {
    interactive(cx, cmd.to_owned(), enabled)
        .h(px(31.))
        .px(px(11.))
        .whitespace_nowrap()
        .child(text)
}

impl Panel {
    fn header(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let s = &self.state;
        let mode = &s.options.mode;
        let (status, fg, bg) = if self.demo {
            ("演示数据", AMBER, 0xfff0de)
        } else if mode.is_empty() {
            ("等待后台", MUTED, 0xeaf0f7)
        } else if s.temporary_lock() {
            ("暂时仅锁屏", AMBER, 0xfff0de)
        } else if s.options.armed && mode == "lock" {
            ("离开锁屏", TEAL, 0xdff6f0)
        } else if s.options.armed {
            (mode_title(mode), TEAL, 0xdff6f0)
        } else if mode == "simulate" && s.protection_notice().is_none() {
            ("仅模拟", MUTED, 0xeaf0f7)
        } else {
            ("保护未就绪", AMBER, 0xfff0de)
        };
        let mut tabs = row()
            .flex_none()
            .h(px(35.))
            .gap(px(3.))
            .p(px(3.))
            .rounded(px(9.));
        for (cmd, page) in [
            ("@live", Page::Live),
            ("@protection", Page::Protection),
            ("@learning", Page::Learning),
            ("@history", Page::History),
            ("@settings", Page::Settings),
        ] {
            let active = self.request.is_none()
                && (self.page == page
                    || (page == Page::Settings && matches!(self.page, Page::Rules | Page::Help)));
            let tab = button(cx, cmd, page.name(), self.request.is_none())
                .px(px(if compact { 9. } else { 13. }))
                .h(px(29.))
                .shadow_none()
                .border_color(gpui::transparent_black())
                .bg(gpui::transparent_black())
                .text_color(rgb(MUTED))
                .when(active, |d| {
                    d.track_focus(&self.keyboard.active_tab)
                        .font_weight(FontWeight::SEMIBOLD)
                        .bg(rgb(LIGHT))
                        .text_color(rgb(BLUE))
                });
            tabs = tabs.child(tab);
        }
        row()
            .flex_none()
            .h(px(if compact { 46. } else { 59. }))
            .px(px(if compact { 11. } else { 19. }))
            .bg(rgb(0xffffff))
            .border_b_1()
            .border_color(rgb(0xcdd9e9))
            .gap(px(11.))
            .child(
                row()
                    .flex_none()
                    .size(px(32.))
                    .rounded(px(9.))
                    .bg(rgb(BLUE))
                    .justify_center()
                    .shadow_sm()
                    .child(icon("\u{e72e}", 0xffffff)),
            )
            .child(strong("LockMe", 20.).font_family("Segoe UI").flex_none())
            .child(div().w(px(if compact { 0. } else { 9. })))
            .child(tabs)
            .child(div().flex_1())
            .child(status_chip(status, fg, bg))
            .child(
                button(
                    cx,
                    "pause",
                    if s.paused {
                        "继续检测"
                    } else {
                        "暂停检测"
                    },
                    (s.selected >= 0 || s.paused) && self.request.is_none(),
                )
                .w(px(95.))
                .h(px(34.))
                .when(s.paused, |d| {
                    d.bg(rgb(BLUE))
                        .border_color(rgb(BLUE))
                        .hover(|s| s.bg(rgb(0x194fc2)))
                        .text_color(rgb(0xffffff))
                })
                .font_weight(FontWeight::SEMIBOLD),
            )
    }

    fn threshold(&self, cx: &mut Context<Self>, is_near: bool) -> Div {
        let s = &self.state;
        let (value, name, color, minus, plus) = if is_near {
            (s.near, "返回", TEAL, "near:-1", "near:+1")
        } else {
            (s.weak, "离开", AMBER, "weak:-1", "weak:+1")
        };
        let on = s.selected >= 0 && !s.options.calibrating;
        let min = if is_near {
            s.weak.saturating_add(5).max(-95)
        } else {
            -100
        };
        let max = if is_near {
            -40
        } else {
            s.near.saturating_sub(5).min(-50)
        };
        row()
            .justify_between()
            .h(px(33.))
            .child(
                row()
                    .gap(px(7.))
                    .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
                    .child(label(name, 13., INK)),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        button(cx, minus, "−", on && value > min)
                            .size(px(28.))
                            .px_0()
                            .text_size(px(17.)),
                    )
                    .child(
                        strong(value.to_string(), 15.)
                            .font_family("Segoe UI")
                            .text_center()
                            .w(px(41.)),
                    )
                    .child(
                        button(cx, plus, "+", on && value < max)
                            .size(px(28.))
                            .px_0()
                            .text_size(px(17.)),
                    ),
            )
    }
}

impl Panel {
    fn sidebar(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let s = &self.state;
        let mut list = div()
            .id("devices")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.keyboard.device_scroll)
            .gap(px(6.))
            .px(px(2.))
            .py(px(3.));
        for (index, device) in s.devices.iter().enumerate() {
            let active = s.selected == index as i32;
            let full_name = device.clone();
            let command = s.select_command(index);
            let enabled = command.is_some();
            let item = interactive(
                cx,
                command.unwrap_or_else(|| format!("@missing/{index}")),
                enabled,
            )
            .tooltip(move |_, cx| cx.new(|_| Hint(full_name.clone())).into())
            .when(enabled, |d| d.track_focus(&self.keyboard.devices[index]))
            .flex_none()
            .w_full()
            .h(px(if compact { 41. } else { 48. }))
            .gap(px(9.))
            .px(px(10.))
            .shadow_none()
            .bg(rgb(if active { LIGHT } else { 0xfafcff }))
            .border_color(rgb(if active { 0xc3d9fa } else { 0xfafcff }))
            .child(
                row()
                    .size(px(29.))
                    .rounded(px(8.))
                    .justify_center()
                    .flex_none()
                    .bg(rgb(if active { BLUE } else { 0xeaf0f8 }))
                    .child(icon("\u{e702}", if active { 0xffffff } else { MUTED })),
            )
            .child(
                label(device.clone(), 13., if active { BLUE } else { INK })
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .when(active, |d| d.child(icon("\u{e73e}", BLUE)));
            list = list.child(item);
        }
        if s.devices.is_empty() {
            list = list.child(label("暂未读取到配对设备", 13., MUTED).p(px(8.)));
        }
        div()
            .flex()
            .flex_none()
            .flex_col()
            .bg(rgb(0xf9fbfe))
            .border_r_1()
            .border_color(rgb(0xcdd9e9))
            .w(px(if compact { 201. } else { 225. }))
            .p(px(if compact { 9. } else { 15. }))
            .gap(px(if compact { 5. } else { 9. }))
            .child(
                row()
                    .justify_between()
                    .child(strong(format!("已配对  {} 台", s.devices.len()), 14.))
                    .child(
                        button(cx, "refresh", "刷新", true)
                            .h(px(27.))
                            .text_size(px(12.)),
                    ),
            )
            .child(list)
            .child(div().h(px(1.)).bg(rgb(LINE)))
            .when(s.selected >= 0, |d| {
                d.child(
                    row()
                        .justify_between()
                        .pt(px(4.))
                        .child(strong("信号阈值", 14.))
                        .child(label("dBm", 12., MUTED)),
                )
                .child(self.threshold(cx, true))
                .child(self.threshold(cx, false))
                .child(button(cx, "@rules", "判定参数与检测方式", true).text_color(rgb(BLUE)))
            })
            .child(
                button(cx, "@help", "使用帮助   F1", true)
                    .text_color(rgb(MUTED))
                    .shadow_none()
                    .bg(gpui::transparent_black())
                    .border_color(gpui::transparent_black()),
            )
    }

    fn learning(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let s = &self.state;
        let on = s.selected >= 0;
        let marking = !s.mark.is_empty();
        let info = if s.options.calibrating {
            s.options.calibration.clone()
        } else if marking {
            s.mark.clone()
        } else if !on {
            "选择设备后可开始标记".into()
        } else if !s.learning {
            "学习已暂停，启用后可标记样本".into()
        } else if s.paused {
            "检测已暂停，继续检测后可标记样本".into()
        } else if !s.monitoring {
            "等待蓝牙连接，连接后可标记样本".into()
        } else {
            s.learn_status.clone()
        };
        let markable = s.can_mark();
        let count = |name: &str, n: u64, color: u32| {
            label(
                format!("{name} {n} 次"),
                if compact { 12. } else { 13. },
                color,
            )
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .justify_between()
            .child(
                row()
                    .justify_between()
                    .child(strong("自动学习", 15.))
                    .child(
                        button(
                            cx,
                            "learning",
                            if s.learning {
                                "暂停学习"
                            } else {
                                "启用学习"
                            },
                            on && !s.options.calibrating,
                        )
                        .text_size(px(12.))
                        .h(px(26.))
                        .text_color(rgb(BLUE)),
                    ),
            )
            .child(
                row()
                    .justify_between()
                    .gap(px(4.))
                    .child(count("桌前", s.desk_count, INK))
                    .child(count("离开", s.away_count, AMBER))
                    .child(count("回来", s.near_count, TEAL)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(if marking { BLUE } else { MUTED }))
                    .line_height(px(18.))
                    .min_h(px(36.))
                    .line_clamp(2)
                    .child(info),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(button(cx, "away", "标记离开", markable).flex_1().px_0())
                    .child(
                        button(cx, "near", "标记回来", markable)
                            .flex_1()
                            .px_0()
                            .text_color(rgb(BLUE)),
                    )
                    .child(
                        button(
                            cx,
                            "undo",
                            "撤销调整",
                            on && s.can_undo && !s.options.calibrating,
                        )
                        .flex_1()
                        .px_0(),
                    ),
            )
    }

    fn events(&self, compact: bool) -> Div {
        let s = &self.state;
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .justify_between()
            .gap(px(2.));
        for (i, line) in s
            .events
            .iter()
            .take(if compact { 4 } else { 5 })
            .enumerate()
        {
            let full = line.clone();
            body = body.child(
                row()
                    .id(("event", i))
                    .tooltip(move |_, cx| cx.new(|_| Hint(full.clone())).into())
                    .gap(px(9.))
                    .child(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .flex_none()
                            .bg(rgb(if i == 0 { BLUE } else { 0xc1d0e4 })),
                    )
                    .child(label(line.clone(), 12., if i == 0 { INK } else { MUTED }).flex_1()),
            );
        }
        if s.events.is_empty() {
            body = body.child(label("暂无事件", 13., MUTED));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(if compact { 6. } else { 12. }))
            .child(
                row()
                    .justify_between()
                    .child(strong("最近事件", 15.))
                    .child(label(
                        format!("离开 {} 次    返回 {} 次", s.leaves, s.returns),
                        12.,
                        MUTED,
                    )),
            )
            .child(body)
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keyboard
            .prepare(window, cx, self.request.is_some(), self.state.devices.len());
        let viewport = window.viewport_size();
        let compact = viewport.width < px(900.) || viewport.height < px(560.);
        div()
            .flex()
            .flex_col()
            .size_full()
            .font_family("Microsoft YaHei UI")
            .text_color(rgb(INK))
            .text_size(px(13.))
            .bg(rgb(0xf0f4fa))
            .child(self.header(cx, compact))
            .child(if let Some(request) = &self.request {
                self.confirmation(cx, request)
            } else if self.page != Page::Live {
                self.page_body(cx, compact)
            } else {
                self.live(cx, compact, viewport.height < px(500.))
            })
    }
}
