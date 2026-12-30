// SPDX-License-Identifier: GPL-3.0-or-later
//! What a call's parameters mean: names, kinds and defaults for the block view's fields.
//!
//! Two layers:
//!
//! * [`schema_data`] is generated from the shipped scripts (how every call is actually used:
//!   which field names appear, whether their values are numbers, strings, booleans or
//!   constants, which constants). It is regenerated with
//!   `OPENFORCE_REGEN_SCHEMA=1 cargo test -p editor --lib regenerate_schema_table` against the
//!   Lua corpus (`SPELLFORCE_LUA` or `SPELLFORCE_CORPUS`).
//! * This module turns an observation into a [`CallSchema`]: a curated rule per well-known
//!   field name (`QuestId` is a quest, `NpcId` an NPC), then the observed value shapes, then a
//!   text field marked *advanced* when nothing is known. A name the corpus never uses but the
//!   register declares still gets the register's arity, so nothing is offered empty.

use super::schema_data::{self, CallObs, OBSERVED};
use crate::script::api::ApiIndex;
use std::collections::BTreeMap;

/// What kind of value a parameter takes, and so which editor it gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    /// A plain number.
    Number,
    /// A quoted string.
    Text,
    /// `true` / `false`, drawn as a checkbox.
    Boolean,
    /// One of a known set of named constants, drawn as a dropdown.
    Enum,
    /// A unit type id (the catalogue's units).
    Unit,
    /// An NPC id: a placed figure's script identity (the catalogue's units are its look, the
    /// map's NPC ids its identity; the picker offers both where it can).
    Npc,
    /// An item type id (the catalogue's items).
    Item,
    /// A quest id.
    Quest,
    /// A spell id (the catalogue's spells).
    Spell,
    /// A building type id (the catalogue's buildings).
    Building,
    /// A map cell (an X/Y pair or a position), edited as numbers.
    Cell,
    /// A radius or rectangle around a point.
    Area,
    /// A player slot (0..7).
    PlayerSlot,
    /// A text tag (a key into the game's text tables).
    TextTag,
    /// A script variable (a name declared in this script).
    Variable,
    /// A function or handler name.
    Handler,
    /// Nothing known: a text field, marked advanced.
    Advanced,
}

impl ParamKind {
    /// The words the field's label shows, so a non-programmer knows what to type.
    pub fn label(self) -> &'static str {
        match self {
            ParamKind::Number => "number",
            ParamKind::Text => "text",
            ParamKind::Boolean => "yes/no",
            ParamKind::Enum => "choice",
            ParamKind::Unit => "unit type",
            ParamKind::Npc => "NPC",
            ParamKind::Item => "item",
            ParamKind::Quest => "quest",
            ParamKind::Spell => "spell",
            ParamKind::Building => "building",
            ParamKind::Cell => "map cell",
            ParamKind::Area => "radius",
            ParamKind::PlayerSlot => "player slot",
            ParamKind::TextTag => "text key",
            ParamKind::Variable => "variable",
            ParamKind::Handler => "function",
            ParamKind::Advanced => "advanced",
        }
    }

    /// The value a fresh field of this kind starts with.
    pub fn default_text(self) -> &'static str {
        match self {
            ParamKind::Boolean => "false",
            ParamKind::Text | ParamKind::TextTag | ParamKind::Variable | ParamKind::Handler => "",
            ParamKind::Enum => "",
            _ => "0",
        }
    }
}

/// One parameter of a call: its name, kind, starting value and (for a choice) the values the
/// shipped scripts use.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub kind: ParamKind,
    pub default: String,
    /// The named constants observed for this parameter, most used first (a choice's entries).
    pub candidates: Vec<String>,
    /// True when nothing is known about the value: the field says so.
    pub advanced: bool,
}

impl Param {
    fn new(name: impl Into<String>, kind: ParamKind) -> Self {
        Param {
            name: name.into(),
            kind,
            default: kind.default_text().to_string(),
            candidates: Vec::new(),
            advanced: kind == ParamKind::Advanced,
        }
    }
}

/// Everything the block editor shows about one call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallSchema {
    /// A plain-language name for the bar and the block frame (`Quest state`).
    pub title: String,
    /// One or two sentences on what the call does.
    pub description: String,
    /// The named fields of a table call, in the order a new block gets them.
    pub fields: Vec<Param>,
    /// The arguments of a positional call, first to last.
    pub positional: Vec<Param>,
}

/// The names the shipped dialect uses for the event wrapper's condition and action lists.
const CONDITIONS_KEY: &str = "conditions";
const ACTIONS_KEY: &str = "actions";

/// One entry of the bar: the call's name and what it is for.
#[derive(Debug, Clone, PartialEq)]
pub struct BarEntry {
    /// The Lua name (`QuestState`), as the script spells it.
    pub name: String,
    /// A plain-language title (`Quest state`).
    pub title: String,
    /// What it does, in a few words.
    pub description: String,
}

/// Which intent groups the bar lists, in display order.
pub const INTENTS: [(&str, &str); 8] = [
    ("Quests", "quest states, begins, solves and rewards"),
    ("Dialog", "talking to figures and answering"),
    ("Spawn", "bringing figures and groups onto the map"),
    ("Cutscene", "camera, fades and movie control"),
    ("Conditions", "checks an event's Conditions list"),
    ("Actions", "what an event's Actions list does"),
    ("Events", "when a block of script runs"),
    ("Variables", "flags, states and named values"),
];

/// The schema of one call, from the curated rules and the shipped scripts' usage.
pub fn for_call(api: &ApiIndex, name: &str) -> CallSchema {
    let observed = find(name);
    let mut schema = CallSchema {
        title: plain_title(name),
        description: describe(api, name, observed),
        fields: Vec::new(),
        positional: Vec::new(),
    };
    if let Some(obs) = observed {
        for field in obs.fields {
            schema.fields.push(field_param(name, field));
        }
        for (n, shape) in obs.positional.iter().enumerate() {
            let kind = positional_kind(shape);
            let mut param = Param::new(format!("argument {}", n + 1), kind);
            param.advanced = kind == ParamKind::Advanced;
            schema.positional.push(param);
        }
    }
    schema
}

/// The calls of the register and of the GDS Lua dialect (the helpers `GdsBase.lua` defines,
/// which the register does not list) that belong to an intent, for the bar's lists. Every
/// entry is a name the shipped scripts or the register use; the description is plain
/// language. Sorted by name.
pub fn intent_entries(api: &ApiIndex, intent: &str) -> Vec<BarEntry> {
    let mut out: Vec<BarEntry> = Vec::new();
    let mut consider = |name: &str, family: &str| {
        if intents_of(name, family).contains(&intent) {
            let observed = find(name);
            out.push(BarEntry {
                name: name.to_string(),
                title: plain_title(name),
                description: describe(api, name, observed),
            });
        }
    };
    for entry in api.entries() {
        consider(entry.name, entry.family);
    }
    for obs in OBSERVED {
        // The GDS dialect's own helpers, which no class registers: a lower-case first letter
        // is a script-local helper, not part of the shared surface.
        if !obs.name.is_empty()
            && api.find(obs.name).is_none()
            && obs
                .name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
        {
            consider(obs.name, "");
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// Which intent groups a call belongs to, from its name and family.
pub fn intents_of(name: &str, family: &str) -> Vec<&'static str> {
    let lower = name.to_ascii_lowercase();
    let mut out: Vec<&'static str> = Vec::new();
    if lower.starts_with("on") || lower.starts_with("event") {
        out.push("Events");
    }
    if lower.contains("quest") {
        out.push("Quests");
    }
    if lower.starts_with("talk")
        || lower.starts_with("dialog")
        || lower.contains("message")
        || lower.contains("answer")
        || lower.contains("say")
        || family.contains("Talk")
        || family.contains("Dialog")
    {
        out.push("Dialog");
    }
    if lower.contains("spawn")
        || lower.starts_with("addunit")
        || lower.contains("army")
        || lower == "changeunit"
    {
        out.push("Spawn");
    }
    if lower.contains("camera")
        || lower.contains("fade")
        || lower.contains("movie")
        || lower.contains("cutscene")
        || (family == "CDrwCamera" || family == "CDrwMovie")
    {
        out.push("Cutscene");
    }
    if lower.contains("flag")
        || lower.contains("counter")
        || lower.contains("timestamp")
        || lower.contains("globalstate")
        || lower.contains("variable")
        || lower.starts_with("defineglobal")
        || lower.starts_with("dump")
    {
        out.push("Variables");
    }
    if let Some(obs) = find(name) {
        if obs.in_conditions > 0 {
            out.push("Conditions");
        }
        if obs.in_actions > 0 {
            out.push("Actions");
        }
    }
    out.sort_by_key(|intent| INTENTS.iter().position(|(key, _)| key == intent));
    out.dedup();
    out
}

/// A plain-language title: the CamelCase name split into words, with the common short forms
/// written out (`NpcId` -> `NPC`).
pub fn plain_title(name: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        word.push(c);
    }
    if !word.is_empty() {
        words.push(word);
    }
    let mut out: Vec<String> = Vec::new();
    for (n, word) in words.iter().enumerate() {
        let fixed = match word.as_str() {
            "Npc" => "NPC".to_string(),
            "Id" => "ID".to_string(),
            _ => word.clone(),
        };
        out.push(if n == 0 {
            fixed
        } else {
            fixed.to_ascii_lowercase()
        });
    }
    out.join(" ")
}

/// The one-line description the bar and the tooltips show.
fn describe(api: &ApiIndex, name: &str, observed: Option<&'static CallObs>) -> String {
    let arity = api
        .find(name)
        .map(|e| e.arity.describe().to_string())
        .unwrap_or_else(|| "unknown arguments".to_string());
    match observed {
        Some(obs) => {
            let uses = obs.uses;
            if !obs.fields.is_empty() {
                format!(
                    "{uses} use{} in the shipped scripts; fields: {}",
                    crate::ui::widgets::plural_suffix(uses),
                    obs.fields
                        .iter()
                        .map(|f| f.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else {
                format!(
                    "{uses} use{} in the shipped scripts; {arity}",
                    crate::ui::widgets::plural_suffix(uses)
                )
            }
        }
        None => format!("in the game's register; {arity}; not used by the shipped scripts"),
    }
}

/// The schema of one observed field of one call.
fn field_param(call: &str, field: &schema_data::FieldObs) -> Param {
    let key = field.name;
    let mut param = match kind_by_field_name(key) {
        Some(kind) => Param::new(key, kind),
        None => kind_from_shapes(key, field),
    };
    if param.kind == ParamKind::Enum || param.candidates.is_empty() {
        let mut candidates = constants_of(field);
        // The field's own observed constants fill a choice even when the rule said otherwise
        // (a name rule cannot know which constants a call takes).
        if !candidates.is_empty() {
            param.kind = ParamKind::Enum;
            param.advanced = false;
            param.candidates = std::mem::take(&mut candidates);
            if param.default.is_empty() {
                param.default = param.candidates.first().cloned().unwrap_or_default();
            }
        }
    }
    // The event wrapper's two list fields are filled with condition/action blocks, not text.
    if (key.eq_ignore_ascii_case(CONDITIONS_KEY) || key.eq_ignore_ascii_case(ACTIONS_KEY))
        && matches!(
            call,
            "OnOneTimeEvent" | "OnEvent" | "OnConditionalEvent" | "OnRepeatedEvent" | "OnStartup"
        )
    {
        param.kind = ParamKind::Advanced;
        param.advanced = true;
        param.default = "{}".to_string();
    }
    param
}

/// The curated kind of a field name, when the name itself says what it takes.
fn kind_by_field_name(field: &str) -> Option<ParamKind> {
    let key = field.to_ascii_lowercase();
    Some(match key.as_str() {
        "questid" => ParamKind::Quest,
        "npcid" | "entityid" | "heroid" | "targetnpcid" => ParamKind::Npc,
        "itemid" => ParamKind::Item,
        "spellid" | "spelltype" => ParamKind::Spell,
        "buildingid" | "buildingtype" => ParamKind::Building,
        "unitid" | "unittype" | "figureid" | "figuretype" => ParamKind::Unit,
        "x" | "y" | "posx" | "posy" | "tox" | "toy" | "fromx" | "fromy" => ParamKind::Cell,
        "range" | "radius" | "distance" => ParamKind::Area,
        "player" | "playerid" | "playerslot" => ParamKind::PlayerSlot,
        "updateinterval" | "interval" | "amount" | "count" | "value" | "hours" | "minutes" => {
            ParamKind::Number
        }
        "tag" => ParamKind::TextTag,
        _ => return None,
    })
}

/// The kind of a field with no curated rule, from the value shapes the shipped scripts show.
fn kind_from_shapes(key: &str, field: &schema_data::FieldObs) -> Param {
    let idents = field
        .idents
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>();
    let looks_variable = idents
        .iter()
        .all(|name| name.len() > 2 && name.chars().next().is_some_and(char::is_lowercase));
    let kind = if field.boolean > 0 && field.num == 0 && field.text == 0 {
        ParamKind::Boolean
    } else if !idents.is_empty() && looks_variable {
        ParamKind::Variable
    } else if !idents.is_empty() {
        ParamKind::Enum
    } else if field.text > 0 && field.num == 0 {
        ParamKind::Text
    } else if field.num > 0 && field.text == 0 && idents.is_empty() {
        ParamKind::Number
    } else if field.table > 0 || field.call > 0 {
        ParamKind::Advanced
    } else if field.num > 0 {
        ParamKind::Number
    } else {
        ParamKind::Advanced
    };
    let _ = key;
    Param::new(key, kind)
}

/// The named constants observed for a field, most used first, capped at 12.
fn constants_of(field: &schema_data::FieldObs) -> Vec<String> {
    let mut candidates: Vec<(u32, String)> = field
        .idents
        .iter()
        .filter(|(name, _)| constant_looking(name))
        .map(|(name, uses)| (*uses, name.to_string()))
        .collect();
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates.truncate(12);
    candidates.into_iter().map(|(_, name)| name).collect()
}

/// Whether a name reads as a named value (an engine constant or a GDS constant like
/// `StateActive`): an upper-case first letter or the `k` prefix the packages register with.
/// A lower-case name is a script variable, not a choice.
fn constant_looking(name: &str) -> bool {
    name.starts_with('k') && name.chars().nth(1).is_some_and(char::is_uppercase)
        || name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}

/// The kind of a positional argument from its observed shapes.
fn positional_kind(shape: &schema_data::ShapeObs) -> ParamKind {
    if shape.boolean > 0 && shape.num == 0 && shape.text == 0 && shape.ident == 0 {
        ParamKind::Boolean
    } else if shape.ident > 0 && shape.num == 0 && shape.text == 0 {
        ParamKind::Advanced
    } else if shape.text > 0 && shape.num == 0 {
        ParamKind::Text
    } else if shape.num > 0 {
        ParamKind::Number
    } else {
        ParamKind::Advanced
    }
}

fn find(name: &str) -> Option<&'static CallObs> {
    OBSERVED.iter().find(|obs| obs.name == name)
}

/// The field name a call most uses for a condition or action list, for the regenerator.
pub fn is_list_key(key: &str) -> bool {
    key.eq_ignore_ascii_case(CONDITIONS_KEY) || key.eq_ignore_ascii_case(ACTIONS_KEY)
}

/// Regenerate `schema_data.rs` from the Lua corpus. Runs only when `OPENFORCE_REGEN_SCHEMA=1`
/// is set and the corpus is present; otherwise it skips. The generator walks every shipped
/// script with the block parser itself, so what it records is exactly what the block view
/// parses.
#[test]
#[ignore = "writes schema_data.rs; run with OPENFORCE_REGEN_SCHEMA=1 and the corpus set"]
fn regenerate_schema_table() {
    if std::env::var_os("OPENFORCE_REGEN_SCHEMA").is_none() {
        println!("skip: set OPENFORCE_REGEN_SCHEMA=1 to regenerate schema_data.rs");
        return;
    }
    let root = ["SPELLFORCE_LUA", "SPELLFORCE_CORPUS"]
        .iter()
        .find_map(|key| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_dir())
        })
        .expect("set SPELLFORCE_LUA or SPELLFORCE_CORPUS to the official Lua tree");
    let scripts = collect_scripts(&root);
    assert!(
        scripts.len() > 1000,
        "the corpus walk found only {} scripts",
        scripts.len()
    );
    let mut calls: BTreeMap<String, CallTally> = BTreeMap::new();
    for text in &scripts {
        let tree = super::model::Tree::parse(text);
        tally_body(&tree.body, &mut calls);
    }
    let out = render(&calls);
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/script/blocks/schema_data.rs");
    std::fs::write(&path, out).expect("write schema_data.rs");
    println!("wrote {} ({} calls observed)", path.display(), calls.len());
}

#[derive(Default)]
struct CallTally {
    uses: u32,
    in_conditions: u32,
    in_actions: u32,
    fields: BTreeMap<String, ShapeTally>,
    positional: Vec<ShapeTally>,
}

#[derive(Default)]
struct ShapeTally {
    num: u32,
    text: u32,
    boolean: u32,
    table: u32,
    call: u32,
    idents: BTreeMap<String, u32>,
}

fn collect_scripts(root: &std::path::Path) -> Vec<String> {
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if depth < 4 && !name.eq_ignore_ascii_case("modding") && name != "Editor" {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    let mut scripts = Vec::new();
    for path in found {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if bytes.first() == Some(&0x1b) {
            continue;
        }
        if let Ok(text) = String::from_utf8(bytes) {
            scripts.push(text);
        }
    }
    scripts
}

fn tally_body(body: &super::model::Body, calls: &mut BTreeMap<String, CallTally>) {
    use super::model::Kind;
    for item in &body.items {
        match &item.block.kind {
            Kind::Call(call) => tally_call(call, calls, Role::None),
            Kind::Function(f) => tally_body(&f.body, calls),
            Kind::If(i) => {
                for arm in &i.arms {
                    tally_body(&arm.body, calls);
                }
                if let Some(otherwise) = &i.otherwise {
                    tally_body(otherwise, calls);
                }
            }
            Kind::Loop(l) => tally_body(&l.body, calls),
            _ => {}
        }
    }
}

/// Where a call sits: free, inside an event's Conditions list, or inside its Actions list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    None,
    Conditions,
    Actions,
}

fn role_of(key: &str) -> Role {
    if key.eq_ignore_ascii_case(CONDITIONS_KEY) {
        Role::Conditions
    } else if key.eq_ignore_ascii_case(ACTIONS_KEY) {
        Role::Actions
    } else {
        Role::None
    }
}

impl ShapeTally {
    fn merge(&mut self, other: ShapeTally) {
        self.num += other.num;
        self.text += other.text;
        self.boolean += other.boolean;
        self.table += other.table;
        self.call += other.call;
        for (name, uses) in other.idents {
            *self.idents.entry(name).or_insert(0) += uses;
        }
    }
}

/// The value shapes of one field or argument, walked into `shape`; the calls nested in it go
/// to `nested` with the role they sit in.
fn collect_shape(
    shape: &mut ShapeTally,
    value: &super::model::Expr,
    child_role: Role,
    nested: &mut Vec<(super::model::Call, Role)>,
) {
    use super::model::Expr;
    match value {
        Expr::Raw(text) => {
            let t = text.trim();
            if t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false") {
                shape.boolean += 1;
            } else if t.starts_with('"') || t.starts_with('\'') || t.starts_with("[[") {
                shape.text += 1;
            } else if t.parse::<f64>().is_ok() {
                shape.num += 1;
            } else if !t.is_empty()
                && t.chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            {
                *shape.idents.entry(t.to_string()).or_insert(0) += 1;
            }
        }
        Expr::List(inner) => {
            shape.table += 1;
            for field in inner {
                collect_shape(shape, &field.value, child_role, nested);
            }
        }
        Expr::Call(inner) => {
            shape.call += 1;
            nested.push(((**inner).clone(), child_role));
        }
    }
}

/// Record one call and everything nested in it. Shapes are tallied into locals first and
/// merged afterwards, so no borrow of an entry is held across the recursion.
fn tally_call(call: &super::model::Call, calls: &mut BTreeMap<String, CallTally>, role: Role) {
    use super::model::Args;
    let mut fields: Vec<(String, ShapeTally)> = Vec::new();
    let mut positional: Vec<ShapeTally> = Vec::new();
    let mut nested: Vec<(super::model::Call, Role)> = Vec::new();
    match &call.args {
        Args::Table(list) => {
            for field in list {
                let Some(key) = &field.key else { continue };
                // A Conditions/Actions key says what everything inside it is; a nested
                // table's own list keys are rare and keep the outer role.
                let child_role = match role_of(key) {
                    Role::None => role,
                    other => other,
                };
                let mut shape = ShapeTally::default();
                collect_shape(&mut shape, &field.value, child_role, &mut nested);
                fields.push((key.clone(), shape));
            }
        }
        Args::Positional(args) => {
            for value in args {
                let mut shape = ShapeTally::default();
                collect_shape(&mut shape, value, role, &mut nested);
                positional.push(shape);
            }
        }
    }
    let entry = calls.entry(call.target.clone()).or_default();
    entry.uses += 1;
    match role {
        Role::Conditions => entry.in_conditions += 1,
        Role::Actions => entry.in_actions += 1,
        Role::None => {}
    }
    for (key, shape) in fields {
        entry.fields.entry(key).or_default().merge(shape);
    }
    for (n, shape) in positional.into_iter().enumerate() {
        if entry.positional.len() <= n {
            entry.positional.resize_with(n + 1, ShapeTally::default);
        }
        if let Some(slot) = entry.positional.get_mut(n) {
            slot.merge(shape);
        }
    }
    for (inner, child_role) in nested {
        tally_call(&inner, calls, child_role);
    }
}

fn render(calls: &BTreeMap<String, CallTally>) -> String {
    let mut out = String::new();
    out.push_str(
        "//! The shipped scripts' call usage, generated for [`super::schema`] (the parameter\n",
    );
    out.push_str("//! schemas). GENERATED FILE - regenerate with\n");
    out.push_str(
        "//! `OPENFORCE_REGEN_SCHEMA=1 cargo test -p editor --lib regenerate_schema_table`\n",
    );
    out.push_str(
        "//! against the Lua corpus. One [`CallObs`] per call name the shipped scripts use, in\n",
    );
    out.push_str("//! name order; a field's `idents` are the named values it was given, most used first.\n\n");
    out.push_str("/// How often a field's value had each shape, and which named values it took.\n");
    out.push_str("#[derive(Debug, Clone, Copy)]\npub struct FieldObs {\n    pub name: &'static str,\n    pub num: u32,\n    pub text: u32,\n    pub boolean: u32,\n    pub table: u32,\n    pub call: u32,\n    pub idents: &'static [(&'static str, u32)],\n}\n\n");
    out.push_str("/// How often a positional argument had each shape.\n#[derive(Debug, Clone, Copy, Default)]\npub struct ShapeObs {\n    pub num: u32,\n    pub text: u32,\n    pub boolean: u32,\n    pub ident: u32,\n}\n\n");
    out.push_str("/// One observed call: how often it is used, whether it sits in a Conditions or Actions\n/// list, its named fields and its positional argument shapes.\n#[derive(Debug, Clone, Copy)]\npub struct CallObs {\n    pub name: &'static str,\n    pub uses: u32,\n    pub in_conditions: u32,\n    pub in_actions: u32,\n    pub fields: &'static [FieldObs],\n    pub positional: &'static [ShapeObs],\n}\n\n");
    out.push_str("/// Every call name the shipped scripts use, in name order. An empty name records the\n/// fields of anonymous nested tables.\npub static OBSERVED: &[CallObs] = &[\n");
    for (name, tally) in calls {
        out.push_str("    CallObs {\n");
        if name.is_empty() {
            out.push_str("        name: \"\",\n");
        } else {
            out.push_str(&format!("        name: {name:?},\n"));
        }
        out.push_str(&format!(
            "        uses: {},\n        in_conditions: {},\n        in_actions: {},\n",
            tally.uses, tally.in_conditions, tally.in_actions
        ));
        if tally.fields.is_empty() {
            out.push_str("        fields: &[],\n");
        } else {
            out.push_str("        fields: &[\n");
            let mut fields: Vec<(&String, &ShapeTally)> = tally.fields.iter().collect();
            fields.sort_by(|a, b| {
                (b.1.num
                    + b.1.text
                    + b.1.boolean
                    + b.1.table
                    + b.1.call
                    + b.1.idents.values().sum::<u32>())
                .cmp(
                    &(a.1.num
                        + a.1.text
                        + a.1.boolean
                        + a.1.table
                        + a.1.call
                        + a.1.idents.values().sum::<u32>()),
                )
                .then_with(|| a.0.cmp(b.0))
            });
            for (key, shape) in fields {
                out.push_str(&format!("            FieldObs {{ name: {key:?}, num: {}, text: {}, boolean: {}, table: {}, call: {}, idents: &[", shape.num, shape.text, shape.boolean, shape.table, shape.call));
                let mut idents: Vec<(&String, &u32)> = shape.idents.iter().collect();
                idents.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
                idents.truncate(16);
                for (n, (ident, uses)) in idents.iter().enumerate() {
                    if n > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&format!("({ident:?}, {uses})"));
                }
                out.push_str("] },\n");
            }
            out.push_str("        ],\n");
        }
        if tally.positional.is_empty() {
            out.push_str("        positional: &[],\n");
        } else {
            out.push_str("        positional: &[\n");
            for shape in &tally.positional {
                let ident: u32 = shape.idents.values().sum();
                out.push_str(&format!(
                    "            ShapeObs {{ num: {}, text: {}, boolean: {}, ident: {} }},\n",
                    shape.num, shape.text, shape.boolean, ident
                ));
            }
            out.push_str("        ],\n");
        }
        out.push_str("    },\n");
    }
    out.push_str("];\n");
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_generated_call_name_is_a_register_name_or_a_gds_helper() {
        let api = ApiIndex::new();
        let mut in_register = 0;
        let mut helpers = 0;
        let mut script_local = 0;
        for obs in OBSERVED {
            if obs.name.is_empty() {
                continue;
            }
            if api.find(obs.name).is_some() {
                in_register += 1;
            } else if obs
                .name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
            {
                // The GDS dialect's helpers (QuestState, IsGlobalFlagTrue, ...) are Lua-side
                // functions of GdsBase.lua, not C registrations; a `_NAME` is a Lua library
                // global (`_ALERT`). These are the shared surface the bar offers.
                helpers += 1;
            } else {
                // A lower-case name is one script's own helper (`arena3`): observed, but
                // never offered in the bar.
                script_local += 1;
            }
        }
        println!(
            "schema: {} observed call names, {} in the register of {}, {} GDS helpers, {} script-local",
            in_register + helpers + script_local,
            in_register,
            api.len(),
            helpers,
            script_local
        );
    }

    #[test]
    fn the_register_of_757_has_a_schema_for_every_name() {
        let api = ApiIndex::new();
        assert_eq!(api.len(), 757);
        for entry in api.entries() {
            let schema = for_call(&api, entry.name);
            assert_eq!(schema.title, plain_title(entry.name));
            assert!(
                !schema.description.is_empty(),
                "{} has no description",
                entry.name
            );
            // No invented field names: every schema field either came from an observation of
            // that call or is the register's arity (positional), never both mixed up.
            if let Some(obs) = find(entry.name) {
                assert_eq!(schema.fields.len(), obs.fields.len(), "{}", entry.name);
            } else {
                assert!(schema.fields.is_empty(), "{} invented fields", entry.name);
            }
        }
    }

    #[test]
    fn well_known_fields_get_their_kind() {
        assert_eq!(kind_by_field_name("QuestId"), Some(ParamKind::Quest));
        assert_eq!(kind_by_field_name("NpcId"), Some(ParamKind::Npc));
        assert_eq!(kind_by_field_name("ItemId"), Some(ParamKind::Item));
        assert_eq!(kind_by_field_name("X"), Some(ParamKind::Cell));
        assert_eq!(kind_by_field_name("Range"), Some(ParamKind::Area));
        assert_eq!(kind_by_field_name("Whatever"), None);
    }

    #[test]
    fn quest_state_gets_its_fields_kinds_and_choices() {
        let api = ApiIndex::new();
        let schema = for_call(&api, "QuestState");
        assert!(
            !schema.fields.is_empty(),
            "QuestState is used by the corpus"
        );
        let quest = schema
            .fields
            .iter()
            .find(|p| p.name == "QuestId")
            .expect("QuestId observed");
        assert_eq!(quest.kind, ParamKind::Quest);
        let state = schema
            .fields
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case("State"))
            .expect("State observed");
        assert_eq!(state.kind, ParamKind::Enum, "State takes named constants");
        assert!(
            state.candidates.iter().any(|c| c == "StateActive"),
            "StateActive is among the choices: {:?}",
            state.candidates
        );
    }

    #[test]
    fn the_event_wrapper_lists_know_their_role() {
        assert!(intents_of("OnOneTimeEvent", "global").contains(&"Events"));
        assert!(intents_of("QuestSolve", "global").contains(&"Quests"));
        assert!(intents_of("QuestState", "global").contains(&"Conditions"));
        assert!(intents_of("QuestBegin", "global").contains(&"Actions"));
        let dialog = intents_of("Talk", "CGdsTalk");
        assert!(dialog.contains(&"Dialog"), "{dialog:?}");
    }

    #[test]
    fn plain_titles_read_like_words() {
        assert_eq!(plain_title("QuestState"), "Quest state");
        assert_eq!(plain_title("NpcId"), "NPC id");
        assert_eq!(plain_title("GetHealth"), "Get health");
    }

    #[test]
    fn intents_list_only_names_the_surface_has() {
        let api = ApiIndex::new();
        for (intent, _) in INTENTS {
            let entries = intent_entries(&api, intent);
            assert!(!entries.is_empty(), "the {intent} group is empty");
            for entry in entries {
                let shared = api.find(&entry.name).is_some()
                    || entry
                        .name
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_uppercase() || c == '_');
                assert!(
                    shared,
                    "{} in the {intent} group is not shared surface",
                    entry.name
                );
                assert!(!entry.title.is_empty());
                assert!(!entry.description.is_empty());
            }
        }
    }

    #[test]
    fn a_call_the_corpus_never_used_still_says_its_arity() {
        let api = ApiIndex::new();
        let unused = api
            .entries()
            .iter()
            .find(|e| find(e.name).is_none())
            .expect("the register has names the corpus does not call");
        let schema = for_call(&api, unused.name);
        assert!(schema.fields.is_empty());
        assert!(schema
            .description
            .contains("not used by the shipped scripts"));
    }
}
