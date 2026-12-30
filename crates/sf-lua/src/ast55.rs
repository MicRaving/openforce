// SPDX-License-Identifier: GPL-3.0-or-later
//! The syntax tree of the Lua 5.5 front end (`docs/spec/LUA-55-PLAN.md` §6.1).
//!
//! Unlike the 4.0 tree (`crate::ast`), names stay names: variables are resolved when they
//! run, through a chain of environments, because 5.x closures capture variables **by
//! reference**. The same tree also carries what a 4.0 source needs to be printed back as
//! 5.5 (`Expr::Upval`, the legacy table `for`, the implicit `arg`), which is what the
//! migration tool (`sf-luamigrate`) reads.

use std::rc::Rc;

pub type Block = Vec<Stat>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attr {
    None,
    /// `<const>`: assignment is a syntax error.
    Const,
    /// `<close>`: `__close` runs when the declaring block exits.
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Idiv,
    Mod,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Band,
    Bor,
    Bxor,
    Shl,
    Shr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    Len,
    BNot,
}

#[derive(Clone, Debug)]
pub enum Field {
    /// `expr` - the next array slot.
    Pos(Expr),
    /// `[key] = value` and `name = value` (the key is then a string constant).
    Keyed(Expr, Expr),
}

#[derive(Clone, Debug)]
pub enum Expr {
    Nil,
    True,
    False,
    Int(i64),
    Num(f64),
    Str(Vec<u8>),
    Vararg,
    Name(String),
    /// `%name` of a 4.0 source. The runtime reads it like a plain name.
    Upval(String),
    Index(Box<Expr>, Box<Expr>),
    /// callee, arguments, line
    Call(Box<Expr>, Vec<Expr>, usize),
    /// receiver, method, arguments, line
    Method(Box<Expr>, String, Vec<Expr>, usize),
    Function(Rc<Func>),
    Bin(BinOp, Box<Expr>, Box<Expr>, usize),
    Un(UnOp, Box<Expr>, usize),
    Table(Vec<Field>),
    /// `( expr )`: truncates a multi-value expression to one value.
    Paren(Box<Expr>),
}

#[derive(Clone, Debug)]
pub enum Stat {
    Call(Expr),
    Assign(Vec<Expr>, Vec<Expr>),
    Local(Vec<(String, Attr)>, Vec<Expr>),
    LocalFunction(String, Rc<Func>),
    Do(Block),
    While(Expr, Block),
    Repeat(Block, Expr),
    If(Vec<(Expr, Block)>, Option<Block>),
    NumFor(String, Expr, Expr, Option<Expr>, Block),
    /// names, explist, body, `legacy` (a 4.0 `for k,v in table do`, iterated like `pairs`)
    GenFor(Vec<String>, Vec<Expr>, Block, bool),
    Return(Vec<Expr>),
    Break,
    Goto(String),
    /// `::name::`, with the number of locals active there: a `goto` that lands on it
    /// restores the scope it names ([`crate::interp55`]).
    Label(String, usize),
    /// `global a, b = ...` (no initialisers: a pure declaration, which binds nothing).
    GlobalDecl(Vec<String>, Vec<Expr>),
}

/// A name a 4.0 closure froze with `%name`.
#[derive(Clone, Debug)]
pub struct Frozen {
    pub name: String,
    /// The id of the local it freezes (an index into [`Chunk::assigned`]); `None` for a
    /// global.
    pub local: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    pub line: usize,
    /// The chunk the function was compiled from, as error messages name it (`scripts-r70`).
    pub source: Rc<str>,
    pub params: Vec<String>,
    pub vararg: bool,
    /// `function f(...t)` - the 5.5 named vararg table.
    pub vararg_name: Option<String>,
    pub body: Block,
    /// 4.0 only: the `%name` captures of this function.
    pub frozen: Vec<Frozen>,
    /// 4.0 only: the body reads the implicit `arg` table of a vararg function.
    pub uses_arg: bool,
    /// 4.0 only: names the function declares itself (params and locals), so the printer can
    /// tell when a plain name would capture the wrong variable.
    pub declared: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Chunk {
    pub name: String,
    pub main: Rc<Func>,
    /// 4.0 only: per local id, whether it is assigned after its declaration (so a by-reference
    /// capture would observe a change the frozen `%name` did not).
    pub assigned: Vec<bool>,
}
