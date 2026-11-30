// SPDX-License-Identifier: GPL-3.0-or-later
//! The members the shipped scripts read on the engine's host tables: as data.
//!
//! GENERATED FILE - do not hand-edit. Regenerate from `Rust/` with:
//!
//! ```text
//!     cargo run -q -p sf-script --example member_surface_scan --release > crates\sf-script\src\member_surface_table.rs
//! ```
//!
//! **What this is.** The global surface (`host_surface_table.rs`) stops one level above the
//! engine's real API: `CGdsFigureAlive` is a *class table*, and the corpus reaches it through
//! `CGdsFigureAlive:new(...)`. This table is that second level, derived by
//! `sf_script::member_scan::derive` from the same corpus: **186 members** of the
//! 126 table-shaped host globals, at 126 owner paths (deepest 1 components).
//!
//! **Two instruments, both reported.** `reads` is the `OP_GETDOTTED` / `OP_PUSHSELF` occurrence
//! count in the shipped compiled chunks, where the member instruction immediately follows its
//! owner's load; `calls` / `method_calls` / `indexes` / `values` are positions in the 10,523
//! official sources. The two corpora drift (104 scripts), so neither is the other's authority
//! and both columns are evidence.
//!
//! **Shape is a use fact.** `MemberShape::Method` is `receiver:name(...)`; `Function` is a call
//! through `.` or `[key]`; `Table` is an index base; `Scalar` is only read as a value. A member
//! used both as a callee and as an index base takes the callable shape and is counted as
//! `mixed`. `evidence` says whether the shape came from the sources or from the instruction
//! after the load (`source` / `instruction` / `none`).
//!
//! **No member here was invented.** A spelling enters this table only because a source line or
//! a shipped chunk names it. A member a source **writes** (`t.f = ...`, `function t.f()`) is that
//! script's own member and is excluded - 2 such members were found, 0 of
//! them never read - exactly as the global scan subtracts every name a chunk writes. An unknown
//! member stays nil (a named refusal at `HostApi`, never an invented field). A key that is not a
//! string literal (`t[k]`, 1 occurrences over 1 owner paths) has no
//! measurable spelling and is not in the table at all.
//!
//! `register` is the tolua register's class-method address when the register carries the same
//! class and member spelling; such a member reuses the register's decoded arity for its call
//! check (0 members). Every other member's arity is unknown, and none is invented.

use crate::host::MemberShape;

/// One member of a host table: how the corpus uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemberEntry {
    /// The owner's path: a host table name, or a dotted path into one.
    pub owner: &'static str,
    /// The member's spelling, byte for byte as the source or chunk carries it.
    pub name: &'static str,
    /// The shape the corpus's use of the member asks for.
    pub shape: MemberShape,
    /// Where the shape came from: `source`, `instruction`, or `none`.
    pub evidence: &'static str,
    /// `OP_GETDOTTED` / `OP_PUSHSELF` occurrences across the shipped chunks.
    pub reads: u32,
    /// Call positions in the official sources (`t.f(...)`, `t:f(...)`).
    pub calls: u32,
    /// Of `calls`, the positions reached through `:` (the receiver is implicit).
    pub method_calls: u32,
    /// Positions where the member is an index base (`t.f.x`, `t.f[k]`).
    pub indexes: u32,
    /// Positions in the official sources that are neither a callee nor an index base.
    pub values: u32,
    /// The tolua register's address when it carries this class and member.
    pub register: Option<u32>,
}

/// Members of the table-shaped host globals, at any measured depth.
pub const MEMBER_ENTRIES: usize = 186;
/// Members reached through `:`.
pub const MEMBER_METHODS: usize = 152;
/// Members called through `.` or `[key]`.
pub const MEMBER_FUNCTIONS: usize = 1;
/// Members used as an index base.
pub const MEMBER_TABLES: usize = 0;
/// Members only read as a value.
pub const MEMBER_SCALARS: usize = 33;
/// Distinct owner paths (a host table, or a path into one) with at least one member.
pub const MEMBER_OWNER_PATHS: usize = 126;
/// The deepest owner path, in components.
pub const MEMBER_DEPTH: usize = 1;
/// Members used as a callee and as an index base - one stub value cannot serve both.
pub const MEMBER_MIXED: usize = 0;
/// Members whose shape is not backed by a source use.
pub const MEMBER_WITHOUT_SOURCE_EVIDENCE: usize = 0;
/// Members the tolua register carries as a class method (with a decoded arity).
pub const MEMBER_REGISTERED: usize = 0;
/// Index expressions on an owner whose key is not a string literal: no spelling.
pub const MEMBER_DYNAMIC_INDEXES: u32 = 1;

/// Every measured member, in (owner, name) order.
#[rustfmt::skip]
pub static MEMBER_SURFACE: [MemberEntry; 186] = [
    MemberEntry { owner: "Ai", name: "Enemies", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Ai", name: "Figures", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Ai", name: "Status", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Application", name: "AddTimer", shape: MemberShape::Method, evidence: "source", reads: 8, calls: 8, method_calls: 8, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "FastHeroCast", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "GetAppMenu", shape: MemberShape::Method, evidence: "source", reads: 5, calls: 5, method_calls: 5, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "GetAppSession", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 4, method_calls: 4, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "GetGameControl", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 4, method_calls: 4, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "GiveMeGoods", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "Log", shape: MemberShape::Method, evidence: "source", reads: 5, calls: 5, method_calls: 5, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "MakeCallback", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "MakeCallbackConsole", shape: MemberShape::Method, evidence: "source", reads: 8, calls: 8, method_calls: 8, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "MakeCallbackNotify", shape: MemberShape::Method, evidence: "source", reads: 3, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "MakeCallbackShortcutNotify", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "Nice", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "SetAggroRects", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "SetBuildingFastBuildMode", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "SetBuildingTechTreeMode", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "SetFigureTechTreeMode", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "SetGodMode", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "SetNoManaUsage", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "StartTimer", shape: MemberShape::Method, evidence: "source", reads: 7, calls: 7, method_calls: 7, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "TeleportAvatar", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "Test_FigureVanish", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "Test_PlaceRTSUnit", shape: MemberShape::Method, evidence: "source", reads: 3, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Application", name: "Test_SpawnUnit", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 4, method_calls: 4, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CDrwMovieLibrary", name: "new", shape: MemberShape::Method, evidence: "source", reads: 3, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CDrwParticleMovie", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsAddBindPoint", name: "new", shape: MemberShape::Method, evidence: "source", reads: 34, calls: 34, method_calls: 34, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsAdvancementLookUp", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsAiChangeGoal", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsAttackWave", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsAvatarHasLevel", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsAvatarLocalTeleport", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsBuildingInRangeCircle", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsChangeBuildingOwner", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsChangeObject", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsClanAttack", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsClanLevel", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsClanMember", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsConditionLogicalAnd", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsConditionLogicalOr", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsCutScene", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsCutSceneText", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDbSetTimestamp", name: "new", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 4, method_calls: 4, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDbTimeElapsed", name: "new", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 4, method_calls: 4, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDbVariable", name: "new", shape: MemberShape::Method, evidence: "source", reads: 32, calls: 32, method_calls: 32, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDbVariableModify", name: "new", shape: MemberShape::Method, evidence: "source", reads: 7, calls: 11, method_calls: 11, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDbVariableReset", name: "new", shape: MemberShape::Method, evidence: "source", reads: 5, calls: 5, method_calls: 5, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDbVariableSet", name: "new", shape: MemberShape::Method, evidence: "source", reads: 44, calls: 48, method_calls: 48, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDebug", name: "kModify", shape: MemberShape::Scalar, evidence: "source", reads: 4, calls: 0, method_calls: 0, indexes: 0, values: 4, register: None },
    MemberEntry { owner: "CGdsDebug", name: "kNoise", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "CGdsDialogAnswer", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDialogBegin", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsDialogEnd", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsEndDialog", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsEndGame", name: "new", shape: MemberShape::Method, evidence: "source", reads: 5, calls: 5, method_calls: 5, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsEnemyUnitInRangeCircle", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsExecuteCameraScript", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureAlive", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureAttack", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureCastSpell", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureChangeEquip", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureChangeOwner", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureChangeRace", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureChangeUnit", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureClearDialogFlag", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureDeadEvent", name: "new", shape: MemberShape::Method, evidence: "source", reads: 3, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureFollow", name: "new", shape: MemberShape::Method, evidence: "source", reads: 3, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureGoto", name: "new", shape: MemberShape::Method, evidence: "source", reads: 7, calls: 7, method_calls: 7, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureHasAggro", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureHasHealth", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureHoldPosition", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureInRangeCircle", name: "new", shape: MemberShape::Method, evidence: "source", reads: 3, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureInRangeNpc", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureJob", name: "kJobIdle", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "CGdsFigureJob", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureNotInRangeCircle", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureSetDialogFlag", name: "new", shape: MemberShape::Method, evidence: "source", reads: 7, calls: 7, method_calls: 7, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureSetFreezeFlag", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureSetHealth", name: "new", shape: MemberShape::Method, evidence: "source", reads: 26, calls: 26, method_calls: 26, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureSetTalkingFlag", name: "new", shape: MemberShape::Method, evidence: "source", reads: 6, calls: 6, method_calls: 6, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureSetVIP", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureSpawn", name: "new", shape: MemberShape::Method, evidence: "source", reads: 13, calls: 13, method_calls: 13, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureStop", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsFigureVanish", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsInfoText", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsInterferenceText", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsInventoryLookup", name: "new", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 4, method_calls: 4, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsBuildingSelected", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsCreoActive", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsInfoTextActive", name: "new", shape: MemberShape::Method, evidence: "source", reads: 93, calls: 93, method_calls: 93, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsInventoryOpen", name: "new", shape: MemberShape::Method, evidence: "source", reads: 16, calls: 16, method_calls: 16, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsIsoView", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsMeleeAbilityActive", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsMonumentSelected", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsNpcSelected", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsSpeechPlaying", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsSpellMemorized", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsIsUnitLimit", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsKillNpc", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsLogString", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsMonumentOccupied", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsPlayerCashRequest", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsPlayerFigureInRangeCircle", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsPlayerHasAttrib", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsPlayerHasBuiltBuilding", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsPlayerHasResource", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsPlayerHasSkill", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsQuestBegin", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsQuestBookLookup", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsQuestChangeState", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsQuestSolve", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsRTSUnitExists", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsRemoveTransition", name: "new", shape: MemberShape::Method, evidence: "source", reads: 8, calls: 8, method_calls: 8, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsRevealUnExplored", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsSetDirection", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsSetEffect", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsSetMinimapAlert", name: "new", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 4, method_calls: 4, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsSetObject", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsSpecialSetObject", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsStopEffect", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsTalk", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsTimeOfDay", name: "new", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 4, method_calls: 4, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsTransferItem", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsTransferMoney", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsTransferResource", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CGdsTransferXP", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CMnuCheckBox", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CMnuContainer", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CMnuEdit", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CMnuExtButton", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CMnuGfxButton", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CMnuLabel", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CMnuListbox", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CUiButton", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CUiDetailView", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CUiMain", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CUiMinimap", name: "new", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "CheckBoxDefintion", name: "Name", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "CurForm", name: "SetAlignment", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Debug", name: "AiInfo", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "CameraInfo", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "Developer", shape: MemberShape::Scalar, evidence: "source", reads: 5, calls: 0, method_calls: 0, indexes: 0, values: 5, register: None },
    MemberEntry { owner: "Debug", name: "DisableCutscenes", shape: MemberShape::Scalar, evidence: "source", reads: 6, calls: 0, method_calls: 0, indexes: 0, values: 6, register: None },
    MemberEntry { owner: "Debug", name: "DisableSpeechConditionInCutscenes", shape: MemberShape::Scalar, evidence: "source", reads: 0, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "EnableBenchmarking", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "ExtendedBuildingInfo", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "ExtendedFigureInfo", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "ExtendedObjectInfo", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "RegenAlways", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "SelectionInfo", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Debug", name: "SelectionInfoUpdate", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "EnvSoundCol", name: "AttachSound", shape: MemberShape::Method, evidence: "source", reads: 240, calls: 240, method_calls: 240, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "EnvSoundCol", name: "AttachTexture", shape: MemberShape::Method, evidence: "source", reads: 120, calls: 120, method_calls: 120, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "EnvSoundCol", name: "Reset", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "EnvSoundMgr", name: "SetMasterVolume", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "EnvSoundMgr", name: "SetUpdateTimer", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "GdsDebug", name: "Assert", shape: MemberShape::Method, evidence: "source", reads: 8, calls: 8, method_calls: 8, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F1", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F10", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F11", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F12", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F2", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F3", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F4", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F5", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F6", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F7", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F8", shape: MemberShape::Scalar, evidence: "source", reads: 2, calls: 0, method_calls: 0, indexes: 0, values: 2, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_F9", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "INP_Keyboard", name: "KC_Y", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "Screen", name: "AddControl", shape: MemberShape::Method, evidence: "source", reads: 3, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Screen", name: "AddGlobalShortcut", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Screen", name: "ClearGlobalShortcuts", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Screen", name: "ControlByName", shape: MemberShape::Method, evidence: "source", reads: 9, calls: 9, method_calls: 9, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Screen", name: "DelGlobalShortcut", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Screen", name: "HintsWanted", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Screen", name: "SetHintsWanted", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Snd", name: "CreateStream", shape: MemberShape::Method, evidence: "source", reads: 4, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Snd", name: "GetTime", shape: MemberShape::Method, evidence: "source", reads: 23, calls: 23, method_calls: 23, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "Snd", name: "Play", shape: MemberShape::Method, evidence: "source", reads: 3, calls: 3, method_calls: 3, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "UiBtnSchemeList", name: "Add", shape: MemberShape::Method, evidence: "source", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "VEC_Color_RGBA_F32", name: "new", shape: MemberShape::Method, evidence: "source", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    MemberEntry { owner: "params", name: "angle", shape: MemberShape::Scalar, evidence: "source", reads: 1, calls: 0, method_calls: 0, indexes: 0, values: 1, register: None },
    MemberEntry { owner: "tolua", name: "type", shape: MemberShape::Function, evidence: "source", reads: 1, calls: 1, method_calls: 0, indexes: 0, values: 0, register: None },
];

/// The members of one owner path, which is a contiguous run of the sorted table.
pub fn members_of(owner: &str) -> &'static [MemberEntry] {
    let start = MEMBER_SURFACE.partition_point(|entry| entry.owner < owner);
    let end = MEMBER_SURFACE.partition_point(|entry| entry.owner <= owner);
    MEMBER_SURFACE.get(start..end).unwrap_or(&[])
}

/// The entry for one member, if the surface carries it.
pub fn find_member(owner: &str, name: &str) -> Option<&'static MemberEntry> {
    members_of(owner)
        .iter()
        .find(|entry| entry.name.as_bytes() == name.as_bytes())
}

/// What a set of member entries contains, counted from a slice rather than from this file's
/// constants - so a test can count a seeded set and watch the numbers move (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemberCensus {
    pub members: usize,
    pub methods: usize,
    pub functions: usize,
    pub tables: usize,
    pub scalars: usize,
    pub owner_paths: usize,
    pub mixed: usize,
    pub without_source_evidence: usize,
    pub registered: usize,
}

/// Count the entries in `entries`.
pub fn census(entries: &[MemberEntry]) -> MemberCensus {
    let mut census = MemberCensus {
        members: entries.len(),
        methods: 0,
        functions: 0,
        tables: 0,
        scalars: 0,
        owner_paths: 0,
        mixed: 0,
        without_source_evidence: 0,
        registered: 0,
    };
    let mut owners = std::collections::BTreeSet::new();
    for entry in entries {
        owners.insert(entry.owner);
        match entry.shape {
            MemberShape::Method => census.methods = census.methods.saturating_add(1),
            MemberShape::Function => census.functions = census.functions.saturating_add(1),
            MemberShape::Table => census.tables = census.tables.saturating_add(1),
            MemberShape::Scalar => census.scalars = census.scalars.saturating_add(1),
        }
        if entry.calls > 0 && entry.indexes > 0 {
            census.mixed = census.mixed.saturating_add(1);
        }
        if entry.evidence != "source" {
            census.without_source_evidence = census.without_source_evidence.saturating_add(1);
        }
        if entry.register.is_some() {
            census.registered = census.registered.saturating_add(1);
        }
    }
    census.owner_paths = owners.len();
    census
}
