// SPDX-License-Identifier: GPL-3.0-or-later
//! One new-faction command: copy a complete race kit or start a blank identity (UX-10).
//!
//! The copy is planned in a fresh [`DocEdits`] set and merged once, so a refusal leaves the
//! document untouched and Undo removes the whole faction. Fixed-size CFF rows are ordinary text
//! overlays. Variable-length outline records are returned separately because the shared text
//! overlay deliberately refuses chunks 2030/2057 (`docs/MODS.md` 3a).

use crate::dbedit::model::{DocEdits, FieldEdits, TableDoc};
use crate::faction::model::{
    AiProfile, Faction, BUILDINGS, BUILDING_COSTS, BUILDING_EXTENSION, BUILDING_OUTLINES,
    CREATURES, CREATURE_SKILLS, CREATURE_SPELLS, DESCRIPTIONS, ITEMS, ITEM_UI, OBJECTS,
    OBJECT_OUTLINES, RACES, RACE_EXTENSION, RELATIONS, TEXT, UNITS, UNIT_BUILDINGS, UNIT_COSTS,
    UNIT_EQUIPMENT, UNIT_EXTENSION, UNIT_LOOT, UNIT_SPELLS, UPGRADES, UPGRADE_EXTENSION,
};
use crate::faction::rules::{Checklist, RuleSet};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// What the one command starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactionTemplate {
    /// Copy every row of an existing race to fresh ids.
    Copy(u8),
    /// The minimal kit: a small headquarters, one worker rune with its creature and three starter
    /// buildings, all copied from the template race to fresh ids (EDT-04,
    /// EDITOR-FACTION-10). Before round 25 "blank" wrote only an identity.
    Blank,
}

/// What a copy takes along besides the identity, the buildings, the worker rune, the monument,
/// the headquarters and the names (EDT-04's Kit step; the mockup's three toggles).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KitOptions {
    /// Copy the army units (2024) and their creatures (2005).
    pub units: bool,
    /// Copy the research (2036) the copied buildings host.
    pub research: bool,
    /// Copy the relations (2023); off writes neutral cells instead.
    pub relations: bool,
}

impl Default for KitOptions {
    fn default() -> Self {
        Self {
            units: true,
            research: true,
            relations: true,
        }
    }
}

/// The wizard's backend request. UX-11 collects these fields in four visual steps without
/// changing the creation path.
#[derive(Clone, Debug, PartialEq)]
pub struct CreateFaction {
    pub template: FactionTemplate,
    pub name: String,
    /// The created faction's AI profile, `None` for Automatic. A copied race keeps no copy of its
    /// source's profile: Automatic derives from its own kit (AI-02-40, D2).
    pub ai: Option<AiProfile>,
    /// The project mod folder, so copying a mod faction also copies its shadowing Lua art rows.
    pub mod_dir: Option<PathBuf>,
    /// What a copy takes along (ignored by [`FactionTemplate::Blank`], which is always minimal).
    pub kit: KitOptions,
}

impl CreateFaction {
    /// A request with the default kit (every copy option on): the command line's and the tests'
    /// short form.
    pub fn new(
        template: FactionTemplate,
        name: impl Into<String>,
        mod_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            template,
            name: name.into(),
            ai: None,
            mod_dir,
            kit: KitOptions::default(),
        }
    }
}

/// What the creation will write, computed by the real creation path on a preview document: the
/// wizard's Review step shows it, and the Create command then runs the same allocation
/// (EDITOR-FACTION-11).
#[derive(Clone, Debug, PartialEq)]
pub struct FactionPreview {
    pub race: u8,
    pub report: NewFactionReport,
    pub checklist: Checklist,
}

/// One raw variable-length outline record: `(chunk, old key, new key, bytes)`.
pub type OutlineRow = (u16, u16, u16, Vec<u8>);

/// Every id pair the copy allocated, for the review step and the panel's report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewFactionReport {
    pub source: Option<u8>,
    pub race: u16,
    pub faction: u16,
    pub rune_race: u8,
    pub source_monument: Option<u16>,
    pub monument: Option<u16>,
    pub buildings: Vec<(u16, u16)>,
    pub units: Vec<(u16, u16)>,
    pub creatures: Vec<(u16, u16)>,
    pub items: Vec<(u16, u16)>,
    pub upgrades: Vec<(u16, u16)>,
    pub texts: Vec<(u16, u16)>,
    pub descriptions: Vec<(u16, u16)>,
    pub relation_cells: usize,
    /// Raw variable-length records the text overlay cannot carry: `(chunk, old key, new key,
    /// record bytes)`. A future binary-artifact writer owns these; the RTS loaders used by the
    /// acceptance test do not need them to produce a worker.
    pub outline_rows: Vec<OutlineRow>,
    pub warnings: Vec<String>,
}

/// A created faction, its effective model and its live checklist.
#[derive(Clone, Debug, PartialEq)]
pub struct CreatedFaction {
    pub faction: Faction,
    pub report: NewFactionReport,
    pub checklist: Checklist,
    pub artifacts: crate::faction::artifacts::ScriptArtifacts,
}

/// The plan the creation will commit: built and validated, not merged.
struct PlannedFaction {
    edits: DocEdits,
    report: NewFactionReport,
    race: u8,
    faction: Faction,
    checklist: Checklist,
    artifacts: crate::faction::artifacts::ScriptArtifacts,
    step_name: String,
}

/// Build and validate the whole creation on a preview document, without touching `doc`.
fn plan_faction_now(doc: &TableDoc, request: &CreateFaction) -> Result<PlannedFaction, String> {
    let name = request.name.trim();
    if name.is_empty() {
        return Err("a faction name is required".to_string());
    }
    let mut builder = Builder::new(doc);
    let source = match request.template {
        FactionTemplate::Copy(source) => Some(source),
        FactionTemplate::Blank => None,
    };
    if let Some(source) = source {
        builder.copy(source, name, request.kit)?;
    } else {
        builder.blank(name)?;
    }
    if !builder.report.outline_rows.is_empty() {
        // The footprints are written as the loader's `outline_sets` overlays on Save
        // (`ScriptArtifacts`), so a copied building keeps the source's footprint.
        builder.report.warnings.push(format!(
            "Save also writes {} ground outline(s) of the copied buildings",
            builder.report.outline_rows.len()
        ));
    }
    let mut artifacts = crate::faction::artifacts::ScriptArtifacts::capture(
        doc,
        &builder.report,
        request.mod_dir.as_deref(),
    );
    builder.report.warnings.append(&mut artifacts.warnings);
    let edits = builder.edits;
    // Validate the whole plan against the real schema before touching the document.
    let mut preview = TableDoc::new(doc.baseline().clone());
    preview
        .merge_doc_edits(&edits)
        .map_err(|error| error.to_string())?;
    let race = u8::try_from(builder.report.race)
        .map_err(|_| "the allocated race id is not a byte".to_string())?;
    let mut faction = Faction::load(&preview, race)?;
    faction.source_race = source;
    faction.ai = request.ai.clone();
    let checklist = RuleSet::default_rules().evaluate(&faction, &preview);
    let report = builder.report;
    let step_name = match source {
        Some(race) => format!("new faction {name} (copied from race {race})"),
        None => format!("new faction {name} (blank kit)"),
    };
    Ok(PlannedFaction {
        edits,
        report,
        race,
        faction,
        checklist,
        artifacts,
        step_name,
    })
}

/// What the creation will write, for the wizard's Review step (no document change).
pub fn plan_faction(doc: &TableDoc, request: CreateFaction) -> Result<FactionPreview, String> {
    let planned = plan_faction_now(doc, &request)?;
    Ok(FactionPreview {
        race: planned.race,
        report: planned.report,
        checklist: planned.checklist,
    })
}

/// The single command that replaces both old "new faction" paths.
pub fn create_faction(
    doc: &mut TableDoc,
    request: CreateFaction,
) -> Result<CreatedFaction, String> {
    let planned = plan_faction_now(doc, &request)?;
    let PlannedFaction {
        edits,
        report,
        faction,
        checklist,
        artifacts,
        step_name,
        ..
    } = planned;
    doc.as_step(
        crate::ui::history::Step::new(crate::ui::history::Owner::Faction, step_name),
        |doc| doc.merge_doc_edits(&edits),
    )
    .map_err(|error| error.to_string())?;
    Ok(CreatedFaction {
        faction,
        report,
        checklist,
        artifacts,
    })
}

/// One building added to a race from the game's library (drag-to-add, EDT-04).
#[derive(Clone, Debug)]
pub struct AddedBuilding {
    pub building: u16,
    pub step: String,
    /// What the copy could not take (a missing Lua model row, a missing footprint).
    pub warnings: Vec<String>,
    /// The model rows and footprint the copy needs on Save (the same sink the wizard's copy
    /// uses; the shell absorbs it into the document's faction artifacts).
    pub artifacts: crate::faction::artifacts::ScriptArtifacts,
}

/// One unit added to a race's roster from the game's library (drag-to-add, EDT-04).
#[derive(Clone, Debug)]
pub struct AddedUnit {
    pub unit: u16,
    pub creature: u16,
    /// The monument plan row that puts the unit on the roster, when one could be copied.
    pub plan: Option<u16>,
    pub step: String,
}

/// Copy one shipped building into `race` as a new row of its build tree: 2029 with its costs,
/// its footprint and its engine role, `requires` as the prerequisite (`None` = a start root).
/// One History step; a refusal changes nothing (EDITOR-FACTION-12).
pub fn add_building_from(
    doc: &mut TableDoc,
    race: u8,
    source: u16,
    requires: Option<u16>,
    mod_dir: Option<&std::path::Path>,
) -> Result<AddedBuilding, String> {
    if !doc.row_exists(BUILDINGS, i64::from(source)) {
        return Err(format!("there is no building {source} to add"));
    }
    if let Some(requires) = requires {
        if u8_field(doc, BUILDINGS, i64::from(requires), "RaceID") != race {
            return Err(format!(
                "building {requires} is not a building of race {race}"
            ));
        }
    }
    let mut builder = Builder::new(doc);
    let new = builder.copy_one_building(source, race, requires.unwrap_or(0))?;
    let edits = builder.edits;
    // The preview is the document as it stands plus this step (the race may itself be a project
    // addition), so the schema check sees the real rows.
    let mut preview = TableDoc::new(doc.baseline().clone());
    preview
        .merge_doc_edits(doc.doc_edits())
        .map_err(|error| error.to_string())?;
    preview
        .merge_doc_edits(&edits)
        .map_err(|error| error.to_string())?;
    let mut artifacts =
        crate::faction::artifacts::ScriptArtifacts::capture(doc, &builder.report, mod_dir);
    let mut warnings = builder.report.warnings;
    warnings.append(&mut artifacts.warnings);
    let name = doc.display_name(BUILDINGS, i64::from(source));
    let step = format!(
        "race {race}: added {} (#{new})",
        if name.trim().is_empty() {
            format!("#{source}")
        } else {
            name.trim().to_string()
        }
    );
    doc.as_step(
        crate::ui::history::Step::new(crate::ui::history::Owner::Faction, step.clone()),
        |doc| doc.merge_doc_edits(&edits),
    )
    .map_err(|error| error.to_string())?;
    Ok(AddedBuilding {
        building: new,
        step,
        warnings,
        artifacts,
    })
}

/// Copy one shipped unit into `race`: its creature takes the race, the unit gets a fresh row, its
/// costs, equipment, spells and loot, its engine unit, and a monument plan row when the game has
/// one to shape it from. One History step (EDITOR-FACTION-12).
pub fn add_unit_from(
    doc: &mut TableDoc,
    race: u8,
    source: u16,
    _mod_dir: Option<&std::path::Path>,
) -> Result<AddedUnit, String> {
    if !doc.row_exists(UNITS, i64::from(source)) {
        return Err(format!("there is no unit {source} to add"));
    }
    let model = Faction::load(doc, race)?;
    if model.rune_race == 0 {
        return Err(format!(
            "race {race} has no rune race, so a unit plan cannot name it"
        ));
    }
    let mut builder = Builder::new(doc);
    let old_creature = u16_field(doc, UNITS, i64::from(source), "CreoID");
    let creature = if old_creature != 0 {
        builder.copy_creature(old_creature, race)?
    } else {
        0
    };
    let new = builder.allocate(UNITS, u16::MAX, true)?;
    let new = u16::try_from(new).map_err(|_| "the new unit id is not a u16".to_string())?;
    builder.unit_map.insert(source, new);
    builder.report.units.push((source, new));
    let new_creature = (creature != 0).then_some(creature);
    builder.copy_row(
        UNITS,
        i64::from(source),
        i64::from(new),
        |field, value| match field {
            "CreoID" => new_creature.map(|creature| Value::from(i64::from(creature))),
            _ => integer(value),
        },
        &["StringID"],
        &[],
        Some(" (copy)"),
    )?;
    let building_map = builder.building_map.clone();
    builder.copy_set(
        UNIT_BUILDINGS,
        i64::from(source),
        i64::from(new),
        "UnitID",
        |field, value| {
            if field == "BuildingID" {
                integer(value).map(|value| {
                    let old = value
                        .as_i64()
                        .and_then(|id| u16::try_from(id).ok())
                        .unwrap_or(0);
                    Value::from(i64::from(building_map.get(&old).copied().unwrap_or(old)))
                })
            } else {
                integer(value)
            }
        },
    )?;
    for chunk in [UNIT_COSTS, UNIT_EQUIPMENT, UNIT_SPELLS, UNIT_LOOT] {
        builder.copy_set(
            chunk,
            i64::from(source),
            i64::from(new),
            "UnitID",
            |_field, value| integer(value),
        )?;
    }
    let engine = builder.engine_unit_of(source);
    builder.edits.rows.insert(
        (UNIT_EXTENSION, i64::from(new)),
        FieldEdits::from([
            ("UnitID".to_string(), Value::from(i64::from(new))),
            ("Race".to_string(), Value::from(i64::from(race))),
            ("EngineUnit".to_string(), Value::from(i64::from(engine))),
        ]),
    );
    // The monument plan row: copy the one the source unit has in any race, else the race's own
    // first roster plan, else write the fields the roster vote reads.
    let plan_template = doc
        .keys(ITEMS)
        .into_iter()
        .filter(|key| matches!(u8_field(doc, ITEMS, *key, "ItemType1"), 6 | 8))
        .find(|key| u16_field(doc, ITEMS, *key, "UnitID") == source)
        .or_else(|| {
            doc.keys(ITEMS)
                .into_iter()
                .filter(|key| matches!(u8_field(doc, ITEMS, *key, "ItemType1"), 6 | 8))
                .find(|key| {
                    u16_field(doc, ITEMS, *key, "UnitID") != 0
                        && doc.row_exists(UNITS, i64::from(u16_field(doc, ITEMS, *key, "UnitID")))
                })
        });
    let plan = match plan_template.and_then(|key| u16::try_from(key).ok()) {
        Some(template) => {
            let plan = builder.copy_item(template, model.rune_race)?;
            // Whatever unit the template named, the plan names the unit this call copied.
            builder.set_new_field(
                ITEMS,
                i64::from(plan),
                "UnitID",
                Value::from(i64::from(new)),
            )?;
            Some(plan)
        }
        None => {
            let key = builder.allocate(ITEMS, u16::MAX, true)?;
            let key =
                u16::try_from(key).map_err(|_| "the new plan item id is not a u16".to_string())?;
            let mut row = FieldEdits::new();
            for field in doc.fields(ITEMS) {
                let value = match field.name {
                    "ItemID" => Value::from(i64::from(key)),
                    "ItemType1" => Value::from(6),
                    "ItemType2" => Value::from(i64::from(model.rune_race)),
                    "UnitID" => Value::from(i64::from(new)),
                    _ => crate::dbedit::model::default_value(field.kind),
                };
                row.insert(field.name.to_string(), value);
            }
            builder.edits.rows.insert((ITEMS, i64::from(key)), row);
            builder.report.items.push((0, key));
            Some(key)
        }
    };
    let edits = builder.edits;
    let mut preview = TableDoc::new(doc.baseline().clone());
    preview
        .merge_doc_edits(doc.doc_edits())
        .map_err(|error| error.to_string())?;
    preview
        .merge_doc_edits(&edits)
        .map_err(|error| error.to_string())?;
    // The plan must actually read as a roster row for this race (the vote in `Faction::load`).
    let check = Faction::load(&preview, race)?;
    if !check.units.iter().any(|unit| unit.id == new) {
        return Err(format!(
            "the added unit {new} does not read back as a unit of race {race}"
        ));
    }
    let name = doc.display_name(UNITS, i64::from(source));
    let step = format!(
        "race {race}: added unit {} (#{new})",
        if name.trim().is_empty() {
            format!("#{source}")
        } else {
            name.trim().to_string()
        }
    );
    doc.as_step(
        crate::ui::history::Step::new(crate::ui::history::Owner::Faction, step.clone()),
        |doc| doc.merge_doc_edits(&edits),
    )
    .map_err(|error| error.to_string())?;
    Ok(AddedUnit {
        unit: new,
        creature,
        plan,
        step,
    })
}

struct Builder<'a> {
    doc: &'a TableDoc,
    edits: DocEdits,
    taken: BTreeMap<u16, BTreeSet<i64>>,
    report: NewFactionReport,
    text_map: BTreeMap<u16, u16>,
    description_map: BTreeMap<u16, u16>,
    building_map: BTreeMap<u16, u16>,
    creature_map: BTreeMap<u16, u16>,
    unit_map: BTreeMap<u16, u16>,
    item_map: BTreeMap<u16, u16>,
    upgrade_map: BTreeMap<u16, u16>,
}

impl<'a> Builder<'a> {
    fn new(doc: &'a TableDoc) -> Self {
        let mut taken = BTreeMap::new();
        for chunk in doc.chunks() {
            taken.insert(chunk, doc.keys(chunk).into_iter().collect());
        }
        Self {
            doc,
            edits: DocEdits::default(),
            taken,
            report: NewFactionReport::default(),
            text_map: BTreeMap::new(),
            description_map: BTreeMap::new(),
            building_map: BTreeMap::new(),
            creature_map: BTreeMap::new(),
            unit_map: BTreeMap::new(),
            item_map: BTreeMap::new(),
            upgrade_map: BTreeMap::new(),
        }
    }

    fn copy(&mut self, source: u8, name: &str, kit: KitOptions) -> Result<(), String> {
        let source_model = Faction::load(self.doc, source)?;
        if source_model.buildings.is_empty() {
            return Err(format!("race {source} has no buildings to copy"));
        }
        if source_model.worker_runes.is_empty() {
            return Err(format!("race {source} has no worker rune to copy"));
        }
        let headquarters = source_model
            .headquarters
            .ok_or_else(|| format!("race {source} has no headquarters to copy"))?;
        let source_monument = source_model
            .monument
            .as_ref()
            .ok_or_else(|| format!("race {source} has no monument object to copy"))?
            .kind;

        self.report.source = Some(source);
        let race = self.allocate(RACES, 255, true)?;
        let race = u8::try_from(race).map_err(|_| "the new race id is not a byte".to_string())?;
        self.report.race = u16::from(race);
        let faction = self.allocate_faction(source_model.faction)?;
        self.report.faction = faction;
        let rune_race = self.free_rune_race()?;
        self.report.rune_race = rune_race;
        self.report.source_monument = Some(source_monument);
        let monument = self.free_monument()?;
        self.report.monument = Some(monument);

        // Race row and its own name in every language the database carries: the copy first takes
        // the source's name with the ordinary copy suffix, then the chosen name replaces it.
        let old_text = u16_field(self.doc, RACES, i64::from(source), "StringID");
        let new_text = self.copy_text(old_text, None)?;
        self.rename_text(new_text, name)?;
        self.copy_row(
            RACES,
            i64::from(source),
            i64::from(race),
            |field, value| match field {
                "Faction" => Some(Value::from(i64::from(faction))),
                "StringID" => Some(Value::from(i64::from(new_text))),
                _ => integer(value),
            },
            &[],
            &[],
            None,
        )?;

        // The relations copy (the Kit step's third toggle): off writes neutral cells to every
        // source instead of the source faction's values.
        if kit.relations {
            self.copy_relations(source_model.faction, faction)?;
        } else {
            self.copy_relations(0, faction)?;
        }

        // Buildings and their fixed-size dependants first, so unit requirements can be remapped.
        for building in &source_model.buildings {
            let old = building.id;
            // Filled in the second pass, after every old building has a new id.
            self.copy_one_building(old, race, 0)?;
        }
        // A forward reference may not have been allocated when its child was copied.
        for (old, new) in self.report.buildings.clone() {
            let required = u16_field(self.doc, BUILDINGS, i64::from(old), "DependentBuildingID");
            let mapped = self
                .building_map
                .get(&required)
                .copied()
                .unwrap_or(required);
            self.set_new_field(
                BUILDINGS,
                i64::from(new),
                "DependentBuildingID",
                Value::from(i64::from(mapped)),
            )?;
        }

        // Research rows are keyed by the copied building (the Kit step's second toggle).
        if kit.research {
            for upgrade in self.doc.keys(UPGRADES) {
                let building = u16_field(self.doc, UPGRADES, upgrade, "BuildingID");
                let Some(&new_building) = self.building_map.get(&building) else {
                    continue;
                };
                let old = u16::try_from(upgrade)
                    .map_err(|_| format!("upgrade {upgrade} is not a u16"))?;
                let new = self.allocate(UPGRADES, u16::MAX, true)?;
                let new = u16::try_from(new)
                    .map_err(|_| "the new upgrade id is not a u16".to_string())?;
                self.upgrade_map.insert(old, new);
                self.report.upgrades.push((old, new));
                self.copy_row(
                    UPGRADES,
                    upgrade,
                    i64::from(new),
                    |field, value| match field {
                        "BuildingID" => Some(Value::from(i64::from(new_building))),
                        _ => integer(value),
                    },
                    &["StringID"],
                    &["UIExtTTId"],
                    Some(" (copy)"),
                )?;
            }
            // Each copied upgrade names the shipped upgrade whose family and summon it plays
            // (chunk 2035, FACTION-01): the titan/swarm/siege summons and the dwarf third read
            // engine ids.
            for (old, new) in self.report.upgrades.clone() {
                let engine = if self.doc.row_exists(UPGRADE_EXTENSION, i64::from(old)) {
                    u16_field(self.doc, UPGRADE_EXTENSION, i64::from(old), "EngineUpgrade")
                } else {
                    old
                };
                self.edits.rows.insert(
                    (UPGRADE_EXTENSION, i64::from(new)),
                    FieldEdits::from([
                        ("UpgradeID".to_string(), Value::from(i64::from(new))),
                        ("EngineUpgrade".to_string(), Value::from(i64::from(engine))),
                    ]),
                );
            }
        }

        // Creatures are shared by the worker runes and the units; allocate each once. The worker
        // rune's creature is always copied (the kit needs a worker); the army's only with the
        // Kit step's first toggle.
        for rune in &source_model.worker_runes {
            if rune.creature != 0 {
                self.copy_creature(rune.creature, race)?;
            }
        }
        if kit.units {
            for unit in &source_model.units {
                if unit.creature != 0 {
                    self.copy_creature(unit.creature, race)?;
                }
            }
        }
        for unit in source_model.units.iter().filter(|_| kit.units) {
            let old = unit.id;
            let new = self.allocate(UNITS, u16::MAX, true)?;
            let new = u16::try_from(new).map_err(|_| "the new unit id is not a u16".to_string())?;
            self.unit_map.insert(old, new);
            self.report.units.push((old, new));
            let old_creature = unit.creature;
            let new_creature = self.creature_map.get(&old_creature).copied();
            self.copy_row(
                UNITS,
                i64::from(old),
                i64::from(new),
                |field, value| match field {
                    "CreoID" => new_creature.map(|creature| Value::from(i64::from(creature))),
                    _ => integer(value),
                },
                &["StringID"],
                &[],
                Some(" (copy)"),
            )?;
            let building_map = self.building_map.clone();
            self.copy_set(
                UNIT_BUILDINGS,
                i64::from(old),
                i64::from(new),
                "UnitID",
                |field, value| {
                    if field == "BuildingID" {
                        integer(value).map(|value| {
                            let old = value
                                .as_i64()
                                .and_then(|id| u16::try_from(id).ok())
                                .unwrap_or(0);
                            Value::from(i64::from(building_map.get(&old).copied().unwrap_or(old)))
                        })
                    } else {
                        integer(value)
                    }
                },
            )?;
            for chunk in [UNIT_COSTS, UNIT_EQUIPMENT, UNIT_SPELLS, UNIT_LOOT] {
                self.copy_set(
                    chunk,
                    i64::from(old),
                    i64::from(new),
                    "UnitID",
                    |_field, value| integer(value),
                )?;
            }
        }
        // Each copied unit names the shipped unit whose art and family it plays (chunk 2034,
        // FACTION-01); a copy of a copy takes its source's engine unit.
        for (old, new) in self.report.units.clone() {
            let engine = self.engine_unit_of(old);
            self.edits.rows.insert(
                (UNIT_EXTENSION, i64::from(new)),
                FieldEdits::from([
                    ("UnitID".to_string(), Value::from(i64::from(new))),
                    ("Race".to_string(), Value::from(i64::from(race))),
                    ("EngineUnit".to_string(), Value::from(i64::from(engine))),
                ]),
            );
        }

        // Worker runes and every plan row of the copied buildings/units.
        let mut item_ids: BTreeSet<u16> = source_model
            .worker_runes
            .iter()
            .map(|rune| rune.item)
            .collect();
        for plan in &source_model.plans {
            // The Kit step's first toggle: a copy without army units drops their plan rows too,
            // so the monument cannot offer a unit whose row was not copied.
            if !kit.units && plan.unit.is_some() {
                continue;
            }
            item_ids.insert(plan.item);
        }
        for old in item_ids {
            self.copy_item(old, rune_race)?;
        }

        // The monument object row; its raw outline travels in the report for a binary writer.
        self.copy_row(
            OBJECTS,
            i64::from(source_monument),
            i64::from(monument),
            |_field, value| integer(value),
            &["StringID"],
            &[],
            Some(" (copy)"),
        )?;
        self.copy_outlines(OBJECT_OUTLINES, source_monument, monument)?;

        let map_building = |old: u8| -> u8 {
            u8::try_from(
                self.building_map
                    .get(&u16::from(old))
                    .copied()
                    .unwrap_or(u16::from(old)),
            )
            .unwrap_or(0)
        };
        let (small, medium, large) = headquarters;
        self.edits.rows.insert(
            (RACE_EXTENSION, i64::from(race)),
            FieldEdits::from([
                ("Race".to_string(), Value::from(i64::from(race))),
                (
                    "HeadSmall".to_string(),
                    Value::from(i64::from(map_building(small))),
                ),
                (
                    "HeadMedium".to_string(),
                    Value::from(i64::from(map_building(medium))),
                ),
                (
                    "HeadLarge".to_string(),
                    Value::from(i64::from(map_building(large))),
                ),
                (
                    "MonumentObject".to_string(),
                    Value::from(i64::from(monument)),
                ),
                ("RuneRace".to_string(), Value::from(i64::from(rune_race))),
                // The shipped race whose engine tables the copy plays (FACTION-01): the source,
                // or the source's own engine race when the source is itself a copy.
                (
                    "EngineRace".to_string(),
                    Value::from(i64::from(self.engine_race_of(source))),
                ),
            ]),
        );
        // Each copied building plays the role of the shipped building its source plays
        // (chunk 2033, FACTION-01), so workers, towers, refineries and stores work for the copy.
        for (old, new) in self.report.buildings.clone() {
            let engine = if self.doc.row_exists(BUILDING_EXTENSION, i64::from(old)) {
                u16_field(
                    self.doc,
                    BUILDING_EXTENSION,
                    i64::from(old),
                    "EngineBuilding",
                )
            } else {
                old
            };
            self.edits.rows.insert(
                (BUILDING_EXTENSION, i64::from(new)),
                FieldEdits::from([
                    ("BuildingID".to_string(), Value::from(i64::from(new))),
                    ("EngineBuilding".to_string(), Value::from(i64::from(engine))),
                ]),
            );
        }
        Ok(())
    }

    /// Copy one 2029 building row into `race` at a fresh byte id, with its cost rows (2031), its
    /// ground outline (2030, written on Save through [`crate::faction::artifacts`]) and its engine
    /// role (2033 `EngineBuilding`, FACTION-01). `requires` is the **new** prerequisite id (0 for
    /// a root). Returns the new id.
    fn copy_one_building(&mut self, old: u16, race: u8, requires: u16) -> Result<u16, String> {
        let new = self.allocate(BUILDINGS, 255, true)?;
        let new =
            u16::try_from(new).map_err(|_| format!("building {old}: the new id is not a u16"))?;
        self.building_map.insert(old, new);
        self.report.buildings.push((old, new));
        self.copy_outlines(BUILDING_OUTLINES, old, new)?;
        self.copy_row(
            BUILDINGS,
            i64::from(old),
            i64::from(new),
            |field, value| match field {
                "RaceID" => Some(Value::from(i64::from(race))),
                "DependentBuildingID" => Some(Value::from(i64::from(requires))),
                _ => integer(value),
            },
            &["StringID"],
            &["UIExtTTId"],
            Some(" (copy)"),
        )?;
        self.copy_set(
            BUILDING_COSTS,
            i64::from(old),
            i64::from(new),
            "BuildingID",
            |_field, value| integer(value),
        )?;
        let engine = if self.doc.row_exists(BUILDING_EXTENSION, i64::from(old)) {
            u16_field(
                self.doc,
                BUILDING_EXTENSION,
                i64::from(old),
                "EngineBuilding",
            )
        } else {
            old
        };
        self.edits.rows.insert(
            (BUILDING_EXTENSION, i64::from(new)),
            FieldEdits::from([
                ("BuildingID".to_string(), Value::from(i64::from(new))),
                ("EngineBuilding".to_string(), Value::from(i64::from(engine))),
            ]),
        );
        Ok(new)
    }

    /// Copy one 2003 item (a worker rune or an plan row) into `rune_race`, remapping the creature,
    /// unit and building it names and copying its child rows. Returns the new item id.
    fn copy_item(&mut self, old: u16, rune_race: u8) -> Result<u16, String> {
        let new = self.allocate(ITEMS, u16::MAX, true)?;
        let new = u16::try_from(new).map_err(|_| "the new item id is not a u16".to_string())?;
        self.item_map.insert(old, new);
        self.report.items.push((old, new));
        let old_creature = u16_field(self.doc, ITEMS, i64::from(old), "CreoID");
        let new_creature = self.creature_map.get(&old_creature).copied();
        let unit_map = self.unit_map.clone();
        let building_map = self.building_map.clone();
        self.copy_row(
            ITEMS,
            i64::from(old),
            i64::from(new),
            |field, value| match field {
                "ItemType2" => Some(Value::from(i64::from(rune_race))),
                "CreoID" => new_creature.map(|creature| Value::from(i64::from(creature))),
                "UnitID" => integer(value).map(|value| {
                    let old = value
                        .as_i64()
                        .and_then(|id| u16::try_from(id).ok())
                        .unwrap_or(0);
                    Value::from(i64::from(unit_map.get(&old).copied().unwrap_or(old)))
                }),
                "BuildingID" => integer(value).map(|value| {
                    let old = value
                        .as_i64()
                        .and_then(|id| u16::try_from(id).ok())
                        .unwrap_or(0);
                    Value::from(i64::from(building_map.get(&old).copied().unwrap_or(old)))
                }),
                _ => integer(value),
            },
            &["StringID"],
            &[],
            Some(" (copy)"),
        )?;
        for chunk in [2004, ITEM_UI, 2015, 2014, 2017, 2018, 2013] {
            let item_map = self.item_map.clone();
            self.copy_set(
                chunk,
                i64::from(old),
                i64::from(new),
                "ItemID",
                |field, value| {
                    if field == "NewItemID" {
                        integer(value).map(|value| {
                            let old = value
                                .as_i64()
                                .and_then(|id| u16::try_from(id).ok())
                                .unwrap_or(0);
                            Value::from(i64::from(item_map.get(&old).copied().unwrap_or(old)))
                        })
                    } else {
                        integer(value)
                    }
                },
            )?;
        }
        Ok(new)
    }

    /// The shipped unit a copy of `source` plays: its own unit-extension row's engine unit, else
    /// the unit itself (a shipped unit).
    fn engine_unit_of(&self, source: u16) -> u16 {
        if !self.doc.row_exists(UNIT_EXTENSION, i64::from(source)) {
            return source;
        }
        match u16_field(self.doc, UNIT_EXTENSION, i64::from(source), "EngineUnit") {
            0 => source,
            engine => engine,
        }
    }

    /// The engine race a copy of `source` plays: a shipped race is its own, a copied one names
    /// its own in its race-extension row.
    fn engine_race_of(&self, source: u8) -> u8 {
        if (1..=6).contains(&source) || !self.doc.row_exists(RACE_EXTENSION, i64::from(source)) {
            return source;
        }
        match u8_field(self.doc, RACE_EXTENSION, i64::from(source), "EngineRace") {
            0 => source,
            engine => engine,
        }
    }

    /// The race a blank kit takes its starter rows from: the first race with a headquarters, a
    /// worker rune and a depth-zero building besides the headquarters (the six shipped races are
    /// tried first). A blank faction still needs a model, a worker creature and a footprint per
    /// building, so it takes those five rows from the template and nothing else
    /// (EDITOR-FACTION-10).
    fn blank_template(&self) -> Result<u8, String> {
        let mut candidates: Vec<i64> = (1..=6).collect();
        candidates.extend(self.doc.keys(RACES));
        candidates.retain(|race| self.doc.row_exists(RACES, *race));
        candidates.sort_unstable();
        candidates.dedup();
        for key in candidates {
            let Ok(race) = u8::try_from(key) else {
                continue;
            };
            let Ok(model) = Faction::load(self.doc, race) else {
                continue;
            };
            let has_hq = model.headquarters.is_some_and(|(small, _, _)| {
                small != 0 && self.doc.row_exists(BUILDINGS, i64::from(small))
            });
            let has_worker = model.worker_runes.iter().any(|rune| rune.creature != 0);
            let has_root = model.buildings.iter().any(|building| {
                model
                    .headquarters
                    .is_none_or(|(small, _, _)| building.id != u16::from(small))
                    && u16_field(
                        self.doc,
                        BUILDINGS,
                        i64::from(building.id),
                        "DependentBuildingID",
                    ) == 0
            });
            if has_hq && has_worker && has_root {
                return Ok(race);
            }
        }
        Err(
            "no race in this database carries a headquarters, a worker rune and a start \
             building to take a blank kit from"
                .to_string(),
        )
    }

    /// A blank faction: a small headquarters, one worker rune with its creature and three start
    /// buildings (the first three that need no prerequisite), all copied to fresh ids. No army,
    /// no monument, no research (EDT-04; before round 25 this wrote an identity only).
    fn blank(&mut self, name: &str) -> Result<(), String> {
        let template = self.blank_template()?;
        let source_model = Faction::load(self.doc, template)?;
        let (small, _, _) = source_model
            .headquarters
            .ok_or_else(|| format!("race {template} has no headquarters to copy"))?;
        if small == 0 || !self.doc.row_exists(BUILDINGS, i64::from(small)) {
            return Err(format!(
                "race {template} has no small headquarters building to copy"
            ));
        }
        let mut starters: Vec<u16> = Vec::new();
        for building in &source_model.buildings {
            if starters.len() == 3 {
                break;
            }
            if building.id == u16::from(small) {
                continue;
            }
            if u16_field(
                self.doc,
                BUILDINGS,
                i64::from(building.id),
                "DependentBuildingID",
            ) != 0
            {
                continue;
            }
            starters.push(building.id);
        }
        if starters.len() < 3 {
            // Fewer start roots is the data's shape, not an error: the kit takes what exists.
            self.report.warnings.push(format!(
                "race {template} has {} start building(s) without a prerequisite, not three",
                starters.len()
            ));
        }
        let rune = source_model
            .worker_runes
            .iter()
            .min_by_key(|rune| rune.level)
            .cloned()
            .ok_or_else(|| format!("race {template} has no worker rune to copy"))?;

        self.report.source = Some(template);
        let race = self.allocate(RACES, 255, true)?;
        let race = u8::try_from(race).map_err(|_| "the new race id is not a byte".to_string())?;
        self.report.race = u16::from(race);
        let faction = self.allocate_faction(0)?;
        self.report.faction = faction;
        let rune_race = self.free_rune_race()?;
        self.report.rune_race = rune_race;

        // Identity: the template's race row under the chosen name and its own diplomacy faction.
        let old_text = u16_field(self.doc, RACES, i64::from(template), "StringID");
        let new_text = self.copy_text(old_text, None)?;
        self.rename_text(new_text, name)?;
        self.copy_row(
            RACES,
            i64::from(template),
            i64::from(race),
            |field, value| match field {
                "Faction" => Some(Value::from(i64::from(faction))),
                "StringID" => Some(Value::from(i64::from(new_text))),
                _ => integer(value),
            },
            &[],
            &[],
            None,
        )?;
        // Neutral relations: a blank faction knows nobody and nobody knows it.
        self.copy_relations(0, faction)?;

        // The five starter rows: the small headquarters and three start roots.
        let new_small = self.copy_one_building(u16::from(small), race, 0)?;
        let mut kept: Vec<u16> = vec![u16::from(small)];
        for old in &starters {
            self.copy_one_building(*old, race, 0)?;
            kept.push(*old);
        }
        // The worker: its rune (a new rune race) and the creature it dresses.
        if rune.creature != 0 {
            self.copy_creature(rune.creature, race)?;
        }
        self.copy_item(rune.item, rune_race)?;
        // The plan rows that put those starter buildings on the build board (no unit plans: a
        // blank kit has no army).
        for plan in &source_model.plans {
            if plan.unit.is_some() {
                continue;
            }
            let Some(building) = plan.building else {
                continue;
            };
            if !kept.contains(&building) {
                continue;
            }
            self.copy_item(plan.item, rune_race)?;
        }
        // The race extension: one small headquarters, no monument yet, the new rune race, and the
        // template's engine race for the art and role tables (FACTION-01).
        self.edits.rows.insert(
            (RACE_EXTENSION, i64::from(race)),
            FieldEdits::from([
                ("Race".to_string(), Value::from(i64::from(race))),
                ("HeadSmall".to_string(), Value::from(i64::from(new_small))),
                ("HeadMedium".to_string(), Value::from(0)),
                ("HeadLarge".to_string(), Value::from(0)),
                ("MonumentObject".to_string(), Value::from(0)),
                ("RuneRace".to_string(), Value::from(i64::from(rune_race))),
                (
                    "EngineRace".to_string(),
                    Value::from(i64::from(self.engine_race_of(template))),
                ),
            ]),
        );
        Ok(())
    }

    fn copy_relations(&mut self, source: u16, target: u16) -> Result<(), String> {
        let source = u8::try_from(source)
            .map_err(|_| "the source diplomacy faction id is not a byte".to_string())?;
        let target = u8::try_from(target).map_err(|_| "faction id is not a byte".to_string())?;
        let mut sources: BTreeSet<u8> = crate::dbedit::factions::relation_sources(self.doc)
            .into_iter()
            .collect();
        if source != 0 {
            sources.insert(source);
        }
        sources.insert(target);
        let mut rows = Vec::new();
        if source == 0 {
            for existing in &sources {
                if *existing == target {
                    continue;
                }
                rows.push(field_row([
                    ("FactionSource", Value::from(i64::from(target))),
                    ("FactionTarget", Value::from(i64::from(*existing))),
                    ("AggressionValue", Value::from(0)),
                ]));
            }
        }
        for relation in crate::dbedit::factions::relations(self.doc, u16::from(source)) {
            rows.push(field_row([
                ("FactionSource", Value::from(i64::from(target))),
                ("FactionTarget", Value::from(i64::from(relation.target))),
                ("AggressionValue", Value::from(i64::from(relation.value))),
            ]));
        }
        // A template from before another mod faction existed has no cell to that new source.
        // Complete the directed row neutrally rather than leaving a hole.
        for existing in &sources {
            if *existing == target
                || rows.iter().any(|row| {
                    row.get("FactionTarget").and_then(Value::as_i64) == Some(i64::from(*existing))
                })
            {
                continue;
            }
            rows.push(field_row([
                ("FactionSource", Value::from(i64::from(target))),
                ("FactionTarget", Value::from(i64::from(*existing))),
                ("AggressionValue", Value::from(0)),
            ]));
        }
        // The new faction is friendly to itself, using the template's diagonal value.
        let self_value = if source != 0 {
            crate::dbedit::factions::relations(self.doc, u16::from(source))
                .into_iter()
                .find(|relation| relation.target == source)
                .map_or(0, |relation| relation.value)
        } else {
            crate::dbedit::factions::relation_sources(self.doc)
                .into_iter()
                .find_map(|source| {
                    crate::dbedit::factions::relations(self.doc, u16::from(source))
                        .into_iter()
                        .find(|relation| relation.target == source)
                        .map(|relation| relation.value)
                })
                .unwrap_or(0)
        };
        rows.push(field_row([
            ("FactionSource", Value::from(i64::from(target))),
            ("FactionTarget", Value::from(i64::from(target))),
            ("AggressionValue", Value::from(i64::from(self_value))),
        ]));
        // Asymmetric matrix: every existing source also gets a cell looking at the new faction.
        for from in &sources {
            if *from == target {
                continue;
            }
            let value = if *from == source {
                self_value
            } else {
                crate::dbedit::factions::relations(self.doc, u16::from(*from))
                    .into_iter()
                    .find(|relation| relation.target == source)
                    .map_or(0, |relation| relation.value)
            };
            let mut set = self.current_set(RELATIONS, i64::from(*from));
            set.push(field_row([
                ("FactionSource", Value::from(i64::from(*from))),
                ("FactionTarget", Value::from(i64::from(target))),
                ("AggressionValue", Value::from(i64::from(value))),
            ]));
            self.edits
                .row_sets
                .insert((RELATIONS, i64::from(*from)), set);
            self.report.relation_cells += 1;
        }
        self.edits
            .row_sets
            .insert((RELATIONS, i64::from(target)), rows);
        self.report.relation_cells += self
            .edits
            .row_sets
            .get(&(RELATIONS, i64::from(target)))
            .map_or(0, Vec::len);
        Ok(())
    }

    fn copy_creature(&mut self, old: u16, race: u8) -> Result<u16, String> {
        if let Some(&new) = self.creature_map.get(&old) {
            return Ok(new);
        }
        let new = self.allocate(CREATURES, u16::MAX, true)?;
        let new = u16::try_from(new).map_err(|_| "the new creature id is not a u16".to_string())?;
        self.creature_map.insert(old, new);
        self.report.creatures.push((old, new));
        self.copy_row(
            CREATURES,
            i64::from(old),
            i64::from(new),
            |field, value| match field {
                "Race" => Some(Value::from(i64::from(race))),
                _ => integer(value),
            },
            &[],
            &[],
            None,
        )?;
        for chunk in [CREATURE_SKILLS, CREATURE_SPELLS] {
            self.copy_set(
                chunk,
                i64::from(old),
                i64::from(new),
                "CreoID",
                |_field, value| integer(value),
            )?;
        }
        Ok(new)
    }

    /// Copy a text id to a new one, **appending `suffix`** to every language's words (the default
    /// is `" (copy)"`). A language the source lacks is written from the source's fallback words
    /// with the same suffix, so a copy never looks like an original in one language and a copy in
    /// another. A rename to exact words is [`Self::rename_text`].
    fn copy_text(&mut self, old: u16, suffix: Option<&str>) -> Result<u16, String> {
        if old == 0 {
            return Ok(0);
        }
        if let Some(&new) = self.text_map.get(&old) {
            return Ok(new);
        }
        let suffix = suffix.unwrap_or(" (copy)");
        let new = self.allocate(TEXT, u16::MAX, false)?;
        let new = u16::try_from(new).map_err(|_| "the new text id is not a u16".to_string())?;
        self.text_map.insert(old, new);
        self.report.texts.push((old, new));
        let source = self.current_set(TEXT, i64::from(old));
        let text_field = if self.doc.resolve(TEXT, "String").is_some() {
            "String"
        } else {
            "Text"
        };
        let fallback = source
            .iter()
            .find(|row| {
                row.get("Language").and_then(Value::as_i64) == Some(1)
                    || (row.get("Language").is_none() && row.get(text_field).is_some())
            })
            .or_else(|| source.first())
            .and_then(|row| row.get(text_field))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let mut rows = Vec::new();
        let mut present = BTreeSet::new();
        for row in &source {
            let mut row = row.clone();
            if let Some(identity) = sf_mod::identity_field(TEXT) {
                row.insert(identity.to_string(), Value::from(i64::from(new)));
            }
            if let Some(language) = row.get("Language").and_then(Value::as_i64) {
                present.insert(u8::try_from(language).unwrap_or(0));
            }
            let language =
                crate::dbedit::model::row_language(&row).unwrap_or(sf_data::language::ENGLISH);
            if let Some(Value::String(words)) = row.get_mut(text_field) {
                *words = copy_suffix(self.doc, words, suffix, language);
            }
            rows.push(row);
        }
        if self.doc.resolve(TEXT, "Language").is_some() {
            for language in self.doc.languages() {
                // A column whose code page lacks a letter of the English words gets no row.
                if present.contains(&language)
                    || sf_data::language::encode_text(&fallback, language).is_none()
                {
                    continue;
                }
                let mut row = FieldEdits::new();
                for field in self.doc.fields(TEXT) {
                    let value = match field.name {
                        "ID" => Value::from(i64::from(new)),
                        "Language" => Value::from(i64::from(language)),
                        name if name == text_field => {
                            Value::String(copy_suffix(self.doc, &fallback, suffix, language))
                        }
                        _ => crate::dbedit::model::default_value(field.kind),
                    };
                    row.insert(field.name.to_string(), value);
                }
                rows.push(row);
            }
        }
        if rows.is_empty() {
            let mut row = FieldEdits::new();
            for field in self.doc.fields(TEXT) {
                let value = if field.name == "ID" {
                    Value::from(i64::from(new))
                } else if field.name == text_field {
                    Value::String(copy_suffix(
                        self.doc,
                        &fallback,
                        suffix,
                        sf_data::language::ENGLISH,
                    ))
                } else {
                    crate::dbedit::model::default_value(field.kind)
                };
                row.insert(field.name.to_string(), value);
            }
            rows.push(row);
        }
        self.edits.row_sets.insert((TEXT, i64::from(new)), rows);
        Ok(new)
    }

    fn rename_text(&mut self, id: u16, words: &str) -> Result<(), String> {
        let key = (TEXT, i64::from(id));
        let Some(rows) = self.edits.row_sets.get_mut(&key) else {
            return Ok(());
        };
        let field = if self.doc.resolve(TEXT, "String").is_some() {
            "String"
        } else {
            "Text"
        };
        // A language whose code page lacks a letter of the new name keeps no row.
        rows.retain(|row| {
            let language =
                crate::dbedit::model::row_language(row).unwrap_or(sf_data::language::ENGLISH);
            sf_data::language::encode_text(words, language).is_some()
        });
        if rows.is_empty() {
            return Err(format!(
                "no language of the text table can store the name '{words}'"
            ));
        }
        for row in rows {
            row.insert(field.to_string(), Value::String(words.to_string()));
        }
        Ok(())
    }

    fn copy_description(&mut self, old: u16) -> Result<u16, String> {
        if old == 0 {
            return Ok(0);
        }
        if let Some(&new) = self.description_map.get(&old) {
            return Ok(new);
        }
        if !self.doc.row_exists(DESCRIPTIONS, i64::from(old)) {
            return Ok(0);
        }
        let new = self.allocate(DESCRIPTIONS, u16::MAX, false)?;
        let new =
            u16::try_from(new).map_err(|_| "the new description id is not a u16".to_string())?;
        self.description_map.insert(old, new);
        self.report.descriptions.push((old, new));
        let rows = self.current_set(DESCRIPTIONS, i64::from(old));
        let mut out = Vec::new();
        for row in rows {
            let mut fields = FieldEdits::new();
            for (name, value) in row {
                let value = match name.as_str() {
                    "ID" => Value::from(i64::from(new)),
                    "HeaderStringId" => {
                        let old = value
                            .as_i64()
                            .and_then(|id| u16::try_from(id).ok())
                            .unwrap_or(0);
                        Value::from(i64::from(self.copy_text(old, None)?))
                    }
                    "TextStringId" => {
                        let old = value
                            .as_i64()
                            .and_then(|id| u16::try_from(id).ok())
                            .unwrap_or(0);
                        Value::from(i64::from(self.copy_text(old, None)?))
                    }
                    _ => value,
                };
                fields.insert(name, value);
            }
            out.push(fields);
        }
        self.edits
            .row_sets
            .insert((DESCRIPTIONS, i64::from(new)), out);
        Ok(new)
    }

    #[allow(clippy::too_many_arguments)]
    fn copy_row<F>(
        &mut self,
        chunk: u16,
        old: i64,
        new: i64,
        mut remap: F,
        text_fields: &[&str],
        description_fields: &[&str],
        suffix: Option<&str>,
    ) -> Result<(), String>
    where
        F: FnMut(&str, &Value) -> Option<Value>,
    {
        let view = self
            .doc
            .view_row(chunk, old)
            .ok_or_else(|| format!("table {chunk} has no row {old}"))?;
        let identity = self.doc.identity(chunk).unwrap_or("");
        let mut row = FieldEdits::new();
        for field in view {
            let value = if field.name == identity {
                Value::from(new)
            } else if text_fields.contains(&field.name) {
                let old = field
                    .value
                    .as_i64()
                    .and_then(|id| u16::try_from(id).ok())
                    .unwrap_or(0);
                Value::from(i64::from(self.copy_text(old, suffix)?))
            } else if description_fields.contains(&field.name) {
                let old = field
                    .value
                    .as_i64()
                    .and_then(|id| u16::try_from(id).ok())
                    .unwrap_or(0);
                Value::from(i64::from(self.copy_description(old)?))
            } else {
                remap(field.name, &field.value).unwrap_or(field.value)
            };
            row.insert(field.name.to_string(), value);
        }
        self.edits.rows.insert((chunk, new), row);
        Ok(())
    }

    fn copy_set<F>(
        &mut self,
        chunk: u16,
        old: i64,
        new: i64,
        key_field: &str,
        mut remap: F,
    ) -> Result<(), String>
    where
        F: FnMut(&str, &Value) -> Option<Value>,
    {
        let rows = self.current_set(chunk, old);
        if rows.is_empty() {
            return Ok(());
        }
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mut fields = FieldEdits::new();
            for (name, value) in row {
                let value = if name == key_field {
                    Value::from(new)
                } else {
                    remap(&name, &value).unwrap_or(value)
                };
                fields.insert(name, value);
            }
            out.push(fields);
        }
        self.edits.row_sets.insert((chunk, new), out);
        Ok(())
    }

    fn current_set(&self, chunk: u16, key: i64) -> Vec<FieldEdits> {
        if let Some(rows) = self.edits.row_sets.get(&(chunk, key)) {
            return rows.clone();
        }
        self.doc
            .child_rows(chunk, key)
            .iter()
            .map(|row| {
                row.fields
                    .iter()
                    .map(|field| (field.name.to_string(), field.value.clone()))
                    .collect()
            })
            .collect()
    }

    fn set_new_field(
        &mut self,
        chunk: u16,
        key: i64,
        field: &str,
        value: Value,
    ) -> Result<(), String> {
        let row = self
            .edits
            .rows
            .get_mut(&(chunk, key))
            .ok_or_else(|| format!("new row {chunk}:{key} is missing"))?;
        row.insert(field.to_string(), value);
        Ok(())
    }

    fn copy_outlines(&mut self, chunk: u16, old: u16, new: u16) -> Result<(), String> {
        let Some(table) = self.doc.baseline().table(chunk) else {
            return Ok(());
        };
        for record in table.iter().filter(|record| {
            record.u16("BuildingID") == Some(old) || record.u16("ObjectID") == Some(old)
        }) {
            let mut bytes = record.bytes().to_vec();
            if let Some(key) = bytes.get_mut(..2) {
                key.copy_from_slice(&new.to_le_bytes());
            }
            self.report.outline_rows.push((chunk, old, new, bytes));
        }
        Ok(())
    }

    fn allocate_faction(&mut self, source: u16) -> Result<u16, String> {
        let mut taken: BTreeSet<u16> = crate::dbedit::factions::relation_sources(self.doc)
            .into_iter()
            .map(u16::from)
            .collect();
        for race in self.doc.keys(RACES) {
            taken.insert(u16_field(self.doc, RACES, race, "Faction"));
        }
        taken.insert(source);
        let faction = (1..=255u16)
            .find(|id| !taken.contains(id))
            .ok_or_else(|| "no free diplomacy faction id in 1..=255".to_string())?;
        self.taken
            .entry(RELATIONS)
            .or_default()
            .insert(i64::from(faction));
        Ok(faction)
    }

    fn allocate(&mut self, chunk: u16, max: u16, lowest: bool) -> Result<i64, String> {
        let taken = self.taken.entry(chunk).or_default();
        let id = if lowest {
            (1..=i64::from(max))
                .find(|id| !taken.contains(id))
                .ok_or_else(|| format!("table {chunk} has no free id in 1..={max}"))?
        } else {
            let next = taken
                .iter()
                .max()
                .copied()
                .map_or(1, |top| top.saturating_add(1));
            if next > i64::from(max) {
                return Err(format!("table {chunk} has no free id below {max}"));
            }
            next
        };
        taken.insert(id);
        Ok(id)
    }

    fn free_rune_race(&self) -> Result<u8, String> {
        let mut taken = BTreeSet::new();
        for item in self.doc.keys(ITEMS) {
            if u8_field(self.doc, ITEMS, item, "ItemType1") == 2 {
                taken.insert(u8_field(self.doc, ITEMS, item, "ItemType2"));
            }
        }
        for race in self.doc.keys(RACE_EXTENSION) {
            taken.insert(u8_field(self.doc, RACE_EXTENSION, race, "RuneRace"));
        }
        (1..=u8::MAX)
            .find(|race| !taken.contains(race))
            .ok_or_else(|| "no free worker-rune race in 1..=255".to_string())
    }

    fn free_monument(&self) -> Result<u16, String> {
        let mut taken: BTreeSet<u16> = (0x303..=0x308)
            .filter(|kind| sf_game::rts::objects::monument_race(*kind).is_some())
            .collect();
        for race in self.doc.keys(RACE_EXTENSION) {
            let kind = u16_field(self.doc, RACE_EXTENSION, race, "MonumentObject");
            if kind != 0 {
                taken.insert(kind);
            }
        }
        // A mod kind the object table already describes is another object's (FACTION-01-R26-
        // edkit26-1): never register a monument over it.
        taken.extend(
            self.doc
                .keys(OBJECTS)
                .into_iter()
                .filter_map(|key| u16::try_from(key).ok())
                .filter(|kind| sf_game::rts::objects::MOD_MONUMENT_KINDS.contains(kind)),
        );
        (0x303..=0x308)
            .chain(sf_game::rts::objects::MOD_MONUMENT_KINDS)
            .find(|kind| !taken.contains(kind))
            .ok_or_else(|| "no free monument object kind".to_string())
    }
}

fn integer(value: &Value) -> Option<Value> {
    value.as_i64().map(Value::from)
}

fn copy_suffix(doc: &TableDoc, words: &str, suffix: &str, language: u8) -> String {
    let field = if doc.resolve(TEXT, "String").is_some() {
        doc.resolve(TEXT, "String")
    } else {
        doc.resolve(TEXT, "Text")
    };
    let Some(sf_data::fields::Kind::Str(max)) = field.map(|field| field.kind) else {
        return format!("{words}{suffix}");
    };
    let candidate = format!("{words}{suffix}");
    let (encoded, _, _) = sf_data::language::encoding(language).encode(&candidate);
    if encoded.len() <= max {
        return candidate;
    }
    sf_data::language::decode_text(encoded.get(..max).unwrap_or_default(), language)
}

fn u8_field(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> u8 {
    doc.value_of(chunk, key, field)
        .and_then(|value| value.as_i64())
        .and_then(|value| u8::try_from(value).ok())
        .unwrap_or(0)
}

fn u16_field(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> u16 {
    doc.value_of(chunk, key, field)
        .and_then(|value| value.as_i64())
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(0)
}

fn field_row<const N: usize>(fields: [(&str, Value); N]) -> FieldEdits {
    fields
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf_data::Database;
    use sf_mod::{merge_text_overlays, ModOverlay, TextOverlay};
    use std::path::Path;
    use std::sync::Arc;

    fn corpus_doc() -> Option<TableDoc> {
        let install = std::env::var_os("SPELLFORCE_INSTALL")?;
        TableDoc::load_install(Path::new(&install)).ok()
    }

    fn merged(doc: &TableDoc) -> Database {
        let overlays: Vec<TextOverlay> = crate::dbedit::overlay::overlay_files(doc.doc_edits())
            .into_iter()
            .map(|(chunk, text)| TextOverlay::parse(chunk, text.as_bytes()).unwrap())
            .collect();
        merge_text_overlays(
            doc.baseline().clone(),
            &[ModOverlay {
                mod_id: "faction13-test".to_string(),
                overlays,
            }],
        )
        .unwrap()
        .database
    }

    fn worker_is_produced(db: &Database, race: u8, kind: u16) {
        let catalog = sf_game::rts::RtsCatalog::from_database(db);
        assert_eq!(catalog.race_of_monument(kind), Some(race));
        assert!(catalog.worker_runes.contains_key(&race));
        let mut world =
            sf_game::World::new(sf_game::MapGrid::flat(16), sf_game::JobTable::default());
        world.rts.catalog = Some(Arc::new(catalog));
        let mut monument =
            sf_game::rts::monument::Monument::placed(&sf_game::rts::objects::SpecialObject {
                id: 1,
                kind,
                cell: sf_game::Cell::new(8, 8),
                angle: 0,
                capacity: 6,
            });
        monument.owner = 1;
        monument.power = 10_000;
        monument.power_max = 10_000;
        world.rts.monuments.insert(1, monument);
        world.rts.dev_fast_build.insert(1);
        let figure = world
            .queue_production(1, 1, sf_game::rts::monument::ProductionItem::Worker)
            .expect("the copied worker queues");
        let mut produced = false;
        let mut planner = sf_game::GridPlanner;
        for _ in 0..12 {
            world.step(&mut planner);
            for event in world.rts.take_events() {
                if matches!(event, sf_game::rts::RtsEvent::Produced { figure: made, .. } if made == figure)
                {
                    produced = true;
                }
            }
        }
        assert!(produced, "race {race}: the copied worker was not produced");
        assert_eq!(world.figure(figure).unwrap().race, race);
    }

    /// FACTION-01-6 (factionmon26): a mod monument registers its drawing under its
    /// kind in `sql_object.lua`, so no kind of the mod range may already have a row there.
    #[test]
    fn the_mod_monument_kinds_have_no_object_library_row() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_CORPUS is absent");
            return;
        };
        let bytes = std::fs::read(corpus.join("script/sql_object.lua")).expect("sql_object.lua");
        let table = crate::luadata::value::read("script/sql_object.lua", &bytes).expect("table");
        assert!(table.get_index(1024).is_some(), "the reed is a shipped row");
        for kind in sf_game::rts::objects::MOD_MONUMENT_KINDS {
            assert!(table.get_index(i64::from(kind)).is_none(), "{kind:#x}");
        }
    }
    #[test]
    fn the_model_reads_the_monument_roster_from_plan_items() {
        let Some(doc) = corpus_doc() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let human = Faction::load(&doc, 1).unwrap();
        let roster = human.roster_units();
        assert_eq!(roster.len(), 8);
        assert!(roster
            .iter()
            .any(|unit| unit.id == 537 && unit.creature == 0));
        assert!(human
            .plans
            .iter()
            .any(|plan| plan.kind == 8 && plan.unit == Some(537)));
    }

    #[test]
    fn copying_all_six_shipped_races_is_complete_and_loadable() {
        for source in 1..=6u8 {
            // Building ids are bytes and the shipped table leaves only 48 free, so each template
            // is proved in its own document rather than pretending six full kits can coexist.
            let Some(mut doc) = corpus_doc() else {
                println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
                return;
            };
            let before = doc.doc_edits().clone();
            let one = create_faction(
                &mut doc,
                CreateFaction::new(
                    FactionTemplate::Copy(source),
                    format!("Copy of race {source}"),
                    None,
                ),
            )
            .unwrap_or_else(|error| panic!("race {source}: {error}"));
            assert_ne!(one.report.race, u16::from(source));
            for (old, new) in &one.report.buildings {
                assert_ne!(old, new);
            }
            for (old, new) in &one.report.units {
                assert_ne!(old, new);
            }
            for (old, new) in &one.report.items {
                assert_ne!(old, new);
            }
            assert!(
                one.checklist.is_complete(),
                "race {source}: {:?}",
                one.checklist.failures().collect::<Vec<_>>()
            );
            assert!(!one.report.outline_rows.is_empty());
            assert!(crate::dbedit::factions::validate(&doc).is_empty());
            let db = merged(&doc);
            let race = one.faction.race;
            let kind = one.faction.monument.as_ref().unwrap().kind;
            worker_is_produced(&db, race, kind);
            // The copy plays its source's engine tables (FACTION-01): the race row names the
            // source, every copied building the shipped building it was copied from.
            let catalog = sf_game::rts::RtsCatalog::from_database(&db);
            assert_eq!(catalog.engine_race(race), source, "race {source}");
            for (old, new) in &one.report.buildings {
                let (old, new) = (u8::try_from(*old).unwrap(), u8::try_from(*new).unwrap());
                assert_eq!(catalog.engine_building(new), old, "race {source}: {new}");
                assert_eq!(catalog.own_building(race, old), new, "race {source}: {old}");
            }
            assert_eq!(
                catalog.engine_monument(kind),
                catalog.race_def(source).unwrap().monument
            );
            assert!(doc.can_undo());
            doc.undo();
            assert_eq!(doc.doc_edits(), &before, "the whole copy is one undo step");
        }
    }

    /// The fixture of the `faction22_copy` scenario (FACTION-01): a mod made with the editor's own
    /// New-faction command - the human race copied to fresh ids - and a free-game map on which
    /// the human monument nearest the first start point is the copy's monument. Written under
    /// `target/faction22/mods_faction22` (a build output; nothing of the install is committed).
    /// Run: `cargo test -p editor generate_copied_faction_fixture -- --ignored`.
    #[test]
    #[ignore = "generator: writes target/faction22/mods_faction22 for the faction22_copy scenario"]
    fn generate_copied_faction_fixture() {
        let Some(mut doc) = corpus_doc() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_CORPUS is absent");
            return;
        };
        let out =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/faction22/mods_faction22");
        let _ = std::fs::remove_dir_all(&out);
        let moddir = out.join("mod").join("faction22");
        std::fs::create_dir_all(&moddir).unwrap();
        let created = create_faction(
            &mut doc,
            CreateFaction::new(FactionTemplate::Copy(1), "Copyfolk".to_string(), None),
        )
        .unwrap();
        assert!(created.checklist.is_complete());
        crate::dbedit::overlay::write_overlay(doc.doc_edits(), &moddir).unwrap();
        for (chunk, text) in
            crate::faction::artifacts::outline_overlays(&created.report.outline_rows)
        {
            std::fs::write(
                moddir.join("data").join(TextOverlay::file_name(chunk)),
                text,
            )
            .unwrap();
        }
        created.artifacts.write(&moddir).unwrap();
        std::fs::write(
            out.join("mods.json"),
            r#"{ "mods": [ { "id": "faction22", "path": "mod/faction22" } ] }"#,
        )
        .unwrap();
        std::fs::write(
            moddir.join("sfmod.json"),
            r#"{ "id": "faction22", "name": "A copied faction", "version": "1.0.0" }"#,
        )
        .unwrap();

        // The map: Coop_02_light, its human monument nearest the first start point re-kinded to
        // the copy's monument (the 0x1E record `{x u16, y u16, ObjectID u16, ..}`).
        let monument = created.report.monument.unwrap();
        let source = corpus
            .join("map")
            .join("lanfreegame")
            .join("Coop_02_light.map");
        let mut map = sf_map::MapDocument::load(&source).unwrap();
        let start = map
            .views
            .lightmap
            .as_ref()
            .and_then(|l| l.markers.as_ref())
            .and_then(|m| m.groups.first())
            .and_then(|g| g.first())
            .map(|k| (k.x, k.y))
            .unwrap();
        let human = map
            .views
            .specials
            .iter()
            .filter(|s| s.object_id() == 0x303)
            .map(|s| (s.id_low, s.id_high))
            .min_by_key(|(x, y)| {
                u32::from(x.abs_diff(start.0)).pow(2) + u32::from(y.abs_diff(start.1)).pow(2)
            })
            .unwrap();
        let chunk = map.chunks.iter_mut().find(|c| c.base_id == 0x1E).unwrap();
        let needle: Vec<u8> = [human.0, human.1, 0x303]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let at = chunk
            .payload
            .windows(6)
            .position(|w| w == needle.as_slice())
            .unwrap();
        chunk.payload[at + 4..at + 6].copy_from_slice(&monument.to_le_bytes());
        let mapdir = moddir.join("map").join("lanfreegame");
        std::fs::create_dir_all(&mapdir).unwrap();
        std::fs::write(mapdir.join("Mod_Faction22.map"), map.encode()).unwrap();
        println!(
            "wrote {}: race {}, monument {monument:#x} at {:?} (start {:?}), buildings {:?}, units {:?}",
            out.display(),
            created.report.race,
            human,
            start,
            created.report.buildings,
            created.report.units
        );
    }

    /// EDT-04 (round 25): a blank faction is the minimal kit — a small headquarters, one worker
    /// rune with its creature and three start buildings — so it passes the worker, the building
    /// costs and the reachability checks and fails only the pieces a modder still adds.
    /// EDT-04's Review step: the plan is the real allocation on a preview document, so it names
    /// the ids the creation then writes and leaves the document untouched.
    #[test]
    fn the_review_plan_writes_nothing_and_names_the_ids_the_creation_writes() {
        let Some(mut doc) = corpus_doc() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let before = doc.doc_edits().clone();
        let plan = plan_faction(
            &doc,
            CreateFaction::new(FactionTemplate::Copy(1), "Review folk", None),
        )
        .unwrap();
        assert_eq!(&before, doc.doc_edits(), "the plan changes no row");
        assert!(plan.report.race > 0);
        assert!(!plan.report.buildings.is_empty());
        assert!(!plan.report.texts.is_empty());
        let created = create_faction(
            &mut doc,
            CreateFaction::new(FactionTemplate::Copy(1), "Review folk", None),
        )
        .unwrap();
        assert_eq!(
            u16::from(created.faction.race),
            plan.report.race,
            "the same allocation"
        );
        assert_eq!(created.report.buildings, plan.report.buildings);
        assert_eq!(created.report.texts, plan.report.texts);
        assert_eq!(created.checklist.passed, plan.checklist.passed);
    }

    /// The add libraries (`faction/try_map.rs`): one shipped row copied into this race, as one
    /// History step, with the rows it needs.
    #[test]
    fn a_building_or_a_unit_of_the_game_is_copied_into_the_race_in_one_step() {
        let Some(mut doc) = corpus_doc() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let created = create_faction(
            &mut doc,
            CreateFaction::new(FactionTemplate::Copy(1), "Builder folk", None),
        )
        .unwrap();
        let race = created.faction.race;
        assert!(
            doc.row_exists(RACES, i64::from(race)),
            "the created race row is in the document"
        );
        // A building of another race (the dwarf race's first row).
        let source_building = doc
            .keys(BUILDINGS)
            .into_iter()
            .find(|key| {
                u8_field(&doc, BUILDINGS, *key, "RaceID") == 2 && doc.row_exists(BUILDINGS, *key)
            })
            .and_then(|key| u16::try_from(key).ok())
            .unwrap();
        let added = add_building_from(&mut doc, race, source_building, None, None).unwrap();
        assert!(added.step.contains("added"));
        assert_eq!(
            doc.value_of(BUILDINGS, i64::from(added.building), "RaceID")
                .and_then(|value| value.as_i64()),
            Some(i64::from(race))
        );
        assert!(
            !doc.child_rows(BUILDING_COSTS, i64::from(added.building))
                .is_empty(),
            "the copied building keeps its cost rows"
        );
        // A unit of another race with a creature, into this race's roster.
        let source_unit = doc
            .keys(UNITS)
            .into_iter()
            .find(|key| {
                u16_field(&doc, UNITS, *key, "CreoID") != 0
                    && u8_field(
                        &doc,
                        CREATURES,
                        i64::from(u16_field(&doc, UNITS, *key, "CreoID")),
                        "Race",
                    ) != race
            })
            .and_then(|key| u16::try_from(key).ok())
            .unwrap();
        let added = add_unit_from(&mut doc, race, source_unit, None).unwrap();
        assert!(added.creature != 0);
        assert!(added.plan.is_some(), "a roster plan row was written");
        let model = Faction::load(&doc, race).unwrap();
        assert!(
            model
                .units
                .iter()
                .any(|unit| unit.id == added.unit && unit.roster),
            "the added unit reads back as a roster unit of the race: {}",
            model.units.len()
        );
    }

    /// EDT-04 (round 25): a blank faction is the minimal kit — a small headquarters, one worker
    /// rune with its creature and three start buildings — so it passes the worker, the building
    /// costs and the reachability checks and fails only the pieces a modder still adds.
    #[test]
    fn a_blank_faction_lists_exactly_the_missing_kit_pieces() {
        let Some(mut doc) = corpus_doc() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let created = create_faction(
            &mut doc,
            CreateFaction::new(FactionTemplate::Blank, "Blank kin".to_string(), None),
        )
        .unwrap();
        assert_eq!(created.checklist.items.len(), 12);
        assert_eq!(created.checklist.passed, 7);
        let failed: BTreeSet<&str> = created.checklist.failures().map(|item| item.id).collect();
        assert_eq!(
            failed,
            BTreeSet::from([
                "faction.headquarters",
                "faction.monument",
                "faction.army",
                "faction.start",
                "faction.icons",
            ])
        );
        // The five starter rows the blank kit writes: the small headquarters and three start
        // roots, all of this race, one worker rune with a creature.
        assert_eq!(created.faction.buildings.len(), 4);
        assert!(created.faction.buildings.iter().all(|building| {
            created
                .faction
                .headquarters
                .is_some_and(|(small, _, _)| u16::from(small) == building.id)
                || doc
                    .value_of(BUILDINGS, i64::from(building.id), "DependentBuildingID")
                    .and_then(|value| value.as_i64())
                    == Some(0)
        }));
        assert_eq!(created.faction.worker_runes.len(), 1);
        assert!(created.faction.worker_runes[0].creature != 0);
        assert_eq!(
            created
                .faction
                .headquarters
                .map(|(small, medium, large)| (small != 0, medium, large)),
            Some((true, 0, 0)),
            "only the small headquarters is part of a blank kit"
        );
        assert!(created.faction.units.is_empty());
        assert!(created.faction.monument.is_none());
        assert!(created.faction.ai.is_none());
    }

    #[test]
    fn the_ai_profile_is_optional_and_typed() {
        let Some(mut doc) = corpus_doc() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let created = create_faction(
            &mut doc,
            CreateFaction {
                ai: Some(AiProfile {
                    defence: Some(sf_ai::Defence::Fortified),
                    ..AiProfile::default()
                }),
                ..CreateFaction::new(FactionTemplate::Blank, "Future AI", None)
            },
        )
        .unwrap();
        assert_eq!(
            created.faction.ai.and_then(|ai| ai.defence),
            Some(sf_ai::Defence::Fortified)
        );
        assert!(
            created
                .checklist
                .items
                .iter()
                .find(|item| item.id == "faction.ai")
                .unwrap()
                .passed
        );
    }
}
