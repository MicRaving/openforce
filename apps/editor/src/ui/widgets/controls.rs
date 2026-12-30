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

/// A count with its pluralised word: `plural(1, "file", "files")` reads "1 file", `plural(3, …)`
/// reads "3 files" — instead of the machine-made "3 file(s)" (EDAUD-36).
pub fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

/// Just the word's ending: `format!("{n} file{}", n, plural_suffix(n))` reads "1 file" and
/// "3 files" (EDAUD-36). For the words whose plural is not an s, use [`plural`].
pub fn plural_suffix(count: impl TryInto<usize>) -> &'static str {
    match count.try_into() {
        Ok(1) => "",
        _ => "s",
    }
}

/// The es ending: `format!("{n} mesh{}", n, plural_es(n))` reads "1 mesh" and "3 meshes".
pub fn plural_es(count: impl TryInto<usize>) -> &'static str {
    match count.try_into() {
        Ok(1) => "",
        _ => "es",
    }
}

/// The one orientation row every editor section opens with (EDAUD-39): the icon, the title, the
/// context words (what the section reads and from where), and the section's own actions on the
/// right.
pub fn section_header(
    ui: &mut egui::Ui,
    icon: Icon,
    title: &str,
    context: &str,
    actions: impl FnOnce(&mut egui::Ui),
) {
    let theme = style::theme(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(icon.rich(style::ICON, theme.accent));
        ui.label(egui::RichText::new(title).strong().size(style::HEADING));
        if !context.is_empty() {
            ui.label(egui::RichText::new(context).small().color(theme.mute));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
    });
}

/// The editor's one search field (EDAUD-13): the search icon, one hint wording, and a clear
/// button that shows only when there is text (EDAUD-14); Esc in the focused field clears it.
/// Filtering itself stays with the section; matching goes through [`search_matches`].
pub fn search_field(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    let theme = style::theme(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(Icon::Search.rich(style::ICON, theme.mute));
        let mut response = ui.add(line_edit(text).hint_text(hint));
        let escaped = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        let cleared = !text.is_empty()
            && (icon_button(ui, Icon::Close, "clear the search", true).clicked() || escaped);
        if cleared {
            text.clear();
            // Callers that filter only on `changed()` (the catalogue palette) must see a clear too.
            response.mark_changed();
        }
        response
    })
    .inner
}

/// The editor's one search rule (EDAUD-15): every whitespace word of the needle must occur in
/// the haystack, in any order, case-insensitive. `"orc grunt"` finds an orc grunt wherever the
/// words sit.
pub fn search_matches(needle: &str, haystack: &str) -> bool {
    let haystack = haystack.to_lowercase();
    needle
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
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

/// How wide a [`combo`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ComboWidth {
    /// The drop-down fits its words.
    Auto,
    /// A fixed width in points.
    Fixed(f32),
    /// All the room that is left, the chosen words ended in an ellipsis and shown on hover.
    Fill,
}

/// The editor's drop-down: `selected` on its face, `items` drawn in its list. Every drop-down of
/// the editor is made here, so they open, size and truncate alike.
pub fn combo(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    selected: &str,
    width: ComboWidth,
    items: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let mut combo = egui::ComboBox::from_id_salt(id).selected_text(selected);
    combo = match width {
        ComboWidth::Auto => combo,
        ComboWidth::Fixed(points) => combo.width(points),
        ComboWidth::Fill => combo.width(ui.available_width()).truncate(),
    };
    let response = combo.show_ui(ui, items).response;
    if width == ComboWidth::Fill {
        response.on_hover_text(selected)
    } else {
        response
    }
}

/// A **Browse** button: the one way the editor asks the system's file dialog for a path (the
/// caller opens it with [`crate::ui::dialog::browse`] when it is clicked).
pub fn browse_button(ui: &mut egui::Ui, label: &str, tooltip: &str) -> egui::Response {
    button(
        ui,
        ButtonKind::Default,
        Some(Icon::Folder),
        label,
        true,
        tooltip,
    )
}

/// A yes/no field with its words (the editor's box for a boolean value; [`toggle`] is the switch
/// of a view option).
pub fn checkbox(ui: &mut egui::Ui, enabled: bool, value: &mut bool, label: &str) -> egui::Response {
    ui.add_enabled(enabled, egui::Checkbox::new(value, label))
}

/// A colour swatch of `size`. `selected` draws an outline (strong when chosen) and makes it
/// clickable; `None` is a plain mark. `tooltip` is empty for none.
pub fn swatch(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    colour: egui::Color32,
    selected: Option<bool>,
    tooltip: &str,
) -> egui::Response {
    let theme = style::theme(ui.ctx());
    let sense = if selected.is_some() {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let radius = if size.y > 16.0 { 4.0 } else { 2.0 };
    ui.painter().rect_filled(rect, radius, colour);
    if let Some(chosen) = selected {
        ui.painter().rect_stroke(
            rect,
            radius,
            egui::Stroke::new(
                if chosen { 2.0 } else { 1.0 },
                if chosen {
                    theme.text
                } else {
                    theme.line_strong
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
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
    fn the_four_primitives_draw_and_leave_their_values_alone() {
        let ctx = egui::Context::default();
        let answer = frame(&ctx, |ui| {
            let mut on = true;
            let box_ = checkbox(ui, true, &mut on, "on");
            let browse = browse_button(ui, "Browse...", "pick a file");
            let list = combo(ui, "kit_combo", "chosen", ComboWidth::Fixed(120.0), |ui| {
                let _ = ui.selectable_label(false, "other");
            });
            let mark = swatch(
                ui,
                egui::vec2(20.0, 20.0),
                style::EMBER_FORGE.accent,
                Some(true),
                "a colour",
            );
            (
                on,
                box_.rect.width() > 0.0,
                browse.rect.width() > 0.0,
                list.rect.width() >= 100.0,
                mark.rect.size(),
            )
        });
        assert_eq!(
            answer,
            Some((true, true, true, true, egui::vec2(20.0, 20.0)))
        );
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

    /// Esc in the focused search field empties it and reports the change, so a list that filters
    /// only on `changed()` refreshes.
    #[test]
    fn clearing_the_search_field_with_escape_reports_a_change() {
        let ctx = egui::Context::default();
        let mut text = "orc".to_string();
        let mut draw = |events: Vec<egui::Event>, focus: bool| {
            let mut changed = false;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_pass(input, |ctx| {
                style::apply(ctx);
                ctx.root_ui(|ui| {
                    let response = search_field(ui, &mut text, "Search");
                    if focus {
                        response.request_focus();
                    }
                    changed = response.changed();
                });
            });
            output.textures_delta.clear();
            (changed, text.clone())
        };
        assert_eq!(draw(Vec::new(), true), (false, "orc".to_string()));
        assert_eq!(draw(Vec::new(), false), (false, "orc".to_string()));
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(draw(vec![escape], false), (true, String::new()));
    }
}
