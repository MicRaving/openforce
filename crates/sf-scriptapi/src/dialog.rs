// SPDX-License-Identifier: GPL-3.0-or-later
//! The dialog protocol between a script and the player's UI (DIALOG-01-03 .. -05).
//!
//! Three messages travel from the UI to a script: the player talks to an NPC (0x1F5A), chooses
//! an answer (0x1F5D) and closes the dialog (0x1F5B). They are latches on the condition objects
//! of the NPC's machine ([`DialogEvent`]): a `CGdsDialogBegin` / `CGdsDialogAnswer` /
//! `CGdsDialogEnd` condition of the machine's current state latches when the message arrives, and
//! the transition that fires consumes its own conditions' latches. Handlers that share an answer
//! id therefore fire one after the other, one per pump.
//!
//! Two commands travel the other way: `CGdsTalk` (0x1F5C, the merged line and answer list of one
//! handler) and `CGdsEndDialog` (0x1FA0, close the window). The pump records them as
//! [`DialogOut`] for the UI to take with [`crate::ScriptApi::take_dialog`].

/// A message from the player's UI to an NPC's script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogEvent {
    /// 0x1F5A: the player talks to the NPC.
    Begin,
    /// 0x1F5D: the player chose answer `id`.
    Answer(u32),
    /// 0x1F5B: the player closed the dialog.
    End,
}

/// One spoken or offered line: the speech/text key, the script's fallback text and the colour id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TalkLine {
    pub tag: String,
    /// The text the script carries (German source text); the shipped game shows the localised
    /// text its tag maps to.
    pub text: String,
    pub colour: u32,
}

impl TalkLine {
    /// No tag and no text: a "move on" step that produces no turn.
    pub fn is_empty(&self) -> bool {
        self.tag.is_empty() && self.text.is_empty()
    }
}

/// An entry of a talk's answer list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TalkAnswer {
    pub id: u32,
    pub line: TalkLine,
    /// The single `Answer{}` continuation (DIALOG-01-05 `talk.forced`) rather than an
    /// `OfferAnswer{}` choice.
    pub forced: bool,
}

/// The `CGdsTalk` object of one handler: the NPC's line and the answers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Talk {
    pub message: TalkLine,
    pub answers: Vec<TalkAnswer>,
}

/// A command from a script to the player's UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogOut {
    /// 0x1F5C: show this line and offer these answers.
    Talk { tick: u64, npc: u32, talk: Talk },
    /// 0x1FA0: close the dialog window.
    End { tick: u64, npc: u32 },
}
