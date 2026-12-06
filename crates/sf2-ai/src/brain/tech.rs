// SPDX-License-Identifier: GPL-3.0-or-later
//! What may be built: the race tables, the database rows the planners read, the requirement
//! gate, the military branches and the branch walk (`SF2-AI-RACES`, `SF2-AI-BOOK`,
//! `SF2-AI-REQUIRE`, `SF2-AI-BRANCHES`, `SF2-AI-TECHWALK`).

use std::collections::{BTreeMap, BTreeSet};

use sf2_data::ai::{AiData, GroupTemplate, Roster};
use sf2_data::factions::Faction;
use sf2_data::layers::LayerStack;
use sf2_data::tables::{BuildingRts, RtsUnit};
use sf2_game::Rng;

/// The engine's per-race ids (`SF2-AI-RACES`): headquarters, worker, house and the goods
/// buildings for stone, silver and lenya (`None` where the race has none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Race {
    /// The engine's race code.
    pub code: u8,
    /// The faction whose roster the race trains from.
    pub faction: Faction,
    /// The faction string the 9008 rows carry.
    pub rows: &'static str,
    /// The headquarters building (`0x0071CBF0`).
    pub headquarters: u16,
    /// The worker unit (`0x0071E1F0`).
    pub worker: u32,
    /// The building that raises the population limit (`0x0071CB40`).
    pub house: u16,
    /// The building of each goods kind 1, 4 and 5 (`0x0071CCB0`, `0x0071CC50`, `0x0071CA40`).
    pub goods: [(u8, Option<u16>); 3],
}

#[allow(clippy::too_many_arguments)]
const fn race(
    code: u8,
    faction: Faction,
    rows: &'static str,
    headquarters: u16,
    worker: u32,
    house: u16,
    stone: Option<u16>,
    silver: Option<u16>,
    lenya: Option<u16>,
) -> Race {
    Race {
        code,
        faction,
        rows,
        headquarters,
        worker,
        house,
        goods: [(1, stone), (4, silver), (5, lenya)],
    }
}

/// The six races the engine's tables give a headquarters, a worker and a house. Race 7 (Demonic)
/// has a headquarters but no worker or house row in them and is left out.
pub const RACES: [Race; 6] = [
    race(
        1,
        Faction::Realm,
        "Realm",
        131,
        69,
        130,
        Some(115),
        Some(116),
        Some(118),
    ),
    race(
        2,
        Faction::Clan,
        "Clans",
        163,
        83,
        162,
        Some(149),
        Some(150),
        Some(152),
    ),
    race(
        3,
        Faction::Pact,
        "Pact",
        147,
        82,
        146,
        Some(133),
        Some(134),
        Some(136),
    ),
    race(
        5,
        Faction::Undead,
        "Undead",
        168,
        125,
        171,
        Some(166),
        Some(187),
        None,
    ),
    race(
        6,
        Faction::Beast,
        "Beast",
        177,
        126,
        179,
        Some(175),
        Some(188),
        None,
    ),
    race(
        8,
        Faction::Shaikan,
        "Shaikan",
        191,
        158,
        192,
        Some(193),
        Some(194),
        Some(195),
    ),
];

impl Race {
    /// The race a headquarters or a worker unit belongs to.
    #[must_use]
    pub fn of(headquarters: &[u16], workers: &[u32]) -> Option<Race> {
        RACES
            .iter()
            .find(|r| headquarters.contains(&r.headquarters))
            .or_else(|| RACES.iter().find(|r| workers.contains(&r.worker)))
            .copied()
    }

    /// The race's building for a goods kind.
    #[must_use]
    pub fn goods_building(&self, kind: u8) -> Option<u16> {
        self.goods
            .iter()
            .find(|(goods, _)| *goods == kind)
            .and_then(|(_, building)| *building)
    }
}

/// What a row needs before it may be ordered (`SF2-AI-REQUIRE`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Needs {
    /// Buildings; only the **first** is tested (`src: 0x007E1EA0 [decomp]`).
    pub buildings: Vec<u16>,
    /// Building upgrades; every one is tested.
    pub upgrades: Vec<u16>,
}

/// One upgrade of a building row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpgradeDef {
    /// The upgrade id.
    pub id: u16,
    /// The time in milliseconds.
    pub time_ms: u32,
    /// The cost list.
    pub costs: Vec<(u8, u16)>,
    /// What it needs.
    pub needs: Needs,
}

/// One building row as the planners read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildingDef {
    /// The building id.
    pub id: u16,
    /// The faction string of the row.
    pub faction: String,
    /// The footprint.
    pub footprint: (f32, f32),
    /// The cost list.
    pub costs: Vec<(u8, u16)>,
    /// What it needs.
    pub needs: Needs,
    /// The units it trains.
    pub trains: Vec<u32>,
    /// Its upgrades.
    pub upgrades: Vec<UpgradeDef>,
    /// Whether it is a defence tower.
    pub tower: bool,
}

/// One unit row as the planners read it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitDef {
    /// The unit id.
    pub id: u32,
    /// The population cost.
    pub pop: u8,
    /// The cost list.
    pub costs: Vec<(u8, u16)>,
    /// What it needs.
    pub needs: Needs,
}

/// Every row and AI file the construction side reads (`SF2-AI-BOOK`).
#[derive(Debug, Clone, Default)]
pub struct TechBook {
    /// 9008 rows by id.
    pub buildings: BTreeMap<u16, BuildingDef>,
    /// 9006 rows by id.
    pub units: BTreeMap<u32, UnitDef>,
    /// The faction rosters.
    pub rosters: Vec<Roster>,
    /// The buildings the AI never builds.
    pub blacklist: BTreeSet<u16>,
    /// The units of the `Airborn` category.
    pub airborne: BTreeSet<u32>,
    /// The units of the `Ranged` category.
    pub ranged: BTreeSet<u32>,
    /// The group templates of `AiGroups.xml`.
    pub groups: Vec<GroupTemplate>,
    /// Every category of `AiUnitCategories.xml` under the engine's name for it (the file spells
    /// `Catapult` in the plural, `SF2-AI-CATEGORIES`).
    pub categories: BTreeMap<String, BTreeSet<u32>>,
}

impl TechBook {
    /// Whether a unit is in a category.
    #[must_use]
    pub fn in_category(&self, name: &str, unit: u32) -> bool {
        self.categories.get(name).is_some_and(|u| u.contains(&unit))
    }

    /// Read the rows from a layer stack and the AI files of a mount.
    #[must_use]
    pub fn new(stack: &LayerStack, data: &AiData) -> Self {
        let mut book = Self {
            rosters: data.rosters.clone(),
            ..Self::default()
        };
        if let Some(list) = &data.blacklist {
            book.blacklist = list.ids.iter().copied().collect();
        }
        if let Some(groups) = &data.groups {
            book.groups = groups.templates.clone();
        }
        if let Some(categories) = &data.categories {
            for category in &categories.categories {
                let name = match category.name.as_str() {
                    "Catapults" => "Catapult",
                    other => other,
                };
                book.categories
                    .entry(name.to_owned())
                    .or_default()
                    .extend(category.units.iter().map(|id| u32::from(*id)));
            }
            for (name, into) in [
                ("Airborn", &mut book.airborne),
                ("Ranged", &mut book.ranged),
            ] {
                if let Some(category) = categories.get(name) {
                    into.extend(category.units.iter().map(|id| u32::from(*id)));
                }
            }
        }
        for resolved in stack.iter_chunk(9006) {
            let Some(unit) = RtsUnit::of(resolved.record) else {
                continue;
            };
            let Some(id) = unit.share().id() else {
                continue;
            };
            book.units.insert(
                id,
                UnitDef {
                    id,
                    pop: unit.pop_cost().unwrap_or(0),
                    costs: unit.costs(),
                    needs: Needs {
                        buildings: unit.building_ids(),
                        upgrades: unit.unit_upgrade_ids(),
                    },
                },
            );
        }
        for resolved in stack.iter_chunk(9008) {
            let Some(row) = BuildingRts::of(resolved.record) else {
                continue;
            };
            let share = row.share();
            let Some(id) = share.id() else { continue };
            let upgrades = row
                .upgrades()
                .iter()
                .filter_map(|entry| {
                    Some(UpgradeDef {
                        id: entry.upgrade_id()?,
                        time_ms: entry.build_time_ms().unwrap_or(0),
                        costs: entry.costs(),
                        needs: Needs {
                            buildings: entry.unknown_list(),
                            upgrades: entry.unknown_list_second(),
                        },
                    })
                })
                .collect();
            book.buildings.insert(
                id,
                BuildingDef {
                    id,
                    faction: share.faction().unwrap_or_default().to_owned(),
                    footprint: share.footprint().unwrap_or((0.0, 0.0)),
                    costs: row.costs(),
                    needs: Needs {
                        buildings: row.unknown_list(),
                        upgrades: row.unknown_list_second(),
                    },
                    trains: row.trained_units(),
                    upgrades,
                    tower: share.unknown_0x06().unwrap_or(0) > 0,
                },
            );
        }
        book
    }

    /// The roster of a faction.
    #[must_use]
    pub fn roster(&self, faction: Faction) -> Option<&Roster> {
        self.rosters.iter().find(|r| r.faction == faction)
    }

    /// The race's defence towers.
    pub fn towers<'a>(&'a self, race: &'a Race) -> impl Iterator<Item = &'a BuildingDef> + 'a {
        self.buildings
            .values()
            .filter(move |b| b.tower && b.faction == race.rows && !self.blacklist.contains(&b.id))
    }

    /// The race's military branches (`SF2-AI-BRANCHES`): one per headquarters upgrade that some
    /// building of the race requires. A branch holds that upgrade, the buildings that need it,
    /// the buildings that need those, and the buildings and upgrades the units of all of these
    /// need; the steps stand in an order in which each one's requirements come before it.
    /// Blacklisted buildings are left out.
    #[must_use]
    pub fn branches(&self, race: &Race) -> Vec<Vec<Step>> {
        let Some(hq) = self.buildings.get(&race.headquarters) else {
            return Vec::new();
        };
        let mut upgrades: Vec<u16> = hq.upgrades.iter().map(|u| u.id).collect();
        upgrades.sort_unstable();
        let mut branches = Vec::new();
        for upgrade in upgrades {
            let members = self.branch_members(race, upgrade);
            if !members.is_empty() {
                branches.push(self.ordered(race, upgrade, &members));
            }
        }
        branches
    }

    fn usable(&self, race: &Race, id: u16) -> bool {
        id != race.headquarters
            && !self.blacklist.contains(&id)
            && self.buildings.get(&id).is_some_and(|b| !b.tower)
    }

    /// The buildings behind a headquarters upgrade.
    fn branch_members(&self, race: &Race, upgrade: u16) -> BTreeSet<u16> {
        let mut members: BTreeSet<u16> = BTreeSet::new();
        loop {
            let next = self.buildings.values().find(|b| {
                !members.contains(&b.id)
                    && self.usable(race, b.id)
                    && (b.needs.upgrades.contains(&upgrade)
                        || b.needs
                            .buildings
                            .first()
                            .is_some_and(|first| members.contains(first)))
            });
            let Some(next) = next else { break };
            members.insert(next.id);
        }
        members
    }

    /// The branch's steps, with what its units need, in requirement order.
    fn ordered(&self, race: &Race, upgrade: u16, members: &BTreeSet<u16>) -> Vec<Step> {
        let mut buildings = members.clone();
        let mut wanted: BTreeSet<u16> = BTreeSet::new();
        let trained: Vec<&UnitDef> = members
            .iter()
            .filter_map(|id| self.buildings.get(id))
            .flat_map(|b| b.trains.iter())
            .filter_map(|unit| self.units.get(unit))
            .collect();
        for unit in trained {
            if let Some(first) = unit.needs.buildings.first() {
                if self.usable(race, *first) {
                    buildings.insert(*first);
                }
            }
            wanted.extend(unit.needs.upgrades.iter().copied());
        }
        let mut open: Vec<(Step, &Needs)> = Vec::new();
        for id in &buildings {
            if let Some(def) = self.buildings.get(id) {
                open.push((Step::Building(*id), &def.needs));
            }
        }
        for id in buildings.iter().chain([&race.headquarters]) {
            let Some(def) = self.buildings.get(id) else {
                continue;
            };
            for entry in &def.upgrades {
                if entry.id == upgrade || (*id != race.headquarters && wanted.contains(&entry.id)) {
                    open.push((
                        Step::Upgrade {
                            building: *id,
                            upgrade: entry.id,
                        },
                        &entry.needs,
                    ));
                }
            }
        }
        // The branch's own headquarters upgrade opens it.
        open.sort_by_key(
            |(step, _)| !matches!(step, Step::Upgrade { upgrade: u, .. } if *u == upgrade),
        );
        let mut kinds: BTreeSet<u16> = BTreeSet::from([race.headquarters]);
        let mut done: BTreeSet<u16> = BTreeSet::new();
        let mut chain = Vec::new();
        while !open.is_empty() {
            let found = open.iter().position(|(step, needs)| {
                needs_met(needs, &kinds, &done)
                    && match step {
                        Step::Upgrade { building, .. } => kinds.contains(building),
                        Step::Building(_) => true,
                    }
            });
            let Some(found) = found else { break };
            let (step, _) = open.remove(found);
            match step {
                Step::Building(id) => {
                    kinds.insert(id);
                }
                Step::Upgrade { upgrade, .. } => {
                    done.insert(upgrade);
                }
            }
            chain.push(step);
        }
        chain
    }
}
/// One step of a military branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Upgrade a finished building.
    Upgrade {
        /// The building row id.
        building: u16,
        /// The upgrade id.
        upgrade: u16,
    },
    /// Place a building.
    Building(u16),
}

/// The requirement gate (`src: 0x007E1EA0 [decomp]`): at least one of the listed building ids must
/// be a finished building, and every listed upgrade must be finished. The engine scans the whole
/// building list, keeps a hit, and tests the result once, after the list, so the list is "any of
/// these", not "the first". Every shipped unit row names one distinct id (the Titan repeats the
/// headquarter id once per level), where both readings coincide.
#[must_use]
pub fn needs_met(needs: &Needs, finished: &BTreeSet<u16>, upgrades: &BTreeSet<u16>) -> bool {
    (needs.buildings.is_empty() || needs.buildings.iter().any(|id| finished.contains(id)))
        && needs.upgrades.iter().all(|u| upgrades.contains(u))
}

/// One candidate of the branch walk: its id and what the engine notes beside it - 0 nothing, an
/// id it depends on, or -1 when that dependency is already excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    /// The candidate's id.
    pub id: u32,
    /// The noted id.
    pub note: i64,
}

/// The branch walk's inputs besides the candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkState {
    /// Parameter 3, the construction offensive percent.
    pub construction_offensive: u32,
    /// How many unit types the clan can train right now.
    pub trainable: usize,
    /// Clan flag 7.
    pub flag7: bool,
    /// Clan flag 9 or 10.
    pub flag9_or_10: bool,
}

/// The branch slots parameter 3 asks for (`src: 0x00A67C90 [decomp]`): three below 50, else four.
#[must_use]
pub fn branch_slots(construction_offensive: u32) -> usize {
    if construction_offensive < 50 {
        3
    } else {
        4
    }
}

/// The tier walk (`SF2-AI-TECHWALK`, `src: 0x00A67C90 [decomp]`): the next branch id, or `None`.
#[must_use]
pub fn next_branch(candidates: &[Candidate], state: &WalkState, rng: &mut Rng) -> Option<u32> {
    if state.trainable < branch_slots(state.construction_offensive) {
        return None;
    }
    let map: BTreeMap<u32, i64> = candidates.iter().map(|c| (c.id, c.note)).collect();
    // The pair's entry: the first key's, else the second's; `matches` also reads the note.
    let entry = |a: u32, b: u32| {
        map.get(&a)
            .map(|note| (a, *note))
            .or_else(|| map.get(&b).map(|note| (b, *note)))
    };
    let matches = |found: (u32, i64), id: u32| found.0 == id || found.1 == i64::from(id);
    if let Some(found) = entry(9, 10) {
        if found.1 == -1 {
            return Some(found.0);
        }
        let side = if state.construction_offensive < 51 {
            9
        } else {
            10
        };
        if matches(found, side) {
            return Some(side);
        }
    }
    if let Some(found) = entry(12, 11) {
        if found.1 == -1 {
            return Some(found.0);
        }
        let side = if rng.draw(100) < 51 { 11 } else { 12 };
        if matches(found, side) {
            return Some(side);
        }
    }
    if let Some(found) = entry(14, 13) {
        if found.1 == -1 {
            return Some(found.0);
        }
        let side = if state.flag7 { 14 } else { 13 };
        if matches(found, side) {
            return Some(side);
        }
    }
    if let Some(found) = entry(15, 16) {
        if found.1 == -1 {
            return Some(found.0);
        }
        let side = if state.flag9_or_10 { 16 } else { 15 };
        if matches(found, side) {
            return Some(side);
        }
    }
    if let Some(found) = entry(17, 18) {
        if found.1 == -1 {
            return Some(found.0);
        }
        let side = if rng.draw(100) < 81 { 17 } else { 18 };
        if matches(found, side) {
            return Some(side);
        }
    }
    None
}

// The save format's encoding (`SF2-SAVE-AI`).
sf2_game::codec::codec_struct!(Candidate { id, note });
