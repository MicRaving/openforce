// SPDX-License-Identifier: GPL-3.0-or-later
//! Binding a register declaration to Rust, or refusing to bind it.
//!
//! A [`Target`] names one declaration: a class method or a free function. Three kinds of
//! binding answer for a target, and the difference between them is the point of this module:
//!
//! * **bound** - a hand-written implementation plus the [`Arity`] it was declared with. A
//!   class method's receiver is fetched from the registry, checked for liveness and class,
//!   and the call's argument count is checked before the implementation runs;
//! * **unbound** - a declaration with no implementation yet. It raises a specific Lua error
//!   naming the target and its address, so a missing binding is loud at the exact call that
//!   wanted it. It never returns nil, and never returns a placeholder a script could branch
//!   on;
//! * **shadowed** - the name is already provided by the Lua runtime one layer below (`type`
//!   and `foreach` are Lua's own functions and also appear in the register). Replacing them
//!   with an unbound stub would break working scripts, so they are left in place and the
//!   collision is reported by [`crate::InstallReport`].

use std::rc::{Rc, Weak};

use sf_lua::value::short_describe;
use sf_lua::{LuaError, LuaFn, State, Value, R};

use crate::arity::Arity;
use crate::handle::{handle_of, ScriptObject};
use crate::server::{HostInner, ScriptServer};

/// Which register declaration a binding answers for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// A class method: the class the register lists it under, and the method name.
    Method {
        class: &'static str,
        name: &'static str,
    },
    /// A free function.
    Free { name: &'static str },
}

impl Target {
    /// The target as the register spells it in a script call: `CGdFigure.GetACBase`, `free.Log`.
    pub fn describe(self) -> String {
        match self {
            Target::Method { class, name } => format!("{class}.{name}"),
            Target::Free { name } => format!("free.{name}"),
        }
    }

    /// The declaration's name, without its class.
    pub fn name(self) -> &'static str {
        match self {
            Target::Method { name, .. } | Target::Free { name } => name,
        }
    }

    /// The declaration's class, or `None` for a free function.
    pub fn class(self) -> Option<&'static str> {
        match self {
            Target::Method { class, .. } => Some(class),
            Target::Free { .. } => None,
        }
    }
}

/// The message every unbound declaration raises: the target, spelled as a script would name
/// it, and the address the register recorded for it.
pub fn not_bound_message(target: Target, address: u32) -> String {
    format!(
        "script API not bound yet: {} ({address:08x})",
        target.describe()
    )
}

/// Raised when a binding is asked to run after its [`ScriptServer`] is gone.
pub(crate) fn host_gone() -> LuaError {
    LuaError::runtime("the script host is gone (its ScriptServer was dropped)")
}

/// A declaration with no implementation yet. Raising is the whole of its behaviour.
pub(crate) struct Unbound {
    target: Target,
    address: u32,
}

impl Unbound {
    pub(crate) fn new(target: Target, address: u32) -> Unbound {
        Unbound { target, address }
    }
}

impl LuaFn for Unbound {
    fn call(&self, _st: &mut State, _args: &[Value]) -> R<Vec<Value>> {
        Err(LuaError::runtime(not_bound_message(
            self.target,
            self.address,
        )))
    }

    fn describe(&self) -> String {
        self.target.describe()
    }
}

/// The implementation of a class method.
///
/// `object` is the host object the receiver handle names; `args` are the call's **explicit**
/// arguments, so the receiver is not among them. Implementations downcast `object` to the
/// concrete type they declared and may change it in place.
pub type MethodImpl = fn(&mut State, &mut dyn ScriptObject, &[Value]) -> R<Vec<Value>>;

/// The implementation of a free function. `server` is the host that owns the bindings, for a
/// free function that needs a handle resolved; `args` are the call's arguments.
pub type FreeImpl = fn(&mut State, &ScriptServer, &[Value]) -> R<Vec<Value>>;

/// A class method whose receiver is a handle.
pub(crate) struct BoundMethod {
    inner: Weak<HostInner>,
    class: &'static str,
    name: &'static str,
    arity: Arity,
    imp: MethodImpl,
}

impl BoundMethod {
    pub(crate) fn new(
        inner: Weak<HostInner>,
        class: &'static str,
        name: &'static str,
        arity: Arity,
        imp: MethodImpl,
    ) -> BoundMethod {
        BoundMethod {
            inner,
            class,
            name,
            arity,
            imp,
        }
    }

    /// The handle a call's receiver carries, refused when it is missing or of another class.
    fn receiver(&self, value: Option<&Value>) -> R<crate::handle::ObjectHandle> {
        let handle = handle_of(value)?;
        if handle.class_name() != self.class {
            return Err(LuaError::runtime(format!(
                "bad self to `{}' ({} handle expected, got {})",
                self.name,
                self.class,
                handle.class_name()
            )));
        }
        Ok(handle)
    }
}

impl LuaFn for BoundMethod {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        let handle = self.receiver(args.first())?;
        let explicit = args.get(1..).unwrap_or(&[]);
        if !self.arity.accepts(explicit.len()) {
            return Err(LuaError::runtime(format!(
                "bad argument count to `{}' (expected {}, got {})",
                self.name,
                self.arity.describe(),
                explicit.len()
            )));
        }
        let inner = self.inner.upgrade().ok_or_else(host_gone)?;
        let mut registry = inner.registry_mut();
        let object = registry.resolve_mut(handle)?;
        (self.imp)(st, object, explicit)
    }

    fn describe(&self) -> String {
        format!("method `{}' of class `{}'", self.name, self.class)
    }
}

/// A free function that is implemented.
pub(crate) struct BoundFree {
    inner: Weak<HostInner>,
    name: &'static str,
    arity: Arity,
    imp: FreeImpl,
}

impl BoundFree {
    pub(crate) fn new(
        inner: Weak<HostInner>,
        name: &'static str,
        arity: Arity,
        imp: FreeImpl,
    ) -> BoundFree {
        BoundFree {
            inner,
            name,
            arity,
            imp,
        }
    }
}

impl LuaFn for BoundFree {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        if !self.arity.accepts(args.len()) {
            return Err(LuaError::runtime(format!(
                "bad argument count to `{}' (expected {}, got {})",
                self.name,
                self.arity.describe(),
                args.len()
            )));
        }
        let inner = self.inner.upgrade().ok_or_else(host_gone)?;
        let server = ScriptServer::from_inner(inner);
        (self.imp)(st, &server, args)
    }

    fn describe(&self) -> String {
        format!("function `{}'", self.name)
    }
}

/// The text a value contributes to a log line, without a table dump.
pub(crate) fn text_of(value: &Value) -> String {
    match value.to_bytes() {
        Some(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        None => short_describe(value),
    }
}

/// Build the `Rc<dyn LuaFn>` a table or global holds.
pub(crate) fn shared(f: impl LuaFn + 'static) -> Rc<dyn LuaFn> {
    Rc::new(f)
}
