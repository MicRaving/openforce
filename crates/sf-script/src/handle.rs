// SPDX-License-Identifier: GPL-3.0-or-later
//! Object handles: the only way a script names a live engine object.
//!
//! A script never holds a pointer into host memory. What it holds is a Lua `userdata` carrying
//! an [`ObjectHandle`] - a small, copyable `(class, id)` pair - and the host keeps the object
//! itself in a [`Registry`]. Every read or write goes through the registry, so a handle whose
//! object has been released, or a handle used as an object of the wrong class, produces a Lua
//! error at the call that used it rather than a dereference of something that is gone.

use std::any::Any;
use std::collections::HashMap;

use sf_lua::{LuaError, Value};

use crate::surface::CLASS_NAMES;

/// The class of an object: one of the names the register lists.
///
/// A tag can only be built for a name the register knows ([`ClassTag::of`]), so a handle can
/// never claim a class the engine does not have.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClassTag(&'static str);

impl ClassTag {
    /// The tag for a register class name, or `None` when the register lists no such class.
    pub fn of(name: &str) -> Option<ClassTag> {
        for class in CLASS_NAMES.iter() {
            if *class == name {
                return Some(ClassTag(class));
            }
        }
        None
    }

    /// The class name as the register spells it.
    pub fn name(self) -> &'static str {
        self.0
    }
}

impl std::fmt::Debug for ClassTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ClassTag({})", self.0)
    }
}

/// An object the host owns and scripts reach through a handle.
///
/// `Any` is the payload channel: a binding that knows which concrete object it declared
/// downcasts with [`ScriptObject::as_any`] or [`ScriptObject::as_any_mut`]. That downcast is
/// the only place a concrete type is recovered from a handle, which is why it can never be
/// done by accident.
pub trait ScriptObject: Any {
    /// The register class this object answers as.
    fn class(&self) -> &'static str;

    /// This object as `Any`, for a binding that knows its concrete type.
    fn as_any(&self) -> &dyn Any;

    /// This object as `Any`, mutably.
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// A script-visible name for a host object.
///
/// Handles are issued by a [`Registry`] and are unique within it. `Copy`, so passing one into
/// a binding costs nothing and no ownership question arises.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjectHandle {
    id: u64,
    class: ClassTag,
}

impl ObjectHandle {
    /// The registry-local id, never reused within one registry.
    pub fn id(self) -> u64 {
        self.id
    }

    /// The class this handle answers as.
    pub fn class(self) -> ClassTag {
        self.class
    }

    /// The class name as the register spells it.
    pub fn class_name(self) -> &'static str {
        self.class.name()
    }
}

impl std::fmt::Display for ObjectHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}#{}", self.class.name(), self.id)
    }
}

impl std::fmt::Debug for ObjectHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}#{}", self.class.name(), self.id)
    }
}

/// The handle a script-side value carries, or the error that says why it does not.
pub(crate) fn handle_of(value: Option<&Value>) -> sf_lua::R<ObjectHandle> {
    match value {
        Some(Value::UserData(userdata)) => match userdata.downcast_ref::<ObjectHandle>() {
            Some(handle) => Ok(*handle),
            None => Err(LuaError::runtime(
                "attempt to use a userdata that is not a script object handle",
            )),
        },
        Some(other) => Err(LuaError::runtime(format!(
            "script object handle expected, got {}",
            other.type_name()
        ))),
        None => Err(LuaError::runtime(
            "script object handle expected, got no value",
        )),
    }
}

/// The host-side table of live objects: one [`ObjectHandle`] per registered object.
///
/// Ids start at 1 and are never reused, so a stale handle can be recognised after its object
/// is released instead of silently naming whatever took its place.
#[derive(Default)]
pub struct Registry {
    next_id: u64,
    objects: HashMap<u64, Box<dyn ScriptObject>>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Registry {
        Registry {
            next_id: 1,
            objects: HashMap::new(),
        }
    }

    /// Take ownership of an object and return the handle that names it.
    pub fn insert(
        &mut self,
        class: ClassTag,
        object: Box<dyn ScriptObject>,
    ) -> sf_lua::R<ObjectHandle> {
        if object.class() != class.name() {
            return Err(LuaError::runtime(format!(
                "object of class `{}' cannot be registered as `{}'",
                object.class(),
                class.name()
            )));
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.objects.insert(id, object);
        Ok(ObjectHandle { id, class })
    }

    /// Release an object. `false` when the handle was not live.
    pub fn remove(&mut self, handle: ObjectHandle) -> bool {
        self.objects.remove(&handle.id).is_some()
    }

    /// Whether a handle still names an object.
    pub fn is_live(&self, handle: ObjectHandle) -> bool {
        self.objects.contains_key(&handle.id)
    }

    /// How many objects are live.
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// Whether no object is live.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// The object behind a handle, refused when the handle is stale or names another class.
    pub fn resolve_mut(&mut self, handle: ObjectHandle) -> sf_lua::R<&mut dyn ScriptObject> {
        let object = self.objects.get_mut(&handle.id).ok_or_else(|| {
            LuaError::runtime(format!(
                "unknown object handle {handle} (released or never issued)"
            ))
        })?;
        if object.class() != handle.class.name() {
            return Err(LuaError::runtime(format!(
                "object handle {handle} names a `{}' object",
                object.class()
            )));
        }
        Ok(object.as_mut())
    }

    /// The object behind a handle, read-only, with the same refusals as [`Registry::resolve_mut`].
    pub fn resolve(&self, handle: ObjectHandle) -> sf_lua::R<&dyn ScriptObject> {
        let object = self.objects.get(&handle.id).ok_or_else(|| {
            LuaError::runtime(format!(
                "unknown object handle {handle} (released or never issued)"
            ))
        })?;
        if object.class() != handle.class.name() {
            return Err(LuaError::runtime(format!(
                "object handle {handle} names a `{}' object",
                object.class()
            )));
        }
        Ok(object.as_ref())
    }
}
