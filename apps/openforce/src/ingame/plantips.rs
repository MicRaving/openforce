// SPDX-License-Identifier: GPL-3.0-or-later
//! The extended tooltip of a plan item (O3-4, **ours**, owner 2026-11-21): hovering a unit plan
//! or a building plan shows what the bottom portrait's mouse-over shows for the thing the plan
//! makes (the stats block of `sf_ui::hud::Hud::figure_stat_rows`), what it costs, which
//! buildings it needs and the unit's or building's own description, one entry a line in the rune
//! tooltip's style. The original has no such tooltip (its item cell sets only the hint and the
//! page's text, UI-01-135); the content is the game data's.

use super::*;
use sf_game::rts::plans::PlanTarget;
use sf_ui::tooltip::Fact;

/// The UI string of the cost line's label (chunk 2058).
const COST_LABEL: u16 = 0x127e;
/// The UI string of the requirement line's label: the original's grey `0x11b1` row of the
/// unit and building tooltip builders (0x009D5B90, 0x009D9090).
const REQUIRES_LABEL: u16 = 0x11b1;
/// The UI string of the worker word (the HUD's worker button, 0x198E).
const WORKERS_LABEL: u16 = 0x198e;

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

    /// The tooltip of a plan item (backpack, plan board, merchant, loot): the name; for a unit
    /// its level and the bottom portrait's stats block, for a building its life and workers;
    /// what it costs; the buildings it needs; then the unit's or building's description and the
    /// plan page's own text in green. `None` for an item that is no plan, or before the world
    /// has been read.
    pub fn plan_tip(&self, item: u16) -> Option<sf_ui::Tip> {
        let facts = self.plan_facts.as_ref()?.get(&item)?;
        let label = |id: u16| format!("{}:", self.ui_word(id));
        let plain = |label: String, value: String| Fact {
            label,
            value,
            grey: false,
        };
        let (name, description, mut rows) = match facts.target {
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
                let rows = self
                    .hud
                    .figure_stat_rows(&state)
                    .into_iter()
                    .map(|(l, v)| plain(l, v))
                    .collect::<Vec<_>>();
                (name, sf_ui::tipdata::unit_ext(unit), rows)
            }
            PlanTarget::Building(kind) => {
                let name = self
                    .plan_names
                    .buildings
                    .get(&kind)
                    .cloned()
                    .unwrap_or_default();
                let mut rows = vec![plain(label(0x1137), facts.life.1.to_string())];
                if facts.workers > 0 {
                    rows.push(plain(label(WORKERS_LABEL), facts.workers.to_string()));
                }
                (name, sf_ui::tipdata::building_ext(u16::from(kind)), rows)
            }
        };
        if !facts.cost.is_empty() {
            let cost = facts
                .cost
                .iter()
                .map(|(good, n)| {
                    let word = self.plan_names.goods.get(good).cloned().unwrap_or_default();
                    format!("{n} {word}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            rows.push(plain(label(COST_LABEL), cost));
        }
        if !facts.requires.is_empty() {
            let needs = facts
                .requires
                .iter()
                .map(|b| {
                    u8::try_from(*b)
                        .ok()
                        .and_then(|b| self.plan_names.buildings.get(&b).cloned())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(", ");
            rows.push(Fact {
                label: label(REQUIRES_LABEL),
                value: needs,
                grey: true,
            });
        }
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
