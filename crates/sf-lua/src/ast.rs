// SPDX-License-Identifier: GPL-3.0-or-later
//! The syntax tree: what the parser produces and the interpreter runs.
//!
//! Names are byte strings, as everywhere in this crate. Variables are **resolved at parse
//! time** the way Lua 4.0's compiler does it, so the interpreter never has to walk a scope
//! chain: a [`VarRef`] is either a slot in the current call frame, a global lookup, or an
//! upvalue frozen at closure instantiation.
//!
//! The upvalue indirection is Lua 4.0's own mechanism, not a port: a nested function may not
//! read an enclosing local directly (`cannot access a variable in outer scope`), only its
//! frozen value through `%name` (`src` of the reference: §4.6 of the pinned manual).

/// An identifier as bytes.
pub type Name = Vec<u8>;

/// Where a variable lives, decided by the parser.
#[derive(Clone, Debug, PartialEq)]
pub enum VarRef {
    /// A local: a slot in the call frame of the function that declares it.
    Local(usize),
    /// A global: an entry in the globals table, looked up when the expression runs.
    Global(Name),
    /// An upvalue: the *frozen* value of an outer name, captured when the closure was made.
    Upvalue(usize),
}

/// A binary operator. `%` is deliberately absent: Lua 4.0 lexes it but its grammar has no
/// modulo operator (the reference rejects `7 % 3` with "`)' expected"); `%` is the upvalue
/// sigil instead.
///
/// `And` and `Or` share one precedence level — the reference parses `1 or 2 and 3` as
/// `(1 or 2) and 3`, unlike 5.x — so they live here rather than as separate node kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
}

impl BinOp {
    /// Binding strength: 1 (`and`/`or`) to 5 (`* /`). `^` binds tighter than any unary
    /// operator and is not placed on this scale.
    pub fn precedence(self) -> u8 {
        match self {
            BinOp::And | BinOp::Or => 1,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => 2,
            BinOp::Concat => 3,
            BinOp::Add | BinOp::Sub => 4,
            BinOp::Mul | BinOp::Div => 5,
            BinOp::Pow => 6,
        }
    }
}

/// A unary operator. There is no `#`: Lua 4.0 has no length operator, only `getn`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

/// One field of a table constructor.
#[derive(Clone, Debug)]
pub enum Field {
    /// `{1, 2, 3}` — the positional part.
    List(Expr),
    /// `{x = 1}` — sugar for `{["x"] = 1}`.
    Named(Name, Expr),
    /// `{[k] = v}`.
    Keyed(Expr, Expr),
}

/// An expression.
#[derive(Clone, Debug)]
pub enum Expr {
    Nil,
    Num(f64),
    Str(Vec<u8>),
    /// `...` — the vararg marker. It is accepted in a parameter list but is **not** an
    /// expression in 4.0 (the reference refuses `return ...`), so this variant exists only
    /// to place the marker; nothing else may use it.
    Varargs,
    Var(VarRef),
    /// `%name` — an upvalue read.
    Upval(VarRef),
    Index(Box<Expr>, Box<Expr>),
    Function(Rc<FunctionProto>),
    Table(Vec<Field>),
    Call(Box<Expr>, Vec<Expr>),
    /// A method call obj:name(args), which is obj.name(obj, args).
    Method(Box<Expr>, Name, Vec<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Un(UnOp, Box<Expr>),
}

/// A statement.
#[derive(Clone, Debug)]
pub enum Stat {
    /// A call used as a statement.
    Call(Expr),
    /// `varlist = exprlist`.
    Assign(Vec<Expr>, Vec<Expr>),
    Do(Block),
    While(Expr, Block),
    Repeat(Block, Expr),
    If(Vec<(Expr, Block)>, Option<Box<Block>>),
    /// `for name = e1, e2 [, e3] do … end`
    NumFor(Name, Expr, Expr, Option<Expr>, Block),
    /// `for namelist in explist do … end`
    GenFor(Vec<Name>, Vec<Expr>, Block),
    /// `function a.b.c:d() body end` — the target is an index expression.
    Function(Expr, FunctionProto),
    /// `local name {, name} [= exprlist]`
    Local(Vec<Name>, Vec<Expr>),
    Return(Vec<Expr>),
    Break,
}

/// A statement with the source line it starts on: the line a traceback names while the
/// statement runs. The reference's bytecode keeps `lineinfo` per instruction for the same reason.
///
/// The lines live beside [`Block::stats`] rather than inside each [`Stat`], so every reader of the
/// tree (the surface scanners included) keeps matching `Stat` directly.
#[derive(Clone, Debug, Default)]
pub struct Block {
    pub stats: Vec<Stat>,
    /// The line `stats[i]` starts on; shorter than `stats` when a statement's line is unknown.
    pub lines: Vec<u32>,
}

impl Block {
    pub fn new() -> Block {
        Block::default()
    }

    /// Append `kind`, which starts on `line`.
    pub fn push(&mut self, line: usize, kind: Stat) {
        self.stats.push(kind);
        self.lines.push(u32::try_from(line).unwrap_or(u32::MAX));
    }

    /// The line `stats[i]` starts on, or 0 when the parser did not record it.
    pub fn line_of(&self, i: usize) -> u32 {
        self.lines.get(i).copied().unwrap_or(0)
    }
}

/// A compiled function body: parameters, the vararg flag, the upvalues it freezes, and
/// the block it runs.
#[derive(Clone, Debug)]
pub struct FunctionProto {
    pub name: Rc<str>,
    /// The chunk the function was compiled from, as error messages name it.
    pub source: Rc<str>,
    /// The line the function starts on (0 for the `main` chunk / unknown).
    pub line: u32,
    pub params: Vec<Name>,
    pub is_vararg: bool,
    pub body: Block,
    /// What each `%name` in the body freezes, in first-appearance order. `from` is where the
    /// value came from *in the enclosing function at the instant of creation*: a local slot
    /// of the frame that was running, or a global.
    pub upvalues: Vec<Upvalue>,
}

/// One frozen upvalue: the name as the script spells it, and where it was read from.
#[derive(Clone, Debug)]
pub struct Upvalue {
    pub name: Name,
    pub from: VarRef,
}

use std::rc::Rc;

/// A whole chunk: the main function. Its locals are the chunk's locals, and the reference
/// refuses `%name` inside it (`cannot access upvalue in main`).
#[derive(Debug)]
pub struct Chunk {
    pub name: String,
    pub proto: FunctionProto,
}
