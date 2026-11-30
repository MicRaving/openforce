// SPDX-License-Identifier: GPL-3.0-or-later
//! `sfkit sfsf-port <file.cpp>` — the mechanical half of an SFSF example port
//! (`docs/spec/SFSF-COMPAT.md` B stage 4, `docs/SFSF-PORTING.md`).
//!
//! The tool translates only the **mechanical** part of a framework mod's C++: the
//! registration calls (`registerSpell`/`link*Handler`/`applySpellTag`/`registerBuilding`/
//! `linkBuildingJSON`) become a `SFSF.Spells.Register` / `SFSF.Buildings.Register` skeleton
//! with the handler names in place, and inside the bodies every recognised `xxxAPI->call(...)`
//! is rewritten by the mapping table while struct-field accesses (`spell->spell_job`,
//! `->params[0]`, `_this->`) get a `-- TODO` and an entry in the report. Handler bodies are
//! C++ with raw pointers; full automatic translation is not realistic, and the report says so.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/api/sf_registration_functions.h, src/api/sf_spell_functions.h,
// src/api/sf_toolbox_functions.h: the registration calls and the `xxxAPI->call` names its mapping
// table translates.

use std::collections::BTreeMap;
use std::path::Path;

use sf_core::error::{Error, ErrorKind, R};

/// The registration surface: (C++ call, what the twin writes into the `Register` table).
const HANDLERS: &[(&str, &str)] = &[
    ("registerSpell", "Spells.Register"),
    ("registerBuilding", "Buildings.Register"),
    ("linkTypeHandler", "on_type"),
    ("linkEffectHandler", "on_tick"),
    ("linkEndHandler", "on_end"),
    ("linkRefreshHandler", "on_refresh"),
    ("linkOnHitHandler", "on_hit"),
    ("linkDealDamageHandler", "on_damage"),
    ("linkEnchantChanceHandler", "enchant_chance"),
    ("linkSingleTargetAIHandler", "ai.single"),
    ("linkAOEAIHandler", "ai.aoe"),
    ("linkAvoidanceAIHandler", "ai.avoid"),
    ("linkBuildingDoneHandler", "on_done"),
    ("linkBuildingEntryHandler", "on_entry"),
    ("linkBuildingJSON", "json"),
    ("applySpellTag", "tag"),
    ("applyBuildingTag", "tag"),
];

/// The call surface: an `xxxAPI->call(` maps to the Lua family call (`SFSF-COMPAT` 1).
const CALLS: &[(&str, &str)] = &[
    ("spellAPI->setXData", "slot:SetX"),
    ("spellAPI->addToXData", "slot:AddX"),
    ("spellAPI->getXData", "slot:GetX"),
    ("spellAPI->setEffectDone", "slot:Done"),
    (
        "spellAPI->removeDLLNode",
        "-- slot release (the sim does it)",
    ),
    ("spellAPI->getResourceSpellData", "SFSF.Spell.Row"),
    (
        "spellAPI->getChanceToResistSpell",
        "SFSF.Spell.ResistChance",
    ),
    (
        "spellAPI->getTargetsRectangle",
        "-- area of the cast (Figures.InArea)",
    ),
    ("spellAPI->addVisualEffect", "-- visuals are not bound"),
    ("spellAPI->figureAggro", "slot:Aggro"),
    ("spellAPI->getRandom", "Events.Random"),
    ("spellAPI->getSpellLine", "SFSF.Spell.Row(...).line"),
    ("spellAPI->hasSpellTag", "SFSF.Toolbox.HasSpellTag"),
    (
        "spellAPI->checkCanApply",
        "-- refresh gate (the sim's refresh)",
    ),
    ("effectAPI->addEffect", "-- effect records are not bound"),
    (
        "effectAPI->setEffectXData",
        "-- effect records are not bound",
    ),
    ("effectAPI->tryEndEffect", "-- effect records are not bound"),
    ("toolboxAPI->dealDamage", "SFSF.Toolbox.DealDamage"),
    ("toolboxAPI->isTargetable", "SFSF.Toolbox.IsTargetable"),
    (
        "toolboxAPI->figuresCheckHostile",
        "SFSF.Toolbox.CheckHostile",
    ),
    (
        "toolboxAPI->figuresCheckFriendly",
        "-- relations (SFSF.Toolbox.CheckHostile)",
    ),
    (
        "toolboxAPI->figuresCheckNeutral",
        "-- relations (SFSF.Toolbox.CheckHostile)",
    ),
    ("toolboxAPI->hasSpellOnIt", "SFSF.Toolbox.HasSpellOnIt"),
    (
        "toolboxAPI->getSpellIndexOfType",
        "SFSF.Toolbox.GetSpellIndexOfType",
    ),
    ("toolboxAPI->removeSpellFromList", "SFSF.Toolbox.EndSpell"),
    (
        "toolboxAPI->addSpellToFigure",
        "SFSF.Toolbox.AddSpellToFigure",
    ),
    ("toolboxAPI->addUnit", "SFSF.Toolbox.SpawnUnit"),
    ("toolboxAPI->subMana", "SFSF.Toolbox.SubMana"),
    ("figureAPI->isAlive", "SFSF.Figure.IsAlive"),
    ("figureAPI->getCurrentHealth", "SFSF.Figure.Health"),
    (
        "figureAPI->getCurrentHealthPercent",
        "SFSF.Figure.HealthPercent",
    ),
    ("figureAPI->getCurrentMana", "SFSF.Figure.Mana"),
    ("figureAPI->getCurrentStat", "SFSF.Figure.Stat"),
    ("figureAPI->getPosition", "SFSF.Figure.Position"),
    ("figureAPI->addBonusMultToStatistic", "SFSF.Figure.AddArmor"),
    ("figureAPI->subMana", "SFSF.Toolbox.SubMana"),
    ("figureAPI->setJob", "-- job writes (the sim's jobs)"),
    ("figureAPI->setTask", "-- task writes (the sim's jobs)"),
    (
        "figureAPI->getTargetAction",
        "-- the blow kind (the phase payload's blow)",
    ),
    (
        "iteratorAPI->setupFigureIterator",
        "-- one SFSF.Figures.InArea call",
    ),
    (
        "iteratorAPI->iteratorSetArea",
        "-- one SFSF.Figures.InArea call",
    ),
    (
        "iteratorAPI->getNextFigure",
        "-- one SFSF.Figures.InArea call",
    ),
    (
        "iteratorAPI->disposeFigureIterator",
        "-- one SFSF.Figures.InArea call",
    ),
    ("buildingAPI->attachTowerUnit", "SFSF.Toolbox.SpawnUnit"),
    ("buildingAPI->setBuildingXData", "-- building scratch"),
    (
        "aiAPI->getTargetAction",
        "-- the blow kind (the phase payload's blow)",
    ),
];

/// The engine handle arguments a Lua family call does not take: (Lua call, how many leading
/// arguments to drop). Every `toolboxAPI->x(toolbox, ...)` passes the toolbox pointer first, and
/// the spell API passes the spell object and the slot index; the twin's families take the
/// remaining arguments (docs/SFSF-PORTING 3).
const DROP_ARGS: &[(&str, usize)] = &[
    ("SFSF.Toolbox.DealDamage", 1),
    ("SFSF.Toolbox.IsTargetable", 1),
    ("SFSF.Toolbox.CheckHostile", 1),
    ("SFSF.Toolbox.HasSpellOnIt", 1),
    ("SFSF.Toolbox.GetSpellIndexOfType", 1),
    ("SFSF.Toolbox.SubMana", 1),
    ("slot:SetX", 2),
    ("slot:AddX", 2),
    ("slot:GetX", 2),
    ("slot:Done", 2),
    ("SFSF.Spell.Row", 2),
];

/// Remove the first `drop` top-level arguments of every call to `name` in `line`. Argument
/// splitting honours nested parentheses and quoted strings, so a cast or a nested call in an
/// argument does not split the list.
fn drop_leading_args(line: &str, name: &str, drop: usize) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find(name) {
        let after = at + name.len();
        // The name must be the call itself, not a prefix of a longer identifier.
        let is_call = rest[after..].trim_start().starts_with('(');
        if !is_call {
            out.push_str(&rest[..after]);
            rest = &rest[after..];
            continue;
        }
        out.push_str(&rest[..after]);
        rest = &rest[after..];
        let Some(open) = rest.find('(') else {
            break;
        };
        out.push_str(&rest[..=open]);
        let args = &rest[open + 1..];
        // Find the matching close parenthesis, at nesting depth 0 and outside strings.
        let mut depth = 0usize;
        let mut quoted: Option<char> = None;
        let mut close = None;
        for (i, ch) in args.char_indices() {
            match quoted {
                Some(q) => {
                    if ch == q {
                        quoted = None;
                    }
                }
                None if ch == '"' || ch == '\'' => quoted = Some(ch),
                None => match ch {
                    '(' => depth += 1,
                    ')' if depth == 0 => {
                        close = Some(i);
                        break;
                    }
                    ')' => depth -= 1,
                    _ => {}
                },
            }
        }
        let Some(close) = close else {
            out.push_str(args);
            return out;
        };
        let inner = &args[..close];
        // Split at top-level commas and keep the arguments past `drop`.
        let mut segments: Vec<&str> = Vec::new();
        let mut start = 0usize;
        let mut depth = 0usize;
        let mut quoted: Option<char> = None;
        for (i, ch) in inner.char_indices() {
            match quoted {
                Some(q) => {
                    if ch == q {
                        quoted = None;
                    }
                }
                None if ch == '"' || ch == '\'' => quoted = Some(ch),
                None => match ch {
                    '(' => depth += 1,
                    ')' => depth = depth.saturating_sub(1),
                    ',' if depth == 0 => {
                        segments.push(inner[start..i].trim());
                        start = i + 1;
                    }
                    _ => {}
                },
            }
        }
        segments.push(inner[start..].trim());
        let kept: Vec<&str> = segments
            .iter()
            .skip(drop.min(segments.len()))
            .copied()
            .collect();
        out.push_str(&kept.join(", "));
        out.push(')');
        rest = &args[close + 1..];
    }
    out.push_str(rest);
    out
}

/// One mechanical finding: a rewritten call, a handler link, or a TODO.
struct Note {
    line: usize,
    kind: &'static str,
    text: String,
}

/// Port `file`: write `<stem>_twin.lua` (the skeleton) and `<stem>_port.json` (the report)
/// under `out`, and return a one-line summary. Both files are derived from the C++ alone.
pub fn run(file: &Path, out: &Path) -> R<String> {
    let source = std::fs::read(file).map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("cannot read {}: {e}", file.display()))
    })?;
    let text = String::from_utf8_lossy(&source).into_owned();
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("sfsf_mod")
        .to_string();

    let mut lines: Vec<String> = Vec::new();
    let mut notes: Vec<Note> = Vec::new();
    let mut registered: Vec<String> = Vec::new();
    let mut todo_count = 0usize;
    let mut rewrite_count = 0usize;

    lines.push("-- Mechanical port of an SFSF example mod (sfkit sfsf-port; see".to_string());
    lines.push(format!("-- docs/SFSF-PORTING.md). Source: {stem}.cpp."));
    lines.push(
        "-- The handler bodies below are SKELETONS: every `-- TODO` names a struct-field"
            .to_string(),
    );
    lines.push("-- access or an unbound family the port must finish by hand.".to_string());
    lines.push(String::new());
    lines.push("seen = \"\"".to_string());
    lines.push(String::new());

    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        // 1. registrations and handler links
        let mut handled = false;
        for (cpp, lua) in HANDLERS {
            if line.contains(cpp) {
                notes.push(Note {
                    line: index + 1,
                    kind: "handler",
                    text: format!("{cpp} -> {lua}"),
                });
                handled = true;
                if *cpp == "registerSpell" {
                    // registerSpell(242) -> the Register skeleton's head.
                    let arg = line
                        .split(|c: char| !c.is_ascii_digit())
                        .find(|s| !s.is_empty())
                        .unwrap_or("LINE");
                    registered.push(arg.to_string());
                    lines.push(format!("SFSF.Spells.Register({arg}, {{"));
                    lines.push(
                        "    -- TODO replace = 1 when the line has a vanilla handler".to_string(),
                    );
                } else if *cpp == "linkBuildingJSON" || *cpp == "registerBuilding" {
                    lines.push(format!("-- SFSF.Buildings.Register(...): {line}"));
                } else {
                    lines.push(format!(
                        "    {lua} = function(slot) -- TODO body of: {line}"
                    ));
                    lines.push("    end,".to_string());
                }
                break;
            }
        }
        if handled {
            continue;
        }
        // 2. API calls inside bodies
        let mut rewritten = line.to_string();
        for (cpp, lua) in CALLS {
            if rewritten.contains(cpp) {
                rewritten = rewritten.replace(cpp, lua);
                rewrite_count += 1;
                notes.push(Note {
                    line: index + 1,
                    kind: "call",
                    text: format!("{cpp} -> {lua}"),
                });
            }
        }
        // 2b. The engine handle arguments the family does not take (the toolbox pointer, the
        //     spell object and the slot index): dropped so the flags that follow stay in place.
        for (lua, drop) in DROP_ARGS {
            if rewritten.contains(lua) {
                rewritten = drop_leading_args(&rewritten, lua, *drop);
            }
        }
        // 3. struct-field accesses stay as TODOs
        let struct_access = rewritten.contains("_this->")
            || rewritten.contains("->params[")
            || rewritten.contains("params[")
            || rewritten.contains("->target")
            || rewritten.contains("->source")
            || rewritten.contains("active_spell_list")
            || rewritten.contains("CGdFigure")
            || rewritten.contains("ASI::");
        if struct_access {
            todo_count += 1;
            notes.push(Note {
                line: index + 1,
                kind: "todo",
                text: rewritten.trim_start_matches("-- ").to_string(),
            });
            lines.push(format!("-- TODO {rewritten}"));
            continue;
        }
        if rewritten.contains("SFSF.")
            || rewritten.contains("slot:")
            || rewritten.contains("Events.")
        {
            lines.push(format!("-- {rewritten}"));
            continue;
        }
        if line.starts_with("//") {
            lines.push(format!("--{}", &line[1..]));
        }
    }
    if !registered.is_empty() {
        lines.push("})".to_string());
    }

    let out_dir = out.to_path_buf();
    std::fs::create_dir_all(&out_dir).map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("cannot create {}: {e}", out_dir.display()))
    })?;
    let lua_path = out_dir.join(format!("{stem}_twin.lua"));
    let json_path = out_dir.join(format!("{stem}_port.json"));
    std::fs::write(&lua_path, format!("{}\n", lines.join("\n"))).map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("cannot write {}: {e}", lua_path.display()))
    })?;

    // The report: what was rewritten, what needs a hand.
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    for note in &notes {
        *by_kind.entry(note.kind).or_default() += 1;
    }
    let report = serde_json::json!({
        "source": file.display().to_string(),
        "registered_lines": registered,
        "rewritten_calls": rewrite_count,
        "handler_links": by_kind.get("handler").copied().unwrap_or(0),
        "todo_lines": todo_count,
        "notes": notes.iter().map(|n| serde_json::json!({
            "line": n.line, "kind": n.kind, "text": n.text,
        })).collect::<Vec<_>>(),
        "note": "handler bodies are skeletons; the TODO lines name the struct-field accesses \
                 and unbound families a hand port must finish (docs/SFSF-PORTING.md)",
    });
    std::fs::write(
        &json_path,
        serde_json::to_string_pretty(&report).unwrap_or_default() + "\n",
    )
    .map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("cannot write {}: {e}", json_path.display()))
    })?;

    Ok(format!(
        "{stem}: {} lines registered, {rewrite_count} calls rewritten, {todo_count} TODO lines; \
         wrote {} and {}",
        registered.len(),
        lua_path.display(),
        json_path.display()
    ))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn port(tag: &str, source: &str) -> (String, serde_json::Value) {
        let dir = std::env::temp_dir().join(format!("sfsf-port-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let stem = dir.join(format!("{tag}.cpp"));
        std::fs::write(&stem, source).unwrap();
        let out = dir.join("out");
        run(&stem, &out).unwrap();
        let lua = std::fs::read_to_string(out.join(format!("{tag}_twin.lua"))).unwrap();
        let json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(out.join(format!("{tag}_port.json"))).unwrap(),
        )
        .unwrap();
        (lua, json)
    }

    #[test]
    fn a_registration_becomes_a_register_skeleton_and_calls_are_rewritten() {
        let source = r#"
void InitModule() {
    auto spell = registrationAPI->registerSpell(242);
    registrationAPI->linkTypeHandler(spell, &type_handler);
    registrationAPI->linkEffectHandler(spell, 0xa8, &effect_handler);
}
void effect_handler(SF_CGdSpell *_this, uint16_t spell_index) {
    uint16_t target = spell->target.entity_index;
    spellAPI->setXData(_this, spell_index, SPELL_TICK_COUNT_AUX, 0);
    toolboxAPI->dealDamage(figtoolbox, source, target, params[0], 1, 0, 0);
    spellAPI->setEffectDone(_this, spell_index, 0);
}
"#;
        let (lua, report) = port("sample", source);
        assert!(lua.contains("SFSF.Spells.Register(242, {"), "{lua}");
        assert!(lua.contains("on_type = function(slot)"), "{lua}");
        assert!(lua.contains("on_tick = function(slot)"), "{lua}");
        assert!(
            lua.contains("slot:SetX(SPELL_TICK_COUNT_AUX, 0)"),
            "the spell object and the slot index are dropped: {lua}"
        );
        assert!(
            lua.contains("SFSF.Toolbox.DealDamage(source, target, params[0], 1, 0, 0)"),
            "the toolbox handle is dropped, every flag is kept: {lua}"
        );
        assert!(
            lua.contains("-- TODO"),
            "the params access stays a TODO: {lua}"
        );
        assert_eq!(report["registered_lines"], serde_json::json!(["242"]));
        assert_eq!(
            report["rewritten_calls"],
            serde_json::json!(3),
            "setXData, dealDamage, setEffectDone"
        );
        assert!(report["todo_lines"].as_u64().unwrap_or(0) >= 1);
    }

    #[test]
    fn the_handle_arguments_are_dropped_and_nested_arguments_kept() {
        // The toolbox handle goes, the six flags stay.
        assert_eq!(
            drop_leading_args(
                "SFSF.Toolbox.DealDamage(figtoolbox, source, target, damage, 1, 0, 0);",
                "SFSF.Toolbox.DealDamage",
                1
            ),
            "SFSF.Toolbox.DealDamage(source, target, damage, 1, 0, 0);"
        );
        // Nested parentheses and a quoted comma do not split an argument.
        assert_eq!(
            drop_leading_args("slot:SetX(rank(c, 1, 2), \"a, b\", 0)", "slot:SetX", 1),
            "slot:SetX(\"a, b\", 0)"
        );
        // A call with fewer arguments than the drop count keeps its tail (never panics).
        assert_eq!(
            drop_leading_args("slot:Done(_this)", "slot:Done", 2),
            "slot:Done()"
        );
    }

    #[test]
    fn building_and_tag_lines_land_in_the_report() {
        let source = r#"
auto b = registrationAPI->registerBuilding(222);
registrationAPI->linkBuildingJSON(b, "dwarf_tower_hammer");
registrationAPI->linkBuildingDoneHandler(b, &done_handler);
registrationAPI->applySpellTag(spell, SpellTag::AURA_SPELL);
"#;
        let (_lua, report) = port("tags", source);
        let kinds: Vec<&str> = report["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|n| n["kind"].as_str())
            .collect();
        assert!(kinds.contains(&"handler"), "{kinds:?}");
        assert_eq!(report["handler_links"], serde_json::json!(4));
    }
}
