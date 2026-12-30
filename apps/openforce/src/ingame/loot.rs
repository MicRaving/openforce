// SPDX-License-Identifier: GPL-3.0-or-later
//! Loot: the loot log, chests, the loot window and the pick-up notices.

use super::*;

/// How many loot events the UI keeps.
pub(super) const LOOT_LOG_LIMIT: usize = 256;

/// Take from a chest's store through the sim's chest rule ([`World::open_chest`]): the item at
/// row `pick`, or everything when `pick` is `None`. The sim decides reach, room and the scroll
/// replacement; what it leaves stays in the chest, in its order. A refused single take puts the
/// store back as it was.
#[cfg(test)]
pub(super) fn take_from_chest(world: &mut World, hero: u16, chest: u16, pick: Option<usize>) {
    // The rule lives in the sim (`World::take_from_chest`): the command the window queues
    // applies it, and these tests reach the same code directly (MP-01-17).
    world.take_from_chest(hero, chest, pick);
}

/// The display name of a loot item: the item tables' name, "Spell Scroll" for a
/// spell-scroll placeholder (LOOT-01-11: nameless in the data, the take replaces it by a real
/// scroll), else the id the tables do not name.
pub fn loot_item_name(
    item: u16,
    names: &BTreeMap<u16, String>,
    placeholders: &std::collections::BTreeSet<u16>,
) -> String {
    if placeholders.contains(&item) {
        return "Spell Scroll".to_string();
    }
    names
        .get(&item)
        .cloned()
        .unwrap_or_else(|| format!("item {item}"))
}

impl GameUi {
    /// The spell events seen so far (see `spell_log`).
    pub fn spell_log(&self) -> &[GameEvent] {
        &self.spell_log
    }

    pub fn loot_log(&self) -> &[LootEvent] {
        &self.loot_log
    }

    /// The name of an item (its id when the tables have no name); a spell-scroll placeholder
    /// reads "Spell Scroll" ([`loot_item_name`]).
    pub fn item_name(&self, item: u16) -> String {
        loot_item_name(item, &self.item_names, &self.scroll_placeholders)
    }

    /// The spell-scroll placeholders the item texts were read with
    /// ([`crate::ingame::scroll_placeholders`]).
    pub fn set_scroll_placeholders(&mut self, set: std::collections::BTreeSet<u16>) {
        // The placeholders are read when an item's name is (the loot rows and the window's
        // tips): the windows' rectangle repaints (O5-43).
        self.scroll_placeholders = set;
        self.touch_windows();
    }

    /// Whether a loot window (of a corpse or a chest) is open.
    pub fn loot_open(&self) -> bool {
        self.loot.is_some() || self.chest_open.is_some()
    }

    /// The map's chests (the live window picks them by their place on the screen).
    pub fn set_chests(&mut self, chests: Vec<crate::looting::Chest>) {
        self.chests = chests;
    }

    /// The chests.
    pub fn chests(&self) -> &[crate::looting::Chest] {
        &self.chests
    }

    /// Open a chest's loot window: the first opening rolls its drop (LOOT-01-9, done when the
    /// map was built - this reads the store into the window's rows). The scroll replacement
    /// is queued as a command at the open (the roll is the loot RNG, MP-01-17).
    pub fn open_chest(&mut self, world: &World, hero: u16, index: usize) {
        let Some(handle) = self.chests.get(index).map(|c| c.handle) else {
            return;
        };
        let Some(mut loaded) = self.chests.get(index).cloned() else {
            return;
        };
        crate::looting::load_chest(world, &mut loaded);
        if let Some(slot) = self.chests.get_mut(index) {
            *slot = loaded;
        }
        let owner = world.figure(hero).map_or(1, |f| f.owner);
        self.pending.push(sf_game::Command::RevealLootScrolls {
            owner,
            corpse: None,
            chest: Some(handle),
        });
        self.chest_open = Some(index);
        self.play_sound(sf_sound::UiCue::MenuLootOpen);
        self.touch_windows();
    }

    /// The figure a take from chest `index` is made with: the hero when it is in reach, else the
    /// nearest own figure in reach (the hero when none is, and the sim then refuses).
    pub(super) fn chest_taker_of(&self, world: &World, hero: u16, index: usize) -> u16 {
        self.chests
            .get(index)
            .and_then(|c| crate::looting::chest_taker(world, hero, c.cell))
            .unwrap_or(hero)
    }

    /// Take from the open chest through the sim's own chest rule ([`World::open_chest`]): one
    /// item at `pick` (the window's row), or everything when `pick` is `None`. The sim decides
    /// reach, room and the scroll replacement; what it leaves stays in the chest. The window's
    /// rows are then re-read from the sim, so the window and the headless player share one rule.
    pub(super) fn chest_take(
        &mut self,
        world: &World,
        hero: u16,
        index: usize,
        pick: Option<usize>,
    ) {
        let Some(handle) = self.chests.get(index).map(|c| c.handle) else {
            return;
        };
        let _ = world;
        self.pending.push(sf_game::Command::TakeFromChest {
            hero,
            chest: handle,
            pick: pick.map(|p| u8::try_from(p).unwrap_or(u8::MAX)),
        });
        self.touch_windows();
        // No on-screen text for taken loot (the owner: the original shows none); the window's
        // rows re-read from the sim after the drain (`post_commands_sync`).
    }

    /// The window's rows re-read from the sim after the UI's commands applied (the take, the
    /// reveal): the open chest's store, and the spell bar when it is shown. Skipped when
    /// nothing was queued.
    pub(crate) fn post_commands_sync(&mut self, world: &World) {
        if let Some(index) = self.chest_open {
            let now = self
                .chests
                .get(index)
                .map(|c| c.handle)
                .and_then(|handle| world.loot.chest_items(handle))
                .map_or_else(Vec::new, <[u16]>::to_vec);
            if let Some(chest) = self.chests.get_mut(index) {
                if chest.items != now {
                    chest.items = now;
                    self.touch_windows();
                }
            }
            if self.chests.get(index).is_none_or(|c| c.items.is_empty()) {
                self.chest_open = None;
                self.touch_windows();
            }
        }
        if self.spell_row_shown {
            self.refresh_spell_bar(world);
        }
    }

    /// The items on the corpse or in the chest of the open loot window (empty when it is closed).
    pub fn loot_items(&self, world: &World) -> Vec<u16> {
        if let Some(chest) = self.chest_open.and_then(|i| self.chests.get(i)) {
            return chest.items.clone();
        }
        self.loot
            .map(|(_, corpse)| world.loot.corpse_items(corpse).to_vec())
            .unwrap_or_default()
    }

    /// Take everything on arrival instead of opening the loot window (the smoke runs).
    pub fn set_auto_loot(&mut self, on: bool) {
        self.auto_loot = on;
    }

    /// Open the loot window on a corpse (the smoke captures).
    pub fn show_loot(&mut self, hero: u16, corpse: u16) {
        self.loot = Some((hero, corpse));
        self.play_sound(sf_sound::UiCue::MenuLootOpen);
        self.touch_windows();
    }

    /// Money as the engine's message words it (0x1F93: gold, silver, copper; draft wording).
    pub(super) fn money_text(copper: u32) -> String {
        let (g, s, c) = split_money(copper);
        let mut parts = Vec::new();
        for (n, unit) in [(g, "gold"), (s, "silver"), (c, "copper")] {
            if n > 0 {
                parts.push(format!("{n} {unit}"));
            }
        }
        parts.join(" ")
    }

    /// Take the loot events of this tick: log them and show what the hero's player got.
    pub(super) fn loot_notices(&mut self, world: &mut World, hero: u16) {
        let owner = world.figure(hero).map_or(0, |f| f.owner);
        // With the character window present, reaching a corpse opens the loot window instead
        // of taking everything (LOOT-01-7, `CUiLoot`). The flag is sim state (MP-01-03: the
        // loot subsystem hashes it), so a change is a command every peer applies.
        let mode = self.window.is_some() && !self.auto_loot;
        if world.loot.window_mode != mode {
            self.pending
                .push(sf_game::Command::SetLootWindowMode { on: mode });
        }
        for (looter, corpse) in world.loot.take_opened() {
            // Any figure of the player opens the window (LOOT-01-17), not only the hero.
            if world.figure(looter).is_some_and(|f| f.owner == owner) {
                // The reveal is queued at the open (the roll is the loot RNG, MP-01-17).
                self.pending.push(sf_game::Command::RevealLootScrolls {
                    owner,
                    corpse: Some(corpse),
                    chest: None,
                });
                self.loot = Some((hero, corpse));
                self.play_sound(sf_sound::UiCue::MenuLootOpen);
                self.touch_windows();
            }
        }
        if let Some((_, corpse)) = self.loot {
            // The window stays while any live figure of the player is near the corpse.
            let far = match world.figure(corpse) {
                Some(c) => !world.figures().any(|(_, f)| {
                    !f.is_free()
                        && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                        && f.owner == owner
                        && crate::looting::octile(f.cell, c.cell) < crate::looting::OWN_RANGE + 4
                }),
                None => true,
            };
            if far || world.loot.corpse_items(corpse).is_empty() {
                self.loot = None;
                self.touch_windows();
            }
        }

        // A chest's window closes when every own figure walks off or the chest is empty (the
        // loot is the player's, not the avatar's: O5-28).
        if let Some(index) = self.chest_open {
            let near = self.chests.get(index).is_some_and(|c| {
                crate::looting::chest_taker_within(
                    world,
                    hero,
                    c.cell,
                    crate::looting::CHEST_REACH + 4,
                )
                .is_some()
            });
            if !near || self.chests.get(index).is_none_or(|c| c.items.is_empty()) {
                self.chest_open = None;
                self.touch_windows();
            }
        }
        let mut lines = Vec::new();
        for event in world.loot.take_events() {
            match &event {
                LootEvent::Coins { owner: o, copper } if *o == owner => {
                    self.play_sound(sf_sound::UiCue::LootSuccess);
                    // The engine's 0x1F93 is a log line, not a HUD notice: the purse on the top
                    // bar changes and the player sees nothing else (owner's playtest: the
                    // "Coins: ..." notice must not show up on every kill).
                    eprintln!("spellforce: coins {} (purse)", Self::money_text(*copper));
                }
                LootEvent::Taken {
                    owner: o, items, ..
                } if *o == owner => {
                    self.play_sound(sf_sound::UiCue::ItemTake);
                    let names: Vec<String> = items.iter().map(|i| self.item_name(*i)).collect();
                    lines.push(if names.is_empty() {
                        "Nothing to take".to_string()
                    } else {
                        format!("Loot: {}", names.join(", "))
                    });
                    // The loot window's rows are the windows' key and the purse is a resource
                    // slot (O5-43): neither drops the picture.
                    self.touch_windows();
                }
                _ => {}
            }
            self.loot_log.push(event);
        }
        if self.loot_log.len() > LOOT_LOG_LIMIT {
            let excess = self.loot_log.len() - LOOT_LOG_LIMIT;
            self.loot_log.drain(..excess);
        }
        if !lines.is_empty() {
            let text = lines.join("; ");
            eprintln!("spellforce: {text}");
            // The loot window shows the item rows; no world notice over the game (the owner).
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_game::loot::ItemInfo;
    use sf_game::{Cell, Figure, JobTable, LootCatalog, MapGrid};

    #[test]
    fn a_scroll_placeholder_is_named_not_numbered() {
        let mut names = BTreeMap::new();
        names.insert(42u16, "Fireburst Level 3".to_string());
        let mut placeholders = std::collections::BTreeSet::new();
        placeholders.insert(2545u16);
        assert_eq!(
            loot_item_name(42, &names, &placeholders),
            "Fireburst Level 3"
        );
        assert_eq!(loot_item_name(2545, &names, &placeholders), "Spell Scroll");
        // An item the tables carry neither as a name nor as a placeholder keeps its id.
        assert_eq!(loot_item_name(7, &names, &placeholders), "item 7");
    }

    /// A flat map with a chest at (10,10) holding `5, 6, 5`, and the hero (figure 7) at `hero_at`.
    fn chest_world(hero_at: Cell) -> (World, u16) {
        let mut w = World::new(MapGrid::flat(48), JobTable::from_millis(&[]));
        let mut catalog = LootCatalog::default();
        for item in [5u16, 6] {
            catalog.insert_item(
                item,
                ItemInfo {
                    kind: 1,
                    kind2: 0,
                    flags: 0,
                    set_id: 0,
                },
            );
        }
        w.loot.catalog = Some(catalog);
        assert!(w.map_objects.set(Cell::new(10, 10), 0x300, 0, false, false));
        let handle = w.map_objects.at(Cell::new(10, 10)).map(|o| o.id).unwrap();
        w.loot.set_chest_items(handle, vec![5, 6, 5]);
        w.insert(
            7,
            Figure {
                owner: 1,
                cell: hero_at,
                ..Figure::default()
            },
        );
        (w, handle)
    }

    #[test]
    fn one_row_goes_through_the_sim_and_the_rest_keeps_its_order() {
        let (mut w, chest) = chest_world(Cell::new(11, 10));
        take_from_chest(&mut w, 7, chest, Some(1));
        assert_eq!(w.loot.chest_items(chest), Some([5, 5].as_slice()));
        assert_eq!(w.loot.inventory(1).map(|i| i.count(6)), Some(1));
    }

    #[test]
    fn a_refused_take_leaves_the_chest_as_it_was() {
        let (mut w, chest) = chest_world(Cell::new(30, 30));
        take_from_chest(&mut w, 7, chest, Some(0));
        assert_eq!(w.loot.chest_items(chest), Some([5, 6, 5].as_slice()));
        assert!(w.loot.inventory(1).is_none_or(|i| i.count(5) == 0));
    }

    #[test]
    fn take_all_empties_the_chest_into_the_inventory() {
        let (mut w, chest) = chest_world(Cell::new(11, 10));
        take_from_chest(&mut w, 7, chest, None);
        assert_eq!(w.loot.chest_items(chest), Some([].as_slice()));
        assert!(!w.loot.chest_marked(chest), "the glow ends with the loot");
        assert_eq!(
            w.loot.inventory(1).map(|i| i.count(5) + i.count(6)),
            Some(3)
        );
    }
}
