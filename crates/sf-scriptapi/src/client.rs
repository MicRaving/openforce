// SPDX-License-Identifier: GPL-3.0-or-later
//! What the player's client shows, for the conditions that ask it (the tutorial's
//! `CGdsIsInventoryOpen`, `CGdsIsIsoView`, ... ; SCRIPT-02-05).
//!
//! In the engine these conditions send a request to the client (the UI and camera side) and
//! read its answer (e.g. `CGdsIsSpellMemorized` slot 3 0x008E8E60 sends 0x1FB3). The host keeps
//! the client's answers in one snapshot that the game shell updates
//! ([`crate::ScriptApi::client_mut`]); headless, nothing is open or selected and the camera is in
//! its isometric view, which is the state a world without a window really is in.

/// The open game window, one of the engine's interface modes (`kUi_im*`; SCRIPT-02-05): the
/// order the engine's constant table registers, `kUi_imEquipment` 0 through `kUi_imBank` 7 and
/// `kUi_imNone` 8. The tutorial's `CGdsIsInventoryOpen:new(4)` therefore asks the quest book and
/// its nine `Negated(CGdsIsInventoryOpen:new(8))` gates ask "no window is open any more" - the
/// condition's `8` is the wildcard "any window" (`pump.rs`, round 61), not a mode of its own;
/// the client reports `kUi_imNone` when the last window closed.
pub const WINDOW_EQUIPMENT: u32 = 0;
pub const WINDOW_SPELLBOOK: u32 = 1;
pub const WINDOW_RUNEBOARD: u32 = 2;
pub const WINDOW_PLANS: u32 = 3;
pub const WINDOW_QUESTBOOK: u32 = 4;
pub const WINDOW_MERCHANT: u32 = 5;
pub const WINDOW_CHARINFO: u32 = 6;
pub const WINDOW_BANK: u32 = 7;
/// `kGdsNone`: no game window is open.
pub const WINDOW_NONE: u32 = 8;

/// The client's state as the scripts can ask it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientState {
    /// The open game window: one of the `WINDOW_*` interface modes (8 = none open).
    pub window: u32,
    /// The camera is in its isometric (standard) mode, not the third-person one.
    pub iso_view: bool,
    /// The npc ids of the selected figures (the avatar is npc 0).
    pub selected_npcs: Vec<u32>,
    /// The selected monument's cell.
    pub selected_monument: Option<(u16, u16)>,
    /// The type of the selected building.
    pub selected_building: Option<u32>,
    /// The last info text (`CGdsInfoText`) is one that stays, or none was shown yet (0x00A51A90).
    pub info_text_active: bool,
    /// The spell lines of the abilities running on the avatar (`CGdsIsMeleeAbilityActive`; the
    /// tutorial asks line 152, `melee_berserk`, and n0.lua turns that into the Berserk flag).
    pub ability_lines: Vec<u32>,
    /// The creo ids of the heroes the player has summoned (`CGdsIsCreoActive`).
    pub creos: Vec<u32>,
    /// The item of each spell-memory slot (`CGdsIsSpellMemorized` asks the slot's item: chunk 2018
    /// maps it to its spell, and the tutorial asks the Berserk item 3211).
    pub spell_memory: Vec<u32>,
}

impl Default for ClientState {
    fn default() -> Self {
        ClientState {
            window: WINDOW_NONE,
            iso_view: true,
            selected_npcs: Vec::new(),
            selected_monument: None,
            selected_building: None,
            info_text_active: false,
            ability_lines: Vec::new(),
            creos: Vec::new(),
            spell_memory: Vec::new(),
        }
    }
}
