// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk-level edits of a map save (SAVE-01-T2): replace the decoded payload of named chunks, in
//! the outer file or inside one platform dump, and keep every other byte.
//!
//! This is the general writer the world save uses. It re-encodes only chunks whose new payload
//! differs from the decoded payload already there, so a save written with nothing changed is
//! byte-identical to its source (original zlib streams included), and a changed chunk is
//! recompressed with the same flag as before.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use sf_core::error::{Error, ErrorKind, R};
use sf_io::chunkfile::{nested_container_offset, ChunkFile};

use crate::save::{SaveChunk, SaveFile, CHUNK_MAP_NESTED};

/// Bytes of the file-name field that opens a `0x24` payload (SAVE-01-05).
pub const DUMP_NAME_BYTES: usize = 63;

/// A replacement payload for one chunk, addressed by its full id word (`slot << 16 | id`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkEdit {
    pub id: u32,
    /// The decoded payload the chunk should hold.
    pub payload: Vec<u8>,
}

/// Edits to the chunks of one platform dump.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DumpEdit {
    /// The dump's file name as the `0x24` payload spells it (`000_Greyfell.sav`).
    pub file_name: String,
    pub chunks: Vec<ChunkEdit>,
}

/// Everything to change in a save.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveEdits {
    /// Chunks of the outer file (`0x2F`, `0x1C`, ...).
    pub outer: Vec<ChunkEdit>,
    pub dumps: Vec<DumpEdit>,
}

/// One platform dump of a map save, decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dump {
    /// Index of the outer `0x24` chunk in [`SaveFile::chunks`].
    pub outer_index: usize,
    /// The file name from the 63-byte name field.
    pub file_name: String,
    /// The dump's chunks in file order. `payload_offset` is relative to the nested container.
    pub chunks: Vec<SaveChunk>,
}

impl Dump {
    /// The first chunk with this `(base id, slot)`.
    pub fn chunk(&self, base_id: u16, slot: u16) -> Option<&SaveChunk> {
        self.chunks
            .iter()
            .find(|c| c.base_id == base_id && c.slot == slot)
    }
}

/// The name field of a `0x24` payload: ASCII up to the first NUL.
fn dump_name(payload: &[u8]) -> Option<String> {
    let field = payload.get(..DUMP_NAME_BYTES)?;
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let name = field.get(..end)?;
    Some(String::from_utf8_lossy(name).into_owned())
}

/// The nested container's offset in a `0x24` payload: right after the name field.
fn container_at(payload: &[u8]) -> Option<usize> {
    let at = nested_container_offset(payload)?;
    (at == DUMP_NAME_BYTES).then_some(at)
}

/// What [`SaveFile::memo_dumps`] keeps: the chunk indices asked for once, and the decoded dumps
/// asked for again. A copy of a save starts with none, and it takes no part in equality.
#[derive(Default)]
pub(crate) struct DumpMemo(Arc<Mutex<Option<MemoState>>>);

#[derive(Default)]
struct MemoState {
    seen: BTreeSet<usize>,
    held: BTreeMap<usize, Arc<Dump>>,
}

impl Clone for DumpMemo {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for DumpMemo {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for DumpMemo {}

impl std::fmt::Debug for DumpMemo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DumpMemo")
    }
}

/// While this lives, a dump of the save it came from that is decoded a second time is kept, and
/// later reads copy it ([`SaveFile::memo_dumps`]). Dropping it frees what was kept.
#[must_use]
pub struct DumpMemoGuard {
    memo: Option<Arc<Mutex<Option<MemoState>>>>,
}

impl Drop for DumpMemoGuard {
    fn drop(&mut self) {
        if let Some(mut state) = self.memo.as_ref().and_then(|m| m.lock().ok()) {
            *state = None;
        }
    }
}

impl SaveFile {
    /// Keep the dumps that are read more than once for as long as the guard lives: a load reads
    /// the player database's dump about eight times, and each read inflated every chunk of it
    /// again (PERF-01-98). A dump read once is not kept. The save's chunks must not be
    /// edited while the guard lives. A second guard while one lives does nothing.
    pub fn memo_dumps(&self) -> DumpMemoGuard {
        let started = self.memo.0.lock().ok().is_some_and(|mut state| {
            let fresh = state.is_none();
            if fresh {
                *state = Some(MemoState::default());
            }
            fresh
        });
        DumpMemoGuard {
            memo: started.then(|| Arc::clone(&self.memo.0)),
        }
    }

    /// The file names of the platform dumps in this save, in slot order.
    pub fn dump_names(&self) -> Vec<String> {
        self.chunks
            .iter()
            .filter(|c| c.base_id == CHUNK_MAP_NESTED)
            .filter_map(|c| dump_name(&c.payload))
            .collect()
    }

    /// Open one platform dump by file name (`000_Greyfell.sav`, compared case-insensitively).
    pub fn dump(&self, file_name: &str) -> R<Dump> {
        let (outer_index, chunk) = self
            .chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| c.base_id == CHUNK_MAP_NESTED)
            .find(|(_, c)| dump_name(&c.payload).is_some_and(|n| n.eq_ignore_ascii_case(file_name)))
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(format!("no platform dump named {file_name}"))
            })?;
        let again = match self.memo.0.lock() {
            Ok(mut state) => match state.as_mut() {
                Some(state) => {
                    if let Some(held) = state.held.get(&outer_index) {
                        return Ok(Dump::clone(held));
                    }
                    !state.seen.insert(outer_index)
                }
                None => false,
            },
            Err(_) => false,
        };
        let at = container_at(&chunk.payload).ok_or_else(|| {
            Error::new(ErrorKind::Parse)
                .context(format!("dump {file_name}: no container after the name"))
        })?;
        let inner = chunk.payload.get(at..).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context("the nested container offset is out of range")
        })?;
        let container = ChunkFile::parse(inner)?;
        let mut chunks = Vec::with_capacity(container.len());
        for (index, d) in container.chunks().iter().enumerate() {
            chunks.push(SaveChunk {
                id: d.id,
                slot: d.slot(),
                base_id: d.base_id(),
                flags: d.flags,
                data_size: d.data_size,
                version: d.version,
                decompressed_size: d.decompressed_size,
                payload_offset: d.payload_offset(),
                payload: container.payload_at(index, inner)?,
            });
        }
        let dump = Dump {
            outer_index,
            file_name: dump_name(&chunk.payload).unwrap_or_default(),
            chunks,
        };
        if again {
            if let Some(state) = self.memo.0.lock().ok().as_mut().and_then(|s| s.as_mut()) {
                state.held.insert(outer_index, Arc::new(dump.clone()));
            }
        }
        Ok(dump)
    }

    /// Write the save with the given chunk payloads replaced.
    ///
    /// A chunk whose new payload equals the decoded payload it has is left untouched, so its
    /// stored bytes survive; one that differs is recompressed (when flagged) with both size
    /// words updated. An edit naming a chunk the save does not hold is refused: this writer
    /// replaces payloads, it does not invent chunks. With no effective edit the result is the
    /// source file, byte for byte.
    pub fn write_with_edits(&self, edits: &SaveEdits) -> R<Vec<u8>> {
        let mut outer = ChunkFile::parse(&self.raw)?;
        let mut stored: Vec<Vec<u8>> = Vec::with_capacity(self.chunks.len());
        for index in 0..self.chunks.len() {
            stored.push(self.stored_payload(index)?.to_vec());
        }
        let mut changed = false;

        for edit in &edits.outer {
            let index = match self.chunks.iter().position(|c| c.id == edit.id) {
                Some(index) => index,
                // The one chunk this writer adds: the optional `0x1B5A` (version 1) that carries
                // OpenForce's trailer after the engine's empty list. A retail map save has none
                // (SAVE-01-T41); every other missing chunk is an error.
                None if edit.id == crate::save::CHUNK_CHAR_EXTRA => {
                    let index = outer.append(edit.id, 1)?;
                    stored.push(Vec::new());
                    index
                }
                None => {
                    return Err(Error::new(ErrorKind::Schema)
                        .context(format!("the save has no outer chunk 0x{:08x}", edit.id)));
                }
            };
            if self
                .chunks
                .get(index)
                .is_some_and(|c| c.payload == edit.payload)
            {
                continue;
            }
            let bytes = outer.set_payload(index, &edit.payload)?;
            if let Some(slot) = stored.get_mut(index) {
                *slot = bytes;
            }
            changed = true;
        }

        for dump_edit in &edits.dumps {
            let dump = self.dump(&dump_edit.file_name)?;
            let outer_chunk = self.chunks.get(dump.outer_index).ok_or_else(|| {
                Error::new(ErrorKind::Internal).context("the dump's outer chunk vanished")
            })?;
            let inner = outer_chunk.payload.get(DUMP_NAME_BYTES..).ok_or_else(|| {
                Error::new(ErrorKind::Parse).context("the dump payload is shorter than its name")
            })?;
            let mut container = ChunkFile::parse(inner)?;
            let mut inner_stored: Vec<Vec<u8>> = Vec::with_capacity(container.len());
            for d in container.chunks() {
                inner_stored.push(container.stored_payload(d, inner)?);
            }
            let mut inner_changed = false;
            for edit in &dump_edit.chunks {
                let index = dump
                    .chunks
                    .iter()
                    .position(|c| c.id == edit.id)
                    .ok_or_else(|| {
                        Error::new(ErrorKind::Schema).context(format!(
                            "dump {} has no chunk 0x{:08x}",
                            dump.file_name, edit.id
                        ))
                    })?;
                if dump
                    .chunks
                    .get(index)
                    .is_some_and(|c| c.payload == edit.payload)
                {
                    continue;
                }
                let bytes = container.set_payload(index, &edit.payload)?;
                if let Some(slot) = inner_stored.get_mut(index) {
                    *slot = bytes;
                }
                inner_changed = true;
            }
            if !inner_changed {
                continue;
            }
            let mut payload = outer_chunk
                .payload
                .get(..DUMP_NAME_BYTES)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| {
                    Error::new(ErrorKind::Parse).context("the dump name field is out of range")
                })?;
            payload.extend_from_slice(&container.write(&inner_stored));
            let bytes = outer.set_payload(dump.outer_index, &payload)?;
            if let Some(slot) = stored.get_mut(dump.outer_index) {
                *slot = bytes;
            }
            changed = true;
        }

        if !changed {
            return self.reseal();
        }
        Ok(outer.write(&stored))
    }
}

impl SaveFile {
    /// Set one chunk of the platform dump `file_name`: the chunk's payload is replaced when the
    /// dump holds it (same id and version), and the chunk is appended to the dump's container
    /// when it does not. Every other byte of the file is carried as it is; a payload that is
    /// already there returns the source bytes. `id` is the full v3 id word (`slot << 16 | id`).
    pub fn write_dump_chunk(
        &self,
        file_name: &str,
        id: u32,
        version: u16,
        payload: &[u8],
    ) -> R<Vec<u8>> {
        let dump = self.dump(file_name)?;
        let outer_chunk = self.chunks.get(dump.outer_index).ok_or_else(|| {
            Error::new(ErrorKind::Internal).context("the dump's outer chunk vanished")
        })?;
        let inner = outer_chunk.payload.get(DUMP_NAME_BYTES..).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context("the dump payload is shorter than its name")
        })?;
        let mut container = ChunkFile::parse(inner)?;
        let mut inner_stored: Vec<Vec<u8>> = Vec::with_capacity(container.len() + 1);
        for d in container.chunks() {
            inner_stored.push(container.stored_payload(d, inner)?);
        }
        match dump.chunks.iter().position(|c| c.id == id) {
            Some(index) => {
                let held = dump.chunks.get(index).ok_or_else(|| {
                    Error::new(ErrorKind::Internal).context("the chunk index vanished")
                })?;
                if held.version != version {
                    return Err(Error::new(ErrorKind::Schema).context(format!(
                        "dump {} chunk 0x{id:08x} is version {}, version {version} is written",
                        dump.file_name, held.version
                    )));
                }
                if held.payload == payload {
                    return self.reseal();
                }
                let bytes = container.set_payload(index, payload)?;
                if let Some(slot) = inner_stored.get_mut(index) {
                    *slot = bytes;
                }
            }
            None => {
                container.append(id, version)?;
                inner_stored.push(payload.to_vec());
            }
        }
        let mut new_payload = outer_chunk
            .payload
            .get(..DUMP_NAME_BYTES)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| {
                Error::new(ErrorKind::Parse).context("the dump name field is out of range")
            })?;
        new_payload.extend_from_slice(&container.write(&inner_stored));
        let mut outer = ChunkFile::parse(&self.raw)?;
        let mut stored: Vec<Vec<u8>> = Vec::with_capacity(self.chunks.len());
        for index in 0..self.chunks.len() {
            stored.push(self.stored_payload(index)?.to_vec());
        }
        let bytes = outer.set_payload(dump.outer_index, &new_payload)?;
        if let Some(slot) = stored.get_mut(dump.outer_index) {
            *slot = bytes;
        }
        Ok(outer.write(&stored))
    }
}
