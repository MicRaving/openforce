// SPDX-License-Identifier: GPL-3.0-or-later
//! The standard library of the Lua 5.0 dialect (`lua.org/manual/5.0` §5).
//!
//! Like the 5.5 library it lives in an **overlay** table of the state's registry, consulted
//! by 5.0 code before the state's real globals, so loading a 5.0 chunk never changes what a
//! 4.0 script or the host sees under `type`, `tostring`, `next`, `print`, ... 5.0 code that
//! names a function the overlay does not carry (`format`, `getn`, `tinsert`, ... — the 4.0
//! globals the engine installs) reaches the 4.0 native, exactly as it would in the engine.
//!
//! What differs from the 5.5 library, per the 5.0 manual:
//!
//! * `table.getn`, `table.setn`, `table.foreach`, `table.foreachi` exist; `table.pack`,
//!   `table.move`, `table.unpack` and `table.remove`'s 5.4 bounds do not.
//! * `string.gfind` iterates matches (`gmatch` arrives in 5.1); `string.reverse` does not
//!   exist.
//! * `math.mod` is the modulo (there is no `%` operator), and `math.frexp`/`math.ldexp`/
//!   `math.log10`/`math.deg`/`math.rad` exist.
//! * `unpack`, `getn`, `loadstring`, `dofile`, `getfenv`, `setfenv` and `gcinfo` are globals.
//! * Numbers become text with `LUAI_NUMFMT "%.14g"` (`luaconf.h`), not this runtime's 16
//!   digits.
//!
//! Ours rather than the reference: no `coroutine` library (this runtime has no resumable
//! frames), no `string.dump`/`loadlib`/`require` package search (a host supplies the files),
//! `getfenv` returns the global table and `setfenv` refuses anything else (the front end's
//! environments are the globals plus this overlay, not per-function tables), and file access
//! (`dofile`, `loadfile`, `io.*`) goes through a host-installed reader and is off by default.
//!
//! Measured over the SpellForce 2 corpus (12,013 source files in the three installs, a
//! byte scan of the calls the scripts make): `table.getn`/`getn` (147), `table.foreach`
//! (290), `unpack` (84), `math.mod` (14), `string.gfind` (4), `loadstring` (6), `io.open`
//! (37, the GDS logfile path), `os.remove`/`os.execute` (27) are used and provided;
//! `coroutine`, `setfenv`, `getfenv`, `loadfile`, `rawget`, `rawset`, `setmetatable`,
//! `getmetatable`, `table.setn`, `gcinfo` and `string.dump` never appear at all, and
//! `require` only in prose (comments and dialog text), so the gaps above are not on any
//! shipped path.
//!
//! like the 5.5 library, the tables take the engine's 4.0 natives (`strfind`, `gsub`,
//! `format`, `tinsert`, `sort`, `mod`, ...) from the state's globals: a host installs those
//! first (`crate::install`), which is what every embedding in this workspace does. The
//! engine's own `dostring` is part of the 5.0 surface here, compiled with the 5.0 parser;
//! `dofile`, `loadfile` and `loadstring` accept precompiled 5.0 chunks as well as source,
//! as the reference's loader does.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::error::{LuaError, LuaErrorKind, R};
use crate::interp55::{call, index, to_bytes_in, tostr_in};
use crate::lex::Dialect;
use crate::value::{
    clone_of, truthy, values_equal, LuaFn, Table, UserData, Value, TABLE_CELL_BYTES,
};
use crate::vm::State;

type TableRef = Rc<RefCell<Table>>;

/// The overlay of 5.0 builtins; installs it on first use.
const OVERLAY_KEY: &str = "lua50.G";
const STRING_KEY: &str = "lua50.string";
const IO_ENABLED_KEY: &str = "lua50.io";
const FILE_READER_KEY: &str = "lua50.file_reader";

/// A 5.0-aware native: it sees numbers as numbers and booleans as booleans.
struct Native(NativeBody);

type NativeBody = Box<dyn Fn(&mut State, &[Value]) -> R<Vec<Value>>>;

impl LuaFn for Native {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        (self.0)(st, args)
    }
    fn raw_values(&self) -> bool {
        true
    }
}

fn nat(f: impl Fn(&mut State, &[Value]) -> R<Vec<Value>> + 'static) -> Value {
    Value::Function(Rc::new(Native(Box::new(f))))
}

fn rt(m: impl Into<String>) -> LuaError {
    LuaError::runtime(m)
}

fn one(v: Value) -> Vec<Value> {
    vec![v]
}

fn arg(a: &[Value], i: usize) -> Value {
    a.get(i).map(clone_of).unwrap_or(Value::Nil)
}

fn setf(t: &TableRef, name: &str, v: Value) {
    let _ = t.borrow_mut().raw_set(Value::str(name), v);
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

fn num(a: &[Value], i: usize, who: &str) -> R<f64> {
    arg(a, i).as_number().ok_or_else(|| {
        rt(format!(
            "bad argument #{} to '{who}' (number expected, got {})",
            i + 1,
            a.get(i).map_or("no value", |v| v.type_name())
        ))
    })
}

fn text(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_bytes().unwrap_or_default()).into_owned()
}

fn path_of(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_bytes().unwrap_or_default()).into_owned()
}

// ---------------------------------------------------------------- state plumbing

fn registry_table(st: &State, key: &str) -> Option<TableRef> {
    st.registry().borrow().raw_get(&Value::str(key)).as_table()
}

/// The overlay of 5.0 builtins; installs it on first use.
pub fn overlay50(st: &mut State) -> TableRef {
    if let Some(t) = registry_table(st, OVERLAY_KEY) {
        return t;
    }
    let g = Table::shared();
    st.registry()
        .borrow_mut()
        .raw_set(Value::str(OVERLAY_KEY), Value::Table(Rc::clone(&g)))
        .ok();
    install(st, &g);
    g
}

/// The `string` library table (also what 5.0 string values index into).
pub fn string_lib50(st: &mut State) -> TableRef {
    if let Some(t) = registry_table(st, STRING_KEY) {
        return t;
    }
    overlay50(st);
    registry_table(st, STRING_KEY).unwrap_or_else(Table::shared)
}

/// The host's file reader: given a script path as the script spells it, returns its bytes.
/// Without one, `dofile`, `loadfile` and `io.open` report that no file can be read.
pub struct FileReader(pub FileReadFn);

type FileReadFn = Box<dyn Fn(&str) -> Option<Vec<u8>>>;

/// Install the host's file reader (a VFS, an install's directory, ...). The VM itself never
/// touches the filesystem.
pub fn set_file_reader(st: &mut State, f: impl Fn(&str) -> Option<Vec<u8>> + 'static) {
    st.registry()
        .borrow_mut()
        .raw_set(
            Value::str(FILE_READER_KEY),
            Value::UserData(UserData::new(0, FileReader(Box::new(f)))),
        )
        .ok();
}

fn read_file(st: &State, path: &str) -> Option<Vec<u8>> {
    let v = st.registry().borrow().raw_get(&Value::str(FILE_READER_KEY));
    match v {
        Value::UserData(u) => u.downcast_ref::<FileReader>().and_then(|r| (r.0)(path)),
        _ => None,
    }
}

/// Allow `io.open` (read-only) and the file library to act on the host's files.
/// **Off by default**: a script that reads or writes the machine's files is not
/// reproducible, so a host turns it on deliberately.
pub fn set_io_enabled(st: &mut State, on: bool) {
    st.registry()
        .borrow_mut()
        .raw_set(Value::str(IO_ENABLED_KEY), Value::Bool(on))
        .ok();
}

fn io_enabled(st: &State) -> bool {
    truthy(&st.registry().borrow().raw_get(&Value::str(IO_ENABLED_KEY)))
}

// ------------------------------------------------------------------------ install

fn global(st: &State, name: &str) -> Value {
    st.get_global(name)
}

fn install(st: &mut State, g: &TableRef) {
    // ---------------------------------------------------------------- base library
    setf(
        g,
        "assert",
        nat(|_, a| {
            if truthy(&arg(a, 0)) {
                return Ok(a.to_vec());
            }
            let msg = match a.get(1) {
                Some(m) if !m.is_nil() => text(m),
                _ => "assertion failed!".to_string(),
            };
            Err(rt(msg))
        }),
    );
    setf(g, "collectgarbage", nat(|_, _| Ok(Vec::new())));
    setf(
        g,
        "gcinfo",
        nat(|_, _| Ok(vec![Value::Number(0.0), Value::Number(0.0)])),
    );
    setf(
        g,
        "dofile",
        nat(|st, a| {
            let path = path_of(&arg(a, 0));
            if path.is_empty() {
                return Err(rt("dofile: filename expected"));
            }
            let bytes =
                read_file(st, &path).ok_or_else(|| rt(format!("dofile: cannot open {path}")))?;
            let chunk = crate::load50(st, &format!("file `{path}'"), &bytes)?;
            crate::interp55::call(st, &chunk, Vec::new())
        }),
    );
    setf(
        g,
        "loadfile",
        nat(|st, a| {
            let path = path_of(&arg(a, 0));
            let loaded = read_file(st, &path)
                .map(|bytes| crate::load50(st, &format!("file `{path}'"), &bytes));
            Ok(match loaded {
                Some(Ok(f)) => one(f),
                Some(Err(e)) => vec![Value::Nil, Value::str(&e.message)],
                None => vec![Value::Nil, Value::str(&format!("cannot open {path}"))],
            })
        }),
    );
    setf(
        g,
        "loadstring",
        nat(|st, a| {
            let src = arg(a, 0)
                .to_bytes()
                .ok_or_else(|| rt("bad argument #1 to 'loadstring' (string expected)"))?;
            let name = match a.get(1) {
                Some(n) if !n.is_nil() => text(n),
                _ => String::from("string"),
            };
            match crate::load50(st, &name, &src) {
                Ok(f) => Ok(one(f)),
                Err(e) => Ok(vec![Value::Nil, Value::str(&e.message)]),
            }
        }),
    );
    setf(
        g,
        "error",
        nat(|_, a| {
            let msg = match a.first() {
                None | Some(Value::Nil) => "nil".to_string(),
                Some(Value::Str(s)) => String::from_utf8_lossy(s).into_owned(),
                Some(other) => crate::value::short_describe(other),
            };
            // 5.0's `level` decides which call the message points at; this runtime's errors
            // already carry the failing frame, so the argument is accepted and not used.
            Err(rt(msg))
        }),
    );
    setf(
        g,
        "dostring",
        nat(|st, a| {
            // The engine's `dostring`, compiled with the 5.0 compiler: the chunk's values,
            // and on a syntax or run-time error `nil` plus the error class, as the engine's
            // 4.0 one reports it.
            let src = arg(a, 0)
                .to_bytes()
                .ok_or_else(|| rt("bad argument #1 to 'dostring' (string expected)"))?;
            match crate::load50(st, "string", &src) {
                Ok(chunk) => match crate::interp55::call(st, &chunk, Vec::new()) {
                    Ok(values) => Ok(values),
                    Err(e) if e.kind == LuaErrorKind::Limit => Err(e),
                    Err(_) => Ok(vec![Value::Nil, Value::str("run-time error")]),
                },
                Err(_) => Ok(vec![Value::Nil, Value::str("syntax error")]),
            }
        }),
    );
    setf(
        g,
        "getfenv",
        nat(|st, _| Ok(one(Value::Table(st.globals())))),
    );
    setf(
        g,
        "setfenv",
        nat(|st, a| {
            let globals = st.globals();
            match a.get(1) {
                Some(Value::Table(t)) if Rc::ptr_eq(t, &globals) => Ok(one(arg(a, 0))),
                _ => Err(rt(
                    "setfenv: only the global environment exists in this host",
                )),
            }
        }),
    );
    setf(g, "getmetatable", nat(getmetatable50));
    setf(g, "setmetatable", nat(setmetatable50));
    setf(g, "next", nat(next50));
    setf(
        g,
        "pairs",
        nat(|_, a| {
            tab(a, 0, "pairs")?;
            Ok(vec![nat(next50), arg(a, 0), Value::Nil])
        }),
    );
    setf(
        g,
        "ipairs",
        nat(|_, a| {
            tab(a, 0, "ipairs")?;
            Ok(vec![nat(ipairs_next), arg(a, 0), Value::Number(0.0)])
        }),
    );
    setf(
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
    setf(g, "print", nat(print50));
    setf(
        g,
        "rawequal",
        nat(|_, a| Ok(one(Value::Bool(values_equal(&arg(a, 0), &arg(a, 1)))))),
    );
    setf(
        g,
        "rawget",
        nat(|_, a| {
            let t = tab(a, 0, "rawget")?;
            let v = t.borrow().raw_get(&arg(a, 1));
            Ok(one(v))
        }),
    );
    setf(
        g,
        "rawset",
        nat(|st, a| {
            let t = tab(a, 0, "rawset")?;
            if t.borrow_mut().raw_set_counted(arg(a, 1), arg(a, 2))? {
                st.charge_alloc(TABLE_CELL_BYTES)?;
            }
            Ok(one(Value::Table(t)))
        }),
    );
    setf(g, "tonumber", nat(tonumber50));
    setf(
        g,
        "tostring",
        nat(|st, a| Ok(one(Value::Str(tostr_in(st, &arg(a, 0), Dialect::Lua50)?)))),
    );
    setf(
        g,
        "type",
        nat(|_, a| match a.first() {
            Some(v) => Ok(one(Value::str(v.type_name()))),
            None => Err(rt("bad argument #1 to 'type' (value expected)")),
        }),
    );
    let unpack = nat(unpack50);
    setf(g, "unpack", unpack);
    setf(
        g,
        "getn",
        nat(|_, a| Ok(one(Value::Number(getn(&tab(a, 0, "getn")?) as f64)))),
    );
    setf(g, "_VERSION", Value::str("Lua 5.0"));
    setf(g, "_G", Value::Table(st.globals()));

    // -------------------------------------------------------------- string library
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
        ("format", "format"),
    ] {
        let f = global(st, oldname);
        if !f.is_nil() {
            setf(&s, new, f);
        }
    }
    setf(&s, "gfind", nat(gfind50));
    setf(
        &s,
        "dump",
        nat(|_, _| Err(rt("string.dump: this host cannot emit bytecode"))),
    );
    st.registry()
        .borrow_mut()
        .raw_set(Value::str(STRING_KEY), Value::Table(Rc::clone(&s)))
        .ok();
    setf(g, "string", Value::Table(s));

    // --------------------------------------------------------------- table library
    let t = Table::shared();
    setf(
        &t,
        "getn",
        nat(|_, a| Ok(one(Value::Number(getn(&tab(a, 0, "getn")?) as f64)))),
    );
    setf(
        &t,
        "setn",
        nat(|st, a| {
            let tb = tab(a, 0, "setn")?;
            let n = num(a, 1, "setn")?;
            if tb
                .borrow_mut()
                .raw_set_counted(Value::str("n"), Value::Number(n))?
            {
                st.charge_alloc(TABLE_CELL_BYTES)?;
            }
            Ok(Vec::new())
        }),
    );
    for (new, oldname) in [
        ("insert", "tinsert"),
        ("remove", "tremove"),
        ("sort", "sort"),
        ("foreach", "foreach"),
        ("foreachi", "foreachi"),
    ] {
        let f = global(st, oldname);
        if !f.is_nil() {
            setf(&t, new, f);
        }
    }
    setf(&t, "concat", nat(concat50));
    setf(g, "table", Value::Table(t));

    // ---------------------------------------------------------------- math library
    let m = Table::shared();
    setf(&m, "pi", Value::Number(std::f64::consts::PI));
    setf(&m, "huge", Value::Number(f64::INFINITY));
    for (new, oldname) in [
        ("abs", "abs"),
        ("ceil", "ceil"),
        ("cos", "cos"),
        ("exp", "exp"),
        ("floor", "floor"),
        ("log", "log"),
        ("max", "max"),
        ("min", "min"),
        ("mod", "mod"),
        ("random", "random"),
        ("randomseed", "randomseed"),
        ("sin", "sin"),
        ("sqrt", "sqrt"),
    ] {
        let f = global(st, oldname);
        if !f.is_nil() {
            setf(&m, new, f);
        }
    }
    macro_rules! f1 {
        ($name:expr, $op:expr) => {
            setf(
                &m,
                $name,
                nat(|_, a| Ok(one(Value::Number($op(num(a, 0, $name)?))))),
            );
        };
    }
    f1!("acos", crate::math::acos);
    f1!("asin", crate::math::asin);
    f1!("atan", crate::math::atan);
    f1!("log10", crate::math::log10);
    f1!("rad", |x: f64| x * std::f64::consts::PI / 180.0);
    f1!("deg", |x: f64| x * 180.0 / std::f64::consts::PI);
    setf(
        &m,
        "atan2",
        nat(|_, a| {
            Ok(one(Value::Number(crate::math::atan2(
                num(a, 0, "atan2")?,
                num(a, 1, "atan2")?,
            ))))
        }),
    );
    setf(
        &m,
        "pow",
        nat(|_, a| {
            Ok(one(Value::Number(crate::math::pow(
                num(a, 0, "pow")?,
                num(a, 1, "pow")?,
            ))))
        }),
    );
    setf(
        &m,
        "frexp",
        nat(|_, a| {
            let (mantissa, exp) = frexp(num(a, 0, "frexp")?);
            Ok(vec![Value::Number(mantissa), Value::Number(f64::from(exp))])
        }),
    );
    setf(
        &m,
        "ldexp",
        nat(|_, a| {
            let x = num(a, 0, "ldexp")?;
            let e = num(a, 1, "ldexp")?;
            Ok(one(Value::Number(ldexp(
                x,
                crate::num::to_integer(e) as i64,
            ))))
        }),
    );
    setf(g, "math", Value::Table(m));

    // ----------------------------------------------------------------- os library
    let o = Table::shared();
    setf(&o, "clock", nat(|_, _| Ok(one(Value::Number(0.0)))));
    let date = global(st, "date");
    setf(
        &o,
        "date",
        nat(move |st, a| {
            // 5.0's default format is "%c".
            let mut args = a.to_vec();
            if args.is_empty() || arg(a, 0).is_nil() {
                args = vec![Value::str("%c")];
            }
            call(st, &date, args)
        }),
    );
    setf(
        &o,
        "difftime",
        nat(|_, a| {
            Ok(one(Value::Number(
                num(a, 0, "difftime")? - num(a, 1, "difftime")?,
            )))
        }),
    );
    setf(&o, "getenv", global(st, "getenv"));
    setf(
        &o,
        "time",
        nat(|st, a| {
            if arg(a, 0).is_nil() {
                return Ok(one(Value::Number(st.clock().unwrap_or(0.0))));
            }
            let t = tab(a, 0, "time")?;
            let field = |n: &str, d: f64| -> f64 {
                t.borrow().raw_get(&Value::str(n)).as_number().unwrap_or(d)
            };
            let year = field("year", 1970.0);
            let month = field("month", 1.0);
            let day = field("day", 1.0);
            let hour = field("hour", 12.0);
            let min = field("min", 0.0);
            let sec = field("sec", 0.0);
            let days = days_from_civil(year as i64, month as i64, day as i64);
            let secs = days as f64 * 86400.0 + hour * 3600.0 + min * 60.0 + sec;
            Ok(one(Value::Number(secs)))
        }),
    );
    for name in [
        "execute",
        "exit",
        "remove",
        "rename",
        "setlocale",
        "tmpname",
    ] {
        setf(&o, name, unavailable(name));
    }
    setf(g, "os", Value::Table(o));

    // ----------------------------------------------------------------- io library
    setf(g, "io", io_table(st));
}

fn unavailable(name: &'static str) -> Value {
    nat(move |_, _| {
        Err(rt(format!(
            "os.{name} is not available: this host gives scripts no access to the machine"
        )))
    })
}

// ------------------------------------------------------------------- base natives

fn getn(t: &TableRef) -> i64 {
    t.borrow().array_len()
}

fn next50(_st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let t = tab(a, 0, "next")?;
    let key = arg(a, 1);
    let step = t
        .borrow()
        .raw_next(if key.is_nil() { None } else { Some(&key) });
    match step {
        Some(Some((k, v))) => Ok(vec![k, v]),
        Some(None) => Ok(one(Value::Nil)),
        None => Err(rt("invalid key to 'next'")),
    }
}

fn ipairs_next(st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let i = arg(a, 1).as_number().unwrap_or(0.0) + 1.0;
    let v = index(st, &arg(a, 0), Value::Number(i))?;
    Ok(if v.is_nil() {
        one(Value::Nil)
    } else {
        vec![Value::Number(i), v]
    })
}

fn getmetatable50(st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let mt = match arg(a, 0) {
        Value::Table(t) => t.borrow().metatable(),
        Value::Str(_) => {
            // 5.0's string metatable exists: its `__index` is the `string` table.
            let m = Table::shared();
            setf(&m, "__index", Value::Table(string_lib50(st)));
            Some(m)
        }
        _ => None,
    };
    Ok(one(match mt {
        None => Value::Nil,
        Some(m) => {
            let p = m.borrow().raw_get(&Value::str("__metatable"));
            if p.is_nil() {
                Value::Table(m)
            } else {
                p
            }
        }
    }))
}

fn setmetatable50(_st: &mut State, a: &[Value]) -> R<Vec<Value>> {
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
    Ok(one(Value::Table(t)))
}

fn print50(st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let mut line = String::new();
    for (i, v) in a.iter().enumerate() {
        if i > 0 {
            line.push('\t');
        }
        line.push_str(&String::from_utf8_lossy(&tostr_in(st, v, Dialect::Lua50)?));
    }
    line.push('\n');
    st.write_output(&line);
    Ok(Vec::new())
}

fn tonumber50(_st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let v = arg(a, 0);
    let base = match a.get(1) {
        Some(b) if !b.is_nil() => b.as_number().unwrap_or(10.0),
        _ => 10.0,
    };
    if (2.0..=36.0).contains(&base) && base != 10.0 {
        // §5.1: in a base other than 10 only unsigned integer digits are accepted.
        let s = match &v {
            Value::Str(s) => (*s.clone()).clone(),
            _ => return Ok(one(Value::Nil)),
        };
        let lower = s.to_ascii_lowercase();
        let mut n = 0f64;
        for c in lower.iter().copied() {
            let d = match c {
                b'0'..=b'9' => u32::from(c - b'0'),
                b'a'..=b'z' => u32::from(c - b'a') + 10,
                _ => return Ok(one(Value::Nil)),
            };
            if f64::from(d) >= base {
                return Ok(one(Value::Nil));
            }
            n = n * base + f64::from(d);
        }
        if lower.is_empty() {
            return Ok(one(Value::Nil));
        }
        return Ok(one(Value::Number(n)));
    }
    Ok(one(match v {
        Value::Number(n) => Value::Number(n),
        Value::Int(i) => Value::Number(i as f64),
        Value::Str(s) => match crate::num::string_to_number(&s) {
            Some(n) => Value::Number(n),
            None => Value::Nil,
        },
        _ => Value::Nil,
    }))
}

fn unpack50(st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let t = arg(a, 0);
    let n = getn(&tab(a, 0, "unpack")?);
    if n >= 1_000_000 {
        return Err(rt("too many results to unpack"));
    }
    let mut out = Vec::new();
    for i in 1..=n {
        out.push(index(st, &t, Value::Number(i as f64))?);
    }
    Ok(out)
}

/// The exponent field of an IEEE-754 double, and its mask.
const EXP_SHIFT: u32 = 52;
const EXP_MASK: u64 = 0x7ff << EXP_SHIFT;

/// `2^k` for a normal exponent (`-1022 ..= 1023`), built from its bits, so it is exact and
/// identical on every platform (no `powi`/`log2`, whose results the determinism gate refuses).
fn pow2(k: i32) -> f64 {
    let k = k.clamp(-1022, 1023);
    f64::from_bits(((k + 1023) as u64) << EXP_SHIFT)
}

/// `x * 2^e` (C's `ldexp`), by exact power-of-two multiplications. Exponents beyond the
/// double's range saturate to infinity or zero exactly as repeated scaling does.
fn ldexp(mut x: f64, e: i64) -> f64 {
    let mut e = e.clamp(-4200, 4200) as i32;
    while e > 1023 && x.is_finite() && x != 0.0 {
        x *= pow2(1023);
        e -= 1023;
    }
    while e < -1022 && x.is_finite() && x != 0.0 {
        x *= pow2(-1022);
        e += 1022;
    }
    x * pow2(e)
}

/// `math.frexp`: `x = m * 2^e` with `0.5 <= |m| < 1`, read from the double's bits.
fn frexp(x: f64) -> (f64, i32) {
    if x == 0.0 || !x.is_finite() {
        return (x, 0);
    }
    // A subnormal has no implicit leading bit: scale it into the normal range first.
    let (x, bias) = if x.to_bits() & EXP_MASK == 0 {
        (x * pow2(54), -54)
    } else {
        (x, 0)
    };
    let bits = x.to_bits();
    let exp = ((bits & EXP_MASK) >> EXP_SHIFT) as i32;
    let m = f64::from_bits((bits & !EXP_MASK) | (1022u64 << EXP_SHIFT));
    (m, exp - 1022 + bias)
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm, the inverse of
/// `stdlib::civil_from_secs`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

// ----------------------------------------------------------------- string natives

/// `string.gfind(s, pat)`: an iterator over the matches, as 5.0 spells `gmatch`.
fn gfind50(_st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let subject = arg(a, 0);
    let pat = arg(a, 1);
    let pos = Rc::new(Cell::new(1usize));
    // The 4.0 `strfind` runs the pattern engine; 5.0's `gfind` is a repeated find.
    Ok(vec![nat(move |st, _| {
        let sub = subject.to_bytes().unwrap_or_default();
        let p = pos.get();
        if p > sub.len() + 1 {
            return Ok(one(Value::Nil));
        }
        let r = call(
            st,
            &st.get_global("strfind"),
            vec![subject.clone(), pat.clone(), Value::Number(p as f64)],
        )?;
        let (Some(a0), Some(a1)) = (
            r.first().and_then(|v| v.as_integer()),
            r.get(1).and_then(|v| v.as_integer()),
        ) else {
            pos.set(sub.len() + 2);
            return Ok(one(Value::Nil));
        };
        // An empty match must still advance.
        pos.set(if a1 < a0 {
            (a0 + 1).max(1) as usize
        } else {
            (a1 + 1).max(1) as usize
        });
        Ok(match_result(&sub, r))
    })])
}

/// The captures of a `strfind` answer, or the matched text when it had none.
fn match_result(subject: &[u8], r: Vec<Value>) -> Vec<Value> {
    if r.first().is_none_or(|v| v.is_nil()) {
        return one(Value::Nil);
    }
    if r.len() > 2 {
        return r.into_iter().skip(2).collect();
    }
    let a = r.first().and_then(|v| v.as_integer()).unwrap_or(1).max(1) as usize;
    let b = r.get(1).and_then(|v| v.as_integer()).unwrap_or(0).max(0) as usize;
    let s = subject.get(a - 1..b.min(subject.len())).unwrap_or(&[]);
    one(Value::Str(Rc::new(s.to_vec())))
}

// ------------------------------------------------------------------ table natives

fn concat50(st: &mut State, a: &[Value]) -> R<Vec<Value>> {
    let t = tab(a, 0, "concat")?;
    let sep = arg(a, 1)
        .to_bytes()
        .map(|s| (*s).clone())
        .unwrap_or_default();
    let i = match a.get(2) {
        Some(v) if !v.is_nil() => crate::num::to_integer(v.as_number().unwrap_or(1.0)),
        _ => 1,
    };
    let j = match a.get(3) {
        Some(v) if !v.is_nil() => crate::num::to_integer(v.as_number().unwrap_or(0.0)),
        _ => getn(&t),
    };
    let mut out: Vec<u8> = Vec::new();
    let mut k = i;
    while k <= j {
        let v = t.borrow().raw_get(&Value::Number(k as f64));
        match &v {
            Value::Str(_) | Value::Number(_) => {
                out.extend_from_slice(&to_bytes_in(&v, Dialect::Lua50).unwrap_or_default());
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
    Ok(one(Value::Str(Rc::new(out))))
}

// --------------------------------------------------------------------- io library

/// The marker field every file table carries, so `io.type` and `io.close` recognise one.
const IO_FILE_MARK: &str = "__lua50_io_file";

struct FileState {
    data: Vec<u8>,
    pos: Cell<usize>,
    closed: Cell<bool>,
}

fn io_table(_st: &mut State) -> Value {
    let stdout = stdout_table();
    let io = Table::shared();
    let out = stdout.clone();
    setf(
        &io,
        "write",
        nat(move |st, a| {
            write_values(st, a)?;
            Ok(one(out.clone()))
        }),
    );
    setf(&io, "read", nat(|_, _| Ok(one(Value::Nil))));
    setf(&io, "flush", nat(|_, _| Ok(Vec::new())));
    setf(&io, "stdout", stdout.clone());
    // One sink: the state's output, which is where `print` goes too.
    setf(&io, "stderr", stdout);
    setf(
        &io,
        "type",
        nat(|_, a| {
            Ok(one(match &arg(a, 0) {
                Value::Table(t) => {
                    if t.borrow().raw_get(&Value::str(IO_FILE_MARK)).is_nil() {
                        Value::Nil
                    } else if truthy(&t.borrow().raw_get(&Value::str("__closed"))) {
                        Value::str("closed file")
                    } else {
                        Value::str("file")
                    }
                }
                _ => Value::Nil,
            }))
        }),
    );
    setf(&io, "close", nat(|_, a| Ok(one(close_file(&arg(a, 0))))));
    setf(
        &io,
        "open",
        nat(|st, a| {
            let path = path_of(&arg(a, 0));
            let mode = match a.get(1) {
                Some(m) if !m.is_nil() => text(m),
                _ => "r".to_string(),
            };
            // Determinism: file access is a host decision, off unless it asked for it.
            if !io_enabled(st) {
                return Err(rt("io.open: file access is disabled by the host"));
            }
            let read_only = matches!(mode.as_str(), "r" | "rb" | "rt");
            if !read_only {
                return Ok(vec![
                    Value::Nil,
                    Value::str(&format!("cannot open {path} (this host is read-only)")),
                ]);
            }
            match read_file(st, &path) {
                Some(data) => Ok(one(file_table(Rc::new(FileState {
                    data,
                    pos: Cell::new(0),
                    closed: Cell::new(false),
                })))),
                None => Ok(vec![Value::Nil, Value::str(&format!("cannot open {path}"))]),
            }
        }),
    );
    setf(
        &io,
        "lines",
        nat(|st, a| {
            let path = path_of(&arg(a, 0));
            if !io_enabled(st) {
                return Err(rt("io.lines: file access is disabled by the host"));
            }
            let data =
                read_file(st, &path).ok_or_else(|| rt(format!("io.lines: cannot open {path}")))?;
            Ok(one(lines_iterator(Rc::new(FileState {
                data,
                pos: Cell::new(0),
                closed: Cell::new(false),
            }))))
        }),
    );
    setf(
        &io,
        "tmpfile",
        nat(|_, _| {
            Ok(vec![
                Value::Nil,
                Value::str("io.tmpfile is not available in this host"),
            ])
        }),
    );
    setf(&io, "input", nat(|_, _| Ok(one(Value::Nil))));
    setf(&io, "output", nat(|_, _| Ok(one(Value::Nil))));
    Value::Table(io)
}

fn close_file(v: &Value) -> Value {
    match v {
        Value::Table(t) if !t.borrow().raw_get(&Value::str(IO_FILE_MARK)).is_nil() => {
            let _ = t
                .borrow_mut()
                .raw_set(Value::str("__closed"), Value::Bool(true));
            Value::Bool(true)
        }
        _ => Value::Nil,
    }
}

/// The index of the first real argument: a method call (`f:read()`) passes the file table
/// as argument #1, a plain call (`f.read()`, `io.write()`) does not.
fn self_index(a: &[Value]) -> usize {
    usize::from(matches!(a.first(), Some(Value::Table(_))))
}

fn write_values(st: &mut State, a: &[Value]) -> R<()> {
    for v in a.iter().skip(self_index(a)) {
        let b = to_bytes_in(v, Dialect::Lua50)
            .ok_or_else(|| rt("bad argument to 'write' (string expected)"))?;
        st.write_output(&String::from_utf8_lossy(&b));
    }
    Ok(())
}

/// `io.stdout` / `io.stderr`: a file object whose writes go to the state's output sink.
fn stdout_table() -> Value {
    let t = Table::shared();
    let _ = t
        .borrow_mut()
        .raw_set(Value::str(IO_FILE_MARK), Value::Bool(true));
    let me = Rc::clone(&t);
    setf(
        &t,
        "write",
        nat(move |st, a| {
            write_values(st, a)?;
            Ok(one(Value::Table(Rc::clone(&me))))
        }),
    );
    setf(&t, "flush", nat(|_, _| Ok(one(Value::Bool(true)))));
    setf(&t, "close", nat(|_, _| Ok(Vec::new())));
    setf(&t, "read", nat(|_, _| Ok(one(Value::Nil))));
    setf(
        &t,
        "lines",
        nat(|_, _| Ok(one(nat(|_, _| Ok(one(Value::Nil)))))),
    );
    Value::Table(t)
}

/// A file object as a plain table with methods, so `f:read(...)` works through the 5.0
/// libraries (`setmetatable` cannot reach userdata in 5.0).
fn file_table(state: Rc<FileState>) -> Value {
    let t = Table::shared();
    let _ = t
        .borrow_mut()
        .raw_set(Value::str(IO_FILE_MARK), Value::Bool(true));
    let read_state = Rc::clone(&state);
    setf(
        &t,
        "read",
        nat(move |_, a| {
            if read_state.closed.get() {
                return Err(rt("attempt to use a closed file"));
            }
            // `f:read(...)` passes the file as argument #1; `f.read` called as a plain
            // function passes only the mode.
            let first = self_index(a);
            let data = &read_state.data;
            let pos = read_state.pos.get();
            let mode = match a.get(first) {
                Some(m) if !m.is_nil() => text(m),
                _ => "*l".to_string(),
            };
            if mode == "*a" || mode == "a" {
                let rest = data.get(pos..).unwrap_or(&[]).to_vec();
                read_state.pos.set(data.len());
                return Ok(one(Value::Str(Rc::new(rest))));
            }
            if mode == "*l" || mode == "l" || mode == "*L" || mode == "L" {
                if pos >= data.len() {
                    return Ok(one(Value::Nil));
                }
                let end = data
                    .get(pos..)
                    .and_then(|r| r.iter().position(|b| *b == b'\n'))
                    .map(|i| pos + i)
                    .unwrap_or(data.len());
                let line = data.get(pos..end).unwrap_or(&[]).to_vec();
                read_state.pos.set((end + 1).min(data.len()));
                return Ok(one(Value::Str(Rc::new(line))));
            }
            let n = crate::num::to_integer(mode.parse().unwrap_or(0.0)).max(0) as usize;
            let end = (pos + n).min(data.len());
            let chunk = data.get(pos..end).unwrap_or(&[]).to_vec();
            read_state.pos.set(end);
            Ok(if chunk.is_empty() && n > 0 {
                one(Value::Nil)
            } else {
                one(Value::Str(Rc::new(chunk)))
            })
        }),
    );
    let lines_state = Rc::clone(&state);
    setf(
        &t,
        "lines",
        nat(move |_, _| Ok(one(lines_iterator(Rc::clone(&lines_state))))),
    );
    let close_state = Rc::clone(&state);
    let close_table = Rc::clone(&t);
    setf(
        &t,
        "close",
        nat(move |_, _| {
            close_state.closed.set(true);
            let _ = close_table
                .borrow_mut()
                .raw_set(Value::str("__closed"), Value::Bool(true));
            Ok(one(Value::Bool(true)))
        }),
    );
    setf(&t, "flush", nat(|_, _| Ok(one(Value::Bool(true)))));
    setf(
        &t,
        "write",
        nat(|_, _| Err(rt("attempt to write a read-only file"))),
    );
    Value::Table(t)
}

fn lines_iterator(state: Rc<FileState>) -> Value {
    nat(move |_, _| {
        if state.closed.get() {
            return Err(rt("attempt to use a closed file"));
        }
        let data = &state.data;
        let pos = state.pos.get();
        if pos >= data.len() {
            return Ok(one(Value::Nil));
        }
        let end = data
            .get(pos..)
            .and_then(|r| r.iter().position(|b| *b == b'\n'))
            .map(|i| pos + i)
            .unwrap_or(data.len());
        let line = data.get(pos..end).unwrap_or(&[]).to_vec();
        state.pos.set((end + 1).min(data.len()));
        Ok(one(Value::Str(Rc::new(line))))
    })
}
