use super::{pages::*, *};
use gpui::{linear_color_stop as stop, linear_gradient, rgba};

impl Panel {
    fn banner(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let o = &s.options;
        let warning =
            !self.demo && (s.temporary_lock() || (!o.armed && s.protection_notice().is_some()));
        let text = if self.demo {
            if o.armed {
                o.protection.as_str()
            } else {
                "仅模拟，离开时不会锁定 Windows"
            }
        } else if s.temporary_lock() {
            "自动解锁暂时停用，重连后会尝试恢复"
        } else if let Some(note) = s.protection_notice() {
            note
        } else if o.mode.is_empty() {
            "等待后台提供保护状态"
        } else if s.paused {
            "检测已暂停，点击右上角继续检测"
        } else if !s.monitoring {
            "检测尚未恢复，请检查蓝牙和设备连接"
        } else if s.samples == 0 {
            "等待蓝牙广播，可先查看保护选项"
        } else {
            "仅模拟，离开时不会锁定 Windows"
        };

        let phase = if s.paused { "已暂停" } else { &s.phase };
        let (fg, bg) = match phase {
            "在场" | "已返回" => (0xadf8dc, 0x21594f),
            "已离开" | "可能离开" | "离开" => (0xffdcaa, 0x624e39),
            _ => (0xe0edeb, 0x3b5356),
        };
        let muted = s.paused || !s.monitoring;
        let (start, end) = if muted {
            (0x263e43, 0x405b5d)
        } else {
            (0x103733, 0x126456)
        };
        let color = if warning { 0xffdaa9 } else { 0xe4fff7 };
        let detail = if short {
            format!(
                "{}   ·   原始 {}",
                s.status,
                s.raw
                    .map_or_else(|| "—".to_string(), |d| format!("{d} dBm"))
            )
        } else {
            s.status.clone()
        };
        let secure = interactive(cx, "@protection".into(), true)
            .id("live-protection")
            .justify_start()
            .flex_none()
            .min_w_0()
            .gap(px(8.))
            .px(px(if short { 6. } else { 10. }))
            .h(px(if short {
                25.
            } else if compact {
                28.
            } else {
                31.
            }))
            .bg(rgba(0xe5fff510))
            .border_color(rgba(0xe5fff52e))
            .hover(|d| d.bg(rgba(0xe5fff524)).border_color(rgba(0xe5fff565)))
            .focus(|d| d.border_color(rgb(0xbaffde)))
            .tooltip({
                let msg = text.to_owned();
                move |_, cx| cx.new(|_| Hint(format!("{msg} · 查看保护与登录"))).into()
            })
            .child(icon(if o.armed { "\u{e72e}" } else { "\u{e785}" }, color).text_size(px(13.)))
            .child(label(text.to_owned(), 12., color).min_w_0())
            .child(icon("\u{e76c}", color).text_size(px(10.)));
        row()
            .flex_none()
            .w_full()
            .min_w_0()
            .rounded(px(if compact { 12. } else { 16. }))
            .h(px(if short {
                92.
            } else if compact {
                112.
            } else {
                142.
            }))
            .pl(px(if compact { 16. } else { 24. }))
            .bg(linear_gradient(
                108.,
                stop(rgb(start), 0.),
                stop(rgb(end), 1.),
            ))
            .shadow(vec![gpui::BoxShadow {
                color: rgba(0x124c3e2c).into(),
                offset: gpui::point(px(0.), px(4.)),
                blur_radius: px(12.),
                spread_radius: px(-4.),
            }])
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(if short {
                        3.
                    } else if compact {
                        6.
                    } else {
                        9.
                    }))
                    .child(
                        row()
                            .gap(px(11.))
                            .min_w_0()
                            .child(
                                strong(
                                    s.device.clone(),
                                    if short {
                                        18.
                                    } else if compact {
                                        21.
                                    } else {
                                        24.
                                    },
                                )
                                .text_color(rgb(0xf8fffc))
                                .min_w_0()
                                .id("observed-device")
                                .tooltip({
                                    let name = s.device.clone();
                                    move |_, cx| cx.new(|_| Hint(name.clone())).into()
                                }),
                            )
                            .child(status_chip(phase.to_owned(), fg, bg)),
                    )
                    .child(
                        label(
                            detail.clone(),
                            12.,
                            if s.status.contains("失败") {
                                0xffdaa9
                            } else {
                                0xbadbd3
                            },
                        )
                        .id("live-detail")
                        .tooltip(move |_, cx| cx.new(|_| Hint(detail.clone())).into()),
                    )
                    .child(
                        row()
                            .min_w_0()
                            .when(!compact, |d| d.mt(px(5.)))
                            .child(secure),
                    ),
            )
            .child(dial::meter(s, compact, short))
    }
    fn quality(&self) -> Div {
        let s = &self.state;
        let o = &s.options;
        let text = if o.quality.is_empty() {
            format!("本轮已采样 {} 次", s.samples)
        } else {
            o.quality.clone()
        };
        row()
            .flex_none()
            .gap(px(8.))
            .child(label(text, 12., MUTED).flex_1())
            .when(!s.paused && s.monitoring, |d| {
                d.child(label(
                    o.quality_hint.clone(),
                    12.,
                    if o.quality_warning { AMBER } else { MUTED },
                ))
            })
    }

    fn empty(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let s = &self.state;
        let no_devices = s.devices.is_empty();
        let heading = if s.paused {
            "检测已暂停"
        } else if no_devices {
            "先配对一台设备"
        } else {
            "选择随身携带的设备"
        };
        let steps = [
            if no_devices {
                "在 Windows 蓝牙设置中配对手机或手表，再点「配对设备」旁的刷新图标。"
            } else {
                "在左侧选择一台已配对的手机或手表。"
            },
            "让手机熄屏，带着它走一圈，查看离开和返回的判断。",
            "确认检测可靠后，到「保护与登录」中选择离开锁屏或自动解锁。",
        ];
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(if compact { 10. } else { 16. }));
        for (i, t) in steps.iter().enumerate() {
            list = list.child(
                row()
                    .gap(px(10.))
                    .child(
                        row()
                            .justify_center()
                            .size(px(23.))
                            .rounded_full()
                            .bg(rgb(LIGHT))
                            .child(strong((i + 1).to_string(), 12.).text_color(rgb(ACCENT))),
                    )
                    .child(paragraph(t.to_string()).flex_1().text_color(rgb(INK))),
            );
        }
        let sheet = card()
            .w_full()
            .max_w(px(580.))
            .gap(px(if compact { 14. } else { 21. }))
            .p(px(if compact { 20. } else { 30. }))
            .child(
                row()
                    .gap(px(11.))
                    .child(
                        row()
                            .justify_center()
                            .size(px(40.))
                            .bg(rgb(LIGHT))
                            .rounded(px(11.))
                            .child(icon("\u{e702}", ACCENT).text_size(px(21.))),
                    )
                    .child(strong(heading, 21.)),
            )
            .child(list)
            .child(divider())
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        paragraph(if no_devices && s.status == "请选择配对设备" {
                            "配对完成后，在左侧选择一台设备。".to_owned()
                        } else {
                            s.status.clone()
                        })
                        .flex_1()
                        .line_clamp(2),
                    )
                    .child(
                        button(cx, "@help", "查看帮助", true)
                            .id("empty-help")
                            .text_color(rgb(ACCENT)),
                    ),
            );
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .justify_center()
            .items_center()
            .p(px(16.))
            .child(sheet)
    }

    pub(super) fn live(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let pad = px(if short {
            10.
        } else if compact {
            14.
        } else {
            22.
        });
        let gap = px(if short {
            8.
        } else if compact {
            10.
        } else {
            15.
        });
        let root = div()
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .px(pad)
            .pb(pad)
            .child(self.heading(cx, compact, short));
        if self.state.selected < 0 {
            return root.child(self.empty(cx, compact));
        }
        let main = card()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(if compact { 12. } else { 19. }))
            .py(px(if short {
                8.
            } else if compact {
                11.
            } else {
                15.
            }))
            .gap(px(if compact { 4. } else { 8. }))
            .child(chart::graph(&self.state, short))
            .child(self.quality());
        let activity = div()
            .flex()
            .flex_none()
            .min_w_0()
            .gap(gap)
            .h(px(if short {
                105.
            } else if compact {
                134.
            } else {
                160.
            }))
            .child(self.learning(cx, compact, short))
            .child(self.events(compact, short));
        root.child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .min_h_0()
                .min_w_0()
                .gap(gap)
                .child(self.banner(cx, compact, short))
                .child(main)
                .child(activity),
        )
    }
}
