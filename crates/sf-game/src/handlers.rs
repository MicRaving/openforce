// SPDX-License-Identifier: GPL-3.0-or-later
//! Job handlers beyond walking and idle: attack (125, 40, 39, 111), talk (110) and the cast chain
//! (103, 43, 7, 138).
//!
//! Rules implemented, with their spec entries (all checked against the hero of T-001 by
//! `tests/world_t001.rs`, see FIG-JOB-T2):
//!
//! - INPUT-01-04: an attack order is job 125 with the target's cell; in melee reach it becomes 40.
//! - COMBAT-01-03/-05: a 40 cycle is `animation base * 100 / weapon speed` ticks and the blow lands
//!   when the countdown reaches `ceil(0.4 * cycle)`; hit/miss and damage use `combat`.
//! - FIG-JOB-04: a hit turns an idle or fighting figure into 111 for 3 ticks, then it fights on.
//! - INPUT-01-05 / DIALOG-01-08: talk is job 110; it stops 3 cells away and the dialog starts 3
//!   ticks after the walk ended.
//! - SPELL-01-05/-06: the cast chain 103 -> 43 -> 7 -> 138 -> 42, with the mana paid and the
//!   spell added to the spell table when job 7 expires; the spell itself runs in the spell pass
//!   (`spells`), and a kill there sends the caster back to idle (7 -> 42, 0x006FF4DA).
//!
//! Random outcomes (the hit roll, the damage roll, the resist roll, whether a hit staggers) come
//! from a [`RollSource`]. The default draws from the world's one stream; a replay of a trace feeds
//! the outcomes the original produced instead, because the order of draws across all figures
//! cannot be reproduced from one figure's replay.

use std::collections::BTreeMap;

use crate::combat::{apply_damage, hit_chance_ctx, record_attack, reduced_damage};
use crate::direction::Direction;
use crate::figure::{figure_flags, Cell, Figure, HateEntry};
use crate::job::{job_flags, JobId, JobRecord, JobTarget};
use crate::rng::GameRng;
use crate::spells::{RecastStamps, SpellCatalog, SpellRow, SpellTable, SpellTarget};
use crate::world::{enter_job_flags, World};

/// The action type of a normal melee blow (INPUT-01-04).
pub const MELEE_ACTION: u16 = 10_000;
/// A set effect's blow roll comes up when `roll(100) < 11`: 11 in 101, "10 percent" in the text
/// (0x006E0B00).
pub const SET_CHANCE: u16 = 11;

// How close (Chebyshev) a walker stops from the figure it talks to (DIALOG-01-08, T-001) is the
// `combat.talk_reach` rule; the ticks between the end of the talk walk and the start of the dialog
// (DIALOG-01-08) are `combat.dialog_delay_ticks`; the cast wind-up constant (SPELL-01-05, the
// engine's jobs-object word at +0x292: the cast job runs `ticks - 6` and the effect covers the
// rest) is `combat.cast_windup_constant`.

/// A blow with a movie of its own: the mark the running blow carries on its job record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialBlow {
    /// Job flag 0x800, `kDrwAnimRoundHit`: the dwarf Warrior's `whirlwind`.
    Whirlwind,
    /// Job flag 0x1000, `kDrwAnimScytheHit`: the orc Spearman's `bothstaff_multiple_hit`.
    Scythe,
}

impl SpecialBlow {
    /// The mark in a job record's flags. The whirl wins over the wide swing (0x007DB5F0 asks for
    /// it last), though no unit can carry both.
    pub fn of(flags: u16) -> Option<SpecialBlow> {
        if flags & job_flags::ROUND_HIT != 0 {
            Some(SpecialBlow::Whirlwind)
        } else if flags & job_flags::SCYTHE_HIT != 0 {
            Some(SpecialBlow::Scythe)
        } else {
            None
        }
    }
}

/// What a melee swing needs rolled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwingContext {
    pub attacker: u16,
    pub target: u16,
    /// Hit chance in percent (COMBAT-01-02).
    pub chance: u16,
    pub min_damage: u16,
    pub max_damage: u16,
}

/// The outcome of a swing's rolls: the raw weapon damage and whether the hit roll passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwingRoll {
    pub raw: u16,
    pub hit: bool,
}

/// What a resist roll needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResistContext {
    pub caster: u16,
    pub target: u16,
    pub spell: u16,
    /// Chance to resist in percent (SPELL-01-12).
    pub chance: u16,
}

/// Where random outcomes come from.
pub trait RollSource {
    /// The weapon damage roll, then the hit roll (COMBAT-01-03): a miss when `chance < roll(100)`.
    fn swing(&mut self, rng: &mut GameRng, ctx: &SwingContext) -> SwingRoll;
    /// The weapon damage roll against a building (COMBAT-01-14): no hit roll, the weapon roll
    /// alone.
    fn swing_building(&mut self, rng: &mut GameRng, ctx: &SwingContext) -> u16 {
        let span = ctx.max_damage.saturating_sub(ctx.min_damage);
        ctx.min_damage.saturating_add(rng.draw(span))
    }
    /// The resist roll of a bolt (SPELL-01-13): the spell is resisted unless `chance < roll(100)`.
    fn resisted(&mut self, rng: &mut GameRng, ctx: &ResistContext) -> bool;
    /// The hit roll (1..=100 style draw) of the last [`RollSource::swing`], for the `figure.attack`
    /// payload; 0 when the source does not keep it (a replay feeds the outcome, not the draw).
    /// A plain read only: `Handlers` is `Sync` (the parallel sight pass shares `&World`), so the
    /// world hash may call this concurrently on the same source.
    fn last_hit_roll(&self) -> u16 {
        0
    }
    /// Put a save's last hit roll back (SAVE-01-T16): the world hash covers this word, so a
    /// reloaded world must hold the value the world that never left held. A source that keeps
    /// none ignores it, like [`RollSource::last_hit_roll`] answers 0.
    fn set_last_hit_roll(&mut self, _roll: u16) {}
    /// Whether a damaging hit staggers the target (job 111). The chance is the engine's own
    /// (`effects::stagger_chance`, 0x00717E70): the blow's share of the target's maximum life, in
    /// the three bands, then `rand(100) <= chance`. `damage` is the amount dealt, `life_max` the
    /// target's life maximum before the hit (a maximum does not move with damage).
    fn hit_reaction(
        &mut self,
        rng: &mut GameRng,
        _attacker: u16,
        _target: u16,
        damage: u16,
        life_max: u16,
    ) -> bool {
        // One draw per damaging hit, as the engine makes it, whatever the band.
        let roll = rng.draw(100);
        crate::effects::staggers(damage, life_max, roll)
    }
}

/// The default source: draws from the world's stream, in the engine's order.
#[derive(Clone, Copy, Debug, Default)]
pub struct RngRolls {
    last: u16,
}

impl RollSource for RngRolls {
    fn swing(&mut self, rng: &mut GameRng, ctx: &SwingContext) -> SwingRoll {
        let span = ctx.max_damage.saturating_sub(ctx.min_damage);
        let raw = ctx.min_damage.saturating_add(rng.draw(span));
        let roll = rng.draw(100);
        self.last = roll;
        SwingRoll {
            raw,
            hit: ctx.chance >= roll,
        }
    }

    fn last_hit_roll(&self) -> u16 {
        self.last
    }

    fn set_last_hit_roll(&mut self, roll: u16) {
        self.last = roll;
    }

    fn resisted(&mut self, rng: &mut GameRng, ctx: &ResistContext) -> bool {
        ctx.chance >= rng.draw(100)
    }
}

/// Where a spell entered the table (`spell.add` `origin`): a cast resolving (job 7) or - every
/// other path - an effect adding it (a sub-spell, an aura pulse, an item or script grant).
pub mod spell_origin {
    pub const EFFECT: u8 = 0;
    pub const CAST: u8 = 1;

    pub fn name(origin: u8) -> &'static str {
        if origin == CAST {
            "cast"
        } else {
            "effect"
        }
    }
}

/// What a damage tells besides the hurt event ([`GameEvent::FigureHurt`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HurtNews {
    /// Nothing: the caller has its own event, or none.
    Plain,
    /// The amount, as a [`GameEvent::SpellDamage`].
    Shown,
    /// The amount too, and the hurt event is marked as a tick of a lasting spell (deal_damage's
    /// last argument 1).
    Lasting,
}

/// A damage from this on posts no hurt event (0x006F4A57: `< 32000`): the kills by script.
const SILENT_DAMAGE: u16 = 32_000;
/// The unit the stagger's word never throws (0x006F4A57: 0x785).
const UNSTAGGERED_UNIT: u16 = 0x785;
/// The spell line of the Meditation ability (0x84, "MM_Defensive_Meditation"): the action word of
/// a figure that is about to meditate.
const MEDITATION_LINE: u16 = 0x84;
/// Dominate's break (line 0xA5, spell 1693, 2 s): Hypnotize, Charm and Dominate put it on their
/// target.
const DOMINATE_BREAK_LINE: u16 = 0xA5;

/// Things that happened, for the UI, audio, scripts and tests to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameEvent {
    /// A figure took damage (deal_damage, 0x006F4A57 posts the engine's events 5 / 0x1F for
    /// it): from a melee blow, a shot or a spell. The UI speaks its voice line 104 for an own
    /// figure (RTS-01-72).
    ///
    /// `damage` is what the target's spells left of it: 0 is the engine's event 0x19, which speaks
    /// but sprays no blood. `lasting` marks a tick of a lasting spell (deal_damage's last argument,
    /// the record's word `+0x13`), which sprays blood but speaks no line (RTS-01-73). An amount of
    /// 32,000 or more posts nothing. `attacker` is who dealt it (the record's word `+0xA`), 0 for
    /// none.
    FigureHurt {
        attacker: u16,
        figure: u16,
        damage: u16,
        lasting: bool,
    },
    Swing {
        attacker: u16,
        target: u16,
        chance: u16,
        hit: bool,
        raw: u16,
        damage: u16,
    },
    /// A shot was released (job 71's end, COMBAT-01-09): `hit` and `damage` are the outcome of
    /// the roll; a hit's damage arrives `flight` ticks later with the arrow.
    Shot {
        shooter: u16,
        target: u16,
        chance: u16,
        hit: bool,
        damage: u16,
        flight: u32,
    },
    /// An AI figure entered job 81 (MeleeAbility, [`JobId::MELEE_ABILITY`]) after casting an
    /// aura line, for `ticks` ticks. The audio lane's drummer/blower cue (`battle_orcdrummer`,
    /// `battle_orcblower`) starts from this record: `figure`'s unit says which loop.
    MeleeAbility {
        figure: u16,
        spell: u16,
        line: u16,
        ticks: u16,
    },
    SpellResolved {
        caster: u16,
        target: u16,
        spell: u16,
        resisted: bool,
        damage: u16,
    },
    ManaPaid {
        caster: u16,
        amount: u16,
    },
    /// The caster had too little mana when the cast began or resolved (message 0x21).
    CastRefused {
        caster: u16,
        spell: u16,
    },
    /// A spell entered the spell table (job 7 or a reflected thorn). `origin` is one of
    /// [`spell_origin`].
    SpellAdded {
        slot: u16,
        spell: u16,
        caster: u16,
        target: u16,
        origin: u8,
    },
    /// A healing spell restored `amount` life.
    Healed {
        caster: u16,
        target: u16,
        amount: u16,
    },
    /// Spell damage outside a bolt's resolve: a damage-over-time tick, a thorn, a stone that
    /// landed.
    SpellDamage {
        caster: u16,
        target: u16,
        damage: u16,
    },
    /// A spell slot whose job has no handler (not in [`crate::spells::IMPLEMENTED_JOBS`], and not
    /// job 0) ran and ended without effect. A walk over the install's spell table (3456 rows,
    /// 2026-11-23) found no spell whose line maps to such a job, so no shipped spell raises this;
    /// it only guards a job id the table might gain.
    SpellUnsupported {
        spell: u16,
    },
    Died {
        figure: u16,
        killer: u16,
    },
    /// A blow landed on a building (COMBAT-01-14; the engine's building-damage notify
    /// 0x006C36B0). `damage` is what came off the building's life.
    BuildingHit {
        attacker: u16,
        building: u16,
        damage: u16,
    },
    DialogStarted {
        avatar: u16,
        npc: u16,
    },
    /// The avatar reached a scripted map object it was sent to talk to (INPUT-01-07): the UI
    /// sends the script the dialog begin of `script_id` (message 0x1F5A) and opens the window with
    /// no figure speaking.
    ObjectDialogStarted {
        avatar: u16,
        object: u16,
        script_id: u32,
    },
}

#[derive(Clone, Copy, Debug)]
struct ScheduledDialog {
    due: u64,
    avatar: u16,
    npc: u16,
    /// A scripted map object's id (the talk target of kind 3), when it is not a figure.
    object: Option<u16>,
}

/// The handler state of a world.
pub struct Handlers {
    /// Source of hit, damage and resist outcomes.
    pub rolls: Box<dyn RollSource>,
    /// The spell data (GameData chunks 2002, 2054, 2018, 2026); Pain alone without GameData.
    pub spells: SpellCatalog,
    /// The spell table and the spells in flight (SPELL-01-08).
    pub spell_table: SpellTable,
    /// The spells each figure can cast, in spell-bar order.
    pub spellbooks: BTreeMap<u16, Vec<u16>>,
    /// When each caster may cast again (SPELL-01-07).
    pub recasts: BTreeMap<u16, RecastStamps>,
    /// `CGdFigureJobs:SetNoManaUsage(1)`: casts cost nothing and are never refused for mana.
    pub no_mana: bool,
    /// The origin the next `add_spell` records (set by the cast chain around its add).
    pub(crate) spell_origin: u8,
    /// Shots released so far (COMBAT-01-09), for the scenarios.
    pub shots: u32,
    /// The rolls a weapon hit made against a target's cast, the casts it stopped, and the sum of
    /// the rolls' percentages (FIG-JOB-31), for the scenarios. No rule reads them.
    pub cast_breaks: CastBreaks,
    /// What the stagger's word did (SPELL-01-35), for the scenarios. No rule reads it.
    pub staggers: StaggerLog,
    /// Events since the last [`World::take_events`].
    pub events: Vec<GameEvent>,
    /// The mod event bus' emission points (`script_events`, EVENTS-01 §1-3).
    pub script: crate::script_events::ScriptEvents,
    /// Mod-owned spell jobs (`spells/modjobs`, SFSF-COMPAT B): the registered lines and the
    /// host's job-handler hook.
    pub mod_spells: crate::spells::modjobs::ModJobs,
    dialogs: Vec<ScheduledDialog>,
    /// Who a staggered figure turns on when the stagger ends.
    resume: BTreeMap<u16, u16>,
    /// Figures that have just entered job 40: their first cycle starts from the step carry they
    /// arrived with; later cycles start from the animation length alone.
    pub(crate) fresh_attack: std::collections::BTreeSet<u16>,
}

// SAFETY: every field but the three host hooks (`rolls`, `script`'s hook, `mod_spells`' hook) is
// plain data with no interior mutability, hence auto-`Sync`. The hooks are invoked only under
// `&mut` (the sim thread owns the world: rolls, the script bus's ask/install, the mod-job points
// all take `&mut`), so sharing `&Handlers` between threads - the parallel sight pass reads the
// world on the workers - cannot reach hook state concurrently. The one `&self` hook query
// reachable from `&Handlers` is `RollSource::last_hit_roll` (the world hash): the default answers
// 0 and the only override (`RngRolls`) reads a plain word; the trait documents that it stays a
// plain read. `EventHook::before_mask` is called only from `install(&mut)`.
unsafe impl Sync for Handlers {}

impl Default for Handlers {
    fn default() -> Self {
        Handlers {
            rolls: Box::new(RngRolls::default()),
            spells: SpellCatalog::builtin(),
            spell_table: SpellTable::default(),
            spellbooks: BTreeMap::new(),
            recasts: BTreeMap::new(),
            no_mana: false,
            spell_origin: spell_origin::EFFECT,
            shots: 0,
            cast_breaks: CastBreaks::default(),
            staggers: StaggerLog::default(),
            events: Vec::new(),
            script: crate::script_events::ScriptEvents::default(),
            mod_spells: crate::spells::modjobs::ModJobs::default(),
            dialogs: Vec::new(),
            resume: BTreeMap::new(),
            fresh_attack: std::collections::BTreeSet::new(),
        }
    }
}

impl Handlers {
    /// The stagger resumes (figure -> the attacker to turn on) and the first-attack-cycle marks,
    /// for a save (SAVE-01-T16): both decide a later tick's behaviour, so a reloaded world must
    /// hold them.
    pub fn save_state(&self) -> (&BTreeMap<u16, u16>, &std::collections::BTreeSet<u16>) {
        (&self.resume, &self.fresh_attack)
    }

    /// Put a save's stagger resumes and first-attack-cycle marks back.
    pub fn set_save_state(
        &mut self,
        resume: BTreeMap<u16, u16>,
        fresh_attack: std::collections::BTreeSet<u16>,
    ) {
        self.resume = resume;
        self.fresh_attack = fresh_attack;
    }
}

impl crate::sync::SyncHash for Handlers {
    /// The spell side of the handlers (MP-01): every field is classified; the script-event and
    /// mod-job fields are the `Script` subsystem ([`Handlers::script_hash`]).
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let Handlers {
            rolls,
            // The spell data of the install and the mods (`mods_hash` names the mod set).
            spells: _spells,
            spell_table,
            spellbooks,
            recasts,
            no_mana,
            spell_origin,
            shots,
            // Counted for the scenario probe; no rule reads it.
            cast_breaks: _cast_breaks,
            staggers: _staggers,
            // Output buffer (Subsystem::Outputs).
            events: _events,
            script: _script,
            mod_spells: _mod_spells,
            dialogs: _dialogs,
            resume,
            fresh_attack,
        } = self;
        // The roll source is a trait object; its one observable state is the last hit roll
        // (the stock source keeps nothing else, a test source is not part of a real game).
        h.u16(rolls.last_hit_roll());
        h.debug(spell_table);
        h.debug(spellbooks);
        h.debug(recasts);
        h.bool(*no_mana);
        h.u8(*spell_origin);
        h.u32(*shots);
        h.debug(resume);
        h.debug(fresh_attack);
    }

    fn sync_outputs(&self, h: &mut crate::sync::SyncHasher) {
        h.debug(&self.events);
        crate::sync::SyncHash::sync_outputs(&self.script, h);
    }
}

impl Handlers {
    /// The script-event and mod-job state that lives in the world (`Subsystem::Script`): the
    /// survive marks, end reasons, the event rolls, the registered mod jobs and the scheduled
    /// dialogs. The host's hook objects (a Lua VM, a mod job handler) are outside the world and
    /// hash with their owner.
    pub(crate) fn script_hash(&self, h: &mut crate::sync::SyncHasher) {
        use crate::sync::SyncHash;
        h.debug(&self.dialogs);
        self.script.sync_hash(h);
        self.mod_spells.sync_hash(h);
    }
}

/// What [`World::break_cast`] did so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CastBreaks {
    pub rolls: u32,
    pub stopped: u32,
    pub percent_sum: u32,
}

/// The words drawn for staggers by the kind of the damage, and the jobs they threw a figure out of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaggerLog {
    /// Blades, arrows, spells and the ticks of lasting spells, in this order.
    pub by_damage: [StaggerCount; 4],
    /// Figures thrown out of the aim of a shot (job 71).
    pub aims: u32,
    /// Figures thrown out of a cast before its resolve.
    pub casts: u32,
    /// Figures thrown out of anything else.
    pub others: u32,
}

/// One kind's words, how many of them threw, and the expected number of throws in 1/101 (a word
/// `rand(100)` is 0..=100 and throws at `<= p`, so a hit with percentage `p` counts `p + 1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaggerCount {
    pub rolls: u32,
    pub thrown: u32,
    pub expected: u32,
}

/// How a figure leaves a job for idle: the variants differ in the walk goal.
///
/// [trace T-001] Every idle is the plain one: the ordered chain's jobs (125/40/39/103/43/7/138)
/// carry `MANUAL_HIT_TARGET` (0x24/0xA4), but the idle that follows any of them is 0xA0 — the
/// manual-order bit is gone (ticks 4426, 4883-4888, 6834-6839 after the hero's ordered casts).
/// The ordered attack or cast is therefore a one-shot chain; the automatic battle check resumes
/// from the idle (COMBAT-01-14).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdleExit {
    /// The fight or the cast is over: the manual-order bit goes, the walking mode becomes 0.
    Finished,
    /// The talk walk is over: as `Finished`, and the walk goal becomes the figure's own cell.
    Talked,
}

/// The Chebyshev distance between two cells.
pub fn chebyshev(a: Cell, b: Cell) -> u32 {
    u32::from(a.x.abs_diff(b.x)).max(u32::from(a.y.abs_diff(b.y)))
}

/// The squared Euclidean distance between two cells.
pub fn distance_squared(a: Cell, b: Cell) -> u32 {
    let dx = u32::from(a.x.abs_diff(b.x));
    let dy = u32::from(a.y.abs_diff(b.y));
    dx * dx + dy * dy
}

/// The direction (octant) from `from` toward `to`; `None` when they are the same cell.
///
/// The pick is the engine's integer band table (FIG-JOB-12, [`crate::direction::facing_from_delta`],
/// 0x006AC9D0): there is no ratio test, so (7,3) is the axis 0 while (3,2) is the diagonal 7.
/// The engine's raw function reads 6 for a zero delta; its callers guard the cell first (the walk
/// handler 0x007693A0 tests it before it calls 0x006AC9D0), and so does this one, leaving the
/// figure's facing unchanged.
pub fn direction_toward(from: Cell, to: Cell) -> Option<Direction> {
    let dx = i32::from(to.x) - i32::from(from.x);
    let dy = i32::from(to.y) - i32::from(from.y);
    (dx != 0 || dy != 0).then(|| crate::direction::facing_from_delta(dx, dy))
}

/// Ticks of the cast job (43) for a cast of `cast_time_ms` at cast speed `speed` (SPELL-01-05).
pub fn cast_windup_ticks(cast_time_ms: u32, speed: u16, windup_constant: u32) -> u16 {
    let base = if speed == 0 {
        cast_time_ms
    } else {
        cast_time_ms * 100 / u32::from(speed)
    };
    let ticks = (base + 500) * 10 / 1000;
    u16::try_from(ticks.saturating_sub(windup_constant)).unwrap_or(u16::MAX)
}

/// Whether a target can still be fought or cast at.
fn usable(target: &Figure) -> bool {
    !target.is_free() && !target.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
}

/// What a pending order did to the figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Switched {
    /// Nothing changed.
    No,
    /// A walking job started: its handler runs in this pass.
    Walk,
    /// Another job started: the figure's pass ends here.
    Other,
}

impl World {
    // ---- orders --------------------------------------------------------------------------

    /// Order `index` to attack figure `target` (INPUT-01-04): the plain attack of a player's
    /// right click, refused by the validator when the target is no enemy (SCRIPT-02-37).
    pub fn order_attack(&mut self, index: u16, target: u16) {
        let _ = self.order_attack_checked(index, target, false, false);
    }

    /// The attack order with its validator in one (0x006F85B2 then 0x006FAF7A, SCRIPT-02-37).
    ///
    /// A refused order changes **nothing**: the validator runs before the cancel 0x006FA3CE, so
    /// no job, no hate and no base-point clear happen. The order itself is `Order::Attack`: the
    /// validator and the 5000/50000 hate live in [`World::issue`], so a player's click
    /// (`Command::Issue`) and a script share one path. `friendly_fire` is the script's
    /// `FriendlyFire` flag (the third argument of `CGdsFigureAttack`) and the player's own
    /// `all` byte (command `0xFB8`'s third), `forced` its fourth.
    pub fn order_attack_checked(
        &mut self,
        index: u16,
        target: u16,
        friendly_fire: bool,
        forced: bool,
    ) -> bool {
        self.issue(
            index,
            crate::orders::Order::Attack {
                target,
                all: friendly_fire,
                forced,
            },
            crate::orders::OrderMode::Now,
        )
    }

    /// The figure branch of the attack validator (0x006F85B2, SCRIPT-02-37).
    ///
    /// The attacker: a live figure (0x005BE4D0's slot and flags), not a kind-12 summon
    /// (0x00679F10), holding a weapon block with a non-zero band (0x006B3050, slot 1 or slot 2 -
    /// only the range words matter). The target: alive and unreserved (0x005BE4D0), not itself,
    /// and an attackable kind (0x006FE704, [`crate::spells::valid_spell_target`]). Then the flag's
    /// two arms as the body reads them: FALSE runs the relation test only (0x006FE7B9, a
    /// non-hostile figure fails the whole order); TRUE skips it and refuses only the figure
    /// itself and a VIP (flag 0x1000000).
    /// Public because the shell's click asks it too: the attack cursor is taken only while some
    /// selected figure passes (INPUT-01-41).
    pub fn attack_order_valid(&self, index: u16, target: u16, friendly_fire: bool) -> bool {
        if !self.attack_ready(index) {
            return false;
        }
        let (Some(me), Some(t)) = (self.figure(index), self.figure(target)) else {
            return false;
        };
        if !usable(t) || index == target || !crate::spells::valid_spell_target(t) {
            return false;
        }
        if friendly_fire {
            !t.has_flag(figure_flags::VIP)
        } else {
            self.enemies(me, t)
        }
    }

    /// The building arm of the attack validator (0x006F85B2's kind-2 branch over the shared
    /// preamble, then 0x006DA2C0).
    ///
    /// The attacker passes the preamble all three arms share ([`World::attack_ready`]: a live,
    /// armed, non-summon figure whose weapon block carries a band, 0x006B3050 - a worker or a
    /// citizen fails every arm, RTS-01-123). The target must stand (0x00679C60, health above 0 -
    /// a fallen building is no target) and have a free attack entry in the attacker's sector
    /// (0x006D9EC0, [`World::building_attackable`], RTS-01-123), then pass the relation test:
    /// 0x006DA2C0 calls two sides hostile when their players' clan bytes (+0x14E, 0x00678D30)
    /// differ, and otherwise falls to the figure's race relation against the building's
    /// ([`World::building_sides`]), with the r68 own-owner rule kept
    /// ([`World::building_attack_hostile`]).
    /// `all` is command `0xFB8`'s third byte and skips the relation test, so the player can order
    /// an attack on their own or an ally's building the way the engine's attack-anything cursor
    /// (`0x00A39C80`) allows.
    /// Public like [`World::attack_order_valid`]: the shell's click asks it for each selected
    /// figure (`0x00A39130`), so the click's sound and the order come from one decision.
    pub fn building_attack_order_valid(&self, index: u16, building: u16, all: bool) -> bool {
        if !self.attack_ready(index) {
            return false;
        }
        if !self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health > 0)
        {
            return false;
        }
        // The validator's kind-2 arm asks 0x006D9EC0 for a free entry in the attacker's sector
        // before the relation test; an unknown entry list (no footprint table) has no cap to
        // apply. `building_attackable` carries the whole no-relation-target test.
        if !self.entry_free_for(index, building) {
            return false;
        }
        all || self.building_attack_hostile(index, building)
    }

    /// The object arm of the attack validator (0x006F85B2's kind-3 branch, then 0x0069B5E0's
    /// kind-3 arm).
    ///
    /// Behind the shared preamble ([`World::attack_ready`], RTS-01-123), the kind-3 arm tests, in
    /// this order: the object exists (0x00679EB0); its slot's **current power is above 0**
    /// (0x00755180); a **free slot stands in the attacker's sector** (0x006BBF70, the object's
    /// sibling of the building's entry pick, RTS-01-110); then the relation test 0x0069B5E0,
    /// which requires the stone's slot owner to be non-zero (0x00755060) and compares it with
    /// the attacker through the clan bytes (0x00678D30): another clan is a target, the same clan
    /// falls to the attacker's relation race against race 0 ([`World::monument_hostile`]). A
    /// stone no player holds is no target without the `all` byte. The order's `all` byte skips
    /// the relation test, the engine's attack-anything arm of 0x006F85B2's kind-3 branch
    /// (RTS-01-123) - a script's `AttackTarget{FriendlyFire = TRUE}` is the one caller
    /// (SCRIPT-02-37), so an own stone accepts the order then. A stone at 0
    /// power refuses the order itself (RTS-01-123 corrects RTS-01-48's "still a legal order"):
    /// `attack_monument_pre`'s job-8 check and the blow's own gate stay as the second and third
    /// reads of the same word. Public for the shell's click (`0x00A393E0`).
    pub fn monument_attack_order_valid(&self, index: u16, object: u16, all: bool) -> bool {
        if !self.attack_ready(index) {
            return false;
        }
        let (Some(me), Some(m)) = (self.figure(index), self.rts.monuments.get(&object)) else {
            return false;
        };
        // 0x00755180 runs before the slot pick and the relation test (kind-3 arm).
        if m.power == 0 || !self.free_monument_slot(index, object) {
            return false;
        }
        all || self.monument_hostile(me, m)
    }

    /// Whether the figure `index` may still take a slot of the special `object`: one of its slot
    /// cells stands in the figure's own walk sector and no other figure holds it (0x006BBF70 by
    /// way of [`World::monument_slots`] and [`World::slot_held_by_other`], RTS-01-110). The order
    /// validator's kind-3 arm refuses when none is free (RTS-01-123); the walk spot itself
    /// ([`World::monument_attack_spot`]) is the same free slot, and with none the battle check's
    /// own stone action leaves the figure to its idle (RTS-01-110).
    fn free_monument_slot(&self, index: u16, object: u16) -> bool {
        let (Some(me), Some(m)) = (self.figure(index), self.rts.monuments.get(&object)) else {
            return false;
        };
        let sector = self.grid.sector(me.cell);
        self.monument_slots(m)
            .into_iter()
            .any(|c| self.grid.sector(c) == sector && !self.slot_held_by_other(c, object, index))
    }

    /// The building's free attack entry for the figure (`0x006D9EC0` through
    /// [`World::nearest_entry_cell`]): `false` when the entry list is known and every entry is
    /// another figure's. An unknown list (a record with no vector and no footprint table, as the
    /// test fixtures have) puts no cap on the attack.
    pub(crate) fn entry_free_for(&self, index: u16, building: u16) -> bool {
        !matches!(self.nearest_entry_cell(building, index, false), Some(None))
    }

    /// The figure arm's use of 0x006F85B2's shared preamble: a live, armed, non-summon attacker
    /// (0x00679F10's summon test, then 0x006B3050's weapon band at slot 1 or 2) that stands in a
    /// walk sector (0x006CAAF0 reads its cell, 0x006D23A0 answers the cell table's sector word,
    /// which must be non-zero - RTS-01-123).
    fn attack_ready(&self, index: u16) -> bool {
        let Some(me) = self.figure(index) else {
            return false;
        };
        if !usable(me) || me.job.task == crate::figure::KIND_PET {
            return false;
        }
        if self.grid.sector(me.cell) == 0 {
            return false;
        }
        let armed = |w: &crate::figure::Weapon| w.min_range != 0 && w.max_range != 0;
        armed(&me.melee) || armed(&me.ranged)
    }

    /// Order `index` to talk to the figure `npc` (INPUT-01-05). The order is refused (nothing
    /// changes) while the figure is not a valid talk target ([`World::talk_target_valid`]).
    pub fn order_talk(&mut self, index: u16, npc: u16) {
        let _ = self.issue(
            index,
            crate::orders::Order::Talk { npc },
            crate::orders::OrderMode::Now,
        );
    }

    /// The talk validator's test of the figure `npc` (0x0069A020, DIALOG-01-27): it is in use and
    /// alive, and its job is one of the idle class (0x006E3940, the walking job 38 included): a
    /// figure that fights, casts or flees cannot be talked to, and the order is refused when it
    /// is given. The flag that marks a figure with a dialog ([`figure_flags::HAS_DIALOG`]) is the
    /// right click's own pick (`looting::classify`), not part of this test.
    pub fn talk_target_valid(&self, npc: u16) -> bool {
        self.figure(npc).is_some_and(|f| {
            usable(f) && (crate::job::is_idle_class(f.job.id.0) || f.job.id == JobId::GOTO)
        })
    }

    /// The scripted map object `object` when the player can talk to it (0x0069A020 / 0x006EED20,
    /// kind 3): the object exists and its record's flag byte has bit 8, which the original sets
    /// for an object whose script registers a dialog (INPUT-01-07; the retail Greyfell start
    /// save: the cave n4879 and the gravestones n3322-n3324 carry it, the cave n4802 and the
    /// gates, whose scripts hold no dialog, do not). OpenForce keeps the bit as
    /// [`crate::objects::MapObject::dialog`], set by the script host.
    pub fn talk_object(&self, object: u16) -> Option<&crate::objects::MapObject> {
        let o = self.map_objects.object(object)?;
        (o.script_id != 0 && o.dialog).then_some(o)
    }

    /// The talk object nearest `cell` within `radius` (Chebyshev), lowest id on a tie: the right
    /// click's pick of an object (the draw is above the anchor, so a click lands near it).
    pub fn talk_object_near(&self, cell: Cell, radius: u32) -> Option<u16> {
        self.map_objects
            .iter()
            .filter(|o| self.talk_object(o.id).is_some())
            .map(|o| (chebyshev(cell, o.cell), o.id))
            .filter(|(d, _)| *d <= radius)
            .min()
            .map(|(_, id)| id)
    }

    /// Order `index` to talk to the scripted map object `object` (INPUT-01-07, command 0xFD5 with
    /// a kind-3 target). The validator (0x0069A020) refuses an object that does not exist or is
    /// not a talk object ([`World::talk_object`]); nothing changes then.
    pub fn order_talk_object(&mut self, index: u16, object: u16) -> bool {
        if self.talk_object(object).is_none() {
            return false;
        }
        self.issue(
            index,
            crate::orders::Order::TalkObject { object },
            crate::orders::OrderMode::Now,
        )
    }

    /// Order `index` to cast `spell` at figure `target` (INPUT-01-08): walk into range first.
    pub fn order_cast(&mut self, index: u16, spell: u16, target: u16) {
        let _ = self.issue(
            index,
            crate::orders::Order::Cast {
                spell,
                target: crate::orders::CastTarget::Figure(target),
            },
            crate::orders::OrderMode::Now,
        );
    }

    /// Hand back the events recorded so far.
    pub fn take_events(&mut self) -> Vec<GameEvent> {
        std::mem::take(&mut self.handlers.events)
    }

    // ---- switching to a pending order ----------------------------------------------------

    /// FIG-JOB-04: the pending record becomes the current job.
    pub(crate) fn switch_pending(&mut self, index: u16) -> Switched {
        let Some(f) = self.figure(index) else {
            return Switched::No;
        };
        let talk_reach = self.rules.talk_reach;
        let next = f.next_job;
        let target = self.live_target(&next);
        let spell = self.cast_spell(&next);
        // An attack order uses the shot when the figure has one and the target is not beside it
        // (0x006E2A50, case 125); an order onto a building always walks and bashes
        // (COMBAT-01-14: next.action = 10000 even for a figure with a bow).
        let shoots = spell.is_none()
            && next.id == JobId::MANUAL_WALK_TO_TARGET
            && target.as_ref().is_some_and(|(_, t)| self.orders_shot(f, t));
        let ranged_range = if shoots { self.ranged_reach(f) } else { None };
        let object_cell = (next.id == JobId::WALK_TO_NPC && next.target.kind == 3)
            .then(|| self.map_objects.object(next.target.index).map(|o| o.cell))
            .flatten();
        // The goal stays the object's own (blocked) cell: the approach is the ring of 1..reach
        // cells around it (pathing mode 3), the same ring the arrival test measures. A
        // substitute free cell beside the object would move the ring and let the walk end up
        // to `reach` cells from that cell, i.e. beyond the reach from the object (r70).
        let old_job = self.figure(index).map(|f| f.job.id);
        if let Some(old) = old_job {
            self.release_on_reorder(index, old, next.id);
        }
        // Job 141's entry is claimed when the job starts (0x006DEA40: 0x006D9EC0 picks the
        // nearest free entry of the building, 0x006C84C0 writes it): every order path - the
        // player's Command::Issue, a script, the battle check and a queued order - spreads its
        // squad over the free entries instead of walking several figures to one cell.
        let claimed_entry = (next.id == JobId::WALK_TO_ATTACK_BUILDING && next.target.kind == 2)
            .then(|| self.claim_entry(next.target.index, index))
            .flatten();
        let Some(f) = self.figure_mut(index) else {
            return Switched::No;
        };
        let attack = (next.id == JobId::MANUAL_WALK_TO_TARGET
            || next.id == JobId::WALK_TO_ATTACK_BUILDING
            || next.id == JobId::WALK_TO_ATTACK_MONUMENT)
            && spell.is_none();
        let mut job = f.job;
        let old_flags = job.flags;
        job.id = next.id;
        job.flags = match next.id {
            // Running is the new order's choice: a walk order after a run walks (T-001 tick 5085).
            JobId::GOTO => (old_flags & !job_flags::RUN_MODE) | next.flags,
            // An attack or a cast runs to its target (FIG-JOB-05) with the manual-order bit; a
            // cast the battle AI starts carries `CHECK_BATTLE` instead (its jobs have 0xA0,
            // FIG-JOB-T3), so the figure keeps fighting afterwards (HERO-01-06).
            // Job 8 (the monument attack) carries the same run and manual bits as the building's.
            JobId::MANUAL_WALK_TO_TARGET
            | JobId::WALK_TO_ATTACK_BUILDING
            | JobId::WALK_TO_ATTACK_MONUMENT => {
                let manual = if next.flags & job_flags::CHECK_BATTLE != 0 {
                    0
                } else {
                    job_flags::MANUAL_HIT_TARGET
                };
                old_flags | next.flags | job_flags::RUN_MODE | manual
            }
            _ => old_flags | next.flags,
        } & !job_flags::MANUAL_JOB_CHANGE;
        // The attack-anything byte belongs to the order that carried it, and to no other: an
        // inherited bit from a finished order would let a later unforced attack through the
        // owner test (job.rs `ATTACK_ANYTHING`, RTS-01-121).
        job.flags =
            (job.flags & !job_flags::ATTACK_ANYTHING) | (next.flags & job_flags::ATTACK_ANYTHING);
        job.target = next.target;
        job.action_type = next.action_type;
        job.action_sub = next.action_sub;
        job.walking_mode = if next.id == JobId::MANUAL_WALK_TO_TARGET {
            1
        } else {
            next.walking_mode
        };
        job.walk_to = next.walk_to;
        if let Some(cell) = claimed_entry {
            job.walk_to = (cell.x, cell.y);
        }
        job.pathing_mode = match next.id {
            JobId::GOTO | JobId::WARRIOR_NOTHING => 1,
            // A building blow walks to its entry cell itself, the ring just outside the walls
            // (0x006E4240): a plain walk, not an approach ring around the entry that would stop
            // a cell short of it (COMBAT-01-14, melee44).
            JobId::WALK_TO_ATTACK_BUILDING | JobId::WALK_TO_ATTACK_MONUMENT => 1,
            JobId::MANUAL_WALK_TO_TARGET => 2,
            JobId::WALK_TO_NPC => 3,
            // The portal walk is a plain walk to the object's cell (INPUT-01-07, CAMPAIGN-01-05).
            crate::campaign::WALK_TO_PORTAL => 1,
            _ => job.pathing_mode,
        };
        // A talk to a map object walks to the object's cell (INPUT-01-07).
        if let Some(at) = object_cell {
            job.walk_to = (at.x, at.y);
        }
        if let Some((_, t)) = &target {
            // The target's cell is filled in for an attack (125: (1, 98, 45, 196)) and the walk
            // goal is that cell; talking walks to the cell without storing it in the target.
            if attack {
                job.target.x = t.cell.x;
                job.target.y = t.cell.y;
            }
            if attack || next.id == JobId::WALK_TO_NPC {
                job.walk_to = (t.cell.x, t.cell.y);
            }
        }
        f.job = job;
        // Every applied switch empties the previous record (0x006E2A50); a goto in walking mode
        // 2 stores itself there once its flags are set (below, the same body).
        f.previous_job = JobRecord::default();
        // The switch empties the base point for whatever it applies (0x006E2A50), as the order
        // cancel before it does (0x006FA3CE writes the zero cell through 0x006B67C0; a script
        // `Goto`, `DoCmdScriptGoto` 0x006FD07C, runs it in every goto mode). So no ordered figure
        // keeps a post to walk back to: a fight called off on the way stands it down where it is
        // (`stand_down`, 0x006F471A, starts no job 6 with an empty base point) and the walk goes
        // on. Otherwise a waypoint walker (`GdsDailyJobSequence.lua` issues `GotoNormal`)
        // returned to the cell of its first fight after every later one (SCRIPT-01-B3).
        f.destination = Cell::default();
        f.next_job = JobRecord::default();
        // The reach of the new action (PATH-01-T4): a blow 1..1, a cast 1..range, talk 1..3.
        if let Some(spell) = &spell {
            f.range_min = 1;
            f.range_max = u8::try_from(spell.max_range).unwrap_or(u8::MAX);
        } else if let (true, Some((min, max))) = (attack, ranged_range) {
            f.range_min = u8::try_from(min).unwrap_or(u8::MAX);
            f.range_max = u8::try_from(max).unwrap_or(u8::MAX);
            f.job.action_type = crate::figure::RANGED_ACTION;
        } else if attack {
            // The blow's reach is the melee weapon block's (0x006B3050, PATH-01-T4).
            let (min, max) = crate::battle::blow_reach(f);
            f.range_min = u8::try_from(min).unwrap_or(u8::MAX);
            f.range_max = u8::try_from(max).unwrap_or(u8::MAX);
        } else if next.id == JobId::WALK_TO_NPC {
            f.range_min = 1;
            f.range_max = talk_reach as u8;
        }
        enter_job_flags(f, next.id);
        if next.id == JobId::GOTO && f.job.walking_mode == 2 {
            f.previous_job = f.job;
        }
        if attack {
            f.flags |= figure_flags::AGGROED;
        }
        // A new order drops the old plan and restarts the step carry.
        f.path_code = crate::direction::PathCode::default();
        f.countdown_carry = 0;
        // A cast already inside its band is no distance shortcut here: the order starts job 125
        // and the walk's arrival test (the planner's goal stamp, 0x00750B96 / 0x0075083D via the
        // goal set) decides whether the figure is already on a goal cell - in range AND with
        // sight from the target - in this same pass (INPUT-01-08: 42 -> 103; ai225).
        match next.id {
            JobId::GOTO
            | JobId::MANUAL_WALK_TO_TARGET
            | JobId::WALK_TO_NPC
            | JobId::WALK_TO_ATTACK_MONUMENT => Switched::Walk,
            crate::campaign::WALK_TO_PORTAL => Switched::Walk,
            _ => Switched::Other,
        }
    }

    /// Take up the goto the previous record holds (0x006ECD60, FIG-JOB-04/-09): the record is
    /// copied over the current job, the countdown and the carries are zeroed and the handler runs
    /// again at once. The previous record stays, so the walk survives the next fight as well.
    /// `false` when no goto in walking mode 2 waits there.
    pub(crate) fn resume_previous_goto(&mut self, index: u16) -> bool {
        let waits = self
            .figure(index)
            .is_some_and(|f| f.previous_job.id == JobId::GOTO && f.previous_job.walking_mode == 2);
        if !waits {
            return false;
        }
        self.clear_route(index);
        if let Some(f) = self.figure_mut(index) {
            // The kind of the figure lives in the record's task byte: the figure's own stays.
            let task = f.job.task;
            f.job = JobRecord {
                task,
                ..f.previous_job
            };
            f.job.flags &= !job_flags::MANUAL_JOB_CHANGE;
            f.path_code = crate::direction::PathCode::default();
            f.countdown = 0;
            f.countdown_carry = 0;
            f.anim_length = 0;
            f.anim_carry = 0;
            f.flags |= figure_flags::REDO;
        }
        true
    }

    fn live_target(&self, job: &JobRecord) -> Option<(u16, Figure)> {
        if job.target.kind != 1 {
            return None;
        }
        self.figure(job.target.index)
            .map(|t| (job.target.index, t.clone()))
    }

    /// The spell of a cast order, if `job` is one.
    fn cast_spell(&self, job: &JobRecord) -> Option<SpellRow> {
        if job.id != JobId::MANUAL_WALK_TO_TARGET && job.id != JobId::PRE_CAST {
            return None;
        }
        // The action types from 10000 up are the weapons' (10000 the blow, 0x2711 the second
        // weapon's, 0x2712 the shot); a spell's type is below (0x00679F40).
        if job.action_type == 0 || job.action_type >= MELEE_ACTION {
            return None;
        }
        self.handlers.spells.row(job.action_sub).cloned()
    }

    // ---- the swing -------------------------------------------------------------------------

    /// Called each pass before the countdown is lowered: job 40 swings when the countdown is
    /// about to reach `ceil(0.4 * cycle)` (COMBAT-01-05).
    pub(crate) fn before_count(&mut self, index: u16) {
        let Some(f) = self.figure(index) else {
            return;
        };
        if f.job.id != JobId::HIT_TARGET
            || f.has_flag(figure_flags::REDO | figure_flags::FREEZED)
            || f.countdown == 0
        {
            return;
        }
        let swing_at = (u32::from(f.anim_length) * 4).div_ceil(10);
        if u32::from(f.countdown) - 1 == swing_at {
            match f.job.target.kind {
                2 => self.building_swing(index),
                // A monument or bindstone (0x006B7D70: the object arm of the blow).
                3 => self.monument_swing(index),
                _ => self.melee_swing(index),
            }
        }
    }

    /// A blow against a building (COMBAT-01-14, the kind-2 arm of the swing 0x006E0B00): the
    /// weapon roll without a hit roll, reduced by the attacker's strength and level alone
    /// (no armour term), the siege units' multiplier, then off the building's life.
    fn building_swing(&mut self, index: u16) {
        let Some(attacker) = self.figure(index).cloned() else {
            return;
        };
        let building = attacker.job.target.index;
        // An own building takes no blow from an **unforced** order (the listed deviation,
        // PARITY "Own buildings"): `World::own_building` is the same-owner test, and the order's
        // all byte is the way past it (owner 2026-11-30: "Allow for forced orders only"). The
        // byte rides the job record (`job_flags::ATTACK_ANYTHING`, RTS-01-121), so an AI or
        // script order without it and a fight the figure picked itself stay refused. A team-mate's
        // building is the engine's 0x006DA2C0 rule (clan byte, then race relation), not an own one.
        if attacker.job.flags & job_flags::ATTACK_ANYTHING == 0
            && self.own_building(index, building)
        {
            return;
        }
        // The swing's own guard (0x006E0B00): a building without life takes nothing; the cycle
        // end (job 40's handler) idles the attacker.
        if !self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health > 0)
        {
            return;
        }
        let ctx = SwingContext {
            attacker: index,
            target: building,
            chance: 100,
            min_damage: crate::battle::blow_block(&attacker).min_damage,
            max_damage: crate::battle::blow_block(&attacker).max_damage,
        };
        let raw = self.handlers.rolls.swing_building(&mut self.rng, &ctx);
        let answer = self.handlers.script.attack(
            index,
            building,
            crate::script_events::BLOW_BUILDING,
            100,
            raw,
            true,
        );
        let raw = answer.amount.unwrap_or(raw);
        let mut damage =
            crate::buildings::building_damage(attacker.stats.strength.max(), attacker.level, raw);
        // A dwarf building of a player who holds the construction-mastery upgrade takes a
        // third of the blow, before the siege multiplier (0x006D6D80 with 0x12, RTS-01-38).
        if let Some(rec) = self.rts.records.get(&building) {
            // The engine's dwarf rule: the race and the upgrade are the engine's keys (FACTION-01).
            if rec.owner != 0
                && self.engine_race(rec.race) == 2
                && self.has_upgrade(
                    rec.owner,
                    self.faction_upgrade(rec.race, crate::rts::upgrades::DWARF_THIRD_UPGRADE),
                )
            {
                damage = crate::rts::upgrades::dwarf_third(damage);
            }
        }
        let damage = damage.saturating_mul(crate::buildings::siege_multiplier(attacker.unit_id));
        self.handlers.events.push(GameEvent::BuildingHit {
            attacker: index,
            building,
            damage,
        });
        self.player_stats.building_attacker = attacker.owner;
        self.damage_building(building, damage);
        self.player_stats.building_attacker = 0;
    }

    /// Reload job 40's next cycle towards `anchor` (0x006E2740's melee entry, COMBAT-01-05/08/-11):
    /// the hand of the cycle (a dual wielder alternates the slot-1 and slot-3 weapons blow by
    /// blow and swings 25 % faster), the action's speed, the countdown and animation re-armed, and
    /// the blow's own mark. The cycle is the shot's (COMBAT-01-11): J40 stretched by the weapon
    /// speed, the fight speed and the race's `FightSpeed`.
    ///
    /// A cycle with a fractional part (a race other than 100) loads each cycle from it alone,
    /// except the first one after a walk, which adds the step carry the figure arrived with
    /// (T-001: a wolf's 23.40-tick cycle reloads 23 / 26214 every time). A whole cycle (the
    /// hero's 13.00 and 10.00) has the stored carry added every cycle (13 / 32516 and
    /// 10 / 55431 repeat).
    fn reload_swing(&mut self, index: u16, anchor: Cell) {
        if let Some(me) = self.figure_mut(index) {
            crate::battle::choose_blow_hand(me);
        }
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        let block = crate::battle::blow_block(&f);
        let speed = if f.dual_wields {
            u16::try_from(u32::from(block.speed) * 125 / 100).unwrap_or(u16::MAX)
        } else {
            block.speed
        };
        let cycle = self.attack_cycle(&f, speed);
        let measured = cycle & 0xFFFF != 0;
        let fresh = self.handlers.fresh_attack.remove(&index);
        let total = if fresh || !measured {
            cycle.saturating_add(u32::from(f.countdown_carry))
        } else {
            cycle
        };
        if let Some(f) = self.figure_mut(index) {
            face(f, anchor);
            f.countdown = u16::try_from(total >> 16).unwrap_or(u16::MAX);
            f.countdown_carry = (total & 0xFFFF) as u16;
            f.anim_length = u16::try_from(cycle >> 16).unwrap_or(u16::MAX);
            f.anim_carry = (cycle & 0xFFFF) as u16;
        }
        self.queue_blow(index, total);
        self.mark_blow(index);
    }

    /// A blow against a monument or bindstone (the kind-3 arm of the swing, 0x006B7D70 ->
    /// 0x00754CB0, RTS-01-48): the blow's own weapon damage - `random(max - min) + min` of the
    /// weapon block (SFSF's `objectDealDamage(..., weapon_damage, 0)`), with neither a hit roll
    /// nor the building reduction - comes off the slot's current power. A slot at 0 takes no blow
    /// (0x00755180) and an emptied one is reset by [`World::damage_monument`].
    fn monument_swing(&mut self, index: u16) {
        let Some(attacker) = self.figure(index).cloned() else {
            return;
        };
        let object = attacker.job.target.index;
        if !self.rts.monuments.get(&object).is_some_and(|m| m.power > 0) {
            return;
        }
        let block = crate::battle::blow_block(&attacker);
        let ctx = SwingContext {
            attacker: index,
            target: object,
            chance: 100,
            min_damage: block.min_damage,
            max_damage: block.max_damage,
        };
        let damage = self.handlers.rolls.swing_building(&mut self.rng, &ctx);
        self.damage_monument(object, damage);
    }

    fn melee_swing(&mut self, index: u16) {
        let Some(attacker) = self.figure(index).cloned() else {
            return;
        };
        let Some((target_index, target)) = self.live_target(&attacker.job) else {
            return;
        };
        if !usable(&target) {
            self.set_idle(index, IdleExit::Finished);
            return;
        }
        self.blow_at(index, target_index, 100);
        if self
            .figure(target_index)
            .is_none_or(|t| t.has_flag(figure_flags::DEAD))
        {
            self.set_idle(index, IdleExit::Finished);
        }
    }

    /// One blow of `index` on `target_index` at `percent` of the weapon roll
    /// (`Eng_figure_OnHit` 0x006E0B00's percent word: 100 the blow itself, 30 and 50 the
    /// delayed splash arms of 0x006E0120; the roll is scaled `(roll * percent + 50) / 100`
    /// before the modifiers). A target that is gone or unusable takes no blow and no roll.
    fn blow_at(&mut self, index: u16, target_index: u16, percent: u32) {
        let Some(attacker) = self.figure(index).cloned() else {
            return;
        };
        let Some(target) = self.figure(target_index).cloned() else {
            return;
        };
        if !usable(&target) {
            return;
        }
        // The counterattack set's word is drawn before the hit roll (0x006E0B00), whether or not
        // the blow lands then (ITEM-01-7).
        let turned = self.counterattack_word(&target);
        let chance = hit_chance_ctx(&attacker, &target, self.hit_context(index));
        let ctx = SwingContext {
            attacker: index,
            target: target_index,
            chance,
            min_damage: crate::battle::blow_block(&attacker).min_damage,
            max_damage: crate::battle::blow_block(&attacker).max_damage,
        };
        let roll = self.handlers.rolls.swing(&mut self.rng, &ctx);
        self.handlers
            .script
            .note_roll(self.handlers.rolls.last_hit_roll());
        let answer = self.handlers.script.attack(
            index,
            target_index,
            crate::script_events::BLOW_MELEE,
            chance,
            roll.raw,
            roll.hit,
        );
        let rolled = answer.amount.unwrap_or(roll.raw);
        let roll = SwingRoll {
            raw: u16::try_from((u32::from(rolled) * percent + 50) / 100).unwrap_or(u16::MAX),
            hit: answer.hit.unwrap_or(roll.hit),
        };
        let countered = roll.hit && turned;
        let mut damage = 0;
        if roll.hit {
            // The weapon's sharpness and the target race's blunt/slash sensitivities
            // (0x00717070; COMBAT-01-04, RACE-01-02), and the difficulty-2 owner-0 bonus
            // (RACE-01-18).
            let modifiers = self.damage_modifiers(&attacker, target.race, false);
            let monster_bonus = self.monster_damage_bonus(&attacker);
            damage = reduced_damage(&attacker, &target, roll.raw, modifiers, monster_bonus);
            if damage > 0 {
                // The hit may stop the target's cast, before anything else changes the amount
                // (0x6E10BE; FIG-JOB-31).
                self.break_cast(index, target_index);
                // The abilities of attacker and target and the attacker's critical set.
                damage = self.on_hit_phase(index, target_index, damage, true);
            }
        }
        if roll.hit && damage > 0 {
            damage = self
                .handlers
                .script
                .melee_hit(index, target_index, damage, countered);
        }
        self.handlers.events.push(GameEvent::Swing {
            attacker: index,
            target: target_index,
            chance,
            hit: roll.hit,
            raw: roll.raw,
            damage,
        });
        if !roll.hit {
            self.report_miss(index, target_index);
        }
        if damage == 0 {
            // A miss or a glance still provokes the target (COMBAT-01-03).
            self.provoke(index, target_index, 0);
        } else if countered {
            // Turned back on its maker (0x006E0B00's counterattack arm): the maker takes its own
            // roll against its **own** armour, without the abilities, from no source.
            let modifiers = self.damage_modifiers(&attacker, attacker.race, false);
            let monster_bonus = self.monster_damage_bonus(&attacker);
            let own = reduced_damage(&attacker, &attacker, roll.raw, modifiers, monster_bonus);
            self.deal_damage(0, index, own);
        } else {
            let back = self.riposte_share(target_index, damage);
            self.deal_damage(index, target_index, damage.saturating_sub(back));
            self.blow_answers(index, target_index);
            // The riposte comes from no source, so the attacker records nobody for it. The
            // engine calls it only when the share is not 0 (0x006E0B00 at 0x6E187F: `test ax, ax;
            // je`), so a target without Riposte posts no miss event on the attacker.
            if back != 0 {
                self.deal_damage(0, index, back);
            }
        }
        // The weapon's enchants are rolled for every hit, one the armour took whole included, and
        // after the damage: a target the blow killed takes none (0x006E0B00's common tail).
        if roll.hit {
            self.weapon_enchants(index, target_index, countered);
        }
    }

    /// The hurt event of a blow or a shot that missed (0x006E0B00 at 0x6E1001, event 0x19): posted
    /// at the roll, so a missed shot tells at its release. A hit the armour took whole posts none.
    pub(crate) fn report_miss(&mut self, attacker: u16, figure: u16) {
        self.handlers.events.push(GameEvent::FigureHurt {
            attacker,
            figure,
            damage: 0,
            lasting: false,
        });
    }

    /// The counterattack set's word (`Eng_figure_OnHit` 0x006E0B00, ITEM-01-7): one `rand(100)`
    /// for a target that wears the set, at the head of every blow and shot at it; below 11 the hit
    /// turns on its maker.
    pub(crate) fn counterattack_word(&mut self, target: &Figure) -> bool {
        target.set_bonus == crate::items::set_effect::COUNTERATTACK
            && self.rng.draw(100) < SET_CHANCE
    }

    /// A weapon hit that deals damage may stop its target's cast (0x006E0B00 at 0x6E10BE,
    /// FIG-JOB-31): only a target occupied with a cast (0x006E0770) in a job that may stop
    /// (0x006E3A40) is rolled for, one `rand(100)` against [`crate::combat::cast_break_chance`].
    /// The blow, the shot at its release and the splash arms all come through here; neither the
    /// unit nor the kind of the target matters.
    pub(crate) fn break_cast(&mut self, attacker: u16, target: u16) {
        let (Some(a), Some(t)) = (self.figure(attacker), self.figure(target)) else {
            return;
        };
        if !crate::spells::mind::cast_may_stop(&t.job) {
            return;
        }
        let chance = crate::combat::cast_break_chance(a.level, t.level);
        let roll = self.rng.draw(100);
        let seen = &mut self.handlers.cast_breaks;
        seen.rolls = seen.rolls.saturating_add(1);
        seen.percent_sum = seen.percent_sum.saturating_add(u32::from(chance));
        if roll <= chance {
            seen.stopped = seen.stopped.saturating_add(1);
            self.stop_cast(target);
        }
    }

    /// Take a figure out of its cast (0x006F0EF0 with job 3): the cast's effect ends (0x006E4590),
    /// the order is emptied and the figure idles. Nothing was paid yet - mana and recast belong to
    /// job 7, which no longer runs - so the figure may cast again at once.
    pub(crate) fn stop_cast(&mut self, target: u16) {
        self.end_cast_cue(target);
        self.set_idle(target, IdleExit::Finished);
    }

    /// End the effect a figure's cast shows (0x006E4590: the record in x-data 0xB, which only a
    /// figure that is not a tower's has). Jobs 103 and 43 only: the walk to a cast has none yet.
    pub(crate) fn end_cast_cue(&mut self, figure: u16) {
        let casting = self.figure(figure).is_some_and(|f| {
            matches!(f.job.id, JobId::PRE_CAST | JobId::CAST) && !f.has_flag(figure_flags::TOWER)
        });
        if casting {
            let tick = self.tick;
            self.visual_effects.stop_cast_of(figure, tick);
        }
    }

    /// Arm a job-40 cycle's delayed blow (0x006E2740 with flag 0, FIG-JOB-01): a record
    /// joins the queue at 60 % of the cycle's whole ticks (never below 1), for an owned,
    /// living figure. The blow itself lands through [`World::before_count`]'s swing; the
    /// queue's service fires the splash arms (below) and persists the record in chunk
    /// `0x27` as the engine's vector does.
    fn queue_blow(&mut self, index: u16, cycle_total: u32) {
        let Some(f) = self.figure(index) else {
            return;
        };
        if f.owner == 0xFFFF || f.has_flag(figure_flags::RESERVED_ONLY | figure_flags::DEAD) {
            return;
        }
        let ticks = ((cycle_total >> 16) * 60 / 100).max(1);
        self.delayed.push(crate::world::DelayedEvent {
            ticks: u16::try_from(ticks).unwrap_or(u16::MAX),
            figure: index,
            kind: 0,
            cell: 0,
        });
    }

    /// Service the delayed-event queue at the head of the figure pass (0x006E0120,
    /// FIG-JOB-01): kind-0 records count down and leave when due - the blow's own landing
    /// is [`World::before_count`]'s swing at the same tick, the splash arms fire here -
    /// and the compact pass drops every other kind unserved, as the engine's tail does.
    pub(crate) fn service_delayed(&mut self) {
        if self.delayed.is_empty() {
            return;
        }
        let records = std::mem::take(&mut self.delayed);
        let mut keep: Vec<crate::world::DelayedEvent> = Vec::with_capacity(records.len());
        for mut rec in records {
            if rec.kind != 0 {
                continue;
            }
            if rec.ticks == 1 {
                self.delayed_splash(rec.figure);
            } else {
                rec.ticks = rec.ticks.wrapping_sub(1);
                keep.push(rec);
            }
        }
        self.delayed = keep;
    }

    /// Mark the blow that was just armed (0x006E0830, the last step of 0x006E2740; FIG-JOB-T4):
    /// the dwarf Warrior (unit 0x4D5) with three or more enemies on the cells around it whirls,
    /// the orc Spearman (0x4DF) with one on either cell beside its facing swings wide. The mark
    /// stays for the whole blow, whoever steps up or falls while it swings; it picks the movie and
    /// nothing else. What the splash itself needs is [`World::service_delayed`]'s own count.
    pub(crate) fn mark_blow(&mut self, index: u16) {
        let mark = match self.blow_to_come(index) {
            Some(SpecialBlow::Whirlwind) => job_flags::ROUND_HIT,
            Some(SpecialBlow::Scythe) => job_flags::SCYTHE_HIT,
            None => 0,
        };
        if let Some(f) = self.figure_mut(index) {
            f.job.flags = f.job.flags & !job_flags::BLOW_MARKS | mark;
        }
    }

    /// The special blow the enemies beside the figure call for.
    fn blow_to_come(&self, index: u16) -> Option<SpecialBlow> {
        let f = self.figure(index)?;
        let enemy_at = |cell: Option<Cell>| {
            cell.is_some_and(|cell| {
                self.figures()
                    .any(|(_, g)| g.cell == cell && usable(g) && self.enemies(f, g))
            })
        };
        match f.unit_id {
            0x4D5 => {
                let around = (0..8u8)
                    .filter(|d| enemy_at(f.cell.step(Direction::new(*d))))
                    .count();
                (around > 2).then_some(SpecialBlow::Whirlwind)
            }
            0x4DF => [-1i8, 1]
                .into_iter()
                .any(|turn| enemy_at(f.cell.step(f.direction.turned(turn))))
                .then_some(SpecialBlow::Scythe),
            _ => None,
        }
    }

    /// The splash arms of a due record (0x006E0120): unit 1237 (0x4D5) strikes every
    /// hostile neighbour but its blow's target for 30 % when more than two hostiles stand
    /// around it, and unit 1247 (0x4DF) strikes both beside neighbours for 50 % when both
    /// hold a hostile. Only for an owned figure whose current action is the blow or the
    /// second blow (the engine's action words 10000 and 0x2711).
    fn delayed_splash(&mut self, index: u16) {
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        if f.owner == 0
            || !matches!(
                f.job.action_type,
                MELEE_ACTION | crate::figure::DUAL_WIELD_ACTION
            )
        {
            return;
        }
        let primary = if f.job.target.kind == 1 {
            f.job.target.index
        } else {
            0
        };
        let hostile_at = |world: &Self, cell: Cell| -> Option<u16> {
            world
                .figures()
                .filter(|(_, g)| g.cell == cell && usable(g))
                .map(|(h, _)| h)
                .find(|h| {
                    world
                        .figure(*h)
                        .is_some_and(|g| match world.battle.as_ref() {
                            Some(rules) => {
                                rules.hostile(&f, g, |m| world.master_race(m), |o| world.clan_of(o))
                            }
                            None => g.owner != 0 && f.owner != g.owner,
                        })
                })
        };
        match f.unit_id {
            1237 => {
                let mut victims = Vec::new();
                for d in 0..8u8 {
                    let dir = crate::direction::Direction::new(d);
                    let Some(cell) = f.cell.step(dir) else {
                        continue;
                    };
                    if let Some(h) = hostile_at(self, cell) {
                        victims.push(h);
                    }
                }
                if victims.len() > 2 {
                    for victim in victims {
                        if victim != primary {
                            self.blow_at(index, victim, 30);
                        }
                    }
                }
            }
            1247 => {
                let mut victims = Vec::new();
                for turn in [-1i8, 1] {
                    let Some(cell) = f.cell.step(f.direction.turned(turn)) else {
                        continue;
                    };
                    if let Some(h) = hostile_at(self, cell) {
                        victims.push(h);
                    }
                }
                if victims.len() > 1 {
                    for victim in victims {
                        self.blow_at(index, victim, 50);
                    }
                }
            }
            _ => {}
        }
    }

    /// A plain blow's damage from `source` to `target` (COMBAT-01-06): [`World::hurt`] with neither
    /// of the engine's two kind flags.
    pub fn deal_damage(&mut self, source: u16, target: u16, amount: u16) {
        self.hurt(
            source,
            target,
            amount,
            crate::spells::Blow::Melee,
            HurtNews::Plain,
        );
    }

    /// Every damage a figure takes (deal_damage 0x006F4A57, COMBAT-01-06): a blow, an arrow, a
    /// spell and a tick of a lasting one all pass here, so each of them draws the stagger's word
    /// (SPELL-01-35), tells the UI and loses a quarter to an elf's wood (RACE-01-19). In order:
    ///
    /// 1. an idle target reacts on its next pass;
    /// 2. the target's spells change the amount ([`World::damage_phase`]);
    ///
    /// An amount of 0 (as it came in or as the spells left it) is the miss event 0x19 and the
    /// tail: nothing is drawn or dealt, an unkillable figure is restored, the source still
    /// provokes the target and Feedback's return still goes back (0x006F4A57's zero branch,
    /// which stands after the spell walk).
    /// 3. what is left draws one word for the stagger, unless a tower's shooter dealt it;
    /// 4. Death Grasp may leave one life, its word drawn only for a deadly amount;
    /// 5. the wood of an elf takes a quarter;
    /// 6. the life word moves, an unkillable figure is restored;
    /// 7. both sides record it in their hate tables ([`World::record_damage`]);
    /// 8. Feedback returns its share;
    /// 9. death, or the stagger.
    pub(crate) fn hurt(
        &mut self,
        source: u16,
        target: u16,
        amount: u16,
        blow: crate::spells::Blow,
        news: HurtNews,
    ) {
        if self
            .figure(target)
            .is_none_or(|t| t.has_flag(figure_flags::DEAD))
        {
            return;
        }
        // The wake stands before the amount is even read (0x006F4A57's first statement):
        // even a blow that deals nothing makes an idle figure react on its next pass.
        self.wake_idle(target);
        // Dominate's break on either side (line 0xA5): this damage neither ends a hold nor
        // records any hate.
        let quiet = self.has_spell_line(target, DOMINATE_BREAK_LINE)
            || (self.figure(source).is_some_and(usable)
                && self.has_spell_line(source, DOMINATE_BREAK_LINE));
        // The target's spell walk stands before the zero test in the engine (0x006F4A57): the
        // shields, the hypnosis break and Feedback answer a hit that reaches 0 as well.
        let phase = self.damage_phase(source, target, amount, blow, quiet);
        let mut amount = phase.amount;
        if amount == 0 {
            // The zero branch posts the miss event 0x19 (0x006C3A60) and goes on at the tail:
            // no stagger, no word, no life, but the source still provokes the target (its aggro
            // and a tenth of nothing), unkillable is restored and Feedback's share goes back.
            self.handlers.events.push(GameEvent::FigureHurt {
                attacker: source,
                figure: target,
                damage: 0,
                lasting: news == HurtNews::Lasting,
            });
            self.unkillable_survives(target);
            if !quiet {
                self.record_damage(source, target, 0, true);
            }
            if let Some(back) = phase.returned {
                self.return_feedback(source, target, back);
            }
            return;
        }
        // `damage.phase` (SFSF linkDealDamageHandler): the mod chain on a spell blow, after the
        // engine's own phase and before the life word moves.
        if blow.is_spell() && amount != 0 {
            amount = self
                .handlers
                .script
                .spell_damage_phase(source, target, amount);
        }
        if news != HurtNews::Plain && amount != 0 {
            self.handlers.events.push(GameEvent::SpellDamage {
                caster: source,
                target,
                damage: amount,
            });
        }
        let staggers = amount != 0 && self.stagger_word(source, target, amount, blow, news);
        // The engine's events 5 / 0x1F, or 0x19 when nothing was left: the UI's message 104 and
        // the blood for the figure that was hit (RTS-01-72, EFFECT-02-09).
        if amount < SILENT_DAMAGE {
            self.handlers.events.push(GameEvent::FigureHurt {
                attacker: source,
                figure: target,
                damage: amount,
                lasting: news == HurtNews::Lasting,
            });
        }
        if let Some(chance) = phase.grasp {
            let life = self.figure(target).map_or(0, |t| {
                u16::try_from(t.stats.life.current().max(0)).unwrap_or(u16::MAX)
            });
            if life <= amount && u32::from(self.rng.draw(100)) <= chance {
                amount = life.saturating_sub(1);
            }
        }
        amount = self
            .figure(target)
            .map_or(amount, |t| self.forest_spirit_damage(t, amount));
        if amount != 0 {
            if let Some(t) = self.figure_mut(target) {
                apply_damage(t, amount);
            }
        }
        // The target's UNKILLABLE flag restores it before death is decided (COMBAT-01-06 step 8).
        self.unkillable_survives(target);
        let dead = self
            .figure(target)
            .is_some_and(|t| t.has_flag(figure_flags::DEAD));
        if !quiet {
            self.record_damage(source, target, amount, !dead);
        }
        if let Some(back) = phase.returned {
            self.return_feedback(source, target, back);
        }
        if dead {
            if self.dying_verdict(target, source, amount, blow) {
                return;
            }
            self.forget_enemy(target);
            self.on_death(target, source, blow, amount);
            self.handlers.events.push(GameEvent::Died {
                figure: target,
                killer: source,
            });
        } else if staggers {
            self.hit_reaction(target, source);
        }
    }

    /// Whether damage throws its target into the hit reaction (0x006F4A57, SPELL-01-35). One
    /// `rand(100)` (0x00717E70) is drawn for **every** damage that is left, a killing one and one
    /// without a source included, unless a tower's shooter (flag 0x20000) dealt it; unit 0x785 is
    /// never thrown by it. A figure about to meditate (a cast of line 0x84 that may still stop) is
    /// thrown whatever the word and whoever dealt it.
    fn stagger_word(
        &mut self,
        source: u16,
        target: u16,
        amount: u16,
        blow: crate::spells::Blow,
        news: HurtNews,
    ) -> bool {
        let shooter = self
            .figure(source)
            .is_some_and(|s| !s.is_free() && s.has_flag(figure_flags::TOWER));
        let life_max = self.figure(target).map_or(0, |t| t.stats.life.max());
        let thrown = !shooter
            && self
                .handlers
                .rolls
                .hit_reaction(&mut self.rng, source, target, amount, life_max);
        if !shooter {
            let kind = match blow {
                _ if news == HurtNews::Lasting => 3,
                _ if blow.is_spell() => 2,
                _ if blow.is_ranged() => 1,
                _ => 0,
            };
            if let Some(seen) = self.handlers.staggers.by_damage.get_mut(kind) {
                seen.rolls = seen.rolls.saturating_add(1);
                seen.thrown = seen.thrown.saturating_add(u32::from(thrown));
                // A chance above 0 for the smallest word means the share is inside the bands.
                if crate::effects::staggers(amount, life_max, 0) {
                    let p = u32::from(crate::effects::stagger_chance(amount, life_max));
                    seen.expected = seen.expected.saturating_add(p + 1);
                }
            }
        }
        self.figure(target).is_some_and(|t| {
            (thrown && t.unit_id != UNSTAGGERED_UNIT)
                || (t.job.action_type == MEDITATION_LINE
                    && crate::spells::mind::cast_may_stop(&t.job))
        })
    }

    /// Feedback sends its share of a spell back (0x006F4A57's tail): spell damage from the target
    /// to the source, after the hate and before the target's death.
    fn return_feedback(&mut self, source: u16, target: u16, back: crate::spells::damage::Returned) {
        let returns = source != 0
            && self
                .figure(source)
                .is_some_and(|f| crate::spells::alive(f) && !f.has_flag(figure_flags::TOWER));
        if returns {
            self.feedback_effect(target, source, back.spell);
            self.hurt(
                target,
                source,
                back.amount,
                crate::spells::Blow::Spell,
                HurtNews::Plain,
            );
        }
    }

    /// What the two tables keep of a damage (0x006F4A57's hate part): the target records its
    /// attacker ([`World::provoke_by_damage`]), a dying one too, whose table shares out the kill
    /// (`player_stats`); and while the target `survived`, the **attacker** adds a tenth of the same
    /// share for it (0x006B6AE0; T-001: the hero's own table grows with each of its blows). A
    /// source that is gone, dead, the target itself or a friend records nothing.
    fn record_damage(&mut self, source: u16, target: u16, amount: u16, survived: bool) {
        let (Some(s), Some(t)) = (self.figure(source), self.figure(target)) else {
            return;
        };
        if source == 0 || source == target || !usable(s) || self.friends(s, t) {
            return;
        }
        let max = u32::from(t.stats.life.max()).max(1);
        let tenth = u32::from(amount).min(max) * 10_000 / max / 10;
        self.provoke_by_damage(source, target, amount);
        if let Some(s) = self.figure_mut(source).filter(|_| survived) {
            crate::combat::add_hate(s, target, u16::try_from(tenth).unwrap_or(u16::MAX));
        }
    }

    /// An idle figure that is hit reacts on its next pass (0x006E3A90 and 0x00700910): jobs 1, 42,
    /// 106 and 140 wait one tick more at most.
    fn wake_idle(&mut self, index: u16) {
        if let Some(t) = self.figure_mut(index) {
            if matches!(t.job.id.0, 1 | 42 | 106 | 140) {
                t.countdown = 1;
            }
        }
    }

    /// Step 8 of the deal-damage path (0x006F4A57, after the life word is raised): a figure with
    /// the UNKILLABLE flag whose current life is below 10 % is restored to 90 % of its maximum and
    /// every other figure forgets it (0x006FAC2D), so the same blow cannot leave it dead.
    ///
    /// Returns whether the restore happened.
    pub(crate) fn unkillable_survives(&mut self, target: u16) -> bool {
        let restored = {
            let Some(t) = self.figure_mut(target) else {
                return false;
            };
            if t.flags & figure_flags::UNKILLABLE == 0
                || t.stats.life.max() == 0
                || t.stats.life.percent_left() >= crate::combat::UNKILLABLE_FLOOR_PERCENT
            {
                return false;
            }
            let max = t.stats.life.max();
            let restore =
                u32::from(max) * u32::from(crate::combat::UNKILLABLE_RESTORE_PERCENT) / 100;
            t.stats.life.used = max.saturating_sub(restore as u16);
            t.flags &= !figure_flags::DEAD;
            true
        };
        if restored {
            self.forget_attackers(target);
        }
        restored
    }

    /// `attacker` swung at, hit, or cast at `target` (COMBAT-01-03, -06 step 9): the target
    /// records the attacker in its hate table, and an idle target is told to react on its next
    /// pass (its countdown becomes 1).
    ///
    /// The hate write is gated on the two figures **not being friends** (`0x006FE953(src,tgt) == 0`,
    /// COMBAT-01-06 step 9): a friendly blow records nothing in either table. The idle reaction of
    /// step 1 stays unconditional - a friend's blow still wakes a sleeping figure.
    pub fn provoke(&mut self, attacker: u16, target: u16, damage: u16) {
        self.provoke_recording(attacker, target, damage, true);
    }

    /// [`World::provoke`] as the damage path calls it (0x006F4A57): nothing is recorded in an
    /// unkillable target's table for an owned attacker, nor in the table of a target in job 38
    /// or walking in mode 1 (SPELL-01-47). The idle target still wakes.
    pub(crate) fn provoke_by_damage(&mut self, attacker: u16, target: u16, damage: u16) {
        let refused = self
            .figure(attacker)
            .zip(self.figure(target))
            .is_some_and(|(a, t)| {
                (a.owner != 0 && t.has_flag(figure_flags::UNKILLABLE))
                    || crate::spells::ignores_provocation(t)
            });
        self.provoke_recording(attacker, target, damage, !refused);
    }

    fn provoke_recording(&mut self, attacker: u16, target: u16, damage: u16, record: bool) {
        let rules = self.rules;
        let friends = self
            .figure(attacker)
            .zip(self.figure(target))
            .is_some_and(|(a, t)| self.friends(a, t));
        if record && !friends {
            if let Some(t) = self.figure_mut(target) {
                record_attack(t, target, attacker, damage, &rules);
            }
        }
        self.wake_idle(target);
    }

    /// A figure died: nobody keeps it in a hate table any more and its spells end (0x006FF4DA).
    pub(crate) fn forget_enemy(&mut self, dead: u16) {
        self.forget_attackers(dead);
        self.release_spells_on(dead);
        // A dead titan revokes its purchase while its advancement is held (0x006FF4DA ->
        // 0x00726800, RTS-01-37).
        self.titan_fell(dead);
    }

    /// Every figure drops `target` from its hate table; a figure whose job targeted it stands
    /// idle (the hate-entry removal and job release of 0x006FAC2D, the unkillable restore, and
    /// the first half of the death clean-up 0x006FF4DA).
    pub(crate) fn forget_attackers(&mut self, target: u16) {
        for f in self.figures_mut() {
            for e in f.hate.iter_mut().filter(|e| e.figure == target) {
                *e = HateEntry::default();
            }
        }
        self.release_targeters(target);
    }

    /// A hit throws a hero, the avatar, a warrior or a pet (kinds 9 to 12) into job 111 for 3
    /// ticks, entered at once, before the figure's own pass of the tick (0x006F4A57, SPELL-01-35).
    /// Any job that may stop (0x006E3A40) and is no walk, work or door job (0x006E3DE0) gives way:
    /// the blow, the aim of a shot and a cast before its resolve, which are lost, as well as the
    /// idle jobs. The recovery after a shot (74) and the resolve of a cast (7, 138) stand.
    pub fn hit_reaction(&mut self, index: u16, attacker: u16) {
        let dwell = self.jobs.dwell(JobId::CRITICAL_HIT);
        let Some(job) = self
            .figure(index)
            .filter(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
            .filter(|f| (9..=12).contains(&f.job.task))
            .map(|f| f.job.id)
        else {
            return;
        };
        if job == JobId::CRITICAL_HIT || !crate::world::stagger_allowed(job) {
            return;
        }
        let casts = self
            .figure(index)
            .is_some_and(|f| crate::spells::mind::cast_may_stop(&f.job));
        let seen = &mut self.handlers.staggers;
        let count = if casts {
            &mut seen.casts
        } else if job == crate::ranged::AIM {
            &mut seen.aims
        } else {
            &mut seen.others
        };
        *count = count.saturating_add(1);
        // Leaving a cast ends what it shows (0x006E4590); leaving a blow marks its splash record
        // so that the queue drops it (0x006E56D0 -> 0x006E0A80).
        self.end_cast_cue(index);
        if job == JobId::HIT_TARGET {
            if let Some(rec) = self.delayed.iter_mut().find(|r| r.figure == index) {
                rec.kind = 1;
            }
        }
        let bare = self.battle.is_none();
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        f.job.id = JobId::CRITICAL_HIT;
        // Only the run bit survives; the target is dropped.
        f.job.flags &= job_flags::RUN_MODE;
        f.job.target = JobTarget::default();
        f.countdown = dwell;
        f.anim_length = dwell;
        f.anim_carry = 0;
        f.path_code = crate::direction::PathCode::default();
        // Only a world without the battle's rules has to remember whom to turn on.
        if bare && attacker != 0 {
            self.handlers.resume.insert(index, attacker);
        }
    }

    /// Job 111 expired: the figure's routine job with a second round in this very pass
    /// (0x006F14B0's case 0x6F: the base dispatch, then the REDO flag), so the battle check picks
    /// the next action itself: the blow, the shot, a cast, a chase or the retreat (FIG-JOB-04;
    /// T-001 shows 111 -> 40, 39 and 38). A world without the battle's rules has no check; there
    /// the figure fights on against its attacker.
    pub(crate) fn critical_hit(&mut self, index: u16) {
        if self.battle.is_some() {
            self.set_idle(index, IdleExit::Finished);
            if let Some(f) = self.figure_mut(index) {
                f.flags |= figure_flags::REDO;
            }
            return;
        }
        let resume = self.handlers.resume.remove(&index);
        match resume.filter(|t| self.figure(*t).is_some_and(usable)) {
            // The battle AI's decision first asks whether to fall back (T-001: 111 -> 38 with
            // RETREATING for figures 212 and 68; AI-01-20).
            Some(_) if self.retreat_check(index) => {
                // Decided, but nowhere to run: the stagger simply ends.
                if self
                    .figure(index)
                    .is_some_and(|f| f.job.id == JobId::CRITICAL_HIT)
                {
                    self.set_idle(index, IdleExit::Finished);
                }
            }
            Some(target) => {
                // A monster whose attacker has stepped out of reach runs after it (T-001: 111 ->
                // 39 for monsters, 111 -> 40 for the hero).
                let there = self.figure(target).map(|t| t.cell);
                let chase = self
                    .figure(index)
                    .zip(there)
                    .filter(|(f, cell)| {
                        f.owner == 0
                            && !crate::battle::in_blow_reach(f, distance_squared(f.cell, *cell))
                    })
                    .map(|(_, cell)| cell);
                match chase {
                    Some(cell) => self.begin_auto_hunt(index, target, cell),
                    None => self.begin_auto_attack(index, target),
                }
            }
            None => self.set_idle(index, IdleExit::Finished),
        }
    }

    /// Start fighting `target` without an order, as the battle check does: job 40 with mode 0 and
    /// no stored cell (INPUT-01-04); the cycle begins in this pass.
    pub fn begin_auto_attack(&mut self, index: u16, target: u16) {
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        f.job.id = JobId::HIT_TARGET;
        f.job.target = JobTarget {
            kind: 1,
            index: target,
            x: 0,
            y: 0,
        };
        f.job.walking_mode = 0;
        // The blow is the action of the job (10000, sub 1, as the attack order's record carries
        // it). A spell or a shot the figure fought with before must not stay in the record of a
        // melee job: the record would name a spell the figure is not casting.
        f.job.action_type = MELEE_ACTION;
        f.job.action_sub = 1;
        enter_job_flags(f, JobId::HIT_TARGET);
        f.flags |= figure_flags::REDO;
    }

    // ---- 125 ManualWalkToTarget, 39 HuntTarget -----------------------------------------------

    /// Job 125 ManualWalkToTarget: walk the approach (pathing mode 2) and begin the action on
    /// the walk's **arrival**, the planner's already-on-a-goal-cell answer 0x20 (0x00722180 ->
    /// 0x006D1C01: the start cell carries the goal stamp, so the figure stands in range and in
    /// sight of the target). The engine has no distance test: with a stored plan the figure
    /// walks the plan to its end, and only a fresh plan sees the stamp (0x007693A0 sets the
    /// job's walk cell to the figure and REDO; the arrival dispatch then takes the job's
    /// action). Arrival: a cast starts job 103 at the figure target or the map position, a shot
    /// job 71, a blow job 40. A target that is gone ends the order; no goal cell is NoWay.
    pub(crate) fn manual_walk_turn(&mut self, index: u16, planner: &mut dyn crate::world::Planner) {
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        let spell = self.cast_spell(&f.job);
        // A cast at a map position: the goal is the position itself (the goal set is built
        // around that cell; kinds 4 and 5 carry it in the target words).
        if spell
            .as_ref()
            .is_some_and(|_| matches!(f.job.target.kind, 4 | 5))
        {
            let at = Cell::new(f.job.target.x, f.job.target.y);
            if let Some(me) = self.figure_mut(index) {
                me.job.walk_to = (at.x, at.y);
            }
            match self.walk_step(index, planner) {
                crate::collision::Walked::Moving => {}
                crate::collision::Walked::Arrived => {
                    if let Some(me) = self.figure_mut(index) {
                        begin_pre_cast(me, at);
                    }
                }
                crate::collision::Walked::NoWay => self.walk_failed(index),
            }
            return;
        }
        let Some((_, target)) = self.live_target(&f.job).filter(|(_, t)| usable(t)) else {
            self.set_idle(index, IdleExit::Finished);
            return;
        };
        let is_cast = spell.is_some();
        match self.walk_step(index, planner) {
            crate::collision::Walked::Moving => {}
            crate::collision::Walked::Arrived => {
                if is_cast {
                    if let Some(me) = self.figure_mut(index) {
                        begin_pre_cast(me, target.cell);
                    }
                } else if f.job.action_type == crate::figure::RANGED_ACTION {
                    let at = f.job.target.index;
                    self.begin_ranged(index, at);
                    if let Some(me) = self.figure_mut(index) {
                        me.job.flags |= job_flags::MANUAL_HIT_TARGET;
                        me.job.pathing_mode = 1;
                        me.job.walk_to = (me.cell.x, me.cell.y);
                    }
                } else {
                    if let Some(me) = self.figure_mut(index) {
                        face(me, target.cell);
                        me.job.id = JobId::HIT_TARGET;
                        me.job.pathing_mode = 1;
                        me.job.walk_to = (me.cell.x, me.cell.y);
                        me.path_code = crate::direction::PathCode::default();
                        enter_job_flags(me, JobId::HIT_TARGET);
                        me.flags |= figure_flags::REDO;
                    }
                    self.handlers.fresh_attack.insert(index);
                }
            }
            crate::collision::Walked::NoWay => self.walk_failed(index),
        }
        // A cast order keeps no goal while it walks (0x007693A0 stores the figure's own cell on
        // arrival, which begin_pre_cast does too): the stored walk cell is cleared again.
        if is_cast {
            if let Some(me) = self.figure_mut(index) {
                if me.job.id == JobId::MANUAL_WALK_TO_TARGET {
                    me.job.walk_to = (0, 0);
                }
            }
        }
    }

    /// Before the walk step of job 141 (WalkToAttackBuilding, COMBAT-01-14): the blows begin
    /// when the figure stands on the access cell or within the blow's reach of it (the approach
    /// walk stops at the first goal cell in reach, PATH-01-T4); a fallen target idles the
    /// attacker. Returns whether the walk step should run.
    pub(crate) fn attack_building_pre(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index).cloned() else {
            return false;
        };
        let building = f.job.target.index;
        if !self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health > 0)
        {
            self.set_idle(index, IdleExit::Finished);
            return false;
        }
        let at = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
        // The blow starts on the entry cell and nowhere else: the walk's arrival (0x007693A0's
        // job 141 -> 40 switch) is the figure standing on its walk goal, the entry cell it
        // claimed (0x006DEA40: 0x006D9EC0 picks, 0x006C84C0 claims, 0x006E3660 walks there). The
        // engine reads no weapon band here (COMBAT-01-R37-melee44-1).
        let in_reach = f.cell == at;
        if in_reach {
            if let Some(f) = self.figure_mut(index) {
                face(f, at);
                f.job.id = JobId::HIT_TARGET;
                f.job.pathing_mode = 1;
                f.path_code = crate::direction::PathCode::default();
                enter_job_flags(f, JobId::HIT_TARGET);
                f.flags |= figure_flags::REDO;
            }
            self.handlers.fresh_attack.insert(index);
            return false;
        }
        true
    }

    /// Before the walk step of job 8 (WalkToAttackMonument, RTS-01-48): the blows begin when the
    /// figure stands on the approach cell or within its weapon's band of it; a stone without power
    /// (destroyed, or claimed at 0) idles the attacker and a stone that is gone idles it too.
    /// Returns whether the walk step should run.
    pub(crate) fn attack_monument_pre(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index).cloned() else {
            return false;
        };
        let object = f.job.target.index;
        if !self.rts.monuments.get(&object).is_some_and(|m| m.power > 0) {
            self.set_idle(index, IdleExit::Finished);
            return false;
        }
        let at = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
        // The blow starts on the slot cell and nowhere else (0x006DEB30 walks the figure to the
        // slot it took; the arrival switch 0x007693A0 is job 8 -> 40; COMBAT-01-R37-melee44-2).
        let in_reach = f.cell == at;
        if in_reach {
            if let Some(f) = self.figure_mut(index) {
                face(f, at);
                f.job.id = JobId::HIT_TARGET;
                f.job.pathing_mode = 1;
                f.path_code = crate::direction::PathCode::default();
                enter_job_flags(f, JobId::HIT_TARGET);
                f.flags |= figure_flags::REDO;
            }
            self.handlers.fresh_attack.insert(index);
            return false;
        }
        true
    }

    /// Job 39 HuntTarget: the same arrival as job 125 (0x007693A0's walk handler, job 39): the
    /// walk ends when a fresh plan finds the figure on a goal cell of the weapon band; a shot
    /// aims at once (job 71), a blow starts job 40. A distance in reach with a stored plan is
    /// not an arrival - the plan is walked to its end.
    pub(crate) fn hunt_turn(&mut self, index: u16, planner: &mut dyn crate::world::Planner) {
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        let Some((_, _target)) = self.live_target(&f.job).filter(|(_, t)| usable(t)) else {
            self.set_idle(index, IdleExit::Finished);
            return;
        };
        match self.walk_step(index, planner) {
            crate::collision::Walked::Moving => {}
            crate::collision::Walked::Arrived => {
                if f.job.action_type == crate::figure::RANGED_ACTION {
                    let at = f.job.target.index;
                    let manual = f.job.flags & job_flags::MANUAL_HIT_TARGET;
                    self.begin_ranged(index, at);
                    if let Some(me) = self.figure_mut(index) {
                        me.job.flags |= manual;
                    }
                } else {
                    if let Some(me) = self.figure_mut(index) {
                        me.job.id = JobId::HIT_TARGET;
                        me.path_code = crate::direction::PathCode::default();
                        enter_job_flags(me, JobId::HIT_TARGET);
                        me.flags |= figure_flags::REDO;
                    }
                    self.handlers.fresh_attack.insert(index);
                }
            }
            crate::collision::Walked::NoWay => self.walk_failed(index),
        }
    }

    pub(crate) fn start_hunt(&mut self, index: u16, target: Cell) {
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        f.job.id = JobId::HUNT_TARGET;
        if f.job.action_type == crate::figure::RANGED_ACTION {
            f.job.action_type = MELEE_ACTION;
        }
        // The goal set is the blow's own reach band (0x006B3050/0x0075E0D4), not a constant:
        // a spear's 1..2 stops the hunt at two cells (COMBAT-01-10).
        let (min, max) = crate::battle::blow_reach(f);
        f.range_min = u8::try_from(min).unwrap_or(u8::MAX);
        f.range_max = u8::try_from(max).unwrap_or(u8::MAX);
        f.job.pathing_mode = 2;
        f.job.walking_mode = 0;
        f.job.walk_to = (target.x, target.y);
        enter_job_flags(f, JobId::HUNT_TARGET);
        f.path_code = crate::direction::PathCode::default();
        f.countdown_carry = 0;
        // The step toward the target is taken in this pass.
        f.flags |= figure_flags::REDO;
    }

    // ---- 40 HitTarget ------------------------------------------------------------------------

    /// Job 40 at the end of a cycle (COMBAT-01-05): fight on, chase a target that stepped out of
    /// the blow's band (a manual order walks after it at once, an automatic fight goes through the
    /// check's decision, FIG-JOB-56), or stand down.
    pub(crate) fn hit_target(&mut self, index: u16) {
        // The cycle ran out: its mark goes with it (0x006F14B0, case 0x28), and the next blow
        // takes its own as it is armed.
        if let Some(f) = self.figure_mut(index) {
            f.job.flags &= !job_flags::BLOW_MARKS;
        }
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        // A building target (COMBAT-01-14): fight on while it stands; when it fell, idle (the
        // blows do nothing against a building without life, so the fight ends at the cycle end).
        // The building never moves, so there is no reach check — only the cycle reload.
        if f.job.target.kind == 2 {
            if !self
                .rts
                .records
                .get(&f.job.target.index)
                .is_some_and(|r| r.health > 0)
            {
                self.set_idle(index, IdleExit::Finished);
                return;
            }
            let anchor = self
                .rts
                .records
                .get(&f.job.target.index)
                .map(|r| r.cell)
                .unwrap_or_default();
            self.reload_swing(index, anchor);
            return;
        }
        // A monument or bindstone target (0x006B7D70's object arm): fight on while the slot holds
        // power, idle once it is emptied and its owner cleared. The stone never moves, so there is
        // no reach check - only the cycle reload, as for a building (RTS-01-48).
        if f.job.target.kind == 3 {
            let Some(m) = self.rts.monuments.get(&f.job.target.index) else {
                self.set_idle(index, IdleExit::Finished);
                return;
            };
            if m.power == 0 {
                self.set_idle(index, IdleExit::Finished);
                return;
            }
            let anchor = m.cell;
            self.reload_swing(index, anchor);
            return;
        }
        let Some((_, target)) = self.live_target(&f.job).filter(|(_, t)| usable(t)) else {
            self.set_idle(index, IdleExit::Finished);
            return;
        };
        // A fight the battle AI started ends when its target became a VIP: the VIP command
        // (0x006FCF14 -> 0x006FAC2D) wipes it from every hate table, and the battle AI never
        // ranks a VIP (0x0075E982, 0x0075B7CE). Draft: the engine's cycle-end re-check is read
        // from those, not from the job 40 handler itself (RTS-01-17). The refusal calls the
        // group give-up's body (0x0075A930 -> 0x007642D2) when the fight is not a manual order:
        // the checker and its friends lose their action-target bytes (no rule reads them,
        // AI-01-30) and the checker falls idle - the friends keep their fights.
        if f.job.flags & job_flags::MANUAL_HIT_TARGET == 0 && target.has_flag(figure_flags::VIP) {
            self.give_up_targets(index);
            self.set_idle(index, IdleExit::Finished);
            return;
        }
        if !crate::battle::in_blow_reach(&f, distance_squared(f.cell, target.cell)) {
            if f.job.flags & job_flags::MANUAL_HIT_TARGET != 0 {
                if f.shoots {
                    // A figure with a bow chooses its action again by the distance
                    // (COMBAT-01-10).
                    self.engage_manual(index);
                } else {
                    self.start_hunt(index, target.cell);
                }
            } else {
                // The target stepped out of the blow's band: the check that runs at the cycle end
                // decides (FIG-JOB-56, 0x0075BB20) - the ordinary score picks again (the current
                // target's rank doubled, 0x0075E982), a winner in the band is blown, one outside
                // it is chased again while the figure may move and the target stands inside the
                // 40-cell leash, and only otherwise does the stand-down run (0x007607A7). The
                // engine's own job-40 cycle end does nothing (job 40 has no handler, FIG-JOB-03).
                self.repick_at_cycle_end(index);
            }
            return;
        }
        self.reload_swing(index, target.cell);
    }

    // ---- 110 WalkToNPC -----------------------------------------------------------------------

    /// Before the walk step of job 110: stop three cells from the figure and start the dialog
    /// three ticks later (DIALOG-01-08).
    pub(crate) fn walk_to_npc_pre(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index).cloned() else {
            return false;
        };
        if f.job.target.kind == 3 {
            return self.walk_to_object_pre(index, &f);
        }
        let Some((npc, target)) = self.live_target(&f.job).filter(|(_, t)| usable(t)) else {
            self.set_idle(index, IdleExit::Talked);
            return false;
        };
        if chebyshev(f.cell, target.cell) > self.rules.talk_reach {
            return true;
        }
        self.set_idle(index, IdleExit::Talked);
        // The target began to fight (or flee) while the avatar walked up: it is no talk target
        // any more (0x0069A020, DIALOG-01-27) and no dialog starts.
        if !self.talk_target_valid(npc) {
            return false;
        }
        self.handlers.dialogs.push(ScheduledDialog {
            due: self.tick + self.rules.dialog_delay,
            avatar: index,
            npc,
            object: None,
        });
        false
    }

    /// Job 110 on a map object (0x006EED20, kind 3): an object that is gone or no longer a talk
    /// object ends the job; within `combat.talk_reach` the avatar stops and the dialog starts as it
    /// does for a figure.
    fn walk_to_object_pre(&mut self, index: u16, f: &Figure) -> bool {
        let object = f.job.target.index;
        let Some(at) = self.talk_object(object).map(|o| o.cell) else {
            self.set_idle(index, IdleExit::Talked);
            return false;
        };
        if chebyshev(f.cell, at) > self.rules.talk_reach {
            return true;
        }
        self.set_idle(index, IdleExit::Talked);
        self.handlers.dialogs.push(ScheduledDialog {
            due: self.tick + self.rules.dialog_delay,
            avatar: index,
            npc: 0,
            object: Some(object),
        });
        false
    }

    /// Start the dialogs that are due: the figure gets the dialog flags (DIALOG-01-06/-08).
    pub fn run_scheduled(&mut self) {
        let tick = self.tick;
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.handlers.dialogs)
            .into_iter()
            .partition(|d| d.due <= tick);
        self.handlers.dialogs = later;
        for d in due {
            if let Some(object) = d.object {
                let found = self.talk_object(object).map(|o| (o.script_id, o.cell));
                let script_id = found.map_or(0, |(id, _)| id);
                if let Some((_, cell)) = found {
                    // The avatar turns to the object it talks to (DIALOG-01-19), as it does to
                    // an NPC.
                    self.face_cell(d.avatar, cell);
                }
                if script_id != 0 {
                    self.handlers.events.push(GameEvent::ObjectDialogStarted {
                        avatar: d.avatar,
                        object,
                        script_id,
                    });
                }
                continue;
            }
            // The target may have turned to a fight during the delay (DIALOG-01-27).
            if !self.talk_target_valid(d.npc) {
                continue;
            }
            if let Some(npc) = self.figure_mut(d.npc) {
                // The main-quest mark is the scripts' (`SetDialogType`, DIALOG-01-07): talking
                // does not set it.
                npc.flags |= figure_flags::HAS_DIALOG
                    | figure_flags::CUR_ACTIVE_DIALOG
                    | figure_flags::IS_TALKING;
            }
            self.handlers.events.push(GameEvent::DialogStarted {
                avatar: d.avatar,
                npc: d.npc,
            });
        }
    }

    // ---- the cast chain ----------------------------------------------------------------------

    /// Job 103 (PreCast): test the mana, then wind up for `ticks - 6` (SPELL-01-05).
    pub(crate) fn pre_cast(&mut self, index: u16) {
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        let Some(spell) = self.handlers.spells.row(f.job.action_sub).cloned() else {
            self.set_idle(index, IdleExit::Finished);
            return;
        };
        if !self.handlers.no_mana
            && f.stats.mana.current() < i32::from(self.handlers.spells.mana_cost(&f, &spell))
        {
            self.handlers.events.push(GameEvent::CastRefused {
                caster: index,
                spell: spell.id,
            });
            self.set_idle(index, IdleExit::Finished);
            return;
        }
        let wind = cast_windup_ticks(
            spell.cast_ms,
            f.stats.cast_speed.max(),
            self.rules.cast_windup_constant,
        );
        let answer = self
            .handlers
            .script
            .cast(index, spell.id, spell.line, f.job.target, wind);
        if answer.cancel {
            self.set_idle(index, IdleExit::Finished);
            return;
        }
        let wind = answer.windup.filter(|w| *w >= 1).unwrap_or(wind);
        // Casting ends the caster's Invisibility or Feign Death (`spells/illusion.rs`).
        self.reveal_caster(index);
        // The cast's effect covers the wind-up and the rest of the cast; it is on the caster,
        // source and target alike (0x006EC750, EFFECT-01-12). The engine makes this record only
        // for a figure that is not a tower's shooter: a tower's shot has no cast cue.
        if f.flags & crate::figure::figure_flags::TOWER == 0 {
            self.add_visual_effect(
                crate::effects::kind::SPELL_CAST,
                spell.id,
                crate::effects::EffectAt::Figure(index),
                crate::effects::EffectAt::Figure(index),
                u32::from(wind) + self.rules.cast_windup_constant,
            );
        }
        if let Some(f) = self.figure_mut(index) {
            f.job.id = JobId::CAST;
            f.countdown = wind;
            f.anim_length = wind;
            f.countdown_carry = 0;
            f.anim_carry = 0;
        }
    }

    /// Job 43 (Cast) done: the effect travels for the job table's dwell of job 7: a resolve
    /// effect to a figure other than the caster, a self resolve on the caster (SPELL-01-05).
    pub(crate) fn cast_done(&mut self, index: u16) {
        let dwell = self.jobs.dwell(JobId::CAST_RESOLVE);
        if let Some(f) = self.figure(index) {
            let target = f.job.target;
            let own = target.kind == 1 && target.index == index;
            let kind = if own {
                crate::effects::kind::SPELL_RESOLVE_SELF
            } else {
                crate::effects::kind::SPELL_RESOLVE
            };
            let spell = f.job.action_sub;
            self.add_visual_effect(
                kind,
                spell,
                crate::effects::EffectAt::Figure(index),
                effect_target(&target),
                u32::from(dwell),
            );
        }
        if let Some(f) = self.figure_mut(index) {
            f.job.id = JobId::CAST_RESOLVE;
            f.countdown = dwell;
            f.anim_length = dwell;
            f.countdown_carry = 0;
            f.anim_carry = 0;
        }
    }

    /// Job 7 (CastPreResolve) done (0x006E7170): pay the mana, add the spell to the spell table
    /// (its handler runs in this tick's spell pass), note the recast, and enter 138
    /// (SPELL-01-05/-06). Too little mana sends message 0x21 but, as in the engine, the spell is
    /// still added; job 103 is what stops a cast without mana.
    pub(crate) fn cast_pre_resolve(&mut self, index: u16) {
        let Some(caster) = self.figure(index).cloned() else {
            return;
        };
        let Some(spell) = self.handlers.spells.row(caster.job.action_sub).cloned() else {
            self.set_idle(index, IdleExit::Finished);
            return;
        };
        if !self.handlers.no_mana {
            let cost = self.handlers.spells.mana_cost(&caster, &spell);
            if caster.stats.mana.current() < i32::from(cost) {
                self.handlers.events.push(GameEvent::CastRefused {
                    caster: index,
                    spell: spell.id,
                });
            } else {
                if let Some(f) = self.figure_mut(index) {
                    let used = f.stats.mana.used.saturating_add(cost);
                    f.stats.mana.set_used(used);
                }
                self.handlers.events.push(GameEvent::ManaPaid {
                    caster: index,
                    amount: cost,
                });
            }
        }
        let target = SpellTarget {
            kind: caster.job.target.kind,
            figure: caster.job.target.index,
            x: caster.job.target.x,
            y: caster.job.target.y,
        };
        // A dispel on the caster keeps it from casting that kind of aura (`spells/magic.rs`).
        if self.aura_blocked(index, spell.line) {
            self.add_visual_effect(
                crate::effects::kind::SPELL_TARGET_RESISTED,
                spell.id,
                crate::effects::EffectAt::Figure(index),
                crate::effects::EffectAt::Figure(index),
                10,
            );
        } else {
            self.handlers.spell_origin = spell_origin::CAST;
            self.add_spell(spell.id, SpellTarget::figure(index), target);
            self.handlers.spell_origin = spell_origin::EFFECT;
        }
        self.stamp_recast(index, spell.id, matches!(caster.job.task, 9 | 10));
        // Only the aura lines 0x94..=0x96 cast by a non-player order enter job 81 instead of
        // 138, for `Params[0]` ms (0x006E7170 tail, SPELL-01-05). "Player order" is the job
        // record's task byte (+2) being 9 or 10 (0x006E7170 reads it with 0x006C4DD0; the
        // action type 0x94..0x96 is the order's spell line, `Order::Cast`).
        if (0x94..=0x96).contains(&caster.job.action_type) && !matches!(caster.job.task, 9 | 10) {
            let ticks = (spell.param(0).saturating_mul(10) / 1000).min(u32::from(u16::MAX)) as u16;
            if let Some(f) = self.figure_mut(index) {
                f.job.id = JobId::MELEE_ABILITY;
                f.countdown = ticks;
                f.anim_length = ticks;
                f.countdown_carry = 0;
                f.anim_carry = 0;
            }
            self.handlers.events.push(GameEvent::MeleeAbility {
                figure: index,
                spell: spell.id,
                line: spell.line,
                ticks,
            });
            return;
        }
        let dwell = self.jobs.dwell(JobId::CAST_POST_RESOLVE);
        if let Some(f) = self.figure_mut(index) {
            f.job.id = JobId::CAST_POST_RESOLVE;
            f.countdown = dwell;
            f.anim_length = dwell;
            f.countdown_carry = 0;
            f.anim_carry = 0;
        }
    }

    /// Job 138 (CastResolve) done: clear the order and fall idle.
    pub(crate) fn cast_post_resolve(&mut self, index: u16) {
        self.set_idle(index, IdleExit::Finished);
    }

    // ---- leaving a job -------------------------------------------------------------------------

    /// Enter idle (42) from a fighting, casting or talking job.
    ///
    /// [trace T-001] The manual-order bit never survives into the idle: the ordered chain's jobs
    /// (125/40/39/103/43/7/138) carry `MANUAL_HIT_TARGET`, the idle after any of them is 0xA0
    /// (ticks 4426, 4883-4888, 6834-6839). The remembered order ([`Figure::manual`]) goes with it,
    /// so the battle check runs its automatic path again and re-picks by hate (COMBAT-01-14). A
    /// figure that entered idle with the flag still set (the old cast-resume workaround) re-cast
    /// its ordered spell forever, which is the owner's round-35 finding.
    pub(crate) fn set_idle(&mut self, index: u16, exit: IdleExit) {
        // A pet returns to its own routine job, not the warrior's (the dispatcher's rule: kind
        // 12 gets job 106 where a warrior gets 42).
        let routine = self
            .figure(index)
            .filter(|f| f.job.task == crate::figure::KIND_PET)
            .map(|_| JobId::PET_IDLE)
            .unwrap_or(JobId::WARRIOR_NOTHING);
        let dwell = self.jobs.dwell(routine);
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        f.job.id = routine;
        enter_job_flags(f, routine);
        if f.job.action_type == crate::figure::RANGED_ACTION {
            f.job.action_type = MELEE_ACTION;
        }
        f.job.flags &= !(job_flags::MANUAL_HIT_TARGET | job_flags::ATTACK_ANYTHING);
        f.job.walking_mode = 0;
        f.manual = None;
        if exit == IdleExit::Talked {
            f.job.walk_to = (f.cell.x, f.cell.y);
        }
        f.job.pathing_mode = 1;
        f.job.target = JobTarget::default();
        f.countdown = dwell;
        f.anim_length = dwell;
        f.anim_carry = 0;
        f.path_code = crate::direction::PathCode::default();
        self.handlers.resume.remove(&index);
        // An order that ends starts the next queued one instead of idling (INPUT-01-21).
        let _ = self.advance_queued_order(index);
    }
}

/// Where an order's target is, for an effect record.
fn effect_target(target: &JobTarget) -> crate::effects::EffectAt {
    if target.kind == 1 {
        crate::effects::EffectAt::Figure(target.index)
    } else {
        crate::effects::EffectAt::Cell(Cell::new(target.x, target.y))
    }
}

/// Turn to face `target`; the previous facing is not remembered (T-001: 103 and 40 keep
/// `last_direction`).
pub(crate) fn face(f: &mut Figure, target: Cell) {
    if let Some(d) = direction_toward(f.cell, target) {
        f.direction = d;
    }
}

/// Enter job 103 (PreCast) facing the target. The countdown is left as it is: after the walk it
/// is 0 (the handler runs next tick); from idle it is what idle had left (T-001: 5, 6, 5).
pub(crate) fn begin_pre_cast(f: &mut Figure, target: Cell) {
    f.job.id = JobId::PRE_CAST;
    f.job.pathing_mode = 1;
    f.job.walk_to = (f.cell.x, f.cell.y);
    f.path_code = crate::direction::PathCode::default();
    face(f, target);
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

    /// The engine's stagger roll (0x00717E70) decides job 111: a blow of 10 % or more of the
    /// target's maximum life always staggers it; a chip does not (SPELL-01-35).
    #[test]
    fn a_blow_staggers_by_its_share_of_the_targets_life() {
        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(RngRolls::default());
        {
            let t = w.figure_mut(2).unwrap();
            t.stats.life.base = 100;
            t.stats.life.used = 0;
            t.job.id = JobId::WARRIOR_NOTHING;
            t.job.task = crate::figure::KIND_UNIT;
        }
        w.start_idle(2);
        w.deal_damage(1, 2, 20);
        assert_eq!(
            w.figure(2).unwrap().job.id,
            JobId::CRITICAL_HIT,
            "20 of 100 life is over 10 %: always"
        );
        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(RngRolls::default());
        {
            let t = w.figure_mut(2).unwrap();
            t.stats.life.base = 100;
            t.stats.life.used = 0;
            t.job.id = JobId::WARRIOR_NOTHING;
            t.job.task = crate::figure::KIND_UNIT;
        }
        w.start_idle(2);
        w.deal_damage(1, 2, 1);
        assert_eq!(
            w.figure(2).unwrap().job.id,
            JobId::WARRIOR_NOTHING,
            "1 of 100 life is below the bands"
        );
    }

    /// SPELL-01-35 (0x006F4A57): the blow, the aim of a shot and a cast before its resolve are lost
    /// to a stagger; the recovery after a shot, the resolve of a cast, a walk, the stagger
    /// itself and a worker's kind are not.
    #[test]
    fn a_hard_hit_throws_an_archer_from_its_aim_and_a_mage_from_its_cast() {
        const PAIN: u16 = 18;
        const SHOT: u16 = crate::figure::RANGED_ACTION;
        let unit = crate::figure::KIND_UNIT;
        for (job, action, kind, thrown) in [
            (JobId::WARRIOR_NOTHING, 0, unit, true),
            (JobId::HIT_TARGET, MELEE_ACTION, unit, true),
            (crate::ranged::AIM, SHOT, unit, true),
            (JobId::PRE_CAST, PAIN, unit, true),
            (JobId::CAST, PAIN, unit, true),
            (JobId::CAST, PAIN, crate::figure::KIND_AVATAR, true),
            (crate::ranged::RECOVER, SHOT, unit, false),
            (JobId::CAST_RESOLVE, PAIN, unit, false),
            (JobId::CAST_POST_RESOLVE, PAIN, unit, false),
            (JobId::GOTO, 0, unit, false),
            (JobId::WARRIOR_NOTHING, 0, 1, false),
        ] {
            let mut w = duel(0, 0);
            w.handlers.rolls = Box::new(RngRolls::default());
            casting(&mut w, job, action);
            let t = w.figure_mut(2).unwrap();
            t.job.task = kind;
            t.stats.life.base = 100;
            w.deal_damage(1, 2, 20);
            let got = w.figure(2).unwrap().job.id;
            let want = if thrown { JobId::CRITICAL_HIT } else { job };
            assert_eq!(got, want, "job {job:?}, kind {kind}");
        }
    }

    /// A figure about to meditate (a cast of line 0x84) is thrown by any damage, a tower's shooter
    /// and the smallest scratch included; unit 0x785 is thrown by nothing else.
    #[test]
    fn meditation_is_always_broken_and_unit_0x785_never_staggers() {
        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(RngRolls::default());
        w.figure_mut(1).unwrap().flags |= figure_flags::TOWER;
        for (action, amount, thrown) in [(MEDITATION_LINE, 1, true), (18, 5000, false)] {
            casting(&mut w, JobId::CAST, action);
            w.figure_mut(2).unwrap().job.task = crate::figure::KIND_UNIT;
            w.deal_damage(1, 2, amount);
            assert_eq!(w.figure(2).unwrap().job.id == JobId::CRITICAL_HIT, thrown);
        }
        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(RngRolls::default());
        for (action, thrown) in [(18, false), (MEDITATION_LINE, true)] {
            casting(&mut w, JobId::CAST, action);
            let t = w.figure_mut(2).unwrap();
            t.job.task = crate::figure::KIND_UNIT;
            t.unit_id = UNSTAGGERED_UNIT;
            w.deal_damage(1, 2, 5000);
            assert_eq!(w.figure(2).unwrap().job.id == JobId::CRITICAL_HIT, thrown);
        }
    }

    /// Every damage draws the stagger's word and posts the hurt event, whatever dealt it; only a
    /// tick of a lasting spell is marked as one, and a kill by script posts nothing (RTS-01-73).
    #[test]
    fn a_spell_and_a_lasting_tick_draw_and_speak_like_a_blow() {
        use crate::spells::Blow;
        for (blow, lasting) in [
            (Blow::Melee, false),
            (Blow::Ranged, false),
            (Blow::Spell, false),
            (Blow::Spell, true),
        ] {
            let mut w = duel(0, 0);
            w.handlers.rolls = Box::new(RngRolls::default());
            let mut mirror = w.rng;
            w.deal_damage_as(1, 2, 40, lasting, blow);
            mirror.draw(100);
            assert!(mirror == w.rng, "one word for {blow:?}");
            let hurt = GameEvent::FigureHurt {
                attacker: 1,
                figure: 2,
                damage: 40,
                lasting,
            };
            assert_eq!(w.handlers.events.iter().filter(|e| **e == hurt).count(), 1);
        }
        let mut w = duel(0, 0);
        w.deal_damage(0, 2, SILENT_DAMAGE);
        assert!(!w
            .handlers
            .events
            .iter()
            .any(|e| matches!(e, GameEvent::FigureHurt { .. })));
    }

    /// A blow that deals nothing wakes an idle target, posts the miss event 0x19 and still
    /// provokes: 0x006F4A57 wakes first, its zero branch posts 0x19 and jumps to the tail,
    /// where the named source plants 12,000 aggro. No word is drawn and the life is untouched.
    #[test]
    fn a_zero_damage_hit_wakes_posts_the_miss_and_provokes() {
        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(RngRolls::default());
        let mirror = w.rng;
        {
            let t = w.figure_mut(2).unwrap();
            t.job.id = JobId::WARRIOR_NOTHING;
            t.countdown = 7;
        }
        w.deal_damage(0, 2, 0);
        let t = w.figure(2).unwrap();
        assert_eq!(t.countdown, 1, "an idle target reacts on its next pass");
        assert_eq!(t.stats.life.used, 0);
        assert!(mirror == w.rng, "no word is drawn for nothing");
        assert!(w.handlers.events.contains(&GameEvent::FigureHurt {
            attacker: 0,
            figure: 2,
            damage: 0,
            lasting: false,
        }));
        w.deal_damage(1, 2, 0);
        let entry = w
            .figure(2)
            .unwrap()
            .hate
            .iter()
            .find(|e| e.figure == 1)
            .copied()
            .unwrap();
        assert_eq!(entry.aggro, 12_000);
        assert_eq!(w.figure(2).unwrap().stats.life.used, 0);
    }

    /// Both sides remember a blow (0x006F4A57's tail): the target 12,000 aggro and its share, the
    /// attacker a tenth of the share.
    #[test]
    fn the_attacker_remembers_a_tenth_of_what_its_target_does() {
        let mut w = duel(0, 0);
        w.deal_damage(1, 2, 2_000);
        let entry = |f: u16, of: u16| {
            w.figure(f)
                .unwrap()
                .hate
                .iter()
                .find(|e| e.figure == of)
                .copied()
                .unwrap()
        };
        // 2,000 of 20,000 life is 1,000 of 10,000; a fresh enemy starts with 100.
        assert_eq!((entry(2, 1).aggro, entry(2, 1).hate), (12_000, 1_100));
        assert_eq!((entry(1, 2).aggro, entry(1, 2).hate), (0, 100));
    }

    /// 0x006F4A57 posts the hit for every damage below 32000, the killing blow included, and
    /// nothing for a kill by script, which deals 32767 (SOUND-01-56).
    #[test]
    fn a_killing_blow_is_told_and_a_script_kill_is_not() {
        let told = |amount: u16| {
            let mut w = duel(0, 0);
            {
                let t = w.figure_mut(2).unwrap();
                t.stats.life.base = 100;
                t.stats.life.used = 0;
            }
            w.deal_damage(1, 2, amount);
            let hurt = w.handlers.events.contains(&GameEvent::FigureHurt {
                attacker: 1,
                figure: 2,
                damage: amount,
                lasting: false,
            });
            (hurt, w.figure(2).unwrap().has_flag(figure_flags::DEAD))
        };
        assert_eq!(told(1), (true, false));
        assert_eq!(told(200), (true, true), "the killing blow");
        assert_eq!(told(0x7FFF), (false, true), "a kill by script");
    }

    /// The stagger roll's draw is the engine's, hit for hit (0x006F4A57 -> 0x00717E70): one
    /// `rand(100)` for every damaging blow whose source is not a tower's shooter - the killing
    /// blow and a source-less blow included - and none for a shooter's. A missing draw moves the
    /// shared stream, so every later roll of a long fight differs (the Greyfell orc fight).
    #[test]
    fn the_stagger_draw_is_made_per_damaging_blow_like_the_engine() {
        let drawn = |source: u16, amount: u16, life: u16, tower: bool| {
            let mut w = duel(0, 0);
            w.handlers.rolls = Box::new(RngRolls::default());
            w.figure_mut(2).unwrap().stats.life.base = life;
            if tower {
                w.figure_mut(1).unwrap().flags |= figure_flags::TOWER;
            }
            let mut mirror = w.rng;
            w.deal_damage(source, 2, amount);
            let mut n = 0;
            while mirror != w.rng && n < 8 {
                mirror.draw(100);
                n += 1;
            }
            n
        };
        assert_eq!(drawn(1, 1, 1000, false), 1, "a chip draws once");
        assert_eq!(
            drawn(1, 5000, 1000, false),
            1,
            "the killing blow draws once"
        );
        assert_eq!(
            drawn(0, 1, 1000, false),
            1,
            "a blow without a source draws once"
        );
        assert_eq!(drawn(1, 1, 1000, true), 0, "a tower's shooter never rolls");
    }

    #[test]
    fn the_cast_windup_is_nine_ticks_for_pain_at_speed_100() {
        assert_eq!(cast_windup_ticks(1000, 100, 6), 9);
        assert_eq!(cast_windup_ticks(1000, 0, 6), 9);
        assert_eq!(cast_windup_ticks(1000, 200, 6), 4);
        assert_eq!(cast_windup_ticks(100, 100, 6), 0);
    }

    #[test]
    fn directions_toward_a_cell_follow_the_octants() {
        let o = Cell::new(100, 100);
        // The engine's band table (FIG-JOB-12, 0x006AC9D0): 7:3 stays on the axis, where the old
        // tan(22.5°) test turned it toward the diagonal.
        assert_eq!(
            direction_toward(o, Cell::new(107, 103)),
            Some(Direction::new(0)),
            "(7,3) is the engine's axis"
        );
        assert_eq!(
            direction_toward(o, Cell::new(103, 107)),
            Some(Direction::new(6)),
            "(3,7) is the engine's axis"
        );
        // The exact 1:2 boundary is asymmetric: down-right (2,1) is diagonal 7 but up-right
        // (2,-1) is axis 0, and down (1,2) is axis 6 but up (1,-2) is diagonal 1.
        assert_eq!(
            direction_toward(o, Cell::new(102, 101)),
            Some(Direction::new(7))
        );
        assert_eq!(
            direction_toward(o, Cell::new(102, 99)),
            Some(Direction::new(0))
        );
        assert_eq!(
            direction_toward(o, Cell::new(101, 102)),
            Some(Direction::new(6))
        );
        assert_eq!(
            direction_toward(o, Cell::new(101, 98)),
            Some(Direction::new(1))
        );
        assert_eq!(
            direction_toward(o, Cell::new(100, 114)),
            Some(Direction::new(6))
        );
        assert_eq!(
            direction_toward(o, Cell::new(102, 86)),
            Some(Direction::new(2))
        );
        assert_eq!(
            direction_toward(o, Cell::new(106, 92)),
            Some(Direction::new(1))
        );
        assert_eq!(
            direction_toward(o, Cell::new(94, 100)),
            Some(Direction::new(4))
        );
        assert_eq!(direction_toward(o, o), None);
    }

    /// Every swing hits for 10 and draws nothing, so the set effects own the random stream.
    struct Always;

    impl RollSource for Always {
        fn swing(&mut self, _: &mut GameRng, _: &SwingContext) -> SwingRoll {
            SwingRoll { raw: 10, hit: true }
        }
        fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
            false
        }
    }

    /// `Always`, with the stagger roll pinned off **and no draw**: the set tests mirror the RNG
    /// stream to predict the set's own roll, and the engine's stagger roll (SPELL-01-35,
    /// `0x00717E70`) draws one word per damaging hit that would desynchronize the mirror.
    struct Quiet;

    impl RollSource for Quiet {
        fn swing(&mut self, _: &mut GameRng, _: &SwingContext) -> SwingRoll {
            SwingRoll { raw: 10, hit: true }
        }
        fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
            false
        }
        fn hit_reaction(&mut self, _: &mut GameRng, _: u16, _: u16, _: u16, _: u16) -> bool {
            false
        }
    }

    fn duel(attacker_set: u8, target_set: u8) -> World {
        let mut w = World::new(crate::MapGrid::flat(32), crate::JobTable::from_millis(&[]));
        w.handlers.rolls = Box::new(Always);
        for (slot, owner, set, cell) in [(1u16, 1u16, attacker_set, 5u16), (2, 0, target_set, 6)] {
            let mut f = Figure {
                owner,
                cell: Cell::new(cell, 5),
                set_bonus: set,
                level: 5,
                ..Figure::default()
            };
            f.stats.life.base = 20_000;
            f.stats.strength.base = 20;
            f.melee = crate::figure::Weapon {
                min_damage: 10,
                max_damage: 10,
                speed: 100,
                ..crate::figure::Weapon::default()
            };
            w.insert(slot, f);
        }
        let hunter = w.figure_mut(1).unwrap();
        hunter.job.id = JobId::HIT_TARGET;
        hunter.job.target = JobTarget {
            kind: 1,
            index: 2,
            x: 0,
            y: 0,
        };
        w
    }

    /// FIG-JOB-04 (0x006E2A50, 0x6E2CDB): a goto in walking mode 2 stores the applied record in
    /// the previous slot (T-001 tick 5096: 38 with the current flags), a fight leaves it, the idle
    /// that follows takes the walk up again when its dwell runs out (0x006EEEB0), the arrival
    /// empties it (0x007693A0; tick 5247) and any other applied order empties it too.
    #[test]
    fn a_continuous_goto_is_kept_in_the_previous_record_until_it_arrives() {
        let walker = || {
            let mut w = World::new(
                crate::MapGrid::flat(48),
                crate::JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500)]),
            );
            let mut f = Figure {
                owner: 1,
                cell: Cell::new(10, 10),
                ..Figure::default()
            };
            f.job.task = crate::figure::KIND_UNIT;
            f.job.id = JobId::WARRIOR_NOTHING;
            f.stats.life.base = 100;
            f.next_job = JobRecord {
                id: JobId::GOTO,
                flags: job_flags::MANUAL_JOB_CHANGE | job_flags::SCRIPT_GOTO,
                walking_mode: 2,
                walk_to: (14, 10),
                ..JobRecord::default()
            };
            w.insert(3, f);
            w.switch_pending(3);
            w
        };
        let mut w = walker();
        let f = w.figure(3).unwrap();
        assert_eq!(f.previous_job, f.job, "the applied record is kept");
        assert_eq!(f.previous_job.flags & job_flags::MANUAL_JOB_CHANGE, 0);
        assert_ne!(f.previous_job.flags & job_flags::CHECK_BATTLE, 0);

        // The fight is over: idle first, the walk again when the idle's dwell has run out.
        w.set_idle(3, IdleExit::Finished);
        assert_eq!(w.figure(3).unwrap().job.id, JobId::WARRIOR_NOTHING);
        let mut waited = 0;
        while w.figure(3).unwrap().job.id == JobId::WARRIOR_NOTHING && waited < 20 {
            w.step(&mut crate::GridPlanner);
            waited += 1;
        }
        assert!((4..=7).contains(&waited), "one idle dwell, not {waited}");
        assert_eq!(w.figure(3).unwrap().job.walk_to, (14, 10));
        assert_eq!(w.figure(3).unwrap().previous_job.id, JobId::GOTO);

        for _ in 0..200 {
            w.step(&mut crate::GridPlanner);
        }
        let f = w.figure(3).unwrap();
        assert_eq!(f.cell, Cell::new(14, 10));
        assert_eq!(f.previous_job, JobRecord::default(), "arrived: forgotten");
        assert_eq!(f.job.id, JobId::WARRIOR_NOTHING);

        // Another order replaces it.
        let mut w = walker();
        w.figure_mut(3).unwrap().next_job = JobRecord {
            id: JobId::GOTO,
            flags: job_flags::MANUAL_JOB_CHANGE,
            walking_mode: 1,
            walk_to: (5, 10),
            ..JobRecord::default()
        };
        w.switch_pending(3);
        assert_eq!(w.figure(3).unwrap().previous_job, JobRecord::default());
    }

    /// 0x006EEC90: back at its base point the figure takes the kept goto up at once, with no idle
    /// between; without one it idles.
    #[test]
    fn the_way_back_from_a_fight_ends_in_the_kept_goto() {
        for kept in [true, false] {
            let mut w = World::new(
                crate::MapGrid::flat(48),
                crate::JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500)]),
            );
            let mut f = Figure {
                owner: 1,
                cell: Cell::new(10, 10),
                destination: Cell::new(10, 10),
                ..Figure::default()
            };
            f.job.task = crate::figure::KIND_UNIT;
            f.job.id = JobId::WALK_TO_BASE_POINT;
            f.job.walk_to = (10, 10);
            f.stats.life.base = 100;
            if kept {
                f.previous_job = JobRecord {
                    id: JobId::GOTO,
                    walking_mode: 2,
                    walk_to: (20, 10),
                    ..JobRecord::default()
                };
            }
            w.insert(3, f);
            w.step(&mut crate::GridPlanner);
            let f = w.figure(3).unwrap();
            assert_eq!(f.destination, Cell::default());
            let expected = if kept {
                JobId::GOTO
            } else {
                JobId::WARRIOR_NOTHING
            };
            assert_eq!(f.job.id, expected);
        }
    }

    /// The blow marks of 0x006E0830 (FIG-JOB-T4): the Warrior whirls among three enemies, the
    /// Spearman swings wide with one on either cell beside its facing, nobody else does either.
    #[test]
    fn two_units_mark_their_blow_by_the_enemies_beside_them() {
        // Facing east from (10, 10): the cells beside the facing are (11, 9) and (11, 11).
        let world = |unit: u16, enemies: &[(u16, u16)]| {
            let mut w = World::new(crate::MapGrid::flat(32), crate::JobTable::from_millis(&[]));
            let at = |owner: u16, x: u16, y: u16| Figure {
                owner,
                cell: Cell::new(x, y),
                direction: Direction::new(0),
                ..Figure::default()
            };
            let mut me = at(2, 10, 10);
            me.unit_id = unit;
            let ahead = me.cell.step(me.direction).unwrap();
            assert_eq!(ahead, Cell::new(11, 10), "direction 0 is east");
            w.insert(1, me);
            for (n, (x, y)) in enemies.iter().enumerate() {
                w.insert(2 + n as u16, at(1, *x, *y));
            }
            w
        };
        let three = [(11, 10), (9, 10), (10, 11)];
        let whirl = Some(SpecialBlow::Whirlwind);
        assert_eq!(world(0x4D5, &three).blow_to_come(1), whirl);
        assert_eq!(world(0x4D5, &three[..2]).blow_to_come(1), None);
        assert_eq!(world(0x4DF, &three).blow_to_come(1), None);
        let wide = Some(SpecialBlow::Scythe);
        assert_eq!(world(0x4DF, &[(11, 11)]).blow_to_come(1), wide);
        assert_eq!(world(0x4DF, &[(11, 9)]).blow_to_come(1), wide);
        assert_eq!(world(777, &three).blow_to_come(1), None);
        // Its own side does not count.
        let mut w = world(0x4D5, &three);
        w.figure_mut(3).unwrap().owner = 2;
        assert_eq!(w.blow_to_come(1), None);
    }

    /// The mark belongs to one blow (0x006E2740 sets it, 0x006F14B0 and 0x006E2180 clear it): it is
    /// taken as the blow is armed, stays while neighbours come and go, is in the lockstep hash,
    /// and goes with the blow - to the next blow's own answer, or with the job.
    #[test]
    fn a_blow_keeps_the_mark_it_was_armed_with() {
        let fighter = |owner: u16, x: u16, y: u16| {
            let mut f = Figure {
                owner,
                cell: Cell::new(x, y),
                direction: Direction::new(0),
                ..Figure::default()
            };
            f.job.task = crate::figure::KIND_UNIT;
            f.stats.life.base = 1000;
            f.melee = crate::figure::Weapon {
                min_damage: 1,
                max_damage: 1,
                min_range: 1,
                max_range: 1,
                speed: 100,
                ..crate::figure::Weapon::default()
            };
            f
        };
        let staged = |unit: u16, enemies: &[(u16, u16)]| {
            let jobs = crate::JobTable::from_millis(&[(JobId::HIT_TARGET, 1300)]);
            let mut w = World::new(crate::MapGrid::flat(32), jobs);
            let mut me = fighter(2, 10, 10);
            me.unit_id = unit;
            w.insert(1, me);
            for (n, (x, y)) in enemies.iter().enumerate() {
                w.insert(2 + n as u16, fighter(1, *x, *y));
            }
            w.begin_auto_attack(1, 2);
            w
        };
        let mark = |w: &World| SpecialBlow::of(w.figure(1).unwrap().job.flags);
        let whirl = Some(SpecialBlow::Whirlwind);
        let three = [(11, 10), (9, 10), (10, 11)];

        let mut w = staged(0x4D5, &three);
        assert_eq!(mark(&w), None, "the job is entered, no blow is armed yet");
        w.hit_target(1);
        assert_eq!(w.figure(1).unwrap().anim_length, 13, "a blow is armed");
        assert_eq!(mark(&w), whirl);
        // A neighbour leaves in the middle of the blow: it stays a whirl.
        w.figure_mut(4).unwrap().cell = Cell::new(20, 20);
        assert_eq!(mark(&w), whirl);
        // Two machines that disagree on it do not agree on the world.
        let hash = w.sync_hash();
        w.figure_mut(1).unwrap().job.flags &= !job_flags::BLOW_MARKS;
        assert_ne!(w.sync_hash(), hash, "the mark is in the lockstep state");
        w.figure_mut(1).unwrap().job.flags |= job_flags::ROUND_HIT;
        assert_eq!(w.sync_hash(), hash);
        // The next blow asks again: two enemies are no whirl, and a third who steps up while it
        // swings does not make it one.
        w.hit_target(1);
        assert_eq!(mark(&w), None);
        w.figure_mut(4).unwrap().cell = Cell::new(10, 11);
        assert_eq!(mark(&w), None);
        w.hit_target(1);
        assert_eq!(mark(&w), whirl, "the blow after that does");
        // No blow follows: the fight ends, the target steps away, or a hit staggers the figure.
        let ends: [fn(&mut World); 3] = [
            |w| w.set_idle(1, IdleExit::Finished),
            |w| w.start_hunt(1, Cell::new(20, 20)),
            |w| w.hit_reaction(1, 2),
        ];
        for end in ends {
            let mut w = staged(0x4D5, &three);
            w.hit_target(1);
            assert_eq!(mark(&w), whirl);
            end(&mut w);
            assert_ne!(w.figure(1).unwrap().job.id, JobId::HIT_TARGET);
            assert_eq!(mark(&w), None);
        }
        // The Spearman's: an enemy ahead and one beside its facing.
        let mut w = staged(0x4DF, &[(11, 10), (11, 11)]);
        w.hit_target(1);
        assert_eq!(mark(&w), Some(SpecialBlow::Scythe));
        w.figure_mut(3).unwrap().cell = Cell::new(20, 20);
        w.hit_target(1);
        assert_eq!(mark(&w), None);
    }

    /// The delayed-event queue (0x006E0120, FIG-JOB-01): unit 1237 splashes the hostile
    /// neighbours but its blow's target at 30 % when more than two hostiles stand around,
    /// unit 1247 hits both beside neighbours at 50 % only when both hold a hostile, other
    /// kinds leave unserved, and the arming writes 60 % of the cycle.
    #[test]
    fn the_delayed_queue_services_its_splash_arms() {
        fn staged(unit: u16) -> World {
            let mut w = World::new(crate::MapGrid::flat(32), crate::JobTable::from_millis(&[]));
            w.handlers.rolls = Box::new(Always);
            let fighter = |owner: u16, cell: Cell| {
                let mut f = Figure {
                    owner,
                    cell,
                    level: 5,
                    ..Figure::default()
                };
                f.stats.life.base = 20_000;
                f.melee = crate::figure::Weapon {
                    min_damage: 10,
                    max_damage: 10,
                    speed: 100,
                    ..crate::figure::Weapon::default()
                };
                f
            };
            let mut a = fighter(2, Cell::new(10, 10));
            a.unit_id = unit;
            a.job.id = JobId::HIT_TARGET;
            a.job.action_type = MELEE_ACTION;
            a.job.target = JobTarget {
                kind: 1,
                index: 2,
                x: 0,
                y: 0,
            };
            w.insert(1, a);
            w.insert(2, fighter(1, Cell::new(11, 10)));
            w.insert(3, fighter(1, Cell::new(9, 10)));
            w.insert(4, fighter(1, Cell::new(10, 11)));
            w
        }
        let swings = |w: &World| -> Vec<u16> {
            w.handlers
                .events
                .iter()
                .filter_map(|e| match e {
                    GameEvent::Swing { target, .. } => Some(*target),
                    _ => None,
                })
                .collect()
        };
        let due = crate::world::DelayedEvent {
            ticks: 1,
            figure: 1,
            kind: 0,
            cell: 0,
        };
        // Unit 1237: three hostiles around (the target counted in), the neighbours but the
        // target take the splash; a foreign-kind record leaves unserved.
        let mut w = staged(1237);
        w.delayed.push(due);
        w.delayed
            .push(crate::world::DelayedEvent { kind: 7, ..due });
        w.service_delayed();
        assert!(w.delayed.is_empty(), "due and foreign records leave");
        let mut hit = swings(&w);
        hit.sort_unstable();
        assert_eq!(hit, vec![3, 4]);
        // Only two hostiles around: no splash.
        let mut w = staged(1237);
        w.figure_mut(4).unwrap().cell = Cell::new(20, 20);
        w.delayed.push(due);
        w.service_delayed();
        assert!(swings(&w).is_empty());
        // Unit 1247 facing east: both beside cells must hold a hostile.
        let mut w = staged(1247);
        w.figure_mut(3).unwrap().cell = Cell::new(11, 11);
        w.figure_mut(4).unwrap().cell = Cell::new(11, 9);
        w.delayed.push(due);
        w.service_delayed();
        assert_eq!(swings(&w), vec![3, 4]);
        let mut w = staged(1247);
        w.figure_mut(3).unwrap().cell = Cell::new(11, 11);
        w.delayed.push(due);
        w.service_delayed();
        assert!(swings(&w).is_empty(), "one beside hostile is not enough");
        // A record counts down one per service and fires on its due service.
        let mut w = staged(1247);
        w.figure_mut(3).unwrap().cell = Cell::new(11, 11);
        w.figure_mut(4).unwrap().cell = Cell::new(11, 9);
        w.delayed
            .push(crate::world::DelayedEvent { ticks: 2, ..due });
        w.service_delayed();
        assert_eq!(w.delayed.len(), 1);
        assert_eq!(w.delayed[0].ticks, 1);
        assert!(swings(&w).is_empty());
        w.service_delayed();
        assert!(w.delayed.is_empty());
        assert_eq!(swings(&w), vec![3, 4]);
        // The arming (0x006E2740): 60 % of the cycle's whole ticks, owned figures only.
        let mut w = staged(1237);
        w.queue_blow(1, 10 << 16);
        assert_eq!(w.delayed.len(), 1);
        assert_eq!(w.delayed[0].ticks, 6);
        w.figure_mut(1).unwrap().owner = 0xFFFF;
        w.queue_blow(1, 10 << 16);
        assert_eq!(w.delayed.len(), 1, "an unowned figure arms nothing");
    }

    fn lost(w: &World, slot: u16) -> u16 {
        w.figure(slot).unwrap().stats.life.used
    }

    /// The hand of a blow (0x006E2740's melee entry, COMBAT-01-08/-11): a figure with a second
    /// one-handed weapon alternates the slot-1 and slot-3 blocks blow by blow, and its
    /// left-next flag (0x4000000) flips with each cycle; a figure without the action always
    /// strikes with the slot-1 block and keeps the flag set.
    #[test]
    fn a_dual_wielder_alternates_hands_blow_by_blow() {
        struct Seen(std::rc::Rc<std::cell::RefCell<Vec<u16>>>);
        impl RollSource for Seen {
            fn swing(&mut self, _: &mut GameRng, ctx: &SwingContext) -> SwingRoll {
                self.0.borrow_mut().push(ctx.min_damage);
                SwingRoll {
                    raw: ctx.min_damage,
                    hit: true,
                }
            }
            fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
                false
            }
        }

        let mut w = duel(0, 0);
        {
            let me = w.figure_mut(1).unwrap();
            me.dual_wields = true;
            me.ranged = crate::figure::Weapon {
                min_damage: 20,
                max_damage: 20,
                min_range: 1,
                max_range: 1,
                speed: 100,
                ..crate::figure::Weapon::default()
            };
            me.flags &= !figure_flags::HIT_LEFT_HAND_NEXT;
        }
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        w.handlers.rolls = Box::new(Seen(seen.clone()));
        let mut actions = Vec::new();
        for _ in 0..4 {
            if let Some(me) = w.figure_mut(1) {
                crate::battle::choose_blow_hand(me);
                actions.push(me.job.action_type);
            }
            w.melee_swing(1);
        }
        assert_eq!(
            *seen.borrow(),
            [10, 20, 10, 20],
            "right hand, left hand, right, left"
        );
        assert_eq!(
            actions,
            [
                MELEE_ACTION,
                crate::figure::DUAL_WIELD_ACTION,
                MELEE_ACTION,
                crate::figure::DUAL_WIELD_ACTION
            ]
        );
        assert_eq!(
            w.figure(1).unwrap().flags & figure_flags::HIT_LEFT_HAND_NEXT,
            0,
            "the last blow was a left-hand blow"
        );

        // A figure without the left-hand action always strikes right and keeps the flag set.
        let mut w = duel(0, 0);
        {
            let me = w.figure_mut(1).unwrap();
            me.flags &= !figure_flags::HIT_LEFT_HAND_NEXT;
            crate::battle::choose_blow_hand(me);
            assert_eq!(me.job.action_type, MELEE_ACTION);
            assert_eq!(crate::battle::blow_block(me).min_damage, 10);
            crate::battle::choose_blow_hand(me);
            assert_eq!(me.job.action_type, MELEE_ACTION);
        }
        assert!(w.figure(1).unwrap().flags & figure_flags::HIT_LEFT_HAND_NEXT != 0);
    }

    /// ITEM-01-7: the melee critical set triples a blow with chance 11 in 101.
    #[test]
    fn the_melee_critical_set_triples_a_blow_now_and_then() {
        let base = {
            let mut w = duel(0, 0);
            w.melee_swing(1);
            lost(&w, 2)
        };
        assert!(base > 0);
        let mut w = duel(crate::items::set_effect::MELEE_CRITICAL, 0);
        w.handlers.rolls = Box::new(Quiet);
        let mut mirror = w.rng;
        let mut tripled = 0;
        for _ in 0..60 {
            let crit = mirror.draw(100) < SET_CHANCE;
            let before = lost(&w, 2);
            w.melee_swing(1);
            let got = lost(&w, 2) - before;
            assert_eq!(got, if crit { base * 3 } else { base });
            tripled += u32::from(crit);
        }
        assert!(tripled > 0 && tripled < 60);
    }

    /// The riposte's share is called only when it is not 0 (0x006E0B00 at 0x6E187F), so an
    /// ordinary blow reports one hurt on its target and none on the attacker; with Riposte the
    /// attacker gets its share from no source and the target the rest (parity210).
    #[test]
    fn a_blow_without_riposte_reports_only_its_target_and_with_riposte_the_attacker_too() {
        use crate::handlers::GameEvent;
        fn hurts(w: &World) -> Vec<GameEvent> {
            w.handlers
                .events
                .iter()
                .filter(|e| matches!(e, GameEvent::FigureHurt { .. }))
                .cloned()
                .collect()
        }
        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(Quiet);
        w.melee_swing(1);
        let hits = hurts(&w);
        assert_eq!(hits.len(), 1, "one hurt event for the blow");
        let GameEvent::FigureHurt {
            attacker,
            figure,
            damage,
            lasting,
        } = &hits[0]
        else {
            panic!("the filtered event is a FigureHurt")
        };
        assert_eq!((*attacker, *figure, *lasting), (1, 2, false));
        assert!(*damage > 0);
        assert!(
            !hits
                .iter()
                .any(|e| matches!(e, GameEvent::FigureHurt { figure: 1, .. })),
            "the attacker takes no riposte"
        );
        // The target now carries Riposte (line 0xDD, 75 %): the attacker takes a share of the
        // blow from no source and the target the rest.
        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(Quiet);
        w.handlers.spells.insert_row(SpellRow {
            id: 0xDD,
            line: 0xDD,
            requirements: [[0, 0, 1], [0; 3], [0; 3]],
            params: [75, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            target_kind: 1,
            relation: crate::spells::relation::ENEMY,
            ..SpellRow::default()
        });
        w.add_spell(0xDD, SpellTarget::figure(2), SpellTarget::figure(2))
            .unwrap();
        w.melee_swing(1);
        let hits = hurts(&w);
        assert_eq!(hits.len(), 2, "the target and the riposting attacker");
        let (mut on_target, mut on_attacker) = (None, None);
        for e in &hits {
            if let GameEvent::FigureHurt {
                attacker,
                figure,
                damage,
                lasting,
            } = e
            {
                assert!(!*lasting);
                match *figure {
                    2 => on_target = Some((*attacker, *damage)),
                    1 => on_attacker = Some((*attacker, *damage)),
                    _ => {}
                }
            }
        }
        let (target_attacker, target_damage) = on_target.expect("the target is hurt");
        assert_eq!(target_attacker, 1);
        let (source, share) = on_attacker.expect("the attacker takes the riposte");
        assert_eq!(source, 0, "the riposte comes from no source");
        let full = target_damage + share;
        assert_eq!(share, full * 75 / 100);
        assert!(share > 0 && target_damage > 0);
    }

    /// ITEM-01-7: a target in the counterattack set turns the blow on its maker now and then.
    #[test]
    fn the_counterattack_set_turns_a_blow_on_its_maker() {
        let mut w = duel(0, crate::items::set_effect::COUNTERATTACK);
        w.handlers.rolls = Box::new(Quiet);
        let mut mirror = w.rng;
        for _ in 0..40 {
            let counter = mirror.draw(100) < SET_CHANCE;
            let (hunter, victim) = (lost(&w, 1), lost(&w, 2));
            w.melee_swing(1);
            if counter {
                assert!(lost(&w, 1) > hunter, "the maker is hit");
                assert_eq!(lost(&w, 2), victim, "the target is spared");
            } else {
                assert_eq!(lost(&w, 1), hunter);
                assert!(lost(&w, 2) > victim);
            }
        }
    }

    /// Puts figure 2 of a duel into `job` with the spell order Pain.
    fn casting(w: &mut World, job: JobId, action_type: u16) {
        let t = w.figure_mut(2).unwrap();
        t.job.id = job;
        t.job.action_type = action_type;
        t.job.action_sub = 14;
        t.job.target = JobTarget {
            kind: 1,
            index: 1,
            x: 0,
            y: 0,
        };
        t.countdown = 9;
    }

    /// FIG-JOB-31 (0x006E0770 and 0x006E3A40): the roll is made for the pre-cast, the cast and
    /// the walk to a cast, and for no other job; without the gate no word is drawn.
    #[test]
    fn a_hit_rolls_only_against_a_cast_that_may_stop() {
        for (job, action, rolled) in [
            (JobId::PRE_CAST, 18, true),
            (JobId::CAST, 18, true),
            (JobId::HUNT_TARGET, 18, true),
            (JobId::HUNT_TARGET, MELEE_ACTION, false),
            (JobId::CAST_RESOLVE, 18, false),
            (JobId::CAST_POST_RESOLVE, 18, false),
            (JobId::MANUAL_WALK_TO_TARGET, 18, false),
            (JobId::HIT_TARGET, MELEE_ACTION, false),
            (JobId::WARRIOR_NOTHING, 0, false),
        ] {
            let mut w = duel(0, 0);
            w.handlers.rolls = Box::new(Quiet);
            casting(&mut w, job, action);
            let mut mirror = w.rng;
            w.blow_at(1, 2, 100);
            assert_eq!(
                w.handlers.cast_breaks.rolls,
                u32::from(rolled),
                "job {job:?}"
            );
            if rolled {
                let stops = mirror.draw(100) <= 15;
                assert_eq!(w.handlers.cast_breaks.stopped, u32::from(stops));
                assert_eq!(w.figure(2).unwrap().job.id == JobId::WARRIOR_NOTHING, stops);
            } else {
                assert_eq!(w.figure(2).unwrap().job.id, job);
            }
            assert_eq!(w.rng.draw(1000), mirror.draw(1000), "draws of job {job:?}");
        }
    }

    /// Many hits against the formula: the share of stopped casts is (p + 1) / 101, because the draw
    /// answers 0..=100 and p itself stops. At p = 0 one hit in 101 still does.
    #[test]
    fn the_share_of_stopped_casts_follows_the_formula() {
        const HITS: u32 = 20_000;
        for (attacker, target, chance) in [(10, 10, 15u32), (14, 10, 35), (10, 15, 5), (5, 30, 0)] {
            let mut w = duel(0, 0);
            w.handlers.rolls = Box::new(Quiet);
            w.figure_mut(1).unwrap().level = attacker;
            w.figure_mut(2).unwrap().level = target;
            for _ in 0..HITS {
                casting(&mut w, JobId::CAST, 18);
                w.break_cast(1, 2);
            }
            let seen = w.handlers.cast_breaks;
            assert_eq!(seen.rolls, HITS);
            assert_eq!(seen.percent_sum, HITS * chance);
            // Three and a half standard deviations of the count, at most 240 of 20,000.
            let expected = HITS * (chance + 1) / 101;
            assert!(
                seen.stopped.abs_diff(expected) < 240,
                "{attacker} on {target}: {} stopped, {expected} expected",
                seen.stopped
            );
        }
    }

    /// The order of the draws (0x006E0B00): the cast's roll at 0x6E10BE stands before the
    /// critical set's at 0x006E134F.
    #[test]
    fn the_cast_roll_stands_before_the_critical_set() {
        let base = {
            let mut w = duel(0, 0);
            w.handlers.rolls = Box::new(Quiet);
            w.blow_at(1, 2, 100);
            lost(&w, 2)
        };
        let mut w = duel(crate::items::set_effect::MELEE_CRITICAL, 0);
        w.handlers.rolls = Box::new(Quiet);
        let (mut stopped, mut tripled) = (0, 0);
        for _ in 0..200 {
            casting(&mut w, JobId::CAST, 18);
            let mut mirror = w.rng;
            let stops = mirror.draw(100) <= 15;
            let crit = mirror.draw(100) < SET_CHANCE;
            w.figure_mut(2).unwrap().stats.life.used = 0;
            w.blow_at(1, 2, 100);
            assert_eq!(w.figure(2).unwrap().job.id != JobId::CAST, stops);
            assert_eq!(lost(&w, 2), if crit { base * 3 } else { base });
            stopped += u32::from(stops);
            tripled += u32::from(crit);
        }
        assert!(stopped > 0 && tripled > 0);
    }

    /// The stop itself: no mana, no recast, the cast's effect ends, the ordered cast is forgotten.
    /// The avatar, a rune hero, a pet, a plain unit and the unit 0x785 are all stopped.
    #[test]
    fn a_stopped_cast_costs_nothing_and_leaves_the_figure_idle() {
        for (task, unit) in [
            (crate::figure::KIND_AVATAR, 0),
            (crate::figure::KIND_HERO, 0),
            (crate::figure::KIND_PET, 0),
            (crate::figure::KIND_UNIT, 0),
            (crate::figure::KIND_UNIT, 0x785),
        ] {
            let mut w = duel(0, 0);
            w.handlers.rolls = Box::new(Quiet);
            w.figure_mut(1).unwrap().level = 30; // 25 above: 100 percent
            {
                let t = w.figure_mut(2).unwrap();
                t.job.task = task;
                t.unit_id = unit;
                t.stats.mana.base = 50;
            }
            casting(&mut w, JobId::CAST, 18);
            let cue = w.add_visual_effect(
                crate::effects::kind::SPELL_CAST,
                14,
                crate::effects::EffectAt::Figure(2),
                crate::effects::EffectAt::Figure(2),
                15,
            );
            w.blow_at(1, 2, 100);
            let t = w.figure(2).unwrap();
            let idle = if task == crate::figure::KIND_PET {
                JobId::PET_IDLE
            } else {
                JobId::WARRIOR_NOTHING
            };
            assert_eq!(t.job.id, idle, "kind {task}, unit {unit}");
            assert_eq!(t.stats.mana.used, 0);
            assert!(t.manual.is_none());
            assert!(!w.handlers.recasts.contains_key(&2));
            let stopped = w
                .visual_effects
                .iter()
                .find(|(k, _)| *k == cue)
                .and_then(|(_, r)| r.stopped);
            assert_eq!(stopped, Some(w.tick));
        }
    }

    /// A splash arm of 0x006E0120 is the same routine: it can stop a cast too. A splash whose
    /// share rounds to nothing cannot.
    #[test]
    fn a_splash_stops_a_cast_when_it_deals_damage() {
        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(Quiet);
        w.figure_mut(1).unwrap().level = 30;
        casting(&mut w, JobId::CAST, 18);
        w.blow_at(1, 2, 30);
        assert_eq!(w.handlers.cast_breaks.stopped, 1);

        let mut w = duel(0, 0);
        w.handlers.rolls = Box::new(Quiet);
        casting(&mut w, JobId::CAST, 18);
        w.blow_at(1, 2, 0);
        assert_eq!(w.handlers.cast_breaks.rolls, 0);
        assert_eq!(w.figure(2).unwrap().job.id, JobId::CAST);
    }

    #[test]
    fn distances_are_symmetric() {
        let (a, b) = (Cell::new(3, 9), Cell::new(7, 4));
        assert_eq!(chebyshev(a, b), 5);
        assert_eq!(chebyshev(b, a), 5);
        assert_eq!(distance_squared(a, b), 41);
    }

    /// A duel whose weapon block carries the band the attack validator reads (0x006B3050 needs
    /// a non-zero min and max range); `target_owner` sets the second figure's owner - 1 makes
    /// the pair friends (0x006FE953, the same owner), 0 keeps the enemy duel.
    fn armed_duel(target_owner: u16) -> World {
        let mut w = duel(0, 0);
        for slot in [1u16, 2] {
            if let Some(f) = w.figure_mut(slot) {
                f.melee.min_range = 1;
                f.melee.max_range = 1;
            }
        }
        if let Some(t) = w.figure_mut(2) {
            t.owner = target_owner;
        }
        w
    }

    /// SCRIPT-02-37 (0x006F85B2): a friend is no target without the friendly-fire flag. The
    /// refused order changes nothing - no job, no hate, no AGGROED - because the validator runs
    /// before the cancel and the order builder.
    #[test]
    fn an_attack_on_a_friend_needs_the_friendly_fire_flag() {
        let mut w = armed_duel(1);
        assert!(
            w.friends(w.figure(1).unwrap(), w.figure(2).unwrap()),
            "one owner is a friend (0x006FE953)"
        );
        let before = w.figure(1).unwrap().clone();
        assert!(!w.order_attack_checked(1, 2, false, false), "FALSE refuses");
        let after = w.figure(1).unwrap();
        assert_eq!(after.job, before.job, "no job change");
        assert_eq!(after.next_job, before.next_job, "no pending order");
        assert!(
            after.hate.iter().all(|e| e.figure != 2),
            "the refused order writes no hate"
        );
        assert_eq!(after.flags & figure_flags::AGGROED, 0, "no AGGROED");
    }

    /// SCRIPT-02-37: the flag skips the relation test, and the passed order arms job 125 at the
    /// friend and writes `{target, 0, 5000}` into the **attacker's** table (0x006FAF7A).
    #[test]
    fn a_friendly_fire_attack_marches_with_five_thousand_hate() {
        let mut w = armed_duel(1);
        assert!(w.order_attack_checked(1, 2, true, false));
        let f = w.figure(1).unwrap();
        assert_eq!(f.next_job.id, JobId::MANUAL_WALK_TO_TARGET);
        assert_eq!(
            (f.next_job.target.kind, f.next_job.target.index),
            (1, 2),
            "job 125 names the friend"
        );
        assert!(
            f.hate
                .iter()
                .any(|e| e.figure == 2 && e.aggro == 0 && e.hate == 5000),
            "the order writes {{target, 0, 5000}}"
        );
        assert!(f.flags & figure_flags::AGGROED != 0, "add_hate flags it");
    }

    /// SCRIPT-02-37: the player's `forced` byte is the only 50000 path (0x006FAF7A's 5th
    /// argument); the script's handler always passes 0.
    #[test]
    fn a_forced_attack_writes_fifty_thousand() {
        let mut w = armed_duel(0);
        assert!(w.order_attack_checked(1, 2, false, true));
        let f = w.figure(1).unwrap();
        assert!(
            f.hate.iter().any(|e| e.figure == 2 && e.hate == 50_000),
            "the forced order writes 50000"
        );
    }

    /// INPUT-01-04 (command `0xFB8` -> `0x006FBD4C` -> `0x006FAF7A` -> the validator `0x006F85B2`):
    /// the player's click reaches the world as `Order::Attack` through `Command::Issue`, and
    /// [`World::issue`] runs the validator, so a non-hostile figure is a legal target only when
    /// the command's `all` byte is set (the engine's AttackAll cursor, `0x00A38BD0`); the
    /// `forced` byte is what raises the hate to 50000.
    #[test]
    fn a_players_attack_on_a_friend_is_legal_only_with_the_attack_anything_byte() {
        let mut w = armed_duel(1);
        let before = w.figure(1).unwrap().clone();
        assert!(
            !w.issue(
                1,
                crate::orders::Order::Attack {
                    target: 2,
                    all: false,
                    forced: false,
                },
                crate::orders::OrderMode::Now,
            ),
            "the relation test refuses a friend (0x006FE7B9)"
        );
        assert_eq!(w.figure(1).unwrap().job, before.job, "no job change");
        assert!(
            w.figure(1).unwrap().hate.iter().all(|e| e.figure != 2),
            "the refused order writes no hate"
        );
        assert!(w.issue(
            1,
            crate::orders::Order::Attack {
                target: 2,
                all: true,
                forced: false,
            },
            crate::orders::OrderMode::Now,
        ));
        let f = w.figure(1).unwrap();
        assert_eq!(f.next_job.id, JobId::MANUAL_WALK_TO_TARGET);
        assert_eq!(
            (f.next_job.target.kind, f.next_job.target.index),
            (1, 2),
            "job 125 names the friend"
        );
        assert!(
            f.hate
                .iter()
                .any(|e| e.figure == 2 && e.aggro == 0 && e.hate == 5000),
            "the all byte alone keeps the 5000 hate"
        );

        let mut w = armed_duel(1);
        assert!(w.issue(
            1,
            crate::orders::Order::Attack {
                target: 2,
                all: true,
                forced: true,
            },
            crate::orders::OrderMode::Now,
        ));
        assert!(
            w.figure(1)
                .unwrap()
                .hate
                .iter()
                .any(|e| e.figure == 2 && e.hate == 50_000),
            "the forced byte raises it to 50000"
        );
    }

    /// INPUT-01-04 (the validator's kind-2 arm over `0x006DA2C0`): a building of a side the
    /// relation test calls no enemy - an ally of the same clan byte (`0x00678D30`, MP-02-01) - is
    /// no target without the command's `all` byte and is one with it; a building of another clan
    /// needs no byte.
    #[test]
    fn a_building_of_a_side_that_is_no_enemy_is_attacked_only_with_the_modifier() {
        use crate::rts::construction::{building_flags, BuildingRecord};
        let mut w = armed_duel(0);
        w.set_clan(2, 1); // owner 2 is a team-mate of owner 1
        let cell = Cell::new(20, 20);
        for (id, owner) in [(7u16, 2u16), (8, 3)] {
            w.rts.records.insert(
                id,
                BuildingRecord {
                    cell,
                    owner,
                    kind: 1,
                    health: 100,
                    life_current_max: 100,
                    life_max: 100,
                    flags: building_flags::STANDING | building_flags::COMPLETE,
                    ..BuildingRecord::default()
                },
            );
        }
        let before = w.figure(1).unwrap().clone();
        assert!(
            !w.issue(
                1,
                crate::orders::Order::AttackBuilding {
                    building: 7,
                    all: false,
                },
                crate::orders::OrderMode::Now,
            ),
            "an ally's building is no target without the byte"
        );
        assert_eq!(w.figure(1).unwrap().job, before.job);
        assert!(
            w.issue(
                1,
                crate::orders::Order::AttackBuilding {
                    building: 7,
                    all: true,
                },
                crate::orders::OrderMode::Now,
            ),
            "the attack-anything byte makes it one"
        );
        let f = w.figure(1).unwrap();
        assert_eq!(f.next_job.id, JobId::WALK_TO_ATTACK_BUILDING);
        assert_eq!((f.next_job.target.kind, f.next_job.target.index), (2, 7));
        assert!(
            w.issue(
                1,
                crate::orders::Order::AttackBuilding {
                    building: 8,
                    all: false,
                },
                crate::orders::OrderMode::Now,
            ),
            "another clan's building needs no byte"
        );
    }

    /// The object arm (the validator's kind-3 branch over `0x0069B5E0`): a stone of the figure's
    /// own side is no target, one another clan holds is; the same rule the building arm reads.
    #[test]
    fn a_monument_of_a_side_that_is_no_enemy_is_no_target() {
        use crate::rts::monument::Monument;
        let mut w = armed_duel(0);
        w.set_clan(2, 1);
        for (id, owner) in [(11u16, 1u16), (12, 2), (13, 3)] {
            w.rts.monuments.insert(
                id,
                Monument {
                    object: id,
                    kind: 0x301,
                    cell: Cell::new(30, 30),
                    angle: 0,
                    owner,
                    capacity: 0,
                    timer: 0,
                    exit: None,
                    progress: 0,
                    duration: 0,
                    power: 100,
                    power_max: 100,
                    queue: std::collections::VecDeque::new(),
                },
            );
        }
        assert!(
            !w.monument_attack_order_valid(1, 11, false),
            "the own stone is no target"
        );
        assert!(
            !w.monument_attack_order_valid(1, 12, false),
            "nor an ally's (the same clan byte)"
        );
        assert!(
            w.monument_attack_order_valid(1, 13, false),
            "another clan's is"
        );
        // The attack-anything byte skips the relation test (0x006F85B2's kind-3 all arm): the
        // own and the ally's stone become legal targets - the script's only path (RTS-01-122).
        assert!(
            w.monument_attack_order_valid(1, 11, true),
            "all = TRUE takes the own stone"
        );
        assert!(w.monument_attack_order_valid(1, 12, true));
        // A slot at 0 power refuses the order: the kind-3 arm reads the power word (0x00755180)
        // before the slot pick and the relation test, and the `all` byte does not skip it
        // (RTS-01-123, which corrects RTS-01-48's "still a legal order").
        if let Some(m) = w.rts.monuments.get_mut(&13) {
            m.power = 0;
        }
        assert!(!w.monument_attack_order_valid(1, 13, false));
        assert!(!w.monument_attack_order_valid(1, 13, true));
    }

    /// RTS-01-123: the armed-figure preamble (0x006B3050 and the summon test 0x00679F10) stands
    /// before **every** kind's arm, so a worker and a summon cannot order a building or a stone
    /// either, whatever the relation. The same figure with a band and an ordinary task orders
    /// both, so the refusals are the preamble and not the target's state.
    #[test]
    fn a_worker_or_a_summon_cannot_order_a_building_or_a_stone() {
        use crate::rts::construction::BuildingRecord;
        use crate::rts::monument::Monument;
        let mut w = armed_duel(0);
        w.rts.records.insert(
            7,
            BuildingRecord {
                cell: Cell::new(20, 20),
                owner: 2,
                kind: 1,
                health: 100,
                ..BuildingRecord::default()
            },
        );
        w.rts.monuments.insert(
            11,
            Monument {
                object: 11,
                kind: 0x303,
                cell: Cell::new(30, 30),
                angle: 0,
                owner: 2,
                capacity: 0,
                timer: 0,
                exit: None,
                progress: 0,
                duration: 0,
                power: 100,
                power_max: 100,
                queue: std::collections::VecDeque::new(),
            },
        );
        let building = crate::orders::Order::AttackBuilding {
            building: 7,
            all: false,
        };
        let stone = crate::orders::Order::AttackMonument {
            object: 11,
            all: false,
        };
        // The armed figures of the fixture order both targets.
        assert!(w.issue(1, building, crate::orders::OrderMode::Now));
        assert!(w.issue(1, stone, crate::orders::OrderMode::Now));
        // A worker: no weapon block at either slot (0x006B3050's two bands are 0).
        if let Some(f) = w.figure_mut(1) {
            f.job.task = crate::rts::task::WORKER;
            f.melee = crate::figure::Weapon::default();
            f.ranged = crate::figure::Weapon::default();
        }
        assert!(!w.issue(1, building, crate::orders::OrderMode::Now));
        assert!(!w.issue(1, stone, crate::orders::OrderMode::Now));
        // A summon: kind 12 with a band (0x00679F10 refuses it before the band is read).
        if let Some(f) = w.figure_mut(1) {
            f.job.task = crate::figure::KIND_PET;
            f.melee = crate::figure::Weapon {
                min_damage: 1,
                max_damage: 1,
                min_range: 1,
                max_range: 1,
                ..crate::figure::Weapon::default()
            };
        }
        assert!(!w.issue(1, building, crate::orders::OrderMode::Now));
        assert!(!w.issue(1, stone, crate::orders::OrderMode::Now));
    }

    /// SCRIPT-02-37 (COMBAT-01-06 step 9, 0x006FE953): a blow between friends records no hate in
    /// the victim's table and sets no AGGROED; the idle reaction (step 1) stays. A blow between
    /// enemies still writes `{attacker, 12000, 100}`.
    #[test]
    fn a_friendly_blow_records_no_hate() {
        let mut w = armed_duel(1);
        {
            let t = w.figure_mut(2).unwrap();
            t.job.id = JobId::WARRIOR_NOTHING;
            t.countdown = 9;
        }
        w.provoke(1, 2, 10);
        let t = w.figure(2).unwrap();
        assert!(
            t.hate.iter().all(|e| e.figure != 1),
            "the friend's blow records nothing"
        );
        assert_eq!(t.flags & figure_flags::AGGROED, 0);
        assert_eq!(t.countdown, 1, "an idle target still reacts");
        // The same blow between enemies is recorded.
        let mut w = armed_duel(0);
        w.provoke(1, 2, 10);
        let t = w.figure(2).unwrap();
        assert!(
            t.hate
                .iter()
                .any(|e| e.figure == 1 && e.aggro == 12_000 && e.hate != 0),
            "an enemy's blow writes the entry"
        );
        assert!(t.flags & figure_flags::AGGROED != 0);
    }
}
