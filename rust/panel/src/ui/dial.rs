use super::*;
use gpui::{Bounds, PathBuilder, Pixels, canvas, point, rgba};

/// The readout uses a fixed scale. The history below can change scale
/// independently when a very weak reading appears.
fn proportion(value: i16) -> f32 {
    ((f32::from(value) + 120.) / 100.).clamp(0., 1.)
}
fn signal_art(b: Bounds<Pixels>, w: &mut Window, value: Option<i16>, muted: bool, extension: f32) {
    let h = f32::from(b.size.height);
    let width = f32::from(b.size.width);
    if h < 10. || width < 10. {
        return;
    }
    let radius = h * 0.394;
    let x = (width + extension) * 0.5;
    let y = h * 0.5;
    let pos = |u: f32, v: f32| point(b.origin.x + px(u), b.origin.y + px(v));
    let polar = |a: f32, r: f32| pos(x + r * a.to_radians().cos(), y + r * a.to_radians().sin());
    let draw = |w: &mut Window, line: PathBuilder, color: u32| {
        if let Ok(p) = line.build() {
            w.paint_path(p, rgba(color));
        }
    };
    // Fine contour lines behind the dial. Their shape is decorative and
    // deliberately independent of the number of BLE advertisements.
    for side in [-1., 1.] {
        for i in 0..13 {
            let f = i as f32 / 12.;
            let mut wave = PathBuilder::stroke(px(0.8));
            for j in 0..=52 {
                let t = j as f32 / 52.;
                let extent = if side < 0. { x } else { width - x };
                let dx = (radius + 9.) + (extent - radius - 9.) * t;
                let dy = (f - 0.5) * h * (0.38 - 0.19 * t)
                    + h * (0.13 * (t * 6.2 + f * 2.45 + side).sin()
                        + 0.06 * (t * 9.2 + side).cos());
                let p = pos(x + dx * side, y + dy);
                if j == 0 {
                    wave.move_to(p)
                } else {
                    wave.line_to(p)
                }
            }
            if let Ok(p) = wave.build() {
                w.paint_path(
                    p,
                    gpui::linear_gradient(
                        if side < 0. { 90. } else { 270. },
                        gpui::linear_color_stop(rgba(0x9ef5d800), 0.),
                        gpui::linear_color_stop(
                            rgba(if muted { 0xc2d9e224 } else { 0x9ef5d837 }),
                            0.86,
                        ),
                    ),
                );
            }
        }
    }
    let arc = |start: f32, span: f32, r: f32, thick: f32| {
        let mut l = PathBuilder::stroke(px(thick));
        l.move_to(polar(start, r));
        for j in 1..=110 {
            l.line_to(polar(start + span * j as f32 / 110., r));
        }
        l
    };
    draw(w, arc(0., 360., radius + 9., 0.9), 0xb7fff137);
    let a = 134.;
    let span = 272.;
    draw(w, arc(a, span, radius, 3.), 0xd4fffa3a);
    let mut ticks = PathBuilder::stroke(px(1.));
    for i in 0..=40 {
        let deg = a + span * (i as f32) / 40.;
        ticks.move_to(polar(deg, radius - 4.));
        ticks.line_to(polar(deg, radius - if i % 5 == 0 { 9. } else { 6.5 }));
    }
    draw(w, ticks, 0xf0fff987);
    if let Some(dbm) = value {
        let length = span * proportion(dbm);
        let col = if muted { 0xe3e8e9ff } else { 0x81f1cfff };
        if length > 0. {
            draw(w, arc(a, length, radius, 7.), 0x81f1cf14);
            draw(w, arc(a, length, radius, 3.), col);
        }
        let p = polar(a + length, radius);
        for (size, c) in [(7., 0xa1ffe93a), (3.6, col), (2., 0xffffffff)] {
            let r = px(size);
            let rect = Bounds::new(point(p.x - r, p.y - r), gpui::size(r * 2., r * 2.));
            w.paint_quad(gpui::fill(rect, rgba(c)).corner_radii(r));
        }
    }
}
pub(super) fn meter(s: &crate::Snapshot, compact: bool, short: bool) -> Div {
    let muted = s.paused || !s.monitoring;
    let level = if muted { None } else { s.filtered };
    let raw = if muted { None } else { s.raw };
    let extension = if compact { 38. } else { 112. };
    let field = canvas(
        |_, _, _| (),
        move |bounds, _, w, _| signal_art(bounds, w, level, muted, extension),
    )
    .absolute()
    .left(px(-extension))
    .right_0()
    .top_0()
    .bottom_0();
    let font = if short {
        20.
    } else if compact {
        24.
    } else {
        31.
    };
    let width = if short {
        172.
    } else if compact {
        204.
    } else {
        272.
    };
    div()
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .flex_none()
        .w(px(width))
        .h_full()
        .child(field)
        .child(
            label(
                level.map_or_else(|| "—".to_string(), |v| v.to_string()),
                font,
                0xf7fffc,
            )
            .line_height(px(font + 2.))
            .font_family("Segoe UI")
            .font_weight(FontWeight::SEMIBOLD),
        )
        .child(label(
            if compact { "dBm" } else { "平滑 · dBm" },
            if short { 10. } else { 11. },
            0xb9dcd5,
        ))
        .when(!short, |d| {
            d.child(
                label(
                    raw.map_or_else(|| "原始 —".to_string(), |v| format!("原始 {v}")),
                    if compact { 10. } else { 11. },
                    0xd0ebe4,
                )
                .absolute()
                .bottom(px(if compact { 8. } else { 11. })),
            )
        })
}
#[test]
fn dial_scale_does_not_change_between_sessions() {
    assert_eq!(proportion(-127), 0.);
    assert_eq!(proportion(-70), 0.5);
    assert_eq!(proportion(-10), 1.);
}
