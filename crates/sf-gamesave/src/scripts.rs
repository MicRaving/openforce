// SPDX-License-Identifier: GPL-3.0-or-later
//! The script chunks of a save (SAVE-01-T2, SCRIPT-01-T2).
//!
//! A save carries a map's script state in three places, all in the engine's own layout:
//!
//! | chunk | where | what |
//! |---|---|---|
//! | `0x1770` v13 | the map dump | the state-machine table, written by `0x8D1280` and read by `0x8CFA10`: every machine with its states, transitions, conditions and actions, and the active state (`+0x24`) |
//! | `0x07F5` v3 | the player-DB dump | the script variables, `{u32 player, wstr name, u8 kind, i32 int, wstr string}` rows |
//! | `0x0812` v2 | the player-DB dump | the quest book, `u32 head, u32 n`, then `n x {u32 player, u32 quest, u32 state, u16 counter, u16 order, u16 spare}` |
//!
//! This module only moves those chunks in and out of a [`SaveSession`] as typed values; what they
//! mean to the script host is `sf-scriptapi`'s business (that crate is one layer above this one).
//! Every chunk it does not touch is carried as it was.

use sf_save::gdstates::{
    GdStateMachineTable, GD_STATE_MACHINES_CHUNK_ID, GD_STATE_MACHINES_VERSION,
};
use sf_save::scriptvars::{ScriptVarKind, ScriptVarRow, ScriptVarTable, SCRIPT_VARS_CHUNK_ID};
use sf_save::wstr::WStr;
use sf_save::{ChunkEdit, DumpEdit, SaveEdits, SaveFile};

use crate::{SaveGameError, SaveSession};
use sf_game::World;

/// The script-variable chunk version this module reads and writes.
pub const SCRIPT_VARS_VERSION: u16 = 3;
/// The quest-book chunk id (player DB) and the version this module reads and writes.
pub const QUEST_BOOK_CHUNK_ID: u16 = 0x0812;
pub const QUEST_BOOK_VERSION: u16 = 2;
/// The player number of the human player in the player DB (`0x07D0` head word, SAVE-01).
pub const HUMAN_PLAYER: u32 = 100;

/// One quest-book row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestRow {
    pub player: u32,
    pub quest: u32,
    /// `kDbQuestState` (0 unknown .. 4 solved).
    pub state: u32,
    /// The solved counter (1 on every solved quest of the Greyfell saves).
    pub counter: u16,
    /// The running index the row was added at.
    pub order: u16,
    /// A word that is 0 on every measured row.
    pub spare: u16,
}

/// The quest book (`0x0812`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestBook {
    /// The first word, `DB+0x25C`: the next running index (17 with 17 rows).
    pub head: u32,
    /// The rows in file order (ascending by player and quest).
    pub rows: Vec<QuestRow>,
}

impl QuestBook {
    /// Decode a `0x0812` payload; one that does not end at its last row is refused.
    pub fn decode(payload: &[u8]) -> Result<QuestBook, SaveGameError> {
        let bad = |what: &str| SaveGameError::Chunk(format!("quest book: {what}"));
        let word = |at: usize| -> Option<u32> {
            let b = payload.get(at..at.checked_add(4)?)?;
            Some(u32::from_le_bytes(b.try_into().ok()?))
        };
        let half = |at: usize| -> Option<u16> {
            let b = payload.get(at..at.checked_add(2)?)?;
            Some(u16::from_le_bytes(b.try_into().ok()?))
        };
        let head = word(0).ok_or_else(|| bad("no head word"))?;
        let n = word(4).ok_or_else(|| bad("no row count"))? as usize;
        let need = n
            .checked_mul(18)
            .and_then(|b| b.checked_add(8))
            .ok_or_else(|| bad("row count overflows"))?;
        if payload.len() != need {
            return Err(bad(&format!(
                "{n} rows need {need} bytes, the payload has {}",
                payload.len()
            )));
        }
        let mut rows = Vec::with_capacity(n);
        for i in 0..n {
            let at = 8 + i * 18;
            let (Some(player), Some(quest), Some(state), Some(counter), Some(order), Some(spare)) = (
                word(at),
                word(at + 4),
                word(at + 8),
                half(at + 12),
                half(at + 14),
                half(at + 16),
            ) else {
                return Err(bad("a row runs past the payload"));
            };
            rows.push(QuestRow {
                player,
                quest,
                state,
                counter,
                order,
                spare,
            });
        }
        Ok(QuestBook { head, rows })
    }

    /// The payload bytes; `decode(encode(b)) == b`.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + self.rows.len() * 18);
        out.extend_from_slice(&self.head.to_le_bytes());
        out.extend_from_slice(&(self.rows.len() as u32).to_le_bytes());
        for r in &self.rows {
            out.extend_from_slice(&r.player.to_le_bytes());
            out.extend_from_slice(&r.quest.to_le_bytes());
            out.extend_from_slice(&r.state.to_le_bytes());
            out.extend_from_slice(&r.counter.to_le_bytes());
            out.extend_from_slice(&r.order.to_le_bytes());
            out.extend_from_slice(&r.spare.to_le_bytes());
        }
        out
    }
}

/// The `0x07F5` payload for a table; the inverse of [`ScriptVarTable::decode`].
pub fn encode_script_vars(table: &ScriptVarTable) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(table.rows.len() as u32).to_le_bytes());
    for row in &table.rows {
        out.extend_from_slice(&row.player.to_le_bytes());
        out.extend_from_slice(
            &WStr {
                units: row.name_units.clone(),
                had_unpaired: false,
            }
            .encode(),
        );
        out.push(match row.kind {
            ScriptVarKind::Nil => 0,
            ScriptVarKind::Int => 1,
            ScriptVarKind::String => 2,
        });
        out.extend_from_slice(&(row.int_value as u32).to_le_bytes());
        let units: Vec<u16> = row.string_value.encode_utf16().collect();
        out.extend_from_slice(
            &WStr {
                units,
                had_unpaired: false,
            }
            .encode(),
        );
    }
    out
}

/// A row for a variable the host holds.
pub fn script_var_row(
    player: u32,
    name: &str,
    kind: ScriptVarKind,
    int_value: i32,
    string_value: &str,
) -> ScriptVarRow {
    ScriptVarRow {
        player,
        name: name.to_string(),
        name_units: name.encode_utf16().collect(),
        kind,
        int_value,
        string_value: string_value.to_string(),
    }
}

/// The three chunks, typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptChunks {
    /// `0x1770`: the state-machine table.
    pub machines: GdStateMachineTable,
    /// `0x07F5`: the script variables.
    pub vars: ScriptVarTable,
    /// `0x0812`: the quest book.
    pub quests: QuestBook,
}

impl ScriptChunks {
    /// The chunks as payloads for a fresh save (`fresh::build_save`): the machine table into the
    /// map dump, the variables and the quest book into `DB.sav`.
    pub fn overrides(&self) -> crate::fresh::Overrides {
        use crate::fresh::ChunkOut;
        crate::fresh::Overrides {
            dump: vec![ChunkOut {
                id: GD_STATE_MACHINES_CHUNK_ID,
                slot: 0,
                version: GD_STATE_MACHINES_VERSION,
                payload: self.machines.encode(),
            }],
            db: vec![
                ChunkOut {
                    id: SCRIPT_VARS_CHUNK_ID,
                    slot: 0,
                    version: SCRIPT_VARS_VERSION,
                    payload: encode_script_vars(&self.vars),
                },
                ChunkOut {
                    id: QUEST_BOOK_CHUNK_ID,
                    slot: 0,
                    version: QUEST_BOOK_VERSION,
                    payload: self.quests.encode(),
                },
            ],
            frame: None,
            prologue: None,
            seats: None,
            groups: None,
            camera: None,
            ui: None,
        }
    }
}

fn chunk_err(what: &str, e: impl std::fmt::Display) -> SaveGameError {
    SaveGameError::Chunk(format!("{what}: {e}"))
}

impl SaveSession {
    /// Whether the save's current map holds a state-machine table (chunk `0x1770`) at all. A
    /// table that is there but does not read is a loss ([`SaveSession::script_chunks`] errs); a
    /// save with no table never had script state and starts the map's scripts afresh.
    pub fn has_script_state(&self) -> bool {
        self.source()
            .dump(self.dump_name())
            .is_ok_and(|d| d.chunk(GD_STATE_MACHINES_CHUNK_ID, 0).is_some())
    }

    /// The script chunks the save holds: the machine table, the script variables and the quest
    /// book. A chunk of another version is refused by name.
    pub fn script_chunks(&self) -> Result<ScriptChunks, SaveGameError> {
        let dump = self
            .source()
            .dump(self.dump_name())
            .map_err(crate::container)?;
        let table = dump.chunk(GD_STATE_MACHINES_CHUNK_ID, 0).ok_or_else(|| {
            SaveGameError::Chunk("the dump has no state-machine chunk 0x1770".into())
        })?;
        let machines = GdStateMachineTable::decode(&table.payload, table.version)
            .map_err(|e| chunk_err("state machines (0x1770)", e))?;

        let (vars, quests) = player_tables_of(self.source())?;
        Ok(ScriptChunks {
            machines,
            vars,
            quests,
        })
    }
}

/// The script variables and the quest book of a save's player database (`DB.sav`): the part of
/// the script state that belongs to the player and not to a map.
pub(crate) fn player_tables_of(
    source: &SaveFile,
) -> Result<(ScriptVarTable, QuestBook), SaveGameError> {
    {
        let db = source
            .dump(&player_db_dump_of(source)?)
            .map_err(crate::container)?;
        let vars_chunk = db
            .chunk(SCRIPT_VARS_CHUNK_ID, 0)
            .ok_or_else(|| SaveGameError::Chunk("no script variables (0x07F5)".into()))?;
        if vars_chunk.version != SCRIPT_VARS_VERSION {
            return Err(SaveGameError::Chunk(format!(
                "script variables (0x07F5) are version {}, only version {SCRIPT_VARS_VERSION} is read",
                vars_chunk.version
            )));
        }
        let vars = ScriptVarTable::decode(&vars_chunk.payload)
            .map_err(|e| chunk_err("script variables (0x07F5)", e))?;
        let quests = match db.chunk(QUEST_BOOK_CHUNK_ID, 0) {
            Some(c) if c.version == QUEST_BOOK_VERSION => QuestBook::decode(&c.payload)?,
            Some(c) => {
                return Err(SaveGameError::Chunk(format!(
                    "quest book (0x0812) is version {}, only version {QUEST_BOOK_VERSION} is read",
                    c.version
                )))
            }
            None => QuestBook::default(),
        };
        Ok((vars, quests))
    }
}

impl SaveSession {
    /// [`SaveSession::save`] with the script chunks written from `chunks`: the machine table into
    /// the map dump, the script variables and the quest book into the player-DB dump.
    pub fn save_with_scripts(
        &self,
        world: &World,
        chunks: &ScriptChunks,
    ) -> Result<Vec<u8>, SaveGameError> {
        let edits = self.script_edits(chunks)?;
        self.write(world, edits, self.dumps(), None)
    }

    /// The chunk edits of [`SaveSession::save_with_scripts`], for a write that also carries the
    /// platform dumps of the other maps ([`SaveSession::save_with_state`]).
    pub(crate) fn script_edits(
        &self,
        chunks: &ScriptChunks,
    ) -> Result<Vec<DumpEdit>, SaveGameError> {
        script_edits_of(self.source(), self.dump_name(), chunks)
    }
}

/// The name of the dump that holds the player database (the one with the `0x07F5` chunk).
fn player_db_dump_of(source: &SaveFile) -> Result<String, SaveGameError> {
    for name in source.dump_names() {
        if let Ok(d) = source.dump(&name) {
            if d.chunk(SCRIPT_VARS_CHUNK_ID, 0).is_some() {
                return Ok(name);
            }
        }
    }
    Err(SaveGameError::Chunk(
        "the save has no player-DB dump with the script variables (0x07F5)".into(),
    ))
}

/// The script-chunk edits of the save `source` whose live map dump is `dump_name`: the machine
/// table into that dump, the variables and the quest book into the player-DB dump. A chunk the
/// save does not hold is left out; one of another version is refused by name.
fn script_edits_of(
    source: &SaveFile,
    dump_name: &str,
    chunks: &ScriptChunks,
) -> Result<Vec<DumpEdit>, SaveGameError> {
    let dump = source.dump(dump_name).map_err(crate::container)?;
    let table = dump
        .chunk(GD_STATE_MACHINES_CHUNK_ID, 0)
        .ok_or_else(|| SaveGameError::Chunk("the dump has no state-machine chunk 0x1770".into()))?;
    if table.version != GD_STATE_MACHINES_VERSION {
        return Err(SaveGameError::Chunk(format!(
            "state machines (0x1770) are version {}, version {GD_STATE_MACHINES_VERSION} is written",
            table.version
        )));
    }
    let main = DumpEdit {
        file_name: dump_name.to_string(),
        chunks: vec![ChunkEdit {
            id: table.id,
            payload: chunks.machines.encode(),
        }],
    };

    let db_name = player_db_dump_of(source)?;
    let db = source.dump(&db_name).map_err(crate::container)?;
    let mut db_edit = DumpEdit {
        file_name: db_name,
        chunks: Vec::new(),
    };
    if let Some(c) = db.chunk(SCRIPT_VARS_CHUNK_ID, 0) {
        if c.version != SCRIPT_VARS_VERSION {
            return Err(SaveGameError::Chunk(format!(
                "script variables (0x07F5) are version {}, version {SCRIPT_VARS_VERSION} is written",
                c.version
            )));
        }
        db_edit.chunks.push(ChunkEdit {
            id: c.id,
            payload: encode_script_vars(&chunks.vars),
        });
    }
    if let Some(c) = db.chunk(QUEST_BOOK_CHUNK_ID, 0) {
        if c.version != QUEST_BOOK_VERSION {
            return Err(SaveGameError::Chunk(format!(
                "quest book (0x0812) are version {}, version {QUEST_BOOK_VERSION} is written",
                c.version
            )));
        }
        db_edit.chunks.push(ChunkEdit {
            id: c.id,
            payload: chunks.quests.encode(),
        });
    }
    Ok(vec![main, db_edit])
}

/// Write script chunks into a save's bytes **without a [`World`]**: the editor's writer (the
/// `SaveSession` path needs a loaded world because a full resave writes the cell array, the
/// figures, the objects and the clock from it). The machine table goes into the live map's dump,
/// the variables and the quest book into the player-DB dump; every other chunk and every other
/// byte is carried as it is (`SAVE-01-T2`), so writing back what was read is the source file.
///
/// A save without the state-machine chunk (`0x1770`) is refused with [`SaveSession::script_chunks`]'
/// words, as is a chunk of another version; a save without a player-DB dump cannot be written and
/// is refused by name.
pub fn write_script_chunks(bytes: &[u8], chunks: &ScriptChunks) -> Result<Vec<u8>, SaveGameError> {
    let source = SaveFile::parse(bytes).map_err(crate::container)?;
    let dump_name = crate::current_dump_name(&source)?;
    let edits = script_edits_of(&source, &dump_name, chunks)?;
    source
        .write_with_edits(&SaveEdits {
            outer: Vec::new(),
            dumps: edits,
        })
        .map_err(crate::container)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_quest_book_round_trips() {
        let book = QuestBook {
            head: 2,
            rows: vec![
                QuestRow {
                    player: 100,
                    quest: 424,
                    state: 3,
                    counter: 0,
                    order: 0,
                    spare: 0,
                },
                QuestRow {
                    player: 100,
                    quest: 425,
                    state: 4,
                    counter: 1,
                    order: 1,
                    spare: 0,
                },
            ],
        };
        let bytes = book.encode();
        assert_eq!(bytes.len(), 8 + 36);
        assert_eq!(QuestBook::decode(&bytes).unwrap(), book);
        assert!(QuestBook::decode(bytes.get(..bytes.len() - 1).unwrap()).is_err());
        assert!(QuestBook::decode(&[]).is_err());
    }

    #[test]
    fn script_variables_round_trip() {
        let table = ScriptVarTable {
            rows: vec![
                script_var_row(0, "gfA", ScriptVarKind::Int, 1, ""),
                script_var_row(100, "psB", ScriptVarKind::String, 0, "hello"),
                script_var_row(0, "gnC", ScriptVarKind::Nil, 0, ""),
            ],
        };
        let bytes = encode_script_vars(&table);
        assert_eq!(ScriptVarTable::decode(&bytes).unwrap(), table);
    }
}
