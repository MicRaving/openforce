// SPDX-License-Identifier: GPL-3.0-or-later
//! The multi-selection panel: one small portrait per group of the selection (UI-01-46).

use super::*;

/// What a selection cell draws, for the scenario probe (`ui.cell_pictures`, TST-04).
#[derive(Clone, Copy, Debug)]
pub enum CellFace<'a> {
    /// A 2-D `UiTypes` picture of the unit (0x00973D40, UI-01-110).
    Picture(&'a sf_ui::rtspanel::UnitPicture),
    /// The hero's live face (0x00A48170: no 2-D picture).
    Face,
    /// A model's head crop (ours: a unit the `UiTypes` table lacks shows its own model's top
    /// quarter instead of the engine's red-cross placeholder, `sf_ui::bust::HEAD_CROP`).
    HeadCrop,
    /// Nothing: the cell draws neither a picture nor a face.
    Empty,
}

/// One group of the selection as the panel shows it.
pub struct Portrait {
    /// The figures of the group.
    pub members: Vec<u16>,
    /// The unit type of the group's first figure, for its name.
    pub unit_id: u16,
    /// Its race (a unit-less worker is named by it).
    pub race: u8,
    /// Whether the first figure is a worker of the player.
    pub worker: bool,
    /// Whether the first figure is the hero (named by the hero's name).
    pub hero: bool,
    /// The name of the first figure when it is a summoned hero (its record's, HERO-01-12).
    pub title: Option<String>,
    /// Whether the group is the active part of the selection.
    pub active: bool,
    /// The bust of the group's first figure: only a hero's cell shows a face.
    pub bust: Option<Bust>,
    /// The cell's 2-D picture (0x00A48170, UI-01-110); `None` for a hero (the face).
    pub picture: Option<sf_ui::rtspanel::UnitPicture>,
}

impl GameUi {
    /// Show these groups in the detail view (an empty list: the single detail view).
    pub fn set_portraits(&mut self, portraits: Vec<Portrait>, overflow: bool) {
        // The same groups with the same faces (a selected worker took up a tool: its model was
        // dressed anew, nothing the panel draws changed): the panel, its pictures and the kept
        // HUD picture stay (a repaint of the whole HUD was 13-20 ms a time while 60 walked).
        // The play side restores the active flags right after.
        let same = self.portraits_overflow == overflow
            && self.portraits.len() == portraits.len()
            && self.portraits.iter().zip(&portraits).all(|(a, b)| {
                a.members == b.members
                    && a.unit_id == b.unit_id
                    && a.race == b.race
                    && a.worker == b.worker
                    && a.hero == b.hero
                    && a.title == b.title
                    && a.picture == b.picture
                    && a.bust.is_none()
                    && b.bust.is_none()
            });
        if same {
            return;
        }
        // A change of what the cells show (a group's picture or members) with the same number
        // of cells and no hero face among them is a change of the panel's zone, which the
        // zone keys see (`MultiCell`: life, count, active, picture): a partial repaint. A
        // hero's face is a picture of its own and a different number of cells moves the
        // panel's frame: those repaint the whole HUD.
        let zone_only = self.portraits_overflow == overflow
            && self.portraits.len() == portraits.len()
            && self.portraits.iter().all(|p| p.bust.is_none())
            && portraits.iter().all(|p| p.bust.is_none());
        self.portraits_overflow = overflow;
        self.portraits = portraits;
        self.portrait_pics.clear();
        self.cell_step.clear();
        self.portrait_epoch += 1;
        self.asked.retain(|tag, _| *tag < 16);
        self.portrait_press = None;
        if !zone_only {
            // Every cell, border and bar of the panel lies inside the detail view's zone
            // (`multi_cell`, 3 x 2 or 4 x 3 cells from (6, DETAIL_ORIGIN_Y + 9)): the selection's
            // zones repaint (PERF-01-70), not the whole picture.
            self.invalidate_selection();
        }
    }
    /// Mark which groups are active (the borders show it).
    pub fn set_portrait_active(&mut self, active: &[bool]) {
        for (p, a) in self.portraits.iter_mut().zip(active) {
            p.active = *a;
        }
    }

    /// How many portraits the panel shows (0: the single detail view).
    pub fn selection_portraits(&self) -> usize {
        self.portraits.len().min(sf_ui::hud::MULTI_MAX)
    }

    /// Whether more than twelve groups are selected (the overflow arrow `imgOverflow` shows).
    pub fn portraits_overflow(&self) -> bool {
        self.portraits_overflow
    }

    /// The portrait clicks (index, right button) since the last call.
    pub fn take_portrait_clicks(&mut self) -> Vec<(usize, bool)> {
        std::mem::take(&mut self.portrait_clicks)
    }

    /// The portrait under the pointer.
    pub fn portrait_under_pointer(&self) -> Option<usize> {
        let (x, y) = self.pointer?;
        sf_ui::hud::multi_cell_at(self.selection_portraits(), x, y)
    }

    /// The cells the HUD state carries: life, count and activity of each group.
    pub(super) fn multi_cells(&self, world: &World) -> Vec<sf_ui::hud::MultiCell> {
        self.portraits
            .iter()
            .take(sf_ui::hud::MULTI_MAX)
            .map(|p| {
                let mut life = (0, 0);
                let mut mana = (0, 0);
                let mut count = 0u16;
                for slot in &p.members {
                    let Some(f) = world.figure(*slot).filter(|f| !f.is_free()) else {
                        continue;
                    };
                    let a = f.stats.get(AttributeId::Life);
                    life.0 += a.current();
                    life.1 += i32::from(a.max());
                    let m = f.stats.get(AttributeId::Mana);
                    mana.0 += m.current();
                    mana.1 += i32::from(m.max());
                    count += 1;
                }
                sf_ui::hud::MultiCell {
                    life,
                    mana,
                    count,
                    active: p.active,
                    picture: p.picture,
                }
            })
            .collect()
    }

    /// The tooltip of a portrait: what its click does (0x00A47170, UI-01-364), under our title of
    /// the unit's name and how many, and over our line of their life.
    pub(super) fn portrait_tip(&self, i: usize, state: &HudState) -> Option<sf_ui::Tip> {
        let p = self.portraits.get(i)?;
        let cell = state.multi.get(i)?;
        let first = p.members.first().copied().unwrap_or(0);
        let name = if p.hero && !self.hero_name.is_empty() {
            self.hero_name.clone()
        } else if let Some(title) = &p.title {
            title.clone()
        } else {
            self.figure_name(p.unit_id, p.race, p.worker, first, None)
        };
        let title = if cell.count > 1 {
            format!("{name} x{}", cell.count)
        } else {
            name
        };
        // Every cell takes the orders while none is highlighted.
        let highlighted = cell.active && state.multi.iter().any(|c| !c.active);
        let text = self
            .ext_text(sf_ui::tipdata::hud::selection_cell(highlighted, cell.count))
            .map(|(_, body)| body)
            .filter(|b| !b.is_empty());
        let life = format!("{}: {}/{}", self.ui_word(0x1137), cell.life.0, cell.life.1);
        Some(sf_ui::Tip::new(
            title,
            text.into_iter()
                .chain([life])
                .collect::<Vec<_>>()
                .join("\n"),
        ))
    }

    /// What each cell draws, for the scenario probe (`ui.cell_pictures`, TST-04): its 2-D
    /// picture, a hero's live face, a model's head crop (a unit the UiTypes table lacks, ours),
    /// or nothing. The `picture` alone cannot tell these apart, so a head crop or an empty cell
    /// used to read as a hero's face and a missing picture could not fail a scenario.
    pub fn portrait_cell_faces(&self) -> Vec<CellFace<'_>> {
        self.portraits
            .iter()
            .map(|p| match (&p.picture, &p.bust) {
                (Some(picture), _) => CellFace::Picture(picture),
                (None, Some(bust)) if bust.is_head_crop() => CellFace::HeadCrop,
                (None, Some(_)) => CellFace::Face,
                (None, None) => CellFace::Empty,
            })
            .collect()
    }

    /// How much of each cell's rendered face the figure covers, in percent, for the scenario
    /// probe (`ui.cell_ink`): `None` without a rendered face.
    pub fn portrait_cell_ink(&self) -> Vec<Option<u32>> {
        self.portrait_pics
            .iter()
            .map(|(_, pic)| {
                let pic = pic.as_ref()?;
                let all = u64::from(pic.width()) * u64::from(pic.height());
                let ink = (0..pic.height())
                    .flat_map(|y| (0..pic.width()).map(move |x| (x, y)))
                    .filter(|(x, y)| pic.pixel(*x, *y).is_some_and(|p| p[3] > 127))
                    .count() as u64;
                u32::try_from(ink * 100 / all.max(1)).ok()
            })
            .collect()
    }

    /// The character window's doll as drawn, for the window scenarios (`ui.doll`): the share of
    /// its picture's height its ink starts and ends at (per cent), and the mean brightness of its
    /// left and right third (the light stands to the viewer's left, UI-01-337).
    pub fn doll_look(&self) -> Option<serde_json::Value> {
        let pic = self.window.as_ref()?.hero_picture()?;
        let ink: Vec<(u32, u32, u32)> = (0..pic.height())
            .flat_map(|y| (0..pic.width()).map(move |x| (x, y)))
            .filter_map(|(x, y)| {
                let p = pic.pixel(x, y).filter(|p| p[3] > 127)?;
                Some((
                    x,
                    y,
                    p.iter().take(3).map(|c| u32::from(*c)).sum::<u32>() / 3,
                ))
            })
            .collect();
        let (left, right) = (
            ink.iter().map(|p| p.0).min()?,
            ink.iter().map(|p| p.0).max()?,
        );
        let third = (right - left) / 3;
        let mean = |of: &dyn Fn(u32) -> bool| {
            let side: Vec<u32> = ink.iter().filter(|p| of(p.0)).map(|p| p.2).collect();
            side.iter().sum::<u32>() / u32::try_from(side.len().max(1)).unwrap_or(1)
        };
        let share = |y: u32| y * 100 / pic.height().max(1);
        Some(serde_json::json!({
            "top": share(ink.iter().map(|p| p.1).min()?),
            "bottom": share(ink.iter().map(|p| p.1).max()?),
            "left_light": mean(&|x| x < left + third),
            "right_light": mean(&|x| x > right - third),
        }))
    }

    /// The pictures for the HUD scene, by cell.
    pub(super) fn portrait_busts(&self) -> Vec<Option<&Surface>> {
        self.portrait_pics.iter().map(|p| p.1.as_ref()).collect()
    }

    /// A press or release on a portrait cell; true when the pointer was on one.
    pub(super) fn portrait_button(&mut self, pressed: bool) -> bool {
        let Some(i) = self.portrait_under_pointer() else {
            self.portrait_press = None;
            return false;
        };
        if pressed {
            self.portrait_press = Some(i);
        } else if self.portrait_press.take() == Some(i) {
            self.portrait_clicks.push((i, false));
        }
        true
    }

    /// A right click on a portrait (centre the view on the group): true when it was on one.
    pub fn portrait_right_click(&mut self) -> bool {
        match self.portrait_under_pointer() {
            Some(i) => {
                self.portrait_clicks.push((i, true));
                true
            }
            None => false,
        }
    }

    /// The text a script's `SetInfoText{Tag, String}` shows: the game's text for the tag in the
    /// chosen language (the tutorial's `TutInfoNNN` rows, chunk 2016), else the script's own
    /// (German) `String`, as for a dialog line (DIALOG-01-10).
    pub fn script_text(&self, tag: &str, fallback: &str) -> String {
        self.texts.resolve(tag, fallback)
    }

    /// The quick-select button under the pointer (the avatar's, a hero place's, a race button;
    /// [`sf_ui::Hud::quick_select_at`]): their right click centres the view (UI-01-322).
    pub fn quick_select_under_pointer(&self) -> Option<sf_ui::HudAction> {
        let (x, y) = self.pointer?;
        self.hud.quick_select_at(x, y)
    }

    /// Whether the pointer is on the formation button (its right click dissolves).
    pub fn formation_button_under_pointer(&self) -> bool {
        self.pointer
            .is_some_and(|(x, y)| self.hud.formation_button_at(x, y))
    }

    /// Whether the pointer is on the monument button (its right click centres the view on the
    /// monuments one after another, UI-01-276).
    pub fn monument_button_under_pointer(&self) -> bool {
        self.pointer
            .is_some_and(|(x, y)| self.hud.monument_button_at(x, y))
    }

    /// Whether the pointer is on the detail view's picture (the large portrait) while it shows one
    /// thing (mode 1, 0x00A48780), not the cells of a group.
    pub fn detail_picture_under_pointer(&self) -> bool {
        self.portraits.is_empty()
            && self
                .pointer
                .is_some_and(|(x, y)| sf_ui::hud::inside(sf_ui::hud::DETAIL_WINDOW, x, y))
    }

    /// Whether the avatar is in the selection: its button's held face (UI-01-79).
    pub fn set_avatar_selected(&mut self, selected: bool) {
        self.hud.set_avatar_selected(selected);
    }

    /// Show the extended status icons (the Game row `UserInterface/ExtendedStatusIcons`, ours,
    /// UI-01-81b). Off: the original's four a side, drawn exactly as before.
    pub fn set_extended_status(&mut self, on: bool) {
        // Unchanged: nothing to repaint (PERF-01-R27-perf240-1).
        if self.hud.extended_status() == on {
            return;
        }
        self.hud.set_extended_status(on);
        // The icons stand in the detail view's and the avatar's boxes (UI-01-81b, O5-43).
        self.damage_zones(|z| vec![z.detail, z.bars[0]]);
    }

    /// Whether the extended status icons are on (the scenario probe).
    pub fn extended_status(&self) -> bool {
        self.hud.extended_status()
    }

    /// Fill the time left of `figure`'s status icons, in the order of `state.buffs` and
    /// `state.debuffs` (both from [`World::portrait_effects`]). Only while the extended icons are
    /// on; off, the clocks stay empty and the original's icons draw.
    pub(super) fn fill_effect_clocks(
        &self,
        state: &mut HudState,
        world: &World,
        figure: u16,
        avatar: bool,
    ) {
        state.buff_clocks.clear();
        state.debuff_clocks.clear();
        // Watched with the row off too (one look a tick, nothing drawn), so the bars are right
        // the moment it is switched on.
        self.effect_clocks.observe(world);
        if !self.hud.extended_status() {
            return;
        }
        // The portrait's effects are the figure's spell list filtered in its order: each one is
        // the next slot of the list carrying its line.
        let slots = world.handlers.spell_table.on_figure(figure);
        let mut next = 0;
        for e in world.portrait_effects(figure, avatar) {
            let found = slots.iter().skip(next).position(|i| {
                world
                    .handlers
                    .spell_table
                    .get(*i)
                    .is_some_and(|s| s.line == e.line)
            });
            let clock = found.and_then(|k| {
                let slot = slots.get(next + k).copied()?;
                next += k + 1;
                self.effect_clocks.clock(world, slot)
            });
            if e.debuff {
                state.debuff_clocks.push(clock);
            } else {
                state.buff_clocks.push(clock);
            }
        }
    }
}

/// The time left of every lasting effect, read from the sim's spell slots and never written
/// (ours, UI-01-81b; idea from the mod BetterIcons by Somka). Display only: the sim neither knows
/// nor reads it.
///
/// - An effect that steps (Fire Burst, Poison, Fire Ball's burn: [`Kind::Burn`]; Ice Burst:
///   [`Kind::IceStrike`]) is counted from its slot's step count and the spell's own parameters,
///   the same numbers its handler reads.
/// - Any other effect whose slot timer only runs down (the blessings, curses, auras, holds,
///   shields) ends when the timer does: the time left is the timer, the length the highest it was
///   seen at (a recast that adds to it lengthens it).
/// - An effect whose timer starts over at its end (a hold in periods, an area effect) has no
///   known end; once one of the same spell was watched from its start to its end, that length is
///   kept for the session and counted down from the effect's start. Before that: no bar.
///
/// Every slot is watched from the first frame on, not only the shown figure's, so a figure that
/// is selected later shows its bars at once.
///
/// [`Kind::Burn`]: sf_game::spells::Kind::Burn
/// [`Kind::IceStrike`]: sf_game::spells::Kind::IceStrike
#[derive(Default)]
pub struct EffectClocks {
    book: std::cell::RefCell<ClockBook>,
}

#[derive(Default)]
struct ClockBook {
    /// The tick of the last look; `None` before the first.
    tick: Option<u64>,
    watches: BTreeMap<u16, Watch>,
    /// The learned length of a stepping effect, by spell id (ticks).
    learned: BTreeMap<u16, u64>,
}

/// What was seen of one slot.
#[derive(Clone, Copy, Debug)]
struct Watch {
    spell: u16,
    job: u16,
    /// The timer at the last look, and the highest it was seen at since it last grew.
    last: u16,
    total: u16,
    /// The timer started over at its end: the slot steps.
    periodic: bool,
    /// The tick it appeared at (`None`: it was there at the first look).
    born: Option<u64>,
    /// The last tick it was seen at.
    seen: u64,
}

impl EffectClocks {
    /// Look at the spell slots once per tick.
    pub(super) fn observe(&self, world: &World) {
        if self.book.borrow().tick == Some(world.tick) {
            return;
        }
        let slots = world
            .handlers
            .spell_table
            .iter()
            .map(|(i, s)| (i, (s.spell, s.job, s.to_do)))
            .collect();
        self.observe_slots(world.tick, &slots);
    }

    /// One look at the slots at tick `now`: index -> (spell, job, timer).
    fn observe_slots(&self, now: u64, slots: &BTreeMap<u16, (u16, u16, u16)>) {
        let mut book = self.book.borrow_mut();
        if book.tick == Some(now) {
            return;
        }
        if book.tick.is_some_and(|t| t > now) {
            // Another world (a load): start over.
            *book = ClockBook::default();
        }
        let prev = book.tick;
        let elapsed = prev.map_or(0, |p| now - p);
        let ClockBook {
            watches, learned, ..
        } = &mut *book;
        watches.retain(|i, w| {
            let same = slots
                .get(i)
                .is_some_and(|(spell, job, _)| *spell == w.spell && *job == w.job);
            if !same && w.periodic {
                if let Some(born) = w.born {
                    learned.insert(w.spell, (w.seen.saturating_sub(born) + 1).max(1));
                }
            }
            same
        });
        for (&i, &(spell, job, to_do)) in slots {
            match watches.get_mut(&i) {
                Some(w) => {
                    if to_do > w.last {
                        // A timer that ran out since the last look and was set again: the
                        // handler started a new period. One that grew while still running: a
                        // recast lengthened it.
                        if w.total > 0 && u64::from(w.last) <= elapsed {
                            w.periodic = true;
                        } else {
                            w.total = to_do;
                        }
                    }
                    w.last = to_do;
                    w.seen = now;
                }
                None => {
                    watches.insert(
                        i,
                        Watch {
                            spell,
                            job,
                            last: to_do,
                            total: to_do,
                            periodic: false,
                            born: prev.map(|p| p + 1),
                            seen: now,
                        },
                    );
                }
            }
        }
        book.tick = Some(now);
    }

    /// The time left of spell slot `index` (see the type's notes); `None` when not known.
    pub(super) fn clock(&self, world: &World, index: u16) -> Option<sf_ui::hud::EffectClock> {
        let slot = world.handlers.spell_table.get(index)?;
        if let Some(stepped) = stepped_clock(world, slot) {
            return stepped;
        }
        self.watched_clock(world.tick, index)
    }

    /// The time left of a watched slot from its timer alone.
    fn watched_clock(&self, now: u64, index: u16) -> Option<sf_ui::hud::EffectClock> {
        let book = self.book.borrow();
        let w = book.watches.get(&index)?;
        // A spell seen stepping to its end before counts from its start, even before this one
        // started over for the first time.
        if let (Some(length), Some(born)) = (book.learned.get(&w.spell), w.born) {
            let left = length
                .checked_sub(now.saturating_sub(born))
                .filter(|l| *l > 0)?;
            return Some(sf_ui::hud::EffectClock {
                left: u32::try_from(left).unwrap_or(u32::MAX),
                total: u32::try_from(*length).unwrap_or(u32::MAX),
            });
        }
        (!w.periodic && w.last > 0).then(|| sf_ui::hud::EffectClock {
            left: u32::from(w.last),
            total: u32::from(w.total.max(w.last)),
        })
    }
}

/// The time left of a slot whose handler steps a known number of times: `Some(None)` before its
/// first step (not started), `None` for any other handler.
fn stepped_clock(
    world: &World,
    slot: &sf_game::spells::SpellSlot,
) -> Option<Option<sf_ui::hud::EffectClock>> {
    use sf_game::spells::{handler_kind, key, ms_to_ticks, Kind};
    let kind = handler_kind(slot.job)?;
    let row = world.handlers.spells.row(slot.spell);
    let count = u64::from(slot.get(key::TICK_COUNT));
    let to_do = u64::from(slot.to_do);
    let (left, total) = match kind {
        // Fire Burst, Poison, Fire Ball's burn: a run at count c goes on while c is below the
        // limit (Poison) or at most the limit (Fire Burst), so the last run is at count `end`.
        Kind::Burn(b) => {
            let row = row?;
            let interval = u64::from(ms_to_ticks(row.param(usize::from(b.interval))));
            let limit = u64::from(row.param(usize::from(b.ticks)));
            let end = if b.past_count { limit + 1 } else { limit };
            if count == 0 {
                return Some(None);
            }
            (to_do + end.saturating_sub(count) * interval, end * interval)
        }
        // Ice Burst: the count is the next hit's damage, one less each run; the run at 1 is the
        // last.
        Kind::IceStrike => {
            let row = row?;
            let interval = u64::from(ms_to_ticks(row.param(1)));
            if count == 0 {
                return Some(None);
            }
            (
                to_do + (count - 1) * interval,
                u64::from(row.param(0)) * interval,
            )
        }
        _ => return None,
    };
    let clamp = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    Some((left > 0).then(|| sf_ui::hud::EffectClock {
        left: clamp(left),
        total: clamp(total.max(left)),
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use sf_game::spells::{SpellRow, SpellSlot};
    use sf_ui::hud::EffectClock;

    const JOB: u16 = 99;

    fn look(c: &EffectClocks, now: u64, slots: &[(u16, u16, u16)]) {
        let map = slots
            .iter()
            .map(|&(i, spell, to_do)| (i, (spell, JOB, to_do)))
            .collect();
        c.observe_slots(now, &map);
    }

    fn clock(left: u32, total: u32) -> Option<EffectClock> {
        Some(EffectClock { left, total })
    }

    #[test]
    fn a_timer_that_runs_down_is_the_time_left() {
        let c = EffectClocks::default();
        look(&c, 0, &[]);
        look(&c, 1, &[(1, 24, 0)]);
        assert_eq!(c.watched_clock(1, 1), None, "not started");
        look(&c, 2, &[(1, 24, 60)]);
        assert_eq!(c.watched_clock(2, 1), clock(60, 60));
        look(&c, 5, &[(1, 24, 57)]);
        assert_eq!(c.watched_clock(5, 1), clock(57, 60));
        // A recast adds to the running timer: the bar is full again at the longer length.
        look(&c, 6, &[(1, 24, 116)]);
        assert_eq!(c.watched_clock(6, 1), clock(116, 116));
        look(&c, 7, &[]);
        assert_eq!(c.watched_clock(7, 1), None);
    }

    #[test]
    fn a_timer_that_starts_over_has_no_bar_until_one_run_was_watched() {
        let c = EffectClocks::default();
        look(&c, 0, &[]);
        // Spell 58 steps every 20 ticks, twice, then ends (41 ticks in all).
        let run = |c: &EffectClocks, from: u64, slot: u16| {
            for t in 0..41u64 {
                let to_do = 20 - u16::try_from(t % 20).unwrap();
                look(c, from + t, &[(slot, 58, to_do)]);
            }
        };
        run(&c, 1, 3);
        assert_eq!(
            c.watched_clock(41, 3),
            None,
            "periodic, length not known yet"
        );
        look(&c, 42, &[]);
        // The next one of the same spell counts down from its start.
        run(&c, 43, 4);
        assert_eq!(c.watched_clock(43, 4), clock(41, 41));
        assert_eq!(c.watched_clock(63, 4), clock(21, 41));
        // A different spell learns nothing from it.
        look(&c, 84, &[(5, 59, 20)]);
        look(&c, 85, &[(5, 59, 19)]);
        assert_eq!(c.watched_clock(85, 5), clock(19, 20));
    }

    #[test]
    fn a_slot_there_at_the_first_look_or_after_a_load_is_not_learned_from() {
        let c = EffectClocks::default();
        look(&c, 100, &[(1, 58, 1)]);
        look(&c, 101, &[(1, 58, 20)]);
        look(&c, 102, &[]);
        assert!(c.book.borrow().learned.is_empty());
        // A load goes back in time: everything starts over.
        look(&c, 5, &[(2, 24, 30)]);
        assert_eq!(c.book.borrow().watches.len(), 1);
        assert_eq!(c.watched_clock(5, 2), clock(30, 30));
    }

    fn world_with(row: SpellRow) -> World {
        let mut world = World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        world.handlers.spells.insert_row(row);
        world
    }

    #[test]
    fn fire_burst_counts_its_burns_left() {
        use sf_game::spells::{handler_kind, job, key, Kind};
        // Fire Burst 1 of the install: 4 first, 1 a burn, 5 burns counted, every 2000 ms.
        let mut params = [0; 10];
        params[..4].copy_from_slice(&[4, 1, 5, 2000]);
        let world = world_with(SpellRow {
            id: 1,
            line: 1,
            params,
            ..SpellRow::default()
        });
        let Some(Kind::Burn(b)) = handler_kind(job::FIRE_BURST) else {
            panic!("Fire Burst is a burn");
        };
        assert!(b.past_count);
        let slot = |count: u32, to_do: u16| SpellSlot {
            spell: 1,
            line: 1,
            job: job::FIRE_BURST,
            to_do,
            xdata: [(key::TICK_COUNT, count)].into(),
            ..SpellSlot::default()
        };
        // Not hit yet: no bar.
        assert_eq!(stepped_clock(&world, &slot(0, 0)), Some(None));
        // Just hit: burns at counts 1..=6, 20 ticks apart.
        assert_eq!(stepped_clock(&world, &slot(1, 20)), Some(clock(120, 120)));
        assert_eq!(stepped_clock(&world, &slot(3, 7)), Some(clock(67, 120)));
        assert_eq!(stepped_clock(&world, &slot(6, 4)), Some(clock(4, 120)));
    }

    #[test]
    fn ice_burst_counts_down_its_hits() {
        use sf_game::spells::{job, key};
        // Ice Burst 9 of the install: 5 damage, one less every 2000 ms.
        let mut params = [0; 10];
        params[..3].copy_from_slice(&[5, 2000, 2000]);
        let world = world_with(SpellRow {
            id: 9,
            line: 14,
            params,
            ..SpellRow::default()
        });
        let slot = |count: u32, to_do: u16| SpellSlot {
            spell: 9,
            line: 14,
            job: job::ICE_STRIKE,
            to_do,
            xdata: [(key::TICK_COUNT, count)].into(),
            ..SpellSlot::default()
        };
        assert_eq!(stepped_clock(&world, &slot(0, 0)), Some(None));
        assert_eq!(stepped_clock(&world, &slot(5, 20)), Some(clock(100, 100)));
        assert_eq!(stepped_clock(&world, &slot(1, 9)), Some(clock(9, 100)));
    }

    #[test]
    fn other_handlers_are_timed_by_their_timer() {
        let world = world_with(SpellRow {
            id: 24,
            line: 6,
            ..SpellRow::default()
        });
        let slot = SpellSlot {
            spell: 24,
            line: 6,
            job: sf_game::spells::spell_job(6),
            to_do: 30,
            ..SpellSlot::default()
        };
        assert_eq!(stepped_clock(&world, &slot), None);
    }
}
