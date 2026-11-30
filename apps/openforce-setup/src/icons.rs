// SPDX-License-Identifier: GPL-3.0-or-later
//! Small icon buttons drawn with the painter (a folder, a trash can, a reload circle).
//!
//! They are shapes, not font glyphs: the bundled fonts carry no symbol for them, and a glyph
//! missing from a font is drawn as an empty box.

use egui::{pos2, vec2, Color32, Pos2, Response, Sense, Shape, Stroke, Ui};

/// Which picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Folder,
    Trash,
    Reload,
}

/// An icon button of 26 x 22 points. `tip` shows on hover (and says why when disabled).
pub fn button(ui: &mut Ui, icon: Icon, enabled: bool, tip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(26.0, 22.0), Sense::click());
    let response = if enabled {
        response
    } else {
        response.on_disabled_hover_text(tip)
    };
    let response = if enabled {
        response.on_hover_text(tip)
    } else {
        response
    };
    let visuals = ui.visuals();
    let style = if !enabled {
        visuals.widgets.noninteractive
    } else if response.is_pointer_button_down_on() {
        visuals.widgets.active
    } else if response.hovered() {
        visuals.widgets.hovered
    } else {
        visuals.widgets.inactive
    };
    let ink = if enabled {
        style.fg_stroke.color
    } else {
        visuals.weak_text_color()
    };
    ui.painter().rect(
        rect,
        style.corner_radius,
        style.weak_bg_fill,
        style.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let stroke = Stroke::new(1.5, ink);
    let c = rect.center();
    let at = |dx: f32, dy: f32| pos2(c.x + dx, c.y + dy);
    let painter = ui.painter();
    match icon {
        Icon::Folder => {
            // The tab, then the body.
            let outline = vec![
                at(-8.0, 5.0),
                at(-8.0, -5.0),
                at(-3.0, -5.0),
                at(-1.0, -3.0),
                at(7.0, -3.0),
                at(7.0, 5.0),
                at(-8.0, 5.0),
            ];
            painter.add(Shape::line(outline, stroke));
            painter.line_segment([at(-8.0, -1.0), at(7.0, -1.0)], Stroke::new(1.0, ink));
        }
        Icon::Trash => {
            // The lid and its handle, the body, the slats.
            painter.line_segment([at(-7.0, -5.0), at(7.0, -5.0)], stroke);
            painter.line_segment([at(-2.5, -5.0), at(-2.5, -7.5)], stroke);
            painter.line_segment([at(2.5, -5.0), at(2.5, -7.5)], stroke);
            painter.line_segment([at(-2.5, -7.5), at(2.5, -7.5)], stroke);
            painter.add(Shape::line(
                vec![at(-5.5, -3.0), at(-4.5, 7.0), at(4.5, 7.0), at(5.5, -3.0)],
                stroke,
            ));
            for x in [-1.8_f32, 0.0, 1.8] {
                painter.line_segment([at(x, -1.0), at(x * 0.9, 5.0)], Stroke::new(1.0, ink));
            }
        }
        Icon::Reload => {
            // Three quarters of a circle, and an arrow head at its open end.
            let radius = 7.0_f32;
            let start = -0.6_f32;
            let sweep = std::f32::consts::TAU * 0.78;
            let steps = 22;
            let points: Vec<Pos2> = (0..=steps)
                .map(|i| {
                    let a = start + sweep * i as f32 / steps as f32;
                    at(radius * a.cos(), radius * a.sin())
                })
                .collect();
            let end = *points.last().unwrap_or(&c);
            painter.add(Shape::line(points, stroke));
            let a = start + sweep;
            // The tangent of the arc at its end, and its normal.
            let tangent = vec2(-a.sin(), a.cos());
            let normal = vec2(a.cos(), a.sin());
            let tip = end + tangent * 4.5;
            painter.add(Shape::convex_polygon(
                vec![end + normal * 3.5, end - normal * 3.5, tip],
                ink,
                Stroke::NONE,
            ));
        }
    }
    let _ = Color32::WHITE;
    response
}
