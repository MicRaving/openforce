// SPDX-License-Identifier: GPL-3.0-or-later
//! The worked bindings: three declarations implemented end to end.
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
//!
//! The three were chosen because their names describe exactly what a minimal implementation
//! does, so nothing here can be mistaken for recovered gameplay behaviour, and because none
//! of them needs the simulation crate (WP-09) that a figure- or world-shaped method would.

use std::collections::BTreeMap;

use sf_lua::{lstr, LuaError, State, Value, R};

use crate::arity::Arity;
use crate::binding::text_of;
use crate::handle::ScriptObject;
use crate::server::ScriptServer;

/// Install the three worked bindings into `server`.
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
