use super::{pages::*, *};

fn signal_metric(name: &'static str, value: Option<i16>, compact: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(if compact { 76. } else { 94. }))
        .child(label(name, 12., MUTED))
        .child(
            row()
                .gap(px(4.))
                .child(
                    strong(
                        value.map_or_else(|| "—".into(), |d| d.to_string()),
                        if compact { 20. } else { 25. },
                    )
                    .font_family("Segoe UI"),
                )
                .child(label("dBm", 11., MUTED).mt(px(6.))),
        )
}

impl Panel {
    fn readout(&self, compact: bool) -> Div {
        let s = &self.state;
        let phase = if s.paused { "已暂停" } else { &s.phase };
        let (fg, bg) = match phase {
            "在场" | "已返回" => (TEAL, 0xe1f6f0),
            "离开" | "已离开" | "可能离开" => (AMBER, 0xfff0de),
            _ => (MUTED, 0xeaf0f7),
        };
        let message = if s.status.is_empty() {
            "等待检测状态"
        } else {
            &s.status
        };
        row()
            .gap(px(if compact { 8. } else { 16. }))
            .flex_none()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(if compact { 2. } else { 5. }))
                    .flex_1()
                    .min_w_0()
                    .child(
                        row()
                            .gap(px(9.))
                            .child(
                                strong(s.device.clone(), if compact { 18. } else { 22. }).min_w_0(),
                            )
                            .child(status_chip(phase.to_owned(), fg, bg)),
                    )
                    .child(label(
                        message.to_owned(),
                        12.,
                        if !s.monitoring && !s.paused || message.contains("失败") {
                            AMBER
                        } else {
                            MUTED
                        },
                    )),
            )
            .child(div().w(px(1.)).h(px(39.)).bg(rgb(LINE)))
            .child(signal_metric("平滑信号", s.filtered, compact))
            .child(signal_metric("原始信号", s.raw, compact))
    }

    fn protection_strip(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let s = &self.state;
        let o = &s.options;
        let warning =
            !self.demo && (s.temporary_lock() || (!o.armed && s.protection_notice().is_some()));
        let color = if warning {
            AMBER
        } else if o.armed {
            TEAL
        } else {
            BLUE
        };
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
        row()
            .flex_none()
            .gap(px(8.))
            .rounded(px(7.))
            .bg(rgb(if warning {
                0xfff4e7
            } else if o.armed {
                0xe7f7f3
            } else {
                LIGHT
            }))
            .px(px(9.))
            .h(px(if compact { 32. } else { 40. }))
            .child(icon(if o.armed { "\u{e72e}" } else { "\u{e785}" }, color))
            .child(
                label(
                    text.to_owned(),
                    if compact { 12. } else { 13. },
                    if warning { AMBER } else { INK },
                )
                .flex_1(),
            )
            .child(
                button(
                    cx,
                    "@protection",
                    if o.armed {
                        "查看保护"
                    } else {
                        "设置保护"
                    },
                    true,
                )
                .id("live-protection")
                .h(px(25.))
                .px(px(8.))
                .text_size(px(12.))
                .text_color(rgb(BLUE)),
            )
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
                "在 Windows 蓝牙设置中配对手机或手表，再点左侧「刷新」。"
            } else {
                "在左侧选择一台已配对的手机或手表。"
            },
            "让手机熄屏，带着它走一圈，查看离开和返回的判断。",
            "确认检测可靠后，到「保护」中选择离开锁屏或自动解锁。",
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
                            .child(strong((i + 1).to_string(), 12.).text_color(rgb(BLUE))),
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
                            .child(icon("\u{e702}", BLUE).text_size(px(21.))),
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
                            .text_color(rgb(BLUE)),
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
        let root = div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.sidebar(cx, compact));
        if self.state.selected < 0 {
            return root.child(self.empty(cx, compact));
        }
        let gap = px(if compact { 8. } else { 14. });
        let main = card()
            .flex_1()
            .min_h_0()
            .p(px(if compact { 10. } else { 17. }))
            .gap(px(if short {
                4.
            } else if compact {
                8.
            } else {
                13.
            }))
            .child(self.readout(compact))
            .child(self.protection_strip(cx, compact))
            .child(chart::graph(&self.state, short))
            .child(self.quality());
        let activity = card()
            .flex_none()
            .flex_row()
            .gap(px(if compact { 10. } else { 20. }))
            .p(px(if compact { 10. } else { 16. }))
            .h(px(if compact { 141. } else { 177. }))
            .child(self.learning(cx, compact))
            .child(div().w(px(1.)).bg(rgb(LINE)))
            .child(self.events(compact));
        root.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(gap)
                .p(gap)
                .child(main)
                .child(activity),
        )
    }
}
