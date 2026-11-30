// SPDX-License-Identifier: GPL-3.0-or-later
//! Pane frames and list rows: the shared list / centre / inspector shapes.

use crate::ui::icons::Icon;
use crate::ui::style::{self, Theme};

/// Which workspace pane a frame belongs to. The shell still owns the actual egui panel; this
/// widget owns its fill, edge and header so every editor gets the same shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneSide {
    List,
    Centre,
    Inspector,
}

impl PaneSide {
    /// The pane's separating edge.
    pub fn stroke(self, theme: Theme) -> egui::Stroke {
        match self {
            PaneSide::List => egui::Stroke::new(1.0, theme.line),
            PaneSide::Centre => egui::Stroke::NONE,
            PaneSide::Inspector => egui::Stroke::new(1.0, theme.line),
        }
    }
}

/// A pane header, 36 points high, with an optional icon and caption.
pub fn pane_header(ui: &mut egui::Ui, icon: Option<Icon>, title: &str, caption: Option<&str>) {
    let theme = style::theme(ui.ctx());
    // The header takes the body's side padding, so its icon does not sit on the pane's edge.
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(style::SPACE_3 as i8, 0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(style::PANE_HEADER);
                if let Some(icon) = icon {
                    ui.label(icon.rich(style::ICON, theme.dim));
                }
                ui.label(egui::RichText::new(title).strong().size(style::HEADING));
                if let Some(caption) = caption {
                    ui.label(egui::RichText::new(caption).small().color(theme.mute));
                }
            });
        });
    ui.separator();
}

/// A themed pane with its header and a padded body. Returns the body's answer.
pub fn pane<R>(
    ui: &mut egui::Ui,
    side: PaneSide,
    icon: Option<Icon>,
    title: &str,
    caption: Option<&str>,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let theme = style::theme(ui.ctx());
    egui::Frame::NONE
        .fill(theme.bg1)
        .stroke(side.stroke(theme))
        .show(ui, |ui| {
            pane_header(ui, icon, title, caption);
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(
                    style::SPACE_3 as i8,
                    style::SPACE_3 as i8,
                ))
                .show(ui, body)
        })
        .inner
        .inner
}

/// One list row's content. A thumbnail and subtitle make it a 44-point row; otherwise it is 30.
#[derive(Clone, Copy, Debug)]
pub struct ListRow<'a> {
    pub icon: Option<Icon>,
    pub thumbnail: Option<egui::TextureId>,
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub selected: bool,
    pub badge: Option<(&'a str, crate::ui::widgets::BadgeTone)>,
    pub tooltip: Option<&'a str>,
}

impl<'a> ListRow<'a> {
    /// A plain text row.
    pub fn new(title: &'a str) -> Self {
        Self {
            icon: None,
            thumbnail: None,
            title,
            subtitle: None,
            selected: false,
            badge: None,
            tooltip: None,
        }
    }

    /// The row height the content asks for.
    pub fn height(self) -> f32 {
        if self.thumbnail.is_some() || self.subtitle.is_some() {
            style::ROW_THUMB
        } else {
            style::ROW
        }
    }
}

/// Draw a selectable list row with the shared hover, selection bar, thumbnail and subtitle.
pub fn list_row(ui: &mut egui::Ui, id: egui::Id, row: ListRow<'_>) -> egui::Response {
    let theme = style::theme(ui.ctx());
    let height = row.height();
    let (_auto_id, rect) = ui.allocate_space(egui::vec2(ui.available_width(), height));
    let response = ui.interact(rect, id, egui::Sense::click());
    if row.selected || response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(style::RADIUS_ROW),
            if row.selected {
                theme.accent_bg
            } else {
                theme.bg2
            },
        );
    }
    if row.selected {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(2.0, height)),
            egui::CornerRadius::ZERO,
            theme.accent,
        );
    }
    let mut content = rect.shrink2(egui::vec2(style::SPACE_2, 2.0));
    // The badge has a column of its own at the right edge, taken before the text is laid out: a
    // long title ends in an ellipsis in front of it instead of running under it.
    if let Some((text, tone)) = row.badge {
        let width = ui
            .painter()
            .layout_no_wrap(
                text.to_owned(),
                egui::FontId::proportional(style::SMALL),
                theme.text,
            )
            .size()
            .x
            + 2.0 * style::BADGE_PADDING;
        let column = egui::Rect::from_min_max(
            egui::pos2(content.right() - width, content.top()),
            content.max,
        );
        let mut badge_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(column)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        crate::ui::widgets::badge(&mut badge_ui, tone, text);
        content.max.x = column.left() - style::SPACE_2;
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content));
    child.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = style::SPACE_2;
        if let Some(texture) = row.thumbnail {
            ui.add(
                egui::Image::new((texture, egui::vec2(style::THUMB, style::THUMB)))
                    .corner_radius(egui::CornerRadius::same(style::RADIUS_ROW)),
            );
        } else if let Some(icon) = row.icon {
            ui.label(icon.rich(
                style::ICON,
                if row.selected {
                    theme.accent
                } else {
                    theme.dim
                },
            ));
        }
        ui.vertical(|ui| {
            if row.subtitle.is_some() {
                ui.spacing_mut().item_spacing.y = 0.0;
            }
            ui.add(
                egui::Label::new(egui::RichText::new(row.title).color(if row.selected {
                    theme.accent
                } else {
                    theme.text
                }))
                // The row is the click target and has the tooltip: the text takes neither.
                .selectable(false)
                .truncate(),
            );
            if let Some(subtitle) = row.subtitle {
                ui.add(
                    egui::Label::new(egui::RichText::new(subtitle).small().color(theme.mute))
                        .selectable(false)
                        .truncate(),
                );
            }
        });
    });
    if let Some(tooltip) = row.tooltip {
        response.on_hover_text(tooltip)
    } else {
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rows_badge_keeps_its_width_under_a_long_title() {
        // The badge is right-aligned and the title truncates: a long file name must not squeeze
        // the badge out of the row (the script tree's "override"/"overridden" rows).
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(240.0);
            list_row(
                ui,
                egui::Id::unique("row-with-badge"),
                ListRow {
                    badge: Some(("overridden", crate::ui::widgets::BadgeTone::Blue)),
                    ..ListRow::new("BenchCam_Greyfell_City_Still.lua")
                },
            );
        });
        let pills: Vec<egui::Rect> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.fill == style::EMBER_FORGE.blue_bg => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(pills.len(), 1, "the badge pill is painted once");
        let pill = pills[0];
        assert!(
            pill.width() > 40.0,
            "the badge is squeezed to {pill:?} by the long title"
        );
        // Nor does the text run into it: every glyph row ends in front of the pill.
        for clipped in &output.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                if text.galley.text() != "overridden" {
                    let bounds = text.visual_bounding_rect();
                    assert!(
                        bounds.right() <= pill.left() || !bounds.intersects(pill),
                        "{:?} at {bounds:?} runs under the badge {pill:?}",
                        text.galley.text()
                    );
                }
            }
        }
        output.textures_delta.clear();
    }

    #[test]
    fn a_thumbnail_or_subtitle_asks_for_the_tall_row() {
        assert_eq!(ListRow::new("Map").height(), style::ROW);
        assert_eq!(
            ListRow {
                thumbnail: Some(egui::TextureId::default()),
                ..ListRow::new("Map")
            }
            .height(),
            style::ROW_THUMB
        );
        assert_eq!(
            ListRow {
                subtitle: Some("campaign"),
                ..ListRow::new("Map")
            }
            .height(),
            style::ROW_THUMB
        );
    }

    #[test]
    fn only_the_side_panes_have_an_edge() {
        let t = style::EMBER_FORGE;
        assert_eq!(PaneSide::Centre.stroke(t), egui::Stroke::NONE);
        assert_eq!(PaneSide::List.stroke(t).color, t.line);
        assert_eq!(PaneSide::Inspector.stroke(t).color, t.line);
    }

    #[test]
    fn a_pane_draws_its_header_and_runs_its_body() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let answer = pane(
                ui,
                PaneSide::Inspector,
                Some(Icon::Info),
                "Inspector",
                None,
                |ui| {
                    ui.label("one value");
                    42
                },
            );
            assert_eq!(answer, 42);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    }
}
