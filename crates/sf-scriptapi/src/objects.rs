// SPDX-License-Identifier: GPL-3.0-or-later
//! The userdata objects scripts hold: `GdsMain`, state machines, states, transitions, and the
//! condition and action nodes the class tables' `new` makes.
//!
//! tolua gives these methods through the class; here one `gettable` event of [`OBJ_TAG`]
//! resolves `obj:Name(...)` to a closure. A method with no binding raises
//! `script API not bound: Class:Name` when called, and counts under `unbound`.

use sf_lua::{LuaError, State, Value, R};

use crate::dialog::{Talk, TalkAnswer, TalkLine};
use crate::model::{Machine, Val};
use crate::runtime::{native, num_arg, object, text_arg, to_val, unbound_error, Sh};
use crate::vars::{Scope, VarValue};

/// The tag all script objects carry.
pub const OBJ_TAG: i64 = 2;

/// What a script object stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obj {
    Main,
    Debug,
    Machine(usize),
    State(usize),
    Transition(usize),
    Node(usize),
    /// The string object `State:GetName()` returns (`:CMbStr()` gives the Lua string).
    Name(usize),
    /// `GameView`: only its way to the atmosphere.
    GameView,
    /// `Atmosphere` (`CDrwAtmosphere`): the weather (WORLD-01-03).
    Atmosphere,
}

/// The atmosphere's methods that write or show its light tables. The renderer carries the shipped
/// tables (RENDER-03-14) and follows the world's clock, so they are recorded no-ops.
const ATMOSPHERE_NOOP_METHODS: &[&str] = &[
    "ClearAll",
    "ClearAngle",
    "FogCorrection",
    "Refresh",
    "SaveAngle",
    "SetAngle",
    "SetLinearity",
    "SetNow",
    "WeatherCloudLayer",
    "WeatherNameSet",
];
/// `Atmosphere:WeatherMaxGet()` (0x00879470): the highest kind with a saved light table, which the
/// console's start script leaves at 7 (`Weather0.lua` .. `Weather7.lua`).
const WEATHER_MAX: f64 = 7.0;

/// Node methods that only shape a message the pump never reads; they count as recorded no-ops.
/// (`SetMessage` and `AddAnswer` fill a talk object and are handled in [`call`].)
const NODE_NOOP_METHODS: &[&str] = &["SetMessageId", "SetSpeaker"];

pub fn install_tag_methods(sh: &Sh, st: &mut State) -> R<()> {
    let sh = std::rc::Rc::clone(sh);
    let index = native("gettable", move |_, args| {
        let obj = match args.first() {
            Some(Value::UserData(u)) => u.downcast_ref::<Obj>().copied(),
            _ => None,
        };
        let name = text_arg(args, 1);
        let (Some(obj), Some(name)) = (obj, name) else {
            return Ok(vec![Value::Nil]);
        };
        let sh = std::rc::Rc::clone(&sh);
        let label = name.clone();
        Ok(vec![native(&name, move |_, args| {
            let rest = args.get(1..).unwrap_or(&[]);
            call(&sh, obj, &label, rest)
        })])
    });
    st.tag_methods(OBJ_TAG)
        .borrow_mut()
        .raw_set(Value::str("gettable"), index)
}

/// `Class:new(...)` for a node class.
pub fn constructor(sh: &Sh, class: &str) -> Value {
    let sh = std::rc::Rc::clone(sh);
    let class = class.to_string();
    native(&format!("{class}:new"), move |_, args| {
        // `Class:new(a, b)` hands the class table over first.
        let skip = usize::from(matches!(args.first(), Some(Value::Table(_))));
        let vals: Vec<Val> = args.iter().skip(skip).map(to_val).collect();
        let mut shared = sh.borrow_mut();
        shared.cov.hit_bound(&format!("{class}:new"));
        let id = shared.new_node(&class, vals);
        Ok(vec![object(Obj::Node(id))])
    })
}

fn obj_of(v: Option<&Value>) -> Option<Obj> {
    match v {
        Some(Value::UserData(u)) => u.downcast_ref::<Obj>().copied(),
        _ => None,
    }
}

fn call(sh: &Sh, obj: Obj, name: &str, args: &[Value]) -> R<Vec<Value>> {
    let label = |class: &str| format!("{class}:{name}");
    match (obj, name) {
        (Obj::Main, "GetStateMachine") => {
            let name = text_arg(args, 0).unwrap_or_default();
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("GdsMain"));
            let found = shared.model.machines.iter().position(|m| m.name == name);
            match found {
                Some(i) => Ok(vec![object(Obj::Machine(i))]),
                None => Ok(Vec::new()),
            }
        }
        (Obj::Main, "SetVariableInt") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("GdsMain"));
            if let Some(name) = text_arg(args, 0) {
                let scope = if num_arg(args, 1).unwrap_or(0.0) == 1.0 {
                    Scope::Player
                } else {
                    Scope::Global
                };
                let value = num_arg(args, 2).unwrap_or(0.0) as i64;
                shared.vars.set(scope, &name, VarValue::Int(value));
            }
            Ok(Vec::new())
        }
        (Obj::Main, "SetVariableString") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("GdsMain"));
            if let Some(name) = text_arg(args, 0) {
                let scope = if num_arg(args, 1).unwrap_or(0.0) == 1.0 {
                    Scope::Player
                } else {
                    Scope::Global
                };
                let value = text_arg(args, 2).unwrap_or_default();
                shared.vars.set(scope, &name, VarValue::Str(value));
            }
            Ok(Vec::new())
        }
        (Obj::Main, "WatchNpc" | "WatchVar" | "UnwatchNpc" | "UnwatchVar" | "DumpQuestBook") => {
            let class = "GdsMain";
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label(class));
            Ok(Vec::new())
        }
        (Obj::Main, "CreateStateMachine") => {
            sh.borrow_mut().cov.hit_bound(&label("GdsMain"));
            let kind = num_arg(args, 1).unwrap_or(1.0) as u32;
            // Building-script machines are not created (SCRIPT-01-12).
            if kind == 2 {
                return Ok(Vec::new());
            }
            let mut shared = sh.borrow_mut();
            let npc_id = num_arg(args, 2).unwrap_or(0.0) as u32;
            let pos = shared.current_pos;
            let id = shared.model.add_machine(Machine {
                name: text_arg(args, 0).unwrap_or_default(),
                npc_id,
                kind,
                states: Vec::new(),
                current: None,
                pos,
                header: None,
            });
            Ok(vec![object(Obj::Machine(id))])
        }
        (Obj::Main, "SetQuestState") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("GdsMain"));
            let quest = num_arg(args, 0).unwrap_or(0.0) as u32;
            let state = num_arg(args, 1).unwrap_or(0.0) as u8;
            shared.vars.set_quest(quest, state);
            Ok(Vec::new())
        }
        (Obj::Main, "DumpVars") | (Obj::Debug, "Assert") => {
            let class = if obj == Obj::Main {
                "GdsMain"
            } else {
                "GdsDebug"
            };
            let mut shared = sh.borrow_mut();
            shared.cov.hit_noop(&label(class));
            if let (Obj::Debug, Some(text)) = (obj, text_arg(args, 0)) {
                shared.log.push(format!("GdsDebug:Assert {text}"));
            }
            Ok(Vec::new())
        }
        (Obj::Machine(m), "GetId") => {
            sh.borrow_mut().cov.hit_bound(&label("CGdsStateMachine"));
            let shared = sh.borrow();
            let id = shared
                .model
                .machines
                .get(m)
                .and_then(|mm| mm.header.map(|h| h.entry_id))
                .unwrap_or(m as u32 + 1);
            Ok(vec![Value::num(f64::from(id))])
        }
        (Obj::Machine(_m), "GetPlatform") => {
            sh.borrow_mut().cov.hit_bound(&label("CGdsStateMachine"));
            let shared = sh.borrow();
            Ok(vec![Value::num(f64::from(shared.platform))])
        }
        (Obj::Machine(m), "GetType") => {
            sh.borrow_mut().cov.hit_bound(&label("CGdsStateMachine"));
            let shared = sh.borrow();
            let kind = shared.model.machines.get(m).map(|mm| mm.kind).unwrap_or(0);
            Ok(vec![Value::num(f64::from(kind))])
        }
        (Obj::Machine(m), "GetNpcId") => {
            sh.borrow_mut().cov.hit_bound(&label("CGdsStateMachine"));
            let shared = sh.borrow();
            let npc = shared
                .model
                .machines
                .get(m)
                .map(|mm| mm.npc_id)
                .unwrap_or(0);
            Ok(vec![Value::num(f64::from(npc))])
        }
        (Obj::Machine(m), "GetName") => {
            sh.borrow_mut().cov.hit_bound(&label("CGdsStateMachine"));
            let shared = sh.borrow();
            let name = shared
                .model
                .machines
                .get(m)
                .map(|mm| mm.name.clone())
                .unwrap_or_default();
            Ok(vec![Value::str(&name)])
        }
        (Obj::Machine(m), "CreateState") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("CGdsStateMachine"));
            let name = text_arg(args, 0).unwrap_or_default();
            match shared.model.add_state(m, name) {
                Some(s) => Ok(vec![object(Obj::State(s))]),
                None => Err(LuaError::runtime("CreateState on a missing machine")),
            }
        }
        (Obj::State(s), "RemoveTransition") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("CGdsState"));
            let target_name = text_arg(args, 0);
            let target_id = obj_of(args.first()).and_then(|o| match o {
                Obj::Transition(t) => Some(t),
                _ => None,
            });

            let transitions: Vec<(usize, String)> = shared
                .model
                .states
                .get(s)
                .map(|st| {
                    st.transitions
                        .iter()
                        .filter_map(|&t| {
                            shared
                                .model
                                .transitions
                                .get(t)
                                .map(|tr| (t, tr.name.clone()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let to_remove: Vec<usize> = transitions
                .iter()
                .filter(|(t, name)| match (target_id, target_name.as_deref()) {
                    (Some(id), _) => *t == id,
                    (None, Some(n)) => name == n,
                    _ => false,
                })
                .map(|(t, _)| *t)
                .collect();
            if let Some(st) = shared.model.states.get_mut(s) {
                st.transitions.retain(|t| !to_remove.contains(t));
            }
            Ok(Vec::new())
        }
        (Obj::State(s), "CreateTransition") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("CGdsState"));
            let Some(Obj::State(target)) = obj_of(args.get(1)) else {
                return Err(LuaError::runtime("CreateTransition: target is not a state"));
            };
            let name = text_arg(args, 0).unwrap_or_default();
            match shared.model.add_transition(s, name, target) {
                Some(t) => Ok(vec![object(Obj::Transition(t))]),
                None => Err(LuaError::runtime("CreateTransition on a missing state")),
            }
        }
        (Obj::State(s), "GetName") => {
            sh.borrow_mut().cov.hit_bound(&label("CGdsState"));
            Ok(vec![object(Obj::Name(s))])
        }
        (Obj::Name(s), "CMbStr") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("CMbString"));
            Ok(vec![Value::str(shared.model.state_name(s))])
        }
        (Obj::State(s), "CreateTransitionFromTemplate") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("CGdsState"));
            let Some(Obj::Transition(tpl)) = obj_of(args.first()) else {
                return Err(LuaError::runtime(
                    "CreateTransitionFromTemplate: not a transition",
                ));
            };
            let Some(template) = shared.model.transitions.get(tpl).cloned() else {
                return Err(LuaError::runtime("template transition vanished"));
            };
            let target = match obj_of(args.get(1)) {
                Some(Obj::State(t)) => t,
                _ => template.target,
            };
            // The copy owns its own conditions and actions, so each state's pollers keep their
            // own cache.
            let mut conditions = Vec::new();
            for &n in &template.conditions {
                if let Some(node) = shared.model.node(n).cloned() {
                    conditions.push(shared.model.add_node(node));
                }
            }
            let mut actions = Vec::new();
            for &n in &template.actions {
                if let Some(node) = shared.model.node(n).cloned() {
                    actions.push(shared.model.add_node(node));
                }
            }
            let Some(copy) = shared.model.add_transition(s, template.name, target) else {
                return Err(LuaError::runtime(
                    "CreateTransitionFromTemplate on a missing state",
                ));
            };
            if let Some(tr) = shared.model.transitions.get_mut(copy) {
                tr.conditions = conditions;
                tr.actions = actions;
            }
            Ok(vec![object(Obj::Transition(copy))])
        }
        (Obj::State(_), "CreateTransitionFromString") => {
            // 0x008C9910 -> 0x008EDFC0: creates nothing and answers a fixed number, which
            // GdsBase.lua compares with its own constants before making the (never created)
            // building-script machine.
            sh.borrow_mut().cov.hit_bound(&label("CGdsState"));
            Ok(vec![Value::num(f64::from(0x36DB_790B_u32))])
        }
        (Obj::Transition(t), "AddCondition" | "AddAction") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("CGdsTransition"));
            let Some(Obj::Node(n)) = obj_of(args.first()) else {
                return Err(LuaError::runtime(format!("{name}: argument is not a node")));
            };
            let Some(tr) = shared.model.transitions.get_mut(t) else {
                return Err(LuaError::runtime("transition vanished"));
            };
            if name == "AddCondition" {
                tr.conditions.push(n);
            } else {
                tr.actions.push(n);
            }
            Ok(Vec::new())
        }
        (Obj::Node(n), "SetNegated") => {
            let mut shared = sh.borrow_mut();
            let class = node_class(&shared, n);
            shared.cov.hit_bound(&label(&class));
            let flag = num_arg(args, 0).unwrap_or(0.0) != 0.0;
            if let Some(node) = shared.model.node_mut(n) {
                node.negated = flag;
            }
            Ok(Vec::new())
        }
        (Obj::Node(n), "ToggleNegated") => {
            let mut shared = sh.borrow_mut();
            let class = node_class(&shared, n);
            shared.cov.hit_bound(&label(&class));
            if let Some(node) = shared.model.node_mut(n) {
                node.negated = !node.negated;
            }
            Ok(Vec::new())
        }
        (Obj::Node(n), "SetUpdateInterval") => {
            let mut shared = sh.borrow_mut();
            let class = node_class(&shared, n);
            shared.cov.hit_bound(&label(&class));
            let ticks = num_arg(args, 0).unwrap_or(0.0).max(0.0) as u32;
            if let Some(node) = shared.model.node_mut(n) {
                node.interval = Some(ticks);
            }
            Ok(Vec::new())
        }
        (Obj::Node(n), "AddUnit") => {
            let mut shared = sh.borrow_mut();
            let class = node_class(&shared, n);
            shared.cov.hit_bound(&label(&class));
            let unit = num_arg(args, 0).unwrap_or(0.0);
            if let Some(node) = shared.model.node_mut(n) {
                node.units.push(unit);
            }
            Ok(Vec::new())
        }
        (Obj::Node(n), "AddObject") => {
            // `CGdsSpecialSetObject:AddObject(x, y, object, angle)` (0x008C90B0 -> 0x008D6170):
            // one more object to place; the four numbers go to the node's number list.
            let mut shared = sh.borrow_mut();
            let class = node_class(&shared, n);
            shared.cov.hit_bound(&label(&class));
            if let Some(node) = shared.model.node_mut(n) {
                for i in 0..4 {
                    node.units.push(num_arg(args, i).unwrap_or(0.0));
                }
            }
            Ok(Vec::new())
        }
        (Obj::Node(n), "Clone") => {
            let mut shared = sh.borrow_mut();
            let class = node_class(&shared, n);
            shared.cov.hit_bound(&label(&class));
            let Some(mut copy) = shared.model.node(n).cloned() else {
                return Err(LuaError::runtime("Clone of a missing node"));
            };
            copy.cache = None;
            copy.stamp = None;
            let id = shared.model.add_node(copy);
            Ok(vec![object(Obj::Node(id))])
        }
        (Obj::Node(n), "SetMessage" | "AddAnswer") => {
            let mut shared = sh.borrow_mut();
            let class = node_class(&shared, n);
            shared.cov.hit_bound(&label(&class));
            let tag_at = usize::from(name == "AddAnswer");
            let line = TalkLine {
                tag: text_arg(args, tag_at).unwrap_or_default(),
                text: text_arg(args, tag_at + 1).unwrap_or_default(),
                colour: num_arg(args, tag_at + 2).unwrap_or(0.0).max(0.0) as u32,
            };
            let answer = (name == "AddAnswer").then(|| TalkAnswer {
                id: num_arg(args, 0).unwrap_or(0.0).max(0.0) as u32,
                line: line.clone(),
                forced: num_arg(args, 4).is_some_and(|v| v != 0.0),
            });
            if let Some(node) = shared.model.node_mut(n) {
                let talk = node.talk.get_or_insert_with(Talk::default);
                match answer {
                    Some(a) => talk.answers.push(a),
                    None => talk.message = line,
                }
            }
            Ok(Vec::new())
        }
        (Obj::GameView, "GetAtmosphere") => {
            sh.borrow_mut().cov.hit_bound(&label("CDrwGameView"));
            Ok(vec![object(Obj::Atmosphere)])
        }
        (Obj::Atmosphere, "WeatherActivate") => {
            let mut shared = sh.borrow_mut();
            shared.cov.hit_bound(&label("CDrwAtmosphere"));
            // The wrapper 0x007BD5E0 wants all three numbers.
            let (Some(kind), Some(transition), Some(rearm)) =
                (num_arg(args, 0), num_arg(args, 1), num_arg(args, 2))
            else {
                return Err(LuaError::runtime("#ferror in function 'WeatherActivate'."));
            };
            if kind >= 0.0 {
                shared
                    .weather
                    .push((kind as u32, transition as i32, rearm as i32 == 1));
            }
            Ok(Vec::new())
        }
        (Obj::Atmosphere, "WeatherMaxGet") => {
            sh.borrow_mut().cov.hit_bound(&label("CDrwAtmosphere"));
            Ok(vec![Value::num(WEATHER_MAX)])
        }
        (Obj::Atmosphere, m) if ATMOSPHERE_NOOP_METHODS.contains(&m) => {
            sh.borrow_mut().cov.hit_noop(&label("CDrwAtmosphere"));
            Ok(Vec::new())
        }
        (Obj::Node(n), m) if NODE_NOOP_METHODS.contains(&m) => {
            let mut shared = sh.borrow_mut();
            let class = node_class(&shared, n);
            shared.cov.hit_noop(&label(&class));
            Ok(Vec::new())
        }
        (other, _) => {
            let class = match other {
                Obj::Main => "GdsMain".to_string(),
                Obj::Debug => "GdsDebug".to_string(),
                Obj::Machine(_) => "CGdsStateMachine".to_string(),
                Obj::State(_) => "CGdsState".to_string(),
                Obj::Transition(_) => "CGdsTransition".to_string(),
                Obj::Node(n) => node_class(&sh.borrow(), n),
                Obj::Name(_) => "CMbString".to_string(),
                Obj::GameView => "CDrwGameView".to_string(),
                Obj::Atmosphere => "CDrwAtmosphere".to_string(),
            };
            let full = format!("{class}:{name}");
            let site = {
                let mut shared = sh.borrow_mut();
                shared.cov.hit_unbound(&full);
                shared.current_file.clone()
            };
            crate::runtime::record_gap(sh, "unbound", &full, &site);
            Err(unbound_error(&full))
        }
    }
}

fn node_class(shared: &crate::runtime::Shared, n: usize) -> String {
    shared
        .model
        .node(n)
        .map_or_else(|| "node".to_string(), |node| node.class.clone())
}
