// SPDX-License-Identifier: GPL-3.0-or-later
//! The GD container's `0x0FA2` chunk — **`CDrwUnexplored`**, the fog-of-war overlay.
//!
//! `0x0FA2` is the largest structure in a save: **2,864,773,986 bytes** over the wide retail
//! population (683 map containers). The engine names it: the object's own methods carry the
//! assert file `DrwUnExplored.cpp` (`0x89A7EA`, literal `0xBDB72C`), the reader is `0x89928D`
//! and the writer `0x899CC5`, and the owner is `CDrwGameView + 0x8BC` (allocated `new(0x400494)`
//! at `0x7A6819`). `evidence/wave-am-05-rea-gd.md` has the instruction-level chain.
//!
//! # The payload, exactly
//!
//! ```text
//! +0x00  the header: a 30-byte fixed part, then five count-prefixed lists
//!          +0   u8      object +0x04   (a small per-raster byte)
//!          +1   u32     object +0x08
//!          +5   u32     object +0x0C
//!          +9   u32     object +0x10
//!          +13  u32     object +0x14   (0, 1 or 2 measured; its high byte is 0)
//!          +17  u8      object +0x18   (150, `0x96`, in the measured headers; see plane[3])
//!          +18  u16     object +0x1A
//!          +20  u16     object +0x1C
//!          +22  u32     object +0x20
//!          +26  u32     object +0x00
//!          then 4 x { u32 count, count x u16 }        object +0x3C, +0x48, +0x30, +0x54
//!          then 1 x { u32 count, count x 3 x u16 }    object +0x60
//! +0x00  the body: exactly 4,194,304 bytes = four 1024 x 1024 byte planes, in file order
//! ```
//!
//! The body is written and read **verbatim, plane for plane, in address order** (`push
//! 0x100000` block reads into `this+0x06C`, `+0x10006C`, `+0x20006C`, `+0x30006C`; the writer
//! does the same), so **file plane index == memory plane index** and there is no packing. The
//! grid pitch is a fixed **1024 bytes per row** (`shl eax, 0xa`), independent of the map side:
//! a `w x w` map occupies the top-left `w x w` of a fixed 1024 x 1024 grid.
//!
//! # The planes
//!
//! | plane | accessor | role, from the engine's own read sites |
//! |---|---|---|
//! | `plane[0]` | [`GdUnexplored::level`] | the **level grid**: `0`, `0x40`, `0x80`, `0xC0`, `0xFF`. The painter tests a cell for zero, writes the call's level, and ORs the plane into the fade buffers. |
//! | `plane[1]` | [`GdUnexplored::grey`] | the overlay texel's **grey** level (`0x89A85A`). |
//! | `plane[2]` | [`GdUnexplored::alpha`] | the overlay texel's **alpha** (`0x89A874`). The engine writes grey and alpha **with the same byte** when it fills both (`0x8978BA`), which is why the two planes are identical on 594 of the 683 measured rasters and differ while a fade is in flight. |
//! | `plane[3]` | [`GdUnexplored::fourth`] | **named for its provenance only**: a painted cell receives the header's `u8@+0x18` (`0x897D10`) and the value is clamped down in the `0x40` branch (`0x897DB9`). Its exact role is only partly proven. |
//!
//! **What is interpreted, and what is not.** This view reads the container: every header
//! field, all four planes and all five lists. The *pixels'* meaning for the world is **not**
//! interpreted, the four lists' meaning is `unknown`, and `fourth` carries no invented name.
//! The variable census therefore labels `0x0FA2` **interpreted at the container level**
//! ([`crate::variables::VariableSemantics::Unexplored`]) and says exactly that, rather than
//! claiming the overlay's semantics are known.
//!
//! **The "marker word 38400" is not a marker.** It was bytes 16–17 of the old reading:
//! `u32@+0x14` (0, 1 or 2 measured) has a zero most-significant byte, which supplies the low
//! byte, and `u8@+0x18 == 0x96` supplies the high byte, so a `u16` read at 16 always yields
//! `0x9600` without the format intending a marker. The typed fields keep the two apart
//! (`words[3]` and `byte_18`).
//!
//! # Refused, never guessed
//!
//! A payload shorter than the body, a header outside `30 .. 1 MiB`, a list whose count runs
//! past the header, or a triple list that does not end exactly at the header's last byte is a
//! named error ([`GdUnexplored::decode`]) — never a padded or truncated view. The input is
//! untrusted (`AGENTS.md`, rule "No panics on input"): every count is bounded by the bytes that remain before
//! it can drive an allocation.

use sf_core::error::{Error, ErrorKind, R};

/// The chunk id of the GD container's fog-of-war overlay.
pub const GD_UNEXPLORED_CHUNK_ID: u16 = 0x0FA2;

/// The alias the wave-AL reader used. The chunk is the same one; only the name is newer.
pub const GD_RASTER_CHUNK_ID: u16 = GD_UNEXPLORED_CHUNK_ID;

/// The body's size in bytes: **4 MiB** in every container measured (683 / 683).
pub const GD_UNEXPLORED_BODY_BYTES: usize = 4 * 1024 * 1024;

/// The alias the wave-AL reader used.
pub const GD_RASTER_BODY_BYTES: usize = GD_UNEXPLORED_BODY_BYTES;

/// One plane's side in cells: the engine's fixed world-grid width.
pub const GD_UNEXPLORED_PLANE_SIDE: usize = 1024;

/// One plane's size in bytes.
pub const GD_UNEXPLORED_PLANE_BYTES: usize = GD_UNEXPLORED_PLANE_SIDE * GD_UNEXPLORED_PLANE_SIDE;

/// How many planes the body holds.
pub const GD_UNEXPLORED_PLANE_COUNT: usize = 4;

/// The alias the wave-AL reader used.
pub const GD_RASTER_PLANE_COUNT: usize = GD_UNEXPLORED_PLANE_COUNT;

/// The header's fixed part, before the five count-prefixed lists.
pub const GD_UNEXPLORED_FIXED_BYTES: usize = 30;

/// How many `u16` lists follow the fixed part.
pub const GD_UNEXPLORED_LIST_COUNT: usize = 4;

/// How many words one triple of the fifth list carries.
pub const GD_UNEXPLORED_TRIPLE_WORDS: usize = 3;

/// A ceiling on the header's length. The measured maximum over the wide retail population is
/// **524 bytes**; a megabyte bounds the work and the allocation a crafted payload can ask for.
pub const GD_UNEXPLORED_MAX_HEADER_BYTES: usize = 1 << 20;

/// The header of a `0x0FA2` payload, decoded into its typed fields.
///
/// Every field is named for its **provenance** — the object offset the engine's loader
/// (`0x89928D`) stores it in — not for a meaning this crate has not established. The five
/// lists' contents are carried verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdUnexploredHeader {
    /// Stream `+0`, object `+0x04`: a per-raster `u8` (0 … 58 measured).
    pub byte_04: u8,
    /// Stream `+1/+5/+9/+13`, object `+0x08/+0x0C/+0x10/+0x14`: four `u32`s.
    ///
    /// `words[0]` and `words[1]` are equal on **589 / 683** rasters and differ by a few units
    /// on the rest; `words[3]` (`+0x14`) is **0, 1 or 2** over the wide population and its
    /// most-significant byte is 0, which is why a `u16` read at byte 16 always yields `0x9600`
    /// (the low byte of the marker is that zero, the high byte is `byte_18`). Nothing reads
    /// any of the four as a time or a size, so none is named.
    pub words: [u32; 4],
    /// Stream `+17`, object `+0x18`: `150` (`0x96`) on every measured header. This is the byte
    /// the painter writes into `plane[3]` (`0x897D10`); its role is only partly proven.
    pub byte_18: u8,
    /// Stream `+18`, object `+0x1A`.
    pub half_1a: u16,
    /// Stream `+20`, object `+0x1C`.
    pub half_1c: u16,
    /// Stream `+22`, object `+0x20`: 0 or 1. The engine selects a fade direction on it
    /// (`0x898BDF`, `0x89913F`); that is its use, not a name for the field.
    pub word_20: u32,
    /// Stream `+26`, object `+0x00`: 0 or 1.
    pub word_00: u32,
    /// The four `u16` lists, in stream order. Their engine fields are `+0x3C`, `+0x48`,
    /// `+0x30` and `+0x54`. **Meaning unknown**, carried verbatim.
    pub lists: [Vec<u16>; GD_UNEXPLORED_LIST_COUNT],
    /// The fifth list: `count x 3 x u16`, engine field `+0x60`. **Meaning unknown**.
    pub triples: Vec<[u16; GD_UNEXPLORED_TRIPLE_WORDS]>,
}

impl GdUnexploredHeader {
    /// Parse the fixed part and the five lists, or `None` when the header does not close.
    ///
    /// "Closes" means the five lists end **exactly** at the header's last byte. A list count
    /// is checked against the bytes that remain before it is used, so a corrupt count is a
    /// refusal rather than an allocation.
    pub fn parse(header: &[u8]) -> Option<Self> {
        if header.len() < GD_UNEXPLORED_FIXED_BYTES || header.len() > GD_UNEXPLORED_MAX_HEADER_BYTES
        {
            return None;
        }
        let byte_04 = *header.first()?;
        let words = [
            read_u32(header, 1)?,
            read_u32(header, 5)?,
            read_u32(header, 9)?,
            read_u32(header, 13)?,
        ];
        let byte_18 = *header.get(17)?;
        let half_1a = read_u16(header, 18)?;
        let half_1c = read_u16(header, 20)?;
        let word_20 = read_u32(header, 22)?;
        let word_00 = read_u32(header, 26)?;
        let mut at = GD_UNEXPLORED_FIXED_BYTES;
        let mut lists: [Vec<u16>; GD_UNEXPLORED_LIST_COUNT] =
            [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for list in &mut lists {
            let count = usize::try_from(read_u32(header, at)?).ok()?;
            at = at.checked_add(4)?;
            let bytes = count.checked_mul(2)?;
            if at.checked_add(bytes)? > header.len() {
                return None;
            }
            for index in 0..count {
                list.push(read_u16(header, at + index * 2)?);
            }
            at += bytes;
        }
        let count = usize::try_from(read_u32(header, at)?).ok()?;
        at = at.checked_add(4)?;
        let bytes = count.checked_mul(GD_UNEXPLORED_TRIPLE_WORDS * 2)?;
        if at.checked_add(bytes)? != header.len() {
            return None;
        }
        let mut triples = Vec::with_capacity(count);
        for index in 0..count {
            let base = at + index * GD_UNEXPLORED_TRIPLE_WORDS * 2;
            triples.push([
                read_u16(header, base)?,
                read_u16(header, base + 2)?,
                read_u16(header, base + 4)?,
            ]);
        }
        Some(Self {
            byte_04,
            words,
            byte_18,
            half_1a,
            half_1c,
            word_20,
            word_00,
            lists,
            triples,
        })
    }

    /// Serialise the header back to its 30-byte fixed part and five lists.
    ///
    /// The encoding is the inverse of [`Self::parse`]: a parsed header re-encodes to the bytes
    /// it came from.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(GD_UNEXPLORED_FIXED_BYTES + 20);
        out.push(self.byte_04);
        for word in self.words {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.push(self.byte_18);
        out.extend_from_slice(&self.half_1a.to_le_bytes());
        out.extend_from_slice(&self.half_1c.to_le_bytes());
        out.extend_from_slice(&self.word_20.to_le_bytes());
        out.extend_from_slice(&self.word_00.to_le_bytes());
        for list in &self.lists {
            out.extend_from_slice(&(list.len() as u32).to_le_bytes());
            for value in list {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        out.extend_from_slice(&(self.triples.len() as u32).to_le_bytes());
        for triple in &self.triples {
            for value in triple {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        out
    }

    /// The four `u16` lists, in stream order.
    pub fn lists(&self) -> &[Vec<u16>; GD_UNEXPLORED_LIST_COUNT] {
        &self.lists
    }

    /// The fifth list's triples.
    pub fn triples(&self) -> &[[u16; GD_UNEXPLORED_TRIPLE_WORDS]] {
        &self.triples
    }
}

/// The decoded `0x0FA2` payload: the typed header and the four planes.
///
/// The planes are kept **in file order**, which the engine's reader and writer prove is also
/// memory order. [`GdUnexplored::level`], [`GdUnexplored::grey`], [`GdUnexplored::alpha`] and
/// [`GdUnexplored::fourth`] name the four by their measured roles and provenance; the pitch is
/// [`GdUnexplored::PITCH`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdUnexplored {
    header: GdUnexploredHeader,
    header_bytes: Vec<u8>,
    planes: [Vec<u8>; GD_UNEXPLORED_PLANE_COUNT],
}

impl GdUnexplored {
    /// The fixed row pitch of every plane, in bytes.
    ///
    /// It is the engine's world-grid width and **does not depend on the map's side**: a
    /// `w x w` map lives in the top-left `w x w` of the 1024 x 1024 grid.
    pub const PITCH: usize = GD_UNEXPLORED_PLANE_SIDE;

    /// Decode a `0x0FA2` payload.
    ///
    /// The body must be exactly [`GD_UNEXPLORED_BODY_BYTES`]; the header is the remaining
    /// prefix and must close. Every failure names what was wrong — a payload that does not
    /// close is refused, never padded, truncated or guessed at.
    pub fn decode(payload: &[u8]) -> R<Self> {
        if payload.len() < GD_UNEXPLORED_BODY_BYTES {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "the `0x0FA2` payload is {} bytes, shorter than the \
                 {GD_UNEXPLORED_BODY_BYTES}-byte body",
                payload.len()
            )));
        }
        let header_len = payload.len() - GD_UNEXPLORED_BODY_BYTES;
        if header_len < GD_UNEXPLORED_FIXED_BYTES {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "the `0x0FA2` header is {header_len} bytes; the fixed part alone is \
                 {GD_UNEXPLORED_FIXED_BYTES}"
            )));
        }
        let header_bytes = payload.get(..header_len).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context("the `0x0FA2` header runs past the payload")
        })?;
        let header = GdUnexploredHeader::parse(header_bytes).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context(format!(
                "the `0x0FA2` header of {header_len} bytes does not close on its four u16 \
                 lists and its triple list"
            ))
        })?;
        let body = payload.get(header_len..).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context("the `0x0FA2` body runs past the payload")
        })?;
        let mut planes: [Vec<u8>; GD_UNEXPLORED_PLANE_COUNT] =
            [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for (index, plane) in planes.iter_mut().enumerate() {
            let start = index * GD_UNEXPLORED_PLANE_BYTES;
            let end = start + GD_UNEXPLORED_PLANE_BYTES;
            let bytes = body.get(start..end).ok_or_else(|| {
                Error::new(ErrorKind::Parse)
                    .context(format!("`0x0FA2` body plane {index} runs past the body"))
            })?;
            *plane = bytes.to_vec();
        }
        Ok(Self {
            header,
            header_bytes: header_bytes.to_vec(),
            planes,
        })
    }

    /// Build a view from a typed header and four planes, checking the grid.
    ///
    /// Every plane must be exactly [`Self::PITCH`] x [`Self::PITCH`] bytes. A plane of any
    /// other length is refused by name — the pitch is fixed by the engine, not read from the
    /// payload, so a body that disagrees with it is corruption, not a different layout.
    pub fn from_planes(
        header: GdUnexploredHeader,
        planes: [Vec<u8>; GD_UNEXPLORED_PLANE_COUNT],
    ) -> R<Self> {
        for (index, plane) in planes.iter().enumerate() {
            if plane.len() != GD_UNEXPLORED_PLANE_BYTES {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "`0x0FA2` plane {index} is {} bytes; a {}x{} grid at pitch {} is {}",
                    plane.len(),
                    Self::PITCH,
                    Self::PITCH,
                    Self::PITCH,
                    GD_UNEXPLORED_PLANE_BYTES
                )));
            }
        }
        let header_bytes = header.encode();
        Ok(Self {
            header,
            header_bytes,
            planes,
        })
    }

    /// The typed header.
    pub fn header(&self) -> &GdUnexploredHeader {
        &self.header
    }

    /// The header exactly as stored, for a verbatim re-emission.
    pub fn header_bytes(&self) -> &[u8] {
        &self.header_bytes
    }

    /// The four planes, in file (and memory) order.
    pub fn planes(&self) -> &[Vec<u8>; GD_UNEXPLORED_PLANE_COUNT] {
        &self.planes
    }

    /// One plane by index, or `None` past the fourth.
    pub fn plane(&self, index: usize) -> Option<&[u8]> {
        self.planes.get(index).map(Vec::as_slice)
    }

    /// `plane[0]`: the level grid (`0`, `0x40`, `0x80`, `0xC0`, `0xFF` in the measured data).
    pub fn level(&self) -> &[u8] {
        &self.planes[0]
    }

    /// `plane[1]`: the overlay texel's grey level.
    pub fn grey(&self) -> &[u8] {
        &self.planes[1]
    }

    /// `plane[2]`: the overlay texel's alpha.
    pub fn alpha(&self) -> &[u8] {
        &self.planes[2]
    }

    /// `plane[3]`: **named for its provenance only** — it receives the header's `u8@+0x18`.
    pub fn fourth(&self) -> &[u8] {
        &self.planes[3]
    }

    /// Whether the grey and alpha planes are byte-identical.
    ///
    /// The engine writes both with the same byte when it fills them (`0x8978BA`), so equality
    /// is the normal state and inequality is a fade in flight or a plane-specific write. This
    /// is a measurement of the view, not a claim that the two planes are one field.
    pub fn grey_equals_alpha(&self) -> bool {
        self.planes[1] == self.planes[2]
    }

    /// One cell of one plane, or `None` when the plane or the cell is past the grid.
    pub fn at(&self, plane: usize, x: usize, y: usize) -> Option<u8> {
        if x >= Self::PITCH || y >= Self::PITCH {
            return None;
        }
        let at = y.checked_mul(Self::PITCH)?.checked_add(x)?;
        self.plane(plane)?.get(at).copied()
    }

    /// Re-emit the payload: the stored header followed by the four planes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.header_bytes.len() + GD_UNEXPLORED_BODY_BYTES);
        out.extend_from_slice(&self.header_bytes);
        for plane in &self.planes {
            out.extend_from_slice(plane);
        }
        out
    }

    /// The header's length in bytes.
    pub fn header_len(&self) -> usize {
        self.header_bytes.len()
    }

    /// How many bytes of the four planes are not zero.
    pub fn non_zero_bytes(&self) -> usize {
        self.planes
            .iter()
            .flat_map(|plane| plane.iter())
            .filter(|byte| **byte != 0)
            .count()
    }

    /// How many rows of a plane carry at least one non-zero byte.
    pub fn non_zero_rows(&self, plane: usize) -> usize {
        let Some(bytes) = self.plane(plane) else {
            return 0;
        };
        bytes
            .chunks(Self::PITCH)
            .filter(|row| row.iter().any(|byte| *byte != 0))
            .count()
    }
}

/// The name wave AL gave the wave-AL reader. It decodes the same chunk; the typed view is
/// [`GdUnexplored`].
pub type GdRaster = GdUnexplored;

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let low = *bytes.get(at)?;
    let high = *bytes.get(at.checked_add(1)?)?;
    Some(u16::from_le_bytes([low, high]))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    let mut raw = [0u8; 4];
    raw.copy_from_slice(slice);
    Some(u32::from_le_bytes(raw))
}
