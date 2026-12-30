// SPDX-License-Identifier: GPL-3.0-or-later
//! The quest book inside a player's save (`QUEST-01-2`, `SAVE-01-15`).
//!
//! A save carries the live player database as one platform dump named `DB.sav` (a `0x24`
//! chunk, `SAVE-01-15`). Its chunk **`0x0812` version 2** is the quest book: `u32 head` (the
//! next running index, the engine's `DB+0x25C`), `u32 n`, then `n` rows of
//! `{player u32, quest u32, state u32, solvedCounter u16, order u16, spare u16}` — 18 bytes,
//! keyed by `(player, quest)`. `sf-gamesave`'s [`QuestBook`] is that codec; this module only
//! finds the chunk in a save, offers the rows for editing, and writes the book back.
//!
//! A row's `state` is `kDbQuestState`: 0 unknown, 1 unsolvable, 2 known, 3 active, 4 solved
//! (`QUEST-01-2`). **The book has no "step" field**: a step is a child quest with its own row
//! (`QUEST-01-1`: table 2061 nests quests by `ParentQuestID`), so the tree the view draws comes
//! from the quest definitions and the state comes from the row. No timestamp is stored.
//!
//! # Why the write is a chunk patch and not `sf-gamesave`'s save writer
//!
//! `sf-gamesave` writes the book only through `SaveSession::save_with_state(&World, …)`: its
//! script edits are reached from a loaded world, because a full resave writes the cell array,
//! figures, objects and clock from that world. The editor edits a book, not a world, so it uses
//! the general writer `sf_save::SaveFile::write_with_edits`, which replaces one chunk payload
//! and copies every other byte (recompressing the dump's zlib stream with the source's own flag;
//! a save written with no change is the source file, byte for byte). The container has no
//! checksum — a v3 descriptor is `{id, flags, dataSize, version, decompressedSize}` (`sf-io`
//! `chunkfile`) — and a row is a fixed 18 bytes, so editing a state or counter is a same-length
//! patch. Nothing else is touched: the `0x2F` save-info timestamp and screenshot keep the values
//! the source save had.
//!
//! # Reading
//!
//! The book is read the way `docs/DECISIONS.md` D21c requires: a save the strict reader refuses
//! is opened with `SaveFile::parse_preserving`, the reason is kept in [`QuestSave::notes`], and
//! every byte of the refused chunk is still written back verbatim. A save without a `0x0812`
//! chunk (a character save, or a map save written before the player database was carried) is
//! refused by name rather than shown as an empty book.
//!
//! # An edit and the game's rules
//!
//! [`QuestSave::apply`] writes what a [`Plan`] computed: the one row of a plain edit, or the
//! quest, its steps, its parents and the following step of a rules edit (`QUEST-01-4`). A write to
//! a quest the book has no row for **adds** the row the game would add: the running index comes
//! from the book's head word and the head counts up (`0x00650FD0`), so the payload grows by 18
//! bytes per row (the chunk writer carries the new size). One edit is one undo step: the book is
//! snapshotted before a change and [`QuestSave::undo`] restores it.

use std::path::{Path, PathBuf};

use sf_gamesave::scripts::{
    QuestBook, QuestRow, HUMAN_PLAYER, QUEST_BOOK_CHUNK_ID, QUEST_BOOK_VERSION,
};
use sf_save::{ChunkEdit, DumpEdit, SaveEdits, SaveFile};

use crate::savegame::rules::{Counter, Plan};

/// `kDbQuestState` (`QUEST-01-2`; the engine's `kDbQuestState*` constants, `SCRIPT-01-20`).
///
/// The word is kept as it is on disk: a save may carry a value the five constants do not name,
/// and an editor must show and preserve it rather than fold it into "unknown".
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QuestState(pub u32);

impl QuestState {
    pub const UNKNOWN: QuestState = QuestState(0);
    pub const UNSOLVABLE: QuestState = QuestState(1);
    pub const KNOWN: QuestState = QuestState(2);
    pub const ACTIVE: QuestState = QuestState(3);
    pub const SOLVED: QuestState = QuestState(4);

    /// The five states the engine names, in the order of their values.
    pub const NAMED: [QuestState; 5] = [
        QuestState::UNKNOWN,
        QuestState::UNSOLVABLE,
        QuestState::KNOWN,
        QuestState::ACTIVE,
        QuestState::SOLVED,
    ];

    /// The state the engine's constants name, or `None` for any other word.
    pub fn named(self) -> Option<&'static str> {
        match self.0 {
            0 => Some("unknown"),
            1 => Some("unsolvable"),
            2 => Some("known"),
            3 => Some("active"),
            4 => Some("solved"),
            _ => None,
        }
    }

    /// The label the view draws: the constant's name, or the raw word.
    pub fn label(self) -> String {
        match self.named() {
            Some(name) => name.to_string(),
            None => format!("state {}", self.0),
        }
    }
}

impl std::fmt::Display for QuestState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label())
    }
}

/// The state word of a book row.
pub fn row_state(row: &QuestRow) -> QuestState {
    QuestState(row.state)
}

/// How many undo steps one open save keeps.
pub const UNDO_LIMIT: usize = 64;

/// What applying a rules plan did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    /// The writes the plan asked for.
    pub writes: usize,
    /// How many of them added a row.
    pub created: usize,
    /// Whether the book differs from before the edit (a plan that changes nothing leaves no undo
    /// step and no dirty mark).
    pub changed: bool,
}

/// Whether a row belongs to the human player (the player database's head word, `SAVE-01`).
pub fn is_human(player: u32) -> bool {
    player == HUMAN_PLAYER
}

/// What a write did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteReport {
    /// The file written. It is never the file that was read.
    pub path: PathBuf,
    /// The file's size in bytes.
    pub bytes: usize,
    /// The book payload differs from the source's (and so the dump was rewritten). `false` means
    /// the copy is the source's own bytes and no quest changed.
    pub changed: bool,
    /// The rows the written book has (`head` included below).
    pub rows: usize,
    /// How many rows the edit added (0 for an edit that only changed states).
    pub added: usize,
    /// The next running index the written book carries.
    pub head: u32,
}

/// A save opened for quest-book editing: the book, the save it came from, and the writer.
#[derive(Clone, Debug)]
pub struct QuestSave {
    /// The file that was read; never written.
    source_path: PathBuf,
    /// The outer `0x1C` name chunk: the map the save was made on (`map\Campaign3\P209_Kathai.map`).
    map_path: String,
    /// The platform dumps the save carries, in slot order.
    dumps: Vec<String>,
    /// The player-database dump the book was found in (the engine's `DB.sav`, `SAVE-01-15`).
    db_dump: String,
    /// The book chunk's full v3 id word (slot 0, so `0x0812`).
    book_chunk: u32,
    /// The book as it is being edited.
    book: QuestBook,
    /// The book as the save held it, to tell an edit from a re-write.
    original: QuestBook,
    /// The books before each edit, newest last (one snapshot per edit, [`UNDO_LIMIT`] kept).
    history: Vec<QuestBook>,
    /// The books an undo took back, newest last: redo restores them (EDAUD-02).
    redo: Vec<QuestBook>,
    /// The book payload as read; a write must keep its length.
    payload: Vec<u8>,
    /// What the save reader did not decode, and why (D21c: kept, never dropped).
    notes: Vec<String>,
    /// The parsed save the writer copies from.
    file: SaveFile,
}

impl QuestSave {
    /// Open a save file and read its quest book.
    pub fn open(path: &Path) -> Result<QuestSave, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        QuestSave::from_bytes(path, &bytes)
    }

    /// [`QuestSave::open`] on an image already in memory (the same read the test corpus uses).
    pub fn from_bytes(path: &Path, bytes: &[u8]) -> Result<QuestSave, String> {
        let name = path.display();
        let mut notes = Vec::new();
        let file = match SaveFile::parse(bytes) {
            Ok(file) => file,
            Err(strict) => {
                let file = SaveFile::parse_preserving(bytes)
                    .map_err(|e| format!("{name}: {e} (the strict reader said: {strict})"))?;
                notes.push(format!(
                    "the strict reader refused part of the file ({strict}); the save was opened preserving \
                     that part's bytes"
                ));
                file
            }
        };
        for note in &file.notes {
            notes.push(note.note.clone());
        }

        let dumps = file.dump_names();
        let mut found: Option<(String, u32, u16, Vec<u8>)> = None;
        for dump_name in &dumps {
            let Ok(dump) = file.dump(dump_name) else {
                continue;
            };
            let chunk = dump
                .chunks
                .iter()
                .find(|c| c.base_id == QUEST_BOOK_CHUNK_ID && c.slot == 0);
            if let Some(chunk) = chunk {
                found = Some((
                    dump_name.clone(),
                    chunk.id,
                    chunk.version,
                    chunk.payload.clone(),
                ));
                break;
            }
        }
        let Some((db_dump, book_chunk, version, payload)) = found else {
            return Err(format!(
                "{name}: the save holds no quest book; a map save carries it in the player database DB.sav"
            ));
        };
        if version != QUEST_BOOK_VERSION {
            return Err(format!(
                "{name}: the quest book is version {version}, only \
                 version {QUEST_BOOK_VERSION} is read"
            ));
        }
        let book = QuestBook::decode(&payload).map_err(|e| format!("{name}: {e}"))?;
        let map_path = file
            .map_name
            .as_ref()
            .map(|n| n.text.clone())
            .unwrap_or_default();
        Ok(QuestSave {
            source_path: path.to_path_buf(),
            map_path,
            dumps,
            db_dump,
            book_chunk,
            original: book.clone(),
            book,
            history: Vec::new(),
            redo: Vec::new(),
            payload,
            notes,
            file,
        })
    }

    /// The file the book was read from.
    pub fn source_path(&self) -> &Path {
        &self.source_path
    }

    /// The map the save was made on, as the `0x1C` chunk spells it (empty when the chunk is
    /// missing or not a string).
    pub fn map_path(&self) -> &str {
        &self.map_path
    }

    /// The platform dumps the save carries, in slot order (`DB.sav` first in the measured
    /// campaign-3 save, then one per visited map).
    pub fn dumps(&self) -> &[String] {
        &self.dumps
    }

    /// The player-database dump the book lives in (`DB.sav`).
    pub fn db_dump(&self) -> &str {
        &self.db_dump
    }

    /// The running index the book will hand to its next row (`DB+0x25C`).
    pub fn head(&self) -> u32 {
        self.book.head
    }

    /// The book's rows in file order, with the edits applied.
    pub fn rows(&self) -> &[QuestRow] {
        &self.book.rows
    }

    /// Whether anything was edited since the read (or since the last write, [`QuestSave::mark_written`]).
    pub fn is_dirty(&self) -> bool {
        self.book != self.original
    }

    /// Take the edited book as written: after it, [`QuestSave::is_dirty`] is about edits made
    /// since this write, and a second write compares against what is now on disk.
    pub fn mark_written(&mut self) {
        self.original = self.book.clone();
        self.payload = self.book.encode();
    }

    /// What the save reader did not decode, and why.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The row of one `(player, quest)`.
    pub fn row(&self, player: u32, quest: u32) -> Option<&QuestRow> {
        self.book
            .rows
            .iter()
            .find(|r| r.player == player && r.quest == quest)
    }

    /// Change a row's state. `false` when the book has no such row.
    ///
    /// This writes the row and nothing else: the game's dependent changes are [`QuestSave::apply`]
    /// with a [`Plan`]. One change is one undo step.
    pub fn set_state(&mut self, player: u32, quest: u32, state: QuestState) -> bool {
        let index = self
            .book
            .rows
            .iter()
            .position(|r| r.player == player && r.quest == quest);
        let Some(index) = index else {
            return false;
        };
        if self
            .book
            .rows
            .get(index)
            .is_some_and(|r| r.state == state.0)
        {
            return true;
        }
        self.snapshot();
        if let Some(row) = self.book.rows.get_mut(index) {
            row.state = state.0;
        }
        true
    }

    /// Change a row's solved counter (`QuestSolve` increments it, `QUEST-01-4`). `false` when the
    /// book has no such row.
    pub fn set_counter(&mut self, player: u32, quest: u32, counter: u16) -> bool {
        let index = self
            .book
            .rows
            .iter()
            .position(|r| r.player == player && r.quest == quest);
        let Some(index) = index else {
            return false;
        };
        if self
            .book
            .rows
            .get(index)
            .is_some_and(|r| r.counter == counter)
        {
            return true;
        }
        self.snapshot();
        if let Some(row) = self.book.rows.get_mut(index) {
            row.counter = counter;
        }
        true
    }

    /// The plan for a state edit of `quest` for `player`, computed from the book as it is now
    /// (`QUEST-01-4`). Nothing changes here; [`QuestSave::apply`] performs it.
    pub fn plan(
        &self,
        tree: &crate::savegame::rules::QuestTree,
        player: u32,
        quest: u32,
        target: QuestState,
        flags: crate::savegame::rules::Flags,
    ) -> Plan {
        Plan::of(&self.book, tree, player, quest, target, flags)
    }

    /// The plan for writing one row and nothing else (the rules turned off).
    pub fn plan_single(&self, player: u32, quest: u32, target: QuestState) -> Plan {
        Plan::single(&self.book, player, quest, target)
    }

    /// Apply a plan to the open book. The whole edit is one undo step, and a plan that changes
    /// nothing leaves no undo step behind.
    pub fn apply(&mut self, player: u32, plan: &Plan) -> ApplyReport {
        let before = self.book.clone();
        let mut created = 0;
        for write in &plan.writes {
            let index = self
                .book
                .rows
                .iter()
                .position(|r| r.player == player && r.quest == write.quest);
            match index {
                Some(index) => {
                    let increment = write.counter == Counter::PlusOne;
                    if let Some(row) = self.book.rows.get_mut(index) {
                        row.state = write.state.0;
                        if increment {
                            row.counter = row.counter.saturating_add(1);
                        }
                    }
                }
                None => {
                    let order = u16::try_from(self.book.head).unwrap_or(u16::MAX);
                    let row = QuestRow {
                        player,
                        quest: write.quest,
                        state: write.state.0,
                        counter: if write.counter == Counter::PlusOne {
                            1
                        } else {
                            0
                        },
                        order,
                        spare: 0,
                    };
                    // The rows are a keyed map on disk: ascending (player, quest) (SAVE-01-15).
                    let at = self
                        .book
                        .rows
                        .iter()
                        .position(|r| (r.player, r.quest) > (player, write.quest))
                        .unwrap_or(self.book.rows.len());
                    self.book.rows.insert(at, row);
                    self.book.head = self.book.head.saturating_add(1);
                    created += 1;
                }
            }
        }
        let changed = self.book != before;
        if changed {
            self.push_history(before);
        }
        ApplyReport {
            writes: plan.writes.len(),
            created,
            changed,
        }
    }

    /// The last edit undone; `false` when there is nothing to undo. The undone edit moves to the
    /// redo stack (EDAUD-02), and a new edit drops it, as every editor's redo does.
    pub fn undo(&mut self) -> bool {
        match self.history.pop() {
            Some(book) => {
                let current = self.book.clone();
                self.book = book;
                Self::push_bounded(&mut self.redo, current);
                true
            }
            None => false,
        }
    }

    /// The last undone edit brought back; `false` when there is nothing to redo (EDAUD-02).
    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some(book) => {
                let current = self.book.clone();
                self.book = book;
                Self::push_bounded(&mut self.history, current);
                true
            }
            None => false,
        }
    }

    /// Whether an edit can be undone.
    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    /// Whether an undone edit can be brought back.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// How many undo steps are kept.
    pub fn undo_depth(&self) -> usize {
        self.history.len()
    }

    /// Remember the book as it was before a change.
    fn snapshot(&mut self) {
        let current = self.book.clone();
        self.push_history(current);
    }

    fn push_history(&mut self, book: QuestBook) {
        // A new edit after an undo drops the redo branch, exactly as the buffer's does.
        self.redo.clear();
        Self::push_bounded(&mut self.history, book);
    }

    /// Push onto a bounded stack: the oldest entry falls off past [`UNDO_LIMIT`].
    fn push_bounded(stack: &mut Vec<QuestBook>, book: QuestBook) {
        if stack.len() >= UNDO_LIMIT {
            stack.remove(0);
        }
        stack.push(book);
    }

    /// The file an unedited copy is written to by default: `<save>_edited.<ext>` beside the
    /// source (`000_Greyfell_edited.sav`).
    pub fn default_output(&self) -> PathBuf {
        let stem = self
            .source_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "save".to_string());
        let name = match self.source_path.extension() {
            Some(ext) => format!("{stem}_edited.{}", ext.to_string_lossy()),
            None => format!("{stem}_edited.sav"),
        };
        self.source_path.with_file_name(name)
    }

    /// Write the edited book to `out` — a **new** file, never the one that was read.
    ///
    /// The write replaces the one `0x0812` payload of the save's player-database dump and copies
    /// every other byte. The payload may be longer than the one read: a rules edit adds the rows
    /// the game would add (18 bytes each, `QUEST-01-4`), and the chunk writer carries the new
    /// size and the dump's recompressed stream. A save whose book was not changed is written as an
    /// exact copy of the source.
    pub fn write(&self, out: &Path) -> Result<WriteReport, String> {
        if same_file(&self.source_path, out) {
            return Err(format!(
                "refusing to write over the save that was read ({}); name a new file",
                out.display()
            ));
        }
        let payload = self.book.encode();
        let changed = payload != self.payload;
        let edits = SaveEdits {
            outer: Vec::new(),
            dumps: vec![DumpEdit {
                file_name: self.db_dump.clone(),
                chunks: vec![ChunkEdit {
                    id: self.book_chunk,
                    payload,
                }],
            }],
        };
        let bytes = self
            .file
            .write_with_edits(&edits)
            .map_err(|e| format!("write {}: {e}", out.display()))?;
        std::fs::write(out, &bytes).map_err(|e| format!("write {}: {e}", out.display()))?;
        Ok(WriteReport {
            path: out.to_path_buf(),
            bytes: bytes.len(),
            changed,
            rows: self.book.rows.len(),
            added: self
                .book
                .rows
                .len()
                .saturating_sub(self.original.rows.len()),
            head: self.book.head,
        })
    }
}

/// Whether two paths name the same file. Both are canonicalised when they exist (that also
/// resolves `\\?\` and separators on Windows); a path that does not exist yet is compared as
/// written.
fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The table-2052 platform a dump name belongs to: `P209_Kathai.sav` is the map whose table
/// 2052 file ends in `P209_Kathai.map` (`campaign::data` carries the rows).
pub fn platform_of_dump(data: &crate::campaign::data::CampaignData, dump: &str) -> Option<u32> {
    let stem = match dump.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("sav") => stem,
        _ => dump,
    };
    platform_of_stem(data, stem)
}

/// The table-2052 platform whose map file has this stem (without `.map`).
pub fn platform_of_stem(data: &crate::campaign::data::CampaignData, stem: &str) -> Option<u32> {
    data.platform_order.iter().copied().find(|id| {
        data.platforms.get(id).is_some_and(|row| {
            let file = row.file.rsplit(['\\', '/']).next().unwrap_or(&row.file);
            let file = match file.rsplit_once('.') {
                Some((stem, ext)) if ext.eq_ignore_ascii_case("map") => stem,
                _ => file,
            };
            file.eq_ignore_ascii_case(stem)
        })
    })
}

/// The platform a save's own map path names (`map\Campaign3\P209_Kathai.map` -> table 2052's
/// row for `P209_Kathai`).
pub fn platform_of_map_path(
    data: &crate::campaign::data::CampaignData,
    map_path: &str,
) -> Option<u32> {
    let file = map_path.rsplit(['\\', '/']).next().unwrap_or(map_path);
    let stem = file.strip_suffix(".map").unwrap_or(file);
    platform_of_stem(data, stem)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// A v3 container over `(id word, version, payload)` chunks (uncompressed, as the format
    /// allows: a raw chunk repeats its size in the second size word).
    fn container(chunks: &[(u32, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for word in [0xDD72_DD12u32, 3, 1, 0xA1, 0] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        for (id, version, payload) in chunks {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(payload);
        }
        out
    }

    /// A saved string (`wstr`): `u32` length in u16 units, then the units.
    fn wstr(text: &str) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut out = Vec::new();
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    /// A `0x24` platform dump: the 63-byte name field, then the dump's own container.
    fn dump(name: &str, chunks: &[(u32, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0u8; 63];
        let bytes = name.as_bytes();
        let n = bytes.len().min(63);
        out[..n].copy_from_slice(&bytes[..n]);
        out.extend_from_slice(&container(chunks));
        out
    }

    fn book_chunk(book: &QuestBook) -> Vec<u8> {
        book.encode()
    }

    /// A map save with one platform dump and a `DB.sav` carrying the given book.
    fn save_image(book: &QuestBook) -> Vec<u8> {
        container(&[
            (0x1C, 2, wstr("map\\Campaign3\\P209_Kathai.map")),
            (
                0x24,
                1,
                dump(
                    "DB.sav",
                    &[
                        (0x07F5, 3, 0u32.to_le_bytes().to_vec()),
                        (0x0812, 2, book_chunk(book)),
                    ],
                ),
            ),
            (
                0x24 | (1 << 16),
                1,
                dump(
                    "P209_Kathai.sav",
                    &[(0x1770, 13, 0u32.to_le_bytes().to_vec())],
                ),
            ),
        ])
    }

    fn book() -> QuestBook {
        QuestBook {
            head: 3,
            rows: vec![
                QuestRow {
                    player: HUMAN_PLAYER,
                    quest: 424,
                    state: 3,
                    counter: 0,
                    order: 0,
                    spare: 0,
                },
                QuestRow {
                    player: HUMAN_PLAYER,
                    quest: 425,
                    state: 0,
                    counter: 0,
                    order: 1,
                    spare: 0,
                },
            ],
        }
    }

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("openforce-savequest-{}-{name}", std::process::id()))
    }

    #[test]
    fn a_save_opens_and_its_book_is_listed() {
        let image = save_image(&book());
        let save = QuestSave::from_bytes(Path::new("C:\\saves\\test.sav"), &image).unwrap();
        assert_eq!(save.db_dump(), "DB.sav");
        assert_eq!(save.dumps().len(), 2);
        assert_eq!(save.map_path(), "map\\Campaign3\\P209_Kathai.map");
        assert_eq!(save.head(), 3);
        assert_eq!(save.rows().len(), 2);
        assert_eq!(row_state(&save.rows()[0]), QuestState::ACTIVE);
        assert_eq!(row_state(&save.rows()[1]), QuestState::UNKNOWN);
        assert!(!save.is_dirty());
        assert_eq!(
            save.default_output(),
            Path::new("C:\\saves\\test_edited.sav")
        );
    }

    #[test]
    fn an_edited_book_is_written_to_a_new_file_and_only_the_state_word_changes() {
        let image = save_image(&book());
        let source = temp_file("source.sav");
        std::fs::write(&source, &image).unwrap();
        let mut save = QuestSave::open(&source).unwrap();
        assert!(save.set_state(HUMAN_PLAYER, 425, QuestState::SOLVED));
        assert!(save.set_counter(HUMAN_PLAYER, 425, 1));
        assert!(!save.set_state(HUMAN_PLAYER, 999, QuestState::SOLVED));
        assert!(save.is_dirty());

        let out = temp_file("edited.sav");
        let report = save.write(&out).unwrap();
        assert!(report.changed);
        assert_eq!(report.path, out);
        assert_eq!(report.rows, 2);
        assert_eq!(report.head, 3);

        let back = QuestSave::open(&out).unwrap();
        assert_eq!(row_state(&back.rows()[0]), QuestState::ACTIVE);
        assert_eq!(row_state(&back.rows()[1]), QuestState::SOLVED);
        assert_eq!(back.rows()[1].counter, 1);
        // Every row other than the edited one is the source's.
        assert_eq!(back.rows()[0], save.rows()[0]);
        // The book payload differs only in the edited row's two words.
        let before = QuestBook::decode(&save.payload).unwrap();
        assert_eq!(before.rows[1].state, 0);
        assert_eq!(before.rows[1].counter, 0);
        assert_eq!(back.book, save.book);

        // The other dump's chunks and the container are preserved: the written file parses and
        // re-seals to itself, and the platform dump still decodes to the source's chunk.
        let written = std::fs::read(&out).unwrap();
        let parsed = SaveFile::parse(&written).unwrap();
        assert_eq!(parsed.reseal().unwrap(), written);
        let source_file = SaveFile::parse(&image).unwrap();
        let other = parsed.dump("P209_Kathai.sav").unwrap();
        let source_other = source_file.dump("P209_Kathai.sav").unwrap();
        assert_eq!(other.chunks.len(), source_other.chunks.len());
        for (a, b) in other.chunks.iter().zip(&source_other.chunks) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.payload, b.payload);
        }
        // The DB dump's other chunks are untouched too.
        let db = parsed.dump("DB.sav").unwrap();
        let source_db = source_file.dump("DB.sav").unwrap();
        let vars = db.chunks.iter().find(|c| c.base_id == 0x07F5).unwrap();
        let source_vars = source_db
            .chunks
            .iter()
            .find(|c| c.base_id == 0x07F5)
            .unwrap();
        assert_eq!(vars.payload, source_vars.payload);

        // The source file is still what it was.
        assert_eq!(std::fs::read(&source).unwrap(), image);
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn writing_over_the_source_is_refused() {
        let image = save_image(&book());
        let source = temp_file("refuse.sav");
        std::fs::write(&source, &image).unwrap();
        let mut save = QuestSave::open(&source).unwrap();
        save.set_state(HUMAN_PLAYER, 424, QuestState::SOLVED);
        let error = save.write(&source).unwrap_err();
        assert!(error.contains("refusing to write over"), "{error}");
        assert_eq!(std::fs::read(&source).unwrap(), image);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn a_save_without_a_quest_book_is_refused_by_name() {
        let image = container(&[(0x1C, 2, wstr("map\\Campaign3\\P209_Kathai.map"))]);
        let error = QuestSave::from_bytes(Path::new("char.sav"), &image).unwrap_err();
        assert!(error.contains("no quest book"), "{error}");
    }

    #[test]
    fn a_dump_name_is_matched_to_its_table_2052_platform() {
        use crate::campaign::data::{CampaignData, PLATFORMS};
        use crate::dbedit::model::testutil::cff;

        /// A 71-byte `platforms` row: `PlatformID u32, Type u8, Filename Str64, StringID u16`.
        fn platform(id: u32, kind: u8, file: &str) -> Vec<u8> {
            let mut row = vec![0u8; 71];
            row[0..4].copy_from_slice(&id.to_le_bytes());
            row[4] = kind;
            let bytes = file.as_bytes();
            let n = bytes.len().min(63);
            row[5..5 + n].copy_from_slice(&bytes[..n]);
            row
        }

        let rows = [
            platform(209, 1, "Campaign3\\P209_Kathai"),
            platform(1, 1, "Campaign\\001_liannon"),
            platform(78, 0, "Campaign\\tutorial"),
        ]
        .concat();
        let database = sf_data::Database::parse(&cff(&[(PLATFORMS, 1, rows)])).unwrap();
        let data =
            CampaignData::from_database(database, Path::new("C:\\install"), None, Vec::new());

        // The dump's stem is the table row's file stem, whatever the dump's case.
        assert_eq!(platform_of_dump(&data, "P209_Kathai.sav"), Some(209));
        assert_eq!(platform_of_dump(&data, "p209_kathai.SAV"), Some(209));
        assert_eq!(platform_of_dump(&data, "001_liannon.sav"), Some(1));
        // A dump the table does not carry (a free-game map, a hand-renamed dump) stays unnamed.
        assert_eq!(platform_of_dump(&data, "Coop_01_rpg.sav"), None);
        // The save's own map path resolves the same way.
        assert_eq!(
            platform_of_map_path(&data, "map\\Campaign3\\P209_Kathai.map"),
            Some(209)
        );
        assert_eq!(platform_of_map_path(&data, ""), None);
    }

    #[test]
    fn the_state_labels_are_the_engine_constants() {
        assert_eq!(QuestState::UNKNOWN.label(), "unknown");
        assert_eq!(QuestState::UNSOLVABLE.label(), "unsolvable");
        assert_eq!(QuestState::KNOWN.label(), "known");
        assert_eq!(QuestState::ACTIVE.label(), "active");
        assert_eq!(QuestState::SOLVED.label(), "solved");
        // A word the constants do not name is shown as it is, never folded into "unknown".
        assert_eq!(QuestState(7).label(), "state 7");
        assert_eq!(QuestState::NAMED.len(), 5);
    }

    /// Every `.sav` under `<install>/save`, up to four folders deep.
    fn saves_under(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                saves_under(&path, depth + 1, out);
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sav"))
            {
                out.push(path);
            }
        }
    }

    /// The corpus save to test on: the largest save under the install's `save/` that carries a
    /// quest book (the campaign-3 autosaves do; the `CHAR/` hero saves do not).
    fn corpus_save() -> Option<PathBuf> {
        let install = std::env::var("SPELLFORCE_INSTALL").ok()?;
        let mut saves = Vec::new();
        saves_under(&Path::new(&install).join("save"), 0, &mut saves);
        saves.sort_by_key(|path| {
            std::cmp::Reverse(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0))
        });
        saves.into_iter().find(|path| QuestSave::open(path).is_ok())
    }

    /// Every decoded chunk of a save as `(dump or "" for the outer file, id, payload)`, so two
    /// saves can be compared region by region without caring about zlib framing. A `0x24` chunk of
    /// the outer file is left out: its payload *is* the nested container, so the book's dump
    /// necessarily changes there while every one of its chunks is compared on its own below.
    fn regions(bytes: &[u8]) -> Vec<(String, u32, Vec<u8>)> {
        let file = SaveFile::parse(bytes).unwrap();
        let mut out: Vec<(String, u32, Vec<u8>)> = file
            .chunks
            .iter()
            .filter(|chunk| chunk.base_id != sf_save::save::CHUNK_MAP_NESTED)
            .map(|chunk| (String::new(), chunk.id, chunk.payload.clone()))
            .collect();
        for name in file.dump_names() {
            let dump = file.dump(&name).unwrap();
            for chunk in &dump.chunks {
                out.push((name.clone(), chunk.id, chunk.payload.clone()));
            }
        }
        out
    }

    #[test]
    fn a_corpus_save_edits_one_quest_and_keeps_every_other_region() {
        let Some(source) = corpus_save() else {
            println!("skip: no save with a quest book under SPELLFORCE_INSTALL's save/");
            return;
        };
        let before = QuestSave::open(&source).unwrap();
        assert!(
            !before.rows().is_empty(),
            "{}: the quest book is empty",
            source.display()
        );
        let row = before.rows()[0];
        let wanted = if row_state(&row) == QuestState::SOLVED {
            QuestState::ACTIVE
        } else {
            QuestState::SOLVED
        };
        let mut edited = QuestSave::open(&source).unwrap();
        assert!(edited.set_state(row.player, row.quest, wanted));

        let out = temp_file("corpus-edited.sav");
        let report = edited.write(&out).unwrap();
        assert!(report.changed);
        assert_eq!(report.rows, before.rows().len());

        let back = QuestSave::open(&out).unwrap();
        assert_eq!(
            row_state(back.row(row.player, row.quest).unwrap()),
            wanted,
            "the edited quest did not change"
        );
        assert_eq!(back.head(), before.head());
        assert_eq!(back.rows().len(), before.rows().len());
        // Every other row is the source's, field for field.
        for original in before.rows() {
            if original.player == row.player && original.quest == row.quest {
                continue;
            }
            let after = back
                .row(original.player, original.quest)
                .expect("the row survived the write");
            assert_eq!(after, original);
        }

        // Region by region: every chunk other than the book is the source's payload, and the
        // book differs only in the four state bytes of that one row.
        let source_bytes = std::fs::read(&source).unwrap();
        let written_bytes = std::fs::read(&out).unwrap();
        assert_eq!(
            SaveFile::parse(&written_bytes).unwrap().reseal().unwrap(),
            written_bytes,
            "the written save does not re-seal to itself"
        );
        let source_regions = regions(&source_bytes);
        let written_regions = regions(&written_bytes);
        assert_eq!(source_regions.len(), written_regions.len());
        let mut book_seen = 0;
        for ((dump_a, id_a, payload_a), (dump_b, id_b, payload_b)) in
            source_regions.iter().zip(&written_regions)
        {
            assert_eq!((dump_a, id_a), (dump_b, id_b), "the chunk lists differ");
            if id_a & 0xFFFF == u32::from(QUEST_BOOK_CHUNK_ID) {
                book_seen += 1;
                let row_at = 8 + before
                    .rows()
                    .iter()
                    .position(|r| r.player == row.player && r.quest == row.quest)
                    .unwrap()
                    * 18;
                // The state word is the row's third word (player, quest, state).
                let state_at = row_at + 8;
                assert_eq!(payload_a.len(), payload_b.len());
                assert_eq!(
                    payload_a.get(..state_at),
                    payload_b.get(..state_at),
                    "the book changed before the edited row's state word"
                );
                assert_eq!(
                    payload_a.get(state_at + 4..),
                    payload_b.get(state_at + 4..),
                    "the book changed after the edited row's state word"
                );
                assert_ne!(
                    payload_a.get(state_at..state_at + 4),
                    payload_b.get(state_at..state_at + 4)
                );
            } else {
                assert_eq!(
                    payload_a, payload_b,
                    "chunk 0x{id_a:08x} of {dump_a} changed"
                );
            }
        }
        assert_eq!(book_seen, 1, "the save's book chunk was not found again");

        let _ = std::fs::remove_file(&out);
    }

    /// Table 2061's tree as the editor builds it: 424 "To Greyfell" -> 425 -> 426.
    fn tree() -> crate::savegame::rules::QuestTree {
        crate::savegame::rules::QuestTree::from_pairs([(424, 0), (425, 424), (426, 424)])
    }

    #[test]
    fn a_rules_edit_adds_the_row_the_engine_would_add_and_writes_it() {
        let image = save_image(&book());
        let source = temp_file("rules-source.sav");
        std::fs::write(&source, &image).unwrap();
        let mut save = QuestSave::open(&source).unwrap();
        let before_rows = save.rows().len();

        // Solve 425 with ActivateNextQuest: 425 becomes solved and counted, its sibling 426 (which
        // the book does not carry) becomes active at the next running index (QUEST-01-4).
        let plan = save.plan(
            &tree(),
            HUMAN_PLAYER,
            425,
            QuestState::SOLVED,
            crate::savegame::rules::Flags::default(),
        );
        assert_eq!(plan.writes.len(), 2, "{:?}", plan.writes);
        assert_eq!(plan.creates(), 1);
        let report = save.apply(HUMAN_PLAYER, &plan);
        assert!(report.changed);
        assert_eq!(report.writes, 2);
        assert_eq!(report.created, 1);
        assert!(save.can_undo());

        let solved = save.row(HUMAN_PLAYER, 425).unwrap();
        assert_eq!(row_state(solved), QuestState::SOLVED);
        assert_eq!(solved.counter, 1);
        let next = save.row(HUMAN_PLAYER, 426).expect("426 was added");
        assert_eq!(row_state(next), QuestState::ACTIVE);
        assert_eq!(next.order, 3, "the new row takes the book's head word");
        assert_eq!(save.head(), 4);
        assert_eq!(save.rows().len(), before_rows + 1);
        assert_eq!(
            row_state(save.row(HUMAN_PLAYER, 424).unwrap()),
            QuestState::ACTIVE
        );

        let out = temp_file("rules-edited.sav");
        let written = save.write(&out).unwrap();
        assert!(written.changed);
        assert_eq!(written.added, 1);
        assert_eq!(written.rows, 3);
        assert_eq!(written.head, 4);

        // The written save re-reads with the added row, and its book chunk grew by 18 bytes.
        let back = QuestSave::open(&out).unwrap();
        assert_eq!(back.rows(), save.rows());
        assert_eq!(back.head(), 4);
        assert_eq!(
            row_state(back.row(HUMAN_PLAYER, 426).unwrap()),
            QuestState::ACTIVE
        );
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(SaveFile::parse(&bytes).unwrap().reseal().unwrap(), bytes);
        let book_payload = |bytes: &[u8]| -> usize {
            let file = SaveFile::parse(bytes).unwrap();
            file.dump("DB.sav")
                .unwrap()
                .chunks
                .iter()
                .find(|c| c.base_id == QUEST_BOOK_CHUNK_ID)
                .map(|c| c.payload.len())
                .unwrap()
        };
        assert_eq!(book_payload(&bytes), book_payload(&image) + 18);

        // The source is untouched.
        assert_eq!(std::fs::read(&source).unwrap(), image);
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn a_new_row_is_inserted_in_key_order() {
        let mut image_book = book();
        // 424 and 426 only; the rules add 425 (a change of state, which the engine also writes
        // into a new row, 0x00650FD0).
        image_book.rows[1].quest = 426;
        image_book.head = 5;
        let image = save_image(&image_book);
        let mut save = QuestSave::from_bytes(Path::new("ordered.sav"), &image).unwrap();
        let plan = save.plan(
            &tree(),
            HUMAN_PLAYER,
            425,
            QuestState::KNOWN,
            crate::savegame::rules::Flags::default(),
        );
        assert!(save.apply(HUMAN_PLAYER, &plan).changed);
        let quests: Vec<u32> = save.rows().iter().map(|r| r.quest).collect();
        assert_eq!(quests, vec![424, 425, 426]);
        assert_eq!(save.row(HUMAN_PLAYER, 425).unwrap().order, 5);
        assert_eq!(save.head(), 6);
    }

    #[test]
    fn undo_restores_the_book_and_clears_the_dirty_mark() {
        let image = save_image(&book());
        let mut save = QuestSave::from_bytes(Path::new("undo.sav"), &image).unwrap();
        let original_rows = save.rows().to_vec();
        assert!(!save.can_undo());

        let plan = save.plan(
            &tree(),
            HUMAN_PLAYER,
            424,
            QuestState::SOLVED,
            crate::savegame::rules::Flags::default(),
        );
        assert!(save.apply(HUMAN_PLAYER, &plan).changed);
        assert!(save.is_dirty());
        assert_eq!(save.undo_depth(), 1);
        assert!(save.undo());
        assert!(!save.is_dirty());
        assert!(!save.can_undo());
        assert_eq!(save.rows(), original_rows);
        assert_eq!(save.head(), 3);

        // A plain edit is one undo step too, and the counter edit another.
        assert!(save.set_counter(HUMAN_PLAYER, 424, 2));
        assert!(save.can_undo());
        assert_eq!(save.undo_depth(), 1);
        assert!(save.undo());
        assert_eq!(save.row(HUMAN_PLAYER, 424).unwrap().counter, 0);
    }

    #[test]
    fn an_edit_that_changes_nothing_leaves_no_undo_step() {
        let image = save_image(&book());
        let mut save = QuestSave::from_bytes(Path::new("noop.sav"), &image).unwrap();
        // 424 is active and the table gives it no steps: the begin writes the state it has.
        let tree = crate::savegame::rules::QuestTree::from_pairs([(424, 0)]);
        let plan = save.plan(
            &tree,
            HUMAN_PLAYER,
            424,
            QuestState::ACTIVE,
            crate::savegame::rules::Flags::default(),
        );
        let report = save.apply(HUMAN_PLAYER, &plan);
        assert!(!report.changed);
        assert!(!save.can_undo());
        assert!(!save.is_dirty());
        assert_eq!(save.write(&temp_file("noop-out.sav")).unwrap().added, 0);
        let _ = std::fs::remove_file(temp_file("noop-out.sav"));
    }

    /// The install's table 2061, when the corpus is present (the corpus test's titles and tree).
    fn corpus_tree(install: &str) -> Option<crate::savegame::rules::QuestTree> {
        let data = crate::campaign::data::CampaignData::load(Path::new(install), None).ok()?;
        let tree = crate::savegame::rules::QuestTree::of(&data);
        (!tree.is_empty()).then_some(tree)
    }

    #[test]
    fn a_corpus_save_edits_with_the_rules_and_only_the_planned_quests_change() {
        let Some(source) = corpus_save() else {
            println!("skip: no save with a quest book under SPELLFORCE_INSTALL's save/");
            return;
        };
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Some(tree) = corpus_tree(&install) else {
            println!("skip: {} has no quest table", install);
            return;
        };
        let before = QuestSave::open(&source).unwrap();
        // A step the table nests: its solve opens the step after it.
        let Some(step) = before
            .rows()
            .iter()
            .find(|row| tree.parent(row.quest).is_some())
            .copied()
        else {
            println!("skip: {} carries no quest step", source.display());
            return;
        };
        let mut edited = QuestSave::open(&source).unwrap();
        let plan = edited.plan(
            &tree,
            step.player,
            step.quest,
            QuestState::SOLVED,
            crate::savegame::rules::Flags::default(),
        );
        assert!(
            !plan.is_empty(),
            "the plan for step {} is empty",
            step.quest
        );
        let report = edited.apply(step.player, &plan);
        assert!(report.changed);
        let expected = edited.rows().to_vec();

        // Copy the save under `target/` before the write, as a real edit does, and read the result
        // back: only the plan's quests differ from the source.
        let work = std::env::var("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("savegame-rules");
        std::fs::create_dir_all(&work).unwrap();
        let copy = work.join("corpus-source.sav");
        std::fs::copy(&source, &copy).unwrap();
        let mut edited = QuestSave::open(&copy).unwrap();
        let plan = edited.plan(
            &tree,
            step.player,
            step.quest,
            QuestState::SOLVED,
            crate::savegame::rules::Flags::default(),
        );
        edited.apply(step.player, &plan);
        assert_eq!(edited.rows(), expected, "the second plan differs");
        let out = work.join("corpus-edited.sav");
        let written = edited.write(&out).unwrap();
        assert!(written.changed);
        assert_eq!(
            written.added,
            plan.creates(),
            "the report counts the rows the rules added"
        );

        let back = QuestSave::open(&out).unwrap();
        assert_eq!(back.rows(), expected, "the written book differs");
        assert_eq!(back.head(), edited.head());
        for row in before.rows() {
            if plan.writes.iter().any(|w| w.quest == row.quest) {
                continue;
            }
            assert_eq!(
                back.row(row.player, row.quest),
                Some(row),
                "quest {} changed although no write names it",
                row.quest
            );
        }
        // The written save is a save: it re-seals to itself.
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(SaveFile::parse(&bytes).unwrap().reseal().unwrap(), bytes);
        let _ = std::fs::remove_file(&copy);
        let _ = std::fs::remove_file(&out);
    }
}
