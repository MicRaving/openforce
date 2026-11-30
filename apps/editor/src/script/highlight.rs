// SPDX-License-Identifier: GPL-3.0-or-later
//! Syntax colouring for the script editor: the lexer's tokens turned into an egui `LayoutJob`.
//!
//! The split is deliberate. [`roles`] is plain data (byte ranges and a role), so the colouring is
//! tested without a window; [`layout_job`] maps those roles to colours and fonts for egui. The
//! job's text is the source with its control characters drawn as spaces ([`drawable`]), one
//! character for one, so the editor's cursor positions still agree with the layout.
//!
//! `drawable` exists because the editor's fonts have no glyph for a tab (the shipped scripts are
//! tab-indented): a tab handed to the layout engine is drawn as the font's tofu box. A newline is
//! left alone, because the layout engine breaks rows at it instead of looking up a glyph.

use super::lexer::{tokenize, TokenKind};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Visuals};
use std::ops::Range;

/// What a span of source is, for colouring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Plain,
    Keyword,
    Number,
    String,
    Comment,
    Operator,
}

/// The role of a lexer token kind.
pub fn role_of(kind: TokenKind) -> Role {
    match kind {
        TokenKind::Keyword => Role::Keyword,
        TokenKind::Number => Role::Number,
        TokenKind::String => Role::String,
        TokenKind::Comment => Role::Comment,
        TokenKind::Operator => Role::Operator,
        TokenKind::Whitespace | TokenKind::Name | TokenKind::Punct | TokenKind::Unknown => {
            Role::Plain
        }
    }
}

/// Every byte range of `src` with its role, in order, covering the whole text.
pub fn roles(src: &str) -> Vec<(Range<usize>, Role)> {
    tokenize(src)
        .into_iter()
        .map(|t| (t.start..t.end, role_of(t.kind)))
        .collect()
}

/// The colours for each role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub plain: Color32,
    pub keyword: Color32,
    pub number: Color32,
    pub string: Color32,
    pub comment: Color32,
    pub operator: Color32,
}

impl Palette {
    /// Colours that read on a dark background.
    pub fn dark() -> Self {
        Palette {
            plain: crate::ui::style::EMBER_FORGE.syntax_plain,
            keyword: crate::ui::style::EMBER_FORGE.syntax_keyword,
            number: crate::ui::style::EMBER_FORGE.syntax_number,
            string: crate::ui::style::EMBER_FORGE.syntax_string,
            comment: crate::ui::style::EMBER_FORGE.syntax_comment,
            operator: crate::ui::style::EMBER_FORGE.syntax_operator,
        }
    }

    /// Colours that read on a light background.
    pub fn light() -> Self {
        Palette {
            plain: crate::ui::style::EMBER_FORGE.light_plain,
            keyword: crate::ui::style::EMBER_FORGE.light_keyword,
            number: crate::ui::style::EMBER_FORGE.light_number,
            string: crate::ui::style::EMBER_FORGE.light_string,
            comment: crate::ui::style::EMBER_FORGE.light_comment,
            operator: crate::ui::style::EMBER_FORGE.light_operator,
        }
    }

    /// The palette for the UI's current theme.
    pub fn for_visuals(visuals: &Visuals) -> Self {
        if visuals.dark_mode {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn color(&self, role: Role) -> Color32 {
        match role {
            Role::Plain => self.plain,
            Role::Keyword => self.keyword,
            Role::Number => self.number,
            Role::String => self.string,
            Role::Comment => self.comment,
            Role::Operator => self.operator,
        }
    }
}

/// The text as it is drawn: a control character the fonts have no glyph for (a tab, a carriage
/// return, a C1 control) becomes a space. One character in, one character out, so byte offsets
/// that are computed on the original text and character offsets that egui computes on the drawn
/// text still line up. A newline is kept: it is a row break, not a glyph.
pub fn drawable(text: &str) -> String {
    text.chars()
        .map(|c| if c != '\n' && c.is_control() { ' ' } else { c })
        .collect()
}

/// The coloured layout of `src` in `font`, wrapped at `wrap_width` (pass `f32::INFINITY` for no
/// wrapping, which is what the code view uses so that line numbers line up).
pub fn layout_job(src: &str, palette: &Palette, font: &FontId, wrap_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    for (range, role) in roles(src) {
        let text = drawable(src.get(range).unwrap_or(""));
        job.append(
            &text,
            0.0,
            TextFormat::simple(font.clone(), palette.color(role)),
        );
    }
    job
}

/// The plain layout of one field's text in `font` ([`drawable`] applied), for the block view's
/// fields: a Lua value has no colouring here, but it has the same tab problem as the code view.
pub fn plain_job(text: &str, font: &FontId, color: Color32, wrap_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    job.append(
        &drawable(text),
        0.0,
        TextFormat::simple(font.clone(), color),
    );
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_cover_the_text_in_order() {
        let src = "local s = [[x]] -- note\nreturn 0x1F .. 'é'";
        let spans = roles(src);
        let mut pos = 0;
        for (range, _) in &spans {
            assert_eq!(range.start, pos);
            pos = range.end;
        }
        assert_eq!(pos, src.len());
    }

    #[test]
    fn roles_classify_the_common_tokens() {
        let src = "local s = 'a' -- c\nreturn 12 + 1";
        let got: Vec<(&str, Role)> = roles(src)
            .into_iter()
            .filter(|(_, r)| *r != Role::Plain)
            .map(|(range, role)| (src.get(range).unwrap_or(""), role))
            .collect();
        assert_eq!(
            got,
            vec![
                ("local", Role::Keyword),
                ("=", Role::Operator),
                ("'a'", Role::String),
                ("-- c", Role::Comment),
                ("return", Role::Keyword),
                ("12", Role::Number),
                ("+", Role::Operator),
                ("1", Role::Number),
            ]
        );
    }

    #[test]
    fn names_and_punctuation_are_plain() {
        assert_eq!(role_of(TokenKind::Name), Role::Plain);
        assert_eq!(role_of(TokenKind::Punct), Role::Plain);
        assert_eq!(role_of(TokenKind::Whitespace), Role::Plain);
        assert_eq!(role_of(TokenKind::Unknown), Role::Plain);
    }

    #[test]
    fn layout_job_text_is_the_source() {
        let src = "function f(x)\n  return x * 2 -- twice\nend\n";
        let font = FontId::monospace(14.0);
        let job = layout_job(src, &Palette::dark(), &font, f32::INFINITY);
        assert_eq!(job.text, src);
        assert!(job.sections.len() >= 10);
    }

    #[test]
    fn drawable_replaces_control_characters_one_for_one() {
        // A tab, a carriage return and a C1 control are drawn as spaces; a newline is a row
        // break and stays. The character count never changes, so a caret position stays valid.
        let src = "a\tb\r\nc\u{85}d\n";
        let drawn = drawable(src);
        assert_eq!(drawn, "a b \nc d\n");
        assert_eq!(drawn.chars().count(), src.chars().count());
        assert!(!drawn.contains('\t') && !drawn.contains('\r'));
        // The job the code view paints carries the drawn text, in the same character count.
        let font = FontId::monospace(14.0);
        let job = layout_job(src, &Palette::dark(), &font, f32::INFINITY);
        assert_eq!(job.text.chars().count(), src.chars().count());
        assert!(!job.text.contains('\t'));
    }

    /// The editor draws its own labels and the scripts' text through its two fonts. This proves
    /// every character it can hand them has a glyph: ASCII (labels, names, numbers) for both
    /// fonts, and every character of the shipped scripts for the monospace one — a tab is
    /// deliberately absent because [`drawable`] replaces it.
    #[test]
    fn the_loaded_fonts_can_draw_the_labels_and_the_scripts() {
        let ctx = egui::Context::default();
        let mut first = ctx.run_ui(egui::RawInput::default(), |_ui| {});
        first.textures_delta.clear();
        let mono = FontId::monospace(14.0);
        let proportional = FontId::proportional(14.0);
        for c in (0x20u8..=0x7E).map(char::from) {
            for font in [&mono, &proportional] {
                assert!(
                    ctx.fonts_mut(|fonts| fonts.has_glyph(font, c)),
                    "the font {font:?} cannot draw {c:?}, which the view's labels use"
                );
            }
        }
        // The block view's buttons are words now: `up`, `down`, `remove`, `+ block`, `+ field`.
        for word in ["up", "down", "remove", "+ block", "+ field", "+ argument"] {
            assert!(
                ctx.fonts_mut(|fonts| fonts.has_glyphs(&mono, word)),
                "the font cannot draw {word:?}"
            );
        }
        let Some(chars) = shipped_script_characters() else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let mut missing: Vec<char> = Vec::new();
        for c in chars {
            if !ctx.fonts_mut(|fonts| fonts.has_glyph(&mono, c)) {
                missing.push(c);
            }
        }
        assert!(
            missing.is_empty(),
            "the monospace font cannot draw {:?}, which the shipped scripts contain",
            missing
        );
    }

    /// Every distinct character of the shipped scripts under the install's `modding\Original
    /// Scripts`, decoded the way the buffer decodes them.
    fn shipped_script_characters() -> Option<std::collections::BTreeSet<char>> {
        let install = std::env::var_os("SPELLFORCE_INSTALL").map(std::path::PathBuf::from)?;
        let root = install.join("modding").join("Original Scripts");
        if !root.is_dir() {
            return None;
        }
        let mut chars = std::collections::BTreeSet::new();
        let mut stack = vec![(root, 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth < 4 {
                        stack.push((path, depth + 1));
                    }
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("lua") {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let (text, _) = super::super::buffer::decode(&bytes);
                chars.extend(text.chars().filter(|c| !c.is_control()));
            }
        }
        Some(chars)
    }

    #[test]
    fn palettes_differ_by_theme() {
        assert_ne!(Palette::dark(), Palette::light());
        assert_eq!(
            Palette::dark().color(Role::Keyword),
            Palette::dark().keyword
        );
    }
}
