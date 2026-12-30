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
    /// LOADER-SMALL / 0x007D5070: the drawing library's 146 `kDrw*` / `RM_*` registrations all
    /// reach the GDS state; the 66 names the tables lacked before are numbers (the zero-valued
    /// ones included, which Lua 4.0 tests as true, not nil).
    #[test]
    fn the_drawing_library_constants_are_the_engines() {
        for (name, value) in [
            ("RM_INVERT", 4.0),
            ("RM_SOLID", 0.0),
            ("RM_TRANSPARENCY_ADD", 1.0),
            ("RM_TRANSPARENCY_MIX", 2.0),
            ("RM_TRANSPARENCY_MUL", 5.0),
            ("RM_TRANSPARENCY_MULADD", 3.0),
            ("kDrwAnimBack", 16.0),
            ("kDrwAnimBoth", 102.0),
            ("kDrwAnimDeathBlow", 107.0),
            ("kDrwAnimDefault", 0.0),
            ("kDrwAnimDual", 104.0),
            ("kDrwAnimFish", 13.0),
            ("kDrwAnimFront", 10.0),
            ("kDrwAnimLeft", 100.0),
            ("kDrwAnimMagic", 12.0),
            ("kDrwAnimRetreat", 3.0),
            ("kDrwAnimRight", 17.0),
            ("kDrwAnimRoundHit", 106.0),
            ("kDrwAnimRun", 2.0),
            ("kDrwAnimScytheHit", 105.0),
            ("kDrwAnimShield", 101.0),
            ("kDrwAnimShoulder", 11.0),
            ("kDrwAnimSpecial1", 4.0),
            ("kDrwAnimSpecial2", 5.0),
            ("kDrwAnimSpecial3", 6.0),
            ("kDrwAnimSpecial4", 7.0),
            ("kDrwAnimSpecial5", 8.0),
            ("kDrwAnimSpecial6", 9.0),
            ("kDrwAnimStaff", 103.0),
            ("kDrwAnimTalk", 15.0),
            ("kDrwAnimTalkIdle", 14.0),
            ("kDrwAnimWar", 1.0),
            ("kDrwBoneLeftFingertip", 10.0),
            ("kDrwBoneRightFingertip", 9.0),
            ("kDrwBuildingEffectBoar", 16.0),
            ("kDrwBuildingEffectBuild", 2.0),
            ("kDrwBuildingEffectCow", 14.0),
            ("kDrwBuildingEffectDestroy", 4.0),
            ("kDrwBuildingEffectFlag", 6.0),
            ("kDrwBuildingEffectFlame", 0.0),
            ("kDrwBuildingEffectFlameSound", 1.0),
            ("kDrwBuildingEffectLight", 7.0),
            ("kDrwBuildingEffectLightDarkelf", 13.0),
            ("kDrwBuildingEffectLightDwarf", 9.0),
            ("kDrwBuildingEffectLightElf", 10.0),
            ("kDrwBuildingEffectLightHuman", 8.0),
            ("kDrwBuildingEffectLightOrc", 12.0),
            ("kDrwBuildingEffectLightTroll", 11.0),
            ("kDrwBuildingEffectOccupied", 5.0),
            ("kDrwBuildingEffectPig", 15.0),
            ("kDrwBuildingEffectSmoke", 3.0),
            ("kDrwCsTintTarget", 512.0),
            ("kDrwIlluminationBar", 8.0),
            ("kDrwIlluminationBuilding", 9.0),
            ("kDrwIlluminationIndirect", 3.0),
            ("kDrwIlluminationInhouse", 2.0),
            ("kDrwIlluminationNormal", 0.0),
            ("kDrwIlluminationOcean", 5.0),
            ("kDrwIlluminationOutsideShadowed", 1.0),
            ("kDrwIlluminationSelection", 7.0),
            ("kDrwIlluminationSky", 4.0),
            ("kDrwPlayOnce", 0.0),
            ("kDrwPlayStretched", 4.0),
            ("kDrwTrailConstant", 1.0),
            ("kDrwTrailOff", 0.0),
            ("kDrwTrailVariable", 2.0),
        ] {
            assert_eq!(engine(name), Some(value), "{name}");
        }
        assert_eq!(
            GLOBAL
                .iter()
                .filter(|(_, _, p)| *p == crate::engine_consts::Package::Drw)
                .count(),
            146,
            "every 0x007D5070 registration is a Drw constant"
        );
        assert_eq!(engine("kDrwPlayOnce"), Some(0.0));
        assert_eq!(engine("RM_SOLID"), Some(0.0));
    }
}
