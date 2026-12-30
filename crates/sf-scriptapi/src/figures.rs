// SPDX-License-Identifier: GPL-3.0-or-later
//! Script actions that rebuild or move a figure (SCRIPT-02-03): the owner, the unit, a worn
//! item, a held position, a teleport and a clan's attack. Each states the engine's command
//! handler; the world is changed through `sf_game::World`'s own operations.

use sf_game::figure::{figure_flags, Cell};
use sf_game::World;

/// The clan a player-owned figure gets: 28 plus the player's race byte (record +0x14E of the
/// player table, 0x00678D30); the campaign player's race byte is 0 ([trace T-001] the avatar's
/// clan is 28, FIG-STAT-T3).
pub const PLAYER_CLAN_BASE: u8 = 28;

fn alive(world: &World, slot: u16) -> bool {
    world
        .figure(slot)
        .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
}

/// `CGdsFigureChangeOwner` (command 0xFD0 -> 0x006FCB0F): the figure's owner becomes `owner`
/// and, for a player, its clan becomes the player's (so it fights for the player); owner 0 gives
/// it back to the npcs with clan 0. Draft: the race counters and the player's unit list
/// (0x00726E40, 0x00727F20) are not modelled.
pub fn change_owner(world: &mut World, slot: u16, owner: u16) {
    if !alive(world, slot) {
        return;
    }
    if let Some(f) = world.figure_mut(slot) {
        f.owner = owner;
        f.clan = if owner == 0 { 0 } else { PLAYER_CLAN_BASE };
    }
}

/// `CGdsFigureChangeUnit` (command 0xFDB -> 0x00700C45): the figure becomes `unit`: worn items,
/// attribute blocks and weapons are built from the unit table as for a new figure of the unit
/// (FIG-STAT-T2), the level too when `change_level` is set; the current life and mana stay
/// (clamped to the new maxima), and the figure starts idle. The npc id, owner, clan, cell, flags,
/// **race** and scale stay. Without a unit table, or for a unit it lacks, nothing changes.
///
/// The **race** is not written by the rebuild: 0x00700C45 and the writers it calls store the unit
/// id, the level, the stat words and the equipment, and none writes record +0x1A (`0x006B6DD0`,
/// whose only callers are the creations 0x006F6082/0x0070002E and `ChangeRace` 0x006FCC35).
/// RTS-01-127 reads it the same way: a changed figure keeps its old race byte, so `ChangeUnit`
/// cannot turn an NPC hostile through a new unit row.
///
/// The rebuild stamps the figure's **kind**: 11 (0x006B7110 with the constant 0xB) and 17 when the
/// unit is a merchant (`0x0066C790` -> 0x006B7110 with 0x11) - the same pair
/// [`UnitCatalog::build_figure`] writes for a new figure, so the changed figure fights as its new
/// kind (battle.rs' civilian skip reads it). The **head** is not written by the rebuild:
/// 0x00700C45 never reaches record +0xB6, which only figure creation (0x006F6082 -> 0x006B6B30,
/// from the creature row's `Head`) and a save's load (0x006B3600) write, so a changed figure keeps
/// its old head (SCRIPT-02-03, FIG-STAT-T4).
pub fn change_unit(world: &mut World, slot: u16, unit: u16, change_level: bool) {
    if !alive(world, slot) {
        return;
    }
    let Some(units) = world.units.clone() else {
        return;
    };
    let Some(old) = world.figure(slot).cloned() else {
        return;
    };
    let Some(mut built) = units.build_figure(unit, old.cell, old.owner, old.npc_id) else {
        return;
    };
    if !change_level {
        built.level = old.level;
        units.derive_life_mana(&mut built, false);
    }
    // The rebuild re-arms both weapon blocks after the level is settled (0x00700C45 ->
    // 0x006F7CEE, the experience table 0x0066F170): `build_figure` armed them at the new row's
    // level, so without this a kept level fights with the row's damage (SCRIPT-02-03).
    units.rearm(&mut built);
    // 0x00700C45's tail scales the armour with the figure's own race byte (0x006795B0),
    // which the rebuild leaves as it was (old.race), at the level the figure ends with
    // (FIG-JOB-47): the new row's or the kept one.
    let race = world.engine_race(old.race);
    if let Some(base) = units.placed_armor_base(unit, built.level, race) {
        built.stats.armor.base = base;
    }
    let life = old.stats.life.current().max(0) as u16;
    let mana = old.stats.mana.current().max(0) as u16;
    if let Some(f) = world.figure_mut(slot) {
        f.unit_id = built.unit_id;
        // The race is the figure's own: 0x00700C45 writes no +0x1A (RTS-01-127), so `f.race` is
        // deliberately left alone.
        // The unit row's scaling (record +515, `units.rs`): a changed unit also changes size.
        f.scale = built.scale;
        f.level = built.level;
        f.stats = built.stats;
        f.equipment = built.equipment;
        f.melee = built.melee;
        f.ranged = built.ranged;
        f.range_min = built.range_min;
        f.range_max = built.range_max;
        // The kind: 0x00700C45 calls 0x006B7110 with 0xB before the rebuild and with 0x11 after it
        // for a merchant unit (0x0066C790), so the changed figure's kind is the new unit's
        // (SCRIPT-02-03). Without it an ex-civilian stayed a civilian and the battle check skipped
        // it. The head is deliberately left alone: the engine's rebuild never writes record +0xB6.
        f.job.task = built.job.task;
        let max_life = f.stats.life.max();
        f.stats.life.used = max_life - life.min(max_life);
        let max_mana = f.stats.mana.max();
        f.stats.mana.used = max_mana - mana.min(max_mana);
    }
    // The rebuild empties the action slots and fills them with the new unit's spells at the level
    // the figure has now, by the race it keeps (0x006FCCB1 -> 0x00700C45 -> 0x006F7C2B).
    world.give_unit_spells(slot);
    world.start_idle(slot);
}

/// `CGdsFigureChangeEquip` (command 0xFDC -> 0x006FCA93): an npc figure (one with an npc id)
/// wears `item` in equipment slot `at`; its blocks follow the item (FIG-STAT-07). Draft: the
/// engine's re-derivation after the change is not read.
pub fn change_equipment(world: &mut World, slot: u16, at: u8, item: u16) {
    if !alive(world, slot) || world.figure(slot).is_some_and(|f| f.npc_id == 0) {
        return;
    }
    let Some(units) = world.units.clone() else {
        if let Some(held) = world
            .figure_mut(slot)
            .and_then(|f| f.equipment.get_mut(usize::from(at)))
        {
            *held = item;
        }
        return;
    };
    if let Some(f) = world.figure_mut(slot) {
        units.equip(f, at, item);
    }
}

/// `CGdsFigureHoldPosition` (command 0xFFA -> 0x006FC8AE): the figure's validity test first
/// (0x006F98A2: the figure id is set, it is owned, and it is not untargetable), then the order
/// cancel's empty base point (`0x006CF120` writes the zero cell into `0x006B67C0`), then job 3
/// (`0x006F0EF0` with the third field 3, which ends in the kind's own dispatch,
/// `0x006DF980`: kinds 9-12 -> job 42, kind 2 -> job 1, ...), and last the AI byte: `FreeWill`
/// 0 clears bits 0x88 of record +510 (`0x006AE760` AND-NOT), non-zero sets them (`0x006CB260`
/// OR). The base point is *emptied*, not set to the cell the figure stands on: the give-up
/// (`0x006F471A`) reads an empty base point as "stand down here" (0x006E3920) and never starts
/// the walk home (job 6) - that is how a held figure "keeps its position even in fights"
/// (`P107/n5840.lua`'s own comment). The bits are the record byte `Figure::ai_flags`; the
/// engine's own readers of the pair were not found (bit 0x80 alone is read by the VIP-target
/// refusal, 0x0075AECF / 0x007609BC, bit 0x08 by the group code, 0x006CB5DD).
pub fn hold_position(world: &mut World, slot: u16, free_will: bool) {
    if !hold_position_valid(world, slot) {
        return;
    }
    if let Some(f) = world.figure_mut(slot) {
        f.destination = Cell::default();
        let bits = sf_game::ai::ai_flags::ORDER_CLEARS;
        if free_will {
            f.ai_flags |= bits;
        } else {
            f.ai_flags &= !bits;
        }
    }
    world.start_idle(slot);
}

/// `0x006F98A2`, the validity test in front of `CGdsFigureHoldPosition`: the figure is in a
/// used slot (`0x00679C30`, owner != 0xFFFF), is not dead or reserved-only (`0x005BE4D0`: flags
/// `0x0A` clear) and is not a summoned pet (kind 12, `0x00679F10`). Rest239: a free, dead,
/// reserved or pet figure is left untouched by the order.
fn hold_position_valid(world: &World, slot: u16) -> bool {
    slot != 0
        && world.figure(slot).is_some_and(|f| {
            !f.is_free()
                && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                && f.job.task != sf_game::figure::KIND_PET
        })
}

/// `CGdsAvatarTeleport` (command 0xFEC -> 0x007580B0): the avatar is put on the first free
/// place around `to` (the placement search 0x0074E9A0, `World::spawn_cell`) and stands.
pub fn teleport(world: &mut World, slot: u16, to: Cell) {
    if !alive(world, slot) {
        return;
    }
    let Some(cell) = world.spawn_cell(to, &[]) else {
        return;
    };
    if let Some(f) = world.figure_mut(slot) {
        f.cell = cell;
        f.destination = cell;
    }
    world.start_idle(slot);
}

/// `CGdsClanAttack{Number, SourceClan, TargetX, TargetY, WalkMode}` (command 0xFE6): up to
/// `number` live figures of the clan go to the target point. Draft: the engine's AI picks the
/// units and attacks on the way; here the first live members in slot order walk (run for walk
/// mode 1).
pub fn clan_attack(world: &mut World, number: usize, clan: u8, to: Cell, run: bool) {
    let skip = figure_flags::DEAD | figure_flags::RESERVED_ONLY;
    let members: Vec<u16> = world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.flags & skip == 0 && f.clan == clan)
        .map(|(i, _)| i)
        .take(number)
        .collect();
    for i in members {
        world.order_walk(i, to, run);
    }
}
