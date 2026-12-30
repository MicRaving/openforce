// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's one visual language: the **Ember Forge** tokens and egui defaults.
//!
//! The values are the owner-approved mockup (`target/editorux12/mockups/skin.html`). Source files
//! outside this module name semantic tokens, never RGB triples. Amber means a primary action or a
//! local change; blue means selection or information; red is reserved for errors.

use egui::{Color32, CornerRadius, FontId, RichText, Stroke, TextStyle};

/// Body text, points.
pub const BODY: f32 = 13.0;
/// A panel heading, points.
pub const HEADING: f32 = 15.0;
/// A page title, points.
pub const TITLE: f32 = 18.0;
/// A caption, points.
pub const SMALL: f32 = 11.0;
/// A button's text, points.
pub const BUTTON: f32 = 13.0;

/// The 4-point spacing grid.
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_6: f32 = 24.0;
/// Controls and ordinary rows.
pub const ROW: f32 = 30.0;
/// A row with a thumbnail.
pub const ROW_THUMB: f32 = 44.0;
/// A normal control's height.
pub const CONTROL: f32 = 28.0;
/// A compact control's height.
pub const CONTROL_SMALL: f32 = 24.0;
/// A normal icon's box.
pub const ICON: f32 = 16.0;
/// Small corner radius.
pub const RADIUS: u8 = 6;
/// Large corner radius.
pub const RADIUS_LARGE: u8 = 8;
/// A list/property row's smaller corner.
pub const RADIUS_ROW: u8 = 5;
/// A badge/chip's pill corner.
pub const RADIUS_PILL: u8 = 9;
/// A pane header's height.
pub const PANE_HEADER: f32 = 36.0;
/// A list thumbnail's box.
pub const THUMB: f32 = 26.0;
/// A property label column.
pub const PROPERTY_LABEL: f32 = 104.0;
/// A property value's height.
pub const PROPERTY_VALUE: f32 = 26.0;
/// A property reset slot.
pub const PROPERTY_RESET: f32 = 18.0;
/// A badge's height.
pub const BADGE_HEIGHT: f32 = 18.0;
/// A badge's horizontal padding.
pub const BADGE_PADDING: f32 = 7.0;
/// A chip's height.
pub const CHIP_HEIGHT: f32 = 22.0;
/// A tab's hit height.
pub const TAB_HEIGHT: f32 = 32.0;
/// A segmented choice's height.
pub const SEGMENT_HEIGHT: f32 = 26.0;
/// A toggle's track and knob.
pub const TOGGLE_WIDTH: f32 = 30.0;
pub const TOGGLE_HEIGHT: f32 = 16.0;
pub const TOGGLE_KNOB: f32 = 6.0;
pub const TOGGLE_RADIUS: u8 = 8;
/// The toggle knob's travel from its centre.
pub const TOGGLE_TRAVEL: f32 = 7.0;
/// The small icon size used beside a property reset.
pub const ICON_SMALL: f32 = 13.0;

/// How much of a disabled control's colour stays (egui's own default is 0.5).
pub const DISABLED_ALPHA: f32 = 0.6;
/// A resting scrollbar's handle and track.
pub const SCROLL_DORMANT: f32 = 0.7;
pub const SCROLL_DORMANT_TRACK: f32 = 0.25;

/// The editor's semantic colour and syntax tokens.
///
/// This is the only source file in the editor that constructs colours from numbers. The small
/// `*_bg` colours use the mockup's alpha values, so an amber change stays readable over both the
/// panel and card fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub bg0: Color32,
    pub bg1: Color32,
    pub bg2: Color32,
    pub bg3: Color32,
    pub bg4: Color32,
    pub line: Color32,
    pub line_strong: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub mute: Color32,
    pub accent: Color32,
    pub accent_light: Color32,
    pub accent_dark: Color32,
    pub accent_bg: Color32,
    pub blue: Color32,
    pub blue_bg: Color32,
    pub ok: Color32,
    pub ok_bg: Color32,
    pub warn: Color32,
    pub warn_bg: Color32,
    pub error: Color32,
    pub error_bg: Color32,
    pub on_accent: Color32,
    pub white: Color32,
    pub black: Color32,
    pub transparent: Color32,
    pub scrim: Color32,
    pub scrim_subtitle: Color32,
    pub scrim_edge: Color32,
    pub scrim_text: Color32,
    pub picked: Color32,
    pub selection_fill: Color32,
    pub checker_light: Color32,
    pub checker_dark: Color32,
    pub layout_grey_fill: Color32,
    pub layout_blue_fill: Color32,
    /// The Interface editor's element fills by kind, a bar's value and the dimmed backdrop.
    pub layout_panel: Color32,
    pub layout_button: Color32,
    pub layout_image: Color32,
    pub layout_portrait: Color32,
    pub layout_map: Color32,
    pub layout_bar: Color32,
    pub layout_grid: Color32,
    pub layout_bar_value: Color32,
    pub layout_backdrop: Color32,
    pub preview_bg: Color32,
    pub preview_error: Color32,
    pub effect: Color32,
    pub sound: Color32,
    pub syntax_plain: Color32,
    pub syntax_keyword: Color32,
    pub syntax_number: Color32,
    pub syntax_string: Color32,
    pub syntax_comment: Color32,
    pub syntax_operator: Color32,
    pub light_plain: Color32,
    pub light_keyword: Color32,
    pub light_number: Color32,
    pub light_string: Color32,
    pub light_comment: Color32,
    pub light_operator: Color32,
    pub human: Color32,
    pub dwarf: Color32,
    pub elf: Color32,
    pub troll: Color32,
    pub orc: Color32,
    pub dark_elf: Color32,
}

/// "Ember Forge": the owner-approved dark editor skin.
pub const EMBER_FORGE: Theme = Theme {
    bg0: Color32::from_rgb(0x0f, 0x11, 0x15),
    bg1: Color32::from_rgb(0x16, 0x1a, 0x20),
    bg2: Color32::from_rgb(0x1d, 0x22, 0x2a),
    bg3: Color32::from_rgb(0x26, 0x2c, 0x36),
    bg4: Color32::from_rgb(0x2f, 0x36, 0x43),
    line: Color32::from_rgb(0x2b, 0x31, 0x3c),
    line_strong: Color32::from_rgb(0x3a, 0x42, 0x52),
    text: Color32::from_rgb(0xdf, 0xe3, 0xea),
    dim: Color32::from_rgb(0xa0, 0xa9, 0xb8),
    // Raised from #697184 (3.5:1 on g1, round25): hints, captions and list subtitles must
    // be readable, 4.5:1 or better on every panel fill.
    mute: Color32::from_rgb(0x8c, 0x95, 0xa8),
    accent: Color32::from_rgb(0xe0, 0xa6, 0x3c),
    accent_light: Color32::from_rgb(250, 210, 120),
    accent_dark: Color32::from_rgb(0x8a, 0x64, 0x20),
    accent_bg: Color32::from_rgba_unmultiplied_const(224, 166, 60, 33),
    blue: Color32::from_rgb(0x5b, 0x9b, 0xd5),
    blue_bg: Color32::from_rgba_unmultiplied_const(91, 155, 213, 38),
    ok: Color32::from_rgb(0x5f, 0xbf, 0x8a),
    ok_bg: Color32::from_rgba_unmultiplied_const(95, 191, 138, 41),
    warn: Color32::from_rgb(0xe3, 0xb3, 0x41),
    warn_bg: Color32::from_rgba_unmultiplied_const(227, 179, 65, 41),
    error: Color32::from_rgb(0xe5, 0x67, 0x5c),
    error_bg: Color32::from_rgba_unmultiplied_const(229, 103, 92, 46),
    on_accent: Color32::from_rgb(0x1a, 0x12, 0x04),
    white: Color32::WHITE,
    black: Color32::BLACK,
    transparent: Color32::TRANSPARENT,
    scrim: Color32::from_black_alpha(200),
    scrim_subtitle: Color32::from_black_alpha(170),
    scrim_edge: Color32::from_black_alpha(70),
    scrim_text: Color32::from_black_alpha(220),
    picked: Color32::YELLOW,
    selection_fill: Color32::from_rgba_unmultiplied_const(120, 180, 255, 40),
    checker_light: Color32::from_gray(150),
    checker_dark: Color32::from_gray(105),
    layout_grey_fill: Color32::from_rgba_unmultiplied_const(160, 160, 160, 90),
    layout_blue_fill: Color32::from_rgba_unmultiplied_const(120, 170, 255, 150),
    layout_panel: Color32::from_rgba_unmultiplied_const(58, 46, 28, 220),
    layout_button: Color32::from_rgba_unmultiplied_const(122, 94, 36, 235),
    layout_image: Color32::from_rgba_unmultiplied_const(40, 48, 40, 200),
    layout_portrait: Color32::from_rgba_unmultiplied_const(30, 64, 72, 220),
    layout_map: Color32::from_rgba_unmultiplied_const(12, 14, 12, 230),
    layout_bar: Color32::from_rgba_unmultiplied_const(34, 74, 40, 220),
    layout_grid: Color32::from_rgba_unmultiplied_const(74, 34, 34, 220),
    layout_bar_value: Color32::from_rgb(103, 199, 108),
    layout_backdrop: Color32::from_rgb(150, 150, 150),
    preview_bg: Color32::from_rgb(28, 20, 20),
    preview_error: Color32::from_rgb(220, 140, 120),
    effect: Color32::from_rgb(190, 130, 220),
    sound: Color32::from_rgb(230, 150, 90),
    syntax_plain: Color32::from_rgb(212, 212, 212),
    syntax_keyword: Color32::from_rgb(197, 134, 192),
    syntax_number: Color32::from_rgb(181, 206, 168),
    syntax_string: Color32::from_rgb(206, 145, 120),
    syntax_comment: Color32::from_rgb(106, 153, 85),
    syntax_operator: Color32::from_rgb(180, 180, 180),
    light_plain: Color32::from_rgb(30, 30, 30),
    light_keyword: Color32::from_rgb(0, 0, 200),
    light_number: Color32::from_rgb(9, 134, 88),
    light_string: Color32::from_rgb(163, 21, 21),
    light_comment: Color32::from_rgb(0, 128, 0),
    light_operator: Color32::from_rgb(60, 60, 60),
    human: Color32::from_rgb(0x5b, 0x9b, 0xd5),
    dwarf: Color32::from_rgb(0xc9, 0x8a, 0x4b),
    elf: Color32::from_rgb(0x6f, 0xbf, 0x73),
    troll: Color32::from_rgb(0x9a, 0x8f, 0x7a),
    orc: Color32::from_rgb(0xc2, 0x5b, 0x4a),
    dark_elf: Color32::from_rgb(0xa0, 0x6b, 0xd0),
};

/// The active theme. The editor currently installs [`EMBER_FORGE`]; keeping the lookup here means
/// a future contrast setting can replace it without touching a widget.
pub fn theme(ctx: &egui::Context) -> Theme {
    ctx.data(|data| {
        data.get_temp::<Theme>(egui::Id::unique("openforce-editor-theme"))
            .unwrap_or(EMBER_FORGE)
    })
}

/// Install the icon fallback and apply the editor's text, spacing and widget colours.
///
/// Called once per frame. The font is added once per context; egui keeps the result.
pub fn apply(ctx: &egui::Context) {
    crate::ui::icons::install(ctx);
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::unique("openforce-editor-theme"), EMBER_FORGE);
    });
    let theme = theme(ctx);
    // A scripted capture can make tooltips appear at once (`pointer:X,Y` + this env), so a still
    // proves the hover path without waiting out the usual delay. Unset in a normal run.
    static TOOLTIP_DELAY: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    let tooltip_delay = *TOOLTIP_DELAY.get_or_init(|| {
        std::env::var("OPENFORCE_EDITOR_TOOLTIP_DELAY")
            .ok()
            .and_then(|text| text.parse::<f32>().ok())
            .map(|seconds| seconds.clamp(0.0, 10.0))
    });
    ctx.all_styles_mut(|style| {
        if let Some(delay) = tooltip_delay {
            style.interaction.tooltip_delay = delay;
        }
        style.spacing.item_spacing = egui::vec2(SPACE_2, SPACE_1);
        style.spacing.button_padding = egui::vec2(SPACE_2, SPACE_1);
        style.spacing.interact_size.y = ROW;
        style.spacing.indent = SPACE_4;
        // A pane that scrolls shows it: egui's default bar is invisible until hovered, and a
        // cut-off last row then reads as clipping.
        style.spacing.scroll.dormant_handle_opacity = SCROLL_DORMANT;
        style.spacing.scroll.dormant_background_opacity = SCROLL_DORMANT_TRACK;
        style.spacing.scroll.active_handle_opacity = 0.9;
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(BODY));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(BUTTON));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(SMALL));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::proportional(HEADING));

        let visuals = &mut style.visuals;
        visuals.dark_mode = true;
        // Disabled controls and hint text stay readable: egui's 0.5 fade of an already quiet
        // colour was below 2:1.
        visuals.disabled_alpha = DISABLED_ALPHA;
        visuals.weak_text_color = Some(theme.mute);
        visuals.panel_fill = theme.bg1;
        visuals.window_fill = theme.bg2;
        visuals.window_stroke = Stroke::new(1.0, theme.line_strong);
        visuals.window_corner_radius = CornerRadius::same(RADIUS_LARGE);
        visuals.menu_corner_radius = CornerRadius::same(RADIUS);
        visuals.faint_bg_color = theme.bg2;
        visuals.extreme_bg_color = theme.bg0;
        visuals.code_bg_color = theme.bg0;
        visuals.hyperlink_color = theme.blue;
        visuals.selection.bg_fill = theme.blue_bg;
        visuals.selection.stroke = Stroke::new(1.0, theme.blue);
        visuals.text_cursor.stroke = Stroke::new(1.0, theme.accent);

        let radius = CornerRadius::same(RADIUS);
        visuals.widgets.noninteractive.bg_fill = theme.bg1;
        visuals.widgets.noninteractive.weak_bg_fill = theme.bg1;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, theme.line);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, theme.dim);
        visuals.widgets.noninteractive.corner_radius = radius;
        visuals.widgets.inactive.bg_fill = theme.bg3;
        visuals.widgets.inactive.weak_bg_fill = theme.bg3;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, theme.line_strong);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, theme.text);
        visuals.widgets.inactive.corner_radius = radius;
        visuals.widgets.hovered.bg_fill = theme.bg4;
        visuals.widgets.hovered.weak_bg_fill = theme.bg4;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, theme.line_strong);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, theme.text);
        visuals.widgets.hovered.corner_radius = radius;
        visuals.widgets.active.bg_fill = theme.accent_bg;
        visuals.widgets.active.weak_bg_fill = theme.accent_bg;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, theme.accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, theme.text);
        visuals.widgets.active.corner_radius = radius;
        visuals.widgets.open.bg_fill = theme.bg2;
        visuals.widgets.open.weak_bg_fill = theme.bg2;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0, theme.line_strong);
        visuals.widgets.open.fg_stroke = Stroke::new(1.0, theme.text);
        visuals.widgets.open.corner_radius = radius;
    });
}

/// The character used by tests to compare a real glyph against egui's missing-glyph box.
#[cfg(test)]
pub const PROBE_MISSING: char = '\u{E000}';

/// Whether the context's fonts draw `glyph` as its own character.
#[cfg(test)]
pub fn glyph_drawn(ctx: &egui::Context, glyph: char) -> bool {
    let id = egui::Id::unique(("editor-glyph", glyph));
    if let Some(answer) = ctx.data(|data| data.get_temp::<bool>(id)) {
        return answer;
    }
    let drawn = match (glyph_box(ctx, glyph), glyph_box(ctx, PROBE_MISSING)) {
        (Some(wanted), Some(missing)) => wanted != missing,
        _ => false,
    };
    ctx.data_mut(|data| data.insert_temp(id, drawn));
    drawn
}

#[cfg(test)]
fn glyph_box(ctx: &egui::Context, glyph: char) -> Option<([u16; 2], [u16; 2], f32)> {
    ctx.fonts_mut(|fonts| {
        let galley = fonts.layout_no_wrap(
            glyph.to_string(),
            FontId::proportional(BUTTON),
            EMBER_FORGE.text,
        );
        let row = galley.rows.first()?;
        let cell = row.row.glyphs.first()?;
        Some((cell.uv_rect.min, cell.uv_rect.max, cell.advance_width))
    })
}

/// A bar's slot title.
pub fn slot_title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(HEADING));
}

/// What a tab shows when it has nothing to work on. Returns true when its one action is pressed.
pub fn empty_state(ui: &mut egui::Ui, hint: &str, button: &str, tooltip: &str) -> bool {
    let mut pressed = false;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.4).max(SPACE_6));
        ui.label(RichText::new(hint).size(HEADING).color(EMBER_FORGE.dim));
        ui.add_space(SPACE_2);
        pressed = ui.button(button).on_hover_text(tooltip).clicked();
    });
    pressed
}

/// The one "no game folder" sentence every empty section shares (EDAUD-19).
pub const NO_GAME_FOLDER: &str = "No game folder yet: choose it in Settings (rail, bottom).";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ember_forge_is_the_approved_palette_and_four_point_grid() {
        let t = EMBER_FORGE;
        assert_eq!(t.bg0, Color32::from_rgb(0x0f, 0x11, 0x15));
        assert_eq!(t.bg1, Color32::from_rgb(0x16, 0x1a, 0x20));
        assert_eq!(t.bg2, Color32::from_rgb(0x1d, 0x22, 0x2a));
        assert_eq!(t.bg3, Color32::from_rgb(0x26, 0x2c, 0x36));
        assert_eq!(t.accent, Color32::from_rgb(0xe0, 0xa6, 0x3c));
        assert_eq!(
            t.accent_bg,
            Color32::from_rgba_unmultiplied_const(224, 166, 60, 33)
        );
        assert_eq!(t.text, Color32::from_rgb(0xdf, 0xe3, 0xea));
        assert_eq!((BODY, HEADING, TITLE, SMALL), (13.0, 15.0, 18.0, 11.0));
        assert_eq!((ROW, ROW_THUMB), (30.0, 44.0));
        assert_eq!(
            (SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6),
            (4.0, 8.0, 12.0, 16.0, 24.0)
        );
    }

    /// Secondary text is readable: the quiet colours keep 4.5:1 against every panel fill the
    /// editor draws text on, and a disabled control's faded label does too (UX-22).
    #[test]
    fn the_quiet_text_colours_are_readable_on_every_panel() {
        fn luminance(c: Color32) -> f32 {
            let part = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
        }
        fn ratio(ink: Color32, fill: Color32) -> f32 {
            let ink = luminance(ink);
            let fill = luminance(fill);
            let (hi, lo) = if ink >= fill {
                (ink, fill)
            } else {
                (fill, ink)
            };
            (hi + 0.05) / (lo + 0.05)
        }
        fn fade(fg: Color32, fill: Color32, alpha: f32) -> Color32 {
            let mix =
                |a: u8, b: u8| (f32::from(a) * alpha + f32::from(b) * (1.0 - alpha)).round() as u8;
            Color32::from_rgb(
                mix(fg.r(), fill.r()),
                mix(fg.g(), fill.g()),
                mix(fg.b(), fill.b()),
            )
        }
        let t = EMBER_FORGE;
        for ink in [t.text, t.dim, t.mute] {
            for fill in [t.bg0, t.bg1, t.bg2, t.bg3] {
                let ratio = ratio(ink, fill);
                assert!(ratio >= 4.5, "{ink:?} on {fill:?} is {ratio:.2}:1");
            }
        }
        assert!(luminance(t.mute) < luminance(t.dim), "the order stays");
        // A disabled button or field draws its label at egui's `disabled_alpha` over the panel:
        // that faded label is still readable (egui's own 0.5 was below 2:1).
        for fill in [t.bg1, t.bg2, t.bg3] {
            let faded = fade(t.text, fill, DISABLED_ALPHA);
            let ratio = ratio(faded, fill);
            assert!(ratio >= 4.5, "a disabled label on {fill:?} is {ratio:.2}:1");
        }
    }

    #[test]
    fn the_six_race_colours_match_the_icon_sheet() {
        let t = EMBER_FORGE;
        assert_eq!(t.human, Color32::from_rgb(0x5b, 0x9b, 0xd5));
        assert_eq!(t.dwarf, Color32::from_rgb(0xc9, 0x8a, 0x4b));
        assert_eq!(t.elf, Color32::from_rgb(0x6f, 0xbf, 0x73));
        assert_eq!(t.troll, Color32::from_rgb(0x9a, 0x8f, 0x7a));
        assert_eq!(t.orc, Color32::from_rgb(0xc2, 0x5b, 0x4a));
        assert_eq!(t.dark_elf, Color32::from_rgb(0xa0, 0x6b, 0xd0));
    }

    #[test]
    fn apply_installs_the_theme_and_icon_font() {
        let ctx = egui::Context::default();
        apply(&ctx);
        assert_eq!(theme(&ctx), EMBER_FORGE);
        let mut output = ctx.run_pass(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        assert!(glyph_drawn(&ctx, crate::ui::icons::Icon::Save.glyph()));
        assert!(!glyph_drawn(&ctx, PROBE_MISSING));
    }

    /// Every character the editor's own source puts in a string must be drawn by one of the
    /// installed fonts: a character none of them holds shows as the missing-glyph box (the one
    /// beside Play, the favourites' star, the map flow's arrows). Control characters, icons
    /// (private use, tested in `icons`) and the sample text of the encoding and Lua tests are
    /// not label text.
    #[test]
    fn every_label_character_in_the_sources_is_drawn() {
        fn visit(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("the sources").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let ctx = egui::Context::default();
        apply(&ctx);
        let mut output = ctx.run_pass(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let mut files = Vec::new();
        visit(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut missing = std::collections::BTreeMap::new();
        for file in files {
            // Byte-level text: these hold file contents in every encoding, never labels.
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if name == "buffer.rs" || name == "lexer.rs" || name == "style.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&file).expect("a source file");
            // The code above the unit tests; comment lines are not strings.
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap_or("");
            for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                let escaped = line.split("\\u{").skip(1).filter_map(|rest| {
                    let hex = rest.split('}').next()?;
                    char::from_u32(u32::from_str_radix(hex, 16).ok()?)
                });
                for glyph in line.chars().chain(escaped) {
                    let private =
                        ('\u{e000}'..='\u{f8ff}').contains(&glyph) || glyph >= '\u{f0000}';
                    // CJK, kana and box-drawing samples belong to encoding and script data.
                    let sample = ('\u{2500}'..='\u{257f}').contains(&glyph) || glyph >= '\u{3000}';
                    if glyph.is_ascii() || glyph.is_control() || private || sample {
                        continue;
                    }
                    if !glyph_drawn(&ctx, glyph) {
                        missing.insert(
                            format!("U+{:04X}", u32::from(glyph)),
                            file.display().to_string(),
                        );
                    }
                }
            }
        }
        assert!(missing.is_empty(), "no font draws: {missing:#?}");
    }

    #[test]
    fn the_empty_state_draws_and_is_not_pressed_without_a_click() {
        let ctx = egui::Context::default();
        let mut pressed = true;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            pressed = empty_state(ui, "Nothing here", "Fix it", "does the fix");
        });
        output.textures_delta.clear();
        assert!(!pressed);
        assert!(!output.shapes.is_empty(), "the hint and the button draw");
    }

    fn frame<R>(
        ctx: &egui::Context,
        body: impl FnOnce(&mut egui::Ui) -> R,
    ) -> (egui::FullOutput, Option<R>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut body = Some(body);
        let mut answer: Option<R> = None;
        let mut output = ctx.run_pass(input, |ctx| {
            apply(ctx);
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
    fn the_bundled_fonts_draw_letters_but_not_the_missing_probe() {
        let ctx = egui::Context::default();
        let (_, answer) = frame(&ctx, |ui| {
            (
                glyph_drawn(ui.ctx(), 'A'),
                glyph_drawn(ui.ctx(), PROBE_MISSING),
            )
        });
        assert_eq!(answer, Some((true, false)));
    }
}
