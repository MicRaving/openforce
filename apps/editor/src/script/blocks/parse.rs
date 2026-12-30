// SPDX-License-Identifier: GPL-3.0-or-later
//! Lua text to the block tree: one statement at a time, with every byte accounted for.
//!
//! The tokenizer is the editor's own ([`crate::script::lexer`]), so tokens cover the input without
//! gaps and the parser never reads past it. Statements of the subset are parsed into
//! [`crate::script::blocks::model`] nodes; anything else becomes a code block holding the rest of
//! its line verbatim, which is the escape hatch decision 3 asks for.
//!
//! Every index below goes through a `get` or a checked helper, and each parser returns the token
//! after the last one it consumed, so the text between two statements is never skipped: the
//! caller records it as the next item's lead.

use super::model::{
    Args, Arm, Assign, Block, Body, Call, Expr, Field, Function, If, Item, Kind, Loop, Return, Tree,
};
use crate::script::lexer::{tokenize, Token, TokenKind};
use std::cell::Cell;

/// How deep the parser reads nested calls, table constructors and statement blocks before it
/// keeps the rest as text. Real scripts nest a few dozen levels at most; the bound is what keeps
/// a crafted mod script (~100 KB of `f(f(f(…)))` or nested `if`s) from overflowing the stack -
/// a stack overflow aborts the whole editor, not a catchable panic.
const MAX_DEPTH: usize = 256;

/// One nesting level of the parser, taken while it is in scope and given back when it drops,
/// however the parse returns.
struct Level<'a> {
    depth: &'a Cell<usize>,
}

impl Drop for Level<'_> {
    fn drop(&mut self) {
        self.depth.set(self.depth.get().saturating_sub(1));
    }
}

/// A Lua source and its tokens, parsed statement by statement.
pub struct Parser<'a> {
    src: &'a str,
    toks: Vec<Token>,
    /// The nesting levels in scope ([`MAX_DEPTH`] at most).
    depth: Cell<usize>,
}

impl<'a> Parser<'a> {
    pub fn new(src: &'a str) -> Self {
        Parser {
            src,
            toks: tokenize(src),
            depth: Cell::new(0),
        }
    }

    /// The whole source as blocks.
    pub fn chunk(&self) -> Body {
        let (body, _, _) = self.body(0, 0, &[]);
        body
    }

    // ----- token access -------------------------------------------------------------------

    /// One nesting level, or nothing at [`MAX_DEPTH`]: the caller then keeps its text as one raw
    /// value or code block instead of recursing into it.
    fn enter(&self) -> Option<Level<'_>> {
        let depth = self.depth.get();
        if depth >= MAX_DEPTH {
            return None;
        }
        self.depth.set(depth + 1);
        Some(Level { depth: &self.depth })
    }

    fn tok(&self, i: usize) -> Option<&Token> {
        self.toks.get(i)
    }

    fn kind(&self, i: usize) -> Option<TokenKind> {
        self.tok(i).map(|t| t.kind)
    }

    fn text(&self, i: usize) -> &str {
        self.tok(i).map_or("", |t| t.text(self.src))
    }

    fn start(&self, i: usize) -> usize {
        self.tok(i).map_or(self.src.len(), |t| t.start)
    }

    fn end(&self, i: usize) -> usize {
        self.tok(i).map_or(self.src.len(), |t| t.end)
    }

    fn slice(&self, from: usize, to: usize) -> String {
        self.src.get(from..to).unwrap_or("").to_string()
    }

    /// The next token at or after `i` that is neither whitespace nor a comment.
    fn code(&self, mut i: usize) -> Option<usize> {
        while let Some(t) = self.tok(i) {
            match t.kind {
                TokenKind::Whitespace | TokenKind::Comment => i += 1,
                _ => return Some(i),
            }
        }
        None
    }

    /// The last token before index `b` that is neither whitespace nor a comment.
    fn last_code(&self, mut b: usize) -> Option<usize> {
        loop {
            b = b.checked_sub(1)?;
            match self.kind(b) {
                Some(TokenKind::Whitespace) | Some(TokenKind::Comment) => continue,
                Some(_) => return Some(b),
                None => return None,
            }
        }
    }

    fn is_kw(&self, i: usize, word: &str) -> bool {
        self.kind(i) == Some(TokenKind::Keyword) && self.text(i) == word
    }

    fn is_op(&self, i: usize, op: &str) -> bool {
        self.kind(i) == Some(TokenKind::Operator) && self.text(i) == op
    }

    fn is_punct(&self, i: usize, p: &str) -> bool {
        self.kind(i) == Some(TokenKind::Punct) && self.text(i) == p
    }

    /// The index after the token that closes the bracket at `k`, or the end of the input when it
    /// is never closed.
    fn balanced(&self, k: usize) -> usize {
        let close = match self.text(k) {
            "(" => ")",
            "{" => "}",
            "[" => "]",
            _ => return k + 1,
        };
        let open = self.text(k).to_string();
        let mut depth = 0usize;
        for i in k..self.toks.len() {
            if self.kind(i) != Some(TokenKind::Punct) {
                continue;
            }
            let text = self.text(i);
            if text == open {
                depth += 1;
            } else if text == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
        }
        self.toks.len()
    }

    /// The first token at or after `from` that is `word`, at bracket depth zero.
    fn find_kw_top(&self, from: usize, word: &str, stop: &[&str]) -> Option<usize> {
        self.find_top(from, |p| {
            (self.kind(p) == Some(TokenKind::Keyword) && self.text(p) == word)
                || (self.kind(p) == Some(TokenKind::Keyword) && stop.contains(&self.text(p)))
        })
        .filter(|&i| self.is_kw(i, word))
    }

    /// The first token at or after `from` that satisfies `pred` at bracket depth zero.
    fn find_top(&self, from: usize, pred: impl Fn(usize) -> bool) -> Option<usize> {
        let mut depth = 0usize;
        let mut i = from;
        while i < self.toks.len() {
            if depth == 0 && pred(i) {
                return Some(i);
            }
            if self.kind(i) == Some(TokenKind::Punct) {
                match self.text(i) {
                    "(" | "{" | "[" => depth += 1,
                    ")" | "}" | "]" => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            i += 1;
        }
        None
    }

    /// The end of the line that holds token `j`, without its newline.
    fn line_end(&self, j: usize) -> usize {
        let from = self.start(j);
        match self.src.get(from..).and_then(|rest| rest.find('\n')) {
            Some(at) => from + at,
            None => self.src.len(),
        }
    }

    /// The token index of the first token that starts at or after byte `at`.
    fn index_at(&self, at: usize) -> usize {
        self.toks
            .iter()
            .position(|t| t.start >= at)
            .unwrap_or(self.toks.len())
    }

    // ----- bodies -------------------------------------------------------------------------

    /// Parse statements from token `i` (at byte `pos`) until a keyword in `stop` or the end of the
    /// input. Returns the body, the index of the stopping token (or the token count) and the byte
    /// where the body ends.
    fn body(&self, mut i: usize, mut pos: usize, stop: &[&str]) -> (Body, usize, usize) {
        let Some(_level) = self.enter() else {
            // Nested past anything a real script has: the rest is one code block, the escape
            // hatch, so the recursion ends here instead of on the stack.
            let end = self.src.len();
            let text = self.slice(pos, end);
            let items = if text.is_empty() {
                Vec::new()
            } else {
                vec![Item::new(String::new(), Block::code(text))]
            };
            return (
                Body {
                    items,
                    tail: String::new(),
                },
                self.toks.len(),
                end,
            );
        };
        let mut items: Vec<Item> = Vec::new();
        loop {
            let Some(j) = self.code(i) else {
                let end = self.src.len();
                let tail = self.slice(pos, end);
                return (Body { items, tail }, self.toks.len(), end);
            };
            if self.kind(j) == Some(TokenKind::Keyword) && stop.contains(&self.text(j)) {
                let end = self.start(j);
                let tail = self.slice(pos, end);
                return (Body { items, tail }, j, end);
            }
            let (block, hint, end) = self.stmt(j);
            let (next, end_byte, trailing) = self.extend_statement(hint, end);
            if next <= j || end_byte <= self.start(j) {
                // No progress: keep the whole line as a code block so the loop always ends.
                let line = self.line_end(j);
                let text = self.slice(self.start(j), line);
                let lead = self.slice(pos, self.start(j));
                items.push(Item {
                    lead,
                    block: Block::code(text),
                    trailing: String::new(),
                });
                let after = self.index_at(line);
                i = after;
                pos = line;
                continue;
            }
            let lead = self.slice(pos, self.start(j));
            items.push(Item {
                lead,
                block,
                trailing,
            });
            i = next;
            pos = end_byte;
        }
    }

    /// The next token at or after `i` that is not whitespace (a comment counts as a token here).
    fn next_non_space(&self, mut i: usize) -> Option<usize> {
        while let Some(t) = self.tok(i) {
            if t.kind == TokenKind::Whitespace {
                i += 1;
            } else {
                return Some(i);
            }
        }
        None
    }

    /// The `;` and the comment that sit on the statement's last line, as the text to keep after
    /// the statement. Returns the next token, the byte after the statement, and that text.
    fn extend_statement(&self, i: usize, end: usize) -> (usize, usize, String) {
        let mut i = i;
        let mut after = end;
        if let Some(k) = self.next_non_space(i) {
            if self.is_punct(k, ";") {
                after = self.end(k);
                i = k + 1;
            }
        }
        if let Some(k) = self.next_non_space(i) {
            let same_line = self
                .src
                .get(after..self.start(k))
                .is_some_and(|between| !between.contains('\n'));
            if self.kind(k) == Some(TokenKind::Comment) && same_line {
                after = self.end(k);
                i = k + 1;
            }
        }
        (i, after, self.slice(end, after))
    }

    // ----- statements ---------------------------------------------------------------------

    /// One statement at token `j`: the block, the token after it, and its end byte.
    fn stmt(&self, j: usize) -> (Block, usize, usize) {
        let start = self.start(j);
        let parsed = if self.kind(j) == Some(TokenKind::Keyword) {
            if self.is_kw(j, "function") {
                self.function_(j, j)
            } else if self.is_kw(j, "local") {
                match self.code(j + 1) {
                    Some(k) if self.is_kw(k, "function") => self.function_(k, j),
                    _ => self.assign(j, true),
                }
            } else if self.is_kw(j, "if") {
                self.if_(j)
            } else if self.is_kw(j, "for") || self.is_kw(j, "while") {
                self.loop_(j)
            } else if self.is_kw(j, "repeat") {
                self.repeat_(j)
            } else if self.is_kw(j, "do") {
                self.do_(j)
            } else if self.is_kw(j, "return") {
                self.return_(j)
            } else {
                None
            }
        } else if self.kind(j) == Some(TokenKind::Name) {
            if self.find_assign(j).is_some() {
                self.assign(j, false)
            } else {
                self.call_statement(j)
            }
        } else {
            None
        };
        match parsed {
            Some((kind, next, end)) if end > start => {
                let raw = self.slice(start, end);
                (Block::parsed(kind, raw), next, end)
            }
            _ => self.fallback(j),
        }
    }

    /// The rest of the line as one code block: the escape hatch, and the parser's safety net.
    fn fallback(&self, j: usize) -> (Block, usize, usize) {
        let start = self.start(j);
        let mut i = j;
        let mut end = self.end(j);
        while let Some(t) = self.tok(i) {
            if t.kind == TokenKind::Whitespace && t.text(self.src).contains('\n') {
                break;
            }
            end = t.end;
            i += 1;
        }
        (Block::code(self.slice(start, end)), i, end)
    }

    fn function_(&self, func: usize, stmt_start: usize) -> Option<(Kind, usize, usize)> {
        let paren = self.find_top(func + 1, |k| self.is_punct(k, "("))?;
        let after = self.balanced(paren);
        let close = after.checked_sub(1)?;
        let header = self.slice(self.start(stmt_start), self.end(close));
        let (body, term, _) = self.body(after, self.end(close), &["end"]);
        let (next, end) = if self.is_kw(term, "end") {
            (term + 1, self.end(term))
        } else {
            (self.toks.len(), self.src.len())
        };
        Some((Kind::Function(Function { header, body }), next, end))
    }

    fn if_(&self, j: usize) -> Option<(Kind, usize, usize)> {
        let mut arms: Vec<Arm> = Vec::new();
        let mut otherwise: Option<Body> = None;
        let mut cond_start = self.end(j);
        let mut from = j + 1;
        loop {
            let then = self.find_kw_top(from, "then", &["end", "elseif", "else"])?;
            let cond = self.slice(cond_start, self.start(then)).trim().to_string();
            let (body, term, _) = self.body(then + 1, self.end(then), &["elseif", "else", "end"]);
            arms.push(Arm { cond, body });
            if self.is_kw(term, "elseif") {
                cond_start = self.end(term);
                from = term + 1;
                continue;
            }
            if self.is_kw(term, "else") {
                let (else_body, end_term, _) = self.body(term + 1, self.end(term), &["end"]);
                otherwise = Some(else_body);
                let (next, end) = if self.is_kw(end_term, "end") {
                    (end_term + 1, self.end(end_term))
                } else {
                    (self.toks.len(), self.src.len())
                };
                return Some((Kind::If(If { arms, otherwise }), next, end));
            }
            let (next, end) = if self.is_kw(term, "end") {
                (term + 1, self.end(term))
            } else {
                (self.toks.len(), self.src.len())
            };
            return Some((Kind::If(If { arms, otherwise }), next, end));
        }
    }

    fn loop_(&self, j: usize) -> Option<(Kind, usize, usize)> {
        let do_kw = self.find_kw_top(j + 1, "do", &["end"])?;
        let header = self.slice(self.start(j), self.end(do_kw));
        let (body, term, _) = self.body(do_kw + 1, self.end(do_kw), &["end"]);
        let (next, end) = if self.is_kw(term, "end") {
            (term + 1, self.end(term))
        } else {
            (self.toks.len(), self.src.len())
        };
        Some((
            Kind::Loop(Loop {
                header,
                body,
                ending: "end".to_string(),
            }),
            next,
            end,
        ))
    }

    fn do_(&self, j: usize) -> Option<(Kind, usize, usize)> {
        let (body, term, _) = self.body(j + 1, self.end(j), &["end"]);
        let (next, end) = if self.is_kw(term, "end") {
            (term + 1, self.end(term))
        } else {
            (self.toks.len(), self.src.len())
        };
        Some((
            Kind::Loop(Loop {
                header: "do".to_string(),
                body,
                ending: "end".to_string(),
            }),
            next,
            end,
        ))
    }

    fn repeat_(&self, j: usize) -> Option<(Kind, usize, usize)> {
        let (body, term, _) = self.body(j + 1, self.end(j), &["until"]);
        if !self.is_kw(term, "until") {
            return Some((
                Kind::Loop(Loop {
                    header: "repeat".to_string(),
                    body,
                    ending: "until".to_string(),
                }),
                self.toks.len(),
                self.src.len(),
            ));
        }
        let cond_start = self.end(term);
        let after = self.scan_expr(term + 1);
        let cond_end = self
            .last_code(after)
            .filter(|&k| k > term)
            .map_or(cond_start, |k| self.end(k));
        let ending = self.slice(self.start(term), cond_end).trim().to_string();
        Some((
            Kind::Loop(Loop {
                header: "repeat".to_string(),
                body,
                ending,
            }),
            after,
            cond_end,
        ))
    }

    fn return_(&self, j: usize) -> Option<(Kind, usize, usize)> {
        let (values, next, value_end) = self.expr_list(j + 1);
        let end = if values.is_empty() {
            self.end(j)
        } else {
            value_end
        };
        Some((Kind::Return(Return { values }), next, end))
    }

    fn assign(&self, j: usize, local: bool) -> Option<(Kind, usize, usize)> {
        let scan_from = if local { j + 1 } else { j };
        let Some(eq) = self.find_assign(scan_from) else {
            if !local {
                return None;
            }
            // A declaration without a value (`local x`, `local a, b`): the names to the line end.
            let line = self.line_end(j);
            let target = self.slice(self.end(j), line).trim().to_string();
            let names_only = !target.is_empty()
                && target
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == ',' || c.is_whitespace());
            if !names_only {
                return None;
            }
            return Some((
                Kind::Assign(Assign {
                    local: true,
                    target,
                    values: Vec::new(),
                }),
                self.index_at(line),
                line,
            ));
        };
        let target_start = if local { self.end(j) } else { self.start(j) };
        let target = self.slice(target_start, self.start(eq)).trim().to_string();
        let (values, next, value_end) = self.expr_list(eq + 1);
        let end = if values.is_empty() {
            self.end(eq)
        } else {
            value_end
        };
        Some((
            Kind::Assign(Assign {
                local,
                target,
                values,
            }),
            next,
            end,
        ))
    }

    /// The index of the `=` that assigns to the names starting at `j`, if this statement is an
    /// assignment: a name, dotted and indexed suffixes, then `=`.
    fn find_assign(&self, j: usize) -> Option<usize> {
        let mut i = j;
        let first = self.code(i)?;
        if self.kind(first) != Some(TokenKind::Name) {
            return None;
        }
        i = first + 1;
        loop {
            let k = self.code(i)?;
            match (self.kind(k), self.text(k)) {
                (Some(TokenKind::Operator), "=") => return Some(k),
                (Some(TokenKind::Punct), ".") => {
                    let name = self.code(k + 1)?;
                    if self.kind(name) != Some(TokenKind::Name) {
                        return None;
                    }
                    i = name + 1;
                }
                (Some(TokenKind::Punct), ":") => {
                    let name = self.code(k + 1)?;
                    if self.kind(name) != Some(TokenKind::Name) {
                        return None;
                    }
                    i = name + 1;
                }
                (Some(TokenKind::Punct), "(") | (Some(TokenKind::Punct), "[") => {
                    i = self.balanced(k);
                }
                (Some(TokenKind::Punct), ",") => {
                    let name = self.code(k + 1)?;
                    if self.kind(name) != Some(TokenKind::Name) {
                        return None;
                    }
                    i = name + 1;
                }
                _ => return None,
            }
        }
    }

    /// A statement call: `Name{...}`, `Name(...)`, `a.b:c(...)`.
    fn call_statement(&self, j: usize) -> Option<(Kind, usize, usize)> {
        let after = self.scan_primary(j);
        let last = self.last_code(after)?;
        if last < j {
            return None;
        }
        let call = self.call_from(j, last)?;
        Some((Kind::Call(call), after, self.end(last)))
    }

    /// The call whose first token is `k` and whose last is `last`, or `None` when that range is
    /// not exactly one call.
    fn call_from(&self, k: usize, last: usize) -> Option<Call> {
        let first = self.code(k)?;
        if self.kind(first) != Some(TokenKind::Name) {
            return None;
        }
        let mut i = first + 1;
        let mut callee_end = self.end(first);
        loop {
            let c = self.code(i)?;
            match (self.kind(c), self.text(c)) {
                (Some(TokenKind::Punct), ".") | (Some(TokenKind::Punct), ":") => {
                    let name = self.code(c + 1)?;
                    if self.kind(name) != Some(TokenKind::Name) {
                        return None;
                    }
                    callee_end = self.end(name);
                    i = name + 1;
                }
                (Some(TokenKind::Punct), "[") => {
                    let after = self.balanced(c);
                    let last_in = self.last_code(after)?;
                    callee_end = self.end(last_in);
                    i = after;
                }
                (Some(TokenKind::Punct), "{") | (Some(TokenKind::Punct), "(") => {
                    let after = self.balanced(c);
                    if after != last + 1 {
                        // The call is a step of a longer callee (`a:b():c(...)`, `f(x).y = 1`):
                        // consume its arguments and keep reading the callee.
                        callee_end = self.end(after.saturating_sub(1));
                        i = after;
                        continue;
                    }
                    let target = self.slice(self.start(first), callee_end);
                    let args = if self.is_punct(c, "{") {
                        Args::Table(self.fields(c, last))
                    } else {
                        Args::Positional(self.args(c, last))
                    };
                    return Some(Call { target, args });
                }
                _ => return None,
            }
        }
    }

    // ----- table constructors and values ---------------------------------------------------

    /// The fields of the table constructor whose braces are `open` and `close`.
    fn fields(&self, open: usize, close: usize) -> Vec<Field> {
        self.segments(open, close)
            .into_iter()
            .filter_map(|(a, b)| self.field(a, b))
            .collect()
    }

    /// The positional arguments between `open` and `close`.
    fn args(&self, open: usize, close: usize) -> Vec<Expr> {
        self.segments(open, close)
            .into_iter()
            .map(|(a, b)| self.expr_node(a, b))
            .collect()
    }

    /// The token ranges between `open` and `close`, split at commas and semicolons that sit at
    /// bracket depth zero.
    fn segments(&self, open: usize, close: usize) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut start = open.saturating_add(1);
        let mut i = start;
        let mut depth = 0usize;
        while i < close && i < self.toks.len() {
            match self.text(i) {
                "," | ";" if depth == 0 && self.kind(i) == Some(TokenKind::Punct) => {
                    out.push((start, i));
                    start = i + 1;
                }
                "(" | "{" | "[" if self.kind(i) == Some(TokenKind::Punct) => depth += 1,
                ")" | "}" | "]" if self.kind(i) == Some(TokenKind::Punct) => {
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
            i += 1;
        }
        // Empty parens (`EndDefinition()`) and a trailing separator (`f(1,)`) leave a last
        // span with nothing in it: that is no argument, so it is not one here either.
        if start < close {
            out.push((start, close));
        }
        out
    }

    fn field(&self, a: usize, b: usize) -> Option<Field> {
        let first = self.code(a)?;
        if first >= b {
            return None;
        }
        // `key = value`: the `=` that follows the key, at depth zero within the segment.
        let eq = self
            .find_top(first, |k| self.is_op(k, "="))
            .filter(|&k| k < b);
        if let Some(eq) = eq {
            let key = self
                .slice(self.start(first), self.start(eq))
                .trim()
                .to_string();
            if !key.is_empty() {
                return Some(Field {
                    key: Some(key),
                    value: self.expr_node(eq + 1, b),
                });
            }
        }
        Some(Field {
            key: None,
            value: self.expr_node(a, b),
        })
    }

    /// The value in token range `a..b`: a nested call or table when the range is exactly one, a
    /// code-preserving raw value otherwise.
    fn expr_node(&self, a: usize, b: usize) -> Expr {
        let Some(first) = self.code(a).filter(|&k| k < b) else {
            return Expr::Raw(String::new());
        };
        let Some(last) = self.last_code(b) else {
            return Expr::Raw(String::new());
        };
        let text = self.slice(self.start(first), self.end(last));
        let Some(_level) = self.enter() else {
            // Nested past anything a real script has: the range is kept as one raw value.
            return Expr::Raw(text.trim().to_string());
        };
        if self.is_punct(first, "{") && self.balanced(first) == last + 1 {
            return Expr::List(self.fields(first, last));
        }
        if let Some(call) = self.call_from(first, last) {
            return Expr::Call(Box::new(call));
        }
        Expr::Raw(text.trim().to_string())
    }

    fn expr_list(&self, from: usize) -> (Vec<Expr>, usize, usize) {
        let mut values: Vec<Expr> = Vec::new();
        let mut i = from;
        let mut end = 0usize;
        while let Some(k) = self.code(i) {
            if !self.starts_expr(k) {
                break;
            }
            let after = self.scan_expr(k);
            if after <= k {
                break;
            }
            values.push(self.expr_node(k, after));
            if let Some(last) = self.last_code(after) {
                end = self.end(last);
            }
            i = after;
            match self.code(i) {
                Some(c) if self.is_punct(c, ",") => i = c + 1,
                _ => break,
            }
        }
        (values, i, end)
    }

    /// Whether the token at `k` can start a value.
    fn starts_expr(&self, k: usize) -> bool {
        match self.kind(k) {
            Some(TokenKind::Number)
            | Some(TokenKind::String)
            | Some(TokenKind::Name)
            | Some(TokenKind::Unknown) => true,
            Some(TokenKind::Keyword) => {
                matches!(self.text(k), "nil" | "true" | "false" | "not" | "function")
            }
            Some(TokenKind::Operator) => matches!(self.text(k), "-" | "#" | "~"),
            Some(TokenKind::Punct) => matches!(self.text(k), "(" | "{" | "..."),
            _ => false,
        }
    }

    // ----- expression scanning -------------------------------------------------------------

    /// The index after the expression that starts at `i`, operators included.
    fn scan_expr(&self, i: usize) -> usize {
        let mut i = self.scan_unary(i);
        loop {
            let Some(k) = self.code(i) else { return i };
            let binary = match self.kind(k) {
                Some(TokenKind::Operator) => matches!(
                    self.text(k),
                    "+" | "-"
                        | "*"
                        | "/"
                        | "%"
                        | "^"
                        | ".."
                        | "=="
                        | "~="
                        | "<"
                        | "<="
                        | ">"
                        | ">="
                ),
                Some(TokenKind::Keyword) => matches!(self.text(k), "and" | "or"),
                _ => false,
            };
            if !binary {
                return i;
            }
            let after = self.scan_unary(k + 1);
            if after <= k {
                return i;
            }
            i = after;
        }
    }

    fn scan_unary(&self, i: usize) -> usize {
        // A loop, not a recursion: a long run of unary operators (`----…x`) is one value.
        let mut i = i;
        loop {
            let Some(k) = self.code(i) else {
                return self.toks.len();
            };
            if self.kind(k) == Some(TokenKind::Operator) && matches!(self.text(k), "-" | "#" | "~")
            {
                i = k + 1;
                continue;
            }
            if self.is_kw(k, "not") {
                i = k + 1;
                continue;
            }
            return self.scan_primary(k);
        }
    }

    fn scan_primary(&self, k: usize) -> usize {
        match self.kind(k) {
            Some(TokenKind::Number) | Some(TokenKind::String) | Some(TokenKind::Unknown) => k + 1,
            Some(TokenKind::Punct) => match self.text(k) {
                "..." => k + 1,
                "(" | "{" => self.balanced(k),
                _ => k + 1,
            },
            Some(TokenKind::Keyword) => match self.text(k) {
                "nil" | "true" | "false" => k + 1,
                "function" => self.function_literal_end(k),
                _ => k + 1,
            },
            Some(TokenKind::Name) => self.scan_suffix(k + 1),
            _ => k + 1,
        }
    }

    /// The index after a name and its suffixes: `.name`, `[expr]`, `:method`, calls, and the
    /// string form of a call.
    fn scan_suffix(&self, mut i: usize) -> usize {
        loop {
            let Some(k) = self.code(i) else { return i };
            match (self.kind(k), self.text(k)) {
                (Some(TokenKind::Punct), ".") => {
                    let Some(name) = self.code(k + 1) else {
                        return i;
                    };
                    i = name + 1;
                }
                (Some(TokenKind::Punct), ":") => {
                    let Some(name) = self.code(k + 1) else {
                        return i;
                    };
                    i = name + 1;
                    if let Some(c) = self.code(i) {
                        if self.is_punct(c, "(") || self.is_punct(c, "{") {
                            i = self.balanced(c);
                        }
                    }
                }
                (Some(TokenKind::Punct), "[") => i = self.balanced(k),
                (Some(TokenKind::Punct), "(") | (Some(TokenKind::Punct), "{") => {
                    i = self.balanced(k);
                }
                (Some(TokenKind::String), _) => i = k + 1,
                _ => return i,
            }
        }
    }

    /// The index after the `end` of the function literal that starts at `k`.
    fn function_literal_end(&self, k: usize) -> usize {
        let Some(paren) = self.find_top(k + 1, |i| self.is_punct(i, "(")) else {
            return k + 1;
        };
        let after = self.balanced(paren);
        let mut depth = 1i32;
        // A `do` that closes a `for`/`while` header does not open a block of its own.
        let mut pending_do = false;
        let mut i = after;
        while let Some(t) = self.code(i) {
            match self.text(t) {
                "for" | "while" => {
                    pending_do = true;
                    depth += 1;
                }
                "do" => {
                    if pending_do {
                        pending_do = false;
                    } else {
                        depth += 1;
                    }
                }
                "function" | "if" | "repeat" => depth += 1,
                "end" | "until" => {
                    depth -= 1;
                    if depth == 0 {
                        return t + 1;
                    }
                }
                _ => {}
            }
            i = t + 1;
        }
        self.toks.len()
    }
}

/// Parse `src` into a tree (the entry [`Tree::parse`] uses).
pub fn parse(src: &str) -> Tree {
    Tree::parse(src)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::script::blocks::model::Block;

    fn tree(src: &str) -> Tree {
        Tree::parse(src)
    }

    fn kinds(tree: &Tree) -> Vec<&'static str> {
        tree.body.items.iter().map(|i| i.block.label()).collect()
    }

    #[test]
    fn a_state_machine_script_parses_into_calls_and_fields() {
        let src = r#"-- the state machine
function CreateStateMachine(_Type, _NpcId)

BeginDefinition(_Type, _NpcId)

OnOneTimeEvent
{
Conditions = { QuestState{QuestId = 90, State = StateActive} },
Actions = { SetNpcFlagTrue{Name = "HasMainquest"} },
}

EndDefinition()

end
"#;
        let tree = tree(src);
        assert_eq!(kinds(&tree), vec!["function"]);
        assert_eq!(tree.print(), src);
        let census = tree.census();
        assert_eq!(census.functions, 1);
        assert_eq!(census.code, 0);
        // The body is three calls.
        let Kind::Function(f) = &tree.body.items[0].block.kind else {
            panic!("not a function");
        };
        assert_eq!(
            f.body
                .items
                .iter()
                .map(|i| i.block.label())
                .collect::<Vec<_>>(),
            vec!["call", "call", "call"]
        );
        // The event's table has two fields, each holding a list.
        let Kind::Call(event) = &f.body.items[1].block.kind else {
            panic!("not a call");
        };
        assert_eq!(event.target, "OnOneTimeEvent");
        let Args::Table(fields) = &event.args else {
            panic!("not a table call");
        };
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].key.as_deref(), Some("Conditions"));
        let Expr::List(items) = &fields[0].value else {
            panic!("not a list");
        };
        assert_eq!(items.len(), 1);
        let Expr::Call(condition) = &items[0].value else {
            panic!("not a nested call");
        };
        assert_eq!(condition.target, "QuestState");
    }

    #[test]
    fn comments_and_blank_lines_stay_where_they_were() {
        let src = "-- one\n\nFoo{}\n\n-- two\nBar(1) -- trailing\n";
        assert_eq!(tree(src).print(), src);
        let t = tree(src);
        assert_eq!(kinds(&t), vec!["call", "call"]);
        assert_eq!(t.body.items[0].lead, "-- one\n\n");
        // The trailing comment is kept after the statement, so an edit to it cannot lose it.
        assert_eq!(t.body.items[1].trailing, " -- trailing");
        // And the statement itself is the call, nothing more.
        assert_eq!(t.body.items[1].block.raw(), Some("Bar(1)"));
    }

    #[test]
    fn assignment_if_loops_and_return_are_blocks() {
        let src = "local x = 1\nif x then\n  y = 2\nelseif z then\n  y = 3\nelse\n  y = 4\nend\nfor i = 1, 3 do\n  f(i)\nend\nwhile x do\n  x = x - 1\nend\nrepeat\n  x = x + 1\nuntil x > 10\nreturn x\n";
        let t = tree(src);
        assert_eq!(t.print(), src);
        assert_eq!(
            kinds(&t),
            vec!["set", "if", "loop", "loop", "loop", "return"]
        );
        let census = t.census();
        assert_eq!(census.code, 0);
        assert_eq!(census.ifs, 1);
        assert_eq!(census.loops, 3);
        assert_eq!(census.assigns, 6);
        let Kind::If(cond) = &t.body.items[1].block.kind else {
            panic!("not an if");
        };
        assert_eq!(cond.arms.len(), 2);
        assert!(cond.otherwise.is_some());
        let Kind::Loop(rep) = &t.body.items[4].block.kind else {
            panic!("not a loop");
        };
        assert_eq!(rep.ending, "until x > 10");
    }

    #[test]
    fn a_statement_outside_the_subset_is_a_code_block() {
        let src = "break\n%job_table\n";
        let t = tree(src);
        assert_eq!(t.print(), src);
        assert_eq!(kinds(&t), vec!["code", "code"]);
        assert!(t.census().code == 2);
    }

    #[test]
    fn declarations_without_a_value_and_multi_target_assignments_are_blocks() {
        let src = "local trail\nlocal a, b\nLookX, LookY, LookZ = 0, 0, 0\n";
        let t = tree(src);
        assert_eq!(t.print(), src);
        assert_eq!(kinds(&t), vec!["set", "set", "set"]);
        let Kind::Assign(first) = &t.body.items[0].block.kind else {
            panic!("not an assignment");
        };
        assert_eq!(first.target, "trail");
        assert!(first.values.is_empty());
        let Kind::Assign(third) = &t.body.items[2].block.kind else {
            panic!("not an assignment");
        };
        assert_eq!(third.target, "LookX, LookY, LookZ");
        assert_eq!(third.values.len(), 3);
    }

    #[test]
    fn a_chained_call_keeps_its_whole_callee() {
        let src = "Application:GetAppMenu():ScreenShot()\nlb:Items():LoadFileList(a, b)\ntolua.cast(x, \"C\"):SetCaption(\"t\")\n";
        let t = tree(src);
        assert_eq!(t.print(), src);
        assert_eq!(kinds(&t), vec!["call", "call", "call"]);
        let Kind::Call(first) = &t.body.items[0].block.kind else {
            panic!("not a call");
        };
        assert_eq!(first.target, "Application:GetAppMenu():ScreenShot");
        let Kind::Call(second) = &t.body.items[1].block.kind else {
            panic!("not a call");
        };
        assert_eq!(second.target, "lb:Items():LoadFileList");
        // An edit re-reads the whole callee, not just its first step.
        let mut edited = t;
        let Kind::Call(call) = &mut edited.body.items[0].block.kind else {
            panic!("not a call");
        };
        call.target.push_str("Now");
        edited.body.items[0].block.forget_raw();
        assert!(edited
            .print()
            .starts_with("Application:GetAppMenu():ScreenShotNow()"));
    }

    #[test]
    fn dotted_targets_and_method_calls_are_calls() {
        let src = "string.format(\"%d\", 1)\nfigure:GetHealth()\n";
        let t = tree(src);
        assert_eq!(t.print(), src);
        let Kind::Call(first) = &t.body.items[0].block.kind else {
            panic!("not a call");
        };
        assert_eq!(first.target, "string.format");
        let Kind::Call(second) = &t.body.items[1].block.kind else {
            panic!("not a call");
        };
        assert_eq!(second.target, "figure:GetHealth");
    }

    #[test]
    fn an_edit_relays_only_the_block_it_reached() {
        let src = "A{ X = 1 }\nB{ Y = 2 }\n";
        let mut t = tree(src);
        let Kind::Call(first) = &mut t.body.items[0].block.kind else {
            panic!("not a call");
        };
        let Args::Table(fields) = &mut first.args else {
            panic!("not a table");
        };
        fields[0].value = Expr::Raw("7".to_string());
        t.body.items[0].block.forget_raw();
        let printed = t.print();
        assert!(printed.contains("A{X = 7}"), "{printed}");
        assert!(
            printed.ends_with("B{ Y = 2 }\n"),
            "the other block changed: {printed}"
        );
        // And the edit re-parses with the new value.
        let again = tree(&printed);
        let Kind::Call(call) = &again.body.items[0].block.kind else {
            panic!("not a call");
        };
        let Args::Table(fields) = &call.args else {
            panic!("not a table");
        };
        assert_eq!(fields[0].value, Expr::Raw("7".to_string()));
    }

    #[test]
    fn a_block_added_to_a_body_prints_and_reparses() {
        let src = "function f()\n    A{}\nend\n";
        let mut t = tree(src);
        let Kind::Function(f) = &mut t.body.items[0].block.kind else {
            panic!("not a function");
        };
        let lead = f.body.lead_for_new("    ");
        f.body.items.push(Item::new(
            lead,
            Block::new(Kind::Call(Call {
                target: "QuestState".to_string(),
                args: Args::Table(vec![Field {
                    key: Some("QuestId".to_string()),
                    value: Expr::Raw("90".to_string()),
                }]),
            })),
        ));
        t.body.items[0].block.forget_raw();
        let printed = t.print();
        assert!(
            crate::script::check::check("t.lua", &printed).is_empty(),
            "{printed}"
        );
        let again = tree(&printed);
        let Kind::Function(f) = &again.body.items[0].block.kind else {
            panic!("not a function");
        };
        assert_eq!(f.body.items.len(), 2);
        assert_eq!(again.census().code, 0);
    }

    #[test]
    fn odd_text_never_panics_and_always_prints_back() {
        for src in [
            "",
            "end",
            "if",
            "if then",
            "function",
            "function (",
            "for do",
            "repeat",
            "until",
            "local",
            "local x =",
            "x =",
            "a{",
            "a{,",
            "a{}",
            "a()()",
            "a.b[1].c = 2",
            "[[ x ]]",
            "--[[ open",
            "\"unterminated",
            "é",
            "\u{0}",
            "x = function(a) return a end",
            "f(function() end)",
            "for i in pairs(t) do end",
            "a = { 1, { 2, 3 }, f{} }",
        ] {
            let t = tree(src);
            assert_eq!(t.print(), src, "printed text differs for {src:?}");
        }
    }

    /// A script nested far deeper than any real one is kept as text, never read by a recursion
    /// that could overflow the stack. The editor opens untrusted mod scripts, and a stack
    /// overflow aborts the whole editor - every staged edit gone - it is not a catchable panic.
    /// The thread's small stack makes the overflow certain on the unbounded code.
    #[test]
    fn a_deeply_nested_script_degrades_instead_of_overflowing() {
        fn parse_on_a_small_stack(src: String) {
            std::thread::Builder::new()
                .stack_size(1 << 20)
                .spawn(move || {
                    let tree = Parser::new(&src).chunk();
                    assert!(!tree.items.is_empty(), "the text comes back as blocks");
                })
                .expect("thread")
                .join()
                .expect("the parser returns");
        }
        parse_on_a_small_stack(format!("{}{}", "f(".repeat(100_000), ")".repeat(100_000)));
        parse_on_a_small_stack(format!(
            "x = {}{}",
            "{".repeat(100_000),
            "}".repeat(100_000)
        ));
        parse_on_a_small_stack(format!(
            "{}x{}",
            "if x then ".repeat(10_000),
            " end".repeat(10_000)
        ));
    }

    #[test]
    fn signatures_list_the_scripts_own_calls() {
        let src = "OnOneTimeEvent{Conditions = {}, Actions = {}}\nOnOneTimeEvent{}\nQuestState{QuestId = 1}\n";
        let t = tree(src);
        let sigs = t.signatures();
        assert_eq!(sigs[0].name, "OnOneTimeEvent");
        assert_eq!(sigs[0].count, 2);
        assert_eq!(sigs[0].keys, vec!["Conditions", "Actions"]);
        assert!(sigs.iter().any(|s| s.name == "QuestState"));
    }

    /// The shipped scripts of the corpus: the text `.lua` files under it (a compiled chunk starts
    /// with ESC). `modding/` (the unpacked tree's second copy of the same scripts) and `Editor/`
    /// (the editor's own Lua) are skipped, so the shipped scripts are read once. Empty when no
    /// corpus is set, so the test skips on a machine without the game data.
    fn shipped_scripts() -> (std::path::PathBuf, Vec<(std::path::PathBuf, String)>) {
        let root = ["SPELLFORCE_LUA", "SPELLFORCE_CORPUS"]
            .iter()
            .find_map(|key| {
                std::env::var_os(key)
                    .filter(|v| !v.is_empty())
                    .map(std::path::PathBuf::from)
                    .filter(|p| p.is_dir())
            });
        let Some(root) = root else {
            return (std::path::PathBuf::new(), Vec::new());
        };
        let script_root = root.join("script");
        let mut found: Vec<std::path::PathBuf> = Vec::new();
        let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(root.clone(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if depth < 4 && name != "modding" && name != "Editor" {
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
        let mut scripts = Vec::new();
        for path in found {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bytes.first() == Some(&0x1b) {
                continue;
            }
            if let Ok(text) = String::from_utf8(bytes) {
                scripts.push((path, text));
            }
        }
        (script_root, scripts)
    }

    #[test]
    fn every_shipped_script_prints_back_byte_for_byte() {
        let (script_root, scripts) = shipped_scripts();
        if scripts.is_empty() {
            println!("skip: the Lua corpus is absent (set SPELLFORCE_LUA or SPELLFORCE_CORPUS)");
            return;
        }
        let mut files = 0usize;
        let mut platform = 0usize;
        let mut all_blocks = 0usize;
        let mut bytes = 0usize;
        let mut total = super::super::model::Census::default();
        for (path, text) in &scripts {
            let t = tree(text);
            assert_eq!(
                &t.print(),
                text,
                "{} does not print back unchanged",
                path.display()
            );
            let census = t.census();
            files += 1;
            bytes += text.len();
            if census.is_all_blocks() {
                all_blocks += 1;
            } else {
                println!(
                    "mixed: {} ({} code block{})",
                    path.strip_prefix(&script_root).unwrap_or(path).display(),
                    census.code,
                    crate::ui::widgets::plural_suffix(census.code)
                );
            }
            // A terminator that ended up as a code block means a block was closed too early and
            // the next one swallowed text; that would not show in the printed text, so it is
            // checked here.
            for text in t.code_texts() {
                let lone = text.trim();
                println!(
                    "    code: {}",
                    lone.lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(90)
                        .collect::<String>()
                );
                assert!(
                    !matches!(lone, "end" | "else" | "elseif" | "until"),
                    "{}: a terminator ('{lone}') fell out of its block",
                    path.display()
                );
            }
            if path.parent() == Some(script_root.as_path()) {
                platform += 1;
            }
            total.functions += census.functions;
            total.ifs += census.ifs;
            total.loops += census.loops;
            total.assigns += census.assigns;
            total.returns += census.returns;
            total.calls += census.calls;
            total.code += census.code;
        }
        println!(
            "{files} shipped scripts ({platform} platform-level, {} bytes) print back unchanged; \
             {all_blocks} are 100% blocks, {} mixed; blocks: {} function, {} if, {} loop, {} set, \
             {} return, {} call, {} code",
            bytes,
            files - all_blocks,
            total.functions,
            total.ifs,
            total.loops,
            total.assigns,
            total.returns,
            total.calls,
            total.code
        );
        assert!(files > 1000, "the corpus walk found only {files} scripts");
        // The subset is chosen to cover the shipped scripts: nearly all of them are blocks.
        let share = all_blocks * 100 / files.max(1);
        assert!(
            share >= 99,
            "only {share}% of the shipped scripts parse fully into blocks"
        );
    }
}
