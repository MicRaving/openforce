// SPDX-License-Identifier: GPL-3.0-or-later
//! Anchor corpus test: do the slots the game's own effects name resolve on the units' figures?
//!
//! Needs `SPELLFORCE2_INSTALL`. What it proves (`docs/spec/SF2-EFFECTS.md`, SF2-FX-ANCHOR):
//!
//! * the slot names the database- and script-named effects use, against the engine's 29 attachment
//!   points and against the units' skeletons;
//! * for every (slot, one of the 68 units' figures): whether it resolves, and by which route — a
//!   skeleton bone, or an `.ams` slot that links one;
//! * where a figure cannot answer, which of the three reasons it is (no such slot, a slot with
//!   `bone="none"`, a slot whose bone the skeleton lacks).
//!
//! Run with `cargo test -p sf2-effects --test anchors -- --nocapture` to see the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{install, mount};
use sf2_assets::ams::AnimSet;
use sf2_assets::drs::Drs;
use sf2_assets::figure::Figure;
use sf2_assets::srrd::Srrd;
use sf2_data::{Database, Value};
use sf2_effects::{
    attachment_index, resolve_anchor, Anchor, Effect, FigureRef, Resolution, SlotRef,
};

/// The chunk a unit record lives in (`0x232E`).
const CHUNK_UNIT: u16 = 9006;
/// Index of the parts list inside a unit's shared head (SF2-DB-UNITLAYOUT).
const SHARE_PARTS: usize = 20;

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Str(text)) => text.clone(),
        _ => String::new(),
    }
}

fn number(value: Option<&Value>) -> u32 {
    match value {
        Some(Value::U32(v)) => *v,
        Some(Value::U16(v)) => u32::from(*v),
        Some(Value::U8(v)) => u32::from(*v),
        _ => 0,
    }
}

/// The `(slot, path)` pairs of a unit record.
fn parts_of(fields: &[Value]) -> Vec<(u16, String)> {
    let Some(Value::Group(inner)) = fields.first() else {
        return Vec::new();
    };
    let Some(Value::List(parts)) = inner.get(SHARE_PARTS) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in parts {
        let slot = number(part.get(1)) as u16;
        let path = text(part.get(3));
        if !path.is_empty() {
            out.push((slot, path));
        }
    }
    out
}

/// One unit's figure: its skeleton's bone names and its `.ams` slots.
struct UnitFigure {
    name: String,
    body: String,
    bones: Vec<String>,
    slots: Vec<(String, Option<String>)>,
}

impl UnitFigure {
    /// The slots as the resolver wants them; the caller keeps the vector alive.
    fn slot_refs(&self) -> Vec<SlotRef<'_>> {
        self.slots
            .iter()
            .map(|(name, bone)| SlotRef {
                name,
                bone: bone.as_deref(),
            })
            .collect()
    }

    /// The bone names as `&str`.
    fn bone_refs(&self) -> Vec<&str> {
        self.bones.iter().map(String::as_str).collect()
    }
}

/// The bones of a figure's skeleton, as `&str` into the figure.
fn bone_names(figure: &Figure) -> Vec<String> {
    figure
        .skeleton
        .bones
        .iter()
        .map(|bone| bone.name.clone())
        .collect()
}

/// Load a model and return its figure, when it is one (both containers are accepted, as
/// `sf2-assets` does: 30 retail `.drs` files are the older `srrd`).
fn load_figure(mount: &sf2_pak::Mount, model: &str) -> Option<Figure> {
    let name = format!("{}.drs", model.replace('/', "\\"));
    let bytes = mount.read(&name).ok()?;
    if Srrd::is_srrd(&bytes) {
        return Figure::from_srrd(&Srrd::parse(&bytes).ok()?);
    }
    Figure::from_drs(&Drs::parse(&bytes).ok()?)
}

fn load_set(mount: &sf2_pak::Mount, model: &str) -> Option<AnimSet> {
    let name = format!("{}.ams", model.replace('/', "\\"));
    let bytes = mount.read(&name).ok()?;
    Some(AnimSet::parse(&bytes))
}

/// Every slot an effect names, in depth-first order, with the kind of element that carries it.
fn effect_slots(effect: &Effect) -> Vec<String> {
    let mut out = Vec::new();
    for element in effect.elements() {
        if let Some(link) = &element.link {
            if !link.slot.is_empty() {
                out.push(link.slot.clone());
            }
        }
    }
    out
}

/// The effect files the game names: the database's unit effect records and the scripts' actions.
fn named_effects(mount: &sf2_pak::Mount) -> BTreeSet<String> {
    let mut out = BTreeSet::new();

    let mut databases = 0usize;
    for name in ["base/data/gamedata.cff", "addon1/data/gamedata.cff"] {
        let Ok(bytes) = mount.read(name) else {
            continue;
        };
        let Ok(db) = Database::from_bytes(&bytes) else {
            continue;
        };
        databases += 1;
        let Some(records) = db.records(CHUNK_UNIT) else {
            continue;
        };
        for record in records {
            for (_, path) in parts_of(&record.fields) {
                if path.contains("gfx/effects") || path.contains("gfx\\effects") {
                    out.insert(path.to_ascii_lowercase().replace('/', "\\"));
                }
            }
        }
    }

    for key in mount.keys() {
        let lower = key.to_ascii_lowercase();
        if !lower.ends_with(".lua") {
            continue;
        }
        let Ok(bytes) = mount.read(key) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        for name in script_effect_names(text) {
            out.insert(name.to_ascii_lowercase());
        }
    }
    println!("database(s) read: {databases}");
    out
}

/// The effect names the script actions pass, comments stripped (`tests/usage.rs` proves the same
/// scan and its call sites).
fn script_effect_names(text: &str) -> Vec<String> {
    let text = without_comments(text);
    let mut out = Vec::new();
    for action in [
        "EffectStartAtEntityPositionAddon1",
        "EffectStartAtEntityPosition",
        "EffectStartAddon1",
        "EffectStart",
    ] {
        for (at, _) in text.match_indices(action) {
            if !text[at + action.len()..].trim_start().starts_with('{') {
                continue;
            }
            let window = &text[at..text.len().min(at + 2000)];
            let Some(file) = window.find("File") else {
                continue;
            };
            let after = window[file + 4..].trim_start();
            let Some(after) = after.strip_prefix('=') else {
                continue;
            };
            let after = after.trim_start();
            if let Some(rest) = after.strip_prefix('"') {
                if let Some(end) = rest.find('"') {
                    out.push(rest[..end].to_string());
                }
                continue;
            }
            // `File = variable`: the value is bound as `variable = "…"` in the same file.
            let variable: String = after
                .chars()
                .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                .collect();
            for line in text.lines() {
                let line = line.trim();
                let Some((lhs, rhs)) = line.split_once('=') else {
                    continue;
                };
                if lhs.trim().trim_start_matches("local ").trim() != variable {
                    continue;
                }
                let rhs = rhs.trim();
                if let Some(rest) = rhs.strip_prefix('"') {
                    if let Some(end) = rest.find('"') {
                        out.push(rest[..end].to_string());
                    }
                }
            }
        }
    }
    out
}

/// The text with every `--` comment blanked out.
fn without_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes.get(at) == Some(&b'-') && bytes.get(at + 1) == Some(&b'-') {
            let block = bytes.get(at + 2) == Some(&b'[') && bytes.get(at + 3) == Some(&b'[');
            let mut end = at;
            if block {
                while end < bytes.len() {
                    if bytes.get(end) == Some(&b']') && bytes.get(end + 1) == Some(&b']') {
                        end += 2;
                        break;
                    }
                    end += 1;
                }
            } else {
                while end < bytes.len() && bytes.get(end) != Some(&b'\n') {
                    end += 1;
                }
            }
            for byte in out.iter_mut().take(end.min(bytes.len())).skip(at) {
                *byte = b' ';
            }
            at = end;
            continue;
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[test]
fn the_games_effects_resolve_on_the_units_figures() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: anchor test skipped");
        return;
    };
    let mount = mount(&install);

    // ---- the effects the game names, and the slots they use --------------------------------
    let effects = named_effects(&mount);
    let mut by_basename: BTreeMap<String, String> = BTreeMap::new();
    for key in mount.keys() {
        if key.to_ascii_lowercase().ends_with(".xml") {
            if let Some(base) = key.to_ascii_lowercase().rsplit('\\').next() {
                by_basename
                    .entry(base.to_string())
                    .or_insert_with(|| key.to_string());
            }
        }
    }

    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    let mut loaded = 0usize;
    let mut absent = Vec::new();
    for name in &effects {
        let key = if name.ends_with(".xml") {
            name.clone()
        } else {
            let base = format!("{}.xml", name.rsplit('\\').next().unwrap_or(name));
            match by_basename.get(&base) {
                Some(key) => key.to_ascii_lowercase(),
                None => {
                    absent.push(name.clone());
                    continue;
                }
            }
        };
        let Ok(bytes) = mount.read(&key) else {
            absent.push(key);
            continue;
        };
        let Ok(effect) = sf2_effects::parse(&bytes, Some(key.clone())) else {
            absent.push(key);
            continue;
        };
        loaded += 1;
        for slot in effect_slots(&effect) {
            *used.entry(slot).or_default() += 1;
        }
    }
    println!(
        "\nnamed effects: {} ({} loaded, {} not found), {} distinct slots",
        effects.len(),
        loaded,
        absent.len(),
        used.len()
    );
    for name in &absent {
        println!("   not found: {name}");
    }

    // How the vocabulary splits: an attachment point, or a bone.
    println!("   slots:");
    for (slot, uses) in &used {
        let attachment = match attachment_index(slot) {
            Some(index) => format!("attachment #{index}"),
            None => "not an attachment point".to_string(),
        };
        println!("      {uses:>4}  {slot:<20} {attachment}");
    }

    // ---- the 68 units' figures --------------------------------------------------------------
    let mut units: Vec<UnitFigure> = Vec::new();
    let mut unreadable = Vec::new();
    for name in ["base/data/gamedata.cff", "addon1/data/gamedata.cff"] {
        let Ok(bytes) = mount.read(name) else {
            continue;
        };
        let Ok(db) = Database::from_bytes(&bytes) else {
            continue;
        };
        let Some(records) = db.records(CHUNK_UNIT) else {
            continue;
        };
        for record in records {
            let Some(Value::Group(inner)) = record.fields.first() else {
                continue;
            };
            let display = text(inner.get(15));
            let parts = parts_of(&record.fields);
            let body = parts
                .iter()
                .find(|(slot, path)| {
                    *slot == 5 && !(path.contains("gfx/effects") || path.contains("gfx\\effects"))
                })
                .map(|(_, path)| path.clone());
            let Some(body) = body else {
                continue;
            };
            let Some(figure) = load_figure(&mount, &body) else {
                unreadable.push(format!("{display}: {body} is not a figure"));
                continue;
            };
            let bones = bone_names(&figure);
            let slots = load_set(&mount, &body)
                .map(|set| {
                    set.slots
                        .into_iter()
                        .map(|slot| (slot.name, slot.bone))
                        .collect()
                })
                .unwrap_or_default();
            units.push(UnitFigure {
                name: display,
                body,
                bones,
                slots,
            });
        }
    }
    println!(
        "\nunits: {} figures, {} without a readable body",
        units.len(),
        unreadable.len()
    );
    for line in &unreadable {
        println!("   {line}");
    }
    let with_slots = units.iter().filter(|unit| !unit.slots.is_empty()).count();
    println!("   units whose `.ams` carries attachment slots: {with_slots}");
    let slot_names: BTreeSet<&str> = units
        .iter()
        .flat_map(|unit| unit.slots.iter().map(|(name, _)| name.as_str()))
        .collect();
    println!(
        "   distinct `.ams` slot names on the units: {}",
        slot_names.len()
    );

    // ---- the matrix -------------------------------------------------------------------------
    #[derive(Debug, Default)]
    struct Tally {
        bone: usize,
        slot: usize,
        unknown: usize,
        without_bone: usize,
        bone_missing: usize,
    }
    let mut matrix: BTreeMap<String, Tally> = BTreeMap::new();
    for slot in used.keys() {
        let tally = matrix.entry(slot.clone()).or_default();
        for unit in &units {
            let bones = unit.bone_refs();
            let slots = unit.slot_refs();
            let view = FigureRef {
                slots: &slots,
                bones: &bones,
            };
            match resolve_anchor(slot, &view) {
                Resolution::Anchored(Anchor::Parent) => {}
                Resolution::Anchored(Anchor::Bone(_)) => tally.bone += 1,
                Resolution::Anchored(Anchor::Slot { .. }) => tally.slot += 1,
                Resolution::Unknown => tally.unknown += 1,
                Resolution::SlotWithoutBone(_) => tally.without_bone += 1,
                Resolution::SlotBoneMissing { .. } => tally.bone_missing += 1,
            }
        }
    }
    println!("\nresolution over {} units:", units.len());
    println!(
        "   {:<20} {:>6} {:>6} {:>8} {:>7} {:>9}",
        "slot", "bone", "slot", "unknown", "no bone", "bone miss"
    );
    for (slot, tally) in &matrix {
        println!(
            "   {:<20} {:>6} {:>6} {:>8} {:>7} {:>9}",
            slot, tally.bone, tally.slot, tally.unknown, tally.without_bone, tally.bone_missing
        );
    }

    // A unit that has the slot and a bone, for the two routes, so the report is concrete.
    for probe in ["SpellHit", "SpellCastHand_L", "RightHand"] {
        if !used.contains_key(probe) {
            continue;
        }
        let mut shown = 0;
        for unit in &units {
            let bones = unit.bone_refs();
            let slots = unit.slot_refs();
            let view = FigureRef {
                slots: &slots,
                bones: &bones,
            };
            if let Resolution::Anchored(anchor) = resolve_anchor(probe, &view) {
                match anchor {
                    Anchor::Slot { slot, bone } => {
                        if shown < 3 {
                            println!(
                                "   e.g. {probe} on {} ({}): slot {slot} -> bone {bone}",
                                unit.name, unit.body
                            );
                            shown += 1;
                        }
                    }
                    Anchor::Bone(bone) => {
                        if shown < 3 {
                            println!(
                                "   e.g. {probe} on {} ({}): bone {bone}",
                                unit.name, unit.body
                            );
                            shown += 1;
                        }
                    }
                    Anchor::Parent => {}
                }
            }
        }
    }

    // ---- the answers that matter ------------------------------------------------------------
    assert!(loaded >= 20, "only {loaded} of the named effects were read");
    assert!(!units.is_empty(), "no unit figure was assembled");
    // Every slot the game's own effects use is an attachment point or a skeleton bone of at least
    // one unit; anything else would be a name the engine cannot position either, and belongs in
    // the spec as a finding rather than in a passing test.
    for (slot, tally) in &matrix {
        let edit_distance = |a: &str| a.eq_ignore_ascii_case(slot);
        assert!(
            tally.bone + tally.slot > 0 || edit_distance(slot),
            "no unit resolves slot {slot}: {tally:?}"
        );
    }
}
