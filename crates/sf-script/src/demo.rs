// SPDX-License-Identifier: GPL-3.0-or-later
//! The worked bindings: five declarations implemented end to end.
//!
//! They exist to prove the machinery by execution, not to claim the engine's behaviour. Every
//! one of them is declared [`Arity::Host`] - "this is the count our own function takes", never
//! [`Arity::Known`], which is reserved for a count recovered from the original wrapper. Their
//! behaviour is ours and is stated in full here:
//!
//! * `Log` (free, `005c46e0`) appends its arguments, tab-separated and newline-terminated, to
//!   the state's output sink and returns the number of bytes it appended. It is the host's
//!   log sink; the engine's own logging convention (T7.5) is not matched yet and is not
//!   claimed.
//! * `CUtlConfigFile.SetString` (`007929e0`) and `CUtlConfigFile.GetString` (`00792380`) are a
//!   key/value string store on a host object of that class. This is plumbing - the proof that
//!   a method reaches through a handle into host state - and not the original's config-file
//!   format, which belongs with the `Utl`-equivalent code in the data layer.
//! * `CUtlConfigFile.GetInt` (`00792250`) and `.GetBool` (`00792000`) are the engine's own
//!   lookup, read from `007883C0`/`007885F0` and the wrapper `007891B0`: the receiver is only
//!   type-checked, the first argument names a **global** of the Lua state, the second a field
//!   of it, and the third is the fallback. A numeric field is converted (an integer by the
//!   C cast, a bool by the `1.1920929e-07` epsilon); anything else gives the fallback.
//!
//! The five were chosen because their names describe exactly what a minimal implementation
//! does, so nothing here can be mistaken for recovered gameplay behaviour, and because none
//! of them needs the simulation crate (WP-09) that a figure- or world-shaped method would.

use std::collections::BTreeMap;

use sf_lua::{lstr, LuaError, State, Value, R};

use crate::arity::Arity;
use crate::binding::text_of;
use crate::handle::ScriptObject;
use crate::server::ScriptServer;

/// Install the five worked bindings into `server`.
pub(crate) fn bind(server: &ScriptServer) -> R<()> {
    server.bind_free(
        "Log",
        Arity::Host {
            min: 0,
            max: usize::MAX,
        },
        log,
    )?;
    server.bind_method(
        "CUtlConfigFile",
        "SetString",
        Arity::Host { min: 2, max: 2 },
        set_string,
    )?;
    server.bind_method(
        "CUtlConfigFile",
        "GetString",
        Arity::Host { min: 1, max: 1 },
        get_string,
    )?;
    server.bind_method(
        "CUtlConfigFile",
        "GetInt",
        Arity::Host { min: 2, max: 3 },
        get_int,
    )?;
    server.bind_method(
        "CUtlConfigFile",
        "GetBool",
        Arity::Host { min: 2, max: 3 },
        get_bool,
    )?;
    Ok(())
}

/// The host object the two `CUtlConfigFile` demonstrations work on: string values keyed by
/// name. A `BTreeMap` rather than a hash map so iteration order is reproducible.
#[derive(Default)]
pub struct ConfigFileObject {
    values: BTreeMap<String, String>,
}

impl ConfigFileObject {
    /// An empty store.
    pub fn new() -> ConfigFileObject {
        ConfigFileObject::default()
    }

    /// The value stored under `key`, if any.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// How many entries the store holds.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

impl ScriptObject for ConfigFileObject {
    fn class(&self) -> &'static str {
        "CUtlConfigFile"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// `Log(...)` - see the module comment for what it promises.
fn log(st: &mut State, _server: &ScriptServer, args: &[Value]) -> R<Vec<Value>> {
    let mut line = String::new();
    for (i, value) in args.iter().enumerate() {
        if i > 0 {
            line.push('\t');
        }
        line.push_str(&text_of(value));
    }
    line.push('\n');
    st.write_output(&line);
    Ok(vec![Value::Number(line.len() as f64)])
}

/// `CUtlConfigFile:SetString(key, value)`.
fn set_string(_st: &mut State, object: &mut dyn ScriptObject, args: &[Value]) -> R<Vec<Value>> {
    let key = string_arg(args, 0, "SetString")?;
    let value = string_arg(args, 1, "SetString")?;
    let store = store_mut(object, "SetString")?;
    store.values.insert(key, value);
    Ok(Vec::new())
}

/// `CUtlConfigFile:GetString(key)` - the stored value, or nil.
fn get_string(_st: &mut State, object: &mut dyn ScriptObject, args: &[Value]) -> R<Vec<Value>> {
    let key = string_arg(args, 0, "GetString")?;
    let store = store_mut(object, "GetString")?;
    Ok(vec![match store.get(&key) {
        Some(value) => Value::Str(lstr(value)),
        None => Value::Nil,
    }])
}

/// `CUtlConfigFile:GetInt(section, key, default)` - `0x00792250` through the wrapper
/// `0x007891B0` and the helper `0x007883C0`: the receiver is type-checked and never read, the
/// value is the global `section`'s field `key` when it is a number, converted to a C int
/// (`0x00A761C0`), else the third argument.
fn get_int(st: &mut State, _object: &mut dyn ScriptObject, args: &[Value]) -> R<Vec<Value>> {
    let section = string_arg(args, 0, "GetInt")?;
    let key = string_arg(args, 1, "GetInt")?;
    let fallback = args.get(2).cloned().unwrap_or(Value::Nil);
    Ok(vec![match config_number(st, &section, &key) {
        Some(n) => Value::Number(f64::from(n as i32)),
        None => fallback,
    }])
}

/// `CUtlConfigFile:GetBool(section, key, default)` - `0x00792000` through the same pair: a
/// number is true when it lies beyond `±1.1920929e-07` (the engine's float epsilon), else the
/// third argument's truth.
fn get_bool(st: &mut State, _object: &mut dyn ScriptObject, args: &[Value]) -> R<Vec<Value>> {
    let section = string_arg(args, 0, "GetBool")?;
    let key = string_arg(args, 1, "GetBool")?;
    let fallback = args.get(2).cloned().unwrap_or(Value::Nil);
    Ok(vec![match config_number(st, &section, &key) {
        Some(n) => Value::Bool(n.abs() > 1.1920929e-07),
        None => Value::Bool(truthy(&fallback)),
    }])
}

/// The number `_G[section][key]` holds: the engine pushes `section` as a global
/// (`0x004039F0`), requires that value to be a table (type 4, `0x00403550`), indexes it with
/// `key` (`0x00403A50`) and converts a numeric value (`0x004035F0`, `0x00403720`). A numeric
/// string counts, as Lua 4.0's `lua_isnumber` accepts it.
fn config_number(st: &State, section: &str, key: &str) -> Option<f64> {
    let Value::Table(table) = st.get_global(section) else {
        return None;
    };
    let value = table.borrow().raw_get(&Value::str(key));
    match value {
        Value::Number(n) => Some(n),
        Value::Int(i) => Some(i as f64),
        Value::Str(bytes) => String::from_utf8_lossy(&bytes).trim().parse().ok(),
        _ => None,
    }
}

/// Lua's truth of a value (a failed lookup answers the fallback): nil and false are false,
/// everything else true.
fn truthy(value: &Value) -> bool {
    !matches!(value, Value::Nil | Value::Bool(false))
}

/// The concrete store behind a receiver handle, refused if the handle names a different class.
fn store_mut<'a>(object: &'a mut dyn ScriptObject, name: &str) -> R<&'a mut ConfigFileObject> {
    let class = object.class();
    match object.as_any_mut().downcast_mut::<ConfigFileObject>() {
        Some(store) => Ok(store),
        None => Err(LuaError::runtime(format!(
            "bad self to `{name}' (a CUtlConfigFile object expected, got `{class}')"
        ))),
    }
}

/// An explicit argument as text, with the bad-argument shape the runtime uses.
fn string_arg(args: &[Value], i: usize, who: &str) -> R<String> {
    match args.get(i) {
        Some(value) => match value.to_bytes() {
            Some(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            None => Err(LuaError::runtime(format!(
                "bad argument #{} to `{who}' (string expected, got {})",
                i + 1,
                value.type_name()
            ))),
        },
        None => Err(LuaError::runtime(format!(
            "bad argument #{} to `{who}' (string expected, got no value)",
            i + 1
        ))),
    }
}
