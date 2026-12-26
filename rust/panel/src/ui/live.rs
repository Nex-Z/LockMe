use super::*;
use gpui::{linear_color_stop as stop, linear_gradient};

impl Panel {
    /// Report the effective desktop state. A saved preference alone cannot indicate readiness.
    pub(super) fn mode_status(&self) -> (&'static str, u32) {
        let s = &self.state;
        let o = &s.options;
        if s.paused {
            ("已暂停", AMBER)
        } else if o.mode.is_empty() {
            ("等待后台", MUTED)
        } else if s.temporary_lock() {
            ("暂时仅锁屏", AMBER)
        } else if s.unlock_only_unavailable() {
            ("解锁未就绪", AMBER)
        } else if o.armed {
            (
                if o.mode == "lock" {
                    "离开锁屏"
                } else {
                    mode_title(&o.mode)
                },
                INK,
            )
        } else if o.mode == "simulate"
            && !s.offline_downgrade()
            && (self.demo || s.protection_notice().is_none())
        {
            ("仅模拟", MUTED)
        } else {
            ("保护未就绪", AMBER)
        }
    }

    pub(super) fn summary_line(&self) -> (&str, &str, u32) {
        let s = &self.state;
        let o = &s.options;
        if s.paused {
            let info = if s.status == "已暂停检测" || self.demo {
                ""
            } else {
                s.status.as_str()
            };
            return ("检测已暂停", info, AMBER);
        }
        if !s.monitoring {
            return ("未在检测", &s.status, AMBER);
        }
        let extra = if s.status.contains("失败") || s.status.contains("无法") {
            &s.status
        } else if o.quality_warning || (!o.quality_hint.is_empty() && s.phase == "在场") {
            o.quality_hint.as_str()
        } else if self.demo {
            "演示数据"
        } else {
            &s.status
        };
        let color = if o.quality_warning {
            AMBER
        } else {
            match s.phase.as_str() {
                "在场" | "已返回" => 0x26b35a,
                "可能离开" | "已离开" | "返回确认" => AMBER,
                _ => MUTED,
            }
        };
        (&s.phase, extra, color)
    }

    pub(super) fn overview(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let o = &s.options;
        let (mode, color) = self.mode_status();
        let (phase, extra, dot) = self.summary_line();
        let action = if s.paused {
            "继续检测后将重新确认在场"
        } else if self.demo && !o.armed {
            "演示数据，不会锁定 Windows"
        } else if s.temporary_lock() {
            &o.protection
        } else if let Some(reason) = s.protection_notice() {
            reason
        } else if !s.monitoring {
            "检查蓝牙和设备连接"
        } else if o.mode.is_empty() {
            "正在获取保护状态"
        } else {
            "离开时不会锁定 Windows"
        };
        let samples = s
            .desk_count
            .saturating_add(s.away_count)
            .saturating_add(s.near_count);
        let learning = if o.calibrating {
            o.calibration.clone()
        } else if !s.mark.is_empty() {
            s.mark.clone()
        } else if !s.learning {
            "已暂停".into()
        } else if s.paused || !s.monitoring {
            "等待恢复检测".into()
        } else if samples == 0 {
            "等待采样".into()
        } else {
            format!("已记录 {samples} 个样本")
        };
        let strength = if s.paused || !s.monitoring {
            None
        } else {
            s.filtered
        };
        let signal = strength.map_or_else(|| "—".to_string(), |v| format!("{v} dBm"));
        let name = s.device.clone();
        let h = if short {
            104.
        } else if compact {
            154.
        } else {
            210.
        };
        let header = div()
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .flex_none()
            .child(device::illustration(s, h))
            .child(
                strong(name.clone(), if short { 19. } else { 24. })
                    .line_height(px(if short { 26. } else { 35. }))
                    .max_w(px(480.))
                    .id("device-name")
                    .tooltip(move |_, cx| cx.new(|_| Hint(name.clone())).into()),
            )
            .child(
                row()
                    .id("presence")
                    .gap(px(7.))
                    .mt(px(if short { 0. } else { 3. }))
                    .max_w(px(550.))
                    .tooltip({
                        let full = s.status.clone();
                        move |_, cx| cx.new(|_| Hint(full.clone())).into()
                    })
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(rgb(dot)))
                    .child(label(phase.to_owned(), 13., INK).flex_none())
                    .when(!extra.is_empty() && extra != phase, |d| {
                        d.child(label("·", 13., MUTED)).child(label(
                            extra.to_owned(),
                            13.,
                            if o.quality_warning || !s.monitoring {
                                AMBER
                            } else {
                                MUTED
                            },
                        ))
                    }),
            );
        let arrow = || icon("\u{e76c}", 0xa0a0a8).text_size(px(11.));
        let link = |cx: &mut Context<Self>,
                    cmd: &'static str,
                    title: &'static str,
                    glyph: &'static str,
                    colors: (u32, u32)| {
            let size = if short { 22. } else { 26. };
            flat(cx, cmd, true)
                .id(SharedString::from(format!("summary-{cmd}")))
                .w_full()
                .flex_none()
                .justify_start()
                .gap(px(11.))
                .px(px(13.))
                .rounded(px(9.))
                .h(px(if short {
                    40.
                } else if compact {
                    46.
                } else {
                    52.
                }))
                .child(
                    row()
                        .flex_none()
                        .justify_center()
                        .size(px(size))
                        .rounded(px(6.))
                        .bg(linear_gradient(
                            180.,
                            stop(rgb(colors.0), 0.),
                            stop(rgb(colors.1), 1.),
                        ))
                        .child(icon(glyph, 0xffffff).text_size(px(if short { 14. } else { 16. }))),
                )
                .child(label(title, 13., INK).flex_none())
        };
        let separator = || div().h(px(1.)).ml(px(51.)).mr(px(16.)).bg(rgb(0xe8e8ed));
        let list = card()
            .w_full()
            .p(px(2.))
            .flex_none()
            .rounded(px(13.))
            .child(
                link(
                    cx,
                    "@protection",
                    "锁屏与解锁",
                    "\u{e72e}",
                    (0x5ba9ff, 0x0676ef),
                )
                .child(div().flex_1())
                .when(s.has_group() && o.members.len() > 1, |d| {
                    let lock = crate::group::policy(&o.lock_policy).map_or("", |p| p.lock);
                    let unlock = if s.has_unlock_member() {
                        crate::group::policy(&o.unlock_policy).map_or("", |p| p.unlock)
                    } else {
                        "仅手动登录"
                    };
                    let summary = if s.unlock_only_selected() {
                        unlock.to_owned()
                    } else if o.mode == "lock" {
                        lock.to_owned()
                    } else {
                        format!("{lock} / {unlock}")
                    };
                    d.child(label(summary, 12., MUTED).min_w_0())
                })
                .child(label(mode, 13., color))
                .child(arrow()),
            )
            .child(separator())
            .child(
                link(cx, "@signal", "蓝牙信号", "\u{e9d9}", (0x52d583, 0x22b861))
                    .child(div().flex_1())
                    .child(chart::sparkline(s))
                    .child(
                        label(signal, 14., MUTED)
                            .font_family("Segoe UI")
                            .w(px(66.))
                            .text_right(),
                    )
                    .child(arrow()),
            )
            .child(separator())
            .child(
                link(
                    cx,
                    "@learning",
                    "自动学习",
                    "\u{e9d2}",
                    (0xa48df9, 0x7761dd),
                )
                .child(div().flex_1())
                .child(label(learning, 13., MUTED).min_w_0())
                .child(arrow()),
            );
        let feedback = &o.feedback;
        let problem = feedback.contains("失败")
            || feedback.contains("无法")
            || feedback.contains("仅本次")
            || feedback.contains("已变化")
            || feedback.contains("损坏");
        let important =
            problem || color == AMBER || action.contains("失败") || action.contains("无法");
        let note = if problem { feedback.as_str() } else { action };
        let footer = row()
            .flex_none()
            .justify_center()
            .w_full()
            .gap(px(6.))
            .px(px(5.))
            .child(
                icon(
                    if important { "\u{e7ba}" } else { "\u{e946}" },
                    if important { AMBER } else { MUTED },
                )
                .text_size(px(13.)),
            )
            .child(
                pages::paragraph(note.to_owned())
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(if important { AMBER } else { MUTED }))
                    .line_clamp(2),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .pb(px(if short {
                2.
            } else if compact {
                10.
            } else {
                20.
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .w_full()
                    .max_w(px(520.))
                    .child(header)
                    .child(div().h(px(if short {
                        10.
                    } else if compact {
                        18.
                    } else {
                        26.
                    })))
                    .child(list)
                    .child(div().h(px(if short { 7. } else { 14. })))
                    .child(footer),
            )
    }
}

impl Panel {
    pub(super) fn devices(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let s = &self.state;
        let o = &s.options;
        if s.has_group() {
            return self.group_devices(cx, compact);
        }
        let mut list = div()
            .id("devices")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.keyboard.device_scroll)
            .gap(px(2.));
        for (index, name) in s.devices.iter().enumerate() {
            let active = s.selected == index as i32;
            let full = name.clone();
            let cmd = s.select_command(index);
            let enabled = cmd.is_some();
            list = list.child(
                flat(
                    cx,
                    &cmd.unwrap_or_else(|| format!("@missing/{index}")),
                    enabled,
                )
                .tooltip(move |_, cx| cx.new(|_| Hint(full.clone())).into())
                .when(enabled, |d| d.track_focus(&self.keyboard.devices[index]))
                .flex_none()
                .w_full()
                .justify_start()
                .h(px(41.))
                .gap(px(12.))
                .px(px(11.))
                .when(active, |d| d.bg(rgb(LIGHT)))
                .child(icon("\u{e702}", if active { ACCENT } else { MUTED }))
                .child(
                    label(name.clone(), 13., INK)
                        .flex_1()
                        .min_w_0()
                        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD)),
                )
                .child(label(s.radio_summary(index), 12., MUTED).flex_none())
                .when(active, |d| d.child(icon("\u{e73e}", ACCENT))),
            );
        }
        if s.devices.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(9.))
                    .child(
                        icon("\u{e702}", ACCENT)
                            .text_size(px(28.))
                            .line_height(px(35.)),
                    )
                    .child(strong(
                        if o.mode.is_empty() {
                            s.status.clone()
                        } else if o.refreshing {
                            "正在读取配对设备…".to_owned()
                        } else {
                            "暂无配对设备".to_owned()
                        },
                        15.,
                    ))
                    .child(label(
                        if o.connection_lock.is_some() {
                            "点「配对新设备」打开 Windows 蓝牙设置，配对后返回这里。"
                        } else {
                            "先在 Windows 蓝牙设置里配对手机或手表，再点刷新。"
                        },
                        13.,
                        MUTED,
                    )),
            );
        }
        let hint = if let Some(msg) = self.notice {
            msg
        } else if s.paused {
            "检测已暂停，请在工具栏继续检测。"
        } else if s.selected < 0 && s.status != "请选择配对设备" {
            &s.status
        } else if s.selected < 0 {
            "选择随身携带的设备。先用模拟模式测试离开和返回。"
        } else if !o.members.is_empty() {
            "设备列表不完整，请刷新后重新核对。"
        } else if o.connection_lock.is_some() {
            "连接状态与广播信号独立显示。可在「判定参数」内开启连接辅助锁屏。"
        } else {
            "此版本的后台支持单设备检测。切换时将载入该设备的保护设置。"
        };
        let feedback = if o.feedback.is_empty() {
            s.protection_notice().unwrap_or(&s.status)
        } else {
            &o.feedback
        };
        let gap = if compact { 10. } else { 16. };
        let head = self.radio_heading(cx, "配对设备", String::new());
        let sheet = div()
            .flex()
            .flex_col()
            .w_full()
            .flex_1()
            .min_h_0()
            .max_h(px(160. + 43. * (s.devices.len().clamp(3, 7) as f32)))
            .max_w(px(630.))
            .gap(px(gap))
            .child(head)
            .child(pages::paragraph(hint.to_owned()))
            .child(card().flex_1().min_h_0().p(px(5.)).child(list))
            .child(
                row()
                    .gap(px(12.))
                    .flex_none()
                    .child(
                        pages::paragraph(feedback.to_owned())
                            .text_size(px(12.))
                            .line_clamp(2)
                            .flex_1(),
                    )
                    .child(button(cx, "@protection", "保护与登录", true))
                    .when(s.selected >= 0, |d| {
                        d.child(pages::primary(cx, "@live", "完成", true))
                    }),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .py(px(gap * 2.))
            .child(sheet)
    }
}
