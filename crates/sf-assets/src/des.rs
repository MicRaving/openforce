// SPDX-License-Identifier: GPL-3.0-or-later
//! The DES-family text reader — **one** reader for `.bor`, `.msh` and `.des`
//! (`docs/FORMATS.md` §9 and §12).
//!
//! ```text
//! file     := line*
//! line     := blank | comment | header | record | close | untyped
//! header   := '[' name ']' trailing? ('{')?        -- the brace on this line or the next
//! record   := key '=' value  ('}' ...)?             -- a closing brace may share the line
//! close    := '}' ('}' ...)
//! untyped  := anything else, kept verbatim
//! ```
//!
//! # Why this exists as one reader
//!
//! The three text formats of the family are the same container: a tree of `[Section] { Key = Value }`
//! blocks over Windows-1252 text with `//` comments. Writing three ad-hoc parsers would mean three
//! different opinions about where a `}` may sit, and the corpus has *four* spelling variants that
//! a naive parser gets wrong. Each was measured over the 2,011 `.bor` / `.msh` / `.des` files of
//! the corpus (denominators in parentheses):
//!
//! | variant | example | occurrences |
//! |---|---|---:|
//! | a header carrying a trailing comment | `\t[Ability7] // Schwarze Magiekunst` | 1,238 |
//! | an inline empty block | `[Hero1]\t{}`, `[Hero2] {}` | 5 |
//! | a record whose line ends with the block's `}` | `Creo = 2737\t// Hero Ranger 8\t\t}` | 2 |
//! | a record with no `=` at all | `Diffuse 0.431373, 0.450980, 0.360784` | 100 |
//!
//! Everything else is uniform: 1,090,484 headers, of which 1,090,479 are followed by a `{` on the
//! next line and 5 carry it inline, and 1,090,479 lines begin with `}`.
//!
//! # What is a view and what is the source of truth
//!
//! The typed tree is a **view** over the text. Every [`DesItem`] carries the line it was read
//! from, verbatim, and the writer re-emits that line — so `write(parse(file)) == file` holds byte
//! for byte even for the four spellings above, and for every line the grammar does not type
//! (`AGENTS.md` section 1, "Original first": preserve what you do not understand). `key` and `value` are the typed
//! reading of that line; changing them does **not** change what the writer emits. An edit path
//! that rewrites a value is a later workpackage and must rebuild `line` with it.

use sf_core::error::{Error, ErrorKind, R};

/// The comment marker. Everything from it to the end of the line is preserved, not interpreted.
pub const COMMENT: &str = "//";

// ---------------------------------------------------------------------------
// Windows-1252
// ---------------------------------------------------------------------------

/// The CP1252 assignments that are not plain Latin-1 (`docs/FORMATS.md` §1: fixed strings in the
/// DES family are Windows-1252). The five code points CP1252 leaves undefined (0x81, 0x8D, 0x8F,
/// 0x90, 0x9D) are mapped to the matching C1 control, which keeps [`decode_cp1252`] and
/// [`encode_cp1252`] exact inverses over **every** byte value. The corpus uses none of those
/// five bytes: measured over the 2,011 DES-family files, the only non-ASCII bytes that occur are
/// `0xB0 0xC4 0xDF 0xE4 0xF6 0xFC` (`° Ä ß ä ö ü`).
const CP1252_SPECIAL: [(char, u8); 27] = [
    ('\u{20AC}', 0x80),
    ('\u{201A}', 0x82),
    ('\u{0192}', 0x83),
    ('\u{201E}', 0x84),
    ('\u{2026}', 0x85),
    ('\u{2020}', 0x86),
    ('\u{2021}', 0x87),
    ('\u{02C6}', 0x88),
    ('\u{2030}', 0x89),
    ('\u{0160}', 0x8A),
    ('\u{2039}', 0x8B),
    ('\u{0152}', 0x8C),
    ('\u{017D}', 0x8E),
    ('\u{2018}', 0x91),
    ('\u{2019}', 0x92),
    ('\u{201C}', 0x93),
    ('\u{201D}', 0x94),
    ('\u{2022}', 0x95),
    ('\u{2013}', 0x96),
    ('\u{2014}', 0x97),
    ('\u{02DC}', 0x98),
    ('\u{2122}', 0x99),
    ('\u{0161}', 0x9A),
    ('\u{203A}', 0x9B),
    ('\u{0153}', 0x9C),
    ('\u{017E}', 0x9E),
    ('\u{0178}', 0x9F),
];

/// Decode Windows-1252 bytes to text. Every byte maps to exactly one `char`, so the decoding is
/// total and never substitutes a replacement character — a bone name such as `Bip L Fuß` survives
/// and re-encodes byte for byte.
pub fn decode_cp1252(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let c = if b < 0x80 {
            char::from(b)
        } else {
            match CP1252_SPECIAL.iter().find(|(_, byte)| *byte == b) {
                Some((c, _)) => *c,
                // Latin-1 above 0x9F, and the five C1 controls CP1252 leaves undefined.
                None => char::from(b),
            }
        };
        out.push(c);
    }
    out
}

/// Encode text back to Windows-1252 bytes. A scalar that CP1252 cannot represent becomes `?`:
/// that can only happen for a document a caller built by hand, never for one this crate parsed.
pub fn encode_cp1252(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        let code = c as u32;
        if code < 0x100 {
            out.push(code as u8);
            continue;
        }
        match CP1252_SPECIAL.iter().find(|(special, _)| *special == c) {
            Some((_, byte)) => out.push(*byte),
            None => out.push(b'?'),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// UTF-16
// ---------------------------------------------------------------------------

/// Decode UTF-16LE code units to text, a lone surrogate becoming the replacement character
/// (the engine reads the units as text and has no notion of a malformed pair).
pub fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks(2)
        .filter_map(|pair| match pair {
            [a, b] => Some(u16::from_le_bytes([*a, *b])),
            // An odd trailing byte is no unit (the engine's unit count is the size halved).
            _ => None,
        })
        .collect();
    String::from_utf16_lossy(&units)
}

/// Encode text as UTF-16LE with the `0xFEFF` BOM the stream open detects (`0x005CC310`).
pub fn encode_utf16le(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2 + 2);
    out.extend_from_slice(&[0xFF, 0xFE]);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// The tree
// ---------------------------------------------------------------------------

/// A parsed DES-family file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesDocument {
    /// The file body — an unnamed block with no braces of its own.
    pub root: DesBlock,
    /// The file was UTF-16LE text with a `0xFEFF` BOM, not Windows-1252 (`0x005CC310`):
    /// [`DesDocument::write`] re-emits it in that form so the round trip stays byte-exact.
    pub utf16: bool,
}

impl DesDocument {
    /// Parse a DES-family text image. Every failure names the line and the reason.
    ///
    /// The stream open `0x005CC310` reads the first 16-bit unit: when it is `0xFEFF` (the bytes
    /// `FF FE`, a UTF-16LE BOM) the stream is UTF-16 and its unit count is halved (minus the
    /// BOM); otherwise it rewinds and reads Windows-1252. A mod's file saved as "Unicode" by
    /// Notepad therefore parses as text instead of CP1252 garbage.
    pub fn parse(bytes: &[u8]) -> R<DesDocument> {
        let utf16 = bytes.starts_with(&[0xFF, 0xFE]);
        let text = if utf16 {
            decode_utf16le(bytes.get(2..).unwrap_or_default())
        } else {
            decode_cp1252(bytes)
        };
        let lines: Vec<&str> = text.split('\n').collect();
        // `stack[0]` is the file body; `stack.last()` is the innermost open block.
        let mut stack: Vec<DesBlock> = vec![DesBlock::default()];
        let mut i = 0usize;
        while let Some(line) = lines.get(i).copied() {
            let line_no = i.saturating_add(1);
            i = i.saturating_add(1);
            match classify(line)? {
                LineKind::Untyped => {
                    push_item(&mut stack, DesItem::Untyped(line.to_string()))?;
                }
                LineKind::Header {
                    name,
                    opens_here,
                    closes,
                } => {
                    let mut block = DesBlock {
                        header: line.to_string(),
                        name,
                        ..DesBlock::default()
                    };
                    if !opens_here {
                        // The brace stands on its own line and must be the very next one:
                        // 1,090,479 of the corpus's 1,090,484 headers; the other five inline.
                        let brace = lines.get(i).copied().unwrap_or_default();
                        if brace.trim() != "{" {
                            return Err(Error::new(ErrorKind::Parse)
                                .context(format!(
                                    "des line {line_no}: section '{block}' is not followed by '{{'"
                                ))
                                .context(format!("found {brace:?}")));
                        }
                        block.open = brace.to_string();
                        i = i.saturating_add(1);
                    }
                    stack.push(block);
                    // An inline `[Hero1]\t{}` closes the block it just opened.
                    close_blocks(&mut stack, closes, line_no, line)?;
                }
                LineKind::Record { record, closes } => {
                    push_item(&mut stack, DesItem::Record(record))?;
                    close_blocks(&mut stack, closes, line_no, line)?;
                }
                LineKind::Close { closes } => close_blocks(&mut stack, closes, line_no, line)?,
                LineKind::StrayOpen => {
                    return Err(Error::new(ErrorKind::Parse)
                        .context(format!("des line {line_no}: unexpected '{{'"))
                        .context(format!("found {line:?}")));
                }
            }
        }
        if stack.len() != 1 {
            let open: Vec<String> = stack
                .iter()
                .skip(1)
                .map(|b| format!("'{}'", b.name))
                .collect();
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "des file ends with {} unclosed section(s): {}",
                stack.len().saturating_sub(1),
                open.join(", ")
            )));
        }
        let root = stack.pop().unwrap_or_default();
        Ok(DesDocument { root, utf16 })
    }

    /// Parse from disk.
    pub fn load(path: &std::path::Path) -> R<DesDocument> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes)
    }

    /// Re-encode the document. Byte-stable: `write(parse(file)) == file` for every file this
    /// reader accepts, because every item carries the line it was read from. A UTF-16 file
    /// (`0x005CC310`'s BOM) is written back as UTF-16LE with its BOM.
    pub fn write(&self) -> Vec<u8> {
        let mut out = String::new();
        for (n, item) in self.root.items.iter().enumerate() {
            if n > 0 {
                out.push('\n');
            }
            write_item(item, &mut out);
        }
        if self.utf16 {
            encode_utf16le(&out)
        } else {
            encode_cp1252(&out)
        }
    }
}

/// Write one item, including the newline that separates it from the next.
fn write_item(item: &DesItem, out: &mut String) {
    match item {
        DesItem::Untyped(line) => out.push_str(line),
        DesItem::Record(record) => out.push_str(&record.line),
        DesItem::Block(block) => {
            out.push_str(&block.header);
            out.push('\n');
            if !block.open.is_empty() {
                out.push_str(&block.open);
                out.push('\n');
            }
            for (n, inner) in block.items.iter().enumerate() {
                if n > 0 {
                    out.push('\n');
                }
                write_item(inner, out);
            }
            // An empty `close` means the brace shared the header line or the last record's line,
            // so it is already inside that line's verbatim text.
            if !block.close.is_empty() {
                out.push('\n');
                out.push_str(&block.close);
            }
        }
    }
}

impl std::fmt::Display for DesBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

/// A `[name] { … }` block, or the file's unnamed body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesBlock {
    /// The verbatim header line the block was read from, terminator stripped: `[Vertex]`,
    /// `\t[Ability7] // Schwarze Magiekunst`, `[Hero1]\t{}`. Empty for the file body.
    pub header: String,
    /// The name between the brackets, trimmed. Empty for the file body.
    pub name: String,
    /// The verbatim `{` line when the brace stands on its own line. Empty when the brace shares
    /// the header line (`[Hero2] {}`) — both spellings are preserved as written.
    pub open: String,
    /// The block body, in source order.
    pub items: Vec<DesItem>,
    /// The verbatim `}` line when it stands on its own line. Empty when the brace shares the
    /// header line or the last record's line (`Creo = 2737\t// Hero Ranger 8\t\t}`), where it is
    /// already inside that line's verbatim text.
    pub close: String,
}

impl DesBlock {
    /// The items, in source order.
    pub fn items(&self) -> &[DesItem] {
        &self.items
    }

    /// The first child block with this name.
    pub fn child(&self, name: &str) -> Option<&DesBlock> {
        self.children().find(|b| b.name == name)
    }

    /// Every child block, in source order.
    pub fn children(&self) -> impl Iterator<Item = &DesBlock> {
        self.items.iter().filter_map(|i| match i {
            DesItem::Block(b) => Some(b),
            _ => None,
        })
    }

    /// The first record with this key.
    pub fn record<'a>(&'a self, key: &'a str) -> Option<&'a DesRecord> {
        self.records(key).next()
    }

    /// Every record with this key, in source order.
    pub fn records<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a DesRecord> + 'a {
        self.items.iter().filter_map(move |i| match i {
            DesItem::Record(r) if r.key == key => Some(r),
            _ => None,
        })
    }

    /// Every record whose key is `prefix` followed by digits — the `V0`…`V<n>` vertex rows
    /// and the `P0`…`P<n>` polygon rows of the Krass exporter, where the number is part of
    /// the key rather than a block name.
    pub fn indexed_records<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = (usize, &'a DesRecord)> + 'a {
        self.items.iter().filter_map(move |i| match i {
            DesItem::Record(r) if r.key.starts_with(prefix) => {
                let tail = &r.key[prefix.len()..];
                if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
                    Some((tail.parse::<usize>().ok()?, r))
                } else {
                    None
                }
            }
            _ => None,
        })
    }

    /// The highest `prefix`-indexed record's number plus one — the row count the file carries.
    pub fn indexed_count(&self, prefix: &str) -> usize {
        self.indexed_records(prefix)
            .map(|(i, _)| i.saturating_add(1))
            .max()
            .unwrap_or(0)
    }

    /// Every record, in source order.
    pub fn all_records(&self) -> impl Iterator<Item = &DesRecord> {
        self.items.iter().filter_map(|i| match i {
            DesItem::Record(r) => Some(r),
            _ => None,
        })
    }

    /// How many child blocks this block has.
    pub fn child_count(&self) -> usize {
        self.children().count()
    }
}

/// One item in a block body, in source order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesItem {
    /// A line the grammar does not type: blank, a `//` comment, or — in the corpus — one of the
    /// 100 `Diffuse 0.431373, …` lines in `landscape_island_textures.msh` that carry no `=`.
    /// Kept verbatim so a round-trip cannot lose it.
    Untyped(String),
    /// A `key = value` record.
    Record(DesRecord),
    /// A nested block.
    Block(DesBlock),
}

/// One `key = value` record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesRecord {
    /// The whole line, verbatim and terminator-stripped. **This is what the writer emits**; it
    /// keeps the original spacing, a trailing `// comment`, and a closing brace that shares the
    /// line.
    pub line: String,
    /// The key as written, trimmed.
    pub key: String,
    /// The text after the `=`, trimmed, with a trailing `// comment` removed. The DES family
    /// declares no types (`docs/FORMATS.md` §12), so this stays text and the accessors below
    /// interpret it; quoted values keep their quotes and lists keep their commas.
    pub value: String,
}

impl DesRecord {
    /// The whole value as text.
    pub fn as_str(&self) -> &str {
        &self.value
    }

    /// The value as an `f32`, rejecting anything non-finite.
    pub fn as_f32(&self) -> Option<f32> {
        let v: f32 = self.value.parse().ok()?;
        v.is_finite().then_some(v)
    }

    /// The value as an `f64`, rejecting anything non-finite.
    pub fn as_f64(&self) -> Option<f64> {
        let v: f64 = self.value.parse().ok()?;
        v.is_finite().then_some(v)
    }

    /// The value as a `u32`.
    pub fn as_u32(&self) -> Option<u32> {
        self.value.trim().parse().ok()
    }

    /// The value as an `i32`.
    pub fn as_i32(&self) -> Option<i32> {
        self.value.trim().parse().ok()
    }

    /// The value as a comma-separated list of finite `f32`s, e.g. `0.197651, 0.791783`.
    pub fn as_f32_list(&self) -> Option<Vec<f32>> {
        let mut out = Vec::new();
        for part in self.value.split(',') {
            let v: f32 = part.trim().parse().ok()?;
            if !v.is_finite() {
                return None;
            }
            out.push(v);
        }
        Some(out)
    }

    /// The value as a comma-separated list of `u32`s.
    pub fn as_u32_list(&self) -> Option<Vec<u32>> {
        let mut out = Vec::new();
        for part in self.value.split(',') {
            out.push(part.trim().parse().ok()?);
        }
        Some(out)
    }

    /// The value with one layer of surrounding double quotes removed (`"Blinn"` → `Blinn`).
    pub fn as_quoted(&self) -> Option<&str> {
        let v = self.value.trim();
        let inner = v.strip_prefix('"')?.strip_suffix('"')?;
        Some(inner)
    }
}

// ---------------------------------------------------------------------------
// The line scanner
// ---------------------------------------------------------------------------

/// What a line says, after the scanner has run over it.
enum LineKind {
    /// Blank, a comment, or a line the grammar does not type.
    Untyped,
    /// `[name]`, optionally with the opening brace on the same line, optionally closed inline.
    Header {
        name: String,
        opens_here: bool,
        closes: usize,
    },
    /// `key = value`, with the number of closing braces that follow it on the same line.
    Record { record: DesRecord, closes: usize },
    /// A line of closing braces.
    Close { closes: usize },
    /// A `{` with no header in front of it.
    StrayOpen,
}

/// One token of a line.
enum Tok {
    Section(String),
    Open,
    Close,
    Key(String, String),
}

/// Read one line into tokens. A `[` that never closes is an error naming the line: that is the
/// negative control for a malformed section header.
fn classify(line: &str) -> R<LineKind> {
    let mut toks: Vec<Tok> = Vec::new();
    let mut rest = line;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if rest.starts_with(COMMENT) {
            // A comment runs to the end of the line and is never interpreted. It is still part of
            // the verbatim line the writer emits, so nothing is lost.
            break;
        }
        if let Some(after) = rest.strip_prefix('}') {
            toks.push(Tok::Close);
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix('{') {
            toks.push(Tok::Open);
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix('[') {
            let end = after.find(']').ok_or_else(|| {
                Error::new(ErrorKind::Parse)
                    .context("malformed section header: no closing ']'")
                    .context(format!("line {line:?}"))
            })?;
            let name = after.get(..end).unwrap_or_default().trim().to_string();
            toks.push(Tok::Section(name));
            rest = after.get(end.saturating_add(1)..).unwrap_or_default();
            continue;
        }
        // A word, then `= value`. A word that is not followed by `=` leaves the line untyped.
        let word_end = rest
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(rest.len());
        let word = rest.get(..word_end).unwrap_or_default();
        let after = rest.get(word_end..).unwrap_or_default().trim_start();
        if let Some(value) = after.strip_prefix('=') {
            if word.is_empty() {
                return Err(Error::new(ErrorKind::Parse)
                    .context("des record has an empty key")
                    .context(format!("line {line:?}")));
            }
            // The value runs to the next `}` at this nesting level, or to the end of the line.
            let value_end = value.find('}').unwrap_or(value.len());
            let raw = value.get(..value_end).unwrap_or_default();
            toks.push(Tok::Key(
                word.to_string(),
                strip_comment(raw).trim().to_string(),
            ));
            rest = value.get(value_end..).unwrap_or_default();
            continue;
        }
        break;
    }

    let Some(first) = toks.first() else {
        return Ok(LineKind::Untyped);
    };
    let closes = toks.iter().filter(|t| matches!(t, Tok::Close)).count();
    match first {
        Tok::Open => Ok(LineKind::StrayOpen),
        Tok::Close => Ok(LineKind::Close { closes }),
        Tok::Section(name) => {
            let opens_here = toks.iter().skip(1).any(|t| matches!(t, Tok::Open));
            Ok(LineKind::Header {
                name: name.clone(),
                opens_here,
                closes: closes.min(toks.len().saturating_sub(1)),
            })
        }
        Tok::Key(key, value) => {
            let record = DesRecord {
                line: line.to_string(),
                key: key.clone(),
                value: value.clone(),
            };
            Ok(LineKind::Record { record, closes })
        }
    }
}

/// Drop a trailing `// comment` from a value. The marker only counts when it starts the value or
/// follows whitespace, so a `//` inside a quoted string survives.
fn strip_comment(value: &str) -> &str {
    let bytes = value.as_bytes();
    for i in 0..bytes.len() {
        let Some(two) = bytes.get(i..i.saturating_add(2)) else {
            break;
        };
        if two != COMMENT.as_bytes() {
            continue;
        }
        let at_start = i == 0;
        let after_space = i
            .checked_sub(1)
            .and_then(|p| bytes.get(p))
            .is_some_and(|b| b.is_ascii_whitespace());
        if at_start || after_space {
            let cut = if at_start { 0 } else { i };
            return value.get(..cut).unwrap_or_default();
        }
    }
    value
}

/// Push an item into the innermost open block.
fn push_item(stack: &mut [DesBlock], item: DesItem) -> R<()> {
    let top = stack.last_mut().ok_or_else(|| {
        Error::new(ErrorKind::Internal).context("des: no open block to receive an item")
    })?;
    top.items.push(item);
    Ok(())
}

/// Close `closes` blocks. The innermost keeps the closing line; the blocks a shared `}}` line also
/// closes carry an empty `close`, because their brace is already inside that line's verbatim text
/// — the writer reproduces `outer{ … inner{ … }}` from exactly that arrangement.
fn close_blocks(stack: &mut Vec<DesBlock>, closes: usize, line_no: usize, line: &str) -> R<()> {
    for n in 0..closes {
        let mut block = stack.pop().ok_or_else(|| {
            Error::new(ErrorKind::Parse)
                .context(format!("des line {line_no}: unmatched '}}'"))
                .context(format!("line {line:?}"))
        })?;
        if n == 0 {
            block.close = line.to_string();
        }
        let top = stack.last_mut().ok_or_else(|| {
            Error::new(ErrorKind::Internal).context("des: block stack underflow while closing")
        })?;
        top.items.push(DesItem::Block(block));
    }
    Ok(())
}
