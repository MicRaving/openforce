// SPDX-License-Identifier: GPL-3.0-or-later
//! The side bars and the collapsible categories inside them.
//!
//! The shell owns every bar: [`side_bar`] is the left or the right frame (resizable, and the user
//! drags its edge in to fold it away — `egui::Panel::show_collapsible`), and [`category`] is one
//! heading of the right bar that opens and closes. The bar's content is a free function the
//! caller passes in, exactly as the design's contract asks.

use crate::ui::style;
use crate::ui::widgets::PaneSide;

/// Which side of the window a bar is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    fn id(self) -> &'static str {
        match self {
            Side::Left => "left-bar",
            Side::Right => "right-bar",
        }
    }

    /// The width a modeller's first frame gives the bar, points.
    pub fn default_width(self) -> f32 {
        match self {
            Side::Left => 270.0,
            Side::Right => 310.0,
        }
    }

    fn width_range(self) -> std::ops::RangeInclusive<f32> {
        match self {
            Side::Left => 200.0..=520.0,
            Side::Right => 220.0..=560.0,
        }
    }
}

/// Whether the two bars are open (a folded bar keeps a grab handle at its edge).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bars {
    pub left: bool,
    pub right: bool,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            left: true,
            right: true,
        }
    }
}

/// Draw one side bar; `false` when the user has folded it away this frame.
pub fn side_bar(
    ui: &mut egui::Ui,
    side: Side,
    open: &mut bool,
    body: impl FnOnce(&mut egui::Ui),
) -> bool {
    let theme = style::EMBER_FORGE;
    let pane_side = match side {
        Side::Left => PaneSide::List,
        Side::Right => PaneSide::Inspector,
    };
    let panel = match side {
        Side::Left => egui::Panel::left(side.id()),
        Side::Right => egui::Panel::right(side.id()),
    }
    .frame(
        egui::Frame::NONE
            .fill(theme.bg1)
            .stroke(pane_side.stroke(theme))
            .inner_margin(egui::Margin::symmetric(8, 6)),
    )
    .resizable(true)
    .default_size(side.default_width())
    .size_range(side.width_range());
    panel.show_collapsible(ui, open, body).is_some()
}

/// One collapsible category of a side bar (the inspector's "Map", a list's "Buildings", …).
///
/// The open state lives in egui's memory under `id`, so a lead's swap of the body keeps the
/// author's open/closed choice. `true` draws it open the first time.
pub fn category<R>(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    open_first_time: bool,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    let heading = egui::RichText::new(title).strong().size(style::HEADING);
    egui::CollapsingHeader::new(heading)
        .id_salt(id)
        .default_open(open_first_time)
        .show(ui, body)
        .body_returned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame<R>(
        ctx: &egui::Context,
        body: impl FnOnce(&mut egui::Ui) -> R,
    ) -> (egui::FullOutput, Option<R>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..egui::RawInput::default()
        };
        // One pass is enough here (the body does not depend on a layout it changed).
        let mut body = Some(body);
        let mut answer = None;
        let mut output = ctx.run_pass(input, |ctx| {
            style::apply(ctx);
            ctx.root_ui(|ui| {
                if let Some(body) = body.take() {
                    answer = Some(body(ui));
                }
            });
        });
        output.textures_delta.clear();
        (output, answer)
    }

    #[test]
    fn a_bar_draws_its_content_and_returns_it() {
        let ctx = egui::Context::default();
        let mut open = true;
        let (output, answer) = frame(&ctx, |ui| {
            let mut drawn = false;
            side_bar(ui, Side::Left, &mut open, |ui| {
                style::slot_title(ui, "Minimap");
                drawn = true;
            });
            drawn
        });
        assert!(!output.shapes.is_empty());
        assert_eq!(answer, Some(true), "the bar's body ran");
        assert!(open, "nothing folded the bar");
    }

    #[test]
    fn a_folded_bar_draws_nothing() {
        let ctx = egui::Context::default();
        let mut open = false;
        let (_, answer) = frame(&ctx, |ui| {
            side_bar(ui, Side::Right, &mut open, |ui| {
                ui.label("never");
            })
        });
        assert_eq!(answer, Some(false), "a folded bar draws no content");
    }

    #[test]
    fn a_category_runs_its_body_and_passes_the_answer_back() {
        let ctx = egui::Context::default();
        let (_, answer) = frame(&ctx, |ui| {
            category(ui, "map-settings", "Map", true, |ui| {
                ui.label("Height brush");
                42
            })
        });
        assert_eq!(answer, Some(Some(42)));
    }

    #[test]
    fn the_two_bars_are_open_by_default_and_keep_their_own_flag() {
        let mut bars = Bars::default();
        assert!(bars.left && bars.right);
        bars.left = false;
        assert!(!bars.left);
        assert!(bars.right);
        assert!(Side::Left.default_width() > 0.0 && Side::Right.default_width() > 0.0);
    }
}
