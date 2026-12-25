use super::*;
use gpui::{linear_color_stop as stop, linear_gradient, rgba, transparent_black};

const MAIN: [(&str, Page, &str); 5] = [
    ("@live", Page::Live, "\u{e9d9}"),
    ("@protection", Page::Protection, "\u{e72e}"),
    ("@learning", Page::Learning, "\u{e9d2}"),
    ("@rules", Page::Rules, "\u{e9e9}"),
    ("@history", Page::History, "\u{e81c}"),
];
fn mark() -> Div {
    row()
        .flex_none()
        .size(px(33.))
        .justify_center()
        .bg(linear_gradient(
            150.,
            stop(rgb(0x1bae93), 0.),
            stop(rgb(0x066156), 1.),
        ))
        .rounded(px(10.))
        .border_1()
        .border_color(rgba(0x0b58493d))
        .shadow_sm()
        .child(icon("\u{e72e}", 0xffffff).text_size(px(18.)))
}
impl Panel {
    pub(super) fn rail(
        &self,
        cx: &mut Context<Self>,
        compact: bool,
        short: bool,
        thin: bool,
    ) -> Div {
        let s = &self.state;
        let item = |cx: &mut Context<Self>, cmd: &str, page: Page, code: &'static str| {
            let here = self.page == page;
            let color = if here { 0x095f52 } else { 0x3d534f };
            interactive(cx, cmd.to_owned(), true)
                .id(SharedString::from(format!("rail-{cmd}")))
                .flex_none()
                .w_full()
                .gap(px(12.))
                .h(px(if short {
                    31.
                } else if compact {
                    35.
                } else {
                    39.
                }))
                .justify_start()
                .px(px(if thin {
                    0.
                } else if compact {
                    10.
                } else {
                    13.
                }))
                .bg(transparent_black())
                .border_color(transparent_black())
                .rounded(px(9.))
                .hover(|d| d.bg(rgb(0xe1ebe8)).border_color(transparent_black()))
                .when(thin, |d| {
                    d.justify_center()
                        .tooltip(move |_, cx| cx.new(|_| Hint(page.name().into())).into())
                })
                .when(here, |d| {
                    d.track_focus(&self.keyboard.active_tab)
                        .bg(rgb(0xd3eae3))
                        .border_color(rgb(0xcce5dd))
                })
                .child(icon(code, if here { ACCENT } else { 0x526b67 }).text_size(px(16.)))
                .when(!thin, |d| {
                    d.child(
                        label(page.name(), 13., color)
                            .when(here, |e| e.font_weight(FontWeight::SEMIBOLD)),
                    )
                    .when(page == Page::Help, |d| {
                        d.child(div().flex_1())
                            .child(label("F1", 11., MUTED).font_family("Segoe UI"))
                    })
                })
        };
        let pad = if short {
            8.
        } else if compact {
            10.
        } else {
            14.
        };
        let mut rail = div()
            .flex()
            .flex_col()
            .h_full()
            .flex_none()
            .w(px(if thin {
                65.
            } else if compact {
                176.
            } else {
                208.
            }))
            .px(px(if thin { 11. } else { pad }))
            .pb(px(pad))
            .gap(px(if compact { 1. } else { 3. }))
            .bg(linear_gradient(
                170.,
                stop(rgb(0xf2f7f5), 0.),
                stop(rgb(0xeaf1ee), 1.),
            ))
            .border_r_1()
            .border_color(rgb(0xdde7e3))
            .child(
                row()
                    .flex_none()
                    .gap(px(11.))
                    .h(px(if short {
                        47.
                    } else if compact {
                        56.
                    } else {
                        74.
                    }))
                    .when(thin, |d| d.justify_center())
                    .when(!thin, |d| d.pl(px(if compact { 8. } else { 10. })))
                    .child(mark())
                    .when(!thin, |d| {
                        d.child(
                            strong("LockMe", 21.)
                                .font_family("Segoe UI")
                                .font_weight(FontWeight::BOLD),
                        )
                    }),
            );
        for (cmd, p, glyph) in MAIN {
            rail = rail.child(item(cx, cmd, p, glyph));
        }
        let rule = || {
            div()
                .h(px(1.))
                .flex_none()
                .mx(px(6.))
                .my(px(if short { 5. } else { 12. }))
                .bg(rgb(0xd7e4df))
        };
        rail = rail.child(rule());
        if thin {
            rail = rail.child(div().flex_1());
        } else {
            let refresh = interactive(cx, "refresh".into(), true)
                .size(px(26.))
                .bg(transparent_black())
                .border_color(transparent_black())
                .tooltip(|_, cx| cx.new(|_| Hint("刷新配对设备".into())).into())
                .child(icon("\u{e72c}", MUTED).text_size(px(13.)));
            rail = rail
                .child(
                    row()
                        .pl(px(11.))
                        .pr(px(4.))
                        .flex_none()
                        .gap(px(6.))
                        .child(label("配对设备", 12., MUTED))
                        .child(
                            label(s.devices.len().to_string(), 12., MUTED).font_family("Segoe UI"),
                        )
                        .child(div().flex_1())
                        .child(refresh),
                )
                .child(self.devices(cx, compact, short))
                .child(rule());
        }
        rail.child(item(cx, "@settings", Page::Settings, "\u{e713}"))
            .child(item(cx, "@help", Page::Help, "\u{e897}"))
    }

    fn devices(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> impl IntoElement {
        let s = &self.state;
        let mut list = div()
            .id("devices")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.keyboard.device_scroll)
            .gap(px(3.))
            .py(px(2.));
        for (index, device) in s.devices.iter().enumerate() {
            let active = s.selected == index as i32;
            let full = device.clone();
            let cmd = s.select_command(index);
            let on = cmd.is_some();
            let entry = interactive(cx, cmd.unwrap_or_else(|| format!("@missing/{index}")), on)
                .tooltip(move |_, cx| cx.new(|_| Hint(full.clone())).into())
                .when(on, |d| d.track_focus(&self.keyboard.devices[index]))
                .flex_none()
                .w_full()
                .justify_start()
                .h(px(if short {
                    30.
                } else if compact {
                    34.
                } else {
                    39.
                }))
                .gap(px(9.))
                .px(px(10.))
                .rounded(px(9.))
                .bg(transparent_black())
                .border_color(transparent_black())
                .when(active, |d| {
                    d.bg(rgb(0xffffff)).border_color(rgb(0xd8e5e0)).shadow_xs()
                })
                .child(icon("\u{e702}", if active { ACCENT } else { MUTED }).text_size(px(15.)))
                .child(
                    label(device.clone(), 13., if active { INK } else { 0x48615c })
                        .flex_1()
                        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD)),
                )
                .when(active, |d| {
                    d.child(icon("\u{e73e}", ACCENT).text_size(px(12.)))
                });
            list = list.child(entry);
        }
        if s.devices.is_empty() {
            list = list.child(label("暂未发现设备", 12., MUTED).pl(px(12.)));
        }
        list
    }
    pub(super) fn heading(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let o = &s.options;
        let (text, color) = if self.demo {
            ("演示模式", AMBER)
        } else if s.paused {
            ("已暂停", AMBER)
        } else if o.mode.is_empty() {
            ("等待后台", MUTED)
        } else if s.temporary_lock() {
            ("暂时仅锁屏", AMBER)
        } else if o.armed {
            (
                if o.mode == "lock" {
                    "离开锁屏"
                } else {
                    mode_title(&o.mode)
                },
                ACCENT,
            )
        } else if o.mode == "simulate" && s.protection_notice().is_none() {
            ("仅模拟", MUTED)
        } else {
            ("保护未就绪", AMBER)
        };
        let label_text = if s.paused {
            "继续检测"
        } else {
            "暂停检测"
        };
        let pause = interactive(cx, "pause".into(), s.selected >= 0 || s.paused)
            .h(px(if short { 28. } else { 32. }))
            .flex_none()
            .gap(px(7.))
            .px(px(12.))
            .child(
                icon(
                    if s.paused { "\u{e768}" } else { "\u{e769}" },
                    if s.paused { 0xffffff } else { INK },
                )
                .text_size(px(12.)),
            )
            .child(label(
                label_text,
                12.,
                if s.paused { 0xffffff } else { INK },
            ))
            .when(s.paused, |d| {
                d.bg(rgb(ACCENT))
                    .border_color(rgb(ACCENT))
                    .hover(|s| s.bg(rgb(0x076457)))
            });
        row()
            .flex_none()
            .gap(px(if compact { 10. } else { 16. }))
            .h(px(if short {
                44.
            } else if compact {
                54.
            } else {
                68.
            }))
            .child(strong(self.page.name(), if compact { 18. } else { 21. }).flex_none())
            .when(self.page != Page::Live && s.selected >= 0, |d| {
                d.child(label(s.device.clone(), 12., MUTED).min_w_0())
            })
            .child(div().flex_1())
            .child(
                row()
                    .flex_none()
                    .gap(px(6.))
                    .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
                    .child(label(text, 12., color)),
            )
            .child(pause)
    }
}
