// SPDX-License-Identifier: GPL-3.0-or-later
//! Writing a whole `GameData.cff` back (`docs/MODDING-COMPAT.md` row D1): the original's
//! container with the payload of every **changed** chunk replaced.
//!
//! The original loads `data\GameData.cff` (0x0064A3F0) and looks each chunk up by id, subtype and
//! version (`GetChunk`, 0x007871E0). So the writer keeps the header words, the chunk order, every
//! descriptor and every unchanged payload **exactly as stored** (the bytes of an undecoded chunk
//! are never re-encoded), and replaces only the payload of a chunk whose records differ. With no
//! differences the output is the input, byte for byte.
//!
//! A chunk the original container does not hold is **not** appended: no loader of the original
//! would ask for it (OpenForce's own race extension, chunk 2037, is the case), so it is reported
//! in [`CffRewrite::skipped_new_chunks`].
//!
//! The output holds the original game's data. The callers decide where it may be written
//! (`sf_mod::original`); nothing here touches the disk.

use std::collections::BTreeSet;

use sf_core::error::{Error, ErrorKind, R};
use sf_io::chunkfile::ChunkFile;

use crate::database::Database;

/// One chunk whose payload the rewrite replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkChange {
    pub id: u16,
    /// The table's name in the field map.
    pub name: String,
    pub old_bytes: usize,
    pub new_bytes: usize,
    pub old_records: usize,
    pub new_records: usize,
}

/// The rewritten file and what changed in it.
#[derive(Clone, Debug)]
pub struct CffRewrite {
    /// The whole new file.
    pub bytes: Vec<u8>,
    /// The chunks whose payload was replaced, in file order.
    pub changed: Vec<ChunkChange>,
    /// Chunk ids the merged database holds that the original file does not (not written).
    pub skipped_new_chunks: Vec<u16>,
}

fn invalid(why: String) -> Error {
    Error::new(ErrorKind::Schema).context(why)
}

/// Rewrite `original` (the bytes of a `GameData.cff`) with `merged`, a database that was parsed
/// from those same bytes and then edited.
///
/// Refused: an original that does not parse, a container whose decoded chunk ids repeat (the
/// edited table could not be matched to its chunk), and a rewrite that does not read back with
/// exactly `merged`'s tables and the original's untouched chunks.
pub fn rewrite_database(original: &[u8], merged: &Database) -> R<CffRewrite> {
    let mut file = ChunkFile::parse(original)?;
    let source = Database::parse(original)?;
    let mut seen = BTreeSet::new();
    for table in &source.tables {
        if !seen.insert(table.id) {
            return Err(invalid(format!(
                "chunk {} appears twice in the original; it cannot be rewritten by id",
                table.id
            )));
        }
    }

    let mut stored = Vec::with_capacity(file.len());
    for index in 0..file.len() {
        let descriptor = *file
            .descriptor(index)
            .ok_or_else(|| invalid(format!("no chunk at index {index}")))?;
        stored.push(file.stored_payload(&descriptor, original)?);
    }

    let mut changed = Vec::new();
    let descriptors: Vec<_> = file.chunks().to_vec();
    for (index, descriptor) in descriptors.iter().enumerate() {
        let id = descriptor.id as u16;
        let (Some(old), Some(new)) = (source.table(id), merged.table(id)) else {
            continue;
        };
        let new_payload = new.raw_payload();
        let old_payload = old.raw_payload();
        if new_payload == old_payload {
            continue;
        }
        let bytes = file.set_payload(index, &new_payload)?;
        if let Some(slot) = stored.get_mut(index) {
            *slot = bytes;
        }
        changed.push(ChunkChange {
            id,
            name: new.name.clone(),
            old_bytes: old_payload.len(),
            new_bytes: new_payload.len(),
            old_records: old.len(),
            new_records: new.len(),
        });
    }

    let skipped_new_chunks: Vec<u16> = merged
        .tables
        .iter()
        .map(|t| t.id)
        .filter(|id| source.table(*id).is_none() && !source.chunk_order.contains(id))
        .collect();

    let bytes = file.write(&stored);
    check_rewrite(original, &bytes, merged, &changed)?;
    Ok(CffRewrite {
        bytes,
        changed,
        skipped_new_chunks,
    })
}

/// Read the output back with the parser: every changed table holds the merged records, every
/// other chunk holds the original's stored bytes.
fn check_rewrite(
    original: &[u8],
    output: &[u8],
    merged: &Database,
    changed: &[ChunkChange],
) -> R<()> {
    let before = ChunkFile::parse(original)?;
    let after = ChunkFile::parse(output)?;
    if before.len() != after.len() {
        return Err(invalid(format!(
            "the rewrite has {} chunks, the original {}",
            after.len(),
            before.len()
        )));
    }
    let reread = Database::parse(output)?;
    for (a, b) in before.chunks().iter().zip(after.chunks()) {
        let id = a.id as u16;
        if a.id != b.id || a.subtype != b.subtype || a.version != b.version || a.flags != b.flags {
            return Err(invalid(format!("chunk {id}: its descriptor changed")));
        }
        if changed.iter().any(|c| c.id == id) {
            let want = merged.table(id).map(|t| t.raw_payload());
            let got = reread.table(id).map(|t| t.raw_payload());
            if want != got {
                return Err(invalid(format!(
                    "chunk {id}: the rewrite does not read back as the edited table"
                )));
            }
        } else if before.stored_payload(a, original)? != after.stored_payload(b, output)? {
            return Err(invalid(format!("chunk {id}: an untouched payload changed")));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A synthetic v2 database: header words (7, 9), the given chunks as `(id, version, bytes)`.
    fn cff(chunks: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&sf_io::chunkfile::MAGIC.to_le_bytes());
        for word in [2u32, 7, 9, 0] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        for (id, version, payload) in chunks {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(payload);
        }
        out
    }

    /// Two 5-byte `unit_spells` rows plus one trailing byte, and an unknown chunk.
    fn sample() -> Vec<u8> {
        cff(&[
            (2026, 1, vec![1, 0, 0, 100, 0, 2, 0, 0, 44, 1, 0xEE]),
            (9999, 3, vec![5, 6, 7]),
        ])
    }

    #[test]
    fn no_edit_gives_the_input_byte_for_byte() {
        let original = sample();
        let db = Database::parse(&original).unwrap();
        let out = rewrite_database(&original, &db).unwrap();
        assert_eq!(out.bytes, original);
        assert!(out.changed.is_empty());
    }

    #[test]
    fn an_edit_replaces_only_its_chunk_and_keeps_the_trailing_and_unknown_bytes() {
        let original = sample();
        let mut db = Database::parse(&original).unwrap();
        let table = db.tables.iter_mut().find(|t| t.id == 2026).unwrap();
        table.records[0].bytes_mut()[3] = 200;
        let copy = table.records[1].clone();
        table.records.push(copy);
        let out = rewrite_database(&original, &db).unwrap();
        assert_eq!(out.changed.len(), 1);
        assert_eq!(out.changed[0].id, 2026);
        assert_eq!(out.changed[0].old_records, 2);
        assert_eq!(out.changed[0].new_records, 3);

        let file = ChunkFile::parse(&out.bytes).unwrap();
        let header = file.header();
        assert_eq!((header.x, header.y), (7, 9), "header words kept");
        assert_eq!(
            file.payload_at(1, &out.bytes).unwrap(),
            vec![5, 6, 7],
            "the unknown chunk is untouched"
        );
        let reread = Database::parse(&out.bytes).unwrap();
        let table = reread.table(2026).unwrap();
        assert_eq!(table.trailing, vec![0xEE]);
        assert_eq!(table.records[0].bytes()[3], 200);
        assert_eq!(table.len(), 3);
    }

    #[test]
    fn a_chunk_the_original_lacks_is_reported_and_not_written() {
        let original = sample();
        let mut db = Database::parse(&original).unwrap();
        let extra = crate::Table::from_chunk_payload(2025, 0, &[1, 0, 0, 2, 0], 1, 0).unwrap();
        db.tables.push(extra);
        let out = rewrite_database(&original, &db).unwrap();
        assert_eq!(out.skipped_new_chunks, vec![2025]);
        assert_eq!(out.bytes, original);
    }

    /// The real database: no edit is byte-identical; one edited unit changes one chunk and the
    /// parser reads the edit back. Writes nothing.
    #[test]
    fn corpus_the_real_database_round_trips() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(original) = std::fs::read(std::path::Path::new(&install).join("data/GameData.cff"))
        else {
            println!("skip: no data/GameData.cff under the install");
            return;
        };
        let mut db = Database::parse(&original).unwrap();
        let same = rewrite_database(&original, &db).unwrap();
        assert!(same.bytes == original, "no edit is the input");
        assert!(same.changed.is_empty());

        let units = db.tables.iter_mut().find(|t| t.id == 2024).unwrap();
        let before = units.records[0].bytes()[6];
        units.records[0].bytes_mut()[6] = before.wrapping_add(1);
        let edited = rewrite_database(&original, &db).unwrap();
        assert_eq!(edited.changed.len(), 1);
        assert_eq!(edited.changed[0].id, 2024);
        assert_eq!(edited.bytes.len(), original.len());
        let differing = original
            .iter()
            .zip(&edited.bytes)
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(differing, 1);
    }
}
