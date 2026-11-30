// SPDX-License-Identifier: GPL-3.0-or-later
//! Constant codes the pump compares against (SCRIPT-01-20).
//!
//! What the scripts see is installed from the engine's own table, [`crate::engine_consts`];
//! these modules only name the codes the host reads back.

/// Compare operator codes (`kDbScriptVariableCompare*`).
pub mod compare {
    pub const EQUAL: i64 = 0;
    pub const LESS: i64 = 1;
    pub const LESS_EQUAL: i64 = 2;
    pub const GREATER: i64 = 3;
    pub const GREATER_EQUAL: i64 = 4;
    pub const NOT_EQUAL: i64 = 5;
}

/// Variable operator codes (`kDbScriptVariableOperator*`).
pub mod operator {
    pub const ADD: i64 = 0;
    pub const INVERT_BOOL: i64 = 1;
    pub const SET_RANDOM: i64 = 2;
}

/// The direction of a transfer action (`kGtScriptTransferFlag*`), seen from the npc.
pub mod transfer {
    pub const NONE: i64 = 0;
    pub const TAKE: i64 = 1;
    pub const GIVE: i64 = 2;
    pub const EXCHANGE: i64 = 3;
}

#[cfg(test)]
mod tests {
    use crate::engine_consts::GLOBAL;

    fn engine(name: &str) -> Option<f64> {
        GLOBAL
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, v, _)| *v)
    }

    #[test]
    fn the_codes_are_the_engines() {
        for (name, code) in [
            ("kDbScriptVariableCompareEqual", super::compare::EQUAL),
            ("kDbScriptVariableCompareLess", super::compare::LESS),
            (
                "kDbScriptVariableCompareLessEqual",
                super::compare::LESS_EQUAL,
            ),
            ("kDbScriptVariableCompareGreater", super::compare::GREATER),
            (
                "kDbScriptVariableCompareGreaterEqual",
                super::compare::GREATER_EQUAL,
            ),
            (
                "kDbScriptVariableCompareNotEqual",
                super::compare::NOT_EQUAL,
            ),
            ("kDbScriptVariableOperatorAdd", super::operator::ADD),
            ("kGtScriptTransferFlagNone", super::transfer::NONE),
            ("kGtScriptTransferFlagTake", super::transfer::TAKE),
            ("kGtScriptTransferFlagGive", super::transfer::GIVE),
            ("kGtScriptTransferFlagExchange", super::transfer::EXCHANGE),
            (
                "kDbScriptVariableOperatorInvertBool",
                super::operator::INVERT_BOOL,
            ),
            (
                "kDbScriptVariableOperatorSetRandom",
                super::operator::SET_RANDOM,
            ),
        ] {
            assert_eq!(engine(name), Some(code as f64), "{name}");
        }
    }

    #[test]
    fn the_inventory_search_constants() {
        // `EquipmentAll` (GdsDefines.lua) is kGtAll: PlayerHasItem searches the backpack too.
        assert_eq!(engine("kGtAvatar"), Some(0.0));
        assert_eq!(engine("kGtHeros"), Some(1.0));
        assert_eq!(engine("kGtAll"), Some(2.0));
    }

    /// The sound-event constants round 48 added (SOUND-01-14): the UI package's `kUiSound*`
    /// (contiguously 256..371, `0x0096016B..0x00960E72`) and `kMnuSound*`, and the sound
    /// package's drawing weapon types (`kDrwWt*`, `0x007CADD3..0x007CB017`).
    #[test]
    fn the_sound_event_constants_are_the_engines() {
        assert_eq!(engine("kUiSoundFirst"), Some(256.0));
        assert_eq!(engine("kUiSoundMax"), Some(371.0));
        assert_eq!(engine("kUiSoundAlarm"), Some(259.0));
        assert_eq!(engine("kUiSoundobject_attack_signal_troops"), Some(353.0));
        assert_eq!(engine("kUiSoundobject_volcano_grumble"), Some(370.0));
        // The block is contiguous: kUiSoundFirst .. kUiSoundMax with no gap.
        let ids: Vec<u32> = GLOBAL
            .iter()
            .filter(|(n, _, _)| n.starts_with("kUiSound"))
            .map(|(_, v, _)| *v as u32)
            .collect();
        assert_eq!(ids.len(), 116);
        for id in 256..=371u32 {
            assert!(ids.contains(&id), "kUiSound id {id} is missing");
        }
        assert_eq!(engine("kMnuSoundNone"), Some(0.0));
        assert_eq!(engine("kMnuSoundClick"), Some(1.0));
        assert_eq!(engine("kMnuSoundError"), Some(2.0));
        // kDrwWt: the drawing weapon types, the add-on's two extra included.
        assert_eq!(engine("kDrwWtDefault"), Some(1.0));
        assert_eq!(engine("kDrwWt1HMaceBlunt"), Some(18.0));
        assert_eq!(engine("kDrwWt1HClaw"), Some(19.0));
        assert_eq!(engine("kDrwWtMouth"), Some(20.0));
        assert_eq!(engine("kDrwWtThrow"), Some(21.0));
    }
}
