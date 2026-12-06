// SPDX-License-Identifier: GPL-3.0-or-later
//! The visual job numbers: what the `.ams` `job` attribute and the crossfade table name.
//!
//! `src: 0x00CAB780 [decomp]` is the executable's table of 31 job names, in number order, and
//! `src: 0x00736870 [decomp]` turns a name into its number by searching it; a name that is not in
//! the table gives 0 (`docs/spec/SF2-ASSETS.md`, SF2-ASSETS-VISJOB). The shipped
//! `crossfadeDurationTable.xml` still spells some names the table no longer carries (`kVisJobChop`,
//! `kVisJobCollectIron`), so the fallback is observable there.

/// The engine's job names; the index is the job number.
pub const NAMES: [&str; 31] = [
    "kVisJobIdle",
    "kVisJobWalk",
    "kVisJobRun",
    "kNotInUseAnymore_1",
    "kVisJobBuild",
    "kVisJobCollectLenya",
    "kVisJobCrushStone",
    "kVisJobCollectSilver",
    "kVisJobHitTargetMelee",
    "kNotInUseAnymore_2",
    "kVisJobHitTargetRanged",
    "kVisJobHit",
    "kVisJobDie",
    "kVisJobCorpseRot",
    "kVisJobCarryShoulder",
    "kVisJobAim",
    "kVisJobAim65Degree",
    "kVisJobHitTargetRanged65Degree",
    "kVisJobSpellCast",
    "kVisJobSpellResolve",
    "kVisJobSpellSelfResolve",
    "kVisJobSpellResolve65Degree",
    "kVisJobSpellCast65Degree",
    "kVisJobIdleShoulder",
    "kVisJobTalkTalk",
    "kVisJobTalkListen",
    "kVisJobMeleeAbility",
    "kVisJobRod",
    "kVisJobRod65Degree",
    "kVisJobRodNegative",
    "kVisJobRodNegative65Degree",
];

/// Stand idle.
pub const IDLE: u32 = 0;
/// Walk.
pub const WALK: u32 = 1;
/// Run.
pub const RUN: u32 = 2;
/// Strike in melee.
pub const HIT_TARGET_MELEE: u32 = 8;
/// Release a ranged attack.
pub const HIT_TARGET_RANGED: u32 = 10;
/// React to being hit.
pub const HIT: u32 = 11;
/// Die.
pub const DIE: u32 = 12;
/// Draw a ranged attack.
pub const AIM: u32 = 15;

/// The number of a job name, or `None` when the engine's table does not carry it.
#[must_use]
pub fn number(name: &str) -> Option<u32> {
    let index = NAMES.iter().position(|known| *known == name)?;
    u32::try_from(index).ok()
}

/// The name of a job number.
#[must_use]
pub fn name(job: u32) -> Option<&'static str> {
    NAMES.get(usize::try_from(job).ok()?).copied()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_names_agree() {
        assert_eq!(number("kVisJobIdle"), Some(IDLE));
        assert_eq!(number("kVisJobHit"), Some(HIT));
        assert_eq!(number("kVisJobDie"), Some(DIE));
        assert_eq!(number("kVisJobAim"), Some(AIM));
        assert_eq!(name(30), Some("kVisJobRodNegative65Degree"));
        assert_eq!(name(31), None);
        assert_eq!(number("kVisJobChop"), None);
    }
}
