// SPDX-License-Identifier: GPL-3.0-or-later
//! Script commands for the parts of the game outside the figure world: the player's screen,
//! the map's objects, the RTS side and the AI (SCRIPT-02-06).
//!
//! The pump applies what the world models; the rest is published here, in the order the actions
//! applied, for the shell and the lanes that own those parts (rts-l1 for buildings and
//! resources, the renderer and UI for the screen) to take with
//! [`crate::ScriptApi::take_outputs`]. Each item names its engine command.

/// One script command the world does not carry out itself.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptOut {
    /// `CGdsInfoText` (message 0x1FAA): an info box with a speech tag.
    InfoText {
        tag: String,
        text: String,
        colour: u32,
        clear_after_speech: bool,
    },
    /// `CGdsLogString` (0xFE9): a line for the log.
    Log { npc: u32, text: String },
    /// `CGdsSetMinimapAlert` (0x1FB7): a ping on the minimap.
    MinimapAlert { x: u16, y: u16, kind: u32 },
    /// `CGdsUISoundEvent` (0x1FCA): a UI sound by id.
    UiSound { npc: u32, sound: u32 },
    /// `CGdsEndGame` (0x1FC0): the campaign is over.
    EndGame,
    /// `CGdsRevealUnExplored` (0x1F9C): uncover the fog of war around a point.
    Reveal { x: u16, y: u16, range: u16 },
    /// `CGdsAddBindPoint` (0xFFF): the bindstone (object 0x301) at the cell becomes usable.
    BindPoint { x: u16, y: u16 },
    /// `CGdsChangeObject` (0xFD2): the map object at the cell becomes `object` (gates open and
    /// close this way), its angle too when `change_angle` is set.
    ChangeObject {
        x: u16,
        y: u16,
        object: u16,
        angle: u16,
        change_angle: bool,
    },
    /// `CGdsSetObject` (0xFEE): put `object` at the cell (or delete the one there).
    SetObject {
        x: u16,
        y: u16,
        object: u16,
        angle: u16,
        delete: bool,
        kill: bool,
    },
    /// `CGdsSpecialSetObject` (0x1001): several objects at once, `(x, y, object, angle)`.
    SpecialSetObject { objects: Vec<(u16, u16, u16, u16)> },
    /// `CGdsTransferResource` (0xFEA): resources to or from the player's pool.
    TransferResource {
        resource: u32,
        amount: u32,
        pool: u32,
        flag: u32,
    },
    /// `CGdsChangeBuildingOwner` (0xFF2): the building at or next to the cell goes to the
    /// player.
    ChangeBuildingOwner { x: u16, y: u16 },
    /// `CGdsBuildingChangeRace` (0x1002): the building at the cell changes race.
    BuildingChangeRace { x: u16, y: u16, race: u32 },
    /// `CGdsAiChangeGoal` (0xFE3): an AI clan changes its goal.
    AiChangeGoal { clan: u32, goal: u32 },
    /// `CGdsAttackWave` (0xFE2): the AI of a race sends a share of its units at another race.
    AttackWave {
        source_race: u32,
        target_race: u32,
        percent: u32,
    },
    /// `CGdsFigureSetAnimType` (0xFE0): the figure's animation set (record +520).
    AnimType { npc: u32, kind: u32 },
}
