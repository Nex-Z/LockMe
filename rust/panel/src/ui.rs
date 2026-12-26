mod activity;
mod device;
mod group;
mod learning;
mod live;
mod pages;
mod protection;
mod toolbar;
use crate::{
    Panel, chart,
    controls::{Page, mode_title},
};
use gpui::{Animation, AnimationExt, ease_out_quint};
use gpui::{Context, Div, FontWeight, SharedString, Stateful, Window, div, prelude::*, px, rgb};
pub(crate) use toolbar::SECTIONS;

const ACCENT: u32 = 0x096cd9;
pub(super) const AMBER: u32 = 0xb15b08;
pub(super) const MUTED: u32 = 0x686871;
const INK: u32 = 0x1d1d20;
const LINE: u32 = 0xe0e0e5;
const LIGHT: u32 = 0xe8f2ff;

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
        .rounded(px(12.))
        .border_1()
        .border_color(gpui::rgba(0x28283710))
        .shadow(vec![gpui::BoxShadow {
            color: gpui::rgba(0x1515220a).into(),
            offset: gpui::point(px(0.), px(3.)),
            blur_radius: px(9.),
            spread_radius: px(-3.),
        }])
        .p(px(17.))
}

fn icon(code: &'static str, color: u32) -> Div {
    label(code, 16., color)
        .font_family("Segoe Fluent Icons")
        .font_weight(FontWeight::NORMAL)
        .flex_none()
}

fn flat(cx: &mut Context<Panel>, cmd: &str, enabled: bool) -> Stateful<Div> {
    interactive(cx, cmd.to_owned(), enabled)
        .bg(gpui::transparent_black())
        .border_color(gpui::transparent_black())
        .hover(|d| {
            d.bg(gpui::rgba(0x2424310d))
                .border_color(gpui::transparent_black())
        })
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
        | "@ask/mode:unlock"
        | "@ask/mode:unlockwake"
        | "@ask/boot"
        | "@ask/boot_remove"
        | "cal_start"
        | "cal_cancel"
        | "cal_retry_near"
        | "cal_retry_away"
        | "cal_export"
        | "@ask/cal_apply"
        | "@ask/reset_learning"
        | "@ask/link:on"
        | "@ask/link:off"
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
        .hover(|s| s.bg(rgb(0xf8f8fa)).border_color(rgb(0xcacacf)))
        .active(|s| s.opacity(0.77))
        .focus(|s| s.border_color(rgb(0x4398fd)))
        .on_click(
            cx.listener(move |panel, event: &gpui::ClickEvent, window, cx| {
                let page = panel.page;
                panel.send(&cmd, cx);
                let navigating = page != panel.page
                    || SECTIONS.iter().any(|entry| entry.0 == cmd)
                    || matches!(cmd.as_str(), "@devices" | "@help" | "@rules" | "@settings");
                if navigating {
                    if event.mouse_position().is_some() {
                        window.blur();
                    } else {
                        window.focus(&panel.keyboard.nav_focus);
                    }
                }
            }),
        )
}

fn button(cx: &mut Context<Panel>, cmd: &str, text: &'static str, enabled: bool) -> Stateful<Div> {
    interactive(cx, cmd.to_owned(), enabled)
        .h(px(27.))
        .rounded(px(6.))
        .shadow_xs()
        .px(px(11.))
        .whitespace_nowrap()
        .child(text)
}

impl Panel {
    fn threshold(&self, cx: &mut Context<Self>, is_near: bool) -> Div {
        let s = &self.state;
        let (value, name, color, minus, plus) = if is_near {
            (s.near, "返回", ACCENT, "near:-1", "near:+1")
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

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keyboard
            .prepare(window, cx, self.request.is_some(), self.state.devices.len());
        let viewport = window.viewport_size();
        let compact = viewport.width < px(800.) || viewport.height < px(568.);
        let short = viewport.height < px(510.);
        let shell = div()
            .flex()
            .size_full()
            .font_family("Microsoft YaHei UI")
            .text_color(rgb(INK))
            .text_size(px(13.))
            .bg(rgb(0xf5f5f7));
        if let Some(request) = &self.request {
            return shell
                .bg(rgb(0xeaeaee))
                .child(self.confirmation(cx, request));
        }
        let picker = self.page.shows_devices(&self.state);
        let content = match self.page {
            _ if picker => self.devices(cx, compact),
            Page::Live => self.overview(cx, compact, short),
            Page::Signal => self.signal(cx, compact, short),
            _ => self.page_body(cx, compact, short),
        };
        shell
            .flex_col()
            .items_center()
            .child(self.toolbar(cx, compact, short))
            .child(content.w_full().max_w(px(980.)).with_animation(
                ("page", self.page as usize),
                Animation::new(std::time::Duration::from_millis(150)).with_easing(ease_out_quint()),
                |page, t| page.opacity(0.62 + 0.38 * t),
            ))
    }
}
