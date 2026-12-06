// SPDX-License-Identifier: GPL-3.0-or-later
//! `.spt` — the SpeedTreeRT tree description.
//!
//! A `.spt` is **not** a mesh: the tree's branches, fronds and leaf cards are generated at run time
//! from these parameters (`SF2-PLAN-REVIEW.md` E5: the exe links SpeedTreeRT and carries 26 strings
//! and `.\SpeedTree\` build paths). The plan is an approximate tree first (owner decision,
//! `SF2-PLAN-REVIEW.md` §7.4), so what a consumer needs is the parameter set: the tree's shape
//! (height, trunk radius and taper, the branch generators) and its texture names.
//!
//! # What closes, and what does not
//!
//! The file opens with a **signature chunk** and continues as a stream of `(u32 id, value)` words in
//! a fixed order. Measured over the 509 shipped files:
//!
//! * `id 1000` holds the 12-byte signature `__IdvSpt_02_` in every file.
//! * the **text chunks** are self-delimiting and provably framed: a `u32` length and that many
//!   bytes of text, which is the SpeedTree text language — `BezierSpline <a> <b> <c>` and a brace
//!   block of control points. Their ids are 60xx (`6000`–`6017`) in every file measured, and the
//!   same framing holds for a handful of name chunks (2000, 4003, 13005, 14002, 18005), which are
//!   texture and generator names.
//! * everything **else** in the stream is a scalar whose width this lane could not establish: the
//!   stream does not close under any id → width table that is consistent across the corpus, so the
//!   scalars are preserved as raw bytes and their ids are reported. Their meaning is **open**; the
//!   text and name chunks alone already give the tree's bark and leaf textures and its spine
//!   curves.
//!
//! So [`Spt::read`] always succeeds on a well-formed file and reports `closed` (the whole stream
//! was walked) separately from the parts it could type. Nothing is invented: a file whose stream
//! does not close keeps every byte and says so.
//!
//! # The header block (`SF2-ASSETS-SPT`)
//!
//! The first scalar block is the tree's **dimensions**, and it does close. It sits between the
//! `2000` name chunk and the file's next text chunk, and it is a sequence of `u32 id` + value
//! entries whose value width is **per id** (one entry, `2002`, is a single byte and one, `1016`,
//! carries no value at all). Measured over the 509 shipped files, the block is exactly:
//!
//! | id | width | entry |
//! |---|---|---|
//! | `1014` | 4 | `3`…`5`, unnamed |
//! | `1016` | 0 | a bare id, unnamed |
//! | `2001` | 4 | the tree's **height** in world units (`f32`, 0.013 … 1,100) |
//! | `2002` | 1 | `0` in all 509 files, unnamed |
//! | `2003` | 4 | the tree's **width** (`f32`), `2001/5` on 449 files |
//! | `2004` | 4 | `0.0` in the 60 files that carry it, unnamed |
//! | `2005` | 4 | the generator's **seed** (`u32`, 4 … 997,455, no two files alike) |
//! | `2006` | 4 | a per-species leaf/size factor (`f32`, 0.4 … 60), unnamed |
//! | `2007` | 4 | `0.0`…`15.0`, unnamed |
//!
//! 2001/2003/2005/2006 are the readings `target\sf2-effort\sf2treesR\REPORT.md` §2 records; the
//! names of the others stay open and their bytes are kept. Every entry keeps its **value bytes
//! verbatim**, so [`SptHeader::write`] reproduces the block byte for byte; an id whose width the
//! corpus does not establish stops the typed walk and every later byte lands in
//! [`SptHeader::tail`], raw.

use crate::cursor::Cursor;
use crate::error::{Error, Result};

/// The signature's length and text (`__IdvSpt_02_`).
pub const SPT_SIGNATURE: &str = "__IdvSpt_02_";
/// The id of the signature chunk.
pub const ID_SIGNATURE: u32 = 1000;
/// The id of the trunk/bark picture name (`SF2-ASSETS-SPT`).
pub const ID_BARK: u32 = 2000;
/// The id of the tree's height (`f32`, world units).
pub const ID_HEIGHT: u32 = 2001;
/// The id of the tree's width (`f32`, world units).
pub const ID_WIDTH: u32 = 2003;
/// The id of the generator's random seed (`u32`).
pub const ID_SEED: u32 = 2005;
/// The id of the per-species leaf/size factor (`f32`).
pub const ID_LEAF_FACTOR: u32 = 2006;
/// The id of the leaf picture names.
pub const ID_LEAVES: u32 = 4003;
/// The id of the frond picture names.
pub const ID_FRONDS: u32 = 14002;
/// The id of the self-shadow map name.
pub const ID_SELF_SHADOW: u32 = 18005;

/// The value width, in bytes, of each header id the 509 shipped files establish.
///
/// `2002` is one byte and `1016` carries no value; every other entry is one `f32` or `u32`.
pub const HEADER_WIDTHS: [(u32, usize); 9] = [
    (1014, 4),
    (1016, 0),
    (2001, 4),
    (2002, 1),
    (2003, 4),
    (2004, 4),
    (2005, 4),
    (2006, 4),
    (2007, 4),
];

/// The value width of a header id, or `None` when the corpus does not establish it.
#[must_use]
pub fn header_width(id: u32) -> Option<usize> {
    HEADER_WIDTHS
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, width)| *width)
}

/// Chunk ids whose value is `u32 length` + bytes of text, measured over the corpus.
pub const TEXT_IDS: [u32; 15] = [
    1000, 2000, 4003, 6000, 6001, 6002, 6003, 6004, 6005, 6006, 6007, 6017, 13005, 14002, 18005,
];

/// Whether an id is one of the text chunks.
#[must_use]
pub fn is_text_id(id: u32) -> bool {
    TEXT_IDS.contains(&id)
}

/// One control point of a spline text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplinePoint {
    /// The point's index as the text numbers it.
    pub index: i32,
    /// Four numbers: the position and one more (`[plain]`, the fourth is the running distance in
    /// the samples this lane read).
    pub values: [f32; 4],
}

/// A `BezierSpline` text chunk: one curve of the tree's skeleton.
#[derive(Debug, Clone, PartialEq)]
pub struct Spline {
    /// The three numbers after the name: the samples those files carry are `0 1 <n>` where `n` is
    /// the last point's index; `[plain]`.
    pub header: [f32; 3],
    /// The control points, in text order.
    pub points: Vec<SplinePoint>,
}

/// One text chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct TextChunk {
    /// The chunk id (`6000`–`6017` for splines, `1000` for the signature, others for names).
    pub id: u32,
    /// The text exactly as stored.
    pub text: String,
    /// The parsed spline, when the text is one.
    pub spline: Option<Spline>,
}

/// One entry of the header block: its id and its value bytes exactly as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderField {
    /// The chunk id.
    pub id: u32,
    /// The value bytes (`0`, `1` or `4` for every id [`HEADER_WIDTHS`] establishes).
    pub raw: Vec<u8>,
}

impl HeaderField {
    /// The value as an `f32`, for a four-byte entry.
    #[must_use]
    pub fn as_f32(&self) -> Option<f32> {
        <[u8; 4]>::try_from(self.raw.as_slice())
            .ok()
            .map(f32::from_le_bytes)
    }

    /// The value as a `u32`, for a four-byte entry.
    #[must_use]
    pub fn as_u32(&self) -> Option<u32> {
        <[u8; 4]>::try_from(self.raw.as_slice())
            .ok()
            .map(u32::from_le_bytes)
    }

    /// The value as a `u8`, for a one-byte entry.
    #[must_use]
    pub fn as_u8(&self) -> Option<u8> {
        self.raw.first().copied().filter(|_| self.raw.len() == 1)
    }
}

/// The tree's dimension header: the entries the corpus types, then every later byte raw.
///
/// The block is the run of `id` + value entries between the `2000` name chunk and the file's next
/// text chunk. In the shipped corpus it always parses to its last byte; a file it does not (an
/// unknown id, a truncated value) keeps the remainder in [`SptHeader::tail`] and reports
/// [`SptHeader::closed`] `false`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SptHeader {
    /// The typed entries, in file order.
    pub fields: Vec<HeaderField>,
    /// Everything after the last typed entry, verbatim.
    pub tail: Vec<u8>,
}

impl SptHeader {
    /// Walk the block, typing the ids [`HEADER_WIDTHS`] names and keeping the rest raw.
    ///
    /// Never fails: an unknown id, a value that runs past the block or a block that does not start
    /// with an id ends the typed walk and every byte from there on is `tail`.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Self {
        let mut fields = Vec::new();
        let mut at = 0usize;
        while let Some(word) = bytes.get(at..at + 4) {
            let id = u32::from_le_bytes(<[u8; 4]>::try_from(word).unwrap_or_default());
            let Some(width) = header_width(id) else {
                break;
            };
            let Some(raw) = bytes.get(at + 4..at + 4 + width) else {
                break;
            };
            fields.push(HeaderField {
                id,
                raw: raw.to_vec(),
            });
            at += 4 + width;
        }
        Self {
            fields,
            tail: bytes.get(at..).unwrap_or_default().to_vec(),
        }
    }

    /// The block's bytes: every entry verbatim, then [`SptHeader::tail`].
    #[must_use]
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for field in &self.fields {
            out.extend_from_slice(&field.id.to_le_bytes());
            out.extend_from_slice(&field.raw);
        }
        out.extend_from_slice(&self.tail);
        out
    }

    /// Whether the typed walk reached the block's end.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.tail.is_empty()
    }

    /// The first entry with this id.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&HeaderField> {
        self.fields.iter().find(|field| field.id == id)
    }

    /// The tree's height (`2001`), in world units.
    #[must_use]
    pub fn height(&self) -> Option<f32> {
        self.get(ID_HEIGHT).and_then(HeaderField::as_f32)
    }

    /// The tree's width (`2003`), in world units.
    #[must_use]
    pub fn width(&self) -> Option<f32> {
        self.get(ID_WIDTH).and_then(HeaderField::as_f32)
    }

    /// The generator's seed (`2005`).
    #[must_use]
    pub fn seed(&self) -> Option<u32> {
        self.get(ID_SEED).and_then(HeaderField::as_u32)
    }

    /// The species' leaf/size factor (`2006`).
    #[must_use]
    pub fn leaf_factor(&self) -> Option<f32> {
        self.get(ID_LEAF_FACTOR).and_then(HeaderField::as_f32)
    }

    /// `[height, width]` when both are present and finite.
    #[must_use]
    pub fn size(&self) -> Option<[f32; 2]> {
        let height = self.height()?;
        let width = self.width()?;
        (height.is_finite() && width.is_finite()).then_some([height, width])
    }
}

/// The tree's picture names, grouped by the chunk id that carries them (`SF2-ASSETS-SPT`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SptTextures {
    /// `2000`: the trunk/bark picture (one per file).
    pub bark: Vec<String>,
    /// `4003`: the leaf pictures (`blank.tga` on 55 files: the model has no separate leaf art).
    pub leaves: Vec<String>,
    /// `14002`: the frond pictures.
    pub fronds: Vec<String>,
    /// `18005`: the self-shadow map (75 files).
    pub self_shadow: Vec<String>,
}

impl SptTextures {
    /// Whether any picture name at all is present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bark.is_empty()
            && self.leaves.is_empty()
            && self.fronds.is_empty()
            && self.self_shadow.is_empty()
    }
}

/// A whole `.spt`.
#[derive(Debug, Clone, PartialEq)]
pub struct Spt {
    /// The signature (`__IdvSpt_02_`) when the first chunk is the signature chunk.
    pub signature: Option<String>,
    /// The dimension header, when the file frames it (every shipped file does).
    pub header: Option<SptHeader>,
    /// The header block's byte span in the file (`(start, end)`), when it is framed.
    pub header_span: Option<(usize, usize)>,
    /// The text chunks, in file order.
    pub texts: Vec<TextChunk>,
    /// The ids of the untyped chunks, in file order (with repeats: a parameter can repeat).
    pub ids: Vec<u32>,
    /// Whether the whole stream was walked to its last byte.
    pub closed: bool,
    /// Bytes the walk covered.
    pub walked: usize,
    /// The file's length.
    pub len: usize,
}

impl Spt {
    /// Read a `.spt`.
    ///
    /// Two passes. The first walks the chunk stream as far as it can; the second scans for every
    /// text chunk, validating each one by requiring a plausible chunk id (or the end of the file)
    /// right after its bytes. The second pass is what gives the texture names and the splines even
    /// where the scalar stream stops.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        check_marker(bytes)?;
        let (closed, walked) = walk_stream(bytes);
        let (texts, spans) = scan_texts(bytes);
        let signature = texts
            .iter()
            .find(|chunk| chunk.id == ID_SIGNATURE)
            .map(|chunk| chunk.text.clone());
        let header_span = header_span(&texts, &spans);
        let header = header_span
            .and_then(|(start, end)| bytes.get(start..end))
            .map(SptHeader::parse);
        let ids = scan_ids(bytes, &spans);
        Ok(Self {
            signature,
            header,
            header_span,
            texts,
            ids,
            closed,
            walked,
            len: bytes.len(),
        })
    }

    /// The texture and generator names the text chunks carry (everything that is not a spline).
    #[must_use]
    pub fn names(&self) -> Vec<&str> {
        self.texts
            .iter()
            .filter(|chunk| chunk.spline.is_none())
            .map(|chunk| chunk.text.trim())
            .filter(|text| !text.is_empty())
            .collect()
    }

    /// The spline chunks.
    pub fn splines(&self) -> impl Iterator<Item = &Spline> + '_ {
        self.texts.iter().filter_map(|chunk| chunk.spline.as_ref())
    }

    /// The bark/leaf texture names: names that look like a file name (they end `.tga` or `.dds`).
    #[must_use]
    pub fn textures(&self) -> Vec<&str> {
        self.names()
            .into_iter()
            .filter(|name| {
                let lower = name.to_ascii_lowercase();
                lower.ends_with(".tga") || lower.ends_with(".dds")
            })
            .collect()
    }

    /// The picture names grouped by the chunk id that carries them (`SF2-ASSETS-SPT`).
    #[must_use]
    pub fn textures_by_id(&self) -> SptTextures {
        let mut textures = SptTextures::default();
        for chunk in &self.texts {
            if chunk.spline.is_some() {
                continue;
            }
            let name = chunk.text.trim();
            if name.is_empty() {
                continue;
            }
            match chunk.id {
                ID_BARK => textures.bark.push(name.to_string()),
                ID_LEAVES => textures.leaves.push(name.to_string()),
                ID_FRONDS => textures.fronds.push(name.to_string()),
                ID_SELF_SHADOW => textures.self_shadow.push(name.to_string()),
                _ => {}
            }
        }
        textures
    }

    /// The tree's `[height, width]` from the header (`2001`/`2003`).
    #[must_use]
    pub fn size(&self) -> Option<[f32; 2]> {
        self.header.as_ref()?.size()
    }

    /// The generator's seed (`2005`).
    #[must_use]
    pub fn seed(&self) -> Option<u32> {
        self.header.as_ref()?.seed()
    }
}

/// The header block's byte span: from the end of the `2000` name chunk to the start of the next
/// text chunk, when both are framed.
fn header_span(texts: &[TextChunk], spans: &[(usize, usize)]) -> Option<(usize, usize)> {
    let at = texts.iter().position(|chunk| chunk.id == ID_BARK)?;
    let start = spans.get(at)?.1;
    let end = spans.get(at + 1)?.0;
    (start < end).then_some((start, end))
}

/// The little-endian word at `at`, or `None` when the slice is too short.
fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let raw = bytes.get(at..at.checked_add(4)?)?;
    match raw {
        [a, b, c, d] => Some(u32::from_le_bytes([*a, *b, *c, *d])),
        _ => None,
    }
}

/// `len` bytes at `at`, or `None` when the slice is too short.
fn window(bytes: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    bytes.get(at..at.checked_add(len)?)
}

/// The width of the scalar after an id: the shortest of 1, 2 and 4 bytes that lands on a plausible
/// next token (a known id, or the end of the stream).
fn scalar_width(bytes: &[u8], at: usize) -> Option<usize> {
    for width in [2usize, 4, 1] {
        let next = at.checked_add(width)?;
        if next == bytes.len() {
            return Some(width);
        }
        if let Some(id) = word(bytes, next) {
            if (1000..=20000).contains(&id) {
                return Some(width);
            }
        }
    }
    None
}

/// Walk the chunk stream as far as the scalar widths allow. Returns `(closed, walked)`.
fn walk_stream(bytes: &[u8]) -> (bool, usize) {
    let mut c = Cursor::new(bytes, "spt");
    while c.remaining() > 0 {
        let Ok(id) = c.u32() else {
            return (false, c.position());
        };
        if is_text_id(id) {
            let Ok(len) = c.u32() else {
                return (false, c.position());
            };
            if c.skip(len as usize).is_err() {
                return (false, c.position());
            }
        } else {
            match scalar_width(bytes, c.position()) {
                Some(width) if c.skip(width).is_ok() => {}
                _ => return (false, c.position()),
            }
        }
    }
    (true, c.position())
}

/// Every text chunk whose framing validates: `u32 id` in [`TEXT_IDS`], `u32 length`, that many
/// printable bytes, then a plausible chunk id or the end of the file. Returns the chunks and the
/// byte span each one covers.
fn scan_texts(bytes: &[u8]) -> (Vec<TextChunk>, Vec<(usize, usize)>) {
    let mut out = Vec::new();
    let mut spans = Vec::new();
    let mut at = 0usize;
    while at + 8 <= bytes.len() {
        let Some(id) = word(bytes, at) else { break };
        if is_text_id(id) {
            let Some(len) = word(bytes, at + 4).map(|len| len as usize) else {
                break;
            };
            let start = at + 8;
            let Some(raw) = window(bytes, start, len) else {
                at += 1;
                continue;
            };
            let end = start + len;
            let printable = len > 0
                && raw
                    .iter()
                    .all(|b| (0x20..0x7f).contains(b) || *b == 9 || *b == 10 || *b == 13);
            if printable {
                let follows = end == bytes.len()
                    || word(bytes, end).is_some_and(|next| (1000..=20000).contains(&next));
                if follows {
                    let text: String = raw.iter().map(|b| char::from(*b)).collect();
                    let spline = parse_spline(&text);
                    out.push(TextChunk { id, text, spline });
                    spans.push((at, end));
                    at = end;
                    continue;
                }
            }
        }
        at += 1;
    }
    (out, spans)
}

/// The ids of the scalar chunks: every id word that does not fall inside a text chunk.
fn scan_ids(bytes: &[u8], spans: &[(usize, usize)]) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut at = 0usize;
    while at + 4 <= bytes.len() {
        if let Some((_, end)) = spans.iter().find(|(start, end)| at >= *start && at < *end) {
            at = *end;
            continue;
        }
        if let Some(id) = word(bytes, at) {
            if (1000..=20000).contains(&id) {
                ids.push(id);
            }
        }
        at += 1;
    }
    ids
}

/// Parse a `BezierSpline` text: a name and three numbers, then `{`, a point count and points of
/// four numbers each.
#[must_use]
pub fn parse_spline(text: &str) -> Option<Spline> {
    let mut lines = text.lines();
    let head = lines.next()?.trim();
    let mut words = head.split_whitespace();
    let name = words.next()?;
    if !name.eq_ignore_ascii_case("BezierSpline") {
        return None;
    }
    let mut header = [0.0f32; 3];
    for (slot, word) in header.iter_mut().zip(words) {
        *slot = word.parse().ok()?;
    }
    let mut points = Vec::new();
    let mut count: Option<usize> = None;
    for line in lines {
        let line = line.trim();
        if line == "{" || line.is_empty() {
            continue;
        }
        if line == "}" {
            break;
        }
        let mut numbers = line.split_whitespace();
        let first: i32 = match numbers.next().and_then(|w| w.parse().ok()) {
            Some(value) => value,
            None => continue,
        };
        if count.is_none() && numbers.clone().next().is_none() {
            count = Some(first.max(0) as usize);
            continue;
        }
        let mut values = [0.0f32; 4];
        let mut filled = 0;
        for (slot, word) in values.iter_mut().zip(numbers) {
            *slot = word.parse().ok()?;
            filled += 1;
        }
        if filled == 0 {
            continue;
        }
        points.push(SplinePoint {
            index: first,
            values,
        });
    }
    if points.is_empty() {
        return None;
    }
    Some(Spline { header, points })
}

/// Whether these bytes are a `.spt` (the signature chunk at the start).
#[must_use]
pub fn is_spt(bytes: &[u8]) -> bool {
    bytes
        .get(..4)
        .is_some_and(|head| head == ID_SIGNATURE.to_le_bytes())
        && bytes
            .get(8..8 + SPT_SIGNATURE.len())
            .is_some_and(|text| text == SPT_SIGNATURE.as_bytes())
}

/// The error a `.spt` raises when it is not one at all.
pub fn check_marker(bytes: &[u8]) -> Result<()> {
    if is_spt(bytes) {
        Ok(())
    } else {
        Err(Error::Marker {
            what: "spt",
            at: 0,
            expected: ID_SIGNATURE,
            found: bytes
                .get(..4)
                .and_then(|head| <[u8; 4]>::try_from(head).ok())
                .map(u32::from_le_bytes)
                .unwrap_or(0),
        })
    }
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

    #[test]
    fn a_spline_text_parses() {
        let text = "BezierSpline 0\t1\t35\n{\n\n\t2\n\t0 0 0.890175 0.455619 0.599144\n\t1 0.739832 0.707107 0.707107 0.107006\n\n}\n";
        let spline = parse_spline(text).expect("a spline");
        assert_eq!(spline.header, [0.0, 1.0, 35.0]);
        assert_eq!(spline.points.len(), 2);
        assert_eq!(spline.points[0].index, 0);
        assert_eq!(spline.points[1].values[0], 0.739832);
    }

    #[test]
    fn a_non_spline_text_is_not_mistaken_for_one() {
        assert!(parse_spline("AgarwoodBark.tga").is_none());
    }

    #[test]
    fn the_signature_check_accepts_the_shipped_opening() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&ID_SIGNATURE.to_le_bytes());
        bytes.extend_from_slice(&12u32.to_le_bytes());
        bytes.extend_from_slice(SPT_SIGNATURE.as_bytes());
        assert!(is_spt(&bytes));
        assert_eq!(check_marker(&bytes), Ok(()));
        assert!(check_marker(b"nope").is_err());
    }

    /// A header block in the shipped order with a two-byte `2002`-style entry and a bare `1016`.
    fn block() -> Vec<u8> {
        let mut bytes = Vec::new();
        for (id, value) in [
            (2001u32, 68.5f32.to_le_bytes()),
            (2003, 13.7f32.to_le_bytes()),
            (2005, 551_404u32.to_le_bytes()),
            (2006, 12.0f32.to_le_bytes()),
        ] {
            bytes.extend_from_slice(&id.to_le_bytes());
            bytes.extend_from_slice(&value);
        }
        bytes.extend_from_slice(&2002u32.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&1016u32.to_le_bytes());
        bytes
    }

    #[test]
    fn the_header_types_the_four_named_scalars() {
        let header = SptHeader::parse(&block());
        assert!(header.closed());
        assert_eq!(header.height(), Some(68.5));
        assert_eq!(header.width(), Some(13.7));
        assert_eq!(header.seed(), Some(551_404));
        assert_eq!(header.leaf_factor(), Some(12.0));
        assert_eq!(header.size(), Some([68.5, 13.7]));
        assert_eq!(header.get(2002).and_then(HeaderField::as_u8), Some(0));
        assert_eq!(header.get(1016).map(|field| field.raw.len()), Some(0));
    }

    #[test]
    fn a_header_round_trips_what_it_reads() {
        let bytes = block();
        let header = SptHeader::parse(&bytes);
        assert_eq!(header.write(), bytes);
    }

    #[test]
    fn an_unknown_id_ends_the_typed_walk_and_is_kept_raw() {
        let mut bytes = block();
        let tail = [0xAAu8, 0xBB, 0xCC];
        bytes.extend_from_slice(&9999u32.to_le_bytes());
        bytes.extend_from_slice(&tail);
        let header = SptHeader::parse(&bytes);
        assert!(!header.closed());
        assert!(header.get(9999).is_none());
        let mut expected = 9999u32.to_le_bytes().to_vec();
        expected.extend_from_slice(&tail);
        assert_eq!(header.tail, expected);
        assert_eq!(header.write(), bytes);
        assert_eq!(header.height(), Some(68.5));
    }

    #[test]
    fn a_truncated_header_keeps_its_last_bytes() {
        let bytes = block();
        for cut in 0..bytes.len() {
            let short = &bytes[..cut];
            let header = SptHeader::parse(short);
            assert_eq!(header.write(), short, "cut at {cut}");
        }
    }
}
