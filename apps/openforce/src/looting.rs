// SPDX-License-Identifier: GPL-3.0-or-later
//! Looting from the player's side: which corpse a click means and whether the original lets the
//! player loot it (`docs/spec/LOOT-01.md` LOOT-01-7).
//!
//! The rule is the figure-loot mouse behaviour's (`CUiMouseBehaviourFigureLoot`, 0x00A3B030 and
//! 0x006F98FC): a corpse can be looted when it has loot and no dialog, one of the player's own
//! live figures stands within 7 steps of it, and no enemy stands within 12 steps. Everything
//! here only reads the world; the order itself goes in through [`World::order_loot`].

use sf_game::figure::figure_flags;
use sf_game::{Cell, Figure, World};

/// The player's nearest own figure must be closer than this (octile steps, 0x006F98FC: `< 8`).
pub const OWN_RANGE: u32 = 8;
/// An enemy this close (octile steps, `< 13`) forbids looting.
pub const ENEMY_RANGE: u32 = 13;
/// How far from the picked ground cell a corpse still counts as clicked (draft: a figure is drawn
/// above its cell, so the ray meets the ground beside it).
pub const PICK_SLACK: u32 = 2;

/// How close (in cells, either axis) the hero must be to a chest to open it (draft: the
/// original's object-loot reach, `CUiMouseBehaviourObjectLoot` 0x00A38DB0, is not read).
pub const CHEST_REACH: u32 = 3;

/// A map object with a loot table (chunk 2065): a chest. Its items are rolled when the map is built
/// (LOOT-01-9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chest {
    /// The engine's handle of the object in the save (its loot store key, SAVE-01-T4).
    pub handle: u16,
    /// The chunk-2050 object id the map placed.
    pub object: u16,
    /// The cell the map placed it on.
    pub cell: Cell,
    /// What it still holds; empty until rolled.
    pub items: Vec<u16>,
    /// Whether the drop has been rolled (a chest is rolled once).
    pub rolled: bool,
}

/// The chests of a map: its world objects whose object id has rows in the object-loot table.
pub fn chests_in(doc: &sf_map::MapDocument, catalog: Option<&sf_game::LootCatalog>) -> Vec<Chest> {
    let Some(catalog) = catalog else {
        return Vec::new();
    };
    let handles = sf_gamesave::fresh::placed_object_handles(doc);
    doc.views
        .world_objects
        .iter()
        .zip(handles)
        .filter(|(o, _)| !catalog.object_slots(o.object_type).is_empty())
        .filter_map(|(o, handle)| {
            Some(Chest {
                handle: handle?,
                object: o.object_type,
                cell: Cell::new(o.id_low, o.id_high),
                items: Vec::new(),
                rolled: false,
            })
        })
        .collect()
}

/// The cells of the chests the `LootTreasure` shimmer draws on (LOOT-01-10, the corpses' rule):
/// a chest glows while the world's own loot store holds something for it, all the time - not
/// only once its window has copied the items (`Chest::items` stays empty until the chest is
/// opened, which the first cut filtered on; r63c world).
pub fn glowing_chests(chests: &[Chest], world: &World) -> Vec<Cell> {
    chests
        .iter()
        .filter(|c| {
            world
                .loot
                .chest_items(c.handle)
                .is_some_and(|items| !items.is_empty())
        })
        .map(|c| c.cell)
        .collect()
}

/// [`chests_in`] for a map that may not have loaded.
pub fn chests_in_doc(
    doc: Option<&sf_map::MapDocument>,
    catalog: Option<&sf_game::LootCatalog>,
) -> Vec<Chest> {
    doc.map_or_else(Vec::new, |d| chests_in(d, catalog))
}

/// Read a chest's contents from the world's loot state. Chests are rolled when the map is built
/// ([`sf_game::LootState::roll_chests`]) or loaded from the save; opening never rolls. A chest the
/// world does not hold yet is empty.
pub fn load_chest(world: &World, chest: &mut Chest) {
    chest.rolled = true;
    chest.items = world
        .loot
        .chest_items(chest.handle)
        .map_or_else(Vec::new, <[u16]>::to_vec);
}

/// Why a corpse cannot be looted now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing to take (no loot flag, or the corpse talks).
    NoLoot,
    /// None of the player's figures is close enough.
    TooFar,
    /// A hostile figure is near.
    EnemiesNear,
}

/// The engine's step distance between two cells: the longer axis plus 13/32 of the shorter
/// (0x00699EB0).
pub fn octile(a: Cell, b: Cell) -> u32 {
    let dx = u32::from(a.x.abs_diff(b.x));
    let dy = u32::from(a.y.abs_diff(b.y));
    let (long, short) = if dx >= dy { (dx, dy) } else { (dy, dx) };
    long + ((short * 13) >> 5)
}

fn alive(f: &Figure) -> bool {
    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
}

/// Whether `other` is an enemy of the player whose figure is `hero`.
fn hostile(world: &World, hero: &Figure, other: &Figure) -> bool {
    match world.battle.as_ref() {
        Some(rules) => rules.hostile(hero, other, |m| world.master_race(m)),
        // Without the faction tables: unowned figures that are not story characters (draft).
        None => other.owner == 0 && other.npc_id == 0,
    }
}

/// Whether `other` is an enemy of the player whose figure is `hero` (the marks colour by it).
pub fn is_hostile(world: &World, hero: &Figure, other: &Figure) -> bool {
    hostile(world, hero, other)
}

/// Whether the player of `hero` may loot `corpse` now.
pub fn check(world: &World, hero: u16, corpse: u16) -> Result<(), Refusal> {
    let (Some(me), Some(dead)) = (world.figure(hero), world.figure(corpse)) else {
        return Err(Refusal::NoLoot);
    };
    if dead.is_free()
        || !dead.has_flag(figure_flags::HAS_LOOT)
        || dead.has_flag(figure_flags::HAS_DIALOG)
    {
        return Err(Refusal::NoLoot);
    }
    let near_own = world
        .figures()
        .any(|(_, f)| alive(f) && f.owner == me.owner && octile(f.cell, dead.cell) < OWN_RANGE);
    if !near_own {
        return Err(Refusal::TooFar);
    }
    if enemies_near(world, hero, corpse) {
        return Err(Refusal::EnemiesNear);
    }
    Ok(())
}

/// The figure of the hero's player that loots `corpse` without walking: the hero when it is in
/// reach, else the nearest other live own figure inside [`OWN_RANGE`] (0x006F98FC: any figure
/// of the player counts, LOOT-01-17). `None` when none is close enough.
pub fn looter_for(world: &World, hero: u16, corpse: u16) -> Option<u16> {
    let (me, dead) = (world.figure(hero)?, world.figure(corpse)?);
    world
        .figures()
        .filter(|(_, f)| alive(f) && f.owner == me.owner && octile(f.cell, dead.cell) < OWN_RANGE)
        .min_by_key(|(i, f)| (*i != hero, octile(f.cell, dead.cell), *i))
        .map(|(i, _)| i)
}

/// Whether a live enemy of the hero's player stands within [`ENEMY_RANGE`] steps of the corpse.
pub fn enemies_near(world: &World, hero: u16, corpse: u16) -> bool {
    let (Some(me), Some(dead)) = (world.figure(hero), world.figure(corpse)) else {
        return false;
    };
    world.figures().any(|(i, f)| {
        i != corpse && alive(f) && hostile(world, me, f) && octile(f.cell, dead.cell) < ENEMY_RANGE
    })
}

/// Whether a live enemy of the hero's player stands within [`ENEMY_RANGE`] steps of a chest on
/// `cell` (the rule of [`enemies_near`], with the chest's cell for the corpse's).
pub fn enemies_near_cell(world: &World, hero: u16, cell: Cell) -> bool {
    let Some(me) = world.figure(hero) else {
        return false;
    };
    world.figures().any(|(i, f)| {
        i != hero && alive(f) && hostile(world, me, f) && octile(f.cell, cell) < ENEMY_RANGE
    })
}

/// The figure of the hero's player that opens the chest on `cell` within `reach` steps: the
/// hero when it is in reach, else the nearest other live own figure (the corpse rule, LOOT-01-17:
/// the loot is the player's, not the avatar's). `None` when no own figure is that close.
pub fn chest_taker_within(world: &World, hero: u16, cell: Cell, reach: u32) -> Option<u16> {
    let me = world.figure(hero)?;
    world
        .figures()
        .filter(|(_, f)| alive(f) && f.owner == me.owner && octile(f.cell, cell) <= reach)
        .min_by_key(|(i, f)| (*i != hero, octile(f.cell, cell), *i))
        .map(|(i, _)| i)
}

/// [`chest_taker_within`] at the chest's own reach, [`CHEST_REACH`].
pub fn chest_taker(world: &World, hero: u16, cell: Cell) -> Option<u16> {
    chest_taker_within(world, hero, cell, CHEST_REACH)
}

/// Whether the player of `hero` can open the chest on `cell` now: any own live figure is within
/// [`CHEST_REACH`] and no enemy is near ([`enemies_near_cell`]). The chest hover box is green by it.
pub fn chest_openable(world: &World, hero: u16, cell: Cell) -> bool {
    chest_taker(world, hero, cell).is_some() && !enemies_near_cell(world, hero, cell)
}

/// The corpse with loot nearest to a picked ground cell, within [`PICK_SLACK`] cells.
pub fn corpse_at(world: &World, cell: Cell) -> Option<u16> {
    world
        .figures()
        .filter(|(_, f)| {
            !f.is_free()
                && f.has_flag(figure_flags::DEAD)
                && f.has_flag(figure_flags::HAS_LOOT)
                && sf_game::handlers::chebyshev(f.cell, cell) <= PICK_SLACK
        })
        .min_by_key(|(i, f)| (octile(f.cell, cell), *i))
        .map(|(i, _)| i)
}

/// What a right click on a picked ground cell means (INPUT-01-03..07, by what is there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A corpse with loot: take the loot (checked by [`check`]).
    Corpse(u16),
    /// A figure with a dialog: walk up and talk (job 110).
    Npc(u16),
    /// A merchant: its window opens within [`sf_game::trade::REACH`] steps (INPUT-01-05,
    /// ITEM-01-8).
    Merchant(u16),
    /// A live figure the click attacks (job 125): a hostile one, or any other than the avatar
    /// while the player's attack-anything modifier is held (command `0xFB8`'s `all` byte).
    Enemy(u16),
    /// A building the click attacks (job 141, COMBAT-01-14): one of another side, or - with the
    /// modifier - one of the player's own or an ally's.
    Building(u16),
    /// Nothing special: walk (job 38).
    Ground,
}

/// What a right click means for the player of `hero`. `picked` is the figure under the cursor
/// by screen proximity (a figure is drawn above its cell, so the ground cell alone misses it);
/// `cell` is the picked ground cell. `attackers` is the ordered group whose attack validators the
/// building branch ORs (0x00A3A880 asks slot 6 for each selected figure, INPUT-01-41): a building
/// the avatar alone may not attack is still an attack target while another selected figure may.
///
/// `attack_all` is the owner's attack-anything shortcut (**ours**, a PARITY deviation): the
/// engine's select tool registers the plain figure attack, the Ctrl forced cursor and the plain
/// building attack but **not** `CUiMouseBehaviourFigureAttackAll` or `...BuildingAttackAll`
/// (0x00A3C350's pushes, INPUT-01-39), so the original's player cannot set command `0xFB8`'s
/// third byte; ours keeps Alt for it (owner 2026-11-30), which is why every live figure and every
/// standing building becomes an attack target here.
pub fn classify(
    world: &World,
    hero: u16,
    cell: Cell,
    picked: Option<u16>,
    attackers: &[u16],
    attack_all: bool,
) -> Target {
    let figure = picked.filter(|slot| *slot != hero).and_then(|slot| {
        let f = world.figure(slot)?;
        (!f.is_free()).then_some((slot, f))
    });
    if let Some((slot, f)) = figure {
        if f.has_flag(figure_flags::DEAD) {
            if f.has_flag(figure_flags::HAS_LOOT) {
                return Target::Corpse(slot);
            }
        } else if alive(f) {
            if attack_all {
                return Target::Enemy(slot);
            }
            // A figure that fights is no talk target (0x0069A020, DIALOG-01-27): the click goes
            // on to the behaviours below.
            if f.has_flag(figure_flags::HAS_DIALOG)
                && f.npc_id != 0
                && world.talk_target_valid(slot)
            {
                return Target::Npc(slot);
            }
            if world.merchant_of_figure(slot).is_some() {
                return Target::Merchant(slot);
            }
            if world.figure(hero).is_some_and(|me| hostile(world, me, f)) {
                return Target::Enemy(slot);
            }
        }
    }
    if let Some(building) = world.building_at(cell) {
        let stands = world
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health > 0);
        if attackers
            .iter()
            .any(|slot| world.building_attackable(*slot, building))
            || (attack_all && stands)
        {
            return Target::Building(building);
        }
    }
    match corpse_at(world, cell) {
        Some(corpse) => Target::Corpse(corpse),
        None => Target::Ground,
    }
}

/// The notice for a refused loot click (draft wording; the engine's string ids are not read).
pub fn refusal_text(why: Refusal) -> &'static str {
    match why {
        Refusal::NoLoot => "There is nothing to loot",
        Refusal::TooFar => "Too far away to loot",
        Refusal::EnemiesNear => "Enemies are near",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_game::{JobTable, MapGrid};

    fn figure(owner: u16, cell: Cell, flags: u32) -> Figure {
        Figure {
            owner,
            cell,
            flags,
            ..Figure::default()
        }
    }

    fn world_with(hero: Cell, corpse: Cell, others: &[(u16, Cell)]) -> World {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.insert(1, figure(1, hero, 0));
        w.insert(
            2,
            figure(0, corpse, figure_flags::DEAD | figure_flags::HAS_LOOT),
        );
        for (n, (owner, cell)) in others.iter().enumerate() {
            w.insert(10 + n as u16, figure(*owner, *cell, 0));
        }
        w
    }

    /// O5-28: a chest opens for ANY own live figure in reach, the avatar far away or not
    /// selected; a hostile or dead figure never opens it; the avatar leads when it is in reach.
    #[test]
    fn a_chest_opens_for_any_own_figure_in_reach_not_only_the_avatar() {
        let chest = Cell::new(20, 20);
        // The avatar (slot 1) is far away; an own soldier (slot 10) stands beside the chest.
        let w = world_with(
            Cell::new(2, 2),
            Cell::new(40, 40),
            &[(1, Cell::new(21, 20))],
        );
        assert_eq!(chest_taker(&w, 1, chest), Some(10));
        assert!(chest_openable(&w, 1, chest));
        // A figure of another owner does not count.
        let w = world_with(
            Cell::new(2, 2),
            Cell::new(40, 40),
            &[(5, Cell::new(21, 20))],
        );
        assert_eq!(chest_taker(&w, 1, chest), None);
        assert!(!chest_openable(&w, 1, chest));
        // A dead own figure does not count either.
        let mut w = world_with(Cell::new(2, 2), Cell::new(40, 40), &[]);
        w.insert(11, figure(1, Cell::new(21, 20), figure_flags::DEAD));
        assert_eq!(chest_taker(&w, 1, chest), None);
        // The avatar in reach takes it before a nearer soldier.
        let w = world_with(
            Cell::new(22, 20),
            Cell::new(40, 40),
            &[(1, Cell::new(20, 20))],
        );
        assert_eq!(chest_taker(&w, 1, chest), Some(1));
        // Edge: 3 steps is in, 4 is out.
        let w = world_with(Cell::new(23, 20), Cell::new(40, 40), &[]);
        assert_eq!(chest_taker(&w, 1, chest), Some(1));
        let w = world_with(Cell::new(24, 20), Cell::new(40, 40), &[]);
        assert_eq!(chest_taker(&w, 1, chest), None);
    }

    #[test]
    fn the_step_distance_is_the_long_axis_plus_a_share_of_the_short_one() {
        assert_eq!(octile(Cell::new(0, 0), Cell::new(8, 0)), 8);
        assert_eq!(octile(Cell::new(0, 0), Cell::new(8, 8)), 8 + 3);
        assert_eq!(octile(Cell::new(3, 9), Cell::new(3, 9)), 0);
    }

    #[test]
    fn a_corpse_is_lootable_only_close_by_and_without_enemies() {
        let near = world_with(Cell::new(10, 10), Cell::new(14, 10), &[]);
        assert_eq!(check(&near, 1, 2), Ok(()));
        let far = world_with(Cell::new(10, 10), Cell::new(30, 10), &[]);
        assert_eq!(check(&far, 1, 2), Err(Refusal::TooFar));
        // The edge: 7 steps is in, 8 is out.
        let edge = world_with(Cell::new(10, 10), Cell::new(17, 10), &[]);
        assert_eq!(check(&edge, 1, 2), Ok(()));
        let out = world_with(Cell::new(10, 10), Cell::new(18, 10), &[]);
        assert_eq!(check(&out, 1, 2), Err(Refusal::TooFar));
        let hostile = world_with(
            Cell::new(10, 10),
            Cell::new(14, 10),
            &[(0, Cell::new(14, 20))],
        );
        assert_eq!(check(&hostile, 1, 2), Err(Refusal::EnemiesNear));
        let beyond = world_with(
            Cell::new(10, 10),
            Cell::new(14, 10),
            &[(0, Cell::new(14, 30))],
        );
        assert_eq!(check(&beyond, 1, 2), Ok(()));
    }

    #[test]
    fn a_corpse_without_loot_or_with_a_dialog_is_refused() {
        let mut w = world_with(Cell::new(10, 10), Cell::new(12, 10), &[]);
        w.figure_mut(2).unwrap().flags = figure_flags::DEAD;
        assert_eq!(check(&w, 1, 2), Err(Refusal::NoLoot));
        w.figure_mut(2).unwrap().flags =
            figure_flags::DEAD | figure_flags::HAS_LOOT | figure_flags::HAS_DIALOG;
        assert_eq!(check(&w, 1, 2), Err(Refusal::NoLoot));
    }

    #[test]
    fn a_click_finds_the_nearest_corpse_with_loot_within_the_slack() {
        let w = world_with(Cell::new(10, 10), Cell::new(14, 10), &[]);
        assert_eq!(corpse_at(&w, Cell::new(15, 11)), Some(2));
        assert_eq!(corpse_at(&w, Cell::new(20, 20)), None);
    }

    /// pt-lia L4 (DIALOG-01-27): a figure with a dialog that fights is no talk click.
    #[test]
    fn a_click_on_a_fighting_figure_with_a_dialog_is_no_talk() {
        let mut w = world_with(Cell::new(10, 10), Cell::new(40, 40), &[]);
        let mut npc = figure(0, Cell::new(12, 10), figure_flags::HAS_DIALOG);
        npc.npc_id = 9;
        npc.job.id = sf_game::JobId(42);
        w.insert(3, npc.clone());
        assert_eq!(
            classify(&w, 1, Cell::new(12, 10), Some(3), &[1], false),
            Target::Npc(3),
            "a standing figure with a dialog is talked to"
        );
        npc.job.id = sf_game::JobId(40);
        w.insert(3, npc);
        assert_ne!(
            classify(&w, 1, Cell::new(12, 10), Some(3), &[1], false),
            Target::Npc(3),
            "a fighting one is not"
        );
    }

    /// **Ours** (owner 2026-11-30, a PARITY deviation): Alt + right click sets command `0xFB8`'s
    /// attack-anything byte, so a non-hostile figure and the player's own building are attack
    /// targets. The engine's select tool constructs `CUiMouseBehaviourFigureAttackAll` and
    /// `...BuildingAttackAll` but never registers them (0x00A3C350's pushes, INPUT-01-39), so the
    /// original's player cannot set that byte; the click path is ours.
    ///
    /// The building branch asks the **selection** (0x00A3A880 ORs slot 6 per selected figure), so
    /// a building the hero alone may not attack is a target while another selected figure may.
    #[test]
    fn the_attack_anything_shortcut_makes_a_non_hostile_figure_and_a_building_targets() {
        use sf_game::rts::construction::{building_flags, BuildingRecord};
        let cell = Cell::new(12, 10);
        let mut w = world_with(Cell::new(10, 10), Cell::new(40, 40), &[(1, cell)]);
        // Figure 10 is a friend (owner 1, the hero's own).
        assert_eq!(
            classify(&w, 1, cell, Some(10), &[1], false),
            Target::Ground,
            "a friend is no attack target without the modifier"
        );
        assert_eq!(
            classify(&w, 1, cell, Some(10), &[1], true),
            Target::Enemy(10),
            "the shortcut makes it one"
        );
        // A building of the hero's own side stands on the clicked cell.
        w.rts.records.insert(
            7,
            BuildingRecord {
                cell,
                owner: 1,
                kind: 1,
                health: 100,
                life_current_max: 100,
                life_max: 100,
                flags: building_flags::STANDING | building_flags::COMPLETE,
                ..BuildingRecord::default()
            },
        );
        assert_eq!(
            classify(&w, 1, cell, None, &[1], false),
            Target::Ground,
            "the player's own building is no target without the shortcut"
        );
        // The branch asks every attacker of the list: figure 11 of another owner may attack the
        // hero's own building, so the click becomes a building order even without the shortcut.
        w.insert(11, figure(2, Cell::new(30, 30), 0));
        assert_eq!(
            classify(&w, 1, cell, None, &[1, 11], false),
            Target::Building(7),
            "one attacker of the list that may attack the building is enough"
        );
        assert_eq!(
            classify(&w, 1, cell, None, &[1], true),
            Target::Building(7),
            "the shortcut makes it one"
        );
    }
}
