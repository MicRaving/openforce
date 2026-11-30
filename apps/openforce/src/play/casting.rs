// SPDX-License-Identifier: GPL-3.0-or-later
//! Spell casting from the spell bar.

use super::*;

impl Game {
    /// The spells of the hero's spell bar, slot by slot (SPELL-01-03).
    pub fn hero_spells(&self) -> Vec<u16> {
        self.world.spellbook(self.hero).to_vec()
    }

    /// The spell-bar slot of the spell the cast tool holds (the HUD frames it, UI-01-44).
    pub fn armed_slot(&self) -> Option<u8> {
        let armed = self.armed?;
        if self.armed_caster.is_some() {
            return None;
        }
        let slot = self.hero_spells().iter().position(|s| *s == armed)?;
        u8::try_from(slot).ok()
    }

    /// The hero the armed spell is cast for when it was chosen in a quick-bar hero column (the
    /// avatar's own cells and the spell bar leave it `None`, UI-01-73).
    pub fn armed_caster(&self) -> Option<u16> {
        self.armed_caster
    }

    /// The spell the cast tool holds, if any.
    pub fn armed_spell(&self) -> Option<u16> {
        self.armed
    }

    /// What the spell bar's slots show now (`UI-01-44`, SPELL-01-01/-07): a slot is unclickable
    /// while the caster's part of the cast test fails (the spell recharges, the mana is short,
    /// the hero cannot cast), and the tooltip marks what is missing red. The target's part of
    /// the test (relation, range) comes after a spell is chosen.
    pub fn spell_slot_states(&self) -> Vec<sf_ui::hud::SpellSlotState> {
        // The bottom row belongs to the selected figure (UI-01-60): with the avatar unselected the
        // row is empty, so no slot is clickable (an armed empty slot answered a click with an
        // error line - the owner's round-36 finding). The selection only: a hover never empties
        // the row (the owner's round-47 finding).
        let Some(caster) = self.row_caster() else {
            return Vec::new();
        };
        let spells = self.world.spellbook(caster).to_vec();
        let figure = self.figure(caster);
        let spells_handler = &self.world.handlers.spells;
        let no_mana = self.world.handlers.no_mana;
        spells
            .iter()
            .map(|spell| {
                let mut alerts = Vec::new();
                let Some(row) = spells_handler.row(*spell) else {
                    return sf_ui::hud::SpellSlotState {
                        enabled: false,
                        cooldown: None,
                        alerts,
                    };
                };
                // Only the spell's own recast is shown; the global cooldown blocks the cast but is
                // not drawn on every slot (UI-01-76).
                let left = self.world.own_recharge_left(caster, *spell);
                let total = row.recast_ticks();
                let cooldown = (left > 0).then(|| sf_ui::hud::Cooldown {
                    remaining_ms: u32::try_from(left.saturating_mul(100)).unwrap_or(u32::MAX),
                    total_ms: u32::try_from(total.saturating_mul(100)).unwrap_or(u32::MAX),
                });
                let silenced = self.world.has_spell_line(caster, 0x48)
                    || self.world.has_spell_line(caster, 0xD8);
                match figure {
                    None => alerts.push("You cannot cast now".into()),
                    Some(f) => {
                        let dead = f.stats.get(sf_game::stats::AttributeId::Life).current() <= 0;
                        if dead || silenced {
                            alerts.push("You cannot cast now".into());
                        } else {
                            let cost = spells_handler.mana_cost(f, row);
                            if !no_mana && f.stats.mana.current() < i32::from(cost) {
                                alerts.push(format!("Not enough mana ({cost} needed)"));
                            }
                        }
                    }
                }
                sf_ui::hud::SpellSlotState {
                    enabled: cooldown.is_none() && alerts.is_empty(),
                    cooldown,
                    alerts,
                }
            })
            .collect()
    }

    /// Whether the spell's own recast still runs: its cell draws the grey sweep and takes no click.
    pub(super) fn cell_is_recharging(&self, caster: u16, spell: u16) -> bool {
        self.world.own_recharge_left(caster, spell) > 0
    }

    /// A click on spell-bar slot `slot` (INPUT-01-08): the cast tool takes the slot's spell and
    /// waits for a target; an empty slot or a spell without a handler says so. A self spell
    /// (SPELL-01-29) and a spell that asks for a friendly figure (SPELL-01-30) cast at once.
    pub fn arm_spell(&mut self, slot: u8) {
        // The bottom row belongs to the selected figure: its own spells, picked a target for.
        let caster = self.row_caster().unwrap_or(self.hero);
        self.arm_spell_for(caster, slot, false);
    }

    /// The quick bar's avatar column cell `slot` (UI-01-58): the avatar casts at the bar's target.
    /// The column is built from the selection like the bottom row (0x009E3550), so with nothing
    /// selected it has no cell and a click arms nothing (SPELL-01-30).
    pub fn arm_quick_spell(&mut self, slot: u8) {
        if self.selection.is_empty() {
            return;
        }
        self.arm_spell_for(self.hero, slot, true);
    }

    /// Press quick-bar cell `(column, row)` as a click does (round 25, the hotkeys): column 0 is
    /// the avatar's column (a cell of it arms the avatar's cast), columns 1..=5 the hero places'
    /// (`arm_hero_spell`, the click's own path, UI-01-73). The shown rows close up under a target
    /// filter, so the row maps back to the cell's memory slot; a row the column does not list
    /// does nothing.
    pub fn press_quick_cell(&mut self, column: usize, row: usize) {
        let Some((source, listed)) = self
            .ui
            .as_ref()
            .map(|ui| (ui.quick_source(column, row), ui.quick_listed_column(column)))
        else {
            return;
        };
        if row >= listed {
            return;
        }
        if column == 0 {
            self.arm_quick_spell(u8::try_from(source).unwrap_or(u8::MAX));
        } else {
            self.arm_hero_spell(column, source);
        }
    }

    /// The figure whose own spells the bottom row shows (r60, `CUiMain` 0x009E3550: the row is the
    /// selected figure's action page): the avatar or a summoned hero selected alone; `None` for
    /// any other selection - several figures with the avatar or a hero among them get no row at
    /// all (`0x009F2780`, UI-01-302).
    pub fn row_caster(&self) -> Option<u16> {
        let [only] = self.selection[..] else {
            return None;
        };
        if only == self.hero {
            return Some(only);
        }
        (0..sf_game::heroes::HERO_SLOTS)
            .filter_map(|p| u8::try_from(p).ok())
            .find_map(|p| {
                self.world
                    .summoned_hero(sf_game::avatar::HERO_OWNER, p)
                    .filter(|f| *f == only)
            })
    }

    /// The spell-memory character of [`Game::row_caster`]: 0 the avatar, `place + 1` a hero.
    pub fn row_character(&self) -> Option<u8> {
        let caster = self.row_caster()?;
        if caster == self.hero {
            return Some(0);
        }
        (0..sf_game::heroes::HERO_SLOTS)
            .filter_map(|p| u8::try_from(p).ok())
            .find(|p| {
                self.world
                    .summoned_hero(sf_game::avatar::HERO_OWNER, *p)
                    .is_some_and(|f| f == caster)
            })
            .map(|p| p + 1)
    }

    /// The figure the bars aim a cell at (`0x009E3550` / `0x009E6840`: entry 0 of a selection of
    /// exactly one figure). `None` for an empty selection, several selected figures, or a
    /// selected figure that is dead or gone.
    fn single_selected_figure(&self) -> Option<u16> {
        let [only] = self.selection[..] else {
            return None;
        };
        self.world
            .figure(only)
            .filter(|f| !f.is_free() && !f.has_flag(sf_game::figure::figure_flags::DEAD))
            .map(|_| only)
    }

    fn arm_spell_for(&mut self, caster: u16, slot: u8, at_bar_target: bool) {
        let Some(spell) = self
            .world
            .spellbook(caster)
            .get(usize::from(slot))
            .copied()
            .filter(|s| *s != 0)
        else {
            self.armed = None;
            return;
        };
        // A recharging spell's cell is not clickable (`spell_slot_states`: the cooldown disables
        // it), so its hotkey - which presses the same cell - does nothing either; it used to queue
        // a cast the sim refused with "The spell is not ready yet" (X3).
        if self.cell_is_recharging(caster, spell) {
            return;
        }
        let known = self.world.handlers.spells.row(spell).map(|r| r.line);
        let friend_figure = self
            .world
            .handlers
            .spells
            .row(spell)
            .is_some_and(sf_game::spells::SpellRow::friend_figure);
        let handled = known.is_some_and(|line| {
            sf_game::spells::IMPLEMENTED_JOBS.contains(&sf_game::spells::spell_job(line))
        });
        if !handled {
            self.notice(&format!("Spell {spell} cannot be cast yet"));
            return;
        }
        // A self spell - an aura or a combat art (SPELL-01-29) - casts on its caster at once,
        // with no target pick, and the tool stays away. Shift still queues it.
        if known.is_some_and(sf_game::spells::is_self_cast) {
            let queued = self.held.is(LiveKey::Shift);
            self.queue(sf_game::Command::Cast {
                caster,
                spell,
                target: sf_game::orders::CastTarget::Figure(caster),
                queued,
            });
            eprintln!(
                "spellforce: spell {spell} cast on self{}",
                if queued { " (queued)" } else { "" }
            );
            return;
        }
        // A spell that asks for a friendly figure - a heal, a blessing, a buff, a summon
        // (`CastType1` 2 friend, `CastType2` 1 figure, SPELL-01-30) - casts at once at the
        // bars' figure target: the one selected figure, the avatar or hero included. The
        // original's bars take entry 0 of a single selection as the target of every cell
        // (0x009E3550) and a cell click sends the cast at it with no cast tool (0x009E6840 ->
        // 0x0069FB90). A hostile, ground or area spell keeps the pick, and so does a click with
        // no single selected figure.
        if friend_figure {
            if let Some(target) = self.single_selected_figure() {
                self.cast_from_bar(caster, spell, target);
                return;
            }
        }
        // With a target pointed at or selected the cell casts at it at once (QUICKSPELL-01).
        if let Some(target) = at_bar_target.then(|| self.bar_cast_target()).flatten() {
            self.cast_from_bar(caster, spell, target);
            return;
        }
        eprintln!("spellforce: spell {spell} chosen: pick a target");
        self.armed = Some(spell);
        self.armed_caster = (caster != self.hero).then_some(caster);
    }

    /// A click on the quick bar's hero column `column` (1..=5), cell `row` (UI-01-73): the cast
    /// tool takes the spell the cell shows and the summoned hero of that column becomes the
    /// caster. An empty cell, a hero that is gone or a spell without a handler says so.
    pub fn arm_hero_spell(&mut self, column: usize, row: usize) {
        let entry = self.world.local_quick_bar().get(column).cloned().flatten();
        let Some((figure, item)) = entry.and_then(|c| Some((c.figure?, *c.items.get(row)?))) else {
            return;
        };
        let spell = self.world.handlers.spells.spell_of_item(item);
        let handled = spell
            .and_then(|s| self.world.handlers.spells.row(s))
            .is_some_and(|r| {
                sf_game::spells::IMPLEMENTED_JOBS.contains(&sf_game::spells::spell_job(r.line))
            });
        let (Some(spell), true) = (spell, handled) else {
            self.notice("This spell cannot be cast yet");
            return;
        };
        // The recharging cell is not clickable (see `arm_spell_for`).
        if self.cell_is_recharging(figure, spell) {
            return;
        }
        // A self spell casts on its hero at once (SPELL-01-29).
        if self
            .world
            .handlers
            .spells
            .row(spell)
            .is_some_and(|r| sf_game::spells::is_self_cast(r.line))
        {
            let queued = self.held.is(LiveKey::Shift);
            self.queue(sf_game::Command::Cast {
                caster: figure,
                spell,
                target: sf_game::orders::CastTarget::Figure(figure),
                queued,
            });
            eprintln!(
                "spellforce: hero {figure} casts spell {spell} on self{}",
                if queued { " (queued)" } else { "" }
            );
            return;
        }
        // A friendly figure spell casts at once (SPELL-01-30): the bar's target is the one
        // selected figure, and with nothing selected the column's own hero - the original's
        // click handler hands the column's figure to the cast when the selection is empty
        // (0x009EBA10's count-0 branch -> 0x009E6840).
        if self
            .world
            .handlers
            .spells
            .row(spell)
            .is_some_and(sf_game::spells::SpellRow::friend_figure)
        {
            let target = self
                .single_selected_figure()
                .or_else(|| self.selection.is_empty().then_some(figure));
            if let Some(target) = target {
                self.cast_from_bar(figure, spell, target);
                return;
            }
        }
        if let Some(target) = self.bar_cast_target() {
            self.cast_from_bar(figure, spell, target);
            return;
        }
        eprintln!("spellforce: hero {figure} takes spell {spell}: pick a target");
        self.armed = Some(spell);
        self.armed_caster = Some(figure);
    }

    /// Put the cast tool away (Escape).
    pub fn disarm(&mut self) {
        self.armed = None;
        self.armed_caster = None;
    }

    /// The bottom spell row belongs to the **selected** figure (`CUiMain`'s QS-sub update
    /// `0x009E3550` builds the action lists only for a single selected figure and fills one
    /// column per selected figure). While the avatar is selected the row shows its memorised
    /// spells; otherwise it is empty - the selected figure's own actions are not distributed per
    /// column yet (UI-01-58 open), and showing the avatar's spells for another figure was the
    /// owner's round-36 finding (an unselected avatar's spells stayed on the bar, and a click on
    /// one was refused). It follows the selection only, never the figure pointed at (the owner's
    /// round-47 finding: hovering a unit emptied the row; only the quick spell bar may follow a
    /// hover). Synced once per frame so every selection path is covered; the UI keeps the last
    /// state, so the icons are reloaded only on a change.
    pub(super) fn sync_spell_row(&mut self) {
        let row = self.selected_bar_mode();
        let row_filter = match row {
            Some(super::targetbar::BarMode::Target { filter, .. })
            | Some(super::targetbar::BarMode::Object { filter }) => Some(filter),
            _ => None,
        };
        let quick_filter = row_filter;
        let row_character = self.row_character();
        // The worker page of the action bar (`+0x7700`, `0x009EE770`): one own building with a
        // worker slot shows its production, not the avatar's spells.
        let worker_page = self.bar_page() == super::targetbar::BarPage::Worker;
        let show = !worker_page && (row.is_some() || row_character.is_some());
        let target = match row {
            Some(super::targetbar::BarMode::Target { figure, .. }) => Some(figure),
            _ => None,
        };
        let hero = self.hero;
        let world = &self.world;
        if let Some(ui) = self.ui.as_mut() {
            ui.set_spell_row(world, show, row_character, quick_filter);
            // The quick bar's icons scale with the target's distance outside the spell's range.
            ui.set_quick_ranges(world, hero, target.filter(|_| show));
        }
    }

    /// The cast tool's left click on the ground (`CastType2` 4/5, SPELL-01-31): the grid cell
    /// under the mouse is the target, as the engine's kind-4/5 arm takes it (0x00A369C0 ->
    /// 0x009A0840 -> the order sender 0x00A364F0 with target id 0 and the cell). A spell aimed at
    /// a figure has no ground target: the click orders nothing and the tool stays, as the engine's
    /// figure arm does when no figure of its kind is under the cursor.
    pub(super) fn cast_at_ground(&mut self, at: Cell) -> Result<(), sf_game::spells::CastError> {
        let Some(spell) = self.armed else {
            return Err(sf_game::spells::CastError::UnknownSpell);
        };
        let position = self
            .world
            .handlers
            .spells
            .row(spell)
            .is_some_and(sf_game::spells::is_position_spell);
        if !position {
            return Err(sf_game::spells::CastError::BadTarget);
        }
        let caster = self.cast_caster()?;
        if self.avatar_gate(caster) && !self.cast_reach_at_ok(caster, spell, at) {
            self.notice(cast_refusal_text(sf_game::spells::CastError::BadTarget));
            return Err(sf_game::spells::CastError::BadTarget);
        }
        let queued = self.held.is(LiveKey::Shift);
        self.queue(sf_game::Command::Cast {
            caster,
            spell,
            target: sf_game::orders::CastTarget::Ground(at),
            queued,
        });
        eprintln!(
            "spellforce: hero casts spell {spell} at the ground ({}, {}){}",
            at.x,
            at.y,
            if queued { " (queued)" } else { "" }
        );
        self.armed = None;
        Ok(())
    }

    /// The caster of the armed spell: the hero the spell was chosen for in a quick-bar column,
    /// else the avatar - which must be selected (INPUT-01-22: only a selected avatar is cast for).
    fn cast_caster(&mut self) -> Result<u16, sf_game::spells::CastError> {
        let caster = self.armed_caster.unwrap_or(self.hero);
        if self.armed_caster.is_none() && !self.hero_selected() {
            self.notice("Select your hero first");
            return Err(sf_game::spells::CastError::NoCaster);
        }
        Ok(caster)
    }

    /// Whether `caster` may cast `spell` at figure `target` (`0x00A37C20` / `0x00A364F0`: the
    /// cast test, before the order). For the player's own avatar in the third-person camera the
    /// engine also asks the walk region of the two cells (`0x00750B96`; SPELL-01-31).
    pub(super) fn cast_allowed(&self, caster: u16, spell: u16, target: u16) -> bool {
        let tested = self.world.can_cast(caster, spell, target).is_ok();
        tested && (!self.avatar_gate(caster) || self.cast_reach_ok(caster, spell, target))
    }

    /// Whether `caster` may cast `spell` at the map position `at` (the position arm of the same
    /// test: `[MinRange, MaxRange]` of the row, `0x006F8C06` step 3). A figure spell has no
    /// position target.
    pub(super) fn cast_allowed_at(&self, caster: u16, spell: u16, at: Cell) -> bool {
        let Some(row) = self.world.handlers.spells.row(spell) else {
            return false;
        };
        if !sf_game::spells::is_position_spell(row) {
            return false;
        }
        let tested = self.world.can_cast_at(caster, spell, at).is_ok();
        tested
            && (!self.avatar_gate(caster)
                || self
                    .world
                    .figure(caster)
                    .is_some_and(|f| sf_game::spells::cell_in_cast_range(row, f.cell, at)))
    }

    /// The sixth argument of the engine's cast test (`check`, `0x006F8C06`) is set for the
    /// player's own avatar in the third-person camera only (`0x00A364F0` + `0x007E66B0`); in the
    /// RTS camera the order goes out at any distance and the walk closes it (SPELL-01-31).
    fn avatar_gate(&self, caster: u16) -> bool {
        self.camera.third_person && caster == self.hero
    }

    /// The position arm of the gate: the row's `[MinRange, MaxRange]` around the caster's cell
    /// (`0x006F8C06` step 3: the cell distance against 0x0066DFD0/0x0066DDC0).
    fn cast_reach_at_ok(&self, caster: u16, spell: u16, at: Cell) -> bool {
        let (Some(c), Some(row)) = (
            self.world.figure(caster),
            self.world.handlers.spells.row(spell),
        ) else {
            return false;
        };
        sf_game::spells::cell_in_cast_range(row, c.cell, at)
    }

    /// The figure arm of the gate: the engine casts a look from the target's cell at the row's
    /// range and asks whether the caster's cell carries it (`0x006F8C06` -> `0x006F8D2A` ->
    /// `0x00750B96`, `World::cast_reach_ok`), so a wall or water between the two refuses the cast
    /// (SPELL-01-04).
    fn cast_reach_ok(&self, caster: u16, spell: u16, target: u16) -> bool {
        let Some(row) = self.world.handlers.spells.row(spell) else {
            return false;
        };
        self.world.cast_reach_ok(caster, target, row)
    }

    /// The cast tool's left click on figure `target` (INPUT-01-08): the cast test, then the cast
    /// order; the tool is put away after a cast and keeps the spell after a refusal. With Shift
    /// held the cast is queued behind the hero's current order (INPUT-01-21).
    ///
    /// The cast goes to the **selected** avatar (the owner's round-35 finding): the cast command's
    /// caster is the player's selected figure, and the engine sends it per selected figure like
    /// every other order (INPUT-01-08/12). An unselected avatar is not cast for.
    pub fn cast_at(&mut self, target: u16) -> Result<(), sf_game::spells::CastError> {
        let Some(spell) = self.armed else {
            return Err(sf_game::spells::CastError::UnknownSpell);
        };
        // A hero chosen in the quick bar's hero column casts for itself; the avatar's own spells
        // need the avatar selected.
        let caster = self.cast_caster()?;
        if self.avatar_gate(caster) && !self.cast_reach_ok(caster, spell, target) {
            self.notice(cast_refusal_text(sf_game::spells::CastError::BadTarget));
            return Err(sf_game::spells::CastError::BadTarget);
        }
        let queued = self.held.is(LiveKey::Shift);
        // The cast is a command: the sim runs the test and the order at the next tick's start
        // (PERF-02-multicore), and its answer comes back with the other commands' answers.
        self.queue(sf_game::Command::Cast {
            caster,
            spell,
            target: sf_game::orders::CastTarget::Figure(target),
            queued,
        });
        eprintln!(
            "spellforce: hero casts spell {spell} at figure {target}{}",
            if queued { " (queued)" } else { "" }
        );
        self.armed = None;
        Ok(())
    }
}

/// The line the HUD shows when a cast is refused (message 0x21 for mana; ours for the rest).
pub fn cast_refusal_text(why: sf_game::spells::CastError) -> &'static str {
    use sf_game::spells::CastError;
    match why {
        CastError::NotEnoughMana => "Not enough mana",
        CastError::Recharging => "The spell is not ready yet",
        CastError::WrongRelation => "Not a valid target for this spell",
        CastError::BadTarget => "No valid target",
        CastError::Silenced => "You cannot cast now",
        CastError::NotImplemented => "This spell cannot be cast yet",
        CastError::UnknownSpell | CastError::NoCaster => "Cannot cast",
    }
}

#[cfg(test)]
mod tests {
    //! A friendly-figure spell on a selected figure casts at once, from either bar
    //! (SPELL-01-30): the click chain 0x009E3550 / 0x009E6840 -> 0x0069FB90 hands the one
    //! selected entry to the cast and no cast tool is taken.

    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use sf_game::spells::{relation, school, LineRow, SpellRow};

    use super::*;

    /// Healing (spell 19, line 2, job 2, `CastType1` 2 / `CastType2` 1): power 15, 20 mana.
    const HEAL: u16 = 19;
    /// The spell item Healing is memorised as (chunk 2018: item -> spell; any id serves here).
    const HEAL_ITEM: u16 = 1025;

    /// The heal row and its line, as the install has them.
    fn install_heal(world: &mut World) {
        world.handlers.spells.insert_row(SpellRow {
            id: HEAL,
            line: 2,
            mana: 20,
            cast_ms: 1000,
            recast_ms: 2000,
            min_range: 0,
            max_range: 15,
            relation: relation::FRIEND,
            target_kind: 1,
            params: [15, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            ..SpellRow::default()
        });
        world.handlers.spells.insert_line(LineRow {
            id: 2,
            school: school::FIRE,
            ..LineRow::default()
        });
        world.handlers.spells.insert_item_spell(HEAL_ITEM, HEAL);
    }

    /// A game with the hero (figure 1) at (32, 32) on flat ground: 20 of 60 life, 100 mana,
    /// charisma 40 and Healing in bar slot 0. The heal's power (40 + 15) * 15 * 2 / 100 = 16
    /// restores the whole wound.
    fn heal_game() -> Game {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let mut hero = Figure {
            owner: 1,
            cell: Cell::new(32, 32),
            ..Figure::default()
        };
        hero.stats.life.base = 60;
        hero.stats.life.used = 40;
        hero.stats.mana.base = 100;
        hero.stats.charisma.base = 40;
        world.insert(1, hero);
        install_heal(&mut world);
        world.set_spellbook(1, vec![HEAL]);
        let live = sf_render::build_live_scene(&world, Some(1)).unwrap();
        let mut game = Game::new(world, live, 1, false);
        game.select(Some(1));
        game
    }

    /// [`heal_game`] plus a summoned hero (figure 2) at (34, 32), 20 of 40 life, in quick-bar
    /// column 1 with Healing as its first memorised spell.
    fn hero_column_game() -> Game {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let mut hero = Figure {
            owner: 1,
            cell: Cell::new(32, 32),
            ..Figure::default()
        };
        hero.stats.life.base = 60;
        hero.stats.life.used = 40;
        hero.stats.mana.base = 100;
        hero.stats.charisma.base = 40;
        world.insert(1, hero);
        let mut summoned = Figure {
            owner: 1,
            cell: Cell::new(34, 32),
            ..Figure::default()
        };
        summoned.stats.life.base = 40;
        summoned.stats.life.used = 20;
        summoned.stats.mana.base = 100;
        summoned.stats.charisma.base = 40;
        world.insert(2, summoned);
        world.start_idle(2);
        install_heal(&mut world);
        world
            .heroes
            .summoned
            .insert((sf_game::avatar::HERO_OWNER, 0), 2);
        let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
        memory[0] = HEAL_ITEM;
        world.set_spell_memory(sf_game::avatar::HERO_OWNER, 1, Some(2), memory);
        let live = sf_render::build_live_scene(&world, Some(1)).unwrap();
        Game::new(world, live, 1, false)
    }

    fn life(game: &Game) -> i32 {
        game.world().figure(1).unwrap().stats.life.current()
    }

    fn life_of(game: &Game, figure: u16) -> i32 {
        game.world().figure(figure).unwrap().stats.life.current()
    }

    #[test]
    fn a_heal_on_the_selected_avatar_casts_at_once_and_restores_its_life() {
        let mut game = heal_game();
        assert_eq!(life(&game), 20, "hurt to 20 of 60");
        game.arm_spell(0);
        assert_eq!(
            game.armed_spell(),
            None,
            "a friendly spell takes no cast tool (base: Some(19))"
        );
        for _ in 0..40 {
            game.step_once();
        }
        // The heal restored 16 of the 40 missing life; natural regeneration may add a point
        // over the 4 s the cast takes, so the floor is what is pinned.
        assert!(
            life(&game) >= 36,
            "the heal restored its 16: {}",
            life(&game)
        );
        assert_eq!(
            game.world().figure(1).unwrap().stats.mana.current(),
            80,
            "the cast paid its 20 mana"
        );
    }

    /// X3: the key of a recharging spell's cell does nothing - the cell is not clickable, so no
    /// cast is queued and no "not ready yet" line is shown (base: the line appeared).
    #[test]
    fn the_key_of_a_recharging_spell_posts_no_notice() {
        let mut game = heal_game();
        game.arm_spell(0);
        for _ in 0..12 {
            game.step_once();
        }
        assert!(
            game.world().own_recharge_left(1, HEAL) > 0,
            "the first cast started its recast"
        );
        let mana = game.world().figure(1).unwrap().stats.mana.current();
        assert!(
            game.cell_is_recharging(1, HEAL),
            "the cell the key presses is not clickable"
        );
        game.key_action(sf_ui::Action::SpellSlot(0));
        for _ in 0..3 {
            game.step_once();
        }
        assert!(
            game.world().figure(1).unwrap().stats.mana.current() >= mana,
            "no second cast was paid"
        );
    }

    #[test]
    fn the_quick_bar_casts_the_heal_on_the_selected_avatar_too() {
        let mut game = heal_game();
        game.arm_quick_spell(0);
        assert_eq!(game.armed_spell(), None, "no cast tool from the quick bar");
        for _ in 0..40 {
            game.step_once();
        }
        assert!(life(&game) > 20, "the quick bar's heal restored life");
    }

    #[test]
    fn the_spell_slot_key_presses_the_slot_like_a_click() {
        // HotbarKeys: the key takes the click's own path (base: the action does not exist).
        let mut game = heal_game();
        assert_eq!(
            game.keymap()
                .action_of(sf_ui::Binding::alt(LiveKey::Digit(1))),
            Some(sf_ui::Action::SpellSlot(0))
        );
        game.key_action(sf_ui::Action::SpellSlot(0));
        assert_eq!(game.armed_spell(), None, "the heal casts at once");
        for _ in 0..40 {
            game.step_once();
        }
        assert!(
            life(&game) >= 36,
            "the heal restored its 16: {}",
            life(&game)
        );
        // An empty slot arms nothing.
        game.key_action(sf_ui::Action::SpellSlot(5));
        assert_eq!(game.armed_spell(), None);
    }

    #[test]
    fn a_heal_without_a_single_selected_figure_keeps_the_cast_tool() {
        let mut game = heal_game();
        game.select(None);
        game.arm_spell(0);
        assert_eq!(
            game.armed_spell(),
            Some(HEAL),
            "nothing selected: the tool takes the spell, as before"
        );
    }

    #[test]
    fn a_heal_with_several_figures_selected_keeps_the_cast_tool() {
        let mut game = heal_game();
        let mut friend = Figure {
            owner: 1,
            cell: Cell::new(33, 32),
            ..Figure::default()
        };
        friend.stats.life.base = 60;
        game.world_for_script().insert(2, friend);
        game.select_many(vec![1, 2]);
        game.arm_spell(0);
        assert_eq!(
            game.armed_spell(),
            Some(HEAL),
            "several selected: the tool stays"
        );
    }

    #[test]
    fn a_hostile_spell_keeps_the_cast_tool_on_the_selected_avatar() {
        // Pain (spell 14, line 18, `CastType1` 1) is the stand-in row of a world without data.
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        world.insert(
            1,
            Figure {
                owner: 1,
                cell: Cell::new(32, 32),
                ..Figure::default()
            },
        );
        world.set_spellbook(1, vec![14]);
        let live = sf_render::build_live_scene(&world, Some(1)).unwrap();
        let mut game = Game::new(world, live, 1, false);
        game.select(Some(1));
        game.arm_spell(0);
        assert_eq!(
            game.armed_spell(),
            Some(14),
            "an enemy spell still picks its target"
        );
    }

    #[test]
    fn a_hero_columns_friendly_spell_casts_at_its_own_hero_with_nothing_selected() {
        // No selection: the original's click handler hands the column's own figure to the cast
        // (0x009EBA10's count-0 branch -> 0x009E6840, SPELL-01-30).
        let mut game = hero_column_game();
        game.select(None);
        game.arm_hero_spell(1, 0);
        assert_eq!(
            game.armed_spell(),
            None,
            "no tool: the column's hero is the target"
        );
        for _ in 0..40 {
            game.step_once();
        }
        assert!(
            life_of(&game, 2) > 20,
            "the summon healed itself: {}",
            life_of(&game, 2)
        );
        assert_eq!(
            game.world().figure(2).unwrap().stats.mana.current(),
            80,
            "the hero paid its 20 mana"
        );
    }

    #[test]
    fn a_hero_columns_friendly_spell_casts_at_the_one_selected_friend() {
        // One selected figure: it is the bars' target, so the hero's heal lands on the avatar
        // (0x009E3550 / 0x009E6840, SPELL-01-30).
        let mut game = hero_column_game();
        game.select(Some(1));
        game.arm_hero_spell(1, 0);
        assert_eq!(game.armed_spell(), None, "no tool with a selected friend");
        for _ in 0..40 {
            game.step_once();
        }
        assert!(
            life(&game) > 20,
            "the avatar took the hero's heal: {}",
            life(&game)
        );
        let mana = game.world().figure(2).unwrap().stats.mana.current();
        assert!(mana < 100, "the hero cast it: mana {mana}");
    }

    #[test]
    fn the_avatar_quick_bar_arms_nothing_without_a_selection() {
        // The avatar's column is built from the selection (0x009E3550): with nothing selected it
        // has no cell, so a click must not leave a spell armed (SPELL-01-30).
        let mut game = heal_game();
        game.select(None);
        game.arm_quick_spell(0);
        assert_eq!(game.armed_spell(), None, "no cell without a selection");
        for _ in 0..40 {
            game.step_once();
        }
        assert_eq!(
            game.world().figure(1).unwrap().stats.mana.current(),
            100,
            "nothing was cast"
        );
    }

    #[test]
    fn a_job_zero_line_takes_the_cast_tool_instead_of_a_refusal() {
        // SPELL-01-34: `AddSpell` gives the five job-0 lines (Holy Might, Fear, Wall/Ring of
        // Rocks) no handler. The engine accepts the cast and nothing runs, so the bar must arm
        // the tool instead of answering "This spell cannot be cast yet" (the base: armed None).
        use sf_game::spells::{relation, SpellRow};
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        world.insert(
            1,
            Figure {
                owner: 1,
                cell: Cell::new(32, 32),
                ..Figure::default()
            },
        );
        world.handlers.spells.insert_row(SpellRow {
            id: 3547,
            line: 57,
            mana: 15,
            cast_ms: 1000,
            recast_ms: 2000,
            min_range: 0,
            max_range: 6,
            relation: relation::ENEMY,
            target_kind: 1,
            params: [15, 3, 60, 0, 2000, 30000, 0, 0, 0, 0],
            ..SpellRow::default()
        });
        world.set_spellbook(1, vec![3547]);
        let live = sf_render::build_live_scene(&world, Some(1)).unwrap();
        let mut game = Game::new(world, live, 1, false);
        game.select(Some(1));
        game.arm_spell(0);
        assert_eq!(
            game.armed_spell(),
            Some(3547),
            "a job-0 line is a castable spell with no effect"
        );
    }
}
