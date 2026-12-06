// SPDX-License-Identifier: GPL-3.0-or-later
//! The aggro loop on the world: idle figures with a melee attack look for hostile figures in
//! range, choose by the hate weights, and keep attacking while the target lives
//! (`SF2-WORLD-AGGRO`). The rules of the weights are `hate.rs`; this file carries them on the
//! tick and marks what is the original's and what is **OpenForce's own**.

use std::collections::{BTreeMap, BTreeSet};

use crate::chain::{ChainKind, ChainTag, JobEvent, Phase};
use crate::grid::NODE_BLOCKED;
use crate::hate::{
    candidate_weight, distance_weight, CombatValues, Memory, Reach, Relation, Seeker, TargetKind,
    TeamGrid, Weigher,
};
use crate::job::JobResult;
use crate::world::{EntityClass, EntityId, World};

/// A figure scans every this many ticks (1 s): **OpenForce's own** period. The original's idle
/// chain runs one-second idle jobs (`SF2-RULES-C-JOBS`); that the figure's AI scans on each of
/// them was not read. Figures are spread over the period by their id.
pub const SCAN_PERIOD: u64 = 10;
/// How long a target that could not be reached stays out of a figure's candidates (**OpenForce's
/// own**: 10 s).
pub const BAN_TICKS: u64 = 100;
/// The spacing of the samples of the clear-line test, in world units (half a path node).
const LINE_STEP: f32 = 0.35;

/// The aggro state of a world: the team grid, the combat numbers, the auto-attack flags and what
/// each figure remembers of its targets.
#[derive(Debug, Clone)]
pub struct AggroState {
    grid: TeamGrid,
    values: CombatValues,
    enabled: bool,
    /// A script switched the combat system off (`SF2-SCRIPT-CMD-COMBATOFF`).
    combat_off: bool,
    auto: BTreeMap<u32, bool>,
    current: BTreeMap<u32, u32>,
    previous: BTreeMap<u32, u32>,
    banned: BTreeMap<(u32, u32), u64>,
}

impl AggroState {
    pub(crate) fn new(grid: TeamGrid) -> Self {
        Self {
            grid,
            values: CombatValues::shipped(),
            enabled: true,
            combat_off: false,
            auto: BTreeMap::new(),
            current: BTreeMap::new(),
            previous: BTreeMap::new(),
            banned: BTreeMap::new(),
        }
    }

    /// Everything that changes what a step does, as words for the state hash.
    pub(crate) fn words(&self) -> Vec<u64> {
        let mut out = vec![u64::from(self.enabled), u64::from(self.combat_off)];
        for (id, on) in &self.auto {
            out.extend([u64::from(*id), u64::from(*on)]);
        }
        for (id, target) in &self.current {
            out.extend([u64::from(*id), u64::from(*target)]);
        }
        for (id, target) in &self.previous {
            out.extend([u64::from(*id) | 1 << 40, u64::from(*target)]);
        }
        for ((id, target), until) in &self.banned {
            out.extend([u64::from(*id) | 1 << 41, u64::from(*target), *until]);
        }
        out
    }

    /// The grid's cells and the combat numbers that matter for a map's identity.
    pub(crate) fn grid_words(&self) -> impl Iterator<Item = u64> + '_ {
        self.grid
            .cells()
            .map(|((a, b), v)| u64::from(a) << 16 | u64::from(b) << 8 | u64::from(v))
    }
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl World {
    // ---- reading and setting ------------------------------------------------------------------

    /// The map's team aggro grid.
    #[must_use]
    pub fn team_grid(&self) -> &TeamGrid {
        &self.aggro.grid
    }

    /// Replace the team aggro grid (a script or a test changes the sides).
    pub fn set_team_grid(&mut self, grid: TeamGrid) {
        self.aggro.grid = grid;
    }

    /// What the figure `of` feels toward `toward`, from the two entities' teams. An entity with
    /// no team (an object, a portal, a figure of no team) has no relation: [`Relation::Neutral`].
    #[must_use]
    pub fn relation(&self, of: EntityId, toward: EntityId) -> Relation {
        let team = |id| self.entity(id).and_then(|e| e.team);
        match (team(of), team(toward)) {
            (Some(a), Some(b)) => self.aggro.grid.relation(a, b),
            _ => Relation::Neutral,
        }
    }

    /// Does `of` attack `toward` on sight?
    #[must_use]
    pub fn is_hostile(&self, of: EntityId, toward: EntityId) -> bool {
        self.relation(of, toward) == Relation::Hostile
    }

    /// The numbers of `aicombatvalues.xml` in force.
    #[must_use]
    pub fn combat_values(&self) -> &CombatValues {
        &self.aggro.values
    }

    /// Replace the combat numbers.
    pub fn set_combat_values(&mut self, values: CombatValues) {
        self.aggro.values = values;
    }

    /// Switch the whole aggro loop on or off (on at load).
    pub fn set_aggro_enabled(&mut self, enabled: bool) {
        self.aggro.enabled = enabled;
    }

    /// Switch the combat system off or on, as a cutscene does: off, no figure picks a target
    /// (`SF2-SCRIPT-CMD-COMBATOFF`).
    pub fn set_combat_off(&mut self, off: bool) {
        self.aggro.combat_off = off;
    }

    /// Is the combat system switched off?
    #[must_use]
    pub fn combat_off(&self) -> bool {
        self.aggro.combat_off
    }

    /// The per-figure auto-attack flag (on unless set off). For a figure of the human player it
    /// is OpenForce's auto-attack (SpellForce 2 has none); for any other figure it is the
    /// original's aggro AI, which the flag can hold back (a scripted figure that must stand).
    #[must_use]
    pub fn auto_attack(&self, id: EntityId) -> bool {
        self.aggro.auto.get(&id.0).copied().unwrap_or(true)
    }

    /// Set the figure's auto-attack flag.
    pub fn set_auto_attack(&mut self, id: EntityId, on: bool) {
        self.aggro.auto.insert(id.0, on);
    }

    /// Is the figure one the human player's units (owned by a player the roster links with the
    /// human slot)? These are the figures whose aggro is OpenForce's auto-attack.
    #[must_use]
    pub fn is_player_unit(&self, id: EntityId) -> bool {
        let humans = self.human_players();
        self.entity(id)
            .and_then(|e| e.owner.as_deref())
            .is_some_and(|owner| humans.contains(&owner))
    }

    /// Keep `target` out of the figure's candidates for `ticks` ticks (a target a walk could not
    /// reach is banned this way for [`BAN_TICKS`]).
    pub fn ban_target(&mut self, id: EntityId, target: EntityId, ticks: u64) {
        self.aggro
            .banned
            .insert((id.0, target.0), self.tick + ticks);
    }

    /// The figure's current aggro target, if it has one.
    #[must_use]
    pub fn aggro_target(&self, id: EntityId) -> Option<EntityId> {
        self.aggro.current.get(&id.0).map(|t| EntityId(*t))
    }

    // ---- the choice ---------------------------------------------------------------------------

    /// A clear straight line between two points over the node grid (the stand-in for the engine's
    /// direct-reach test, src: 0x008420D0 [decomp], whose body was not read): no sample along the
    /// segment stands on a blocked node.
    fn line_clear(&self, from: [f32; 2], to: [f32; 2]) -> bool {
        let length = distance(from, to);
        let steps = (length / LINE_STEP).ceil().max(1.0);
        let mut k = 0.0_f32;
        while k <= steps {
            let t = k / steps;
            let p = [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ];
            if let Some(node) = self.node_at(p) {
                if self.nodes.state(node.0, node.1) == Some(NODE_BLOCKED) {
                    return false;
                }
            }
            k += 1.0;
        }
        true
    }

    /// The best target for the figure now: among living, hostile, not banned figures with stats
    /// and - for a figure that is not the human player's - RTS buildings with health inside the
    /// search radius, the one with the greatest weight (the lowest id on a tie; a building counts
    /// half against a unit, `SF2-RULES-C-HATE`).
    /// `None` when there is none or the figure cannot attack.
    #[must_use]
    pub fn choose_target(&self, id: EntityId) -> Option<EntityId> {
        let me = self.entity(id)?;
        let team = me.team?;
        let attack = self.primary_attack(id)?;
        let from = self.xz(id)?;
        let values = &self.aggro.values;
        let range = Seeker::Unit.range(values);
        let who = Weigher {
            attack_kind: attack.kind,
            catapult: false,
            defensive: false,
        };
        let current = self.aggro.current.get(&id.0).copied();
        let previous = self.aggro.previous.get(&id.0).copied();
        // OpenForce's own auto-attack of the human's units leaves buildings to an order.
        let buildings = !self.is_player_unit(id);
        let mut best: Option<(f32, EntityId)> = None;
        for e in &self.entities {
            let kind = match e.class {
                EntityClass::Figure if e.stats.is_some() => TargetKind::Unit,
                EntityClass::Building if buildings && e.rts => TargetKind::Building,
                _ => continue,
            };
            if !e.alive || e.id == id {
                continue;
            }
            let Some(other) = e.team else { continue };
            if self.aggro.grid.relation(team, other) != Relation::Hostile {
                continue;
            }
            if self
                .aggro
                .banned
                .get(&(id.0, e.id.0))
                .is_some_and(|until| *until > self.tick)
            {
                continue;
            }
            let to = [e.position[0], e.position[2]];
            let mut d = distance(from, to);
            if kind == TargetKind::Building {
                // The distance to the building's edge, not to its middle.
                d = (d - crate::jobs::BUILDING_RADIUS).max(0.0);
            }
            if d > range || (kind == TargetKind::Building && self.building_health(e.id).is_none()) {
                continue;
            }
            let reach = if self.line_clear(from, to) {
                Reach::Direct {
                    in_range: self.in_attack_range(id, e.id),
                }
            } else {
                Reach::Indirect
            };
            let memory = Memory {
                is_current: current == Some(e.id.0),
                is_previous: previous == Some(e.id.0),
            };
            let weight = candidate_weight(values, who, distance_weight(d, reach), memory, kind, 0);
            if weight > 0.0 && best.is_none_or(|(w, _)| weight > w) {
                best = Some((weight, e.id));
            }
        }
        best.map(|(_, id)| id)
    }

    // ---- the tick -----------------------------------------------------------------------------

    /// A figure is idle when it is alive, not dying, and runs nothing but its idle chain.
    fn aggro_idle(&self, id: EntityId) -> bool {
        if !self.is_live_figure(id) {
            return false;
        }
        self.jobs.figures.get(&id.0).is_none_or(|fj| {
            fj.phase == Phase::Alive
                && fj.chains.len() == 1
                && fj.chains.first().is_some_and(|c| c.kind == ChainKind::Idle)
        })
    }

    /// Choose and order: the figure attacks the best target now, or keeps standing.
    fn aggro_decide(&mut self, id: EntityId) {
        if !self.aggro.enabled
            || self.aggro.combat_off
            || !self.auto_attack(id)
            || !self.aggro_idle(id)
            || self.primary_attack(id).is_none()
        {
            return;
        }
        let Some(target) = self.choose_target(id) else {
            return;
        };
        self.note_target(id, target);
        self.order_attack(id, target);
    }

    /// Remember `target` as the figure's current target; the one it had becomes the previous one
    /// (the evaluator's two id triples, `SF2-RULES-C-HATE`). An explicit `Attack` order counts.
    pub(crate) fn note_target(&mut self, id: EntityId, target: EntityId) {
        if self.aggro.current.get(&id.0) != Some(&target.0) {
            if let Some(old) = self.aggro.current.insert(id.0, target.0) {
                self.aggro.previous.insert(id.0, old);
            }
        }
    }

    /// `FigureHasHate{Tag}` (`CScriptConditionScriptTagHasHate`, Evaluate `0x00A0AC60
    /// [decomp]`): the engine walks the entities carrying the tag and asks each one's hate table
    /// whether an enemy hurt it (`0x0086F940` reads the first non-zero entry). This world keeps
    /// the target a figure chose or was given, not the damage table, so a remembered target is
    /// what "has hate" reads (`SF2-SCRIPT-CMD-HATE`).
    #[must_use]
    pub fn has_hate(&self, id: EntityId) -> bool {
        self.aggro.current.contains_key(&id.0) || self.aggro.previous.contains_key(&id.0)
    }

    /// `FigureHateClear{Tag}` (`CScriptActionClearAllHate`, Execute `0x00862670 [decomp]`, which
    /// empties the figure's hate table and tells its AI): the figure forgets every target and the
    /// fight or chase it is in ends. `false` for anything that is not a living figure.
    pub fn clear_hate(&mut self, id: EntityId) -> bool {
        if !self.is_live_figure(id) {
            return false;
        }
        self.aggro.current.remove(&id.0);
        self.aggro.previous.remove(&id.0);
        self.aggro.banned.retain(|(who, _), _| *who != id.0);
        self.order_stop(id);
        true
    }

    /// The aggro step, after the job machine ran: re-issue the attack of every figure whose
    /// melee chain ended in a blow (`ChainEnded` of the events since `from`), drop and ban the
    /// target of one that ended in a failure, then let the idle figures whose turn it is scan.
    pub(crate) fn step_aggro(&mut self, from: usize) {
        if !self.aggro.enabled {
            return;
        }
        let events: Vec<JobEvent> = self.jobs.events.get(from..).unwrap_or_default().to_vec();
        let mut redo: BTreeSet<u32> = BTreeSet::new();
        for event in &events {
            match event {
                JobEvent::ChainEnded {
                    entity,
                    chain: ChainTag::AttackMelee | ChainTag::AttackRanged,
                    result,
                    ai_code,
                    ..
                } => {
                    if *result == JobResult::Done {
                        redo.insert(entity.0);
                    } else if (3..=5).contains(ai_code) {
                        if let Some(target) = self.aggro.current.get(&entity.0).copied() {
                            self.aggro
                                .banned
                                .insert((entity.0, target), self.tick + BAN_TICKS);
                        }
                        redo.insert(entity.0);
                    }
                }
                JobEvent::Died { entity, .. } | JobEvent::Removed { entity, .. } => {
                    self.aggro.current.remove(&entity.0);
                    self.aggro.previous.remove(&entity.0);
                    redo.remove(&entity.0);
                }
                _ => {}
            }
        }
        for id in &redo {
            let id = EntityId(*id);
            // A person's unit sent at a building goes on hitting it until it falls: its
            // auto-attack never picks a building by itself.
            let ordered = self
                .aggro_target(id)
                .filter(|t| self.is_player_unit(id) && self.building_health(*t).is_some());
            match ordered {
                Some(building) if self.aggro_idle(id) => self.order_attack(id, building),
                _ => self.aggro_decide(id),
            }
        }
        let tick = self.tick;
        let scanners: Vec<EntityId> = self
            .entities
            .iter()
            .filter(|e| e.class == EntityClass::Figure && e.alive && e.team.is_some())
            .filter(|e| {
                (u64::from(e.id.0) + tick).is_multiple_of(SCAN_PERIOD) && !redo.contains(&e.id.0)
            })
            .map(|e| e.id)
            .collect();
        for id in scanners {
            self.aggro_decide(id);
        }
        self.aggro.banned.retain(|_, until| *until > tick);
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(AggroState {
    grid,
    values,
    enabled,
    combat_off,
    auto,
    current,
    previous,
    banned
});
