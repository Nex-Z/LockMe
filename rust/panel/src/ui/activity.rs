use super::*;

impl Panel {
    pub(super) fn learning(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let on = s.selected >= 0 && !s.options.calibrating;
        let mark = s.can_mark();
        let info = if s.options.calibrating {
            &s.options.calibration
        } else if !s.mark.is_empty() {
            &s.mark
        } else if !s.learning {
            "学习已暂停，当前参数保持不变"
        } else if s.paused {
            "继续检测后可标记样本"
        } else if !s.monitoring {
            "设备恢复连接后可标记样本"
        } else {
            &s.learn_status
        };
        let toggle = button(
            cx,
            "learning",
            if s.learning {
                "暂停学习"
            } else {
                "启用学习"
            },
            on,
        )
        .h(px(24.))
        .px(px(5.))
        .text_size(px(12.))
        .text_color(rgb(ACCENT))
        .border_color(gpui::transparent_black());
        let action = |cx: &mut Context<Panel>, cmd: &str, text: &'static str, enabled: bool| {
            button(cx, cmd, text, enabled)
                .px_0()
                .flex_1()
                .h(px(if compact { 26. } else { 31. }))
                .text_size(px(12.))
        };
        let count = |title: &'static str, n: u64| {
            row().gap(px(6.)).child(label(title, 12., MUTED)).child(
                strong(n.to_string(), if compact { 14. } else { 17. }).font_family("Segoe UI"),
            )
        };
        card()
            .flex_1()
            .min_w_0()
            .justify_between()
            .p(px(if short {
                9.
            } else if compact {
                12.
            } else {
                17.
            }))
            .child(
                row()
                    .justify_between()
                    .child(strong("自动学习", if compact { 14. } else { 15. }))
                    .child(toggle),
            )
            .when(!short, |d| {
                d.child(
                    row()
                        .justify_between()
                        .pr(px(7.))
                        .child(count("桌前", s.desk_count))
                        .child(div().w(px(1.)).h(px(14.)).bg(rgb(LINE)))
                        .child(count("离开", s.away_count))
                        .child(div().w(px(1.)).h(px(14.)).bg(rgb(LINE)))
                        .child(count("返回", s.near_count)),
                )
            })
            .child(
                label(
                    info.to_owned(),
                    12.,
                    if !s.mark.is_empty() { ACCENT } else { MUTED },
                )
                .id("learning-tip")
                .tooltip({
                    let full = info.to_owned();
                    move |_, cx| cx.new(|_| Hint(full.clone())).into()
                }),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(action(cx, "away", "标记离开", mark))
                    .child(action(cx, "near", "标记回来", mark))
                    .child(action(cx, "undo", "撤销调整", on && s.can_undo)),
            )
    }
    pub(super) fn events(&self, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let limit = if compact { 3 } else { 4 };
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .justify_start()
            .gap(px(if short {
                2.
            } else if compact {
                6.
            } else {
                7.
            }));
        for (i, line) in s.events.iter().take(limit).enumerate() {
            let full = line.clone();
            let (clock, what) = line.split_once("  ").unwrap_or(("", line));
            body = body.child(
                row()
                    .id(("event", i))
                    .gap(px(9.))
                    .flex_none()
                    .min_w_0()
                    .tooltip(move |_, cx| cx.new(|_| Hint(full.clone())).into())
                    .child(
                        div()
                            .size(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(if i == 0 { 0x11957c } else { 0xcbdad6 })),
                    )
                    .child(
                        label(
                            what.trim().to_owned(),
                            12.,
                            if i == 0 { INK } else { 0x506863 },
                        )
                        .flex_1(),
                    )
                    .child(
                        label(clock.to_owned(), 11., MUTED)
                            .font_family("Consolas")
                            .flex_none(),
                    ),
            );
        }
        if s.events.is_empty() {
            body = body.child(label("等待第一条事件", 12., MUTED));
        }
        card()
            .flex_1()
            .min_w_0()
            .p(px(if short {
                9.
            } else if compact {
                12.
            } else {
                17.
            }))
            .gap(px(if short {
                4.
            } else if compact {
                10.
            } else {
                12.
            }))
            .child(
                row()
                    .justify_between()
                    .child(strong("最近事件", if compact { 14. } else { 15. }))
                    .child(label(
                        format!("离开 {} 次   ·   返回 {} 次", s.leaves, s.returns),
                        12.,
                        MUTED,
                    )),
            )
            .child(body)
    }
}
