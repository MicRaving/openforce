// SPDX-License-Identifier: GPL-3.0-or-later
//! The script main's run-time state as plain data (`SF2-SAVE-SCRIPT`).
//!
//! The machines themselves are not saved: they are built again from the map's scripts, and this
//! snapshot is patched into the new graph (`SF2-SAVE-REBUILD`). What a step changes is the clock,
//! the generator, the stores, the timers, the "say finished" latch, every machine's current state
//! and each condition's counter and cached truth.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::rc::Rc;

use super::{ActionKind, CondKind, CondRef, Rng, ScriptMain, TimerRec};
use crate::arg::Arg;

/// One condition object's run-time words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionState {
    /// The update interval (`SF2-SCRIPT-INTERVAL`).
    pub interval: u32,
    /// The interval gate's counter.
    pub counter: u32,
    /// The cached truth.
    pub truth: bool,
    /// The truth before it.
    pub previous: bool,
}

/// Everything a script step can change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptSnapshot {
    /// The script clock.
    pub now: u64,
    /// The generator's word.
    pub rng: u64,
    /// The "say finished" word.
    pub say_finished: bool,
    /// Its inhibit counter.
    pub say_inhibit: u32,
    /// The steps the line being shown still has.
    pub say_left: u32,
    /// The lengths of the lines waiting behind it.
    pub say_queue: Vec<u32>,
    /// The variable stores, by player (`""` the map's).
    pub stores: BTreeMap<String, BTreeMap<String, i32>>,
    /// The timers, by (store, name).
    pub timers: BTreeMap<(String, String), TimerRec>,
    /// The transitions that fired since the map loaded.
    pub fired_transitions: BTreeSet<(String, u32, usize)>,
    /// A fingerprint of the built graph the rest belongs to ([`ScriptMain::graph_fingerprint`]).
    pub graph: u64,
    /// Each machine's current state, by serial.
    pub currents: BTreeMap<u32, Option<u32>>,
    /// The condition objects in graph order: each object once, however many lists hold it.
    pub conditions: Vec<ConditionState>,
}

/// Why a snapshot does not fit a script main.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreError {
    /// The built machines are not the ones the snapshot was taken from: other scripts.
    OtherScripts,
    /// The snapshot is inconsistent with the graph it names.
    Damaged(&'static str),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OtherScripts => f.write_str("the map's scripts differ from the saved ones"),
            Self::Damaged(what) => write!(f, "damaged script state: {what}"),
        }
    }
}

impl Error for RestoreError {}

struct Fnv(u64);

impl Fnv {
    fn bytes(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn word(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }
    fn text(&mut self, text: &str) {
        self.word(text.len() as u64);
        self.bytes(text.as_bytes());
    }
}

/// Walks the graph once, listing every condition object and hashing what was built.
struct Walk {
    seen: BTreeMap<usize, usize>,
    conditions: Vec<CondRef>,
    hash: Fnv,
}

impl Walk {
    fn condition(&mut self, cond: &CondRef) {
        let key = Rc::as_ptr(cond) as usize;
        if let Some(at) = self.seen.get(&key) {
            self.hash.word(u64::MAX);
            self.hash.word(*at as u64);
            return;
        }
        self.seen.insert(key, self.conditions.len());
        self.conditions.push(Rc::clone(cond));
        let (class, kind) = {
            let c = cond.borrow();
            (c.class.clone(), Rc::clone(&c.kind))
        };
        self.hash.text(&class);
        match &*kind {
            CondKind::Value {
                player,
                name,
                value,
                compare,
                other,
            } => {
                self.hash.word(1);
                self.hash.text(player);
                self.hash.text(name);
                self.hash.word(*value as u64);
                self.hash.word(*compare as u64);
                if let Some((p, n)) = other {
                    self.hash.text(p);
                    self.hash.text(n);
                }
            }
            CondKind::TimerElapsed {
                player,
                name,
                steps,
            } => {
                self.hash.word(2);
                self.hash.text(player);
                self.hash.text(name);
                self.hash.word(u64::from(*steps));
            }
            CondKind::FigureAlive { tag } => {
                self.hash.word(3);
                self.hash.text(tag);
            }
            CondKind::InRangePoint { tag, range, x, y } => {
                self.hash.word(4);
                self.hash.text(tag);
                for v in [range, x, y] {
                    self.hash.word(v.to_bits());
                }
            }
            CondKind::InRangeTag { tag, target, range } => {
                self.hash.word(5);
                self.hash.text(tag);
                self.hash.text(target);
                self.hash.word(range.to_bits());
            }
            CondKind::SayDone => self.hash.word(6),
            CondKind::Interval => self.hash.word(7),
            CondKind::Not(child) => {
                self.hash.word(8);
                self.condition(child);
            }
            CondKind::And(left, right) => {
                self.hash.word(9);
                self.condition(left);
                self.condition(right);
            }
            CondKind::Or(left, right) => {
                self.hash.word(10);
                self.condition(left);
                self.condition(right);
            }
            CondKind::World { class, args } => {
                self.hash.word(11);
                self.hash.text(class);
                self.args(args);
            }
            CondKind::Stub => self.hash.word(12),
        }
    }

    fn args(&mut self, args: &[Arg]) {
        self.hash.word(args.len() as u64);
        for arg in args {
            match arg {
                Arg::Nil => self.hash.word(0),
                Arg::Int(v) => {
                    self.hash.word(1);
                    self.hash.word(*v as u64);
                }
                Arg::Num(v) => {
                    self.hash.word(2);
                    self.hash.word(v.to_bits());
                }
                Arg::Str(v) => {
                    self.hash.word(3);
                    self.hash.text(v);
                }
                Arg::Cond(cond) => {
                    self.hash.word(4);
                    self.condition(cond);
                }
            }
        }
    }
}

impl ScriptMain {
    /// Take over from the script main of the platform the player left (`SF2-WORLD-TRAVEL`): the
    /// players' variable stores and timers replace this map's (the map's own store, `""`, stays),
    /// and the one generator goes on. A timer keeps the time it has run: its start is rebased on
    /// this map's clock, which cannot go below zero (a **stand-in**: whether the original's clock
    /// is one for the whole session is open).
    pub fn carry_players_from(&mut self, old: &ScriptMain) {
        self.stores.retain(|player, _| player.is_empty());
        self.timers.retain(|(player, _), _| player.is_empty());
        for (player, store) in old.stores.iter().filter(|(player, _)| !player.is_empty()) {
            self.stores.insert(player.clone(), store.clone());
        }
        for (key, timer) in old.timers.iter().filter(|(key, _)| !key.0.is_empty()) {
            let mut timer = *timer;
            timer.timestamp = self
                .now
                .saturating_sub(old.now.saturating_sub(timer.timestamp));
            self.timers.insert(key.clone(), timer);
        }
        self.rng = Rng::new(old.rng.state());
    }
}

impl ScriptMain {
    fn walk(&self) -> Walk {
        let mut walk = Walk {
            seen: BTreeMap::new(),
            conditions: Vec::new(),
            hash: Fnv(0xcbf2_9ce4_8422_2325),
        };
        for (serial, machine) in &self.machines {
            walk.hash.word(u64::from(*serial));
            walk.hash.text(&machine.name);
            walk.hash.text(&machine.script.tag);
            for (id, state) in &machine.states {
                walk.hash.word(u64::from(*id));
                walk.hash.text(&state.name);
                for transition in &state.transitions {
                    walk.hash.text(&transition.name);
                    walk.hash.word(u64::from(transition.to));
                    walk.hash.word(transition.conditions.len() as u64);
                    for cond in &transition.conditions {
                        walk.condition(cond);
                    }
                    walk.hash.word(transition.actions.len() as u64);
                    for action in &transition.actions {
                        let (class, kind) = {
                            let a = action.borrow();
                            (a.class.clone(), Rc::clone(&a.kind))
                        };
                        walk.hash.text(&class);
                        if let ActionKind::World { args } = &*kind {
                            walk.args(args);
                        }
                    }
                }
            }
        }
        for (name, serial) in &self.named {
            walk.hash.text(name);
            walk.hash.word(u64::from(*serial));
        }
        walk
    }

    /// A fingerprint of the machines the build made: states, transitions, conditions and actions.
    /// It does not change while the script runs.
    #[must_use]
    pub fn graph_fingerprint(&self) -> u64 {
        self.walk().hash.0
    }

    /// Take the run-time state.
    #[must_use]
    pub fn snapshot(&self) -> ScriptSnapshot {
        let walk = self.walk();
        ScriptSnapshot {
            now: self.now,
            rng: self.rng.state(),
            say_finished: self.say_finished,
            say_inhibit: self.say_inhibit,
            say_left: self.say_left,
            say_queue: self.say_queue.clone(),
            stores: self.stores.clone(),
            timers: self.timers.clone(),
            fired_transitions: self.fired_transitions.clone(),
            graph: walk.hash.0,
            currents: self
                .machines
                .iter()
                .map(|(serial, machine)| (*serial, machine.current))
                .collect(),
            conditions: walk
                .conditions
                .iter()
                .map(|cond| {
                    let c = cond.borrow();
                    ConditionState {
                        interval: c.interval,
                        counter: c.counter,
                        truth: c.truth,
                        previous: c.previous,
                    }
                })
                .collect(),
        }
    }

    /// Patch a snapshot into a main freshly built from the same scripts. Everything is checked
    /// before anything changes: on an error the main is untouched.
    ///
    /// # Errors
    ///
    /// [`RestoreError`] when the snapshot belongs to another graph or is inconsistent.
    pub fn restore(&mut self, snapshot: &ScriptSnapshot) -> Result<(), RestoreError> {
        let walk = self.walk();
        if walk.hash.0 != snapshot.graph {
            return Err(RestoreError::OtherScripts);
        }
        if walk.conditions.len() != snapshot.conditions.len() {
            return Err(RestoreError::Damaged("the condition count"));
        }
        if snapshot.currents.len() != self.machines.len() {
            return Err(RestoreError::Damaged("the machine count"));
        }
        for (serial, current) in &snapshot.currents {
            let Some(machine) = self.machines.get(serial) else {
                return Err(RestoreError::Damaged("a machine number"));
            };
            if current.is_some_and(|id| !machine.states.contains_key(&id)) {
                return Err(RestoreError::Damaged("a current state"));
            }
        }
        // A zero word would leave the generator stuck at 0.
        if snapshot.rng == 0 {
            return Err(RestoreError::Damaged("the generator's word"));
        }
        for (cond, state) in walk.conditions.iter().zip(&snapshot.conditions) {
            let mut c = cond.borrow_mut();
            c.interval = state.interval;
            c.counter = state.counter;
            c.truth = state.truth;
            c.previous = state.previous;
        }
        for (serial, current) in &snapshot.currents {
            if let Some(machine) = self.machines.get_mut(serial) {
                machine.current = *current;
            }
        }
        self.now = snapshot.now;
        self.rng = Rng {
            state: snapshot.rng,
        };
        self.say_finished = snapshot.say_finished;
        self.say_inhibit = snapshot.say_inhibit;
        self.say_left = snapshot.say_left;
        self.say_queue = snapshot.say_queue.clone();
        self.stores = snapshot.stores.clone();
        self.timers = snapshot.timers.clone();
        self.fired_transitions = snapshot.fired_transitions.clone();
        self.fire_log.clear();
        Ok(())
    }
}
