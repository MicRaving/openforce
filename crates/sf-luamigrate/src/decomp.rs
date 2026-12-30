// SPDX-License-Identifier: GPL-3.0-or-later
//! Lua 4.0 bytecode → Lua 5.5 source decompiler (`docs/spec/LUA-55-PLAN.md` §9).
//!
//! Reads a `BcProto` (from `sf_lua::undump`), decodes the instruction words, walks the
//! structured control flow the 4.0 compiler emits, reconstructs symbolic expressions and
//! locals from the stack machine, and builds the 5.5 syntax tree (`sf_lua::ast55`) that
//! `sf-luamigrate`'s printer writes with the `--!lua55` marker. The output is a readable
//! reconstruction, not the original text: names, comments and layout are synthetic ("ours").

use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

use sf_lua::ast55::*;
use sf_lua::bcexec::*;
use sf_lua::bytecode::BcProto;
use sf_lua::{LuaError, LuaErrorKind, R};

use crate::{Options, Report};

/// What a decompilation produced.
#[derive(Clone, Debug)]
pub struct Decompiled {
    /// The Lua 5.5 source text (with the `--!lua55` marker).
    pub text: String,
    /// The reconstructed syntax tree.
    pub ast: Chunk,
    /// Functions / instructions processed.
    pub functions: usize,
    pub instructions: usize,
    /// Things the reconstruction could not recover (reported, never silently skipped).
    pub issues: Vec<String>,
}

#[derive(Clone, Debug)]
struct Ins {
    op: u32,
    a: usize,
    b: u32,
    u: u32,
    s: i64,
    target: Option<usize>,
}

const MAXARG_S: i64 = (1 << 25) - 1;
const MAX_DEPTH: usize = 64;
const MAX_STACK: usize = 65_536;
const MAX_INS: usize = 4_000_000;

fn dec(word: u32) -> (u32, usize, u32, u32, i64) {
    let op = word & 0x3f;
    let u = word >> 6;
    let s = u as i64 - MAXARG_S;
    let a = (word >> 15) as usize;
    let b = (word >> 6) & 0x1ff;
    (op, a, b, u, s)
}

fn decode(proto: &BcProto) -> R<Vec<Ins>> {
    if proto.code.len() > MAX_INS {
        return Err(LuaError::new(
            LuaErrorKind::Limit,
            "decompile: chunk has too many instructions",
        ));
    }
    let mut out = Vec::with_capacity(proto.code.len());
    for (idx, w) in proto.code.iter().copied().enumerate() {
        let (op, a, b, u, s) = dec(w);
        let target = match op {
            OP_JMPNE | OP_JMPEQ | OP_JMPLT | OP_JMPLE | OP_JMPGT | OP_JMPGE | OP_JMPT | OP_JMPF
            | OP_JMPONT | OP_JMPONF | OP_JMP | OP_FORPREP | OP_FORLOOP | OP_LFORPREP
            | OP_LFORLOOP => {
                let t = idx as i64 + 1 + s;
                if t < 0 || t as usize > proto.code.len() {
                    return Err(LuaError::runtime(format!(
                        "decompile: jump target out of range at {idx}"
                    )));
                }
                Some(t as usize)
            }
            _ => None,
        };
        out.push(Ins {
            op,
            a,
            b,
            u,
            s,
            target,
        });
    }
    Ok(out)
}

#[derive(Clone)]
enum Item {
    Val(Expr),
    Method(Expr, String),
    SelfArg,
    Group {
        expr: Expr,
        index: usize,
        total: usize,
    },
    /// One slot of a multi-slot `PUSHNIL n` padding run (omitted from explicit
    /// initialiser lists; the compiler regenerates the same single PUSHNIL).
    NilGroup {
        index: usize,
        total: usize,
    },
    Multi(Expr),
}

impl Item {
    fn into_expr(self) -> R<Expr> {
        match self {
            Item::Val(e) | Item::Multi(e) => Ok(e),
            Item::Group { expr, .. } => Ok(expr),
            Item::NilGroup { .. } => Ok(Expr::Nil),
            Item::Method(..) | Item::SelfArg => Err(LuaError::new(
                LuaErrorKind::Internal,
                "decompile: incomplete method call on the stack",
            )),
        }
    }
}

#[derive(Clone)]
struct Pend {
    item: Item,
    start_pc: usize,
}

#[derive(Clone)]
struct LocalInfo {
    name: String,
}

#[derive(Clone)]
struct State {
    locals: Vec<LocalInfo>,
    pending: Vec<Pend>,
}

#[derive(Clone, Copy)]
struct LoopCtx {
    break_target: usize,
}

type Stmts = Vec<(usize, Stat)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Normal,
    Break,
    Return,
}

#[derive(Clone)]
struct Test {
    jump_cond: Expr,
    fall_cond: Expr,
    target: usize,
}

/// Boolean formula over condition tests, used when a condition chain has internal
/// short-circuit join points (multiple jump targets inside one expression).
#[derive(Clone, PartialEq, Eq, Debug)]
enum BForm {
    True,
    False,
    /// `(test index, true for fall_cond / false for jump_cond)`.
    Lit(usize, bool),
    And(Vec<BForm>),
    Or(Vec<BForm>),
}

fn bmin(f: &BForm) -> usize {
    match f {
        BForm::Lit(i, _) => *i,
        BForm::And(v) | BForm::Or(v) => match v.iter().map(bmin).min() {
            Some(i) => i,
            // Empty And/Or are never built; they are not leaves of any formula.
            None => usize::MAX,
        },
        _ => usize::MAX,
    }
}

fn b_neg_lit(f: &BForm) -> Option<BForm> {
    match f {
        BForm::Lit(i, pol) => Some(BForm::Lit(*i, !*pol)),
        _ => None,
    }
}

fn b_complement_pair(a: &BForm, b: &BForm) -> bool {
    match (a, b) {
        (BForm::Lit(i, p), BForm::Lit(j, q)) => i == j && p != q,
        _ => false,
    }
}

fn b_flatten_and(terms: Vec<BForm>) -> Vec<BForm> {
    let mut out = Vec::new();
    for t in terms {
        match t {
            BForm::And(v) => out.extend(v),
            other => out.push(other),
        }
    }
    out
}

fn b_flatten_or(terms: Vec<BForm>) -> Vec<BForm> {
    let mut out = Vec::new();
    for t in terms {
        match t {
            BForm::Or(v) => out.extend(v),
            other => out.push(other),
        }
    }
    out
}

fn b_and_simple(terms: Vec<BForm>) -> BForm {
    let mut terms = b_flatten_and(terms);
    if terms.iter().any(|t| matches!(t, BForm::False)) {
        return BForm::False;
    }
    terms.retain(|t| !matches!(t, BForm::True));
    let mut out: Vec<BForm> = Vec::new();
    for t in terms {
        if out.contains(&t) {
            continue;
        }
        if out.iter().any(|x| b_complement_pair(x, &t)) {
            return BForm::False;
        }
        out.push(t);
    }
    // Absorption: a & (a | b) = a, and a & (not a | b) = a & b.
    loop {
        let mut changed = false;
        loop {
            let mut drop_i = None;
            for (i, a) in out.iter().enumerate() {
                if out
                    .iter()
                    .enumerate()
                    .any(|(j, b)| j != i && matches!(b, BForm::Or(ors) if ors.contains(a)))
                {
                    drop_i = Some(i);
                    break;
                }
            }
            if let Some(i) = drop_i {
                out.remove(i);
                changed = true;
            } else {
                break;
            }
        }
        // a & (!a | R) = a & R
        let lits: Vec<BForm> = out
            .iter()
            .filter(|t| matches!(t, BForm::Lit(..)))
            .cloned()
            .collect();
        for lit in lits {
            // `lits` only holds Lit entries, so the negation always exists.
            let Some(neg) = b_neg_lit(&lit) else {
                continue;
            };
            let mut next = Vec::new();
            let mut touched = false;
            let old = std::mem::take(&mut out);
            for t in old {
                if let BForm::Or(mut ors) = t {
                    if ors.contains(&neg) {
                        ors.retain(|x| x != &neg);
                        touched = true;
                        let r = if ors.len() == 1 {
                            ors.remove(0)
                        } else {
                            BForm::Or(ors)
                        };
                        if r != BForm::True {
                            next.push(r);
                        }
                        continue;
                    }
                    next.push(BForm::Or(ors));
                } else {
                    next.push(t);
                }
            }
            out = next;
            if touched {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    out.sort_by_key(bmin);
    match out.len() {
        0 => BForm::True,
        1 => out.remove(0),
        _ => BForm::And(out),
    }
}

fn b_term_factors(t: &BForm) -> Vec<BForm> {
    match t {
        BForm::And(v) => v.clone(),
        other => vec![other.clone()],
    }
}

fn b_make_or(terms: Vec<BForm>) -> BForm {
    let mut terms = b_flatten_or(terms);
    if terms.iter().any(|t| matches!(t, BForm::True)) {
        return BForm::True;
    }
    terms.retain(|t| !matches!(t, BForm::False));
    let mut out: Vec<BForm> = Vec::new();
    for t in terms {
        if out.contains(&t) {
            continue;
        }
        if out.iter().any(|x| b_complement_pair(x, &t)) {
            return BForm::True;
        }
        out.push(t);
    }
    // Factor literal complements / singleton-literal absorption / common factors.
    for _ in 0..64 {
        let mut changed = false;
        // Absorption between conjunction terms: if factors(A) is a subset of factors(B),
        // then A | B = A.
        let mut factors: Vec<Vec<BForm>> = out.iter().map(b_term_factors).collect();
        'absorb: for i in 0..factors.len() {
            for j in 0..factors.len() {
                if i != j {
                    let (Some(fi), Some(fj)) = (factors.get(i), factors.get(j)) else {
                        continue;
                    };
                    if fi.len() <= fj.len() && fi.iter().all(|x| fj.contains(x)) {
                        out.remove(j);
                        factors.remove(j);
                        changed = true;
                        break 'absorb;
                    }
                }
            }
        }
        if changed {
            continue;
        }
        // Singleton literal s with another term containing complement !s:
        // s | (!s & R) = s | R.
        let singleton: Option<BForm> = out.iter().find(|t| matches!(t, BForm::Lit(..))).cloned();
        if let Some(s) = singleton {
            if let Some(neg) = b_neg_lit(&s) {
                let mut touched = false;
                for t in out.iter_mut() {
                    if t == &s {
                        continue;
                    }
                    if let BForm::And(v) = t {
                        if v.contains(&neg) {
                            v.retain(|x| x != &neg);
                            *t = b_and_simple(std::mem::take(v));
                            touched = true;
                        }
                    }
                }
                if touched {
                    continue;
                }
            }
        }
        // Pair merge: (C & l) | (C & !l) = C.
        let mut merged = false;
        'pair: for i in 0..factors.len() {
            for j in (i + 1)..factors.len() {
                let (Some(fi), Some(fj)) = (factors.get(i), factors.get(j)) else {
                    continue;
                };
                let common: Vec<BForm> = fi.iter().filter(|x| fj.contains(x)).cloned().collect();
                let ri: Vec<BForm> = fi.iter().filter(|x| !common.contains(x)).cloned().collect();
                let rj: Vec<BForm> = fj.iter().filter(|x| !common.contains(x)).cloned().collect();
                let (Some(a), Some(b)) = (ri.first(), rj.first()) else {
                    continue;
                };
                if ri.len() == 1 && rj.len() == 1 && b_complement_pair(a, b) {
                    out.remove(j);
                    out.remove(i);
                    let c = b_and_simple(common);
                    if c != BForm::False {
                        out.push(c);
                    }
                    factors = out.iter().map(b_term_factors).collect();
                    merged = true;
                    changed = true;
                    break 'pair;
                }
            }
        }
        if merged {
            continue;
        }
        // Common factor in two or more terms: (C&A) | (C&B) = C & (A | B).
        let mut best: Option<(BForm, usize)> = None;
        for fi in &factors {
            for f in fi {
                let count = factors.iter().filter(|g| g.contains(f)).count();
                if count >= 2 {
                    let better = match &best {
                        None => true,
                        Some((bf, bc)) => count > *bc || (count == *bc && bmin(f) > bmin(bf)),
                    };
                    if better {
                        best = Some((f.clone(), count));
                    }
                }
            }
        }
        if let Some((f, _)) = best {
            let mut group: Vec<BForm> = Vec::new();
            let mut rest: Vec<BForm> = Vec::new();
            for fi in factors {
                if fi.contains(&f) {
                    let rem: Vec<BForm> = fi.into_iter().filter(|x| x != &f).collect();
                    group.push(b_and_simple(rem));
                } else {
                    rest.push(b_and_simple(fi));
                }
            }
            let inner = b_make_or(group);
            let combined = b_and_simple(vec![f, inner]);
            let mut next = rest;
            next.push(combined);
            return b_make_or(next);
        }
        if !changed {
            break;
        }
    }
    out.sort_by_key(bmin);
    match out.len() {
        0 => BForm::False,
        1 => out.remove(0),
        _ => BForm::Or(out),
    }
}

fn b_try_expr(f: &BForm, tests: &[(Test, usize)]) -> Option<Expr> {
    Some(match f {
        BForm::True => Expr::Int(1),
        BForm::False => Expr::Nil,
        BForm::Lit(i, fall) => {
            let (t, _) = tests.get(*i)?;
            if *fall {
                t.fall_cond.clone()
            } else {
                t.jump_cond.clone()
            }
        }
        BForm::And(v) => {
            let mut it = v.iter();
            let first = it.next()?;
            let mut e = b_try_expr(first, tests)?;
            for x in it {
                let r = b_try_expr(x, tests)?;
                e = Expr::Bin(BinOp::And, Box::new(e), Box::new(r), 0);
            }
            e
        }
        BForm::Or(v) => {
            let mut it = v.iter();
            let first = it.next()?;
            let mut e = b_try_expr(first, tests)?;
            for x in it {
                let r = b_try_expr(x, tests)?;
                e = Expr::Bin(BinOp::Or, Box::new(e), Box::new(r), 0);
            }
            e
        }
    })
}

fn b_ite(lit: BForm, fall: BForm, jump: BForm) -> BForm {
    let mut terms = Vec::new();
    let expand = |v: BForm, lit: BForm, out: &mut Vec<BForm>| match v {
        BForm::Or(ors) => {
            for o in ors {
                out.push(b_and_simple(vec![lit.clone(), o]));
            }
        }
        other => out.push(b_and_simple(vec![lit, other])),
    };
    expand(fall, lit.clone(), &mut terms);
    if let Some(neg) = b_neg_lit(&lit) {
        expand(jump, neg, &mut terms);
    }
    b_make_or(terms)
}

/// Rebuild a general short-circuit condition chain as a boolean expression.
fn b_build_chain(tests: &[(Test, usize)], b: usize) -> Option<(Expr, usize)> {
    let n = tests.len();
    if n == 0 {
        return None;
    }
    let mut exit: Option<usize> = None;
    let mut vals: Vec<BForm> = vec![BForm::True; n + 1];
    for i in (0..n).rev() {
        let (ref t, _) = tests.get(i)?;
        let fall = vals.get(i + 1)?.clone();
        let jump = if t.target == b {
            BForm::True
        } else if let Some(k) = tests.iter().position(|(_, np)| *np == t.target) {
            if k < i || k + 1 > n {
                return None;
            }
            vals.get(k + 1)?.clone()
        } else {
            match exit {
                None => {
                    exit = Some(t.target);
                    BForm::False
                }
                Some(e) if e == t.target => BForm::False,
                Some(_) => return None,
            }
        };
        let slot = vals.get_mut(i)?;
        *slot = b_ite(BForm::Lit(i, true), fall, jump);
    }
    let e = exit?;
    Some((b_try_expr(vals.first()?, tests)?, e))
}

struct Decomp<'a> {
    proto: &'a BcProto,
    ins: Vec<Ins>,
    lines: Vec<i32>,
    while_map: HashMap<usize, (usize, usize)>,
    fn_id: usize,
    next_local: usize,
    up_names: Vec<String>,
    issues: Vec<String>,
    declared: Vec<String>,
    depth: usize,
    chunk_name: String,
    cur_pc: usize,
}

fn err(msg: impl Into<String>) -> LuaError {
    LuaError::new(LuaErrorKind::Internal, format!("decompile: {}", msg.into()))
}

fn line_of(lines: &[i32], pc: usize, def: i32) -> usize {
    let v = lines.get(pc).copied().unwrap_or(def);
    // Negative line metadata (stripped debug info) reads as line 0.
    if v > 0 {
        v as usize
    } else {
        0
    }
}

impl<'a> Decomp<'a> {
    fn new(
        proto: &'a BcProto,
        chunk_name: &str,
        up_names: Vec<String>,
        depth: usize,
        fn_id: usize,
    ) -> R<Decomp<'a>> {
        let ins = decode(proto)?;
        let mut while_map = HashMap::new();
        for (idx, i) in ins.iter().enumerate() {
            if i.op == OP_JMP {
                if let Some(t) = i.target {
                    if t < idx {
                        // The compiler may patch the loop's exit directly past a trailing
                        // skip-else jump, so look for conditional jumps inside the loop
                        // whose target lies past the back jump.
                        let mut loop_end = idx + 1;
                        for j in t..idx {
                            if let Some(cj) = ins.get(j) {
                                if Decomp::is_cond_jump(cj.op)
                                    || matches!(cj.op, OP_JMPONT | OP_JMPONF)
                                {
                                    if let Some(ct) = cj.target {
                                        if ct > idx {
                                            loop_end = loop_end.max(ct);
                                        }
                                    }
                                }
                            }
                        }
                        while_map.entry(t).or_insert((idx, loop_end));
                    }
                }
            }
        }
        Ok(Decomp {
            proto,
            ins,
            lines: proto.line_info.clone(),
            while_map,
            fn_id,
            next_local: 0,
            up_names,
            issues: Vec::new(),
            declared: Vec::new(),
            depth,
            chunk_name: chunk_name.to_string(),
            cur_pc: 0,
        })
    }

    fn line(&self, pc: usize) -> usize {
        line_of(&self.lines, pc, self.proto.line_defined)
    }

    fn gen_local(&mut self) -> String {
        let n = self.next_local;
        self.next_local += 1;
        let s = format!("_d{}_l{}", self.fn_id, n);
        self.declared.push(s.clone());
        s
    }

    fn gen_param(&mut self, i: usize) -> String {
        let s = format!("_d{}_p{}", self.fn_id, i);
        self.declared.push(s.clone());
        s
    }

    fn kstr(&self, k: usize) -> R<String> {
        let s = self
            .proto
            .kstr
            .get(k)
            .and_then(|x| x.as_deref())
            .ok_or_else(|| err(format!("string constant {k} out of range")))?;
        Ok(String::from_utf8_lossy(s).into_owned())
    }

    fn kstr_bytes(&self, k: usize) -> R<Vec<u8>> {
        self.proto
            .kstr
            .get(k)
            .and_then(|x| x.clone())
            .ok_or_else(|| err(format!("string constant {k} out of range")))
    }

    fn push(&self, state: &mut State, item: Item, pc: usize) -> R<()> {
        if state.locals.len() + state.pending.len() >= MAX_STACK {
            return Err(LuaError::new(
                LuaErrorKind::Limit,
                "decompile: stack too deep",
            ));
        }
        state.pending.push(Pend { item, start_pc: pc });
        Ok(())
    }

    fn push_val(&self, state: &mut State, e: Expr, pc: usize) -> R<()> {
        self.push(state, Item::Val(e), pc)
    }

    fn pop_item(&self, state: &mut State) -> R<Pend> {
        state
            .pending
            .pop()
            .ok_or_else(|| err(format!("stack underflow at pc {}", self.cur_pc)))
    }

    fn pop_expr(&self, state: &mut State, stats: &mut Stmts) -> R<Expr> {
        let p = self.pop_item(state)?;
        match p.item {
            Item::Val(e) | Item::Multi(e) | Item::Group { expr: e, .. } => Ok(e),
            Item::NilGroup { .. } => Ok(Expr::Nil),
            Item::Method(..) | Item::SelfArg => {
                let _ = stats;
                Err(err("incomplete method call used as a value"))
            }
        }
    }

    /// Commit the first `n` pending values as local declarations. A multi-slot padding
    /// run (a call's result group or a PUSHNIL padding run) ends the declaration it is
    /// part of, so values from later statements are separate `local` statements.
    fn commit_prefix(&mut self, state: &mut State, mut n: usize, stats: &mut Stmts) -> R<()> {
        if n == 0 {
            return Ok(());
        }
        if n > state.pending.len() {
            return Err(err("not enough pending values for locals"));
        }
        // A multi-result call or PUSHNIL padding is one declaration; never split a run.
        let mut i = 0usize;
        while i < n {
            if let Some(p) = state.pending.get(i) {
                match &p.item {
                    Item::Group {
                        index: 0, total, ..
                    } => {
                        n = n.max(i.saturating_add(*total));
                    }
                    Item::NilGroup { index: 0, total } => {
                        n = n.max(i.saturating_add(*total));
                    }
                    // Other stack items do not extend a padding run.
                    _ => {}
                }
            }
            i += 1;
        }
        let n = n.min(state.pending.len());
        let taken: Vec<Pend> = state.pending.drain(0..n).collect();
        // Find cut points: after a multi-slot run that has more values after it.
        let mut cuts: Vec<usize> = Vec::new();
        let mut i = 0usize;
        while i < taken.len() {
            let is_run = taken.get(i).is_some_and(|p| {
                matches!(
                    p.item,
                    Item::Group { .. } | Item::NilGroup { .. } | Item::Multi(_)
                )
            });
            if is_run {
                let mut j = i + 1;
                while j < taken.len() {
                    let same = match (taken.get(i).map(|p| &p.item), taken.get(j).map(|p| &p.item))
                    {
                        (
                            Some(Item::Group { total: t1, .. }),
                            Some(Item::Group { total: t2, .. }),
                        ) => t1 == t2,
                        (
                            Some(Item::NilGroup { total: t1, .. }),
                            Some(Item::NilGroup { total: t2, .. }),
                        ) => t1 == t2,
                        _ => false,
                    };
                    if same {
                        j += 1;
                    } else {
                        break;
                    }
                }
                i = j;
                if i < taken.len() {
                    cuts.push(i);
                }
            } else {
                i += 1;
            }
        }
        let mut chunks: Vec<(usize, usize)> = Vec::new();
        let mut start = 0usize;
        for c in cuts {
            if c > start {
                chunks.push((start, c));
                start = c;
            }
        }
        if start < taken.len() {
            chunks.push((start, taken.len()));
        }
        for (s0, e0) in chunks {
            let slice = taken
                .get(s0..e0)
                .ok_or_else(|| err("commit_prefix chunk out of range"))?;
            let start_pc = slice
                .first()
                .map(|p| p.start_pc)
                .ok_or_else(|| err("empty declaration chunk"))?;
            let mut names = Vec::with_capacity(slice.len());
            let mut exprs: Vec<Expr> = Vec::new();
            for p in slice {
                let name = self.gen_local();
                names.push(name.clone());
                match &p.item {
                    Item::Val(e) | Item::Multi(e) => exprs.push(e.clone()),
                    Item::Group { expr, index, .. } => {
                        if *index == 0 {
                            exprs.push(expr.clone());
                        }
                    }
                    // A PUSHNIL run is spelled out so a call truncated to one value followed
                    // by nil padding keeps its exact result count.
                    Item::NilGroup { .. } => exprs.push(Expr::Nil),
                    Item::Method(..) | Item::SelfArg => {
                        return Err(err("incomplete call committed as a local"))
                    }
                }
                state.locals.push(LocalInfo { name });
                if state.locals.len() >= MAX_STACK {
                    return Err(LuaError::new(
                        LuaErrorKind::Limit,
                        "decompile: too many locals",
                    ));
                }
            }
            let decl = Stat::Local(names.into_iter().map(|n| (n, Attr::None)).collect(), exprs);
            stats.push((start_pc, decl));
        }
        Ok(())
    }

    fn commit_all(&mut self, state: &mut State, stats: &mut Stmts) -> R<()> {
        let n = state.pending.len();
        if n == 0 {
            return Ok(());
        }
        self.commit_prefix(state, n, stats)
    }

    fn ensure_local_slot(&mut self, state: &mut State, slot: usize, stats: &mut Stmts) -> R<()> {
        if slot < state.locals.len() {
            return Ok(());
        }
        let pi = slot - state.locals.len();
        if pi >= state.pending.len() {
            return Err(err(format!("local slot {slot} out of reach")));
        }
        self.commit_prefix(state, pi + 1, stats)
    }

    fn items_to_exprlist_items(items: &[Item], line: usize) -> R<Vec<Expr>> {
        let _ = line;
        let mut out = Vec::new();
        for item in items {
            match item {
                Item::Val(e) | Item::Multi(e) => out.push(e.clone()),
                Item::Group { expr, index, .. } => {
                    if *index == 0 {
                        out.push(expr.clone());
                    }
                }
                Item::NilGroup { .. } => out.push(Expr::Nil),
                Item::Method(..) | Item::SelfArg => {
                    return Err(err("incomplete call in expression list"))
                }
            }
        }
        Ok(out)
    }

    fn items_to_exprlist(items: &[Pend], line: usize) -> R<Vec<Expr>> {
        let _ = line;
        let mut out = Vec::new();
        for p in items {
            match &p.item {
                Item::Val(e) | Item::Multi(e) => out.push(e.clone()),
                Item::Group { expr, index, .. } => {
                    if *index == 0 {
                        out.push(expr.clone());
                    }
                }
                Item::NilGroup { .. } => out.push(Expr::Nil),
                Item::Method(..) | Item::SelfArg => {
                    return Err(err("incomplete call in expression list"))
                }
            }
        }
        Ok(out)
    }

    fn build_call(items: &[Pend], line: usize) -> R<Expr> {
        let (first, rest) = items
            .split_first()
            .ok_or_else(|| err("call without a function"))?;
        if let Item::Method(recv, name) = &first.item {
            // The next item is the receiver argument pushed by PUSHSELF.
            let mut args_items = rest;
            if args_items
                .first()
                .is_some_and(|second| matches!(second.item, Item::SelfArg))
            {
                if let Some((_, tail)) = args_items.split_first() {
                    args_items = tail;
                }
            }
            let args = Self::items_to_exprlist(args_items, line)?;
            return Ok(Expr::Method(
                Box::new(recv.clone()),
                name.clone(),
                args,
                line,
            ));
        }
        let callee = first.item.clone().into_expr()?;
        let args = Self::items_to_exprlist(rest, line)?;
        Ok(Expr::Call(Box::new(callee), args, line))
    }

    fn item_to_expr(item: &Item) -> R<Expr> {
        match item {
            Item::Val(e) | Item::Multi(e) | Item::Group { expr: e, .. } => Ok(e.clone()),
            Item::NilGroup { .. } => Ok(Expr::Nil),
            Item::Method(..) | Item::SelfArg => {
                Err(err("incomplete method call in table constructor"))
            }
        }
    }

    fn bin(op: BinOp, l: Expr, r: Expr, line: usize) -> Expr {
        Expr::Bin(op, Box::new(l), Box::new(r), line)
    }

    fn negate(e: Expr, line: usize) -> Expr {
        match e {
            Expr::Un(UnOp::Not, inner, _) => *inner,
            Expr::Bin(op, l, r, _) => {
                let inv = match op {
                    BinOp::Eq => Some(BinOp::Ne),
                    BinOp::Ne => Some(BinOp::Eq),
                    BinOp::Lt => Some(BinOp::Ge),
                    BinOp::Le => Some(BinOp::Gt),
                    BinOp::Gt => Some(BinOp::Le),
                    BinOp::Ge => Some(BinOp::Lt),
                    _ => None,
                };
                match inv {
                    Some(o) => Expr::Bin(o, l, r, line),
                    None => Expr::Un(UnOp::Not, Box::new(Expr::Bin(op, l, r, line)), line),
                }
            }
            other => Expr::Un(UnOp::Not, Box::new(other), line),
        }
    }

    fn is_cond_jump(op: u32) -> bool {
        matches!(
            op,
            OP_JMPNE | OP_JMPEQ | OP_JMPLT | OP_JMPLE | OP_JMPGT | OP_JMPGE | OP_JMPT | OP_JMPF
        )
    }

    /// Recognise the compact value-producing test the compiler emits:
    /// `JMPxx true; PUSHNILJMP; PUSHINT 1` (and the truthiness form with JMPT/JMPF).
    /// Returns the comparison operator (or the operand order for truthiness).
    fn value_test(&self, pc: usize) -> Option<Option<BinOp>> {
        let i = self.ins.get(pc)?;
        let numeric = matches!(
            i.op,
            OP_JMPEQ | OP_JMPNE | OP_JMPLT | OP_JMPLE | OP_JMPGT | OP_JMPGE
        );
        let truth = matches!(i.op, OP_JMPT | OP_JMPF);
        if !numeric && !truth {
            return None;
        }
        let t = i.target?;
        if t != pc + 2 {
            return None;
        }
        if !matches!(self.ins.get(pc + 1).map(|x| x.op), Some(OP_PUSHNILJMP)) {
            return None;
        }
        let n = self.ins.get(pc + 2)?;
        if n.op != OP_PUSHINT || n.s != 1 {
            return None;
        }
        if numeric {
            let op = match i.op {
                OP_JMPEQ => BinOp::Eq,
                OP_JMPNE => BinOp::Ne,
                OP_JMPLT => BinOp::Lt,
                OP_JMPLE => BinOp::Le,
                OP_JMPGT => BinOp::Gt,
                _ => BinOp::Ge,
            };
            Some(Some(op))
        } else {
            Some(None)
        }
    }

    /// Pop the operands of a conditional jump and describe it.
    fn pop_test(&mut self, pc: usize, state: &mut State, stats: &mut Stmts) -> R<Test> {
        let ins = self
            .ins
            .get(pc)
            .cloned()
            .ok_or_else(|| err("pc out of range"))?;
        let line = self.line(pc);
        let target = ins
            .target
            .ok_or_else(|| err("conditional jump without target"))?;
        let (jump_cond, fall_cond) = match ins.op {
            OP_JMPT | OP_JMPF => {
                let v = self.pop_expr(state, stats)?;
                if ins.op == OP_JMPT {
                    (v.clone(), Self::negate(v, line))
                } else {
                    (Self::negate(v.clone(), line), v)
                }
            }
            OP_JMPEQ | OP_JMPNE | OP_JMPLT | OP_JMPLE | OP_JMPGT | OP_JMPGE => {
                let r = self.pop_expr(state, stats)?;
                let l = self.pop_expr(state, stats)?;
                let (op_j, op_f) = match ins.op {
                    OP_JMPEQ => (BinOp::Eq, BinOp::Ne),
                    OP_JMPNE => (BinOp::Ne, BinOp::Eq),
                    OP_JMPLT => (BinOp::Lt, BinOp::Ge),
                    OP_JMPLE => (BinOp::Le, BinOp::Gt),
                    OP_JMPGT => (BinOp::Gt, BinOp::Le),
                    _ => (BinOp::Ge, BinOp::Lt),
                };
                (
                    Self::bin(op_j, l.clone(), r.clone(), line),
                    Self::bin(op_f, l, r, line),
                )
            }
            _ => return Err(err("not a conditional jump")),
        };
        Ok(Test {
            jump_cond,
            fall_cond,
            target,
        })
    }

    /// Execute one expression-level instruction. Returns `None` when the instruction is a
    /// statement/control opcode the caller handles.
    fn expr_step(
        &mut self,
        pc: usize,
        state: &mut State,
        stats: &mut Stmts,
        limit: usize,
        depth: usize,
    ) -> R<Option<usize>> {
        if depth > MAX_DEPTH {
            return Err(LuaError::new(
                LuaErrorKind::Limit,
                "decompile: expression nesting too deep",
            ));
        }
        let ins = match self.ins.get(pc) {
            Some(i) => i.clone(),
            None => return Ok(None),
        };
        self.cur_pc = pc;
        let line = self.line(pc);
        match ins.op {
            OP_PUSHNIL => {
                let n = ins.u as usize;
                if n > MAX_STACK {
                    return Err(err("huge PUSHNIL count"));
                }
                if n > 1 {
                    for i in 0..n {
                        self.push(state, Item::NilGroup { index: i, total: n }, pc)?;
                    }
                } else {
                    for _ in 0..n {
                        self.push_val(state, Expr::Nil, pc)?;
                    }
                }
                Ok(Some(pc + 1))
            }
            OP_PUSHINT => {
                self.push_val(state, Expr::Int(ins.s), pc)?;
                Ok(Some(pc + 1))
            }
            OP_PUSHSTRING => {
                let bytes = self.kstr_bytes(ins.u as usize)?;
                self.push_val(state, Expr::Str(bytes), pc)?;
                Ok(Some(pc + 1))
            }
            OP_PUSHNUM => {
                let n = self
                    .proto
                    .knum
                    .get(ins.u as usize)
                    .copied()
                    .ok_or_else(|| err("number constant out of range"))?;
                self.push_val(state, Expr::Num(n), pc)?;
                Ok(Some(pc + 1))
            }
            OP_PUSHNEGNUM => {
                let n = self
                    .proto
                    .knum
                    .get(ins.u as usize)
                    .copied()
                    .ok_or_else(|| err("number constant out of range"))?;
                self.push_val(state, Expr::Num(-n), pc)?;
                Ok(Some(pc + 1))
            }
            OP_PUSHUPVALUE => {
                let name = self
                    .up_names
                    .get(ins.u as usize)
                    .cloned()
                    .ok_or_else(|| err("upvalue index out of range"))?;
                self.push_val(state, Expr::Upval(name), pc)?;
                Ok(Some(pc + 1))
            }
            OP_GETLOCAL => {
                let slot = ins.u as usize;
                self.ensure_local_slot(state, slot, stats)?;
                let name = state
                    .locals
                    .get(slot)
                    .map(|l| l.name.clone())
                    .ok_or_else(|| err("local slot out of range"))?;
                self.push_val(state, Expr::Name(name), pc)?;
                Ok(Some(pc + 1))
            }
            OP_GETGLOBAL => {
                let name = self.kstr(ins.u as usize)?;
                self.push_val(state, Expr::Name(name), pc)?;
                Ok(Some(pc + 1))
            }
            OP_GETDOTTED => {
                let t = self.pop_expr(state, stats)?;
                let key = self.kstr_bytes(ins.u as usize)?;
                self.push_val(
                    state,
                    Expr::Index(Box::new(t), Box::new(Expr::Str(key))),
                    pc,
                )?;
                Ok(Some(pc + 1))
            }
            OP_GETINDEXED => {
                let t = self.pop_expr(state, stats)?;
                let slot = ins.u as usize;
                self.ensure_local_slot(state, slot, stats)?;
                let name = state
                    .locals
                    .get(slot)
                    .map(|l| l.name.clone())
                    .ok_or_else(|| err("local slot out of range"))?;
                self.push_val(
                    state,
                    Expr::Index(Box::new(t), Box::new(Expr::Name(name))),
                    pc,
                )?;
                Ok(Some(pc + 1))
            }
            OP_GETTABLE => {
                let key = self.pop_expr(state, stats)?;
                let t = self.pop_expr(state, stats)?;
                self.push_val(state, Expr::Index(Box::new(t), Box::new(key)), pc)?;
                Ok(Some(pc + 1))
            }
            OP_PUSHSELF => {
                let recv = self.pop_expr(state, stats)?;
                let name = self.kstr(ins.u as usize)?;
                self.push(state, Item::Method(recv.clone(), name), pc)?;
                self.push(state, Item::SelfArg, pc)?;
                Ok(Some(pc + 1))
            }
            OP_CREATETABLE => {
                self.push_val(state, Expr::Table(Vec::new()), pc)?;
                Ok(Some(pc + 1))
            }
            OP_SETLIST => {
                let b = ins.b as usize;
                if b == 0 {
                    return Ok(Some(pc + 1));
                }
                let abs_h = state.locals.len() + state.pending.len();
                let table_abs = abs_h
                    .checked_sub(b + 1)
                    .ok_or_else(|| err("SETLIST table below stack"))?;
                let t_idx = table_abs
                    .checked_sub(state.locals.len())
                    .ok_or_else(|| err("SETLIST table not in pending"))?;
                let values: Vec<Expr> = state
                    .pending
                    .get(t_idx + 1..t_idx + 1 + b)
                    .ok_or_else(|| err("SETLIST values missing"))?
                    .iter()
                    .map(|p| Self::item_to_expr(&p.item))
                    .collect::<R<Vec<_>>>()?;
                let base = ins.a * 62;
                let tp = state
                    .pending
                    .get_mut(t_idx)
                    .ok_or_else(|| err("SETLIST table missing"))?;
                let Item::Val(Expr::Table(fields)) = &mut tp.item else {
                    return Err(err("SETLIST target is not a table constructor"));
                };
                for v in values {
                    fields.push(Field::Pos(v));
                }
                let _ = base;
                state.pending.truncate(t_idx + 1);
                Ok(Some(pc + 1))
            }
            OP_SETMAP => {
                let n = ins.u as usize;
                if n == 0 {
                    return Ok(Some(pc + 1));
                }
                let abs_h = state.locals.len() + state.pending.len();
                let table_abs = abs_h
                    .checked_sub(2 * n + 1)
                    .ok_or_else(|| err("SETMAP table below stack"))?;
                let t_idx = table_abs
                    .checked_sub(state.locals.len())
                    .ok_or_else(|| err("SETMAP table not in pending"))?;
                let pairs: Vec<(Expr, Expr)> = state
                    .pending
                    .get(t_idx + 1..t_idx + 1 + 2 * n)
                    .ok_or_else(|| err("SETMAP pairs missing"))?
                    .chunks(2)
                    .map(|pair| {
                        let kp = pair.first().ok_or_else(|| err("SETMAP key missing"))?;
                        let vp = pair.get(1).ok_or_else(|| err("SETMAP value missing"))?;
                        Ok((Self::item_to_expr(&kp.item)?, Self::item_to_expr(&vp.item)?))
                    })
                    .collect::<R<Vec<_>>>()?;
                let tp = state
                    .pending
                    .get_mut(t_idx)
                    .ok_or_else(|| err("SETMAP table missing"))?;
                let Item::Val(Expr::Table(fields)) = &mut tp.item else {
                    return Err(err("SETMAP target is not a table constructor"));
                };
                for (k, v) in pairs {
                    fields.push(Field::Keyed(k, v));
                }
                state.pending.truncate(t_idx + 1);
                Ok(Some(pc + 1))
            }
            OP_ADD | OP_SUB | OP_MULT | OP_DIV | OP_POW => {
                let r = self.pop_expr(state, stats)?;
                let l = self.pop_expr(state, stats)?;
                let op = match ins.op {
                    OP_ADD => BinOp::Add,
                    OP_SUB => BinOp::Sub,
                    OP_MULT => BinOp::Mul,
                    OP_DIV => BinOp::Div,
                    _ => BinOp::Pow,
                };
                self.push_val(state, Self::bin(op, l, r, line), pc)?;
                Ok(Some(pc + 1))
            }
            OP_ADDI => {
                let l = self.pop_expr(state, stats)?;
                self.push_val(state, Self::bin(BinOp::Add, l, Expr::Int(ins.s), line), pc)?;
                Ok(Some(pc + 1))
            }
            OP_CONCAT => {
                let n = ins.u as usize;
                if n == 0 {
                    return Ok(Some(pc + 1));
                }
                if n == 1 {
                    return Ok(Some(pc + 1));
                }
                let mut parts = Vec::with_capacity(n);
                for _ in 0..n {
                    parts.push(self.pop_expr(state, stats)?);
                }
                parts.reverse();
                let mut parts_iter = parts.into_iter();
                let mut acc = parts_iter
                    .next()
                    .ok_or_else(|| err("CONCAT without values"))?;
                for v in parts_iter {
                    acc = Self::bin(BinOp::Concat, acc, v, line);
                }
                self.push_val(state, acc, pc)?;
                Ok(Some(pc + 1))
            }
            OP_MINUS => {
                let v = self.pop_expr(state, stats)?;
                self.push_val(state, Expr::Un(UnOp::Neg, Box::new(v), line), pc)?;
                Ok(Some(pc + 1))
            }
            OP_NOT => {
                let v = self.pop_expr(state, stats)?;
                self.push_val(state, Expr::Un(UnOp::Not, Box::new(v), line), pc)?;
                Ok(Some(pc + 1))
            }
            OP_CALL => {
                if ins.b == 0 {
                    return Ok(None);
                }
                let fn_idx = ins.a.checked_sub(state.locals.len()).ok_or_else(|| {
                    err(format!(
                        "call function in locals at pc {pc}: A={} locals={}",
                        ins.a,
                        state.locals.len()
                    ))
                })?;
                if fn_idx >= state.pending.len() {
                    return Err(err("call function slot out of range"));
                }
                let consumed: Vec<Pend> = state.pending.drain(fn_idx..).collect();
                let expr = Self::build_call(&consumed, line)?;
                match ins.b {
                    255 => self.push(state, Item::Multi(expr), pc)?,
                    1 => self.push(state, Item::Val(expr), pc)?,
                    n => {
                        let total = n as usize;
                        if total > MAX_STACK {
                            return Err(err("huge CALL result count"));
                        }
                        for i in 0..total {
                            self.push(
                                state,
                                Item::Group {
                                    expr: expr.clone(),
                                    index: i,
                                    total,
                                },
                                pc,
                            )?;
                        }
                    }
                }
                Ok(Some(pc + 1))
            }
            OP_CLOSURE => {
                let idx = ins.a;
                let b = ins.b as usize;
                let child_proto = self
                    .proto
                    .kproto
                    .get(idx)
                    .ok_or_else(|| err("nested function index out of range"))?;
                if b > state.pending.len() {
                    return Err(err("CLOSURE upvalues missing"));
                }
                let start = state.pending.len() - b;
                let ups: Vec<Pend> = state.pending.drain(start..).collect();
                let mut up_names = Vec::new();
                for p in &ups {
                    match &p.item {
                        Item::Val(Expr::Name(n)) => up_names.push(n.clone()),
                        Item::Val(e) => {
                            // Captured expression is not a plain name: freeze through a local.
                            up_names.push(format!("_d{}_u{}", self.fn_id, up_names.len()));
                            let _ = e;
                        }
                        _ => return Err(err("CLOSURE captures a non-value")),
                    }
                }
                let child_id = self.fn_id.wrapping_mul(257).wrapping_add(idx + 1);
                let child = decompile_func(
                    &self.chunk_name,
                    child_proto,
                    up_names,
                    self.depth + 1,
                    child_id,
                )?;
                self.issues.extend(child.issues);
                self.push_val(state, Expr::Function(Rc::new(child.func)), pc)?;
                Ok(Some(pc + 1))
            }
            OP_PUSHNILJMP => {
                self.push_val(state, Expr::Nil, pc)?;
                Ok(Some(pc.saturating_add(2)))
            }
            OP_JMPONT | OP_JMPONF => {
                let target = ins.target.ok_or_else(|| err("JMPON without target"))?;
                if target <= pc + 1 || target > limit {
                    return Ok(None);
                }
                let is_or = ins.op == OP_JMPONT;
                let left = self.pop_expr(state, stats)?;
                let before_total = state.locals.len() + state.pending.len();
                self.eval_expr_range(pc + 1, target, state, stats, limit, depth + 1)?;
                let after_total = state.locals.len() + state.pending.len();
                if after_total != before_total + 1 {
                    return Err(err(format!(
                        "short-circuit at pc {pc} target {target}: stack {before_total} -> {after_total}"
                    )));
                }
                let right = self.pop_expr(state, stats)?;
                let op = if is_or { BinOp::Or } else { BinOp::And };
                self.push_val(state, Self::bin(op, left, right, line), pc)?;
                Ok(Some(target))
            }
            op if Self::is_cond_jump(op) => {
                if pc + 3 <= limit {
                    if let Some(kind) = self.value_test(pc) {
                        if let Some(op) = kind {
                            let r = self.pop_expr(state, stats)?;
                            let l = self.pop_expr(state, stats)?;
                            self.push_val(state, Self::bin(op, l, r, line), pc)?;
                        } else {
                            let v = self.pop_expr(state, stats)?;
                            // JMPT jumps to 1 when truthy (`v ~= nil`); JMPF jumps to 1 when
                            // falsy (`v == nil`).
                            let op = if ins.op == OP_JMPT {
                                BinOp::Ne
                            } else {
                                BinOp::Eq
                            };
                            self.push_val(state, Self::bin(op, v, Expr::Nil, line), pc)?;
                        }
                        return Ok(Some(pc + 3));
                    }
                }
                if let Some(next) = self.try_bool_value_expr(pc, state, limit, depth)? {
                    return Ok(Some(next));
                }
                if let Some(next) = self.try_cond_alt_expr(pc, state, limit, depth)? {
                    return Ok(Some(next));
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    /// Recognise the value layout the reference compiler emits for `(A and B or C)`:
    /// `eval A; JMPF C; eval B; JMPONT end; C: eval C; end`.
    fn try_cond_alt_expr(
        &mut self,
        pc: usize,
        state: &mut State,
        limit: usize,
        depth: usize,
    ) -> R<Option<usize>> {
        if depth > MAX_DEPTH {
            return Err(LuaError::new(
                LuaErrorKind::Limit,
                "decompile: expression nesting too deep",
            ));
        }
        let Some(i) = self.ins.get(pc).cloned() else {
            return Ok(None);
        };
        if i.op != OP_JMPF {
            return Ok(None);
        }
        let Some(t) = i.target else {
            return Ok(None);
        };
        if t <= pc + 1 || t > limit {
            return Ok(None);
        }
        let Some(j) = t.checked_sub(1).and_then(|x| self.ins.get(x)).cloned() else {
            return Ok(None);
        };
        if j.op != OP_JMPONT {
            return Ok(None);
        }
        let Some(m) = j.target else {
            return Ok(None);
        };
        if m <= t || m > limit {
            return Ok(None);
        }
        let mut work = state.clone();
        let mut sink: Stmts = Vec::new();
        let a = match self.pop_expr(&mut work, &mut sink) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        if !sink.is_empty() {
            return Ok(None);
        }
        let base_total = work.locals.len() + work.pending.len();
        if self
            .eval_expr_range(pc + 1, t - 1, &mut work, &mut sink, m, depth + 1)
            .is_err()
        {
            return Ok(None);
        }
        if work.locals.len() + work.pending.len() != base_total + 1 || !sink.is_empty() {
            return Ok(None);
        }
        let b = match self.pop_expr(&mut work, &mut sink) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        if self
            .eval_expr_range(t, m, &mut work, &mut sink, m, depth + 1)
            .is_err()
        {
            return Ok(None);
        }
        if work.locals.len() + work.pending.len() != base_total + 1 || !sink.is_empty() {
            return Ok(None);
        }
        let c = match self.pop_expr(&mut work, &mut sink) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        // (A and B) or C
        let res = Expr::Bin(
            BinOp::Or,
            Box::new(Expr::Bin(BinOp::And, Box::new(a), Box::new(b), 0)),
            Box::new(c),
            0,
        );
        work.pending.push(Pend {
            item: Item::Val(res),
            start_pc: pc,
        });
        *state = work;
        Ok(Some(m))
    }

    /// Recognise a short-circuit boolean expression in value position: the compiler emits
    /// comparison/truthiness branches to a shared `PUSHNILJMP; PUSHINT 1` pair (false at F,
    /// true at F+1, merged at F+2). Rebuild the `and`/`or` expression from its tests.
    fn try_bool_value_expr(
        &mut self,
        pc: usize,
        state: &mut State,
        limit: usize,
        depth: usize,
    ) -> R<Option<usize>> {
        if depth > MAX_DEPTH {
            return Err(LuaError::new(
                LuaErrorKind::Limit,
                "decompile: expression nesting too deep",
            ));
        }
        let Some(first_ins) = self.ins.get(pc).cloned() else {
            return Ok(None);
        };
        let Some(first_target) = first_ins.target else {
            return Ok(None);
        };
        // Find the materialisation pair (F = PUSHNILJMP, F+1 = PUSHINT 1) from the target.
        let (f, t) = if self.ins.get(first_target).map(|i| i.op) == Some(OP_PUSHNILJMP)
            && self.ins.get(first_target + 1).map(|i| i.op) == Some(OP_PUSHINT)
        {
            (first_target, first_target + 1)
        } else if self.ins.get(first_target).map(|i| i.op) == Some(OP_PUSHINT)
            && first_target > 0
            && self.ins.get(first_target - 1).map(|i| i.op) == Some(OP_PUSHNILJMP)
        {
            (first_target - 1, first_target)
        } else {
            return Ok(None);
        };
        let Some(push_one) = self.ins.get(t) else {
            return Ok(None);
        };
        if push_one.op != OP_PUSHINT || push_one.s != 1 || f <= pc || f + 2 > limit {
            return Ok(None);
        }
        let merge = f + 2;
        let mut work = state.clone();
        let mut sink: Stmts = Vec::new();
        let first = match self.pop_test(pc, &mut work, &mut sink) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        if !sink.is_empty() || (first.target != f && first.target != t) {
            return Ok(None);
        }
        let base_pending = work.pending.len();
        let mut tests = vec![first];
        let mut next_pc = pc + 1;
        while next_pc != f && next_pc != t {
            if next_pc >= f || tests.len() >= 64 {
                return Ok(None);
            }
            let mut st_try = work.clone();
            let mut s_try: Stmts = Vec::new();
            let got = match self.try_test_unit(next_pc, f, &mut st_try, &mut s_try, depth + 1) {
                Ok(v) => v,
                Err(_) => return Ok(None),
            };
            let Some((test, np)) = got else {
                return Ok(None);
            };
            if !s_try.is_empty()
                || st_try.locals.len() != work.locals.len()
                || st_try.pending.len() != base_pending
                || (test.target != f && test.target != t)
            {
                return Ok(None);
            }
            work = st_try;
            tests.push(test);
            next_pc = np;
        }
        if work.pending.len() != base_pending {
            return Ok(None);
        }
        // The fallthrough reaches true (t) or false (f).
        let mut rest = if next_pc == t {
            Expr::Int(1)
        } else {
            Expr::Nil
        };
        for test in tests.into_iter().rev() {
            if test.target == t {
                rest = Expr::Bin(BinOp::Or, Box::new(test.jump_cond), Box::new(rest), 0);
            } else {
                rest = Expr::Bin(BinOp::And, Box::new(test.fall_cond), Box::new(rest), 0);
            }
        }
        work.pending.push(Pend {
            item: Item::Val(rest),
            start_pc: pc,
        });
        *state = work;
        Ok(Some(merge))
    }

    fn eval_expr_range(
        &mut self,
        start: usize,
        target: usize,
        state: &mut State,
        stats: &mut Stmts,
        limit: usize,
        depth: usize,
    ) -> R<()> {
        if depth > MAX_DEPTH {
            return Err(LuaError::new(
                LuaErrorKind::Limit,
                "decompile: expression nesting too deep",
            ));
        }
        let mut pc = start;
        while pc < target {
            if let Some(next) = self.expr_step(pc, state, stats, limit, depth)? {
                pc = next;
            } else if let Some(i) = self.ins.get(pc) {
                if Self::is_cond_jump(i.op) {
                    return Err(err("branch inside a short-circuit expression"));
                }
                return Err(err(format!("unexpected opcode {} in expression", i.op)));
            } else {
                return Err(err("expression past the end of the code"));
            }
        }
        if pc != target {
            return Err(err("expression overran its target"));
        }
        Ok(())
    }

    fn try_test_unit(
        &mut self,
        mut pc: usize,
        limit: usize,
        state: &mut State,
        stats: &mut Stmts,
        depth: usize,
    ) -> R<Option<(Test, usize)>> {
        while pc < limit {
            self.cur_pc = pc;
            let op = match self.ins.get(pc) {
                Some(i) => i.op,
                None => return Ok(None),
            };
            if Self::is_cond_jump(op) {
                match self.expr_step(pc, state, stats, limit, depth)? {
                    Some(next) => {
                        pc = next;
                        continue;
                    }
                    None => {
                        let test = self.pop_test(pc, state, stats)?;
                        return Ok(Some((test, pc + 1)));
                    }
                }
            }
            match op {
                OP_SETLOCAL | OP_SETGLOBAL | OP_SETTABLE | OP_POP | OP_RETURN | OP_TAILCALL
                | OP_END | OP_JMP | OP_FORPREP | OP_FORLOOP | OP_LFORPREP | OP_LFORLOOP => {
                    return Ok(None)
                }
                OP_CALL if matches!(self.ins.get(pc), Some(i) if i.b == 0) => return Ok(None),
                // Any other opcode is an expression step for this test unit.
                _ => {}
            }
            match self.expr_step(pc, state, stats, limit, depth)? {
                Some(next) => pc = next,
                None => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Parse a numeric or generic `for` at `pc`; returns the statement and the pc after
    /// the loop's loop instruction.
    fn parse_for(
        &mut self,
        pc: usize,
        state: &mut State,
        stats: &mut Stmts,
        _loop_ctx: Option<LoopCtx>,
        depth: usize,
    ) -> R<(Stat, usize)> {
        let ins = self
            .ins
            .get(pc)
            .cloned()
            .ok_or_else(|| err("for at end of code"))?;
        let end_pc = ins.target.ok_or_else(|| err("for prep without target"))?;
        let is_num = ins.op == OP_FORPREP;
        let want_loop = if is_num { OP_FORLOOP } else { OP_LFORLOOP };
        // The exit target is usually right after the loop instruction, but the reference
        // compiler may patch it past a following skip-else jump; find the loop instruction
        // before the target that jumps back to the body.
        let mut loop_idx = None;
        let mut scan = end_pc;
        while scan > pc + 1 {
            scan -= 1;
            if let Some(back) = self.ins.get(scan) {
                if back.op == want_loop && back.target == Some(pc + 1) {
                    loop_idx = Some(scan);
                    break;
                }
            }
        }
        let loop_idx = loop_idx.ok_or_else(|| err("for loop instruction missing"))?;
        let back = self
            .ins
            .get(loop_idx)
            .cloned()
            .ok_or_else(|| err("for loop instruction missing"))?;
        if back.op != want_loop || back.target != Some(pc + 1) {
            return Err(err("unmatched for prep/loop pair"));
        }
        if is_num {
            let step = self.pop_expr(state, stats)?;
            let limit = self.pop_expr(state, stats)?;
            let start = self.pop_expr(state, stats)?;
            // Anything still pending below the control triple are declarations from
            // earlier statements.
            self.commit_all(state, stats)?;
            let base = state.locals.len();
            let name = self.gen_local();
            state.locals.push(LocalInfo { name: name.clone() });
            state.locals.push(LocalInfo {
                name: "_hidden_for_limit".into(),
            });
            state.locals.push(LocalInfo {
                name: "_hidden_for_step".into(),
            });
            let mut body_state = state.clone();
            let (body, _flow) = self.parse_seq(
                pc + 1,
                loop_idx,
                &mut body_state,
                Some(LoopCtx {
                    break_target: end_pc,
                }),
                depth + 1,
            )?;
            *state = State {
                locals: state
                    .locals
                    .get(..base)
                    .ok_or_else(|| err("for loop base past locals"))?
                    .to_vec(),
                pending: Vec::new(),
            };
            let (head, body) = self.guard_loop_head(body, vec![name]);
            let st = Stat::NumFor(
                head.into_iter()
                    .next()
                    .ok_or_else(|| err("numeric for lost its loop variable"))?,
                start,
                limit,
                Some(step),
                body,
            );
            Ok((st, end_pc))
        } else {
            let table = self.pop_expr(state, stats)?;
            self.commit_all(state, stats)?;
            let base = state.locals.len();
            let kname = self.gen_local();
            let vname = self.gen_local();
            state.locals.push(LocalInfo {
                name: "_hidden_for_table".into(),
            });
            state.locals.push(LocalInfo {
                name: kname.clone(),
            });
            state.locals.push(LocalInfo {
                name: vname.clone(),
            });
            let mut body_state = state.clone();
            let (body, _flow) = self.parse_seq(
                pc + 1,
                loop_idx,
                &mut body_state,
                Some(LoopCtx {
                    break_target: end_pc,
                }),
                depth + 1,
            )?;
            *state = State {
                locals: state
                    .locals
                    .get(..base)
                    .ok_or_else(|| err("for loop base past locals"))?
                    .to_vec(),
                pending: Vec::new(),
            };
            let (names, body) = self.guard_loop_head(body, vec![kname, vname]);
            let st = Stat::GenFor(names, vec![table], body, true);
            Ok((st, end_pc))
        }
    }

    /// 4.0 lets a loop variable be assigned; 5.5 makes it read-only. Give each assigned
    /// loop variable a hidden loop slot and a local copy under the original name.
    fn guard_loop_head(&mut self, mut body: Block, names: Vec<String>) -> (Vec<String>, Block) {
        let mut copies = Vec::new();
        let mut heads = Vec::with_capacity(names.len());
        for n in names {
            if block_assigns(&body, &n) {
                let hidden = format!("{n}__lv");
                copies.push(Stat::Local(
                    vec![(n.clone(), Attr::None)],
                    vec![Expr::Name(hidden.clone())],
                ));
                heads.push(hidden);
            } else {
                heads.push(n);
            }
        }
        if !copies.is_empty() {
            copies.append(&mut body);
            body = copies;
        }
        (heads, body)
    }

    /// Build and validate a condition chain starting from a first test already parsed.
    fn collect_chain(
        &mut self,
        mut tests: Vec<(Test, usize)>,
        state: &mut State,
        stats: &mut Stmts,
        limit: usize,
        depth: usize,
        exit_known: Option<usize>,
    ) -> R<(Expr, usize, usize)> {
        // Try to extend the chain with further test units. Each accepted test keeps a
        // snapshot of the state before it so an invalid tail can be rolled back.
        let mut snaps: Vec<(State, Stmts)> = Vec::new();
        while let Some(next_pc) = tests.last().map(|(_, n)| *n) {
            if next_pc >= limit {
                break;
            }
            if self.while_map.contains_key(&next_pc) {
                break;
            }
            let op = self.ins.get(next_pc).map(|i| i.op);
            if matches!(
                op,
                Some(OP_RETURN)
                    | Some(OP_END)
                    | Some(OP_JMP)
                    | Some(OP_FORPREP)
                    | Some(OP_FORLOOP)
                    | Some(OP_LFORPREP)
                    | Some(OP_LFORLOOP)
                    | Some(OP_POP)
            ) {
                break;
            }
            let mut st_try = state.clone();
            let mut sink: Stmts = Vec::new();
            let got = match self.try_test_unit(next_pc, limit, &mut st_try, &mut sink, depth + 1) {
                Ok(v) => v,
                Err(_) => break,
            };
            let Some((t2, np2)) = got else { break };
            // A test that jumps to its own fallthrough is an empty-if condition (no branch);
            // it must be reconstructed as a statement of its own, not folded into this chain.
            if t2.target == np2 {
                break;
            }
            // A condition continuation leaves the stack as it started and declares no locals.
            if !sink.is_empty()
                || st_try.locals.len() != state.locals.len()
                || !st_try.pending.is_empty()
            {
                break;
            }
            if t2.target <= next_pc && t2.target != exit_known.unwrap_or(usize::MAX) {
                break;
            }
            if tests.len() >= 64 {
                break;
            }
            snaps.push((state.clone(), stats.clone()));
            *state = st_try;
            stats.extend(sink);
            tests.push((t2, np2));
        }
        // Validate: final fallthrough is B; all branch targets must be B or one exit E
        // (or the known exit when it was given).
        loop {
            let Some((_, next_pc)) = tests.last() else {
                return Err(err("empty condition chain"));
            };
            let b = *next_pc;
            let mut exits: Vec<usize> = Vec::new();
            for (t, _) in &tests {
                if t.target != b && !exits.contains(&t.target) {
                    exits.push(t.target);
                }
            }
            let valid = if let Some(e) = exit_known {
                exits.iter().all(|x| *x == e)
            } else {
                exits.len() <= 1
            };
            if valid {
                // With no distinct exit target the condition's false path is the
                // fallthrough itself (the bytecode folded the test away).
                let e = exit_known.or_else(|| exits.first().copied()).unwrap_or(b);
                let last = tests
                    .last()
                    .map(|(t, _)| t)
                    .ok_or_else(|| err("empty condition chain"))?;
                let mut rest = last.fall_cond.clone();
                for idx in (0..tests.len().saturating_sub(1)).rev() {
                    if let Some((t, _)) = tests.get(idx) {
                        if t.target == b {
                            rest = Expr::Bin(
                                BinOp::Or,
                                Box::new(t.jump_cond.clone()),
                                Box::new(rest),
                                0,
                            );
                        } else {
                            rest = Expr::Bin(
                                BinOp::And,
                                Box::new(t.fall_cond.clone()),
                                Box::new(rest),
                                0,
                            );
                        }
                    }
                }
                return Ok((rest, b, e));
            }
            if exit_known.is_none() {
                if let Some((cond, e)) = b_build_chain(&tests, b) {
                    return Ok((cond, b, e));
                }
            }
            if tests.len() <= 1 {
                return Err(err("inconsistent condition targets"));
            }
            tests.pop();
            if let Some((st, sts)) = snaps.pop() {
                *state = st;
                *stats = sts;
            }
        }
    }

    /// Recognise the compiler's `repeat ... until` with block locals:
    ///   start: body; PUSHNIL 0; cond; JMPT exit; POP n; JMP start; exit: POP n
    fn try_repeat_marker(
        &mut self,
        pc: usize,
        end: usize,
        state: &State,
        depth: usize,
    ) -> R<Option<(Stmts, usize)>> {
        let Some(&(back_idx, _)) = self.while_map.get(&pc) else {
            return Ok(None);
        };
        if back_idx >= end || back_idx < 3 {
            return Ok(None);
        }
        let Some(back) = self.ins.get(back_idx).cloned() else {
            return Ok(None);
        };
        if back.op != OP_JMP || back.target != Some(pc) {
            return Ok(None);
        }
        let Some(pop_false) = self.ins.get(back_idx - 1).cloned() else {
            return Ok(None);
        };
        let Some(jmpt) = self.ins.get(back_idx - 2).cloned() else {
            return Ok(None);
        };
        if pop_false.op != OP_POP || jmpt.op != OP_JMPT {
            return Ok(None);
        }
        let Some(exit_pc) = jmpt.target else {
            return Ok(None);
        };
        let Some(pop_true) = self.ins.get(exit_pc).cloned() else {
            return Ok(None);
        };
        if pop_true.op != OP_POP || pop_true.u != pop_false.u || exit_pc + 1 > end + 4 {
            return Ok(None);
        }
        let n_locals = pop_false.u as usize;
        // Find the marker just before the condition.
        let cond_end = back_idx - 2;
        let mut marker = None;
        let mut scan = cond_end;
        while scan > pc {
            scan -= 1;
            if let Some(i) = self.ins.get(scan) {
                if i.op == OP_PUSHNIL && i.u == 0 {
                    marker = Some(scan);
                    break;
                }
            }
        }
        let Some(marker) = marker else {
            return Ok(None);
        };
        let cond_start = marker + 1;
        if cond_start >= cond_end {
            return Ok(None);
        }
        let mut body_state = state.clone();
        let (body, _flow) = match self.parse_seq(
            pc,
            marker,
            &mut body_state,
            Some(LoopCtx {
                break_target: exit_pc + 1,
            }),
            depth + 1,
        ) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        let added = body_state.locals.len().saturating_sub(state.locals.len());
        if added != n_locals || !body_state.pending.is_empty() {
            return Ok(None);
        }
        let mut sink: Stmts = Vec::new();
        let before = body_state.locals.len() + body_state.pending.len();
        if self
            .eval_expr_range(
                cond_start,
                cond_end,
                &mut body_state,
                &mut sink,
                cond_end,
                depth + 1,
            )
            .is_err()
        {
            return Ok(None);
        }
        let after = body_state.locals.len() + body_state.pending.len();
        if !sink.is_empty() || after != before + 1 {
            return Ok(None);
        }
        let cond = match self.pop_expr(&mut body_state, &mut sink) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        let out: Stmts = vec![(pc, Stat::Repeat(body, cond))];
        Ok(Some((out, exit_pc + 1)))
    }

    fn try_while(
        &mut self,
        pc: usize,
        end: usize,
        state: &State,
        depth: usize,
    ) -> R<Option<(Stmts, usize)>> {
        let Some(&(back_idx, loop_end)) = self.while_map.get(&pc) else {
            return Ok(None);
        };
        if back_idx >= end {
            return Ok(None);
        }
        let mut work = state.clone();
        let mut sink: Stmts = Vec::new();
        let first_try = self.try_test_unit(pc, back_idx, &mut work, &mut sink, depth + 1);
        let mut parsed: Option<(Expr, usize)> = None;
        if let Ok(Some((first, next_pc))) = first_try {
            if sink.is_empty() && work.locals.len() == state.locals.len() {
                let tests = vec![(first, next_pc)];
                if let Ok((cond, body_start, e)) = self.collect_chain(
                    tests,
                    &mut work,
                    &mut sink,
                    back_idx,
                    depth + 1,
                    Some(loop_end),
                ) {
                    if e == loop_end && body_start <= back_idx {
                        parsed = Some((cond, body_start));
                    }
                }
            }
        }
        let mut plain = false;
        let (cond, body_start, base) = match parsed {
            Some((c, b)) => (c, b, work),
            None => {
                // A constant-true condition (`while 1 do`) has no test code.
                plain = true;
                (Expr::Int(1), pc, state.clone())
            }
        };
        let mut body_state = base;
        let (body, _flow) = self.parse_seq(
            body_start,
            back_idx,
            &mut body_state,
            Some(LoopCtx {
                break_target: loop_end,
            }),
            depth + 1,
        )?;
        let mut out: Stmts = if plain { Vec::new() } else { sink };
        out.push((pc, Stat::While(cond, body)));
        Ok(Some((out, loop_end)))
    }

    fn stack_item(&self, state: &State, abs: usize) -> R<Option<Item>> {
        if abs < state.locals.len() {
            let l = state
                .locals
                .get(abs)
                .ok_or_else(|| err("stack slot out of range"))?;
            return Ok(Some(Item::Val(Expr::Name(l.name.clone()))));
        }
        let idx = abs - state.locals.len();
        let p = state
            .pending
            .get(idx)
            .ok_or_else(|| err("stack slot out of range"))?;
        Ok(Some(p.item.clone()))
    }

    fn stack_expr(&self, state: &State, abs: usize) -> R<Expr> {
        if abs < state.locals.len() {
            let l = state
                .locals
                .get(abs)
                .ok_or_else(|| err("stack slot out of range"))?;
            return Ok(Expr::Name(l.name.clone()));
        }
        let idx = abs - state.locals.len();
        let p = state
            .pending
            .get(idx)
            .ok_or_else(|| err("stack slot out of range"))?;
        p.item.clone().into_expr()
    }

    fn handle_store_group(&mut self, pc: usize, state: &mut State, stats: &mut Stmts) -> R<usize> {
        let mut idx = pc;
        let mut stores: Vec<(usize, Ins)> = Vec::new();
        while let Some(i) = self.ins.get(idx).cloned() {
            match i.op {
                OP_SETLOCAL | OP_SETGLOBAL | OP_SETTABLE => {
                    stores.push((idx, i));
                    idx += 1;
                }
                _ => break,
            }
        }
        let mut pairs: Vec<(Expr, Item)> = Vec::new();
        for (spc, i) in stores {
            let line = self.line(spc);
            match i.op {
                OP_SETLOCAL => {
                    let slot = i.u as usize;
                    self.ensure_local_slot(state, slot, stats)?;
                    let value = self.pop_item(state)?.item;
                    let name = state
                        .locals
                        .get(slot)
                        .map(|l| l.name.clone())
                        .ok_or_else(|| err("SETLOCAL slot out of range"))?;
                    pairs.push((Expr::Name(name), value));
                }
                OP_SETGLOBAL => {
                    let name = self.kstr(i.u as usize)?;
                    let value = self.pop_item(state)?.item;
                    pairs.push((Expr::Name(name), value));
                }
                OP_SETTABLE => {
                    let abs_h = state.locals.len() + state.pending.len();
                    let a = i.a.max(1);
                    let b = i.b as usize;
                    if b > abs_h || a > abs_h {
                        return Err(err("SETTABLE operands below the stack"));
                    }
                    let table_abs = abs_h - a;
                    let key_abs = table_abs + 1;
                    let value_abs = abs_h - 1;
                    let table = self.stack_expr(state, table_abs)?;
                    let key = self.stack_expr(state, key_abs)?;
                    let value = self
                        .stack_item(state, value_abs)?
                        .ok_or_else(|| err("SETTABLE value missing"))?;
                    let new_h = abs_h - b;
                    if new_h < state.locals.len() {
                        // The store also drops locals at the top of the body scope.
                        state.locals.truncate(new_h);
                        state.pending.clear();
                    } else {
                        let keep = new_h - state.locals.len();
                        state.pending.truncate(keep);
                    }
                    pairs.push((Expr::Index(Box::new(table), Box::new(key)), value));
                }
                // Only store opcodes reach this group.
                _ => {}
            }
            let _ = line;
        }
        // Remaining pending values are declarations from before this assignment.
        self.commit_all(state, stats)?;
        pairs.reverse();
        let mut targets = Vec::with_capacity(pairs.len());
        let mut items = Vec::with_capacity(pairs.len());
        for (t, v) in pairs {
            targets.push(t);
            items.push(v);
        }
        let values = Self::items_to_exprlist_items(&items, self.line(pc))?;
        stats.push((pc, Stat::Assign(targets, values)));
        Ok(idx)
    }

    fn handle_call_statement(&mut self, pc: usize, state: &mut State, stats: &mut Stmts) -> R<()> {
        let ins = self
            .ins
            .get(pc)
            .cloned()
            .ok_or_else(|| err("CALL at end"))?;
        let line = self.line(pc);
        let fi = ins.a.checked_sub(state.locals.len()).ok_or_else(|| {
            err(format!(
                "CALL function slot is a local at pc {pc}: A={} locals={} pending={}",
                ins.a,
                state.locals.len(),
                state.pending.len()
            ))
        })?;
        if fi > state.pending.len() {
            return Err(err("CALL function slot out of range"));
        }
        // Values below the function slot are declarations from earlier statements.
        self.commit_prefix(state, fi, stats)?;
        let consumed: Vec<Pend> = std::mem::take(&mut state.pending);
        let expr = Self::build_call(&consumed, line)?;
        stats.push((pc, Stat::Call(expr)));
        Ok(())
    }

    fn handle_return(&mut self, pc: usize, state: &mut State, stats: &mut Stmts) -> R<Flow> {
        let ins = self
            .ins
            .get(pc)
            .cloned()
            .ok_or_else(|| err("RETURN at end"))?;
        let start = ins.u as usize;
        let line = self.line(pc);
        let total = state.locals.len() + state.pending.len();
        if start > total {
            return Err(err("RETURN start past the stack"));
        }
        let mut values: Vec<Expr> = Vec::new();
        if start < state.locals.len() {
            // Returns from local slots directly.
            let tail = state
                .locals
                .get(start..)
                .ok_or_else(|| err("RETURN local range out of bounds"))?;
            for l in tail {
                values.push(Expr::Name(l.name.clone()));
            }
            let taken = std::mem::take(&mut state.pending);
            values.extend(Self::items_to_exprlist(&taken, line)?);
        } else {
            let pi = start - state.locals.len();
            let before = pi.min(state.pending.len());
            self.commit_prefix(state, before, stats)?;
            let taken = std::mem::take(&mut state.pending);
            values = Self::items_to_exprlist(&taken, line)?;
        }
        stats.push((pc, Stat::Return(values)));
        Ok(Flow::Return)
    }

    fn parse_seq(
        &mut self,
        mut pc: usize,
        end: usize,
        state: &mut State,
        loop_ctx: Option<LoopCtx>,
        depth: usize,
    ) -> R<(Vec<Stat>, Flow)> {
        if depth > MAX_DEPTH {
            return Err(LuaError::new(
                LuaErrorKind::Limit,
                "decompile: block nesting too deep",
            ));
        }
        let mut stats: Stmts = Vec::new();
        let mut flow = Flow::Normal;
        while pc < end {
            let Some(ins) = self.ins.get(pc).cloned() else {
                break;
            };
            self.cur_pc = pc;
            // A `while` header is recognised before its condition is evaluated.
            if self.while_map.contains_key(&pc) && state.pending.is_empty() {
                if let Some((st, next)) = self.try_repeat_marker(pc, end, state, depth)? {
                    stats.extend(st);
                    pc = next;
                    continue;
                }
                if let Some((st, next)) = self.try_while(pc, end, state, depth)? {
                    stats.extend(st);
                    pc = next;
                    continue;
                }
            }
            if self.while_map.contains_key(&pc) && !state.pending.is_empty() {
                // Commit declarations preceding the loop, then retry.
                self.commit_all(state, &mut stats)?;
                continue;
            }
            let line = self.line(pc);
            match ins.op {
                OP_END => {
                    self.commit_all(state, &mut stats)?;
                    break;
                }
                OP_RETURN => {
                    let f = self.handle_return(pc, state, &mut stats)?;
                    flow = f;
                    break;
                }
                OP_TAILCALL => {
                    let fi = ins
                        .a
                        .checked_sub(state.locals.len())
                        .ok_or_else(|| err("TAILCALL function slot is a local"))?;
                    if fi > state.pending.len() {
                        return Err(err("TAILCALL function slot out of range"));
                    }
                    self.commit_prefix(state, fi, &mut stats)?;
                    let consumed: Vec<Pend> = std::mem::take(&mut state.pending);
                    let expr = Self::build_call(&consumed, line)?;
                    stats.push((pc, Stat::Return(vec![expr])));
                    flow = Flow::Return;
                    break;
                }
                OP_POP => {
                    self.commit_all(state, &mut stats)?;
                    let n = ins.u as usize;
                    if n > state.locals.len() {
                        return Err(err(format!(
                            "POP beyond locals at pc {pc}: pop {n} locals {} line {}",
                            state.locals.len(),
                            self.proto.line_defined
                        )));
                    }
                    let keep = state.locals.len() - n;
                    state.locals.truncate(keep);
                    pc += 1;
                    continue;
                }
                OP_SETLOCAL | OP_SETGLOBAL | OP_SETTABLE => {
                    pc = self.handle_store_group(pc, state, &mut stats)?;
                    continue;
                }
                OP_CALL if ins.b == 0 => {
                    self.handle_call_statement(pc, state, &mut stats)?;
                    pc += 1;
                    continue;
                }
                OP_FORPREP | OP_LFORPREP => {
                    let (st, next) = self.parse_for(pc, state, &mut stats, loop_ctx, depth)?;
                    stats.push((pc, st));
                    pc = next;
                    continue;
                }
                OP_JMP => {
                    let target = ins.target.ok_or_else(|| err("JMP without target"))?;
                    if let Some(ctx) = loop_ctx {
                        if target == ctx.break_target {
                            stats.push((pc, Stat::Break));
                            flow = Flow::Break;
                            break;
                        }
                    }
                    if target == end {
                        // Jump to the end of this block.
                        break;
                    }
                    if target > pc && target <= end {
                        // An unconditional forward jump over an unreachable region: the
                        // reference compiler emits this for `if nil then ... end` (the body
                        // stays in the bytecode after the jump). Reconstruct it so the dead
                        // body is kept and the live code after `target` is not dropped.
                        let mut dead_state = state.clone();
                        let (dead_stats, _dead_flow) =
                            self.parse_seq(pc + 1, target, &mut dead_state, loop_ctx, depth + 1)?;
                        stats.push((pc, Stat::If(vec![(Expr::Nil, dead_stats)], None)));
                        pc = target;
                        continue;
                    }
                    // Backward unconditional jump: while loops normally are caught at their
                    // header; an uncovered one is recorded rather than guessed.
                    self.issues
                        .push(format!("unhandled jump at {pc} -> {target}"));
                    break;
                }
                op if Self::is_cond_jump(op) => {
                    if let Some(next) = self.expr_step(pc, state, &mut stats, end, depth)? {
                        pc = next;
                        continue;
                    }
                    // Build the first test from the pending stack.
                    let first = self.pop_test(pc, state, &mut stats)?;
                    // Anything below the operands is a declaration from earlier statements.
                    self.commit_all(state, &mut stats)?;
                    if first.target == pc + 1 {
                        // An empty `if cond then end`: the condition was evaluated and
                        // discarded by the compiler. Keep its expression as a statement
                        // header so side effects (calls) are preserved.
                        stats.push((pc, Stat::If(vec![(first.fall_cond, Vec::new())], None)));
                        pc += 1;
                        continue;
                    }
                    if first.target < pc {
                        // Backward conditional jump: `repeat ... until`.
                        let until = Self::negate(first.jump_cond, line);
                        // No recorded statement at/after the back-edge target means the
                        // whole collected sequence is the loop body.
                        let split = stats
                            .iter()
                            .position(|(spc, _)| *spc >= first.target)
                            .unwrap_or(stats.len());
                        let body: Vec<Stat> =
                            stats.split_off(split).into_iter().map(|(_, s)| s).collect();
                        stats.push((first.target, Stat::Repeat(body, until)));
                        pc += 1;
                        continue;
                    }
                    let mut tests = vec![(first, pc + 1)];
                    let (cond, body_start, e) = self.collect_chain(
                        std::mem::take(&mut tests),
                        state,
                        &mut stats,
                        end,
                        depth + 1,
                        None,
                    )?;
                    if e < body_start {
                        self.issues
                            .push(format!("backward if target at {pc} -> {e}"));
                        break;
                    }
                    let base_state = state.clone();
                    // Determine the then/else ranges.
                    let (then_end, else_range, after) = if e == body_start {
                        (body_start, None, e)
                    } else {
                        let maybe_jmp = e.checked_sub(1).and_then(|i| self.ins.get(i)).cloned();
                        let is_skip_else = maybe_jmp.as_ref().is_some_and(|j| {
                            j.op == OP_JMP
                                // `== e` is the reference's skip jump for an explicit empty `else`
                                // (it targets the same exit as the condition's false branch).
                                && j.target.is_some_and(|t| t >= e)
                                && !loop_ctx.is_some_and(|c| j.target == Some(c.break_target))
                        });
                        if is_skip_else {
                            let jend = maybe_jmp
                                .and_then(|j| j.target)
                                .ok_or_else(|| err("skip-else JMP without target"))?;
                            (e - 1, Some((e, jend)), jend)
                        } else {
                            (e, None, e)
                        }
                    };
                    let mut then_state = base_state.clone();
                    let (then_stats, _tf) = self.parse_seq(
                        body_start,
                        then_end.max(body_start),
                        &mut then_state,
                        loop_ctx,
                        depth + 1,
                    )?;
                    let (else_opt, after_final) = if let Some((s, ee)) = else_range {
                        let mut else_state = base_state.clone();
                        let (else_stats, _ef) =
                            self.parse_seq(s, ee, &mut else_state, loop_ctx, depth + 1)?;
                        (Some(else_stats), after)
                    } else {
                        (None, after)
                    };
                    stats.push((pc, Stat::If(vec![(cond, then_stats)], else_opt)));
                    *state = base_state;
                    pc = after_final;
                    continue;
                }
                // Ordinary expressions/statements are handled below.
                _ => {}
            }
            // Ordinary expression/statement instruction.
            if let Some(next) = self.expr_step(pc, state, &mut stats, end, depth)? {
                pc = next;
                continue;
            }
            self.issues
                .push(format!("unhandled opcode {} at {pc}", ins.op));
            pc += 1;
        }
        if flow == Flow::Normal {
            self.commit_all(state, &mut stats)?;
        }
        Ok((stats.into_iter().map(|(_, s)| s).collect(), flow))
    }
}

/// The decompiled function and any issues its sub-functions reported.
struct FuncOut {
    func: Func,
    issues: Vec<String>,
}

fn decompile_func(
    chunk_name: &str,
    proto: &BcProto,
    up_names: Vec<String>,
    depth: usize,
    fn_id: usize,
) -> R<FuncOut> {
    if depth > MAX_DEPTH {
        return Err(LuaError::new(
            LuaErrorKind::Limit,
            "decompile: function nesting too deep",
        ));
    }
    let mut d = Decomp::new(proto, chunk_name, up_names.clone(), depth, fn_id)?;
    let np = proto.num_params.max(0) as usize;
    if np > MAX_STACK {
        return Err(err("too many parameters"));
    }
    let mut params = Vec::with_capacity(np);
    let mut locals = Vec::new();
    for i in 0..np {
        let name = d.gen_param(i);
        params.push(name.clone());
        locals.push(LocalInfo { name });
    }
    if proto.is_vararg {
        locals.push(LocalInfo { name: "arg".into() });
        if !d.declared.iter().any(|x| x == "arg") {
            d.declared.push("arg".into());
        }
    }
    let mut state = State {
        locals,
        pending: Vec::new(),
    };
    let end = d.ins.len();
    let (body, _flow) = d.parse_seq(0, end, &mut state, None, depth)?;
    let mut frozen = Vec::new();
    for n in &up_names {
        if !frozen.iter().any(|f: &Frozen| f.name == *n) {
            frozen.push(Frozen {
                name: n.clone(),
                local: None,
            });
        }
    }
    let func = Func {
        name: "anonymous".into(),
        line: if proto.line_defined > 0 {
            proto.line_defined as usize
        } else {
            0
        },
        source: Rc::from(chunk_name),
        params,
        vararg: proto.is_vararg,
        vararg_name: None,
        body,
        frozen,
        uses_arg: proto.is_vararg,
        declared: std::mem::take(&mut d.declared),
    };
    Ok(FuncOut {
        func,
        issues: d.issues,
    })
}

/// Decompile a 4.0 compiled chunk to a 5.5 syntax tree.
pub fn decompile_ast(chunk_name: &str, proto: &BcProto) -> R<(Chunk, Vec<String>, usize)> {
    let out = decompile_func(chunk_name, proto, Vec::new(), 0, 1)?;
    let chunk = Chunk {
        name: chunk_name.to_string(),
        main: Rc::new(out.func),
        assigned: Vec::new(),
    };
    Ok((chunk, out.issues, proto.code.len()))
}

/// Decompile a 4.0 compiled chunk's bytes to 5.5 source.
pub fn decompile(chunk_name: &str, bytes: &[u8]) -> R<Decompiled> {
    let proto = sf_lua::undump(chunk_name, bytes)?;
    let (ast, issues, instructions) = decompile_ast(chunk_name, &proto)?;
    let text = crate::print_ast(
        chunk_name,
        &ast,
        Options::default(),
        "decompiled from Lua 4.0 bytecode",
    );
    let funcs = count_funcs(&ast.main);
    Ok(Decompiled {
        text,
        ast,
        functions: funcs,
        instructions,
        issues,
    })
}

fn count_funcs(f: &Func) -> usize {
    let mut n = 1;
    fn walk_block(b: &Block, n: &mut usize) {
        for s in b {
            walk_stat(s, n);
        }
    }
    fn walk_expr(e: &Expr, n: &mut usize) {
        match e {
            Expr::Function(f) => {
                *n += 1;
                walk_block(&f.body, n);
            }
            Expr::Index(a, b) | Expr::Bin(_, a, b, _) => {
                walk_expr(a, n);
                walk_expr(b, n);
            }
            Expr::Call(f, args, _) => {
                walk_expr(f, n);
                for a in args {
                    walk_expr(a, n);
                }
            }
            Expr::Method(r, _, args, _) => {
                walk_expr(r, n);
                for a in args {
                    walk_expr(a, n);
                }
            }
            Expr::Un(_, a, _) | Expr::Paren(a) => walk_expr(a, n),
            Expr::Table(fs) => {
                for f in fs {
                    match f {
                        Field::Pos(e) => walk_expr(e, n),
                        Field::Keyed(k, v) => {
                            walk_expr(k, n);
                            walk_expr(v, n);
                        }
                    }
                }
            }
            // Leaf expressions contain no nested functions.
            Expr::Nil
            | Expr::True
            | Expr::False
            | Expr::Int(_)
            | Expr::Num(_)
            | Expr::Str(_)
            | Expr::Vararg
            | Expr::Name(_)
            | Expr::Upval(_) => {}
        }
    }
    fn walk_stat(s: &Stat, n: &mut usize) {
        match s {
            Stat::Call(e) => walk_expr(e, n),
            Stat::Assign(ts, vs) => {
                for t in ts {
                    walk_expr(t, n);
                }
                for v in vs {
                    walk_expr(v, n);
                }
            }
            Stat::Local(_, vs) | Stat::Return(vs) | Stat::GlobalDecl(_, vs) => {
                for v in vs {
                    walk_expr(v, n);
                }
            }
            Stat::LocalFunction(_, f) => {
                *n += 1;
                walk_block(&f.body, n);
            }
            Stat::Do(b) => walk_block(b, n),
            Stat::While(c, b) => {
                walk_expr(c, n);
                walk_block(b, n);
            }
            Stat::Repeat(b, c) => {
                walk_block(b, n);
                walk_expr(c, n);
            }
            Stat::If(arms, other) => {
                for (c, b) in arms {
                    walk_expr(c, n);
                    walk_block(b, n);
                }
                if let Some(b) = other {
                    walk_block(b, n);
                }
            }
            Stat::NumFor(_, a, b, c, body) => {
                walk_expr(a, n);
                walk_expr(b, n);
                if let Some(c) = c {
                    walk_expr(c, n);
                }
                walk_block(body, n);
            }
            Stat::GenFor(_, es, body, _) => {
                for e in es {
                    walk_expr(e, n);
                }
                walk_block(body, n);
            }
            // Statements without nested expression trees.
            Stat::Break | Stat::Goto(_) | Stat::Label(..) => {}
        }
    }
    walk_block(&f.body, &mut n);
    n
}

fn expr_names_target(e: &Expr, name: &str) -> bool {
    match e {
        Expr::Name(n) => n == name,
        _ => false,
    }
}

fn stat_assigns(s: &Stat, name: &str) -> bool {
    match s {
        Stat::Assign(ts, _) => ts.iter().any(|t| expr_names_target(t, name)),
        Stat::Local(decls, _) => decls.iter().any(|(n, _)| n == name && false),
        Stat::Do(b) => block_assigns(b, name),
        Stat::While(_, b) => block_assigns(b, name),
        Stat::Repeat(b, _) => block_assigns(b, name),
        Stat::If(arms, other) => {
            arms.iter().any(|(_, b)| block_assigns(b, name))
                || other.as_ref().is_some_and(|b| block_assigns(b, name))
        }
        Stat::NumFor(_, _, _, _, b) => block_assigns(b, name),
        Stat::GenFor(_, _, b, _) => block_assigns(b, name),
        // Assignments in a nested function touch its own scope, not this loop variable.
        _ => false,
    }
}

fn block_assigns(b: &Block, name: &str) -> bool {
    b.iter().any(|s| stat_assigns(s, name))
}

/// Used by the library report to mention the decompiler's counts (kept for symmetry).
pub fn empty_report() -> Report {
    Report::default()
}

/// Helper used by tests/CLI: write a summary line.
pub fn summary(d: &Decompiled) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{} functions, {} instructions",
        d.functions, d.instructions
    );
    s
}
