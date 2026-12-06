// SPDX-License-Identifier: GPL-3.0-or-later
//! The tutorial's state block (`SF2-WORLD-TUTORIAL`): what the tutorial scripts write and what
//! their `CScriptConditionTutorial*` classes ask.
//!
//! The engine splits this block in two halves. The **script half** is the tutorial's own state -
//! the state flags (`TutorialStateSet`/`TutorialStateClear`, `src: 0x009CD9C0` [rtti] the action
//! registration), the text queue (`TutorialTaskTextShow`/`TutorialInfoTextShow` ->
//! `CScriptActionTutorialSay`), the solved takes (`TutorialTaskSetSolved`), the UI marker
//! (`TutorialUIPointerShow`/`-Hide`) and the on-screen visual timer. The **UI half** is what the
//! map asks the player's screen: which page is open, what is selected, which mouse tool is armed
//! and in which camera mode the player looks. Every condition reaches it through one manager
//! pointer and one virtual slot (`0x00983960`..`0x00983CD0` [decomp], the readers named on each
//! method below); OpenForce keeps the same block as fields the app sets (`World::set_tutorial_*`)
//! and the conditions read.
//!
//! Values come from the shipped definitions: `gdsactionscutscene.lua` (the say/state/solve
//! actions), `gdsactionsfx.lua` (`TutorialUIPointerShow`, `VisualTimerStart`), `gdsconditionsstate.lua`
//! (the condition parameters) and `gdsparamsenums.lua` (the state constants, e.g.
//! `kTutState_AvatarPortraitRMB`). The tutorial text's take number, tag and body are expanded by
//! GDS's `GetTutorialText` (`gdscutsceneoutcrysystem.lua:222`), so the action receives
//! `(Take, Tag, Text, Type, Color)` - `Type` 0 a task, 1 a hint. `src: [data]` those files.

use std::collections::{BTreeMap, BTreeSet};

use crate::codec::codec_struct;
use crate::world::{EntityClass, EntityId, World};

/// One tutorial text a script showed (`CScriptActionTutorialSay`). Its fields are the action's
/// own (`src: 0x00A33620 [decomp]`, the class's dump: `Id`, `Tag`, `Text`, `Type`, `Color`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TutorialText {
    /// The take number the text belongs to (`TutorialTaskTextIsOnScreen{Take}`, solved takes).
    pub take: u32,
    /// The text tag the line was authored under (`TUT_..._T003_...`).
    pub tag: String,
    /// The line itself, as the text table resolved it.
    pub text: String,
    /// `Type` 1: a hint (`TutorialInfoTextShow`); 0: a task (`TutorialTaskTextShow`).
    pub info: bool,
    /// `Color`, `0x00FFFFFF` for every shipped call (`GetTutorialText`).
    pub color: u32,
}

/// The UI marker a script put on a control (`TutorialUIPointerShow`).
#[derive(Debug, Clone, PartialEq)]
pub struct TutorialMarker {
    /// `X`, in screen pixels.
    pub left: f32,
    /// `Y`, in screen pixels.
    pub top: f32,
    /// `Width`, in screen pixels.
    pub width: f32,
    /// `Height`, in screen pixels.
    pub height: f32,
    /// The marker's picture (`base/gfx/ui/tutorial/<File>.tga`, the parameter's `sModifyPath`).
    pub file: String,
}

/// The countdown the tutorial shows (`VisualTimerStart{Seconds}`): it runs backwards on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualTimer {
    /// The world tick at which it reaches zero.
    pub ends_at: u64,
}

/// The UI half of the block (`SF2-UI-SCRIPT`): what the app's screen tells the tutorial
/// conditions. The engine asks a manager object the UI implements; every reader below is a
/// virtual slot of that manager.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TutorialUi {
    /// The open character-window page: 0 equipment, 1 inventory, 2 skill tree, 3 spell book
    /// (`DialogEquipmentIsVisible` .. `DialogSpellBookIsVisible` pass 0..3,
    /// `gdsconditionsstate.lua:189-234`). `None` when the window is closed.
    pub character_page: Option<u8>,
    /// The open quest-book page: 0 the list, 1 the description (`gdsconditionsstate.lua:235-252`).
    pub questbook_page: Option<u8>,
    /// The character slot the equipment dialog shows: 0 the avatar, 1.. a party position
    /// (`DialogHeroEquipmentIsSelected{Hero}`, `ktHeroParam`).
    pub character_selected: Option<u8>,
    /// The player's selection, in click order.
    pub selection: Vec<EntityId>,
    /// The building id the place-building mouse tool is armed with (`BuildingIsAboutToBeBuilt`).
    pub place_building: Option<u16>,
    /// The camera mode word: 0 iso, 1 free, 2 debug, 3 still, 4 third person, 5 track
    /// (`src: 0x009FF350 [decomp]`, the camera-mode table of the condition registration).
    pub camera_mode: u32,
    /// The control groups' members, group number -> the entities it holds
    /// (`PlayerUnitIsInGroup{Group}`, `gdsconditionsstate.lua:169-177`).
    pub groups: BTreeMap<u8, Vec<EntityId>>,
    /// The takes whose text the widget shows now (`TutorialTaskTextIsOnScreen`).
    pub text_on_screen: BTreeSet<u32>,
    /// The takes whose text has left the queue (`TutorialTextIsFinished`).
    pub text_finished: BTreeSet<u32>,
}

/// The tutorial's state block (`SF2-WORLD-TUTORIAL`).
///
/// It is part of [`World`], saved with it (`SF2-SAVE-WORLD`) and hashed into
/// [`World::state_hash`], so two runs that answered a different tutorial state differ.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TutorialState {
    /// Every text a script showed, in call order (the queue the widget reads).
    texts: Vec<TutorialText>,
    /// The takes a script marked solved (`TutorialTaskSetSolved`).
    solved: BTreeSet<u32>,
    /// The state flags, by their exact constant (`kTutState_...`, `gdsparamsenums.lua:19-22`).
    flags: BTreeSet<String>,
    /// The UI marker, when one is shown.
    marker: Option<TutorialMarker>,
    /// The visual timer, when one runs.
    timer: Option<VisualTimer>,
    /// What the app's UI tells the conditions.
    ui: TutorialUi,
}

impl TutorialState {
    /// An empty block (a map that never starts a tutorial).
    #[must_use]
    pub fn new() -> TutorialState {
        TutorialState::default()
    }

    /// Every shown text, in call order.
    #[must_use]
    pub fn texts(&self) -> &[TutorialText] {
        &self.texts
    }

    /// The last text shown for `take`, when a script said one.
    #[must_use]
    pub fn text(&self, take: u32) -> Option<&TutorialText> {
        self.texts.iter().rev().find(|text| text.take == take)
    }

    /// Add a shown text to the queue (`TutorialTaskTextShow`/`TutorialInfoTextShow`).
    pub fn say(&mut self, text: TutorialText) {
        self.texts.push(text);
    }

    /// Is the take solved? (`TutorialTaskSetSolved`, `src: 0x009CD9C0` [rtti]).
    #[must_use]
    pub fn is_solved(&self, take: u32) -> bool {
        self.solved.contains(&take)
    }

    /// Mark a take solved; solved only *allows* the player to click the task away
    /// (`gdsactionscutscene.lua:227-234`).
    pub fn solve(&mut self, take: u32) {
        self.solved.insert(take);
    }

    /// Set a tutorial state flag (`TutorialStateSet`).
    pub fn set_flag(&mut self, state: &str) {
        self.flags.insert(state.to_string());
    }

    /// Clear a tutorial state flag (`TutorialStateClear`, `CScriptActionResetTutorialState`).
    pub fn clear_flag(&mut self, state: &str) {
        self.flags.remove(state);
    }

    /// Is the state flag set? (`TutorialStateIsSet`, reader `src: 0x00983A90` [decomp]).
    #[must_use]
    pub fn flag_is_set(&self, state: &str) -> bool {
        self.flags.contains(state)
    }

    /// The UI marker, when one is shown.
    #[must_use]
    pub fn marker(&self) -> Option<&TutorialMarker> {
        self.marker.as_ref()
    }

    /// Show the marker (`TutorialUIPointerShow`).
    pub fn set_marker(&mut self, marker: TutorialMarker) {
        self.marker = Some(marker);
    }

    /// Remove the marker (`TutorialUIPointerHide`).
    pub fn clear_marker(&mut self) {
        self.marker = None;
    }

    /// Start the on-screen countdown (`VisualTimerStart{Seconds}`): `seconds` of game time from
    /// `now`, rounded up to whole 100 ms ticks (`SF2-WORLD-TICK`).
    pub fn start_timer(&mut self, now: u64, seconds: f32) {
        // Ten ticks per second; an absurd length saturates instead of wrapping.
        let ticks = if seconds.is_finite() && seconds > 0.0 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let ticks = (f64::from(seconds) * 10.0).ceil().min(u64::MAX as f64) as u64;
            ticks
        } else {
            0
        };
        self.timer = Some(VisualTimer {
            ends_at: now.saturating_add(ticks),
        });
    }

    /// Stop the countdown (`VisualTimerStop`).
    pub fn stop_timer(&mut self) {
        self.timer = None;
    }

    /// Does the countdown still show? (`VisualTimerIsActive`, reader `0x00A0A300 [decomp]` reads
    /// the same word of the UI object that draws it).
    #[must_use]
    pub fn timer_active(&self, now: u64) -> bool {
        self.timer.is_some_and(|timer| now < timer.ends_at)
    }

    /// What the app's UI tells the tutorial conditions.
    #[must_use]
    pub fn ui(&self) -> &TutorialUi {
        &self.ui
    }

    /// The UI half, for the app to set and the conditions to read.
    pub fn ui_mut(&mut self) -> &mut TutorialUi {
        &mut self.ui
    }
}

impl World {
    /// The tutorial's state block.
    #[must_use]
    pub fn tutorial(&self) -> &TutorialState {
        &self.tutorial
    }

    /// Show a tutorial text (`CScriptActionTutorialSay`, args `(Take, Tag, Text, Type, Color)`).
    pub fn tutorial_say(&mut self, take: u32, tag: &str, text: &str, info: bool, color: u32) {
        self.tutorial.say(TutorialText {
            take,
            tag: tag.to_string(),
            text: text.to_string(),
            info,
            color,
        });
    }

    /// Mark a take solved (`CScriptActionTutorialSetSolved{Take}`).
    pub fn tutorial_set_solved(&mut self, take: u32) {
        self.tutorial.solve(take);
    }

    /// Set or clear a tutorial state flag (`TutorialStateSet`/`TutorialStateClear`). The app also
    /// sets the flags its own controls raise (`kTutState_AvatarPortraitRMB`).
    pub fn set_tutorial_state(&mut self, state: &str) {
        self.tutorial.set_flag(state);
    }

    /// Clear a tutorial state flag.
    pub fn clear_tutorial_state(&mut self, state: &str) {
        self.tutorial.clear_flag(state);
    }

    /// Show the UI marker (`TutorialUIPointerShow{X, Y, Width, Height, File}`).
    pub fn set_tutorial_marker(&mut self, marker: TutorialMarker) {
        self.tutorial.set_marker(marker);
    }

    /// Remove the UI marker (`TutorialUIPointerHide`).
    pub fn clear_tutorial_marker(&mut self) {
        self.tutorial.clear_marker();
    }

    /// Start the on-screen countdown (`VisualTimerStart{Seconds}`) at the world's clock.
    pub fn start_visual_timer(&mut self, seconds: f32) {
        self.tutorial.start_timer(self.tick, seconds);
    }

    /// Stop the on-screen countdown (`VisualTimerStop`).
    pub fn stop_visual_timer(&mut self) {
        self.tutorial.stop_timer();
    }

    /// Does the on-screen countdown still show? (`VisualTimerIsActive`).
    #[must_use]
    pub fn visual_timer_active(&self) -> bool {
        self.tutorial.timer_active(self.tick)
    }

    /// The open character-window page (0 equipment, 1 inventory, 2 skill tree, 3 spell book);
    /// `None` when it is closed. The app calls this whenever the window changes.
    pub fn set_tutorial_character_page(&mut self, page: Option<u8>) {
        self.tutorial.ui.character_page = page;
    }

    /// The open quest-book page (0 the list, 1 the description).
    pub fn set_tutorial_questbook_page(&mut self, page: Option<u8>) {
        self.tutorial.ui.questbook_page = page;
    }

    /// The character slot the equipment dialog shows (0 the avatar, 1.. a party position).
    pub fn set_tutorial_character_selected(&mut self, slot: Option<u8>) {
        self.tutorial.ui.character_selected = slot;
    }

    /// The player's selection, as the entities it holds.
    pub fn set_tutorial_selection(&mut self, selection: Vec<EntityId>) {
        self.tutorial.ui.selection = selection;
    }

    /// Arm or clear the place-building mouse tool.
    pub fn set_tutorial_place_building(&mut self, building: Option<u16>) {
        self.tutorial.ui.place_building = building;
    }

    /// The camera mode word (0 iso, 1 free, 2 debug, 3 still, 4 third person, 5 track).
    pub fn set_tutorial_camera_mode(&mut self, mode: u32) {
        self.tutorial.ui.camera_mode = mode;
    }

    /// Replace a control group's members.
    pub fn set_tutorial_group(&mut self, group: u8, members: Vec<EntityId>) {
        self.tutorial.ui.groups.insert(group, members);
    }

    /// The widget shows (`true`) or no longer shows (`false`) the text of `take`
    /// (`TutorialTaskTextIsOnScreen`).
    pub fn set_tutorial_text_on_screen(&mut self, take: u32, on_screen: bool) {
        if on_screen {
            self.tutorial.ui.text_on_screen.insert(take);
        } else {
            self.tutorial.ui.text_on_screen.remove(&take);
        }
    }

    /// The text of `take` has left the queue (`TutorialTextIsFinished`).
    pub fn set_tutorial_text_finished(&mut self, take: u32, finished: bool) {
        if finished {
            self.tutorial.ui.text_finished.insert(take);
        } else {
            self.tutorial.ui.text_finished.remove(&take);
        }
    }

    /// Is a figure with this tag selected? (`FigureIsSelected`, reader `src: 0x00983960 [decomp]`,
    /// slot `+0x04` of the tutorial manager).
    #[must_use]
    pub fn tutorial_figure_selected(&self, tag: &str) -> bool {
        self.tutorial.ui.selection.iter().any(|id| {
            self.entity(*id)
                .is_some_and(|entity| entity.alive && entity.tag.as_deref() == Some(tag))
        })
    }

    /// Is a building of this id selected? (`BuildingIsSelected`, reader `src: 0x00983A30
    /// [decomp]`, slot `+0x4C`).
    #[must_use]
    pub fn tutorial_building_selected(&self, id: u16) -> bool {
        let kind = u32::from(id);
        self.tutorial.ui.selection.iter().any(|entity| {
            self.entity(*entity).is_some_and(|entity| {
                entity.alive && entity.class == EntityClass::Building && entity.kind == kind
            })
        })
    }

    /// How many of the player's RTS figures are selected? (`PlayerUnitIsAmountSelected`, reader
    /// `src: 0x00983B50 [decomp]`, slot `+0x0C`; the GDS text says "RTS units of the player", and
    /// the unit's table category 2 is the RTS table, `SF2-DB-UNITID`).
    #[must_use]
    pub fn tutorial_units_selected(&self) -> usize {
        self.tutorial
            .ui
            .selection
            .iter()
            .filter(|id| {
                self.entity(**id).is_some_and(|entity| {
                    entity.alive
                        && entity.class == EntityClass::Figure
                        && entity.unit.is_some_and(|unit| unit.category == 2)
                })
            })
            .count()
    }

    /// How many units of `unit_id` a control group holds? (`PlayerUnitIsInGroup{Group, UnitId,
    /// Amount}`, reader `src: 0x00983B30 [decomp]`, slot `+0x08`).
    #[must_use]
    pub fn tutorial_group_units(&self, group: u8, unit_id: u32) -> usize {
        self.tutorial.ui.groups.get(&group).map_or(0, |members| {
            members
                .iter()
                .filter(|id| {
                    self.entity(**id).is_some_and(|entity| {
                        entity.alive && entity.unit.is_some_and(|unit| unit.id == unit_id)
                    })
                })
                .count()
        })
    }

    /// Is the place-building tool armed for this building id? (`BuildingIsAboutToBeBuilt`,
    /// reader `src: 0x00983A50 [decomp]`, slot `+0x50`).
    #[must_use]
    pub fn tutorial_place_building_active(&self, id: i32) -> bool {
        u16::try_from(id).is_ok_and(|id| self.tutorial.ui.place_building == Some(id))
    }

    /// Is the camera in this mode? (`TutorialCameraIsIn3rdPersonView` passes 4, reader
    /// `src: 0x00983A70 [decomp]`, slot `+0x3C`).
    #[must_use]
    pub fn tutorial_camera_mode(&self) -> u32 {
        self.tutorial.ui.camera_mode
    }
}

codec_struct!(TutorialText {
    take,
    tag,
    text,
    info,
    color,
});
codec_struct!(TutorialMarker {
    left,
    top,
    width,
    height,
    file,
});
codec_struct!(VisualTimer { ends_at });
codec_struct!(TutorialUi {
    character_page,
    questbook_page,
    character_selected,
    selection,
    place_building,
    camera_mode,
    groups,
    text_on_screen,
    text_finished,
});
codec_struct!(TutorialState {
    texts,
    solved,
    flags,
    marker,
    timer,
    ui,
});

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use crate::codec::{Reader, Writer};

    use super::*;

    fn text(take: u32, info: bool) -> TutorialText {
        TutorialText {
            take,
            tag: format!("TUT_Test_T{take:03}"),
            text: format!("line {take}"),
            info,
            color: 0x00FF_FFFF,
        }
    }

    #[test]
    fn the_flags_texts_and_solved_takes_are_the_actions_state() {
        let mut state = TutorialState::new();
        assert!(!state.flag_is_set("kTutState_FreezeIsoCamZoom"));
        state.set_flag("kTutState_FreezeIsoCamZoom");
        assert!(state.flag_is_set("kTutState_FreezeIsoCamZoom"));
        state.clear_flag("kTutState_FreezeIsoCamZoom");
        assert!(!state.flag_is_set("kTutState_FreezeIsoCamZoom"));

        // A hint is queued and found by its take; the last line of a take wins.
        state.say(text(3, false));
        state.say(text(4, true));
        state.say(text(4, true));
        assert_eq!(state.texts().len(), 3);
        assert_eq!(state.text(4).map(|t| t.text.as_str()), Some("line 4"));
        assert!(!state.is_solved(3));
        state.solve(3);
        assert!(state.is_solved(3));
    }

    #[test]
    fn the_marker_is_one_at_a_time_and_the_timer_runs_from_the_clock() {
        let mut state = TutorialState::new();
        assert!(state.marker().is_none());
        state.set_marker(TutorialMarker {
            left: 10.0,
            top: 20.0,
            width: 30.0,
            height: 40.0,
            file: "base/gfx/ui/tutorial/marker".into(),
        });
        assert_eq!(state.marker().map(|m| m.width), Some(30.0));
        state.clear_marker();
        assert!(state.marker().is_none());

        assert!(!state.timer_active(0));
        state.start_timer(100, 2.5);
        assert!(state.timer_active(100), "starts at once");
        assert!(state.timer_active(124), "2.5 s is 25 ticks");
        assert!(!state.timer_active(125), "and then it is done");
        state.start_timer(0, 1.0);
        state.stop_timer();
        assert!(!state.timer_active(0));
    }

    #[test]
    fn the_block_round_trips_through_its_encoding() {
        let mut state = TutorialState::new();
        state.say(text(3, false));
        state.solve(3);
        state.set_flag("kTutState_AvatarPortraitRMB");
        state.set_marker(TutorialMarker {
            left: 1.0,
            top: 2.0,
            width: 3.0,
            height: 4.0,
            file: "m".into(),
        });
        state.start_timer(50, 3.0);
        state.ui_mut().character_page = Some(2);
        state.ui_mut().questbook_page = Some(1);
        state.ui_mut().character_selected = Some(2);
        state.ui_mut().selection = vec![EntityId(4), EntityId(7)];
        state.ui_mut().place_building = Some(128);
        state.ui_mut().camera_mode = 4;
        state.ui_mut().groups.insert(0, vec![EntityId(9)]);
        state.ui_mut().text_on_screen.insert(12);
        state.ui_mut().text_finished.insert(4);

        let mut writer = Writer::new();
        writer.put(&state);
        let bytes = writer.finish();
        let back: TutorialState = Reader::new(&bytes).get().unwrap();
        assert_eq!(back, state, "every field survives the encoding");
        for cut in 0..bytes.len() {
            assert!(
                Reader::new(&bytes[..cut]).get::<TutorialState>().is_err(),
                "cut {cut}"
            );
        }
    }
}
