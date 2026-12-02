// SPDX-License-Identifier: GPL-3.0-or-later
//! The six control groups of the keyboard: `Ctrl + n` stores the selection, `n` recalls it, a
//! second `n` centres the view on it (INPUT-01-13, key-up handler 0x009A01B0 -> 0x009A0A10).

use super::*;

/// How many groups the engine keeps: the key-up switch maps the key codes 1..=6 to slots 0..=5
/// (the engine's own key numbering is the DirectInput scancode minus one, so the codes are the
/// keys `1` to `6` of the top row, INPUT-01-14).
pub const SLOTS: usize = 6;

/// A stored group holds at most this many figures (the engine's list stops at 100,
/// 0x00A27DF0 / 0x00A28E80).
pub const MAX_MEMBERS: usize = 100;

/// What a group key did, for the log and the scenario probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKeyEffect {
    /// Ctrl + n: the selection is now stored in the slot.
    Stored,
    /// Ctrl + n with nothing storable selected (nothing, or a figure that is not the player's).
    Refused,
    /// n: the slot's figures are now the selection (an empty slot clears it).
    Selected,
    /// n again while the slot already is the selection: the view went to the group.
    Centred,
    /// A key with a modifier other than Ctrl: the engine ignores it.
    Ignored,
    /// Shift + n: the group's figures joined the selection (INPUT-02-KEYS).
    Toggled,
    /// Shift + n while the whole group already was selected: it left the selection.
    Untoggled,
}

/// The slot a digit key stands for (1..=6 are slots 0..=5).
pub fn slot_of_digit(digit: u8) -> Option<usize> {
    let n = usize::from(digit).checked_sub(1)?;
    (n < SLOTS).then_some(n)
}

/// Whether two figure lists name the same set (the engine compares the sizes and then that every
/// stored figure is in the selection, 0x00A27760).
pub fn same_set(stored: &[u16], selection: &[u16]) -> bool {
    stored.len() == selection.len() && stored.iter().all(|s| selection.contains(s))
}

/// The cell the view goes to for a group: the member nearest to the members' mean cell (the sums
/// and the division are 16-bit integers, 0x00968142).
pub fn centre_cell(cells: &[Cell]) -> Option<Cell> {
    let n = u32::try_from(cells.len()).ok().filter(|n| *n > 0)?;
    let (sx, sy) = cells.iter().fold((0u32, 0u32), |a, c| {
        (a.0 + u32::from(c.x), a.1 + u32::from(c.y))
    });
    let mean = Cell::new(u16::try_from(sx / n).ok()?, u16::try_from(sy / n).ok()?);
    cells
        .iter()
        .copied()
        .min_by_key(|c| sf_game::buildings::engine_distance(*c, mean))
}

impl Game {
    /// Show the six control groups in the HUD (INPUT-01-13): each slot's live members, whether
    /// it is the current selection, and its leader's bust for the button.
    pub(super) fn refresh_control_groups(&mut self) {
        let live = |game: &Game, slot: u16| {
            game.world
                .figure(slot)
                .is_some_and(|f| !f.is_free() && !f.has_flag(sf_game::figure::figure_flags::DEAD))
        };
        let counts = std::array::from_fn(|i| {
            let stored = self.ctrl_groups.get(i)?;
            let n = stored.iter().filter(|s| live(self, **s)).count();
            (n > 0).then(|| u16::try_from(n).unwrap_or(u16::MAX))
        });
        let active = std::array::from_fn(|i| {
            self.ctrl_groups.get(i).is_some_and(|stored| {
                let live = self.live_members(stored);
                !live.is_empty() && same_set(&live, &self.selection)
            })
        });
        // Each button's face (0x009E6A40, UI-01-110): the avatar's or a hero's quick-select face
        // when one is a member, else the 2-D picture of the members' most common unit.
        let faces: [Option<(sf_ui::rtspanel::GroupFace, Option<u16>)>; SLOTS] =
            std::array::from_fn(|i| {
                let members: Vec<(u16, sf_ui::rtspanel::PictureFigure, Option<u8>)> = self
                    .ctrl_groups
                    .get(i)?
                    .iter()
                    .copied()
                    .filter(|s| live(self, *s))
                    .filter_map(|s| Some((s, self.picture_figure(s)?, self.hero_place(s))))
                    .collect();
                let pairs: Vec<_> = members.iter().map(|m| (m.1, m.2)).collect();
                let face = sf_ui::rtspanel::group_face(&pairs)?;
                let leader = match face {
                    sf_ui::rtspanel::GroupFace::Hero(place) => {
                        members.iter().find(|m| m.2 == Some(place)).map(|m| m.0)
                    }
                    // A group whose unit the UiTypes table lacks (it would show the red-cross
                    // dummy) shows a head crop of the first such member (ours, UI-01-110).
                    sf_ui::rtspanel::GroupFace::Picture(sf_ui::rtspanel::UnitPicture::Dummy) => {
                        members
                            .iter()
                            .find(|m| sf_ui::rtspanel::unit_picture_missing(m.1))
                            .map(|m| m.0)
                    }
                    sf_ui::rtspanel::GroupFace::Picture(_) => None,
                };
                Some((face, leader))
            });
        let busts = std::array::from_fn(|i| {
            let (face, leader) = faces.get(i).copied().flatten()?;
            let bust = self.bust_of(leader?)?;
            Some(match face {
                sf_ui::rtspanel::GroupFace::Hero(_) => bust,
                sf_ui::rtspanel::GroupFace::Picture(_) => bust.as_head_crop(),
            })
        });
        let pictures = std::array::from_fn(|i| match faces.get(i).copied().flatten() {
            Some((sf_ui::rtspanel::GroupFace::Picture(p), None)) => Some(p),
            _ => None,
        });
        if let Some(ui) = self.ui.as_mut() {
            ui.set_control_groups(counts, active, busts, pictures);
        }
    }

    /// A digit key was released (the engine acts on the key-up, with the modifiers held then).
    pub(super) fn control_group_key(&mut self, digit: u8) -> Option<GroupKeyEffect> {
        // The engine's matcher lets no other modifier through (0x00909cd0): Alt + digit is the
        // spell-slot key (HotbarKeys), never a group recall.
        if self.held.is(LiveKey::Alt) {
            return None;
        }
        let slot = slot_of_digit(digit)?;
        let ctrl = self.held.is(LiveKey::Ctrl);
        let shift = self.held.is(LiveKey::Shift);
        let effect = if ctrl {
            self.store_group(slot)
        } else if shift {
            GroupKeyEffect::Ignored
        } else {
            self.recall_group(slot)
        };
        eprintln!("spellforce: control group {}: {effect:?}", slot + 1);
        self.last_group_key = Some((slot, effect));
        self.refresh_control_groups();
        Some(effect)
    }

    /// The player's live figures of the current selection, the only thing a group can hold.
    fn storable_selection(&self) -> Option<Vec<u16>> {
        let owner = self.figure(self.hero).map(|f| f.owner)?;
        if self.selection.is_empty() {
            return None;
        }
        let mut out: Vec<u16> = Vec::new();
        for slot in &self.selection {
            let f = self.figure(*slot).filter(|f| !f.is_free())?;
            if f.owner != owner {
                return None;
            }
            if !out.contains(slot) {
                out.push(*slot);
            }
        }
        out.truncate(MAX_MEMBERS);
        Some(out)
    }

    fn store_group(&mut self, slot: usize) -> GroupKeyEffect {
        match self.storable_selection() {
            Some(list) => {
                if let Some(g) = self.ctrl_groups.get_mut(slot) {
                    *g = list;
                }
                GroupKeyEffect::Stored
            }
            None => GroupKeyEffect::Refused,
        }
    }

    /// The members of a stored list that are alive now: the engine's selection holds only live
    /// figures, so the group's recall selects these and "is the group already the selection"
    /// compares against them (a stored id whose figure died would otherwise make the second
    /// press select again for ever and never centre; the owner's O5-17).
    fn live_members(&self, stored: &[u16]) -> Vec<u16> {
        stored
            .iter()
            .copied()
            .filter(|s| {
                self.figure(*s).is_some_and(|f| {
                    !f.is_free() && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                })
            })
            .collect()
    }

    fn recall_group(&mut self, slot: usize) -> GroupKeyEffect {
        let stored = self.ctrl_groups.get(slot).cloned().unwrap_or_default();
        let live = self.live_members(&stored);
        if !live.is_empty() && same_set(&live, &self.selection) {
            let cells: Vec<Cell> = live
                .iter()
                .filter_map(|s| self.figure(*s))
                .map(|f| f.cell)
                .collect();
            if let Some(cell) = centre_cell(&cells) {
                self.camera.target = [
                    f32::from(cell.x) * sf_render::std_camera::CELL_SIZE,
                    f32::from(cell.y) * sf_render::std_camera::CELL_SIZE,
                ];
            }
            return GroupKeyEffect::Centred;
        }
        // The figures that died since leave the group's selection (the engine's selection only
        // holds live figures).
        self.select_many(live);
        // The group button's callback (0x009EB530): the recalled selection's representative
        // answers (101).
        self.voice_selected();
        GroupKeyEffect::Selected
    }

    /// A click on a control-group tab or button (INPUT-01-13 by mouse): the tab stores the
    /// selection in the slot (or clears a slot that already is that group), the button recalls
    /// it exactly as its digit key does (select, then centre when it already is the selection).
    pub fn control_group_click(&mut self, slot: usize, define: bool) {
        if slot >= SLOTS {
            return;
        }
        if define {
            let stored = self.ctrl_groups.get(slot).cloned().unwrap_or_default();
            let effect = if !stored.is_empty() && same_set(&stored, &self.selection) {
                if let Some(g) = self.ctrl_groups.get_mut(slot) {
                    g.clear();
                }
                GroupKeyEffect::Stored
            } else {
                self.store_group(slot)
            };
            eprintln!("spellforce: control group {} tab: {effect:?}", slot + 1);
            self.last_group_key = Some((slot, effect));
        } else {
            let effect = self.recall_group(slot);
            eprintln!("spellforce: control group {} button: {effect:?}", slot + 1);
            self.last_group_key = Some((slot, effect));
        }
        self.refresh_control_groups();
    }

    /// The figures stored in control group `slot` (0..=5), for the scenarios and the HUD.
    pub fn control_group(&self, slot: usize) -> &[u16] {
        self.ctrl_groups.get(slot).map_or(&[], Vec::as_slice)
    }

    /// Put the control groups a save carried back (O4-1, SAVE-01-T50): one list of figure ids
    /// per slot, each cut to the engine's 100 members; surplus lists are ignored. The HUD
    /// shows only the members that are alive ([`Self::refresh_control_groups`]).
    pub fn restore_control_groups(&mut self, lists: Vec<Vec<u16>>) {
        for (slot, mut list) in lists.into_iter().take(SLOTS).enumerate() {
            list.truncate(MAX_MEMBERS);
            if let Some(g) = self.ctrl_groups.get_mut(slot) {
                *g = list;
            }
        }
        self.refresh_control_groups();
    }

    /// The last group key and what it did.
    pub fn last_group_key(&self) -> Option<(usize, GroupKeyEffect)> {
        self.last_group_key
    }

    /// Whether the view is the RPG close-up (third person), for the scenario probes.
    pub fn camera_third_person(&self) -> bool {
        self.camera.third_person
    }

    /// The standard camera's zoom step (0 is the closest), for the scenario probes.
    pub fn camera_step(&self) -> usize {
        self.camera.step
    }

    /// The camera's yaw in radians (CAM-01-02), for the scenario probes: auto-north turns it
    /// towards zero while nobody drags the view.
    pub fn camera_yaw(&self) -> f32 {
        self.camera.yaw
    }

    /// Whether the input layer reports the view as being dragged (CAM-01-04's rotating flag),
    /// for the scenario probes.
    pub fn camera_rotating(&self) -> bool {
        self.camera.rotating
    }

    /// The map cell the view is centred on (rounded), for the scenario probes.
    pub fn camera_cell(&self) -> (i32, i32) {
        let s = sf_render::std_camera::CELL_SIZE;
        (
            (self.camera.target[0] / s).round() as i32,
            (self.camera.target[1] / s).round() as i32,
        )
    }
}

impl Game {
    /// The hero quick-select buttons (UI-01-79): one per summoned hero of the local player.
    pub(super) fn sync_hero_buttons(&mut self) {
        let owner = self.figure(self.hero).map_or(1, |f| f.owner);
        let mut buttons: [Option<(u16, sf_ui::hud::HeroButton)>; sf_ui::hud::HERO_BUTTONS] =
            Default::default();
        for (place, cell) in buttons.iter_mut().enumerate() {
            let Ok(slot) = u8::try_from(place) else {
                continue;
            };
            let Some(figure) = self.world.summoned_hero(owner, slot) else {
                continue;
            };
            let Some(f) = self.figure(figure).filter(|f| !f.is_free()) else {
                continue;
            };
            // The detail view's naming rule: the hero record's name, else the figure's own (a
            // rune hero without a record read as "(Level 4)" with no name).
            let name = crate::ingame::GameUi::hero_title(&self.world, figure)
                .or_else(|| {
                    self.ui.as_ref().map(|ui| {
                        ui.figure_name(
                            f.unit_id,
                            f.race,
                            self.world.is_worker(figure),
                            figure,
                            self.world.worker_role(figure),
                        )
                    })
                })
                .unwrap_or_default();
            *cell = Some((
                figure,
                sf_ui::hud::HeroButton {
                    name,
                    level: f.level,
                    life: (f.stats.life.current(), i32::from(f.stats.life.max())),
                    mana: (f.stats.mana.current(), i32::from(f.stats.mana.max())),
                    selected: self.selection.contains(&figure),
                    dead: f.has_flag(sf_game::figure::figure_flags::DEAD),
                },
            ));
        }
        let live = &self.live;
        let art = self.figure_art.as_ref().map(|(a, _)| a);
        if let Some(ui) = self.ui.as_mut() {
            // A bust built from a model the figure no longer wears is stale: rebuild it (the
            // engine's face is the figure's own gfx, 0x009F28A0 / 0x009EA3C0).
            ui.set_hero_buttons(
                buttons,
                &|s| crate::ingame::figure_bust(live, art, s),
                &|s, bust| {
                    crate::ingame::bustanim::model_of(live, s).is_some_and(|m| !bust.matches(m))
                },
            );
        }
    }

    /// A click on the hero quick-select button of place `place`: select that hero; when it is
    /// already the selection, centre the view on it (UI-01-79).
    pub fn hero_slot_click(&mut self, place: usize) {
        let owner = self.figure(self.hero).map_or(1, |f| f.owner);
        let Some(figure) = u8::try_from(place)
            .ok()
            .and_then(|s| self.world.summoned_hero(owner, s))
        else {
            return;
        };
        if self.selection == [figure] {
            if let Some(f) = self.figure(figure) {
                self.camera.target = [
                    f32::from(f.cell.x) * sf_render::std_camera::CELL_SIZE,
                    f32::from(f.cell.y) * sf_render::std_camera::CELL_SIZE,
                ];
            }
        } else {
            self.select(Some(figure));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_one_to_six_are_the_slots() {
        assert_eq!(slot_of_digit(0), None);
        assert_eq!(slot_of_digit(1), Some(0));
        assert_eq!(slot_of_digit(6), Some(5));
        assert_eq!(slot_of_digit(7), None);
    }

    #[test]
    fn a_group_equals_the_selection_as_a_set() {
        assert!(same_set(&[3, 1, 2], &[1, 2, 3]));
        assert!(!same_set(&[1, 2], &[1, 2, 3]));
        assert!(!same_set(&[1, 2, 4], &[1, 2, 3]));
        assert!(same_set(&[], &[]));
    }

    #[test]
    fn the_view_goes_to_the_member_nearest_the_mean() {
        let cells = [Cell::new(10, 10), Cell::new(12, 10), Cell::new(40, 10)];
        // Mean (20, 10): the member at 12 is nearest (8) against 10 (10) and 40 (20).
        assert_eq!(centre_cell(&cells), Some(Cell::new(12, 10)));
        assert_eq!(centre_cell(&[]), None);
        assert_eq!(centre_cell(&[Cell::new(5, 6)]), Some(Cell::new(5, 6)));
    }
}
