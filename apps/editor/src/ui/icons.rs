// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's one icon vocabulary.
//!
//! Code names an icon with [`Icon`], never with a Unicode character or a font glyph. The embedded
//! font is a 66-glyph subset: Lucide 1.77.0 (ISC, with Feather-derived MIT notices) plus fifteen
//! original SpellForce glyphs. See `assets/fonts/README.md` and `NOTICE`.
#![allow(dead_code)] // The enum is the complete icon vocabulary used by subsequent editor lanes.

use egui::epaint::text::InsertFontFamily;
use egui::{FontData, FontFamily, FontInsert, FontPriority, RichText};

#[path = "icon_codes.rs"]
mod codes;

/// Every icon the editor ships. The order is the icon sheet's reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    // Navigation and content.
    Map,
    Database,
    Sparkles,
    Campaign,
    Cutscene,
    Scripts,
    Project,
    Folder,
    Lock,
    // Common actions.
    Save,
    Undo,
    Redo,
    Play,
    Pause,
    Search,
    Plus,
    Copy,
    Trash,
    Settings,
    // State and direction.
    Check,
    Alert,
    Info,
    Close,
    ChevronRight,
    ChevronDown,
    Eye,
    Link,
    // Media and world.
    Image,
    Music,
    Mountain,
    Shield,
    Home,
    User,
    Users,
    Crown,
    Hammer,
    Layers,
    Grid,
    Brush,
    Drop,
    Clock,
    Filter,
    Star,
    Grip,
    Terminal,
    Mic,
    Camera,
    Book,
    Cpu,
    Sword,
    Flag,
    // Original SpellForce glyphs.
    Faction,
    Spell,
    Rune,
    Monument,
    RaceCrest,
    Worker,
    Hero,
    Unit,
    Building,
    Item,
    Mana,
    Gold,
    Wood,
    Food,
    Portal,
}

impl Icon {
    /// Every icon, in a stable order for the sheet and the font test.
    pub const ALL: [Icon; 66] = [
        Icon::Map,
        Icon::Database,
        Icon::Sparkles,
        Icon::Campaign,
        Icon::Cutscene,
        Icon::Scripts,
        Icon::Project,
        Icon::Folder,
        Icon::Lock,
        Icon::Save,
        Icon::Undo,
        Icon::Redo,
        Icon::Play,
        Icon::Pause,
        Icon::Search,
        Icon::Plus,
        Icon::Copy,
        Icon::Trash,
        Icon::Settings,
        Icon::Check,
        Icon::Alert,
        Icon::Info,
        Icon::Close,
        Icon::ChevronRight,
        Icon::ChevronDown,
        Icon::Eye,
        Icon::Link,
        Icon::Image,
        Icon::Music,
        Icon::Mountain,
        Icon::Shield,
        Icon::Home,
        Icon::User,
        Icon::Users,
        Icon::Crown,
        Icon::Hammer,
        Icon::Layers,
        Icon::Grid,
        Icon::Brush,
        Icon::Drop,
        Icon::Clock,
        Icon::Filter,
        Icon::Star,
        Icon::Grip,
        Icon::Terminal,
        Icon::Mic,
        Icon::Camera,
        Icon::Book,
        Icon::Cpu,
        Icon::Sword,
        Icon::Flag,
        Icon::Faction,
        Icon::Spell,
        Icon::Rune,
        Icon::Monument,
        Icon::RaceCrest,
        Icon::Worker,
        Icon::Hero,
        Icon::Unit,
        Icon::Building,
        Icon::Item,
        Icon::Mana,
        Icon::Gold,
        Icon::Wood,
        Icon::Food,
        Icon::Portal,
    ];

    /// A stable lowercase name for tests, tooling and the icon sheet.
    pub const fn name(self) -> &'static str {
        match self {
            Icon::Map => "map",
            Icon::Database => "database",
            Icon::Sparkles => "sparkles",
            Icon::Campaign => "campaign",
            Icon::Cutscene => "cutscene",
            Icon::Scripts => "scripts",
            Icon::Project => "project",
            Icon::Folder => "folder",
            Icon::Lock => "lock",
            Icon::Save => "save",
            Icon::Undo => "undo",
            Icon::Redo => "redo",
            Icon::Play => "play",
            Icon::Pause => "pause",
            Icon::Search => "search",
            Icon::Plus => "plus",
            Icon::Copy => "copy",
            Icon::Trash => "trash",
            Icon::Settings => "settings",
            Icon::Check => "check",
            Icon::Alert => "alert",
            Icon::Info => "info",
            Icon::Close => "close",
            Icon::ChevronRight => "chevron-right",
            Icon::ChevronDown => "chevron-down",
            Icon::Eye => "eye",
            Icon::Link => "link",
            Icon::Image => "image",
            Icon::Music => "music",
            Icon::Mountain => "mountain",
            Icon::Shield => "shield",
            Icon::Home => "home",
            Icon::User => "user",
            Icon::Users => "users",
            Icon::Crown => "crown",
            Icon::Hammer => "hammer",
            Icon::Layers => "layers",
            Icon::Grid => "grid",
            Icon::Brush => "brush",
            Icon::Drop => "drop",
            Icon::Clock => "clock",
            Icon::Filter => "filter",
            Icon::Star => "star",
            Icon::Grip => "grip",
            Icon::Terminal => "terminal",
            Icon::Mic => "mic",
            Icon::Camera => "camera",
            Icon::Book => "book",
            Icon::Cpu => "cpu",
            Icon::Sword => "sword",
            Icon::Flag => "flag",
            Icon::Faction => "faction",
            Icon::Spell => "spell",
            Icon::Rune => "rune",
            Icon::Monument => "monument",
            Icon::RaceCrest => "race-crest",
            Icon::Worker => "worker",
            Icon::Hero => "hero",
            Icon::Unit => "unit",
            Icon::Building => "building",
            Icon::Item => "item",
            Icon::Mana => "mana",
            Icon::Gold => "gold",
            Icon::Wood => "wood",
            Icon::Food => "food",
            Icon::Portal => "portal",
        }
    }

    /// The private-use character. Callers should use [`Self::rich`] instead.
    pub const fn glyph(self) -> char {
        codes::codepoint(self)
    }

    /// A tintable icon glyph at `size` points, ready for a label or button.
    pub fn rich(self, size: f32, color: egui::Color32) -> RichText {
        RichText::new(self.glyph().to_string())
            .size(size)
            .color(color)
    }
}

/// Install the embedded subset as the last fallback of both text families.
///
/// This is idempotent per context. The font is compiled into the binary; there is no runtime file
/// to find and no new crate dependency.
pub fn install(ctx: &egui::Context) {
    let id = egui::Id::unique("openforce-editor-icons-installed");
    if ctx.data(|data| data.get_temp::<bool>(id).unwrap_or(false)) {
        return;
    }
    // egui's proportional family (Ubuntu-Light and two emoji fonts) has no arrows, triangles or
    // stars: they drew as the missing-glyph box in labels. Its own monospace font has them, so it
    // stands behind the text fonts for every label (round25).
    if let Some(hack) = egui::FontDefinitions::default().font_data.get("Hack") {
        ctx.add_font(FontInsert::new(
            "OpenForce symbol fallback",
            FontData::clone(hack),
            vec![InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Lowest,
            }],
        ));
    }
    ctx.add_font(FontInsert::new(
        "OpenForce Icons",
        FontData::from_static(include_bytes!("../../assets/fonts/openforce-icons.ttf")),
        vec![
            InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Lowest,
            },
            InsertFontFamily {
                family: FontFamily::Monospace,
                priority: FontPriority::Lowest,
            },
        ],
    ));
    ctx.data_mut(|data| data.insert_temp(id, true));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_icon_has_a_distinct_private_use_glyph() {
        let mut glyphs: Vec<char> = Icon::ALL.into_iter().map(Icon::glyph).collect();
        assert_eq!(glyphs.len(), 66);
        glyphs.sort_unstable();
        glyphs.dedup();
        assert_eq!(glyphs.len(), 66);
        assert!(glyphs.iter().all(|c| {
            ('\u{e000}'..='\u{f8ff}').contains(c) || ('\u{f0000}'..='\u{ffffd}').contains(c)
        }));
        assert_eq!(codes::ALL.len(), Icon::ALL.len());
    }

    /// The icon family is the last fallback, so a codepoint that one of egui's default fonts
    /// already holds draws that font's glyph (Ubuntu-Light's U+F000..U+F002 once showed "36",
    /// "fi" and the like for Faction, Spell and Rune). No default font may draw an icon's point.
    #[test]
    fn no_default_font_draws_an_icon_codepoint() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let shadowed: Vec<&str> = Icon::ALL
            .into_iter()
            .filter(|icon| crate::ui::style::glyph_drawn(&ctx, icon.glyph()))
            .map(Icon::name)
            .collect();
        assert!(shadowed.is_empty(), "a default font shadows: {shadowed:?}");
    }

    #[test]
    fn the_embedded_font_draws_every_icon() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_pass(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let missing: Vec<&str> = Icon::ALL
            .into_iter()
            .filter(|icon| !crate::ui::style::glyph_drawn(&ctx, icon.glyph()))
            .map(Icon::name)
            .collect();
        assert!(missing.is_empty(), "missing glyphs: {missing:?}");
    }
}
