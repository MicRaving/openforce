// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading a platform script's cutscenes, byte-exact (`docs/spec/CUTSCENE-01.md`).
//!
//! A cutscene is `CreateCutScene{ Name, CameraScript, PlayOnlyOnce, BeginConditions,
//! BeginActions, TimedActions }` (CUTSCENE-01-01, `script/GdsCameraHelper.lua`). `TimedActions`
//! is a table keyed by GD steps - the shipped scripts' own comment says "GD Steps (1/10 sec)" -
//! whose entries are action lists; the helper turns every key into one state that waits
//! `(key - previous key) / 10` seconds. The camera is a *program*: a global string of `Camera:`
//! calls (`ScriptReset`, `ScriptAddSpline(since, until, speed, file)`, `ScriptStart`,
//! CUTSCENE-01-06) that a step runs with `ExecuteCameraScript{Script = <global>}`.
//!
//! This module reads those tables and keeps, beside every value, the byte range it came from:
//! an edit replaces exactly those bytes and leaves the rest of the file alone
//! (`crate::cinematic::edit`). The scan is our own because `sf_lua`'s AST carries no offsets;
//! [`scan_matches_sf_lua`] proves the two agree on where the braces and the strings are.
//!
//! What is *not* read: the `MotionSpline_*` point files a flight follows (compiled chunks the
//! engine runs, CUTSCENE-01-06), so a flight's points are not editable here - only the program's
//! spline reference and its window are.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_lua::{Lexed, Token as LuaToken};

/// A byte range of the script: `start` is the first byte, `end` one past the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    /// The span of `len` bytes from `start`.
    pub fn new(start: usize, len: usize) -> Span {
        Span {
            start,
            end: start.saturating_add(len),
        }
    }

    /// Whether `offset` lies inside the span.
    pub fn holds(&self, offset: usize) -> bool {
        offset >= self.start && offset <= self.end
    }
}

/// A value as the cutscene tables write it.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A number, and the bytes that spell it.
    Number { value: f64, span: Span },
    /// A string literal: its text, its whole literal and its content.
    Text {
        text: String,
        span: Span,
        inner: Span,
        long: bool,
    },
    /// `TRUE`/`FALSE` (Lua 4.0's two booleans).
    Bool(bool),
    /// A bare name: a global (`CamA`), `Avatar`, `Walk`; and the bytes that spell it, so an edit
    /// can rewrite exactly that name.
    Word { name: String, span: Span },
    /// Anything else (an expression), by its bytes only.
    Other(Span),
}

impl Value {
    /// The number, when the value is one.
    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number { value, .. } => Some(*value),
            _ => None,
        }
    }

    /// The text, when the value is a string literal.
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }

    /// The name, when the value is a bare name.
    pub fn word(&self) -> Option<&str> {
        match self {
            Value::Word { name, .. } => Some(name.as_str()),
            _ => None,
        }
    }

    /// The bytes a bare name is spelled with, when the value is one.
    pub fn word_span(&self) -> Option<Span> {
        match self {
            Value::Word { span, .. } => Some(*span),
            _ => None,
        }
    }
}

/// One argument of an action: `Name = value`, or a positional value.
#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub name: Option<String>,
    pub value: Value,
    /// The whole argument, trimmed.
    pub span: Span,
}

impl Arg {
    /// Whether this is the named argument `name`, compared case-insensitively as the engine's
    /// table lookups are.
    pub fn is(&self, name: &str) -> bool {
        self.name
            .as_deref()
            .is_some_and(|own| own.eq_ignore_ascii_case(name))
    }
}

/// One action of a step (or of the begin actions).
///
/// `WaitForEndOfSpeech` is a bare name with no arguments, and `SetEffect {…}` is a name with an
/// argument table; both are items.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The call's name, or the bare word. Empty when the segment is not a call we know.
    pub name: String,
    pub args: Vec<Arg>,
    /// The item's own bytes, from its first token to its last.
    pub span: Span,
    /// The interior of the argument table, when it has one.
    pub args_span: Option<Span>,
    /// The offset of the argument table's closing brace.
    pub close: Option<usize>,
    /// The line the item starts on, 1-based.
    pub line: usize,
}

impl Item {
    /// The named argument `name`.
    pub fn arg(&self, name: &str) -> Option<&Arg> {
        self.args.iter().find(|arg| arg.is(name))
    }

    /// The number of the named argument `name`.
    pub fn number(&self, name: &str) -> Option<f64> {
        self.arg(name)?.value.number()
    }

    /// The text of the named argument `name`.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.arg(name)?.value.text()
    }

    /// The name the named argument `name` holds (`Script = CamA`).
    pub fn word(&self, name: &str) -> Option<&str> {
        self.arg(name)?.value.word()
    }

    /// The positional argument at `index`.
    pub fn positional(&self, index: usize) -> Option<&Arg> {
        self.args.iter().filter(|arg| arg.name.is_none()).nth(index)
    }

    /// Whether the item is the bare `WaitForEndOfSpeech` marker.
    pub fn waits_for_speech(&self) -> bool {
        self.name.eq_ignore_ascii_case("WaitForEndOfSpeech") && self.args.is_empty()
    }
}

/// One timed step of a cutscene.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// The key in GD steps (1/10 s), the wait basis of the state machine.
    pub key: u32,
    /// The bytes of the key number.
    pub key_span: Span,
    /// The interior of the step's action table.
    pub body: Span,
    pub items: Vec<Item>,
    pub line: usize,
}

/// One flight of a camera program: `ScriptAddSpline(since, until, speed, file)`
/// (CUTSCENE-01-06; the file ships compiled and is not read here).
#[derive(Clone, Debug, PartialEq)]
pub struct Flight {
    pub since: f64,
    pub until: f64,
    pub speed: f64,
    pub file: String,
    pub since_span: Span,
    pub until_span: Span,
    pub speed_span: Span,
    pub file_span: Span,
}

/// A camera program: a global string literal holding `Camera:` calls.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub name: String,
    /// The whole string literal (both brackets).
    pub span: Span,
    /// The literal's content.
    pub inner: Span,
    /// The content as text (the corpus scripts are CP1252).
    pub text: String,
    /// A `[[...]]` literal, whose content is verbatim bytes and can be patched.
    pub long: bool,
    pub flights: Vec<Flight>,
    pub notes: Vec<String>,
}

impl Program {
    /// The program's total window in seconds: the last flight's end.
    pub fn duration(&self) -> f64 {
        self.flights
            .iter()
            .map(|flight| flight.until)
            .fold(0.0f64, f64::max)
    }
}

/// One cutscene of a script.
#[derive(Clone, Debug, PartialEq)]
pub struct Cutscene {
    pub name: String,
    /// The whole `CreateCutScene{…}` call.
    pub span: Span,
    /// The `Name` string literal inside the table (a copy splices its new name here).
    pub name_span: Option<Span>,
    pub begin_conditions: Vec<Item>,
    pub begin_actions: Vec<Item>,
    pub steps: Vec<Step>,
    /// The interior of the `TimedActions` table.
    pub timed: Option<Span>,
    pub line: usize,
    /// What the table says that the editor does not read (kept for the panel).
    pub notes: Vec<String>,
}

impl Cutscene {
    /// The scene's length in GD steps: its last key.
    pub fn last_step(&self) -> u32 {
        self.steps.iter().map(|step| step.key).max().unwrap_or(0)
    }

    /// The scene's length in seconds.
    pub fn seconds(&self) -> f64 {
        f64::from(self.last_step()) / 10.0
    }

    /// Every action item in file order, with its step index; begin actions have no step.
    pub fn items(&self) -> impl Iterator<Item = (Option<usize>, &Item)> {
        self.begin_actions.iter().map(|item| (None, item)).chain(
            self.steps
                .iter()
                .enumerate()
                .flat_map(|(index, step)| step.items.iter().map(move |item| (Some(index), item))),
        )
    }
}

// ---------------------------------------------------------------- tokens

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Name(String),
    Number,
    Str,
    /// `{`, `(`, `[`
    Open(char),
    /// `}`, `)`, `]`
    Close(char),
    Comma,
    Semi,
    Assign,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
    kind: Kind,
    start: usize,
    end: usize,
    /// The content of a string literal (between its delimiters).
    inner: (usize, usize),
    /// A `[[...]]` literal.
    long: bool,
}

fn scan(src: &[u8]) -> Vec<Token> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(&byte) = src.get(at) {
        if byte.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        if byte == b'-' && src.get(at + 1) == Some(&b'-') {
            at = skip_comment(src, at + 2);
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            let end = skip_quoted(src, at + 1, byte);
            out.push(Token {
                kind: Kind::Str,
                start: at,
                end,
                inner: (at + 1, end.saturating_sub(1)),
                long: false,
            });
            at = end;
            continue;
        }
        if byte == b'[' {
            if let Some(end) = long_bracket_end(src, at) {
                let level = count_equals(src, at + 1);
                out.push(Token {
                    kind: Kind::Str,
                    start: at,
                    end,
                    inner: (at + 2 + level, end.saturating_sub(2 + level)),
                    long: true,
                });
                at = end;
                continue;
            }
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let mut end = at + 1;
            while src
                .get(end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                end += 1;
            }
            let name = String::from_utf8_lossy(src.get(at..end).unwrap_or_default()).into_owned();
            out.push(Token {
                kind: Kind::Name(name),
                start: at,
                end,
                inner: (end, end),
                long: false,
            });
            at = end;
            continue;
        }
        if byte.is_ascii_digit()
            || (byte == b'.' && src.get(at + 1).is_some_and(u8::is_ascii_digit))
        {
            let mut end = at + 1;
            while src
                .get(end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
            {
                end += 1;
            }
            out.push(Token {
                kind: Kind::Number,
                start: at,
                end,
                inner: (end, end),
                long: false,
            });
            at = end;
            continue;
        }
        let kind = match byte {
            b'{' => Kind::Open('{'),
            b'(' => Kind::Open('('),
            b'[' => Kind::Open('['),
            b'}' => Kind::Close('}'),
            b')' => Kind::Close(')'),
            b']' => Kind::Close(']'),
            b',' => Kind::Comma,
            b';' => Kind::Semi,
            b'=' => Kind::Assign,
            _ => Kind::Other,
        };
        out.push(Token {
            kind,
            start: at,
            end: at + 1,
            inner: (at + 1, at + 1),
            long: false,
        });
        at += 1;
    }
    out
}

/// The bytes of `==` in a `[==[…]==]` opener at `at`.
fn count_equals(src: &[u8], at: usize) -> usize {
    let mut n = 0usize;
    while src.get(at + n) == Some(&b'=') {
        n += 1;
    }
    n
}

/// The offset past a `[[…]]`/`[==[…]==]` bracket starting at `at`, when one starts there.
fn long_bracket_end(src: &[u8], at: usize) -> Option<usize> {
    if src.get(at) != Some(&b'[') {
        return None;
    }
    let level = count_equals(src, at + 1);
    if src.get(at + 1 + level) != Some(&b'[') {
        return None;
    }
    let mut end = at + 2 + level;
    while let Some(&byte) = src.get(end) {
        if byte == b']' {
            let mut close = end + 1;
            let mut seen = 0usize;
            while seen < level && src.get(close) == Some(&b'=') {
                seen += 1;
                close += 1;
            }
            if seen == level && src.get(close) == Some(&b']') {
                return Some(close + 1);
            }
        }
        end += 1;
    }
    Some(end)
}

/// The offset past the comment that starts after `--` (at `at`).
fn skip_comment(src: &[u8], at: usize) -> usize {
    if let Some(end) = long_bracket_end(src, at) {
        return end;
    }
    let mut end = at;
    while src.get(end).is_some_and(|b| *b != b'\n') {
        end += 1;
    }
    end
}

/// The offset past the quoted literal whose body starts at `at`.
fn skip_quoted(src: &[u8], at: usize, quote: u8) -> usize {
    let mut end = at;
    while let Some(&byte) = src.get(end) {
        if byte == b'\\' {
            end = end.saturating_add(2);
            continue;
        }
        end += 1;
        if byte == quote {
            return end;
        }
    }
    end
}

/// The index of the matching close token for the opener at `open`.
fn close_of(tokens: &[Token], open: usize) -> Option<usize> {
    let opener = match tokens.get(open).map(|token| &token.kind) {
        Some(Kind::Open(c)) => *c,
        _ => return None,
    };
    let closer = match opener {
        '{' => '}',
        '(' => ')',
        '[' => ']',
        _ => return None,
    };
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            Kind::Open(c) if c == opener => depth = depth.saturating_add(1),
            Kind::Close(c) if c == closer => {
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

/// The token index at or after `offset`.
fn token_at_or_after(tokens: &[Token], offset: usize) -> Option<usize> {
    tokens.iter().position(|token| token.end > offset)
}

/// Split the tokens inside `seg` at its depth-0 commas.
fn split_top(tokens: &[Token], seg: Span) -> Vec<Span> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = seg.start;
    for token in tokens
        .iter()
        .filter(|token| token.start >= seg.start && token.end <= seg.end)
    {
        match token.kind {
            Kind::Open(_) => depth += 1,
            Kind::Close(_) => depth = depth.saturating_sub(1),
            Kind::Comma if depth == 0 => {
                out.push(Span {
                    start,
                    end: token.start,
                });
                start = token.end;
            }
            _ => {}
        }
    }
    out.push(Span {
        start,
        end: seg.end,
    });
    out
}

/// The byte range of the tokens inside `seg` (the segment trimmed to its code, comments and
/// whitespace outside it).
fn code_span(tokens: &[Token], seg: Span) -> Option<Span> {
    let inside: Vec<&Token> = tokens
        .iter()
        .filter(|token| token.start >= seg.start && token.end <= seg.end)
        .collect();
    let first = inside.first()?;
    let last = inside.last()?;
    Some(Span {
        start: first.start,
        end: last.end,
    })
}

/// The line of `offset`, 1-based.
fn line_of(src: &[u8], offset: usize) -> usize {
    let upto = src.get(..offset.min(src.len())).unwrap_or_default();
    1 + upto.iter().filter(|byte| **byte == b'\n').count()
}

/// Decode a string literal's content (escapes for a quoted literal, verbatim for a long one).
pub fn decode_text(content: &[u8], long: bool) -> String {
    let bytes = if long {
        content.to_vec()
    } else {
        let mut out = Vec::with_capacity(content.len());
        let mut at = 0usize;
        while let Some(&byte) = content.get(at) {
            if byte != b'\\' {
                out.push(byte);
                at += 1;
                continue;
            }
            let Some(&next) = content.get(at + 1) else {
                out.push(b'\\');
                at += 1;
                continue;
            };
            at += 2;
            match next {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'a' => out.push(0x07),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0c),
                b'v' => out.push(0x0b),
                b'\n' => out.push(b'\n'),
                b'\r' => {
                    if content.get(at) == Some(&b'\n') {
                        at += 1;
                    }
                    out.push(b'\n');
                }
                digit if digit.is_ascii_digit() => {
                    let mut value = u32::from(digit - b'0');
                    let mut taken = 1usize;
                    while taken < 3 {
                        match content.get(at).copied() {
                            Some(next) if next.is_ascii_digit() => {
                                value = value * 10 + u32::from(next - b'0');
                                at += 1;
                                taken += 1;
                            }
                            _ => break,
                        }
                    }
                    out.push(u8::try_from(value).unwrap_or(b'?'));
                }
                other => out.push(other),
            }
        }
        out
    };
    let (text, _, _) = encoding_rs::WINDOWS_1252.decode(&bytes);
    text.into_owned()
}

// ---------------------------------------------------------------- values and items

/// The value starting at token `index`.
fn value_at(src: &[u8], tokens: &[Token], index: usize) -> Value {
    let Some(token) = tokens.get(index) else {
        return Value::Other(Span::new(src.len(), 0));
    };
    let span = Span {
        start: token.start,
        end: token.end,
    };
    match &token.kind {
        Kind::Number => {
            let text = src.get(span.start..span.end).unwrap_or_default();
            let text = String::from_utf8_lossy(text);
            match text.trim().parse::<f64>() {
                Ok(value) => Value::Number { value, span },
                Err(_) => Value::Other(span),
            }
        }
        Kind::Str => {
            let content = src.get(token.inner.0..token.inner.1).unwrap_or_default();
            Value::Text {
                text: decode_text(content, token.long),
                span,
                inner: Span {
                    start: token.inner.0,
                    end: token.inner.1,
                },
                long: token.long,
            }
        }
        Kind::Name(name) => {
            if name.eq_ignore_ascii_case("TRUE") {
                Value::Bool(true)
            } else if name.eq_ignore_ascii_case("FALSE") {
                Value::Bool(false)
            } else {
                Value::Word {
                    name: name.clone(),
                    span,
                }
            }
        }
        _ => Value::Other(span),
    }
}

/// Whether the tokens at `index` spell `Name =`.
fn named_at(tokens: &[Token], index: usize) -> Option<&str> {
    let name = match tokens.get(index).map(|token| &token.kind) {
        Some(Kind::Name(name)) => name.as_str(),
        _ => return None,
    };
    match tokens.get(index + 1).map(|token| &token.kind) {
        Some(Kind::Assign) => Some(name),
        _ => None,
    }
}

/// Parse the arguments inside `interior`.
fn args_in(src: &[u8], tokens: &[Token], interior: Span) -> Vec<Arg> {
    let mut out = Vec::new();
    for seg in split_top(tokens, interior) {
        let Some(code) = code_span(tokens, seg) else {
            continue;
        };
        let Some(first) = token_at_or_after(tokens, code.start) else {
            continue;
        };
        if let Some(name) = named_at(tokens, first) {
            let value = value_at(src, tokens, first + 2);
            out.push(Arg {
                name: Some(name.to_string()),
                value,
                span: code,
            });
        } else {
            out.push(Arg {
                name: None,
                value: value_at(src, tokens, first),
                span: code,
            });
        }
    }
    out
}

/// Parse the items of a table interior (`{ … }` of a step or of `BeginActions`).
fn items_in(src: &[u8], tokens: &[Token], interior: Span) -> Vec<Item> {
    let mut out = Vec::new();
    for seg in split_top(tokens, interior) {
        let Some(code) = code_span(tokens, seg) else {
            continue;
        };
        let Some(first) = token_at_or_after(tokens, code.start) else {
            continue;
        };
        let name = match tokens.get(first).map(|token| &token.kind) {
            Some(Kind::Name(name)) => name.clone(),
            // Not a call we know: keep it, its bytes, with no arguments.
            _ => String::new(),
        };
        let mut args_span = None;
        let mut close = None;
        let mut args = Vec::new();
        if let Some(token) = tokens.get(first + 1) {
            if matches!(&token.kind, Kind::Open('{') | Kind::Open('(')) {
                if let Some(close_index) = close_of(tokens, first + 1) {
                    if let (Some(open), Some(end)) =
                        (tokens.get(first + 1), tokens.get(close_index))
                    {
                        let interior = Span {
                            start: open.end,
                            end: end.start,
                        };
                        args = args_in(src, tokens, interior);
                        args_span = Some(interior);
                        close = Some(end.start);
                    }
                }
            }
        }
        out.push(Item {
            name,
            args,
            span: code,
            args_span,
            close,
            line: line_of(src, code.start),
        });
    }
    out
}

// ---------------------------------------------------------------- the cutscene tables

/// The steps of a `TimedActions` table.
fn steps_in(src: &[u8], tokens: &[Token], interior: Span) -> Vec<Step> {
    let mut out = Vec::new();
    for seg in split_top(tokens, interior) {
        let Some(code) = code_span(tokens, seg) else {
            continue;
        };
        let Some(first) = token_at_or_after(tokens, code.start) else {
            continue;
        };
        // `[key] = { … }`
        if !matches!(tokens.get(first).map(|t| &t.kind), Some(Kind::Open('['))) {
            continue;
        }
        let Some(close_index) = close_of(tokens, first) else {
            continue;
        };
        let Some(key_token) = tokens.get(first + 1) else {
            continue;
        };
        if !matches!(&key_token.kind, Kind::Number) {
            continue;
        }
        let key_text = src.get(key_token.start..key_token.end).unwrap_or_default();
        let Ok(key) = String::from_utf8_lossy(key_text).trim().parse::<u32>() else {
            continue;
        };
        let key_span = Span {
            start: key_token.start,
            end: key_token.end,
        };
        let Some(target_open) = Some(close_index + 2).filter(|index| {
            matches!(
                tokens.get(*index).map(|token| &token.kind),
                Some(Kind::Open('{'))
            )
        }) else {
            continue;
        };
        let Some(body_close) = close_of(tokens, target_open) else {
            continue;
        };
        let (Some(open), Some(close)) = (tokens.get(target_open), tokens.get(body_close)) else {
            continue;
        };
        let body = Span {
            start: open.end,
            end: close.start,
        };
        out.push(Step {
            key,
            key_span,
            body,
            items: items_in(src, tokens, body),
            line: line_of(src, code.start),
        });
    }
    out
}

/// Every cutscene of a script, in file order.
pub fn cutscenes(src: &[u8]) -> Vec<Cutscene> {
    let tokens = scan(src);
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let is_call = matches!(
            tokens.get(index).map(|token| &token.kind),
            Some(Kind::Name(name)) if name.eq_ignore_ascii_case("CreateCutScene")
        ) && matches!(
            tokens.get(index + 1).map(|token| &token.kind),
            Some(Kind::Open('{'))
        );
        if !is_call {
            index += 1;
            continue;
        }
        let Some(close_index) = close_of(&tokens, index + 1) else {
            index += 1;
            continue;
        };
        let (Some(open), Some(close)) = (tokens.get(index + 1), tokens.get(close_index)) else {
            index += 1;
            continue;
        };
        let span = Span {
            start: tokens.get(index).map(|t| t.start).unwrap_or(open.start),
            end: close.end,
        };
        let interior = Span {
            start: open.end,
            end: close.start,
        };
        let mut name = String::new();
        let mut name_span = None;
        let mut begin_conditions = Vec::new();
        let mut begin_actions = Vec::new();
        let mut steps = Vec::new();
        let mut timed = None;
        let mut notes = Vec::new();
        for field in split_top(&tokens, interior) {
            let Some(code) = code_span(&tokens, field) else {
                continue;
            };
            let Some(first) = token_at_or_after(&tokens, code.start) else {
                continue;
            };
            let Some(key) = named_at(&tokens, first) else {
                notes.push(format!(
                    "line {}: a field of the table is not `Name = value`",
                    line_of(src, code.start)
                ));
                continue;
            };
            let value_index = first + 2;
            let is_table = matches!(
                tokens.get(value_index).map(|token| &token.kind),
                Some(Kind::Open('{'))
            );
            match key.to_ascii_lowercase().as_str() {
                "name" => {
                    if let Some(text) = value_at(src, &tokens, value_index).text() {
                        name = text.to_string();
                        name_span = tokens.get(value_index).map(|token| Span {
                            start: token.start,
                            end: token.end,
                        });
                    } else {
                        notes.push(format!(
                            "line {}: `Name` is not a string literal",
                            line_of(src, code.start)
                        ));
                    }
                }
                "camerascript" => {
                    if is_table {
                        notes.push("the obsolete `CameraScript` is a table, not a string".into());
                    }
                }
                "beginconditions" | "beginactions" | "timedactions" => {
                    let Some(open_index) = Some(value_index).filter(|i| {
                        matches!(
                            tokens.get(*i).map(|token| &token.kind),
                            Some(Kind::Open('{'))
                        )
                    }) else {
                        notes.push(format!(
                            "line {}: `{key}` is not a table",
                            line_of(src, code.start)
                        ));
                        continue;
                    };
                    let Some(table_close) = close_of(&tokens, open_index) else {
                        notes.push(format!(
                            "line {}: `{key}` has no closing brace",
                            line_of(src, code.start)
                        ));
                        continue;
                    };
                    let (Some(table_open), Some(table_end)) =
                        (tokens.get(open_index), tokens.get(table_close))
                    else {
                        continue;
                    };
                    let table = Span {
                        start: table_open.end,
                        end: table_end.start,
                    };
                    match key.to_ascii_lowercase().as_str() {
                        "beginconditions" => begin_conditions = items_in(src, &tokens, table),
                        "beginactions" => begin_actions = items_in(src, &tokens, table),
                        _ => {
                            steps = steps_in(src, &tokens, table);
                            timed = Some(table);
                        }
                    }
                }
                _ => {}
            }
        }
        if steps.is_empty() {
            notes.push("the table has no timed step".to_string());
        }
        out.push(Cutscene {
            name,
            span,
            name_span,
            begin_conditions,
            begin_actions,
            steps,
            timed,
            line: line_of(src, span.start),
            notes,
        });
        index = close_index + 1;
    }
    out
}

// ---------------------------------------------------------------- camera programs

/// The `ScriptAddSpline` flights of a program text whose content starts at `inner` in `src`.
fn flights_in(src: &[u8], inner: Span) -> (Vec<Flight>, Vec<String>) {
    let mut flights = Vec::new();
    let mut notes = Vec::new();
    let content = src.get(inner.start..inner.end).unwrap_or_default();
    let needle = b"ScriptAddSpline";
    let mut at = 0usize;
    while let Some(found) = content.get(at..).and_then(|rest| find(rest, needle)) {
        let start = at + found + needle.len();
        let Some(open) = content
            .get(start..)
            .and_then(|rest| find(rest, b"("))
            .map(|offset| start + offset)
        else {
            break;
        };
        let Some(close) = matching_paren(content, open) else {
            notes.push("a ScriptAddSpline call has no closing parenthesis".to_string());
            break;
        };
        // The argument spans come back relative to the argument list, so they are moved onto
        // `content`'s own offsets; `content` starts at `inner.start` in the file.
        let list_start = open + 1;
        let base = inner.start;
        let args: Vec<(usize, usize)> =
            split_commas(content.get(list_start..close).unwrap_or_default())
                .into_iter()
                .map(|(start, end)| (start + list_start, end + list_start))
                .collect();
        if args.len() < 4 {
            notes.push(format!(
                "ScriptAddSpline at byte {} has {} argument{}, not 4",
                inner.start + open,
                args.len(),
                crate::ui::widgets::plural_suffix(args.len())
            ));
            at = close + 1;
            continue;
        }
        let numbers: Vec<Option<(f64, Span)>> = args
            .iter()
            .take(3)
            .map(|(start, end)| {
                let text = content.get(*start..*end).unwrap_or_default();
                String::from_utf8_lossy(text)
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .map(|value| {
                        (
                            value,
                            Span {
                                start: base + start,
                                end: base + end,
                            },
                        )
                    })
            })
            .collect();
        let file = args.get(3).map(|(start, end)| {
            let text = content.get(*start..*end).unwrap_or_default();
            let text = String::from_utf8_lossy(text).trim().to_string();
            let quoted = text
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
                .unwrap_or(&text);
            // The argument is a Lua literal of the program's own source, so its escapes resolve
            // once: `script\\p63\\…` is the path `script\p63\…` the engine loads.
            (
                decode_text(quoted.as_bytes(), false),
                Span {
                    start: base + start,
                    end: base + end,
                },
            )
        });
        match (
            numbers.first().copied().flatten(),
            numbers.get(1).copied().flatten(),
            numbers.get(2).copied().flatten(),
            file,
        ) {
            (
                Some((since, since_span)),
                Some((until, until_span)),
                Some((speed, speed_span)),
                Some((file, file_span)),
            ) => {
                flights.push(Flight {
                    since,
                    until,
                    speed,
                    file,
                    since_span,
                    until_span,
                    speed_span,
                    file_span,
                });
            }
            _ => notes.push(format!(
                "ScriptAddSpline at byte {} does not start with three numbers and a file",
                base + open
            )),
        }
        at = close + 1;
    }
    (flights, notes)
}

/// The offset of `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (0..=haystack.len().saturating_sub(needle.len()))
        .find(|start| haystack.get(*start..start + needle.len()) == Some(needle))
}

/// The index of the `)` matching the `(` at `open`.
fn matching_paren(content: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = open;
    while let Some(&byte) = content.get(at) {
        match byte {
            b'(' => depth = depth.saturating_add(1),
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(at);
                }
            }
            b'"' => {
                at = skip_quoted(content, at + 1, b'"');
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// Split an argument list at its commas, trimming each argument.
fn split_commas(content: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut at = 0usize;
    while let Some(&byte) = content.get(at) {
        match byte {
            b'"' => {
                at = skip_quoted(content, at + 1, b'"');
                continue;
            }
            b'(' => depth = depth.saturating_add(1),
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                out.push((start, at));
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    out.push((start, content.len()));
    out
}

/// Every global that holds a camera program (`CamA = [[ Camera:… ]]`), by name.
pub fn programs(src: &[u8]) -> BTreeMap<String, Program> {
    let tokens = scan(src);
    let mut out = BTreeMap::new();
    let mut index = 0usize;
    while index + 2 < tokens.len() {
        let (Some(Kind::Name(name)), Some(Kind::Assign), Some(Kind::Str)) = (
            tokens.get(index).map(|token| &token.kind),
            tokens.get(index + 1).map(|token| &token.kind),
            tokens.get(index + 2).map(|token| &token.kind),
        ) else {
            index += 1;
            continue;
        };
        let Some(token) = tokens.get(index + 2) else {
            index += 1;
            continue;
        };
        let content = src.get(token.inner.0..token.inner.1).unwrap_or_default();
        let is_program = content.windows(7).any(|window| window == b"Camera:")
            || content
                .windows(15)
                .any(|window| window == b"ScriptAddSpline");
        if !is_program {
            index += 1;
            continue;
        }
        let inner = Span {
            start: token.inner.0,
            end: token.inner.1,
        };
        let (flights, notes) = flights_in(src, inner);
        out.insert(
            name.clone(),
            Program {
                name: name.clone(),
                span: Span {
                    start: token.start,
                    end: token.end,
                },
                inner,
                text: decode_text(content, token.long),
                long: token.long,
                flights,
                notes,
            },
        );
        index += 3;
    }
    out
}

/// Whether our scan and `sf_lua::lex` agree on the braces, the commas and the string literals of
/// `src` - the structures the patch relies on.
pub fn scan_matches_sf_lua(src: &[u8]) -> bool {
    scan_mismatch(src).is_none()
}

/// Where [`scan_matches_sf_lua`] disagrees, for a failure message.
pub fn scan_mismatch(src: &[u8]) -> Option<String> {
    let theirs = match sf_lua::lex(src) {
        Ok(tokens) => tokens,
        Err(e) => return Some(format!("sf_lua refuses the file: {e}")),
    };
    let ours = scan(src);
    let mine: Vec<&Token> = ours
        .iter()
        .filter(|token| {
            matches!(
                token.kind,
                Kind::Open('{') | Kind::Close('}') | Kind::Comma | Kind::Str
            )
        })
        .collect();
    let their: Vec<&Lexed> = theirs
        .iter()
        .filter(|token| {
            matches!(
                token.token,
                LuaToken::LBrace | LuaToken::RBrace | LuaToken::Comma | LuaToken::Str(_)
            )
        })
        .collect();
    if mine.len() != their.len() {
        return Some(format!(
            "{} structural tokens against sf_lua's {}",
            mine.len(),
            their.len()
        ));
    }
    for (index, (a, b)) in mine.iter().zip(&their).enumerate() {
        let same = match (&a.kind, &b.token) {
            (Kind::Open('{'), LuaToken::LBrace)
            | (Kind::Close('}'), LuaToken::RBrace)
            | (Kind::Comma, LuaToken::Comma) => true,
            (Kind::Str, LuaToken::Str(bytes)) => {
                let content = src.get(a.inner.0..a.inner.1).unwrap_or_default();
                if a.long {
                    // `sf_lua`'s lexer drops the line break directly after `[[` (the Lua 5
                    // rule); our content is the file's own bytes. That one difference is the
                    // only one allowed here.
                    content == bytes.as_slice()
                        || content
                            .strip_prefix(b"\r\n")
                            .or_else(|| content.strip_prefix(b"\n"))
                            == Some(bytes.as_slice())
                } else {
                    // A quoted literal's escapes are resolved on both sides.
                    decode_text(content, false) == decode_text(bytes, true)
                }
            }
            _ => false,
        };
        if !same {
            return Some(format!(
                "token {index} at byte {}: ours {:?}, sf_lua's {:?}",
                a.start, a.kind, b.token
            ));
        }
    }
    None
}

// ---------------------------------------------------------------- discovery

/// The platform script folder the cutscenes are read from: `SPELLFORCE_LUA`, else the install's
/// official Lua text (`<install>/modding/Original Scripts`, which the setup copies from the
/// modding kit), else the install's own `script/` when it carries the platforms, else
/// `lua_sources` beside the install.
///
/// The rule is `crate::campaign::data`'s; the install ships its scripts compiled inside `pak/`
/// (a packed install: inside `base.ofpak`), so the official tree is the readable copy a player's
/// install has. A loose install that carries the platform folders itself is read first as before.
pub fn lua_root(install: &Path) -> PathBuf {
    let has_script =
        |root: &Path| sf_io::casefs::resolve(root, "script").is_some_and(|dir| dir.is_dir());
    if let Some(env) = std::env::var_os("SPELLFORCE_LUA").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(env);
        if has_script(&root) {
            return root;
        }
    }
    // The install's own official text (`docs/spec/SETUP-01-INSTALL.md` SETUP-01-17): the setup's
    // `resources\scripts` copy of the modding kit's tree, else `modding\Original Scripts` itself -
    // the same build's Lua, beside `data/` and read by path.
    if let Some(root) = crate::install::lua_text_root(install) {
        return root;
    }
    if sf_io::casefs::resolve(install, "script/p1").is_some_and(|dir| dir.is_dir())
        || sf_io::casefs::resolve(install, "script/P63").is_some_and(|dir| dir.is_dir())
    {
        return install.to_path_buf();
    }
    if let Some(parent) = install.parent() {
        let corpus = parent.join("lua_sources");
        if has_script(&corpus) {
            return corpus;
        }
    }
    install.to_path_buf()
}

/// A platform script that holds at least one cutscene.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptFile {
    pub platform: u32,
    /// The file's name inside `script/p<platform>/`.
    pub name: String,
    pub cutscenes: usize,
}

impl ScriptFile {
    /// The path the mod's copy takes: `script/p<platform>/<name>`.
    pub fn relative(&self) -> String {
        format!("p{}/{}", self.platform, self.name)
    }
}

/// Whether a script file's name marks it as a cutscene script. 133 of the corpus's 134 cutscenes
/// live in such files (the one other is a bench camera in `script/!test`); a script that names no
/// cutscene in its name is opened through the file field of the panel.
pub fn cutscene_named(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("cutscene") || lower.contains("cutszene")
}

/// Every cutscene-named platform script under `lua_root/script`, sorted by platform and name.
///
/// Only the name filter is used: reading every `*.lua` of the corpus (10,498 files) for a
/// `CreateCutScene` costs seconds and finds one file more.
pub fn discover(lua_root: &Path) -> Vec<ScriptFile> {
    let script = lua_root.join("script");
    let Ok(entries) = std::fs::read_dir(&script) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(dir_name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        let Some(platform) = platform_of_dir(&dir_name) else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(&path) else {
            continue;
        };
        for file in files.flatten() {
            let file_path = file.path();
            let Some(name) = file_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
            else {
                continue;
            };
            if !name.to_ascii_lowercase().ends_with(".lua") || !cutscene_named(&name) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&file_path) else {
                continue;
            };
            let count = cutscenes(&bytes).len();
            if count == 0 {
                continue;
            }
            out.push(ScriptFile {
                platform,
                name,
                cutscenes: count,
            });
        }
    }
    out.sort_by(|a, b| {
        a.platform
            .cmp(&b.platform)
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// The platform number of a `script/` subfolder (`p63`, `P101`, `p203`).
fn platform_of_dir(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('p').or_else(|| name.strip_prefix('P'))?;
    rest.parse::<u32>().ok()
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

    const SCRIPT: &str = r#"------------------------------------------------------------------------
--
--	A test scene
--
------------------------------------------------------------------------

CamA =
[[
  	Camera:ScriptReset()
  	Camera:ScriptAddSpline(0,34,1,"script\\p63\\n0_CameraA.lua")
   	Camera:ScriptStart()
]]

CamB =
[[
  	Camera:ScriptReset()
  	Camera:ScriptAddSpline(0,12.5,1,"script\\p63\\n0_CameraB.lua")
   	Camera:ScriptStart()
]]

CreateCutScene
{
	Name = "The Beginning", CameraScript = "", PlayOnlyOnce = TRUE,
	BeginConditions =
	{
		IsGlobalFlagTrue{Name = "Start"},
	},
	BeginActions =
	{
		SetEffect {Effect = "SimpleInvis", NpcId = 0, Length = 3000},
	},
	TimedActions =
	{
		[0] =
		{
		},
		[20] =
		{
			ExecuteCameraScript{Script = CamA},
			CutSceneSay {Tag = "cutrohenGrf001" , NpcId = 3107, String = "Willkommen zur\252ck, mein Freund..."},
		},
		[40] =
		{
			WaitForEndOfSpeech,
			Goto {X = 69 , Y = 265, NpcId = 0, Range = 0, WalkMode = Walk},
		},
	},
}

CreateCutScene
{
	Name = "Second", PlayOnlyOnce = FALSE,
	BeginConditions = {},
	BeginActions = {},
	TimedActions =
	{
		[100] =
		{
			ExecuteCameraScript{Script = CamB},
		},
	},
}
"#;

    #[test]
    fn both_cutscene_tables_are_found_with_their_names_and_steps() {
        let found = cutscenes(SCRIPT.as_bytes());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "The Beginning");
        assert_eq!(found[0].line, 21);
        assert_eq!(found[0].steps.len(), 3);
        assert_eq!(
            found[0]
                .steps
                .iter()
                .map(|step| step.key)
                .collect::<Vec<_>>(),
            vec![0, 20, 40]
        );
        assert_eq!(found[0].last_step(), 40);
        assert!((found[0].seconds() - 4.0).abs() < 1e-9);
        assert_eq!(found[1].name, "Second");
        assert_eq!(found[1].steps.len(), 1);
        assert!(found[0].notes.is_empty());
        assert!(found[1].notes.is_empty());
        assert!(scan_matches_sf_lua(SCRIPT.as_bytes()));
    }

    #[test]
    fn a_step_lists_its_actions_with_their_named_values() {
        let found = cutscenes(SCRIPT.as_bytes());
        let step = found[0].steps.get(1).expect("the second step");
        assert_eq!(step.items.len(), 2);
        let camera = step.items.first().expect("the camera item");
        assert_eq!(camera.name, "ExecuteCameraScript");
        assert_eq!(camera.word("Script"), Some("CamA"));
        let say = step.items.get(1).expect("the line");
        assert_eq!(say.name, "CutSceneSay");
        assert_eq!(say.text("Tag"), Some("cutrohenGrf001"));
        assert_eq!(say.number("NpcId"), Some(3107.0));
        assert_eq!(
            say.text("String"),
            Some("Willkommen zur\u{00fc}ck, mein Freund...")
        );
        // The item's bytes are its own code, not its trailing comment.
        assert_eq!(
            SCRIPT.get(say.span.start..say.span.end).unwrap(),
            "CutSceneSay {Tag = \"cutrohenGrf001\" , NpcId = 3107, String = \"Willkommen zur\\252ck, mein Freund...\"}"
        );
        let third = found[0].steps.get(2).expect("the third step");
        assert!(third.items.first().expect("the wait").waits_for_speech());
        let goto = third.items.get(1).expect("the goto");
        assert_eq!(goto.name, "Goto");
        assert_eq!(goto.number("X"), Some(69.0));
        assert_eq!(goto.word("WalkMode"), Some("Walk"));
        assert_eq!(goto.text("Range"), None);
        assert_eq!(goto.number("Range"), Some(0.0));
    }

    #[test]
    fn the_camera_programs_give_their_flights() {
        let programs = programs(SCRIPT.as_bytes());
        assert_eq!(programs.len(), 2);
        let cam_a = programs.get("CamA").expect("CamA");
        assert!(cam_a.long);
        assert_eq!(cam_a.flights.len(), 1);
        let flight = cam_a.flights.first().expect("the flight");
        assert_eq!(flight.since, 0.0);
        assert_eq!(flight.until, 34.0);
        assert_eq!(flight.speed, 1.0);
        assert_eq!(flight.file, "script\\p63\\n0_CameraA.lua");
        assert!((cam_a.duration() - 34.0).abs() < 1e-9);
        let cam_b = programs.get("CamB").expect("CamB");
        assert!((cam_b.duration() - 12.5).abs() < 1e-9);
        assert!(cam_a.notes.is_empty());
        assert!(cam_b.notes.is_empty());
    }

    #[test]
    fn the_begin_actions_and_conditions_are_read_too() {
        let found = cutscenes(SCRIPT.as_bytes());
        let first = found.first().expect("the first scene");
        assert_eq!(first.begin_conditions.len(), 1);
        assert_eq!(first.begin_conditions[0].name, "IsGlobalFlagTrue");
        assert_eq!(first.begin_actions.len(), 1);
        assert_eq!(first.begin_actions[0].name, "SetEffect");
        assert_eq!(first.begin_actions[0].text("Effect"), Some("SimpleInvis"));
        assert_eq!(first.begin_actions[0].number("Length"), Some(3000.0));
    }

    #[test]
    fn quoted_escapes_decode_to_the_corpus_text() {
        assert_eq!(decode_text(b"a\\252ck", false), "a\u{00fc}ck");
        assert_eq!(decode_text(b"a\\nck", false), "a\nck");
        assert_eq!(decode_text(b"a\\\\ck", false), "a\\ck");
        assert_eq!(decode_text(b"a\\252ck", true), "a\\252ck");
    }

    #[test]
    fn a_script_without_a_cutscene_has_none() {
        assert!(cutscenes(b"function f() return 1 end\n").is_empty());
        assert!(programs(b"local x = 1\n").is_empty());
    }

    /// The corpus: every cutscene-named script parses, and the counts are the ones the brief
    /// cites. Skipped without the install.
    #[test]
    #[ignore = "heavy: parses every shipped cutscene script, about 2 min"]
    fn shipped_cutscene_scripts_parse() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            return;
        };
        let root = lua_root(Path::new(&install));
        if !root.join("script").is_dir() {
            return;
        }
        let files = discover(&root);
        let cutscene_total: usize = files.iter().map(|file| file.cutscenes).sum();
        let mut steps = 0usize;
        let mut actions = 0usize;
        let mut lines = 0usize;
        let mut programs_total = 0usize;
        let mut flights = 0usize;
        let mut odd_programs = 0usize;
        for file in &files {
            let path = root
                .join("script")
                .join(format!("p{}", file.platform))
                .join(&file.name);
            let bytes = std::fs::read(&path).expect("the script is readable");
            let found = cutscenes(&bytes);
            assert_eq!(found.len(), file.cutscenes, "{}", path.display());
            if let Some(reason) = scan_mismatch(&bytes) {
                panic!("{}: {reason}", path.display());
            }
            let cam = programs(&bytes);
            programs_total += cam.len();
            flights += cam
                .values()
                .map(|program| program.flights.len())
                .sum::<usize>();
            odd_programs += cam
                .values()
                .filter(|program| program.flights.len() != 1)
                .count();
            for scene in &found {
                assert!(
                    !scene.name.is_empty(),
                    "{} line {} has no name",
                    path.display(),
                    scene.line
                );
                assert!(
                    !scene.steps.is_empty(),
                    "{} '{}'",
                    path.display(),
                    scene.name
                );
                for step in &scene.steps {
                    steps += 1;
                    actions += step.items.len();
                    lines += step
                        .items
                        .iter()
                        .filter(|item| item.name == "CutSceneSay")
                        .count();
                }
            }
        }
        println!(
            "cutscene scripts {} ({} cutscenes), {steps} steps, {actions} actions, {lines} lines, \
             {programs_total} programs, {flights} flights, {odd_programs} program{} without \
             exactly one flight",
            files.len(),
            cutscene_total,
            crate::ui::widgets::plural_suffix(odd_programs)
        );
        assert!(files.len() >= 120, "found {} scripts", files.len());
        assert!(cutscene_total >= 130, "found {cutscene_total} cutscenes");
        assert!(steps > 1000);
        assert!(lines > 1000);
        // The name filter must not hide a cutscene: every script under `script/` that mentions
        // `CreateCutScene` is parsed, and one outside the listed set may not hold a table (the
        // helper's own documentation string is the only such mention).
        let listed: std::collections::BTreeSet<(String, String)> = files
            .iter()
            .map(|file| {
                (
                    format!("p{}", file.platform).to_ascii_lowercase(),
                    file.name.to_ascii_lowercase(),
                )
            })
            .collect();
        let mut mentioned = 0usize;
        let mut hidden = 0usize;
        for path in lua_files(&root.join("script")) {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if !bytes.windows(14).any(|window| window == b"CreateCutScene") {
                continue;
            }
            mentioned += 1;
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let dir = path
                .parent()
                .and_then(|parent| parent.file_name())
                .map(|dir| dir.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let found = cutscenes(&bytes);
            if listed.contains(&(dir.clone(), name.clone())) {
                continue;
            }
            if !found.is_empty() {
                hidden += found.len();
                println!(
                    "outside the listed set: {} ({} scene{})",
                    path.display(),
                    found.len(),
                    crate::ui::widgets::plural_suffix(found.len())
                );
            }
        }
        println!(
            "{mentioned} script{} mention CreateCutScene, {hidden} hidden scene{}",
            crate::ui::widgets::plural_suffix(mentioned),
            crate::ui::widgets::plural_suffix(hidden)
        );
        assert_eq!(hidden, 0, "a cutscene lives outside the listed scripts");
    }

    /// Every `*.lua` under `dir`, recursively (the corpus walk of the test above).
    fn lua_files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(next) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&next) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path
                    .extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("lua"))
                {
                    out.push(path);
                }
            }
        }
        out
    }
}
