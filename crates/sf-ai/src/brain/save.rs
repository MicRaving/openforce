// SPDX-License-Identifier: GPL-3.0-or-later
//! A computer seat's decision state in a savegame (SAVE-01-T19, tracker row AI-LOAD).
//!
//! The free game's seat lives beside the world, not in it: the [`Brain`]'s plans and clocks, the
//! [`Memory`] of what it saw and how often it may still act. The loader used to recreate every
//! seat with [`crate::Skirmish::add_seat`] and an empty brain, so a player who saved and loaded
//! met a seat that had forgotten its wave clock and its build order and started over (pt-free5
//! F5-5: no figure and no building for 4400 ticks after F9). This module writes that state into
//! the save's OpenForce extras image (`crate::extras`, version 14; the application passes the
//! bytes) and puts it back on the load.
//!
//! What is saved and what is not:
//! - every field of [`Brain`] (the struct is destructured without `..`, so a field added later is
//!   a compile error here until its author decides), every field of [`Memory`], the seat's
//!   `next_step` and its APM window (`sent`), and its four report counters;
//! - the seat race's AI profile, the parameters it resolves to and the profile's fingerprint
//!   (AI-02-40/-41, section version 3): a reload plays the match the player saved whatever the
//!   difficulty and the live mod's section resolve to now (owner D4), and the load checks the two
//!   against each other before it takes the record;
//! - `ranker` (a host's [`crate::brain::SpellRank`] from a mod) is not written - a trait object
//!   has no bytes; the host that installs one installs it again. `None` on the load;
//! - the seat's [`SeatSight`] is not written: it *is* the world's fog grid of that seat, which
//!   the extras image already carries (version 12, SAVE-01-T18), and
//!   [`SeatSight::update`] copies the world's grid at every step;
//! - `stats.by_kind` (a report's tally by command name) is not written: nothing decides a tick
//!   from it, and its keys are `&'static str`. The four counters do continue.
//!
//! A save without the section (every save written before this version, and every campaign save)
//! loads exactly as before: the seats are the empty brains the loader makes.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use sf_game::rts::objects::Deposit;
use sf_game::rts::Resource;
use sf_game::Cell;

use crate::brain::gorges::Gorge;
use crate::brain::{ArmyMode, Brain, Style};
use crate::command::Command;
use crate::difficulty::{Defence, Difficulty, Params};
use crate::observe::{Knowledge, Memory, MonumentView, Role, Structure, Unit};
use crate::profile::{AiProfile, ArmyWeight};
use crate::{SeatSetup, SeatStats, Skirmish};
use sf_game::ai::FreeGameRaid;

/// The section's version (1: the first; 2: the home guard of the defence presets, AI-02-37; 3:
/// the race's AI profile, its resolved parameters and its fingerprint, AI-02-40/-41; 4: the free
/// game's raid constants in the parameters, AI-04). A save whose
/// section is another version is ignored, not guessed at, and a seat the record cannot be read
/// for keeps the empty brain the loader gave it - the save itself still loads.
pub const VERSION: u16 = 4;

/// A bound on every count a save's record may name (a corrupt count must not allocate).
const MAX_ITEMS: usize = 1 << 20;
/// A seat's text (a report note) is short; a longer one is cut rather than refused.
const MAX_TEXT: usize = 4096;

fn bad(what: &str) -> String {
    format!("the seats' state: {what}")
}

// ---------------------------------------------------------------------------
// bytes
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn usize(&mut self, v: usize) {
        self.u64(u64::try_from(v).unwrap_or(u64::MAX));
    }
    fn cell(&mut self, c: Cell) {
        self.u16(c.x);
        self.u16(c.y);
    }
    fn opt_cell(&mut self, c: Option<Cell>) {
        match c {
            Some(c) => {
                self.bool(true);
                self.cell(c);
            }
            None => self.bool(false),
        }
    }
    fn opt_u64(&mut self, v: Option<u64>) {
        match v {
            Some(v) => {
                self.bool(true);
                self.u64(v);
            }
            None => self.bool(false),
        }
    }
    fn opt_u16(&mut self, v: Option<u16>) {
        match v {
            Some(v) => {
                self.bool(true);
                self.u16(v);
            }
            None => self.bool(false),
        }
    }
    fn text(&mut self, text: &str) {
        let bytes = text.as_bytes();
        let len = bytes.len().min(MAX_TEXT);
        self.usize(len);
        self.0.extend_from_slice(bytes.get(..len).unwrap_or(&[]));
    }
    fn cells(&mut self, cells: &[Cell]) {
        self.usize(cells.len());
        for c in cells {
            self.cell(*c);
        }
    }
    fn handles(&mut self, figures: &[u16]) {
        self.usize(figures.len());
        for f in figures {
            self.u16(*f);
        }
    }
}

struct In<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .at
            .checked_add(n)
            .ok_or_else(|| bad("a length overflows"))?;
        let bytes = self
            .bytes
            .get(self.at..end)
            .ok_or_else(|| bad("the record is cut short"))?;
        self.at = end;
        Ok(bytes)
    }
    fn u8(&mut self) -> Result<u8, String> {
        self.take(1).map(|b| b.first().copied().unwrap_or(0))
    }
    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
            b.get(2).copied().unwrap_or(0),
            b.get(3).copied().unwrap_or(0),
        ]))
    }
    fn u64(&mut self) -> Result<u64, String> {
        let b = self.take(8)?;
        let mut w = [0u8; 8];
        for (dst, src) in w.iter_mut().zip(b) {
            *dst = *src;
        }
        Ok(u64::from_le_bytes(w))
    }
    fn i32(&mut self) -> Result<i32, String> {
        self.u32().map(|v| i32::from_le_bytes(v.to_le_bytes()))
    }
    fn f32(&mut self) -> Result<f32, String> {
        self.u32().map(f32::from_bits)
    }
    fn bool(&mut self) -> Result<bool, String> {
        self.u8().map(|b| b != 0)
    }
    fn usize(&mut self) -> Result<usize, String> {
        let v = self.u64()?;
        usize::try_from(v).map_err(|_| bad("a count is too large"))
    }
    /// A count of items, refused when it names more than a save may hold.
    fn items(&mut self) -> Result<usize, String> {
        let n = self.usize()?;
        if n > MAX_ITEMS {
            return Err(bad(&format!("{n} items")));
        }
        Ok(n)
    }
    fn cell(&mut self) -> Result<Cell, String> {
        Ok(Cell::new(self.u16()?, self.u16()?))
    }
    fn opt_cell(&mut self) -> Result<Option<Cell>, String> {
        if self.bool()? {
            Ok(Some(self.cell()?))
        } else {
            Ok(None)
        }
    }
    fn opt_u64(&mut self) -> Result<Option<u64>, String> {
        if self.bool()? {
            Ok(Some(self.u64()?))
        } else {
            Ok(None)
        }
    }
    fn opt_u16(&mut self) -> Result<Option<u16>, String> {
        if self.bool()? {
            Ok(Some(self.u16()?))
        } else {
            Ok(None)
        }
    }
    fn text(&mut self) -> Result<String, String> {
        let n = self.usize()?;
        if n > MAX_TEXT {
            return Err(bad(&format!("a note of {n} bytes")));
        }
        let bytes = self.take(n)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
    fn cells(&mut self) -> Result<Vec<Cell>, String> {
        let n = self.items()?;
        let mut out = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            out.push(self.cell()?);
        }
        Ok(out)
    }
    fn handles(&mut self) -> Result<Vec<u16>, String> {
        let n = self.items()?;
        let mut out = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            out.push(self.u16()?);
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// the commands a seat last sent
// ---------------------------------------------------------------------------

fn put_command(w: &mut Out, cmd: &Command) {
    match cmd {
        Command::Walk { figure, to, run } => {
            w.u8(0);
            w.u16(*figure);
            w.cell(*to);
            w.bool(*run);
        }
        Command::GroupWalk { figures, to } => {
            w.u8(1);
            w.handles(figures);
            w.cell(*to);
        }
        Command::Attack { figure, target } => {
            w.u8(2);
            w.u16(*figure);
            w.u16(*target);
        }
        Command::AttackBuilding { figure, building } => {
            w.u8(3);
            w.u16(*figure);
            w.u16(*building);
        }
        Command::AttackMonument { figure, object } => {
            w.u8(4);
            w.u16(*figure);
            w.u16(*object);
        }
        Command::Cast {
            figure,
            spell,
            target,
        } => {
            w.u8(5);
            w.u16(*figure);
            w.u16(*spell);
            w.u16(*target);
        }
        Command::CastAt { figure, spell, at } => {
            w.u8(6);
            w.u16(*figure);
            w.u16(*spell);
            w.cell(*at);
        }
        Command::Stop { figure } => {
            w.u8(7);
            w.u16(*figure);
        }
        Command::Claim { object } => {
            w.u8(8);
            w.u16(*object);
        }
        Command::QueueWorker { monument } => {
            w.u8(9);
            w.u16(*monument);
        }
        Command::QueueUnit { monument, unit } => {
            w.u8(10);
            w.u16(*monument);
            w.u16(*unit);
        }
        Command::SummonHero { monument, slot } => {
            w.u8(11);
            w.u16(*monument);
            w.u8(*slot);
        }
        Command::Place {
            kind,
            cell,
            builders,
        } => {
            w.u8(12);
            w.u8(*kind);
            w.cell(*cell);
            w.handles(builders);
        }
        Command::Build { workers, building } => {
            w.u8(13);
            w.handles(workers);
            w.u16(*building);
        }
        Command::Gather { worker, object } => {
            w.u8(14);
            w.u16(*worker);
            w.u16(*object);
        }
        Command::Employ { worker, building } => {
            w.u8(15);
            w.u16(*worker);
            w.u16(*building);
        }
        Command::BuyArmyLevel { level } => {
            w.u8(16);
            w.u8(*level);
        }
        Command::Respawn => w.u8(17),
    }
}

fn get_command(r: &mut In<'_>) -> Result<Command, String> {
    Ok(match r.u8()? {
        0 => Command::Walk {
            figure: r.u16()?,
            to: r.cell()?,
            run: r.bool()?,
        },
        1 => Command::GroupWalk {
            figures: r.handles()?,
            to: r.cell()?,
        },
        2 => Command::Attack {
            figure: r.u16()?,
            target: r.u16()?,
        },
        3 => Command::AttackBuilding {
            figure: r.u16()?,
            building: r.u16()?,
        },
        4 => Command::AttackMonument {
            figure: r.u16()?,
            object: r.u16()?,
        },
        5 => Command::Cast {
            figure: r.u16()?,
            spell: r.u16()?,
            target: r.u16()?,
        },
        6 => Command::CastAt {
            figure: r.u16()?,
            spell: r.u16()?,
            at: r.cell()?,
        },
        7 => Command::Stop { figure: r.u16()? },
        8 => Command::Claim { object: r.u16()? },
        9 => Command::QueueWorker { monument: r.u16()? },
        10 => Command::QueueUnit {
            monument: r.u16()?,
            unit: r.u16()?,
        },
        11 => Command::SummonHero {
            monument: r.u16()?,
            slot: r.u8()?,
        },
        12 => Command::Place {
            kind: r.u8()?,
            cell: r.cell()?,
            builders: r.handles()?,
        },
        13 => Command::Build {
            workers: r.handles()?,
            building: r.u16()?,
        },
        14 => Command::Gather {
            worker: r.u16()?,
            object: r.u16()?,
        },
        15 => Command::Employ {
            worker: r.u16()?,
            building: r.u16()?,
        },
        16 => Command::BuyArmyLevel { level: r.u8()? },
        17 => Command::Respawn,
        other => return Err(bad(&format!("command {other}"))),
    })
}

// ---------------------------------------------------------------------------
// the brain
// ---------------------------------------------------------------------------

/// The army mode as a byte: 0 Muster, 1 Attack (a cell), 2 Retreat (a tick), 3 the retired
/// whole-army defence march (AI-02-29). Mode 3 stays in the format so an old save still loads;
/// no step enters the variant, and the first step after a load musters it (`military::step`).
fn put_mode(w: &mut Out, mode: &ArmyMode) {
    match mode {
        ArmyMode::Muster => w.u8(0),
        ArmyMode::Attack { target } => {
            w.u8(1);
            w.cell(*target);
        }
        ArmyMode::Retreat { until } => {
            w.u8(2);
            w.u64(*until);
        }
        ArmyMode::Defend => w.u8(3),
    }
}

/// See [`put_mode`]: mode 3 was the whole-army defence march, which the engine has not got
/// (AI-02-29); an old save's seat loads it and its next step musters.
fn get_mode(r: &mut In<'_>) -> Result<ArmyMode, String> {
    Ok(match r.u8()? {
        0 => ArmyMode::Muster,
        1 => ArmyMode::Attack { target: r.cell()? },
        2 => ArmyMode::Retreat { until: r.u64()? },
        3 => ArmyMode::Defend,
        other => return Err(bad(&format!("army mode {other}"))),
    })
}

fn put_difficulty(w: &mut Out, d: Difficulty) {
    w.u8(d.level());
}

fn get_difficulty(r: &mut In<'_>) -> Result<Difficulty, String> {
    let level = r.u8()?;
    if level > 3 {
        return Err(bad(&format!("difficulty {level}")));
    }
    Ok(Difficulty::from_level(level))
}

fn put_style(w: &mut Out, style: &Option<Style>) {
    match style {
        Some(s) => {
            w.bool(true);
            w.u16(s.first_attack);
            w.f32(s.aggression);
            w.u64(s.opening_key);
            w.u64(s.unit_taste);
            w.bool(s.flank_left);
        }
        None => w.bool(false),
    }
}

fn get_style(r: &mut In<'_>) -> Result<Option<Style>, String> {
    if !r.bool()? {
        return Ok(None);
    }
    Ok(Some(Style {
        first_attack: r.u16()?,
        aggression: r.f32()?,
        opening_key: r.u64()?,
        unit_taste: r.u64()?,
        flank_left: r.bool()?,
    }))
}

// ---------------------------------------------------------------------------
// the profile and the parameters it resolves to (AI-02-40/-41, D4)
// ---------------------------------------------------------------------------

/// The race's sparse profile as bytes: one presence byte per field, then the value, so an
/// Automatic profile costs six bytes and a save of a seat without one stays short.
fn put_profile(w: &mut Out, profile: &AiProfile) {
    w.bool(profile.attack_margin_shift.is_some());
    if let Some(shift) = profile.attack_margin_shift {
        w.f32(shift);
    }
    w.bool(profile.first_raid_delay.is_some());
    if let Some(delay) = profile.first_raid_delay {
        w.i32(delay);
    }
    w.bool(profile.home_crew_shift.is_some());
    if let Some(shift) = profile.home_crew_shift {
        w.u8(shift as u8);
    }
    w.bool(profile.defence.is_some());
    if let Some(defence) = profile.defence {
        w.u8(defence_byte(defence));
    }
    w.bool(profile.build_order.is_some());
    if let Some(order) = &profile.build_order {
        w.usize(order.len());
        for kind in order {
            w.u16(*kind);
        }
    }
    w.bool(profile.army.is_some());
    if let Some(army) = &profile.army {
        w.usize(army.len());
        for weight in army {
            w.u16(weight.unit);
            w.u8(weight.weight);
        }
    }
}

fn get_profile(r: &mut In<'_>) -> Result<AiProfile, String> {
    let attack_margin_shift = if r.bool()? { Some(r.f32()?) } else { None };
    let first_raid_delay = if r.bool()? { Some(r.i32()?) } else { None };
    let home_crew_shift = if r.bool()? {
        Some(i8::try_from(r.u8()?).map_err(|_| bad("the home crew shift"))?)
    } else {
        None
    };
    let defence = if r.bool()? {
        Some(get_defence(r.u8()?)?)
    } else {
        None
    };
    let build_order = if r.bool()? {
        let n = r.items()?;
        let mut order = Vec::with_capacity(n.min(64));
        for _ in 0..n {
            order.push(r.u16()?);
        }
        Some(order)
    } else {
        None
    };
    let army = if r.bool()? {
        let n = r.items()?;
        let mut army = Vec::with_capacity(n.min(64));
        for _ in 0..n {
            army.push(ArmyWeight {
                unit: r.u16()?,
                weight: r.u8()?,
            });
        }
        Some(army)
    } else {
        None
    };
    let profile = AiProfile {
        attack_margin_shift,
        first_raid_delay,
        home_crew_shift,
        defence,
        build_order,
        army,
    };
    // A record is read, not repaired: a profile outside the schema's bounds is a record this
    // build does not take (the same rule as a section of another version).
    profile.validate().map_err(|e| bad(&e))?;
    Ok(profile)
}

fn defence_byte(defence: Defence) -> u8 {
    match defence {
        Defence::Light => 0,
        Defence::Choke => 1,
        Defence::Fortified => 2,
    }
}

fn get_defence(byte: u8) -> Result<Defence, String> {
    Ok(match byte {
        0 => Defence::Light,
        1 => Defence::Choke,
        2 => Defence::Fortified,
        other => return Err(bad(&format!("defence preset {other}"))),
    })
}

/// The parameters the seat plays by: the difficulty's with the profile's bounded shifts. They are
/// written so a reload cannot resolve differently under a later build's bounds (D4), and the load
/// checks them against the profile it also wrote.
fn put_params(w: &mut Out, p: &Params) {
    w.u64(p.period);
    w.u64(p.jitter);
    w.u32(p.apm);
    w.bool(p.focus_fire);
    w.bool(p.kite);
    w.u32(p.pull_back_hurt);
    w.u32(p.hero_retreat);
    w.f32(p.retreat_ratio);
    w.f32(p.attack_margin);
    w.u32(p.first_raid_wait);
    w.u8(p.home_crew);
    w.u16(p.first_attack.0);
    w.u16(p.first_attack.1);
    w.f32(p.army_share);
    w.u16(p.workers);
    w.u16(p.inattention);
    w.bool(p.save_for_plans);
    w.u8(p.tech);
    w.bool(p.regroup);
    w.bool(p.flank);
    w.u8(defence_byte(p.defence));
    w.bool(p.scout);
    w.bool(p.expand);
    w.bool(p.hero_spells);
    // The free game's raid constants (AI-04, version 4): the script's keys as the seat read them,
    // so a reload plays the match the player saved even when a mod's file changed since.
    w.i32(p.raid.min_home_crew);
    w.i32(p.raid.max_home_crew);
    w.i32(p.raid.standby_crew);
    w.i32(p.raid.scout_group_size);
    w.i32(p.raid.max_scout_groups);
    w.u32(p.raid.alarmed_wait);
    w.u32(p.raid.attack_wait);
    w.u32(p.raid.attack_frequency);
    w.i32(p.raid.attack_group_size);
    w.u16(p.raid.range);
}

fn get_params(r: &mut In<'_>, version: u16) -> Result<Params, String> {
    Ok(Params {
        period: r.u64()?,
        jitter: r.u64()?,
        apm: r.u32()?,
        focus_fire: r.bool()?,
        kite: r.bool()?,
        pull_back_hurt: r.u32()?,
        hero_retreat: r.u32()?,
        retreat_ratio: r.f32()?,
        attack_margin: r.f32()?,
        first_raid_wait: r.u32()?,
        home_crew: r.u8()?,
        first_attack: (r.u16()?, r.u16()?),
        army_share: r.f32()?,
        workers: r.u16()?,
        inattention: r.u16()?,
        save_for_plans: r.bool()?,
        tech: r.u8()?,
        regroup: r.bool()?,
        flank: r.bool()?,
        defence: get_defence(r.u8()?)?,
        scout: r.bool()?,
        expand: r.bool()?,
        hero_spells: r.bool()?,
        // Version 3 (before AI-04) has no raid constants: the seat's baseline applies, as it did
        // when those records were written.
        raid: if version >= 4 {
            FreeGameRaid {
                min_home_crew: r.i32()?,
                max_home_crew: r.i32()?,
                standby_crew: r.i32()?,
                scout_group_size: r.i32()?,
                max_scout_groups: r.i32()?,
                alarmed_wait: r.u32()?,
                attack_wait: r.u32()?,
                attack_frequency: r.u32()?,
                attack_group_size: r.i32()?,
                range: r.u16()?,
            }
        } else {
            FreeGameRaid::default()
        },
    })
}

fn put_brain(w: &mut Out, brain: &Brain) {
    // Destructured without `..` on purpose: a field added to `Brain` later stops compiling here
    // until its author says what the load does with it (SAVE-01-T19).
    let Brain {
        difficulty,
        params,
        profile,
        style,
        mode,
        rally,
        waves,
        first_pool,
        last_wave,
        wave,
        guard,
        // A report of the last army step, rebuilt by the next one: not saved.
        army_seen: _,
        scout,
        targets,
        last,
        placed,
        blocked,
        siteless_since,
        ranker,
        idle_since,
        dead_huts,
        notes,
        focus,
        flank,
        explore,
        site_progress,
        avatar_still,
        explore_turn,
        visit,
        beaten_by,
        march_still,
        dead_since,
        hold,
        clear_camp,
        explore_avoid,
        cleared,
        sweep,
        sweep_revisit,
        sweep_turn,
        revisited,
        last_enemy,
        gorges,
        tier_ready,
        summary_at,
    } = brain;
    // `params` is the difficulty's with the profile's bounded shifts (AI-02-41). Both are
    // written, and the load checks them against each other: a save names the parameters the seat
    // actually played, whatever a later build's bounds or a changed mod would resolve to (D4).
    // `ranker` is a host's trait object (a mod's spell ranker): no bytes. The host installs it
    // again; a loaded seat keeps the brain's own order (`None`).
    let _ranker = ranker;

    put_difficulty(w, *difficulty);
    put_profile(w, profile);
    put_params(w, params);
    w.u64(profile.fingerprint());
    put_style(w, style);
    put_mode(w, mode);
    w.opt_cell(*rally);
    w.u32(*waves);
    w.opt_u64(*first_pool);
    w.opt_u64(*last_wave);
    w.handles(wave);
    w.handles(guard);
    match scout {
        Some((figure, cell)) => {
            w.bool(true);
            w.u16(*figure);
            w.cell(*cell);
        }
        None => w.bool(false),
    }
    w.cells(targets);
    w.usize(last.len());
    for (figure, (cmd, tick)) in last {
        w.u16(*figure);
        put_command(w, cmd);
        w.u64(*tick);
    }
    w.usize(placed.len());
    for (index, tick) in placed {
        w.u16(*index);
        w.u64(*tick);
    }
    for map in [blocked, siteless_since] {
        w.usize(map.len());
        for (kind, tick) in map {
            w.u8(*kind);
            w.u64(*tick);
        }
    }
    w.usize(idle_since.len());
    for (figure, tick) in idle_since {
        w.u16(*figure);
        w.u64(*tick);
    }
    w.usize(dead_huts.len());
    for hut in dead_huts {
        w.u16(*hut);
    }
    w.usize(notes.len());
    for (tick, text) in notes {
        w.u64(*tick);
        w.text(text);
    }
    w.opt_u16(*focus);
    match flank {
        Some((figures, cell)) => {
            w.bool(true);
            w.handles(figures);
            w.cell(*cell);
        }
        None => w.bool(false),
    }
    w.bool(*explore);
    w.usize(site_progress.len());
    for (site, (progress, tick)) in site_progress {
        w.u16(*site);
        w.u16(*progress);
        w.u64(*tick);
    }
    w.cell(avatar_still.0);
    w.u64(avatar_still.1);
    w.u64(*explore_turn);
    w.opt_cell(*visit);
    w.u32(*beaten_by);
    w.cell(march_still.0);
    w.u64(march_still.1);
    w.opt_u64(*dead_since);
    match hold {
        Some((cell, tick)) => {
            w.bool(true);
            w.cell(*cell);
            w.u64(*tick);
        }
        None => w.bool(false),
    }
    w.opt_cell(*clear_camp);
    w.cells(explore_avoid);
    w.usize(cleared.len());
    for (cell, tick) in cleared {
        w.cell(*cell);
        w.u64(*tick);
    }
    w.opt_cell(*sweep);
    w.bool(*sweep_revisit);
    w.u32(*sweep_turn);
    w.usize(revisited.len());
    for ((x, y), tick) in revisited {
        w.u16(*x);
        w.u16(*y);
        w.u64(*tick);
    }
    match last_enemy {
        Some((cell, tick)) => {
            w.bool(true);
            w.cell(*cell);
            w.u64(*tick);
        }
        None => w.bool(false),
    }
    match gorges {
        Some((home, list)) => {
            w.bool(true);
            w.cell(*home);
            w.usize(list.len());
            for g in list {
                w.cell(g.cell);
                w.cell(g.inner);
                w.u16(g.width);
                w.u16(g.steps);
                w.cells(&g.throat);
            }
        }
        None => w.bool(false),
    }
    for tier in tier_ready {
        w.opt_u64(*tier);
    }
    w.opt_u64(*summary_at);
}

fn get_brain(r: &mut In<'_>, version: u16) -> Result<Brain, String> {
    let difficulty = get_difficulty(r)?;
    let profile = get_profile(r)?;
    let params = get_params(r, version)?;
    let fingerprint = r.u64()?;
    // The record's own consistency (D4): the profile's hash must be the one written with it, and
    // the parameters must be what that profile resolves to on that difficulty. A record that
    // fails either is not read (the seat keeps the loader's brain), never silently repaired.
    if profile.fingerprint() != fingerprint {
        return Err(bad(
            "the seat's profile fingerprint does not match the profile it is written with",
        ));
    }
    if profile.resolve_with_raid(difficulty, params.raid) != params {
        return Err(bad(
            "the seat's parameters disagree with the difficulty and profile they are written with",
        ));
    }
    let style = get_style(r)?;
    let mode = get_mode(r)?;
    let rally = r.opt_cell()?;
    let waves = r.u32()?;
    let first_pool = r.opt_u64()?;
    let last_wave = r.opt_u64()?;
    let wave = r.handles()?;
    let guard = r.handles()?;
    let scout = if r.bool()? {
        Some((r.u16()?, r.cell()?))
    } else {
        None
    };
    let targets = r.cells()?;
    let n = r.items()?;
    let mut last = BTreeMap::new();
    for _ in 0..n {
        let figure = r.u16()?;
        let cmd = get_command(r)?;
        last.insert(figure, (cmd, r.u64()?));
    }
    let n = r.items()?;
    let mut placed = BTreeMap::new();
    for _ in 0..n {
        placed.insert(r.u16()?, r.u64()?);
    }
    let mut get_plan_ticks = || -> Result<BTreeMap<u8, u64>, String> {
        let n = r.items()?;
        let mut out = BTreeMap::new();
        for _ in 0..n {
            out.insert(r.u8()?, r.u64()?);
        }
        Ok(out)
    };
    let blocked = get_plan_ticks()?;
    let siteless_since = get_plan_ticks()?;
    let n = r.items()?;
    let mut idle_since = BTreeMap::new();
    for _ in 0..n {
        idle_since.insert(r.u16()?, r.u64()?);
    }
    let n = r.items()?;
    let mut dead_huts = BTreeSet::new();
    for _ in 0..n {
        dead_huts.insert(r.u16()?);
    }
    let n = r.items()?;
    let mut notes = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        let tick = r.u64()?;
        notes.push((tick, r.text()?));
    }
    let focus = r.opt_u16()?;
    let flank = if r.bool()? {
        Some((r.handles()?, r.cell()?))
    } else {
        None
    };
    let explore = r.bool()?;
    let n = r.items()?;
    let mut site_progress = BTreeMap::new();
    for _ in 0..n {
        site_progress.insert(r.u16()?, (r.u16()?, r.u64()?));
    }
    let avatar_still = (r.cell()?, r.u64()?);
    let explore_turn = r.u64()?;
    let visit = r.opt_cell()?;
    let beaten_by = r.u32()?;
    let march_still = (r.cell()?, r.u64()?);
    let dead_since = r.opt_u64()?;
    let hold = if r.bool()? {
        Some((r.cell()?, r.u64()?))
    } else {
        None
    };
    let clear_camp = r.opt_cell()?;
    let explore_avoid = r.cells()?;
    let n = r.items()?;
    let mut cleared = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        cleared.push((r.cell()?, r.u64()?));
    }
    let sweep = r.opt_cell()?;
    let sweep_revisit = r.bool()?;
    let sweep_turn = r.u32()?;
    let n = r.items()?;
    let mut revisited = BTreeMap::new();
    for _ in 0..n {
        revisited.insert((r.u16()?, r.u16()?), r.u64()?);
    }
    let last_enemy = if r.bool()? {
        Some((r.cell()?, r.u64()?))
    } else {
        None
    };
    let gorges = if r.bool()? {
        let home = r.cell()?;
        let n = r.items()?;
        let mut list = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            list.push(Gorge {
                cell: r.cell()?,
                inner: r.cell()?,
                width: r.u16()?,
                steps: r.u16()?,
                throat: r.cells()?,
            });
        }
        Some((home, list))
    } else {
        None
    };
    let tier_ready = [r.opt_u64()?, r.opt_u64()?];
    let summary_at = r.opt_u64()?;
    Ok(Brain {
        difficulty,
        // The one rule `Brain::new` uses; nothing in the seat changes a parameter.
        params,
        profile,
        style,
        mode,
        rally,
        waves,
        first_pool,
        last_wave,
        wave,
        guard,
        army_seen: Vec::new(),
        scout,
        targets,
        last,
        placed,
        blocked,
        siteless_since,
        ranker: None,
        idle_since,
        dead_huts,
        notes,
        focus,
        flank,
        explore,
        site_progress,
        avatar_still,
        explore_turn,
        visit,
        beaten_by,
        march_still,
        dead_since,
        hold,
        clear_camp,
        explore_avoid,
        cleared,
        sweep,
        sweep_revisit,
        sweep_turn,
        revisited,
        last_enemy,
        gorges,
        tier_ready,
        summary_at,
    })
}

// ---------------------------------------------------------------------------
// the memory
// ---------------------------------------------------------------------------

fn put_deposit_kind(w: &mut Out, kind: Deposit) {
    w.u8(match kind {
        Deposit::BerryBush => 0,
        Deposit::Stone => 1,
        Deposit::Tree => 2,
        Deposit::Wheat => 3,
        Deposit::Mushroom => 4,
        Deposit::AriaSpring => 5,
        Deposit::LenyaHerb => 6,
        Deposit::Iron => 7,
        Deposit::Moonsilver => 8,
        Deposit::Fish => 9,
    });
}

fn get_deposit_kind(r: &mut In<'_>) -> Result<Deposit, String> {
    Ok(match r.u8()? {
        0 => Deposit::BerryBush,
        1 => Deposit::Stone,
        2 => Deposit::Tree,
        3 => Deposit::Wheat,
        4 => Deposit::Mushroom,
        5 => Deposit::AriaSpring,
        6 => Deposit::LenyaHerb,
        7 => Deposit::Iron,
        8 => Deposit::Moonsilver,
        9 => Deposit::Fish,
        other => return Err(bad(&format!("deposit {other}"))),
    })
}

fn put_resource(w: &mut Out, resource: Option<Resource>) {
    w.u8(match resource {
        None => 0,
        Some(Resource::Tree) => 1,
        Some(Resource::Stone) => 2,
        Some(Resource::Iron) => 3,
    });
}

fn get_resource(r: &mut In<'_>) -> Result<Option<Resource>, String> {
    Ok(match r.u8()? {
        0 => None,
        1 => Some(Resource::Tree),
        2 => Some(Resource::Stone),
        3 => Some(Resource::Iron),
        other => return Err(bad(&format!("resource {other}"))),
    })
}

fn put_role(w: &mut Out, role: Role) {
    w.u8(match role {
        Role::Avatar => 0,
        Role::Hero => 1,
        Role::Worker => 2,
        Role::Soldier => 3,
        Role::Creature => 4,
    });
}

fn get_role(r: &mut In<'_>) -> Result<Role, String> {
    Ok(match r.u8()? {
        0 => Role::Avatar,
        1 => Role::Hero,
        2 => Role::Worker,
        3 => Role::Soldier,
        4 => Role::Creature,
        other => return Err(bad(&format!("role {other}"))),
    })
}

fn put_unit(w: &mut Out, u: &Unit) {
    w.u16(u.index);
    w.cell(u.cell);
    w.u16(u.owner);
    w.u8(u.race);
    w.u16(u.unit_id);
    w.u8(u.level);
    w.i32(u.life);
    w.u16(u.life_max);
    w.i32(u.mana);
    w.u16(u.mana_max);
    put_role(w, u.role);
    w.bool(u.ranged);
    w.u8(u.reach);
    w.bool(u.idle);
    w.u16(u.job);
    w.u16(u.building);
    w.bool(u.gathering);
    put_resource(w, u.gathers);
    w.u16(u.deposit);
    w.bool(u.hostile);
    w.u32(u.damage);
}

fn get_unit(r: &mut In<'_>) -> Result<Unit, String> {
    Ok(Unit {
        index: r.u16()?,
        cell: r.cell()?,
        owner: r.u16()?,
        race: r.u8()?,
        unit_id: r.u16()?,
        level: r.u8()?,
        life: r.i32()?,
        life_max: r.u16()?,
        mana: r.i32()?,
        mana_max: r.u16()?,
        role: get_role(r)?,
        ranged: r.bool()?,
        reach: r.u8()?,
        idle: r.bool()?,
        job: r.u16()?,
        building: r.u16()?,
        gathering: r.bool()?,
        gathers: get_resource(r)?,
        deposit: r.u16()?,
        hostile: r.bool()?,
        damage: r.u32()?,
    })
}

fn put_memory(w: &mut Out, memory: &Memory) {
    // The same rule as `Brain`: every field, named, so a new one does not slip past the save.
    let Memory {
        monuments,
        deposits,
        buildings,
        enemy_seen,
        enemy_army,
        enemy_trail,
        creatures,
    } = memory;
    w.usize(monuments.len());
    for (object, m) in monuments {
        w.u16(*object);
        w.u16(m.object);
        w.u16(m.kind);
        w.cell(m.cell);
        w.u16(m.owner);
        match m.race {
            Some(race) => {
                w.bool(true);
                w.u8(race);
            }
            None => w.bool(false),
        }
        w.bool(m.bindstone);
        w.bool(m.hero);
        w.usize(m.queue);
        w.u64(m.seen);
    }
    w.usize(deposits.len());
    for (id, d) in deposits {
        w.u16(*id);
        w.u16(d.id);
        put_deposit_kind(w, d.deposit);
        put_resource(w, d.resource);
        w.cell(d.cell);
        w.u16(d.amount);
        w.bool(d.reserved);
        w.u64(d.seen);
    }
    w.usize(buildings.len());
    for (index, s) in buildings {
        w.u16(*index);
        w.u16(s.index);
        w.u16(s.owner);
        w.u8(s.kind);
        w.cell(s.cell);
        w.bool(s.complete);
        w.u16(s.health);
        w.u16(s.life_max);
        w.u8(s.workers);
        w.u8(s.max_workers);
        w.u64(s.seen);
    }
    w.usize(enemy_seen.len());
    for (owner, (cell, tick)) in enemy_seen {
        w.u16(*owner);
        w.cell(*cell);
        w.u64(*tick);
    }
    w.usize(enemy_army.len());
    for (owner, (strength, tick)) in enemy_army {
        w.u16(*owner);
        w.u32(*strength);
        w.u64(*tick);
    }
    w.usize(enemy_trail.len());
    for (owner, cell, tick) in enemy_trail {
        w.u16(*owner);
        w.cell(*cell);
        w.u64(*tick);
    }
    w.usize(creatures.len());
    for creature in creatures {
        put_unit(w, creature);
    }
}

fn get_memory(r: &mut In<'_>) -> Result<Memory, String> {
    let n = r.items()?;
    let mut monuments = BTreeMap::new();
    for _ in 0..n {
        let object = r.u16()?;
        monuments.insert(
            object,
            MonumentView {
                object: r.u16()?,
                kind: r.u16()?,
                cell: r.cell()?,
                owner: r.u16()?,
                race: if r.bool()? { Some(r.u8()?) } else { None },
                bindstone: r.bool()?,
                hero: r.bool()?,
                queue: r.usize()?,
                seen: r.u64()?,
            },
        );
    }
    let n = r.items()?;
    let mut deposits = BTreeMap::new();
    for _ in 0..n {
        let id = r.u16()?;
        deposits.insert(
            id,
            crate::observe::DepositView {
                id: r.u16()?,
                deposit: get_deposit_kind(r)?,
                resource: get_resource(r)?,
                cell: r.cell()?,
                amount: r.u16()?,
                reserved: r.bool()?,
                seen: r.u64()?,
            },
        );
    }
    let n = r.items()?;
    let mut buildings = BTreeMap::new();
    for _ in 0..n {
        let index = r.u16()?;
        buildings.insert(
            index,
            Structure {
                index: r.u16()?,
                owner: r.u16()?,
                kind: r.u8()?,
                cell: r.cell()?,
                complete: r.bool()?,
                health: r.u16()?,
                life_max: r.u16()?,
                workers: r.u8()?,
                max_workers: r.u8()?,
                seen: r.u64()?,
            },
        );
    }
    let n = r.items()?;
    let mut enemy_seen = BTreeMap::new();
    for _ in 0..n {
        enemy_seen.insert(r.u16()?, (r.cell()?, r.u64()?));
    }
    let n = r.items()?;
    let mut enemy_army = BTreeMap::new();
    for _ in 0..n {
        enemy_army.insert(r.u16()?, (r.u32()?, r.u64()?));
    }
    let n = r.items()?;
    let mut enemy_trail = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        enemy_trail.push((r.u16()?, r.cell()?, r.u64()?));
    }
    let n = r.items()?;
    let mut creatures = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        creatures.push(get_unit(r)?);
    }
    Ok(Memory {
        monuments,
        deposits,
        buildings,
        enemy_seen,
        enemy_army,
        enemy_trail,
        creatures,
    })
}

// ---------------------------------------------------------------------------
// the seats
// ---------------------------------------------------------------------------

/// One seat's state as a save carries it.
pub struct SavedSeat {
    pub setup: SeatSetup,
    pub brain: Brain,
    pub memory: Memory,
    pub next_step: u64,
    pub sent: Vec<u64>,
    pub stats: SeatStats,
}

/// What a save's seat section holds.
pub struct Saved {
    pub knowledge: Knowledge,
    pub seats: Vec<SavedSeat>,
}

fn put_seat_setup(w: &mut Out, setup: &SeatSetup) {
    w.u16(setup.owner);
    w.u8(setup.race);
    w.cell(setup.home);
    put_difficulty(w, setup.difficulty);
    w.bool(setup.control_avatar);
}

fn get_seat_setup(r: &mut In<'_>) -> Result<SeatSetup, String> {
    Ok(SeatSetup {
        owner: r.u16()?,
        race: r.u8()?,
        home: r.cell()?,
        difficulty: get_difficulty(r)?,
        control_avatar: r.bool()?,
    })
}

/// The section's bytes for a running match: every seat's decision state, in owner order. An empty
/// match (no computer seat) writes nothing, so a save of one stays byte-identical to its source.
pub fn encode(match_: &Skirmish) -> Vec<u8> {
    if match_.seats.is_empty() {
        return Vec::new();
    }
    let mut w = Out::default();
    w.u16(VERSION);
    w.u8(match_.knowledge.value() as u8);
    w.usize(match_.seats.len());
    for seat in &match_.seats {
        put_seat_setup(&mut w, &seat.setup);
        put_brain(&mut w, &seat.brain);
        put_memory(&mut w, &seat.memory);
        w.u64(seat.next_step);
        w.usize(seat.sent.len());
        for tick in &seat.sent {
            w.u64(*tick);
        }
        let SeatStats {
            steps,
            commands,
            refused,
            over_budget,
            // A report's tally by command name; nothing decides a tick from it (see the module
            // note). The four counters above do continue.
            by_kind: _by_kind,
        } = &seat.stats;
        w.u64(*steps);
        w.u64(*commands);
        w.u64(*refused);
        w.u64(*over_budget);
    }
    w.0
}

/// Read the section back; an empty section is an empty match. `Err` names what a record that is
/// not this version's (or is cut short) failed on: the caller keeps the loader's seats and says
/// so, never a half-restored seat.
pub fn decode(bytes: &[u8]) -> Result<Saved, String> {
    let mut r = In { bytes, at: 0 };
    let version = r.u16()?;
    // Version 3 (before AI-04) did not carry the free game's raid constants; it is read with the
    // seat's baseline for them instead of being dropped, so a match saved before this build keeps
    // its decision state.
    if version != VERSION && version != 3 {
        return Err(bad(&format!(
            "version {version}, this build reads {VERSION}"
        )));
    }
    let knowledge = match r.u8()? {
        0 => Knowledge::Fair,
        1 => Knowledge::Faithful,
        other => return Err(bad(&format!("knowledge {other}"))),
    };
    let n = r.items()?;
    if n > 64 {
        return Err(bad(&format!("{n} seats")));
    }
    let mut seats = Vec::with_capacity(n);
    for _ in 0..n {
        let setup = get_seat_setup(&mut r)?;
        let brain = get_brain(&mut r, version)?;
        let memory = get_memory(&mut r)?;
        let next_step = r.u64()?;
        let n = r.items()?;
        let mut sent = VecDeque::with_capacity(n.min(4096));
        for _ in 0..n {
            sent.push_back(r.u64()?);
        }
        let stats = SeatStats {
            steps: r.u64()?,
            commands: r.u64()?,
            refused: r.u64()?,
            over_budget: r.u64()?,
            by_kind: BTreeMap::new(),
        };
        seats.push(SavedSeat {
            setup,
            brain,
            memory,
            next_step,
            sent: sent.into_iter().collect(),
            stats,
        });
    }
    Ok(Saved { knowledge, seats })
}

impl Skirmish {
    /// Put the saved seats back into a match whose world was just loaded (SAVE-01-T19): a seat
    /// the world still has keeps its owner, race, home and difficulty (the world's own records
    /// are what `computer_seats` names) and takes the save's brain, memory, clock and APM window;
    /// a seat only the save has is added from the save's setup. A record that does not read
    /// leaves every seat as the loader made it and returns the reason.
    pub fn restore_seats(&mut self, world: &sf_game::World, bytes: &[u8]) -> Result<usize, String> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let saved = decode(bytes)?;
        self.knowledge = saved.knowledge;
        // Pass 1: a seat the loaded world no longer records (a campaign walker's seat, or a free
        // game whose record this save predates). `add_seat` also tells the seats already there
        // about the newcomer's home, which is why the brains are restored afterwards.
        let mut added: Vec<u16> = Vec::new();
        for seat in &saved.seats {
            if self.seat(seat.setup.owner).is_none() {
                self.add_seat(world, seat.setup.clone(), Vec::new());
                added.push(seat.setup.owner);
            }
        }
        // Pass 2: the save's word on every seat it names.
        let mut restored = 0;
        for saved in saved.seats {
            let Some(seat) = self
                .seats
                .iter_mut()
                .find(|s| s.setup.owner == saved.setup.owner)
            else {
                continue;
            };
            // The world's record is the seat's identity (owner, race, home, difficulty, and
            // whether the avatar is its own); the save's copy of it added a seat the world does
            // not have above. What the save alone knows is the decision state.
            // A live mod's section may say something else than the save froze (D4): the save's
            // profile and parameters win - a reload plays the match the player saved - and the
            // seat's notes say so once.
            let live = seat.brain.profile.fingerprint();
            let mut brain = saved.brain;
            if !added.contains(&saved.setup.owner) && live != brain.profile.fingerprint() {
                let note = format!(
                    "the save's AI profile ({:016x}) differs from the live one ({live:016x}); the save's plays",
                    brain.profile.fingerprint()
                );
                if !brain.notes.iter().any(|(_, text)| *text == note) {
                    brain.note(world.tick, note);
                }
            }
            seat.brain = brain;
            seat.memory = saved.memory;
            seat.next_step = saved.next_step;
            seat.sent = saved.sent.into_iter().collect();
            seat.stats = saved.stats;
            restored += 1;
        }
        Ok(restored)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::observe::DepositView;
    use sf_game::{JobTable, MapGrid, World};

    fn world() -> World {
        World::new(MapGrid::flat(64), JobTable::default())
    }

    fn setup() -> SeatSetup {
        SeatSetup {
            owner: 2,
            race: 3,
            home: Cell::new(20, 20),
            difficulty: Difficulty::Hard,
            control_avatar: true,
        }
    }

    /// Every command the seat can remember, so each one's encoding is exercised.
    fn commands() -> Vec<Command> {
        vec![
            Command::Walk {
                figure: 4,
                to: Cell::new(2, 3),
                run: true,
            },
            Command::GroupWalk {
                figures: vec![1, 2],
                to: Cell::new(4, 5),
            },
            Command::Attack {
                figure: 6,
                target: 7,
            },
            Command::AttackBuilding {
                figure: 8,
                building: 9,
            },
            Command::AttackMonument {
                figure: 10,
                object: 11,
            },
            Command::Cast {
                figure: 12,
                spell: 13,
                target: 14,
            },
            Command::CastAt {
                figure: 15,
                spell: 16,
                at: Cell::new(6, 7),
            },
            Command::Stop { figure: 17 },
            Command::Claim { object: 18 },
            Command::QueueWorker { monument: 19 },
            Command::QueueUnit {
                monument: 20,
                unit: 21,
            },
            Command::SummonHero {
                monument: 22,
                slot: 3,
            },
            Command::Place {
                kind: 4,
                cell: Cell::new(8, 9),
                builders: vec![23, 24],
            },
            Command::Build {
                workers: vec![25],
                building: 26,
            },
            Command::Gather {
                worker: 27,
                object: 28,
            },
            Command::Employ {
                worker: 29,
                building: 30,
            },
            Command::BuyArmyLevel { level: 2 },
            Command::Respawn,
        ]
    }

    /// A brain with every field away from its default, and every command in `last`.
    fn filled_brain() -> Brain {
        let mut b = Brain::new(Difficulty::Hard, vec![Cell::new(3, 4)]);
        b.style = Some(Style {
            first_attack: 5,
            aggression: 0.9375,
            opening_key: 0x1234_5678_9abc_def0,
            unit_taste: 7,
            flank_left: true,
        });
        b.mode = ArmyMode::Attack {
            target: Cell::new(11, 12),
        };
        b.rally = Some(Cell::new(5, 6));
        b.waves = 3;
        b.first_pool = Some(100);
        b.last_wave = Some(200);
        b.wave = vec![1, 2, 3];
        b.guard = vec![6, 7];
        b.scout = Some((9, Cell::new(1, 2)));
        b.targets = vec![Cell::new(7, 8), Cell::new(9, 10)];
        for (i, cmd) in commands().into_iter().enumerate() {
            b.last.insert(100 + i as u16, (cmd, 55 + i as u64));
        }
        b.placed.insert(3, 44);
        b.blocked.insert(2, 45);
        b.siteless_since.insert(1, 46);
        b.idle_since.insert(5, 47);
        b.dead_huts.insert(6);
        b.notes.push((48, "a note of the seat".into()));
        b.focus = Some(7);
        b.flank = Some((vec![8, 9], Cell::new(9, 10)));
        b.explore = true;
        b.site_progress.insert(10, (55, 66));
        b.avatar_still = (Cell::new(2, 3), 77);
        b.explore_turn = 88;
        b.visit = Some(Cell::new(3, 4));
        b.beaten_by = 5;
        b.march_still = (Cell::new(4, 5), 99);
        b.dead_since = Some(111);
        b.hold = Some((Cell::new(5, 6), 222));
        b.clear_camp = Some(Cell::new(6, 7));
        b.explore_avoid = vec![Cell::new(7, 8)];
        b.cleared.push((Cell::new(8, 9), 333));
        b.sweep = Some(Cell::new(9, 10));
        b.sweep_revisit = true;
        b.sweep_turn = 4;
        b.revisited.insert((11, 12), 444);
        b.last_enemy = Some((Cell::new(12, 13), 555));
        b.gorges = Some((
            Cell::new(13, 14),
            vec![Gorge {
                cell: Cell::new(1, 1),
                inner: Cell::new(2, 2),
                width: 3,
                steps: 4,
                throat: vec![Cell::new(3, 3), Cell::new(4, 4)],
            }],
        ));
        b.tier_ready = [Some(666), None];
        b.summary_at = Some(777);
        // The race's profile and the parameters it resolves to (AI-02-40/-41).
        b.profile = noisy_profile();
        b.params = b.profile.resolve(Difficulty::Hard);
        b
    }

    /// A profile with every field away from Automatic.
    fn noisy_profile() -> AiProfile {
        AiProfile {
            attack_margin_shift: Some(-0.15),
            first_raid_delay: Some(4_500),
            home_crew_shift: Some(2),
            defence: Some(Defence::Fortified),
            build_order: Some(vec![17, 18, 19]),
            army: Some(vec![
                ArmyWeight {
                    unit: 40,
                    weight: 5,
                },
                ArmyWeight {
                    unit: 41,
                    weight: 2,
                },
            ]),
        }
    }

    fn filled_memory() -> Memory {
        let mut m = Memory::default();
        m.monuments.insert(
            1,
            MonumentView {
                object: 1,
                kind: 0x0E,
                cell: Cell::new(4, 5),
                owner: 2,
                race: Some(3),
                bindstone: false,
                hero: true,
                queue: 2,
                seen: 900,
            },
        );
        m.deposits.insert(
            7,
            DepositView {
                id: 7,
                deposit: Deposit::Iron,
                resource: Some(Resource::Iron),
                cell: Cell::new(6, 7),
                amount: 4200,
                reserved: true,
                seen: 901,
            },
        );
        m.buildings.insert(
            3,
            Structure {
                index: 3,
                owner: 2,
                kind: 14,
                cell: Cell::new(8, 9),
                complete: true,
                health: 900,
                life_max: 1000,
                workers: 4,
                max_workers: 5,
                seen: 902,
            },
        );
        m.enemy_seen.insert(1, (Cell::new(10, 11), 903));
        m.enemy_army.insert(1, (77, 904));
        m.enemy_trail.push((1, Cell::new(12, 13), 905));
        m.creatures.push(Unit {
            index: 40,
            cell: Cell::new(14, 15),
            owner: 0,
            race: 100,
            unit_id: 779,
            level: 3,
            life: 120,
            life_max: 200,
            mana: 0,
            mana_max: 0,
            role: Role::Creature,
            ranged: false,
            reach: 1,
            idle: false,
            job: 0,
            building: 0,
            gathering: false,
            gathers: None,
            deposit: 0,
            hostile: true,
            damage: 33,
        });
        m
    }

    #[test]
    fn a_seats_whole_decision_state_round_trips() {
        let world = world();
        let mut match_ = Skirmish::with_knowledge(7, Knowledge::Faithful);
        match_.add_seat(&world, setup(), vec![Cell::new(9, 9)]);
        let seat = match_.seats.first_mut().expect("the seat");
        seat.brain = filled_brain();
        seat.memory = filled_memory();
        seat.next_step = 1234;
        seat.sent = VecDeque::from(vec![11, 12, 13]);
        seat.stats = SeatStats {
            steps: 5,
            commands: 6,
            refused: 7,
            over_budget: 8,
            by_kind: BTreeMap::new(),
        };
        let bytes = encode(&match_);
        assert!(!bytes.is_empty());

        // The load: a fresh match whose seat the world still records, carrying the same live
        // profile the save froze (a different live profile is the other test's case).
        let mut loaded = Skirmish::new(7);
        loaded.add_seat_with_profile(&world, setup(), noisy_profile(), vec![Cell::new(9, 9)]);
        assert_eq!(loaded.restore_seats(&world, &bytes), Ok(1));
        let want = match_.seats.first().expect("the seat");
        let got = loaded.seats.first().expect("the seat");
        assert_eq!(format!("{:?}", got.brain), format!("{:?}", want.brain));
        assert_eq!(format!("{:?}", got.memory), format!("{:?}", want.memory));
        assert_eq!(got.next_step, want.next_step);
        assert_eq!(got.sent, want.sent);
        assert_eq!(got.stats, want.stats);
        assert_eq!(loaded.knowledge, Knowledge::Faithful);
        // The profile and the parameters it resolved to are saved, not derived on the load
        // (AI-02-40/-41, section version 3): a reload plays the match the player saved.
        assert_eq!(got.brain.profile, want.brain.profile);
        assert_eq!(got.brain.params, want.brain.params);
        assert_ne!(got.brain.params, Difficulty::Hard.params());
    }

    /// AI-04: a record written before the free game's raid constants (section version 3) keeps its
    /// decision state; its parameter block ends before those fields and reads with the seat's
    /// baseline for them.
    #[test]
    fn a_version_3_parameter_block_reads_with_the_seats_baseline() {
        let params = Difficulty::Hard.params();
        let mut w = Out(Vec::new());
        put_params(&mut w, &params);
        let full = w.0;
        // The raid block is the ten fields after `hero_spells` (AI-04).
        let v3 = full
            .get(..full.len().saturating_sub(38))
            .expect("the block is longer than its raid fields");
        let mut r = In { bytes: v3, at: 0 };
        let got = get_params(&mut r, 3).expect("a version 3 block reads");
        assert_eq!(r.at, v3.len(), "the whole block is consumed");
        assert_eq!(got, params);
    }

    /// AI-02-40/-41, owner D4: a profile round-trips, an old record is ignored (the save still
    /// loads), a record whose parameters disagree with its profile is refused, and a reload says
    /// when the live mod says something else than the save froze.
    #[test]
    fn the_profile_round_trips_and_freezes_its_parameters() {
        let world = world();
        let profile = noisy_profile();
        let mut match_ = Skirmish::new(7);
        match_.add_seat_with_profile(&world, setup(), profile.clone(), vec![]);
        let bytes = encode(&match_);
        // The section's version is 4: the record carries the profile and the script's raid
        // constants (AI-04).
        let version = bytes
            .get(..2)
            .and_then(|head| <[u8; 2]>::try_from(head).ok())
            .map(u16::from_le_bytes);
        assert_eq!(version, Some(4));

        let saved = decode(&bytes).expect("the record");
        let seat = saved.seats.first().expect("the seat");
        assert_eq!(seat.brain.profile, profile);
        assert_eq!(seat.brain.params, profile.resolve(Difficulty::Hard));

        // An old record (version 2, before the profile) is ignored, never guessed at; the save
        // itself still loads into the seats the loader made.
        let mut old = bytes.clone();
        if let Some(first) = old.first_mut() {
            *first = 2;
        }
        assert!(decode(&old).is_err());
        let mut loaded = Skirmish::new(7);
        loaded.add_seat(&world, setup(), vec![]);
        assert!(loaded.restore_seats(&world, &old).is_err());

        // The live mod says something else: the save's profile and parameters play, and the
        // seat's notes name the difference once.
        let other = AiProfile {
            defence: Some(Defence::Light),
            ..AiProfile::default()
        };
        let mut live = Skirmish::new(7);
        live.add_seat_with_profile(&world, setup(), other, vec![]);
        assert_eq!(live.restore_seats(&world, &bytes), Ok(1));
        let seat = live.seats.first().expect("the seat");
        assert_eq!(seat.brain.profile, profile);
        assert_eq!(seat.brain.params, profile.resolve(Difficulty::Hard));
        assert!(
            seat.brain
                .notes
                .iter()
                .any(|(_, text)| text.contains("the save's AI profile")),
            "the difference is said: {:?}",
            seat.brain.notes
        );

        // A record whose parameters do not resolve from its own profile is refused, not repaired.
        let mut broken = Skirmish::new(7);
        broken.add_seat_with_profile(&world, setup(), profile, vec![]);
        if let Some(seat) = broken.seats.first_mut() {
            seat.brain.params.attack_margin += 0.1;
        }
        let bytes = encode(&broken);
        match decode(&bytes) {
            Ok(_) => panic!("a record whose parameters disagree with its profile is refused"),
            Err(error) => assert!(error.contains("disagree"), "{error}"),
        }
    }

    /// AI-02-29 / AI-PLAN A2: mode 3 of the army mode byte was the whole-army defence march the
    /// engine has not got. The variant stays so an old save still loads; the seat musters on its
    /// next step (`ai::an_old_saves_defence_mode_musters` covers the muster).
    #[test]
    fn an_old_saves_defence_mode_byte_still_loads() {
        let world = world();
        let mut match_ = Skirmish::new(7);
        match_.add_seat(&world, setup(), vec![]);
        match_.seats.first_mut().expect("the seat").brain.mode = ArmyMode::Defend;
        let bytes = encode(&match_);
        let mut loaded = Skirmish::new(7);
        assert_eq!(loaded.restore_seats(&world, &bytes), Ok(1));
        assert_eq!(
            loaded.seats.first().expect("the seat").brain.mode,
            ArmyMode::Defend,
            "a save's army mode 3 still loads (the next step musters it)"
        );
    }

    #[test]
    fn a_seat_the_world_lost_is_restored_from_the_save() {
        let world = world();
        let mut match_ = Skirmish::new(7);
        match_.add_seat(&world, setup(), vec![]);
        match_.seats.first_mut().expect("the seat").brain.first_pool = Some(6000);
        let bytes = encode(&match_);
        // A loaded world with no seat record at all (a campaign walker's, say).
        let mut loaded = Skirmish::new(7);
        assert_eq!(loaded.restore_seats(&world, &bytes), Ok(1));
        let seat = loaded.seats.first().expect("the seat");
        assert_eq!(seat.setup.owner, 2);
        assert_eq!(seat.brain.first_pool, Some(6000));
    }

    #[test]
    fn an_empty_section_leaves_todays_seats_and_a_broken_one_is_named() {
        let world = world();
        let mut match_ = Skirmish::new(7);
        assert!(
            encode(&match_).is_empty(),
            "no computer seat writes nothing"
        );
        match_.add_seat(&world, setup(), vec![]);
        assert_eq!(match_.restore_seats(&world, &[]), Ok(0));
        assert_eq!(match_.seats.len(), 1);
        assert!(match_.restore_seats(&world, &[0xFF, 0xFF]).is_err());
        let full = encode(&match_);
        let cut = full.get(..full.len() / 2).expect("a prefix");
        assert!(match_.restore_seats(&world, cut).is_err());
        assert_eq!(match_.seats.len(), 1, "a refused record adds no seat");
    }
}
