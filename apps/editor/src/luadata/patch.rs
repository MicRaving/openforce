// SPDX-License-Identifier: GPL-3.0-or-later
//! Byte-exact text surgery on Lua source: token spans, a table's field span, and a splice.
//!
//! A Lua data file is patched by replacing one region and leaving every other byte as it was
//! (`docs/spec/ASSETS-05-IMPORT.md` §9). That needs the byte offsets of the tokens, which
//! [`sf_lua::lex`] does not report; this scanner runs beside it and reports what a patch needs:
//! names, strings, numbers, braces and commas with their offsets. Comments and whitespace are
//! skipped, unterminated strings and comments are errors.
//!
//! No panic: every index is looked up, and a region that does not fit the file is refused.

/// What a token is, as far as a table patch cares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An identifier (a field name, a constant).
    Name(String),
    /// A quoted string; its bytes are the literal, quotes included.
    Str,
    /// A number literal.
    Num,
    /// An opening `{`, `(` or `[`.
    Open(char),
    /// A closing `}`, `)` or `]`.
    Close(char),
    /// A `,`.
    Comma,
    /// A `=`.
    Assign,
    /// Anything else (`;`, `.`, operators).
    Other,
}

/// One token with its byte span in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    /// The token's own bytes.
    pub fn bytes<'a>(&self, src: &'a [u8]) -> &'a [u8] {
        src.get(self.start..self.end).unwrap_or_default()
    }
}

/// Tokenize a Lua source.
pub fn scan(src: &[u8]) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(&byte) = src.get(at) {
        if byte.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        // A comment: `--` to the end of the line, or to the closing `]]` of a long comment.
        if byte == b'-' && src.get(at + 1) == Some(&b'-') {
            if src.get(at + 2) == Some(&b'[') && src.get(at + 3) == Some(&b'[') {
                at = skip_long(src, at + 4, b']')?;
            } else {
                while src.get(at).is_some_and(|b| *b != b'\n') {
                    at += 1;
                }
            }
            continue;
        }
        // A long string: `[[ ... ]]`.
        if byte == b'[' && src.get(at + 1) == Some(&b'[') {
            let end = skip_long(src, at + 2, b']')?;
            out.push(Token {
                kind: Kind::Str,
                start: at,
                end,
            });
            at = end;
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            let end = skip_quoted(src, at + 1, byte)
                .ok_or_else(|| format!("unterminated string at byte {at}"))?;
            out.push(Token {
                kind: Kind::Str,
                start: at,
                end,
            });
            at = end;
            continue;
        }
        let end = token_word_end(src, at);
        if end == at {
            at += 1;
            continue;
        }
        let word = src.get(at..end).unwrap_or_default();
        let kind = match word {
            b"{" => Kind::Open('{'),
            b"(" => Kind::Open('('),
            b"[" => Kind::Open('['),
            b"}" => Kind::Close('}'),
            b")" => Kind::Close(')'),
            b"]" => Kind::Close(']'),
            b"," => Kind::Comma,
            b"=" => Kind::Assign,
            _ => {
                let text = String::from_utf8_lossy(word).into_owned();
                if word.first().is_some_and(|b| b.is_ascii_digit()) {
                    Kind::Num
                } else if word
                    .first()
                    .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
                {
                    Kind::Name(text)
                } else {
                    Kind::Other
                }
            }
        };
        out.push(Token {
            kind,
            start: at,
            end,
        });
        at = end;
    }
    Ok(out)
}

fn token_word_end(src: &[u8], at: usize) -> usize {
    let Some(&first) = src.get(at) else {
        return at;
    };
    if matches!(first, b'{' | b'(' | b'[' | b'}' | b')' | b']' | b',' | b'=') {
        return at + 1;
    }
    let mut end = at;
    while let Some(&byte) = src.get(end) {
        if byte.is_ascii_whitespace()
            || matches!(
                byte,
                b'{' | b'(' | b'[' | b'}' | b')' | b']' | b',' | b'"' | b'\'' | b'='
            )
        {
            break;
        }
        end += 1;
    }
    end
}

fn skip_quoted(src: &[u8], mut at: usize, quote: u8) -> Option<usize> {
    while let Some(&byte) = src.get(at) {
        if byte == b'\\' {
            at += 2;
            continue;
        }
        if byte == quote {
            return Some(at + 1);
        }
        at += 1;
    }
    None
}

fn skip_long(src: &[u8], mut at: usize, _close: u8) -> Result<usize, String> {
    while let Some(&byte) = src.get(at) {
        if byte == b']' && src.get(at + 1) == Some(&b']') {
            return Ok(at + 2);
        }
        at += 1;
    }
    Err(format!("unterminated long bracket at byte {at}"))
}

/// The index of the token that closes the bracket opened at `open`.
pub fn bracket_end(tokens: &[Token], open: usize) -> Option<usize> {
    let open_char = match tokens.get(open).map(|t| &t.kind) {
        Some(Kind::Open(c)) => *c,
        _ => return None,
    };
    let close_char = match open_char {
        '{' => '}',
        '(' => ')',
        '[' => ']',
        _ => return None,
    };
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            Kind::Open(c) if c == open_char => depth = depth.saturating_add(1),
            Kind::Close(c) if c == close_char => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Replace the bytes `start..end` with `inner`.
pub fn splice(src: &[u8], start: usize, end: usize, inner: &[u8]) -> Result<Vec<u8>, String> {
    let before = src
        .get(..start)
        .ok_or_else(|| "the patch starts past the file's end".to_string())?;
    let after = src
        .get(end..)
        .ok_or_else(|| "the patch ends past the file's end".to_string())?;
    let mut out = Vec::with_capacity(before.len() + inner.len() + after.len());
    out.extend_from_slice(before);
    out.extend_from_slice(inner);
    out.extend_from_slice(after);
    Ok(out)
}

/// Insert `inner` at the token's start, keeping everything else.
pub fn insert_at(src: &[u8], at: usize, inner: &[u8]) -> Result<Vec<u8>, String> {
    splice(src, at, at, inner)
}

/// The text an insertion needs before its code at byte `at`: nothing after `{` or `,`, else
/// `", "`, so an added field is a new entry and never glued to the one before it.
pub fn separator_before(src: &[u8], at: usize) -> &'static str {
    let mut index = at.min(src.len());
    while index > 0 {
        match src.get(index - 1) {
            Some(byte) if byte.is_ascii_whitespace() => index -= 1,
            Some(b'{') | Some(b',') => return "",
            Some(_) => return ", ",
            None => break,
        }
    }
    ""
}

/// Whether the token at `at` stands on a line of its own (only indentation before it).
pub fn on_own_line(src: &[u8], at: usize) -> bool {
    let mut index = at.min(src.len());
    while index > 0 {
        match src.get(index - 1) {
            Some(b' ') | Some(b'\t') => index -= 1,
            Some(b'\n') => return true,
            _ => return false,
        }
    }
    false
}

/// The start of the line `at` stands on.
pub fn line_start(src: &[u8], at: usize) -> usize {
    let mut index = at.min(src.len());
    while index > 0 {
        match src.get(index - 1) {
            Some(b'\n') | None => break,
            Some(_) => index -= 1,
        }
    }
    index
}

/// The indentation (spaces and tabs) of the line `at` stands on.
pub fn line_indent(src: &[u8], at: usize) -> String {
    let start = line_start(src, at);
    let mut out = String::new();
    let mut index = start;
    while let Some(byte) = src.get(index) {
        match byte {
            b' ' | b'\t' => {
                out.push(char::from(*byte));
                index += 1;
            }
            _ => break,
        }
    }
    out
}

/// The file's own line ending: `\r\n` when the file carries it, else `\n`.
pub fn newline_of(src: &[u8]) -> &'static str {
    let mut index = 0usize;
    while let Some(byte) = src.get(index) {
        if *byte == b'\n' {
            return if index > 0 && src.get(index - 1) == Some(&b'\r') {
                "\r\n"
            } else {
                "\n"
            };
        }
        index += 1;
    }
    "\n"
}

/// The top-level table a data chunk returns: the token index of its `{` and of its `}`.
pub fn returned_table(tokens: &[Token]) -> Option<(usize, usize)> {
    let open = tokens
        .iter()
        .position(|token| matches!(&token.kind, Kind::Name(name) if name == "return"))?;
    let brace = tokens
        .iter()
        .enumerate()
        .skip(open + 1)
        .find(|(_, token)| matches!(token.kind, Kind::Open('{')))
        .map(|(index, _)| index)?;
    let close = bracket_end(tokens, brace)?;
    Some((brace, close))
}

/// The value span of `name = <value>` at the table's own level (not inside a nested table).
pub fn field_span(
    tokens: &[Token],
    open: usize,
    close: usize,
    name: &str,
) -> Option<(usize, usize)> {
    let mut index = open.saturating_add(1);
    while index < close {
        let token = tokens.get(index)?;
        let found = matches!(&token.kind, Kind::Name(candidate) if candidate == name)
            && matches!(tokens.get(index + 1)?.kind, Kind::Assign);
        if found {
            let first = index + 2;
            let mut depth = 0usize;
            let mut last = first;
            let mut at = first;
            while at < close {
                let candidate = tokens.get(at)?;
                match candidate.kind {
                    Kind::Open(_) => depth = depth.saturating_add(1),
                    Kind::Close(_) => depth = depth.saturating_sub(1),
                    Kind::Comma if depth == 0 => break,
                    _ => {}
                }
                last = at;
                at += 1;
            }
            let start = tokens.get(first)?.start;
            let end = tokens.get(last)?.end;
            return Some((start, end));
        }
        index += 1;
    }
    None
}

/// The token index of an integer key `[id]` at the table's own level, and of its row's `}`.
pub fn row_span(
    tokens: &[Token],
    src: &[u8],
    open: usize,
    close: usize,
    id: i64,
) -> Option<(usize, usize)> {
    let mut index = open.saturating_add(1);
    while index < close {
        let token = tokens.get(index)?;
        if matches!(token.kind, Kind::Open('[')) {
            let key_end = bracket_end(tokens, index)?;
            let key = tokens.get(index + 1)?;
            let number = std::str::from_utf8(key.bytes(src)).ok()?.trim().to_string();
            if parse_index(&number) == Some(id)
                && matches!(tokens.get(key_end + 1)?.kind, Kind::Assign)
            {
                let brace = key_end + 2;
                if matches!(tokens.get(brace)?.kind, Kind::Open('{')) {
                    let row_end = bracket_end(tokens, brace)?;
                    return Some((brace, row_end));
                }
            }
            index = key_end;
        }
        index += 1;
    }
    None
}

/// An integer key's value from its source text (`"7"`, `"0x10"`).
pub fn parse_index(text: &str) -> Option<i64> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).ok();
    }
    text.parse::<i64>().ok()
}

/// The string a string token holds, escapes decoded, one byte per character (see
/// [`super::value`]).
pub fn string_value(src: &[u8], token: &Token) -> Option<String> {
    let bytes = token.bytes(src);
    let quote = *bytes.first()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let inner = bytes.get(1..bytes.len().saturating_sub(1))?;
    let mut out = Vec::with_capacity(inner.len());
    let mut at = 0usize;
    while let Some(&byte) = inner.get(at) {
        if byte != b'\\' {
            out.push(byte);
            at += 1;
            continue;
        }
        let escaped = *inner.get(at + 1)?;
        at += 2;
        match escaped {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'\n' => {}
            b'0'..=b'9' => {
                let mut value = u32::from(escaped - b'0');
                let mut digits = 1;
                while digits < 3 {
                    match inner.get(at) {
                        Some(d @ b'0'..=b'9') => {
                            value = value * 10 + u32::from(*d - b'0');
                            at += 1;
                            digits += 1;
                        }
                        _ => break,
                    }
                }
                out.push(u8::try_from(value).unwrap_or(0));
            }
            other => out.push(other),
        }
    }
    Some(super::value::bytes_to_text(&out))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    const SAMPLE: &[u8] = b"-- a comment { }\nreturn {\n-- row\n[1] = {name=\"one\", mesh={\"a\", \"b\", }, },\n[3] = {name=\"three\", },\n}\n";

    #[test]
    fn the_scanner_finds_the_returned_table_and_a_rows_extent() {
        let tokens = scan(SAMPLE).unwrap();
        let (open, close) = returned_table(&tokens).unwrap();
        assert!(matches!(tokens[open].kind, Kind::Open('{')));
        assert!(matches!(tokens[close].kind, Kind::Close('}')));
        let (row, row_close) = row_span(&tokens, SAMPLE, open, close, 1).unwrap();
        assert!(row > open && row_close < close);
        assert!(row_span(&tokens, SAMPLE, open, close, 2).is_none());
    }

    #[test]
    fn a_field_span_covers_its_whole_value() {
        let tokens = scan(SAMPLE).unwrap();
        let (open, close) = returned_table(&tokens).unwrap();
        let (row, _) = row_span(&tokens, SAMPLE, open, close, 1).unwrap();
        let row_close = bracket_end(&tokens, row).unwrap();
        let (start, end) = field_span(&tokens, row, row_close, "mesh").unwrap();
        assert_eq!(&SAMPLE[start..end], b"{\"a\", \"b\", }");
        let (start, end) = field_span(&tokens, row, row_close, "name").unwrap();
        assert_eq!(&SAMPLE[start..end], b"\"one\"");
        assert!(field_span(&tokens, row, row_close, "absent").is_none());
    }

    #[test]
    fn a_splice_leaves_every_other_byte_alone() {
        let tokens = scan(SAMPLE).unwrap();
        let (open, close) = returned_table(&tokens).unwrap();
        let (row, _) = row_span(&tokens, SAMPLE, open, close, 3).unwrap();
        let row_close = bracket_end(&tokens, row).unwrap();
        let (start, end) = field_span(&tokens, row, row_close, "name").unwrap();
        let patched = splice(SAMPLE, start, end, b"\"changed\"").unwrap();
        let expected = String::from_utf8_lossy(SAMPLE).replace("\"three\"", "\"changed\"");
        assert_eq!(String::from_utf8(patched).unwrap(), expected);
    }

    #[test]
    fn a_string_token_decodes_its_escapes() {
        let src = b"return {[1] = {name=\"a\\\"b\\\\c\\100\"}}";
        let tokens = scan(src).unwrap();
        let strings: Vec<_> = tokens
            .iter()
            .filter(|t| matches!(t.kind, Kind::Str))
            .collect();
        assert_eq!(strings.len(), 1);
        let value = string_value(src, strings[0]).unwrap();
        // `\100` is decimal 100, the letter `d`.
        assert_eq!(value, "a\"b\\cd");
    }

    #[test]
    fn comments_and_long_strings_are_skipped() {
        let src = b"return {[1] = {a=[[..]] , b='x'}} -- tail";
        assert!(scan(src).is_ok());
        let unterminated = b"return {[1] = {a=\"x}}";
        assert!(scan(unterminated).is_err());
        let long = b"return {[1] = {a=[[x}}";
        assert!(scan(long).is_err());
    }

    #[test]
    fn the_line_ending_is_the_files_own() {
        assert_eq!(newline_of(b"a\r\nb\n"), "\r\n");
        assert_eq!(newline_of(b"a\nb\r\n"), "\n");
        assert_eq!(newline_of(b""), "\n");
        assert_eq!(line_indent(b"\t\tx\n", 2), "\t\t");
    }

    #[test]
    fn a_hex_key_parses() {
        assert_eq!(parse_index("12"), Some(12));
        assert_eq!(parse_index("0x1f"), Some(31));
        assert_eq!(parse_index("-2"), Some(-2));
        assert_eq!(parse_index("x"), None);
    }
}
