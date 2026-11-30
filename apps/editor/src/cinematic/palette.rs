// SPDX-License-Identifier: GPL-3.0-or-later
//! The block palette: every action the shipped cutscenes put in a timed step, with the
//! parameters its form asks for, the track it lives on, and the presets built from the patterns
//! the shipped scenes repeat (`docs/spec/CUTSCENE-01.md` CUTSCENE-01-25).
//!
//! The list is the census of the 128 shipped scenes (`census.rs`, which a test compares with this
//! table): an action that no shipped step uses is not a block. The shipped scripts have no fade,
//! no music cue and no timed wait of their own - a step's key *is* the wait, and
//! `WaitForEndOfSpeech` holds the next step until the running line ends - so the palette does not
//! invent any; the camera is `ExecuteCameraScript` naming a program, and the "talk animation" is
//! `TalkAnimPlay`/`TalkAnimStop`.

use super::model::TrackKind;
use super::writer::{Call, ItemDoc, ValueDoc};

/// The palette's groups, in the order the bar lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Camera,
    Actors,
    Speech,
    EffectsAndSound,
    World,
    Story,
}

impl Group {
    pub const ALL: [Group; 6] = [
        Group::Camera,
        Group::Actors,
        Group::Speech,
        Group::EffectsAndSound,
        Group::World,
        Group::Story,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Camera => "Camera",
            Group::Actors => "Actors",
            Group::Speech => "Speech",
            Group::EffectsAndSound => "Effects and sound",
            Group::World => "World",
            Group::Story => "Story and flags",
        }
    }
}

/// What a parameter holds, which decides the form control and the written value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// An NPC id; the form picks it by name.
    Actor,
    /// A number.
    Number,
    /// A map cell's x coordinate; the form can take it from the scene view.
    CellX,
    /// A map cell's y coordinate.
    CellY,
    /// A quoted string.
    Text,
    /// A bare word; the options are the shipped spellings, others are accepted.
    Choice(&'static [&'static str]),
    /// `TRUE` / `FALSE`.
    Flag,
    /// The camera program the step runs (a bare word naming a global).
    Program,
}

/// One parameter of an action.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    /// The value a new block starts with ("" = must be filled in; an actor block takes its track's).
    pub default: &'static str,
    /// Whether the shipped scenes always give it (a missing required value is refused).
    pub required: bool,
}

/// An action kind of the palette.
#[derive(Clone, Copy, Debug)]
pub struct Kind {
    /// The action's name as the script spells it.
    pub name: &'static str,
    /// The plain-English name on the block.
    pub label: &'static str,
    pub group: Group,
    pub tip: &'static str,
    pub fields: &'static [Field],
    /// How often the 128 shipped scenes use it in a timed step / in the begin actions.
    pub steps: u32,
    pub begin: u32,
    /// The field holding a length and how many of its units make one GD step (1/10 s).
    pub length: Option<(&'static str, f64)>,
    /// Written without braces (`WaitForEndOfSpeech`).
    pub bare: bool,
}

const fn f(
    name: &'static str,
    label: &'static str,
    kind: FieldKind,
    default: &'static str,
) -> Field {
    Field {
        name,
        label,
        kind,
        default,
        required: true,
    }
}

const fn opt(
    name: &'static str,
    label: &'static str,
    kind: FieldKind,
    default: &'static str,
) -> Field {
    Field {
        name,
        label,
        kind,
        default,
        required: false,
    }
}

const NPC: Field = f("NpcId", "Actor", FieldKind::Actor, "");
const X: Field = f("X", "Cell x", FieldKind::CellX, "0");
const Y: Field = f("Y", "Cell y", FieldKind::CellY, "0");
const NAME: Field = f("Name", "Flag name", FieldKind::Text, "");
const WALK: &[&str] = &["Walk", "Run"];
const GOTO_MODE: &[&str] = &["GotoNormal", "GotoContinuous", "GotoForced"];
const TARGET_TYPE: &[&str] = &["World", "Figure", "Object", "Area"];
const DIRECTION: &[&str] = &[
    "North",
    "NorthEast",
    "East",
    "SouthEast",
    "South",
    "SouthWest",
    "West",
    "NorthWest",
];
const QUEST_STATE: &[&str] = &[
    "StateUnknown",
    "StateActive",
    "StateSolved",
    "StateUnsolvable",
    "StateKnown",
];
const COLOURS: &[&str] = &[
    "ColorDarkOrange",
    "ColorWhite",
    "ColorYellow",
    "ColorRed",
    "ColorLightBlue",
    "ColorPink",
    "ColorGreen",
];
const SIDES: &[&str] = &["SideLight", "SideDark"];
const GOODS: &[&str] = &[
    "GoodIron",
    "GoodStone",
    "GoodMithril",
    "GoodFood",
    "GoodBoard",
    "GoodManaElixir",
    "GoodManaHerb",
];
const GIVE: &[&str] = &["Give", "Take", "Exchange"];

#[rustfmt::skip]
macro_rules! kind {
    ($name:expr, $label:expr, $group:expr, $tip:expr, $fields:expr, $steps:expr, $begin:expr) => {
        Kind { name: $name, label: $label, group: $group, tip: $tip, fields: $fields,
               steps: $steps, begin: $begin, length: None, bare: false }
    };
}

/// Every block kind, most used first within its group.
pub const KINDS: &[Kind] = &[
    // ------------------------------------------------------------------ camera
    kind!(
        "ExecuteCameraScript",
        "Camera flight",
        Group::Camera,
        "Runs a camera program (a flight along a spline) from this moment.",
        &[f("Script", "Camera program", FieldKind::Program, "")],
        954,
        0
    ),
    // ------------------------------------------------------------------ actors
    kind!(
        "Goto",
        "Walk to a point",
        Group::Actors,
        "The actor walks or runs to a cell. Range is how close counts as arrived.",
        &[
            NPC,
            X,
            Y,
            opt("WalkMode", "Pace", FieldKind::Choice(WALK), "Walk"),
            opt(
                "GotoMode",
                "Goto mode",
                FieldKind::Choice(GOTO_MODE),
                "GotoNormal"
            ),
            opt("Range", "Arrive within", FieldKind::Number, "1"),
            opt("XRand", "Random x spread", FieldKind::Number, "0"),
            opt("YRand", "Random y spread", FieldKind::Number, "0")
        ],
        767,
        38
    ),
    kind!(
        "LookAtFigure",
        "Turn to an actor",
        Group::Actors,
        "The actor turns toward another actor (0 is the avatar).",
        &[NPC, f("Target", "Look at", FieldKind::Actor, "0")],
        1178,
        10
    ),
    kind!(
        "LookAtDirection",
        "Turn to a direction",
        Group::Actors,
        "The actor turns toward a compass direction.",
        &[
            NPC,
            f(
                "Direction",
                "Direction",
                FieldKind::Choice(DIRECTION),
                "South"
            )
        ],
        125,
        15
    ),
    kind!(
        "Follow",
        "Follow an actor",
        Group::Actors,
        "The actor follows another actor.",
        &[NPC, f("Target", "Follow", FieldKind::Actor, "0")],
        31,
        0
    ),
    kind!(
        "Stop",
        "Stop",
        Group::Actors,
        "The actor stops what it is doing.",
        &[NPC],
        2,
        0
    ),
    kind!(
        "HoldPosition",
        "Hold position",
        Group::Actors,
        "The actor stays where it is.",
        &[NPC, opt("FreeWill", "Free will", FieldKind::Flag, "FALSE")],
        3,
        0
    ),
    kind!(
        "TalkAnimPlay",
        "Start talk animation",
        Group::Actors,
        "The actor moves its mouth and hands as if talking until it is stopped.",
        &[NPC],
        1,
        0
    ),
    kind!(
        "TalkAnimStop",
        "Stop talk animation",
        Group::Actors,
        "Ends the talk animation.",
        &[NPC],
        1,
        1
    ),
    kind!(
        "AttackTarget",
        "Attack",
        Group::Actors,
        "The actor attacks another actor.",
        &[
            NPC,
            f("Target", "Target", FieldKind::Actor, "0"),
            opt("FriendlyFire", "Friendly fire", FieldKind::Flag, "FALSE")
        ],
        54,
        0
    ),
    kind!(
        "CastSpell",
        "Cast a spell",
        Group::Actors,
        "The actor casts a spell at an actor or a point.",
        &[
            NPC,
            f("Spell", "Spell id", FieldKind::Number, "1"),
            f(
                "TargetType",
                "Target is",
                FieldKind::Choice(TARGET_TYPE),
                "World"
            ),
            opt("Target", "Target actor", FieldKind::Actor, "0"),
            X,
            Y
        ],
        49,
        0
    ),
    kind!(
        "Spawn",
        "Spawn a unit",
        Group::Actors,
        "A unit appears at a cell.",
        &[f("UnitId", "Unit id", FieldKind::Number, "1"), X, Y],
        21,
        0
    ),
    kind!(
        "Vanish",
        "Make vanish",
        Group::Actors,
        "The actor disappears without a trace.",
        &[NPC],
        17,
        0
    ),
    kind!(
        "Kill",
        "Kill",
        Group::Actors,
        "The actor dies.",
        &[NPC],
        12,
        0
    ),
    // Not in any shipped timed step (the one tutorial scene writes the constructor call
    // `CGdsFigureSetHealth:new(npc, hp)` directly); the table form is the script API's own
    // wrapper (`GdsActions.lua` SetHealth -> 0x006FCE00), which a step accepts like any action.
    kind!(
        "SetHealth",
        "Set health",
        Group::Actors,
        "Sets the actor's current hit points (or, with Decrease, takes that many away).",
        &[
            NPC,
            f("HitPoints", "Hit points", FieldKind::Number, "1"),
            opt("Decrease", "Take away instead", FieldKind::Flag, "FALSE")
        ],
        0,
        0
    ),
    kind!(
        "ChangeRace",
        "Change race",
        Group::Actors,
        "The actor changes to another race's side.",
        &[NPC, f("Race", "Race id", FieldKind::Number, "1")],
        74,
        2
    ),
    kind!(
        "ChangeUnit",
        "Change unit",
        Group::Actors,
        "The actor becomes another unit type.",
        &[NPC, f("Unit", "Unit id", FieldKind::Number, "1")],
        3,
        0
    ),
    kind!(
        "ChangeFigureOwner",
        "Change owner",
        Group::Actors,
        "The actor changes to another player.",
        &[NPC],
        2,
        0
    ),
    kind!(
        "TeleportAvatar",
        "Teleport the avatar",
        Group::Actors,
        "The avatar jumps to a cell.",
        &[X, Y],
        15,
        3
    ),
    kind!(
        "SetNoFightFlagTrue",
        "Forbid fighting",
        Group::Actors,
        "The actor will not fight.",
        &[NPC],
        98,
        177
    ),
    kind!(
        "SetNoFightFlagFalse",
        "Allow fighting",
        Group::Actors,
        "The actor fights again.",
        &[NPC],
        207,
        0
    ),
    kind!(
        "SetFreezeFlagTrue",
        "Freeze",
        Group::Actors,
        "The actor stands frozen.",
        &[NPC],
        11,
        0
    ),
    kind!(
        "SetFreezeFlagFalse",
        "Unfreeze",
        Group::Actors,
        "The actor moves again.",
        &[NPC],
        7,
        0
    ),
    kind!(
        "SetDialogType",
        "Set dialogue type",
        Group::Actors,
        "The kind of conversation the actor offers.",
        &[
            NPC,
            f(
                "Type",
                "Type",
                FieldKind::Choice(&["MainQuest", "SideQuest"]),
                "SideQuest"
            )
        ],
        3,
        0
    ),
    // ------------------------------------------------------------------ speech
    kind!(
        "CutSceneSay",
        "Say a line",
        Group::Speech,
        "A subtitle and its speech. The tag names the text-table row and the speech file.",
        &[
            NPC,
            opt("Tag", "Text tag", FieldKind::Text, ""),
            opt("String", "Text", FieldKind::Text, "Hello."),
            opt(
                "Color",
                "Colour",
                FieldKind::Choice(COLOURS),
                "ColorDarkOrange"
            )
        ],
        1124,
        0
    ),
    Kind {
        bare: true,
        ..kind!(
            "WaitForEndOfSpeech",
            "Wait for the line to end",
            Group::Speech,
            "The next step starts only after the running line has ended.",
            &[],
            1172,
            0
        )
    },
    kind!(
        "EnableDialog",
        "Enable dialogue",
        Group::Speech,
        "The actor offers a conversation.",
        &[NPC, opt("Important", "Important", FieldKind::Flag, "FALSE")],
        22,
        1
    ),
    kind!(
        "RemoveDialog",
        "Remove dialogue",
        Group::Speech,
        "The actor no longer offers a conversation.",
        &[NPC],
        11,
        21
    ),
    // ------------------------------------------------------------------ effects and sound
    Kind {
        length: Some(("Length", 100.0)),
        ..kind!(
            "SetEffect",
            "Play an effect",
            Group::EffectsAndSound,
            "A particle effect on an actor or a cell. Length is in milliseconds.",
            &[
                f("Effect", "Effect name", FieldKind::Text, ""),
                f("Length", "Length (ms)", FieldKind::Number, "3000"),
                f(
                    "TargetType",
                    "Target is",
                    FieldKind::Choice(TARGET_TYPE),
                    "Figure"
                ),
                opt("NpcId", "Actor", FieldKind::Actor, "0"),
                opt("X", "Cell x", FieldKind::CellX, ""),
                opt("Y", "Cell y", FieldKind::CellY, "")
            ],
            182,
            22
        )
    },
    kind!(
        "StopEffect",
        "Stop an effect",
        Group::EffectsAndSound,
        "Ends a running effect early.",
        &[
            f(
                "TargetType",
                "Target is",
                FieldKind::Choice(TARGET_TYPE),
                "Figure"
            ),
            opt("NpcId", "Actor", FieldKind::Actor, "0"),
            opt("X", "Cell x", FieldKind::CellX, ""),
            opt("Y", "Cell y", FieldKind::CellY, "")
        ],
        70,
        8
    ),
    kind!(
        "PlaySound",
        "Play a sound",
        Group::EffectsAndSound,
        "A UI sound by its sound name.",
        &[f("Sound", "Sound name", FieldKind::Choice(&[]), "")],
        79,
        0
    ),
    // ------------------------------------------------------------------ world
    kind!(
        "RevealUnExplored",
        "Reveal the map",
        Group::World,
        "Uncovers the fog around a cell.",
        &[X, Y, f("Range", "Radius", FieldKind::Number, "10")],
        45,
        0
    ),
    kind!(
        "PlaceObject",
        "Place an object",
        Group::World,
        "An object appears at a cell.",
        &[f("Object", "Object id", FieldKind::Number, "1"), X, Y],
        17,
        0
    ),
    kind!(
        "ChangeObject",
        "Change an object",
        Group::World,
        "The object at a cell becomes another.",
        &[f("Object", "Object id", FieldKind::Number, "1"), X, Y],
        21,
        1
    ),
    kind!(
        "RemoveObject",
        "Remove an object",
        Group::World,
        "The object at a cell disappears.",
        &[f("Object", "Object id", FieldKind::Number, "1"), X, Y],
        18,
        0
    ),
    kind!(
        "ChangeBuildingRace",
        "Change building race",
        Group::World,
        "A building changes sides.",
        &[f("Race", "Race id", FieldKind::Number, "1"), X, Y],
        13,
        0
    ),
    kind!(
        "ChangeBuildingOwner",
        "Change building owner",
        Group::World,
        "A building changes player.",
        &[X, Y],
        1,
        0
    ),
    kind!(
        "TransferItem",
        "Give or take an item",
        Group::World,
        "The avatar gets or loses items.",
        &[
            f("Flag", "Direction", FieldKind::Choice(GIVE), "Give"),
            opt("GiveItem", "Item to give", FieldKind::Number, "1"),
            opt("TakeItem", "Item to take", FieldKind::Number, "1"),
            opt("Amount", "Amount", FieldKind::Number, "1")
        ],
        18,
        0
    ),
    kind!(
        "TransferResource",
        "Give or take goods",
        Group::World,
        "A player's stock changes.",
        &[
            f("Flag", "Direction", FieldKind::Choice(GIVE), "Give"),
            f("Resource", "Goods", FieldKind::Choice(GOODS), "GoodIron"),
            f("Side", "Side", FieldKind::Choice(SIDES), "SideLight"),
            f("Amount", "Amount", FieldKind::Number, "10")
        ],
        7,
        0
    ),
    // ------------------------------------------------------------------ story
    kind!(
        "SetGlobalFlagTrue",
        "Set a flag",
        Group::Story,
        "Sets a global flag.",
        &[NAME],
        388,
        99
    ),
    kind!(
        "SetGlobalFlagFalse",
        "Clear a flag",
        Group::Story,
        "Clears a global flag.",
        &[NAME],
        117,
        17
    ),
    kind!(
        "FlipGlobalFlag",
        "Flip a flag",
        Group::Story,
        "Turns a global flag around.",
        &[NAME],
        40,
        0
    ),
    kind!(
        "SetGlobalTimeStamp",
        "Stamp the time",
        Group::Story,
        "Stores the current time under a name.",
        &[NAME],
        16,
        0
    ),
    kind!(
        "SetGlobalState",
        "Set a state",
        Group::Story,
        "Sets a named global state.",
        &[NAME, f("State", "State", FieldKind::Text, "")],
        2,
        0
    ),
    kind!(
        "SetRewardFlagTrue",
        "Set a reward flag",
        Group::Story,
        "Marks a reward as given.",
        &[NAME],
        9,
        0
    ),
    kind!(
        "SetPlatformFlagTrue",
        "Set a platform flag",
        Group::Story,
        "Sets a flag of this map.",
        &[NAME],
        4,
        0
    ),
    kind!(
        "SetPlatformFlagFalse",
        "Clear a platform flag",
        Group::Story,
        "Clears a flag of this map.",
        &[NAME],
        1,
        0
    ),
    kind!(
        "SetPlayerFlagTrue",
        "Set a player flag",
        Group::Story,
        "Sets a flag of the player.",
        &[NAME],
        2,
        0
    ),
    kind!(
        "SetPlayerFlagFalse",
        "Clear a player flag",
        Group::Story,
        "Clears a flag of the player.",
        &[NAME],
        1,
        0
    ),
    kind!(
        "QuestBegin",
        "Begin a quest",
        Group::Story,
        "Opens a quest in the log.",
        &[
            f("QuestId", "Quest id", FieldKind::Number, "1"),
            opt(
                "SubQuestActivate",
                "Activate sub-quests",
                FieldKind::Flag,
                "FALSE"
            )
        ],
        74,
        5
    ),
    kind!(
        "QuestSolve",
        "Solve a quest",
        Group::Story,
        "Marks a quest solved.",
        &[
            f("QuestId", "Quest id", FieldKind::Number, "1"),
            opt(
                "ActivateNextQuest",
                "Open the next quest",
                FieldKind::Flag,
                "FALSE"
            )
        ],
        40,
        4
    ),
    kind!(
        "QuestChangeState",
        "Change a quest's state",
        Group::Story,
        "Moves a quest to a state.",
        &[
            f("QuestId", "Quest id", FieldKind::Number, "1"),
            f(
                "State",
                "State",
                FieldKind::Choice(QUEST_STATE),
                "StateActive"
            )
        ],
        2,
        0
    ),
    Kind {
        bare: true,
        ..kind!(
            "CGdsEndGame",
            "End the game",
            Group::Story,
            "Ends the game (the credits).",
            &[],
            3,
            0
        )
    },
];

const UPDATE: Field = opt(
    "UpdateInterval",
    "Check every (steps)",
    FieldKind::Number,
    "5",
);
const RANGE: Field = f("Range", "Within (cells)", FieldKind::Number, "8");

/// The ways the shipped scripts start a cutscene: the `BeginConditions` the scenes use (the counts
/// are the shipped begin-condition uses). An empty list starts the scene when the map starts; the
/// shipped combinators `Negated` and `ODER` nest these and are kept when a script has them but are
/// not offered.
pub const TRIGGERS: &[Kind] = &[
    kind!(
        "PlayerUnitInRange",
        "The avatar's party comes near a cell",
        Group::Story,
        "Starts when one of the player's units is within range of a cell.",
        &[
            X,
            Y,
            RANGE,
            UPDATE,
            opt("FigureType", "Unit type", FieldKind::Choice(&[]), "")
        ],
        0,
        10
    ),
    kind!(
        "AvatarInRange",
        "The avatar comes near a cell",
        Group::Story,
        "Starts when the avatar is within range of a cell.",
        &[X, Y, RANGE],
        0,
        2
    ),
    kind!(
        "FigureInRange",
        "An actor comes near a cell",
        Group::Story,
        "Starts when an actor is within range of a cell.",
        &[NPC, X, Y, RANGE, UPDATE],
        0,
        29
    ),
    kind!(
        "FigureInRangeNpc",
        "An actor comes near another actor",
        Group::Story,
        "Starts when an actor is within range of another actor.",
        &[
            NPC,
            f("TargetNpcId", "Near actor", FieldKind::Actor, "0"),
            RANGE,
            UPDATE
        ],
        0,
        1
    ),
    kind!(
        "IsGlobalFlagTrue",
        "A flag is set",
        Group::Story,
        "Starts when a global flag is set (by another scene or script).",
        &[NAME, UPDATE],
        0,
        93
    ),
    kind!(
        "IsGlobalFlagFalse",
        "A flag is clear",
        Group::Story,
        "Starts when a global flag is clear.",
        &[NAME, UPDATE],
        0,
        9
    ),
    kind!(
        "QuestState",
        "A quest reaches a state",
        Group::Story,
        "Starts when a quest is in the given state.",
        &[
            f("QuestId", "Quest id", FieldKind::Number, "1"),
            f(
                "State",
                "State",
                FieldKind::Choice(QUEST_STATE),
                "StateSolved"
            ),
            UPDATE
        ],
        0,
        6
    ),
    kind!(
        "IsGlobalTimeElapsed",
        "Time has passed since a stamp",
        Group::Story,
        "Starts when the seconds have passed since the stamp `Name` was set.",
        &[
            NAME,
            f("Seconds", "Seconds", FieldKind::Number, "10"),
            UPDATE
        ],
        0,
        7
    ),
    kind!(
        "PlayerHasItem",
        "The avatar has an item",
        Group::Story,
        "Starts when the avatar carries the item.",
        &[
            f("ItemId", "Item id", FieldKind::Number, "1"),
            opt("Amount", "Amount", FieldKind::Number, "1"),
            opt("Equipment", "Must be equipped", FieldKind::Flag, ""),
            UPDATE
        ],
        0,
        9
    ),
    kind!(
        "FigureAlive",
        "An actor is alive",
        Group::Story,
        "Starts while the actor lives.",
        &[NPC],
        0,
        6
    ),
    kind!(
        "FigureDead",
        "An actor is dead",
        Group::Story,
        "Starts once the actor has died.",
        &[NPC],
        0,
        4
    ),
    kind!(
        "IsMonumentInUse",
        "A monument is in use",
        Group::Story,
        "Starts when the monument near a cell is in use.",
        &[X, Y, RANGE, UPDATE],
        0,
        4
    ),
];

/// The trigger kind named `name`.
pub fn trigger(name: &str) -> Option<&'static Kind> {
    TRIGGERS
        .iter()
        .find(|kind| kind.name.eq_ignore_ascii_case(name))
}

/// The kind named `name` (compared case-insensitively, as the engine's lookups are).
pub fn kind(name: &str) -> Option<&'static Kind> {
    KINDS
        .iter()
        .find(|kind| kind.name.eq_ignore_ascii_case(name))
}

/// The kinds whose name, label, tip or group contain every word of `query`, most used first
/// (all of them for an empty query).
pub fn search(query: &str) -> Vec<&'static Kind> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|word| word.to_ascii_lowercase())
        .collect();
    let mut found: Vec<&'static Kind> = KINDS
        .iter()
        .filter(|kind| {
            let hay = format!(
                "{} {} {} {}",
                kind.name,
                kind.label,
                kind.tip,
                kind.group.label()
            )
            .to_ascii_lowercase();
            words.iter().all(|word| hay.contains(word.as_str()))
        })
        .collect();
    found.sort_by(|a, b| {
        a.group
            .cmp(&b.group)
            .then((b.steps + b.begin).cmp(&(a.steps + a.begin)))
    });
    found
}

/// The track a new block of `kind` lands on: the camera, text, effect and sound rows by kind, an
/// actor's row for an action with an `NpcId`, else the events row.
pub fn home(kind: &Kind) -> TrackKind {
    match kind.name {
        "ExecuteCameraScript" => TrackKind::Camera,
        "CutSceneSay" => TrackKind::Text,
        "SetEffect" | "StopEffect" => TrackKind::Effect,
        "PlaySound" => TrackKind::Sound,
        "TeleportAvatar" => TrackKind::Actor(0),
        _ if kind
            .fields
            .iter()
            .any(|field| field.name == "NpcId" && field.required) =>
        {
            TrackKind::Actor(0)
        }
        _ => TrackKind::Event,
    }
}

/// Whether a block of `kind` may sit on `track`.
///
/// Actor rows take the actor kinds (the block's `NpcId` follows the row); `WaitForEndOfSpeech`
/// belongs to the text row; everything else stays on its home row.
pub fn fits(kind: &Kind, track: TrackKind) -> bool {
    match (home(kind), track) {
        // The avatar's teleport has no `NpcId` to retarget: it stays on the avatar's row.
        (TrackKind::Actor(_), TrackKind::Actor(id)) if kind.name == "TeleportAvatar" => id == 0,
        (TrackKind::Actor(_), TrackKind::Actor(_)) => true,
        (TrackKind::Actor(_), _) => false,
        (home, track) => home == track,
    }
}

/// The row a bare `WaitForEndOfSpeech` is drawn on is the events row in `model`; it is placed
/// there, not on the text row.
pub fn row_of(kind: &Kind, actor: Option<u32>) -> TrackKind {
    match home(kind) {
        TrackKind::Actor(_) => TrackKind::Actor(actor.unwrap_or(0)),
        other => other,
    }
}

/// A block's starting values: the defaults, the actor and the cell filled in.
pub fn defaults(
    kind: &Kind,
    actor: Option<u32>,
    cell: Option<(u16, u16)>,
) -> Vec<(String, String)> {
    kind.fields
        .iter()
        .filter(|field| field.required || !field.default.is_empty())
        .map(|field| {
            let value = match field.kind {
                FieldKind::Actor if field.name == "NpcId" => actor.map(|id| id.to_string()),
                FieldKind::CellX => cell.map(|cell| cell.0.to_string()),
                FieldKind::CellY => cell.map(|cell| cell.1.to_string()),
                _ => None,
            }
            .unwrap_or_else(|| field.default.to_string());
            (field.name.to_string(), value)
        })
        .collect()
}

/// The values of a block dropped on the timeline: [`defaults`], with the parameters that have no
/// sensible default given a placeholder the user then edits (a flag name, an effect, a sound).
/// `program` is the camera program a camera block starts with.
pub fn starter(
    kind: &Kind,
    actor: Option<u32>,
    cell: Option<(u16, u16)>,
    program: Option<&str>,
) -> Vec<(String, String)> {
    let mut values = defaults(kind, actor, cell);
    for (name, value) in &mut values {
        if !value.is_empty() {
            continue;
        }
        *value = match name.as_str() {
            "Name" => "NewFlag".to_string(),
            "Effect" => "Materialize".to_string(),
            "Sound" => "SoundDragonSpawn".to_string(),
            "State" => "Done".to_string(),
            "Script" => program.unwrap_or_default().to_string(),
            "NpcId" => "0".to_string(),
            _ => String::new(),
        };
    }
    values
}

/// A block's length in GD steps, from its action's length argument (`SetEffect` `Length` in
/// milliseconds); `None` for a kind with no length.
pub fn length_gd(kind: &Kind, item: &ItemDoc) -> Option<u32> {
    let (field, per_gd) = kind.length?;
    let value = item.arg(field)?.number()?;
    Some((value / per_gd).round().max(0.0) as u32)
}

/// The argument value a block of `gd` GD steps writes into its length field.
pub fn length_value(kind: &Kind, gd: u32) -> Option<(&'static str, f64)> {
    let (field, per_gd) = kind.length?;
    Some((field, f64::from(gd) * per_gd))
}

/// The action a set of form values makes, validated against the kind's fields.
///
/// Returns the plain-English reason when a value cannot be written.
pub fn build(kind: &Kind, values: &[(String, String)]) -> Result<ItemDoc, String> {
    let mut args: Vec<(&str, ValueDoc)> = Vec::new();
    for field in kind.fields {
        let raw = values
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(field.name))
            .map(|(_, value)| value.trim())
            .unwrap_or("");
        if raw.is_empty() {
            if field.required && !(field.name == "NpcId" && kind.name == "SetEffect") {
                return Err(format!(
                    "{}: fill in {}",
                    kind.label,
                    field.label.to_lowercase()
                ));
            }
            // A text parameter may be empty when it is optional: leave it out.
            continue;
        }
        let value = match field.kind {
            // An actor may also be a script name (`Avatar`) the shipped scenes use in 1% of lines.
            FieldKind::Actor
                if raw.parse::<f64>().is_err()
                    && raw
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.') =>
            {
                ValueDoc::Word(raw.to_string())
            }
            FieldKind::Actor | FieldKind::Number | FieldKind::CellX | FieldKind::CellY => {
                let number: f64 = raw
                    .parse()
                    .map_err(|_| format!("{}: \"{raw}\" is not a number", field.label))?;
                if !number.is_finite() {
                    return Err(format!("{}: \"{raw}\" is not a number", field.label));
                }
                if matches!(
                    field.kind,
                    FieldKind::Actor | FieldKind::CellX | FieldKind::CellY
                ) && number < 0.0
                {
                    return Err(format!("{}: {raw} is below zero", field.label));
                }
                ValueDoc::Number(number)
            }
            FieldKind::Text => ValueDoc::Text(raw.to_string()),
            FieldKind::Choice(_) | FieldKind::Program => {
                if !raw
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
                    || raw.chars().next().is_some_and(|ch| ch.is_ascii_digit())
                {
                    return Err(format!(
                        "{}: \"{raw}\" is not a name the script can use",
                        field.label
                    ));
                }
                ValueDoc::Word(raw.to_string())
            }
            FieldKind::Flag => match raw.to_ascii_uppercase().as_str() {
                "TRUE" | "YES" => ValueDoc::Bool(true),
                "FALSE" | "NO" => ValueDoc::Bool(false),
                _ => return Err(format!("{}: choose yes or no", field.label)),
            },
        };
        args.push((field.name, value));
    }
    let mut item = ItemDoc::table(kind.name, args);
    if kind.bare {
        item.call = Call::Bare;
    }
    Ok(item)
}

// ---------------------------------------------------------------- presets

/// A track slot of a preset: the first or second actor the preset is placed for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    A,
    B,
}

/// One block of a preset.
#[derive(Clone, Copy, Debug)]
pub struct PresetBlock {
    pub kind: &'static str,
    /// GD steps after the time the preset is dropped at.
    pub after: u32,
    /// The actor of the block, when it has one.
    pub actor: Option<Slot>,
    /// Parameter values; `@A`, `@B` stand for the actors' ids, `@X`, `@Y` for the chosen cell.
    pub values: &'static [(&'static str, &'static str)],
}

/// A group of blocks dropped together.
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub label: &'static str,
    pub tip: &'static str,
    pub blocks: &'static [PresetBlock],
    /// How many actors it asks for (0, 1 or 2).
    pub actors: u8,
    /// Whether it asks for a cell.
    pub cell: bool,
}

const fn pb(
    kind: &'static str,
    after: u32,
    actor: Option<Slot>,
    values: &'static [(&'static str, &'static str)],
) -> PresetBlock {
    PresetBlock {
        kind,
        after,
        actor,
        values,
    }
}

/// The presets, from the patterns the shipped scenes repeat: two actors turn to each other and
/// speak in turn (`LookAtFigure` pair, `CutSceneSay`, `WaitForEndOfSpeech`), an actor walks to a
/// point and faces a direction (`Goto`, `LookAtDirection`), an actor is frozen for the scene
/// (`SetNoFightFlagTrue` / `SetFreezeFlagTrue`) and a spawn with its effect (`Spawn`, `SetEffect`).
pub const PRESETS: &[Preset] = &[
    Preset {
        label: "Two actors talk",
        tip: "Both turn to each other, then each says a line, the second after the first has ended.",
        actors: 2,
        cell: false,
        blocks: &[
            pb("LookAtFigure", 0, Some(Slot::A), &[("Target", "@B")]),
            pb("LookAtFigure", 0, Some(Slot::B), &[("Target", "@A")]),
            pb("CutSceneSay", 5, Some(Slot::A), &[("String", "Greetings.")]),
            pb("WaitForEndOfSpeech", 5, None, &[]),
            pb("CutSceneSay", 10, Some(Slot::B), &[("String", "And to you.")]),
            pb("WaitForEndOfSpeech", 10, None, &[]),
        ],
    },
    Preset {
        label: "Actor walks to a point",
        tip: "The actor walks to a cell and turns south when it gets there.",
        actors: 1,
        cell: true,
        blocks: &[
            pb("Goto", 0, Some(Slot::A), &[("X", "@X"), ("Y", "@Y"), ("WalkMode", "Walk")]),
            pb("LookAtDirection", 50, Some(Slot::A), &[("Direction", "South")]),
        ],
    },
    Preset {
        label: "Actor runs to a point",
        tip: "As above, running.",
        actors: 1,
        cell: true,
        blocks: &[
            pb("Goto", 0, Some(Slot::A), &[("X", "@X"), ("Y", "@Y"), ("WalkMode", "Run")]),
            pb("LookAtDirection", 30, Some(Slot::A), &[("Direction", "South")]),
        ],
    },
    Preset {
        label: "Actor says a line",
        tip: "One line with its talk animation, and a wait until it ends.",
        actors: 1,
        cell: false,
        blocks: &[
            pb("TalkAnimPlay", 0, Some(Slot::A), &[]),
            pb("CutSceneSay", 0, Some(Slot::A), &[("String", "Hello.")]),
            pb("WaitForEndOfSpeech", 5, None, &[]),
            pb("TalkAnimStop", 5, Some(Slot::A), &[]),
        ],
    },
    Preset {
        label: "Calm the actors",
        tip: "Two actors stop fighting for the scene (the shipped scenes do this in their begin actions).",
        actors: 2,
        cell: false,
        blocks: &[
            pb("SetNoFightFlagTrue", 0, Some(Slot::A), &[]),
            pb("SetNoFightFlagTrue", 0, Some(Slot::B), &[]),
        ],
    },
    Preset {
        label: "Appear with an effect",
        tip: "An effect plays at a cell and a unit spawns there a second later.",
        actors: 0,
        cell: true,
        blocks: &[
            pb(
                "SetEffect",
                0,
                None,
                &[("Effect", "Materialize"), ("Length", "3000"), ("TargetType", "World"), ("X", "@X"), ("Y", "@Y")],
            ),
            pb("Spawn", 10, None, &[("UnitId", "1"), ("X", "@X"), ("Y", "@Y")]),
        ],
    },
];

/// What a preset expands to: `(time in GD steps, action)` pairs, the first at `at`.
pub fn expand(
    preset: &Preset,
    at: u32,
    actors: [u32; 2],
    cell: (u16, u16),
) -> Result<Vec<(u32, ItemDoc)>, String> {
    let mut out = Vec::new();
    for block in preset.blocks {
        let kind = kind(block.kind).ok_or_else(|| format!("no block kind {}", block.kind))?;
        let actor = block.actor.map(|slot| match slot {
            Slot::A => actors[0],
            Slot::B => actors[1],
        });
        let mut values = defaults(kind, actor, Some(cell));
        for (name, value) in block.values {
            let value = match *value {
                "@A" => actors[0].to_string(),
                "@B" => actors[1].to_string(),
                "@X" => cell.0.to_string(),
                "@Y" => cell.1.to_string(),
                other => other.to_string(),
            };
            match values.iter_mut().find(|(own, _)| own == name) {
                Some(slot) => slot.1 = value,
                None => values.push((name.to_string(), value)),
            }
        }
        out.push((at + block.after, build(kind, &values)?));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn every_kind_builds_from_its_defaults_with_an_actor_and_a_cell() {
        for kind in KINDS {
            let values = defaults(kind, Some(7), Some((12, 34)));
            let mut values = values;
            // Fields that must be filled in by hand get a sample.
            for (name, value) in &mut values {
                if value.is_empty() {
                    *value = match name.as_str() {
                        "Name" => "AFlag".into(),
                        "Effect" => "Materialize".into(),
                        "Sound" => "SoundX".into(),
                        "Script" => "CamA".into(),
                        "State" => "Done".into(),
                        _ => "1".into(),
                    };
                }
            }
            let item = build(kind, &values).unwrap_or_else(|e| panic!("{}: {e}", kind.name));
            let text = item.render();
            assert!(text.starts_with(kind.name), "{text}");
        }
    }

    #[test]
    fn a_built_action_reads_back_through_the_scene_scan() {
        let mut doc = super::super::writer::SceneDoc::empty("T");
        for kind in KINDS {
            let mut values = defaults(kind, Some(7), Some((12, 34)));
            for (name, value) in &mut values {
                if value.is_empty() {
                    *value = match name.as_str() {
                        "Effect" => "Materialize".into(),
                        "Sound" => "SoundX".into(),
                        "Script" => "CamA".into(),
                        _ => "x".into(),
                    };
                }
            }
            let item = build(kind, &values).expect("builds");
            doc.steps[0].items.push(item);
        }
        let back = super::super::writer::SceneDoc::read_all(&doc.render_bytes());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].steps[0].items.len(), KINDS.len());
        for (a, b) in doc.steps[0].items.iter().zip(&back[0].steps[0].items) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.render(), b.render(), "{}", a.name);
        }
    }

    #[test]
    fn bad_values_are_refused_in_words() {
        let goto = kind("Goto").unwrap();
        let mut values = defaults(goto, Some(5), Some((1, 2)));
        values.iter_mut().for_each(|(n, v)| {
            if n == "X" {
                *v = "abc".into();
            }
        });
        let error = build(goto, &values).expect_err("not a number");
        assert!(error.contains("not a number"), "{error}");
        let say = kind("CutSceneSay").unwrap();
        assert!(build(say, &[]).is_err(), "a line needs its speaker");
        let flag = kind("SetGlobalFlagTrue").unwrap();
        assert!(build(flag, &[("Name".into(), "".into())]).is_err());
    }

    #[test]
    fn search_finds_by_word_and_groups_come_in_order() {
        assert!(search("walk").iter().any(|k| k.name == "Goto"));
        assert!(search("SPEECH").iter().any(|k| k.name == "CutSceneSay"));
        assert!(search("nonsenseword").is_empty());
        let all = search("");
        assert_eq!(all.len(), KINDS.len());
        assert!(all.windows(2).all(|w| w[0].group <= w[1].group));
    }

    #[test]
    fn rows_and_fit() {
        let say = kind("CutSceneSay").unwrap();
        assert_eq!(home(say), TrackKind::Text);
        let goto = kind("Goto").unwrap();
        assert!(fits(goto, TrackKind::Actor(5)));
        assert!(!fits(goto, TrackKind::Camera));
        assert!(fits(kind("SetEffect").unwrap(), TrackKind::Effect));
        assert!(!fits(say, TrackKind::Effect));
        assert_eq!(row_of(goto, Some(9)), TrackKind::Actor(9));
    }

    #[test]
    fn presets_expand_into_valid_actions() {
        for preset in PRESETS {
            let blocks = expand(preset, 20, [3, 4], (10, 11))
                .unwrap_or_else(|e| panic!("{}: {e}", preset.label));
            assert_eq!(blocks.len(), preset.blocks.len());
            assert!(blocks.iter().all(|(time, _)| *time >= 20));
        }
        let talk = expand(&PRESETS[0], 0, [3, 4], (0, 0)).unwrap();
        assert_eq!(talk[0].1.render(), "LookAtFigure {NpcId = 3, Target = 4}");
    }

    /// The table matches the census of the shipped scenes: every timed action is a kind (the
    /// begin-only ones apart) with the same arguments, and the counts agree.
    #[test]
    fn the_palette_covers_the_shipped_timed_actions() {
        let Some(census) = super::super::census::run() else {
            return;
        };
        for (name, usage) in &census {
            // `CGdsFigureSetHealth:new(npc, health)` is the one step written as a constructor
            // call (a single tutorial scene); it is read, shown and kept, but is not a block.
            if usage.steps == 0 || name == "CGdsFigureSetHealth" {
                continue;
            }
            let Some(kind) = kind(name) else {
                panic!(
                    "the shipped steps use {name} ({}x) and the palette has no block",
                    usage.steps
                );
            };
            assert_eq!(kind.steps as usize, usage.steps, "{name} step count");
            assert_eq!(
                kind.begin as usize, usage.begin_actions,
                "{name} begin count"
            );
            for arg in usage.args.keys() {
                assert!(
                    kind.fields
                        .iter()
                        .any(|field| field.name.eq_ignore_ascii_case(arg)),
                    "{name} takes {arg} in the shipped scenes"
                );
            }
        }
        for kind in KINDS {
            // Script-API-only kinds (no shipped timed step uses them; `steps == 0`).
            if kind.steps == 0 && kind.name == "SetHealth" {
                continue;
            }
            assert!(
                census.contains_key(kind.name),
                "{} is not in the shipped scenes",
                kind.name
            );
        }
        for kind in TRIGGERS {
            let usage = census.get(kind.name).expect("a shipped trigger");
            assert_eq!(
                kind.begin as usize, usage.begin_conditions,
                "{} count",
                kind.name
            );
            for arg in usage.args.keys() {
                assert!(
                    kind.fields
                        .iter()
                        .any(|field| field.name.eq_ignore_ascii_case(arg)),
                    "{} takes {arg} in the shipped scenes",
                    kind.name
                );
            }
        }
    }

    #[test]
    fn every_trigger_builds_from_its_defaults() {
        for kind in TRIGGERS {
            let mut values = defaults(kind, Some(7), Some((12, 34)));
            for (name, value) in &mut values {
                if value.is_empty() {
                    *value = if name == "Name" {
                        "AFlag".into()
                    } else {
                        "1".into()
                    };
                }
            }
            let item = build(kind, &values).unwrap_or_else(|e| panic!("{}: {e}", kind.name));
            assert!(item.render().starts_with(kind.name));
        }
        assert!(trigger("PlayerUnitInRange").is_some());
    }
}
