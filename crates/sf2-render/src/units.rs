// SPDX-License-Identifier: GPL-3.0-or-later
//! A world figure's unit record as the figure loader takes it (`SF2-RENDER-UNITS`).
//!
//! Four tables hold units (`SF2-DB-UNITID`). An NPC (9005) and an RTS unit (9006) list their models
//! in the record. An avatar (9028) and a hero (9049) do not: they name a **look** of table 9013
//! (head, hair, animation figure, gender), their body is the chest item they wear and their weapons,
//! shields and helmet are the other worn items.

use sf2_assets::assemble::{UnitParts, SLOT_BODY};
use sf2_data::items::{EquipmentSlot, Item, MODEL_SLOT_BODY};
use sf2_data::tables::{AttackList, Avatar, Hero, NpcUnit, RtsUnit, UnitShare};
use sf2_data::{LayerStack, Record, Value};
use sf2_game::UnitRef;

/// Database chunks: NPC, RTS, avatar and hero units, looks and equipment items.
const NPC: u16 = 9005;
const RTS: u16 = 9006;
const AVATAR: u16 = 9028;
const HERO: u16 = 9049;
const LOOK: u16 = 9013;
const ITEM: u16 = 9001;

/// The body of a look's own parts: slot 6 head, slot 12 hair (`SF2-ASSETS-ASSEMBLY`).
const SLOT_HEAD: u16 = 6;
const SLOT_HAIR: u16 = 12;

/// The `.ams` weapon class of a figure holding nothing (`SF2-ASSETS-RIG`: 5 unarmed).
pub const UNARMED: u32 = 5;

/// Why a unit gives no figure to load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NoFigure {
    /// The entity names no unit.
    NoUnit,
    /// A unit category outside the four tables.
    Category,
    /// The stack holds no record of the unit.
    NoRecord,
    /// The record does not have the shape of its table.
    BadRecord,
    /// The look an avatar or hero names is not in table 9013.
    NoLook,
    /// No model on the body slot: an avatar or hero who wears no chest item, or a unit record
    /// without a slot-5 model.
    NoBody,
}

/// A look of table 9013: the head and hair, the animation figure and the gender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadLook {
    /// 0 male, 1 female.
    pub gender: u8,
    /// The figure whose `.ams` moves the body.
    pub animation_figure: String,
    /// `(slot, model)` of the head and hair.
    pub parts: Vec<(u16, String)>,
}

impl HeadLook {
    /// The view of a decoded 9013 record (`SF2-RENDER-UNITS`): in both versions the gender word is
    /// the one before the animation figure, and the part list follows the figure.
    #[must_use]
    pub fn of(record: &Record) -> Option<Self> {
        let fields = record.fields.as_slice();
        let at = fields.iter().position(|v| matches!(v, Value::Str(_)))?;
        let Value::Str(figure) = fields.get(at)? else {
            return None;
        };
        let Value::U32(gender) = fields.get(at.checked_sub(1)?)? else {
            return None;
        };
        let Value::List(entries) = fields.get(at + 1)? else {
            return None;
        };
        let parts = entries
            .iter()
            .filter_map(|entry| match (entry.get(1), entry.get(3)) {
                (Some(Value::U8(slot)), Some(Value::Str(path))) if !path.is_empty() => {
                    Some((u16::from(*slot), path.clone()))
                }
                _ => None,
            })
            .collect();
        Some(Self {
            gender: u8::try_from(*gender).ok()?,
            animation_figure: figure.clone(),
            parts,
        })
    }
}

/// What a unit is drawn from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitFigure {
    /// The body and the parts, as the figure loader takes them.
    pub parts: UnitParts,
    /// The figure whose `.ams` animates the body; empty means the body's own.
    pub animation_figure: String,
    /// The `.ams` weapon class of what it holds.
    pub weapon: Option<u32>,
}

/// The `.ams` weapon class of an attack kind (`SF2-RENDER-WEAPON`): kinds 1..7 are the classes 0..6
/// (one-handed, two-handed sword, bow, crossbow, staff, unarmed, dagger); other kinds have none.
#[must_use]
pub fn weapon_class(attack_kind: u8) -> Option<u32> {
    (1..=7)
        .contains(&attack_kind)
        .then(|| u32::from(attack_kind) - 1)
}

/// The figure of a unit of any of the four tables.
///
/// `worn` is what an avatar or hero wears, `(equipment slot, item id)`; `None` takes the record's
/// starting equipment. NPC and RTS units ignore it.
///
/// # Errors
///
/// [`NoFigure`] says why there is nothing to load.
pub fn unit_figure(
    stack: &LayerStack,
    unit: UnitRef,
    worn: Option<&[(u16, u32)]>,
) -> Result<UnitFigure, NoFigure> {
    let chunk = unit.chunk().ok_or(NoFigure::Category)?;
    let record = stack.get(chunk, unit.id).ok_or(NoFigure::NoRecord)?.record;
    let share = UnitShare::of(record).ok_or(NoFigure::BadRecord)?;
    let name = share.display_name().unwrap_or("").trim().to_string();
    match chunk {
        NPC | RTS => listed(unit.id, name, chunk, record, &share),
        AVATAR => {
            let avatar = Avatar::of(record).ok_or(NoFigure::BadRecord)?;
            // The word after the version byte is the look (`SF2-RENDER-UNITS`).
            let look = avatar.unknown_0x01().ok_or(NoFigure::BadRecord)?;
            let own: Vec<(u16, u32)> = avatar
                .starting_equipment()
                .iter()
                .map(|e| (e.slot, e.item))
                .collect();
            dressed(stack, unit.id, name, look, worn.unwrap_or(&own))
        }
        HERO => {
            let hero = Hero::of(record).ok_or(NoFigure::BadRecord)?;
            let look = hero.unknown_0x01().ok_or(NoFigure::BadRecord)?;
            let own: Vec<(u16, u32)> = hero
                .starting_equipment()
                .iter()
                .map(|e| (e.slot, e.item))
                .collect();
            dressed(stack, unit.id, name, look, worn.unwrap_or(&own))
        }
        _ => Err(NoFigure::Category),
    }
}

/// An NPC or RTS unit: the record's own model list. Where a unit lists a body per gender, the male
/// one's entries are taken.
fn listed(
    id: u32,
    name: String,
    chunk: u16,
    record: &Record,
    share: &UnitShare<'_>,
) -> Result<UnitFigure, NoFigure> {
    let attachments = share.attachments();
    let slot = |s: u16| s == SLOT_BODY;
    let male_body = attachments
        .iter()
        .any(|a| slot(u16::from(a.slot)) && a.gender == 0);
    let parts = UnitParts::from_parts(
        id,
        name,
        attachments
            .iter()
            .filter(|a| !a.path.is_empty() && (a.gender == 0 || !male_body))
            .map(|a| (u16::from(a.slot), a.path.clone())),
    );
    if parts.body.is_none() {
        return Err(NoFigure::NoBody);
    }
    let attacks = match chunk {
        NPC => NpcUnit::of(record).and_then(|u| u.attacks()),
        _ => RtsUnit::of(record).and_then(|u| u.attacks()),
    };
    Ok(UnitFigure {
        parts,
        animation_figure: share.figure_path().unwrap_or("").to_string(),
        weapon: first_class(attacks),
    })
}

fn first_class(attacks: Option<AttackList<'_>>) -> Option<u32> {
    weapon_class(attacks?.entries().first()?.kind()?)
}

/// An avatar or hero: the look's head and hair, the chest item's body of the look's gender, and the
/// models of the other worn items on their attachment slots (`SF2-DB-ITEM`).
fn dressed(
    stack: &LayerStack,
    id: u32,
    name: String,
    look: u16,
    worn: &[(u16, u32)],
) -> Result<UnitFigure, NoFigure> {
    let look = stack
        .get(LOOK, u32::from(look))
        .and_then(|r| HeadLook::of(r.record))
        .ok_or(NoFigure::NoLook)?;
    let mut body = None;
    let mut hung = Vec::new();
    let mut held: [Option<Option<u32>>; 2] = [None, None];
    for &(slot, item_id) in worn {
        // Item 0 is a generated item, whose spec is not reduced (`SF2-DB-ITEM-GENERATED`).
        let Some(record) = (item_id != 0)
            .then(|| stack.get(ITEM, item_id))
            .flatten()
            .map(|r| r.record)
        else {
            continue;
        };
        let (Some(equipment), Some(item)) =
            (EquipmentSlot::from_number(slot), Item::equipment(record))
        else {
            continue;
        };
        let models = item.models();
        if equipment == EquipmentSlot::Chest {
            body = models
                .iter()
                .find(|m| m.slot == MODEL_SLOT_BODY && m.gender == look.gender)
                .map(|m| m.model.clone());
        }
        for model in &models {
            if model.is_body() || model.model.is_empty() {
                continue;
            }
            let Some(attachment) = model.attachment(equipment) else {
                continue;
            };
            // A model made for the other gender gives way to one made for this gender.
            let twin = |g: u8| models.iter().any(|m| m.slot == model.slot && m.gender == g);
            let wanted = if twin(look.gender) { look.gender } else { 0 };
            if model.gender == wanted {
                hung.push((attachment, model.model.clone()));
            }
        }
        let class = || weapon_class(attack_kind(record)?);
        match equipment {
            EquipmentSlot::MainHand => held[0] = Some(class()),
            EquipmentSlot::OffHand => held[1] = Some(class()),
            _ => {}
        }
    }
    let body = body.ok_or(NoFigure::NoBody)?;
    let pairs = std::iter::once((SLOT_BODY, body))
        .chain(
            look.parts
                .iter()
                .filter(|(slot, _)| matches!(*slot, SLOT_HEAD | SLOT_HAIR))
                .cloned(),
        )
        .chain(hung);
    // The main hand's weapon names the class; without one the off hand's (a bow is worn there);
    // empty hands are unarmed. A weapon of a kind with no class gives none.
    let weapon = match held {
        [Some(Some(main)), _] => Some(main),
        [_, Some(Some(off))] => Some(off),
        [None, None] => Some(UNARMED),
        _ => None,
    };
    Ok(UnitFigure {
        parts: UnitParts::from_parts(id, name, pairs),
        animation_figure: look.animation_figure,
        weapon,
    })
}

/// The kind of an equipment item's first attack: the attack group is the read before the model list
/// (`SF2-DB-ITEM`: version 3 at field 16, version 2 at field 15).
fn attack_kind(record: &Record) -> Option<u8> {
    let at = if record.version == Some(2) { 15 } else { 16 };
    let Value::Group(group) = record.fields.get(at)? else {
        return None;
    };
    AttackList::of(group)?.entries().first()?.kind()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn look(version_two: bool) -> Record {
        let mut fields = vec![Value::U32(43)];
        if version_two {
            fields.push(Value::U8(1));
        }
        fields.extend([
            Value::U32(1),
            Value::U32(1),
            Value::Str("fig/female".into()),
            Value::List(vec![
                vec![
                    Value::U32(43),
                    Value::U8(6),
                    Value::U8(0),
                    Value::Str("fig/head".into()),
                    Value::Str(String::new()),
                ],
                vec![
                    Value::U32(43),
                    Value::U8(12),
                    Value::U8(0),
                    Value::Str("fig/hair".into()),
                    Value::Str(String::new()),
                ],
            ]),
        ]);
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(if version_two { 2 } else { 1 }),
            fields,
        }
    }

    #[test]
    fn a_look_reads_in_both_versions() {
        for two in [false, true] {
            let look = HeadLook::of(&look(two)).unwrap();
            assert_eq!(look.gender, 1);
            assert_eq!(look.animation_figure, "fig/female");
            assert_eq!(
                look.parts,
                [(6, "fig/head".to_string()), (12, "fig/hair".to_string())]
            );
        }
    }

    #[test]
    fn the_attack_kinds_are_the_weapon_classes_from_one() {
        assert_eq!(weapon_class(0), None);
        assert_eq!(weapon_class(1), Some(0));
        assert_eq!(weapon_class(3), Some(2));
        assert_eq!(weapon_class(6), Some(UNARMED));
        assert_eq!(weapon_class(7), Some(6));
        assert_eq!(weapon_class(9), None);
    }
}
