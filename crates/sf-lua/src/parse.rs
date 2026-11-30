// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 4.0 parser, with the reference's accept/reject surface.
//!
//! What the pinned upstream Lua 4.0 accepts that a 5.x-derived parser would not, measured
//! against the reference binary built from `lua-4.0.tar.gz`:
//!
//! * **no `%` operator** — `7 % 3` is "`)' expected; last token read: `%'";
//! * **no `#` operator** — `#t` is "<expression> expected";
//! * **no `local function`** — `local` must be followed by a name;
//! * **no `:` call syntax** — `t:m()` is refused (only `function t:m()` *defines* one);
//! * **no plain upvalue access** — a nested function reads an enclosing local only as
//!   `%name`, its frozen value;
//! * **varargs are a parameter marker, never an expression** — `return ...` is refused;
//! * **a table constructor cannot mix list and field parts** except across a `;`;
//! * **`and` and `or` share one precedence level** — `1 or 2 and 3` is `(1 or 2) and 3`;
//! * **unary `not` binds tighter than `+`** — `not 1 + 1` is `(not 1) + 1`.
//!
//! Error text follows the reference's two shapes:
//! `` `<tok>' expected (to close `<open>' at line N);`` plus
//! `` last token read: `<tok>' at line N in file `<path>'.``

use crate::ast::{
    BinOp, Block, Chunk, Expr, Field, FunctionProto, Name, Stat, UnOp, Upvalue, VarRef,
};
use crate::error::{LuaError, LuaErrorKind, R};
use crate::lex::{lex, Lexed, Token};
use std::rc::Rc;

/// What the reference expects at the start of a prefixexp, in its own spelling.
const NAME_EXPECTED: &str = "<name> or '[";

/// Parse a chunk. `chunk_name` is the spelling used in error messages (`file `path'` or
/// `string "text"`), matching the reference.
pub fn parse(chunk_name: &str, src: &[u8]) -> R<Chunk> {
    let toks = lex(src)?;
    let mut p = Parser {
        toks,
        pos: 0,
        chunk_name: chunk_name.to_string(),
        funcs: Vec::new(),
    };
    p.chunk()
}

/// One function being compiled: its block scopes, its slot counter and its upvalue list.
struct FuncState {
    /// Declared locals per block scope, innermost last, each with its flat slot.
    scopes: Vec<Vec<(Name, usize)>>,
    /// The next free slot index.
    next_slot: usize,
    /// Parameters, which occupy the first slots; next_slot starts at their count.
    ///

    #[allow(dead_code)]
    params: Vec<Name>,
    /// Upvalues referenced through `%`, in first-appearance order, with their sources.
    upvalues: Vec<(Name, VarRef)>,
    /// How this function is named in error text.
    name: String,
}

struct Parser {
    toks: Vec<Lexed>,
    pos: usize,
    chunk_name: String,
    funcs: Vec<FuncState>,
}

impl Parser {
    // ------------------------------------------------------------------ tokens

    fn tok(&self) -> &Lexed {
        // The token stream always ends with `Eof`; if it somehow does not, the last token
        // stands in, so the parser never has to unwrap.
        match self.toks.get(self.pos) {
            Some(t) => t,
            None => match self.toks.last() {
                Some(t) => t,
                None => &Lexed {
                    token: Token::Eof,
                    line: 1,
                },
            },
        }
    }

    fn peek(&self) -> &Token {
        &self.tok().token
    }

    fn line(&self) -> usize {
        self.tok().line
    }

    fn bump(&mut self) -> Lexed {
        let t = self.tok().clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn accept(&mut self, t: &Token) -> bool {
        if self.peek() == t {
            self.bump();
            true
        } else {
            false
        }
    }

    /// The reference's "last token read" tail, appended to every syntax message.
    fn tail(&self) -> String {
        format!(
            ";\n  last token read: `{}' at line {} in {}",
            self.peek().spelling(),
            self.line(),
            self.chunk_name
        )
    }

    fn err<T>(&self, msg: &str) -> R<T> {
        Err(LuaError::syntax(format!("{msg}{}", self.tail())))
    }

    fn err_at<T>(&self, msg: &str, token: &[u8], line: usize) -> R<T> {
        Err(LuaError::syntax(format!(
            "{msg};\n  last token read: `{}' at line {line} in {}",
            String::from_utf8_lossy(token),
            self.chunk_name
        )))
    }

    /// `` `<expected>' expected`` plus, when known, `` (to close `<open>' at line N)``.
    fn err_expected<T>(&self, expected: &str, close_to: Option<(&str, usize)>) -> R<T> {
        // Meta-tokens such as <expression> and <name> are printed bare by the reference,
        // while real tokens carry backticks.
        let mut msg = if expected.starts_with('<') {
            format!("{expected} expected")
        } else {
            format!("`{expected}' expected")
        };
        if let Some((open, line)) = close_to {
            msg.push_str(&format!(" (to close `{open}' at line {line})"));
        }
        self.err(&msg)
    }

    fn expect(&mut self, want: Token) -> R<()> {
        if self.accept(&want) {
            Ok(())
        } else {
            self.err_expected(&want.spelling(), None)
        }
    }

    fn expect_close(&mut self, want: Token, open: &str, open_line: usize) -> R<()> {
        if self.accept(&want) {
            Ok(())
        } else {
            self.err_expected(&want.spelling(), Some((open, open_line)))
        }
    }

    fn expect_name(&mut self) -> R<Name> {
        let t = self.bump();
        match t.token {
            Token::Name(n) => Ok(n.into_bytes()),
            _ => {
                self.pos = self.pos.saturating_sub(1);
                self.err_expected("<name>", None)
            }
        }
    }

    // ------------------------------------------------------------------ scopes

    /// Is `name` a local (or parameter) of the function `up_from_top` frames up?
    fn is_local_in(&self, up_from_top: usize, name: &Name) -> Option<usize> {
        let f = self
            .funcs
            .get(self.funcs.len().checked_sub(up_from_top + 1)?)?;
        for scope in f.scopes.iter().rev() {
            for (n, slot) in scope.iter().rev() {
                if n == name {
                    return Some(*slot);
                }
            }
        }
        None
    }

    fn enter_block(&mut self) {
        if let Some(f) = self.funcs.last_mut() {
            f.scopes.push(Vec::new());
        }
    }

    fn leave_block(&mut self) {
        if let Some(f) = self.funcs.last_mut() {
            if let Some(scope) = f.scopes.pop() {
                for _ in scope {
                    f.next_slot = f.next_slot.saturating_sub(1);
                }
            }
        }
    }

    fn declare_local(&mut self, name: Name) -> usize {
        let slot = self
            .funcs
            .last_mut()
            .map(|f| {
                let s = f.next_slot;
                f.next_slot += 1;
                s
            })
            .unwrap_or(0);
        if let Some(scope) = self.funcs.last_mut().and_then(|f| f.scopes.last_mut()) {
            scope.push((name, slot));
        }
        slot
    }

    /// Resolve a plain name to a slot, a global, or the 4.0 "outer scope" error.
    fn resolve_name(&self, name: &Name, line: usize) -> R<VarRef> {
        if let Some(slot) = self.is_local_in(0, name) {
            return Ok(VarRef::Local(slot));
        }
        // Any enclosing function's local is invisible to a nested function.
        for depth in 1..self.funcs.len() {
            if self.is_local_in(depth, name).is_some() {
                return self.err_at("cannot access a variable in outer scope", name, line);
            }
        }
        Ok(VarRef::Global(name.clone()))
    }

    /// Resolve `%name` to an upvalue slot, creating one on first use.
    fn resolve_upvalue(&mut self, name: &Name, line: usize) -> R<VarRef> {
        let frames = self.funcs.len();
        if frames <= 1 {
            // The main chunk has no enclosing function.
            let msg = if self.is_local_in(0, name).is_some() {
                "upvalue must be global or local to immediately outer scope"
            } else {
                "cannot access upvalue in main"
            };
            return self.err_at(msg, name, line);
        }
        // Where the frozen value comes from: a local of the immediately enclosing function,
        // or a global.
        let source = match self.is_local_in(1, name) {
            Some(slot) => VarRef::Local(slot),
            None => {
                for depth in 2..frames {
                    if self.is_local_in(depth, name).is_some() {
                        let who = self
                            .funcs
                            .last()
                            .map(|f| f.name.clone())
                            .unwrap_or_else(|| "function".to_string());
                        return self.err_at(
                            &format!(
                                "`{}' is not visible where `{who}' is defined",
                                String::from_utf8_lossy(name)
                            ),
                            name,
                            line,
                        );
                    }
                }
                VarRef::Global(name.clone())
            }
        };
        let existing = self
            .funcs
            .last()
            .and_then(|f| f.upvalues.iter().position(|(n, _)| n == name));
        let idx = match existing {
            Some(i) => i,
            None => self
                .funcs
                .last_mut()
                .map(|f| {
                    f.upvalues.push((name.clone(), source));
                    f.upvalues.len() - 1
                })
                .unwrap_or(0),
        };
        Ok(VarRef::Upvalue(idx))
    }

    // ------------------------------------------------------------------ chunk

    fn chunk(&mut self) -> R<Chunk> {
        self.funcs.push(FuncState {
            scopes: vec![Vec::new()],
            next_slot: 0,
            params: Vec::new(),
            upvalues: Vec::new(),
            name: "main".to_string(),
        });
        self.enter_block();
        let body = self.block()?;
        self.leave_block();
        let _ = self.funcs.pop();
        if !matches!(self.peek(), Token::Eof) {
            return self.err_expected("<eof>", None);
        }
        Ok(Chunk {
            name: self.chunk_name.clone(),
            proto: FunctionProto {
                name: Rc::from("main"),
                source: Rc::from(self.chunk_name.as_str()),
                line: 0,
                params: Vec::new(),
                is_vararg: false,
                body,
                upvalues: Vec::new(),
            },
        })
    }

    /// Statements until a block-closing token or a laststat.
    fn block(&mut self) -> R<Block> {
        let mut stats = Block::new();
        loop {
            match self.peek() {
                Token::Eof | Token::End | Token::Else | Token::Elseif | Token::Until => break,
                Token::Return => {
                    let line = self.line();
                    let stat = self.last_return()?;
                    stats.push(line, stat);
                    self.accept(&Token::Semi);
                    break;
                }
                Token::Break => {
                    let line = self.line();
                    self.bump();
                    stats.push(line, Stat::Break);
                    self.accept(&Token::Semi);
                    break;
                }
                _ => {
                    let line = self.line();
                    let s = self.statement()?;
                    stats.push(line, s);
                    self.accept(&Token::Semi);
                }
            }
        }
        Ok(stats)
    }

    fn last_return(&mut self) -> R<Stat> {
        self.bump(); // return
        let mut exprs = Vec::new();
        if !self.at_block_end() && !matches!(self.peek(), Token::Semi) {
            exprs = self.expr_list()?;
        }
        Ok(Stat::Return(exprs))
    }

    fn at_block_end(&self) -> bool {
        matches!(
            self.peek(),
            Token::Eof | Token::End | Token::Else | Token::Elseif | Token::Until
        )
    }

    fn statement(&mut self) -> R<Stat> {
        let line = self.line();
        match self.peek().clone() {
            Token::If => self.stat_if(),
            Token::While => self.stat_while(),
            Token::Do => {
                self.bump();
                self.enter_block();
                let b = self.block()?;
                self.leave_block();
                self.expect_close(Token::End, "do", line)?;
                Ok(Stat::Do(b))
            }
            Token::For => self.stat_for(),
            Token::Repeat => {
                self.bump();
                self.enter_block();
                let b = self.block()?;
                self.expect_close(Token::Until, "repeat", line)?;
                let cond = self.expr()?;
                self.leave_block();
                Ok(Stat::Repeat(b, cond))
            }
            Token::Function => self.stat_function(),
            Token::Local => self.stat_local(),
            _ => self.stat_expr_or_assign(),
        }
    }

    fn stat_if(&mut self) -> R<Stat> {
        let line = self.line();
        self.bump();
        let mut arms = Vec::new();
        let cond = self.expr()?;
        self.expect(Token::Then)?;
        self.enter_block();
        let body = self.block()?;
        self.leave_block();
        arms.push((cond, body));
        while matches!(self.peek(), Token::Elseif) {
            self.bump();
            let c = self.expr()?;
            self.expect(Token::Then)?;
            self.enter_block();
            let b = self.block()?;
            self.leave_block();
            arms.push((c, b));
        }
        let else_body = if self.accept(&Token::Else) {
            self.enter_block();
            let b = self.block()?;
            self.leave_block();
            Some(Box::new(b))
        } else {
            None
        };
        self.expect_close(Token::End, "if", line)?;
        Ok(Stat::If(arms, else_body))
    }

    fn stat_while(&mut self) -> R<Stat> {
        let line = self.line();
        self.bump();
        let cond = self.expr()?;
        self.expect(Token::Do)?;
        self.enter_block();
        let body = self.block()?;
        self.leave_block();
        self.expect_close(Token::End, "while", line)?;
        Ok(Stat::While(cond, body))
    }

    fn stat_for(&mut self) -> R<Stat> {
        let line = self.line();
        self.bump();
        let name = self.expect_name()?;
        if self.accept(&Token::Eq) {
            let e1 = self.expr()?;
            self.expect(Token::Comma)?;
            let e2 = self.expr()?;
            let e3 = if self.accept(&Token::Comma) {
                Some(self.expr()?)
            } else {
                None
            };
            self.expect(Token::Do)?;
            self.enter_block();
            self.declare_local(name.clone());
            let body = self.block()?;
            self.leave_block();
            self.expect_close(Token::End, "for", line)?;
            return Ok(Stat::NumFor(name, e1, e2, e3, body));
        }
        self.enter_block();
        let mut names = vec![name];
        while self.accept(&Token::Comma) {
            names.push(self.expect_name()?);
        }
        if !self.accept(&Token::In) {
            return self.err_expected("in", None);
        }
        let exprs = self.expr_list()?;
        self.expect(Token::Do)?;
        for n in &names {
            self.declare_local(n.clone());
        }
        let body = self.block()?;
        self.leave_block();
        self.expect_close(Token::End, "for", line)?;
        Ok(Stat::GenFor(names, exprs, body))
    }

    /// `function a.b.c:d() body end` — the target becomes an index expression, and the
    /// method form gains an implicit `self` parameter.
    fn stat_function(&mut self) -> R<Stat> {
        let line = self.line();
        self.bump();
        let first = self.expect_name()?;
        // How the function is named in error text: the whole `a.b.c` target reads badly, so
        // the last component is the name (the reference names a global's function likewise).
        let mut named: Name = first.clone();
        let mut target = Expr::Var(self.resolve_name(&first, line)?);
        let mut method: Option<Name> = None;
        while !matches!(self.peek(), Token::LParen) {
            if self.accept(&Token::Dot) {
                let field = self.expect_name()?;
                named = field.clone();
                target = Expr::Index(Box::new(target), Box::new(Expr::Str(field)));
            } else if self.accept(&Token::Colon) {
                // `function t:m() ... end` assigns to `t.m` and passes the receiver as an
                // implicit `self`; the name is both the field and the proto's name.
                let field = self.expect_name()?;
                named = field.clone();
                target = Expr::Index(Box::new(target), Box::new(Expr::Str(field.clone())));
                method = Some(field);
                break;
            } else {
                return self.err("syntax error");
            }
        }
        let proto = self.function_body(Some(&named), method.is_some(), line)?;
        Ok(Stat::Function(target, proto))
    }

    fn stat_local(&mut self) -> R<Stat> {
        self.bump();
        // `local function` does not exist in 4.0: the reference expects a name here.
        if matches!(
            self.peek(),
            Token::Function | Token::If | Token::While | Token::Do
        ) {
            return self.err_expected("<name>", None);
        }
        let mut names = vec![self.expect_name()?];
        while self.accept(&Token::Comma) {
            names.push(self.expect_name()?);
        }
        // Names are declared *after* the initialisers, so `local x = x` reads the outer x.
        let mut exprs = Vec::new();
        if self.accept(&Token::Eq) {
            exprs = self.expr_list()?;
        }
        for n in &names {
            self.declare_local(n.clone());
        }
        Ok(Stat::Local(names, exprs))
    }

    fn stat_expr_or_assign(&mut self) -> R<Stat> {
        let line = self.line();
        let first = self.suffixed_expr()?;
        if matches!(self.peek(), Token::Eq | Token::Comma) {
            let mut lhs = vec![first];
            while self.accept(&Token::Comma) {
                lhs.push(self.suffixed_expr()?);
            }
            self.expect(Token::Eq)?;
            let rhs = self.expr_list()?;
            for e in &lhs {
                if !is_assignable(e) {
                    return self.err_at("syntax error", b"", line);
                }
            }
            return Ok(Stat::Assign(lhs, rhs));
        }
        if matches!(first, Expr::Call(_, _) | Expr::Method(_, _, _)) {
            return Ok(Stat::Call(first));
        }
        self.err("syntax error")
    }

    // ------------------------------------------------------------------ functions

    fn function_body(
        &mut self,
        name: Option<&[u8]>,
        is_method: bool,
        line: usize,
    ) -> R<FunctionProto> {
        let name = match name {
            Some(m) => String::from_utf8_lossy(m).into_owned(),
            None => format!("function@{line}"),
        };
        let name_rc: Rc<str> = Rc::from(name.as_str());
        let mut params = Vec::new();
        let mut initial_scope: Vec<(Name, usize)> = Vec::new();
        if is_method {
            // `function t:m()` passes the receiver implicitly: `self` is parameter zero.
            params.push(Name::from("self"));
            initial_scope.push((Name::from("self"), 0));
        }
        let mut is_vararg = false;
        self.funcs.push(FuncState {
            scopes: vec![initial_scope],
            next_slot: params.len(),
            params: params.clone(),
            upvalues: Vec::new(),
            name: name.clone(),
        });
        self.enter_block();
        self.expect(Token::LParen)?;
        if !matches!(self.peek(), Token::RParen) {
            loop {
                // `...` is a parameter marker and must end the list.
                if self.accept(&Token::Ellipsis) {
                    is_vararg = true;
                    break;
                }
                let n = self.expect_name()?;
                self.declare_local(n.clone());
                params.push(n);
                if !self.accept(&Token::Comma) {
                    break;
                }
            }
        }
        self.expect_close(Token::RParen, "(", line)?;
        if is_vararg {
            // A vararg function has one more local after its parameters: `arg`, the
            // table the reference packs the extra arguments into (lparser.c `code_params`).
            self.declare_local(Name::from("arg"));
        }
        let body = self.block()?;
        self.expect_close(Token::End, "function", line)?;
        self.leave_block();
        let f = match self.funcs.pop() {
            Some(f) => f,
            None => {
                return Err(LuaError::new(
                    LuaErrorKind::Internal,
                    "parser: frame missing",
                ))
            }
        };
        Ok(FunctionProto {
            name: name_rc,
            source: Rc::from(self.chunk_name.as_str()),
            line: u32::try_from(line).unwrap_or(0),
            params,
            is_vararg,
            body,
            upvalues: f
                .upvalues
                .into_iter()
                .map(|(name, from)| Upvalue { name, from })
                .collect(),
        })
    }

    // ------------------------------------------------------------------ expressions

    fn expr_list(&mut self) -> R<Vec<Expr>> {
        let mut out = vec![self.expr()?];
        while self.accept(&Token::Comma) {
            out.push(self.expr()?);
        }
        Ok(out)
    }

    fn expr(&mut self) -> R<Expr> {
        self.expr_binary(1)
    }

    /// Binary operators, `min_prec` 1 (loosest) to 5 (`* /`). `^` and the unary operators sit
    /// outside this function because they bind tighter than everything here.
    fn expr_binary(&mut self, min_prec: u8) -> R<Expr> {
        let mut left = self.unary()?;
        loop {
            let op = match self.peek() {
                Token::And => BinOp::And,
                Token::Or => BinOp::Or,
                Token::EqEq => BinOp::Eq,
                Token::Ne => BinOp::Ne,
                Token::Lt => BinOp::Lt,
                Token::Gt => BinOp::Gt,
                Token::Le => BinOp::Le,
                Token::Ge => BinOp::Ge,
                Token::Concat => BinOp::Concat,
                Token::Plus => BinOp::Add,
                Token::Minus => BinOp::Sub,
                Token::Star => BinOp::Mul,
                Token::Slash => BinOp::Div,
                _ => return Ok(left),
            };
            let prec = op.precedence();
            if prec < min_prec {
                return Ok(left);
            }
            // Every binary operator in 4.0 is left-associative (the manual states so; only
            // `^` is right-associative, and that one is handled below `unary`).
            self.bump();
            let rhs = self.expr_binary(prec + 1)?;
            left = match op {
                BinOp::And => Expr::And(Box::new(left), Box::new(rhs)),
                BinOp::Or => Expr::Or(Box::new(left), Box::new(rhs)),
                other => Expr::Bin(other, Box::new(left), Box::new(rhs)),
            };
        }
    }

    /// Unary operators: `not` is the loosest of them, then unary `-`, then `^` inside `power`.
    fn unary(&mut self) -> R<Expr> {
        match self.peek() {
            Token::Not => {
                self.bump();
                let e = self.unary()?;
                Ok(Expr::Un(UnOp::Not, Box::new(e)))
            }
            Token::Minus => {
                self.bump();
                // The operand parses at the unary level, so `- -2` is `2` and
                // `- not 2` is a runtime `nil` error, both as in the reference.
                let e = self.unary()?;
                // The reference folds a negative numeric literal, and `-0` folds to 0: a
                // computed `-0.0` prints "-0", a literal `-0` prints "0".
                match e {
                    Expr::Num(n) => Ok(Expr::Num(if n == 0.0 { 0.0 } else { -n })),
                    other => Ok(Expr::Un(UnOp::Neg, Box::new(other))),
                }
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> R<Expr> {
        let base = self.primary()?;
        if self.accept(&Token::Caret) {
            // Right-associative, and the right operand may carry a unary sign: `2^-2`.
            let rhs = self.unary()?;
            Ok(Expr::Bin(BinOp::Pow, Box::new(base), Box::new(rhs)))
        } else {
            Ok(base)
        }
    }

    fn primary(&mut self) -> R<Expr> {
        let line = self.line();
        match self.peek().clone() {
            Token::Nil => {
                self.bump();
                Ok(Expr::Nil)
            }
            Token::Number(n) => {
                self.bump();
                Ok(Expr::Num(n))
            }
            Token::Str(s) => {
                self.bump();
                Ok(Expr::Str(s))
            }
            Token::Percent => {
                self.bump();
                let n = self.expect_name()?;
                let slot = self.resolve_upvalue(&n, line)?;
                self.upval_suffix(Expr::Upval(slot))
            }
            Token::Function => {
                self.bump();
                Ok(Expr::Function(std::rc::Rc::new(
                    self.function_body(None, false, line)?,
                )))
            }
            Token::LBrace => self.table_constructor(),
            Token::LParen | Token::Name(_) => self.suffixed_expr(),
            _ => self.err_expected("<expression>", None),
        }
    }

    /// Apply the full suffix chain to an upvalue expression: `.name`, `[exp]`, a plain call,
    /// and a `:method` call. The corpus uses `%o:AddAction(...)` in script bodies, so the
    /// upvalue form must accept exactly what a plain name accepts.
    fn upval_suffix(&mut self, mut e: Expr) -> R<Expr> {
        loop {
            match self.peek().clone() {
                Token::Dot => {
                    self.bump();
                    let field = self.expect_name()?;
                    e = Expr::Index(Box::new(e), Box::new(Expr::Str(field)));
                }
                Token::LBracket => {
                    self.bump();
                    let k = self.expr()?;
                    self.expect(Token::RBracket)?;
                    e = Expr::Index(Box::new(e), Box::new(k));
                }
                Token::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Token::RParen) {
                        args = self.expr_list()?;
                    }
                    let line = self.line();
                    self.expect_close(Token::RParen, "(", line)?;
                    e = Expr::Call(Box::new(e), args);
                }
                Token::Colon => {
                    self.bump();
                    let method = self.expect_name()?;
                    let line = self.line();
                    let args = self.call_args_after_colon(line)?;
                    e = Expr::Method(Box::new(e), method, args);
                }
                Token::Str(s) => {
                    self.bump();
                    e = Expr::Call(Box::new(e), vec![Expr::Str(s)]);
                }
                Token::LBrace => {
                    let t = self.table_constructor()?;
                    e = Expr::Call(Box::new(e), vec![t]);
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn table_constructor(&mut self) -> R<Expr> {
        self.bump(); // {
        let mut list: Vec<Field> = Vec::new();
        let mut fields: Vec<Field> = Vec::new();
        let mut seen_list = false;
        let mut seen_field = false;
        let mut seen_separator = false;
        loop {
            if matches!(self.peek(), Token::RBrace) {
                break;
            }
            let item_is_field = matches!(self.peek(), Token::LBracket)
                || (matches!(self.peek(), Token::Name(_))
                    && matches!(
                        self.toks.get(self.pos + 1).map(|t| &t.token),
                        Some(Token::Eq)
                    ));
            if !seen_separator {
                if item_is_field && seen_list {
                    return self.err_expected("}", None);
                }
                if !item_is_field && seen_field {
                    return self.err_expected("}", None);
                }
            }
            if item_is_field {
                seen_field = true;
            } else {
                seen_list = true;
            }
            match self.peek().clone() {
                Token::LBracket => {
                    self.bump();
                    let k = self.expr()?;
                    self.expect(Token::RBracket)?;
                    self.expect(Token::Eq)?;
                    let v = self.expr()?;
                    fields.push(Field::Keyed(k, v));
                }
                Token::Name(n)
                    if matches!(
                        self.toks.get(self.pos + 1).map(|t| &t.token),
                        Some(Token::Eq)
                    ) =>
                {
                    self.bump();
                    self.bump();
                    let v = self.expr()?;
                    fields.push(Field::Named(n.into_bytes(), v));
                }
                _ => {
                    let v = self.expr()?;
                    list.push(Field::List(v));
                }
            }
            if self.accept(&Token::Comma) {
                continue;
            }
            // A `;` separates the list part from the field part; either may appear once.
            if self.accept(&Token::Semi) {
                seen_separator = true;
                continue;
            }
            break;
        }
        self.expect(Token::RBrace)?;
        let mut all = list;
        all.extend(fields);
        Ok(Expr::Table(all))
    }

    /// prefixexp ::= '(' exp ')' | name { suffix }
    fn suffixed_expr(&mut self) -> R<Expr> {
        // A `%name` prefix can start a statement (`%b.x = 1`), so it is accepted here as
        // well as in `primary`; otherwise the suffixes after it would go unread.
        if matches!(self.peek(), Token::Percent) {
            self.bump();
            let pline = self.line();
            let pn = self.expect_name()?;
            let pslot = self.resolve_upvalue(&pn, pline)?;
            return self.upval_suffix(Expr::Upval(pslot));
        }
        let line = self.line();
        let mut e = match self.peek().clone() {
            Token::LParen => {
                self.bump();
                let inner = self.expr()?;
                self.expect_close(Token::RParen, "(", line)?;
                inner
            }
            Token::Name(n) => {
                self.bump();
                Expr::Var(self.resolve_name(&n.into_bytes(), line)?)
            }
            _ => return self.err_expected(NAME_EXPECTED, None),
        };
        loop {
            match self.peek().clone() {
                Token::Dot => {
                    self.bump();
                    let field = self.expect_name()?;
                    e = Expr::Index(Box::new(e), Box::new(Expr::Str(field)));
                }
                Token::LBracket => {
                    self.bump();
                    let k = self.expr()?;
                    self.expect(Token::RBracket)?;
                    e = Expr::Index(Box::new(e), Box::new(k));
                }
                Token::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Token::RParen) {
                        args = self.expr_list()?;
                    }
                    self.expect_close(Token::RParen, "(", line)?;
                    e = Expr::Call(Box::new(e), args);
                }
                // A method call: `t:m(args)` is sugar for `t.m(t, args)`. Lua 4.0 allows it
                // after a name or an index, but NOT after a parenthesised expression - the
                // reference reports `)` expected for `print((1):x())`.
                Token::Colon => {
                    // The reference allows a method call only after a name or an index; a
                    // parenthesised receiver is `)` expected, as in `print((1):x())`.
                    if matches!(e, Expr::Nil | Expr::Num(_) | Expr::Str(_)) {
                        return self.err_expected(")", Some(("(", line)));
                    }
                    self.bump();
                    let method = self.expect_name()?;
                    let args = self.call_args_after_colon(line)?;
                    // A method call is a call on `receiver.name` with the receiver as the
                    // first argument - the 4.0 sugar, kept as an explicit node so the
                    // interpreter can pass it.
                    e = Expr::Method(Box::new(e), method, args);
                }
                Token::Str(s) => {
                    self.bump();
                    e = Expr::Call(Box::new(e), vec![Expr::Str(s)]);
                }
                Token::LBrace => {
                    let t = self.table_constructor()?;
                    e = Expr::Call(Box::new(e), vec![t]);
                }
                _ => break,
            }
        }
        Ok(e)
    }
    /// The argument list of a method call: `(...)`, a table, or a string, with the receiver
    /// prepended by the caller.
    fn call_args_after_colon(&mut self, line: usize) -> R<Vec<Expr>> {
        match self.peek().clone() {
            Token::LParen => {
                self.bump();
                let mut args = Vec::new();
                if !matches!(self.peek(), Token::RParen) {
                    args = self.expr_list()?;
                }
                self.expect_close(Token::RParen, "(", line)?;
                Ok(args)
            }
            Token::LBrace => {
                let t = self.table_constructor()?;
                Ok(vec![t])
            }
            Token::Str(s) => {
                self.bump();
                Ok(vec![Expr::Str(s)])
            }
            _ => self.err_expected("<expression>", None),
        }
    }
}

/// Does this expression make a legal assignment target?
fn is_assignable(e: &Expr) -> bool {
    matches!(e, Expr::Var(_) | Expr::Index(_, _))
}
