// SPDX-License-Identifier: GPL-3.0-or-later
//! The standard library the shipped scripts actually use, measured over the corpus.
//!
//! A subset by measurement, not by taste: every function below is called by the 10,523
//! official scripts, and the ones they never call are not implemented. Two consequences of
//! Lua 4.0 decide most of the surface:
//!
//! * there are **no library tables** — `math.floor` does not exist, `floor` does; the
//!   reference answers "attempt to index global `math' (a nil value)";
//! * **`pcall` is absent** — the engine's environment does not install it, and `error` takes
//!   a string only, so a script's failures reach the host through `_ERRORMESSAGE`.

use std::cell::RefCell;
use std::rc::Rc;

use crate::error::{LuaError, LuaErrorKind, R};
use crate::num::{format_number, string_to_number, to_integer};
use crate::value::{
    clone_of, lstr, truthy, LuaFn, LuaString, Table, UserData, Value, TABLE_CELL_BYTES,
};
use crate::vm::State;

/// A native function: the whole of the host ABI the scripts use.
struct Native {
    name: String,
    f: fn(&mut State, &[Value]) -> R<Vec<Value>>,
}

impl LuaFn for Native {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        (self.f)(st, args)
    }

    fn describe(&self) -> String {
        format!("function `{}'", self.name)
    }
}

/// Install the library into the state's globals.
pub fn install(st: &mut State) {
    def(st, "assert", base_assert);
    def(st, "call", base_call);
    def(st, "collectgarbage", base_collectgarbage);
    def(st, "date", os_date);
    def(st, "dostring", base_dostring);
    def(st, "error", base_error);
    def(st, "exit", os_exit);
    def(st, "foreach", base_foreach);
    def(st, "foreachi", base_foreachi);
    def(st, "format", str_format);
    def(st, "getenv", os_getenv);
    def(st, "getglobal", base_getglobal);
    def(st, "getn", base_getn);
    def(st, "gsub", str_gsub);
    def(st, "next", base_next);
    def(st, "print", base_print);
    def(st, "rawget", base_rawget);
    def(st, "rawset", base_rawset);
    def(st, "setglobal", base_setglobal);
    def(st, "sort", base_sort);
    def(st, "strbyte", str_byte);
    def(st, "strchar", str_char);
    def(st, "strfind", str_find);
    def(st, "strlen", str_len);
    def(st, "strlower", str_lower);
    def(st, "strrep", str_rep);
    def(st, "strsub", str_sub);
    def(st, "strupper", str_upper);
    def(st, "tinsert", base_tinsert);
    def(st, "tonumber", base_tonumber);
    def(st, "tostring", base_tostring);
    def(st, "tremove", base_tremove);
    def(st, "type", base_type);
    def(st, "abs", math_abs);
    def(st, "ceil", math_ceil);
    def(st, "cos", math_cos);
    def(st, "exp", math_exp);
    def(st, "floor", math_floor);
    def(st, "log", math_log);
    def(st, "max", math_max);
    def(st, "min", math_min);
    def(st, "mod", math_mod);
    def(st, "random", math_random);
    def(st, "randomseed", math_randomseed);
    def(st, "sin", math_sin);
    def(st, "sqrt", math_sqrt);
    st.set_global("PI", Value::Number(std::f64::consts::PI));
}

fn def(st: &mut State, name: &str, f: fn(&mut State, &[Value]) -> R<Vec<Value>>) {
    st.set_global(
        name,
        Value::Function(Rc::new(Native {
            name: name.into(),
            f,
        })),
    );
}

/// The argument at `i`, or nil.
fn arg(args: &[Value], i: usize) -> Value {
    match args.get(i) {
        Some(v) => clone_of(v),
        None => Value::Nil,
    }
}

/// A table argument with the reference's message shape.
fn table_arg(args: &[Value], i: usize, who: &str) -> Result<Rc<RefCell<Table>>, LuaError> {
    match args.get(i) {
        Some(Value::Table(t)) => Ok(Rc::clone(t)),
        Some(other) => Err(LuaError::runtime(format!(
            "bad argument #{n} to `{who}' (table expected, got {t})",
            n = i + 1,
            t = other.type_name()
        ))),
        None => Err(LuaError::runtime(format!(
            "bad argument #{n} to `{who}' (table expected, got no value)",
            n = i + 1
        ))),
    }
}

/// A string argument with the reference's message shape.
fn str_arg(args: &[Value], i: usize, who: &str) -> Result<LuaString, LuaError> {
    match args.get(i) {
        Some(v) => match v.to_bytes() {
            Some(b) => Ok(b),
            None => Err(LuaError::runtime(format!(
                "bad argument #{n} to `{who}' (string expected, got {t})",
                n = i + 1,
                t = v.type_name()
            ))),
        },
        None => Err(LuaError::runtime(format!(
            "bad argument #{n} to `{who}' (string expected, got no value)",
            n = i + 1
        ))),
    }
}

/// A number argument, coercing strings as arithmetic does.
fn num_arg(args: &[Value], i: usize, who: &str) -> Result<f64, LuaError> {
    match args.get(i) {
        Some(v) => v.as_number().ok_or_else(|| {
            LuaError::runtime(format!(
                "bad argument #{n} to `{who}' (number expected, got {t})",
                n = i + 1,
                t = v.type_name()
            ))
        }),
        None => Err(LuaError::runtime(format!(
            "bad argument #{n} to `{who}' (number expected, got no value)",
            n = i + 1
        ))),
    }
}

/// A function argument.
fn fn_arg(args: &[Value], i: usize, who: &str) -> Result<Value, LuaError> {
    match args.get(i) {
        Some(Value::Function(_)) => Ok(arg(args, i)),
        Some(other) => Err(LuaError::runtime(format!(
            "bad argument #{n} to `{who}' (function expected, got {t})",
            n = i + 1,
            t = other.type_name()
        ))),
        None => Err(LuaError::runtime(format!(
            "bad argument #{n} to `{who}' (function expected, got no value)",
            n = i + 1
        ))),
    }
}

fn one(v: Value) -> Vec<Value> {
    vec![v]
}

// ------------------------------------------------------------------------ base

/// `assert(v [, message])` — returns all its arguments, or raises "assertion failed!".
fn base_assert(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let v = arg(args, 0);
    if truthy(&v) {
        return Ok(args.to_vec());
    }
    match args.get(1) {
        Some(msg) => {
            let text = msg
                .to_bytes()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_else(|| "assertion failed!".to_string());
            Err(LuaError::runtime(text))
        }
        None => Err(LuaError::runtime("assertion failed!")),
    }
}

/// The array part of `t` for a consumer that will allocate it: the script-written `n` is
/// validated and its values are charged to the memory budget before the slice exists.
fn array_slice_charged(st: &mut State, t: &Rc<RefCell<Table>>) -> R<Vec<Value>> {
    let n = t.borrow().array_len_checked()?;
    st.charge_alloc((n as u64).saturating_mul(std::mem::size_of::<Value>() as u64))?;
    Ok(t.borrow().array_slice_of(n))
}

/// `call(f, args_table)` — the reference's shape: argument #2 is a table of arguments.
fn base_call(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let f = fn_arg(args, 0, "call")?;
    let t = table_arg(args, 1, "call")?;
    let list = array_slice_charged(st, &t)?;
    crate::interp::call_value(st, &f, list)
}

/// `collectgarbage(what)` — a no-op that returns nothing, as the reference does for `0`.
fn base_collectgarbage(_st: &mut State, _args: &[Value]) -> R<Vec<Value>> {
    Ok(Vec::new())
}

/// `dostring(s [, chunkname])` - run a string chunk as the reference does: the chunk's values;
/// a non-nil userdata when it returns none; on a syntax or run-time error, `nil` and the error
/// class (`"syntax error"`, `"run-time error"`), after handing the message to a function
/// `_ERRORMESSAGE` if the program defined one. Host limit failures still propagate.
fn base_dostring(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let src = str_arg(args, 0, "dostring")?;
    if src.first() == Some(&0x1B) {
        return Err(LuaError::runtime("`dostring' cannot run pre-compiled code"));
    }
    let name = match args.get(1) {
        Some(v) if !v.is_nil() => str_arg(args, 1, "dostring")?,
        _ => src.clone(),
    };
    let chunk = format!("string `{}'", String::from_utf8_lossy(&name));
    match crate::run(st, &chunk, src.as_slice()) {
        Ok(values) if values.is_empty() => Ok(vec![Value::UserData(UserData::new(0, ()))]),
        Ok(values) => Ok(values),
        Err(e) if matches!(e.kind, LuaErrorKind::Syntax | LuaErrorKind::Runtime) => {
            let handler = st.get_global("_ERRORMESSAGE");
            if matches!(handler, Value::Function(_)) {
                // The handler's own failure is not the chunk's result.
                let _ = crate::interp::call_value(st, &handler, vec![Value::str(&e.message)]);
            }
            Ok(vec![Value::Nil, Value::str(e.kind.as_str())])
        }
        Err(e) => Err(e),
    }
}

/// `error(message)` — 4.0 takes a string only.
fn base_error(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    match args.first() {
        Some(v) => match v.to_bytes() {
            Some(b) => Err(LuaError::runtime(String::from_utf8_lossy(&b).into_owned())),
            None => Err(LuaError::runtime(format!(
                "bad argument #1 to `error' (string expected, got {})",
                v.type_name()
            ))),
        },
        None => Err(LuaError::runtime(
            "bad argument #1 to `error' (string expected, got no value)",
        )),
    }
}

/// `foreach(t, f)` - `f(key, value)` in insertion order; the first non-nil value `f` returns
/// ends the walk and is the result.
fn base_foreach(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "foreach")?;
    let f = fn_arg(args, 1, "foreach")?;
    let pairs = t.borrow().pairs();
    for (k, v) in pairs {
        let ret = crate::interp::call_value(st, &f, vec![k, v])?;
        if let Some(first) = ret.into_iter().next().filter(|r| !r.is_nil()) {
            return Ok(vec![first]);
        }
    }
    Ok(Vec::new())
}

/// `foreachi(t, f)` - `f(index, value)` over 1..getn(t); the first non-nil result ends the walk
/// and is the result.
fn base_foreachi(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "foreachi")?;
    let f = fn_arg(args, 1, "foreachi")?;
    let n = t.borrow().array_len_checked()?;
    for i in 1..=n {
        let v = t.borrow().raw_get(&Value::Number(i as f64));
        let ret = crate::interp::call_value(st, &f, vec![Value::Number(i as f64), v])?;
        if let Some(first) = ret.into_iter().next().filter(|r| !r.is_nil()) {
            return Ok(vec![first]);
        }
    }
    Ok(Vec::new())
}

/// `getglobal(name)` — the global's value, or nil.
fn base_getglobal(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let name = str_arg(args, 0, "getglobal")?;
    Ok(one(st.get_global(&String::from_utf8_lossy(&name))))
}

/// `getn(t)` — the `n` field when numeric, else the largest positive integer index.
fn base_getn(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "getn")?;
    let n = t.borrow().array_len();
    Ok(one(Value::Number(n as f64)))
}

/// `next(t [, key])` — the next pair, or nil at the end.
fn base_next(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "next")?;
    let key = arg(args, 1);
    let out = match t.borrow().raw_next(Some(&key)) {
        None => return Err(LuaError::runtime("invalid key for `next'")),
        Some(None) => vec![Value::Nil],
        Some(Some((k, v))) => vec![k, v],
    };
    Ok(out)
}

/// `print(...)` — tab-separated into the state's output sink.
fn base_print(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let mut line = String::new();
    for (i, v) in args.iter().enumerate() {
        if i > 0 {
            line.push('\t');
        }
        match v.to_bytes() {
            Some(b) => line.push_str(&String::from_utf8_lossy(&b)),
            None => line.push_str(&crate::value::short_describe(v)),
        }
    }
    line.push('\n');
    st.write_output(&line);
    Ok(Vec::new())
}

/// `rawget(t, k)` — no tag methods.
fn base_rawget(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "rawget")?;
    let v = t.borrow().raw_get(&arg(args, 1));
    Ok(one(v))
}

/// `rawset(t, k, v)` — no tag methods.
fn base_rawset(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "rawset")?;
    let v = arg(args, 2);
    if t.borrow_mut().raw_set_counted(arg(args, 1), v)? {
        st.charge_alloc(TABLE_CELL_BYTES)?;
    }
    Ok(one(Value::Table(t)))
}

/// `setglobal(name, value)`.
fn base_setglobal(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let name = str_arg(args, 0, "setglobal")?;
    st.set_global(&String::from_utf8_lossy(&name), arg(args, 1));
    Ok(Vec::new())
}

/// `tonumber(v [, base])`: with a base, the string is read as digit characters in that base
/// (Lua 4.0's `luaB_tonumber` reads plain digits, `*s - '0'` inside the base - no letters, no
/// sign, no blanks; a number argument coerces to its string first). The object scripts register
/// the monuments under `tonumber("303", 16)` - the base is the data.
fn base_tonumber(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let base = match args.get(1) {
        Some(Value::Number(b)) if *b != 10.0 => Some(*b),
        _ => None,
    };
    if let Some(base) = base {
        if !(2.0..=36.0).contains(&base) {
            return Ok(one(Value::Nil));
        }
        let text = match args.first() {
            Some(Value::Str(s)) => (*s.clone()).clone(),
            Some(Value::Number(n)) => {
                let mut bytes = Vec::new();
                let mut v = *n;
                if v == 0.0 {
                    bytes.push(b'0');
                }
                while v >= 1.0 {
                    bytes.push(b'0' + (v % 10.0) as u8);
                    v = (v / 10.0).trunc();
                }
                bytes.reverse();
                bytes
            }
            _ => return Ok(one(Value::Nil)),
        };
        let base = base as u32;
        let mut n = 0.0f64;
        for c in &text {
            let d = match c.checked_sub(b'0') {
                Some(d) if (d as u32) < base => d as f64,
                _ => return Ok(one(Value::Nil)),
            };
            n = n * base as f64 + d;
        }
        return Ok(one(Value::Number(n)));
    }
    match args.first() {
        Some(Value::Number(n)) => Ok(one(Value::Number(*n))),
        Some(Value::Str(s)) => match string_to_number(s) {
            Some(n) => Ok(one(Value::Number(n))),
            None => Ok(one(Value::Nil)),
        },
        _ => Ok(one(Value::Nil)),
    }
}

/// `tostring(v)`.
fn base_tostring(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let v = arg(args, 0);
    let text = match v.to_bytes() {
        Some(b) => b,
        None => lstr(&crate::value::short_describe(&v)),
    };
    Ok(one(Value::Str(text)))
}

/// `type(v)` — five names, no "boolean".
fn base_type(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    Ok(one(Value::Str(lstr(arg(args, 0).type_name()))))
}

// ---------------------------------------------------------------------- tables

/// `sort(t [, comp])` — a merge sort, so a script's result never depends on an unstable
/// comparison's ordering, and so a replayed run is reproducible.
fn base_sort(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "sort")?;
    let comp = match args.get(1) {
        Some(Value::Function(_)) => arg(args, 1),
        _ => Value::Nil,
    };
    let mut items = array_slice_charged(st, &t)?;
    let mut scratch: Vec<Value> = Vec::with_capacity(items.len());
    let mut width = 1usize;
    while width < items.len() {
        let mut start = 0usize;
        while start < items.len() {
            let mid = (start + width).min(items.len());
            let end = (start + 2 * width).min(items.len());
            if mid < end {
                let (mut i, mut j) = (start, mid);
                while i < mid && j < end {
                    let a = pick(&items, i);
                    let b = pick(&items, j);
                    let take_a = if comp.is_nil() {
                        less_default(&a, &b)
                    } else {
                        truthy(&call_compare(st, &comp, &a, &b)?)
                    };
                    if take_a {
                        scratch.push(a);
                        i += 1;
                    } else {
                        scratch.push(b);
                        j += 1;
                    }
                }
                for v in items.get(i..mid).unwrap_or(&[]) {
                    scratch.push(clone_of(v));
                }
                for v in items.get(j..end).unwrap_or(&[]) {
                    scratch.push(clone_of(v));
                }
            } else {
                for v in items.get(start..end).unwrap_or(&[]) {
                    scratch.push(clone_of(v));
                }
            }
            start = end;
        }
        for (off, v) in scratch.drain(..).enumerate() {
            if let Some(slot) = items.get_mut(off) {
                *slot = v;
            }
        }
        width *= 2;
    }
    for (i, v) in items.into_iter().enumerate() {
        let _ = t.borrow_mut().raw_set(Value::Number((i + 1) as f64), v);
    }
    Ok(Vec::new())
}

/// A sort index is always less than `items.len()` by construction; reading through `get`
/// keeps the no-indexing rule honest even so.
fn pick(items: &[Value], i: usize) -> Value {
    match items.get(i) {
        Some(v) => clone_of(v),
        None => Value::Nil,
    }
}

fn call_compare(st: &mut State, comp: &Value, a: &Value, b: &Value) -> R<Value> {
    crate::interp::call_value(st, comp, vec![clone_of(a), clone_of(b)])
        .map(|r| r.into_iter().next().unwrap_or(Value::Nil))
}

fn less_default(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x < y,
        (Value::Str(x), Value::Str(y)) => x < y,
        _ => false,
    }
}

/// `tinsert(t, [pos,] value)` — a missing value is an error, as in the reference
/// (`bad argument #2 to 'tinsert' (number expected, got no value)`); a call that returned
/// nothing contributes no argument at all, so it lands here.
fn base_tinsert(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "tinsert")?;
    let n = t.borrow().array_len_checked()?;
    // Which form was used is decided by the argument COUNT, not by the type of argument 1:
    // tinsert(t, 1) appends the value 1, while tinsert(t, 1, 99) inserts 99 at 1.
    let (pos, value) = match args.len() {
        2 => (n + 1, arg(args, 1)),
        3 => (
            to_integer(num_arg(args, 1, "tinsert")?).max(1) as usize,
            arg(args, 2),
        ),
        _ => {
            return Err(LuaError::runtime(
                "bad argument #2 to `tinsert' (number expected, got no value)",
            ))
        }
    };
    if pos > n + 1 {
        return Ok(Vec::new());
    }
    for i in (pos..=n).rev() {
        let v = t.borrow().raw_get(&Value::Number(i as f64));
        let _ = t.borrow_mut().raw_set(Value::Number((i + 1) as f64), v);
    }
    let _ = t.borrow_mut().raw_set(Value::Number(pos as f64), value);
    Ok(Vec::new())
}

/// `tremove(t [, pos])` — returns the removed value.
fn base_tremove(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let t = table_arg(args, 0, "tremove")?;
    let n = t.borrow().array_len_checked()?;
    let pos = match args.get(1) {
        Some(Value::Number(p)) => to_integer(*p).max(1) as usize,
        _ => n,
    };
    if n == 0 || pos > n {
        return Ok(one(Value::Nil));
    }
    let removed = t.borrow().raw_get(&Value::Number(pos as f64));
    for i in pos..n {
        let v = t.borrow().raw_get(&Value::Number((i + 1) as f64));
        let _ = t.borrow_mut().raw_set(Value::Number(i as f64), v);
    }
    let _ = t.borrow_mut().raw_set(Value::Number(n as f64), Value::Nil);
    Ok(one(removed))
}

// ---------------------------------------------------------------------- strings

fn str_len(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let s = str_arg(args, 0, "strlen")?;
    Ok(one(Value::Number(s.len() as f64)))
}

/// `strsub(s, i [, j])` — 1-based, negative from the end, `j` inclusive.
fn str_sub(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let s = str_arg(args, 0, "strsub")?;
    let len = s.len() as i64;
    let from = num_arg(args, 1, "strsub")? as i64;
    let to = match args.get(2) {
        Some(_) => num_arg(args, 2, "strsub")? as i64,
        None => -1,
    };
    let pos = |i: i64| -> i64 {
        if i > 0 {
            i
        } else if i < 0 {
            len + i + 1
        } else {
            1
        }
    };
    let start = pos(from).max(1).min(len + 1) - 1;
    let end = pos(to).min(len);
    if end < start + 1 {
        return Ok(one(Value::Str(lstr(""))));
    }
    let a = start.max(0) as usize;
    let b = end.max(0) as usize;
    Ok(one(Value::Str(Rc::new(
        s.get(a..b).unwrap_or(b"").to_vec(),
    ))))
}

/// A Lua index for the plain find: 1-based, negative from the end.
fn resolve_index(i: i64, len: i64) -> i64 {
    if i > 0 {
        i - 1
    } else if i < 0 {
        len + i
    } else {
        0
    }
}

fn str_lower(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let s = str_arg(args, 0, "strlower")?;
    let out: Vec<u8> = s.iter().map(|b| b.to_ascii_lowercase()).collect();
    Ok(one(Value::Str(Rc::new(out))))
}

fn str_upper(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let s = str_arg(args, 0, "strupper")?;
    let out: Vec<u8> = s.iter().map(|b| b.to_ascii_uppercase()).collect();
    Ok(one(Value::Str(Rc::new(out))))
}

fn str_rep(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let s = str_arg(args, 0, "strrep")?;
    let n = num_arg(args, 1, "strrep")?.max(0.0) as usize;
    // `strrep` is one statement with an arbitrary count, so the step budget cannot see it:
    // charge the bytes before the allocation exists rather than after it.
    st.charge_alloc((s.len() as u64).saturating_mul(n as u64))?;
    let mut out = Vec::with_capacity(s.len().saturating_mul(n));
    for _ in 0..n {
        out.extend_from_slice(&s);
    }
    Ok(one(Value::Str(Rc::new(out))))
}

/// `strbyte(s [, i [, j]])` — the byte values, 1-based, `j` inclusive.
fn str_byte(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let s = str_arg(args, 0, "strbyte")?;
    let len = s.len() as i64;
    let pos = |i: i64| -> i64 {
        if i > 0 {
            i
        } else if i < 0 {
            len + i + 1
        } else {
            1
        }
    };
    let from = match args.get(1) {
        Some(_) => num_arg(args, 1, "strbyte")? as i64,
        None => 1,
    };
    let to = match args.get(2) {
        Some(_) => num_arg(args, 2, "strbyte")? as i64,
        None => from,
    };
    let start = pos(from).max(1).min(len) - 1;
    let end = pos(to).min(len);
    if end < start + 1 {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for i in start..end {
        let b = s.get(i as usize).copied().unwrap_or(0);
        out.push(Value::Number(f64::from(b)));
    }
    Ok(out)
}

fn str_char(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let mut out = Vec::with_capacity(args.len());
    for (i, _) in args.iter().enumerate() {
        let n = num_arg(args, i, "strchar")?;
        out.push(n.clamp(0.0, 255.0) as u8);
    }
    Ok(one(Value::Str(Rc::new(out))))
}

/// A plain (non-pattern) find: 1-based start and end, or nil.
fn find_plain(s: &[u8], p: &[u8], init: i64) -> Vec<Value> {
    let len = s.len() as i64;
    let start = resolve_index(init, len).max(0).min(len) as usize;
    if p.is_empty() {
        return vec![
            Value::Number((start + 1) as f64),
            Value::Number(start as f64),
        ];
    }
    if start >= s.len() {
        return vec![Value::Nil];
    }
    let mut i = start;
    while i + p.len() <= s.len() {
        if s.get(i..i + p.len()) == Some(p) {
            return vec![
                Value::Number((i + 1) as f64),
                Value::Number((i + p.len()) as f64),
            ];
        }
        i += 1;
    }
    vec![Value::Nil]
}

/// `strfind(s, pattern [, init [, plain]])`.
fn str_find(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let s = str_arg(args, 0, "strfind")?;
    let p = str_arg(args, 1, "strfind")?;
    let init = num_arg(args, 2, "strfind").unwrap_or(1.0) as i64;
    let plain = match args.get(3) {
        Some(Value::Number(n)) => *n != 0.0,
        _ => false,
    };
    if plain {
        return Ok(find_plain(&s, &p, init));
    }
    let prog = crate::pattern::compile(&p).map_err(LuaError::syntax)?;
    let len = s.len();
    let start = resolve_index(init, len as i64).max(0) as usize;
    for at in start..=len {
        let mut caps = Vec::new();
        if crate::pattern::match_here(&prog, &s, at, &mut caps) {
            // `match_here` already recorded the captures; matching again for the end
            // position must start from an empty list or every capture is returned twice.
            caps.clear();
            let end = crate::pattern::match_at(&prog, &s, at, &mut caps).unwrap_or(at);
            let mut out = vec![Value::Number((at + 1) as f64), Value::Number(end as f64)];
            for (from, to) in &caps {
                out.push(Value::Str(Rc::new(
                    s.get(*from..*to).unwrap_or(b"").to_vec(),
                )));
            }
            return Ok(out);
        }
    }
    Ok(one(Value::Nil))
}

/// `gsub(s, pattern, repl [, n])` — the new string and the substitution count.
fn str_gsub(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let s = str_arg(args, 0, "gsub")?;
    let p = str_arg(args, 1, "gsub")?;
    let repl = arg(args, 2);
    let limit = num_arg(args, 3, "gsub").unwrap_or(f64::INFINITY);
    if !(repl.to_bytes().is_some() || matches!(repl, Value::Function(_))) {
        return Err(LuaError::runtime(
            "bad argument #3 to `gsub' (string or function expected)",
        ));
    }
    let prog = crate::pattern::compile(&p).map_err(LuaError::syntax)?;
    let mut out: Vec<u8> = Vec::with_capacity(s.len());
    let mut count = 0usize;
    let mut at = 0usize;
    let mut last = 0usize;
    while at <= s.len() {
        let mut caps = Vec::new();
        // An anchored pattern only matches at the subject start; an unanchored one matches
        // anywhere, so the guard is: unanchored OR position zero.
        let can_match = (count as f64) < limit
            && (!crate::pattern::anchored(&prog) || at == 0)
            && crate::pattern::match_at(&prog, &s, at, &mut caps).is_some();
        if !can_match {
            if at < s.len() {
                at += 1;
                continue;
            }
            break;
        }
        let end = crate::pattern::match_at(&prog, &s, at, &mut caps)
            .unwrap_or(at)
            .max(at);
        // Copy the text the scan skipped over before this match, exactly once.
        out.extend_from_slice(s.get(last..at).unwrap_or(b""));
        let whole = s.get(at..end).unwrap_or(b"").to_vec();
        let replacement: Vec<u8> = match &repl {
            Value::Function(_) => {
                let mut call_args = vec![Value::Str(Rc::new(whole.clone()))];
                for (from, to) in &caps {
                    call_args.push(Value::Str(Rc::new(
                        s.get(*from..*to).unwrap_or(b"").to_vec(),
                    )));
                }
                let r = crate::interp::call_value(st, &repl, call_args)?;
                match r.into_iter().next().unwrap_or(Value::Nil).to_bytes() {
                    Some(b) => b.to_vec(),
                    None => Vec::new(),
                }
            }
            _ => {
                let template = repl.to_bytes().unwrap_or_else(|| Rc::new(Vec::new()));
                expand_replacement(template.as_slice(), &whole, &caps, s.as_slice())?
            }
        };
        out.extend_from_slice(&replacement);
        // A replacement can be larger than the text it replaces, so charge it as it is
        // produced: a quadratic expansion trips the budget after one replacement, not after
        // the whole output already exists. (The copied subject text is not re-charged; it was
        // charged when the subject was produced.)
        st.charge_alloc(replacement.len() as u64)?;
        count += 1;
        last = end;
        // An empty match would loop forever, so force progress past it.
        at = if end > at { end } else { at + 1 };
    }
    out.extend_from_slice(s.get(last..).unwrap_or(b""));
    Ok(vec![Value::Str(Rc::new(out)), Value::Number(count as f64)])
}

/// The template of a `gsub` replacement: `%0` the whole match, `%1..` the captures.
fn expand_replacement(
    template: &[u8],
    whole: &[u8],
    caps: &[(usize, usize)],
    s: &[u8],
) -> R<Vec<u8>> {
    let mut out = Vec::with_capacity(template.len());
    let mut i = 0usize;
    while i < template.len() {
        let b = template.get(i).copied().unwrap_or(b'%');
        if b != b'%' {
            out.push(b);
            i += 1;
            continue;
        }
        i += 1;
        match template.get(i).copied() {
            Some(b'0') => {
                out.extend_from_slice(whole);
                i += 1;
            }
            Some(d) if d.is_ascii_digit() => {
                let idx = (d - b'0') as usize;
                i += 1;
                match caps.get(idx - 1) {
                    Some((from, to)) => out.extend_from_slice(s.get(*from..*to).unwrap_or(b"")),
                    None => return Err(LuaError::runtime("invalid capture index")),
                }
            }
            Some(b'%') => {
                out.push(b'%');
                i += 1;
            }
            _ => out.push(b'%'),
        }
    }
    Ok(out)
}

/// `format(fmt, ...)` — C `printf` for the verbs the corpus uses.
fn str_format(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let fmt = str_arg(args, 0, "format")?;
    let mut out: Vec<u8> = Vec::with_capacity(fmt.len() + 16);
    let mut next_arg = 1usize;
    let mut declared_total: u64 = 0;
    let mut i = 0usize;
    while i < fmt.len() {
        let b = fmt.get(i).copied().unwrap_or(b'%');
        if b != b'%' {
            out.push(b);
            i += 1;
            continue;
        }
        i += 1;
        let mut left = false;
        let mut zero = false;
        let mut plus = false;
        let mut space = false;
        loop {
            match fmt.get(i) {
                Some(b'-') => {
                    left = true;
                    i += 1;
                }
                Some(b'0') => {
                    zero = true;
                    i += 1;
                }
                Some(b'+') => {
                    plus = true;
                    i += 1;
                }
                Some(b' ') => {
                    space = true;
                    i += 1;
                }
                _ => break,
            }
        }
        let mut width: Option<usize> = None;
        while let Some(d) = fmt.get(i).copied().filter(|d| d.is_ascii_digit()) {
            // Saturating: a width is read from untrusted input and must never wrap (a debug
            // build would abort on the overflow, which is the failure this budget exists to
            // turn into a refusal).
            width = Some(
                width
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add((d - b'0') as usize),
            );
            i += 1;
        }
        let mut precision: Option<usize> = None;
        if fmt.get(i) == Some(&b'.') {
            i += 1;
            let mut p = 0usize;
            while let Some(d) = fmt.get(i).copied().filter(|d| d.is_ascii_digit()) {
                p = p.saturating_mul(10).saturating_add((d - b'0') as usize);
                i += 1;
            }
            precision = Some(p);
        }
        // A declared width or precision asks for bytes the argument does not carry
        // (`format('%2000000000d', 1)` is one statement), so it is charged before the pad
        // exists. The text produced below is charged for the rest, so no byte is billed twice.
        let declared = (width.unwrap_or(0).max(precision.unwrap_or(0))) as u64;
        st.charge_alloc(declared)?;
        declared_total = declared_total.saturating_add(declared);
        let verb = fmt.get(i).copied().unwrap_or(b'%');
        let piece = match verb {
            b'%' => {
                out.push(b'%');
                i += 1;
                continue;
            }
            b'd' | b'i' | b'u' => {
                let n = num_arg(args, next_arg, "format")?;
                next_arg += 1;
                fmt_int(n, width, left, zero, plus, space)
            }
            b'o' | b'x' | b'X' => {
                let n = num_arg(args, next_arg, "format")?;
                next_arg += 1;
                fmt_radix(n, verb, width, left, zero, plus, space)
            }
            b'c' => {
                let n = num_arg(args, next_arg, "format")?;
                next_arg += 1;
                vec![(n as u64 & 0xff) as u8]
            }
            b'f' | b'e' | b'E' | b'g' | b'G' => {
                let n = num_arg(args, next_arg, "format")?;
                next_arg += 1;
                fmt_float(
                    n,
                    verb,
                    FmtFlags {
                        width,
                        precision,
                        left,
                        zero,
                        plus,
                        space,
                    },
                )
            }
            b'q' => {
                let v = arg(args, next_arg);
                next_arg += 1;
                fmt_quote(&v)
            }
            b's' => {
                let v = arg(args, next_arg);
                next_arg += 1;
                match v.to_bytes() {
                    Some(b) => {
                        let mut piece = b.to_vec();
                        if let Some(p) = precision {
                            piece.truncate(p);
                        }
                        piece
                    }
                    None => crate::value::short_describe(&v).into_bytes(),
                }
            }
            other => other.to_string().into_bytes(),
        };
        i += 1;
        let text = String::from_utf8_lossy(&piece).into_owned();
        let text = match width {
            Some(w) if text.len() < w => {
                let pad = w - text.len();
                if left {
                    let mut t = text.clone();
                    t.push_str(&" ".repeat(pad));
                    t
                } else if zero {
                    format!("{}{}", "0".repeat(pad), text)
                } else {
                    format!("{}{}", " ".repeat(pad), text)
                }
            }
            _ => text,
        };
        out.extend_from_slice(text.as_bytes());
    }
    // The text itself, less the width and precision already paid for.
    st.charge_alloc((out.len() as u64).saturating_sub(declared_total))?;
    Ok(one(Value::Str(Rc::new(out))))
}

fn fmt_int(
    n: f64,
    width: Option<usize>,
    left: bool,
    zero: bool,
    plus: bool,
    space: bool,
) -> Vec<u8> {
    let i = to_integer(n);
    let sign = if i < 0 {
        "-"
    } else if plus {
        "+"
    } else if space {
        " "
    } else {
        ""
    };
    let digits: String = i.unsigned_abs().to_string();
    pad_number(sign, &digits, width, left, zero)
}

fn fmt_radix(
    n: f64,
    verb: u8,
    width: Option<usize>,
    left: bool,
    zero: bool,
    plus: bool,
    space: bool,
) -> Vec<u8> {
    let i = to_integer(n) as u128;
    let sign = if i == 0 && n.is_sign_negative() || n.is_sign_negative() && i > 0 {
        "-"
    } else if plus {
        "+"
    } else if space {
        " "
    } else {
        ""
    };
    let digits = match verb {
        b'X' => format!("{i:X}"),
        b'o' => format!("{i:o}"),
        _ => format!("{i:x}"),
    };
    pad_number(sign, &digits, width, left, zero)
}

/// The switches one `%…` verb carries: width, precision, alignment and sign.
struct FmtFlags {
    width: Option<usize>,
    precision: Option<usize>,
    left: bool,
    zero: bool,
    plus: bool,
    space: bool,
}

fn fmt_float(n: f64, verb: u8, f: FmtFlags) -> Vec<u8> {
    let p = f.precision.unwrap_or(6);
    let sign = if n.is_sign_negative() {
        "-"
    } else if f.plus {
        "+"
    } else if f.space {
        " "
    } else {
        ""
    };
    let mag = n.abs();
    let body = match verb {
        b'f' => format!("{mag:.p$}"),
        b'e' | b'E' => {
            let s = format!("{mag:.p$e}");
            if verb == b'E' {
                s.to_uppercase()
            } else {
                s
            }
        }
        _ => format!("{mag}"),
    };
    pad_number(sign, &body, f.width, f.left, f.zero)
}

/// Prepend the sign to the digits. Width, alignment and zero-fill are applied once, by the
/// caller, so a numeric verb is never padded twice.
fn pad_number(
    sign: &str,
    digits: &str,
    _width: Option<usize>,
    _left: bool,
    _zero: bool,
) -> Vec<u8> {
    let mut out = String::new();
    out.push_str(sign);
    out.push_str(digits);
    out.into_bytes()
}

fn fmt_quote(v: &Value) -> Vec<u8> {
    match v {
        Value::Number(n) => format_number(*n).into_bytes(),
        Value::Str(s) => {
            let mut out = vec![b'"'];
            for b in s.iter() {
                match b {
                    b'"' => out.extend_from_slice(b"\\\""),
                    b'\\' => out.extend_from_slice(b"\\\\"),
                    b'\n' => out.extend_from_slice(b"\\n"),
                    b'\r' => out.extend_from_slice(b"\\r"),
                    0 => out.extend_from_slice(b"\\0"),
                    other => out.push(*other),
                }
            }
            out.push(b'"');
            out
        }
        Value::Nil => b"nil".to_vec(),
        other => crate::value::short_describe(other).into_bytes(),
    }
}

// ------------------------------------------------------------------------ math

fn math_abs(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    Ok(one(Value::Number(num_arg(args, 0, "abs")?.abs())))
}

fn math_ceil(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let n = num_arg(args, 0, "ceil")?;
    Ok(one(Value::Number(if n.is_finite() { n.ceil() } else { n })))
}

fn math_floor(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let n = num_arg(args, 0, "floor")?;
    Ok(one(Value::Number(if n.is_finite() {
        n.floor()
    } else {
        n
    })))
}

fn math_sqrt(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    Ok(one(Value::Number(num_arg(args, 0, "sqrt")?.sqrt())))
}

fn math_sin(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    Ok(one(Value::Number(crate::math::sin(num_arg(
        args, 0, "sin",
    )?))))
}

fn math_cos(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    Ok(one(Value::Number(crate::math::cos(num_arg(
        args, 0, "cos",
    )?))))
}

fn math_exp(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    Ok(one(Value::Number(crate::math::exp(num_arg(
        args, 0, "exp",
    )?))))
}

/// `log(x)` — **natural** log only; the reference ignores its second argument.
fn math_log(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let x = num_arg(args, 0, "log")?;
    Ok(one(Value::Number(crate::math::ln(x))))
}

/// `mod(a, b)` — C `fmod`: the result carries the dividend's sign.
fn math_mod(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let a = num_arg(args, 0, "mod")?;
    let b = num_arg(args, 1, "mod")?;
    if b == 0.0 {
        return Ok(one(Value::Number(f64::NAN)));
    }
    Ok(one(Value::Number(a % b)))
}

fn math_max(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    if args.is_empty() {
        return Err(LuaError::runtime(
            "bad argument #1 to `max' (number expected, got no value)",
        ));
    }
    let mut best = num_arg(args, 0, "max")?;
    for i in 1..args.len() {
        let v = num_arg(args, i, "max")?;
        if v > best {
            best = v;
        }
    }
    Ok(one(Value::Number(best)))
}

fn math_min(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    if args.is_empty() {
        return Err(LuaError::runtime(
            "bad argument #1 to `min' (number expected, got no value)",
        ));
    }
    let mut best = num_arg(args, 0, "min")?;
    for i in 1..args.len() {
        let v = num_arg(args, i, "min")?;
        if v < best {
            best = v;
        }
    }
    Ok(one(Value::Number(best)))
}

/// `random([m [, n]])` — a deterministic generator seeded by `randomseed`.
///
/// The reference draws from C `rand()`, whose sequence differs between the CRT the engine
/// links and any Rust implementation, so the *sequence* cannot be identical; determinism is
/// what is promised, recorded in the ledger as a known limitation.
fn math_random(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let seed = st.take_rng();
    let v = match args.len() {
        0 => {
            let (s, x) = next_rand(seed);
            st.set_rng(s);
            x
        }
        1 => {
            let m = num_arg(args, 0, "random")? as i64;
            let (s, x) = next_rand(seed);
            st.set_rng(s);
            ((x * m as f64).floor() + 1.0).min(m as f64)
        }
        _ => {
            let lo = num_arg(args, 0, "random")? as i64;
            let hi = num_arg(args, 1, "random")? as i64;
            let (s, x) = next_rand(seed);
            st.set_rng(s);
            let span = (hi - lo + 1) as f64;
            (x * span).floor() + lo as f64
        }
    };
    Ok(one(Value::Number(v)))
}

fn math_randomseed(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let seed = num_arg(args, 0, "randomseed")?;
    st.set_rng(seed.to_bits() ^ 0x9E37_79B9_7F4A_7C15);
    Ok(Vec::new())
}

fn next_rand(state: u64) -> (u64, f64) {
    let mut x = state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    (x, (x >> 11) as f64 / (1u64 << 53) as f64)
}

// -------------------------------------------------------------------------- os

/// `date(fmt [, time])` — the formats the corpus uses, computed in UTC so the result does
/// not depend on the platform's `localtime`.
fn os_date(st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let fmt = str_arg(args, 0, "date")?;
    let text = String::from_utf8_lossy(&fmt).into_owned();
    let value = num_arg(args, 1, "date").unwrap_or_else(|_| now_secs(st));
    let out = format_date(&text, value);
    Ok(one(Value::Str(lstr(&out))))
}

/// The clock `date()` reads when no time is given. `GdsDefines.lua` seeds the script random
/// stream from it (`randomseed(tonumber(date("%H%M%S")))` for chunks that have no NPC id), so the
/// clock must be the same in every run of the same map. The order:
///
/// 1. `OPENFORCE_LUA_FIXED_TIME=<unix seconds>` when set (tests, replays of a recorded run);
/// 2. the host's clock, [`State::set_clock`] (the script host sets it from the world tick);
/// 3. the epoch (0.0) for a state the host never gave a clock. The VM never reads the wall
///    clock: a script's `date()` is a pure function of the host's inputs (MP-01).
fn now_secs(st: &State) -> f64 {
    if let Some(t) = std::env::var("OPENFORCE_LUA_FIXED_TIME")
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
    {
        return t;
    }
    st.clock().unwrap_or(0.0)
}

fn format_date(fmt: &str, secs: f64) -> String {
    let (y, mo, d, h, mi, s) = civil_from_secs(secs);
    let mut out = String::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('Y') => out.push_str(&format!("{y:04}")),
            Some('y') => out.push_str(&format!("{:02}", y % 100)),
            Some('m') => out.push_str(&format!("{mo:02}")),
            Some('d') => out.push_str(&format!("{d:02}")),
            Some('H') => out.push_str(&format!("{h:02}")),
            Some('M') => out.push_str(&format!("{mi:02}")),
            Some('S') => out.push_str(&format!("{s:02}")),
            Some('%') => out.push('%'),
            Some(other) => out.push(other),
            None => out.push('%'),
        }
    }
    out
}

/// Seconds since the epoch to a civil date and time (Howard Hinnant's algorithm).
fn civil_from_secs(secs: f64) -> (i64, i64, i64, i64, i64, i64) {
    let days = (secs.floor() / 86_400.0) as i64;
    let secs_of_day = secs.floor() as i64 - days * 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let h = secs_of_day / 3_600;
    let mi = (secs_of_day % 3_600) / 60;
    let s = secs_of_day % 60;
    (y, m, d, h, mi, s)
}

fn os_getenv(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let name = str_arg(args, 0, "getenv")?;
    let key = String::from_utf8_lossy(&name).into_owned();
    Ok(one(match std::env::var(&key) {
        Ok(v) => Value::Str(lstr(&v)),
        Err(_) => Value::Nil,
    }))
}

/// `exit(code)` — ends the host process, as the reference's does.
fn os_exit(_st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let code = num_arg(args, 0, "exit").unwrap_or(0.0);
    std::process::exit(code as i32);
}
