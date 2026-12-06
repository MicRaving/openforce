// SPDX-License-Identifier: GPL-3.0-or-later
//! The lexer, shared by both dialects: names, keywords, the number syntaxes, the three
//! string forms and the two comment forms, plus the operators and delimiters.
//!
//! Numbers follow the reference (`lua-4.0.tar.gz`, `llex.c`): decimal forms `1`, `1.`, `.1`,
//! `1e3`, `1E-3`, `1.5e+2`, and hexadecimal `0x...` (with the same exponent rule). Strings:
//! short `'…'`/`"…"` with the reference's escapes (`\a \b \f
//! short quotes with the reference escapes, decimal \\ddd up to 255, and long brackets.
//! decimal, max three digits), and long `[[…]]` / `[=*[…]=*]` where the first newline is
//! skipped. Comments run `--` to end of line, or `--[[…]]` long.
//!
//! The 5.5 dialect ([`Dialect::Lua55`]) adds the 5.x reserve words (`true`, `false`,
//! `goto`, `global`), integer literals, the `\x`/`\z`/`\u{}` escapes and the operators
//! `// & | ~ << >> ::`; the 4.0 dialect rejects them exactly as the reference does.
//!
//! The 5.0 dialect ([`Dialect::Lua50`], `lua.org/manual/5.0` §2.1) shares the 5.x
//! reserve words `true`/`false` (but not `goto`/`global`), the `\[`/`\]` escapes, and the
//! two lexical forms 5.1 removed: long strings and long comments **nest** on `[[`/`]]`,
//! and `[=[` levels do not exist (so `[=[` opens a long string only through its inner
//! `[[`). A chunk's first line is skipped when it starts with `#`. Hex literals do not
//! exist in 5.0: `0x10` lexes as the numeral `0` and the name `x10`, as the reference
//! does.

use crate::error::{LuaError, R};
use crate::num::string_to_number;

/// A token, with the line it started on (Lua's messages carry line numbers).
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    /// `and`
    And,
    /// `break`
    Break,
    /// `do`
    Do,
    /// `else`
    Else,
    /// `elseif`
    Elseif,
    /// `end`
    End,
    /// `for`
    For,
    /// `function`
    Function,
    /// `if`
    If,
    /// `in`
    In,
    /// `local`
    Local,
    /// `nil`
    Nil,
    /// `not`
    Not,
    /// `or`
    Or,
    /// `repeat`
    Repeat,
    /// `return`
    Return,
    /// `then`
    Then,
    /// `until`
    Until,
    /// `while`
    While,
    /// `true` — a 5.5 keyword; 4.0 lexes it as a name (there is no boolean type)
    True,
    /// `false` — a 5.5 keyword; 4.0 lexes it as a name
    False,
    /// `goto` — a 5.2+ keyword; 4.0 lexes it as a name
    Goto,
    /// `global` — a 5.5 keyword; 4.0 lexes it as a name
    Global,
    /// a name
    Name(String),
    /// a float, already parsed
    Number(f64),
    /// a 5.5 integer literal: no radix point, no exponent. 4.0 lexes every numeral as
    /// [`Token::Number`].
    Int(i64),
    /// a string literal's bytes (escapes resolved)
    Str(Vec<u8>),
    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `*`
    Star,
    /// `/`
    Slash,
    /// `%`
    Percent,
    /// `^`
    Caret,
    /// `#`
    Hash,
    /// `==`
    EqEq,
    /// `~=`
    Ne,
    /// `<=`
    Le,
    /// `>=`
    Ge,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `=`
    Eq,
    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `[`
    LBracket,
    /// `]`
    RBracket,
    /// `;`
    Semi,
    /// `,`
    Comma,
    /// `.`
    Dot,
    /// `..`
    Concat,
    /// `...`
    Ellipsis,
    /// `:`
    Colon,
    /// `::` — a 5.2+ label delimiter
    ColonColon,
    /// `//` — 5.3+ floor division
    SlashSlash,
    /// `&` — 5.3+ bitwise and
    Amp,
    /// `|` — 5.3+ bitwise or
    Pipe,
    /// `~` — 5.3+ bitwise exclusive or / not (4.0 only has the two-byte `~=`)
    Tilde,
    /// `<<` — 5.3+ left shift
    Shl,
    /// `>>` — 5.3+ right shift
    Shr,
    /// end of input
    Eof,
}

impl Token {
    /// The reference's spelling of a keyword or symbol, for error messages.
    pub fn spelling(&self) -> String {
        match self {
            Token::And => "and".into(),
            Token::Break => "break".into(),
            Token::Do => "do".into(),
            Token::Else => "else".into(),
            Token::Elseif => "elseif".into(),
            Token::End => "end".into(),
            Token::For => "for".into(),
            Token::Function => "function".into(),
            Token::If => "if".into(),
            Token::In => "in".into(),
            Token::Local => "local".into(),
            Token::Nil => "nil".into(),
            Token::Not => "not".into(),
            Token::Or => "or".into(),
            Token::Repeat => "repeat".into(),
            Token::Return => "return".into(),
            Token::Then => "then".into(),
            Token::Until => "until".into(),
            Token::While => "while".into(),
            Token::True => "true".into(),
            Token::False => "false".into(),
            Token::Goto => "goto".into(),
            Token::Global => "global".into(),
            Token::Name(n) => n.clone(),
            Token::Number(n) => crate::num::format_number(*n),
            Token::Int(i) => i.to_string(),
            Token::Str(s) => String::from_utf8_lossy(s).into_owned(),
            Token::Plus => "+".into(),
            Token::Minus => "-".into(),
            Token::Star => "*".into(),
            Token::Slash => "/".into(),
            Token::Percent => "%".into(),
            Token::Caret => "^".into(),
            Token::Hash => "#".into(),
            Token::EqEq => "==".into(),
            Token::Ne => "~=".into(),
            Token::Le => "<=".into(),
            Token::Ge => ">=".into(),
            Token::Lt => "<".into(),
            Token::Gt => ">".into(),
            Token::Eq => "=".into(),
            Token::LParen => "(".into(),
            Token::RParen => ")".into(),
            Token::LBrace => "{".into(),
            Token::RBrace => "}".into(),
            Token::LBracket => "[".into(),
            Token::RBracket => "]".into(),
            Token::Semi => ";".into(),
            Token::Comma => ",".into(),
            Token::Dot => ".".into(),
            Token::Concat => "..".into(),
            Token::Ellipsis => "...".into(),
            Token::Colon => ":".into(),
            Token::ColonColon => "::".into(),
            Token::SlashSlash => "//".into(),
            Token::Amp => "&".into(),
            Token::Pipe => "|".into(),
            Token::Tilde => "~".into(),
            Token::Shl => "<<".into(),
            Token::Shr => ">>".into(),
            Token::Eof => "<eof>".into(),
        }
    }

    /// Is this a name that the grammar treats as a keyword-ish token needing lookahead?
    fn keyword(text: &str, dialect: Dialect) -> Option<Token> {
        // 5.0 and 5.5 both have a boolean type: `true`/`false` are reserved words.
        if dialect != Dialect::Lua40 {
            match text {
                "true" => return Some(Token::True),
                "false" => return Some(Token::False),
                _ => {}
            }
        }
        // `goto` (5.2+) and `global` (5.5) are ordinary names in 5.0.
        if dialect == Dialect::Lua55 {
            match text {
                "goto" => return Some(Token::Goto),
                "global" => return Some(Token::Global),
                _ => {}
            }
        }
        Self::keyword40(text)
    }

    /// The Lua 4.0 reserved words. `true` and `false` are NOT among them: there is no
    /// boolean type, so they are ordinary globals that scripts define themselves (the
    /// corpus spells them TRUE / FALSE / WAHR / FALSCH as numbers).
    fn keyword40(text: &str) -> Option<Token> {
        Some(match text {
            "and" => Token::And,
            "break" => Token::Break,
            "do" => Token::Do,
            "else" => Token::Else,
            "elseif" => Token::Elseif,
            "end" => Token::End,
            // `true` and `false` are NOT reserved words in Lua 4.0: there is no boolean
            // type, so they are ordinary globals that scripts define themselves (the
            // corpus spells them TRUE / FALSE / WAHR / FALSCH as numbers).
            "for" => Token::For,
            "function" => Token::Function,
            "if" => Token::If,
            "in" => Token::In,
            "local" => Token::Local,
            "nil" => Token::Nil,
            "not" => Token::Not,
            "or" => Token::Or,
            "repeat" => Token::Repeat,
            "return" => Token::Return,
            "then" => Token::Then,
            "until" => Token::Until,
            "while" => Token::While,
            _ => return None,
        })
    }
}

/// A token with its line, ready for the parser.
#[derive(Clone, Debug)]
pub struct Lexed {
    pub token: Token,
    pub line: usize,
}

/// Which language the source speaks. [`Dialect::Lua40`] is the engine's dialect and the
/// default everywhere; [`Dialect::Lua55`] adds the 5.5 grammar and reserve words
/// (`docs/spec/LUA-55-PLAN.md`); [`Dialect::Lua50`] is the 5.x grammar as it stood in
/// Lua 5.0 (no integers, `#`, `//`, bitwise operators, labels or attributes; `...` fills
/// the implicit `arg` table; long strings nest).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dialect {
    #[default]
    Lua40,
    Lua50,
    Lua55,
}

impl Dialect {
    /// The grammar and precedence rules the 5.0 and 5.5 dialects share, as opposed to
    /// Lua 4.0 (`and`/`or` on one level, `%name` upvalues, the table `for`).
    pub fn is_5x(self) -> bool {
        matches!(self, Dialect::Lua50 | Dialect::Lua55)
    }
}

/// The marker comment the migration tool writes so a loader can pick the dialect by
/// reading one line: the file's first non-blank text.
pub const LUA55_MARKER: &str = "--!lua55";

/// The marker a host may write so a loader can pick the 5.0 dialect by reading one line,
/// exactly like [`LUA55_MARKER`]. Shipped 5.0 scripts carry no marker; a host that knows
/// the dialect calls [`crate::run50`] directly.
pub const LUA50_MARKER: &str = "--!lua50";

/// Does a source chunk ask for the 5.5 dialect? The marker is recognised only as the
/// first non-blank, non-comment content, so a script that merely *mentions* it in code
/// or in a later comment is untouched.
pub fn wants_lua55(src: &[u8]) -> bool {
    starts_with_marker(src, LUA55_MARKER)
}

/// Does a source chunk ask for the 5.0 dialect ([`LUA50_MARKER`])?
pub fn wants_lua50(src: &[u8]) -> bool {
    starts_with_marker(src, LUA50_MARKER)
}

fn starts_with_marker(src: &[u8], marker: &str) -> bool {
    let mut i = 0usize;
    while matches!(
        src.get(i),
        Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n') | Some(0x0c)
    ) {
        i += 1;
    }
    src.get(i..).unwrap_or(&[]).starts_with(marker.as_bytes())
}

/// Lex `src` (bytes; the corpus is CP1252-ish ASCII source) into tokens.
///
/// Every failure is a Lua 4.0-style syntax error carrying the line, because that is what the
/// reference reports and what the differential harness compares.
pub fn lex(src: &[u8]) -> R<Vec<Lexed>> {
    lex_as(src, Dialect::Lua40)
}

/// [`lex`], in the given dialect.
pub fn lex_as(src: &[u8], dialect: Dialect) -> R<Vec<Lexed>> {
    let mut lx = Lexer {
        src,
        pos: 0,
        line: 1,
        out: Vec::new(),
        dialect,
    };
    lx.run()?;
    Ok(lx.out)
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line: usize,
    out: Vec<Lexed>,
    dialect: Dialect,
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<u8> {
        self.src.get(self.pos.saturating_add(n)).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek();
        if let Some(b) = b {
            self.pos = self.pos.saturating_add(1);
            if b == b'\n' {
                self.line = self.line.saturating_add(1);
            }
        }
        b
    }

    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        let message: String = msg.into();
        Err(LuaError::syntax(format!("{message} at line {}", self.line)))
    }

    fn push(&mut self, token: Token) {
        self.out.push(Lexed {
            token,
            line: self.line,
        });
    }

    fn run(&mut self) -> R<()> {
        // Lua 5.0 skips a first line that starts with `#` (a `#!` interpreter line, §2.1).
        if self.dialect == Dialect::Lua50 && self.peek() == Some(b'#') {
            while let Some(b) = self.peek() {
                if b == b'\n' {
                    break;
                }
                self.bump();
            }
        }
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' | 0x0c => {
                    self.bump();
                }
                b'-' if self.peek_at(1) == Some(b'-') => self.comment()?,
                b'-' => {
                    self.bump();
                    self.push(Token::Minus);
                }
                // `%` is the upvalue sigil in 4.0, not an operator: the grammar has no
                // modulo operator, so `7 % 3` fails with "`)' expected".
                b'%' => {
                    self.bump();
                    self.push(Token::Percent);
                }
                // `#` lexes but is not an operator either: 4.0's length is `getn`, so `#t`
                // fails with "<expression> expected". Lexing it lets the parser say so.
                b'#' => {
                    self.bump();
                    self.push(Token::Hash);
                }
                b'"' | b'\'' => self.short_string(b)?,
                // 5.0 has one long-bracket form and it nests; `[=[` is not a delimiter
                // there, so it never opens a long string.
                b'[' if self.dialect == Dialect::Lua50 && self.peek_at(1) == Some(b'[') => {
                    self.long_string50()?
                }
                b'[' if self.dialect != Dialect::Lua50
                    && (self.peek_at(1) == Some(b'[')
                        || self.long_bracket_level().unwrap_or(0) > 0) =>
                {
                    self.long_string()?
                }
                b'0'..=b'9' => self.number()?,
                b'.' if self.peek_at(1).map(|c| c.is_ascii_digit()).unwrap_or(false) => {
                    self.number()?
                }
                b'.' => {
                    self.bump();
                    match self.peek() {
                        Some(b'.') => {
                            self.bump();
                            if self.peek() == Some(b'.') {
                                self.bump();
                                self.push(Token::Ellipsis);
                            } else {
                                self.push(Token::Concat);
                            }
                        }
                        _ => self.push(Token::Dot),
                    }
                }
                _ if is_name_start(b) => self.name()?,
                _ => self.operator()?,
            }
        }
        self.push(Token::Eof);
        Ok(())
    }

    /// `--` comment: line, or a long-bracketed one that may span lines.
    fn comment(&mut self) -> R<()> {
        self.bump();
        self.bump();
        // 5.0: only `--[[` opens a long comment, and that one nests. Anything else after
        // `--` (including `[=[`) is a short comment that ends with the line (§2.1).
        if self.dialect == Dialect::Lua50 {
            if self.peek() == Some(b'[') && self.peek_at(1) == Some(b'[') {
                return self.skip_long_comment50();
            }
            while let Some(b) = self.peek() {
                if b == b'\n' {
                    break;
                }
                self.bump();
            }
            return Ok(());
        }
        // A long comment opens with the same level syntax as a long string.
        let saved = self.pos;
        if self.peek() == Some(b'[') {
            if let Some(level) = self.long_bracket_level() {
                self.skip_long_bracket(level)?;
                return Ok(());
            }
        }
        let _ = saved;
        while let Some(b) = self.peek() {
            if b == b'\n' {
                break;
            }
            self.bump();
        }
        Ok(())
    }

    /// Level of a long bracket at the cursor: `[[` = 0, `[=[` = 1, … `None` when not one.
    fn long_bracket_level(&self) -> Option<usize> {
        if self.peek() != Some(b'[') {
            return None;
        }
        let mut n = 0usize;
        while self.peek_at(1 + n) == Some(b'=') {
            n = n.saturating_add(1);
        }
        if self.peek_at(1 + n) == Some(b'[') {
            Some(n)
        } else {
            None
        }
    }

    /// Skip `[level[` … `]level]` (for comments); returns nothing.
    fn skip_long_bracket(&mut self, level: usize) -> R<()> {
        for _ in 0..(2 + level) {
            self.bump();
        }
        loop {
            let Some(b) = self.peek() else {
                return self.err("unfinished long comment");
            };
            if b == 10 {
                // A newline inside the comment text is ordinary text, and it counts.
                self.bump();
                continue;
            }
            if b != 93 {
                self.bump();
                continue;
            }
            // A ] run closes the comment only at this bracket level.
            let mut n = 0usize;
            while self.peek_at(1 + n) == Some(61) {
                n = n.saturating_add(1);
            }
            if n == level && self.peek_at(1 + n) == Some(93) {
                for _ in 0..(n + 2) {
                    self.bump();
                }
                // The reference consumes the rest of the line after the closing
                // bracket, so --[[c]] z swallows the z as part of the comment; only
                // a newline or the end of input ends it.
                while let Some(b) = self.peek() {
                    if b == 10 {
                        break;
                    }
                    self.bump();
                }
                return Ok(());
            }
            self.bump();
        }
    }
    /// Skip a 5.0 long comment: `[[` … the matching `]]`, where `[[`/`]]` pairs inside
    /// nest (§2.1). The rest of the closing line is left to the lexer, unlike 4.0's.
    fn skip_long_comment50(&mut self) -> R<()> {
        self.bump();
        self.bump();
        let mut depth = 0usize;
        loop {
            let Some(b) = self.peek() else {
                return self.err("unfinished long comment");
            };
            if b == b'[' && self.peek_at(1) == Some(b'[') {
                depth = depth.saturating_add(1);
                self.bump();
                self.bump();
                continue;
            }
            if b == b']' && self.peek_at(1) == Some(b']') {
                self.bump();
                self.bump();
                if depth == 0 {
                    return Ok(());
                }
                depth -= 1;
                continue;
            }
            self.bump();
        }
    }

    fn short_string(&mut self, quote: u8) -> R<()> {
        self.bump();
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(b) = self.peek() else {
                return self.err("unfinished string");
            };
            if b == quote {
                self.bump();
                break;
            }
            match b {
                b'\n' => return self.err("unfinished string"),
                b'\\' => {
                    self.bump();
                    self.escape(&mut out)?;
                }
                _ => {
                    self.bump();
                    out.push(b);
                }
            }
        }
        self.push(Token::Str(out));
        Ok(())
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> R<()> {
        let Some(c) = self.bump() else {
            return self.err("unfinished escape");
        };
        match c {
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'v' => out.push(11),
            b'\\' => out.push(b'\\'),
            b'"' => out.push(b'"'),
            b'\'' => out.push(b'\''),
            // 5.0 escapes the brackets too; 4.0 and 5.1+ reject them.
            b'[' if self.dialect == Dialect::Lua50 => out.push(b'['),
            b']' if self.dialect == Dialect::Lua50 => out.push(b']'),
            b'\n' => out.push(b'\n'),
            // 5.1+ escapes, accepted in the 5.5 dialect only: `\xXX` (exactly two hex
            // digits), `\z` (skip the following whitespace span), `\u{XXX}` (a code
            // point below 2^31, UTF-8 encoded).
            b'x' if self.dialect == Dialect::Lua55 => {
                let hi = self.hex_digit()?;
                let lo = self.hex_digit()?;
                out.push((hi * 16 + lo) as u8);
            }
            b'z' if self.dialect == Dialect::Lua55 => {
                while matches!(
                    self.peek(),
                    Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n') | Some(0x0c)
                ) {
                    self.bump();
                }
            }
            b'u' if self.dialect == Dialect::Lua55 => {
                if self.peek() != Some(b'{') {
                    return self.err("missing `{` in \\u{xxxx}");
                }
                self.bump();
                let mut code: u32 = 0;
                let mut digits = 0usize;
                while let Some(d) = self.peek() {
                    if d.is_ascii_hexdigit() {
                        code = code.saturating_mul(16) + self.hex_digit()?;
                        digits = digits.saturating_add(1);
                        if digits > 8 {
                            return self.err("UTF-8 value too large");
                        }
                    } else {
                        break;
                    }
                }
                if digits == 0 {
                    return self.err("hexadecimal digit expected in \\u{...}");
                }
                if self.peek() != Some(b'}') {
                    return self.err("missing `}` in \\u{xxxx}");
                }
                self.bump();
                if code >= 0x8000_0000 {
                    return self.err("UTF-8 value too large");
                }
                match char::from_u32(code) {
                    Some(ch) => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    }
                    // The original UTF-8 encoding allows surrogate holes; spell those
                    // the CESU-8 way the reference does.
                    None if (0xD800..=0xDFFF).contains(&code) => {
                        out.push(0xE0 | (code >> 12) as u8);
                        out.push(0x80 | ((code >> 6) & 0x3F) as u8);
                        out.push(0x80 | (code & 0x3F) as u8);
                    }
                    None => return self.err("UTF-8 value too large"),
                }
            }
            b'0'..=b'9' => {
                // Up to three decimal digits.
                let mut n = (c - b'0') as u32;
                let mut digits = 1usize;
                while digits < 3 {
                    if let Some(d) = self.peek() {
                        if d.is_ascii_digit() {
                            let v = (d - b'0') as u32;
                            let next = n.saturating_mul(10).saturating_add(v);
                            if next > 255 {
                                break;
                            }
                            n = next;
                            digits = digits.saturating_add(1);
                            self.bump();
                            continue;
                        }
                    }
                    break;
                }
                out.push(n as u8);
            }
            _ => return self.err("invalid escape sequence"),
        }
        Ok(())
    }

    /// One hex digit of an escape sequence, consumed.
    fn hex_digit(&mut self) -> R<u32> {
        match self.peek() {
            Some(b) if b.is_ascii_hexdigit() => {
                self.bump();
                Ok((b as char).to_digit(16).unwrap_or(0))
            }
            _ => self.err("hexadecimal digit expected"),
        }
    }

    /// A 5.0 long string: `[[` … the matching `]]`, nested pairs included in the value
    /// (§2.1: "may contain nested [[ · · · ]] pairs"). No escape sequences are interpreted.
    fn long_string50(&mut self) -> R<()> {
        self.bump();
        self.bump();
        // A newline immediately after the opening `[[` is skipped.
        if self.peek() == Some(b'\r') {
            self.bump();
        }
        if self.peek() == Some(b'\n') {
            self.bump();
        }
        let mut out: Vec<u8> = Vec::new();
        let mut depth = 0usize;
        loop {
            let Some(b) = self.peek() else {
                return self.err("unfinished long string");
            };
            if b == b'[' && self.peek_at(1) == Some(b'[') {
                depth = depth.saturating_add(1);
                self.bump();
                self.bump();
                out.push(b'[');
                out.push(b'[');
                continue;
            }
            if b == b']' && self.peek_at(1) == Some(b']') {
                self.bump();
                self.bump();
                if depth == 0 {
                    break;
                }
                depth -= 1;
                out.push(b']');
                out.push(b']');
                continue;
            }
            self.bump();
            out.push(b);
        }
        self.push(Token::Str(out));
        Ok(())
    }

    fn long_string(&mut self) -> R<()> {
        let level = self.long_bracket_level().ok_or_else(|| {
            LuaError::syntax(format!(
                "invalid long string delimiter at line {}",
                self.line
            ))
        })?;
        for _ in 0..(2 + level) {
            self.bump();
        }
        // A newline immediately after the opening delimiter is skipped.
        if self.peek() == Some(b'\r') {
            self.bump();
        }
        if self.peek() == Some(b'\n') {
            self.bump();
        }
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(b) = self.peek() else {
                return self.err("unfinished long string");
            };
            if b == b']' {
                let mut n = 0usize;
                while self.peek_at(1 + n) == Some(b'=') {
                    n = n.saturating_add(1);
                }
                if n == level && self.peek_at(1 + n) == Some(b']') {
                    for _ in 0..(n + 2) {
                        self.bump();
                    }
                    break;
                }
            }
            self.bump();
            out.push(b);
        }
        self.push(Token::Str(out));
        Ok(())
    }

    fn number(&mut self) -> R<()> {
        let start = self.pos;
        // Hexadecimal literals arrive in 5.1; 5.0 lexes `0x10` as the numeral `0` and the
        // name `x10` (§2.1 lists only decimal constants).
        if self.dialect != Dialect::Lua50
            && self.peek() == Some(b'0')
            && matches!(self.peek_at(1), Some(b'x') | Some(b'X'))
        {
            self.bump();
            self.bump();
            let ds = self.pos;
            while let Some(b) = self.peek() {
                if b.is_ascii_hexdigit() || b == b'.' {
                    self.bump();
                } else {
                    break;
                }
            }
            // A hexadecimal exponent `p`/`P` with an optional sign.
            if matches!(self.peek(), Some(b'p') | Some(b'P')) {
                self.bump();
                if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                    self.bump();
                }
                while self.peek().map(|b| b.is_ascii_digit()).unwrap_or(false) {
                    self.bump();
                }
            }
            let text =
                core::str::from_utf8(self.src.get(ds..self.pos).unwrap_or(&[])).unwrap_or("");
            // 5.5 §3.1: a hex numeral with neither a radix point nor an exponent is an
            // integer, wrapping on overflow; with either, it is a float.
            if self.dialect == Dialect::Lua55
                && !text.contains('.')
                && !text.contains('p')
                && !text.contains('P')
            {
                if let Ok(i) = i64::from_str_radix(text, 16) {
                    self.push(Token::Int(i));
                    return Ok(());
                }
            }
            let value = hex_to_f64(text).ok_or_else(|| {
                LuaError::syntax(format!("malformed number at line {}", self.line))
            })?;
            self.push(Token::Number(value));
            return Ok(());
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'.' {
                self.bump();
            } else {
                break;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.bump();
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.bump();
            }
            while self.peek().map(|b| b.is_ascii_digit()).unwrap_or(false) {
                self.bump();
            }
        }
        let text = core::str::from_utf8(self.src.get(start..self.pos).unwrap_or(&[])).unwrap_or("");
        // 5.5 §3.1: a decimal numeral with neither a radix point nor an exponent is an
        // integer when it fits, a float when it overflows.
        if self.dialect == Dialect::Lua55 && !text.contains('.') && !text.contains('e') {
            if let Ok(i) = text.parse::<i64>() {
                self.push(Token::Int(i));
                return Ok(());
            }
        }
        let value = string_to_number(text.as_bytes()).ok_or_else(|| {
            LuaError::syntax(format!("malformed number '{text}' at line {}", self.line))
        })?;
        self.push(Token::Number(value));
        Ok(())
    }

    fn name(&mut self) -> R<()> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if is_name_cont(b) {
                self.bump();
            } else {
                break;
            }
        }
        let text = core::str::from_utf8(self.src.get(start..self.pos).unwrap_or(&[]))
            .unwrap_or("")
            .to_string();
        match Token::keyword(&text, self.dialect) {
            Some(t) => self.push(t),
            None => self.push(Token::Name(text)),
        }
        Ok(())
    }

    fn operator(&mut self) -> R<()> {
        // Two-byte operators first (maximal munch), then the single-byte set. A lone final
        // byte still has to lex, so the window is what exists, not what is wanted.
        let window = self.src.get(self.pos..).unwrap_or(&[]);
        let first = match window.first() {
            Some(b) => *b,
            None => return self.err("unexpected symbol"),
        };
        let second = window.get(1).copied().unwrap_or(0);
        let tok = match (first, second) {
            (b'=', b'=') => Token::EqEq,
            (b'~', b'=') => Token::Ne,
            (b'<', b'=') => Token::Le,
            (b'>', b'=') => Token::Ge,
            (b'.', b'.') => {
                if window.get(2) == Some(&b'.') {
                    self.bump();
                    self.bump();
                    self.bump();
                    self.push(Token::Ellipsis);
                    return Ok(());
                }
                self.bump();
                self.bump();
                self.push(Token::Concat);
                return Ok(());
            }
            // 5.3+ operators, lexed only in the 5.5 dialect so a 4.0 file keeps failing
            // exactly as the reference fails it.
            (b'/', b'/') if self.dialect == Dialect::Lua55 => Token::SlashSlash,
            (b'<', b'<') if self.dialect == Dialect::Lua55 => Token::Shl,
            (b'>', b'>') if self.dialect == Dialect::Lua55 => Token::Shr,
            (b':', b':') if self.dialect == Dialect::Lua55 => Token::ColonColon,
            (b'+', _) => Token::Plus,
            (b'-', _) => Token::Minus,
            (b'*', _) => Token::Star,
            (b'/', _) => Token::Slash,
            (b'%', _) => Token::Percent,
            (b'^', _) => Token::Caret,
            (b'#', _) => Token::Hash,
            (b'<', _) => Token::Lt,
            (b'>', _) => Token::Gt,
            (b'=', _) => Token::Eq,
            (b'(', _) => Token::LParen,
            (b')', _) => Token::RParen,
            (b'{', _) => Token::LBrace,
            (b'}', _) => Token::RBrace,
            (b'[', _) => Token::LBracket,
            (b']', _) => Token::RBracket,
            (b';', _) => Token::Semi,
            (b',', _) => Token::Comma,
            (b':', _) => Token::Colon,
            // A lone `~` is a 5.3+ operator; 4.0 only ever pairs it with `=`.
            (b'~', _) if self.dialect == Dialect::Lua55 => Token::Tilde,
            (b'&', _) if self.dialect == Dialect::Lua55 => Token::Amp,
            (b'|', _) if self.dialect == Dialect::Lua55 => Token::Pipe,
            _ => return self.err("unexpected symbol"),
        };
        let width = if matches!(
            tok,
            Token::EqEq
                | Token::Ne
                | Token::Le
                | Token::Ge
                | Token::Concat
                | Token::SlashSlash
                | Token::Shl
                | Token::Shr
                | Token::ColonColon
        ) {
            2
        } else {
            1
        };
        for _ in 0..width {
            self.bump();
        }
        self.push(tok);
        Ok(())
    }
}

fn is_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_name_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Hexadecimal text (`1f.8p3`) to `f64`, the reference's `strtod` behaviour for hex.
fn hex_to_f64(text: &str) -> Option<f64> {
    let (mantissa, exponent) = match text.split_once(['p', 'P']) {
        Some((m, e)) => {
            let exp: i32 = e.parse().ok()?;
            (m, exp)
        }
        None => (text, 0),
    };
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mantissa, ""),
    };
    let mut value = 0f64;
    let mut scale = 1f64;
    for c in int_part.chars() {
        let d = c.to_digit(16)?;
        value = value * 16.0 + f64::from(d);
    }
    for c in frac_part.chars() {
        let d = c.to_digit(16)?;
        scale /= 16.0;
        value += f64::from(d) * scale;
    }
    if exponent == 0 {
        Some(value)
    } else {
        Some(value * 2f64.powi(exponent))
    }
}
