// SPDX-License-Identifier: GPL-3.0-or-later
//! The execution state: the object the interpreter runs on.
//!
//! Lua 4.0 keeps tag methods in a *tag* registry: `settagmethod(tag, event, function)`
//! registers one function for every value that carries the tag. That is the model here — a
//! map from tag to the table holding the event functions (`index`, `add`, `gettable`, …),
//! spelled as the 4.0 manual spells them, with [`crate::value::Event::allowed_for`] deciding
//! which registrations the reference permits.
//!
//! What exists: the state container, the global and registry tables, the tag registry, the
//! `print` sink, and the depth guard. The interpreter itself lives in [`crate::interp`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::error::Frame;
use crate::value::{Table, Tag, Value};

/// The maximum call depth the interpreter will allow. The reference (Lua 4.0) bounds this
/// with `LUAI_MAXCALLS` (2000 in the default build); a Rust tree-walker needs a tighter
/// bound because each Lua frame costs several native frames. The limit test asserts it trips.
pub const MAX_CALL_DEPTH: usize = 64;

/// The running interpreter state: globals, registry, tag methods, and the print sink.
pub struct State {
    globals: Rc<RefCell<Table>>,
    registry: Rc<RefCell<Table>>,
    /// Tag methods: tag to the table whose keys are event names.
    tags: HashMap<Tag, Rc<RefCell<Table>>>,
    /// The generator state the script random functions advance, advanced deterministically
    /// so the same seed always produces the same sequence (the sequence itself is recorded
    /// as not matching the reference C library rand).
    rng: u64,
    /// The host's clock, in seconds since the epoch, that `date()` reads when no time is given.
    /// `None` until the host sets one; the epoch is the fallback (see `stdlib::now_secs`); the wall clock is never read.
    clock: Option<f64>,
    /// Everything `print` writes, in order. The host drains it.
    out: Vec<u8>,
    depth: usize,
    /// The instruction budget for the current run; `u64::MAX` means unbounded. A malformed or
    /// infinite chunk is refused with a Lua error once the budget is spent, so an executor can
    /// never hang on hostile input. Both machines charge it: the bytecode executor per
    /// instruction, the tree-walker per statement and per loop iteration.
    pub(crate) step_budget: u64,
    /// Steps the run has executed since the budget was last set.
    pub(crate) steps: u64,
    /// The memory budget for the current run, in bytes of value payload; `u64::MAX` means
    /// unbounded. The step budget bounds *instructions*, which is a different quantity: one
    /// charged step can produce a `strrep` of any length, and a doubling `..` produces twice
    /// the bytes of the step before. This second budget is what makes a runaway allocation a
    /// refusal rather than an OOM.
    pub(crate) alloc_budget: u64,
    /// Bytes charged to that budget since it was last set. This is **cumulative production**,
    /// not live bytes: nothing here traces reachability, so a figure called "live" would be a
    /// fiction. Each charge is a lower bound on the true cost (a table cell's hash entry and
    /// the `Rc`/`Vec` headers are not counted).
    pub(crate) allocated: u64,
    /// Whether the bytecode machine tallies the opcodes it executes (off by default, so the
    /// hot loop pays only a predictable branch).
    pub(crate) count_ops: bool,
    /// The executed-opcode tally, indexed by opcode number, updated only when `count_ops`.
    pub(crate) op_counts: [u64; 64],
    /// Each event's name as a table key, in `Event` order (perf-r68): a tag-method lookup
    /// reads it instead of making the key string on every table access.
    event_keys: Vec<Value>,
    /// The Lua frames the state is inside, innermost last. A failed call reads them into its
    /// [`crate::error::LuaError`] as it unwinds, so a console message can show where it ran
    /// (scripts-r70); nothing else reads them, and nothing here is part of the sim.
    frames: Vec<CallStackFrame>,
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

/// The script file a chunk name spells: the parser's `file ``path''` wrapper and a dump's `@`
/// prefix are stripped, so a traceback names `script/p1/n0.lua` and not its message spelling.
fn chunk_spelling(source: &str) -> &str {
    let s = source.trim();
    let s = s.strip_prefix('@').unwrap_or(s);
    let s = s.strip_prefix("file `").unwrap_or(s);
    s.strip_suffix('\'').unwrap_or(s)
}

impl State {
    /// A fresh state with an empty global table and registry, unbounded instruction and memory
    /// budgets, and opcode counting off.
    pub fn new() -> Self {
        Self {
            globals: Table::shared(),
            registry: Table::shared(),
            tags: HashMap::new(),
            rng: 0x853c_49e6_748f_ea9b,
            clock: None,
            out: Vec::new(),
            depth: 0,
            step_budget: u64::MAX,
            steps: 0,
            alloc_budget: u64::MAX,
            allocated: 0,
            count_ops: false,
            op_counts: [0; 64],
            event_keys: crate::value::Event::ALL
                .iter()
                .map(|e| Value::str(e.name()))
                .collect(),
            frames: Vec::new(),
        }
    }

    /// Set the instruction budget for the next run, or `None` for no bound. Resets the
    /// executed-step counter; the reference has no such knob (it relies on memory limits), so
    /// this is a host safety net, not a Lua 4.0 semantic.
    pub fn set_step_budget(&mut self, budget: Option<u64>) {
        self.step_budget = budget.unwrap_or(u64::MAX);
        self.steps = 0;
    }

    /// The instruction budget in force (`u64::MAX` when unbounded).
    pub fn step_budget(&self) -> u64 {
        self.step_budget
    }

    /// Instructions the bytecode machine has executed since the budget was last set.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Set the memory budget for the next run, in bytes of value payload, or `None` for no
    /// bound. Resets the charged-bytes counter. Like the step budget this is a host safety net
    /// rather than a Lua 4.0 semantic: the reference relies on the process allocator, which
    /// turns a runaway into an OOM instead of an error the host can catch.
    pub fn set_alloc_budget(&mut self, budget: Option<u64>) {
        self.alloc_budget = budget.unwrap_or(u64::MAX);
        self.allocated = 0;
    }

    /// The memory budget in force, or `u64::MAX` when unbounded.
    pub fn alloc_budget(&self) -> u64 {
        self.alloc_budget
    }

    /// Bytes of value payload charged since the budget was last set.
    pub fn allocated(&self) -> u64 {
        self.allocated
    }

    /// Charge `bytes` of freshly produced value payload, refusing when the memory budget is
    /// spent. Cumulative and saturating, so the default (unbounded) never refuses and no
    /// arithmetic here can overflow. Callers charge *after* the bytes exist, so at most one
    /// value's worth is over the budget when it trips; the run is refused at that point.
    pub(crate) fn charge_alloc(&mut self, bytes: u64) -> crate::error::R<()> {
        let charged = self.allocated.saturating_add(bytes);
        if charged > self.alloc_budget {
            return Err(crate::error::LuaError::new(
                crate::error::LuaErrorKind::Limit,
                format!("memory budget of {} bytes exhausted", self.alloc_budget),
            ));
        }
        self.allocated = charged;
        Ok(())
    }

    /// Begin tallying executed opcodes. Idempotent; `reset_op_counts` clears the tally.
    pub fn enable_op_counts(&mut self) {
        self.count_ops = true;
    }

    /// Zero the executed-opcode tally without changing whether counting is on.
    pub fn reset_op_counts(&mut self) {
        self.op_counts = [0; 64];
    }

    /// The executed-opcode tally, indexed by opcode number (only the first
    /// [`crate::bcexec::NUM_OPCODES`] entries can be non-zero).
    pub fn op_counts(&self) -> &[u64; 64] {
        &self.op_counts
    }

    /// The global environment table.
    pub fn globals(&self) -> Rc<RefCell<Table>> {
        Rc::clone(&self.globals)
    }

    /// The registry table (host-private).
    pub fn registry(&self) -> Rc<RefCell<Table>> {
        Rc::clone(&self.registry)
    }

    /// The global table without cloning the handle.
    pub(crate) fn globals_ref(&self) -> &Rc<RefCell<Table>> {
        &self.globals
    }

    /// Read a global, or `nil`.
    pub fn get_global(&self, name: &str) -> Value {
        self.globals.borrow().raw_get(&Value::str(name))
    }

    /// Set a global.
    pub fn set_global(&mut self, name: &str, value: Value) {
        let _ = self.globals.borrow_mut().raw_set(Value::str(name), value);
    }

    /// [`State::get_global`] by a key already made (a bytecode constant's, perf-r68).
    pub fn get_global_value(&self, key: &Value) -> Value {
        self.globals.borrow().raw_get(key)
    }

    /// [`State::set_global`] by a key already made (a bytecode constant's, perf-r68).
    pub fn set_global_value(&mut self, key: Value, value: Value) {
        let _ = self.globals.borrow_mut().raw_set(key, value);
    }

    /// The table holding a tag's methods, creating it on first use.
    pub fn tag_methods(&mut self, tag: Tag) -> Rc<RefCell<Table>> {
        Rc::clone(self.tags.entry(tag).or_insert_with(Table::shared))
    }

    /// The method registered for `tag` under `event`, if any.
    /// [`State::get_tag_method`] of an [`crate::value::Event`], by its prebuilt key.
    pub fn get_event_method(&self, tag: Tag, event: crate::value::Event) -> Option<Value> {
        let t = self.tags.get(&tag)?;
        let key = self.event_keys.get(event as usize)?;
        let v = t.borrow().raw_get(key);
        if v.is_nil() {
            None
        } else {
            Some(v)
        }
    }

    pub fn get_tag_method(&self, tag: Tag, event: &str) -> Option<Value> {
        let t = self.tags.get(&tag)?;
        let v = t.borrow().raw_get(&Value::str(event));
        if v.is_nil() {
            None
        } else {
            Some(v)
        }
    }

    /// Write text into the `print` sink.
    pub fn write_output(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    /// Everything printed so far, in order.
    pub fn output(&self) -> &[u8] {
        &self.out
    }

    /// Drain the `print` sink.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    /// The generator state the script random functions advance.
    pub fn take_rng(&self) -> u64 {
        self.rng
    }

    /// Set the generator state.
    /// The host clock `date()` reads when no time is given (seconds since the epoch), if set.
    pub fn clock(&self) -> Option<f64> {
        self.clock
    }

    /// Set the host clock `date()` reads. The script host sets it from the world tick, so the
    /// scripts' seeding never depends on the machine's wall clock.
    pub fn set_clock(&mut self, secs: f64) {
        self.clock = Some(secs);
    }

    pub fn set_rng(&mut self, state: u64) {
        self.rng = state;
    }

    /// The current call depth.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Enter a frame, refusing when the depth guard trips.
    pub fn enter(&mut self) -> Result<(), crate::error::LuaError> {
        if self.depth >= MAX_CALL_DEPTH {
            return Err(crate::error::LuaError::new(
                crate::error::LuaErrorKind::Limit,
                format!("stack overflow (call depth {MAX_CALL_DEPTH})"),
            ));
        }
        self.depth = self.depth.saturating_add(1);
        Ok(())
    }

    /// Leave a frame.
    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    // ----- the call stack a failed call reports (scripts-r70) ---------------------------------

    /// The script file whose function is running, as the host named it: the innermost frame
    /// compiled from a file (``file `path'``). A chunk made by `load` belongs to the file that
    /// called it. `None` when no file's function is on the stack.
    pub fn running_file(&self) -> Option<&str> {
        self.frames
            .iter()
            .rev()
            .find(|f| f.source.starts_with("file `"))
            .map(|f| chunk_spelling(&f.source))
    }

    /// The frames the state is inside, innermost last.
    pub fn frames(&self) -> &[CallStackFrame] {
        &self.frames
    }

    /// Enter a script function. `source` is the chunk it was compiled from (as messages spell
    /// it), `name` how it is named when the format has a name, `defined` the line it starts on.
    ///
    /// This is also the host's own hook: a host function that runs script text pushes its frame
    /// so a failure inside it names the host's chunk. Push and pop are a shared-pointer clone and
    /// a drop: a call that succeeds builds no text (scripts-r70 review: the old version made two
    /// strings per call). `tests/call_cost.rs` measures the contract.
    pub fn push_frame(&mut self, source: Rc<str>, name: Option<Rc<str>>, defined: u32) {
        self.frames.push(CallStackFrame {
            source,
            name,
            defined,
            line: 0,
        });
    }

    /// Leave the innermost script function.
    pub fn pop_frame(&mut self) {
        self.frames.pop();
    }

    /// Note the source line the innermost frame is running.
    pub(crate) fn set_line(&mut self, line: u32) {
        if let Some(frame) = self.frames.last_mut() {
            frame.line = line;
        }
    }

    /// The line the innermost frame runs, or 0 outside a script.
    pub fn current_line(&self) -> u32 {
        self.frames.last().map_or(0, |f| f.line)
    }

    /// Hand `error` the frames it escaped through, innermost first, as text. The first caller to
    /// see a failed call records the deepest stack; the ones further out leave it alone. Only a
    /// failure reaches this, which is why the stack itself holds shared pointers and no text.
    pub(crate) fn take_trace(&self, error: &mut crate::error::LuaError) {
        if !error.frames.is_empty() || self.frames.is_empty() {
            return;
        }
        error.frames = self
            .frames
            .iter()
            .rev()
            .map(CallStackFrame::report)
            .collect();
    }
}

/// One entry of the Lua call stack: shared pointers and numbers, so a successful call pays a
/// refcount each way and nothing else. [`CallStackFrame::report`] is where the text is built.
#[derive(Clone)]
pub struct CallStackFrame {
    /// The chunk, as the parser or the dump spells it (`file `x'`, `@x`, `x`).
    pub source: Rc<str>,
    /// The function's own name, when the format has one (a parsed function); a dump has none.
    pub name: Option<Rc<str>>,
    /// The line the function starts on (a dump's `line_defined`).
    pub defined: u32,
    /// The line the frame is running: the statement loop's, or the failing instruction's.
    pub line: u32,
}

impl CallStackFrame {
    /// This frame as the console shows it: the file without the parser's wrapper, the function's
    /// name or `function@<line>` for a dump, and the line it was running.
    fn report(&self) -> Frame {
        let source = chunk_spelling(&self.source).to_string();
        let function = match &self.name {
            Some(name) => name.to_string(),
            None => format!("function@{}", self.defined),
        };
        Frame {
            source,
            line: self.line,
            function,
        }
    }
}
