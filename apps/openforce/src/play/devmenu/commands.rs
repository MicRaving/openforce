// SPDX-License-Identifier: GPL-3.0-or-later
//! The dev menu's sim commands (`docs/DEVMENU.md`, "Separation from the sim"): the queue the UI
//! fills and the game applies between ticks, through the world's own public operations. Nothing
//! here runs from a pointer or key event; `Game::step_once` drains the queue before `World::step`.

use super::*;
use sf_game::fog::FogOfWar;

/// One sim change the menu asked for, applied between ticks.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::play) enum DevCommand {
    Spawn {
        unit: u16,
        count: u16,
        owner: u16,
    },
    Teleport(Cell),
    Invincible(bool),
    Heal,
    GiveXp(u32),
    GiveItem {
        item: u16,
        count: u16,
    },
    GiveSpell(u16),
    GiveCopper(u32),
    /// Add goods to the stock the resource bar shows: one kind, or every kind (`None`).
    GiveGoods {
        good: Option<u8>,
        amount: u32,
    },
    /// Raise every good of the shown stock to [`FILL_GOODS`].
    FillGoods,
    /// Fast build and production for the player (a world dev flag, saved).
    FastBuild(bool),
    /// Placement and production ignore unmet requirements for the player (a world dev flag, saved).
    IgnoreRequirements(bool),
    SetFlag(String),
    /// Travel to a platform's map, arriving at its first start point (J2 item 6).
    Travel {
        platform: u32,
    },
    /// The fog of war on (normal) or off (revealed).
    Fog(bool),
}

/// The fog a dev toggle saved, to put back when the fog is switched on again.
#[derive(Clone, Debug)]
pub(super) struct FogBackup {
    /// The seat whose grid was saved.
    pub(super) seat: u16,
    /// Its grid, or `None` when the map tracked no fog for it.
    pub(super) grid: Option<FogOfWar>,
}

impl Game {
    /// Run the queued commands, at the start of a tick and before the world steps.
    pub(in crate::play) fn apply_dev_commands(&mut self) {
        if self.devmenu.queue.is_empty() {
            return;
        }
        let queue = std::mem::take(&mut self.devmenu.queue);
        for command in queue {
            self.apply_dev_command(command);
        }
    }

    fn apply_dev_command(&mut self, command: DevCommand) {
        // The session's cheat ledger (`crate::ledger`, PLAYTEST-008): every command is counted.
        crate::ledger::cheat_devmenu(&crate::ledger::setup_kind(&format!("{command:?}")));
        let hero = self.hero;
        let Some((owner, at)) = self.world.figure(hero).map(|f| (f.owner, f.cell)) else {
            return;
        };
        match command {
            DevCommand::Spawn { unit, count, owner } => {
                let mut taken = Vec::new();
                for _ in 0..count {
                    let Some(cell) = self.world.spawn_cell(at, &taken) else {
                        break;
                    };
                    taken.push(cell);
                    let Some(slot) = self.world.spawn_figure(unit, cell, owner) else {
                        break;
                    };
                    // A spawned figure's AI runs like a map placement's (J2 item 2): the engine's
                    // clan for a spawn without one, so the strategy AI takes it in and it fights.
                    self.world.assign_ai_clan(slot);
                }
            }
            DevCommand::Teleport(cell) => {
                if self.world.teleport_player(owner, cell).is_some() {
                    self.centre_on_hero();
                }
            }
            DevCommand::Invincible(on) => {
                if let Some(f) = self.world.figure_mut(hero) {
                    if on {
                        f.flags |= figure_flags::UNKILLABLE;
                    } else {
                        f.flags &= !figure_flags::UNKILLABLE;
                    }
                }
            }
            DevCommand::Heal => {
                if let Some(f) = self.world.figure_mut(hero) {
                    f.stats.life.used = 0;
                    f.stats.mana.used = 0;
                }
            }
            DevCommand::GiveXp(amount) => {
                // An award raises the hero at most one level (0x0064F620, FIG-STAT-T6), so a
                // large grant left the hero at the next level with the rest banked. The test tool
                // takes the hero to the level its total reaches: empty awards repeat the
                // engine's check until it no longer levels.
                self.world.award_xp(owner, amount);
                let level = |w: &sf_game::World| w.xp.hero(owner).map_or(0, |p| p.level);
                for _ in 0..sf_game::experience::MAX_LEVEL {
                    let before = level(&self.world);
                    self.world.award_xp(owner, 0);
                    if level(&self.world) == before {
                        break;
                    }
                }
            }
            DevCommand::GiveItem { item, count } => {
                let stackable = self
                    .world
                    .loot
                    .catalog
                    .as_ref()
                    .and_then(|c| c.item(item))
                    .is_some_and(|i| i.flags & sf_game::loot::item_flags::STACKABLE != 0);
                let mut bag = self
                    .world
                    .loot
                    .inventory(owner)
                    .cloned()
                    .unwrap_or_default();
                self.world.give_to_bag(&mut bag, item, count, stackable);
                self.world.loot.set_inventory(owner, bag);
            }
            DevCommand::GiveSpell(item) => {
                let none = sf_game::items::ItemCatalog::default();
                let units = self.world.units.clone();
                let rules = units.as_ref().map_or(&none, |u| u.item_rules());
                self.world.give_spell_item(owner, item, rules);
            }
            DevCommand::GiveCopper(amount) => {
                let now = self.world.loot.copper(owner);
                self.world
                    .loot
                    .set_copper(owner, now.saturating_add(amount));
            }
            DevCommand::GiveGoods { good, amount } => {
                let side = crate::ingame::GameUi::resource_side(&self.world, hero);
                let stock = self.world.rts.stocks.get_mut(owner);
                match good {
                    Some(g) => stock.add(side, g, amount),
                    None => {
                        for g in 1..sf_game::rts::goods::GOODS as u8 {
                            stock.add(side, g, amount);
                        }
                    }
                }
            }
            DevCommand::FillGoods => {
                let side = crate::ingame::GameUi::resource_side(&self.world, hero);
                let stock = self.world.rts.stocks.get_mut(owner);
                for g in 1..sf_game::rts::goods::GOODS as u8 {
                    let have = stock.amount(side, g);
                    stock.add(side, g, FILL_GOODS.saturating_sub(have));
                }
            }
            DevCommand::FastBuild(on) => {
                let set = &mut self.world.rts.dev_fast_build;
                if on {
                    set.insert(owner);
                } else {
                    set.remove(&owner);
                }
            }
            DevCommand::IgnoreRequirements(on) => {
                let set = &mut self.world.rts.dev_ignore_requirements;
                if on {
                    set.insert(owner);
                } else {
                    set.remove(&owner);
                }
            }
            DevCommand::SetFlag(name) => {
                if let Some(script) = self.script.as_mut() {
                    script.set_global_flag(&name, true);
                }
            }
            DevCommand::Travel { platform } => {
                // The shell resolves the platform's map and its first start point (J2 item 6).
                if self.campaign {
                    self.dev_travel = Some(platform);
                }
            }
            DevCommand::Fog(on) => self.dev_fog(on),
        }
    }

    /// The fog-of-war switch (J2 item 1): off reveals everything for the player's seat (the 3-D
    /// veil and the minimap both read the same grid) and saves the grid; on puts the grid back.
    /// The existing reveal-all path is reused, so the look matches a capture's.
    fn dev_fog(&mut self, on: bool) {
        if on {
            if let Some(backup) = self.devmenu.fog_backup.take() {
                if let Some(grid) = backup.grid {
                    self.world.visibility.set_seat(backup.seat, grid);
                }
            }
            return;
        }
        if self.devmenu.fog_backup.is_some() {
            return;
        }
        let seat = self.fog_seat();
        let grid = self.world.visibility.seat(seat).cloned();
        self.devmenu.fog_backup = Some(FogBackup { seat, grid });
        self.world.visibility.reveal_all(seat);
        self.world.visibility.disable();
    }
}
