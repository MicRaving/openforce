// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 5.0 bytecode executor: the register machine of `lvm.c`, over the same value
//! model, tables, budgets, error frames and standard library as the 5.0 source front end.
//!
//! A precompiled chunk and a parsed source chunk are interchangeable values here: both are
//! `Value::Function`, both look globals up through the 5.0 overlay and the state's globals,
//! and both call each other through [`crate::interp55::call`]. That is what lets a dumped
//! DLC campaign script `dofile` a source file from the base install, and a source script
//! call a function a dumped chunk defined.
//!
//! Registers are a flat window of `max_stack` values per frame (5.0's `MAXSTACK` is 250, so
//! an instruction's `A` field addresses it directly and a `B`/`C` field below 250 is a
//! register while 250 and above addresses the constant table - the reference's `RK(x)`).
//! Locals that a nested function captures are promoted to shared cells, which is how 5.0's
//! open upvalues behave: every read and write of that register from then on goes through the
//! cell, and the closure keeps it alive after the frame returns.
//!
//! The machine is a direct executor rather than a decompiler to the 5.5 syntax tree: the
//! tree has no registers, no `JMP`/`TEST` pairs to rebuild, and no notion of open upvalues,
//! so decompiling would mean inventing control flow and local lifetimes that the chunk
//! already states - more code and a second source of wrong answers for a 35-instruction
//! machine. This mirrors the 4.0 arm (`bcexec.rs`).
//!
//! Not provided: proper tail calls (`OP_TAILCALL` returns the callee's results from this
//! frame, so a tail-recursive chain costs one frame per call until the depth guard stops
//! it), coroutines and hooks, and the debug API.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::ast55::{BinOp, UnOp};
use crate::bc50::Proto50;
use crate::error::{LuaError, R};
use crate::interp::charge_step;
use crate::interp55::{binary_in, call, index, set_index, unary};
use crate::lex::Dialect;
use crate::value::{clone_of, truthy, LuaFn, Table, Value, TABLE_CELL_BYTES};
use crate::vm::State;

type Cell = Rc<RefCell<Value>>;

// --------------------------------------------------------------------------- instruction set

/// The 35 opcodes of Lua 5.0 (`lopcodes.h`), in their numbered order.
pub const OP_MOVE: u32 = 0;
pub const OP_LOADK: u32 = 1;
pub const OP_LOADBOOL: u32 = 2;
pub const OP_LOADNIL: u32 = 3;
pub const OP_GETUPVAL: u32 = 4;
pub const OP_GETGLOBAL: u32 = 5;
pub const OP_GETTABLE: u32 = 6;
pub const OP_SETGLOBAL: u32 = 7;
pub const OP_SETUPVAL: u32 = 8;
pub const OP_SETTABLE: u32 = 9;
pub const OP_NEWTABLE: u32 = 10;
pub const OP_SELF: u32 = 11;
pub const OP_ADD: u32 = 12;
pub const OP_SUB: u32 = 13;
pub const OP_MUL: u32 = 14;
pub const OP_DIV: u32 = 15;
pub const OP_POW: u32 = 16;
pub const OP_UNM: u32 = 17;
pub const OP_NOT: u32 = 18;
pub const OP_CONCAT: u32 = 19;
pub const OP_JMP: u32 = 20;
pub const OP_EQ: u32 = 21;
pub const OP_LT: u32 = 22;
pub const OP_LE: u32 = 23;
pub const OP_TEST: u32 = 24;
pub const OP_CALL: u32 = 25;
pub const OP_TAILCALL: u32 = 26;
pub const OP_RETURN: u32 = 27;
pub const OP_FORLOOP: u32 = 28;
pub const OP_TFORLOOP: u32 = 29;
pub const OP_TFORPREP: u32 = 30;
pub const OP_SETLIST: u32 = 31;
pub const OP_SETLISTO: u32 = 32;
pub const OP_CLOSE: u32 = 33;
pub const OP_CLOSURE: u32 = 34;

/// How many opcodes Lua 5.0 defines (`NUM_OPCODES`).
pub const NUM_OPCODES: usize = 35;

/// The reference's opcode names, indexed by number, for coverage reports and errors.
pub const OPCODE_NAMES: [&str; NUM_OPCODES] = [
    "MOVE",
    "LOADK",
    "LOADBOOL",
    "LOADNIL",
    "GETUPVAL",
    "GETGLOBAL",
    "GETTABLE",
    "SETGLOBAL",
    "SETUPVAL",
    "SETTABLE",
    "NEWTABLE",
    "SELF",
    "ADD",
    "SUB",
    "MUL",
    "DIV",
    "POW",
    "UNM",
    "NOT",
    "CONCAT",
    "JMP",
    "EQ",
    "LT",
    "LE",
    "TEST",
    "CALL",
    "TAILCALL",
    "RETURN",
    "FORLOOP",
    "TFORLOOP",
    "TFORPREP",
    "SETLIST",
    "SETLISTO",
    "CLOSE",
    "CLOSURE",
];

/// 5.0's register limit: `B`/`C` fields below it are registers, from it on they index the
/// constant table (`MAXSTACK` in `llimits.h`, measured on the shipped chunks' `SETTABLE`
/// keys).
pub const MAXSTACK: usize = 250;
/// A signed `Bx` argument is stored in excess `MAXARG_sBx` (half of the 18-bit range).
const MAXARG_SBX: i64 = 131_071;
/// Headroom above the declared stack, so a chunk that writes a register it did not declare
/// cannot index past its window while a crafted one still cannot grow without bound.
const STACK_SLACK: usize = 1024;

pub fn opcode(w: u32) -> u32 {
    w & 0x3f
}
pub fn arg_a(w: u32) -> usize {
    ((w >> 24) & 0xff) as usize
}
pub fn arg_b(w: u32) -> usize {
    ((w >> 15) & 0x1ff) as usize
}
pub fn arg_c(w: u32) -> usize {
    ((w >> 6) & 0x1ff) as usize
}
pub fn arg_bx(w: u32) -> u32 {
    (w >> 6) & 0x3ffff
}
pub fn arg_sbx(w: u32) -> i64 {
    i64::from(arg_bx(w)) - MAXARG_SBX
}

/// A prototype's shape, checked at load: the machine indexes registers by the `A` field
/// (8 bits) and `RK` by the `B`/`C` fields against `MAXSTACK`, so a prototype that declares
/// more parameters than its stack, or a stack above the reference's limit, is refused.
pub fn valid_header_shape(p: &Proto50) -> bool {
    p.num_params <= p.max_stack && p.max_stack <= MAXSTACK && p.nups <= 255
}

/// A dump's main function as a callable value, with no upvalues and the 5.0 library overlay.
pub fn chunk_value(proto: Rc<Proto50>, ov: Rc<RefCell<Table>>) -> Value {
    Value::Function(Rc::new(Closure50 {
        proto,
        ups: Vec::new(),
        ov,
    }))
}

/// A function compiled to bytecode: its prototype and the upvalues its creator supplied.
pub struct Closure50 {
    proto: Rc<Proto50>,
    ups: Vec<Cell>,
    ov: Rc<RefCell<Table>>,
}

impl std::fmt::Debug for Closure50 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<lua 5.0 bytecode function {}>", self.proto.line_defined)
    }
}

impl LuaFn for Closure50 {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        st.enter()?;
        st.push_frame(
            Rc::clone(&self.proto.source_name),
            None,
            self.proto.line_defined,
        );
        let mut out = run(st, self, args);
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
        format!("<lua function @{}>", self.proto.line_defined)
    }
}

fn rt(msg: impl Into<String>) -> LuaError {
    LuaError::runtime(msg)
}

/// One frame of the register machine.
struct Frame {
    /// The register window: `max_stack` live registers plus a bounded slack.
    regs: Vec<Value>,
    /// Registers a nested function has captured: their storage is the cell, not `regs`.
    cells: BTreeMap<usize, Cell>,
    /// The frame's stack top, as 5.0 uses it for open calls, `RETURN B==0` and `SETLISTO`.
    top: usize,
    /// Index of the next instruction.
    pc: usize,
    ups: Vec<Cell>,
    max_stack: usize,
}

impl Frame {
    fn get(&self, i: usize) -> Value {
        match self.cells.get(&i) {
            Some(c) => clone_of(&c.borrow()),
            None => self.regs.get(i).map_or(Value::Nil, clone_of),
        }
    }

    fn set(&mut self, i: usize, v: Value) {
        match self.cells.get(&i) {
            Some(c) => *c.borrow_mut() = v,
            None => {
                if let Some(slot) = self.regs.get_mut(i) {
                    *slot = v;
                }
            }
        }
    }

    /// The cell for register `i`, created on first capture with the register's value.
    fn cell(&mut self, i: usize) -> Cell {
        if let Some(c) = self.cells.get(&i) {
            return Rc::clone(c);
        }
        let c: Cell = Rc::new(RefCell::new(self.get(i)));
        self.cells.insert(i, Rc::clone(&c));
        c
    }

    /// `CLOSE A`: the captured registers from `A` up keep their value in the cell and stop
    /// tracking the register (the register is dead after this point in compiled code).
    fn close_from(&mut self, from: usize) {
        let keys: Vec<usize> = self.cells.keys().copied().filter(|k| *k >= from).collect();
        for k in keys {
            if let Some(c) = self.cells.remove(&k) {
                if let Some(slot) = self.regs.get_mut(k) {
                    *slot = clone_of(&c.borrow());
                }
            }
        }
    }

    fn jump(&mut self, code_len: usize, delta: i64) -> R<()> {
        let target = self.pc as i64 + delta;
        if target < 0 || target as usize > code_len {
            return Err(rt("bad jump in bytecode"));
        }
        self.pc = target as usize;
        Ok(())
    }

    /// The `JMP` that follows a comparison or `TEST`, taken with 5.0's `dojump(pc, sBx+1)`:
    /// `pc` already points at that `JMP`.
    fn jump_over_test(&mut self, code: &[u32]) -> R<()> {
        let Some(w) = code.get(self.pc).copied() else {
            return Err(rt("bad jump in bytecode"));
        };
        if opcode(w) != OP_JMP {
            return Err(rt("bad jump in bytecode"));
        }
        let target = self.pc as i64 + 1 + arg_sbx(w);
        if target < 0 || target as usize > code.len() {
            return Err(rt("bad jump in bytecode"));
        }
        self.pc = target as usize;
        Ok(())
    }
}

/// The `RK(x)` operand: a register below `MAXSTACK`, a constant from there on.
fn rk(fr: &Frame, proto: &Proto50, x: usize) -> Value {
    if x < MAXSTACK {
        fr.get(x)
    } else {
        proto
            .constants
            .get(x - MAXSTACK)
            .map_or(Value::Nil, clone_of)
    }
}

/// `OP_GETGLOBAL`: the 5.0 overlay first, then the state's globals (raw, then `__index`).
fn get_global(st: &mut State, ov: &Rc<RefCell<Table>>, key: &Value) -> R<Value> {
    let from_overlay = ov.borrow().raw_get(key);
    if !from_overlay.is_nil() {
        return Ok(from_overlay);
    }
    let globals = Value::Table(st.globals());
    index(st, &globals, clone_of(key))
}

/// `OP_SETGLOBAL`: an assignment that the overlay carries stays visible to source chunks
/// that run later in the same state (a dumped script may replace `dofile`, as `tool_lua5`
/// does), so it is written to both, exactly as the source front end's assignment is.
fn set_global(st: &mut State, ov: &Rc<RefCell<Table>>, key: Value, v: Value) {
    if !ov.borrow().raw_get(&key).is_nil() {
        let _ = ov.borrow_mut().raw_set(clone_of(&key), clone_of(&v));
    }
    match &key {
        Value::Str(s) => st.set_global(&String::from_utf8_lossy(s), v),
        _ => st.set_global_value(key, v),
    }
}

/// Run one bytecode frame. `args` are the caller's arguments, in order.
fn run(st: &mut State, cl: &Closure50, args: &[Value]) -> R<Vec<Value>> {
    let proto = &cl.proto;
    let nparams = proto.num_params.min(MAXSTACK);
    let size = proto.max_stack.max(2) + STACK_SLACK;
    let mut regs = vec![Value::Nil; size];
    for i in 0..nparams.min(size) {
        if let Some(slot) = regs.get_mut(i) {
            *slot = args.get(i).map_or(Value::Nil, clone_of);
        }
    }
    if proto.is_vararg {
        let extra = args.get(nparams..).unwrap_or(&[]);
        st.charge_alloc(TABLE_CELL_BYTES.saturating_mul(extra.len() as u64 + 1))?;
        let packed = Table::shared();
        for (i, v) in extra.iter().enumerate() {
            let _ = packed
                .borrow_mut()
                .raw_set(Value::Number((i + 1) as f64), clone_of(v));
        }
        let _ = packed
            .borrow_mut()
            .raw_set(Value::str("n"), Value::Number(extra.len() as f64));
        // 5.0's `adjust_varargs` leaves the table in the register right after the fixed
        // parameters, where the compiler declared the implicit `arg` local.
        if let Some(slot) = regs.get_mut(nparams) {
            *slot = Value::Table(packed);
        }
    }
    let mut fr = Frame {
        regs,
        cells: BTreeMap::new(),
        top: proto.max_stack,
        pc: 0,
        ups: cl.ups.clone(),
        max_stack: proto.max_stack,
    };
    let code = &proto.code;
    loop {
        charge_step(st)?;
        let Some(word) = code.get(fr.pc).copied() else {
            return Ok(Vec::new());
        };
        if let Some(line) = proto.line_info.get(fr.pc) {
            st.set_line(*line);
        }
        fr.pc += 1;
        match opcode(word) {
            OP_MOVE => {
                let v = fr.get(arg_b(word));
                fr.set(arg_a(word), v);
            }
            OP_LOADK => {
                let v = proto
                    .constants
                    .get(arg_bx(word) as usize)
                    .map_or(Value::Nil, clone_of);
                fr.set(arg_a(word), v);
            }
            OP_LOADBOOL => {
                fr.set(arg_a(word), Value::Bool(arg_b(word) != 0));
                if arg_c(word) != 0 {
                    fr.pc += 1;
                }
            }
            OP_LOADNIL => {
                let (a, b) = (arg_a(word), arg_b(word));
                if b >= a {
                    for i in a..=b.min(fr.regs.len().saturating_sub(1)) {
                        fr.set(i, Value::Nil);
                    }
                } else {
                    fr.set(a, Value::Nil);
                }
            }
            OP_GETUPVAL => {
                let b = arg_b(word);
                let v = match fr.ups.get(b) {
                    Some(c) => clone_of(&c.borrow()),
                    None => Value::Nil,
                };
                fr.set(arg_a(word), v);
            }
            OP_GETGLOBAL => {
                let key = proto
                    .constants
                    .get(arg_bx(word) as usize)
                    .map_or(Value::Nil, clone_of);
                let v = get_global(st, &cl.ov, &key)?;
                fr.set(arg_a(word), v);
            }
            OP_GETTABLE => {
                let t = fr.get(arg_b(word));
                let k = rk(&fr, proto, arg_c(word));
                let v = index(st, &t, k)?;
                fr.set(arg_a(word), v);
            }
            OP_SETGLOBAL => {
                let key = proto
                    .constants
                    .get(arg_bx(word) as usize)
                    .map_or(Value::Nil, clone_of);
                let v = fr.get(arg_a(word));
                set_global(st, &cl.ov, key, v);
            }
            OP_SETUPVAL => {
                let b = arg_b(word);
                if let Some(c) = fr.ups.get(b) {
                    *c.borrow_mut() = fr.get(arg_a(word));
                }
            }
            OP_SETTABLE => {
                let t = fr.get(arg_a(word));
                let k = rk(&fr, proto, arg_b(word));
                let v = rk(&fr, proto, arg_c(word));
                set_index(st, &t, k, v)?;
            }
            OP_NEWTABLE => {
                // `B`/`C` are only size hints for the allocator (`luaH_new`).
                fr.set(arg_a(word), Value::Table(Table::shared()));
            }
            OP_SELF => {
                let (a, b) = (arg_a(word), arg_b(word));
                let obj = fr.get(b);
                fr.set(a + 1, clone_of(&obj));
                let k = rk(&fr, proto, arg_c(word));
                let v = index(st, &obj, k)?;
                fr.set(a, v);
            }
            OP_ADD | OP_SUB | OP_MUL | OP_DIV | OP_POW => {
                let op = match opcode(word) {
                    OP_ADD => BinOp::Add,
                    OP_SUB => BinOp::Sub,
                    OP_MUL => BinOp::Mul,
                    OP_DIV => BinOp::Div,
                    _ => BinOp::Pow,
                };
                let l = rk(&fr, proto, arg_b(word));
                let r = rk(&fr, proto, arg_c(word));
                let v = binary_in(st, op, l, r, Dialect::Lua50)?;
                fr.set(arg_a(word), v);
            }
            OP_UNM => {
                let v = unary(st, UnOp::Neg, fr.get(arg_b(word)))?;
                fr.set(arg_a(word), v);
            }
            OP_NOT => {
                let v = unary(st, UnOp::Not, fr.get(arg_b(word)))?;
                fr.set(arg_a(word), v);
            }
            OP_CONCAT => {
                // 5.0 concatenates from the top of the range down, so the fold runs
                // right-to-left; a string result is identical either way, a `__concat`
                // chain is not.
                let (b, c) = (arg_b(word), arg_c(word));
                let mut acc = fr.get(c);
                for i in (b..c).rev() {
                    acc = binary_in(st, BinOp::Concat, fr.get(i), acc, Dialect::Lua50)?;
                }
                fr.set(arg_a(word), acc);
            }
            OP_JMP => {
                let d = arg_sbx(word);
                fr.jump(code.len(), d)?;
            }
            OP_EQ | OP_LT | OP_LE => {
                let op = match opcode(word) {
                    OP_EQ => BinOp::Eq,
                    OP_LT => BinOp::Lt,
                    _ => BinOp::Le,
                };
                let l = rk(&fr, proto, arg_b(word));
                let r = rk(&fr, proto, arg_c(word));
                let result = truthy(&binary_in(st, op, l, r, Dialect::Lua50)?);
                if result == (arg_a(word) != 0) {
                    fr.jump_over_test(code)?;
                } else {
                    fr.pc += 1;
                }
            }
            OP_TEST => {
                let b = arg_b(word);
                let truth = truthy(&fr.get(b));
                if truth == (arg_c(word) != 0) {
                    let v = fr.get(b);
                    fr.set(arg_a(word), v);
                    fr.jump_over_test(code)?;
                } else {
                    fr.pc += 1;
                }
            }
            OP_CALL | OP_TAILCALL => {
                let (a, b, c) = (arg_a(word), arg_b(word), arg_c(word));
                if b != 0 {
                    fr.top = a + b;
                }
                let f = fr.get(a);
                let argv: Vec<Value> = (a + 1..fr.top).map(|i| fr.get(i)).collect();
                let results = call(st, &f, argv)?;
                if opcode(word) == OP_TAILCALL {
                    // Ours: results become this frame's, without reusing the frame.
                    return Ok(results);
                }
                let wanted = c as i64 - 1;
                if wanted < 0 {
                    for (i, v) in results.iter().enumerate() {
                        fr.set(a + i, clone_of(v));
                    }
                    fr.top = a + results.len();
                } else {
                    for i in 0..wanted as usize {
                        let v = results.get(i).map_or(Value::Nil, clone_of);
                        fr.set(a + i, v);
                    }
                    fr.top = fr.max_stack;
                }
            }
            OP_RETURN => {
                let a = arg_a(word);
                let b = arg_b(word);
                if b != 0 {
                    fr.top = a + b - 1;
                }
                let end = fr.top.min(fr.regs.len());
                let out: Vec<Value> = (a..end).map(|i| fr.get(i)).collect();
                return Ok(out);
            }
            OP_FORLOOP => {
                let a = arg_a(word);
                let Some(step) = fr.get(a + 2).as_number() else {
                    return Err(rt("`for' step must be a number"));
                };
                let Some(limit) = fr.get(a + 1).as_number() else {
                    return Err(rt("`for' limit must be a number"));
                };
                let Some(idx) = fr.get(a).as_number() else {
                    return Err(rt("`for' initial value must be a number"));
                };
                let idx = idx + step;
                if if step > 0.0 {
                    idx <= limit
                } else {
                    idx >= limit
                } {
                    let d = arg_sbx(word);
                    fr.jump(code.len(), d)?;
                    fr.set(a, Value::Number(idx));
                }
            }
            OP_TFORLOOP => {
                let a = arg_a(word);
                let c = arg_c(word);
                let nvar = c + 1;
                let f = fr.get(a);
                let state = fr.get(a + 1);
                let ctl = fr.get(a + 2);
                let results = call(st, &f, vec![state, ctl])?;
                for i in 0..nvar {
                    let v = results.get(i).map_or(Value::Nil, clone_of);
                    fr.set(a + 2 + i, v);
                }
                if !fr.get(a + 2).is_nil() {
                    fr.jump_over_test(code)?;
                } else {
                    fr.pc += 1;
                }
            }
            OP_TFORPREP => {
                // 5.0 keeps one compatibility form: a generic `for` over a table iterates
                // it with `next` (the `for k,v in t do` idiom), anything else is the
                // iterator triple the expression list produced.
                let a = arg_a(word);
                if let Value::Table(t) = fr.get(a) {
                    fr.set(a + 1, Value::Table(t));
                    let next = get_global(st, &cl.ov, &Value::str("next"))?;
                    fr.set(a, next);
                }
                let d = arg_sbx(word);
                fr.jump(code.len(), d)?;
            }
            OP_SETLIST | OP_SETLISTO => {
                let a = arg_a(word);
                let bx = arg_bx(word) as usize;
                let base = bx - (bx & 31);
                let n = if opcode(word) == OP_SETLIST {
                    (bx & 31) + 1
                } else {
                    fr.top.saturating_sub(a + 1)
                };
                let table = match fr.get(a) {
                    Value::Table(t) => t,
                    _ => return Err(rt("attempt to index a non-table value")),
                };
                st.charge_alloc(TABLE_CELL_BYTES.saturating_mul(n as u64))?;
                for i in 1..=n {
                    let v = fr.get(a + i);
                    let _ = table
                        .borrow_mut()
                        .raw_set(Value::Number((base + i) as f64), v);
                }
                if opcode(word) == OP_SETLISTO {
                    fr.top = fr.max_stack;
                }
            }
            OP_CLOSE => {
                fr.close_from(arg_a(word));
            }
            OP_CLOSURE => {
                let a = arg_a(word);
                let bx = arg_bx(word) as usize;
                let Some(sub) = proto.protos.get(bx).cloned() else {
                    return Err(rt("bad code: closure of an undefined nested function"));
                };
                let mut ups = Vec::with_capacity(sub.nups);
                for j in 0..sub.nups {
                    let Some(w) = code.get(fr.pc + j).copied() else {
                        return Err(rt("bad code: closure captures past the code"));
                    };
                    let idx = arg_b(w);
                    if opcode(w) == OP_GETUPVAL {
                        match fr.ups.get(idx) {
                            Some(c) => ups.push(Rc::clone(c)),
                            None => return Err(rt("bad code: closure captures an upvalue")),
                        }
                    } else if opcode(w) == OP_MOVE {
                        ups.push(fr.cell(idx));
                    } else {
                        return Err(rt("bad code: closure capture is not GETUPVAL or MOVE"));
                    }
                }
                fr.pc += sub.nups;
                fr.set(
                    a,
                    Value::Function(Rc::new(Closure50 {
                        proto: sub,
                        ups,
                        ov: Rc::clone(&cl.ov),
                    })),
                );
            }
            other => {
                return Err(rt(format!(
                    "bad opcode {other} in bytecode at {}",
                    fr.pc.saturating_sub(1)
                )))
            }
        }
    }
}
