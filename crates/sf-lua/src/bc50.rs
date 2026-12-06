// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 5.0 compiled-chunk reader: the `luaU_dump` format the retail addons ship.
//!
//! Faith in Destiny's three DLC campaigns (P601 Secret Diary, P602 Drakkar Hunt, P603 The
//! Last Stand) exist **only** as precompiled chunks, and so do four base scripts
//! (`CoopHeroQuests.lua`, `CoopMapQuestReset.lua`, `QuestRewards.lua`, `tool_lua5.lua`) and
//! DotP's `Achievements.lua`. Without this reader those campaigns cannot run at all.
//!
//! The format is self-describing (`lundump.c`/`lundump.h` of Lua 5.0.3): after the
//! signature `ESC "Lua"` the header records the version (`0x50`), the byte order, and the
//! sizes the dumping build used - `int`, `size_t`, `Instruction`, and the bit widths of the
//! instruction's `op`/`A`/`B`/`C` fields - then a probe number (pi × 10^7, `TEST_NUMBER`)
//! that exposes a float format mismatch. The reader takes every order and size from the header
//! and refuses anything but the 32-bit little- or big-endian shape the shipped files use, and a
//! `lua_Number` that is not 8 bytes.
//!
//! One function prototype is (`lundump.c`'s `LoadFunction`), in this order: source name
//! (inherited from the enclosing prototype when the dump has none), definition line, upvalue
//! count, parameter count, the vararg flag, maximum stack size; then the line table, the
//! local-variable table (name, start pc, end pc), the upvalue names, the constants (a type
//! byte - nil, number or string - then the value) and the nested prototypes; then the
//! instruction words.
//!
//! Like the 4.0 reader, every count is bounded by the bytes that remain before anything is
//! allocated, and the prototype's code is checked for the one structural invariant the
//! format carries: an `OP_CLOSURE` is followed by exactly as many `OP_GETUPVAL`/`OP_MOVE`
//! pseudo-instructions as the nested prototype has upvalues (`luaG_checkcode`).

use std::rc::Rc;

use crate::error::{LuaError, R};
use crate::value::Value;

/// The chunk signature every binary chunk starts with: `ESC` and the bytes `Lua`.
pub const SIGNATURE: [u8; 4] = [0x1b, b'L', b'u', b'a'];
/// The dump version of Lua 5.0 (`VERSION` in `lundump.h`).
pub const VERSION: u8 = 0x50;
/// The header's float probe: pi × 10^7 (`TEST_NUMBER`). The reference compares the
/// truncated values, so a wrong double format cannot pass as a coincidence.
const TEST_NUMBER: f64 = 31_415_926.535_897_932;

/// One local variable as a dump records it.
#[derive(Clone, Debug)]
pub struct LocVar50 {
    pub name: String,
    pub start_pc: u32,
    pub end_pc: u32,
}

/// One dumped function: its constants, nested prototypes and instruction words.
#[derive(Clone, Debug)]
pub struct Proto50 {
    /// The chunk as the dump spells it (`=(none)` for a stripped dump), made once so call
    /// frames can share it instead of building text on every call.
    pub source_name: Rc<str>,
    /// The line the function's body starts at.
    pub line_defined: u32,
    /// How many upvalues the function captures; `OP_CLOSURE` is followed by that many
    /// capture instructions.
    pub nups: usize,
    pub num_params: usize,
    /// Non-zero for a `...` function (5.0 writes `1`; the main chunk of a dump carries `0`).
    pub is_vararg: bool,
    pub max_stack: usize,
    pub line_info: Vec<u32>,
    pub loc_vars: Vec<LocVar50>,
    pub upvalue_names: Vec<String>,
    /// The constant table. 5.0 dumps nil, number and string constants; a boolean is always
    /// an instruction (`OP_LOADBOOL`), never a constant.
    pub constants: Vec<Value>,
    pub protos: Vec<Rc<Proto50>>,
    pub code: Vec<u32>,
}

impl Proto50 {
    /// The opcode of one instruction word (the low six bits).
    pub fn opcode(&self, at: usize) -> Option<u32> {
        self.code.get(at).map(|w| w & 0x3f)
    }

    /// The line instruction `at` was compiled from, when the dump carries one.
    pub fn line_of(&self, at: usize) -> Option<u32> {
        self.line_info.get(at).copied()
    }
}

/// A bounds-checked cursor over the dump, honouring the file's own byte order.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    swap: bool,
    name: String,
}

impl<'a> Cursor<'a> {
    fn eof_error(&self) -> LuaError {
        LuaError::runtime(format!("unexpected end of file in `{}'", self.name))
    }

    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.at.checked_add(n).ok_or_else(|| self.eof_error())?;
        let slice = self
            .bytes
            .get(self.at..end)
            .ok_or_else(|| self.eof_error())?;
        self.at = end;
        Ok(slice)
    }

    fn byte(&mut self) -> R<u8> {
        let b = self
            .bytes
            .get(self.at)
            .copied()
            .ok_or_else(|| self.eof_error())?;
        self.at += 1;
        Ok(b)
    }

    /// Four bytes in the dump's order (the header pinned `int`/`size_t`/`Instruction` at 4).
    fn word(&mut self) -> R<u32> {
        let raw = self.take(4)?;
        let mut b = [0u8; 4];
        b.copy_from_slice(raw);
        if self.swap {
            b.reverse();
        }
        Ok(u32::from_le_bytes(b))
    }

    fn int(&mut self) -> R<u32> {
        let v = self.word()?;
        if v > i32::MAX as u32 {
            return Err(LuaError::runtime(format!("bad integer in `{}'", self.name)));
        }
        Ok(v)
    }

    fn number(&mut self) -> R<f64> {
        let raw = self.take(8)?;
        let mut b = [0u8; 8];
        b.copy_from_slice(raw);
        if self.swap {
            b.reverse();
        }
        Ok(f64::from_le_bytes(b))
    }

    /// A count read from the dump, refused when it cannot possibly be satisfied by the bytes
    /// that remain (each item occupies at least one byte). This is the bound that keeps a
    /// malformed or truncated chunk from asking for a huge allocation.
    fn count(&mut self, what: &str) -> R<usize> {
        let n = self.int()?;
        let remaining = self.bytes.len().saturating_sub(self.at);
        if n as usize > remaining {
            return Err(LuaError::runtime(format!(
                "unexpected end of file in `{}' ({what} count {n} exceeds {remaining} bytes left)",
                self.name
            )));
        }
        Ok(n as usize)
    }

    /// A length-prefixed byte string; a zero length is the dump's `NULL`. The dumper stores
    /// the terminating `\0`, which the reference drops.
    fn string(&mut self) -> R<Option<Vec<u8>>> {
        let size = self.word()? as usize;
        if size == 0 {
            return Ok(None);
        }
        let raw = self.take(size)?;
        let body = match raw.split_last() {
            Some((0, head)) => head.to_vec(),
            _ => raw.to_vec(),
        };
        Ok(Some(body))
    }
}

/// Read one compiled 5.0 chunk. `chunk_name` is what error messages and call frames name
/// when the dump itself has no name (a stripped dump spells its source `=(none)`).
pub fn undump50(chunk_name: &str, bytes: &[u8]) -> R<Proto50> {
    let mut c = Cursor {
        bytes,
        at: 0,
        swap: false,
        name: chunk_name.to_string(),
    };
    if c.take(SIGNATURE.len())? != SIGNATURE {
        return Err(LuaError::runtime(format!(
            "bad signature in `{chunk_name}'"
        )));
    }
    let version = c.byte()?;
    if version != VERSION {
        return Err(LuaError::runtime(format!(
            "`{chunk_name}' too {}:\n  read version {}.{}; expected 5.0",
            if version > VERSION { "new" } else { "old" },
            version / 16,
            version % 16
        )));
    }
    let endian = c.byte()?;
    if endian != 0 && endian != 1 {
        return Err(LuaError::runtime(format!(
            "`{chunk_name}' has no byte order flag ({endian})"
        )));
    }
    c.swap = endian != 1;
    // The header's size probes: the reference refuses any other machine shape.
    for (what, want) in [
        ("int", 4u8),
        ("size_t", 4),
        ("Instruction", 4),
        ("OP", 6),
        ("A", 8),
        ("B", 9),
        ("C", 9),
        ("number", 8),
    ] {
        let got = c.byte()?;
        if got != want {
            return Err(LuaError::runtime(format!(
                "virtual machine mismatch in `{chunk_name}':\n  size of {what} is {want} but read {got}"
            )));
        }
    }
    let probe = c.number()?;
    if (probe as i64) != (TEST_NUMBER as i64) {
        return Err(LuaError::runtime(format!(
            "unknown number format in `{chunk_name}'"
        )));
    }
    let mut proto = load_function(&mut c, chunk_name, None)?;
    if c.at != bytes.len() {
        return Err(LuaError::runtime(format!(
            "`{chunk_name}' apparently contains more than one chunk"
        )));
    }
    fix_sources(&mut proto, chunk_name);
    Ok(proto)
}

/// A prototype whose dump carries an empty source name takes the file's name, so a traceback
/// shows the chunk the host loaded. `lundump.c`'s `LoadFunction` inherits the enclosing
/// prototype's source for the absent case (the string's own length is zero or the dump stored
/// no string at all), which [`load_function`] does; this pass covers the zero-length name that
/// is present, and every nested prototype must agree. Measured on the retail 5.0 chunks: all
/// 222 of them carry their own full source path, so no shipped chunk reaches this branch - it
/// is the format's rule, not a content special case.
fn fix_sources(p: &mut Proto50, name: &str) {
    if p.source_name.is_empty() {
        p.source_name = Rc::from(name);
    }
    let mine: Rc<str> = Rc::clone(&p.source_name);
    for sub in &mut p.protos {
        let mut inner = (**sub).clone();
        fix_sources(&mut inner, &mine);
        *sub = Rc::new(inner);
    }
}

fn load_function(
    c: &mut Cursor<'_>,
    chunk_name: &str,
    parent_source: Option<&Rc<str>>,
) -> R<Proto50> {
    let source = c.string()?;
    let source_name: Rc<str> = match &source {
        Some(bytes) => Rc::from(String::from_utf8_lossy(bytes).as_ref()),
        None => parent_source
            .cloned()
            .unwrap_or_else(|| Rc::from(chunk_name)),
    };
    let line_defined = c.int()?;
    let nups = c.byte()? as usize;
    let num_params = c.byte()? as usize;
    let is_vararg = c.byte()? != 0;
    let max_stack = c.byte()? as usize;

    let n = c.count("line")?;
    let mut line_info = Vec::with_capacity(n);
    for _ in 0..n {
        line_info.push(c.int()?);
    }

    let n = c.count("local")?;
    let mut loc_vars = Vec::with_capacity(n);
    for _ in 0..n {
        let name = match c.string()? {
            Some(b) => String::from_utf8_lossy(&b).into_owned(),
            None => String::new(),
        };
        let start_pc = c.int()?;
        let end_pc = c.int()?;
        loc_vars.push(LocVar50 {
            name,
            start_pc,
            end_pc,
        });
    }

    let n = c.count("upvalue")?;
    if n != 0 && n != nups {
        return Err(LuaError::runtime(format!(
            "bad nupvalues in `{chunk_name}': read {n}; expected {nups}"
        )));
    }
    let mut upvalue_names = Vec::with_capacity(n);
    for _ in 0..n {
        upvalue_names.push(match c.string()? {
            Some(b) => String::from_utf8_lossy(&b).into_owned(),
            None => String::new(),
        });
    }

    let n = c.count("constant")?;
    let mut constants = Vec::with_capacity(n);
    for _ in 0..n {
        let kind = c.byte()?;
        let v = match kind {
            0 => Value::Nil,
            3 => Value::Number(c.number()?),
            4 => match c.string()? {
                Some(b) => Value::Str(Rc::new(b)),
                None => Value::Nil,
            },
            other => {
                return Err(LuaError::runtime(format!(
                    "bad constant type ({other}) in `{chunk_name}'"
                )))
            }
        };
        constants.push(v);
    }

    let n = c.count("nested function")?;
    let mut protos = Vec::with_capacity(n);
    for _ in 0..n {
        protos.push(Rc::new(load_function(c, chunk_name, Some(&source_name))?));
    }

    let n = c.count("instruction")?;
    let mut code = Vec::with_capacity(n);
    for _ in 0..n {
        code.push(c.word()?);
    }

    let proto = Proto50 {
        source_name,
        line_defined,
        nups,
        num_params,
        is_vararg,
        max_stack,
        line_info,
        loc_vars,
        upvalue_names,
        constants,
        protos,
        code,
    };
    check_code(&proto, chunk_name)?;
    Ok(proto)
}

/// The one structural check the format carries (`luaG_checkcode`): after every `OP_CLOSURE`
/// come as many `OP_GETUPVAL`/`OP_MOVE` capture instructions as the nested prototype has
/// upvalues, and the nested prototype index is in range. A chunk that fails would make the
/// executor read capture instructions that are not there, so it is refused at load time.
fn check_code(p: &Proto50, chunk_name: &str) -> R<()> {
    if !crate::bcexec50::valid_header_shape(p) {
        return Err(LuaError::runtime(format!(
            "bad code in `{chunk_name}': prototype declares more parameters than its stack"
        )));
    }
    for sub in &p.protos {
        check_code(sub, chunk_name)?;
    }
    let mut i = 0usize;
    while i < p.code.len() {
        let Some(word) = p.code.get(i).copied() else {
            break;
        };
        if crate::bcexec50::opcode(word) == crate::bcexec50::OP_CLOSURE {
            let bx = crate::bcexec50::arg_bx(word) as usize;
            let Some(sub) = p.protos.get(bx) else {
                return Err(LuaError::runtime(format!(
                    "bad code in `{chunk_name}': closure of an undefined nested function {bx}"
                )));
            };
            for j in 0..sub.nups {
                let Some(next) = p.code.get(i + 1 + j).copied() else {
                    return Err(LuaError::runtime(format!(
                        "bad code in `{chunk_name}': closure captures past the code"
                    )));
                };
                let op = crate::bcexec50::opcode(next);
                if op != crate::bcexec50::OP_GETUPVAL && op != crate::bcexec50::OP_MOVE {
                    return Err(LuaError::runtime(format!(
                        "bad code in `{chunk_name}': closure capture is not GETUPVAL or MOVE"
                    )));
                }
            }
            i += sub.nups;
        }
        i += 1;
    }
    Ok(())
}
