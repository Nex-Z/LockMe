use super::*;
use gpui::{linear_color_stop as stop, linear_gradient, rgba};

pub(crate) const TABS: [(&str, Page, &str); 5] = [
    ("@live", Page::Live, "概览"),
    ("@signal", Page::Signal, "信号"),
    ("@protection", Page::Protection, "保护"),
    ("@learning", Page::Learning, "学习"),
    ("@history", Page::History, "历史"),
];

impl Panel {
    fn tool(
        &self,
        cx: &mut Context<Self>,
        cmd: &'static str,
        page: Page,
        glyph: &'static str,
    ) -> impl IntoElement + Styled + ParentElement {
        let selected = self.page == page;
        flat(cx, cmd, true)
            .id(SharedString::from(format!("tool-{cmd}")))
            .h(px(30.))
            .min_w(px(32.))
            .gap(px(6.))
            .when(selected, |d| {
                d.track_focus(&self.keyboard.active_tab).bg(rgb(0xe2e9f5))
            })
            .tooltip(move |_, cx| cx.new(|_| Hint(page.name().to_owned())).into())
            .child(icon(glyph, if selected { ACCENT } else { 0x47474d }).text_size(px(17.)))
    }

    pub(super) fn toolbar(&self, cx: &mut Context<Self>, compact: bool, short: bool) -> Div {
        let mut tabs = row()
            .rounded(px(9.))
            .p(px(2.))
            .flex_none()
            .bg(rgba(0x22223314));
        for (i, (cmd, page, name)) in TABS.into_iter().enumerate() {
            let selected = self.page == page;
            if i > 0 {
                let visible = !selected && self.page != TABS[i - 1].1;
                tabs = tabs.child(div().h(px(13.)).w(px(1.)).bg(rgba(if visible {
                    0x19192122
                } else {
                    0
                })));
            }
            tabs = tabs.child(
                flat(cx, cmd, true)
                    .id(SharedString::from(format!("tab-{cmd}")))
                    .rounded(px(7.))
                    .w(px(if compact { 57. } else { 65. }))
                    .h(px(26.))
                    .when(selected, |d| {
                        d.track_focus(&self.keyboard.active_tab)
                            .bg(rgb(0xffffff))
                            .border_color(rgba(0x14142508))
                            .hover(|d| d.bg(rgb(0xffffff)))
                            .shadow_sm()
                    })
                    .child(
                        label(name, 13., if selected { INK } else { 0x45454c })
                            .when(selected, |l| l.font_weight(FontWeight::SEMIBOLD)),
                    ),
            );
        }
        let s = &self.state;
        let left = row()
            .flex_1()
            .gap(px(6.))
            .child(
                self.tool(cx, "@devices", Page::Devices, "\u{e772}")
                    .px(px(8.))
                    .child(label("设备", 13., INK)),
            )
            .when(self.demo, |d| d.child(label("演示", 12., AMBER)));
        let pause = flat(cx, "pause", s.selected >= 0 || s.paused)
            .id(if s.paused {
                "resume-detection"
            } else {
                "pause-detection"
            })
            .h(px(30.))
            .px(px(7.))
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
        let right = row()
            .flex_1()
            .gap(px(3.))
            .justify_end()
            .child(pause)
            .child(div().w(px(1.)).h(px(15.)).mx(px(4.)).bg(rgb(0xd9d9de)))
            .child(self.tool(cx, "@rules", Page::Rules, "\u{e9e9}"))
            .child(self.tool(cx, "@settings", Page::Settings, "\u{e713}"))
            .child(self.tool(cx, "@help", Page::Help, "\u{e946}"));
        row()
            .flex_none()
            .w_full()
            .px(px(if compact { 10. } else { 16. }))
            .h(px(if short { 44. } else { 54. }))
            .border_b_1()
            .border_color(rgba(0x21212b19))
            .bg(linear_gradient(
                180.,
                stop(rgb(0xfcfcfd), 0.),
                stop(rgb(0xf9f9fa), 1.),
            ))
            .child(left)
            .child(tabs)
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
