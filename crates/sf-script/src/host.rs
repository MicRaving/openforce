// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine host API: the globals the shipped scripts call and nothing in this tree provides.
//!
//! WP-06's execution census measured the barrier exactly: with only the standard library
//! installed, **2,876 / 10,518** shipped compiled chunks stop at a call or an index of a nil
//! value (`evidence/wave-s-06-lua.md` §1). The static half of that census names the suspects:
//! of **3,273** globals the chunks read, **765** are neither a standard-library global nor
//! written by any shipped chunk. That set is [`host_surface_table::HOST_SURFACE`], generated
//! from the same scan by `examples/host_surface_scan.rs`; this module is the layer a script's
//! call reaches when the name is one of them.
//!
//! **Two surfaces, deliberately kept apart.** The tolua register (`crate::surface`, 757
//! declarations, `ScriptServer`) is the engine's *typed* API: class methods reached through a
//! handle and free functions installed as globals. The host surface is the *untyped* rest: the
//! globals a shipped chunk reads that no script defines. They overlap by only ten spellings -
//! [`host_surface_table::HOST_REGISTER_NAMES`] free functions (with a decoded arity, so the host
//! call is checked against it) plus [`host_surface_table::HOST_REGISTER_CLASSES`] class tables -
//! and when the register is installed first those names keep the register's loud "not bound yet"
//! stub: the host layer never overwrites a name that is already there. A chunk that stops at a
//! *register* declaration is a different fact from a chunk that stops at a host global, and the
//! census reports them as different categories.
//!
//! **The second layer: members.** A global scan stops one level above the engine's real API: a
//! `CGds*` entry is a *class table*, and what the corpus does with it is
//! `CGdsFigureAlive:new(...)`. [`MEMBER_SURFACE`] is that second surface - the fields and
//! methods the corpus reads on the 126 table-shaped globals, derived by
//! [`crate::member_scan`] with the same discipline as the globals: a spelling is present only
//! because a source line or a shipped chunk names it, and its shape is a measured use. [`install`]
//! fills every table it creates with exactly those members (and nothing else: an unmeasured
//! member is nil, and a named refusal at the trait), while a table the register or a script owns
//! is left alone. [`install_globals`] installs the globals only, so a measurement can attribute a
//! difference to the member layer.
//!
//! **The third layer: the value `new` returns.** A class table's `new` is a member, but the
//! *object* it produces is the next surface: the corpus calls methods on it, and a method stub
//! that returns no values made every instance nil. [`INSTANCE_SURFACE`] is what a bounded
//! value-flow over the compiled chunks measures on a `new` result held in a local or indexed
//! directly ([`crate::instance_scan`]); [`INTERPROC_SURFACE`] adds what the same flow finds when
//! the object crosses a `return`, an argument, or a global ([`crate::interproc_scan`]); and
//! [`TABLE_SURFACE`] adds what it finds when the object is stored at a **literal key of a table**
//! and read back at that key. [`install`] gives every class table's `new` the object protocol - a
//! fresh table with exactly those members from all three layers - [`install_local_instances`]
//! keeps the wave V layer alone, [`install_interproc_instances`] keeps local + interprocedural
//! (wave W), and [`install_members`] keeps the wave U behaviour (a method that yields nothing), so
//! a census can attribute a difference to one layer.
//!
//! **The table layer measured zero on this corpus, and says why.** Instances reach literal keys
//! **180,574** times, but **180,510** of them are list-constructor positions (`{X:new(), ...}`)
//! whose tables are passed on as whole values (**503,083** table arguments) or iterated; **0**
//! are field assignments (`t.k = X:new()`). Only **1,069** literal-key reads come back, and none
//! lands on an instance store. The layer is therefore empty here, not wrong: a runtime-keyed
//! table, an iterated table, a table passed across a call and a table returned by a function stay
//! out of reach, and `evidence/wave-x-07-tables.md` states each. An empty table is still wired:
//! the same loop installs it, and a corpus that puts an instance at a literal key would populate
//! it without a code change.
//!
//! **What a stub is.** [`StubHost`] is the deterministic placeholder: it answers every name in
//! the surface with a documented value and no behaviour. It exists so the census can measure
//! *where* the surface is, and so a missing binding is loud in one place. **A stub is not a
//! binding**: a chunk that runs against stubs is not engine behaviour, and a stub that returns a
//! plausible value moves a chunk from "blocked" to "executes and does nothing real".
//!
//! | shape | what the stub installs | why |
//! |---|---|---|
//! | [`HostShape::Function`] | a function that takes any number of arguments and returns **no values** | the corpus calls it; a call must not fail for the wrong reason. No value is invented, so a caller that uses the result still stops at the missing binding instead of acting on a made-up one |
//! | [`HostShape::Table`] | a table with **only its measured members** | the corpus indexes it (`CGdsFigureAlive:new(...)`); the measured members get past the nil and nothing else |
//! | [`HostShape::Scalar`] | the number **0** | the corpus only ever reads it as a value (a sound id, a colour constant, a UI caption); Lua 4.0 has no static types and no per-name type evidence exists, so one documented default is used for all of them |
//! | [`MemberShape::Method`] / [`MemberShape::Function`] | a callable that returns **no values** | same rule as a host function: the name exists so the call does not fail for the wrong reason, and no value is invented |
//! | [`MemberShape::Table`] | a table with only that member's measured members | an index base must be a table; its own fields are measured, never invented |
//! | [`MemberShape::Scalar`] | the number **0** | as for a scalar global |
//! | `new` of a class table | a **fresh table** carrying exactly that class's measured instance members ([`crate::instance_surface_table`]) | the corpus indexes and calls the value `new` returns; a method stub that yields nothing makes every instance nil and moves the stop to the next line (`evidence/wave-v-07-instances.md`) |
//! | an instance method | a callable that returns **no values** | as for a member method |
//!
//! The member layer's measured effect is small and its consequence is exact: in one shared state
//! the residual's *names* disappear - 1,873 member calls over 45 members reach the stub - but a
//! method still returns no values, so the class tables' instances are nil and the stops move from
//! "call a nil" to "index a nil" (`evidence/wave-u-07-members.md`). The instance layer answers
//! that: **413** constructor calls are measured, **14** instance members over **13** classes are
//! reached through a locally held or directly chained `new` result and installed, and every
//! `new` of the **111** class tables returns a table rather than nil. What the flow cannot see -
//! an instance returned, passed as an argument, or stored in a table **without a literal key** -
//! is counted in that evidence file rather than guessed.
//!
//! Nothing here reads the clock, the environment, a random generator or a file: two runs produce
//! the same values, and `tests/host.rs`, `tests/member.rs` and `tests/instance.rs` assert it.
//!
//! **Arity.** A [`HostShape::Function`] name that the tolua register also carries is wrapped with
//! the **declared arity decoded from the golden binary** (`crate::declared_table`) and a call
//! with too few arguments is refused *before* the host sees it. A name the register does not
//! carry has no decoded count, and the host says so by not checking: [`Arity::Unknown`] accepts
//! every count (`crate::arity`). No count is invented for it.
//!
//! **An unknown name is a named refusal.** [`StubHost::call`] and [`StubHost::data`] answer for
//! the surface only; any other name - including a near miss such as `PlaySond` - raises
//! `host name not in the surface: ...` rather than returning nil, so a wiring mistake cannot be
//! mistaken for a script's nil. Members and instance members follow the same rule at the trait.
//!
//! ```
//! use sf_lua::State;
//!
//! let mut st = State::new();
//! sf_lua::install(&mut st);
//! sf_script::host::install_stub(&mut st).unwrap();
//!
//! // `PlaySound` is a host function: the call runs and yields nothing.
//! sf_lua::run(&mut st, "doc", b"PlaySound('SoundColosseumCheers')").unwrap();
//! // `ColorDarkOrange` is a scalar: the documented default is the number 0.
//! let out = sf_lua::run(&mut st, "doc", b"return ColorDarkOrange").unwrap();
//! assert_eq!(out[0].as_number(), Some(0.0));
//! // `CGdsFigureAlive` is a class table: `new` yields a fresh table, not nil, and its measured
//! // instance method is reachable through it.
//! let out = sf_lua::run(&mut st, "doc", b"return type(CGdsFigureAlive:new())").unwrap();
//! assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"table");
//! sf_lua::run(&mut st, "doc", b"CGdsFigureAlive:new():ToggleNegated()").unwrap();
//! // A member the corpus never reads is still nil - no field is invented.
//! let out = sf_lua::run(&mut st, "doc", b"return CGdsFigureAlive.NoSuchMember").unwrap();
//! assert!(out[0].is_nil());
//! // A name the surface does not carry is still nil to a script - the stub adds no name.
//! let out = sf_lua::run(&mut st, "doc", b"return NoSuchHostNameAtAll").unwrap();
//! assert!(out[0].is_nil());
//! ```

use std::rc::Rc;

use sf_lua::{LuaError, LuaFn, State, Table, Value, R};

use crate::arity::Arity;

pub use crate::host_surface_table::{
    HostEntry, HOST_FUNCTIONS, HOST_MIXED, HOST_NAMES, HOST_REGISTER_CLASSES, HOST_REGISTER_NAMES,
    HOST_SCALARS, HOST_SURFACE, HOST_TABLES, HOST_WITHOUT_SOURCE_EVIDENCE,
};
pub use crate::instance_surface_table::{
    is_class as is_instance_class, members_of as instance_members_of, InstanceCensus,
    InstanceEntry, INSTANCE_CLASSES_WITH_MEMBERS, INSTANCE_CLASS_COUNT, INSTANCE_CONSTRUCTORS,
    INSTANCE_DIRECT_CHAINS, INSTANCE_DYNAMIC_INDEXES, INSTANCE_ENTRIES, INSTANCE_FUNCTIONS,
    INSTANCE_LOCAL_BINDINGS, INSTANCE_METHODS, INSTANCE_MIXED, INSTANCE_NAMES, INSTANCE_REGISTERED,
    INSTANCE_SCALARS, INSTANCE_SURFACE, INSTANCE_TABLES, INSTANCE_WRITTEN,
};
pub use crate::interproc_surface_table::{
    members_of as interproc_members_of, INTERPROC_CLASSES_WITH_MEMBERS, INTERPROC_CORROBORATED,
    INTERPROC_CORROBORATED_BY_CLASS_MEMBER, INTERPROC_CORROBORATED_BY_REGISTER,
    INTERPROC_CORROBORATED_BY_REGISTER_SPELLING, INTERPROC_ENTRIES, INTERPROC_FUNCTIONS,
    INTERPROC_LOCAL_OVERLAP, INTERPROC_METHODS, INTERPROC_NAMES, INTERPROC_SCALARS,
    INTERPROC_SURFACE, INTERPROC_TABLES, INTERPROC_VIA_GLOBAL, INTERPROC_VIA_PARAMETER,
    INTERPROC_VIA_RETURN,
};
pub use crate::member_surface_table::{
    members_of, MemberCensus, MemberEntry, MEMBER_DEPTH, MEMBER_DYNAMIC_INDEXES, MEMBER_ENTRIES,
    MEMBER_FUNCTIONS, MEMBER_METHODS, MEMBER_MIXED, MEMBER_OWNER_PATHS, MEMBER_REGISTERED,
    MEMBER_SCALARS, MEMBER_SURFACE, MEMBER_TABLES, MEMBER_WITHOUT_SOURCE_EVIDENCE,
};
pub use crate::table_surface_table::{
    members_of as table_members_of, TABLE_AMBIGUOUS_READS, TABLE_CLASSES_WITH_MEMBERS,
    TABLE_CONSTRUCTORS, TABLE_CORROBORATED, TABLE_CORROBORATED_BY_CLASS_MEMBER,
    TABLE_CORROBORATED_BY_REGISTER, TABLE_CORROBORATED_BY_REGISTER_SPELLING, TABLE_DYNAMIC_STORES,
    TABLE_EMPTY_READS, TABLE_ENTRIES, TABLE_FIELD_STORES, TABLE_FUNCTIONS, TABLE_INTERPROC_OVERLAP,
    TABLE_LIST_STORES, TABLE_LITERAL_READS, TABLE_LITERAL_STORES, TABLE_LOCAL_OVERLAP,
    TABLE_MAP_STORES, TABLE_METHODS, TABLE_NAMED_GLOBALS, TABLE_NAMES, TABLE_SCALARS,
    TABLE_SURFACE, TABLE_TABLES, TABLE_UNSTABLE_READS, TABLE_VIA_NAMED, TABLE_VIA_RUN,
};

/// The shape the corpus's use of a host name asks for.
///
/// It is a **use** fact, not a type recovered from the engine: `calls`/`indexes`/`values` in
/// [`HostEntry`] are the position counts behind it, read from the official sources (see
/// `examples/host_surface_scan.rs`). A name used as a callee and as an index base in different
/// places gets [`HostShape::Function`] and is counted in
/// [`HOST_MIXED`] - Lua 4.0 has no `call` event for tables and tag 0's `gettable` is shared by
/// every table, so no single stub value can be both callable and indexable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostShape {
    /// The corpus calls the name (`Name(...)`).
    Function,
    /// The corpus indexes the name (`Name.field`, `Name:method(...)`).
    Table,
    /// The corpus only reads the name as a value.
    Scalar,
}

impl HostShape {
    /// The shape as a word for an error message or a report.
    pub fn describe(self) -> &'static str {
        match self {
            HostShape::Function => "function",
            HostShape::Table => "table",
            HostShape::Scalar => "value",
        }
    }
}

/// The shape a member's use of a host table asks for.
///
/// Like [`HostShape`] this is a **use** fact, read from the official sources
/// ([`crate::member_scan`]): a member reached through `:` is a method (the receiver is
/// implicit), one called through `.` or `[key]` is a function field, one used as an index base
/// needs a table, and one only read as a value needs a value. A member the corpus uses both as
/// a callee and as an index base gets the callable shape and is counted as `mixed`, exactly as
/// the global policy does it - Lua 4.0 has no `call` event for tables, so one stub value cannot
/// be both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberShape {
    /// Reached through `receiver:name(...)`; the receiver is passed implicitly.
    Method,
    /// Called through `receiver.name(...)` or `receiver[name](...)`.
    Function,
    /// Used as an index base (`receiver.name.field`): it needs a table.
    Table,
    /// Only read as a value.
    Scalar,
}

impl MemberShape {
    /// The shape as a word for an error message or a report.
    pub fn describe(self) -> &'static str {
        match self {
            MemberShape::Method => "method",
            MemberShape::Function => "function",
            MemberShape::Table => "table",
            MemberShape::Scalar => "value",
        }
    }

    /// Whether the shape needs a callable value.
    pub fn is_callable(self) -> bool {
        matches!(self, MemberShape::Method | MemberShape::Function)
    }
}

/// The entry for a spelling, if the surface carries it.
pub fn find(name: &str) -> Option<&'static HostEntry> {
    HOST_SURFACE
        .iter()
        .find(|entry| entry.name.as_bytes() == name.as_bytes())
}

/// Whether the surface carries a spelling.
pub fn is_host_name(name: &str) -> bool {
    find(name).is_some()
}

/// The arity a host call is checked against: the register's decoded count when the register
/// carries the same spelling, and [`Arity::unrecovered`] otherwise.
///
/// The count comes from the same `declared_table` the register uses - there is one decoded
/// table, not a second copy - so a host name that is also a register free function is checked
/// with exactly the engine's count (750 / 757 entries have one).
pub fn arity_of(name: &str) -> Arity {
    let position = crate::surface::SURFACE
        .iter()
        .position(|entry| entry.class.is_none() && entry.name.as_bytes() == name.as_bytes());
    match position {
        Some(index) => crate::declared_table::DECLARED_ARITY
            .get(index)
            .copied()
            .unwrap_or_else(Arity::unrecovered),
        None => Arity::unrecovered(),
    }
}

/// The refusal for a name the surface does not carry. Named, never nil: a wiring mistake must
/// not look like a script's missing global.
pub fn not_a_host_name(name: &str) -> LuaError {
    LuaError::runtime(format!(
        "host name not in the surface: `{name}' is not one of the {} globals the shipped chunks \
         read and no shipped chunk defines",
        HOST_NAMES
    ))
}

/// The refusal for calling a host name the corpus only reads as data.
fn not_a_function(name: &str, shape: HostShape) -> LuaError {
    LuaError::runtime(format!(
        "host name `{name}' is a {} in the corpus's use, not a function",
        shape.describe()
    ))
}

/// The member surface's entry for one owner and member, if the corpus shows the use.
pub fn find_member(owner: &str, member: &str) -> Option<&'static MemberEntry> {
    crate::member_surface_table::find_member(owner, member)
}

/// Whether the member surface carries a spelling under an owner path.
pub fn is_host_member(owner: &str, member: &str) -> bool {
    find_member(owner, member).is_some()
}

/// The entry for one instance member, from **any** layer: the local flow first, then the
/// interprocedural one, then the constant-keyed table one.
///
/// The three tables are kept apart so a census can attribute a difference to one layer alone; at
/// runtime an instance carries all of them, and a name in any is a measured name. A name in none
/// is still nil and a named refusal at the trait.
pub fn find_instance_member(class: &str, member: &str) -> Option<&'static InstanceEntry> {
    crate::instance_surface_table::find_member(class, member)
        .or_else(|| crate::interproc_surface_table::find_member(class, member))
        .or_else(|| crate::table_surface_table::find_member(class, member))
}

/// The arity a member call is checked against.
///
/// A member has a decoded count only when the tolua register carries the same class and member
/// spelling (`surface::find_method`); that count is the register's, not a second copy, and by
/// `crate::arity`'s convention it excludes the receiver. Every other member's count is unknown
/// and nothing is refused for it. The member surface has **zero** such members today
/// (`MEMBER_REGISTERED`), so in practice the check is dormant - the mechanism is here and the
/// test drives it with a seeded entry rather than pretending a count exists.
pub fn member_arity(owner: &str, member: &str) -> Arity {
    match crate::surface::SURFACE
        .iter()
        .position(|entry| entry.class == Some(owner) && entry.name.as_bytes() == member.as_bytes())
    {
        Some(index) => crate::declared_table::DECLARED_ARITY
            .get(index)
            .copied()
            .unwrap_or_else(Arity::unrecovered),
        None => Arity::unrecovered(),
    }
}

/// The arity an instance-member call is checked against.
///
/// Exactly as for a member: a decoded count exists only when the tolua register carries the same
/// class and member spelling, and by `crate::arity`'s convention it excludes the receiver. The
/// instance surface has **zero** such members today (`INSTANCE_REGISTERED`), so the check is
/// dormant in practice and a test drives it with a host-declared count instead.
pub fn instance_arity(class: &str, member: &str) -> Arity {
    match crate::surface::SURFACE
        .iter()
        .position(|entry| entry.class == Some(class) && entry.name.as_bytes() == member.as_bytes())
    {
        Some(index) => crate::declared_table::DECLARED_ARITY
            .get(index)
            .copied()
            .unwrap_or_else(Arity::unrecovered),
        None => Arity::unrecovered(),
    }
}

/// The refusal for a member the member surface does not carry. Named, never nil.
pub fn not_a_host_member(owner: &str, member: &str) -> LuaError {
    LuaError::runtime(format!(
        "host member not in the surface: `{member}' is not a member of `{owner}' that any shipped \
         chunk or official source reads"
    ))
}

/// The refusal for a class the instance surface does not carry.
pub fn not_an_instance_class(class: &str) -> LuaError {
    LuaError::runtime(format!(
        "host class not in the surface: `{class}' is not one of the {} host tables whose `new' \
         member the shipped chunks call",
        INSTANCE_CLASS_COUNT
    ))
}

/// The refusal for a member the instance surface does not carry. Named, never nil.
pub fn not_an_instance_member(class: &str, member: &str) -> LuaError {
    LuaError::runtime(format!(
        "host instance member not in the surface: `{member}' is not a member of `{class}' \
         instances that any shipped chunk reaches through a `new' result it holds, or that one \
         hands back through a `return', an argument or a global"
    ))
}

/// The refusal for calling an instance member the flow only reads as a value.
fn not_an_instance_call(class: &str, member: &str, shape: MemberShape) -> LuaError {
    LuaError::runtime(format!(
        "host instance member `{class}.{member}' is a {} in the corpus's use, not a method",
        shape.describe()
    ))
}

/// The refusal a host that has not wired an instance member raises: distinct from "no such
/// member", so a placeholder can never be mistaken for a binding.
fn not_bound_instance_member(class: &str, member: &str) -> LuaError {
    LuaError::runtime(format!(
        "host instance member not bound yet: `{class}.{member}'"
    ))
}

/// The refusal for calling a member the corpus only reads as a value.
fn not_a_member_call(owner: &str, member: &str, shape: MemberShape) -> LuaError {
    LuaError::runtime(format!(
        "host member `{owner}.{member}' is a {} in the corpus's use, not a method",
        shape.describe()
    ))
}

/// The refusal a host that has not wired a member raises: distinct from "no such member", so a
/// placeholder can never be mistaken for a binding.
fn not_bound_member(owner: &str, member: &str) -> LuaError {
    LuaError::runtime(format!("host member not bound yet: `{owner}.{member}'"))
}

/// What a script's host name reaches: a call, and the host's data for a name it provides as a
/// value.
///
/// The installer ([`install`]) wraps every [`HostShape::Function`] name in an arity-checked
/// [`HostCall`] that delegates here, so a call always arrives at [`HostApi::call`] with its
/// argument count already checked against the decoded table. Every other shape is asked for
/// through [`HostApi::data`] exactly once, when the state is installed.
///
/// A real host (one wired to the simulation's command boundary) implements this trait; see
/// `evidence/wave-t-07-hosts.md` for the mapping and for what is *not* established.
pub trait HostApi {
    /// Answer a call to a host function.
    ///
    /// `name` is always a spelling in the surface; `args` have passed the arity check.
    fn call(&self, name: &str, args: &[Value]) -> R<Vec<Value>>;

    /// The value a name of a non-call shape has in this host.
    ///
    /// `Ok(None)` means "this host provides nothing for it", and the installer leaves the name
    /// nil. `Err` is for a name outside the surface - a host is not allowed to add one.
    fn data(&self, name: &str) -> R<Option<Value>>;

    /// Answer a call to a member of a host table.
    ///
    /// `args` are the values the call handed over, unchanged: for a [`MemberShape::Method`] the
    /// first is the receiver (Lua 4.0 passes it implicitly), for a [`MemberShape::Function`]
    /// there is no receiver. `form` repeats the entry's shape so an implementation does not
    /// have to look it up.
    ///
    /// The default is a **named refusal**, not a nil and not an empty result: a host that has
    /// not wired a member must be loud, and the message separates "no such member"
    /// ([`not_a_host_member`]) from "this host provides nothing for it"
    /// (`host member not bound yet`). [`StubHost`] overrides it with the documented placeholder;
    /// a host that wants the pre-member behaviour calls [`install_globals`] instead.
    fn member(
        &self,
        owner: &str,
        member: &str,
        args: &[Value],
        form: MemberShape,
    ) -> R<Vec<Value>> {
        let entry = find_member(owner, member).ok_or_else(|| not_a_host_member(owner, member))?;
        if !entry.shape.is_callable() {
            return Err(not_a_member_call(owner, member, entry.shape));
        }
        let _ = (args, form);
        Err(not_bound_member(owner, member))
    }

    /// The value a non-callable member has in this host.
    ///
    /// The default answers `Ok(None)` for a member the surface carries, which leaves the member
    /// nil: a field a host has not wired is absent, exactly as it was before this layer existed.
    /// `Err` is only for a member outside the surface - a host is not allowed to add one. A host
    /// that wants a field to be loud instead of absent overrides this.
    fn member_data(&self, owner: &str, member: &str) -> R<Option<Value>> {
        find_member(owner, member).ok_or_else(|| not_a_host_member(owner, member))?;
        Ok(None)
    }

    /// The arity a member call is checked against.
    ///
    /// The default is [`member_arity`]: the register's decoded count when the register carries
    /// the class and member spelling, and unknown otherwise - no count is invented. A host that
    /// implements a member itself may return its own count (`Arity::Host`), which is a fact
    /// about its binding, not a claim about the engine.
    fn member_arity(&self, owner: &str, member: &str) -> Arity {
        crate::host::member_arity(owner, member)
    }

    /// The value `class.new(...)` returns in this host.
    ///
    /// `Ok(None)` (the default) means "this host builds no object of its own", and the installer
    /// returns its deterministic placeholder: a fresh table carrying exactly the measured
    /// instance members of `class` ([`crate::instance_surface_table`]). A host that binds the
    /// object protocol returns its own value and the placeholder is not built. `Err` is only for
    /// a class the surface does not carry - a host is not allowed to invent one.
    fn instance(&self, class: &str, args: &[Value]) -> R<Option<Value>> {
        if !crate::instance_surface_table::is_class(class) {
            return Err(not_an_instance_class(class));
        }
        let _ = args;
        Ok(None)
    }

    /// Answer a call to a member of a class's instances.
    ///
    /// `args` are the values the call handed over, unchanged; for a method the first is the
    /// receiver, exactly as for [`HostApi::member`]. The default is a **named refusal**: a host
    /// that has not wired the object protocol is loud rather than silently returning nothing.
    fn instance_member(
        &self,
        class: &str,
        member: &str,
        args: &[Value],
        form: MemberShape,
    ) -> R<Vec<Value>> {
        let entry = find_instance_member(class, member)
            .ok_or_else(|| not_an_instance_member(class, member))?;
        if !entry.shape.is_callable() {
            return Err(not_an_instance_call(class, member, entry.shape));
        }
        let _ = (args, form);
        Err(not_bound_instance_member(class, member))
    }

    /// The value a non-callable instance member has in this host.
    ///
    /// The default leaves a field a host has not wired **absent** (nil), exactly as the member
    /// layer does. `Err` is only for a member outside the surface.
    fn instance_data(&self, class: &str, member: &str) -> R<Option<Value>> {
        find_instance_member(class, member).ok_or_else(|| not_an_instance_member(class, member))?;
        Ok(None)
    }

    /// The arity an instance-member call is checked against.
    ///
    /// The default is [`instance_arity`]: the register's decoded count when it carries the class
    /// and member spelling, unknown otherwise.
    fn instance_arity(&self, class: &str, member: &str) -> Arity {
        crate::host::instance_arity(class, member)
    }
}

/// The deterministic placeholder host: documented defaults, no behaviour, no clock, no random.
///
/// It is a measurement instrument and a scaffolding layer, never a game: see the module docs
/// for what each shape returns and why.
#[derive(Clone, Copy, Debug, Default)]
pub struct StubHost;

impl StubHost {
    /// A stub host.
    pub fn new() -> StubHost {
        StubHost
    }
}

impl HostApi for StubHost {
    fn call(&self, name: &str, _args: &[Value]) -> R<Vec<Value>> {
        let entry = find(name).ok_or_else(|| not_a_host_name(name))?;
        match entry.shape {
            HostShape::Function => Ok(Vec::new()),
            shape => Err(not_a_function(name, shape)),
        }
    }

    fn data(&self, name: &str) -> R<Option<Value>> {
        let entry = find(name).ok_or_else(|| not_a_host_name(name))?;
        match entry.shape {
            HostShape::Function => Ok(None),
            HostShape::Table => Ok(Some(Value::Table(Table::shared()))),
            HostShape::Scalar => Ok(Some(Value::num(0.0))),
        }
    }

    fn member(
        &self,
        owner: &str,
        member: &str,
        _args: &[Value],
        _form: MemberShape,
    ) -> R<Vec<Value>> {
        let entry = find_member(owner, member).ok_or_else(|| not_a_host_member(owner, member))?;
        match entry.shape {
            MemberShape::Method | MemberShape::Function => Ok(Vec::new()),
            shape => Err(not_a_member_call(owner, member, shape)),
        }
    }

    fn member_data(&self, owner: &str, member: &str) -> R<Option<Value>> {
        let entry = find_member(owner, member).ok_or_else(|| not_a_host_member(owner, member))?;
        match entry.shape {
            MemberShape::Method | MemberShape::Function => Ok(None),
            MemberShape::Table => Ok(Some(Value::Table(Table::shared()))),
            MemberShape::Scalar => Ok(Some(Value::num(0.0))),
        }
    }

    fn instance_member(
        &self,
        class: &str,
        member: &str,
        _args: &[Value],
        _form: MemberShape,
    ) -> R<Vec<Value>> {
        let entry = find_instance_member(class, member)
            .ok_or_else(|| not_an_instance_member(class, member))?;
        match entry.shape {
            MemberShape::Method | MemberShape::Function => Ok(Vec::new()),
            shape => Err(not_an_instance_call(class, member, shape)),
        }
    }

    fn instance_data(&self, class: &str, member: &str) -> R<Option<Value>> {
        let entry = find_instance_member(class, member)
            .ok_or_else(|| not_an_instance_member(class, member))?;
        match entry.shape {
            MemberShape::Method | MemberShape::Function => Ok(None),
            MemberShape::Table => Ok(Some(Value::Table(Table::shared()))),
            MemberShape::Scalar => Ok(Some(Value::num(0.0))),
        }
    }
}

/// One installed host function: the name, its arity, and the host behind it.
struct HostCall {
    host: Rc<dyn HostApi>,
    entry: &'static HostEntry,
    arity: Arity,
}

impl LuaFn for HostCall {
    fn call(&self, _st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        if !self.arity.accepts(args.len()) {
            return Err(LuaError::runtime(format!(
                "bad argument count to `{}' (expected {}, got {})",
                self.entry.name,
                self.arity.describe(),
                args.len()
            )));
        }
        self.host.call(self.entry.name, args)
    }

    fn describe(&self) -> String {
        format!("host function `{}'", self.entry.name)
    }
}

/// Which instance tables an installation gives the class tables' `new` member.
///
/// The layers are kept apart so a census can attribute a difference to one of them: [`Local`] is
/// the wave V surface exactly (a constructor result held in the same straight-line run),
/// [`Interproc`] adds the members a `return`, an argument, or a global carried to the use, and
/// [`All`] adds the constant-keyed table layer.
///
/// [`Local`]: InstanceLayer::Local
/// [`Interproc`]: InstanceLayer::Interproc
/// [`All`]: InstanceLayer::All
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstanceLayer {
    /// `new` keeps the wave U stub (a method that returns nothing).
    None,
    /// The local flow's 14 members, verbatim.
    Local,
    /// The local layer plus the interprocedural one (wave W).
    Interproc,
    /// The local layer, the interprocedural one, and the constant-keyed table one.
    All,
}

impl InstanceLayer {
    fn is_enabled(self) -> bool {
        self != InstanceLayer::None
    }

    fn includes_interprocedural(self) -> bool {
        matches!(self, InstanceLayer::Interproc | InstanceLayer::All)
    }

    fn includes_tables(self) -> bool {
        self == InstanceLayer::All
    }
}

/// One installed member: the owner path, the member, its arity, and the host behind it.
struct MemberCall {
    host: Rc<dyn HostApi>,
    entry: &'static MemberEntry,
    arity: Arity,
    /// Which instance tables this installation gives the class tables' `new` member. When it is
    /// [`InstanceLayer::None`] this wrapper is the wave U stub exactly (a method that returns
    /// nothing).
    layer: InstanceLayer,
}

impl MemberCall {
    /// The number of explicit arguments, under the reading the shape makes plausible.
    ///
    /// A `:` call hands the receiver over as the first argument; a dotted call may hand it over
    /// explicitly too (the corpus writes both forms for the same member). The shape is a
    /// corpus-wide fact, so the check accepts a count that is right under either reading and
    /// refuses only one that is wrong under both: `min(count, count - 1)` explicit arguments.
    fn explicit(&self, args_len: usize) -> usize {
        match self.entry.shape {
            MemberShape::Method => args_len.saturating_sub(1),
            MemberShape::Function | MemberShape::Table | MemberShape::Scalar => args_len,
        }
    }

    fn accepts(&self, args_len: usize) -> bool {
        if self.arity.accepts(args_len) {
            return true;
        }
        self.entry.shape == MemberShape::Method && self.arity.accepts(args_len.saturating_sub(1))
    }
}

impl LuaFn for MemberCall {
    fn call(&self, _st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        if !self.accepts(args.len()) {
            return Err(LuaError::runtime(format!(
                "bad argument count to `{}.{}' (expected {}, got {})",
                self.entry.owner,
                self.entry.name,
                self.arity.describe(),
                self.explicit(args.len())
            )));
        }
        if self.layer.is_enabled()
            && self.entry.name == "new"
            && crate::instance_surface_table::is_class(self.entry.owner)
        {
            return self.instantiate(args);
        }
        self.host
            .member(self.entry.owner, self.entry.name, args, self.entry.shape)
    }

    fn describe(&self) -> String {
        format!("host member `{}.{}'", self.entry.owner, self.entry.name)
    }
}

impl MemberCall {
    /// The object `class.new(...)` returns: the host's own value when it binds the protocol, and
    /// otherwise the deterministic placeholder.
    fn instantiate(&self, args: &[Value]) -> R<Vec<Value>> {
        if let Some(value) = self.host.instance(self.entry.owner, args)? {
            return Ok(vec![value]);
        }
        build_instance(&self.host, self.entry.owner, self.layer).map(|value| vec![value])
    }
}

/// One method of a constructed instance: what an instance table's callable members reach.
struct InstanceCall {
    host: Rc<dyn HostApi>,
    entry: &'static InstanceEntry,
    arity: Arity,
}

impl InstanceCall {
    /// The number of explicit arguments: an instance member is reached through `:` in the
    /// measured flow, so the receiver is counted apart exactly as for a member.
    fn explicit(&self, args_len: usize) -> usize {
        match self.entry.shape {
            MemberShape::Method => args_len.saturating_sub(1),
            MemberShape::Function | MemberShape::Table | MemberShape::Scalar => args_len,
        }
    }

    fn accepts(&self, args_len: usize) -> bool {
        if self.arity.accepts(args_len) {
            return true;
        }
        self.entry.shape == MemberShape::Method && self.arity.accepts(args_len.saturating_sub(1))
    }
}

impl LuaFn for InstanceCall {
    fn call(&self, _st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        if !self.accepts(args.len()) {
            return Err(LuaError::runtime(format!(
                "bad argument count to `{}.{}' (expected {}, got {})",
                self.entry.class,
                self.entry.name,
                self.arity.describe(),
                self.explicit(args.len())
            )));
        }
        self.host
            .instance_member(self.entry.class, self.entry.name, args, self.entry.shape)
    }

    fn describe(&self) -> String {
        format!(
            "host instance member `{}.{}'",
            self.entry.class, self.entry.name
        )
    }
}

/// Build the deterministic placeholder for one instance: a fresh table carrying exactly the
/// measured members of `class` and nothing else.
///
/// A fresh table per call, so two `new` calls are two distinct objects (as `new` means) with
/// equal contents; nothing is shared and nothing is read from the clock. A member the host
/// answers with `None` stays absent, exactly as an unmeasured member does. The local table is
/// walked first, then (for [`InstanceLayer::All`]) the interprocedural one; a name both carry is
/// installed once, from the local entry.
fn build_instance(host: &Rc<dyn HostApi>, class: &str, layer: InstanceLayer) -> R<Value> {
    let table = Table::shared();
    let local = crate::instance_surface_table::members_of(class);
    for entry in local {
        add_instance_member(&table, host, class, entry)?;
    }
    if layer.includes_interprocedural() {
        for entry in crate::interproc_surface_table::members_of(class) {
            if seen_in(local, entry.name) {
                continue;
            }
            add_instance_member(&table, host, class, entry)?;
        }
    }
    if layer.includes_tables() {
        for entry in crate::table_surface_table::members_of(class) {
            if seen_in(local, entry.name)
                || seen_in(
                    crate::interproc_surface_table::members_of(class),
                    entry.name,
                )
            {
                continue;
            }
            add_instance_member(&table, host, class, entry)?;
        }
    }
    Ok(Value::Table(table))
}

/// Whether a layer already carries a spelling, so a later layer does not install it twice.
fn seen_in(entries: &[InstanceEntry], name: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.name.as_bytes() == name.as_bytes())
}

/// Install one measured instance member on a freshly built object.
fn add_instance_member(
    table: &Rc<std::cell::RefCell<Table>>,
    host: &Rc<dyn HostApi>,
    class: &str,
    entry: &'static InstanceEntry,
) -> R<()> {
    let key = Value::str(entry.name);
    match entry.shape {
        MemberShape::Method | MemberShape::Function => {
            let call = InstanceCall {
                host: Rc::clone(host),
                entry,
                arity: host.instance_arity(class, entry.name),
            };
            table
                .borrow_mut()
                .raw_set(key, Value::Function(Rc::new(call)))?;
        }
        MemberShape::Table | MemberShape::Scalar => {
            if let Some(value) = host.instance_data(class, entry.name)? {
                table.borrow_mut().raw_set(key, value)?;
            }
        }
    }
    Ok(())
}

/// What an installation put into the state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostInstallReport {
    /// Surface entries looked at (the table's length).
    pub entries: usize,
    /// Names installed as arity-checked functions.
    pub functions: usize,
    /// Names installed as empty tables.
    pub tables: usize,
    /// Names installed as the number 0.
    pub scalars: usize,
    /// Names left alone because the state already had a value: the standard library, the
    /// register, or an earlier installation.
    pub skipped_existing: usize,
    /// Of `skipped_existing`, names the tolua register also carries (they kept the register's
    /// own loud "not bound yet" stub): free declarations and class tables together.
    pub skipped_register: usize,
    /// Names the host answered with `None`, left nil.
    pub not_provided: usize,
    /// Members installed on the tables this installation created.
    pub members: usize,
    /// Of `members`, the ones installed as arity-checked callables.
    pub member_functions: usize,
    /// Of `members`, the ones installed as tables (possibly empty).
    pub member_tables: usize,
    /// Of `members`, the ones installed as the number 0.
    pub member_scalars: usize,
    /// Members the host answered with `None`, left nil.
    pub member_not_provided: usize,
    /// Members already present in a table the host provided: left alone, like a global that a
    /// script or the register defined. The host's value is the authority.
    pub member_skipped_existing: usize,
    /// `new` members installed with the object protocol: the classes whose constructor now
    /// returns the deterministic instance placeholder (`INSTANCE_ENTRIES` members of
    /// `INSTANCE_CLASS_COUNT` classes are reachable through it).
    pub instance_factories: usize,
}

impl HostInstallReport {
    /// Whether every entry either got a home or was deliberately left alone.
    pub fn accounted_for(&self) -> bool {
        self.functions
            .saturating_add(self.tables)
            .saturating_add(self.scalars)
            .saturating_add(self.skipped_existing)
            .saturating_add(self.not_provided)
            == self.entries
    }
}

/// Install the host surface from `host` into `st`: globals, members, and the instance protocol.
///
/// Install the standard library and (if this is a game state) the register first: the host
/// surface is the *rest*, so it must never take a name away from either. Order is not
/// load-bearing for correctness - a name that is already present is skipped either way - but it
/// decides which layer's stub a script sees.
///
/// Every table this installation creates is then filled with the members the corpus reads on it
/// ([`MEMBER_SURFACE`]) - and only those - and every class whose `new` member is installed returns
/// the measured instance placeholder when called ([`INSTANCE_SURFACE`] and
/// [`INTERPROC_SURFACE`]): a fresh table carrying exactly the instance members **both** flows
/// measured. [`install_local_instances`] keeps the wave V surface alone, [`install_members`] the
/// wave U layer without any object protocol, and [`install_globals`] without the members, so a
/// census can attribute a difference to one layer rather than to the pile.
pub fn install(st: &mut State, host: Rc<dyn HostApi>) -> R<HostInstallReport> {
    install_with(st, host, true, InstanceLayer::All)
}

/// [`install`] with only the **local** instance flow's members: the wave V layer, verbatim.
///
/// The difference between this and [`install`] is the interprocedural layer alone - 3 members
/// over 3 classes - which is what a census installs to attribute a movement to it.
pub fn install_local_instances(st: &mut State, host: Rc<dyn HostApi>) -> R<HostInstallReport> {
    install_with(st, host, true, InstanceLayer::Local)
}

/// [`install`] with the **local and interprocedural** instance flows: the wave W layer, verbatim.
///
/// The difference between this and [`install`] is the constant-keyed table layer alone, which is
/// what a census installs to attribute a movement to it.
pub fn install_interproc_instances(st: &mut State, host: Rc<dyn HostApi>) -> R<HostInstallReport> {
    install_with(st, host, true, InstanceLayer::Interproc)
}

/// [`install`] without the instance protocol: globals plus the 186 measured members.
pub fn install_members(st: &mut State, host: Rc<dyn HostApi>) -> R<HostInstallReport> {
    install_with(st, host, true, InstanceLayer::None)
}

/// [`install`] without the member layer: the 765 globals only.
pub fn install_globals(st: &mut State, host: Rc<dyn HostApi>) -> R<HostInstallReport> {
    install_with(st, host, false, InstanceLayer::None)
}

fn install_with(
    st: &mut State,
    host: Rc<dyn HostApi>,
    members: bool,
    layer: InstanceLayer,
) -> R<HostInstallReport> {
    let mut report = HostInstallReport {
        entries: HOST_SURFACE.len(),
        ..HostInstallReport::default()
    };
    for entry in HOST_SURFACE.iter() {
        if !st.get_global(entry.name).is_nil() {
            report.skipped_existing = report.skipped_existing.saturating_add(1);
            if entry.register.is_some() || entry.register_class.is_some() {
                report.skipped_register = report.skipped_register.saturating_add(1);
            }
            continue;
        }
        match entry.shape {
            HostShape::Function => {
                let call = HostCall {
                    host: Rc::clone(&host),
                    entry,
                    arity: arity_of(entry.name),
                };
                st.set_global(entry.name, Value::Function(Rc::new(call)));
                report.functions = report.functions.saturating_add(1);
            }
            HostShape::Table | HostShape::Scalar => match host.data(entry.name)? {
                Some(value) => {
                    if entry.shape == HostShape::Table {
                        match &value {
                            Value::Table(table) => {
                                if members {
                                    fill_members(table, entry.name, &host, &mut report, 0, layer)?;
                                }
                            }
                            other => {
                                return Err(LuaError::runtime(format!(
                                    "host answered the table-shaped name `{}' with a {} value",
                                    entry.name,
                                    other.type_name()
                                )));
                            }
                        }
                        report.tables = report.tables.saturating_add(1);
                    } else {
                        report.scalars = report.scalars.saturating_add(1);
                    }
                    st.set_global(entry.name, value);
                }
                None => report.not_provided = report.not_provided.saturating_add(1),
            },
        }
    }
    Ok(report)
}

/// Install the measured members of `owner` into `table`, then the members of each table member.
///
/// Only measured members are installed. A member the host answers with `None` stays absent, so
/// an absent member behaves exactly like one the surface never carried: nil, and a named refusal
/// at the trait if something reaches it. The recursion follows the table's own paths, which are
/// finite and at most [`crate::member_scan::MAX_MEMBER_DEPTH`] components deep; the depth guard
/// is belt and braces.
fn fill_members(
    table: &Rc<std::cell::RefCell<Table>>,
    owner: &str,
    host: &Rc<dyn HostApi>,
    report: &mut HostInstallReport,
    depth: usize,
    layer: InstanceLayer,
) -> R<()> {
    if depth >= crate::member_scan::MAX_MEMBER_DEPTH {
        return Ok(());
    }
    for entry in crate::member_surface_table::members_of(owner) {
        let key = Value::str(entry.name);
        // The host's own value wins, exactly as a global a script or the register defined is
        // never overwritten: the installer fills what is absent and nothing else.
        if !table.borrow().raw_get(&key).is_nil() {
            report.member_skipped_existing = report.member_skipped_existing.saturating_add(1);
            continue;
        }
        match entry.shape {
            MemberShape::Method | MemberShape::Function => {
                let factory = layer.is_enabled()
                    && entry.name == "new"
                    && crate::instance_surface_table::is_class(entry.owner);
                if factory {
                    report.instance_factories = report.instance_factories.saturating_add(1);
                }
                let call = MemberCall {
                    host: Rc::clone(host),
                    entry,
                    arity: host.member_arity(entry.owner, entry.name),
                    layer,
                };
                table
                    .borrow_mut()
                    .raw_set(key, Value::Function(Rc::new(call)))?;
                report.members = report.members.saturating_add(1);
                report.member_functions = report.member_functions.saturating_add(1);
            }
            MemberShape::Table | MemberShape::Scalar => {
                match host.member_data(entry.owner, entry.name)? {
                    Some(value) => {
                        if entry.shape == MemberShape::Table {
                            if let Value::Table(child) = &value {
                                let path = format!("{owner}.{}", entry.name);
                                fill_members(
                                    child,
                                    &path,
                                    host,
                                    report,
                                    depth.saturating_add(1),
                                    layer,
                                )?;
                            }
                            report.member_tables = report.member_tables.saturating_add(1);
                        } else {
                            report.member_scalars = report.member_scalars.saturating_add(1);
                        }
                        table.borrow_mut().raw_set(key, value)?;
                        report.members = report.members.saturating_add(1);
                    }
                    None => {
                        report.member_not_provided = report.member_not_provided.saturating_add(1);
                    }
                }
            }
        }
    }
    Ok(())
}

/// [`install`] with [`StubHost`] behind it.
pub fn install_stub(st: &mut State) -> R<HostInstallReport> {
    install(st, Rc::new(StubHost::new()))
}

/// [`install_members`] with [`StubHost`] behind it: no instance protocol.
pub fn install_stub_members(st: &mut State) -> R<HostInstallReport> {
    install_members(st, Rc::new(StubHost::new()))
}

/// [`install_globals`] with [`StubHost`] behind it: no member layer.
pub fn install_stub_globals(st: &mut State) -> R<HostInstallReport> {
    install_globals(st, Rc::new(StubHost::new()))
}
