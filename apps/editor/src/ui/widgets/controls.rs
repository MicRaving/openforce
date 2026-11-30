// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's common controls: one button dialect, segmented choices, tabs, chips and badges.

use crate::ui::icons::Icon;
use crate::ui::style::{self, Theme};

/// The four button roles. Amber is the only primary/changed colour; red means danger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonKind {
    #[default]
    Default,
    Primary,
    Ghost,
    Danger,
}

/// A button with an optional named icon. `tooltip` is always attached, including when disabled.
pub fn button(
    ui: &mut egui::Ui,
    kind: ButtonKind,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    let theme = style::theme(ui.ctx());
    let text = match icon {
        Some(icon) if label.is_empty() => icon.glyph().to_string(),
        Some(icon) => format!("{}  {label}", icon.glyph()),
        None => label.to_owned(),
    };
    let mut button = egui::Button::new(egui::RichText::new(&text).size(style::BUTTON).color(
        match kind {
            ButtonKind::Primary => theme.on_accent,
            ButtonKind::Ghost => theme.dim,
            ButtonKind::Danger => theme.error,
            _ => theme.text,
        },
    ))
    .min_size(egui::vec2(0.0, style::CONTROL))
    .corner_radius(egui::CornerRadius::same(style::RADIUS));
    match kind {
        ButtonKind::Default => {}
        ButtonKind::Primary => {
            button = button
                .fill(theme.accent)
                .stroke(egui::Stroke::new(1.0, theme.accent));
        }
        ButtonKind::Ghost => {
            button = button.frame_when_inactive(false);
        }
        ButtonKind::Danger => {}
    }
    let response = ui.add_enabled(enabled, button);
    if enabled {
        response.on_hover_text(tooltip)
    } else {
        response.on_disabled_hover_text(tooltip)
    }
}

/// The editor's single-line input. egui top-aligns a `TextEdit`'s text, so in a control taller
/// than its line (the theme's 30 points) the text sat about 4 points high; this one centres it.
/// Every single-line input is made here (round25).
pub fn line_edit(text: &mut dyn egui::TextBuffer) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER)
}

/// An icon-only button. A tooltip is mandatory: it names the action and, where relevant, its key.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tooltip: &str, enabled: bool) -> egui::Response {
    let theme = style::theme(ui.ctx());
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(icon.rich(style::ICON, theme.dim))
            .min_size(egui::vec2(style::CONTROL_SMALL, style::CONTROL_SMALL))
            .corner_radius(egui::CornerRadius::same(style::RADIUS)),
    );
    if enabled {
        response.on_hover_text(tooltip)
    } else {
        response.on_disabled_hover_text(tooltip)
    }
}

/// The semantic colour pair of a badge.
pub fn badge_colors(tone: BadgeTone, theme: Theme) -> (egui::Color32, egui::Color32) {
    match tone {
        BadgeTone::Neutral => (theme.bg3, theme.dim),
        BadgeTone::Accent => (theme.accent_bg, theme.accent),
        BadgeTone::Blue => (theme.blue_bg, theme.blue),
        BadgeTone::Ok => (theme.ok_bg, theme.ok),
        BadgeTone::Warn => (theme.warn_bg, theme.warn),
        BadgeTone::Error => (theme.error_bg, theme.error),
    }
}

/// What a badge says: neutral, changed, informational, successful, warning or error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Accent,
    Blue,
    Ok,
    Warn,
    Error,
}

/// A compact rounded status label.
pub fn badge(ui: &mut egui::Ui, tone: BadgeTone, text: &str) -> egui::Response {
    let theme = style::theme(ui.ctx());
    let (fill, color) = badge_colors(tone, theme);
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(style::SMALL),
        color,
    );
    let width = galley.size().x + 2.0 * style::BADGE_PADDING;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, style::BADGE_HEIGHT), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(style::RADIUS_PILL), fill);
    ui.painter().galley(
        rect.min
            + egui::vec2(
                style::BADGE_PADDING,
                (rect.height() - galley.size().y) * 0.5,
            ),
        galley,
        color,
    );
    response
}

/// A joined row of choices. Returns the newly chosen value, if any.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    selected: &mut T,
    items: &[T],
    label: impl Fn(T) -> String,
) -> Option<T> {
    let theme = style::theme(ui.ctx());
    let mut chosen = None;
    ui.scope_builder(egui::UiBuilder::new(), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (index, item) in items.iter().copied().enumerate() {
            let active = item == *selected;
            let mut stroke = egui::Stroke::new(1.0, theme.line_strong);
            if index + 1 < items.len() {
                // The shared edge is drawn once, between this choice and the next.
                stroke = egui::Stroke::NONE;
            }
            let response = ui.add(
                egui::Button::new(egui::RichText::new(label(item)).color(if active {
                    theme.accent
                } else {
                    theme.dim
                }))
                .fill(if active { theme.accent_bg } else { theme.bg2 })
                .stroke(stroke)
                .corner_radius(egui::CornerRadius::same(style::RADIUS))
                .min_size(egui::vec2(0.0, style::SEGMENT_HEIGHT)),
            );
            if response.clicked() && !active {
                *selected = item;
                chosen = Some(item);
            }
            if index + 1 < items.len() {
                let x = response.rect.right();
                ui.painter().line_segment(
                    [
                        egui::pos2(x, response.rect.top()),
                        egui::pos2(x, response.rect.bottom()),
                    ],
                    egui::Stroke::new(1.0, theme.line_strong),
                );
            }
        }
    });
    chosen
}

/// One tab in a [`tabs`] row.
#[derive(Clone, Copy, Debug)]
pub struct TabItem<T> {
    pub value: T,
    pub label: &'static str,
    pub icon: Option<Icon>,
    pub tooltip: Option<&'static str>,
    /// How many entries the tab holds, shown dimmed after its word.
    pub count: Option<usize>,
}

/// An underlined tab row that continues on a second line when its column is too narrow for one:
/// a tab never runs past the column's edge. Returns the newly chosen value, if any.
pub fn tabs<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    selected: &mut T,
    items: &[TabItem<T>],
) -> Option<T> {
    let theme = style::theme(ui.ctx());
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for item in items {
            let active = item.value == *selected;
            let prefix = item
                .icon
                .map(|icon| format!("{}  ", icon.glyph()))
                .unwrap_or_default();
            let mut words = egui::text::LayoutJob::default();
            let font = egui::TextStyle::Button.resolve(ui.style());
            words.append(
                &format!("{prefix}{}", item.label),
                0.0,
                egui::TextFormat::simple(font, if active { theme.text } else { theme.dim }),
            );
            if let Some(count) = item.count {
                words.append(
                    &count.to_string(),
                    style::SPACE_2,
                    egui::TextFormat::simple(egui::FontId::proportional(style::SMALL), theme.mute),
                );
            }
            let response = ui.add(
                egui::Button::new(words)
                    .fill(theme.transparent)
                    .stroke(egui::Stroke::NONE)
                    .min_size(egui::vec2(0.0, style::TAB_HEIGHT)),
            );
            let response = if let Some(tip) = item.tooltip {
                response.on_hover_text(tip)
            } else {
                response
            };
            if active {
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        response.rect.min + egui::vec2(8.0, response.rect.height() - 2.0),
                        response.rect.max - egui::vec2(8.0, 0.0),
                    ),
                    egui::CornerRadius::ZERO,
                    theme.accent,
                );
            }
            if response.clicked() && !active {
                *selected = item.value;
                chosen = Some(item.value);
            }
        }
    });
    chosen
}

/// A small selectable filter chip.
pub fn chip(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let theme = style::theme(ui.ctx());
    ui.add(
        egui::Button::new(
            egui::RichText::new(label)
                .size(style::SMALL)
                .color(if selected { theme.accent } else { theme.dim }),
        )
        .fill(if selected { theme.accent_bg } else { theme.bg2 })
        .stroke(egui::Stroke::new(
            1.0,
            if selected {
                theme.accent_dark
            } else {
                theme.line
            },
        ))
        .corner_radius(egui::CornerRadius::same(style::RADIUS_PILL))
        .min_size(egui::vec2(0.0, style::CHIP_HEIGHT)),
    )
}

/// The editor's 30 × 16 switch. Returns whether the value changed.
pub fn toggle(ui: &mut egui::Ui, value: &mut bool, tooltip: &str) -> egui::Response {
    let theme = style::theme(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(style::TOGGLE_WIDTH, style::TOGGLE_HEIGHT),
        egui::Sense::click(),
    );
    let center = rect.center();
    let fill = if *value { theme.accent_dark } else { theme.bg4 };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(style::TOGGLE_RADIUS), fill);
    let knob = center
        + egui::vec2(
            if *value {
                style::TOGGLE_TRAVEL
            } else {
                -style::TOGGLE_TRAVEL
            },
            0.0,
        );
    ui.painter().circle_filled(
        knob,
        style::TOGGLE_KNOB,
        if *value { theme.accent } else { theme.dim },
    );
    if response.clicked() {
        *value = !*value;
    }
    response.on_hover_text(tooltip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame<R>(ctx: &egui::Context, body: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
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
        answer
    }

    #[test]
    fn every_badge_tone_has_a_distinct_foreground() {
        let tones = [
            BadgeTone::Neutral,
            BadgeTone::Accent,
            BadgeTone::Blue,
            BadgeTone::Ok,
            BadgeTone::Warn,
            BadgeTone::Error,
        ];
        let colors: Vec<_> = tones
            .into_iter()
            .map(|tone| badge_colors(tone, style::EMBER_FORGE).1)
            .collect();
        for (index, color) in colors.iter().enumerate() {
            assert!(!colors[..index].contains(color));
        }
    }

    #[test]
    fn segmented_and_tabs_keep_the_current_value_without_a_click() {
        let ctx = egui::Context::default();
        let answer = frame(&ctx, |ui| {
            let mut segment = 1;
            let a = segmented(ui, &mut segment, &[0, 1, 2], |value| value.to_string());
            let mut tab = 1;
            let b = tabs(
                ui,
                &mut tab,
                &[
                    TabItem {
                        value: 0,
                        label: "One",
                        icon: None,
                        tooltip: None,
                        count: None,
                    },
                    TabItem {
                        value: 1,
                        label: "Two",
                        icon: Some(Icon::Book),
                        tooltip: Some("the second tab"),
                        count: Some(2),
                    },
                ],
            );
            (a, segment, b, tab)
        });
        assert_eq!(answer, Some((None, 1, None, 1)));
    }

    #[test]
    fn the_toggle_draws_and_flips_only_on_a_click() {
        let ctx = egui::Context::default();
        let answer = frame(&ctx, |ui| {
            let mut on = false;
            let response = toggle(ui, &mut on, "turn it on");
            (on, response.rect.size())
        });
        assert_eq!(
            answer,
            Some((false, egui::vec2(style::TOGGLE_WIDTH, style::TOGGLE_HEIGHT)))
        );
    }

    #[test]
    fn named_icon_buttons_draw_enabled_and_disabled() {
        let ctx = egui::Context::default();
        let answer = frame(&ctx, |ui| {
            let save = button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Save),
                "Save",
                true,
                "save",
            );
            let undo = icon_button(ui, Icon::Undo, "nothing to undo", false);
            (save.rect.width(), undo.rect.width())
        });
        assert!(answer.is_some_and(|(save, undo)| save > 0.0 && undo > 0.0));
    }
}
