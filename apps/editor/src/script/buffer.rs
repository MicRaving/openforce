// SPDX-License-Identifier: GPL-3.0-or-later
//! The script document: text, path, encoding, dirty flag, bounded undo, find and replace, go to
//! line.
//!
//! Pure standard library, so it is testable without a window. The view hands the buffer the new
//! text after each frame's edits ([`Buffer::set_text`]); a run of single-character typing is one
//! undo step (up to [`COALESCE_LIMIT`] keystrokes), any other change is its own step.
//!
//! A file that is valid UTF-8 is read and written as UTF-8. A file that is not is read as
//! Windows-1252, the encoding the shipped scripts use (2003-era files; about 1,800 of them under
//! the install's `modding\Original Scripts` carry bytes above 0x7F), and written back as
//! Windows-1252, so a file that was opened and saved without an edit keeps its bytes. The
//! Windows-1252 table is written out here ([`CP1252_HIGH`]) rather than taken from a codec crate
//! on purpose: the five bytes the standard leaves undefined (0x81, 0x8D, 0x8F, 0x90, 0x9D) must
//! come back as themselves, and a decoder that maps them to a replacement character could not
//! promise that.

use super::lexer::line_col;
use std::fmt;
use std::fs;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The most undo steps kept.
pub const HISTORY_LIMIT: usize = 200;
/// The most single-character edits merged into one undo step.
pub const COALESCE_LIMIT: usize = 64;

/// How a file's bytes are read into text and written back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Encoding {
    /// Valid UTF-8 in, UTF-8 out. What a new (untitled) buffer writes.
    #[default]
    Utf8,
    /// Windows-1252 in, Windows-1252 out: the game's own encoding.
    Cp1252,
}

impl Encoding {
    /// The name to show a person (`UTF-8`, `Windows-1252`).
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Cp1252 => "Windows-1252",
        }
    }
}

/// Why a file could not be opened or saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BufferError {
    /// `save` on a buffer that has no path yet.
    NoPath,
    /// The text holds a character the file's encoding cannot store; nothing was written.
    NotStorable(char),
    /// The file system refused.
    Io(String),
}

impl fmt::Display for BufferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BufferError::NoPath => write!(f, "the script has no file name yet; use Save As"),
            BufferError::NotStorable(c) => write!(
                f,
                "this file is written as Windows-1252, which has no byte for {c:?} (U+{:04X}); \
                 the file was not written",
                *c as u32
            ),
            BufferError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// The Windows-1252 characters of the bytes 0x80..=0x9F, in order. The five the standard leaves
/// undefined map to the C1 control of the same number, so every byte has exactly one character
/// and every one of those characters has exactly one byte again.
const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', // 0x80 euro sign
    '\u{0081}', // 0x81 undefined
    '\u{201A}', // 0x82 single low-9 quotation mark
    '\u{0192}', // 0x83 f with hook
    '\u{201E}', // 0x84 double low-9 quotation mark
    '\u{2026}', // 0x85 horizontal ellipsis
    '\u{2020}', // 0x86 dagger
    '\u{2021}', // 0x87 double dagger
    '\u{02C6}', // 0x88 modifier letter circumflex accent
    '\u{2030}', // 0x89 per mille sign
    '\u{0160}', // 0x8A capital S with caron
    '\u{2039}', // 0x8B single left-pointing angle quotation mark
    '\u{0152}', // 0x8C capital ligature OE
    '\u{008D}', // 0x8D undefined
    '\u{017D}', // 0x8E capital Z with caron
    '\u{008F}', // 0x8F undefined
    '\u{0090}', // 0x90 undefined
    '\u{2018}', // 0x91 left single quotation mark
    '\u{2019}', // 0x92 right single quotation mark
    '\u{201C}', // 0x93 left double quotation mark
    '\u{201D}', // 0x94 right double quotation mark
    '\u{2022}', // 0x95 bullet
    '\u{2013}', // 0x96 en dash
    '\u{2014}', // 0x97 em dash
    '\u{02DC}', // 0x98 small tilde
    '\u{2122}', // 0x99 trade mark sign
    '\u{0161}', // 0x9A small s with caron
    '\u{203A}', // 0x9B single right-pointing angle quotation mark
    '\u{0153}', // 0x9C small ligature oe
    '\u{009D}', // 0x9D undefined
    '\u{017E}', // 0x9E small z with caron
    '\u{0178}', // 0x9F capital Y with diaeresis
];

/// The character of one Windows-1252 byte.
pub fn cp1252_char(byte: u8) -> char {
    match byte {
        0x80..=0x9F => CP1252_HIGH
            .get(usize::from(byte - 0x80))
            .copied()
            .unwrap_or(byte as char),
        other => other as char,
    }
}

/// The Windows-1252 byte of one character, or `None` when the table has no byte for it.
pub fn cp1252_byte(c: char) -> Option<u8> {
    let code = u32::from(c);
    if code <= 0x7F || (0xA0..=0xFF).contains(&code) {
        return u8::try_from(code).ok();
    }
    CP1252_HIGH
        .iter()
        .position(|&high| high == c)
        .and_then(|at| u8::try_from(at).ok())
        .map(|at| at + 0x80)
}

/// Bytes to text: UTF-8 when they are valid UTF-8, else Windows-1252 (which has a character for
/// every byte, so this never fails).
pub fn decode(bytes: &[u8]) -> (String, Encoding) {
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), Encoding::Utf8),
        Err(_) => (
            bytes.iter().map(|&b| cp1252_char(b)).collect(),
            Encoding::Cp1252,
        ),
    }
}

/// Text to bytes in `encoding`; [`BufferError::NotStorable`] when a character has no byte there.
pub fn encode(text: &str, encoding: Encoding) -> Result<Vec<u8>, BufferError> {
    if encoding == Encoding::Utf8 {
        return Ok(text.as_bytes().to_vec());
    }
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match cp1252_byte(c) {
            Some(byte) => out.push(byte),
            None => return Err(BufferError::NotStorable(c)),
        }
    }
    Ok(out)
}

/// One script document.
#[derive(Debug, Clone)]
pub struct Buffer {
    text: String,
    /// The text as last opened or saved; the dirty flag is "differs from this".
    saved: String,
    path: Option<PathBuf>,
    /// How [`Buffer::save`] writes the text back; set by the bytes the file was read from.
    encoding: Encoding,
    undo: Vec<String>,
    redo: Vec<String>,
    /// How many edits each pushed a new undo entry. A run of typing is one entry, so this is the
    /// count the editor's History hook notes steps by (never the keystrokes).
    commits: u64,
    /// The last committed edit was a single-character typing edit.
    typing_run: bool,
    /// Typing edits merged into the current undo step so far.
    run_len: usize,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new()
    }
}

impl Buffer {
    /// An empty, untitled buffer.
    pub fn new() -> Self {
        Self::from_text(None, String::new())
    }

    /// A buffer holding `text`, clean, with `path` as its file. It writes as UTF-8.
    pub fn from_text(path: Option<PathBuf>, text: String) -> Self {
        Buffer {
            saved: text.clone(),
            text,
            path,
            encoding: Encoding::Utf8,
            undo: Vec::new(),
            redo: Vec::new(),
            commits: 0,
            typing_run: false,
            run_len: 0,
        }
    }

    /// A buffer from a file's bytes: UTF-8 when they are valid UTF-8, else Windows-1252. The
    /// encoding is remembered, so saving writes the bytes back in the same encoding.
    pub fn from_bytes(path: Option<PathBuf>, bytes: Vec<u8>) -> Result<Self, BufferError> {
        let (text, encoding) = decode(&bytes);
        let mut buffer = Self::from_text(path, text);
        buffer.encoding = encoding;
        Ok(buffer)
    }

    /// Open a script file. A file whose last edit waits for Save (a dialog line, a cutscene
    /// patch, an override) opens as it will be.
    pub fn open(path: &Path) -> Result<Self, BufferError> {
        let bytes = crate::staged::read(path)
            .ok_or_else(|| BufferError::Io(format!("{}: cannot be read", path.display())))?;
        Self::from_bytes(Some(path.to_path_buf()), bytes)
    }

    /// How this file's bytes are read and written.
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// The whole text.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The file's name, or `untitled.lua` for a buffer without a path.
    pub fn file_name(&self) -> String {
        self.path.as_deref().and_then(Path::file_name).map_or_else(
            || "untitled.lua".to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    /// True when the text differs from the last open or save.
    pub fn is_dirty(&self) -> bool {
        self.text != self.saved
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// How many edits pushed a new undo entry (a run of typing is one). The editor's History hook
    /// notes exactly one step per entry, so a typed word is one step and never one per key.
    pub fn commits(&self) -> u64 {
        self.commits
    }

    /// Replace the whole text with what the editor widget now shows. Returns whether it changed.
    pub fn set_text(&mut self, new: String) -> bool {
        if new == self.text {
            return false;
        }
        let typing = is_single_char_edit(&self.text, &new);
        self.commit(new, typing)
    }

    /// Replace `range` (byte offsets on character boundaries) with `with`. Returns whether the
    /// text changed.
    pub fn replace_one(&mut self, range: Range<usize>, with: &str) -> bool {
        if range.start > range.end {
            return false;
        }
        let (Some(head), Some(tail)) = (self.text.get(..range.start), self.text.get(range.end..))
        else {
            return false;
        };
        let new = format!("{head}{with}{tail}");
        self.commit(new, false)
    }

    /// Replace every match of `needle` with `with`. Returns the number of matches.
    pub fn replace_all(&mut self, needle: &str, with: &str, case_sensitive: bool) -> usize {
        let found = self.find_all(needle, case_sensitive);
        if found.is_empty() {
            return 0;
        }
        let mut out = String::with_capacity(self.text.len());
        let mut last = 0;
        for r in &found {
            let Some(head) = self.text.get(last..r.start) else {
                return 0;
            };
            out.push_str(head);
            out.push_str(with);
            last = r.end;
        }
        out.push_str(self.text.get(last..).unwrap_or(""));
        self.commit(out, false);
        found.len()
    }

    /// Every non-overlapping match of `needle`, in order. ASCII letters match regardless of case
    /// when `case_sensitive` is false; other characters must match exactly. An empty needle
    /// matches nothing.
    pub fn find_all(&self, needle: &str, case_sensitive: bool) -> Vec<Range<usize>> {
        let hay = self.text.as_bytes();
        let n = needle.as_bytes();
        let mut out = Vec::new();
        if n.is_empty() || n.len() > hay.len() {
            return out;
        }
        let mut i = 0;
        while i + n.len() <= hay.len() {
            let window = hay.get(i..i + n.len()).unwrap_or(&[]);
            let same = if case_sensitive {
                window == n
            } else {
                window.eq_ignore_ascii_case(n)
            };
            if same {
                out.push(i..i + n.len());
                i += n.len();
            } else {
                i += 1;
            }
        }
        out
    }

    /// The first match that starts at or after `from`, wrapping to the first match of the text.
    pub fn find_next(
        &self,
        needle: &str,
        from: usize,
        case_sensitive: bool,
    ) -> Option<Range<usize>> {
        let all = self.find_all(needle, case_sensitive);
        all.iter()
            .find(|r| r.start >= from)
            .or(all.first())
            .cloned()
    }

    /// Lines in the text: one more than the number of newlines.
    pub fn line_count(&self) -> usize {
        self.text.matches('\n').count() + 1
    }

    /// Byte offset where 1-based `line` starts, or `None` if the text has fewer lines.
    pub fn line_offset(&self, line: usize) -> Option<usize> {
        match line {
            0 => None,
            1 => Some(0),
            n => self.text.match_indices('\n').nth(n - 2).map(|(i, _)| i + 1),
        }
    }

    /// The 1-based line and column of a byte offset.
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        line_col(&self.text, offset)
    }

    /// Write to the buffer's path and mark the text clean.
    pub fn save(&mut self) -> Result<(), BufferError> {
        let path = self.path.clone().ok_or(BufferError::NoPath)?;
        self.write_to(&path)
    }

    /// Write to `path`, which becomes the buffer's path.
    pub fn save_as(&mut self, path: PathBuf) -> Result<(), BufferError> {
        self.write_to(&path)?;
        self.path = Some(path);
        Ok(())
    }

    fn write_to(&mut self, path: &Path) -> Result<(), BufferError> {
        let bytes = encode(&self.text, self.encoding)?;
        write_atomic(path, &bytes)?;
        self.saved = self.text.clone();
        Ok(())
    }

    /// Undo one step. Returns whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.text, prev);
        self.redo.push(current);
        self.typing_run = false;
        true
    }

    /// Redo one undone step. Returns whether there was one.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.text, next);
        push_bounded(&mut self.undo, current);
        self.typing_run = false;
        true
    }

    /// Apply `new` as one edit. A typing edit joins the current undo step while the run lasts;
    /// any other edit starts a new step.
    fn commit(&mut self, new: String, typing: bool) -> bool {
        if new == self.text {
            return false;
        }
        if typing && self.typing_run && self.run_len < COALESCE_LIMIT {
            self.run_len += 1;
        } else {
            let before = std::mem::take(&mut self.text);
            push_bounded(&mut self.undo, before);
            self.commits = self.commits.saturating_add(1);
            self.run_len = 0;
        }
        self.typing_run = typing;
        self.text = new;
        self.redo.clear();
        true
    }
}

/// Write `bytes` to `path`: a file of the project's mod folder waits for Save (UX-07,
/// [`crate::staged`]); anything else is written at once through [`write_now`].
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), BufferError> {
    crate::staged::write(path, bytes).map_err(BufferError::Io)
}

/// Write `bytes` to `path` atomically: they go to a temporary file beside it, which is then renamed
/// over `path`. A failed write leaves the old file whole and no temporary file behind.
pub fn write_now(path: &Path, bytes: &[u8]) -> Result<(), BufferError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().map_or_else(
        || "script".to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    if let Err(e) = write_then_rename(&tmp, path, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(BufferError::Io(e.to_string()));
    }
    Ok(())
}

/// Write `bytes` to `tmp`, flush them to disk, and rename `tmp` over `path`.
fn write_then_rename(tmp: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = fs::File::create(tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, path)
}

fn push_bounded(history: &mut Vec<String>, text: String) {
    history.push(text);
    if history.len() > HISTORY_LIMIT {
        history.remove(0);
    }
}

/// True when `new` is `old` with one character added or removed (or nothing changed).
fn is_single_char_edit(old: &str, new: &str) -> bool {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let max_suffix = a.len().min(b.len()) - prefix;
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_suffix)
        .take_while(|(x, y)| x == y)
        .count();
    let removed = a.len() - prefix - suffix;
    let added = b.len() - prefix - suffix;
    (removed == 0 || added == 0) && removed + added <= 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_follows_the_saved_text() {
        let mut b = Buffer::from_text(None, "x".to_string());
        assert!(!b.is_dirty());
        b.set_text("xy".to_string());
        assert!(b.is_dirty());
        b.undo();
        assert!(!b.is_dirty());
    }

    #[test]
    fn set_text_returns_whether_it_changed() {
        let mut b = Buffer::new();
        assert!(!b.set_text(String::new()));
        assert!(b.set_text("a".to_string()));
        assert!(!b.set_text("a".to_string()));
    }

    #[test]
    fn typing_is_one_undo_step_and_redo_restores_it() {
        let mut b = Buffer::new();
        b.set_text("a".to_string());
        b.set_text("ab".to_string());
        b.set_text("abc".to_string());
        assert_eq!(b.text(), "abc");
        assert!(b.undo());
        assert_eq!(b.text(), "");
        assert!(!b.can_undo());
        assert!(b.redo());
        assert_eq!(b.text(), "abc");
        assert!(!b.can_redo());
    }

    #[test]
    fn a_paste_starts_its_own_undo_step() {
        let mut b = Buffer::new();
        b.set_text("a".to_string());
        b.set_text("abcdefgh".to_string()); // not a single character: a step of its own
        b.set_text("abcdefghi".to_string()); // typing again, a new run
        assert!(b.undo());
        assert_eq!(b.text(), "abcdefgh");
        assert!(b.undo());
        assert_eq!(b.text(), "a");
        assert!(b.undo());
        assert_eq!(b.text(), "");
    }

    #[test]
    fn commits_count_one_per_undo_entry_and_undo_changes_none() {
        // The editor's History hook notes one step per entry: a typed word is one entry, a paste
        // another, and taking a step back is not a new commit.
        let mut b = Buffer::new();
        assert_eq!(b.commits(), 0);
        b.set_text("a".to_string());
        b.set_text("ab".to_string());
        b.set_text("abc".to_string());
        assert_eq!(b.commits(), 1, "a typing run is one entry");
        b.set_text("abcdefgh".to_string());
        assert_eq!(b.commits(), 2, "the paste is a new entry");
        assert!(b.undo());
        assert_eq!(b.commits(), 2, "an undo creates no entry");
        assert!(b.redo());
        assert_eq!(b.commits(), 2, "a redo creates no entry");
        b.set_text("abcdefgh!".to_string());
        assert_eq!(b.commits(), 3, "typing after a redo is a new entry");
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut b = Buffer::new();
        b.set_text("one".to_string());
        b.set_text("onetwo".to_string());
        b.undo();
        assert!(b.can_redo());
        b.set_text("three".to_string());
        assert!(!b.can_redo());
    }

    #[test]
    fn history_is_bounded() {
        let mut b = Buffer::new();
        for i in 0..(HISTORY_LIMIT + 50) {
            // Alternate between two texts that differ by more than one character.
            let s = if i % 2 == 0 { "aaaaaaa" } else { "b" };
            b.set_text(s.to_string());
        }
        let mut steps = 0;
        while b.undo() {
            steps += 1;
        }
        assert_eq!(steps, HISTORY_LIMIT);
    }

    #[test]
    fn undo_back_to_saved_text_is_clean() {
        let mut b = Buffer::from_text(None, "base".to_string());
        b.set_text("base!".to_string());
        b.set_text("base!!!!!!".to_string());
        b.undo();
        b.undo();
        assert!(!b.is_dirty());
    }

    #[test]
    fn find_all_is_non_overlapping_and_case_aware() {
        let b = Buffer::from_text(None, "aaaa".to_string());
        assert_eq!(b.find_all("aa", true), vec![0..2, 2..4]);
        let c = Buffer::from_text(None, "Foo foo FOO".to_string());
        assert_eq!(c.find_all("foo", false).len(), 3);
        assert_eq!(c.find_all("foo", true), vec![4..7]);
        assert!(c.find_all("", true).is_empty());
        assert!(c
            .find_all("a much longer needle than the text", true)
            .is_empty());
    }

    #[test]
    fn find_next_wraps_around() {
        let b = Buffer::from_text(None, "x.. x.. x".to_string());
        assert_eq!(b.find_next("x", 0, true), Some(0..1));
        assert_eq!(b.find_next("x", 1, true), Some(4..5));
        assert_eq!(b.find_next("x", 7, true), Some(8..9));
        // Past the last match, search wraps to the first.
        assert_eq!(b.find_next("x", 9, true), Some(0..1));
        assert_eq!(b.find_next("zz", 0, true), None);
    }

    #[test]
    fn replace_all_counts_and_is_one_undo_step() {
        let mut b = Buffer::from_text(None, "a1 a2 a3".to_string());
        assert_eq!(b.replace_all("a", "bb", true), 3);
        assert_eq!(b.text(), "bb1 bb2 bb3");
        assert!(b.undo());
        assert_eq!(b.text(), "a1 a2 a3");
        assert_eq!(b.replace_all("zz", "y", true), 0);
    }

    #[test]
    fn replace_one_swaps_a_range() {
        let mut b = Buffer::from_text(None, "hello world".to_string());
        assert!(b.replace_one(6..11, "there"));
        assert_eq!(b.text(), "hello there");
        assert!(!b.replace_one(20..25, "x"));
        // A reversed range is refused (built from variables so the literal range lint stays quiet).
        let (start, end) = (5, 2);
        assert!(!b.replace_one(start..end, "x"));
    }

    #[test]
    fn line_offsets_and_counts() {
        let b = Buffer::from_text(None, "a\nb\n\nc".to_string());
        assert_eq!(b.line_count(), 4);
        assert_eq!(b.line_offset(0), None);
        assert_eq!(b.line_offset(1), Some(0));
        assert_eq!(b.line_offset(2), Some(2));
        assert_eq!(b.line_offset(3), Some(4));
        assert_eq!(b.line_offset(4), Some(5));
        assert_eq!(b.line_offset(5), None);
        assert_eq!(b.line_col(5), (4, 1));
    }

    #[test]
    fn single_character_rule() {
        assert!(is_single_char_edit("ab", "abc"));
        assert!(is_single_char_edit("abc", "ab"));
        assert!(is_single_char_edit("ab", "ab"));
        assert!(!is_single_char_edit("ab", "axb_long"));
        assert!(!is_single_char_edit("abc", "xyz"));
        assert!(is_single_char_edit("", "é"));
    }

    #[test]
    fn a_file_that_is_not_utf8_opens_as_windows_1252() {
        // 0xE4 is `ä` in Windows-1252 and not valid UTF-8 on its own.
        let buffer = Buffer::from_bytes(None, vec![b'a', 0xE4, b'b']).unwrap();
        assert_eq!(buffer.text(), "aäb");
        assert_eq!(buffer.encoding(), Encoding::Cp1252);
    }

    #[test]
    fn valid_utf8_stays_utf8() {
        let bytes = "ä".as_bytes().to_vec();
        let buffer = Buffer::from_bytes(None, bytes).unwrap();
        assert_eq!(buffer.encoding(), Encoding::Utf8);
        assert_eq!(buffer.text(), "ä");
    }

    #[test]
    fn windows_1252_has_a_character_for_every_byte_and_back() {
        // Every byte has exactly one character, including the five the standard leaves undefined.
        let mut seen: Vec<char> = (0..=0xFFu8).map(cp1252_char).collect();
        let before = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(
            seen.len(),
            before,
            "the table is not one character per byte"
        );
        for byte in 0..=0xFFu8 {
            let c = cp1252_char(byte);
            assert_eq!(
                cp1252_byte(c),
                Some(byte),
                "0x{byte:02X} -> {c:?} does not go back"
            );
        }
        // The characters the standard defines, spot-checked.
        assert_eq!(cp1252_char(0x80), '\u{20AC}'); // euro
        assert_eq!(cp1252_char(0x85), '\u{2026}'); // ellipsis
        assert_eq!(cp1252_char(0x92), '\u{2019}'); // right single quote
        assert_eq!(cp1252_char(0x9F), '\u{0178}'); // Y with diaeresis
        assert_eq!(cp1252_char(0xA0), '\u{00A0}'); // no-break space (Latin-1 part)
        assert_eq!(cp1252_char(0xE4), 'ä');
        for undefined in [0x81, 0x8D, 0x8F, 0x90, 0x9D] {
            let c = cp1252_char(undefined);
            assert_eq!(u32::from(c), u32::from(undefined), "the C1 control itself");
        }
        assert_eq!(cp1252_byte('€'), Some(0x80));
        assert_eq!(cp1252_byte('ä'), Some(0xE4));
        assert_eq!(cp1252_byte('\u{4E00}'), None);
    }

    #[test]
    fn a_file_of_all_256_bytes_round_trips_through_text() {
        let bytes: Vec<u8> = (0..=0xFFu8).collect();
        let (text, encoding) = decode(&bytes);
        assert_eq!(encoding, Encoding::Cp1252);
        assert_eq!(text.chars().count(), 256);
        assert_eq!(encode(&text, encoding), Ok(bytes.clone()));
        let mut buffer = Buffer::from_bytes(None, bytes.clone()).unwrap();
        buffer.set_text(text);
        // Nothing changed, so a save would write nothing new; the bytes still come back the same.
        assert!(!buffer.is_dirty());
        assert_eq!(encode(buffer.text(), buffer.encoding()), Ok(bytes));
    }

    #[test]
    fn a_character_windows_1252_cannot_store_stops_the_save_and_says_which() {
        let err = encode("a\u{4E00}", Encoding::Cp1252).unwrap_err();
        assert_eq!(err, BufferError::NotStorable('\u{4E00}'));
        assert!(err.to_string().contains("U+4E00"), "{err}");
        assert!(
            err.to_string().contains("did not write") || err.to_string().contains("not written")
        );
        // UTF-8 stores it.
        assert_eq!(
            encode("a\u{4E00}", Encoding::Utf8),
            Ok("a\u{4E00}".as_bytes().to_vec())
        );
    }

    #[test]
    fn a_windows_1252_file_saved_without_an_edit_keeps_its_bytes() {
        let dir = std::env::temp_dir().join(format!("oc-script-cp1252-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.lua");
        // German umlauts, a tab and the euro sign: the bytes of the shipped scripts' era.
        let bytes: Vec<u8> = b"-- Gr\xFC\xDFe\r\n\text = \"\x80\"\r\n".to_vec();
        fs::write(&file, &bytes).unwrap();
        let mut buffer = Buffer::open(&file).unwrap();
        assert_eq!(buffer.encoding(), Encoding::Cp1252);
        assert!(buffer.text().contains("Grüße"));
        assert!(buffer.text().contains('\t'));
        assert!(!buffer.is_dirty());
        buffer.save().unwrap();
        assert_eq!(fs::read(&file).unwrap(), bytes);
        // An edit that stays inside the table saves as Windows-1252 again.
        buffer.set_text(buffer.text().replace("Grüße", "Grüße!"));
        buffer.save().unwrap();
        assert_eq!(
            fs::read(&file).unwrap(),
            b"-- Gr\xFC\xDFe!\r\n\text = \"\x80\"\r\n".to_vec()
        );
        // An edit outside the table is refused and leaves the file as it was.
        let before = fs::read(&file).unwrap();
        buffer.set_text("— \u{4E00}".to_string());
        let err = buffer.save().unwrap_err();
        assert_eq!(err, BufferError::NotStorable('\u{4E00}'));
        assert_eq!(fs::read(&file).unwrap(), before);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Every shipped script under the install's `modding\Original Scripts` opens (as UTF-8 or as
    /// Windows-1252), and the bytes a save would write are the bytes it was read from. Every five
    /// hundredth one is also written through the file system, so the write path itself is covered.
    /// Skips when `SPELLFORCE_INSTALL` does not point at an install.
    #[test]
    fn every_shipped_script_opens_and_saves_byte_for_byte() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let root = install.join("modding").join("Original Scripts");
        if !root.is_dir() {
            println!("skip: {} is absent", root.display());
            return;
        }
        let dir = std::env::temp_dir().join(format!("oc-script-corpus-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut found: Vec<PathBuf> = Vec::new();
        let mut stack: Vec<(PathBuf, usize)> = vec![(root, 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth < 4 {
                        stack.push((path, depth + 1));
                    }
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) == Some("lua") {
                    found.push(path);
                }
            }
        }
        found.sort();
        let mut utf8 = 0usize;
        let mut cp1252 = 0usize;
        let mut written = 0usize;
        for (n, path) in found.iter().enumerate() {
            let original = fs::read(path).unwrap();
            let mut buffer = Buffer::open(path).unwrap();
            match buffer.encoding() {
                Encoding::Utf8 => utf8 += 1,
                Encoding::Cp1252 => cp1252 += 1,
            }
            assert!(!buffer.is_dirty(), "{} opens dirty", path.display());
            assert_eq!(
                encode(buffer.text(), buffer.encoding()),
                Ok(original.clone()),
                "{} does not save back the bytes it was read from",
                path.display()
            );
            if n % 500 == 0 {
                let copy = dir.join(format!("{n}.lua"));
                buffer.save_as(copy.clone()).unwrap();
                assert_eq!(fs::read(&copy).unwrap(), original);
                written += 1;
            }
        }
        println!(
            "{} shipped scripts: {utf8} UTF-8, {cp1252} Windows-1252, all save back byte for \
             byte ({written} written through the file system)",
            found.len()
        );
        assert_eq!(found.len(), utf8 + cp1252);
        assert!(found.len() > 1000, "only {} scripts found", found.len());
        assert!(cp1252 > 1000, "only {cp1252} Windows-1252 scripts found");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_without_a_path_says_so() {
        let mut b = Buffer::new();
        assert_eq!(b.save(), Err(BufferError::NoPath));
        assert_eq!(b.file_name(), "untitled.lua");
    }

    #[test]
    fn atomic_write_replaces_the_file_and_leaves_no_temporary() {
        let dir = std::env::temp_dir().join(format!("oc-script-atomic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.lua");
        fs::write(&file, "old").unwrap();
        write_atomic(&file, b"new text").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "new text");
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.lua".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_a_buffer_writes_its_text_and_marks_it_clean() {
        let dir = std::env::temp_dir().join(format!("oc-script-save-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("b.lua");
        let mut b = Buffer::from_text(Some(file.clone()), "x = 1".to_string());
        b.set_text("x = 2".to_string());
        assert!(b.is_dirty());
        b.save().unwrap();
        assert!(!b.is_dirty());
        assert_eq!(fs::read_to_string(&file).unwrap(), "x = 2");
        let _ = fs::remove_dir_all(&dir);
    }
}
