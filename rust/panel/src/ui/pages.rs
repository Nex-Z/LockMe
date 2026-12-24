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
            .child(icon(glyph, BLUE))
            .child(strong(title, 15.)),
    )
}

pub(super) fn choice(
    cx: &mut Context<Panel>,
    cmd: &str,
    text: &'static str,
    enabled: bool,
    selected: bool,
) -> Stateful<Div> {
    button(cx, cmd, text, enabled).when(selected, |d| {
        d.bg(rgb(LIGHT))
            .border_color(rgb(0x9ebfee))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(BLUE))
    })
}

pub(super) fn primary(
    cx: &mut Context<Panel>,
    cmd: &str,
    text: &'static str,
    enabled: bool,
) -> Stateful<Div> {
    button(cx, cmd, text, enabled)
        .text_color(rgb(0xffffff))
        .bg(rgb(BLUE))
        .border_color(rgb(BLUE))
        .hover(|d| d.bg(rgb(0x194fc2)))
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
            choice(
                cx,
                cmd,
                if checked { "已开启" } else { "已关闭" },
                enabled,
                checked,
            )
            .h(px(28.)),
        )
}

pub(super) fn pair(left: Div, right: Div) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(14.))
        .child(left.flex_1().min_w_0())
        .child(right.flex_1().min_w_0())
}

pub(super) fn divider() -> Div {
    div().w_full().h(px(1.)).bg(rgb(0xe5ebf5)).flex_none()
}

impl Panel {
    pub(super) fn page_body(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let s = &self.state;
        let gap = px(if compact { 10. } else { 14. });
        let content = match self.page {
            Page::Protection => self.protection(cx),
            Page::Learning => self.training(cx),
            Page::History => self.history_page(cx),
            Page::Settings => self.settings(cx),
            Page::Rules => self.rules(cx),
            Page::Help => self.help(cx),
            Page::Live => unreachable!(),
        };
        let back = matches!(self.page, Page::Rules | Page::Help);
        let feedback = if s.options.feedback.is_empty() {
            &s.status
        } else {
            &s.options.feedback
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                row()
                    .gap(gap)
                    .flex_none()
                    .px(px(19.))
                    .h(px(if compact { 46. } else { 55. }))
                    .child(strong(self.page.name(), 19.))
                    .child(label(s.device.clone(), 13., MUTED).flex_1())
                    .when(
                        compact
                            || (self.page == Page::History && s.options.history_lines.len() > 4),
                        |d| {
                            d.child(
                                button(cx, "@up", "上翻", true)
                                    .h(px(28.))
                                    .text_size(px(12.)),
                            )
                            .child(
                                button(cx, "@down", "下翻", true)
                                    .h(px(28.))
                                    .text_size(px(12.)),
                            )
                        },
                    )
                    .when(!matches!(self.page, Page::Settings | Page::Help), |d| {
                        d.child(label(s.phase.clone(), 13., TEAL))
                    })
                    .child(
                        button(
                            cx,
                            if back { "@settings" } else { "@live" },
                            if back { "返回设置" } else { "返回检测" },
                            true,
                        )
                        .h(px(28.))
                        .text_size(px(12.)),
                    ),
            )
            .child(
                div()
                    .id(self.page.name())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(gap)
                    .child(content.w_full().flex().flex_col().gap(gap).pb(gap)),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(9.))
                    .bg(rgb(0xf8faff))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .px(px(18.))
                    .py(px(7.))
                    .child(icon("\u{e946}", BLUE))
                    .child(
                        paragraph(feedback.clone())
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .line_clamp(2)
                            .flex_1(),
                    ),
            )
    }

    fn settings(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let o = &s.options;
        let ready = !o.mode.is_empty();
        let mut days = row().gap(px(7.));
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
        div().child(pair(
            section("启动与托盘","\u{e770}")
                .child(toggle(cx,"@ask/startup","登录 Windows 后自动运行",o.startup,ready))
                .child(toggle(cx,"@ask/background","登录后仅在托盘运行",o.background,ready))
                .child(divider())
                .child(paragraph("关闭面板后，检测仍会继续。单击托盘图标可重新打开，右键可退出后台。")),
            section("设备与登录","\u{e8d7}")
                .child(paragraph(if o.protection.is_empty(){s.status.clone()}else{o.protection.clone()}))
                .child(row().gap(px(9.)).child(button(cx,"@rules","判定参数",true)).child(button(cx,"@protection","保护与授权",true)))
                .child(divider())
                .child(row().gap(px(9.)).child(button(cx,"@learning","学习校准",true)).child(button(cx,"@help","使用帮助",true)))))
            .child(section("检测记录","\u{e81c}")
                .child(row().justify_between().child(label("自动保存期限",13.,INK)).child(days))
                .child(paragraph("日志能反映日常活动。关闭自动保存不会关闭学习功能，设备参数和学习记录单独保留。"))
                .child(row().gap(px(8.)).child(button(cx,"logs","打开日志文件夹",!self.demo))
                    .child(button(cx,"@history","历史与导出",true))))
    }

    fn history_page(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let opts = &s.options;
        let mut lines = section("最近 30 份日志", "\u{e81c}").child(paragraph(
            "按文件统计样本及离开、返回次数。判定次数不代表 Windows 实际锁屏或解锁次数。",
        ));
        if opts.history_lines.is_empty() {
            lines = lines.child(paragraph("暂无可显示的历史记录，点击刷新重新读取。"));
        }
        for line in opts.history_lines.iter().take(30) {
            lines = lines
                .child(divider())
                .child(paragraph(line.clone()).text_color(rgb(INK)));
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
        let mut modes = row().gap(px(7.));
        for (n, name) in [
            (0, "仅 BLE"),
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
            "此设备没有经典蓝牙端点，仅支持被动监听。".to_owned()
        } else if o.pace == 0 {
            "仅监听 BLE 广播。选择查询间隔后，同时使用经典蓝牙辅助判断。".to_owned()
        } else {
            format!(
                "混合检测   ·   {} {}",
                o.probe,
                o.probe_ms.map(|ms| format!("{ms} ms")).unwrap_or_default()
            )
        };
        div().child(pair(
            section("信号阈值 · dBm","\u{e701}")
                .child(self.threshold(cx,true))
                .child(self.threshold(cx,false))
                .child(paragraph("坐在桌前就误锁时，调低离开阈值。回到桌前确认太慢时，调低返回阈值。两者至少相差 5 dB。"))
                .child(row().gap(px(8.)).child(button(cx,"reset","恢复基线阈值",edit))
                    .child(button(cx,"@learning","可选校准",true))),
            section("判定时间与次数","\u{e823}")
                .child(stepper(cx,"leave_s","无信号延时 · 秒",o.leave_s,5,60,edit))
                .child(stepper(cx,"unlock_s","返回确认延时 · 秒",o.unlock_s,0,5,edit))
                .child(stepper(cx,"window_s","返回信号有效期 · 秒",o.window_s,6,30,edit))
                .child(stepper(cx,"hits","返回达标次数",o.hits,1,5,edit))))
            .child(section("检测方式","\u{e702}")
                .child(row().justify_between().child(label("经典蓝牙查询",13.,INK)).child(modes))
                .child(paragraph(status)))
    }

    fn help(&self, cx: &mut Context<Self>) -> Div {
        div().child(pair(
            section("检测与保护","\u{e72e}")
                .child(paragraph("「在场」表示手机信号达到附近条件。请在保护页核对系统保护是否已启用，具体状态以实时说明为准。"))
                .child(paragraph("先选择手机并观察日常信号，确认熄屏后仍能收到广播。使用「保护」页选择登录方式，再核对设备并确认。"))
                .child(paragraph("旧版正在执行保护时，请先在旧版主动停止。手动锁屏后，使用 Windows 登录选项返回桌面。"))
                .child(row().gap(px(10.)).child(button(cx,"@protection","保护与授权",true))
                    .child(button(cx,"@rules","判定参数",true))),
            section("Windows 登录","\u{e8d7}")
                .child(paragraph("自动解锁与开机登录需要本机授权和兼容的 Windows 组件。请在保护页核对账户状态和相关提示。"))
                .child(paragraph("本面板不接收密码或 PIN。授权在单独的本机界面中完成。如组件不可用，请继续使用 Windows 原生登录方式。"))
                .child(paragraph("手机在附近不能证明本人在电脑前。隔墙强信号、遗留手机等情况都有误解锁风险。请始终保留手动登录途径。"))
                .child(row().child(button(cx,"help","打开使用指南",!self.demo)))))
            .child(section("记录与学习","\u{e9d9}")
                .child(paragraph("自动学习按设备分别积累信号样本。走动测试可分别标记离开和回来。若想快速估算两个阈值，可选用 75 秒信号校准。"))
                .child(paragraph("登录后自动运行和开机登录是两个独立选项。关闭面板可以减少界面资源占用，右键托盘图标可退出后台。")))
    }
}
