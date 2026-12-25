use super::*;

impl Panel {
    pub(super) fn signal(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let o = &s.options;
        let fmt = |dbm: Option<i16>| {
            if s.monitoring && !s.paused {
                dbm.map(|n| n.to_string()).unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            }
        };
        let gap = if short {
            8.
        } else if compact {
            11.
        } else {
            14.
        };
        let (phase, _, dot) = self.summary_line();
        let readout = row()
            .gap(px(8.))
            .flex_none()
            .child(div().size(px(8.)).rounded_full().bg(rgb(dot)))
            .child(label(phase.to_owned(), 13., INK))
            .child(label(s.status.clone(), 12., MUTED).flex_1())
            .child(label(
                format!("平滑 {} dBm      原始 {} dBm", fmt(s.filtered), fmt(s.raw)),
                13.,
                INK,
            ));
        let stats = row()
            .gap(px(9.))
            .flex_none()
            .child(
                label(
                    if o.quality.is_empty() {
                        format!("本轮已采样 {} 次", s.samples)
                    } else {
                        o.quality.clone()
                    },
                    12.,
                    MUTED,
                )
                .flex_1(),
            )
            .when(!s.paused && s.monitoring, |d| {
                d.child(label(
                    o.quality_hint.clone(),
                    12.,
                    if o.quality_warning { AMBER } else { MUTED },
                ))
            });
        let graph = card()
            .flex_1()
            .min_h_0()
            .p(px(gap))
            .gap(px(gap / 2.))
            .child(chart::graph(s, short))
            .child(stats);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(if compact { 16. } else { 26. }))
            .pb(px(gap))
            .child(self.heading(cx, compact, short))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(gap))
                    .child(readout)
                    .child(graph)
                    .child(self.events(compact, short)),
            )
    }

    pub(super) fn events(&self, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let limit = if compact { 3 } else { 4 };
        let mut body = div()
            .flex()
            .flex_col()
            .flex_none()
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
                            .bg(rgb(if i == 0 { ACCENT } else { 0xccccd3 })),
                    )
                    .child(
                        label(
                            what.trim().to_owned(),
                            12.,
                            if i == 0 { INK } else { MUTED },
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
            .flex_none()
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
