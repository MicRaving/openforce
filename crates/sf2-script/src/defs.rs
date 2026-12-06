// SPDX-License-Identifier: GPL-3.0-or-later
//! The command table GDS ships as data.
//!
//! `InitScriptSystem` loads `base\script\gds\definitions\*.lua`, whose `DefineAction` and
//! `DefineCondition` records become the positional entries of `tActionConditionSpecs`
//! (`SF2-SCRIPT-BOOT`, `SF2-SCRIPT-PARAMS`). Each record names its engine class (`sFunction`)
//! and lists its `kt*Param` descriptors in constructor order, so the loaded Lua state *is*
//! the name → class → parameters table; nothing here is hand-written.
//!
//! The table is what the host uses to know which constructors to answer at all, and what the
//! lane's report counts commands and classes against (`SF2-SCRIPT-COVERAGE`).

use std::collections::BTreeMap;

use sf_lua::{State, Value};

use crate::arg::Arg;

/// What a definition record declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandKind {
    Action,
    Condition,
    Event,
    State,
}

/// The `sType` words the shipped `Define*` records carry (`GdsActionConditionSystem.lua` writes
/// `sType = "action"`/`"condition"`, `GdsStateSystem.lua`/`GdsEventSystem.lua` the other two).
const KIND_NAMES: &[(&str, CommandKind)] = &[
    ("action", CommandKind::Action),
    ("condition", CommandKind::Condition),
    ("event", CommandKind::Event),
    ("state", CommandKind::State),
];

impl CommandKind {
    fn from_name(name: &str) -> Option<CommandKind> {
        KIND_NAMES
            .iter()
            .find(|(word, _)| *word == name)
            .map(|(_, kind)| *kind)
    }
}

/// One positional parameter descriptor (`kt*Param`).
#[derive(Clone, Debug, Default)]
pub struct Param {
    pub name: String,
    pub ty: String,
    /// The value a `bConstant` parameter contributes, before any modifier.
    pub constant: Option<Arg>,
    /// The prefix a name must carry (`mf_`, `ef_`, `et_`): GDS checks it in DEBUG only, but
    /// it is what makes an entity name unique in the map store (`SF2-SCRIPT-VARS`).
    pub prefix: Option<String>,
    /// `sModifyPath`: the folder a file or map name is completed with, and `sModifyExtension` the
    /// extension (`GdsParamsMisc.lua`: `ktMapNameParam` `base/map/`, `ktAddon2MapNameParam`
    /// `addon2/map/`, `ktEffectFileParam` `base/gfx/effects/`). GDS's `CheckParams` prepends both
    /// when `bModifyValue` is set, so the constructor already receives the completed name
    /// (`SF2-SCRIPT-PARAMS`); the field is kept so the table says what a command carries.
    pub modify_path: Option<String>,
    /// `bAddEntityVarSuffix`: the record appends `(<TAG>)` to the name.
    pub entity_suffix: bool,
    pub required: bool,
}

/// One command: its script name, its engine class and the parameters it passes.
#[derive(Clone, Debug)]
pub struct Command {
    pub name: String,
    pub class: Option<String>,
    pub kind: CommandKind,
    pub category: String,
    /// `bLuaFunction`: the record's `sFunction` is a GDS Lua function, not a constructor.
    pub lua_function: bool,
    pub params: Vec<Param>,
}

/// Every command the loaded GDS library declares, plus the class → kind map the constructors
/// need.
#[derive(Clone, Debug, Default)]
pub struct CommandTable {
    pub commands: BTreeMap<String, Command>,
    /// Engine class → true for a condition record, false for an action record.
    pub classes: BTreeMap<String, bool>,
    /// `sNegated` names, mapped to the positive command they negate (`SF2-SCRIPT-NEGATION`).
    pub negated: BTreeMap<String, String>,
    pub actions: usize,
    pub conditions: usize,
    pub events: usize,
    pub states: usize,
}

impl CommandTable {
    /// Read the tables `GdsBase.lua` filled: `tActionConditionSpecs` (every command),
    /// `tEventSpecs` and `tStateSpecs` (the GDS constructs, for the totals).
    pub fn from_state(st: &State) -> CommandTable {
        let mut table = CommandTable::default();
        if let Value::Table(specs) = st.get_global("tActionConditionSpecs") {
            for entry in specs.borrow().array_slice() {
                let Value::Table(t) = entry else {
                    continue;
                };
                let spec = t.borrow();
                let name = string_field(&spec, "sName").unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                let class = string_field(&spec, "sFunction").filter(|c| !c.is_empty());
                let kind = string_field(&spec, "sType")
                    .and_then(|k| CommandKind::from_name(&k))
                    .unwrap_or(CommandKind::Action);
                let lua_function =
                    matches!(spec.raw_get(&Value::str("bLuaFunction")), Value::Bool(true));
                match kind {
                    CommandKind::Action => table.actions += 1,
                    CommandKind::Condition => table.conditions += 1,
                    CommandKind::Event => table.events += 1,
                    CommandKind::State => table.states += 1,
                }
                let mut params = Vec::new();
                for i in 1..=spec.array_len() {
                    let Value::Table(p) = spec.raw_get(&Value::Number(i as f64)) else {
                        continue;
                    };
                    let p = p.borrow();
                    params.push(Param {
                        name: string_field(&p, "sName").unwrap_or_default(),
                        ty: string_field(&p, "sType").unwrap_or_default(),
                        constant: constant_of(&p),
                        prefix: string_field(&p, "sRequiredPrefix"),
                        modify_path: string_field(&p, "sModifyPath"),
                        entity_suffix: matches!(
                            p.raw_get(&Value::str("bAddEntityVarSuffix")),
                            Value::Bool(true)
                        ),
                        required: matches!(p.raw_get(&Value::str("bRequired")), Value::Bool(true)),
                    });
                }
                if let Some(class) = &class {
                    if !lua_function {
                        table
                            .classes
                            .entry(class.clone())
                            .or_insert(kind == CommandKind::Condition);
                    }
                    if let Some(negated) = string_field(&spec, "sNegated") {
                        table.negated.insert(negated, name.clone());
                    }
                }
                table.commands.insert(
                    name.clone(),
                    Command {
                        name,
                        class,
                        kind,
                        category: string_field(&spec, "sCategory").unwrap_or_default(),
                        lua_function,
                        params,
                    },
                );
            }
        }
        if let Value::Table(specs) = st.get_global("tEventSpecs") {
            table.events = table
                .events
                .max(usize::try_from(specs.borrow().array_len()).unwrap_or(0));
        }
        if let Value::Table(specs) = st.get_global("tStateSpecs") {
            table.states = table
                .states
                .max(usize::try_from(specs.borrow().array_len()).unwrap_or(0));
        }
        table
    }

    /// The engine class a command name resolves to; a negated name resolves through its
    /// positive twin (`SF2-SCRIPT-NEGATION`).
    pub fn class_of(&self, name: &str) -> Option<&str> {
        if let Some(command) = self.commands.get(name) {
            return command.class.as_deref();
        }
        let positive = self.negated.get(name)?;
        self.commands.get(positive).and_then(|c| c.class.as_deref())
    }

    /// The number of distinct engine classes the table can build.
    pub fn class_count(&self) -> usize {
        self.classes.len()
    }
}

fn string_field(t: &sf_lua::Table, key: &str) -> Option<String> {
    match t.raw_get(&Value::str(key)) {
        Value::Str(s) => Some(String::from_utf8_lossy(&s).into_owned()),
        _ => None,
    }
}

fn constant_of(t: &sf_lua::Table) -> Option<Arg> {
    if !matches!(t.raw_get(&Value::str("bConstant")), Value::Bool(true)) {
        return None;
    }
    Some(crate::arg::arg_from_value(&t.raw_get(&Value::str("Value"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny Lua program that fills the two tables the way `DefineAction`/`DefineCondition`
    /// do, with a real `kt*Param` shape.
    const SOURCE: &str = r#"
tActionConditionSpecs = {}
tEventSpecs = {}
tStateSpecs = {}
ktPlayer = { Value = "", sName = "Player", sType = "string", bConstant = true }
ktName = { sName = "Name", sType = "string", bRequired = true, sRequiredPrefix = "mf_" }
tActionConditionSpecs[1] = {
  sName = "MapFlagSetTrue", sFunction = "CScriptActionValueModify", sType = "action",
  sCategory = "Map", ktPlayer, ktName, { Value = 1, sName = "Value", sType = "number", bConstant = true },
  { Value = 4, sName = "Operator", sType = "number", bConstant = true },
}
tActionConditionSpecs[2] = {
  sName = "FigurePathGoto", sFunction = "ActionFigurePathGoto", sType = "action",
  bLuaFunction = true,
}
"#;

    #[test]
    fn the_table_reads_names_classes_and_constructor_order() {
        // SF2-SCRIPT-PARAMS: the positional entries of the record are the constructor
        // arguments, in order.
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        sf_lua::stdlib50::overlay50(&mut st);
        let run = sf_lua::run50(&mut st, "defs", SOURCE.as_bytes());
        assert!(run.is_ok(), "the test source runs: {run:?}");
        let table = CommandTable::from_state(&st);
        assert_eq!(table.actions, 2);
        assert_eq!(
            table.class_count(),
            1,
            "only the real class is a constructor"
        );
        let class = table.class_of("MapFlagSetTrue").unwrap_or_default();
        assert_eq!(class, "CScriptActionValueModify");
        let command = table.commands.get("MapFlagSetTrue");
        let params = command.map(|c| c.params.as_slice()).unwrap_or_default();
        assert_eq!(params.len(), 4);
        assert_eq!(params.first().map(|p| p.name.as_str()), Some("Player"));
        assert_eq!(
            params
                .first()
                .and_then(|p| p.constant.as_ref())
                .map(Arg::describe),
            Some("\"\"".to_string())
        );
        assert_eq!(
            params.get(1).map(|p| p.prefix.as_deref()),
            Some(Some("mf_"))
        );
        assert!(matches!(
            command,
            Some(c) if !c.lua_function && c.category == "Map"
        ));
        let got = table.commands.get("FigurePathGoto");
        assert!(matches!(got, Some(c) if c.lua_function));
    }
}
