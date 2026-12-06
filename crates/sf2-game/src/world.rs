// SPDX-License-Identifier: GPL-3.0-or-later
//! The world: built once from a map and the database, then stepped in 100 ms ticks
//! (`SF2-WORLD-LOAD`, `SF2-WORLD-TICK`).
//!
//! State lives in plain structs behind read-only accessors so a renderer can read it through the
//! seam; everything that changes goes through [`World::push_command`] and [`World::step`].
//! Iteration is ordered (`Vec`, `BTreeMap`) and nothing reads the clock, so two worlds loaded from
//! the same bytes and fed the same commands stay identical ([`World::state_hash`]).

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use sf2_data::layers::LayerStack;
use sf2_data::UnitBase;
use sf2_map::{
    Buildings, Figures, Map, Objects, Players, Portals, Teams, Terrain, TerrainLevels, WorldRecord,
};

use crate::ability::Abilities;
use crate::aggro::AggroState;
use crate::codec::Writer;
use crate::cutscene::Cutscenes;
use crate::dialogs::Dialogs;
use crate::equipment::ItemTable;
use crate::flags::ScriptFlags;
use crate::grid::{self, BlockGrid, NodeGrid};
use crate::hate::TeamGrid;
use crate::heroes::PlayerRpg;
use crate::inventory::Inventory;
use crate::jobs::JobSystem;
use crate::lever::Levers;
use crate::path::{Node, PathOutcome, PathScheduler, RequestId};
use crate::quests::QuestLog;
use crate::rng::Rng;
use crate::skills::SkillTable;
use crate::stats::FigureStats;
use crate::xp::{AvatarXp, XpTable};

mod state;

/// One simulation step in milliseconds: durations are stored in ms, rounded to 100 ms, and run in
/// ticks of that length (`src: 0x0088ED20 [decomp]` melee job constructor, `src: 0x007233B0
/// [decomp]` attack-data loader; `SF2-WORLD-TICK`).
pub const TICK_MS: u32 = 100;

/// Chunk ids the loader reads (`SF2-MAP-INVENTORY`).
const ID_WORLD: u16 = 1000;
const ID_OBJECTS: u16 = 1001;
const ID_RESOURCES: u16 = 1003;
pub(crate) const ID_KITS: u16 = 1004;
pub(crate) const ID_BUILDINGS: u16 = 1006;
pub(crate) const ID_FIGURES: u16 = 1007;
const ID_PORTALS: u16 = 1012;
const ID_PLAYERS: u16 = 3000;
const ID_TEAMS: u16 = 9000;

pub use sf2_pak::products::{Layer, Product};

/// What can go wrong while building a world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// The layer stack is not the one the campaign's product plays on (`SF2-WORLD-LOAD`).
    Stack(String),
    /// A chunk the world cannot do without is not in the map.
    Missing(u16),
    /// A chunk did not parse.
    Chunk {
        /// The chunk's id.
        id: u16,
        /// The reader's message.
        reason: String,
    },
    /// The height field or a world-sized grid is missing or inconsistent.
    Grids(&'static str),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stack(why) => write!(f, "layer stack: {why}"),
            Self::Missing(id) => write!(f, "map has no chunk {id}"),
            Self::Chunk { id, reason } => write!(f, "chunk {id}: {reason}"),
            Self::Grids(what) => write!(f, "{what}"),
        }
    }
}

impl Error for LoadError {}

fn chunk_error(id: u16, error: &dyn fmt::Display) -> LoadError {
    LoadError::Chunk {
        id,
        reason: error.to_string(),
    }
}

/// An entity's number: assigned at load in chunk order (objects, figures, buildings, portals),
/// then record order inside the chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EntityId(pub u32);

/// Which map chunk an entity came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntityClass {
    /// Chunk `1001`.
    Object,
    /// Chunk `1007`.
    Figure,
    /// Chunk `1006`.
    Building,
    /// Chunk `1012`.
    Portal,
}

/// The `CResUnitID` pair of a placed figure: a unit id and the table it is in
/// (`src: 0x007197C0 [decomp]` reads the id and then the category; `SF2-DB-UNITID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnitRef {
    /// The unit's id inside its table.
    pub id: u32,
    /// 1 NPC (chunk 9005), 2 RTS (9006), 3 hero (9049), 4 avatar (9028).
    pub category: u32,
}

impl UnitRef {
    /// The database chunk of the unit's table (`SF2-DB-UNITID`); `None` for a category the
    /// engine's constructor rejects.
    #[must_use]
    pub fn chunk(self) -> Option<u16> {
        match self.category {
            1 => Some(9005),
            2 => Some(9006),
            3 => Some(9049),
            4 => Some(9028),
            _ => None,
        }
    }
}

/// One placed thing.
#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    /// Its number.
    pub id: EntityId,
    /// The chunk it came from.
    pub class: EntityClass,
    /// The class's own type word: an object's `kind`, a building's `id`, a figure's unit id
    /// (`unit` names its table); 0 for portals (`SF2-WORLD-LOAD`).
    pub kind: u32,
    /// The record's position, `[x, y, z]` in world units, `y` as stored.
    pub position: [f32; 3],
    /// The terrain height at `(x, z)` (`SF2-MAP-TERRAIN`), `None` when the position is not finite.
    pub ground: Option<f32>,
    /// `y - ground`: what the record keeps above the ground (`y = height + offset`).
    pub offset: f32,
    /// The record's three rotation floats, verbatim.
    pub rotation: [f32; 3],
    /// The record's tag aspect, when it has one.
    pub tag: Option<String>,
    /// A building's RTS flag; false for everything else.
    pub rts: bool,
    /// Is the entity still in the world? `FigureVanish` takes it out (`SF2-SCRIPT-CMD-FIGUREVANISH`);
    /// nothing else removes an entity yet (no combat). A removed entity keeps its record and id.
    pub alive: bool,
    /// The player that owns the entity: the player the entity's team links in the map's clan
    /// table (`SF2-WORLD-OWNERS`). `None` for a team nobody is linked to (`tm_Neutral`,
    /// `tm_Animal`, `tm_Creep`) and for objects and portals, which have no team.
    pub owner: Option<String>,
    /// The `kind` of the clan-table team the record names: a figure's byte at object `+0xc9`, a
    /// building's `variant` (`SF2-MAP-FIGURES`, `SF2-MAP-BUILDINGS`). `None` for objects and
    /// portals and for entities a rule creates without one.
    pub team: Option<u8>,
    /// The unit record a figure was placed with: the `CResUnitID` pair of its record (id and
    /// table). `None` for everything but figures.
    pub unit: Option<UnitRef>,
    /// The figure's level as stored (`SF2-MAP-FIGURES`); 0 for everything else. The stats use
    /// `max(level, 1)` (`src: 0x008102D0 [decomp]`).
    pub level: u16,
    /// The figure's RPG numbers (health, mana, armour, spell memory) built from its unit record
    /// and level at load (`SF2-RULES-B-UNITINIT`); `None` for a world loaded without a layer
    /// stack, for a unit the database does not hold, and for everything that is not a figure.
    pub stats: Option<crate::stats::FigureStats>,
}

/// One row of the map's player table (chunk `3000`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerRow {
    /// Position in the table.
    pub index: u32,
    /// `pl_...`.
    pub name: String,
    /// The player's `(key, value)` pairs, record order (their meaning is open, `SF2-MAP-PLAYERS`).
    pub values: Vec<(u32, u32)>,
}

/// One player slot of a clan entry (chunk `9000`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamLinkRow {
    /// The slot byte.
    pub slot: u8,
    /// The player's name.
    pub player: String,
    /// The player's number.
    pub number: u8,
    /// The kit name (`pk_...`).
    pub kit: String,
}

/// One team of the clan table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamRow {
    /// `tm_...`.
    pub name: String,
    /// The entry's kind byte.
    pub kind: u8,
    /// The players linked to it.
    pub links: Vec<TeamLinkRow>,
}

/// The name a script gives the player it means "the one this map's human plays": the default of
/// the definitions' `ktPlayerNameParam` (`src: [data gdsparamsmisc.lua:143]`).
pub const DEFAULT_PLAYER: &str = "pl_Human";

/// The word a script passes for a parameter it leaves out: the Lua parameter layer turns the
/// string into "not given" and fills the definition's default
/// (`src: [data gdsparamsystem.lua:246]`), so by the time the engine sees a player name it is
/// [`DEFAULT_PLAYER`] (`SF2-WORLD-PLAYERS`).
pub const DEFAULT_WORD: &str = "default";

/// The slot byte of a team link that marks the human player: the roster builder adds a player
/// with type 1 for a human and 2 for a computer player (`target\sf2-effort\REPORT.md` section
/// 10, roster builders `0x0079F1F0`/`0x0079F5F0`). Measured: every shipped campaign map links its
/// human as slot 1 (`SF2-WORLD-AVATAR`, `[data]`). `conf: medium`.
pub const HUMAN_SLOT: u8 = 1;

/// The tag suffix of a player's avatar: scripts address the avatar as the player name plus
/// `Avatar` (`pl_HumanAvatar`; `src: [trace GdsTrace.log]` `SpawnAvatar('pl_Human',
/// 'pl_HumanAvatar_DEAD')` and `FigureIsAlive('pl_HumanAvatar')`).
pub const AVATAR_SUFFIX: &str = "Avatar";

/// A figure a rule creates while the world runs (`SpawnAvatar`, `SpawnHero`, `SpawnNPC`).
#[derive(Debug, Clone, Copy)]
pub struct Spawn<'a> {
    /// The unit record to build the figure from.
    pub unit: UnitRef,
    /// Its level (0 counts as 1).
    pub level: u16,
    /// The tag scripts find it by.
    pub tag: Option<&'a str>,
    /// The owning player, whose team the figure joins.
    pub owner: Option<&'a str>,
    /// Where it stands, `[x, z]` in world units; the height is the ground there.
    pub at: [f32; 2],
}

/// A command the next [`World::step`] applies, in the order it was pushed.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Does nothing; the queue's stub (the real commands arrive with the rules).
    Nop,
    /// Walk a figure to a point `[x, z]` in world units: a Goto chain replaces what the figure
    /// was doing (`SF2-WORLD-JOBS`). Ignored for an entity that is not a living figure.
    Goto {
        /// The figure.
        entity: EntityId,
        /// Where, `[x, z]`.
        target: [f32; 2],
    },
    /// Attack a figure in melee: walk into reach, land one blow. The chain ends after the blow
    /// (`SF2-RULES-C-JOBS`: the AI issues the next attack); a caller that wants an auto-attack
    /// watches [`crate::chain::JobEvent::ChainEnded`] and orders again.
    Attack {
        /// The attacker.
        entity: EntityId,
        /// The victim.
        target: EntityId,
    },
    /// Send a figure to a portal: it walks there and uses it on arrival
    /// (`SF2-WORLD-TRAVEL`).
    UsePortal {
        /// The figure.
        entity: EntityId,
        /// The portal object.
        portal: EntityId,
    },
    /// Stop: drop the figure's queued chains and cancel the running one hard.
    Stop {
        /// The figure.
        entity: EntityId,
    },
    /// Send a worker to gather from a deposit and keep doing it (`SF2-WORLD-ECONOMY`): walk to
    /// the deposit, collect, carry the goods to a building of its owner, deliver, repeat.
    /// `deposit` indexes [`World::deposits`].
    Gather {
        /// The worker (a unit of `SF2-RTS-WORKER`).
        worker: EntityId,
        /// The deposit.
        deposit: usize,
    },
    /// Place a building of `player`: the site is tested, the cost paid and the building entity
    /// created under construction; `builder` (a worker of the player) starts building at once.
    PlaceBuilding {
        /// The owner.
        player: String,
        /// The building id (chunk 9008).
        building: u16,
        /// Where, `[x, z]`.
        at: [f32; 2],
        /// A worker that builds it, if any.
        builder: Option<EntityId>,
    },
    /// Send a worker to build a building that is under construction.
    Build {
        /// The worker.
        worker: EntityId,
        /// The building entity under construction.
        site: EntityId,
    },
    /// Queue a unit at a building (`SF2-RTS-CANPRODUCE` gate; cost paid at queueing).
    Train {
        /// The producing building.
        building: EntityId,
        /// The unit id (chunk 9006).
        unit: u32,
    },
    /// Start a building upgrade (`SF2-RTS-UPGRADE`).
    Upgrade {
        /// The building.
        building: EntityId,
        /// The upgrade id of one of its entries.
        upgrade: u16,
    },
    /// Set or clear a building's rally point (the stand-in of `SF2-RTS-RALLY`).
    SetRally {
        /// The building.
        building: EntityId,
        /// The point `[x, z]`, `None` to clear.
        at: Option<[f32; 2]>,
    },
    /// Cast a spell: a cast chain walks into range, casts, pays and starts the effect
    /// (`SF2-RULES-E-CAST`). A refused cast is counted and reported as a spell event.
    Cast {
        /// The caster.
        caster: EntityId,
        /// The spell record's id.
        spell: u32,
        /// What it aims at.
        target: crate::spells::CastTarget,
    },
    /// Revive a dead party member at a Hero Hall for goods (`SF2-HEROES-C-HALL`; the player
    /// commands `0xFC1` for the avatar and `0xFA8` for a hero). A refused revival changes
    /// nothing.
    HallRevive {
        /// The Hero Hall.
        hall: EntityId,
        /// The party member to bring back.
        who: crate::heroes::Who,
    },
    /// Queue a path search on the node grid.
    RequestPath {
        /// Start node.
        start: Node,
        /// Goal node.
        goal: Node,
        /// The least node state a step may stand on ([`crate::NODE_FREE`] ...).
        min_state: u8,
    },
}

/// The simulation world.
#[derive(Debug, Clone)]
pub struct World {
    product: Product,
    layers: Vec<Layer>,
    db_records: usize,
    width: u32,
    height: u32,
    levels: TerrainLevels,
    extent: [f32; 2],
    block: Vec<u8>,
    materials: Vec<u8>,
    flags: Vec<u8>,
    palette_flags: Vec<u32>,
    pub(crate) entities: Vec<Entity>,
    /// Tag -> entity numbers in id order; derived from `entities` at load, never changes.
    tags: BTreeMap<String, Vec<u32>>,
    players: Vec<PlayerRow>,
    clan: String,
    teams: Vec<TeamRow>,
    /// Team kind -> the player the team links first (`SF2-WORLD-OWNERS`).
    team_players: BTreeMap<u8, String>,
    /// The team a script moved a player to (`CScriptActionPlayerChangeTeam`), read over the clan
    /// table's links: present only for a player whose team a script changed.
    player_teams: BTreeMap<String, u8>,
    /// The players' quest books (`SF2-SCRIPT-CMD-QUESTSTATE`), empty at load: a quest is known
    /// once a script writes a state.
    quests: QuestLog,
    /// The players' items and goods (`SF2-SCRIPT-CMD-PLAYERGIVEITEM`), empty at load.
    inventory: Inventory,
    /// Dialog flags and conversations (`SF2-SCRIPT-CMD-SETDIALOG`), empty at load.
    dialogs: Dialogs,
    /// The boolean script flags and the one-time animation requests
    /// (`SF2-SCRIPT-CMD-PORTALENABLE`, `-PLAYONETIMEANIM`).
    script_flags: ScriptFlags,
    /// The players' unlocked buildings and upgrades (`SF2-SCRIPT-CMD-PLAYERADDBUILDING`), empty
    /// until a script adds one.
    pub(crate) tech: crate::tech::Tech,
    /// Object levers: the enabled switch and the state word (`SF2-SCRIPT-CMD-LEVERSTATE`).
    levers: Levers,
    /// Abilities scripts granted or removed, per tag (`GAME: EntityAbilityAdd/Remove`).
    abilities: Abilities,
    /// Cutscenes, speech lines and offered choices (`SF2-SCRIPT-WORLD-OPEN`: recorded for the UI).
    cutscenes: Cutscenes,
    /// The product's experience table and the players' avatar experience
    /// (`SF2-RULES-A-XPTABLE`).
    pub(crate) xp_table: XpTable,
    pub(crate) xp: BTreeMap<String, AvatarXp>,
    /// The skill tree and the equipment items' pool numbers (`SF2-HEROES-A-SKILLS`, `-A-EQUIP`),
    /// read from the stack at load.
    pub(crate) skills: SkillTable,
    pub(crate) items: ItemTable,
    /// The players' avatar sheets and hero rosters (`SF2-HEROES-A-PARTY`).
    pub(crate) rpg: BTreeMap<String, PlayerRpg>,
    /// The switch that memorizes book spells without a drag (`SF2-SPELLS-MEM-E-FILL`).
    pub(crate) fill_bar_from_book: bool,
    blocking: BlockGrid,
    blocking_agreement: (usize, usize),
    pub(crate) nodes: NodeGrid,
    pub(crate) tick: u64,
    pub(crate) rng: Rng,
    commands: Vec<Command>,
    applied_commands: u64,
    pub(crate) scheduler: PathScheduler,
    pub(crate) path_results: BTreeMap<RequestId, PathOutcome>,
    /// The job machine's state (`SF2-WORLD-JOBS`).
    pub(crate) jobs: JobSystem,
    /// The team aggro grid and the aggro loop's memory (`SF2-WORLD-AGGRO`).
    pub(crate) aggro: AggroState,
    /// The projectiles in flight (`SF2-RULES-D-PROJECTILE`).
    pub(crate) projectiles: crate::projectile::ProjectileSystem,
    /// The map's player kits (chunk 1004 and the type-13 templates of 1006/1007): the goods items
    /// and the entities each name (`SF2-RTS-KITTRANSFER`, `SF2-SKIRMISH-KIT`).
    pub(crate) kits: crate::kits::Kits,
    /// The map's object resources (chunk 1003): `(kind, [x, z])` in record order.
    pub(crate) map_resources: Vec<(u32, [f32; 2])>,
    /// The map's no-build areas and blocking objects (`SF2-RTS-PLACE`), rebuilt by every load.
    pub(crate) obstacles: crate::placement::MapObstacles,
    /// The RTS economy (`SF2-WORLD-ECONOMY`): on from the map load ([`World::load`]).
    pub(crate) economy: crate::economy::Economy,
    /// The spell table and the timed spell effects (`SF2-RULES-E-CAST`).
    pub(crate) spells: crate::spells::SpellState,
    /// The loot aspects and their rolled slots (`SF2-LOOT-*`), rolled once at load.
    pub(crate) loot: crate::loot::LootState,
    /// The figure the map's record of a tag describes (unit, level, team), for the respawn forms
    /// (`SF2-SCRIPT-CMD-SPAWNNPC`); rebuilt by every load.
    pub(crate) map_figures: BTreeMap<String, (UnitRef, u16, Option<u8>)>,
    /// The map's portal and travel-stone records (`SF2-WORLD-TRAVEL`), rebuilt by every load.
    pub(crate) travel_records: crate::travel::TravelRecords,
    /// What travel changes: portal counters, claimed stones, requests and portal orders.
    pub(crate) travel: crate::travel::TravelState,
    /// The tutorial's state block: the state flags, the text queue, the solved takes, the UI
    /// marker, the visual timer and the UI half the app sets (`SF2-WORLD-TUTORIAL`).
    pub(crate) tutorial: crate::tutorial::TutorialState,
    /// The point each tag's last scripted teleport took its figure from
    /// (`SF2-WORLD-TELEPORTBACK`).
    pub(crate) stored: crate::teleport::StoredPositions,
    /// The follow orders of the script's `FigureFollowEntity` (`SF2-WORLD-FOLLOW`).
    pub(crate) follow: crate::follow::FollowOrders,
    /// The team bytes whose sight is shared with the player (`SF2-WORLD-COMMONSIGHT`).
    pub(crate) sight: crate::sight::CommonSight,
    /// The map's atmosphere zone tags and the day/night sets a script gave them
    /// (`SF2-WORLD-ATMOZONE`).
    pub(crate) atmo: crate::atmo::AtmoOverrides,
    /// The world's time of day (`SF2-WORLD-DAYTIME`): one counter the whole simulation shares.
    pub(crate) day: crate::daytime::DayTime,
    /// The players' money, apart from the goods stock (`SF2-SCRIPT-CMD-MONEY`).
    pub(crate) money: crate::money::Money,
    /// The players' per-unit kill counters (`SF2-SCRIPT-CMD-KILLCOUNT`).
    pub(crate) kills: crate::killcount::KillCounts,
    /// The weather a script set (`SF2-SCRIPT-CMD-WEATHER`).
    pub(crate) weather: crate::weather::Weather,
    /// The AI clans a script activated or wrote to, by player (`SF2-AI-CLAN`): activation, the ten
    /// parameters, the enemy list, the tech allow list, the home point, the groups and the
    /// influence slots. The seat of `sf2-ai` reads the state through its view; the save and the
    /// state hash carry it.
    pub(crate) ai_clans: BTreeMap<String, crate::clan::ClanState>,
    /// The building rows of the database and the map's level words, rebuilt by every load
    /// (`SF2-RULES-G-BUILDINGHP`).
    pub(crate) building_rows: Arc<crate::building_hp::BuildingRows>,
    /// What the buildings have lost and what befell them.
    pub(crate) building_hp: crate::building_hp::BuildingState,
    /// The end check of a match (`SF2-SKIRMISH-ENDRULE`); empty outside one.
    pub(crate) endcheck: crate::endcheck::EndCheck,
}

impl World {
    /// Build the world from a parsed map and the layer stack of the campaign's product
    /// (`SF2-WORLD-LOAD`): a map plays on its own release's data (Shadow Wars and Dragon Storm on
    /// Gold, `SF2-PRODUCTS-CAMPAIGNS`), so the stack must hold the base layer and only layers the
    /// product mounts.
    ///
    /// The world keeps the stack's layer list and merged record count: the rules that look units
    /// and items up arrive in later lanes and will read the stack through this seam.
    ///
    /// # Errors
    ///
    /// [`LoadError`] names the layer that does not belong or the chunk that is missing or did not
    /// parse.
    pub fn load(map: &Map, stack: &LayerStack, product: Product) -> Result<Self, LoadError> {
        let layers: Vec<Layer> = stack.layers().collect();
        if layers.first() != Some(&Layer::Base) {
            return Err(LoadError::Stack("the stack has no base layer first".into()));
        }
        if let Some(extra) = layers.iter().find(|layer| !product.has_layer(**layer)) {
            return Err(LoadError::Stack(format!(
                "layer {extra:?} is not part of {}",
                product.name()
            )));
        }
        let mut world = Self::build(map, layers, stack.len(), product, Some(stack))?;
        // The economy is live from map load on every map: the engine has no "this is an RTS map"
        // state, and what a campaign map lacks is RTS entities, not a switch (`SF2-WORLD-ECONOMY`,
        // `src: 0x0060E570 [decomp]`).
        world.enable_economy(stack);
        // The spell records are the database's, there from the start (`SF2-HEROES-C-RESURRECT`).
        world.load_spells(stack);
        Ok(world)
    }

    /// Build a world with no layer stack: only the layer list and record count a test names. The
    /// world reads nothing from the database yet (`SF2-WORLD-LOAD`), so a test that needs only a
    /// map does not have to mount an install's databases.
    ///
    /// # Errors
    ///
    /// [`LoadError`] names the chunk that is missing or did not parse.
    pub fn load_bare(map: &Map, product: Product) -> Result<Self, LoadError> {
        Self::build(map, Vec::new(), 0, product, None)
    }

    fn build(
        map: &Map,
        layers: Vec<Layer>,
        db_records: usize,
        product: Product,
        stack: Option<&LayerStack>,
    ) -> Result<Self, LoadError> {
        let raw = map
            .chunk(ID_WORLD)
            .ok_or(LoadError::Missing(ID_WORLD))?
            .raw();
        let record = WorldRecord::parse(raw).map_err(|e| chunk_error(ID_WORLD, &e))?;
        let width = u32::from(record.width());
        let height = u32::from(record.height());

        let first = record
            .objects()
            .first()
            .copied()
            .ok_or(LoadError::Grids("world record has no terrain object"))?;
        let block = first.block().to_vec();
        let levels = first.levels();
        let extent = first.extent();
        let terrain = Terrain::new(levels, extent, &block)
            .map_err(|_| LoadError::Grids("terrain block does not fit its level table"))?;
        if terrain.width() != width || terrain.height() != height {
            return Err(LoadError::Grids("terrain size differs from the world's"));
        }

        let material_map = record
            .materials()
            .ok_or(LoadError::Grids("no material map"))?;
        let flag_map = record.flags().ok_or(LoadError::Grids("no flag map"))?;
        let cells = (width as usize)
            .checked_mul(height as usize)
            .ok_or(LoadError::Grids("world too large"))?;
        let mut materials = Vec::with_capacity(cells);
        let mut flags = Vec::with_capacity(cells);
        for y in 0..height {
            for x in 0..width {
                materials.push(material_map.index_at(x, y).unwrap_or(0));
                flags.push(flag_map.byte_at(x, y).unwrap_or(0));
            }
        }
        let palette_flags: Vec<u32> = (0..sf2_map::MATERIAL_SLOTS)
            .map(|slot| record.material_slot(slot).map_or(0, |entry| entry.flag()))
            .collect();

        // One source of the walk-blocking rule: the map crate's (`SF2-WORLD-BLOCK`).
        let blocking = BlockGrid::from_record(&record).ok_or(LoadError::Grids(
            "material and flag maps do not fit the world",
        ))?;
        let stored = record.grids();
        let blocking_agreement = stored
            .first()
            .map_or((0, 0), |bits| blocking.agreement(bits));
        let nodes = NodeGrid::build(&blocking);

        let mut players = Vec::new();
        if let Some(chunk) = map.chunk(ID_PLAYERS) {
            let table = Players::parse(chunk.raw()).map_err(|e| chunk_error(ID_PLAYERS, &e))?;
            for (index, player) in table.players().iter().enumerate() {
                players.push(PlayerRow {
                    index: u32::try_from(index).unwrap_or(u32::MAX),
                    name: player.name().to_owned(),
                    values: player
                        .data()
                        .values()
                        .iter()
                        .map(|pair| (pair.index(), pair.value()))
                        .collect(),
                });
            }
        }
        let mut clan = String::new();
        let mut teams = Vec::new();
        let mut team_grid = TeamGrid::new();
        if let Some(chunk) = map.chunk(ID_TEAMS) {
            let table = Teams::parse(chunk.raw()).map_err(|e| chunk_error(ID_TEAMS, &e))?;
            if let Some(first_clan) = table.teams().first() {
                first_clan.name().clone_into(&mut clan);
                // The settings triples are the team aggro grid (`SF2-WORLD-AGGRO`).
                for pair in first_clan.settings().pairs() {
                    team_grid.set(pair.first(), pair.second(), pair.value());
                }
                for entry in first_clan.entries() {
                    teams.push(TeamRow {
                        name: entry.name().to_owned(),
                        kind: entry.kind(),
                        links: entry
                            .links()
                            .iter()
                            .map(|link| TeamLinkRow {
                                slot: link.slot(),
                                player: link.player().to_owned(),
                                number: link.number(),
                                kit: link.kit().to_owned(),
                            })
                            .collect(),
                    });
                }
            }
        }
        let mut team_players: BTreeMap<u8, String> = BTreeMap::new();
        for team in &teams {
            if let Some(link) = team.links.first() {
                team_players
                    .entry(team.kind)
                    .or_insert_with(|| link.player.clone());
            }
        }

        let mut entities = Vec::new();
        let mut travel_records = crate::travel::TravelRecords::default();
        let mut travel = crate::travel::TravelState::default();
        let mut building_rows = crate::building_hp::BuildingRows::default();
        if let Some(stack) = stack {
            building_rows.load(stack);
        }
        // The authored loot lists of the two chunks that carry them, in load order; the roll is
        // the engine's (`SF2-LOOT-C-WHEN`): figures first, then objects.
        let mut figure_loot: Vec<(EntityId, Vec<crate::loot::LootEntry>)> = Vec::new();
        let mut object_loot: Vec<(EntityId, Vec<crate::loot::LootEntry>)> = Vec::new();
        if let Some(chunk) = map.chunk(ID_OBJECTS) {
            let objects = Objects::parse(chunk.raw()).map_err(|e| chunk_error(ID_OBJECTS, &e))?;
            for object in objects.objects() {
                if let Ok(id) = u32::try_from(entities.len()) {
                    travel_records.read(EntityId(id), object.entity(), &mut travel);
                    if let Some(loot) = object
                        .entity()
                        .aspects()
                        .iter()
                        .find_map(sf2_map::Aspect::loot)
                    {
                        let entries: Vec<crate::loot::LootEntry> = loot
                            .entries()
                            .iter()
                            .map(crate::loot::LootEntry::from_map)
                            .collect();
                        object_loot.push((EntityId(id), entries));
                    }
                }
                push_entity(
                    &mut entities,
                    &terrain,
                    &team_players,
                    Placed::plain(
                        EntityClass::Object,
                        object.kind(),
                        object.entity().tag(),
                        object.positioned(),
                    ),
                );
            }
        }
        if let Some(chunk) = map.chunk(ID_FIGURES) {
            let figures = Figures::parse(chunk.raw()).map_err(|e| chunk_error(ID_FIGURES, &e))?;
            for figure in figures.figures() {
                let tail = figure.tail();
                let unit = UnitRef {
                    id: tail.unit_id(),
                    category: tail.unit_category(),
                };
                if let Some(loot) = figure
                    .entity()
                    .aspects()
                    .iter()
                    .find_map(sf2_map::Aspect::loot)
                {
                    let entries: Vec<crate::loot::LootEntry> = loot
                        .entries()
                        .iter()
                        .map(crate::loot::LootEntry::from_map)
                        .collect();
                    if let Ok(id) = u32::try_from(entities.len()) {
                        figure_loot.push((EntityId(id), entries));
                    }
                }
                push_entity(
                    &mut entities,
                    &terrain,
                    &team_players,
                    Placed {
                        class: EntityClass::Figure,
                        kind: unit.id,
                        tag: figure.entity().tag(),
                        positioned: figure.positioned(),
                        rts: false,
                        team: Some(tail.team()),
                        unit: Some(unit),
                        level: tail.level(),
                    },
                );
            }
        }
        if let Some(chunk) = map.chunk(ID_BUILDINGS) {
            let buildings =
                Buildings::parse(chunk.raw()).map_err(|e| chunk_error(ID_BUILDINGS, &e))?;
            for building in buildings.buildings() {
                if let Ok(id) = u32::try_from(entities.len()) {
                    building_rows.set_word(EntityId(id), building.word());
                }
                push_entity(
                    &mut entities,
                    &terrain,
                    &team_players,
                    Placed {
                        rts: building.rts(),
                        team: Some(building.team()),
                        ..Placed::plain(
                            EntityClass::Building,
                            u32::from(building.id()),
                            building.entity().tag(),
                            building.positioned(),
                        )
                    },
                );
            }
        }
        if let Some(chunk) = map.chunk(ID_PORTALS) {
            let portals = Portals::parse(chunk.raw()).map_err(|e| chunk_error(ID_PORTALS, &e))?;
            for portal in portals.portals() {
                push_entity(
                    &mut entities,
                    &terrain,
                    &team_players,
                    Placed::plain(
                        EntityClass::Portal,
                        0,
                        Some(portal.name()).filter(|name| !name.is_empty()),
                        portal.positioned(),
                    ),
                );
            }
        }

        // The loot roll (`SF2-LOOT-B-ROLL`, `SF2-LOOT-C-WHEN`): every authored list once, before
        // the first tick, one draw per entry; figures in id order first, then objects, as the
        // engine's session-start walk does (`src: 0x007F2C10 [decomp]`). The draws come from the
        // world's own stream, which the save then carries (`SF2-LOOT-B-SLOT`).
        let mut rng = Rng::stand_in();
        let loot = crate::loot::LootState::roll(
            figure_loot.into_iter().chain(object_loot).collect(),
            &mut rng,
        );

        if let Some(chunk) = map.chunk(ID_KITS) {
            sf2_map::PlayerKits::parse(chunk.raw()).map_err(|e| chunk_error(ID_KITS, &e))?;
        }
        let kits = crate::kits::Kits::read(map, &entities);
        let obstacles = crate::placement::MapObstacles::read(map, &entities)
            .map_err(|e| chunk_error(crate::placement::ID_NO_BUILD, &e))?;
        let mut map_resources = Vec::new();
        if let Some(chunk) = map.chunk(ID_RESOURCES) {
            let table = sf2_map::ObjectResources::parse(chunk.raw())
                .map_err(|e| chunk_error(ID_RESOURCES, &e))?;
            for resource in table.resources() {
                let position = resource.positioned().position();
                map_resources.push((resource.kind(), [position[0], position[2]]));
            }
        }

        let mut tags: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for entity in &entities {
            if let Some(tag) = &entity.tag {
                tags.entry(tag.clone()).or_default().push(entity.id.0);
            }
        }

        // The first figure record of each tag, in load order (the engine's tag map keeps the
        // first registration, `src: 0x007E8210`, `0x0054C6D0 [decomp]`).
        let mut map_figures = BTreeMap::new();
        for entity in &entities {
            if let (Some(tag), Some(unit)) = (&entity.tag, entity.unit) {
                map_figures
                    .entry(tag.clone())
                    .or_insert((unit, entity.level, entity.team));
            }
        }

        let mut jobs = JobSystem::new();
        if let Some(stack) = stack {
            attach_unit_stats(&mut entities, stack);
            for entity in &entities {
                if let Some(unit) = entity.unit {
                    jobs.register(stack, entity.id, unit);
                }
            }
        }

        Ok(Self {
            product,
            layers,
            db_records,
            width,
            height,
            levels,
            extent,
            block,
            materials,
            flags,
            palette_flags,
            entities,
            tags,
            players,
            clan,
            teams,
            team_players,
            player_teams: BTreeMap::new(),
            quests: QuestLog::new(),
            inventory: Inventory::new(),
            dialogs: Dialogs::new(),
            script_flags: ScriptFlags::new(),
            tech: crate::tech::Tech::new(),
            levers: Levers::default(),
            abilities: Abilities::default(),
            cutscenes: Cutscenes::default(),
            xp_table: stack.map_or_else(XpTable::default, XpTable::from_stack),
            xp: BTreeMap::new(),
            skills: stack.map_or_else(SkillTable::default, SkillTable::from_stack),
            items: stack.map_or_else(ItemTable::default, ItemTable::from_stack),
            rpg: BTreeMap::new(),
            fill_bar_from_book: false,
            blocking,
            blocking_agreement,
            nodes,
            tick: 0,
            rng,
            commands: Vec::new(),
            applied_commands: 0,
            scheduler: PathScheduler::default(),
            path_results: BTreeMap::new(),
            jobs,
            aggro: AggroState::new(team_grid),
            projectiles: crate::projectile::ProjectileSystem::new(),
            kits,
            map_resources,
            obstacles,
            economy: crate::economy::Economy::default(),
            spells: crate::spells::SpellState::new(),
            loot,
            map_figures,
            travel_records,
            travel,
            tutorial: crate::tutorial::TutorialState::new(),
            stored: crate::teleport::StoredPositions::default(),
            follow: crate::follow::FollowOrders::default(),
            sight: crate::sight::CommonSight::default(),
            atmo: crate::atmo::AtmoOverrides::from_map(map),
            day: crate::daytime::DayTime::start(),
            money: crate::money::Money::new(),
            kills: crate::killcount::KillCounts::new(),
            weather: crate::weather::Weather::new(),
            ai_clans: BTreeMap::new(),
            building_rows: Arc::new(building_rows),
            building_hp: crate::building_hp::BuildingState::default(),
            endcheck: crate::endcheck::EndCheck::default(),
        })
    }

    /// The clan state of a player, `None` until a script activates it or writes to it
    /// (`SF2-AI-CLAN`).
    #[must_use]
    pub fn clan_state(&self, player: &str) -> Option<&crate::clan::ClanState> {
        self.ai_clans.get(player)
    }

    /// The clan state of a player, for the seat that decides on it and the script that writes it.
    pub fn clan_state_mut(&mut self, player: &str) -> Option<&mut crate::clan::ClanState> {
        self.ai_clans.get_mut(player)
    }

    /// Create the player's clan state if it does not exist yet (the engine's map load makes one
    /// per AI player, `SF2-AI-OBJECTS`) and answer it.
    pub fn clan_state_or_insert(&mut self, player: &str) -> &mut crate::clan::ClanState {
        self.ai_clans
            .entry(player.to_string())
            .or_insert_with(|| crate::clan::ClanState::new(player))
    }

    /// Set the player's clan state (the seat writes its tick back through it).
    pub fn set_clan_state(&mut self, player: &str, clan: crate::clan::ClanState) {
        self.ai_clans.insert(player.to_string(), clan);
    }

    /// Every clan state, by player name in name order.
    #[must_use]
    pub fn clan_states(&self) -> &BTreeMap<String, crate::clan::ClanState> {
        &self.ai_clans
    }

    /// Activate a player's clan (`PlayerActivate`, `0x00A3D760`): state 2, the world clock stored
    /// as the activation clock, both strategic maps fresh. `None` when the map has no such player.
    pub fn activate_clan(&mut self, player: &str) -> Option<crate::clan::ActivationState> {
        if !self.has_player(player) {
            return None;
        }
        let now = self.tick;
        Some(self.clan_state_or_insert(player).activate(now))
    }

    /// Deactivate a player's clan (`AIPlayerDeactivate`, `0x00A3C940`): state 3, the entities stay.
    /// `None` when the map has no such player.
    pub fn deactivate_clan(&mut self, player: &str) -> Option<crate::clan::ActivationState> {
        if !self.has_player(player) {
            return None;
        }
        Some(self.clan_state_or_insert(player).deactivate())
    }

    /// The install this world was built for.
    #[must_use]
    pub fn product(&self) -> Product {
        self.product
    }

    /// How many merged database records the world's layer stack held (a fingerprint, not yet used).
    #[must_use]
    pub fn db_records(&self) -> usize {
        self.db_records
    }

    /// The layers of the stack the world was built from, oldest first (empty for
    /// [`World::load_bare`]).
    #[must_use]
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// Map width in cells.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Map height in cells.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The height field with its level table, borrowed from the world's own copy.
    /// `None` cannot happen for a loaded world (the block was checked against its level table).
    #[must_use]
    pub fn terrain(&self) -> Option<Terrain<'_>> {
        Terrain::new(self.levels, self.extent, &self.block).ok()
    }

    /// The terrain height at a world position (`SF2-MAP-TERRAIN`).
    #[must_use]
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        self.terrain()?.height_at(x, z)
    }

    /// The material slot index of a cell.
    #[must_use]
    pub fn material_at(&self, x: u32, y: u32) -> Option<u8> {
        cell(&self.materials, self.width, self.height, x, y)
    }

    /// The flag byte of a cell.
    #[must_use]
    pub fn flag_at(&self, x: u32, y: u32) -> Option<u8> {
        cell(&self.flags, self.width, self.height, x, y)
    }

    /// The palette flag of a material slot: non-zero marks the material unwalkable.
    #[must_use]
    pub fn palette_flag(&self, material: u8) -> u32 {
        self.palette_flags
            .get(usize::from(material))
            .copied()
            .unwrap_or(0)
    }

    /// The static blocking grid derived at load.
    #[must_use]
    pub fn blocking(&self) -> &BlockGrid {
        &self.blocking
    }

    /// `(cells where the derived grid equals the map's stored 1-bit grid, cells)`.
    #[must_use]
    pub fn blocking_agreement(&self) -> (usize, usize) {
        self.blocking_agreement
    }

    /// The path machine's node grid (twice the cell resolution).
    #[must_use]
    pub fn nodes(&self) -> &NodeGrid {
        &self.nodes
    }

    /// The flying height of a cell, from the formula and not from the stored grid.
    #[must_use]
    pub fn flying_height(&self, x: u32, y: u32) -> Option<f32> {
        grid::flying_height(&self.terrain()?, x, y)
    }

    /// Every entity, in id order.
    #[must_use]
    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    /// One entity by id.
    #[must_use]
    pub fn entity(&self, id: EntityId) -> Option<&Entity> {
        self.entities.get(usize::try_from(id.0).ok()?)
    }

    /// How many entities one class holds.
    #[must_use]
    pub fn count(&self, class: EntityClass) -> usize {
        self.entities.iter().filter(|e| e.class == class).count()
    }

    /// Every entity carrying `tag` (any chunk), in id order, vanished ones included. A tag is not
    /// unique (`SF2-SCRIPT-CMD-FIGUREISDEAD`), and the match is exact: the world keeps the
    /// spelling the map's record has (`SF2-WORLD-TAGS`).
    pub fn entities_tagged<'a>(&'a self, tag: &str) -> impl Iterator<Item = &'a Entity> + 'a {
        self.tags
            .get(tag)
            .into_iter()
            .flatten()
            .filter_map(|id| self.entities.get(usize::try_from(*id).ok()?))
    }

    /// Every entity carrying `tag` that is still in the world.
    pub fn living_tagged<'a>(&'a self, tag: &str) -> impl Iterator<Item = &'a Entity> + 'a {
        self.entities_tagged(tag).filter(|entity| entity.alive)
    }

    /// Take one entity out of the world (`FigureVanish`): `true` when it was there. Its record and
    /// number stay, so ids never shift.
    pub fn remove_entity(&mut self, id: EntityId) -> bool {
        let Some(entity) = usize::try_from(id.0)
            .ok()
            .and_then(|at| self.entities.get_mut(at))
        else {
            return false;
        };
        std::mem::replace(&mut entity.alive, false)
    }

    /// The living entity a single-entity script action means by `tag`: the tag's first carrier in
    /// load order (`SF2-SCRIPT-WORLD-ONE`).
    #[must_use]
    pub fn first_tagged(&self, tag: &str) -> Option<EntityId> {
        self.living_tagged(tag).next().map(|entity| entity.id)
    }

    /// Hand a living figure to the team of this kind, and so to the player the team links
    /// (`SF2-SCRIPT-CMD-FIGURETEAMTRANSFER`). `false` for anything else.
    pub fn set_team(&mut self, figure: EntityId, kind: u8) -> bool {
        let owner = self.team_players.get(&kind).cloned();
        match self.entity_mut(figure) {
            Some(entity) if entity.alive && entity.class == EntityClass::Figure => {
                entity.team = Some(kind);
                entity.owner = owner;
                true
            }
            _ => false,
        }
    }

    /// Give a living figure to a player, and to the team the player is linked in
    /// (`SF2-SCRIPT-CMD-FIGUREPLAYERTRANSFER`). `false` for anything else.
    pub fn set_player(&mut self, figure: EntityId, player: &str) -> bool {
        let team = self.player_team(player);
        match self.entity_mut(figure) {
            Some(entity) if entity.alive && entity.class == EntityClass::Figure => {
                entity.owner = Some(player.to_owned());
                entity.team = team.or(entity.team);
                true
            }
            _ => false,
        }
    }

    /// Take every entity carrying `tag` out of the world; how many were removed
    /// (`SF2-WORLD-TAGS`).
    pub fn remove_tagged(&mut self, tag: &str) -> usize {
        let ids: Vec<u32> = self.tags.get(tag).cloned().unwrap_or_default();
        ids.into_iter()
            .filter(|id| self.remove_entity(EntityId(*id)))
            .count()
    }

    /// `BuildingDestroy{Tag}` (`CScriptActionKillBuilding`, Execute `0x008650F0 [decomp]`): every
    /// living building carrying the tag is destroyed, and how many were. The engine's handler
    /// walks the tag's entities and takes only class 2 (buildings), so a figure of the same tag is
    /// left alone.
    pub fn destroy_tagged_buildings(&mut self, tag: &str) -> usize {
        let ids: Vec<u32> = self.tags.get(tag).cloned().unwrap_or_default();
        ids.into_iter()
            .filter(|id| self.destroy_building(EntityId(*id)))
            .count()
    }

    /// Is `name` a player of this map: a row of the player table or a player a team links
    /// (`SF2-WORLD-PLAYERS`)? The match is exact.
    #[must_use]
    pub fn has_player(&self, name: &str) -> bool {
        self.players.iter().any(|player| player.name == name)
            || self
                .teams
                .iter()
                .any(|team| team.links.iter().any(|link| link.player == name))
    }

    /// How many living entities of `class` `player` owns (`SF2-WORLD-OWNERS`).
    #[must_use]
    pub fn owned_count(&self, player: &str, class: EntityClass) -> usize {
        self.entities
            .iter()
            .filter(|e| e.alive && e.class == class && e.owner.as_deref() == Some(player))
            .count()
    }

    /// The player table.
    #[must_use]
    pub fn players(&self) -> &[PlayerRow] {
        &self.players
    }

    /// The clan table's name (`Westguard`, `2vs2`, ...).
    #[must_use]
    pub fn clan(&self) -> &str {
        &self.clan
    }

    /// The team entries of the clan table.
    #[must_use]
    pub fn teams(&self) -> &[TeamRow] {
        &self.teams
    }

    /// The player a team links first (`SF2-WORLD-OWNERS`): the owner of everything placed with
    /// that team. `None` for a team without links (`tm_Neutral`, `tm_Animal`, `tm_Creep`).
    #[must_use]
    pub fn team_player(&self, kind: u8) -> Option<&str> {
        self.team_players.get(&kind).map(String::as_str)
    }

    /// The team a player is linked in: the entry's kind. A team a script moved the player to
    /// (`CScriptActionPlayerChangeTeam`) wins over the clan table's link.
    #[must_use]
    pub fn player_team(&self, player: &str) -> Option<u8> {
        self.player_teams.get(player).copied().or_else(|| {
            self.teams
                .iter()
                .find(|team| team.links.iter().any(|link| link.player == player))
                .map(|team| team.kind)
        })
    }

    /// `PlayerTeamTransfer{Player, Team}` (`CScriptActionPlayerChangeTeam`, Execute
    /// `0x008655C0 [decomp]`): the player joins another team, and every entity it owns joins that
    /// team too (the engine's handler walks the player's figures and buildings twice and sets
    /// their team to the new one). The team is the clan table's `kind`; a player or team the map
    /// does not carry changes nothing. What a script changed is saved and hashed with the world
    /// (`SF2-SAVE`, "version NEXT added").
    pub fn set_player_team(&mut self, player: &str, kind: u8) -> bool {
        if !self.has_player(player) || !self.teams.iter().any(|team| team.kind == kind) {
            return false;
        }
        for entity in &mut self.entities {
            if entity.owner.as_deref() == Some(player)
                && matches!(entity.class, EntityClass::Figure | EntityClass::Building)
            {
                entity.team = Some(kind);
            }
        }
        self.player_teams.insert(player.to_owned(), kind);
        true
    }

    /// The players the map links as human (`HUMAN_SLOT`), in team-table order.
    #[must_use]
    pub fn human_players(&self) -> Vec<&str> {
        self.teams
            .iter()
            .flat_map(|team| team.links.iter())
            .filter(|link| link.slot == HUMAN_SLOT)
            .map(|link| link.player.as_str())
            .collect()
    }

    /// Create a figure while the world runs: built from its unit record and level, owned by
    /// `owner` and in that player's team, registered under its tag. `None` when the stack holds
    /// no such record (nothing is created).
    pub fn spawn_figure(&mut self, stack: &LayerStack, spawn: Spawn<'_>) -> Option<EntityId> {
        let stats = unit_stats(stack, spawn.unit, spawn.level)?;
        let ground = self
            .terrain()
            .and_then(|terrain| terrain.height_at(spawn.at[0], spawn.at[1]));
        let id = EntityId(u32::try_from(self.entities.len()).ok()?);
        let team = spawn.owner.and_then(|player| self.player_team(player));
        self.entities.push(Entity {
            id,
            class: EntityClass::Figure,
            kind: spawn.unit.id,
            position: [spawn.at[0], ground.unwrap_or(0.0), spawn.at[1]],
            ground,
            offset: 0.0,
            rotation: [0.0; 3],
            tag: spawn.tag.map(str::to_owned),
            rts: false,
            alive: true,
            owner: spawn.owner.map(str::to_owned),
            team,
            unit: Some(spawn.unit),
            level: spawn.level,
            stats: Some(stats),
        });
        if let Some(tag) = spawn.tag {
            self.tags.entry(tag.to_owned()).or_default().push(id.0);
        }
        self.jobs.register(stack, id, spawn.unit);
        Some(id)
    }

    /// Register an entity under a script tag: the tag index a spawned object or figure joins, so
    /// `FigureIsAlive`, `figures_with_tag` and every range condition see it
    /// (`SF2-WORLD-TAGS`). A tag is not unique; the index keeps every carrier in id order.
    pub(crate) fn index_tag(&mut self, tag: &str, id: EntityId) {
        self.tags.entry(tag.to_owned()).or_default().push(id.0);
    }

    /// Give an entity another tag, or none: its record and the tag index change together (the
    /// index keeps id order, as a load rebuilds it).
    pub(crate) fn set_tag(&mut self, id: EntityId, tag: Option<String>) {
        let Some(entity) = self.entity_mut(id) else {
            return;
        };
        let old = std::mem::replace(&mut entity.tag, tag.clone());
        if let Some(carriers) = old.as_ref().and_then(|old| self.tags.get_mut(old)) {
            carriers.retain(|carrier| *carrier != id.0);
        }
        if old.is_some_and(|old| self.tags.get(&old).is_some_and(Vec::is_empty)) {
            self.tags.retain(|_, carriers| !carriers.is_empty());
        }
        if let Some(tag) = tag {
            let carriers = self.tags.entry(tag).or_default();
            if let Err(at) = carriers.binary_search(&id.0) {
                carriers.insert(at, id.0);
            }
        }
    }

    /// The players' quest books (`SF2-SCRIPT-CMD-QUESTSTATE`).
    #[must_use]
    pub fn quests(&self) -> &QuestLog {
        &self.quests
    }

    /// The quest books, for a script action to write.
    pub fn quests_mut(&mut self) -> &mut QuestLog {
        &mut self.quests
    }

    /// The players' items and goods (`SF2-SCRIPT-CMD-PLAYERGIVEITEM`).
    #[must_use]
    pub fn inventory(&self) -> &Inventory {
        &self.inventory
    }

    /// The items and goods, for a script action to write.
    pub fn inventory_mut(&mut self) -> &mut Inventory {
        &mut self.inventory
    }

    /// Dialog flags and conversations (`SF2-SCRIPT-CMD-SETDIALOG`).
    #[must_use]
    pub fn dialogs(&self) -> &Dialogs {
        &self.dialogs
    }

    /// The dialog store, for a script action to write.
    pub fn dialogs_mut(&mut self) -> &mut Dialogs {
        &mut self.dialogs
    }

    /// The boolean script flags and the one-time animation requests.
    #[must_use]
    pub fn script_flags(&self) -> &ScriptFlags {
        &self.script_flags
    }

    /// The script flags, for a script action to write.
    pub fn script_flags_mut(&mut self) -> &mut ScriptFlags {
        &mut self.script_flags
    }

    /// The world's time of day (`SF2-WORLD-DAYTIME`): the one clock every timer-independent
    /// day/night test reads. Advanced one counter unit per step.
    #[must_use]
    pub fn day_time(&self) -> crate::daytime::DayTime {
        self.day
    }

    /// Put the clock at a stated time (a test, a scenario or a map that starts at another hour).
    pub fn set_day_time(&mut self, day: crate::daytime::DayTime) {
        self.day = day;
    }

    /// The players' money (`SF2-SCRIPT-CMD-MONEY`), apart from the goods stock.
    #[must_use]
    pub fn money(&self) -> &crate::money::Money {
        &self.money
    }

    /// The money store, for a script action to write.
    pub fn money_mut(&mut self) -> &mut crate::money::Money {
        &mut self.money
    }

    /// `AvatarGoldGive`: add to the player's purse (`src: 0x007C8640`).
    pub fn give_money(&mut self, player: &str, amount: u32) {
        self.money.give(player, amount);
    }

    /// `AvatarGoldTake`: take from the player's purse, floors at 0 (`src: 0x007C8800`).
    pub fn take_money(&mut self, player: &str, amount: u32) {
        self.money.take(player, amount);
    }

    /// `AvatarHasGold`: is the purse at least `amount` (`src: 0x00A12700`)?
    #[must_use]
    pub fn has_money(&self, player: &str, amount: u32) -> bool {
        self.money.has(player, amount)
    }

    /// The per-unit kill counters (`SF2-SCRIPT-CMD-KILLCOUNT`).
    #[must_use]
    pub fn kills(&self) -> &crate::killcount::KillCounts {
        &self.kills
    }

    /// The kill counters, for a script action to write.
    pub fn kills_mut(&mut self) -> &mut crate::killcount::KillCounts {
        &mut self.kills
    }

    /// The weather a script set (`SF2-SCRIPT-CMD-WEATHER`); `None` until one does.
    #[must_use]
    pub fn weather(&self) -> &crate::weather::Weather {
        &self.weather
    }

    /// The weather store, for a script action to write.
    pub fn weather_mut(&mut self) -> &mut crate::weather::Weather {
        &mut self.weather
    }

    /// Object levers: the enabled switch and the state word (`SF2-SCRIPT-CMD-LEVERSTATE`).
    #[must_use]
    pub fn levers(&self) -> &Levers {
        &self.levers
    }

    /// The lever store, for a script action to write.
    pub fn levers_mut(&mut self) -> &mut Levers {
        &mut self.levers
    }

    /// The abilities scripts granted or removed, per tag.
    #[must_use]
    pub fn abilities(&self) -> &Abilities {
        &self.abilities
    }

    /// The ability grants, for a script action to write.
    pub fn abilities_mut(&mut self) -> &mut Abilities {
        &mut self.abilities
    }

    /// Cutscenes, speech lines and offered choices (recorded for the UI).
    #[must_use]
    pub fn cutscenes(&self) -> &Cutscenes {
        &self.cutscenes
    }

    /// The cutscene store, for a script action to write.
    pub fn cutscenes_mut(&mut self) -> &mut Cutscenes {
        &mut self.cutscenes
    }

    /// Ticks run so far.
    #[must_use]
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Game time in milliseconds.
    #[must_use]
    pub fn time_ms(&self) -> u64 {
        self.tick * u64::from(TICK_MS)
    }

    /// The world's random stream.
    #[must_use]
    pub fn rng(&self) -> &Rng {
        &self.rng
    }

    /// The random stream, for the rules that draw from it.
    pub fn rng_mut(&mut self) -> &mut Rng {
        &mut self.rng
    }

    /// Replace the random stream (a replay seeds it with the traced words).
    pub fn seed_rng(&mut self, rng: Rng) {
        self.rng = rng;
    }

    /// Queue a command for the next step.
    pub fn push_command(&mut self, command: Command) {
        self.commands.push(command);
    }

    /// Commands waiting for the next step.
    #[must_use]
    pub fn queued_commands(&self) -> usize {
        self.commands.len()
    }

    /// Commands applied so far.
    #[must_use]
    pub fn applied_commands(&self) -> u64 {
        self.applied_commands
    }

    /// Finished path searches by request id.
    #[must_use]
    pub fn path_results(&self) -> &BTreeMap<RequestId, PathOutcome> {
        &self.path_results
    }

    /// Searches still waiting in the scheduler.
    #[must_use]
    pub fn pending_paths(&self) -> usize {
        self.scheduler.pending()
    }

    /// One 100 ms step: queued commands are applied in order, the path scheduler spends its
    /// budget, every figure's running job runs one tick (`SF2-WORLD-JOBS`), the figures regenerate
    /// and the tick counter advances.
    pub fn step(&mut self) {
        let commands = std::mem::take(&mut self.commands);
        for command in commands {
            self.applied_commands += 1;
            self.forget_portal_order(&command);
            match command {
                Command::Nop => {}
                Command::Goto { entity, target } => self.order_goto(entity, target),
                Command::Attack { entity, target } => {
                    self.note_target(entity, target);
                    self.order_attack(entity, target);
                }
                Command::Stop { entity } => self.order_stop(entity),
                Command::UsePortal { entity, portal } => self.order_portal(entity, portal),
                Command::Gather { .. }
                | Command::PlaceBuilding { .. }
                | Command::Build { .. }
                | Command::Train { .. }
                | Command::Upgrade { .. }
                | Command::SetRally { .. } => self.economy_command(command),
                Command::Cast {
                    caster,
                    spell,
                    target,
                } => self.order_cast(caster, spell, target),
                Command::HallRevive { hall, who } => {
                    self.hall_revive(hall, who).ok();
                }
                Command::RequestPath {
                    start,
                    goal,
                    min_state,
                } => {
                    self.scheduler.request(start, goal, min_state);
                }
            }
        }
        for (id, outcome) in self.scheduler.tick(&self.nodes) {
            self.path_results.insert(id, outcome);
        }
        self.step_projectiles();
        self.step_spells();
        let seen = self.jobs.events.len();
        self.step_jobs();
        self.step_follow();
        self.step_aggro(seen);
        self.step_economy();
        self.step_portal_orders();
        self.step_skulls();
        crate::regen::step(&mut self.entities, self.tick);
        // The day clock moves with the tick: one counter unit per 100 ms step
        // (`SF2-WORLD-DAYTIME`, the stated stand-in for the engine's own increment).
        self.day.advance_ticks(1);
        self.tick += 1;
        // The match's end check runs on its own two-second timer (`SF2-SKIRMISH-ENDRULE`).
        self.step_end_check();
    }

    /// One entity for the rules that change it (`combat`, `regen`, `spellmem`).
    pub fn entity_mut(&mut self, id: EntityId) -> Option<&mut Entity> {
        self.entities.get_mut(usize::try_from(id.0).ok()?)
    }

    /// A hash of everything a step never changes by itself: grids, terrain, entities, players and
    /// teams.
    #[must_use]
    pub fn content_hash(&self) -> u64 {
        let mut hash = Fnv::new();
        hash.word(u64::from(self.width));
        hash.word(u64::from(self.height));
        hash.bytes(&self.block);
        hash.bytes(&self.materials);
        hash.bytes(&self.flags);
        for flag in &self.palette_flags {
            hash.word(u64::from(*flag));
        }
        for bit in self.blocking.bits() {
            hash.bytes(&[u8::from(*bit)]);
        }
        hash.bytes(self.nodes.states());
        for entity in &self.entities {
            hash.word(u64::from(entity.id.0));
            hash.word(entity.class as u64);
            hash.word(u64::from(entity.kind));
            for value in entity.position.iter().chain(entity.rotation.iter()) {
                hash.word(u64::from(value.to_bits()));
            }
            hash.text(entity.tag.as_deref().unwrap_or(""));
            hash.word(u64::from(entity.rts));
            hash.word(u64::from(entity.level));
            hash.word(entity.team.map_or(0, |team| u64::from(team) + 1));
            if let Some(unit) = entity.unit {
                hash.word(u64::from(unit.id));
                hash.word(u64::from(unit.category));
            }
        }
        for player in &self.players {
            hash.text(&player.name);
            for (key, value) in &player.values {
                hash.word(u64::from(*key));
                hash.word(u64::from(*value));
            }
        }
        hash.text(&self.clan);
        for team in &self.teams {
            hash.text(&team.name);
            hash.word(u64::from(team.kind));
            for link in &team.links {
                hash.word(u64::from(link.slot));
                hash.text(&link.player);
                hash.word(u64::from(link.number));
                hash.text(&link.kit);
            }
        }
        for (player, team) in &self.player_teams {
            hash.text(player);
            hash.word(u64::from(*team));
        }
        for word in self.aggro.grid_words() {
            hash.word(word);
        }
        hash.finish()
    }

    /// A hash of the whole simulation state: [`Self::content_hash`], the tick, the random stream
    /// and the path queue and results. Two runs from the same inputs agree at every tick.
    #[must_use]
    pub fn state_hash(&self) -> u64 {
        let mut hash = Fnv::new();
        hash.word(self.content_hash());
        hash.word(self.tick);
        let (a, b, c) = self.rng.words();
        hash.word(u64::from(a));
        hash.word(u64::from(b));
        hash.word(u64::from(c));
        hash.word(self.applied_commands);
        for entity in &self.entities {
            hash.word(u64::from(entity.alive));
            hash.text(entity.owner.as_deref().unwrap_or(""));
            if let Some(stats) = &entity.stats {
                hash.word(stats.digest());
            }
        }
        self.hash_script_state(&mut hash);
        hash.bytes(&self.travel.words());
        hash.word(self.scheduler.pending() as u64);
        for word in self.aggro.words() {
            hash.word(word);
        }
        for (id, digest) in self.jobs.digest() {
            hash.word(u64::from(id));
            hash.word(digest);
        }
        for word in self.projectiles.words() {
            hash.word(word);
        }
        for word in self.economy.words() {
            hash.word(word);
        }
        for word in self.spells.words() {
            hash.word(word);
        }
        let mut loot = Writer::new();
        loot.put(&self.loot);
        hash.bytes(&loot.finish());
        // The script state this lane added (`SF2-WORLD-FOLLOW`, `-TELEPORTBACK`,
        // `-COMMONSIGHT`, `-ATMOZONE`): written through their save encodings.
        let mut script = Writer::new();
        script.put(&self.stored);
        script.put(&self.follow);
        script.put(&self.sight);
        script.put(&self.atmo);
        // The clock and the stores the batch-six command classes write (`SF2-WORLD-DAYTIME`,
        // `SF2-SCRIPT-CMD-MONEY`, `-KILLCOUNT`, `-WEATHER`).
        script.put(&self.day);
        script.put(&self.money);
        script.put(&self.kills);
        script.put(&self.weather);
        hash.bytes(&script.finish());
        // The AI clans a script wrote and the seat ticks (`SF2-AI-CLAN`): activation, the ten
        // parameters, the groups, the enemy and tech lists, the home point and the influence slots.
        let mut clans = Writer::new();
        crate::clan::write_clans(&mut clans, &self.ai_clans);
        hash.bytes(&clans.finish());
        for word in self
            .building_hp
            .words()
            .into_iter()
            .chain(self.endcheck.words())
        {
            hash.word(word);
        }
        for (id, outcome) in &self.path_results {
            hash.word(*id);
            match outcome {
                PathOutcome::Found(nodes) => {
                    hash.word(1);
                    for (x, y) in nodes {
                        hash.word(u64::from(*x));
                        hash.word(u64::from(*y));
                    }
                }
                PathOutcome::NoPath => hash.word(0),
            }
        }
        hash.finish()
    }

    /// The script-visible stores a machine can change (`SF2-SCRIPT-WORLD`): the quest books, the
    /// items and goods, the dialog flags and conversations, and the boolean flags with the
    /// animation queue. Part of [`World::state_hash`], so two runs that set different flags
    /// differ.
    fn hash_script_state(&self, hash: &mut Fnv) {
        hash.word(self.quests.len() as u64);
        for (player, quest, entry) in self.quests.entries() {
            hash.text(player);
            hash.text(quest);
            hash.word(entry.state.word() as u64);
            hash.word(u64::from(entry.reactivate));
        }
        hash.word(self.inventory.len() as u64);
        for (player, key, count) in self.inventory.items() {
            hash.text(player);
            hash.word(key.kind as u64);
            hash.word(key.id as u64);
            hash.word(count as u64);
        }
        for (player, resource, amount) in self.inventory.goods() {
            hash.text(player);
            hash.word(resource as u64);
            hash.word(amount as u64);
        }
        for (tag, dialog) in self.dialogs.dialogs() {
            hash.text(tag);
            hash.word(dialog.kind as u64);
            hash.word(match dialog.enabled {
                Some(true) => 1,
                Some(false) => 2,
                None => 0,
            });
        }
        for (player, tag, session) in self.dialogs.conversations() {
            hash.text(player);
            hash.text(tag);
            hash.word(u64::from(session.running));
            hash.word(u64::from(session.ended));
            hash.word(session.selection.map_or(u64::MAX, |choice| choice as u64));
        }
        for (tag, enabled) in self.script_flags.portals() {
            hash.text(tag);
            hash.word(u64::from(enabled));
        }
        for (player, kit) in self.script_flags.kits() {
            hash.text(player);
            hash.text(kit);
        }
        hash.word(match self.script_flags.travel() {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        });
        for tag in self.script_flags.unswappable() {
            hash.text(tag);
        }
        for (fog, reveal) in self.script_flags.reveals_all() {
            hash.word(fog as u64);
            hash.text(&reveal.tag);
            for value in [reveal.range, reveal.height] {
                hash.word(u64::from(value.to_bits()));
            }
            hash.word(reveal.flag as u64);
        }
        for request in self.script_flags.anims() {
            hash.text(&request.tag);
            hash.text(&request.file);
            hash.word(u64::from(request.looped));
        }
        for (tag, enabled) in self.levers.switches() {
            hash.text(tag);
            hash.word(u64::from(enabled));
        }
        for (tag, state) in self.levers.states() {
            hash.text(tag);
            hash.word(state as u64);
        }
        for (tag, abilities) in self.abilities.grants() {
            hash.text(tag);
            for ability in abilities {
                hash.word(u64::from(*ability));
            }
        }
        hash.word(self.cutscenes.begun().len() as u64);
        for run in self.cutscenes.begun() {
            hash.text(&run.music);
        }
        hash.word(u64::from(self.cutscenes.active().is_some()));
        for line in self.cutscenes.lines() {
            hash.word(line.kind as u64);
            hash.text(&line.text_tag);
            hash.text(&line.speaker);
            hash.text(&line.text);
            hash.word(line.tail as u64);
        }
        for choice in self.cutscenes.choices() {
            hash.text(&choice.text_tag);
            hash.text(&choice.text);
            hash.word(u64::from(choice.number));
        }
        hash.word(u64::from(self.cutscenes.shows()));
        hash.word(self.xp_table.len() as u64);
        for (player, avatar) in &self.xp {
            hash.text(player);
            hash.word(u64::from(avatar.xp));
            hash.word(u64::from(avatar.level));
            hash.word(u64::from(avatar.skill_points));
            hash.word(u64::from(avatar.heroes));
        }
        let mut rpg = Writer::new();
        rpg.put(&self.rpg);
        rpg.put(&self.fill_bar_from_book);
        hash.bytes(&rpg.finish());
        let mut tutorial = Writer::new();
        tutorial.put(&self.tutorial);
        hash.bytes(&tutorial.finish());
    }
}

fn cell(data: &[u8], width: u32, height: u32, x: u32, y: u32) -> Option<u8> {
    if x >= width || y >= height {
        return None;
    }
    let at = (y as usize)
        .checked_mul(width as usize)?
        .checked_add(x as usize)?;
    data.get(at).copied()
}

/// What a record gives the world to build an entity from.
struct Placed<'a> {
    class: EntityClass,
    kind: u32,
    tag: Option<&'a str>,
    positioned: &'a sf2_map::Positioned,
    rts: bool,
    team: Option<u8>,
    unit: Option<UnitRef>,
    level: u16,
}

impl<'a> Placed<'a> {
    fn plain(
        class: EntityClass,
        kind: u32,
        tag: Option<&'a str>,
        positioned: &'a sf2_map::Positioned,
    ) -> Self {
        Self {
            class,
            kind,
            tag,
            positioned,
            rts: false,
            team: None,
            unit: None,
            level: 0,
        }
    }
}

fn push_entity(
    out: &mut Vec<Entity>,
    terrain: &Terrain<'_>,
    team_players: &BTreeMap<u8, String>,
    placed: Placed<'_>,
) {
    let position = placed.positioned.position();
    let ground = terrain.height_at(position[0], position[2]);
    let offset = ground.map_or(0.0, |height| position[1] - height);
    out.push(Entity {
        id: EntityId(u32::try_from(out.len()).unwrap_or(u32::MAX)),
        class: placed.class,
        kind: placed.kind,
        position,
        ground,
        offset,
        rotation: placed.positioned.rotation(),
        tag: placed.tag.map(str::to_owned),
        rts: placed.rts,
        alive: true,
        owner: placed
            .team
            .and_then(|team| team_players.get(&team).cloned()),
        team: placed.team,
        unit: placed.unit,
        level: placed.level,
        stats: None,
    });
}

/// Build the stats of every placed figure from its unit record (`SF2-RULES-B-UNITINIT`): the
/// level is the stored one, 0 counting as 1 (`src: 0x008102D0 [decomp]`).
fn attach_unit_stats(entities: &mut [Entity], stack: &LayerStack) {
    for entity in entities.iter_mut() {
        entity.stats = entity
            .unit
            .and_then(|unit| unit_stats(stack, unit, entity.level));
    }
}

/// The stats of one unit at a level, `None` when the stack holds no such record.
pub(crate) fn unit_stats(stack: &LayerStack, unit: UnitRef, level: u16) -> Option<FigureStats> {
    let resolved = stack.get(unit.chunk()?, unit.id)?;
    let base = UnitBase::of(resolved.record)?;
    let mut stats = FigureStats::from_unit(&base, level.max(1))?;
    stats.seed_spells(resolved.record);
    Some(stats)
}

/// FNV-1a over 64 bits: a stable, dependency-free state hash.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn word(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.word(text.len() as u64);
        self.bytes(text.as_bytes());
    }

    fn finish(&self) -> u64 {
        self.0
    }
}
