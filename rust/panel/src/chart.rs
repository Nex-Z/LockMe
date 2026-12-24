use crate::{
    Snapshot, now_ms,
    ui::{AMBER, BLUE, MUTED, TEAL, label, row},
};
use gpui::{
    Bounds, PathBuilder, Pixels, Point, Window, canvas, div, fill, point, prelude::*, px, relative,
    rgb, rgba, size,
};

fn path(window: &mut Window, line: PathBuilder, color: u32) {
    if let Ok(path) = line.build() {
        window.paint_path(path, rgb(color));
    }
}

fn dot(window: &mut Window, p: Point<Pixels>, radius: f32, color: u32) {
    let r = px(radius);
    let rect = Bounds::new(point(p.x - r, p.y - r), size(r * 2., r * 2.));
    window.paint_quad(fill(rect, rgba(color)).corner_radii(r));
}

fn paint(
    bounds: Bounds<Pixels>,
    window: &mut Window,
    readings: &[(u64, i16, i16)],
    end: u64,
    near: i16,
    weak: i16,
) {
    let left = bounds.origin.x;
    let top = bounds.origin.y + px(8.);
    let width = bounds.size.width - px(5.);
    let height = bounds.size.height - px(16.);
    if height <= px(1.) || width <= px(1.) {
        return;
    }
    let y = |dbm: i16| top + height * ((-20. - f32::from(dbm)) / 100.).clamp(0., 1.);
    let mut grid = PathBuilder::stroke(px(0.85));
    for i in 0..=5 {
        grid.move_to(point(left, y(-20 - i * 20)));
        grid.line_to(point(left + width, y(-20 - i * 20)));
    }
    path(window, grid, 0xe0e8f4);
    for (value, color) in [(near, 0x70b9b5), (weak, 0xe3a05e)] {
        let mut line = PathBuilder::stroke(px(1.2)).dash_array(&[px(6.), px(4.)]);
        line.move_to(point(left, y(value)));
        line.line_to(point(left + width, y(value)));
        path(window, line, color);
    }
    let mut trace = PathBuilder::stroke(px(2.25));
    let mut last: Option<(u64, Point<Pixels>)> = None;
    let mut points = vec![];
    for &(stamp, raw, smooth) in readings {
        let age = end.saturating_sub(stamp);
        if age > 120000 {
            continue;
        }
        let x = left + width * (1. - age as f32 / 120000.);
        let p = point(x, y(smooth));
        if last.is_some_and(|(t, _)| stamp >= t && stamp - t <= 6000) {
            trace.line_to(p);
        } else {
            trace.move_to(p);
            points.push(p);
        }
        dot(window, point(x, y(raw)), 1.6, 0x9bacc6cf);
        last = Some((stamp, p));
    }
    path(window, trace, BLUE);
    for p in points {
        dot(window, p, 2., 0x2563ebff);
    }
    if let Some((_, p)) = last {
        dot(window, p, 5., 0x2563eb30);
        dot(window, p, 3., 0x2563ebff);
    }
}

fn legend(text: String, color: u32) -> impl IntoElement {
    row()
        .gap(px(5.))
        .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
        .child(label(text, 12., MUTED))
}

pub(super) fn graph(state: &Snapshot, compact: bool) -> impl IntoElement {
    let near = state.near;
    let weak = state.weak;
    let readings = state.history.clone();
    let now = now_ms();
    let end = if state.paused {
        readings.last().map(|t| t.0).unwrap_or(now)
    } else {
        now
    };
    let empty = readings.iter().all(|s| end.saturating_sub(s.0) > 120000);
    let plot = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint(bounds, window, &readings, end, near, weak),
    )
    .size_full();
    let labels: &[i16] = if compact {
        &[-20, -70, -120]
    } else {
        &[-20, -40, -60, -80, -100, -120]
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(if compact { 2. } else { 6. }))
        .child(
            row()
                .justify_between()
                .child(label("信号趋势", 15., 0x172941).font_weight(gpui::FontWeight::SEMIBOLD))
                .child(
                    row()
                        .gap(px(13.))
                        .child(legend("平滑".into(), BLUE))
                        .child(legend("原始".into(), 0x93a5bf))
                        .child(legend(format!("返回 {near}"), TEAL))
                        .child(legend(format!("离开 {weak} dBm"), AMBER)),
                ),
        )
        .child(
            row()
                .flex_1()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .h_full()
                        .justify_between()
                        .w(px(30.))
                        .items_end()
                        .children(
                            labels
                                .iter()
                                .map(|v| label(v.to_string(), 11., MUTED).line_height(px(16.))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .h_full()
                        .relative()
                        .child(plot)
                        .when(empty, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .justify_center()
                                    .items_center()
                                    .child(
                                        label(
                                            if state.paused {
                                                "检测已暂停"
                                            } else if !state.monitoring {
                                                "等待恢复监听"
                                            } else {
                                                "等待蓝牙采样"
                                            },
                                            13.,
                                            MUTED,
                                        )
                                        .bg(rgb(0xffffff))
                                        .px(px(10.))
                                        .py(px(6.)),
                                    ),
                            )
                        }),
                ),
        )
        .when(!compact, |d| {
            d.child(
                div()
                    .relative()
                    .ml(px(36.))
                    .mr(px(5.))
                    .h(px(17.))
                    .flex_none()
                    .child(label("120 秒前", 11., MUTED).absolute().left_0())
                    .children([(0.25, "90 秒"), (0.5, "60 秒"), (0.75, "30 秒")].map(
                        |(p, text)| {
                            label(text, 11., MUTED)
                                .absolute()
                                .left(relative(p))
                                .ml(px(-24.))
                                .w(px(48.))
                                .text_center()
                        },
                    ))
                    .child(
                        label(if state.paused { "暂停时" } else { "现在" }, 11., MUTED)
                            .absolute()
                            .right_0(),
                    ),
            )
        })
}
