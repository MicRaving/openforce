// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine-side objects GDS builds with, as Lua values.
//!
//! `GdsApiWrappers.lua` calls five member functions on the engine
//! (`SF2-SCRIPT-MACHINE`, `-STATE`, `-TRANSITION`, `-LIST`):
//!
//! ```text
//! ScriptMain:CreateStateMachine(name, log) -> machine
//! machine:AddState(name)                   -> state
//! state:AddTransition(name, toState)        -> transition
//! transition:AddCondition(condition)
//! transition:AddAction(action)
//! ```
//!
//! and the `Define*` records' `sExecute` strings are luabind constructor calls by class name
//! (`SF2-SCRIPT-PARAMS`), plus the three composite conditions the GDS layer builds itself
//! (`SF2-SCRIPT-LOGIC`, `-NEGATION`). Every one of those names becomes a `userdata` of this
//! module's tag; field access is served by the tag's `gettable` method, which answers a
//! method for the object kind — the 4.0 mechanism the runtime keeps for userdata.
//!
//! A `Define*` record whose `sFunction` is a Lua function (`bLuaFunction`, e.g.
//! `ActionFigurePathGoto`, `NoSpawnEffect`) is **not** a constructor: GDS's own Lua function
//! returns the real action. Those names are left alone.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use sf_lua::{LuaError, LuaFn, State, Tag, UserData, Value};

use crate::arg::{arg_from_value, Arg};
use crate::runtime::{
    is_campaign_class, is_known_class, Action, ActionKind, ActionRef, Compare, Cond, CondKind,
    CondRef, GotoPoint, Modify, ScriptMain,
};

/// The tag every script object carries. It is not 0, so no stdlib userdata (a file handle)
/// shares it.
pub const OBJECT_TAG: Tag = 0x5346_3201;

/// One engine-side object, as the Lua side holds it.
///
/// Machines, states and transitions are handles into the map's [`ScriptMain`], so they stay
/// valid while the script main lives (one per map load, `SF2-SCRIPT-MACHINE`). Conditions and
/// actions are the objects themselves, shared between the Lua variable and the transition
/// that adopted them (`luabind`'s `adopt_policy`, `SF2-SCRIPT-LIST`).
#[derive(Clone)]
pub enum ScriptObject {
    Machine {
        main: Rc<RefCell<ScriptMain>>,
        /// The machine's serial: the handle the map's name map may or may not hold.
        id: u32,
    },
    State {
        main: Rc<RefCell<ScriptMain>>,
        machine: u32,
        id: u32,
    },
    Transition {
        main: Rc<RefCell<ScriptMain>>,
        machine: u32,
        from: u32,
        index: usize,
    },
    Condition(CondRef),
    Action(ActionRef),
}

/// What a class name builds: an object the runtime evaluates, or one it forwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassRule {
    /// A condition whose rule this crate implements.
    Condition,
    /// An action whose rule this crate implements.
    Action,
    /// A condition or action forwarded to [`crate::world::ScriptWorld`] by class name.
    Forward,
    /// A class no campaign builds: a deterministic stub, logged once.
    Stub,
    /// No table knows the class.
    Unknown,
}

/// The class table: the rules of `SF2-SCRIPT.md`, then the campaign/total lists measured in
/// `classes.rs` (`SF2-SCRIPT-COVERAGE`).
pub fn class_rule(class: &str) -> ClassRule {
    match class {
        // Implemented conditions, one per documented rule.
        "CScriptConditionValue"                    // SF2-SCRIPT-CMD-MAPFLAGISTRUE, -VAROPS
        | "CScriptConditionTimeElapsed"            // SF2-SCRIPT-TIMERS, -CMD-ENTITYTIMERISELAPSED
        | "CScriptConditionScriptTagAlive"         // SF2-SCRIPT-CMD-FIGUREISDEAD
        | "CScriptConditionScriptTagInCircleRange" // SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY
        | "CScriptConditionCutSceneSayEnded"       // SF2-SCRIPT-CMD-CUTSCENESAYISDONE
        | "CScriptConditionUpdateInterval"         // SF2-SCRIPT-INTERVAL
        | "CScriptConditionNOT"                    // SF2-SCRIPT-NEGATION
        | "CScriptConditionAND"                    // SF2-SCRIPT-LOGIC
        | "CScriptConditionOR" => ClassRule::Condition,
        // Implemented actions.
        "CScriptActionValueModify"                 // SF2-SCRIPT-CMD-MAPFLAGSETTRUE, -VAROPS
        | "CScriptActionValueRandom"               // SF2-SCRIPT-RANDOM
        | "CScriptActionCounterModify"             // SF2-SCRIPT-VAROPS (variable operand)
        | "CScriptActionTimeStampSet"              // SF2-SCRIPT-CMD-ENTITYTIMERSTART
        | "CScriptActionTimeStampReset" => ClassRule::Action,
        _ if is_campaign_class(class) => ClassRule::Forward,
        _ if is_known_class(class) => ClassRule::Stub,
        _ => ClassRule::Unknown,
    }
}

fn err(msg: impl Into<String>) -> LuaError {
    LuaError::runtime(msg)
}

fn text(args: &[Value], i: usize) -> Option<String> {
    args.get(i)
        .and_then(Value::to_bytes)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

// ---------------------------------------------------------------- conditions and actions

/// How one implemented class builds its rule from its constructor arguments.
type RuleFn = fn(&[Arg]) -> Option<CondKind>;
type ActionRuleFn = fn(&[Arg]) -> Option<ActionKind>;

/// The token every condition class name carries: the engine names its classes
/// `CScriptCondition<Rule>` (`docs/spec/SF2-SCRIPT.md`, `SF2-SCRIPT-COVERAGE`).
const CONDITION_CLASS_TOKEN: &str = "Condition";

/// The condition classes this crate states a rule for, with the entry each implements. The names
/// are the engine's own surface (`sf2_surface.tsv` and the `sFunction` of each shipped
/// `definitions\*.lua` record); the rule behind each name is the spec entry in its comment.
const CONDITION_RULES: &[(&str, RuleFn)] = &[
    // SF2-SCRIPT-CMD-MAPFLAGISTRUE, SF2-SCRIPT-VAROPS: the four- and five-argument forms of one
    // class, the five-argument one comparing with another stored value.
    ("CScriptConditionValue", value_condition),
    // SF2-SCRIPT-TIMERS, SF2-SCRIPT-CMD-ENTITYTIMERISELAPSED.
    ("CScriptConditionTimeElapsed", timer_condition),
    // SF2-SCRIPT-CMD-FIGUREISDEAD.
    ("CScriptConditionScriptTagAlive", tag_alive_condition),
    // SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY.
    (
        "CScriptConditionScriptTagInCircleRange",
        circle_range_condition,
    ),
    // SF2-SCRIPT-CMD-CUTSCENESAYISDONE.
    ("CScriptConditionCutSceneSayEnded", say_done_condition),
    // SF2-SCRIPT-INTERVAL.
    ("CScriptConditionUpdateInterval", update_interval_condition),
    // SF2-SCRIPT-NEGATION.
    ("CScriptConditionNOT", not_condition),
    // SF2-SCRIPT-LOGIC.
    ("CScriptConditionAND", and_condition),
    ("CScriptConditionOR", or_condition),
];

/// The update-interval class, whose step count the object keeps outside the rule
/// (`SF2-SCRIPT-INTERVAL`); the table above and `build_condition` name it through this constant.
const INTERVAL_CLASS: &str = "CScriptConditionUpdateInterval";

/// Is this class name a condition? The engine's naming (`CScriptCondition*`) is the only evidence
/// for a class no command-table row names (a dialog script's direct constructor,
/// `SF2-SCRIPT-ENTITYSCRIPTS`).
pub fn is_condition_class(class: &str) -> bool {
    class.contains(CONDITION_CLASS_TOKEN)
}

fn arg_int(args: &[Arg], i: usize) -> Option<i32> {
    args.get(i).and_then(Arg::as_int)
}

fn arg_num(args: &[Arg], i: usize) -> Option<f64> {
    args.get(i).and_then(Arg::as_f64)
}

fn arg_str(args: &[Arg], i: usize) -> Option<String> {
    args.get(i).and_then(Arg::as_str).map(str::to_string)
}

fn arg_child(args: &[Arg], i: usize) -> Option<CondRef> {
    match args.get(i) {
        Some(Arg::Cond(c)) => Some(Rc::clone(c)),
        _ => None,
    }
}

/// (player, name, value, operator) or (player, name, other_player, other_name, operator)
/// (`SF2-SCRIPT-VAROPS`).
fn value_condition(args: &[Arg]) -> Option<CondKind> {
    if args.len() >= 5 {
        Some(CondKind::Value {
            player: arg_str(args, 0)?,
            name: arg_str(args, 1)?,
            value: 0,
            compare: Compare::from_i32(arg_int(args, 4)?)?,
            other: Some((arg_str(args, 2)?, arg_str(args, 3)?)),
        })
    } else {
        Some(CondKind::Value {
            player: arg_str(args, 0)?,
            name: arg_str(args, 1)?,
            value: arg_int(args, 2)?,
            compare: Compare::from_i32(arg_int(args, 3)?)?,
            other: None,
        })
    }
}

/// (name, steps) or (name, steps, player): Steps is already seconds × 10 (`SF2-SCRIPT-STEP`).
fn timer_condition(args: &[Arg]) -> Option<CondKind> {
    Some(CondKind::TimerElapsed {
        name: arg_str(args, 0)?,
        steps: u32::try_from(arg_int(args, 1)?).ok()?,
        player: arg_str(args, 2).unwrap_or_default(),
    })
}

/// (tag) (`SF2-SCRIPT-CMD-FIGUREISDEAD`).
fn tag_alive_condition(args: &[Arg]) -> Option<CondKind> {
    Some(CondKind::FigureAlive {
        tag: arg_str(args, 0)?,
    })
}

/// Three constructor overloads exist (see `rtti.tsv`): (tag, range, x, y) is the definition order
/// of FigureIsInRange/BuildingIsInRange, (tag, targetTag, range) the entity form
/// (`SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY`). Any other shape is forwarded to the world, which is
/// where a rule this crate does not state belongs.
fn circle_range_condition(args: &[Arg]) -> Option<CondKind> {
    if args.len() >= 4 {
        Some(CondKind::InRangePoint {
            tag: arg_str(args, 0)?,
            range: arg_num(args, 1)?,
            x: arg_num(args, 2)?,
            y: arg_num(args, 3)?,
        })
    } else if args.len() == 3 && args.get(2).and_then(Arg::as_str).is_none() {
        Some(CondKind::InRangeTag {
            tag: arg_str(args, 0)?,
            target: arg_str(args, 1)?,
            range: arg_num(args, 2)?,
        })
    } else {
        None
    }
}

/// The script main's one-shot "say finished" latch, no constructor arguments
/// (`SF2-SCRIPT-CMD-CUTSCENESAYISDONE`).
fn say_done_condition(_args: &[Arg]) -> Option<CondKind> {
    Some(CondKind::SayDone)
}

/// The gate condition; its step count is applied to `Cond::interval` by `build_condition`
/// (`SF2-SCRIPT-INTERVAL`).
fn update_interval_condition(_args: &[Arg]) -> Option<CondKind> {
    Some(CondKind::Interval)
}

/// `NOT(child)` (`SF2-SCRIPT-NEGATION`).
fn not_condition(args: &[Arg]) -> Option<CondKind> {
    Some(CondKind::Not(arg_child(args, 0)?))
}

/// `AND(left, right)` (`SF2-SCRIPT-LOGIC`).
fn and_condition(args: &[Arg]) -> Option<CondKind> {
    Some(CondKind::And(arg_child(args, 0)?, arg_child(args, 1)?))
}

/// `OR(left, right)` (`SF2-SCRIPT-LOGIC`).
fn or_condition(args: &[Arg]) -> Option<CondKind> {
    Some(CondKind::Or(arg_child(args, 0)?, arg_child(args, 1)?))
}

/// The condition a class's constructor arguments describe, when this crate states its rule.
/// `None` means "forward it".
pub fn condition_kind(class: &str, args: &[Arg]) -> Option<CondKind> {
    CONDITION_RULES
        .iter()
        .find(|(name, _)| *name == class)
        .and_then(|(_, rule)| rule(args))
}

/// The action classes this crate states a rule for, with the entry each implements.
const ACTION_RULES: &[(&str, ActionRuleFn)] = &[
    // SF2-SCRIPT-CMD-MAPFLAGSETTRUE, SF2-SCRIPT-VAROPS.
    ("CScriptActionValueModify", value_modify_action),
    // SF2-SCRIPT-RANDOM.
    ("CScriptActionValueRandom", value_random_action),
    // SF2-SCRIPT-VAROPS: the operand is another stored value.
    ("CScriptActionCounterModify", counter_modify_action),
    // SF2-SCRIPT-CMD-ENTITYTIMERSTART, SF2-SCRIPT-TIMERS.
    ("CScriptActionTimeStampSet", timer_start_action),
    // SF2-SCRIPT-TIMERS.
    ("CScriptActionTimeStampReset", timer_stop_action),
];

/// (player, name, value, operator) (`SF2-SCRIPT-VAROPS`).
fn value_modify_action(args: &[Arg]) -> Option<ActionKind> {
    Some(ActionKind::ValueModify {
        player: arg_str(args, 0)?,
        name: arg_str(args, 1)?,
        value: arg_int(args, 2)?,
        modify: Modify::from_i32(arg_int(args, 3)?)?,
    })
}

/// (player, name, min, max) (`SF2-SCRIPT-RANDOM`).
fn value_random_action(args: &[Arg]) -> Option<ActionKind> {
    Some(ActionKind::ValueRandom {
        player: arg_str(args, 0)?,
        name: arg_str(args, 1)?,
        min: arg_int(args, 2)?,
        max: arg_int(args, 3)?,
    })
}

/// (player, name, other_player, other_name, operator) (`SF2-SCRIPT-VAROPS`).
fn counter_modify_action(args: &[Arg]) -> Option<ActionKind> {
    Some(ActionKind::CounterModify {
        player: arg_str(args, 0)?,
        name: arg_str(args, 1)?,
        other_player: arg_str(args, 2)?,
        other_name: arg_str(args, 3)?,
        modify: Modify::from_i32(arg_int(args, 4)?)?,
    })
}

/// (name) or (name, player) (`SF2-SCRIPT-CMD-ENTITYTIMERSTART`, `SF2-SCRIPT-TIMERS`).
fn timer_start_action(args: &[Arg]) -> Option<ActionKind> {
    Some(ActionKind::TimerStart {
        name: arg_str(args, 0)?,
        player: arg_str(args, 1).unwrap_or_default(),
    })
}

/// (name) or (name, player) (`SF2-SCRIPT-TIMERS`).
fn timer_stop_action(args: &[Arg]) -> Option<ActionKind> {
    Some(ActionKind::TimerStop {
        name: arg_str(args, 0)?,
        player: arg_str(args, 1).unwrap_or_default(),
    })
}

/// The action a class's constructor arguments describe, when this crate states its rule.
pub fn action_kind(class: &str, args: &[Arg]) -> Option<ActionKind> {
    ACTION_RULES
        .iter()
        .find(|(name, _)| *name == class)
        .and_then(|(_, rule)| rule(args))
}

/// Build the condition object for a class, forwarding or stubbing what the rule table says.
fn build_condition(class: &str, args: Vec<Arg>, main: &Rc<RefCell<ScriptMain>>) -> CondRef {
    let rule = class_rule(class);
    main.borrow_mut().note_class(class);
    let (kind, interval) = match rule {
        ClassRule::Condition => match condition_kind(class, &args) {
            // The interval gate carries its interval in the object, not the kind.
            Some(k) => {
                let interval = if class == INTERVAL_CLASS {
                    args.first().and_then(Arg::as_int).unwrap_or(0).max(0) as u32
                } else {
                    0
                };
                (k, interval)
            }
            None => (
                CondKind::World {
                    class: class.to_string(),
                    args,
                },
                0,
            ),
        },
        ClassRule::Action => (
            CondKind::World {
                class: class.to_string(),
                args,
            },
            0,
        ),
        ClassRule::Forward => (
            CondKind::World {
                class: class.to_string(),
                args,
            },
            0,
        ),
        // A class no table knows is forwarded, never silently dropped: the host counts it as
        // unknown and the report names it (SF2-SCRIPT-COVERAGE).
        ClassRule::Stub => (CondKind::Stub, 0),
        ClassRule::Unknown => (
            CondKind::World {
                class: class.to_string(),
                args,
            },
            0,
        ),
    };
    if rule == ClassRule::Stub {
        main.borrow_mut().note_stub(class);
    }
    Rc::new(RefCell::new(Cond {
        class: class.to_string(),
        kind: Rc::new(kind),
        interval,
        counter: interval,
        truth: false,
        previous: false,
    }))
}

/// Build the action object for a class, forwarding or stubbing what the rule table says.
fn build_action(class: &str, args: Vec<Arg>, main: &Rc<RefCell<ScriptMain>>) -> ActionRef {
    let rule = class_rule(class);
    main.borrow_mut().note_class(class);
    let kind = match rule {
        ClassRule::Action => match action_kind(class, &args) {
            Some(k) => k,
            None => ActionKind::World { args },
        },
        ClassRule::Condition => ActionKind::World { args },
        ClassRule::Forward => ActionKind::World { args },
        ClassRule::Stub => ActionKind::Stub,
        ClassRule::Unknown => ActionKind::World { args },
    };
    if rule == ClassRule::Stub {
        main.borrow_mut().note_stub(class);
    }
    Rc::new(RefCell::new(Action {
        class: class.to_string(),
        kind: Rc::new(kind),
        goto_points: Vec::new(),
        effects_off: false,
        added: Vec::new(),
    }))
}

// ------------------------------------------------------------------------- constructors

/// A luabind-style constructor: `CScriptActionValueModify(p1, p2, ...)` answers one userdata.
struct Constructor {
    class: Rc<str>,
    main: Rc<RefCell<ScriptMain>>,
    condition: bool,
}

impl LuaFn for Constructor {
    fn call(&self, _st: &mut State, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        let values: Vec<Arg> = args.iter().map(arg_from_value).collect();
        let object = if self.condition {
            ScriptObject::Condition(build_condition(&self.class, values, &self.main))
        } else {
            ScriptObject::Action(build_action(&self.class, values, &self.main))
        };
        Ok(vec![Value::UserData(UserData::new(OBJECT_TAG, object))])
    }

    fn raw_values(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("constructor {}", self.class)
    }
}

/// Register a constructor for every class GDS can build, unless GDS's own Lua already owns
/// the name (a `bLuaFunction` record such as `ActionFigurePathGoto`).
pub fn install_constructors(
    st: &mut State,
    main: &Rc<RefCell<ScriptMain>>,
    classes: &BTreeMap<String, bool>,
) {
    for (class, is_condition) in classes {
        let name = class.as_str();
        if !st.get_global(name).is_nil() {
            // The GDS library itself defines this name (a Lua-function record); its own
            // function builds the real object.
            continue;
        }
        st.set_global(
            name,
            Value::Function(Rc::new(Constructor {
                class: Rc::from(name),
                main: Rc::clone(main),
                condition: *is_condition || is_condition_class(name),
            })),
        );
    }
    // The three composite conditions are built in Lua, not from a definition record.
    for class in [
        "CScriptConditionNOT",
        "CScriptConditionAND",
        "CScriptConditionOR",
    ] {
        st.set_global(
            class,
            Value::Function(Rc::new(Constructor {
                class: Rc::from(class),
                main: Rc::clone(main),
                condition: true,
            })),
        );
    }
}

// ------------------------------------------------------------------------ member methods

/// The `gettable` tag method: answers a bound method for the object's kind, or nil.
struct FieldGet;

impl LuaFn for FieldGet {
    fn call(&self, st: &mut State, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        let Some(Value::UserData(ud)) = args.first() else {
            return Ok(vec![Value::Nil]);
        };
        let Some(object) = ud.downcast_ref::<ScriptObject>().cloned() else {
            return Ok(vec![Value::Nil]);
        };
        let Some(key) = args.get(1) else {
            return Ok(vec![Value::Nil]);
        };
        let Some(name) = key.to_bytes() else {
            return Ok(vec![Value::Nil]);
        };
        let name = String::from_utf8_lossy(&name).into_owned();
        let _ = st;
        match method_for(&object, &name) {
            Some(f) => Ok(vec![Value::Function(f)]),
            None => Ok(vec![Value::Nil]),
        }
    }

    fn raw_values(&self) -> bool {
        true
    }
}

/// One bound method call.
struct Method {
    object: ScriptObject,
    name: Rc<str>,
}

impl LuaFn for Method {
    fn call(&self, _st: &mut State, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        let name = self.name.as_ref();
        match (&self.object, name) {
            (ScriptObject::Machine { main, id: machine }, "AddState") => {
                let Some(state_name) = text(args, 1) else {
                    return Err(err("AddState() needs a state name"));
                };
                let id = main
                    .borrow_mut()
                    .add_state(*machine, &state_name)
                    .map_err(err)?;
                Ok(vec![Value::UserData(UserData::new(
                    OBJECT_TAG,
                    ScriptObject::State {
                        main: Rc::clone(main),
                        machine: *machine,
                        id,
                    },
                ))])
            }
            (ScriptObject::Machine { main, id: machine }, "SetUpdateInterval") => {
                // Registered on the engine class but never called by shipped GDS
                // (`SF2-SCRIPT-OPEN`): accept and ignore the value.
                let _ = (main, machine);
                Ok(Vec::new())
            }
            (ScriptObject::State { main, machine, id }, "AddTransition") => {
                let Some(name) = text(args, 1) else {
                    return Err(err("AddTransition() needs a transition name"));
                };
                let to =
                    match args.get(2) {
                        Some(Value::UserData(ud)) => match ud.downcast_ref::<ScriptObject>() {
                            Some(ScriptObject::State {
                                machine: other_machine,
                                id: other,
                                ..
                            }) if other_machine == machine => *other,
                            _ => return Err(err(
                                "AddTransition(): the destination is not a state of this machine",
                            )),
                        },
                        _ => return Err(err("AddTransition() needs a destination state")),
                    };
                let index = main
                    .borrow_mut()
                    .add_transition(*machine, *id, &name, to)
                    .map_err(err)?;
                Ok(vec![Value::UserData(UserData::new(
                    OBJECT_TAG,
                    ScriptObject::Transition {
                        main: Rc::clone(main),
                        machine: *machine,
                        from: *id,
                        index,
                    },
                ))])
            }
            (
                ScriptObject::Transition {
                    main,
                    machine,
                    from,
                    index,
                },
                "AddCondition",
            ) => {
                let cond = match args.get(1) {
                    Some(Value::UserData(ud)) => match ud.downcast_ref::<ScriptObject>() {
                        Some(ScriptObject::Condition(c)) => Rc::clone(c),
                        _ => return Err(err("AddCondition() needs a condition object")),
                    },
                    _ => return Err(err("AddCondition() needs a condition object")),
                };
                main.borrow_mut()
                    .add_condition(*machine, *from, *index, cond)
                    .map_err(err)?;
                Ok(Vec::new())
            }
            (
                ScriptObject::Transition {
                    main,
                    machine,
                    from,
                    index,
                },
                "AddAction",
            ) => {
                let action = match args.get(1) {
                    Some(Value::UserData(ud)) => match ud.downcast_ref::<ScriptObject>() {
                        Some(ScriptObject::Action(a)) => Rc::clone(a),
                        _ => return Err(err("AddAction() needs an action object")),
                    },
                    _ => return Err(err("AddAction() needs an action object")),
                };
                main.borrow_mut()
                    .add_action(*machine, *from, *index, action)
                    .map_err(err)?;
                Ok(Vec::new())
            }
            (ScriptObject::Condition(cond), "SetUpdateInterval") => {
                // `cond:SetUpdateInterval(n)`: set the interval and reset the counter to it
                // (SF2-SCRIPT-INTERVAL).
                let n = args
                    .get(1)
                    .and_then(Value::as_integer)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| err("SetUpdateInterval() needs a positive step count"))?;
                let mut c = cond.borrow_mut();
                c.interval = n;
                c.counter = n;
                Ok(Vec::new())
            }
            (ScriptObject::Action(action), "AddGotoPoint") => {
                // The modifier appends one point to a CScriptActionCommandGoto
                // (SF2-SCRIPT-CMD-FIGURERUNTOENTITY).
                let x = args.get(1).and_then(Value::as_number).unwrap_or(0.0);
                let y = args.get(2).and_then(Value::as_number).unwrap_or(0.0);
                let z = args.get(3).and_then(Value::as_number).unwrap_or(0.0);
                action
                    .borrow_mut()
                    .goto_points
                    .push(GotoPoint::Point(x, y, z));
                Ok(Vec::new())
            }
            (ScriptObject::Action(action), "AddGotoEntity") => {
                let tag = text(args, 1).ok_or_else(|| err("AddGotoEntity() needs a tag"))?;
                action.borrow_mut().goto_points.push(GotoPoint::Entity(tag));
                Ok(Vec::new())
            }
            (ScriptObject::Action(action), "SpawnEffectDisable") => {
                action.borrow_mut().effects_off = true;
                Ok(Vec::new())
            }
            (ScriptObject::Action(action), "Add") => {
                // The engine member a cutscene render list's `tModFuncs = { Add = ... }` calls:
                // one more tag (or string) for the action's list.
                let value = text(args, 1).ok_or_else(|| err("Add() needs a string parameter"))?;
                action.borrow_mut().added.push(value);
                Ok(Vec::new())
            }
            _ => Err(err(format!("script object has no method '{name}'",))),
        }
    }

    fn raw_values(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("method {}", self.name)
    }
}

/// What kind of object a member call is on; `method_for` answers a member only for its own kind.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ObjectKind {
    Machine,
    State,
    Transition,
    Condition,
    Action,
}

impl ScriptObject {
    fn kind(&self) -> ObjectKind {
        match self {
            ScriptObject::Machine { .. } => ObjectKind::Machine,
            ScriptObject::State { .. } => ObjectKind::State,
            ScriptObject::Transition { .. } => ObjectKind::Transition,
            ScriptObject::Condition(_) => ObjectKind::Condition,
            ScriptObject::Action(_) => ObjectKind::Action,
        }
    }
}

/// The Lua members the engine answers for each object kind: the five `GdsApiWrappers.lua` calls
/// (`machine:AddState`, `state:AddTransition`, `transition:AddCondition`/`AddAction`,
/// `condition:SetUpdateInterval`), the modifiers a map script appends to an action
/// (`AddGotoPoint`, `AddGotoEntity`, `SpawnEffectDisable`, `Add`;
/// `SF2-SCRIPT-CMD-FIGURERUNTOENTITY`, `GdsActionConditionSystem`), and the machine's unused
/// `SetUpdateInterval` (`SF2-SCRIPT-OPEN`).
const MEMBERS: &[(ObjectKind, &str)] = &[
    (ObjectKind::Machine, "AddState"),
    (ObjectKind::Machine, "SetUpdateInterval"),
    (ObjectKind::State, "AddTransition"),
    (ObjectKind::Transition, "AddCondition"),
    (ObjectKind::Transition, "AddAction"),
    (ObjectKind::Condition, "SetUpdateInterval"),
    (ObjectKind::Action, "AddGotoPoint"),
    (ObjectKind::Action, "AddGotoEntity"),
    (ObjectKind::Action, "SpawnEffectDisable"),
    (ObjectKind::Action, "Add"),
];

fn method_for(object: &ScriptObject, name: &str) -> Option<Rc<dyn LuaFn>> {
    let kind = object.kind();
    if !MEMBERS.iter().any(|(k, m)| *k == kind && *m == name) {
        return None;
    }
    Some(Rc::new(Method {
        object: object.clone(),
        name: Rc::from(name),
    }))
}

/// Serve `obj:Method()` on every script object: install the tag's `gettable` method.
pub fn install_object_methods(st: &mut State) {
    let methods = st.tag_methods(OBJECT_TAG);
    let _ = methods
        .borrow_mut()
        .raw_set(Value::str("gettable"), Value::Function(Rc::new(FieldGet)));
}

/// The `ScriptMain` global: one table whose `__index` answers the engine member functions GDS
/// calls on the map's script main (`SF2-SCRIPT-MACHINE`).
pub fn install_script_main(st: &mut State, main: &Rc<RefCell<ScriptMain>>) {
    let table = sf_lua::Table::shared();
    let mt = sf_lua::Table::shared();
    let _ = mt.borrow_mut().raw_set(
        Value::str("__index"),
        Value::Function(Rc::new(MainIndex {
            main: Rc::clone(main),
        })),
    );
    table.borrow_mut().set_metatable(Some(mt));
    st.set_global("ScriptMain", Value::Table(table));
}

struct MainIndex {
    main: Rc<RefCell<ScriptMain>>,
}

impl LuaFn for MainIndex {
    fn call(&self, _st: &mut State, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        let key = args.get(1).and_then(Value::to_bytes);
        let name = key
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        Ok(vec![Value::Function(Rc::new(MainMethod {
            main: Rc::clone(&self.main),
            name: Rc::from(name.as_str()),
        }))])
    }

    fn raw_values(&self) -> bool {
        true
    }
}

struct MainMethod {
    main: Rc<RefCell<ScriptMain>>,
    name: Rc<str>,
}

/// The `ScriptMain` members this host answers with a rule: the two the GDS library calls
/// (`CreateStateMachine` in `GdsApiWrappers.lua`, `GdRandom` in the same file's `math.random`
/// replacement). Every other member name is answered generically and counted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MainCall {
    CreateStateMachine,
    GdRandom,
    Other,
}

/// The `ScriptMain` member names with a rule, and nothing else (`SF2-SCRIPT-MACHINE`).
const MAIN_CALLS: &[(&str, MainCall)] = &[
    ("CreateStateMachine", MainCall::CreateStateMachine),
    ("GdRandom", MainCall::GdRandom),
];

fn main_call(name: &str) -> MainCall {
    MAIN_CALLS
        .iter()
        .find(|(member, _)| *member == name)
        .map(|(_, call)| *call)
        .unwrap_or(MainCall::Other)
}

impl LuaFn for MainMethod {
    fn call(&self, _st: &mut State, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        match main_call(self.name.as_ref()) {
            // `ScriptMain:CreateStateMachine(name, iLog)` (SF2-SCRIPT-MACHINE).
            MainCall::CreateStateMachine => {
                let name = text(args, 1).ok_or_else(|| err("CreateStateMachine() needs a name"))?;
                let log = args.get(2).and_then(Value::as_number).unwrap_or(0.0) != 0.0;
                let id = self.main.borrow_mut().create_machine(&name, log);
                Ok(vec![Value::UserData(UserData::new(
                    OBJECT_TAG,
                    ScriptObject::Machine {
                        main: Rc::clone(&self.main),
                        id,
                    },
                ))])
            }
            // `ScriptMain:GdRandom(min, max)`, which GDS puts in place of `math.random`
            // (SF2-SCRIPT-RANDOM: whether it wraps the engine generator is open).
            MainCall::GdRandom => {
                let min = args.get(1).and_then(Value::as_number).unwrap_or(0.0);
                let max = args.get(2).and_then(Value::as_number).unwrap_or(1.0);
                let lo = min.min(max);
                let hi = min.max(max);
                let value = self
                    .main
                    .borrow_mut()
                    .random_between(to_i32(lo), to_i32(hi));
                Ok(vec![Value::Number(f64::from(value))])
            }
            // A member function this host does not implement: answer 0 deterministically and
            // count it, so the report names every gap.
            MainCall::Other => {
                self.main
                    .borrow_mut()
                    .stats
                    .methods
                    .entry(self.name.to_string())
                    .and_modify(|n| *n += 1)
                    .or_insert(1);
                Ok(vec![Value::Number(0.0)])
            }
        }
    }

    fn raw_values(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("ScriptMain.{}", self.name)
    }
}

fn to_i32(n: f64) -> i32 {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_has_a_class_in_one_of_the_three_buckets() {
        // SF2-SCRIPT-COVERAGE: the rules are named, the lists are measured.
        assert_eq!(class_rule("CScriptConditionValue"), ClassRule::Condition);
        assert_eq!(class_rule("CScriptActionValueModify"), ClassRule::Action);
        assert_eq!(
            class_rule("CScriptActionCameraTrackBegin"),
            ClassRule::Forward
        );
        assert_eq!(class_rule("CScriptActionNotAnywhere"), ClassRule::Unknown);
    }

    #[test]
    fn a_flag_condition_is_the_value_condition_with_four_arguments() {
        // SF2-SCRIPT-CMD-MAPFLAGISTRUE: CScriptConditionValue("", name, 1, 2).
        let kind = condition_kind(
            "CScriptConditionValue",
            &[Arg::str(""), Arg::str("mf_x"), Arg::Int(1), Arg::Int(2)],
        );
        match kind {
            Some(CondKind::Value {
                player,
                name,
                value,
                compare,
                other,
            }) => {
                assert_eq!(player, "");
                assert_eq!(name, "mf_x");
                assert_eq!(value, 1);
                assert_eq!(compare, Compare::Equal);
                assert!(other.is_none());
            }
            other => assert!(
                matches!(other, Some(CondKind::Value { .. })),
                "not a value condition"
            ),
        }
    }

    #[test]
    fn the_five_argument_value_condition_compares_with_a_variable() {
        let kind = condition_kind(
            "CScriptConditionValue",
            &[
                Arg::str(""),
                Arg::str("mv_a"),
                Arg::str(""),
                Arg::str("mv_b"),
                Arg::Int(0),
            ],
        );
        match kind {
            Some(CondKind::Value { other, compare, .. }) => {
                assert_eq!(other, Some((String::new(), "mv_b".to_string())));
                assert_eq!(compare, Compare::Greater);
            }
            other => assert!(
                matches!(other, Some(CondKind::Value { .. })),
                "not a value condition"
            ),
        }
    }

    #[test]
    fn the_interval_constructor_carries_the_step_count() {
        let main = Rc::new(RefCell::new(ScriptMain::new(1)));
        let c = build_condition("CScriptConditionUpdateInterval", vec![Arg::Int(20)], &main);
        let c = c.borrow();
        assert_eq!(c.interval, 20);
        assert_eq!(c.counter, 20);
        assert!(matches!(&*c.kind, CondKind::Interval));
    }

    #[test]
    fn an_unknown_condition_class_is_counted() {
        let main = Rc::new(RefCell::new(ScriptMain::new(1)));
        let _ = build_condition("CScriptConditionNothingKnowsThis", Vec::new(), &main);
        assert!(main
            .borrow()
            .stats
            .unknown
            .contains_key("CScriptConditionNothingKnowsThis"));
    }

    #[test]
    fn a_timer_action_takes_an_optional_player_second() {
        // SF2-SCRIPT-CMD-ENTITYTIMERSTART: MapTimerStart/EntityTimerStart pass one name,
        // AvatarTimerStart passes the player too (SF2-SCRIPT-VARS).
        match action_kind("CScriptActionTimeStampSet", &[Arg::str("mt_t")]) {
            Some(ActionKind::TimerStart { name, player }) => {
                assert_eq!(name, "mt_t");
                assert_eq!(player, "");
            }
            other => assert!(
                matches!(other, Some(ActionKind::TimerStart { .. })),
                "not a timer start"
            ),
        }
        match action_kind(
            "CScriptActionTimeStampSet",
            &[Arg::str("at_t"), Arg::str("default")],
        ) {
            Some(ActionKind::TimerStart { player, .. }) => assert_eq!(player, "default"),
            other => assert!(
                matches!(other, Some(ActionKind::TimerStart { .. })),
                "not a timer start"
            ),
        }
    }

    #[test]
    fn a_campaign_class_is_never_stubbed() {
        // The policy: every class a campaign builds is implemented or forwarded.
        for class in crate::classes::CAMPAIGN_CLASSES {
            assert_ne!(class_rule(class), ClassRule::Stub, "{class}");
        }
    }
}
