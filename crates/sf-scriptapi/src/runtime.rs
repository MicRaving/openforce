// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua side: a per-platform state with the engine's globals installed.
//!
//! Names come from `sf-script`'s surface tables. A name the tables carry and this crate has no
//! binding for is installed as a **recorded no-op** (it counts its calls and returns nothing);
//! a name the tables do not carry stays nil, so calling it is a Lua error; a method of a bound
//! class that has no binding raises `script API not bound: ...` (`docs/PLAN.md` B.5).

use std::cell::RefCell;
use std::rc::Rc;

use sf_lua::{LuaError, LuaFn, State, Table, Tag, UserData, Value, R};
use sf_script::host::{HostShape, MemberShape, HOST_SURFACE};
use sf_script::surface::{CLASS_NAMES, SURFACE};

use crate::coverage::Coverage;
use crate::engine_consts;
use crate::files::ScriptFiles;
use crate::model::{Model, Node, Val};
use crate::objects::{self, Obj, OBJ_TAG};
use crate::vars::Vars;

/// State shared by every binding of one platform's Lua state.
pub struct Shared {
    pub files: Rc<ScriptFiles>,
    pub platform: u32,
    pub model: Model,
    pub vars: Vars,
    pub cov: Coverage,
    /// `print` output and engine log lines, in order.
    pub log: Vec<String>,
    /// Script files that raised while loading: (file, message).
    pub errors: Vec<(String, String)>,
    /// The script file being run (the call site a gap line names). Empty outside a file.
    pub current_file: String,
    /// `(bucket, name, file)` gaps already logged: one log line per call site and kind, not per
    /// call and not per tick (r63, item 5).
    pub gaps_logged: std::collections::BTreeSet<(String, String, String)>,
    /// The npc id of the script being loaded (default target of its actions).
    pub current_npc: u32,
    /// The position handed to the script being loaded.
    pub current_pos: (u32, u32),
    /// The tick the host is on.
    pub tick: u64,
    /// Registrations a script made with `Events.On`, adopted by the pump (`EVENTS-01` §4.9).
    pub event_inbox: Vec<crate::events::Registered>,
    /// Handles a script unregistered with `Events.Off`.
    pub event_off: Vec<u64>,
    /// The next `Events.On` handle.
    pub event_handles: u64,
    /// The mod's own stream (`Events.Random`): never a sim stream.
    pub event_rng: u64,
    /// `Events.State`, the mod's saved plain-data table.
    pub event_state: Rc<RefCell<Table>>,
    /// `Spells.Register` registrations waiting for the pump's adoption
    /// (`crates/sf-scriptapi/src/sfsf`, SFSF-COMPAT B).
    pub sfsf_inbox: Vec<crate::sfsf::Registration>,
    /// The write buffer of the spelljob handler call in flight.
    pub sfsf_pending: crate::sfsf::Pending,
    /// `CGdFigure:AddAction` edits not yet applied to the world (SPELL-01-50): the resulting
    /// action slots by figure; the pump applies them to the world after the scripts ran.
    pub pending_figure_actions:
        std::collections::BTreeMap<u16, [sf_game::spells::actions::FigureAction; 15]>,
    /// The spell tags the registrations declared (`tags = {..}`), by line: what
    /// `SFSF.Toolbox.HasSpellTag` answers.
    pub sfsf_tags: std::collections::BTreeMap<u16, Vec<u16>>,
    /// The `SFSF.Buildings.Register` registrations, by building kind.
    pub sfsf_buildings: std::collections::BTreeMap<u16, crate::sfsf::BuildingReg>,
    /// The building tags, by kind: what `SFSF.Toolbox.HasBuildingTag` answers.
    pub sfsf_building_tags: std::collections::BTreeMap<u16, Vec<u16>>,
    /// `SFSF.Face.ModelledHead(npc, on)` requests, in call order: the presentation's modelled
    /// head for the figure with this npc id is wanted (`on`) or released (FACE-02-36). Never
    /// read by the sim.
    pub face_heads: Vec<(u32, bool)>,
    /// `Atmosphere:WeatherActivate(kind, transition, rearm)` calls in order; the pump hands them to
    /// the world ([`sf_game::world::World::activate_weather`]).
    pub weather: Vec<(u32, i32, bool)>,
    /// The console's report of failed Lua calls: one message per place, repeats counted
    /// (`crate::faults`, owner item scripts-r70).
    pub faults: crate::faults::Faults,
    /// What the host is running right now, for a console message (`scripts-r70`): set by the
    /// loader and the event bus around a call, empty outside one.
    pub context: String,
}

pub type Sh = Rc<RefCell<Shared>>;

type Body = dyn Fn(&mut State, &[Value]) -> R<Vec<Value>>;

/// A host function: a name for error messages and a closure.
struct Native {
    name: String,
    body: Box<Body>,
}

impl LuaFn for Native {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        match (self.body)(st, args) {
            Ok(values) => Ok(values),
            Err(mut e) => {
                // A binding that refused its own argument names itself: the script line alone
                // would not say which host call was given the wrong value (scripts-r70). An error
                // that already came out of a Lua function this binding called is *not* the
                // binding's own (an SFSF or iteration helper passing a callback's failure up):
                // its frames name the script function, and naming the helper would be a lie.
                if e.called.is_none() && e.frames.is_empty() {
                    e.called = Some(self.name.clone());
                }
                Err(e)
            }
        }
    }

    fn describe(&self) -> String {
        format!("function `{}'", self.name)
    }
}

pub(crate) fn native(
    name: &str,
    body: impl Fn(&mut State, &[Value]) -> R<Vec<Value>> + 'static,
) -> Value {
    Value::Function(Rc::new(Native {
        name: name.to_string(),
        body: Box::new(body),
    }))
}

/// A recorded no-op: counts its calls under `name`, returns nothing.
pub(crate) fn noop(sh: &Sh, name: &str) -> Value {
    let sh = Rc::clone(sh);
    let label = name.to_string();
    native(name, move |_, _| {
        let site = {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_noop(&label);
            shared.current_file.clone()
        };
        record_gap(&sh, "recorded no-op", &label, &site);
        Ok(Vec::new())
    })
}

/// Log one line for a call the host cannot execute, the first time a call site hits it: a script
/// gap is reported per `(kind, name, file)`, never per call and never per tick (r63, item 5). The
/// line goes to the host's log, where the app's script report and the tests read it.
pub(crate) fn record_gap(sh: &Sh, bucket: &str, name: &str, site: &str) {
    let mut shared = sh.borrow_mut();
    let key = (bucket.to_string(), name.to_string(), site.to_string());
    if !shared.gaps_logged.insert(key) {
        return;
    }
    let where_at = if site.is_empty() {
        "outside a file"
    } else {
        site
    };
    let line = format!("script gap: {name} ({bucket}) at {where_at}");
    shared.log.push(line);
}

/// A bound function: counts its calls as bound and runs `body`.
pub(crate) fn bound(
    sh: &Sh,
    name: &str,
    body: impl Fn(&Sh, &mut State, &[Value]) -> R<Vec<Value>> + 'static,
) -> Value {
    let sh = Rc::clone(sh);
    let label = name.to_string();
    native(name, move |st, args| {
        sh.borrow_mut().cov.hit_bound(&label);
        body(&sh, st, args)
    })
}

/// The text of a Lua string. The shipped scripts are Windows-1252, and so is what the engine
/// makes of them (the dialog lines a save keeps are the same text, in UTF-16).
pub(crate) fn lua_text(bytes: &[u8]) -> String {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{81}', '\u{201A}', '\u{192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{2C6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8D}', '\u{17D}',
        '\u{8F}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}',
        '\u{2014}', '\u{2DC}', '\u{2122}', '\u{161}', '\u{203A}', '\u{153}', '\u{9D}', '\u{17E}',
        '\u{178}',
    ];
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => HIGH
                .get(usize::from(b - 0x80))
                .copied()
                .unwrap_or('\u{FFFD}'),
            _ => char::from(b),
        })
        .collect()
}

pub(crate) fn text_arg(args: &[Value], i: usize) -> Option<String> {
    args.get(i).and_then(Value::to_bytes).map(|b| lua_text(&b))
}

pub(crate) fn num_arg(args: &[Value], i: usize) -> Option<f64> {
    args.get(i).and_then(Value::as_number)
}

/// A Lua value as a constructor argument.
pub(crate) fn to_val(v: &Value) -> Val {
    match v {
        Value::Nil => Val::Nil,
        Value::Number(n) => Val::Num(*n),
        // A 5.5 script's integers and booleans (the host surface itself only knows numbers).
        Value::Int(i) => Val::Num(*i as f64),
        Value::Bool(true) => Val::Num(1.0),
        Value::Bool(false) => Val::Nil,
        Value::Str(s) => Val::Str(lua_text(s)),
        Value::UserData(u) => match u.downcast_ref::<Obj>() {
            Some(Obj::Node(id)) => Val::Node(*id),
            _ => Val::Other,
        },
        _ => Val::Other,
    }
}

pub(crate) fn object(obj: Obj) -> Value {
    Value::UserData(UserData::new(OBJ_TAG as Tag, obj))
}

/// Functions of the engine's GDS state (0x007886B0) that the corpus calls and the host has no
/// binding for: the io library's file calls, the engine's file helpers and the directory API.
/// They are recorded no-ops here.
const ENGINE_FUNCTIONS: &[&str] = &[
    "read",
    "write",
    "remove",
    "readfile",
    "writefile",
    "findfile",
    "ScrReadDirectory",
    "ScrGetRegistry",
    "ScrSearchEnv",
    "dir_readdirectory",
];

/// Build the state: standard library, constants, surface names, bindings.
pub fn build_state(sh: &Sh) -> R<State> {
    let mut st = State::new();
    sf_lua::install(&mut st);
    // The engine's version string (0x007886B0); `tool_lua.lua` checks it for 4.01.
    st.set_global("_VERSION", Value::str("Lua_Ingame 4.01"));

    // Every constant the engine's packages register in this state, with its value
    // (SCRIPT-02-01). A scalar name the scripts read that no package registers stays nil, as
    // in the engine: in Lua 4 a 0 would be true and `if Debug then` would take the wrong arm.
    for (name, value, _) in engine_consts::GLOBAL {
        st.set_global(name, Value::num(*value));
    }

    // The surface: host globals first, then the register's free functions and class tables.
    for entry in HOST_SURFACE.iter() {
        if !st.get_global(entry.name).is_nil() {
            continue;
        }
        match entry.shape {
            // Only the engine's own functions are callable; a name the corpus calls that no
            // engine package or library registers (a script's typo such as
            // `SetGlobalFLagTrue`, a helper from another revision) is nil, so the call raises
            // as it does in the engine and the rest of that file's definition is skipped.
            HostShape::Function if ENGINE_FUNCTIONS.contains(&entry.name) => {
                st.set_global(entry.name, noop(sh, entry.name));
            }
            HostShape::Function => {}
            HostShape::Scalar => {}
            HostShape::Table => {
                let table = member_table(sh, entry.name, 0)?;
                st.set_global(entry.name, Value::Table(table));
            }
        }
    }
    for entry in SURFACE.iter() {
        if entry.class.is_none() && st.get_global(entry.name).is_nil() {
            st.set_global(entry.name, noop(sh, entry.name));
        }
    }
    for class in CLASS_NAMES.iter() {
        if !st.get_global(class).is_nil() {
            continue;
        }
        let table = Table::shared();
        for entry in SURFACE.iter().filter(|e| e.class == Some(*class)) {
            let label = format!("{class}.{}", entry.name);
            table
                .borrow_mut()
                .raw_set(Value::str(entry.name), noop(sh, &label))?;
        }
        st.set_global(class, Value::Table(table));
    }

    for (class, name, value) in engine_consts::CLASS {
        if let Value::Table(table) = st.get_global(class) {
            table
                .borrow_mut()
                .raw_set(Value::str(name), Value::num(*value))?;
        }
    }

    // The figure class's world-reading method: `UiDebugInfo.lua` calls
    // `Figure:IsCivilian(id)` (the tolua wrapper 0x006842B4 -> 0x00679CC0, true exactly for the
    // plain worker kind 2), so the first argument is the class table itself and the second the
    // figure id. The world is the step's (`with_current_world`), as for the SFSF read families.
    if let Value::Table(table) = st.get_global("CGdFigure") {
        table.borrow_mut().raw_set(
            Value::str("IsCivilian"),
            bound(sh, "CGdFigure.IsCivilian", |_, _, args| {
                let id = num_arg(args, 1).unwrap_or(0.0) as u16;
                let civilian = sf_game::script_events::with_current_world(|world| {
                    world
                        .figure(id)
                        .is_some_and(|f| sf_game::rts::engine_is_civilian(f.job.task))
                })
                .unwrap_or(false);
                let answer = if civilian { 1.0 } else { 0.0 };
                Ok(vec![Value::num(answer)])
            }),
        )?;
    }

    // `CGdFigure:AddAction(id, SGtFigureAction)` (tolua 0x0067C955 -> 0x006AE0B0) and
    // `CGdFigure:GetAction(id, slot)` (0x0067CECF -> 0x006B19C0, SPELL-01-50). The action table's
    // fields are `iType` and `iID` (the SGtFigureAction registration 0x006905C5); an action takes
    // the first empty slot (type 0xFFFF) of the figure's fifteen. AddAction's edit is queued on
    // the shared host and applied to the world by the pump (or `apply_pending_figure_actions`);
    // GetAction answers the queued slots when there are any, else the world's.
    if let Value::Table(table) = st.get_global("CGdFigure") {
        table.borrow_mut().raw_set(
            Value::str("AddAction"),
            bound(sh, "CGdFigure.AddAction", |host, _, args| {
                let figure = num_arg(args, 1).unwrap_or(0.0) as u16;
                let Some(Value::Table(actions)) = args.get(2) else {
                    return Ok(vec![Value::num(0.0)]);
                };
                let read = |name: &str| {
                    actions
                        .borrow()
                        .raw_get(&Value::str(name))
                        .as_number()
                        .unwrap_or(0.0) as u16
                };
                let (kind, id) = (read("iType"), read("iID"));
                let added = sf_game::script_events::with_current_world(|world| {
                    use sf_game::spells::actions::{FigureAction, EMPTY};
                    let pending = host.borrow().pending_figure_actions.get(&figure).copied();
                    let slots = match pending {
                        Some(mut slots) => match slots.iter_mut().find(|a| a.kind == EMPTY) {
                            Some(slot) => {
                                *slot = FigureAction {
                                    kind,
                                    id,
                                    self_until: 0,
                                    other_until: 0,
                                };
                                Some(slots)
                            }
                            None => None,
                        },
                        None => world.preview_add_action(figure, kind, id),
                    };
                    if let Some(slots) = slots {
                        host.borrow_mut()
                            .pending_figure_actions
                            .insert(figure, slots);
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
                Ok(vec![Value::num(if added { 1.0 } else { 0.0 })])
            }),
        )?;
        table.borrow_mut().raw_set(
            Value::str("GetAction"),
            bound(sh, "CGdFigure.GetAction", |host, _, args| {
                let figure = num_arg(args, 1).unwrap_or(0.0) as u16;
                let slot = num_arg(args, 2).unwrap_or(0.0) as u16;
                let action = sf_game::script_events::with_current_world(|world| {
                    let pending = host.borrow().pending_figure_actions.get(&figure).copied();
                    match pending {
                        Some(slots) => slots.get(usize::from(slot)).copied(),
                        None => world.figure_action(figure, slot),
                    }
                })
                .flatten()
                .unwrap_or_else(sf_game::spells::actions::FigureAction::empty);
                let out = Table::shared();
                out.borrow_mut()
                    .raw_set(Value::str("iType"), Value::num(f64::from(action.kind)))?;
                out.borrow_mut()
                    .raw_set(Value::str("iID"), Value::num(f64::from(action.id)))?;
                Ok(vec![Value::Table(out)])
            }),
        )?;
    }

    objects::install_tag_methods(sh, &mut st)?;
    install_bindings(sh, &mut st);
    crate::events::install(sh, &mut st)?;
    crate::sfsf::install(sh, &mut st)?;
    st.set_global("GdsMain", object(Obj::Main));
    st.set_global("GdsDebug", object(Obj::Debug));
    // The console's start script asks the view for its atmosphere (`consysteminit.lua:22`); that
    // script draws and does not run here, so its global is set for it.
    st.set_global("GameView", object(Obj::GameView));
    st.set_global("Atmosphere", object(Obj::Atmosphere));
    st.set_global("PlatformID", Value::num(f64::from(sh.borrow().platform)));
    // `LoadAll` sets `SkillLevel` to the game's skill byte in a single-player session (0x008D13D0,
    // SCRIPT-01-02); a campaign game carries 0 (0x00591010: "We are not in FreeGame, so
    // difficultylvl must be 0"), so `GdsBase.lua`'s skill events set `GDS_SkillEasy` and the RTS
    // spawn system's `HardMode` stays FALSE (SCRIPT-02-31).
    st.set_global("SkillLevel", Value::num(0.0));
    Ok(st)
}

/// A class table: its measured members as recorded no-ops, `new` as the node constructor.
fn member_table(sh: &Sh, owner: &str, depth: usize) -> R<Rc<RefCell<Table>>> {
    let table = Table::shared();
    if depth > 4 {
        return Ok(table);
    }
    for entry in sf_script::host::members_of(owner) {
        let key = Value::str(entry.name);
        let label = format!("{owner}.{}", entry.name);
        let value = match entry.shape {
            MemberShape::Method | MemberShape::Function => {
                if entry.name == "new" && owner.starts_with("CGds") {
                    objects::constructor(sh, owner)
                } else {
                    noop(sh, &label)
                }
            }
            MemberShape::Table => Value::Table(member_table(sh, &label, depth + 1)?),
            // A class constant has the engine's value; another scalar member is nil.
            MemberShape::Scalar => match engine_consts::CLASS
                .iter()
                .find(|(class, name, _)| *class == owner && *name == entry.name)
            {
                Some((_, _, value)) => Value::num(*value),
                None => continue,
            },
        };
        table.borrow_mut().raw_set(key, value)?;
    }
    Ok(table)
}

/// The bindings that do something.
fn install_bindings(sh: &Sh, st: &mut State) {
    let globals = st.globals();
    st.set_global(
        "globals",
        bound(sh, "globals", move |_, _, _| {
            Ok(vec![Value::Table(Rc::clone(&globals))])
        }),
    );
    st.set_global("dofile", bound(sh, "dofile", dofile));
    st.set_global(
        "openfile",
        bound(sh, "openfile", |sh, _, args| {
            let name = text_arg(args, 0).unwrap_or_default();
            let found = sh.borrow().files.exists(&name);
            Ok(vec![if found { Value::num(1.0) } else { Value::Nil }])
        }),
    );
    st.set_global(
        "closefile",
        bound(sh, "closefile", |_, _, _| Ok(Vec::new())),
    );
    st.set_global(
        "_ALERT",
        bound(sh, "_ALERT", |sh, _, args| {
            let text = text_arg(args, 0).unwrap_or_default();
            sh.borrow_mut().log.push(format!("ALERT: {text}"));
            Ok(Vec::new())
        }),
    );
}

/// Run one script file in the state. `Ok(None)` when the file does not exist.
pub fn run_file(sh: &Sh, st: &mut State, name: &str) -> R<Option<Vec<Value>>> {
    let mut bytes = sh.borrow().files.read(name);
    // Debug aid: SFSA_SOURCE_DIR points at the official sources for readable error lines.
    if let (Some(dir), Some(_)) = (std::env::var_os("SFSA_SOURCE_DIR"), bytes.as_ref()) {
        let rel = name.replace(char::from(92u8), "/");
        let path = std::path::Path::new(&dir).join(rel.trim_start_matches("./"));
        if let Some(src) = find_ci(&path).and_then(|p| std::fs::read(p).ok()) {
            bytes = Some(src);
        }
    }
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    run_source(sh, st, name, &bytes).map(Some)
}

/// [`run_file`] on bytes the caller already holds, under the name the console shows for them.
pub(crate) fn run_source(sh: &Sh, st: &mut State, name: &str, bytes: &[u8]) -> R<Vec<Value>> {
    if std::env::var_os("SFSA_TRACE").is_some() {
        eprintln!("run {name} ({} bytes)", bytes.len());
    }
    install_classes_named_in(sh, st, bytes);
    let chunk = format!("file `{name}'");
    // The call site a gap line names: the file whose chunk is running (r63, item 5).
    let previous = std::mem::replace(&mut sh.borrow_mut().current_file, name.to_string());
    // Every file gets a finite budget unless a tighter one is already in force (a handler's
    // HANDLER_STEP_BUDGET is never reset by a file it loads): a mod script cannot hang the
    // game. The budget is only set when none is, so a nested load cannot refill it.
    let budgeted = st.step_budget() == u64::MAX;
    if budgeted {
        st.set_step_budget(Some(crate::events::MOD_LOAD_STEP_BUDGET));
    }
    let out = if bytes.first() == Some(&0x1B) {
        sf_lua::run_bytecode(st, &chunk, bytes)
    } else {
        sf_lua::run(st, &chunk, bytes)
    };
    if budgeted {
        st.set_step_budget(None);
    }
    sh.borrow_mut().current_file = previous;
    match out {
        Ok(values) => Ok(values),
        Err(mut e) => {
            // The console's one message for this failure, with the file, line, traceback and
            // what was running (scripts-r70); the caller still decides what the load means. A
            // nested `dofile` already reported it, so the outer file does not count it twice.
            if !e.reported {
                sh.borrow_mut().report_fault(&mut e);
            }
            Err(e)
        }
    }
}

/// The engine's `dofile`: the chunk's values, or 1 when it returns none; nil on any failure
/// (the shipped callers test the result and log, SCRIPT-01-03).
fn dofile(sh: &Sh, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
    let name = text_arg(args, 0).unwrap_or_default();
    match run_file(sh, st, &name) {
        Ok(Some(values)) if values.is_empty() => Ok(vec![Value::num(1.0)]),
        Ok(Some(values)) => Ok(values),
        Ok(None) => Ok(vec![Value::Nil]),
        Err(e) => {
            sh.borrow_mut()
                .errors
                .push((name, format!("{}: {}", e.kind, e.message)));
            Ok(vec![Value::Nil])
        }
    }
}

impl Shared {
    /// Add a node and return its id.
    pub fn new_node(&mut self, class: &str, args: Vec<Val>) -> usize {
        let owner_npc = self.current_npc;
        self.model.add_node(Node {
            facts: crate::pump::facts_of(class),
            class: class.to_string(),
            args,
            negated: false,
            interval: None,
            owner_npc,
            cache: None,
            stamp: None,
            units: Vec::new(),
            latch: None,
            talk: None,
            saved: None,
        })
    }

    /// Say what the host is running, for a console message (`scripts-r70`): `the state machine of
    /// NPC 2494 (platform 7)`, `Events figure.death`. Answers the context it replaced, which
    /// [`Shared::leave_context`] puts back.
    pub fn enter_context(&mut self, what: impl Into<String>) -> String {
        std::mem::replace(&mut self.context, what.into())
    }

    /// Restore the context [`Shared::enter_context`] replaced.
    pub fn leave_context(&mut self, previous: String) {
        self.context = previous;
    }

    /// Report a failed Lua call to the console: one message for its place and error, repeats
    /// counted (`crate::faults`). The message also joins the host's log, which is the log the
    /// app and the tests read.
    pub fn report_fault(&mut self, e: &mut LuaError) {
        let what = if self.context.is_empty() {
            "a script call".to_string()
        } else {
            self.context.clone()
        };
        self.report_fault_in(&what, e);
    }

    /// [`Shared::report_fault`] for a caller that knows what it was running (the event bus, the
    /// SFSF hooks): the message names `what` and not the ambient context. The error is marked
    /// reported, so a nested boundary (`run_file` inside `run_file`) counts it once.
    pub fn report_fault_in(&mut self, what: &str, e: &mut LuaError) {
        if e.reported {
            return;
        }
        e.reported = true;
        if let Some(message) = self.faults.report(crate::faults::Fault::of(what, e)) {
            self.log.push(message.text);
        }
    }

    /// Write the summaries of repeated failures. `force` at the end of a load: a failure that
    /// happens once has no next tick to be summarised on.
    pub fn flush_faults(&mut self, force: bool) {
        for message in self.faults.flush(self.tick, force) {
            self.log.push(message.text);
        }
    }
}

/// An error naming a method that has no binding.
pub(crate) fn unbound_error(name: &str) -> LuaError {
    LuaError::runtime(format!("script API not bound: {name}"))
}

/// Find a path ignoring ASCII case in each component (the sources say `P63`, scripts say `p63`).
fn find_ci(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut cur = std::path::PathBuf::new();
    for comp in path.components() {
        let part = comp.as_os_str();
        let candidate = cur.join(part);
        if candidate.exists() {
            cur = candidate;
            continue;
        }
        let wanted = part.to_string_lossy().to_ascii_lowercase();
        let dir = if cur.as_os_str().is_empty() {
            std::path::PathBuf::from(".")
        } else {
            cur.clone()
        };
        let found = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().to_ascii_lowercase() == wanted)?;
        cur = found.path();
    }
    Some(cur)
}

/// Give every `CGds...` class a script file names a table with a node constructor.
///
/// The host surface lists the class tables the corpus indexes, but a class that only a later
/// chunk revision uses (`CGdsFigureIsDominated`) can be missing from it, and the engine has the
/// class regardless. The class names a chunk mentions are read from its own constants, so no
/// name is invented.
fn install_classes_named_in(sh: &Sh, st: &mut State, bytes: &[u8]) {
    let mut at = 0usize;
    while let Some(rel) = find_sub(bytes.get(at..).unwrap_or(&[]), b"CGds") {
        let start = at + rel;
        let mut end = start;
        while bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            end += 1;
        }
        at = end.max(start + 4);
        let Some(name) = bytes
            .get(start..end)
            .and_then(|b| std::str::from_utf8(b).ok())
        else {
            continue;
        };
        if name.len() > 4 && st.get_global(name).is_nil() {
            let table = Table::shared();
            let _ = table
                .borrow_mut()
                .raw_set(Value::str("new"), objects::constructor(sh, name));
            st.set_global(name, Value::Table(table));
        }
    }
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}
