// SPDX-License-Identifier: GPL-3.0-or-later
//! `sf-walk`: the campaign walker and its non-cheating player (`docs/spec/CAMPAIGN-WALK.md`).
//!
//! The walker builds a campaign map as a new game builds it (the map's placements, the avatar at
//! the campaign start, the battle rules and catalogues, the platform's scripts), runs the sim and
//! the script host tick by tick and plays the player's side with generic actions read from the
//! script state: it talks to the NPCs whose machines wait on a dialog, walks to the places the
//! machines wait for the avatar at, fights the figures a machine waits to see dead, loots the
//! corpses and finally takes a portal of the map to the next platform, carrying the player's
//! figure and script state as a map change does (CAMPAIGN-01-12). It reports per map what the
//! quests did, the portal taken and where it stalled. The run is deterministic: one seeded world,
//! ordered iteration, no clock.
//!
//! [`player::HonestPlayer`] is the same walk with every assist off: the avatar walks, fights with
//! its real stats and spells, retreats and regenerates, and an [`sf_ai`] seat (whose avatar the
//! planner drives, `control_avatar = false`) runs the map's economy, army and rune-hero summons.
//! `sfkit` wraps this crate's commands; the game app drives [`plan`] and [`player`] in its own
//! window with the same rules.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_game::footprint::FootprintCatalog;
use sf_game::{
    AvatarChoice, CampaignTables, Cell, GridPlanner, JobTable, MapGrid, StarterKit, World,
};
use sf_scriptapi::ScriptApi;

fn fail(kind: ErrorKind, message: impl Into<String>) -> Error {
    Error::new(kind).context(message.into())
}

/// The Phoenix Stone, the Phoenix side's quest item (PLAY-01-09).
const PHOENIX_STONE: u16 = 2814;

/// The game data a walk reads once and reuses for every map.
pub struct Catalogs {
    pub install: PathBuf,
    pub corpus: PathBuf,
    pub database: sf_data::Database,
    pub footprints: Arc<FootprintCatalog>,
    pub units: Arc<sf_game::UnitCatalog>,
    pub jobs: JobTable,
    pub campaign: CampaignTables,
    pub kit: StarterKit,
    /// The six-race starter plan board (`starterkit/sk_all`, RTS-01-17): what a campaign player
    /// builds with when the honest player (H15) runs an `sf-ai` seat for its economy.
    pub plan_kit: Option<sf_game::rts::PlanKit>,
    /// The campaign starter kit's rune board (`sk_all`'s `[Runeboard]`, HERO-01-02): the rune
    /// heroes the honest player can summon.
    pub rune_kit: Vec<(sf_game::heroes::BoardSlot, u16)>,
    /// The Shadow of the Phoenix start hero (`figure_template\predefined\pdc3_01p.des`, the
    /// Phoenix side, PLAY-01-09): its sheet and kit.
    pub sotp_hero: Option<(AvatarChoice, StarterKit)>,
    /// Table 2050's group name of each object kind (`ObjectID` -> `Group`), for the reports.
    pub object_names: Arc<BTreeMap<u16, String>>,
    /// A campaign payload folder mounted over the install (MOD-02-20): its `script/` shadows the
    /// paks' and its `map/` is searched first for a platform's map file. `None` is the plain game.
    pub overlay: Option<PathBuf>,
}

impl Catalogs {
    pub fn load(install: &Path, corpus: &Path) -> R<Catalogs> {
        Self::load_with(install, corpus, None, None)
    }

    /// [`Catalogs::load`] over a database the caller merged (the mods' overlays, as the game's
    /// `ModSet::load_database` does) and a campaign payload folder to mount over the install.
    pub fn load_with(
        install: &Path,
        corpus: &Path,
        database: Option<sf_data::Database>,
        overlay: Option<PathBuf>,
    ) -> R<Catalogs> {
        let database = match database {
            Some(database) => database,
            // The install's own `data/`, or the original it records (SETUP-01-1): a walk of a
            // player's install must find the same database the game plays.
            None => sf_data::Database::load(
                &sf_install::game_files(install).data().join("GameData.cff"),
            )?,
        };
        let mut vfs = sf_io::vfs::Vfs::new();
        // The base paks, or a packed install's `base.ofpak`.
        sf_assets::gamedata::mount_install_base(&mut vfs, install, "")
            .map_err(|e| fail(ErrorKind::Io, format!("{}: {e}", install.display())))?;
        let jobs = sf_assets::DesDocument::parse(&vfs.read_virtual("data/jobdata.des")?)
            .map_err(|e| fail(ErrorKind::Parse, format!("JobData.des: {e}")))
            .and_then(|doc| {
                JobTable::from_des(&doc)
                    .map_err(|e| fail(ErrorKind::Parse, format!("JobData.des: {e}")))
            })?;
        let choice = AvatarChoice::default();
        let kit = vfs
            .read_virtual(&choice.archetype.kit_path(choice.spec))
            .ok()
            .and_then(|b| sf_assets::DesDocument::parse(&b).ok())
            .map(|d| StarterKit::from_des(&d))
            .unwrap_or_default();
        let sotp_hero = [
            "figure_template/predefined/pdc3_01p.des",
            "figure_templates/predefined/pdc3_01p.des",
        ]
        .iter()
        .find_map(|p| vfs.read_virtual(p).ok())
        .and_then(|b| sf_assets::DesDocument::parse(&b).ok())
        .and_then(|d| Some((AvatarChoice::from_template(&d)?, StarterKit::from_des(&d))));
        let mut names = BTreeMap::new();
        if let Some(table) = database.table(2050) {
            for r in table.iter() {
                if let (Some(id), Some(name)) = (r.u16("ObjectID"), r.string("Group")) {
                    names.insert(id, name);
                }
            }
        }
        // The six-race starter plan board (the honest player's economy, H15).
        let plan_kit = [
            "figure_template/starterkit/sk_all.des",
            "figure_templates/starterkit/sk_all.des",
        ]
        .iter()
        .find_map(|p| vfs.read_virtual(p).ok())
        .and_then(|b| sf_assets::DesDocument::parse(&b).ok())
        .map(|d| sf_game::rts::PlanKit::from_des(&d))
        .filter(|k| !k.is_empty());
        // The campaign starter kit's rune board (`sk_all`'s `[Runeboard]`, HERO-01-02).
        let rune_kit = [
            "figure_template/starterkit/sk_all.des",
            "figure_templates/starterkit/sk_all.des",
        ]
        .iter()
        .find_map(|p| vfs.read_virtual(p).ok())
        .and_then(|b| sf_assets::DesDocument::parse(&b).ok())
        .map(|d| StarterKit::from_des(&d).runeboard)
        .unwrap_or_default();
        Ok(Catalogs {
            overlay,
            object_names: Arc::new(names),
            sotp_hero,
            install: install.to_path_buf(),
            corpus: corpus.to_path_buf(),
            footprints: Arc::new(FootprintCatalog::from_database(&database)),
            units: Arc::new(sf_game::UnitCatalog::from_database(&database)),
            campaign: CampaignTables::from_database(&database),
            jobs,
            kit,
            plan_kit,
            rune_kit,
            database,
        })
    }

    /// The `.map` file of a platform (table 2052), under the corpus or the install.
    pub fn map_of(&self, platform: u32) -> Option<PathBuf> {
        let file = self.campaign.map_file(platform)?;
        let rel = format!("map/{}.map", file.replace('\\', "/"));
        // The payload (a folder or a campaign pack) first, then the corpus and the install, each
        // loose or in its `map.ofpak` (`sf_mod::MapSources`).
        let roots: Vec<PathBuf> = self
            .overlay
            .iter()
            .cloned()
            .chain([self.corpus.clone(), self.install.clone()])
            .collect();
        sf_mod::MapSources::new(&roots).find(&rel)
    }

    /// The map's world as a new game builds it, without the avatar.
    pub fn build_world(&self, map: &Path) -> R<(World, sf_map::MapDocument)> {
        let doc = sf_map::MapDocument::load(map)?;
        let grid = MapGrid::from_map_with(&doc, Some(&self.footprints))
            .map_err(|e| fail(ErrorKind::Parse, format!("{}: {e}", map.display())))?;
        let mut world = World::new(grid, self.jobs.clone());
        world.platform = self
            .campaign
            .platform_of_map(&map.to_string_lossy())
            .unwrap_or(0);
        world.default_arrival = self.campaign.default_arrival(world.platform);
        world.place_campaign_objects(&doc);
        // The map's first bindstone object, as the app's loader takes it (CAMPAIGN-01-B3); a map
        // without one falls back to its first start point.
        let start = sf_game::campaign_bind_point(&doc).or_else(|| {
            let start = doc.views.start_points.first()?;
            Some(Cell::new(start.w0, start.w1))
        });
        if let Some(cell) = start {
            world.map_start = Some(cell);
            world.add_bind_point(sf_game::BindPoint::at(world.platform, cell));
        }
        let db = &self.database;
        world.loot.catalog = Some(sf_game::LootCatalog::from_database(db));
        world.units = Some(self.units.clone());
        world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(db)));
        world
            .trade
            .install(Arc::new(sf_game::TradeCatalog::from_database(db)));
        world.heroes.catalog = Some(Arc::new(sf_game::heroes::HeroCatalog::from_database(db)));
        world.set_battle_rules(sf_game::BattleRules::from_database(db));
        world.enable_creature_ai();
        // The walker's avatar stands as the original's does (COMBAT-01-33, mode 0): its goals are
        // explicit orders, and the owner's convenience setting that sends an idle avatar after a
        // shooter (the app's default 1) would drag every walk off its route and slow the quest
        // chain by a thousand ticks (main's `walk_greyfell` went red with that setting).
        world.set_auto_attack(0, 2);
        world.handlers.spells = sf_game::spells::SpellCatalog::from_database(db);
        world.footprints = Some(self.footprints.clone());
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.init_rts(
            &doc,
            Some(Arc::new(sf_game::rts::RtsCatalog::from_database(db))),
            Some(self.footprints.clone()),
        );
        world.populate_from_map(&doc, &self.units);
        // The chests hold their contents from the moment the map is built (LOOT-01-9).
        let chests: Vec<(u16, u16)> = plan::chests_of(&doc, world.loot.catalog.as_ref())
            .iter()
            .map(|c| (c.handle, c.object))
            .collect();
        world.loot.roll_chests(&chests, world.rules.max_drop_items);
        world.set_free_game(false);
        Ok((world, doc))
    }

    /// A new campaign's avatar at the map's campaign start (SCRIPT-01-14).
    pub fn place_new_avatar(&self, world: &mut World, doc: &sf_map::MapDocument) -> R<u16> {
        let at = world
            .campaign_start_place(doc)
            .or(world.map_start)
            .ok_or_else(|| fail(ErrorKind::Schema, "the map has no campaign start"))?;
        // The slot's start hero: Shadow of the Phoenix starts on the level-28 predefined
        // template of the Phoenix side (PLAY-01-09) and is granted the Phoenix Stone (2814);
        // the other campaigns start on a new level-1 hero of the default school.
        let sotp = (200..=213).contains(&world.platform);
        let mut hero = match self.sotp_hero.as_ref().filter(|_| sotp) {
            Some((choice, kit)) => self.units.build_avatar(choice, kit, at),
            None => self
                .units
                .build_avatar(&AvatarChoice::default(), &self.kit, at),
        };
        if sotp && !hero.equipment.contains(&PHOENIX_STONE) {
            let mut bag = world
                .loot
                .inventory(hero.owner)
                .cloned()
                .unwrap_or_default();
            bag.add(PHOENIX_STONE, 1, false);
            world.loot.set_inventory(hero.owner, bag);
        }
        hero.cell = at;
        hero.destination = at;
        let slot = world
            .free_slot()
            .ok_or_else(|| fail(ErrorKind::Schema, "no free figure slot"))?;
        world.insert(slot, hero);
        world.start_idle(slot);
        // The first placement binds the player to the map's start (CAMPAIGN-01-13).
        if let Some(start) = world.map_start.filter(|_| world.platform != 0) {
            world.bind_at_start(sf_game::avatar::HERO_OWNER, start);
        }
        Ok(slot)
    }
}

pub mod order;
pub mod plan;
pub mod player;
pub mod talk;

use plan::Goal;

/// The walk's helping hands, each counted in the report: they keep the walk going past what
/// is not under test (balance, a walk the planner cannot finish) and never fire a script
/// condition themselves.
#[derive(Clone, Copy, Debug, Default)]
pub struct Assists {
    /// The avatar's life is topped up every tick (balance is not under test).
    pub heal: bool,
    /// A walk that does not arrive puts the avatar next to its goal once.
    pub teleport: bool,
    /// A fight the avatar has fought for [`SMITE_AFTER`] ticks next to its target ends with the
    /// target's remaining life dealt as one blow through the world's damage path (the death,
    /// kill credit, loot and the scripts' death conditions run as usual; the fight's length is
    /// balance, which is not under test).
    pub smite: bool,
    /// Retired: the walker talks to a scripted map object with the real order
    /// (`World::order_talk_object`, CAMPAIGN-WALK-05 3); the flag is read and unused.
    pub object_talk: bool,
}

impl Assists {
    /// The assists that are on, by name, for the report (`[]` is the honest walk).
    pub fn enabled(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.heal {
            out.push("heal");
        }
        if self.teleport {
            out.push("teleport");
        }
        if self.smite {
            out.push("smite");
        }
        if self.object_talk {
            out.push("object_talk");
        }
        out
    }
}

/// What a map run starts with: the assists (all off in the honest mode), the map's chests and
/// whether the run is the honest player (H15).
pub struct StartConfig {
    pub assists: Assists,
    pub chests: Vec<plan::Chest>,
    pub honest: bool,
}

/// The goal the walker is working on.
struct Active {
    goal: Goal,
    machine: String,
    transition: String,
    since: u64,
    deadline: u64,
    last_order: u64,
    dialogs_before: usize,
    teleported: bool,
    /// The honest player walked up to the closed gate that cut this goal (H15).
    approached: bool,
    /// The closest the avatar has come to the goal's cell (CAMPAIGN-WALK stall 3/4, round 51):
    /// every new minimum pushes the deadline out, so a long walk is not cut off by `GOAL_LIMIT`.
    best_distance: Option<u32>,
    /// The lowest life a demolish goal's building has shown: every new minimum pushes the
    /// deadline out like a walk's distance does. A building under the avatar's blows is making
    /// progress even while the camp's guards keep the blows from landing (WALK-GREYFELL).
    best_health: Option<u16>,
    /// The last tick the smite assist ended a fight that held this goal (a demolish goal's
    /// guards stun-lock a low-level avatar; see [`MapRun::decide`]).
    last_smite: u64,
    /// The candidate's weight (a finale's goals weigh more than [`plan::FINALE_WORK`]).
    weight: u32,
    /// The tick the avatar came into a reach goal's circle and has stayed since. A machine's
    /// `FigureInRange` condition is a poller that looks again only every `UpdateInterval + 1`
    /// ticks (0x008E1110), so an avatar that leaves the circle at once can pass between two polls
    /// and never be seen (the Sartarius cutscene of Greyfell, SCRIPT-01-65).
    in_range_since: Option<u64>,
}

/// How a map ended.
#[derive(Clone, Debug)]
pub enum MapEnd {
    /// The avatar used a portal.
    Portal(sf_game::MapChange),
    /// The scripts ran `EndGame` (the campaign's end).
    EndGame,
    /// Nothing more to do: the planner had no goal left for `idle` ticks.
    Exhausted,
    /// The map's tick budget ran out.
    Budget,
}

/// One map of the walk: the world, its script host and what the walk saw there.
pub struct MapRun {
    pub platform: u32,
    pub map: PathBuf,
    pub world: World,
    pub api: ScriptApi,
    pub avatar: u16,
    pub log: Vec<String>,
    pub stalls: Vec<String>,
    /// The stalls as data: tick, goal, machine, Lua transition, why, the avatar's cell, the Lua
    /// file and the conditions the transition waits for.
    pub stall_rows: Vec<Value>,
    pub quests_total: usize,
    /// The entry-state assist's cause, when this platform did not start from a new game.
    pub entry_state: Option<String>,
    /// The `expected level` assist's level and the data it came from (sweep only).
    expected_level: Option<u8>,
    expected_level_note: Option<String>,
    pub talker: talk::Talker,
    pub assists: Assists,
    pub assist_count: BTreeMap<&'static str, u32>,
    assist_uses: Vec<String>,
    first_assist: Option<(u64, Vec<u32>)>,
    heal_ticks: u64,
    deaths: u32,
    dead: bool,
    /// The map's grid from the terrain alone (no object or building footprints): tells an island
    /// the objects cut off from one the terrain does.
    bare: Option<MapGrid>,
    object_names: Arc<BTreeMap<u16, String>>,
    start_tick: u64,
    quests_at_start: BTreeMap<u32, u32>,
    last_quests: BTreeMap<u32, u32>,
    last_progress: u64,
    /// The planner's goal choice and attempt book (CAMPAIGN-WALK-01), shared with the app's
    /// player (`plan::Chooser`).
    chooser: plan::Chooser,
    active: Option<Active>,
    idle: u64,
    hero_cell: Option<Cell>,
    teleporting: bool,
    end_game: bool,
    outputs: BTreeMap<&'static str, u32>,
    pub goals_done: u32,
    chests: Vec<plan::Chest>,
    /// The honest player (H15): `None` in the assisted walk, `Some` when every assist is off
    /// and the avatar is played through the player's real commands plus an `sf-ai` seat.
    player: Option<player::HonestPlayer>,
    /// The cutscenes the scripts began and ended, in order (`{"event", "tick", "platform"}`):
    /// the walker used to drop them, so its report could not say whether a finale's scene ran.
    pub cutscenes: Vec<Value>,
}

/// Ticks between two planner decisions.
const DECIDE_EVERY: u64 = 10;
/// Ticks without any goal after which the map is done.
const IDLE_LIMIT: u64 = 900;
/// Ticks without a quest change after which the map is done.
const STALE_LIMIT: u64 = 12_000;
/// Ticks of fighting next to the target after which the smite assist ends the fight.
const SMITE_AFTER: u64 = 400;
/// Ticks a goal may take.
const GOAL_LIMIT: u64 = 2400;

/// Ticks a reach goal's avatar stays in the circle before the goal counts as done: one poll
/// period of a condition with the default `UpdateInterval` (60) plus the tick it asks on.
const REACH_DWELL: u64 = 62;

/// How close (cells) to the NPC a talk goal is kept when a quest goal appears.
const TALK_COMMIT: u32 = 12;
/// Ticks a goal whose cell lies in another walk sector gets before it is reported (the gate
/// approach runs at that deadline).
const SHORT_LIMIT: u64 = 400;
/// Ticks without any machine goal after which the nearest portal becomes the goal.
const PORTAL_IDLE: u64 = 300;
/// How close to the stale limit (no quest change) a map starts looking for a portal to leave by.
const PORTAL_STALE_MARGIN: u64 = 2_000;
/// Ticks the honest player's RTS fallback (an economy claim) may take.
const ECONOMY_LIMIT: u64 = 600;
/// How far above the hero's own level a target may stand and still be left to the hero alone
/// (only the avatar's own kills pay experience, FIG-STAT-T6; the warband holds back below this).
const HERO_SOLO_MARGIN: u8 = 3;

impl MapRun {
    /// Load the platform's scripts over the world (after the carried player state).
    pub fn start(
        cat: &Catalogs,
        map: PathBuf,
        mut world: World,
        avatar: u16,
        carried: Option<&sf_gamesave::scripts::ScriptChunks>,
        config: StartConfig,
    ) -> R<MapRun> {
        let platform = world.platform;
        let StartConfig {
            assists,
            chests,
            honest,
        } = config;
        // The payload is a folder (the overlay) or one `.ofpak` (mounted through the hook).
        let pack = cat.overlay.as_deref().filter(|p| sf_mod::is_pack_path(p));
        let folder = cat.overlay.as_deref().filter(|p| !sf_mod::is_pack_path(p));
        let mount_pack = |vfs: &mut sf_io::vfs::Vfs| {
            if let Some(pack) = pack {
                if let Err(e) = sf_mod::mount_payload(vfs, pack) {
                    eprintln!(
                        "sf-walk: the campaign pack {} is not mounted: {e}",
                        pack.display()
                    );
                }
            }
        };
        let mut api = ScriptApi::new_mounted(&cat.install, &mount_pack, folder, platform)
            .map_err(|e| fail(ErrorKind::Schema, format!("platform {platform}: {e}")))?;
        if cat.overlay.is_some() {
            // A campaign's own quests are rows of the merged database, not of the install's.
            api.set_quest_tree(sf_scriptapi::quests::QuestTree::from_database(
                &cat.database,
            ));
        }
        if let Some(state) = carried {
            api.import_player_state(state);
        }
        api.load_with(
            &sf_scriptapi::loader::figures_of(&world),
            &sf_scriptapi::loader::object_scripts_of(&world),
        );
        // A scripted object whose machine waits on a dialog begin is one the player can talk to
        // (the record's flag byte 8, INPUT-01-07).
        let dialogs = order::dialog_objects(&api.model());
        world.map_objects.mark_dialogs(&dialogs);
        let mut log = Vec::new();
        for w in api.warnings() {
            log.push(format!("script warning {}: {}", w.file, w.message));
        }
        for (file, e) in api.errors() {
            log.push(format!("script error {file}: {e}"));
        }
        let quests: BTreeMap<u32, u32> = api
            .quest_rows()
            .iter()
            .map(|r| (r.quest, r.state))
            .collect();
        let quests_total = plan::quests_of(&api.model()).len();
        let start_tick = world.tick;
        let bare = sf_map::MapDocument::load(&map)
            .ok()
            .and_then(|doc| MapGrid::from_map_with(&doc, None).ok());
        // The honest player (H15): an `sf-ai` seat for the avatar's owner whose avatar the
        // planner drives. Built here, after the map's scripts and the carried state are in, so
        // the seat sees the same world the game would.
        let player = honest.then(|| {
            let owner = world
                .figure(avatar)
                .map_or(sf_game::avatar::HERO_OWNER, |f| f.owner);
            let home = world.figure(avatar).map_or(Cell::new(0, 0), |f| f.cell);
            player::HonestPlayer::new(
                &mut world,
                owner,
                home,
                cat.plan_kit.as_ref(),
                &cat.rune_kit,
            )
        });
        let mut run = MapRun {
            platform,
            map,
            world,
            api,
            avatar,
            log,
            stalls: Vec::new(),
            stall_rows: Vec::new(),
            quests_total,
            entry_state: None,
            expected_level: None,
            expected_level_note: None,
            talker: talk::Talker::default(),
            assists,
            assist_count: BTreeMap::new(),
            assist_uses: Vec::new(),
            first_assist: None,
            heal_ticks: 0,
            deaths: 0,
            dead: false,
            bare,
            object_names: cat.object_names.clone(),
            start_tick,
            quests_at_start: quests.clone(),
            last_quests: quests,
            last_progress: start_tick,
            chooser: plan::Chooser::new(),
            active: None,
            idle: 0,
            hero_cell: None,
            teleporting: false,
            end_game: false,
            outputs: BTreeMap::new(),
            goals_done: 0,
            chests,
            player,
            cutscenes: Vec::new(),
        };
        run.chooser.set_quests(run.last_quests.clone());
        Ok(run)
    }

    /// [`MapRun::start`] plus the entry-state assist's record: the platform's scripts started on
    /// another platform's carried state (its global flags and quest book) because the chain
    /// before it did not reach a portal honestly. The use is counted like every other assist.
    pub fn start_with_entry(
        cat: &Catalogs,
        map: PathBuf,
        world: World,
        avatar: u16,
        carried: Option<&sf_gamesave::scripts::ScriptChunks>,
        config: StartConfig,
        entry: Option<String>,
    ) -> R<MapRun> {
        let mut run = Self::start(cat, map, world, avatar, carried, config)?;
        if let Some(cause) = entry {
            run.assist("entry state", cause.clone());
            run.entry_state = Some(cause);
        }
        Ok(run)
    }

    fn note(&mut self, text: String) {
        if self.log.len() < 4000 {
            self.log.push(format!("t{} {text}", self.world.tick));
        }
    }

    /// One assist use, with its cause (each one is a finding: CAMPAIGN-WALK §2).
    fn assist(&mut self, what: &'static str, cause: String) {
        *self.assist_count.entry(what).or_default() += 1;
        if self.first_assist.is_none() {
            self.first_assist = Some((self.world.tick, self.solved_now()));
        }
        if self.assist_uses.len() < 400 {
            self.assist_uses
                .push(format!("t{} {what}: {cause}", self.world.tick));
        }
    }

    fn solved_now(&self) -> Vec<u32> {
        self.last_quests
            .iter()
            .filter(|(q, s)| **s == 4 && self.quests_at_start.get(q) != Some(&4))
            .map(|(q, _)| *q)
            .collect()
    }

    /// One tick: the sim, then the scripts (SCRIPT-01-08), then the player's client: dialogs,
    /// the avatar's teleport event, the script's outputs.
    pub fn tick(&mut self) {
        if self.assists.heal {
            let hurt = self.world.figure(self.avatar).is_some_and(|f| {
                !f.has_flag(sf_game::figure::figure_flags::DEAD) && f.stats.life.used > 0
            });
            if hurt {
                if self.heal_ticks == 0 {
                    let cause = format!(
                        "the avatar (level {}) took damage; first top-up",
                        self.world.figure(self.avatar).map_or(0, |f| f.level)
                    );
                    self.assist("heal", cause);
                }
                self.heal_ticks += 1;
                if let Some(f) = self.world.figure_mut(self.avatar) {
                    f.stats.life.used = 0;
                }
            }
        }
        if let Some(player) = self.player.as_mut() {
            player.before_tick(&mut self.world);
        }
        self.world.step(&mut GridPlanner);
        self.world.take_respawn_notices();
        self.world.take_respawned();
        // The avatar's own figure slot can change (a respawn, a carry).
        if self.world.figure(self.avatar).is_none_or(|f| f.is_free()) {
            if let Some(a) = self.world.avatar() {
                self.avatar = a;
            }
        }
        let dead = self.world.figure(self.avatar).is_some_and(|f| {
            // An avatar inside its bindstone (CAMPAIGN-01-16c) is down like a dead one.
            use sf_game::figure::figure_flags::{DEAD, RESERVED_ONLY};
            f.has_flag(DEAD | RESERVED_ONLY)
        });
        if dead {
            if !self.dead {
                self.deaths += 1;
                // A goal the avatar died serving is retired: a real player does not walk into
                // the same killer six times (the round-1 sweep died 231 times on P25 and never
                // reached another goal).
                if let Some(active) = self.active.take() {
                    let goal = active.goal.clone();
                    self.chooser.ban(&goal);
                    self.note(format!(
                        "goal retired after the death: {} (for {} / {})",
                        goal.describe(),
                        active.machine,
                        active.transition
                    ));
                }
                let at = self.avatar_cell().map(|c| (c.x, c.y));
                let goal = self.active.as_ref().map(|a| a.goal.describe());
                // Who was fighting it: the figures whose job targets the avatar.
                let avatar = self.avatar;
                let killers: Vec<String> = self
                    .world
                    .figures()
                    .filter(|(_, f)| {
                        !f.is_free() && f.job.target.kind == 1 && f.job.target.index == avatar
                    })
                    .take(4)
                    .map(|(_, f)| format!("npc {} unit {} level {}", f.npc_id, f.unit_id, f.level))
                    .collect();
                self.note(format!(
                    "the avatar died at {at:?} (goal {goal:?}, attackers {killers:?}); respawn asked"
                ));
            }
            self.world.request_respawn(sf_game::avatar::HERO_OWNER);
        }
        self.dead = dead;
        self.api.pump(&mut self.world);
        // The dialog system registers an object's `DialogBegin` transitions when its machine
        // first reaches `_IDLE` (after the one-time events), not at load: re-read the machines
        // so a scripted object's dialog marker appears once the script has run (P109's sand
        // clock n7236, whose only trace on the map is an object).
        if self.world.tick.is_multiple_of(100) {
            let dialogs = order::dialog_objects(&self.api.model());
            self.world.map_objects.mark_dialogs(&dialogs);
        }
        for event in self.api.take_cutscene_events() {
            use sf_scriptapi::cutscene::CutsceneEvent;
            // The report keeps the scene's two boundaries; a camera cue and a line are its
            // presentation, read by the game window, not by a walk (CUTSCENE-01).
            match event {
                CutsceneEvent::Begin { tick } => self.cutscenes.push(json!({
                    "event": "begin", "tick": tick, "platform": self.platform,
                })),
                CutsceneEvent::End { tick } => self.cutscenes.push(json!({
                    "event": "end", "tick": tick, "platform": self.platform,
                })),
                CutsceneEvent::Camera(_) | CutsceneEvent::Line(_) => {}
            }
        }
        // The avatar's teleport (Gd event 0x33): a jump of more than two cells in one tick that
        // the walker did not make (play/sync.rs's rule).
        let now = self.world.figure(self.avatar).map(|f| f.cell);
        if let (Some(was), Some(now)) = (self.hero_cell, now) {
            if !self.teleporting && was.x.abs_diff(now.x).max(was.y.abs_diff(now.y)) > 2 {
                self.api.avatar_teleported();
            }
        }
        self.hero_cell = now;
        self.teleporting = false;
        for event in self.world.take_events() {
            use sf_game::handlers::GameEvent;
            match event {
                GameEvent::DialogStarted { npc, .. } => {
                    self.talker.begin(&self.world, &mut self.api, npc);
                }
                // The avatar reached a scripted object it was sent to (INPUT-01-07).
                GameEvent::ObjectDialogStarted { script_id, .. } => {
                    self.talker
                        .begin_npc(&self.world, &mut self.api, script_id, u16::MAX);
                }
                // The avatar's killer, for the death's cause (CAMPAIGN-WALK-02).
                GameEvent::Died { figure, killer } if figure == self.avatar => {
                    let who = self.world.figure(killer).map(|k| {
                        format!(
                            "figure {killer} npc {} unit {} level {} at ({},{})",
                            k.npc_id, k.unit_id, k.level, k.cell.x, k.cell.y
                        )
                    });
                    if self.deaths < 3 {
                        self.note(format!("the avatar was killed by {who:?}"));
                    }
                }
                _ => {}
            }
        }
        self.talker
            .tick(&mut self.world, &mut self.api, self.avatar);
        for line in std::mem::take(&mut self.talker.trace) {
            self.note(line);
        }
        // A dialog that closed leaves what it offered to the planner: one that offered no answer
        // is not a goal again (WALK-GREYFELL's cave n4879).
        for (npc, offered) in std::mem::take(&mut self.talker.outcomes) {
            self.chooser.note_dialog(npc, offered);
        }
        for out in self.api.take_outputs() {
            use sf_scriptapi::outputs::ScriptOut;
            let name = match out {
                ScriptOut::EndGame => {
                    self.end_game = true;
                    "EndGame"
                }
                ScriptOut::BindPoint { x, y } => {
                    if self.world.spawn_bindstone(Cell::new(x, y)).is_none() {
                        self.note(format!("AddBindPoint({x},{y}) found no standing place"));
                    }
                    "BindPoint"
                }
                ScriptOut::InfoText { .. } => "InfoText",
                ScriptOut::Log { .. } => "Log",
                _ => "other",
            };
            *self.outputs.entry(name).or_default() += 1;
        }
        let quests: BTreeMap<u32, u32> = self
            .api
            .quest_rows()
            .iter()
            .map(|r| (r.quest, r.state))
            .collect();
        if quests != self.last_quests {
            for (q, s) in &quests {
                let was = self.last_quests.get(q).copied().unwrap_or(0);
                if was != *s {
                    self.note(format!("quest {q}: {was} -> {s}"));
                }
            }
            self.last_quests = quests;
            self.chooser.note_epoch();
            self.chooser.set_quests(self.last_quests.clone());
            self.last_progress = self.world.tick;
        }
    }

    fn avatar_cell(&self) -> Option<Cell> {
        self.world.figure(self.avatar).map(|f| f.cell)
    }

    /// Put the avatar on a standing cell next to `cell` (the teleport assist).
    fn put_avatar_near(&mut self, cell: Cell) -> bool {
        // Any free standing cell: the goal may lie in another sector, which is the point.
        let Some(to) = self.world.free_standing_near(cell, 1, 8) else {
            return false;
        };
        if let Some(f) = self.world.figure_mut(self.avatar) {
            f.cell = to;
            f.destination = to;
        }
        self.world.start_idle(self.avatar);
        self.teleporting = true;
        true
    }

    fn goal_cell(&self, goal: &Goal) -> Option<Cell> {
        order::goal_cell(&self.world, goal)
    }

    /// Whether the goal's cell is in the avatar's walk sector (PATH-01: no walk crosses
    /// sectors), as text for a stall.
    fn reach_note(&self, goal: &Goal) -> String {
        if let Goal::Talk(npc) = goal {
            let target = self.world.find_npc(*npc).and_then(|s| self.world.figure(s));
            if let (Some(t), Some(a)) = (target, self.world.figure(self.avatar)) {
                return format!(
                    "; npc at ({},{}) job {} flags {:#x}, distance {}, avatar job {} next {}{}",
                    t.cell.x,
                    t.cell.y,
                    t.job.id.0,
                    t.flags,
                    sf_game::path::heuristic(a.cell, t.cell),
                    a.job.id.0,
                    a.next_job.id.0,
                    self.sector_note(a.cell, t.cell)
                );
            }
            if let (Some(cell), Some(a)) = (self.object_of(*npc), self.avatar_cell()) {
                return format!(
                    "; scripted object at ({},{}), distance {}{}",
                    cell.x,
                    cell.y,
                    sf_game::path::heuristic(a, cell),
                    self.sector_note(a, cell)
                );
            }
        }
        if let Goal::Kill(slot) = goal {
            if let (Some(t), Some(a)) = (self.world.figure(*slot), self.world.figure(self.avatar)) {
                let life = t.stats.life;
                return format!(
                    "; target npc {} unit {} level {} life {}/{} at ({},{}), avatar level {} job {}{}",
                    t.npc_id,
                    t.unit_id,
                    t.level,
                    life.current(),
                    life.max(),
                    t.cell.x,
                    t.cell.y,
                    a.level,
                    a.job.id.0,
                    self.sector_note(a.cell, t.cell)
                );
            }
        }
        let (Some(here), Some(there)) = (self.avatar_cell(), self.goal_cell(goal)) else {
            return String::new();
        };
        self.sector_note(here, there)
    }

    fn sector_note(&self, here: Cell, there: Cell) -> String {
        let near = self.world.free_standing_near(there, 0, 4).unwrap_or(there);
        let (a, b) = (self.world.grid.sector(here), self.world.grid.sector(near));
        if a == b {
            String::new()
        } else {
            // The terrain-only grid says what cuts the two apart: an object or building
            // footprint (a gate, a fence, a palisade - scripted or a footprint error) when the
            // bare terrain joins them, else the terrain itself (a cliff, water, a one-way).
            let cause = match self.bare.as_ref() {
                Some(g) if g.sector(here) != 0 && g.sector(here) == g.sector(near) => {
                    "objects (terrain joins them)"
                }
                Some(_) => "terrain",
                None => "?",
            };
            format!(
                "; unreachable: avatar sector {a}, goal sector {b}, cut by {cause}{}",
                self.cut_note(here, near)
            )
        }
    }

    /// The blocked cells of the shortest terrain walk from `from` to `to` that crosses the
    /// fewest cells the full grid blocks (a 0-1 breadth-first search over the bare-terrain grid,
    /// deterministic neighbour order), or `None` when the terrain does not join them at all.
    fn barrier_cells(&self, from: Cell, to: Cell) -> Option<Vec<Cell>> {
        let bare = self.bare.as_ref()?;
        let size = usize::from(bare.size());
        let index = |c: Cell| usize::from(c.y) * size + usize::from(c.x);
        let mut cost: Vec<u32> = vec![u32::MAX; size * size];
        let mut parent: Vec<u32> = vec![u32::MAX; size * size];
        let mut queue = std::collections::VecDeque::new();
        let slot = cost.get_mut(index(from))?;
        *slot = 0;
        queue.push_back(from);
        while let Some(c) = queue.pop_front() {
            let here = cost.get(index(c)).copied().unwrap_or(u32::MAX);
            if c == to {
                break;
            }
            for (dx, dy) in [
                (1i32, 0i32),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (1, -1),
                (-1, 1),
                (-1, -1),
            ] {
                let (x, y) = (i32::from(c.x) + dx, i32::from(c.y) + dy);
                if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
                    continue;
                }
                let n = Cell::new(x as u16, y as u16);
                if !bare.passable(n) {
                    continue;
                }
                let step = u32::from(!self.world.grid.passable(n));
                let next = here.saturating_add(step);
                if cost.get(index(n)).is_some_and(|k| next < *k) {
                    if let Some(k) = cost.get_mut(index(n)) {
                        *k = next;
                    }
                    if let Some(p) = parent.get_mut(index(n)) {
                        *p = u32::try_from(index(c)).unwrap_or(0);
                    }
                    if step == 0 {
                        queue.push_front(n);
                    } else {
                        queue.push_back(n);
                    }
                }
            }
        }
        if cost.get(index(to)).is_none_or(|k| *k == u32::MAX) {
            return None;
        }
        let mut blocked = Vec::new();
        let mut at = index(to);
        let mut guard = 0;
        while at != index(from) && guard < size * size {
            guard += 1;
            let cell = Cell::new((at % size) as u16, (at / size) as u16);
            if !self.world.grid.passable(cell) {
                blocked.push(cell);
            }
            let p = parent.get(at).copied().filter(|p| *p != u32::MAX)?;
            at = p as usize;
        }
        blocked.reverse();
        Some(blocked)
    }

    /// What cuts a terrain walk: the barrier cells and the map objects anchored within 3 cells
    /// of them (kind, table-2050 group, cell).
    fn cut_note(&self, from: Cell, to: Cell) -> String {
        let Some(blocked) = self.barrier_cells(from, to) else {
            return String::new();
        };
        let mut kinds: Vec<String> = Vec::new();
        for o in self.world.map_objects.iter() {
            if blocked
                .iter()
                .any(|b| sf_game::path::heuristic(o.cell, *b) <= 3)
            {
                let name = self.object_names.get(&o.kind).map_or("", |s| s.trim());
                let text = format!("{} {name}@({},{})", o.kind, o.cell.x, o.cell.y);
                if !kinds.contains(&text) && kinds.len() < 6 {
                    kinds.push(text);
                }
            }
        }
        let first = blocked.first().map(|c| (c.x, c.y));
        // A closed gate (table 2050 group `Scriptbare Objekte/Tore`, the `OnPortalEvent` gates of
        // GdsGlobalEventSystem.lua) is a script's barrier: it opens when its OpenConditions hold.
        let what = if kinds.iter().any(|k| k.contains("/Tore")) {
            "closed scripted gate"
        } else {
            "footprints"
        };
        format!(
            "; barrier ({what}) {} blocked cells from {first:?}, objects: [{}]",
            blocked.len(),
            kinds.join(", ")
        )
    }

    /// The cell of a closed scripted gate (a `Scriptbare Objekte/Tore` object) that cuts the walk
    /// to `goal`, for the honest player to walk up to (H15): a gate with no `OpenConditions`
    /// opens for an approaching player unit (stall 4), so the next decision finds the goal
    /// reachable. `None` when no gate cuts it.
    fn gate_approach(&self, goal: &Goal) -> Option<Cell> {
        let here = self.avatar_cell()?;
        let there = self.goal_cell(goal)?;
        let near = self.world.free_standing_near(there, 0, 4).unwrap_or(there);
        if self.world.grid.sector(here) == self.world.grid.sector(near) {
            return None;
        }
        let blocked = self.barrier_cells(here, near)?;
        self.world
            .map_objects
            .iter()
            .filter(|o| {
                blocked
                    .iter()
                    .any(|b| sf_game::path::heuristic(o.cell, *b) <= 3)
            })
            .filter(|o| {
                self.object_names
                    .get(&o.kind)
                    .is_some_and(|n| n.contains("/Tore"))
            })
            .map(|o| o.cell)
            .next()
    }

    /// The nearest standing cell to `gate` that lies in the avatar's own walk sector, so the
    /// approach walk is reachable (the gate cell itself is blocked). `None` when none is near.
    fn approach_cell(&self, gate: Cell) -> Option<Cell> {
        let here = self.avatar_cell()?;
        let sector = self.world.grid.sector(here);
        sf_game::spells::spiral()
            .iter()
            .take(289)
            .filter_map(|(dx, dy)| {
                let x = u16::try_from(i32::from(gate.x) + i32::from(*dx)).ok()?;
                let y = u16::try_from(i32::from(gate.y) + i32::from(*dy)).ok()?;
                let c = Cell::new(x, y);
                (self.world.grid.passable(c) && self.world.grid.sector(c) == sector).then_some(c)
            })
            .min_by_key(|c| (sf_game::path::heuristic(gate, *c), c.x, c.y))
    }

    /// The cell of the scripted map object whose script id is `npc` (SCRIPT-01-04), when no
    /// figure carries it.
    fn object_of(&self, npc: u32) -> Option<Cell> {
        if self.world.find_npc(npc).is_some() {
            return None;
        }
        self.world
            .map_objects
            .iter()
            .find(|o| o.script_id == npc)
            .map(|o| o.cell)
    }

    /// The Lua file a machine's transitions were declared in, when its name says it: an NPC
    /// machine (`_NPC_<npc>`) is `script/p<platform>/n<npc>.lua`, the file the loader ran for it
    /// (`loader.rs` `load_script`). The model carries no line numbers, so a stall names the file
    /// and the machine/transition rather than a line.
    fn lua_of(&self, machine: &str) -> Option<String> {
        let npc = machine.strip_prefix("_NPC_")?;
        let id: u32 = npc.parse().ok()?;
        Some(format!("script/p{}/n{id}.lua", self.platform))
    }

    /// Give the order a goal needs (the shared [`order::order_goal`], CAMPAIGN-WALK-01).
    fn order(&mut self, goal: &Goal) {
        order::order_goal(&mut self.world, self.avatar, goal);
    }

    /// Whether the goal is reached.
    fn done(&self, active: &Active) -> bool {
        match &active.goal {
            Goal::Talk(_) => self.talker.dialogs > active.dialogs_before,
            // In the circle for a whole poll period: the machine's condition looks again only
            // every `UpdateInterval + 1` ticks (the default 60), and a walker that has left by
            // then is never seen (`Active::in_range_since`).
            Goal::Reach { .. } => active
                .in_range_since
                .is_some_and(|since| self.world.tick >= since + REACH_DWELL),
            Goal::Kill(slot) => self
                .world
                .figure(*slot)
                .is_none_or(|f| f.is_free() || f.has_flag(sf_game::figure::figure_flags::DEAD)),
            Goal::Loot(corpse) => self.world.loot.corpse_items(*corpse).is_empty(),
            Goal::Claim { object, .. } => {
                let owner = self.world.figure(self.avatar).map_or(0, |f| f.owner);
                self.world
                    .rts
                    .monuments
                    .get(object)
                    .is_some_and(|m| m.owner == owner)
            }
            Goal::Chest { handle, .. } => self
                .world
                .loot
                .chest_items(*handle)
                .is_none_or(<[u16]>::is_empty),
            Goal::Demolish { building, .. } => self
                .world
                .buildings
                .iter()
                .all(|(index, _)| index != *building),
            // The map change ends the play loop; the goal itself is never "done".
            Goal::Portal { .. } => false,
        }
    }

    /// The next goal: the heaviest the machines offer, then the nearest, then the first (the
    /// shared [`plan::Chooser`], with the honest player's RTS fallback, H15). With no goal left
    /// for [`PORTAL_IDLE`] ticks, the nearest portal in the avatar's walk sector becomes the goal
    /// (the map change ends the map).
    fn choose(&mut self) -> Option<Active> {
        // A map whose quest book has not moved for most of the stale limit leaves by a portal
        // rather than ending at the limit with a reachable portal standing open: the player
        // walks into it, and the sweep can chain honestly instead of using `entry state`.
        let stale =
            self.world.tick.saturating_sub(self.last_progress) + PORTAL_STALE_MARGIN >= STALE_LIMIT;
        if stale {
            if let Some(active) = self.nearest_portal_goal() {
                return Some(active);
            }
        }
        let Some(c) = self.chooser.choose(
            &self.world,
            self.avatar,
            &self.api.model(),
            &self.chests,
            self.player.is_some(),
        ) else {
            return self.portal_goal();
        };
        let tick = self.world.tick;
        let mut active = Active {
            goal: c.goal,
            machine: c.machine,
            transition: c.transition,
            since: tick,
            deadline: tick + GOAL_LIMIT,
            last_order: 0,
            dialogs_before: self.talker.dialogs,
            teleported: false,
            approached: false,
            best_distance: None,
            best_health: None,
            last_smite: 0,
            weight: c.weight,
            in_range_since: None,
        };
        // The RTS fallback is a small step: a guarded or unreachable monument must not hold a
        // whole goal budget (the round-1 sweep lost 2400 ticks twice to it on P104/P113).
        if active.machine == "_RTS" {
            active.deadline = tick + ECONOMY_LIMIT;
        }
        // A goal whose cell is in another walk sector cannot be walked to (a sector is a
        // connected component): fail fast so the budget goes to a goal that can complete. The
        // deadline is still long enough for the closed-gate approach to run (it fires at the
        // deadline and turns the goal into a walk up to the gate).
        if let Some(cell) = self.goal_cell(&active.goal) {
            if let Some(here) = self.avatar_cell() {
                let (a, b) = (self.world.grid.sector(here), self.world.grid.sector(cell));
                if b != 0 && a != b {
                    active.deadline = tick + SHORT_LIMIT;
                }
            }
        }
        Some(active)
    }

    /// Take a portal once no machine has offered a goal for [`PORTAL_IDLE`] ticks: the nearest
    /// portal whose standing place shares the avatar's walk sector, as a walk into it.
    fn portal_goal(&mut self) -> Option<Active> {
        if self.idle < PORTAL_IDLE {
            return None;
        }
        self.nearest_portal_goal()
    }

    /// The nearest portal in the avatar's walk sector as a goal (a walk into it; the map change
    /// ends the play loop), whatever the idle counter says.
    fn nearest_portal_goal(&mut self) -> Option<Active> {
        let here = self.avatar_cell()?;
        let sector = self.world.grid.sector(here);
        if sector == 0 {
            return None;
        }
        let (index, cell) = self
            .world
            .portals
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                let near = self
                    .world
                    .free_standing_near(p.cell, 0, 4)
                    .unwrap_or(p.cell);
                self.world.grid.sector(near) == sector
            })
            .map(|(i, p)| (i, p.cell))
            .min_by_key(|(i, c)| (sf_game::path::heuristic(here, *c), *i))?;
        let tick = self.world.tick;
        self.note(format!(
            "no quest progress for a while; taking portal {index} at ({},{})",
            cell.x, cell.y
        ));
        Some(Active {
            goal: Goal::Portal {
                index: u16::try_from(index).ok()?,
                x: cell.x,
                y: cell.y,
            },
            machine: "_PORTAL".into(),
            transition: "map change".into(),
            since: tick,
            deadline: tick + GOAL_LIMIT,
            last_order: 0,
            dialogs_before: self.talker.dialogs,
            teleported: false,
            approached: false,
            best_distance: None,
            best_health: None,
            last_smite: 0,
            weight: 0,
            in_range_since: None,
        })
    }

    /// The avatar's distance to the goal's cell (the larger axis step, as the walker measures
    /// it), `None` when the goal's subject is gone.
    fn goal_distance(&self, goal: &Goal) -> Option<u32> {
        let here = self.avatar_cell()?;
        let at = self.goal_cell(goal)?;
        Some(u32::from(here.x.abs_diff(at.x).max(here.y.abs_diff(at.y))))
    }

    /// Whether a demolish goal's order must not be repeated while the avatar fights: a re-issue
    /// of a building attack resets job 141 -> 40 and the battle check picks the cheapest guard
    /// afresh, so a camp of guards is hit blow by blow and none of them dies (WALK-GREYFELL:
    /// the 11 guards of Greyfell's goblin camp at 15 life each). A walk or a talk is re-issued
    /// as before - it is no fight - and an attack order carries its `Figure::manual` target, so
    /// it is resumed by the battle check anyway.
    fn avatar_fights_another(&self, goal: &Goal) -> bool {
        matches!(goal, Goal::Demolish { .. }) && self.fight_target().is_some()
    }

    /// The live figure the avatar's job targets, when it targets one.
    fn fight_target(&self) -> Option<u16> {
        let me = self.world.figure(self.avatar)?;
        if me.job.target.kind != 1 {
            return None;
        }
        let t = self.world.figure(me.job.target.index)?;
        (!t.is_free() && !t.has_flag(sf_game::figure::figure_flags::DEAD))
            .then_some(me.job.target.index)
    }

    /// The figure the avatar is fighting within three cells (the smite assist's reach).
    fn blocking_fight(&self) -> Option<u16> {
        let me = self.world.figure(self.avatar)?;
        let t = self.world.figure(self.fight_target()?)?;
        let near = me
            .cell
            .x
            .abs_diff(t.cell.x)
            .max(me.cell.y.abs_diff(t.cell.y))
            <= 3;
        near.then_some(me.job.target.index)
    }

    /// One planner decision.
    fn decide(&mut self) {
        if self.talker.open.is_some() {
            return;
        }
        // A look - a goal that cannot move the quest book itself - is dropped as soon as a quest
        // goal appears: the player follows the quest, not the marker. Greyfell: the walk was
        // 100 ticks into a walk to a gravestone's dialog marker when the goblin camp's quest
        // appeared, and it spent 2 000 ticks on the marker first (WALK-GREYFELL). Checked a few
        // times a second of walk time, not every decision (the scan is the expensive part).
        let light = if let Some(active) = &self.active {
            // A talk the avatar is about to open is finished first: walking away from the NPC's
            // side for a goal a hundred cells off, with the dialog a few steps from opening,
            // costs the whole trip again.
            let at_the_door = matches!(active.goal, Goal::Talk(_))
                && self
                    .goal_distance(&active.goal)
                    .is_some_and(|d| d <= TALK_COMMIT);
            if active.weight < plan::QUEST_WEIGHT
                && !at_the_door
                && self.world.tick.is_multiple_of(100)
            {
                self.chooser
                    .best(
                        &self.world,
                        self.avatar,
                        &self.api.model(),
                        &self.chests,
                        self.player.is_some(),
                    )
                    .filter(|better| better.weight > active.weight)
                    .map(|better| {
                        (
                            active.goal.describe(),
                            active.machine.clone(),
                            active.transition.clone(),
                            better.goal.describe(),
                        )
                    })
            } else {
                None
            }
        } else {
            None
        };
        if let Some((goal, machine, transition, better)) = light {
            self.note(format!(
                "{goal} (for {machine} / {transition}) dropped: a quest goal appeared ({better})"
            ));
            self.active = None;
        }
        let Some(mut active) = self.active.take().or_else(|| self.choose()) else {
            self.idle += DECIDE_EVERY;
            return;
        };
        self.idle = 0;
        if active.last_order == 0 {
            self.note(format!(
                "goal: {} (for {} / {})",
                active.goal.describe(),
                active.machine,
                active.transition
            ));
        }
        if let Goal::Chest { handle, x, y } = active.goal {
            self.open_chest_near(handle, Cell::new(x, y));
        }
        if let Goal::Claim { object, .. } = active.goal {
            let owner = self.world.figure(self.avatar).map_or(0, |f| f.owner);
            if let Err(e) = self.world.claim_monument(owner, object) {
                if self.world.tick >= active.deadline.saturating_sub(10) {
                    self.note(format!("claim of monument {object} refused: {e:?}"));
                }
                // An enemy that can walk to the monument blocks the claim (RTS-01-04): the
                // player fights it first. The claim is chosen again once it is dead.
                let guard = (e == sf_game::rts::ClaimError::EnemiesNear)
                    .then(|| self.world.figure(self.avatar).cloned())
                    .flatten()
                    .and_then(|me| self.world.monument_guard(&me, object));
                if let Some(guard) = guard {
                    self.note(format!(
                        "claim of monument {object}: figure {guard} guards it; fight it first"
                    ));
                    let tick = self.world.tick;
                    self.active = Some(Active {
                        goal: Goal::Kill(guard),
                        since: tick,
                        deadline: tick + GOAL_LIMIT,
                        last_order: 0,
                        teleported: false,
                        ..active
                    });
                    return;
                }
            }
        }
        if let Goal::Reach { x, y, range } = active.goal {
            let inside = self.avatar_cell().is_some_and(|c| {
                let (dx, dy) = (u32::from(c.x.abs_diff(x)), u32::from(c.y.abs_diff(y)));
                dx * dx + dy * dy <= u32::from(range) * u32::from(range)
            });
            active.in_range_since = match (inside, active.in_range_since) {
                (true, None) => Some(self.world.tick),
                (true, kept) => kept,
                (false, _) => None,
            };
        }
        if self.done(&active) {
            self.goals_done += 1;
            // A step of a finale (a figure its end cutscene waits for, struck down) is progress
            // although no quest changes.
            if active.weight > plan::FINALE_WORK {
                self.last_progress = self.world.tick;
            }
            self.loot_nearby();
            return;
        }
        let tick = self.world.tick;
        // A walk that is still closing in keeps its goal (CAMPAIGN-WALK stalls 3 and 4: the fixed
        // 2400-tick budget cut a 300-cell PlayerFigureInRangeCircle walk and the 42-cell approach
        // to Greyfell's cave n4879, which the avatar did reach later). Every new minimum pushes
        // the deadline `GOAL_LIMIT` ticks out; a goal the avatar stops approaching still times
        // out, and so does one whose subject is gone.
        if let Some(distance) = self.goal_distance(&active.goal) {
            if active.best_distance.is_none_or(|best| distance < best) {
                active.best_distance = Some(distance);
                active.deadline = tick + GOAL_LIMIT;
            }
        }
        // A building whose life falls under the avatar's blows is making progress too, even while
        // the guards around it keep the blows from landing: report `the building did not fall`
        // only once it stopped taking damage (WALK-GREYFELL).
        if let Goal::Demolish { building, .. } = active.goal {
            let health = self.world.rts.records.get(&building).map(|r| r.health);
            if let Some(health) = health {
                if active.best_health.is_none_or(|best| health < best) {
                    active.best_health = Some(health);
                    active.deadline = tick + GOAL_LIMIT;
                }
            }
        }
        if let Goal::Kill(slot) = active.goal {
            if self.assists.smite && tick >= active.since + SMITE_AFTER {
                let close = match (self.avatar_cell(), self.world.figure(slot)) {
                    (Some(a), Some(t)) => a.x.abs_diff(t.cell.x).max(a.y.abs_diff(t.cell.y)) <= 3,
                    _ => false,
                };
                if close {
                    let left = self
                        .world
                        .figure(slot)
                        .map_or(0, |t| t.stats.life.current().max(1) as u16);
                    // The cause: the target's level and life against the avatar's, after the
                    // fight's ticks (balance, or a missing mechanic: no army, no heroes).
                    let cause = format!(
                        "{} after {} ticks for {} / {}{}",
                        active.goal.describe(),
                        tick - active.since,
                        active.machine,
                        active.transition,
                        self.reach_note(&active.goal)
                    );
                    self.world.deal_damage(self.avatar, slot, left);
                    self.assist("smite", cause);
                }
            }
        }
        // The same assist for a fight that holds a building: a camp's guards stagger a level-1
        // avatar on every blow above 10 % of its life (the engine's own stagger rule,
        // 0x00717E70), so it lands no blow of its own and the building never falls. The assisted
        // walk's smite ends one such guard every `SMITE_AFTER` ticks; no other goal smites a
        // figure the avatar merely meets (a quest's own NPC must not die to an assist), and the
        // honest walk has no assists at all (WALK-GREYFELL).
        if self.assists.smite
            && matches!(active.goal, Goal::Demolish { .. })
            && tick >= active.last_smite.max(active.since) + SMITE_AFTER
        {
            if let Some(blocker) = self.blocking_fight() {
                let left = self
                    .world
                    .figure(blocker)
                    .map_or(0, |t| t.stats.life.current().max(1) as u16);
                let cause = format!(
                    "{}: the fight with figure {blocker} after {} ticks for {} / {}",
                    active.goal.describe(),
                    tick - active.last_smite.max(active.since),
                    active.machine,
                    active.transition
                );
                self.world.deal_damage(self.avatar, blocker, left);
                self.assist("smite", cause);
                active.last_smite = tick;
            }
        }
        if tick >= active.deadline {
            let at = self.avatar_cell().map(|c| (c.x, c.y));
            let why = match &active.goal {
                Goal::Talk(_) if self.talker.dialogs > active.dialogs_before => "talked",
                Goal::Talk(_) => "the dialog never opened",
                Goal::Reach { .. } => "the walk did not arrive",
                Goal::Kill(_) => "the target did not die",
                Goal::Loot(_) => "the corpse was not looted",
                Goal::Chest { .. } => "the chest was not opened",
                Goal::Claim { .. } => "the monument was not claimed",
                Goal::Demolish { .. } => "the building did not fall",
                Goal::Portal { .. } => "the portal did not take the avatar",
            };
            if !active.teleported && self.assists.teleport {
                if let Some(cell) = self.goal_cell(&active.goal) {
                    let reach = self.reach_note(&active.goal);
                    if self.put_avatar_near(cell) {
                        let cause = format!(
                            "{}: {why} (avatar at {at:?}{reach}) for {} / {}",
                            active.goal.describe(),
                            active.machine,
                            active.transition
                        );
                        self.assist("teleport", cause);
                        self.note(format!(
                            "{}: {why} (avatar at {at:?}); teleport assist",
                            active.goal.describe()
                        ));
                        active.teleported = true;
                        active.deadline = tick + GOAL_LIMIT / 2;
                        active.last_order = 0;
                        self.active = Some(active);
                        return;
                    }
                }
            }
            // The honest player (H15) walks up to a closed scripted gate that cuts its goal: a
            // gate with no OpenConditions opens for an approaching player unit (stall 4), so the
            // next decision finds the goal reachable instead of stalling here.
            if self.player.is_some() && !active.approached {
                if let Some(gate) = self.gate_approach(&active.goal) {
                    let to = self.approach_cell(gate).unwrap_or(gate);
                    self.note(format!(
                        "{}: {why} behind a closed gate at ({},{}); walking up to it",
                        active.goal.describe(),
                        gate.x,
                        gate.y
                    ));
                    active.approached = true;
                    active.goal = Goal::Reach {
                        x: to.x,
                        y: to.y,
                        range: 2,
                    };
                    active.last_order = 0;
                    active.deadline = tick + GOAL_LIMIT / 2;
                    self.active = Some(active);
                    return;
                }
            }
            let lua = self.lua_of(&active.machine);
            let waits =
                plan::transition_waits(&self.api.model(), &active.machine, &active.transition);
            let quests =
                plan::transition_quests(&self.api.model(), &active.machine, &active.transition);
            let stall = format!(
                "t{tick} {} for {} / {}: {why} (avatar at {at:?}{})",
                active.goal.describe(),
                active.machine,
                active.transition,
                self.reach_note(&active.goal)
            );
            self.note(format!(
                "stall: {stall}{}",
                lua.as_ref()
                    .map(|l| format!(" [lua {l}]: {}", waits.join(" & ")))
                    .unwrap_or_default()
            ));
            if self.stalls.len() < 200 {
                self.stalls.push(stall);
            }
            if self.stall_rows.len() < 200 {
                self.stall_rows.push(json!({
                    "tick": tick,
                    "goal": active.goal.describe(),
                    "machine": active.machine,
                    "transition": active.transition,
                    "quests": quests,
                    "why": why,
                    "avatar": at,
                    "lua": lua,
                    "waits": waits,
                }));
            }
            return;
        }
        let retreating = self
            .player
            .as_ref()
            .is_some_and(player::HonestPlayer::retreating);
        // A player does not repeat a click into the middle of a fight. A re-issue of a building
        // attack resets job 141 -> 40 and the battle check picks the cheapest guard afresh, so a
        // camp of guards is hit blow by blow and none of them dies (WALK-GREYFELL: the 11
        // guards of Greyfell's goblin camp at 15 life each). The fight is let to finish, then
        // the goal's order goes out again.
        if !retreating
            && !self.avatar_fights_another(&active.goal)
            && (active.last_order == 0 || tick >= active.last_order + 200)
        {
            let goal = active.goal.clone();
            self.order(&goal);
            active.last_order = tick.max(1);
        }
        // The honest hero's own tactics (H15): a spell in the fight, a heal when hurt, a
        // fall-back from a fight it is losing. The assisted walk has no player and never runs
        // this; a retreat holds the goal order off until it is over.
        let target = match &active.goal {
            Goal::Kill(slot) => Some(*slot),
            _ => None,
        };
        // The hero spends its level-up points on the fixed plan before it fights; the report
        // counts the spends.
        if let Some(player) = self.player.as_mut() {
            if let Some(note) = player.spend_points(&mut self.world, self.avatar) {
                self.note(note);
            }
        }
        let note = self
            .player
            .as_mut()
            .and_then(|p| p.hero_step(&mut self.world, self.avatar, target));
        if let Some(note) = note {
            self.note(note);
        }
        // The player's own figures near the avatar (the map's `ChangeOwner` troops, the seat's
        // summoned heroes) follow the same goal as a select-all would: attack the goal's target,
        // or march with the avatar. A target the hero can take alone is left to the hero (only
        // the avatar's own kills pay experience, FIG-STAT-T6); the warband holds to the hero.
        let goal_cell = self.goal_cell(&active.goal);
        let hero_level = self.world.figure(self.avatar).map_or(1, |f| f.level);
        let solo = match &active.goal {
            Goal::Kill(slot) => self
                .world
                .figure(*slot)
                .is_some_and(|t| t.level <= hero_level.saturating_add(HERO_SOLO_MARGIN)),
            _ => false,
        };
        let warband_target = if solo { None } else { target };
        let warband_goal = if solo { self.avatar_cell() } else { goal_cell };
        if let Some(player) = self.player.as_mut() {
            let ordered =
                player.warband_step(&mut self.world, self.avatar, warband_target, warband_goal);
            if ordered > 0 && active.last_order == 0 {
                self.note(format!(
                    "warband: {ordered} of the player's figures ordered"
                ));
            }
        }
        let _ = active.since;
        self.active = Some(active);
    }

    /// Open the chest handle when the avatar stands next to it: the sim's chest command
    /// (`World::open_chest`, LOOT-01-9) walks-to-reach rule and all — its items go to the
    /// player's inventory (the loot window's take-all).
    fn open_chest_near(&mut self, handle: u16, cell: Cell) {
        let near = self
            .avatar_cell()
            .is_some_and(|c| c.x.abs_diff(cell.x).max(c.y.abs_diff(cell.y)) <= 3);
        if !near {
            return;
        }
        match self.world.open_chest(self.avatar, handle) {
            Ok(items) if !items.is_empty() => {
                self.note(format!("opened chest {handle}: {items:?}"));
            }
            Ok(_) => {}
            Err(why) => {
                // Out of reach, emptied or gone: the goal is checked again next decision.
                let _ = why;
            }
        }
    }

    /// Take the loot of the corpses near the avatar (a player picks up what drops), through the
    /// sim's own loot order: the take happens in the world's loot step.
    fn loot_nearby(&mut self) {
        let Some(here) = self.avatar_cell() else {
            return;
        };
        let corpses: Vec<u16> = self
            .world
            .loot
            .corpses()
            .map(|(c, _)| c)
            .filter(|c| {
                self.world
                    .figure(*c)
                    .is_some_and(|f| sf_game::path::heuristic(f.cell, here) <= 20)
            })
            .collect();
        for c in corpses {
            let items = self.world.loot.corpse_items(c).to_vec();
            if items.is_empty() {
                continue;
            }
            self.world.order_loot(self.avatar, c);
            self.note(format!("loot order for figure {c}: {items:?}"));
        }
    }

    /// Play the map until a portal, the campaign's end, the planner's end or `budget` ticks.
    pub fn play(&mut self, budget: u64) -> MapEnd {
        let end = self.world.tick + budget;
        while self.world.tick < end {
            self.tick();
            if let Some(change) = self.world.take_map_change() {
                return MapEnd::Portal(change);
            }
            if self.end_game {
                return MapEnd::EndGame;
            }
            if self.world.tick.is_multiple_of(DECIDE_EVERY) {
                self.decide();
                if self.idle >= IDLE_LIMIT || self.world.tick > self.last_progress + STALE_LIMIT {
                    return MapEnd::Exhausted;
                }
            }
        }
        MapEnd::Budget
    }

    /// Walk to the portal `index` and through it; `None` when it does not take.
    pub fn take_portal(&mut self, index: usize, budget: u64) -> Option<sf_game::MapChange> {
        let cell = self.world.portals.get(index)?.cell;
        let end = self.world.tick + budget;
        let mut teleported = false;
        self.world.order_use_portal(self.avatar, index);
        while self.world.tick < end {
            self.tick();
            if let Some(change) = self.world.take_map_change() {
                return Some(change);
            }
            let left = end - self.world.tick;
            if !teleported && self.assists.teleport && left < budget / 2 {
                teleported = true;
                let at = self.avatar_cell().map(|c| (c.x, c.y));
                let reach = self.portal_note(index);
                if self.put_avatar_near(cell) {
                    let cause = format!(
                        "the walk to portal {index} at ({},{}) did not arrive (avatar at {at:?}{reach})",
                        cell.x, cell.y
                    );
                    self.assist("teleport", cause);
                    self.note(format!(
                        "the walk to portal {index} did not arrive; teleport assist"
                    ));
                }
                self.world.order_use_portal(self.avatar, index);
            } else if self.world.tick.is_multiple_of(300) {
                self.world.order_use_portal(self.avatar, index);
            }
            if self.world.tick.is_multiple_of(500) {
                let state = self
                    .world
                    .figure(self.avatar)
                    .map(|f| (f.cell.x, f.cell.y, f.job.id.0, f.next_job.id.0));
                self.note(format!(
                    "portal {index} at ({},{}): avatar (x, y, job, next) {state:?}",
                    cell.x, cell.y
                ));
            }
        }
        None
    }

    /// The sector note for portal `index` (see [`MapRun::reach_note`]).
    pub fn portal_note(&self, index: usize) -> String {
        match self.world.portals.get(index) {
            Some(p) => self.reach_note(&Goal::Reach {
                x: p.cell.x,
                y: p.cell.y,
                range: 1,
            }),
            None => String::new(),
        }
    }

    /// The quest book: quest id -> state.
    pub fn quests(&self) -> BTreeMap<u32, u32> {
        self.last_quests.clone()
    }

    pub fn report(&self) -> Value {
        let gaps: Vec<Value> = self
            .api
            .coverage()
            .gaps()
            .iter()
            .map(|g| json!({"bucket": g.bucket, "name": g.name, "count": g.count, "first_tick": g.first_tick}))
            .collect();
        let mut enabled = self.assists.enabled();
        if self.entry_state.is_some() {
            enabled.push("entry state");
        }
        if self.expected_level.is_some() {
            enabled.push("expected level");
        }
        let cell = self.avatar_cell().map(|c| [c.x, c.y]);
        let owner = self
            .world
            .figure(self.avatar)
            .map_or(sf_game::avatar::HERO_OWNER, |f| f.owner);
        let hero_xp = self.world.xp.hero(owner).map(|p| {
            json!({
                "level": p.level,
                "xp": p.xp,
                "stat_points": p.stat_points,
                "ability_points": p.ability_points,
            })
        });
        let hero_kills: Vec<Value> = self
            .world
            .xp
            .kill_counts(owner)
            .map(|(unit, n)| json!({ "unit": unit, "kills": n }))
            .collect();
        let mut begun = Vec::new();
        let mut solved = Vec::new();
        let mut open = Vec::new();
        for (q, s) in &self.last_quests {
            let was = self.quests_at_start.get(q).copied().unwrap_or(0);
            if *s == 4 && was != 4 {
                solved.push(*q);
            } else if *s != 4 && *s != 0 && was == 0 {
                begun.push(*q);
            }
            if *s != 4 && *s != 0 {
                open.push(json!({
                    "quest": q,
                    "state": s,
                    "waits": plan::quest_waits(&self.api.model(), *q),
                }));
            }
        }
        json!({
            "platform": self.platform,
            "map": self.map.to_string_lossy(),
            "ticks": self.world.tick - self.start_tick,
            "avatar": cell,
            "avatar_level": self.world.figure(self.avatar).map(|f| f.level),
            "honest": self.player.is_some(),
            "mode": if self.player.is_some() { "honest" } else { "assisted" },
            "assists_enabled": enabled,
            "entry_state": self.entry_state,
            "expected_level": self.expected_level,
            "expected_level_note": self.expected_level_note,
            "fired": self.api.fired().len(),
            "quests_begun": begun,
            "quests_solved": solved,
            "quests_total": self.quests_total,
            "quests_open": open,
            "dialogs": self.talker.dialogs,
            "answers": self.talker.answers,
            "goals_done": self.goals_done,
            "stalls": self.stalls,
            "stall_rows": self.stall_rows,
            "assists": self.assist_count,
            "assist_uses": self.assist_uses,
            "heal_ticks": self.heal_ticks,
            "deaths": self.deaths,
            "player": self.player.as_ref().map(|p| json!({
                "casts": p.casts(),
                "retreats": p.retreats(),
                "heals": p.heals(),
                "warband": p.warband_orders(),
                "point_spends": p.point_spends(),
                "seat": p.seat_stats(),
            })),
            "hero_xp": hero_xp,
            "hero_kills": hero_kills,
            "script_xp": self.api.experience(),
            "first_assist": self.first_assist.as_ref().map(|(t, q)| json!({"tick": t - self.start_tick, "solved_before": q})),
            "outputs": self.outputs,
            "gaps": gaps,
            "cutscenes": self.cutscenes,
            "errors": self.api.errors().iter().map(|(f, e)| format!("{f}: {e}")).collect::<Vec<_>>(),
            "log": self.log,
        })
    }
}

/// The platforms each platform's portals lead to (chunk `0x23` through table 2053), read from
/// the maps on demand.
struct PortalGraph<'a> {
    cat: &'a Catalogs,
    edges: BTreeMap<u32, Vec<(u16, u32)>>,
}

impl PortalGraph<'_> {
    fn of(&mut self, platform: u32) -> Vec<(u16, u32)> {
        if let Some(e) = self.edges.get(&platform) {
            return e.clone();
        }
        let list: Vec<(u16, u32)> = self
            .cat
            .map_of(platform)
            .and_then(|m| sf_map::MapDocument::load(&m).ok())
            .map(|doc| {
                doc.views
                    .portals
                    .iter()
                    .filter_map(|p| {
                        let t = self.cat.campaign.target(p.prop)?;
                        (t.platform != platform).then_some((p.prop, t.platform))
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.edges.insert(platform, list.clone());
        list
    }

    /// The first hop toward the nearest platform not yet visited (fewest hops, then the
    /// lowest platform number): the portal id to take here and the platform it leads to.
    fn next_hop(
        &mut self,
        from: u32,
        visited: &std::collections::BTreeSet<u32>,
    ) -> Option<(u16, u32)> {
        let mut seen = std::collections::BTreeSet::from([from]);
        let mut frontier: Vec<(u32, (u16, u32))> = Vec::new();
        for (portal, to) in self.of(from) {
            if seen.insert(to) {
                frontier.push((to, (portal, to)));
            }
        }
        for _ in 0..64 {
            if frontier.is_empty() {
                return None;
            }
            frontier.sort_by_key(|(p, _)| *p);
            if let Some((_, hop)) = frontier.iter().find(|(p, _)| !visited.contains(p)) {
                return Some(*hop);
            }
            let mut next = Vec::new();
            for (p, hop) in frontier {
                for (_, to) in self.of(p) {
                    if seen.insert(to) {
                        next.push((to, hop));
                    }
                }
            }
            frontier = next;
        }
        None
    }
}

/// Set a key of a JSON object (a no-op on anything else).
fn set(report: &mut Value, key: &str, value: Value) {
    if let Some(map) = report.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

/// Walk from a new game on `platform` through up to `maps` maps.
pub fn walk(cat: &Catalogs, platform: u32, ticks: u64, maps: u64, assists: Assists) -> R<Value> {
    walk_with(cat, platform, ticks, maps, assists, &[])
}

/// The honest walk (H15): every assist off and the avatar played through the player's real
/// commands, with an `sf-ai` seat for the RTS side. Same route and report as [`walk_with`].
pub fn walk_honest(
    cat: &Catalogs,
    platform: u32,
    ticks: u64,
    maps: u64,
    flags: &[String],
) -> R<Value> {
    walk_mode(cat, platform, ticks, maps, Assists::default(), flags, true)
}

/// [`walk`] with global flags set true before the first tick (`SetGlobalFlagTrue{Name}`'s
/// variable `gf<Name>`): a walk started on a late map stands in for what the maps before it
/// set, such as the Shadow of the Phoenix side's `g_nP201_PhoenixSteinSpieler` (GdsBase.lua's
/// one-time event, registered only on platforms 201 and 202) that the Bone Temple's extro waits
/// for.
pub fn walk_with(
    cat: &Catalogs,
    platform: u32,
    ticks: u64,
    maps: u64,
    assists: Assists,
    flags: &[String],
) -> R<Value> {
    walk_mode(cat, platform, ticks, maps, assists, flags, false)
}

fn walk_mode(
    cat: &Catalogs,
    platform: u32,
    ticks: u64,
    maps: u64,
    assists: Assists,
    flags: &[String],
    honest: bool,
) -> R<Value> {
    let map = cat.map_of(platform).ok_or_else(|| {
        fail(
            ErrorKind::Io,
            format!("platform {platform} has no map file"),
        )
    })?;
    let (mut world, doc) = cat.build_world(&map)?;
    let avatar = cat.place_new_avatar(&mut world, &doc)?;
    let chests = plan::chests_of(&doc, world.loot.catalog.as_ref());
    let mut run = MapRun::start(
        cat,
        map,
        world,
        avatar,
        None,
        StartConfig {
            assists,
            chests,
            honest,
        },
    )?;
    for flag in flags {
        run.api.set_global_flag(&format!("gf{flag}"), true);
    }
    let mut graph = PortalGraph {
        cat,
        edges: BTreeMap::new(),
    };
    let mut visited = std::collections::BTreeSet::from([platform]);
    let mut reports = Vec::new();
    let mut route = Vec::new();
    for n in 0..maps {
        let last = n + 1 == maps;
        let end = run.play(ticks);
        let mut how = match &end {
            MapEnd::Portal(_) => "portal (during play)",
            MapEnd::EndGame => "EndGame",
            MapEnd::Exhausted => "no goal left or no quest progress",
            MapEnd::Budget => "tick budget",
        }
        .to_string();
        let change = match end {
            MapEnd::Portal(change) => Some(change),
            MapEnd::EndGame => None,
            MapEnd::Exhausted | MapEnd::Budget => match graph.next_hop(run.platform, &visited) {
                // The last map of the walk names its next hop without walking it.
                Some((portal_id, to)) if last => {
                    how.push_str(&format!("; next hop portal {portal_id} -> platform {to}"));
                    None
                }
                Some((portal_id, to)) => match run.world.portal_with_id(portal_id) {
                    Some(index) => {
                        let taken = run.take_portal(index, 3000);
                        if taken.is_none() {
                            let note = run.portal_note(index);
                            run.stalls.push(format!(
                                "portal {portal_id} (-> platform {to}) did not take the avatar{note}"
                            ));
                        }
                        taken
                    }
                    None => None,
                },
                None => {
                    how.push_str("; no unvisited platform reachable");
                    None
                }
            },
        };
        let mut report = run.report();
        set(&mut report, "end", json!(how));
        set(
            &mut report,
            "title",
            json!(cat.campaign.map_title(run.platform)),
        );
        let Some(change) = change else {
            reports.push(report);
            break;
        };
        let Some(target) = cat.campaign.target(change.portal_id) else {
            set(
                &mut report,
                "end",
                json!(format!("portal {} is not in table 2053", change.portal_id)),
            );
            reports.push(report);
            break;
        };
        set(
            &mut report,
            "portal",
            json!({"id": change.portal_id, "to": target.platform, "arrival": [target.x, target.y]}),
        );
        reports.push(report);
        route.push(json!([run.platform, change.portal_id, target.platform]));
        // The map change (CAMPAIGN-01-12, -24): the player's figure and database travel.
        let Some(carry) = run
            .world
            .leave_map(change.player, &[])
            .map(|departure| departure.carry)
        else {
            break;
        };
        let script = run.api.export_player_state();
        let Some(next_map) = cat.map_of(target.platform) else {
            break;
        };
        let (mut world, next_doc) = cat.build_world(&next_map)?;
        let chests = plan::chests_of(&next_doc, world.loot.catalog.as_ref());
        let Some(avatar) = world.give_player_carry(carry, Cell::new(target.x, target.y)) else {
            break;
        };
        visited.insert(target.platform);
        run = MapRun::start(
            cat,
            next_map,
            world,
            avatar,
            Some(&script),
            StartConfig {
                assists,
                chests,
                honest,
            },
        )?;
    }
    Ok(json!({
        "start": platform,
        "mode": if honest { "honest" } else { "assisted" },
        "assists_enabled": assists.enabled(),
        "route": route,
        "maps": reports,
    }))
}

/// One platform of the coverage sweep: its report and what its scripts leave for the platform
/// after it (the player database's script state and the player's figure).
pub struct Step {
    pub report: Value,
    pub state: sf_gamesave::scripts::ScriptChunks,
    pub carry: Option<sf_game::PlayerCarry>,
}

/// What a sweep step starts with.
pub struct StepConfig<'a> {
    pub assists: Assists,
    pub honest: bool,
    /// Global flags set true before the first tick ([`walk_with`]).
    pub flags: &'a [String],
    /// The entry-state assist's cause, when this platform does not start from a new game (the
    /// chain before it did not reach a portal honestly).
    pub entry: Option<String>,
    /// Whether this step gets the `expected level` assist (a sweep-only measure of the scripts
    /// behind the fight wall): the hero is awarded the experience of the level the campaign
    /// expects on this platform, from the data ([`expected_level`]).
    pub expected_level: bool,
}

/// The margin below its placed NPC figures' median level a platform's expected hero level sits
/// at (ours, stated: the campaign's own hero is usually a step under the average guard).
pub const EXPECTED_LEVEL_MARGIN: u8 = 1;

/// The level a campaign expects a hero to have on `platform`, from the data, never a guess:
/// the Shadow of the Phoenix sides start on the level-28 predefined template `pdc3_01p`
/// (PLAY-01-09), so 200..=213 expect 28; every other platform expects the **median level of its
/// placed NPC figures** (owner 0, alive, a unit row) minus [`EXPECTED_LEVEL_MARGIN`], clamped to
/// 1..=50. `None` when the map places no NPC figure at all.
pub fn expected_level(world: &World, platform: u32) -> Option<(u8, String)> {
    if (200..=213).contains(&platform) {
        return Some((
            28,
            "the Shadow of the Phoenix predefined hero pdc3_01p is level 28 (PLAY-01-09)"
                .to_string(),
        ));
    }
    let mut levels: Vec<u8> = world
        .figures()
        .filter(|(_, f)| {
            !f.is_free()
                && f.owner == 0
                && f.unit_id != 0
                && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                && !f.has_flag(sf_game::figure::figure_flags::RESERVED_ONLY)
        })
        .map(|(_, f)| f.level)
        .collect();
    levels.sort_unstable();
    let median = levels.get(levels.len() / 2).copied()?;
    let level = median.saturating_sub(EXPECTED_LEVEL_MARGIN).clamp(1, 50);
    Some((
        level,
        format!(
            "median level of the {} placed NPC figures is {median}, minus {}",
            levels.len(),
            EXPECTED_LEVEL_MARGIN
        ),
    ))
}

/// Walk one platform on its own, from the state `carried` left (or a new campaign avatar when it
/// is `None`), and return its report, its player-database script state and its player carry for
/// the platform after it. `carry`/`arrival` place the hero of an entry-state hop; a new game
/// places the campaign's start hero instead.
pub fn walk_platform(
    cat: &Catalogs,
    platform: u32,
    ticks: u64,
    carried: Option<&sf_gamesave::scripts::ScriptChunks>,
    carry: Option<sf_game::PlayerCarry>,
    arrival: Option<Cell>,
    config: StepConfig<'_>,
) -> R<Step> {
    let StepConfig {
        assists,
        honest,
        flags,
        entry,
        expected_level: want_expected,
    } = config;
    let map = cat.map_of(platform).ok_or_else(|| {
        fail(
            ErrorKind::Io,
            format!("platform {platform} has no map file"),
        )
    })?;
    let (mut world, doc) = cat.build_world(&map)?;
    let avatar = match carry {
        Some(carry) => {
            let at = arrival
                .or(world.default_arrival)
                .or(world.map_start)
                .ok_or_else(|| {
                    fail(
                        ErrorKind::Schema,
                        format!("platform {platform} has no arrival"),
                    )
                })?;
            world.give_player_carry(carry, at).ok_or_else(|| {
                fail(
                    ErrorKind::Schema,
                    format!("platform {platform}: no free figure slot for the carried hero"),
                )
            })?
        }
        None => cat.place_new_avatar(&mut world, &doc)?,
    };
    let chests = plan::chests_of(&doc, world.loot.catalog.as_ref());
    let expected = want_expected
        .then(|| expected_level(&world, platform))
        .flatten();
    let mut run = MapRun::start_with_entry(
        cat,
        map,
        world,
        avatar,
        carried,
        StartConfig {
            assists,
            chests,
            honest,
        },
        entry,
    )?;
    // The `expected level` assist (a sweep measure of the scripts behind the fight wall): the
    // hero is awarded the experience of the level the campaign expects here, through the
    // engine's own level path (`World::award_xp`), so its points and stats follow the normal
    // rules; the sweep's player then spends the points on its fixed plan.
    if let Some((level, note)) = expected {
        let owner = run
            .world
            .figure(avatar)
            .map_or(sf_game::avatar::HERO_OWNER, |f| f.owner);
        let current = run.world.hero_progress_of(avatar).map_or(0, |p| p.xp);
        let need = run
            .world
            .xp
            .catalog
            .as_ref()
            .and_then(|c| c.required(level))
            .unwrap_or(0);
        let before = run.world.figure(avatar).map_or(0, |f| f.level);
        if need > current {
            run.world.award_xp(owner, need.saturating_sub(current));
        }
        run.assist(
            "expected level",
            format!(
                "campaign expects level {level} on platform {platform} ({note}); the hero came \
                 in at level {before} with {current} xp, awarded to reach the level"
            ),
        );
        run.expected_level = Some(level);
        run.expected_level_note = Some(note);
    }
    for flag in flags {
        run.api.set_global_flag(&format!("gf{flag}"), true);
    }
    let end = run.play(ticks);
    let (how, portal) = match &end {
        MapEnd::Portal(change) => {
            let target = cat.campaign.target(change.portal_id);
            (
                format!(
                    "portal {} -> platform {}",
                    change.portal_id,
                    target.map_or(0, |t| t.platform)
                ),
                json!({
                    "id": change.portal_id,
                    "to": target.map(|t| t.platform),
                    "arrival": target.map(|t| [t.x, t.y]),
                }),
            )
        }
        MapEnd::EndGame => ("EndGame".to_string(), Value::Null),
        MapEnd::Exhausted => ("no goal left or no quest progress".to_string(), Value::Null),
        MapEnd::Budget => ("tick budget".to_string(), Value::Null),
    };
    let mut report = run.report();
    set(&mut report, "end", json!(how));
    set(&mut report, "portal", portal);
    set(
        &mut report,
        "title",
        json!(cat.campaign.map_title(platform)),
    );
    let open_at_start = run
        .quests_at_start
        .values()
        .filter(|s| **s != 0 && **s != 4)
        .count();
    set(&mut report, "quests_open_at_start", json!(open_at_start));
    // Which portals the avatar could walk into at the end of the run: a portal whose standing
    // place shares the avatar's walk sector (PATH-01; a sector is a connected component). A gate
    // the scripts keep closed cuts it, and the stall rows name that gate.
    let here = run.avatar_cell();
    let portals: Vec<Value> = run
        .world
        .portals
        .iter()
        .map(|p| {
            let near = run.world.free_standing_near(p.cell, 0, 4).unwrap_or(p.cell);
            let reachable = here.is_some_and(|h| {
                run.world.grid.sector(h) != 0
                    && run.world.grid.sector(h) == run.world.grid.sector(near)
            });
            json!({
                "id": p.portal_id,
                "cell": [p.cell.x, p.cell.y],
                "to": cat.campaign.target(p.portal_id).map(|t| t.platform),
                "reachable": reachable,
            })
        })
        .collect();
    set(&mut report, "portals", json!(portals));
    let state = run.api.export_player_state();
    let player = sf_game::avatar::HERO_OWNER;
    let carry = match end {
        MapEnd::EndGame => None,
        _ => run
            .world
            .leave_map(player, &[])
            .map(|departure| departure.carry),
    };
    Ok(Step {
        report,
        state,
        carry,
    })
}

/// A campaign of the sweep: its name, its start platform and the platform ids that belong to it
/// (table 2052's rows in that range).
pub struct CampaignSpec {
    pub name: &'static str,
    pub start: u32,
    pub first: u32,
    pub last: u32,
}

/// Whether table 2052's file of a platform is a campaign map: the shipped campaigns' maps live
/// under `Campaign`, `Campaign2` and `Campaign3`, while `Lan` holds the multiplayer maps (which
/// table 2052 lists with the campaign's ids, 65..75, and which are not campaign platforms).
fn is_campaign_map(file: &str) -> bool {
    file.replace('\\', "/")
        .to_ascii_lowercase()
        .starts_with("campaign")
}

/// The platform order of a campaign: its start platform, then every campaign map of the
/// campaign's range, ascending. The shipped campaigns' authored route is this order (Greyfell 63,
/// then Liannon 1, Eloni 2, Leafshade 4, The Shiel 5, ... ; `docs/spec/CAMPAIGN-MAPS.md` §2,
/// `CAMPAIGN-CHAIN.md`), with the revisits of the second half folded into one visit per platform.
/// Deterministic and data-only: the start and table 2052's rows (the `Lan` maps are left out).
pub fn campaign_order(cat: &Catalogs, spec: &CampaignSpec) -> Vec<u32> {
    let mut order = vec![spec.start];
    for (platform, file) in cat.campaign.platforms() {
        if platform != spec.start
            && platform >= spec.first
            && platform <= spec.last
            && is_campaign_map(file)
            && cat.map_of(platform).is_some()
        {
            order.push(platform);
        }
    }
    order
}

/// Walk every platform of every campaign in order, honestly unless an assist is named, carrying
/// each platform's script state (and its hero's figure) to the next one: the platform after a run
/// whose scripts did not reach a portal starts from that state, which is the `entry state` assist
/// and is counted in its report. Bounded per platform by `ticks`.
pub fn sweep(
    cat: &Catalogs,
    campaigns: &[CampaignSpec],
    ticks: u64,
    assists: Assists,
    honest: bool,
    flags: &[String],
    expected_level: bool,
) -> R<Value> {
    let mut out = Vec::new();
    for spec in campaigns {
        let order = campaign_order(cat, spec);
        let mut maps = Vec::new();
        let mut state: Option<sf_gamesave::scripts::ScriptChunks> = None;
        let mut carry: Option<sf_game::PlayerCarry> = None;
        let mut from: Option<u32> = None;
        let mut arrived = true;
        for platform in order.iter().copied() {
            let first = from.is_none();
            let entry = match (state.as_ref(), from) {
                (Some(_), Some(previous)) if !arrived => {
                    let quests = state
                        .as_ref()
                        .map(|s| s.quests.rows.iter().filter(|r| r.state != 0).count())
                        .unwrap_or(0);
                    let level = carry.as_ref().map_or(0, |c| c.figure.level);
                    Some(format!(
                        "the chain did not reach platform {platform} by a portal: started from \
                         platform {previous}'s script state ({quests} quest rows) and its hero \
                         (level {level})"
                    ))
                }
                _ => None,
            };
            let step = walk_platform(
                cat,
                platform,
                ticks,
                state.as_ref(),
                carry.clone(),
                None,
                StepConfig {
                    assists,
                    honest,
                    flags,
                    entry,
                    expected_level: expected_level && !first,
                },
            );
            match step {
                Ok(step) => {
                    let end = step
                        .report
                        .get("end")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();

                    arrived = end.starts_with("portal") || end == "EndGame";
                    state = Some(step.state);
                    carry = step.carry;
                    maps.push(step.report);
                }
                // A platform that does not build or load is a finding of its own, not the end of
                // the walk: its row says so and the next platform starts from the state before it.
                Err(e) => {
                    arrived = false;
                    maps.push(json!({
                        "platform": platform,
                        "title": cat.campaign.map_title(platform),
                        "error": format!("{e}"),
                        "ticks": 0,
                        "quests_begun": [],
                        "quests_solved": [],
                        "quests_total": 0,
                        "stalls": [],
                        "stall_rows": [],
                        "assists": {},
                        "errors": [],
                        "end": "load failed",
                    }));
                }
            }
            from = Some(platform);
        }
        out.push(json!({
            "campaign": spec.name,
            "start": spec.start,
            "order": order,
            "maps": maps,
        }));
    }
    Ok(json!({
        "mode": if honest { "honest" } else { "assisted" },
        "assists_enabled": assists.enabled(),
        "expected_level": expected_level,
        "ticks": ticks,
        "campaigns": out,
    }))
}
