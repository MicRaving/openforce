// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-game - the SpellForce 2 world: built from a map and the database, stepped in 100 ms ticks.
//!
//! This is the first slice of the SF2 simulation (`docs/spec/SF2-WORLD.md`): the world's static
//! state (terrain, per-cell material and flag bytes, entities, players, teams), the deterministic
//! tick and random stream, the walk grids derived at load, and a budgeted path-search adapter. The
//! rules (damage, spells, jobs), the script host's binding and everything rendered are other
//! lanes; this crate knows nothing about them or about SF1's `sf-game`.
//!
//! ```no_run
//! # fn demo(map: &sf2_map::Map, stack: &sf2_data::layers::LayerStack) {
//! let mut world = sf2_game::World::load(map, stack, sf2_game::Product::Gold).expect("a world");
//! for _ in 0..600 {
//!     world.step();
//! }
//! assert_eq!(world.time_ms(), 60_000);
//! # }
//! ```

pub mod ability;
pub mod aggro;
pub mod atmo;
// A building's health, damage and destruction (`SF2-RULES-G-BUILDINGHP`).
pub mod building_hp;
pub mod campaign;
pub mod cast;
pub mod chain;
// The AI clan state the world keeps (`SF2-AI-CLAN`).
pub mod clan;
// The save format's encoding (`SF2-SAVE-CODEC`).
pub mod codec;
pub mod combat;
pub mod construction;
pub mod cutscene;
// The world's time of day (`SF2-AUDIO-ATMO-DAY`): the engine's counter and its day fraction.
pub mod daytime;
pub mod dialogs;
pub mod economy;
// The end of a player-against-player match (`SF2-SKIRMISH-ENDRULE`).
pub mod endcheck;
pub mod equipment;
pub mod flags;
pub mod follow;
pub mod gather;
pub mod goods;
pub mod grid;
pub mod hate;
pub mod heroes;
pub mod herohall;
pub mod inventory;
pub mod job;
pub mod jobs;
pub mod killcount;
pub mod kits;
pub mod lever;
pub mod loot;
pub mod melee;
// The players' money, apart from the RTS goods stock (`SF2-SCRIPT-CMD-MONEY`).
pub mod money;
pub mod path;
pub mod placement;
pub mod production;
pub mod projectile;
pub mod queries;
pub mod quests;
pub mod ranged;
pub mod recall;
pub mod regen;
pub mod resurrect;
pub mod rng;
pub mod scriptcast;
pub mod sight;
pub mod skills;
// The session start of a player-against-player match (`SF2-AI-SKIRMISH`).
pub mod skirmish;
pub mod spawn;
pub mod spellmem;
pub mod spells;
pub mod stats;
pub mod tech;
pub mod teleport;
pub mod travel;
pub mod tutorial;
// The weather a script sets (`SF2-SCRIPT-CMD-WEATHER`).
pub mod weather;
pub mod world;
pub mod xp;

pub use ability::Abilities;
pub use atmo::{AtmoOverrides, AtmoZoneSets};
pub use building_hp::{BuildingEvent, BuildingRow, UpgradeBonus};
pub use campaign::{
    new_game_map, new_game_template, template_id_in, CarriedFigure, Party, TemplateSource,
    AVATAR_CATEGORY, ENTRY_SPACING,
};
pub use chain::{ChainKind, ChainTag, JobEvent, Phase};
pub use clan::{
    ActivationState, ClanParams, ClanState, EnemyList, Group, Groups, Influence, InfluenceGrid,
    TechAllow, HOME_DEFAULT,
};
pub use cutscene::{
    Camera, CameraFrame, CameraTrack, Choice, Cutscene, CutsceneEvent, Cutscenes, ListedTake,
    SpeechKind, SpeechLine, StillCamera, TutorialCamera,
};
pub use daytime::DayTime;
pub use dialogs::{dialog_type, Dialog, DialogRequest, Dialogs, Session};
pub use economy::{Deposit, EconomyEvent, EconomyParams, EconomyStart, Population, Refusal};
pub use endcheck::{MatchEvent, Side, CHECK_PERIOD};
pub use equipment::{Equipment, ItemRow, ItemTable, Pools, StatBlock};
pub use flags::{AnimRequest, FowReveal, RevealOrigin, ScriptFlags};
pub use follow::{FollowOrder, FollowOrders};
pub use grid::{
    flying_height, BlockGrid, NodeGrid, FLAG_BLOCK_MASK, FLY_FALLOFF, FLY_RADIUS, NODE_BLOCKED,
    NODE_FREE, NODE_NEAR_BLOCKED,
};
pub use hate::{CombatValues, Relation, TeamGrid};
pub use heroes::{
    EquipRefusal, HeroEntry, HeroRefusal, PlayerRpg, Sheet, Who, COMPANION_SLOTS, HERO_CHUNK,
    PARTY_SLOTS,
};
pub use herohall::{
    HallRefusal, AVATAR_REVIVE_GOODS, HALL_BUILDINGS, HERO_REVIVE_GOODS, REVIVE_GOODS,
};
pub use inventory::{item_type, resource, Inventory, ItemKey};
pub use job::{Cancel, DeathFlags, GameValues, JobKind, JobResult};
pub use jobs::FigureParams;
pub use killcount::KillCounts;
pub use kits::{second_start_kit, Kit, KitMember, KitTransfer, Kits, WORKER_OF_BUILDING};
pub use lever::Levers;
pub use loot::{LootAspect, LootEntry, LootSlot, LootState, LootTake};
pub use money::Money;
pub use path::{
    Node, PathOutcome, PathScheduler, RequestId, Search, DEFAULT_BATCH, DEFAULT_BUDGET,
};
pub use placement::{MapObstacles, NoBuild};
pub use projectile::{Projectile, ProjectileEvent};
pub use quests::{QuestEntry, QuestLog, QuestState};
pub use ranged::RangedAttack;
pub use recall::RECALL_SPELL;
pub use resurrect::{DeathClock, RESURRECT_SPELL};
pub use rng::Rng;
pub use sight::CommonSight;
pub use skills::{SkillRefusal, SkillRow, SkillTable};
pub use skirmish::{SessionStart, PLACEHOLDER_HALL};
pub use spawn::ObjectSpawn;
pub use spellmem::{
    MemorizeRefusal, SpellMemory, SpellSlots, SpellStores, AVATAR_BAR_SLOTS, HERO_BAR_SLOTS,
};
pub use spells::{CastTarget, Family, SpellEvent, SpellRefusal, SpellTable};
pub use tech::{PlayerTech, Tech};
pub use teleport::StoredPositions;
pub use travel::{KnownStone, PortalLink, PortalRefusal, StoneInfo, TravelRequest, PORTAL_RANGE};
pub use tutorial::{TutorialMarker, TutorialState, TutorialText, TutorialUi, VisualTimer};
pub use weather::{Weather, WeatherSet};
pub use world::{
    Command, Entity, EntityClass, EntityId, Layer, LoadError, PlayerRow, Product, Spawn,
    TeamLinkRow, TeamRow, UnitRef, World, AVATAR_SUFFIX, DEFAULT_PLAYER, DEFAULT_WORD, HUMAN_SLOT,
    TICK_MS,
};
pub use xp::{AvatarXp, XpGain, XpRow, XpTable};
