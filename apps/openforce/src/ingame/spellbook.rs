// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell book page's actions: learning scrolls, memorising, forgetting, and the HUD's
//! command row that shows the memory (SPELL-01-25, ITEM-01-9).

use std::collections::BTreeMap;

use sf_game::World;
use sf_ui::{AssetLoader, CharEvent};

use super::GameUi;

/// Which of the hero's spells the bars list while a figure other than the hero is pointed at or
/// selected (QUICKSPELL-01): an enemy gets the spells that may target an enemy (`CastType1`
/// 1 or 3), a friend the ones that may target a friend (2 or 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarFilter {
    Enemy,
    Friend,
}

impl BarFilter {
    /// Whether a spell of `CastType1` `relation` is listed.
    pub fn lists(self, relation: u8) -> bool {
        use sf_game::spells::relation::{ANY, ENEMY, FRIEND};
        match self {
            BarFilter::Enemy => relation == ENEMY || relation == ANY,
            BarFilter::Friend => relation == FRIEND || relation == ANY,
        }
    }
}

thread_local! {
    /// The loader the command row was last listed through, per thread: its decode cache is what
    /// keeps a memory change from decoding every one of the bar's icons again (B4). Per thread
    /// because an `AssetLoader` is not `Send` - the HUD job builds the UI on its own thread and
    /// the window thread lists the bars later, so each thread decodes the icons once.
    static SPELL_LOADER: std::cell::RefCell<Option<AssetLoader>> =
        const { std::cell::RefCell::new(None) };
}

impl GameUi {
    /// The listed items of one quick-bar column in a clean order: with a target filter the
    /// spells that do not fit are dropped and the rest close up in slot order; `origin[i]` is the
    /// memory index of row `i` (a click maps back through it).
    fn listed_with_origin(
        &self,
        world: &World,
        items: &[u16],
        filter: Option<BarFilter>,
    ) -> (Vec<u16>, Vec<usize>) {
        let Some(filter) = filter else {
            return (items.to_vec(), (0..items.len()).collect());
        };
        let mut listed = Vec::new();
        let mut origin = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let relation = world
                .handlers
                .spells
                .spell_of_item(*item)
                .and_then(|s| world.handlers.spells.row(s))
                .map(|r| r.relation);
            if relation.is_some_and(|r| filter.lists(r)) {
                listed.push(*item);
                origin.push(index);
            }
        }
        (listed, origin)
    }

    /// The memory index the quick-bar cell `(column, row)` shows (identity without a filter).
    pub fn quick_source(&self, column: usize, row: usize) -> usize {
        self.quick_map
            .get(column)
            .and_then(|m| m.get(row))
            .copied()
            .unwrap_or(row)
    }

    /// Where the spell icons come from and the icon mesh of each spell item (chunks 2018 and
    /// 2054), for [`GameUi::refresh_spell_bar`].
    ///
    /// `loader` is the run's own art source (the shell's `art_loader`: the install's loose files
    /// and its paks, or the corpus): a shipped install holds the UI meshes in its paks, so a
    /// loader over the install's folder alone found no spell icon after the first frame, and the
    /// command row and the quick bar came up empty (REGRESS hudreg19).
    pub fn set_spell_art(&mut self, loader: super::SpellArtLoader, meshes: BTreeMap<u16, String>) {
        self.spell_art = Some((loader, meshes));
        // The kept loader decoded the old source's pictures: drop it.
        SPELL_LOADER.with(|slot| *slot.borrow_mut() = None);
    }

    /// Redraw the HUD's command row from the hero's memory: slot i shows the spell memorised in
    /// slot i (its icon and tooltip), an empty slot nothing.
    pub fn refresh_spell_bar(&mut self, world: &World) {
        let Some((make, meshes)) = self.spell_art.take() else {
            return;
        };
        // One loader for every re-list on this thread: its decode cache is what keeps a memory
        // change from decoding all the bar's icons again (B4).
        SPELL_LOADER.with(|slot| {
            let mut slot = slot.borrow_mut();
            let loader = slot.get_or_insert_with(|| make());
            self.refresh_spell_bar_with(world, loader, &meshes);
        });
        self.spell_art = Some((make, meshes));
    }

    fn refresh_spell_bar_with(
        &mut self,
        world: &World,
        loader: &mut AssetLoader,
        meshes: &BTreeMap<u16, String>,
    ) {
        // The bottom row follows the selection only; the quick spell bar may also follow a
        // hover while a character is selected (the owner's round-47 finding), so the two list
        // through their own filters.
        // The bottom row belongs to the selected unit (r60 owner finding): while a figure other
        // than the avatar is the target (a filter is set) the row is empty - the avatar's spells
        // are never shown for another unit; those casts live in the quick spell bar.
        // A selected summoned hero shows its own page (three entries, `0x009DF300`), the avatar
        // its ten (`0x009DF410`).
        let memory = match self.spell_filter {
            None => vec![0u16; 10],
            Some(character) => {
                let mut m = world
                    .spell_memory(sf_game::avatar::HERO_OWNER, character)
                    .to_vec();
                if character > 0 {
                    m.truncate(sf_game::quickbar::HERO_QUICK_ENTRIES);
                }
                m
            }
        };
        let memory = memory.as_slice();
        let icons: Vec<Option<String>> = memory.iter().map(|i| meshes.get(i).cloned()).collect();
        let tips: Vec<Option<sf_ui::Tip>> = memory
            .iter()
            .map(|i| self.item_spell_tips.get(i).cloned())
            .collect();
        self.hud.set_spell_icons(loader, &icons);
        self.hud.set_spell_tips(&tips);
        // The quick spell bar's avatar column shows the same actions vertically (UI-01-58),
        // listed through the quick bar's own (hover-aware) filter.
        let (quick, origin) = self.listed_with_origin(
            world,
            &world.spell_memory(sf_game::avatar::HERO_OWNER, 0),
            self.quick_filter,
        );
        self.quick_map[0] = origin;
        let quick_icons: Vec<Option<String>> =
            quick.iter().map(|i| meshes.get(i).cloned()).collect();
        let quick_tips: Vec<Option<sf_ui::Tip>> = quick
            .iter()
            .map(|i| self.item_spell_tips.get(i).cloned())
            .collect();
        self.hud.set_quick_spells(loader, &quick_icons, &quick_tips);
        // The hero columns show each summoned hero's first three memory slots (D12, UI-01-69).
        let bar = world.local_quick_bar();
        self.quick_seen = Some(bar.clone());
        for (column, entry) in bar.iter().enumerate().skip(1) {
            let items: &[u16] = entry.as_ref().map_or(&[], |c| c.items.as_slice());
            let (items, origin) = self.listed_with_origin(world, items, self.quick_filter);
            if let Some(map) = self.quick_map.get_mut(column) {
                *map = origin;
            }
            let icons: Vec<Option<String>> = items.iter().map(|i| meshes.get(i).cloned()).collect();
            let tips: Vec<Option<sf_ui::Tip>> = items
                .iter()
                .map(|i| self.item_spell_tips.get(i).cloned())
                .collect();
            self.hud
                .set_quick_hero_column(loader, column, &icons, &tips);
        }
        // The spell row and the panel around it repaint (PERF-01-70), not the whole picture.
        self.invalidate_panel();
    }

    /// Show or empty the bottom spell row: the row belongs to the selected figure, so it is shown
    /// only while the avatar is selected (`Game::sync_spell_row`, `CUiMain` 0x009E3550). The row
    /// lists through `row_filter` (the selection only); the quick spell bar lists through
    /// `quick_filter` (it may also follow a hover while a character is selected, the owner's
    /// round-47 finding). A no-op when the state does not change, so the icons are not reloaded
    /// every frame.
    pub fn set_spell_row(
        &mut self,
        world: &World,
        show: bool,
        row_character: Option<u8>,
        quick_filter: Option<BarFilter>,
    ) {
        // A changed filter (another kind of target) re-lists the bars.
        let row_filter = if show { row_character } else { None };
        let quick_filter = if show { quick_filter } else { None };
        let filter_changed = self.spell_filter != row_filter || self.quick_filter != quick_filter;
        self.spell_filter = row_filter;
        self.quick_filter = quick_filter;
        // The hero columns follow the summoned heroes and their memories: a summon, a death or
        // a changed memory redraws the bar (UI-01-78; it was only redrawn on a spell action).
        let bar_changed = show
            && self.spell_art.is_some()
            && self.quick_seen.as_ref() != Some(&world.local_quick_bar());
        if self.spell_row_shown == show && !bar_changed && !(filter_changed && show) {
            return;
        }
        self.spell_row_shown = show;
        if show {
            self.refresh_spell_bar(world);
        } else {
            self.quick_seen = None;
            self.hud.clear_spells();
        }
        self.invalidate_panel();
    }

    /// How many spells the quick bar's avatar column lists now.
    pub fn quick_listed(&self) -> usize {
        self.hud.quick_spell_count()
    }

    /// How many cells quick-bar column `column` lists now: 0 the avatar's column, 1..=5 the hero
    /// places' (the shown rows close up under a target filter; round 25's hero hotkeys read it).
    pub fn quick_listed_column(&self, column: usize) -> usize {
        self.hud.quick_column_count(column)
    }

    /// Set what the command strip left of the unit portrait shows (H10, H11).
    pub fn set_strip_state(&mut self, state: sf_ui::StripState) {
        if self.strip_state != state {
            self.strip_state = state;
            self.hud.set_strip_state(state);
            // The strip's state is a key of its own ([`ZoneKeys::strip`], O5-43): its five icons
            // above the detail window's frame repaint, not the picture.
        }
    }

    /// Queue a spell book action on the avatar (character 0). The world write is the
    /// command's (MP-01-17); the answer's notice and the bar's refresh travel with it
    /// (`CommandResult::SpellBook`, absorbed by the game).
    pub(super) fn apply_spell_event(
        &mut self,
        world: &World,
        hero: u16,
        owner: u16,
        event: CharEvent,
    ) {
        let _ = world;
        match event {
            CharEvent::LearnSpell { index } => {
                self.pending.push(sf_game::Command::LearnSpell {
                    owner,
                    index: u16::try_from(index).unwrap_or(u16::MAX),
                });
                // A scroll into the spell book is page 9: `ui_spellbook_write_spell.wav`
                // (`SOUND-01-24`).
                self.page_cue(9);
            }
            CharEvent::Memorise { item, slot } => {
                self.pending.push(sf_game::Command::MemoriseSpell {
                    owner,
                    hero,
                    item,
                    slot: slot.map(|s| u8::try_from(s).unwrap_or(u8::MAX)),
                });
                // A spell into the memory row is page 10: `ui_spellbook_learn_spell.wav`.
                self.page_cue(10);
            }
            CharEvent::MoveMemory { from, to } => {
                self.pending.push(sf_game::Command::MoveMemory {
                    owner,
                    hero,
                    from: u8::try_from(from).unwrap_or(u8::MAX),
                    to: u8::try_from(to).unwrap_or(u8::MAX),
                });
            }
            CharEvent::Forget { slot } => {
                self.pending.push(sf_game::Command::ForgetSpell {
                    owner,
                    hero,
                    slot: u8::try_from(slot).unwrap_or(u8::MAX),
                });
            }
            _ => {}
        }
        // The spell rows answer with their own zones ([`GameUi::invalidate_panel`], the spell row's
        // box and the quick bar), and a learned or forgotten spell's notice with the notice's
        // zone (O5-43): nothing here drops the picture.
        self.invalidate_panel();
        self.touch_windows();
    }
}

#[cfg(test)]
mod filter_tests {
    use super::BarFilter;
    use sf_game::spells::relation::{ANY, ENEMY, FRIEND};

    /// An enemy lists the spells that may target an enemy, a friend the ones for a friend; a spell
    /// of any target is in both lists (QUICKSPELL-01).
    #[test]
    fn the_filter_splits_the_spells_by_cast_type() {
        assert!(BarFilter::Enemy.lists(ENEMY));
        assert!(!BarFilter::Enemy.lists(FRIEND));
        assert!(BarFilter::Friend.lists(FRIEND));
        assert!(!BarFilter::Friend.lists(ENEMY));
        assert!(BarFilter::Enemy.lists(ANY) && BarFilter::Friend.lists(ANY));
        assert!(!BarFilter::Enemy.lists(0) && !BarFilter::Friend.lists(0));
    }
}
