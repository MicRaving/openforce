// SPDX-License-Identifier: GPL-3.0-or-later
//! The tutorial classes (`SF2-SCRIPT-CMD-TUTORIAL`): the state block's actions and the
//! conditions that read it.
//!
//! The action classes write the block ([`sf2_game::World::tutorial`]); their parameters are the
//! shipped definitions' (`gds\gds\definitions\gdsactionscutscene.lua:209-267`,
//! `gdsactionsfx.lua:183-200, 414-428`). `TutorialTaskTextShow`/`TutorialInfoTextShow` reach the
//! engine as `(Take, Tag, Text, Type, Color)`: GDS's `GetTutorialText`
//! (`gdscutsceneoutcrysystem.lua:222-244`) resolves the text tag through the map's tutorial text
//! table, inserts the body, the take number and the colour, and leaves `Type` 0 for a task and 1
//! for a hint. `Type` and the class dump are `src: 0x00A33620 [decomp]`.
//!
//! The conditions are the engine's `CScriptConditionTutorial*` classes. Each one's evaluate asks
//! the UI's tutorial manager through a small reader: the class's evaluate is the vtable slot the
//! registration at `src: 0x009FF350 [decomp]` builds, and the reader is named on every method
//! below. When the world has the state, the answer comes from it (the avatar's sheet and level,
//! the spell bar, the loot window, the economy's construction sites); everything else is a field
//! the app sets (`World::set_tutorial_*`, `SF2-WORLD-TUTORIAL`).

use sf2_game::TutorialMarker;

use super::{number, text_or, GameWorld};
use crate::arg::Arg;

impl GameWorld {
    // ---------------------------------------------------------------- actions

    /// `TutorialTaskTextShow{TextTag}` / `TutorialInfoTextShow{TextTag}`
    /// (`CScriptActionTutorialSay`, `src: 0x009CD9C0` [decomp] the action registration): queue the
    /// line the GDS text table expanded, `Type` 0 a task and 1 a hint.
    pub(super) fn tutorial_say(&mut self, args: &[Arg]) {
        // The expanded form `(Take, Tag, Text, Type, Color)`.
        let expanded = args.get(1).and_then(Arg::as_str).is_some() && args.len() >= 3;
        let (take, tag, text, info, color) = if expanded {
            (
                word(args.first()),
                text_or(args, 1).to_string(),
                text_or(args, 2).to_string(),
                args.get(3).and_then(Arg::as_int).unwrap_or(0) != 0,
                u32::try_from(args.get(4).and_then(Arg::as_int).unwrap_or(0x00FF_FFFF))
                    .unwrap_or(0x00FF_FFFF),
            )
        } else {
            // The text tag alone: no text table was resolved, so the take is the tag's trailing
            // number and the body stays empty (the shipped maps always expand).
            let tag = text_or(args, 0).to_string();
            (
                trailing_number(&tag),
                tag,
                String::new(),
                args.get(1).and_then(Arg::as_int).unwrap_or(0) != 0,
                0x00FF_FFFF,
            )
        };
        if take == 0 && tag.is_empty() {
            return;
        }
        self.world.tutorial_say(take, &tag, &text, info, color);
    }

    /// `TutorialTaskSetSolved{Take}` (`CScriptActionTutorialSetSolved`): allow the player to
    /// click the task away.
    pub(super) fn tutorial_set_solved(&mut self, args: &[Arg]) {
        let take = word(args.first());
        if take == 0 {
            return;
        }
        self.world.tutorial_set_solved(take);
    }

    /// `TutorialStateSet{TutorialState}` (`CScriptActionSetTutorialState`).
    pub(super) fn set_tutorial_state(&mut self, args: &[Arg]) {
        let state = text_or(args, 0);
        if !state.is_empty() {
            self.world.set_tutorial_state(state);
        }
    }

    /// `TutorialStateClear{TutorialState}` (`CScriptActionResetTutorialState`).
    pub(super) fn reset_tutorial_state(&mut self, args: &[Arg]) {
        let state = text_or(args, 0);
        if !state.is_empty() {
            self.world.clear_tutorial_state(state);
        }
    }

    /// `TutorialUIPointerShow{X, Y, Width, Height, File}` (`CScriptActionTutorialSetUIMarker`):
    /// keep the marker for the UI. A call without a picture is not a marker.
    pub(super) fn set_tutorial_marker(&mut self, args: &[Arg]) {
        let file = text_or(args, 4).to_string();
        if file.is_empty() {
            return;
        }
        self.world.set_tutorial_marker(TutorialMarker {
            left: number(args, 0),
            top: number(args, 1),
            width: number(args, 2),
            height: number(args, 3),
            file,
        });
    }

    /// `TutorialUIPointerHide{}` (`CScriptActionTutorialResetUIMarker`).
    pub(super) fn reset_tutorial_marker(&mut self) {
        self.world.clear_tutorial_marker();
    }

    /// `VisualTimerStart{Seconds}` (`CScriptActionStartVisualTimer`): a countdown shown on screen.
    pub(super) fn start_visual_timer(&mut self, args: &[Arg]) {
        let Some(seconds) = args.first().and_then(Arg::as_f64) else {
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        self.world.start_visual_timer(seconds as f32);
    }

    /// `VisualTimerStop{}` (`CScriptActionStopVisualTimer`).
    pub(super) fn stop_visual_timer(&mut self) {
        self.world.stop_visual_timer();
    }

    /// `SoundStop{File}` (`CScriptActionStopSound`, `src: 0x00A206B0` family): the audio player
    /// stops that sound; the request joins the staging list as a stop.
    pub(super) fn stop_sound(&mut self, args: &[Arg]) {
        let file = text_or(args, 0).to_string();
        if file.is_empty() {
            return;
        }
        self.staging.sounds.push(super::SoundRequest {
            file,
            looped: false,
            position: None,
            falloff: None,
            start: false,
        });
    }

    // ---------------------------------------------------------------- conditions

    /// `TutorialStateIsSet{TutorialState}` (`CScriptConditionTutorialStateSet`, evaluate
    /// `src: 0x00A0A9D0 [decomp]` -> reader `0x00983A90`).
    pub(super) fn tutorial_state_is_set(&self, args: &[Arg]) -> bool {
        let state = text_or(args, 0);
        !state.is_empty() && self.world.tutorial().flag_is_set(state)
    }

    /// `TutorialTaskTextIsOnScreen{Take}` (`CScriptConditionTutorialIsTextOnScreen`, evaluate
    /// `src: 0x00A0A540 [decomp]` -> reader `0x00983CB0`, slot `+0x30`).
    pub(super) fn tutorial_text_on_screen(&self, args: &[Arg]) -> bool {
        let take = word(args.first());
        self.world.tutorial().ui().text_on_screen.contains(&take)
    }

    /// `TutorialTextIsFinished{Take}` (`CScriptConditionTutorialIsTextFinished`, evaluate
    /// `src: 0x00A0A580 [decomp]` -> reader `0x00983CD0`, slot `+0x34`): the line has left the
    /// widget's queue.
    pub(super) fn tutorial_text_finished(&self, args: &[Arg]) -> bool {
        let take = word(args.first());
        self.world.tutorial().ui().text_finished.contains(&take)
    }

    /// `DialogEquipmentIsVisible` (0), `DialogInventoryIsVisible` (1), `DialogSkillTreeIsVisible`
    /// (2) and `DialogSpellBookIsVisible` (3) - one class
    /// (`CScriptConditionTutorialEquipmentDialogVisible`, evaluate `src: 0x00A0A3A0 [decomp]` ->
    /// reader `0x00983B70`, slot `+0x10`), one page argument.
    pub(super) fn tutorial_equipment_page(&self, args: &[Arg]) -> bool {
        let Some(page) = page(args.first()) else {
            return false;
        };
        self.world.tutorial().ui().character_page == Some(page)
    }

    /// `DialogQuestBookIsVisible` (0) and `DialogQuestBookDescriptionIsVisible` (1)
    /// (`CScriptConditionTutorialQuestbookDialogVisible`, evaluate `src: 0x00A0A3E0 [decomp]` ->
    /// reader `0x00983B90`, slot `+0x14`).
    pub(super) fn tutorial_questbook_page(&self, args: &[Arg]) -> bool {
        let Some(page) = page(args.first()) else {
            return false;
        };
        self.world.tutorial().ui().questbook_page == Some(page)
    }

    /// `DialogHeroEquipmentIsSelected{Hero}` (`CScriptConditionTutorialInventoryPageSelected`,
    /// evaluate `src: 0x00A0A790 [decomp]` -> reader `0x009839C0`, slot `+0x40`): which
    /// character slot the equipment dialog shows.
    pub(super) fn tutorial_inventory_page(&self, args: &[Arg]) -> bool {
        let Some(slot) = page(args.first()) else {
            return false;
        };
        self.world.tutorial().ui().character_selected == Some(slot)
    }

    /// `FigureIsSelected{Tag}` (`CScriptConditionTutorialFigureSelected`, evaluate
    /// `src: 0x00A0A320 [decomp]` -> reader `0x00983960`, slot `+0x04`).
    pub(super) fn tutorial_figure_selected(&self, args: &[Arg]) -> bool {
        let tag = text_or(args, 0);
        !tag.is_empty() && self.world.tutorial_figure_selected(tag)
    }

    /// `PlayerUnitIsAmountSelected{Amount}` (`CScriptConditionTutorialUnitAmountSelected`,
    /// evaluate `src: 0x00A0A360 [decomp]` -> reader `0x00983B50`, slot `+0x0C`): at least
    /// `Amount` of the player's RTS units are selected.
    pub(super) fn tutorial_unit_amount_selected(&self, args: &[Arg]) -> bool {
        let amount = args.first().and_then(Arg::as_int).unwrap_or(0);
        at_least(self.world.tutorial_units_selected(), amount)
    }

    /// `PlayerUnitIsInGroup{Group, UnitId, Amount}` (`CScriptConditionTutorialGroupContainsUnits`,
    /// evaluate `src: 0x00A12130 [decomp]` -> reader `0x00983B30`, slot `+0x08`).
    pub(super) fn tutorial_group_units(&self, args: &[Arg]) -> bool {
        let group = u8::try_from(args.first().and_then(Arg::as_int).unwrap_or(-1)).ok();
        let unit = word(args.get(1));
        let amount = args.get(2).and_then(Arg::as_int).unwrap_or(1);
        group.is_some_and(|group| at_least(self.world.tutorial_group_units(group, unit), amount))
    }

    /// `BuildingIsSelected{BuildingId}` (`CScriptConditionTutorialGetBuildingTypeSelected`,
    /// evaluate `src: 0x00A0A880 [decomp]` -> reader `0x00983A30`, slot `+0x4C`).
    pub(super) fn tutorial_building_selected(&self, args: &[Arg]) -> bool {
        let id = args.first().and_then(Arg::as_int).unwrap_or(0);
        u16::try_from(id).is_ok_and(|id| self.world.tutorial_building_selected(id))
    }

    /// `BuildingIsAboutToBeBuilt{BuildingId}` (`CScriptConditionTutorialGetBuildHouseMouseTool
    /// Active`, evaluate `src: 0x00A0A980 [decomp]` -> reader `0x00983A50`, slot `+0x50`): the
    /// place-building tool is armed with that id. The UI field answers first; a construction site
    /// of the local player with that id is the world's stand-in when the app set nothing.
    pub(super) fn tutorial_build_tool_active(&self, args: &[Arg]) -> bool {
        let id = args.first().and_then(Arg::as_int).unwrap_or(0);
        self.world.tutorial_place_building_active(id) || self.building_about_to_be_built(args)
    }

    /// `TutorialCameraIsIn3rdPersonView{}` passes the mode word 4
    /// (`CScriptConditionTutorialIsCameraActive`, evaluate `src: 0x00A0A6E0 [decomp]` -> reader
    /// `0x00983A70`, slot `+0x3C`; the mode table is `src: 0x009FF350 [decomp]`: 0 iso, 1 free,
    /// 2 debug, 3 still, 4 third person, 5 track).
    pub(super) fn tutorial_camera_active(&self, args: &[Arg]) -> bool {
        let mode = args.first().and_then(Arg::as_int).unwrap_or(-1);
        u32::try_from(mode).is_ok_and(|mode| self.world.tutorial_camera_mode() == mode)
    }

    /// `VisualTimerIsActive{}` (`CScriptConditionVisualTimerActive`, evaluate
    /// `src: 0x00A0A300 [decomp]`): the countdown is still shown.
    pub(super) fn visual_timer_active(&self) -> bool {
        self.world.visual_timer_active()
    }
}

/// A `u16`/`u8` argument (`Take`, `CamMode`, page index), 0 when missing or negative.
fn word(arg: Option<&Arg>) -> u32 {
    arg.and_then(Arg::as_int)
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0)
}

/// A page or slot index (a byte in the class's constructor, `[rtti]`); 0 when missing.
fn page(arg: Option<&Arg>) -> Option<u8> {
    arg.and_then(Arg::as_int)
        .and_then(|value| u8::try_from(value).ok())
}

/// `count >= amount`, for a negative amount counting as "at least 0".
fn at_least(count: usize, amount: i32) -> bool {
    i64::try_from(count).map_or(true, |count| count >= i64::from(amount))
}

/// The trailing number of a text tag (`TUT_P301_TUT_Group_T003_Speaker` -> 3): the take number
/// the expanded argument list carries, used only when GDS did not expand the tag.
fn trailing_number(tag: &str) -> u32 {
    let digits: String = tag
        .rsplit_once("_T")
        .map(|(_, tail)| tail.chars().take_while(char::is_ascii_digit).collect())
        .unwrap_or_default();
    if digits.is_empty() {
        tag.chars()
            .rev()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
            .parse()
            .unwrap_or(0)
    } else {
        digits.parse().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn a_text_tag_carries_its_take_number_when_gds_did_not_expand_it() {
        assert_eq!(trailing_number("TUT_P301_TUT_Group_T003_Speaker"), 3);
        assert_eq!(trailing_number("Tutorial17"), 17);
        assert_eq!(trailing_number("no_number"), 0);
        assert_eq!(trailing_number("T003_NoSPrefix"), 0);
    }

    #[test]
    fn the_page_index_is_a_byte_and_a_missing_one_is_none() {
        assert_eq!(page(Some(&Arg::Int(2))), Some(2));
        assert_eq!(page(Some(&Arg::Int(300))), None);
        assert_eq!(page(Some(&Arg::Int(-1))), None);
        assert_eq!(page(None), None);
    }
}
