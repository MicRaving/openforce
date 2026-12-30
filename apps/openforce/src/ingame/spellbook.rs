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
    /// Whether a spell of `CastType1` `relation` and `CastType2` `cast_type2` is listed against a
    /// target of kind `kind` (0: the kind is not tested). The original's action test (0x00965071)
    /// marks a spell only when its `CastType2` equals the target's kind (1 a figure), and the
    /// list (0x009E3140) shows an entry only with both marks 0x10000 and 0x20000: against an
    /// enemy those are the enemy spells alone, against a friend the friend and "any" ones. Ours
    /// lists the "any" spells against an enemy too (spell lines 22 and 165; QUICKSPELL-01-11).
    pub fn lists(self, relation: u8, cast_type2: u8, kind: u8) -> bool {
        use sf_game::spells::relation::{ANY, ENEMY, FRIEND};
        if kind != 0 && cast_type2 != kind {
            return false;
        }
        match self {
            BarFilter::Enemy => relation == ENEMY || relation == ANY,
            BarFilter::Friend => relation == FRIEND || relation == ANY,
        }
    }
}

/// The attack cell's picture (0x009F0DD0).
const ATTACK_ICON: &str = "ui_btn_qs_action_attack";

thread_local! {
    /// The loader the command row was last listed through, per thread: its decode cache is what
    /// keeps a memory change from decoding every one of the bar's icons again (B4). Per thread
    /// because an `AssetLoader` is not `Send` - the HUD job builds the UI on its own thread and
    /// the window thread lists the bars later. With it the art it reads ([`SpellArt::id`]): a
    /// loader of an earlier game, mod set or language is not asked again.
    static SPELL_LOADER: std::cell::RefCell<Option<(u64, AssetLoader)>> =
        const { std::cell::RefCell::new(None) };
}

/// Where the spell icons come from.
pub(super) struct SpellArt {
    /// A number of its own per source and per change of it.
    id: u64,
    make: super::SpellArtLoader,
    /// The icon mesh of each spell item (chunks 2018 and 2054).
    meshes: BTreeMap<u16, String>,
}

/// The next [`SpellArt::id`].
fn next_art() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The spell items the bars can list for the local player's heroes: the avatar's memory, and the
/// first entries of each hero place's, summoned or not.
pub(crate) fn listable_spells(world: &World) -> Vec<u16> {
    let mut items = std::collections::BTreeSet::new();
    let places = u8::try_from(sf_ui::hud::QUICK_SPELL_COLUMNS).unwrap_or(1);
    for character in 0..places {
        let memory = world.spell_memory(sf_game::avatar::HERO_OWNER, character);
        let shown = if character == 0 {
            memory.len()
        } else {
            sf_game::quickbar::HERO_QUICK_ENTRIES
        };
        items.extend(memory.iter().take(shown).copied().filter(|i| *i != 0));
    }
    items.into_iter().collect()
}

/// One hero column: its column, the listed items' origins, its pictures and their tips.
type HeroColumnListed = (
    usize,
    Vec<usize>,
    Vec<Option<String>>,
    Vec<Option<sf_ui::Tip>>,
);

impl GameUi {
    /// The listed items of one quick-bar column in a clean order: with a target filter the
    /// spells that do not fit are dropped and the rest close up in slot order; `origin[i]` is the
    /// memory index of row `i` (a click maps back through it).
    fn listed_with_origin(
        &self,
        world: &World,
        items: &[u16],
        filter: Option<(BarFilter, u8)>,
    ) -> (Vec<u16>, Vec<usize>) {
        let Some((filter, kind)) = filter else {
            return (items.to_vec(), (0..items.len()).collect());
        };
        let mut listed = Vec::new();
        let mut origin = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let row = world
                .handlers
                .spells
                .spell_of_item(*item)
                .and_then(|s| world.handlers.spells.row(s))
                .map(|r| (r.relation, r.target_kind));
            if row.is_some_and(|(relation, cast_type2)| filter.lists(relation, cast_type2, kind)) {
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
        self.spell_art = Some(SpellArt {
            id: next_art(),
            make: loader,
            meshes,
        });
        self.hud.forget_spell_icons();
        // Another art (a language, a game, an HD pack): the same pictures are listed again.
        self.spell_listed = None;
    }

    /// Read the icons of these spell items now, so that listing the bars reads none of them
    /// (PERF-01-R27-perf207-6). The load calls it on the interface's thread: the first selection
    /// of the hero otherwise read and decoded up to 35 icons in one frame.
    pub fn prepare_spell_icons(&mut self, loader: &mut AssetLoader, items: &[u16]) {
        if let Some(art) = self.spell_art.as_ref() {
            let meshes = items.iter().filter_map(|i| art.meshes.get(i));
            self.hud
                .prepare_spell_icons(loader, meshes.map(String::as_str));
        }
    }

    /// The art behind the spell icons has changed: nothing read so far is shown again.
    pub(super) fn forget_spell_icons(&mut self) {
        if let Some(art) = self.spell_art.as_mut() {
            art.id = next_art();
        }
        self.hud.forget_spell_icons();
        // The HUD has no icons now: the next list sets them again, the same pictures or not.
        self.spell_listed = None;
    }

    /// Redraw the HUD's command row from the hero's memory: slot i shows the spell memorised in
    /// slot i (its icon and tooltip), an empty slot nothing.
    pub fn refresh_spell_bar(&mut self, world: &World) {
        let Some(art) = self.spell_art.take() else {
            return;
        };
        // One loader for every re-list on this thread: its decode cache is what keeps a memory
        // change from decoding all the bar's icons again (B4).
        SPELL_LOADER.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.as_ref().is_some_and(|(id, _)| *id != art.id) {
                *slot = None;
            }
            let (_, loader) = slot.get_or_insert_with(|| (art.id, (art.make)()));
            self.refresh_spell_bar_with(world, loader, &art.meshes);
        });
        self.spell_art = Some(art);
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
        // The quick spell bar's avatar column shows the same actions vertically (UI-01-58),
        // listed through the quick bar's target filter (QUICKSPELL-01-09).
        let (quick, origin) = self.listed_with_origin(
            world,
            &world.spell_memory(sf_game::avatar::HERO_OWNER, 0),
            self.quick_filter,
        );
        let attack_icon = |listed: bool| listed.then(|| Some(ATTACK_ICON.to_string()));
        let quick_icons: Vec<Option<String>> = quick
            .iter()
            .map(|i| meshes.get(i).cloned())
            .chain(attack_icon(self.attack_listed(0)))
            .collect();
        let quick_tips: Vec<Option<sf_ui::Tip>> = quick
            .iter()
            .map(|i| self.item_spell_tips.get(i).cloned())
            .collect();
        // The hero columns show each summoned hero's first three memory slots (D12, UI-01-69).
        let bar = world.local_quick_bar();
        let hero_cols: Vec<HeroColumnListed> = bar
            .iter()
            .enumerate()
            .skip(1)
            .map(|(column, entry)| {
                let items: &[u16] = entry.as_ref().map_or(&[], |c| c.items.as_slice());
                let (items, origin) = self.listed_with_origin(world, items, self.quick_filter);
                let icons: Vec<Option<String>> = items
                    .iter()
                    .map(|i| meshes.get(i).cloned())
                    .chain(attack_icon(self.attack_listed(column)))
                    .collect();
                let tips: Vec<Option<sf_ui::Tip>> = items
                    .iter()
                    .map(|i| self.item_spell_tips.get(i).cloned())
                    .collect();
                (column, origin, icons, tips)
            })
            .collect();
        let listed = (
            icons.clone(),
            quick_icons.clone(),
            hero_cols
                .iter()
                .map(|(_, _, icons, _)| icons.clone())
                .collect(),
        );
        // The same pictures listed again (a load's first tick re-lists the bar after the UI's
        // first commands; PERF-01-R27-perf240-1): the same list, so nothing is set and nothing
        // repaints. A changed art or filter has cleared `quick_seen` before: no shortcut then.
        if self.quick_seen.as_ref() == Some(&bar) && self.spell_listed.as_ref() == Some(&listed) {
            return;
        }
        self.spell_listed = Some(listed);
        self.quick_seen = Some(bar);
        self.hud.set_spell_icons(loader, &icons);
        self.hud.set_spell_tips(&tips);
        self.hud.set_quick_spells(loader, &quick_icons, &quick_tips);
        self.quick_map[0] = origin;
        for (column, origin, icons, tips) in &hero_cols {
            if let Some(map) = self.quick_map.get_mut(*column) {
                *map = origin.clone();
            }
            self.hud.set_quick_hero_column(loader, *column, icons, tips);
        }
        // The spell row and the panel around it repaint (PERF-01-70), not the whole picture.
        self.invalidate_panel();
    }

    /// Show or empty the bottom spell row: the row belongs to the selected figure, so it is shown
    /// only while the avatar is selected (`Game::sync_spell_row`, `CUiMain` 0x009E3550). The row
    /// lists the selected figure's page whole; the quick spell bar lists through
    /// `quick_filter`, the bars' target relation - with only the avatar selected that is the
    /// friend relation to himself, so an enemy spell is not listed under the portraits
    /// (QUICKSPELL-01-09). A no-op when the state does not change, so the icons are not reloaded
    /// every frame.
    pub fn set_spell_row(
        &mut self,
        world: &World,
        show: bool,
        row_character: Option<u8>,
        quick_filter: Option<(BarFilter, u8)>,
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

    /// How many spells the quick bar's avatar column lists now, its attack cell not counted.
    pub fn quick_listed(&self) -> usize {
        self.hud
            .quick_spell_count()
            .saturating_sub(usize::from(self.attack_listed(0)))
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
                // Its sample, like the memory's below, comes with the sim's answer
                // (`Game::absorb_answers`, `SOUND-01-24`): a refused scroll sounds refused.
            }
            CharEvent::Memorise { item, slot } => {
                self.pending.push(sf_game::Command::MemoriseSpell {
                    owner,
                    hero,
                    item,
                    slot: slot.map(|s| u8::try_from(s).unwrap_or(u8::MAX)),
                });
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
        assert!(BarFilter::Enemy.lists(ENEMY, 1, 1));
        assert!(!BarFilter::Enemy.lists(FRIEND, 1, 1));
        assert!(BarFilter::Friend.lists(FRIEND, 1, 1));
        assert!(!BarFilter::Friend.lists(ENEMY, 1, 1));
        assert!(BarFilter::Enemy.lists(ANY, 1, 1) && BarFilter::Friend.lists(ANY, 1, 1));
        assert!(!BarFilter::Enemy.lists(0, 1, 1) && !BarFilter::Friend.lists(0, 1, 1));
        // A spell aimed at a map position (CastType2 4) is not a figure's bar cell; no kind asked
        // (0) tests the relation alone.
        assert!(!BarFilter::Friend.lists(FRIEND, 4, 1));
        assert!(BarFilter::Friend.lists(FRIEND, 4, 0));
    }
}
