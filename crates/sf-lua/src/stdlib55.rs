// SPDX-License-Identifier: GPL-3.0-or-later
//! The standard library of the 5.5 dialect (`docs/spec/LUA-55-PLAN.md` §6.1).
//!
//! It lives in an **overlay** table of the state's registry, consulted by 5.5 code before
//! the real globals, so loading a 5.5 chunk never changes what a 4.0 script or the host
//! sees under `type`, `tostring`, `next`, `print`, ... The 4.0 compat globals (`strfind`,
//! `getn`, `tinsert`, `foreach`, ...) stay where the engine put them and are visible to 5.5
//! code as plain globals.
//!
//! Not provided (ours): `coroutine`, `utf8`, `io`/`os` beyond the engine's own, `require`,
//! `load`, `string.pack`, `string.dump`.

use std::cell::RefCell;
use std::rc::Rc;

use crate::error::{LuaError, LuaErrorKind, R};
use crate::interp55::{binary, call, index, meta, normalise, tostr};
use crate::value::{clone_of, truthy, LuaFn, Table, Value, TABLE_CELL_BYTES};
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
                Err(e) => Ok(vec![Value::Bool(false), Value::str(&e.message)]),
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
                    let mut r = call(st, &h, vec![Value::str(&e.message)])?;
                    r.insert(0, Value::Bool(false));
                    Ok(r)
                }
            }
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
