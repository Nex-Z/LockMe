use super::{pages::*, *};
use crate::controls::{MODES, Request, unlock_only};
use crate::group::Edit;

impl Panel {
    pub(super) fn protection(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let o = &s.options;
        let preferred = s.preferred_mode();
        let mode = mode_title(preferred);
        let wake = matches!(preferred, "wake" | "unlockwake")
            || (s.temporary_lock() && o.saved_mode == "wake");
        let mut options = section("离开与返回", "\u{e72e}").gap(px(8.));
        // Each automatic row provides both choices directly, so a user can
        // enable unlock alone without ever turning on departure locking.
        for (first, second, name) in [
            ("simulate", None, "仅模拟"),
            ("lock", None, "离开锁屏 · 手动登录"),
            ("active", Some("wake"), "自动锁屏和解锁"),
            ("unlock", Some("unlockwake"), "仅自动解锁"),
        ] {
            if first == "unlock" && !o.supports_unlock_only {
                continue;
            }
            let id = if wake { second.unwrap_or(first) } else { first };
            let action = format!("mode:{id}");
            let selected = id == preferred;
            let detail = match (first, selected) {
                ("active", false) => "离开后自动锁屏，返回时按所选方式解锁。",
                ("unlock", false) => "由你或 Windows 锁屏。设备须先离开再返回。",
                _ => MODES.iter().find(|m| m.0 == id).map_or("", |m| m.2),
            };
            let temporary = id == "lock" && s.temporary_lock();
            let enabled = s.can_request(&action)
                && (temporary || !selected || (!o.armed && id != "simulate"));
            // Only a distinct recovery action needs a caption; normal rows behave as radio items.
            let recovery = if temporary {
                Some("始终手动登录")
            } else if selected && enabled {
                Some("重新启用")
            } else {
                None
            };
            let control = row()
                .flex_none()
                .justify_center()
                .size(px(16.))
                .rounded_full()
                .bg(rgb(if selected { ACCENT } else { 0xffffff }))
                .border_1()
                .border_color(rgb(if selected { ACCENT } else { 0xbebec5 }))
                .when(selected, |d| {
                    d.child(div().size(px(7.)).rounded_full().bg(rgb(0xffffff)))
                });
            let item = flat(cx, &format!("@ask/{action}"), enabled)
                .id(SharedString::from(format!("mode-row-{first}")))
                .gap(px(9.))
                .justify_start()
                .flex_1()
                .min_w_0()
                .py(px(2.))
                .px(px(3.))
                .when(selected, |d| d.opacity(1.))
                .child(control)
                .child(strong(name, 13.))
                .when_some(recovery, |d, text| d.child(label(text, 12., ACCENT)));
            let header = row().child(item).when_some(second, |d, second| {
                let mut choices = segments().flex_none();
                for (variant, title) in [(first, "主动"), (second, "亮屏")] {
                    let current = preferred == variant;
                    let request = format!("mode:{variant}");
                    let enabled = (!current || !o.armed) && s.can_request(&request);
                    let hint = MODES.iter().find(|m| m.0 == variant).map_or("", |m| m.2);
                    choices = choices.child(
                        choice(cx, &format!("@ask/{request}"), title, enabled, current)
                            .when(current, |d| d.opacity(1.))
                            .tooltip(move |_, cx| cx.new(|_| Hint(hint.to_string())).into()),
                    );
                }
                d.child(choices)
            });
            if first != "simulate" {
                options = options.child(divider());
            }
            options = options.child(
                div().flex().flex_col().gap(px(2.)).child(header).child(
                    paragraph(detail)
                        .pl(px(29.))
                        .text_size(px(12.))
                        .line_height(px(18.)),
                ),
            );
        }
        let blocked = if s.has_group() && !s.has_unlock_member() {
            "当前没有符合条件的解锁设备。请手动登录，并在「设备」中核对解锁权限。"
        } else if s.temporary_lock() {
            "自动解锁暂时停用，重连后会尝试恢复。要保留手动登录，请点「始终手动登录」并确认。"
        } else if s.offline_downgrade() {
            "已保存的设备暂时离线，仍可切换到「仅模拟」，避免重连时恢复保护。"
        } else if s.selected < 0 {
            "请先在工具栏打开「设备」，选择一台设备。"
        } else if !s.valid_device() {
            "无法核对当前设备，请先刷新配对设备。"
        } else if !s.monitoring && o.pace != 0 && !o.classic {
            "当前设备没有可用的经典蓝牙端点。请在判定参数中选择「仅 BLE」。"
        } else if s.paused || !s.monitoring {
            "当前没有在检测，请先恢复设备监听。"
        } else if o.calibrating || !s.mark.is_empty() {
            "请先等待本次采样结束。"
        } else if !o.can_protect && !o.armed {
            "请在本机解锁后操作。若旧版正在保护，需先在旧版停止，再回到此处启用。"
        } else if !o.can_unlock {
            "自动解锁需要本机授权和登录组件。请先使用 Windows 登录选项手动登录。"
        } else if s.unlock_only_selected() {
            "请先让设备在场。按 Win + L 或由 Windows 锁屏后，只有确实离开过的获准设备返回，才会尝试解锁。"
        } else {
            "开启自动锁屏时，手动锁定后仍需自行登录。"
        };
        let notice = s.protection_notice();
        let warning = !self.demo && (s.temporary_lock() || (!o.armed && notice.is_some()));
        let heading = if self.demo {
            "演示数据，不会执行系统操作"
        } else if o.mode.is_empty() {
            "等待后台确认"
        } else if o.armed && s.unlock_only_selected() {
            "仅自动解锁已启用"
        } else if o.armed {
            "系统保护已启用"
        } else if s.paused {
            "保护已暂停"
        } else if s.unlock_only_unavailable() {
            "自动解锁未启用，请手动登录"
        } else {
            "本程序当前不会锁定 Windows"
        };
        let detail = notice.unwrap_or_else(|| {
            if o.mode == "simulate" {
                "先在「信号」页确认离开和返回的判断准确，再选择保护方式。"
            } else {
                &s.status
            }
        });
        let accent = if warning { AMBER } else { ACCENT };
        let state = row()
            .flex_none()
            .gap(px(13.))
            .py(px(9.))
            .px(px(16.))
            .child(
                row()
                    .size(px(45.))
                    .flex_none()
                    .rounded(px(12.))
                    .justify_center()
                    .bg(rgb(if warning {
                        0xfff0de
                    } else if o.armed {
                        LIGHT
                    } else {
                        0xeaeaf0
                    }))
                    .child(
                        icon(
                            if warning {
                                "\u{e7ba}"
                            } else if o.armed {
                                "\u{e72e}"
                            } else {
                                "\u{e785}"
                            },
                            accent,
                        )
                        .text_size(px(23.))
                        .line_height(px(28.)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(row().gap(px(10.)).child(strong(heading, 16.)).when(
                        !o.mode.is_empty(),
                        |d| {
                            let caption = if s.unlock_only_unavailable() {
                                "已保存"
                            } else {
                                "当前选择"
                            };
                            d.child(label(format!("{caption}  ·  {mode}"), 12., MUTED))
                        },
                    ))
                    .child(paragraph(detail.to_owned()).text_color(rgb(if warning {
                        AMBER
                    } else {
                        INK
                    })))
                    .child(paragraph(blocked).text_size(px(12.))),
            )
            .when(s.selected < 0, |d| {
                d.child(primary(cx, "@devices", "选择设备", true).id("pick-device"))
            });
        let guidance = if !s.at_anchor() {
            "请在「设备」中打开初始设备详情，再管理本机授权和开机登录。"
        } else if o.armed {
            "管理授权或开机检测前，请先切换到「仅模拟」。"
        } else if !o.can_enroll && !o.can_revoke && !o.can_boot && !o.can_boot_remove {
            "当前无法在此管理授权。已沿用旧版授权时，请使用原版管理。"
        } else {
            "请在单独的本机授权界面核对设备与权限。"
        };
        let system = section("本机授权", "\u{e8d7}")
            .child(paragraph(if o.component.is_empty() {
                "登录组件状态未知".into()
            } else {
                o.component.clone()
            }))
            .child(
                row()
                    .gap(px(8.))
                    .child(button(
                        cx,
                        "@ask/enroll",
                        "管理授权",
                        s.can_request("enroll"),
                    ))
                    .child(button(
                        cx,
                        "@ask/revoke",
                        "撤销授权",
                        s.can_request("revoke"),
                    )),
            )
            .child(divider())
            .child(
                row()
                    .gap(px(8.))
                    .child(icon("\u{e770}", ACCENT))
                    .child(strong("开机登录", 15.)),
            )
            .child(paragraph(if o.boot_status.is_empty() {
                "尚未获取开机服务状态".into()
            } else {
                o.boot_status.clone()
            }))
            .child(
                row()
                    .gap(px(8.))
                    .child(button(
                        cx,
                        "@ask/boot",
                        "配置开机登录",
                        s.can_request("boot"),
                    ))
                    .child(button(
                        cx,
                        "@ask/boot_remove",
                        "关闭开机登录",
                        s.can_request("boot_remove"),
                    )),
            )
            .child(
                paragraph(format!(
                    "{guidance}此面板不接收密码或 PIN。仅检测到手机无法证明本人身份。"
                ))
                .text_size(px(12.))
                .line_height(px(18.)),
            );
        div()
            .child(state)
            .when(s.has_group(), |d| {
                d.child(
                    row()
                        .gap(px(10.))
                        .px(px(12.))
                        .flex_none()
                        .child(icon("\u{e772}", ACCENT))
                        .child(label(s.policy_summary(), 13., INK).flex_1())
                        .child(button(cx, "@devices", "设备与策略", true).id("protection-devices")),
                )
            })
            .child(pair(options, system))
    }

    pub(super) fn confirmation(&self, cx: &mut Context<Self>, request: &Request) -> Div {
        let s = &self.state;
        let o = &s.options;
        if let Some(edit) = Edit::parse(&request.action) {
            let (title, note) = match edit {
                Edit::Add(_) => (
                    "加入同时检测",
                    "这台设备将独立记录信号和学习参数。启用自动锁屏时它会参与离开判定。默认不允许它参与自动解锁。",
                ),
                Edit::Remove(i) if s.member(i).is_some_and(|m| m.primary) => (
                    "移除主设备",
                    "初始设备将恢复为主设备。采用「全部返回」时，剩余获准设备就可能触发解锁。保留这台设备的学习记录。",
                ),
                Edit::Remove(_) => (
                    "从同时检测中移除",
                    "移除后这台设备不再参与判定。若原先要求全部设备返回，剩余设备就可能触发解锁。学习记录会保留。",
                ),
                Edit::Single(_) => (
                    "仅检测这一台设备",
                    "其他设备将停止检测。程序会载入这台设备原先保存的独立配置，可能恢复其锁屏和自动解锁设置。",
                ),
                Edit::Primary(_) => (
                    "设为主设备",
                    "锁屏或解锁条件选用主设备时，将改用这台设备判断。若它已获准解锁，可能单独触发桌面解锁。开机登录设备保持不变。",
                ),
                Edit::Trust(_) => (
                    "允许这台设备参与解锁",
                    "采用「任一返回」时，这台设备单独返回即可触发桌面解锁。设备留在桌上、被他人携带或隔墙信号较强都有误解锁风险。请确认设备由本人随身携带。",
                ),
                Edit::Untrust(_) => (
                    "取消这台设备的解锁权限",
                    "保留这台设备的检测和学习记录。采用「全部返回」时，剩余获准设备即可满足返回条件。没有符合条件的设备时需手动登录。",
                ),
                Edit::Lock(p) => ("更改锁屏条件", p.lock_note),
                Edit::Unlock(p) => ("更改自动解锁条件", p.unlock_note),
            };
            return self.prompt(cx, request, title, note);
        }
        let (title, description) = match request.action.as_str() {
            "link:on" => (
                "开启连接辅助锁屏",
                "仅在本轮检测尚未收到 BLE 广播时，先确认这台设备与电脑稳定连接，再根据持续断开判断离开。跨房间保持连接可能延迟锁屏，设备休眠断开可能误锁。重新连接不能单独触发解锁。",
            ),
            "link:off" => (
                "关闭连接辅助锁屏",
                "这台设备的连接状态仍会显示在列表里，离开判定将不再参考它。若设备很少广播，请先在模拟模式下测试锁屏效果。",
            ),
            "reset_learning" => (
                "清空本设备的学习记录",
                "清除桌前、离开和回来样本，以及撤销历史。当前生效的阈值会保留，清除后无法撤销。",
            ),
            "mode:simulate" => (
                "切换到仅模拟",
                "将停用当前所有检测设备的桌面锁屏与自动解锁，仅记录信号及模拟结果。开机检测独立管理。",
            ),
            "mode:lock" if s.temporary_lock() => (
                "始终使用手动登录",
                "保存后，离开时会锁屏，重连或重新启动后也不再尝试自动解锁。开机登录独立管理。",
            ),
            "mode:lock" => (
                "启用离开锁屏",
                "确认离开且本机空闲后会锁定 Windows。回来时须使用 Windows 原生方式登录。",
            ),
            "mode:active" => (
                "启用主动解锁",
                "离开时自动锁屏。设备稳定返回后会尝试亮屏并自动解锁。手机留在桌上、被他人携带或隔墙信号强，都可能让他人进入桌面。",
            ),
            "mode:wake" => (
                "启用亮屏解锁",
                "离开时自动锁屏。屏幕一直亮着时，设备返回就尝试解锁。熄屏后等手动亮屏并重新确认靠近。蓝牙无法验证本人，存在误解锁风险。",
            ),
            "mode:unlock" => (
                "仅自动解锁 · 主动",
                "LockMe 不会自动锁屏，请自行按 Win + L 或由 Windows 锁屏。已确认在场的设备离开再返回时会尝试亮屏并解锁。蓝牙无法验证本人，存在误解锁风险。",
            ),
            "mode:unlockwake" => (
                "仅自动解锁 · 亮屏",
                "LockMe 不会自动锁屏，请自行按 Win + L 或由 Windows 锁屏。已确认在场的设备离开再返回时，亮屏可直接尝试解锁，熄屏则等你亮屏。蓝牙无法验证本人，存在误解锁风险。",
            ),
            "enroll" => (
                "继续管理本机授权",
                "将打开单独的本机授权流程。请核对当前设备、账户及适用范围，确认你能独立使用 Windows 登录选项。此面板不接收账户密码或 PIN。",
            ),
            "revoke" => (
                "撤销本机授权",
                "将进入本机撤销流程。完成后，相关自动解锁和开机登录可能停止，请先确保能自行登录 Windows。",
            ),
            "boot" => (
                "配置开机登录",
                "将为当前设备配置登录前的蓝牙检测。若与已有登录授权关联，设备在附近时可能自动进入桌面。请核对设备，注意误登录风险。",
            ),
            "boot_remove" => (
                "关闭开机登录",
                "将请求移除开机检测服务。依赖该服务的开机自动登录将停止。登录后启动设置独立保留。",
            ),
            "cal_apply" => (
                "应用校准结果",
                "将用本次校准建议替换所选设备的信号阈值。请确认这两组样本反映你的日常使用场景。",
            ),
            "startup" if o.startup => (
                "关闭登录启动",
                "以后登录 Windows 后需自行打开程序。登录前的开机检测独立管理。",
            ),
            "startup" => (
                "登录后自动运行",
                "以后登录 Windows 后，程序会自动启动并恢复设备配置。已启用的保护需要重新确认在场。",
            ),
            "background" if o.background => ("登录后显示面板", "登录启动时将自动打开控制面板。"),
            "background" => (
                "登录后仅在托盘运行",
                "登录启动时仅显示托盘图标，单击托盘图标即可恢复控制面板。",
            ),
            "keep_days:0" => (
                "关闭自动保存",
                "此后不再自动保存检测日志，学习记录仍会独立保存。",
            ),
            _ => (
                "更改日志期限",
                "超过新保留期限的自动日志可能被清除。请提前导出希望保留的记录。",
            ),
        };
        self.prompt(cx, request, title, description)
    }
}

impl Panel {
    fn prompt(
        &self,
        cx: &mut Context<Self>,
        req: &Request,
        title: &'static str,
        description: &'static str,
    ) -> Div {
        let action = &req.action;
        let system = action.starts_with("mode:") && action != "mode:simulate";
        let s = &self.state;
        let edit = Edit::parse(action);
        let caption = if let Some(i) = edit.and_then(Edit::target) {
            format!("{}   ·   {}", i + 1, s.devices[i])
        } else if let Some(Edit::Lock(p)) = edit {
            format!("已选 {} 台   ·   {}后锁屏", s.options.members.len(), p.lock)
        } else if let Some(Edit::Unlock(p)) = edit {
            let count = s.options.members.iter().filter(|m| m.unlock).count();
            format!("允许解锁 {count} 台   ·   {}后尝试解锁", p.unlock)
        } else if action == "mode:simulate" && s.offline_downgrade() {
            "已保存的设备（当前离线）".to_owned()
        } else if let Some(target) = action.strip_prefix("mode:")
            && s.options.members.len() > 1
        {
            s.policy_summary_for(target)
        } else if action.starts_with("keep_days:") {
            match action.strip_prefix("keep_days:") {
                Some("0") => "自动保存将关闭".to_owned(),
                Some(n) => format!("新的保留期限   ·   {n} 天"),
                _ => String::new(),
            }
        } else if matches!(
            action.as_str(),
            "startup" | "background" | "revoke" | "boot_remove"
        ) {
            "当前 Windows 账户".to_owned()
        } else {
            format!("所选设备   ·   {}", s.device)
        };
        let explanation = if self.demo {
            "当前为演示数据。点击确认只更新演示面板。".to_owned()
        } else if matches!(edit, Some(Edit::Unlock(_))) {
            "只有允许解锁的设备参与。蓝牙不能验证本人，设置过于宽松可能误解锁。此设置仅影响桌面自动解锁。".to_owned()
        } else if edit.is_some() {
            "保存后会重新检测在场状态。请保留可用的 Windows 手动登录方式。开机登录独立管理。"
                .to_owned()
        } else if action.strip_prefix("mode:").is_some_and(unlock_only) {
            "设备留在原处不会立即解锁。此选择会在下次运行时恢复，失效时请手动登录。开机登录独立管理。".to_owned()
        } else if system {
            "此选择会在下次运行时恢复。每次启动都需重新确认在场，旧版正在保护时不会自动接管。"
                .to_owned()
        } else if action == "cal_apply" {
            s.options.calibration.clone()
        } else {
            String::new()
        };
        // Measure wrapped text at the actual dialog width even in a wide window.
        let prompt = card()
            .w(px(540.))
            .flex_none()
            .p(px(23.))
            .gap(px(14.))
            .shadow_lg()
            .child(
                row()
                    .gap(px(10.))
                    .child(icon("\u{e7ba}", AMBER))
                    .child(strong(title, 20.)),
            )
            .child(
                paragraph(caption)
                    .text_color(rgb(INK))
                    .p(px(10.))
                    .bg(rgb(LIGHT))
                    .rounded(px(7.)),
            )
            .child(paragraph(description))
            .when(!explanation.is_empty(), |d| {
                d.child(
                    paragraph(explanation)
                        .text_color(rgb(AMBER))
                        .text_size(px(12.)),
                )
            })
            .child(divider())
            .child(
                row()
                    .gap(px(10.))
                    .child(label("按 Esc 取消", 12., MUTED).flex_1())
                    .child(
                        button(cx, "@cancel", "取消", true)
                            .track_focus(&self.keyboard.cancel)
                            .w(px(80.)),
                    )
                    .child(
                        primary(
                            cx,
                            "@confirm",
                            if self.demo {
                                "确认演示"
                            } else if system {
                                "确认启用保护"
                            } else {
                                "确认并继续"
                            },
                            req.still_valid(s),
                        )
                        .track_focus(&self.keyboard.confirm),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .flex_1()
            .min_h_0()
            .px(px(18.))
            .child(prompt)
    }
}
