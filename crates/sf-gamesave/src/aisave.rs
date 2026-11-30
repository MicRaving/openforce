// SPDX-License-Identifier: GPL-3.0-or-later
//! The strategy AI's chunk `0x31` (SAVE-01-T7): read into the world on load, written from it on
//! save. The codec and the mapping are `sf_game::ai::save`; this module finds the chunk and
//! decides what to write.
//!
//! - A chunk that decodes is read into the world. If the world's AI has not changed since the
//!   load, the save keeps the source chunk byte for byte (the engine's own record and the
//!   rebuilt state the world holds would not give the same member counts back); otherwise the
//!   chunk is written from the world, with the trailer that makes the reload exact.
//! - A chunk that does not decode (a version below 3, a multiplayer goal) leaves the AI empty and
//!   is written back as it was.

use sf_game::ai::save::{AI_CHUNK_ID, AI_CHUNK_VERSION};
use sf_game::World;
use sf_save::ChunkEdit;

/// What a load read of the AI chunk.
#[derive(Clone, Debug, Default)]
pub struct AiCarry {
    /// The chunk's key in the dump, when it has one.
    key: Option<u32>,
    /// Whether it was read into the world.
    decoded: bool,
    /// The payload the world gave right after the load: a save that gives the same keeps the
    /// source chunk.
    at_load: Vec<u8>,
    /// Why the chunk was not read, if it was not.
    pub note: Option<String>,
}

impl AiCarry {
    /// Whether the chunk was read into the world.
    pub fn decoded(&self) -> bool {
        self.decoded
    }
}

/// Read the dump's `0x31` into the world (whose figures are loaded).
pub fn read(dump: &sf_save::Dump, world: &mut World) -> AiCarry {
    let Some(c) = dump.chunk(AI_CHUNK_ID, 0) else {
        return AiCarry {
            note: Some("the dump has no AI chunk".into()),
            ..AiCarry::default()
        };
    };
    if c.version != AI_CHUNK_VERSION {
        return AiCarry {
            key: Some(c.id),
            note: Some(format!("AI chunk version {} is not read", c.version)),
            ..AiCarry::default()
        };
    }
    match world.load_ai(&c.payload) {
        Ok(()) => AiCarry {
            key: Some(c.id),
            decoded: true,
            at_load: world.ai_save_payload(),
            note: None,
        },
        Err(e) => AiCarry {
            key: Some(c.id),
            note: Some(e.to_string()),
            ..AiCarry::default()
        },
    }
}

/// The edit of the AI chunk, or `None` when the source chunk stays.
pub fn edit(carry: &AiCarry, world: &World) -> Option<ChunkEdit> {
    let key = carry.key?;
    if !carry.decoded {
        return None;
    }
    let payload = world.ai_save_payload();
    (payload != carry.at_load).then_some(ChunkEdit { id: key, payload })
}
