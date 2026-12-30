// SPDX-License-Identifier: GPL-3.0-or-later
//! What a seat may know (AI-02-02): the one place the computer player reads the world.
//!
//! An [`Observation`] is built per seat per decision step. It holds the seat's **own** state in
//! full (its figures, buildings, monuments, stock, plans, caps: what the player's HUD and
//! selection show) and of everything else only what the seat **sees now** (figures) or **has
//! seen** (buildings, monuments and deposits, remembered with the state they had when last seen,
//! as the explored map shows them). The game's rules and data (the catalogues, the terrain's
//! walk sectors and heights, which the map editor and the minimap's relief give every player) are
//! knowledge, not perception, and are open.
//!
//! The view is the seat's own fog of war ([`SeatSight`]): the world's per-seat grid
//! (`World::visibility`, FOG-01: the seat's figures with their race's day/night sight, chunk
//! 2022, and its buildings with 20 cells), and a figure hidden from enemies (invisible,
//! feigning) stays unseen (`World::figure_visible_to`). [`SeatSight::update`] is the one place
//! that reads the fog.
//!
//! # The knowledge setting (owner decision 11-09 night, `Game.AiKnowledge`)
//!
//! [`Knowledge::Fair`] is the default and today's rule: everything above, a seat never sees more
//! than its fog. [`Knowledge::Faithful`] is the engine's own view of the enemy (AI-01-17b): the
//! attack target map's influence peak reads the enemy clan's **global** layer
//! (`CGdInfluenceMap`), so the engine's AI knows where the enemy's figures stand through the
//! fog. In that mode the observation also carries every live enemy player's cell
//! ([`Observation::presence`]), unfiltered by fog; nothing else changes - the remembered
//! buildings, monuments and sightings stay the sight-limited ones.

use std::collections::BTreeMap;
use std::sync::Arc;

use sf_game::buildings::engine_distance;
use sf_game::fog::FogOfWar;
use sf_game::rts::objects::Deposit;
use sf_game::rts::{Resource, RtsCatalog};
use sf_game::{Cell, MapGrid};

use crate::building_roles::BuildingRoles;
use crate::world::AiWorld;
/// How a seat knows the enemy (owner decision 11-09 night, the setting `Game.AiKnowledge`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Knowledge {
    /// The seat's own fog only (default; AI-02-02's fair-play view).
    #[default]
    Fair,
    /// The engine's global presence layer as the attack target map reads it (AI-01-17b): every
    /// enemy player's live figure, wherever it stands.
    Faithful,
}

impl Knowledge {
    /// The setting's value: fair (0) or faithful (1), as the options row stores it.
    pub fn from_value(value: i32) -> Knowledge {
        if value == 0 {
            Knowledge::Fair
        } else {
            Knowledge::Faithful
        }
    }

    /// The value the options row stores.
    pub fn value(self) -> i32 {
        match self {
            Knowledge::Fair => 0,
            Knowledge::Faithful => 1,
        }
    }

    /// The name a config file, a report or the ladder runner writes.
    pub fn name(self) -> &'static str {
        match self {
            Knowledge::Fair => "fair",
            Knowledge::Faithful => "faithful",
        }
    }

    /// The mode a name writes (case-insensitive), for the tunable key and the ladder's parameter.
    pub fn parse(text: &str) -> Option<Knowledge> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("fair") {
            Some(Knowledge::Fair)
        } else if text.eq_ignore_ascii_case("faithful") {
            Some(Knowledge::Faithful)
        } else {
            None
        }
    }
}

/// What a figure is to the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Avatar,
    /// A rune hero (kind 9, HERO-01).
    Hero,
    Worker,
    Soldier,
    /// An unowned creature (a monster or an animal).
    Creature,
}

/// A figure as the seat sees it.
#[derive(Clone, Debug)]
pub struct Unit {
    pub index: u16,
    pub cell: Cell,
    pub owner: u16,
    pub race: u8,
    pub unit_id: u16,
    pub level: u8,
    pub life: i32,
    pub life_max: u16,
    pub mana: i32,
    pub mana_max: u16,
    pub role: Role,
    pub ranged: bool,
    /// Reach of its weapon in cells (1 for a melee figure).
    pub reach: u8,
    /// Doing nothing (the idle jobs 1/42/106/140).
    pub idle: bool,
    /// The job it runs (for the seat's own figures; 0 for the others).
    pub job: u16,
    /// The building it works for or builds (own workers).
    pub building: u16,
    /// A worker in a plain gathering chain.
    pub gathering: bool,
    /// What a gathering worker brings in.
    pub gathers: Option<Resource>,
    /// The deposit (object id) an own gathering worker walks to or works; 0 for none and for
    /// every figure not the seat's.
    pub deposit: u16,
    /// Hostile to the seat.
    pub hostile: bool,
    /// Its weapon's mean damage times the weapon speed (per 100).
    pub damage: u32,
}

impl Unit {
    /// Life in percent of its maximum.
    pub fn life_pct(&self) -> u32 {
        let max = i32::from(self.life_max.max(1));
        u32::try_from(self.life.clamp(0, max) * 100 / max).unwrap_or(0)
    }

    /// A soldier that can **march** (AI-02-31): not bound to a building (a builder at its site, a
    /// production worker at its bench, a guard inside a hall) and not a tower's archer (job 142
    /// `WarTowerIdle`, which never takes a step). This is what the seat's army, its pool, its
    /// scout and its "is the army small" gates mean by a soldier; [`Observation::soldiers`] still
    /// lists what the HUD's selection would hold, bystanders included (AI-02-33).
    pub fn walks(&self) -> bool {
        self.building == 0 && self.job != sf_game::JobId::WAR_TOWER_IDLE.0
    }

    /// The figure's weight in a fight: its life times its weapon's damage (Lanchester's
    /// "fighting value"; ours, the battle's rules are the sim's and this only ranks armies). A
    /// worker counts a quarter.
    pub fn strength(&self) -> u32 {
        let life = u32::try_from(self.life.max(0)).unwrap_or(0);
        let reach = if self.ranged { 12 } else { 10 };
        let s = life * self.damage.max(1) * reach / 100;
        if self.role == Role::Worker {
            s / 4
        } else {
            s
        }
    }
}

/// A building as the seat sees it.
#[derive(Clone, Debug)]
pub struct Structure {
    pub index: u16,
    pub owner: u16,
    pub kind: u8,
    pub cell: Cell,
    pub complete: bool,
    pub health: u16,
    pub life_max: u16,
    pub workers: u8,
    pub max_workers: u8,
    /// The tick it was last seen (now for the seat's own).
    pub seen: u64,
}

/// A monument or bindstone as the seat knows it.
#[derive(Clone, Debug)]
pub struct MonumentView {
    pub object: u16,
    pub kind: u16,
    pub cell: Cell,
    /// The owner when last seen.
    pub owner: u16,
    pub race: Option<u8>,
    pub bindstone: bool,
    /// The hero monument (no race, not a bindstone).
    pub hero: bool,
    /// Productions waiting (own monuments only).
    pub queue: usize,
    pub seen: u64,
}

/// A resource deposit the seat has seen.
#[derive(Clone, Debug)]
pub struct DepositView {
    pub id: u16,
    /// The kind of deposit (stone, tree, iron or moonsilver ore, an Aria spring, a Lenya herb,
    /// berry bushes, fish: the object type's range, RTS-01).
    pub deposit: Deposit,
    /// What a gatherer's chain takes from it (trees, stone, ore), if any.
    pub resource: Option<Resource>,
    pub cell: Cell,
    pub amount: u16,
    /// Not to be ordered: another gatherer has chosen it, or it is a tree below cutting size, for
    /// which the gather order is refused (0x006F8AFF).
    pub reserved: bool,
    pub seen: u64,
}

/// The seat's fog of war.
#[derive(Clone, Debug)]
pub struct SeatSight {
    pub fog: FogOfWar,
}

impl SeatSight {
    pub fn new(side: u16) -> SeatSight {
        SeatSight {
            fog: FogOfWar::new(side),
        }
    }

    pub fn sees(&self, cell: Cell) -> bool {
        self.fog.is_visible(cell.x, cell.y)
    }

    pub fn explored(&self, cell: Cell) -> bool {
        self.fog.is_explored(cell.x, cell.y)
    }
}
/// What the seat remembers between steps: the last seen state of what it saw.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    pub monuments: BTreeMap<u16, MonumentView>,
    pub deposits: BTreeMap<u16, DepositView>,
    pub buildings: BTreeMap<u16, Structure>,
    /// Where enemies of other players were seen last, by owner: (cell, tick). A place re-seen
    /// without its owner is forgotten (the engine's influence layer lowers a tile's byte when the
    /// clan leaves it, 0x0071A850).
    pub enemy_seen: BTreeMap<u16, (Cell, u64)>,
    /// The largest army of each other player seen at once lately: (strength, tick).
    pub enemy_army: BTreeMap<u16, (u32, u64)>,
    /// Where other players' figures were seen, oldest first (one entry per 8 cells, the last
    /// 64): the trail the army hunts the last of them along. Forgetting works as for
    /// [`Memory::enemy_seen`].
    pub enemy_trail: Vec<(u16, Cell, u64)>,
    /// Hostile creatures (monster camps) as last seen; forgotten when their place is seen
    /// without them.
    pub creatures: Vec<Unit>,
}

impl Observation<'_> {
    /// The seat's clan byte (MP-02-01): the map's value, else the seat's own number.
    pub fn clan_of(&self, owner: u16) -> u8 {
        self.clans
            .get(&owner)
            .copied()
            .unwrap_or_else(|| u8::try_from(owner).unwrap_or(u8::MAX))
    }

    /// Whether `owner` is another player of an enemy clan (the brain's target gates,
    /// MP-02-01): not the seat's own clan, not neutral.
    pub fn enemy_clan(&self, owner: u16) -> bool {
        owner != 0 && owner != self.owner && self.clan_of(owner) != self.clan_of(self.owner)
    }
}

impl Memory {
    /// What the seat believes the other players' armies are: the largest seen, halved for
    /// every five minutes since (they may have lost it, or grown it unseen).
    pub fn enemy_strength(&self, now: u64) -> u32 {
        self.enemy_army
            .values()
            .map(|(s, t)| s >> (now.saturating_sub(*t) / 3000).min(8))
            .max()
            .unwrap_or(0)
    }
}

/// The seat's view for one decision step.
pub struct Observation<'a> {
    /// The players' team bytes (MP-02-01): a copy of the world's map, so the brain's target
    /// filters can tell a team-mate from an enemy without a world borrow.
    pub clans: std::collections::BTreeMap<u16, u8>,
    pub(crate) world: &'a dyn AiWorld,
    pub owner: u16,
    pub tick: u64,
    /// The seat's engine race (1 human .. 6 dark elf).
    pub race: u8,
    pub side: usize,
    pub map_size: u16,
    pub home: Cell,
    pub stock: [u32; 20],
    pub power: u32,
    pub worker_cap: u16,
    pub worker_count: u16,
    pub army_cap: u16,
    pub army_count: u16,
    pub army_level: u8,
    pub army_level_limit: u8,
    /// The production workers at work per category (0 smiths, 1 the Aria / Lenya producers,
    /// 2 the orcs' carpenters; the monument's production rule needs one of each category its
    /// unit's goods name, RTS-01-05): what the player's production tooltip shows.
    pub producers: [u8; 3],
    /// The seat's avatar lies dead (the post-mortem screen is up).
    pub avatar_dead: bool,
    pub plans: Vec<u8>,
    pub unit_plans: Vec<u16>,
    pub own: Vec<Unit>,
    pub buildings: Vec<Structure>,
    /// Hostile figures the seat sees now.
    pub enemies: Vec<Unit>,
    /// The cells of every live enemy player's figure when the knowledge mode is faithful (the
    /// engine's global influence layer, AI-01-17b); empty in fair mode. This is the one place
    /// the faithful view reads past the fog, and only the army's influence-peak goal uses it.
    pub presence: Vec<Cell>,
    /// The knowledge mode the view was built with.
    pub knowledge: Knowledge,
    /// Neutral, non-hostile figures in sight (prey, civilians).
    pub others: Vec<Unit>,
    pub explored_cells: usize,
    /// The rune board's hero slots that hold a rune and whose hero is not out (HERO-01).
    pub hero_runes: Vec<u8>,
    pub catalog: Option<Arc<RtsCatalog>>,
    /// The race's building roles, including roles inherited by copied building ids (AI-02-36).
    pub roles: BuildingRoles,
    pub memory: &'a Memory,
    pub(crate) sight: &'a SeatSight,
}

impl<'a> Observation<'a> {
    /// Build the seat's view through the world's [`AiWorld::observe`]: run its sight pass,
    /// refresh its memory with what it sees, and collect its own state.
    pub fn build<W: AiWorld>(
        world: &'a W,
        owner: u16,
        race: u8,
        home: Cell,
        sight: &'a mut SeatSight,
        memory: &'a mut Memory,
        knowledge: Knowledge,
    ) -> Observation<'a> {
        world.observe(owner, race, home, sight, memory, knowledge)
    }
    // ---- the queries a player's screen answers ----

    /// The terrain (sectors, heights, passability): open knowledge.
    pub fn grid(&self) -> &MapGrid {
        self.world.grid()
    }

    pub fn sees(&self, cell: Cell) -> bool {
        self.sight.sees(cell)
    }

    pub fn explored(&self, cell: Cell) -> bool {
        self.sight.explored(cell)
    }

    /// The placement preview (RTS-01-10): only on an explored cell, as the player's preview
    /// shows a site only where the map is uncovered.
    pub fn site_free(&self, kind: u8, cell: Cell) -> bool {
        self.explored(cell) && self.world.site_free(kind, cell)
    }

    /// What keeps a site from standing (the placement preview's red reason), for the notes.
    pub fn site_blocker(&self, kind: u8, cell: Cell) -> Option<&'static str> {
        self.world.site_blocker(kind, cell)
    }

    /// Whether the stock pays a building (the plan button's state).
    pub fn can_afford_building(&self, kind: u8) -> bool {
        self.world.can_afford_building(self.owner, kind)
    }

    /// Whether the plan's required building stands (the plan button is enabled but for goods).
    pub fn requirement_met(&self, kind: u8) -> bool {
        self.world.requirement_met(self.owner, kind)
    }

    /// The standing place in front of a known monument where the avatar claims it.
    pub fn claim_spot(&self, avatar: u16, object: u16) -> Option<Cell> {
        self.memory
            .monuments
            .contains_key(&object)
            .then(|| self.world.claim_spot(avatar, object))
            .flatten()
    }

    /// The avatar's or a hero's castable spells against a target now (the spell bar's state).
    pub fn spells_of(&self, caster: u16) -> Vec<SpellOption> {
        self.world.spells_of(caster)
    }

    /// Whether `caster` may cast `spell` on `target` now (mana, recharge, range: the spell
    /// bar's state); `target` must be the caster's own or in sight.
    pub fn can_cast(&self, caster: u16, spell: u16, target: u16) -> bool {
        let seen = self
            .world
            .figure_place(target)
            .is_some_and(|(owner, cell)| owner == self.owner || self.sees(cell));
        seen && self.world.can_cast(caster, spell, target)
    }

    /// The seat's own unit by index.
    pub fn own_unit(&self, index: u16) -> Option<&Unit> {
        self.own.iter().find(|u| u.index == index)
    }

    pub fn avatar(&self) -> Option<&Unit> {
        self.own.iter().find(|u| u.role == Role::Avatar)
    }

    pub fn workers(&self) -> impl Iterator<Item = &Unit> {
        self.own.iter().filter(|u| u.role == Role::Worker)
    }

    pub fn soldiers(&self) -> impl Iterator<Item = &Unit> {
        self.own
            .iter()
            .filter(|u| matches!(u.role, Role::Soldier | Role::Hero))
    }

    /// The seat's soldiers that **walk** - the one meaning of "soldier" every gate uses
    /// (AI-02-31/-33): the wave's pool, the scout, `MinimalHomePointCrew`, the tier gates and the
    /// small-army rule. [`Observation::soldiers`] also holds the bystanders (a tower's archer, a
    /// production worker at its bench) that the HUD would list but that cannot march.
    pub fn walking_soldiers(&self) -> impl Iterator<Item = &Unit> {
        self.soldiers().filter(|u| u.walks())
    }

    /// The seat's own monument of its race (the economy's centre), if it holds one.
    pub fn own_monuments(&self) -> impl Iterator<Item = &MonumentView> {
        self.memory
            .monuments
            .values()
            .filter(move |m| m.owner == self.owner)
    }

    pub fn has_building(&self, kind: u8) -> bool {
        self.buildings.iter().any(|b| b.kind == kind)
    }

    pub fn has_complete(&self, kind: u8) -> bool {
        self.buildings.iter().any(|b| b.kind == kind && b.complete)
    }

    pub fn distance(a: Cell, b: Cell) -> u16 {
        engine_distance(a, b)
    }

    /// The walk sector of a cell (open terrain knowledge).
    pub fn sector(&self, cell: Cell) -> u16 {
        self.world.grid().sector(cell)
    }

    /// The walk sector a figure at `cell` stands in: the cell's own when it is passable, else
    /// the nearest passable cell's within four rings (a monument or a building blocks its cell).
    pub fn sector_near(&self, cell: Cell) -> u16 {
        let grid = self.world.grid();
        if grid.passable(cell) {
            return grid.sector(cell);
        }
        for &(dx, dy) in sf_game::spells::spiral().iter().take(81) {
            let x = i32::from(cell.x) + i32::from(dx);
            let y = i32::from(cell.y) + i32::from(dy);
            if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) {
                let c = Cell::new(x, y);
                if grid.passable(c) {
                    return grid.sector(c);
                }
            }
        }
        grid.sector(cell)
    }

    /// The cell itself when a figure can stand on it, else the nearest such cell within four
    /// rings (a click on a monument or a building walks to its edge; a walk order to a blocked
    /// cell finds no way).
    pub fn walkable_near(&self, cell: Cell) -> Cell {
        let grid = self.world.grid();
        if grid.passable(cell) {
            return cell;
        }
        for &(dx, dy) in sf_game::spells::spiral().iter().take(81) {
            let x = i32::from(cell.x) + i32::from(dx);
            let y = i32::from(cell.y) + i32::from(dy);
            if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) {
                let c = Cell::new(x, y);
                if grid.passable(c) {
                    return c;
                }
            }
        }
        cell
    }

    /// The fraction of the map the seat has explored, in per mille.
    pub fn explored_permille(&self) -> u32 {
        let all = u64::from(self.map_size).pow(2).max(1);
        u32::try_from(self.explored_cells as u64 * 1000 / all).unwrap_or(1000)
    }
}

/// A spell the caster has, with what the AI needs to choose it.
#[derive(Clone, Copy, Debug)]
pub struct SpellOption {
    pub spell: u16,
    pub offensive: bool,
    pub heal: bool,
    pub range: u16,
    pub position: bool,
}
