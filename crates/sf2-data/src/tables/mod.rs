// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed views over the database records whose field names have a source.
//!
//! [`crate::plan`] decodes a chunk into [`Record`]s of anonymous [`Value`]s; this module gives the
//! tables the SF2 rules read a shape with names. **A name is written only where a source states
//! it** (`docs/spec/SF2-DB.md`, `docs/spec/SF2-DB.md`'s `SF2-DB-FIELD-<chunk>` entries, the
//! `sf2rules`/`sf2addons` reports named in each doc comment). Field names never come from a guess:
//! the shipped values, the exe's `CRes*` loader, the panel that prints a value and the data's own
//! XML/text links are the only sources, and a field whose meaning those do not settle is exposed as
//! `unknown_<offset>` — kept, ordered and typed, but unnamed.
//!
//! # Offsets
//!
//! `unknown_<offset>` is the byte offset of the read **inside the part that the view decodes**, as
//! the layout in `docs/spec/SF2-DB.md` counts it (the version byte is byte `0x00` of its part):
//!
//! * a top-level table (spells, quests, skills, the XP table) decodes a whole record, so its
//!   offsets count from the record's first byte;
//! * [`unit::UnitShare`] decodes the `CResUnitBase` share, whose offsets are the **object**
//!   offsets of `SF2-DB-UNITLAYOUT` (`+0x04` id … `+0x60` the last word);
//! * a subclass view ([`npc::NpcUnit`], [`rts_unit::RtsUnit`], [`hero::Hero`],
//!   [`avatar::Avatar`]) decodes the part its class loader reads **after** the share, whose byte
//!   offsets vary from record to record; the offsets of that part are counted from its own first
//!   byte (the class's version byte) and its doc comment says so.
//!
//! A field whose offset is only known per record is not named `unknown_<offset>`; a list or group
//! that no source explains is handed back as the decoded [`Value`] it is, so a caller can still see
//! every byte.

use crate::plan::Value;

/// One record's decoded reads: the accessors below.
pub(crate) fn u8_at(fields: &[Value], at: usize) -> Option<u8> {
    match fields.get(at) {
        Some(Value::U8(value)) => Some(*value),
        _ => None,
    }
}

pub(crate) fn u16_at(fields: &[Value], at: usize) -> Option<u16> {
    match fields.get(at) {
        Some(Value::U16(value)) => Some(*value),
        _ => None,
    }
}

pub(crate) fn u32_at(fields: &[Value], at: usize) -> Option<u32> {
    match fields.get(at) {
        Some(Value::U32(value)) => Some(*value),
        _ => None,
    }
}

/// A `u32` the engine reads as an IEEE-754 `f32` (`SF2-DB-FIELD`, `u32[2]`).
pub(crate) fn f32_at(fields: &[Value], at: usize) -> Option<f32> {
    u32_at(fields, at).map(f32::from_bits)
}

pub(crate) fn str_at(fields: &[Value], at: usize) -> Option<&str> {
    match fields.get(at) {
        Some(Value::Str(value)) => Some(value.as_str()),
        _ => None,
    }
}

pub(crate) fn wstr_at(fields: &[Value], at: usize) -> Option<&str> {
    match fields.get(at) {
        Some(Value::WStr(value)) => Some(value.as_str()),
        _ => None,
    }
}

/// The entries of one list read.
pub(crate) fn list_at(fields: &[Value], at: usize) -> Option<&[Vec<Value>]> {
    match fields.get(at) {
        Some(Value::List(entries)) => Some(entries.as_slice()),
        _ => None,
    }
}

/// The body of one nested record body (a base class's share, a `CGtAttack`).
pub(crate) fn group_at(fields: &[Value], at: usize) -> Option<&[Value]> {
    match fields.get(at) {
        Some(Value::Group(body)) => Some(body.as_slice()),
        _ => None,
    }
}

/// A block of bytes read without interpretation (`Op::Blob`).
pub(crate) fn blob_at(fields: &[Value], at: usize) -> Option<&[u8]> {
    match fields.get(at) {
        Some(Value::Blob(bytes)) => Some(bytes.as_slice()),
        _ => None,
    }
}

/// The first `u32` of a 12-byte block a loader reads as one `Op::Blob(12)`.
///
/// The three words of such a block are unnamed in every table of this module; a view that has to
/// keep them uses this reader so the bytes stay in stream order.
pub(crate) fn blob_u32(blob: &[u8], word: usize) -> Option<u32> {
    let start = word.checked_mul(4)?;
    let bytes = blob.get(start..start.checked_add(4)?)?;
    Some(u32::from_le_bytes(<[u8; 4]>::try_from(bytes).ok()?))
}

pub mod ability;
pub mod avatar;
pub mod building;
pub mod hero;
pub mod npc;
pub mod object;
pub mod quest;
pub mod resource;
pub mod rts_unit;
pub mod skill;
pub mod spell;
pub mod template;
pub mod unit;
pub mod xp;

pub use ability::Ability;
pub use avatar::Avatar;
pub use building::{BuildingModel, BuildingNpc, BuildingRts, BuildingShare, BuildingUpgrade};
pub use hero::{Hero, StartingEquipment};
pub use npc::NpcUnit;
pub use object::{ObjectPart, ObjectRecord};
pub use quest::{Quest, UnitReference};
pub use resource::ResourceRecord;
pub use rts_unit::RtsUnit;
pub use skill::Skill;
pub use spell::{ParameterKind, Spell, SpellEffect, SpellParameter};
pub use template::{PlayerTemplate, TemplateBuilding, TemplateHero, TemplateRow};
pub use unit::{AttackEntry, AttackList, Damage, Listing, UnitAttachment, UnitCategory, UnitShare};
pub use xp::XpRow;
