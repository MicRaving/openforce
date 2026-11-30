// SPDX-License-Identifier: GPL-3.0-or-later
//! The state machines the Lua helpers build.
//!
//! A map script does not run per tick: it builds machines once (SCRIPT-01-05), and the engine
//! evaluates them in native code afterwards (SCRIPT-01-09). This module is that native side's
//! data: machines made of states, states of transitions, transitions of condition and action
//! nodes. A node is one engine object the Lua helper constructed (`CGdsDbVariable:new(...)`),
//! kept as its class name and constructor arguments.
//!
//! A model comes from two places: the Lua helpers build it (a new platform), or
//! [`crate::persist`] rebuilds it from a save's state-machine table (a load). A node and a
//! machine from a save also keep what the save held ([`Saved`], [`MachineHeader`]), so the next
//! save writes the same bytes, including the words the host does not interpret.

use sf_save::gdstates::GdField;

/// Index of a node in [`Model::nodes`].
pub type NodeId = usize;

/// A constructor argument, as the script passed it.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Nil,
    Num(f64),
    Str(String),
    /// Another engine object (a condition inside `UND{..}`, say).
    Node(NodeId),
    /// A Lua table or function: kept only as a marker, never read.
    Other,
}

impl Val {
    pub fn num(&self) -> Option<f64> {
        match self {
            Val::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn node(&self) -> Option<NodeId> {
        match self {
            Val::Node(n) => Some(*n),
            _ => None,
        }
    }
}

/// The engine record a node was read from: its type tag and its body (for a condition, the
/// negation and interval words first). Written back unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub tag: u32,
    /// The engine's class name for the tag (`FigureAlive`).
    pub class: &'static str,
    pub fields: Vec<GdField>,
}

/// What a node's class decides once, at construction: how the pump dispatches it, the poller's
/// constructor default `UpdateInterval`, how its answer travels and which database key it reads
/// (SCRIPT-01-13, -67). The pump used to ask the class name at every evaluation (`is_logical`,
/// `is_event`, `is_clock`, `answers_next_tick`, the class table search of `ask_due`); on the
/// Eloni save that was one string comparison chain per condition per tick in the pre-pass and in
/// every machine's evaluation. The class of a node never changes, so the answers are kept with
/// it. A class the pump does not know is [`Kind::Plain`], no interval of its own (60 ticks, the
/// `CGdsDbVariable` default) and no database key - what the old fallbacks gave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub kind: Kind,
    /// The class's constructor default `UpdateInterval`, in ticks.
    pub interval: u32,
    /// The answer arrives over the command bus one tick after the request (0x008E1110).
    pub bus: bool,
    /// The answer is spent by the first test of its transition (slot 8, 0x008E62D0).
    pub spent: bool,
    /// The script-database key the condition reads.
    pub db: DbKind,
}

/// How the pump dispatches a node (the class's own role).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// A condition or an action with no class role the pump asks about.
    #[default]
    Plain,
    LogicalAnd,
    LogicalOr,
    /// A dialog or figure-event condition: it holds while its latch is set.
    Event,
    /// Reads the clock or the figure table at every evaluation and never requests a value
    /// (`TimeOfDay` 0x008E0620, `FigureAlive` 0x008E3B40, `FigureJob` 0x008E3CB0; SCRIPT-01-67).
    Clock,
}

/// The script-database key a condition's arguments name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DbKind {
    /// Not a database poller.
    #[default]
    None,
    /// A variable: the name of argument 0 in the scope of argument 1.
    Var,
    /// A quest id: argument 0.
    Quest,
    /// The human player's purse (SCRIPT-02-04): the class takes only the copper it tests, so the
    /// key is the one player the host has.
    Purse,
}

/// One engine object built by `Class:new(...)`: a condition or an action.
#[derive(Clone, Debug)]
pub struct Node {
    pub class: String,
    pub args: Vec<Val>,
    /// What the class decides once, at construction (see [`Facts`]).
    pub facts: Facts,
    /// `ToggleNegated` was called an odd number of times (offset +8 of the condition).
    pub negated: bool,
    /// `SetUpdateInterval`, in ticks.
    pub interval: Option<u32>,
    /// The npc id of the script that built the node (the default target of an action).
    pub owner_npc: u32,
    /// The cached result of a poller and the tick it was read (SCRIPT-01-13).
    pub cache: Option<bool>,
    pub stamp: Option<u64>,
    /// Numbers added by `AddUnit` (spawn actions) or `AddObject` (four per object: x, y,
    /// object id, angle).
    pub units: Vec<f64>,
    /// A dialog event condition's latch: the tick the message set it (DIALOG-01-03).
    pub latch: Option<u64>,
    /// The line and answers a `CGdsTalk` collected from `SetMessage` / `AddAnswer`.
    pub talk: Option<crate::dialog::Talk>,
    /// The record this node was loaded from, when it came from a save.
    pub saved: Option<Saved>,
}

impl Node {
    /// Argument `i`, `Nil` when absent.
    pub fn arg(&self, i: usize) -> &Val {
        self.args.get(i).unwrap_or(&Val::Nil)
    }
}

/// A transition: conditions in AND, actions in order.
#[derive(Clone, Debug)]
pub struct Transition {
    pub name: String,
    pub from: usize,
    pub target: usize,
    pub conditions: Vec<NodeId>,
    pub actions: Vec<NodeId>,
    /// `CGdsRemoveTransition` fired: the transition no longer takes part.
    pub removed: bool,
}

/// A state: its transitions in declaration order.
#[derive(Clone, Debug)]
pub struct State {
    pub name: String,
    /// The state's id inside its machine: the word a save keeps, and what transitions name
    /// their ends by.
    pub id: u32,
    pub machine: usize,
    pub transitions: Vec<usize>,
}

/// The words a save keeps around a machine (SAVE-01 `0x1770`): the table entry's id and three
/// words, the machine's four words (type, npc id, active state, pending state) and the three
/// words of its trigger object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MachineHeader {
    pub entry_id: u32,
    pub entry_words: [u32; 3],
    pub words: [u32; 4],
    pub header: [u32; 3],
}

/// One machine (`_NPC_<id>`).
#[derive(Clone, Debug)]
pub struct Machine {
    pub name: String,
    pub npc_id: u32,
    pub kind: u32,
    pub states: Vec<usize>,
    pub current: Option<usize>,
    /// The position the loader handed `CreateStateMachine`.
    pub pos: (u32, u32),
    /// The words the machine was loaded with, when it came from a save.
    pub header: Option<MachineHeader>,
}

/// Everything the scripts built.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub nodes: Vec<Node>,
    pub transitions: Vec<Transition>,
    pub states: Vec<State>,
    pub machines: Vec<Machine>,
    /// The nodes whose latch was set and may still be (a superset: the pump drops an entry
    /// once its latch is gone). It keeps the per-pump expiry off the 57 000-node scan
    /// (appcpu-r61); every place that sets a latch pushes the node here.
    pub latched: Vec<NodeId>,
}

impl Machine {
    /// Whether the machine was saved between firing a transition and the commit of its
    /// actions: the active state (+0x24) and the pending state (+0x28) of the save differ. The
    /// engine evaluates such a machine only after the commit message 0x1F55 (0x008EF8C0),
    /// which a save does not hold, so after a load it stays where it was (SCRIPT-01-T3).
    pub fn awaiting_commit(&self) -> bool {
        self.header.is_some_and(|h| h.words[2] != h.words[3])
    }
}

impl Model {
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id)
    }

    pub fn add_node(&mut self, node: Node) -> NodeId {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    pub fn add_machine(&mut self, machine: Machine) -> usize {
        self.machines.push(machine);
        self.machines.len() - 1
    }

    /// Add a state to a machine; the first one is the machine's current state.
    pub fn add_state(&mut self, machine: usize, name: String) -> Option<usize> {
        let id = self.states.len();
        let local = u32::try_from(self.machines.get(machine)?.states.len()).ok()?;
        self.states.push(State {
            name,
            id: local,
            machine,
            transitions: Vec::new(),
        });
        let m = self.machines.get_mut(machine)?;
        m.states.push(id);
        if m.current.is_none() {
            m.current = Some(id);
        }
        Some(id)
    }

    pub fn add_transition(&mut self, from: usize, name: String, target: usize) -> Option<usize> {
        let id = self.transitions.len();
        self.transitions.push(Transition {
            name,
            from,
            target,
            conditions: Vec::new(),
            actions: Vec::new(),
            removed: false,
        });
        self.states.get_mut(from)?.transitions.push(id);
        Some(id)
    }

    pub fn state_name(&self, state: usize) -> &str {
        self.states.get(state).map_or("", |s| s.name.as_str())
    }
}
