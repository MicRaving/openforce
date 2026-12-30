// SPDX-License-Identifier: GPL-3.0-or-later
//! The SpellForce 2 install as a read-only file tree, for the corpus tests.
//!
//! The installs are not one format. Gold 2.01 ships its data in PAK archives; Faith in
//! Destiny and Demons of the Past ship loose files. A script reaches a file by a
//! case-insensitive Windows path (`base\script\gds\GdsBase.lua`), so the mount lower-cases
//! the separator-normalised path and lets a later layer override an earlier one, in the
//! order the engine adds them: base archives (sorted by archive name, later archives
//! overriding earlier ones), then the loose installs in expansion order.
//!
//! The PAK layout (measured on `sf2_base01.pak`; every archive in the three installs opens
//! with it):
//!
//! ```text
//! +0 u32 magic 0x014B4150   +4 u32 directory offset
//! +8 u32 directory size     +12 u32 stored (zlib) directory size
//! directory = zlib stream of: u32 count, then count × { u32 name_len, name bytes, u32 start,
//!              u32 end }   (payloads are stored uncompressed at file offsets [start, end))
//! ```
//!
//! The inflater is a small raw-DEFLATE/zlib reader in this file: the crate has no zlib
//! dependency of its own, and a test must not add one for a directory listing.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

// ------------------------------------------------------------------------ zlib inflate

const MAX_DIRECTORY_BYTES: usize = 64 << 20;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CLEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct Bits<'a> {
    s: &'a [u8],
    i: usize,
    buf: u32,
    n: u32,
}

impl<'a> Bits<'a> {
    fn new(s: &'a [u8]) -> Self {
        Bits {
            s,
            i: 0,
            buf: 0,
            n: 0,
        }
    }

    fn bits(&mut self, want: u32) -> Option<u32> {
        if want == 0 {
            return Some(0);
        }
        while self.n < want {
            let b = *self.s.get(self.i)?;
            self.i += 1;
            self.buf |= u32::from(b) << self.n;
            self.n += 8;
        }
        let v = self.buf & ((1u32 << want) - 1);
        self.buf >>= want;
        self.n -= want;
        Some(v)
    }

    fn align(&mut self) {
        self.buf = 0;
        self.n = 0;
    }
}

struct Huff {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huff {
    fn new(lengths: &[u8]) -> Option<Huff> {
        let mut counts = [0u16; 16];
        for l in lengths {
            let slot = counts.get_mut(usize::from(*l))?;
            *slot += 1;
        }
        if let Some(zero) = counts.first_mut() {
            *zero = 0;
        }
        let mut offs = [0u16; 16];
        for len in 1..16 {
            let prev = *offs.get(len - 1)?;
            let c = *counts.get(len - 1)?;
            *offs.get_mut(len)? = prev + c;
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, len) in lengths.iter().copied().enumerate() {
            if len > 0 {
                let at = usize::from(*offs.get(usize::from(len))?);
                *symbols.get_mut(at)? = u16::try_from(sym).ok()?;
                *offs.get_mut(usize::from(len))? += 1;
            }
        }
        Some(Huff { counts, symbols })
    }

    fn decode(&self, b: &mut Bits) -> Option<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..16 {
            code |= i32::try_from(b.bits(1)?).ok()?;
            let count = i32::from(*self.counts.get(len)?);
            if code - first < count {
                let at = usize::try_from(index + (code - first)).ok()?;
                return self.symbols.get(at).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// A zlib stream (`78 9c` …) inflated with a raw-DEFLATE reader.
pub fn zlib_inflate(src: &[u8], limit: usize) -> Option<Vec<u8>> {
    let cmf = *src.first()?;
    let flg = *src.get(1)?;
    if cmf & 0x0f != 8 || (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 {
        return None;
    }
    if flg & 0x20 != 0 {
        return None; // a preset dictionary: not used by these archives
    }
    inflate_raw(src.get(2..)?, limit)
}

fn inflate_raw(src: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut b = Bits::new(src);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = b.bits(1)?;
        let kind = b.bits(2)?;
        match kind {
            0 => {
                b.align();
                let len = b.bits(16)?;
                let nlen = b.bits(16)?;
                if len != (!nlen & 0xffff) {
                    return None;
                }
                for _ in 0..len {
                    put(&mut out, b.bits(8)? as u8, limit)?;
                }
            }
            1 => {
                let mut lit_lengths = vec![8u8; 144];
                lit_lengths.extend(std::iter::repeat_n(9u8, 112));
                lit_lengths.extend(std::iter::repeat_n(7u8, 24));
                lit_lengths.extend(std::iter::repeat_n(8u8, 8));
                let lit = Huff::new(&lit_lengths)?;
                let dist = Huff::new(&[5u8; 32])?;
                codes(&mut b, &mut out, &lit, &dist, limit)?;
            }
            2 => {
                let nlit = usize::try_from(b.bits(5)?).ok()? + 257;
                let ndist = usize::try_from(b.bits(5)?).ok()? + 1;
                let nclen = usize::try_from(b.bits(4)?).ok()? + 4;
                let mut clen = [0u8; 19];
                for slot in CLEN_ORDER.iter().copied().take(nclen) {
                    *clen.get_mut(slot)? = u8::try_from(b.bits(3)?).ok()?;
                }
                let clh = Huff::new(&clen)?;
                let total = nlit.checked_add(ndist)?;
                let mut lengths: Vec<u8> = Vec::with_capacity(total);
                while lengths.len() < total {
                    let sym = clh.decode(&mut b)?;
                    match sym {
                        0..=15 => lengths.push(sym as u8),
                        16 => {
                            let prev = *lengths.last()?;
                            let n = usize::try_from(b.bits(2)?).ok()? + 3;
                            for _ in 0..n {
                                lengths.push(prev);
                            }
                        }
                        17 => {
                            let n = usize::try_from(b.bits(3)?).ok()? + 3;
                            lengths.extend(std::iter::repeat_n(0u8, n));
                        }
                        18 => {
                            let n = usize::try_from(b.bits(7)?).ok()? + 11;
                            lengths.extend(std::iter::repeat_n(0u8, n));
                        }
                        _ => return None,
                    }
                }
                lengths.truncate(total);
                let lit = Huff::new(lengths.get(..nlit)?)?;
                let dist = Huff::new(lengths.get(nlit..)?)?;
                codes(&mut b, &mut out, &lit, &dist, limit)?;
            }
            _ => return None,
        }
        if last == 1 {
            break;
        }
    }
    Some(out)
}

fn put(out: &mut Vec<u8>, byte: u8, limit: usize) -> Option<()> {
    if out.len() >= limit {
        return None;
    }
    out.push(byte);
    Some(())
}

fn codes(b: &mut Bits, out: &mut Vec<u8>, lit: &Huff, dist: &Huff, limit: usize) -> Option<()> {
    loop {
        let sym = lit.decode(b)?;
        match sym {
            0..=255 => put(out, sym as u8, limit)?,
            256 => return Some(()),
            257..=285 => {
                let i = usize::from(sym - 257);
                let len = usize::from(*LEN_BASE.get(i)?) + b.bits(*LEN_EXTRA.get(i)?)? as usize;
                let dsym = usize::from(dist.decode(b)?);
                if dsym >= 30 {
                    return None;
                }
                let d =
                    usize::from(*DIST_BASE.get(dsym)?) + b.bits(*DIST_EXTRA.get(dsym)?)? as usize;
                if d == 0 || d > out.len() {
                    return None;
                }
                for _ in 0..len {
                    let byte = *out.get(out.len() - d)?;
                    put(out, byte, limit)?;
                }
            }
            _ => return None,
        }
    }
}

// --------------------------------------------------------------------------- PAK archive

const PAK_MAGIC: u32 = 0x014B_4150;

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    let mut arr = [0u8; 4];
    for (dst, src) in arr.iter_mut().zip(four.iter()) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(arr))
}

/// One archive: its directory in memory, its payloads read on demand.
pub struct Archive {
    pub name: String,
    file: File,
    entries: BTreeMap<String, (u64, u64)>,
}

impl Archive {
    pub fn open(path: &Path) -> Option<Archive> {
        let mut file = File::open(path).ok()?;
        let mut head = [0u8; 16];
        file.read_exact(&mut head).ok()?;
        if le32(&head, 0)? != PAK_MAGIC {
            return None;
        }
        let dir_offset = u64::from(le32(&head, 4)?);
        let dir_size = le32(&head, 8)?;
        let stored_size = le32(&head, 12)?;
        if usize::try_from(dir_size).ok()? > MAX_DIRECTORY_BYTES {
            return None;
        }
        let mut stored = vec![0u8; usize::try_from(stored_size).ok()?];
        file.seek(SeekFrom::Start(dir_offset)).ok()?;
        file.read_exact(&mut stored).ok()?;
        let raw = zlib_inflate(&stored, MAX_DIRECTORY_BYTES)?;
        if raw.len() != usize::try_from(dir_size).ok()? {
            return None;
        }
        let count = usize::try_from(le32(&raw, 0)?).ok()?;
        let mut entries = BTreeMap::new();
        let mut at = 4usize;
        for _ in 0..count {
            let name_len = usize::try_from(le32(&raw, at)?).ok()?;
            at = at.checked_add(4)?;
            let name = raw.get(at..at.checked_add(name_len)?)?;
            at = at.checked_add(name_len)?;
            let start = u64::from(le32(&raw, at)?);
            let end = u64::from(le32(&raw, at + 4)?);
            at = at.checked_add(8)?;
            let key = normalise(std::str::from_utf8(name).ok()?);
            entries.insert(key, (start, end));
        }
        Some(Archive {
            name: path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("?")
                .to_string(),
            file,
            entries,
        })
    }

    fn payload(&mut self, start: u64, end: u64) -> Option<Vec<u8>> {
        if end < start || end - start > (64 << 20) {
            return None;
        }
        let mut buf = vec![0u8; usize::try_from(end - start).ok()?];
        self.file.seek(SeekFrom::Start(start)).ok()?;
        self.file.read_exact(&mut buf).ok()?;
        Some(buf)
    }
}

/// The spelling a script uses, as a lookup key: backslashes, lower case.
pub fn normalise(path: &str) -> String {
    let mut s = path.replace('/', "\\");
    while let Some(rest) = s.strip_prefix(".\\") {
        s = rest.to_string();
    }
    s.to_ascii_lowercase()
}

/// A precompiled chunk: every Lua version signs one with `\x1bLua` followed by its format
/// letter (`LuaP` is 5.0's, `Lua@` 4.0's, `LuaQ` 5.1's). The 5.0 front end has no undumper.
pub fn is_bytecode(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x1bLua")
}

/// A layered read-only view of one install (archives first, then its loose files).
pub struct Mount {
    pub archives: Vec<Archive>,
    loose: BTreeMap<String, PathBuf>,
}

impl Mount {
    /// Mount `root`: every `*.pak` under `<root>\base\pak` (and any `addon*\pak`), archives
    /// in name order so a later one overrides an earlier one, plus every file under the
    /// root as a loose entry. Missing directories are simply absent.
    pub fn open(root: &Path) -> Mount {
        let mut pak_paths: Vec<PathBuf> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(root) {
            for entry in entries.flatten() {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let paks = dir.join("pak");
                let Ok(files) = std::fs::read_dir(&paks) else {
                    continue;
                };
                for f in files.flatten() {
                    let path = f.path();
                    if path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("pak"))
                        .unwrap_or(false)
                    {
                        pak_paths.push(path);
                    }
                }
            }
        }
        pak_paths.sort();
        let archives: Vec<Archive> = pak_paths.iter().filter_map(|p| Archive::open(p)).collect();
        let mut loose = BTreeMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(rel) = path.strip_prefix(root) {
                    let key = normalise(&rel.to_string_lossy());
                    loose.insert(key, path);
                }
            }
        }
        Mount { archives, loose }
    }

    /// The bytes of `path`, as the engine would read them.
    pub fn get(&mut self, path: &str) -> Option<Vec<u8>> {
        let key = normalise(path);
        for archive in self.archives.iter_mut().rev() {
            if let Some((start, end)) = archive.entries.get(&key).copied() {
                return archive.payload(start, end);
            }
        }
        let file = self.loose.get(&key)?;
        std::fs::read(file).ok()
    }

    /// Does the mount hold `path`?
    pub fn has(&self, path: &str) -> bool {
        let key = normalise(path);
        self.loose.contains_key(&key) || self.archives.iter().any(|a| a.entries.contains_key(&key))
    }

    /// Every path in every layer, once, in sorted order.
    pub fn names(&self) -> Vec<String> {
        let mut all: std::collections::BTreeSet<String> = self.loose.keys().cloned().collect();
        for archive in &self.archives {
            all.extend(archive.entries.keys().cloned());
        }
        all.into_iter().collect()
    }
}

/// The three installs, layered in expansion order. `SPELLFORCE2_INSTALL` names the Gold
/// root; `SPELLFORCE2_FID` and `SPELLFORCE2_DOTP` override the sibling paths.
pub struct Installs {
    pub gold: PathBuf,
    pub fid: Option<PathBuf>,
    pub dotp: Option<PathBuf>,
}

impl Installs {
    pub fn from_env() -> Option<Installs> {
        let gold = std::env::var_os("SPELLFORCE2_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())?;
        let sibling = |env: &str| -> Option<PathBuf> {
            std::env::var_os(env)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
        };
        let fid = sibling("SPELLFORCE2_FID");
        let dotp = sibling("SPELLFORCE2_DOTP");
        let parent = gold.parent().map(Path::to_path_buf);
        Some(Installs {
            fid: fid
                .or_else(|| {
                    parent
                        .as_deref()
                        .map(|p| p.join("SpellForce 2 - Faith in Destiny"))
                })
                .filter(|p| p.is_dir()),
            dotp: dotp
                .or_else(|| {
                    parent
                        .as_deref()
                        .map(|p| p.join("SpellForce 2 - Demons of the Past"))
                })
                .filter(|p| p.is_dir()),
            gold,
        })
    }

    /// Gold, then Faith in Destiny, then Demons of the Past: later layers override.
    pub fn mount(&self) -> Vec<Mount> {
        let mut out = vec![Mount::open(&self.gold)];
        if let Some(p) = &self.fid {
            out.push(Mount::open(p));
        }
        if let Some(p) = &self.dotp {
            out.push(Mount::open(p));
        }
        out
    }
}

/// A layered lookup across mounts: the first mount that has the path wins when searched in
/// reverse (the newest layer), matching the engine's addon order.
pub fn layered_get(mounts: &mut [Mount], path: &str) -> Option<Vec<u8>> {
    for mount in mounts.iter_mut().rev() {
        if mount.has(path) {
            return mount.get(path);
        }
    }
    None
}

// ------------------------------------------------------------------ the recording host

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use sf_lua::ast55::{Chunk, Expr, Stat};
use sf_lua::value::LuaFn;
use sf_lua::{State, Value};

/// An engine function: records the call and answers `0`. A number is the least surprising
/// stand-in: it concatenates, compares and does arithmetic, and it is truthy in Lua 5.0, so
/// `if SomeEngineCheck() then` takes the branch a real answer would take. A script that only
/// calls engine functions as statements never looks at it; one that stores the result (the
/// GDS conditions do) gets an opaque, deterministic value.
pub struct Stub {
    name: String,
    calls: Rc<RefCell<BTreeMap<String, usize>>>,
}

impl LuaFn for Stub {
    fn call(&self, _st: &mut State, _args: &[Value]) -> sf_lua::R<Vec<Value>> {
        *self
            .calls
            .borrow_mut()
            .entry(self.name.clone())
            .or_insert(0) += 1;
        Ok(vec![Value::Number(0.0)])
    }
    fn raw_values(&self) -> bool {
        true
    }
}

/// `__index` of the `ScriptMain` stand-in: any method is an engine call answering `0`.
struct ScriptMainMethod {
    calls: Rc<RefCell<BTreeMap<String, usize>>>,
}

impl LuaFn for ScriptMainMethod {
    fn call(&self, _st: &mut State, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        // `ScriptMain:Method(...)` passes the table first; the field name is not recorded
        // (`__index` does not see it), so the log says `ScriptMain.<method>` is not
        // distinguishable - one entry for the object is enough.
        let _ = args;
        *self
            .calls
            .borrow_mut()
            .entry("ScriptMain.<method>".to_string())
            .or_insert(0) += 1;
        Ok(vec![Value::Number(0.0)])
    }
    fn raw_values(&self) -> bool {
        true
    }
}

/// `__index` of the `ScriptMain` stand-in: a method call, not a value read.
struct ScriptMainIndex {
    calls: Rc<RefCell<BTreeMap<String, usize>>>,
}

impl LuaFn for ScriptMainIndex {
    fn call(&self, _st: &mut State, _args: &[Value]) -> sf_lua::R<Vec<Value>> {
        Ok(vec![Value::Function(Rc::new(ScriptMainMethod {
            calls: Rc::clone(&self.calls),
        }))])
    }
    fn raw_values(&self) -> bool {
        true
    }
}

/// What a program does with a global it does not define: calls it, indexes it as a table, or
/// reads it as a value (a flag such as `DEBUG`, which must stay nil).
#[derive(Default, Debug, Clone)]
pub struct Scan {
    pub called: BTreeSet<String>,
    pub indexed: BTreeSet<String>,
    pub assigned: BTreeSet<String>,
}

/// The globals a parsed source chunk calls, indexes and assigns.
pub fn source_globals(chunk: &Chunk) -> Scan {
    let mut scan = Scan::default();
    walk_block(&chunk.main.body, &mut scan);
    scan
}

/// The same, read from a precompiled chunk: `GETGLOBAL` names are the reads, and the next
/// use of the register tells a call from an index from a plain value read.
pub fn chunk_globals(proto: &sf_lua::Proto50) -> Scan {
    let mut scan = Scan::default();
    walk_proto(proto, &mut scan);
    scan
}

fn walk_proto(proto: &sf_lua::Proto50, scan: &mut Scan) {
    let code = &proto.code;
    for (i, w) in code.iter().enumerate() {
        let op = sf_lua::bcexec50::opcode(*w);
        if op != sf_lua::bcexec50::OP_GETGLOBAL && op != sf_lua::bcexec50::OP_SETGLOBAL {
            continue;
        }
        let Some(Value::Str(s)) = proto.constants.get(sf_lua::bcexec50::arg_bx(*w) as usize) else {
            continue;
        };
        let name = String::from_utf8_lossy(s).into_owned();
        if op == sf_lua::bcexec50::OP_SETGLOBAL {
            scan.assigned.insert(name);
            continue;
        }
        // 5.0 compiles `f(...)` as GETGLOBAL A; …; CALL A and `t.k` as GETGLOBAL A; …;
        // GETTABLE …A…, so the first use of the register tells which this is.
        match first_use(code, i, sf_lua::bcexec50::arg_a(*w)) {
            Use::Called => {
                scan.called.insert(name);
            }
            Use::Indexed => {
                scan.indexed.insert(name);
            }
            Use::Value => {}
        }
    }
    for sub in &proto.protos {
        walk_proto(sub, scan);
    }
}

/// How the value loaded into a register is first used.
enum Use {
    Called,
    Indexed,
    Value,
}

/// Scan forward from `at` until the register is used or overwritten.
fn first_use(code: &[u32], at: usize, a: usize) -> Use {
    for w in code.iter().skip(at + 1) {
        let op = sf_lua::bcexec50::opcode(*w);
        if op == sf_lua::bcexec50::OP_CALL || op == sf_lua::bcexec50::OP_TAILCALL {
            if sf_lua::bcexec50::arg_a(*w) == a {
                return Use::Called;
            }
            continue;
        }
        if (op == sf_lua::bcexec50::OP_GETTABLE || op == sf_lua::bcexec50::OP_SELF)
            && sf_lua::bcexec50::arg_b(*w) == a
        {
            return Use::Indexed;
        }
        if op == sf_lua::bcexec50::OP_JMP || op == sf_lua::bcexec50::OP_RETURN {
            return Use::Value;
        }
        if instruction_writes(*w, a) {
            return Use::Value;
        }
    }
    Use::Value
}

/// Does this instruction store into register `a`?
fn instruction_writes(w: u32, a: usize) -> bool {
    use sf_lua::bcexec50 as bc;
    let ra = bc::arg_a(w);
    match bc::opcode(w) {
        bc::OP_LOADNIL => a >= ra && a <= bc::arg_b(w),
        bc::OP_SELF => a == ra || a == ra + 1,
        bc::OP_TFORLOOP => a >= ra + 2 && a <= ra + 2 + bc::arg_c(w),
        bc::OP_LOADK
        | bc::OP_LOADBOOL
        | bc::OP_GETUPVAL
        | bc::OP_GETGLOBAL
        | bc::OP_GETTABLE
        | bc::OP_NEWTABLE
        | bc::OP_ADD
        | bc::OP_SUB
        | bc::OP_MUL
        | bc::OP_DIV
        | bc::OP_POW
        | bc::OP_UNM
        | bc::OP_NOT
        | bc::OP_CONCAT
        | bc::OP_FORLOOP
        | bc::OP_CLOSURE
        | bc::OP_MOVE => a == ra,
        _ => false,
    }
}

fn walk_block(block: &[Stat], scan: &mut Scan) {
    for stat in block {
        match stat {
            Stat::Call(e) => walk_expr(e, scan),
            Stat::Assign(targets, values) => {
                for t in targets {
                    if let Expr::Name(n) = t {
                        scan.assigned.insert(n.clone());
                    }
                    walk_expr(t, scan);
                }
                for v in values {
                    walk_expr(v, scan);
                }
            }
            Stat::Local(names, values) => {
                for (n, _) in names {
                    scan.assigned.insert(n.clone());
                }
                for v in values {
                    walk_expr(v, scan);
                }
            }
            Stat::LocalFunction(n, f) => {
                scan.assigned.insert(n.clone());
                walk_block(&f.body, scan);
            }
            Stat::Do(b) => walk_block(b, scan),
            Stat::While(c, b) | Stat::Repeat(b, c) => {
                walk_expr(c, scan);
                walk_block(b, scan);
            }
            Stat::If(arms, other) => {
                for (c, b) in arms {
                    walk_expr(c, scan);
                    walk_block(b, scan);
                }
                if let Some(b) = other {
                    walk_block(b, scan);
                }
            }
            Stat::NumFor(n, a, b, c, body) => {
                scan.assigned.insert(n.clone());
                walk_expr(a, scan);
                walk_expr(b, scan);
                if let Some(c) = c {
                    walk_expr(c, scan);
                }
                walk_block(body, scan);
            }
            Stat::GenFor(names, es, body, _) => {
                for n in names {
                    scan.assigned.insert(n.clone());
                }
                for e in es {
                    walk_expr(e, scan);
                }
                walk_block(body, scan);
            }
            Stat::Return(es) => {
                for e in es {
                    walk_expr(e, scan);
                }
            }
            Stat::GlobalDecl(names, es) => {
                for n in names {
                    scan.assigned.insert(n.clone());
                }
                for e in es {
                    walk_expr(e, scan);
                }
            }
            Stat::Break | Stat::Goto(_) | Stat::Label(..) => {}
        }
    }
}

fn walk_expr(e: &Expr, scan: &mut Scan) {
    match e {
        Expr::Call(callee, args, _) => {
            if let Expr::Name(n) = callee.as_ref() {
                scan.called.insert(n.clone());
            }
            walk_expr(callee, scan);
            for a in args {
                walk_expr(a, scan);
            }
        }
        Expr::Method(o, _, args, _) => {
            walk_expr(o, scan);
            for a in args {
                walk_expr(a, scan);
            }
        }
        Expr::Index(o, k) => {
            // `Item.Misc.X`: a global read as a table, which the host stands in for with a
            // permissive table rather than a function.
            if let Expr::Name(n) = o.as_ref() {
                scan.indexed.insert(n.clone());
            }
            walk_expr(o, scan);
            walk_expr(k, scan);
        }
        Expr::Bin(_, a, b, _) => {
            walk_expr(a, scan);
            walk_expr(b, scan);
        }
        Expr::Un(_, a, _) => walk_expr(a, scan),
        Expr::Paren(inner) => walk_expr(inner, scan),
        Expr::Function(f) => walk_block(&f.body, scan),
        Expr::Table(fields) => {
            for f in fields {
                match f {
                    sf_lua::ast55::Field::Pos(v) => walk_expr(v, scan),
                    sf_lua::ast55::Field::Keyed(k, v) => {
                        walk_expr(k, scan);
                        walk_expr(v, scan);
                    }
                }
            }
        }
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

/// The engine globals a program needs the host to stand in for: everything it calls that it
/// does not define itself.
pub fn engine_stub_names(scan: &Scan) -> BTreeSet<String> {
    scan.called.difference(&scan.assigned).cloned().collect()
}

/// Every global as (name, type) pairs, sorted: what "the same shape" means when comparing
/// two ways of running one program.
pub fn global_shape(st: &State) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = st
        .globals()
        .borrow()
        .pairs()
        .into_iter()
        .filter_map(|(k, v)| match k {
            Value::Str(s) => Some((String::from_utf8_lossy(&s).into_owned(), v.type_name())),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

/// `__index` of a namespace stand-in: every field is another namespace, so
/// `Item.Misc.SomeKnopf` reads as an opaque value instead of failing.
struct NamespaceIndex;

impl LuaFn for NamespaceIndex {
    fn call(&self, _st: &mut State, _args: &[Value]) -> sf_lua::R<Vec<Value>> {
        Ok(vec![namespace_value()])
    }
    fn raw_values(&self) -> bool {
        true
    }
}

/// A table that answers any index with another namespace stand-in: the host's stand-in for
/// an engine namespace global (`Item`, `Effect`, ...).
pub fn namespace_value() -> Value {
    let t = sf_lua::Table::shared();
    let mt = sf_lua::Table::shared();
    let _ = mt.borrow_mut().raw_set(
        Value::str("__index"),
        Value::Function(Rc::new(NamespaceIndex)),
    );
    t.borrow_mut().set_metatable(Some(mt));
    Value::Table(t)
}

/// A state whose engine globals are recording no-ops and whose `dofile` reads the installs.
pub struct RecordingHost {
    pub mounts: Rc<RefCell<Vec<Mount>>>,
    pub calls: Rc<RefCell<BTreeMap<String, usize>>>,
    pub reads: Rc<RefCell<usize>>,
}

impl RecordingHost {
    pub fn new(installs: &Installs) -> RecordingHost {
        RecordingHost::with_mounts(Rc::new(RefCell::new(installs.mount())))
    }

    /// Share one set of mounts between several runs: building them reads every archive's
    /// directory and walks every loose file, which is not worth repeating per chunk.
    pub fn with_mounts(mounts: Rc<RefCell<Vec<Mount>>>) -> RecordingHost {
        RecordingHost {
            mounts,
            calls: Rc::new(RefCell::new(BTreeMap::new())),
            reads: Rc::new(RefCell::new(0)),
        }
    }

    /// A fresh state with the 4.0 globals installed, the engine stand-ins the scan asks for
    /// and a file reader over the install layers (a precompiled base file falls back to a
    /// source copy from a lower layer, which is how DotP's `tool_lua5.lua` gets its source).
    pub fn state(&self, scan: &Scan) -> State {
        let mut st = State::new();
        sf_lua::install(&mut st);
        // The 5.0 library overlay is installed on the first run; create it now so "already
        // provided" below sees `table`, `string`, `dofile`, ... too.
        let ov = sf_lua::stdlib50::overlay50(&mut st);
        {
            let mounts = Rc::clone(&self.mounts);
            let reads = Rc::clone(&self.reads);
            sf_lua::set_file_reader(&mut st, move |path| {
                *reads.borrow_mut() += 1;
                read_layered(&mut mounts.borrow_mut(), path)
            });
        }
        for name in engine_stub_names(scan) {
            if std_provides(&st, &ov, &name) {
                continue;
            }
            st.set_global(
                &name,
                Value::Function(Rc::new(Stub {
                    name: name.clone(),
                    calls: Rc::clone(&self.calls),
                })),
            );
        }
        for name in scan.indexed.difference(&scan.assigned) {
            if scan.called.contains(name) || std_provides(&st, &ov, name) {
                continue;
            }
            // `ScriptMain` is the engine's script object: its fields are methods that answer
            // a value (`ScriptMain:GdRandom(a, b)`, `ScriptMain:ShowMessage(...)`), not a
            // namespace of values.
            if name == "ScriptMain" {
                let t = sf_lua::Table::shared();
                let mt = sf_lua::Table::shared();
                let _ = mt.borrow_mut().raw_set(
                    Value::str("__index"),
                    Value::Function(Rc::new(ScriptMainIndex {
                        calls: Rc::clone(&self.calls),
                    })),
                );
                t.borrow_mut().set_metatable(Some(mt));
                st.set_global(name, Value::Table(t));
                continue;
            }
            st.set_global(name, namespace_value());
        }
        st
    }
}

/// Does the VM already provide this global (the 4.0 library or the 5.0 overlay)?
fn std_provides(st: &State, ov: &Rc<RefCell<sf_lua::Table>>, name: &str) -> bool {
    !st.get_global(name).is_nil() || !ov.borrow().raw_get(&Value::str(name)).is_nil()
}

/// The bytes of `path` from the layered installs, preferring source over a precompiled
/// chunk when a lower layer has the source.
pub fn read_layered(mounts: &mut [Mount], path: &str) -> Option<Vec<u8>> {
    let bytes = layered_get(mounts, path)?;
    if !is_bytecode(&bytes) {
        return Some(bytes);
    }
    match mounts.first_mut() {
        Some(base) => match base.get(path) {
            Some(src) if !is_bytecode(&src) => Some(src),
            _ => Some(bytes),
        },
        None => Some(bytes),
    }
}
