// SPDX-License-Identifier: GPL-3.0-or-later
//! Values: the five Lua 4.0 types, byte strings, tables, and the function boundary.
//!
//! Lua 4.0's types are `nil`, `number` (always a C `double`), `string` (byte string,
//! embedded zeros allowed), `table`, `function` and `userdata` (`src/lobject.h` of the
//! pinned `lua-4.0.tar.gz`). **There is no boolean type**: nil is the only false value and
//! the logical operators "consider nil as false and anything else as true" (§4.5.4). The
//! reserved-word list of §4.1 has no `true`/`false`, and the engine's tolua registry
//! (`knowledge/payloads/evidence/out/tolua_api.json`) has no such entry either — the
//! corpus defines `TRUE`/`FALSE`/`WAHR`/`FALSCH` itself as *numbers* in
//! `GdsDefines.lua`. A boolean value here would change `type(TRUE)` from "number" to
//! something else, so there is none.
//!
//! Strings are immutable and compared by content. Tables carry an integer *tag* whose
//! tag methods hold the 4.0 extensibility events: the 5.x spelling of `__index` is the
//! `index` event here, with `gettable`/`settable` as its siblings.
//!
//! Tables keep their cells in insertion order. The 4.0 manual leaves the order of `next`
//! unspecified ("The order in which the indices are enumerated is not specified"), so
//! insertion order is a deliberate, reproducible choice of this runtime rather than a
//! claim about the reference's hash buckets.

use std::any::Any;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::num::format_number;
use crate::vm::State;

/// A Lua byte string. May contain embedded zeros; its length is the byte length.
pub type LuaString = Rc<Vec<u8>>;

/// Build a string from a Rust `&str` (ASCII/UTF-8 contents only).
pub fn lstr(s: &str) -> LuaString {
    Rc::new(s.as_bytes().to_vec())
}

/// Tag: the integer identity whose tag methods carry the 4.0 events. Tag 0 is the
/// default tag every fresh table and userdata carries.
pub type Tag = i64;

/// A tagged event the reference dispatches on (`src/ltm.c`, `ORDER TM`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Gettable,
    Settable,
    Index,
    Getglobal,
    Setglobal,
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Unm,
    Lt,
    Concat,
    Gc,
    Function,
}

impl Event {
    /// Every event, in declaration order (`ALL[e as usize] == e`).
    pub const ALL: [Event; 15] = [
        Event::Gettable,
        Event::Settable,
        Event::Index,
        Event::Getglobal,
        Event::Setglobal,
        Event::Add,
        Event::Sub,
        Event::Mul,
        Event::Div,
        Event::Pow,
        Event::Unm,
        Event::Lt,
        Event::Concat,
        Event::Gc,
        Event::Function,
    ];

    /// The event name as `settagmethod` spells it.
    pub fn name(self) -> &'static str {
        match self {
            Event::Gettable => "gettable",
            Event::Settable => "settable",
            Event::Index => "index",
            Event::Getglobal => "getglobal",
            Event::Setglobal => "setglobal",
            Event::Add => "add",
            Event::Sub => "sub",
            Event::Mul => "mul",
            Event::Div => "div",
            Event::Pow => "pow",
            Event::Unm => "unm",
            Event::Lt => "lt",
            Event::Concat => "concat",
            Event::Gc => "gc",
            Event::Function => "function",
        }
    }

    pub fn from_name(name: &str) -> Option<Event> {
        match name {
            "gettable" => Some(Event::Gettable),
            "settable" => Some(Event::Settable),
            "index" => Some(Event::Index),
            "getglobal" => Some(Event::Getglobal),
            "setglobal" => Some(Event::Setglobal),
            "add" => Some(Event::Add),
            "sub" => Some(Event::Sub),
            "mul" => Some(Event::Mul),
            "div" => Some(Event::Div),
            "pow" => Some(Event::Pow),
            "unm" => Some(Event::Unm),
            "lt" => Some(Event::Lt),
            "concat" => Some(Event::Concat),
            "gc" => Some(Event::Gc),
            "function" => Some(Event::Function),
            _ => None,
        }
    }

    /// Whether the reference lets a script install this event for the given type name,
    /// transcribed from `luaT_validevents` in `src/ltm.c` (ORDER LUA_T, ORDER TM).
    /// Deprecated events (`le`, `gt`, `ge`) are absent from 4.0 and refused outright.
    pub fn allowed_for(self, type_name: &str) -> bool {
        match type_name {
            "userdata" => !matches!(
                self,
                Event::Index | Event::Getglobal | Event::Setglobal | Event::Gc
            ),
            "nil" => self != Event::Gc,
            "number" => matches!(
                self,
                Event::Gettable
                    | Event::Settable
                    | Event::Add
                    | Event::Sub
                    | Event::Mul
                    | Event::Div
                    | Event::Pow
                    | Event::Unm
                    | Event::Lt
                    | Event::Concat
                    | Event::Function
            ),
            "string" => matches!(self, Event::Gettable | Event::Settable | Event::Function),
            "table" => matches!(
                self,
                Event::Index
                    | Event::Add
                    | Event::Sub
                    | Event::Mul
                    | Event::Div
                    | Event::Pow
                    | Event::Unm
                    | Event::Lt
                    | Event::Concat
                    | Event::Function
            ),
            "function" => matches!(
                self,
                Event::Gettable
                    | Event::Settable
                    | Event::Pow
                    | Event::Add
                    | Event::Sub
                    | Event::Mul
                    | Event::Div
                    | Event::Unm
                    | Event::Lt
                    | Event::Concat
            ),
            _ => false,
        }
    }
}

/// A Lua value.
///
/// The first six variants are the Lua 4.0 types this runtime started with. `Bool` and
/// `Int` belong to the Lua 5.5 dialect (`docs/spec/LUA-55-PLAN.md`): 4.0 has no boolean
/// type and every 4.0 number is a float, so no 4.0 code path can produce either — the
/// 4.0 parser and bytecode executor never construct them, and `truthy`/`type`/table keys
/// accept them only so the 5.5 dialect can share the value model.
#[derive(Clone)]
pub enum Value {
    Nil,
    Number(f64),
    /// A 5.5 integer: a distinct subtype, but equal to the same-valued float
    /// (`1 == 1.0`, §3.4.3 of the 5.5 manual) and unified with it as a table key.
    Int(i64),
    Bool(bool),
    Str(LuaString),
    Table(Rc<RefCell<Table>>),
    /// Any callable: a Lua closure or a native function registered by the host.
    Function(Rc<dyn LuaFn>),
    UserData(Rc<UserData>),
}

impl Value {
    pub fn nil() -> Value {
        Value::Nil
    }

    pub fn str(s: &str) -> Value {
        Value::Str(lstr(s))
    }

    pub fn num(n: f64) -> Value {
        Value::Number(n)
    }

    pub fn integer(n: i64) -> Value {
        Value::Int(n)
    }

    pub fn boolean(b: bool) -> Value {
        Value::Bool(b)
    }

    pub fn is_nil(&self) -> bool {
        matches!(self, Value::Nil)
    }

    /// `type(v)` as the engine spells it. The 4.0 dialect sees five names; `boolean`
    /// exists only for values the 5.5 dialect created.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Number(_) | Value::Int(_) => "number",
            Value::Bool(_) => "boolean",
            Value::Str(_) => "string",
            Value::Table(_) => "table",
            Value::Function(_) => "function",
            Value::UserData(_) => "userdata",
        }
    }

    /// The number this value denotes for arithmetic: itself, or a string `strtod`
    /// converts (Lua 4.0 §4.2 coercion). A 5.5 integer converts exactly.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            Value::Int(i) => Some(*i as f64),
            Value::Str(s) => crate::num::string_to_number(s),
            _ => None,
        }
    }

    /// The 5.5 integer this value denotes: itself, a float with an exact integer value,
    /// or a string that spells one (§3.4.3's string→number coercion).
    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Number(n) => crate::num::float_to_integer(*n),
            Value::Str(s) => crate::num::string_to_number(s).and_then(crate::num::float_to_integer),
            _ => None,
        }
    }

    /// This value as a byte string, coercing numbers the way `..` and `print` do.
    pub fn to_bytes(&self) -> Option<LuaString> {
        match self {
            Value::Str(s) => Some(Rc::clone(s)),
            Value::Number(n) => Some(lstr(&format_number(*n))),
            Value::Int(i) => Some(lstr(&i.to_string())),
            _ => None,
        }
    }

    /// The table behind this value, if any.
    pub fn as_table(&self) -> Option<Rc<RefCell<Table>>> {
        match self {
            Value::Table(t) => Some(Rc::clone(t)),
            _ => None,
        }
    }

    /// Identity for table keys: by pointer for reference types.
    pub fn key(&self) -> TableKey {
        match self {
            Value::Nil => TableKey::Nil,
            Value::Number(n) => match crate::num::float_to_integer(*n) {
                // §3.4.7 of the 5.5 manual: a float key with an integral value is the
                // integer key. `-0.0` and `0.0` and `2.0` all land on `2`-shaped keys.
                Some(i) => TableKey::Int(i),
                None => TableKey::Number(*n),
            },
            Value::Int(i) => TableKey::Int(*i),
            Value::Bool(b) => TableKey::Bool(*b),
            Value::Str(s) => TableKey::Str(Rc::clone(s)),
            Value::Table(t) => TableKey::Table(Rc::clone(t)),
            Value::Function(f) => TableKey::Function(Rc::clone(f)),
            Value::UserData(u) => TableKey::UserData(Rc::clone(u)),
        }
    }
}

/// nil is false; every other value is true (Lua 4.0 §4.5.4). The 5.5 dialect adds
/// `false` itself, which only its own code paths can produce.
pub fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Nil => write!(f, "nil"),
            Value::Number(n) => write!(f, "{n}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Str(s) => match std::str::from_utf8(s) {
                Ok(s) => write!(f, "{s:?}"),
                Err(_) => write!(f, "<{} bytes>", s.len()),
            },
            Value::Table(_) => write!(f, "table"),
            Value::Function(_) => write!(f, "function"),
            Value::UserData(_) => write!(f, "userdata"),
        }
    }
}

/// A callable Lua value.
///
/// The boundary is deliberately narrow: native functions receive the running [`State`]
/// and the argument list and return results or an error. That is the whole of the host
/// ABI — the engine-facing API (WP-07) is built on it.
pub trait LuaFn {
    fn call(&self, st: &mut State, args: &[Value]) -> crate::error::R<Vec<Value>>;

    /// How to name this function when it appears in a runtime error message.
    fn describe(&self) -> String {
        "function".to_string()
    }

    /// Does this function understand 5.5 values (integers, booleans)? Everything written for
    /// the 4.0 runtime and the host surface does not: the 5.5 executor hands such functions
    /// floats, `1` and `nil` instead (`docs/spec/LUA-55-PLAN.md` §6.1).
    fn raw_values(&self) -> bool {
        false
    }
}

/// A userdata value: an opaque host payload tagged like any 4.0 userdata.
pub struct UserData {
    tag: Tag,
    data: Box<dyn Any>,
}

impl UserData {
    pub fn new<D: Any>(tag: Tag, data: D) -> Rc<UserData> {
        Rc::new(UserData {
            tag,
            data: Box::new(data),
        })
    }

    pub fn tag(&self) -> Tag {
        self.tag
    }

    pub fn downcast_ref<D: Any>(&self) -> Option<&D> {
        self.data.downcast_ref()
    }
}

/// A key in a table: compared by the reference's equality (`luaO_equalObj`) — numbers
/// by value, strings by content, references by identity. An integral float and its
/// integer are the same key (§3.4.7 of the 5.5 manual): the hash and equality of
/// `Int(n)` and `Number(x)` agree whenever `x` has the exact value of `n`.
#[derive(Clone)]
pub enum TableKey {
    Nil,
    Number(f64),
    Int(i64),
    Bool(bool),
    Str(LuaString),
    Table(Rc<RefCell<Table>>),
    Function(Rc<dyn LuaFn>),
    UserData(Rc<UserData>),
}

impl PartialEq for TableKey {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (TableKey::Nil, TableKey::Nil) => true,
            (TableKey::Number(a), TableKey::Number(b)) => a == b,
            (TableKey::Number(a), TableKey::Int(b)) | (TableKey::Int(b), TableKey::Number(a)) => {
                *a == *b as f64
            }
            (TableKey::Int(a), TableKey::Int(b)) => a == b,
            (TableKey::Bool(a), TableKey::Bool(b)) => a == b,
            (TableKey::Str(a), TableKey::Str(b)) => a == b,
            (TableKey::Table(a), TableKey::Table(b)) => Rc::ptr_eq(a, b),
            (TableKey::Function(a), TableKey::Function(b)) => Rc::ptr_eq(a, b),
            (TableKey::UserData(a), TableKey::UserData(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for TableKey {}

impl Hash for TableKey {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            TableKey::Nil => 0u8.hash(h),
            // An integer and its equal-valued float must land in one bucket.
            TableKey::Number(n) => {
                2u8.hash(h);
                let bits = match crate::num::float_to_integer(*n) {
                    Some(i) => (i as f64).to_bits(),
                    None if n.is_nan() => f64::NAN.to_bits(),
                    None => n.to_bits(),
                };
                bits.hash(h);
            }
            TableKey::Int(i) => {
                2u8.hash(h);
                (*i as f64).to_bits().hash(h);
            }
            TableKey::Bool(b) => {
                7u8.hash(h);
                b.hash(h);
            }
            TableKey::Str(s) => {
                3u8.hash(h);
                s.hash(h);
            }
            TableKey::Table(t) => {
                4u8.hash(h);
                Rc::as_ptr(t).hash(h);
            }
            TableKey::Function(f) => {
                5u8.hash(h);
                Rc::as_ptr(f).hash(h);
            }
            TableKey::UserData(u) => {
                6u8.hash(h);
                Rc::as_ptr(u).hash(h);
            }
        }
    }
}

/// Upper bound on the cells of one table. The reference's own `table overflow` bound is
/// unreachable in practice; this one is reachable by construction so a hostile script
/// cannot exhaust memory — it returns an error instead.
pub const MAX_TABLE_CELLS: usize = 1 << 24;

/// What one cell of table storage costs, as charged to the state's memory budget: the two
/// values the cell holds. The hash entry that indexes it costs about as much again, so this
/// figure is a **lower bound** on the real cost — the budget is a ceiling on payload, not an
/// allocator accounting.
pub const TABLE_CELL_BYTES: u64 = (std::mem::size_of::<Value>() * 2) as u64;

/// A small multiplicative hasher (the FxHash scheme) for the key index. The index is only ever
/// probed, never iterated (iteration walks `cells` in insertion order), so the hash function
/// cannot change any observable order; it only has to be fast, and SipHash is not.
#[derive(Default, Clone, Copy)]
pub struct FastHasher(u64);

const FAST_SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

impl FastHasher {
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(FAST_SEED);
    }
}

impl Hasher for FastHasher {
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            self.add(c.iter().rev().fold(0u64, |a, b| (a << 8) | u64::from(*b)));
        }
    }
    fn write_u8(&mut self, i: u8) {
        self.add(u64::from(i));
    }
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type KeyIndex =
    std::collections::HashMap<TableKey, usize, std::hash::BuildHasherDefault<FastHasher>>;

struct Cell {
    key: Value,
    value: Value,
}

/// A Lua table with a tag. A cell holding nil is absent ("semantically, there is no
/// difference between a field not present in a table or a field with value nil", §6.1).
pub struct Table {
    pub tag: Tag,
    cells: Vec<Cell>,
    index: KeyIndex,
    /// Cells whose value was cleared but whose key is still indexed. A traversal must
    /// resume past a key deleted under its cursor, and a re-added key reuses its cell;
    /// `compact` reclaims them once they outnumber the live cells.
    dead: usize,
    /// The 5.5 metatable (§2.4). Only the 5.5 dialect's `setmetatable` sets it; the 4.0
    /// path never does, so its tag-method dispatch is untouched.
    metatable: Option<Rc<RefCell<Table>>>,
}

impl Table {
    pub fn new() -> Table {
        Table {
            tag: 0,
            cells: Vec::new(),
            index: KeyIndex::default(),
            dead: 0,
            metatable: None,
        }
    }

    /// Wrap in an `Rc<RefCell<..>>` ready to become a value.
    pub fn shared() -> Rc<RefCell<Table>> {
        Rc::new(RefCell::new(Table::new()))
    }

    pub fn tag(&self) -> Tag {
        self.tag
    }

    pub fn set_tag(&mut self, tag: Tag) {
        self.tag = tag;
    }

    /// The table's 5.5 metatable, if one was set.
    pub fn metatable(&self) -> Option<Rc<RefCell<Table>>> {
        self.metatable.clone()
    }

    /// Set (or clear) the 5.5 metatable. Finalizers are not run: the 5.5 dialect has no
    /// collector to call `__gc` (LUA-55-PLAN §7).
    pub fn set_metatable(&mut self, mt: Option<Rc<RefCell<Table>>>) {
        self.metatable = mt;
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Raw read: no tag methods, no error for a nil key (the caller decides what that
    /// means).
    pub fn raw_get(&self, key: &Value) -> Value {
        match key.key() {
            TableKey::Nil => Value::Nil,
            k => match self.index.get(&k) {
                Some(i) => match self.cells.get(*i) {
                    Some(c) if !c.value.is_nil() => clone_of(&c.value),
                    _ => Value::Nil,
                },
                None => Value::Nil,
            },
        }
    }

    /// Raw write. A nil value removes the field; a nil key is the reference's
    /// "table index is nil" error.
    pub fn raw_set(&mut self, key: Value, value: Value) -> crate::error::R<()> {
        self.raw_set_counted(key, value).map(|_| ())
    }

    /// [`raw_set`](Self::raw_set), reporting whether the write **added a cell** rather than
    /// overwriting or clearing one. The interpreter turns that `true` into a memory-budget
    /// charge, so growth is billed and repeated overwrites are not.
    pub fn raw_set_counted(&mut self, key: Value, value: Value) -> crate::error::R<bool> {
        if key.is_nil() {
            return Err(crate::error::LuaError::runtime("table index is nil"));
        }
        let k = key.key();
        if value.is_nil() {
            // The cell and its index entry stay: the Lua 4.0 manual allows clearing fields
            // during traversal, so `raw_next` must still find the deleted current key and
            // resume after it. The tombstone is reused by a later write of the same key,
            // and `compact` reclaims it once tombstones outnumber live cells.
            if let Some(i) = self.index.get(&k).copied() {
                if let Some(c) = self.cells.get_mut(i) {
                    if !c.value.is_nil() {
                        c.value = Value::Nil;
                        self.dead += 1;
                    }
                }
            }
            return Ok(false);
        }
        match self.index.get(&k).copied() {
            Some(i) => {
                if let Some(c) = self.cells.get_mut(i) {
                    if c.value.is_nil() {
                        self.dead = self.dead.saturating_sub(1);
                    }
                    c.value = value;
                }
                Ok(false)
            }
            None => {
                if self.dead > 0 && self.dead.saturating_mul(2) >= self.cells.len() {
                    self.compact();
                }
                if self.cells.len() >= MAX_TABLE_CELLS {
                    return Err(crate::error::LuaError::runtime("table overflow"));
                }
                self.cells.push(Cell { key, value });
                let at = self.cells.len() - 1;
                self.index.insert(k, at);
                Ok(true)
            }
        }
    }

    /// Drop cleared cells and rebuild the index for the cells that remain. Only an insert
    /// calls it, so a traversal that merely clears fields never moves under its cursor; the
    /// rebuilt index keeps a cursor naming a live key pointing at that key's new position.
    fn compact(&mut self) {
        if self.dead == 0 {
            return;
        }
        let mut live = Vec::with_capacity(self.cells.len().saturating_sub(self.dead));
        self.index.clear();
        for cell in self.cells.drain(..) {
            if !cell.value.is_nil() {
                self.index.insert(cell.key.key(), live.len());
                live.push(cell);
            }
        }
        self.cells = live;
        self.dead = 0;
    }

    /// `next(t, key)` in insertion order; the first call passes a nil key. An unknown key
    /// is the reference's "invalid key for `next'" error.
    pub fn raw_next(&self, key: Option<&Value>) -> Option<Option<(Value, Value)>> {
        let start = match key {
            None => 0,
            Some(k) if k.is_nil() => 0,
            // A cleared key is still indexed, so a delete under the cursor resumes at the
            // following cell rather than ending the walk.
            Some(k) => {
                let i = self.index.get(&k.key())?;
                *i + 1
            }
        };
        for i in start..self.cells.len() {
            if let Some(c) = self.cells.get(i) {
                if !c.value.is_nil() {
                    return Some(Some((clone_of(&c.key), clone_of(&c.value))));
                }
            }
        }
        Some(None)
    }

    /// `getn(t)`: the `n` field when numeric, otherwise the largest numeric index.
    pub fn array_len(&self) -> i64 {
        if let Some(n) = self.raw_get(&Value::Str(lstr("n"))).as_number() {
            return crate::num::to_integer(n);
        }
        let mut max = 0i64;
        for c in &self.cells {
            if c.value.is_nil() {
                continue;
            }
            let i = match &c.key {
                Value::Number(n) if *n == n.trunc() && *n > 0.0 && *n <= i64::MAX as f64 => {
                    Some(crate::num::to_integer(*n))
                }
                Value::Int(i) if *i > 0 => Some(*i),
                _ => None,
            };
            if let Some(i) = i {
                if i > max {
                    max = i;
                }
            }
        }
        max
    }

    /// [`array_len`](Self::array_len) as a count a consumer may trust. `n` is a
    /// script-written field, so `getn` reporting it raw is the reference's view;
    /// anything that casts it, reserves for it or loops to it refuses a value outside
    /// `0..=MAX_TABLE_CELLS` first (a negative one would become `usize::MAX` in a cast).
    pub fn array_len_checked(&self) -> crate::error::R<usize> {
        let n = self.array_len();
        if n < 0 {
            return Err(crate::error::LuaError::runtime("table length is negative"));
        }
        if n > MAX_TABLE_CELLS as i64 {
            return Err(crate::error::LuaError::runtime("table overflow"));
        }
        Ok(n as usize)
    }

    /// Every live pair, in insertion order.
    pub fn pairs(&self) -> Vec<(Value, Value)> {
        self.cells
            .iter()
            .filter(|c| !c.value.is_nil())
            .map(|c| (clone_of(&c.key), clone_of(&c.value)))
            .collect()
    }

    /// The numeric part of the table, indices 1..=n, in order.
    pub fn array_slice(&self) -> Vec<Value> {
        let n = self.array_len();
        let mut out = Vec::with_capacity((n.min(4096)) as usize);
        for i in 1..=n {
            out.push(self.raw_get(&Value::Number(i as f64)));
        }
        out
    }

    /// [`array_slice`](Self::array_slice) for a length already validated by
    /// [`array_len_checked`](Self::array_len_checked) at a call site that charged the
    /// memory budget: the script-written `n` is not read or trusted again here.
    pub fn array_slice_of(&self, n: usize) -> Vec<Value> {
        let mut out = Vec::with_capacity(n.min(4096));
        for i in 1..=n {
            out.push(self.raw_get(&Value::Number(i as f64)));
        }
        out
    }
}

impl Default for Table {
    fn default() -> Self {
        Table::new()
    }
}

/// Clone a value cheaply: every variant is either `Copy` or an `Rc`.
pub fn clone_of(v: &Value) -> Value {
    match v {
        Value::Nil => Value::Nil,
        Value::Number(n) => Value::Number(*n),
        Value::Int(i) => Value::Int(*i),
        Value::Bool(b) => Value::Bool(*b),
        Value::Str(s) => Value::Str(Rc::clone(s)),
        Value::Table(t) => Value::Table(Rc::clone(t)),
        Value::Function(f) => Value::Function(Rc::clone(f)),
        Value::UserData(u) => Value::UserData(Rc::clone(u)),
    }
}

/// Equality the way Lua 4.0 compares values (`luaO_equalObj`): equal tags first, then by
/// value for numbers and strings and by identity for references. NaN equals nothing,
/// itself included. An integer equals the same-valued float (5.5 §3.4.3) — a rule the
/// 4.0 dialect never sees, since it produces only floats.
pub fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Nil, Value::Nil) => true,
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::Number(a), Value::Int(b)) | (Value::Int(b), Value::Number(a)) => *a == *b as f64,
        (Value::Int(a), Value::Int(b)) => a == b,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Str(a), Value::Str(b)) => a == b,
        (Value::Table(a), Value::Table(b)) => Rc::ptr_eq(a, b),
        (Value::Function(a), Value::Function(b)) => Rc::ptr_eq(a, b),
        (Value::UserData(a), Value::UserData(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

/// The string of a table/function/userdata in `tostring`'s reference shapes.
pub fn short_describe(v: &Value) -> String {
    match v {
        Value::Nil => "nil".to_string(),
        Value::Number(n) => format_number(*n),
        Value::Int(i) => i.to_string(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        Value::Str(s) => String::from_utf8_lossy(s).into_owned(),
        Value::Table(_) => "table".to_string(),
        Value::Function(_) => "function".to_string(),
        Value::UserData(_) => "userdata".to_string(),
    }
}

/// Tag of a value; tag 0 is the default for every type (`luaT_tag`).
pub fn tag_of(v: &Value) -> Tag {
    match v {
        Value::Table(t) => t.borrow().tag,
        Value::UserData(u) => u.tag(),
        _ => 0,
    }
}

#[cfg(test)]
mod event_tests {
    use super::Event;

    #[test]
    fn every_event_sits_at_its_own_index() {
        for (i, e) in Event::ALL.iter().enumerate() {
            assert_eq!(*e as usize, i, "{}", e.name());
        }
    }
}
