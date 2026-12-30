// SPDX-License-Identifier: GPL-3.0-or-later
//! The first playable view: `openforce play --map <file.map>` (or `openforce --map <file.map>`).
//!
//! It builds the world the way the engine does (the map, the footprint catalogue from
//! `GameData.cff`, the job table from the paks), steps it at a fixed 10 Hz and draws it in a
//! window through the standard camera (`docs/spec/CAM-01.md`). The loop is `docs/PLAN.md` B.5:
//! real time accumulates, the sim steps while at least one tick is owed, the lag is clamped, and
//! the renderer interpolates between the last two states. The renderer only reads the world; every
//! order and every step happens here.
//!
//! `--headless` renders one frame of the same view offscreen to a PNG instead of opening a
//! window (what CI and the capture tests use).

mod camera;
mod capture;
mod casting;
mod chat;
mod chests;
mod cloak;
mod commands;
mod confirm;
mod ctrlgroups;
mod cursor;
mod devmenu;
pub mod dialog_cam;
mod face;
mod figures;
mod formation;
mod frame_cache;
mod groups;
#[cfg(test)]
mod hurt_walk_tests;
mod infotext;
mod keys;
mod marks;
mod mouse;
pub(crate) mod mp;
mod notices;
mod picking;
mod pickrule;
mod plan_ghosts;
mod plan_warm;
pub(crate) mod pool;
mod queue_row;
mod retier;
mod rts_place;
mod rts_upgrades;
mod rtsplay;
mod scout;
mod selection;
mod settings;
pub mod sound;
pub mod speed;
mod sync;
pub mod targetbar;
#[cfg(test)]
mod tests;
pub mod tick;
mod traces;
mod trade;
pub use traces::Blood;
mod trails;
mod travel;
mod ui_link;
mod voices;
mod walkcam_probe;
mod world;

use self::figures::*;
use self::mouse::*;
use self::picking::*;
pub use self::sound::{AmbientLoop, WorldSfx};
pub use self::world::*;
pub use queue_row::PlanRecord;
pub use rtsplay::{RtsTexts, RtsUi, SelectedObject};
// face2-ingame: the head-asset provider the model loader asks (installed at start, `main`).
pub use self::face::install_head_provider as install_face_heads;

use crate::args::Args;
use crate::cutscene::CameraDirector;
use crate::feedback::{self, BattleCue, FightFx};
use crate::ingame::GameUi;
use crate::looting;
use crate::rundir;
use sf_game::figure::figure_flags;
use sf_game::footprint::FootprintCatalog;
use sf_game::{Archetype, AvatarChoice, Cell, Figure, JobTable, MapGrid, StarterKit, World};
use sf_render::figure_motion::{FigureMotion, MotionInput, Stance};
use sf_render::math::Vec3;
use sf_render::{
    build_live_scene_with, clip_for_cast, clip_time, ground_transform, heading_of_direction, Art,
    ClipClock, ClipKind, LiveArt, MeshUpdate,
};
use sf_render::{
    err, figure_transform, interpolated_position, pick_terrain, run_live, write_png, ErrorKind,
    HeroPose, LiveApp, LiveButton, LiveEvent, LiveFrame, LiveKey, LiveScene, StdCamera, View,
    WindowOptions, ZoomOutcome, R,
};
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::ScriptApi;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The sim tick: 10 Hz (CORE-01).
pub const TICK: Duration = Duration::from_millis(100);
/// The cloak freeze's clock after one more frame of `dt` seconds on a world that stands on `tick`
/// (CAMPAIGN-01-20, portalfx20). The clock is in sim ticks, as the effects' clock always is
/// (EFFECT-01: the sim tick plus the frame's fraction; the records carry their `start`/`end` in
/// ticks), and a freeze starts on the tick the world stands on - not at 0, where every record the
/// sim stamped with its own tick lay in the future and drew nothing. A freeze held on another tick
/// is over: the clock starts again from this one.
pub(crate) fn freeze_clock_after(held: Option<(u64, f64)>, tick: u64, dt: f32) -> (u64, f64) {
    let ticks = f64::from(dt) / TICK.as_secs_f64();
    let start = match held {
        Some((on, clock)) if on == tick => clock,
        _ => tick as f64,
    };
    (tick, start + ticks)
}

/// The effects' clock of a frame, in sim ticks: the freeze's presentation clock while the world
/// still stands on the tick the freeze held, else the sim tick plus the frame's fraction. The
/// first sim tick after a freeze hands the effects back to the sim's clock (portalfx20: the morph
/// leg of a cloaked map change drew the arrival map through the freeze, and a freeze clock that
/// never ended held every effect of that map still until the next load).
pub(crate) fn effect_clock_at(freeze: Option<(u64, f64)>, tick: u64, alpha: f32) -> f64 {
    match freeze {
        Some((held, clock)) if held == tick => clock,
        _ => tick as f64 + f64::from(alpha.clamp(0.0, 1.0)),
    }
}

#[cfg(test)]
mod freeze_clock_tests {
    use super::*;

    #[test]
    fn a_freeze_starts_on_the_worlds_tick_and_counts_ticks() {
        // The world stands on tick 14269 (the owner's Eloni save); one 0.1 s frame is one tick.
        let a = freeze_clock_after(None, 14_269, 0.1);
        assert_eq!(a.0, 14_269);
        assert!((a.1 - 14_270.0).abs() < 1e-6, "{a:?}");
        let b = freeze_clock_after(Some(a), 14_269, 0.05);
        assert!((b.1 - 14_270.5).abs() < 1e-6, "{b:?}");
        // While the world stands still the effects run on the freeze's clock.
        assert!((effect_clock_at(Some(b), 14_269, 0.3) - 14_270.5).abs() < 1e-6);
    }

    #[test]
    fn the_freeze_clock_ends_with_the_first_sim_tick() {
        // The morph leg froze the arrival world on tick 23_550 for 40 frames, then the sim ran.
        let mut freeze = None;
        for _ in 0..40 {
            freeze = Some(freeze_clock_after(freeze, 23_550, 0.1));
        }
        assert!((effect_clock_at(freeze, 23_550, 0.0) - 23_590.0).abs() < 1e-6);
        // The world ticks: the sim's clock again, for the rest of the map's life.
        for tick in [23_551_u64, 23_600, 40_000] {
            let clock = effect_clock_at(freeze, tick, 0.25);
            assert!(
                (clock - (tick as f64 + 0.25)).abs() < 1e-6,
                "{tick}: {clock}"
            );
        }
        // A later freeze on another tick starts from that tick, not from the old clock.
        let again = freeze_clock_after(freeze, 40_000, 0.1);
        assert!((again.1 - 40_001.0).abs() < 1e-6, "{again:?}");
    }

    #[test]
    fn no_freeze_is_the_sim_tick_plus_the_fraction() {
        assert!((effect_clock_at(None, 500, 0.4) - 500.4).abs() < 1e-6);
        assert!((effect_clock_at(None, 500, 7.0) - 501.0).abs() < 1e-6);
    }
}

/// The most real time one frame may add to the accumulator, so a stall cannot spiral.
pub const MAX_LAG: Duration = Duration::from_millis(250);
/// The most sim ticks one frame may run (the dev menu's speed and a stall together); past it the
/// backlog is dropped.
const MAX_STEPS_PER_FRAME: u32 = 64;
/// A frame whose update takes this long (ms) gets a "slow frame" line in the log.
const SLOW_FRAME_MS: f64 = 100.0;
/// The hero: owner 1, unit id 0 (the avatar is not built from the unit table).
pub const HERO_OWNER: u16 = 1;

/// A save or load the keyboard asked for (INPUT-02-KEYS): the shell owns the files, so the game
/// only records the request and the shell reads it with [`Game::take_quick_action`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickAction {
    /// F7: write the quicksave slot.
    Save,
    /// F9: ask whether to read the quicksave slot.
    Load,
    /// The question's OK: read the quicksave slot.
    LoadConfirmed,
    /// F12: open the save window.
    OpenSaveMenu,
    /// F10 (ours): open the load window.
    OpenLoadMenu,
    /// Shift+F12 and Ctrl+P (the debug chords): a PNG of the window, written by the shell.
    Screenshot,
    /// Ctrl+Shift+L (the debug chord): write the shortcut list, by the shell.
    ShortcutList,
}

thread_local! {
    /// The real time this thread's game frames take into their fixed-step accumulator: `None`,
    /// the wall clock; `Some(d)`, exactly `d` a frame, whatever the frame took.
    ///
    /// The unit tests of this binary start with the wall clock stopped (`Some(ZERO)`): they drive
    /// the world with their own `step_once`/`tick` calls, and a frame that ran slow on a loaded
    /// machine added a tick of its own (flake48: three CI runs failed on three different walk
    /// tests that way). A test that wants time to pass sets it with [`set_frame_time`].
    static FRAME_TIME: std::cell::Cell<Option<Duration>> = const {
        std::cell::Cell::new(if cfg!(test) { Some(Duration::ZERO) } else { None })
    };
}

/// Stop this thread's games taking real time into their frames: a smoke run advances the world by
/// its own `tick` calls only, so the frames it plays to click through the menus and the loading
/// screen add no tick of their own, however long they took (a loaded machine added one and the
/// save-and-reload comparisons failed).
pub(crate) fn stop_wall_clock() {
    FRAME_TIME.with(|c| c.set(Some(Duration::ZERO)));
}

/// Test seam: the real time every frame of this thread's games takes (`None`: the wall clock).
/// Returns the previous setting, for a guard to put back.
#[cfg(test)]
pub(crate) fn set_frame_time(time: Option<Duration>) -> Option<Duration> {
    FRAME_TIME.with(|c| c.replace(time))
}

/// The real time a frame takes into the accumulator: the wall clock since `last`, or this
/// thread's fixed frame time.
fn frame_real_time(now: Instant, last: Instant) -> Duration {
    FRAME_TIME
        .with(std::cell::Cell::get)
        .unwrap_or_else(|| now.saturating_duration_since(last))
}

/// The fixed-step accumulator of `docs/PLAN.md` B.5.
#[derive(Clone, Debug)]
pub struct FixedStep {
    tick: Duration,
    max_lag: Duration,
    acc: Duration,
}

impl FixedStep {
    pub fn new(tick: Duration, max_lag: Duration) -> Self {
        Self {
            tick,
            max_lag,
            acc: Duration::ZERO,
        }
    }

    /// Add `elapsed` real time (clamped to the lag limit) and return how many ticks to run now.
    ///
    /// A scenario run's fixed clock (`docs/TESTING.md`) replaces this: the harness says how many
    /// ticks this frame is worth, so the run's tick sequence depends on the script, not on the
    /// machine's frame times. The accumulator stays empty, so the renderer interpolates nothing.
    pub fn advance(&mut self, elapsed: Duration, player_speed: f32) -> u32 {
        let fixed = sf_render::frame_tick_budget();
        if fixed > 0 {
            self.acc = Duration::ZERO;
            // A live playtest session between requests holds the sim still (`--serve`).
            return if crate::scenario::remote_idle() {
                0
            } else {
                fixed
            };
        }
        // The scenario's speed, the dev menu's and the player's game speed (ours): real time runs
        // that many times faster or slower, so more or fewer ticks fall in a frame; the sim's
        // own tick is unchanged.
        self.advance_scaled(
            elapsed,
            crate::scenario::time_scale(),
            devmenu::speed_scale() * player_speed,
        )
    }

    /// [`FixedStep::advance`] on the real-time clock, `elapsed` (clamped to the lag limit) running
    /// `scenario_speed` and then `game_speed` times as fast. The process-wide speeds are read by
    /// `advance` alone, so the unit tests of the step pass their own and no other test's speed
    /// reaches them.
    fn advance_scaled(&mut self, elapsed: Duration, scenario_speed: f32, game_speed: f32) -> u32 {
        self.acc += elapsed
            .min(self.max_lag)
            .mul_f32(scenario_speed)
            .mul_f32(game_speed);
        let mut steps = 0;
        while self.acc >= self.tick && steps < MAX_STEPS_PER_FRAME {
            self.acc -= self.tick;
            steps += 1;
        }
        if steps >= MAX_STEPS_PER_FRAME {
            // The cap was hit (a long stall at a high speed): drop the backlog so it cannot grow.
            self.acc = Duration::ZERO;
        }
        steps
    }

    /// How far into the next tick the renderer is, in `[0, 1)`.
    pub fn alpha(&self) -> f32 {
        (self.acc.as_secs_f32() / self.tick.as_secs_f32()).clamp(0.0, 1.0)
    }
}

/// What the renderer's own copy of the scene holds after a hand-over (PERF-01-SCENE-61): every
/// mesh's vertex and index counts, and the texture count.
#[derive(Clone, Debug)]
struct Handed {
    shapes: Vec<(usize, usize)>,
    textures: usize,
}

/// The game behind the window.
pub struct Game {
    world: World,
    /// Computer players of the sf-ai kind (AI-02): they look and send their commands at every
    /// tick boundary, before the world steps.
    computer: Option<sf_ai::Skirmish>,
    /// What the computer players know of the enemy (`Game.AiKnowledge`, owner decision 11-09
    /// night): fair (their own fog, default) or faithful (the engine's global layer). Read by
    /// `add_computer` and by an options change; the seats read the skirmish's copy each step.
    ai_knowledge: sf_ai::Knowledge,
    /// The honest campaign player (H15): the walker's planner and tactics (`sf-walk`) driving the
    /// hero through the player's commands while the window shows the walk. `None` for a normal
    /// game.
    aiwalk: Option<crate::aiwalk::AutoPlayer>,
    live: LiveScene,
    /// What the fog of war cloaks in the drawn world (FOG-01, `play/cloak.rs`).
    fog_cloak: cloak::Cloak,
    /// The leaf effect each gate object kind draws (ScriptApi::gate_leaf_names), read from the
    /// base scripts once they run; the scene derives every gate's leaf from it and the object's
    /// own kind (O2-11).
    gate_leaf_names: std::cell::RefCell<std::collections::BTreeMap<u16, String>>,
    camera: StdCamera,
    hero: u16,
    /// The figure rings of the last marks pass: the scene draws them as tori
    /// (UI-01-299).
    scene_rings: Vec<sf_render::effects::GroundRing>,
    /// The names over what the pointer marks, on their way in and out (UI-01-339).
    highlights: sf_render::marks::Highlights,
    highlight_marks: marks::HighlightMarks,
    /// Where each figure is drawn and which way it faces (FIG-JOB-T7).
    motions: BTreeMap<u16, FigureMotion>,
    /// The line the close-up walk draws the hero on (CAM-01-14, ours): set when the walk order
    /// is issued, cleared when that leg ends.
    walk_guide: Option<camera::WalkGuide>,
    /// The side (left = true) the close-up walk is steering to while it rounds an obstacle
    /// (ours, `third_person_walk`): kept between the steer's legs so the veer does not flip from
    /// frame to frame, dropped when the view's line is open again or the key comes up.
    walk_evade: Option<bool>,
    /// The held close-up walk ends at its aim: the line ahead is closed.
    walk_ending: bool,
    /// How far off its motion curve the avatar is drawn (the close-up walk's line, CAM-01-14).
    walk_pull: camera::WalkPull,
    /// The aim of a steer's leg left running when the steer ended at an obstacle: the key
    /// release still has to stop it.
    walk_left: Option<Cell>,
    /// The drawn hero, sampled once a tick for the scenario probes `hero.drawn_step*` (ours).
    hero_steps: camera::DrawnSteps,
    /// The sim time (ticks) of the last frame's figure placement, for the turn rate.
    motion_clock: f64,
    poses: BTreeMap<u16, PoseState>,
    /// The movie libraries' variant seeds (0x008AEDD0; the drawing's, not the sim's).
    movie_seeds: sf_render::MovieSeeds,
    /// One full pose pass is wanted on the next frame: a cutscene began, and the scene it cuts
    /// to may be far from the game camera — every animation clip it will show must be loaded
    /// before its first frame is drawn, not hitched in later (the owner's round-33 freeze).
    pose_all: bool,
    /// A scenario capture is pending: this frame settles the HUD's bust pictures after the
    /// frame's own step is chosen, before the HUD is painted (r47).
    capture_settle: bool,
    /// This game has handed a frame to the renderer (the weather's tick gap is then its own
    /// run of ticks, [`LiveFrame::weather_origin`]).
    drawn_before: bool,
    started: Instant,
    fixed: FixedStep,
    /// The player's game speed (ours, CORE-01-15): 1x with every new game.
    speed: speed::GameSpeed,
    /// The speed this frame runs at (1x while the game is held or a scene plays).
    speed_now: f32,
    last: Instant,
    held: Held,
    cursor: Option<(f32, f32)>,
    focused: bool,
    middle_down: bool,
    /// The right button, while it is down.
    right: Option<RightPress>,
    /// Right and left went down together: the left release returns the look to a scroll.
    left_chord: bool,
    /// Numpad 0's sticky forward walk of the shoulder view (INPUT-02-07; the engine's latch
    /// 0x364 beside the forward flag 0x334 of `CUiGame` 0x0099FEA0).
    walk_lock: bool,
    /// Where the primary button went down in the world (a click selects on release).
    left_press: Option<(f32, f32)>,
    /// The ground point under that press: while the rectangle is open its start stays on it, so
    /// a moving camera stretches the rectangle (INPUT-01-37; `None` on the sky).
    left_anchor: Option<Vec3>,
    /// The pointer has left the click slack since the press: the drag is a rectangle from here
    /// to the release, wherever the pointer is then.
    left_dragging: bool,
    /// The last figure a click selected, with where and the sim tick: a second click on it within
    /// `input.double_click_ticks` and `input.select_slack` is a double click and takes every figure
    /// of its unit nearby (ours; INPUT-01-12's original has no double click).
    last_click: Option<(u16, (f32, f32), u64)>,
    /// The figures the player has selected, in the order they were picked (INPUT-01-12).
    selection: Vec<u16>,
    /// The figures a tick took out of the selection because they died, with the place each held:
    /// one that is alive again goes back there (r63, `Game::prune_selection`).
    revive_selection: Vec<(usize, u16)>,
    /// Fallen heroes whose command-group entries wait for a re-summon, and how many of the sim's
    /// hero events were already read (r66, `Game::ctrl_group_refollow`).
    hero_refollow: selection::HeroRefollow,
    /// The selection's groups as the multi-selection panel shows them (UI-01-46).
    groups: Vec<groups::SubGroup>,
    /// The settings the game last applied (the options dialog edits a copy).
    settings: sf_ui::Settings,
    /// The allied-auras rule the world was built with and the row value at that moment
    /// (`Game::keep_allied_auras`): a loaded save's stored rule, or the rule a map change keeps,
    /// wins over the player's current row until the player moves the row.
    loaded_allied_auras: Option<(i32, bool)>,
    /// The order-stagger value a multiplayer world plays (ours, PERF-01-STAGGER-18, owner 11-24):
    /// the host's setting (a fresh session) or the save's own (a checkpoint). `None` in a single
    /// game, where the player's `Game.OrderStagger` row decides; a peer's row never moves a
    /// session, so all peers keep the host's world (MP-01).
    order_stagger_host: Option<bool>,
    /// The host's "Formations fight on the way" in a network session (FORMATION-01-11).
    formation_fight_host: Option<bool>,
    /// The key bindings the player's settings give (INPUT-02-KEYS): a physical key plus the held
    /// modifiers is looked up here, never matched against a hard-coded key.
    keymap: sf_ui::KeyMap,
    /// Pause (P, INPUT-02-KEYS): the sim stands still while it is on (the pause overlay is not
    /// drawn yet; the HUD shows a notice).
    paused: bool,
    /// The window has no focus (ROBUST-01-05): the engine runs no frame at all while the app is
    /// inactive, so the sim stands still and its clock does not run. Separate from the pause key's
    /// flag: the player set that one, and only it shows the pause banner.
    inactive: bool,
    /// A save or load the keyboard asked the shell for (F7, F9, F12).
    quick: Option<QuickAction>,
    /// Sim ticks the open menu held back (the scenario probes read it).
    menu_paused_ticks: u64,
    /// The six control groups of the keyboard (INPUT-01-13).
    ctrl_groups: Vec<Vec<u16>>,
    last_group_key: Option<(usize, ctrlgroups::GroupKeyEffect)>,
    /// The digit key that picked a dialog answer on its key-down: its key-up must not fall
    /// through to the control groups (INPUT-01-13 acts on key-up).
    dialog_digit: bool,
    /// The live figure under the cursor (hover marker and health bar).
    hover: Option<u16>,
    /// The pointer questions this drawn frame already answered: the pick, the ground cell and
    /// the buildings and deposits there, plus the frame's footprint and building-height tables
    /// (`play/frame_cache.rs`, ours - perf16). Empty between frames.
    frame_caches: std::cell::RefCell<frame_cache::FrameCache>,
    /// The figure last pointed at in the world, the spell bars' target while the pointer is on
    /// the HUD (QUICKSPELL-01).
    bar_latch: Option<u16>,
    /// Damage numbers, who is in a fight and the sounds the fight asks for.
    fx: FightFx,
    /// The world's sounds (work strokes, footsteps) and the ambience the map asks for.
    sound_fx: sound::SoundFx,
    /// The bindstone binds still playing their `MonumentBind` burst (worldfx-r47): the
    /// monument's object id and the sim tick the bind happened at. Fed from the RTS events
    /// each tick; the effects frame plays the burst for the effect's own seconds.
    bind_fx: BTreeMap<u16, f64>,
    /// The blows each monument slot has taken since it was last claimed or reset (ours, render
    /// only): object id -> damage. `Monument::power` carries both the slot's wound and the rune
    /// power a claim writes and a production spends, so it cannot say on its own whether a stone
    /// burns; this counts what the `MonumentHit` events report and is cleared when the slot is
    /// reset or marked lost (RTS-01-66).
    monument_damage: BTreeMap<u16, u16>,
    /// The blows that hurt a figure recently, for the blood spray (EFFECT-02-09): the victim's
    /// slot and the sim tick the blow landed at. Fed from the tick's `GameEvent::FigureHurt`
    /// events (the engine's events 5/0x19/0x1F, 0x006F4A57); kept for [`BLOOD_KEEP_TICKS`] and
    /// played for the engine's 1 s window. Client-side only - no sim state, no hash.
    hit_fx: Vec<(u16, u64)>,
    /// The chest the hero is walking to, and the tick the walk is given up at.
    chest_order: Option<(usize, u64, u16)>,
    /// The corpse a selected figure is walking to (slot), the tick the walk is given up at, and
    /// the walker (O5-28, LOOT-01-20).
    corpse_order: Option<(u16, u64, u16)>,
    /// The merchant the hero is walking to (figure slot) and the tick the walk is given up at.
    trade_order: Option<(u16, u64)>,
    /// The height of a model figure's head above its feet, world units, by slot.
    heads: BTreeMap<u16, f32>,
    /// Each map chest's mesh bounds in game space (min, max) by its index in the chest list:
    /// the chest's hit volume and the place of its ring (set_chests).
    chest_boxes: Vec<Option<([f32; 3], [f32; 3])>>,
    /// Whether the edge of the window scrolls the view: the command line allows it
    /// (`border_scroll_allowed`) and the setting `BorderScroll` is on.
    border_scroll: bool,
    border_scroll_allowed: bool,
    /// The camera tracks the moving hero (H15's recording): the standard camera keeps its angle
    /// and distance and follows the avatar. Off by default (the player's own camera).
    follow_hero: bool,
    /// `BorderScrollSpeed` and `RMBScroll` of the options (INPUT-01-16).
    border_speed: f32,
    rmb_scroll: bool,
    /// The host reported raw mouse travel since the last right or middle press: the drag takes
    /// its deltas from [`LiveEvent::Motion`], not from the pointer's own position (INPUT-01-24).
    raw_motion: bool,
    /// The shine-through setting (ours, UI-01): every unit's faint silhouette draws (its
    /// side's tint: own green, neutral yellow, hostile red — worldfx-r47);
    /// through trees and buildings so they stay detectable. On by default (subtle).
    shine_through: bool,
    /// Ragdoll corpses (H9, ours): a drawing choice that never reaches the sim.
    ragdolls: bool,
    /// Facial animation (ours, faceF1-r41): the speaker's lipsync and the blinks; render only.
    face: face::FaceDirector,
    /// The dialog camera's shot/countershot cut state (dialog-r44; round 47: hard cuts).
    dialog_shots: dialog_cam::DialogShots,
    /// The dialog camera's eye and forward while it owns the view: what the player's camera
    /// returns from when the dialog closes (DIALOG-01-09).
    dialog_eye: Option<(Vec3, Vec3)>,
    /// HD models (ASSETS-03, ours): draw the subdivided meshes in the curated folder's
    /// `models_hd/*.glb` instead of the shipped `.msb` when one exists. A drawing choice
    /// that never reaches the sim; it switches `sf_render::hd_models` for the next map load.
    hd_models: bool,
    exit: bool,
    view: View,
    viewport: (u32, u32),
    title_clock: Instant,
    frames_since_title: u32,
    /// The map's Lua scripts, pumped once per tick after the world steps (SCRIPT-01-08).
    script: Option<ScriptApi>,
    ticks_run: u64,
    /// The HUD and the dialog window (the shell attaches it; `openforce play` has none).
    ui: Option<GameUi>,
    /// What each live figure's mesh was built for, by slot: its unit id and the equipment it was
    /// dressed with. A slot a later figure took over (a script spawn into a freed corpse's slot)
    /// or whose outfit changed (the hero equipping an item) is not drawn with the old mesh.
    drawn_as: BTreeMap<u16, (u16, [u16; 16])>,
    /// The scripted cutscene camera and the dialog shot (CUTSCENE-01).
    director: CameraDirector,
    /// Escape during a cutscene: run the sim ahead until it ends (ours; the original has no
    /// skip, CUTSCENE-01-09).
    skip_cutscene: bool,
    /// The art figures that appear later are dressed from, and the hero's look.
    figure_art: Option<(Art, sf_render::HeroLook)>,
    /// The tick a figure last got a new node; the renderer is rebuilt once the spawns settle.
    scene_changed: Option<u64>,
    /// The Texture quality the scene's textures were last made for: `(HD tier, Low)`. `None`
    /// until the first [`Game::apply_settings`]; a later change sets [`Game::retier_due`]
    /// (texswap36).
    texture_tier: Option<(bool, bool)>,
    /// The Texture quality changed in play: the next scene hand-over first makes the scene's
    /// streamed textures and ground follow the new tier ([`Game::retier_scene`]).
    retier_due: bool,
    /// The switch moved the HD tier, so the ground layers are other files too.
    retier_ground: bool,
    /// The worker that resolves the scene's textures and builds the ground at the new tier, and
    /// the batches it found, while a switch is under way (`play/retier.rs`).
    retier_job: Option<retier::RetierJobRx>,
    retier_work: Option<retier::RetierWork>,
    /// What the last in-play tier switch changed (the probes read it).
    last_retier: Option<sf_render::RetierReport>,
    /// What the renderer's own copy of the scene holds, after the last hand-over: a later change
    /// hands over only its growth (PERF-01-SCENE-61). `None`: the next hand-over is a whole scene.
    handed: Option<Handed>,
    /// Terrain vertices to re-upload after a building placed in play flattened its footprint
    /// (0x006D6FB0; `LiveScene::patch_terrain`).
    terrain_patches: Vec<sf_render::MeshUpdate>,
    /// The spell the cast tool holds (INPUT-01-08): chosen on the spell bar, cast by the next
    /// left click on a figure.
    armed: Option<u16>,
    /// The figure the armed spell is cast by: a summoned hero chosen in the quick bar's hero
    /// column (UI-01-73); `None` is the avatar (the spell bar's slots).
    armed_caster: Option<u16>,
    /// The command strip's click tool (Move, Attack, Patrol; H10, ours).
    command_tool: Option<sf_ui::CommandMode>,
    /// The RTS selection, the plan being placed and the claim on the way (RTS-01).
    rts: RtsUi,
    /// The selected building's rendered portrait (r48) and the kind it was made for; rendered
    /// on its own worker, a build's rasterisation must not sit on the frame. The picture is
    /// shared behind an `Arc`, so the per-tick panel hand-off copies a handle, not the pixels.
    building_portrait_worker: sf_ui::bustjob::BustWorker,
    building_portraits: std::collections::BTreeMap<u8, std::sync::Arc<sf_render::hud::Surface>>,
    /// The selected monument's or bindstone's rendered picture (UI-01-R28-monsel-1), by its
    /// engine object kind (0x301, 0x303..=0x309): the stone's own model, made on the same
    /// worker as a building's portrait.
    monument_portraits: std::collections::BTreeMap<u16, std::sync::Arc<sf_render::hud::Surface>>,
    /// The kinds a portrait was asked for, and when.
    building_portrait_asked: std::collections::BTreeMap<u8, std::time::Instant>,
    /// The monument kinds a picture was asked for, and when.
    monument_portrait_asked: std::collections::BTreeMap<u16, std::time::Instant>,
    /// Counts the building pictures that arrived: the panel's detail key sees a new picture by
    /// this, not by the `Arc`'s address (B1).
    building_portrait_rev: u64,
    /// The monument queue's portraits, by (figure, size): a worker waits several seconds and its
    /// picture is the same every tick.
    production_portraits: std::cell::RefCell<BTreeMap<(u16, u32), sf_render::hud::Surface>>,
    /// The hero monument buttons' faces, by the rune item on the board place and the size.
    hero_slot_portraits: std::cell::RefCell<BTreeMap<(u16, u32, u64), sf_render::hud::Surface>>,
    /// The visual effects (EFFECT-01), when the install's effect scripts loaded.
    effects: Option<std::sync::Arc<crate::effects_view::EffectsView>>,
    /// What the per-tick sync keeps: deposits, splashes, the script host's view of the client.
    sync: sync::WorldSync,
    /// The ground traces' memory (TRACES-01, ours): drawing only.
    traces: traces::Traces,
    /// The `.map` this game runs (the shell's saves and the map change name it).
    map: PathBuf,
    /// The change-map request a portal arrival raised (CAMPAIGN-01-05); the shell rebuilds the
    /// world on the portal's platform and clears it.
    map_change: Option<sf_game::MapChange>,
    /// A bind point the travel window chose on another map (CAMPAIGN-01-14): the shell changes the
    /// map to its platform and puts the avatar on its cell.
    bind_travel: Option<sf_game::BindPoint>,
    /// A final cutscene's `EndGame` action (command 0x1FC0, PLAY-01-12): the shell plays the
    /// slot's extro and returns to the menu.
    end_game: bool,
    /// The map-change cloak (CAMPAIGN-01-20 draft): a scripted camera flight the shell hands
    /// over, played during the transition while the world stands still or as the player arrives.
    cloak: Option<CloakFlight>,
    /// The cloak freeze's presentation clock (CAMPAIGN-01-20 review): the world stands still
    /// while the load builds the next map, but the freeze's frames draw live and the portal's
    /// own effect keeps playing — on this clock, not the sim tick's. `(tick, clock)`: the sim
    /// tick the freeze held and the clock in ticks (it starts there). It counts only while the
    /// world still stands on that tick ([`effect_clock_at`]): the moment the sim ticks again the
    /// effects are back on the sim's clock (portalfx20: the morph leg drew the arrival map
    /// through the freeze, and the frozen clock outlived it for the map's whole life).
    freeze_clock: Option<(u64, f64)>,
    /// The maps the player has been to or holds a bind point on: what the quest book may name
    /// (ours, HINTS-01-04).
    known_maps: BTreeMap<u32, travel::KnownMap>,
    /// The database the maps' translated names are read from.
    map_texts: Option<std::sync::Arc<sf_data::Database>>,
    /// Which scripts solve which quest, read in the background (the shell's, HINTS-01-04).
    quest_scan: Option<sf_scriptapi::questmaps::Solved>,
    /// The line's inputs, built once the read is done, with the text language they are in.
    quest_maps: Option<(u8, std::sync::Arc<sf_ui::quest_maps::QuestMaps>)>,
    /// The maps the dev menu offers: the campaign platforms whose `.map` the install has, with
    /// their readable names (the shell fills it; J2 item 5).
    dev_maps: Vec<(u32, String)>,
    /// A dev-menu "travel to map" request (J2 item 6): the shell changes the map to this platform
    /// and puts the avatar on the map's first start point.
    dev_travel: Option<u32>,
    /// The named places of each platform's map (chunk `0x37`) with their texts, for the
    /// bindstones' own names in the travel window (UI-01-72).
    bind_labels: BTreeMap<u32, (sf_game::BindLabels, BTreeMap<u16, String>)>,
    /// Whether a change request is acted on: the campaign shell reads it and switches the map;
    /// the bare `openforce play` view has no next map and walks on.
    campaign: bool,
    /// The death screen (CAMPAIGN-01-16): `None` while the avatar lives.
    post_mortem: Option<PostMortem>,
    /// The camera as it was when the death camera took over; restored on the respawn (the
    /// engine's camera `Restore`).
    camera_before_death: Option<StdCamera>,
    /// The developer menu (Ctrl+Insert; ours, `docs/DEVMENU.md`).
    devmenu: devmenu::DevMenu,
    /// The long-run probe (`OPENFORCE_PROFILE`, perf2-r39): `None` unless asked for.
    longrun: Option<crate::perf_probe::LongRun>,
    /// The poses the frame held back for the window's late ask (`figures::LatePose`).
    late_poses: Vec<figures::LatePose>,
    /// The window thread's frame number (the commands' recording stamp).
    frame_no: u64,
    /// The answers the sim gave this frame, by recording frame.
    answers: Vec<sf_game::Applied>,
    /// A multiplayer free game's lockstep session (MP-01-20b): the player's commands go
    /// through it and a tick runs only when every peer's are in. `None` in a single game.
    mp: Option<mp::MpPlay>,
    /// Whether this world is one peer of a lockstep session (MP-01-20b): a free game started as a
    /// network game, whether or not a lobby socket could attach. Session setup sets it before the
    /// first `apply_settings` (`keep_session`); the rules that must not differ by a peer's row
    /// read it instead of this player's settings (owner 2026-11-28, the avatar's auto-attack).
    session: bool,
    /// The chat line being typed in a session (NET-02, INPUT-02-06: Enter opens the chat):
    /// `None` while the field is closed.
    chat_input: Option<String>,
    /// The channel the chat field was opened on (MP-01-30).
    chat_channel: mp::ChatChannel,
    /// The lines the chat window shows now (UI-01-221).
    chat_lines: chat::ChatLines,
    /// This window's info text box in a session (UI-01-361): the world keeps the scripts' state
    /// on the tick schedule, this copy is timed by the window's speech, Enter and clicks.
    info_box: sf_game::InfoText,
    /// Whether the player-list panel is shown (NET-02, INPUT-02-06: `L` toggles it).
    player_list: bool,
}

/// The post-mortem screen of CAMPAIGN-01-16: the tick the avatar died, whether the screen has
/// sent its `0xFF1` request, the corpse the death camera orbits, and the objects around it that
/// the camera must not sit behind.
#[derive(Clone, Debug)]
struct PostMortem {
    since: u64,
    asked: bool,
    cell: Cell,
    /// The corpse's drawn position (renderer space): the point the orbit looks at.
    look: [f32; 3],
    /// The world AABBs of the object nodes near the corpse (the camera's obstruction test).
    blockers: Vec<CameraBlocker>,
}

/// One object the death camera must not sit behind: a world AABB in the renderer's space (y up),
/// gathered once when the avatar dies.
#[derive(Clone, Copy, Debug)]
struct CameraBlocker {
    min: Vec3,
    max: Vec3,
}

/// How far in front of an obstruction the death camera's eye stops.
pub const DEATH_CAMERA_CLEARANCE: f32 = 0.6;

/// Ticks without a new figure before the renderer is rebuilt for the new nodes (a spawn group
/// arrives one unit per tick; one rebuild per burst).
const SCENE_SETTLE_TICKS: u64 = 5;

/// How long a blow stays in the blood list: the engine's 1 s effect window (0x007D9660's spawn,
/// 0x00883BD0) plus a tick of slack for the frame's fraction (EFFECT-02-09).
const BLOOD_KEEP_TICKS: u64 = 12;

/// The death camera's orbit (CAMPAIGN-01-16, F2): the engine's dog-food mode (0x007E4280, set by
/// `Camera:ScriptAvatarIsDogFood`) turns an eye direction about the vertical by `0.5 rad` per
/// second, sets its height component to `0.7` before every normalisation, and puts the eye `10`
/// away from the killed avatar's position along it. Left to settle that direction is
/// `(0.714 cos, 0.714 sin, 0.7)`: radius `10 * sqrt(0.51)` and height `7.0`. (The Lua's own
/// `RotateCameraAroundNpc` keys are commented out in `GdsCameraHelper.lua`, so `Radius = 8`,
/// `Height = 5` and `Speed = 1.5` never reach the camera.)
pub const DEATH_CAMERA_RADIUS: f32 = 7.14;
pub const DEATH_CAMERA_HEIGHT: f32 = 7.0;
/// One turn at 0.5 rad/s.
pub const DEATH_CAMERA_TURN_SECONDS: f32 = std::f32::consts::TAU / 0.5;

impl Game {
    /// The live scene this game draws (for the scenario probes: the portrait checks read the
    /// figures' models from it).
    pub fn live_scene(&self) -> &LiveScene {
        &self.live
    }

    pub fn new(world: World, live: LiveScene, hero: u16, border_scroll: bool) -> Self {
        let cell = avatar_place(&world, hero).unwrap_or_default();
        let camera = StdCamera::at_cell(cell.x, cell.y);
        let view = camera.view(&live.heights);
        let motions = world
            .figures()
            .map(|(i, f)| (i, FigureMotion::at((f.cell.x, f.cell.y), f.direction)))
            .collect();
        let now = Instant::now();
        let drawn_as = live
            .figures
            .iter()
            .filter_map(|fig| {
                world
                    .figure(fig.index)
                    .map(|f| (fig.index, (f.unit_id, f.equipment)))
            })
            .collect();
        let heads = live
            .figures
            .iter()
            .filter_map(|fig| {
                let model = live.models.get(fig.model?)?;
                let top = model
                    .pose(None, 0.0, 0.0)
                    .iter()
                    .map(|v| v.position[1])
                    .fold(f32::MIN, f32::max);
                (top.is_finite() && top > 0.0).then_some((fig.index, top))
            })
            .collect();
        Self {
            computer: None,
            ai_knowledge: sf_ai::Knowledge::Fair,
            aiwalk: None,
            world,
            live,
            camera,
            hero,
            motions,
            walk_guide: None,
            walk_evade: None,
            walk_ending: false,
            walk_pull: camera::WalkPull::default(),
            walk_left: None,
            hero_steps: camera::DrawnSteps::default(),
            motion_clock: 0.0,
            poses: BTreeMap::new(),
            movie_seeds: sf_render::MovieSeeds::default(),
            started: now,
            fixed: FixedStep::new(TICK, MAX_LAG),
            last: now,
            held: Held::default(),
            cursor: None,
            focused: true,
            middle_down: false,
            right: None,
            left_chord: false,
            walk_lock: false,
            left_press: None,
            left_anchor: None,
            left_dragging: false,
            last_click: None,
            selection: Vec::new(),
            revive_selection: Vec::new(),
            hero_refollow: selection::HeroRefollow::default(),
            groups: Vec::new(),
            settings: sf_ui::Settings::defaults(),
            loaded_allied_auras: None,
            order_stagger_host: None,
            formation_fight_host: None,
            keymap: sf_ui::KeyMap::defaults(),
            paused: false,
            speed: speed::GameSpeed::default(),
            speed_now: 1.0,
            inactive: false,
            quick: None,
            menu_paused_ticks: 0,
            ctrl_groups: vec![Vec::new(); ctrlgroups::SLOTS],
            last_group_key: None,
            dialog_digit: false,
            hover: None,
            scene_rings: Vec::new(),
            highlights: sf_render::marks::Highlights::default(),
            highlight_marks: marks::HighlightMarks::default(),
            frame_caches: std::cell::RefCell::new(frame_cache::FrameCache::default()),
            bar_latch: None,
            fog_cloak: cloak::Cloak::default(),
            gate_leaf_names: std::cell::RefCell::new(std::collections::BTreeMap::new()),
            fx: FightFx::default(),
            sound_fx: sound::SoundFx::default(),
            bind_fx: BTreeMap::new(),
            monument_damage: BTreeMap::new(),
            hit_fx: Vec::new(),
            chest_order: None,
            corpse_order: None,
            trade_order: None,
            heads,
            chest_boxes: Vec::new(),
            border_scroll,
            border_scroll_allowed: border_scroll,
            follow_hero: false,
            border_speed: sf_config::f32(sf_config::camera::BORDER_SCROLL_SPEED),
            rmb_scroll: true,
            raw_motion: false,
            shine_through: true,
            ragdolls: false,
            face: face::FaceDirector::new(),
            dialog_shots: dialog_cam::DialogShots::default(),
            dialog_eye: None,
            hd_models: false,
            exit: false,
            view,
            viewport: (1280, 720),
            title_clock: now,
            frames_since_title: 0,
            script: None,
            ticks_run: 0,
            ui: None,
            drawn_as,
            director: CameraDirector::default(),
            skip_cutscene: false,
            pose_all: false,
            capture_settle: false,
            drawn_before: false,
            figure_art: None,
            rts: RtsUi::default(),
            building_portrait_worker: sf_ui::bustjob::BustWorker::new(),
            building_portraits: std::collections::BTreeMap::new(),
            monument_portraits: std::collections::BTreeMap::new(),
            building_portrait_asked: std::collections::BTreeMap::new(),
            monument_portrait_asked: std::collections::BTreeMap::new(),
            building_portrait_rev: 0,
            production_portraits: std::cell::RefCell::new(BTreeMap::new()),
            hero_slot_portraits: std::cell::RefCell::new(BTreeMap::new()),
            scene_changed: None,
            texture_tier: None,
            retier_due: false,
            retier_ground: false,
            retier_job: None,
            retier_work: None,
            last_retier: None,
            handed: None,
            terrain_patches: Vec::new(),
            armed: None,
            armed_caster: None,
            command_tool: None,
            effects: None,
            sync: sync::WorldSync::default(),
            traces: traces::Traces::default(),
            map: PathBuf::new(),
            map_change: None,
            bind_travel: None,
            end_game: false,
            cloak: None,
            freeze_clock: None,
            known_maps: BTreeMap::new(),
            map_texts: None,
            quest_scan: None,
            quest_maps: None,
            dev_maps: Vec::new(),
            dev_travel: None,
            bind_labels: BTreeMap::new(),
            campaign: false,
            post_mortem: None,
            camera_before_death: None,
            devmenu: devmenu::DevMenu::default(),
            longrun: crate::perf_probe::profiling().then(crate::perf_probe::LongRun::new),
            late_poses: Vec::new(),
            frame_no: 0,
            answers: Vec::new(),
            mp: None,
            session: false,
            chat_input: None,
            chat_channel: mp::ChatChannel::All,
            chat_lines: chat::ChatLines::default(),
            info_box: sf_game::InfoText::default(),
            player_list: false,
        }
    }

    /// Run this game as one peer of a lockstep session (MP-01-20b; the shell's multiplayer
    /// start).
    pub(crate) fn set_mp(&mut self, session: mp::MpPlay) {
        self.mp = Some(session);
        self.session = true;
    }

    /// Mark the world as one peer of a lockstep session before its settings apply (the shell's
    /// install): a free game started as a network game is a session even when no lobby socket
    /// attached (`MP-01-20b`; the "runs alone" line).
    pub(crate) fn keep_session(&mut self, session: bool) {
        self.session = session;
        // A resumed checkpoint's world arrives before this flag: the window's box starts on the
        // text the world has shown, in this window's language (UI-01-361).
        if session && self.info_box == sf_game::InfoText::default() {
            let mut info = self.world.info_text.clone();
            if let Some(ui) = self.ui.as_ref() {
                let line = |l: &mut sf_game::InfoLine| {
                    if !l.text.is_empty() {
                        l.text = ui.script_text(&l.tag, &l.text);
                    }
                };
                line(&mut info.shown);
                info.queue.iter_mut().for_each(line);
            }
            self.info_box = info;
        }
    }

    /// Whether this world is one peer of a lockstep session.
    pub(crate) fn in_session(&self) -> bool {
        self.session
    }

    /// The game's lockstep session, if it is one peer of a multiplayer game.
    pub(crate) fn mp(&self) -> Option<&mp::MpPlay> {
        self.mp.as_ref()
    }

    /// One tick of a multiplayer game (MP-01-20b): the session hands the tick's commands of
    /// every player, they apply at the tick's start, the tick runs, and every 16th tick the
    /// hash goes to the session. `false`: the world waits for a peer this frame.
    fn mp_step(&mut self) -> bool {
        let tick = self.world.tick + 1;
        // The world's hash at the session's first tick (NET-01's start proof): taken before any
        // command applies, so two windows built alike print the same value, and handed to the
        // session so a difference is a desync at the start tick itself.
        let start = self.mp.as_ref().is_some_and(|s| s.start_hash().is_none());
        let start_hash = start.then(|| self.world.sync_hash());
        let start_beside = start.then(|| mp::beside(self.computer.as_ref()));
        let Some(session) = self.mp.as_mut() else {
            self.step_once();
            return true;
        };
        if let Some(hash) = start_hash {
            session.observe_start(hash, start_beside.unwrap_or(0));
        }
        let Some(commands) = session.begin_tick(tick) else {
            return false;
        };
        // A player that left is off the map before the first tick without it (0x006284B0,
        // MP-01-34), at the same tick on every peer.
        for player in session.take_departures() {
            let _ = self.world.remove_player(player);
        }
        if !commands.is_empty() {
            let batch: Vec<sf_game::Queued> = commands
                .into_iter()
                .map(|command| sf_game::Queued {
                    frame: self.frame_no,
                    command,
                })
                .collect();
            let mut answers = Vec::new();
            for queued in batch {
                // Another player's cast or equipment is answered in that player's window only.
                let theirs = self
                    .feedback_owner(&queued.command)
                    .is_some_and(|owner| self.figure(self.hero).is_some_and(|f| f.owner != owner));
                let answer = tick::run_commands(&mut self.world, vec![queued]);
                if !theirs {
                    answers.extend(answer);
                }
            }
            self.absorb_answers(answers);
            if let Some(ui) = self.ui.as_mut() {
                ui.post_commands_sync(&self.world);
            }
        }
        self.step_once();
        if let Some(session) = self.mp.as_mut() {
            session.end_tick(self.world.tick, &self.world, self.computer.as_ref());
        }
        true
    }

    /// A multiplayer frame's network part: exchange datagrams while the world waits too, and
    /// tell a desync once (the game holds from there on every peer).
    fn mp_frame(&mut self) {
        let Some(session) = self.mp.as_mut() else {
            return;
        };
        session.pump();
        let mut lines: Vec<String> = session.take_desync_notice().into_iter().collect();
        lines.extend(session.take_notices());
        for line in lines {
            eprintln!("spellforce: {line}");
            self.notice(&line);
        }
    }

    /// The session's next request of the shell (a checkpoint to save, a world to load), if any
    /// (MP-01-21).
    pub(crate) fn mp_take_event(&mut self) -> Option<mp::MpEvent> {
        self.mp.as_mut()?.take_event()
    }

    /// The lockstep session, to answer it.
    pub(crate) fn mp_mut(&mut self) -> Option<&mut mp::MpPlay> {
        self.mp.as_mut()
    }

    /// Take the lockstep session out (the world is being replaced by a checkpoint).
    pub(crate) fn take_mp(&mut self) -> Option<mp::MpPlay> {
        self.mp.take()
    }

    /// Act on a portal's change request (the campaign shell); `openforce play` leaves it off.
    pub fn set_campaign(&mut self, on: bool) {
        self.campaign = on;
    }

    /// The map this game runs; the shell sets it right after [`Game::new`].
    pub fn set_map(&mut self, map: PathBuf) {
        self.map = map;
    }

    /// The `.map` file this game runs.
    pub fn map_path(&self) -> &Path {
        &self.map
    }

    /// The change-map request a portal arrival raised, once (CAMPAIGN-01-05).
    pub fn take_map_change(&mut self) -> Option<sf_game::MapChange> {
        self.map_change.take()
    }

    /// A final cutscene's `EndGame` action (command 0x1FC0, PLAY-01-12): the campaign is over
    /// and the shell plays the slot's extro. Raised by the script output; a fixture can raise
    /// it where no shipped final cutscene is reachable.
    pub fn request_end_game(&mut self) {
        self.end_game = true;
    }

    /// The EndGame request, once (PLAY-01-12).
    pub fn take_end_game(&mut self) -> bool {
        std::mem::take(&mut self.end_game)
    }

    /// Attach the cloak's camera flight (CAMPAIGN-01-20 draft): a camera program the shell
    /// synthesised for this transition, played on the engine's own spline camera
    /// (`sf_render::cutscene_camera`). The flight advances one 0.1 s step per presented frame, so
    /// a scenario run sees the same picture at the same step on every machine; `hold` keeps the
    /// world standing still while the flight runs.
    pub fn attach_cloak(
        &mut self,
        program: &str,
        splines: &BTreeMap<String, String>,
        duration: f64,
        hold: bool,
    ) {
        let mut camera = sf_render::cutscene_camera::CutsceneCamera::new();
        camera.run_program(program, &|path| splines.get(path).cloned());
        for note in camera.notes.drain(..) {
            eprintln!("spellforce: cloak camera: {note}");
        }
        self.cloak = Some(CloakFlight {
            camera,
            duration,
            hold,
            clock: 0.0,
        });
    }

    /// Take the cloak off (the flight has run out; the normal camera owns the view again).
    pub fn end_cloak(&mut self) {
        self.cloak = None;
    }

    /// The cloak flight's camera time, when one is on the game (the shell reads it for its veil
    /// and its leg switches, so they live on the same clock the view flies with).
    pub fn cloak_clock(&self) -> Option<f64> {
        self.cloak.as_ref().map(|f| f.clock)
    }

    /// The cloak freeze's frame (CAMPAIGN-01-20 review): the load builds the next map and the
    /// world holds its breath, but the close-up is drawn live — the portal's own effect keeps
    /// playing under the veil, on the freeze's presentation clock (`frame_effects` reads it
    /// instead of the sim tick while a freeze holds; the clock rides `dt`, a fixed tick in a
    /// scenario run and real seconds in a live preview, as the flight's does).
    pub fn freeze_frame(&mut self, viewport: (u32, u32), dt: f32) -> LiveFrame {
        self.freeze_clock = Some(freeze_clock_after(self.freeze_clock, self.sim_tick(), dt));
        self.draw_frame(viewport, dt)
    }

    /// The effects' clock this frame, in sim ticks (see [`effect_clock_at`]).
    pub(super) fn effect_clock(&self, alpha: f32) -> f64 {
        effect_clock_at(self.freeze_clock, self.sim_tick(), alpha)
    }

    /// The cloak's view this frame, when it owns it: the flight advances by `dt`, the frame's
    /// camera time (one tick in a scenario run's fixed clock, real seconds in a live window,
    /// so the motion plays at the speed the window shows; CAMPAIGN-01-20 review).
    /// Presentation only (the sim's state does not change through it).
    fn cloak_view(&mut self, dt: f32) -> Option<View> {
        let flight = self.cloak.as_mut()?;
        flight.clock = (flight.clock + f64::from(dt)).min(flight.duration + 1.0);
        flight.camera.advance_to(flight.clock, &|_| None);
        let (eye, forward) = flight.camera.view()?;
        let view_angles = flight.camera.view_angles();
        let right = forward
            .cross(Vec3::new(0.0, 0.0, 1.0))
            .normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let up = right.cross(forward).normalize_or(Vec3::new(0.0, 0.0, 1.0));
        Some(View {
            eye,
            forward,
            right,
            up,
            view_angles,
        })
    }

    /// The ground position of a cell in game space, for the cloak's camera maths
    /// (the transition lane draft).
    pub fn ground_at(&self, cell: Cell) -> [f64; 3] {
        let (x, y) = (
            f64::from(cell.x) * f64::from(sf_render::std_camera::CELL_SIZE),
            f64::from(cell.y) * f64::from(sf_render::std_camera::CELL_SIZE),
        );
        let z = self.live.heights.world_height(x as f32, y as f32) as f64;
        [x, y, z]
    }

    /// The running map's portal record whose id is `portal_id`: its cell and the model angle
    /// the map's chunk `0x23` spells — the facing the cloak's front close-up is derived from
    /// (CAMPAIGN-01-20 review).
    pub fn portal_object(&self, portal_id: u16) -> Option<sf_game::PortalObject> {
        self.world
            .portals
            .iter()
            .copied()
            .find(|p| p.portal_id == portal_id)
    }

    /// The running map's portal record nearest `near` (the arrival's close-up subject).
    pub fn nearest_portal_object(&self, near: Cell) -> Option<sf_game::PortalObject> {
        self.world.portals.iter().copied().min_by_key(|p| {
            (i32::from(p.cell.x) - i32::from(near.x)).abs()
                + (i32::from(p.cell.y) - i32::from(near.y)).abs()
        })
    }

    /// The avatar's cell (the arrival cell on the new map).
    pub fn hero_cell(&self) -> Option<Cell> {
        avatar_place(&self.world, self.hero)
    }

    /// Whether the avatar waits inside its bindstone (CAMPAIGN-01-16c).
    pub fn hero_waits_in_bindstone(&self) -> bool {
        self.world
            .figure(self.hero)
            .is_some_and(|f| self.world.avatar_waits_in(f.owner).is_some())
    }

    /// The camera's eye and forward in game space, as the standard camera holds it (the cloak's
    /// arrival flight starts and ends on the exact standard view, so the hand-back is seamless).
    pub fn view_pose(&self) -> ([f64; 3], [f64; 3]) {
        let v = |a: Vec3| [f64::from(a.x), f64::from(a.y), f64::from(a.z)];
        (v(self.view.eye), v(self.view.forward))
    }

    /// The scripted lens the view was built with, radians, when a cutscene program set one with
    /// `SetViewAngles` (0x007E9CC0, CAM-01-08): the scenario probe checks it.
    pub fn view_angles(&self) -> Option<(f32, f32)> {
        self.view.view_angles
    }
}

/// The cloak's one flight (CAMPAIGN-01-20 draft): a program the shell handed over, run on the
/// fixed 0.1 s steps of the cutscene camera's machinery.
#[derive(Clone, Debug)]
pub struct CloakFlight {
    camera: sf_render::cutscene_camera::CutsceneCamera,
    /// The window the flight flies over (the spline's `since`..`until`).
    duration: f64,
    /// The world holds its breath while the flight runs (the pan in); `false` lets it play
    /// (the pull back out to play).
    hold: bool,
    clock: f64,
}

impl Game {
    /// The player number the hero belongs to (`None` when the hero figure is gone).
    pub fn hero_player(&self) -> Option<u16> {
        self.world.figure(self.hero).map(|f| f.owner)
    }

    /// Whether the avatar is dead and the post-mortem screen is up (CAMPAIGN-01-16).
    pub fn post_mortem(&self) -> Option<u64> {
        self.post_mortem.as_ref().map(|p| p.since)
    }

    /// Whether the figure in `slot` is drawn with a model (not a marker box).
    pub fn has_model(&self, slot: u16) -> bool {
        self.live
            .figures
            .iter()
            .any(|f| f.index == slot && f.model.is_some())
    }

    /// Put the standard camera on zoom step `step` (0 = the closest).
    /// Draw one frame as the window would, without stepping the sim (the `--stress` bench).
    pub fn bench_frame(&mut self, viewport: (u32, u32), dt: f32) -> LiveFrame {
        self.centre_on_hero();
        self.draw_frame(viewport, dt)
    }

    pub fn set_zoom_step(&mut self, step: usize) {
        self.camera.step = step.min(sf_render::std_camera::STEP_COUNT - 1);
    }

    /// Where the effects view draws a script effect bound to npc `npc` (cell, angle), `None` when
    /// it has no anchor for it (the scenarios' `script_fx` probe).
    pub fn effect_object_anchor(&self, npc: u32) -> Option<(sf_game::Cell, u16)> {
        self.effects.as_ref()?.object_anchor(npc)
    }

    /// The visual effects to draw (EFFECT-01); `None` draws none.
    pub fn attach_effects(
        &mut self,
        effects: Option<std::sync::Arc<crate::effects_view::EffectsView>>,
    ) {
        self.effects = effects;
    }

    /// The effects view this game draws with: a reload of its own map reuses it instead of
    /// running the install's effect scripts again (PERF-01-QUICKLOAD-50).
    pub fn effects_view(&self) -> Option<&std::sync::Arc<crate::effects_view::EffectsView>> {
        self.effects.as_ref()
    }

    /// A scenario capture is pending: this frame settles the HUD's worker-built pictures (the
    /// busts) after its own step is chosen (r47; the live `hud_layer` path does not wait for the
    /// worker, so two runs of one script could paint different steps).
    pub fn request_capture_settle(&mut self) {
        self.capture_settle = true;
    }

    /// The scene to rebuild the renderer for, once figures got new nodes and no new one came
    /// for [`SCENE_SETTLE_TICKS`] ticks (`None` otherwise). Every model figure's pose is
    /// uploaded again afterwards.
    pub fn take_scene_change(&mut self) -> Option<sf_render::Scene> {
        self.settle_scene_change()?;
        self.settle_figure_swaps();
        for state in self.poses.values_mut() {
            state.uploaded = None;
        }
        self.hide_replaced_bases();
        let cloned = std::time::Instant::now();
        let scene = self.live.scene.clone();
        self.note_handed(&scene);
        if std::env::var_os("OPENFORCE_PROFILE").is_some() {
            eprintln!(
                "profile: scene clone {:.1} ms",
                cloned.elapsed().as_secs_f64() * 1000.0
            );
        }
        Some(scene)
    }

    /// What the HUD reads from the world before its picture is painted (PERF-01-R27-perf240-1):
    /// the hero's inventory page and hero quick-select buttons (the latter inside the former), the
    /// command row's spells, the command strip, the busts' animation step, the armed slot, the
    /// formation and the spell states, the camera mark, the hover and its tooltips, the cursor and
    /// the pause banner; returns the figures drawn as silhouettes. Pure preparation: it fills the
    /// UI's model from the world's state and queues the pictures a paint then draws, and touches
    /// neither the world nor the scripts nor the order of the tick. Called for every frame by
    /// [`Game::draw_frame`], and once before the HUD's warm paint in the load
    /// ([`Game::warm_first_hud`]) so that the kept warm picture is the one the first frame wants.
    fn sync_hud(&mut self, viewport: (u32, u32), look_at: (f32, f32)) -> Vec<(usize, u8)> {
        self.sync_inventory_hero();
        crate::perf_probe::lap("hs_inventory");
        self.sync_spell_row();
        crate::perf_probe::lap("hs_spell_row");
        self.sync_hero_buttons();
        crate::perf_probe::lap("hs_hero_buttons");
        let strip = self.strip_state();
        let bust_tick = self.sim_tick();

        let settle_busts = std::mem::take(&mut self.capture_settle);
        if settle_busts {
            // A capture shows the selected building's rendered portrait too (r48).
            self.settle_building_portrait();
        }
        // The running cutscene's speaker busts, prepared before their lines show
        // (CUTSCENE-01-05b): the script's speakers as their figures stand on the map and the
        // current line's speaker. The first picture of a new speaker is rendered before the
        // line's frame is painted (`GameUi::ensure_cutscene_pic`).
        self.prepare_cutscene_busts();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_strip_state(strip);
            // The bottom-left bust draws job 1's own idle movie (round 29,
            // UI-01-R29-portrait29-1): the detail view's own drawer stands on draw job 1
            // (0x00A33A10 writes its +0x2C as 1) and its per-frame draw resolves that job's
            // modifier-0 movie on the figure's library. The update that would hand it the figure's
            // world job (0x007D8B00 -> 0x007DC050) has no caller in the UI layer, so the portrait
            // never mimics a walk, swing or cast.
            ui.animate_busts(
                &self.live,
                self.figure_art.as_ref().map(|(a, _)| a),
                self.hero,
                bust_tick,
            );
            crate::perf_probe::lap("hs_busts");
            // A capture shows this frame's step: wait for the worker's picture of it (r47).
            if settle_busts {
                ui.settle_busts(viewport);
                // ...and paint the whole HUD once: an incremental repaint carries the run's own
                // history (which frame each zone was last repainted in), so two runs with a
                // different frame count could leave a strip at an older step (r47).
                ui.invalidate_hud();
            }
        }
        let armed_slot = self.armed_slot();
        let formation = self.formation_ui();
        let spell_states = self.spell_slot_states();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_armed_slot(armed_slot);
            ui.set_formation(formation);
            ui.set_spell_states(&spell_states);
            ui.set_camera_mark(Some(camera_mark(&self.camera, look_at)));
        }
        crate::perf_probe::lap("hud_sync");
        self.hover = self.hover_target(viewport);
        self.update_bar_latch();
        let world_tip = self.world_tip(viewport);
        let worker_wait = self.worker_wait_hint();
        if self.ui.as_ref().is_some_and(|ui| ui.travel_open()) {
            // The read may finish while the window is up.
            let marked = self.quest_marks();
            if let Some(ui) = self.ui.as_mut() {
                ui.mark_travel(&marked);
            }
        }
        if self.ui.as_ref().is_some_and(|ui| ui.quest_book_shown()) {
            let maps = self.quest_maps();
            if let Some(ui) = self.ui.as_mut() {
                ui.set_quest_maps(maps);
            }
        }
        let cursor_kind = self.context_cursor(viewport);
        let paused = self.paused;
        let silhouette = self.silhouette_nodes();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_world_tip(world_tip);
            ui.set_worker_wait(worker_wait);
            ui.set_cursor(cursor_kind);
            ui.set_paused(paused);
        }
        crate::perf_probe::lap("hud_hover");
        silhouette
    }

    /// The load's first frame's HUD reading and warm paint (PERF-01-R27-perf240-1): everything the
    /// first frame sets on the UI before its picture, the pictures that are made off the frame
    /// (the hero's busts and the quick-select faces, the building portraits that came back), the
    /// fog veil's light plane, and then the warm paint, so that the warmed picture is kept: the
    /// first frame finds every key unchanged and repaints only what its tick changed. Run in the
    /// load while the options thread samples the in-game menu's dialog, so it does not lengthen
    /// the load.
    pub fn warm_first_hud(&mut self, viewport: (u32, u32)) {
        let started = std::time::Instant::now();
        // The quest book's baseline (a pure read of the script's rows): its first sync normally
        // falls on the first tick, which would touch the windows' key and rebuild the book.
        if let Some(ui) = self.ui.as_mut() {
            ui.warm_quests(&self.script, self.world.tick);
        }
        self.sync_plan_marks();
        self.sync_rts_view();
        // The avatar button's still picture is made from the bust as the load built it, before
        // the first tick's bust step poses it, as a load's warm paint always made it
        // (PERF-01-R27-perf240-1: the saved game's tick is far into the idle loop and the first
        // frame's picture must be main's).
        if let Some(ui) = self.ui.as_mut() {
            ui.prime_bust_pictures(viewport);
        }
        let look_at = (
            self.camera.target[0] / sf_render::std_camera::CELL_SIZE,
            self.camera.target[1] / sf_render::std_camera::CELL_SIZE,
        );
        let _ = self.sync_hud(viewport, look_at);
        // The minimap's fog (the UI mirrors the world's restored grid) and the fog veil's light
        // plane: both derived from the world as the first frame would derive them.
        if let Some(ui) = self.ui.as_mut() {
            ui.update_fog(&mut self.world, self.hero);
        }
        self.update_cloak(false);
        // The bust worker's pictures of this step (the detail view, the avatar button, the hero
        // buttons): awaited so the warm paint draws the pictures the first frame would.
        if let Some(ui) = self.ui.as_mut() {
            ui.settle_busts(viewport);
        }
        self.poll_portraits();
        let prep = started.elapsed().as_secs_f64() * 1000.0;
        self.warm_hud(viewport);
        if std::env::var_os("OPENFORCE_PROFILE").is_some() {
            let total = started.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "profile: HUD first frame warmed in {total:.1} ms (prep {prep:.1}, paint {:.1})",
                total - prep
            );
        }
    }

    /// Paint the HUD once with the real world at `viewport` (PERF-01-FIRST-61): the scratch-world
    /// warm on the HUD thread loaded the art, this one loads what the hero's own state shows
    /// (spell icons, bars), 300 ms that fell on the first in-game frame.
    pub fn warm_hud(&mut self, viewport: (u32, u32)) {
        let started = std::time::Instant::now();
        if let Some(ui) = self.ui.as_mut() {
            let _ = ui.hud_layer(viewport, &self.world, self.hero);
        }
        if std::env::var_os("OPENFORCE_PROFILE").is_some() {
            eprintln!(
                "profile: HUD warmed with the world in {:.1} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    /// The scene the window uploads first: the live scene as it stands, with the scene change
    /// the load's own growth set already served (hitch-final).
    pub fn first_scene(&mut self) -> sf_render::Scene {
        self.hide_replaced_bases();
        self.scene_changed = None;
        self.live.scene.clone()
    }

    /// Draw the buildings the world already holds (a loaded save's) behind the loading screen
    /// (hitch-final, HITCH-LOAD A): they have no placement in the map's scene, so the first tick
    /// drew every one at once - the drawable of each kind, the moving bodies' models, the ground
    /// decals - 1.1 s on the owner's Eloni save. The same call the tick makes; the tick then
    /// finds nothing new.
    pub fn warm_first_buildings(&mut self) {
        let started = std::time::Instant::now();
        // Behind the loading screen the first upload reads every texture of the scene from its
        // file, so these buildings take the files' shapes, as the scene build did: their texels
        // are never all in RAM (PERF-01-110). The portraits paint from texels.
        let streamed = self.figure_art().map(|art| {
            let before = art.streaming();
            art.stream_shapes(true);
            before
        });
        self.draw_new_buildings();
        // The sites among them show their parts from the first picture on.
        self.cut_wanted_parts(true);
        self.place_construction();
        self.live.buildup.uploaded();
        self.place_construction();
        if let (Some(art), Some(before)) = (self.figure_art(), streamed) {
            art.stream_shapes(before);
        }
        self.warm_building_portraits();
        if std::env::var_os("OPENFORCE_PROFILE").is_some() {
            eprintln!(
                "profile: buildings drawn at load in {:.1} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    /// Run the per-tick scene sync once before the first tick (PERF-01-FIRST-61): its first run
    /// loads the resource, building-flag and building-effect art (about 600 ms), which stalled the
    /// first in-game frame. It only reads the world and grows the drawn scene, as the first
    /// tick's own run does; the tick finds the same state and does nothing new.
    pub fn warm_first_sync(&mut self) {
        let started = std::time::Instant::now();
        self.sync_tick();
        if std::env::var_os("OPENFORCE_PROFILE").is_some() {
            eprintln!(
                "profile: first scene sync at load in {:.1} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    /// The scene change as the window takes it (PERF-01-SCENE-61): only what the renderer's own
    /// copy lacks - the meshes and textures added since the last hand-over - while every other
    /// part is a copy. A whole scene when nothing was handed over yet, or when a mesh the
    /// renderer holds changed its shape (a rebuild is due then). The figures' poses stay
    /// uploaded: the renderer keeps what it has ([`Game::scene_extended`] resets them when it
    /// was rebuilt).
    pub fn take_scene_growth(&mut self) -> Option<sf_render::Scene> {
        // A Texture quality switch: the worker's result goes into the scene, a batch at a time
        // (`play/retier.rs`); the scene handed over then is a whole one.
        let retiered = self.drive_retier();
        if retiered {
            self.scene_changed = None;
        } else {
            self.settle_scene_change()?;
        }
        self.settle_figure_swaps();
        self.hide_replaced_bases();
        let scene = &self.live.scene;
        let growth = self.handed.as_ref().and_then(|h| {
            let same = scene.meshes.len() >= h.shapes.len()
                && scene.textures.len() >= h.textures
                && scene
                    .meshes
                    .iter()
                    .zip(&h.shapes)
                    .all(|(m, &(v, i))| m.vertices.len() == v && m.indices.len() == i);
            same.then(|| scene.growth_since(h.shapes.len(), h.textures))
        });
        let started = std::time::Instant::now();
        let mut out = match growth {
            Some(growth) => growth,
            None => {
                for state in self.poses.values_mut() {
                    state.uploaded = None;
                }
                self.live.scene.clone()
            }
        };
        // A Texture quality switch hands over a whole scene (`retier_scene` forgot what was
        // handed) that the old renderer draws through (texswap36).
        out.tier_switch = retiered;
        let whole = out.delta_base.is_none();
        let handed = Handed {
            shapes: self
                .live
                .scene
                .meshes
                .iter()
                .map(|m| (m.vertices.len(), m.indices.len()))
                .collect(),
            textures: self.live.scene.textures.len(),
        };
        self.handed = Some(handed);
        if std::env::var_os("OPENFORCE_PROFILE").is_some() {
            eprintln!(
                "profile: scene {} {:.1} ms",
                if whole { "clone" } else { "growth" },
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
        Some(out)
    }

    /// Remember what a whole scene handed to the renderer holds, so the next change can hand
    /// over only its growth ([`Game::take_scene_growth`]).
    pub fn note_handed(&mut self, scene: &sf_render::Scene) {
        self.handed = Some(Handed {
            shapes: scene
                .meshes
                .iter()
                .map(|m| (m.vertices.len(), m.indices.len()))
                .collect(),
            textures: scene.textures.len(),
        });
    }

    /// The scene change waits out its settle ticks; `None` while it is not due.
    fn settle_scene_change(&mut self) -> Option<()> {
        let since = self.scene_changed?;
        if self.sim_tick() < since + SCENE_SETTLE_TICKS {
            return None;
        }
        self.scene_changed = None;
        Some(())
    }

    /// Activate the figures staged for this hand-over (SLOT-BODY): an old body a redressed
    /// figure kept drawn is retired, its new body takes its place, and the pose is sent again
    /// on the new mesh, which holds only the bind pose until then.
    fn settle_figure_swaps(&mut self) {
        for slot in self.live.settle_pending_figures() {
            if let Some(state) = self.poses.get_mut(&slot) {
                state.uploaded = None;
            }
        }
    }

    /// A map object a script replaced is hidden in the scene only until now: its base transform
    /// follows in the rebuild that draws its successor.
    fn hide_replaced_bases(&mut self) {
        // A map object a script replaced (`replace_object`) was hidden in the scene only; its base
        // transform follows now, in the rebuild that draws its successor (round 48, objectr2-r48:
        // hidden at once, the gate's cell stood empty until the rebuild came).
        let hidden = sf_render::hidden_transform();
        for (node, base) in self
            .live
            .scene
            .nodes
            .iter()
            .zip(self.live.base_transforms.iter_mut())
        {
            if node.transform == hidden {
                *base = hidden;
            }
        }
    }

    /// The hero's figure slot.
    pub fn hero(&self) -> u16 {
        self.hero
    }

    /// The world, read-only (reports and tests).
    pub fn world_ref(&self) -> &World {
        &self.world
    }

    /// Whether a mod's whole-UI document replaces the HUD's own picture (the scenario reads
    /// it: a capture that shows both the original HUD and the document is this returning false).
    pub fn mod_ui_replaces(&self) -> bool {
        self.ui.as_ref().is_some_and(GameUi::mod_ui_replaces)
    }

    /// The place (surface pixels) of an element of the mod's HUD document in the last drawn
    /// frame, for the scenario probe (`hud.place.<element>`).
    pub fn mod_ui_place(&self, name: &str) -> Option<sf_render::hud::Rect> {
        self.ui.as_ref()?.mod_ui_place(name)
    }

    /// The world, mutably: for scripted smoke runs that stage a scene (place the hero, weaken a
    /// monster). The live window never calls it.
    pub fn world_for_script(&mut self) -> &mut World {
        &mut self.world
    }

    /// Add a computer player (AI-02) for `setup`'s owner, whose avatar already stands on the
    /// map; the seats added before learn its seat as an enemy place and it theirs. The world's
    /// fog then tracks every computer seat (what each one sees).
    pub fn add_computer(&mut self, setup: sf_ai::SeatSetup) {
        self.add_computer_with_profile(setup, sf_ai::AiProfile::default());
    }

    /// Add a computer player whose race carries a profile (AI-02-40): the free game's start reads
    /// the mod's per-race section and hands each seat its own (`shell::loading`). An Automatic
    /// profile is exactly [`Game::add_computer`].
    pub fn add_computer_with_profile(
        &mut self,
        setup: sf_ai::SeatSetup,
        profile: sf_ai::AiProfile,
    ) {
        let knowledge = self.ai_knowledge;
        let seed = u64::from(self.world.rng.words().0);
        let ai = self
            .computer
            .get_or_insert_with(|| sf_ai::Skirmish::with_knowledge(seed, knowledge));
        ai.set_knowledge(knowledge);
        // The other seats of the map: the lobby shows every seat to every player, so a free-game
        // seat knows the human's start and every other computer seat whatever order they were
        // added in. Before, only the seats added *before* this one were passed - the first seat
        // (owner 2) got an empty list, so its own-side test accepted the pass by the player's base
        // (tower at (263,249), pt-free4 F4-1), its army had no attack target at all (no wave in
        // 16600 ticks, F4-2) and its defence marched at anything near its buildings (F4-5).
        let mut others: Vec<Cell> = if self.world.is_free_game() {
            self.world
                .computer_seats()
                .values()
                .map(|s| s.home)
                .collect()
        } else {
            ai.seats.iter().map(|s| s.setup.home).collect()
        };
        if self.world.is_free_game() {
            if let Some(start) = self.world.map_start {
                others.push(start);
            }
        }
        others.retain(|c| *c != setup.home);
        others.dedup();
        ai.add_seat_with_profile(&self.world, setup, profile, others);
        ai.watch(&mut self.world);
    }

    /// The computer players (AI-02), for the probes.
    pub fn computer(&self) -> Option<&sf_ai::Skirmish> {
        self.computer.as_ref()
    }

    /// Put a loaded save's computer seats back (SAVE-01-T19): the world's own seat records made
    /// the seats with empty brains (the loader's `add_computer`), and this restores each seat's
    /// plans, memory, clock and APM window, so a seat continues the match the player saved
    /// instead of restarting it (AI-LOAD). A save without the record leaves the seats as they
    /// are; a record that does not read returns its reason and changes nothing.
    pub fn restore_computers(&mut self, bytes: &[u8]) -> Result<usize, String> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let knowledge = self.ai_knowledge;
        let seed = u64::from(self.world.rng.words().0);
        let ai = self
            .computer
            .get_or_insert_with(|| sf_ai::Skirmish::with_knowledge(seed, knowledge));
        ai.restore_seats(&self.world, bytes)
    }

    /// Install the honest campaign player (H15): the walker's planner and tactics drive the hero
    /// through the player's commands while the window shows the walk. Its `sf-ai` seat is added
    /// separately (`add_computer`, `control_avatar = false`).
    pub fn set_aiwalk(&mut self, player: crate::aiwalk::AutoPlayer) {
        self.aiwalk = Some(player);
    }

    /// The honest campaign player, when one is running (the probes).
    pub fn aiwalk(&self) -> Option<&crate::aiwalk::AutoPlayer> {
        self.aiwalk.as_ref()
    }

    /// One decision step of the honest player, after the window's dialogs are synced: choose and
    /// order the next goal, run the hero's tactics and answer a dialog the window waits on.
    fn aiwalk_tick(&mut self) {
        if self.aiwalk.is_none() {
            return;
        }
        // The avatar's own figure slot can change (a respawn, a carry): follow it, as the
        // headless walker does, so the planner and the camera keep naming the live avatar.
        if self.world.figure(self.hero).is_none_or(|f| f.is_free()) {
            if let Some(a) = self.world.avatar() {
                self.hero = a;
            }
        }
        // The window's dialog state (a rising edge counts as a dialog opened).
        let dialog_open = self.ui.as_ref().is_some_and(|u| u.dialog_open());
        if let Some(ai) = self.aiwalk.as_mut() {
            ai.observe_dialog(dialog_open);
        }
        if self.sim_tick().is_multiple_of(crate::aiwalk::DECIDE_EVERY) {
            if let Some(script) = self.script.as_ref() {
                let model = script.model();
                let quests: BTreeMap<u32, u32> = script
                    .quest_rows()
                    .iter()
                    .map(|r| (r.quest, r.state))
                    .collect();
                if let Some(ai) = self.aiwalk.as_mut() {
                    ai.decide(&mut self.world, &model, &quests, self.hero);
                }
            }
        }
        // Auto-answer: the player's own answer policy, through the window's dialog controller.
        if let Some(ui) = self.ui.as_mut() {
            if ui.is_choosing() {
                if let Some(view) = ui.dialog_view() {
                    let ids: Vec<u32> = view.options.iter().map(|o| o.id).collect();
                    let npc = ui.dialog_npc_id().unwrap_or(0);
                    let index = self
                        .aiwalk
                        .as_mut()
                        .and_then(|ai| ai.choose_answer(npc, &ids));
                    if let Some(index) = index {
                        let (world, script, hero) = (&mut self.world, &mut self.script, self.hero);
                        ui.dialog_answer(index, world, script, hero);
                    }
                }
            }
        }
    }

    /// Make the standard camera track the moving hero (H15's recording).
    pub fn set_follow_hero(&mut self, on: bool) {
        self.follow_hero = on;
    }

    /// Attach the map's script host; it is pumped after every `World::step` from now on.
    pub fn attach_script(&mut self, script: ScriptApi) {
        self.script = Some(script);
    }

    /// The script host, when one is attached.
    pub fn script(&self) -> Option<&ScriptApi> {
        self.script.as_ref()
    }

    /// The script host for the harness fixtures that set a campaign flag (`setup flag`).
    pub fn script_mut(&mut self) -> Option<&mut ScriptApi> {
        self.script.as_mut()
    }

    /// Ticks this game has run.
    pub fn ticks_run(&self) -> u64 {
        self.ticks_run
    }

    /// The figure in `slot` as the last completed tick left it, in the world's own type: the
    /// drawing reads the world's figures through this (with the sim on its own thread the
    /// window's copy of the world is a placeholder, and the view is the truth).
    pub fn figure(&self, slot: u16) -> Option<&Figure> {
        self.world.figure(slot)
    }

    /// Every figure, in slot order (see [`Game::figure`]).
    pub fn figures(&self) -> impl Iterator<Item = (u16, &Figure)> {
        self.world.figures()
    }

    /// The world's state hash.
    pub fn sim_hash(&self) -> u64 {
        self.world.state_hash()
    }

    /// The world tick.
    pub fn tick(&self) -> u64 {
        self.sim_tick()
    }

    /// The camera's eye, facing and up in world units, for the sound listener.
    pub fn listener_pose(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let v = self.view;
        (
            [v.eye.x, v.eye.y, v.eye.z],
            [v.forward.x, v.forward.y, v.forward.z],
            [v.up.x, v.up.y, v.up.z],
        )
    }

    /// Ask the shell for a scene rebuild after a harness fixture changed the world's placements
    /// (the scenario's `setup building`: the new building must be drawn and its movie posed).
    pub fn mark_scene_changed(&mut self) {
        self.scene_changed = Some(self.sim_tick());
    }

    /// Re-aim the camera at its target and refresh the view (no window: the sound listener
    /// and the shell's headless ticks read it). The fog the frame would draw follows here too:
    /// the load's warm paint sets it once (PERF-01-R27-perf240-1), and a headless tick has no
    /// draw frame to bring it up to date for picking.
    pub fn refresh_view(&mut self) {
        self.camera.update(0.0);
        self.view = self.camera.view(&self.live.heights);
        self.update_cloak(false);
    }

    /// Whether Escape belongs to the game now (an armed cast tool is put away, a cutscene is
    /// skipped, a dialog is ended) and must not reach the shell's back-to-menu.
    pub fn escape_is_mine(&self) -> bool {
        self.armed.is_some()
            || self.menu_open()
            // The dev menu takes every key while it is open, Escape included (docs/DEVMENU.md).
            || self.devmenu.open
            || self.in_cutscene()
            || self.post_mortem.is_some()
            || self.rts.placing.is_some()
            || self.rts.build_menu_open
            || !self.rts.build_queue.is_empty()
            || self.ui.as_ref().is_some_and(GameUi::trade_open)
            || self.ui.as_ref().is_some_and(GameUi::travel_open)
            // Any other open window (the inventory and its quest book, a loot window) is closed
            // by Escape before the menu opens (INPUT-01-14).
            || self.ui.as_ref().is_some_and(GameUi::inventory_open)
            || self.ui.as_ref().is_some_and(GameUi::loot_open)
            // The in-game confirm box takes Escape as Cancel (UI-01-370) and must not open the
            // game menu through the shell's Escape handler.
            || self.confirm_up()
            // While a dialog runs Esc ends it (0x00A41F50), never the game menu (DIALOG-01-18).
            || self.ui.as_ref().is_some_and(GameUi::dialog_open)
    }

    /// The sim's tick as the window reads it: the published view's tick while the sim runs on
    /// its thread, the world's own on the serial path.
    pub(super) fn sim_tick(&self) -> u64 {
        self.world.tick
    }

    /// Follow the answers the sim gave this frame: the window's own state that a command's
    /// answer sets (the claim's refusal note, a production's note, the walk guide's target).
    fn absorb_answers(&mut self, answers: Vec<sf_game::Applied>) {
        use sf_game::CommandResult;
        for applied in answers {
            match applied.result {
                CommandResult::Claimed(Ok(())) => {
                    self.rts.pending_claim = None;
                    self.rts.note = "Monument claimed".into();
                }
                CommandResult::Claimed(Err(sf_game::rts::ClaimError::TooFar)) => {
                    if !self.hero_walks_to(self.rts.claim_spot) {
                        self.rts.pending_claim = None;
                        self.rts.note.clear();
                    }
                }
                CommandResult::Claimed(Err(why)) => {
                    self.rts.pending_claim = None;
                    self.rts.note = self.rts.texts.claim_text(why);
                }
                CommandResult::Placed(placed) => self.absorb_placed(&placed),
                CommandResult::Production(Ok(slot)) => {
                    eprintln!("spellforce: production queued (figure {slot})");
                }
                CommandResult::Production(Err(why)) => {
                    self.notice(rtsplay::queue_text(why));
                }
                CommandResult::Summoned(Ok(figure)) => {
                    eprintln!("spellforce: hero summoned (figure {figure})");
                }
                CommandResult::Summoned(Err(why)) => {
                    self.notice(rtsplay::summon_text(why));
                }
                CommandResult::ArmyLevel(false) => {
                    self.notice("The army level cannot be raised");
                }
                CommandResult::Upgrade(Err(why)) => {
                    self.notice(match why {
                        sf_game::rts::upgrades::UpgradeError::MissingGoods => {
                            "Not enough goods for this upgrade"
                        }
                        sf_game::rts::upgrades::UpgradeError::Held => {
                            "You already hold this upgrade"
                        }
                        _ => "This upgrade cannot be bought here",
                    });
                }
                CommandResult::Rally(Err(why)) => {
                    self.rts.note = rtsplay::rally_text(why).into();
                    self.notice(rtsplay::rally_text(why));
                }
                CommandResult::Teleported(Some(cell)) => {
                    eprintln!(
                        "spellforce: the avatar teleports to the bind point ({}, {})",
                        cell.x, cell.y
                    );
                    // The drawn figure goes to the landing cell, and the scripts' event 0x33
                    // goes out with the same answer (SCRIPT-02-23: the engine raises it in
                    // 0x00727760, after placing the avatar; the sync hands it to the scripts).
                    self.sync.note_teleport();
                    self.sound_fx.music.moved();
                    let direction = self
                        .figure(self.hero)
                        .map_or(sf_game::Direction::default(), |f| f.direction);
                    if let Some(motion) = self.motions.get_mut(&self.hero) {
                        *motion = FigureMotion::at((cell.x, cell.y), direction);
                    }
                    self.walk_guide = None;
                    self.walk_pull = camera::WalkPull::default();
                    self.centre_on_hero();
                }
                CommandResult::Teleported(None) => self.notice("No free place near the bind point"),
                CommandResult::PortalAccepted(true) => {
                    eprintln!("spellforce: the avatar walks to the portal");
                }
                CommandResult::RespawnAsked(false) => {
                    eprintln!("spellforce: no avatar to respawn");
                    self.post_mortem = None;
                    self.camera_before_death = None;
                }
                CommandResult::RespawnAsked(true) => {
                    // The respawn was asked for (the post-mortem click): the placement follows
                    // in the world's death pass (`drain_respawns`).
                    if let Some(screen) = self.post_mortem.as_mut() {
                        screen.asked = true;
                    }
                }
                CommandResult::SpellBook(page, result) => {
                    // The item-move answer (0x1F4D): the page's sample, or the error's on a
                    // refusal (SOUND-01-24). A spell taken out of the memory is silent.
                    if let Some(cue) = page.and_then(|page| match result {
                        Ok(()) => sf_sound::UiCue::move_cue(page),
                        Err(_) => Some(sf_sound::UiCue::Error),
                    }) {
                        self.ui_sound(cue);
                    }
                    if result == Err(sf_game::spellmemory::SpellError::Requirements) {
                        // The equip check failed (the red marking): the spell stays in the book.
                        if let Some(ui) = self.ui.as_mut() {
                            ui.set_notice("You do not meet the requirements of this spell");
                        }
                    }
                }
                CommandResult::ItemDestroyed(true) => {
                    self.ui_sound(sf_sound::UiCue::ItemDestroy);
                }
                // 0x00976BD0 plays nothing unless the answer says it was done.
                CommandResult::ItemDestroyed(false) => {}
                CommandResult::Traded(result, buying) => {
                    let hero = self.hero;
                    if let Some(ui) = self.ui.as_mut() {
                        ui.finish_deal(&self.world, hero, result, buying);
                    }
                }
                CommandResult::Rune(Err(why)) => {
                    eprintln!("spellforce: rune board action refused: {why:?}");
                }
                CommandResult::Rune(Ok(())) => {}
                CommandResult::PlanLearned(outcome) => {
                    // The answer `0x1F4D` (0x009786C0): a learned plan plays the sample of the
                    // board page it went to (0x112 for a building, 1 for a unit), every
                    // refusal the error sound.
                    let cue = match outcome {
                        sf_game::rts::LearnPlan::Learned { page, .. } => {
                            sf_sound::UiCue::move_cue(page)
                        }
                        sf_game::rts::LearnPlan::AlreadyHeld | sf_game::rts::LearnPlan::Refused => {
                            Some(sf_sound::UiCue::Error)
                        }
                    };
                    if let Some(cue) = cue {
                        self.ui_sound(cue);
                    }
                }
                CommandResult::Equip(result) => {
                    // The item-move answer (0x1F4D): the engine plays the destination page's
                    // sample on a move that went through and kMnuSoundError on a refusal
                    // (SOUND-01-37). The character window queues the command and
                    // plays nothing itself, so the sample is heard here, at the answer.
                    self.ui_sound(sf_sound::UiCue::equip_answer_cue(result.is_ok()));
                }
                CommandResult::Cast(Err(why)) => {
                    // The cast tool's refusal (0x00A364F0, SOUND-01-56).
                    self.ui_sound(sf_sound::UiCue::CastSpellFailed);
                    self.notice(casting::cast_refusal_text(why));
                }
                CommandResult::Cast(Ok(())) | CommandResult::Issued(_) | CommandResult::Done => {}
                CommandResult::Bindstone(Some((object, cell))) => {
                    eprintln!(
                        "spellforce: AddBindPoint: bindstone {object} at ({}, {})",
                        cell.x, cell.y
                    );
                    self.draw_bindstone(cell);
                }
                CommandResult::Bindstone(None) => {}
                CommandResult::Formation(_)
                | CommandResult::PortalAccepted(false)
                | CommandResult::ArmyLevel(true)
                | CommandResult::Rally(Ok(()))
                | CommandResult::Upgrade(Ok(())) => {}
            }
        }
    }

    /// The frame's number on the window thread (the commands' recording stamp).
    pub fn set_frame_no(&mut self, frame: u64) {
        self.frame_no = frame;
    }

    /// Whether the game asked to leave (Escape with nothing to put away, a free game's end):
    /// with the sim on its own thread this is read from the hand-over's published view, the
    /// window's copy of the game being a placeholder then.
    pub fn wants_exit(&self) -> bool {
        self.exit
    }

    /// Whether Escape was pressed since the last call (the shell reads and clears it).
    pub fn take_exit(&mut self) -> bool {
        std::mem::take(&mut self.exit)
    }

    /// The scene the window draws.
    pub fn scene(&self) -> sf_render::Scene {
        self.live.scene.clone()
    }

    /// How far off its motion curve the avatar is drawn (cells; the scenario probe).
    pub fn hero_pull(&self) -> f32 {
        self.walk_pull.length()
    }

    /// The drawn hero's steps from tick to tick (the scenario's jump probe).
    pub fn hero_steps(&self) -> camera::DrawnSteps {
        self.hero_steps
    }

    #[cfg(test)]
    pub fn world(&self) -> &World {
        &self.world
    }

    /// A scenario's fast-forward through a cutscene (`docs/TESTING.md`, "Fast-forward"): the
    /// ticks the fixed clock would run, `chunk` per frame, without drawing the frames in between.
    /// It stops after the first chunk boundary at which the cutscene is over (the very tick the
    /// frame-by-frame wait would have seen it end on) or after `max_chunks`. Returns the ticks run.
    pub fn fast_forward_cutscene(&mut self, chunk: u32, max_chunks: u32) -> u64 {
        if self.menu_open() || self.mp.is_some() || !self.in_cutscene() {
            return 0;
        }
        let before = self.sim_tick();
        for _ in 0..max_chunks {
            for _ in 0..chunk.max(1) {
                self.step_once();
            }
            if !self.in_cutscene() {
                break;
            }
        }
        self.sim_tick().saturating_sub(before)
    }

    /// Run one sim tick: the window's pre-step, the core, then the window half.
    pub fn step_once(&mut self) {
        if !self.pre_tick() {
            return;
        }
        let profile = crate::perf_probe::tick_profile_every().is_some();
        let mut at = Instant::now();
        let computer = self.computer.as_mut();
        tick::run_core(&mut self.world, computer);
        if profile {
            at = crate::perf_probe::tick_part("  run_core", at);
            crate::perf_probe::lap_reset();
        }
        self.post_tick();
        if profile {
            at = crate::perf_probe::tick_part("  post_tick", at);
        }
        // What the commands answered goes to the window's own state (a refused claim's note).
        let answers = self.take_answers();
        self.absorb_answers(answers);
        if profile {
            crate::perf_probe::tick_part("  answers", at);
        }
    }

    /// The window's part of a tick that comes before the world's step (the third-person walk
    /// and the dev menu's commands write to the world). `false` when this tick does not run (a
    /// portal accepted the change; the cloak's pan holds the world).
    fn pre_tick(&mut self) -> bool {
        // Once a portal has accepted the change the old map does not tick again (CAMPAIGN-01-18
        // item 7): the shell shows the loading screen and builds the next map. The cloak's
        // pan-in holds the world the same way; only its pull-back flight plays over a live game.
        if self.map_change.is_some() || self.cloak.as_ref().is_some_and(|c| c.hold) {
            return false;
        }
        self.third_person_walk();
        // The developer menu's queued commands run here, between ticks (ours).
        self.apply_dev_commands();
        true
    }

    /// The tick itself: the world, the scripts, the HUD's step, the fight events, the sound view,
    /// the RTS panel and the per-tick sync, in the order the window has always run them. `alpha`
    /// is the window's point between two ticks (the sound's steps and the fight events read it).
    /// Prepare the cutscene speakers' busts (CUTSCENE-01-05b, `GameUi::cutscene_busts`): every
    /// speaker the running cutscene's script names and the current line's speaker whose figure
    /// stands on the map, built from the live scene by the dialog portraits' own `bust_of` (its
    /// class and per-model camera). A speaker spawned during the cutscene is prepared on the
    /// first frame its figure stands in the live scene, well before its line.
    fn prepare_cutscene_busts(&mut self) {
        if !self.ui.as_ref().is_some_and(|ui| ui.in_cutscene()) {
            return;
        }
        let mut npcs: Vec<u32> = Vec::new();
        if let Some(script) = self.script.as_ref() {
            let c = script.cutscene();
            if c.active() {
                npcs.extend(c.speakers.iter().copied());
                if let Some(line) = &c.line {
                    npcs.push(line.npc);
                }
            }
        }
        let mut slots: Vec<u16> = Vec::new();
        if npcs.contains(&0) {
            slots.push(self.hero);
        }
        let map = sf_scriptapi::pump::npc_slots(&self.world);
        for npc in npcs.iter().filter(|npc| **npc != 0) {
            if let Some(slot) = map.get(npc) {
                slots.push(*slot);
            }
        }
        if let Some(slot) = self.ui.as_ref().and_then(|ui| ui.cutscene_line_slot()) {
            slots.push(slot);
        }
        slots.sort_unstable();
        slots.dedup();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_cutscene_speakers(slots);
        }
        let missing = self
            .ui
            .as_ref()
            .map(|ui| ui.cutscene_missing_busts())
            .unwrap_or_default();
        for slot in missing {
            if let Some(bust) = self.cutscene_bust_of(slot) {
                if let Some(ui) = self.ui.as_mut() {
                    ui.add_cutscene_bust(slot, bust);
                }
            }
        }
    }

    pub(super) fn post_tick(&mut self) {
        // The death pass may have placed the avatar (CAMPAIGN-01-16): read it before the scripts
        // run so they see the live figure.
        self.drain_respawns();
        let mut console_headline: Option<String> = None;
        if let Some(script) = self.script.as_mut() {
            crate::perf_probe::lap("tick_script");
            script.pump(&mut self.world);
            crate::perf_probe::lap("script_pump");
            // A failed Lua call says where and why (`crate::console`, owner item round 70): the
            // block goes to the console, its headline to the HUD's notice line.
            console_headline = crate::console::drain(script, self.world.tick);
            // The cutscene actions: camera programs to the director, the letterbox and the
            // lines to the UI (CUTSCENE-01).
            let mut begin_reset = false;
            let mut end_reset = false;
            for event in script.take_cutscene_events() {
                match &event {
                    CutsceneEvent::Camera(cue) => {
                        let read = |p: &str| script.camera_spline(p);
                        self.director.program(cue.tick, &cue.script, &read);
                        for note in self.director.notes.drain(..) {
                            eprintln!("spellforce: cutscene camera: {note}");
                        }
                    }
                    CutsceneEvent::End { .. } => {
                        self.director.stop();
                        self.skip_cutscene = false;
                        end_reset = true;
                    }
                    CutsceneEvent::Begin { tick } => {
                        eprintln!("spellforce: cutscene begins at tick {tick}");
                        // The cutscene's scene may be far from the game camera: pose every
                        // figure on the next frame, so its clips and poses are up before the
                        // letterbox shows (the round-33 freeze that recovered into T-poses).
                        self.pose_all = true;
                        begin_reset = true;
                    }
                    CutsceneEvent::Line(l) => self.face.cutscene_npc = l.npc,
                }
                if let Some(ui) = self.ui.as_mut() {
                    // The subtitle names its speaker (the figure that carries the line's npc id).
                    let speaker = match &event {
                        CutsceneEvent::Line(l) => ui.speaker_name_of(&self.world, l.npc),
                        _ => String::new(),
                    };
                    ui.cutscene_event(&event, &speaker);
                }
            }
            if begin_reset {
                self.cutscene_begin_safeguards();
            }
            if end_reset {
                self.cutscene_end_safeguards();
            }
        }
        // The console's headline for this tick (a script failure names its place): the HUD's
        // notice line, so a player sees it without the terminal (UI-01-54).
        if let (Some(headline), Some(ui)) = (console_headline, self.ui.as_mut()) {
            ui.set_notice(&headline);
        }
        // The fight events are read before the UI takes them (it keeps only the dialogs).
        crate::perf_probe::lap("tick_events");
        if !self.world.handlers.events.is_empty() || !self.fx.last_fight.is_empty() {
            let events = self.world.handlers.events.clone();
            // Every blow that hurt a figure sprays blood (EFFECT-02-09): the engine's figure event
            // 0x007A7020 reads the same events 5/0x19/0x1F this list carries as `FigureHurt`.
            // Kept for the effect's own 1 s window, then dropped; the sound pass drains the events
            // after this block, so the list holds this tick's blows only.
            let landed = self.world.tick;
            for event in &events {
                // A damage the target's spells took whole (event 0x19) sprays none.
                if let sf_game::handlers::GameEvent::FigureHurt {
                    figure,
                    damage: 1..,
                    ..
                } = event
                {
                    self.hit_fx.push((*figure, landed));
                }
            }
            self.hit_fx
                .retain(|(_, at)| landed.saturating_sub(*at) <= BLOOD_KEEP_TICKS);
            if let Some(ui) = self.ui.as_mut() {
                ui.close_for_attack(&mut self.world, &mut self.script, self.hero, &events);
            }
            let owner = self.world.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
            let mut fx = std::mem::take(&mut self.fx);
            let place = |slot: u16| match self.world.figure(slot) {
                Some(f) => {
                    let (x, y, ground) = self.drawn_at(slot, f);
                    [x, y, ground + BODY_HEIGHT]
                }
                None => [0.0; 3],
            };
            // A building's anchor: its record cell on the ground (the blow's hit cue there).
            let at_building = |building: u16| match self.world.rts.records.get(&building) {
                Some(r) => {
                    use sf_render::std_camera::CELL_SIZE;
                    let (x, y) = (
                        f32::from(r.cell.x) * CELL_SIZE,
                        f32::from(r.cell.y) * CELL_SIZE,
                    );
                    [x, y, self.live.heights.world_height(x, y)]
                }
                None => [0.0; 3],
            };
            fx.ingest(&self.world, owner, &events, &place, &at_building);
            self.fx = fx;
            // The UI main's voice lines for blows on the player's buildings and figures
            // (RTS-01-69): the sound state reads the same events.
            let tick = self.world.tick;
            self.sound_fx
                .game_voices(&self.world, self.hero, &events, tick);
            self.attack_warning(&events);
        }
        crate::perf_probe::lap("tick_fx");
        self.chest_walk();
        self.corpse_walk();
        self.trade_walk();
        crate::perf_probe::lap("walks_chest_trade");
        self.rts_tick();
        crate::perf_probe::lap("walks_rts_tick");
        // A figure that died leaves the selection; one alive again comes back (INPUT-01-19, r63).
        self.prune_selection();
        crate::perf_probe::lap("tick_walks");
        // The session's chat and player list (NET-02): what the HUD draws this tick.
        self.feed_mp_hud();
        if let Some(ui) = self.ui.as_mut() {
            ui.step(&mut self.world, &mut self.script, self.hero);
        }
        crate::perf_probe::lap("tick_ui");
        // The UI's world writes of this tick (loot window mode, the scroll reveal, the dialog
        // flags) apply here, at the tick's own boundary (MP-01-17).
        self.drain_ui_commands();
        // The honest campaign player (H15) decides and orders the hero, and answers dialogs.
        self.aiwalk_tick();
        // The dialog's bottom-left square shows the NPC speaker's bust; compute it from the
        // live scene once the dialog is open.
        if let Some(ui) = self.ui.as_mut() {
            if ui.dialog_open() {
                let name = ui
                    .dialog_npc_id()
                    .map(|id| ui.speaker_name_of(&self.world, id))
                    .unwrap_or_default();
                ui.set_speaker_name(name);
            } else {
                ui.set_dialog_npc_bust(None);
            }
        }
        // `bust_of` tells the bust which camera the speaker takes (DIALOG-01-21: a hero-class
        // speaker the fixed window, any other its `camera.des` row). Built without a class it
        // defaulted to a male hero, and the window over a dwarf's head showed only his helmet.
        let speaker = self
            .ui
            .as_ref()
            .filter(|ui| ui.dialog_open() && ui.dialog_npc_bust().is_none())
            .and_then(|ui| ui.dialog_npc());
        if let Some(slot) = speaker {
            let bust = self.bust_of(slot);
            if let Some(ui) = self.ui.as_mut() {
                ui.set_dialog_npc_bust(bust);
            }
        }
        self.ticks_run += 1;
        self.sync_figures();
        crate::perf_probe::lap("tick_sync_figures");
        self.sync_tick();
        crate::perf_probe::lap("tick_sync");
        // Our own notices that name a building (a fallen own building, a missing worker):
        // before the sound pass, which drains the same event buffer.
        self.rts_notices();
        self.sound_tick();
        crate::perf_probe::lap("tick_sound");
        // A portal arrival asks for the next map (CAMPAIGN-01-05); the shell reads it and
        // switches to the loading screen. Without a shell there is no next map.
        if let Some(change) = self.world.take_map_change() {
            if self.campaign {
                self.map_change = Some(change);
            }
        }
        // The avatar's death opens the post-mortem screen (CAMPAIGN-01-16): no order until the
        // player closes it. The death camera takes the view over from here. A respawn the player
        // already asked for and that is still on its way (a map change to the bindstone's own
        // platform takes the shell's next frame) does **not** open the screen again: ours reopened
        // it on the tick after the close, while the avatar still lay dead, and posted the notice a
        // second time - the playtest read the repeated notice as "Esc did nothing" (pt-sotp3 P3-3).
        if self.post_mortem.is_none() {
            // A respawn the player asked for that is still on its way: the request itself (a
            // placement next tick) or the map change to the bindstone's own platform, which the
            // shell takes on its next frame (`bind_travel`).
            let awaiting = self.bind_travel.is_some()
                || self.world.pending_respawns().iter().any(|r| r.requested);
            let died = self
                .world
                .figure(self.hero)
                .filter(|f| f.has_flag(figure_flags::DEAD))
                .map(|f| f.cell);
            if let Some(cell) = died.filter(|_| !awaiting) {
                self.camera_before_death = Some(self.camera.clone());
                self.camera.target = [
                    f32::from(cell.x) * sf_render::std_camera::CELL_SIZE,
                    f32::from(cell.y) * sf_render::std_camera::CELL_SIZE,
                ];
                self.camera.distance = DEATH_CAMERA_RADIUS.hypot(DEATH_CAMERA_HEIGHT);
                self.camera.third_person = false;
                self.camera.pitch = -DEATH_CAMERA_HEIGHT.atan2(DEATH_CAMERA_RADIUS);
                let (x, y, z) = sf_render::drawn_position(
                    &self.live.heights,
                    [f32::from(cell.x), f32::from(cell.y)],
                );
                let blockers = self.death_camera_blockers(cell);
                self.post_mortem = Some(PostMortem {
                    since: self.sim_tick(),
                    asked: false,
                    cell,
                    // `drawn_position` gives game-space (x, y) plus the height; the renderer's
                    // space is (x, height, y).
                    look: [x, z, y],
                    blockers,
                });
                self.notice("You have fallen. Click or press Esc to return to the bind point.");
                eprintln!(
                    "spellforce: the avatar died at tick {}; click to return to the bind point",
                    self.sim_tick()
                );
            }
        }
    }

    /// Give the sim a command of the player's. The command reaches the world at once, in arrival
    /// order.
    pub fn queue(&mut self, command: sf_game::Command) {
        // In a multiplayer game the command reaches the world through the session, at the
        // tick every peer applies it (MP-01-20b).
        if let Some(session) = self.mp.as_mut() {
            session.push(command);
            return;
        }
        let queued = sf_game::Queued {
            frame: self.frame_no,
            command,
        };
        let answers = tick::run_commands(&mut self.world, vec![queued]);
        self.answers.extend(answers);
        let answers = self.take_answers();
        self.absorb_answers(answers);
    }

    /// Whose command this is, for the commands whose answer is a sound or a line of the player
    /// who gave them (a cast, an equipment or spell move, a destroyed item). `None` for every
    /// other command.
    fn feedback_owner(&self, command: &sf_game::Command) -> Option<u16> {
        use sf_game::Command;
        match command {
            Command::Cast { caster, .. } => self.figure(*caster).map(|f| f.owner),
            Command::EquipCharacter { subject, .. } | Command::UnequipCharacter { subject, .. } => {
                self.figure(*subject).map(|f| f.owner)
            }
            Command::EquipWaitingHero { owner, .. }
            | Command::UnequipWaitingHero { owner, .. }
            | Command::LearnSpell { owner, .. }
            | Command::MemoriseSpell { owner, .. }
            | Command::MoveMemory { owner, .. }
            | Command::ForgetSpell { owner, .. }
            | Command::DestroyItem { owner, .. } => Some(*owner),
            _ => None,
        }
    }

    /// The answers the sim gave since the last call.
    pub fn take_answers(&mut self) -> Vec<sf_game::Applied> {
        std::mem::take(&mut self.answers)
    }

    /// Apply what the UI queued as world writes (MP-01-17): the character window, the loot
    /// and trade windows, the spell book and the dialog flags queue [`sf_game::Command`]s
    /// instead of touching the world; the drain applies them at once, in the order they were
    /// asked - the same place a session hands them to its peers instead (P6). The equip
    /// rules' unit-catalogue fallback travels with the UI's copy, as the handlers always did.
    pub(crate) fn drain_ui_commands(&mut self) {
        if !self
            .ui
            .as_ref()
            .is_some_and(crate::ingame::GameUi::has_pending)
        {
            return;
        }
        if self.world.units.is_none() {
            let units = self.ui.as_ref().and_then(|ui| ui.units.clone());
            self.world.units = units;
        }
        let batch: Vec<sf_game::Queued> = self
            .ui
            .as_mut()
            .map(|ui| {
                ui.take_pending()
                    .into_iter()
                    .map(|command| sf_game::Queued {
                        frame: self.frame_no,
                        command,
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A multiplayer game hands them to the session instead (MP-01-20b).
        if let Some(session) = self.mp.as_mut() {
            for queued in batch {
                session.push(queued.command);
            }
            return;
        }
        let answers = tick::run_commands(&mut self.world, batch);
        self.absorb_answers(answers);
        let hero = self.hero;
        if let Some(ui) = self.ui.as_mut() {
            ui.post_commands_sync(&self.world);
        }
        let _ = hero;
    }
    /// Close the post-mortem screen (command `0xFF1`, CAMPAIGN-01-16). The engine's handler only
    /// re-times the player's pending respawn entry; the placement follows in the world's next
    /// death pass, which [`Game::drain_respawns`] reads.
    fn respawn(&mut self) {
        let Some(asked) = self.post_mortem.as_ref().map(|p| p.asked) else {
            return;
        };
        if asked {
            return;
        }
        let player = self.world.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
        // The request is a command like any other (MP-01-17); its answer sets the screen
        // (`CommandResult::RespawnAsked`, absorbed above).
        self.queue(sf_game::Command::RequestRespawn { player });
    }

    /// The world's respawn notices and placements (CAMPAIGN-01-16). A placement ends the death
    /// screen, puts the drawn figure on the new cell and hands the camera back.
    fn drain_respawns(&mut self) {
        // The engine's message 0x1F94: one per 200-tick heartbeat (two game-minutes) while the
        // avatar is dead, and again the moment the screen is closed (0xFF1 re-times the entry).
        // The receiver (0x00628630) respawns the player and takes the experience penalty, so a
        // notice closes the screen by itself when the player has not (the engine's number, the
        // manual: "two game-minutes have passed").
        let notices = self.world.take_respawn_notices();
        if self
            .post_mortem
            .as_ref()
            .is_some_and(|screen| !screen.asked)
            && notices
                .iter()
                .any(|player| self.world.avatar_of(*player).is_some())
        {
            self.respawn();
        }
        for (_player, point) in self.world.take_respawn_map_changes() {
            // The active bind point lies on another map (CAMPAIGN-01-16b: the engine's 0x1F94
            // receiver compares the platforms, 0x00650980, and sends the change-platform request
            // 0x1F77 instead of placing the avatar). The screen ends and the shell takes its
            // ordinary bind-point travel; the avatar is carried there dead and the arrival
            // revives it on the point's own map, so no cell of one map is used on another.
            eprintln!(
                "spellforce: the avatar returns to its bindstone on platform {} at ({}, {})",
                point.platform, point.x, point.y
            );
            self.post_mortem = None;
            if let Some(camera) = self.camera_before_death.take() {
                self.camera = camera;
            }
            self.walk_guide = None;
            self.walk_evade = None;
            self.bind_travel = Some(point);
        }
        for (_player, cell) in self.world.take_respawned() {
            eprintln!(
                "spellforce: the avatar respawns at ({}, {})",
                cell.x, cell.y
            );
            // No portal event for the music: a rebirth raises only the avatar's event 2
            // (0x00630340 -> 0xFB0 -> 0x006BA730), which clears the dead flag (SOUND-01-53).
            self.post_mortem = None;
            if let Some(camera) = self.camera_before_death.take() {
                self.camera = camera;
            }
            self.centre_on_hero();
            self.walk_guide = None;
            self.walk_evade = None;
            self.walk_pull = camera::WalkPull::default();
            let direction = self
                .world
                .figure(self.hero)
                .map_or(sf_game::Direction::default(), |f| f.direction);
            if let Some(motion) = self.motions.get_mut(&self.hero) {
                *motion = FigureMotion::at((cell.x, cell.y), direction);
            }
        }
        // The avatar entered its bindstone (CAMPAIGN-01-16c): the screen is over and the player's
        // figures and buildings take orders while the stone works. The view goes to the stone
        // (ours: where the avatar will appear), and once more to the avatar when it is out.
        if self.post_mortem.as_ref().is_some_and(|screen| screen.asked)
            && self.hero_waits_in_bindstone()
        {
            self.post_mortem = None;
            if let Some(camera) = self.camera_before_death.take() {
                self.camera = camera;
            }
            self.centre_on_hero();
            self.walk_guide = None;
            self.walk_evade = None;
        }
        // A respawn the world could not place leaves no entry behind (no bind point and no map
        // start: a free game whose seat's start is not bound yet, pt-free3 F3-6 - Esc did nothing
        // and the avatar stayed down for good, with every click swallowed by the screen). The
        // screen never keeps the player's input: it closes and the camera comes back, so the RTS
        // side is reachable; the avatar stays down until a stone is claimed. (Ours: the original's
        // StartGame always binds the free-game player to its seat's start, so it cannot reach this
        // state - AI-02-29.)
        if self.post_mortem.as_ref().is_some_and(|screen| screen.asked) {
            let player = self.world.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
            let waiting = self
                .world
                .pending_respawns()
                .iter()
                .any(|r| r.player == player);
            let dead = self
                .world
                .figure(self.hero)
                .is_some_and(|f| f.has_flag(figure_flags::DEAD));
            if dead && !waiting {
                self.post_mortem = None;
                if let Some(camera) = self.camera_before_death.take() {
                    self.camera = camera;
                }
                self.centre_on_hero();
                self.notice("No bind point to return to: the avatar stays down.");
            }
        }
    }

    /// A number key `d` (1..9) while a dialog waits for a choice: pick the d-th offered answer
    /// (INPUT-01 / DIALOG-01). Returns whether an answer was taken; the key is then consumed and
    /// must not reach the control groups on its key-up (they act there, 0x009A01B0).
    fn dialog_answer_digit(&mut self, d: u8) -> bool {
        if !self.ui.as_ref().is_some_and(GameUi::dialog_open) {
            return false;
        }
        let Some(ui) = self.ui.as_mut() else {
            return false;
        };
        ui.dialog_answer(
            usize::from(d.saturating_sub(1)),
            &mut self.world,
            &mut self.script,
            self.hero,
        )
    }
}

/// Where the player's avatar is: its own cell, or its bindstone's while it waits inside
/// (CAMPAIGN-01-16c; the waiting figure itself stands on no cell).
fn avatar_place(world: &World, hero: u16) -> Option<Cell> {
    let f = world.figure(hero)?;
    Some(
        world
            .avatar_waits_in(f.owner)
            .map_or(f.cell, |(_, stone)| stone),
    )
}

impl LiveApp for Game {
    fn event(&mut self, event: LiveEvent, viewport: (u32, u32)) {
        let wheel_factor = sf_config::f32(sf_config::camera::WHEEL_FACTOR);
        self.viewport = viewport;
        // The chat line (NET-02, INPUT-02-06) sees the event first while it is open: the keys
        // type, they do not act. Enter opens it in a session.
        if self.chat_event(&event) {
            return;
        }
        // The developer menu (Ctrl+Insert, ours) sees the event first; an open one takes it.
        let Some(event) = self.dev_menu_event(event) else {
            return;
        };
        // The confirm box holds the keys and the mouse while it is up (UI-01-370).
        if self.confirm_event(&event, viewport) {
            return;
        }
        // The post-mortem screen takes the input (CAMPAIGN-01-16): a click or a key sends `0xFF1`,
        // and the world places the avatar (or, with the bind point on another platform, asks for
        // that map) on the next tick. The screen's own text is "Click or press Esc to return to
        // the bind point": no press is swallowed, and neither kind of input is treated better
        // than the other (pt-sotp3 P3-3: the Esc pressed right after the fall did nothing while a
        // later click returned the hero - ours had held the screen's input back for 15 ticks of
        // the death camera's turn, a delay of ours).
        if let Some(screen) = self.post_mortem.as_ref() {
            // The save and load keys are the app's, not the screen's (B5-2): the container's close
            // callback `0x009F0970` is the click/Esc close, and a quickload, quicksave or save
            // window key reaches its normal action instead of the respawn (the engine's key-by-key
            // dispatch under the container is not read; this split is ours).
            if let LiveEvent::Key { key, pressed: true } = event {
                let binding = self.binding_of(key);
                if let Some(
                    action @ (sf_ui::Action::Quickload
                    | sf_ui::Action::Quicksave
                    | sf_ui::Action::OpenSaveMenu
                    | sf_ui::Action::OpenLoadMenu),
                ) = self.keymap.action_of(binding)
                {
                    self.key_action(action);
                    return;
                }
            }
            if !screen.asked
                && matches!(
                    event,
                    LiveEvent::Button { pressed: true, .. } | LiveEvent::Key { pressed: true, .. }
                )
            {
                self.respawn();
            }
            return;
        }
        // The game menu and the options are modal: they take the pointer and Escape.
        if self.menu_open() {
            self.menu_event(event, viewport);
            return;
        }
        // A cutscene takes the input (CUTSCENE-01-03): clicks, the wheel and the keys do nothing,
        // Escape runs the cutscene to its end.
        if self.in_cutscene() {
            match event {
                LiveEvent::Key {
                    key: LiveKey::Escape,
                    pressed: true,
                } => {
                    // Escape puts an armed cast tool away first; only then does it skip.
                    if self.armed.is_some() {
                        self.disarm();
                    } else {
                        self.skip_cutscene = true;
                    }
                    return;
                }
                // A release still lets go of what it held (0x009A1AF0 clears the pointer state at the
                // cutscene's begin; a release that is dropped would strand a key or a drag).
                LiveEvent::Key {
                    key,
                    pressed: false,
                } => {
                    self.held.set(key, false);
                    self.release_walk_lock(key);
                    return;
                }
                LiveEvent::Button {
                    button,
                    pressed: false,
                } => {
                    match button {
                        LiveButton::Middle => {
                            self.middle_down = false;
                            self.raw_motion = false;
                        }
                        LiveButton::Right => {
                            self.right = None;
                            self.raw_motion = false;
                        }
                        LiveButton::Left => {
                            self.left_press = None;
                            self.left_chord = false;
                        }
                    }
                    return;
                }
                LiveEvent::Key { .. } | LiveEvent::Button { .. } | LiveEvent::Wheel(_) => return,
                _ => {}
            }
        }
        match event {
            LiveEvent::Key { key, pressed } => {
                self.held.set(key, pressed);
                if !pressed {
                    self.release_walk_lock(key);
                }
                if pressed {
                    // A dialog's offered answers have number keys (INPUT-01 / DIALOG-01): `1` is
                    // the first answer, `2` the second, ... A key press picks one while the
                    // dialog waits for a choice; the same digit must not reach the control groups
                    // on its key-up.
                    if let LiveKey::Digit(d) = key {
                        if d >= 1 && self.dialog_answer_digit(d) {
                            self.dialog_digit = true;
                            return;
                        }
                    }
                    // While a dialog runs, space skips its line — and with nothing playing and
                    // nothing to pick it ends the conversation (0x00A42000's empty-grid branch,
                    // round 47); else the binding table decides (Space is "jump to battle mode",
                    // INPUT-02-KEYS).
                    if key == LiveKey::Space && self.ui.as_ref().is_some_and(GameUi::dialog_open) {
                        if let Some(ui) = self.ui.as_mut() {
                            ui.skip_or_end_dialog(&mut self.world, &mut self.script, self.hero);
                        }
                        return;
                    }
                    // The binding table: a physical key plus the held modifiers names an action
                    // (INPUT-02-KEYS). Escape is not bound there; it keeps its own ladder below.
                    let binding = self.binding_of(key);
                    if let Some(action) = self.keymap.action_of(binding) {
                        self.key_action(action);
                        return;
                    }
                    match key {
                        LiveKey::Escape if self.command_tool.is_some() => {
                            self.drop_command_tool();
                        }
                        LiveKey::Escape if self.armed.is_some() => self.disarm(),
                        LiveKey::Escape
                            if self.rts.placing.is_some()
                                || self.rts.build_menu_open
                                || !self.rts.build_queue.is_empty() =>
                        {
                            self.player_cancel_build();
                        }
                        // While a dialog runs Esc skips the playing line, or ends the
                        // conversation (the close message 0x1F5B) when nothing plays
                        // (DIALOG-01-18); it never opens the menu.
                        LiveKey::Escape if self.ui.as_ref().is_some_and(GameUi::dialog_open) => {
                            if let Some(ui) = self.ui.as_mut() {
                                ui.dialog_escape(&mut self.world, &mut self.script, self.hero);
                            }
                        }
                        // One press closes every open window at once (the inventory and its
                        // pages, a loot window, the merchant, the travel list, ours: owner 11-06);
                        // only a press with nothing open reaches the menu.
                        LiveKey::Escape
                            if self.ui.as_ref().is_some_and(GameUi::any_window_open) =>
                        {
                            if let Some(ui) = self.ui.as_mut() {
                                ui.close_all_windows();
                            }
                        }
                        LiveKey::Escape => self.exit = true,
                        _ => {}
                    }
                } else if let LiveKey::Digit(d) = key {
                    // The groups act on the key-up (0x009A01B0), with the modifiers held then.
                    // A digit that answered a dialog (or a dialog that is open) is not a group.
                    if self.dialog_digit {
                        self.dialog_digit = false;
                    } else if !self.ui.as_ref().is_some_and(GameUi::dialog_open) {
                        self.control_group_key(d);
                    }
                }
            }
            LiveEvent::Wheel(notches) => {
                // Ctrl+wheel turns a chosen plan's preview (r63, item 15; ours - the engine turns
                // with the middle drag, 0x00A35CC0).
                if self.rts.placing.is_some() && self.held.is(LiveKey::Ctrl) {
                    self.turn_placement(notches * mouse::PLACE_TURN_PER_NOTCH);
                    return;
                }
                // Over the global build menu the wheel scrolls its board (UI-01-52).
                if self.scroll_build_menu(-(notches.round() as i32), viewport) {
                    return;
                }
                // Over the inventory window (the quest lists) the wheel scrolls, not zooms.
                if self.ui.as_mut().is_some_and(|ui| ui.wheel(notches)) {
                    return;
                }
                self.zoom(notches * 120.0 * wheel_factor);
            }
            LiveEvent::Motion { dx, dy } => {
                // The host holds the pointer: this is the drag's only input from now on. (Travel
                // after the release, before the host lets go, is nobody's.)
                if self.right.is_some() || self.middle_down {
                    self.raw_motion = true;
                    self.drag(dx, dy);
                }
            }
            LiveEvent::Cursor { x, y } => {
                if let (false, Some((px, py))) = (self.raw_motion, self.cursor) {
                    self.drag(x - px, y - py);
                }
                self.cursor = Some((x, y));
                self.latch_drag();
                if let Some(ui) = self.ui.as_mut() {
                    ui.pointer_move(viewport, Some((x, y)));
                }
                // A minimap drag asks for the camera on every move.
                self.handle_ui_outputs();
            }
            LiveEvent::CursorLeft => {
                // An open rectangle keeps its last corner: the release still closes it.
                if self.left_press.is_none() {
                    self.cursor = None;
                }
                if let Some(ui) = self.ui.as_mut() {
                    ui.pointer_move(viewport, None);
                }
            }
            LiveEvent::Focus(focused) => {
                self.focused = focused;
                // The engine runs no frame while the app is inactive and restores the clock's
                // time base on activation (ROBUST-01-05): the sim stands still, and no real time
                // piles up for the return.
                self.inactive = !focused;
                if !focused {
                    // The releases will go to another window: let go of keys and buttons.
                    self.held.0.clear();
                    self.right = None;
                    self.middle_down = false;
                    self.left_chord = false;
                    self.raw_motion = false;
                    self.left_press = None;
                }
            }
            LiveEvent::Text(_) => {}
            LiveEvent::Button { button, pressed } => match (button, pressed) {
                (LiveButton::Middle, down) => {
                    self.middle_down = down;
                    self.raw_motion &= down;
                }
                (LiveButton::Right, true) => self.right_down(),
                (LiveButton::Right, false) => {
                    self.raw_motion = false;
                    self.right_up(viewport);
                }
                (LiveButton::Left, true) => self.left_down(viewport),
                (LiveButton::Left, false) => self.left_up(viewport),
            },
        }
    }

    fn frame(&mut self, viewport: (u32, u32)) -> LiveFrame {
        self.viewport = viewport;
        let now = Instant::now();
        let real = frame_real_time(now, self.last);
        self.last = now;
        if let Some(probe) = self.longrun.as_mut() {
            probe.hook();
        }
        let stepping = Instant::now();
        let ticks_before = self.sim_tick();
        // When profiling, the frame record covers the ticks too: the tick's app parts lap
        // into it (perf2-r45's attribution of the app+scripts share).
        // The laps are always recorded (a Vec push each): the slow-frame line below names the
        // phases when a frame's update runs long (perf2-final, O2-5).
        crate::perf_probe::begin_frame();
        // The menu pauses the game; so does the pause key (INPUT-02-KEYS), and so does an inactive
        // window (ROBUST-01-05: the engine runs no frame at all while it is inactive). A paused
        // game takes no real time into the accumulator: its fraction is the renderer's
        // interpolation point, and letting it run while the tick stands still made every figure
        // and animation step forward and snap back once per tick (the owner's "loop" under the
        // open settings).
        // A multiplayer game is never held by one peer alone (MP-01-20b): its ticks wait for
        // the session instead.
        let held = (self.menu_open() || self.paused || self.inactive) && self.mp.is_none();
        // The player's game speed (CORE-01-15). The network and a scene that plays at its
        // own pace (cutscene, dialog, map flight, death) hold 1x, and so does a held game.
        let rate = self.speed.effective(held || self.held_at_normal_speed());
        self.speed_now = rate;
        self.speed.advance_offset(real.min(MAX_LAG), rate);
        let due = if held && sf_render::frame_tick_budget() == 0 {
            0
        } else {
            self.fixed.advance(real, rate)
        };
        self.mp_frame();
        for done in 0..due {
            // Above 1x the rest of the due ticks is dropped when a scene begins or when the
            // ticks already took the frame's budget: the wait is shortened, never the sim.
            if rate > 1.0
                && done > 0
                && sf_render::frame_tick_budget() == 0
                && (stepping.elapsed() >= speed::TICK_TIME_BUDGET || self.held_at_normal_speed())
            {
                break;
            }
            if held {
                self.menu_paused_ticks += 1;
            } else if self.mp.is_some() {
                if !self.mp_step() {
                    break;
                }
            } else {
                let began = std::time::Instant::now();
                let stages_before = if crate::perf_probe::profiling() {
                    crate::perf_probe::peek_sim()
                } else {
                    BTreeMap::new()
                };
                self.step_once();
                let ms = began.elapsed().as_secs_f64() * 1000.0;
                // A tick that stalls the frame: name its stages (the diff of the sim
                // probe's totals; PERF-01-FRAME).
                if ms >= 12.0 && crate::perf_probe::profiling() {
                    let after = crate::perf_probe::peek_sim();
                    let stages: Vec<String> = after
                        .iter()
                        .filter_map(|(name, after_ms)| {
                            let delta = after_ms - stages_before.get(name).copied().unwrap_or(0.0);
                            (delta >= 0.5).then(|| format!("{name} {delta:.1}"))
                        })
                        .collect();
                    eprintln!(
                        "profile: slow tick {} ({ms:.1} ms): {}",
                        self.sim_tick(),
                        stages.join(" ")
                    );
                }
            }
        }
        // (A session's ticks run only through `mp_step`: no fast-forward of one peer.)
        if self.skip_cutscene && !self.menu_open() && self.mp.is_none() {
            // Up to 30 s of sim per frame until the cutscene is over (the same ticks, faster).
            for _ in 0..300 {
                if !self.in_cutscene() {
                    break;
                }
                self.step_once();
            }
            self.skip_cutscene = self.in_cutscene();
        }
        let dt = if sf_render::frame_tick_budget() > 0 {
            // One tick of camera time per fixed frame: with `speed N` ticks per frame the view
            // then pans the same distance per sim second as a real-time run at speed N.
            TICK.as_secs_f32()
        } else {
            real.as_secs_f32().min(MAX_LAG.as_secs_f32())
        };
        let step_ms = stepping.elapsed().as_secs_f64() * 1000.0;
        let ticks = self.sim_tick().saturating_sub(ticks_before) as u32;
        if !held && (ticks > 0 || sf_render::frame_tick_budget() == 0) {
            self.sound_fx.ran(dt);
        }
        let frame = self.draw_frame(viewport, dt);
        let laps = crate::perf_probe::end_frame();
        let update_ms = stepping.elapsed().as_secs_f64() * 1000.0;
        // A frame whose update (the sim ticks it ran, then the drawing's build) took 100 ms or
        // more, or that came after a gap that hit the lag limit while the game ran, is named with
        // its biggest phases: the owner's "commands freeze the game for seconds" had no line in
        // the log to read the cause from.
        if !held && (update_ms >= SLOW_FRAME_MS || real >= MAX_LAG) {
            let mut big: Vec<&(&'static str, f64)> = laps.iter().filter(|l| l.1 >= 5.0).collect();
            big.sort_by(|a, b| b.1.total_cmp(&a.1));
            let phases: Vec<String> = big
                .iter()
                .take(6)
                .map(|(name, ms)| format!("{name} {ms:.0}"))
                .collect();
            let (rebuilds, rebuild_ns) = (
                sf_game::world::QUAD_REBUILDS.load(std::sync::atomic::Ordering::Relaxed),
                sf_game::world::QUAD_REBUILD_NS.load(std::sync::atomic::Ordering::Relaxed),
            );
            eprintln!(
                "spellforce: slow frame at tick {}: update {update_ms:.0} ms (since the last frame {:.0} ms), \
                 {ticks} tick(s) in {step_ms:.0} ms, draw build {:.0} ms; phases ms: {}; \
                 coarse-graph rebuilds so far {rebuilds} ({:.0} ms)",
                self.sim_tick(),
                real.as_secs_f64() * 1000.0,
                update_ms - step_ms,
                phases.join(", "),
                rebuild_ns as f64 / 1e6
            );
        }
        self.walkcam_probe(viewport, dt);
        if self.longrun.is_none() {
            return frame;
        }
        // The frame log's app share (`OPENFORCE_FRAME_LOG`, PERF-01-FRAME): the sim ticks this
        // frame ran, their wall time and the draw laps, on the window thread ahead of the
        // window's own line.
        sf_render::frame_log_app(ticks, step_ms, &laps);
        let due = self.longrun.as_mut().is_some_and(|probe| {
            probe.frame(ticks, step_ms, &laps);
            probe.due()
        });
        if due {
            let mut sizes = self.longrun_sizes();
            sizes.push(("frame.mesh_updates", frame.mesh_updates.len()));
            sizes.push((
                "frame.mesh_update_vertices",
                frame.mesh_updates.iter().map(|u| u.vertices.len()).sum(),
            ));
            sizes.push((
                "frame.fx_vertices",
                frame.effects.as_ref().map_or(0, |b| b.vertices.len()),
            ));
            sizes.push(("frame.transforms", frame.transforms.len()));
            sizes.push(("frame.fades", frame.fades.len()));
            sizes.push((
                "frame.marks_px",
                frame
                    .marks
                    .as_ref()
                    .map_or(0, |m| (m.frame.width * m.frame.height) as usize),
            ));
            sizes.push((
                "frame.hud_changes",
                frame.hud.as_ref().map_or(0, |h| h.changes.len()),
            ));
            let tick = self.sim_tick();
            if let Some(probe) = self.longrun.as_mut() {
                probe.report(tick, &sizes);
            }
        }
        frame
    }

    fn effect_art(&mut self) -> Option<std::sync::Arc<sf_render::effects::EffectArt>> {
        Game::effect_art(self)
    }

    fn scene_uploaded(&mut self, textures: usize) {
        // The renderer holds the cloned scene's pixels now; the live scene beside it only needs
        // the identities of those textures (RENDER-01-22). Textures appended since the clone
        // keep their pixels until they are uploaded.
        self.retier_uploaded();
        let freed = self.live.scene.release_texture_pixels_upto(textures);
        if std::env::var_os("OPENFORCE_RAM_DEBUG").is_some() {
            eprintln!("ram: live scene textures released: {freed} bytes");
        }
    }

    fn texture_art(&mut self) -> Option<sf_render::Art> {
        // A streaming load (PERF-01-RAM) answered its textures with their shape only; the bytes
        // the build would have read come from the art's own source (the curated folder, then
        // the install).
        self.figure_art.as_ref().map(|(art, _)| art.clone())
    }

    fn wants_exit(&self) -> bool {
        Game::wants_exit(self)
    }

    fn take_scene(&mut self) -> Option<sf_render::Scene> {
        self.take_scene_growth()
    }

    fn scene_extended(&mut self, extended: bool) {
        // The headed drawings this hand-over carried are whole now (FACE-02-36).
        self.face_scene_resident();
        if !extended {
            // A rebuilt renderer starts without the figures' poses.
            for state in self.poses.values_mut() {
                state.uploaded = None;
            }
        }
    }

    fn scene_rejected(&mut self) {
        // The renderer's copy was not the one the growth was made against: a whole scene next.
        self.handed = None;
        self.scene_changed = Some(0);
    }

    fn late_mesh_updates(&mut self, drawn: &[bool]) -> Vec<sf_render::MeshUpdate> {
        self.late_pose_updates(drawn)
    }
}

impl Game {
    fn draw_frame(&mut self, viewport: (u32, u32), dt: f32) -> LiveFrame {
        // The pointer questions this frame answers (perf16): the pick, the ground cell and what
        // stands there, kept until the frame is handed to the window (`play/frame_cache.rs`).
        self.frame_caches.borrow_mut().begin();
        let alpha = self.fixed.alpha();
        // Sim seconds since the last frame (the engine turns figures by sim time, 0x007D73B0).
        let clock = self.sim_tick() as f64 + f64::from(alpha);
        let sim_dt = ((clock - self.motion_clock) / 10.0).clamp(0.0, 1.0) as f32;
        self.motion_clock = clock;
        let mut transforms = self.live.base_transforms.clone();
        // The cut birds over the map (BIRDS-01, restored content): placed on the smooth animation
        // clock, hidden with the switch off. The drawing only.
        let bird_clock = crate::scenario::animation_seconds_at(
            self.started,
            self.sim_tick(),
            alpha,
            self.speed.offset(),
        );
        self.live.bird_transforms(bird_clock, &mut transforms);
        // Where the hero's close-up walk draws it (CAM-01-14, ours), read once: the figure loop
        // holds the motions mutably.
        let guide = self.active_walk_guide();
        let walk_yaw = self.rpg_walk_yaw();
        // A held key's walk goes on past its aim, unless the way ahead is closed.
        let walk_open = self.walk_axis() != 0.0 && !self.walk_ending;
        // The dialog camera's listener is not drawn (round 47, talk-r47 item 1): the two bottom
        // portraits show the two speakers, and the listener's own body would stand over the
        // dialog panel (the owner's "overlapping avatar portrait").
        let dialog_listener = self.dialog_listener_hidden();
        let tick = self.sim_tick();
        // Where the hero is drawn this frame, the ground there and the facing it is drawn with:
        // the third-person camera follows them (CAM-01-14). They are the figure's drawn
        // placement, which is what `0x0086E2F0` reads.
        let mut hero_at: Option<([f32; 2], f32, Option<[f32; 2]>)> = None;
        for fig in &self.live.figures {
            let Some(figure) = self.world.figure(fig.index) else {
                continue;
            };
            let motion = self.motions.entry(fig.index).or_insert_with(|| {
                FigureMotion::at((figure.cell.x, figure.cell.y), figure.direction)
            });
            let Some(slot) = transforms.get_mut(fig.node) else {
                continue;
            };
            let invisible = self
                .script
                .as_ref()
                .is_some_and(|s| s.cutscene().has_effect(fig.index, "SimpleInvis", tick));
            if !is_drawn(&self.drawn_as, fig.index, figure)
                || invisible
                || dialog_listener == Some(fig.index)
            {
                *slot = sf_render::hidden_transform();
                continue;
            }
            let rooted = self.world.rooted(fig.index);
            let next = if motion.wants_next(tick, figure.countdown, figure.anim_length) {
                self.world.peek_next_direction(fig.index)
            } else {
                figure.direction
            };
            let mut input = MotionInput::of(figure, next, rooted);
            // The walk clip's own cycle (FIG-JOB-T8): the pose pass hands the same value to the
            // clip clock, so when the clip changes (Run/War -> the low-life Retreat) the motion
            // rescales its accumulator and the stride's phase continues (the engine's
            // animation-time base, 0x007DC050 +0x1C).
            if let Some(kind) = sf_render::figure_anim::walking_clip(figure, rooted) {
                if let Some(model) = fig.model.and_then(|m| self.live.models.get(m)) {
                    // The pose pass uses the *resolved* candidate's cycle (a library without
                    // `retreat` falls back to its walk), so the motion must use the same one.
                    if let Some((kind, _)) = model.clip(kind) {
                        input.walk_cycle = model.walk_cycle(kind);
                    }
                }
            }
            // A worker's place off its cell (RTS-01-97, O5-25): the drawing's, the sim unchanged.
            motion.set_work_place(self.live.work.place(fig.index).cloned());
            motion.update(&input, tick, alpha, sim_dt);
            let curve = motion.position();
            let at = if fig.index == self.hero {
                let mut wanted = guide.map_or(curve, |g| g.project(curve));
                if self.walk_ending {
                    wanted = camera::near_the_end(figure, curve, wanted);
                }
                // The close-up draws its avatar at a steady pace (CAM-01-17), and the walk clip
                // counts the ground the body was drawn over; every other view is the curve's.
                let pace = (self.camera.third_person && input.stance == Stance::Walk)
                    .then(|| camera::steady_pace(figure, walk_open))
                    .flatten();
                if pace.is_none() {
                    self.walk_pull.end_pace();
                }
                let mut at = self.walk_pull.follow(curve, wanted);
                if let Some(pace) = pace {
                    let line = guide.filter(|_| !self.walk_ending);
                    at = self.walk_pull.paced(at, sim_dt * 10.0, pace, line);
                }
                let ground = self.walk_pull.covered(at);
                if self.camera.third_person {
                    motion.cover_ground(ground);
                }
                at
            } else {
                curve
            };
            let (x, y, z) = sf_render::drawn_position(&self.live.heights, at);
            // A work bone's own height lifts the figure (a ramp, a platform); the building's sunk
            // frame never puts its feet under the ground.
            let z = motion.work_height().map_or(z, |h| h.max(z));
            if fig.index == self.hero {
                // The pivot is the model placement plus 2.0 up and 0.22 back along the facing
                // (0x007D9DF0), the placement being where the figure is drawn: the walk's
                // curve point, the terrain under it (0x007DD2E0 sets it with 0x0087BC50) and
                // the drawn heading. A hero drawn as a marker box has no model, so the mode's
                // fallback (position + 2.0 straight up, 0x007E5230) applies and no facing is
                // passed.
                let facing = if self.camera.third_person {
                    let heading = self
                        .walk_pull
                        .face(walk_yaw.unwrap_or(motion.heading()), sim_dt);
                    fig.model.map(|_| [heading.cos(), heading.sin()])
                } else {
                    self.walk_pull.forget_facing();
                    None
                };
                hero_at = Some(([x, y], z, facing));
                self.hero_steps.sample(tick, at, motion.position());
            }
            *slot = if fig.model.is_some() {
                ground_transform(x, y, z)
            } else {
                figure_transform(x, y, z)
            };
        }
        crate::perf_probe::lap("motion");
        // A scenario's `view` step pins the capture camera for the rest of the run (the sky and
        // the sun are spots the game's own camera cannot reach): the game's camera is not
        // updated under it, so the pin holds every frame.
        let pinned = crate::scenario::view().is_some();
        // The engine stores the viewport's fov pair on every resize (CAM-01-08); the eye probe's
        // terrain smoothing reads it (CAM-01-05).
        self.camera.set_viewport(viewport.0, viewport.1);
        if !pinned {
            // A wheel step that left or entered the close-up this frame is seen next frame.
            if let (true, Some((position, ground, facing))) = (self.camera.third_person, hero_at) {
                self.camera.follow(position, ground, facing);
            }
        }
        if let Some(screen) = self.post_mortem.as_ref() {
            // The death camera orbits the corpse while the screen is up (CAMPAIGN-01-16,
            // dog-food camera 0x007E4280: 0.5 rad/s, radius 7.14, height 7); the player's
            // camera input is off with the rest of the input.
            self.camera.target = [
                f32::from(screen.cell.x) * sf_render::std_camera::CELL_SIZE,
                f32::from(screen.cell.y) * sf_render::std_camera::CELL_SIZE,
            ];
            self.camera.yaw = sf_render::std_camera::wrap_angle(
                self.camera.yaw + std::f32::consts::TAU * dt / DEATH_CAMERA_TURN_SECONDS,
            );
            let orbit = DEATH_CAMERA_RADIUS.hypot(DEATH_CAMERA_HEIGHT);
            self.camera.distance = orbit;
            self.camera.pitch = -DEATH_CAMERA_HEIGHT.atan2(DEATH_CAMERA_RADIUS);
            // The engine's camera keeps out of objects; ours walks the orbit outwards and keeps a
            // clearance to the pillars and trunks around the corpse (ours, CAMPAIGN-01-16).
            let look = Vec3::new(screen.look[0], screen.look[1], screen.look[2]);
            let eye = self.camera.view(&self.live.heights).eye;
            let clear =
                self::camera::clear_orbit(look, eye, &screen.blockers, DEATH_CAMERA_CLEARANCE);

            if clear < orbit {
                self.camera.distance = clear;
            }
        } else {
            if self.follow_hero {
                // Follow the avatar's world cell (always known), not its drawn position: a
                // respawn or a scene rebuild must not lose the camera (H15's recording).
                if let Some(cell) = self.hero_cell() {
                    let s = sf_render::std_camera::CELL_SIZE;
                    self.camera.target = [f32::from(cell.x) * s, f32::from(cell.y) * s];
                }
            }
            self.leave_dialog_camera();
            self.camera_inputs(dt);
            self.camera.update(dt);
        }
        self.view = self.camera.view(&self.live.heights);
        // A directed camera (cutscene, dialog, the cloak's flight) is the engine's scripted or
        // dialog mode: the fog is not drawn there (FOG-01, `0x007A5B80`).
        let mut directed = false;
        if let Some(view) = self.directed_view() {
            self.view = view;
            directed = true;
        }
        // The cloak's flight owns the shot while the transition plays (CAMPAIGN-01-20 draft).
        if let Some(view) = self.cloak_view(dt) {
            self.view = view;
            directed = true;
        }
        self.update_cloak(directed);
        // The RPG camera draws ground foliage farther (RENDER-05-I6a, owner 2026-12-05); a directed
        // shot and the top-down camera keep the engine's distances.
        sf_render::objects::set_adorn_rpg(self.camera.third_person && !directed);
        // The chosen plan's preview under the pointer (RTS-01-18).
        self.place_preview(&mut transforms, viewport);
        crate::perf_probe::lap("camera");
        let pose_all = std::mem::take(&mut self.pose_all);
        let mut mesh_updates = self.pose_updates(alpha, pose_all);
        mesh_updates.append(&mut self.terrain_patches);
        // The speakers' faces and the blinks (faceF1-r41, render only).
        mesh_updates.extend(self.face_updates());
        // The dialog busts of figures with a face head asset (FACE-02-20).
        self.refresh_face_busts();
        crate::perf_probe::lap("pose");
        self.anim_probe_frame(alpha);
        let camera = if let Some(v) = crate::scenario::view() {
            // A scenario's `view` step: a capture camera the game's own cannot reach (the sky).
            let mut c = sf_render::Camera::look_at(
                Vec3::new(v[0], v[1], v[2]),
                Vec3::new(v[3], v[4], v[5]),
                Vec3::Y,
            )
            .with_clip(0.4, 30_000.0);
            c.fov_y_degrees = 55.0;
            c
        } else {
            self.view.render_camera(viewport.0, viewport.1)
        };
        let effects = self.frame_effects(
            alpha,
            &camera,
            false,
            viewport.0.max(1) as f32 / viewport.1.max(1) as f32,
            f32::from(crate::scenario::day_fraction(self.sim_tick())) / 65_536.0,
        );
        if let Some(fx) = effects.as_ref() {
            // The effects' sound cues reach the sound pass as facts (SOUND-01-16).
            let hero_at = self.world.figure(self.hero).map(|f| {
                [
                    f32::from(f.cell.x) * sf_render::std_camera::CELL_SIZE,
                    f32::from(f.cell.y) * sf_render::std_camera::CELL_SIZE,
                    0.0,
                ]
            });
            let tick = self.sim_tick();
            self.sound_fx.effect_sounds(&fx.sounds, tick, hero_at);
            for fig in &self.live.figures {
                if fx.hidden.contains(&fig.index) {
                    if let Some(slot) = transforms.get_mut(fig.node) {
                        *slot = sf_render::hidden_transform();
                    }
                }
            }
        }
        // A bird flock near the camera calls now and then (ours, SOUND-01-51).
        let tick = self.sim_tick();
        if self.sound_fx.flock_call_due(tick) {
            let eye = [self.view.eye.x, self.view.eye.y, self.view.eye.z];
            let reach = crate::play::sound::FLOCK_REACH;
            // A flock over ground the player has not explored gives nothing away.
            let known = |at: [f32; 3]| {
                let [x, y] = [at[0], at[1]].map(|v| (v / sf_render::std_camera::CELL_SIZE).round());
                self.fog_cloak.shows_objects(Cell::new(x as u16, y as u16))
            };
            let at = self.live.nearest_flock(bird_clock, eye, reach, known);
            self.sound_fx.flock_call(tick, at);
        }
        // What the fog cloaks is not drawn: figures and buildings off the lit area, map objects
        // off the explored ground (FOG-01, `play/cloak.rs`).
        self.apply_cloak(&mut transforms);
        let ground_marks = self.frame_traces(&transforms, clock, camera.eye);
        let (mut effect_batch, fades) =
            effects.map_or((None, Vec::new()), |fx| (Some(fx.batch), fx.fades));
        crate::perf_probe::lap("effects");

        self.frames_since_title += 1;
        let title = (self.title_clock.elapsed() >= Duration::from_millis(500)).then(|| {
            let fps = self.frames_since_title as f32 / self.title_clock.elapsed().as_secs_f32();
            self.title_clock = Instant::now();
            self.frames_since_title = 0;
            let hero = self
                .world
                .figure(self.hero)
                .map_or(Cell::new(0, 0), |f| f.cell);
            let mode = if self.camera.third_person {
                "RPG".to_string()
            } else {
                format!("zoom {}", self.camera.step)
            };
            let selection = self
                .selected()
                .map_or_else(String::new, |slot| format!(" - selected {slot}"));
            format!(
                "OpenForce - tick {} - hero ({}, {}){selection} - {mode} - view ({:.0}, {:.0}) - {:.0} fps",
                self.sim_tick(),
                hero.x,
                hero.y,
                self.camera.target[0] / sf_render::std_camera::CELL_SIZE,
                self.camera.target[1] / sf_render::std_camera::CELL_SIZE,
                fps
            )
        });
        let look_at = (
            self.camera.target[0] / sf_render::std_camera::CELL_SIZE,
            self.camera.target[1] / sf_render::std_camera::CELL_SIZE,
        );
        let silhouette = self.sync_hud(viewport, look_at);
        // A cinematic owns the screen while the cloak plays: no HUD, like a cutscene does.
        let hud = if self.cloak.is_some() {
            None
        } else {
            self.ui
                .as_mut()
                .and_then(|ui| ui.hud_layer(viewport, &self.world, self.hero))
        };
        crate::perf_probe::lap("hud_layer");
        // The marks go under the HUD: where the HUD is transparent the world shows them. They
        // are a small picture of their own, laid at their place by the window.
        let marks = self
            .marks_overlay(viewport, dt)
            .and_then(sf_render::marks::Overlay::into_layer);
        // The figures' rings are the scene's (the marks pass above collected them).
        if let Some(batch) = effect_batch.as_mut() {
            batch.push_rings(&self.scene_rings, self.view.eye.to_array());
        }
        crate::perf_probe::lap("hud_marks");
        // The developer menu is its own picture above the HUD (ours, G1/I10).
        let top = self.devmenu_layer(viewport);
        crate::perf_probe::lap("devmenu");
        // The game menu is a picture of its own over the HUD; the window dims what is under it.
        let menu = if self.cloak.is_some() {
            None
        } else {
            self.ui.as_mut().and_then(|ui| ui.menu_layer(viewport))
        };
        crate::perf_probe::lap("menu_layer");
        // The original's shadow box of the camera mode (0x007E6000, 0x007E6080; a scripted or
        // dialog camera keeps the base mode's, 0x007E5F90): a pinned capture view says nothing.
        let pinned = crate::scenario::view().is_some();
        let shadow_half = (!pinned).then(|| {
            if directed {
                sf_render::gpu::BASE_SHADOW_HALF
            } else if self.camera.third_person {
                sf_render::gpu::THIRD_PERSON_SHADOW_HALF
            } else {
                sf_render::gpu::standard_shadow_half(self.camera.distance)
            }
        });
        // Our own box follows the standard camera's zoom; the other views keep the fallback.
        let shadow_focus =
            (!pinned && !directed && !self.camera.third_person).then_some(self.camera.distance);
        // The frame's pointer answers go with it: between frames every question is asked afresh.
        self.frame_caches.borrow_mut().end();
        LiveFrame {
            camera,
            transforms,
            mesh_updates,
            title,
            overlay: None,
            image_patch: Default::default(),
            hud,
            marks,
            top,
            menu,
            pointer_lock: self.pointer_lock(),
            // The game's cursor (UI-01-35) is the window's own pointer, so it never trails the
            // hand (I8); a scenario run composes it into the HUD and hides the system one.
            cursor: self.ui.as_ref().and_then(GameUi::cursor_image),
            target_cursor: self
                .ui
                .as_ref()
                .is_some_and(|ui| ui.software_cursor() && ui.cursor_drawn()),
            day_fraction: Some(crate::scenario::frame_day_fraction(self.sim_tick(), alpha)),
            fog_shift: Some(self.camera.distance),
            shadow_half,
            shadow_focus,
            effects: effect_batch,
            fades,
            looks: self.live.node_looks(),
            splashes: self.take_splashes(),
            ground_marks: Some(ground_marks),
            sea: crate::scenario::sea(),
            clock: crate::scenario::clock()
                .or_else(|| crate::scenario::running_clock(self.sim_tick())),
            // The weather: a forced kind (a `weather` step) rides, else a pinned run holds the
            // clear default while a live run carries the map's own machine (RENDER-03-10).
            weather: crate::scenario::weather().or_else(|| {
                (crate::scenario::is_pinned() && !crate::scenario::weather_sim())
                    .then_some(sf_render::weather::WeatherKind::Clear)
            }),
            weather_hold: crate::scenario::weather_hold(),
            weather_transition: crate::scenario::weather_transition(),
            tick: self.sim_tick(),
            // A scenario run steps the cloth by its own clock, not by the frames drawn.
            weather_origin: Some((
                self.sim_tick().saturating_sub(self.ticks_run),
                std::mem::replace(&mut self.drawn_before, true),
            )),
            cloth_clock: crate::scenario::is_pinned().then(|| self.sim_tick() as f64 * 0.1),
            precipitation: Some(sf_ui::options_levels::Graphics::of(&self.settings).weather),
            // The sim's weather scheduler (RENDER-03-19, chunk `0x2B`): the render director
            // follows its slot and ramp instead of its own picks.
            sim_weather: Some((
                self.world.weather.slot,
                self.world.weather.ramp(self.sim_tick() as u32),
            )),
            silhouette,
            pace: (self.speed_now, self.speed.offset()),
        }
    }

    /// The sizes of everything that could grow over a session, for the long-run probe
    /// (`OPENFORCE_PROFILE`, perf2-r39).
    fn longrun_sizes(&self) -> Vec<(&'static str, usize)> {
        let (mut alive, mut dead) = (0, 0);
        let mut total = 0;
        for (_, f) in self.world.figures() {
            total += 1;
            if f.is_free() {
                continue;
            }
            if f.has_flag(sf_game::figure::figure_flags::DEAD) {
                dead += 1;
            } else {
                alive += 1;
            }
        }
        let mut sizes = vec![
            ("world.figures", total),
            ("world.alive", alive),
            ("world.dead", dead),
            ("world.vfx", self.world.visual_effects.len()),
            ("live.figures", self.live.figures.len()),
            ("scene.nodes", self.live.scene.nodes.len()),
            ("scene.meshes", self.live.scene.meshes.len()),
            (
                "scene.vertices",
                self.live
                    .scene
                    .meshes
                    .iter()
                    .map(|m| m.vertices.len())
                    .sum(),
            ),
            ("live.models", self.live.models.len()),
            ("live.object_anims", self.live.object_anims.len()),
            ("motions", self.motions.len()),
            ("poses", self.poses.len()),
            ("drawn_as", self.drawn_as.len()),
            ("heads", self.heads.len()),
            ("fx.floaters", self.fx.floaters.len()),
            ("fx.last_fight", self.fx.last_fight.len()),
            ("selection", self.selection.len()),
            (
                "portraits",
                self.production_portraits.borrow().len() + self.hero_slot_portraits.borrow().len(),
            ),
        ];
        if let Some(script) = self.script.as_ref() {
            let c = script.cutscene();
            sizes.push(("cut.effects", c.effects.values().map(Vec::len).sum()));
            sizes.push((
                "cut.world_effects",
                c.world_effects.values().map(Vec::len).sum(),
            ));
            sizes.push(("script.warnings", script.warnings().len()));
        }
        sizes.extend(self.sync.probe_sizes());
        sizes.extend(self.sound_fx.probe_sizes());
        if let Some(ui) = self.ui.as_ref() {
            sizes.extend(ui.probe_sizes());
        }
        sizes
    }

    /// The scene nodes whose flat shade the shine-through setting draws (UI-01-SHADES,
    /// RENDER-06-XRAY-01): every live figure the engine's pass lists (0x008919C0 leaves out
    /// the dead and the reserved-only, record flags 0x0A), with its side code - the shader
    /// paints a hostile red and every other the light blue. A worker inside a building is
    /// listed like any figure: the engine has no rule that hides one. Empty when the setting is off, and while a
    /// cutscene or a dialog runs (owner, 11-06: the staged pictures show no silhouettes). The
    /// original draws its flat shades in the standard camera only (UI-01-SHADES: 0x007A5B80
    /// hands the object renderers the flag only while the view's camera mode, 0x007E66B0, is
    /// 0; their pass is 0x008919C0), so the third-person camera draws none either.
    fn silhouette_nodes(&self) -> Vec<(usize, u8)> {
        if !self.shine_through
            || self.camera.third_person
            || self.in_cutscene()
            || self.ui.as_ref().is_some_and(GameUi::dialog_open)
        {
            return Vec::new();
        }
        self.live
            .figures
            .iter()
            .filter_map(|fig| {
                let f = self.world.figure(fig.index)?;
                use sf_game::figure::figure_flags;
                if f.is_free()
                    || f.has_flag(figure_flags::DEAD)
                    || f.has_flag(figure_flags::RESERVED_ONLY)
                {
                    return None;
                }
                // `Side`'s numbering, as the marks draw the rings': own, hostile, neutral —
                // the shader's codes are 1 own, 2 neutral (both blue), 3 hostile (red).
                let side = match self.side_of(f) {
                    sf_render::marks::Side::Own | sf_render::marks::Side::OwnBuilding => 1,
                    sf_render::marks::Side::Hostile | sf_render::marks::Side::HostileMonument => 3,
                    _ => 2,
                };
                Some((fig.node, side))
            })
            .collect()
    }
}

/// Whether `figure` in `slot` is the figure the slot's mesh was built for (`Game::drawn_as`).
/// A vanished figure (or a corpse past its rot) is out of the world and not drawn.
/// The camera as the minimap's view mark shows it: its target in cells and the heading of its
/// forward vector (`StdCamera::view`).
pub(crate) fn camera_mark(
    camera: &sf_render::std_camera::StdCamera,
    target_cell: (f32, f32),
) -> sf_ui::CameraMark {
    let (sin_yaw, cos_yaw) = camera.yaw.sin_cos();
    let (sin_pitch, cos_pitch) = camera.pitch.sin_cos();
    sf_ui::CameraMark::new(
        target_cell,
        [-sin_yaw * cos_pitch, cos_yaw * cos_pitch, sin_pitch],
    )
}

fn is_drawn(drawn_as: &BTreeMap<u16, (u16, [u16; 16])>, slot: u16, figure: &Figure) -> bool {
    !figure.is_free()
        && !World::is_released(figure)
        && drawn_as.get(&slot) == Some(&(figure.unit_id, figure.equipment))
}

pub fn parse_cell(text: &str, flag: &str) -> R<Cell> {
    let bad = || {
        err(
            ErrorKind::Schema,
            format!("--{flag} expects X,Y cells, got '{text}'"),
        )
    };
    let (x, y) = text.split_once(',').ok_or_else(bad)?;
    Ok(Cell::new(
        x.trim().parse().map_err(|_| bad())?,
        y.trim().parse().map_err(|_| bad())?,
    ))
}

/// Whether the lighting lab's F11 key is allowed (`--devtweak`, or a scenario's `set devtweak on`).
pub fn devtweak_enabled() -> bool {
    devmenu::lab_enabled()
}

/// Allow the lighting lab's F11 key (`--devtweak`, or a scenario's `set devtweak on`).
pub fn set_devtweak(on: bool) {
    devmenu::set_lab_enabled(on);
}

/// Whether the arguments ask for the old bounded capture path rather than the live view.
pub fn bounded_requested(args: &Args) -> bool {
    [
        "frames",
        "steps",
        "tick",
        "out",
        "metadata",
        "run-dir",
        "object-mesh",
        "object-texture",
        "figure-mesh",
        "figure-skin",
        "figure-skeleton",
        "figure-animation",
        "figure-texture",
        "terrain-texture",
        "texture-root",
    ]
    .iter()
    .any(|k| args.value(k).is_some())
        || args.flag("headless")
        || args.flag("placeholder")
}

/// `openforce play`: the live window, or with `--headless` one offscreen frame.
pub fn run(args: &Args) -> R<()> {
    let map = args
        .value("map")
        .map(PathBuf::from)
        .ok_or_else(|| err(ErrorKind::Schema, "play needs --map <file.map>"))?;
    let install = find_install(&map, args.value("install"));
    // The curated game folder (the setup's output) before any art or model is opened.
    crate::install::point_at_gamedata(install.as_deref(), None);
    let LoadedWorld {
        mut world,
        notes,
        placed,
        avatar,
        start_point,
        avatar_spells,
    } = load_world(&map, install.as_deref())?;
    for note in &notes {
        eprintln!("spellforce: note: {note}");
    }
    let at = args
        .value("hero")
        .map(|t| parse_cell(t, "hero"))
        .transpose()?;
    let forced = args.u32_of("figure")?.map(|v| v as u16);
    let hero = choose_hero_with_book(
        &mut world,
        forced,
        at.or(start_point),
        avatar,
        &avatar_spells,
    )?;
    // The first placement binds the player to the map's start (CAMPAIGN-01-13).
    if let Some(start) = world.map_start.filter(|_| world.platform != 0) {
        world.bind_at_start(HERO_OWNER, start);
    }
    let (art, map_doc) = open_art(&map, install.as_deref());
    let live_art = art
        .as_ref()
        .zip(map_doc.as_ref())
        .map(|(a, d)| LiveArt::from_map(a, d).with_world_placements(render_placements(&world), d));
    if live_art.is_none() {
        eprintln!("spellforce: note: no install art: flat terrain and box figures");
    }
    let live = build_live_scene_with(&world, Some(hero), live_art.as_ref())?;
    drop(live_art);
    let mut game = Game::new(world, live, hero, !args.flag("no-border-scroll"));
    game.attach_art(art, sf_render::HeroLook::default());
    // The avatar is selected when a map starts (owner finding 11-06; the detail view's bust and
    // the order senders' selection, INPUT-01-22). After the art: the bust is built at the change.
    game.select(Some(hero));
    if let Some(target) = args.value("walk") {
        game.order_hero(parse_cell(target, "walk")?);
    }
    let hero_cell = game.world.figure(hero).map_or(Cell::new(0, 0), |f| f.cell);
    eprintln!(
        "spellforce: {} figures placed from the map; hero is figure {hero} at ({}, {})",
        placed, hero_cell.x, hero_cell.y
    );
    let width = args.u32_of("width")?.unwrap_or(1280);
    let height = args.u32_of("height")?.unwrap_or(720);

    if args.flag("headless") {
        let steps = args.u64_of("steps")?.unwrap_or(0);
        for _ in 0..steps {
            game.step_once();
        }
        game.camera.update(10.0);
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let id = map
            .file_stem()
            .map_or_else(|| "play".to_string(), |s| s.to_string_lossy().into_owned());
        let root = rundir::run_root(&cwd, args.value("run-dir"), &id)?;
        let out = rundir::resolve_in(&root, args.value("out").unwrap_or("play.png"))?;
        let Some(frame) = game.offscreen(width, height)? else {
            println!("{{\"status\":\"skipped\",\"reason\":\"no wgpu adapter\"}}");
            return Ok(());
        };
        write_png(&out, &frame)?;
        let final_cell = game.world.figure(hero).map_or(Cell::new(0, 0), |f| f.cell);
        println!(
            "{}",
            serde_json::json!({
                "status": "captured",
                "image": out.to_string_lossy(),
                "tick": game.world.tick,
                "hero_cell": [final_cell.x, final_cell.y],
                "sim_hash": format!("{:016x}", game.world.state_hash()),
                // The rules the world runs (round 47, second pass): a replay names them.
                "rules_hash": format!("{:016x}", game.world.rules.hash()),
                "mods": game.world.mods,
                "mods_hash": game.world.mods_hash,
            })
        );
        return Ok(());
    }

    // The window's surface is configured when it opens: hand it the player's HDR row
    // (`Graphic.Hdr`, RENDER-02, hdr-r51). Off and auto need no HDR surface.
    sf_render::set_hdr(sf_render::HdrOutput::from_setting(
        game.settings.int("Graphic", "Hdr", 1),
    ));
    // The post chain (lane visao31): the screen-space ambient occlusion and the cautious bloom,
    // both off by default. `OPENFORCE_AO` / `OPENFORCE_BLOOM` stand over the settings file, so a
    // review run (or a scenario fixture) can ask for one without touching the player's settings.
    let flag = |key: &str, env: &str| {
        std::env::var(env)
            .ok()
            .map(|v| !matches!(v.trim(), "0" | "off" | "false"))
            .unwrap_or_else(|| game.settings.int("Graphic", key, 0) != 0)
    };
    sf_render::quality::set_ao(flag("Ao", "OPENFORCE_AO"));
    sf_render::quality::set_bloom(flag("Bloom", "OPENFORCE_BLOOM"));
    // The two cost rows of the Enhancements page (PERF-01-GPU-61): the samplers' anisotropy and
    // the mirror's size, read when the renderer is made. Defaults are today's look.
    crate::shell::apply_graphics(&sf_ui::options_levels::Graphics::of(&game.settings));
    let options = WindowOptions {
        title: "OpenForce".to_string(),
        width,
        height,
        fullscreen: false,
    };
    let scene = game.live.scene.clone();
    let max_frames = args.u64_of("max-frames")?;
    let report = run_live(&scene, &options, &mut game, max_frames)?;
    eprintln!(
        "spellforce: closed after {} frame(s), tick {} ({})",
        report.frames_presented, game.world.tick, report.adapter
    );
    Ok(())
}
