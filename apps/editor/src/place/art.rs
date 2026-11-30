// SPDX-License-Identifier: GPL-3.0-or-later
//! The models the place editor draws: a unit's figure, and the caches that keep them.
//!
//! # Which model a unit shows (FIG-STAT-T4)
//!
//! A placed unit's type is a chunk-2024 `UnitID` (`0xC`'s `+6` word, `sf_map`'s
//! `ObjectPlacement::unit_id`). Its body is dressed the way the game dresses a figure:
//!
//! 1. the unit's row (`units`, 2024) names its creature (`CreoID`);
//! 2. the creature row (`creature_parameters`, 2005) carries the **race** (`Race`, RACE-01-16's
//!    numbering) and the **size** (`Scaling`, a percent clamped to 50..=200, FIG-STAT-T4 rule 6);
//! 3. the unit's equipment (`unit_equipment`, 2025) fills the 16 slots;
//! 4. `sf_render::Art::dress` turns that into the body and item meshes, and
//!    `FigureModel::load` reads them ([`crate::preview::model`] does the same for the preview).
//!
//! The model is posed once at **yaw 0** (its authored facing) and the map record's angle becomes
//! the node's turn, so a rotated entity costs a matrix and not a re-pose.
//!
//! The cache is per editor session, so a scene rebuild (a height stroke, a view-mode change) does
//! not re-read a model's meshes and clips.

use std::collections::BTreeMap;

use sf_data::Database;
use sf_game::Figure;
use sf_render::{Art, ClipKind, FigureModel, HeroLook};

/// `units` (chunk 2024, `UnitID`).
pub const UNITS: u16 = 2024;
/// `creature_parameters` (chunk 2005, `CreoID`).
pub const CREATURES: u16 = 2005;
/// `unit_equipment` (chunk 2025, `UnitID` + `SlotType`).
pub const UNIT_EQUIPMENT: u16 = 2025;
/// The figure's 16 equipment slots (FIG-STAT-T2).
pub const SLOTS: usize = 16;

/// The idle pose's clip: the game plays a figure's idle movie looped, and the editor freezes it at
/// its first moment.
pub const POSE: Option<ClipKind> = Some(ClipKind::Idle);

/// A unit's dressing: what the game's figure creator reads from the database.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// The unit row.
    pub unit: u16,
    /// Its creature row's race (`1` human … `6` dark elf, RACE-01-16).
    pub race: u8,
    /// Its 16 worn slots.
    pub equipment: [u16; SLOTS],
    /// The creature row's `Scaling` as a factor (clamped 0.5..=2.0; `0` when the row has none and
    /// the art's own unit scale applies).
    pub scale: f32,
}

/// Read a unit's dressing from the database; `None` when the unit row is absent.
pub fn look(database: &Database, unit: u16) -> Option<Look> {
    let units = database.table(UNITS)?;
    let record = units.find_u16("UnitID", unit).into_iter().next()?;
    let creo = record.u16("CreoID");
    let creature = creo.and_then(|creo| {
        database
            .table(CREATURES)?
            .find_u16("CreoID", creo)
            .into_iter()
            .next()
    });
    let race = creature.and_then(|row| row.u8("Race")).unwrap_or(0);
    let scale = creature
        .and_then(|row| row.u16("Scaling"))
        .filter(|percent| *percent != 0)
        .map(|percent| f32::from(percent.clamp(50, 200)) / 100.0)
        .unwrap_or(0.0);
    Some(Look {
        unit,
        race,
        equipment: worn(database, unit),
        scale,
    })
}

/// The 16 slots a unit wears, from its `unit_equipment` rows.
fn worn(database: &Database, unit: u16) -> [u16; SLOTS] {
    let mut slots = [0u16; SLOTS];
    let Some(table) = database.table(UNIT_EQUIPMENT) else {
        return slots;
    };
    for row in table.iter() {
        if row.u16("UnitID") != Some(unit) {
            continue;
        }
        let Some(slot) = row.u8("SlotType").map(usize::from) else {
            continue;
        };
        let Some(item) = row.u16("ItemID") else {
            continue;
        };
        if let Some(at) = slots.get_mut(slot) {
            *at = item;
        }
    }
    slots
}

/// The device-independent model cache: one `FigureModel` per unit type, `None` when the art has
/// no mesh for it (so a map full of one kind of failed unit does not re-read anything).
#[derive(Default)]
pub struct FigureCache {
    models: BTreeMap<u16, Option<FigureModel>>,
}

impl FigureCache {
    /// The model of one unit type, loaded on first use.
    pub fn model(&mut self, art: &Art, database: &Database, unit: u16) -> Option<&FigureModel> {
        let entry = self
            .models
            .entry(unit)
            .or_insert_with(|| load_model(art, database, unit));
        entry.as_ref()
    }

    /// How many unit types the cache holds (a test and the perf note).
    pub fn len(&self) -> usize {
        self.models.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }
}

/// Load one unit's model: the game's dressing rule, then the figure's meshes, clips and textures.
fn load_model(art: &Art, database: &Database, unit: u16) -> Option<FigureModel> {
    let look = look(database, unit)?;
    let figure = Figure {
        unit_id: look.unit,
        race: look.race,
        equipment: look.equipment,
        ..Figure::default()
    };
    let recipe = art.dress(&figure, HeroLook::default())?;
    let model = FigureModel::load(art, &recipe).ok()?;
    let scale = if look.scale > 0.0 {
        look.scale
    } else {
        art.unit_scale(look.unit)
    };
    Some(model.with_scale(scale))
}

/// The vertices of a unit's model in its idle pose at yaw 0, or its bind pose when the model ships
/// no idle clip.
pub fn posed(model: &FigureModel) -> Vec<sf_render::Vertex> {
    let kind = if model.clip(ClipKind::Idle).is_some() {
        POSE
    } else {
        None
    };
    model.pose_looped(kind, 0.0, 0.0)
}
