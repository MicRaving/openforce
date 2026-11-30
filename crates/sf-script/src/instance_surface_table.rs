// SPDX-License-Identifier: GPL-3.0-or-later
//! The members the shipped chunks reach on the values `X:new()` returns: as data.
//!
//! GENERATED FILE - do not hand-edit. Regenerate from `Rust/` with:
//!
//! ```text
//!     cargo run -q -p sf-script --example instance_surface_scan --release > crates\sf-script\src\instance_surface_table.rs
//! ```
//!
//! **What this is.** The member surface (`member_surface_table.rs`) stops at the class table:
//! `CGdsFigureAlive:new(...)` is a *member*, but the value it returns is not. This table is the
//! members the compiled chunks reach on that value, derived by `sf_script::instance_scan::derive`
//! from the same population: **14 members** of **111 class tables** (host tables
//! with a measured `new`), of which **13** have at least one measured instance member.
//!
//! **The instrument.** A bounded value-flow over the compiled chunks: a constructor call
//! (`OP_GETGLOBAL X; OP_PUSHSELF new; ...; OP_CALL`) produces an instance token, `OP_SETLOCAL`
//! binds it to a slot, and an index of the token by a constant name is a member of `X`'s
//! instances. The shape is a use fact: the instruction that consumes the member decides - a `:`
//! call (method), a dotted call (function), another index (table), or a plain value. The flow
//! propagates only along straight-line instruction runs; every jump starts a fresh segment, so a
//! token is never carried across a branch.
//!
//! **What it does not see, counted rather than guessed.** Of 413 recognised
//! constructor calls, 1 results were bound to a local slot and 24
//! were indexed directly; the rest escape and are **not followed**: 13 stored in a
//! global, 128 passed as an argument, 52 returned, 204
//! written into a table, 2 consumed by an operation that does not carry them.
//! A key that is not a constant string (0 occurrences) has no spelling. That is why this
//! is a **lower bound** on the instance surface.
//!
//! **No member here was invented.** A spelling enters only because a compiled chunk's constant
//! table names it on a token that provably came from that class's `new`. A member a chunk writes
//! (`c.foo = ...`) is the script's field and is excluded (0 such members). `register` is
//! the tolua register's class-method address when the register carries the same class and member
//! spelling (0 members); such a member reuses the register's decoded arity.

use crate::host::MemberShape;

/// One member of a class's instances: how the flow uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstanceEntry {
    /// The class table the instances came from.
    pub class: &'static str,
    /// The member's spelling, byte for byte as the chunk carries it.
    pub name: &'static str,
    /// The shape the flow's use of the member asks for.
    pub shape: MemberShape,
    /// Where the shape came from: `flow` for every entry.
    pub evidence: &'static str,
    /// Times an instance token was indexed by this name.
    pub reads: u32,
    /// Positions where the member is a call's callee.
    pub calls: u32,
    /// Of `calls`, the positions reached through `:`.
    pub method_calls: u32,
    /// Positions where the member is an index base.
    pub indexes: u32,
    /// Positions where the member is consumed as a value.
    pub values: u32,
    /// The tolua register's address when it carries this class and member.
    pub register: Option<u32>,
}

/// Instance members of the class tables, at depth one.
pub const INSTANCE_ENTRIES: usize = 14;
/// Instance members reached through `:`.
pub const INSTANCE_METHODS: usize = 14;
/// Instance members called through `.` or `[key]`.
pub const INSTANCE_FUNCTIONS: usize = 0;
/// Instance members used as an index base.
pub const INSTANCE_TABLES: usize = 0;
/// Instance members only read as a value.
pub const INSTANCE_SCALARS: usize = 0;
/// Class tables the scan rooted at (a host table with a measured `new`).
pub const INSTANCE_CLASS_COUNT: usize = 111;
/// Classes with at least one measured instance member.
pub const INSTANCE_CLASSES_WITH_MEMBERS: usize = 13;
/// Distinct member spellings across all classes.
pub const INSTANCE_NAMES: usize = 7;
/// Constructor calls the flow recognised.
pub const INSTANCE_CONSTRUCTORS: u32 = 413;
/// Constructor results bound to a local slot and followed.
pub const INSTANCE_LOCAL_BINDINGS: u32 = 1;
/// Constructor results indexed directly and followed.
pub const INSTANCE_DIRECT_CHAINS: u32 = 24;
/// Instance members used as a callee and as an index base.
pub const INSTANCE_MIXED: usize = 0;
/// Instance members a chunk writes: a script's field, excluded.
pub const INSTANCE_WRITTEN: usize = 0;
/// Instance members the tolua register carries as a class method.
pub const INSTANCE_REGISTERED: usize = 0;
/// Index expressions on an instance whose key is not a string literal.
pub const INSTANCE_DYNAMIC_INDEXES: u32 = 0;

/// The class spellings the corpus constructs, in name order.
#[rustfmt::skip]
pub static INSTANCE_CLASSES: [&str; 111] = [
    "CDrwMovieLibrary",
    "CDrwParticleMovie",
    "CGdsAddBindPoint",
    "CGdsAdvancementLookUp",
    "CGdsAiChangeGoal",
    "CGdsAttackWave",
    "CGdsAvatarHasLevel",
    "CGdsAvatarLocalTeleport",
    "CGdsBuildingInRangeCircle",
    "CGdsChangeBuildingOwner",
    "CGdsChangeObject",
    "CGdsClanAttack",
    "CGdsClanLevel",
    "CGdsClanMember",
    "CGdsConditionLogicalAnd",
    "CGdsConditionLogicalOr",
    "CGdsCutScene",
    "CGdsCutSceneText",
    "CGdsDbSetTimestamp",
    "CGdsDbTimeElapsed",
    "CGdsDbVariable",
    "CGdsDbVariableModify",
    "CGdsDbVariableReset",
    "CGdsDbVariableSet",
    "CGdsDialogAnswer",
    "CGdsDialogBegin",
    "CGdsDialogEnd",
    "CGdsEndDialog",
    "CGdsEndGame",
    "CGdsEnemyUnitInRangeCircle",
    "CGdsExecuteCameraScript",
    "CGdsFigureAlive",
    "CGdsFigureAttack",
    "CGdsFigureCastSpell",
    "CGdsFigureChangeEquip",
    "CGdsFigureChangeOwner",
    "CGdsFigureChangeRace",
    "CGdsFigureChangeUnit",
    "CGdsFigureClearDialogFlag",
    "CGdsFigureDeadEvent",
    "CGdsFigureFollow",
    "CGdsFigureGoto",
    "CGdsFigureHasAggro",
    "CGdsFigureHasHealth",
    "CGdsFigureHoldPosition",
    "CGdsFigureInRangeCircle",
    "CGdsFigureInRangeNpc",
    "CGdsFigureJob",
    "CGdsFigureNotInRangeCircle",
    "CGdsFigureSetDialogFlag",
    "CGdsFigureSetFreezeFlag",
    "CGdsFigureSetHealth",
    "CGdsFigureSetTalkingFlag",
    "CGdsFigureSetVIP",
    "CGdsFigureSpawn",
    "CGdsFigureStop",
    "CGdsFigureVanish",
    "CGdsInfoText",
    "CGdsInterferenceText",
    "CGdsInventoryLookup",
    "CGdsIsBuildingSelected",
    "CGdsIsCreoActive",
    "CGdsIsInfoTextActive",
    "CGdsIsInventoryOpen",
    "CGdsIsIsoView",
    "CGdsIsMeleeAbilityActive",
    "CGdsIsMonumentSelected",
    "CGdsIsNpcSelected",
    "CGdsIsSpeechPlaying",
    "CGdsIsSpellMemorized",
    "CGdsIsUnitLimit",
    "CGdsKillNpc",
    "CGdsLogString",
    "CGdsMonumentOccupied",
    "CGdsPlayerCashRequest",
    "CGdsPlayerFigureInRangeCircle",
    "CGdsPlayerHasAttrib",
    "CGdsPlayerHasBuiltBuilding",
    "CGdsPlayerHasResource",
    "CGdsPlayerHasSkill",
    "CGdsQuestBegin",
    "CGdsQuestBookLookup",
    "CGdsQuestChangeState",
    "CGdsQuestSolve",
    "CGdsRTSUnitExists",
    "CGdsRemoveTransition",
    "CGdsRevealUnExplored",
    "CGdsSetDirection",
    "CGdsSetEffect",
    "CGdsSetMinimapAlert",
    "CGdsSetObject",
    "CGdsSpecialSetObject",
    "CGdsStopEffect",
    "CGdsTalk",
    "CGdsTimeOfDay",
    "CGdsTransferItem",
    "CGdsTransferMoney",
    "CGdsTransferResource",
    "CGdsTransferXP",
    "CMnuCheckBox",
    "CMnuContainer",
    "CMnuEdit",
    "CMnuExtButton",
    "CMnuGfxButton",
    "CMnuLabel",
    "CMnuListbox",
    "CUiButton",
    "CUiDetailView",
    "CUiMain",
    "CUiMinimap",
    "VEC_Color_RGBA_F32",
];

/// Every measured instance member, in (class, name) order.
#[rustfmt::skip]
pub static INSTANCE_SURFACE: [InstanceEntry; 14] = [
    InstanceEntry { class: "CDrwMovieLibrary", name: "AddNewMovie", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsConditionLogicalAnd", name: "SetNegated", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsConditionLogicalOr", name: "SetNegated", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsFigureAlive", name: "ToggleNegated", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsIsBuildingSelected", name: "SetUpdateInterval", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsIsInventoryOpen", name: "SetUpdateInterval", shape: MemberShape::Method, evidence: "flow", reads: 8, calls: 8, method_calls: 8, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsIsIsoView", name: "SetUpdateInterval", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsIsMonumentSelected", name: "SetUpdateInterval", shape: MemberShape::Method, evidence: "flow", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsIsNpcSelected", name: "SetUpdateInterval", shape: MemberShape::Method, evidence: "flow", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsIsSpellMemorized", name: "SetUpdateInterval", shape: MemberShape::Method, evidence: "flow", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsIsUnitLimit", name: "SetUpdateInterval", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CUiMain", name: "Init", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CUiMain", name: "SetName", shape: MemberShape::Method, evidence: "flow", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "VEC_Color_RGBA_F32", name: "delete", shape: MemberShape::Method, evidence: "flow", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
];

/// The members of one class's instances, a contiguous run of the sorted table.
pub fn members_of(class: &str) -> &'static [InstanceEntry] {
    let start = INSTANCE_SURFACE.partition_point(|entry| entry.class < class);
    let end = INSTANCE_SURFACE.partition_point(|entry| entry.class <= class);
    INSTANCE_SURFACE.get(start..end).unwrap_or(&[])
}

/// The entry for one instance member, if the flow carries it.
pub fn find_member(class: &str, name: &str) -> Option<&'static InstanceEntry> {
    members_of(class)
        .iter()
        .find(|entry| entry.name.as_bytes() == name.as_bytes())
}

/// Whether the corpus constructs instances of `class`: a host table with a measured `new`.
pub fn is_class(class: &str) -> bool {
    INSTANCE_CLASSES
        .binary_search_by(|candidate| candidate.as_bytes().cmp(class.as_bytes()))
        .is_ok()
}

/// What a set of instance entries contains, counted from a slice rather than from this file's
/// constants, so a test can count a seeded set and watch the numbers move (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstanceCensus {
    pub members: usize,
    pub methods: usize,
    pub functions: usize,
    pub tables: usize,
    pub scalars: usize,
    pub classes: usize,
    pub mixed: usize,
    pub registered: usize,
}

/// Count the entries in `entries`.
pub fn census(entries: &[InstanceEntry]) -> InstanceCensus {
    let mut census = InstanceCensus {
        members: entries.len(),
        methods: 0,
        functions: 0,
        tables: 0,
        scalars: 0,
        classes: 0,
        mixed: 0,
        registered: 0,
    };
    let mut classes = std::collections::BTreeSet::new();
    for entry in entries {
        classes.insert(entry.class);
        match entry.shape {
            MemberShape::Method => census.methods = census.methods.saturating_add(1),
            MemberShape::Function => census.functions = census.functions.saturating_add(1),
            MemberShape::Table => census.tables = census.tables.saturating_add(1),
            MemberShape::Scalar => census.scalars = census.scalars.saturating_add(1),
        }
        if entry.calls > 0 && entry.indexes > 0 {
            census.mixed = census.mixed.saturating_add(1);
        }
        if entry.register.is_some() {
            census.registered = census.registered.saturating_add(1);
        }
    }
    census.classes = classes.len();
    census
}
