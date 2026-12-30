// SPDX-License-Identifier: GPL-3.0-or-later
//! The init and load order of a platform's scripts (SCRIPT-01-02, -04).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sf_game::spawn::FIGURE_SLOTS;
use sf_game::World;
use sf_lua::{call_value, State, Table, Value};

use crate::conditions::{EquippedItems, ItemSource};
use crate::coverage::Coverage;
use crate::cutscene::{Cutscene, CutsceneEvent, InstallSpeech, Silent, SpeechClock};
use crate::dialog::{DialogEvent, DialogOut};
use crate::files::ScriptFiles;
use crate::model::Model;
use crate::pump::{Effect, Fired, PumpState};
use crate::runtime::{build_state, run_file, run_source, Sh, Shared};
use crate::vars::{Scope, VarValue, Vars};

/// The running game's build as the platform loader hands it to the script load (0x005B9810 passes
/// 0xA1): `gcGDS_GameVersion`, what the patch conditions compare the save's version with.
pub const GAME_BUILD: u32 = 0xA1;

/// One platform's script host: the Lua state and everything it built.
pub struct ScriptApi {
    pub(crate) st: Rc<RefCell<State>>,
    pub(crate) sh: Sh,
    pub(crate) loaded: bool,
    pub(crate) pump: PumpState,
    /// What `InventoryLookup` asks (SCRIPT-01-T3).
    pub(crate) items: Box<dyn ItemSource>,
    /// How long a cutscene line's speech plays (CUTSCENE-01-05).
    pub(crate) speech: Box<dyn SpeechClock>,
    /// The platform's `Ai.lua` clan tables, handed to the world on the first pump (AI-01-04).
    pub(crate) ai_script: Option<sf_game::ai::AiScript>,
    /// The mod event bus (`EVENTS-01`): the handlers, what the last pump saw, its log.
    pub(crate) events: crate::events::Bus,
    /// The before handlers, shared with the sim's hook (`EVENTS-01` §4.3): the hook runs inside
    /// `World::step`, where the bus itself is not reachable.
    pub(crate) before: Rc<RefCell<Vec<crate::events::BeforeEntry>>>,
    /// The scripts a mod or a test named as event scripts, run after the platform's own
    /// (`EVENTS-01` §4.9): virtual keys such as `script/mymod_events.lua`.
    pub(crate) event_scripts: Vec<String>,
    /// The mod add-on definitions (RESTORE-01): each a state-machine definition file of a mod
    /// layer with its position (`ADDON_NPC_BASE + id`), run after the platform's own load as the
    /// machine of that private npc id.
    pub(crate) addon_scripts: Vec<(u32, String)>,
    /// The adopted `Spells.Register` registrations, by the mod job the sim assigned
    /// (`crates/sf-scriptapi/src/sfsf`): shared with the sim's hook, like `before`.
    pub(crate) sfsf_regs: crate::sfsf::Registry,
    /// The building kinds whose handlers are already in the bus (adopted once).
    pub(crate) sfsf_adopted_buildings: std::collections::BTreeSet<u16>,
    /// Script errors the engine logs and plays through, not load failures (SCRIPT-02-02): a
    /// `CreateStateMachine` that raises leaves its file half-built, exactly as the engines does.
    warnings: Vec<ScriptWarning>,
}

/// The first private npc id of the mod add-on machines (RESTORE-01-2): each layer's id is this
/// base plus its position among the platform's add-on entries in key order, on or off
/// (`sf_mod::ModSet::addon_layers`). Above every npc id any platform of the shipped campaigns,
/// add-ons and free game uses except the Questplace's 66666 (the shipped `n<id>.lua` files top out
/// at 48106 elsewhere), and below `u16::MAX`.
pub const ADDON_NPC_BASE: u32 = 60_000;

/// The first npc id [`ScriptApi::run_event_script`] gives a machine: behind the add-ons' ids and
/// below the Questplace's 66666.
const EVENT_NPC_BASE: u32 = 65_000;

/// A script error the engine records and continues from: the file, the platform and what the
/// script asked for that its own map's globals do not define.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptWarning {
    pub platform: u32,
    /// The script file the call came from, as the paks spell it (`script/p62/n0.lua`).
    pub file: String,
    /// The engine's message (`CreateStateMachine: attempt to call a nil value`).
    pub message: String,
}

/// A figure that gets its own script: npc id and position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FigureScript {
    pub npc_id: u32,
    pub x: u32,
    pub y: u32,
}

/// A prey animal with an npc id: what the respawn script is called with (SCRIPT-01-100).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimalSpawn {
    pub npc_id: u32,
    pub x: u16,
    pub y: u16,
    pub unit: u16,
}

/// The platform of a map the platform table (2052) does not list (0x0066CE80 answers 0x1A0A): the
/// free game's and Coop's maps. Only there do animals come back (0x005B91F0).
pub const UNLISTED_MAP_PLATFORM: u32 = 6666;

impl ScriptApi {
    /// A fresh host for `platform` over the install at `install`.
    pub fn new(install: &Path, platform: u32) -> Result<ScriptApi, String> {
        Self::new_overlaid(install, None, platform)
    }

    /// [`ScriptApi::new`] with a campaign payload mounted over the install (MOD-02-20): the
    /// overlay's files shadow the install's paks for every read the scripts and the loader make.
    pub fn new_overlaid(
        install: &Path,
        overlay: Option<&Path>,
        platform: u32,
    ) -> Result<ScriptApi, String> {
        Self::new_mounted(install, &|_| {}, overlay, platform)
    }

    /// [`ScriptApi::new_overlaid`] with the mod set's script sources mounted between the paks and
    /// the overlay (see [`ScriptFiles::open_mounted`]).
    pub fn new_mounted(
        install: &Path,
        mods: &dyn Fn(&mut sf_io::vfs::Vfs),
        overlay: Option<&Path>,
        platform: u32,
    ) -> Result<ScriptApi, String> {
        let files = Rc::new(ScriptFiles::open_mounted(install, mods, overlay)?);
        // The AI tables are read once, through the same mounted files (a mod's
        // `script/AiFreeGame.lua` and `script/p<id>/Ai.lua` shadow the install's, AI-04).
        let ai_script = crate::ai::read_with(Rc::clone(&files), platform);
        let sh: Sh = Rc::new(RefCell::new(Shared {
            files,
            platform,
            model: Model::default(),
            vars: Vars::default(),
            cov: Coverage::default(),
            log: Vec::new(),
            errors: Vec::new(),
            current_file: String::new(),
            gaps_logged: std::collections::BTreeSet::new(),
            current_npc: 0,
            current_pos: (0, 0),
            tick: 0,
            event_inbox: Vec::new(),
            event_off: Vec::new(),
            event_handles: 0,
            // The mod stream's seed: the platform id mixed with the golden-ratio word. A mod
            // never touches the sim's streams (`EVENTS-01` §4.5).
            event_rng: 0x9E37_79B9_7F4A_7C15u64.wrapping_mul(u64::from(platform).max(1)),
            event_state: Table::shared(),
            sfsf_inbox: Vec::new(),
            weather: Vec::new(),
            sfsf_pending: crate::sfsf::Pending::default(),
            pending_figure_actions: std::collections::BTreeMap::new(),
            sfsf_tags: std::collections::BTreeMap::new(),
            sfsf_buildings: std::collections::BTreeMap::new(),
            sfsf_building_tags: std::collections::BTreeMap::new(),
            face_heads: Vec::new(),
            faults: crate::faults::Faults::default(),
            context: String::new(),
        }));
        let mut st =
            build_state(&sh).map_err(|e| format!("cannot build the Lua state: {}", e.message))?;
        // `require` in a 5.5 mod script reads the mod's own files through the same mounted
        // set, relative to the file the asking function was written in: an event handler asks
        // long after its file ran, and a module asks from its own folder.
        let files_for_require = Rc::clone(&sh.borrow().files);
        sf_lua::set_module_loader(&mut st, move |asking, name| {
            files_for_require.module_source(asking, name)
        });
        // The host's clock until a pump sets game time: `date()` never reads the wall clock here
        // (see `sf_lua::State::set_clock`).
        st.set_clock(0.0);
        // Shared, so the mod event bus' `before` hook can run a handler inside `World::step`
        // (`EVENTS-01` §4.3: a before handler is synchronous at the emission point).
        let st = Rc::new(RefCell::new(st));
        let speech: Box<dyn SpeechClock> = match InstallSpeech::open(install, false) {
            Ok(clock) => Box::new(clock),
            Err(_) => Box::new(Silent),
        };
        let mut pump = PumpState::new();
        pump.spawn_state = platform;
        // The quest table (chunk 2061) for the related-quest rules (QUEST-01-4); without
        // GameData a begin or solve changes only the named quest.
        let cff = install.join("data").join("GameData.cff");
        if let Ok(db) = sf_data::Database::load(&cff) {
            pump.quests = crate::quests::QuestTree::from_database(&db);
        }
        Ok(ScriptApi {
            st,
            sh,
            loaded: false,
            pump,
            items: Box::new(EquippedItems),
            speech,
            ai_script: Some(ai_script),
            events: crate::events::Bus::default(),
            before: Rc::new(RefCell::new(Vec::new())),
            event_scripts: Vec::new(),
            addon_scripts: Vec::new(),
            sfsf_regs: Rc::new(RefCell::new(std::collections::BTreeMap::new())),
            sfsf_adopted_buildings: std::collections::BTreeSet::new(),
            warnings: Vec::new(),
        })
    }

    /// Use `tree` for the related-quest rules instead of the install's quest table.
    pub fn set_quest_tree(&mut self, tree: crate::quests::QuestTree) {
        self.pump.quests = tree;
    }

    /// Answer `InventoryLookup` from `items` instead of the avatar's worn equipment.
    pub fn set_item_source(&mut self, items: Box<dyn ItemSource>) {
        self.items = items;
    }

    /// Measure cutscene speech with `clock` instead of the install's male speech bank.
    pub fn set_speech_clock(&mut self, clock: Box<dyn SpeechClock>) {
        self.speech = clock;
    }

    /// The cutscene state the scripts left: the flag, the camera program, the line, the
    /// effects (CUTSCENE-01).
    pub fn cutscene(&self) -> &Cutscene {
        &self.pump.cutscene
    }

    /// A text file the scripts can reach (a camera spline, `script\p63\x.lua`), as Latin-1 text.
    pub fn read_text(&self, path: &str) -> Option<String> {
        let bytes = self.sh.borrow().files.read(path)?;
        Some(bytes.iter().map(|&b| char::from(b)).collect())
    }

    /// Whether the install itself serves `key` (a pak entry or a loose install file): a mod
    /// script with the same key shadows it, and the platform's own load already runs that copy.
    pub fn base_script_exists(&self, key: &str) -> bool {
        self.sh.borrow().files.base_exists(key)
    }

    /// A camera spline file as the text program the cutscene camera reads (the paks hold it
    /// compiled; CUTSCENE-01-06).
    pub fn camera_spline(&self, path: &str) -> Option<String> {
        let bytes = self.sh.borrow().files.read(path)?;
        crate::cutscene::spline_program(&bytes).ok()
    }

    /// What the cutscene actions did since the last call, in order.
    pub fn take_cutscene_events(&mut self) -> Vec<CutsceneEvent> {
        std::mem::take(&mut self.pump.cutscene.events)
    }

    /// The `SFSF.Face.ModelledHead(npc, on)` requests since the last call, in call order
    /// (FACE-02-36): presentation only, the sim never reads them.
    pub fn take_face_head_requests(&mut self) -> Vec<(u32, bool)> {
        std::mem::take(&mut self.sh.borrow_mut().face_heads)
    }

    /// The model the scripts built.
    pub fn model(&self) -> std::cell::Ref<'_, Model> {
        std::cell::Ref::map(self.sh.borrow(), |s| &s.model)
    }

    /// Call counts by bucket.
    pub fn coverage(&self) -> Coverage {
        self.sh.borrow().cov.clone()
    }

    /// Count the classes the pump evaluates and applies from now on (SCRIPT-02-36's runtime
    /// view; off by default so an ordinary run pays nothing).
    pub fn track_classes(&mut self, on: bool) {
        self.sh.borrow_mut().cov.track_classes = on;
        if !on {
            self.sh.borrow_mut().cov.fired.clear();
        }
    }

    /// Script files that raised while loading: (file, message).
    pub fn errors(&self) -> Vec<(String, String)> {
        self.sh.borrow().errors.clone()
    }

    /// Script errors the engine logs and plays through, named by platform and file (SCRIPT-02-02):
    /// a `CreateStateMachine` that calls a global its map never defines leaves the file half-built
    /// and the rest of the platform running, as in the engine.
    pub fn warnings(&self) -> &[ScriptWarning] {
        &self.warnings
    }

    /// The engine's log lines (script `print`s and alerts).
    pub fn log(&self) -> Vec<String> {
        let mut out = self.sh.borrow().log.clone();
        out.extend(
            String::from_utf8_lossy(self.st.borrow().output())
                .lines()
                .map(str::to_string),
        );
        out
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// The transitions that fired so far, in order.
    pub fn fired(&self) -> &[Fired] {
        &self.pump.fired
    }

    /// The changes the pump made to the world so far, in order.
    pub fn effects(&self) -> &[Effect] {
        &self.pump.effects
    }

    /// The active player's quest book as the UI lists it: every quest the scripts have moved out
    /// of "unknown" (state 1..=4), by quest id, with the solved counter and the running index the
    /// quest got (SCRIPT-01 section 4; QUEST-01). Read-only: nothing is written.
    pub fn quest_rows(&self) -> Vec<sf_gamesave::scripts::QuestRow> {
        let sh = self.sh.borrow();
        let player = sh.vars.player();
        sh.vars
            .quest_book()
            .rows
            .into_iter()
            .filter(|r| r.player == player && r.state != 0)
            .collect()
    }

    /// Deliver a message from the player's UI to an NPC's script (DIALOG-01-03). It latches until
    /// a transition of that NPC's machine takes it.
    pub fn dialog_event(&mut self, npc: u32, event: DialogEvent) {
        self.dialog_latch(npc, event);
    }

    /// [`ScriptApi::dialog_event`], saying whether a condition of the machine's current state
    /// took the message (`false`: no handler waits for it now, DIALOG-01-27).
    pub fn dialog_latch(&mut self, npc: u32, event: DialogEvent) -> bool {
        let tick = self.pump.last_tick;
        crate::pump::latch_event(&mut self.sh.borrow_mut().model, npc, event, tick)
    }

    /// The avatar teleported on the map (a bindstone or portal jump, Gd event 0x33): the
    /// `AvatarLocalTeleport{}` conditions latch (SCRIPT-02-03).
    pub fn avatar_teleported(&mut self) {
        let tick = self.pump.last_tick;
        crate::pump::latch_avatar_teleported(&mut self.sh.borrow_mut().model, tick);
    }

    /// The player's client as the conditions ask it (open window, selection, view); the shell
    /// keeps it current (SCRIPT-02-05).
    pub fn client_mut(&mut self) -> &mut crate::client::ClientState {
        &mut self.pump.client
    }

    /// The script commands for the screen, the map objects, the RTS side and the AI since the
    /// last call, in order (SCRIPT-02-06).
    pub fn take_outputs(&mut self) -> Vec<crate::outputs::ScriptOut> {
        std::mem::take(&mut self.pump.outputs)
    }

    /// The `Outcry` lines the scripts called out since the last call, in order.
    pub fn take_outcries(&mut self) -> Vec<crate::pump::Outcry> {
        std::mem::take(&mut self.pump.outcries)
    }

    /// The experience the scripts handed the player so far (`TransferXP`; the world awards it as
    /// well, `World::award_xp`).
    pub fn experience(&self) -> u64 {
        self.pump.experience
    }

    /// The commands the scripts sent to the player's UI since the last call, in order.
    pub fn take_dialog(&mut self) -> Vec<DialogOut> {
        std::mem::take(&mut self.pump.dialog)
    }

    /// One pump (SCRIPT-01-08): call it once per tick, after `World::step`. The first call loads
    /// the platform's scripts from the figures and the map objects the world holds (SCRIPT-01-04).
    pub fn pump(&mut self, world: &mut World) {
        // The script clock is game time: the world tick, read as seconds since the epoch. So
        // `date()` (and `GdsDefines.lua`'s `randomseed(date("%H%M%S"))`) depends only on the sim,
        // never on the machine's clock. Recorded in the save (`persist`), so a reload agrees.
        crate::plap::begin();
        self.st.borrow_mut().set_clock(world.tick as f64);
        if !self.loaded {
            let figures = figures_of(world);
            let objects = object_scripts_of(world);
            self.load_with(&figures, &objects);
        }
        if std::mem::take(&mut self.pump.restore_leaves) {
            self.restore_object_leaves(world);
        }
        if let Some(ai) = self.ai_script.take() {
            world.set_ai_script(ai);
        }
        // The mod event bus (`EVENTS-01`): the masks and the before snapshot are kept current by
        // `dispatch_events` at the end of the pump, so the next tick's emission points see the
        // registrations adopted in this one (`EVENTS-01` §4.9).
        {
            let mut sh = self.sh.borrow_mut();
            sh.tick = world.tick;
            sh.cov.tick = world.tick;
            let Shared {
                model, vars, cov, ..
            } = &mut *sh;
            self.pump
                .run(model, vars, cov, world, &*self.items, &*self.speech);
        }
        // The `AddAction` edits the scripts made this pump (SPELL-01-50): applied to the world
        // once the scripts have run and no script borrow stands.
        self.apply_pending_figure_actions(world);
        crate::plap::lap("run");
        // The figure event's script load (SCRIPT-01-06): an npc whose figure appeared this pump
        // and has no machine gets `script/p<P>/n<id>.lua` through the loader. The request list is
        // the pump's (`PumpState::appeared`, filled by `figure_events`); the engine's pre-pass
        // calls `LoadScript(type 1, npc id, pos)` for the same condition (`0x008CF640` finds no
        // machine), and the new machine's `_INIT` runs in the pump after it (SIM-20).
        self.load_appeared_scripts();
        crate::plap::lap("late");
        // A refused map-object change is a warning the error ledger shows (STUBS-007), not a
        // silent no-op: the script meant to open a gate and the gate stayed shut.
        self.report_refused_objects();
        // The mod event bus (`EVENTS-01`), after the machines: it reads the finished tick. The
        // after handlers' read families see the world for the dispatch, the way the step's
        // stages do.
        let _dispatch_world = sf_game::script_events::set_step_world(world);
        crate::plap::lap("refused");
        self.dispatch_events(world);
        crate::plap::lap("dispatch");
        // The weather calls of this tick, from the machines, the load and the mod handlers alike.
        let weather = std::mem::take(&mut self.sh.borrow_mut().weather);
        for (kind, transition, rearm) in weather {
            world.activate_weather(kind, transition, rearm);
        }
        // The console's counts for a failure that repeats (scripts-r70): one summary line at most
        // every few seconds of game time, so a per-tick failure does not flood it.
        self.sh.borrow_mut().flush_faults(false);
        crate::plap::lap("faults");
        crate::plap::end();
    }

    /// The console messages the last pump and the load produced, and not yet shown: one message
    /// per failed place (repeats counted, see `crate::faults`).
    pub fn take_faults(&mut self) -> Vec<crate::faults::Message> {
        self.sh.borrow_mut().faults.take()
    }

    /// The object changes the world refused during the last pump, as script warnings: each is
    /// named once (the ledger counts repeats itself), with the owning npc's script file and the
    /// action, the cell and the kind it asked for. A playtest then sees "the gate did not open"
    /// instead of a script that silently did nothing (STUBS-007).
    fn report_refused_objects(&mut self) {
        let refused = std::mem::take(&mut self.pump.refused);
        if refused.is_empty() {
            return;
        }
        let platform = self.sh.borrow().platform;
        for (npc, message) in refused {
            let file = format!("script/p{platform}/n{npc}.lua");
            if self
                .warnings
                .iter()
                .any(|w| w.file == file && w.message == message)
            {
                continue;
            }
            self.warnings.push(ScriptWarning {
                platform,
                file,
                message,
            });
        }
    }

    /// How many times the script at `file:line` has failed (the report's aid and a test's).
    pub fn faults_at(&self, file: &str, line: u32) -> u64 {
        self.sh.borrow().faults.seen_at(file, line)
    }

    /// The leaf effect each gate object kind draws (`GdsGlobalEventSystem.lua`'s type tables:
    /// the closed kind -> `CloseFx`, the open kind -> `OpenFx`), by object kind. The scene derives
    /// a gate's drawn leaf from this and the object's own kind every frame (O2-11): a gate's
    /// picture is a function of its state, not of an effect a script happened to start once.
    /// Empty when the base scripts define no gate type.
    pub fn gate_leaf_names(&self) -> std::collections::BTreeMap<u16, String> {
        if matches!(self.st.borrow().get_global("EffectList"), Value::Nil) {
            return std::collections::BTreeMap::new();
        }
        let src = b"__gate_leaves = {} foreach(globals(), function(n, t) if type(t) == 'table' and type(t.Open) == 'number' and type(t.Closed) == 'number' and type(t.OpenFx) == 'string' and type(t.CloseFx) == 'string' then __gate_leaves['k'..t.Open] = t.OpenFx __gate_leaves['k'..t.Closed] = t.CloseFx end end)";
        if sf_lua::run(&mut self.st.borrow_mut(), "gate_leaves", src).is_err() {
            return std::collections::BTreeMap::new();
        }
        let table = self.st.borrow().get_global("__gate_leaves");
        let Value::Table(t) = table else {
            return std::collections::BTreeMap::new();
        };
        let pairs = t.borrow().pairs();
        pairs
            .into_iter()
            .filter_map(|(k, v)| {
                let key = String::from_utf8_lossy(&k.to_bytes()?).into_owned();
                let fx = String::from_utf8_lossy(&v.to_bytes()?).into_owned();
                Some((key.strip_prefix('k')?.parse().ok()?, fx))
            })
            .collect()
    }

    /// After a state import the scripted gates are drawn without their door leaf: the leaf is the
    /// client effect of the init `SetEffect{CloseFx}` / the event's `SetEffect{OpenFx}`, which
    /// is not saved, and the init does not run again on a restored machine (r66: the owner's
    /// Liannon save showed every gate without a door). The leaf is the one the object's present
    /// type names (`OnPortalEvent`'s type tables: `Closed` -> `CloseFx`, `Open` -> `OpenFx`).
    ///
    /// r69: a game load builds a fresh host and imports into it, so the base scripts (`GdsBase.lua`
    /// with `GdsGlobalEventSystem.lua`'s type tables and `EffectList`) never ran there and the
    /// scan below found nothing - the owner's 11-17 Liannon save drew all three closed gates
    /// without a leaf (open-looking, yet blocked). They are run here when the host lacks them,
    /// for their definitions; the variable db is kept as the save left it. The restored leaf stands at its movie's
    /// end (begun at tick 0, the clamped tracks hold): a load shows the gate as it is, not the
    /// 5 s swing again.
    fn restore_object_leaves(&mut self, world: &World) {
        self.prepare_leaf_definitions();
        let by_kind = self.gate_leaf_names();
        self.restore_leaves_from(world, by_kind);
    }

    /// What the first pump after an import would run for the gate leaves, minus the part that
    /// needs the world (hitch-final): the base scripts run for their definitions (13 ms on the
    /// Eloni save, a stall of the first frame). A load calls it right after the import.
    pub fn prepare_restore(&mut self) {
        if self.pump.restore_leaves {
            self.prepare_leaf_definitions();
        }
    }

    /// Go on with the effects the scripts had started in a save of the original (SAVE-01-T60), after
    /// its machines are in. An effect the host already has at that place stays as it is.
    pub fn adopt_script_effects(&mut self, effects: &[sf_gamesave::ScriptEffect]) {
        use sf_gamesave::ScriptEffectAt;
        if effects.is_empty() {
            return;
        }
        self.prepare_leaf_definitions();
        for e in effects {
            let effect = crate::cutscene::FigureEffect {
                name: self
                    .pump
                    .effect_names
                    .get(&e.number)
                    .cloned()
                    .unwrap_or_else(|| e.number.to_string()),
                number: e.number,
                since: e.since,
                until: e.until,
                stopped: None,
            };
            let cutscene = &mut self.pump.cutscene;
            let list = match e.at {
                ScriptEffectAt::Figure(slot) => cutscene.effects.entry(slot).or_default(),
                ScriptEffectAt::Object(id) => cutscene.object_effects.entry(id).or_default(),
                ScriptEffectAt::Cell(x, y) => cutscene.world_effects.entry((x, y)).or_default(),
            };
            if !list.contains(&effect) {
                list.push(effect);
            }
        }
    }

    /// The base definitions a definition file needs (`tool_lua.lua` and `GdsBase.lua`): run them
    /// when the host lacks them (a restored host ran no platform script; r69). The variable db and
    /// the script random stream the top level touches (`GdsDefines.lua` reseeds it) are put back,
    /// so the restored run stays the save's (`tests/persist.rs`). A host whose platform loaded
    /// already has them, and nothing runs.
    fn ensure_base_definitions(&mut self) {
        if !matches!(self.st.borrow().get_global("EffectList"), Value::Nil) {
            return;
        }
        let vars = self.sh.borrow().vars.clone();
        let rng = self.st.borrow().take_rng();
        for file in ["script/tool_lua.lua", "script/GdsBase.lua"] {
            self.run_system(file);
        }
        self.sh.borrow_mut().vars = vars;
        self.st.borrow_mut().set_rng(rng);
        self.pump.effect_names.clear();
    }

    /// The definitions the leaf scan reads: `EffectList` and the effect names. Runs the system
    /// scripts once when the host lacks them, the variable db and the script random stream put
    /// back; it needs no world and changes nothing the sim reads.
    fn prepare_leaf_definitions(&mut self) {
        self.ensure_base_definitions();
        if self.pump.effect_names.is_empty() {
            self.pump.effect_names = effect_names(&self.st.borrow().get_global("EffectList"));
        }
    }

    fn restore_leaves_from(
        &mut self,
        world: &World,
        by_kind: std::collections::BTreeMap<u16, String>,
    ) {
        for o in world.map_objects.iter() {
            if o.script_id == 0 {
                continue;
            }
            let Some(name) = by_kind.get(&o.kind) else {
                continue;
            };
            let Some(number) = self
                .pump
                .effect_names
                .iter()
                .find_map(|(id, n)| (n == name).then_some(*id))
            else {
                continue;
            };
            let list = self
                .pump
                .cutscene
                .object_effects
                .entry(o.script_id)
                .or_default();
            if list.is_empty() {
                list.push(crate::cutscene::FigureEffect {
                    name: name.clone(),
                    number,
                    since: 0,
                    until: None,
                    stopped: None,
                });
            }
        }
    }

    /// One dispatch of the mod event bus. The registrations a script made since the last pump are
    /// adopted first; a registration made *inside* a handler stays in the inbox for the next pump
    /// (`EVENTS-01` §4.9).
    fn dispatch_events(&mut self, world: &mut World) {
        // The SFSF registrations are adopted first, so their before handlers are active for
        // this very tick's mask (a spell cast right after the load rolls its resist with the
        // mod's enchant handler already in place).
        self.adopt_sfsf(world);
        let (mut add, mut off) = {
            let mut sh = self.sh.borrow_mut();
            (
                std::mem::take(&mut sh.event_inbox),
                std::mem::take(&mut sh.event_off),
            )
        };
        let mut bus = std::mem::take(&mut self.events);
        bus.adopt(&mut add, &mut off);
        bus.sync_before(&self.before.borrow());
        let watched = bus.watched_mask();
        let before = bus.before_mask_now();
        *self.before.borrow_mut() = bus.before_snapshot();
        let sim = world.handlers.script.take_after();
        let sh = Rc::clone(&self.sh);
        bus.dispatch(&mut self.st.borrow_mut(), &sh, world, sim);
        self.events = bus;
        world.handlers.script.set_watched(watched);
        if world.handlers.script.before_mask() != before {
            let hook = self.sim_hook();
            world.handlers.script.install(hook);
        }
        // The combat hooks' queued writes (a `hit.phase` handler's dealDamage, the refresh
        // handlers' EndSpell) apply at the end of the tick's dispatch, in queue order
        // (SFSF-PORTING: the C++ applies them inside the blow; ours lands at the same tick's
        // end, one fixed point later).
        let pending = self.sh.borrow_mut().sfsf_pending.drain();
        if !pending.actions.is_empty() {
            world.apply_mod_actions(pending.actions);
        }
        self.apply_pending_figure_actions(world);
    }

    /// Apply the `CGdFigure:AddAction` edits queued since the last call to `world` (SPELL-01-50):
    /// each figure's final action list is written and a unit figure's spell bar follows its
    /// spell actions (recasts unchanged). Returns how many figures were updated. The pump calls
    /// this itself after the scripts ran; a host that evaluates scripts directly calls it too.
    pub fn apply_pending_figure_actions(&mut self, world: &mut World) -> usize {
        let pending = std::mem::take(&mut self.sh.borrow_mut().pending_figure_actions);
        let n = pending.len();
        for (figure, slots) in pending {
            world.set_figure_actions(figure, &slots);
        }
        n
    }

    /// Adopt the `Spells.Register` registrations a script made since the last pump
    /// (`crates/sf-scriptapi/src/sfsf`, SFSF-COMPAT B): each claims its line in the sim's mod
    /// registry, in load (registration) order; the line's job becomes a mod job, or the vanilla
    /// job its `job = <id>` borrows (SPELL-01-41, SFSF's type handler writing `spell_job`). A
    /// registration of a line with a vanilla handler without `replace` is refused with a log
    /// line, the way the lead decision records it (per mod, listed, never silent).
    fn adopt_sfsf(&mut self, world: &mut World) {
        let inbox = std::mem::take(&mut self.sh.borrow_mut().sfsf_inbox);
        let mut installed = false;
        for registration in inbox {
            // A registration with job handlers claims the line's job; an on-hit / on-damage /
            // enchant-only one (rock_bullet_reim's vanilla lines) only adds its before handlers.
            let claims_body = registration.on_type.is_some()
                || registration.on_tick.is_some()
                || registration.on_end.is_some();
            let vanilla = sf_game::spells::spell_job(registration.line);
            if claims_body && registration.job.is_some() {
                self.sh.borrow_mut().log.push(format!(
                    "SFSF {}: line {} gives both `job` and job handlers; `job` runs the vanilla \
                     body and takes no on_type/on_tick/on_end",
                    registration.mod_id, registration.line
                ));
                continue;
            }
            if claims_body && vanilla != 0 && !registration.replace {
                self.sh.borrow_mut().log.push(format!(
                    "SFSF {}: line {} has a vanilla handler; set `replace = 1` to replace it                      (the mod list shows the replacement)",
                    registration.mod_id, registration.line
                ));
                continue;
            }
            if let Some(job) = registration.job {
                if job == 0
                    || sf_game::spells::modjobs::ModJobs::is_mod(job)
                    || sf_game::spells::handler_kind(job).is_none()
                {
                    self.sh.borrow_mut().log.push(format!(
                        "SFSF {}: line {} asks for job {}; give a vanilla job id (1..166) this sim \
                         runs",
                        registration.mod_id, registration.line, job
                    ));
                    continue;
                }
                if vanilla != 0 && !registration.replace {
                    self.sh.borrow_mut().log.push(format!(
                        "SFSF {}: line {} is vanilla (job {}); set `replace = 1` to point it at \
                         another job",
                        registration.mod_id, registration.line, vanilla
                    ));
                    continue;
                }
            }
            if claims_body || registration.job.is_some() {
                world.handlers.mod_spells.register(
                    registration.line,
                    &registration.mod_id,
                    vanilla != 0,
                    registration.job,
                );
            }
            // The combat hooks join the event bus as before handlers (`EVENTS-01` §4.2's
            // before chain); the handlers see the phase payload and answer a number.
            let mut events = std::mem::take(&mut self.events);
            for (phase, func) in &registration.on_hit {
                let id = crate::events::EventId::at(usize::from(25 + *phase));
                events.register_before(id, func.clone());
            }
            if let Some(func) = &registration.on_damage {
                events.register_before(crate::events::EventId::at(30), func.clone());
            }
            if let Some(func) = &registration.enchant_chance {
                events.register_before(crate::events::EventId::at(31), func.clone());
            }
            self.events = events;
            self.sfsf_regs
                .borrow_mut()
                .insert(registration.line, registration);
            installed = true;
        }
        // The building family: on_done dispatches at the pump (building.done's after
        // phase), on_entry joins the worker-enter before chain (SFSF-COMPAT 5
        // `building.entry`).
        // The buildings are adopted once (the shared map keeps them; a pump re-runs this
        // without re-registering).
        let buildings: Vec<_> = self
            .sh
            .borrow_mut()
            .sfsf_buildings
            .values()
            .filter(|reg| !self.sfsf_adopted_buildings.contains(&reg.kind))
            .cloned()
            .collect();
        for reg in buildings {
            self.sfsf_adopted_buildings.insert(reg.kind);
            let mut events = std::mem::take(&mut self.events);
            if let Some(func) = &reg.on_done {
                events.register_after(crate::events::EventId::at(13), func.clone());
            }
            if let Some(func) = &reg.on_entry {
                events.register_before(crate::events::EventId::at(14), func.clone());
            }
            self.events = events;
        }
        if installed && !world.handlers.mod_spells.has_hook() {
            world
                .handlers
                .mod_spells
                .install(Some(Box::new(crate::sfsf::SfsfHook {
                    st: Rc::clone(&self.st),
                    sh: Rc::clone(&self.sh),
                    regs: Rc::clone(&self.sfsf_regs),
                })));
        }
    }

    /// The before hook the world calls inside `World::step` (`EVENTS-01` §4.3): it shares this
    /// host's Lua state, so a before handler is the same function an after handler is.
    fn sim_hook(&self) -> Option<Box<dyn sf_game::script_events::EventHook>> {
        (!self.events.before_mask_now().is_empty()).then(|| {
            Box::new(crate::events::SimHook {
                st: Rc::clone(&self.st),
                set: Rc::clone(&self.before),
                sh: Rc::clone(&self.sh),
            }) as Box<dyn sf_game::script_events::EventHook>
        })
    }

    /// Name the scripts that register event handlers (`EVENTS-01` §4.9): virtual keys the install
    /// or a mod's overlay serves (`script/conuserinit.lua`, a mod's own file). They run once, after
    /// the platform's own scripts, at the platform load.
    pub fn set_event_scripts(&mut self, keys: Vec<String>) {
        self.event_scripts = keys;
    }

    /// Run the mod event scripts named by [`ScriptApi::set_event_scripts`] now, once: a platform
    /// load calls it after its own scripts (and after a restored save's machines, so a mod's
    /// registrations are code that comes back on every load - `EVENTS-01` §4.6). The list is
    /// consumed; a second call runs nothing. A failing script is a fault under its own key.
    pub fn run_event_scripts(&mut self) {
        for key in std::mem::take(&mut self.event_scripts) {
            let what = format!("the mod event script {key}");
            let previous = self.sh.borrow_mut().enter_context(what);
            let mut st = self.st.borrow_mut();
            st.set_step_budget(Some(crate::events::MOD_LOAD_STEP_BUDGET));
            let ran = run_file(&self.sh, &mut st, &key);
            st.set_step_budget(None);
            drop(st);
            self.sh.borrow_mut().leave_context(previous);
            if let Err(e) = ran {
                self.sh
                    .borrow_mut()
                    .errors
                    .push((key.clone(), format!("{}: {}", e.kind, e.message)));
            }
        }
    }

    /// Call a mod's UI handler: the Lua function a mod UI document's element names
    /// (`"script": "ui.pause"`, `sf_ui::mod_ui`). The function must be a global the mod's own
    /// script defined; it runs in the same sandboxed state as every mod script and under the
    /// same instruction budget as an event handler (`EVENTS-01` §4.5). Returns the text the
    /// handler returns (shown as a notice), or why it did not run.
    pub fn call_ui_handler(&mut self, name: &str) -> Result<Option<String>, String> {
        let mut st = self.st.borrow_mut();
        // `ui.pause` is the field `pause` of the table `ui`, not a global with a dot in it.
        let mut parts = name.split('.');
        let first = parts.next().unwrap_or(name);
        let mut function = st.get_global(first);
        for part in parts {
            function = match function {
                Value::Table(table) => table.borrow().raw_get(&Value::str(part)),
                _ => Value::Nil,
            };
        }
        if !matches!(function, Value::Function(_)) {
            return Err(format!(
                "no Lua function '{name}': the mod's script must define it"
            ));
        }
        st.set_step_budget(Some(crate::events::HANDLER_STEP_BUDGET));
        let called = call_value(&mut st, &function, Vec::new());
        st.set_step_budget(None);
        match called {
            Ok(values) => Ok(values
                .first()
                .and_then(Value::to_bytes)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .filter(|text| !text.is_empty())),
            Err(e) => Err(format!("{name}: {}", e.message)),
        }
    }

    /// Name the mod add-on definitions of this platform (RESTORE-01, `docs/MODS.md` 4a): the
    /// virtual keys a mod serves (`script/p104/restore_x.lua`) with the position each derives its
    /// private npc id from (`ADDON_NPC_BASE + id`, `sf_mod::ModSet::addon_layers`). Each is a
    /// state-machine definition file like an npc's (`CreateStateMachine`, `BeginDefinition`,
    /// `OnEvent{...}`, ...); it runs at the platform's load, after its own scripts, as a machine
    /// of that id, so it never shares an id with a placed npc. The platform's own scripts are not
    /// touched; with an empty list a load is exactly the plain one.
    pub fn set_addon_scripts(&mut self, keys: Vec<(u32, String)>) {
        self.addon_scripts = keys;
    }

    /// Run the mod add-on definitions named by [`ScriptApi::set_addon_scripts`] (`RESTORE-01-2`).
    /// A fresh platform runs them at the end of [`ScriptApi::load_with`]; a restored one (a
    /// savegame, a map's dump) ran no `load_with`, so the loading screen calls this after the
    /// restored machines, beside the event scripts (`EVENTS-01` §4.6). Two rules differ from the
    /// first load, both because the machine is saved and its code is not:
    /// - the file runs even where its machine came back in the restored table, because its top
    ///   level is code too (globals, helper functions, `Events.On` registrations). Its
    ///   `CreateStateMachine` is **not** called again for that private npc id: the saved machine
    ///   is the add-on's state, and a second one would dispatch the same events twice;
    /// - a layer the restored table has no machine for (switched on after the save was written)
    ///   is built now, over the restored flags and quests.
    ///
    /// The list is consumed; a second call runs nothing. The base definitions run first when the
    /// host lacks them (a restored Lua state that ran no platform script, r69), so the file's
    /// `BeginDefinition` resolves.
    pub fn run_addon_scripts(&mut self) {
        let keys = std::mem::take(&mut self.addon_scripts);
        if keys.is_empty() {
            return;
        }
        let platform = self.sh.borrow().platform;
        self.ensure_base_definitions();
        for (id, key) in keys {
            let npc = ADDON_NPC_BASE.saturating_add(id);
            let create = !self.has_machine(npc);
            self.st
                .borrow_mut()
                .set_step_budget(Some(crate::events::MOD_LOAD_STEP_BUDGET));
            self.run_definition_with(&key, platform, npc, (0, 0), 1.0, create);
            self.st.borrow_mut().set_step_budget(None);
        }
    }

    /// The mod event bus, for a test or the editor's status line.
    pub fn events(&self) -> &crate::events::Bus {
        &self.events
    }

    /// The AI ranker over the registered `ai` handlers (`sf_ai::brain::SpellRank`), for the
    /// host to install on its brains (SFSF-COMPAT B stage 3). `None` until a mod registered
    /// one.
    pub fn sfsf_ai_ranker(
        &self,
        world: &World,
    ) -> Option<std::rc::Rc<dyn sf_ai::brain::SpellRank>> {
        let has_ai = self
            .sh
            .borrow()
            .sfsf_inbox
            .iter()
            .any(|r| r.ai_single.is_some() || r.ai_aoe.is_some())
            || self
                .sfsf_regs
                .borrow()
                .values()
                .any(|r| r.ai_single.is_some() || r.ai_aoe.is_some());
        has_ai.then(|| {
            std::rc::Rc::new(crate::sfsf::SfsfRanker {
                st: Rc::clone(&self.st),
                sh: Rc::clone(&self.sh),
                regs: Rc::clone(&self.sfsf_regs),
                world: std::cell::Cell::new(world as *const World),
            }) as std::rc::Rc<dyn sf_ai::brain::SpellRank>
        })
    }

    /// The player arrives on a platform whose machines came back from its dump, through a portal,
    /// a bindstone or a respawn (SCRIPT-01-T5): the engine sets `gfGDS_PlatformLoaded` as a fresh
    /// platform does (0x008CFA10 with the map-change argument), so the platform machine runs
    /// every `PlatformInitAction` again and `OnPlatformOneTimeEvent` re-arms. Call it after
    /// [`ScriptApi::import_chunks`] on that path only: a user savegame's load leaves the flag as
    /// the save holds it (consumed), or the first-visit actions would replay on every load.
    pub fn platform_entered(&mut self) {
        const FLAG: &str = "gfGDS_PlatformLoaded";
        self.sh
            .borrow_mut()
            .vars
            .set(Scope::Global, FLAG, VarValue::Int(1));
        // The platform's pollers start cold (SCRIPT-01-80, REVISIT-014): the engine's dump holds no
        // client-side answer, no request stamp and no event latch (SCRIPT-01-T2: a retail
        // condition record is `{negated, UpdateInterval, body}`; the cache is "not saved by the
        // engine"), so every poller asks afresh after the arrival. The host's own run state
        // (`ofOpenForcePumpState`) carries them for a savegame's load, which continues as a world
        // that never left; on a map change it would answer from the moment the player left, while
        // the variables kept changing on the other maps (a flag set on map B read stale on map A).
        // This also drops the answer of the flag just written (`VarReset`, SCRIPT-01-T3).
        self.pump.db = crate::pump::DbCache::default();
        // Nor does the dump hold an action that fired and was not yet delivered (SCRIPT-01-T2: "not
        // saved by the engine"): what the machines fired just before the player left is gone with the
        // map's bus (SCRIPT-01-83).
        self.pump.pending.clear();
        let mut sh = self.sh.borrow_mut();
        for node in &mut sh.model.nodes {
            node.cache = None;
            node.stamp = None;
            node.latch = None;
        }
    }

    /// How many fired actions wait for their delivery tick (a diagnostic; zero right after
    /// [`ScriptApi::platform_entered`]).
    pub fn pending_actions(&self) -> usize {
        self.pump.pending.len()
    }

    /// How many cached poller answers the host holds: the client-side database answers and the
    /// conditions with a stored answer (a diagnostic; zero right after
    /// [`ScriptApi::platform_entered`]).
    pub fn cached_answers(&self) -> usize {
        let nodes = self
            .sh
            .borrow()
            .model
            .nodes
            .iter()
            .filter(|n| n.cache.is_some())
            .count();
        nodes + self.pump.db.settled().iter().count()
    }

    /// The load sequence for a new platform. `figures` are the figure slots in ascending slot
    /// order whose owner is set and whose npc id is non-zero, and `objects` the map objects that
    /// carry a script id of their own (SCRIPT-01-04 step 4).
    pub fn load(&mut self, figures: &[FigureScript]) {
        self.load_with(figures, &[]);
    }

    /// [`ScriptApi::load`] with the map objects' own scripts: the `0x1D` records whose fifth word
    /// names a script (`n<id>.lua`), run as a state machine at the object's cell. The tutorial's
    /// whole chain is one of these (`n3358.lua` on the object at (208,248)).
    pub fn load_with(&mut self, figures: &[FigureScript], objects: &[FigureScript]) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let platform = self.sh.borrow().platform;
        // A new platform starts with the engine setting this flag (SCRIPT-01-02).
        self.sh
            .borrow_mut()
            .vars
            .set(Scope::Global, "gfGDS_PlatformLoaded", VarValue::Int(1));
        for file in [
            "script/tool_lua.lua",
            "script/GdsBase.lua",
            "script/GdsRtsCoopSpawnSystem.lua",
            "script/GdsRtsMPAnimalSpawning.lua",
        ] {
            self.run_system(file);
        }
        self.load_script(platform, 0, (0, 0));
        for npc in 2..=22 {
            self.load_script(platform, npc, (0, 0));
        }
        let mut loaded: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
        for f in figures.iter().chain(objects) {
            // One machine per script id: a figure and an object never share one, and a map that
            // places the same id twice runs it once.
            if !loaded.insert(f.npc_id) {
                continue;
            }
            self.load_script(platform, f.npc_id, (f.x, f.y));
        }
        self.pump.effect_names = effect_names(&self.st.borrow().get_global("EffectList"));
        let post = self.st.borrow().get_global("PostScriptLoad");
        if !matches!(post, Value::Nil) {
            let previous = self
                .sh
                .borrow_mut()
                .enter_context("PostScriptLoad (the platform's own hook)");
            if let Err(mut e) = call_value(
                &mut self.st.borrow_mut(),
                &post,
                vec![Value::num(f64::from(platform))],
            ) {
                self.sh.borrow_mut().report_fault(&mut e);
                self.sh
                    .borrow_mut()
                    .errors
                    .push(("PostScriptLoad".to_string(), e.message));
            }
            self.sh.borrow_mut().leave_context(previous);
        }
        // A mod's event scripts (`EVENTS-01` §4.9): their `Events.On` registrations are adopted
        // by the pump's first dispatch, so they see the events of the ticks after the load.
        self.run_event_scripts();
        // The mod add-on definitions (RESTORE-01-2): machines of private npc ids, after everything
        // the platform brought, so their conditions see the platform's own flags and quests.
        self.run_addon_scripts();
        // One load is one moment: repeated failures get their count now, not on a later tick.
        self.sh.borrow_mut().flush_faults(true);
    }

    /// The animals of a fresh free-game or Coop map get their respawn machines (SCRIPT-01-100,
    /// 0x008CEA60): `RtsMPAnimalSpawning(NpcId, X, Y, UnitId)` runs once for each. The script's
    /// machine waits for the animal's death and spawns it again near its place 300 s later.
    ///
    /// The engine asks for this step only when it loads the map itself and the platform is 6666
    /// (0x005B91F0, message 0x1FC8). A savegame brings the machines back with the others, so a
    /// caller that restored a script state does not call this. Returns how many calls succeeded.
    pub fn start_animal_spawns(&mut self, animals: &[AnimalSpawn]) -> usize {
        const NAME: &str = "RtsMPAnimalSpawning";
        if self.sh.borrow().platform != UNLISTED_MAP_PLATFORM || animals.is_empty() {
            return 0;
        }
        let function = self.st.borrow().get_global(NAME);
        if matches!(function, Value::Nil) {
            self.sh
                .borrow_mut()
                .errors
                .push((NAME.to_string(), "the function is missing".to_string()));
            return 0;
        }
        let mut started = 0;
        for a in animals {
            let previous = self
                .sh
                .borrow_mut()
                .enter_context(format!("{NAME} for npc {}", a.npc_id));
            let args = [
                f64::from(a.npc_id),
                f64::from(a.x),
                f64::from(a.y),
                f64::from(a.unit),
            ];
            let ran = call_value(
                &mut self.st.borrow_mut(),
                &function,
                args.into_iter().map(Value::num).collect(),
            );
            match ran {
                Ok(_) => started += 1,
                // The engine asserts and goes on with the next animal.
                Err(mut e) => {
                    let mut sh = self.sh.borrow_mut();
                    sh.report_fault(&mut e);
                    sh.errors.push((NAME.to_string(), e.message));
                }
            }
            self.sh.borrow_mut().leave_context(previous);
        }
        self.sh.borrow_mut().flush_faults(true);
        started
    }

    /// The patch machines the host holds (`run_patch_script`; none is ever saved).
    pub fn patch_machine_count(&self) -> usize {
        self.sh
            .borrow()
            .model
            .machines
            .iter()
            .filter(|m| m.kind == 3)
            .count()
    }

    /// Whether a figure machine (`_NPC_<id>`, machine type 1) exists for `npc`: the lookup the
    /// engine's late loading makes (0x008CF640).
    pub fn has_machine(&self, npc: u32) -> bool {
        self.sh
            .borrow()
            .model
            .machines
            .iter()
            .any(|m| m.kind == 1 && m.npc_id == npc)
    }

    /// The figure events of the pump (SCRIPT-01-06, event 0x0F kind 1): an npc whose figure
    /// appeared and that has **no machine** yet gets `script/p<P>/n<id>.lua` through
    /// [`ScriptApi::load_script`], at the cell the figure appeared on. Shipped maps need it
    /// nowhere (SCRIPT-01-48's census); a mod that spawns an unplaced scripted npc does, and so
    /// does any script that spawns another script's npc. A figure that already has its machine
    /// (a respawn of a placed npc, an imported table) is left alone.
    ///
    /// The engine reaches the same call from its event pre-pass: the figure event carries the npc
    /// id, `0x008CF640` finds no machine for (type 1, npc id), and `LoadScript(type 1, npc id,
    /// pos)` runs before the group trigger (SCRIPT-01-04 step 4, -06). Our figures appear in the
    /// pump's own action step, so the load lands at the end of that pump and the new machine's
    /// `_INIT` fires in the next one - one tick later than the engine; no shipped map reaches it.
    fn load_appeared_scripts(&mut self) {
        let platform = self.sh.borrow().platform;
        if platform == 0 || !self.loaded {
            self.pump.appeared.clear();
            return;
        }
        for (npc, pos) in std::mem::take(&mut self.pump.appeared) {
            if npc != 0 && !self.has_machine(npc) {
                self.load_script(platform, npc, pos);
            }
        }
    }

    /// The npc ids that have a script `script/p<platform>/n<id>.lua` in the paks, ascending
    /// (0 and 2..=22 included when present). An inventory aid: a map's figures decide which of
    /// them a real load runs (SCRIPT-01-04).
    pub fn script_npcs(&self) -> Vec<u32> {
        let platform = self.sh.borrow().platform;
        let prefix = format!("script/p{platform}/n");
        let mut ids: Vec<u32> = self
            .sh
            .borrow()
            .files
            .list(&prefix)
            .iter()
            .filter_map(|p| p.strip_prefix(&prefix)?.strip_suffix(".lua")?.parse().ok())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// The unit ids the loaded scripts' spawn actions name (`CGdsFigureSpawn`'s `AddUnit` list),
    /// ascending and distinct (perf-r68): the figures a script may bring into the world later,
    /// whose models the load reads ahead. Read-only; a spawn of an npc's own unit (`UnitId =
    /// self`, an empty list) is not in it.
    pub fn spawn_units(&self) -> Vec<u16> {
        let sh = self.sh.borrow();
        let mut units: Vec<u16> = sh
            .model
            .nodes
            .iter()
            .filter(|n| n.class == crate::pump::SPAWN_CLASS)
            .flat_map(|n| n.units.iter())
            .filter(|u| u.is_finite() && **u >= 1.0 && **u <= f64::from(u16::MAX))
            .map(|u| *u as u16)
            .collect();
        units.sort_unstable();
        units.dedup();
        units
    }

    /// The platforms that have a script folder (`script/p<id>/`) in the paks, ascending.
    pub fn platforms(install: &Path) -> Result<Vec<u32>, String> {
        let files = ScriptFiles::open(install)?;
        let mut ids: Vec<u32> = files
            .list("script/p")
            .iter()
            .filter_map(|p| {
                let rest = p.strip_prefix("script/p")?;
                rest.split('/').next()?.parse().ok()
            })
            .collect();
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    /// Run a Lua snippet in the platform's state (a debugging and test aid). A failure is
    /// reported to the console like any other failed call (`crate::faults`).
    pub fn eval(&mut self, src: &str) -> Result<Vec<Value>, String> {
        let sh = Rc::clone(&self.sh);
        let previous = sh
            .borrow_mut()
            .enter_context("eval (a host call into the platform's state)");
        let out = sf_lua::run(&mut self.st.borrow_mut(), "eval", src.as_bytes());
        sh.borrow_mut().leave_context(previous);
        match out {
            Ok(values) => Ok(values),
            Err(mut e) => {
                sh.borrow_mut().report_fault(&mut e);
                Err(e.message)
            }
        }
    }

    /// Set a global script flag (`SetGlobalFlagTrue`'s variable) from outside a script: the
    /// harness uses it to reach a cutscene whose begin condition is a quest flag.
    pub fn set_global_flag(&mut self, name: &str, on: bool) {
        self.sh
            .borrow_mut()
            .vars
            .set(Scope::Global, name, VarValue::Int(i64::from(on)));
    }

    /// Set the active player's script flag (`SetPlayerFlagTrue`'s variable, `pf<NAME>`) from
    /// outside a script: the harness opens a gate whose condition is `IsPlayerFlagTrue`.
    pub fn set_player_flag(&mut self, name: &str, on: bool) {
        self.sh
            .borrow_mut()
            .vars
            .set(Scope::Player, name, VarValue::Int(i64::from(on)));
    }

    /// The integer value of a global script variable, by the name the script's helper builds
    /// (`SetGlobalFlagTrue{Name = "X"}` writes `gfX`, `IncreaseGlobalCounter{Name = "X"}` `gcX`;
    /// CAMPAIGN-CHAIN). `None` when the variable has not been set.
    pub fn global_flag(&self, name: &str) -> Option<i64> {
        match self.sh.borrow().vars.get(Scope::Global, name) {
            Some(VarValue::Int(v)) => Some(*v),
            _ => None,
        }
    }

    /// Every global integer variable, by name (the save's `0x07F5` rows with scope 0).
    pub fn global_vars(&self) -> std::collections::BTreeMap<String, i64> {
        let sh = self.sh.borrow();
        sh.vars
            .iter()
            .filter_map(|(scope, name, value)| {
                (*scope == Scope::Global)
                    .then(|| match value {
                        VarValue::Int(v) => Some((name.to_string(), *v)),
                        _ => None,
                    })
                    .flatten()
            })
            .collect()
    }

    fn run_system(&mut self, file: &str) {
        let what = format!("the platform scripts ({file})");
        let previous = self.sh.borrow_mut().enter_context(what);
        let ran = run_file(&self.sh, &mut self.st.borrow_mut(), file);
        self.sh.borrow_mut().leave_context(previous);
        match ran {
            Ok(Some(_)) => {}
            Ok(None) => self
                .sh
                .borrow_mut()
                .errors
                .push((file.to_string(), "missing".to_string())),
            Err(e) => self
                .sh
                .borrow_mut()
                .errors
                .push((file.to_string(), format!("{}: {}", e.kind, e.message))),
        }
    }

    /// `LoadScript(type, npc, pos)`: run `script/p<P>/n<npc>.lua` (a missing file is skipped),
    /// then call the `CreateStateMachine` the file defined.
    fn load_script(&mut self, platform: u32, npc: u32, pos: (u32, u32)) {
        let file = format!("script/p{platform}/n{npc}.lua");
        let kind = if npc == 0 || npc <= 22 { 0.0 } else { 1.0 };
        self.run_definition(&file, platform, npc, pos, kind);
    }

    /// The patch script of a platform (`LoadScript(type 3)`, SCRIPT-01-10, SAVE-01-R13): the
    /// engine runs `script/p<P>/patch.lua` on the first pump after the platform's scripts came
    /// from a file (event 0x1D at 0x008D0FD0; the flag is raised by the script load 0x008CFA10,
    /// which also drops any `_PATCH_` machine the file held). It first writes the two version
    /// counters the patch conditions read: `gcGDS_GameVersion` (the running game's build, 0xA1:
    /// the loader 0x005B9810 passes it) and `gcGDS_SaveGameVersion` (what the loaded file
    /// reports, the word at +0x14 of its stream object: the build that wrote it, draft). The
    /// script registers `GdsGlobalPatchEvents`' repairs, each gated on those counters, as a
    /// machine of type 3 that is never saved. `false` when the platform has no `patch.lua`.
    pub fn run_patch_script(&mut self, save_version: u32) -> bool {
        let platform = self.sh.borrow().platform;
        {
            let mut sh = self.sh.borrow_mut();
            sh.vars.set(
                Scope::Global,
                "gcGDS_GameVersion",
                VarValue::Int(i64::from(GAME_BUILD)),
            );
            sh.vars.set(
                Scope::Global,
                "gcGDS_SaveGameVersion",
                VarValue::Int(i64::from(save_version)),
            );
        }
        let file = format!("script/p{platform}/patch.lua");
        if !self.sh.borrow().files.exists(&file) {
            return false;
        }
        self.run_definition(&file, platform, 0, (0, 0), 3.0);
        true
    }

    /// Run one definition file and call the `CreateStateMachine` it defined with
    /// `(kind, platform, npc, x, y)`; a missing file is skipped.
    fn run_definition(&mut self, file: &str, platform: u32, npc: u32, pos: (u32, u32), kind: f64) {
        self.run_definition_with(file, platform, npc, pos, kind, true);
    }

    /// Run one event script the game does not ship, from its source: the text is an NPC script like
    /// any other (`CreateStateMachine` with a `BeginDefinition` .. `EndDefinition` body), and its
    /// machine joins the running platform's, so its conditions and actions go through the same pump.
    /// The windowed harness plays a small fixture script this way (`setup script_event`). `name` is
    /// what the console calls it. An error is the script's own failure.
    pub fn run_event_script(&mut self, name: &str, source: &[u8]) -> Result<(), String> {
        let platform = self.sh.borrow().platform;
        self.ensure_base_definitions();
        let npc = (EVENT_NPC_BASE..)
            .find(|&n| !self.has_machine(n))
            .unwrap_or(EVENT_NPC_BASE);
        let failed = |api: &Self| api.sh.borrow().errors.len() + api.warnings.len();
        let before = failed(self);
        self.define(name, Some(source), platform, npc, (0, 0), 1.0, true);
        if failed(self) > before || !self.has_machine(npc) {
            return Err(format!("{name} made no state machine"));
        }
        Ok(())
    }

    /// [`ScriptApi::run_definition`] with the `CreateStateMachine` call optional: a restored
    /// platform runs an add-on's file again for its own code but keeps the machine it already
    /// restored (`RESTORE-01-2`, [`ScriptApi::run_addon_scripts`]).
    fn run_definition_with(
        &mut self,
        file: &str,
        platform: u32,
        npc: u32,
        pos: (u32, u32),
        kind: f64,
        create: bool,
    ) {
        self.define(file, None, platform, npc, pos, kind, create);
    }

    /// The body of [`ScriptApi::run_definition_with`]: the definition is the file's own text, or
    /// `source` when the caller holds it.
    #[allow(clippy::too_many_arguments)]
    fn define(
        &mut self,
        file: &str,
        source: Option<&[u8]>,
        platform: u32,
        npc: u32,
        pos: (u32, u32),
        kind: f64,
        create: bool,
    ) {
        let file = file.to_string();
        {
            let mut sh = self.sh.borrow_mut();
            sh.current_npc = npc;
            sh.current_pos = pos;
        }
        if source.is_none() && !self.sh.borrow().files.exists(&file) {
            return;
        }
        // What the console names when anything in this file, or its `CreateStateMachine`,
        // fails: the NPC's own machine (0x008D0750 reports "for NPC %i").
        let what = format!("the state machine of NPC {npc} (platform {platform}, {file})");
        let previous = self.sh.borrow_mut().enter_context(what);
        self.st
            .borrow_mut()
            .set_global("CreateStateMachine", Value::Nil);
        let ran = match source {
            Some(bytes) => {
                run_source(&self.sh, &mut self.st.borrow_mut(), &file, bytes).map(|_| ())
            }
            None => run_file(&self.sh, &mut self.st.borrow_mut(), &file).map(|_| ()),
        };
        if let Err(e) = ran {
            self.sh
                .borrow_mut()
                .errors
                .push((file, format!("{}: {}", e.kind, e.message)));
            self.sh.borrow_mut().leave_context(previous);
            return;
        }
        if !create {
            // The machine came back with the restored table: the file ran for its own code, and
            // calling `CreateStateMachine` would add a second machine of the same npc id.
            self.sh.borrow_mut().leave_context(previous);
            return;
        }
        let machine = self.st.borrow().get_global("CreateStateMachine");
        if machine.is_nil() {
            // A file whose definition is commented out (0x008D0750 logs it and goes on).
            self.sh.borrow_mut().log.push(format!(
                "GDS: Cannot locate function CreateStateMachine ({file})"
            ));
            self.sh.borrow_mut().leave_context(previous);
            return;
        }
        let args = vec![
            Value::num(kind),
            Value::num(f64::from(platform)),
            Value::num(f64::from(npc)),
            Value::num(f64::from(pos.0)),
            Value::num(f64::from(pos.1)),
        ];
        if let Err(mut e) = call_value(&mut self.st.borrow_mut(), &machine, args) {
            // A global the map's own scripts never define (a typo such as `SetGlobalFLagTrue`,
            // or a helper from another revision) raises inside the file's `CreateStateMachine`:
            // the engine logs it and keeps the platform running, so it is a named warning and
            // not a load error (SCRIPT-02-02).
            self.sh.borrow_mut().report_fault(&mut e);
            self.warnings.push(ScriptWarning {
                platform,
                file: file.clone(),
                message: format!("CreateStateMachine: {}", e.message),
            });
        }
        self.sh.borrow_mut().leave_context(previous);
    }
}

/// `EffectList` (effect name -> number) reversed.
fn effect_names(list: &Value) -> std::collections::BTreeMap<u32, String> {
    let Value::Table(t) = list else {
        return std::collections::BTreeMap::new();
    };
    t.borrow()
        .pairs()
        .into_iter()
        .filter_map(|(k, v)| {
            let name = String::from_utf8_lossy(&k.to_bytes()?).into_owned();
            let id = v.as_number()?;
            (id >= 0.0).then_some((id as u32, name))
        })
        .collect()
}

/// One npc of the map's npc table: a unit placement (chunk `0x0C`) whose `+8` word names an npc,
/// with the unit, cell and clan byte it is placed with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NpcPlacement {
    pub npc_id: u32,
    pub unit: u16,
    pub cell: sf_game::Cell,
    pub clan: u8,
}

/// The map's npc table as the spawn constructor resolves against it (0x008D3E00, SCRIPT-01-45):
/// every placement the loader keeps that names an npc, in file order. The engine keeps one entry per
/// npc id (the npc-id map, looked up by 0x006AC960); which placement holds an id a map places twice
/// is unread, so the first one is taken (ours).
pub fn npc_placements_of(doc: &sf_map::MapDocument) -> Vec<NpcPlacement> {
    let mut seen = std::collections::BTreeSet::new();
    doc.views
        .objects
        .iter()
        .filter(|p| !p.is_loader_skipped() && p.w4 != 0)
        .filter(|p| seen.insert(p.w4))
        .map(|p| NpcPlacement {
            npc_id: u32::from(p.w4),
            unit: p.unit_id(),
            cell: sf_game::Cell::new(p.w0, p.w1),
            clan: p.owner_clan().unwrap_or(0),
        })
        .collect()
}

impl ScriptApi {
    /// Give the host the map's npc table (SCRIPT-01-45). The engine resolves a `Spawn` whose
    /// unit is the npc's own (`UnitId = self`), whose X/Y are 0 or whose clan is 0 against the
    /// npc table **when the action is built** - on the freshly placed map - and the resolved
    /// unit travels with the action into the save (retail `MicRaving~AUTOSAVE.sav`: the respawn
    /// of P201's npc 8397, `UnitId = self` in `script/P201/n8397.lua`, is saved with unit 2058).
    /// This host resolves at the spawn, from the npcs it has seen alive; an npc the scripts
    /// vanished before a save (the "born dead" ones, `SpawnOnlyWhen`) is not alive after the load,
    /// so without the table its spawn built nothing while its machine went on as if it had
    /// (Liannon's five portal troops, r68). Npcs already known keep their live record.
    pub fn seed_npc_table(&mut self, placements: &[NpcPlacement]) {
        for p in placements {
            self.pump
                .npc_records
                .entry(p.npc_id)
                .or_insert(crate::pump::NpcRecord {
                    cell: p.cell,
                    unit: p.unit,
                    clan: p.clan,
                    owner: 0,
                    race: 0,
                });
        }
    }

    /// A test fixture: put the machine named `machine` into its state named `state`, as if the
    /// transition into it had just fired (no actions run). The tutorial scenarios use it to start
    /// a stretch of `n3358.lua`'s chain without replaying the stretches before it (r68). A
    /// machine saved mid-transition is committed to the new state. `false` when either name is
    /// unknown.
    pub fn force_state(&mut self, machine: &str, state: &str) -> bool {
        let mut sh = self.sh.borrow_mut();
        let model = &mut sh.model;
        let Some(mi) = model.machines.iter().position(|m| m.name == machine) else {
            return false;
        };
        let target = model.machines.get(mi).and_then(|m| {
            m.states
                .iter()
                .copied()
                // A helper-built state carries its system's prefix (`SSS: ...`): the name is
                // matched at its end, so `Tutorial#4` never takes `Tutorial#40`.
                .find(|&s| {
                    model
                        .states
                        .get(s)
                        .is_some_and(|st| st.name.ends_with(state))
                })
        });
        let Some(target) = target else {
            return false;
        };
        let id = model.states.get(target).map_or(0, |s| s.id);
        if let Some(m) = model.machines.get_mut(mi) {
            m.current = Some(target);
            if let Some(h) = m.header.as_mut() {
                h.words[2] = id;
                h.words[3] = id;
            }
        }
        true
    }

    /// The unit the host resolves an npc's own spawn to (`Spawn{UnitId = self}`), if any.
    pub fn npc_unit(&self, npc_id: u32) -> Option<u16> {
        self.pump.npc_records.get(&npc_id).map(|r| r.unit)
    }
}

/// The figure slots that get a script of their own, in ascending slot order (SCRIPT-01-04 step
/// 4): an owner is set and the npc id is not 0.
pub fn figures_of(world: &World) -> Vec<FigureScript> {
    (1..FIGURE_SLOTS)
        .filter_map(|i| {
            let f = world.figure(i)?;
            (!f.is_free() && f.npc_id != 0).then_some(FigureScript {
                npc_id: f.npc_id,
                x: u32::from(f.cell.x),
                y: u32::from(f.cell.y),
            })
        })
        .collect()
}

/// The animals the respawn step names (0x008CEA60): every figure slot in use whose npc id is not 0
/// and whose race is prey (race flag 4, 0x0066DB10), in slot order, at the cell it stands on.
pub fn animals_of(world: &World) -> Vec<AnimalSpawn> {
    let Some(catalog) = world.rts.catalog.as_ref() else {
        return Vec::new();
    };
    (1..FIGURE_SLOTS)
        .filter_map(|i| world.figure(i))
        .filter(|f| !f.is_free() && f.npc_id != 0 && catalog.prey_races.contains(&f.race))
        .map(|f| AnimalSpawn {
            npc_id: f.npc_id,
            x: f.cell.x,
            y: f.cell.y,
            unit: f.unit_id,
        })
        .collect()
}

/// The map objects that get a script of their own (SCRIPT-01-04): the `0x1D` records whose fifth
/// word's low half names one (`MapObject::script_id`). In the engine these are objects with a
/// script, and the machine runs at the object's cell: tutorial.map's chain is `n3358.lua` on the
/// object at (208,248) (script id 3358), and every campaign map has a few (Greyfell nine).
pub fn object_scripts_of(world: &World) -> Vec<FigureScript> {
    world
        .map_objects
        .iter()
        .filter(|o| o.script_id != 0 && o.script_id <= u32::from(u16::MAX))
        .map(|o| FigureScript {
            npc_id: o.script_id,
            x: u32::from(o.cell.x),
            y: u32::from(o.cell.y),
        })
        .collect()
}
