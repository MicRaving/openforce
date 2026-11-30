// SPDX-License-Identifier: GPL-3.0-or-later
//! Lua tokenizer for the script editor's highlighting and its checks.
//!
//! The tokens cover the input without gaps: each starts where the previous one ends, the first
//! starts at 0 and the last ends at the input's length, so a highlighter can colour every byte and
//! concatenating the token texts gives the input back. It never panics on any input: every byte
//! read goes through [`at`] or a `get`, and an unterminated string, long bracket or comment ends at
//! its line's end or at the input's end.
//!
//! The syntax is the common part of Lua 4.0 (the shipped scripts) and 5.x (mods): the 5.x keyword
//! set, `--` comments, `"`/`'` strings with backslash escapes, `[==[ ]==]` long brackets, and both
//! number forms (decimal with an exponent, hexadecimal with a binary exponent).

/// What a token is, for colouring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Whitespace,
    Name,
    Keyword,
    Number,
    String,
    Comment,
    Operator,
    Punct,
    /// A byte the lexer does not classify (a stray control byte or one non-ASCII character).
    Unknown,
}

/// One token: its kind and its byte range in the source (`end` is exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    /// The token's text, or `""` if the range does not fit the source.
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        src.get(self.start..self.end).unwrap_or("")
    }
}

const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local",
    "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

/// The byte at `i`, or 0 past the end. No rule below matches 0 as a delimiter, so reading past
/// the end ends a token rather than panicking.
fn at(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}

/// Split `src` into tokens covering all of it.
pub fn tokenize(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let (kind, end) = scan(b, i);
        // Every rule advances; the guard keeps the loop finite even if a rule ever did not.
        let end = end.max(i + 1).min(b.len());
        out.push(Token {
            kind,
            start: i,
            end,
        });
        i = end;
    }
    out
}

/// Classify the token that starts at `i` (which is below the input's length) and return its end.
fn scan(b: &[u8], i: usize) -> (TokenKind, usize) {
    let c = at(b, i);
    match c {
        b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => (
            TokenKind::Whitespace,
            run_while(b, i, |c| {
                matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c)
            }),
        ),
        b'-' if at(b, i + 1) == b'-' => (TokenKind::Comment, comment_end(b, i)),
        b'"' | b'\'' => (TokenKind::String, quoted_end(b, i)),
        b'[' => match long_open(b, i) {
            Some(level) => (TokenKind::String, long_end(b, i, level)),
            None => (TokenKind::Punct, i + 1),
        },
        b'0'..=b'9' => (TokenKind::Number, number_end(b, i)),
        b'.' if at(b, i + 1).is_ascii_digit() => (TokenKind::Number, number_end(b, i)),
        b'.' => {
            if at(b, i + 1) == b'.' {
                let end = if at(b, i + 2) == b'.' { i + 3 } else { i + 2 };
                (TokenKind::Operator, end)
            } else {
                (TokenKind::Punct, i + 1)
            }
        }
        c if c.is_ascii_alphabetic() || c == b'_' => {
            let end = run_while(b, i, |c| c.is_ascii_alphanumeric() || c == b'_');
            let word = b.get(i..end).unwrap_or(&[]);
            let kind = if KEYWORDS.iter().any(|k| k.as_bytes() == word) {
                TokenKind::Keyword
            } else {
                TokenKind::Name
            };
            (kind, end)
        }
        b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'#' | b'&' | b'|' | b'<' | b'>' | b'='
        | b'~' => {
            let next = at(b, i + 1);
            let two = matches!(
                (c, next),
                (b'/', b'/')
                    | (b'=', b'=')
                    | (b'~', b'=')
                    | (b'<', b'=')
                    | (b'>', b'=')
                    | (b'<', b'<')
                    | (b'>', b'>')
            );
            (TokenKind::Operator, if two { i + 2 } else { i + 1 })
        }
        b':' => {
            if at(b, i + 1) == b':' {
                (TokenKind::Operator, i + 2)
            } else {
                (TokenKind::Punct, i + 1)
            }
        }
        b'(' | b')' | b']' | b'{' | b'}' | b';' | b',' => (TokenKind::Punct, i + 1),
        c if c >= 0x80 => {
            // One whole UTF-8 character: the lead byte and its continuation bytes.
            let mut end = i + 1;
            while at(b, end) & 0xC0 == 0x80 {
                end += 1;
            }
            (TokenKind::Unknown, end)
        }
        _ => (TokenKind::Unknown, i + 1),
    }
}

/// The first index at or after `i` whose byte fails `pred` (or the input's length).
fn run_while(b: &[u8], mut i: usize, pred: impl Fn(u8) -> bool) -> usize {
    while i < b.len() && pred(at(b, i)) {
        i += 1;
    }
    i
}

/// End of a number that starts at `start`. Accepts digits, letters (hex digits, `p`/`e`), `_`,
/// single dots, and a sign right after the exponent letter. `..` ends the number, so `1..2`
/// reads as `1`, `..`, `2`.
fn number_end(b: &[u8], start: usize) -> usize {
    let hex = at(b, start) == b'0' && matches!(at(b, start + 1), b'x' | b'X');
    let mut i = if hex { start + 2 } else { start };
    while i < b.len() {
        let c = at(b, i);
        if c == b'.' && at(b, i + 1) == b'.' {
            break;
        }
        if c.is_ascii_alphanumeric() || c == b'.' || c == b'_' {
            i += 1;
            continue;
        }
        let prev = if i > 0 { at(b, i - 1) } else { 0 };
        let exponent_letter = if hex {
            matches!(prev, b'p' | b'P')
        } else {
            matches!(prev, b'e' | b'E')
        };
        if (c == b'+' || c == b'-') && exponent_letter {
            i += 1;
            continue;
        }
        break;
    }
    i
}

/// End of a quoted string opened at `start`. An escape skips the next byte. A string that meets a
/// newline before its closing quote ends before the newline, so one bad line does not swallow the
/// rest of the file.
fn quoted_end(b: &[u8], start: usize) -> usize {
    let quote = at(b, start);
    let mut i = start + 1;
    while i < b.len() {
        let c = at(b, i);
        if c == b'\\' {
            i += 2;
        } else if c == b'\n' {
            return i;
        } else if c == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    b.len()
}

/// If the `[` at `start` opens a long bracket (`[` then `=`s then `[`), its level (the number of
/// `=`s); otherwise `None`.
fn long_open(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut level = 0;
    while at(b, i) == b'=' {
        level += 1;
        i += 1;
    }
    (at(b, i) == b'[').then_some(level)
}

/// End of a long string or comment whose opening bracket (the `[` at `start`) has `level` `=`s.
/// Runs to the matching `]`+`=`*`level`+`]`, or to the input's end if there is none.
fn long_end(b: &[u8], start: usize, level: usize) -> usize {
    let mut i = start + level + 2;
    while i < b.len() {
        if at(b, i) == b']' {
            let mut j = i + 1;
            let mut eq = 0;
            while at(b, j) == b'=' {
                eq += 1;
                j += 1;
            }
            if eq == level && at(b, j) == b']' {
                return j + 1;
            }
        }
        i += 1;
    }
    b.len()
}

/// End of a comment that starts with `--` at `start`: a long comment if a long bracket follows,
/// otherwise the rest of the line (the newline itself is not part of the comment).
fn comment_end(b: &[u8], start: usize) -> usize {
    if let Some(level) = long_open(b, start + 2) {
        return long_end(b, start + 2, level);
    }
    run_while(b, start + 2, |c| c != b'\n')
}

/// 1-based line and column (counted in characters) of a byte offset. An offset past the end, or
/// inside a character, is moved back to the character's start.
pub fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let mut end = offset.min(src.len());
    while !src.is_char_boundary(end) {
        end -= 1;
    }
    let before = src.get(..end).unwrap_or("");
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |s| s.chars().count()) + 1;
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(TokenKind, &str)> {
        tokenize(src)
            .into_iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .map(|t| (t.kind, t.text(src)))
            .collect()
    }

    fn assert_covers(src: &str) {
        let toks = tokenize(src);
        let mut pos = 0;
        let mut rebuilt = String::new();
        for t in &toks {
            assert_eq!(t.start, pos, "gap or overlap in {src:?}");
            assert!(t.end > t.start, "empty token in {src:?}");
            assert!(src.is_char_boundary(t.start) && src.is_char_boundary(t.end));
            rebuilt.push_str(t.text(src));
            pos = t.end;
        }
        assert_eq!(pos, src.len(), "tokens stop short in {src:?}");
        assert_eq!(rebuilt, src);
    }

    #[test]
    fn keywords_names_and_punctuation() {
        assert_eq!(
            kinds("local x = f(a, b)"),
            vec![
                (TokenKind::Keyword, "local"),
                (TokenKind::Name, "x"),
                (TokenKind::Operator, "="),
                (TokenKind::Name, "f"),
                (TokenKind::Punct, "("),
                (TokenKind::Name, "a"),
                (TokenKind::Punct, ","),
                (TokenKind::Name, "b"),
                (TokenKind::Punct, ")"),
            ]
        );
    }

    #[test]
    fn numbers_decimal_hex_exponent() {
        assert_eq!(kinds("3"), vec![(TokenKind::Number, "3")]);
        assert_eq!(kinds("3.25"), vec![(TokenKind::Number, "3.25")]);
        assert_eq!(kinds("3e-4"), vec![(TokenKind::Number, "3e-4")]);
        assert_eq!(kinds(".5"), vec![(TokenKind::Number, ".5")]);
        assert_eq!(kinds("0x1F"), vec![(TokenKind::Number, "0x1F")]);
        assert_eq!(kinds("0x1p+2"), vec![(TokenKind::Number, "0x1p+2")]);
        // A hex digit e is not an exponent, so the plus is an operator.
        assert_eq!(
            kinds("0x1e+3"),
            vec![
                (TokenKind::Number, "0x1e"),
                (TokenKind::Operator, "+"),
                (TokenKind::Number, "3")
            ]
        );
        assert_eq!(
            kinds("1..2"),
            vec![
                (TokenKind::Number, "1"),
                (TokenKind::Operator, ".."),
                (TokenKind::Number, "2")
            ]
        );
    }

    #[test]
    fn strings_with_escapes_and_unterminated() {
        assert_eq!(kinds(r#""a\"b""#), vec![(TokenKind::String, r#""a\"b""#)]);
        assert_eq!(
            kinds("'it''s'"),
            vec![(TokenKind::String, "'it'"), (TokenKind::String, "'s'"),]
        );
        // An unterminated string stops before its newline.
        assert_eq!(
            kinds("\"abc\nx"),
            vec![(TokenKind::String, "\"abc"), (TokenKind::Name, "x")]
        );
        // And at the end of the input.
        assert_eq!(kinds("\"abc"), vec![(TokenKind::String, "\"abc")]);
        // A trailing backslash at the end does not run past the input.
        assert_covers("\"abc\\");
    }

    #[test]
    fn long_strings_and_brackets() {
        let src = "x = [==[ a ]] ]=] ]==]";
        assert_eq!(
            kinds(src),
            vec![
                (TokenKind::Name, "x"),
                (TokenKind::Operator, "="),
                (TokenKind::String, "[==[ a ]] ]=] ]==]"),
            ]
        );
        // Unterminated long string runs to the end.
        assert_eq!(kinds("[[ abc\nd"), vec![(TokenKind::String, "[[ abc\nd")]);
        // `[` not followed by `[` is plain punctuation; `t[1]` keeps its brackets apart.
        assert_eq!(
            kinds("t[1]"),
            vec![
                (TokenKind::Name, "t"),
                (TokenKind::Punct, "["),
                (TokenKind::Number, "1"),
                (TokenKind::Punct, "]"),
            ]
        );
        assert_eq!(
            kinds("[=x"),
            vec![
                (TokenKind::Punct, "["),
                (TokenKind::Operator, "="),
                (TokenKind::Name, "x"),
            ]
        );
    }

    #[test]
    fn comments_line_and_long() {
        assert_eq!(
            kinds("-- hi\nx"),
            vec![(TokenKind::Comment, "-- hi"), (TokenKind::Name, "x")]
        );
        assert_eq!(
            kinds("--[[ x\n y ]] z"),
            vec![
                (TokenKind::Comment, "--[[ x\n y ]]"),
                (TokenKind::Name, "z")
            ]
        );
        assert_eq!(
            kinds("--[==[ open"),
            vec![(TokenKind::Comment, "--[==[ open")]
        );
        // `--[` without a second bracket is an ordinary line comment.
        assert_eq!(kinds("--[ x"), vec![(TokenKind::Comment, "--[ x")]);
        // A single `-` is an operator.
        assert_eq!(
            kinds("a-b"),
            vec![
                (TokenKind::Name, "a"),
                (TokenKind::Operator, "-"),
                (TokenKind::Name, "b"),
            ]
        );
    }

    #[test]
    fn operators_multi_and_single() {
        let ops: Vec<&str> = kinds("== ~= <= >= // .. ... :: < > ~ # ^ %")
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        assert_eq!(
            ops,
            vec!["==", "~=", "<=", ">=", "//", "..", "...", "::", "<", ">", "~", "#", "^", "%"]
        );
        assert_eq!(kinds(":"), vec![(TokenKind::Punct, ":")]);
    }

    #[test]
    fn non_ascii_is_one_unknown_character() {
        assert_eq!(kinds("é"), vec![(TokenKind::Unknown, "é")]);
        assert_eq!(kinds("--é"), vec![(TokenKind::Comment, "--é")]);
        assert_covers("a ü b");
    }

    #[test]
    fn coverage_on_awkward_inputs() {
        for src in [
            "",
            "\\",
            "[",
            "[=",
            "[==",
            "--[",
            "--[=",
            "0x",
            "1e+",
            "\"",
            "'",
            "é",
            "\u{0}\u{1}",
            "a\r\nb\tc",
        ] {
            assert_covers(src);
        }
    }

    #[test]
    fn never_panics_on_generated_input() {
        // A deterministic pseudo-random walk over the characters that matter to the lexer.
        let alphabet = [
            "-", "[", "]", "=", "\"", "'", "\\", "\n", "0", "x", "e", "+", ".", "é", " ", "a", "9",
            "p", "\t", "*", ":", "~",
        ];
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..4000 {
            let mut src = String::new();
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let len = (seed >> 33) % 14;
            for _ in 0..len {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let pick = ((seed >> 33) as usize) % alphabet.len();
                src.push_str(alphabet.get(pick).copied().unwrap_or(""));
            }
            assert_covers(&src);
        }
    }

    #[test]
    fn line_col_counts_lines_and_characters() {
        let src = "ab\nécd\nx";
        assert_eq!(line_col(src, 0), (1, 1));
        assert_eq!(line_col(src, 3), (2, 1));
        // Byte 5 is `c`, the second character of line 2 (é is two bytes, one character).
        assert_eq!(line_col(src, 5), (2, 2));
        // Byte 7 is the newline ending line 2 (column 4); byte 8 starts line 3.
        assert_eq!(line_col(src, 7), (2, 4));
        assert_eq!(line_col(src, 8), (3, 1));
        // Past the end clamps; inside a character moves back.
        assert_eq!(line_col(src, 999), (3, 2));
        assert_eq!(line_col("é", 1), (1, 1));
    }
}
