// SPDX-License-Identifier: GPL-3.0-or-later
//! The six control-group indicators of the top bar (INPUT-01-13, UI-01-52): the tabs that store
//! a group, the buttons that recall it, and the leaders' busts on them.

use super::*;

/// What a control-group button draws, for the scenario probe (`ui.group_faces`, TST-04).
#[derive(Clone, Copy, Debug)]
pub enum ButtonFace {
    /// A 2-D `UiTypes` picture of the group's unit (0x009E6A40).
    Picture(sf_ui::rtspanel::UnitPicture),
    /// A hero's quick-select face (the bust; 0x009E6A40's hero place).
    Face,
    /// A model's head crop (ours: the group's unit is not in the `UiTypes` table).
    HeadCrop,
    /// Nothing: an empty slot.
    Empty,
}

/// The 2-D quick-select face of the avatar or a hero (the hero buttons, a group button, a hero's
/// selection cell): the engine renders it into its 4 x 4 portrait atlas with its own camera
/// (0x007DF350, UI-01-117), 0.6 model units round the head.
pub(super) const QUICK_SELECT_VIEW: f32 = sf_ui::bust::ENGINE_PORTRAIT;

impl GameUi {
    /// Show the control groups: each slot's live member count (`None`: empty), whether it is the
    /// current selection, the bust of the hero whose face it shows and otherwise its 2-D picture
    /// (0x009E6A40).
    pub fn set_control_groups(
        &mut self,
        groups: [Option<u16>; sf_ui::hud::CONTROL_GROUPS],
        active: [bool; sf_ui::hud::CONTROL_GROUPS],
        busts: [Option<Bust>; sf_ui::hud::CONTROL_GROUPS],
        pictures: [Option<sf_ui::rtspanel::UnitPicture>; sf_ui::hud::CONTROL_GROUPS],
    ) {
        // Nothing the buttons show changed (the selection's models were dressed anew, the play
        // side asks again every time): the kept HUD picture stays. A hero's face is a bust
        // that cannot be compared, so a slot with one always takes the new state.
        let same = self.control_groups == groups
            && self.control_group_active == active
            && (0..sf_ui::hud::CONTROL_GROUPS)
                .all(|i| pictures.get(i) == Some(&self.hud.group_picture(i)))
            && busts.iter().all(Option::is_none)
            && self.control_group_busts.iter().all(Option::is_none);
        if same {
            return;
        }
        self.control_groups = groups;
        self.control_group_active = active;
        self.control_group_busts = busts;
        self.control_group_pics.clear();
        self.hud.set_control_groups(groups, active);
        self.hud.set_group_pictures(pictures);
        // The six buttons and their define tabs above them repaint (PERF-01-70), not the whole
        // picture: a tab shows whether its group is set (the tabs were left out, and a group
        // made or dropped kept the tab's old look - the HUD self-check's 6995 pixels at 1080p).
        self.invalidate_areas(
            (0..sf_ui::hud::CONTROL_GROUPS).flat_map(|i| {
                [
                    sf_ui::hud::control_group_button(i),
                    sf_ui::hud::control_group_define(i),
                ]
            }),
            4,
        );
    }

    /// The 2-D picture of control group `i`'s button (`None`: a face or an empty slot), for the
    /// scenario probe.
    pub fn group_picture(&self, i: usize) -> Option<sf_ui::rtspanel::UnitPicture> {
        self.hud.group_picture(i)
    }

    /// What control group `i`'s button draws, for the scenario probe (`ui.group_faces`, TST-04):
    /// its 2-D picture, a hero's face (0x009E6A40), a model's head crop (a unit the UiTypes table
    /// lacks, ours) or nothing (an empty slot). `group_picture` alone cannot tell them apart.
    pub fn group_face(&self, i: usize) -> ButtonFace {
        match self.hud.group_picture(i) {
            Some(picture) => ButtonFace::Picture(picture),
            None => match self.control_group_busts.get(i).and_then(Option::as_ref) {
                Some(bust) if bust.is_head_crop() => ButtonFace::HeadCrop,
                Some(_) => ButtonFace::Face,
                None => ButtonFace::Empty,
            },
        }
    }

    /// How many members the group in slot `i` shows (0: empty).
    pub fn group_size(&self, i: usize) -> u16 {
        self.control_groups.get(i).copied().flatten().unwrap_or(0)
    }

    /// Whether slot `i`'s group is the current selection.
    pub fn group_is_active(&self, i: usize) -> bool {
        self.control_group_active.get(i).copied().unwrap_or(false)
    }

    /// Render each group's leader bust at the button's inner size for the current window.
    pub(super) fn ensure_control_group_pics(&mut self, scale: UiScale) {
        let inner = sf_ui::hud::control_group_button(0);
        // The leader's portrait fills the 43 x 43 button; the frame is drawn over it.
        let size = (
            u32::try_from(scale.x(inner.0 + 43) - scale.x(inner.0))
                .unwrap_or(1)
                .max(1),
            u32::try_from(scale.y(inner.1 + 43) - scale.y(inner.1))
                .unwrap_or(1)
                .max(1),
        );
        for i in 0..sf_ui::hud::CONTROL_GROUPS {
            if self.control_group_pics.get(i).is_some_and(|p| p.0 == size) {
                continue;
            }
            let made = match self.control_group_busts.get(i).and_then(Option::as_ref) {
                Some(bust) => {
                    // The hero's quick-select face (0x009E6A40 sets that gfx on the button):
                    // the portrait atlas's camera (0x007DF350, UI-01-117).
                    let view = bust.framing(
                        size.0 as f32 / size.1.max(1) as f32,
                        bust.portrait_view(QUICK_SELECT_VIEW),
                    );
                    Some((size, bust.render(size.0, size.1, view, false).ok()))
                }
                None => Some(((0, 0), None)),
            };
            if let Some(pic) = made {
                if self.control_group_pics.len() <= i {
                    self.control_group_pics
                        .resize_with(i + 1, || ((0, 0), None));
                }
                if let Some(slot) = self.control_group_pics.get_mut(i) {
                    *slot = pic;
                }
            }
        }
    }

    /// The pictures for the HUD scene, by slot.
    pub(super) fn group_busts_for_scene(&self) -> Vec<Option<&Surface>> {
        (0..sf_ui::hud::CONTROL_GROUPS)
            .map(|i| self.control_group_pics.get(i).and_then(|p| p.1.as_ref()))
            .collect()
    }
}

impl GameUi {
    /// The hero quick-select buttons (UI-01-79): what each place shows and the hero figure it is
    /// for. `bust_of` makes a figure's bust when the place's figure changed; `bust_stale` says
    /// when a kept bust no longer matches its figure's model, so the face is built again. The
    /// engine's button face is the figure's own gfx, re-made from the figure's current state on
    /// every update (0x009F28A0 builds the gfx from the record and sets it on the button;
    /// `Eng_Menu_QuickslotHeroGfx` 0x009EA3C0) - ours must follow the model the same way (a hero
    /// that changed its outfit kept the bust it was summoned with, r60's avatar rule).
    pub fn set_hero_buttons(
        &mut self,
        buttons: [Option<(u16, sf_ui::hud::HeroButton)>; sf_ui::hud::HERO_BUTTONS],
        bust_of: &dyn Fn(u16) -> Option<Bust>,
        bust_stale: &dyn Fn(u16, &Bust) -> bool,
    ) {
        let figs: [Option<u16>; sf_ui::hud::HERO_BUTTONS] =
            std::array::from_fn(|i| buttons.get(i).and_then(|b| b.as_ref().map(|b| b.0)));
        let facts: [Option<sf_ui::hud::HeroButton>; sf_ui::hud::HERO_BUTTONS] =
            std::array::from_fn(|i| buttons.get(i).and_then(|b| b.as_ref().map(|b| b.1.clone())));
        for (i, fig) in figs.iter().enumerate() {
            let changed = self.hero_button_figs.get(i) != Some(fig);
            let missing =
                fig.is_some() && self.hero_button_busts.get(i).is_some_and(Option::is_none);
            let stale = match (fig, self.hero_button_busts.get(i).and_then(Option::as_ref)) {
                (Some(s), Some(bust)) => bust_stale(*s, bust),
                _ => false,
            };
            if changed || missing || stale {
                if let Some(slot) = self.hero_button_busts.get_mut(i) {
                    *slot = fig.and_then(bust_of);
                }
                self.hero_button_pics.clear();
                self.invalidate_areas((0..sf_ui::hud::HERO_BUTTONS).map(sf_ui::hud::hero_slot), 4);
            }
        }
        self.hero_button_figs = figs;
        if facts != self.hero_button_facts {
            self.hud.set_hero_buttons(facts.clone());
            self.hero_button_facts = facts;
            self.invalidate_areas((0..sf_ui::hud::HERO_BUTTONS).map(sf_ui::hud::hero_slot), 4);
        }
    }

    /// The hero figure a quick-select button's place shows (`None`: empty), for the scenario
    /// probe.
    pub fn hero_button_fig(&self, place: usize) -> Option<u16> {
        self.hero_button_figs.get(place).copied().flatten()
    }

    /// Whether each hero button's face matches its figure's live model (`true` for an empty
    /// place), for the scenario probe.
    pub fn hero_button_faces_fresh(
        &self,
        live: &sf_render::live::LiveScene,
    ) -> [bool; sf_ui::hud::HERO_BUTTONS] {
        std::array::from_fn(|i| {
            match (
                self.hero_button_figs.get(i).copied().flatten(),
                self.hero_button_busts.get(i).and_then(Option::as_ref),
            ) {
                (Some(s), Some(bust)) => {
                    super::bustanim::model_of(live, s).is_none_or(|m| bust.matches(m))
                }
                (Some(_), None) => false,
                (None, _) => true,
            }
        })
    }

    /// Render each hero button's face at the button's size for the current window.
    pub(super) fn ensure_hero_button_pics(&mut self, scale: UiScale) {
        let area = sf_ui::hud::hero_slot(0);
        let size = sf_ui::hud::portrait_pixels(area, scale);
        for i in 0..sf_ui::hud::HERO_BUTTONS {
            if self.hero_button_pics.get(i).is_some_and(|p| p.0 == size) {
                continue;
            }
            let made = match self.hero_button_busts.get(i).and_then(Option::as_ref) {
                Some(bust) if self.hero_button_figs.get(i).copied().flatten().is_some() => {
                    let view =
                        bust.framing(size.0 as f32 / size.1.max(1) as f32, QUICK_SELECT_VIEW);
                    (size, bust.render(size.0, size.1, view, false).ok())
                }
                _ => (size, None),
            };
            if self.hero_button_pics.len() <= i {
                self.hero_button_pics.resize_with(i + 1, || ((0, 0), None));
            }
            if let Some(slot) = self.hero_button_pics.get_mut(i) {
                *slot = made;
            }
        }
    }

    pub(super) fn hero_busts_for_scene(&self) -> Vec<Option<&Surface>> {
        (0..sf_ui::hud::HERO_BUTTONS)
            .map(|i| self.hero_button_pics.get(i).and_then(|p| p.1.as_ref()))
            .collect()
    }
}
