// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 4.0 source compiler: `ast::Chunk` (from `parse`) to a `BcProto` that `bcexec`
//! runs and that the decompiler reads (`docs/spec/LUA-55-PLAN.md` §9).
//!
//! This is our own compiler, not a copy of the reference `lcode.c`: it produces the same
//! instruction set the bytecode executor implements, and it follows the reference's stack
//! discipline (locals live in the low slots, expressions above them, block exits pop the
//! locals the block declared). It is used for the decompiler's round trip and for hosts that
//! want to compile a 4.0 source without a reference `luac`.

use std::rc::Rc;

use crate::ast::{self, BinOp, Block, Expr, Field, FunctionProto, Stat, UnOp, VarRef};
use crate::bcexec::*;
use crate::bytecode::{BcProto, LocVar};
use crate::error::{LuaError, LuaErrorKind, R};
use crate::value::Value;

const MAXARG_S: i64 = (1 << 25) - 1;

fn encode_u(op: u32, u: i64) -> u32 {
    let u = u.clamp(0, (1 << 26) - 1) as u32;
    (u << 6) | op
}
fn encode_s(op: u32, s: i64) -> u32 {
    let u = (s + MAXARG_S).clamp(0, (1 << 26) - 1) as u32;
    (u << 6) | op
}
fn encode_ab(op: u32, a: usize, b: u32) -> u32 {
    ((a as u32) << 15) | ((b & 0x1ff) << 6) | op
}

/// Compile a 4.0 source to bytecode.
pub fn compile(chunk_name: &str, src: &[u8]) -> R<BcProto> {
    let chunk = crate::parse::parse(chunk_name, src)?;
    compile_chunk(chunk_name, &chunk)
}

/// Compile a parsed 4.0 chunk to bytecode.
pub fn compile_chunk(chunk_name: &str, chunk: &ast::Chunk) -> R<BcProto> {
    compile_proto(chunk_name, &chunk.proto)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Value,
    Results(usize),
    Multi,
    Discard,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Normal,
    Break,
    Return,
}

struct Scope {
    pbase: usize,
    vbase: usize,
}

struct LoopCtx {
    base: usize,
    breaks: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dest {
    /// Continue at the next emitted instruction.
    Fall,
    /// Jump to a label that is bound later (a vector of jump instruction sites).
    Label(usize),
    /// Jump to an already known absolute instruction index.
    Addr(usize),
}

struct FnCompiler {
    code: Vec<u32>,
    lines: Vec<i32>,
    kstr: Vec<Option<Vec<u8>>>,
    knum: Vec<f64>,
    kproto: Vec<BcProto>,
    locs: Vec<LocVar>,
    max_stack: usize,
    active: usize,
    sp: usize,
    pnext: usize,
    pmap: Vec<usize>,
    scopes: Vec<Scope>,
    loops: Vec<LoopCtx>,
    labels: Vec<Vec<usize>>,
    /// Position of the most recent label that is a jump target;
    /// `previous_instruction` returns a dummy while `pc <= lasttarget`, disabling peepholes.
    lasttarget: usize,
}

impl FnCompiler {
    fn new(params: usize) -> FnCompiler {
        FnCompiler {
            code: Vec::new(),
            lines: Vec::new(),
            kstr: Vec::new(),
            knum: Vec::new(),
            kproto: Vec::new(),
            locs: Vec::new(),
            max_stack: params,
            active: params,
            sp: params,
            pnext: params,
            pmap: (0..params).collect(),
            scopes: Vec::new(),
            loops: Vec::new(),
            labels: Vec::new(),
            lasttarget: 0,
        }
    }

    fn pc(&self) -> usize {
        self.code.len()
    }
    fn emit(&mut self, w: u32) {
        self.code.push(w);
        self.max_stack = self.max_stack.max(self.sp);
    }
    fn jump(&mut self, op: u32) -> usize {
        let at = self.pc();
        self.emit(encode_s(op, 0));
        at
    }
    fn patch(&mut self, at: usize, target: usize) {
        if let Some(w) = self.code.get_mut(at) {
            let op = *w & 0x3f;
            let s = target as i64 - (at as i64 + 1);
            *w = encode_s(op, s);
        }
    }
    fn intern_str(&mut self, bytes: &[u8]) -> usize {
        if let Some(i) = self.kstr.iter().position(|s| s.as_deref() == Some(bytes)) {
            return i;
        }
        let i = self.kstr.len();
        self.kstr.push(Some(bytes.to_vec()));
        i
    }
    fn intern_num(&mut self, n: f64) -> usize {
        let bits = if n == 0.0 { 0 } else { n.to_bits() };
        if let Some(i) = self.knum.iter().position(|x| {
            let b = if *x == 0.0 { 0 } else { x.to_bits() };
            b == bits
        }) {
            return i;
        }
        let i = self.knum.len();
        self.knum.push(n);
        i
    }
    fn push_int(&mut self, n: i64) {
        self.emit(encode_s(OP_PUSHINT, n));
        self.sp += 1;
        self.max_stack = self.max_stack.max(self.sp);
    }
    fn push_num(&mut self, n: f64) {
        if n.is_finite() && n == n.trunc() {
            let i = n as i64;
            if (i as f64) == n && (-MAXARG_S..=MAXARG_S).contains(&i) {
                self.push_int(i);
                return;
            }
        }
        if n.is_sign_negative() && !n.is_nan() {
            let idx = self.intern_num(-n) as i64;
            self.emit(encode_u(OP_PUSHNEGNUM, idx));
        } else {
            let idx = self.intern_num(n) as i64;
            self.emit(encode_u(OP_PUSHNUM, idx));
        }
        self.sp += 1;
        self.max_stack = self.max_stack.max(self.sp);
    }
    fn push_str(&mut self, s: &[u8]) {
        let k = self.intern_str(s) as i64;
        self.emit(encode_u(OP_PUSHSTRING, k));
        self.sp += 1;
        self.max_stack = self.max_stack.max(self.sp);
    }
    fn push_nil(&mut self, n: usize) {
        if n == 0 || n > 4096 {
            return;
        }
        if self.pc() > self.lasttarget {
            if let Some(last) = self.code.last_mut() {
                if *last & 0x3f == OP_PUSHNIL {
                    let prev = (*last >> 6) as usize;
                    // Keep the PUSHNIL 0 marker emitted by repeat bodies distinguishable.
                    if prev > 0 && prev + n <= 4096 {
                        *last = encode_u(OP_PUSHNIL, (prev + n) as i64);
                        self.sp += n;
                        self.max_stack = self.max_stack.max(self.sp);
                        return;
                    }
                }
            }
        }
        self.emit(encode_u(OP_PUSHNIL, n as i64));
        self.sp += n;
        self.max_stack = self.max_stack.max(self.sp);
    }
    fn pop(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        // The reference folds a POP directly after SETTABLE into the SETTABLE's pop count,
        // unless a label was marked at the current position.
        if self.pc() <= self.lasttarget {
            self.emit(encode_u(OP_POP, n as i64));
            self.sp = self.sp.saturating_sub(n);
            return;
        }
        if let Some(last) = self.code.last_mut() {
            if *last & 0x3f == OP_SETTABLE {
                let a = (*last >> 15) as usize;
                let b = (*last >> 6) & 0x1ff;
                let nb = b.saturating_add(n as u32).min(0x1ff);
                *last = encode_ab(OP_SETTABLE, a, nb);
                self.sp = self.sp.saturating_sub(n);
                return;
            }
        }
        self.emit(encode_u(OP_POP, n as i64));
        self.sp = self.sp.saturating_sub(n);
    }
    fn get_local(&mut self, slot: usize) {
        self.emit(encode_u(OP_GETLOCAL, slot as i64));
        self.sp += 1;
        self.max_stack = self.max_stack.max(self.sp);
    }
    fn set_local(&mut self, slot: usize) {
        self.emit(encode_u(OP_SETLOCAL, slot as i64));
        self.sp = self.sp.saturating_sub(1);
    }
    fn get_global(&mut self, name: &[u8]) {
        let k = self.intern_str(name) as i64;
        self.emit(encode_u(OP_GETGLOBAL, k));
        self.sp += 1;
        self.max_stack = self.max_stack.max(self.sp);
    }
    fn set_global(&mut self, name: &[u8]) {
        let k = self.intern_str(name) as i64;
        self.emit(encode_u(OP_SETGLOBAL, k));
        self.sp = self.sp.saturating_sub(1);
    }
    fn vm_slot(&self, pslot: usize, line: usize) -> R<usize> {
        self.pmap.get(pslot).copied().ok_or_else(|| {
            LuaError::new(
                LuaErrorKind::Internal,
                format!("compiler: no slot mapping for line {line}"),
            )
        })
    }
    fn parser_local(&mut self, pslot: usize, vslot: usize) {
        if pslot >= self.pmap.len() {
            self.pmap.resize(pslot + 1, 0);
        }
        if let Some(m) = self.pmap.get_mut(pslot) {
            *m = vslot;
        }
    }
    fn push_scope(&mut self) {
        self.scopes.push(Scope {
            pbase: self.pnext,
            vbase: self.active,
        });
    }
    fn pop_scope(&mut self, emit_pop: bool) -> usize {
        let scope = self.scopes.pop();
        let (pbase, vbase) = scope.map_or((self.pnext, self.active), |s| (s.pbase, s.vbase));
        let n = self.active.saturating_sub(vbase);
        if emit_pop && n > 0 {
            self.pop(n);
        }
        self.active = vbase;
        self.sp = vbase;
        self.pnext = pbase;
        n
    }
}

/// Follow unconditional-JMP chains in jump targets (the reference patches jumps through
/// such chains; both forms are semantically identical).
fn thread_jumps(code: &mut [u32]) {
    let len = code.len();
    for i in 0..len {
        let op = code.get(i).copied().unwrap_or(0) & 0x3f;
        if !matches!(op, 32..=42 | 44..=47) || op == OP_PUSHNILJMP {
            continue;
        }
        let w = code.get(i).copied().unwrap_or(0);
        let u = w >> 6;
        let s = u as i64 - MAXARG_S;
        let mut target = (i as i64 + 1 + s).clamp(0, len as i64) as usize;
        for _ in 0..len {
            if target >= len {
                break;
            }
            let tw = code.get(target).copied().unwrap_or(0);
            if tw & 0x3f != OP_JMP {
                break;
            }
            let tu = tw >> 6;
            let ts = tu as i64 - MAXARG_S;
            let next = (target as i64 + 1 + ts).clamp(0, len as i64) as usize;
            if next == target {
                break;
            }
            target = next;
        }
        let ns = target as i64 - (i as i64 + 1);
        if let Some(slot) = code.get_mut(i) {
            *slot = encode_s(op, ns);
        }
    }
}

/// Compile one function body.
fn compile_proto(chunk_name: &str, proto: &FunctionProto) -> R<BcProto> {
    let np = proto.params.len();
    let mut c = FnCompiler::new(np + usize::from(proto.is_vararg));
    // Parameters and the implicit `arg` table occupy the first slots.
    let mut flow = Flow::Normal;
    let body = &proto.body;
    // Compile the top-level block; its locals need no POP at the end.
    c.push_scope();
    for stat in &body.stats {
        if flow != Flow::Normal {
            break;
        }
        flow = compile_stat(&mut c, stat, proto)?;
    }
    c.pop_scope(false);
    // Every chunk ends in OP_END.
    c.emit(encode_u(OP_END, 0));
    thread_jumps(&mut c.code);
    c.sp = c.sp.max(c.active);
    let kvalues = c
        .kstr
        .iter()
        .map(|s| match s {
            Some(bytes) => Value::Str(Rc::new(bytes.clone())),
            None => Value::Nil,
        })
        .collect();
    let kglobals = c
        .kstr
        .iter()
        .map(|s| match s {
            Some(bytes) => Value::str(&String::from_utf8_lossy(bytes)),
            None => Value::str(""),
        })
        .collect();
    Ok(BcProto {
        source_name: Rc::from(chunk_name),
        source: Some(chunk_name.as_bytes().to_vec()),
        line_defined: i32::try_from(proto.line).unwrap_or(0),
        num_params: i32::try_from(np).unwrap_or(0),
        is_vararg: proto.is_vararg,
        max_stack: i32::try_from(c.max_stack.max(np + 4)).unwrap_or(i32::MAX),
        loc_vars: std::mem::take(&mut c.locs),
        line_info: std::mem::take(&mut c.lines),
        kstr: std::mem::take(&mut c.kstr),
        kvalues,
        kglobals,
        knum: std::mem::take(&mut c.knum),
        kproto: std::mem::take(&mut c.kproto),
        code: std::mem::take(&mut c.code),
    })
}

fn compile_scoped_block(c: &mut FnCompiler, block: &Block, outer: &FunctionProto) -> R<Flow> {
    c.push_scope();
    let mut flow = Flow::Normal;
    for stat in &block.stats {
        if flow != Flow::Normal {
            break;
        }
        flow = compile_stat(c, stat, outer)?;
    }
    // The reference compiler emits the block's POP even after a terminating statement
    // (the POP is then unreachable) and restores the parser's slot bookkeeping here.
    c.pop_scope(true);
    Ok(flow)
}

fn compile_stat(c: &mut FnCompiler, stat: &Stat, outer: &FunctionProto) -> R<Flow> {
    match stat {
        Stat::Call(e) => {
            compile_expr(c, e, Want::Discard, outer)?;
            Ok(Flow::Normal)
        }
        Stat::Do(block) => compile_scoped_block(c, block, outer),
        Stat::Local(names, exprs) => {
            let n = names.len();
            compile_exprlist_exact(c, exprs, n, outer)?;
            for (i, _name) in names.iter().enumerate() {
                let p = c.pnext;
                c.pnext += 1;
                c.parser_local(p, c.sp - n + i);
            }
            c.active += n;
            c.sp = c.active;
            Ok(Flow::Normal)
        }
        Stat::Assign(lhs, rhs) => {
            compile_assign(c, lhs, rhs, outer)?;
            Ok(Flow::Normal)
        }
        Stat::Function(target, f) => {
            let rhs = [Expr::Function(Rc::new(f.clone()))];
            compile_assign(c, std::slice::from_ref(target), &rhs, outer)?;
            Ok(Flow::Normal)
        }
        Stat::Return(exprs) => {
            let base = c.active;
            if exprs.is_empty() {
                c.sp = base;
                c.emit(encode_u(OP_RETURN, base as i64));
            } else if exprs.len() == 1
                && matches!(exprs.first(), Some(Expr::Call(..) | Expr::Method(..)))
            {
                if let Some(e) = exprs.first() {
                    compile_tail_call(c, e, outer)?;
                }
            } else {
                compile_exprlist_open(c, exprs, outer)?;
                c.emit(encode_u(OP_RETURN, base as i64));
            }
            c.sp = base;
            Ok(Flow::Return)
        }
        Stat::Break => {
            let ctx = c.loops.last().ok_or_else(|| {
                LuaError::new(LuaErrorKind::Internal, "compiler: break outside a loop")
            })?;
            let base = ctx.base;
            let n = c.sp.saturating_sub(base);
            if n > 0 {
                c.emit(encode_u(OP_POP, n as i64));
                c.sp = base;
            }
            let j = c.jump(OP_JMP);
            if let Some(ctx) = c.loops.last_mut() {
                ctx.breaks.push(j);
            }
            // The reference restores the popped slot count right after the break jump
            // (dead code kept for the parser's stack bookkeeping).
            if n > 0 {
                c.push_nil(n);
            }
            Ok(Flow::Break)
        }
        Stat::If(arms, other) => {
            let saved = (c.active, c.sp, c.pnext);
            let mut end_jumps = Vec::new();
            let mut else_label: Option<usize> = None;
            for (idx, (cond, body)) in arms.iter().enumerate() {
                if let Some(l) = else_label.take() {
                    c.bind_label(l);
                    // The condition's pending stack was consumed by the test jumps.
                    c.active = saved.0;
                    c.sp = saved.1;
                    c.pnext = saved.2;
                }
                let fl = c.new_label();
                c.emit_cond(cond, Dest::Fall, Dest::Label(fl), outer)?;
                c.mark_label();
                c.sp = saved.1;
                let flow = compile_scoped_block(c, body, outer)?;
                let has_following = idx + 1 < arms.len() || other.is_some();
                let _ = flow;
                if has_following {
                    end_jumps.push(c.jump(OP_JMP));
                }
                else_label = Some(fl);
                c.active = saved.0;
                c.sp = saved.1;
                c.pnext = saved.2;
            }
            if let Some(l) = else_label.take() {
                c.bind_label(l);
                c.active = saved.0;
                c.sp = saved.1;
                c.pnext = saved.2;
            }
            if let Some(body) = other {
                let _ = compile_scoped_block(c, body, outer)?;
            }
            let end = c.pc();
            for j in end_jumps {
                c.patch(j, end);
            }
            c.mark_label();
            c.active = saved.0;
            c.sp = saved.1;
            Ok(Flow::Normal)
        }
        Stat::While(cond, body) => {
            let saved = (c.active, c.sp, c.pnext);
            let start = c.pc();
            c.mark_label();
            let exit_label = c.new_label();
            c.emit_cond(cond, Dest::Fall, Dest::Label(exit_label), outer)?;
            c.mark_label();
            c.sp = saved.1;
            c.loops.push(LoopCtx {
                base: saved.0,
                breaks: Vec::new(),
            });
            let _ = compile_scoped_block(c, body, outer)?;
            let breaks = c.loops.pop().map(|l| l.breaks).unwrap_or_default();
            c.jump_to(start);
            let end = c.pc();
            c.bind_label(exit_label);
            for j in breaks {
                c.patch(j, end);
            }
            c.mark_label();
            c.active = saved.0;
            c.sp = saved.1;
            c.pnext = saved.2;
            Ok(Flow::Normal)
        }
        Stat::Repeat(body, cond) => {
            let saved = (c.active, c.sp, c.pnext);
            let base = c.active;
            let start = c.pc();
            c.mark_label();
            c.push_scope();
            let mut flow = Flow::Normal;
            c.loops.push(LoopCtx {
                base,
                breaks: Vec::new(),
            });
            for stat in &body.stats {
                if flow != Flow::Normal {
                    break;
                }
                flow = compile_stat(c, stat, outer)?;
            }
            let locals_n = c.active.saturating_sub(base);
            if locals_n == 0 {
                // True falls through to the exit; false jumps back to the loop start.
                c.emit_cond(cond, Dest::Fall, Dest::Addr(start), outer)?;
            } else {
                // A marker the decompiler recognises: PUSHNIL 0 is a no-op on the VM stack.
                c.emit(encode_u(OP_PUSHNIL, 0));
                // Evaluate the until condition while the body's locals are still at their slots.
                compile_expr(c, cond, Want::Value, outer)?;
                let true_lbl = c.jump(OP_JMPT);
                c.sp = c.sp.saturating_sub(1);
                c.emit(encode_u(OP_POP, locals_n as i64));
                c.sp = base;
                let back = c.jump(OP_JMP);
                c.patch(back, start);
                let lbl = c.pc();
                c.patch(true_lbl, lbl);
                c.emit(encode_u(OP_POP, locals_n as i64));
                c.sp = base;
            }
            let breaks = c.loops.pop().map(|l| l.breaks).unwrap_or_default();
            let end = c.pc();
            for j in breaks {
                c.patch(j, end);
            }
            let _ = c.scopes.pop();
            c.mark_label();
            c.active = saved.0;
            c.sp = saved.1;
            c.pnext = saved.2;
            let _ = flow;
            Ok(Flow::Normal)
        }
        Stat::NumFor(name, e1, e2, e3, body) => {
            let saved = (c.active, c.sp, c.pnext);
            let base = c.active;
            compile_expr(c, e1, Want::Value, outer)?;
            compile_expr(c, e2, Want::Value, outer)?;
            match e3 {
                Some(e) => compile_expr(c, e, Want::Value, outer)?,
                None => c.push_int(1),
            }
            let prep = c.jump(OP_FORPREP);
            let body_start = c.pc();
            c.mark_label();
            let pslot = c.pnext;
            c.pnext += 1;
            c.parser_local(pslot, base);
            c.active = base + 3;
            c.sp = base + 3;
            c.loops.push(LoopCtx {
                base,
                breaks: Vec::new(),
            });
            let body_flow = compile_scoped_block(c, body, outer)?;
            let breaks = c.loops.pop().map(|l| l.breaks).unwrap_or_default();
            // Normal iteration path: clean any body-scope locals is already done by the
            // body scope; FORLOOP cleans the three control slots when it exits.
            c.active = base + 3;
            c.sp = base + 3;
            let loop_back = c.jump(OP_FORLOOP);
            c.patch(loop_back, body_start);
            let end = c.pc();
            c.patch(prep, end);
            for j in breaks {
                c.patch(j, end);
            }
            c.mark_label();
            c.active = saved.0;
            c.sp = saved.1;
            c.pnext = saved.2;
            let _ = name;
            let _ = body_flow;
            Ok(Flow::Normal)
        }
        Stat::GenFor(names, exprs, body) => {
            let saved = (c.active, c.sp, c.pnext);
            let base = c.active;
            if let Some(first) = exprs.first() {
                compile_expr(c, first, Want::Value, outer)?;
                for extra in exprs.iter().skip(1) {
                    compile_expr(c, extra, Want::Value, outer)?;
                    c.pop(1);
                }
            } else {
                c.push_nil(1);
            }
            let prep = c.jump(OP_LFORPREP);
            let body_start = c.pc();
            c.mark_label();
            let pbase = c.pnext;
            for (i, _n) in names.iter().enumerate() {
                c.parser_local(pbase + i, base + 1 + i);
            }
            let nnames = names.len().max(2);
            c.pnext += names.len();
            // The hidden table occupies `base`; the key and value are `base+1` and `base+2`.
            c.active = base + 3;
            c.sp = base + 3;
            c.loops.push(LoopCtx {
                base,
                breaks: Vec::new(),
            });
            let _ = compile_scoped_block(c, body, outer)?;
            let breaks = c.loops.pop().map(|l| l.breaks).unwrap_or_default();
            c.active = base + 3;
            c.sp = base + 3;
            let loop_back = c.jump(OP_LFORLOOP);
            c.patch(loop_back, body_start);
            let end = c.pc();
            c.patch(prep, end);
            for j in breaks {
                c.patch(j, end);
            }
            c.mark_label();
            c.active = saved.0;
            c.sp = saved.1;
            c.pnext = saved.2;
            let _ = nnames;
            Ok(Flow::Normal)
        }
    }
}

impl FnCompiler {
    fn jump_to(&mut self, target: usize) {
        let at = self.pc();
        self.emit(encode_s(OP_JMP, 0));
        self.patch(at, target);
    }
    fn new_label(&mut self) -> usize {
        let id = self.labels.len();
        self.labels.push(Vec::new());
        id
    }
    fn mark_label(&mut self) {
        self.lasttarget = self.pc();
    }
    fn bind_label(&mut self, id: usize) {
        let target = self.pc();
        let sites = self
            .labels
            .get_mut(id)
            .map(std::mem::take)
            .unwrap_or_default();
        for at in sites {
            self.patch(at, target);
        }
        self.mark_label();
    }
    fn jump_dest(&mut self, op: u32, dest: Dest) -> R<()> {
        match dest {
            Dest::Label(id) => {
                let at = self.jump(op);
                if let Some(v) = self.labels.get_mut(id) {
                    v.push(at);
                    Ok(())
                } else {
                    Err(LuaError::new(
                        LuaErrorKind::Internal,
                        "compiler: label out of range",
                    ))
                }
            }
            Dest::Addr(target) => {
                let at = self.jump(op);
                self.patch(at, target);
                Ok(())
            }
            Dest::Fall => Err(LuaError::new(
                LuaErrorKind::Internal,
                "compiler: fold jump with fallthrough destination",
            )),
        }
    }

    /// Compile a condition as short-circuit jumps. Exactly the non-fallthrough outcome gets
    /// branch instructions (the reference compiler's `goiftrue`/`goiffalse` layout).
    fn emit_cond(
        &mut self,
        e: &Expr,
        on_true: Dest,
        on_false: Dest,
        outer: &FunctionProto,
    ) -> R<()> {
        match e {
            Expr::Un(UnOp::Not, a) => self.emit_cond(a, on_false, on_true, outer),
            Expr::And(a, b) => {
                match on_false {
                    Dest::Fall => {
                        let lf = self.new_label();
                        self.emit_cond(a, Dest::Fall, Dest::Label(lf), outer)?;
                        self.emit_cond(b, on_true, Dest::Fall, outer)?;
                        self.bind_label(lf);
                    }
                    Dest::Label(l) => {
                        self.emit_cond(a, Dest::Fall, Dest::Label(l), outer)?;
                        self.emit_cond(b, on_true, Dest::Label(l), outer)?;
                    }
                    Dest::Addr(t) => {
                        self.emit_cond(a, Dest::Fall, Dest::Addr(t), outer)?;
                        self.emit_cond(b, on_true, Dest::Addr(t), outer)?;
                    }
                }
                Ok(())
            }
            Expr::Or(a, b) => {
                match on_true {
                    Dest::Fall => {
                        let lt = self.new_label();
                        self.emit_cond(a, Dest::Label(lt), Dest::Fall, outer)?;
                        self.emit_cond(b, Dest::Fall, on_false, outer)?;
                        self.bind_label(lt);
                    }
                    Dest::Label(l) => {
                        self.emit_cond(a, Dest::Label(l), Dest::Fall, outer)?;
                        self.emit_cond(b, Dest::Label(l), on_false, outer)?;
                    }
                    Dest::Addr(t) => {
                        self.emit_cond(a, Dest::Addr(t), Dest::Fall, outer)?;
                        self.emit_cond(b, Dest::Addr(t), on_false, outer)?;
                    }
                }
                Ok(())
            }
            Expr::Bin(op, l, r)
                if matches!(
                    op,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                ) =>
            {
                let nil_side = if matches!(op, BinOp::Eq | BinOp::Ne) {
                    match (&**l, &**r) {
                        (_, Expr::Nil) => Some((&**l, *op == BinOp::Ne)),
                        (Expr::Nil, _) => Some((&**r, *op == BinOp::Ne)),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some((v, is_neq)) = nil_side {
                    compile_expr(self, v, Want::Value, outer)?;
                    self.sp = self.sp.saturating_sub(1);
                    let true_op = if is_neq { OP_JMPT } else { OP_JMPF };
                    let false_op = if is_neq { OP_JMPF } else { OP_JMPT };
                    self.emit_branch(true_op, false_op, on_true, on_false)?;
                } else {
                    compile_expr(self, l, Want::Value, outer)?;
                    compile_expr(self, r, Want::Value, outer)?;
                    self.sp = self.sp.saturating_sub(2);
                    let (true_op, false_op) = match op {
                        BinOp::Eq => (OP_JMPEQ, OP_JMPNE),
                        BinOp::Ne => (OP_JMPNE, OP_JMPEQ),
                        BinOp::Lt => (OP_JMPLT, OP_JMPGE),
                        BinOp::Le => (OP_JMPLE, OP_JMPGT),
                        BinOp::Gt => (OP_JMPGT, OP_JMPLE),
                        _ => (OP_JMPGE, OP_JMPLT),
                    };
                    self.emit_branch(true_op, false_op, on_true, on_false)?;
                }
                Ok(())
            }
            Expr::Nil => {
                // Reference: `nil` pushes one nil; coalesced with a preceding PUSHNIL into
                // PUSHNIL n (and then JMPF/JMPT stays); a lone PUSHNIL 1 followed by
                // JMPF/JMPT is replaced by the unconditional jump/erased by lcode.
                let merged = if self.pc() > self.lasttarget {
                    if let Some(last) = self.code.last_mut() {
                        if *last & 0x3f == OP_PUSHNIL {
                            let prev = (*last >> 6) as usize;
                            if prev > 0 && prev < 4096 {
                                *last = encode_u(OP_PUSHNIL, (prev + 1) as i64);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                if merged {
                    self.sp += 1;
                    self.max_stack = self.max_stack.max(self.sp);
                    self.emit_branch(OP_JMPT, OP_JMPF, on_true, on_false)?;
                    self.sp = self.sp.saturating_sub(1);
                    Ok(())
                } else {
                    self.emit_const_cond(false, on_true, on_false)
                }
            }
            Expr::Num(n) if *n == 1.0 => self.emit_const_cond(true, on_true, on_false),
            other => {
                compile_expr(self, other, Want::Value, outer)?;
                self.sp = self.sp.saturating_sub(1);
                self.emit_branch(OP_JMPT, OP_JMPF, on_true, on_false)
            }
        }
    }
    fn emit_const_cond(&mut self, truth: bool, on_true: Dest, on_false: Dest) -> R<()> {
        let dest = if truth { on_true } else { on_false };
        match dest {
            Dest::Fall => Ok(()),
            Dest::Label(id) => {
                let at = self.jump(OP_JMP);
                if let Some(v) = self.labels.get_mut(id) {
                    v.push(at);
                    Ok(())
                } else {
                    Err(LuaError::new(
                        LuaErrorKind::Internal,
                        "compiler: label out of range",
                    ))
                }
            }
            Dest::Addr(t) => {
                self.jump_to(t);
                Ok(())
            }
        }
    }
    /// Materialise a boolean test expression as 1/nil using the reference layout:
    /// tests route true to PUSHINT 1 and false to PUSHNILJMP (which skips it).
    fn compile_bool_value(&mut self, e: &Expr, outer: &FunctionProto) -> R<()> {
        let t = self.new_label();
        self.emit_cond(e, Dest::Label(t), Dest::Fall, outer)?;
        self.mark_label();
        self.emit(encode_u(OP_PUSHNILJMP, 0));
        self.bind_label(t);
        self.emit(encode_s(OP_PUSHINT, 1));
        self.sp += 1;
        self.max_stack = self.max_stack.max(self.sp);
        Ok(())
    }

    fn emit_branch(&mut self, true_op: u32, false_op: u32, on_true: Dest, on_false: Dest) -> R<()> {
        match (on_true, on_false) {
            (Dest::Fall, d) => self.jump_dest(false_op, d),
            (d, Dest::Fall) => self.jump_dest(true_op, d),
            (t, f) => {
                self.jump_dest(true_op, t)?;
                self.jump_dest(OP_JMP, f)
            }
        }
    }
}

fn compile_assign(c: &mut FnCompiler, lhs: &[Expr], rhs: &[Expr], outer: &FunctionProto) -> R<()> {
    // Simple case: only local/global targets, evaluated on the stack then stored in reverse.
    let simple = lhs.iter().all(|e| {
        matches!(
            e,
            Expr::Var(VarRef::Local(_)) | Expr::Var(VarRef::Global(_))
        )
    });
    if simple {
        let n = lhs.len();
        compile_exprlist_exact(c, rhs, n, outer)?;
        for target in lhs.iter().rev() {
            match target {
                Expr::Var(VarRef::Local(p)) => {
                    let slot = c.vm_slot(*p, 0)?;
                    c.set_local(slot);
                }
                Expr::Var(VarRef::Global(name)) => {
                    c.set_global(name);
                }
                _ => {}
            }
        }
        return Ok(());
    }
    if lhs.len() == 1 {
        if let Some(Expr::Index(t, k)) = lhs.first() {
            compile_expr(c, t, Want::Value, outer)?;
            compile_expr(c, k, Want::Value, outer)?;
            compile_exprlist_exact(c, rhs, 1, outer)?;
            c.emit(encode_ab(OP_SETTABLE, 3, 3));
            if c.sp >= 3 {
                c.sp -= 3;
            } else {
                c.sp = 0;
            }
            return Ok(());
        }
    }
    // General case: evaluate the RHS into temporary stack slots, then store in reverse
    // order, reading each value back from its slot.
    let n = lhs.len();
    let base = c.sp;
    compile_exprlist_exact(c, rhs, n, outer)?;
    for (idx, target) in lhs.iter().enumerate().rev() {
        let value_slot = base + idx;
        match target {
            Expr::Var(VarRef::Local(p)) => {
                let slot = c.vm_slot(*p, 0)?;
                c.get_local(value_slot);
                c.set_local(slot);
            }
            Expr::Var(VarRef::Global(name)) => {
                c.get_local(value_slot);
                c.set_global(name);
            }
            Expr::Index(t, k) => {
                compile_expr(c, t, Want::Value, outer)?;
                compile_expr(c, k, Want::Value, outer)?;
                c.get_local(value_slot);
                c.emit(encode_ab(OP_SETTABLE, 3, 3));
                if c.sp >= 3 {
                    c.sp -= 3;
                } else {
                    c.sp = 0;
                }
            }
            _ => {
                return Err(LuaError::new(
                    LuaErrorKind::Internal,
                    "compiler: bad assignment target",
                ))
            }
        }
    }
    let back_to = c.sp.saturating_sub(n).max(base);
    let diff = c.sp.saturating_sub(back_to);
    if diff > 0 {
        c.emit(encode_u(OP_POP, diff as i64));
        c.sp = back_to;
    }
    Ok(())
}

fn multi_capable(e: &Expr) -> bool {
    matches!(e, Expr::Call(..) | Expr::Method(..))
}

/// Evaluate `exprs` so exactly `want` values end up pushed, in order.
fn compile_exprlist_exact(
    c: &mut FnCompiler,
    exprs: &[Expr],
    want: usize,
    outer: &FunctionProto,
) -> R<()> {
    let mut produced = 0usize;
    let m = exprs.len();
    for (i, e) in exprs.iter().enumerate() {
        let last = i + 1 == m;
        let remaining = want.saturating_sub(produced);
        if last && remaining > 0 && multi_capable(e) {
            compile_expr(c, e, Want::Results(remaining), outer)?;
            produced += remaining;
        } else if i < want {
            compile_expr(c, e, Want::Value, outer)?;
            produced += 1;
            if last && remaining > 1 {
                let extra = remaining - 1;
                c.push_nil(extra);
                produced += extra;
            }
        } else {
            // More expressions than targets: evaluate for side effects and drop.
            compile_expr(c, e, Want::Value, outer)?;
            c.pop(1);
        }
    }
    if produced < want {
        c.push_nil(want - produced);
    }
    Ok(())
}

/// Evaluate a call argument list / return list; the last call expands to all results.
fn compile_exprlist_open(c: &mut FnCompiler, exprs: &[Expr], outer: &FunctionProto) -> R<()> {
    let m = exprs.len();
    for (i, e) in exprs.iter().enumerate() {
        let last = i + 1 == m;
        if last && multi_capable(e) {
            compile_expr(c, e, Want::Multi, outer)?;
        } else {
            compile_expr(c, e, Want::Value, outer)?;
        }
    }
    Ok(())
}

/// A test expression always yields Lua 4.0's 1/nil; the reference compiles chains of
/// these as a jump graph with one PUSHNILJMP/PUSHINT 1 materialisation (rather than JMPON
/// value short-circuiting, which must preserve arbitrary operand values).
fn is_test_value_expr(e: &Expr) -> bool {
    match e {
        Expr::Bin(op, ..) => matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        ),
        Expr::Un(UnOp::Not, _) => true,
        Expr::And(a, b) | Expr::Or(a, b) => is_test_value_expr(a) && is_test_value_expr(b),
        // Boolean materialisation placeholders produced by the decompiler (`X and 1 or nil`).
        Expr::Nil => true,
        Expr::Num(n) => *n == 1.0,
        _ => false,
    }
}

fn compile_expr(c: &mut FnCompiler, e: &Expr, want: Want, outer: &FunctionProto) -> R<()> {
    if matches!(e, Expr::Bin(..) | Expr::And(..) | Expr::Or(..)) && is_test_value_expr(e) {
        c.compile_bool_value(e, outer)?;
        return discard_extra(c, want);
    }
    match e {
        Expr::Nil => {
            c.push_nil(1);
            Ok(())
        }
        Expr::Num(n) => {
            c.push_num(*n);
            Ok(())
        }
        Expr::Str(s) => {
            c.push_str(s);
            Ok(())
        }
        Expr::Varargs => {
            c.push_nil(1);
            Ok(())
        }
        Expr::Var(v) => {
            match v {
                VarRef::Local(p) => {
                    let slot = c.vm_slot(*p, 0)?;
                    c.get_local(slot);
                }
                VarRef::Global(name) => c.get_global(name),
                VarRef::Upvalue(i) => {
                    c.emit(encode_u(OP_PUSHUPVALUE, *i as i64));
                    c.sp += 1;
                    c.max_stack = c.max_stack.max(c.sp);
                }
            }
            discard_extra(c, want)
        }
        Expr::Upval(v) => {
            match v {
                VarRef::Upvalue(i) => {
                    c.emit(encode_u(OP_PUSHUPVALUE, *i as i64));
                    c.sp += 1;
                    c.max_stack = c.max_stack.max(c.sp);
                }
                VarRef::Local(p) => {
                    let slot = c.vm_slot(*p, 0)?;
                    c.get_local(slot);
                }
                VarRef::Global(name) => c.get_global(name),
            }
            discard_extra(c, want)
        }
        Expr::Index(t, k) => {
            compile_expr(c, t, Want::Value, outer)?;
            if let Expr::Str(s) = &**k {
                let idx = c.intern_str(s) as i64;
                c.emit(encode_u(OP_GETDOTTED, idx));
            } else if let Expr::Var(VarRef::Local(p)) = &**k {
                // The reference compiler indexes with a local key directly (GETINDEXED).
                let slot = c.vm_slot(*p, 0)?;
                c.emit(encode_u(OP_GETINDEXED, slot as i64));
            } else {
                compile_expr(c, k, Want::Value, outer)?;
                c.emit(encode_u(OP_GETTABLE, 0));
                c.sp = c.sp.saturating_sub(1);
            }
            discard_extra(c, want)
        }
        Expr::Function(proto) => {
            // Push captured values in order, then make the closure.
            for up in &proto.upvalues {
                match &up.from {
                    VarRef::Local(p) => {
                        let slot = c.vm_slot(*p, 0)?;
                        c.get_local(slot);
                    }
                    VarRef::Global(name) => c.get_global(name),
                    VarRef::Upvalue(i) => {
                        c.emit(encode_u(OP_PUSHUPVALUE, *i as i64));
                        c.sp += 1;
                        c.max_stack = c.max_stack.max(c.sp);
                    }
                }
            }
            let child = compile_proto(&outer.source, proto)?;
            let idx = c.kproto.len();
            c.kproto.push(child);
            c.emit(encode_ab(OP_CLOSURE, idx, proto.upvalues.len() as u32));
            let ups = proto.upvalues.len();
            c.sp = c.sp.saturating_sub(ups).saturating_add(1);
            c.max_stack = c.max_stack.max(c.sp);
            discard_extra(c, want)
        }
        Expr::Table(fields) => {
            // The reference compiler stores the field count in the instruction's unused U
            // slot as a table-size hint (the VM ignores it).
            c.emit(encode_u(OP_CREATETABLE, fields.len() as i64));
            c.sp += 1;
            c.max_stack = c.max_stack.max(c.sp);
            let mut pos: Vec<&Expr> = Vec::new();
            let mut keyed: Vec<(Expr, &Expr)> = Vec::new();
            for f in fields {
                match f {
                    Field::List(e) => pos.push(e),
                    Field::Named(name, v) => keyed.push((Expr::Str(name.clone()), v)),
                    Field::Keyed(k, v) => keyed.push((k.clone(), v)),
                }
            }
            for (ci, chunk) in pos.chunks(62).enumerate() {
                for e in chunk {
                    compile_expr(c, e, Want::Value, outer)?;
                }
                c.emit(encode_ab(OP_SETLIST, ci, chunk.len() as u32));
                c.sp = c.sp.saturating_sub(chunk.len());
            }
            // The reference flushes keyed fields every 31 pairs (62 stack slots).
            for chunk in keyed.chunks(31) {
                for (k, v) in chunk {
                    compile_expr(c, k, Want::Value, outer)?;
                    compile_expr(c, v, Want::Value, outer)?;
                }
                c.emit(encode_u(OP_SETMAP, chunk.len() as i64));
                c.sp = c.sp.saturating_sub(2 * chunk.len());
            }
            discard_extra(c, want)
        }
        Expr::Call(callee, args) => compile_call(c, callee, None, args, want, outer),
        Expr::Method(recv, name, args) => compile_call(c, recv, Some(name), args, want, outer),
        Expr::And(a, b) | Expr::Or(a, b) => {
            // The reference compiles a value-position `A and B or C` as
            // `eval A; JMPF C; eval B; JMPONT end; C: eval C; end` rather than as a
            // JMPONF/JMPONT chain.
            if let Expr::Or(left, cexpr) = e {
                if let Expr::And(a, b) = &**left {
                    let base = c.sp;
                    compile_expr(c, a, Want::Value, outer)?;
                    c.sp = base;
                    let jfalse = c.jump(OP_JMPF);
                    compile_expr(c, b, Want::Value, outer)?;
                    let jend = c.jump(OP_JMPONT);
                    c.sp = base;
                    let cstart = c.pc();
                    c.patch(jfalse, cstart);
                    compile_expr(c, cexpr, Want::Value, outer)?;
                    let end = c.pc();
                    c.patch(jend, end);
                    return discard_extra(c, want);
                }
            }
            let is_and = matches!(e, Expr::And(..));
            compile_expr(c, a, Want::Value, outer)?;
            let op = if is_and { OP_JMPONF } else { OP_JMPONT };
            let j = c.jump(op);
            // JMPONF/JMPONT pop the tested value on the fallthrough path themselves.
            c.sp = c.sp.saturating_sub(1);
            compile_expr(c, b, Want::Value, outer)?;
            let end = c.pc();
            c.patch(j, end);
            c.sp = c.sp.max(c.active + 1);
            discard_extra(c, want)
        }
        Expr::Un(op, a) => {
            compile_expr(c, a, Want::Value, outer)?;
            let code = match op {
                UnOp::Neg => OP_MINUS,
                UnOp::Not => OP_NOT,
            };
            c.emit(encode_u(code, 0));
            discard_extra(c, want)
        }
        Expr::Bin(op, l, r) => {
            // The reference compiler folds `v == nil` / `v ~= nil` into a truthiness test
            // producing 1/nil (JMPT/JMPF + PUSHNILJMP).
            if matches!(op, BinOp::Eq | BinOp::Ne) {
                let nil_compare = match (&**l, &**r) {
                    (_, Expr::Nil) => Some(&**l),
                    (Expr::Nil, _) => Some(&**r),
                    _ => None,
                };
                if let Some(v) = nil_compare {
                    compile_expr(c, v, Want::Value, outer)?;
                    c.sp = c.sp.saturating_sub(1);
                    let jop = if *op == BinOp::Ne { OP_JMPT } else { OP_JMPF };
                    let j = c.jump(jop);
                    c.emit(encode_u(OP_PUSHNILJMP, 0));
                    let one = c.pc();
                    c.patch(j, one);
                    c.emit(encode_s(OP_PUSHINT, 1));
                    c.sp += 1;
                    c.max_stack = c.max_stack.max(c.sp);
                    return discard_extra(c, want);
                }
            }
            // `x + integer` and `x - integer` use the reference's ADDI instruction.
            if matches!(op, BinOp::Add | BinOp::Sub) {
                if let Expr::Num(n) = &**r {
                    if n.is_finite() && *n == n.trunc() {
                        let mut delta = *n as i64;
                        if (delta as f64) == *n && (-MAXARG_S..=MAXARG_S).contains(&delta) {
                            if *op == BinOp::Sub {
                                delta = -delta;
                            }
                            if (-MAXARG_S..=MAXARG_S).contains(&delta) {
                                compile_expr(c, l, Want::Value, outer)?;
                                c.emit(encode_s(OP_ADDI, delta));
                                return discard_extra(c, want);
                            }
                        }
                    }
                }
            }
            if matches!(
                op,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
            ) {
                compile_expr(c, l, Want::Value, outer)?;
                compile_expr(c, r, Want::Value, outer)?;
                c.sp = c.sp.saturating_sub(2);
                let jop = match op {
                    BinOp::Eq => OP_JMPEQ,
                    BinOp::Ne => OP_JMPNE,
                    BinOp::Lt => OP_JMPLT,
                    BinOp::Le => OP_JMPLE,
                    BinOp::Gt => OP_JMPGT,
                    _ => OP_JMPGE,
                };
                let j = c.jump(jop);
                c.emit(encode_u(OP_PUSHNILJMP, 0));
                let _ = j;
                // Jump target lands on PUSHINT 1, right after PUSHNILJMP.
                let one = c.pc();
                if let Some(at) = c.code.len().checked_sub(2) {
                    c.patch(at, one);
                }
                c.emit(encode_s(OP_PUSHINT, 1));
                c.sp = c.sp.saturating_add(1);
                c.max_stack = c.max_stack.max(c.sp);
                discard_extra(c, want)
            } else if matches!(op, BinOp::Concat) {
                let mut parts = Vec::new();
                flatten_concat(e, &mut parts);
                for part in &parts {
                    compile_expr(c, part, Want::Value, outer)?;
                }
                let n = parts.len();
                if n >= 2 {
                    c.emit(encode_u(OP_CONCAT, n as i64));
                    c.sp = c.sp.saturating_sub(n - 1);
                }
                discard_extra(c, want)
            } else {
                compile_expr(c, l, Want::Value, outer)?;
                compile_expr(c, r, Want::Value, outer)?;
                let code = match op {
                    BinOp::Add => OP_ADD,
                    BinOp::Sub => OP_SUB,
                    BinOp::Mul => OP_MULT,
                    BinOp::Div => OP_DIV,
                    BinOp::Pow => OP_POW,
                    BinOp::And => OP_JMPONF,
                    BinOp::Or => OP_JMPONT,
                    _ => OP_ADD,
                };
                if !matches!(op, BinOp::And | BinOp::Or) {
                    c.emit(encode_u(code, 0));
                    c.sp = c.sp.saturating_sub(1);
                }
                discard_extra(c, want)
            }
        }
    }
}

fn flatten_concat<'a>(e: &'a Expr, out: &mut Vec<&'a Expr>) {
    if let Expr::Bin(BinOp::Concat, l, r) = e {
        flatten_concat(l, out);
        flatten_concat(r, out);
    } else {
        out.push(e);
    }
}

fn discard_extra(c: &mut FnCompiler, want: Want) -> R<()> {
    if want == Want::Discard {
        c.pop(1);
    }
    Ok(())
}

fn compile_tail_call(c: &mut FnCompiler, e: &Expr, outer: &FunctionProto) -> R<()> {
    let (callee, method, args): (&Expr, Option<&[u8]>, &[Expr]) = match e {
        Expr::Call(f, a) => (f, None, a),
        Expr::Method(r, m, a) => (r, Some(m.as_slice()), a),
        _ => return Ok(()),
    };
    let slot = c.sp;
    if let Some(m) = method {
        compile_expr(c, callee, Want::Value, outer)?;
        let k = c.intern_str(m) as i64;
        c.emit(encode_u(OP_PUSHSELF, k));
        c.sp += 1;
        c.max_stack = c.max_stack.max(c.sp);
    } else {
        compile_expr(c, callee, Want::Value, outer)?;
    }
    let m = args.len();
    for (i, a) in args.iter().enumerate() {
        let last = i + 1 == m;
        if last && multi_capable(a) {
            compile_expr(c, a, Want::Multi, outer)?;
        } else {
            compile_expr(c, a, Want::Value, outer)?;
        }
    }
    c.emit(encode_ab(OP_TAILCALL, slot, slot as u32));
    c.sp = slot;
    Ok(())
}

fn compile_call(
    c: &mut FnCompiler,
    callee: &Expr,
    method: Option<&[u8]>,
    args: &[Expr],
    want: Want,
    outer: &FunctionProto,
) -> R<()> {
    let slot = c.sp;
    if let Some(m) = method {
        compile_expr(c, callee, Want::Value, outer)?;
        let k = c.intern_str(m) as i64;
        c.emit(encode_u(OP_PUSHSELF, k));
        c.sp += 1;
        c.max_stack = c.max_stack.max(c.sp);
    } else {
        compile_expr(c, callee, Want::Value, outer)?;
    }
    let m = args.len();
    for (i, a) in args.iter().enumerate() {
        let last = i + 1 == m;
        if last && multi_capable(a) {
            compile_expr(c, a, Want::Multi, outer)?;
        } else {
            compile_expr(c, a, Want::Value, outer)?;
        }
    }
    let b = match want {
        Want::Discard => 0u32,
        Want::Value => 1,
        Want::Results(n) => n as u32,
        Want::Multi => 255,
    };
    c.emit(encode_ab(OP_CALL, slot, b));
    c.sp = match want {
        Want::Discard => slot,
        Want::Value | Want::Multi => slot + 1,
        Want::Results(n) => slot + n,
    };
    c.max_stack = c.max_stack.max(c.sp);
    Ok(())
}
