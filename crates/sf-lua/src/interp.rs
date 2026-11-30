// SPDX-License-Identifier: GPL-3.0-or-later
//! The tree-walking interpreter for the Lua 4.0 dialect this crate parses.
//!
//! Locals are resolved to flat slots at parse time, so a call frame is a `Vec<Value>` whose
//! slot 0 is parameter `a`. A block's locals are pushed in slot order and dropped by
//! truncating to the length recorded on entry, so a loop body reuses exactly the slots the
//! parser assigned — and every iteration gets fresh values.
//!
//! Upvalues are Lua 4.0's own mechanism: a closure freezes `%name` **at instantiation**, which
//! is why `function f() local b = 5 return function() return %b end end` answers `5` even
//! after `b` changes, while `%b.x = 1` still reaches the caller's table.
//!
//! Runtime messages are the reference's, because the engine's `_ERRORMESSAGE` log and the
//! scripts' own error handling read them: `attempt to perform arithmetic on a table value`,
//! `attempt to index global `x' (a nil value)`, `attempt to call a nil value`.

use std::cell::RefCell;
use std::rc::Rc;

use crate::ast::{Block, Chunk, Expr, Field, FunctionProto, Stat, UnOp, VarRef};
use crate::error::{LuaError, LuaErrorKind, R};
use crate::value::{
    clone_of, tag_of, truthy, values_equal, Event, LuaFn, LuaString, Table, Value, TABLE_CELL_BYTES,
};
use crate::vm::State;

/// What a statement sequence produced.
enum Flow {
    Normal,
    Break,
    Return(Vec<Value>),
}

/// The result of evaluating an expression: one value, or the list of a call in the last
/// position of an expression list (Lua truncates and expands lists to fit their context).
enum Res {
    One(Value),
    Many(Vec<Value>),
}

impl Res {
    fn one(self) -> Value {
        match self {
            Res::One(v) => v,
            Res::Many(v) => v.into_iter().next().unwrap_or(Value::Nil),
        }
    }

    fn into_vec(self) -> Vec<Value> {
        match self {
            Res::One(v) => vec![v],
            Res::Many(v) => v,
        }
    }
}

/// A Lua function value: its compiled body plus the values its upvalues froze.
pub struct LuaClosure {
    pub proto: Rc<FunctionProto>,
    pub ups: Vec<Value>,
}

impl std::fmt::Debug for LuaClosure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<lua function {}>", self.proto.name)
    }
}

impl LuaFn for LuaClosure {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        // The depth guard: every Lua frame costs several native frames, so the bound is
        // deliberately tighter than the reference's 2000 and must trip as a Lua error.
        st.enter()?;
        st.push_frame(
            Rc::clone(&self.proto.source),
            Some(Rc::clone(&self.proto.name)),
            self.proto.line,
        );
        let mut out = self.run_frame(st, args);
        // Before the frame goes: the failing statement's line is still in it (scripts-r70).
        if let Err(e) = &mut out {
            st.take_trace(e);
        }
        st.pop_frame();
        st.leave();
        out
    }
}
impl LuaClosure {
    /// The body of a call, once the depth guard has admitted it.
    fn run_frame(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        let mut frame = Machine::new(self.ups.clone());
        // Parameters: a non-vararg function adjusts its argument list, so extra
        // arguments are dropped and missing ones become nil.
        let n = self.proto.params.len();
        for i in 0..n {
            frame.slots.push(match args.get(i) {
                Some(v) => clone_of(v),
                None => Value::Nil,
            });
        }
        let varargs: Vec<Value> = if self.proto.is_vararg {
            args.iter().skip(n).cloned().collect()
        } else {
            Vec::new()
        };
        // A vararg function sees its extra arguments as the `arg` local: a table
        // `{1..n}` with a trailing `n` field, exactly as the bytecode machine packs it.
        if self.proto.is_vararg {
            let packed = Table::shared();
            // The `arg` table is storage the chunk asked for: one cell per argument, plus `n`.
            // Charge before building it, so a hostile argument count is refused, not packed.
            st.charge_alloc(
                TABLE_CELL_BYTES.saturating_mul((varargs.len() as u64).saturating_add(1)),
            )?;
            for (i, v) in varargs.iter().enumerate() {
                let _ = packed
                    .borrow_mut()
                    .raw_set(Value::Number((i + 1) as f64), clone_of(v));
            }
            let _ = packed
                .borrow_mut()
                .raw_set(Value::str("n"), Value::Number(varargs.len() as f64));
            frame.slots.push(Value::Table(packed));
        }
        match exec_block(st, &mut frame, &self.proto.body, &varargs) {
            Ok(Flow::Return(v)) => Ok(v),
            Ok(_) => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    #[allow(dead_code)] // part of the host ABI, used once a script error names a function
    fn describe(&self) -> String {
        format!("<lua function {}>", self.proto.name)
    }
}

/// Run a chunk; a chunk returns what its `return` statement says, or nothing.
pub fn run_chunk(st: &mut State, chunk: &Chunk) -> R<Vec<Value>> {
    let proto = Rc::new(chunk.proto.clone());
    let closure = LuaClosure {
        proto,
        ups: Vec::new(),
    };
    closure.call(st, &[])
}

/// Call any callable value.
pub fn call_value(st: &mut State, f: &Value, args: Vec<Value>) -> R<Vec<Value>> {
    match f {
        Value::Function(fun) => {
            let mut out = fun.call(st, &args);
            // A host function keeps no frame of its own: the error names the script frames it
            // was called from (scripts-r70).
            if let Err(e) = &mut out {
                st.take_trace(e);
            }
            out
        }
        other => {
            let mut e = LuaError::runtime(format!("attempt to call a {} value", other.type_name()));
            st.take_trace(&mut e);
            Err(e)
        }
    }
}

/// The live frame: the slots of the innermost function, its frozen upvalues, and how many
/// loops enclose the statement being run (so a stray `break` is refused).
struct Machine {
    slots: Vec<Value>,
    ups: Vec<Value>,
    in_loop: usize,
}

impl Machine {
    fn new(ups: Vec<Value>) -> Machine {
        Machine {
            slots: Vec::new(),
            ups,
            in_loop: 0,
        }
    }

    fn slot(&self, i: usize) -> Value {
        match self.slots.get(i) {
            Some(v) => clone_of(v),
            None => Value::Nil,
        }
    }
}

/// Charge one step and refuse when the caller's budget is spent. Called per statement **and at
/// the top of every loop iteration**, because a loop with an empty body (`while 1 do end`) never
/// reaches a statement and would otherwise spin forever. The SOURCE arm must be bounded exactly
/// like the bytecode arm (`bcexec`) - a mod loads source, not bytecode.
pub(crate) fn charge_step(st: &mut State) -> R<()> {
    if st.steps >= st.step_budget {
        return Err(LuaError::new(
            LuaErrorKind::Limit,
            format!("step budget of {} statements exhausted", st.step_budget),
        ));
    }
    st.steps = st.steps.saturating_add(1);
    Ok(())
}

fn exec_block(st: &mut State, m: &mut Machine, block: &Block, varargs: &[Value]) -> R<Flow> {
    let mark = m.slots.len();
    let mut out = Flow::Normal;
    for (i, stat) in block.stats.iter().enumerate() {
        if let Err(e) = charge_step(st) {
            m.slots.truncate(mark);
            return Err(e);
        }
        // The line this statement starts on: what a failed call in it reports.
        st.set_line(block.line_of(i));
        match exec_stat(st, m, stat, varargs, block.line_of(i))? {
            Flow::Normal => {}
            other => {
                out = other;
                break;
            }
        }
    }
    m.slots.truncate(mark);
    Ok(out)
}

fn exec_stat(
    st: &mut State,
    m: &mut Machine,
    stat: &Stat,
    varargs: &[Value],
    line: u32,
) -> R<Flow> {
    // A loop or an `if` re-states its own line before a later condition runs: the body's last
    // statement would otherwise be the line the frame still names (scripts-r70 review).
    let _ = line;
    match stat {
        Stat::Call(e) => {
            eval(st, m, e, varargs)?;
            Ok(Flow::Normal)
        }
        Stat::Assign(lhs, rhs) => {
            // Every right-hand side is evaluated before anything is assigned.
            let mut values: Vec<Value> = Vec::with_capacity(rhs.len());
            for (i, e) in rhs.iter().enumerate() {
                if i + 1 == rhs.len() {
                    values.extend(eval(st, m, e, varargs)?.into_vec());
                } else {
                    values.push(eval(st, m, e, varargs)?.one());
                }
            }
            for (i, target) in lhs.iter().enumerate() {
                let v = values.get(i).cloned().unwrap_or(Value::Nil);
                assign(st, m, target, v, varargs)?;
            }
            Ok(Flow::Normal)
        }
        Stat::Do(b) => exec_block(st, m, b, varargs),
        Stat::While(cond, body) => {
            m.in_loop += 1;
            let mut out = Flow::Normal;
            loop {
                charge_step(st)?;
                st.set_line(line);
                if !truthy(&eval(st, m, cond, varargs)?.one()) {
                    break;
                }
                match exec_block(st, m, body, varargs)? {
                    Flow::Normal => {}
                    Flow::Break => break,
                    Flow::Return(v) => {
                        out = Flow::Return(v);
                        break;
                    }
                }
            }
            m.in_loop -= 1;
            Ok(out)
        }
        Stat::Repeat(body, cond) => {
            // The `until` condition sees the body's locals, so the block's scope stays open
            // until the condition has been evaluated.
            m.in_loop += 1;
            let mark = m.slots.len();
            let mut out = Flow::Normal;
            loop {
                charge_step(st)?;
                match exec_block(st, m, body, varargs)? {
                    Flow::Normal => {}
                    Flow::Break => break,
                    Flow::Return(v) => {
                        out = Flow::Return(v);
                        break;
                    }
                }
                st.set_line(line);
                if truthy(&eval(st, m, cond, varargs)?.one()) {
                    break;
                }
            }
            m.slots.truncate(mark);
            m.in_loop -= 1;
            Ok(out)
        }
        Stat::If(arms, else_body) => {
            for (cond, body) in arms {
                st.set_line(line);
                if truthy(&eval(st, m, cond, varargs)?.one()) {
                    return exec_block(st, m, body, varargs);
                }
            }
            match else_body {
                Some(b) => exec_block(st, m, b, varargs),
                None => Ok(Flow::Normal),
            }
        }
        Stat::NumFor(_, e1, e2, e3, body) => {
            let start = eval(st, m, e1, varargs)?.one();
            let stop = eval(st, m, e2, varargs)?.one();
            let step = match e3 {
                Some(e) => eval(st, m, e, varargs)?.one(),
                None => Value::Number(1.0),
            };
            let start = as_number(&start, "'for' initial value")?;
            let stop = as_number(&stop, "'for' limit")?;
            let step = as_number(&step, "'for' step")?;
            if step == 0.0 {
                return Err(LuaError::runtime("'for' step is zero"));
            }
            m.in_loop += 1;
            let mut out = Flow::Normal;
            let mark = m.slots.len();
            let mut i = start;
            loop {
                charge_step(st)?;
                let past = if step > 0.0 { i > stop } else { i < stop };
                if past {
                    break;
                }
                // The loop variable is the body block's first local.
                m.slots.push(Value::Number(i));
                match exec_block(st, m, body, varargs)? {
                    Flow::Normal => {}
                    Flow::Break => break,
                    Flow::Return(v) => {
                        m.slots.truncate(mark);
                        out = Flow::Return(v);
                        break;
                    }
                }
                m.slots.truncate(mark);
                i += step;
            }
            m.slots.truncate(mark);
            m.in_loop -= 1;
            Ok(out)
        }
        Stat::GenFor(names, exprs, body) => {
            // Lua 4.0's generic `for` iterates a *table*, not an iterator triple: the
            // single expression must be a table and each step yields a key and a value.
            let mut evaluated = Vec::new();
            for e in exprs {
                evaluated.push(eval(st, m, e, varargs)?.one());
            }
            let first = evaluated.first().cloned().unwrap_or(Value::Nil);
            let Value::Table(table) = first else {
                return Err(LuaError::runtime("`for' table must be a table"));
            };
            // The declared names are the loop's locals, key first.
            let wanted = names.len().max(1);
            m.in_loop += 1;
            let mut out = Flow::Normal;
            let mark = m.slots.len();
            let mut cursor: Option<Value> = None;
            loop {
                charge_step(st)?;
                let next = match cursor {
                    None => table.borrow().raw_next(None),
                    Some(ref key) => table.borrow().raw_next(Some(key)),
                };
                let Some(Some((key, value))) = next else {
                    break;
                };
                cursor = Some(clone_of(&key));
                m.slots.push(clone_of(&key));
                if wanted > 1 {
                    m.slots.push(clone_of(&value));
                }
                match exec_block(st, m, body, varargs)? {
                    Flow::Normal => {}
                    Flow::Break => break,
                    Flow::Return(v) => {
                        m.slots.truncate(mark);
                        out = Flow::Return(v);
                        break;
                    }
                }
                m.slots.truncate(mark);
            }
            m.slots.truncate(mark);
            m.in_loop -= 1;
            Ok(out)
        }
        Stat::Function(target, proto) => {
            let closure = make_closure(st, m, proto);
            assign(st, m, target, closure, varargs)?;
            Ok(Flow::Normal)
        }
        Stat::Local(_names, exprs) => {
            // The parser allocated one slot per name in order, and this statement pushes
            // them in the same order — they are exactly the block's newest locals.
            let mut values: Vec<Value> = Vec::with_capacity(exprs.len());
            for (i, e) in exprs.iter().enumerate() {
                if i + 1 == exprs.len() {
                    values.extend(eval(st, m, e, varargs)?.into_vec());
                } else {
                    values.push(eval(st, m, e, varargs)?.one());
                }
            }
            for (i, _n) in _names.iter().enumerate() {
                m.slots.push(values.get(i).cloned().unwrap_or(Value::Nil));
            }
            Ok(Flow::Normal)
        }
        Stat::Return(exprs) => {
            let mut out = Vec::new();
            for (i, e) in exprs.iter().enumerate() {
                if i + 1 == exprs.len() {
                    out.extend(eval(st, m, e, varargs)?.into_vec());
                } else {
                    out.push(eval(st, m, e, varargs)?.one());
                }
            }
            Ok(Flow::Return(out))
        }
        Stat::Break => {
            if m.in_loop == 0 {
                return Err(LuaError::runtime("no loop to break"));
            }
            Ok(Flow::Break)
        }
    }
}

/// Make a closure value, freezing every upvalue from the frame that is running now.
fn make_closure(st: &mut State, m: &Machine, proto: &FunctionProto) -> Value {
    let mut ups = Vec::with_capacity(proto.upvalues.len());
    for up in &proto.upvalues {
        ups.push(match &up.from {
            // A local of the frame creating the closure: its value now, copied.
            VarRef::Local(slot) => m.slot(*slot),
            VarRef::Global(name) => st.get_global(&String::from_utf8_lossy(name)),
            VarRef::Upvalue(i) => m.ups.get(*i).cloned().unwrap_or(Value::Nil),
        });
    }
    Value::Function(Rc::new(LuaClosure {
        proto: Rc::new(proto.clone()),
        ups,
    }))
}

// ------------------------------------------------------------------- expressions

fn eval(st: &mut State, m: &mut Machine, e: &Expr, varargs: &[Value]) -> R<Res> {
    match e {
        Expr::Nil => Ok(Res::One(Value::Nil)),
        Expr::Num(n) => Ok(Res::One(Value::Number(*n))),
        Expr::Str(s) => Ok(Res::One(Value::Str(str_ref(s)))),
        Expr::Varargs => Ok(Res::Many(varargs.to_vec())),
        Expr::Var(r) => Ok(Res::One(read_var(st, m, r))),
        Expr::Upval(r) => Ok(Res::One(match r {
            VarRef::Upvalue(i) => m.ups.get(*i).cloned().unwrap_or(Value::Nil),
            _ => Value::Nil,
        })),
        Expr::Index(obj, key) => {
            let t = eval(st, m, obj, varargs)?.one();
            let k = eval(st, m, key, varargs)?.one();
            let who = describe_lvalue(obj);
            Ok(Res::One(index_get(st, &t, k, who.as_deref())?))
        }
        Expr::Function(proto) => Ok(Res::One(make_closure(st, m, proto))),
        Expr::Table(fields) => {
            let t = Table::shared();
            let mut n = 0usize;
            for f in fields {
                match f {
                    Field::List(e) => {
                        n += 1;
                        let v = eval(st, m, e, varargs)?.one();
                        set_charged(st, &t, Value::Number(n as f64), v)?;
                    }
                    Field::Named(name, e) => {
                        let v = eval(st, m, e, varargs)?.one();
                        set_charged(st, &t, Value::Str(str_ref(name)), v)?;
                    }
                    Field::Keyed(k, e) => {
                        let kv = eval(st, m, k, varargs)?.one();
                        let v = eval(st, m, e, varargs)?.one();
                        set_charged(st, &t, kv, v)?;
                    }
                }
            }
            Ok(Res::One(Value::Table(t)))
        }
        Expr::Call(callee, args) => {
            let f = eval(st, m, callee, varargs)?.one();
            let mut argv = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                if i + 1 == args.len() {
                    argv.extend(eval(st, m, a, varargs)?.into_vec());
                } else {
                    argv.push(eval(st, m, a, varargs)?.one());
                }
            }
            // A call with no results contributes nothing to an expression list,
            // so the list truncates (the reference prints an empty line for
            // print(f()) when f returns nothing).
            let results = call_value(st, &f, argv)?;
            Ok(Res::Many(results))
        }
        // A method call: the receiver is the first argument, so `t:m(a)` is `t.m(t, a)`.
        Expr::Method(receiver, method, args) => {
            let recv = eval(st, m, receiver, varargs)?.one();
            let func = index_get(
                st,
                &recv,
                Value::Str(str_ref(method)),
                describe_lvalue(receiver).as_deref(),
            )?;
            let mut argv = Vec::with_capacity(args.len() + 1);
            argv.push(recv);
            for (i, a) in args.iter().enumerate() {
                if i + 1 == args.len() {
                    argv.extend(eval(st, m, a, varargs)?.into_vec());
                } else {
                    argv.push(eval(st, m, a, varargs)?.one());
                }
            }
            let results = call_value(st, &func, argv)?;
            Ok(Res::Many(results))
        }
        Expr::And(a, b) => {
            let l = eval(st, m, a, varargs)?.one();
            if !truthy(&l) {
                return Ok(Res::One(l));
            }
            Ok(Res::One(eval(st, m, b, varargs)?.one()))
        }
        Expr::Or(a, b) => {
            let l = eval(st, m, a, varargs)?.one();
            if truthy(&l) {
                return Ok(Res::One(l));
            }
            Ok(Res::One(eval(st, m, b, varargs)?.one()))
        }
        Expr::Bin(op, a, b) => {
            let l = eval(st, m, a, varargs)?.one();
            let r = eval(st, m, b, varargs)?.one();
            Ok(Res::One(binary(st, *op, l, r)?))
        }
        Expr::Un(op, a) => {
            let v = eval(st, m, a, varargs)?.one();
            Ok(Res::One(unary(st, *op, v)?))
        }
    }
}

fn str_ref(s: &[u8]) -> LuaString {
    Rc::new(s.to_vec())
}

/// Write one field into a table, charging the memory budget for a cell the table did not
/// already hold. The constructor and the vararg pack ignore a failed write exactly as they did
/// before (a `nil` key in a constructor is silently dropped there; the assignment path reports
/// it), but a write that *succeeds* and grows the table is billed.
fn set_charged(st: &mut State, t: &Rc<RefCell<Table>>, key: Value, value: Value) -> R<()> {
    if t.borrow_mut().raw_set_counted(key, value).unwrap_or(false) {
        st.charge_alloc(TABLE_CELL_BYTES)?;
    }
    Ok(())
}

fn read_var(st: &mut State, m: &Machine, r: &VarRef) -> Value {
    match r {
        VarRef::Local(i) => m.slot(*i),
        VarRef::Global(name) => st.get_global(&String::from_utf8_lossy(name)),
        VarRef::Upvalue(i) => m.ups.get(*i).cloned().unwrap_or(Value::Nil),
    }
}

fn assign(
    st: &mut State,
    m: &mut Machine,
    target: &Expr,
    value: Value,
    varargs: &[Value],
) -> R<()> {
    match target {
        Expr::Var(VarRef::Local(i)) => {
            while m.slots.len() <= *i {
                m.slots.push(Value::Nil);
            }
            if let Some(dst) = m.slots.get_mut(*i) {
                *dst = value;
            }
            Ok(())
        }
        Expr::Var(VarRef::Global(name)) => {
            st.set_global(&String::from_utf8_lossy(name), value);
            Ok(())
        }
        Expr::Var(VarRef::Upvalue(_)) => Err(LuaError::runtime("cannot change an upvalue")),
        Expr::Index(obj, key) => {
            let t = eval(st, m, obj, varargs)?.one();
            let k = eval(st, m, key, varargs)?.one();
            let who = describe_lvalue(obj);
            index_set(st, &t, k, value, who.as_deref())
        }
        _ => Err(LuaError::runtime("cannot assign to this expression")),
    }
}

// --------------------------------------------------------------------- indexing

/// `t[k]`, with the 4.0 `gettable` and `index` events.
/// The name a global reference will report in an error, for `math.floor` style failures.
fn describe_lvalue(e: &Expr) -> Option<String> {
    match e {
        Expr::Var(VarRef::Global(name)) => Some(String::from_utf8_lossy(name).into_owned()),
        _ => None,
    }
}
pub(crate) fn index_get(st: &mut State, t: &Value, k: Value, who: Option<&str>) -> R<Value> {
    match t {
        Value::Table(table) => {
            let raw = table.borrow().raw_get(&k);
            if !raw.is_nil() {
                return Ok(raw);
            }
            if let Some(f) = event_method(st, t, Event::Gettable) {
                return call_value(st, &f, vec![clone_of(t), k]).map(one);
            }
            if let Some(f) = event_method(st, t, Event::Index) {
                // `index` may be a table (index again through it) or a function (call it).
                if let Some(sub) = f.as_table() {
                    return index_get(st, &Value::Table(sub), k, who);
                }
                return call_value(st, &f, vec![clone_of(t), k]).map(one);
            }
            Ok(Value::Nil)
        }
        Value::Str(_) => {
            // Strings are not indexable in 4.0: `strsub(s, i)` is the way.
            if let Some(f) = event_method(st, t, Event::Gettable) {
                return call_value(st, &f, vec![clone_of(t), k]).map(one);
            }
            Err(LuaError::runtime("attempt to index a string value"))
        }
        Value::Nil => {
            // The reference names a nil global:
            //   attempt to index global `x` (a nil value)
            let text = match who {
                Some(name) => format!("attempt to index global `{name}' (a nil value)"),
                None => "attempt to index a nil value".to_string(),
            };
            Err(LuaError::runtime(text))
        }
        other => {
            if let Some(f) = event_method(st, other, Event::Gettable) {
                return call_value(st, &f, vec![clone_of(other), k]).map(one);
            }
            Err(LuaError::runtime(format!(
                "attempt to index a {} value",
                other.type_name()
            )))
        }
    }
}

pub(crate) fn index_set(
    st: &mut State,
    t: &Value,
    k: Value,
    v: Value,
    _who: Option<&str>,
) -> R<()> {
    match t {
        Value::Table(table) => {
            if let Some(f) = event_method(st, t, Event::Settable) {
                call_value(st, &f, vec![clone_of(t), k, v])?;
                return Ok(());
            }
            // This is the one table-write path both machines share (`t[k]=v` in source,
            // `SETTABLE` in bytecode), so the cell is billed here rather than at each caller.
            if table.borrow_mut().raw_set_counted(k, v)? {
                st.charge_alloc(TABLE_CELL_BYTES)?;
            }
            Ok(())
        }
        other => {
            if let Some(f) = event_method(st, other, Event::Settable) {
                call_value(st, &f, vec![clone_of(other), k, v])?;
                return Ok(());
            }
            Err(LuaError::runtime(format!(
                "attempt to index a {} value",
                other.type_name()
            )))
        }
    }
}

/// The function registered for this value's tag under this event, if any.
fn event_method(st: &State, v: &Value, event: Event) -> Option<Value> {
    let tag = tag_of(v);
    st.get_event_method(tag, event)
}

// -------------------------------------------------------------------- operators

fn as_number(v: &Value, what: &str) -> R<f64> {
    match v.as_number() {
        Some(n) => Ok(n),
        None => Err(LuaError::runtime(format!(
            "attempt to perform arithmetic on a {} value ({what})",
            v.type_name()
        ))),
    }
}

pub(crate) fn binary(st: &mut State, op: crate::ast::BinOp, l: Value, r: Value) -> R<Value> {
    use crate::ast::BinOp;
    match op {
        BinOp::Eq => Ok(lua_bool(values_equal(&l, &r))),
        BinOp::Ne => Ok(lua_bool(!values_equal(&l, &r))),
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
            // Mixed types are a run-time error in 4.0, not a coercion: the reference answers
            // "attempt to compare number with string" for 1 < '2'.
            let both_numbers = matches!(l, Value::Number(_)) && matches!(r, Value::Number(_));
            let both_strings = matches!(&l, Value::Str(_)) && matches!(&r, Value::Str(_));
            if both_numbers {
                let a = l.as_number().unwrap_or(0.0);
                let b = r.as_number().unwrap_or(0.0);
                let truth = match op {
                    BinOp::Lt => a < b,
                    BinOp::Gt => a > b,
                    BinOp::Le => a <= b,
                    BinOp::Ge => a >= b,
                    _ => false,
                };
                // A false comparison is NIL, not the number 0: `if 2 > 3` must take the
                // else branch, and only nil is false in 4.0.
                if truth {
                    Ok(Value::Number(1.0))
                } else {
                    Ok(Value::Nil)
                }
            } else if both_strings {
                let order = match (&l, &r) {
                    (Value::Str(a), Value::Str(b)) => cmp_str(a, b),
                    _ => 0.0,
                };
                let truth = match op {
                    BinOp::Lt => order < 0.0,
                    BinOp::Gt => order > 0.0,
                    BinOp::Le => order <= 0.0,
                    BinOp::Ge => order >= 0.0,
                    _ => false,
                };
                if truth {
                    Ok(Value::Number(1.0))
                } else {
                    Ok(Value::Nil)
                }
            } else if let Some(f) = event_method(st, &l, Event::Lt) {
                call_value(st, &f, vec![l, r]).map(one)
            } else {
                // The reference's `luaG_ordererror`: two values of the same type report
                // "two X values", mixed types report "X with Y". (Its `t1[2]==t2[2]` check
                // is equivalent to a name comparison for the six Lua 4.0 type names, whose
                // third characters are all distinct.) Measured against the reference:
                // `print(nil < nil)` answers "attempt to compare two nil values".
                let (lt, rt) = (l.type_name(), r.type_name());
                let msg = if lt == rt {
                    format!("attempt to compare two {lt} values")
                } else {
                    format!("attempt to compare {lt} with {rt}")
                };
                Err(LuaError::runtime(msg))
            }
        }
        BinOp::Concat => {
            let a = match l.to_bytes() {
                Some(b) => b,
                None => {
                    return Err(LuaError::runtime(format!(
                        "attempt to concat a {} value",
                        l.type_name()
                    )))
                }
            };
            let b = match r.to_bytes() {
                Some(b) => b,
                None => {
                    return Err(LuaError::runtime(format!(
                        "attempt to concat a {} value",
                        r.type_name()
                    )))
                }
            };
            let mut out = Vec::with_capacity(a.len() + b.len());
            out.extend_from_slice(&a);
            out.extend_from_slice(&b);
            // `..` is the sharpest way to make bytes out of steps: `s = s..s` doubles the
            // string in one charged statement, so a step budget can be spent and never
            // approached while the allocation runs away. Bill the bytes here, where both
            // machines pass through.
            st.charge_alloc(out.len() as u64)?;
            Ok(Value::Str(Rc::new(out)))
        }
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow => {
            let use_tags = !(l.as_number().is_some() && r.as_number().is_some());
            if use_tags {
                let ev = match op {
                    BinOp::Add => Some(Event::Add),
                    BinOp::Sub => Some(Event::Sub),
                    BinOp::Mul => Some(Event::Mul),
                    BinOp::Div => Some(Event::Div),
                    BinOp::Pow => Some(Event::Pow),
                    _ => None,
                };
                if let Some(ev) = ev {
                    if let Some(f) = event_method(st, &l, ev) {
                        return call_value(st, &f, vec![l, r]).map(one);
                    }
                }
            }
            let a = as_number(&l, "arithmetic")?;
            let b = as_number(&r, "arithmetic")?;
            let v = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => a / b,
                BinOp::Pow => crate::math::pow(a, b),
                _ => 0.0,
            };
            Ok(Value::Number(v))
        }
        BinOp::And | BinOp::Or => Ok(Value::Nil),
    }
}

/// Compare two Lua strings by the reference's rule: byte values, shorter first on a tie.
fn cmp_str(a: &LuaString, b: &LuaString) -> f64 {
    let n = a.len().min(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return if x < y { -1.0 } else { 1.0 };
        }
    }
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Less => -1.0,
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Greater => 1.0,
    }
}

pub(crate) fn unary(st: &mut State, op: UnOp, v: Value) -> R<Value> {
    match op {
        UnOp::Not => Ok(lua_bool(!truthy(&v))),
        UnOp::Neg => {
            if v.as_number().is_none() {
                if let Some(f) = event_method(st, &v, Event::Unm) {
                    return call_value(st, &f, vec![v.clone(), v.clone()])
                        .map(|r| r.into_iter().next().unwrap_or(Value::Nil));
                }
                return Err(LuaError::runtime(format!(
                    "attempt to perform arithmetic on a {} value",
                    v.type_name()
                )));
            }
            let n = as_number(&v, "arithmetic")?;
            // The plain IEEE negation: a computed `-0.0` prints "-0" in the reference.
            Ok(Value::Number(-n))
        }
    }
}

fn one(v: Vec<Value>) -> Value {
    v.into_iter().next().unwrap_or(Value::Nil)
}

/// A Lua 4.0 truth: 1 for true, `nil` for false. Only nil is false, so `0` is true and a
/// failed comparison must be nil rather than the number 0.
fn lua_bool(truth: bool) -> Value {
    if truth {
        Value::Number(1.0)
    } else {
        Value::Nil
    }
}
