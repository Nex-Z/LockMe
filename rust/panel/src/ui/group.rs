use super::{pages::*, *};
use crate::group::{Member, POLICIES, policy};

fn note(text: impl Into<SharedString>) -> Div {
    paragraph(text).text_size(px(12.)).line_height(px(18.))
}

fn warning(text: &str) -> bool {
    [
        "损坏",
        "失败",
        "无法",
        "未能",
        "超时",
        "不可用",
        "异常",
        "中断",
        "请刷新",
        "未保存",
    ]
    .iter()
    .any(|word| text.contains(word))
}

impl Panel {
    pub(super) fn radio_heading(
        &self,
        cx: &mut Context<Self>,
        title: &'static str,
        summary: String,
    ) -> Div {
        let o = &self.state.options;
        let message = if !o.radio_notice.is_empty() {
            o.radio_notice.clone()
        } else if self.state.paused && o.connection_lock.is_some() {
            "检测已暂停，配对后请点「刷新」".into()
        } else {
            summary
        };
        let color = if warning(&message) { AMBER } else { MUTED };
        row()
            .flex_none()
            .gap(px(10.))
            .child(strong(title, 18.).flex_none())
            .child(
                label(message.clone(), 12., color)
                    .flex_1()
                    .min_w_0()
                    .id("radio-feedback")
                    .when(!message.is_empty(), |d| {
                        d.tooltip(move |_, cx| cx.new(|_| Hint(message.clone())).into())
                    }),
            )
            .child(
                button(
                    cx,
                    "refresh",
                    if o.refreshing {
                        "刷新中…"
                    } else {
                        "刷新"
                    },
                    !o.refreshing,
                )
                .flex_none()
                .tooltip(|_, cx| {
                    cx.new(|_| Hint("重新读取 Windows 已配对的设备".into()))
                        .into()
                }),
            )
            .when(o.connection_lock.is_some(), |d| {
                d.child(
                    button(cx, "pair", "配对新设备", true)
                        .flex_none()
                        .text_color(rgb(ACCENT))
                        .tooltip(|_, cx| {
                            cx.new(|_| Hint("打开 Windows 蓝牙设置以添加设备".into()))
                                .into()
                        }),
                )
            })
    }

    fn policy_picker(&self, cx: &mut Context<Self>, unlock: bool) -> Div {
        let s = &self.state;
        let o = &s.options;
        let inactive = !unlock && s.unlock_only_selected();
        let (op, selected, title, glyph) = if unlock {
            ("ul", &o.unlock_policy, "自动解锁条件", "\u{e785}")
        } else {
            ("lk", &o.lock_policy, "自动锁屏条件", "\u{e72e}")
        };
        let mut buttons = segments().w_full().flex_none();
        for p in POLICIES {
            let key = format!("{op}:{}", p.id);
            let current = selected == p.id;
            buttons = buttons.child(
                choice(
                    cx,
                    &format!("@ask/{key}"),
                    if unlock { p.unlock } else { p.lock },
                    s.can_request(&key),
                    current,
                )
                .flex_1()
                .px(px(3.))
                .when(current, |d| d.opacity(1.)),
            );
        }
        let unavailable = unlock && !s.has_unlock_member();
        let explanation = if inactive {
            "当前仅自动解锁。原锁屏条件已保留，重新开启自动锁屏后生效。"
        } else if unavailable {
            if selected == "primary" {
                "主设备未开启「允许解锁」，须手动登录。"
            } else {
                "请为至少一台设备开启「允许解锁」，否则须手动登录。"
            }
        } else {
            policy(selected).map_or("等待后台确认", |p| {
                if unlock { p.unlock_note } else { p.lock_note }
            })
        };
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .flex_none()
            .child(
                row()
                    .gap(px(8.))
                    .child(icon(glyph, ACCENT))
                    .child(strong(title, 14.)),
            )
            .child(buttons.when(inactive, |d| d.opacity(0.65)))
            .child(note(explanation).when(unavailable, |d| d.text_color(rgb(AMBER))))
    }

    fn member_line(&self, cx: &mut Context<Self>, pos: usize, member: &Member) -> Div {
        let s = &self.state;
        let index = member.index;
        let viewed = s.selected == index as i32;
        let cmd = s.select_command(index);
        let enabled = cmd.is_some();
        let current = member.available && !s.paused;
        let phase = if !member.available {
            "不可用"
        } else if s.paused {
            "已暂停"
        } else {
            &member.phase
        };
        let color = match phase {
            "在场" | "已返回" => 0x25b35d,
            "已离开" | "可能离开" | "返回确认" => AMBER,
            _ => MUTED,
        };
        let strength = s.radio_summary(index);
        let full = format!("{}  ·  {}  ·  {}", index + 1, member.name, member.reason);
        let heading = flat(
            cx,
            &cmd.unwrap_or_else(|| format!("@missing/{index}")),
            enabled,
        )
        .justify_start()
        .gap(px(7.))
        .w_full()
        .h(px(27.))
        .px(px(4.))
        .when(enabled, |d| d.track_focus(&self.keyboard.devices[pos]))
        .tooltip(move |_, cx| cx.new(|_| Hint(full.clone())).into())
        .child(strong(member.name.clone(), 14.).min_w_0())
        .when(member.anchor, |d| {
            d.child(label("初始设备", 11., MUTED).flex_none())
        })
        .child(div().flex_1())
        .child(
            label(
                if viewed {
                    "当前详情"
                } else {
                    "查看详情"
                },
                12.,
                ACCENT,
            )
            .flex_none(),
        )
        .child(icon("\u{e76c}", ACCENT).text_size(px(11.)));
        let signal_hint = member.filtered.filter(|_| current).map_or_else(
            || "连接状态和 BLE 广播分别检测，连接本身无法解锁。".to_owned(),
            |v| format!("列表显示最近的原始 BLE 信号，判定用的平滑信号为 {v} dBm。"),
        );
        let status = row()
            .gap(px(7.))
            .px(px(5.))
            .min_w_0()
            .child(div().size(px(7.)).flex_none().rounded_full().bg(rgb(color)))
            .child(label(phase.to_owned(), 12., INK).flex_none())
            .child(
                label(strength, 12., INK)
                    .flex_none()
                    .id(("device-strength", index))
                    .tooltip(move |_, cx| cx.new(|_| Hint(signal_hint.clone())).into()),
            )
            .child(
                label(member.reason.clone(), 12., MUTED)
                    .flex_1()
                    .min_w_0()
                    .id(("device-evidence", index))
                    .tooltip({
                        let reason = member.reason.clone();
                        move |_, cx| cx.new(|_| Hint(reason.clone())).into()
                    }),
            );
        let action = |cx: &mut Context<Self>, slot: usize, op: &str, caption: &'static str| {
            let key = format!("{op}:{index}");
            let enabled = s.can_request(&key);
            flat(cx, &format!("@ask/{key}"), enabled)
                .gap(px(5.))
                .h(px(25.))
                .px(px(5.))
                .when(enabled, |d| {
                    d.track_focus(&self.keyboard.member_actions[pos][slot])
                })
                .child(label(
                    caption,
                    12.,
                    if op == "remove" { MUTED } else { ACCENT },
                ))
        };
        let primary = if member.primary {
            row()
                .gap(px(4.))
                .px(px(5.))
                .child(icon("\u{e735}", ACCENT).text_size(px(13.)))
                .child(label("主设备", 12., INK))
        } else {
            row().child(action(cx, 0, "primary", "设为主设备"))
        };
        let trust = if member.unlock { "untrust" } else { "trust" };
        let actions = row()
            .gap(px(5.))
            .w_full()
            .child(primary)
            .child(
                action(cx, 1, trust, "允许解锁").child(
                    icon(
                        if member.unlock {
                            "\u{e73d}"
                        } else {
                            "\u{e739}"
                        },
                        if member.unlock { ACCENT } else { MUTED },
                    )
                    .text_size(px(14.)),
                ),
            )
            .child(div().flex_1())
            .when(
                s.options.members.len() > 1 || s.options.group_damaged,
                |d| d.child(action(cx, 2, "single", "仅检测此台")),
            )
            .when(!member.anchor, |d| d.child(action(cx, 3, "remove", "移除")));
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(8.))
            .rounded(px(9.))
            .flex_none()
            .when(viewed, |d| d.bg(rgb(LIGHT)))
            .child(heading)
            .child(status)
            .child(actions)
    }

    fn available_line(&self, cx: &mut Context<Self>, pos: usize, index: usize) -> Div {
        let s = &self.state;
        let name = s.devices[index].clone();
        let full = format!("{}  ·  {name}", index + 1);
        let add = s.can_request(&format!("add:{index}"));
        let single = s.can_request(&format!("single:{index}"));
        row()
            .gap(px(9.))
            .flex_none()
            .px(px(11.))
            .py(px(7.))
            .child(icon("\u{e702}", MUTED))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(label(name, 13., INK))
                    .child(label(s.radio_summary(index), 12., MUTED))
                    .id(("paired", index))
                    .tooltip(move |_, cx| cx.new(|_| Hint(full.clone())).into()),
            )
            .child(
                flat(cx, &format!("@ask/single:{index}"), single)
                    .h(px(26.))
                    .px(px(5.))
                    .when(single, |d| {
                        d.track_focus(&self.keyboard.member_actions[pos][2])
                    })
                    .child(label("仅检测此台", 12., MUTED)),
            )
            .child(
                button(cx, &format!("@ask/add:{index}"), "加入检测", add)
                    .when(add, |d| d.track_focus(&self.keyboard.devices[pos]))
                    .text_color(rgb(ACCENT))
                    .text_size(px(12.)),
            )
    }

    pub(super) fn group_devices(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let s = &self.state;
        let o = &s.options;
        let gap = if compact { 10. } else { 15. };
        let enabled = o.members.iter().filter(|m| m.unlock).count();
        let heading = self.radio_heading(
            cx,
            "设备与策略",
            format!(
                "已选 {} / 8 台   ·   允许解锁 {enabled} 台",
                o.members.len()
            ),
        );
        let mut list = div()
            .id("device-group")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_y_scroll()
            .min_h_0()
            .track_scroll(&self.keyboard.device_scroll);
        for (pos, member) in o.members.iter().enumerate() {
            let item = self.member_line(cx, pos, member);
            list = list.child(
                div()
                    .flex_none()
                    .when(pos > 0, |d| d.child(divider()))
                    .child(item),
            );
        }
        let mut pos = o.members.len();
        for index in 0..s.devices.len() {
            if s.member(index).is_none() {
                let item = self.available_line(cx, pos, index);
                list = list.child(div().flex_none().child(divider()).child(item));
                pos += 1;
            }
        }
        let policies = card()
            .id("group-policies")
            .min_h_0()
            .overflow_y_scroll()
            .w(px(if compact { 289. } else { 308. }))
            .flex_none()
            .p(px(if compact { 10. } else { 16. }))
            .gap(px(if compact { 6. } else { 15. }))
            .child(self.policy_picker(cx, false))
            .child(divider())
            .child(self.policy_picker(cx, true))
            .child(divider())
            .child(
                note(
                    "自动解锁需要至少一台符合条件的设备离开后再返回。留在桌上的设备无法单独触发。",
                )
                .flex_none(),
            )
            .when(!compact, |d| {
                d.child(note("仅影响桌面保护。开机登录仍由初始设备的授权决定。").flex_none())
            })
            .when(
                o.connection_lock.is_some() && !s.unlock_only_selected(),
                |d| {
                    d.child(
                        note("设备没有广播？先查看该设备详情，再到「判定参数」开启连接辅助锁屏。")
                            .flex_none(),
                    )
                },
            );
        let status = if let Some(msg) = self.notice {
            msg
        } else if o.group_issue && !o.group_status.is_empty() {
            &o.group_status
        } else if !o.feedback.is_empty() {
            &o.feedback
        } else if s.paused {
            "已暂停检测，请在工具栏继续。"
        } else {
            "选择设备详情可查看曲线，独立调整信号阈值和自动学习。"
        };
        let footer = row()
            .gap(px(10.))
            .flex_none()
            .child(note(status.to_owned()).line_clamp(2).flex_1().when(
                self.notice.is_some() || o.group_issue || warning(status),
                |d| d.text_color(rgb(AMBER)),
            ))
            .when(o.connection_lock.is_some(), |d| {
                d.child(button(cx, "@rules", "判定参数", s.valid_device()).id("device-rules"))
            })
            .child(button(cx, "@protection", "保护与登录", true).id("open-protection"))
            .child(primary(cx, "@live", "完成", s.selected >= 0).id("group-done"));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(gap))
            .px(px(if compact { 14. } else { 23. }))
            .pb(px(gap))
            .child(heading)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(gap))
                    .child(card().p(px(5.)).flex_1().min_w_0().min_h_0().child(list))
                    .child(policies),
            )
            .child(footer)
    }
}
