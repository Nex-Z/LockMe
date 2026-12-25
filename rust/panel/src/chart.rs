use crate::{
    Snapshot, now_ms,
    ui::{MUTED, label, row},
};
use gpui::{
    Bounds, FontWeight, PathBuilder, Pixels, Point, Window, canvas, div, fill, linear_color_stop,
    linear_gradient, point, prelude::*, px, relative, rgb, rgba, size,
};

const TRACE: u32 = 0x147df9;
const RAW: u32 = 0x919caf;
const RETURN: u32 = 0x8c80ce;
const DEPART: u32 = 0xd78c40;
const WINDOW_MS: u64 = 120_000;
const GAP_MS: u64 = 6_000;
const RIGHT_PAD: f32 = 7.;
type Reading = (u64, i16, i16);

// Both grid and labels use these same evenly spaced values. Anchor the centre
// to the decision thresholds, not the most recent (often noisy) packet.
fn ticks(readings: &[Reading], near: i16, weak: i16) -> [i32; 5] {
    let centre = ((f32::from(near) + f32::from(weak)) / 20.).round() as i32 * 10;
    let distance = |value: i16| (i32::from(value) - centre).abs();
    let farthest = readings.iter().fold(
        distance(near).max(distance(weak)),
        |d, &(_, raw, smooth)| d.max(distance(raw)).max(distance(smooth)),
    );
    // Keep at least 40 dB visible and 2 dB of breathing room above and below.
    let step = ((farthest + 2 + 9) / 10).max(2) * 5;
    [2, 1, 0, -1, -2].map(|i| centre + step * i)
}

fn visible(history: &[Reading], end: u64) -> Vec<Reading> {
    let mut last = None;
    history
        .iter()
        .copied()
        .filter(|&(t, _, _)| {
            if t > end || end - t > WINDOW_MS || last.is_some_and(|prev| t <= prev) {
                return false;
            }
            last = Some(t);
            true
        })
        .collect()
}

fn connected(a: &Reading, b: &Reading) -> bool {
    b.0.checked_sub(a.0)
        .is_some_and(|delta| (1..=GAP_MS).contains(&delta))
}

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

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Full,
    Compact,
    Sparkline,
}

struct Plot {
    readings: Vec<Reading>,
    labels: [i32; 5],
    near: i16,
    weak: i16,
    end: u64,
    live: bool,
    style: Style,
}

impl Plot {
    fn new(state: &Snapshot, style: Style) -> Self {
        let end = if state.paused {
            state.history.last().map_or_else(now_ms, |r| r.0)
        } else {
            now_ms()
        };
        let readings = visible(&state.history, end);
        Self {
            labels: ticks(&readings, state.near, state.weak),
            readings,
            near: state.near,
            weak: state.weak,
            end,
            live: state.monitoring && !state.paused,
            style,
        }
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let spark = self.style == Style::Sparkline;
        let inset = px(if spark { 3. } else { 8. });
        let left = bounds.origin.x + if spark { px(2.) } else { px(0.) };
        let top = bounds.origin.y + inset;
        let width = bounds.size.width - px(if spark { 5. } else { RIGHT_PAD });
        let height = bounds.size.height - inset * 2.;
        if width <= px(1.) || height <= px(1.) {
            return;
        }
        let [hi, _, _, _, lo] = self.labels;
        let y = |dbm: i32| top + height * ((hi - dbm) as f32 / (hi - lo) as f32);
        let x = |time: u64| left + width * (1. - (self.end - time) as f32 / WINDOW_MS as f32);
        let filtered = |&(t, _, level): &Reading| point(x(t), y(i32::from(level)));
        if !spark {
            let mut grid = PathBuilder::stroke(px(0.8));
            let step = if self.style == Style::Compact { 2 } else { 1 };
            for value in self.labels.iter().step_by(step) {
                grid.move_to(point(left, y(*value)));
                grid.line_to(point(left + width, y(*value)));
            }
            path(window, grid, 0xe5e8ee);
        }

        // Close each contiguous section to its own baseline. Neither the fill
        // nor the stroke should span a gap in Bluetooth reception.
        let mut area = PathBuilder::fill();
        let mut line = PathBuilder::stroke(px(if spark { 1.35 } else { 1.75 }));
        let mut has_segments = false;
        for run in self.readings.chunk_by(connected) {
            let first = filtered(&run[0]);
            if run.len() == 1 {
                dot(
                    window,
                    first,
                    if spark { 1. } else { 1.75 },
                    (TRACE << 8) | 0xff,
                );
                continue;
            }
            has_segments = true;
            area.move_to(first);
            line.move_to(first);
            for packet in &run[1..] {
                let p = filtered(packet);
                area.line_to(p);
                line.line_to(p);
            }
            area.line_to(point(x(run[run.len() - 1].0), top + height));
            area.line_to(point(first.x, top + height));
            area.close();
        }
        if has_segments && let Ok(shape) = area.build() {
            window.paint_path(
                shape,
                linear_gradient(
                    180.,
                    linear_color_stop(rgba((TRACE << 8) | if spark { 0x25 } else { 0x32 }), 0.),
                    linear_color_stop(rgba((TRACE << 8) | 0x02), 1.),
                ),
            );
        }
        if !spark {
            for (value, color) in [(self.near, RETURN), (self.weak, DEPART)] {
                let mut guide = PathBuilder::stroke(px(1.)).dash_array(&[px(5.), px(4.)]);
                let at = y(i32::from(value));
                guide.move_to(point(left, at));
                guide.line_to(point(left + width, at));
                path(window, guide, color);
            }
            for &(time, level, _) in &self.readings {
                dot(
                    window,
                    point(x(time), y(i32::from(level))),
                    1.4,
                    (RAW << 8) | 0xb0,
                );
            }
        }
        if has_segments {
            path(window, line, TRACE);
        }
        if self.live
            && let Some(last) = self.readings.last()
            && self.end - last.0 <= GAP_MS
        {
            let p = filtered(last);
            if !spark {
                dot(window, p, 6., (TRACE << 8) | 0x24);
                dot(window, p, 3.9, 0xffffffff);
            }
            dot(window, p, if spark { 2. } else { 2.7 }, (TRACE << 8) | 0xff);
        }
    }
}

fn legend(text: String, color: u32, compact: bool) -> impl IntoElement {
    let mark = match color {
        RAW => div().size(px(5.)).rounded_full().bg(rgb(color)),
        TRACE => div().w(px(14.)).h(px(2.)).rounded_full().bg(rgb(color)),
        _ => row()
            .gap(px(3.))
            .children((0..2).map(|_| div().w(px(6.)).h(px(1.5)).bg(rgb(color)))),
    };
    row()
        .gap(px(5.))
        .child(mark)
        .child(label(text, if compact { 11. } else { 12. }, MUTED))
}

pub(super) fn sparkline(state: &Snapshot) -> impl IntoElement {
    let plot = (state.monitoring && !state.paused).then(|| Plot::new(state, Style::Sparkline));
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if let Some(plot) = plot {
                plot.paint(bounds, window);
            }
        },
    )
    .w(px(115.))
    .h(px(25.))
    .flex_none()
}

pub(super) fn graph(state: &Snapshot, compact: bool) -> impl IntoElement {
    let plot = Plot::new(state, if compact { Style::Compact } else { Style::Full });
    let empty = plot.readings.is_empty();
    let labels = plot.labels;
    let grid = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| plot.paint(bounds, window),
    )
    .size_full();
    let title = row()
        .justify_between()
        .flex_none()
        .child(
            row()
                .gap(px(7.))
                .child(
                    label("信号趋势", if compact { 13. } else { 15. }, 0x202124)
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(label("dBm", 11., MUTED).font_family("Segoe UI").mt(px(2.))),
        )
        .child(
            row()
                .gap(px(if compact { 9. } else { 14. }))
                .child(legend("平滑".into(), TRACE, compact))
                .child(legend("原始".into(), RAW, compact))
                .child(legend(format!("返回 {}", state.near), RETURN, compact))
                .child(legend(format!("离开 {}", state.weak), DEPART, compact)),
        );
    let values = div()
        .flex()
        .flex_col()
        .h_full()
        .justify_between()
        .w(px(30.))
        .items_end()
        .children(
            labels
                .into_iter()
                .step_by(if compact { 2 } else { 1 })
                .map(|value| {
                    label(value.to_string(), 11., MUTED)
                        .font_family("Segoe UI")
                        .line_height(px(16.))
                }),
        );
    let area = div()
        .flex()
        .flex_1()
        .h_full()
        .relative()
        .child(grid)
        .when(empty, |d| {
            let message = if state.paused {
                "检测已暂停"
            } else if !state.monitoring {
                "等待恢复监听"
            } else {
                "等待蓝牙采样"
            };
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(
                        label(message, 12., MUTED)
                            .bg(rgb(0xffffff))
                            .px(px(10.))
                            .py(px(4.)),
                    ),
            )
        });
    let timeline = div()
        .relative()
        .ml(px(38.))
        .mr(px(RIGHT_PAD))
        .h(px(16.))
        .flex_none()
        .child(label("2 分钟前", 11., MUTED).absolute().left_0())
        .children(
            [(0.25, "90 秒"), (0.5, "60 秒"), (0.75, "30 秒")].map(|(p, text)| {
                label(text, 11., MUTED)
                    .absolute()
                    .left(relative(p))
                    .ml(px(-24.))
                    .w(px(48.))
                    .text_center()
            }),
        )
        .child(
            label(if state.paused { "暂停时" } else { "现在" }, 11., MUTED)
                .absolute()
                .right_0(),
        );
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(px(if compact { 2. } else { 5. }))
        .child(title)
        .child(
            row()
                .flex_1()
                .min_h_0()
                .gap(px(8.))
                .child(values)
                .child(area),
        )
        .when(!compact, |d| d.child(timeline))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_centre_and_coarse_steps_avoid_rescaling_under_normal_noise() {
        let regular = ticks(&[], -65, -80);
        assert_eq!(regular, [-50, -60, -70, -80, -90]);
        assert_eq!(regular, ticks(&[(1, -53, -55), (2, -87, -84)], -65, -80));
        let wide = ticks(&[(1, -48, -55), (2, -95, -84)], -65, -80);
        assert_eq!(wide, [-40, -55, -70, -85, -100]);
    }

    #[test]
    fn scale_covers_strong_weak_raw_smoothed_and_manual_thresholds() {
        for &(near, weak) in &[(-40, -100), (-95, -100), (-65, -80), (-48, -56)] {
            for &(raw, smooth) in &[(-120, -63), (-73, -120), (-20, -51), (-65, -20), (-63, -64)] {
                let ticks = ticks(&[(0, raw, smooth)], near, weak);
                for value in [raw, smooth, near, weak] {
                    assert!((ticks[4] + 2..=ticks[0] - 2).contains(&i32::from(value)));
                }
                for pair in ticks.windows(2) {
                    assert_eq!(pair[0] - pair[1], ticks[0] - ticks[1]);
                }
            }
        }
    }

    #[test]
    fn window_excludes_future_and_late_packets_and_breaks_at_gaps() {
        let history = [0, 10, 6010, 6009, 6010, 12011, 120010, 120011].map(|t| (t, -61, -59));
        let shown = visible(&history, 120010);
        let sections: Vec<_> = shown.chunk_by(connected).map(|r| r.len()).collect();
        assert_eq!(sections, [2, 1, 1]);
        assert_eq!(shown[0].0, 10);
        assert_eq!(shown[3].0, 120010);
        assert!(visible(&history, 250000).is_empty());
    }
}
