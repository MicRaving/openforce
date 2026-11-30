// SPDX-License-Identifier: GPL-3.0-or-later
//! A player's hero for the lobby (brief phase P6, MP-01-19): the hero each joined player
//! brings, sent to the host and relayed to every peer before the start, so every peer builds
//! the same avatar on that player's seat. The blob is a short **hero card** (the creation
//! screen's choice: name, sex, head, school, specialisation, the seven attributes, the level,
//! and the predefined template's stem when the hero is one) followed by the **character
//! save** the hero was imported from, byte for byte, when there is one - the original's own
//! file, which the app reads with its importer on the far side.
//!
//! The blob rides in `Hero` chunks of at most [`MAX_HERO_CHUNK`] bytes, at most
//! [`MAX_HERO_CHUNKS`] of them; every length is bounded before an allocation, and a chunk
//! that does not fit its blob is refused (no panics on input, `AGENTS.md`).

use std::collections::BTreeMap;

use crate::proto::{DecodeError, KIND_HERO, MAX_HERO_CHUNK, MAX_HERO_CHUNKS};

/// The card's magic (`OFHC`) and layout version.
pub const CARD_MAGIC: [u8; 4] = *b"OFHC";
pub const CARD_VERSION: u8 = 1;
/// The most bytes a whole blob may have (the chunk bounds' product: 1 MiB).
pub const MAX_BLOB: usize = MAX_HERO_CHUNK * MAX_HERO_CHUNKS;
/// The most bytes of a hero's name or a template stem.
pub const MAX_CARD_TEXT: usize = 64;

/// A player's hero as the lobby carries it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroCard {
    pub name: String,
    pub female: bool,
    /// A head id of chunk 2049.
    pub head: u16,
    /// The school (the app's `Archetype` as its index).
    pub archetype: u8,
    pub spec: u8,
    /// The base attributes, in the app's `Stat` order.
    pub stats: [u16; 7],
    pub level: u8,
    /// The predefined template's stem (`pdm_03`), empty for a created or imported hero.
    pub template: String,
    /// The character save the hero was imported from (empty for none).
    pub save: Vec<u8>,
}

fn bad(what: &'static str) -> DecodeError {
    DecodeError::BadField {
        kind: KIND_HERO,
        what,
    }
}

fn put_text(out: &mut Vec<u8>, text: &str) -> Result<(), DecodeError> {
    let len = u8::try_from(text.len())
        .ok()
        .filter(|_| text.len() <= MAX_CARD_TEXT)
        .ok_or(bad("card text length"))?;
    out.push(len);
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(len).ok_or(DecodeError::TooShort)?;
        let out = self.bytes.get(self.pos..end).ok_or(DecodeError::TooShort)?;
        self.pos = end;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        self.take(1)?.first().copied().ok_or(DecodeError::TooShort)
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes(
            b.try_into().map_err(|_| DecodeError::TooShort)?,
        ))
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes(
            b.try_into().map_err(|_| DecodeError::TooShort)?,
        ))
    }

    fn text(&mut self) -> Result<String, DecodeError> {
        let len = usize::from(self.u8()?);
        if len > MAX_CARD_TEXT {
            return Err(bad("card text length"));
        }
        String::from_utf8(self.take(len)?.to_vec())
            .map_err(|_| DecodeError::Text { kind: KIND_HERO })
    }
}

impl HeroCard {
    /// The blob: the card, then the character save. Over [`MAX_BLOB`] is an error.
    pub fn encode(&self) -> Result<Vec<u8>, DecodeError> {
        let mut out = Vec::with_capacity(64 + self.save.len());
        out.extend_from_slice(&CARD_MAGIC);
        out.push(CARD_VERSION);
        put_text(&mut out, &self.name)?;
        out.push(u8::from(self.female));
        out.extend_from_slice(&self.head.to_le_bytes());
        out.push(self.archetype);
        out.push(self.spec);
        for stat in self.stats {
            out.extend_from_slice(&stat.to_le_bytes());
        }
        out.push(self.level);
        put_text(&mut out, &self.template)?;
        let len = u32::try_from(self.save.len()).map_err(|_| bad("save length"))?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&self.save);
        if out.len() > MAX_BLOB {
            return Err(bad("hero blob size"));
        }
        Ok(out)
    }

    /// Read a blob back; a wrong magic, version or any length past the bytes is refused.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() > MAX_BLOB {
            return Err(bad("hero blob size"));
        }
        let mut cur = Cursor { bytes, pos: 0 };
        if cur.take(4)? != CARD_MAGIC {
            return Err(bad("card magic"));
        }
        if cur.u8()? != CARD_VERSION {
            return Err(bad("card version"));
        }
        let name = cur.text()?;
        let female = match cur.u8()? {
            0 => false,
            1 => true,
            _ => return Err(bad("card sex")),
        };
        let head = cur.u16()?;
        let archetype = cur.u8()?;
        let spec = cur.u8()?;
        let mut stats = [0u16; 7];
        for slot in stats.iter_mut() {
            *slot = cur.u16()?;
        }
        let level = cur.u8()?;
        let template = cur.text()?;
        let len = usize::try_from(cur.u32()?).map_err(|_| bad("save length"))?;
        if len > MAX_BLOB {
            return Err(bad("save length"));
        }
        let save = cur.take(len)?.to_vec();
        if cur.pos != bytes.len() {
            return Err(bad("trailing bytes"));
        }
        Ok(HeroCard {
            name,
            female,
            head,
            archetype,
            spec,
            stats,
            level,
            template,
            save,
        })
    }
}

/// Split a blob into `(index, total, data)` chunks (an empty blob is one empty chunk).
/// `None` when the blob is over [`MAX_BLOB`].
pub fn chunks(blob: &[u8]) -> Option<Vec<(u16, u16, Vec<u8>)>> {
    if blob.len() > MAX_BLOB {
        return None;
    }
    let parts: Vec<&[u8]> = if blob.is_empty() {
        vec![&[][..]]
    } else {
        blob.chunks(MAX_HERO_CHUNK).collect()
    };
    let total = u16::try_from(parts.len()).ok()?;
    Some(
        parts
            .into_iter()
            .enumerate()
            .filter_map(|(i, part)| Some((u16::try_from(i).ok()?, total, part.to_vec())))
            .collect(),
    )
}

/// One blob being reassembled from its chunks (any order, duplicates harmless).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Assembly {
    total: u16,
    parts: BTreeMap<u16, Vec<u8>>,
}

impl Assembly {
    /// Take one chunk; the whole blob once the last missing chunk arrived. A chunk whose
    /// total disagrees with the first one restarts the blob (the sender began a new one).
    pub fn offer(&mut self, index: u16, total: u16, data: &[u8]) -> Option<Vec<u8>> {
        if total == 0 || index >= total || usize::from(total) > MAX_HERO_CHUNKS {
            return None;
        }
        if data.len() > MAX_HERO_CHUNK {
            return None;
        }
        if self.total != total {
            self.total = total;
            self.parts.clear();
        }
        self.parts.insert(index, data.to_vec());
        if self.parts.len() == usize::from(total) {
            let blob: Vec<u8> = self.parts.values().flatten().copied().collect();
            self.parts.clear();
            self.total = 0;
            return Some(blob);
        }
        None
    }
}

/// CRC-32 (IEEE) of a blob: what the lobby's player list shows for each hero, so every peer
/// can see it holds the same bytes.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
