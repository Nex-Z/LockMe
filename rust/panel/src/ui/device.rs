use super::*;
use gpui::{
    Bounds, PathBuilder, Pixels, canvas, fill, linear_color_stop as stop, linear_gradient, point,
    rgba, size,
};

fn watch(name: &str) -> bool {
    name.contains("手表") || name.contains("手环") || name.to_ascii_lowercase().contains("watch")
}

#[test]
fn device_art_uses_common_wearable_name_hints() {
    assert!(watch("演示手表"));
    assert!(watch("SPORT Watch"));
    assert!(!watch("演示手机"));
}

// Vector device artwork. Its footprint scales with available height, independently of DPI.
fn paint(area: Bounds<Pixels>, w: &mut Window, wrist: bool, muted: bool) {
    let scale = f32::from(area.size.height) / 210.;
    if scale <= 0. {
        return;
    }
    let at = |x: f32, y: f32| {
        point(
            area.origin.x + area.size.width * 0.5 + px(x * scale),
            area.origin.y + area.size.height * 0.5 + px(y * scale),
        )
    };
    let rect = |x: f32, y: f32, width: f32, h: f32| {
        Bounds::new(at(x, y), size(px(width * scale), px(h * scale)))
    };
    let shade =
        |angle: f32, a: u32, b: u32| linear_gradient(angle, stop(rgba(a), 0.), stop(rgba(b), 1.));
    let block = |w: &mut Window, x: f32, y: f32, width: f32, height: f32, r: f32, c: u32| {
        w.paint_quad(fill(rect(x, y, width, height), rgba(c)).corner_radii(px(r * scale)));
    };
    let silver = shade(118., 0xe7e9efff, 0x787e89ff);
    // Soft, stationary radio field. No animation timer runs in the background.
    let shadow = |offset: f32, blur: f32, tint: u32| gpui::BoxShadow {
        color: rgba(tint).into(),
        offset: point(px(0.), px(offset * scale)),
        blur_radius: px(blur * scale),
        spread_radius: px(0.),
    };
    w.paint_shadows(
        rect(-65., -65., 130., 130.),
        px(65. * scale).into(),
        &[shadow(0., 44., if muted { 0x50608116 } else { 0x469fff4a })],
    );
    for (r, alpha) in [(61., 58), (84., 39), (104., 23)] {
        let mut ring = PathBuilder::stroke(px(scale));
        for i in 0..=112 {
            let a = i as f32 * std::f32::consts::TAU / 112.;
            let p = at(r * a.cos(), r * a.sin());
            if i == 0 {
                ring.move_to(p)
            } else {
                ring.line_to(p)
            }
        }
        if let Ok(path) = ring.build() {
            w.paint_path(
                path,
                rgba(if muted {
                    0x56607b10
                } else {
                    0x428aff00 | alpha
                }),
            );
        }
    }
    let (hw, hh, r) = if wrist {
        (48., 56., 25.)
    } else {
        (40., 80., 15.)
    };
    if wrist {
        w.paint_quad(
            fill(
                rect(-30., -87., 60., 174.),
                shade(90., 0x9aa5b5ff, 0xe7eefaff),
            )
            .corner_radii(px(14. * scale)),
        );
        w.paint_quad(fill(rect(hw - 4., -29., 9., 20.), silver).corner_radii(px(4. * scale)));
    } else {
        for (x, y, length) in [
            (-hw - 1., -45., 8.),
            (-hw - 1., -30., 14.),
            (-hw - 1., -13., 14.),
            (hw - 1., -24., 25.),
        ] {
            w.paint_quad(fill(rect(x, y, 2., length), silver).corner_radii(px(scale)));
        }
    }
    // Raised dark glass, a brushed edge and a narrow inner bezel.
    w.paint_shadows(
        rect(-hw, -hh, hw * 2., hh * 2.),
        px(r * scale).into(),
        &[shadow(7., 13., 0x1d365e40), shadow(2., 4., 0x14274f38)],
    );
    block(w, -hw, -hh, 2. * hw, 2. * hh, r, 0x323b4bff);
    w.paint_quad(
        fill(
            rect(-hw + 0.8, -hh + 0.8, 2. * hw - 1.6, 2. * hh - 1.6),
            silver,
        )
        .corner_radii(px((r - 0.8) * scale)),
    );
    block(
        w,
        -hw + 2.,
        -hh + 2.,
        2. * hw - 4.,
        2. * hh - 4.,
        r - 2.,
        0x161922ff,
    );
    let inset = if wrist { 6. } else { 4.4 };
    let (x, y, rad) = (hw - inset, hh - inset, r - inset);
    let glass = if muted {
        shade(165., 0xcbd2dfff, 0x646b80ff)
    } else {
        shade(155., 0x99eaffff, 0x0454eaff)
    };
    w.paint_quad(fill(rect(-x, -y, x * 2., y * 2.), glass).corner_radii(px(rad * scale)));
    // Sweeping layers terminate on the screen's rounded lower edge.
    for (h, curve, tilt, top, bottom) in [
        (-0.46, 0.36, -0.23, 0xcffbffcc, 0x2678ffe0),
        (-0.14, -0.18, 0.29, 0x2183fffc, 0x05279fff),
        (0.16, 0.14, -0.25, 0x0032bac0, 0x7050ffff),
        (0.3, 0.08, -0.22, 0x8de8ffdc, 0x4a6fffcc),
    ] {
        let mut layer = PathBuilder::fill();
        for i in 0..=32 {
            let t = i as f32 / 16. - 1.;
            let p = at(t * x, y * (h + curve * t * t + tilt * t));
            if i == 0 {
                layer.move_to(p)
            } else {
                layer.line_to(p)
            }
        }
        for j in 0..=1 {
            for k in 0..=12 {
                let a = (j as f32 + k as f32 / 12.) * std::f32::consts::FRAC_PI_2;
                layer.line_to(at(
                    (x - rad) * (1. - 2. * j as f32) + rad * a.cos(),
                    y - rad + rad * a.sin(),
                ));
            }
        }
        layer.close();
        if let Ok(p) = layer.build() {
            w.paint_path(
                p,
                if muted {
                    shade(145., 0x525d7830, 0x28345233)
                } else {
                    shade(145., top, bottom)
                },
            );
        }
    }
    if !wrist {
        block(w, -11.5, -y + 3., 23., 6.3, 3.15, 0x101520ff);
        block(w, 6., -y + 4.5, 3., 3., 1.5, 0x293856ff);
        block(w, -12., y - 5., 24., 1.7, 0.85, 0xffffffde);
    }
    let mut rune = PathBuilder::stroke(px(2.4 * scale));
    rune.move_to(at(-8., -8.));
    for (a, b) in [(8., 7.), (0., 14.), (0., -14.), (8., -7.), (-8., 8.)] {
        rune.line_to(at(a, b));
    }
    if let Ok(p) = rune.build() {
        w.paint_path(p, rgba(0xfffffff8));
    }
}

pub(super) fn illustration(s: &crate::Snapshot, height: f32) -> impl IntoElement {
    let wrist = watch(&s.device);
    let muted = s.paused || !s.monitoring || s.phase == "已离开";
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| paint(bounds, w, wrist, muted),
    )
    .w(px(height * 1.4))
    .h(px(height))
    .flex_none()
}
