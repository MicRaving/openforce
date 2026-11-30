// SPDX-License-Identifier: GPL-3.0-or-later
//! The groups of a multi-selection and the clicks on their portraits (UI-01-46).

use super::*;

/// The sort key of a selected figure: the avatar first, then the summoned heroes (each its own
/// group), then the rest by unit type (the owner's order, r64; the engine's own sort helper
/// 0x00A29A40 is unread).
pub(super) fn selection_key(avatar: bool, summoned_hero: bool, slot: u16, unit_id: u16) -> u32 {
    if avatar {
        0
    } else if summoned_hero {
        (1 << 16) | u32::from(slot)
    } else {
        (2 << 16) | u32::from(unit_id)
    }
}

/// One portrait of the multi-selection panel.
pub(super) struct SubGroup {
    pub(super) members: Vec<u16>,
    /// What groups are told apart by: [`selection_key`]: the avatar, a summoned hero, the unit type.
    pub(super) key: u32,
    /// The active part of the selection: orders go to the active groups when any is.
    pub(super) active: bool,
}

/// Split a selection into the groups the panel shows: up to 12 figures each is a group of its
/// own, more are clustered by unit type (the original builds them in 0x00A27F60). Groups are
/// ordered by key, figures keep the order they were picked in. Fewer than two figures have no
/// panel (the single detail view).
pub(super) fn build_groups(figures: &[(u16, u32)]) -> Vec<(u32, Vec<u16>)> {
    if figures.len() < 2 {
        return Vec::new();
    }
    let mut groups: Vec<(u32, Vec<u16>)> = Vec::new();
    for (slot, key) in figures {
        if figures.len() > sf_ui::hud::MULTI_MAX {
            if let Some(g) = groups.iter_mut().find(|g| g.0 == *key) {
                g.1.push(*slot);
                continue;
            }
        }
        groups.push((*key, vec![*slot]));
    }
    groups.sort_by_key(|g| g.0);
    groups.truncate(sf_ui::hud::MULTI_MAX);
    groups
}

/// Whether `f` is the free worker an empty slot takes (0x0096764F -> 0x006FD9C1): the player's,
/// of the building's race (the figure record's byte `+0x1A` against the building's `+0x0B`), a
/// plain worker (the job record's byte `+2` == 2, 0x006798C0 -> 0x006C4DD0), **idle** (job id 1,
/// 0x00679290 -> 0x006C4CB0) and not already part of the selection (0x0096D61A skips the picked
/// entities). A worker's workplace plays no part: it is counted by what it is doing (UI-01-183).
pub(super) fn free_worker_for(
    f: &sf_game::Figure,
    index: u16,
    player: u16,
    race: u8,
    selection: &[u16],
) -> bool {
    !f.is_free()
        && !f.has_flag(
            sf_game::figure::figure_flags::DEAD | sf_game::figure::figure_flags::RESERVED_ONLY,
        )
        && f.owner == player
        && (race == 0 || f.race == race)
        && f.job.task == sf_game::rts::task::WORKER
        && f.job.id == sf_game::job::JobId::NOTHING
        && !selection.contains(&index)
}

impl Game {
    /// Rebuild the groups after the selection changed and give them to the HUD.
    pub(super) fn rebuild_groups(&mut self) {
        let figures: Vec<(u16, u32)> = self
            .selection
            .iter()
            .filter_map(|slot| {
                let f = self.figure(*slot)?;
                let key = selection_key(
                    *slot == self.hero,
                    self.world.hero_record_of(*slot).is_some(),
                    *slot,
                    f.unit_id,
                );
                Some((*slot, key))
            })
            .collect();
        self.groups = build_groups(&figures)
            .into_iter()
            .map(|(key, members)| SubGroup {
                members,
                key,
                active: false,
            })
            .collect();
        let portraits: Vec<crate::ingame::Portrait> = self
            .groups
            .iter()
            .map(|g| {
                let first = g.members.first().copied();
                // The cell's picture is the first figure's (0x00A48170): a 2-D unit picture, or
                // for a hero its face (the bust is built for those only).
                let figure = first.and_then(|s| self.picture_figure(s));
                // A unit the UiTypes table lacks (a campaign creature, a summon, a tower crew)
                // shows a head crop of its own model: the engine's red cross for it is a debug
                // placeholder, the owner's "error portraits" (ours, UI-01-110).
                let missing = figure.is_some_and(sf_ui::rtspanel::unit_picture_missing);
                let picture = figure
                    .filter(|_| !missing)
                    .and_then(sf_ui::rtspanel::unit_picture);
                crate::ingame::Portrait {
                    picture,
                    members: g.members.clone(),
                    unit_id: first.and_then(|s| self.figure(s)).map_or(0, |f| f.unit_id),
                    race: first.and_then(|s| self.figure(s)).map_or(0, |f| f.race),
                    worker: first.is_some_and(|s| self.world.is_worker(s)),
                    hero: first == Some(self.hero),
                    title: first.and_then(|s| crate::ingame::GameUi::hero_title(&self.world, s)),
                    active: false,
                    bust: first
                        .filter(|_| picture.is_none())
                        .and_then(|s| self.bust_of(s))
                        .map(|b| if missing { b.as_head_crop() } else { b }),
                }
            })
            .collect();
        if let Some(ui) = self.ui.as_mut() {
            // The avatar button's held `_selected` face (0x009E4AA0) follows the selection.
            ui.set_avatar_selected(self.selection.contains(&self.hero));
            ui.set_portraits(portraits);
        }
        self.refresh_control_groups();
    }

    /// A click on a worker slot of the selected building (callback 0x00A47830, UI-01-105): a
    /// filled slot takes the building's first worker out; an empty slot looks a free worker up
    /// (0x0096764F) and sends it to the building. The selection stays on the building: the
    /// callback puts the worker into a local list for the command (0x00A27530 builds it empty,
    /// 0x00A278C0 adds the worker, 0x006A0710 / 0x006A06B0 send it), never into the player's
    /// selection. Without a worker the click only sounds.
    ///
    /// The search (0x0096764F -> 0x006FD9C1): every live figure of the map query
    /// (0x007183F0 over the whole map), of the building's race (the figure record's byte `+0x1A`
    /// against the building's `+0x0B`, 0x006795B0 / 0x006C6820), whose current job is the plain
    /// worker's (job record byte `+2` == 2, 0x006798C0 -> 0x006C4DD0), **idle** (job id 1, the
    /// `Nothing` job: 0x00679290 -> 0x006C4CB0, tested only while the caller asks for a free one),
    /// not already in the selection (0x0096D61A copies the picked entities into the skip list),
    /// nearest to the building by the engine's octagonal distance (0x00699EB0, a strict `<` keeps
    /// the earlier on a tie). A worker's workplace is not part of the test: it is counted by what
    /// it is doing (the race button's rule, UI-01-183).
    ///
    /// Ours: the out order is our walk to the worker's own cell (the order that leaves a
    /// workplace, RTS-01-20; the engine sends `0xFF4`, whose handler is unread), the in order our
    /// `Employ` (`0xFB6`). The engine's `+0x1C` word against the selection's `+0x8CC` word (a
    /// unit-type filter) is not modelled: for a building selection it would match nothing, so its
    /// reading stays open (spec UI-01-105).
    pub(super) fn worker_slot_click(&mut self, filled: bool) {
        let player = self.player();
        let Some((building, cell, race)) = self.rts.building.and_then(|b| {
            let r = self.world.rts.records.get(&b)?;
            (r.owner == player && r.is_complete()).then_some((b, r.cell, r.race))
        }) else {
            return;
        };
        let worker = if filled {
            self.world
                .figures()
                .find(|(_, f)| !f.is_free() && f.building == building)
                .map(|(i, _)| i)
        } else {
            self.world
                .figures()
                .filter(|(i, f)| free_worker_for(f, *i, player, race, &self.selection))
                .min_by_key(|(i, f)| (sf_game::buildings::engine_distance(f.cell, cell), *i))
                .map(|(i, _)| i)
        };
        let Some(worker) = worker else {
            self.ui_sound(sf_sound::UiCue::Click);
            return;
        };
        self.queue(if filled {
            // A walk is the order that leaves a workplace (RTS-01-20): to where it stands.
            let to = self.world.figure(worker).map_or(cell, |f| f.cell);
            sf_game::Command::Walk {
                figure: worker,
                to,
                run: false,
            }
        } else {
            sf_game::Command::Employ {
                figure: worker,
                building,
            }
        });
    }

    /// What the selection pictures read of a figure (UI-01-110): its unit id, whether it is
    /// hero-class (the avatar or a rune hero: kind 10 / 9), a worker (kind 2) and its race.
    pub(super) fn picture_figure(&self, slot: u16) -> Option<sf_ui::rtspanel::PictureFigure> {
        let f = self.figure(slot)?;
        Some(sf_ui::rtspanel::PictureFigure {
            unit_id: f.unit_id,
            engine_unit_id: self.world.engine_unit(f.unit_id),
            // The cells test the **kind byte** alone (0x00A48170: 10 or 9 call back to the
            // owner's hero face, UI-01-110), not the hero record: a loaded game's summoned map
            // may not know the figure any more, and the record test then showed a rune hero's
            // cell as the red-X dummy (the playtest's T10, after a load). Not the detail view's
            // camera class (0x00A33A10 adds the race test for kind 9, UI-01-119).
            hero: slot == self.hero
                || matches!(
                    f.job.task,
                    sf_game::figure::KIND_AVATAR | sf_game::figure::KIND_HERO
                ),
            // The picture's worker test is the kind byte alone (0x00A48170 through 0x006C4DD0,
            // 2 = the plain worker): an artisan that took up a trade is any other figure and
            // gets the advanced worker's picture, as the original's cells do.
            worker: f.job.task == sf_game::rts::task::WORKER,
            // The picture is the engine race's: a faction wears its source race's art (FACTION-01).
            race: self.world.engine_race(f.race),
        })
    }

    /// The quick-select place whose face a hero member gives a control group (0x009E6A40): 0
    /// the avatar, 1..=5 the hero buttons' places; `None` for any other figure.
    pub(super) fn hero_place(&self, slot: u16) -> Option<u8> {
        if slot == self.hero {
            return Some(0);
        }
        let ui = self.ui.as_ref()?;
        (0..sf_ui::hud::HERO_BUTTONS)
            .find(|p| ui.hero_button_fig(*p) == Some(slot))
            .and_then(|p| u8::try_from(p + 1).ok())
    }

    /// Which camera a figure's portrait uses (0x00A33A10, 0x007D8790): hero-class gets the fixed
    /// window - an avatar (kind 10), or a rune hero (kind 9) whose race byte is 1, which no hero
    /// creature of the data has (r69; until then every summoned rune hero took the window) - and
    /// its female bit (figure flag 0x800, the record's `+0x16` bit 11) picks 1.0..1.97 over
    /// 1.285..2.135. Every other figure is framed by its model's `camera.des` row.
    pub(super) fn figure_class(&self, slot: u16) -> sf_ui::bust::FigureClass {
        let figure = self.figure(slot);
        let female = figure.is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::FEMALE));
        // The player's own avatar is hero-class whatever its job record holds at the moment.
        let kind = if slot == self.hero {
            sf_game::figure::KIND_AVATAR
        } else {
            figure.map_or(0, |f| f.job.task)
        };
        sf_ui::bust::FigureClass::of_kind(kind, figure.map_or(0, |f| f.race), female)
    }

    /// `[hero-class, female]` of every selected figure (the scenario probe).
    pub fn selection_classes(&self) -> Vec<[bool; 2]> {
        self.selection
            .iter()
            .map(|s| {
                let c = self.figure_class(*s);
                [c.hero, c.female]
            })
            .collect()
    }

    /// The portrait bust of a figure, told which camera it frames by.
    pub(super) fn bust_of(&self, slot: u16) -> Option<sf_ui::Bust> {
        let art = self.figure_art.as_ref().map(|(a, _)| a);
        // The detail views' per-model cameras (data/camera.des, UI-01-111) are in the install's
        // paks. The HUD reads its art from the corpus when one is set, which has no copy - every
        // figure that is not a hero was then framed whole - so the scene's art (the install's
        // paks) gives the table, once, before the first bust looks a row up.
        if let Some(art) = art {
            static FROM_ART: std::sync::Once = std::sync::Once::new();
            FROM_ART.call_once(|| {
                if sf_ui::modelcam::rows() == 0 {
                    if let Some(bytes) = art.read("data/camera.des") {
                        sf_ui::modelcam::install(sf_ui::modelcam::ModelCameras::parse(
                            &String::from_utf8_lossy(&bytes),
                        ));
                    }
                }
            });
        }
        crate::ingame::figure_bust(&self.live, art, slot)
            .map(|b| b.with_class(self.figure_class(slot)))
    }

    /// Cut the detail view's busts again for the selected figures in `changed` (their live model
    /// was replaced: a worker turned specialist, a new outfit), keeping which groups are active.
    pub(super) fn refresh_selection_busts(&mut self, changed: &[u16]) {
        if !self.selection.iter().any(|s| changed.contains(s)) {
            return;
        }
        // A group's cell is drawn from its first member (its picture, its name) and a hero's from
        // its face: another member dressed anew changes nothing the panel shows, so nothing is
        // rebuilt and no HUD picture is repainted for it (a worker taking up a tool under a
        // 60-figure selection was a 13-20 ms full repaint each time).
        if !self.groups.is_empty()
            && !self.groups.iter().any(|g| {
                g.members.first().is_some_and(|f| changed.contains(f))
                    || (g.members.contains(&self.hero) && changed.contains(&self.hero))
            })
        {
            return;
        }
        let active: Vec<bool> = self.groups.iter().map(|g| g.active).collect();
        self.rebuild_groups();
        for (group, was) in self.groups.iter_mut().zip(&active) {
            group.active = *was;
        }
        let first = self.selection.first().copied();
        let bust = first.and_then(|slot| self.bust_of(slot));
        if let Some(ui) = self.ui.as_mut() {
            ui.set_portrait_active(&active);
            ui.set_selected_bust(first, bust);
        }
    }

    /// The figures orders go to: the members of the active groups, or the whole selection when
    /// none is active (0x00A27CF0).
    pub(super) fn ordered_figures(&self) -> Vec<u16> {
        if self.groups.iter().any(|g| g.active) {
            self.groups
                .iter()
                .filter(|g| g.active)
                .flat_map(|g| g.members.iter().copied())
                .collect()
        } else {
            self.selection.clone()
        }
    }

    /// A click on portrait `i` (0x00A47CE0): a plain left click makes that group the only active
    /// one (or clears the activity when it already was); shift toggles it; control takes every
    /// group of its type; control with shift toggles the type; a right click centres the view.
    pub(super) fn portrait_click(&mut self, i: usize, right: bool) {
        let Some(key) = self.groups.get(i).map(|g| g.key) else {
            return;
        };
        if right {
            let cell = self
                .groups
                .get(i)
                .and_then(|g| g.members.first())
                .and_then(|s| self.figure(*s))
                .map(|f| f.cell);
            if let Some(cell) = cell {
                self.camera.target = [
                    f32::from(cell.x) * sf_render::std_camera::CELL_SIZE,
                    f32::from(cell.y) * sf_render::std_camera::CELL_SIZE,
                ];
            }
            return;
        }
        let shift = self.held.is(LiveKey::Shift);
        let ctrl = self.held.is(LiveKey::Ctrl);
        let was = self.groups.get(i).is_some_and(|g| g.active);
        // Ctrl: whether every group of the type is active already (then they all go inactive).
        let all_of_type = self
            .groups
            .iter()
            .filter(|g| g.key == key)
            .all(|g| g.active);
        for (n, g) in self.groups.iter_mut().enumerate() {
            g.active = match (shift, ctrl) {
                (false, false) => n == i && !was,
                (true, false) => {
                    if n == i {
                        !was
                    } else {
                        g.active
                    }
                }
                (false, true) => g.key == key && !all_of_type,
                (true, true) => {
                    if g.key == key {
                        !all_of_type
                    } else {
                        g.active
                    }
                }
            };
        }
        let flags: Vec<bool> = self.groups.iter().map(|g| g.active).collect();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_portrait_active(&flags);
        }
    }

    /// The active groups' sizes (the scenario harness reads them).
    pub fn active_group_figures(&self) -> usize {
        self.groups
            .iter()
            .filter(|g| g.active)
            .map(|g| g.members.len())
            .sum()
    }

    /// How many groups the selection has (0 for fewer than two figures).
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }
}

#[cfg(test)]
mod tests {
    use super::build_groups;

    #[test]
    fn a_small_selection_has_a_portrait_per_figure() {
        let groups = build_groups(&[(5, 30), (6, 30), (7, 12)]);
        assert_eq!(groups, vec![(12, vec![7]), (30, vec![5]), (30, vec![6])]);
    }

    #[test]
    fn a_big_selection_is_clustered_by_type() {
        let figures: Vec<(u16, u32)> = (0..20).map(|i| (i, u32::from(i % 3))).collect();
        let groups = build_groups(&figures);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups.iter().map(|g| g.1.len()).sum::<usize>(), 20);
    }

    #[test]
    fn the_avatar_comes_first_then_the_heroes_then_the_rest() {
        use super::selection_key;
        // A creature of a low unit type, a summoned hero, the avatar - picked in that order.
        let figures = [
            (9, selection_key(false, false, 9, 3)),
            (7, selection_key(false, true, 7, 50)),
            (2, selection_key(true, true, 2, 60)),
            (8, selection_key(false, false, 8, 1)),
        ];
        let order: Vec<u16> = build_groups(&figures)
            .into_iter()
            .flat_map(|g| g.1)
            .collect();
        assert_eq!(order, vec![2, 7, 8, 9]);
    }

    #[test]
    fn one_figure_has_no_panel() {
        assert!(build_groups(&[(1, 2)]).is_empty());
        assert!(build_groups(&[]).is_empty());
    }
}
