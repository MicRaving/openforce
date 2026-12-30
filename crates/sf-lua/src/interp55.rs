// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 5.5 executor: a tree walker over [`crate::ast55`] that shares the 4.0 runtime's
//! value model, tables, step and memory budgets and host function ABI
//! (`docs/spec/LUA-55-PLAN.md` §6.1).
//!
//! * **Scopes** are a persistent linked list with one node per `local`, so a closure holds
//!   the exact lexical position it was created at and captures variables **by reference**
//!   (each variable is an `Rc<RefCell<Value>>` cell; a loop makes a fresh cell per turn).
//! * **Numbers**: integer and float subtypes (`Value::Int` / `Value::Number`). Integers wrap
//!   on overflow. Number-to-text keeps the 4.0 spelling (`2.0` prints `2`), so text built
//!   from numbers is identical in both dialects (plan §6.1, "ours").
//! * **Host boundary**: functions that are not 5.5-aware (`LuaFn::raw_values() == false`:
//!   every 4.0 native and every host function) receive normalised arguments - an integer
//!   becomes a float, `true` becomes `1`, `false` becomes `nil` - so the existing host
//!   surface runs unchanged.
//! * **Not provided** (ours): coroutines (a tree walker cannot suspend across Rust frames;
//!   `docs/spec/LUA-55-PLAN.md` §7).

use std::cell::RefCell;
use std::rc::Rc;

use crate::ast55::*;
use crate::error::{LuaError, LuaErrorKind, R};
use crate::interp::charge_step;
use crate::lex::Dialect;
use crate::value::{
    clone_of, truthy, values_equal, LuaFn, LuaString, Table, Value, TABLE_CELL_BYTES,
};
use crate::vm::State;

type Cell = Rc<RefCell<Value>>;
type Scope = Option<Rc<Env>>;

struct Env {
    name: String,
    cell: Cell,
    parent: Scope,
}

fn push(parent: &Scope, name: &str, v: Value) -> (Scope, Cell) {
    let cell = Rc::new(RefCell::new(v));
    (
        Some(Rc::new(Env {
            name: name.to_string(),
            cell: Rc::clone(&cell),
            parent: parent.clone(),
        })),
        cell,
    )
}

fn find(scope: &Scope, name: &str) -> Option<Cell> {
    let mut cur = scope;
    while let Some(e) = cur {
        if e.name == name {
            return Some(Rc::clone(&e.cell));
        }
        cur = &e.parent;
    }
    None
}

enum Flow {
    Normal,
    Break,
    Return(Vec<Value>),
    Goto(String),
}

struct Frame {
    varargs: Vec<Value>,
    ov: Rc<RefCell<Table>>,
    /// The environment a `load`ed chunk runs with (`load(..., env)`): all its globals
    /// read and write through it instead of the state's table (a non-table env is kept
    /// as given, so indexing it raises like the reference). `None` for ordinary chunks.
    chunk_env: Option<Value>,
    /// The dialect the running chunk speaks: 5.0 and 5.5 differ in how a number becomes
    /// text (5.0's `LUAI_NUMFMT` is `%.14g`, 5.5's spelling here is the 4.0 one).
    dialect: Dialect,
}

/// A 5.5 function value.
pub struct Closure55 {
    func: Rc<Func>,
    env: Scope,
    ov: Rc<RefCell<Table>>,
    chunk_env: Option<Value>,
    /// The function's name as a call frame shares it (built once per closure, not per call).
    frame_name: Rc<str>,
    dialect: Dialect,
}

impl LuaFn for Closure55 {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        st.enter()?;
        st.push_frame(
            Rc::clone(&self.func.source),
            Some(Rc::clone(&self.frame_name)),
            u32::try_from(self.func.line).unwrap_or(0),
        );
        let mut out = self.run(st, args);
        // Before the frame goes: the line the failing expression was on is still in it.
        if let Err(e) = &mut out {
            st.take_trace(e);
        }
        st.pop_frame();
        st.leave();
        out
    }
    fn raw_values(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        format!("<lua function {}>", self.func.name)
    }
}

impl Closure55 {
    fn run(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        let f = &self.func;
        let mut env = self.env.clone();
        for (i, p) in f.params.iter().enumerate() {
            let v = args.get(i).map(clone_of).unwrap_or(Value::Nil);
            env = push(&env, p, v).0;
        }
        let varargs: Vec<Value> = if f.vararg {
            args.iter().skip(f.params.len()).map(clone_of).collect()
        } else {
            Vec::new()
        };
        if let Some(n) = &f.vararg_name {
            let t = Table::shared();
            st.charge_alloc(TABLE_CELL_BYTES.saturating_mul(varargs.len() as u64 + 1))?;
            // 5.0 has no integer subtype: `arg[1]` .. `arg[n]` and `arg.n` are all doubles.
            let lua50 = self.dialect == Dialect::Lua50;
            let index = |i: usize| -> Value {
                if lua50 {
                    Value::Number(i as f64)
                } else {
                    Value::Int(i as i64)
                }
            };
            for (i, v) in varargs.iter().enumerate() {
                let _ = t.borrow_mut().raw_set(index(i + 1), clone_of(v));
            }
            let _ = t
                .borrow_mut()
                .raw_set(Value::str("n"), index(varargs.len()));
            env = push(&env, n, Value::Table(t)).0;
        }
        let fr = Frame {
            varargs,
            ov: Rc::clone(&self.ov),
            chunk_env: self.chunk_env.clone(),
            dialect: self.dialect,
        };
        match run_stats(st, &mut env, &fr, &f.body)? {
            Flow::Return(v) => Ok(v),
            Flow::Goto(l) => Err(rt(format!("no visible label '{l}' for goto"))),
            _ => Ok(Vec::new()),
        }
    }
}

fn rt(msg: impl Into<String>) -> LuaError {
    LuaError::runtime(msg)
}

/// The line a statement's own node carries: its call, its operator, its condition. Only the top
/// level is looked at (no recursion), so a statement costs a match, not a tree walk
/// (scripts-r70 review). A statement whose node carries no line - a bare index, a label - keeps
/// the line the frame last noted, which is why the message's own `line N:` wins in
/// `LuaError::location`.
fn stat_line(stat: &Stat) -> Option<usize> {
    match stat {
        Stat::Call(e) => expr_line(e),
        Stat::Assign(targets, values) => values
            .first()
            .and_then(expr_line)
            .or_else(|| targets.first().and_then(expr_line)),
        Stat::Local(_, values) | Stat::GlobalDecl(_, values) | Stat::Return(values) => {
            values.first().and_then(expr_line)
        }
        Stat::While(cond, _) | Stat::Repeat(_, cond) => expr_line(cond),
        Stat::If(arms, _) => arms.first().and_then(|(c, _)| expr_line(c)),
        Stat::NumFor(_, first, _, _, _) => expr_line(first),
        Stat::GenFor(_, exprs, _, _) => exprs.first().and_then(expr_line),
        Stat::LocalFunction(_, _) | Stat::Do(_) | Stat::Break | Stat::Goto(_) | Stat::Label(..) => {
            None
        }
    }
}

/// The line an expression node carries: a call's, an operator's, or (one step down) the line of
/// an indexed object or key. No deeper walk, so a statement costs a few matches at most.
fn expr_line(e: &Expr) -> Option<usize> {
    match e {
        Expr::Call(_, _, line) | Expr::Method(_, _, _, line) => Some(*line),
        Expr::Bin(_, _, _, line) | Expr::Un(_, _, line) => Some(*line),
        Expr::Index(o, k) => expr_line(o).or_else(|| expr_line(k)),
        Expr::Paren(inner) => expr_line(inner),
        _ => None,
    }
}

/// Run a parsed 5.5 chunk.
pub fn run_chunk55(st: &mut State, chunk: &Chunk) -> R<Vec<Value>> {
    run_chunk_in(st, chunk, Dialect::Lua55)
}

/// Run a parsed Lua 5.0 chunk, with the 5.0 standard library (`stdlib50`).
pub fn run_chunk50(st: &mut State, chunk: &Chunk) -> R<Vec<Value>> {
    run_chunk_in(st, chunk, Dialect::Lua50)
}

fn run_chunk_in(st: &mut State, chunk: &Chunk, dialect: Dialect) -> R<Vec<Value>> {
    let ov = overlay_for(st, dialect);
    let c = Closure55 {
        func: Rc::clone(&chunk.main),
        env: None,
        ov,
        chunk_env: None,
        frame_name: Rc::from(chunk.main.name.as_str()),
        dialect,
    };
    c.call(st, &[])
}

fn overlay_for(st: &mut State, dialect: Dialect) -> Rc<RefCell<Table>> {
    if dialect == Dialect::Lua50 {
        crate::stdlib50::overlay50(st)
    } else {
        crate::stdlib55::overlay(st)
    }
}

/// The main function of a parsed chunk as a value, ready to call: the `loadstring` form.
/// Its environment is the state's globals plus the dialect's library overlay.
pub fn chunk_function(st: &mut State, chunk: &Chunk, dialect: Dialect) -> Value {
    chunk_function_env(st, chunk, dialect, None)
}

/// [`chunk_function`] with an environment: every global the chunk (and every function it
/// defines) reads or writes goes through `env` instead of the state's (the
/// `load(chunk, name, mode, env)` form).
pub fn chunk_function_env(
    st: &mut State,
    chunk: &Chunk,
    dialect: Dialect,
    env: Option<Value>,
) -> Value {
    let ov = overlay_for(st, dialect);
    Value::Function(Rc::new(Closure55 {
        func: Rc::clone(&chunk.main),
        env: None,
        ov,
        chunk_env: env,
        frame_name: Rc::from(chunk.main.name.as_str()),
        dialect,
    }))
}

// ------------------------------------------------------------------ statements

fn run_stats(st: &mut State, env: &mut Scope, fr: &Frame, stats: &[Stat]) -> R<Flow> {
    let mut closes: Vec<Value> = Vec::new();
    let mut labels: Vec<(String, Scope)> = Vec::new();
    let r = run_stats_inner(st, env, fr, stats, &mut closes, &mut labels);
    if closes.is_empty() {
        return r;
    }
    let mut result = r;
    while let Some(v) = closes.pop() {
        let err = match &result {
            Err(e) => Some(e.error_value()),
            Ok(_) => None,
        };
        if let Some(h) = meta(&v, "__close") {
            let args = match err {
                Some(e) => vec![v, e],
                None => vec![v],
            };
            if let Err(e) = call(st, &h, args) {
                result = Err(e);
            }
        }
    }
    result
}

fn run_stats_inner(
    st: &mut State,
    env: &mut Scope,
    fr: &Frame,
    stats: &[Stat],
    closes: &mut Vec<Value>,
    labels: &mut Vec<(String, Scope)>,
) -> R<Flow> {
    let mut i = 0usize;
    while i < stats.len() {
        let Some(stat) = stats.get(i) else { break };
        charge_step(st)?;
        // The statement's own line, as far as the node itself carries one (scripts-r70 review):
        // a store per statement, so an error in it is not reported at the previous statement's
        // line. A statement whose top node carries no line falls back to the last one seen.
        if let Some(line) = stat_line(stat) {
            st.set_line(u32::try_from(line).unwrap_or(0));
        }
        if let Stat::Label(n, _) = stat {
            labels.push((n.clone(), env.clone()));
        }
        match exec_stat(st, env, fr, stat, closes)? {
            Flow::Normal => i += 1,
            Flow::Goto(l) => {
                if let Some((_, saved)) = labels.iter().rev().find(|(n, _)| *n == l) {
                    // A label already passed: back to its scope, then on from the label.
                    *env = saved.clone();
                    i = stats
                        .iter()
                        .position(|s| matches!(s, Stat::Label(n, _) if *n == l))
                        .map_or(stats.len(), |p| p + 1);
                } else if let Some(p) = stats
                    .iter()
                    .position(|s| matches!(s, Stat::Label(n, _) if *n == l))
                {
                    // A forward label (the parser has proved no local enters scope on
                    // the way): leave the scopes the jump skips, run the label, go on.
                    if let Some(Stat::Label(_, nactvar)) = stats.get(p) {
                        cut_scope(env, *nactvar);
                    }
                    i = p;
                } else {
                    return Ok(Flow::Goto(l));
                }
            }
            other => return Ok(other),
        }
    }
    Ok(Flow::Normal)
}

/// A block in its own scope.
fn block(st: &mut State, env: &Scope, fr: &Frame, b: &[Stat]) -> R<Flow> {
    let mut inner = env.clone();
    run_stats(st, &mut inner, fr, b)
}

/// The number of variables in scope.
fn scope_len(s: &Scope) -> usize {
    let mut n = 0usize;
    let mut cur = s;
    while let Some(e) = cur {
        n = n.saturating_add(1);
        cur = &e.parent;
    }
    n
}

/// Drop scopes until `nactvar` variables are in scope: a `goto` landing on a label
/// leaves the blocks it jumped over, so their locals are no longer visible.
fn cut_scope(env: &mut Scope, nactvar: usize) {
    let mut len = scope_len(env);
    while len > nactvar {
        let parent = match env {
            Some(e) => e.parent.clone(),
            None => None,
        };
        *env = parent;
        len -= 1;
    }
}

fn exec_stat(
    st: &mut State,
    env: &mut Scope,
    fr: &Frame,
    stat: &Stat,
    closes: &mut Vec<Value>,
) -> R<Flow> {
    match stat {
        Stat::Call(e) => {
            eval_multi(st, env, fr, e)?;
        }
        Stat::Label(..) => {}
        Stat::Break => return Ok(Flow::Break),
        Stat::Goto(l) => return Ok(Flow::Goto(l.clone())),
        Stat::Return(es) => return Ok(Flow::Return(eval_list(st, env, fr, es)?)),
        Stat::GlobalDecl(names, es) => {
            if !es.is_empty() {
                let vals = eval_list(st, env, fr, es)?;
                for (i, n) in names.iter().enumerate() {
                    // §3.3.7: the initialiser of a global declaration is an error when
                    // the variable is already defined (non-nil).
                    if !global_get(st, fr, n)?.is_nil() {
                        return Err(rt(format!("global '{n}' is already defined")));
                    }
                    global_set(st, fr, n, vals.get(i).cloned().unwrap_or(Value::Nil))?;
                }
            }
        }
        Stat::Do(b) => return block(st, env, fr, b),
        Stat::While(c, b) => loop {
            charge_step(st)?;
            if !truthy(&eval(st, env, fr, c)?) {
                break;
            }
            match block(st, env, fr, b)? {
                Flow::Normal => {}
                Flow::Break => break,
                other => return Ok(other),
            }
        },
        Stat::Repeat(b, c) => loop {
            charge_step(st)?;
            let mut inner = env.clone();
            let flow = run_stats(st, &mut inner, fr, b)?;
            match flow {
                Flow::Normal => {}
                Flow::Break => break,
                other => return Ok(other),
            }
            if truthy(&eval(st, &inner, fr, c)?) {
                break;
            }
        },
        Stat::If(arms, other) => {
            for (c, b) in arms {
                if truthy(&eval(st, env, fr, c)?) {
                    return block(st, env, fr, b);
                }
            }
            if let Some(b) = other {
                return block(st, env, fr, b);
            }
        }
        Stat::NumFor(name, a, b, c, body) => return num_for(st, env, fr, name, a, b, c, body),
        Stat::GenFor(names, es, body, legacy) => {
            return gen_for(st, env, fr, names, es, body, *legacy)
        }
        Stat::LocalFunction(name, f) => {
            let (scope, cell) = push(env, name, Value::Nil);
            *env = scope;
            *cell.borrow_mut() = closure(f, env, &fr.ov, fr.dialect, &fr.chunk_env);
        }
        Stat::Local(names, es) => {
            let vals = eval_list(st, env, fr, es)?;
            for (i, (n, attr)) in names.iter().enumerate() {
                let v = vals.get(i).cloned().unwrap_or(Value::Nil);
                if *attr == Attr::Close && truthy(&v) {
                    if meta(&v, "__close").is_none() {
                        return Err(rt(format!("variable '{n}' got a non-closable value")));
                    }
                    closes.push(clone_of(&v));
                }
                *env = push(env, n, v).0;
            }
        }
        Stat::Assign(targets, values) => {
            // Table and key of every target are evaluated before the right-hand side.
            enum T {
                Name(String),
                Index(Value, Value),
            }
            let mut ts = Vec::with_capacity(targets.len());
            for t in targets {
                ts.push(match t {
                    Expr::Name(n) | Expr::Upval(n) => T::Name(n.clone()),
                    Expr::Index(o, k) => {
                        let o = eval(st, env, fr, o)?;
                        let k = eval(st, env, fr, k)?;
                        T::Index(o, k)
                    }
                    _ => return Err(rt("cannot assign to this expression")),
                });
            }
            let vals = eval_list(st, env, fr, values)?;
            for (i, t) in ts.into_iter().enumerate().rev() {
                let v = vals.get(i).cloned().unwrap_or(Value::Nil);
                match t {
                    T::Name(n) => match find(env, &n) {
                        Some(c) => *c.borrow_mut() = v,
                        None => {
                            let key = Value::str(&n);
                            if let Some(chunk_env) = fr.chunk_env.clone() {
                                set_index(st, &chunk_env, key, v)?;
                            } else {
                                if !fr.ov.borrow().raw_get(&key).is_nil() {
                                    let _ = fr.ov.borrow_mut().raw_set(key, v.clone());
                                }
                                st.set_global(&n, v);
                            }
                        }
                    },
                    T::Index(o, k) => set_index(st, &o, k, v)?,
                }
            }
        }
    }
    Ok(Flow::Normal)
}

fn closure(
    f: &Rc<Func>,
    env: &Scope,
    ov: &Rc<RefCell<Table>>,
    dialect: Dialect,
    chunk_env: &Option<Value>,
) -> Value {
    Value::Function(Rc::new(Closure55 {
        func: Rc::clone(f),
        env: env.clone(),
        ov: Rc::clone(ov),
        chunk_env: chunk_env.clone(),
        frame_name: Rc::from(f.name.as_str()),
        dialect,
    }))
}

#[allow(clippy::too_many_arguments)]
fn num_for(
    st: &mut State,
    env: &Scope,
    fr: &Frame,
    name: &str,
    a: &Expr,
    b: &Expr,
    c: &Option<Expr>,
    body: &[Stat],
) -> R<Flow> {
    let start = eval(st, env, fr, a)?;
    let limit = eval(st, env, fr, b)?;
    let step = match c {
        Some(c) => eval(st, env, fr, c)?,
        None => Value::Int(1),
    };
    let what = |v: &Value, w: &str| -> R<()> {
        if matches!(v, Value::Int(_) | Value::Number(_)) {
            Ok(())
        } else {
            Err(rt(format!("'for' {w} must be a number")))
        }
    };
    what(&start, "initial value")?;
    what(&limit, "limit")?;
    what(&step, "step")?;
    let run = |st: &mut State, v: Value| -> R<Option<Flow>> {
        let (scope, _) = push(env, name, v);
        let mut inner = scope;
        match run_stats(st, &mut inner, fr, body)? {
            Flow::Normal => Ok(None),
            Flow::Break => Ok(Some(Flow::Normal)),
            other => Ok(Some(other)),
        }
    };
    if let (Value::Int(i0), Value::Int(s)) = (&start, &step) {
        let (i0, s) = (*i0, *s);
        if s == 0 {
            return Err(rt("'for' step is zero"));
        }
        // The limit, clipped to an integer the way §3.3.5 says.
        let lim: Option<i64> = match &limit {
            Value::Int(l) => Some(*l),
            Value::Number(f) => {
                if f.is_nan() {
                    None
                } else if s > 0 {
                    let fl = f.floor();
                    Some(if fl >= 9.3e18 {
                        i64::MAX
                    } else if fl <= -9.3e18 {
                        return Ok(Flow::Normal);
                    } else {
                        fl as i64
                    })
                } else {
                    let cl = f.ceil();
                    Some(if cl <= -9.3e18 {
                        i64::MIN
                    } else if cl >= 9.3e18 {
                        return Ok(Flow::Normal);
                    } else {
                        cl as i64
                    })
                }
            }
            _ => None,
        };
        let Some(lim) = lim else {
            return Ok(Flow::Normal);
        };
        if (s > 0 && i0 > lim) || (s < 0 && i0 < lim) {
            return Ok(Flow::Normal);
        }
        let span = if s > 0 {
            (lim as i128 - i0 as i128) / s as i128
        } else {
            (i0 as i128 - lim as i128) / -(s as i128)
        };
        let mut v = i0;
        let mut left = span;
        loop {
            charge_step(st)?;
            if let Some(f) = run(st, Value::Int(v))? {
                return Ok(f);
            }
            if left == 0 {
                break;
            }
            left -= 1;
            v = v.wrapping_add(s);
        }
        return Ok(Flow::Normal);
    }
    let f = |v: &Value| v.as_number().unwrap_or(0.0);
    let (mut x, l, s) = (f(&start), f(&limit), f(&step));
    if s == 0.0 {
        return Err(rt("'for' step is zero"));
    }
    while (s > 0.0 && x <= l) || (s < 0.0 && x >= l) {
        charge_step(st)?;
        if let Some(fl) = run(st, Value::Number(x))? {
            return Ok(fl);
        }
        x += s;
    }
    Ok(Flow::Normal)
}

fn gen_for(
    st: &mut State,
    env: &Scope,
    fr: &Frame,
    names: &[String],
    es: &[Expr],
    body: &[Stat],
    legacy: bool,
) -> R<Flow> {
    let mut vals = eval_list(st, env, fr, es)?;
    if legacy {
        // A 4.0 `for k,v in t do`: iterate the table like `pairs`.
        let t = vals.into_iter().next().unwrap_or(Value::Nil);
        vals = vec![crate::stdlib55::next_fn(), t];
    } else if fr.dialect == Dialect::Lua50 {
        // Lua 5.0's `OP_TFORPREP` keeps one compatibility form: when the iterator
        // expression is a table, the loop iterates it with `next` (`for k,v in t do`).
        if let Some(Value::Table(t)) = vals.first().cloned() {
            let next = lookup(st, env, fr, "next")?;
            let ctl = vals.get(2).cloned().unwrap_or(Value::Nil);
            vals = vec![next, Value::Table(t), ctl];
        }
    }
    let mut it = vals.into_iter();
    let mut next = || it.next().unwrap_or(Value::Nil);
    let (f, s, mut ctl, closing) = (next(), next(), next(), next());
    let mut out = Flow::Normal;
    loop {
        charge_step(st)?;
        let rets = call(st, &f, vec![s.clone(), ctl.clone()]);
        let rets = match rets {
            Ok(r) => r,
            Err(e) => {
                close_value(st, &closing, Some(&e))?;
                return Err(e);
            }
        };
        let first = rets.first().cloned().unwrap_or(Value::Nil);
        if first.is_nil() {
            break;
        }
        ctl = first;
        let mut inner = env.clone();
        for (i, n) in names.iter().enumerate() {
            inner = push(&inner, n, rets.get(i).cloned().unwrap_or(Value::Nil)).0;
        }
        match run_stats(st, &mut inner, fr, body) {
            Ok(Flow::Normal) => {}
            Ok(Flow::Break) => break,
            Ok(other) => {
                out = other;
                break;
            }
            Err(e) => {
                close_value(st, &closing, Some(&e))?;
                return Err(e);
            }
        }
    }
    close_value(st, &closing, None)?;
    Ok(out)
}

fn close_value(st: &mut State, v: &Value, err: Option<&LuaError>) -> R<()> {
    if truthy(v) {
        if let Some(h) = meta(v, "__close") {
            let args = match err {
                Some(e) => vec![clone_of(v), e.error_value()],
                None => vec![clone_of(v)],
            };
            call(st, &h, args)?;
        }
    }
    Ok(())
}

// ----------------------------------------------------------------- expressions

/// A global as the running chunk sees it: the chunk's own environment when `load` gave
/// it one, else the state's global table.
fn global_get(st: &mut State, fr: &Frame, name: &str) -> R<Value> {
    match fr.chunk_env.clone() {
        Some(env) => index(st, &env, Value::str(name)),
        None => Ok(st.get_global(name)),
    }
}

/// [`global_get`]'s write side.
fn global_set(st: &mut State, fr: &Frame, name: &str, v: Value) -> R<()> {
    match fr.chunk_env.clone() {
        Some(env) => set_index(st, &env, Value::str(name), v),
        None => {
            st.set_global(name, v);
            Ok(())
        }
    }
}

fn lookup(st: &mut State, env: &Scope, fr: &Frame, name: &str) -> R<Value> {
    if let Some(c) = find(env, name) {
        return Ok(c.borrow().clone());
    }
    let key = Value::str(name);
    if let Some(chunk_env) = fr.chunk_env.clone() {
        // A loaded chunk's environment: a table honours __index (the sandbox idiom),
        // anything else raises as the reference does.
        return index(st, &chunk_env, key);
    }
    // One key for both probes: the overlay (the 5.5 library) first, then the real globals.
    let b = fr.ov.borrow().raw_get(&key);
    Ok(if b.is_nil() {
        st.globals_ref().borrow().raw_get(&key)
    } else {
        b
    })
}

fn eval_list(st: &mut State, env: &Scope, fr: &Frame, es: &[Expr]) -> R<Vec<Value>> {
    let mut out = Vec::with_capacity(es.len());
    for (i, e) in es.iter().enumerate() {
        if i + 1 == es.len() {
            out.extend(eval_multi(st, env, fr, e)?);
        } else {
            out.push(eval(st, env, fr, e)?);
        }
    }
    Ok(out)
}

fn eval_multi(st: &mut State, env: &Scope, fr: &Frame, e: &Expr) -> R<Vec<Value>> {
    match e {
        Expr::Vararg => Ok(fr.varargs.clone()),
        Expr::Call(f, args, line) => {
            let fv = eval(st, env, fr, f)?;
            let a = eval_list(st, env, fr, args)?;
            call_at(st, &fv, a, *line, f)
        }
        Expr::Method(o, m, args, line) => {
            let ov = eval(st, env, fr, o)?;
            st.set_line(u32::try_from(*line).unwrap_or(0));
            let fv = index(st, &ov, Value::str(m))?;
            let mut a = vec![clone_of(&ov)];
            a.extend(eval_list(st, env, fr, args)?);
            call_at(st, &fv, a, *line, &Expr::Name(m.clone()))
        }
        other => Ok(vec![eval(st, env, fr, other)?]),
    }
}

fn call_at(
    st: &mut State,
    f: &Value,
    args: Vec<Value>,
    line: usize,
    callee: &Expr,
) -> R<Vec<Value>> {
    // The line the call is written on: what a traceback names when it fails.
    st.set_line(u32::try_from(line).unwrap_or(0));
    if !matches!(f, Value::Function(_)) && meta(f, "__call").is_none() {
        let what = match callee {
            Expr::Name(n) => format!(" (global or local '{n}')"),
            _ => String::new(),
        };
        return Err(rt(format!(
            "line {line}: attempt to call a {} value{what}",
            f.type_name()
        )));
    }
    call(st, f, args)
}

/// Call any callable value, normalising arguments for functions that are not 5.5-aware.
pub fn call(st: &mut State, f: &Value, args: Vec<Value>) -> R<Vec<Value>> {
    match f {
        Value::Function(fun) => {
            if fun.raw_values() {
                fun.call(st, &args)
            } else {
                let norm: Vec<Value> = args.iter().map(normalise).collect();
                fun.call(st, &norm)
            }
        }
        other => match meta(other, "__call") {
            Some(h) => {
                let mut a = vec![clone_of(other)];
                a.extend(args);
                call(st, &h, a)
            }
            None => Err(rt(format!("attempt to call a {} value", other.type_name()))),
        },
    }
}

/// What a 4.0-era function sees of a 5.5 value.
pub fn normalise(v: &Value) -> Value {
    match v {
        Value::Int(i) => Value::Number(*i as f64),
        Value::Bool(true) => Value::Number(1.0),
        Value::Bool(false) => Value::Nil,
        other => clone_of(other),
    }
}

fn eval(st: &mut State, env: &Scope, fr: &Frame, e: &Expr) -> R<Value> {
    Ok(match e {
        Expr::Nil => Value::Nil,
        Expr::True => Value::Bool(true),
        Expr::False => Value::Bool(false),
        Expr::Int(i) => Value::Int(*i),
        Expr::Num(n) => Value::Number(*n),
        Expr::Str(s) => Value::Str(Rc::new(s.clone())),
        Expr::Vararg => fr.varargs.first().cloned().unwrap_or(Value::Nil),
        Expr::Name(n) | Expr::Upval(n) => lookup(st, env, fr, n)?,
        Expr::Index(o, k) => {
            let ov = eval(st, env, fr, o)?;
            let kv = eval(st, env, fr, k)?;
            index(st, &ov, kv)?
        }
        Expr::Call(..) | Expr::Method(..) => eval_multi(st, env, fr, e)?
            .into_iter()
            .next()
            .unwrap_or(Value::Nil),
        Expr::Function(f) => closure(f, env, &fr.ov, fr.dialect, &fr.chunk_env),
        Expr::Paren(inner) => eval(st, env, fr, inner)?,
        Expr::Bin(BinOp::And, a, b, _) => {
            let l = eval(st, env, fr, a)?;
            if truthy(&l) {
                eval(st, env, fr, b)?
            } else {
                l
            }
        }
        Expr::Bin(BinOp::Or, a, b, _) => {
            let l = eval(st, env, fr, a)?;
            if truthy(&l) {
                l
            } else {
                eval(st, env, fr, b)?
            }
        }
        Expr::Bin(op, a, b, line) => {
            let l = eval(st, env, fr, a)?;
            let r = eval(st, env, fr, b)?;
            st.set_line(u32::try_from(*line).unwrap_or(0));
            binary_in(st, *op, l, r, fr.dialect).map_err(|e| at_line(e, *line))?
        }
        Expr::Un(op, a, line) => {
            let v = eval(st, env, fr, a)?;
            st.set_line(u32::try_from(*line).unwrap_or(0));
            unary(st, *op, v).map_err(|e| at_line(e, *line))?
        }
        Expr::Table(fields) => table(st, env, fr, fields)?,
    })
}

fn at_line(mut e: LuaError, line: usize) -> LuaError {
    if e.kind == LuaErrorKind::Runtime && !e.message.starts_with("line ") {
        e.message = format!("line {line}: {}", e.message);
    }
    e
}

fn table(st: &mut State, env: &Scope, fr: &Frame, fields: &[Field]) -> R<Value> {
    let t = Table::shared();
    let mut n = 1i64;
    let put = |st: &mut State, k: Value, v: Value| -> R<()> {
        if t.borrow_mut().raw_set_counted(k, v)? {
            st.charge_alloc(TABLE_CELL_BYTES)?;
        }
        Ok(())
    };
    for (i, f) in fields.iter().enumerate() {
        match f {
            Field::Keyed(k, v) => {
                let kv = eval(st, env, fr, k)?;
                let vv = eval(st, env, fr, v)?;
                if kv.is_nil() {
                    return Err(rt("table index is nil"));
                }
                put(st, kv, vv)?;
            }
            Field::Pos(e) => {
                if i + 1 == fields.len() {
                    for v in eval_multi(st, env, fr, e)? {
                        put(st, Value::Int(n), v)?;
                        n += 1;
                    }
                } else {
                    let v = eval(st, env, fr, e)?;
                    put(st, Value::Int(n), v)?;
                    n += 1;
                }
            }
        }
    }
    Ok(Value::Table(t))
}

// -------------------------------------------------------------------- metatables

/// The metamethod `ev` of a value, if its metatable has one.
pub fn meta(v: &Value, ev: &str) -> Option<Value> {
    let Value::Table(t) = v else { return None };
    let mt = t.borrow().metatable()?;
    let h = mt.borrow().raw_get(&Value::str(ev));
    if h.is_nil() {
        None
    } else {
        Some(h)
    }
}

/// `t[k]` with `__index` (and string methods).
pub fn index(st: &mut State, t: &Value, k: Value) -> R<Value> {
    let mut cur = clone_of(t);
    for _ in 0..100 {
        match &cur {
            Value::Table(tb) => {
                let raw = tb.borrow().raw_get(&k);
                if !raw.is_nil() {
                    return Ok(raw);
                }
                let mt = tb.borrow().metatable();
                match mt {
                    None => return crate::interp::index_get(st, &cur, k, None),
                    Some(mt) => {
                        let h = mt.borrow().raw_get(&Value::str("__index"));
                        match h {
                            Value::Nil => return Ok(Value::Nil),
                            Value::Function(_) => {
                                let r = call(st, &h, vec![clone_of(&cur), k])?;
                                return Ok(r.into_iter().next().unwrap_or(Value::Nil));
                            }
                            next => cur = next,
                        }
                    }
                }
            }
            Value::Str(_) => {
                let lib = crate::stdlib55::string_lib(st);
                return Ok(lib.borrow().raw_get(&k));
            }
            Value::Nil => return Err(rt("attempt to index a nil value")),
            other => return crate::interp::index_get(st, other, k, None),
        }
    }
    Err(rt("'__index' chain too long; possible loop"))
}

/// `t[k] = v` with `__newindex`.
pub fn set_index(st: &mut State, t: &Value, k: Value, v: Value) -> R<()> {
    let mut cur = clone_of(t);
    for _ in 0..100 {
        match &cur {
            Value::Table(tb) => {
                let mt = tb.borrow().metatable();
                let h = match &mt {
                    Some(mt) if tb.borrow().raw_get(&k).is_nil() => {
                        mt.borrow().raw_get(&Value::str("__newindex"))
                    }
                    _ => Value::Nil,
                };
                match h {
                    Value::Nil => {
                        if mt.is_none() {
                            return crate::interp::index_set(st, &cur, k, v, None);
                        }
                        if tb.borrow_mut().raw_set_counted(k, v)? {
                            st.charge_alloc(TABLE_CELL_BYTES)?;
                        }
                        return Ok(());
                    }
                    Value::Function(_) => {
                        call(st, &h, vec![clone_of(&cur), k, v])?;
                        return Ok(());
                    }
                    next => cur = next,
                }
            }
            other => return crate::interp::index_set(st, other, k, v, None),
        }
    }
    Err(rt("'__newindex' chain too long; possible loop"))
}

// ---------------------------------------------------------------------- operators

#[derive(Clone, Copy)]
enum Num {
    I(i64),
    F(f64),
}

fn tonum(v: &Value) -> Option<Num> {
    match v {
        Value::Int(i) => Some(Num::I(*i)),
        Value::Number(n) => Some(Num::F(*n)),
        Value::Str(s) => crate::num::string_to_number(s).map(Num::F),
        _ => None,
    }
}

fn f(n: Num) -> f64 {
    match n {
        Num::I(i) => i as f64,
        Num::F(x) => x,
    }
}

fn event(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "__add",
        BinOp::Sub => "__sub",
        BinOp::Mul => "__mul",
        BinOp::Div => "__div",
        BinOp::Idiv => "__idiv",
        BinOp::Mod => "__mod",
        BinOp::Pow => "__pow",
        BinOp::Concat => "__concat",
        BinOp::Band => "__band",
        BinOp::Bor => "__bor",
        BinOp::Bxor => "__bxor",
        BinOp::Shl => "__shl",
        BinOp::Shr => "__shr",
        BinOp::Eq | BinOp::Ne => "__eq",
        BinOp::Lt | BinOp::Gt => "__lt",
        BinOp::Le | BinOp::Ge => "__le",
        BinOp::And | BinOp::Or => "",
    }
}

fn first(v: Vec<Value>) -> Value {
    v.into_iter().next().unwrap_or(Value::Nil)
}

/// A value as the bytes `..` and `tostring` produce. Lua 5.0 prints a number with
/// `LUAI_NUMFMT "%.14g"` (`luaconf.h`), so `1/3` is `0.33333333333333` there and
/// `0.3333333333333333` in this runtime's 5.5 spelling; every other value converts the
/// same way in both dialects.
pub fn to_bytes_in(v: &Value, dialect: Dialect) -> Option<LuaString> {
    match v {
        Value::Number(n) if dialect == Dialect::Lua50 => {
            Some(crate::value::lstr(&crate::num::format_number_prec(*n, 14)))
        }
        other => other.to_bytes(),
    }
}

pub fn binary(st: &mut State, op: BinOp, l: Value, r: Value) -> R<Value> {
    binary_in(st, op, l, r, Dialect::Lua55)
}

/// [`binary`] in the given dialect: only number-to-text conversion in `..` differs.
pub fn binary_in(st: &mut State, op: BinOp, l: Value, r: Value, d: Dialect) -> R<Value> {
    match op {
        BinOp::Eq | BinOp::Ne => {
            let mut eq = values_equal(&l, &r);
            if !eq && matches!((&l, &r), (Value::Table(_), Value::Table(_))) {
                if let Some(h) = meta(&l, "__eq").or_else(|| meta(&r, "__eq")) {
                    eq = truthy(&first(call(st, &h, vec![l, r])?));
                }
            }
            Ok(Value::Bool(eq == (op == BinOp::Eq)))
        }
        BinOp::Lt => less(st, l, r, false),
        BinOp::Le => less(st, l, r, true),
        BinOp::Gt => less(st, r, l, false),
        BinOp::Ge => less(st, r, l, true),
        BinOp::Concat => {
            let ok = |v: &Value| matches!(v, Value::Str(_) | Value::Int(_) | Value::Number(_));
            if ok(&l) && ok(&r) {
                let mut out: Vec<u8> = to_bytes_in(&l, d).map(|s| (*s).clone()).unwrap_or_default();
                if let Some(b) = to_bytes_in(&r, d) {
                    out.extend_from_slice(&b);
                }
                st.charge_alloc(out.len() as u64)?;
                return Ok(Value::Str(Rc::new(out)));
            }
            metabin(st, op, l, r, "attempt to concatenate a")
        }
        _ => {
            let (a, b) = (tonum(&l), tonum(&r));
            let (Some(a), Some(b)) = (a, b) else {
                let bitwise = matches!(
                    op,
                    BinOp::Band | BinOp::Bor | BinOp::Bxor | BinOp::Shl | BinOp::Shr
                );
                return metabin(
                    st,
                    op,
                    l,
                    r,
                    if bitwise {
                        "attempt to perform bitwise operation on a"
                    } else {
                        "attempt to perform arithmetic on a"
                    },
                );
            };
            arith(op, a, b)
        }
    }
}

fn metabin(st: &mut State, op: BinOp, l: Value, r: Value, msg: &str) -> R<Value> {
    if let Some(h) = meta(&l, event(op)).or_else(|| meta(&r, event(op))) {
        return Ok(first(call(st, &h, vec![l, r])?));
    }
    // Host userdata and tagged tables keep their 4.0 tag methods.
    let old = match op {
        BinOp::Add => Some(crate::ast::BinOp::Add),
        BinOp::Sub => Some(crate::ast::BinOp::Sub),
        BinOp::Mul => Some(crate::ast::BinOp::Mul),
        BinOp::Div => Some(crate::ast::BinOp::Div),
        BinOp::Pow => Some(crate::ast::BinOp::Pow),
        BinOp::Concat => Some(crate::ast::BinOp::Concat),
        _ => None,
    };
    if let Some(o) = old {
        if matches!(l, Value::UserData(_) | Value::Table(_))
            || matches!(r, Value::UserData(_) | Value::Table(_))
        {
            return crate::interp::binary(st, o, normalise(&l), normalise(&r));
        }
    }
    let bad = if tonum(&l).is_some() || matches!(l, Value::Str(_)) && op == BinOp::Concat {
        &r
    } else {
        &l
    };
    Err(rt(format!("{msg} {} value", bad.type_name())))
}

fn arith(op: BinOp, a: Num, b: Num) -> R<Value> {
    use Num::{F, I};
    let int = |x: Num| -> R<i64> {
        match x {
            I(i) => Ok(i),
            F(v) => crate::num::float_to_integer(v)
                .ok_or_else(|| rt("number has no integer representation")),
        }
    };
    Ok(match op {
        BinOp::Add => match (a, b) {
            (I(x), I(y)) => Value::Int(x.wrapping_add(y)),
            _ => Value::Number(f(a) + f(b)),
        },
        BinOp::Sub => match (a, b) {
            (I(x), I(y)) => Value::Int(x.wrapping_sub(y)),
            _ => Value::Number(f(a) - f(b)),
        },
        BinOp::Mul => match (a, b) {
            (I(x), I(y)) => Value::Int(x.wrapping_mul(y)),
            _ => Value::Number(f(a) * f(b)),
        },
        BinOp::Div => Value::Number(f(a) / f(b)),
        BinOp::Pow => Value::Number(crate::math::pow(f(a), f(b))),
        BinOp::Idiv => match (a, b) {
            (I(_), I(0)) => return Err(rt("attempt to perform 'n//0'")),
            (I(x), I(y)) => {
                let q = x.wrapping_div(y);
                Value::Int(if (x % y != 0) && ((x ^ y) < 0) {
                    q - 1
                } else {
                    q
                })
            }
            _ => Value::Number((f(a) / f(b)).floor()),
        },
        BinOp::Mod => match (a, b) {
            (I(_), I(0)) => return Err(rt("attempt to perform 'n%%0'")),
            (I(x), I(y)) => {
                let mut m = x.wrapping_rem(y);
                if m != 0 && (m ^ y) < 0 {
                    m += y;
                }
                Value::Int(m)
            }
            _ => {
                let (x, y) = (f(a), f(b));
                let mut m = x % y;
                if m != 0.0 && (m < 0.0) != (y < 0.0) {
                    m += y;
                }
                Value::Number(m)
            }
        },
        BinOp::Band => Value::Int(int(a)? & int(b)?),
        BinOp::Bor => Value::Int(int(a)? | int(b)?),
        BinOp::Bxor => Value::Int(int(a)? ^ int(b)?),
        BinOp::Shl => Value::Int(shift(int(a)?, int(b)?)),
        BinOp::Shr => Value::Int(shift(int(a)?, int(b)?.wrapping_neg())),
        _ => return Err(rt("bad arithmetic operator")),
    })
}

/// Logical shift left by `n` (right when negative); 64 or more places gives 0.
fn shift(x: i64, n: i64) -> i64 {
    if n <= -64 || n >= 64 {
        0
    } else if n >= 0 {
        ((x as u64) << n) as i64
    } else {
        ((x as u64) >> (-n)) as i64
    }
}

fn less(st: &mut State, l: Value, r: Value, or_equal: bool) -> R<Value> {
    let res = match (&l, &r) {
        (Value::Int(a), Value::Int(b)) => Some(if or_equal { a <= b } else { a < b }),
        (Value::Int(_) | Value::Number(_), Value::Int(_) | Value::Number(_)) => {
            let (a, b) = (l.as_number().unwrap_or(0.0), r.as_number().unwrap_or(0.0));
            Some(if or_equal { a <= b } else { a < b })
        }
        (Value::Str(a), Value::Str(b)) => Some(if or_equal { a <= b } else { a < b }),
        _ => None,
    };
    if let Some(b) = res {
        return Ok(Value::Bool(b));
    }
    let ev = if or_equal { "__le" } else { "__lt" };
    if let Some(h) = meta(&l, ev).or_else(|| meta(&r, ev)) {
        return Ok(Value::Bool(truthy(&first(call(st, &h, vec![l, r])?))));
    }
    let (a, b) = (l.type_name(), r.type_name());
    Err(rt(if a == b {
        format!("attempt to compare two {a} values")
    } else {
        format!("attempt to compare {a} with {b}")
    }))
}

pub fn unary(st: &mut State, op: UnOp, v: Value) -> R<Value> {
    match op {
        UnOp::Not => Ok(Value::Bool(!truthy(&v))),
        UnOp::Neg => match &v {
            Value::Int(i) => Ok(Value::Int(i.wrapping_neg())),
            Value::Number(n) => Ok(Value::Number(-n)),
            _ => {
                if let Some(h) = meta(&v, "__unm") {
                    return Ok(first(call(st, &h, vec![clone_of(&v), clone_of(&v)])?));
                }
                match tonum(&v) {
                    Some(Num::I(i)) => Ok(Value::Int(i.wrapping_neg())),
                    Some(Num::F(n)) => Ok(Value::Number(-n)),
                    None => crate::interp::unary(st, crate::ast::UnOp::Neg, normalise(&v)),
                }
            }
        },
        UnOp::BNot => match v.as_integer() {
            Some(i) if !matches!(v, Value::Str(_)) => Ok(Value::Int(!i)),
            _ => match meta(&v, "__bnot") {
                Some(h) => Ok(first(call(st, &h, vec![clone_of(&v), clone_of(&v)])?)),
                None => Err(rt(format!(
                    "attempt to perform bitwise operation on a {} value",
                    v.type_name()
                ))),
            },
        },
        UnOp::Len => match &v {
            Value::Str(s) => Ok(Value::Int(s.len() as i64)),
            Value::Table(t) => match meta(&v, "__len") {
                Some(h) => Ok(first(call(st, &h, vec![clone_of(&v)])?)),
                None => Ok(Value::Int(t.borrow().array_len())),
            },
            _ => Err(rt(format!(
                "attempt to get length of a {} value",
                v.type_name()
            ))),
        },
    }
}

/// `tostring`: honours `__tostring`; numbers keep the 4.0 spelling.
pub fn tostr(st: &mut State, v: &Value) -> R<LuaString> {
    tostr_in(st, v, Dialect::Lua55)
}

/// [`tostr`] in the given dialect (5.0 prints numbers with `%.14g`).
pub fn tostr_in(st: &mut State, v: &Value, d: Dialect) -> R<LuaString> {
    if let Some(h) = meta(v, "__tostring") {
        let r = first(call(st, &h, vec![clone_of(v)])?);
        return r
            .to_bytes()
            .ok_or_else(|| rt("'__tostring' must return a string"));
    }
    Ok(match v {
        Value::Nil => crate::value::lstr("nil"),
        Value::Bool(b) => crate::value::lstr(if *b { "true" } else { "false" }),
        Value::Int(_) | Value::Number(_) | Value::Str(_) => to_bytes_in(v, d).unwrap_or_default(),
        // The 4.0 spelling, with no address: log and message text stay reproducible.
        other => crate::value::lstr(&crate::value::short_describe(other)),
    })
}
