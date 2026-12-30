// SPDX-License-Identifier: GPL-3.0-or-later
//! The world hash (MP-01): one 64-bit value per subsystem of the simulation, so two peers (or two
//! runs) that must stay in step can compare their worlds every few ticks, and a mismatch names the
//! subsystem that left the common path.
//!
//! This module is a child of `world` (`#[path]`), so it reads `World`'s private tables; the state
//! types of the other modules hash themselves through [`SyncHash`] impls that sit next to their
//! definitions and **destructure the struct exhaustively**: a field added later does not compile
//! until its author decides, in that destructuring, whether it is state (hashed) or not (named
//! with its reason). `docs/spec/MP-01.md` lists every field and the verdict.
//!
//! Rules of the byte stream (the hash is the same on every platform and in every build):
//! integers go in as fixed-width little-endian words, floats by bit pattern, a sequence is its
//! length and then its items in the order its container iterates (all containers of the sim are
//! ordered: `Vec`, `VecDeque`, `BTreeMap`, `BTreeSet`), `bool` is a byte, an `Option` a tag. No
//! address, no `HashMap` order and no allocation order enters the stream.

use std::fmt;

use super::World;
use crate::figure::{Figure, HateEntry, Weapon};
use crate::job::JobRecord;
use crate::stats::Attribute;

/// The incremental hasher: a 64-bit multiply/rotate chain over little-endian words with a final
/// avalanche. Every step is a bijection of the state for a fixed word and of the word for a fixed
/// state, so a single changed word always changes the result. Not cryptographic, not meant to be.
#[derive(Clone, Debug)]
pub struct SyncHasher {
    state: u64,
    /// Bytes not yet a full word (the [`fmt::Write`] stream path).
    pending: u64,
    pending_len: u8,
}

const MUL: u64 = 0x9E37_79B9_7F4A_7C15;

impl Default for SyncHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncHasher {
    pub fn new() -> Self {
        SyncHasher {
            state: 0xcbf2_9ce4_8422_2325,
            pending: 0,
            pending_len: 0,
        }
    }

    #[inline]
    fn word(&mut self, w: u64) {
        self.state = (self.state.rotate_left(23) ^ w).wrapping_mul(MUL);
    }

    fn flush(&mut self) {
        if self.pending_len > 0 {
            let w = self.pending ^ (u64::from(self.pending_len) << 56);
            self.pending = 0;
            self.pending_len = 0;
            self.word(w);
        }
    }

    /// The final value (an avalanche of the chain state).
    pub fn finish(&self) -> u64 {
        let mut h = self.clone();
        h.flush();
        let mut x = h.state;
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        x ^ (x >> 33)
    }

    #[inline]
    pub fn u8(&mut self, v: u8) {
        self.word(u64::from(v));
    }
    #[inline]
    pub fn u16(&mut self, v: u16) {
        self.word(u64::from(v));
    }
    #[inline]
    pub fn u32(&mut self, v: u32) {
        self.word(u64::from(v));
    }
    #[inline]
    pub fn u64(&mut self, v: u64) {
        self.word(v);
    }
    #[inline]
    pub fn i8(&mut self, v: i8) {
        self.word(u64::from(v as u8));
    }
    #[inline]
    pub fn i16(&mut self, v: i16) {
        self.word(u64::from(v as u16));
    }
    #[inline]
    pub fn i32(&mut self, v: i32) {
        self.word(u64::from(v as u32));
    }
    #[inline]
    pub fn i64(&mut self, v: i64) {
        self.word(v as u64);
    }
    #[inline]
    pub fn bool(&mut self, v: bool) {
        self.word(u64::from(v));
    }
    #[inline]
    pub fn usize(&mut self, v: usize) {
        self.word(v as u64);
    }
    /// A float by its bit pattern (the sim has few; every one is listed in `docs/spec/MP-01.md`).
    #[inline]
    pub fn f32_bits(&mut self, v: f32) {
        self.word(u64::from(v.to_bits()));
    }
    #[inline]
    pub fn f64_bits(&mut self, v: f64) {
        self.word(v.to_bits());
    }
    /// A length prefix (so `[a][b, c]` and `[a, b][c]` differ).
    #[inline]
    pub fn len(&mut self, n: usize) {
        self.word(n as u64 ^ 0xA5A5_0000_0000_0000);
    }
    /// A section tag: separates the fields of a struct in the stream.
    #[inline]
    pub fn tag(&mut self, t: u8) {
        self.word(0x5A00 | u64::from(t));
    }
    pub fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
    /// A byte string, length first, eight bytes a word.
    pub fn bytes(&mut self, b: &[u8]) {
        self.flush();
        self.len(b.len());
        let (chunks, rest) = b.as_chunks::<8>();
        for c in chunks {
            self.word(u64::from_le_bytes(*c));
        }
        if !rest.is_empty() {
            let mut w = [0u8; 8];
            for (d, s) in w.iter_mut().zip(rest) {
                *d = *s;
            }
            self.word(u64::from_le_bytes(w) ^ (rest.len() as u64) << 56);
        }
    }
    /// A slice of `u16`s (a grid plane), two per fast path step.
    pub fn u16s(&mut self, v: &[u16]) {
        self.len(v.len());
        for c in v.chunks(4) {
            let mut w = 0u64;
            for (i, x) in c.iter().enumerate() {
                w |= u64::from(*x) << (16 * i);
            }
            self.word(w);
        }
    }
    /// A value through its `Debug` text: derived `Debug` prints every field, in declaration order,
    /// of the types that derive it, through ordered containers; floats print their shortest
    /// round-trip form and integers their decimal form, none of which depends on the platform.
    /// This is how a leaf type whose layout is not worth a hand-written walk is covered *by
    /// construction* (a new field is hashed without anyone remembering it). Slower than a hand
    /// walk: used for the tables that are small or change rarely.
    pub fn debug<T: fmt::Debug + ?Sized>(&mut self, v: &T) {
        use fmt::Write;
        self.flush();
        let _ = write!(self, "{v:?}");
        self.flush();
    }
}

impl fmt::Write for SyncHasher {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            self.pending |= u64::from(b) << (8 * u32::from(self.pending_len));
            self.pending_len += 1;
            if self.pending_len == 8 {
                let w = self.pending;
                self.pending = 0;
                self.pending_len = 0;
                self.word(w);
            }
        }
        Ok(())
    }
}

/// A state type that hashes itself into the world hash. `sync_hash` writes what the future of the
/// simulation depends on; `sync_outputs` writes the buffers the application drains on its own
/// cadence (events, notices), which are kept out of the world hash proper (see [`Subsystem::Outputs`]).
pub trait SyncHash {
    fn sync_hash(&self, h: &mut SyncHasher);
    fn sync_outputs(&self, _h: &mut SyncHasher) {}
}

/// The parts of the world hash, in report order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Subsystem {
    /// Tick, RNG streams, weather, difficulty, mods, rules, campaign flow (bind points, respawns,
    /// the pending map change).
    Core,
    /// The cell array and heights of the grid.
    Grid,
    /// The figure table (every record field), the stored routes, the healing fractions.
    Figures,
    /// The building table, portals, the map-object table.
    Buildings,
    /// The RTS state: stocks, monuments, building records, workers, upgrades.
    Rts,
    /// Clans and relations: the seat table's clan bytes and the battle relations, the per-player
    /// counters, claimed monuments.
    Players,
    /// The strategy AI: its main's first-trigger word, every clan (race byte, goal checksum),
    /// the groups and their activities (the scout's visit grid, the lookout's watch), the sight
    /// lists and the free game's computer seats (AI-01-60..64, MP-01-24).
    Ai,
    /// The spell table, spell books, recasts, mod spell jobs.
    Spells,
    /// The visual effect records.
    Effects,
    /// Loot, corpses with loot, purses, inventories, chests.
    Loot,
    /// Merchants' stock.
    Trade,
    /// Experience, levels, abilities.
    Xp,
    /// Rune boards and hero records.
    Heroes,
    /// Formations.
    Formations,
    /// Per-seat fog of war.
    Visibility,
    /// Script-event state that lives in the world (survive marks, end reasons, scheduled dialogs).
    Script,
    /// Output buffers (events, notices): **not** part of [`SyncReport::total`].
    Outputs,
}

impl Subsystem {
    pub const ALL: [Subsystem; 17] = [
        Subsystem::Core,
        Subsystem::Grid,
        Subsystem::Figures,
        Subsystem::Buildings,
        Subsystem::Rts,
        Subsystem::Players,
        Subsystem::Ai,
        Subsystem::Spells,
        Subsystem::Effects,
        Subsystem::Loot,
        Subsystem::Trade,
        Subsystem::Xp,
        Subsystem::Heroes,
        Subsystem::Formations,
        Subsystem::Visibility,
        Subsystem::Script,
        Subsystem::Outputs,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Subsystem::Core => "core",
            Subsystem::Grid => "grid",
            Subsystem::Figures => "figures",
            Subsystem::Buildings => "buildings",
            Subsystem::Rts => "rts",
            Subsystem::Players => "players",
            Subsystem::Ai => "ai",
            Subsystem::Spells => "spells",
            Subsystem::Effects => "effects",
            Subsystem::Loot => "loot",
            Subsystem::Trade => "trade",
            Subsystem::Xp => "xp",
            Subsystem::Heroes => "heroes",
            Subsystem::Formations => "formations",
            Subsystem::Visibility => "visibility",
            Subsystem::Script => "script",
            Subsystem::Outputs => "outputs",
        }
    }
}

/// The per-subsystem hashes of one world at one tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncReport {
    pub tick: u64,
    parts: [u64; 17],
}

impl SyncReport {
    /// The hash of one subsystem.
    pub fn part(&self, s: Subsystem) -> u64 {
        self.parts.get(s as usize).copied().unwrap_or(0)
    }

    /// Every part in report order.
    pub fn parts(&self) -> impl Iterator<Item = (Subsystem, u64)> + '_ {
        Subsystem::ALL.iter().map(|s| (*s, self.part(*s)))
    }

    /// The world hash: the parts folded in order, **without** [`Subsystem::Outputs`].
    pub fn total(&self) -> u64 {
        let mut h = SyncHasher::new();
        for (s, v) in self.parts() {
            if s != Subsystem::Outputs {
                h.u64(v);
            }
        }
        h.finish()
    }

    /// The subsystems whose hash differs from `other`'s, in report order (the outputs included).
    pub fn differing(&self, other: &SyncReport) -> Vec<Subsystem> {
        Subsystem::ALL
            .iter()
            .copied()
            .filter(|s| self.part(*s) != other.part(*s))
            .collect()
    }
}

fn hash_attribute(h: &mut SyncHasher, a: &Attribute) {
    let Attribute {
        base,
        equip,
        buff,
        kind,
        used,
    } = *a;
    h.u16(base);
    h.i16(equip);
    h.i8(buff);
    h.u8(kind);
    h.u16(used);
}

fn hash_weapon(h: &mut SyncHasher, w: &Weapon) {
    let Weapon {
        min_damage,
        max_damage,
        min_range,
        max_range,
        speed,
        kind,
        material,
    } = *w;
    for v in [
        min_damage, max_damage, min_range, max_range, speed, kind, material,
    ] {
        h.u16(v);
    }
}

fn hash_job(h: &mut SyncHasher, j: &JobRecord) {
    let JobRecord {
        id,
        task,
        flags,
        pathing_mode,
        target,
        action_type,
        action_sub,
        walking_mode,
        walk_to,
    } = *j;
    h.u16(id.0);
    h.u8(task);
    h.u16(flags);
    h.u8(pathing_mode);
    let crate::job::JobTarget { kind, index, x, y } = target;
    h.u8(kind);
    h.u16(index);
    h.u16(x);
    h.u16(y);
    h.u16(action_type);
    h.u16(action_sub);
    h.u8(walking_mode);
    h.u16(walk_to.0);
    h.u16(walk_to.1);
}

/// Every field of a figure. The destructuring has no `..`: a new field is a compile error here.
fn hash_figure(h: &mut SyncHasher, f: &Figure) {
    let Figure {
        cell,
        destination,
        countdown,
        countdown_carry,
        anim_length,
        anim_carry,
        activity,
        retreat_count,
        building,
        flags,
        race,
        level,
        owner,
        npc_id,
        unit_id,
        stats,
        equipment,
        set_bonus,
        dwarf_rank,
        range_min,
        range_max,
        master,
        group_leader,
        ai_flags,
        // The action-target byte and the seen-by-clan mask (AI-01-16/30): no rule reads either
        // one, so they are not world state the future depends on - the free-game pin keeps its
        // bytes (the same answer `hunt_origin` gets).
        target_byte: _target_byte,
        seen_by_clans: _seen_by_clans,
        // The action slots and the raise mark (SPELL-01-07/50): both mirror state already hashed
        // elsewhere (the unit's spell bar and recast map, the spell table's raised set), so they
        // stay out of the hash and the pins keep their values.
        actions: _actions,
        raised: _raised,
        hate,
        melee,
        ranged,
        head,
        shoots,
        dual_wields,
        direction,
        last_direction,
        path_direction,
        path_wish,
        path_code,
        path_wait,
        formation_walk_modifier,
        formation,
        clan,
        board_place,
        scale,
        // The creature row word (+0x208): fixed at creation from the tables both peers read and
        // never written again; its only sim-visible effect is the midnight record's second word,
        // which is hashed with the list (WORLD-01-5). Out of the hash, so the pins keep theirs.
        creature: _creature,
        good,
        job,
        next_job,
        previous_job,
        order_queue,
        manual,
        hold,
        role,
        route,
        corpse,
    } = f;
    h.u16(cell.x);
    h.u16(cell.y);
    h.u16(destination.x);
    h.u16(destination.y);
    h.u16(*countdown);
    h.u16(*countdown_carry);
    h.u16(*anim_length);
    h.u16(*anim_carry);
    h.u8(*activity);
    h.u8(*retreat_count);
    h.u16(*building);
    h.u32(*flags);
    h.u8(*race);
    h.u8(*level);
    h.u16(*owner);
    h.u32(*npc_id);
    h.u16(*unit_id);
    let crate::stats::Stats {
        armor,
        agility,
        charisma,
        dexterity,
        life,
        intelligence,
        mana,
        stamina,
        strength,
        wisdom,
        resist_fire,
        resist_ice,
        resist_mind,
        resist_black,
        walk_speed,
        fight_speed,
        cast_speed,
    } = stats;
    for a in [
        armor,
        agility,
        charisma,
        dexterity,
        life,
        intelligence,
        mana,
        stamina,
        strength,
        wisdom,
        resist_fire,
        resist_ice,
        resist_mind,
        resist_black,
        walk_speed,
        fight_speed,
        cast_speed,
    ] {
        hash_attribute(h, a);
    }
    for e in equipment {
        h.u16(*e);
    }
    h.u8(*set_bonus);
    h.u8(*dwarf_rank);
    h.u8(*range_min);
    h.u8(*range_max);
    h.u16(*master);
    h.u16(*group_leader);
    h.u8(*ai_flags);
    for HateEntry {
        figure,
        aggro,
        hate,
    } in hate
    {
        h.u16(*figure);
        h.u16(*aggro);
        h.u16(*hate);
    }
    hash_weapon(h, melee);
    hash_weapon(h, ranged);
    h.u16(*head);
    h.bool(*shoots);
    h.bool(*dual_wields);
    h.u8(direction.index());
    h.u8(last_direction.index());
    h.u8(path_direction.index());
    h.u8(*path_wish);
    h.u32(path_code.0);
    h.u8(*path_wait);
    h.i8(*formation_walk_modifier);
    h.u16(*formation);
    h.u8(*clan);
    h.u8(*board_place);
    h.u16(*scale);
    h.u8(*good);
    hash_job(h, job);
    hash_job(h, next_job);
    hash_job(h, previous_job);
    // The place of a retired flag (a second copy of the goto now kept in `previous_job`), so the
    // recorded hashes stay comparable.
    h.u8(0);
    h.len(order_queue.len());
    for j in order_queue {
        hash_job(h, j);
    }
    match manual {
        Some(m) => {
            h.u8(1);
            h.u16(m.target);
            h.u16(m.action);
            h.u16(m.sub);
        }
        None => h.u8(0),
    }
    h.bool(*hold);
    h.debug(role);
    match route {
        Some(r) => {
            h.u8(1);
            h.debug(r);
        }
        None => h.u8(0),
    }
    match corpse {
        Some(c) => {
            h.u8(1);
            h.debug(c);
        }
        None => h.u8(0),
    }
}

impl World {
    /// The world hash: one 64-bit value over everything that decides the future of the simulation
    /// (see [`SyncReport::total`] and `docs/spec/MP-01.md`). Not [`World::state_hash`], the
    /// short digest of tick, rng and figure cells that captures and goldens carry: that one
    /// stays as it is (its values are in golden files), this one is the sync contract.
    pub fn sync_hash(&self) -> u64 {
        self.sync_report().total()
    }

    /// The hash of every subsystem, so a mismatch names where it started.
    pub fn sync_report(&self) -> SyncReport {
        let mut parts = [0u64; 17];
        let mut set = |s: Subsystem, f: &dyn Fn(&mut SyncHasher)| {
            let mut h = SyncHasher::new();
            h.str(s.name());
            f(&mut h);
            if let Some(slot) = parts.get_mut(s as usize) {
                *slot = h.finish();
            }
        };

        set(Subsystem::Core, &|h| self.sync_core(h));
        set(Subsystem::Grid, &|h| self.grid.sync_hash(h));
        set(Subsystem::Figures, &|h| self.sync_figures(h));
        set(Subsystem::Buildings, &|h| {
            h.debug(&self.buildings);
            h.len(self.portals.len());
            for p in &self.portals {
                h.debug(p);
            }
            h.debug(&self.map_objects);
        });
        set(Subsystem::Rts, &|h| self.rts.sync_hash(h));
        set(Subsystem::Players, &|h| {
            // The teams (MP-02-01): the seat table's clan bytes are sim state the hostility
            // tests read.
            h.debug(&self.player_clans);
            h.debug(&self.battle);
            h.debug(&self.player_stats);
            h.len(self.claimed_monuments.len());
            for m in &self.claimed_monuments {
                h.u16(m.cell.x);
                h.u16(m.cell.y);
                h.u16(m.player);
            }
            // The strategy AI is its own part (the engine's own AI sum, 0x006CD500): see
            // `Subsystem::Ai`.
        });
        set(Subsystem::Ai, &|h| self.ai.sync_hash(h));
        set(Subsystem::Spells, &|h| {
            self.handlers.sync_hash(h);
            // The bindstone's shots (WORLD-01-6) decide future damage, so a networked game hashes
            // them with the option word; the single-player word is 0 and adds nothing.
            if self.monument_bullets_on {
                h.u16(1);
                h.debug(&self.monument_shots);
            }
        });
        set(Subsystem::Effects, &|h| h.debug(&self.visual_effects));
        set(Subsystem::Loot, &|h| self.loot.sync_hash(h));
        set(Subsystem::Trade, &|h| self.trade.sync_hash(h));
        set(Subsystem::Xp, &|h| self.xp.sync_hash(h));
        set(Subsystem::Heroes, &|h| self.heroes.sync_hash(h));
        set(Subsystem::Formations, &|h| h.debug(&self.formations));
        set(Subsystem::Visibility, &|h| self.visibility.sync_hash(h));
        set(Subsystem::Script, &|h| self.handlers.script_hash(h));
        set(Subsystem::Outputs, &|h| {
            self.handlers.sync_outputs(h);
            self.loot.sync_outputs(h);
            self.trade.sync_outputs(h);
            self.xp.sync_outputs(h);
            self.heroes.sync_outputs(h);
            self.rts.sync_outputs(h);
            h.debug(&self.respawn_notices);
            h.debug(&self.respawned);
        });
        SyncReport {
            tick: self.tick,
            parts,
        }
    }

    fn sync_core(&self, h: &mut SyncHasher) {
        // Destructured so that a field added to `World` has to be classified here. Fields named
        // with a leading underscore are deliberately not hashed; the reason is next to each.
        let World {
            tick,
            rules,
            mods,
            mods_hash,
            rng,
            weather_roll,
            weather,
            // The scripts read it (`IsInfoTextActive`): the tutorial's chain waits on it.
            info_text,
            // Hashed in their own subsystem.
            grid: _grid,
            jobs,
            handlers: _handlers,
            battle: _battle,
            // The teams: hashed in the players' subsystem below (from `self.player_clans`).
            player_clans: _player_clans,
            loot: _loot,
            trade: _trade,
            xp: _xp,
            player_stats: _player_stats,
            buildings: _buildings,
            claimed_monuments: _claimed_monuments,
            rts: _rts,
            visual_effects: _visual_effects,
            visibility: _visibility,
            // Hashed in its own subsystem (the strategy AI, AI-01-60).
            ai: _ai,
            heroes: _heroes,
            formations: _formations,
            portals: _portals,
            map_objects: _map_objects,
            figures: _figures,
            routes: _routes,
            // The waiting figures of the plan budget (ours, PERF-01-STAGGER-18): hashed in the
            // figures' subsystem with the routes; the allowance is a per-tick scratch value the
            // tick's start rebuilds from the queue, and the last tick's plan count is a
            // diagnostic, so neither is hashed (a hash or a save is taken between ticks, where
            // the allowance is empty).
            plan_queue: _plan_queue,
            plan_allowance: _plan_allowance,
            plans_this_tick: _plans_this_tick,
            // The order-stagger switch and its queue (ours, PERF-01-STAGGER-18): hashed in the
            // figures' subsystem while the switch is on, so the world keeps the engine's hash with
            // the option off (the default, owner 11-24) and a peer whose flag or queue differs is
            // caught while it is on.
            order_stagger: _order_stagger,
            // Hashed below, only while the option is on (FORMATION-01-11).
            formation_fight: _formation_fight,
            formation_assaults: _formation_assaults,
            regen_food: _regen_food,
            // The bindstone's bullets (WORLD-01-6): hashed in the spells subsystem while the
            // engine's option word is on (a networked game); a single-player world keeps the word
            // 0 and both are out of the hash, so the free-game pin holds.
            monument_bullets_on: _monument_bullets_on,
            monument_shots: _monument_shots,
            // The delayed-event queue (0x006E0120, FIG-JOB-01): sim state, saved in chunk
            // 0x27, hashed in the core below.
            delayed,
            // The coarse node graph, updated in place (PATH-01-13) and carried by the save
            // (PATH-01-14). Not hashed itself: peers with one history hold one table, and the
            // hashed routes name its nodes.
            quads: _quads,
            // The block answers a rebuild reuses (placestutter20): derived from the grid as
            // `quads` is, and nothing the sim reads.
            quad_cache: _quad_cache,
            // Static catalogues from the install (the same files on every peer; the mod set that
            // selects them is in `mods_hash`): units, footprints.
            units: _units,
            footprints: _footprints,
            platform,
            avatar_head,
            // The player database's hero-block type word (SAVE-01-63): read from the hero block
            // on a load and written to fresh saves, a constant of the running game like the
            // engine's player database, which its checksum sums do not cover (CORE-01-10). It is
            // sim-relevant since parity212 - the kill reward reads it as the group key (group 1
            // shares the base among the members, FIG-STAT-T6 rule 2) - and is set from the game
            // kind and the map path at the build (4 versus, 1 co-op, 3/4/7 the campaign), the
            // same on every peer in a lobby game, so peers agree without hashing it.
            avatar_type: _avatar_type,
            difficulty,
            auto_attack,
            // Ours: switched on by the app's setting after a load, as the rule's own mode is
            // re-read; it is not part of the saved world, so a save/load compare must not see it.
            avatar_chase: _avatar_chase,
            avatar_chase_base: _avatar_chase_base,
            avatar_chase_owner: _avatar_chase_owner,
            // Sim state (O5-27): where a chasing player figure walks back to. Ordered map.
            hunt_origin,
            bind_points,
            foreign_bind_points,
            active_bind_points,
            map_start,
            // Load-time configuration (where a new campaign places the avatar, SCRIPT-01-60):
            // read by `campaign_start_place` only, before the first tick.
            default_arrival: _default_arrival,
            respawns,
            avatar_fell,
            // Output buffers: see Subsystem::Outputs.
            respawn_notices: _respawn_notices,
            respawned: _respawned,
            respawn_map_changes: _respawn_map_changes,
            map_change,
            // The player database's display name (SAVE-01-T17): user text, not sim state - the
            // same name reaches every peer from its own save, and two runs of one world must not
            // differ because a player typed another name.
            player_name: _player_name,
        } = self;
        h.u64(*tick);
        h.u64(rules.hash());
        h.len(mods.len());
        for m in mods {
            h.str(m);
        }
        h.str(mods_hash);
        h.debug(rng);
        h.u8(*weather_roll);
        h.debug(weather);
        h.debug(info_text);
        h.debug(jobs);
        h.u32(*platform);
        h.u16(*avatar_head);
        h.u8(*difficulty);
        h.debug(auto_attack);
        h.len(hunt_origin.len());
        for (slot, cell) in hunt_origin {
            h.u16(*slot);
            h.u16(cell.x);
            h.u16(cell.y);
        }
        h.debug(bind_points);
        h.debug(foreign_bind_points);
        h.debug(active_bind_points);
        h.debug(map_start);
        h.debug(respawns);
        // Only while an avatar is down, so the pins of a world without a death stand.
        if !avatar_fell.is_empty() {
            h.debug(avatar_fell);
        }
        h.debug(map_change);
        h.len(delayed.len());
        for e in delayed {
            h.u16(e.ticks);
            h.u16(e.figure);
            h.u8(e.kind);
            h.u8(e.cell);
        }
    }

    fn sync_figures(&self, h: &mut SyncHasher) {
        h.len(self.figures.len());
        for (slot, f) in &self.figures {
            h.u16(*slot);
            hash_figure(h, f);
        }
        h.len(self.routes.len());
        for (slot, route) in &self.routes {
            h.u16(*slot);
            h.len(route.len());
            for n in route {
                h.u32(*n);
            }
        }
        h.len(self.regen_food.len());
        for (owner, [a, b]) in &self.regen_food {
            h.u16(*owner);
            h.u32(*a);
            h.u32(*b);
        }
        // The waiting figures of a staggered order (ours, PERF-01-STAGGER-18): whose turn comes
        // next decides which plan is made on which tick, so a peer with another queue would walk
        // its figures differently. While the option is off nothing is written, so the world keeps
        // the hash it had before the option existed (owner 11-24: off is the engine's rule).
        if self.order_stagger {
            h.u8(1);
            h.len(self.plan_queue.len());
            for slot in &self.plan_queue {
                h.u16(*slot);
            }
        }
        // "Formations fight on the way" (ours, FORMATION-01-11): nothing while it is off.
        if self.formation_fight {
            h.u8(2);
            h.debug(&self.formation_assaults);
        }
    }
}

impl crate::map::MapGrid {
    /// The cell array and heights. The tile table is the map's static data and the object tops
    /// are stamped with the objects: both are part of the stream too (cheap).
    pub(crate) fn sync_hash(&self, h: &mut SyncHasher) {
        let crate::map::MapGrid {
            size,
            cells,
            heights,
            tiles,
            object_tops,
        } = self;
        h.u16(*size);
        h.len(cells.len());
        for c in cells {
            let crate::map::CellState {
                flags,
                sector,
                path_bits,
                tile,
            } = *c;
            h.u64(
                u64::from(flags)
                    | u64::from(sector) << 16
                    | u64::from(path_bits) << 32
                    | u64::from(tile) << 40,
            );
        }
        h.u16s(heights);
        h.len(tiles.len());
        for t in tiles {
            h.bytes(&t.bytes);
        }
        h.len(object_tops.len());
        for (c, top) in object_tops {
            h.u16(c.x);
            h.u16(c.y);
            h.u16(*top);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod hunt_origin_tests {
    use crate::{Cell, JobTable, MapGrid, World};

    /// O5-27: where a chasing player figure walks back to is sim state: a different post, or none,
    /// changes the world's sync hash, and the same post hashes the same.
    #[test]
    fn a_different_hunt_origin_changes_the_sync_hash() {
        let world = || World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let mut a = world();
        let mut b = world();
        assert_eq!(a.sync_hash(), b.sync_hash());
        a.hunt_origin.insert(3, Cell::new(10, 10));
        assert_ne!(a.sync_hash(), b.sync_hash(), "a post is hashed");
        b.hunt_origin.insert(3, Cell::new(10, 10));
        assert_eq!(a.sync_hash(), b.sync_hash());
        b.hunt_origin.insert(3, Cell::new(11, 10));
        assert_ne!(a.sync_hash(), b.sync_hash(), "another cell is another hash");
    }
}
