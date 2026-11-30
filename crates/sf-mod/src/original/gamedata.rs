// SPDX-License-Identifier: GPL-3.0-or-later
//! The `GameData.cff` part (`docs/MODDING-COMPAT.md` D1): the player's own database with the
//! mod's `data/<chunk>.json` rows merged in, written whole in the original's chunk container
//! ([`sf_data::cff_write`]).
//!
//! The merge is the one the game uses for the mod ([`crate::merge_text_overlays`]), so a row
//! reads in the original as it reads in OpenForce, within the format. Only **this** mod's rows go
//! in; the rows of the mods it depends on do not. The building JSON under `sfsf/` is not merged:
//! SFSF applies it at run time through a plugin (B1, the stub part).
//!
//! The result contains the original game's data. It is for the author's own install and is
//! never to be shared or put in the mod; [`super::dest`] decides where it may be written.

use std::path::Path;

use sf_data::cff_write::{rewrite_database, ChunkChange};
use sf_data::Database;

use super::walk::{extension, ModFile};
use super::{Level, Note};
use crate::loader;
use crate::textoverlay::{ModOverlay, TextOverlay, OVERLAY_MAX_BYTES};

/// The largest database read.
const MAX_DATABASE_BYTES: u64 = 512 * 1024 * 1024;
/// Where the file goes in the export.
pub const DESTINATION: &str = "data/GameData.cff";

/// The text of the warning every export of this part carries, and the UI shows.
pub const SHARE_WARNING: &str = "data\\GameData.cff holds the original game's data: use it in \
    your own game only, never share it and never put it into your mod.";

/// The mod's `data/<chunk>.json` files, parsed. A file with a bad name or content is an error:
/// an export that silently dropped an edit would be worse than none.
pub fn overlays(files: &[ModFile]) -> Result<Vec<TextOverlay>, String> {
    let mut out = Vec::new();
    for file in files {
        let lower = file.rel.to_ascii_lowercase();
        let Some(name) = lower.strip_prefix("data/") else {
            continue;
        };
        if name.contains('/') || extension(&lower) != "json" {
            continue;
        }
        let stem = name.trim_end_matches(".json");
        let chunk: u16 = stem
            .parse()
            .map_err(|_| format!("{}: the name is not a chunk id", file.rel))?;
        let size = std::fs::metadata(&file.path)
            .map_err(|e| format!("{}: {e}", file.rel))?
            .len();
        if size > OVERLAY_MAX_BYTES {
            return Err(format!("{}: {size} bytes is too large", file.rel));
        }
        let bytes = super::walk::read(file)?;
        out.push(TextOverlay::parse(chunk, &bytes).map_err(|e| format!("{}: {e}", file.rel))?);
    }
    Ok(out)
}

/// The rewritten database and what changed.
#[derive(Clone, Debug)]
pub struct GameData {
    pub bytes: Vec<u8>,
    pub changed: Vec<ChunkChange>,
}

/// The player's `data/GameData.cff`.
pub fn read_base(install: &Path) -> Result<Vec<u8>, String> {
    let path = install.join("data").join("GameData.cff");
    let size = std::fs::metadata(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .len();
    if size > MAX_DATABASE_BYTES {
        return Err(format!("{} is {size} bytes", path.display()));
    }
    std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Merge `overlays` of mod `mod_id` over the database in `base` and write it whole. `None` when
/// the mod has no data edit, or its edits leave every chunk of the original unchanged.
pub fn build(
    base: &[u8],
    mod_id: &str,
    overlays: Vec<TextOverlay>,
) -> Result<(Option<GameData>, Vec<Note>), String> {
    let mut notes = Vec::new();
    if overlays.is_empty() {
        notes.push(Note::new(
            Level::Info,
            "D1",
            DESTINATION,
            "the mod has no data edit: no GameData.cff is written",
        ));
        return Ok((None, notes));
    }
    let database = Database::parse(base).map_err(|e| format!("GameData.cff: {e}"))?;
    let merged = crate::merge_text_overlays(
        database,
        &[ModOverlay {
            mod_id: mod_id.to_string(),
            overlays,
        }],
    )
    .map_err(|e| format!("the data edits do not merge: {e}"))?;
    let rewrite =
        rewrite_database(base, &merged.database).map_err(|e| format!("GameData.cff: {e}"))?;
    for chunk in &rewrite.skipped_new_chunks {
        notes.push(Note::new(
            Level::Warning,
            "F2",
            format!("data/{chunk}.json"),
            format!(
                "chunk {chunk} is not in the original's database and no loader of the original \
                 reads it: left out{}",
                if *chunk == sf_game::rts::catalog::RACE_EXTENSION {
                    " (the headquarters, monument and rune race of a new faction are in the exe)"
                } else if *chunk == sf_game::rts::catalog::RACE_EXTENSION_LEGACY {
                    " (2027 is the race table's first id; the original reads 2027 as unit-action \
                     rows, DATA-01-15 - the table is 2037 now)"
                } else {
                    ""
                }
            ),
        ));
    }
    if rewrite.changed.is_empty() {
        notes.push(Note::new(
            Level::Info,
            "D1",
            DESTINATION,
            "the data edits change no chunk of the original: no GameData.cff is written",
        ));
        return Ok((None, notes));
    }
    for change in &rewrite.changed {
        let read_by_mod_loader = loader::opens_id(change.id);
        notes.push(Note::new(
            Level::Info,
            "D1",
            DESTINATION,
            format!(
                "chunk {} ({}): {} rows -> {} rows{}",
                change.id,
                change.name,
                change.old_records,
                change.new_records,
                if read_by_mod_loader {
                    ""
                } else {
                    " (only a full database carries it; a mod .cff would lose it)"
                }
            ),
        ));
    }
    notes.push(Note::new(Level::Warning, "D1", DESTINATION, SHARE_WARNING));
    Ok((
        Some(GameData {
            bytes: rewrite.bytes,
            changed: rewrite.changed,
        }),
        notes,
    ))
}
