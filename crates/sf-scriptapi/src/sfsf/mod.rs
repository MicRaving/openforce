// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenForce Lua API with SFSF-shaped families (`docs/spec/SFSF-COMPAT.md` B, stage 1).
//!
//! A mod is a Lua script (the format `docs/MODS.md` 4 already loads) that registers per-spell
//! handlers and uses families named like the Spellforce Spell Framework's, so an SFSF author can
//! port by renaming. The capabilities, not the ABI: handlers get **handles and plain tables**,
//! never engine pointers. The rules of `EVENTS-01` §4 hold: the handlers run inside
//! `World::step` at the sim's three spelljob points ([`sf_game::spells::ModJobHook`]), reads see
//! the state at the start of the call, writes are effects the sim applies in a fixed order, a
//! handler never draws from a sim RNG stream, and every call runs under the instruction budget.
//!
//! The Lua surface (the Lua 4 dialect the mod event scripts run in — no `true`, `getn(t)` for
//! `#t`) nests under one new global, `SFSF`: the official scripts' own words (`Figure` is one)
//! must stay untouched, and `SFSF` is free — so a port renames `xxxAPI->call` to
//! `SFSF.Family.call` and nothing else:
//!
//! ```lua
//! SFSF.Spells.Register(242, {
//!     on_type  = function(slot) slot:Arm(0) end,
//!     on_tick  = function(slot) slot:DealDamage(slot.target, 5, 1) slot:Arm(3) end,
//!     on_end   = function(slot) end,
//!     replace  = 1,          -- required when the line has a vanilla handler
//! })
//! -- A line of its own that runs an existing vanilla job on the line's own rows:
//! SFSF.Spells.Register(247, { job = SFSF.Spells.GetJob(kGdSpellLinePain) })  -- 14, Pain's body
//! local row = SFSF.Spell.Row(242)        -- getResourceSpellData: .params[0..9], .mana, ...
//! local hp  = SFSF.Figure.Health(f)      -- the figureAPI reads
//! local around = SFSF.Figures.InArea(x, y, radius)   -- the iterator family in one call
//! SFSF.Toolbox.DealDamage(src, dst, amount, 1, 0, 0) -- is_spell, is_ranged, extra
//! ```
//!
//! Writes queue in the host's [`Shared`] and the hook drains them into the slot effects when
//! the handler returns, so a read never sees a later write of the same call (the porting
//! difference SFSF-COMPAT B records).

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/api/sf_registration_functions.h, src/api/sf_spell_functions.h,
// src/api/sf_toolbox_functions.h, src/api/sf_figure_functions.h, src/api/sf_iterator_functions.h:
// the families, call names and the registration shape
// (type/effect/end/on-hit/damage/enchant-chance handlers per spell line), which the Lua surface
// follows one call to one call.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use sf_game::spells::modjobs::{ModAction, ModJobHook, SlotEffects, SlotView};
use sf_game::spells::Blow;
use sf_game::World;
use sf_lua::error::LuaError;
use sf_lua::value::Table;
use sf_lua::{interp, State, Value, R};

use crate::runtime::{bound, lua_text, text_arg, Sh};

/// The instruction budget of one job-handler call (`events::HANDLER_STEP_BUDGET`'s rule; the
/// constant is duplicated here because `events` keeps its own private).
const HANDLER_STEP_BUDGET: u64 = 100_000;

/// One `Spells.Register(line, {...})`: the handlers of one spell line, as the script gave them.
#[derive(Clone, Default)]
pub struct Registration {
    pub line: u16,
    /// The registering mod's id (the table's `id`, `"sfsf"` when absent).
    pub mod_id: String,
    /// The table's `replace` flag: required for a line with a vanilla handler, refused otherwise
    /// (a vanilla replacement is per mod and listed; an accidental one is an error).
    pub replace: bool,
    /// The vanilla job the line borrows (`job = <id>`): its slots run that job's body on the
    /// line's own rows, as an SFSF type handler that writes the slot's `spell_job` does
    /// (SPELL-01-41). `None` when the line runs the registration's own handlers.
    pub job: Option<u16>,
    pub on_type: Option<Value>,
    pub on_tick: Option<Value>,
    pub on_end: Option<Value>,
    /// `on_hit = { [phase] = fn }`: the on-hit phases (SFSF linkOnHitHandler); a handler
    /// returns the new damage as a number.
    pub on_hit: BTreeMap<u8, Value>,
    /// `on_damage = fn`: the spell-damage chain (linkDealDamageHandler, the pre phase).
    pub on_damage: Option<Value>,
    /// `enchant_chance = fn`: the weapon-enchant proc's chance (linkEnchantChanceHandler),
    /// asked at the weapon effect's roll on SFSF's 0..10000 scale; returns the chance to use
    /// (`10000` = always procs). `e.line` is the running spell's line.
    pub enchant_chance: Option<Value>,
    /// The `tags` list: spell tags the sim's own rules read with `SFSF.Toolbox.HasSpellTag`.
    pub tags: Vec<u16>,
    /// `ai = { single = fn, aoe = fn }`: the AI handlers (SFSF linkSingleTargetAIHandler and
    /// friends), asked by the brain's ranker seam (`sf-ai`'s `SpellRank`). A handler returns
    /// the rank as a number (0 refuses the cast).
    pub ai_single: Option<Value>,
    pub ai_aoe: Option<Value>,
}

/// One `SFSF.Buildings.Register(kind, {...})`: the handlers and tags of one building type.
#[derive(Clone, Default)]
pub struct BuildingReg {
    pub kind: u16,
    pub mod_id: String,
    pub on_done: Option<Value>,
    pub on_entry: Option<Value>,
    pub tags: Vec<u16>,
}

/// The AI ranker the host installs on a brain (`sf_ai::brain::SpellRank`): it asks the
/// registered `ai.single` / `ai.aoe` handler. The brain runs outside `World::step`, so there
/// is no bus record here (`docs/spec/SFSF-COMPAT.md` 5); the handlers self-gate on `e.spell`.
pub struct SfsfRanker {
    pub st: Rc<RefCell<State>>,
    pub sh: Sh,
    pub regs: Registry,
    /// The world the reads see (the host's session owns it; the brain decides between steps,
    /// so the pointer is stable for the brain's life). Set at construction by
    /// `ScriptApi::sfsf_ai_ranker`.
    pub(crate) world: Cell<*const World>,
}

impl SfsfRanker {
    fn with_step_world<T>(&self, f: impl FnOnce() -> T) -> T {
        let ptr = self.world.get();
        let _guard = if ptr.is_null() {
            None
        } else {
            // SAFETY: the host pinned the world for the brain's life; the reads only look.
            Some(sf_game::script_events::set_step_world(unsafe { &*ptr }))
        };
        f()
    }
}

impl sf_ai::brain::SpellRank for SfsfRanker {
    fn rank(&self, kind: u8, caster: u16, spell: u16, _line: u16, target: u16) -> Option<u16> {
        let func = {
            let regs = self.regs.borrow();
            regs.values().find_map(|r| {
                if kind == 1 {
                    r.ai_aoe.clone()
                } else {
                    r.ai_single.clone().or_else(|| r.ai_aoe.clone())
                }
            })
        }?;
        let table = Table::shared();
        {
            let mut t = table.borrow_mut();
            let _ = t.raw_set(Value::str("caster"), Value::num(f64::from(caster)));
            let _ = t.raw_set(Value::str("spell"), Value::num(f64::from(spell)));
            let _ = t.raw_set(Value::str("target"), Value::num(f64::from(target)));
            let _ = t.raw_set(Value::str("kind"), Value::num(f64::from(kind)));
        }
        self.with_step_world(|| {
            let mut st = self.st.borrow_mut();
            st.set_step_budget(Some(HANDLER_STEP_BUDGET));
            let result = interp::call_value(&mut st, &func, vec![Value::Table(table)]);
            st.set_step_budget(None);
            match result {
                Ok(values) => values
                    .first()
                    .and_then(Value::as_number)
                    .map(|n| n as i64 as u16),
                Err(e) => {
                    self.sh
                        .borrow_mut()
                        .log
                        .push(format!("SFSF ai rank: {}", e.message));
                    None
                }
            }
        })
    }
}

/// The registrations adopted so far, by the spell line they registered (the Lua handlers belong
/// to the line; a line can borrow a vanilla job, so the job id is not unique).
pub type Registry = Rc<RefCell<BTreeMap<u16, Registration>>>;

// The read families see the world through the sim's step guard
// (`sf_game::script_events::with_current_world`): `World::step` sets it for the whole step, and
// a job-handler call sets it for its own dispatch, so the natives also work when a test or a
// script calls a spell-table entry outside a step.
fn with_world<T>(f: impl FnOnce(&World) -> T) -> Option<T> {
    sf_game::script_events::with_current_world(f)
}

/// The guard a job-handler call sets around its Lua dispatch (a direct `spell_done` outside
/// `World::step` has no step guard of its own).
use sf_game::script_events::set_step_world;

/// The write buffer of the call in flight, drained by the hook when the handler returns. Lives
/// on [`crate::runtime::Shared`] as `sfsf_pending`, beside `sfsf_inbox` (the registrations the
/// pump adopts).
#[derive(Default)]
pub struct Pending {
    pub effects: SlotEffects,
}

impl Pending {
    pub(crate) fn drain(&mut self) -> SlotEffects {
        std::mem::take(&mut self.effects)
    }
}

/// The sim's hook: runs a registered line's Lua handlers at the three spelljob points.
pub struct SfsfHook {
    pub st: Rc<RefCell<State>>,
    pub sh: Sh,
    pub regs: Registry,
}

impl SfsfHook {
    /// Run one point's handler (the field name is the registration's key).
    fn run(&mut self, world: &World, view: &SlotView, point: &str) -> SlotEffects {
        let Some(func) = self
            .regs
            .borrow()
            .get(&view.slot.line)
            .and_then(|r| match point {
                "on_type" => r.on_type.clone(),
                "on_tick" => r.on_tick.clone(),
                _ => r.on_end.clone(),
            })
        else {
            return SlotEffects::default();
        };
        let payload = slot_table(&self.sh, view);
        let _guard = set_step_world(world);
        let mut st = self.st.borrow_mut();
        st.set_step_budget(Some(HANDLER_STEP_BUDGET));
        let result = interp::call_value(&mut st, &func, vec![payload]);
        st.set_step_budget(None);
        drop(st);
        drop(_guard);
        if let Err(mut e) = result {
            let name = self
                .regs
                .borrow()
                .get(&view.slot.line)
                .map(|r| r.mod_id.clone())
                .unwrap_or_default();
            // The console names the mod's spell job and the phase the handler runs for; the
            // mod's own log line keeps its tag (the mod list reads it, SFSF-COMPAT B).
            let what = format!(
                "the SFSF handler {name} {} (spell slot {}, line {})",
                point.trim_start_matches("on_"),
                view.index,
                view.slot.line,
            );
            let mut sh = self.sh.borrow_mut();
            sh.report_fault_in(&what, &mut e);
            sh.log.push(format!(
                "SFSF {name} {} slot {}: {message}",
                point.trim_start_matches("on_"),
                view.index,
                message = e.message,
            ));
        }
        self.sh.borrow_mut().sfsf_pending.drain()
    }
}

impl ModJobHook for SfsfHook {
    fn job_start(&mut self, world: &World, view: &SlotView) -> SlotEffects {
        self.run(world, view, "on_type")
    }

    fn job_tick(&mut self, world: &World, view: &SlotView) -> SlotEffects {
        self.run(world, view, "on_tick")
    }

    fn job_ending(&mut self, world: &World, view: &SlotView) -> SlotEffects {
        self.run(world, view, "on_end")
    }
}

/// The slot table a handler receives: the snapshot's numbers and the write methods. A method
/// call `slot:SetX(n, v)` is `slot.SetX(slot, n, v)` in Lua 4, so every method's first argument
/// is the table itself; the writes go to the pending buffer, `GetX`/`AddX` also to the table's
/// own copy so the handler sees its own writes.
fn slot_table(sh: &Sh, view: &SlotView) -> Value {
    let slot = view;
    let x = {
        let table = Table::shared();
        {
            let mut t = table.borrow_mut();
            for (k, v) in slot.slot.xdata.iter() {
                // The slot stores `MOD_KEY_BASE + n`; the Lua copy is keyed by `n`, the number
                // the handler names (`slot:GetX(1)`), so SetX/AddX/GetX and the initial copy
                // agree.
                let n = k.wrapping_sub(sf_game::spells::modjobs::MOD_KEY_BASE);
                let _ = t.raw_set(Value::num(f64::from(n)), Value::num(f64::from(*v)));
            }
        }
        table
    };
    let fields: [(&str, Value); 10] = [
        ("index", Value::num(f64::from(slot.index))),
        ("spell", Value::num(f64::from(slot.slot.spell))),
        ("line", Value::num(f64::from(slot.slot.line))),
        ("caster", Value::num(f64::from(slot.caster()))),
        ("target", Value::num(f64::from(slot.target()))),
        ("tx", Value::num(f64::from(slot.slot.target.x))),
        ("ty", Value::num(f64::from(slot.slot.target.y))),
        ("tick", Value::num(slot.tick as f64)),
        ("x", Value::Table(x)),
        (
            "SetX",
            bound(sh, "Slot.SetX", |sh, _, args| {
                let (n, v) = (num_arg(args, 1), num_arg(args, 2));
                let (Some(n), Some(v)) = (n, v) else {
                    return Err(LuaError::runtime("slot:SetX(key, value) needs two numbers"));
                };
                let mut shared = sh.borrow_mut();
                let pending = &mut shared.sfsf_pending;
                pending.effects.xdata.push((key_byte(n), v as u32));
                Ok(Vec::new())
            }),
        ),
    ];
    let table = Table::shared();
    {
        let mut t = table.borrow_mut();
        for (name, value) in fields {
            let _ = t.raw_set(Value::str(name), value);
        }
        let _ = t.raw_set(
            Value::str("AddX"),
            bound(sh, "Slot.AddX", |sh, _, args| {
                // AddX reads the local copy (args[0].x), adds, records the write and returns
                // the new value, as addToXData does.
                let (Some(n), Some(d)) = (num_arg(args, 1), num_arg(args, 2)) else {
                    return Err(LuaError::runtime("slot:AddX(key, delta) needs two numbers"));
                };
                let current = args
                    .first()
                    .and_then(|slot| match slot {
                        Value::Table(t) => Some(t.clone()),
                        _ => None,
                    })
                    .and_then(|t| {
                        let x = t.borrow().raw_get(&Value::str("x"));
                        match x {
                            Value::Table(x) => Some(x),
                            _ => None,
                        }
                    })
                    .map(|x| {
                        x.borrow()
                            .raw_get(&Value::num(key_num(n)))
                            .as_number()
                            .unwrap_or(0.0)
                    })
                    .unwrap_or(0.0);
                let next = current + d;
                let mut shared = sh.borrow_mut();
                let pending = &mut shared.sfsf_pending;
                pending.effects.xdata.push((key_byte(n), next as u32));
                drop(shared);
                if let Some(Value::Table(t)) = args.first() {
                    if let Value::Table(x) = t.borrow().raw_get(&Value::str("x")) {
                        let _ = x
                            .borrow_mut()
                            .raw_set(Value::num(key_num(n)), Value::num(next));
                    }
                }
                Ok(vec![Value::num(next)])
            }),
        );
        let _ = t.raw_set(
            Value::str("GetX"),
            bound(sh, "Slot.GetX", |_, _, args| {
                let Some(n) = num_arg(args, 1) else {
                    return Err(LuaError::runtime("slot:GetX(key) needs a number"));
                };
                let value = args
                    .first()
                    .and_then(|slot| match slot {
                        Value::Table(t) => Some(t.clone()),
                        _ => None,
                    })
                    .and_then(|t| {
                        let x = t.borrow().raw_get(&Value::str("x"));
                        match x {
                            Value::Table(x) => Some(x),
                            _ => None,
                        }
                    })
                    .and_then(|x| x.borrow().raw_get(&Value::num(key_num(n))).as_number())
                    .unwrap_or(0.0);
                Ok(vec![Value::num(value)])
            }),
        );
        let _ = t.raw_set(
            Value::str("Arm"),
            bound(sh, "Slot.Arm", |sh, _, args| {
                let Some(ticks) = num_arg(args, 1) else {
                    return Err(LuaError::runtime("slot:Arm(ticks) needs a number"));
                };
                sh.borrow_mut().sfsf_pending.effects.to_do = Some(ticks as u16);
                Ok(Vec::new())
            }),
        );
        let _ = t.raw_set(
            Value::str("Done"),
            bound(sh, "Slot.Done", |sh, _, _| {
                sh.borrow_mut().sfsf_pending.effects.done = true;
                Ok(Vec::new())
            }),
        );
        let _ = t.raw_set(
            Value::str("Aggro"),
            bound(sh, "Slot.Aggro", |sh, _, _| {
                sh.borrow_mut().sfsf_pending.effects.aggro = true;
                Ok(Vec::new())
            }),
        );
    }
    Value::Table(table)
}

/// A scratch key as the Lua side names it (0..63): the byte the slot stores.
fn key_byte(n: f64) -> u8 {
    (n as i64).clamp(0, 63) as u8
}

/// A scratch key as the slot table stores it (the same number).
fn key_num(n: f64) -> f64 {
    f64::from(key_byte(n))
}

fn num_arg(args: &[Value], i: usize) -> Option<f64> {
    args.get(i).and_then(Value::as_number)
}

/// A figure id argument (0 when absent, the engine's "nobody").
fn figure_arg(args: &[Value], i: usize) -> u16 {
    num_arg(args, i).map_or(0, |n| n as i64 as u16)
}

/// A cell as `{x, y}`.
fn point(x: u16, y: u16) -> Value {
    let table = Table::shared();
    let _ = table
        .borrow_mut()
        .raw_set(Value::str("x"), Value::num(f64::from(x)));
    let _ = table
        .borrow_mut()
        .raw_set(Value::str("y"), Value::num(f64::from(y)));
    Value::Table(table)
}

/// Install the `SFSF` global with its `Spells`, `Spell`, `Figure`, `Figures`, `Monuments`,
/// `Player`, `Toolbox`, `Log`, `Buildings` and `Face` families. Reads work only inside a job
/// handler (the world guard); `SFSF.Spells.Register` queues for the pump's adoption
/// (`docs/spec/SFSF-COMPAT.md` 5).
pub fn install(sh: &Sh, st: &mut State) -> R<()> {
    let root = Table::shared();
    let spells = Table::shared();
    let log = Table::shared();
    {
        let mut t = spells.borrow_mut();
        t.raw_set(
            Value::str("Register"),
            bound(sh, "Spells.Register", |sh, _, args| {
                let Some(line) = num_arg(args, 0).map(|n| n as i64) else {
                    return Err(LuaError::runtime(
                        "Spells.Register(line, table) needs a line",
                    ));
                };
                let line = u16::try_from(line).map_err(|_| {
                    LuaError::runtime("Spells.Register: the line must fit in 16 bits")
                })?;
                let table = match args.get(1) {
                    Some(Value::Table(t)) => t.clone(),
                    _ => {
                        return Err(LuaError::runtime(
                            "Spells.Register: the second argument must be the handler table",
                        ))
                    }
                };
                let field = |key: &str| -> Value { table.borrow().raw_get(&Value::str(key)) };
                let handler = |key: &str| -> Option<Value> {
                    match field(key) {
                        Value::Nil => None,
                        other => Some(other),
                    }
                };
                let mod_id = match field("id") {
                    v @ (Value::Str(_) | Value::Number(_) | Value::Int(_)) => v
                        .to_bytes()
                        .map(|b| lua_text(&b))
                        .unwrap_or_else(|| "sfsf".to_string()),
                    _ => "sfsf".to_string(),
                };
                let replace = match field("replace") {
                    Value::Bool(b) => b,
                    Value::Number(n) => n != 0.0,
                    Value::Int(i) => i != 0,
                    _ => false,
                };
                // `job = <vanilla job id>`: borrow that job's body (SFSF's type handler writing
                // `spell_job`). 0 is "no handler", so it is read as absent; the loader checks that
                // the id is a job this sim runs.
                let job = match field("job") {
                    Value::Number(n) if n >= 1.0 && n <= f64::from(u16::MAX) => {
                        Some(n as i64 as u16)
                    }
                    Value::Int(i) if (1..=i64::from(u16::MAX)).contains(&i) => Some(i as u16),
                    Value::Nil => None,
                    _ => {
                        return Err(LuaError::runtime(
                            "Spells.Register: `job` must be a vanilla spell job id",
                        ))
                    }
                };
                let mut on_hit = BTreeMap::new();
                if let Value::Table(phases) = field("on_hit") {
                    for (key, func) in phases.borrow().pairs() {
                        if let Some(phase) = key
                            .as_number()
                            .and_then(|n| u8::try_from(n as i64).ok())
                            .filter(|p| (1..=4).contains(p))
                        {
                            on_hit.insert(phase, func);
                        }
                    }
                }
                let tags = match field("tags") {
                    Value::Table(tags) => tags
                        .borrow()
                        .array_slice()
                        .iter()
                        .filter_map(|v| v.as_number())
                        .map(|n| n as i64 as u16)
                        .collect(),
                    _ => Vec::new(),
                };
                let (ai_single, ai_aoe) = match field("ai") {
                    Value::Table(ai) => {
                        let get = |key: &str| -> Option<Value> {
                            match ai.borrow().raw_get(&Value::str(key)) {
                                Value::Nil => None,
                                other => Some(other),
                            }
                        };
                        (get("single"), get("aoe"))
                    }
                    _ => (None, None),
                };
                let registration = Registration {
                    line,
                    mod_id,
                    replace,
                    job,
                    on_type: handler("on_type"),
                    on_tick: handler("on_tick"),
                    on_end: handler("on_end"),
                    on_hit,
                    on_damage: handler("on_damage"),
                    enchant_chance: handler("enchant_chance"),
                    tags,
                    ai_single,
                    ai_aoe,
                };
                let mut shared = sh.borrow_mut();
                for tag in &registration.tags {
                    shared.sfsf_tags.entry(line).or_default().push(*tag);
                }
                shared.sfsf_inbox.push(registration);
                Ok(Vec::new())
            }),
        )?;
        // The modder's "getJob" (SPELL-01-41): the vanilla spell job of a spell line, read from
        // AddSpell's switch (0x00728D60, SPELL-01-09). The line is named with the engine's own
        // `kGdSpellLine*` constants; the job ids have no names in the exe, so none are made up.
        // It needs no world, so it works where `Register` runs (the script's load).
        t.raw_set(
            Value::str("GetJob"),
            bound(sh, "Spells.GetJob", |_, _, args| {
                let line = num_arg(args, 0)
                    .filter(|n| n.fract() == 0.0)
                    .and_then(|n| u16::try_from(n as i64).ok())
                    .ok_or_else(|| {
                        LuaError::runtime("Spells.GetJob(line) needs a spell line number")
                    })?;
                Ok(vec![Value::num(f64::from(sf_game::spells::spell_job(
                    line,
                )))])
            }),
        )?;
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Spells"), Value::Table(spells));

    let spell = Table::shared();
    {
        let mut t = spell.borrow_mut();
        t.raw_set(
            Value::str("Row"),
            bound(sh, "Spell.Row", |_, _, args| {
                let Some(id) = num_arg(args, 0).map(|n| n as i64 as u16) else {
                    return Err(LuaError::runtime("Spell.Row(id) needs a spell id"));
                };
                with_world(|world| {
                    let Some(row) = world.handlers.spells.row(id) else {
                        return Ok(vec![Value::Nil]);
                    };
                    let params = Table::shared();
                    {
                        let mut p = params.borrow_mut();
                        for (i, v) in row.params.iter().enumerate() {
                            let _ = p.raw_set(Value::num(i as f64), Value::num(f64::from(*v)));
                        }
                    }
                    let table = Table::shared();
                    {
                        let mut r = table.borrow_mut();
                        let _ = r.raw_set(Value::str("spell"), Value::num(f64::from(row.id)));
                        let _ = r.raw_set(Value::str("line"), Value::num(f64::from(row.line)));
                        let _ = r.raw_set(Value::str("mana"), Value::num(f64::from(row.mana)));
                        let _ = r.raw_set(
                            Value::str("min_range"),
                            Value::num(f64::from(row.min_range)),
                        );
                        let _ = r.raw_set(
                            Value::str("max_range"),
                            Value::num(f64::from(row.max_range)),
                        );
                        let _ = r.raw_set(Value::str("params"), Value::Table(params));
                    }
                    Ok(vec![Value::Table(table)])
                })
                .unwrap_or_else(|| {
                    Err(LuaError::runtime(
                        "Spell.Row: outside a spelljob handler (the world is not readable there)",
                    ))
                })
            }),
        )?;
        t.raw_set(
            Value::str("ResistChance"),
            bound(sh, "Spell.ResistChance", |_, _, args| {
                let (caster, target, spell) = (
                    figure_arg(args, 0),
                    figure_arg(args, 1),
                    num_arg(args, 2).map_or(0, |n| n as i64 as u16),
                );
                let chance = with_world(|world| world.spell_resist_chance(caster, target, spell))
                    .unwrap_or(0);
                Ok(vec![Value::num(f64::from(chance))])
            }),
        )?;
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Spell"), Value::Table(spell));

    let figure = Table::shared();
    {
        let mut t = figure.borrow_mut();
        t.raw_set(
            Value::str("IsAlive"),
            bound(sh, "Figure.IsAlive", |_, _, args| {
                let f = figure_arg(args, 0);
                let alive = with_world(|world| {
                    world
                        .figure(f)
                        .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD))
                })
                .unwrap_or(false);
                Ok(vec![Value::num(f64::from(alive))])
            }),
        )?;
        t.raw_set(
            Value::str("Health"),
            bound(sh, "Figure.Health", |_, _, args| {
                let f = figure_arg(args, 0);
                let hp = with_world(|world| {
                    world
                        .figure(f)
                        .map(|f| f.stats.life.max().saturating_sub(f.stats.life.used))
                        .unwrap_or(0)
                })
                .unwrap_or(0);
                Ok(vec![Value::num(f64::from(hp))])
            }),
        )?;
        t.raw_set(
            Value::str("HealthPercent"),
            bound(sh, "Figure.HealthPercent", |_, _, args| {
                let f = figure_arg(args, 0);
                let pct = with_world(|world| {
                    world.figure(f).map(|f| {
                        let max = f.stats.life.max().max(1);
                        let hp = f.stats.life.max().saturating_sub(f.stats.life.used);
                        ((u32::from(hp) * 100) / u32::from(max)) as u16
                    })
                })
                .flatten()
                .unwrap_or_default();
                Ok(vec![Value::num(f64::from(pct))])
            }),
        )?;
        t.raw_set(
            Value::str("Mana"),
            bound(sh, "Figure.Mana", |_, _, args| {
                let f = figure_arg(args, 0);
                let mp = with_world(|world| {
                    world
                        .figure(f)
                        .map(|f| f.stats.mana.max().saturating_sub(f.stats.mana.used))
                        .unwrap_or(0)
                })
                .unwrap_or(0);
                Ok(vec![Value::num(f64::from(mp))])
            }),
        )?;
        t.raw_set(
            Value::str("Owner"),
            bound(sh, "Figure.Owner", |_, _, args| {
                let f = figure_arg(args, 0);
                let owner =
                    with_world(|world| world.figure(f).map(|f| f.owner).unwrap_or(0)).unwrap_or(0);
                Ok(vec![Value::num(f64::from(owner))])
            }),
        )?;
        t.raw_set(
            Value::str("Position"),
            bound(sh, "Figure.Position", |_, _, args| {
                let f = figure_arg(args, 0);
                let at = with_world(|world| {
                    world
                        .figure(f)
                        .map(|f| point(f.cell.x, f.cell.y))
                        .unwrap_or_else(|| point(0, 0))
                })
                .unwrap_or_else(|| point(0, 0));
                Ok(vec![at])
            }),
        )?;
        t.raw_set(
            Value::str("IsWarrior"),
            bound(sh, "Figure.IsWarrior", |_, _, args| {
                let f = figure_arg(args, 0);
                let warrior = with_world(|world| world.is_warrior(f)).unwrap_or(false);
                Ok(vec![Value::num(f64::from(warrior))])
            }),
        )?;
        t.raw_set(
            Value::str("Teleport"),
            bound(sh, "Figure.Teleport", |sh, _, args| {
                let (Some(f), Some(x), Some(y)) =
                    (num_arg(args, 0), num_arg(args, 1), num_arg(args, 2))
                else {
                    return Err(LuaError::runtime(
                        "Figure.Teleport(figure, x, y) needs three numbers",
                    ));
                };
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::Teleport {
                        figure: f as i64 as u16,
                        near: sf_game::figure::Cell {
                            x: x as i64 as u16,
                            y: y as i64 as u16,
                        },
                    });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("AddArmor"),
            bound(sh, "Figure.AddArmor", |sh, _, args| {
                let (f, delta) = (figure_arg(args, 0), num_arg(args, 1).unwrap_or(0.0));
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::Bonus {
                        figure: f,
                        delta: delta as i32,
                    });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("SubArmor"),
            bound(sh, "Figure.SubArmor", |sh, _, args| {
                let (f, delta) = (figure_arg(args, 0), num_arg(args, 1).unwrap_or(0.0));
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::Bonus {
                        figure: f,
                        delta: -(delta as i32),
                    });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("Stat"),
            bound(sh, "Figure.Stat", |_, _, args| {
                let f = figure_arg(args, 0);
                let name = args
                    .get(1)
                    .and_then(Value::to_bytes)
                    .map(|b| lua_text(&b).to_lowercase())
                    .unwrap_or_default();
                let id = match name.as_str() {
                    "armor" => Some(sf_game::stats::AttributeId::Armor),
                    "strength" => Some(sf_game::stats::AttributeId::Strength),
                    "agility" => Some(sf_game::stats::AttributeId::Agility),
                    "dexterity" => Some(sf_game::stats::AttributeId::Dexterity),
                    "intelligence" => Some(sf_game::stats::AttributeId::Intelligence),
                    "wisdom" => Some(sf_game::stats::AttributeId::Wisdom),
                    "charisma" => Some(sf_game::stats::AttributeId::Charisma),
                    "mana" => Some(sf_game::stats::AttributeId::Mana),
                    "stamina" => Some(sf_game::stats::AttributeId::Stamina),
                    _ => None,
                };
                let value = with_world(|world| {
                    let id = id?;
                    world.figure(f).map(|f| {
                        let stat = f.stats.get(id);
                        match id {
                            sf_game::stats::AttributeId::Mana => {
                                stat.max().saturating_sub(stat.used)
                            }
                            _ => stat.base,
                        }
                    })
                })
                .flatten()
                .unwrap_or(0);
                Ok(vec![Value::num(f64::from(value))])
            }),
        )?;
        t.raw_set(
            Value::str("AddArmor"),
            bound(sh, "Figure.AddArmor", |sh, _, args| {
                let (f, delta) = (figure_arg(args, 0), num_arg(args, 1).unwrap_or(0.0));
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::Bonus {
                        figure: f,
                        delta: delta as i32,
                    });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("SubArmor"),
            bound(sh, "Figure.SubArmor", |sh, _, args| {
                let (f, delta) = (figure_arg(args, 0), num_arg(args, 1).unwrap_or(0.0));
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::Bonus {
                        figure: f,
                        delta: -(delta as i32),
                    });
                Ok(Vec::new())
            }),
        )?;
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Figure"), Value::Table(figure));

    let figures = Table::shared();
    {
        let mut t = figures.borrow_mut();
        // The iterator family in one call: the figures within `radius` of `(x, y)`, in slot
        // order (the sim's own order; SFSF's iterator walks the same list).
        t.raw_set(
            Value::str("InArea"),
            bound(sh, "Figures.InArea", |_, _, args| {
                let (Some(x), Some(y), Some(radius)) = (
                    num_arg(args, 0).map(|n| n as i64 as u16),
                    num_arg(args, 1).map(|n| n as i64 as u16),
                    num_arg(args, 2).map(|n| n as i64 as u16),
                ) else {
                    return Err(LuaError::runtime(
                        "Figures.InArea(x, y, radius) needs three numbers",
                    ));
                };
                let ids = with_world(|world| {
                    let center = sf_game::figure::Cell { x, y };
                    world
                        .figures()
                        .filter(|(_, f)| {
                            sf_game::buildings::engine_distance(f.cell, center) <= radius
                        })
                        .map(|(i, _)| f64::from(i))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
                let list = Table::shared();
                {
                    let mut l = list.borrow_mut();
                    for (n, id) in ids.into_iter().enumerate() {
                        let _ = l.raw_set(Value::num(n as f64 + 1.0), Value::num(id));
                    }
                }
                Ok(vec![Value::Table(list)])
            }),
        )?;
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Figures"), Value::Table(figures));

    // The player's own monuments (the plugin's mass recall walks them) and the rune power a
    // mod's empower spell reads and raises. `Owned` answers `{object, x, y}` in the slot table's
    // object-id order; the race monuments only (a bindstone and the hero monument are not in
    // it, `World::owned_monuments`).
    let monuments = Table::shared();
    {
        let mut t = monuments.borrow_mut();
        t.raw_set(
            Value::str("Owned"),
            bound(sh, "Monuments.Owned", |_, _, args| {
                let player = figure_arg(args, 0);
                let owned = with_world(|world| world.owned_monuments(player)).unwrap_or_default();
                let list = Table::shared();
                {
                    let mut l = list.borrow_mut();
                    for (n, (object, cell)) in owned.into_iter().enumerate() {
                        let entry = Table::shared();
                        {
                            let mut e = entry.borrow_mut();
                            let _ = e.raw_set(Value::str("object"), Value::num(f64::from(object)));
                            let _ = e.raw_set(Value::str("x"), Value::num(f64::from(cell.x)));
                            let _ = e.raw_set(Value::str("y"), Value::num(f64::from(cell.y)));
                        }
                        let _ = l.raw_set(Value::num(n as f64 + 1.0), Value::Table(entry));
                    }
                }
                Ok(vec![Value::Table(list)])
            }),
        )?;
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Monuments"), Value::Table(monuments));

    let player = Table::shared();
    {
        let mut t = player.borrow_mut();
        t.raw_set(
            Value::str("RunePower"),
            bound(sh, "Player.RunePower", |_, _, args| {
                let owner = figure_arg(args, 0);
                let (current, _) = with_world(|world| world.rts.power_of(owner))
                    .unwrap_or((sf_game::rts::monument::POWER_MAX, 0));
                Ok(vec![Value::num(f64::from(current))])
            }),
        )?;
        t.raw_set(
            Value::str("AddRunePower"),
            bound(sh, "Player.AddRunePower", |sh, _, args| {
                let (owner, amount) = (
                    figure_arg(args, 0),
                    num_arg(args, 1).map_or(0, |n| n.max(0.0) as u32),
                );
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::AddRunePower {
                        player: owner,
                        amount,
                    });
                Ok(Vec::new())
            }),
        )?;
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Player"), Value::Table(player));

    let toolbox = Table::shared();
    {
        let mut t = toolbox.borrow_mut();
        t.raw_set(
            Value::str("DealDamage"),
            bound(sh, "Toolbox.DealDamage", |sh, _, args| {
                // toolboxAPI->dealDamage(toolbox, source, target, damage, is_spell,
                // is_ranged, extra) - the toolbox handle is implicit here (SPELL-01-16).
                let (src, dst, amount, is_spell, is_ranged, extra) = (
                    figure_arg(args, 0),
                    figure_arg(args, 1),
                    num_arg(args, 2).map_or(0, |n| n as i64 as u16),
                    num_arg(args, 3).is_none_or(|n| n != 0.0),
                    num_arg(args, 4).is_some_and(|n| n != 0.0),
                    num_arg(args, 5).is_some_and(|n| n != 0.0),
                );
                let blow = match (is_spell, is_ranged) {
                    (false, false) => Blow::Melee,
                    (false, true) => Blow::Ranged,
                    (true, false) => Blow::Spell,
                    (true, true) => Blow::SpellRanged,
                };
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::DealDamage {
                        source: src,
                        target: dst,
                        amount,
                        blow,
                        over_time: extra,
                    });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("IsTargetable"),
            bound(sh, "Toolbox.IsTargetable", |_, _, args| {
                let f = figure_arg(args, 0);
                let ok = with_world(|world| {
                    world
                        .figure(f)
                        .is_some_and(sf_game::spells::valid_spell_target)
                })
                .unwrap_or(false);
                Ok(vec![Value::num(f64::from(ok))])
            }),
        )?;
        t.raw_set(
            Value::str("CheckHostile"),
            bound(sh, "Toolbox.CheckHostile", |_, _, args| {
                let (a, b) = (figure_arg(args, 0), figure_arg(args, 1));
                let hostile = with_world(|world| world.toolbox_hostile(a, b)).unwrap_or(false);
                Ok(vec![Value::num(f64::from(hostile))])
            }),
        )?;
        t.raw_set(
            Value::str("HasSpellOnIt"),
            bound(sh, "Toolbox.HasSpellOnIt", |_, _, args| {
                let (f, line) = (figure_arg(args, 0), {
                    let n = num_arg(args, 1).unwrap_or(0.0);
                    n as i64 as u16
                });
                let has = with_world(|world| world.has_spell_line(f, line)).unwrap_or(false);
                Ok(vec![Value::num(f64::from(has))])
            }),
        )?;
        t.raw_set(
            Value::str("SubMana"),
            bound(sh, "Toolbox.SubMana", |sh, _, args| {
                let (f, amount) = (
                    figure_arg(args, 0),
                    num_arg(args, 1).map_or(0, |n| n as i64 as u16),
                );
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::SubMana { figure: f, amount });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("Heal"),
            bound(sh, "Toolbox.Heal", |sh, _, args| {
                let (f, amount) = (
                    figure_arg(args, 0),
                    num_arg(args, 1).map_or(0, |n| n as i64 as u16),
                );
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::Heal { figure: f, amount });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("AddSpellToFigure"),
            bound(sh, "Toolbox.AddSpellToFigure", |sh, _, args| {
                let (spell, src, dst) = (
                    num_arg(args, 0).map_or(0, |n| n as i64 as u16),
                    figure_arg(args, 1),
                    figure_arg(args, 2),
                );
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::AddSpell {
                        spell,
                        source: sf_game::spells::SpellTarget::figure(src),
                        target: sf_game::spells::SpellTarget::figure(dst),
                    });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("GetSpellIndexOfType"),
            bound(sh, "Toolbox.GetSpellIndexOfType", |_, _, args| {
                let (f, line, except) = (
                    figure_arg(args, 0),
                    num_arg(args, 1).map_or(0, |n| n as i64 as u16),
                    num_arg(args, 2).map_or(0, |n| n as i64 as u16),
                );
                let slot =
                    with_world(|world| world.spell_slot_of_line(f, line, except)).unwrap_or(0);
                Ok(vec![Value::num(f64::from(slot))])
            }),
        )?;
        t.raw_set(
            Value::str("SpellOfSlot"),
            bound(sh, "Toolbox.SpellOfSlot", |_, _, args| {
                let slot = num_arg(args, 0).map_or(0, |n| n as i64 as u16);
                let spell =
                    with_world(|world| world.handlers.spell_table.get(slot).map(|s| s.spell))
                        .flatten()
                        .unwrap_or(0);
                Ok(vec![Value::num(f64::from(spell))])
            }),
        )?;
        t.raw_set(
            Value::str("EndSpell"),
            bound(sh, "Toolbox.EndSpell", |sh, _, args| {
                let slot = num_arg(args, 0).map_or(0, |n| n as i64 as u16);
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::EndSpell { slot });
                Ok(Vec::new())
            }),
        )?;
        t.raw_set(
            Value::str("HasSpellTag"),
            bound(sh, "Toolbox.HasSpellTag", |sh, _, args| {
                let (line, tag) = (
                    num_arg(args, 0).map_or(0, |n| n as i64 as u16),
                    num_arg(args, 1).map_or(0, |n| n as i64 as u16),
                );
                let has = sh
                    .borrow()
                    .sfsf_tags
                    .get(&line)
                    .is_some_and(|tags| tags.contains(&tag));
                Ok(vec![Value::num(f64::from(has))])
            }),
        )?;
        t.raw_set(
            Value::str("BuildingCell"),
            bound(sh, "Toolbox.BuildingCell", |_, _, args| {
                let building = num_arg(args, 0).map_or(0, |n| n as i64 as u16);
                let at = with_world(|world| {
                    world
                        .rts
                        .records
                        .get(&building)
                        .map(|r| point(r.cell.x, r.cell.y))
                })
                .flatten()
                .unwrap_or_else(|| point(0, 0));
                Ok(vec![at])
            }),
        )?;
        t.raw_set(
            Value::str("HasBuildingTag"),
            bound(sh, "Toolbox.HasBuildingTag", |sh, _, args| {
                let (kind, tag) = (
                    num_arg(args, 0).map_or(0, |n| n as i64 as u16),
                    num_arg(args, 1).map_or(0, |n| n as i64 as u16),
                );
                let has = sh
                    .borrow()
                    .sfsf_building_tags
                    .get(&kind)
                    .is_some_and(|tags| tags.contains(&tag));
                Ok(vec![Value::num(f64::from(has))])
            }),
        )?;
        t.raw_set(
            Value::str("SpawnUnit"),
            bound(sh, "Toolbox.SpawnUnit", |sh, _, args| {
                let (unit_id, x, y, owner) = (
                    num_arg(args, 0).map_or(0, |n| n as i64 as u16),
                    num_arg(args, 1).map_or(0, |n| n as i64 as u16),
                    num_arg(args, 2).map_or(0, |n| n as i64 as u16),
                    figure_arg(args, 3),
                );
                // The optional fifth argument names the scratch key the new figure's slot is
                // kept in (the examples store it in the spell's target fields; a key is ours).
                let into_key = num_arg(args, 4).map_or(0, |n| (n as i64).clamp(0, 63) as u8);
                sh.borrow_mut()
                    .sfsf_pending
                    .effects
                    .actions
                    .push(ModAction::SpawnUnit {
                        unit_id,
                        cell: sf_game::figure::Cell { x, y },
                        owner,
                        into_key,
                    });
                Ok(Vec::new())
            }),
        )?;
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Toolbox"), Value::Table(toolbox));

    {
        let mut t = log.borrow_mut();
        for (name, level) in [("Info", "info"), ("Warning", "warn"), ("Debug", "debug")] {
            t.raw_set(
                Value::str(name),
                bound(sh, "Log", move |sh, _, args| {
                    let text = text_arg(args, 0).unwrap_or_default();
                    sh.borrow_mut().log.push(format!("sfsf [{level}] {text}"));
                    Ok(Vec::new())
                }),
            )?;
        }
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Log"), Value::Table(log));
    // One new global, whose name the official scripts use nowhere (checked over the platform
    // load): `Figure` and friends are the engine's own words, so the families nest under it.
    let buildings = Table::shared();
    {
        let mut t = buildings.borrow_mut();
        t.raw_set(
            Value::str("Register"),
            bound(sh, "Buildings.Register", |sh, _, args| {
                let Some(kind) = num_arg(args, 0).map(|n| n as i64 as u16) else {
                    return Err(LuaError::runtime(
                        "SFSF.Buildings.Register(kind, table) needs a building kind",
                    ));
                };
                let table = match args.get(1) {
                    Some(Value::Table(t)) => t.clone(),
                    _ => {
                        return Err(LuaError::runtime(
                            "SFSF.Buildings.Register: the second argument must be a table",
                        ))
                    }
                };
                let field = |key: &str| -> Value { table.borrow().raw_get(&Value::str(key)) };
                let handler = |key: &str| -> Option<Value> {
                    match field(key) {
                        Value::Nil => None,
                        other => Some(other),
                    }
                };
                let tags = match field("tags") {
                    Value::Table(tags) => tags
                        .borrow()
                        .array_slice()
                        .iter()
                        .filter_map(|v| v.as_number())
                        .map(|n| n as i64 as u16)
                        .collect(),
                    _ => Vec::new(),
                };
                let reg = BuildingReg {
                    kind,
                    mod_id: "sfsf".to_string(),
                    on_done: handler("on_done"),
                    on_entry: handler("on_entry"),
                    tags,
                };
                let mut shared = sh.borrow_mut();
                for tag in &reg.tags {
                    shared
                        .sfsf_building_tags
                        .entry(kind)
                        .or_default()
                        .push(*tag);
                }
                shared.sfsf_buildings.insert(kind, reg);
                Ok(Vec::new())
            }),
        )?;
    }
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Buildings"), Value::Table(buildings));
    // The face family (ours, FACE-02-36; SFSF has none): a script asks the presentation for the
    // modelled head of a figure, named by its npc id, outside a dialog or cutscene
    // (`SFSF.Face.ModelledHead(npc, 1)`; `0` releases it). Queued for the host, which hands it
    // to the presentation; the sim never reads it, so a replay is unchanged.
    let face = Table::shared();
    face.borrow_mut().raw_set(
        Value::str("ModelledHead"),
        bound(sh, "Face.ModelledHead", |sh, _, args| {
            let npc = num_arg(args, 0)
                .filter(|n| n.is_finite() && *n >= 1.0 && *n <= f64::from(u32::MAX))
                .ok_or_else(|| {
                    LuaError::runtime("SFSF.Face.ModelledHead(npc, on) needs an npc id")
                })?;
            let on = match args.get(1) {
                None | Some(Value::Nil) => true,
                Some(Value::Bool(b)) => *b,
                Some(v) => v.as_number().is_none_or(|n| n != 0.0),
            };
            sh.borrow_mut().face_heads.push((npc as u32, on));
            Ok(Vec::new())
        }),
    )?;
    let _ = root
        .borrow_mut()
        .raw_set(Value::str("Face"), Value::Table(face));
    st.set_global("SFSF", Value::Table(root));
    Ok(())
}
