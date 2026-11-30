// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod event state's section (`0xF043`, EVENTS-01 4.6, SAVE-01 "OpenForce-owned chunk ids").
//!
//! The state itself is an opaque payload here: `sf-scriptapi` writes it (`export_mod_state`) and
//! reads it back (`import_mod_state`), and this module only puts it into the save. The section
//! is slot 0 of the live map's platform dump, beside the machine table. A save with no mod state
//! gets no section, so every mod-free save stays byte-identical to its source.

use sf_save::SaveFile;

use crate::{current_dump_name, SaveGameError};

/// The section id: OpenForce's, outside every id the engine writes (slot 0, low half `0xF043`).
pub const MOD_STATE_CHUNK: u16 = 0xF043;
/// The section's chunk version.
pub const MOD_STATE_CHUNK_VERSION: u16 = 1;

/// The save bytes with the mod state section written into the live map's dump (inserted when the
/// save does not hold one yet, replaced when it does). The other bytes are the source's.
pub fn with_mod_state(bytes: &[u8], state: &[u8]) -> Result<Vec<u8>, SaveGameError> {
    let source = SaveFile::parse(bytes).map_err(crate::container)?;
    let dump_name = current_dump_name(&source)?;
    source
        .write_dump_chunk(
            &dump_name,
            u32::from(MOD_STATE_CHUNK),
            MOD_STATE_CHUNK_VERSION,
            state,
        )
        .map_err(crate::container)
}

/// The mod state section of a save, `None` when the save has none (a mod-free save, or one
/// written before the mods' event state was saved). A section of another version is refused.
pub fn mod_state_of(source: &SaveFile) -> Result<Option<Vec<u8>>, SaveGameError> {
    let dump_name = current_dump_name(source)?;
    let dump = source.dump(&dump_name).map_err(crate::container)?;
    let Some(chunk) = dump.chunk(MOD_STATE_CHUNK, 0) else {
        return Ok(None);
    };
    if chunk.version != MOD_STATE_CHUNK_VERSION {
        return Err(SaveGameError::Chunk(format!(
            "the mod state (0xF043) is version {}, only version {MOD_STATE_CHUNK_VERSION} is read",
            chunk.version
        )));
    }
    Ok(Some(chunk.payload.clone()))
}
