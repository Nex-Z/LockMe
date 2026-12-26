use super::*;

pub(super) fn paragraph(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(px(13.))
        .line_height(px(20.))
        .text_color(rgb(MUTED))
        .child(text.into())
}

pub(super) fn section(title: &'static str, glyph: &'static str) -> Div {
    card().gap(px(12.)).flex_none().child(
        row()
            .gap(px(8.))
            .child(icon(glyph, ACCENT))
            .child(strong(title, 15.)),
    )
}

pub(super) fn segments() -> Div {
    row().p(px(2.)).rounded(px(7.)).bg(rgb(0xededf0))
}

pub(super) fn choice(
    cx: &mut Context<Panel>,
    cmd: &str,
    text: &'static str,
    enabled: bool,
    selected: bool,
) -> Stateful<Div> {
    flat(cx, cmd, enabled)
        .h(px(24.))
        .px(px(10.))
        .rounded(px(5.))
        .when(selected, |d| {
            d.bg(rgb(0xffffff))
                .shadow_sm()
                .hover(|d| d.bg(rgb(0xffffff)))
        })
        .child(label(text, 12., INK).when(selected, |d| d.font_weight(FontWeight::SEMIBOLD)))
}

pub(super) fn primary(
    cx: &mut Context<Panel>,
    cmd: &str,
    text: &'static str,
    enabled: bool,
) -> Stateful<Div> {
    button(cx, cmd, text, enabled)
        .text_color(rgb(0xffffff))
        .bg(rgb(ACCENT))
        .border_color(rgb(ACCENT))
        .hover(|d| d.bg(rgb(0x0561c9)))
        .font_weight(FontWeight::SEMIBOLD)
}

pub(super) fn toggle(
    cx: &mut Context<Panel>,
    cmd: &str,
    name: &'static str,
    checked: bool,
    enabled: bool,
) -> Div {
    row()
        .gap(px(9.))
        .justify_between()
        .child(label(name, 13., INK))
        .child(
            flat(cx, cmd, enabled)
                .h(px(26.))
                .px(px(3.))
                .flex_none()
                .tooltip(move |_, cx| {
                    cx.new(|_| {
                        Hint(format!(
                            "{name} · {}",
                            if checked { "已开启" } else { "已关闭" }
                        ))
                    })
                    .into()
                })
                .child(
                    row()
                        .w(px(34.))
                        .h(px(20.))
                        .px(px(2.))
                        .rounded_full()
                        .bg(rgb(if checked { 0x1682fa } else { 0xc5c5cb }))
                        .when(checked, |d| d.justify_end())
                        .child(
                            div()
                                .size(px(16.))
                                .rounded_full()
                                .bg(rgb(0xffffff))
                                .shadow_sm(),
                        ),
                ),
        )
}

pub(super) fn pair(left: Div, right: Div) -> Div {
    let column = |d: Div| {
        d.p_0()
            .shadow_none()
            .border_0()
            .flex_1()
            .min_w_0()
            .rounded(px(0.))
    };
    card()
        .flex_row()
        .flex_none()
        .gap(px(18.))
        .child(column(left))
        .child(div().w(px(1.)).bg(rgb(LINE)))
        .child(column(right))
}

pub(super) fn divider() -> Div {
    div().w_full().h(px(1.)).bg(rgb(LINE)).flex_none()
}

impl Panel {
    pub(super) fn page_body(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let gap = px(if compact { 10. } else { 13. });
        let content = match self.page {
            Page::Protection => self.protection(cx),
            Page::Learning => self.training(cx),
            Page::History => self.history_page(cx),
            Page::Settings => self.settings(cx),
            Page::Rules => self.rules(cx),
            Page::Help => self.help(cx),
            Page::Live | Page::Signal | Page::Devices => unreachable!(),
        };
        let feedback = if let Some(text) = self.notice {
            text
        } else if s.options.feedback.is_empty() {
            s.status.as_str()
        } else {
            s.options.feedback.as_str()
        };

        let pad = px(if compact { 14. } else { 22. });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.heading(cx, compact, short).px(pad))
            .child(
                div()
                    .id(self.page.name())
                    .key_context("PageScroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(pad)
                    .child(content.w_full().flex().flex_col().gap(gap).pb(gap)),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(9.))
                    .bg(rgb(0xf9f9fb))
                    .min_h(px(34.))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .px(pad)
                    .py(px(4.))
                    .child(icon("\u{e946}", ACCENT))
                    .child(
                        paragraph(feedback.to_owned())
                            .text_color(rgb(
                                if self.notice.is_some()
                                    || feedback.contains("失败")
                                    || feedback.contains("无法")
                                    || feedback.contains("仅本次")
                                    || feedback.contains("未保存")
                                    || feedback.contains("已变化")
                                {
                                    AMBER
                                } else {
                                    MUTED
                                },
                            ))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .line_clamp(2)
                            .flex_1(),
                    )
                    .when(self.scroll.max_offset().height > px(1.), |d| {
                        d.child(
                            button(cx, "@up", "上翻", true)
                                .text_size(px(12.))
                                .h(px(26.)),
                        )
                        .child(
                            button(cx, "@down", "下翻", true)
                                .text_size(px(12.))
                                .h(px(26.)),
                        )
                    }),
            )
    }

    fn settings(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let o = &s.options;
        let ready = !o.mode.is_empty();
        let mut days = segments();
        for (count, txt) in [
            (0, "关闭"),
            (7, "7 天"),
            (14, "14 天"),
            (30, "30 天"),
            (60, "60 天"),
            (90, "90 天"),
        ] {
            let picked = ready && count == o.keep_days;
            days = days.child(
                choice(cx, &format!("@ask/keep_days:{count}"), txt, ready, picked).px(px(8.)),
            );
        }
        let startup = section("启动与托盘", "\u{e770}")
            .child(toggle(
                cx,
                "@ask/startup",
                "登录 Windows 后自动运行",
                o.startup,
                ready,
            ))
            .child(divider())
            .child(toggle(
                cx,
                "@ask/background",
                "启动时仅显示托盘图标",
                o.background,
                ready,
            ))
            .child(
                paragraph("关闭窗口后会继续检测。单击托盘图标可重新打开，右键可暂停或退出。")
                    .text_size(px(12.)),
            );
        let records = section("检测记录", "\u{e81c}")
            .child(
                row()
                    .justify_between()
                    .child(label("日志保留期限", 13., INK))
                    .child(days),
            )
            .child(
                paragraph("日志可能反映日常活动。关闭日志后，学习记录和设备设置仍会保留。")
                    .text_size(px(12.)),
            )
            .child(
                row()
                    .gap(px(8.))
                    .child(button(cx, "logs", "打开日志文件夹", !self.demo))
                    .child(button(cx, "@history", "历史与导出", true)),
            );
        div().child(startup).child(records).child(
            row()
                .gap(px(10.))
                .px(px(5.))
                .child(
                    paragraph(if o.supports_unlock_only {
                        "在「保护与登录」中可选择仅自动解锁，开机登录需单独配置。"
                    } else {
                        "需要在登录前检测设备？请在「保护」中配置开机登录。"
                    })
                    .text_size(px(12.))
                    .flex_1(),
                )
                .child(button(cx, "@protection", "保护与登录", true))
                .child(button(cx, "@help", "使用帮助", true)),
        )
    }

    fn history_page(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let opts = &s.options;
        let mut lines = section("最近 30 份日志", "\u{e81c}").child(paragraph(
            "按文件统计样本及离开、返回次数。判定次数不代表 Windows 实际锁屏或解锁次数。",
        ));
        if opts.history_lines.is_empty() {
            lines = lines.child(paragraph(if opts.keep_days == 0 {
                "尚无日志。自动保存已关闭，如需保留后续记录，可在设置中选择保存期限。"
            } else {
                "还没有可显示的日志。检测一段时间后，点「刷新」查看结果。"
            }));
        } else {
            lines = lines.child(history_row(
                ["开始时间", "样本", "离开", "返回", "系统事件与备注"],
                true,
            ));
            for line in opts.history_lines.iter().take(30) {
                let item = history_columns(line).map_or_else(
                    || paragraph(line.clone()).text_color(rgb(INK)),
                    |values| history_row(values, false),
                );
                lines = lines.child(divider()).child(item);
            }
        }
        div()
            .child(
                card()
                    .flex_none()
                    .gap(px(10.))
                    .child(
                        row()
                            .gap(px(8.))
                            .flex_wrap()
                            .child(
                                strong(format!("当前设备  ·  {} 条记录", opts.export_count), 15.)
                                    .min_w(px(185.))
                                    .flex_1(),
                            )
                            .child(button(cx, "history", "刷新", true))
                            .child(button(cx, "exports", "打开导出目录", !self.demo))
                            .child(button(cx, "logs", "打开日志", !self.demo))
                            .child(primary(cx, "export", "导出 CSV", opts.export_count > 0)),
                    )
                    .when(!opts.stats.is_empty(), |d| {
                        d.child(paragraph(opts.stats.clone()))
                    })
                    .child(paragraph(
                        "导出当前设备最近 10 万条以内的记录，不含设备标识和绝对时间。导出目录中也可查看校准摘要。",
                    )),
            )
            .child(lines)
    }
}

// Keep unknown report formats and read errors intact; only split the
// four labelled values that the host currently provides for healthy rows.
fn history_columns(line: &str) -> Option<[&str; 5]> {
    let mut parts = line.splitn(5, " · ");
    Some([
        parts.next()?,
        parts.next()?.strip_prefix("样本 ")?,
        parts.next()?.strip_prefix("离开 ")?,
        parts.next()?.strip_prefix("返回 ")?,
        parts.next().unwrap_or("—"),
    ])
}

fn history_row(values: [&str; 5], heading: bool) -> Div {
    let color = if heading { MUTED } else { INK };
    row()
        .gap(px(10.))
        .px(px(9.))
        .when(heading, |d| d.bg(rgb(0xf5f5f7)).py(px(7.)).rounded(px(6.)))
        .child(label(values[0].to_owned(), 13., color).w(px(126.)))
        .child(label(values[1].to_owned(), 13., color).w(px(76.)))
        .child(label(values[2].to_owned(), 13., color).w(px(66.)))
        .child(label(values[3].to_owned(), 13., color).w(px(66.)))
        .child(paragraph(values[4].to_owned()).flex_1())
}

fn stepper(
    cx: &mut Context<Panel>,
    key: &str,
    title: &'static str,
    value: u64,
    min: u64,
    max: u64,
    can_edit: bool,
) -> Div {
    row()
        .justify_between()
        .gap(px(6.))
        .child(label(title, 13., INK))
        .child(
            row()
                .gap(px(5.))
                .child(
                    button(cx, &format!("{key}:-1"), "−", can_edit && value > min)
                        .size(px(29.))
                        .px_0()
                        .text_size(px(17.)),
                )
                .child(
                    strong(value.to_string(), 15.)
                        .font_family("Segoe UI")
                        .text_center()
                        .w(px(36.)),
                )
                .child(
                    button(cx, &format!("{key}:+1"), "+", can_edit && value < max)
                        .size(px(29.))
                        .px_0()
                        .text_size(px(17.)),
                ),
        )
}

impl Panel {
    fn rules(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let o = &s.options;
        let edit = s.valid_device() && !o.calibrating;
        let mut modes = segments();
        for (n, name) in [
            (0, "关闭"),
            (3, "每 3 秒"),
            (5, "每 5 秒"),
            (10, "每 10 秒"),
        ] {
            modes = modes.child(choice(
                cx,
                &format!("pace:{n}"),
                name,
                edit && (o.classic || n == 0),
                n == o.pace,
            ));
        }
        let status = if !o.classic {
            "此设备没有经典蓝牙端点，无法使用定时查询。".to_owned()
        } else if o.pace == 0 {
            "持续监听 BLE 广播。经典蓝牙查询可检查服务响应，无法读取实时信号强度。".to_owned()
        } else {
            format!(
                "混合检测   ·   {} {}。查询用时不能换算为距离。",
                o.probe,
                o.probe_ms.map(|ms| format!("{ms} ms")).unwrap_or_default()
            )
        };
        div().child(pair(
            section("信号阈值 · dBm","\u{e701}")
                .child(self.threshold(cx,true))
                .child(self.threshold(cx,false))
                .child(paragraph("两项至少相差 5 dB。调低返回阈值会扩大解锁范围，请留意隔墙误解锁。"))
                .child(row().gap(px(8.)).child(button(cx,"reset","恢复基线阈值",edit))
                    .child(button(cx,"@learning","可选校准",true))),
            section("判定时间与次数","\u{e823}")
                .child(stepper(cx,"leave_s","无信号延时 · 秒",o.leave_s,5,60,edit))
                .child(stepper(cx,"unlock_s","常规返回延时 · 秒",o.unlock_s,0,5,edit))
                .child(stepper(cx,"window_s","返回信号有效期 · 秒",o.window_s,6,30,edit))
                .child(stepper(cx,"hits","返回达标次数",o.hits,1,5,edit))
                .child(paragraph("默认 2 次、3 秒。仅监听 BLE 且开启返回阈值自动学习时，稳定强信号可提前确认自动解锁。"))))
            .child(section("检测方式","\u{e702}")
                .child(row().justify_between().child(label("经典蓝牙查询",13.,INK)).child(modes))
                .child(paragraph(status))
                .when_some(o.connection_lock, |d, checked| {
                    let action = if checked { "link:off" } else { "link:on" };
                    d.child(divider())
                        .child(toggle(cx, &format!("@ask/{action}"), "连接辅助锁屏", checked, s.can_request(action)))
                        .child(paragraph(if s.unlock_only_selected() {
                            "当前仅自动解锁。已保留连接辅助锁屏设置，重新开启自动锁屏后生效。仅凭重新连接无法解锁。"
                        } else {
                            "仅对当前设备生效。本轮检测一直收不到 BLE 广播时，先确认设备与电脑稳定连接，再根据持续断开判断离开。连接距离过远可能延迟锁屏，重新连接不能单独解锁。"
                        }))
                }))
    }

    fn help(&self, cx: &mut Context<Self>) -> Div {
        div().child(pair(
            section("检测与保护","\u{e72e}")
                .child(paragraph("「在场」表示手机信号达到附近条件。请在「保护与登录」页核对系统保护是否已启用，具体状态以实时说明为准。"))
                .child(paragraph("先选择手机并观察日常信号，确认熄屏后仍能收到广播。使用「保护与登录」页选择登录方式，再核对设备并确认。"))
                .child(paragraph("旧版正在执行保护时，请先在旧版主动停止。开启自动锁屏时，手动锁定后仍需自行登录。"))
                .when(self.state.options.supports_unlock_only, |d| {
                    d.child(paragraph("选「仅自动解锁」后，LockMe 不会锁屏。先让设备在场，再按 Win + L 或由 Windows 锁屏。设备离开再返回时，主动模式会尝试亮屏解锁，亮屏模式在熄屏时等你亮屏。"))
                })
                .child(row().gap(px(10.)).child(button(cx,"@protection","保护与授权",true))
                    .child(button(cx,"@rules","判定参数",true))),
            section("Windows 登录","\u{e8d7}")
                .child(paragraph("自动解锁与开机登录需要本机授权和兼容的 Windows 组件。请在「保护与登录」页核对账户状态和相关提示。"))
                .child(paragraph("本面板不接收密码或 PIN。授权在单独的本机界面中完成。如组件不可用，请继续使用 Windows 原生登录方式。"))
                .child(paragraph("手机在附近不能证明本人在电脑前。隔墙强信号、遗留手机等情况都有误解锁风险。请始终保留手动登录途径。"))
                .child(row().child(button(cx,"help","打开使用指南",!self.demo)))))
            .child(section("多设备检测","\u{e772}")
                .child(paragraph("在「设备」中点「加入检测」，可同时监测手机、手表等配对设备。点设备名称查看详情，调整它的参数。锁屏和解锁条件分别选择，主设备可随时更换。"))
                .when(self.state.options.connection_lock.is_some(), |d| {
                    d.child(paragraph("点「配对新设备」进入 Windows 蓝牙设置。设备列表分别显示与电脑的连接状态和最近收到的 BLE 广播强度。没有广播时，可在该设备的「判定参数」中开启连接辅助锁屏。仅靠蓝牙连接无法自动解锁。"))
                })
                .child(paragraph("新设备默认不参与解锁。请仅为随身携带的设备开启「允许解锁」。自动解锁需要符合条件的设备离开后再返回。开机登录仍由初始设备的授权决定。")))
            .child(section("记录与学习","\u{e9d9}")
                .child(paragraph("自动学习按设备分别积累信号样本。走动测试可分别标记离开和回来。若想快速估算两个阈值，可选用 75 秒信号校准。"))
                .child(paragraph("登录后自动运行和开机登录是两个独立选项。关闭面板可以减少界面资源占用，右键托盘图标可退出后台。")))
            .child(section("键盘操作","\u{e765}")
                .child(paragraph("Ctrl + 1 至 5 切换概览、信号、保护、学习和历史。Ctrl + D 选择设备，Ctrl + 逗号打开设置。"))
                .child(paragraph("Tab / Shift + Tab 切换焦点，Enter 或空格执行。Page Up / Page Down 翻页，Home / End 跳至开头或末尾。Esc 取消或返回，F1 打开帮助。")))
    }
}

#[test]
fn history_retains_supplementary_events_and_unrecognized_rows() {
    assert_eq!(
        history_columns("12-25 09:14 · 样本 95 · 离开 1 · 返回 1 · 系统锁/解 1/1 · 最近 700 ms"),
        Some(["12-25 09:14", "95", "1", "1", "系统锁/解 1/1 · 最近 700 ms"])
    );
    assert!(history_columns("12-25 09:10 · 文件不可读、超限或格式不符").is_none());
}
