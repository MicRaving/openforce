// SPDX-License-Identifier: GPL-3.0-or-later
//! The parameter values GDS hands to an engine constructor.
//!
//! `GdsActionConditionSystem.CreateExecuteString` turns a `Define*` record into
//! `sFunction(p1, p2, ...)` and runs it with `dostring`, so a constructor receives the
//! *checked* positional values: constants from the record, the script's own numbers and
//! strings after `iModifyFactor` scaling, and — for `AND`/`OR`/`NOT` — already-built
//! condition objects (`SF2-SCRIPT-PARAMS`). This module is that value set, kept apart from
//! `sf_lua::Value` so the evaluator never needs a Lua state.

use std::fmt::Write as _;
use std::rc::Rc;

use sf_lua::Value;

use crate::runtime::CondRef;

/// One constructor argument.
#[derive(Clone)]
pub enum Arg {
    Nil,
    /// A whole number: the engine compares and stores 32-bit signed integers
    /// (`SF2-SCRIPT-VAROPS`).
    Int(i32),
    /// A non-integral number (a direction in radians, a coordinate).
    Num(f64),
    Str(Rc<str>),
    /// A condition object, as `CScriptConditionAND`, `CScriptConditionOR` and
    /// `CScriptConditionNOT` receive it (`SF2-SCRIPT-LOGIC`).
    Cond(CondRef),
}

impl Arg {
    pub fn str(s: &str) -> Arg {
        Arg::Str(Rc::from(s))
    }

    pub fn as_int(&self) -> Option<i32> {
        match self {
            Arg::Int(i) => Some(*i),
            Arg::Num(n) => Some(trunc_i32(*n)),
            Arg::Str(s) => s.trim().parse::<f64>().ok().map(trunc_i32),
            Arg::Nil | Arg::Cond(_) => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Arg::Int(i) => Some(f64::from(*i)),
            Arg::Num(n) => Some(*n),
            Arg::Str(s) => s.trim().parse::<f64>().ok(),
            Arg::Nil | Arg::Cond(_) => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Arg::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The argument as a `ScriptWorld` sees it: conditions become their class name so a
    /// forwarded query stays printable and comparable.
    pub fn describe(&self) -> String {
        match self {
            Arg::Nil => "nil".to_string(),
            Arg::Int(i) => i.to_string(),
            Arg::Num(n) => sf_lua::format_number(*n),
            Arg::Str(s) => format!("\"{s}\""),
            Arg::Cond(c) => c.borrow().class.clone(),
        }
    }
}

impl std::fmt::Debug for Arg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

/// A Lua value as a constructor argument. A Lua number is whole or not: the engine's
/// parameter layer has already scaled it, and `ktSecondsParam` produces whole steps
/// (`SF2-SCRIPT-STEP`).
pub fn arg_from_value(v: &Value) -> Arg {
    match v {
        Value::Number(n) => number_arg(*n),
        Value::Int(i) => number_arg(*i as f64),
        Value::Str(s) => Arg::Str(Rc::from(String::from_utf8_lossy(s).into_owned())),
        Value::Bool(b) => Arg::Int(i32::from(*b)),
        Value::UserData(u) => match u.downcast_ref::<crate::obj::ScriptObject>() {
            Some(crate::obj::ScriptObject::Condition(c)) => Arg::Cond(Rc::clone(c)),
            _ => Arg::Nil,
        },
        Value::Nil | Value::Table(_) | Value::Function(_) => Arg::Nil,
    }
}

fn number_arg(n: f64) -> Arg {
    if n.is_finite() && n == n.trunc() && n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX) {
        Arg::Int(n as i32)
    } else {
        Arg::Num(n)
    }
}

fn trunc_i32(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    let t = n.trunc();
    if t <= f64::from(i32::MIN) {
        i32::MIN
    } else if t >= f64::from(i32::MAX) {
        i32::MAX
    } else {
        t as i32
    }
}

/// `"class(a, b)"`, the shape a recorded world call carries.
pub fn call_text(class: &str, args: &[Arg]) -> String {
    let mut out = String::with_capacity(class.len() + 8);
    out.push_str(class);
    out.push('(');
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{}", a.describe());
    }
    out.push(')');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_number_is_a_32_bit_integer() {
        assert!(matches!(arg_from_value(&Value::num(1.0)), Arg::Int(1)));
        assert!(matches!(arg_from_value(&Value::num(0.0)), Arg::Int(0)));
        assert!(matches!(arg_from_value(&Value::num(-3.0)), Arg::Int(-3)));
    }

    #[test]
    fn a_fraction_survives_as_a_float() {
        // A direction in radians arrives as pi/180 * degrees (`SF2-SCRIPT-CMD-FIGURELOOKATDIRECTION`).
        assert!(matches!(arg_from_value(&Value::num(0.5)), Arg::Num(n) if (n - 0.5).abs() < 1e-12));
    }

    #[test]
    fn a_number_too_large_for_an_integer_stays_a_float() {
        assert!(matches!(arg_from_value(&Value::num(1e12)), Arg::Num(_)));
    }
}
