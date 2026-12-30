// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod event bus (`docs/spec/EVENTS-01.md`) as the game dispatches it today.
//!
//! A mod script registers handlers with `Events.On(id, fn, opts)`. The pump runs once per tick,
//! after `World::step`, so it sees the finished tick: this module compares the world with what it
//! saw at the previous pump and raises the events that changed. The engine's moments are in
//! `EVENTS-01` §1-3; how each id is read from the world is its §5.
//!
//! What is dispatched: the thirteen ids of [`DISPATCHED`], in the **after** phase only. The
//! before phases (a handler that changes the outcome) need the emission points inside `sf-game`
//! and are refused at registration with a message that names the missing hook.
//!
//! Registration lives in the Lua-facing [`crate::runtime::Shared`] (an inbox the pump adopts), so
//! a handler may call `Events.On` or `Events.Off` from inside a dispatch; the change takes effect
//! at the next pump, as `EVENTS-01` §4.9 requires. Determinism (§4.5): handlers run only inside
//! the pump, in registration order, with no wall clock and no I/O; the mod's own stream is
//! `Events.Random`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use sf_game::figure::{figure_flags, Cell};
use sf_game::handlers::GameEvent;
use sf_game::script_events::{blow_name, Answer, EventHook, EventMask, Query, SimEvent, Target};
use sf_game::World;
use sf_lua::{call_value, LuaError, State, Table, Value};

use crate::runtime::{bound, lua_text, text_arg, Sh};

/// The event ids of `EVENTS-01` §4.1, in the spec's order. The editor's completion list is the
/// same table (`apps/editor/src/script/events.rs`).
pub const EVENT_IDS: [&str; 37] = [
    "figure.cast",
    "spell.add",
    "spell.resolve",
    "spell.end",
    "spell.refresh",
    "figure.enter_cell",
    "figure.stealth",
    "figure.attack",
    "figure.melee_hit",
    "figure.ranged_hit",
    "figure.damage",
    "figure.dying",
    "figure.death",
    "building.done",
    "building.worker_enter",
    "building.worker_leave",
    "building.hit",
    "building.destroyed",
    "building.removed",
    "spell.tick",
    "aura.apply",
    "aura.remove",
    "spell.dispel",
    "item.equip",
    "item.unequip",
    "figure.level_up",
    // SFSF-COMPAT B stage 2 (`docs/spec/SFSF-COMPAT.md` 5).
    "hit.phase1",
    "hit.phase2",
    "hit.phase3",
    "hit.phase4",
    "damage.phase",
    "enchant.chance",
    "phys.effect",
    "phys.rain",
    // The AI handlers (SFSF-COMPAT B stage 3): registered through `Spells.Register`'s `ai`
    // table, asked by the brain's ranker seam — not by `Events.On` (the brain runs outside the
    // step, so they have no bus record).
    "ai.single",
    "ai.aoe",
    "ai.avoid",
];

/// One event id: its index in [`EVENT_IDS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EventId(usize);

impl EventId {
    /// The id with `index` in [`EVENT_IDS`] (the SFSF adoption's phase mapping).
    pub(crate) fn at(index: usize) -> EventId {
        EventId(index)
    }
}

/// `figure.enter_cell` (the hottest id; a registration must name a figure or an area).
pub const ENTER_CELL: EventId = EventId(5);

impl EventId {
    /// The id a script spells (`figure.damage`), or `None` for an unknown one.
    pub fn of(name: &str) -> Option<EventId> {
        EVENT_IDS.iter().position(|n| *n == name).map(EventId)
    }

    /// The script name.
    pub fn name(self) -> &'static str {
        EVENT_IDS.get(self.0).copied().unwrap_or("?")
    }

    /// The index in [`EVENT_IDS`], the bit of the sim's `EventMask`.
    pub fn index(self) -> u8 {
        u8::try_from(self.0).unwrap_or(0)
    }

    /// The phase the game dispatches this id in: every id of [`EVENT_IDS`] is dispatched in the
    /// **after** phase since round 52 (the thirteen that need a point inside `sf-game` now have
    /// one, `docs/spec/EVENTS-01.md` §5).
    pub fn phase(self) -> Option<&'static str> {
        Some("after")
    }

    /// Whether this id has a `before` phase (a handler that may veto or change the action before it
    /// applies). The ids whose emission point reads a value the engine then acts on; the others
    /// are only readable after the fact (`EVENTS-01` §5).
    pub fn before_supported(self) -> bool {
        BEFORE.contains(&self)
    }
}

/// The ids with a `before` phase (`sf-game/src/script_events.rs`, `EventHook::before`).
pub const BEFORE: [EventId; 16] = [
    EventId(0),  // figure.cast       - cancel, windup_ticks
    EventId(4),  // spell.refresh     - verdict (keep_new/refuse_new/replace/stack)
    EventId(7),  // figure.attack     - hit, raw
    EventId(8),  // figure.melee_hit  - damage
    EventId(9),  // figure.ranged_hit - damage, cancel = deflect
    EventId(11), // figure.dying      - survive
    EventId(14), // building.worker_enter - cancel
    EventId(20), // aura.apply        - cancel (the pulse)
    EventId(22), // spell.dispel      - ends
    EventId(26), // hit.phase1        - damage (the new blow, a number return)
    EventId(27), // hit.phase2        - damage
    EventId(28), // hit.phase3        - damage
    EventId(29), // hit.phase4        - damage
    EventId(30), // damage.phase      - damage (spell blow)
    EventId(31), // enchant.chance    - chance (the weapon-enchant proc's chance, 0..10000)
    EventId(32), // phys.effect       - damage, cancel
];

/// The ids the pump dispatches (after phase), each with the world datum it is read from.
pub const DISPATCHED: [EventId; 13] = [
    EventId(1),  // spell.add      - a new slot in the spell table
    EventId(2),  // spell.resolve  - the slot's first run
    EventId(3),  // spell.end      - the slot left the table
    EventId(5),  // figure.enter_cell - the figure's cell changed
    EventId(10), // figure.damage  - the life used rose
    EventId(12), // figure.death   - the DEAD flag came on
    EventId(13), // building.done  - a record became complete (or its level rose)
    EventId(16), // building.hit   - a record's health fell
    EventId(17), // building.destroyed - a record left the table
    EventId(19), // spell.tick     - a later run of a lasting slot
    EventId(23), // item.equip     - an equipment slot was filled
    EventId(24), // item.unequip   - an equipment slot was emptied
    EventId(25), // figure.level_up - the avatar's level rose
];

/// A registration's filter (`EVENTS-01` §4.8). Checked in Rust, before any Lua call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Only this figure slot (or building index).
    pub figure: Option<u16>,
    /// Only figures (or buildings) of this owner.
    pub owner: Option<u16>,
    /// Only cells inside this box (inclusive), `x0, y0, x1, y1`.
    pub area: Option<(u16, u16, u16, u16)>,
    /// Only spells of this line.
    pub line: Option<u16>,
}

impl Filter {
    /// Whether an event about `subject` at `cell` passes. A field the filter names but the event
    /// does not carry fails it, so an unwatched event costs no Lua call.
    pub fn matches(
        self,
        subject: u16,
        cell: Option<Cell>,
        owner: Option<u16>,
        line: Option<u16>,
    ) -> bool {
        if let Some(want) = self.figure {
            if want != subject {
                return false;
            }
        }
        if let Some(want) = self.owner {
            if owner != Some(want) {
                return false;
            }
        }
        if let Some(want) = self.line {
            if line != Some(want) {
                return false;
            }
        }
        if let Some((x0, y0, x1, y1)) = self.area {
            let Some(cell) = cell else { return false };
            let inside = cell.x >= x0.min(x1)
                && cell.x <= x0.max(x1)
                && cell.y >= y0.min(y1)
                && cell.y <= y0.max(y1);
            if !inside {
                return false;
            }
        }
        true
    }
}

/// A registration a script made (`Events.On`), waiting for the next pump's adoption.
pub struct Registered {
    pub id: EventId,
    pub func: Value,
    pub filter: Filter,
    /// `true` for `{phase = 'before'}` (`EVENTS-01` §4.9).
    pub before: bool,
    /// The handle `Events.On` returned.
    pub handle: u64,
}

/// One registered handler.
struct Handler {
    id: EventId,
    func: Value,
    filter: Filter,
    /// `true` for a before handler (the sim asks it at the emission point).
    before: bool,
    handle: u64,
    /// Lua errors this handler raised (`EVENTS-01` §4.5: three switch it off).
    errors: u32,
    off: bool,
}

/// One handler call the bus made, for tests and the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Call {
    pub id: EventId,
    /// The figure, slot or building the event is about.
    pub subject: u16,
}

/// A slot of the spell table as the last pump saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SlotSeen {
    spell: u16,
    line: u16,
    caster: u16,
    target: u16,
    /// Ticks the slot's handler needs to run again (the engine's countdown, `to_do`).
    to_do: u16,
    /// Handler runs seen so far (0 = the slot's first run is still to come).
    runs: u32,
}

/// A building record as the last pump saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BuildingSeen {
    owner: u16,
    kind: u8,
    health: u16,
    complete: bool,
    level: u8,
}

/// What the last pump saw, for the diff that raises the events.
#[derive(Default)]
struct Seen {
    /// False before the first pump: that one only records the baseline.
    ready: bool,
    cells: BTreeMap<u16, Cell>,
    owners: BTreeMap<u16, u16>,
    life_used: BTreeMap<u16, u16>,
    dead: BTreeSet<u16>,
    equipment: BTreeMap<u16, [u16; 16]>,
    slots: BTreeMap<u16, SlotSeen>,
    buildings: BTreeMap<u16, BuildingSeen>,
    /// The avatar's level (0 = not seen yet).
    level: u8,
    /// How many of `World::handlers.events` the last pump read: the vector only grows between
    /// drains (the app drains it once per frame), so the tail is exactly this tick's records.
    events_at: usize,
    /// Slots the records added recently: (slot, spell, caster, target, tick). A resolve record
    /// carries no slot, and an instant spell's slot is already gone by the pump.
    recent: Vec<(u16, u16, u16, u16, u64)>,
}

/// One event to raise: its id, subject, filter context and payload table.
struct Raised {
    id: EventId,
    subject: u16,
    cell: Option<Cell>,
    owner: Option<u16>,
    line: Option<u16>,
    payload: Value,
}

/// The bus: the handlers and what the last pump saw.
#[derive(Default)]
pub struct Bus {
    handlers: Vec<Handler>,
    next_handle: u64,
    seen: Seen,
    /// The calls of the last pump, in dispatch order.
    pub last: Vec<Call>,
    /// Handler errors of the whole session: (event, message).
    pub errors: Vec<(String, String)>,
    /// Handler calls since the platform loaded.
    pub calls: u64,
    /// Error counts and switch-off flags a save carried, by registration handle, waiting for the
    /// handler to register again (`EVENTS-01` §4.6).
    restored: Vec<(u64, u32, bool)>,
}

impl Bus {
    /// Add one `after` handler the SFSF adoption made (a `Buildings.Register` on_done): it
    /// dispatches at the pump like an `Events.On` after registration.
    pub fn register_after(&mut self, id: EventId, func: Value) -> u64 {
        self.next_handle = self.next_handle.saturating_add(1);
        let handle = self.next_handle;
        self.handlers.push(Handler {
            id,
            func,
            filter: Filter::default(),
            before: false,
            handle,
            errors: 0,
            off: false,
        });
        handle
    }

    /// Add one `before` handler the SFSF adoption made (a `Spells.Register` on_hit / on_damage
    /// / enchant_chance function, `crates/sf-scriptapi/src/sfsf`): it joins the bus's handlers
    /// so the snapshot, the masks and the error accounting treat it like an `Events.On` before
    /// registration. The handle is the bus's own sequence (the adoption notes it).
    pub fn register_before(&mut self, id: EventId, func: Value) -> u64 {
        self.next_handle = self.next_handle.saturating_add(1);
        let handle = self.next_handle;
        self.handlers.push(Handler {
            id,
            func,
            filter: Filter::default(),
            before: true,
            handle,
            errors: 0,
            off: false,
        });
        handle
    }

    /// The handlers with an error or switched off, as (handle, errors, off). A before handler's
    /// numbers live in the hook's snapshot between pumps, so that wins.
    pub fn handler_states(&self, before: &[BeforeEntry]) -> Vec<(u64, u32, bool)> {
        let mut out: Vec<(u64, u32, bool)> = Vec::new();
        for h in &self.handlers {
            let (errors, off) = before
                .iter()
                .find(|b| b.handle == h.handle)
                .map_or((h.errors, h.off), |b| (b.errors, b.off));
            if errors > 0 || off {
                out.push((h.handle, errors, off));
            }
        }
        out.extend(
            self.restored
                .iter()
                .filter(|(handle, _, _)| !self.handlers.iter().any(|h| h.handle == *handle)),
        );
        out.sort_unstable();
        out
    }

    /// Keep a save's handler states until the handlers register again.
    pub fn restore_states(&mut self, states: Vec<(u64, u32, bool)>) {
        self.restored = states;
        let restored = std::mem::take(&mut self.restored);
        for (handle, errors, off) in restored {
            if let Some(h) = self.handlers.iter_mut().find(|h| h.handle == handle) {
                h.errors = errors;
                h.off = off;
            } else {
                self.restored.push((handle, errors, off));
            }
        }
    }
}

impl Bus {
    /// Whether any handler waits on `id` (the per-id test of `EVENTS-01` §4.8).
    pub fn wants(&self, id: EventId) -> bool {
        self.handlers.iter().any(|h| h.id == id && !h.off)
    }

    /// The ids with a non-before handler: the sim builds a record only for these (`EVENTS-01`
    /// §4.8, "no handler, no change").
    pub fn watched_mask(&self) -> EventMask {
        let mut mask = EventMask::NONE;
        for h in self.handlers.iter().filter(|h| !h.before && !h.off) {
            mask = mask.with(h.id.index());
        }
        mask
    }

    /// The ids with a `before` handler right now (the mask the sim's hook is installed with).
    pub fn before_mask_now(&self) -> EventMask {
        let mut mask = EventMask::NONE;
        for h in self.handlers.iter().filter(|h| h.before && !h.off) {
            mask = mask.with(h.id.index());
        }
        mask
    }

    /// The before handlers as a snapshot for the sim's hook (the hook runs inside `World::step`,
    /// where the bus is not reachable). Errors and the switch-off flags are carried both ways by
    /// [`Bus::sync_before`].
    pub fn before_snapshot(&self) -> Vec<BeforeEntry> {
        self.handlers
            .iter()
            .filter(|h| h.before)
            .map(|h| BeforeEntry {
                handle: h.handle,
                id: h.id,
                func: h.func.clone(),
                filter: h.filter,
                errors: h.errors,
                off: h.off,
            })
            .collect()
    }

    /// Take the hook's error counts and switch-off flags back from the snapshot.
    pub fn sync_before(&mut self, entries: &[BeforeEntry]) {
        for entry in entries {
            if let Some(h) = self.handlers.iter_mut().find(|h| h.handle == entry.handle) {
                h.errors = entry.errors;
                h.off = entry.off;
            }
        }
    }

    /// Check a registration the script asked for (`EVENTS-01` §4.9): an unknown id, a phase the
    /// game does not run and an unfiltered `figure.enter_cell` are errors naming the id.
    pub fn check(id: EventId, filter: Filter, phase: Option<&str>) -> Result<(), String> {
        if let Some(phase) = phase {
            if phase == "before" {
                if !id.before_supported() {
                    return Err(format!(
                        "Events.On: `{}` has no before phase (the action reads no value a handler \
                         could change); a `before` handler needs an id of EVENTS-01 §5's before table",
                        id.name()
                    ));
                }
            } else if phase != "after" {
                return Err(format!(
                    "Events.On: `{}` takes phase \"before\" or \"after\", not `{phase}`",
                    id.name()
                ));
            }
        }
        if id == ENTER_CELL && filter.figure.is_none() && filter.area.is_none() {
            return Err(
                "Events.On: `figure.enter_cell` needs a filter ({figure = n} or \
                 {area = {x0, y0, x1, y1}}), EVENTS-01 §4.8"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Take the registrations and removals a script made since the last pump. Registration
    /// during a dispatch applies from the next tick (`EVENTS-01` §4.9).
    pub fn adopt(&mut self, add: &mut Vec<Registered>, off: &mut Vec<u64>) {
        for handle in off.drain(..) {
            self.handlers.retain(|h| h.handle != handle);
        }
        for r in add.drain(..) {
            let duplicate = self.handlers.iter().any(|h| h.handle == r.handle);
            if duplicate {
                continue;
            }
            if r.handle >= self.next_handle {
                self.next_handle = r.handle.saturating_add(1);
            }
            let (errors, off) = match self.restored.iter().position(|s| s.0 == r.handle) {
                Some(at) => {
                    let (_, errors, off) = self.restored.remove(at);
                    (errors, off)
                }
                None => (0, false),
            };
            self.handlers.push(Handler {
                id: r.id,
                func: r.func,
                filter: r.filter,
                before: r.before,
                handle: r.handle,
                errors,
                off,
            });
        }
    }

    /// One pump's dispatch: compare the world with the last pump and call the handlers. A failed
    /// handler is reported where it happens - one console message with its script place, what was
    /// running and the traceback, repeats counted (`scripts-r70`) - so nothing is returned for a
    /// caller to log a second time.
    pub fn dispatch(
        &mut self,
        st: &mut State,
        sh: &crate::runtime::Sh,
        world: &World,
        sim: Vec<SimEvent>,
    ) {
        self.last.clear();
        let baseline = !self.seen.ready;
        self.seen.ready = true;
        let mut next = Seen {
            ready: true,
            ..Seen::default()
        };
        // With no handler registered, only the snapshot is kept (EVENTS-01 §4.8: one test per
        // emission point, no payload built).
        let loud = !self.handlers.is_empty();
        let mut raised: Vec<Raised> = Vec::new();

        // --- the records the sim built inside its own stages ------------------------------
        // The thirteen ids of EVENTS-01 §5 whose moment is inside `World::step`
        // (`sf_game::script_events`): they carry the exact values (the roll, the attacker, a
        // step the diff cannot see). Emitted in the order the stages raised them.
        if loud {
            for event in &sim {
                raised.push(sim_raised(event));
            }
        }

        // --- the records the sim already emits for this tick -----------------------------
        // `handlers.events` only grows between drains, so the tail past the last read is this
        // tick's. They are exact where the diff can only guess: the attacker of a blow, the
        // killer, a spell's slot (even one that lives and ends inside the tick), the resisted
        // roll.
        let records: &[GameEvent] = &world.handlers.events;
        let from = if records.len() < self.seen.events_at {
            0
        } else {
            self.seen.events_at
        };
        let fresh: &[GameEvent] = records.get(from..).unwrap_or(&[]);
        next.events_at = records.len();
        let mut killers: BTreeMap<u16, u16> = BTreeMap::new();
        let mut hit_by: BTreeMap<u16, (u16, u16)> = BTreeMap::new();
        // The slots this tick's records added: a resolve whose slot has already ended is matched
        // back to one of them by (spell, caster, target).
        let mut added: Vec<(u16, u16, u16, u16)> = Vec::new();
        // Slots whose first run a `SpellResolved` record already raised this pump.
        let mut resolved: BTreeSet<u16> = BTreeSet::new();
        // Every add of this pump, kept whole: an add whose slot is gone by the end of the pump
        // was an instant spell (`spell.end` with reason `instant`).
        let mut all_added: Vec<(u16, u16, u16, u16)> = Vec::new();
        // And the slots recent pumps added, for a slot that ended before its resolve was read.
        let mut recent = std::mem::take(&mut self.seen.recent);
        recent.retain(|r| world.tick.saturating_sub(r.4) <= 20);
        if !baseline && loud {
            for record in fresh {
                match *record {
                    GameEvent::Swing {
                        attacker,
                        target,
                        chance,
                        hit,
                        damage,
                        ..
                    }
                    | GameEvent::Shot {
                        shooter: attacker,
                        target,
                        chance,
                        hit,
                        damage,
                        ..
                    } => {
                        let blow = if matches!(*record, GameEvent::Shot { .. }) {
                            "ranged"
                        } else {
                            "melee"
                        };
                        let raw = match *record {
                            GameEvent::Swing { raw, .. } => raw,
                            _ => damage,
                        };
                        let (cell, owner) = world
                            .figure(target)
                            .map_or((None, None), |f| (Some(f.cell), Some(f.owner)));
                        raised.push(Raised {
                            id: EventId(7),
                            subject: attacker,
                            cell: world.figure(attacker).map(|f| f.cell),
                            owner: world.figure(attacker).map(|f| f.owner),
                            line: None,
                            payload: fields(&[
                                ("attacker", num(attacker)),
                                ("target", num(target)),
                                ("target_kind", text("figure")),
                                ("blow", text(blow)),
                                ("chance", num(chance)),
                                ("roll", num(0u64)),
                                ("raw", num(raw)),
                                ("hit", Value::boolean(hit)),
                                ("target_cell", cell.map_or(Value::Nil, point)),
                                ("target_owner", owner.map_or(Value::Nil, num)),
                            ]),
                        });
                    }
                    GameEvent::Died { figure, killer } => {
                        killers.insert(figure, killer);
                    }
                    GameEvent::SpellDamage {
                        caster,
                        target,
                        damage,
                    } => {
                        hit_by.insert(target, (caster, damage));
                    }
                    GameEvent::SpellAdded {
                        slot,
                        spell,
                        caster,
                        target,
                        origin,
                    } => {
                        let line = world.handlers.spells.row(spell).map_or(0, |row| row.line);
                        added.push((slot, spell, caster, target));
                        all_added.push((slot, spell, caster, target));
                        recent.push((slot, spell, caster, target, world.tick));
                        raised.push(slot_event(
                            EventId(1),
                            slot,
                            line,
                            fields(&[
                                ("slot", num(slot)),
                                ("spell", num(spell)),
                                ("line", num(line)),
                                ("caster", num(caster)),
                                ("target", num(target)),
                                (
                                    "origin",
                                    text(sf_game::handlers::spell_origin::name(origin)),
                                ),
                            ]),
                        ));
                    }
                    GameEvent::SpellResolved {
                        caster,
                        target,
                        spell,
                        resisted,
                        damage,
                    } => {
                        let line = world.handlers.spells.row(spell).map_or(0, |row| row.line);
                        // The record carries no slot: a lasting slot is found in the table, an
                        // instant one among this tick's adds (EVENTS-01 §5).
                        let slot = world
                            .handlers
                            .spell_table
                            .iter()
                            .find(|(_, s)| {
                                s.spell == spell
                                    && s.source.figure == caster
                                    && s.target.figure == target
                            })
                            .map_or(0, |(i, _)| i);
                        let slot = if slot != 0 {
                            slot
                        } else {
                            match added.iter().position(|(_, s, c, t)| {
                                *s == spell && *c == caster && *t == target
                            }) {
                                Some(at) => added.remove(at).0,
                                None => recent
                                    .iter()
                                    .rev()
                                    .find(|(_, s, c, t, _)| {
                                        *s == spell && *c == caster && *t == target
                                    })
                                    .map_or(0, |r| r.0),
                            }
                        };
                        resolved.insert(slot);
                        raised.push(slot_event(
                            EventId(2),
                            slot,
                            line,
                            fields(&[
                                ("slot", num(slot)),
                                ("spell", num(spell)),
                                ("line", num(line)),
                                ("caster", num(caster)),
                                ("target", num(target)),
                                ("resisted", Value::boolean(resisted)),
                                ("amount", num(damage)),
                                ("run", num(1u64)),
                                ("next_in", num(0u64)),
                            ]),
                        ));
                    }
                    _ => {}
                }
            }
        }

        // --- figures: a step, damage, death, equipment, the avatar's level ---------------
        let avatar = crate::pump::avatar_slot(world);
        for (slot, f) in world.figures() {
            let cell = f.cell;
            let used = f.stats.life.used;
            let dead = f.flags & figure_flags::DEAD != 0;
            let owner = f.owner;
            next.cells.insert(slot, cell);
            next.owners.insert(slot, owner);
            next.life_used.insert(slot, used);
            next.equipment.insert(slot, f.equipment);
            if dead {
                next.dead.insert(slot);
            }
            if baseline || !loud {
                continue;
            }
            if let Some(&was) = self.seen.cells.get(&slot) {
                if was != cell {
                    raised.push(Raised {
                        id: ENTER_CELL,
                        subject: slot,
                        cell: Some(cell),
                        owner: Some(owner),
                        line: None,
                        payload: fields(&[
                            ("figure", num(slot)),
                            ("from", point(was)),
                            ("to", point(cell)),
                            ("cause", text("step")),
                        ]),
                    });
                }
            }
            if let Some(&was) = self.seen.life_used.get(&slot) {
                if used > was {
                    let life = f.stats.life.current().max(0);
                    let amount = used - was;
                    let (source, blow) = match hit_by.get(&slot) {
                        Some((caster, _)) => (*caster, "spell"),
                        None => (0, "unknown"),
                    };
                    raised.push(Raised {
                        id: EventId(10),
                        subject: slot,
                        cell: Some(cell),
                        owner: Some(owner),
                        line: None,
                        payload: fields(&[
                            ("figure", num(slot)),
                            ("source", num(source)),
                            ("blow", text(blow)),
                            ("amount", num(amount)),
                            ("raw", num(amount)),
                            ("life", num(life as u64)),
                            ("lethal", Value::boolean(life <= 0)),
                        ]),
                    });
                }
            }
            if !self.seen.dead.contains(&slot) && dead {
                let killer = killers.get(&slot).copied().unwrap_or(0);
                raised.push(Raised {
                    id: EventId(12),
                    subject: slot,
                    cell: Some(cell),
                    owner: Some(owner),
                    line: None,
                    payload: fields(&[
                        ("figure", num(slot)),
                        ("killer", num(killer)),
                        ("blow", text("unknown")),
                        ("unit", num(u64::from(f.unit_id))),
                        ("owner", num(u64::from(owner))),
                        ("cell", point(cell)),
                        ("credited_owner", num(u64::from(owner))),
                    ]),
                });
            }
            if let Some(&was) = self.seen.equipment.get(&slot) {
                for (i, (&before, &now)) in was.iter().zip(f.equipment.iter()).enumerate() {
                    if before == now {
                        continue;
                    }
                    let index = u16::try_from(i).unwrap_or(u16::MAX);
                    if before != 0 {
                        raised.push(Raised {
                            id: EventId(24),
                            subject: slot,
                            cell: Some(cell),
                            owner: Some(owner),
                            line: None,
                            payload: fields(&[
                                ("figure", num(slot)),
                                ("owner", num(u64::from(owner))),
                                ("slot", num(u64::from(index))),
                                ("item", num(u64::from(before))),
                                ("previous", num(u64::from(now))),
                            ]),
                        });
                    }
                    if now != 0 {
                        raised.push(Raised {
                            id: EventId(23),
                            subject: slot,
                            cell: Some(cell),
                            owner: Some(owner),
                            line: None,
                            payload: fields(&[
                                ("figure", num(slot)),
                                ("owner", num(u64::from(owner))),
                                ("slot", num(u64::from(index))),
                                ("item", num(u64::from(now))),
                                ("previous", num(u64::from(before))),
                            ]),
                        });
                    }
                }
            }
            if avatar == Some(slot) {
                if self.seen.level > 0 && f.level > self.seen.level {
                    raised.push(Raised {
                        id: EventId(25),
                        subject: slot,
                        cell: Some(cell),
                        owner: Some(owner),
                        line: None,
                        payload: fields(&[
                            ("owner", num(u64::from(owner))),
                            ("figure", num(slot)),
                            ("level", num(u64::from(f.level))),
                            ("previous_level", num(u64::from(self.seen.level))),
                            (
                                "xp_total",
                                num(u64::from(world.xp.hero(owner).map_or(0, |h| h.xp))),
                            ),
                        ]),
                    });
                }
                next.level = f.level;
            }
        }
        if next.level == 0 {
            next.level = self.seen.level;
        }

        // --- the spell table: a new slot, its first run, later runs, its end --------------
        for (slot, s) in world.handlers.spell_table.iter() {
            let caster = s.source.figure;
            let target = s.target.figure;
            let now = SlotSeen {
                spell: s.spell,
                line: s.line,
                caster,
                target,
                to_do: s.to_do,
                runs: 0,
            };
            match self.seen.slots.get(&slot).copied() {
                None => {
                    // The add itself comes from the `SpellAdded` record above: a slot that lives
                    // and ends inside one tick still has its record, the table only has survivors.
                    next.slots.insert(slot, now);
                }
                Some(old) => {
                    let mut kept = now;
                    kept.runs = old.runs;
                    if !baseline && loud && ran(old.to_do, s.to_do) {
                        let run = old.runs.saturating_add(1);
                        kept.runs = run;
                        // The first run is `spell.resolve`, which the `SpellResolved` record
                        // raises for the families that record it; the diff covers the later
                        // runs only (EVENTS-01 §5: `spell.resolve` stays partial).
                        if run == 1 && !resolved.contains(&slot) {
                            // A lasting slot that ran with no `SpellResolved` record: no
                            // resist roll and no amount were recorded.
                            raised.push(slot_event(
                                EventId(2),
                                slot,
                                s.line,
                                fields(&[
                                    ("slot", num(slot)),
                                    ("spell", num(u64::from(s.spell))),
                                    ("line", num(u64::from(s.line))),
                                    ("caster", num(u64::from(caster))),
                                    ("target", num(u64::from(target))),
                                    ("resisted", Value::boolean(false)),
                                    ("amount", num(0u64)),
                                    ("run", num(1u64)),
                                    ("next_in", num(u64::from(s.to_do))),
                                ]),
                            ));
                        }
                        if run >= 2 {
                            raised.push(slot_event(
                                EventId(19),
                                slot,
                                s.line,
                                fields(&[
                                    ("slot", num(slot)),
                                    ("spell", num(u64::from(s.spell))),
                                    ("line", num(u64::from(s.line))),
                                    ("caster", num(u64::from(caster))),
                                    ("target", num(u64::from(target))),
                                    ("run", num(u64::from(run))),
                                    ("next_in", num(u64::from(s.to_do))),
                                ]),
                            ));
                        }
                    }
                    next.slots.insert(slot, kept);
                }
            }
        }
        if !baseline && loud {
            for (&slot, old) in &self.seen.slots {
                if next.slots.contains_key(&slot) {
                    continue;
                }
                raised.push(slot_event(
                    EventId(3),
                    slot,
                    old.line,
                    fields(&[
                        ("slot", num(slot)),
                        ("spell", num(u64::from(old.spell))),
                        ("line", num(u64::from(old.line))),
                        ("caster", num(u64::from(old.caster))),
                        ("target", num(u64::from(old.target))),
                        (
                            "reason",
                            text(world.handlers.script.end_reason_of(slot, world.tick)),
                        ),
                        ("undone", Value::boolean(false)),
                    ]),
                ));
            }
        }

        if !baseline && loud {
            for (slot, spell, caster, target) in all_added {
                let alive = world
                    .handlers
                    .spell_table
                    .iter()
                    .any(|(i, s)| i == slot && s.spell == spell);
                if alive {
                    continue;
                }
                let line = world.handlers.spells.row(spell).map_or(0, |row| row.line);
                raised.push(slot_event(
                    EventId(3),
                    slot,
                    line,
                    fields(&[
                        ("slot", num(slot)),
                        ("spell", num(spell)),
                        ("line", num(line)),
                        ("caster", num(caster)),
                        ("target", num(target)),
                        ("reason", text("instant")),
                        ("undone", Value::boolean(false)),
                    ]),
                ));
            }
        }

        // --- buildings: construction or upgrade, a blow, the fall ------------------------
        for (index, record) in &world.rts.records {
            let now = BuildingSeen {
                owner: record.owner,
                kind: record.kind,
                health: record.health,
                complete: record.is_complete(),
                level: record.level,
            };
            let context = (Some(record.cell), Some(now.owner));
            if let Some(old) = self.seen.buildings.get(index).copied() {
                if !baseline {
                    if !old.complete && now.complete {
                        raised.push(building_event(
                            EventId(13),
                            *index,
                            context,
                            fields(&[
                                ("what", text("construction")),
                                ("player", num(u64::from(now.owner))),
                                ("building", num(u64::from(*index))),
                                ("kind", num(u64::from(now.kind))),
                                ("upgrade", Value::Nil),
                            ]),
                        ));
                    } else if now.level > old.level {
                        raised.push(building_event(
                            EventId(13),
                            *index,
                            context,
                            fields(&[
                                ("what", text("upgrade")),
                                ("player", num(u64::from(now.owner))),
                                ("building", num(u64::from(*index))),
                                ("kind", num(u64::from(now.kind))),
                                ("upgrade", num(u64::from(now.level))),
                            ]),
                        ));
                    } else if old.complete && now.health < old.health {
                        let damage = old.health - now.health;
                        raised.push(building_event(
                            EventId(16),
                            *index,
                            context,
                            fields(&[
                                ("attacker", num(0u64)),
                                ("building", num(u64::from(*index))),
                                ("damage", num(u64::from(damage))),
                                ("raw", num(u64::from(damage))),
                                ("kind", num(u64::from(now.kind))),
                                ("owner", num(u64::from(now.owner))),
                                ("health", num(u64::from(now.health))),
                            ]),
                        ));
                    }
                }
            } else if !baseline && loud && now.complete {
                raised.push(building_event(
                    EventId(13),
                    *index,
                    context,
                    fields(&[
                        ("what", text("construction")),
                        ("player", num(u64::from(now.owner))),
                        ("building", num(u64::from(*index))),
                        ("kind", num(u64::from(now.kind))),
                        ("upgrade", Value::Nil),
                    ]),
                ));
            }
            next.buildings.insert(*index, now);
        }
        if !baseline && loud {
            for (&index, old) in &self.seen.buildings {
                if next.buildings.contains_key(&index) {
                    continue;
                }
                raised.push(building_event(
                    EventId(17),
                    index,
                    (None, Some(old.owner)),
                    fields(&[
                        ("building", num(index)),
                        ("player", num(u64::from(old.owner))),
                        ("kind", num(u64::from(old.kind))),
                        ("complete", Value::boolean(old.complete)),
                        ("attacker", num(0u64)),
                        ("refund", num(0u64)),
                    ]),
                ));
            }
        }

        self.seen = next;
        self.seen.recent = recent;
        if baseline {
            return;
        }

        // --- the calls, in the order the events were read --------------------------------
        // A handler's failure is reported where it happens, with its script place and the event
        // (scripts-r70); a repeat is counted by the report, so no per-failure line is collected
        // here (`EVENTS-01` §4.5).
        for event in raised {
            self.fire(st, sh, event);
        }
    }

    fn fire(&mut self, st: &mut State, sh: &crate::runtime::Sh, event: Raised) {
        let wanted: Vec<usize> = self
            .handlers
            .iter()
            .enumerate()
            .filter(|(_, h)| h.id == event.id && !h.off)
            .filter(|(_, h)| {
                h.filter
                    .matches(event.subject, event.cell, event.owner, event.line)
            })
            .map(|(i, _)| i)
            .collect();
        if wanted.is_empty() {
            return;
        }
        for index in wanted {
            let Some(func) = self.handlers.get(index).map(|h| h.func.clone()) else {
                continue;
            };
            match call_budgeted(st, &func, vec![event.payload.clone()]) {
                Ok(_) => self.calls = self.calls.saturating_add(1),
                Err(mut e) => {
                    // Built only now: a handler that succeeds must not build its description.
                    let what = format!(
                        "Events {} (subject figure {}, tick {})",
                        event.id.name(),
                        event.subject,
                        sh.borrow().tick
                    );
                    let message = format!("{}: {}", e.kind, e.message);
                    self.errors.push((event.id.name().to_string(), message));
                    sh.borrow_mut().report_fault_in(&what, &mut e);
                    if let Some(h) = self.handlers.get_mut(index) {
                        h.errors = h.errors.saturating_add(1);
                        if h.errors >= 3 {
                            h.off = true;
                        }
                    }
                }
            }
            self.last.push(Call {
                id: event.id,
                subject: event.subject,
            });
        }
    }

    /// The handlers of one id, for a test or the editor's status line: (handle, errors, off).
    pub fn handlers_of(&self, id: EventId) -> Vec<(u64, u32, bool)> {
        self.handlers
            .iter()
            .filter(|h| h.id == id)
            .map(|h| (h.handle, h.errors, h.off))
            .collect()
    }

    /// How many handlers are registered in all.
    pub fn len(&self) -> usize {
        self.handlers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }
}

/// A spell-table event: the subject is the slot, the filter context its line.
fn slot_event(id: EventId, slot: u16, line: u16, payload: Value) -> Raised {
    Raised {
        id,
        subject: slot,
        cell: None,
        owner: None,
        line: Some(line),
        payload,
    }
}

/// A building event: the subject is the record's index.
fn building_event(
    id: EventId,
    index: u16,
    (cell, owner): (Option<Cell>, Option<u16>),
    payload: Value,
) -> Raised {
    Raised {
        id,
        subject: index,
        cell,
        owner,
        line: None,
        payload,
    }
}

/// Whether a lasting slot's countdown shows that its handler ran between two pumps: the tick
/// subtracts one and runs the handler at 0, which re-arms the slot with its period.
fn ran(was: u16, now: u16) -> bool {
    if was == 0 {
        now > 0
    } else {
        now != was - 1
    }
}

/// A payload field of a number.
fn num(v: impl Into<u64>) -> Value {
    Value::num(v.into() as f64)
}

// ---- the sim's records and its before hook (`EVENTS-01` §5, `sf_game::script_events`) --------

/// A cast target as the payload spells it: `{kind, figure, x, y}`.
fn target_table(t: Target) -> Value {
    fields(&[
        ("kind", num(t.kind)),
        ("figure", num(t.figure)),
        ("x", num(t.x)),
        ("y", num(t.y)),
    ])
}

/// A `spell.refresh` verdict as the script spells it.
fn verdict_name(v: u8) -> &'static str {
    match v {
        sf_game::script_events::VERDICT_REFUSE => "refuse_new",
        sf_game::script_events::VERDICT_REPLACE => "replace",
        sf_game::script_events::VERDICT_STACK => "stack",
        _ => "keep_new",
    }
}

/// A `spell.refresh` rule as the script spells it.
fn rule_name(r: u8) -> &'static str {
    match r {
        sf_game::script_events::RULE_REFUSE_FAMILY => "refuse_family",
        sf_game::script_events::RULE_REPLACE_LINE => "replace_line",
        sf_game::script_events::RULE_HIGHER_LEVEL => "higher_level",
        _ => "none",
    }
}

/// The `blow` string of `figure.attack`.
fn blow_kind(blow: u8) -> &'static str {
    match blow {
        sf_game::script_events::BLOW_RANGED => "ranged",
        sf_game::script_events::BLOW_BUILDING => "building",
        _ => "melee",
    }
}

/// The `older` list of `spell.refresh`: a Lua array of `{slot, spell, line}`.
fn older_table(older: &[(u16, u16, u16)]) -> Value {
    let table = Table::shared();
    {
        let mut t = table.borrow_mut();
        for (i, (slot, spell, line)) in older.iter().enumerate() {
            let entry = fields(&[
                ("slot", num(*slot)),
                ("spell", num(*spell)),
                ("line", num(*line)),
            ]);
            let _ = t.raw_set(Value::num((i + 1) as f64), entry);
        }
    }
    Value::Table(table)
}

/// One sim record as a dispatch, with the payload fields of `EVENTS-01` §1-3.
fn sim_raised(event: &SimEvent) -> Raised {
    let (id, subject, owner, line, payload) = match event {
        SimEvent::Cast {
            caster,
            spell,
            line,
            target,
            windup,
            cancelled,
        } => (
            EventId(0),
            *caster,
            None,
            Some(*line),
            fields(&[
                ("caster", num(*caster)),
                ("spell", num(*spell)),
                ("line", num(*line)),
                ("target", target_table(*target)),
                ("windup_ticks", num(*windup)),
                ("cancelled", Value::boolean(*cancelled)),
            ]),
        ),
        SimEvent::Refresh {
            slot,
            spell,
            line,
            target,
            older,
            verdict,
            rule,
        } => (
            EventId(4),
            *slot,
            None,
            Some(*line),
            fields(&[
                ("slot", num(*slot)),
                ("spell", num(*spell)),
                ("line", num(*line)),
                ("target", num(*target)),
                ("older", older_table(older)),
                ("verdict", text(verdict_name(*verdict))),
                ("rule", text(rule_name(*rule))),
            ]),
        ),
        SimEvent::Stealth {
            figure,
            spell,
            hidden,
        } => (
            EventId(6),
            *figure,
            None,
            None,
            fields(&[
                ("figure", num(*figure)),
                ("spell", num(*spell)),
                ("hidden", Value::boolean(*hidden)),
            ]),
        ),
        SimEvent::Attack {
            attacker,
            target,
            blow,
            chance,
            raw,
            hit,
            roll,
        } => (
            EventId(7),
            *attacker,
            None,
            None,
            fields(&[
                ("attacker", num(*attacker)),
                ("target", num(*target)),
                ("blow", text(blow_kind(*blow))),
                ("chance", num(*chance)),
                ("raw", num(*raw)),
                ("hit", Value::boolean(*hit)),
                ("roll", num(*roll)),
            ]),
        ),
        SimEvent::MeleeHit {
            attacker,
            target,
            damage,
            countered,
        } => (
            EventId(8),
            *attacker,
            None,
            None,
            fields(&[
                ("attacker", num(*attacker)),
                ("target", num(*target)),
                ("damage", num(*damage)),
                ("countered", Value::boolean(*countered)),
            ]),
        ),
        SimEvent::RangedHit {
            attacker,
            target,
            damage,
            landed,
        } => (
            EventId(9),
            *attacker,
            None,
            None,
            fields(&[
                ("attacker", num(*attacker)),
                ("target", num(*target)),
                ("damage", num(*damage)),
                ("landed", Value::boolean(*landed)),
            ]),
        ),
        SimEvent::Dying {
            figure,
            killer,
            amount,
            blow,
            survived,
        } => (
            EventId(11),
            *figure,
            None,
            None,
            fields(&[
                ("figure", num(*figure)),
                ("killer", num(*killer)),
                ("amount", num(*amount)),
                ("blow", text(blow_name(*blow))),
                ("survived", Value::boolean(*survived)),
            ]),
        ),
        SimEvent::WorkerEnter {
            building,
            figure,
            player,
            cancelled,
        } => (
            EventId(14),
            *figure,
            Some(*player),
            None,
            fields(&[
                ("building", num(*building)),
                ("figure", num(*figure)),
                ("player", num(*player)),
                ("cancelled", Value::boolean(*cancelled)),
            ]),
        ),
        SimEvent::WorkerLeave {
            building,
            figure,
            player,
        } => (
            EventId(15),
            *figure,
            Some(*player),
            None,
            fields(&[
                ("building", num(*building)),
                ("figure", num(*figure)),
                ("player", num(*player)),
            ]),
        ),
        SimEvent::BuildingRemoved {
            building,
            player,
            kind,
        } => (
            EventId(18),
            *building,
            Some(*player),
            None,
            fields(&[
                ("building", num(*building)),
                ("player", num(*player)),
                ("kind", num(*kind)),
            ]),
        ),
        SimEvent::AuraApply {
            slot,
            spell,
            line,
            caster,
            target,
            run,
            cancelled,
        } => (
            EventId(20),
            *slot,
            None,
            Some(*line),
            fields(&[
                ("slot", num(*slot)),
                ("spell", num(*spell)),
                ("line", num(*line)),
                ("caster", num(*caster)),
                ("target", num(*target)),
                ("run", num(*run)),
                ("cancelled", Value::boolean(*cancelled)),
            ]),
        ),
        SimEvent::AuraRemove {
            slot,
            spell,
            line,
            caster,
            target,
        } => (
            EventId(21),
            *slot,
            None,
            Some(*line),
            fields(&[
                ("slot", num(*slot)),
                ("spell", num(*spell)),
                ("line", num(*line)),
                ("caster", num(*caster)),
                ("target", num(*target)),
            ]),
        ),
        SimEvent::Dispel {
            slot,
            spell,
            line,
            target,
            white,
            ends,
        } => (
            EventId(22),
            *slot,
            None,
            Some(*line),
            fields(&[
                ("slot", num(*slot)),
                ("spell", num(*spell)),
                ("line", num(*line)),
                ("target", num(*target)),
                ("white", Value::boolean(*white)),
                ("ends", Value::boolean(*ends)),
            ]),
        ),
        SimEvent::HitPhase {
            phase,
            attacker,
            target,
            damage,
            blow,
        } => (
            EventId(usize::from(25 + *phase)),
            *attacker,
            None,
            None,
            fields(&[
                ("phase", num(u64::from(*phase))),
                ("attacker", num(*attacker)),
                ("target", num(*target)),
                ("damage", num(*damage)),
                ("blow", text(sf_game::script_events::blow_name(*blow))),
            ]),
        ),
        SimEvent::DamagePhase {
            source,
            target,
            amount,
        } => (
            EventId(30),
            *source,
            None,
            None,
            fields(&[
                ("source", num(*source)),
                ("target", num(*target)),
                ("amount", num(*amount)),
                ("phase", text("pre")),
            ]),
        ),
        SimEvent::EnchantChance {
            caster,
            target,
            spell,
            line,
            chance,
        } => (
            EventId(31),
            *caster,
            None,
            Some(*line),
            fields(&[
                ("caster", num(*caster)),
                ("target", num(*target)),
                ("spell", num(*spell)),
                ("line", num(*line)),
                ("chance", num(*chance)),
            ]),
        ),
        SimEvent::PhysEffect {
            attacker,
            target,
            damage,
        } => (
            EventId(32),
            *attacker,
            None,
            None,
            fields(&[
                ("attacker", num(*attacker)),
                ("target", num(*target)),
                ("damage", num(*damage)),
            ]),
        ),
    };
    Raised {
        id,
        subject,
        cell: None,
        owner,
        line,
        payload,
    }
}

/// The question as the handler sees it: the payload's field names, with the engine's value in the
/// writable ones (`EVENTS-01` §1-3).
fn query_payload(q: &Query<'_>) -> Value {
    match q {
        Query::Cast {
            caster,
            spell,
            line,
            target,
            windup,
        } => fields(&[
            ("caster", num(*caster)),
            ("spell", num(*spell)),
            ("line", num(*line)),
            ("target", target_table(*target)),
            ("windup_ticks", num(*windup)),
        ]),
        Query::Refresh {
            slot,
            spell,
            line,
            target,
            older,
            verdict,
            rule,
        } => fields(&[
            ("slot", num(*slot)),
            ("spell", num(*spell)),
            ("line", num(*line)),
            ("target", num(*target)),
            ("older", older_table(older)),
            ("verdict", text(verdict_name(*verdict))),
            ("rule", text(rule_name(*rule))),
        ]),
        Query::Attack {
            attacker,
            target,
            blow,
            chance,
            raw,
            hit,
        } => fields(&[
            ("attacker", num(*attacker)),
            ("target", num(*target)),
            ("blow", text(blow_kind(*blow))),
            ("chance", num(*chance)),
            ("raw", num(*raw)),
            ("hit", Value::boolean(*hit)),
            ("roll", num(0u64)),
        ]),
        Query::MeleeHit {
            attacker,
            target,
            damage,
            countered,
        } => fields(&[
            ("attacker", num(*attacker)),
            ("target", num(*target)),
            ("damage", num(*damage)),
            ("countered", Value::boolean(*countered)),
        ]),
        Query::RangedHit {
            attacker,
            target,
            damage,
        } => fields(&[
            ("attacker", num(*attacker)),
            ("target", num(*target)),
            ("damage", num(*damage)),
        ]),
        Query::Dying {
            figure,
            killer,
            amount,
            blow,
        } => fields(&[
            ("figure", num(*figure)),
            ("killer", num(*killer)),
            ("amount", num(*amount)),
            ("blow", text(blow_name(*blow))),
        ]),
        Query::WorkerEnter {
            building,
            figure,
            player,
        } => fields(&[
            ("building", num(*building)),
            ("figure", num(*figure)),
            ("player", num(*player)),
        ]),
        Query::AuraApply {
            slot,
            spell,
            line,
            caster,
            target,
            run,
        } => fields(&[
            ("slot", num(*slot)),
            ("spell", num(*spell)),
            ("line", num(*line)),
            ("caster", num(*caster)),
            ("target", num(*target)),
            ("run", num(*run)),
        ]),
        Query::Dispel {
            slot,
            spell,
            line,
            target,
            white,
            ends,
        } => fields(&[
            ("slot", num(*slot)),
            ("spell", num(*spell)),
            ("line", num(*line)),
            ("target", num(*target)),
            ("white", Value::boolean(*white)),
            ("ends", Value::boolean(*ends)),
        ]),
        Query::HitPhase {
            phase,
            attacker,
            target,
            damage,
            blow,
        } => fields(&[
            ("phase", num(u64::from(*phase))),
            ("attacker", num(*attacker)),
            ("target", num(*target)),
            ("damage", num(*damage)),
            ("blow", text(sf_game::script_events::blow_name(*blow))),
        ]),
        Query::DamagePhase {
            source,
            target,
            amount,
        } => fields(&[
            ("source", num(*source)),
            ("target", num(*target)),
            ("amount", num(*amount)),
            ("phase", text("pre")),
        ]),
        Query::EnchantChance {
            caster,
            target,
            spell,
            line,
            chance,
        } => fields(&[
            ("caster", num(*caster)),
            ("target", num(*target)),
            ("spell", num(*spell)),
            ("line", num(*line)),
            ("chance", num(*chance)),
        ]),
        Query::PhysEffect {
            attacker,
            target,
            damage,
        } => fields(&[
            ("attacker", num(*attacker)),
            ("target", num(*target)),
            ("damage", num(*damage)),
        ]),
    }
}

/// One before handler as the sim's hook holds it (a snapshot of a [`Handler`]).
#[derive(Clone)]
pub struct BeforeEntry {
    pub handle: u64,
    pub id: EventId,
    pub func: Value,
    pub filter: Filter,
    pub errors: u32,
    pub off: bool,
}

/// The sim's hook: runs the before handlers at the emission point, synchronously inside
/// `World::step` (`EVENTS-01` §4.3). It shares the platform's Lua state with the host, so the
/// handler is the same function the after handlers are.
pub struct SimHook {
    pub(crate) st: Rc<RefCell<State>>,
    pub(crate) set: Rc<RefCell<Vec<BeforeEntry>>>,
    pub(crate) sh: Sh,
}

impl SimHook {
    /// The filter context of a question: what a `{figure}`, `{owner}`, `{line}` or `{area}` filter
    /// compares. The sim's before points carry no cell, so an area filter never matches them.
    fn context(q: &Query<'_>) -> (u16, Option<Cell>, Option<u16>, Option<u16>) {
        match q {
            Query::Cast { caster, line, .. } => (*caster, None, None, Some(*line)),
            Query::Refresh { slot, line, .. } => (*slot, None, None, Some(*line)),
            Query::Attack { attacker, .. } | Query::MeleeHit { attacker, .. } => {
                (*attacker, None, None, None)
            }
            Query::RangedHit { attacker, .. } => (*attacker, None, None, None),
            Query::Dying { figure, .. } => (*figure, None, None, None),
            Query::WorkerEnter { figure, player, .. } => (*figure, None, Some(*player), None),
            Query::AuraApply { slot, line, .. } => (*slot, None, None, Some(*line)),
            Query::Dispel { slot, line, .. } => (*slot, None, None, Some(*line)),
            Query::HitPhase { attacker, .. } | Query::PhysEffect { attacker, .. } => {
                (*attacker, None, None, None)
            }
            Query::DamagePhase { source, .. } => (*source, None, None, None),
            Query::EnchantChance { caster, line, .. } => (*caster, None, None, Some(*line)),
        }
    }
}

impl EventHook for SimHook {
    fn before_mask(&self) -> EventMask {
        let mut mask = EventMask::NONE;
        for entry in self.set.borrow().iter().filter(|e| !e.off) {
            mask = mask.with(entry.id.index());
        }
        mask
    }

    fn before(&mut self, q: &Query<'_>) -> Answer {
        let mut answer = Answer::NONE;
        let (subject, cell, owner, line) = Self::context(q);
        let wanted: Vec<(usize, Value)> = {
            let set = self.set.borrow();
            let mut out = Vec::new();
            for (i, entry) in set.iter().enumerate() {
                if entry.off || entry.id.index() != q.id() {
                    continue;
                }
                if entry.filter.matches(subject, cell, owner, line) {
                    out.push((i, entry.func.clone()));
                }
            }
            out
        };
        if wanted.is_empty() {
            return answer;
        }
        let payload = query_payload(q);
        for (index, func) in wanted {
            match call_budgeted(&mut self.st.borrow_mut(), &func, vec![payload.clone()]) {
                Ok(values) => {
                    fold_answer(&mut answer, q.id(), values.first());
                }
                Err(mut e) => {
                    // Built only now: a handler that succeeds must not build its description, and
                    // a before-handler runs inside the sim's own queries (scripts-r70 review).
                    let what = format!(
                        "Events {} before-handler (subject figure {}, tick {})",
                        EventId(q.id() as usize).name(),
                        subject,
                        self.sh.borrow().tick
                    );
                    self.sh.borrow_mut().report_fault_in(&what, &mut e);
                    if let Some(entry) = self.set.borrow_mut().get_mut(index) {
                        entry.errors = entry.errors.saturating_add(1);
                        if entry.errors >= 3 {
                            entry.off = true;
                        }
                    }
                }
            }
            if answer.cancel {
                break;
            }
        }
        answer
    }
}

/// Fold a before handler's return into the answer (`EVENTS-01` §4.9). `nil` changes nothing,
/// `false` cancels, a table sets the writable fields it names; an out-of-range value is dropped.
fn fold_answer(answer: &mut Answer, id: u8, value: Option<&Value>) {
    let Some(value) = value else { return };
    // The SFSF-COMPAT before phases of a number: a plain number return is the new damage (the
    // on-hit and deal-damage handlers) or the new enchant proc chance, the shape the framework's
    // handlers have.
    if matches!(id, 26..=31) {
        if let Some(n) = value.as_number() {
            if let Ok(n) = u16::try_from(n as i64) {
                answer.amount = Some(n);
                return;
            }
        }
    }
    // The SFSF building entry handler answers a number: 0 refuses the worker the way the
    // engine's F3 check does, anything else accepts.
    if id == 14 {
        if let Some(n) = value.as_number() {
            answer.cancel = (n as i64) == 0;
            return;
        }
    }
    match value {
        Value::Nil => {}
        Value::Bool(cancel) => answer.cancel |= *cancel,
        Value::Table(table) => {
            let table = table.borrow();
            let get = |key: &str| table.raw_get(&Value::str(key));
            let number = |key: &str| -> Option<u16> {
                get(key)
                    .as_number()
                    .and_then(|n| u16::try_from(n as i64).ok())
            };
            let flag = |key: &str| -> Option<bool> {
                match get(key) {
                    Value::Bool(b) => Some(b),
                    Value::Number(n) => Some(n != 0.0),
                    Value::Int(i) => Some(i != 0),
                    _ => None,
                }
            };
            if let Some(amount) = number("amount") {
                answer.amount = Some(amount);
            }
            if let Some(damage) = number("damage") {
                answer.amount = Some(damage);
            }
            if let Some(windup) = number("windup_ticks").filter(|w| *w >= 1) {
                answer.windup = Some(windup);
            }
            if let Some(hit) = flag("hit") {
                answer.hit = Some(hit);
            }
            if let Some(ends) = flag("ends") {
                answer.ends = Some(ends);
            }
            if let Some(cancel) = flag("cancel") {
                answer.cancel |= cancel;
            }
            match get("survive") {
                // survive = {life = n}: the life the figure is restored to.
                Value::Table(t) => {
                    answer.survive = true;
                    if let Some(n) = t
                        .borrow()
                        .raw_get(&Value::str("life"))
                        .as_number()
                        .and_then(|n| u16::try_from(n as i64).ok())
                    {
                        answer.survive_life = n;
                    }
                }
                _ => {
                    if let Some(survive) = flag("survive") {
                        answer.survive |= survive;
                    }
                }
            }
            if let Some(name) = get("verdict").to_bytes().map(|b| lua_text(&b)) {
                answer.verdict = Some(match name.as_str() {
                    "refuse_new" => sf_game::script_events::VERDICT_REFUSE,
                    "replace" => sf_game::script_events::VERDICT_REPLACE,
                    "stack" => sf_game::script_events::VERDICT_STACK,
                    _ => sf_game::script_events::VERDICT_KEEP,
                });
            }
        }
        _ => {}
    }
}

/// The instruction budget of one handler call (EVENTS-01 4.5): exact and machine independent. A
/// handler that spends it fails with an error like any other, and counts toward the switch-off.
pub const HANDLER_STEP_BUDGET: u64 = 100_000;

/// The instruction budget of one mod script file at load time (an event script, an add-on
/// definition): generous, because a load may build tables and register handlers, but
/// finite, so a mod cannot hang the boot. A shipped script never comes near it; a script
/// that spends it fails under its own key like any other load error.
pub const MOD_LOAD_STEP_BUDGET: u64 = 100_000_000;

/// Call a handler under [`HANDLER_STEP_BUDGET`]; the budget is lifted again afterwards (the host
/// sets no budget of its own).
fn call_budgeted(st: &mut State, func: &Value, args: Vec<Value>) -> Result<Vec<Value>, LuaError> {
    st.set_step_budget(Some(HANDLER_STEP_BUDGET));
    let result = call_value(st, func, args);
    st.set_step_budget(None);
    result
}

/// A payload field of a string.
fn text(s: &str) -> Value {
    Value::str(s)
}

/// A cell as the payload spells it: `{x, y}`.
fn point(cell: Cell) -> Value {
    fields(&[("x", num(cell.x)), ("y", num(cell.y))])
}

/// A table of the fields. A field that cannot be set is dropped (the payload is advisory).
fn fields(pairs: &[(&str, Value)]) -> Value {
    let table = Table::shared();
    {
        let mut t = table.borrow_mut();
        for (name, value) in pairs {
            let _ = t.raw_set(Value::str(name), value.clone());
        }
    }
    Value::Table(table)
}

/// Install the `Events` global (`EVENTS-01` §4.9). Registration goes into the shared inbox, which
/// the pump adopts at its next dispatch; `Random` and `Tick` read the host's own stream and tick.
pub fn install(sh: &Sh, st: &mut State) -> sf_lua::R<()> {
    let table = Table::shared();
    {
        let mut t = table.borrow_mut();
        let state = { Rc::clone(&sh.borrow().event_state) };
        t.raw_set(Value::str("State"), Value::Table(state))?;
        t.raw_set(
            Value::str("On"),
            bound(sh, "Events.On", |sh, _, args| {
                let name = text_arg(args, 0).unwrap_or_default();
                let Some(id) = EventId::of(&name) else {
                    return Err(LuaError::runtime(format!(
                        "Events.On: unknown event id `{name}` (EVENTS-01 §4.1)"
                    )));
                };
                let Some(func) = args.get(1).cloned() else {
                    return Err(LuaError::runtime(
                        "Events.On: the second argument must be the handler function",
                    ));
                };
                let opts = match args.get(2) {
                    Some(Value::Table(t)) => Some(t.borrow()),
                    _ => None,
                };
                let field = |key: &str| opts.as_ref().map(|t| t.raw_get(&Value::str(key)));
                let phase = field("phase")
                    .and_then(|v| v.to_bytes())
                    .map(|b| lua_text(&b));
                let number = |key: &str| -> Option<u16> {
                    field(key)
                        .and_then(|v| v.as_number())
                        .and_then(|n| u16::try_from(n as i64).ok())
                };
                let area = field("area").and_then(|v| match v {
                    Value::Table(t) => {
                        let t = t.borrow();
                        let at = |key: &str| {
                            t.raw_get(&Value::str(key))
                                .as_number()
                                .and_then(|n| u16::try_from(n as i64).ok())
                        };
                        Some((at("x0")?, at("y0")?, at("x1")?, at("y1")?))
                    }
                    _ => None,
                });
                let filter = Filter {
                    figure: number("figure"),
                    owner: number("owner"),
                    area,
                    line: number("line"),
                };
                drop(opts);
                Bus::check(id, filter, phase.as_deref()).map_err(LuaError::runtime)?;
                let mut shared = sh.borrow_mut();
                shared.event_handles = shared.event_handles.saturating_add(1);
                let handle = shared.event_handles;
                shared.event_inbox.push(Registered {
                    id,
                    func,
                    filter,
                    before: phase.as_deref() == Some("before"),
                    handle,
                });
                Ok(vec![Value::num(handle as f64)])
            }),
        )?;
        t.raw_set(
            Value::str("Off"),
            bound(sh, "Events.Off", |sh, _, args| {
                if let Some(handle) = args
                    .first()
                    .and_then(Value::as_number)
                    .map(|n| n.max(0.0) as u64)
                {
                    sh.borrow_mut().event_off.push(handle);
                }
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("Random"),
            bound(sh, "Events.Random", |sh, _, args| {
                let bound = args
                    .first()
                    .and_then(Value::as_number)
                    .map(|n| n.max(0.0) as u64)
                    .unwrap_or(0);
                let mut shared = sh.borrow_mut();
                let mut rng = shared.event_rng;
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                shared.event_rng = rng;
                let draw = if bound == 0 {
                    0
                } else {
                    rng % bound.saturating_add(1)
                };
                Ok(vec![Value::num(draw as f64)])
            }),
        )?;
        t.raw_set(
            Value::str("Tick"),
            bound(sh, "Events.Tick", |sh, _, _| {
                let tick = sh.borrow().tick;
                Ok(vec![Value::num(tick as f64)])
            }),
        )?;
    }
    st.set_global("Events", Value::Table(table));
    Ok(())
}
