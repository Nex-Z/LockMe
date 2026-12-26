use super::*;

pub(crate) const SECTIONS: [(&str, Page, &str); 5] = [
    ("@live", Page::Live, "\u{e80f}"),
    ("@signal", Page::Signal, "\u{e9d9}"),
    ("@protection", Page::Protection, "\u{e72e}"),
    ("@learning", Page::Learning, "\u{e9d2}"),
    ("@history", Page::History, "\u{e81c}"),
];

fn tools() -> Div {
    row()
        .flex_none()
        .p(px(3.))
        .gap(px(2.))
        .rounded_full()
        .bg(gpui::rgba(0xfffffffa))
        .shadow(vec![gpui::BoxShadow {
            color: gpui::rgba(0x24243710).into(),
            offset: gpui::point(px(0.), px(1.5)),
            blur_radius: px(5.),
            spread_radius: px(-0.5),
        }])
}

fn separator() -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(14.))
        .bg(rgb(0xe4e4e8))
        .mx(px(2.))
}

impl Panel {
    fn tool(
        &self,
        cx: &mut Context<Self>,
        cmd: &'static str,
        page: Page,
        glyph: &'static str,
        caption: Option<&'static str>,
    ) -> impl IntoElement {
        let selected = self.page == page;
        let color = if selected { ACCENT } else { 0x424249 };
        let first = self.page == Page::Live && page == Page::Devices;
        flat(cx, cmd, true)
            .id(SharedString::from(format!("tool-{cmd}")))
            .h(px(29.))
            .min_w(px(32.))
            .rounded_full()
            .gap(px(6.))
            .when(selected, |d| {
                d.bg(rgb(0xe6f0ff)).hover(|d| d.bg(rgb(0xddeaff)))
            })
            .when(first || selected, |d| {
                d.track_focus(&self.keyboard.nav_focus)
            })
            .tooltip(move |_, cx| cx.new(|_| Hint(page.name().to_owned())).into())
            .child(icon(glyph, color).text_size(px(16.)))
            .when_some(caption, |d, name| {
                let count = self.state.options.members.len();
                let caption = if page == Page::Devices && count > 1 {
                    format!("设备 · {count}")
                } else {
                    name.to_owned()
                };
                d.px(px(9.)).child(label(caption, 13., color))
            })
    }

    fn navigation(&self, cx: &mut Context<Self>) -> Div {
        // These three destinations already have full-sized rows on the overview.
        let overview = self.page == Page::Live;
        let show_sections = !overview || self.state.selected < 0;
        let mut links = tools().child(self.tool(
            cx,
            "@devices",
            Page::Devices,
            "\u{e772}",
            (!show_sections).then_some("设备"),
        ));
        if show_sections {
            links = links.child(separator());
            for (cmd, page, glyph) in SECTIONS.into_iter().skip(1) {
                links = links.child(self.tool(cx, cmd, page, glyph, None));
            }
        } else {
            links = links.child(separator()).child(self.tool(
                cx,
                "@history",
                Page::History,
                "\u{e81c}",
                Some("历史"),
            ));
        }
        row()
            .gap(px(9.))
            .flex_1()
            .when(!overview, |d| {
                let back = if self.page.is_auxiliary() {
                    self.back
                } else {
                    Page::Live
                };
                d.child(
                    tools().child(
                        flat(cx, "@escape", true)
                            .rounded_full()
                            .h(px(29.))
                            .px(px(9.))
                            .gap(px(4.))
                            .tooltip(move |_, cx| {
                                cx.new(|_| Hint(format!("返回{}  ·  Esc", back.name())))
                                    .into()
                            })
                            .child(icon("\u{e76b}", INK).text_size(px(13.)))
                            .child(label(
                                if back == Page::Live {
                                    "概览"
                                } else {
                                    "返回"
                                },
                                13.,
                                INK,
                            )),
                    ),
                )
            })
            .child(links)
            .when(self.demo, |d| d.child(label("演示", 12., AMBER)))
    }

    pub(super) fn toolbar(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let left = self.navigation(cx);
        let pause = flat(cx, "pause", s.selected >= 0 || s.paused)
            .id(if s.paused {
                "resume-detection"
            } else {
                "pause-detection"
            })
            .h(px(29.))
            .rounded_full()
            .px(px(9.))
            .gap(px(5.))
            .tooltip({
                let msg = if s.paused {
                    "继续检测"
                } else {
                    "暂停检测和桌面保护"
                };
                move |_, cx| cx.new(|_| Hint(msg.to_owned())).into()
            })
            .child(
                icon(
                    if s.paused { "\u{e768}" } else { "\u{e769}" },
                    if s.paused { ACCENT } else { 0x47474d },
                )
                .text_size(px(14.)),
            )
            .child(label(
                if s.paused { "继续" } else { "暂停" },
                13.,
                if s.paused { ACCENT } else { INK },
            ));
        let right = tools()
            .child(pause)
            .child(separator())
            .child(self.tool(cx, "@rules", Page::Rules, "\u{e9e9}", None))
            .child(self.tool(cx, "@settings", Page::Settings, "\u{e713}", None))
            .child(self.tool(cx, "@help", Page::Help, "\u{e946}", None));
        row()
            .flex_none()
            .w_full()
            .px(px(if compact { 14. } else { 21. }))
            .h(px(if short { 47. } else { 60. }))
            .child(left)
            .child(right)
    }
    pub(super) fn heading(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let s = &self.state;
        let (mode, color) = self.mode_status();
        let title = strong(self.page.name(), if compact { 16. } else { 18. }).flex_none();
        let device = s.device.clone();
        row()
            .h(px(if short {
                40.
            } else if compact {
                48.
            } else {
                60.
            }))
            .gap(px(12.))
            .flex_none()
            .child(title)
            .when(s.selected >= 0, |d| {
                d.child(
                    label(device.clone(), 12., MUTED)
                        .id("page-device")
                        .min_w_0()
                        .tooltip(move |_, cx| cx.new(|_| Hint(device.clone())).into()),
                )
            })
            .child(div().flex_1())
            .when(self.page == Page::Signal, |d| {
                d.child(button(cx, "@rules", "判定参数", true))
            })
            .when(
                self.page != Page::Protection && self.page != Page::Signal,
                |d| {
                    d.child(
                        flat(cx, "@protection", true)
                            .id("heading-mode")
                            .h(px(26.))
                            .px(px(7.))
                            .gap(px(5.))
                            .flex_none()
                            .child(icon("\u{e72e}", color).text_size(px(13.)))
                            .child(label(mode, 12., color)),
                    )
                },
            )
    }
}
