// SPDX-License-Identifier: GPL-3.0-or-later
//! Text for screens: the UI string table and the font faces.
//!
//! # UI strings (`UI-01-40`, exact)
//!
//! UI code asks for a **UI string id** (`u16`). The id maps through chunk 2058
//! (`u16 id -> u16 TextID`) and then into chunk 2016 for the current language (English = 1,
//! German = 0). A missing mapping yields the engine's literal `#<id> <has no entry> Ui2`, a
//! missing text `#<id> <has no entry> Ui1`.
//!
//! # Fonts (`UI-01-05`, exact for faces 4..=9)
//!
//! A face is a small integer; the engine's table (`0x00935180`) turns it into a sheet by the
//! **screen height**: even indices (4, 6, 8) are the plain face (paired with an `_outline`
//! sheet), odd indices (5, 7, 9) the `_neg` face. The size steps are
//! `<481: 0256_06px`, `<601: 0256_08px`, `<769: 0512_10px`, `<1025: 0512_12px`,
//! `<1201: 0512_14px`, `<1441: 1024_18px`, otherwise `1024_24px`.

use std::collections::{BTreeMap, HashMap};

use sf_data::database::Database;
use sf_render::hud::FontAtlas;
use sf_render::{err, ErrorKind, R};

use crate::assets::AssetLoader;

/// English is language 1 in the text chunk.
pub const LANGUAGE_ENGLISH: u8 = 1;

/// The fixed words the engine's own screens show, by UI string id (chunk 2058): every screen
/// that writes one of these words draws the install's row for the language, never an English
/// literal (UIG-13; the German rows read "Stufe" and "Held").
pub mod words {
    /// "Level" (`0x1149`, the character sheet's label, the detail view's level line, the
    /// import list and the free game's hero list).
    pub const LEVEL: u16 = 0x1149;
    /// "Hero" (`0x1129`; the game's own hero word).
    pub const HERO: u16 = 0x1129;
}

/// UI string id -> text.
#[derive(Clone, Debug, Default)]
pub struct UiStrings {
    ids: HashMap<u16, u16>,
    texts: HashMap<u16, String>,
    /// Extended tooltips (chunk 2059): id -> (header, body); an id without a header text has an
    /// empty header.
    ext: HashMap<u16, (String, String)>,
    /// The `ExtendedTooltips` option is off: the bodies are withheld and only the headers (the
    /// short hints) are shown. Off by default, so a table reads its full text.
    short_only: bool,
    /// Rows of chunk 2016 that one of our own labels reuses ([`OWN_LABEL_TEXTS`]), by text id.
    own: HashMap<u16, String>,
}

/// The text rows our own screens' labels share with the original's string table (UI-01-162):
/// `(text id, the English text our label carries)`. A label whose English text is exactly a row
/// of the table is drawn from that row in the text language; the rest of our labels have no row
/// and stay English. Checked against the shipped table by `text::tests`.
pub const OWN_LABEL_TEXTS: [(u16, &str); 4] = [
    (25422, "Controls"),
    (4535, "Off"),
    (25425, "On"),
    (26036, "Texture quality"),
];

impl UiStrings {
    /// A table from explicit `(ui id, text id)` pairs and `(text id, text)` rows.
    pub fn from_parts(
        ids: impl IntoIterator<Item = (u16, u16)>,
        texts: impl IntoIterator<Item = (u16, String)>,
    ) -> Self {
        Self {
            ids: ids.into_iter().collect(),
            texts: texts.into_iter().collect(),
            ext: HashMap::new(),
            short_only: false,
            own: HashMap::new(),
        }
    }

    /// The row `text_id` of chunk 2016 in the table's language, for the ids of
    /// [`OWN_LABEL_TEXTS`] (empty for a table made of explicit parts).
    pub fn own_text(&self, text_id: u16) -> Option<&str> {
        self.own.get(&text_id).map(String::as_str)
    }

    /// Read chunk 2058 and resolve every mapped id in chunk 2016 for `language`.
    pub fn from_database(db: &Database, language: u8) -> Self {
        let mut ids = HashMap::new();
        let mut texts = HashMap::new();
        if let Some(table) = db.table(2058) {
            for rec in table.iter() {
                let (Some(id), Some(text_id)) = (rec.u16("ID"), rec.u16("StringID")) else {
                    continue;
                };
                ids.entry(id).or_insert(text_id);
                if let Some(text) = db.text(text_id, language) {
                    texts.entry(text_id).or_insert(text);
                }
            }
        }
        let mut ext = HashMap::new();
        if let Some(table) = db.table(2059) {
            for rec in table.iter() {
                let (Some(id), Some(header), Some(body)) = (
                    rec.u16("ID"),
                    rec.u16("HeaderStringId"),
                    rec.u16("TextStringId"),
                ) else {
                    continue;
                };
                // The header of most rows is the placeholder "<No String ID>".
                let header = db
                    .text(header, language)
                    .filter(|t| !t.starts_with("<No String"))
                    .unwrap_or_default();
                let body = db.text(body, language).unwrap_or_default();
                ext.entry(id).or_insert((header, body));
            }
        }
        let own = OWN_LABEL_TEXTS
            .iter()
            .filter_map(|(id, _)| Some((*id, db.text(*id, language)?)))
            .collect();
        Self {
            ids,
            texts,
            ext,
            short_only: false,
            own,
        }
    }

    /// The `ExtendedTooltips` option: on (the default) shows every extended body; off withholds
    /// the bodies so a tooltip shows only its short hint (the header), `UI-01-44`.
    pub fn set_extended_tooltips(&mut self, on: bool) {
        self.short_only = !on;
    }

    /// Whether the `ExtendedTooltips` option is on (the default).
    pub fn extended_tooltips(&self) -> bool {
        !self.short_only
    }

    /// The extended tooltip `id` (a key of chunk 2059): header and body text. With the option off
    /// the body is empty (the header is the short hint).
    pub fn ext_tooltip(&self, id: u16) -> Option<(&str, &str)> {
        let short = self.short_only;
        self.ext
            .get(&id)
            .map(|(h, b)| (h.as_str(), if short { "" } else { b.as_str() }))
    }

    /// The ids of chunk 2059 whose body stands in `text`, in id order (what a shown tooltip says,
    /// whatever the language; for the scenario probe). Ids that share one text all come.
    pub fn ext_ids_in(&self, text: &str) -> Vec<u16> {
        let mut ids: Vec<u16> = self
            .ext
            .iter()
            .filter(|(_, (_, body))| !body.trim().is_empty() && text.contains(body.as_str()))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// The extended tooltip `id` as a [`crate::Tip`] (header, body).
    pub fn ext_tip(&self, id: u16) -> Option<crate::Tip> {
        self.ext_tooltip(id)
            .map(|(h, b)| crate::Tip::new(h.to_string(), b.to_string()))
    }

    /// The text of a UI string id, or `None` when either step of the lookup misses.
    pub fn resolve(&self, id: u16) -> Option<&str> {
        let text_id = self.ids.get(&id)?;
        self.texts.get(text_id).map(String::as_str)
    }

    /// The text of a UI string id, with the engine's literal for a miss.
    pub fn get(&self, id: u16) -> String {
        match self.ids.get(&id) {
            None => {
                note_missing(id, 2);
                format!("#{id} <has no entry> Ui2")
            }
            Some(text_id) => self.texts.get(text_id).cloned().unwrap_or_else(|| {
                note_missing(id, 1);
                format!("#{id} <has no entry> Ui1")
            }),
        }
    }
}

/// The ids [`Strings::get`] answered with the engine's `<has no entry>` literal, by kind (`Ui2`: no
/// id mapping, `Ui1`: no text) and how many lookups missed. A developer ledger (ours): the live
/// playtest reads it to say a session showed no missing text (`apps/openforce/src/ledger.rs`).
static MISSING: std::sync::Mutex<std::collections::BTreeMap<(u16, u8), u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// How many distinct ids the ledger keeps (a bug that looks up thousands of ids is one finding).
const MISSING_LIMIT: usize = 4096;

fn note_missing(id: u16, kind: u8) {
    if let Ok(mut map) = MISSING.lock() {
        if map.len() < MISSING_LIMIT || map.contains_key(&(id, kind)) {
            *map.entry((id, kind)).or_insert(0) += 1;
        }
    }
}

/// One id the string table had no entry for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissingText {
    pub id: u16,
    /// 2: the id has no mapping to a text id; 1: it maps to a text the table does not hold.
    pub kind: u8,
    /// How many lookups answered with the placeholder.
    pub lookups: u64,
}

/// Every id looked up so far that had no entry, in id order.
pub fn missing() -> Vec<MissingText> {
    MISSING.lock().map_or_else(
        |_| Vec::new(),
        |map| {
            map.iter()
                .map(|(&(id, kind), &lookups)| MissingText { id, kind, lookups })
                .collect()
        },
    )
}

/// The sheet stem the engine picks for font `index` on a screen `screen_height` pixels high,
/// or `None` for an index this crate does not know (only 4..=9 are measured).
pub fn face_stem(index: u8, screen_height: u32) -> Option<String> {
    face_stem_in(index, screen_height, sf_data::language::text_language())
}

/// [`face_stem`] for an explicit text language: Russian and Polish have their own sheets
/// (`font_fonttable_ru_0512_12px`, `font_fonttable_pl_...`; LANG-01), the others the base sheets.
pub fn face_stem_in(index: u8, screen_height: u32, language: u8) -> Option<String> {
    if !(4..=9).contains(&index) {
        return None;
    }
    let size = match screen_height {
        0..=480 => "0256_06px",
        481..=600 => "0256_08px",
        601..=768 => "0512_10px",
        769..=1024 => "0512_12px",
        1025..=1200 => "0512_14px",
        1201..=1440 => "1024_18px",
        _ => "1024_24px",
    };
    let neg = if index % 2 == 1 { "_neg" } else { "" };
    let prefix = sf_data::language::font_prefix(language);
    Some(format!("font_fonttable_{prefix}{size}{neg}"))
}

/// Cut the bar of a digit cell whose advance is far beyond its neighbours' (UI-01-161, O4-2).
///
/// The English 14 px sheet gives '6' a 14-texel run among digits of 7..10, so "1024x768" read
/// "1024x76 8". A digit whose advance is more than 1.25 times the widest of the other nine
/// digits has its bar cut to that width; the ink is untouched. Returns the codes cut.
/// A sheet this cannot read as a table is left as it is (the caller's measure reports it).
pub(crate) fn clamp_digit_slips(width: u32, rgba: &mut [u8]) -> Vec<u8> {
    let Ok(table) = sf_render::FontTable::from_rgba(width, width, rgba) else {
        return Vec::new();
    };
    let cell = u32::from(table.cell());
    let bar_offset = u32::from(table.bar_row().offset_in_band(table.cell()));
    let advance = |code: u8| u32::from(table.advance(code));
    let mut cuts = Vec::new();
    for code in b'0'..=b'9' {
        let near = (b'0'..=b'9')
            .filter(|&other| other != code)
            .map(advance)
            .max()
            .unwrap_or(0);
        let own = advance(code);
        if near == 0 || own * 4 <= near * 5 {
            continue;
        }
        let Some(glyph) = table.glyph(code) else {
            continue;
        };
        let x0 = u32::from(glyph.column) * cell + u32::from(glyph.bar_start);
        let y = u32::from(glyph.row) * cell + bar_offset;
        for x in (x0 + near)..(x0 + own) {
            // Alpha of the bar texel: no longer opaque, so the run ends at the clamp.
            if let Some(a) = rgba.get_mut(((y * width + x) * 4 + 3) as usize) {
                *a = 0;
            }
        }
        cuts.push(code);
    }
    cuts
}

/// The faces a screen draws with, keyed by the engine's font index.
#[derive(Debug, Default)]
pub struct FontSet {
    faces: BTreeMap<u8, FontAtlas>,
    /// The face of the names over the world: the plain sheet over its `_outline` sibling.
    label: Option<FontAtlas>,
}

impl FontSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load the faces for `indices` as the engine would at `screen_height`.
    pub fn load(loader: &mut AssetLoader, screen_height: u32, indices: &[u8]) -> R<FontSet> {
        Self::load_in(
            loader,
            screen_height,
            indices,
            sf_data::language::text_language(),
        )
    }

    /// [`FontSet::load`] for an explicit text language: Russian and Polish read their own sheets
    /// (`font_fonttable_ru_...`), which the loader's source holds in the install or in the
    /// language folder `languages\<tag>` (see [`crate::OverlaySource`]).
    pub fn load_in(
        loader: &mut AssetLoader,
        screen_height: u32,
        indices: &[u8],
        language: u8,
    ) -> R<FontSet> {
        let mut set = FontSet::new();
        for &index in indices {
            let stem = face_stem_in(index, screen_height, language).ok_or_else(|| {
                err(
                    ErrorKind::Unsupported,
                    format!("font index {index} is not measured"),
                )
            })?;
            let texture = loader
                .texture(&stem)
                .ok_or_else(|| err(ErrorKind::Io, format!("font sheet not found for {stem}")))?;
            let mut pixels = texture.rgba().to_vec();
            clamp_digit_slips(texture.width(), &mut pixels);
            // The `_outline` sibling is **not** folded in: the engine's face loader (`0x00887810`)
            // opens it for every even face and the metric pass (`0x00B00840`) would widen each
            // cell's box (UI-01-236), but the original's own screenshots show no outline ring
            // around its text. Measured with the `outline` script over the owner's captures
            // (`Screenshots/start_original.png`, `characterinfo_original`, `inventory_original`,
            // `questbook_original`, `spellbook_original`): of the white glyph pixels, 1.9..6.4 %
            // have a near-black texel at distance 1, where a one-texel outline gives 75.9 %
            // (`target/review`'s synthetic control). UI-01-83's round-40 capture says the same.
            // The two displays the draw path carries (UI-01-238) are therefore the same sheet for
            // the faces the UI loads; `FontAtlas::merge_outline` stays the door for a face that
            // really has a second display.
            set.insert(
                index,
                FontAtlas::from_rgba(stem, texture.width(), texture.height(), &pixels)?,
            );
        }
        Ok(set)
    }

    /// Load the face of the names over the world for a window this high: the highlight list's own
    /// face (0x00887810), the plain sheet of the height's size with its `_outline` sibling under
    /// it (UI-01-339). The set goes without it when the install lacks either sheet.
    pub fn load_label(&mut self, loader: &mut AssetLoader, screen_height: u32) {
        let stem = face_stem_in(6, screen_height, sf_data::language::text_language());
        self.label = stem.and_then(|stem| {
            let plain = loader.texture(&stem)?;
            let outline = loader.texture(&format!("{stem}_outline"))?;
            let mut pixels = plain.rgba().to_vec();
            clamp_digit_slips(plain.width(), &mut pixels);
            let ring = FontAtlas::from_rgba("", outline.width(), outline.height(), &outline.rgba())
                .ok()?;
            let mut face =
                FontAtlas::from_rgba(stem, plain.width(), plain.height(), &pixels).ok()?;
            face.merge_outline(&ring);
            Some(face)
        });
    }

    /// The face [`Self::load_label`] loaded.
    pub fn label(&self) -> Option<&FontAtlas> {
        self.label.as_ref()
    }

    pub fn insert(&mut self, index: u8, face: FontAtlas) {
        self.faces.insert(index, face);
    }

    pub fn get(&self, index: u8) -> Option<&FontAtlas> {
        self.faces.get(&index)
    }
}

/// The game's text rows by **tag** (chunk 2016's `Tag` column), for one language: how a dialog
/// line's `Tag` becomes the localised text (`DIALOG-01-10`: the script's `String` is the German
/// source text, the shipped game shows the table's text for the tag). Tags match
/// case-insensitively; a tag the table does not hold falls back to the script's own text.
#[derive(Clone, Debug, Default)]
pub struct TagTexts {
    by_tag: HashMap<String, String>,
}

impl TagTexts {
    /// Read every row of `language` that carries a tag.
    pub fn from_database(db: &Database, language: u8) -> Self {
        let mut by_tag = HashMap::new();
        if let Some(table) = db.text_table() {
            // The chosen language first; a tag it lacks (the Italian table is half the size) is
            // filled from the install's language, then English (LANG-01).
            let install = sf_data::language::install_language();
            for lang in [language, install, LANGUAGE_ENGLISH] {
                for rec in table.iter() {
                    if rec.u8("Language").unwrap_or(language) != lang {
                        continue;
                    }
                    let Some(tag) = rec.string_display("Tag") else {
                        continue;
                    };
                    let tag = tag.trim().to_ascii_lowercase();
                    if tag.is_empty() {
                        continue;
                    }
                    if let Some(text) = rec.text_in("String", lang) {
                        by_tag.entry(tag).or_insert(text);
                    }
                }
            }
        }
        Self { by_tag }
    }

    /// Build from explicit pairs (tests, tools).
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        Self {
            by_tag: pairs
                .into_iter()
                .map(|(tag, text)| (tag.to_ascii_lowercase(), text))
                .collect(),
        }
    }

    /// The text of `tag`, if the table has it.
    pub fn get(&self, tag: &str) -> Option<&str> {
        self.by_tag
            .get(&tag.trim().to_ascii_lowercase())
            .map(String::as_str)
    }

    /// The text a line shows: the table's text for its tag, else the script's `fallback`.
    pub fn resolve(&self, tag: &str, fallback: &str) -> String {
        self.get(tag).unwrap_or(fallback).to_string()
    }

    pub fn len(&self) -> usize {
        self.by_tag.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_tag.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 512x512 top-down 32-bit TGA: every cell of the 16x16 grid has a bar of `advance` texels
    /// on its last row, cell `wide_code - 0x20` a bar of 13.
    fn synthetic_sheet(advance: u32, wide_code: u8) -> Vec<u8> {
        let sheet = 512u32;
        let cell = sheet / 16;
        let mut px = vec![0u8; (sheet * sheet * 4) as usize];
        for index in 0..224u32 {
            let (x0, y0) = ((index % 16) * cell, (index / 16) * cell);
            let width = if index == u32::from(wide_code) - 0x20 {
                13
            } else {
                advance
            };
            let ink = (((y0 + 2) * sheet + x0 + 2) * 4 + 3) as usize;
            px[ink] = 200;
            for step in 0..width {
                px[(((y0 + cell - 1) * sheet + x0 + step) * 4 + 3) as usize] = 255;
            }
        }
        let mut tga = vec![0u8; 18];
        tga[2] = 2;
        tga[12..14].copy_from_slice(&512u16.to_le_bytes());
        tga[14..16].copy_from_slice(&512u16.to_le_bytes());
        tga[16] = 32;
        tga[17] = 0x28;
        tga.extend(px);
        tga
    }

    /// A 512x512 RGBA sheet: every cell has a 9-texel bar on its last row (one ink texel above),
    /// except the cells in `runs`, which get the given bar length.
    fn rgba_sheet(runs: &[(u8, u32)]) -> Vec<u8> {
        let sheet = 512u32;
        let cell = 32u32;
        let mut px = vec![0u8; (sheet * sheet * 4) as usize];
        for index in 0..224u32 {
            let (x0, y0) = ((index % 16) * cell, (index / 16) * cell);
            let code = (index + 0x20) as u8;
            let width = runs.iter().find(|(c, _)| *c == code).map_or(9, |&(_, w)| w);
            px[(((y0 + 2) * sheet + x0 + 2) * 4 + 3) as usize] = 200;
            for step in 0..width {
                px[(((y0 + cell - 1) * sheet + x0 + 4 + step) * 4 + 3) as usize] = 255;
            }
        }
        px
    }

    #[test]
    fn the_own_label_rows_are_the_tables_english_texts() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            return;
        };
        for (id, english) in OWN_LABEL_TEXTS {
            assert_eq!(
                db.text_exact(id, LANGUAGE_ENGLISH).as_deref(),
                Some(english),
                "text {id}"
            );
        }
    }

    #[test]
    fn a_digit_far_beyond_its_neighbours_is_clamped() {
        // '6' (code 54) 14 texels among 9s, a '3' of 11 and a narrow '1': cut to 11 (the
        // widest other digit); '3' (1.22 x its widest peer) and a letter stay.
        let mut px = rgba_sheet(&[(b'6', 14), (b'3', 11), (b'W', 20), (b'1', 5)]);
        let cuts = clamp_digit_slips(512, &mut px);
        assert_eq!(cuts, vec![b'6']);
        let table = sf_render::FontTable::from_rgba(512, 512, &px).expect("table");
        assert_eq!(table.advance(b'6'), 11);
        assert_eq!(table.advance(b'3'), 11);
        assert_eq!(table.advance(b'1'), 5);
        assert_eq!(table.advance(b'W'), 20);
        // The bar starts where it did.
        assert_eq!(table.glyph(b'6').map(|g| g.bar_start), Some(4));
        // A clean sheet is left alone.
        let mut clean = rgba_sheet(&[]);
        assert!(clamp_digit_slips(512, &mut clean).is_empty());
    }

    #[test]
    fn the_shipped_14px_six_is_clamped() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            return;
        };
        let name = "font_fonttable_0512_14px_l9.tga";
        let path = std::path::Path::new(&corpus).join("texture").join(name);
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let mut files = std::collections::HashMap::new();
        files.insert(format!("texture/{name}"), bytes);
        let mut loader = AssetLoader::new(Folder(files));
        let set = FontSet::load_in(&mut loader, 1080, &[6], 1).expect("14 px sheet");
        let table = set.get(6).expect("face 6").table();
        let digits: Vec<u16> = (b'0'..=b'9').map(|c| table.advance(c)).collect();
        // The corpus copy carries the slip ('6' = 14 among 7..10); a repaired install copy has
        // none. Either way no digit is wider than 1.25 x the widest of the others any more.
        for (i, a) in digits.iter().enumerate() {
            let others = digits
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, w)| *w)
                .max()
                .unwrap_or(0);
            assert!(u32::from(*a) * 4 <= u32::from(others) * 5, "{digits:?}");
        }
        assert!(
            digits.get(6).copied() >= Some(8),
            "'6' keeps a real width: {digits:?}"
        );
    }

    #[test]
    fn the_loader_keeps_the_plain_box_of_an_even_face() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            return;
        };
        let dir = std::path::Path::new(&corpus).join("texture");
        let mut files = std::collections::HashMap::new();
        for name in [
            "font_fonttable_0512_14px_l9.tga",
            "font_fonttable_0512_14px_neg_l9.tga",
            "font_fonttable_0512_14px_outline_l9.tga",
        ] {
            let Ok(bytes) = std::fs::read(dir.join(name)) else {
                return;
            };
            files.insert(format!("texture/{name}"), bytes);
        }
        let mut loader = AssetLoader::new(Folder(files));
        let set = FontSet::load_in(&mut loader, 1080, &[6, 7], 1).expect("14 px sheets");
        // The `_outline` sibling is not folded in: the original's screenshots show no outline
        // (UI-01-83; measured in `UI-01-236`), so the cell keeps the plain box and the pitch.
        for index in [6, 7] {
            let face = set.get(index).expect("face");
            assert!(!face.has_outline(), "face {index}");
        }
        let plain = sf_render::FontTable::from_tga(
            &std::fs::read(dir.join("font_fonttable_0512_14px_l9.tga")).expect("plain sheet"),
        )
        .expect("plain table");
        let face = set.get(6).expect("face 6").table();
        for code in *b"Ag8" {
            assert_eq!(
                face.glyph(code).and_then(|g| g.ink),
                plain.glyph(code).and_then(|g| g.ink),
                "code {code}"
            );
        }
        assert_eq!(face.line_height(), plain.line_height());
    }

    use crate::AssetSource;

    struct Folder(std::collections::HashMap<String, Vec<u8>>);
    impl AssetSource for Folder {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }

    #[test]
    fn russian_text_reads_the_russian_sheet_and_the_cyrillic_cell() {
        // Only the Russian sheet exists; the base sheet of the same size does not.
        let mut files = std::collections::HashMap::new();
        files.insert(
            "texture/font_fonttable_ru_0512_10px_l9.tga".to_string(),
            synthetic_sheet(9, 0xCF),
        );
        let mut loader = AssetLoader::new(Folder(files));
        assert!(FontSet::load_in(&mut loader, 768, &[6], 1).is_err());
        let set = FontSet::load_in(&mut loader, 768, &[6], 5).expect("ru sheet");
        let table = set.get(6).expect("face 6").table();
        // Cyrillic Pe is cell 0xCF of Windows-1251: the wide one; Latin 'A' keeps its cell.
        let pe = sf_data::language::font_code_in('\u{41f}', 5).expect("cp1251 code");
        assert_eq!(table.glyph(pe).map(|g| g.advance), Some(13));
        assert_eq!(table.glyph(b'A').map(|g| g.advance), Some(9));
        assert_eq!(
            face_stem_in(6, 768, 5).as_deref(),
            Some("font_fonttable_ru_0512_10px")
        );
        assert_eq!(
            face_stem_in(7, 768, 6).as_deref(),
            Some("font_fonttable_pl_0512_10px_neg")
        );
    }

    #[test]
    fn the_language_folder_supplies_font_sheets_the_install_lacks() {
        let dir = std::env::temp_dir().join(format!("of_langfont_{}", std::process::id()));
        let tex = dir.join("rus").join("texture");
        std::fs::create_dir_all(&tex).expect("dir");
        std::fs::write(
            tex.join("font_fonttable_ru_0512_10px_l9.tga"),
            synthetic_sheet(9, 0xCF),
        )
        .expect("write");
        let source = crate::OverlaySource::new(
            Folder(Default::default()),
            vec![dir.join("rus")],
            "font_fonttable_",
        );
        // A file outside the font family is never taken from the folder.
        assert!(source.read("texture/ui_other.tga").is_none());
        let mut loader = AssetLoader::new(source);
        let set = FontSet::load_in(&mut loader, 768, &[6], 5);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(set.is_ok());
    }

    #[test]
    fn extended_tooltips_off_keeps_the_hint_and_drops_the_body() {
        let mut s = UiStrings::default();
        s.ext
            .insert(7, ("Hint".to_string(), "The longer text.".to_string()));
        assert_eq!(s.ext_tooltip(7), Some(("Hint", "The longer text.")));
        s.set_extended_tooltips(false);
        assert_eq!(s.ext_tooltip(7), Some(("Hint", "")));
        s.set_extended_tooltips(true);
        assert_eq!(s.ext_tooltip(7), Some(("Hint", "The longer text.")));
    }

    #[test]
    fn a_tag_resolves_case_insensitively_and_falls_back_to_the_script_text() {
        let t = TagTexts::from_pairs([("Captain001".to_string(), "Welcome.".to_string())]);
        assert_eq!(t.resolve("captain001", "Willkommen."), "Welcome.");
        assert_eq!(t.resolve("CAPTAIN001", ""), "Welcome.");
        assert_eq!(t.resolve("nope", "Fallback"), "Fallback");
        assert_eq!(t.get("nope"), None);
    }

    #[test]
    fn a_miss_in_either_step_gives_the_engines_literal() {
        let s = UiStrings::from_parts([(1, 10), (2, 11)], [(10, "Campaign".to_string())]);
        assert_eq!(s.get(1), "Campaign");
        assert_eq!(s.resolve(1), Some("Campaign"));
        assert_eq!(s.get(2), "#2 <has no entry> Ui1");
        assert_eq!(s.get(3), "#3 <has no entry> Ui2");
        assert_eq!(s.resolve(3), None);
    }

    #[test]
    fn font_faces_follow_the_screen_height() {
        assert_eq!(
            face_stem(7, 768).as_deref(),
            Some("font_fonttable_0512_10px_neg")
        );
        assert_eq!(
            face_stem(6, 768).as_deref(),
            Some("font_fonttable_0512_10px")
        );
        assert_eq!(
            face_stem(7, 480).as_deref(),
            Some("font_fonttable_0256_06px_neg")
        );
        assert_eq!(
            face_stem(7, 769).as_deref(),
            Some("font_fonttable_0512_12px_neg")
        );
        assert_eq!(
            face_stem(4, 2160).as_deref(),
            Some("font_fonttable_1024_24px")
        );
        assert_eq!(face_stem(2, 768), None);
    }
}
