// SPDX-License-Identifier: GPL-3.0-or-later
//! The standard library of the 5.5 dialect (`docs/spec/LUA-55-PLAN.md` §6.1).
//!
//! It lives in an **overlay** table of the state's registry, consulted by 5.5 code before
//! the real globals, so loading a 5.5 chunk never changes what a 4.0 script or the host
//! sees under `type`, `tostring`, `next`, `print`, ... The 4.0 compat globals (`strfind`,
//! `getn`, `tinsert`, `foreach`, ...) stay where the engine put them and are visible to 5.5
//! code as plain globals.
//!
//! Not provided (ours): `coroutine` (a tree walker has no stack switching), `io`/`os`
//! beyond the engine's own, `string.dump`.

use std::cell::RefCell;
use std::rc::Rc;

use crate::error::{LuaError, LuaErrorKind, R};
use crate::interp55::{binary, call, index, meta, normalise, tostr};
use crate::value::{clone_of, truthy, LuaFn, LuaString, Table, UserData, Value, TABLE_CELL_BYTES};
use crate::vm::State;

type TableRef = Rc<RefCell<Table>>;

/// A 5.5-aware native: sees integers and booleans as they are.
pub struct Native55(NativeBody);

type NativeBody = Box<dyn Fn(&mut State, &[Value]) -> R<Vec<Value>>>;

impl LuaFn for Native55 {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        (self.0)(st, args)
    }
    fn raw_values(&self) -> bool {
        true
    }
}

fn nat(f: impl Fn(&mut State, &[Value]) -> R<Vec<Value>> + 'static) -> Value {
    Value::Function(Rc::new(Native55(Box::new(f))))
}

fn rt(m: impl Into<String>) -> LuaError {
    LuaError::runtime(m)
}

/// `line N: ` for the call at `level` (1 is where `error` was called), when the state keeps
/// that frame's line; empty when the level is out of reach or has no line yet.
fn where_level(st: &State, level: i64) -> String {
    if level <= 0 {
        return String::new();
    }
    let frames = st.frames();
    let Some(frame) = frames
        .len()
        .checked_sub(level as usize)
        .and_then(|i| frames.get(i))
    else {
        return String::new();
    };
    if frame.line == 0 {
        String::new()
    } else {
        format!("line {}: ", frame.line)
    }
}

/// Raise `value` as a 5.5 error object, unchanged (no position): what `assert` does.
/// A non-string object's message is a description a host can print when the error
/// escapes.
fn raise_object(value: Value) -> LuaError {
    let value = if value.is_nil() {
        Value::str("nil")
    } else {
        value
    };
    let msg = match &value {
        Value::Str(s) => String::from_utf8_lossy(s).into_owned(),
        other => format!("(error object is a {} value)", other.type_name()),
    };
    LuaError::runtime(msg).with_object(value)
}

/// Raise `value` as `error(v, level)` does: a string gets the position prefix of the
/// call at `level` (0 = none); any other value is the object, unchanged; a nil becomes
/// the string `"nil"` without a prefix.
fn raise_error(st: &mut State, value: Value, level: i64) -> LuaError {
    if value.is_nil() {
        return raise_object(value);
    }
    match value {
        Value::Str(s) => {
            let text = String::from_utf8_lossy(&s).into_owned();
            let msg = format!("{}{text}", where_level(st, level));
            LuaError::runtime(msg.clone()).with_object(Value::str(&msg))
        }
        other => raise_object(other),
    }
}
fn arg(a: &[Value], i: usize) -> Value {
    a.get(i).map(clone_of).unwrap_or(Value::Nil)
}

fn tab(a: &[Value], i: usize, who: &str) -> R<TableRef> {
    match a.get(i) {
        Some(Value::Table(t)) => Ok(Rc::clone(t)),
        o => Err(rt(format!(
            "bad argument #{} to '{who}' (table expected, got {})",
            i + 1,
            o.map_or("no value", |v| v.type_name())
        ))),
    }
}

fn int(a: &[Value], i: usize, who: &str) -> R<i64> {
    match a.get(i) {
        Some(v) => v.as_integer().ok_or_else(|| {
            rt(format!(
                "bad argument #{} to '{who}' (number has no integer representation)",
                i + 1
            ))
        }),
        None => Err(rt(format!(
            "bad argument #{} to '{who}' (number expected, got no value)",
            i + 1
        ))),
    }
}

fn opt_int(a: &[Value], i: usize, who: &str, d: i64) -> R<i64> {
    if arg(a, i).is_nil() {
        Ok(d)
    } else {
        int(a, i, who)
    }
}

fn num(a: &[Value], i: usize, who: &str) -> R<f64> {
    arg(a, i).as_number().ok_or_else(|| {
        rt(format!(
            "bad argument #{} to '{who}' (number expected, got {})",
            i + 1,
            a.get(i).map_or("no value", |v| v.type_name())
        ))
    })
}

fn set(t: &TableRef, k: Value, v: Value) {
    let _ = t.borrow_mut().raw_set(k, v);
}

fn setf(t: &TableRef, name: &str, v: Value) {
    set(t, Value::str(name), v);
}

fn len_of(st: &mut State, v: &Value) -> R<i64> {
    match crate::interp55::unary(st, crate::ast55::UnOp::Len, clone_of(v))? {
        Value::Int(i) => Ok(i),
        o => o
            .as_integer()
            .ok_or_else(|| rt("object length is not an integer")),
    }
}

// ---------------------------------------------------------------- state plumbing

fn registry_table(st: &State, key: &str) -> Option<TableRef> {
    st.registry().borrow().raw_get(&Value::str(key)).as_table()
}

/// The overlay of 5.5 builtins; installs it on first use.
pub fn overlay(st: &mut State) -> TableRef {
    if let Some(t) = registry_table(st, "lua55.G") {
        return t;
    }
    let g = Table::shared();
    st.registry()
        .borrow_mut()
        .raw_set(Value::str("lua55.G"), Value::Table(Rc::clone(&g)))
        .ok();
    install(st, &g);
    g
}

/// Make sure the overlay exists.
pub fn ensure(st: &mut State) {
    overlay(st);
}

/// The `string` library table (also what string values index into).
pub fn string_lib(st: &mut State) -> TableRef {
    if let Some(t) = registry_table(st, "lua55.string") {
        return t;
    }
    overlay(st);
    registry_table(st, "lua55.string").unwrap_or_else(Table::shared)
}

/// `next` as a function value.
pub fn next_fn() -> Value {
    nat(|_, a| {
        let t = tab(a, 0, "next")?;
        let k = arg(a, 1);
        let r = t
            .borrow()
            .raw_next(if k.is_nil() { None } else { Some(&k) });
        match r {
            Some(Some((k, v))) => Ok(vec![k, v]),
            Some(None) => Ok(vec![Value::Nil]),
            None => Err(rt("invalid key to 'next'")),
        }
    })
}

fn global(st: &State, name: &str) -> Value {
    st.get_global(name)
}

/// A 4.0 native re-exported under a 5.5 name, with the host-boundary normalisation.
fn old(st: &State, name: &str) -> Value {
    global(st, name)
}

// ------------------------------------------------------------------------ install

fn install(st: &mut State, g: &TableRef) {
    let reg = |t: &TableRef, n: &str, v: Value| setf(t, n, v);

    reg(g, "next", next_fn());
    reg(
        g,
        "pairs",
        nat(|st, a| {
            let t = arg(a, 0);
            if let Some(h) = meta(&t, "__pairs") {
                let mut r = call(st, &h, vec![t])?;
                r.resize(3, Value::Nil);
                return Ok(r);
            }
            tab(a, 0, "pairs")?;
            Ok(vec![next_fn(), t, Value::Nil])
        }),
    );
    reg(
        g,
        "ipairs",
        nat(|_, a| {
            let t = arg(a, 0);
            let it = nat(|st, a| {
                let i = int(a, 1, "ipairs")?.wrapping_add(1);
                let v = index(st, &arg(a, 0), Value::Int(i))?;
                Ok(if v.is_nil() {
                    vec![Value::Nil]
                } else {
                    vec![Value::Int(i), v]
                })
            });
            Ok(vec![it, t, Value::Int(0)])
        }),
    );
    reg(
        g,
        "select",
        nat(|_, a| {
            let n = arg(a, 0);
            if let Value::Str(s) = &n {
                if s.as_slice() == b"#" {
                    return Ok(vec![Value::Int(a.len() as i64 - 1)]);
                }
            }
            let n = int(a, 0, "select")?;
            let count = a.len() as i64 - 1;
            let start = if n < 0 { count + n } else { n - 1 };
            if start < 0 {
                return Err(rt("bad argument #1 to 'select' (index out of range)"));
            }
            Ok(a.iter().skip(1 + start as usize).cloned().collect())
        }),
    );
    reg(
        g,
        "pcall",
        nat(|st, a| {
            let f = arg(a, 0);
            match call(st, &f, a.iter().skip(1).cloned().collect()) {
                Ok(mut r) => {
                    r.insert(0, Value::Bool(true));
                    Ok(r)
                }
                // A budget stop is the host cutting the script off, not an error to swallow.
                Err(e) if e.kind == LuaErrorKind::Limit => Err(e),
                Err(e) => Ok(vec![Value::Bool(false), e.error_value()]),
            }
        }),
    );
    reg(
        g,
        "xpcall",
        nat(|st, a| {
            let f = arg(a, 0);
            let h = arg(a, 1);
            match call(st, &f, a.iter().skip(2).cloned().collect()) {
                Ok(mut r) => {
                    r.insert(0, Value::Bool(true));
                    Ok(r)
                }
                Err(e) if e.kind == LuaErrorKind::Limit => Err(e),
                Err(e) => {
                    let object = e.error_value();
                    match call(st, &h, vec![object]) {
                        Ok(mut r) => {
                            r.insert(0, Value::Bool(false));
                            Ok(r)
                        }
                        Err(he) if he.kind == LuaErrorKind::Limit => Err(he),
                        Err(he) => Ok(vec![Value::Bool(false), he.error_value()]),
                    }
                }
            }
        }),
    );
    reg(
        g,
        "error",
        nat(|st, a| {
            let value = arg(a, 0);
            let level = opt_int(a, 1, "error", 1)?;
            Err(raise_error(st, value, level))
        }),
    );
    reg(
        g,
        "assert",
        nat(|_, a| {
            if truthy(&arg(a, 0)) {
                return Ok(a.to_vec());
            }
            // assert adds no position: the message is the error object as given (the
            // default when absent, nil when explicitly nil - the reference's settop(1)).
            let value = match a.get(1) {
                Some(v) => clone_of(v),
                None => Value::str("assertion failed!"),
            };
            Err(raise_object(value))
        }),
    );
    reg(
        g,
        "setmetatable",
        nat(|_, a| {
            let t = tab(a, 0, "setmetatable")?;
            let mt = match arg(a, 1) {
                Value::Nil => None,
                Value::Table(m) => Some(m),
                _ => {
                    return Err(rt(
                        "bad argument #2 to 'setmetatable' (nil or table expected)",
                    ))
                }
            };
            if let Some(old) = t.borrow().metatable() {
                if !old.borrow().raw_get(&Value::str("__metatable")).is_nil() {
                    return Err(rt("cannot change a protected metatable"));
                }
            }
            t.borrow_mut().set_metatable(mt);
            Ok(vec![Value::Table(t)])
        }),
    );
    reg(
        g,
        "getmetatable",
        nat(|st, a| {
            let v = arg(a, 0);
            let mt = match &v {
                Value::Table(t) => t.borrow().metatable(),
                Value::Str(_) => {
                    let m = Table::shared();
                    setf(&m, "__index", Value::Table(string_lib(st)));
                    Some(m)
                }
                _ => None,
            };
            Ok(vec![match mt {
                None => Value::Nil,
                Some(m) => {
                    let p = m.borrow().raw_get(&Value::str("__metatable"));
                    if p.is_nil() {
                        Value::Table(m)
                    } else {
                        p
                    }
                }
            }])
        }),
    );
    reg(
        g,
        "rawequal",
        nat(|_, a| {
            Ok(vec![Value::Bool(crate::value::values_equal(
                &arg(a, 0),
                &arg(a, 1),
            ))])
        }),
    );
    reg(
        g,
        "rawlen",
        nat(|_, a| match arg(a, 0) {
            Value::Table(t) => Ok(vec![Value::Int(t.borrow().array_len())]),
            Value::Str(s) => Ok(vec![Value::Int(s.len() as i64)]),
            _ => Err(rt("table or string expected")),
        }),
    );
    reg(
        g,
        "type",
        nat(|_, a| match a.first() {
            Some(v) => Ok(vec![Value::str(v.type_name())]),
            None => Err(rt("bad argument #1 to 'type' (value expected)")),
        }),
    );
    reg(
        g,
        "tostring",
        nat(|st, a| Ok(vec![Value::Str(tostr(st, &arg(a, 0))?)])),
    );
    reg(g, "tonumber", nat(|_, a| Ok(vec![tonumber(a)])));
    reg(
        g,
        "print",
        nat(|st, a| {
            let mut line = String::new();
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    line.push('\t');
                }
                line.push_str(&String::from_utf8_lossy(&tostr(st, v)?));
            }
            line.push('\n');
            st.write_output(&line);
            Ok(Vec::new())
        }),
    );
    let unpack = nat(unpack_impl);
    reg(g, "unpack", unpack.clone());

    // ---- string
    let s = Table::shared();
    for (new, oldname) in [
        ("len", "strlen"),
        ("sub", "strsub"),
        ("lower", "strlower"),
        ("upper", "strupper"),
        ("rep", "strrep"),
        ("byte", "strbyte"),
        ("char", "strchar"),
        ("find", "strfind"),
        ("gsub", "gsub"),
    ] {
        let f = old(st, oldname);
        if !f.is_nil() {
            setf(&s, new, f);
        }
    }
    let fmt = old(st, "format");
    setf(
        &s,
        "format",
        nat(move |st, a| {
            let mut conv: Vec<Value> = Vec::with_capacity(a.len());
            for v in a {
                conv.push(match v {
                    // `%s` of a boolean or of a table with `__tostring`.
                    Value::Bool(_) => Value::Str(tostr(st, v)?),
                    Value::Table(_) if meta(v, "__tostring").is_some() => Value::Str(tostr(st, v)?),
                    other => normalise(other),
                });
            }
            call(st, &fmt, conv)
        }),
    );
    setf(
        &s,
        "reverse",
        nat(|_, a| {
            let mut b = arg(a, 0)
                .to_bytes()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            b.reverse();
            Ok(vec![Value::Str(Rc::new(b))])
        }),
    );
    let find = old(st, "strfind");
    let find2 = find.clone();
    setf(
        &s,
        "match",
        nat(move |st, a| {
            let subject = arg(a, 0).to_bytes().unwrap_or_default();
            let mut args: Vec<Value> = a.iter().map(normalise).collect();
            args.truncate(3);
            let r = call(st, &find, args)?;
            Ok(match_result(&subject, r))
        }),
    );
    setf(
        &s,
        "gmatch",
        nat(move |_, a| {
            let subject = arg(a, 0);
            let pat = arg(a, 1);
            let pos = Rc::new(RefCell::new(1i64));
            let find = find2.clone();
            Ok(vec![nat(move |st, _| {
                let sub = subject.to_bytes().unwrap_or_default();
                let p = *pos.borrow();
                if p as usize > sub.len() + 1 {
                    return Ok(vec![Value::Nil]);
                }
                let r = call(
                    st,
                    &find,
                    vec![subject.clone(), pat.clone(), Value::Number(p as f64)],
                )?;
                let (Some(a0), Some(a1)) = (
                    r.first().and_then(|v| v.as_integer()),
                    r.get(1).and_then(|v| v.as_integer()),
                ) else {
                    *pos.borrow_mut() = sub.len() as i64 + 2;
                    return Ok(vec![Value::Nil]);
                };
                // An empty match must still advance.
                *pos.borrow_mut() = if a1 < a0 { a0 + 1 } else { a1 + 1 };
                Ok(match_result(&sub, r))
            })])
        }),
    );
    setf(
        &s,
        "pack",
        nat(|st, a| {
            let fmt = utf8_bytes(&arg(a, 0), 0, "pack")?;
            let ops = parse_pack_format(&fmt)?;
            let mut out: Vec<u8> = Vec::new();
            let mut argi = 1usize;
            for op in &ops {
                let pad = pack_padding(out.len(), op.align);
                if out.len().saturating_add(pad) > PACK_MAXTOTAL {
                    return Err(rt("format result too large"));
                }
                if pad > 0 {
                    st.charge_alloc(pad as u64)?;
                    out.resize(out.len() + pad, 0);
                }
                match &op.item {
                    PackItem::Align => {}
                    PackItem::Padding => {
                        st.charge_alloc(1)?;
                        out.push(0);
                    }
                    PackItem::Int { size, signed } => {
                        let v = int(a, argi, "pack")?;
                        if !pack_fits(v, *size, *signed) {
                            return Err(rt(format!(
                                "bad argument #{} to 'pack' (integer overflow)",
                                argi + 1
                            )));
                        }
                        st.charge_alloc(*size as u64)?;
                        write_uint(&mut out, v as u128, *size, op.little);
                        argi += 1;
                    }
                    PackItem::Float { size } => {
                        let v = num(a, argi, "pack")?;
                        st.charge_alloc(*size as u64)?;
                        write_uint(&mut out, float_bits(v, *size), *size, op.little);
                        argi += 1;
                    }
                    PackItem::Fixed(size) => {
                        let text = str_bytes(&arg(a, argi), argi, "pack")?;
                        if text.len() > *size {
                            return Err(rt(format!(
                                "bad argument #{} to 'pack' (string longer than given size)",
                                argi + 1
                            )));
                        }
                        st.charge_alloc(*size as u64)?;
                        out.extend_from_slice(&text);
                        out.resize(out.len() + (*size - text.len()), 0);
                        argi += 1;
                    }
                    PackItem::ZeroTerm => {
                        let text = str_bytes(&arg(a, argi), argi, "pack")?;
                        if text.contains(&0) {
                            return Err(rt(format!(
                                "bad argument #{} to 'pack' (string contains zeros)",
                                argi + 1
                            )));
                        }
                        st.charge_alloc(text.len() as u64 + 1)?;
                        out.extend_from_slice(&text);
                        out.push(0);
                        argi += 1;
                    }
                    PackItem::Sized(size) => {
                        let text = str_bytes(&arg(a, argi), argi, "pack")?;
                        let len = text.len();
                        if !pack_fits(len as i64, *size, false)
                            || (*size < 8 && len as u64 >= 1u64 << (8 * size))
                        {
                            return Err(rt(format!(
                                "bad argument #{} to 'pack' (string length does not fit in given size)",
                                argi + 1
                            )));
                        }
                        st.charge_alloc((*size).saturating_add(len) as u64)?;
                        write_uint(&mut out, len as u128, *size, op.little);
                        out.extend_from_slice(&text);
                        argi += 1;
                    }
                }
            }
            Ok(vec![Value::Str(Rc::new(out))])
        }),
    );
    setf(
        &s,
        "packsize",
        nat(|_, a| {
            let fmt = utf8_bytes(&arg(a, 0), 0, "packsize")?;
            let ops = parse_pack_format(&fmt)?;
            let mut total = 0usize;
            for op in &ops {
                total = pack_total(total, pack_padding(total, op.align))?;
                match &op.item {
                    PackItem::Align => {}
                    PackItem::Padding => total = pack_total(total, 1)?,
                    PackItem::Int { size, .. }
                    | PackItem::Float { size }
                    | PackItem::Fixed(size) => total = pack_total(total, *size)?,
                    PackItem::Sized(_) | PackItem::ZeroTerm => {
                        return Err(rt("variable-length format"))
                    }
                }
            }
            Ok(vec![Value::Int(total as i64)])
        }),
    );
    setf(
        &s,
        "unpack",
        nat(|_, a| {
            let fmt = utf8_bytes(&arg(a, 0), 0, "unpack")?;
            let data = utf8_bytes(&arg(a, 1), 1, "unpack")?;
            let ops = parse_pack_format(&fmt)?;
            let len = data.len();
            let pos = posrelat(opt_int(a, 2, "unpack", 1)?, len);
            if pos < 1 || pos > len as i64 + 1 {
                return Err(rt(
                    "bad argument #3 to 'unpack' (initial position out of string)",
                ));
            }
            let mut at = (pos - 1) as usize;
            let mut out: Vec<Value> = Vec::new();
            for op in &ops {
                let pad = pack_padding(at, op.align);
                unpack_need(len, at, pad)?;
                at += pad;
                match &op.item {
                    PackItem::Align => {}
                    PackItem::Padding => {
                        unpack_need(len, at, 1)?;
                        at += 1;
                    }
                    PackItem::Int { size, signed } => {
                        unpack_need(len, at, *size)?;
                        let v = read_uint(&data, at, *size, op.little);
                        out.push(Value::Int(unpack_int(v, *size, *signed)));
                        at += size;
                    }
                    PackItem::Float { size } => {
                        unpack_need(len, at, *size)?;
                        let bits = read_uint(&data, at, *size, op.little) as u64;
                        out.push(Value::Number(if *size == 4 {
                            f32::from_bits(bits as u32) as f64
                        } else {
                            f64::from_bits(bits)
                        }));
                        at += size;
                    }
                    PackItem::Fixed(size) => {
                        unpack_need(len, at, *size)?;
                        let piece = data.get(at..at + size).unwrap_or(&[]).to_vec();
                        out.push(Value::Str(Rc::new(piece)));
                        at += size;
                    }
                    PackItem::ZeroTerm => {
                        let rest = data.get(at..).unwrap_or(&[]);
                        let end = rest
                            .iter()
                            .position(|b| *b == 0)
                            .ok_or_else(|| rt("unfinished string for format 'z'"))?;
                        out.push(Value::Str(Rc::new(rest.get(..end).unwrap_or(&[]).to_vec())));
                        at += end + 1;
                    }
                    PackItem::Sized(size) => {
                        unpack_need(len, at, *size)?;
                        let n = read_uint(&data, at, *size, op.little);
                        at += size;
                        let n = usize::try_from(n).map_err(|_| rt("data string too short"))?;
                        unpack_need(len, at, n)?;
                        out.push(Value::Str(Rc::new(
                            data.get(at..at + n).unwrap_or(&[]).to_vec(),
                        )));
                        at += n;
                    }
                }
            }
            out.push(Value::Int(at as i64 + 1));
            Ok(out)
        }),
    );
    st.registry()
        .borrow_mut()
        .raw_set(Value::str("lua55.string"), Value::Table(Rc::clone(&s)))
        .ok();
    reg(g, "string", Value::Table(s));

    // ---- table
    let t = Table::shared();
    setf(
        &t,
        "insert",
        nat(|st, a| {
            let tb = tab(a, 0, "insert")?;
            let n = len_of(st, &arg(a, 0))?;
            let (pos, v) = match a.len() {
                2 => (n + 1, arg(a, 1)),
                3 => (int(a, 1, "insert")?, arg(a, 2)),
                _ => return Err(rt("wrong number of arguments to 'insert'")),
            };
            if pos < 1 || pos > n + 1 {
                return Err(rt("bad argument #2 to 'insert' (position out of bounds)"));
            }
            let mut i = n;
            while i >= pos {
                let moved = tb.borrow().raw_get(&Value::Int(i));
                tb_set(st, &tb, Value::Int(i + 1), moved)?;
                i -= 1;
            }
            tb_set(st, &tb, Value::Int(pos), v)?;
            Ok(Vec::new())
        }),
    );
    setf(
        &t,
        "remove",
        nat(|st, a| {
            let tb = tab(a, 0, "remove")?;
            let n = len_of(st, &arg(a, 0))?;
            let pos = opt_int(a, 1, "remove", n)?;
            if a.len() > 1 && n + 1 != pos && (pos < 1 || pos > n + 1) && !(n == 0 && pos == 0) {
                return Err(rt("bad argument #2 to 'remove' (position out of bounds)"));
            }
            let v = tb.borrow().raw_get(&Value::Int(pos));
            let mut i = pos;
            while i < n {
                let nxt = tb.borrow().raw_get(&Value::Int(i + 1));
                tb_set(st, &tb, Value::Int(i), nxt)?;
                i += 1;
            }
            if pos >= 1 && pos <= n {
                tb_set(st, &tb, Value::Int(n), Value::Nil)?;
            }
            Ok(vec![v])
        }),
    );
    setf(
        &t,
        "concat",
        nat(|st, a| {
            let tb = tab(a, 0, "concat")?;
            let sep = arg(a, 1)
                .to_bytes()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            let i = opt_int(a, 2, "concat", 1)?;
            let j = if arg(a, 3).is_nil() {
                len_of(st, &arg(a, 0))?
            } else {
                int(a, 3, "concat")?
            };
            let mut out: Vec<u8> = Vec::new();
            let mut k = i;
            while k <= j {
                let v = tb.borrow().raw_get(&Value::Int(k));
                match &v {
                    Value::Str(_) | Value::Int(_) | Value::Number(_) => {
                        out.extend_from_slice(&v.to_bytes().unwrap_or_default());
                    }
                    o => {
                        return Err(rt(format!(
                            "invalid value (at index {k}) in table for 'concat' ({})",
                            o.type_name()
                        )))
                    }
                }
                if k < j {
                    out.extend_from_slice(&sep);
                }
                k += 1;
            }
            st.charge_alloc(out.len() as u64)?;
            Ok(vec![Value::Str(Rc::new(out))])
        }),
    );
    setf(&t, "unpack", unpack);
    setf(
        &t,
        "pack",
        nat(|st, a| {
            let tb = Table::shared();
            st.charge_alloc(TABLE_CELL_BYTES.saturating_mul(a.len() as u64 + 1))?;
            for (i, v) in a.iter().enumerate() {
                set(&tb, Value::Int(i as i64 + 1), clone_of(v));
            }
            setf(&tb, "n", Value::Int(a.len() as i64));
            Ok(vec![Value::Table(tb)])
        }),
    );
    setf(
        &t,
        "move",
        nat(|st, a| {
            let a1 = tab(a, 0, "move")?;
            let (f, e, tpos) = (int(a, 1, "move")?, int(a, 2, "move")?, int(a, 3, "move")?);
            let a2 = if arg(a, 4).is_nil() {
                Rc::clone(&a1)
            } else {
                tab(a, 4, "move")?
            };
            if e >= f {
                let idx: Vec<i64> = if tpos > e || tpos <= f || !Rc::ptr_eq(&a1, &a2) {
                    (0..=e - f).collect()
                } else {
                    (0..=e - f).rev().collect()
                };
                for i in idx {
                    let v = a1.borrow().raw_get(&Value::Int(f + i));
                    tb_set(st, &a2, Value::Int(tpos + i), v)?;
                }
            }
            Ok(vec![Value::Table(a2)])
        }),
    );
    setf(
        &t,
        "sort",
        nat(|st, a| {
            let tb = tab(a, 0, "sort")?;
            let n = len_of(st, &arg(a, 0))?;
            let comp = arg(a, 1);
            let mut items: Vec<Value> = (1..=n)
                .map(|i| tb.borrow().raw_get(&Value::Int(i)))
                .collect();
            items = merge_sort(st, items, &comp)?;
            for (i, v) in items.into_iter().enumerate() {
                tb_set(st, &tb, Value::Int(i as i64 + 1), v)?;
            }
            Ok(Vec::new())
        }),
    );
    reg(g, "table", Value::Table(t));

    // ---- load / require (the sandbox: source strings and the host's own module files)
    reg(
        g,
        "load",
        nat(|st, a| {
            let mode = arg(a, 2);
            if let Value::Str(m) = &mode {
                if !m.contains(&b't') {
                    return Ok(vec![
                        Value::Nil,
                        Value::str("attempt to load a binary chunk (mode is 'b')"),
                    ]);
                }
            }
            let text = match arg(a, 0) {
                Value::Str(s) => (*s).clone(),
                f @ Value::Function(_) => {
                    // The reader form: the function returns the chunk piece by piece.
                    let mut out: Vec<u8> = Vec::new();
                    loop {
                        // A reader is arbitrary code: one step per piece, so the host's
                        // step budget stops a reader that never returns nil.
                        crate::interp::charge_step(st)?;
                        let piece = call(st, &f, Vec::new())?;
                        match piece.first() {
                            None | Some(Value::Nil) => break,
                            Some(v) => match v.to_bytes() {
                                Some(b) if !b.is_empty() => {
                                    st.charge_alloc(b.len() as u64)?;
                                    out.extend_from_slice(&b);
                                }
                                Some(_) => break,
                                None => return Err(rt("reader function must return a string")),
                            },
                        }
                    }
                    out
                }
                other => {
                    return Err(rt(format!(
                        "bad argument #1 to 'load' (function expected, got {})",
                        other.type_name()
                    )))
                }
            };
            if text.starts_with(b"\x1b") {
                return Ok(vec![
                    Value::Nil,
                    Value::str("attempt to load a binary chunk"),
                ]);
            }
            let chunkname = match arg(a, 1) {
                Value::Str(s) => String::from_utf8_lossy(&s).into_owned(),
                _ => "=(load)".to_string(),
            };
            let env = match arg(a, 3) {
                // Only an absent (nil) env means the default one; any other value is the
                // chunk's _ENV as given, even a non-table (indexing it then raises).
                Value::Nil => None,
                v => Some(v),
            };
            match crate::parse55(&chunkname, &text, crate::lex::Dialect::Lua55) {
                Ok(chunk) => Ok(vec![crate::interp55::chunk_function_env(
                    st,
                    &chunk,
                    crate::lex::Dialect::Lua55,
                    env,
                )]),
                Err(e) => Ok(vec![Value::Nil, Value::str(&e.message)]),
            }
        }),
    );
    let loaded = Table::shared();
    let _ = st.registry().borrow_mut().raw_set(
        Value::str("lua55.package.loaded"),
        Value::Table(Rc::clone(&loaded)),
    );
    let pkg = Table::shared();
    setf(&pkg, "loaded", Value::Table(loaded));
    reg(g, "package", Value::Table(pkg));
    reg(
        g,
        "require",
        nat(|st, a| {
            let name = String::from_utf8_lossy(&str_bytes(&arg(a, 0), 0, "require")?).into_owned();
            // The loader resolves the name to a mod's own file; the resolved key is what
            // `package.loaded` holds, so two mods' modules of one name stay apart.
            let Some(m) = module_source(st, &name) else {
                return Err(rt(format!("module '{name}' not found")));
            };
            let loaded = package_loaded(st);
            let key = Value::str(&m.key);
            let have = loaded.borrow().raw_get(&key);
            if !have.is_nil() {
                return Ok(vec![have]);
            }
            let loading = loading_table(st);
            if !loading.borrow().raw_get(&key).is_nil() {
                return Err(rt(format!(
                    "loop or previous error loading module '{}'",
                    m.key
                )));
            }
            let _ = loading.borrow_mut().raw_set(key.clone(), Value::Bool(true));
            // The caller's dialect: require only exists in the 5.5 library, so an unmarked
            // module runs as 5.5; an explicit 5.0 marker still routes it to `run50`.
            let chunkname = format!("file `{}'", m.key);
            let r = if crate::lex::wants_lua50(&m.source) {
                crate::run50(st, &chunkname, &m.source)
            } else {
                crate::run55(st, &chunkname, &m.source)
            };
            let _ = loading.borrow_mut().raw_set(key.clone(), Value::Nil);
            match r {
                Ok(vals) => {
                    let v = vals.first().cloned().unwrap_or(Value::Nil);
                    if !v.is_nil() {
                        let _ = loaded.borrow_mut().raw_set(key.clone(), v);
                    } else if loaded.borrow().raw_get(&key).is_nil() {
                        let _ = loaded.borrow_mut().raw_set(key.clone(), Value::Bool(true));
                    }
                    Ok(vec![loaded.borrow().raw_get(&key)])
                }
                Err(e) => {
                    let _ = loaded.borrow_mut().raw_set(key, Value::Nil);
                    Err(e)
                }
            }
        }),
    );

    // ---- math
    let m = Table::shared();
    setf(&m, "pi", Value::Number(std::f64::consts::PI));
    setf(&m, "huge", Value::Number(f64::INFINITY));
    setf(&m, "maxinteger", Value::Int(i64::MAX));
    setf(&m, "mininteger", Value::Int(i64::MIN));
    macro_rules! f1 {
        ($name:expr, $op:expr) => {
            setf(
                &m,
                $name,
                nat(|_, a| Ok(vec![Value::Number($op(num(a, 0, $name)?))])),
            );
        };
    }
    f1!("sqrt", f64::sqrt);
    f1!("sin", crate::math::sin);
    f1!("cos", crate::math::cos);
    f1!("tan", crate::math::tan);
    f1!("asin", crate::math::asin);
    f1!("acos", crate::math::acos);
    f1!("exp", crate::math::exp);
    setf(
        &m,
        "atan",
        nat(|_, a| {
            let y = num(a, 0, "atan")?;
            let x = if arg(a, 1).is_nil() {
                1.0
            } else {
                num(a, 1, "atan")?
            };
            Ok(vec![Value::Number(crate::math::atan2(y, x))])
        }),
    );
    setf(
        &m,
        "log",
        nat(|_, a| {
            let x = num(a, 0, "log")?;
            Ok(vec![Value::Number(if arg(a, 1).is_nil() {
                crate::math::ln(x)
            } else {
                let b = num(a, 1, "log")?;
                if b == 2.0 {
                    crate::math::log2(x)
                } else if b == 10.0 {
                    crate::math::log10(x)
                } else {
                    crate::math::ln(x) / crate::math::ln(b)
                }
            })])
        }),
    );
    let rounded = |v: f64| match crate::num::float_to_integer(v) {
        Some(i) => Value::Int(i),
        None => Value::Number(v),
    };
    setf(
        &m,
        "floor",
        nat(move |_, a| {
            Ok(vec![match arg(a, 0) {
                Value::Int(i) => Value::Int(i),
                _ => rounded(num(a, 0, "floor")?.floor()),
            }])
        }),
    );
    setf(
        &m,
        "ceil",
        nat(move |_, a| {
            Ok(vec![match arg(a, 0) {
                Value::Int(i) => Value::Int(i),
                _ => rounded(num(a, 0, "ceil")?.ceil()),
            }])
        }),
    );
    setf(
        &m,
        "abs",
        nat(|_, a| {
            Ok(vec![match arg(a, 0) {
                Value::Int(i) => Value::Int(i.wrapping_abs()),
                _ => Value::Number(num(a, 0, "abs")?.abs()),
            }])
        }),
    );
    setf(
        &m,
        "fmod",
        nat(|_, a| {
            Ok(vec![match (arg(a, 0), arg(a, 1)) {
                (Value::Int(x), Value::Int(y)) => {
                    if y == 0 {
                        return Err(rt("bad argument #2 to 'fmod' (zero)"));
                    }
                    Value::Int(x.wrapping_rem(y))
                }
                _ => Value::Number(num(a, 0, "fmod")? % num(a, 1, "fmod")?),
            }])
        }),
    );
    setf(
        &m,
        "modf",
        nat(|_, a| {
            let x = num(a, 0, "modf")?;
            let ip = x.trunc();
            Ok(vec![
                Value::Number(ip),
                Value::Number(if x.is_infinite() { 0.0 } else { x - ip }),
            ])
        }),
    );
    setf(
        &m,
        "tointeger",
        nat(|_, a| {
            Ok(vec![match arg(a, 0) {
                Value::Int(i) => Value::Int(i),
                Value::Number(n) => crate::num::float_to_integer(n).map_or(Value::Nil, Value::Int),
                _ => Value::Nil,
            }])
        }),
    );
    setf(
        &m,
        "type",
        nat(|_, a| {
            Ok(vec![match arg(a, 0) {
                Value::Int(_) => Value::str("integer"),
                Value::Number(_) => Value::str("float"),
                _ => Value::Nil,
            }])
        }),
    );
    setf(&m, "max", nat(|st, a| extremum(st, a, "max", true)));
    setf(&m, "min", nat(|st, a| extremum(st, a, "min", false)));
    let rnd = old(st, "random");
    setf(
        &m,
        "random",
        nat(move |st, a| {
            let ints = a.iter().all(|v| matches!(v, Value::Int(_)));
            let r = call(st, &rnd, a.to_vec())?;
            Ok(r.into_iter()
                .map(|v| match v {
                    Value::Number(n) if ints && !a.is_empty() => Value::Int(n as i64),
                    o => o,
                })
                .collect())
        }),
    );
    let seed = old(st, "randomseed");
    setf(
        &m,
        "randomseed",
        nat(move |st, a| call(st, &seed, a.to_vec())),
    );
    reg(g, "math", Value::Table(m));

    // ---- utf8 (§6.6): basic UTF-8 handling, up to the original 6-byte encoding.
    let u = Table::shared();
    setf(
        &u,
        "char",
        nat(|st, a| {
            let mut out: Vec<u8> = Vec::new();
            for k in 0..a.len() {
                let cp = int(a, k, "char")?;
                if !(0..=0x7FFF_FFFF).contains(&cp) || !utf8_encode(cp as u32, &mut out) {
                    return Err(rt(format!(
                        "bad argument #{} to 'char' (value out of range)",
                        k + 1
                    )));
                }
            }
            st.charge_alloc(out.len() as u64)?;
            Ok(vec![Value::Str(Rc::new(out))])
        }),
    );
    setf(
        &u,
        "charpattern",
        Value::Str(Rc::new(b"[\0-\x7F\xC2-\xFD][\x80-\xBF]*".to_vec())),
    );
    setf(
        &u,
        "codes",
        nat(|_, a| {
            let s = arg(a, 0);
            utf8_bytes(&s, 0, "codes")?;
            let lax = truthy(&arg(a, 1));
            let it = nat(move |_, a| {
                let bytes = arg(a, 0).to_bytes().unwrap_or_default();
                let len = bytes.len();
                let ctl = int(a, 1, "codes")?;
                // The control is the 1-based start of the previous character; the next
                // one starts after it, and a malformed previous character is an error.
                let n: usize = if ctl <= 0 {
                    0
                } else {
                    let prev = usize::try_from(ctl - 1).unwrap_or(len);
                    match utf8_decode(&bytes, prev, lax) {
                        Some((_, l)) => prev.saturating_add(l),
                        None => return Err(rt("invalid UTF-8 code")),
                    }
                };
                if n >= len {
                    return Ok(vec![Value::Nil]);
                }
                match utf8_decode(&bytes, n, lax) {
                    Some((cp, _)) => Ok(vec![Value::Int(n as i64 + 1), Value::Int(cp as i64)]),
                    None => Err(rt("invalid UTF-8 code")),
                }
            });
            Ok(vec![it, s, Value::Int(0)])
        }),
    );
    setf(
        &u,
        "codepoint",
        nat(|_, a| {
            let bytes = utf8_bytes(&arg(a, 0), 0, "codepoint")?;
            let len = bytes.len();
            let lax = truthy(&arg(a, 3));
            let mut i = posrelat(opt_int(a, 1, "codepoint", 1)?, len);
            let j = posrelat(opt_int(a, 2, "codepoint", i)?, len);
            if i < 1 || i > len as i64 + 1 {
                return Err(rt("bad argument #2 to 'codepoint' (out of bounds)"));
            }
            if j > len as i64 {
                return Err(rt("bad argument #3 to 'codepoint' (out of bounds)"));
            }
            let mut out = Vec::new();
            while i <= j {
                let at = (i - 1) as usize;
                match utf8_decode(&bytes, at, lax) {
                    Some((cp, l)) => {
                        out.push(Value::Int(cp as i64));
                        i += l as i64;
                    }
                    None => return Err(rt("invalid UTF-8 code")),
                }
            }
            Ok(out)
        }),
    );
    setf(
        &u,
        "len",
        nat(|_, a| {
            let bytes = utf8_bytes(&arg(a, 0), 0, "len")?;
            let len = bytes.len();
            let lax = truthy(&arg(a, 3));
            let i = posrelat(opt_int(a, 1, "len", 1)?, len);
            let j = posrelat(opt_int(a, 2, "len", -1)?, len);
            if i < 1 || i > len as i64 + 1 {
                return Err(rt(
                    "bad argument #2 to 'len' (initial position out of bounds)",
                ));
            }
            if j < 0 || j > len as i64 {
                return Err(rt(
                    "bad argument #3 to 'len' (final position out of bounds)",
                ));
            }
            let mut n = 0i64;
            let mut pos = i - 1;
            while pos < j {
                match utf8_decode(&bytes, pos as usize, lax) {
                    Some((_, l)) => {
                        pos += l as i64;
                        n += 1;
                    }
                    None => return Ok(vec![Value::Nil, Value::Int(pos + 1)]),
                }
            }
            Ok(vec![Value::Int(n)])
        }),
    );
    setf(
        &u,
        "offset",
        nat(|_, a| {
            let bytes = utf8_bytes(&arg(a, 0), 0, "offset")?;
            let len = bytes.len() as i64;
            let mut n = int(a, 1, "offset")?;
            let def = if n >= 0 { 1 } else { len + 1 };
            let i = posrelat(opt_int(a, 2, "offset", def)?, len as usize);
            if i < 1 || i > len + 1 {
                return Err(rt("bad argument #3 to 'offset' (position out of bounds)"));
            }
            let mut posi = i;
            if n == 0 {
                // Back to the start of the sequence the byte belongs to.
                while posi > 1 && bytes.get(posi as usize - 1).is_some_and(|b| is_cont(*b)) {
                    posi -= 1;
                }
            } else {
                if bytes.get(posi as usize - 1).is_some_and(|b| is_cont(*b)) {
                    return Err(rt("initial position is a continuation byte"));
                }
                if n < 0 {
                    while n < 0 && posi > 1 {
                        posi -= 1;
                        while posi > 1 && bytes.get(posi as usize - 1).is_some_and(|b| is_cont(*b))
                        {
                            posi -= 1;
                        }
                        n += 1;
                    }
                } else {
                    n -= 1;
                    while n > 0 && posi <= len {
                        posi += 1;
                        while posi <= len
                            && bytes.get(posi as usize - 1).is_some_and(|b| is_cont(*b))
                        {
                            posi += 1;
                        }
                        n -= 1;
                    }
                }
            }
            if n != 0 {
                return Ok(vec![Value::Nil]);
            }
            // The character's start and end (a position just past the end is the
            // virtual '\0' the manual names).
            let end = match bytes.get(posi as usize - 1) {
                Some(first) => posi + seq_len(*first) as i64 - 1,
                None => posi,
            };
            Ok(vec![Value::Int(posi), Value::Int(end)])
        }),
    );
    reg(g, "utf8", Value::Table(u));
}

fn tb_set(st: &mut State, t: &TableRef, k: Value, v: Value) -> R<()> {
    if t.borrow_mut().raw_set_counted(k, v)? {
        st.charge_alloc(TABLE_CELL_BYTES)?;
    }
    Ok(())
}

fn extremum(_st: &mut State, a: &[Value], who: &str, max: bool) -> R<Vec<Value>> {
    num(a, 0, who)?;
    let mut best = arg(a, 0);
    for (i, v) in a.iter().enumerate().skip(1) {
        num(a, i, who)?;
        let (x, y) = (
            v.as_number().unwrap_or(0.0),
            best.as_number().unwrap_or(0.0),
        );
        if (max && x > y) || (!max && x < y) {
            best = clone_of(v);
        }
    }
    Ok(vec![best])
}

/// `string.match`-shaped result of a `strfind` answer.
fn match_result(subject: &[u8], r: Vec<Value>) -> Vec<Value> {
    if r.first().is_none_or(|v| v.is_nil()) {
        return vec![Value::Nil];
    }
    if r.len() > 2 {
        return r.into_iter().skip(2).collect();
    }
    let a = r.first().and_then(|v| v.as_integer()).unwrap_or(1).max(1) as usize;
    let b = r.get(1).and_then(|v| v.as_integer()).unwrap_or(0).max(0) as usize;
    let s = subject.get(a - 1..b.min(subject.len())).unwrap_or(&[]);
    vec![Value::Str(Rc::new(s.to_vec()))]
}
fn unpack_impl(st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let t = arg(a, 0);
    let i = opt_int(a, 1, "unpack", 1)?;
    let j = if arg(a, 2).is_nil() {
        len_of(st, &t)?
    } else {
        int(a, 2, "unpack")?
    };
    if j - i >= 1_000_000 {
        return Err(rt("too many results to unpack"));
    }
    let mut out = Vec::new();
    let mut k = i;
    while k <= j {
        out.push(index(st, &t, Value::Int(k))?);
        k += 1;
    }
    Ok(out)
}

fn tonumber(a: &[Value]) -> Value {
    match (arg(a, 0), a.get(1)) {
        (Value::Int(i), None) => Value::Int(i),
        (Value::Number(n), None) => Value::Number(n),
        (Value::Str(s), None) => match crate::num::string_to_number(&s) {
            Some(n) => {
                let text = String::from_utf8_lossy(&s).trim().to_ascii_lowercase();
                let plain_int = !text.contains(['.', 'e', 'n', 'i']) || text.starts_with("0x");
                match crate::num::float_to_integer(n) {
                    Some(i) if plain_int => Value::Int(i),
                    _ => Value::Number(n),
                }
            }
            None => Value::Nil,
        },
        (Value::Str(s), Some(b)) => {
            let base = b.as_integer().unwrap_or(10);
            if !(2..=36).contains(&base) {
                return Value::Nil;
            }
            let text = String::from_utf8_lossy(&s).trim().to_ascii_lowercase();
            let (neg, digits) = match text.strip_prefix('-') {
                Some(r) => (true, r.to_string()),
                None => (false, text),
            };
            match i64::from_str_radix(&digits, base as u32) {
                Ok(v) => Value::Int(if neg { -v } else { v }),
                Err(_) => Value::Nil,
            }
        }
        _ => Value::Nil,
    }
}

/// What a module loader returns: the module's source and the key `package.loaded` stores
/// it under (the resolved path, so two mods' modules of the same name stay apart).
#[derive(Clone, Debug)]
pub struct LoadedModule {
    pub key: String,
    pub source: Vec<u8>,
}

/// The host's module loader for `require`.
type ModuleSearch = Box<dyn Fn(&str, &str) -> Option<LoadedModule>>;

struct ModuleLoader(ModuleSearch);

/// Give `require` the files it may load. The closure gets the file that asks (empty when none is
/// running, [`State::running_file`]) and the module's name. It is the sandbox: only what this closure returns
/// (a mod's own files), never the filesystem or the OS. Without a loader, `require`
/// finds nothing.
pub fn set_module_loader(st: &mut State, f: impl Fn(&str, &str) -> Option<LoadedModule> + 'static) {
    let ud = UserData::new(0, ModuleLoader(Box::new(f)));
    let _ = st
        .registry()
        .borrow_mut()
        .raw_set(Value::str("lua55.module_loader"), Value::UserData(ud));
}

/// `package.loaded`: the modules already loaded.
fn package_loaded(st: &State) -> TableRef {
    match st
        .registry()
        .borrow()
        .raw_get(&Value::str("lua55.package.loaded"))
    {
        Value::Table(t) => t,
        _ => Table::shared(),
    }
}

/// The modules currently loading (a `require` cycle is an error, not a loop).
fn loading_table(st: &State) -> TableRef {
    if let Some(t) = registry_table(st, "lua55.package.loading") {
        return t;
    }
    let t = Table::shared();
    let _ = st.registry().borrow_mut().raw_set(
        Value::str("lua55.package.loading"),
        Value::Table(Rc::clone(&t)),
    );
    t
}

/// The source of a module, from the host's loader only.
fn module_source(st: &State, name: &str) -> Option<LoadedModule> {
    match st
        .registry()
        .borrow()
        .raw_get(&Value::str("lua55.module_loader"))
    {
        Value::UserData(u) => u
            .downcast_ref::<ModuleLoader>()
            .and_then(|l| (l.0)(st.running_file().unwrap_or_default(), name)),
        _ => None,
    }
}

/// A stable merge sort whose comparison can fail (`table.sort`).
fn merge_sort(st: &mut State, v: Vec<Value>, comp: &Value) -> R<Vec<Value>> {
    if v.len() <= 1 {
        return Ok(v);
    }
    let mut left = v;
    let right = left.split_off(left.len() / 2);
    let left = merge_sort(st, left, comp)?;
    let right = merge_sort(st, right, comp)?;
    let mut out = Vec::with_capacity(left.len() + right.len());
    let mut l = left.into_iter().peekable();
    let mut r = right.into_iter().peekable();
    while let (Some(a), Some(b)) = (l.peek().cloned(), r.peek().cloned()) {
        // Take from the right only when it is strictly smaller: stability.
        let r_less = if comp.is_nil() {
            truthy(&binary(st, crate::ast55::BinOp::Lt, b, a)?)
        } else {
            truthy(
                &call(st, comp, vec![b, a])?
                    .into_iter()
                    .next()
                    .unwrap_or(Value::Nil),
            )
        };
        let next = if r_less { r.next() } else { l.next() };
        out.extend(next);
    }
    out.extend(l);
    out.extend(r);
    Ok(out)
}

// ------------------------------------------------------------------------- utf8

/// A string argument's bytes (§6.6 works on byte strings; a number coerces as in
/// `luaL_checklstring`).
fn utf8_bytes(v: &Value, i: usize, who: &str) -> R<LuaString> {
    str_bytes(v, i, who)
}

/// A string argument (a number coerces, as `luaL_checklstring` does).
fn str_bytes(v: &Value, i: usize, who: &str) -> R<LuaString> {
    match v.to_bytes() {
        Some(b) => Ok(b),
        None => Err(rt(format!(
            "bad argument #{} to '{who}' (string expected, got {})",
            i + 1,
            v.type_name()
        ))),
    }
}

fn is_cont(b: u8) -> bool {
    b & 0xC0 == 0x80
}

/// The length a UTF-8 sequence's first byte announces (1 for an invalid lead).
fn seq_len(first: u8) -> usize {
    match first {
        b if b < 0x80 => 1,
        b if b & 0xE0 == 0xC0 => 2,
        b if b & 0xF0 == 0xE0 => 3,
        b if b & 0xF8 == 0xF0 => 4,
        b if b & 0xFC == 0xF8 => 5,
        b if b & 0xFE == 0xFC => 6,
        _ => 1,
    }
}

/// Decode one UTF-8 sequence at `i` (0-based): `(code point, length)`, or `None` for a
/// malformed or overlong sequence. `lax` lifts the Unicode-range checks (values above
/// 0x10FFFF and surrogates), as §6.6 of the 5.5 manual describes.
fn utf8_decode(s: &[u8], i: usize, lax: bool) -> Option<(u32, usize)> {
    let first = *s.get(i)?;
    if first < 0x80 {
        return Some((u32::from(first), 1));
    }
    let len = seq_len(first);
    if len < 2 {
        return None;
    }
    let mut cp = u32::from(first) & (0x7F >> len);
    for k in 1..len {
        let b = *s.get(i + k)?;
        if !is_cont(b) {
            return None;
        }
        cp = (cp << 6) | u32::from(b & 0x3F);
    }
    // Overlong encodings are refused in every mode.
    let min = [0u32, 0, 0x80, 0x800, 0x1_0000, 0x20_0000, 0x400_0000];
    if cp < *min.get(len)? {
        return None;
    }
    if !lax && (cp > 0x10FFFF || (0xD800..=0xDFFF).contains(&cp)) {
        return None;
    }
    Some((cp, len))
}

/// Encode `cp` in the original (up to six bytes) UTF-8 form; `false` above 0x7FFFFFFF.
fn utf8_encode(cp: u32, out: &mut Vec<u8>) -> bool {
    if cp > 0x7FFF_FFFF {
        return false;
    }
    if cp < 0x80 {
        out.push(cp as u8);
        return true;
    }
    let n = if cp < 0x800 {
        2
    } else if cp < 0x1_0000 {
        3
    } else if cp < 0x20_0000 {
        4
    } else if cp < 0x400_0000 {
        5
    } else {
        6
    };
    let lead = [0u8, 0, 0xC0, 0xE0, 0xF0, 0xF8, 0xFC];
    let mut buf = [0u8; 6];
    let mut v = cp;
    for k in (1..n).rev() {
        if let Some(slot) = buf.get_mut(k) {
            *slot = 0x80 | (v & 0x3F) as u8;
        }
        v >>= 6;
    }
    if let Some(slot) = buf.get_mut(0) {
        *slot = lead.get(n).copied().unwrap_or(0xFC) | v as u8;
    }
    out.extend_from_slice(buf.get(..n).unwrap_or(&[]));
    true
}

/// A relative string position (0-based lengths, 1-based positions): negative counts
/// from the end, and an out-of-range one clamps to 0 (`luaL_posrelat`).
fn posrelat(pos: i64, len: usize) -> i64 {
    if pos >= 0 {
        pos
    } else if pos.unsigned_abs() > len as u64 {
        0
    } else {
        len as i64 + pos + 1
    }
}

// ------------------------------------------------- string.pack / unpack (§6.5.2)

/// Sizes of the C types pack names. **Ours:** fixed at their 64-bit values so a packed
/// string is the same on every platform (real Lua follows the C compiler, where `long`
/// is 4 bytes on Windows and 8 elsewhere).
const PACK_SIZEOF_INT: usize = 4;
const PACK_SIZEOF_LONG: usize = 8;
const PACK_SIZEOF_SIZE_T: usize = 8;
/// The largest integral size a format may name (`i16`/`I16`/`s16`).
const PACK_MAXINT: usize = 16;
/// The largest fixed string `cN` may name; the bytes are charged to the memory budget.
const PACK_MAXCHAR: usize = 1 << 24;

/// One item of a parsed format.
enum PackItem {
    Int {
        size: usize,
        signed: bool,
    },
    Float {
        size: usize,
    },
    /// `cN`: a string of exactly N bytes.
    Fixed(usize),
    /// `z`: a zero-terminated string.
    ZeroTerm,
    /// `sN`: a string preceded by its length in N bytes.
    Sized(usize),
    /// `x`: one padding byte.
    Padding,
    /// `Xop`: alignment only (the alignment is on the op, the item carries nothing).
    Align,
}

/// A parsed item with the byte order and alignment in force where it was written.
struct PackOp {
    item: PackItem,
    little: bool,
    align: usize,
}

/// Parse a pack format string (§6.5.2).
fn parse_pack_format(fmt: &[u8]) -> R<Vec<PackOp>> {
    let mut ops = Vec::new();
    let mut little = true;
    let mut maxalign = 1usize;
    let mut i = 0usize;
    while let Some(b) = fmt.get(i).copied() {
        i += 1;
        let item = match b {
            b'<' => {
                little = true;
                continue;
            }
            b'>' => {
                little = false;
                continue;
            }
            // Native endianness: every machine this project builds for is little endian.
            b'=' => {
                little = true;
                continue;
            }
            b'!' => {
                maxalign = pack_num(fmt, &mut i, 8, 16)?;
                if !maxalign.is_power_of_two() {
                    return Err(rt("format asks for alignment not power of 2"));
                }
                continue;
            }
            b' ' => continue,
            b'x' => PackItem::Padding,
            b'X' => {
                let size = pack_option_size(fmt, &mut i)?;
                let align = size.min(maxalign);
                if align > 1 && !align.is_power_of_two() {
                    return Err(rt("format asks for alignment not power of 2"));
                }
                ops.push(PackOp {
                    item: PackItem::Align,
                    little,
                    align,
                });
                continue;
            }
            b'b' => PackItem::Int {
                size: 1,
                signed: true,
            },
            b'B' => PackItem::Int {
                size: 1,
                signed: false,
            },
            b'h' => PackItem::Int {
                size: 2,
                signed: true,
            },
            b'H' => PackItem::Int {
                size: 2,
                signed: false,
            },
            b'l' => PackItem::Int {
                size: PACK_SIZEOF_LONG,
                signed: true,
            },
            b'L' => PackItem::Int {
                size: PACK_SIZEOF_LONG,
                signed: false,
            },
            b'j' => PackItem::Int {
                size: 8,
                signed: true,
            },
            b'J' => PackItem::Int {
                size: 8,
                signed: false,
            },
            b'T' => PackItem::Int {
                size: PACK_SIZEOF_SIZE_T,
                signed: false,
            },
            b'i' => PackItem::Int {
                size: pack_num(fmt, &mut i, PACK_SIZEOF_INT, PACK_MAXINT)?,
                signed: true,
            },
            b'I' => PackItem::Int {
                size: pack_num(fmt, &mut i, PACK_SIZEOF_INT, PACK_MAXINT)?,
                signed: false,
            },
            b'f' => PackItem::Float { size: 4 },
            b'd' | b'n' => PackItem::Float { size: 8 },
            b'c' => {
                let size = pack_num(fmt, &mut i, 0, PACK_MAXCHAR)?;
                if size == 0 {
                    return Err(rt("missing size for format option 'c'"));
                }
                PackItem::Fixed(size)
            }
            b'z' => PackItem::ZeroTerm,
            b's' => PackItem::Sized(pack_num(fmt, &mut i, PACK_SIZEOF_SIZE_T, PACK_MAXINT)?),
            other => {
                return Err(rt(format!(
                    "invalid next option '{}' in format",
                    char::from(other)
                )))
            }
        };
        let size = match &item {
            PackItem::Int { size, .. } | PackItem::Float { size } | PackItem::Sized(size) => *size,
            _ => 1,
        };
        if matches!(item, PackItem::Fixed(_) | PackItem::ZeroTerm) {
            ops.push(PackOp {
                item,
                little,
                align: 1,
            });
            continue;
        }
        let align = size.min(maxalign);
        if align > 1 && !align.is_power_of_two() {
            return Err(rt("format asks for alignment not power of 2"));
        }
        ops.push(PackOp {
            item,
            little,
            align,
        });
    }
    Ok(ops)
}

/// The size of the option at `i` (X's argument), consuming it.
fn pack_option_size(fmt: &[u8], i: &mut usize) -> R<usize> {
    let b = fmt
        .get(*i)
        .copied()
        .ok_or_else(|| rt("invalid next option for option 'X'"))?;
    *i += 1;
    Ok(match b {
        b'b' | b'B' | b'x' => 1,
        b'h' | b'H' => 2,
        b'l' | b'L' => PACK_SIZEOF_LONG,
        b'j' | b'J' => 8,
        b'T' => PACK_SIZEOF_SIZE_T,
        b'i' | b'I' => pack_num(fmt, i, PACK_SIZEOF_INT, PACK_MAXINT)?,
        b'f' => 4,
        b'd' | b'n' => 8,
        b's' => pack_num(fmt, i, PACK_SIZEOF_SIZE_T, PACK_MAXINT)?,
        b'c' | b'z' => return Err(rt("invalid next option for option 'X'")),
        _ => {
            return Err(rt(format!(
                "invalid next option '{}' in format",
                char::from(b)
            )))
        }
    })
}

/// The optional numeral after a format option (`i4`, `s1`): `default` when absent.
fn pack_num(fmt: &[u8], i: &mut usize, default: usize, max: usize) -> R<usize> {
    let mut n = 0usize;
    let mut digits = 0usize;
    while let Some(d) = fmt.get(*i).copied().filter(|d| d.is_ascii_digit()) {
        n = n.saturating_mul(10).saturating_add((d - b'0') as usize);
        *i += 1;
        digits += 1;
    }
    if digits == 0 {
        return Ok(default);
    }
    if n == 0 || n > max {
        return Err(rt("integral size out of limits"));
    }
    Ok(n)
}

/// The reference's limit for a packed result (`MAXSIZE`): a format cannot promise more.
const PACK_MAXTOTAL: usize = 0x7FFF_FFFF;

/// Add `more` bytes to a running pack total, refusing past [`PACK_MAXTOTAL`].
fn pack_total(total: usize, more: usize) -> R<usize> {
    let next = total.saturating_add(more);
    if next > PACK_MAXTOTAL {
        return Err(rt("format result too large"));
    }
    Ok(next)
}

/// Padding before an item so it starts at a multiple of `align`.
fn pack_padding(off: usize, align: usize) -> usize {
    if align <= 1 {
        0
    } else {
        (align - off % align) % align
    }
}

/// Whether `v` fits in `size` bytes for a signed/unsigned pack option.
fn pack_fits(v: i64, size: usize, signed: bool) -> bool {
    if size >= 8 {
        return true;
    }
    let bits = size * 8;
    if signed {
        let lo = -(1i64 << (bits - 1));
        let hi = 1i64 << (bits - 1);
        v >= lo && v < hi
    } else {
        (v as u64) < (1u64 << bits)
    }
}

/// Little- or big-endian bytes as an integer (up to 16 bytes).
fn read_uint(s: &[u8], at: usize, size: usize, little: bool) -> u128 {
    let mut v: u128 = 0;
    for k in 0..size {
        let b = u128::from(s.get(at + k).copied().unwrap_or(0));
        let shift = if little { 8 * k } else { 8 * (size - 1 - k) };
        v |= b << shift;
    }
    v
}

/// The low `size` bytes of `v`, in the given order.
fn write_uint(out: &mut Vec<u8>, v: u128, size: usize, little: bool) {
    for k in 0..size {
        let shift = if little { 8 * k } else { 8 * (size - 1 - k) };
        out.push((v >> shift) as u8);
    }
}

/// A read integer as a Lua integer: sign-extended for a signed option, else the
/// unsigned value reinterpreted (Lua's `I8` of 0xFFFF... is -1).
fn unpack_int(v: u128, size: usize, signed: bool) -> i64 {
    if signed && size < 8 {
        let bits = size * 8;
        let mask = (1u128 << bits) - 1;
        let m = v & mask;
        if (m >> (bits - 1)) & 1 == 1 {
            (m | !mask) as i64
        } else {
            m as i64
        }
    } else {
        v as i64
    }
}

/// The IEEE bits of a float for `f`/`d`/`n`.
fn float_bits(v: f64, size: usize) -> u128 {
    if size == 4 {
        u128::from((v as f32).to_bits())
    } else {
        u128::from(v.to_bits())
    }
}

/// Refuse a read past the end of the data string.
fn unpack_need(len: usize, at: usize, size: usize) -> R<()> {
    if at.saturating_add(size) > len {
        return Err(rt("data string too short"));
    }
    Ok(())
}
