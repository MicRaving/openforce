// SPDX-License-Identifier: GPL-3.0-or-later
//! Mod-owned spell jobs (`docs/spec/SFSF-COMPAT.md` B, stage 1).
//!
//! The Spellforce Spell Framework's core capability is that **a mod owns a spell line's
//! behaviour**: it registers a line, and from then on the line's slots run the mod's handlers —
//! a type handler once when the slot enters the table, an effect handler every pass, an end
//! handler when the slot is released. This module is the sim side of that: a registry that maps
//! a registered line to a **mod job** (a job id above every vanilla one), and three hook points
//! in the spell table's lifecycle where the registered handler is asked.
//!
//! The model follows `EVENTS-01` §4 with one widening: a mod job *replaces* the job's body, so
//! its handler runs where the engine's family handler would, synchronously inside
//! `World::step`, and returns effects ([`SlotEffects`], [`ModAction`]) that this side applies in
//! a fixed order. Reads see the state at the start of the call (the [`SlotView`] snapshot);
//! writes land after it. Nothing here draws from a sim RNG stream, reads a clock, or allocates
//! from unbounded input: a job id is assigned in registration order, and the handlers run in it.
//!
//! Registrations are not saved (they are code; `EVENTS-01` §4.6): on load the mods' scripts run
//! again and register in the same order. A slot's mod scratch lives in its `SpellSlot::xdata`
//! (the engine's per-slot `SpellDataKey` words), which the spell table already saves.

use std::collections::BTreeMap;

use super::SpellSlot;
use crate::figure::Cell;
use crate::spells::{Blow, SpellTarget};
use crate::World;

/// The first mod-owned job id. The engine's spell jobs (SPELL-01-09) are 1..=166; SFSF's
/// "free custom job slots" start at 0xa6 in the retail table, which our own table reaches, so
/// mod jobs live a safe distance above every id the vanilla switch can produce.
pub const MOD_JOB_BASE: u16 = 0x100;

/// The first mod-owned spell-data key. The engine's keys this sim models are all below 0x40
/// ([`super::key`]); a mod scratch key is `MOD_KEY_BASE + n`, `n` in `0..64`, and the two
/// families never meet.
pub const MOD_KEY_BASE: u8 = 0x80;

/// The most scratch keys one slot may carry (bounded before the map grows).
pub const MAX_XDATA_KEYS: usize = 64;

/// One registered line: what `Spells.Register(line, ...)` claimed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModJob {
    /// The job the line runs: its own mod job (>= [`MOD_JOB_BASE`], in registration order) or
    /// the vanilla job it borrows ([`Self::vanilla_job`]).
    pub job: u16,
    /// The spell line the mod registered.
    pub line: u16,
    /// The registering mod's id (load order decides the assignment order).
    pub mod_id: String,
    /// The line had a vanilla handler (`spell_job(line) != 0`), so this registration is a
    /// replacement of base-game behaviour — the mod list / `ConflictReport` shows it.
    pub replaces_vanilla: bool,
    /// The vanilla job the line borrows instead of running its own handler (SFSF's type handler
    /// that writes an existing `spell_job`, `docs/spec/SPELL-01-41`). `None`: a mod job.
    pub vanilla_job: Option<u16>,
}

/// The registry: which line a mod claimed, which job it runs, and the host's hook.
pub struct ModJobs {
    claims: BTreeMap<u16, u16>,
    /// The registrations, keyed by line (two lines may share a borrowed vanilla job, so the job
    /// is not a key).
    jobs: BTreeMap<u16, ModJob>,
    /// The lines in registration order (the mod list's order; a borrowed job id does not grow).
    order: Vec<u16>,
    next: u16,
    /// The job handlers (the script layer's implementation). `None`: no host — every point
    /// answers "no change", exactly the no-mod behaviour.
    pub(crate) hook: Option<Box<dyn ModJobHook>>,
    /// Slots whose end handler is running: the end handler's own effects may release spells
    /// (a blow kills the target, its spells end), and a release of the slot already ending
    /// must not run its end handler again.
    ending: std::collections::BTreeSet<u16>,
}

// A derive cannot stand in: the hook is a boxed trait object, which has no Default.
#[allow(clippy::derivable_impls)]
impl Default for ModJobs {
    fn default() -> Self {
        ModJobs {
            claims: BTreeMap::new(),
            jobs: BTreeMap::new(),
            order: Vec::new(),
            next: 0,
            hook: None,
            ending: std::collections::BTreeSet::new(),
        }
    }
}
impl crate::sync::SyncHash for ModJobs {
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let ModJobs {
            claims,
            jobs,
            // Registration order only orders the mod list; registrations are code, not save
            // data (`docs/spec/EVENTS-01.md` 4.6), so the same mods register in the same order
            // on both peers. It is not world state: hashing it changed the no-mod world hash
            // (the free-game pin) without a state change.
            order: _order,
            next,
            // The host's handler object: outside the world.
            hook: _hook,
            ending,
        } = self;
        h.debug(claims);
        h.debug(jobs);
        h.u16(*next);
        h.debug(ending);
    }
}

impl ModJobs {
    /// Install the host's hook (once per platform load, like `ScriptEvents::install`).
    pub fn install(&mut self, hook: Option<Box<dyn ModJobHook>>) {
        self.hook = hook;
    }

    /// Whether a host hook is installed.
    pub fn has_hook(&self) -> bool {
        self.hook.is_some()
    }
}

impl ModJobs {
    /// Claim `line` for `mod_id` and return the job it runs. A line is claimed once: a second
    /// registration of the same line (another mod, or the same one loading twice) returns the
    /// job the first claimant got — load order decided it.
    ///
    /// `vanilla_job` borrows an existing job for the line instead of giving it a job of its own
    /// (SFSF's type handler writing the slot's `spell_job`; SPELL-01-41). The line's slots then
    /// run the vanilla body, which reads the row of whichever spell was cast — so a mod's own
    /// rows carry the progression.
    pub fn register(
        &mut self,
        line: u16,
        mod_id: &str,
        replaces_vanilla: bool,
        vanilla_job: Option<u16>,
    ) -> u16 {
        if let Some(job) = self.claims.get(&line) {
            return *job;
        }
        let job = match vanilla_job {
            Some(job) => job,
            None => {
                let job = MOD_JOB_BASE.saturating_add(self.next);
                self.next = self.next.saturating_add(1);
                job
            }
        };
        self.claims.insert(line, job);
        self.order.push(line);
        self.jobs.insert(
            line,
            ModJob {
                job,
                line,
                mod_id: mod_id.to_string(),
                replaces_vanilla,
                vanilla_job,
            },
        );
        job
    }

    /// The job of `line`: what a mod registered for it, the vanilla one otherwise.
    pub fn job_of(&self, line: u16, vanilla: u16) -> u16 {
        self.claims.get(&line).copied().unwrap_or(vanilla)
    }

    /// Whether `job` is a mod job.
    pub fn is_mod(job: u16) -> bool {
        job >= MOD_JOB_BASE
    }

    /// The registration of `line`.
    pub fn registration(&self, line: u16) -> Option<&ModJob> {
        self.jobs.get(&line)
    }

    /// Every registration, in registration order — the mod list's spell rows.
    pub fn registrations(&self) -> impl Iterator<Item = &ModJob> {
        self.order.iter().filter_map(|line| self.jobs.get(line))
    }

    /// The registered lines and the job each runs.
    pub fn claims(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        self.claims.iter().map(|(line, job)| (*line, *job))
    }

    pub fn is_empty(&self) -> bool {
        self.claims.is_empty()
    }

    /// Forget every registration (a fresh platform load re-registers in the same order).
    pub fn reset(&mut self) {
        self.claims.clear();
        self.jobs.clear();
        self.order.clear();
        self.next = 0;
        self.ending.clear();
    }
}

/// A slot as a job handler sees it: the snapshot at the start of the call. Writes do not
/// appear in it — the handler's own writes come back in the [`SlotEffects`] and are applied
/// after the call, in order.
#[derive(Clone, Debug)]
pub struct SlotView {
    /// The slot's index in the spell table.
    pub index: u16,
    /// The slot (spell, line, job, source, target, xdata at call time).
    pub slot: SpellSlot,
    /// The sim tick the call happens in.
    pub tick: u64,
}

impl SlotView {
    /// A scratch key's value at call time (0 when never written).
    pub fn x(&self, n: u8) -> u32 {
        self.slot.get(MOD_KEY_BASE.wrapping_add(n))
    }

    /// The slot's source figure (0 when the spell's source is a position).
    pub fn caster(&self) -> u16 {
        self.slot.source.figure_index().unwrap_or(0)
    }

    /// The slot's target figure (0 when the spell's target is a position).
    pub fn target(&self) -> u16 {
        self.slot.target.figure_index().unwrap_or(0)
    }
}

/// One action a handler asked for. The sim applies each one through its own rule (the same
/// function the engine's handler would run), in the order the handler queued them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModAction {
    /// Toolbox dealDamage (0x006F4A57): the blow's kind carries both of the engine's flags
    /// (`is_spell`, `is_ranged`; SPELL-01-16). The 0x7FFF "kill" sentinel of the examples is a
    /// plain huge blow here; `over_time` is the call's `extra` argument (a damage-over-time tick
    /// adds no fresh aggro message).
    DealDamage {
        source: u16,
        target: u16,
        amount: u16,
        blow: Blow,
        over_time: bool,
    },
    /// A negative decreaseHealth: the life word goes up, bounded by its max.
    Heal { figure: u16, amount: u16 },
    /// figureAPI subMana.
    SubMana { figure: u16, amount: u16 },
    /// addSpellToFigure: a spell enters the table with this source and target.
    AddSpell {
        spell: u16,
        source: SpellTarget,
        target: SpellTarget,
    },
    /// A statistic adjustment (the examples' addBonusMultToStatistic, reduced to the armor
    /// blocks the twins use): the delta lands on the attribute's base word, and the twin that
    /// added it removes the same delta at its end.
    Bonus { figure: u16, delta: i32 },
    /// Release one spell slot (the refresh handlers' prune: removeSpellFromList +
    /// setEffectDone on the older instance).
    EndSpell { slot: u16 },
    /// A mod's per-figure teleport: the figure is put on the nearest free standing cell to
    /// `near` (the engine's placement search 0x0074E9A0, `World::teleport_figure`).
    Teleport { figure: u16, near: Cell },
    /// Add raw points to a player's current rune power, capped at its maximum (SFSF's
    /// `runepower_current += n`; the engine's adder 0x006A2AD0).
    AddRunePower { player: u16, amount: u32 },
    /// toolbox addUnit: a figure of `unit_id` appears at `cell` for `owner`. When `into_key` is
    /// not 0, the new figure's slot is written into the calling slot's scratch key `into_key`
    /// (the examples keep the summoned figure in the spell's target fields; a key is ours).
    SpawnUnit {
        unit_id: u16,
        cell: Cell,
        owner: u16,
        into_key: u8,
    },
}

/// What a handler call leaves behind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotEffects {
    /// Scratch writes (`slot:SetX/AddX`), in call order; the last write to a key wins.
    pub xdata: Vec<(u8, u32)>,
    /// The period the handler arms (`slot:Arm(ticks)`); `None` leaves the countdown at 0, so
    /// the handler runs again on the next pass, as the engine's unwritten `to_do_count` does.
    pub to_do: Option<u16>,
    /// The handler finished the slot (`slot:Done()`): it is released after this call.
    pub done: bool,
    /// The actions, in call order.
    pub actions: Vec<ModAction>,
    /// figureAggro: the slot's target is provoked towards its caster (0x00729C90).
    pub aggro: bool,
}

/// The hook the script layer implements: the three points where a mod job's handler runs.
/// The default answers "no change" on every point, so a registry without a host (a test
/// fixture, a mod-free session) costs nothing.
pub trait ModJobHook {
    /// The type handler: the slot has just entered the table.
    fn job_start(&mut self, world: &World, view: &SlotView) -> SlotEffects {
        let _ = (world, view);
        SlotEffects::default()
    }

    /// The effect handler: the slot's pass ran (every pass with `to_do == 0`).
    fn job_tick(&mut self, world: &World, view: &SlotView) -> SlotEffects {
        let _ = (world, view);
        SlotEffects::default()
    }

    /// The end handler: the slot is about to be released. Returning `done` here changes
    /// nothing (the release has begun); the handler's clean-up effects still apply.
    fn job_ending(&mut self, world: &World, view: &SlotView) -> SlotEffects {
        let _ = (world, view);
        SlotEffects::default()
    }
}

/// A mod key's slot byte: scratch key `n` is [`MOD_KEY_BASE`] `+ n`.
pub fn mod_key(n: u8) -> u8 {
    MOD_KEY_BASE.wrapping_add(n & 0x3f)
}

impl World {
    /// The hook points of the mod jobs. Each takes the hook out of the registry for the call
    /// (the hook is boxed *inside* the world, so a direct call would borrow it twice), gives
    /// the handler a full read view of the world, and applies what comes back with `&mut`.
    /// The type handler of a mod job's slot that just entered the table (`add_spell`).
    pub(crate) fn mod_job_start(&mut self, index: u16) {
        let Some(view) = self.slot_view(index) else {
            return;
        };
        let mut hook = self.handlers.mod_spells.hook.take();
        let effects = match hook.as_mut() {
            Some(hook) => hook.job_start(self, &view),
            None => SlotEffects::default(),
        };
        self.handlers.mod_spells.hook = hook;
        self.apply_effects(index, effects);
    }

    /// The effect handler of a mod job's slot whose pass ran (`run_spell`).
    pub(crate) fn mod_job_tick(&mut self, index: u16) {
        let Some(view) = self.slot_view(index) else {
            return;
        };
        let mut hook = self.handlers.mod_spells.hook.take();
        let effects = match hook.as_mut() {
            Some(hook) => hook.job_tick(self, &view),
            None => SlotEffects::default(),
        };
        self.handlers.mod_spells.hook = hook;
        self.apply_effects(index, effects);
    }

    /// The end handler of a mod job's slot that is about to be released (`spell_done`).
    pub(crate) fn mod_job_ending(&mut self, index: u16) {
        if !self.handlers.mod_spells.ending.insert(index) {
            return; // already ending: a nested release does not run the handler twice
        }
        let Some(view) = self.slot_view(index) else {
            self.handlers.mod_spells.ending.remove(&index);
            return;
        };
        let mut hook = self.handlers.mod_spells.hook.take();
        let effects = match hook.as_mut() {
            Some(hook) => hook.job_ending(self, &view),
            None => SlotEffects::default(),
        };
        self.handlers.mod_spells.hook = hook;
        // A `done` here is meaningless (the release has begun); everything else applies.
        let effects = SlotEffects {
            done: false,
            ..effects
        };
        self.apply_effects(index, effects);
        self.handlers.mod_spells.ending.remove(&index);
    }

    fn slot_view(&self, index: u16) -> Option<SlotView> {
        let slot = self.handlers.spell_table.get(index)?.clone();
        Some(SlotView {
            index,
            slot,
            tick: self.tick,
        })
    }

    /// Apply one handler call's effects, in the fixed order: scratch writes, the period, the
    /// actions, then the release. A `done` releases the slot (`setEffectDone`); the ending
    /// guard stops the end handler from running twice when the release re-enters.
    fn apply_effects(&mut self, index: u16, effects: SlotEffects) {
        if !effects.xdata.is_empty() {
            if let Some(slot) = self.handlers.spell_table.slots.get_mut(&index) {
                for (n, value) in effects.xdata {
                    slot.xdata.insert(mod_key(n), value);
                }
            }
        }
        if let Some(to_do) = effects.to_do {
            if let Some(slot) = self.handlers.spell_table.slots.get_mut(&index) {
                slot.to_do = to_do;
            }
        }
        for action in effects.actions {
            self.apply_action(index, action);
        }
        if effects.aggro {
            let (caster, target) = self
                .handlers
                .spell_table
                .get(index)
                .map(|s| {
                    (
                        s.source.figure_index().unwrap_or(0),
                        s.target.figure_index().unwrap_or(0),
                    )
                })
                .unwrap_or((0, 0));
            self.spell_aggro(caster, target);
        }
        if effects.done {
            self.spell_done(index);
        }
    }

    /// One action, through the sim's own rule for it. `index` is the slot whose handler asked
    /// (the anchor for `into_key`).
    /// Apply a list of actions the host queued outside a job call (the combat hooks' before
    /// handlers), in queue order. The host calls this once per tick, after its dispatch.
    pub fn apply_mod_actions(&mut self, actions: Vec<ModAction>) {
        for action in actions {
            self.apply_action(0, action);
        }
    }

    fn apply_action(&mut self, index: u16, action: ModAction) {
        match action {
            ModAction::DealDamage {
                source,
                target,
                amount,
                blow,
                over_time,
            } => {
                // The examples' `dealDamage(figtoolbox, src, dst, amount, is_spell, is_ranged,
                // extra)`: the kind is both flags, not a spell/physical pair (SPELL-01-41).
                self.deal_damage_as(source, target, amount, over_time, blow);
            }
            ModAction::Heal { figure, amount } => {
                self.heal(0, figure, amount);
            }
            ModAction::SubMana { figure, amount } => {
                if let Some(f) = self.figure_mut(figure) {
                    f.stats.mana.used = f.stats.mana.used.saturating_add(amount);
                }
            }
            ModAction::AddSpell {
                spell,
                source,
                target,
            } => {
                self.add_spell(spell, source, target);
            }
            ModAction::Bonus { figure, delta } => {
                if let Some(f) = self.figure_mut(figure) {
                    let base = i32::from(f.stats.armor.base);
                    f.stats.armor.base = (base + delta).clamp(0, u16::MAX as i32) as u16;
                }
            }
            ModAction::EndSpell { slot } => {
                self.spell_done(slot);
            }
            ModAction::Teleport { figure, near } => {
                self.teleport_figure(figure, near);
            }
            ModAction::AddRunePower { player, amount } => {
                self.rts.add_rune_power(player, amount);
            }
            ModAction::SpawnUnit {
                unit_id,
                cell,
                owner,
                into_key,
            } => {
                let units = self.units.clone();
                if let Some(catalog) = units {
                    let spawned = self.spawn_unit(&catalog, unit_id, cell, owner, 0);
                    if into_key != 0 {
                        if let (Some(id), Some(slot)) =
                            (spawned, self.handlers.spell_table.slots.get_mut(&index))
                        {
                            slot.xdata.insert(mod_key(into_key), u32::from(id));
                        }
                    }
                }
            }
        }
    }

    /// The scratch of a slot as a plain list, for a save dump or a test.
    pub fn mod_slot_xdata(&self, index: u16) -> Vec<(u8, u32)> {
        self.handlers
            .spell_table
            .get(index)
            .map(|slot| {
                slot.xdata
                    .iter()
                    .filter(|(k, _)| **k >= MOD_KEY_BASE)
                    .map(|(k, v)| (*k - MOD_KEY_BASE, *v))
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::figure::{figure_flags, Cell};
    use crate::spells::GameEvent;
    use crate::spells::{SpellRow, SpellTarget};
    use crate::{JobTable, MapGrid};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn world() -> World {
        World::new(MapGrid::flat(64), JobTable::from_millis(&[]))
    }

    fn figure(owner: u16, cell: Cell) -> crate::Figure {
        let mut f = crate::Figure {
            cell,
            destination: cell,
            owner,
            unit_id: 100,
            race: 1,
            level: 1,
            ..crate::Figure::default()
        };
        f.stats.life.base = 100;
        f.stats.mana.base = 1000;
        f
    }

    fn row(id: u16, line: u16, params: &[u32]) -> SpellRow {
        let mut row = SpellRow {
            id,
            line,
            ..SpellRow::default()
        };
        for (i, p) in params.iter().enumerate().take(10) {
            row.params[i] = *p;
        }
        row
    }

    /// What the scripted hook was asked: (point, slot index, caster, target).
    type Seen = Rc<RefCell<Vec<(u8, u16, u16, u16)>>>;

    /// A scripted hook: the answers of each point, in call order, and what it was asked.
    struct Scripted {
        starts: Vec<SlotEffects>,
        ticks: Vec<SlotEffects>,
        endings: Vec<SlotEffects>,
        seen: Seen,
    }

    impl Scripted {
        fn answer(kind: u8, view: &SlotView, seen: &Seen) -> SlotEffects {
            seen.borrow_mut()
                .push((kind, view.index, view.caster(), view.target()));
            match kind {
                0 => SlotEffects {
                    xdata: vec![(0, 42)],
                    ..SlotEffects::default()
                },
                1 => SlotEffects {
                    actions: vec![ModAction::DealDamage {
                        source: view.caster(),
                        target: view.target(),
                        amount: 7,
                        blow: Blow::Spell,
                        over_time: true,
                    }],
                    to_do: Some(3),
                    ..SlotEffects::default()
                },
                _ => SlotEffects::default(),
            }
        }
    }

    impl ModJobHook for Scripted {
        fn job_start(&mut self, _world: &World, view: &SlotView) -> SlotEffects {
            let a = Self::answer(0, view, &self.seen);
            self.starts.push(a.clone());
            a
        }

        fn job_tick(&mut self, _world: &World, view: &SlotView) -> SlotEffects {
            let a = Self::answer(1, view, &self.seen);
            self.ticks.push(a.clone());
            a
        }

        fn job_ending(&mut self, _world: &World, view: &SlotView) -> SlotEffects {
            let a = Self::answer(2, view, &self.seen);
            self.endings.push(a.clone());
            a
        }
    }

    /// A registered line's slot gets a mod job, the type handler runs at the add, and the
    /// tick runs on the pass.
    #[test]
    fn a_registered_line_runs_the_mod_handlers_in_order() {
        let mut w = world();
        w.handlers.spells.insert_row(row(54, 242, &[10, 5, 6, 300]));
        w.insert(1, figure(1, Cell::new(10, 10)));
        w.insert(2, figure(2, Cell::new(11, 10)));
        let seen = Rc::new(RefCell::new(Vec::new()));
        w.handlers.mod_spells.register(242, "twin", false, None);
        w.handlers.mod_spells.hook = Some(Box::new(Scripted {
            starts: Vec::new(),
            ticks: Vec::new(),
            endings: Vec::new(),
            seen: Rc::clone(&seen),
        }));

        let slot = w
            .add_spell(54, SpellTarget::figure(1), SpellTarget::figure(2))
            .expect("added");
        let job = w.handlers.spell_table.get(slot).map(|s| s.job);
        assert!(
            job.is_some_and(ModJobs::is_mod),
            "the slot carries a mod job: {job:?}"
        );
        assert_eq!(w.mod_slot_xdata(slot), vec![(0, 42)]);

        w.tick += 1;
        w.step_spells();
        // Tick 0 ran, dealt 7 over time, armed 3.
        let target = w.figure(2).cloned().expect("target");
        assert_eq!(target.stats.life.used, 7, "the tick's blow landed");
        assert_eq!(
            w.handlers.spell_table.get(slot).map(|s| s.to_do),
            Some(3),
            "armed"
        );
        // And a SpellDamage record exists (the over-time blow).
        assert!(w
            .handlers
            .events
            .iter()
            .any(|e| matches!(e, GameEvent::SpellDamage { damage: 7, .. })));

        w.spell_done(slot);
        assert_eq!(
            seen.borrow()
                .iter()
                .map(|(kind, ..)| *kind)
                .collect::<Vec<_>>(),
            vec![0, 1, 2],
            "start, tick, ending, in order"
        );
    }

    /// A line that borrows a vanilla job runs that job's body on the mod's own rows: line 243
    /// on the Fire Burst job (1) deals the row's `Params[0]`, and the level lookup (0x0066DE20)
    /// picks the row whose requirement the figure's level meets — the mod's own 1..20
    /// progression (SPELL-01-41).
    #[test]
    fn a_borrowed_job_runs_the_vanilla_body_on_the_mod_rows() {
        let mut w = world();
        w.handlers.rolls = Box::new(NeverResists);
        for level in 1..=20u16 {
            let mut row = row(9000 + level, 243, &[u32::from(level), 0, 0, 2000]);
            row.requirements[0][2] = level as u8;
            w.handlers.spells.insert_row(row);
        }
        w.insert(1, figure(1, Cell::new(10, 10)));
        w.insert(2, figure(2, Cell::new(11, 10)));
        w.handlers.mod_spells.register(243, "orbs", false, Some(1));

        let slot = w
            .add_spell(9001, SpellTarget::figure(1), SpellTarget::figure(2))
            .expect("added");
        assert_eq!(
            w.handlers.spell_table.get(slot).map(|s| s.job),
            Some(1),
            "the slot runs the vanilla Fire Burst job"
        );
        w.tick += 1;
        w.step_spells();
        assert_eq!(
            w.figure(2).map(|f| f.stats.life.used),
            Some(1),
            "the level-1 row's Params[0]"
        );

        // getLeveledSpellID (0x0066DE20) over the same line: the highest row whose requirement
        // is within the level table's rank, nothing without a table.
        assert_eq!(w.best_spell_of_line(9001, 7), None);
        let mut table = crate::experience::XpCatalog::default();
        for level in 1..=20 {
            table.insert_ability_max(level, level);
        }
        w.xp.catalog = Some(std::sync::Arc::new(table));
        assert_eq!(w.best_spell_of_line(9001, 1), Some(9001));
        assert_eq!(w.best_spell_of_line(9001, 7), Some(9007));
        assert_eq!(w.best_spell_of_line(9001, 20), Some(9020));
    }

    struct NeverResists;

    /// The mod `DealDamage` carries the engine's two flags (0x006F4A57): `is_ranged` makes Steel
    /// Skin swallow the blow, `is_spell` makes it skip Steel Skin and return through Feedback —
    /// each combination of the two is a different rule.
    #[test]
    fn the_mod_deal_damage_honours_the_spell_and_ranged_flags() {
        let mut w = world();
        w.handlers.rolls = Box::new(NeverResists);
        w.insert(1, figure(1, Cell::new(10, 10)));
        w.insert(2, figure(2, Cell::new(11, 10)));
        // Steel Skin (line 0x9D) zeroes every ranged blow, whatever its spell flag.
        w.handlers.spells.insert_row(row(990, 0x9D, &[0]));
        w.add_spell(990, SpellTarget::figure(2), SpellTarget::figure(2))
            .expect("steel skin on the target");
        let hit = |w: &mut World, blow| {
            let before = w.figure(2).map_or(0, |f| f.stats.life.used);
            w.apply_mod_actions(vec![ModAction::DealDamage {
                source: 1,
                target: 2,
                amount: 10,
                blow,
                over_time: false,
            }]);
            w.figure(2).map_or(0, |f| f.stats.life.used) - before
        };
        assert_eq!(hit(&mut w, Blow::Melee), 10, "melee is not a ranged blow");
        assert_eq!(hit(&mut w, Blow::Ranged), 0, "Steel Skin blocks a shot");
        assert_eq!(hit(&mut w, Blow::Spell), 10, "a spell is not a shot");
        assert_eq!(
            hit(&mut w, Blow::SpellRanged),
            0,
            "is_spell + is_ranged is still a ranged blow"
        );
    }

    /// `is_spell` is what Feedback answers (line 0xD5: `Params[0]` % goes back to the caster);
    /// a physical blow leaves it inert.
    #[test]
    fn the_mod_deal_damage_spell_flag_feeds_feedback() {
        let mut w = world();
        w.handlers.rolls = Box::new(NeverResists);
        w.insert(1, figure(1, Cell::new(10, 10)));
        w.insert(2, figure(2, Cell::new(11, 10)));
        w.handlers.spells.insert_row(row(991, 0xD5, &[50]));
        w.add_spell(991, SpellTarget::figure(2), SpellTarget::figure(2))
            .expect("feedback on the target");
        let blow = |w: &mut World, blow| {
            w.apply_mod_actions(vec![ModAction::DealDamage {
                source: 1,
                target: 2,
                amount: 10,
                blow,
                over_time: false,
            }]);
            (
                w.figure(1).map_or(0, |f| f.stats.life.used),
                w.figure(2).map_or(0, |f| f.stats.life.used),
            )
        };
        assert_eq!(blow(&mut w, Blow::Melee), (0, 10), "no feedback for a blow");
        assert_eq!(
            blow(&mut w, Blow::Spell),
            (5, 15),
            "half the spell damage returns to the caster"
        );
    }

    impl crate::handlers::RollSource for NeverResists {
        fn swing(
            &mut self,
            _: &mut crate::GameRng,
            _: &crate::handlers::SwingContext,
        ) -> crate::handlers::SwingRoll {
            crate::handlers::SwingRoll { raw: 0, hit: false }
        }
        fn resisted(&mut self, _: &mut crate::GameRng, _: &crate::handlers::ResistContext) -> bool {
            false
        }
    }

    /// No registration: the vanilla job and behaviour are untouched.
    #[test]
    fn an_unregistered_line_stays_vanilla() {
        let mut w = world();
        w.handlers.spells.insert_row(row(54, 0x34, &[14, 30000]));
        w.insert(1, figure(1, Cell::new(10, 10)));
        let slot = w
            .add_spell(54, SpellTarget::figure(1), SpellTarget::figure(1))
            .expect("added");
        assert_eq!(
            w.handlers.spell_table.get(slot).map(|s| s.job),
            Some(super::super::spell_job(0x34)),
        );
    }

    /// The second registration of a line returns the first claimant's job.
    #[test]
    fn a_line_is_claimed_once_in_registration_order() {
        let mut jobs = ModJobs::default();
        let a = jobs.register(242, "first", false, None);
        let b = jobs.register(242, "second", true, None);
        assert_eq!(a, b);
        assert!(ModJobs::is_mod(a));
        assert_eq!(a, MOD_JOB_BASE);
        assert_eq!(jobs.register(243, "first", false, None), MOD_JOB_BASE + 1);
        let reg = jobs.registration(242).expect("registered");
        assert_eq!(reg.mod_id, "first");
        assert_eq!(reg.job, a);
        assert_eq!(reg.vanilla_job, None);
        assert_eq!(jobs.registrations().count(), 2);
        jobs.reset();
        assert!(jobs.is_empty());
        assert_eq!(
            jobs.register(242, "again", false, None),
            MOD_JOB_BASE,
            "reset restarts"
        );
    }

    /// A line may borrow a vanilla job instead of getting a job of its own (SFSF's type handler
    /// writing the slot's `spell_job`): the line runs the vanilla body, two borrowing lines keep
    /// the same job, and the registry hands the registration back in registration order.
    #[test]
    fn a_line_can_borrow_a_vanilla_job() {
        let mut jobs = ModJobs::default();
        assert_eq!(jobs.register(247, "orbs", false, Some(14)), 14);
        assert_eq!(jobs.register(248, "orbs", false, Some(51)), 51);
        // The next own-job registration still starts at the base: borrowing consumes no id.
        assert_eq!(jobs.register(249, "orbs", false, None), MOD_JOB_BASE);
        assert_eq!(jobs.job_of(247, 0), 14, "the borrowed job");
        assert_eq!(jobs.job_of(249, 0), MOD_JOB_BASE, "its own job");
        assert_eq!(
            jobs.job_of(250, 0),
            0,
            "an unclaimed line keeps the vanilla one"
        );
        let reg = jobs.registration(247).expect("registered");
        assert_eq!((reg.job, reg.vanilla_job), (14, Some(14)));
        assert_eq!(
            jobs.registrations().map(|r| r.line).collect::<Vec<_>>(),
            vec![247, 248, 249],
            "registration order"
        );
        // A second claimant of line 247 gets the first claimant's borrowed job.
        assert_eq!(jobs.register(247, "other", false, None), 14);
    }

    /// The 0x7FFF kill sentinel: a mod job's huge blow kills through the normal cascade.
    #[test]
    fn the_kill_sentinel_kills_through_the_normal_cascade() {
        let mut w = world();
        w.handlers.spells.insert_row(row(54, 242, &[]));
        w.insert(1, figure(1, Cell::new(10, 10)));
        w.insert(2, figure(2, Cell::new(11, 10)));
        w.handlers.mod_spells.register(242, "twin", false, None);
        struct Killer;
        impl ModJobHook for Killer {
            fn job_tick(&mut self, _world: &World, view: &SlotView) -> SlotEffects {
                SlotEffects {
                    actions: vec![ModAction::DealDamage {
                        source: view.caster(),
                        target: view.target(),
                        amount: 0x7FFF,
                        blow: Blow::Spell,
                        over_time: false,
                    }],
                    done: true,
                    ..SlotEffects::default()
                }
            }
        }
        w.handlers.mod_spells.hook = Some(Box::new(Killer));
        let slot = w
            .add_spell(54, SpellTarget::figure(1), SpellTarget::figure(2))
            .expect("added");
        w.tick += 1;
        w.step_spells();
        assert!(w.figure(2).is_some_and(|f| f.has_flag(figure_flags::DEAD)));
        assert!(
            w.handlers.spell_table.get(slot).is_none(),
            "done released the slot"
        );
        assert!(w
            .handlers
            .events
            .iter()
            .any(|e| matches!(e, GameEvent::Died { figure: 2, .. })));
    }

    /// Scratch writes from the tick are visible to the next tick and read back through the
    /// view (`per-slot scratch`, SFSF-COMPAT 5 `spell.xdata`).
    #[test]
    fn scratch_survives_from_tick_to_tick() {
        let mut w = world();
        w.handlers.spells.insert_row(row(54, 242, &[]));
        w.insert(1, figure(1, Cell::new(10, 10)));
        w.insert(2, figure(2, Cell::new(11, 10)));
        w.handlers.mod_spells.register(242, "twin", false, None);
        struct Counter(Rc<RefCell<Vec<u32>>>);
        impl ModJobHook for Counter {
            fn job_tick(&mut self, _world: &World, view: &SlotView) -> SlotEffects {
                let next = view.x(1).saturating_add(1);
                self.0.borrow_mut().push(next);
                SlotEffects {
                    xdata: vec![(1, next)],
                    to_do: Some(1),
                    ..SlotEffects::default()
                }
            }
        }
        let counts = Rc::new(RefCell::new(Vec::new()));
        w.handlers.mod_spells.hook = Some(Box::new(Counter(Rc::clone(&counts))));
        w.add_spell(54, SpellTarget::figure(1), SpellTarget::figure(2))
            .expect("added");
        w.tick += 1;
        w.step_spells();
        w.tick += 1;
        w.step_spells();
        assert_eq!(*counts.borrow(), vec![1, 2], "the counter accumulated");
    }
}
