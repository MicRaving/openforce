// SPDX-License-Identifier: GPL-3.0-or-later
//! The compiled-chunk reader: Lua 4.0's `luaU_dump` format, as the retail PAKs carry it.
//!
//! Retail does not ship the gameplay scripts as text: the install's PAK archives hold
//! precompiled chunks (WP-06 T6.6; ledger WPF-7). The format is self-describing in its
//! header - signature, version, byte order, then the sizes the dumping build used - which
//! is why a 64-bit reader refuses the retail files (they record `size_t` 4) and why this
//! reader must honour the recorded sizes rather than assume the host's.
//!
//! The field list below was taken from the pinned upstream `lundump.c`/`lundump.h` and
//! re-verified against sampled PAK entries (`crates/sf-lua/examples/bytecode_census.rs`,
//! `examples/t66_compare.rs`): `1b 'L' 'u' 'a'`, version `0x40`, byte-order flag `01`,
//! `int`/`size_t`/`Instruction` of 4 bytes, `SIZE_INSTRUCTION` 32, `SIZE_OP` 6, `SIZE_B` 9,
//! `Number` 8, then the test value `3.14159265358979323846e8`.

use std::rc::Rc;

use crate::error::{LuaError, R};

/// The chunk signature every binary chunk starts with: `ESC` and the bytes `Lua`.
pub const SIGNATURE: [u8; 4] = [0x1b, b'L', b'u', b'a'];
/// The dump version this reader accepts: the 4.0 format change tag.
pub const VERSION: u8 = 0x40;
/// The dump's shape probe: a fraction-rich multiple of pi, so a wrong float format shows.
/// The reference spells it `3.14159265358979323846E8` (`TEST_NUMBER`); the trailing digits
/// do not survive a `double`, and the reader compares the integer part, as the reference
/// does ("disregard errors in last bit of fraction").
const TEST_NUMBER: f64 = 3.141_592_653_589_793_4e8;
/// One local variable of a proto, as a dump records it.
#[derive(Clone, Debug)]
pub struct LocVar {
    pub name: Option<Vec<u8>>,
    pub start_pc: i32,
    pub end_pc: i32,
}

/// One dumped function: its constants, nested protos, and instruction words.
#[derive(Clone, Debug)]
pub struct BcProto {
    /// The chunk it was compiled from; `=(none)` for a stripped dump.
    pub source: Option<Vec<u8>>,
    /// `source` as the traceback spells it: made once at the load, so a call frame can share it
    /// instead of converting the bytes on every call (scripts-r70 review).
    pub source_name: Rc<str>,
    /// The line the function's body starts at.
    pub line_defined: i32,
    pub num_params: i32,
    pub is_vararg: bool,
    pub max_stack: i32,
    pub loc_vars: Vec<LocVar>,
    pub line_info: Vec<i32>,
    /// String constants; a slot can be absent (`NULL` in the dump).
    pub kstr: Vec<Option<Vec<u8>>>,
    /// `kstr` as string values, made once at the load (perf-r68): a push of a constant shares
    /// one string instead of copying its bytes into a new one on every execution. `Nil` for an
    /// absent slot, as the executor's push of one always was.
    pub kvalues: Vec<crate::value::Value>,
    /// `kstr` as the globals table's keys: the name as the global get/set paths spell it (the
    /// bytes read as UTF-8, lossily, the empty name for an absent slot), made once at the load.
    pub kglobals: Vec<crate::value::Value>,
    pub knum: Vec<f64>,
    pub kproto: Vec<BcProto>,
    pub code: Vec<u32>,
}

impl BcProto {
    /// The opcode of one instruction word (the low six bits).
    pub fn opcode(&self, at: usize) -> Option<u32> {
        self.code.get(at).map(|w| w & 0x3f)
    }

    /// How many instructions the proto holds.
    pub fn len(&self) -> usize {
        self.code.len()
    }

    /// Whether this proto has no instructions (only possible for a malformed dump, since a
    /// real one always ends in `OP_END`).
    pub fn is_empty(&self) -> bool {
        self.code.is_empty()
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
    fn new(name: &str, bytes: &'a [u8]) -> Cursor<'a> {
        Cursor {
            bytes,
            at: 0,
            swap: false,
            name: name.to_string(),
        }
    }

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

    /// A `size_t` as the dumping build wrote it: four bytes, in the file's order.
    fn word(&mut self) -> R<u32> {
        let raw = self.take(4)?;
        let mut b = [0u8; 4];
        b.copy_from_slice(raw);
        if self.swap {
            b.reverse();
        }
        Ok(u32::from_le_bytes(b))
    }

    fn int(&mut self) -> R<i32> {
        Ok(self.word()? as i32)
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

    /// A count read from the dump, refused when it cannot possibly be satisfied by the
    /// bytes that remain (each item occupies at least one byte). This is the bound that
    /// keeps a malformed or truncated chunk from asking for a huge allocation.
    fn count(&mut self, what: &str) -> R<usize> {
        let n = self.word()?;
        let remaining = self.bytes.len().saturating_sub(self.at);
        if n as usize > remaining {
            return Err(LuaError::runtime(format!(
                "unexpected end of file in `{}' ({what} count {n} exceeds {} bytes left)",
                self.name, remaining
            )));
        }
        Ok(n as usize)
    }

    /// A length-prefixed byte string; a zero length is the dump's `NULL`.
    fn string(&mut self) -> R<Option<Vec<u8>>> {
        let size = self.word()? as usize;
        if size == 0 {
            return Ok(None);
        }
        let raw = self.take(size)?;
        // The dumper stores the terminating '\0'; the reference drops it.
        let body = match raw.split_last() {
            Some((0, head)) => head.to_vec(),
            _ => raw.to_vec(),
        };
        Ok(Some(body))
    }
}

/// Read one compiled chunk. `chunk_name` is what error messages name.
pub fn undump(chunk_name: &str, bytes: &[u8]) -> R<BcProto> {
    let mut c = Cursor::new(chunk_name, bytes);
    if c.take(SIGNATURE.len())? != SIGNATURE {
        return Err(LuaError::runtime(format!(
            "bad signature in `{chunk_name}'"
        )));
    }
    let version = c.byte()?;
    if version > VERSION {
        return Err(LuaError::runtime(format!(
            "`{chunk_name}' too new:\n  read version {}.{}; expected at most 4.0",
            version / 16,
            version % 16
        )));
    }
    if version < VERSION {
        return Err(LuaError::runtime(format!(
            "`{chunk_name}' too old:\n  read version {}.{}; expected at least 4.0",
            version / 16,
            version % 16
        )));
    }
    let endian = c.byte()?;
    // 1 is the little-endian host the retail dump was written on; a dump from a
    // big-endian build is readable too, by swapping every multi-byte field.
    c.swap = endian != 1;
    let expected = [
        ("int", 4u32),
        ("size_t", 4),
        ("Instruction", 4),
        ("SIZE_INSTRUCTION", 32),
        ("SIZE_OP", 6),
        ("SIZE_B", 9),
        ("Number", 8),
    ];
    for (what, want) in expected {
        let got = c.byte()? as u32;
        if got != want {
            return Err(LuaError::runtime(format!(
                "virtual machine mismatch in `{chunk_name}':\n  {what} is {want} but read {got}"
            )));
        }
    }
    let probe = c.number()?;
    if (probe as i64) != (TEST_NUMBER as i64) {
        return Err(LuaError::runtime(format!(
            "unknown number format in `{chunk_name}'"
        )));
    }
    let proto = load_function(&mut c)?;
    if c.at != bytes.len() {
        return Err(LuaError::runtime(format!(
            "`{chunk_name}' apparently contains more than one chunk"
        )));
    }
    Ok(proto)
}

fn load_function(c: &mut Cursor) -> R<BcProto> {
    let source = c.string()?;
    let line_defined = c.int()?;
    let num_params = c.int()?;
    let is_vararg = c.byte()? != 0;
    let max_stack = c.int()?;

    let n = c.count("local")?;
    let mut loc_vars = Vec::with_capacity(n);
    for _ in 0..n {
        let name = c.string()?;
        let start_pc = c.int()?;
        let end_pc = c.int()?;
        loc_vars.push(LocVar {
            name,
            start_pc,
            end_pc,
        });
    }

    let n = c.count("line")?;
    let mut line_info = Vec::with_capacity(n);
    for _ in 0..n {
        line_info.push(c.int()?);
    }

    let n = c.count("string constant")?;
    let mut kstr = Vec::with_capacity(n);
    for _ in 0..n {
        kstr.push(c.string()?);
    }

    let n = c.count("number constant")?;
    let mut knum = Vec::with_capacity(n);
    for _ in 0..n {
        knum.push(c.number()?);
    }

    let n = c.count("nested function")?;
    let mut kproto = Vec::with_capacity(n);
    for _ in 0..n {
        kproto.push(load_function(c)?);
    }

    let n = c.count("instruction")?;
    let mut code = Vec::with_capacity(n);
    for _ in 0..n {
        code.push(c.word()?);
    }
    // The reference refuses a chunk whose code does not end in `OP_END`, and so must we:
    // it is the only structural check the format carries.
    if code.last().map(|w| w & 0x3f) != Some(crate::bcexec::OP_END) {
        return Err(LuaError::runtime(format!("bad code in `{}'", c.name)));
    }

    let kvalues = kstr
        .iter()
        .map(|s| match s {
            Some(bytes) => crate::value::Value::Str(Rc::new(bytes.clone())),
            None => crate::value::Value::Nil,
        })
        .collect();
    let kglobals = kstr
        .iter()
        .map(|s| match s {
            Some(bytes) => crate::value::Value::str(&String::from_utf8_lossy(bytes)),
            None => crate::value::Value::str(""),
        })
        .collect();
    Ok(BcProto {
        source_name: Rc::from(match &source {
            Some(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            None => String::new(),
        }),
        source,
        line_defined,
        num_params,
        is_vararg,
        max_stack,
        loc_vars,
        line_info,
        kstr,
        kvalues,
        kglobals,
        knum,
        kproto,
        code,
    })
}

/// Turn a loaded proto into a callable value. The chunk has no upvalues, which is what
/// makes it a chunk rather than a nested function.
pub fn chunk_value(proto: BcProto) -> crate::value::Value {
    crate::value::Value::Function(Rc::new(crate::bcexec::BcClosure {
        proto: Rc::new(proto),
        ups: Vec::new(),
    }))
}
