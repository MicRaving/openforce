// SPDX-License-Identifier: GPL-3.0-or-later
//! Script state in saves (SCRIPT-01-T2).
//!
//! The engine saves a map's scripts as data, not as Lua: chunk `0x1770` holds every state machine
//! with its states, transitions, conditions and actions and the active state, and the player DB
//! holds the script variables (`0x07F5`) and the quest book (`0x0812`). A load rebuilds the
//! machines from the chunk and runs no `nXXXX.lua`. This module is that save and load for the
//! host: [`ScriptApi::export_chunks`] turns the model, the variables and the quest book into the
//! typed chunks of `sf_gamesave::scripts`, and [`ScriptApi::import_chunks`] rebuilds a model from
//! them.
//!
//! # What a record maps to
//!
//! Every condition and action of the chunk is `u32 tag` plus a body of scalars. [`SPECS`] says,
//! per class, which constructor argument each body field is: the fields are the object's members
//! in the engine's order, the arguments are what the Lua helper passed `Class:new(...)`. A node
//! that came from a save keeps its record whole ([`crate::model::Saved`]), so it is written back
//! byte for byte; a node the Lua helpers built is written from its arguments through the same
//! table (a class the table does not know is an error, not a guess).
//!
//! # What the engine does not save, and what this host adds
//!
//! The poller caches, the counters that decide when a poller reads again, the actions a fired
//! transition has queued, the dialog latches and the pump's random stream are **not** in the
//! chunk: after a retail load they start cold. So that a save written by this host reloads into
//! the very same run, the host also writes them into one extra script variable
//! ([`PUMP_VAR`], a hex string in the engine's own `0x07F5` row layout, which the retail game
//! reads as an unused variable). A save without that row (a retail save) loads cold.
//!
//! The Lua stream the scripts draw from (`math.random`) and the host clock (`date()`, game time)
//! are in that same row, as a trailer after the spawn stream. This is ours: the original's Lua
//! state is not saved, and a reload there does not re-run the scripts' seeding.

use std::collections::{BTreeMap, BTreeSet};

use sf_gamesave::scripts::{script_var_row, ScriptChunks};
use sf_save::gdstates::{
    GdAction, GdCondition, GdField, GdStateMachine, GdStateMachineEntry, GdStateMachineTable,
    GdTransition, GD_STATE_MACHINES_VERSION,
};
use sf_save::scriptvars::{ScriptVarKind, ScriptVarTable};
use sf_save::wstr::WStr;

use crate::dialog::{Talk, TalkAnswer, TalkLine};
use crate::loader::ScriptApi;
use crate::model::{Machine, MachineHeader, Model, Node, NodeId, Saved, State, Val};
use crate::pump::{DbCache, DbEntry, DbKey, Pending};
use crate::vars::{Scope, VarValue, Vars};

/// The extra script variable that carries the host's own run state (see the module docs).
pub const PUMP_VAR: &str = "ofOpenForcePumpState";

/// Why script state could not be exported or imported.
pub type PersistError = String;

// ---------------------------------------------------------------------------------------------
// The class table
// ---------------------------------------------------------------------------------------------

/// One body field of a condition or action and the constructor argument it carries.
#[derive(Clone, Copy, Debug)]
enum Slot {
    /// `u32` from argument `i`.
    W(usize),
    /// `u32` from argument `i`, or the default when the script left it out.
    Wd(usize, u32),
    /// `i32` (`-1` is `0xFFFFFFFF`).
    Wi(usize),
    /// `f32` bits.
    Wf(usize),
    /// `u16`.
    H(usize),
    /// `u16` of argument `i` divided by the scale (the script's hundredths).
    Hs(usize, u32),
    /// `u8`.
    B(usize),
    /// `u8` with a default.
    Bd(usize, u8),
    /// `wstr`.
    T(usize),
    /// The type byte (1 int, 2 string) of the value in argument `i`.
    Kind(usize),
    /// The integer half of the value in argument `i`.
    Int(usize),
    /// The string half of the value in argument `i`.
    Str(usize),
    /// A constant `u32` / `u16` / `u8` the scripts never vary.
    Wc(u32),
    /// `u32` of argument `i`; 0 means the script's own npc (the engine fills it in).
    Owner(usize),
    /// The `u16`-counted unit list of a spawn.
    Units,
    /// The `u32`-counted list of `(x, y, object, angle)` records of a `SpecialSetObject`; each
    /// record is four `u16`s (the reader 0x008D4B40, `read_set` in `sf-save`).
    Objects,
    /// The whole body of a `Talk`.
    Talk,
}

struct Spec {
    tag: u32,
    name: &'static str,
    cond: bool,
    /// The `UpdateInterval` the class has until a script sets one.
    interval: u32,
    body: &'static [Slot],
}

use Slot::{
    Bd, Hs, Int, Kind, Objects, Owner, Str, Talk as TalkBody, Units, Wc, Wd, Wf, Wi, B, H, T, W,
};

macro_rules! spec {
    ($tag:expr, $name:expr, cond, $int:expr, [$($slot:expr),* $(,)?]) => {
        Spec { tag: $tag, name: $name, cond: true, interval: $int, body: &[$($slot),*] }
    };
    ($tag:expr, $name:expr, act, [$($slot:expr),* $(,)?]) => {
        Spec { tag: $tag, name: $name, cond: false, interval: 0, body: &[$($slot),*] }
    };
}

/// The classes Greyfell's and Liannon's scripts use, with the argument each body field carries.
/// Measured by pairing the Lua-built machines of the shipped scripts with the records of the
/// retail saves (SCRIPT-01-T2); the Liannon-only class's tag is the save dispatcher's case 4
/// (0x008E59B0 -> ctor 0x008DE050) and its body the reader's order at 0x008DDF70.
///
/// A condition's interval is its class's constructor default (the poller base's word +0x14, one
/// value per class; SCRIPT-01-87 names every ctor and its value). A script's `SetUpdateInterval` on
/// the node wins over the table (`ParametrizeCondition`, GdsConditions.lua:13), and the shipped
/// helpers pass 60 for all but a few, so the table decides only a node built without one.
static SPECS: &[Spec] = &[
    spec!(1, "FigureDeadEvent", cond, 0, [W(0)]),
    spec!(
        3,
        "BuildingInRangeCircle",
        cond,
        10,
        [H(2), H(0), H(1), W(3), W(4)]
    ),
    // `EnemyUnitInRangeCircle{X, Y, Range, NpcId, UnitId}` (CAMPAIGN-01-19): the reader takes
    // Range, X, Y, UnitId, NpcId (008DDF70); the constructor's default interval is 10.
    spec!(
        4,
        "EnemyUnitInRangeCircle",
        cond,
        10,
        [H(2), H(0), H(1), W(4), W(3)]
    ),
    // Liannon's other classes (CAMPAIGN-01-19): `AvatarHasLevel{Player, Level}` (tag 2),
    // `FigureNotInRangeCircle{NpcId, X, Y, Range}` (tag 9), `ChangeEquip{NpcId, Slot, Item}`
    // (action 8) and `QuestChangeState{QuestId, State}` (action 0x19). The bodies are the save
    // readers' orders (008DD080, 008DEB80, 008D31F0, 008D44D0) with the constructors' arguments.
    spec!(2, "AvatarHasLevel", cond, 10, [W(0), W(1)]),
    spec!(
        9,
        "FigureNotInRangeCircle",
        cond,
        10,
        [W(0), H(1), H(2), H(3)]
    ),
    spec!(8, "FigureChangeEquip", act, [W(0), H(1), H(2)]),
    spec!(25, "QuestChangeState", act, [W(0), W(1)]),
    // The Shiel's classes (CAMPAIGN-CHAIN): the save dispatcher's tag and its read order.
    // `PlayerHasResource{Player, Side, Good, Amount}` is condition tag 7 (dispatcher 0x008E59B0,
    // reader 0x008E0000); the condition test 0x008E9880 reads +0x20 Player, +0x24 Good,
    // +0x28 Amount, +0x2c Side, so the body maps fields to arguments 0, 2, 3, 1.
    spec!(7, "PlayerHasResource", cond, 10, [W(0), W(2), W(3), W(1)]),
    spec!(
        5,
        "PlayerFigureInRangeCircle",
        cond,
        10,
        [H(2), H(0), H(1), W(3)]
    ),
    spec!(8, "FigureInRangeCircle", cond, 10, [W(0), H(1), H(2), H(3)]),
    spec!(10, "FigureAlive", cond, 600, [W(0)]),
    spec!(11, "FigureJob", cond, 600, [Owner(0), W(1)]),
    spec!(
        12,
        "DbVariable",
        cond,
        60,
        [T(0), Kind(2), Int(2), Str(2), Bd(3, 0), W(1), Wd(4, 1)]
    ),
    spec!(13, "DbTimeElapsed", cond, 600, [T(0), W(1), W(2)]),
    spec!(14, "DialogBegin", cond, 0, [W(0)]),
    spec!(15, "DialogAnswer", cond, 0, [W(0), W(1)]),
    spec!(16, "DialogEnd", cond, 0, [W(0)]),
    spec!(
        17,
        "InventoryLookup",
        cond,
        10,
        // The byte is the search scope (`Equipment`: avatar 0, heroes 1, all 2), argument 2.
        [H(0), Wd(1, 1), B(2), Wd(3, 1)]
    ),
    spec!(18, "QuestBookLookup", cond, 60, [W(0), W(1)]),
    spec!(19, "TimeOfDay", cond, 600, [Wf(0), Wf(1)]),
    spec!(20, "ClanMember", cond, 30, [B(0), W(1)]),
    // `IsClanLevel{Clan, Level}` (free game and the coop spawns, REVISIT-011): the ctor 0x008DD440
    // stores the clan byte at +0x20 and the level word at +0x24, default interval 600; the saved
    // body is the same `u8, u32` as `ClanMember`'s (`sf-save` gdstates `[W, W, B, W]`).
    spec!(21, "ClanLevel", cond, 600, [B(0), W(1)]),
    spec!(23, "FigureHasAggro", cond, 10, [Owner(0), Wc(0)]),
    spec!(24, "FigureInRangeNpc", cond, 10, [W(0), W(1), H(2)]),
    spec!(25, "FigureHasHealth", cond, 10, [W(0), B(1)]),
    spec!(26, "MonumentOccupied", cond, 60, [H(0), H(1), H(2)]),
    spec!(41, "IsSpeechPlaying", cond, 10, []),
    spec!(47, "FigureIsDominated", cond, 10, [W(0)]),
    // The platforms after the Shiel (CAMPAIGN-MAPS): every class a campaign map places on a
    // machine, with the condition dispatcher's tag (0x008E59B0) and the body's read order from
    // the class's save constructor. `sf-save`'s `CONDITION_BODIES`, measured on retail saves,
    // carries the same words for every tag here.
    //
    // PlayerHasBuiltBuilding: ctor 0x008DFED0 reads +0x20, +0x24, +0x30, +0x28; the Lua ctor
    // 0x008DFF90 takes (Player, BuildingId, OnlyWhenBuiltUp, Amount) and stores them in that
    // field order, so the body is the four arguments in sequence.
    spec!(
        6,
        "PlayerHasBuiltBuilding",
        cond,
        100,
        [W(0), W(1), W(2), W(3)]
    ),
    // PlayerCashRequest: ctor 0x008DFB80 (one word); Lua ctor 0x008DFC20 (CopperPieces).
    spec!(22, "PlayerCashRequest", cond, 60, [W(0)]),
    // PlayerHasAttrib: ctor 0x008DFE70 stores Stat, Value and BaseStatOnly at +0x20..+0x28
    // (three words, default interval 0x3c = 60); Lua ctor 0x008C7A30
    // (GdsConditions.lua:1009: Stat, Value, BaseStatOnly). Rest239: was missing from SPECS.
    spec!(29, "PlayerHasAttrib", cond, 60, [W(0), W(1), W(2)]),
    // PlayerHasSkill: ctor 0x008E0130 (three words); Lua ctor 0x008E01F0 (Skill, Spec, Level).
    spec!(30, "PlayerHasSkill", cond, 60, [W(0), W(1), W(2)]),
    // RTSUnitExists: ctor 0x008E0430 (three words); Lua ctor 0x008E04F0 (UnitId, Amount,
    // NoWorkers).
    spec!(31, "RTSUnitExists", cond, 60, [W(0), W(1), W(2)]),
    // The client-state conditions: ctor 0x008DF100 (IsInventoryOpen, one word),
    // 0x008DF200 (IsIsoView, none), 0x008DF510 (IsNpcSelected, one), 0x008DF3E0
    // (IsMonumentSelected, H H B), 0x008DF6F0 (IsSpellMemorized, one H), 0x008DF2E0
    // (IsMeleeAbilityActive, one), 0x008DEDE0 (IsBuildingSelected, B H H B) and 0x008DF7F0
    // (IsUnitLimit, B H B).
    spec!(32, "IsInventoryOpen", cond, 60, [W(0)]),
    spec!(33, "IsIsoView", cond, 60, []),
    spec!(34, "IsNpcSelected", cond, 10, [W(0)]),
    spec!(35, "IsMonumentSelected", cond, 10, [H(0), H(1), B(2)]),
    spec!(36, "IsSpellMemorized", cond, 10, [H(0)]),
    spec!(37, "IsMeleeAbilityActive", cond, 10, [W(0)]),
    spec!(38, "IsBuildingSelected", cond, 10, [B(0), H(1), H(2), B(3)]),
    spec!(39, "IsUnitLimit", cond, 10, [B(0), H(1), B(2)]),
    // AdvancementLookUp: ctor 0x008DCF70 (H H B); Lua ctor 0x008DD020.
    spec!(40, "AdvancementLookUp", cond, 10, [H(0), H(1), B(2)]),
    // ObjectExists{X, Y, ObjectId} - the free game's `ObjectExists` (GdsConditions.lua 1104,
    // the coop platform p6666's machines; F3-11 "no save layout for condition class
    // CGdsObjectExistXY"): the save dispatcher's case 0x2d (0x008E59B0 -> reader 0x008DFA50)
    // reads **X and Y as u32** and the object id as u16; the Lua ctor 0x008C7620 (class ctor
    // 0x008DFB10) stores them at +0x20, +0x24 and +0x2C, default interval 10 (SCRIPT-01-56).
    spec!(45, "ObjectExistXY", cond, 10, [W(0), W(1), H(2)]),
    // IsInfoTextActive: ctor 0x008DF020, no body (the poller's own interval, default 1).
    spec!(42, "IsInfoTextActive", cond, 1, []),
    // AvatarLocalTeleport: an event condition (ctor 0x008DD190 reads only the negated word and
    // the event field the vtable fixes), so no body.
    spec!(43, "AvatarLocalTeleport", cond, 0, []),
    // IsCreoActive: ctor 0x008DEF20 (one word); Lua ctor 0x008DEFC0 (CreoId).
    spec!(44, "IsCreoActive", cond, 60, [W(0)]),
    // FigureHasMana: ctor 0x008DE5B0 (word, byte); Lua ctor 0x008DE660 (NpcId, Percent).
    spec!(46, "FigureHasMana", cond, 10, [W(0), B(1)]),
    spec!(
        1,
        "DbVariableSet",
        act,
        [T(0), Kind(2), Str(2), Int(2), Wd(1, 0)]
    ),
    // The amount is signed: `Add` with a step of -1 (the respawn counters) must not come back
    // as 4294967295.
    spec!(2, "DbVariableModify", act, [T(0), W(1), B(2), Wi(3)]),
    spec!(5, "ChangeObject", act, [H(0), H(1), H(2), H(3), W(4)]),
    spec!(
        7,
        "FigureCastSpell",
        act,
        [W(0), H(1), W(2), B(3), H(4), H(5)]
    ),
    spec!(9, "FigureChangeOwner", act, [W(0), H(1)]),
    spec!(10, "FigureChangeUnit", act, [W(0), H(1), W(2)]),
    spec!(11, "FigureAttack", act, [H(0), H(1), W(2)]),
    spec!(12, "FigureGoto", act, [W(0), H(1), H(2), H(3), W(4), W(5)]),
    spec!(13, "FigureVanish", act, [W(0)]),
    spec!(14, "SetDirection", act, [W(0), W(1), W(2), B(3)]),
    spec!(
        15,
        "SetEffect",
        act,
        [B(0), H(1), H(2), H(3), H(4), Hs(5, 100)]
    ),
    spec!(16, "StopEffect", act, [B(0), H(1), H(2), H(3)]),
    spec!(17, "Talk", act, [TalkBody]),
    spec!(
        18,
        "FigureSpawn",
        act,
        [
            W(0),
            B(6),
            H(1),
            H(2),
            H(5),
            W(7),
            H(3),
            H(8),
            W(9),
            Wi(4),
            W(10),
            Wc(0),
            Units
        ]
    ),
    spec!(19, "DbSetTimestamp", act, [T(0), W(1)]),
    spec!(20, "FigureFollow", act, [Owner(0), W(1), W(2)]),
    spec!(22, "FigureSetDialogFlag", act, [W(0), W(1)]),
    spec!(23, "QuestBegin", act, [W(0), W(1)]),
    spec!(24, "QuestSolve", act, [W(0), W(1)]),
    // The byte is the script's `Flag` as it stands (0x008D5070 stores it, 0x008DC710 writes it):
    // an `Exchange` without a give item stays an `Exchange`, which does nothing (0x0062C7A0).
    spec!(26, "TransferItem", act, [Wc(0), H(0), H(1), B(2), H(3)]),
    // The byte is the script's `Flag` (Take 1 / Give 2): read back as argument 1, a restored
    // reward keeps its direction (playtest T11; before, the byte was a constant and skipped).
    spec!(27, "TransferMoney", act, [W(0), B(1)]),
    spec!(28, "TransferXP", act, [W(0), B(1)]),
    spec!(29, "FigureStop", act, [W(0)]),
    spec!(30, "ExecuteCameraScript", act, [T(0)]),
    spec!(31, "FigureChangeRace", act, [Owner(0), B(1)]),
    spec!(32, "FigureSetTalkingFlag", act, [W(0), W(1)]),
    spec!(33, "FigureClearDialogFlag", act, [Owner(0)]),
    spec!(36, "RevealUnExplored", act, [H(0), H(1), H(2)]),
    spec!(37, "CutScene", act, [W(0)]),
    // The byte is the line's colour (`Color`, argument 3).
    spec!(38, "CutSceneText", act, [W(0), T(1), T(2), B(3)]),
    spec!(39, "EndDialog", act, []),
    spec!(41, "RemoveTransition", act, [T(0), T(1)]),
    spec!(
        43,
        "InterferenceText",
        act,
        [W(0), T(1), T(2), B(3), Wd(4, 1)]
    ),
    spec!(45, "FigureSetHealth", act, [W(0), H(1), W(2)]),
    spec!(47, "FigureSetFreezeFlag", act, [W(0), W(1)]),
    spec!(48, "FigureSetVIP", act, [W(0), W(1)]),
    spec!(50, "DbVariableReset", act, [T(0), W(1)]),
    // The same rule group's actions: the tag is the action dispatcher's case (0x008DA970) and
    // the body the class's save constructor's order (CAMPAIGN-MAPS).
    // AiChangeGoal: ctor 0x008D2470 (B B); Lua ctor 0x008D24E0 (Clan, Goal).
    spec!(3, "AiChangeGoal", act, [B(0), B(1)]),
    // AttackWave: ctor 0x008D2580 reads three bytes (SourceRace, TargetRace, Percent); Lua ctor
    // 0x008C0690 takes the same three (GdsActions.lua:528). Rest239: was missing from SPECS.
    spec!(4, "AttackWave", act, [B(0), B(1), B(2)]),
    // FigureSetAnimType: ctor 0x008D3790 stores the npc word and the animation-type byte; Lua
    // ctor 0x008C49A0 (Npc, Type).
    spec!(21, "FigureSetAnimType", act, [W(0), B(1)]),
    // AddBindPoint: ctor 0x008D2440 stores the two u16s; Lua ctor 0x008C02F0 (X, Y).
    spec!(53, "AddBindPoint", act, [H(0), H(1)]),
    // ClanAttack: ctor 0x008D2880 (H B H H B); Lua ctor 0x008D2910 (Number, SourceClan,
    // TargetX, TargetY, WalkMode).
    spec!(6, "ClanAttack", act, [H(0), B(1), H(2), H(3), B(4)]),
    // LogString: ctor 0x008D4360 reads one `wstr`; the Lua ctor 0x008D43D0 ignores its first
    // argument and stores only the string, so the body is argument 1.
    spec!(34, "LogString", act, [T(1)]),
    // InfoText: ctor 0x008D40A0 (wstr, wstr, byte, word); Lua ctor 0x008D4140 (Tag, String,
    // Color, ClearAfterSpeech).
    spec!(44, "InfoText", act, [T(0), T(1), B(2), W(3)]),
    // EndGame: ctor 0x008D2F80, no body.
    spec!(51, "EndGame", act, []),
    // KillNpc: ctor 0x008D42E0 (one word); Lua ctor 0x008D4340 (NpcId).
    spec!(52, "KillNpc", act, [W(0)]),
    // SpecialSetObject: ctor 0x008D4B40 reads a `u32` count and then four `u16`s per record
    // (x, y, object, angle); `AddObject` fills the same four numbers per object.
    spec!(54, "SpecialSetObject", act, [Objects]),
    // BuildingChangeRace: ctor 0x008D2650 reads +6, +8, +4 (H H B); Lua ctor 0x008D26D0 takes
    // (X, Y, Race) and stores them in that field order.
    spec!(55, "BuildingChangeRace", act, [H(0), H(1), B(2)]),
    // AvatarTeleport: ctor 0x008D25B0 (H H); Lua ctor 0x008D2620 (X, Y).
    spec!(56, "AvatarTeleport", act, [H(0), H(1)]),
    // FigureSetMana: ctor 0x008D39B0 reads the npc, the mana and (chunk version >= 9) the
    // decrease word; Lua ctor 0x008D3A30 (NpcId, Mana, Decrease).
    spec!(57, "FigureSetMana", act, [W(0), H(1), W(2)]),
    // UISoundEvent: ctor 0x008D52A0 (one word); Lua ctor 0x008D5300 (Sound).
    spec!(58, "UISoundEvent", act, [W(0)]),
    // The Shiel's actions (CAMPAIGN-CHAIN): save dispatcher 0x008DA970 cases 0x23/0x28/0x2a/
    // 0x2e/0x31 and the readers' orders (0x008D5150, 0x008D4A40, 0x008D2700, 0x008D4990,
    // 0x008D3680), each paired with its Lua constructor's arguments (GdsActions.lua). SetObject's
    // sixth field is the version-11 addition (`DestroyNpc`), written by the version-13 writer.
    spec!(35, "TransferResource", act, [B(0), H(1), B(2), B(3)]),
    // `SetObject{X, Y, Object, Angle, Odd, DestroyNpc}`: the reader's field order is X, Y, Object,
    // Angle (+16), the fifth argument (+12, 0 from PlaceObject), DestroyNpc (+20).
    spec!(40, "SetObject", act, [H(0), H(1), H(2), H(3), W(4), W(5)]),
    spec!(42, "ChangeBuildingOwner", act, [H(0), H(1)]),
    spec!(46, "SetMinimapAlert", act, [H(0), H(1), H(2)]),
    spec!(49, "FigureHoldPosition", act, [W(0), W(1)]),
];

fn spec_of_tag(cond: bool, tag: u32) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.cond == cond && s.tag == tag)
}

fn spec_of_class(class: &str) -> Option<&'static Spec> {
    let name = class.strip_prefix("CGds")?;
    SPECS.iter().find(|s| s.name == name)
}

/// The `UpdateInterval` a condition class has until its script sets one: the constructor's
/// default, kept in the class table (SCRIPT-01-75). `None` for a class the table does not hold.
pub(crate) fn default_interval_of(class: &str) -> Option<u32> {
    spec_of_class(class).filter(|s| s.cond).map(|s| s.interval)
}

/// Every condition class of the class table, as the pump names it (`CGds<name>`): the facts test
/// holds the class-name answers to the table.
#[cfg(test)]
pub(crate) fn condition_classes() -> impl Iterator<Item = String> {
    SPECS
        .iter()
        .filter(|s| s.cond)
        .map(|s| format!("CGds{}", s.name))
}

const AND: u32 = 27;
const OR: u32 = 28;

fn is_logical(class: &str) -> bool {
    matches!(class, "CGdsConditionLogicalAnd" | "CGdsConditionLogicalOr")
}

// ---------------------------------------------------------------------------------------------
// Field access
// ---------------------------------------------------------------------------------------------

fn word_at(fields: &[GdField], i: usize) -> u32 {
    match fields.get(i) {
        Some(GdField::Word(w)) => *w,
        Some(GdField::Half(h)) => u32::from(*h),
        Some(GdField::Byte(b)) => u32::from(*b),
        _ => 0,
    }
}

fn text_at(fields: &[GdField], i: usize) -> String {
    match fields.get(i) {
        Some(GdField::Text(t)) => t.text(),
        _ => String::new(),
    }
}

fn wstr(s: &str) -> WStr {
    WStr {
        units: s.encode_utf16().collect(),
        had_unpaired: false,
    }
}

fn put(args: &mut Vec<Val>, i: usize, v: Val) {
    while args.len() <= i {
        args.push(Val::Nil);
    }
    if let Some(slot) = args.get_mut(i) {
        *slot = v;
    }
}

fn num_of(v: &Val) -> f64 {
    v.num().unwrap_or(0.0)
}

fn u32_of(n: f64) -> u32 {
    (n as i64) as u32
}

// ---------------------------------------------------------------------------------------------
// Record -> node
// ---------------------------------------------------------------------------------------------

/// The talk a `Talk` record holds.
fn talk_from(fields: &[GdField]) -> Talk {
    // The first word is the id of the forced answer (the one `Answer{}` continuation), 0 when
    // the handler only offers choices.
    let forced_id = word_at(fields, 0);
    let line = |tag: String, text: String, col: u32| TalkLine {
        tag,
        text,
        colour: col.saturating_sub(1),
    };
    let message = line(text_at(fields, 1), text_at(fields, 2), word_at(fields, 3));
    let mut answers = Vec::new();
    if let Some(GdField::Repeated { items, .. }) = fields.get(4) {
        for item in items {
            answers.push(TalkAnswer {
                id: word_at(item, 0),
                line: line(text_at(item, 1), text_at(item, 2), word_at(item, 3)),
                forced: forced_id != 0 && word_at(item, 0) == forced_id,
            });
        }
    }
    Talk { message, answers }
}

/// Fill a node's constructor arguments (and units and talk) from a record body.
fn args_from_body(spec: &Spec, body: &[GdField], node: &mut Node) {
    let mut args: Vec<Val> = Vec::new();
    let (mut kind, mut int, mut string, mut value_arg) = (1u32, 0u32, String::new(), None);
    for (field, slot) in body.iter().zip(spec.body.iter()) {
        match *slot {
            Slot::W(i) | Slot::Wd(i, _) | Slot::Owner(i) => put(
                &mut args,
                i,
                Val::Num(f64::from(word_at(std::slice::from_ref(field), 0))),
            ),
            Slot::Wi(i) => put(
                &mut args,
                i,
                Val::Num(f64::from(word_at(std::slice::from_ref(field), 0) as i32)),
            ),
            Slot::Wf(i) => put(
                &mut args,
                i,
                Val::Num(f64::from(f32::from_bits(word_at(
                    std::slice::from_ref(field),
                    0,
                )))),
            ),
            Slot::H(i) | Slot::B(i) | Slot::Bd(i, _) => put(
                &mut args,
                i,
                Val::Num(f64::from(word_at(std::slice::from_ref(field), 0))),
            ),
            Slot::Hs(i, scale) => put(
                &mut args,
                i,
                Val::Num(f64::from(word_at(std::slice::from_ref(field), 0) * scale)),
            ),
            Slot::T(i) => put(
                &mut args,
                i,
                Val::Str(text_at(std::slice::from_ref(field), 0)),
            ),
            Slot::Kind(i) => {
                kind = word_at(std::slice::from_ref(field), 0);
                value_arg = Some(i);
            }
            Slot::Int(i) => {
                int = word_at(std::slice::from_ref(field), 0);
                value_arg = Some(i);
            }
            Slot::Str(i) => {
                string = text_at(std::slice::from_ref(field), 0);
                value_arg = Some(i);
            }
            Slot::Units => {
                if let GdField::Repeated { items, .. } = field {
                    node.units = items.iter().map(|it| f64::from(word_at(it, 0))).collect();
                }
            }
            Slot::Objects => {
                if let GdField::Repeated { items, .. } = field {
                    node.units = items
                        .iter()
                        .flat_map(|it| {
                            it.iter()
                                .map(|f| f64::from(word_at(std::slice::from_ref(f), 0)))
                        })
                        .collect();
                }
            }
            Slot::Wc(_) => {}
            Slot::Talk => {}
        }
    }
    if matches!(spec.body, [Slot::Talk]) {
        node.talk = Some(talk_from(body));
    }
    if let Some(i) = value_arg {
        let v = if kind == 2 {
            Val::Str(string)
        } else {
            Val::Num(f64::from(int as i32))
        };
        put(&mut args, i, v);
    }
    node.args = args;
}

/// Add the node a condition record stands for (and, for a logical one, its operands).
fn import_cond(model: &mut Model, owner: u32, c: &GdCondition, order: &mut Vec<NodeId>) -> NodeId {
    let class = format!("CGds{}", c.class);
    let id = model.add_node(Node {
        facts: crate::pump::facts_of(&class),
        class,
        args: Vec::new(),
        negated: word_at(&c.fields, 0) != 0,
        interval: None,
        owner_npc: owner,
        cache: None,
        stamp: None,
        units: Vec::new(),
        latch: None,
        talk: None,
        saved: Some(Saved {
            tag: c.tag,
            class: c.class,
            fields: c.fields.clone(),
        }),
    });
    order.push(id);
    if c.tag == AND || c.tag == OR {
        let mut kids = Vec::new();
        for f in &c.fields {
            if let GdField::Condition(inner) = f {
                kids.push(Val::Node(import_cond(model, owner, inner, order)));
            }
        }
        if let Some(n) = model.node_mut(id) {
            n.args = kids;
        }
        return id;
    }
    let spec = spec_of_tag(true, c.tag);
    if let (Some(spec), Some(node)) = (spec, model.node_mut(id)) {
        node.interval = Some(word_at(&c.fields, 1));
        args_from_body(spec, c.fields.get(2..).unwrap_or(&[]), node);
    } else if let Some(node) = model.node_mut(id) {
        node.interval = Some(word_at(&c.fields, 1));
    }
    id
}

fn import_action(model: &mut Model, owner: u32, a: &GdAction, order: &mut Vec<NodeId>) -> NodeId {
    let class = format!("CGds{}", a.class);
    let id = model.add_node(Node {
        facts: crate::pump::facts_of(&class),
        class,
        args: Vec::new(),
        negated: false,
        interval: None,
        owner_npc: owner,
        cache: None,
        stamp: None,
        units: Vec::new(),
        latch: None,
        talk: None,
        saved: Some(Saved {
            tag: a.tag,
            class: a.class,
            fields: a.fields.clone(),
        }),
    });
    order.push(id);
    if let (Some(spec), Some(node)) = (spec_of_tag(false, a.tag), model.node_mut(id)) {
        args_from_body(spec, &a.fields, node);
    }
    id
}

// ---------------------------------------------------------------------------------------------
// Node -> record
// ---------------------------------------------------------------------------------------------

fn arg_u32(node: &Node, i: usize) -> u32 {
    u32_of(num_of(node.arg(i)))
}

fn arg_present(node: &Node, i: usize) -> bool {
    !matches!(node.arg(i), Val::Nil)
}

fn talk_fields(node: &Node) -> Vec<GdField> {
    let talk = node.talk.clone().unwrap_or_default();
    let forced_id = talk.answers.iter().find(|a| a.forced).map_or(0, |a| a.id);
    let colour = |c: u32| GdField::Byte(u8::try_from(c.saturating_add(1)).unwrap_or(u8::MAX));
    let items = talk
        .answers
        .iter()
        .map(|a| {
            vec![
                GdField::Word(a.id),
                GdField::Text(wstr(&a.line.tag)),
                GdField::Text(wstr(&a.line.text)),
                colour(a.line.colour),
            ]
        })
        .collect::<Vec<_>>();
    vec![
        GdField::Word(forced_id),
        GdField::Text(wstr(&talk.message.tag)),
        GdField::Text(wstr(&talk.message.text)),
        colour(talk.message.colour),
        GdField::Repeated {
            count: items.len() as u32,
            wide: true,
            items,
        },
    ]
}

/// The body fields of a node built from arguments.
fn body_from_args(spec: &Spec, node: &Node) -> Vec<GdField> {
    let mut out = Vec::new();
    for slot in spec.body {
        match *slot {
            Slot::W(i) => out.push(GdField::Word(arg_u32(node, i))),
            Slot::Wd(i, d) => out.push(GdField::Word(if arg_present(node, i) {
                arg_u32(node, i)
            } else {
                d
            })),
            Slot::Wi(i) => out.push(GdField::Word(num_of(node.arg(i)) as i64 as i32 as u32)),
            Slot::Wf(i) => out.push(GdField::Word((num_of(node.arg(i)) as f32).to_bits())),
            Slot::H(i) => out.push(GdField::Half(arg_u32(node, i) as u16)),
            Slot::Hs(i, scale) => out.push(GdField::Half(
                (num_of(node.arg(i)) / f64::from(scale.max(1))) as u16,
            )),
            Slot::B(i) => out.push(GdField::Byte(arg_u32(node, i) as u8)),
            Slot::Bd(i, d) => out.push(GdField::Byte(if arg_present(node, i) {
                arg_u32(node, i) as u8
            } else {
                d
            })),
            Slot::T(i) => out.push(GdField::Text(wstr(node.arg(i).text().unwrap_or("")))),
            Slot::Kind(i) => out.push(GdField::Byte(match node.arg(i) {
                Val::Str(_) => 2,
                _ => 1,
            })),
            Slot::Int(i) => out.push(GdField::Word(match node.arg(i) {
                Val::Num(n) => *n as i64 as i32 as u32,
                _ => 0,
            })),
            Slot::Str(i) => out.push(GdField::Text(wstr(node.arg(i).text().unwrap_or("")))),
            Slot::Wc(v) => out.push(GdField::Word(v)),
            Slot::Owner(i) => {
                let n = arg_u32(node, i);
                out.push(GdField::Word(if n == 0 && node.owner_npc != 0 {
                    node.owner_npc
                } else {
                    n
                }));
            }
            Slot::Units => {
                let items: Vec<Vec<GdField>> = node
                    .units
                    .iter()
                    .map(|u| vec![GdField::Half(*u as u16)])
                    .collect();
                out.push(GdField::Repeated {
                    count: items.len() as u32,
                    wide: false,
                    items,
                });
            }
            Slot::Objects => {
                let (records, _) = node.units.as_chunks::<4>();
                let items: Vec<Vec<GdField>> = records
                    .iter()
                    .map(|&[x, y, object, angle]| {
                        vec![
                            GdField::Half(x as u16),
                            GdField::Half(y as u16),
                            GdField::Half(object as u16),
                            GdField::Half(angle as u16),
                        ]
                    })
                    .collect();
                out.push(GdField::Repeated {
                    count: items.len() as u32,
                    wide: true,
                    items,
                });
            }
            Slot::Talk => out.extend(talk_fields(node)),
        }
    }
    out
}

fn export_cond(model: &Model, id: NodeId) -> Result<GdCondition, PersistError> {
    let node = model.node(id).ok_or("a condition node is missing")?;
    if let Some(s) = &node.saved {
        return Ok(GdCondition {
            tag: s.tag,
            class: s.class,
            fields: s.fields.clone(),
        });
    }
    if is_logical(&node.class) {
        let (tag, class) = if node.class.ends_with("And") {
            (AND, "ConditionLogicalAnd")
        } else {
            (OR, "ConditionLogicalOr")
        };
        let mut fields = vec![GdField::Word(u32::from(node.negated))];
        for arg in node.args.iter().take(2) {
            let child = arg
                .node()
                .ok_or("a logical condition has a non-node operand")?;
            fields.push(GdField::Condition(Box::new(export_cond(model, child)?)));
        }
        return Ok(GdCondition { tag, class, fields });
    }
    let spec = spec_of_class(&node.class)
        .filter(|s| s.cond)
        .ok_or_else(|| format!("no save layout for condition class {}", node.class))?;
    let mut fields = vec![
        GdField::Word(u32::from(node.negated)),
        GdField::Word(node.interval.unwrap_or(spec.interval)),
    ];
    fields.extend(body_from_args(spec, node));
    Ok(GdCondition {
        tag: spec.tag,
        class: spec.name,
        fields,
    })
}

fn export_action(model: &Model, id: NodeId) -> Result<GdAction, PersistError> {
    let node = model.node(id).ok_or("an action node is missing")?;
    if let Some(s) = &node.saved {
        return Ok(GdAction {
            tag: s.tag,
            class: s.class,
            fields: s.fields.clone(),
        });
    }
    let spec = spec_of_class(&node.class)
        .filter(|s| !s.cond)
        .ok_or_else(|| format!("no save layout for action class {}", node.class))?;
    Ok(GdAction {
        tag: spec.tag,
        class: spec.name,
        fields: body_from_args(spec, node),
    })
}

// ---------------------------------------------------------------------------------------------
// Machines
// ---------------------------------------------------------------------------------------------

/// Rebuild the model's machines from a table. Returns the nodes in the order the table
/// presents them (the numbering [`node_order`] reproduces).
fn import_table(
    model: &mut Model,
    table: &GdStateMachineTable,
) -> Result<Vec<NodeId>, PersistError> {
    let mut order = Vec::new();
    for entry in &table.entries {
        let m = &entry.machine;
        let npc = m.words[1];
        let machine = model.add_machine(Machine {
            name: m.name.text(),
            npc_id: npc,
            kind: m.words[0],
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: Some(MachineHeader {
                entry_id: entry.id,
                entry_words: entry.words,
                words: m.words,
                header: m.header,
            }),
        });
        let mut by_id: BTreeMap<u32, usize> = BTreeMap::new();
        let mut indices = Vec::new();
        for st in &m.states {
            let s = model.states.len();
            model.states.push(State {
                name: st.name.text(),
                id: st.word,
                machine,
                transitions: Vec::new(),
            });
            if let Some(mm) = model.machines.get_mut(machine) {
                mm.states.push(s);
            }
            by_id.insert(st.word, s);
            indices.push(s);
        }
        let current = by_id.get(&m.words[2]).copied();
        if let Some(mm) = model.machines.get_mut(machine) {
            mm.current = current;
        }
        for (st, &s) in m.states.iter().zip(&indices) {
            for tr in &st.transitions {
                let target = by_id.get(&tr.words[1]).copied().unwrap_or(s);
                let t = model
                    .add_transition(s, tr.name.text(), target)
                    .ok_or("a transition names a missing state")?;
                let mut conditions = Vec::new();
                for c in &tr.conditions {
                    conditions.push(import_cond(model, npc, c, &mut order));
                }
                let mut actions = Vec::new();
                for a in &tr.actions {
                    actions.push(import_action(model, npc, a, &mut order));
                }
                if let Some(t) = model.transitions.get_mut(t) {
                    t.conditions = conditions;
                    t.actions = actions;
                }
            }
        }
    }
    Ok(order)
}

/// The live nodes in table order: for each machine, state, kept transition: its conditions
/// (each before its operands), then its actions.
/// A patch machine (`LoadScript(type 3)`, SAVE-01-R13): the engine drops it when a script load
/// reads the machine table, so it is never saved and the saved ordinals do not count it.
fn is_patch(m: &Machine) -> bool {
    m.kind == 3
}

pub(crate) fn node_order(model: &Model) -> Vec<NodeId> {
    fn walk(model: &Model, id: NodeId, out: &mut Vec<NodeId>) {
        out.push(id);
        if let Some(n) = model.node(id) {
            if is_logical(&n.class) {
                for kid in n.args.iter().filter_map(Val::node) {
                    walk(model, kid, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    for m in model.machines.iter().filter(|m| !is_patch(m)) {
        for &s in &m.states {
            let Some(state) = model.states.get(s) else {
                continue;
            };
            for &t in &state.transitions {
                let Some(tr) = model.transitions.get(t) else {
                    continue;
                };
                if tr.removed {
                    continue;
                }
                for &c in &tr.conditions {
                    walk(model, c, &mut out);
                }
                for &a in &tr.actions {
                    out.push(a);
                }
            }
        }
    }
    out
}

fn export_table(model: &Model, platform: u32) -> Result<GdStateMachineTable, PersistError> {
    let mut entries = Vec::with_capacity(model.machines.len());
    for (i, m) in model.machines.iter().filter(|m| !is_patch(m)).enumerate() {
        let index = u32::try_from(i).map_err(|_| "too many machines")?;
        let header = m.header.unwrap_or(MachineHeader {
            entry_id: index,
            entry_words: [index, platform, m.npc_id],
            words: [1, m.npc_id, 0, 0],
            header: [platform, index, 1],
        });
        let active = m
            .current
            .and_then(|c| model.states.get(c))
            .map_or(header.words[2], |s| s.id);
        let mut states = Vec::with_capacity(m.states.len());
        for &s in &m.states {
            let state = model
                .states
                .get(s)
                .ok_or("a machine names a missing state")?;
            let mut transitions = Vec::new();
            for &t in &state.transitions {
                let tr = model
                    .transitions
                    .get(t)
                    .ok_or("a state names a missing transition")?;
                if tr.removed {
                    continue;
                }
                let target = model.states.get(tr.target).map_or(state.id, |s| s.id);
                let mut conditions = Vec::new();
                for &c in &tr.conditions {
                    conditions.push(export_cond(model, c)?);
                }
                let mut actions = Vec::new();
                for &a in &tr.actions {
                    actions.push(export_action(model, a)?);
                }
                transitions.push(GdTransition {
                    name: wstr(&tr.name),
                    words: [state.id, target],
                    conditions,
                    actions,
                });
            }
            states.push(sf_save::gdstates::GdState {
                name: wstr(&state.name),
                word: state.id,
                transitions,
            });
        }
        entries.push(GdStateMachineEntry {
            id: header.entry_id,
            words: header.entry_words,
            machine: GdStateMachine {
                name: wstr(&m.name),
                // A machine loaded mid-transition keeps its pending state (it is never
                // evaluated, so its active state did not move either).
                words: [
                    header.words[0],
                    header.words[1],
                    active,
                    if m.awaiting_commit() {
                        header.words[3]
                    } else {
                        active
                    },
                ],
                header: header.header,
                states,
            },
        });
    }
    Ok(GdStateMachineTable {
        version: GD_STATE_MACHINES_VERSION,
        entries,
    })
}

// ---------------------------------------------------------------------------------------------
// The host's own run state (the PUMP_VAR row)
// ---------------------------------------------------------------------------------------------

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
}

const PUMP_MAGIC: &[u8; 4] = b"OFP1";

/// A table holding one action per transition, to carry the queued actions in the engine's own
/// record layout.
fn action_table(actions: Vec<GdAction>) -> GdStateMachineTable {
    let transitions = actions
        .into_iter()
        .map(|a| GdTransition {
            name: wstr(""),
            words: [0, 0],
            conditions: Vec::new(),
            actions: vec![a],
        })
        .collect();
    GdStateMachineTable {
        version: GD_STATE_MACHINES_VERSION,
        entries: vec![GdStateMachineEntry {
            id: 0,
            words: [0; 3],
            machine: GdStateMachine {
                name: wstr(""),
                words: [0; 4],
                header: [0; 3],
                states: vec![sf_save::gdstates::GdState {
                    name: wstr(""),
                    word: 0,
                    transitions,
                }],
            },
        }],
    }
}

fn encode_pump(api: &ScriptApi, gone: &[u16]) -> Result<Vec<u8>, PersistError> {
    let sh = api.sh.borrow();
    let model = &sh.model;
    let mut w = Writer(PUMP_MAGIC.to_vec());
    match api.pump.anchor {
        Some(a) => {
            w.u8(1);
            w.u64(a);
        }
        None => {
            w.u8(0);
            w.u64(0);
        }
    }
    w.u64(api.pump.rng);
    w.u64(api.pump.last_tick);

    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for (ord, id) in node_order(model).into_iter().enumerate() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = model.node(id) else { continue };
        if n.cache.is_none() && n.stamp.is_none() && n.latch.is_none() {
            continue;
        }
        rows.push((ord, n.cache, n.stamp, n.latch));
    }
    w.u32(rows.len() as u32);
    for (ord, cache, stamp, latch) in rows {
        w.u32(ord as u32);
        w.u8(match cache {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        });
        w.u8(u8::from(stamp.is_some()));
        w.u64(stamp.unwrap_or(0));
        w.u8(u8::from(latch.is_some()));
        w.u64(latch.unwrap_or(0));
    }

    w.u32(api.pump.pending.len() as u32);
    let mut actions = Vec::new();
    for p in &api.pump.pending {
        w.u64(p.due);
        w.u32(p.npc);
        actions.push(export_action(model, p.node)?);
    }
    let table = action_table(actions).encode();
    w.u32(table.len() as u32);
    w.0.extend_from_slice(&table);
    encode_db(&mut w, &api.pump.db.settled());
    // The spawn placement stream and the experience handed out (SCRIPT-01-T4); a blob written
    // before them ends at the cache and keeps the fresh values.
    w.u32(api.pump.spawn_state);
    w.u64(api.pump.experience);
    // The Lua stream the scripts draw from (`math.random`) and the host clock `date()` reads
    // (f64 bits). Written after the trailer above; a blob written before them ends there and
    // keeps the fresh values.
    w.u64(api.st.borrow_mut().take_rng());
    w.u64(api.st.borrow().clock().unwrap_or(0.0).to_bits());
    encode_tail(&mut w, api, gone);
    Ok(w.0)
}

/// The version of the run-state tail that follows the Lua stream and the clock (SAVE-01-R10):
/// the figures that do not stay on the map, the script effects, the npc table as the scripts
/// changed it. A blob written before it ends at the clock and keeps the fresh values.
const PUMP_TAIL_VERSION: u8 = 1;

fn put_effects(w: &mut Writer, list: &[crate::cutscene::FigureEffect]) {
    w.u32(list.len() as u32);
    for e in list {
        w.u32(e.name.len() as u32);
        w.0.extend_from_slice(e.name.as_bytes());
        w.u32(e.number);
        w.u64(e.since);
        w.u8(u8::from(e.until.is_some()));
        w.u64(e.until.unwrap_or(0));
        w.u8(u8::from(e.stopped.is_some()));
        w.u64(e.stopped.unwrap_or(0));
    }
}

fn get_effects(r: &mut Reader<'_>) -> Option<Vec<crate::cutscene::FigureEffect>> {
    let n = r.u32()? as usize;
    let mut out = Vec::new();
    for _ in 0..n {
        let len = r.u32()? as usize;
        let name = String::from_utf8(r.take(len)?.to_vec()).ok()?;
        let number = r.u32()?;
        let since = r.u64()?;
        let (has_until, until) = (r.u8()?, r.u64()?);
        let (has_stopped, stopped) = (r.u8()?, r.u64()?);
        out.push(crate::cutscene::FigureEffect {
            name,
            number,
            since,
            until: (has_until != 0).then_some(until),
            stopped: (has_stopped != 0).then_some(stopped),
        });
    }
    Some(out)
}

/// What the tail holds once read.
#[derive(Default)]
struct PumpTail {
    non_persistent: BTreeMap<u16, u16>,
    effects: BTreeMap<u16, Vec<crate::cutscene::FigureEffect>>,
    object_effects: BTreeMap<u32, Vec<crate::cutscene::FigureEffect>>,
    world_effects: BTreeMap<(u16, u16), Vec<crate::cutscene::FigureEffect>>,
    npc_records: BTreeMap<u32, crate::pump::NpcRecord>,
    npc_figures: BTreeMap<u32, sf_game::Figure>,
}

/// Write the tail. `gone` are figure slots the dump does not carry (the avatar, which goes with
/// the player; the figures a map being left does not keep): nothing keyed by them is written.
fn encode_tail(w: &mut Writer, api: &ScriptApi, gone: &[u16]) {
    let pump = &api.pump;
    w.u8(PUMP_TAIL_VERSION);
    let kept: Vec<_> = pump
        .non_persistent
        .iter()
        .filter(|(slot, _)| !gone.contains(slot))
        .collect();
    w.u32(kept.len() as u32);
    for (slot, unit) in kept {
        w.u32(u32::from(*slot));
        w.u32(u32::from(*unit));
    }
    // The script effects (`SetEffect`): on figures, on objects by script id, on map positions.
    let figure_effects: Vec<_> = pump
        .cutscene
        .effects
        .iter()
        .filter(|(slot, _)| !gone.contains(slot))
        .collect();
    w.u32(figure_effects.len() as u32);
    for (slot, list) in figure_effects {
        w.u32(u32::from(*slot));
        put_effects(w, list);
    }
    w.u32(pump.cutscene.object_effects.len() as u32);
    for (id, list) in &pump.cutscene.object_effects {
        w.u32(*id);
        put_effects(w, list);
    }
    w.u32(pump.cutscene.world_effects.len() as u32);
    for ((x, y), list) in &pump.cutscene.world_effects {
        w.u32(u32::from(*x));
        w.u32(u32::from(*y));
        put_effects(w, list);
    }
    // The npc table as the scripts left it (a `ChangeOwner`/`ChangeRace`/`ChangeUnit` writes it).
    w.u32(pump.npc_records.len() as u32);
    for (npc, rec) in &pump.npc_records {
        w.u32(*npc);
        w.u32(u32::from(rec.cell.x));
        w.u32(u32::from(rec.cell.y));
        w.u32(u32::from(rec.unit));
        w.u8(rec.clan);
        w.u32(u32::from(rec.owner));
        w.u8(rec.race);
    }
    // The record of each npc the scripts vanished, for its spawn as itself.
    let figures: Vec<_> = pump
        .npc_figures
        .iter()
        .filter_map(|(npc, f)| {
            let mut raw = vec![0u8; sf_game::figure::ENGINE_RECORD_SIZE];
            f.write_engine_record(&mut raw).then_some((*npc, raw))
        })
        .collect();
    w.u32(figures.len() as u32);
    for (npc, raw) in figures {
        w.u32(npc);
        w.0.extend_from_slice(&raw);
    }
}

/// Read the tail; `None` for one that does not read (the rest of the blob stays good: the tail
/// is last, and what it holds is only what the run state had beyond the machines).
fn decode_tail(r: &mut Reader<'_>) -> Option<PumpTail> {
    let version = r.u8()?;
    if version != PUMP_TAIL_VERSION {
        return None;
    }
    let mut t = PumpTail::default();
    for _ in 0..r.u32()? {
        let slot = u16::try_from(r.u32()?).ok()?;
        t.non_persistent.insert(slot, u16::try_from(r.u32()?).ok()?);
    }
    for _ in 0..r.u32()? {
        let slot = u16::try_from(r.u32()?).ok()?;
        t.effects.insert(slot, get_effects(r)?);
    }
    for _ in 0..r.u32()? {
        let id = r.u32()?;
        t.object_effects.insert(id, get_effects(r)?);
    }
    for _ in 0..r.u32()? {
        let x = u16::try_from(r.u32()?).ok()?;
        let y = u16::try_from(r.u32()?).ok()?;
        t.world_effects.insert((x, y), get_effects(r)?);
    }
    for _ in 0..r.u32()? {
        let npc = r.u32()?;
        let cell = sf_game::Cell::new(u16::try_from(r.u32()?).ok()?, u16::try_from(r.u32()?).ok()?);
        let unit = u16::try_from(r.u32()?).ok()?;
        let clan = r.u8()?;
        let owner = u16::try_from(r.u32()?).ok()?;
        let race = r.u8()?;
        t.npc_records.insert(
            npc,
            crate::pump::NpcRecord {
                cell,
                unit,
                clan,
                owner,
                race,
            },
        );
    }
    for _ in 0..r.u32()? {
        let npc = r.u32()?;
        let raw = r.take(sf_game::figure::ENGINE_RECORD_SIZE)?;
        t.npc_figures
            .insert(npc, sf_game::Figure::from_engine_record(raw)?);
    }
    Some(t)
}

/// The script-database answers the conditions hold (SCRIPT-01-T3), after the pending actions.
/// A blob written before this section existed ends there and decodes to an empty cache.
fn encode_db(w: &mut Writer, db: &DbCache) {
    w.u32(db.len() as u32);
    for (key, entry) in db.iter() {
        match &key {
            DbKey::Var(scope, name) => {
                w.u8(0);
                let (tag, n) = match scope {
                    Scope::Global => (0, 0),
                    Scope::Npc(n) => (1, *n),
                    Scope::Player => (2, 0),
                    Scope::Seat(n) => (3, *n),
                };
                w.u8(tag);
                w.u32(n);
                w.u32(name.len() as u32);
                w.0.extend_from_slice(name.as_bytes());
            }
            DbKey::Quest(id) => {
                w.u8(1);
                w.u32(*id);
            }
            // Not iterated: the purse answer is the database server's cash cache, not the
            // variable cache a save keeps (SCRIPT-02-04; the player's purse is in SAVE-01-T4).
            DbKey::Purse => {}
        }
        match entry {
            DbEntry::Var(None) => w.u8(0),
            DbEntry::Var(Some(VarValue::Int(v))) => {
                w.u8(1);
                w.u64(*v as u64);
            }
            DbEntry::Var(Some(VarValue::Str(s))) => {
                w.u8(2);
                w.u32(s.len() as u32);
                w.0.extend_from_slice(s.as_bytes());
            }
            DbEntry::Var(Some(VarValue::Nil)) => w.u8(3),
            DbEntry::Quest(q) => {
                w.u8(4);
                w.u8(*q);
            }
            // Never iterated (see `DbKey::Purse`).
            DbEntry::Purse(_) => {}
        }
    }
}

fn decode_db(r: &mut Reader<'_>) -> Option<DbCache> {
    let mut db = DbCache::default();
    if r.0.is_empty() {
        return Some(db);
    }
    let n = r.u32()? as usize;
    for _ in 0..n {
        let key = match r.u8()? {
            0 => {
                let (tag, n) = (r.u8()?, r.u32()?);
                let scope = match tag {
                    0 => Scope::Global,
                    1 => Scope::Npc(n),
                    2 => Scope::Player,
                    _ => Scope::Seat(n),
                };
                let len = r.u32()? as usize;
                let name = String::from_utf8(r.take(len)?.to_vec()).ok()?;
                DbKey::Var(scope, name)
            }
            _ => DbKey::Quest(r.u32()?),
        };
        let entry = match r.u8()? {
            0 => DbEntry::Var(None),
            1 => DbEntry::Var(Some(VarValue::Int(r.u64()? as i64))),
            2 => {
                let len = r.u32()? as usize;
                DbEntry::Var(Some(VarValue::Str(
                    String::from_utf8(r.take(len)?.to_vec()).ok()?,
                )))
            }
            3 => DbEntry::Var(Some(VarValue::Nil)),
            _ => DbEntry::Quest(r.u8()?),
        };
        db.insert(key, entry);
    }
    Some(db)
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
        s.push(char::from_digit(u32::from(b & 15), 16).unwrap_or('0'));
    }
    s
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(2) {
        return None;
    }
    b.chunks(2)
        .map(|p| {
            let hi = char::from(*p.first()?).to_digit(16)?;
            let lo = char::from(*p.get(1)?).to_digit(16)?;
            u8::try_from(hi * 16 + lo).ok()
        })
        .collect()
}

/// Apply a [`PUMP_VAR`] blob. A blob this build cannot read is ignored (the run starts cold),
/// never half-applied.
fn decode_pump(api: &mut ScriptApi, order: &[NodeId], blob: &[u8]) -> Option<()> {
    let mut r = Reader(blob);
    if r.take(4)? != PUMP_MAGIC {
        return None;
    }
    let (has_anchor, anchor) = (r.u8()?, r.u64()?);
    let rng = r.u64()?;
    let last_tick = r.u64()?;
    let n = r.u32()? as usize;
    let mut node_rows = Vec::new();
    for _ in 0..n {
        let ord = r.u32()? as usize;
        let cache = match r.u8()? {
            0 => None,
            1 => Some(false),
            _ => Some(true),
        };
        let (has_stamp, stamp) = (r.u8()?, r.u64()?);
        let (has_latch, latch) = (r.u8()?, r.u64()?);
        node_rows.push((
            ord,
            cache,
            (has_stamp != 0).then_some(stamp),
            (has_latch != 0).then_some(latch),
        ));
    }
    let pending_n = r.u32()? as usize;
    let mut pending_hdr = Vec::new();
    for _ in 0..pending_n {
        pending_hdr.push((r.u64()?, r.u32()?));
    }
    let table_len = r.u32()? as usize;
    let table = GdStateMachineTable::decode(r.take(table_len)?, GD_STATE_MACHINES_VERSION).ok()?;
    let actions: Vec<&GdAction> = table
        .entries
        .first()?
        .machine
        .states
        .first()?
        .transitions
        .iter()
        .filter_map(|t| t.actions.first())
        .collect();
    if actions.len() != pending_hdr.len() {
        return None;
    }
    let db = decode_db(&mut r)?;
    let trailer = if r.0.is_empty() {
        None
    } else {
        Some((r.u32()?, r.u64()?))
    };
    let host = if r.0.is_empty() {
        None
    } else {
        Some((r.u64()?, r.u64()?))
    };
    // The tail (SAVE-01-R10); an older blob has none, a tail that does not read is left out.
    let tail = if r.0.is_empty() {
        None
    } else {
        decode_tail(&mut r)
    };

    let mut sh = api.sh.borrow_mut();
    for (ord, cache, stamp, latch) in node_rows {
        let id = *order.get(ord)?;
        let node = sh.model.node_mut(id)?;
        node.cache = cache;
        node.stamp = stamp;
        node.latch = latch;
        if latch.is_some() {
            sh.model.latched.push(id);
        }
    }
    let mut pending = Vec::new();
    let mut scratch = Vec::new();
    for ((due, npc), action) in pending_hdr.into_iter().zip(actions) {
        let node = import_action(&mut sh.model, npc, action, &mut scratch);
        pending.push(Pending { due, node, npc });
    }
    drop(sh);
    api.pump.pending = pending;
    api.pump.db = db;
    api.pump.anchor = (has_anchor != 0).then_some(anchor);
    api.pump.rng = rng;
    api.pump.last_tick = last_tick;
    if let Some((spawn_state, experience)) = trailer {
        api.pump.spawn_state = spawn_state;
        api.pump.experience = experience;
    }
    if let Some((lua_rng, clock)) = host {
        api.st.borrow_mut().set_rng(lua_rng);
        api.st.borrow_mut().set_clock(f64::from_bits(clock));
    }
    if let Some(tail) = tail {
        api.pump.non_persistent = tail.non_persistent;
        api.pump.cutscene.effects = tail.effects;
        api.pump.cutscene.object_effects = tail.object_effects;
        api.pump.cutscene.world_effects = tail.world_effects;
        api.pump.npc_records = tail.npc_records;
        api.pump.npc_figures = tail.npc_figures;
    }
    Some(())
}

// ---------------------------------------------------------------------------------------------
// Variables
// ---------------------------------------------------------------------------------------------

fn export_vars(vars: &Vars) -> ScriptVarTable {
    let mut rows = Vec::new();
    for (scope, name, value) in vars.iter() {
        let player = vars.player_of_scope(*scope);
        rows.push(match value {
            VarValue::Int(v) => script_var_row(player, name, ScriptVarKind::Int, *v as i32, ""),
            VarValue::Str(s) => script_var_row(player, name, ScriptVarKind::String, 0, s),
            VarValue::Nil => script_var_row(player, name, ScriptVarKind::Nil, 0, ""),
        });
    }
    // The engine's table is ordered by player, then name.
    rows.sort_by(|a, b| (a.player, &a.name).cmp(&(b.player, &b.name)));
    ScriptVarTable { rows }
}

fn import_vars(vars: &mut Vars, table: &ScriptVarTable) {
    // The active player is the first non-zero player the table names, unless the quest book
    // already said so.
    for row in &table.rows {
        let scope = vars.scope_of_player(row.player);
        let value = match row.kind {
            ScriptVarKind::Nil => VarValue::Nil,
            ScriptVarKind::Int => VarValue::Int(i64::from(row.int_value)),
            ScriptVarKind::String => VarValue::Str(row.string_value.clone()),
        };
        vars.set(scope, &row.name, value);
    }
}

// ---------------------------------------------------------------------------------------------
// The API
// ---------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------
// The mod event state (chunk 0xF043, EVENTS-01 4.6)
// ---------------------------------------------------------------------------------------------

/// The save section id OpenForce keeps the mod event state under (dump slot 0, version 1;
/// reserved by SAVE-01 "OpenForce-owned chunk ids").
pub const MOD_STATE_CHUNK: u16 = 0xF043;
const MOD_STATE_VERSION: u8 = 1;
use sf_lua::Value;
use std::rc::Rc;
const STATE_DEPTH: usize = 32;

fn put_bytes(w: &mut Writer, b: &[u8]) -> Result<(), PersistError> {
    let n = u32::try_from(b.len()).map_err(|_| "Events.State: a string is too long".to_string())?;
    w.u32(n);
    w.0.extend_from_slice(b);
    Ok(())
}

fn put_value(w: &mut Writer, v: &Value, depth: usize) -> Result<(), PersistError> {
    match v {
        Value::Nil => w.u8(0),
        Value::Bool(b) => {
            w.u8(1);
            w.u8(u8::from(*b));
        }
        Value::Number(n) => {
            w.u8(2);
            w.u64(n.to_bits());
        }
        Value::Int(i) => {
            w.u8(3);
            w.u64(*i as u64);
        }
        Value::Str(s) => {
            w.u8(4);
            put_bytes(w, s)?;
        }
        Value::Table(t) => {
            if depth >= STATE_DEPTH {
                return Err(format!(
                    "Events.State: nested deeper than {STATE_DEPTH} tables (a cycle?)"
                ));
            }
            let pairs = t.borrow().pairs();
            w.u8(5);
            let n = u32::try_from(pairs.len()).map_err(|_| "Events.State: too big".to_string())?;
            w.u32(n);
            for (k, val) in &pairs {
                if matches!(k, Value::Table(_) | Value::Function(_) | Value::UserData(_)) {
                    return Err("Events.State: a table or function used as a key".to_string());
                }
                put_value(w, k, depth + 1)?;
                put_value(w, val, depth + 1)?;
            }
        }
        Value::Function(_) | Value::UserData(_) => {
            return Err(format!(
                "Events.State holds a {}; only nil, boolean, number, string and tables of those \
                 can be saved (EVENTS-01 4.6)",
                v.type_name()
            ));
        }
    }
    Ok(())
}

fn get_value(r: &mut Reader<'_>, depth: usize) -> Option<Value> {
    Some(match r.u8()? {
        0 => Value::Nil,
        1 => Value::Bool(r.u8()? != 0),
        2 => Value::Number(f64::from_bits(r.u64()?)),
        3 => Value::Int(r.u64()? as i64),
        4 => {
            let n = usize::try_from(r.u32()?).ok()?;
            Value::Str(Rc::new(r.take(n)?.to_vec()))
        }
        5 => {
            if depth >= STATE_DEPTH {
                return None;
            }
            let n = usize::try_from(r.u32()?).ok()?;
            // Every entry takes at least two bytes: a count beyond that is a corrupt chunk.
            if n > r.0.len() / 2 {
                return None;
            }
            let table = sf_lua::Table::shared();
            for _ in 0..n {
                let k = get_value(r, depth + 1)?;
                let v = get_value(r, depth + 1)?;
                table.borrow_mut().raw_set(k, v).ok()?;
            }
            Value::Table(table)
        }
        _ => return None,
    })
}

impl ScriptApi {
    /// The mod event state for chunk [`MOD_STATE_CHUNK`]: the `Events.State` table and each
    /// handler's error count and switched-off flag, keyed by registration handle. Registrations
    /// are not saved: the mods' event scripts run again on load (EVENTS-01 4.6). `Ok(None)` when
    /// there is nothing to keep (no state, no handler in trouble), so a mod-free save is unchanged.
    pub fn export_mod_state(&self) -> Result<Option<Vec<u8>>, PersistError> {
        let state = Value::Table(Rc::clone(&self.sh.borrow().event_state));
        let states = self.events.handler_states(&self.before.borrow());
        let empty = matches!(&state, Value::Table(t) if t.borrow().is_empty());
        let (rng, seed) = {
            let sh = self.sh.borrow();
            (
                sh.event_rng,
                0x9E37_79B9_7F4A_7C15u64.wrapping_mul(u64::from(sh.platform).max(1)),
            )
        };
        if empty && states.is_empty() && rng == seed {
            return Ok(None);
        }
        let mut w = Writer(Vec::new());
        w.u8(MOD_STATE_VERSION);
        put_value(&mut w, &state, 0)?;
        let n = u32::try_from(states.len()).map_err(|_| "too many handlers".to_string())?;
        w.u32(n);
        for (handle, errors, off) in states {
            w.u64(handle);
            w.u32(errors);
            w.u8(u8::from(off));
        }
        // The mod's Events.Random word, after the handler rows (a save without it reseeds).
        w.u64(rng);
        Ok(Some(w.0))
    }

    /// Load the chunk [`MOD_STATE_CHUNK`] wrote. Call it after the platform load, so the event
    /// scripts have registered their handlers; the error counts wait for their handles. A bad or
    /// newer chunk is refused by name and leaves the mod state empty.
    pub fn import_mod_state(&mut self, bytes: &[u8]) -> Result<(), PersistError> {
        let mut r = Reader(bytes);
        let version = r.u8().ok_or("the mod state chunk is empty")?;
        if version != MOD_STATE_VERSION {
            return Err(format!(
                "the mod state chunk is version {version}; this build reads {MOD_STATE_VERSION}"
            ));
        }
        let bad = || "the mod state chunk is damaged".to_string();
        let Some(Value::Table(state)) = get_value(&mut r, 0) else {
            return Err(bad());
        };
        let n = usize::try_from(r.u32().ok_or_else(bad)?).map_err(|_| bad())?;
        if n > r.0.len() / 13 {
            return Err(bad());
        }
        let mut states = Vec::with_capacity(n);
        for _ in 0..n {
            let handle = r.u64().ok_or_else(bad)?;
            let errors = r.u32().ok_or_else(bad)?;
            let off = r.u8().ok_or_else(bad)? != 0;
            states.push((handle, errors, off));
        }
        // The RNG word follows the rows; an older chunk lacks it and keeps the platform seed.
        let rng = r.u64();
        // The table object stays (scripts hold `Events.State`); its contents are replaced.
        let live = Rc::clone(&self.sh.borrow().event_state);
        let keys: Vec<Value> = live.borrow().pairs().into_iter().map(|(k, _)| k).collect();
        for k in keys {
            live.borrow_mut()
                .raw_set(k, Value::Nil)
                .map_err(|_| bad())?;
        }
        let pairs = state.borrow().pairs();
        for (k, v) in pairs {
            live.borrow_mut().raw_set(k, v).map_err(|_| bad())?;
        }
        if let Some(rng) = rng.filter(|w| *w != 0) {
            self.sh.borrow_mut().event_rng = rng;
        }
        self.events.restore_states(states);
        Ok(())
    }
}

impl ScriptApi {
    /// The figures the scripts made with `Spawn{NotPersistant = TRUE}` (the engine's
    /// "KillOnExit"): figure slot and the unit it was made as. A map being left does not keep
    /// them (SAVE-01-R10); the host's dump capture takes this list.
    pub fn non_persistent_figures(&self) -> Vec<(u16, u16)> {
        self.pump
            .non_persistent
            .iter()
            .map(|(slot, unit)| (*slot, *unit))
            .collect()
    }

    /// Everything a save keeps of the scripts: the machine table (with each machine's active
    /// state), the script variables and the quest book. The host's own run state rides along as
    /// one extra variable ([`PUMP_VAR`]).
    pub fn export_chunks(&self) -> Result<ScriptChunks, PersistError> {
        self.export_chunks_leaving(&[])
    }

    /// [`ScriptApi::export_chunks`] for a map being left: `gone` are the figure slots the map's
    /// dump does not carry (the avatar and its companions, who go with the player), so nothing
    /// the run state keys by them is written (SAVE-01-R10).
    pub fn export_chunks_leaving(&self, gone: &[u16]) -> Result<ScriptChunks, PersistError> {
        let platform = self.sh.borrow().platform;
        let (machines, mut vars, quests) = {
            let sh = self.sh.borrow();
            (
                export_table(&sh.model, platform)?,
                export_vars(&sh.vars),
                sh.vars.quest_book(),
            )
        };
        let blob = hex(&encode_pump(self, gone)?);
        vars.rows
            .push(script_var_row(0, PUMP_VAR, ScriptVarKind::String, 0, &blob));
        vars.rows
            .sort_by(|a, b| (a.player, &a.name).cmp(&(b.player, &b.name)));
        Ok(ScriptChunks {
            machines,
            vars,
            quests,
        })
    }

    /// The classes of the live nodes that have no save layout in the class table (a node built
    /// by the Lua helpers of such a class cannot be exported).
    pub fn unmapped_classes(&self) -> Vec<String> {
        let sh = self.sh.borrow();
        let mut out = BTreeSet::new();
        for id in node_order(&sh.model) {
            let Some(n) = sh.model.node(id) else { continue };
            if n.saved.is_none() && !is_logical(&n.class) && spec_of_class(&n.class).is_none() {
                out.insert(n.class.clone());
            }
        }
        out.into_iter().collect()
    }

    /// The player database's part of the script state (CAMPAIGN-01-12): the script variables and
    /// the quest book. The machines belong to their map and stay behind with it.
    pub fn export_player_state(&self) -> ScriptChunks {
        let sh = self.sh.borrow();
        ScriptChunks {
            machines: GdStateMachineTable {
                version: GD_STATE_MACHINES_VERSION,
                entries: Vec::new(),
            },
            vars: export_vars(&sh.vars),
            quests: sh.vars.quest_book(),
        }
    }

    /// Put a carried player state (variables and quest book) into a host whose platform has not
    /// run its scripts yet: the platform's `nXXXX.lua` files then act on the player's state, as
    /// they do on a load (CAMPAIGN-01-12). Nothing of the map's machines is touched.
    pub fn import_player_state(&mut self, state: &ScriptChunks) {
        let mut sh = self.sh.borrow_mut();
        if state.quests.rows.is_empty() {
            if let Some(p) = state.vars.rows.iter().map(|r| r.player).find(|&p| p != 0) {
                sh.vars.set_player(p);
            }
        }
        import_vars(&mut sh.vars, &state.vars);
        sh.vars.load_quest_book(state.quests.clone());
    }

    /// Rebuild the scripts from a save's chunks, as a load does: the machines come from the
    /// table (no `nXXXX.lua` runs), the variables and the quest book from their chunks. The
    /// platform counts as loaded, so [`ScriptApi::pump`] goes straight on.
    pub fn import_chunks(&mut self, chunks: &ScriptChunks) -> Result<(), PersistError> {
        // Build on the side and swap in at the end, so a refused chunk leaves the host as it was.
        let mut model = Model::default();
        let mut vars = Vars::default();
        vars.load_quest_book(chunks.quests.clone());
        if chunks.quests.rows.is_empty() {
            if let Some(p) = chunks.vars.rows.iter().map(|r| r.player).find(|&p| p != 0) {
                vars.set_player(p);
            }
        }
        import_vars(&mut vars, &chunks.vars);
        let blob = match vars.get(Scope::Global, PUMP_VAR) {
            Some(VarValue::Str(s)) => unhex(s),
            _ => None,
        };
        vars.reset(Scope::Global, PUMP_VAR);
        let order = import_table(&mut model, &chunks.machines)?;
        {
            let mut sh = self.sh.borrow_mut();
            sh.model = model;
            sh.vars = vars;
        }
        self.pump = self.pump.cold_keeping_setup();
        self.loaded = true;
        if let Some(blob) = blob {
            // A blob that does not apply leaves a cold start, never a half-applied one.
            let before = self.sh.borrow().model.nodes.len();
            if decode_pump(self, &order, &blob).is_none() {
                let mut sh = self.sh.borrow_mut();
                sh.model.nodes.truncate(before);
                for n in &mut sh.model.nodes {
                    n.cache = None;
                    n.stamp = None;
                    n.latch = None;
                }
                drop(sh);
                self.pump = self.pump.cold_keeping_setup();
            }
        }
        self.pump.restore_leaves = true;
        self.pump.lost_npc_check = true;
        Ok(())
    }
}

/// The npcs of the map's table whose script exists (`scripted`, [`ScriptApi::script_npcs`]) but
/// whose machine a restored table lacks (SCRIPT-01-45). The engine builds one machine per placed
/// npc with a script when a platform first loads (SCRIPT-01-04) and a dump carries the whole
/// table from then on, so a table that lacks some was made by a host that started the map half
/// (r67: Liannon with 36 of its 71 machines, Greyfell with 41 of 120). Empty for a whole table.
pub fn missing_npc_machines(
    machines: &GdStateMachineTable,
    scripted: &[u32],
    placements: &[crate::loader::NpcPlacement],
) -> Vec<u32> {
    let have: BTreeSet<u32> = machines
        .entries
        .iter()
        .map(|e| e.machine.words[1])
        .collect();
    let scripted: BTreeSet<u32> = scripted.iter().copied().collect();
    placements
        .iter()
        .map(|p| p.npc_id)
        .filter(|npc| *npc > 22 && scripted.contains(npc) && !have.contains(npc))
        .collect()
}

/// Add to `machines` the machines of `fresh` (the table of the same platform loaded afresh, as
/// its first load builds it) whose npc is in `npcs`, with entry ids after the table's own. The
/// grafted machines stand where the first load leaves them (their `_INIT` state) and run their
/// init on the next pump against the player's state as it is now. Returns how many were added.
pub fn graft_machines(
    machines: &mut GdStateMachineTable,
    fresh: &GdStateMachineTable,
    npcs: &[u32],
) -> usize {
    let wanted: BTreeSet<u32> = npcs.iter().copied().collect();
    let mut next = machines
        .entries
        .iter()
        .map(|e| e.id)
        .max()
        .map_or(0, |m| m.saturating_add(1));
    let mut added = 0;
    for entry in &fresh.entries {
        if !wanted.contains(&entry.machine.words[1]) {
            continue;
        }
        let mut entry = entry.clone();
        entry.id = next;
        entry.words[0] = next;
        entry.machine.header[1] = next;
        next = next.saturating_add(1);
        machines.entries.push(entry);
        added += 1;
    }
    added
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod rest239_specs {
    use super::*;
    use crate::model::{Node, Val};

    fn node(class: &str, args: &[f64]) -> Node {
        Node {
            class: class.to_string(),
            args: args.iter().map(|n| Val::Num(*n)).collect(),
            facts: crate::pump::facts_of(class),
            negated: false,
            interval: None,
            owner_npc: 0,
            cache: None,
            stamp: None,
            units: Vec::new(),
            latch: None,
            talk: None,
            saved: None,
        }
    }

    /// Rest239: the four save classes the class table lacked (SCript-01-44/SCRIPT-02) keep
    /// their constructor args on export and read them back on import.
    #[test]
    fn the_four_restored_classes_keep_their_args() {
        let cond = spec_of_class("CGdsPlayerHasAttrib").unwrap();
        assert_eq!((cond.tag, cond.cond, cond.interval), (29, true, 60));
        let fields = body_from_args(cond, &node("CGdsPlayerHasAttrib", &[5.0, 20.0, 1.0]));
        assert_eq!(
            fields,
            [GdField::Word(5), GdField::Word(20), GdField::Word(1)]
        );
        let mut back = node("CGdsPlayerHasAttrib", &[]);
        args_from_body(cond, &fields, &mut back);
        assert_eq!(back.args.len(), 3);
        assert_eq!(back.arg(0).num(), Some(5.0));
        assert_eq!(back.arg(1).num(), Some(20.0));
        assert_eq!(back.arg(2).num(), Some(1.0));

        let cases: Vec<(&str, u32, Vec<f64>, Vec<GdField>)> = vec![
            (
                "CGdsAttackWave",
                4,
                vec![1.0, 2.0, 50.0],
                vec![GdField::Byte(1), GdField::Byte(2), GdField::Byte(50)],
            ),
            (
                "CGdsFigureSetAnimType",
                21,
                vec![123.0, 7.0],
                vec![GdField::Word(123), GdField::Byte(7)],
            ),
            (
                "CGdsAddBindPoint",
                53,
                vec![188.0, 291.0],
                vec![GdField::Half(188), GdField::Half(291)],
            ),
        ];
        for (class, tag, args, want) in cases {
            let spec = spec_of_class(class).unwrap();
            assert_eq!((spec.tag, spec.cond), (tag, false), "{class}");
            let fields = body_from_args(spec, &node(class, &args));
            assert_eq!(fields, want, "{class}");
            let mut back = node(class, &[]);
            args_from_body(spec, &fields, &mut back);
            let got: Vec<Option<f64>> = back.args.iter().map(Val::num).collect();
            let expected: Vec<Option<f64>> = args.iter().map(|n| Some(*n)).collect();
            assert_eq!(got, expected, "{class}");
        }
    }

    fn collect_lua_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                collect_lua_files(&path, out);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
            {
                out.push(path);
            }
        }
    }

    fn lua_sources_root() -> Option<std::path::PathBuf> {
        if let Some(root) = std::env::var_os("SPELLFORCE_LUA")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        {
            if root.join("script").is_dir() {
                return Some(root);
            }
        }
        if let Some(root) = std::env::var_os("SPELLFORCE_LUA_SOURCES")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        {
            if root.join("script").is_dir() {
                return Some(root);
            }
        }
        if let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        {
            let root = corpus
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join("lua_sources");
            if root.join("script").is_dir() {
                return Some(root);
            }
        }
        let fallback =
            std::path::PathBuf::from(r"D:\spellforce_reconstruction\game_data\lua_sources");
        fallback.join("script").is_dir().then_some(fallback)
    }

    /// Every `CGds<Name>:new` / `CGds<Name>.new` construction in a Lua source.
    fn constructed_classes(text: &str) -> Vec<String> {
        let bytes = text.as_bytes();
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(rel) = text[at..].find("CGds") {
            let start = at + rel;
            at = start + 4;
            let mut end = start + 4;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let mut p = end;
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if p + 4 <= bytes.len()
                && matches!(bytes[p], b':' | b'.')
                && &bytes[p + 1..p + 4] == b"new"
            {
                out.push(text[start..end].to_string());
            }
        }
        out
    }

    /// Rest239 round 2: every condition and action class the shipped Lua constructs has a save
    /// layout in `SPECS` (or is a logical condition, handled as a nested pair).
    #[test]
    fn every_class_the_shipped_scripts_construct_has_a_spec() {
        let Some(root) = lua_sources_root() else {
            eprintln!("SKIP: no shipped lua_sources root for the persist class scan");
            return;
        };
        let mut files = Vec::new();
        collect_lua_files(&root, &mut files);
        let mut seen = std::collections::BTreeSet::new();
        for file in files {
            let Ok(bytes) = std::fs::read(&file) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            for class in constructed_classes(&text) {
                seen.insert(class);
            }
        }
        assert!(
            seen.len() >= 100,
            "expected the shipped class set, found {}",
            seen.len()
        );
        let mut missing = Vec::new();
        for class in &seen {
            if !is_logical(class) && spec_of_class(class).is_none() {
                missing.push(class.clone());
            }
        }
        assert!(
            missing.is_empty(),
            "shipped scripts construct classes with no persist SPECS entry: {missing:?}"
        );
    }
}
