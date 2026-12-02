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
use crate::spells::{in_cast_range, RecastStamps, SpellCatalog, SpellRow, SpellTable, SpellTarget};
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

/// Things that happened, for the UI, audio, scripts and tests to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameEvent {
    /// A figure took damage (deal_damage, 0x006F4A57 posts the engine's events 5 / 0x1F for
    /// it): from a melee blow, a shot or a spell. The UI speaks its voice line 104 for an own
    /// figure (RTS-01-72).
    FigureHurt {
        figure: u16,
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

/// The jobs of the engine's idle class (0x006E3940): the figure stands and waits. A talk target
/// must be in one of them ([`World::talk_target_valid`]).
const TALK_IDLE_JOBS: [u16; 20] = [
    1, 19, 23, 28, 32, 42, 44, 47, 51, 52, 76, 82, 95, 104, 106, 112, 119, 126, 134, 140,
];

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
    /// ([`World::own_building`], which states the same rule and its one deviation).
    /// `all` is command `0xFB8`'s third byte and skips the relation test, so the player can order
    /// an attack on their own or an ally's building the way the engine's attack-anything cursor
    /// (`0x00A39C80`) allows.
    pub(crate) fn building_attack_order_valid(&self, index: u16, building: u16, all: bool) -> bool {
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
        all || !self.own_building(index, building)
    }

    /// The object arm of the attack validator (0x006F85B2's kind-3 branch, then 0x0069B5E0's
    /// kind-3 arm).
    ///
    /// Behind the shared preamble ([`World::attack_ready`], RTS-01-123), the kind-3 arm tests, in
    /// this order: the object exists (0x00679EB0); its slot's **current power is above 0**
    /// (0x00755180); a **free slot stands in the attacker's sector** (0x006BBF70, the object's
    /// sibling of the building's entry pick, RTS-01-110); then the relation test 0x0069B5E0,
    /// which compares the stone's holder with the attacker through the clan bytes (0x00755060
    /// gives the holder, 0x00678D30 its clan byte): another clan is a target, the attacker's own
    /// side is not. A stone no player holds is attackable by anyone (its owner 0 has no clan
    /// byte). The order's `all` byte skips the relation test, the engine's attack-anything arm of
    /// 0x006F85B2's kind-3 branch (RTS-01-123) - a script's `AttackTarget{FriendlyFire = TRUE}`
    /// is the one caller (SCRIPT-02-37), so an own stone accepts the order then. A stone at 0
    /// power refuses the order itself (RTS-01-123 corrects RTS-01-48's "still a legal order"):
    /// `attack_monument_pre`'s job-8 check and the blow's own gate stay as the second and third
    /// reads of the same word.
    pub(crate) fn monument_attack_order_valid(&self, index: u16, object: u16, all: bool) -> bool {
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
        if me.owner == 0 || m.owner == 0 {
            return true;
        }
        all || self.clan_of(me.owner) != self.clan_of(m.owner)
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
            usable(f) && (TALK_IDLE_JOBS.contains(&f.job.id.0) || f.job.id == JobId::GOTO)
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

    /// The map object nearest `cell` within `radius` (Chebyshev), lowest id on a tie - every
    /// object, not only a talkable one. The mouse-over list takes every picked entity
    /// (0x009A1D80: a map object enters with category 11 unless it is a monument) and the ring
    /// draw skips only categories 0 and 12 (0x00887F30), so an object under the pointer shows its
    /// ring whether or not it has a dialog (UI-01-116).
    pub fn map_object_near(&self, cell: Cell, radius: u32) -> Option<u16> {
        self.map_objects
            .iter()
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
            JobId::MANUAL_WALK_TO_TARGET | JobId::WALK_TO_ATTACK_BUILDING => {
                let manual = if next.flags & job_flags::CHECK_BATTLE != 0 {
                    0
                } else {
                    job_flags::MANUAL_HIT_TARGET
                };
                old_flags | next.flags | job_flags::RUN_MODE | manual
            }
            // Job 8 (the monument attack) carries the same run and manual bits as the building's.
            JobId::WALK_TO_ATTACK_MONUMENT => {
                old_flags | next.flags | job_flags::RUN_MODE | job_flags::MANUAL_HIT_TARGET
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
        job.pathing_mode = match next.id {
            JobId::GOTO | JobId::WARRIOR_NOTHING => 1,
            JobId::MANUAL_WALK_TO_TARGET
            | JobId::WALK_TO_ATTACK_BUILDING
            | JobId::WALK_TO_ATTACK_MONUMENT => 2,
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
        // A continuous goto is remembered until it arrives; any other order ends it.
        let script_goto = next.id == JobId::GOTO && next.flags & job_flags::SCRIPT_GOTO != 0;
        f.continuing_goto = (script_goto && next.walking_mode == 2).then_some(JobRecord {
            flags: next.flags | job_flags::MANUAL_JOB_CHANGE,
            ..next
        });
        if script_goto {
            // A script `Goto` runs the order cancel before it writes its record
            // (`DoCmdScriptGoto` 0x006FD07C calls 0x006FA3CE in every goto mode), and the cancel
            // empties the figure's base point (0x006FA3CE writes the zero cell through
            // 0x006B67C0). So no scripted walker keeps a post to walk back to: a fight called off
            // on the way stands it down where it is (`stand_down`, 0x006F471A, starts no job 6
            // with an empty base point) and the walk goes on. Without this only mode 2 emptied it
            // and a waypoint walker (`GdsDailyJobSequence.lua` issues `GotoNormal`) returned to
            // the cell of its first fight after every later one (SCRIPT-01-B3).
            f.destination = Cell::default();
        }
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
        if attack {
            f.flags |= figure_flags::AGGROED;
        }
        // A new order drops the old plan and restarts the step carry.
        f.path_code = crate::direction::PathCode::default();
        f.countdown_carry = 0;
        // A cast at a target already in range skips the walk (INPUT-01-08: 42 -> 103).
        if let (Some(spell), Some((_, t))) = (&spell, target) {
            if usable(&t) && in_cast_range(spell, f.cell, t.cell) {
                begin_pre_cast(f, t.cell);
                return Switched::Other;
            }
        }
        // The same for a cast at a map position in range.
        if let Some(spell) = spell.filter(|_| matches!(f.job.target.kind, 4 | 5)) {
            let at = Cell::new(f.job.target.x, f.job.target.y);
            if in_cast_range(&spell, f.cell, at) {
                begin_pre_cast(f, at);
                return Switched::Other;
            }
        }
        match next.id {
            JobId::GOTO
            | JobId::MANUAL_WALK_TO_TARGET
            | JobId::WALK_TO_NPC
            | JobId::WALK_TO_ATTACK_MONUMENT => Switched::Walk,
            crate::campaign::WALK_TO_PORTAL => Switched::Walk,
            _ => Switched::Other,
        }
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
        // An own or allied building takes no blow from an **unforced** order (the listed
        // deviation, PARITY "Own buildings"): `World::own_building` is the test, and the order's
        // all byte is the way past it (owner 2026-11-30: "Allow for forced orders only"). The
        // byte rides the job record (`job_flags::ATTACK_ANYTHING`, RTS-01-121), so an AI or
        // script order without it and a fight the figure picked itself stay refused.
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
    /// blow), the action's speed, and the countdown and animation re-armed.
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
        let roll = SwingRoll {
            raw: answer.amount.unwrap_or(roll.raw),
            hit: answer.hit.unwrap_or(roll.hit),
        };
        let mut damage = 0;
        // A target in the counterattack set turns the blow on its maker with chance 11 in 101
        // (`Eng_figure_OnHit` 0x006E0B00; ITEM-01-7; draft: the damage the maker takes).
        let countered = roll.hit
            && target.set_bonus == crate::items::set_effect::COUNTERATTACK
            && self.rng.draw(100) < SET_CHANCE;
        if roll.hit {
            // The weapon's sharpness and the target race's blunt/slash sensitivities
            // (0x00717070; COMBAT-01-04, RACE-01-02), and the difficulty-2 owner-0 bonus
            // (RACE-01-18).
            let modifiers = self.damage_modifiers(&attacker, target.race, false);
            let monster_bonus = self.monster_damage_bonus(&attacker);
            damage = reduced_damage(&attacker, &target, roll.raw, modifiers, monster_bonus);
            // The Ghost of the Forest (0x006E7170, RACE-01-19).
            damage = self.forest_spirit_damage(&target, damage);
            // The abilities on attacker and target (the on-hit phase, `spells/damage.rs`).
            if damage > 0 {
                damage = self.on_hit_phase(index, target_index, damage, true);
            }
            // The melee critical set: with chance 11 in 101 a blow below 0x7FFF does triple
            // damage (0x006E0B00 read at 0x006E134F; ITEM-01-7).
            if damage > 0
                && damage < 0x7FFF
                && attacker.set_bonus == crate::items::set_effect::MELEE_CRITICAL
                && self.rng.draw(100) < SET_CHANCE
            {
                damage = damage.wrapping_mul(3);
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
        if damage > 0 && countered {
            self.deal_damage(0, index, damage);
        } else if damage > 0 {
            self.deal_damage(index, target_index, damage);
        } else {
            // A miss or a glance still provokes the target (COMBAT-01-03).
            self.provoke(index, target_index, 0);
        }
        if self
            .figure(target_index)
            .is_none_or(|t| t.has_flag(figure_flags::DEAD))
        {
            self.set_idle(index, IdleExit::Finished);
        }
    }

    /// Damage from `source` to `target` (COMBAT-01-06, the part the slice needs): the life word
    /// rises, death sets the flag, and a living target may be staggered.
    pub fn deal_damage(&mut self, source: u16, target: u16, amount: u16) {
        if self
            .figure(target)
            .is_none_or(|t| t.has_flag(figure_flags::DEAD))
        {
            return;
        }
        // The target's spells see the blow first (COMBAT-01-06 step 3): shields fire back,
        // Invulnerability and the abilities change the amount (`spells/damage.rs`).
        let amount = self.damage_phase(source, target, amount, crate::spells::Blow::Melee);
        if amount == 0 {
            return;
        }
        // The stagger roll is consulted before the life word moves (0x006F4A57 calls 0x00717E70
        // ahead of the damage events), for every blow whose source is not a tower's shooter
        // (flag 0x20000), a killing blow and a source-less one included: the draw is made whether
        // or not the target can stagger, so the shared stream moves exactly as the engine's does
        // (SPELL-01-35). Only a survivor acts on the result.
        let staggers = !self
            .figure(source)
            .is_some_and(|s| !s.is_free() && s.has_flag(figure_flags::TOWER))
            && {
                let life_max = self.figure(target).map_or(0, |t| t.stats.life.max());
                self.handlers
                    .rolls
                    .hit_reaction(&mut self.rng, source, target, amount, life_max)
            };
        let Some(t) = self.figure_mut(target) else {
            return;
        };
        apply_damage(t, amount);
        // The engine posts event 5 / 0x1F here (0x006F4A57): the UI's message 104 for the figure
        // that took the blow, whoever dealt it - a blade, a shot or a spell (RTS-01-72).
        self.handlers
            .events
            .push(GameEvent::FigureHurt { figure: target });
        // The target's UNKILLABLE flag restores it before death is decided (COMBAT-01-06 step 8).
        self.unkillable_survives(target);
        let dead = self
            .figure(target)
            .is_some_and(|t| t.has_flag(figure_flags::DEAD));
        if dead && self.dying_verdict(target, source, amount, crate::spells::Blow::Melee) {
            return;
        }
        if dead {
            self.forget_enemy(target);
            self.on_death(target, source, crate::spells::Blow::Melee, amount);
        } else if source != 0 {
            self.provoke_by_damage(source, target, amount);
        }
        if dead {
            self.handlers.events.push(GameEvent::Died {
                figure: target,
                killer: source,
            });
        } else if staggers {
            self.hit_reaction(target, source);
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
        let Some(t) = self.figure_mut(target) else {
            return;
        };
        if record && !friends {
            record_attack(t, target, attacker, damage, &rules);
        }
        if matches!(t.job.id.0, 1 | 42 | 106 | 140) {
            t.countdown = 1;
        }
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

    /// A hit staggers a figure that is idle or fighting: job 111 for 3 ticks, entered at once
    /// (before the figure's own pass of the tick), then it turns on `attacker` (FIG-JOB-04).
    pub fn hit_reaction(&mut self, index: u16, attacker: u16) {
        let dwell = self.jobs.dwell(JobId::CRITICAL_HIT);
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        if f.is_free()
            || f.has_flag(figure_flags::DEAD)
            || !matches!(f.job.id, JobId::WARRIOR_NOTHING | JobId::HIT_TARGET)
        {
            return;
        }
        f.job.id = JobId::CRITICAL_HIT;
        // Only the run bit survives; the target is dropped.
        f.job.flags &= job_flags::RUN_MODE;
        f.job.target = JobTarget::default();
        f.countdown = dwell;
        f.anim_length = dwell;
        f.anim_carry = 0;
        f.path_code = crate::direction::PathCode::default();
        // A blow without a source leaves nobody to turn on when the stagger ends.
        if attacker != 0 {
            self.handlers.resume.insert(index, attacker);
        }
    }

    /// Job 111 expired: fight on against the attacker, or fall idle (FIG-JOB-04).
    pub(crate) fn critical_hit(&mut self, index: u16) {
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

    /// Before the walk step of job 125: arrive (attack in reach -> 40, cast in range -> 103), or
    /// walk on. Returns whether the walk step should run.
    pub(crate) fn manual_walk_pre(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index).cloned() else {
            return false;
        };
        let spell = self.cast_spell(&f.job);
        // A cast at a map position walks until the position is in range (SPELL-01-04 step 3).
        if let Some(spell) = spell
            .as_ref()
            .filter(|_| matches!(f.job.target.kind, 4 | 5))
        {
            let at = Cell::new(f.job.target.x, f.job.target.y);
            if in_cast_range(spell, f.cell, at) {
                if let Some(f) = self.figure_mut(index) {
                    begin_pre_cast(f, at);
                }
                return false;
            }
            if let Some(f) = self.figure_mut(index) {
                f.job.walk_to = (at.x, at.y);
            }
            return true;
        }
        let Some((_, target)) = self.live_target(&f.job).filter(|(_, t)| usable(t)) else {
            self.set_idle(index, IdleExit::Finished);
            return false;
        };
        if let Some(spell) = spell {
            if in_cast_range(&spell, f.cell, target.cell) {
                if let Some(f) = self.figure_mut(index) {
                    begin_pre_cast(f, target.cell);
                }
                return false;
            }
            // A cast order stores no goal: the walk aims at the target where it stands now.
            if let Some(f) = self.figure_mut(index) {
                f.job.walk_to = (target.cell.x, target.cell.y);
            }
            return true;
        }
        if self.attack_in_reach(&f, &target) {
            if f.job.action_type == crate::figure::RANGED_ACTION {
                let at = f.job.target.index;
                self.begin_ranged(index, at);
                if let Some(me) = self.figure_mut(index) {
                    me.job.flags |= job_flags::MANUAL_HIT_TARGET;
                    me.job.pathing_mode = 1;
                    me.job.walk_to = (me.cell.x, me.cell.y);
                }
                return false;
            }
            if let Some(f) = self.figure_mut(index) {
                face(f, target.cell);
                f.job.id = JobId::HIT_TARGET;
                f.job.pathing_mode = 1;
                f.job.walk_to = (f.cell.x, f.cell.y);
                f.path_code = crate::direction::PathCode::default();
                enter_job_flags(f, JobId::HIT_TARGET);
                f.flags |= figure_flags::REDO;
            }
            self.handlers.fresh_attack.insert(index);
            return false;
        }
        true
    }

    /// After the walk step of job 125: a cast order keeps no goal.
    pub(crate) fn manual_walk_post(&mut self, index: u16) {
        let is_cast = self
            .figure(index)
            .is_some_and(|f| f.job.id == JobId::MANUAL_WALK_TO_TARGET)
            && self
                .figure(index)
                .is_some_and(|f| self.cast_spell(&f.job).is_some());
        if is_cast {
            if let Some(f) = self.figure_mut(index) {
                f.job.walk_to = (0, 0);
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
        let d2 = distance_squared(f.cell, at);
        // The blow starts at the access cell, or within the melee weapon's own band of it
        // (0x006E4240 walks to the claimed entry and job 40 blows from there; COMBAT-01-14).
        // The figure's range fields are the last job's (a cast's, a shot's) and say nothing
        // about a building blow: a stale band made an avatar start its melee blows ~10 m away
        // (the owner's "some buildings have a far too large hit radius").
        let (blow_min, blow_max) = crate::battle::blow_reach(&f);
        let in_reach = f.cell == at
            || (blow_max > 0 && crate::battle::out_of_reach(d2, blow_min, blow_max) == 0);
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
        let d2 = distance_squared(f.cell, at);
        let (blow_min, blow_max) = crate::battle::blow_reach(&f);
        let in_reach = f.cell == at
            || (blow_max > 0 && crate::battle::out_of_reach(d2, blow_min, blow_max) == 0);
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

    /// Before the walk step of job 39: back to 40 once in reach.
    pub(crate) fn hunt_pre(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index).cloned() else {
            return false;
        };
        let Some((_, target)) = self.live_target(&f.job).filter(|(_, t)| usable(t)) else {
            self.set_idle(index, IdleExit::Finished);
            return false;
        };
        if self.attack_in_reach(&f, &target) {
            if f.job.action_type == crate::figure::RANGED_ACTION {
                let at = f.job.target.index;
                let manual = f.job.flags & job_flags::MANUAL_HIT_TARGET;
                self.begin_ranged(index, at);
                if let Some(me) = self.figure_mut(index) {
                    me.job.flags |= manual;
                }
                return false;
            }
            if let Some(f) = self.figure_mut(index) {
                f.job.id = JobId::HIT_TARGET;
                f.path_code = crate::direction::PathCode::default();
                enter_job_flags(f, JobId::HIT_TARGET);
                f.flags |= figure_flags::REDO;
            }
            self.handlers.fresh_attack.insert(index);
            return false;
        }
        true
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
        // The blow's cycle is the shot's (COMBAT-01-11): J40 stretched by the weapon speed, the
        // fight speed and the race's `FightSpeed` (0x006E2740 serves both).
        // The hand of this cycle: a figure with the second one-handed weapon (action 0x2711)
        // alternates hands blow by blow and swings 25 % faster (0x006E2740's melee entry).
        if let Some(me) = self.figure_mut(index) {
            crate::battle::choose_blow_hand(me);
        }
        let f = self.figure(index).cloned().unwrap_or(f);
        let block = crate::battle::blow_block(&f);
        let speed = if f.dual_wields {
            u16::try_from(u32::from(block.speed) * 125 / 100).unwrap_or(u16::MAX)
        } else {
            block.speed
        };
        let cycle = self.attack_cycle(&f, speed);
        // A cycle with a fractional part (a race other than 100) loads each cycle from it alone,
        // except the first one after a walk, which adds the step carry the figure arrived with
        // (T-001: a wolf's 23.40-tick cycle reloads 23 / 26214 every time). A whole cycle (the
        // hero's 13.00 and 10.00) has the stored carry added every cycle (13 / 32516 and
        // 10 / 55431 repeat).
        let measured = cycle & 0xFFFF != 0;
        let fresh = self.handlers.fresh_attack.remove(&index);
        let total = if fresh || !measured {
            cycle.saturating_add(u32::from(f.countdown_carry))
        } else {
            cycle
        };
        if let Some(f) = self.figure_mut(index) {
            face(f, target.cell);
            f.countdown = u16::try_from(total >> 16).unwrap_or(u16::MAX);
            f.countdown_carry = (total & 0xFFFF) as u16;
            f.anim_length = u16::try_from(cycle >> 16).unwrap_or(u16::MAX);
            f.anim_carry = (cycle & 0xFFFF) as u16;
        }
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
fn face(f: &mut Figure, target: Cell) {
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
        }
        w.start_idle(2);
        w.deal_damage(1, 2, 1);
        assert_eq!(
            w.figure(2).unwrap().job.id,
            JobId::WARRIOR_NOTHING,
            "1 of 100 life is below the bands"
        );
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
