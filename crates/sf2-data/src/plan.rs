// SPDX-License-Identifier: GPL-3.0-or-later
//! The recovered record layouts, and the decoder that applies them.
//!
//! A layout is a list of reads in the order the loader performs them, optionally behind a version
//! byte. The table only contains layouts that **close exactly** on the shipped bytes: the rig
//! `tools/sf2/record_parse.py` replays each plan over the real payload and requires
//! `4 + sum(records) == payload` for the base and the addon database. A chunk without such a
//! layout is not guessed at — the database keeps its bytes and names the reason
//! (see [`crate::Decoded::Preserved`]).
//!
//! Every entry carries the address of its loader in the spelling of `docs/spec/SF2-DB.md`
//! (`src:` addresses in that document); the `class` field is the RTTI name the loader's assert
//! string gives, or `""` where the chunk has no class name yet.

use crate::stream::{Cursor, StreamError};
use std::fmt;

/// One read of a record, in stream order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// One byte.
    U8,
    /// Two bytes, little-endian.
    U16,
    /// Four bytes, little-endian.
    U32,
    /// `u32 byte count` then the bytes (`0x0044d730`).
    Str,
    /// `u32 code-unit count` then `2 * count` bytes (`0x0059b0c0`).
    WStr,
    /// `u32 count` then `count` entries of two `u32` (`0x00727b80`; the second is not stored).
    Vec8,
    /// `u32 count` then `count` `u32` (`0x0071b520`).
    Vec4,
    /// `u32 count` then `count` entries of `u8, u32, u32` (the attack condition list).
    Vec9,
    /// `u32 count` then `count` entries of three `u32` (`0x00729c90` and `0x0072d610`).
    Vec12,
    /// `u32 count` then `count` entries of `u32, u8, u8, str, str` (`0x00720000`).
    Vec64,
    /// `u32 count` then `count` entries of `u16, u32, 14 B` (`0x0072cf50` → `0x00729f20`).
    Cf50,
    /// `u32 count` then `count` entries of `u8, u16` (`0x00728400`, an 8-byte in-memory entry).
    Res,
    /// `u16 count` then `count` `u16` (`0x007281b0`; the unit loaders read two of these in a row).
    U16List,
    /// `u32 count` then `count` entries of `ops`: a helper list whose entry is not one of the
    /// shapes above (`0x00724830`, `0x00721070`, `0x00721430`, `0x00725440`).
    List(&'static [Op]),
    /// One byte that must be 1: a version byte a constructor reads *after* its base share
    /// (`0x00728710`, `0x0071da80`).
    Ver1,
    /// The `CResBuildingCommon` share (`0x00726b60`): version 6, then the fields every building
    /// class carries.
    BuildingBase,
    /// `u8 version (1)`, `u32 count`, `count` entries of three `u32` (`0x00727a30`).
    SpellManager,
    /// `u8 version (1)`, `u32 count`, `count` `CGtAttack` records (`0x00723c10` → `0x007233b0`).
    Attack,
    /// The whole `CResUnitBase` share of a record (`0x00719790` + `0x0071e8a0`).
    UnitBase,
    /// `n` bytes read as one block, kept unsigned (12-byte transforms and the like).
    Blob(u8),
}

/// The reads of an older version a loader still accepts, when its branch for that version reads a
/// different shape.
#[derive(Debug, Clone, Copy)]
pub struct Older {
    /// The version byte the reads below belong to.
    pub version: u8,
    /// The reads, in order, for this version.
    pub ops: &'static [Op],
}

/// A chunk's layout: the version bytes it accepts and the reads after them.
#[derive(Debug, Clone, Copy)]
pub struct Plan {
    /// RTTI class the loader belongs to where known, `""` otherwise.
    pub class: &'static str,
    /// The loader address in `SpellForce2.exe`, `0` where the reader is not statically bound.
    pub loader: u32,
    /// Version bytes the loader accepts, `None` where it reads no version of its own.
    pub versions: Option<&'static [u8]>,
    /// The reads, in order, for the current version.
    pub ops: &'static [Op],
    /// The reads of the older accepted version, when that branch reads a different shape. A loader
    /// keeps the older branch for saves and older databases; the PAK copy of `GameData.cff` in
    /// `sf2_base01.pak` is an older build that still uses it (`docs/spec/SF2-DB.md`).
    pub older: Option<Older>,
}

/// One decoded field or group of fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A one-byte read.
    U8(u8),
    /// A two-byte read, little-endian.
    U16(u16),
    /// A four-byte read, little-endian.
    U32(u32),
    /// A narrow string.
    Str(String),
    /// A wide (UTF-16LE) string.
    WStr(String),
    /// A block of `n` bytes read without interpretation.
    Blob(Vec<u8>),
    /// A list of entries, each entry its own sequence of values.
    List(Vec<Vec<Value>>),
    /// A nested record body (a base class's share, or one `CGtAttack`).
    Group(Vec<Value>),
}

/// One record of a chunk: where it lies in the payload and what the loader reads from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Zero-based record index.
    pub index: usize,
    /// Byte offset in the chunk payload (the count word is not part of any record).
    pub offset: usize,
    /// Length of the record on the stream.
    pub len: usize,
    /// The version byte the record was read under; `None` when the plan reads none.
    pub version: Option<u8>,
    /// The fields, in stream order.
    pub fields: Vec<Value>,
}

/// Why a payload does not decode under its plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// A read ran past the end of the payload.
    Truncated {
        record: usize,
        at: usize,
        wanted: usize,
        left: usize,
    },
    /// A version byte is not one the loader accepts.
    Version {
        record: usize,
        at: usize,
        found: u8,
        expected: &'static [u8],
    },
    /// The records closed early or late: the payload has bytes over.
    Trailing {
        record: usize,
        at: usize,
        left: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated {
                record,
                at,
                wanted,
                left,
            } => {
                write!(
                    f,
                    "record {record}: want {wanted} B at +{at:#x}, {left} left"
                )
            }
            Self::Version {
                record,
                at,
                found,
                expected,
            } => write!(
                f,
                "record {record}: version {found:#04x} at +{at:#x}, loader accepts {:02x?}",
                expected
            ),
            Self::Trailing { record, at, left } => {
                write!(f, "{left} B left over after record {record} at +{at:#x}")
            }
        }
    }
}

fn truncated(record: usize, error: StreamError) -> DecodeError {
    DecodeError::Truncated {
        record,
        at: error.at,
        wanted: error.wanted,
        left: error.left,
    }
}

/// Decode a chunk payload (`u32 count` then the records) under one plan.
pub fn decode(plan: &Plan, data: &[u8]) -> Result<Vec<Record>, DecodeError> {
    let mut cursor = Cursor::new(data);
    let count = cursor.count().map_err(|e| truncated(0, e))?;
    let mut records = Vec::with_capacity(count.min(data.len() / 2));
    for index in 0..count {
        let offset = cursor.position();
        let mut version = None;
        if let Some(versions) = plan.versions {
            let at = cursor.position();
            let found = cursor.u8().map_err(|e| truncated(index, e))?;
            if !versions.contains(&found) {
                return Err(DecodeError::Version {
                    record: index,
                    at,
                    found,
                    expected: versions,
                });
            }
            version = Some(found);
        }
        let ops = match (version, plan.older) {
            (Some(found), Some(older)) if older.version == found => older.ops,
            _ => plan.ops,
        };
        let mut fields = Vec::new();
        run_ops(ops, &mut cursor, index, &mut fields)?;
        let len = cursor.position().saturating_sub(offset);
        records.push(Record {
            index,
            offset,
            len,
            version,
            fields,
        });
    }
    if !cursor.at_end() {
        return Err(DecodeError::Trailing {
            record: count,
            at: cursor.position(),
            left: cursor.remaining(),
        });
    }
    Ok(records)
}

fn run_ops(
    ops: &[Op],
    cursor: &mut Cursor,
    record: usize,
    out: &mut Vec<Value>,
) -> Result<(), DecodeError> {
    for op in ops {
        let value = match op {
            Op::U8 => Value::U8(cursor.u8().map_err(|e| truncated(record, e))?),
            Op::U16 => Value::U16(cursor.u16().map_err(|e| truncated(record, e))?),
            Op::U32 => Value::U32(cursor.u32().map_err(|e| truncated(record, e))?),
            Op::Str => Value::Str(cursor.string().map_err(|e| truncated(record, e))?),
            Op::WStr => Value::WStr(cursor.wide_string().map_err(|e| truncated(record, e))?),
            Op::Blob(n) => Value::Blob(
                cursor
                    .take(usize::from(*n))
                    .map_err(|e| truncated(record, e))?
                    .to_vec(),
            ),
            Op::Vec8 => {
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 8));
                for _ in 0..n {
                    let a = cursor.u32().map_err(|e| truncated(record, e))?;
                    let b = cursor.u32().map_err(|e| truncated(record, e))?;
                    entries.push(vec![Value::U32(a), Value::U32(b)]);
                }
                Value::List(entries)
            }
            Op::Vec4 => {
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 4));
                for _ in 0..n {
                    let a = cursor.u32().map_err(|e| truncated(record, e))?;
                    entries.push(vec![Value::U32(a)]);
                }
                Value::List(entries)
            }
            Op::Vec9 => {
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 9));
                for _ in 0..n {
                    let a = cursor.u8().map_err(|e| truncated(record, e))?;
                    let b = cursor.u32().map_err(|e| truncated(record, e))?;
                    let c = cursor.u32().map_err(|e| truncated(record, e))?;
                    entries.push(vec![Value::U8(a), Value::U32(b), Value::U32(c)]);
                }
                Value::List(entries)
            }
            Op::Vec12 => {
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 12));
                for _ in 0..n {
                    let mut entry = Vec::new();
                    run_ops(&[Op::U32, Op::U32, Op::U32], cursor, record, &mut entry)?;
                    entries.push(entry);
                }
                Value::List(entries)
            }
            Op::Vec64 => {
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 12));
                for _ in 0..n {
                    let mut entry = Vec::new();
                    run_ops(
                        &[Op::U32, Op::U8, Op::U8, Op::Str, Op::Str],
                        cursor,
                        record,
                        &mut entry,
                    )?;
                    entries.push(entry);
                }
                Value::List(entries)
            }
            Op::Cf50 => {
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 20));
                for _ in 0..n {
                    let mut entry = Vec::new();
                    run_ops(
                        &[Op::U16, Op::U32, Op::Blob(14)],
                        cursor,
                        record,
                        &mut entry,
                    )?;
                    entries.push(entry);
                }
                Value::List(entries)
            }
            Op::Res => {
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 3));
                for _ in 0..n {
                    let mut entry = Vec::new();
                    run_ops(&[Op::U8, Op::U16], cursor, record, &mut entry)?;
                    entries.push(entry);
                }
                Value::List(entries)
            }
            Op::U16List => {
                let n = usize::from(cursor.u16().map_err(|e| truncated(record, e))?);
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 2));
                for _ in 0..n {
                    let a = cursor.u16().map_err(|e| truncated(record, e))?;
                    entries.push(vec![Value::U16(a)]);
                }
                Value::List(entries)
            }
            Op::List(ops) => {
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 2));
                for _ in 0..n {
                    let mut entry = Vec::new();
                    run_ops(ops, cursor, record, &mut entry)?;
                    entries.push(entry);
                }
                Value::List(entries)
            }
            Op::Ver1 => {
                let at = cursor.position();
                let version = cursor.u8().map_err(|e| truncated(record, e))?;
                if version != 1 {
                    return Err(DecodeError::Version {
                        record,
                        at,
                        found: version,
                        expected: &[1],
                    });
                }
                Value::U8(version)
            }
            Op::BuildingBase => {
                let at = cursor.position();
                let version = cursor.u8().map_err(|e| truncated(record, e))?;
                if version != 6 {
                    return Err(DecodeError::Version {
                        record,
                        at,
                        found: version,
                        expected: &[6],
                    });
                }
                let mut body = vec![Value::U8(version)];
                // 0x00726b60: four words and a byte, four narrow strings, then the three helper
                // shares every building class owns.
                run_ops(
                    &[
                        Op::U16,
                        Op::U8,
                        Op::U16,
                        Op::U16,
                        Op::U16,
                        Op::U32,
                        Op::U32,
                        Op::U32,
                        Op::U8,
                        Op::Str,
                        Op::Str,
                        Op::Str,
                        Op::Str,
                        Op::SpellManager,
                        Op::Vec64,
                        Op::Vec8,
                    ],
                    cursor,
                    record,
                    &mut body,
                )?;
                Value::Group(body)
            }
            Op::SpellManager => {
                let at = cursor.position();
                let version = cursor.u8().map_err(|e| truncated(record, e))?;
                if version != 1 {
                    return Err(DecodeError::Version {
                        record,
                        at,
                        found: version,
                        expected: &[1],
                    });
                }
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut body = vec![Value::U8(version), Value::U32(n as u32)];
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 12));
                for _ in 0..n {
                    let a = cursor.u32().map_err(|e| truncated(record, e))?;
                    let b = cursor.u32().map_err(|e| truncated(record, e))?;
                    let c = cursor.u32().map_err(|e| truncated(record, e))?;
                    entries.push(vec![Value::U32(a), Value::U32(b), Value::U32(c)]);
                }
                body.push(Value::List(entries));
                Value::Group(body)
            }
            Op::Attack => {
                let at = cursor.position();
                let version = cursor.u8().map_err(|e| truncated(record, e))?;
                if version != 1 {
                    return Err(DecodeError::Version {
                        record,
                        at,
                        found: version,
                        expected: &[1],
                    });
                }
                let n = cursor.count().map_err(|e| truncated(record, e))?;
                let mut entries = Vec::with_capacity(n.min(cursor.remaining() / 5));
                for _ in 0..n {
                    let mut entry = Vec::new();
                    let vat = cursor.position();
                    let attack_version = cursor.u8().map_err(|e| truncated(record, e))?;
                    let fields: &[Op] = match attack_version {
                        // CGtAttack version 2 carries two u32 more than version 1 (0x00723400).
                        2 => &[
                            Op::U32,
                            Op::U8,
                            Op::U8,
                            Op::U32,
                            Op::U32,
                            Op::U32,
                            Op::U16,
                            Op::U32,
                            Op::U32,
                            Op::U32,
                            Op::U32,
                        ],
                        1 => &[
                            Op::U32,
                            Op::U8,
                            Op::U8,
                            Op::U32,
                            Op::U32,
                            Op::U32,
                            Op::U16,
                            Op::U32,
                            Op::U32,
                        ],
                        other => {
                            return Err(DecodeError::Version {
                                record,
                                at: vat,
                                found: other,
                                expected: &[1, 2],
                            })
                        }
                    };
                    entry.push(Value::U8(attack_version));
                    run_ops(fields, cursor, record, &mut entry)?;
                    let conditions = cursor.count().map_err(|e| truncated(record, e))?;
                    let mut list = Vec::with_capacity(conditions.min(cursor.remaining() / 9));
                    for _ in 0..conditions {
                        let a = cursor.u8().map_err(|e| truncated(record, e))?;
                        let b = cursor.u32().map_err(|e| truncated(record, e))?;
                        let c = cursor.u32().map_err(|e| truncated(record, e))?;
                        list.push(vec![Value::U8(a), Value::U32(b), Value::U32(c)]);
                    }
                    entry.push(Value::List(list));
                    entries.push(entry);
                }
                Value::Group(vec![Value::U8(version), Value::List(entries)])
            }
            Op::UnitBase => {
                let mut body = Vec::new();
                // 0x00719790: the CResUnitID every unit record opens with — an id and a
                // category (the unit's class: 1 NPC, 2 RTS, 3 hero, 4 avatar; SF2-DB-UNITID).
                run_ops(&[Op::U32, Op::U32], cursor, record, &mut body)?;
                let at = cursor.position();
                let version = cursor.u8().map_err(|e| truncated(record, e))?;
                if version != 1 {
                    return Err(DecodeError::Version {
                        record,
                        at,
                        found: version,
                        expected: &[1],
                    });
                }
                body.push(Value::U8(version));
                // 0x0071e8a0: ten fixed fields, seven strings, then three lists.
                run_ops(
                    &[
                        Op::U16,
                        Op::U16,
                        Op::U16,
                        Op::U32,
                        Op::U8,
                        Op::U8,
                        Op::U16,
                        Op::U8,
                        Op::U16,
                        Op::U32,
                        Op::Str,
                        Op::Str,
                        Op::Str,
                        Op::Str,
                        Op::Str,
                        Op::Str,
                        Op::Str,
                        Op::Vec64,
                        Op::SpellManager,
                        Op::Vec8,
                    ],
                    cursor,
                    record,
                    &mut body,
                )?;
                Value::Group(body)
            }
        };
        out.push(value);
    }
    Ok(())
}

const TEXT: &[Op] = &[Op::Str, Op::WStr];
/// `0x00724830`: one byte and a narrow string per entry (`CResSpell`'s second list).
const U8_STR: &[Op] = &[Op::U8, Op::Str];
/// `0x00725440`: `CResBuildingUpgrade`, read once per entry of a building's upgrade list.
const BUILDING_UPGRADE: &[Op] = &[
    Op::Ver1,
    Op::U16,
    Op::U16,
    Op::U16,
    Op::U32,
    Op::U16,
    Op::U8,
    Op::U8,
    Op::Str,
    Op::Str,
    Op::Str,
    Op::Vec8,
    Op::U16List,
    Op::U16List,
    Op::Res,
    Op::Vec64,
    Op::Vec64,
    Op::SpellManager,
];
/// `0x00719f40`: `u16, u32` per entry (a player template's levels).
const U16_U32: &[Op] = &[Op::U16, Op::U32];
/// `0x00719e40`: a player template's rows, with `0x00729f20`'s four words inside each.
const PLAYER_ROW: &[Op] = &[Op::U8, Op::U32, Op::U32, Op::U32, Op::U32, Op::U16, Op::U8];
/// `0x00719bf0` / `0x007241c0`: `u32, u8` per entry.
const U32_U8: &[Op] = &[Op::U32, Op::U8];
/// `0x00720fa0`: `u32, u16` per entry.
const U32_U16: &[Op] = &[Op::U32, Op::U16];
/// `0x007213b0`: `u32, u16, u32` per entry.
const U32_U16_U32: &[Op] = &[Op::U32, Op::U16, Op::U32];
/// `0x00721430`: two narrow strings per entry.
const STR_STR: &[Op] = &[Op::Str, Op::Str];
/// `0x00719790` and then a word: the `CResUnitID` a reference opens with (id, category),
/// plus a `u16`.
const UNIT_PAIR_U16: &[Op] = &[Op::U32, Op::U32, Op::U16];
/// A language record: a key and two wide strings, the first of them empty in most records.
const LANGUAGE: &[Op] = &[Op::U32, Op::WStr, Op::WStr];
/// The two language chunks that carry a third wide string.
const LANGUAGE3: &[Op] = &[Op::U32, Op::WStr, Op::WStr, Op::WStr];

/// The plan for a chunk id, or `None` where no layout closes on the shipped bytes.
///
/// The rows are the verified half of `docs/spec/SF2-DB.md`'s chunk table: 26 of the base
/// database's 27 chunks (only 9000 is still without a reader, spec O1), the two text chunks, and
/// the nineteen language shapes (fifteen with two wide strings, two with three, and the two that
/// carry a kind word between key and text).
pub fn plan(id: u16) -> Option<&'static Plan> {
    Some(match id {
        9001 => &Plan {
            class: "CResItemEquipment",
            loader: 0x0071_b650,
            versions: Some(&[3, 2]),
            older: Some(Older {
                version: 2,
                ops: &[
                    Op::U32,
                    Op::U8,
                    Op::U16,
                    Op::U16,
                    Op::U16,
                    Op::U32,
                    Op::U16,
                    Op::U32,
                    Op::U32,
                    Op::U32,
                    Op::Str,
                    Op::Str,
                    Op::Str,
                    Op::Str,
                    Op::Vec8,
                    Op::Attack,
                    Op::Vec64,
                    Op::Vec4,
                ],
            }),
            ops: &[
                Op::U32,
                Op::U8,
                Op::U16,
                Op::U16,
                Op::U16,
                Op::U32,
                Op::U16,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U8,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Vec8,
                Op::Attack,
                Op::Vec64,
                Op::Vec4,
            ],
        },
        // 0x0071f510: CResSpell. Nine fixed reads, a narrow string, the three-u32 list at
        // 0x00729c90, the 0x00724830 list of `u8, str` entries, then 0x0071b520.
        9002 => &Plan {
            class: "CResSpell",
            loader: 0x0071_f510,
            versions: Some(&[5]),
            older: None,
            ops: &[
                Op::U32,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U32,
                Op::U8,
                Op::U32,
                Op::U8,
                Op::Str,
                Op::Vec12,
                Op::List(U8_STR),
                Op::Vec4,
            ],
        },
        9003 => &Plan {
            class: "",
            loader: 0x0071_c970,
            versions: Some(&[1]),
            older: None,
            ops: TEXT,
        },
        9004 => &Plan {
            class: "",
            loader: 0x0072_8b90,
            versions: Some(&[1]),
            older: None,
            ops: &[
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U16,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U8,
                Op::U16,
                Op::U16,
                Op::U16,
                Op::U32,
                Op::Vec8,
            ],
        },
        9005 => &Plan {
            class: "CResUnitNPC",
            loader: 0x0071_dfb0,
            versions: None,
            older: None,
            ops: &[Op::UnitBase, Op::U8, Op::Blob(12), Op::Attack],
        },
        // 0x0071e250: CResUnitRTS. After its own fields the attack manager and two list helpers
        // (`0x00728400` then `0x007281b0`, whose two u16 lists are read in a row).
        9006 => &Plan {
            class: "CResUnitRTS",
            loader: 0x0071_e250,
            versions: None,
            older: None,
            ops: &[
                Op::UnitBase,
                Op::U8,
                Op::U8,
                Op::U32,
                Op::U8,
                Op::Blob(12),
                Op::U8,
                Op::U8,
                Op::Attack,
                Op::Res,
                Op::U16List,
                Op::U16List,
            ],
        },
        // 0x00728710: CResBuildingNPC. The shared building body (0x00726b60, version 6) and then
        // a version byte of its own; it reads nothing else.
        9007 => &Plan {
            class: "CResBuildingNPC",
            loader: 0x0072_8710,
            versions: None,
            older: None,
            ops: &[Op::BuildingBase, Op::Ver1],
        },
        // 0x0071da80: CResBuildingRTS. The shared body and the trailing version byte, then its own
        // fields and a list whose entries are read by 0x00725440 (CResBuildingUpgrade).
        9008 => &Plan {
            class: "CResBuildingRTS",
            loader: 0x0071_da80,
            versions: None,
            older: None,
            ops: &[
                Op::BuildingBase,
                Op::Ver1,
                Op::U8,
                Op::U32,
                Op::U8,
                Op::U8,
                Op::U16,
                Op::Str,
                Op::List(BUILDING_UPGRADE),
                Op::U16List,
                Op::U16List,
                Op::Res,
                Op::Vec4,
            ],
        },
        9012 => &Plan {
            class: "",
            loader: 0x0072_5be0,
            versions: None,
            older: None,
            ops: &[Op::U16, Op::U32],
        },
        // 0x0071ddf0: CResHead. Version 2 reads a word and a byte where version 1 reads only the
        // word (`0x0071de7e` vs `0x0071deb8`); the shipped records are all version 2.
        9013 => &Plan {
            class: "CResHead",
            loader: 0x0071_ddf0,
            versions: Some(&[2, 1]),
            older: Some(Older {
                version: 1,
                ops: &[Op::U32, Op::U32, Op::U32, Op::Str, Op::Vec64],
            }),
            ops: &[Op::U32, Op::U8, Op::U32, Op::U32, Op::Str, Op::Vec64],
        },
        9014 => &Plan {
            class: "",
            loader: 0x0072_8a20,
            versions: Some(&[3]),
            older: None,
            ops: &[
                Op::U32,
                Op::U8,
                Op::U8,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Vec64,
            ],
        },
        9015 => &Plan {
            class: "",
            loader: 0x0072_8f70,
            versions: None,
            older: None,
            ops: &[
                Op::U32,
                Op::U8,
                Op::U16,
                Op::U32,
                Op::U32,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Vec64,
            ],
        },
        9020 => &Plan {
            class: "",
            loader: 0x0072_99d0,
            versions: None,
            older: None,
            ops: &[Op::U16],
        },
        // 0x00721ca0: version 2. Four helper lists, then a list of 0x00719790 pairs and a word;
        // the fourth list reads two strings per entry itself rather than through a helper call.
        9025 => &Plan {
            class: "",
            loader: 0x0072_1ca0,
            versions: Some(&[2]),
            older: None,
            ops: &[
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U8,
                Op::U32,
                Op::U32,
                Op::U8,
                Op::Str,
                Op::Str,
                Op::List(U32_U16),
                Op::List(U32_U16_U32),
                Op::List(U32_U16),
                Op::List(STR_STR),
                Op::List(UNIT_PAIR_U16),
            ],
        },
        // 0x0071a200: CResPlayerTemplate, version 4. Version 3 has no `u32`-only list after the
        // first one, so only the version-4 shape is in the table.
        9029 => &Plan {
            class: "CResPlayerTemplate",
            loader: 0x0071_a200,
            versions: Some(&[4]),
            older: None,
            ops: &[
                Op::U32,
                Op::U32,
                Op::Str,
                Op::List(U16_U32),
                Op::Vec4,
                Op::List(PLAYER_ROW),
                Op::List(U32_U8),
                Op::Vec4,
            ],
        },
        9026 => &Plan {
            class: "",
            loader: 0x0072_9110,
            versions: None,
            older: None,
            ops: &[Op::U32, Op::Blob(12), Op::Blob(12), Op::Blob(12)],
        },
        9027 => &Plan {
            class: "CResSkill",
            loader: 0x0071_acc0,
            versions: Some(&[3]),
            older: None,
            ops: &[
                Op::U32,
                Op::U32,
                Op::U16,
                Op::U16,
                Op::U16,
                Op::U16,
                Op::Str,
                Op::Str,
                Op::Vec8,
                Op::SpellManager,
            ],
        },
        // 0x00729300: CResUnitAvatar; the wide string is read at 0x0059b0c0 before 0x0072cf50.
        9028 => &Plan {
            class: "CResUnitAvatar",
            loader: 0x0072_9300,
            versions: None,
            older: None,
            ops: &[
                Op::UnitBase,
                Op::U8,
                Op::U16,
                Op::U16,
                Op::U8,
                Op::U32,
                Op::WStr,
                Op::Cf50,
                Op::Vec4,
                Op::SpellManager,
            ],
        },
        9030 => &Plan {
            class: "CResItemGenericBase",
            loader: 0x0071_b0a0,
            versions: Some(&[7, 6]),
            older: Some(Older {
                version: 6,
                ops: &[
                    Op::U32,
                    Op::U32,
                    Op::U8,
                    Op::U32,
                    Op::U32,
                    Op::U32,
                    Op::U16,
                    Op::U32,
                    Op::U32,
                    Op::U32,
                    Op::U16,
                    Op::U16,
                    Op::U16,
                    Op::Str,
                    Op::Str,
                    Op::Str,
                    Op::Str,
                    Op::Attack,
                    Op::Vec64,
                    Op::Vec4,
                ],
            }),
            ops: &[
                Op::U32,
                Op::U32,
                Op::U8,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U16,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U16,
                Op::U16,
                Op::U16,
                Op::U8,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Attack,
                Op::Vec64,
                Op::Vec4,
            ],
        },
        9031 => &Plan {
            class: "CResItemGenericPrefix",
            loader: 0x0072_2c20,
            versions: Some(&[7]),
            older: None,
            ops: &[
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U16,
                Op::U8,
                Op::Str,
                Op::Vec4,
            ],
        },
        9032 => &Plan {
            class: "CResItemGenericSuffix",
            loader: 0x0072_7d70,
            versions: Some(&[7]),
            older: None,
            ops: &[
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U16,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U16,
                Op::U8,
                Op::Str,
                Op::Vec4,
                Op::Vec9,
                Op::Vec8,
            ],
        },
        9033 => &Plan {
            class: "",
            loader: 0x0072_8810,
            versions: None,
            older: None,
            ops: &[Op::U32, Op::U8, Op::U8],
        },
        9034 => &Plan {
            class: "CResItemMisc",
            loader: 0x0072_3e00,
            versions: Some(&[1]),
            older: None,
            ops: &[
                Op::U32,
                Op::U8,
                Op::U32,
                Op::U32,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::Str,
            ],
        },
        9038 => &Plan {
            class: "CResAbility",
            loader: 0x0072_8580,
            versions: Some(&[2]),
            older: None,
            ops: &[Op::U32, Op::U8, Op::Str, Op::Str],
        },
        // 0x00729740: CResUnitHero; a narrow and a wide string, then all three list helpers.
        9049 => &Plan {
            class: "CResUnitHero",
            loader: 0x0072_9740,
            versions: None,
            older: None,
            ops: &[
                Op::UnitBase,
                Op::U8,
                Op::U16,
                Op::U8,
                Op::U32,
                Op::Str,
                Op::WStr,
                Op::Cf50,
                Op::Vec12,
                Op::Vec12,
            ],
        },
        // 0x007249e0: CResUnitUpgrade. Three narrow strings (0x0044d730 three times from
        // 0x00724b15), then one 0x007281b0 and two 0x00728400 lists.
        9054 => &Plan {
            class: "CResUnitUpgrade",
            loader: 0x0072_49e0,
            versions: Some(&[1]),
            older: None,
            ops: &[
                Op::U16,
                Op::U16,
                Op::U32,
                Op::U32,
                Op::U32,
                Op::U8,
                Op::U8,
                Op::Str,
                Op::Str,
                Op::Str,
                Op::U16List,
                Op::U16List,
                Op::Res,
                Op::Res,
            ],
        },
        // 0x007243f0: CResItemSet, version 2. Version 1 has no `u32, u8, u32` triple after the
        // four `u8, u16` pairs, so only the version-2 shape is in the table.
        9056 => &Plan {
            class: "CResItemSet",
            loader: 0x0072_43f0,
            versions: Some(&[2]),
            older: None,
            ops: &[
                Op::U32,
                Op::U8,
                Op::U16,
                Op::U8,
                Op::U16,
                Op::U8,
                Op::U16,
                Op::U8,
                Op::U32,
                Op::U8,
                Op::U32,
                Op::List(U32_U8),
                Op::Vec4,
            ],
        },
        // The language-only chunks: a key and its two wide strings. No loader is statically bound
        // to these ids; the shape is the one that closes on every record of the chunk. 9042, 9055
        // and 9057 were the three ids the plan lacked (SF2-TEXT O8 answered 2026-12-03).
        9018 | 9035 | 9036 | 9037 | 9039 | 9040 | 9041 | 9042 | 9044 | 9045 | 9046 | 9047
        | 9053 | 9055 | 9057 => &Plan {
            class: "",
            loader: 0,
            versions: None,
            older: None,
            ops: LANGUAGE,
        },
        9043 | 9048 => &Plan {
            class: "",
            loader: 0,
            versions: None,
            older: None,
            ops: LANGUAGE3,
        },
        9051 => &Plan {
            class: "",
            loader: 0,
            versions: None,
            older: None,
            ops: &[Op::U32, Op::U16, Op::WStr],
        },
        9052 => &Plan {
            class: "",
            loader: 0,
            versions: None,
            older: None,
            ops: &[Op::U32, Op::U8, Op::U16, Op::WStr],
        },
        9050 => &Plan {
            class: "",
            loader: 0x0072_2340,
            versions: Some(&[1]),
            older: None,
            ops: TEXT,
        },
        _ => return None,
    })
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

    fn le32(value: u32) -> [u8; 4] {
        value.to_le_bytes()
    }

    #[test]
    fn the_three_field_chunk_decodes_and_keeps_raw_shape() {
        let mut data = Vec::new();
        data.extend_from_slice(&le32(2));
        for (id, slot, count) in [(1u32, 2u8, 3u8), (4, 5, 6)] {
            data.extend_from_slice(&le32(id));
            data.push(slot);
            data.push(count);
        }
        let records = decode(plan(9033).unwrap(), &data).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(
            records[0].fields,
            vec![Value::U32(1), Value::U8(2), Value::U8(3)]
        );
        assert_eq!(records[0].len, 6);
        assert_eq!(records[1].offset, 4 + 6);
    }

    #[test]
    fn a_string_chunk_decodes_both_string_kinds() {
        let mut data = Vec::new();
        data.extend_from_slice(&le32(1));
        data.push(2); // version
        data.extend_from_slice(&le32(0x2a));
        data.push(0);
        data.extend_from_slice(&le32(14));
        data.extend_from_slice(b"Walkspeed Slow");
        data.extend_from_slice(&le32(13));
        data.extend_from_slice(b"WalkspeedSlow");
        let records = decode(plan(9038).unwrap(), &data).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].fields,
            vec![
                Value::U32(0x2a),
                Value::U8(0),
                Value::Str("Walkspeed Slow".to_string()),
                Value::Str("WalkspeedSlow".to_string()),
            ]
        );
    }

    #[test]
    fn a_version_the_loader_rejects_is_refused_with_its_site() {
        let mut data = Vec::new();
        data.extend_from_slice(&le32(1));
        data.push(9);
        let error = decode(plan(9038).unwrap(), &data).unwrap_err();
        assert_eq!(
            error,
            DecodeError::Version {
                record: 0,
                at: 4,
                found: 9,
                expected: &[2]
            }
        );
    }

    #[test]
    fn a_payload_with_bytes_left_over_is_refused() {
        let mut data = Vec::new();
        data.extend_from_slice(&le32(0));
        data.push(0);
        let error = decode(plan(9020).unwrap(), &data).unwrap_err();
        assert!(
            matches!(error, DecodeError::Trailing { left: 1, .. }),
            "{error}"
        );
    }

    #[test]
    fn an_unplanned_id_has_no_plan() {
        assert!(plan(9000).is_none());
        assert!(plan(9999).is_none());
    }

    #[test]
    fn a_language_record_keeps_both_wide_strings_even_when_the_first_is_empty() {
        let mut data = Vec::new();
        data.extend_from_slice(&le32(1));
        data.extend_from_slice(&le32(0x45));
        data.extend_from_slice(&le32(0)); // the empty leading string
        data.extend_from_slice(&le32(9));
        for unit in "Craftsman".encode_utf16() {
            data.extend_from_slice(&unit.to_le_bytes());
        }
        let records = decode(plan(9047).unwrap(), &data).unwrap();
        assert_eq!(
            records[0].fields,
            vec![
                Value::U32(0x45),
                Value::WStr(String::new()),
                Value::WStr("Craftsman".to_string()),
            ]
        );
    }

    #[test]
    fn the_unit_lists_read_their_counts_as_written() {
        // A CResUnitUpgrade tail: version 1 and six fixed fields, three empty strings, then the
        // two u16 lists, then two `0x00728400` lists of `u8, u16` entries.
        let mut body = Vec::new();
        body.push(1);
        body.extend_from_slice(&2u16.to_le_bytes());
        body.extend_from_slice(&3u16.to_le_bytes());
        body.extend_from_slice(&le32(4));
        body.extend_from_slice(&le32(5));
        body.extend_from_slice(&le32(6));
        body.push(7);
        body.push(8);
        for _ in 0..3 {
            body.extend_from_slice(&le32(0));
        }
        body.extend_from_slice(&1u16.to_le_bytes());
        body.extend_from_slice(&9u16.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(&le32(1));
        body.push(10);
        body.extend_from_slice(&11u16.to_le_bytes());
        body.extend_from_slice(&le32(0));
        let mut data = Vec::new();
        data.extend_from_slice(&le32(1));
        data.extend_from_slice(&body);
        let records = decode(plan(9054).unwrap(), &data).unwrap();
        assert_eq!(records[0].len, body.len());
        assert_eq!(
            records[0].fields.last(),
            Some(&Value::List(Vec::new())),
            "the second u8/u16 list is empty"
        );
        assert_eq!(
            records[0].fields.get(records[0].fields.len() - 2),
            Some(&Value::List(vec![vec![Value::U8(10), Value::U16(11)]]))
        );
    }

    #[test]
    fn an_item_set_record_reads_its_two_lists() {
        // 0x007243f0 version 2: ten fixed reads, then a `u32, u8` list (0x007241c0) and a
        // `u32`-only list (0x00663750).
        let mut body = Vec::new();
        body.push(2);
        body.extend_from_slice(&le32(1));
        body.push(2);
        body.extend_from_slice(&3u16.to_le_bytes());
        body.push(4);
        body.extend_from_slice(&5u16.to_le_bytes());
        body.push(6);
        body.extend_from_slice(&7u16.to_le_bytes());
        body.push(8);
        body.extend_from_slice(&le32(9));
        body.push(10);
        body.extend_from_slice(&le32(11));
        body.extend_from_slice(&le32(1));
        body.extend_from_slice(&le32(12));
        body.push(13);
        body.extend_from_slice(&le32(0));
        let mut data = Vec::new();
        data.extend_from_slice(&le32(1));
        data.extend_from_slice(&body);
        let records = decode(plan(9056).unwrap(), &data).unwrap();
        assert_eq!(records[0].len, body.len());
        assert_eq!(
            records[0].fields.get(11),
            Some(&Value::List(vec![vec![Value::U32(12), Value::U8(13)]]))
        );
        assert_eq!(
            records[0].fields.last(),
            Some(&Value::List(Vec::new())),
            "the u32-only list is empty"
        );
    }

    #[test]
    fn a_building_record_reads_its_shared_body_then_a_version_byte() {
        // 0x00726b60 version 6 and the fields every building class shares, then the version byte
        // 0x00728710 reads for itself (CResBuildingNPC).
        let mut body = Vec::new();
        body.push(6);
        body.extend_from_slice(&1u16.to_le_bytes());
        body.push(2);
        body.extend_from_slice(&3u16.to_le_bytes());
        body.extend_from_slice(&4u16.to_le_bytes());
        body.extend_from_slice(&5u16.to_le_bytes());
        body.extend_from_slice(&le32(6));
        body.extend_from_slice(&le32(7));
        body.extend_from_slice(&le32(8));
        body.push(9);
        for _ in 0..4 {
            body.extend_from_slice(&le32(0));
        }
        body.push(1); // the spell manager's own version
        body.extend_from_slice(&le32(0));
        body.extend_from_slice(&le32(0)); // the 0x00720000 list
        body.extend_from_slice(&le32(0)); // the 0x00727b80 list
        let shared = body.len();
        body.push(1);
        let mut data = Vec::new();
        data.extend_from_slice(&le32(1));
        data.extend_from_slice(&body);
        let records = decode(plan(9007).unwrap(), &data).unwrap();
        assert_eq!(records[0].len, body.len());
        match records[0].fields.first() {
            Some(Value::Group(fields)) => assert_eq!(fields.len(), 17),
            other => panic!("9007 record 0 does not open with the building body: {other:?}"),
        }
        assert_eq!(records[0].fields.last(), Some(&Value::U8(1)));

        // The same record with a 2 at the end is refused at the byte that carries it.
        let mut bad = data.clone();
        if let Some(last) = bad.last_mut() {
            *last = 2;
        }
        assert_eq!(
            decode(plan(9007).unwrap(), &bad).unwrap_err(),
            DecodeError::Version {
                record: 0,
                at: 4 + shared,
                found: 2,
                expected: &[1],
            }
        );
    }
}
