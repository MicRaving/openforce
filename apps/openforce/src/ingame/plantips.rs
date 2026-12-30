// SPDX-License-Identifier: GPL-3.0-or-later
//! The extended tooltip of a plan item (O3-4, **ours**, owner 2026-11-21): hovering a unit plan
//! or a building plan shows what the bottom portrait's mouse-over shows for the thing the plan
//! makes (the stats block of `sf_ui::hud::Hud::figure_stat_rows`), what it costs, which
//! buildings it needs and the unit's or building's own description, one entry a line in the rune
//! tooltip's style. The original **does** build a plan tooltip (the plan cell's hover runs
//! `0x009B26B0` -> the building `0x009CF5F0` / unit `0x009D8D40` builders, UI-01-333; the earlier
//! O3-4 "the original has none" was wrong): a building's is its name with the counts, what it
//! requires and its cost, a unit's its name, its cost and the buildings it needs. Those lines come
//! first, in that order; the stats block and the description under them stay ours (the owner's
//! O3-4 content). The command buttons of the monument and of a building (`0x009D93D0`,
//! `0x009CFDC0`, `0x009CFAF0`) are made of the same lines. The numbers and texts are the game
//! data's.

use super::*;
use sf_game::rts::plans::PlanTarget;
use sf_ui::tooltip::Fact;

/// The UI string of the cost line's label (chunk 2058).
const COST_LABEL: u16 = 0x127e;
/// The UI string of a building's requirement line: the building tooltip's grey `0x1978`
/// "Requires" (0x009CF5F0, UI-01-333).
const REQUIRES_LABEL: u16 = 0x1978;
/// The UI string of a unit's requirement line: the unit-plan tooltip's grey `0x1143` "Building"
/// (0x009D8D40, UI-01-333).
const UNIT_NEEDS_LABEL: u16 = 0x1143;
/// The UI string of the worker word (the HUD's worker button, 0x198E).
const WORKERS_LABEL: u16 = 0x198e;

/// The engine race of each swarm building type `0xC5..=0xCA` (`0x009CF5F0`'s six cases, passed to
/// `0x006A2890` GetSwarmSize: 0xC5 -> 6, 0xC6 -> 2, 0xC7 -> 3, 0xC8 -> 1, 0xC9 -> 5, 0xCA -> 4).
const SWARM_BUILDING_RACE: [(u8, u8); 6] = [
    (0xC5, 6),
    (0xC6, 2),
    (0xC7, 3),
    (0xC8, 1),
    (0xC9, 5),
    (0xCA, 4),
];

/// The names the plan tips print: building names (2029) and goods (2044).
#[derive(Clone, Debug, Default)]
pub struct PlanNames {
    pub buildings: BTreeMap<u8, String>,
    pub goods: BTreeMap<u8, String>,
}

/// Read the names of the buildings and goods of the install.
pub fn plan_names(db: &sf_data::Database, language: u8) -> PlanNames {
    let mut out = PlanNames::default();
    if let Some(t) = db.table(2029) {
        for r in t.iter() {
            if let (Some(id), Some(name)) = (
                r.u16("BuildingID"),
                r.u16("StringID").and_then(|s| db.text(s, language)),
            ) {
                out.buildings.entry(id.to_le_bytes()[0]).or_insert(name);
            }
        }
    }
    if let Some(t) = db.table(2044) {
        for r in t.iter() {
            if let (Some(id), Some(name)) = (
                r.u8("ID"),
                r.u16("StringID").and_then(|s| db.text(s, language)),
            ) {
                out.goods.entry(id).or_insert(name);
            }
        }
    }
    out
}

/// What a plan item makes, as numbers: read from the world's tables once.
#[derive(Clone, Debug)]
pub(super) struct PlanFacts {
    pub target: PlanTarget,
    /// The plan item's `ItemType1` (scroll or board entry, unit or building).
    pub kind: u8,
    /// The unit's level (0 for a building).
    pub level: u8,
    pub life: (i32, i32),
    /// The unit's mana (`None` for a building).
    pub mana: Option<(i32, i32)>,
    pub attacks: Vec<sf_ui::hud::AttackFacts>,
    /// A building's worker places.
    pub workers: u8,
    /// `(good, amount)`.
    pub cost: Vec<(u8, u16)>,
    /// The building kinds that must stand first.
    pub requires: Vec<u16>,
    /// A unit's race (the engine's or a mod's, as the world numbers it); 0 for a building.
    pub race: u8,
}

/// The kinds that make a race's `good` for its army (0x0096AC86): wood, stone, moonsilver and
/// iron (1, 2, 4, 7) come from the smiths - an orc's wood from the club makers -, aria and lenya
/// (0x12, 0x13) from the temples. `None`: the engine lists no building for it.
pub(super) fn goods_building(race: u8, good: u8) -> Option<u8> {
    match (good, race) {
        (1, 5) => Some(0x89),
        (1 | 2 | 4 | 7, 1..=6) => [0x4B, 0x35, 0x22, 0x53, 0x44, 0x60]
            .get(usize::from(race - 1))
            .copied(),
        (0x12 | 0x13, 1) => Some(0x11),
        (0x12 | 0x13, 3) => Some(0x24),
        (0x12 | 0x13, 5) => Some(0x46),
        (0x12 | 0x13, 6) => Some(0x64),
        _ => None,
    }
}

/// How far the player is with a building a unit needs (0x0096AC86's entry states 1..4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Need {
    /// None stands: the whole name is red.
    Missing,
    /// One is being built: a red `(under construction)` behind the name.
    Unfinished,
    /// One stands, but nobody works in it: a red `(Not in use)`.
    Idle,
    Met,
}

/// The facts of every plan item of the world's catalogue.
pub(super) fn plan_facts(world: &World) -> BTreeMap<u16, PlanFacts> {
    let mut out = BTreeMap::new();
    let Some(catalog) = world.rts.catalog.as_ref() else {
        return out;
    };
    for (item, plan) in &catalog.plans.items {
        let facts = match plan.target {
            PlanTarget::Building(kind) => catalog.buildings.get(&kind).map(|def| PlanFacts {
                target: plan.target,
                kind: plan.kind,
                level: 0,
                life: (i32::from(def.life), i32::from(def.life)),
                mana: None,
                attacks: Vec::new(),
                workers: def.max_workers,
                cost: def.cost.clone(),
                requires: (def.requires != 0)
                    .then_some(def.requires)
                    .into_iter()
                    .collect(),
                race: 0,
            }),
            PlanTarget::Unit(unit) => {
                // The race of the plan's item numbering -> the engine's race.
                let race = (1u8..=6)
                    .find(|r| {
                        catalog
                            .race_def(*r)
                            .is_some_and(|d| d.rune_race == plan.race)
                    })
                    .unwrap_or(1);
                let figure = world.army_unit_preview(unit, race).or_else(|| {
                    world
                        .units
                        .as_ref()
                        .and_then(|u| u.build_figure(unit, Default::default(), 0, 0))
                });
                figure.map(|f| {
                    let block = |id: AttributeId| {
                        let a = f.stats.get(id);
                        (a.current(), i32::from(a.max()))
                    };
                    let army = catalog.army.get(&unit);
                    PlanFacts {
                        target: plan.target,
                        kind: plan.kind,
                        level: f.level,
                        life: block(AttributeId::Life),
                        mana: Some(block(AttributeId::Mana)),
                        attacks: attacks_of(world, &f),
                        workers: 0,
                        cost: army.map(|a| a.cost.clone()).unwrap_or_default(),
                        requires: army.map(|a| a.requires.clone()).unwrap_or_default(),
                        race,
                    }
                })
            }
        };
        if let Some(facts) = facts {
            out.insert(*item, facts);
        }
    }
    out
}

impl GameUi {
    /// The names the plan tips print.
    pub fn set_plan_names(&mut self, names: PlanNames) {
        // The names print in the plan tips of the window's pages: the windows' rectangle (O5-43).
        self.plan_names = names;
        self.touch_windows();
    }

    /// Read the plan items' numbers from the world, once (the tables do not change in a game).
    pub(super) fn ensure_plan_facts(&mut self, world: &World) {
        if self.plan_facts.is_none() && world.rts.catalog.is_some() {
            self.plan_facts = Some(plan_facts(world));
        }
    }

    /// A building's name with the player's counts (0x009CF5F0 through 0x00967F8E): `(<n>)` when
    /// every building of the type is complete, else `(<done>+<unfinished>)`, nothing without one;
    /// a swarm building that stands also says the live swarm of its race over the cap 10
    /// (0x006A2890).
    pub(super) fn counted_building(&self, world: &World, player: u16, kind: u8) -> String {
        let mut name = self
            .plan_names
            .buildings
            .get(&kind)
            .cloned()
            .unwrap_or_default();
        let total = world.count_player_buildings(player, kind, false);
        let done = world.count_player_buildings(player, kind, true);
        if total != 0 {
            if done == total {
                name.push_str(&format!(" ({done})"));
            } else {
                name.push_str(&format!(" ({done}+{})", total - done));
            }
            if let Some((_, race)) = SWARM_BUILDING_RACE.iter().find(|(k, _)| *k == kind) {
                name.push_str(&format!(" ({}/10)", world.live_swarm(player, *race)));
            }
        }
        name
    }

    /// The cost line (0x009DA9B0 / 0x009DAB40 / 0x009DACC0): `<good> <amount>` each, an amount
    /// the player's `side` cannot pay red. `None` for a free thing.
    pub(super) fn cost_fact(
        &self,
        world: &World,
        player: u16,
        side: usize,
        cost: &[(u8, u16)],
    ) -> Option<Fact> {
        let stock = world.rts.stocks.get(player);
        let runs: Vec<(String, bool)> = cost
            .iter()
            .enumerate()
            .map(|(i, (good, n))| {
                let word = self.plan_names.goods.get(good).cloned().unwrap_or_default();
                let comma = if i + 1 == cost.len() { "" } else { ", " };
                (
                    format!("{word} {n}{comma}"),
                    stock.amount(side, *good) < u32::from(*n),
                )
            })
            .collect();
        (!runs.is_empty()).then(|| Fact::grey_runs(format!("{}:", self.ui_word(COST_LABEL)), runs))
    }

    /// The line of the one building the building `kind` needs first (0x009CF5F0): its name, red
    /// until one stands complete (0x006D8010 asks for `kind`, not for the needed one).
    pub(super) fn requires_fact(&self, world: &World, player: u16, kind: u8) -> Option<Fact> {
        let def = world.rts.catalog.as_ref()?.buildings.get(&kind)?;
        let needed = u8::try_from(def.requires).ok().filter(|b| *b != 0)?;
        let name = self.plan_names.buildings.get(&needed)?.clone();
        let met = world.building_requirement_met(player, kind);
        Some(Fact::grey_runs(
            format!("{}:", self.ui_word(REQUIRES_LABEL)),
            vec![(name, !met)],
        ))
    }

    /// The line of the buildings a unit needs (0x0096AC86, printed by 0x009DA2B0): the makers of
    /// its goods in the order of the cost, then the buildings of its own row.
    pub(super) fn unit_buildings_fact(
        &self,
        world: &World,
        player: u16,
        race: u8,
        cost: &[(u8, u16)],
        requires: &[u16],
    ) -> Option<Fact> {
        let state = |kind: u8, worked: bool| {
            let mut best = Need::Missing;
            for r in world.rts.records.values() {
                if r.owner == player && r.kind == kind {
                    best = best.max(if !r.is_complete() {
                        Need::Unfinished
                    } else if worked && r.workers == 0 {
                        Need::Idle
                    } else {
                        Need::Met
                    });
                }
            }
            // The developer switch waives a requirement here as it does for the build itself.
            if best != Need::Met && world.rts.dev_ignore_requirements.contains(&player) {
                Need::Met
            } else {
                best
            }
        };
        let mut needs: Vec<(u8, Need)> = Vec::new();
        for (good, _) in cost.iter().take(4) {
            let Some(engine) = goods_building(world.engine_race(race), *good) else {
                continue;
            };
            // A mod race's own building of that role (RACE-NEW), else the engine's kind.
            let kind = if world.engine_race(race) == race {
                engine
            } else {
                world
                    .rts
                    .catalog
                    .as_ref()
                    .and_then(|c| {
                        c.buildings
                            .iter()
                            .find(|(k, d)| d.race == race && world.engine_building(**k) == engine)
                            .map(|(k, _)| *k)
                    })
                    .unwrap_or(engine)
            };
            if needs.iter().all(|(k, _)| *k != kind) {
                needs.push((kind, state(kind, true)));
            }
        }
        for kind in requires.iter().filter_map(|b| u8::try_from(*b).ok()) {
            if needs.iter().all(|(k, _)| *k != kind) {
                needs.push((kind, state(kind, false)));
            }
        }
        let mut runs: Vec<(String, bool)> = Vec::new();
        for (i, (kind, need)) in needs.iter().enumerate() {
            let name = self
                .plan_names
                .buildings
                .get(kind)
                .cloned()
                .unwrap_or_default();
            let comma = if i + 1 == needs.len() { "" } else { ", " };
            match need {
                Need::Missing => runs.push((format!("{name}{comma}"), true)),
                Need::Met => runs.push((format!("{name}{comma}"), false)),
                Need::Unfinished | Need::Idle => {
                    let word = self.ui_word(if *need == Need::Idle { 0x127f } else { 0x195b });
                    runs.push((format!("{name} "), false));
                    runs.push((format!("({word}){comma}"), true));
                }
            }
        }
        (!runs.is_empty())
            .then(|| Fact::grey_runs(format!("{}:", self.ui_word(UNIT_NEEDS_LABEL)), runs))
    }

    /// The extra hint under the worker command (ours, HINTS-01): the wait, then why it grows.
    fn worker_wait_facts(&self) -> Vec<Fact> {
        use sf_game::rts::hints::WorkerWait;
        use sf_ui::extra_hints as words;
        use sf_ui::own_text::{tr, tr_with};
        let Some(wait) = self.worker_wait else {
            return Vec::new();
        };
        // The rune-power sentence explains a time; it is never shown without one (Unknown: a
        // unit or hero in front, or the worker cap reached).
        let Some(time) = (match wait {
            WorkerWait::Running(s) => Some(tr_with(words::NEXT_WORKER, &s.to_string())),
            WorkerWait::New(s) => Some(tr_with(words::NEW_WORKER, &s.to_string())),
            WorkerWait::Unknown => None,
        }) else {
            return Vec::new();
        };
        vec![Fact::grey(time, ""), Fact::grey(tr(words::RUNE_POWER), "")]
    }

    /// The title, the level behind it and the lines of a command button's tooltip as the original
    /// builds them: a building's (0x009CF5F0), a unit's production (0x009D93D0: name, cost,
    /// buildings, then how many warriors the player may have and has), a worker's (0x009CFDC0:
    /// name and level, the same two counts for workers) and an upgrade's (0x009CFAF0: name with
    /// its state, cost). `None` for the buttons those builders do not serve.
    pub(super) fn command_facts(
        &self,
        world: &World,
        hero: u16,
        button: &sf_ui::rtspanel::RtsButton,
    ) -> Option<(String, String, Vec<Fact>)> {
        use sf_game::rts::goods::side_of_race;
        use sf_ui::rtspanel::RtsAction;
        let player = world.figure(hero)?.owner;
        let catalog = world.rts.catalog.as_ref()?;
        let count = |id: u16, n: u16| Fact::grey(format!("{}:", self.ui_word(id)), n.to_string());
        let panel = self.rts_view.monument.as_ref();
        match button.action {
            RtsAction::Place(kind) => {
                let def = catalog.buildings.get(&kind)?;
                let facts = self
                    .requires_fact(world, player, kind)
                    .into_iter()
                    .chain(self.cost_fact(world, player, side_of_race(def.race), &def.cost))
                    .collect();
                Some((
                    self.counted_building(world, player, kind),
                    String::new(),
                    facts,
                ))
            }
            RtsAction::QueueUnit(unit) => {
                let def = catalog.army.get(&unit)?;
                let race = self
                    .plan_facts
                    .as_ref()
                    .and_then(|p| {
                        p.values()
                            .find(|f| f.target == PlanTarget::Unit(unit))
                            .map(|f| f.race)
                    })
                    .filter(|r| *r != 0)
                    .or_else(|| panel?.race)?;
                let mut facts: Vec<Fact> = self
                    .cost_fact(world, player, side_of_race(race), &def.cost)
                    .into_iter()
                    .chain(self.unit_buildings_fact(world, player, race, &def.cost, &def.requires))
                    .collect();
                if let Some((have, cap)) = panel.and_then(|p| p.army) {
                    facts.push(count(0x19b6, cap));
                    facts.push(count(0x1280, have));
                }
                Some((self.unit_name(unit)?.to_string(), String::new(), facts))
            }
            RtsAction::QueueWorker => {
                let panel = panel?;
                // The worker's figure template comes from the player's rune board for the
                // monument's game race, as the production itself resolves it (RTS-01-05,
                // `monument.rune_creature`); the art race in `panel.race` names the copied-from
                // race for a copied faction. The board's item first, the race's lowest-level
                // worker rune without a board.
                let race = panel.monument_race.or(panel.race)?;
                let board_item = world.worker_item(player, race);
                let creo = board_item
                    .and_then(|item| {
                        world
                            .heroes
                            .catalog
                            .as_ref()
                            .and_then(|c| c.item(item))
                            .map(|i| i.creo)
                    })
                    .filter(|c| *c != 0)
                    .unwrap_or_else(|| catalog.worker_creature(race));
                let runes = self.rune_catalog.as_ref()?;
                // The name is the board item's (0x00624B90 asks the board, and the tooltip
                // 0x009CFDC0 names what it holds). Without a board entry the worker rune item
                // of the race: its board form when one exists (2013; the shipped races' carry
                // the worker's own name), else the rune itself — never the copied-from race's.
                let item = board_item
                    .filter(|i| runes.items.contains_key(i))
                    .or_else(|| {
                        runes
                            .items
                            .values()
                            .find(|r| r.creo == creo && r.kind == sf_game::heroes::item_type::BOARD)
                            .map(|r| r.id)
                    })
                    .or_else(|| {
                        runes
                            .items
                            .values()
                            .find(|r| r.creo == creo && r.kind == sf_game::heroes::item_type::RUNE)
                            .map(|r| r.id)
                    })?;
                let level = runes.creatures.get(&creo)?.level;
                let mut facts = Vec::new();
                if let Some((have, cap)) = panel.civilians {
                    facts.push(count(0x19b5, cap));
                    facts.push(count(0x1280, have));
                }
                facts.extend(self.worker_wait_facts());
                Some((
                    format!("{} {}:", self.item_name(item), self.ui_word(0x1149)),
                    level.to_string(),
                    facts,
                ))
            }
            RtsAction::Upgrade { building, upgrade } => {
                let def = catalog.upgrades.get(&upgrade)?;
                let state = if world
                    .rts
                    .upgrading
                    .get(&building)
                    .is_some_and(|u| u.upgrade == upgrade)
                {
                    Some(0x1b1a)
                } else if world.has_upgrade(player, upgrade) {
                    Some(0x1b19)
                } else if world.holds_upgrade(player, upgrade) {
                    Some(0x1b18)
                } else {
                    None
                };
                let title = match state {
                    Some(id) => format!("{} ({})", button.tip, self.ui_word(id)),
                    None => button.tip.clone(),
                };
                let race = world.rts.records.get(&building).map_or(1, |r| r.race);
                let facts = self
                    .cost_fact(world, player, side_of_race(race), &def.cost)
                    .into_iter()
                    .collect();
                Some((title, String::new(), facts))
            }
            _ => None,
        }
    }

    /// The tooltip of a plan item (backpack, plan board, merchant, loot): the name with the
    /// player's counts; the original's lines (a building: what it requires, its cost; a unit: its
    /// cost, the buildings it needs); then ours, for a unit its level and the bottom portrait's
    /// stats block, for a building its life and workers, and the unit's or building's description and the plan page's own text in green. `None` for an item that is
    /// no plan, or before the world has been read.
    ///
    /// The count line, the swarm line and the met/unmet colours are read from `world` for
    /// `hero`'s player when the tip is shown (the original's `0x009CF5F0` / `0x009D8D40`); the
    /// static facts stay the cached ones.
    pub fn plan_tip(&self, world: &World, hero: u16, item: u16) -> Option<sf_ui::Tip> {
        let facts = self.plan_facts.as_ref()?.get(&item)?;
        let player = world.figure(hero).map_or(1, |f| f.owner);
        let side = Self::resource_side(world, hero);
        let label = |id: u16| format!("{}:", self.ui_word(id));
        let cost = self.cost_fact(world, player, side, &facts.cost);
        let (name, description, rows) = match facts.target {
            PlanTarget::Unit(unit) => {
                let name = self.unit_name(unit).unwrap_or_default().to_string();
                let state = HudState {
                    life: facts.life,
                    mana: facts.mana.unwrap_or_default(),
                    name: name.clone(),
                    level: facts.level,
                    attacks: facts.attacks.clone(),
                    ..HudState::default()
                };
                let needs = self.unit_buildings_fact(
                    world,
                    player,
                    facts.race,
                    &facts.cost,
                    &facts.requires,
                );
                let stats = self.hud.figure_stat_rows(&state);
                let rows = cost
                    .into_iter()
                    .chain(needs)
                    .chain(stats.into_iter().map(|(l, v)| Fact::gold(l, v)))
                    .collect::<Vec<_>>();
                (name, sf_ui::tipdata::unit_ext(unit), rows)
            }
            PlanTarget::Building(kind) => {
                let name = self.counted_building(world, player, kind);
                let mut rows: Vec<Fact> = self
                    .requires_fact(world, player, kind)
                    .into_iter()
                    .chain(cost)
                    .collect();
                rows.push(Fact::gold(label(0x1137), facts.life.1.to_string()));
                if facts.workers > 0 {
                    rows.push(Fact::gold(label(WORKERS_LABEL), facts.workers.to_string()));
                }
                (name, sf_ui::tipdata::building_ext(u16::from(kind)), rows)
            }
        };
        let text = |id: Option<u16>| {
            id.and_then(|id| self.ext_text(id))
                .map(|(_, body)| body)
                .filter(|b| !b.is_empty())
        };
        // The general plan text: a scroll says where it goes (chunk 2059: 0x3D a unit plan, 0x2F
        // a building plan), a board entry what it lets the player do (0x33 summon the unit at a
        // monument, 0x31 construct the building). Ours: the original's plan cell says 0x3D / 0x2F /
        // 0x30 by the cell's state only (UI-01-135).
        use sf_game::rts::plans::item_kind;
        let page = text(match facts.kind {
            item_kind::UNIT_SCROLL => Some(0x3d),
            item_kind::BUILDING_SCROLL => Some(0x2f),
            item_kind::UNIT_BOARD => Some(0x33),
            _ => Some(0x31),
        });
        let body = [text(description), page]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        let (title, head) = if facts.level > 0 {
            (format!("{name} {}", label(0x1149)), facts.level.to_string())
        } else {
            (name, String::new())
        };
        Some(sf_ui::Tip::new(title, body).with_facts(head, rows))
    }
}
