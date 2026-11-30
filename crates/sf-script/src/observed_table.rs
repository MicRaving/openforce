// SPDX-License-Identifier: GPL-3.0-or-later
//! GENERATED FILE - the observed-arity census for the script-API register.
//!
//! Regenerate from the repository root `Rust/` with:
//!
//! ```text
//!     cargo run -p sf-script --example observe_arity
//! ```
//!
//! The example walks every official `.lua` file, counts the arguments at each call
//! site of a register name, and writes this file together with
//! `evidence/script_api_arity.csv`. **Every count here is a lower bound**: a script
//! that passes two arguments proves the wrapper declares at least two parameters and
//! says nothing about a third, so no entry is `Arity::Known`. A name the corpus never
//! calls stays `Arity::Unknown`.

use crate::arity::Arity;

/// One entry per register declaration (757), in register order.
pub const OBSERVED_ENTRIES: usize = 757;
/// Declarations called at least once in the corpus.
pub const OBSERVED_WITH_SITES: usize = 258;
/// Declarations called at least once with an exact argument count.
pub const OBSERVED_WITH_EXACT_SITES: usize = 255;
/// Declarations the corpus never calls.
pub const OBSERVED_NEVER_CALLED: usize = 499;
/// Every call site seen, exact and inexact together.
pub const OBSERVED_TOTAL_SITES: u64 = 10435;
/// Sites whose argument count is exact.
pub const OBSERVED_EXACT_SITES: u64 = 10320;
/// Sites whose count is only a lower bound (a call or `arg`-derived last argument).
pub const OBSERVED_INEXACT_SITES: u64 = 115;

/// The exact counts over the whole corpus: argument count -> sites.
#[rustfmt::skip]
pub static COUNT_HISTOGRAM: [(u32, u64); 8] = [
    (0, 930),
    (1, 5350),
    (2, 153),
    (3, 142),
    (4, 19),
    (5, 3703),
    (6, 21),
    (8, 2),
];

/// One entry per register declaration, in register order: the observed lower
/// bound on its declared arity, or `Unknown` when the corpus never calls it.
#[rustfmt::skip]
pub static OBSERVED_ARITY: [Arity; 757] = [
    Arity::Observed { min: 1, max: 1, sites: 122 }, // AddAction
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetACBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetACBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetACCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetACCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetACEquip
    Arity::Unknown { checked_at_runtime: false }, // GetAction
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetActivity
    Arity::Observed { min: 2, max: 2, sites: 1 }, // GetAggroValue
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetAgiBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetAgiBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetAgiCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetAgiCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetAgiEquip
    Arity::Observed { min: 1, max: 1, sites: 2 }, // GetAlarmed
    Arity::Unknown { checked_at_runtime: false }, // GetAnimLength
    Arity::Unknown { checked_at_runtime: false }, // GetAnimLengthRemainder
    Arity::Unknown { checked_at_runtime: false }, // GetBuilding
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetCastSpeedBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetCastSpeedBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetCastSpeedCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetCastSpeedCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetCastSpeedEquip
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetChaBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetChaBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetChaCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetChaCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetChaEquip
    Arity::Unknown { checked_at_runtime: false }, // GetCurrentWayPoint
    Arity::Unknown { checked_at_runtime: false }, // GetDebugFlagBit
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetDexBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetDexBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetDexCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetDexCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetDexEquip
    Arity::Unknown { checked_at_runtime: false }, // GetDirection
    Arity::Observed { min: 2, max: 2, sites: 1 }, // GetEquipment
    Arity::Observed { min: 1, max: 1, sites: 2 }, // GetFaction
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetFightSpeedBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetFightSpeedBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetFightSpeedCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetFightSpeedCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetFightSpeedEquip
    Arity::Unknown { checked_at_runtime: false }, // GetGood
    Arity::Observed { min: 1, max: 1, sites: 2 }, // GetGroupLeader
    Arity::Unknown { checked_at_runtime: false }, // GetHateEntry
    Arity::Observed { min: 2, max: 2, sites: 1 }, // GetHateValue
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetHead
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetIntBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetIntBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetIntCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetIntCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetIntEquip
    Arity::Observed { min: 1, max: 3, sites: 4 }, // GetItem
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetJob
    Arity::Observed { min: 1, max: 1, sites: 2 }, // GetLevel
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetLifeAction
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetLifeBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetLifeBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetLifeCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetLifeEquip
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetManaAction
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetManaBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetManaBuff
    Arity::Observed { min: 1, max: 1, sites: 2 }, // GetManaCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetManaCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetManaEquip
    Arity::Unknown { checked_at_runtime: false }, // GetMaster
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetMaxAttackRange
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetMinAttackRange
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetNPCID
    Arity::Unknown { checked_at_runtime: false }, // GetPathBits
    Arity::Unknown { checked_at_runtime: false }, // GetPathDir
    Arity::Unknown { checked_at_runtime: false }, // GetPathWishDir
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetPathingMode
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResBlackMagicBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResBlackMagicBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResBlackMagicCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResBlackMagicCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResBlackMagicEquip
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResFireBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResFireBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResFireCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResFireCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResFireEquip
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResIceBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResIceBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResIceCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResIceCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResIceEquip
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResMindMagicBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResMindMagicBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResMindMagicCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetResMindMagicEquip
    Arity::Unknown { checked_at_runtime: false }, // GetSpellJobStartNode
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStaAction
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStaBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStaBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStaCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStaCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStaEquip
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStrBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStrBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStrCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStrCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetStrEquip
    Arity::Unknown { checked_at_runtime: false }, // GetTargetAction
    Arity::Observed { min: 1, max: 1, sites: 2 }, // GetTargetID
    Arity::Unknown { checked_at_runtime: false }, // GetTask
    Arity::Unknown { checked_at_runtime: false }, // GetToDoCount
    Arity::Unknown { checked_at_runtime: false }, // GetToDoCountRemainder
    Arity::Observed { min: 1, max: 1, sites: 2 }, // GetUnitID
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWalkMode
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWalkSpeedBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWalkSpeedBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWalkSpeedCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWalkSpeedEquip
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWalkToX
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWalkToY
    Arity::Observed { min: 2, max: 2, sites: 2 }, // GetWeaponStats
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWisBase
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWisBuff
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWisCurrent
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWisCurrentMax
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetWisEquip
    Arity::Unknown { checked_at_runtime: false }, // IsCivilian
    Arity::Observed { min: 1, max: 1, sites: 2 }, // IsDead
    Arity::Unknown { checked_at_runtime: false }, // IsDebugFlagSet
    Arity::Observed { min: 2, max: 2, sites: 7 }, // IsFlagSet
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsHero
    Arity::Observed { min: 2, max: 2, sites: 1 }, // IsJobFlagSet
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsMainChar
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsMerchant
    Arity::Unknown { checked_at_runtime: false }, // IsPatrolling
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsPet
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsUndead
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsWarrior
    Arity::Unknown { checked_at_runtime: false }, // SetActivity
    Arity::Unknown { checked_at_runtime: false }, // SetGroupLeader
    Arity::Unknown { checked_at_runtime: false }, // DialogSetTalker
    Arity::Unknown { checked_at_runtime: false }, // DialogStart
    Arity::Unknown { checked_at_runtime: false }, // DialogStop
    Arity::Unknown { checked_at_runtime: false }, // FreezeRotation
    Arity::Unknown { checked_at_runtime: false }, // GetDistance
    Arity::Observed { min: 3, max: 3, sites: 4 }, // GetEyeCenter
    Arity::Unknown { checked_at_runtime: false }, // GetMode
    Arity::Observed { min: 0, max: 3, sites: 8 }, // GetPosition
    Arity::Unknown { checked_at_runtime: false }, // GetRotationType
    Arity::Unknown { checked_at_runtime: false }, // IsFirstPerson
    Arity::Unknown { checked_at_runtime: false }, // IsFreezed
    Arity::Unknown { checked_at_runtime: false }, // IsStandard
    Arity::Unknown { checked_at_runtime: false }, // LogDump
    Arity::Observed { min: 3, max: 5, sites: 3540 }, // MotionSpline_AddSplinePoint
    Arity::Observed { min: 0, max: 0, sites: 1 }, // MotionSpline_AddSplinePointAtCamera
    Arity::Unknown { checked_at_runtime: false }, // MotionSpline_IgnorePoint
    Arity::Unknown { checked_at_runtime: false }, // MotionSpline_Load
    Arity::Observed { min: 0, max: 0, sites: 799 }, // MotionSpline_Reset
    Arity::Observed { min: 1, max: 1, sites: 799 }, // MotionSpline_SetBehaviour
    Arity::Observed { min: 1, max: 1, sites: 791 }, // MotionSpline_SetCorrection
    Arity::Observed { min: 1, max: 1, sites: 799 }, // MotionSpline_SetMovementLength
    Arity::Observed { min: 1, max: 1, sites: 795 }, // MotionSpline_SetSlowDown
    Arity::Unknown { checked_at_runtime: false }, // Restore
    Arity::Unknown { checked_at_runtime: false }, // ScriptAddDeploy
    Arity::Unknown { checked_at_runtime: false }, // ScriptAddLookAt
    Arity::Unknown { checked_at_runtime: false }, // ScriptAddLookAtRelative
    Arity::Unknown { checked_at_runtime: false }, // ScriptAddMoveTo
    Arity::Unknown { checked_at_runtime: false }, // ScriptAddMoveToRelative
    Arity::Unknown { checked_at_runtime: false }, // ScriptAddSpline
    Arity::Unknown { checked_at_runtime: false }, // ScriptAvatarIsDogFood
    Arity::Unknown { checked_at_runtime: false }, // ScriptDeactivateControllers
    Arity::Unknown { checked_at_runtime: false }, // ScriptReset
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineAddTargetLookAtOffset
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineCreateCutScene
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineCreateNpcCutScene
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineCursorGoto
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineCutSceneApproachingModifier
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineLookAtApproachingModifier
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineLookAtNpc
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineLookAtPosition
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineLookAtSpline
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineModifyCursorSpeed
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineModifyCursorSpeedModifier
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplinePause
    Arity::Unknown { checked_at_runtime: false }, // ScriptSplineSkipTime
    Arity::Unknown { checked_at_runtime: false }, // ScriptStart
    Arity::Unknown { checked_at_runtime: false }, // ScriptStop
    Arity::Unknown { checked_at_runtime: false }, // SetDistance
    Arity::Unknown { checked_at_runtime: false }, // SetGridPosition
    Arity::Unknown { checked_at_runtime: false }, // SetHeightInterpolate
    Arity::Observed { min: 3, max: 3, sites: 9 }, // SetOrientation
    Arity::Unknown { checked_at_runtime: false }, // SetRotation
    Arity::Unknown { checked_at_runtime: false }, // SetRotationType
    Arity::Observed { min: 2, max: 2, sites: 1 }, // SetScrollSpeed
    Arity::Unknown { checked_at_runtime: false }, // SetThirdPersonId
    Arity::Observed { min: 2, max: 2, sites: 1 }, // SetViewAngles
    Arity::Observed { min: 3, max: 3, sites: 8 }, // AddTimer
    Arity::Observed { min: 1, max: 1, sites: 8 }, // Assert
    Arity::Unknown { checked_at_runtime: false }, // Crash
    Arity::Observed { min: 1, max: 1, sites: 1 }, // FastHeroCast
    Arity::Observed { min: 0, max: 0, sites: 5 }, // GetAppMenu
    Arity::Observed { min: 0, max: 0, sites: 4 }, // GetAppSession
    Arity::Unknown { checked_at_runtime: false }, // GetAppSound
    Arity::Observed { min: 0, max: 0, sites: 4 }, // GetGameControl
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GiveMeGoods
    Arity::Observed { min: 1, max: 1, sites: 1 }, // MakeCallback
    Arity::Observed { min: 1, max: 1, sites: 8 }, // MakeCallbackConsole
    Arity::Unknown { checked_at_runtime: false }, // MakeCallbackInt
    Arity::Observed { min: 1, max: 1, sites: 3 }, // MakeCallbackNotify
    Arity::Unknown { checked_at_runtime: false }, // MakeCallbackSelectionChange
    Arity::Observed { min: 1, max: 1, sites: 2 }, // MakeCallbackShortcutNotify
    Arity::Unknown { checked_at_runtime: false }, // MoveCameraTo
    Arity::Observed { min: 8, max: 8, sites: 1 }, // SetAggroRects
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetBuildingFastBuildMode
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetBuildingTechTreeMode
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetFigureTechTreeMode
    Arity::Unknown { checked_at_runtime: false }, // SetFixedTime
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetGodMode
    Arity::Observed { min: 1, max: 1, sites: 2 }, // SetNoManaUsage
    Arity::Observed { min: 0, max: 0, sites: 7 }, // StartTimer
    Arity::Unknown { checked_at_runtime: false }, // TakeFigureControl
    Arity::Observed { min: 2, max: 2, sites: 1 }, // TeleportAvatar
    Arity::Observed { min: 1, max: 1, sites: 2 }, // Test_FigureVanish
    Arity::Observed { min: 4, max: 4, sites: 3 }, // Test_PlaceRTSUnit
    Arity::Observed { min: 4, max: 4, sites: 4 }, // Test_SpawnUnit
    Arity::Unknown { checked_at_runtime: false }, // GetAlliance
    Arity::Unknown { checked_at_runtime: false }, // GetBuildingList
    Arity::Unknown { checked_at_runtime: false }, // GetCivilianCount
    Arity::Unknown { checked_at_runtime: false }, // GetCrc32
    Arity::Unknown { checked_at_runtime: false }, // GetFoodRemainder
    Arity::Unknown { checked_at_runtime: false }, // GetGdPlayerFromGlobalPlayer
    Arity::Unknown { checked_at_runtime: false }, // GetGlobalPlayer
    Arity::Unknown { checked_at_runtime: false }, // GetGoodAmount
    Arity::Unknown { checked_at_runtime: false }, // GetGoodAmountTotal
    Arity::Unknown { checked_at_runtime: false }, // GetGroup
    Arity::Unknown { checked_at_runtime: false }, // GetHeroArrayPos
    Arity::Unknown { checked_at_runtime: false }, // GetHeroFigure
    Arity::Unknown { checked_at_runtime: false }, // GetHeroName
    Arity::Unknown { checked_at_runtime: false }, // GetMainCharFigure
    Arity::Unknown { checked_at_runtime: false }, // GetMainCharName
    Arity::Unknown { checked_at_runtime: false }, // GetMonumentList
    Arity::Unknown { checked_at_runtime: false }, // GetRunePowerCurrent
    Arity::Unknown { checked_at_runtime: false }, // GetRunePowerCurrentPercent
    Arity::Unknown { checked_at_runtime: false }, // GetRunePowerMax
    Arity::Unknown { checked_at_runtime: false }, // GetRunePowerMaxPercent
    Arity::Unknown { checked_at_runtime: false }, // GetSwarmSize
    Arity::Unknown { checked_at_runtime: false }, // GetUnitLimitLevel
    Arity::Unknown { checked_at_runtime: false }, // GetUnitProductionBuildingCount
    Arity::Unknown { checked_at_runtime: false }, // GetUse
    Arity::Unknown { checked_at_runtime: false }, // GetWarriorCount
    Arity::Unknown { checked_at_runtime: false }, // GroupAddFigure
    Arity::Unknown { checked_at_runtime: false }, // GroupDeleteFigure
    Arity::Unknown { checked_at_runtime: false }, // GroupGetVector
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetAStarPtr
    Arity::Unknown { checked_at_runtime: false }, // GetBaseRandomInit
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetBuildingPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetBuildingToolBoxPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetEffectPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetFigureJobsPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetFigurePtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetFigureToolBoxPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetInfluenceMapPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetObjectPtr
    Arity::Unknown { checked_at_runtime: false }, // GetObjectToolBoxPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetPlayerPtr
    Arity::Observed { min: 0, max: 0, sites: 1 }, // GetSetupPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetSpellPtr
    Arity::Unknown { checked_at_runtime: false }, // GetVisibilityPtr
    Arity::Observed { min: 0, max: 0, sites: 5 }, // GetWorldPtr
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetWorldToolBoxPtr
    Arity::Unknown { checked_at_runtime: false }, // SetWorldDebugMode
    Arity::Unknown { checked_at_runtime: false }, // GamespyConClient
    Arity::Unknown { checked_at_runtime: false }, // GamespyConHostInit
    Arity::Unknown { checked_at_runtime: false }, // GamespyConHostStartGame
    Arity::Unknown { checked_at_runtime: false }, // GamespyConTest
    Arity::Unknown { checked_at_runtime: false }, // GetUiMain
    Arity::Unknown { checked_at_runtime: false }, // LANConClient
    Arity::Unknown { checked_at_runtime: false }, // LANConHostInit
    Arity::Unknown { checked_at_runtime: false }, // LANConHostStartGame
    Arity::Unknown { checked_at_runtime: false }, // LANConImportFigureTemplate
    Arity::Unknown { checked_at_runtime: false }, // LANConLoadAvatar
    Arity::Unknown { checked_at_runtime: false }, // LANConRequestAvatar
    Arity::Unknown { checked_at_runtime: false }, // LANConSaveAvatar
    Arity::Observed { min: 0, max: 0, sites: 4 }, // ScreenShot
    Arity::Unknown { checked_at_runtime: false }, // SetFPSMode
    Arity::Unknown { checked_at_runtime: false }, // SetResolution
    Arity::Unknown { checked_at_runtime: false }, // StopGame
    Arity::Unknown { checked_at_runtime: false }, // ToggleFullscreen
    Arity::Observed { min: 1, max: 1, sites: 2 }, // ElementBillboard
    Arity::Observed { min: 1, max: 1, sites: 4 }, // ElementDecal
    Arity::Observed { min: 0, max: 0, sites: 1 }, // ElementLight
    Arity::Observed { min: 1, max: 1, sites: 12 }, // ElementMesh
    Arity::Observed { min: 1, max: 1, sites: 2 }, // ElementPointShadow
    Arity::Observed { min: 1, max: 1, sites: 1 }, // ElementSkin
    Arity::Observed { min: 1, max: 1, sites: 2 }, // ElementSkinAnimated
    Arity::Observed { min: 1, max: 1, sites: 9 }, // ElementSubObject
    Arity::Unknown { checked_at_runtime: false }, // GetMasterFadeDistance
    Arity::Unknown { checked_at_runtime: false }, // GetRenderDistance
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetAdditionalSkinsNeeded
    Arity::Unknown { checked_at_runtime: false }, // SetAndUseFadeDistance
    Arity::Unknown { checked_at_runtime: false }, // SetAndUseMasterFadeDistance
    Arity::Observed { min: 1, max: 1, sites: 3 }, // SetReferenceScale
    Arity::Observed { min: 1, max: 1, sites: 5 }, // SetSelectSize
    Arity::Unknown { checked_at_runtime: false }, // UseMasterFadeDistance
    Arity::Unknown { checked_at_runtime: false }, // GetBlockValue
    Arity::Unknown { checked_at_runtime: false }, // GetFlagBlocked
    Arity::Unknown { checked_at_runtime: false }, // GetFlagBuilding
    Arity::Unknown { checked_at_runtime: false }, // GetFlagBuildingField
    Arity::Unknown { checked_at_runtime: false }, // GetFlagCheck
    Arity::Unknown { checked_at_runtime: false }, // GetFlagFigure
    Arity::Unknown { checked_at_runtime: false }, // GetFlagObject
    Arity::Unknown { checked_at_runtime: false }, // GetFlagShore
    Arity::Unknown { checked_at_runtime: false }, // GetFlagWater
    Arity::Unknown { checked_at_runtime: false }, // GetFlagWork
    Arity::Unknown { checked_at_runtime: false }, // GetHeight
    Arity::Unknown { checked_at_runtime: false }, // GetSector
    Arity::Unknown { checked_at_runtime: false }, // GetWorldChangeCount
    Arity::Observed { min: 0, max: 0, sites: 3 }, // GetWorldName
    Arity::Unknown { checked_at_runtime: false }, // GetWorldSize
    Arity::Observed { min: 1, max: 1, sites: 1 }, // GetAngle
    Arity::Observed { min: 1, max: 1, sites: 3 }, // GetBuildUp
    Arity::Observed { min: 1, max: 1, sites: 3 }, // GetLifeCurrent
    Arity::Unknown { checked_at_runtime: false }, // GetLifeMax
    Arity::Observed { min: 0, max: 0, sites: 3 }, // GetMaxUsed
    Arity::Observed { min: 1, max: 1, sites: 2 }, // GetOwner
    Arity::Observed { min: 1, max: 1, sites: 4 }, // GetRace
    Arity::Observed { min: 1, max: 2, sites: 4 }, // GetType
    Arity::Observed { min: 1, max: 1, sites: 3 }, // InUse
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsActive
    Arity::Observed { min: 1, max: 1, sites: 5 }, // IsAlive
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsBuildUp
    Arity::Observed { min: 0, max: 0, sites: 4 }, // GetCurrentStep
    Arity::Unknown { checked_at_runtime: false }, // GetGdController
    Arity::Observed { min: 0, max: 0, sites: 2 }, // GetGdMain
    Arity::Observed { min: 0, max: 0, sites: 1 }, // GetGdsMain
    Arity::Observed { min: 0, max: 0, sites: 1 }, // GetStepsPerSecond
    Arity::Unknown { checked_at_runtime: false }, // ModulateTimeMultiplier
    Arity::Unknown { checked_at_runtime: false }, // SetMovieFF
    Arity::Unknown { checked_at_runtime: false }, // SetMovieRunToStep
    Arity::Observed { min: 1, max: 1, sites: 3 }, // SetPauseMode
    Arity::Observed { min: 1, max: 1, sites: 4 }, // SetTimeMultiplier
    Arity::Unknown { checked_at_runtime: false }, // GetDataPacket
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsBerryBushObject
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsIronObject
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsManaHerbObject
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsManaSpringObject
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsMithrilObject
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsMonumentObject
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsStoneObject
    Arity::Observed { min: 1, max: 1, sites: 1 }, // IsTreeObject
    Arity::Unknown { checked_at_runtime: false }, // GetBool
    Arity::Unknown { checked_at_runtime: false }, // GetFloat
    Arity::Unknown { checked_at_runtime: false }, // GetInt
    Arity::Unknown { checked_at_runtime: false }, // GetString
    Arity::Unknown { checked_at_runtime: false }, // Remove
    Arity::Unknown { checked_at_runtime: false }, // SetBool
    Arity::Unknown { checked_at_runtime: false }, // SetFloat
    Arity::Unknown { checked_at_runtime: false }, // SetInt
    Arity::Unknown { checked_at_runtime: false }, // SetString
    Arity::Unknown { checked_at_runtime: false }, // CreateSampleAtmo
    Arity::Unknown { checked_at_runtime: false }, // EnableSfx
    Arity::Unknown { checked_at_runtime: false }, // GetPlayingSampleCount3D
    Arity::Observed { min: 0, max: 0, sites: 23 }, // GetTime
    Arity::Unknown { checked_at_runtime: false }, // Pause
    Arity::Unknown { checked_at_runtime: false }, // PausePlayingStreams
    Arity::Unknown { checked_at_runtime: false }, // SetGlobalVolumes
    Arity::Unknown { checked_at_runtime: false }, // GetCoord
    Arity::Observed { min: 0, max: 0, sites: 5 }, // GetLength
    Arity::Unknown { checked_at_runtime: false }, // GetStartStep
    Arity::Unknown { checked_at_runtime: false }, // GetTargetObject
    Arity::Unknown { checked_at_runtime: false }, // GetTargetType
    Arity::Unknown { checked_at_runtime: false }, // GetXData
    Arity::Observed { min: 1, max: 1, sites: 14 }, // AddUnit
    Arity::Unknown { checked_at_runtime: false }, // ChangeFaction
    Arity::Observed { min: 2, max: 2, sites: 1 }, // HasSpellOnIt
    Arity::Unknown { checked_at_runtime: false }, // IsMelee
    Arity::Unknown { checked_at_runtime: false }, // TransformFigure
    Arity::Observed { min: 1, max: 1, sites: 6 }, // SetCaption
    Arity::Observed { min: 1, max: 1, sites: 4 }, // SetEnabled
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetFont
    Arity::Unknown { checked_at_runtime: false }, // SetRelPosition
    Arity::Observed { min: 1, max: 1, sites: 2 }, // SetVisible
    Arity::Observed { min: 5, max: 5, sites: 240 }, // AttachSound
    Arity::Observed { min: 2, max: 2, sites: 120 }, // AttachTexture
    Arity::Unknown { checked_at_runtime: false }, // Report
    Arity::Observed { min: 0, max: 0, sites: 1 }, // Reset
    Arity::Unknown { checked_at_runtime: false }, // GetEnemies
    Arity::Unknown { checked_at_runtime: false }, // GetEnemiesInterpolated
    Arity::Unknown { checked_at_runtime: false }, // GetForTile
    Arity::Unknown { checked_at_runtime: false }, // GetInterpolated
    Arity::Unknown { checked_at_runtime: false }, // GetSourceObject
    Arity::Unknown { checked_at_runtime: false }, // GetSourceType
    Arity::Unknown { checked_at_runtime: false }, // GetSpellID
    Arity::Unknown { checked_at_runtime: false }, // GetSpellLine
    Arity::Observed { min: 3, max: 3, sites: 3 }, // GetFigure
    Arity::Observed { min: 2, max: 3, sites: 6 }, // GetObject
    Arity::Unknown { checked_at_runtime: false }, // GetObjectType
    Arity::Observed { min: 4, max: 6, sites: 29 }, // SetColor
    Arity::Observed { min: 5, max: 5, sites: 16 }, // SetLayer
    Arity::Observed { min: 3, max: 3, sites: 8 }, // SetWaves
    Arity::Unknown { checked_at_runtime: false }, // AdjustOrientation
    Arity::Unknown { checked_at_runtime: false }, // AdjustPosition
    Arity::Unknown { checked_at_runtime: false }, // SetLodSize
    Arity::Unknown { checked_at_runtime: false }, // Owner
    Arity::Observed { min: 1, max: 1, sites: 9 }, // SetHint
    Arity::Observed { min: 1, max: 1, sites: 3 }, // SetTag
    Arity::Observed { min: 1, max: 3, sites: 7 }, // AddControl
    Arity::Observed { min: 1, max: 1, sites: 9 }, // ControlByName
    Arity::Observed { min: 0, max: 0, sites: 1 }, // Visible
    Arity::Observed { min: 0, max: 0, sites: 1 }, // IsPlaying
    Arity::Unknown { checked_at_runtime: false }, // SetSpeechVolume
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetVolume
    Arity::Unknown { checked_at_runtime: false }, // Reinit
    Arity::Unknown { checked_at_runtime: false }, // RereadConfig
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetMasterVolume
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetUpdateTimer
    Arity::Unknown { checked_at_runtime: false }, // SendCmdActivateUpgrade
    Arity::Unknown { checked_at_runtime: false }, // SendCmdSortInventory
    Arity::Unknown { checked_at_runtime: false }, // IsVisible
    Arity::Unknown { checked_at_runtime: false }, // VisCheck
    Arity::Unknown { checked_at_runtime: false }, // GetInstalledModCount
    Arity::Unknown { checked_at_runtime: false }, // GetInstalledModDirectory
    Arity::Unknown { checked_at_runtime: false }, // SetParallelLight
    Arity::Observed { min: 8, max: 8, sites: 1 }, // SetSphericalLight
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetBone
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetBoneSource
    Arity::Unknown { checked_at_runtime: false }, // Unload
    Arity::Observed { min: 0, max: 0, sites: 2 }, // delete
    Arity::Unknown { checked_at_runtime: false }, // CrushBuilding
    Arity::Unknown { checked_at_runtime: false }, // NoManaCheck
    Arity::Unknown { checked_at_runtime: false }, // GetSaveGameInfo
    Arity::Unknown { checked_at_runtime: false }, // SetMovieParams
    Arity::Observed { min: 0, max: 0, sites: 18 }, // CMbStr
    Arity::Observed { min: 1, max: 1, sites: 4 }, // Brightness
    Arity::Observed { min: 3, max: 3, sites: 2 }, // AddBlending
    Arity::Unknown { checked_at_runtime: false }, // Preload
    Arity::Observed { min: 0, max: 0, sites: 1 }, // RecalculateData
    Arity::Observed { min: 1, max: 1, sites: 2 }, // SetSize
    Arity::Observed { min: 2, max: 2, sites: 5 }, // SetFog
    Arity::Observed { min: 1, max: 1, sites: 2 }, // AddAttachments
    Arity::Observed { min: 2, max: 4, sites: 4 }, // AddSound
    Arity::Observed { min: 1, max: 1, sites: 3 }, // SetIllumination
    Arity::Observed { min: 3, max: 5, sites: 6 }, // AddObject
    Arity::Observed { min: 1, max: 1, sites: 1 }, // SetPosition
    Arity::Unknown { checked_at_runtime: false }, // using
    Arity::Observed { min: 1, max: 1, sites: 491 }, // type
    Arity::Observed { min: 2, max: 2, sites: 4 }, // foreach
    Arity::Unknown { checked_at_runtime: false }, // class
    Arity::Unknown { checked_at_runtime: false }, // instance
    Arity::Unknown { checked_at_runtime: false }, // base
    Arity::Unknown { checked_at_runtime: false }, // cast
    Arity::Unknown { checked_at_runtime: false }, // takeownership
    Arity::Observed { min: 1, max: 1, sites: 16 }, // Log
    Arity::Unknown { checked_at_runtime: false }, // Nice
    Arity::Unknown { checked_at_runtime: false }, // AddBuilding
    Arity::Unknown { checked_at_runtime: false }, // Done
    Arity::Unknown { checked_at_runtime: false }, // GetX
    Arity::Unknown { checked_at_runtime: false }, // GetY
    Arity::Unknown { checked_at_runtime: false }, // Add
    Arity::Unknown { checked_at_runtime: false }, // Show
    Arity::Unknown { checked_at_runtime: false }, // GetResMindMagicCurrentMax
    Arity::Unknown { checked_at_runtime: false }, // GetWalkSpeedCurrentMax
    Arity::Unknown { checked_at_runtime: false }, // Get
    Arity::Unknown { checked_at_runtime: false }, // new
    Arity::Unknown { checked_at_runtime: false }, // IsSpell
    Arity::Unknown { checked_at_runtime: false }, // IsUsed
    Arity::Unknown { checked_at_runtime: false }, // ClearAll
    Arity::Unknown { checked_at_runtime: false }, // ClearAngle
    Arity::Unknown { checked_at_runtime: false }, // FogCorrection
    Arity::Unknown { checked_at_runtime: false }, // Next
    Arity::Unknown { checked_at_runtime: false }, // Refresh
    Arity::Unknown { checked_at_runtime: false }, // SaveAngle
    Arity::Unknown { checked_at_runtime: false }, // SetAngle
    Arity::Unknown { checked_at_runtime: false }, // SetHour
    Arity::Unknown { checked_at_runtime: false }, // SetLinearity
    Arity::Unknown { checked_at_runtime: false }, // SetNow
    Arity::Unknown { checked_at_runtime: false }, // TimeLock
    Arity::Unknown { checked_at_runtime: false }, // WeatherActivate
    Arity::Unknown { checked_at_runtime: false }, // WeatherCloudLayer
    Arity::Unknown { checked_at_runtime: false }, // WeatherMaxGet
    Arity::Unknown { checked_at_runtime: false }, // WeatherNameGet
    Arity::Unknown { checked_at_runtime: false }, // WeatherNameSet
    Arity::Unknown { checked_at_runtime: false }, // Hold
    Arity::Unknown { checked_at_runtime: false }, // HighestCategoryMode
    Arity::Observed { min: 1, max: 1, sites: 8 }, // LoadConfig
    Arity::Unknown { checked_at_runtime: false }, // SaveConfig
    Arity::Unknown { checked_at_runtime: false }, // SetLuaMode
    Arity::Unknown { checked_at_runtime: false }, // SetWorldMode
    Arity::Unknown { checked_at_runtime: false }, // ToggleCategoryMode
    Arity::Unknown { checked_at_runtime: false }, // ToggleColorMode
    Arity::Unknown { checked_at_runtime: false }, // ToggleDotMode
    Arity::Unknown { checked_at_runtime: false }, // ToggleHexadecimal
    Arity::Unknown { checked_at_runtime: false }, // ToggleValueMode
    Arity::Unknown { checked_at_runtime: false }, // DumpFrustum
    Arity::Unknown { checked_at_runtime: false }, // FlatShades
    Arity::Unknown { checked_at_runtime: false }, // FreezeObjectCameraOff
    Arity::Unknown { checked_at_runtime: false }, // FreezeObjectCameraOn
    Arity::Unknown { checked_at_runtime: false }, // GetAdorn
    Arity::Unknown { checked_at_runtime: false }, // GetAtmosphere
    Arity::Unknown { checked_at_runtime: false }, // GetCamera
    Arity::Unknown { checked_at_runtime: false }, // GetDebugInfo
    Arity::Unknown { checked_at_runtime: false }, // GetDrwEffects
    Arity::Unknown { checked_at_runtime: false }, // GetFlatShades
    Arity::Unknown { checked_at_runtime: false }, // GetIllumination
    Arity::Unknown { checked_at_runtime: false }, // GetLake
    Arity::Unknown { checked_at_runtime: false }, // GetObjectLibrary
    Arity::Unknown { checked_at_runtime: false }, // GetOcean
    Arity::Unknown { checked_at_runtime: false }, // GetRender
    Arity::Unknown { checked_at_runtime: false }, // GetSky
    Arity::Unknown { checked_at_runtime: false }, // GetTerrain
    Arity::Unknown { checked_at_runtime: false }, // GetUnexplored
    Arity::Unknown { checked_at_runtime: false }, // Mode_DrawElementOff
    Arity::Unknown { checked_at_runtime: false }, // Mode_DrawElementOn
    Arity::Unknown { checked_at_runtime: false }, // Mode_IsShowDebug
    Arity::Unknown { checked_at_runtime: false }, // Mode_ShowDebugOff
    Arity::Unknown { checked_at_runtime: false }, // Mode_ShowDebugOn
    Arity::Unknown { checked_at_runtime: false }, // Mode_ToggleDebug
    Arity::Unknown { checked_at_runtime: false }, // ScreenToGrid
    Arity::Unknown { checked_at_runtime: false }, // SetLANMode
    Arity::Unknown { checked_at_runtime: false }, // SetShadowType
    Arity::Unknown { checked_at_runtime: false }, // EffectsPlace
    Arity::Observed { min: 1, max: 1, sites: 1281 }, // SetEffect
    Arity::Unknown { checked_at_runtime: false }, // FishListClear
    Arity::Unknown { checked_at_runtime: false }, // FishListRebuild
    Arity::Unknown { checked_at_runtime: false }, // ProcessWorldChange
    Arity::Unknown { checked_at_runtime: false }, // BuildingHeight
    Arity::Unknown { checked_at_runtime: false }, // BuildingShadow
    Arity::Unknown { checked_at_runtime: false }, // BumpContrast
    Arity::Unknown { checked_at_runtime: false }, // Set32Bit
    Arity::Unknown { checked_at_runtime: false }, // SetLinesPerFrame
    Arity::Unknown { checked_at_runtime: false }, // ShadowBlur
    Arity::Unknown { checked_at_runtime: false }, // SkyColor
    Arity::Unknown { checked_at_runtime: false }, // SunAngle
    Arity::Unknown { checked_at_runtime: false }, // SunColor
    Arity::Unknown { checked_at_runtime: false }, // SunSkyRatio
    Arity::Unknown { checked_at_runtime: false }, // UpdateInc
    Arity::Unknown { checked_at_runtime: false }, // Dump
    Arity::Unknown { checked_at_runtime: false }, // SetFogFar
    Arity::Unknown { checked_at_runtime: false }, // SetLevel
    Arity::Unknown { checked_at_runtime: false }, // EnableFog
    Arity::Unknown { checked_at_runtime: false }, // NullRender
    Arity::Unknown { checked_at_runtime: false }, // SetFogColor
    Arity::Unknown { checked_at_runtime: false }, // SetFogDensity
    Arity::Unknown { checked_at_runtime: false }, // SetFogShift
    Arity::Unknown { checked_at_runtime: false }, // SetSkyFog
    Arity::Unknown { checked_at_runtime: false }, // Textures
    Arity::Unknown { checked_at_runtime: false }, // CreateClouds
    Arity::Unknown { checked_at_runtime: false }, // CreateStars
    Arity::Unknown { checked_at_runtime: false }, // GetColor
    Arity::Unknown { checked_at_runtime: false }, // LensflaresAdd
    Arity::Unknown { checked_at_runtime: false }, // LensflaresClear
    Arity::Unknown { checked_at_runtime: false }, // SetBlend
    Arity::Unknown { checked_at_runtime: false }, // SetLayerBlend
    Arity::Unknown { checked_at_runtime: false }, // SetRenderMode
    Arity::Unknown { checked_at_runtime: false }, // SetSunAngle
    Arity::Unknown { checked_at_runtime: false }, // SetSunCamera
    Arity::Unknown { checked_at_runtime: false }, // SetWind
    Arity::Unknown { checked_at_runtime: false }, // GetDetailArea
    Arity::Unknown { checked_at_runtime: false }, // GetLightmap
    Arity::Unknown { checked_at_runtime: false }, // GetMinimumResolution
    Arity::Unknown { checked_at_runtime: false }, // GetQuality
    Arity::Unknown { checked_at_runtime: false }, // GetTriangleCount
    Arity::Unknown { checked_at_runtime: false }, // GetVertexCount
    Arity::Unknown { checked_at_runtime: false }, // Mode_DetailCenterOff
    Arity::Unknown { checked_at_runtime: false }, // Mode_DetailCenterOn
    Arity::Unknown { checked_at_runtime: false }, // Mode_DetailMapsOff
    Arity::Unknown { checked_at_runtime: false }, // Mode_DetailMapsOn
    Arity::Unknown { checked_at_runtime: false }, // Mode_FreezeTesselationOff
    Arity::Unknown { checked_at_runtime: false }, // Mode_FreezeTesselationOn
    Arity::Unknown { checked_at_runtime: false }, // Mode_IsDetailCenter
    Arity::Unknown { checked_at_runtime: false }, // Mode_IsDetailMaps
    Arity::Unknown { checked_at_runtime: false }, // Mode_IsFreezeTesselation
    Arity::Unknown { checked_at_runtime: false }, // Mode_IsOverlay
    Arity::Unknown { checked_at_runtime: false }, // Mode_IsWorldDetailMap
    Arity::Unknown { checked_at_runtime: false }, // Mode_OverlayOff
    Arity::Unknown { checked_at_runtime: false }, // Mode_OverlayOn
    Arity::Unknown { checked_at_runtime: false }, // Mode_WorldDetailMapOff
    Arity::Unknown { checked_at_runtime: false }, // Mode_WorldDetailMapOn
    Arity::Unknown { checked_at_runtime: false }, // SetDetailTextureMix
    Arity::Unknown { checked_at_runtime: false }, // SetMinimumResolution
    Arity::Unknown { checked_at_runtime: false }, // SetMipMapLodBias
    Arity::Unknown { checked_at_runtime: false }, // SetQuality
    Arity::Unknown { checked_at_runtime: false }, // SetWireframe
    Arity::Unknown { checked_at_runtime: false }, // SetWorldDetailScale
    Arity::Unknown { checked_at_runtime: false }, // SwitchWireframe
    Arity::Unknown { checked_at_runtime: false }, // Enable
    Arity::Observed { min: 2, max: 2, sites: 2 }, // DrwMeshChangeRenderMode
    Arity::Unknown { checked_at_runtime: false }, // DrwSetBuildingEffectMask
    Arity::Observed { min: 1, max: 1, sites: 1 }, // DrwSetEffectPower
    Arity::Unknown { checked_at_runtime: false }, // CastShadow
    Arity::Unknown { checked_at_runtime: false }, // GetBoundingRadius
    Arity::Unknown { checked_at_runtime: false }, // SetAmbientLight
    Arity::Unknown { checked_at_runtime: false }, // SetDirectedLightColor
    Arity::Unknown { checked_at_runtime: false }, // SetAnimationName
    Arity::Unknown { checked_at_runtime: false }, // SetWalkCycleDistance
    Arity::Unknown { checked_at_runtime: false }, // SetRange
    Arity::Unknown { checked_at_runtime: false }, // SetAxisAndAngles
    Arity::Unknown { checked_at_runtime: false }, // SetDirection
    Arity::Unknown { checked_at_runtime: false }, // SetSoundInfos
    Arity::Unknown { checked_at_runtime: false }, // SetSoundOffset
    Arity::Unknown { checked_at_runtime: false }, // AddValue
    Arity::Unknown { checked_at_runtime: false }, // SetEnd
    Arity::Unknown { checked_at_runtime: false }, // SetStart
    Arity::Unknown { checked_at_runtime: false }, // GetFTrail
    Arity::Unknown { checked_at_runtime: false }, // GetPath
    Arity::Unknown { checked_at_runtime: false }, // GetRDelta
    Arity::Unknown { checked_at_runtime: false }, // GetRandomModifier
    Arity::Unknown { checked_at_runtime: false }, // GetRange
    Arity::Unknown { checked_at_runtime: false }, // GetStart
    Arity::Unknown { checked_at_runtime: false }, // GetTrail
    Arity::Unknown { checked_at_runtime: false }, // SetPath
    Arity::Unknown { checked_at_runtime: false }, // SetRangeAndModes
    Arity::Unknown { checked_at_runtime: false }, // SetTrailConstant
    Arity::Unknown { checked_at_runtime: false }, // SetTrailVariable
    Arity::Unknown { checked_at_runtime: false }, // AddMovie
    Arity::Unknown { checked_at_runtime: false }, // AddNewMovie
    Arity::Unknown { checked_at_runtime: false }, // AddAnimation
    Arity::Unknown { checked_at_runtime: false }, // AddPath
    Arity::Unknown { checked_at_runtime: false }, // AddRotation
    Arity::Unknown { checked_at_runtime: false }, // AddScale
    Arity::Unknown { checked_at_runtime: false }, // AddTrail
    Arity::Unknown { checked_at_runtime: false }, // AddTranslation
    Arity::Unknown { checked_at_runtime: false }, // EffectChoose
    Arity::Unknown { checked_at_runtime: false }, // ChangeTypeToBuildingDecal
    Arity::Unknown { checked_at_runtime: false }, // SetSkinScale
    Arity::Unknown { checked_at_runtime: false }, // AddNewBuilding
    Arity::Unknown { checked_at_runtime: false }, // AddNewEffect
    Arity::Unknown { checked_at_runtime: false }, // AddNewEquipment
    Arity::Unknown { checked_at_runtime: false }, // AddNewFigure
    Arity::Unknown { checked_at_runtime: false }, // AddNewMonument
    Arity::Unknown { checked_at_runtime: false }, // AddNewObject
    Arity::Unknown { checked_at_runtime: false }, // CreateNewEffect
    Arity::Unknown { checked_at_runtime: false }, // CreateNewEquipment
    Arity::Unknown { checked_at_runtime: false }, // CreateNewFigure
    Arity::Unknown { checked_at_runtime: false }, // CreateNewObject
    Arity::Unknown { checked_at_runtime: false }, // GetBlendingLibrary
    Arity::Unknown { checked_at_runtime: false }, // GetPower
    Arity::Unknown { checked_at_runtime: false }, // GetSoundLibrary
    Arity::Unknown { checked_at_runtime: false }, // Init
    Arity::Unknown { checked_at_runtime: false }, // MakeLibIndex
    Arity::Unknown { checked_at_runtime: false }, // EffectAnimation
    Arity::Unknown { checked_at_runtime: false }, // EffectColor
    Arity::Unknown { checked_at_runtime: false }, // EffectGlobalTrail
    Arity::Unknown { checked_at_runtime: false }, // EffectParticleNumbers
    Arity::Unknown { checked_at_runtime: false }, // EffectTargetColor
    Arity::Unknown { checked_at_runtime: false }, // SetGlobalTrailTime
    Arity::Unknown { checked_at_runtime: false }, // SetNumberOfParticles
    Arity::Unknown { checked_at_runtime: false }, // Apply
    Arity::Unknown { checked_at_runtime: false }, // Prepare
    Arity::Observed { min: 0, max: 0, sites: 3 }, // DrwClear
    Arity::Observed { min: 4, max: 4, sites: 1 }, // DrwSetPlayerColor
    Arity::Observed { min: 1, max: 1, sites: 8 }, // DrwSetTestJob
    Arity::Observed { min: 2, max: 2, sites: 1 }, // DrwUnitAttachmentsAdd
    Arity::Observed { min: 0, max: 0, sites: 1 }, // DrwUnitAttachmentsClear
    Arity::Unknown { checked_at_runtime: false }, // Clone
    Arity::Unknown { checked_at_runtime: false }, // SetNegated
    Arity::Unknown { checked_at_runtime: false }, // ToggleNegated
    Arity::Unknown { checked_at_runtime: false }, // CreateStateMachine
    Arity::Unknown { checked_at_runtime: false }, // DumpQuestBook
    Arity::Unknown { checked_at_runtime: false }, // DumpVars
    Arity::Unknown { checked_at_runtime: false }, // GetStateMachine
    Arity::Unknown { checked_at_runtime: false }, // SetQuestState
    Arity::Unknown { checked_at_runtime: false }, // SetVariableInt
    Arity::Unknown { checked_at_runtime: false }, // SetVariableString
    Arity::Unknown { checked_at_runtime: false }, // UnwatchNpc
    Arity::Unknown { checked_at_runtime: false }, // UnwatchVar
    Arity::Unknown { checked_at_runtime: false }, // WatchNpc
    Arity::Unknown { checked_at_runtime: false }, // WatchVar
    Arity::Unknown { checked_at_runtime: false }, // SetUpdateInterval
    Arity::Observed { min: 1, max: 1, sites: 19 }, // CreateState
    Arity::Unknown { checked_at_runtime: false }, // GetId
    Arity::Unknown { checked_at_runtime: false }, // GetName
    Arity::Unknown { checked_at_runtime: false }, // GetNpcId
    Arity::Unknown { checked_at_runtime: false }, // GetPlatform
    Arity::Unknown { checked_at_runtime: false }, // CreateTransition
    Arity::Unknown { checked_at_runtime: false }, // CreateTransitionFromString
    Arity::Unknown { checked_at_runtime: false }, // CreateTransitionFromTemplate
    Arity::Unknown { checked_at_runtime: false }, // RemoveTransition
    Arity::Unknown { checked_at_runtime: false }, // AddAnswer
    Arity::Unknown { checked_at_runtime: false }, // SetMessage
    Arity::Unknown { checked_at_runtime: false }, // AddCondition
    Arity::Unknown { checked_at_runtime: false }, // DoAlignment
    Arity::Unknown { checked_at_runtime: false }, // SetName
    Arity::Unknown { checked_at_runtime: false }, // Tag
    Arity::Unknown { checked_at_runtime: false }, // SetAllowAllUnchecked
    Arity::Unknown { checked_at_runtime: false }, // SetChecked
    Arity::Unknown { checked_at_runtime: false }, // SetGroupIndex
    Arity::Unknown { checked_at_runtime: false }, // AddTransparentRange
    Arity::Unknown { checked_at_runtime: false }, // BringToFront
    Arity::Unknown { checked_at_runtime: false }, // Hide
    Arity::Unknown { checked_at_runtime: false }, // ModalResult
    Arity::Unknown { checked_at_runtime: false }, // SendToBack
    Arity::Unknown { checked_at_runtime: false }, // SetAllVisible
    Arity::Unknown { checked_at_runtime: false }, // SetCanGetFocus
    Arity::Unknown { checked_at_runtime: false }, // SetEventIgnore
    Arity::Unknown { checked_at_runtime: false }, // SetFadeInTime
    Arity::Unknown { checked_at_runtime: false }, // SetFocus
    Arity::Unknown { checked_at_runtime: false }, // SetHandleIfTransparent
    Arity::Unknown { checked_at_runtime: false }, // SetInterval
    Arity::Unknown { checked_at_runtime: false }, // SetModalEscape
    Arity::Unknown { checked_at_runtime: false }, // SetModalEvent
    Arity::Unknown { checked_at_runtime: false }, // ShowModal
    Arity::Unknown { checked_at_runtime: false }, // SetMaxLength
    Arity::Unknown { checked_at_runtime: false }, // SetText
    Arity::Unknown { checked_at_runtime: false }, // SetAllowAllUp
    Arity::Unknown { checked_at_runtime: false }, // SetDown
    Arity::Unknown { checked_at_runtime: false }, // SetGfx
    Arity::Unknown { checked_at_runtime: false }, // SetAutoSize
    Arity::Unknown { checked_at_runtime: false }, // SetScaleDim
    Arity::Unknown { checked_at_runtime: false }, // SetScalePos
    Arity::Unknown { checked_at_runtime: false }, // SetWordWrap
    Arity::Unknown { checked_at_runtime: false }, // Items
    Arity::Unknown { checked_at_runtime: false }, // ActiveContainer
    Arity::Unknown { checked_at_runtime: false }, // ActiveControl
    Arity::Unknown { checked_at_runtime: false }, // AddGlobalShortcut
    Arity::Unknown { checked_at_runtime: false }, // AlignControls
    Arity::Unknown { checked_at_runtime: false }, // ClearGlobalShortcuts
    Arity::Unknown { checked_at_runtime: false }, // DelControl
    Arity::Unknown { checked_at_runtime: false }, // DelGlobalShortcut
    Arity::Unknown { checked_at_runtime: false }, // Height
    Arity::Unknown { checked_at_runtime: false }, // HintsWanted
    Arity::Unknown { checked_at_runtime: false }, // SetDoQuit
    Arity::Unknown { checked_at_runtime: false }, // SetHintsWanted
    Arity::Unknown { checked_at_runtime: false }, // SetShortcutRange
    Arity::Unknown { checked_at_runtime: false }, // Width
    Arity::Unknown { checked_at_runtime: false }, // ItemIndex
    Arity::Observed { min: 0, max: 0, sites: 1 }, // LoadFileList
    Arity::Observed { min: 1, max: 1, sites: 1 }, // MnuGetDefaultFont
    Arity::Unknown { checked_at_runtime: false }, // CreateSample2D
    Arity::Unknown { checked_at_runtime: false }, // CreateSample3D
    Arity::Unknown { checked_at_runtime: false }, // CreateStream
    Arity::Unknown { checked_at_runtime: false }, // GetPlayingSampleCount2D
    Arity::Unknown { checked_at_runtime: false }, // Play
    Arity::Unknown { checked_at_runtime: false }, // SetPan
    Arity::Unknown { checked_at_runtime: false }, // SetBlockLength
    Arity::Unknown { checked_at_runtime: false }, // SetFalloffDistances
    Arity::Unknown { checked_at_runtime: false }, // Fade
    Arity::Unknown { checked_at_runtime: false }, // Get2ndVolume
    Arity::Unknown { checked_at_runtime: false }, // GetBaseVolume
    Arity::Unknown { checked_at_runtime: false }, // GetVolume
    Arity::Unknown { checked_at_runtime: false }, // Set2ndVolume
    Arity::Unknown { checked_at_runtime: false }, // SetBaseVolume
    Arity::Unknown { checked_at_runtime: false }, // SetGlobalVolume
    Arity::Observed { min: 1, max: 1, sites: 29 }, // Stop
    Arity::Unknown { checked_at_runtime: false }, // GfxModify
    Arity::Unknown { checked_at_runtime: false }, // SetScaleLightMouseOver
    Arity::Unknown { checked_at_runtime: false }, // SetScaleLightPressed
    Arity::Unknown { checked_at_runtime: false }, // GetGameView
    Arity::Unknown { checked_at_runtime: false }, // GetMousePos
    Arity::Unknown { checked_at_runtime: false }, // GetMousePosGrid
    Arity::Unknown { checked_at_runtime: false }, // GetSelection
    Arity::Unknown { checked_at_runtime: false }, // SetCameraMode
    Arity::Unknown { checked_at_runtime: false }, // SetScrollVelocity
    Arity::Unknown { checked_at_runtime: false }, // SetScrollWaitTime
    Arity::Unknown { checked_at_runtime: false }, // AddItem
    Arity::Unknown { checked_at_runtime: false }, // Clear
    Arity::Unknown { checked_at_runtime: false }, // GetSize
    Arity::Unknown { checked_at_runtime: false }, // Validate
];
