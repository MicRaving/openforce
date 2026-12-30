// SPDX-License-Identifier: GPL-3.0-or-later
//! The chain-and-text edits the format allows, as a mod's text overlays (`docs/MODS.md` §3a).
//!
//! Two edits are in this slice:
//!
//! * **A quest or dialog text.** The text chunk 2016 keeps one row per language for a text id, so
//!   the overlay's per-field `rows` form would *append* a row (the merge appends on a repeated
//!   key) and the lookup would still find the old text. The edit is therefore a **row set**: the
//!   id's rows, all of them, with the chosen language's `String` replaced. That is exactly what
//!   `dbedit::model` writes for a table whose key repeats.
//! * **A map added to the chain.** There is no chain table (`CAMPAIGN-CHAIN` §1): the map list is
//!   table 2052 and an edge is a portal row of table 2053 plus the portal record in the *source
//!   map*. This edit writes the two data rows (`data/2052.json`, `data/2053.json`). **The map-side
//!   record is not written**: a portal object exists only as a chunk-`0x23` record in the source
//!   map, and the editor has no path that copies a campaign map into the mod yet, so
//!   [`ChainAdd::unwritten`] says so rather than hand-writing bytes.
//! * **A quest definition** (table 2061). The row's parent, main flag, text ids and sort order are
//!   ordinary fields, so an edit or an addition is a per-field `rows` entry. A removal is an empty
//!   `row_sets` entry: the merge drops the key, which is the only form the format has for taking a
//!   baseline row away. The quest's state is book state (`QUEST-01-2`) and the rewards are script
//!   data, so neither is a field of this table.
//!
//! All edits land in the project's mod folder through `dbedit::overlay::write_overlay`, the same
//! writer the table editor uses, so the file is what `sf_mod::TextOverlay::parse` (and the game's
//! loader) reads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sf_data::fields::Kind;

use crate::campaign::data::{CampaignData, PLATFORMS, PORTALS, QUESTS, TEXT};
use crate::dbedit::model::{
    default_value, validate_value, validate_value_in, DocEdits, FieldEdits,
};

/// A text edit: one text id's content in one language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub text_id: u16,
    pub language: u8,
    pub text: String,
}

impl TextEdit {
    /// The edit for a dialog line's tag, when the text table has the tag.
    pub fn for_tag(data: &CampaignData, tag: &str, language: u8) -> Option<TextEdit> {
        let text_id = data.tag_id(tag)?;
        Some(TextEdit {
            text_id,
            language,
            text: data.text(text_id, language)?.to_string(),
        })
    }

    /// The edit for a quest's title or detail text, when the quest has that text id.
    pub fn for_quest(
        data: &CampaignData,
        quest: u32,
        detail: bool,
        language: u8,
    ) -> Option<TextEdit> {
        let definition = data.quests.get(&quest)?;
        let text_id = if detail {
            definition.detail
        } else {
            definition.title
        };
        if text_id == 0 {
            return None;
        }
        Some(TextEdit {
            text_id,
            language,
            text: data.text(text_id, language).unwrap_or_default().to_string(),
        })
    }
}

/// The row set an edit writes: the id's every language row, complete, with one content replaced.
///
/// A row set builds each row from scratch (`docs/MODS.md` §3a), so every field but the identity is
/// named; the identity is the set's key.
pub fn text_edit_rows(data: &CampaignData, edit: &TextEdit) -> Result<Vec<FieldEdits>, String> {
    let rows = data
        .texts
        .get(&edit.text_id)
        .ok_or_else(|| format!("text id {} is not in the text table", edit.text_id))?;
    let content = validate_value_in(
        Kind::Str(512),
        &Value::String(edit.text.clone()),
        edit.language,
    )
    .map_err(|e| format!("the text: {e}"))?;
    let mut out = Vec::with_capacity(rows.len());
    let mut found = false;
    for row in rows {
        let mut fields = FieldEdits::new();
        fields.insert(
            "Language".to_string(),
            validate_value(Kind::U8, &Value::from(row.language))
                .map_err(|e| format!("Language: {e}"))?,
        );
        fields.insert(
            "Dialog".to_string(),
            validate_value(Kind::U8, &Value::from(row.dialog))
                .map_err(|e| format!("Dialog: {e}"))?,
        );
        fields.insert(
            "Tag".to_string(),
            validate_value_in(Kind::Str(50), &Value::String(row.tag.clone()), row.language)
                .map_err(|e| format!("Tag: {e}"))?,
        );
        let text = if row.language == edit.language {
            found = true;
            content.clone()
        } else {
            validate_value_in(
                Kind::Str(512),
                &Value::String(row.content.clone()),
                row.language,
            )
            .map_err(|e| format!("String: {e}"))?
        };
        fields.insert("String".to_string(), text);
        out.push(fields);
    }
    if !found {
        return Err(format!(
            "text id {} has no language {} row",
            edit.text_id, edit.language
        ));
    }
    Ok(out)
}

/// The text edit as the edit set the overlay writer takes.
pub fn text_edit_set(data: &CampaignData, edit: &TextEdit) -> Result<DocEdits, String> {
    let rows = text_edit_rows(data, edit)?;
    let mut edits = DocEdits::default();
    edits.row_sets.insert((TEXT, i64::from(edit.text_id)), rows);
    Ok(edits)
}

/// The overlay JSON of a text edit (`data/2016.json`'s content).
pub fn text_edit_overlay(data: &CampaignData, edit: &TextEdit) -> Result<String, String> {
    let edits = text_edit_set(data, edit)?;
    crate::dbedit::overlay::overlay_json(&edits, TEXT)
        .ok_or_else(|| "the edit produced no rows".to_string())
}

/// Write a text edit into `<mod_dir>/data/2016.json`; returns the file written.
pub fn write_text_edit(
    data: &CampaignData,
    edit: &TextEdit,
    mod_dir: &Path,
) -> Result<PathBuf, String> {
    let edits = text_edit_set(data, edit)?;
    write_merged(&edits, TEXT, mod_dir)
}

/// A new text row: one text id the table does not carry yet, with one row per language.
///
/// The row set is the same form a text edit writes ([`text_edit_rows`]), so the game's merge
/// appends the id's rows: `docs/MODS.md` §3a's "a row the baseline lacks is appended". Every
/// language the table carries gets the typed `text`: until a translator changes a language, the
/// game shows this text there, never the script's German fallback. The form says so
/// ("Same text in all languages until translated").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewText {
    pub text_id: u16,
    /// The dialog handle (`Tag`); empty for a quest title or detail, which is found by its id.
    pub tag: String,
    /// The text, written into every language column of the new row.
    pub text: String,
    /// The language the text was typed in (the game's own, as the view shows it).
    pub language: u8,
}

impl NewText {
    /// `count` ids the text table does not carry, from above its highest id.
    ///
    /// A quest's title and detail need two, so the caller asks for them together.
    pub fn free_ids(data: &CampaignData, count: usize) -> Vec<u16> {
        let mut next = data
            .texts
            .keys()
            .copied()
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut out = Vec::with_capacity(count);
        while out.len() < count && next != 0 {
            if !data.texts.contains_key(&next) {
                out.push(next);
            }
            next = next.saturating_add(1);
        }
        out
    }

    /// Whether the row may be added: the id is free and not 0, the language is one the table
    /// carries, and the two strings fit their 50- and 512-byte CP1252 fields.
    pub fn check(&self, data: &CampaignData) -> Result<(), String> {
        if self.text_id == 0 {
            return Err("text id 0 is not a row".to_string());
        }
        if data.texts.contains_key(&self.text_id) {
            return Err(format!(
                "text id {} is taken; a new row needs a free id",
                self.text_id
            ));
        }
        if !data.languages().contains(&self.language) {
            return Err(format!(
                "language {} is not one the text table carries",
                self.language
            ));
        }
        validate_value_in(
            Kind::Str(50),
            &Value::String(self.tag.clone()),
            self.language,
        )
        .map_err(|e| format!("Tag: {e}"))?;
        validate_value_in(
            Kind::Str(512),
            &Value::String(self.text.clone()),
            self.language,
        )
        .map_err(|e| format!("String: {e}"))?;
        Ok(())
    }

    /// The id's rows: one per language the table carries, each holding the typed text (the same
    /// text in every language until a translator changes one).
    pub fn rows(&self, data: &CampaignData) -> Result<Vec<FieldEdits>, String> {
        self.check(data)?;
        self.rows_replacing(data)
    }

    /// [`NewText::rows`] for an id the caller owns already (the quest editor rewrites the rows it
    /// wrote before): every check but "the id is free".
    pub fn rows_replacing(&self, data: &CampaignData) -> Result<Vec<FieldEdits>, String> {
        if self.text_id == 0 {
            return Err("text id 0 is not a row".to_string());
        }
        let tag = validate_value_in(
            Kind::Str(50),
            &Value::String(self.tag.clone()),
            self.language,
        )
        .map_err(|e| format!("Tag: {e}"))?;
        let text = validate_value_in(
            Kind::Str(512),
            &Value::String(self.text.clone()),
            self.language,
        )
        .map_err(|e| format!("String: {e}"))?;
        let languages = data.languages();
        let mut out = Vec::with_capacity(languages.len());
        for language in languages {
            // A column whose code page lacks a letter of the text gets no row (the game falls
            // back to another language there) instead of wrong letters.
            if [&self.tag, &self.text]
                .iter()
                .any(|words| sf_data::language::encode_text(words, language).is_none())
            {
                continue;
            }
            let mut row = FieldEdits::new();
            row.insert(
                "Language".to_string(),
                validate_value(Kind::U8, &Value::from(language))
                    .map_err(|e| format!("Language: {e}"))?,
            );
            // The `Dialog` byte's meaning is not established (`TextRow::dialog`); a new row
            // carries 0, which every row of the quest text rows does.
            row.insert(
                "Dialog".to_string(),
                validate_value(Kind::U8, &Value::from(0)).map_err(|e| format!("Dialog: {e}"))?,
            );
            row.insert("Tag".to_string(), tag.clone());
            row.insert("String".to_string(), text.clone());
            out.push(row);
        }
        Ok(out)
    }

    /// Add the row set to `edits`; the same id twice in one set is refused.
    pub fn insert(&self, data: &CampaignData, edits: &mut DocEdits) -> Result<(), String> {
        let rows = self.rows(data)?;
        if edits
            .row_sets
            .insert((TEXT, i64::from(self.text_id)), rows)
            .is_some()
        {
            return Err(format!(
                "text id {} is written twice in one edit",
                self.text_id
            ));
        }
        Ok(())
    }
}

/// The edit set that adds new text rows (one row set per id).
pub fn new_texts_set(data: &CampaignData, texts: &[NewText]) -> Result<DocEdits, String> {
    let mut edits = DocEdits::default();
    for text in texts {
        text.insert(data, &mut edits)?;
    }
    if edits.row_sets.is_empty() {
        return Err("no text row to add".to_string());
    }
    Ok(edits)
}

/// Write new text rows into `<mod_dir>/data/2016.json`.
pub fn write_new_texts(
    data: &CampaignData,
    texts: &[NewText],
    mod_dir: &Path,
) -> Result<PathBuf, String> {
    let edits = new_texts_set(data, texts)?;
    write_merged(&edits, TEXT, mod_dir)
}

/// Write one chunk's edit set into `<mod_dir>/data/<chunk>.json`, keeping the rows the file
/// already carries.
///
/// The campaign writes one edit at a time, and a mod's overlay file holds every edit of its
/// chunk: writing a bare edit set would drop the earlier ones. A file the reader refuses is an
/// error, so a hand edit is never overwritten by a file we could not read.
fn write_merged(edits: &DocEdits, chunk: u16, mod_dir: &Path) -> Result<PathBuf, String> {
    if edits.rows.keys().any(|(c, _)| *c != chunk)
        || edits.row_sets.keys().any(|(c, _)| *c != chunk)
    {
        return Err(format!("the edit set is not table {chunk}'s alone"));
    }
    let path = mod_dir
        .join(sf_mod::OVERLAY_DIR)
        .join(sf_mod::TextOverlay::file_name(chunk));
    let mut all = DocEdits::default();
    if crate::staged::is_file(&path) {
        let bytes = crate::staged::read(&path)
            .ok_or_else(|| format!("{}: cannot be read", path.display()))?;
        all = crate::dbedit::overlay::import_overlay(chunk, &bytes).map_err(|e| {
            format!(
                "{}: {e}; the file was left as it was (fix or remove it first)",
                path.display()
            )
        })?;
    }
    for ((_, key), fields) in &edits.rows {
        all.rows.insert((chunk, *key), fields.clone());
    }
    for ((_, key), rows) in &edits.row_sets {
        all.row_sets.insert((chunk, *key), rows.clone());
    }
    let written = crate::dbedit::overlay::write_overlay(&all, mod_dir)?;
    written
        .into_iter()
        .next()
        .ok_or_else(|| "the edit produced no file".to_string())
}

/// [`write_merged`], first taking out of the file every entry (per-field rows and row sets) of
/// the keys in `drop`: rows the quest editor wrote before and no longer writes. A key is dropped
/// from the overlay, never suppressed, so a baseline row the overlay did not touch stays.
pub fn write_merged_dropping(
    edits: &DocEdits,
    drop: &[(u16, i64)],
    chunk: u16,
    mod_dir: &Path,
) -> Result<PathBuf, String> {
    if drop.iter().any(|(c, _)| *c != chunk) {
        return Err(format!("the dropped keys are not table {chunk}'s alone"));
    }
    let path = mod_dir
        .join(sf_mod::OVERLAY_DIR)
        .join(sf_mod::TextOverlay::file_name(chunk));
    if !drop.is_empty() && crate::staged::is_file(&path) {
        let bytes = crate::staged::read(&path)
            .ok_or_else(|| format!("{}: cannot be read", path.display()))?;
        let mut all = crate::dbedit::overlay::import_overlay(chunk, &bytes).map_err(|e| {
            format!(
                "{}: {e}; the file was left as it was (fix or remove it first)",
                path.display()
            )
        })?;
        for key in drop {
            all.rows.remove(key);
            all.row_sets.remove(key);
        }
        if all.rows.is_empty() && all.row_sets.is_empty() {
            // Nothing left: the file would keep its old entries if it were not removed.
            crate::staged::remove(&path)?;
        } else {
            crate::dbedit::overlay::write_overlay(&all, mod_dir)?;
        }
    }
    if edits.rows.is_empty() && edits.row_sets.is_empty() {
        return Ok(path);
    }
    write_merged(edits, chunk, mod_dir)
}

/// A map added to a chain: the platform row and the portal row that links it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainAdd {
    /// The campaign folder the map belongs to (`Campaign`, `Campaign2`, a custom campaign's
    /// `campaign_folder`, `MOD-02-2`).
    pub campaign: String,
    /// The new map's platform id (a row key of table 2052 that is not taken).
    pub platform: u32,
    /// The map file's stem, `<folder>/<stem>.map`.
    pub stem: String,
    /// The map the portal stands on (a platform table 2052 names).
    pub from_platform: u32,
    /// The new portal id (a row key of table 2053 that is not taken).
    pub portal_id: u16,
    /// The arrival cell on the new map.
    pub arrival: (u16, u16),
}

impl ChainAdd {
    /// The `Filename` the platform row carries (`Campaign\004_new_map`).
    pub fn file(&self) -> String {
        format!("{}\\{}", self.campaign, self.stem)
    }

    /// What the two rows do not reach: the source map needs a portal record in its chunk `0x23`
    /// (`CAMPAIGN-01-01`) for the portal id to be used at all. The editor has no writer for it in
    /// this slice, so it says so instead of writing bytes.
    pub fn unwritten(&self) -> Vec<String> {
        vec![format!(
            "the map {} needs a portal record for portal {} at the cell a player walks to; \
             the two data rows below only make the destination known",
            self.from_platform, self.portal_id
        )]
    }

    /// Refuse what the tables cannot take: a taken key, an empty or unsafe name.
    pub fn check(&self, data: &CampaignData) -> Result<(), String> {
        if self.campaign.trim().is_empty() || !is_plain_name(&self.campaign) {
            return Err("the campaign folder must be a plain name".to_string());
        }
        if self.stem.trim().is_empty() || !is_plain_name(&self.stem) {
            return Err("the map name must be a plain name".to_string());
        }
        if self.file().len() > 63 {
            return Err("the map path is longer than the 63 bytes Filename holds".to_string());
        }
        if let Some(row) = data.platforms.get(&self.platform) {
            return Err(format!(
                "platform {} is taken by {}",
                self.platform, row.file
            ));
        }
        if let Some(row) = data.portals.get(&self.portal_id) {
            return Err(format!(
                "portal {} is taken (it leads to platform {})",
                self.portal_id, row.platform
            ));
        }
        if !data.platforms.contains_key(&self.from_platform) {
            return Err(format!(
                "platform {} is not a map the campaign's map table names",
                self.from_platform
            ));
        }
        Ok(())
    }

    /// The two rows as an edit set: `platforms` and `portals`.
    pub fn edits(&self, data: &CampaignData) -> Result<DocEdits, String> {
        self.check(data)?;
        let mut platform_row = FieldEdits::new();
        platform_row.insert("Type".to_string(), Value::from(1));
        platform_row.insert(
            "Filename".to_string(),
            validate_value(Kind::Str(64), &Value::String(self.file()))
                .map_err(|e| format!("Filename: {e}"))?,
        );
        platform_row.insert("StringID".to_string(), Value::from(0));
        let mut portal_row = FieldEdits::new();
        portal_row.insert("PlatformID".to_string(), Value::from(self.platform));
        portal_row.insert("TargetX".to_string(), Value::from(self.arrival.0));
        portal_row.insert("TargetY".to_string(), Value::from(self.arrival.1));
        portal_row.insert("Flags".to_string(), Value::from(0));
        portal_row.insert("StringID".to_string(), Value::from(0));
        let mut edits = DocEdits::default();
        edits
            .rows
            .insert((PLATFORMS, i64::from(self.platform)), platform_row);
        edits
            .rows
            .insert((PORTALS, i64::from(self.portal_id)), portal_row);
        Ok(edits)
    }

    /// Write the two rows into `<mod_dir>/data/`, keeping the rows earlier adds wrote; returns
    /// the files written.
    pub fn write(&self, data: &CampaignData, mod_dir: &Path) -> Result<Vec<PathBuf>, String> {
        let edits = self.edits(data)?;
        write_merged_all(&edits, mod_dir)
    }
}

/// Write an edit set that spans several tables, one merged file per table ([`write_merged`]):
/// a second map added to the chain keeps the first one's rows (a plain overlay write replaces
/// the file, so only the last map of a session survived).
fn write_merged_all(edits: &DocEdits, mod_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut chunks: Vec<u16> = edits
        .rows
        .keys()
        .chain(edits.row_sets.keys())
        .map(|(chunk, _)| *chunk)
        .collect();
    chunks.sort_unstable();
    chunks.dedup();
    let mut written = Vec::new();
    for chunk in chunks {
        let mut one = DocEdits::default();
        for (key, fields) in &edits.rows {
            if key.0 == chunk {
                one.rows.insert(*key, fields.clone());
            }
        }
        for (key, rows) in &edits.row_sets {
            if key.0 == chunk {
                one.row_sets.insert(*key, rows.clone());
            }
        }
        written.push(write_merged(&one, chunk, mod_dir)?);
    }
    Ok(written)
}

/// The first map of a campaign of the mod's own: a platform row and no portal into it (the
/// player starts there, `CAMPAIGN-01-12`; a chain add needs a map to leave from, which a new
/// campaign does not have yet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainStart {
    /// The campaign folder (`map/<folder>/`, the custom campaign manifest's `campaign_folder`).
    pub campaign: String,
    /// The new map's platform id (a row key of table 2052 that is not taken).
    pub platform: u32,
    /// The map file's stem, `<folder>/<stem>.map`.
    pub stem: String,
}

impl ChainStart {
    /// Refuse what the table cannot take: a taken key, an empty or unsafe name.
    pub fn check(&self, data: &CampaignData) -> Result<(), String> {
        let add = ChainAdd {
            campaign: self.campaign.clone(),
            platform: self.platform,
            stem: self.stem.clone(),
            from_platform: self.platform,
            portal_id: 0,
            arrival: (0, 0),
        };
        if add.campaign.trim().is_empty() || !is_plain_name(&add.campaign) {
            return Err("the campaign folder must be a plain name".to_string());
        }
        if add.stem.trim().is_empty() || !is_plain_name(&add.stem) {
            return Err("the map name must be a plain name".to_string());
        }
        if add.file().len() > 63 {
            return Err("the map path is longer than the 63 bytes Filename holds".to_string());
        }
        if let Some(row) = data.platforms.get(&self.platform) {
            return Err(format!(
                "platform {} is taken by {}",
                self.platform, row.file
            ));
        }
        Ok(())
    }

    /// The platform row as an edit set.
    pub fn edits(&self, data: &CampaignData) -> Result<DocEdits, String> {
        self.check(data)?;
        let file = format!("{}\\{}", self.campaign, self.stem);
        let mut row = FieldEdits::new();
        row.insert("Type".to_string(), Value::from(1));
        row.insert(
            "Filename".to_string(),
            validate_value(Kind::Str(64), &Value::String(file))
                .map_err(|e| format!("Filename: {e}"))?,
        );
        row.insert("StringID".to_string(), Value::from(0));
        let mut edits = DocEdits::default();
        edits
            .rows
            .insert((PLATFORMS, i64::from(self.platform)), row);
        Ok(edits)
    }

    /// Write the platform row into `<mod_dir>/data/`; returns the files written.
    pub fn write(&self, data: &CampaignData, mod_dir: &Path) -> Result<Vec<PathBuf>, String> {
        let edits = self.edits(data)?;
        write_merged_all(&edits, mod_dir)
    }
}

/// One quest definition row (table 2061) as the form holds it.
///
/// The fields are the row's (`QUEST-01-1`): `ParentQuestID` (0 = a top-level quest), the main
/// flag, the title and detail text ids and `SortOrder`. The quest's **state** is not a column of
/// this table: it lives in the player's quest book (`0x0812`, `QUEST-01-2`), and the rewards are
/// the script side's (`GdsQuestRewards.lua`), so neither is written by this row editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuestRow {
    pub id: u32,
    pub parent: u32,
    pub main: bool,
    pub title: u16,
    pub detail: u16,
    pub sort: u32,
}

impl QuestRow {
    /// The row table 2061 currently carries for `id`.
    pub fn of(data: &CampaignData, id: u32) -> Option<QuestRow> {
        let definition = data.quests.get(&id)?;
        Some(QuestRow {
            id,
            parent: definition.parent,
            main: definition.main,
            title: definition.title,
            detail: definition.detail,
            sort: definition.sort,
        })
    }

    /// A blank row with a key the table does not carry yet.
    pub fn free(data: &CampaignData) -> QuestRow {
        let id = data
            .quests
            .keys()
            .copied()
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        QuestRow {
            id,
            parent: 0,
            main: false,
            title: 0,
            detail: 0,
            sort: 0,
        }
    }

    /// Whether the row may replace the one table 2061 carries: the key exists, the parent is 0 or
    /// a quest the table has, the parent chain does not loop back, and a changed text id names a
    /// row of the text table 2016.
    pub fn check_edit(&self, data: &CampaignData) -> Result<(), String> {
        let current = QuestRow::of(data, self.id)
            .ok_or_else(|| format!("quest {} is not in the quest table", self.id))?;
        self.check_parent(data)?;
        self.check_text(data, "title", self.title, Some(current.title), &[])?;
        self.check_text(data, "detail", self.detail, Some(current.detail), &[])
    }

    /// Whether the row may be added: the key is free and not 0, the parent is 0 or a quest the
    /// table has, and each non-zero text id names a row of table 2016.
    pub fn check_add(&self, data: &CampaignData) -> Result<(), String> {
        self.check_add_with(data, &[])
    }

    /// [`QuestRow::check_add`], with `pending` naming text ids the same write creates (a new
    /// text row's 2016 overlay): a row that is not in the loaded table yet is accepted then.
    pub fn check_add_with(&self, data: &CampaignData, pending: &[u16]) -> Result<(), String> {
        if self.id == 0 {
            return Err("quest id 0 is not a row".to_string());
        }
        if data.quests.contains_key(&self.id) {
            return Err(format!("quest {} is taken", self.id));
        }
        self.check_parent(data)?;
        self.check_text(data, "title", self.title, None, pending)?;
        self.check_text(data, "detail", self.detail, None, pending)
    }

    fn check_parent(&self, data: &CampaignData) -> Result<(), String> {
        if self.parent == self.id {
            return Err("a quest cannot be its own parent".to_string());
        }
        if self.parent != 0 && !data.quests.contains_key(&self.parent) {
            return Err(format!(
                "parent {} is not a quest the quest table names",
                self.parent
            ));
        }
        // Walk up from the new parent: a loop would make the quest book's tree infinite.
        let mut next = self.parent;
        for _ in 0..data.quests.len().saturating_add(1) {
            if next == self.id {
                return Err(format!(
                    "parent {} is inside quest {}'s own subtree",
                    self.parent, self.id
                ));
            }
            if next == 0 {
                return Ok(());
            }
            match data.quests.get(&next) {
                Some(definition) => next = definition.parent,
                None => return Ok(()),
            }
        }
        Err("the parent chain loops".to_string())
    }

    fn check_text(
        &self,
        data: &CampaignData,
        name: &str,
        value: u16,
        current: Option<u16>,
        pending: &[u16],
    ) -> Result<(), String> {
        if value == 0
            || current == Some(value)
            || pending.contains(&value)
            || data.texts.contains_key(&value)
        {
            return Ok(());
        }
        Err(format!(
            "{name} text id {value} is not in the text table; add the text row first"
        ))
    }

    /// The row's fields as an overlay writes them (the key is the overlay entry's own).
    pub fn fields(&self) -> Result<FieldEdits, String> {
        self.row_fields()
    }

    fn row_fields(&self) -> Result<FieldEdits, String> {
        let mut row = FieldEdits::new();
        row.insert(
            "ParentQuestID".to_string(),
            validate_value(Kind::U32, &Value::from(self.parent))
                .map_err(|e| format!("ParentQuestID: {e}"))?,
        );
        row.insert(
            "bMainQuestFlag".to_string(),
            validate_value(Kind::U8, &Value::from(u8::from(self.main)))
                .map_err(|e| format!("bMainQuestFlag: {e}"))?,
        );
        row.insert(
            "TitleStringID".to_string(),
            validate_value(Kind::U16, &Value::from(self.title))
                .map_err(|e| format!("TitleStringID: {e}"))?,
        );
        row.insert(
            "DetailStringID".to_string(),
            validate_value(Kind::U16, &Value::from(self.detail))
                .map_err(|e| format!("DetailStringID: {e}"))?,
        );
        row.insert(
            "SortOrder".to_string(),
            validate_value(Kind::U32, &Value::from(self.sort))
                .map_err(|e| format!("SortOrder: {e}"))?,
        );
        Ok(row)
    }

    /// The `rows` overlay that changes an existing quest row (per-field, so the other fields keep
    /// their baseline bytes).
    pub fn edit_set(&self, data: &CampaignData) -> Result<DocEdits, String> {
        self.check_edit(data)?;
        let mut edits = DocEdits::default();
        edits
            .rows
            .insert((QUESTS, i64::from(self.id)), self.row_fields()?);
        Ok(edits)
    }

    /// The `rows` overlay that adds a quest row.
    pub fn add_set(&self, data: &CampaignData) -> Result<DocEdits, String> {
        self.add_set_with(data, &[])
    }

    /// [`QuestRow::add_set`] for a write that also creates text rows (`pending`).
    pub fn add_set_with(&self, data: &CampaignData, pending: &[u16]) -> Result<DocEdits, String> {
        self.check_add_with(data, pending)?;
        let mut edits = DocEdits::default();
        edits
            .rows
            .insert((QUESTS, i64::from(self.id)), self.row_fields()?);
        Ok(edits)
    }
}

/// The removal of a quest row, as an empty row set (the merge drops every row of the key).
///
/// A quest that other rows name as their parent is refused: the children would lose their step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestRemoval {
    pub id: u32,
}

impl QuestRemoval {
    /// The children table 2061 gives `id`, ascending.
    pub fn children(&self, data: &CampaignData) -> Vec<u32> {
        let mut out: Vec<u32> = data
            .quests
            .iter()
            .filter(|(_, definition)| definition.parent == self.id)
            .map(|(id, _)| *id)
            .collect();
        out.sort_unstable();
        out
    }

    /// Whether the row may go: it exists and no quest is a step of it.
    pub fn check(&self, data: &CampaignData) -> Result<(), String> {
        if !data.quests.contains_key(&self.id) {
            return Err(format!("quest {} is not in the quest table", self.id));
        }
        let children = self.children(data);
        if !children.is_empty() {
            let list = children
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "quest {} has step{} {list}; move or remove them first",
                self.id,
                crate::ui::widgets::plural_suffix(self.id)
            ));
        }
        Ok(())
    }

    /// The edit set: an empty row set for the key (`sf_mod::TextOverlay`'s "empty removes every
    /// row of the key"). The overlay can only suppress the row at load; the baseline `.cff` keeps
    /// it, and deleting the overlay file restores the quest.
    pub fn edits(&self, data: &CampaignData) -> Result<DocEdits, String> {
        self.check(data)?;
        let mut edits = DocEdits::default();
        edits
            .row_sets
            .insert((QUESTS, i64::from(self.id)), Vec::new());
        Ok(edits)
    }
}

/// Write an edit set that touches the quest table into `<mod_dir>/data/2061.json`.
pub fn write_quest_edits(edits: &DocEdits, mod_dir: &Path) -> Result<PathBuf, String> {
    if edits.rows.keys().any(|(chunk, _)| *chunk != QUESTS)
        || edits.row_sets.keys().any(|(chunk, _)| *chunk != QUESTS)
    {
        return Err("a quest edit must only touch the quest table".to_string());
    }
    write_merged(edits, QUESTS, mod_dir)
}

/// Whether a name is a plain folder or file name: no separators, no `..`, no colon.
/// (`MOD-02-7`'s rule for a campaign folder, applied to the two names this edit writes.)
pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', '/', ':'])
        && !name.contains("..")
        && !name.starts_with('.')
        && name.chars().all(|c| !c.is_control())
}

/// A field of an edit that the caller left out; kept so a row set can be completed when a future
/// writer adds a field to chunk 2016.
pub fn zero(kind: Kind) -> Value {
    default_value(kind)
}

/// The field names a text row set names (for the view's help line).
pub fn text_row_fields() -> Vec<&'static str> {
    vec!["Language", "Dialog", "Tag", "String"]
}

/// A map from the edit set's chunk to its overlay file name, for a report.
pub fn overlay_file_names() -> BTreeMap<u16, String> {
    [TEXT, PLATFORMS, PORTALS, QUESTS]
        .into_iter()
        .map(|chunk| (chunk, sf_mod::TextOverlay::file_name(chunk)))
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use crate::campaign::chain::Chain;
    use crate::campaign::data::CampaignData;
    use crate::dbedit::model::testutil::cff;
    use sf_data::Database;

    fn platform(id: u32, kind: u8, file: &str, string_id: u16) -> Vec<u8> {
        let mut r = vec![0u8; 71];
        r[0..4].copy_from_slice(&id.to_le_bytes());
        r[4] = kind;
        let bytes = file.as_bytes();
        let n = bytes.len().min(63);
        r[5..5 + n].copy_from_slice(&bytes[..n]);
        r[69..71].copy_from_slice(&string_id.to_le_bytes());
        r
    }

    fn portal(id: u16, platform: u32, x: u16, y: u16, flags: u8) -> Vec<u8> {
        let mut r = vec![0u8; 13];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2..6].copy_from_slice(&platform.to_le_bytes());
        r[6..8].copy_from_slice(&x.to_le_bytes());
        r[8..10].copy_from_slice(&y.to_le_bytes());
        r[10] = flags;
        r
    }

    fn text(id: u16, language: u8, tag: &str, content: &str) -> Vec<u8> {
        let mut r = vec![0u8; 566];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = language;
        let tag = tag.as_bytes();
        let n = tag.len().min(49);
        r[4..4 + n].copy_from_slice(&tag[..n]);
        let content = content.as_bytes();
        let n = content.len().min(511);
        r[54..54 + n].copy_from_slice(&content[..n]);
        r
    }

    /// A 17-byte `quests` row; the sort order is the id, so a change is visible.
    fn quest(id: u32, parent: u32, main: u8, title: u16, detail: u16) -> Vec<u8> {
        let mut r = vec![0u8; 17];
        r[0..4].copy_from_slice(&id.to_le_bytes());
        r[4..8].copy_from_slice(&parent.to_le_bytes());
        r[8] = main;
        r[9..11].copy_from_slice(&title.to_le_bytes());
        r[11..13].copy_from_slice(&detail.to_le_bytes());
        r[13..17].copy_from_slice(&id.to_le_bytes());
        r
    }

    fn database() -> Database {
        Database::parse(&cff(&[
            (
                PLATFORMS,
                1,
                [
                    platform(63, 1, "Campaign\\000_Greyfell", 1),
                    platform(1, 1, "Campaign\\001_liannon", 2),
                ]
                .concat(),
            ),
            (PORTALS, 1, portal(1117, 1, 114, 23, 1)),
            (
                QUESTS,
                1,
                [quest(424, 0, 1, 100, 101), quest(425, 424, 0, 102, 103)].concat(),
            ),
            (
                TEXT,
                1,
                [
                    text(200, 1, "captain001", "Aonirs light be with you."),
                    text(200, 2, "captain001", "Aonirs Licht sei mit Euch."),
                    text(100, 1, "quest424", "To Greyfell"),
                    text(101, 1, "", "The road north."),
                    text(102, 1, "quest425", "Follow the path"),
                    text(103, 1, "", "Through the mountains."),
                ]
                .concat(),
            ),
        ]))
        .expect("the fixture parses")
    }

    fn data() -> CampaignData {
        CampaignData::from_database(database(), Path::new("C:\\install"), None, Vec::new())
    }

    /// Merge the edit set over a fresh fixture through the reader and the merge the game uses.
    fn merged(edits: &DocEdits) -> Database {
        let overlays: Vec<sf_mod::TextOverlay> = crate::dbedit::overlay::overlay_files(edits)
            .into_iter()
            .filter_map(|(chunk, json)| sf_mod::TextOverlay::parse(chunk, json.as_bytes()).ok())
            .collect();
        let mods = [sf_mod::ModOverlay {
            mod_id: "test".to_string(),
            overlays,
        }];
        sf_mod::merge_text_overlays(database(), &mods)
            .expect("the overlay merges")
            .database
    }

    #[test]
    fn a_text_edit_is_a_row_set_that_replaces_one_language() {
        let data = data();
        let edit = TextEdit::for_tag(&data, "captain001", 1).expect("the tag is in the table");
        assert_eq!(edit.text_id, 200);
        let rows = text_edit_rows(&data, &edit).expect("the rows build");
        assert_eq!(rows.len(), 2);
        let changed = TextEdit {
            text: "Aonir's light be with you.".to_string(),
            ..edit
        };
        let rows = text_edit_rows(&data, &changed).expect("the rows build");
        assert_eq!(
            rows[0].get("String"),
            Some(&Value::String("Aonir's light be with you.".to_string()))
        );
        // The other language keeps its own text.
        assert_eq!(
            rows[1].get("String"),
            Some(&Value::String("Aonirs Licht sei mit Euch.".to_string()))
        );

        let edits = text_edit_set(&data, &changed).expect("the set builds");
        let database = merged(&edits);
        let after =
            CampaignData::from_database(database, Path::new("C:\\install"), None, Vec::new());
        assert_eq!(
            after.tag_text("captain001", 1, ""),
            "Aonir's light be with you."
        );
        assert_eq!(
            after.tag_text("captain001", 2, ""),
            "Aonirs Licht sei mit Euch."
        );
        assert_eq!(after.texts.len(), 5, "no row was appended");
        assert_eq!(after.texts.get(&200).map(Vec::len), Some(2));
    }

    #[test]
    fn a_text_edit_of_a_missing_language_or_id_is_refused() {
        let data = data();
        let missing_language = TextEdit {
            text_id: 200,
            language: 5,
            text: "x".to_string(),
        };
        assert!(text_edit_rows(&data, &missing_language).is_err());
        let missing_id = TextEdit {
            text_id: 999,
            language: 1,
            text: "x".to_string(),
        };
        assert!(text_edit_rows(&data, &missing_id).is_err());
        // A text the 512-byte field cannot hold is refused by the same validator the grid uses.
        let long = TextEdit {
            text_id: 200,
            language: 1,
            text: "x".repeat(600),
        };
        assert!(text_edit_rows(&data, &long).is_err());
    }

    #[test]
    fn a_written_text_edit_round_trips_through_the_reader() {
        let data = data();
        let edit = TextEdit {
            text_id: 200,
            language: 1,
            text: "Aonir's light be with you.".to_string(),
        };
        let dir = std::env::temp_dir().join(format!("sf-campaign-text-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_text_edit(&data, &edit, &dir).expect("the overlay writes");
        assert!(path.ends_with("data/2016.json"), "{}", path.display());
        let bytes = std::fs::read(&path).expect("the file is there");
        let overlay = sf_mod::TextOverlay::parse(TEXT, &bytes).expect("the reader takes it");
        assert_eq!(overlay.row_sets.len(), 1);
        assert_eq!(overlay.row_sets[0].key, 200);
        assert_eq!(overlay.row_sets[0].rows.len(), 2);
        assert!(overlay.rows.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_map_keeps_the_rows_of_the_first_in_the_mod_files() {
        let data = data();
        let dir = std::env::temp_dir().join(format!("sf-campaign-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ChainStart {
            campaign: "Own".to_string(),
            platform: 91,
            stem: "a_first".to_string(),
        }
        .write(&data, &dir)
        .expect("the first map's row writes");
        for (platform, portal, from) in [(92, 1501, 91), (93, 1502, 92)] {
            // The rows the earlier adds wrote are not in the loaded fixture: the platform the
            // portal leaves from is the fixture's own.
            let add = ChainAdd {
                campaign: "Own".to_string(),
                platform,
                stem: format!("m{platform}"),
                from_platform: if from == 91 || from == 92 { 1 } else { from },
                portal_id: portal,
                arrival: (5, 6),
            };
            add.write(&data, &dir).expect("the rows write");
        }
        let read = |chunk: u16| {
            let bytes = std::fs::read(dir.join("data").join(sf_mod::TextOverlay::file_name(chunk)))
                .expect("the file");
            crate::dbedit::overlay::import_overlay(chunk, &bytes).expect("it reads back")
        };
        let platforms = read(PLATFORMS);
        let portals = read(PORTALS);
        for key in [91, 92, 93] {
            assert!(
                platforms.rows.contains_key(&(PLATFORMS, key)),
                "platform {key}"
            );
        }
        for key in [1501, 1502] {
            assert!(portals.rows.contains_key(&(PORTALS, key)), "portal {key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_first_map_refuses_a_taken_platform_and_an_unsafe_name() {
        let data = data();
        let start = |platform, campaign: &str, stem: &str| ChainStart {
            campaign: campaign.to_string(),
            platform,
            stem: stem.to_string(),
        };
        assert!(
            start(1, "Own", "m").check(&data).is_err(),
            "platform 1 is taken"
        );
        assert!(start(95, "Own/x", "m").check(&data).is_err());
        assert!(start(95, "Own", "..").check(&data).is_err());
        let edits = start(95, "Own", "first").edits(&data).expect("builds");
        assert_eq!(edits.rows.len(), 1);
    }

    #[test]
    fn adding_a_map_writes_the_platform_and_the_portal_row() {
        let data = data();
        let add = ChainAdd {
            campaign: "Campaign".to_string(),
            platform: 90,
            stem: "028_new_map".to_string(),
            from_platform: 1,
            portal_id: 1500,
            arrival: (10, 20),
        };
        let edits = add.edits(&data).expect("the rows build");
        assert_eq!(edits.rows.len(), 2);
        let database = merged(&edits);
        let after =
            CampaignData::from_database(database, Path::new("C:\\install"), None, Vec::new());
        assert_eq!(
            after.platforms.get(&90).map(|r| r.file.as_str()),
            Some("Campaign\\028_new_map")
        );
        assert_eq!(
            after.portals.get(&1500).map(|p| (p.platform, p.x, p.y)),
            Some((90, 10, 20))
        );
        // The new map is a node of the campaign's chain.
        let chain = Chain::build(&after, "Campaign");
        assert!(chain.index_of(90).is_some());
        assert_eq!(chain.maps.len(), 3);
        assert!(add.unwritten().iter().any(|n| n.contains("portal record")));
    }

    #[test]
    fn a_taken_key_or_an_unsafe_name_is_refused() {
        let data = data();
        let taken_platform = ChainAdd {
            campaign: "Campaign".to_string(),
            platform: 1,
            stem: "028_new_map".to_string(),
            from_platform: 63,
            portal_id: 1500,
            arrival: (1, 1),
        };
        assert!(taken_platform.check(&data).is_err());
        let taken_portal = ChainAdd {
            campaign: "Campaign".to_string(),
            platform: 90,
            stem: "028_new_map".to_string(),
            from_platform: 63,
            portal_id: 1117,
            arrival: (1, 1),
        };
        assert!(taken_portal.check(&data).is_err());
        let unknown_source = ChainAdd {
            campaign: "Campaign".to_string(),
            platform: 90,
            stem: "028_new_map".to_string(),
            from_platform: 999,
            portal_id: 1500,
            arrival: (1, 1),
        };
        assert!(unknown_source.check(&data).is_err());
        let unsafe_name = ChainAdd {
            campaign: "..".to_string(),
            platform: 90,
            stem: "028_new_map".to_string(),
            from_platform: 63,
            portal_id: 1500,
            arrival: (1, 1),
        };
        assert!(unsafe_name.check(&data).is_err());
        assert!(!is_plain_name("a/b"));
        assert!(is_plain_name("028_new_map"));
    }

    #[test]
    fn a_quest_row_edit_is_a_rows_entry_and_merges() {
        let data = data();
        let mut row = QuestRow::of(&data, 425).expect("425 is in the table");
        assert_eq!(
            row,
            QuestRow {
                id: 425,
                parent: 424,
                main: false,
                title: 102,
                detail: 103,
                sort: 425
            }
        );
        row.parent = 424;
        row.main = true;
        row.title = 100;
        row.sort = 7;
        let edits = row.edit_set(&data).expect("the row builds");
        assert_eq!(edits.rows.len(), 1, "a quest row is a per-field entry");
        assert!(edits.row_sets.is_empty());
        assert!(edits.rows.contains_key(&(QUESTS, 425)));
        let after =
            CampaignData::from_database(merged(&edits), Path::new("C:\\install"), None, Vec::new());
        let definition = after.quests.get(&425).copied().expect("425 survives");
        assert_eq!(
            (definition.parent, definition.main, definition.sort),
            (424, true, 7)
        );
        assert_eq!(after.quest_title(425, 1), "To Greyfell");
        // The parent row keeps its own fields.
        assert_eq!(after.quests.get(&424), data.quests.get(&424));
    }

    #[test]
    fn a_new_quest_is_added_and_checked() {
        let data = data();
        let mut row = QuestRow::free(&data);
        assert_eq!(row.id, 426);
        row.parent = 424;
        row.title = 100;
        row.detail = 101;
        let edits = row.add_set(&data).expect("the new row builds");
        let after =
            CampaignData::from_database(merged(&edits), Path::new("C:\\install"), None, Vec::new());
        let definition = after.quests.get(&426).copied().expect("426 is added");
        assert_eq!((definition.parent, definition.title), (424, 100));
        assert_eq!(after.quest_title(426, 1), "To Greyfell");

        // A taken key is refused.
        let taken = QuestRow { id: 424, ..row };
        assert!(taken.add_set(&data).is_err());
        // A parent the table does not carry is refused.
        let orphan = QuestRow {
            id: 500,
            parent: 999,
            ..row
        };
        assert!(orphan.add_set(&data).is_err());
        // A parent inside the row's own subtree is refused (425 is 424's step).
        let cycle = QuestRow {
            parent: 425,
            ..QuestRow::of(&data, 424).expect("424 is in the table")
        };
        assert!(cycle.edit_set(&data).is_err());
        // A new text id must already be a row of the text table, because this edit writes no text.
        let missing_text = QuestRow {
            id: 501,
            title: 9999,
            ..row
        };
        assert!(missing_text.add_set(&data).is_err());
    }

    #[test]
    fn a_quest_with_steps_is_not_removed_and_an_empty_row_set_drops_a_leaf() {
        let data = data();
        let parent = QuestRemoval { id: 424 };
        assert_eq!(parent.children(&data), vec![425]);
        let error = parent.check(&data).expect_err("424 has a step");
        assert!(error.contains("425"), "{error}");

        let leaf = QuestRemoval { id: 425 };
        let edits = leaf.edits(&data).expect("a leaf may go");
        assert!(edits.rows.is_empty());
        assert_eq!(
            edits.row_sets.get(&(QUESTS, 425)).map(Vec::len),
            Some(0),
            "an empty row set is the format's removal"
        );
        let after =
            CampaignData::from_database(merged(&edits), Path::new("C:\\install"), None, Vec::new());
        assert!(!after.quests.contains_key(&425));
        assert!(after.quests.contains_key(&424));
        assert!(QuestRemoval { id: 999 }.edits(&data).is_err());
    }

    #[test]
    fn a_new_text_row_is_a_row_set_in_every_language() {
        let data = data();
        assert_eq!(data.languages(), vec![1, 2]);
        let ids = NewText::free_ids(&data, 2);
        assert_eq!(ids, vec![201, 202]);
        let new = NewText {
            text_id: ids[0],
            tag: "captain004".to_string(),
            text: "Aonir's light be with you.".to_string(),
            language: 1,
        };
        let rows = new.rows(&data).expect("the rows build");
        assert_eq!(rows.len(), 2, "one row per language the table carries");
        assert_eq!(rows[0].get("Language"), Some(&Value::from(1)));
        assert_eq!(
            rows[0].get("String"),
            Some(&Value::String("Aonir's light be with you.".to_string()))
        );
        assert_eq!(
            rows[1].get("String"),
            Some(&Value::String("Aonir's light be with you.".to_string())),
            "the other language holds the same text until it is translated, never an empty line"
        );
        assert_eq!(
            rows[1].get("Tag"),
            Some(&Value::String("captain004".to_string()))
        );
        assert_eq!(rows[0].get("Dialog"), Some(&Value::from(0)));

        let edits = new_texts_set(&data, std::slice::from_ref(&new)).expect("the set builds");
        let after =
            CampaignData::from_database(merged(&edits), Path::new("C:\\install"), None, Vec::new());
        assert_eq!(
            after.texts.len(),
            data.texts.len() + 1,
            "the id is appended"
        );
        assert_eq!(after.tag_id("captain004"), Some(201));
        assert_eq!(after.text(201, 1), Some("Aonir's light be with you."));
        assert_eq!(
            after.text(201, 2),
            Some("Aonir's light be with you."),
            "the same text in every language until translated"
        );
        // The rows the table already had are untouched.
        assert_eq!(after.text(200, 1), data.text(200, 1));
        assert_eq!(after.texts.get(&200).map(Vec::len), Some(2));
    }

    #[test]
    fn a_new_text_row_needs_a_free_id_a_known_language_and_a_fitting_text() {
        let data = data();
        let taken = NewText {
            text_id: 200,
            tag: "captain001".to_string(),
            text: "x".to_string(),
            language: 1,
        };
        assert!(taken.check(&data).is_err());
        let zero = NewText {
            text_id: 0,
            ..taken.clone()
        };
        assert!(zero.check(&data).is_err());
        let language = NewText {
            text_id: 300,
            language: 4,
            ..taken.clone()
        };
        assert!(language.check(&data).is_err());
        let long = NewText {
            text_id: 300,
            text: "x".repeat(600),
            ..taken.clone()
        };
        assert!(long.check(&data).is_err());
        let tag = NewText {
            text_id: 300,
            tag: "x".repeat(60),
            ..taken
        };
        assert!(tag.check(&data).is_err());
        // Two rows of one id in one set are refused, because the second would drop the first.
        let first = NewText {
            text_id: 300,
            tag: "a".to_string(),
            text: "one".to_string(),
            language: 1,
        };
        let second = NewText {
            text: "two".to_string(),
            ..first.clone()
        };
        assert!(new_texts_set(&data, &[first, second]).is_err());
    }

    #[test]
    fn a_written_new_text_row_round_trips_and_a_second_write_keeps_the_first() {
        let data = data();
        let dir = std::env::temp_dir().join(format!("sf-campaign-newtext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = NewText {
            text_id: 201,
            tag: "captain004".to_string(),
            text: "One".to_string(),
            language: 1,
        };
        let path = write_new_texts(&data, &[first], &dir).expect("the row writes");
        assert!(path.ends_with("data/2016.json"), "{}", path.display());
        let second = NewText {
            text_id: 202,
            tag: "captain005".to_string(),
            text: "Two".to_string(),
            language: 1,
        };
        write_new_texts(&data, &[second], &dir).expect("the second row writes");
        let bytes = std::fs::read(&path).expect("the file is there");
        let overlay = sf_mod::TextOverlay::parse(TEXT, &bytes).expect("the reader takes it");
        let keys: Vec<u64> = overlay.row_sets.iter().map(|set| set.key).collect();
        assert_eq!(
            keys,
            vec![201, 202],
            "the first row survived the second write"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_quest_accepts_the_text_rows_written_in_the_same_step() {
        let data = data();
        let mut row = QuestRow::free(&data);
        assert_eq!(row.id, 426);
        row.title = 201;
        row.detail = 202;
        assert!(
            row.add_set(&data).is_err(),
            "without the pending ids the text is missing"
        );
        let edits = row
            .add_set_with(&data, &[201, 202])
            .expect("the pending rows are accepted");
        let after =
            CampaignData::from_database(merged(&edits), Path::new("C:\\install"), None, Vec::new());
        assert_eq!(after.quests.get(&426).map(|q| q.title), Some(201));
    }

    /// The real install: a quest's title edit and a map added to the base campaign, both written
    /// as overlays and read back through the merge.
    #[test]
    fn the_corpus_text_and_chain_edits_round_trip() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let data = CampaignData::load(Path::new(&install), None).expect("the install loads");
        // Quest 424 "To Greyfell" is the first main quest (QUEST-01-6).
        let mut edit = TextEdit::for_quest(&data, 424, false, 1).expect("424 has a title");
        let before = edit.text.clone();
        edit.text = format!("{before} (edited)");
        let dir = std::env::temp_dir().join(format!("sf-campaign-corpus-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_text_edit(&data, &edit, &dir).expect("the overlay writes");
        assert!(path.is_file());

        let add = ChainAdd {
            campaign: "Campaign".to_string(),
            platform: 250,
            stem: "028_editor_probe".to_string(),
            from_platform: 63,
            portal_id: 1600,
            arrival: (100, 120),
        };
        let files = add.write(&data, &dir).expect("the chain rows write");
        assert_eq!(files.len(), 2);

        // A quest definition row (2061): quest 425 "Follow the path" gets the main flag and a new
        // sort order, and the overlay file is the one the merge reads.
        let mut row = QuestRow::of(&data, 425).expect("425 is in the table");
        row.main = true;
        row.sort = 700;
        let quest_edits = row.edit_set(&data).expect("the quest row builds");
        let path = write_quest_edits(&quest_edits, &dir).expect("the quest overlay writes");
        assert!(path.ends_with("data/2061.json"), "{}", path.display());

        // Read the files back the way the game's loader does.
        let mut overlays = Vec::new();
        for chunk in [TEXT, PLATFORMS, PORTALS, QUESTS] {
            let path = dir.join("data").join(sf_mod::TextOverlay::file_name(chunk));
            let bytes = std::fs::read(&path).expect("a file per chunk");
            overlays.push(sf_mod::TextOverlay::parse(chunk, &bytes).expect("the reader takes it"));
        }
        let base = Database::load(
            [
                Path::new(&install)
                    .join("shard0")
                    .join("data")
                    .join("GameData.cff"),
                Path::new(&install).join("data").join("GameData.cff"),
            ]
            .iter()
            .find(|p| p.is_file())
            .expect("the install has GameData.cff"),
        )
        .expect("the database loads");
        let mods = [sf_mod::ModOverlay {
            mod_id: "probe".to_string(),
            overlays,
        }];
        let merged = sf_mod::merge_text_overlays(base, &mods)
            .expect("the overlays merge")
            .database;
        let after = CampaignData::from_database(merged, Path::new(&install), None, Vec::new());
        assert_eq!(after.quest_title(424, 1), format!("{before} (edited)"));
        assert_eq!(after.quest_title(424, 2), data.quest_title(424, 2));
        // The quest row edit merged: the main flag and the sort order changed, the rest stayed.
        let definition = after.quests.get(&425).copied().expect("425 survives");
        assert!(definition.main);
        assert_eq!(definition.sort, 700);
        assert_eq!(definition.parent, data.quests[&425].parent);
        assert_eq!(definition.title, data.quests[&425].title);
        // The tutorial row is table 2052's `Type` 0 `Campaign\tutorial`, and it is a start slot.
        assert_eq!(after.tutorial_platform("Campaign"), Some(78));
        assert_eq!(
            after.platforms.get(&250).map(|r| r.file.as_str()),
            Some("Campaign\\028_editor_probe")
        );
        assert_eq!(after.portals.get(&1600).map(|p| p.platform), Some(250));
        let chain = Chain::build(&after, "Campaign");
        assert_eq!(chain.maps.len(), 22);
        assert!(chain.index_of(250).is_some());
        // The added row is the campaign's last map in table order.
        assert_eq!(chain.maps.last().map(|m| m.platform), Some(250));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
