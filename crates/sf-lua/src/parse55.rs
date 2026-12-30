// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 5.5 parser (`docs/spec/LUA-55-PLAN.md` §6.1), a recursive-descent reader over the
//! shared lexer.
//!
//! [`parse55`] is called with [`Dialect::Lua55`] for 5.5 sources and with
//! [`Dialect::Lua50`] for Lua 5.0 sources ([`parse50`]). The migration tool also calls it
//! with [`Dialect::Lua40`] to read an old-dialect source: that mode accepts the 4.0
//! spellings (`%name` upvalues, `and`/`or` on one precedence level, the table `for`, the
//! implicit `arg`) and records what the printer needs to turn them into 5.5.

use std::rc::Rc;

use crate::ast55::*;
use crate::error::{LuaError, R};
use crate::lex::{lex_as, Dialect, Lexed, Token};

struct Local {
    name: String,
    id: usize,
    is_const: bool,
}

/// One label of a block, with how many locals were active where it was written.
struct Label {
    name: String,
    nactvar: usize,
    line: usize,
}

/// A `goto` (or `break`) waiting for its label, with the locals active at it.
struct PendingGoto {
    name: String,
    nactvar: usize,
    line: usize,
}

/// The `goto` bookkeeping of one block (Lua's `BlockCnt` label/goto lists, simplified):
/// labels are visible in their block and the blocks inside it; a pending goto moves out
/// to the enclosing block when its block ends, and the last block of a function errors
/// for whatever is left.
#[derive(Default)]
struct GotoBlock {
    labels: Vec<Label>,
    gotos: Vec<PendingGoto>,
    /// How many locals were active when the block opened: a label at the block's end is
    /// outside its locals (§3.3.4), so it is matched and run at this level.
    base: usize,
}

/// A block's explicit `global` declarations (Lua 5.5 §3.3.7): the names it declares
/// (read-only or not), and `global *` / `global<const> *` when written.
#[derive(Default)]
struct GlobalBlock {
    names: Vec<(String, bool)>,
    star: Option<bool>,
}

/// What a global name may do where it is written.
enum GlobalMode {
    ReadWrite,
    ReadOnly,
    /// Strict mode is on (some explicit `global` declaration is in scope) and the name
    /// is declared nowhere.
    Undeclared,
}

#[derive(Default)]
struct FuncState {
    scopes: Vec<Vec<Local>>,
    declared: Vec<String>,
    vararg: bool,
    frozen: Vec<Frozen>,
    uses_arg: bool,
    /// The goto bookkeeping, one entry per open block (parallel to `scopes`).
    blocks: Vec<GotoBlock>,
    /// Active locals of this function, in declaration order (`scopes` flattened).
    active: Vec<String>,
    /// How many loops enclose the point being parsed (a `break` outside all of them is
    /// a syntax error).
    loops: usize,
}

struct P {
    toks: Vec<Lexed>,
    pos: usize,
    chunk: String,
    d: Dialect,
    funcs: Vec<FuncState>,
    assigned: Vec<bool>,
    depth: usize,
    /// The `global` declaration stack, one entry per open block (it spans functions:
    /// a declaration covers the functions defined inside its block).
    globals: Vec<GlobalBlock>,
    /// Stands in if the function stack were ever empty (it never is while parsing).
    spare: FuncState,
}

/// Parse `src` as a chunk of the given dialect.
pub fn parse55(chunk_name: &str, src: &[u8], dialect: Dialect) -> R<Chunk> {
    let toks = lex_as(src, dialect)?;
    let mut p = P {
        toks,
        pos: 0,
        chunk: chunk_name.to_string(),
        d: dialect,
        funcs: Vec::new(),
        assigned: Vec::new(),
        depth: 0,
        globals: vec![GlobalBlock::default()],
        spare: FuncState::default(),
    };
    p.funcs.push(FuncState {
        scopes: vec![Vec::new()],
        blocks: vec![GotoBlock::default()],
        vararg: true,
        ..FuncState::default()
    });
    let body = p.stats()?;
    if *p.peek() != Token::Eof {
        return p.err("'<eof>' expected");
    }
    p.pop_scope()?;
    let fs = p.funcs.pop().unwrap_or_default();
    let main = Func {
        name: "main".into(),
        line: 0,
        source: Rc::from(chunk_name),
        params: Vec::new(),
        vararg: true,
        // Lua 5.0's main chunk is a vararg function like any other (§2.4.1), so its extra
        // arguments are the implicit `arg` table (`arg.n` is 0 for a host that passes none).
        vararg_name: (dialect == Dialect::Lua50).then(|| "arg".to_string()),
        body,
        frozen: fs.frozen,
        uses_arg: fs.uses_arg,
        declared: fs.declared,
    };
    Ok(Chunk {
        name: chunk_name.to_string(),
        main: Rc::new(main),
        assigned: p.assigned,
    })
}

/// Parse `src` as a Lua 5.0 chunk (`lua.org/manual/5.0`).
///
/// The 5.0 grammar is the 5.x one minus what arrived later: no `#`, `%`, `//`, bitwise
/// operators, labels/`goto`, integer literals or `<const>`/`<close>`; `...` is a parameter
/// list marker only, and a vararg function reads its extra arguments through the implicit
/// local `arg` table (`arg.n`), which this front end spells as a named vararg table.
pub fn parse50(chunk_name: &str, src: &[u8]) -> R<Chunk> {
    parse55(chunk_name, src, Dialect::Lua50)
}

const MAX_DEPTH: usize = 200;

impl P {
    fn peek(&self) -> &Token {
        self.toks
            .get(self.pos)
            .map(|t| &t.token)
            .unwrap_or(&Token::Eof)
    }
    fn peek_at(&self, n: usize) -> &Token {
        self.toks
            .get(self.pos + n)
            .map(|t| &t.token)
            .unwrap_or(&Token::Eof)
    }
    fn line(&self) -> usize {
        self.toks
            .get(self.pos)
            .or(self.toks.last())
            .map(|t| t.line)
            .unwrap_or(0)
    }
    fn bump(&mut self) -> Token {
        let t = self.peek().clone();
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
    fn err<T>(&self, msg: &str) -> R<T> {
        Err(LuaError::syntax(format!(
            "{}:{}: {} near '{}'",
            self.chunk,
            self.line(),
            msg,
            self.peek().spelling()
        )))
    }
    fn expect(&mut self, t: Token) -> R<()> {
        if self.accept(&t) {
            Ok(())
        } else {
            self.err(&format!("'{}' expected", t.spelling()))
        }
    }
    fn name(&mut self) -> R<String> {
        match self.peek().clone() {
            Token::Name(n) => {
                self.bump();
                Ok(n)
            }
            _ => self.err("<name> expected"),
        }
    }
    fn d55(&self) -> bool {
        self.d == Dialect::Lua55
    }
    /// The 5.x grammar: everything Lua 5.0 and 5.5 have in common, against Lua 4.0.
    fn d5x(&self) -> bool {
        self.d.is_5x()
    }

    // ----------------------------------------------------------------- scopes

    fn fs(&mut self) -> &mut FuncState {
        match self.funcs.last_mut() {
            Some(f) => f,
            None => &mut self.spare,
        }
    }
    fn push_scope(&mut self) {
        let fs = self.fs();
        fs.scopes.push(Vec::new());
        let base = fs.active.len();
        fs.blocks.push(GotoBlock {
            base,
            ..GotoBlock::default()
        });
        self.globals.push(GlobalBlock::default());
    }
    /// Close the innermost block: its pending gotos match its labels (a goto that would
    /// enter the scope of a local is an error), and what is left moves out to the
    /// enclosing block. At the function's outermost block anything left is unresolved.
    fn pop_scope(&mut self) -> R<()> {
        self.globals.pop();
        let fs = self.fs();
        let blk = fs.blocks.pop().unwrap_or_default();
        let mut left: Vec<PendingGoto> = Vec::new();
        for g in blk.gotos {
            match blk.labels.iter().find(|l| l.name == g.name) {
                Some(l) if g.nactvar < l.nactvar => {
                    let local = fs
                        .active
                        .get(g.nactvar)
                        .cloned()
                        .unwrap_or_else(|| "?".to_string());
                    return Err(LuaError::syntax(format!(
                        "goto {} jumps into the scope of local '{}' at line {}",
                        g.name, local, g.line
                    )));
                }
                Some(_) => {}
                None => left.push(g),
            }
        }
        let popped = fs.scopes.pop().unwrap_or_default();
        fs.active
            .truncate(fs.active.len().saturating_sub(popped.len()));
        // Lua's movegotosout: a goto that leaves the block re-enters the enclosing one
        // at that block's level.
        let base = fs.active.len();
        for g in &mut left {
            g.nactvar = g.nactvar.min(base);
        }
        match fs.blocks.last_mut() {
            Some(parent) => parent.gotos.extend(left),
            None => {
                if let Some(g) = left.first() {
                    return Err(LuaError::syntax(format!(
                        "no visible label '{}' for <goto> at line {}",
                        g.name, g.line
                    )));
                }
            }
        }
        Ok(())
    }
    /// `::name::`: a label cannot repeat one that is visible here.
    fn define_label(&mut self, name: &str, line: usize) -> R<()> {
        let fs = self.fs();
        for b in fs.blocks.iter().rev() {
            if let Some(l) = b.labels.iter().find(|l| l.name == name) {
                return Err(LuaError::syntax(format!(
                    "label '{}' already defined on line {}",
                    name, l.line
                )));
            }
        }
        // A label followed only by void statements (other labels, `;`) to the block's end
        // counts as outside the block's locals (§3.3.4). `until` does not end a block:
        // a `repeat` body's locals are still in scope for its condition.
        let at_end = self.label_ends_block();
        let fs = self.fs();
        let mut nactvar = fs.active.len();
        if at_end {
            nactvar = fs.blocks.last().map_or(0, |b| b.base);
        }
        if let Some(b) = fs.blocks.last_mut() {
            b.labels.push(Label {
                name: name.to_string(),
                nactvar,
                line,
            });
        }
        Ok(())
    }
    /// Whether only void statements (labels, `;`) stand between here and the block's end.
    fn label_ends_block(&self) -> bool {
        let mut k = 0usize;
        loop {
            match self.peek_at(k) {
                Token::Semi => k += 1,
                Token::ColonColon => k += 3,
                t => return matches!(t, Token::End | Token::Else | Token::Elseif | Token::Eof),
            }
        }
    }
    /// A `goto` waits for its label: in this block, or in an enclosing one.
    fn define_goto(&mut self, name: &str, line: usize) {
        let fs = self.fs();
        let nactvar = fs.active.len();
        if let Some(b) = fs.blocks.last_mut() {
            b.gotos.push(PendingGoto {
                name: name.to_string(),
                nactvar,
                line,
            });
        }
    }
    /// The visible declaration state of a global name (§3.3.7): the innermost
    /// declaration of the name or star decides; with no star and no declaration,
    /// strict mode leaves it undeclared.
    fn global_mode(&self, name: &str) -> GlobalMode {
        for b in self.globals.iter().rev() {
            if let Some((_, ro)) = b.names.iter().rev().find(|(n, _)| n == name) {
                return if *ro {
                    GlobalMode::ReadOnly
                } else {
                    GlobalMode::ReadWrite
                };
            }
            if let Some(ro) = b.star {
                return if ro {
                    GlobalMode::ReadOnly
                } else {
                    GlobalMode::ReadWrite
                };
            }
        }
        if self
            .globals
            .iter()
            .any(|b| !b.names.is_empty() || b.star.is_some())
        {
            GlobalMode::Undeclared
        } else {
            // The implicit `global *` every chunk starts with.
            GlobalMode::ReadWrite
        }
    }
    fn check_global_read(&mut self, name: &str) -> R<()> {
        if self.d55() && matches!(self.global_mode(name), GlobalMode::Undeclared) {
            return self.err(&format!("variable '{name}' not declared"));
        }
        Ok(())
    }
    fn check_global_write(&mut self, name: &str) -> R<()> {
        if !self.d55() {
            return Ok(());
        }
        match self.global_mode(name) {
            GlobalMode::ReadOnly => {
                self.err(&format!("attempt to assign to const variable '{name}'"))
            }
            GlobalMode::Undeclared => self.err(&format!("variable '{name}' not declared")),
            GlobalMode::ReadWrite => Ok(()),
        }
    }
    fn declare_global(&mut self, name: &str, ro: bool) {
        if let Some(b) = self.globals.last_mut() {
            b.names.push((name.to_string(), ro));
        }
    }
    fn declare_star(&mut self, ro: bool) {
        if let Some(b) = self.globals.last_mut() {
            b.star = Some(ro);
        }
    }
    fn declare(&mut self, name: &str, is_const: bool) {
        let id = self.assigned.len();
        self.assigned.push(false);
        let fs = self.fs();
        if !fs.declared.iter().any(|n| n == name) {
            fs.declared.push(name.to_string());
        }
        if fs.scopes.is_empty() {
            fs.scopes.push(Vec::new());
        }
        fs.active.push(name.to_string());
        if let Some(s) = fs.scopes.last_mut() {
            s.push(Local {
                name: name.to_string(),
                id,
                is_const,
            });
        }
    }
    /// `(function level from the top, local id, const)` of the innermost visible local.
    fn resolve(&self, name: &str, current_only: bool) -> Option<(usize, usize, bool)> {
        for (lvl, f) in self.funcs.iter().rev().enumerate() {
            if current_only && lvl > 0 {
                break;
            }
            for s in f.scopes.iter().rev() {
                for l in s.iter().rev() {
                    if l.name == name {
                        return Some((lvl, l.id, l.is_const));
                    }
                }
            }
        }
        None
    }

    // ------------------------------------------------------------- statements

    fn block_end(&self) -> bool {
        matches!(
            self.peek(),
            Token::Eof | Token::End | Token::Else | Token::Elseif | Token::Until
        )
    }

    fn stats(&mut self) -> R<Block> {
        let mut out = Vec::new();
        while !self.block_end() {
            if self.accept(&Token::Semi) {
                continue;
            }
            let last = matches!(self.peek(), Token::Return);
            if let Some(s) = self.statement()? {
                out.push(s);
            }
            if last {
                break;
            }
        }
        Ok(out)
    }

    fn scoped(&mut self) -> R<Block> {
        self.push_scope();
        let b = self.stats();
        let closed = self.pop_scope();
        let b = b?;
        closed?;
        Ok(b)
    }

    fn statement(&mut self) -> R<Option<Stat>> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.err("chunk has too many syntax levels");
        }
        let r = self.statement_inner();
        self.depth -= 1;
        r
    }

    fn statement_inner(&mut self) -> R<Option<Stat>> {
        let line = self.line();
        Ok(Some(match self.peek().clone() {
            Token::If => {
                self.bump();
                let mut arms = Vec::new();
                let c = self.expr()?;
                self.expect(Token::Then)?;
                arms.push((c, self.scoped()?));
                let mut other = None;
                loop {
                    if self.accept(&Token::Elseif) {
                        let c = self.expr()?;
                        self.expect(Token::Then)?;
                        arms.push((c, self.scoped()?));
                    } else if self.accept(&Token::Else) {
                        other = Some(self.scoped()?);
                        self.expect(Token::End)?;
                        break;
                    } else {
                        self.expect(Token::End)?;
                        break;
                    }
                }
                Stat::If(arms, other)
            }
            Token::While => {
                self.bump();
                let c = self.expr()?;
                self.expect(Token::Do)?;
                self.fs().loops += 1;
                let b = self.scoped()?;
                self.fs().loops -= 1;
                self.expect(Token::End)?;
                Stat::While(c, b)
            }
            Token::Do => {
                self.bump();
                let b = self.scoped()?;
                self.expect(Token::End)?;
                Stat::Do(b)
            }
            Token::For => {
                self.bump();
                self.for_stat()?
            }
            Token::Repeat => {
                self.bump();
                self.push_scope();
                self.fs().loops += 1;
                let b = self.stats();
                let b = match b {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = self.pop_scope();
                        return Err(e);
                    }
                };
                if let Err(e) = self.expect(Token::Until) {
                    let _ = self.pop_scope();
                    return Err(e);
                }
                let c = self.expr();
                let closed = self.pop_scope();
                self.fs().loops -= 1;
                let c = c?;
                closed?;
                Stat::Repeat(b, c)
            }
            Token::Function => {
                self.bump();
                let mut path = self.name()?;
                let mut target = Expr::Name(path.clone());
                self.note_assign(&target)?;
                let mut method = false;
                loop {
                    if self.accept(&Token::Dot) {
                        let k = self.name()?;
                        path = format!("{path}.{k}");
                        target = Expr::Index(Box::new(target), Box::new(Expr::Str(k.into_bytes())));
                    } else if self.accept(&Token::Colon) {
                        let k = self.name()?;
                        path = format!("{path}:{k}");
                        target = Expr::Index(Box::new(target), Box::new(Expr::Str(k.into_bytes())));
                        method = true;
                        break;
                    } else {
                        break;
                    }
                }
                let f = self.func_body(path, line, method)?;
                Stat::Assign(vec![target], vec![Expr::Function(f)])
            }
            Token::Local => {
                self.bump();
                if self.accept(&Token::Function) {
                    let n = self.name()?;
                    self.declare(&n, false);
                    let f = self.func_body(n.clone(), line, false)?;
                    Stat::LocalFunction(n, f)
                } else {
                    let mut names = Vec::new();
                    loop {
                        let n = self.name()?;
                        let mut attr = Attr::None;
                        if self.d55() && self.accept(&Token::Lt) {
                            let a = self.name()?;
                            attr = match a.as_str() {
                                "const" => Attr::Const,
                                "close" => Attr::Close,
                                _ => return self.err(&format!("unknown attribute '{a}'")),
                            };
                            self.expect(Token::Gt)?;
                        }
                        names.push((n, attr));
                        if !self.accept(&Token::Comma) {
                            break;
                        }
                    }
                    let exprs = if self.accept(&Token::Eq) {
                        self.expr_list()?
                    } else {
                        Vec::new()
                    };
                    for (n, a) in &names {
                        self.declare(n, *a != Attr::None);
                    }
                    Stat::Local(names, exprs)
                }
            }
            Token::ColonColon => {
                self.bump();
                let n = self.name()?;
                self.expect(Token::ColonColon)?;
                self.define_label(&n, line)?;
                Stat::Label(n, self.fs().active.len())
            }
            Token::Return => {
                self.bump();
                let exprs = if self.block_end() || *self.peek() == Token::Semi {
                    Vec::new()
                } else {
                    self.expr_list()?
                };
                self.accept(&Token::Semi);
                Stat::Return(exprs)
            }
            Token::Break => {
                self.bump();
                if self.d55() && self.fs().loops == 0 {
                    return self.err("break outside a loop");
                }
                Stat::Break
            }
            Token::Goto => {
                self.bump();
                let n = self.name()?;
                if self.d55() {
                    self.define_goto(&n, line);
                }
                Stat::Goto(n)
            }
            Token::Global => {
                self.bump();
                let mut prefix_const = false;
                if self.d55() && *self.peek() == Token::Lt {
                    self.bump();
                    let a = self.name()?;
                    prefix_const = a == "const";
                    self.expect(Token::Gt)?;
                }
                if self.accept(&Token::Function) {
                    let n = self.name()?;
                    // `global function f` is `global f; global f = function ... end`:
                    // declared first (so the body may call itself), then initialised.
                    self.declare_global(&n, prefix_const);
                    let f = self.func_body(n.clone(), line, false)?;
                    Stat::GlobalDecl(vec![n], vec![Expr::Function(f)])
                } else if self.accept(&Token::Star) {
                    // `global *` re-opens every name; `global<const> *` makes the
                    // undeclared ones read-only.
                    self.declare_star(prefix_const);
                    return Ok(Some(Stat::GlobalDecl(Vec::new(), Vec::new())));
                } else {
                    let mut names: Vec<(String, bool)> = Vec::new();
                    loop {
                        let n = self.name()?;
                        let mut ro = prefix_const;
                        if self.d55() && self.accept(&Token::Lt) {
                            let a = self.name()?;
                            ro = a == "const";
                            self.expect(Token::Gt)?;
                        }
                        names.push((n, ro));
                        if !self.accept(&Token::Comma) {
                            break;
                        }
                    }
                    // The initialisers read the names as they were before the
                    // declaration (`global x = x` sees the old x).
                    let exprs = if self.accept(&Token::Eq) {
                        self.expr_list()?
                    } else {
                        Vec::new()
                    };
                    for (n, ro) in &names {
                        self.declare_global(n, *ro);
                    }
                    Stat::GlobalDecl(names.into_iter().map(|(n, _)| n).collect(), exprs)
                }
            }
            _ => {
                let e = self.suffixed()?;
                if matches!(self.peek(), Token::Eq | Token::Comma) {
                    let mut targets = vec![e];
                    while self.accept(&Token::Comma) {
                        targets.push(self.suffixed()?);
                    }
                    self.expect(Token::Eq)?;
                    let values = self.expr_list()?;
                    for t in &targets {
                        self.note_assign(t)?;
                    }
                    Stat::Assign(targets, values)
                } else if matches!(e, Expr::Call(..) | Expr::Method(..)) {
                    Stat::Call(e)
                } else {
                    return self.err("syntax error");
                }
            }
        }))
    }

    /// An assignment target: mark a local assigned, refuse a `<const>` one.
    fn note_assign(&mut self, target: &Expr) -> R<()> {
        match target {
            Expr::Name(n) => {
                if self.resolve(n, false).is_none() {
                    return self.check_global_write(n);
                }
                if let Some((_, id, is_const)) = self.resolve(n, !self.d5x()) {
                    if is_const && self.d55() {
                        return self.err(&format!("attempt to assign to const variable '{n}'"));
                    }
                    if let Some(a) = self.assigned.get_mut(id) {
                        *a = true;
                    }
                }
                Ok(())
            }
            Expr::Index(..) => Ok(()),
            _ => self.err("syntax error"),
        }
    }

    fn for_stat(&mut self) -> R<Stat> {
        let first = self.name()?;
        // 5.4+ makes the loop variable read-only. Lua 4.0 lets it be assigned and rewrites
        // the loop around a hidden variable so the copy semantics survive; Lua 5.0 leaves
        // the assignment alone (the manual calls it undefined, not an error).
        let ro = self.d55();
        if self.accept(&Token::Eq) {
            let a = self.expr()?;
            self.expect(Token::Comma)?;
            let b = self.expr()?;
            let c = if self.accept(&Token::Comma) {
                Some(self.expr()?)
            } else {
                None
            };
            self.expect(Token::Do)?;
            self.push_scope();
            self.fs().loops += 1;
            let id = self.assigned.len();
            self.declare(&first, ro);
            let body = self.stats();
            self.fs().loops -= 1;
            let closed = self.pop_scope();
            let mut body = body?;
            closed?;
            self.expect(Token::End)?;
            let mut first = first;
            if !self.d5x() && self.assigned.get(id).copied().unwrap_or(false) {
                // A 4.0 loop variable may be assigned; in 5.5 it is read-only. The loop
                // gets a hidden variable and the body a local copy under the old name.
                let hidden = format!("{first}__lv");
                body.insert(
                    0,
                    Stat::Local(vec![(first, Attr::None)], vec![Expr::Name(hidden.clone())]),
                );
                first = hidden;
            }
            return Ok(Stat::NumFor(first, a, b, c, body));
        }
        let mut names = vec![first];
        while self.accept(&Token::Comma) {
            names.push(self.name()?);
        }
        self.expect(Token::In)?;
        let exprs = self.expr_list()?;
        self.expect(Token::Do)?;
        self.push_scope();
        self.fs().loops += 1;
        let first_id = self.assigned.len();
        for n in &names {
            self.declare(n, ro);
        }
        let body = self.stats();
        self.fs().loops -= 1;
        let closed = self.pop_scope();
        let mut body = body?;
        closed?;
        self.expect(Token::End)?;
        if !self.d5x() {
            // 4.0 loop variables may be assigned; copy those (see the numeric `for`). The
            // `legacy` flag also makes `for k,v in t do` iterate the table like `pairs`,
            // which is 4.0 only: 5.0 and 5.5 read `t` as the iterator expression list.
            let mut names = names;
            let mut copies = Vec::new();
            for (i, n) in names.iter_mut().enumerate() {
                if self.assigned.get(first_id + i).copied().unwrap_or(false) {
                    let hidden = format!("{n}__lv");
                    copies.push(Stat::Local(
                        vec![(std::mem::replace(n, hidden.clone()), Attr::None)],
                        vec![Expr::Name(hidden)],
                    ));
                }
            }
            copies.append(&mut body);
            return Ok(Stat::GenFor(names, exprs, copies, true));
        }
        Ok(Stat::GenFor(names, exprs, body, false))
    }

    fn func_body(&mut self, name: String, line: usize, method: bool) -> R<Rc<Func>> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.err("chunk has too many syntax levels");
        }
        self.funcs.push(FuncState {
            scopes: vec![Vec::new()],
            blocks: vec![GotoBlock::default()],
            ..FuncState::default()
        });
        self.globals.push(GlobalBlock::default());
        let r = self.func_body_inner(name, line, method);
        let fs = self.funcs.pop().unwrap_or_default();
        self.depth -= 1;
        let mut f = r?;
        f.frozen = fs.frozen;
        f.uses_arg = fs.uses_arg;
        f.declared = fs.declared;
        Ok(Rc::new(f))
    }

    fn func_body_inner(&mut self, name: String, line: usize, method: bool) -> R<Func> {
        let mut params = Vec::new();
        if method {
            self.declare("self", false);
            params.push("self".to_string());
        }
        let mut vararg = false;
        let mut vararg_name = None;
        self.expect(Token::LParen)?;
        if *self.peek() != Token::RParen {
            loop {
                if self.accept(&Token::Ellipsis) {
                    vararg = true;
                    if self.d55() {
                        if let Token::Name(n) = self.peek().clone() {
                            self.bump();
                            self.declare(&n, false);
                            vararg_name = Some(n);
                        }
                    } else if self.d5x() {
                        // Lua 5.0 §2.5.8: a vararg function collects the extra arguments
                        // into an implicit local table `arg`, whose field `n` counts them.
                        self.declare("arg", false);
                        vararg_name = Some("arg".to_string());
                    }
                    break;
                }
                let n = self.name()?;
                self.declare(&n, false);
                params.push(n);
                if !self.accept(&Token::Comma) {
                    break;
                }
            }
        }
        self.expect(Token::RParen)?;
        self.fs().vararg = vararg;
        let body = self.stats()?;
        self.expect(Token::End)?;
        self.pop_scope()?;
        Ok(Func {
            name,
            line,
            source: Rc::from(self.chunk.as_str()),
            params,
            vararg,
            vararg_name,
            body,
            frozen: Vec::new(),
            uses_arg: false,
            declared: Vec::new(),
        })
    }

    // ------------------------------------------------------------ expressions

    fn expr_list(&mut self) -> R<Vec<Expr>> {
        let mut v = vec![self.expr()?];
        while self.accept(&Token::Comma) {
            v.push(self.expr()?);
        }
        Ok(v)
    }

    fn expr(&mut self) -> R<Expr> {
        self.subexpr(0)
    }

    fn binop(&self) -> Option<(BinOp, u8, u8)> {
        let t = self.peek();
        let d55 = self.d55();
        // The 5.x precedence table (§2.5.5 of 5.0, §3.4.8 of 5.5): `and` binds tighter
        // than `or`, concatenation lower than `+`/`-`, `^` above unary minus. Lua 4.0 puts
        // `and`/`or` on one level and `..` above the comparisons.
        let d5 = self.d5x();
        Some(match t {
            Token::Or => (BinOp::Or, 1, 1),
            Token::And => (BinOp::And, if d5 { 2 } else { 1 }, if d5 { 2 } else { 1 }),
            Token::Lt | Token::Gt | Token::Le | Token::Ge | Token::Ne | Token::EqEq => {
                let (l, r) = if d5 { (3, 3) } else { (2, 2) };
                let op = match t {
                    Token::Lt => BinOp::Lt,
                    Token::Gt => BinOp::Gt,
                    Token::Le => BinOp::Le,
                    Token::Ge => BinOp::Ge,
                    Token::Ne => BinOp::Ne,
                    _ => BinOp::Eq,
                };
                (op, l, r)
            }
            Token::Pipe if d55 => (BinOp::Bor, 4, 4),
            Token::Tilde if d55 => (BinOp::Bxor, 5, 5),
            Token::Amp if d55 => (BinOp::Band, 6, 6),
            Token::Shl if d55 => (BinOp::Shl, 7, 7),
            Token::Shr if d55 => (BinOp::Shr, 7, 7),
            Token::Concat => {
                if d5 {
                    (BinOp::Concat, 9, 8)
                } else {
                    (BinOp::Concat, 4, 3)
                }
            }
            Token::Plus => (BinOp::Add, if d5 { 10 } else { 5 }, if d5 { 10 } else { 5 }),
            Token::Minus => (BinOp::Sub, if d5 { 10 } else { 5 }, if d5 { 10 } else { 5 }),
            Token::Star => (BinOp::Mul, if d5 { 11 } else { 6 }, if d5 { 11 } else { 6 }),
            Token::Slash => (BinOp::Div, if d5 { 11 } else { 6 }, if d5 { 11 } else { 6 }),
            Token::SlashSlash if d55 => (BinOp::Idiv, 11, 11),
            Token::Percent if d55 => (BinOp::Mod, 11, 11),
            Token::Caret => {
                if d5 {
                    (BinOp::Pow, 14, 13)
                } else {
                    (BinOp::Pow, 9, 8)
                }
            }
            _ => return None,
        })
    }

    fn subexpr(&mut self, limit: u8) -> R<Expr> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.err("chunk has too many syntax levels");
        }
        let r = self.subexpr_inner(limit);
        self.depth -= 1;
        r
    }

    fn subexpr_inner(&mut self, limit: u8) -> R<Expr> {
        let line = self.line();
        let unary = if self.d5x() { 12 } else { 7 };
        let un = match self.peek() {
            Token::Not => Some(UnOp::Not),
            Token::Minus => Some(UnOp::Neg),
            Token::Hash if self.d55() => Some(UnOp::Len),
            Token::Tilde if self.d55() => Some(UnOp::BNot),
            _ => None,
        };
        let mut left = if let Some(op) = un {
            self.bump();
            let e = self.subexpr(unary)?;
            Expr::Un(op, Box::new(e), line)
        } else {
            self.simple()?
        };
        while let Some((op, l, r)) = self.binop() {
            if l <= limit {
                break;
            }
            let line = self.line();
            self.bump();
            let rhs = self.subexpr(r)?;
            left = Expr::Bin(op, Box::new(left), Box::new(rhs), line);
        }
        Ok(left)
    }

    fn simple(&mut self) -> R<Expr> {
        Ok(match self.peek().clone() {
            Token::Number(n) => {
                self.bump();
                Expr::Num(n)
            }
            Token::Int(i) => {
                self.bump();
                Expr::Int(i)
            }
            Token::Str(s) => {
                self.bump();
                Expr::Str(s)
            }
            Token::Nil => {
                self.bump();
                Expr::Nil
            }
            Token::True => {
                self.bump();
                Expr::True
            }
            Token::False => {
                self.bump();
                Expr::False
            }
            Token::Ellipsis => {
                if self.d55() {
                    self.bump();
                    Expr::Vararg
                } else if self.d5x() {
                    // Lua 5.0 has no `...` expression: the extra arguments are the `arg`
                    // table (§2.5.8). The reference reads it as a variable and reports
                    // `<name> or '(' expected`.
                    return self.err("<name> or '(' expected");
                } else {
                    return self.err("cannot use '...' outside a vararg function");
                }
            }
            Token::LBrace => self.table()?,
            Token::Function => {
                let line = self.line();
                self.bump();
                Expr::Function(self.func_body("anonymous".into(), line, false)?)
            }
            _ => self.suffixed()?,
        })
    }

    fn primary(&mut self) -> R<Expr> {
        match self.peek().clone() {
            Token::Name(n) => {
                self.bump();
                if self.d == Dialect::Lua40 && n == "arg" && self.resolve("arg", true).is_none() {
                    let fs = self.fs();
                    if fs.vararg {
                        fs.uses_arg = true;
                    }
                }
                if self.resolve(&n, false).is_none() {
                    self.check_global_read(&n)?;
                }
                Ok(Expr::Name(n))
            }
            Token::LParen => {
                self.bump();
                let e = self.expr()?;
                self.expect(Token::RParen)?;
                Ok(Expr::Paren(Box::new(e)))
            }
            Token::Percent if self.d == Dialect::Lua40 => {
                self.bump();
                let n = self.name()?;
                // The local of an enclosing function this freezes, if any.
                let local = match self.resolve(&n, false) {
                    Some((lvl, id, _)) if lvl > 0 => Some(id),
                    Some((_, id, _)) => Some(id),
                    None => None,
                };
                let fs = self.fs();
                if !fs.frozen.iter().any(|f| f.name == n) {
                    fs.frozen.push(Frozen {
                        name: n.clone(),
                        local,
                    });
                }
                Ok(Expr::Upval(n))
            }
            _ => self.err("unexpected symbol"),
        }
    }

    fn suffixed(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            let line = self.line();
            match self.peek().clone() {
                Token::Dot => {
                    self.bump();
                    let k = self.name()?;
                    e = Expr::Index(Box::new(e), Box::new(Expr::Str(k.into_bytes())));
                }
                Token::LBracket => {
                    self.bump();
                    let k = self.expr()?;
                    self.expect(Token::RBracket)?;
                    e = Expr::Index(Box::new(e), Box::new(k));
                }
                Token::Colon => {
                    self.bump();
                    let m = self.name()?;
                    let args = self.call_args()?;
                    e = Expr::Method(Box::new(e), m, args, line);
                }
                Token::LParen | Token::LBrace | Token::Str(_) => {
                    let args = self.call_args()?;
                    e = Expr::Call(Box::new(e), args, line);
                }
                _ => return Ok(e),
            }
        }
    }

    fn call_args(&mut self) -> R<Vec<Expr>> {
        match self.peek().clone() {
            Token::Str(s) => {
                self.bump();
                Ok(vec![Expr::Str(s)])
            }
            Token::LBrace => Ok(vec![self.table()?]),
            Token::LParen => {
                self.bump();
                let args = if *self.peek() == Token::RParen {
                    Vec::new()
                } else {
                    self.expr_list()?
                };
                self.expect(Token::RParen)?;
                Ok(args)
            }
            _ => self.err("function arguments expected"),
        }
    }

    fn table(&mut self) -> R<Expr> {
        self.expect(Token::LBrace)?;
        let mut fields = Vec::new();
        while *self.peek() != Token::RBrace {
            match self.peek().clone() {
                Token::LBracket => {
                    self.bump();
                    let k = self.expr()?;
                    self.expect(Token::RBracket)?;
                    self.expect(Token::Eq)?;
                    fields.push(Field::Keyed(k, self.expr()?));
                }
                Token::Name(n) if *self.peek_at(1) == Token::Eq => {
                    self.bump();
                    self.bump();
                    fields.push(Field::Keyed(Expr::Str(n.into_bytes()), self.expr()?));
                }
                _ => fields.push(Field::Pos(self.expr()?)),
            }
            if !self.accept(&Token::Comma) && !self.accept(&Token::Semi) {
                break;
            }
        }
        self.expect(Token::RBrace)?;
        Ok(Expr::Table(fields))
    }
}
