// SPDX-License-Identifier: GPL-3.0-or-later
//! The script host: live objects, class tables, and installation of the register.
//!
//! [`ScriptServer::install`] walks [`surface::SURFACE`] and gives every declaration a home.
//! Class methods go into a global table named after their class (`CGdFigure`, `CUtlConfigFile`,
//! ...), which is how tolua++ presents classes; free functions become globals - except the
//! two names the Lua runtime already provides, which are left alone and reported.
//! Declarations with no implementation get the loud unbound stub of [`crate::binding`].
//!
//! Script-visible objects are `userdata` carrying an [`ObjectHandle`] with tag [`HANDLE_TAG`],
//! whose `gettable` event resolves `handle.Method` through the class's table. So
//! `figure:GetLifeCurrentMax()` is an ordinary Lua index followed by an ordinary call, and the
//! receiver arrives at the binding as the first argument.
//!
//! Install one server per state: the tag event and the class globals are state-wide, so a
//! second server would take over the first server's handles.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use sf_lua::{LuaError, LuaFn, State, Table, Tag, UserData, Value, R};

use crate::arity::Arity;
use crate::binding::Unbound;
use crate::binding::{host_gone, BoundFree, BoundMethod, FreeImpl, MethodImpl, Target};
use crate::handle::{handle_of, ClassTag, ObjectHandle, Registry, ScriptObject};
use crate::surface::{self, CLASS_NAMES, SURFACE};

/// The tag every script-visible object handle carries. Tag 0 stays the default tag of fresh
/// values, so a handle is not confused with the state's own userdata.
pub const HANDLE_TAG: Tag = 1;

/// The key under which a state keeps the host that installed its bindings.
pub const HOST_KEY: &str = "sf-script.host";

/// The event name the interpreter dispatches for `value.name` (`Event::Gettable`).
const INDEX_EVENT: &str = "gettable";

/// Everything a server shares with the functions it installed.
pub(crate) struct HostInner {
    registry: RefCell<Registry>,
    classes: HashMap<&'static str, Rc<RefCell<Table>>>,
    free: RefCell<HashMap<&'static str, Rc<dyn LuaFn>>>,
    arities: RefCell<HashMap<Target, Arity>>,
}

impl HostInner {
    pub(crate) fn registry_mut(&self) -> std::cell::RefMut<'_, Registry> {
        self.registry.borrow_mut()
    }

    /// The table holding a class's methods, if the register lists that class.
    pub(crate) fn class_table(&self, name: &str) -> Option<Rc<RefCell<Table>>> {
        self.classes.get(name).map(Rc::clone)
    }

    fn free_binding(&self, name: &str) -> Option<Rc<dyn LuaFn>> {
        self.free.borrow().get(name).map(Rc::clone)
    }

    fn note_arity(&self, target: Target, arity: Arity) {
        self.arities.borrow_mut().insert(target, arity);
    }

    /// Give a declaration a starting arity without disturbing one a binding already declared.
    ///
    /// The starting arity is the **decoded declared arity** for that register entry
    /// ([`crate::declared_table`]): the original wrapper's argument count, measured from the
    /// golden binary. A binding that declares its own arity (the worked examples, or a host
    /// binding) still wins, because it is a fact about *our* function.
    fn note_default_arity(&self, target: Target, declared: Arity) {
        self.arities.borrow_mut().entry(target).or_insert(declared);
    }
}

/// What an installation put into the state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstallReport {
    /// Declarations handled (the register's size).
    pub entries: usize,
    /// Class tables installed as globals.
    pub class_tables: usize,
    /// Class methods that received the unbound stub.
    pub methods: usize,
    /// Class methods that were already implemented and left in place.
    pub bound: usize,
    /// Free names installed as globals (implemented or stubbed).
    pub free_globals: usize,
    /// Free names left to the Lua runtime, which already provides them.
    pub shadowed: Vec<&'static str>,
}

impl InstallReport {
    /// Whether every class-method declaration has a home.
    pub fn methods_accounted_for(&self) -> bool {
        self.methods.saturating_add(self.bound) == surface::SURFACE_CLASS_METHODS
    }

    /// Whether every free-function declaration has a home.
    pub fn free_accounted_for(&self) -> bool {
        self.free_globals.saturating_add(self.shadowed.len()) == surface::SURFACE_FREE_FUNCTIONS
    }
}

/// The host side of the script API: live objects, class tables, and the register.
///
/// Cheap to clone: every clone shares the same objects and tables.
#[derive(Clone)]
pub struct ScriptServer {
    inner: Rc<HostInner>,
}

impl Default for ScriptServer {
    fn default() -> Self {
        ScriptServer::new()
    }
}

impl ScriptServer {
    /// A host with the register's classes known and no bindings implemented yet.
    pub fn new() -> ScriptServer {
        let mut classes = HashMap::new();
        for name in CLASS_NAMES.iter() {
            classes.insert(*name, Table::shared());
        }
        ScriptServer {
            inner: Rc::new(HostInner {
                registry: RefCell::new(Registry::new()),
                classes,
                free: RefCell::new(HashMap::new()),
                arities: RefCell::new(HashMap::new()),
            }),
        }
    }

    /// A host with the worked bindings of [`crate::demo`] in place. The register's other 754
    /// declarations stay unbound.
    pub fn with_demonstrations() -> R<ScriptServer> {
        let server = ScriptServer::new();
        crate::demo::bind(&server)?;
        Ok(server)
    }

    /// A server sharing another server's objects and tables (used by the bindings themselves).
    pub(crate) fn from_inner(inner: Rc<HostInner>) -> ScriptServer {
        ScriptServer { inner }
    }

    /// Register the whole surface into `st`.
    pub fn install(&self, st: &mut State) -> R<InstallReport> {
        let mut report = InstallReport {
            entries: SURFACE.len(),
            class_tables: CLASS_NAMES.len(),
            ..InstallReport::default()
        };

        for name in CLASS_NAMES.iter() {
            if let Some(table) = self.inner.class_table(name) {
                st.set_global(name, Value::Table(table));
            }
        }

        for (index, entry) in SURFACE.iter().enumerate() {
            let target = match entry.class {
                Some(class) => Target::Method {
                    class,
                    name: entry.name,
                },
                None => Target::Free { name: entry.name },
            };
            let declared = crate::declared_table::DECLARED_ARITY
                .get(index)
                .copied()
                .unwrap_or_else(Arity::unrecovered);
            self.inner.note_default_arity(target, declared);

            match entry.class {
                Some(class) => {
                    let Some(table) = self.inner.class_table(class) else {
                        continue;
                    };
                    if !table.borrow().raw_get(&Value::str(entry.name)).is_nil() {
                        report.bound = report.bound.saturating_add(1);
                        continue;
                    }
                    let stub = crate::binding::shared(Unbound::new(target, entry.address));
                    table
                        .borrow_mut()
                        .raw_set(Value::str(entry.name), Value::Function(stub))?;
                    report.methods = report.methods.saturating_add(1);
                }
                None => {
                    if let Some(f) = self.inner.free_binding(entry.name) {
                        st.set_global(entry.name, Value::Function(f));
                        report.free_globals = report.free_globals.saturating_add(1);
                        continue;
                    }
                    if !st.get_global(entry.name).is_nil() {
                        report.shadowed.push(entry.name);
                        continue;
                    }
                    let stub = crate::binding::shared(Unbound::new(target, entry.address));
                    st.set_global(entry.name, Value::Function(stub));
                    report.free_globals = report.free_globals.saturating_add(1);
                }
            }
        }

        self.install_type_events(st)?;
        self.keep_alive(st)?;
        Ok(report)
    }

    /// Bind one class method of the register.
    ///
    /// The name must be a declaration of `class` in the register; the address and the class
    /// table come from the register, never from the caller.
    pub fn bind_method(
        &self,
        class: &'static str,
        name: &'static str,
        arity: Arity,
        imp: MethodImpl,
    ) -> R<()> {
        let target = Target::Method { class, name };
        if surface::find_method(class, name).is_none() {
            return Err(not_a_declaration(target));
        }
        let table = self
            .inner
            .class_table(class)
            .ok_or_else(|| LuaError::runtime(format!("unknown script class `{class}'")))?;
        let bound = BoundMethod::new(Rc::downgrade(&self.inner), class, name, arity, imp);
        table.borrow_mut().raw_set(
            Value::str(name),
            Value::Function(crate::binding::shared(bound)),
        )?;
        self.inner.note_arity(target, arity);
        Ok(())
    }

    /// Bind one free function of the register.
    pub fn bind_free(&self, name: &'static str, arity: Arity, imp: FreeImpl) -> R<()> {
        let target = Target::Free { name };
        if surface::find_free(name).is_none() {
            return Err(not_a_declaration(target));
        }
        let bound = BoundFree::new(Rc::downgrade(&self.inner), name, arity, imp);
        self.inner
            .free
            .borrow_mut()
            .insert(name, crate::binding::shared(bound));
        self.inner.note_arity(target, arity);
        Ok(())
    }

    /// The arity the server holds for a declaration: [`Arity::unrecovered`] until a binding
    /// declares one.
    pub fn arity_of(&self, target: Target) -> Option<Arity> {
        self.inner.arities.borrow().get(&target).copied()
    }

    /// Take ownership of an object and return the handle that names it.
    pub fn register_object(
        &self,
        class: &'static str,
        object: Box<dyn ScriptObject>,
    ) -> R<ObjectHandle> {
        let tag = ClassTag::of(class)
            .ok_or_else(|| LuaError::runtime(format!("unknown script class `{class}'")))?;
        self.inner.registry_mut().insert(tag, object)
    }

    /// Release an object. `false` when the handle was not live.
    pub fn release_object(&self, handle: ObjectHandle) -> bool {
        self.inner.registry_mut().remove(handle)
    }

    /// Whether a handle still names an object.
    pub fn is_live(&self, handle: ObjectHandle) -> bool {
        self.inner.registry.borrow().is_live(handle)
    }

    /// How many objects are live.
    pub fn object_count(&self) -> usize {
        self.inner.registry.borrow().len()
    }

    /// The Lua value a script sees for a handle.
    ///
    /// A handle that has since been released still becomes a value; the call that uses it is
    /// what refuses, with a message naming the handle. That is deliberate: a script holding a
    /// stale object should fail at the statement that used it, not at the one that received it.
    pub fn handle_value(&self, handle: ObjectHandle) -> Value {
        Value::UserData(UserData::new(HANDLE_TAG, handle))
    }

    /// The table holding a class's methods, after installation.
    pub fn class_table(&self, class: &str) -> Option<Rc<RefCell<Table>>> {
        self.inner.class_table(class)
    }

    /// Look at the host object a handle names, as the concrete type the host registered.
    ///
    /// The host side of the bridge needs this to see what a script did (a test asserting that
    /// `SetString` reached host state, an editor reading a camera back). `None` when the handle
    /// is stale, or when the object is of another type than `T`.
    pub fn inspect_object<T, O>(
        &self,
        handle: ObjectHandle,
        inspect: impl FnOnce(&T) -> O,
    ) -> Option<O>
    where
        T: ScriptObject,
    {
        let registry = self.inner.registry.borrow();
        let object = registry.resolve(handle).ok()?;
        object.as_any().downcast_ref::<T>().map(inspect)
    }

    /// The `gettable` event that turns `handle.Method` into the class's method.
    fn install_type_events(&self, st: &mut State) -> R<()> {
        let index: Rc<dyn LuaFn> = crate::binding::shared(HandleIndex {
            inner: Rc::downgrade(&self.inner),
        });
        st.tag_methods(HANDLE_TAG)
            .borrow_mut()
            .raw_set(Value::str(INDEX_EVENT), Value::Function(index))
    }

    /// Put the host into the state's registry table so bound declarations outlive the
    /// `ScriptServer` value that installed them. [`server_of`] gets it back.
    fn keep_alive(&self, st: &mut State) -> R<()> {
        let registry = st.registry();
        let mut table = registry.borrow_mut();
        table.raw_set(
            Value::str(HOST_KEY),
            Value::UserData(UserData::new(0, self.clone())),
        )
    }
}

/// The `gettable` event of tag [`HANDLE_TAG`]: resolves a method name through the receiver's
/// class table. An unknown name yields nil, exactly as an index into a class table would.
struct HandleIndex {
    inner: Weak<HostInner>,
}

impl LuaFn for HandleIndex {
    fn call(&self, _st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        let handle = handle_of(args.first())?;
        let name = match args.get(1) {
            Some(Value::Str(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            _ => return Ok(vec![Value::Nil]),
        };
        let inner = self.inner.upgrade().ok_or_else(host_gone)?;
        let table = inner.class_table(handle.class_name()).ok_or_else(|| {
            LuaError::runtime(format!("unknown script class `{}'", handle.class_name()))
        })?;
        let key = Value::str(&name);
        let method = table.borrow().raw_get(&key);
        Ok(vec![method])
    }

    fn describe(&self) -> String {
        "script object handle".to_string()
    }
}

fn not_a_declaration(target: Target) -> LuaError {
    LuaError::runtime(format!(
        "{} is not a declaration in the script-API register",
        target.describe()
    ))
}

/// The host that installed a state's bindings, if one did.
pub fn server_of(st: &State) -> Option<ScriptServer> {
    let registry = st.registry();
    let value = registry.borrow().raw_get(&Value::str(HOST_KEY));
    match value {
        Value::UserData(userdata) => userdata.downcast_ref::<ScriptServer>().cloned(),
        _ => None,
    }
}
