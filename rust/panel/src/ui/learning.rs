use super::{pages::*, *};

impl Panel {
    pub(super) fn training(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let o = &s.options;
        let on = s.valid_device();
        let marking = !s.mark.is_empty();
        let available = on && !o.calibrating;
        let mark = s.can_mark();
        let flag = if !on {
            "先在实时检测中选择设备"
        } else if !s.learning {
            "学习暂停，已保留当前参数"
        } else if s.paused || !s.monitoring {
            "恢复检测后可手动标记"
        } else if o.calibrating {
            "校准中，手动标记暂不可用"
        } else if marking {
            &s.mark
        } else {
            "可在离开和回来时分别标记样本"
        };
        let model = section("自动学习", "\u{e9d9}")
            .child(toggle(
                cx,
                "learning",
                "按此设备学习",
                s.learning,
                available,
            ))
            .child(toggle(
                cx,
                "auto_weak",
                "自动调整离开阈值",
                o.auto_weak,
                available && s.learning,
            ))
            .child(toggle(
                cx,
                "auto_near",
                "自动调整返回阈值",
                o.auto_near,
                available && s.learning,
            ))
            .child(paragraph(s.learn_status.clone()))
            .when(!o.learning_detail.is_empty(), |d| {
                d.child(
                    paragraph(o.learning_detail.clone())
                        .text_size(px(12.))
                        .line_height(px(18.)),
                )
            });
        let markers=section("走动标记","\u{e81c}")
            .child(row().justify_between()
                .child(label(format!("桌前 {} 次",s.desk_count),13.,INK))
                .child(label(format!("离开 {} 次",s.away_count),13.,AMBER))
                .child(label(format!("回来 {} 次",s.near_count),13.,ACCENT)))
            .child(paragraph(flag.to_string()).text_color(rgb(if marking {ACCENT}else{MUTED})))
            .child(row().gap(px(7.))
                .child(button(cx,"away","标记离开",mark).flex_1().px_0())
                .child(button(cx,"near","标记回来",mark).flex_1().px_0())
                .child(button(cx,"undo","撤销调整",available && s.can_undo).flex_1().px_0()))
            .child(paragraph("标记离开后预留 10 秒走远，再采集 40 秒。标记回来后立即采集 40 秒。撤销调整会暂停学习。").text_size(px(12.)))
            .child(divider())
            .child(row().gap(px(10.))
                .child(button(cx,"@ask/reset_learning","清空学习记录",s.can_request("reset_learning")).flex_none())
                .child(paragraph("保留当前阈值").text_size(px(12.))));
        let ready = s.can_calibrate();
        let cal_info = if !o.calibration.is_empty() {
            o.calibration.clone()
        } else if o.armed || o.mode != "simulate" {
            "校准前，请先切换到仅模拟。".to_owned()
        } else if !ready {
            "选择设备并恢复检测，等待标记结束后可开始校准。".to_owned()
        } else {
            "无需校准也能使用。每段至少 6 条有效样本，确认建议后才会应用新阈值。".to_owned()
        };
        let mut wizard = section("可选信号校准   ·   75 秒", "\u{e9d2}")
            .child(
                row().gap(px(9.)).children(
                    [
                        ("1   桌前 30 秒", "正常使用电脑"),
                        ("2   移动 15 秒", "携带设备走远"),
                        ("3   离开 30 秒", "停在希望锁屏的位置"),
                    ]
                    .map(|(title, detail)| {
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .p(px(10.))
                            .gap(px(3.))
                            .rounded(px(8.))
                            .bg(rgb(LIGHT))
                            .child(strong(title, 13.).text_color(rgb(ACCENT)))
                            .child(label(detail, 12., MUTED))
                    }),
                ),
            )
            .child(paragraph(cal_info).text_color(rgb(if o.calibrating { ACCENT } else { INK })));
        let mut actions = row().gap(px(7.)).flex_wrap();
        if o.calibrating {
            actions = actions.child(button(cx, "cal_cancel", "停止校准", true));
        } else {
            actions = actions.child(primary(
                cx,
                "cal_start",
                if o.cal_done {
                    "重新校准"
                } else {
                    "开始校准"
                },
                ready,
            ));
            if o.cal_done {
                actions = actions
                    .child(button(cx, "cal_retry_near", "补测桌前", ready))
                    .child(button(cx, "cal_retry_away", "补测离开", ready))
                    .child(button(cx, "cal_export", "导出摘要", true))
                    .child(button(cx, "exports", "打开导出目录", !self.demo))
                    .child(button(
                        cx,
                        "@ask/cal_apply",
                        "应用建议",
                        s.can_request("cal_apply"),
                    ));
            }
        }
        wizard = wizard.child(actions);
        div().child(pair(model, markers)).child(wizard)
    }
}
