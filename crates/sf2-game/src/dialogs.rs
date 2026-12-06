// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialog state, per entity and per running conversation (`SF2-SCRIPT-CMD-SETDIALOG`).
//!
//! Two things live here, because GDS splits them the same way:
//!
//! - **The entity's dialog flags.** `CScriptActionSetDialog(tag, dialogType)` writes the entity's
//!   dialog *marker* - 2 for `DialogTypeSetMainQuest`, 1 for `DialogTypeSetSideQuest`
//!   (`kiDialogTypeMainQuest`/`kiDialogTypeSideQuest`, `GdsparamsEnums.lua`; the definition:
//!   "setzt das Dialogflag und -zeichen einer Entity auf 'Mainquest'"). `CScriptActionDialogEnable(
//!   tag, enabled)` switches the entity's dialog on (1) or off (0) - the values the shipped
//!   macros `DialogSetEnabled`/`DialogSetDisabled` pass (`ktDialogSetEnabledConstant` 1,
//!   `ktDialogSetDisabledConstant` 0).
//! - **A conversation, per player and entity tag.** The three dialog *conditions* are luabind
//!   classes, not GDS commands, and the shipped dialog scripts build them directly:
//!   `CScriptConditionDialogStarted(player, tag)` opens a dialog machine's active half,
//!   `CScriptConditionDialogSelected(player, tag, choice)` fires a choice, and
//!   `CScriptConditionDialogStopped(player, tag)` runs its end actions
//!   (`base\map\campaign\p301_iron_fields\dialog\einar.lua`). `CScriptActionDialogRequestEnd(
//!   player, tag)` is the script's request to close the conversation, and the shipped macro
//!   `DialogEndOnScriptRequest` sets its one-time flag immediately before it waits for
//!   `DialogStopped`.
//!
//! No dialog UI exists yet (`SF2-SCRIPT-OPEN`), so a begin request opens the conversation at once
//! and an end request closes it at once: `started` is true while a conversation runs, `stopped`
//! is a latch that a new begin clears, and `selected` remembers the last choice number a UI would
//! report. Every begin and end request is also kept in order for the UI that will consume them
//! ([`Dialogs::requests`], [`Dialogs::take_requests`]).
//!
//! `enabled` is `Option<bool>`: no shipped script asks whether a dialog is enabled, and whether a
//! placed entity starts enabled is not observable from the script surface (**open**), so the
//! store only holds what a script has said.

use std::collections::BTreeMap;

/// `tEnums.kiDialogType*` (`GdsparamsEnums.lua`).
pub mod dialog_type {
    /// `kiDialogTypeSideQuest`: the entity's dialog is a side quest's (1).
    pub const SIDE_QUEST: i32 = 1;
    /// `kiDialogTypeMainQuest`: the entity's dialog is a main quest's (2).
    pub const MAIN_QUEST: i32 = 2;
}

/// One entity's dialog flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dialog {
    /// The `DialogType` word a script set: 1 side quest, 2 main quest, 0 for none
    /// (`CScriptActionSetDialog`).
    pub kind: i32,
    /// `CScriptActionDialogEnable`: `Some(true)` enabled, `Some(false)` disabled, `None` until a
    /// script said (`SF2-SCRIPT-OPEN`).
    pub enabled: Option<bool>,
}

/// One conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// Is the conversation open (`CScriptConditionDialogStarted`)?
    pub running: bool,
    /// Has it been closed since the last begin (`CScriptConditionDialogStopped`)?
    pub ended: bool,
    /// The last choice number reported for it (`CScriptConditionDialogSelected`).
    pub selection: Option<i32>,
}

/// One request the script made, in the order it made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogRequest {
    /// The player whose conversation it is.
    pub player: String,
    /// The entity tag the conversation is with.
    pub tag: String,
    /// `true` for a begin request, `false` for an end request.
    pub begin: bool,
}

/// The dialog store: flags per tag, conversations per `(player, tag)`, requests in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dialogs {
    entities: BTreeMap<String, Dialog>,
    sessions: BTreeMap<(String, String), Session>,
    requests: Vec<DialogRequest>,
}

impl Dialogs {
    /// An empty store.
    #[must_use]
    pub fn new() -> Dialogs {
        Dialogs::default()
    }

    /// `CScriptActionSetDialog`: set the entity's dialog kind word.
    pub fn set_kind(&mut self, tag: &str, kind: i32) {
        self.entities.entry(tag.to_string()).or_default().kind = kind;
    }

    /// The entity's dialog kind word (0 when no script set one).
    #[must_use]
    pub fn kind(&self, tag: &str) -> i32 {
        self.entities.get(tag).map_or(0, |dialog| dialog.kind)
    }

    /// `CScriptActionDialogEnable`: switch the entity's dialog on or off.
    pub fn set_enabled(&mut self, tag: &str, enabled: bool) {
        self.entities.entry(tag.to_string()).or_default().enabled = Some(enabled);
    }

    /// The entity's dialog switch, when a script has set one.
    #[must_use]
    pub fn enabled(&self, tag: &str) -> Option<bool> {
        self.entities.get(tag).and_then(|dialog| dialog.enabled)
    }

    /// `CScriptActionRequestDialogBegin`: record the request and open the conversation. A begin
    /// opens it even when the store has never seen the pair.
    pub fn request_begin(&mut self, player: &str, tag: &str) {
        self.requests.push(DialogRequest {
            player: player.to_string(),
            tag: tag.to_string(),
            begin: true,
        });
        let session = self.session_mut(player, tag);
        session.running = true;
        session.ended = false;
        session.selection = None;
    }

    /// `CScriptActionDialogRequestEnd`: record the request and close the conversation when one
    /// is open. Closing clears `running` and latches `ended`, which is what the shipped end
    /// transitions of a dialog machine read.
    pub fn request_end(&mut self, player: &str, tag: &str) {
        self.requests.push(DialogRequest {
            player: player.to_string(),
            tag: tag.to_string(),
            begin: false,
        });
        let session = self.session_mut(player, tag);
        session.running = false;
        session.ended = true;
    }

    /// A UI picked choice `choice` in the conversation: the next `DialogSelected` evaluation sees
    /// it.
    pub fn select(&mut self, player: &str, tag: &str, choice: i32) {
        self.session_mut(player, tag).selection = Some(choice);
    }

    /// `CScriptConditionDialogStarted(player, tag)`.
    #[must_use]
    pub fn started(&self, player: &str, tag: &str) -> bool {
        self.session(player, tag)
            .is_some_and(|session| session.running)
    }

    /// `CScriptConditionDialogStopped(player, tag)`.
    #[must_use]
    pub fn stopped(&self, player: &str, tag: &str) -> bool {
        self.session(player, tag)
            .is_some_and(|session| session.ended)
    }

    /// `CScriptConditionDialogSelected(player, tag, choice)`: was `choice` the conversation's
    /// last selection?
    #[must_use]
    pub fn selected(&self, player: &str, tag: &str, choice: i32) -> bool {
        self.session(player, tag)
            .is_some_and(|session| session.selection == Some(choice))
    }

    /// One conversation, when it exists.
    #[must_use]
    pub fn session(&self, player: &str, tag: &str) -> Option<&Session> {
        self.sessions.get(&(player.to_string(), tag.to_string()))
    }

    /// Every request, in the order the script made them.
    #[must_use]
    pub fn requests(&self) -> &[DialogRequest] {
        &self.requests
    }

    /// Every entity a script gave a dialog flag, tag order.
    pub fn dialogs(&self) -> impl Iterator<Item = (&str, Dialog)> + '_ {
        self.entities
            .iter()
            .map(|(tag, dialog)| (tag.as_str(), *dialog))
    }

    /// Every conversation, `(player, tag, session)` in player and tag order.
    pub fn conversations(&self) -> impl Iterator<Item = (&str, &str, Session)> + '_ {
        self.sessions
            .iter()
            .map(|((player, tag), session)| (player.as_str(), tag.as_str(), *session))
    }

    /// Take the pending requests (a UI consumes them once).
    pub fn take_requests(&mut self) -> Vec<DialogRequest> {
        std::mem::take(&mut self.requests)
    }

    fn session_mut(&mut self, player: &str, tag: &str) -> &mut Session {
        self.sessions
            .entry((player.to_string(), tag.to_string()))
            .or_default()
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Dialog { kind, enabled });
crate::codec::codec_struct!(Session {
    running,
    ended,
    selection
});
crate::codec::codec_struct!(DialogRequest { player, tag, begin });
crate::codec::codec_struct!(Dialogs {
    entities,
    sessions,
    requests
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_begin_runs_and_an_end_request_stops_it() {
        let mut dialogs = Dialogs::new();
        assert!(!dialogs.started("pl_Human", "Einar"));
        assert!(!dialogs.stopped("pl_Human", "Einar"));
        dialogs.request_begin("pl_Human", "Einar");
        assert!(dialogs.started("pl_Human", "Einar"));
        assert!(!dialogs.stopped("pl_Human", "Einar"));
        dialogs.request_end("pl_Human", "Einar");
        assert!(!dialogs.started("pl_Human", "Einar"));
        assert!(dialogs.stopped("pl_Human", "Einar"));
        // The next begin clears the stop latch, as the shipped wait-for-begin state needs.
        dialogs.request_begin("pl_Human", "Einar");
        assert!(dialogs.started("pl_Human", "Einar"));
        assert!(!dialogs.stopped("pl_Human", "Einar"));
    }

    #[test]
    fn a_conversation_belongs_to_one_player_and_one_tag() {
        let mut dialogs = Dialogs::new();
        dialogs.request_begin("pl_Human", "Einar");
        assert!(!dialogs.started("pl_Untote", "Einar"));
        assert!(!dialogs.started("pl_Human", "Kolar"));
        assert_eq!(dialogs.requests().len(), 1);
    }

    #[test]
    fn a_selection_is_remembered_until_the_conversation_ends() {
        let mut dialogs = Dialogs::new();
        dialogs.request_begin("pl_Human", "Einar");
        assert!(!dialogs.selected("pl_Human", "Einar", 100));
        dialogs.select("pl_Human", "Einar", 100);
        assert!(dialogs.selected("pl_Human", "Einar", 100));
        assert!(!dialogs.selected("pl_Human", "Einar", 101));
        dialogs.request_end("pl_Human", "Einar");
        assert!(
            dialogs.selected("pl_Human", "Einar", 100),
            "the latch stays"
        );
        dialogs.request_begin("pl_Human", "Einar");
        assert!(
            !dialogs.selected("pl_Human", "Einar", 100),
            "a new conversation starts without a choice"
        );
    }

    #[test]
    fn the_entity_flags_are_the_type_word_and_the_switch() {
        let mut dialogs = Dialogs::new();
        assert_eq!(dialogs.kind("Einar"), 0);
        assert_eq!(dialogs.enabled("Einar"), None);
        dialogs.set_kind("Einar", dialog_type::MAIN_QUEST);
        assert_eq!(dialogs.kind("Einar"), dialog_type::MAIN_QUEST);
        dialogs.set_enabled("Einar", false);
        assert_eq!(dialogs.enabled("Einar"), Some(false));
        dialogs.set_enabled("Einar", true);
        assert_eq!(dialogs.enabled("Einar"), Some(true));
    }

    #[test]
    fn requests_keep_their_order_and_can_be_taken_once() {
        let mut dialogs = Dialogs::new();
        dialogs.request_begin("pl_Human", "Einar");
        dialogs.request_end("pl_Human", "Einar");
        let taken = dialogs.take_requests();
        assert_eq!(taken.len(), 2);
        assert!(taken.first().is_some_and(|r| r.begin));
        assert!(taken.get(1).is_some_and(|r| !r.begin));
        assert!(dialogs.requests().is_empty());
    }
}
