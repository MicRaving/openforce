// SPDX-License-Identifier: GPL-3.0-or-later
//! The resolved values: one map from key to value, typed readers, and the defaults.
//!
//! A [`Config`] always holds **every** registry key (its default at least), so a reader can never
//! miss: it asks for a key and gets a value with the right type. A reader whose key is somehow
//! absent or of the wrong kind still gets the key's default, never a panic (`AGENTS.md`, rule "No panics on input").

use crate::keys::{DefaultValue, Key, Kind, Section};
use std::collections::BTreeMap;

/// A value from a file or a default.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// [`Kind::F32`].
    F32(f32),
    /// [`Kind::F32List`].
    F32List(Vec<f32>),
    /// [`Kind::Int`].
    Int(i64),
    /// [`Kind::Bool`].
    Bool(bool),
    /// [`Kind::Text`].
    Text(String),
}

impl Value {
    /// The kind of this value.
    pub fn kind(&self) -> Kind {
        match self {
            Value::F32(_) => Kind::F32,
            Value::F32List(_) => Kind::F32List,
            Value::Int(_) => Kind::Int,
            Value::Bool(_) => Kind::Bool,
            Value::Text(_) => Kind::Text,
        }
    }

    /// The value as a config file writes it.
    pub fn render(&self) -> String {
        match self {
            Value::F32(v) => render_f32(*v),
            Value::F32List(list) => list
                .iter()
                .map(|v| render_f32(*v))
                .collect::<Vec<_>>()
                .join(", "),
            Value::Int(v) => v.to_string(),
            Value::Bool(v) => if *v { "true" } else { "false" }.to_string(),
            Value::Text(v) => format!("\"{v}\""),
        }
    }
}

/// One decimal the way a file writes it: the shortest form that reads back to the same bits.
pub fn render_f32(value: f32) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    format!("{value}")
}

/// A default rendered the way a file writes it.
pub fn render_default(default: DefaultValue) -> String {
    match default {
        DefaultValue::F32(v) => render_f32(v),
        DefaultValue::F32List(list) => list
            .iter()
            .map(|v| render_f32(*v))
            .collect::<Vec<_>>()
            .join(", "),
        DefaultValue::Int(v) => v.to_string(),
        DefaultValue::Bool(v) => if v { "true" } else { "false" }.to_string(),
        DefaultValue::Text(v) => format!("\"{v}\""),
    }
}

/// The value behind a default.
pub fn value_of_default(default: DefaultValue) -> Value {
    match default {
        DefaultValue::F32(v) => Value::F32(v),
        DefaultValue::F32List(list) => Value::F32List(list.to_vec()),
        DefaultValue::Int(v) => Value::Int(v),
        DefaultValue::Bool(v) => Value::Bool(v),
        DefaultValue::Text(v) => Value::Text(v.to_string()),
    }
}

/// Every key's value: the registry's defaults, overridden by the applied layers in order.
#[derive(Clone, Debug)]
pub struct Config {
    values: BTreeMap<(Section, &'static str), Value>,
}

impl Default for Config {
    fn default() -> Config {
        Config::defaults()
    }
}

impl Config {
    /// Every key at its registry default: exactly the build before the tuning file existed.
    pub fn defaults() -> Config {
        let mut config = Config {
            values: BTreeMap::new(),
        };
        for key in crate::keys::all() {
            config
                .values
                .insert((key.section, key.key), value_of_default(key.default));
        }
        config
    }

    /// The value stored for a key (`None` only for a key the registry does not have).
    pub fn get(&self, key: Key) -> Option<&Value> {
        self.values.get(&(key.section, key.key))
    }

    /// Store a value. `false` when its kind (or, for a list, its length) does not match the key;
    /// the previous value is kept.
    pub fn set(&mut self, key: Key, value: Value) -> bool {
        if value.kind() != key.kind {
            return false;
        }
        if let (Value::F32List(list), DefaultValue::F32List(want)) = (&value, key.default) {
            if list.len() != want.len() {
                return false;
            }
        }
        self.values.insert((key.section, key.key), value);
        true
    }

    /// The float a key holds, else its default.
    pub fn f32(&self, key: Key) -> f32 {
        match self.get(key) {
            Some(Value::F32(v)) => *v,
            _ => default_f32(key),
        }
    }

    /// The list a key holds, else its default.
    pub fn f32_list(&self, key: Key) -> Vec<f32> {
        match self.get(key) {
            Some(Value::F32List(v)) => v.clone(),
            _ => default_f32_list(key),
        }
    }

    /// The list a key holds as a fixed-size array, else its default. `None` when the key is not a
    /// list of exactly `N`.
    pub fn f32_array<const N: usize>(&self, key: Key) -> Option<[f32; N]> {
        let list = self.f32_list(key);
        list.try_into().ok()
    }

    /// The whole number a key holds, else its default.
    pub fn int(&self, key: Key) -> i64 {
        match self.get(key) {
            Some(Value::Int(v)) => *v,
            _ => default_int(key),
        }
    }

    /// [`Config::int`] as a `u32` (negative and out-of-range values clamp; the registry holds the
    /// bound in the meaning).
    pub fn u32(&self, key: Key) -> u32 {
        u32::try_from(self.int(key)).unwrap_or(0)
    }

    /// [`Config::int`] as a `usize`.
    pub fn usize(&self, key: Key) -> usize {
        usize::try_from(self.int(key)).unwrap_or(0)
    }

    /// The switch a key holds, else its default.
    pub fn bool(&self, key: Key) -> bool {
        match self.get(key) {
            Some(Value::Bool(v)) => *v,
            _ => default_bool(key),
        }
    }

    /// The text a key holds, else its default.
    pub fn text(&self, key: Key) -> &str {
        match self.get(key) {
            Some(Value::Text(v)) => v,
            _ => default_text(key),
        }
    }

    /// Every value, in section then key order (the reference's order).
    pub fn entries(&self) -> impl Iterator<Item = (Key, &Value)> {
        crate::keys::all().filter_map(move |key| self.get(key).map(|value| (key, value)))
    }
}

// The defaults without building a map: the readers' fallback when nothing is installed, so a read
// on a run without a tuning file allocates nothing (`sf_config::f32` is on per-frame paths).

/// The float default of `key`.
pub fn default_f32(key: Key) -> f32 {
    match key.default {
        DefaultValue::F32(v) => v,
        _ => 0.0,
    }
}

/// The list default of `key`.
pub fn default_f32_list(key: Key) -> Vec<f32> {
    match key.default {
        DefaultValue::F32List(v) => v.to_vec(),
        _ => Vec::new(),
    }
}

/// The whole-number default of `key`.
pub fn default_int(key: Key) -> i64 {
    match key.default {
        DefaultValue::Int(v) => v,
        _ => 0,
    }
}

/// The switch default of `key`.
pub fn default_bool(key: Key) -> bool {
    match key.default {
        DefaultValue::Bool(v) => v,
        _ => false,
    }
}

/// The text default of `key`.
pub fn default_text(key: Key) -> &'static str {
    match key.default {
        DefaultValue::Text(v) => v,
        _ => "",
    }
}
