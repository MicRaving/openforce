// SPDX-License-Identifier: GPL-3.0-or-later
//! The bytecode executor: the reference's `lvm.c` machine, over the same value model and
//! tag-event dispatch the tree-walking interpreter uses.
//!
//! This is the arm the T6.6 decision requires (ledger WPF-7): retail runs precompiled Lua
//! 4.0 chunks, and 104 of the official scripts have bytecode that is *not* the compile of
//! the corresponding loose source, so running the shipped bytes - not a re-parse of some
//! nearby text - is what reproduces retail behaviour.
//!
//! The machine is a stack machine: each frame owns a value stack, locals occupy the low
//! slots, and expressions push temporaries above them. `OP_RETURN U` hands back the values
//! from slot `U` upward; `OP_CALL A B` calls the value in slot `A` and leaves its results
//! where it stood; `OP_TAILCALL A B` is the same call whose results become the frame's own,
//! starting at slot `B`. Everything else - arithmetic, indexing, comparison, concatenation -
//! goes through the same helpers the tree-walker uses, so the two engines cannot drift in
//! error messages or in tag-method dispatch.

use std::rc::Rc;

use crate::ast::{BinOp, UnOp};
use crate::bytecode::BcProto;
use crate::error::{LuaError, LuaErrorKind, R};
use crate::interp::{binary, call_value, index_get, index_set, unary};
use crate::num::string_to_number;
use crate::value::{
    clone_of, lstr, truthy, values_equal, LuaFn, LuaString, Table, Value, TABLE_CELL_BYTES,
};
use crate::vm::State;

pub const OP_END: u32 = 0;
pub const OP_RETURN: u32 = 1;
pub const OP_CALL: u32 = 2;
pub const OP_TAILCALL: u32 = 3;
pub const OP_PUSHNIL: u32 = 4;
pub const OP_POP: u32 = 5;
pub const OP_PUSHINT: u32 = 6;
pub const OP_PUSHSTRING: u32 = 7;
pub const OP_PUSHNUM: u32 = 8;
pub const OP_PUSHNEGNUM: u32 = 9;
pub const OP_PUSHUPVALUE: u32 = 10;
pub const OP_GETLOCAL: u32 = 11;
pub const OP_GETGLOBAL: u32 = 12;
pub const OP_GETTABLE: u32 = 13;
pub const OP_GETDOTTED: u32 = 14;
pub const OP_GETINDEXED: u32 = 15;
pub const OP_PUSHSELF: u32 = 16;
pub const OP_CREATETABLE: u32 = 17;
pub const OP_SETLOCAL: u32 = 18;
pub const OP_SETGLOBAL: u32 = 19;
pub const OP_SETTABLE: u32 = 20;
pub const OP_SETLIST: u32 = 21;
pub const OP_SETMAP: u32 = 22;
pub const OP_ADD: u32 = 23;
pub const OP_ADDI: u32 = 24;
pub const OP_SUB: u32 = 25;
pub const OP_MULT: u32 = 26;
pub const OP_DIV: u32 = 27;
pub const OP_POW: u32 = 28;
pub const OP_CONCAT: u32 = 29;
pub const OP_MINUS: u32 = 30;
pub const OP_NOT: u32 = 31;
pub const OP_JMPNE: u32 = 32;
pub const OP_JMPEQ: u32 = 33;
pub const OP_JMPLT: u32 = 34;
pub const OP_JMPLE: u32 = 35;
pub const OP_JMPGT: u32 = 36;
pub const OP_JMPGE: u32 = 37;
pub const OP_JMPT: u32 = 38;
pub const OP_JMPF: u32 = 39;
pub const OP_JMPONT: u32 = 40;
pub const OP_JMPONF: u32 = 41;
pub const OP_JMP: u32 = 42;
pub const OP_PUSHNILJMP: u32 = 43;
pub const OP_FORPREP: u32 = 44;
pub const OP_FORLOOP: u32 = 45;
pub const OP_LFORPREP: u32 = 46;
pub const OP_LFORLOOP: u32 = 47;
pub const OP_CLOSURE: u32 = 48;

/// How many opcodes Lua 4.0 defines (`NUM_OPCODES` in the pinned `lopcodes.h`).
pub const NUM_OPCODES: usize = 49;

/// The reference's opcode names, indexed by opcode number. Kept beside the constants so a
/// coverage report names an opcode the way the reference does.
pub const OPCODE_NAMES: [&str; NUM_OPCODES] = [
    "OP_END",
    "OP_RETURN",
    "OP_CALL",
    "OP_TAILCALL",
    "OP_PUSHNIL",
    "OP_POP",
    "OP_PUSHINT",
    "OP_PUSHSTRING",
    "OP_PUSHNUM",
    "OP_PUSHNEGNUM",
    "OP_PUSHUPVALUE",
    "OP_GETLOCAL",
    "OP_GETGLOBAL",
    "OP_GETTABLE",
    "OP_GETDOTTED",
    "OP_GETINDEXED",
    "OP_PUSHSELF",
    "OP_CREATETABLE",
    "OP_SETLOCAL",
    "OP_SETGLOBAL",
    "OP_SETTABLE",
    "OP_SETLIST",
    "OP_SETMAP",
    "OP_ADD",
    "OP_ADDI",
    "OP_SUB",
    "OP_MULT",
    "OP_DIV",
    "OP_POW",
    "OP_CONCAT",
    "OP_MINUS",
    "OP_NOT",
    "OP_JMPNE",
    "OP_JMPEQ",
    "OP_JMPLT",
    "OP_JMPLE",
    "OP_JMPGT",
    "OP_JMPGE",
    "OP_JMPT",
    "OP_JMPF",
    "OP_JMPONT",
    "OP_JMPONF",
    "OP_JMP",
    "OP_PUSHNILJMP",
    "OP_FORPREP",
    "OP_FORLOOP",
    "OP_LFORPREP",
    "OP_LFORLOOP",
    "OP_CLOSURE",
];

/// The reference's marker for "all results" in a call's B argument (`MULT_RET`).
pub const MULT_RET: u32 = 255;
/// How many list items the compiler groups into one `SETLIST`: the reference's
/// `LFIELDS_PER_FLUSH`, which `llimits.h` caps at `MAXSTACK/4` = 250/4 = 62 (not 64) - the
/// shipped chunks flush every 62 items.
const FIELDS_PER_FLUSH: i64 = 62;
/// A signed instruction argument is stored in excess `MAXARG_S` (26-bit U halved).
const MAXARG_S: i64 = (1 << 25) - 1;
/// Headroom above the declared maximum stack, so a legitimate multi-result call cannot be
/// mistaken for a malformed chunk while a crafted one still cannot grow without bound.
const STACK_SLACK: usize = 4096;

fn opcode(w: u32) -> u32 {
    w & 0x3f
}
fn arg_u(w: u32) -> usize {
    (w >> 6) as usize
}
fn arg_s(w: u32) -> i64 {
    (w >> 6) as i64 - MAXARG_S
}
fn arg_a(w: u32) -> usize {
    (w >> 15) as usize
}
fn arg_b(w: u32) -> u32 {
    (w >> 6) & 0x1ff
}

/// A function compiled to bytecode: its proto and the upvalues the creating frame supplied.
pub struct BcClosure {
    pub proto: Rc<BcProto>,
    pub ups: Vec<Value>,
}

impl std::fmt::Debug for BcClosure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<lua bytecode function {}>", self.proto.line_defined)
    }
}

impl LuaFn for BcClosure {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        // The same depth guard the tree-walker uses: every Lua frame costs native frames.
        st.enter()?;
        let out = run(st, self, args);
        st.leave();
        out
    }
}

impl BcClosure {
    /// Enter this closure's frame. A dump carries the chunk's name and the function's definition
    /// line, not its name: push is two shared-pointer clones and three numbers (scripts-r70
    /// review: a call that succeeds must not build text).
    fn push_own_frame(&self, st: &mut State) {
        st.push_frame(
            Rc::clone(&self.proto.source_name),
            None,
            u32::try_from(self.proto.line_defined.max(0)).unwrap_or(0),
        );
    }
}

/// Run one bytecode frame. `args` are the caller's arguments, in order.
pub fn run(st: &mut State, cl: &BcClosure, args: &[Value]) -> R<Vec<Value>> {
    if cl.proto.is_vararg {
        // The `arg` table `Frame::new` is about to pack: one cell per extra argument, plus `n`.
        // Charged first, so a hostile argument count is refused, not packed.
        let nparams = cl.proto.num_params.max(0) as usize;
        let extra = (args.len().saturating_sub(nparams) as u64).saturating_add(1);
        st.charge_alloc(TABLE_CELL_BYTES.saturating_mul(extra))?;
    }
    cl.push_own_frame(st);
    let mut frame = match Frame::new(cl, args) {
        Ok(frame) => frame,
        Err(e) => {
            st.pop_frame();
            return Err(e);
        }
    };
    let mut out = frame.exec(st, &cl.proto);
    if let Err(e) = &mut out {
        // The line of the instruction that failed, resolved from the dump's `lineinfo` here and
        // not on every instruction (scripts-r70 review): the position is the frame's own.
        if let Some(line) = cl.proto.line_info.get(frame.pc.saturating_sub(1)) {
            st.set_line(u32::try_from(*line).unwrap_or(0));
        }
        st.take_trace(e);
    }
    st.pop_frame();
    out
}

/// What an instruction did to the current frame.
enum Step {
    Continue,
    Return(Vec<Value>),
}

struct Frame {
    stack: Vec<Value>,
    ups: Vec<Value>,
    pc: usize,
    /// The most this frame's stack may hold before the chunk is treated as malformed.
    max_len: usize,
}

impl Frame {
    fn new(cl: &BcClosure, args: &[Value]) -> R<Frame> {
        let proto = &cl.proto;
        let nparams = proto.num_params.max(0) as usize;
        let mut stack: Vec<Value> = Vec::with_capacity(proto.max_stack.max(0) as usize + 8);
        for i in 0..nparams {
            stack.push(match args.get(i) {
                Some(v) => clone_of(v),
                None => Value::Nil,
            });
        }
        // A vararg function packs its extra arguments into a table that sits where the
        // `arg` local lives; a fixed-arity function simply drops them.
        if proto.is_vararg {
            let packed = Table::shared();
            let extra = args.get(nparams..).unwrap_or(&[]);
            for (i, v) in extra.iter().enumerate() {
                let _ = packed
                    .borrow_mut()
                    .raw_set(Value::Number((i + 1) as f64), clone_of(v));
            }
            let _ = packed
                .borrow_mut()
                .raw_set(Value::str("n"), Value::Number(extra.len() as f64));
            stack.push(Value::Table(packed));
        }
        let max_len = proto.max_stack.max(0) as usize + STACK_SLACK;
        Ok(Frame {
            stack,
            ups: cl.ups.clone(),
            pc: 0,
            max_len,
        })
    }

    fn push(&mut self, v: Value) -> R<()> {
        if self.stack.len() >= self.max_len {
            return Err(LuaError::runtime("stack overflow"));
        }
        self.stack.push(v);
        Ok(())
    }

    fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or(Value::Nil)
    }

    fn len(&self) -> usize {
        self.stack.len()
    }

    /// Slot `i` of the stack, `nil` when the chunk asked for a slot it never filled.
    fn at(&self, i: usize) -> Value {
        self.stack.get(i).map_or(Value::Nil, clone_of)
    }

    fn set_at(&mut self, i: usize, v: Value) {
        while self.stack.len() <= i {
            self.stack.push(Value::Nil);
        }
        if let Some(slot) = self.stack.get_mut(i) {
            *slot = v;
        }
    }

    fn truncate(&mut self, n: usize) {
        if self.stack.len() > n {
            self.stack.truncate(n);
        }
    }

    fn jump(&mut self, delta: i64, code_len: usize) -> R<()> {
        let target = self.pc as i64 + delta;
        if target < 0 || target as usize > code_len {
            return Err(LuaError::runtime("bad jump in bytecode"));
        }
        self.pc = target as usize;
        Ok(())
    }

    fn exec(&mut self, st: &mut State, proto: &BcProto) -> R<Vec<Value>> {
        loop {
            let word = match proto.code.get(self.pc) {
                Some(w) => *w,
                None => return Ok(Vec::new()),
            };
            // Bound the run before doing anything with the instruction: a chunk that loops
            // forever, or one crafted to, is refused with a named error rather than hanging.
            // The budget spans every frame of the run (it lives on the state), so a
            // mutual-recursion bomb is bounded too.
            if st.steps >= st.step_budget {
                return Err(LuaError::new(
                    LuaErrorKind::Limit,
                    format!("step budget of {} instructions exhausted", st.step_budget),
                ));
            }
            st.steps = st.steps.saturating_add(1);
            if st.count_ops {
                let op = (word & 0x3f) as usize;
                if let Some(c) = st.op_counts.get_mut(op) {
                    *c = c.saturating_add(1);
                }
            }
            self.pc += 1;
            let code_len = proto.code.len();
            match self.step(st, proto, word, code_len)? {
                Step::Continue => {}
                Step::Return(values) => return Ok(values),
            }
        }
    }

    fn step(&mut self, st: &mut State, proto: &BcProto, word: u32, code_len: usize) -> R<Step> {
        match opcode(word) {
            OP_END => Ok(Step::Return(Vec::new())),
            OP_RETURN => {
                let from = arg_u(word);
                let values = self
                    .stack
                    .get(from.min(self.len())..)
                    .unwrap_or(&[])
                    .to_vec();
                Ok(Step::Return(values))
            }
            OP_CALL | OP_TAILCALL => {
                let a = arg_a(word);
                let b = arg_b(word);
                let func = self.at(a);
                // The callee reads its arguments from this frame's stack, which nothing touches
                // until it returns (perf-r68: a copy of them was one allocation a call).
                let argv = self.stack.get(a + 1..).unwrap_or(&[]);
                let results = match &func {
                    Value::Function(fun) => fun.call(st, argv)?,
                    other => return call_value(st, other, Vec::new()).map(|_| Step::Continue),
                };
                self.truncate(a);
                if opcode(word) == OP_TAILCALL {
                    for v in results {
                        self.stack.push(v);
                    }
                    let from = b as usize;
                    let values = self
                        .stack
                        .get(from.min(self.len())..)
                        .unwrap_or(&[])
                        .to_vec();
                    return Ok(Step::Return(values));
                }
                if b == MULT_RET {
                    for v in results {
                        self.stack.push(v);
                    }
                } else {
                    for i in 0..b as usize {
                        let v = match results.get(i) {
                            Some(v) => clone_of(v),
                            None => Value::Nil,
                        };
                        self.stack.push(v);
                    }
                }
                Ok(Step::Continue)
            }
            OP_PUSHNIL => {
                let n = arg_u(word);
                for _ in 0..n {
                    self.push(Value::Nil)?;
                }
                Ok(Step::Continue)
            }
            OP_POP => {
                let n = arg_u(word);
                self.truncate(self.len().saturating_sub(n));
                Ok(Step::Continue)
            }
            OP_PUSHINT => {
                self.push(Value::Number(arg_s(word) as f64))?;
                Ok(Step::Continue)
            }
            OP_PUSHSTRING => {
                let k = arg_u(word);
                self.push(const_string(proto, k))?;
                Ok(Step::Continue)
            }
            OP_PUSHNUM | OP_PUSHNEGNUM => {
                let n = arg_u(word);
                let value = proto.knum.get(n).copied().unwrap_or(0.0);
                let value = if opcode(word) == OP_PUSHNEGNUM {
                    -value
                } else {
                    value
                };
                self.push(Value::Number(value))?;
                Ok(Step::Continue)
            }
            OP_PUSHUPVALUE => {
                let u = arg_u(word);
                let v = self.ups.get(u).map_or(Value::Nil, clone_of);
                self.push(v)?;
                Ok(Step::Continue)
            }
            OP_GETLOCAL => {
                let l = arg_u(word);
                let v = self.at(l);
                self.push(v)?;
                Ok(Step::Continue)
            }
            OP_GETGLOBAL => {
                let k = arg_u(word);
                let v = st.get_global_value(&global_key(proto, k));
                self.push(v)?;
                Ok(Step::Continue)
            }
            OP_GETTABLE => {
                let key = self.pop();
                let t = self.pop();
                let v = index_get(st, &t, key, None)?;
                self.push(v)?;
                Ok(Step::Continue)
            }
            OP_GETDOTTED => {
                let k = arg_u(word);
                let t = self.pop();
                let key = const_string(proto, k);
                let v = index_get(st, &t, key, None)?;
                self.push(v)?;
                Ok(Step::Continue)
            }
            OP_GETINDEXED => {
                let l = arg_u(word);
                let t = self.pop();
                let key = self.at(l);
                let v = index_get(st, &t, key, None)?;
                self.push(v)?;
                Ok(Step::Continue)
            }
            OP_PUSHSELF => {
                let k = arg_u(word);
                let t = self.pop();
                let key = const_string(proto, k);
                let v = index_get(st, &t, key, None)?;
                self.push(v)?;
                self.push(t)?;
                Ok(Step::Continue)
            }
            OP_CREATETABLE => {
                self.push(Value::Table(Table::shared()))?;
                Ok(Step::Continue)
            }
            OP_SETLOCAL => {
                let l = arg_u(word);
                let v = self.pop();
                self.set_at(l, v);
                Ok(Step::Continue)
            }
            OP_SETGLOBAL => {
                let k = arg_u(word);
                let v = self.pop();
                st.set_global_value(global_key(proto, k), v);
                Ok(Step::Continue)
            }
            OP_SETTABLE => {
                let a = arg_a(word);
                let b = arg_b(word);
                let t = self.at(self.len().saturating_sub(a));
                let key = self.at(self.len().saturating_sub(a).saturating_add(1));
                let value = self.at(self.len().saturating_sub(1));
                index_set(st, &t, key, value, None)?;
                self.truncate(self.len().saturating_sub(b as usize));
                Ok(Step::Continue)
            }
            OP_SETLIST => {
                let a = arg_a(word);
                let b = arg_b(word) as usize;
                let aux = a as i64 * FIELDS_PER_FLUSH;
                if b == 0 {
                    return Ok(Step::Continue);
                }
                let table_index = self.len().saturating_sub(b + 1);
                let Some(Value::Table(table)) = self.stack.get(table_index).cloned() else {
                    return Err(LuaError::runtime("attempt to index a non-table value"));
                };
                let values = self.stack.get(table_index + 1..).unwrap_or(&[]).to_vec();
                // The `{...}` constructor's cells. A flush writes into a table the
                // constructor just made, so every one of them is a new cell.
                st.charge_alloc(TABLE_CELL_BYTES.saturating_mul(values.len() as u64))?;
                for (i, v) in values.into_iter().enumerate() {
                    // The compiler emits the fields in order; index `i+1` of this flush.
                    let _ = table
                        .borrow_mut()
                        .raw_set(Value::Number((i as i64 + 1 + aux) as f64), v);
                }
                self.truncate(table_index + 1);
                Ok(Step::Continue)
            }
            OP_SETMAP => {
                let n = arg_u(word);
                if n == 0 {
                    return Ok(Step::Continue);
                }
                let base = self.len().saturating_sub(2 * n);
                let Some(Value::Table(table)) = self.stack.get(base.saturating_sub(1)).cloned()
                else {
                    return Err(LuaError::runtime("attempt to index a non-table value"));
                };
                // The `{k=v, ...}` part of the constructor: `n` cells, charged before the write.
                st.charge_alloc(TABLE_CELL_BYTES.saturating_mul(n as u64))?;
                for _ in 0..n {
                    let value = self.pop();
                    let key = self.pop();
                    let _ = table.borrow_mut().raw_set(key, value);
                }
                Ok(Step::Continue)
            }
            OP_ADD | OP_SUB | OP_MULT | OP_DIV | OP_POW => {
                let r = self.pop();
                let l = self.pop();
                let op = match opcode(word) {
                    OP_ADD => BinOp::Add,
                    OP_SUB => BinOp::Sub,
                    OP_MULT => BinOp::Mul,
                    OP_DIV => BinOp::Div,
                    _ => BinOp::Pow,
                };
                let v = binary(st, op, l, r)?;
                self.push(v)?;
                Ok(Step::Continue)
            }
            OP_ADDI => {
                let l = self.pop();
                let v = binary(st, BinOp::Add, l, Value::Number(arg_s(word) as f64))?;
                self.push(v)?;
                Ok(Step::Continue)
            }
            OP_CONCAT => {
                let n = arg_u(word);
                if n == 0 {
                    return Ok(Step::Continue);
                }
                let from = self.len().saturating_sub(n);
                let values = self.stack.get(from..).unwrap_or(&[]).to_vec();
                self.truncate(from);
                let mut acc = match values.first() {
                    Some(v) => clone_of(v),
                    None => Value::Nil,
                };
                for v in values.into_iter().skip(1) {
                    acc = binary(st, BinOp::Concat, acc, v)?;
                }
                self.push(acc)?;
                Ok(Step::Continue)
            }
            OP_MINUS => {
                let v = self.pop();
                let r = unary(st, UnOp::Neg, v)?;
                self.push(r)?;
                Ok(Step::Continue)
            }
            OP_NOT => {
                let v = self.pop();
                let r = unary(st, UnOp::Not, v)?;
                self.push(r)?;
                Ok(Step::Continue)
            }
            OP_JMPNE | OP_JMPEQ => {
                let r = self.pop();
                let l = self.pop();
                let equal = values_equal(&l, &r);
                let jump = if opcode(word) == OP_JMPNE {
                    !equal
                } else {
                    equal
                };
                if jump {
                    self.jump(arg_s(word), code_len)?;
                }
                Ok(Step::Continue)
            }
            OP_JMPLT | OP_JMPLE | OP_JMPGT | OP_JMPGE => {
                let r = self.pop();
                let l = self.pop();
                let op = opcode(word);
                // `a <= b` is `!(b < a)`, `a > b` is `(b < a)`, `a >= b` is `!(a < b)`.
                let truth = match op {
                    OP_JMPLT => less_than(st, &l, &r)?,
                    OP_JMPLE => !less_than(st, &r, &l)?,
                    OP_JMPGT => less_than(st, &r, &l)?,
                    _ => !less_than(st, &l, &r)?,
                };
                if truth {
                    self.jump(arg_s(word), code_len)?;
                }
                Ok(Step::Continue)
            }
            OP_JMPT | OP_JMPF => {
                let v = self.pop();
                let jump = match opcode(word) {
                    OP_JMPT => truthy(&v),
                    _ => !truthy(&v),
                };
                if jump {
                    self.jump(arg_s(word), code_len)?;
                }
                Ok(Step::Continue)
            }
            OP_JMPONT | OP_JMPONF => {
                let v = self.at(self.len().saturating_sub(1));
                let truth = truthy(&v);
                let jump = match opcode(word) {
                    OP_JMPONT => truth,
                    _ => !truth,
                };
                if jump {
                    self.jump(arg_s(word), code_len)?;
                } else {
                    self.pop();
                }
                Ok(Step::Continue)
            }
            OP_JMP => {
                self.jump(arg_s(word), code_len)?;
                Ok(Step::Continue)
            }
            OP_PUSHNILJMP => {
                self.push(Value::Nil)?;
                self.pc += 1;
                Ok(Step::Continue)
            }
            OP_FORPREP => {
                // The control triple sits on top: index, limit, step.
                let step = self.numeric_slot(self.len().saturating_sub(1), "`for' step")?;
                let limit = self.numeric_slot(self.len().saturating_sub(2), "`for' limit")?;
                let index =
                    self.numeric_slot(self.len().saturating_sub(3), "`for' initial value")?;
                let empty = if step > 0.0 {
                    index > limit
                } else {
                    index < limit
                };
                // The reference does not reject a zero step here; the loop then walks
                // forever or not at all exactly as it would in the original.
                if empty {
                    self.truncate(self.len().saturating_sub(3));
                    self.jump(arg_s(word), code_len)?;
                }
                Ok(Step::Continue)
            }
            OP_FORLOOP => {
                let step = self.at(self.len().saturating_sub(1));
                let limit = self.at(self.len().saturating_sub(2));
                let index = self.at(self.len().saturating_sub(3));
                let (Some(step), Some(limit)) = (number_of(&step), number_of(&limit)) else {
                    return Err(LuaError::runtime("invalid `for' step"));
                };
                let Some(index) = number_of(&index) else {
                    return Err(LuaError::runtime("`for' index must be a number"));
                };
                let next = index + step;
                self.set_at(self.len().saturating_sub(3), Value::Number(next));
                let done = if step > 0.0 {
                    next > limit
                } else {
                    next < limit
                };
                if done {
                    self.truncate(self.len().saturating_sub(3));
                } else {
                    self.jump(arg_s(word), code_len)?;
                }
                Ok(Step::Continue)
            }
            OP_LFORPREP => {
                let v = self.at(self.len().saturating_sub(1));
                let Value::Table(table) = v else {
                    return Err(LuaError::runtime("`for' table must be a table"));
                };
                let first = table.borrow().raw_next(None);
                match first.flatten() {
                    Some((k, val)) => {
                        self.push(k)?;
                        self.push(val)?;
                    }
                    None => {
                        self.pop();
                        self.jump(arg_s(word), code_len)?;
                    }
                }
                Ok(Step::Continue)
            }
            OP_LFORLOOP => {
                let at = self.len().saturating_sub(3);
                let v = self.at(at);
                let Value::Table(table) = v else {
                    return Err(LuaError::runtime("`for' table must be a table"));
                };
                let key = self.at(at + 1);
                let next = match table.borrow().raw_next(Some(&key)) {
                    Some(Some((k, val))) => Some((k, val)),
                    _ => None,
                };
                match next {
                    Some((k, val)) => {
                        self.set_at(at + 1, k);
                        self.set_at(at + 2, val);
                        self.jump(arg_s(word), code_len)?;
                    }
                    None => {
                        self.truncate(at);
                    }
                }
                Ok(Step::Continue)
            }
            OP_CLOSURE => {
                let a = arg_a(word);
                let b = arg_b(word) as usize;
                let Some(sub) = proto.kproto.get(a).cloned() else {
                    return Err(LuaError::runtime("bad closure in bytecode"));
                };
                // The B values on top are the upvalues, in order.
                let from = self.len().saturating_sub(b);
                let ups = self.stack.get(from..).unwrap_or(&[]).to_vec();
                self.truncate(from);
                let closure = Value::Function(Rc::new(BcClosure {
                    proto: Rc::new(sub),
                    ups,
                }));
                self.push(closure)?;
                Ok(Step::Continue)
            }
            other => Err(LuaError::runtime(format!(
                "invalid opcode {other} in bytecode"
            ))),
        }
    }

    /// Coerce a stack slot to a number as the reference's `tonumber` does, storing the
    /// converted value back so the loop control variables become real numbers.
    fn numeric_slot(&mut self, at: usize, what: &str) -> R<f64> {
        let v = self.at(at);
        match number_of(&v) {
            Some(n) => {
                self.set_at(at, Value::Number(n));
                Ok(n)
            }
            None => Err(LuaError::runtime(format!("{what} must be a number"))),
        }
    }
}

/// The number a value denotes, coercing a string exactly as `tonumber` does.
fn number_of(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        Value::Str(s) => string_to_number(s),
        _ => None,
    }
}

/// A comparison as the reference implements it: numbers, then strings, then the `lt`
/// event. The `lt` result is truthy when it is not nil.
fn less_than(st: &mut State, l: &Value, r: &Value) -> R<bool> {
    let v = binary(st, BinOp::Lt, clone_of(l), clone_of(r))?;
    Ok(truthy(&v))
}

/// The string constant at index `k`, as a value (`nil` for a malformed index).
fn const_string(proto: &BcProto, k: usize) -> Value {
    // The load made each constant's string once (perf-r68): a clone shares it. A proto built
    // without them (a host's or a test's) makes the string here, as every push once did.
    if let Some(v) = proto.kvalues.get(k) {
        return clone_of(v);
    }
    match proto.kstr.get(k).and_then(|s| s.clone()) {
        Some(bytes) => Value::Str(Rc::new(bytes)),
        None => Value::Nil,
    }
}

/// A global's key from the constant table, for the global get/set paths.
fn global_key(proto: &BcProto, k: usize) -> Value {
    // The key the name made (lossy UTF-8, the empty name for an absent slot), made at the load;
    // made here for a proto built without them.
    if let Some(v) = proto.kglobals.get(k) {
        return clone_of(v);
    }
    match proto.kstr.get(k).and_then(|s| s.as_deref()) {
        Some(bytes) => Value::str(&String::from_utf8_lossy(bytes)),
        None => Value::str(""),
    }
}

/// A string value from bytes, for hosts building chunks programmatically.
pub fn byte_string(bytes: &[u8]) -> Value {
    Value::Str(Rc::new(bytes.to_vec()))
}

/// The name the reference would use for a chunk with no source name.
pub fn unnamed_source() -> LuaString {
    lstr("=(none)")
}
