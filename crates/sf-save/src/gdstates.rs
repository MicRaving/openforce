// SPDX-License-Identifier: GPL-3.0-or-later
//! The GD container's `0x1770` chunk — the map's **state-machine table**.
//!
//! `0x1770` is the last large save payload whose *layout* was open: 1,069,018,620 bytes over
//! the 683 map containers of the wide retail population, carrying 9,876,673 strings. Wave AL
//! measured its shape and wave AM named its writers; this module closes the record layout.
//!
//! # The engine's own pair
//!
//! | role | address | what it proves |
//! |---|---|---|
//! | reader | `0x8CFA10` | the entry framing: `u32 count`, then `count x { u32 id, new(0x4D02C) }` |
//! | entry ctor | `0x8EED70` | three `u32` words, then the state-machine object at `+0x4D020` |
//! | state machine | `0x8EEA30` (ctor), `0x8EFFB0` (writer) | its name, four words, three words, then states |
//! | state | `0x8ED7A0` (ctor), `0x8EE400` (writer) | its name, one word, then transitions |
//! | transition | `0x8EC0D0` (ctor), `0x8ECDC0` (writer) | its name, two words, conditions, actions |
//! | condition / action | `0x8E59B0`, `0x8DA970` (tag dispatch) | a `u32` tag (1..47 / 1..58), then the body |
//! | writer | `0x8D1280` (called from `CAppSession::SaveGame` at `0x5BAB69`) | emits chunk `0x1770`, version `0xD` |
//!
//! The names the engine prints are the class names: `Begin State, Name: "%s", Transitions: %i`
//! (`0x8EE125`) is emitted by the state object, so `_NPC_0`, `_INIT` and `_IDLE` are **state**
//! names and the strings between them are **transition** names. The tag → class mapping is the
//! golden image's own RTTI: every condition and action class carries a
//! `RTTICompleteObjectLocator`, and the name below each tag is that class descriptor's name
//! (for example tag 10 of the condition family is `FigureAlive`, tag 58 of the action family
//! is `UISoundEvent`). No name is invented.
//!
//! # The layout
//!
//! ```text
//! payload  u32 entry_count
//!          entry_count x {
//!            u32 id
//!            u32 word_a, word_b, word_c          the three words 0x8EED70 reads into the
//!                                                entry's 0x50-byte object
//!            machine:
//!              wstr name                         u32 units, then units x UTF-16LE
//!              u32 word_0, word_1, word_2, word_3
//!              u32 low, high, extra              the 0x3C4C object's +0x04, +0x00, +0x0C
//!                                                (the last is written only from version 7)
//!              u32 state_count
//!              state_count x state {
//!                wstr name
//!                u32 word
//!                u32 transition_count
//!                transition_count x transition {
//!                  wstr name
//!                  u32 word_0, word_1
//!                  u32 condition_count
//!                  condition_count x { u32 tag, body }
//!                  u32 action_count
//!                  action_count x { u32 tag, body }
//!                }
//!              }
//!          }
//! ```
//!
//! A `wstr` is the family this crate already reads ([`crate::wstr::WStr`]): a `u32`
//! **code-unit count** followed by that many UTF-16LE units and **no NUL terminator**. The
//! counts are the only framing; there is no length prefix on a record.
//!
//! The condition and action bodies are scalar sequences — no other nested structure exists.
//! Three bodies repeat a fixed sub-record and one nests (the two logical conditions):
//! `Talk` (action 17) is `u32, wstr, wstr, u8` followed by `count x (u32, wstr, wstr, u8)`;
//! `FigureSpawn` (action 18) ends with `u16 count` and `count x u16`; `SpecialSetObject`
//! (action 54) is `u32 count` and `count x (u16, u16, u16, u16)`; `ConditionLogicalAnd` and
//! `ConditionLogicalOr` (conditions 27 and 28) are `u32` then two nested conditions.
//!
//! # What this module claims, and what it does not
//!
//! **Claimed:** the framing and the field widths of every record, and the class of every
//! condition and action (RTTI). **Not claimed:** what any individual word means. The four
//! machine words, the three `0x3C4C` words, the state word, the two transition words and
//! every condition/action field are exposed as raw values with their stream position, and
//! the crate does not invent names for them. The *role* of the table — the map's state
//! machines — is the engine's own (`End StateMachine`).
//!
//! # Version
//!
//! The writer always emits **version 13**; the reader's ladder also accepts older chunks.
//! This module decodes **version 13 only** and refuses any other version **by name**: two
//! chunks of the wide retail population are version 7 and their entry prefix is one `u32`
//! shorter, so they are a different reader path, not a different reading of this one
//! (`evidence/wave-ao-05-states.md` §4).
//!
//! # Refused, never guessed
//!
//! The input is untrusted (`AGENTS.md`, rule "No panics on input"). Every count is bounded by the bytes that
//! remain before it can drive an allocation, the nesting of the two logical conditions is
//! capped, a string whose units run past the payload is a named error, and a payload that
//! does not end exactly at the last action is refused with the trailing byte count named.
//! That last rule is the closure test the old `0x07F5` reading failed.

use sf_core::error::{Error, ErrorKind, R};
use sf_io::bytes::Cursor;

use crate::wstr::WStr;

/// The chunk id of a GD container's state-machine table.
pub const GD_STATE_MACHINES_CHUNK_ID: u16 = 0x1770;

/// The version this layout is decoded at — the version the golden writer emits (`push 0xD`).
pub const GD_STATE_MACHINES_VERSION: u16 = 13;

/// A ceiling on the entry count. The measured maximum over the wide population is 205.
pub const GD_STATE_MACHINES_MAX_ENTRIES: usize = 1 << 14;

/// A ceiling on one machine's state count.
pub const GD_STATE_MACHINES_MAX_STATES: usize = 1 << 16;

/// A ceiling on one state's transition count.
pub const GD_STATE_MACHINES_MAX_TRANSITIONS: usize = 1 << 16;

/// A ceiling on one transition's condition count.
pub const GD_STATE_MACHINES_MAX_CONDITIONS: usize = 1 << 14;

/// A ceiling on one transition's action count.
pub const GD_STATE_MACHINES_MAX_ACTIONS: usize = 1 << 14;

/// A ceiling on the nesting of `ConditionLogicalAnd` / `ConditionLogicalOr`.
pub const GD_STATE_MACHINES_MAX_NESTING: usize = 64;

/// One scalar (or nested) field of a condition or action body, in stream order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GdField {
    /// A `u32` (the loader reads it with `0x7868E0`, `0x786910` or `0x786940`).
    Word(u32),
    /// A `u16` (`0x786880`).
    Half(u16),
    /// A `u8` (`0x786820`).
    Byte(u8),
    /// A `wstr` (`0x786970`).
    Text(WStr),
    /// A nested condition (`ConditionLogicalAnd` / `ConditionLogicalOr`).
    Condition(Box<GdCondition>),
    /// `count` repetitions of a fixed sub-record; `items` holds each repetition's fields in
    /// stream order. `wide` selects a `u32` count over a `u16`.
    Repeated {
        count: u32,
        wide: bool,
        items: Vec<Vec<GdField>>,
    },
}

/// One condition of a transition: a `u32` tag and its body.
///
/// `class` is the tag's RTTI class name (`FigureAlive`, `ConditionLogicalOr`, …). The body's
/// words are unnamed because no source in the tree names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdCondition {
    /// The type tag read before the body (1 … 47).
    pub tag: u32,
    /// The tag's class, from the golden image's RTTI.
    pub class: &'static str,
    /// The body, in stream order (the tag is not repeated here).
    pub fields: Vec<GdField>,
}

/// One action of a transition: a `u32` tag and its body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdAction {
    /// The type tag read before the body (1 … 58).
    pub tag: u32,
    /// The tag's class, from the golden image's RTTI.
    pub class: &'static str,
    /// The body, in stream order (the tag is not repeated here).
    pub fields: Vec<GdField>,
}

/// One transition: a name, two words and the two typed lists the engine evaluates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdTransition {
    /// The transition's name — the string the engine prints after `Transition`.
    pub name: WStr,
    /// The two words the loader reads at the transition's `+0x10` and `+0x14`.
    pub words: [u32; 2],
    /// The conditions, in file order (the loader's first vector).
    pub conditions: Vec<GdCondition>,
    /// The actions, in file order (the loader's second vector).
    pub actions: Vec<GdAction>,
}

/// One state: a name, one word and its transitions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdState {
    /// The state's name (`_INIT`, `_IDLE`, …).
    pub name: WStr,
    /// The word the loader reads at the state's `+0x10`.
    pub word: u32,
    /// The transitions leaving this state, in file order.
    pub transitions: Vec<GdTransition>,
}

/// One state machine: a name, its header words and its states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdStateMachine {
    /// The machine's name (`_NPC_0`, …).
    pub name: WStr,
    /// The four words at the machine's `+0x10`, `+0x14`, `+0x24` and `+0x28`.
    pub words: [u32; 4],
    /// The three words of the machine's `0x3C4C` object: its `+0x04`, `+0x00` and `+0x0C`.
    pub header: [u32; 3],
    /// The states, in file order.
    pub states: Vec<GdState>,
}

/// One entry of the table: the engine's map key and the machine it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdStateMachineEntry {
    /// The key the loader uses for the machine in its map (`u32` after the table count).
    pub id: u32,
    /// The three words the entry's `0x50`-byte object is built from.
    pub words: [u32; 3],
    /// The state machine.
    pub machine: GdStateMachine,
}

/// A decoded `0x1770` payload: the map's state-machine table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdStateMachineTable {
    /// The chunk version the payload was decoded at (always [`GD_STATE_MACHINES_VERSION`]).
    pub version: u16,
    /// The entries, in file order.
    pub entries: Vec<GdStateMachineEntry>,
}

impl GdStateMachineTable {
    /// Decode a `0x1770` payload at `version`.
    ///
    /// The payload must end **exactly** at the last action of the last transition: a payload
    /// with trailing bytes is refused by name, because that is what "the layout closes" means
    /// and what the old `0x07F5` reading could not do.
    pub fn decode(payload: &[u8], version: u16) -> R<Self> {
        if version != GD_STATE_MACHINES_VERSION {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "the `0x1770` state-machine table is chunk version {version}; this crate \
                 decodes version {GD_STATE_MACHINES_VERSION}, the version the writer emits"
            )));
        }
        let mut cursor = Cursor::new(payload);
        let count = bounded_count(
            &mut cursor,
            GD_STATE_MACHINES_MAX_ENTRIES,
            24,
            "state-machine entries",
        )?;
        let mut entries = Vec::with_capacity(count.min(1024));
        for index in 0..count {
            let entry = read_entry(&mut cursor)
                .map_err(|e| e.context(format!("`0x1770` state-machine entry {index}")))?;
            entries.push(entry);
        }
        if !cursor.at_end() {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "the `0x1770` payload has {} trailing bytes after the last state machine, so \
                 the layout does not close",
                cursor.remaining()
            )));
        }
        Ok(Self { version, entries })
    }

    /// How many entries (state machines) the table holds.
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// How many states the table holds, over every machine.
    pub fn state_count(&self) -> usize {
        self.entries
            .iter()
            .map(|entry| entry.machine.states.len())
            .sum()
    }

    /// How many transitions the table holds, over every state.
    pub fn transition_count(&self) -> usize {
        self.entries
            .iter()
            .flat_map(|entry| entry.machine.states.iter())
            .map(|state| state.transitions.len())
            .sum()
    }

    /// How many conditions the table holds, over every transition.
    pub fn condition_count(&self) -> usize {
        self.entries
            .iter()
            .flat_map(|entry| entry.machine.states.iter())
            .flat_map(|state| state.transitions.iter())
            .map(|transition| transition.conditions.len())
            .sum()
    }

    /// How many actions the table holds, over every transition.
    pub fn action_count(&self) -> usize {
        self.entries
            .iter()
            .flat_map(|entry| entry.machine.states.iter())
            .flat_map(|state| state.transitions.iter())
            .map(|transition| transition.actions.len())
            .sum()
    }

    /// Every state name in the table, in file order, as text.
    pub fn state_names(&self) -> Vec<String> {
        self.entries
            .iter()
            .flat_map(|entry| entry.machine.states.iter())
            .map(|state| state.name.text())
            .collect()
    }

    /// How many `wstr` strings the table holds, counting the machine, state and transition
    /// names and every string of a condition or action body (including repeated items).
    ///
    /// This is the layout's own count. Wave AL measured **9,876,673** *printable-ASCII* name
    /// strings over the same population by scanning for a `u32` in `3..=64` followed by
    /// printable units; the two numbers measure different things, and this one counts every
    /// `wstr` the layout reads, empty and non-ASCII included.
    pub fn text_count(&self) -> usize {
        let mut count = 0usize;
        for entry in &self.entries {
            count = count.saturating_add(1);
            for state in &entry.machine.states {
                count = count.saturating_add(1);
                for transition in &state.transitions {
                    count = count.saturating_add(1);
                    for condition in &transition.conditions {
                        count_fields(&condition.fields, &mut count);
                    }
                    for action in &transition.actions {
                        count_fields(&action.fields, &mut count);
                    }
                }
            }
        }
        count
    }

    /// Re-encode the table to the bytes it was decoded from.
    ///
    /// The encoding is the inverse of [`Self::decode`]: every count, word, byte and UTF-16
    /// unit is written back in stream order, so a decoded table re-encodes byte-identically
    /// (tested on the whole corpus).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for entry in &self.entries {
            out.extend_from_slice(&entry.id.to_le_bytes());
            for word in entry.words {
                out.extend_from_slice(&word.to_le_bytes());
            }
            encode_machine(&mut out, &entry.machine);
        }
        out
    }
}

fn encode_machine(out: &mut Vec<u8>, machine: &GdStateMachine) {
    out.extend_from_slice(&machine.name.encode());
    for word in machine.words {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for word in machine.header {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(&(machine.states.len() as u32).to_le_bytes());
    for state in &machine.states {
        out.extend_from_slice(&state.name.encode());
        out.extend_from_slice(&state.word.to_le_bytes());
        out.extend_from_slice(&(state.transitions.len() as u32).to_le_bytes());
        for transition in &state.transitions {
            out.extend_from_slice(&transition.name.encode());
            for word in transition.words {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(&(transition.conditions.len() as u32).to_le_bytes());
            for condition in &transition.conditions {
                encode_field(out, &GdField::Word(condition.tag));
                for field in &condition.fields {
                    encode_field(out, field);
                }
            }
            out.extend_from_slice(&(transition.actions.len() as u32).to_le_bytes());
            for action in &transition.actions {
                encode_field(out, &GdField::Word(action.tag));
                for field in &action.fields {
                    encode_field(out, field);
                }
            }
        }
    }
}

fn encode_field(out: &mut Vec<u8>, field: &GdField) {
    match field {
        GdField::Word(word) => out.extend_from_slice(&word.to_le_bytes()),
        GdField::Half(half) => out.extend_from_slice(&half.to_le_bytes()),
        GdField::Byte(byte) => out.push(*byte),
        GdField::Text(text) => out.extend_from_slice(&text.encode()),
        GdField::Condition(condition) => {
            out.extend_from_slice(&condition.tag.to_le_bytes());
            for inner in &condition.fields {
                encode_field(out, inner);
            }
        }
        GdField::Repeated { count, wide, items } => {
            if *wide {
                out.extend_from_slice(&count.to_le_bytes());
            } else {
                out.extend_from_slice(&(*count as u16).to_le_bytes());
            }
            for item in items {
                for field in item {
                    encode_field(out, field);
                }
            }
        }
    }
}

fn read_entry(cursor: &mut Cursor<'_>) -> R<GdStateMachineEntry> {
    let id = cursor.u32()?;
    let words = [cursor.u32()?, cursor.u32()?, cursor.u32()?];
    let machine = read_machine(cursor)?;
    Ok(GdStateMachineEntry { id, words, machine })
}

fn read_machine(cursor: &mut Cursor<'_>) -> R<GdStateMachine> {
    let name = WStr::read(cursor).map_err(|e| e.context("the state-machine name"))?;
    let words = [cursor.u32()?, cursor.u32()?, cursor.u32()?, cursor.u32()?];
    let header = [cursor.u32()?, cursor.u32()?, cursor.u32()?];
    let count = bounded_count(
        cursor,
        GD_STATE_MACHINES_MAX_STATES,
        12,
        "states of one state machine",
    )?;
    let mut states = Vec::with_capacity(count.min(256));
    for index in 0..count {
        let state = read_state(cursor)
            .map_err(|e| e.context(format!("state {index} of the state machine")))?;
        states.push(state);
    }
    Ok(GdStateMachine {
        name,
        words,
        header,
        states,
    })
}

fn read_state(cursor: &mut Cursor<'_>) -> R<GdState> {
    let name = WStr::read(cursor).map_err(|e| e.context("the state name"))?;
    let word = cursor.u32()?;
    let count = bounded_count(
        cursor,
        GD_STATE_MACHINES_MAX_TRANSITIONS,
        20,
        "transitions of one state",
    )?;
    let mut transitions = Vec::with_capacity(count.min(256));
    for index in 0..count {
        let transition = read_transition(cursor)
            .map_err(|e| e.context(format!("transition {index} of the state")))?;
        transitions.push(transition);
    }
    Ok(GdState {
        name,
        word,
        transitions,
    })
}

fn read_transition(cursor: &mut Cursor<'_>) -> R<GdTransition> {
    let name = WStr::read(cursor).map_err(|e| e.context("the transition name"))?;
    let words = [cursor.u32()?, cursor.u32()?];
    let condition_count = bounded_count(
        cursor,
        GD_STATE_MACHINES_MAX_CONDITIONS,
        4,
        "conditions of one transition",
    )?;
    let mut conditions = Vec::with_capacity(condition_count.min(128));
    for index in 0..condition_count {
        let condition = read_condition(cursor, 0)
            .map_err(|e| e.context(format!("condition {index} of the transition")))?;
        conditions.push(condition);
    }
    let action_count = bounded_count(
        cursor,
        GD_STATE_MACHINES_MAX_ACTIONS,
        4,
        "actions of one transition",
    )?;
    let mut actions = Vec::with_capacity(action_count.min(128));
    for index in 0..action_count {
        let action = read_action(cursor)
            .map_err(|e| e.context(format!("action {index} of the transition")))?;
        actions.push(action);
    }
    Ok(GdTransition {
        name,
        words,
        conditions,
        actions,
    })
}

fn read_condition(cursor: &mut Cursor<'_>, depth: usize) -> R<GdCondition> {
    if depth > GD_STATE_MACHINES_MAX_NESTING {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "a condition nests deeper than the {GD_STATE_MACHINES_MAX_NESTING} levels this \
             reader allows"
        )));
    }
    let tag = cursor.u32()?;
    let class = class_of(CONDITION_CLASSES, tag).ok_or_else(|| {
        Error::new(ErrorKind::Parse).context(format!(
            "condition tag {tag} at byte {} is outside the 1 … {} the dispatcher accepts",
            cursor.position().saturating_sub(4),
            CONDITION_CLASSES.len()
        ))
    })?;
    let mut fields = Vec::new();
    if tag == 27 || tag == 28 {
        // ConditionLogicalAnd / ConditionLogicalOr: one word, then two nested conditions.
        fields.push(GdField::Word(cursor.u32()?));
        for _ in 0..2 {
            let inner = read_condition(cursor, depth + 1)?;
            fields.push(GdField::Condition(Box::new(inner)));
        }
        return Ok(GdCondition { tag, class, fields });
    }
    if let Some(body) = CONDITION_BODIES.get(tag.saturating_sub(1) as usize) {
        read_fields(cursor, body, &mut fields)?;
    }
    Ok(GdCondition { tag, class, fields })
}

fn read_action(cursor: &mut Cursor<'_>) -> R<GdAction> {
    let tag = cursor.u32()?;
    let class = class_of(ACTION_CLASSES, tag).ok_or_else(|| {
        Error::new(ErrorKind::Parse).context(format!(
            "action tag {tag} at byte {} is outside the 1 … {} the dispatcher accepts",
            cursor.position().saturating_sub(4),
            ACTION_CLASSES.len()
        ))
    })?;
    let mut fields = Vec::new();
    match tag {
        17 => read_talk(cursor, &mut fields)?,
        18 => read_spawn(cursor, &mut fields)?,
        54 => read_set(cursor, &mut fields)?,
        _ => {
            if let Some(body) = ACTION_BODIES.get(tag.saturating_sub(1) as usize) {
                read_fields(cursor, body, &mut fields)?;
            }
        }
    }
    Ok(GdAction { tag, class, fields })
}

/// `Talk`: `u32, wstr, wstr, u8`, then `count x (u32, wstr, wstr, u8)`.
fn read_talk(cursor: &mut Cursor<'_>, fields: &mut Vec<GdField>) -> R<()> {
    fields.push(GdField::Word(cursor.u32()?));
    fields.push(GdField::Text(WStr::read(cursor)?));
    fields.push(GdField::Text(WStr::read(cursor)?));
    fields.push(GdField::Byte(cursor.u8()?));
    let count = bounded_count(cursor, GD_STATE_MACHINES_MAX_ACTIONS, 11, "Talk entries")?;
    let mut items = Vec::with_capacity(count.min(128));
    for _ in 0..count {
        items.push(vec![
            GdField::Word(cursor.u32()?),
            GdField::Text(WStr::read(cursor)?),
            GdField::Text(WStr::read(cursor)?),
            GdField::Byte(cursor.u8()?),
        ]);
    }
    fields.push(GdField::Repeated {
        count: count as u32,
        wide: true,
        items,
    });
    Ok(())
}

/// `FigureSpawn`: the fixed words, then `u16 count` and `count x u16`.
fn read_spawn(cursor: &mut Cursor<'_>, fields: &mut Vec<GdField>) -> R<()> {
    fields.push(GdField::Word(cursor.u32()?));
    fields.push(GdField::Byte(cursor.u8()?));
    for _ in 0..3 {
        fields.push(GdField::Half(cursor.u16()?));
    }
    fields.push(GdField::Word(cursor.u32()?));
    fields.push(GdField::Half(cursor.u16()?));
    fields.push(GdField::Half(cursor.u16()?));
    for _ in 0..4 {
        fields.push(GdField::Word(cursor.u32()?));
    }
    let count = bounded_half_count(
        cursor,
        GD_STATE_MACHINES_MAX_ACTIONS,
        2,
        "FigureSpawn cells",
    )?;
    let mut items = Vec::with_capacity(count.min(128));
    for _ in 0..count {
        items.push(vec![GdField::Half(cursor.u16()?)]);
    }
    fields.push(GdField::Repeated {
        count: count as u32,
        wide: false,
        items,
    });
    Ok(())
}

/// `SpecialSetObject`: `u32 count`, then `count x (u16, u16, u16, u16)`.
fn read_set(cursor: &mut Cursor<'_>, fields: &mut Vec<GdField>) -> R<()> {
    let count = bounded_count(
        cursor,
        GD_STATE_MACHINES_MAX_ACTIONS,
        8,
        "SpecialSetObject records",
    )?;
    let mut items = Vec::with_capacity(count.min(128));
    for _ in 0..count {
        items.push(vec![
            GdField::Half(cursor.u16()?),
            GdField::Half(cursor.u16()?),
            GdField::Half(cursor.u16()?),
            GdField::Half(cursor.u16()?),
        ]);
    }
    fields.push(GdField::Repeated {
        count: count as u32,
        wide: true,
        items,
    });
    Ok(())
}

/// Read a fixed body from the field table.
fn read_fields(cursor: &mut Cursor<'_>, body: &[Field], out: &mut Vec<GdField>) -> R<()> {
    for field in body {
        let value = match field {
            Field::Word => GdField::Word(cursor.u32()?),
            Field::Half => GdField::Half(cursor.u16()?),
            Field::Byte => GdField::Byte(cursor.u8()?),
            Field::Text => GdField::Text(WStr::read(cursor)?),
        };
        out.push(value);
    }
    Ok(())
}

/// Read a `u32` count and bound it by the bytes that remain, so it cannot drive an allocation.
fn bounded_count(cursor: &mut Cursor<'_>, cap: usize, min_bytes: usize, what: &str) -> R<usize> {
    let at = cursor.position();
    let raw = cursor.u32()?;
    bound(cursor, cap, min_bytes, what, at, u64::from(raw))
}

/// Read a `u16` count and bound it the same way (FigureSpawn's cell list is `u16`-counted).
fn bounded_half_count(
    cursor: &mut Cursor<'_>,
    cap: usize,
    min_bytes: usize,
    what: &str,
) -> R<usize> {
    let at = cursor.position();
    let raw = cursor.u16()?;
    bound(cursor, cap, min_bytes, what, at, u64::from(raw))
}

fn bound(
    cursor: &Cursor<'_>,
    cap: usize,
    min_bytes: usize,
    what: &str,
    at: usize,
    raw: u64,
) -> R<usize> {
    let count = usize::try_from(raw).map_err(|_| {
        Error::new(ErrorKind::Limit)
            .context(format!("the {what} count does not fit this address space"))
    })?;
    if count > cap {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "the payload declares {count} {what} at byte {at}, above the {cap} ceiling"
        )));
    }
    let floor = min_bytes.max(1);
    let possible = cursor.remaining() / floor;
    if count > possible {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "the payload declares {count} {what} at byte {at} but only {} bytes remain, at \
             least {floor} each",
            cursor.remaining()
        )));
    }
    Ok(count)
}

fn class_of(classes: &[&'static str], tag: u32) -> Option<&'static str> {
    let index = usize::try_from(tag.checked_sub(1)?).ok()?;
    classes.get(index).copied()
}

fn count_fields(fields: &[GdField], count: &mut usize) {
    for field in fields {
        match field {
            GdField::Text(_) => *count = count.saturating_add(1),
            GdField::Condition(condition) => count_fields(&condition.fields, count),
            GdField::Repeated { items, .. } => {
                for item in items {
                    count_fields(item, count);
                }
            }
            GdField::Word(_) | GdField::Half(_) | GdField::Byte(_) => {}
        }
    }
}

/// The field kind a condition or action body carries, from the loader's read functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    /// `u32` (`0x7868E0` / `0x786910` / `0x786940`).
    Word,
    /// `u16` (`0x786880`).
    Half,
    /// `u8` (`0x786820`).
    Byte,
    /// `wstr` (`0x786970`).
    Text,
}

use Field::{Byte as B, Half as H, Text as T, Word as W};
/// The condition tags' RTTI class names, in tag order (tag 1 at index 0).
///
/// Read from the golden image's `RTTICompleteObjectLocator` for each class's vtable; this
/// is what earns the names (`AGENTS.md`, rule "Never copy"). Tags 27 and 28 are the two logical
/// conditions and are decoded recursively.
const CONDITION_CLASSES: &[&str] = &[
    "FigureDeadEvent",           // 1
    "AvatarHasLevel",            // 2
    "BuildingInRangeCircle",     // 3
    "EnemyUnitInRangeCircle",    // 4
    "PlayerFigureInRangeCircle", // 5
    "PlayerHasBuiltBuilding",    // 6
    "PlayerHasResource",         // 7
    "FigureInRangeCircle",       // 8
    "FigureNotInRangeCircle",    // 9
    "FigureAlive",               // 10
    "FigureJob",                 // 11
    "DbVariable",                // 12
    "DbTimeElapsed",             // 13
    "DialogBegin",               // 14
    "DialogAnswer",              // 15
    "DialogEnd",                 // 16
    "InventoryLookup",           // 17
    "QuestBookLookup",           // 18
    "TimeOfDay",                 // 19
    "ClanMember",                // 20
    "ClanLevel",                 // 21
    "PlayerCashRequest",         // 22
    "FigureHasAggro",            // 23
    "FigureInRangeNpc",          // 24
    "FigureHasHealth",           // 25
    "MonumentOccupied",          // 26
    "ConditionLogicalAnd",       // 27
    "ConditionLogicalOr",        // 28
    "PlayerHasAttrib",           // 29
    "PlayerHasSkill",            // 30
    "RTSUnitExists",             // 31
    "IsInventoryOpen",           // 32
    "IsIsoView",                 // 33
    "IsNpcSelected",             // 34
    "IsMonumentSelected",        // 35
    "IsSpellMemorized",          // 36
    "IsMeleeAbilityActive",      // 37
    "IsBuildingSelected",        // 38
    "IsUnitLimit",               // 39
    "AdvancementLookUp",         // 40
    "IsSpeechPlaying",           // 41
    "IsInfoTextActive",          // 42
    "AvatarLocalTeleport",       // 43
    "IsCreoActive",              // 44
    "ObjectExistXY",             // 45
    "FigureHasMana",             // 46
    "FigureIsDominated",         // 47
];

/// The action tags' RTTI class names, in tag order (tag 1 at index 0).
///
/// Tags 39 (`EndDialog`) and 51 (`EndGame`) carry **no body**; 17, 18 and 54 have a
/// repeated sub-record and are decoded by `read_talk`, `read_spawn` and `read_set`.
const ACTION_CLASSES: &[&str] = &[
    "DbVariableSet",         // 1
    "DbVariableModify",      // 2
    "AiChangeGoal",          // 3
    "AttackWave",            // 4
    "ChangeObject",          // 5
    "ClanAttack",            // 6
    "FigureCastSpell",       // 7
    "FigureChangeEquip",     // 8
    "FigureChangeOwner",     // 9
    "FigureChangeUnit",      // 10
    "FigureAttack",          // 11
    "FigureGoto",            // 12
    "FigureVanish",          // 13
    "SetDirection",          // 14
    "SetEffect",             // 15
    "StopEffect",            // 16
    "Talk",                  // 17
    "FigureSpawn",           // 18
    "DbSetTimestamp",        // 19
    "FigureFollow",          // 20
    "FigureSetAnimType",     // 21
    "FigureSetDialogFlag",   // 22
    "QuestBegin",            // 23
    "QuestSolve",            // 24
    "QuestChangeState",      // 25
    "TransferItem",          // 26
    "TransferMoney",         // 27
    "TransferXP",            // 28
    "FigureStop",            // 29
    "ExecuteCameraScript",   // 30
    "FigureChangeRace",      // 31
    "FigureSetTalkingFlag",  // 32
    "FigureClearDialogFlag", // 33
    "LogString",             // 34
    "TransferResource",      // 35
    "RevealUnExplored",      // 36
    "CutScene",              // 37
    "CutSceneText",          // 38
    "EndDialog",             // 39
    "SetObject",             // 40
    "RemoveTransition",      // 41
    "ChangeBuildingOwner",   // 42
    "InterferenceText",      // 43
    "InfoText",              // 44
    "FigureSetHealth",       // 45
    "SetMinimapAlert",       // 46
    "FigureSetFreezeFlag",   // 47
    "FigureSetVIP",          // 48
    "FigureHoldPosition",    // 49
    "DbVariableReset",       // 50
    "EndGame",               // 51
    "KillNpc",               // 52
    "AddBindPoint",          // 53
    "SpecialSetObject",      // 54
    "BuildingChangeRace",    // 55
    "AvatarTeleport",        // 56
    "FigureSetMana",         // 57
    "UISoundEvent",          // 58
];

/// The scalar body of each condition tag, in stream order (after the tag).
///
/// Read from the loader (`0x8E59B0` dispatch and each class's constructor) and
/// cross-checked against the writer (each class's `Save` at `vtable + 4`). `W` is a
/// `u32`, `H` a `u16`, `B` a `u8` and `T` a `wstr`. Tags 27 and 28 are empty here because
/// their bodies are two nested conditions, not scalars.
const CONDITION_BODIES: &[&[Field]] = &[
    &[W, W, W],                   // 1 FigureDeadEvent
    &[W, W, W, W],                // 2 AvatarHasLevel
    &[W, W, H, H, H, W, W],       // 3 BuildingInRangeCircle
    &[W, W, H, H, H, W, W],       // 4 EnemyUnitInRangeCircle
    &[W, W, H, H, H, W],          // 5 PlayerFigureInRangeCircle
    &[W, W, W, W, W, W],          // 6 PlayerHasBuiltBuilding
    &[W, W, W, W, W, W],          // 7 PlayerHasResource
    &[W, W, W, H, H, H],          // 8 FigureInRangeCircle
    &[W, W, W, H, H, H],          // 9 FigureNotInRangeCircle
    &[W, W, W],                   // 10 FigureAlive
    &[W, W, W, W],                // 11 FigureJob
    &[W, W, T, B, W, T, B, W, W], // 12 DbVariable
    &[W, W, T, W, W],             // 13 DbTimeElapsed
    &[W, W, W],                   // 14 DialogBegin
    &[W, W, W, W],                // 15 DialogAnswer
    &[W, W, W],                   // 16 DialogEnd
    &[W, W, H, W, B, W],          // 17 InventoryLookup
    &[W, W, W, W],                // 18 QuestBookLookup
    &[W, W, W, W],                // 19 TimeOfDay
    &[W, W, B, W],                // 20 ClanMember
    &[W, W, B, W],                // 21 ClanLevel
    &[W, W, W],                   // 22 PlayerCashRequest
    &[W, W, W, W],                // 23 FigureHasAggro
    &[W, W, W, W, H],             // 24 FigureInRangeNpc
    &[W, W, W, B],                // 25 FigureHasHealth
    &[W, W, H, H, H],             // 26 MonumentOccupied
    &[],                          // 27 ConditionLogicalAnd (two nested conditions)
    &[],                          // 28 ConditionLogicalOr (two nested conditions)
    &[W, W, W, W, W],             // 29 PlayerHasAttrib
    &[W, W, W, W, W],             // 30 PlayerHasSkill
    &[W, W, W, W, W],             // 31 RTSUnitExists
    &[W, W, W],                   // 32 IsInventoryOpen
    &[W, W],                      // 33 IsIsoView
    &[W, W, W],                   // 34 IsNpcSelected
    &[W, W, H, H, B],             // 35 IsMonumentSelected
    &[W, W, H],                   // 36 IsSpellMemorized
    &[W, W, W],                   // 37 IsMeleeAbilityActive
    &[W, W, B, H, H, B],          // 38 IsBuildingSelected
    &[W, W, B, H, B],             // 39 IsUnitLimit
    &[W, W, H, H, B],             // 40 AdvancementLookUp
    &[W, W],                      // 41 IsSpeechPlaying
    &[W, W],                      // 42 IsInfoTextActive
    &[W, W],                      // 43 AvatarLocalTeleport
    &[W, W, W],                   // 44 IsCreoActive
    &[W, W, W, W, H],             // 45 ObjectExistXY
    &[W, W, W, B],                // 46 FigureHasMana
    &[W, W, W],                   // 47 FigureIsDominated
];

/// The scalar body of each action tag, in stream order (after the tag).
///
/// The same two sources as [`CONDITION_BODIES`]. Empty bodies for the two bodyless
/// actions; the three repeated bodies are built by their own functions.
const ACTION_BODIES: &[&[Field]] = &[
    &[T, B, T, W, W],    // 1 DbVariableSet
    &[T, W, B, W],       // 2 DbVariableModify
    &[B, B],             // 3 AiChangeGoal
    &[B, B, B],          // 4 AttackWave
    &[H, H, H, H, W],    // 5 ChangeObject
    &[H, B, H, H, B],    // 6 ClanAttack
    &[W, H, W, B, H, H], // 7 FigureCastSpell
    &[W, H, H],          // 8 FigureChangeEquip
    &[W, H],             // 9 FigureChangeOwner
    &[W, H, W],          // 10 FigureChangeUnit
    &[H, H, W],          // 11 FigureAttack
    &[W, H, H, H, W, W], // 12 FigureGoto
    &[W],                // 13 FigureVanish
    &[W, W, W, B],       // 14 SetDirection
    &[B, H, H, H, H, H], // 15 SetEffect
    &[B, H, H, H],       // 16 StopEffect
    &[],                 // 17 Talk
    &[],                 // 18 FigureSpawn
    &[T, W],             // 19 DbSetTimestamp
    &[W, W, W],          // 20 FigureFollow
    &[W, B],             // 21 FigureSetAnimType
    &[W, W],             // 22 FigureSetDialogFlag
    &[W, W],             // 23 QuestBegin
    &[W, W],             // 24 QuestSolve
    &[W, W],             // 25 QuestChangeState
    &[W, H, H, B, H],    // 26 TransferItem
    &[W, B],             // 27 TransferMoney
    &[W, B],             // 28 TransferXP
    &[W],                // 29 FigureStop
    &[T],                // 30 ExecuteCameraScript
    &[W, B],             // 31 FigureChangeRace
    &[W, W],             // 32 FigureSetTalkingFlag
    &[W],                // 33 FigureClearDialogFlag
    &[T],                // 34 LogString
    &[B, H, B, B],       // 35 TransferResource
    &[H, H, H],          // 36 RevealUnExplored
    &[W],                // 37 CutScene
    &[W, T, T, B],       // 38 CutSceneText
    &[],                 // 39 EndDialog
    &[H, H, H, H, W, W], // 40 SetObject
    &[T, T],             // 41 RemoveTransition
    &[H, H],             // 42 ChangeBuildingOwner
    &[W, T, T, B, W],    // 43 InterferenceText
    &[T, T, B, W],       // 44 InfoText
    &[W, H, W],          // 45 FigureSetHealth
    &[H, H, H],          // 46 SetMinimapAlert
    &[W, W],             // 47 FigureSetFreezeFlag
    &[W, W],             // 48 FigureSetVIP
    &[W, W],             // 49 FigureHoldPosition
    &[T, W],             // 50 DbVariableReset
    &[],                 // 51 EndGame
    &[W],                // 52 KillNpc
    &[H, H],             // 53 AddBindPoint
    &[],                 // 54 SpecialSetObject
    &[H, H, B],          // 55 BuildingChangeRace
    &[H, H],             // 56 AvatarTeleport
    &[W, H, W],          // 57 FigureSetMana
    &[W],                // 58 UISoundEvent
];
