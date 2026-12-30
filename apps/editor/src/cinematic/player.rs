// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene as a video player: the scene, the transport and the camera objects.
//!
//! The timeline panel (`super::view`) reads a cutscene as tracks. This module plays it: the
//! cutscene's map is drawn from the cutscene camera at the playhead, the actors stand where their
//! `Goto`s have put them, the spoken line is shown as a subtitle, and the transport scrubs, plays
//! and steps through the scene.
//!
//! # The camera
//!
//! A cutscene's camera is a sequence of programs: an `ExecuteCameraScript{Script = P}` step runs
//! the file-level program `P` from that step on, and the program's own clock starts at 0
//! (CUTSCENE-01-06, `ScriptStart` 0x007E9190). The player evaluates exactly that with the
//! renderer's own [`CutsceneCamera`], so the eye and the look are the engine's: the flight walks
//! the uniform Catmull-Rom curve at constant arc-length speed, the file's `SetCorrection` counts,
//! and a point's `ScriptSplineLookAt*` becomes the look when the walk passes it (CUTSCENE-01-06 and
//! CUTSCENE-01-22, which also give the point markers their units).
//!
//! Seeking **backwards** rebuilds the camera from the program and steps forward again: the flight's
//! look blend and its cursor-speed ramp are per-step state, so a jump cannot start from the middle.
//! [`PlayerState::camera_at`] is the one place that decides this, and the test
//! `a_backward_seek_shows_the_engine_s_own_view` holds it to the engine's straight stepping.
//!
//! # The actors
//!
//! A map's unit placements (chunk `0xC`) carry the placement's cell in their leading pair, the
//! placed chunk-2024 unit in `+6`, and — established here — the figure's **npc id** in `+8`
//! (`docs/spec/CUTSCENE-01.md` CUTSCENE-01-23). The npc id is what a cutscene's actions name, so
//! the map gives every actor its start; a `Goto` then moves that npc from its step's time on
//! (CUTSCENE-01-18, its `X`/`Y` are map cells). Npc 0 is the avatar, which has no placement of its
//! own: it stays a marker.
//!
//! The scene's cast is drawn as **its own dressed figures** (`crate::place::art`'s model, the one
//! the Data tab's unit preview builds): each walks its gotos interpolated on the playhead, faces
//! the way it goes, and plays the clip the step asks for — the walk clip while it walks, its
//! talking movie while it speaks, its idle one otherwise (CUTSCENE-01-24).
//!
//! # The picture
//!
//! The scene is the map viewport's ([`crate::terrain::scene`]: the ground with the game's ground
//! textures, the water, the objects and buildings) plus the map's figures, drawn offscreen through
//! `sf_render` and shown as an egui texture — the preview's pattern, so the panel needs no device
//! from the shell. The markers (spline points and their look-at targets) are painted over the
//! picture from the same view's projection.
//!
//! The scene is **cached per map** (`built_for`) and a map a step opens is built on the frame after
//! it opens, so the timeline is on screen at once and the picture says "Loading map…" until the
//! scene is there (`settle_map`).
//!
//! # Editing
//!
//! A dragged marker or "add camera point here" is a [`spline::Edit`] handed to the panel
//! ([`Action`]); `super::view` writes it through the spline writer, which patches the mod's copy,
//! checks it and reads it back. This module never writes a file.

use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sf_render::cutscene_camera::CutsceneCamera;
use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::scene::{Node, NodeKind, Scene, Vertex};
use sf_render::std_camera::{to_render, View, CELL_SIZE, HEIGHT_UNIT};
use sf_render::{Art, CameraSpec, ClipKind, FigureModel, Mat4, Vec3};

use super::spline;

/// The picture's format: sRGB bytes, the colour space egui's textures take.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// The longest edge the picture is rendered at (a big window does not re-render the map at 4K).
const MAX_EDGE: u32 = 1280;
/// How far along the view's forward direction "add camera point here" puts the look-at target, in
/// world units (`ours`: a free-fly view stores no look target, so its own aim stands in).
pub const LOOK_DISTANCE: f64 = 20.0;
/// A line with no following line stays up at least this long, in seconds (`ours`: the speech
/// clip's own length is the sim's `mp3_seconds`, CUTSCENE-01-05, and is not decoded here).
pub const LINE_HOLD: f64 = 3.0;
/// Reading pace for the fallback line hold (`ours`).
const CHARS_PER_SECOND: f64 = 14.0;
/// A marker's radius in pixels.
const MARKER_RADIUS: f32 = 5.0;
/// How near the pointer must be to grab a marker, in pixels.
const GRAB: f32 = 10.0;
/// The picture's aspect ratio: the game's own frame.
const PICTURE_ASPECT: f32 = 16.0 / 9.0;
/// How often the scene view re-poses a walking or talking figure, in poses a second of scene time
/// (`ours`: the shipped clips key 25 a second; 20 is smooth at this picture's size and costs a
/// fraction of a frame for a cast of a dozen).
const POSE_STEPS_PER_SECOND: f64 = 20.0;
/// The "Follow actor" view: how far the eye stands from the actor (world units) and the height of
/// the point it looks at above the ground. Ours, not the engine's.
const FOLLOW_DISTANCE: f32 = 5.0;
const FOLLOW_CHEST: f32 = 1.2;

/// A camera program a scene's step runs, and when.
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    /// Seconds from the cutscene's start (the step's key / 10).
    pub start: f64,
    /// The program's own name, as the script spells it.
    pub name: String,
    /// The program's text (the `[[ … ]]` literal's content).
    pub text: String,
    /// The program's window in seconds (its last flight's end).
    pub window: f64,
}

/// A spoken line: when it starts, who says it, what it says and the speech file behind it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub start: f64,
    /// The speaker's npc id (0 = the avatar).
    pub speaker: u32,
    pub text: String,
    /// The loose speech file the panel found for the line's tag, when it did. The player does
    /// not rely on it: it reads the file itself from the mod, the loose folders and the install's
    /// paks (`super::audio::Source`), because a retail install keeps its speech in the paks.
    pub speech: Option<PathBuf>,
    /// The line's tag, the speech stem (`Darius001`); empty for a line with no speech.
    pub tag: String,
    /// How long the voice lasts, in seconds, once its file has been read (the player fills it
    /// in). The subtitle and the talking movie last this long; until then the reading pace of
    /// the text is used.
    pub audio_seconds: Option<f64>,
}

/// An animation step's effect on one actor: the talking movie started or stopped at `at`
/// (`TalkAnimPlay`/`TalkAnimStop`, `CGdsFigureSetTalkingFlag`; CUTSCENE-01-21).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anim {
    pub at: f64,
    pub npc: u32,
    /// `true` for `TalkAnimPlay`, `false` for `TalkAnimStop`.
    pub talking: bool,
}

/// An actor's start on the map: the placement's cell and unit type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actor {
    pub npc: u32,
    pub unit: u16,
    pub cell: (u16, u16),
    /// The placement's angle word (whole degrees, the `0xC` record's `+4` word).
    pub angle: u16,
}

/// A `Goto` (or `TeleportAvatar`) that moves an npc at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    pub at: f64,
    pub npc: u32,
    pub cell: (u16, u16),
}

/// Where an actor is drawn at a time: its interpolated place, the way it faces, and whether it is
/// walking (its walk clip) or standing (its idle one).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// The drawn place in map cells, fractional between two cells while walking.
    pub at: (f32, f32),
    /// The facing in the map's own frame: whole degrees, the placement's `+4` word, turned by
    /// `sf_render::objects::object_transform`'s convention (counter-clockwise in game x/y).
    pub facing: f32,
    pub walking: bool,
    /// Seconds into the current walk (the walk clip's phase).
    pub walked: f64,
}

/// Everything the player needs from the panel's state for one scene. `super::view` builds it,
/// because it owns the cutscene, its timeline and the text table.
#[derive(Clone, Debug, Default)]
pub struct SceneInput {
    pub name: String,
    /// The scene's own length in seconds (its last step).
    pub seconds: f64,
    /// The steps' times in seconds, ascending (the "step" buttons).
    pub steps: Vec<f64>,
    pub cues: Vec<Cue>,
    pub lines: Vec<Line>,
    pub moves: Vec<Move>,
    /// The `TalkAnimPlay`/`TalkAnimStop` steps, in script order.
    pub animations: Vec<Anim>,
    /// The npcs the scene acts on (its actor tracks): drawn at their current cell.
    pub cast: Vec<u32>,
    /// The install the map and the art are read from.
    pub install: String,
    /// The script tree the camera splines are read from.
    pub lua_root: PathBuf,
    /// The project's mod folder: its copy of a file shadows the install's.
    pub mod_dir: Option<PathBuf>,
    /// The platform the cutscene's script belongs to (the map is table 2052's row).
    pub platform: Option<u32>,
    /// A map the user opened by hand; `None` resolves the cutscene's own platform.
    pub map_path: Option<PathBuf>,
    /// The text language the panel shows (the game's default is 1); speaker names are read in
    /// it. 0 (not set) reads the game's default.
    pub language: u8,
}

impl SceneInput {
    /// A cheap fingerprint: the stage and the map are rebuilt only when this changes.
    pub fn signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.name.hash(&mut hasher);
        self.seconds.to_bits().hash(&mut hasher);
        self.platform.hash(&mut hasher);
        self.map_path.hash(&mut hasher);
        self.install.hash(&mut hasher);
        self.lua_root.hash(&mut hasher);
        for cue in &self.cues {
            cue.start.to_bits().hash(&mut hasher);
            cue.name.hash(&mut hasher);
            cue.text.hash(&mut hasher);
        }
        for line in &self.lines {
            line.start.to_bits().hash(&mut hasher);
            line.speaker.hash(&mut hasher);
            line.text.hash(&mut hasher);
        }
        for step in &self.moves {
            step.at.to_bits().hash(&mut hasher);
            step.npc.hash(&mut hasher);
            step.cell.hash(&mut hasher);
        }
        for anim in &self.animations {
            anim.at.to_bits().hash(&mut hasher);
            anim.npc.hash(&mut hasher);
            anim.talking.hash(&mut hasher);
        }
        self.cast.hash(&mut hasher);
        hasher.finish()
    }

    /// The scene's playable length: the last step and the last camera flight's end, whichever is
    /// later (a program runs past the last key; CUTSCENE-01-06).
    pub fn duration(&self) -> f64 {
        let mut end = self.seconds;
        for cue in &self.cues {
            end = end.max(cue.start + cue.window);
        }
        end.max(0.1)
    }
}

/// The stage the player evaluates at the playhead: the scene's fixed data.
#[derive(Clone, Debug, Default)]
pub struct Stage {
    pub name: String,
    pub seconds: f64,
    pub steps: Vec<f64>,
    pub cues: Vec<Cue>,
    pub lines: Vec<Line>,
    pub actors: Vec<Actor>,
    pub moves: Vec<Move>,
    /// The `TalkAnimPlay`/`TalkAnimStop` steps (the actor's talking movie).
    pub animations: Vec<Anim>,
    /// The npcs the scene acts on (its actor tracks), drawn at their cell.
    pub cast: Vec<u32>,
    pub heights: Vec<u16>,
    pub side: u16,
    pub map_path: Option<PathBuf>,
    /// The cast's walk speed blocks (percent, 100 = the hero's), by npc id, from each unit's
    /// creature row. A walker listed here walks at the engine's step time ([`goto_seconds`]);
    /// one that is not listed walks at the `speed` it is asked for.
    pub walk_speeds: BTreeMap<u32, u16>,
    /// The engine's job table (`data/jobdata.des`, FIG-JOB-02): a walk's step cost is the row of
    /// the job it runs, not a constant. `None` without an install; [`HERO_WALK_ROW`] stands in.
    pub jobs: Option<sf_game::JobTable>,
    /// Each goto's route, by the walk's own key (`route_key`: npc, start time, target cell): the
    /// cells the engine's path search walks (`plan_route`), the first being the cell the walk
    /// starts on. **Keyed by value, not by list position**, so an edit that changes a goto can
    /// never draw another walk's route: a walk whose key the stage does not hold is the straight
    /// line between the cells.
    pub routes: Routes,
}

/// The key a goto's route is stored under: its actor, its time (`f64` bits, so it is ordered) and
/// its target cell. Two identical gotos share one route, which is right - they are the same walk.
pub type RouteKey = (u32, u64, (u16, u16));

/// A scene's walks' routes, by [`RouteKey`].
pub type Routes = BTreeMap<RouteKey, Vec<(u16, u16)>>;

/// The key a goto's route is stored under.
pub fn route_key(npc: u32, at: f64, cell: (u16, u16)) -> RouteKey {
    (npc, at.to_bits(), cell)
}

impl Stage {
    /// The table row a scripted `Goto` walks on: `J38` (`Goto`) from the install's job table, else
    /// the shipped table's own `790 ms` ([`HERO_WALK_ROW`]).
    pub fn walk_row(&self) -> u32 {
        self.jobs
            .as_ref()
            .map(|jobs| jobs.row(sf_game::JobId::GOTO))
            .filter(|row| *row > 0)
            .unwrap_or(HERO_WALK_ROW)
    }
}

impl Stage {
    /// The scene's playable length (see [`SceneInput::duration`]).
    pub fn duration(&self) -> f64 {
        let mut end = self.seconds;
        for cue in &self.cues {
            end = end.max(cue.start + cue.window);
        }
        end.max(0.1)
    }

    /// The cell an npc stands on at `time`: its placement's, moved by every goto up to then.
    pub fn cell_at(&self, npc: u32, time: f64) -> Option<(u16, u16)> {
        let mut cell = self
            .actors
            .iter()
            .find(|actor| actor.npc == npc && npc != 0)
            .map(|actor| actor.cell);
        for step in self.moves.iter().filter(|step| step.npc == npc) {
            if step.at <= time + 1e-9 {
                cell = Some(step.cell);
            }
        }
        cell
    }

    /// The world position the engine looks at for a figure: its cell x 1.4 on the terrain's height
    /// (CUTSCENE-01-06).
    pub fn anchor(&self, npc: u32, time: f64) -> Option<[f64; 3]> {
        let (x, y) = self.cell_at(npc, time)?;
        let ground = self.ground(x, y).map_or(0.0, f64::from);
        Some([
            f64::from(x) * f64::from(CELL_SIZE),
            f64::from(y) * f64::from(CELL_SIZE),
            ground,
        ])
    }

    /// The drawn height of a cell (renderer units), `None` outside the map.
    pub fn ground(&self, x: u16, y: u16) -> Option<f32> {
        let side = usize::from(self.side);
        if x >= self.side || y >= self.side {
            return None;
        }
        self.heights
            .get(usize::from(y) * side + usize::from(x))
            .map(|raw| f32::from(*raw) * HEIGHT_UNIT)
    }

    /// Where an actor is **drawn** at `time`: its placement moved by every goto up to then. A walk
    /// the stage holds a route for ([`Stage::routes`]) is drawn **along that route**, cell by cell
    /// at the engine's own step times (FIG-JOB-08: each step's direction, its turn penalty and the
    /// carried fraction), so the figure goes round an obstacle instead of through it; a walk
    /// without a route is the straight line between the cells, walked at `speed` (`speed` is the
    /// figure's own walk cadence in cells a second, from its model's walk clip).
    ///
    /// The camera's own anchor ([`Stage::anchor`]) stays on the cells the sim knows — a cutscene's
    /// look does not follow the drawn half-cell (CUTSCENE-01-06); only the figure is drawn
    /// between them.
    pub fn motion_at(&self, npc: u32, time: f64, speed: f64) -> Option<Motion> {
        // Npc 0 is the avatar: no placement, and no unit of its own (CUTSCENE-01-23), so it
        // stays a marker.
        if npc == 0 {
            return None;
        }
        let actor = self.actors.iter().find(|actor| actor.npc == npc)?;
        let mut cell = (f32::from(actor.cell.0), f32::from(actor.cell.1));
        let mut facing = f32::from(actor.angle);
        let speed = speed.max(0.05);
        let walk_row = self.walk_row();
        for step in self.moves.iter().filter(|step| step.npc == npc) {
            let to = (f32::from(step.cell.0), f32::from(step.cell.1));
            let dx = to.0 - cell.0;
            let dy = to.1 - cell.1;
            let distance = (dx * dx + dy * dy).sqrt();
            if time < step.at {
                return Some(Motion {
                    at: cell,
                    facing,
                    walking: false,
                    walked: 0.0,
                });
            }
            let walk_speed = self.walk_speeds.get(&npc).copied();
            let route = self
                .routes
                .get(&route_key(npc, step.at, step.cell))
                .map(Vec::as_slice)
                .filter(|route| route.len() >= 2);
            if let Some(route) = route {
                let durations = step_durations(route, walk_speed, speed, walk_row);
                let length: f64 = durations.iter().sum();
                if length > 1e-6 && time <= step.at + length {
                    let walked = time - step.at;
                    let (at, facing) = place_on_route(route, &durations, walked)?;
                    return Some(Motion {
                        at,
                        facing,
                        walking: true,
                        walked,
                    });
                }
                if let Some((x, y)) = route.last() {
                    cell = (f32::from(*x), f32::from(*y));
                }
                if route.len() >= 2 {
                    let mut it = route.iter().rev();
                    let last = it.next();
                    let before = it.next();
                    if let (Some(last), Some(before)) = (last, before) {
                        facing = direction_facing(*before, *last);
                    }
                }
                continue;
            }
            if distance > 1e-3 {
                facing = dy.atan2(dx).to_degrees();
            }
            let length = match walk_speed {
                Some(walk_speed) => {
                    goto_seconds(dx.abs() as u32, dy.abs() as u32, walk_speed, walk_row)
                }
                None => f64::from(distance) / speed,
            };
            if length > 1e-6 && time <= step.at + length {
                let walked = time - step.at;
                let progress = (walked / length).clamp(0.0, 1.0) as f32;
                return Some(Motion {
                    at: (cell.0 + dx * progress, cell.1 + dy * progress),
                    facing,
                    walking: true,
                    walked,
                });
            }
            cell = to;
        }
        Some(Motion {
            at: cell,
            facing,
            walking: false,
            walked: 0.0,
        })
    }

    /// When the npc's talking movie started, while it plays at `time`: a `TalkAnimPlay` step no
    /// `TalkAnimStop` has followed, or a line of this speaker, whose `CGdsCutSceneText` sets the
    /// speaker's IS_TALKING flag (CUTSCENE-01-05).
    pub fn talking_since(&self, npc: u32, time: f64) -> Option<f64> {
        let mut since: Option<f64> = None;
        for anim in self
            .animations
            .iter()
            .filter(|anim| anim.npc == npc && anim.at <= time + 1e-9)
        {
            since = if anim.talking { Some(anim.at) } else { None };
        }
        if let Some(line) = self.line_at(time) {
            if line.speaker == npc && since.is_none_or(|at| line.start > at) {
                since = Some(line.start);
            }
        }
        since
    }

    /// The camera program running at `time`, with the program's own clock.
    pub fn cue_at(&self, time: f64) -> Option<(&Cue, f64)> {
        let mut found: Option<&Cue> = None;
        for cue in self.cues.iter().filter(|cue| cue.start <= time + 1e-9) {
            if found.is_none_or(|current| cue.start >= current.start) {
                found = Some(cue);
            }
        }
        found.map(|cue| (cue, (time - cue.start).max(0.0)))
    }

    /// The cue that frames `time` in the scene view: the program running at the playhead, or -
    /// before the first program starts - the **first** program at its own start. That is the
    /// scene's first frame: the editor shows it instead of leaving the picture black until the
    /// playhead reaches the first camera (UX-21).
    ///
    /// The picture and its markers use this; [`Stage::cue_at`] is the strict form (the program
    /// that is actually running), kept for callers that need the running clock only.
    pub fn cue_for_frame(&self, time: f64) -> Option<(&Cue, f64)> {
        if let Some(found) = self.cue_at(time) {
            return Some(found);
        }
        self.cues
            .iter()
            .min_by(|a, b| a.start.total_cmp(&b.start))
            .map(|cue| (cue, 0.0))
    }

    /// The line shown at `time`: the last one that started, while it is still up. A line lasts
    /// until the next one starts; the last line of the scene holds for [`LINE_HOLD`] or reading
    /// pace, whichever is longer (`ours`, see the module docs).
    pub fn line_at(&self, time: f64) -> Option<&Line> {
        let (line, start) = self
            .lines
            .iter()
            .filter(|line| line.start <= time + 1e-9)
            .fold(None::<(&Line, f64)>, |found, line| {
                if found.is_none_or(|(_, at)| line.start >= at) {
                    Some((line, line.start))
                } else {
                    found
                }
            })?;
        let next = self
            .lines
            .iter()
            .filter(|next| next.start > start + 1e-9)
            .map(|next| next.start)
            .fold(None::<f64>, |best, at| Some(best.map_or(at, |b| b.min(at))));
        // The voice's own length when its file has been read, else the reading pace.
        let hold = line
            .audio_seconds
            .map_or_else(|| reading_time(&line.text), |seconds| seconds.max(0.5));
        let end = match next {
            // A following line cuts this one off only after its own minimum reading time, so a
            // fast scene does not flash a long line for one frame.
            Some(next) => next.min(start + hold).max(start + 0.5),
            None => start + hold,
        };
        (time < end + 1e-9).then_some(line)
    }

    /// The step the playhead is at or after, as an index into [`Stage::steps`].
    pub fn step_index(&self, time: f64) -> Option<usize> {
        self.steps
            .iter()
            .rposition(|at| *at <= time + 1e-9)
            .or(if self.steps.is_empty() { None } else { Some(0) })
    }

    /// The flight of the program whose window holds the program clock `clock`, or the last flight
    /// that has started (a program that ran out holds its last point).
    pub fn flight_index(&self, cue: &Cue, clock: f64) -> usize {
        let mut best = 0usize;
        for (index, window) in flight_windows(&cue.text).iter().enumerate() {
            if clock + 1e-9 >= window.0 && clock <= window.1 + 1e-9 {
                return index;
            }
            if clock >= window.0 {
                best = index;
            }
        }
        best
    }
}

/// How long the engine takes to walk a scripted goto of `dx` by `dy` cells on ordinary ground:
/// the straight run then the diagonal run, one cell at a time, each cell the engine's step time
/// (`sf_game::walk::step_timing`, FIG-JOB-08: 0x006F09B0, with the walking job's own table row and
/// the figure's own walk-speed block), the sub-tick carry kept between steps, at 10 ticks a
/// second (CORE-01-01). A figure walking at 100 % covers an ordinary cell in about 0.84 s.
///
/// `job_row` is the row of the job the figure runs ([`Stage::walk_row`]): `data\jobdata.des`'s
/// `J38` (`Goto`, 790 ms = `7 << 16`) for a scripted walk, not a constant (FIG-JOB-02).
pub fn goto_seconds(dx: u32, dy: u32, walk_speed: u16, job_row: u32) -> f64 {
    use sf_game::direction::Direction;
    use sf_game::walk::{step_timing, StepInput};
    let diagonal = dx.min(dy);
    let straight = dx.max(dy) - diagonal;
    let mut ticks = 0u64;
    let mut carry = 0u16;
    for (count, direction) in [(straight, Direction::new(0)), (diagonal, Direction::new(1))] {
        for _ in 0..count {
            let timing = step_timing(&StepInput {
                cost_from: 10,
                cost_to: 10,
                job_row,
                direction,
                last_direction: direction,
                stamina_current: 1,
                stamina_max: 1,
                stamina_percent_left: 100,
                life_current: 1,
                life_max: 1,
                walk_speed,
                carry,
                formation_modifier: 0,
                running: false,
                half_time: false,
            });
            carry = timing.carry;
            ticks += u64::from(timing.ticks);
        }
    }
    ticks as f64 / f64::from(sf_game::TICKS_PER_SECOND)
}

/// The walk row of the hero's table when the install's `JobData.des` cannot be read: every walk
/// job carries `J = 790 ms`, i.e. `7 << 16` ticks (FIG-JOB-03's table; FIG-JOB-02 stores
/// `ms / 100 << 16`).
pub const HERO_WALK_ROW: u32 = 7 << 16;

/// The route a goto walks: the engine's own path search (`sf_game::path::Search`, PATH-01) from
/// the walker's cell to the target, as the cells the walk passes, `from` first.
///
/// `None` when the target is unreachable (the map blocks it, or it lies in another sector, the
/// rule `GridPlanner` applies): the scene then draws the straight line, as it always did.
pub fn plan_route(
    grid: &sf_game::MapGrid,
    from: (u16, u16),
    to: (u16, u16),
) -> Option<Vec<(u16, u16)>> {
    use sf_game::path::{Search, SearchResult};
    let start = sf_game::Cell::new(from.0, from.1);
    let goal = sf_game::Cell::new(to.0, to.1);
    let mut search = Search::new(grid, |_cell| None);
    match search.run(start, goal) {
        SearchResult::AlreadyThere => Some(vec![from]),
        SearchResult::Plan(plan) => {
            let mut cells = vec![from];
            let mut at = start;
            let mut direction = plan.first;
            let mut code = plan.code;
            // A plan names one cell per step, so the loop ends within the grid's cell count; the
            // bound is a guard against a corrupt code, never a path limit.
            let limit = usize::from(grid.size()) * usize::from(grid.size()) + 2;
            while cells.len() < limit {
                at = at.step(direction)?;
                cells.push((at.x, at.y));
                if code.is_empty() {
                    return Some(cells);
                }
                let (next, rest) = code.next(direction);
                direction = next;
                code = rest;
            }
            None
        }
        SearchResult::NoPath => None,
    }
}

/// The route of every goto of a scene, keyed by the walk itself ([`route_key`]): each walk starts
/// on the walker's cell after its earlier gotos (`actors` gives the placement) and ends on its
/// target. A walk that is not planned has no entry, and the stage draws it as the straight line.
pub fn plan_goto_routes(grid: &sf_game::MapGrid, actors: &[Actor], moves: &[Move]) -> Routes {
    let mut cell_of: BTreeMap<u32, (u16, u16)> = BTreeMap::new();
    for actor in actors {
        cell_of.insert(actor.npc, actor.cell);
    }
    let mut out = BTreeMap::new();
    for step in moves {
        let from = cell_of.get(&step.npc).copied().unwrap_or(step.cell);
        if let Some(route) = plan_route(grid, from, step.cell) {
            out.insert(route_key(step.npc, step.at, step.cell), route);
        }
        cell_of.insert(step.npc, step.cell);
    }
    out
}

/// The duration of each cell of a route, in seconds: the engine's step time per cell with the
/// cell's own direction and turn penalty and the carried fraction (FIG-JOB-08), or - for a walker
/// with no walk-speed block - the cell's length at `speed` cells a second.
///
/// The first step's `last_direction` is **its own direction**: the figure has not walked yet, and
/// the engine charges a turn only for a change between two steps (a planned walk down a clear
/// lane costs the same as [`goto_seconds`] for the same cells).
fn step_durations(
    route: &[(u16, u16)],
    walk_speed: Option<u16>,
    speed: f64,
    job_row: u32,
) -> Vec<f64> {
    use sf_game::walk::{step_timing, StepInput};
    let mut out = Vec::with_capacity(route.len().saturating_sub(1));
    let mut carry = 0u16;
    let mut last = match route.windows(2).next() {
        Some(pair) => match (pair.first(), pair.get(1)) {
            (Some(from), Some(to)) => direction_of(*from, *to),
            _ => sf_game::Direction::new(0),
        },
        None => sf_game::Direction::new(0),
    };
    for pair in route.windows(2) {
        let (Some(from), Some(to)) = (pair.first(), pair.get(1)) else {
            continue;
        };
        let direction = direction_of(*from, *to);
        match walk_speed {
            Some(walk_speed) => {
                let timing = step_timing(&StepInput {
                    cost_from: 10,
                    cost_to: 10,
                    job_row,
                    direction,
                    last_direction: last,
                    stamina_current: 1,
                    stamina_max: 1,
                    stamina_percent_left: 100,
                    life_current: 1,
                    life_max: 1,
                    walk_speed,
                    carry,
                    formation_modifier: 0,
                    running: false,
                    half_time: false,
                });
                carry = timing.carry;
                out.push(f64::from(timing.ticks) / f64::from(sf_game::TICKS_PER_SECOND));
            }
            None => {
                let dx = f64::from(to.0) - f64::from(from.0);
                let dy = f64::from(to.1) - f64::from(from.1);
                out.push(dx.hypot(dy) / speed.max(0.05));
            }
        }
        last = direction;
    }
    out
}

/// Where a route puts the walker `t` seconds into the walk, and the way it faces: the cell whose
/// step `t` falls in, interpolated between its two cells. `None` for a route of one cell.
fn place_on_route(route: &[(u16, u16)], durations: &[f64], t: f64) -> Option<((f32, f32), f32)> {
    let mut elapsed = 0.0f64;
    for (index, duration) in durations.iter().copied().enumerate() {
        let from = *route.get(index)?;
        let to = *route.get(index + 1)?;
        if t <= elapsed + duration || index + 2 == route.len() {
            let progress = if duration > 1e-9 {
                ((t - elapsed) / duration).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };
            let at = (
                f32::from(from.0) + (f32::from(to.0) - f32::from(from.0)) * progress,
                f32::from(from.1) + (f32::from(to.1) - f32::from(from.1)) * progress,
            );
            return Some((at, direction_facing(from, to)));
        }
        elapsed += duration;
    }
    None
}

/// The facing of the step `from` -> `to`, in the map's own degrees (the placement's convention:
/// `atan2` of the cell delta, as the straight walk drew it).
fn direction_facing(from: (u16, u16), to: (u16, u16)) -> f32 {
    let dx = f32::from(to.0) - f32::from(from.0);
    let dy = f32::from(to.1) - f32::from(from.1);
    dy.atan2(dx).to_degrees()
}

/// The grid direction of one cell step (`Direction::delta`'s lattice: 0 = +x, 1 = (+x,-y), 2 = -y,
/// 3 = (-x,-y), 4 = -x, 5 = (-x,+y), 6 = +y, 7 = (+x,+y)).
fn direction_of(from: (u16, u16), to: (u16, u16)) -> sf_game::Direction {
    let dx = i32::from(to.0).saturating_sub(i32::from(from.0)).signum();
    let dy = i32::from(to.1).saturating_sub(i32::from(from.1)).signum();
    let index = match (dx, dy) {
        (1, 0) => 0,
        (1, -1) => 1,
        (0, -1) => 2,
        (-1, -1) => 3,
        (-1, 0) => 4,
        (-1, 1) => 5,
        (0, 1) => 6,
        (1, 1) => 7,
        _ => 0,
    };
    sf_game::Direction::new(index)
}

/// The engine's job table from the install's own mount: `data/jobdata.des` loose under the
/// install, else out of its base mount (a packed install's `base.ofpak`, a loose `pak/` folder,
/// the delivery's patches) in the game's mount order. `None` when the install carries neither
/// (the panel then falls back to [`HERO_WALK_ROW`]).
pub fn load_jobs(install: &str) -> Option<sf_game::JobTable> {
    let root = Path::new(install.trim());
    if install.trim().is_empty() {
        return None;
    }
    let bytes = crate::install::read_base(root, "data/jobdata.des")?;
    let doc = sf_assets::DesDocument::parse(&bytes).ok()?;
    sf_game::JobTable::from_des(&doc).ok()
}

/// A unit type's walk-speed block (percent): its creature row's `WalkSpeed` (chunk 2005 through
/// the unit row's `CreoID`), 100 when the unit or the column is missing.
pub fn unit_walk_speed(database: &sf_data::Database, unit: u16) -> u16 {
    let speed = database
        .table(2024)
        .and_then(|table| table.find_u16("UnitID", unit).into_iter().next())
        .and_then(|row| row.u16("CreoID"))
        .and_then(|creo| {
            database
                .table(2005)?
                .find_u16("CreoID", creo)
                .into_iter()
                .next()?
                .i16("WalkSpeed")
        })
        .unwrap_or(100);
    u16::try_from(speed)
        .ok()
        .filter(|speed| *speed > 0)
        .unwrap_or(100)
}

/// The first `N` comma-separated numbers of a step's value.
fn parse_numbers<const N: usize>(value: &str) -> Result<[f64; N], String> {
    let numbers: Vec<f64> = value
        .split(',')
        .filter_map(|part| part.trim().parse::<f64>().ok())
        .collect();
    if numbers.len() < N || !numbers.iter().all(|number| number.is_finite()) {
        return Err(format!(
            "`{value}` needs {N} finite numbers, comma separated"
        ));
    }
    let mut out = [0.0; N];
    for (slot, number) in out.iter_mut().zip(numbers.iter()) {
        *slot = *number;
    }
    Ok(out)
}

/// The line's minimum hold: reading pace for the text, but at least [`LINE_HOLD`].
fn reading_time(text: &str) -> f64 {
    let characters = text.chars().count() as f64;
    (characters / CHARS_PER_SECOND).max(LINE_HOLD)
}

/// The `(since, until)` windows of a program's `ScriptAddSpline` calls, in order.
fn flight_windows(text: &str) -> Vec<(f64, f64)> {
    let mut windows = Vec::new();
    for numbers in add_spline_calls(text) {
        match numbers.as_slice() {
            [since, until, ..] => windows.push((*since, *until)),
            [since] => windows.push((*since, since + 1.0)),
            _ => {}
        }
    }
    windows
}

/// The files a program's `ScriptAddSpline` calls name, in order.
fn flight_files(text: &str) -> Vec<String> {
    let mut files = Vec::new();
    for line in text.lines() {
        if !line.contains("ScriptAddSpline") {
            continue;
        }
        if let Some(file) = quoted(line) {
            files.push(file);
        }
    }
    files
}

/// The numeric arguments of every `ScriptAddSpline(…)` call in a program text.
fn add_spline_calls(text: &str) -> Vec<Vec<f64>> {
    let mut calls = Vec::new();
    for line in text.lines() {
        let Some(at) = line.find("ScriptAddSpline") else {
            continue;
        };
        let Some(open) = line[at..].find('(') else {
            continue;
        };
        let Some(close) = line[at + open..].find(')') else {
            continue;
        };
        let args = &line[at + open + 1..at + open + close];
        let numbers = args
            .split(',')
            .filter_map(|arg| arg.trim().parse::<f64>().ok())
            .collect();
        calls.push(numbers);
    }
    calls
}

/// The first quoted text of a line (`"script\\p63\\x.lua"`).
fn quoted(line: &str) -> Option<String> {
    let start = line.find('"')? + 1;
    let rest = line.get(start..)?;
    let end = rest.find('"')?;
    Some(rest.get(..end)?.to_string())
}

/// What the panel has to write after drawing (the player never writes a file itself).
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Write one spline edit into the mod and read it back.
    WriteSpline {
        reference: String,
        edit: spline::Edit,
    },
    /// Show a spline point in the panel's own editor (the picture's marker was picked).
    FocusPoint { index: usize },
    /// Tell the user something (a refused edit, a missing map).
    Notice { error: bool, text: String },
}

/// Where the scene view's camera comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// The cutscene camera at the playhead.
    Cutscene,
    /// A free-fly view the author steers.
    FreeFly,
}

/// The free-fly view: its eye and angles (`ours`; the engine has no editor camera).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FreeFly {
    pub eye: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

impl FreeFly {
    /// The view's basis in game space (the standard camera's own convention, CAM-01-05).
    pub fn view(&self) -> View {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        View {
            eye: Vec3::new(self.eye[0], self.eye[1], self.eye[2]),
            forward: Vec3::new(-sy * cp, cy * cp, sp),
            right: Vec3::new(cy, sy, 0.0),
            up: Vec3::new(sy * sp, -cy * sp, cp),
            view_angles: None,
        }
    }
}

/// A view built from an eye and a forward direction (the cutscene camera's own shot).
pub fn view_from(eye: Vec3, forward: Vec3) -> Option<View> {
    let forward = forward.normalize_or(Vec3::new(0.0, 1.0, 0.0));
    let right = forward
        .cross(Vec3::new(0.0, 0.0, 1.0))
        .normalize_or(Vec3::new(1.0, 0.0, 0.0));
    let up = right.cross(forward);
    let finite = eye.is_finite() && forward.is_finite() && right.is_finite() && up.is_finite();
    finite.then_some(View {
        eye,
        forward,
        right,
        up,
        // The editor's preview keeps the standard lens; a script's SetViewAngles is not
        // replayed here yet (CAM-01-08 is honoured by the game's directed view).
        view_angles: None,
    })
}

/// The loaded map: its document, its heights and its own unit placements.
struct LoadedMap {
    path: PathBuf,
    document: sf_map::MapDocument,
    heights: Vec<u16>,
    side: u16,
    placements: Vec<Actor>,
}

/// One actor the player draws as its own figure: a mesh and a node of the scene, its model and
/// the pose it was last uploaded at.
struct CastFigure {
    npc: u32,
    unit: u16,
    mesh: usize,
    node: usize,
    /// The clip and the 1/20 s of scene time the mesh was last posed at.
    posed: Option<(ClipKind, i64)>,
    /// The place, ground and facing its node was last moved to.
    moved: Option<(f32, f32, f32, f32)>,
}

/// The paths a scene reads its files from.
#[derive(Clone, Debug, Default)]
struct Paths {
    install: String,
    lua_root: PathBuf,
    mod_dir: Option<PathBuf>,
}

/// The panel's player state.
pub struct PlayerState {
    /// The transport.
    time: f64,
    playing: bool,
    speed: f32,
    last_tick: Option<std::time::Instant>,
    mode: Mode,
    free_fly: FreeFly,
    /// The scene last prepared (its signature, for the rebuild test).
    signature: Option<u64>,
    stage: Stage,
    paths: Paths,
    /// The camera program run last: the cue it belongs to and its clock.
    camera: Option<CutsceneCamera>,
    camera_cue: Option<(usize, f64)>,
    /// The device and the picture (a device of the panel's own; the preview's pattern).
    context: Option<Option<GpuContext>>,
    map: Option<LoadedMap>,
    art: Option<Rc<Art>>,
    database: Option<sf_data::Database>,
    /// The install's job table (`data/jobdata.des`) and the install folder it was read from.
    job_table: Option<sf_game::JobTable>,
    jobs_for: String,
    /// The map's passability grid (the path search's ground) and the map it was built for.
    grid: Option<(PathBuf, sf_game::MapGrid)>,
    figures: crate::place::art::FigureCache,
    scene: Option<Scene>,
    renderer: Option<GpuRenderer>,
    picture: Option<egui::TextureHandle>,
    /// Armed by the panel: the next click on the picture picks a map cell.
    pick_armed: bool,
    /// The cell the last armed click picked, until the panel takes it.
    picked_cell: Option<(u16, u16)>,
    /// The size, time and mode the picture was rendered at.
    rendered: Option<(u32, u32, f64, Mode)>,
    /// The view the last frame used (markers and dragging).
    view: Option<View>,
    /// The spline the running program's flight names, its points and the file they came from.
    spline_reference: Option<String>,
    spline: Option<spline::Spline>,
    spline_loaded_for: Option<String>,
    /// The point the author selected in the picture.
    selected_point: Option<usize>,
    /// A marker being dragged: the point and the plane's height.
    drag: Option<(usize, f32)>,
    /// Frames to redraw the picture after a scene build: the sky and the weather textures arrive a
    /// few frames after the device's first frame, so a picture drawn once at the build stays black
    /// above the horizon.
    warmup: u8,
    notice: Option<(bool, String)>,
    /// Whether the cutscene's own platform map is resolved and opened by itself (off in the
    /// headless panel test, which has no window and no time to build a 512 x 512 map).
    auto_map: bool,
    /// The platform the open map was resolved for (a scene of another platform re-resolves it).
    map_platform: Option<u32>,
    /// Whether the author opened the map by hand (then a scene change keeps it).
    map_by_hand: bool,
    /// The map the scene was built for (a rebuild only when it changes).
    built_for: Option<PathBuf>,
    /// A map whose scene is not built yet: the frame it was opened in shows the timeline and
    /// "Loading map…", and the next one builds the scene. The flag says the placeholder has
    /// been drawn.
    pending_build: Option<(PathBuf, bool)>,
    /// The scene's cast drawn as its own figures, posed on the playhead.
    cast_figures: Vec<CastFigure>,
    /// The cast the scene's figures were built for (a new cast rebuilds the scene, a new scene of
    /// the same cast keeps it).
    cast_for: Option<u64>,
    /// The line's speech file, played while the transport runs forward at speed 1.
    speech: super::audio::Speech,
    /// The text language speaker names are read in, and the names found so far (by npc id).
    language: u8,
    names: BTreeMap<u32, String>,
    /// The actor the "Follow actor" view frames (`None` = the cutscene's own camera).
    follow: Option<u32>,
    /// Diagnostics of the last build (what the scene left out).
    notes: Vec<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerState {
    pub fn new() -> PlayerState {
        PlayerState {
            time: 0.0,
            playing: false,
            speed: 1.0,
            last_tick: None,
            mode: Mode::Cutscene,
            free_fly: FreeFly {
                eye: [0.0, 0.0, 30.0],
                yaw: -1.5,
                pitch: -0.25,
            },
            signature: None,
            stage: Stage::default(),
            paths: Paths::default(),
            camera: None,
            camera_cue: None,
            context: None,
            map: None,
            art: None,
            database: None,
            job_table: None,
            jobs_for: String::new(),
            grid: None,
            figures: Default::default(),
            scene: None,
            renderer: None,
            picture: None,
            pick_armed: false,
            picked_cell: None,
            rendered: None,
            view: None,
            spline_reference: None,
            spline: None,
            spline_loaded_for: None,
            selected_point: None,
            drag: None,
            warmup: 0,
            notice: None,
            auto_map: true,
            map_platform: None,
            map_by_hand: false,
            built_for: None,
            pending_build: None,
            cast_figures: Vec::new(),
            cast_for: None,
            speech: super::audio::Speech::new(),
            language: 1,
            names: BTreeMap::new(),
            follow: None,
            notes: Vec::new(),
        }
    }

    /// The playhead in seconds.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// The scene's playable length.
    pub fn duration(&self) -> f64 {
        self.stage.duration()
    }

    /// Put the playhead at `time` (clamped to the scene).
    pub fn set_time(&mut self, time: f64) {
        self.time = time.clamp(0.0, self.duration());
        self.rendered = None;
        // A scrub starts no speech; what the device already holds finishes within a fifth of a
        // second (`audio::AHEAD`).
        self.speech.stop();
    }

    /// The stage the player is showing.
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// The loaded map's path, when one is open.
    pub fn map_path(&self) -> Option<&Path> {
        self.map.as_ref().map(|map| map.path.as_path())
    }

    /// The camera mode the view is in.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Whether the transport is playing.
    pub fn playing(&self) -> bool {
        self.playing
    }

    /// The selected spline point.
    pub fn selected_point(&self) -> Option<usize> {
        self.selected_point
    }

    /// Select a spline point (the panel's detail form follows it).
    pub fn select_point(&mut self, index: Option<usize>) {
        self.selected_point = index;
    }

    /// The spline the playhead's flight names, when one is read.
    pub fn spline(&self) -> Option<&spline::Spline> {
        self.spline.as_ref()
    }

    /// The file the playhead's flight names.
    pub fn spline_reference(&self) -> Option<&str> {
        self.spline_reference.as_deref()
    }

    /// One scripted step of the player (`cinematic:time=`, `:map=`, …). An edit the step implies
    /// is returned for the panel to write.
    pub fn apply_step(&mut self, step: &str, input: &SceneInput) -> Result<Option<Action>, String> {
        let (key, value) = match step.split_once('=') {
            Some((key, value)) => (key.trim().to_ascii_lowercase(), value.trim().to_string()),
            None => (step.trim().to_ascii_lowercase(), String::new()),
        };
        match key.as_str() {
            "time" => {
                let time = value
                    .parse::<f64>()
                    .map_err(|_| format!("`{value}` is not a second count"))?;
                self.prepare(input);
                self.set_time(time);
                Ok(None)
            }
            "play" => {
                self.playing = true;
                self.last_tick = None;
                Ok(None)
            }
            "pause" => {
                self.playing = false;
                Ok(None)
            }
            "speed" => {
                let speed = value
                    .parse::<f32>()
                    .map_err(|_| format!("`{value}` is not a speed"))?;
                self.speed = speed.clamp(0.25, 4.0);
                Ok(None)
            }
            "map" => {
                self.prepare(input);
                let platform = value.trim();
                let by_platform = platform.trim_start_matches(['p', 'P']).parse::<u32>().ok();
                let path = match by_platform {
                    Some(platform) => self.resolve_map_for_platform(platform),
                    None => Some(PathBuf::from(platform)),
                };
                let path = path.ok_or_else(|| {
                    format!("`{value}` is neither a platform with a map nor a map file")
                })?;
                self.open_map(&path)?;
                self.map_platform = by_platform;
                self.map_by_hand = by_platform.is_none();
                self.adopt_map();
                Ok(None)
            }
            "fly" => {
                self.enter_free_fly();
                Ok(None)
            }
            "eye" => {
                // The free-fly view's eye, `x,y,z` in world units (a scripted demo mirrors the
                // panel's own fields).
                let [x, y, z] = parse_numbers::<3>(&value)?;
                self.enter_free_fly();
                self.free_fly.eye = [x as f32, y as f32, z as f32];
                self.rendered = None;
                Ok(None)
            }
            "look" => {
                // The free-fly view's angles in degrees, `yaw,pitch`.
                let [yaw, pitch] = parse_numbers::<2>(&value)?;
                self.enter_free_fly();
                self.free_fly.yaw = (yaw as f32).to_radians();
                self.free_fly.pitch = (pitch as f32).to_radians();
                self.rendered = None;
                Ok(None)
            }
            "follow" => {
                // `follow=NPC` frames that actor, `follow=off` returns to the scene's camera.
                self.follow = value.trim().parse::<u32>().ok();
                self.rendered = None;
                Ok(None)
            }
            "cutscene" => {
                self.mode = Mode::Cutscene;
                self.rendered = None;
                Ok(None)
            }
            "addpoint" => {
                self.prepare(input);
                match add_point(self) {
                    Some(Action::WriteSpline { reference, edit }) => {
                        Ok(Some(Action::WriteSpline { reference, edit }))
                    }
                    Some(notice) => Ok(Some(notice)),
                    None => Err("no flight is running at the playhead".to_string()),
                }
            }
            other => Err(format!(
                "unknown player step `{other}` (time=S, play, pause, speed=X, map=PATH|PLATFORM, \
                 fly, eye=X,Y,Z, look=YAW_DEGREES,PITCH_DEGREES, cutscene, addpoint)"
            )),
        }
    }

    /// The free-fly camera's eye (`ours`; a scenario probe reads it).
    pub fn free_fly_eye(&self) -> [f32; 3] {
        self.free_fly.eye
    }

    /// Switch to the free-fly view, starting where the cutscene camera's shot is (so a point added
    /// from it is a small move from the shipped shot, not a jump to the map origin).
    pub fn enter_free_fly(&mut self) {
        if let Some(view) = self.mode_view() {
            self.free_fly.eye = [view.eye.x, view.eye.y, view.eye.z];
            self.free_fly.yaw = (-view.forward.x).atan2(view.forward.y);
            self.free_fly.pitch = view.forward.z.clamp(-1.0, 1.0).asin();
        }
        self.mode = Mode::FreeFly;
        self.rendered = None;
    }

    /// Forget the spline the panel last read (an edit rewrote its file).
    pub fn forget_spline(&mut self) {
        self.spline = None;
        self.spline_loaded_for = None;
    }

    /// Take the scene the panel built (`super::view::scene_input`).
    pub fn prepare(&mut self, input: &SceneInput) {
        // The database carries the project's overlays (a mod's platform rows): a changed mod
        // folder or install reopens it.
        if self.paths.mod_dir != input.mod_dir || self.paths.install != input.install {
            self.database = None;
        }
        self.paths = Paths {
            install: input.install.clone(),
            lua_root: input.lua_root.clone(),
            mod_dir: input.mod_dir.clone(),
        };
        let language = if input.language == 0 {
            1
        } else {
            input.language
        };
        if language != self.language {
            self.language = language;
            self.names.clear();
        }
        let signature = input.signature();
        if self.signature == Some(signature) {
            return;
        }
        self.signature = Some(signature);
        self.speech.stop();
        self.stage = Stage {
            name: input.name.clone(),
            seconds: input.seconds,
            steps: input.steps.clone(),
            cues: input.cues.clone(),
            lines: input.lines.clone(),
            actors: Vec::new(),
            moves: input.moves.clone(),
            animations: input.animations.clone(),
            cast: input.cast.clone(),
            heights: Vec::new(),
            side: 0,
            map_path: None,
            walk_speeds: BTreeMap::new(),
            jobs: None,
            routes: BTreeMap::new(),
        };
        self.camera = None;
        self.camera_cue = None;
        self.spline = None;
        self.spline_loaded_for = None;
        self.spline_reference = None;
        self.rendered = None;
        self.selected_point = None;
        // The scene's cast is part of its build (one figure each): a cast that changed rebuilds
        // the scene, on the frame after this one ("Loading map…" in between); a scene of the same
        // cast keeps the scene it has.
        let mut hasher = DefaultHasher::new();
        let mut cast: Vec<u32> = input.cast.clone();
        cast.sort_unstable();
        cast.hash(&mut hasher);
        let cast_key = hasher.finish();
        if self.cast_for != Some(cast_key) {
            self.cast_for = Some(cast_key);
            if let Some(path) = self.map.as_ref().map(|map| map.path.clone()) {
                self.pending_build = Some((path, false));
                self.built_for = None;
            }
        }
        // The map: keep the open one, unless it was resolved for another cutscene's platform (a
        // new scene means a new map) or nothing is open yet.
        let stale = !self.map_by_hand && self.map_platform != input.platform;
        let wanted = match input.map_path.clone() {
            Some(path) if !stale => Some(path),
            _ if self.auto_map => self.resolve_map(input),
            _ => None,
        };
        match wanted {
            Some(path) => {
                let changed = self.map.as_ref().is_none_or(|map| map.path != path);
                if changed {
                    match self.open_map(&path) {
                        Ok(()) => {
                            self.map_platform = input.platform;
                            self.map_by_hand = false;
                        }
                        Err(error) => self.notice = Some((true, error)),
                    }
                }
            }
            None => {
                if self.auto_map {
                    // A database or a corpus that is not there yet is retried next frame.
                    self.signature = None;
                    self.notice = Some((
                        true,
                        format!(
                            "the cutscene's map was not found (platform {}); check the game \
                             folder in Settings",
                            input
                                .platform
                                .map_or_else(|| "?".to_string(), |platform| platform.to_string())
                        ),
                    ));
                }
            }
        }
        if let Some(map) = &self.map {
            self.stage.actors = map.placements.clone();
            self.stage.heights = map.heights.clone();
            self.stage.side = map.side;
            self.stage.map_path = Some(map.path.clone());
        }
        self.adopt_map();
        self.fill_walk_speeds();
        self.stage.jobs = self.jobs();
        self.stage.routes = self.plan_routes();
    }

    /// Each goto's route on the open map (`sf_game::path::Search`, PATH-01), so a walk goes round
    /// what the map blocks. The map's grid is built once per map and kept.
    fn plan_routes(&mut self) -> Routes {
        let Some(path) = self.map.as_ref().map(|map| map.path.clone()) else {
            return BTreeMap::new();
        };
        if self.grid.as_ref().is_none_or(|(built, _)| *built != path) {
            let grid = self
                .map
                .as_ref()
                .map(|map| sf_game::MapGrid::from_map(&map.document));
            match grid {
                Some(Ok(grid)) => self.grid = Some((path, grid)),
                Some(Err(error)) => {
                    eprintln!(
                        "editor: {} has no path grid ({error}); a goto walks the straight line",
                        self.map
                            .as_ref()
                            .map(|map| map.path.display().to_string())
                            .unwrap_or_default()
                    );
                    self.grid = None;
                }
                None => return BTreeMap::new(),
            }
        }
        let Some((_, grid)) = self.grid.as_ref() else {
            return BTreeMap::new();
        };
        plan_goto_routes(grid, &self.stage.actors, &self.stage.moves)
    }

    /// The install's job table, read once per install folder (`data/jobdata.des`, FIG-JOB-02).
    /// Without one, a walk keeps the shipped table's own row ([`HERO_WALK_ROW`]).
    fn jobs(&mut self) -> Option<sf_game::JobTable> {
        let install = self.paths.install.trim().to_string();
        if self.jobs_for == install {
            return self.job_table.clone();
        }
        let table = load_jobs(&install);
        if table.is_none() && !install.is_empty() {
            eprintln!(
                "editor: no data/jobdata.des in {install}; a goto walks on the shipped 7-tick row"
            );
        }
        self.jobs_for = install;
        self.job_table = table.clone();
        table
    }

    /// Give the stage each cast member's walk speed block (from its unit's creature row).
    fn fill_walk_speeds(&mut self) {
        let Some(database) = self.database.as_ref() else {
            return;
        };
        let mut speeds = BTreeMap::new();
        for npc in &self.stage.cast {
            if let Some(actor) = self.stage.actors.iter().find(|actor| actor.npc == *npc) {
                speeds.insert(*npc, unit_walk_speed(database, actor.unit));
            }
        }
        self.stage.walk_speeds = speeds;
    }

    /// Take the map that is open into the stage and build its scene when it changed.
    fn adopt_map(&mut self) {
        if let Some(map) = &self.map {
            self.stage.actors = map.placements.clone();
            self.stage.heights = map.heights.clone();
            self.stage.side = map.side;
            self.stage.map_path = Some(map.path.clone());
            if self.built_for.as_ref() != Some(&map.path) {
                // The timeline is already on screen: the scene is built on the next frame and
                // the view says "Loading map…" in between.
                self.pending_build = Some((map.path.clone(), false));
            }
        }
        self.time = self.time.clamp(0.0, self.stage.duration());
    }

    /// Whether the cutscene's own map is resolved by itself (the panel test turns it off).
    pub fn set_auto_map(&mut self, on: bool) {
        self.auto_map = on;
    }

    /// The map a cutscene's platform names (table 2052's file under the install or the corpus).
    fn resolve_map(&mut self, input: &SceneInput) -> Option<PathBuf> {
        let platform = input.platform?;
        self.resolve_map_for_platform(platform)
    }

    fn resolve_map_for_platform(&mut self, platform: u32) -> Option<PathBuf> {
        let install = self.paths.install.trim().to_string();
        if install.is_empty() {
            return None;
        }
        self.ensure_database(&install);
        let database = self.database.as_ref()?;
        // The one rule (`crate::platform`): table 2052's **last** row for the platform, whose
        // file is searched under the project's mod folder first (a map the mod adds, or shadows),
        // then the install, `SPELLFORCE_CORPUS` and `<install>/../unpacked`.
        crate::platform::locate_with_mod(
            database,
            Path::new(&install),
            self.paths.mod_dir.as_deref(),
            platform,
        )
    }

    /// Open the install's database once (the platform table, the figures' dressing and the art).
    fn ensure_database(&mut self, install: &str) {
        if self.database.is_some() {
            return;
        }
        let cff = crate::install::data_dir(Path::new(install)).join("GameData.cff");
        match sf_data::Database::load(&cff) {
            Ok(base) => {
                // The project's `data/` overlays (platform rows a mod adds) are folded in, as
                // the Campaign tab does.
                let merged = crate::campaign::data::apply_overlays(
                    base.clone(),
                    self.paths.mod_dir.as_deref(),
                );
                match merged {
                    Ok((database, _notes)) => self.database = Some(database),
                    Err(error) => {
                        self.notes.push(error);
                        self.database = Some(base);
                    }
                }
            }
            Err(error) => self.notes.push(format!(
                "the database does not open ({}): {error}",
                cff.display()
            )),
        }
    }

    /// Open a map: its document, its height field and its unit placements, and its art.
    fn open_map(&mut self, path: &Path) -> Result<(), String> {
        let open = crate::terrain::map::OpenMap::open(path).map_err(|e| e.to_string())?;
        let placements = open
            .document()
            .views
            .objects
            .iter()
            .map(|object| Actor {
                // The placement's `+8` word is the figure's npc id (CUTSCENE-01-23, measured);
                // the leading pair is the cell, `+6` the chunk-2024 unit and `+4` the angle word.
                npc: u32::from(object.w4),
                unit: object.unit_id(),
                cell: (object.w0, object.w1),
                angle: object.w2,
            })
            .collect();
        self.map = Some(LoadedMap {
            path: path.to_path_buf(),
            document: open.document().clone(),
            heights: open.heights().to_vec(),
            side: open.side(),
            placements,
        });
        self.built_for = None;
        self.signature = None;
        self.cast_for = None;
        self.spline = None;
        self.spline_loaded_for = None;
        let install = self.paths.install.trim().to_string();
        if !install.is_empty() {
            self.ensure_database(&install);
            if self.art.is_none() {
                if let Some(database) = &self.database {
                    match crate::install::open_art(Path::new(&install), database) {
                        Ok(art) => self.art = Some(Rc::new(art)),
                        Err(error) => self.notes.push(format!("the install's art: {error}")),
                    }
                }
            }
        }
        Ok(())
    }

    /// Build the scene (ground, water, objects, the actors) and upload it.
    ///
    /// The ground is [`crate::terrain::scene::build`] — the map viewport's own scene, so the
    /// cutscene preview is the map the game draws; this adds the figures the place editor draws
    /// (one posed idle figure per unit type).
    fn build_scene(&mut self) {
        self.scene = None;
        self.renderer = None;
        self.picture = None;
        self.rendered = None;
        self.cast_figures.clear();
        self.notes.clear();
        let Some(map) = &self.map else {
            return;
        };
        // The cutscene preview's own library: the install's scripts (no mod rows — the preview
        // shows the map as the game ships it).
        let library = self
            .art
            .as_ref()
            .map(|art| sf_render::objects::ObjectLibrary::load(art))
            .unwrap_or_default();
        let (mut scene, report) = crate::terrain::scene::build(
            &map.document,
            &map.heights,
            self.art.as_deref(),
            &library,
        );
        self.notes.push(format!(
            "{} ground{}, {} object{}, {} building{}",
            report.grounds,
            crate::ui::widgets::plural_suffix(report.grounds),
            report.objects,
            crate::ui::widgets::plural_suffix(report.objects),
            report.buildings,
            crate::ui::widgets::plural_suffix(report.buildings)
        ));
        self.notes.extend(report.notes.iter().cloned());
        let actors = map.placements.clone();
        let heights = map.heights.clone();
        let side = map.side;
        let cast = self.stage.cast.clone();
        let mut types: BTreeMap<u16, Option<usize>> = BTreeMap::new();
        let mut drawn = 0usize;
        let mut missing = 0usize;
        for actor in &actors {
            // A member of the scene's cast gets its own figure below, so it can walk and play the
            // step's clip on the playhead.
            if cast.contains(&actor.npc) {
                continue;
            }
            let mesh = match types.get(&actor.unit) {
                Some(mesh) => *mesh,
                None => {
                    let mesh = match (self.art.as_deref(), self.database.as_ref()) {
                        (Some(art), Some(database)) => {
                            self.figures.model(art, database, actor.unit).map(|model| {
                                append_figure(&mut scene, model, crate::place::art::posed(model))
                            })
                        }
                        _ => None,
                    };
                    types.insert(actor.unit, mesh);
                    mesh
                }
            };
            let Some(mesh) = mesh else {
                missing += 1;
                continue;
            };
            let ground = ground_of(&heights, side, actor.cell.0, actor.cell.1);
            scene.nodes.push(Node {
                mesh,
                transform: sf_render::objects::object_transform(
                    sf_game::Cell::new(actor.cell.0, actor.cell.1),
                    ground,
                    actor.angle,
                ),
                kind: NodeKind::Figure,
                label: format!("cine:actor:{}", actor.npc),
                skinned: false,
            });
            drawn += 1;
        }
        if missing > 0 {
            self.notes.push(format!(
                "{missing} unit{} have no mesh in the install's art",
                crate::ui::widgets::plural_suffix(missing)
            ));
        }
        // The scene's cast as its own dressed figures: one mesh each, so the playhead can move
        // and re-pose it (CUTSCENE-01-21's `TalkAnimPlay`, the mandatory `Goto` walks).
        self.cast_figures.clear();
        let mut cast_missing = 0usize;
        for npc in &cast {
            let Some(actor) = actors.iter().find(|actor| actor.npc == *npc).copied() else {
                // The avatar (npc 0) has no placement: it stays a marker.
                continue;
            };
            let model = match (self.art.as_deref(), self.database.as_ref()) {
                (Some(art), Some(database)) => self.figures.model(art, database, actor.unit),
                _ => None,
            };
            let Some(model) = model else {
                cast_missing += 1;
                continue;
            };
            let mesh = append_figure(&mut scene, model, crate::place::art::posed(model));
            let ground = ground_of(&heights, side, actor.cell.0, actor.cell.1);
            let node = scene.nodes.len();
            scene.nodes.push(Node {
                mesh,
                transform: figure_transform(
                    f32::from(actor.cell.0),
                    f32::from(actor.cell.1),
                    ground,
                    f32::from(actor.angle),
                ),
                kind: NodeKind::Figure,
                label: format!("cine:actor:{npc}"),
                skinned: false,
            });
            self.cast_figures.push(CastFigure {
                npc: *npc,
                unit: actor.unit,
                mesh,
                node,
                posed: None,
                moved: None,
            });
        }
        if !self.cast_figures.is_empty() {
            self.notes.push(format!(
                "{} actor figure{}",
                self.cast_figures.len(),
                crate::ui::widgets::plural_suffix(self.cast_figures.len())
            ));
        }
        if cast_missing > 0 {
            self.notes.push(format!(
                "{cast_missing} actor{} have no mesh in the install's art; they stay markers",
                crate::ui::widgets::plural_suffix(cast_missing)
            ));
        }
        let centre = Vec3::new(
            f32::from(side) * CELL_SIZE * 0.5,
            0.0,
            f32::from(side) * CELL_SIZE * 0.5,
        );
        scene.camera = CameraSpec::named("cinematic view", overview_camera(centre, side));
        let context = match self
            .context
            .get_or_insert_with(|| match GpuContext::create() {
                Ok(context) => context,
                Err(error) => {
                    eprintln!("editor: the cinematic view has no device: {error}");
                    None
                }
            })
            .clone()
        {
            Some(context) => context,
            None => {
                self.notes
                    .push("no GPU device: the scene cannot be drawn".to_string());
                return;
            }
        };
        match GpuRenderer::new(&context, &scene, FORMAT) {
            Ok(renderer) => {
                self.notes.push(format!(
                    "{drawn} actor{} drawn",
                    crate::ui::widgets::plural_suffix(drawn)
                ));
                self.renderer = Some(renderer);
                self.scene = Some(scene);
                // The sky and the weather textures are the device's first frames; redraw a few
                // times so the picture does not stay black above the horizon.
                self.warmup = 20;
            }
            Err(error) => self
                .notes
                .push(format!("the scene does not upload: {error}")),
        }
    }

    /// The camera's view at the playhead, or `None` when the scene names no program.
    ///
    /// Before the first program starts the view is that program's own first frame
    /// ([`Stage::cue_for_frame`]), so an opened scene is never a black picture (UX-21).
    pub fn camera_at(&mut self, time: f64) -> Option<View> {
        if self.mode == Mode::FreeFly {
            return Some(self.free_fly.view());
        }
        if let Some(view) = self.follow.and_then(|npc| self.follow_view(npc, time)) {
            return Some(view);
        }
        let (cue_index, clock) = {
            let stage = &self.stage;
            let (cue, clock) = stage.cue_for_frame(time)?;
            let index = stage
                .cues
                .iter()
                .position(|candidate| candidate == cue)
                .unwrap_or(0);
            (index, clock)
        };
        let cue = self.stage.cues.get(cue_index)?.clone();
        // A backward seek (or a new program) rebuilds the camera: the look blend and the speed
        // ramp are per-step state.
        let rebuild = self
            .camera_cue
            .is_none_or(|(index, last)| index != cue_index || clock + 1e-9 < last);
        if rebuild {
            let mut camera = CutsceneCamera::new();
            let read = |path: &str| self.read_script(path);
            camera.run_program(&cue.text, &read);
            for note in camera.notes.drain(..) {
                self.notes.push(note);
            }
            self.camera = Some(camera);
            self.camera_cue = Some((cue_index, 0.0));
        }
        let camera = self.camera.as_mut()?;
        let stage = &self.stage;
        let anchors = |npc: i32| stage.anchor(npc.max(0) as u32, time);
        camera.advance_to(clock, &anchors);
        if let Some((_, last)) = self.camera_cue.as_mut() {
            *last = clock;
        }
        let (eye, forward) = camera.view()?;
        view_from(eye, forward)
    }

    /// Pose and move the scene's cast for the playhead: each actor's figure plays its clip
    /// (the walk clip while a `Goto` has it walking, its talking movie while it speaks, the idle
    /// one otherwise) and stands where its gotos put it, interpolated between the cells.
    ///
    /// The mesh is re-posed in 1/20 s steps of scene time (the clip phase is quantised, not the
    /// clock: a paused scene is not re-posed) and the node moved when the drawn place or facing
    /// changes. Nothing here touches a file or the sim.
    fn animate(&mut self, time: f64) {
        if self.cast_figures.is_empty() {
            return;
        }
        let Some(Some(context)) = self.context.as_ref() else {
            return;
        };
        if self.scene.is_none() || self.renderer.is_none() {
            return;
        }
        let Some(art) = self.art.clone() else {
            return;
        };
        let Some(renderer) = self.renderer.as_ref() else {
            return;
        };
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        let Some(database) = self.database.as_ref() else {
            return;
        };
        let stage = &self.stage;
        let mut transforms: Option<Vec<Mat4>> = None;
        for index in 0..self.cast_figures.len() {
            let Some(figure) = self.cast_figures.get(index) else {
                continue;
            };
            let (npc, unit, mesh, node) = (figure.npc, figure.unit, figure.mesh, figure.node);
            let Some(model) = self.figures.model(&art, database, unit) else {
                continue;
            };
            let Some((clip, phase, motion)) = clip_at(stage, npc, time, walk_speed(model)) else {
                continue;
            };
            let bucket = (phase * POSE_STEPS_PER_SECOND).round() as i64;
            if self.cast_figures.get(index).and_then(|figure| figure.posed) != Some((clip, bucket))
            {
                let seconds = bucket as f32 / POSE_STEPS_PER_SECOND as f32;
                let vertices = model.pose_looped(Some(clip), seconds, 0.0);
                if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                    eprintln!(
                        "cine pose npc {npc} unit {unit} clip {clip:?} phase {phase:.2} s (clip length {:?}) at {time:.2} s, standing at cell ({:.1}, {:.1})",
                        model.clip_duration(clip),
                        motion.at.0,
                        motion.at.1
                    );
                }
                renderer.update_mesh_vertices(&context.queue, mesh, &vertices);
                if let Some(figure) = self.cast_figures.get_mut(index) {
                    figure.posed = Some((clip, bucket));
                }
            }
            let ground = stage
                .ground(
                    motion.at.0.round().clamp(0.0, f32::from(u16::MAX)) as u16,
                    motion.at.1.round().clamp(0.0, f32::from(u16::MAX)) as u16,
                )
                .unwrap_or(0.0);
            let moved = (motion.at.0, motion.at.1, ground, motion.facing);
            if self.cast_figures.get(index).and_then(|figure| figure.moved) != Some(moved) {
                let list = transforms
                    .get_or_insert_with(|| scene.nodes.iter().map(|node| node.transform).collect());
                if let Some(slot) = list.get_mut(node) {
                    *slot = figure_transform(moved.0, moved.1, moved.2, moved.3);
                }
                if let Some(figure) = self.cast_figures.get_mut(index) {
                    figure.moved = Some(moved);
                }
            }
        }
        if let (Some(transforms), Some(renderer)) = (transforms, self.renderer.as_mut()) {
            renderer.set_node_transforms(&transforms);
        }
    }

    /// The "Follow actor" view: a side view of the actor four cells away, at eye height, looking
    /// at its chest. It goes where the figure goes (the drawn place of the playhead).
    fn follow_view(&self, npc: u32, time: f64) -> Option<View> {
        let motion = self.stage.motion_at(npc, time, 1.0)?;
        let ground = self
            .stage
            .ground(
                motion.at.0.round().clamp(0.0, f32::from(u16::MAX)) as u16,
                motion.at.1.round().clamp(0.0, f32::from(u16::MAX)) as u16,
            )
            .unwrap_or(0.0);
        let target = Vec3::new(
            motion.at.0 * CELL_SIZE,
            motion.at.1 * CELL_SIZE,
            ground + FOLLOW_CHEST,
        );
        // The figure's left side: a quarter turn from its facing.
        let side = (motion.facing + 90.0).to_radians();
        let eye = Vec3::new(
            target.x + side.cos() * FOLLOW_DISTANCE,
            target.y + side.sin() * FOLLOW_DISTANCE,
            target.z + 0.4,
        );
        view_from(eye, target - eye)
    }

    /// The actor the "Follow actor" view frames.
    pub fn followed(&self) -> Option<u32> {
        self.follow
    }

    /// Frame `npc` (`None` returns to the scene's camera).
    pub fn set_follow(&mut self, npc: Option<u32>) {
        self.follow = npc;
        self.rendered = None;
    }

    /// What the actor's figure plays at the playhead: the clip, its phase and the clip's length in
    /// seconds, for the readout that confirms motion.
    pub fn actor_readout(&mut self, npc: u32) -> Option<(ClipKind, f64, f64)> {
        let art = self.art.clone()?;
        let unit = self
            .cast_figures
            .iter()
            .find(|figure| figure.npc == npc)?
            .unit;
        let database = self.database.as_ref()?;
        let model = self.figures.model(&art, database, unit)?;
        let (clip, phase, _) = clip_at(&self.stage, npc, self.time, walk_speed(model))?;
        let length = model.clip_duration(clip).map_or(0.0, f64::from);
        Some((clip, phase, length))
    }

    /// The cast members drawn as figures, by npc id.
    pub fn figure_npcs(&self) -> Vec<u32> {
        self.cast_figures.iter().map(|figure| figure.npc).collect()
    }

    /// Whether the player draws this npc as a figure (a marker stands for the ones it cannot).
    pub fn has_figure(&self, npc: u32) -> bool {
        self.cast_figures.iter().any(|figure| figure.npc == npc)
    }

    /// Let the speech follow the playhead (`CUTSCENE-01-05`, `super::audio`): while the transport
    /// plays forward at speed 1 the line the playhead is in is heard from its own offset; a
    /// pause, a scrub, another speed or a mute silences it.
    fn follow_speech(&mut self) {
        let running = self.playing && (self.speed - 1.0).abs() <= 1e-3;
        self.speech.follow(
            &mut self.stage.lines,
            self.time,
            running,
            &self.paths.install,
            self.paths.mod_dir.as_deref(),
        );
    }

    /// Silence the speech and mute or unmute it (the transport's "Mute speech").
    /// Ask for a cell: the next click on the picture picks the ground cell under it (authoring
    /// a position, CUTSCENE-01-25).
    pub fn arm_pick(&mut self) {
        self.pick_armed = true;
        self.picked_cell = None;
    }

    /// Stop waiting for a pick.
    pub fn cancel_pick(&mut self) {
        self.pick_armed = false;
    }

    /// Whether a click is awaited.
    pub fn pick_armed(&self) -> bool {
        self.pick_armed
    }

    /// The cell a click picked, once.
    pub fn take_picked_cell(&mut self) -> Option<(u16, u16)> {
        self.picked_cell.take()
    }

    pub fn set_speech_muted(&mut self, muted: bool) {
        self.speech.set_muted(muted);
    }

    /// Whether speech is muted.
    pub fn speech_muted(&self) -> bool {
        self.speech.muted()
    }

    /// The name a line's speaker goes by: the avatar is "Avatar"; an npc is named by the unit
    /// type its placement on the map has (the figure with that script id, `UI-01`'s cutscene
    /// subtitle rule): chunk 2024's `StringID` read in the panel's language, the first language
    /// the text has when that one lacks it. A speaker the map does not place is "Unnamed
    /// character".
    pub fn speaker_name(&mut self, npc: u32) -> String {
        if npc == 0 {
            return "Avatar".to_string();
        }
        if let Some(name) = self.names.get(&npc) {
            return name.clone();
        }
        let name = self
            .stage
            .actors
            .iter()
            .find(|actor| actor.npc == npc)
            .and_then(|actor| {
                self.database
                    .as_ref()
                    .and_then(|database| unit_name(database, actor.unit, self.language))
            })
            .unwrap_or_else(|| "Unnamed character".to_string());
        // A map that is still loading has no placements yet: that answer is not kept.
        if !self.stage.actors.is_empty() {
            self.names.insert(npc, name.clone());
        }
        name
    }

    /// The speech player's last problem (`None` when it works).
    pub fn speech_note(&self) -> Option<&str> {
        self.speech.note()
    }

    /// Give the speech device its next block (once a frame; a device a fifth of a second ahead is
    /// left alone).
    pub fn pump_speech(&mut self) {
        self.speech.pump();
    }

    /// Whether a map's scene is still being built (the view says "Loading map…").
    pub fn map_loading(&self) -> bool {
        self.pending_build.is_some()
    }

    /// Build the scene of a map that was opened on an earlier frame, so the timeline is on screen
    /// while it pays: the frame a map opens draws the placeholder, the next one builds.
    fn settle_map(&mut self) {
        let Some((path, drawn)) = self.pending_build.clone() else {
            return;
        };
        if !drawn {
            return;
        }
        self.pending_build = None;
        if self.map.as_ref().is_none_or(|map| map.path != path) {
            return;
        }
        self.build_scene();
        self.built_for = Some(path);
    }

    /// Point the markers at the flight the playhead's camera program is flying (both camera modes
    /// show the same markers, and an edit reloads the file on the next frame). Before the first
    /// program starts, the markers belong to the first frame the picture shows (UX-21).
    pub fn update_spline(&mut self) {
        let Some((cue, clock)) = self.stage.cue_for_frame(self.time) else {
            return;
        };
        let cue = cue.clone();
        let index = self.stage.flight_index(&cue, clock);
        let reference = flight_files(&cue.text).get(index).cloned();
        if reference != self.spline_reference {
            self.spline_reference = reference;
            self.spline = None;
            self.spline_loaded_for = None;
        }
        if self.spline_reference.is_some() {
            self.load_spline();
        }
    }

    /// Read the running flight's spline from the mod first, then the install's scripts.
    fn load_spline(&mut self) {
        let Some(reference) = self.spline_reference.clone() else {
            self.spline = None;
            self.spline_loaded_for = None;
            return;
        };
        if self.spline_loaded_for.as_deref() == Some(reference.as_str()) {
            return;
        }
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(dir) = self.paths.mod_dir.clone() {
            roots.push(dir);
        }
        roots.push(self.paths.lua_root.clone());
        let mut found = None;
        for root in roots {
            let Some(path) = spline::resolve(&root, &reference) else {
                continue;
            };
            let Some(bytes) = crate::staged::read(&path) else {
                continue;
            };
            match spline::parse(&bytes) {
                Ok(model) => {
                    found = Some(model);
                    break;
                }
                Err(error) => self.notes.push(format!("{}: {error}", path.display())),
            }
        }
        if found.is_none() {
            self.notes
                .push(format!("`{reference}` is not under the mod or the scripts"));
        }
        self.spline = found;
        self.spline_loaded_for = Some(reference);
    }

    /// Read one script file a camera program names (a program path, `script/p63/x.lua`).
    fn read_script(&self, path: &str) -> Option<String> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(dir) = self.paths.mod_dir.clone() {
            roots.push(dir);
        }
        roots.push(self.paths.lua_root.clone());
        for root in roots {
            let Some(found) = spline::resolve(&root, path) else {
                continue;
            };
            if let Some(bytes) = crate::staged::read(&found) {
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
        }
        None
    }
}

/// An overview camera for the scene's first build (the renderer wants one; the panel replaces it
/// every frame).
fn overview_camera(centre: Vec3, side: u16) -> sf_render::Camera {
    let span = f32::from(side) * CELL_SIZE;
    let eye = to_render(Vec3::new(centre.x, span * 0.7, centre.z + span * 0.7));
    sf_render::Camera::look_at(eye, to_render(centre), Vec3::new(0.0, 1.0, 0.0))
}

/// The drawn height of a cell (renderer units), 0 outside the map.
fn ground_of(heights: &[u16], side: u16, x: u16, y: u16) -> f32 {
    if x >= side || y >= side {
        return 0.0;
    }
    heights
        .get(usize::from(y) * usize::from(side) + usize::from(x))
        .map_or(0.0, |raw| f32::from(*raw) * HEIGHT_UNIT)
}

/// The node transform of a drawn figure: its place in map cells (fractional between two cells
/// while it walks), the ground it stands on and its facing in whole degrees.
///
/// It is `sf_render::objects::object_transform` for a placement with the cell allowed to fall
/// between two: the renderer's object sink (`sf_render::objects`: `OBJECT_SINK`) lifts the model
/// 0.02 units out of the ground and the game (x, y) turns by `+facing`.
fn figure_transform(x: f32, y: f32, ground: f32, facing: f32) -> Mat4 {
    /// The renderer's `OBJECT_SINK` (`sf_render::objects`).
    const SINK: f32 = 0.02;
    let at = to_render(Vec3::new(x * CELL_SIZE, y * CELL_SIZE, ground - SINK));
    let (s, c) = facing.to_radians().sin_cos();
    Mat4([
        [c, 0.0, s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [-s, 0.0, c, 0.0],
        [at.x, at.y, at.z, 1.0],
    ])
}

/// The clip an actor draws at `time`, its phase in seconds and the motion it is drawn with: the
/// walk clip while a `Goto` has it walking (the phase is the ground it has covered, so its feet
/// keep the cadence), its talking movie while it speaks (`TalkAnimPlay`, or being the line's
/// speaker), its idle one otherwise (CUTSCENE-01-05/-21).
pub fn clip_at(stage: &Stage, npc: u32, time: f64, speed: f64) -> Option<(ClipKind, f64, Motion)> {
    let motion = stage.motion_at(npc, time, speed)?;
    let (clip, phase) = if motion.walking {
        (ClipKind::Walk, motion.walked)
    } else if let Some(since) = stage.talking_since(npc, time) {
        (ClipKind::Talk, time - since)
    } else {
        (ClipKind::Idle, time)
    };
    Some((clip, phase, motion))
}

/// A unit type's display name: its row in chunk 2024 names a text (`StringID`), read in
/// `language`, or in the first language the text carries.
pub fn unit_name(database: &sf_data::Database, unit: u16, language: u8) -> Option<String> {
    let row = database
        .table(2024)?
        .find_u16("UnitID", unit)
        .into_iter()
        .next()?;
    let text_id = row.u16("StringID")?;
    database.text(text_id, language).or_else(|| {
        database
            .text_by_id(text_id)
            .into_iter()
            .find_map(|record| record.display_text("Content"))
    })
}

/// A figure's walk cadence in cells a second: its walk clip's own walk cycle over the clip's
/// length (`FIG-JOB-T8`: the clip's phase is the ground the drawing covered over the cycle, so
/// one clip cycle covers one walk cycle's cells). One cell a second for a model whose library
/// ships no walk clip, so a walk still takes a plausible time.
pub fn walk_speed(model: &FigureModel) -> f64 {
    let cycle = f64::from(model.walk_cycle(ClipKind::Walk));
    let length = model.clip_duration(ClipKind::Walk).map_or(0.0, f64::from);
    if cycle > 0.1 && length > 0.05 {
        cycle / length
    } else {
        1.0
    }
}

/// Append a posed figure model to the scene as one static mesh with its materials and textures,
/// and return the mesh index (the place editor's own rule).
fn append_figure(scene: &mut Scene, model: &sf_render::FigureModel, posed: Vec<Vertex>) -> usize {
    let base_texture = scene.textures.len();
    let base_material = scene.materials.len();
    scene.textures.extend(model.textures.iter().cloned());
    for material in &model.materials {
        let mut material = material.clone();
        material.texture = material.texture.map(|t| t + base_texture);
        material.second_texture = material.second_texture.map(|t| t + base_texture);
        scene.materials.push(material);
    }
    let mut mesh = model.mesh.clone();
    mesh.name = "cine: figure".to_string();
    mesh.vertices = posed;
    for submesh in &mut mesh.submeshes {
        submesh.material = submesh.material.saturating_add(base_material);
    }
    scene.meshes.push(mesh.into());
    scene.meshes.len() - 1
}

/// Draw one rendered frame into an egui texture.
fn show_frame(
    texture: &mut Option<egui::TextureHandle>,
    ctx: &egui::Context,
    frame: &Frame,
    width: u32,
    height: u32,
) {
    let image =
        egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &frame.rgba8);
    match texture.as_mut() {
        Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
        None => {
            *texture =
                Some(ctx.load_texture("cinematic view", image, egui::TextureOptions::LINEAR));
        }
    }
}

/// The scene view's picture size for a panel rectangle (clamped to [`MAX_EDGE`]).
pub fn picture_size(rect: egui::Rect) -> (u32, u32) {
    let width = rect.width().max(1.0);
    let height = rect.height().max(1.0);
    let scale = (MAX_EDGE as f32 / width.max(height)).min(1.0);
    (
        ((width * scale).round() as u32).max(1),
        ((height * scale).round() as u32).max(1),
    )
}

/// The pixels a scene-space point shows at inside `rect`.
pub fn project_into(
    view: &View,
    point: Vec3,
    rect: egui::Rect,
    size: (u32, u32),
) -> Option<egui::Pos2> {
    let (px, py) = view.project(point, size.0, size.1)?;
    Some(egui::pos2(
        rect.left() + px * rect.width() / size.0.max(1) as f32,
        rect.top() + py * rect.height() / size.1.max(1) as f32,
    ))
}

/// A game-space point from a pixel in the picture, on the horizontal plane at `height`.
pub fn point_on_plane(
    view: &View,
    at: egui::Pos2,
    rect: egui::Rect,
    size: (u32, u32),
    height: f32,
) -> Option<[f64; 3]> {
    let px = (at.x - rect.left()) * size.0.max(1) as f32 / rect.width().max(1.0);
    let py = (at.y - rect.top()) * size.1.max(1) as f32 / rect.height().max(1.0);
    let (origin, direction) = view.pick_ray(px, py, size.0, size.1);
    if direction.z.abs() < 1e-6 {
        return None;
    }
    let t = (height - origin.z) / direction.z;
    if t <= 0.0 {
        return None;
    }
    let hit = origin + direction.scale(t);
    Some([f64::from(hit.x), f64::from(hit.y), f64::from(hit.z)])
}

/// The map cell under a pixel of the picture: the ray meets the ground plane, refined twice with
/// the terrain's own height at the cell it lands on (a hill is not a plane at height 0).
pub fn ground_cell(
    view: &View,
    at: egui::Pos2,
    rect: egui::Rect,
    size: (u32, u32),
    stage: &Stage,
) -> Option<(u16, u16)> {
    let mut height = 0.0f32;
    let mut cell = None;
    for _ in 0..3 {
        let hit = point_on_plane(view, at, rect, size, height)?;
        let x = (hit[0] / f64::from(CELL_SIZE)).round();
        let y = (hit[1] / f64::from(CELL_SIZE)).round();
        if !(0.0..=65535.0).contains(&x) || !(0.0..=65535.0).contains(&y) {
            return None;
        }
        let found = (x as u16, y as u16);
        height = stage.ground(found.0, found.1).unwrap_or(0.0);
        cell = Some(found);
    }
    cell
}

/// "Add camera point here": an [`spline::Edit::AddPoint`] from the current view.
///
/// The point goes after the last point the playhead's flight has passed (or at the end), its
/// position is the view's eye and its look-at a point [`LOOK_DISTANCE`] ahead, so the inserted
/// point keeps the shot the author framed.
pub fn add_point(player: &mut PlayerState) -> Option<Action> {
    let reference = player.spline_reference.clone()?;
    let view = player.mode_view()?;
    let (cue, clock) = {
        let (cue, clock) = player.stage.cue_for_frame(player.time)?;
        (cue.clone(), clock)
    };
    let spline = player.spline.as_ref()?;
    if spline.points.is_empty() {
        return Some(Action::Notice {
            error: true,
            text: format!("`{reference}` has no points to insert after"),
        });
    }
    let flight = player.stage.flight_index(&cue, clock);
    let _ = flight;
    let after = spline
        .points
        .iter()
        .rposition(|point| point.time.is_some_and(|time| time <= clock))
        .unwrap_or(spline.points.len().saturating_sub(1));
    let eye = [
        f64::from(view.eye.x),
        f64::from(view.eye.y),
        f64::from(view.eye.z),
    ];
    let forward = view.forward;
    let look = [
        eye[0] + f64::from(forward.x) * LOOK_DISTANCE,
        eye[1] + f64::from(forward.y) * LOOK_DISTANCE,
        eye[2] + f64::from(forward.z) * LOOK_DISTANCE,
    ];
    Some(Action::WriteSpline {
        reference,
        edit: spline::Edit::AddPoint {
            after,
            position: eye,
            time: clock,
            look: Some(look),
        },
    })
}

impl PlayerState {
    /// The view the picture shows this frame (the free-fly one when that mode is on).
    fn mode_view(&self) -> Option<View> {
        match self.mode {
            Mode::FreeFly => Some(self.free_fly.view()),
            Mode::Cutscene => self.view,
        }
    }
}

/// Wrap a subtitle at a word boundary (the letterbox wraps at its own width, CUTSCENE-01-03;
/// this band is narrower).
fn wrap(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + word.chars().count() + 1 > limit {
            out.push_str(&line);
            out.push('\n');
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    out.push_str(&line);
    out
}

/// The subtitle band's height in pixels for a wrapped text: one line of room per line plus the
/// band's padding, and never more than half the picture (a line longer than any shipped one is
/// still readable, and the picture keeps its middle).
fn subtitle_band_height(text: &str, picture_height: f32) -> f32 {
    let lines = text.lines().count().max(1) as f32;
    (SUB_BAND_PAD + SUB_LINE * lines).min(picture_height * 0.5)
}

/// The subtitle band's padding and line height, in pixels (a 13-point line).
const SUB_BAND_PAD: f32 = 16.0;
const SUB_LINE: f32 = 15.0;

/// Draw the player: the transport, the picture with its markers and its subtitle, and the scene's
/// controls. `super::view::show` owns the panel; this is its scene strip.
pub fn view(ui: &mut egui::Ui, player: &mut PlayerState, input: &SceneInput) -> Option<Action> {
    player.prepare(input);
    player.update_spline();
    let mut action = None;
    transport(ui, player);
    if let Some((error, text)) = &player.notice {
        ui.colored_label(
            if *error {
                crate::ui::style::EMBER_FORGE.error
            } else {
                crate::ui::style::EMBER_FORGE.ok
            },
            text.as_str(),
        );
    }
    let height = (ui.available_height() * 0.80).clamp(200.0, 620.0);
    let width = ui.available_width().max(240.0);
    let (outer, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    // The picture keeps the game's 16:9 frame inside the strip (a 5:1 strip would squeeze the
    // vertical field of view); the rest is the cinema's black band.
    let picture_height = height.min(width / PICTURE_ASPECT);
    let picture_width = (picture_height * PICTURE_ASPECT).min(width);
    let rect =
        egui::Rect::from_center_size(outer.center(), egui::vec2(picture_width, picture_height));
    ui.painter()
        .rect_filled(outer, 0.0, crate::ui::style::EMBER_FORGE.black);
    let response = ui.interact(
        rect,
        ui.make_persistent_id("cinematic-picture"),
        egui::Sense::click_and_drag(),
    );
    paint_picture(ui, player, rect, &response, &mut action);
    if let Some(from_controls) = scene_controls(ui, player) {
        action = Some(from_controls);
    }
    action
}

/// The transport row: play/pause, the scrubber, the speed and the steps.
fn transport(ui: &mut egui::Ui, player: &mut PlayerState) {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        let label = if player.playing { "Pause" } else { "Play" };
        if ui.button(label).clicked() {
            player.playing = !player.playing;
            player.last_tick = None;
            player.rendered = None;
            if !player.playing {
                player.speech.stop();
            }
        }
        if ui.button("|< Start").clicked() {
            player.set_time(0.0);
            changed = true;
        }
        if ui.button("< Step").clicked() {
            let now = player.time;
            let previous = player
                .stage
                .steps
                .iter()
                .rev()
                .find(|at| **at < now - 1e-6)
                .copied()
                .unwrap_or(0.0);
            player.set_time(previous);
            changed = true;
        }
        if ui.button("Step >").clicked() {
            let now = player.time;
            let next = player
                .stage
                .steps
                .iter()
                .find(|at| **at > now + 1e-6)
                .copied()
                .unwrap_or(player.duration());
            player.set_time(next);
            changed = true;
        }
        let mut speed = player.speed;
        ui.add(egui::Slider::new(&mut speed, 0.25..=4.0).text("speed"))
            .on_hover_text("Speech plays only at speed 1");
        if (speed - player.speed).abs() > 1e-6 {
            player.speed = speed;
            player.rendered = None;
        }
        let mut muted = player.speech_muted();
        if ui
            .checkbox(&mut muted, "Mute speech")
            .on_hover_text("Silence the spoken lines; the subtitles stay")
            .changed()
        {
            player.set_speech_muted(muted);
        }
    });
    // The playhead over the scene's whole length.
    let duration = player.duration();
    let mut time = player.time;
    let response = ui.add(
        egui::Slider::new(&mut time, 0.0..=duration)
            .show_value(true)
            .text("s"),
    );
    if response.changed() {
        player.playing = false;
        player.set_time(time);
        changed = true;
    }
    let _ = changed;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!(
            "{:.1} s of {:.1} s  -  step {}  -  {} actor{}",
            player.time,
            duration,
            player.stage.step_index(player.time).map_or(0, |i| i + 1),
            player.stage.actors.len(),
            crate::ui::widgets::plural_suffix(player.stage.actors.len())
        ));
        ui.separator();
        let cutscene = player.mode == Mode::Cutscene;
        if ui.selectable_label(cutscene, "Cutscene camera").clicked() {
            player.mode = Mode::Cutscene;
            player.rendered = None;
        }
        if ui.selectable_label(!cutscene, "Free fly").clicked() {
            player.enter_free_fly();
        }
    });
}

/// The picture: the rendered scene, its markers and the subtitle.
fn paint_picture(
    ui: &egui::Ui,
    player: &mut PlayerState,
    rect: egui::Rect,
    response: &egui::Response,
    action: &mut Option<Action>,
) {
    // The map a step opened on the last frame is built here, now (the placeholder was drawn).
    player.settle_map();
    player.pump_speech();
    // The play clock: real seconds while playing (the panel requests a repaint per frame).
    if player.playing {
        let now = std::time::Instant::now();
        let dt = player
            .last_tick
            .map_or(0.0, |last| now.duration_since(last).as_secs_f64());
        player.last_tick = Some(now);
        let time = player.time + dt * f64::from(player.speed);
        let duration = player.duration();
        if time >= duration {
            player.time = duration;
            player.playing = false;
        } else {
            player.time = time;
        }
        player.rendered = None;
        ui.ctx().request_repaint();
    } else {
        player.last_tick = None;
    }
    let size = picture_size(rect);
    // The line the playhead is in is heard while the transport plays at speed 1
    // (`CUTSCENE-01-05`).
    player.follow_speech();
    // The cast's figures follow the playhead: their clip and their place.
    player.animate(player.time);
    let view = player.camera_at(player.time);
    if player.pick_armed {
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if response.clicked() {
            if let (Some(view), Some(at)) = (view.as_ref(), response.interact_pointer_pos()) {
                if let Some(cell) = ground_cell(view, at, rect, size, &player.stage) {
                    player.picked_cell = Some(cell);
                    player.pick_armed = false;
                }
            }
        }
    }
    let mut drawn_view: Option<View> = None;
    let painter = ui.painter_at(rect);
    match view {
        Some(view) => {
            let camera = view.render_camera(size.0, size.1);
            let current = player.rendered.is_some_and(|(width, height, at, mode)| {
                width == size.0
                    && height == size.1
                    && (at - player.time).abs() < 1e-4
                    && mode == player.mode
            }) && player.warmup == 0;
            if player.warmup > 0 {
                player.warmup -= 1;
                ui.ctx().request_repaint();
            }
            if !current {
                let context = player.context.as_ref().and_then(|context| context.clone());
                if let (Some(context), Some(renderer), Some(scene)) =
                    (context, player.renderer.as_mut(), player.scene.as_ref())
                {
                    renderer.set_camera(camera);
                    match renderer.render_offscreen(
                        &context.device,
                        &context.queue,
                        scene,
                        size.0,
                        size.1,
                        FORMAT,
                    ) {
                        Ok(frame) => {
                            show_frame(&mut player.picture, ui.ctx(), &frame, size.0, size.1);
                            player.rendered = Some((size.0, size.1, player.time, player.mode));
                        }
                        Err(error) => {
                            player.notice =
                                Some((true, format!("the scene does not render: {error}")));
                        }
                    }
                }
            }
            player.view = Some(view);
            match &player.picture {
                Some(texture) => {
                    painter.image(
                        texture.id(),
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        crate::ui::style::EMBER_FORGE.white,
                    );
                }
                None => {
                    painter.rect_filled(rect, 0.0, crate::ui::style::EMBER_FORGE.bg0);
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        if player.map_loading() {
                            "Loading map…"
                        } else {
                            "the scene is not drawn (no device)"
                        },
                        egui::FontId::proportional(13.0),
                        crate::ui::style::EMBER_FORGE.dim,
                    );
                }
            }
            drawn_view = Some(view);
        }
        None => {
            painter.rect_filled(rect, 0.0, crate::ui::style::EMBER_FORGE.bg0);
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if player.stage.cues.is_empty() {
                    "this scene names no camera program"
                } else {
                    "the camera's first frame is not ready"
                },
                egui::FontId::proportional(13.0),
                crate::ui::style::EMBER_FORGE.dim,
            );
        }
    }
    // The subtitle: the running line, drawn the way the letterbox draws it (CUTSCENE-01-03).
    let shown = player
        .stage
        .line_at(player.time)
        .map(|line| (line.speaker, line.text.clone()));
    if let Some((speaker, line_text)) = shown {
        let speaker = player.speaker_name(speaker);
        let text = wrap(&format!("{speaker}: {line_text}"), 76);
        // The band grows with the wrapped text: a long line's third and fourth rows are not cut
        // off by a fixed 54-pixel strip.
        let height = subtitle_band_height(&text, rect.height());
        let band = egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.bottom() - height),
            egui::pos2(rect.right(), rect.bottom()),
        );
        painter.rect_filled(band, 0.0, crate::ui::style::EMBER_FORGE.scrim_subtitle);
        painter.text(
            egui::pos2(rect.center().x, band.center().y),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(13.0),
            crate::ui::style::EMBER_FORGE.text,
        );
    }
    // The editorial markers go over the letterbox band too: a figure hidden behind the subtitle
    // would make the scene view lie about where the cast stands.
    if let Some(view) = &drawn_view {
        markers(ui, player, rect, size, view, response, action);
    }
    if player.map_loading() {
        // The placeholder has been on screen for a frame; the next one builds the scene.
        if let Some((_, drawn)) = &mut player.pending_build {
            *drawn = true;
        }
    }
}

/// The spline markers: the points, their look-at targets and the path between them.
fn markers(
    ui: &egui::Ui,
    player: &mut PlayerState,
    rect: egui::Rect,
    size: (u32, u32),
    view: &View,
    response: &egui::Response,
    action: &mut Option<Action>,
) {
    let painter = ui.painter_at(rect);
    if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
        for npc in &player.stage.cast {
            let cell = player.stage.cell_at(*npc, player.time);
            let anchor = player.stage.anchor(*npc, player.time);
            let screen = anchor.map(|anchor| {
                project_into(
                    view,
                    Vec3::new(anchor[0] as f32, anchor[1] as f32, anchor[2] as f32),
                    rect,
                    size,
                )
            });
            eprintln!("cine marker npc {npc} cell {cell:?} anchor {anchor:?} screen {screen:?}");
        }
    }
    // The scene's cast the view cannot draw as a figure (the avatar, an npc the map does not
    // place, a unit the art does not ship): a marker, so the author still sees who is meant.
    for npc in player.stage.cast.clone() {
        if player.has_figure(npc) {
            continue;
        }
        let Some(anchor) = player.stage.anchor(npc, player.time) else {
            continue;
        };
        let Some(screen) = project_into(
            view,
            Vec3::new(anchor[0] as f32, anchor[1] as f32, anchor[2] as f32),
            rect,
            size,
        ) else {
            continue;
        };
        let colour = if npc == 0 {
            crate::ui::style::EMBER_FORGE.blue
        } else {
            crate::ui::style::EMBER_FORGE.ok
        };
        painter.circle_stroke(screen, 6.0, egui::Stroke::new(1.5, colour));
        painter.text(
            screen + egui::vec2(8.0, -6.0),
            egui::Align2::LEFT_TOP,
            player.speaker_name(npc),
            egui::FontId::proportional(10.0),
            colour,
        );
    }
    let Some(spline) = player.spline.clone() else {
        return;
    };
    let placed = spline.placed();
    let projected: Vec<Option<egui::Pos2>> = placed
        .iter()
        .map(|(_, position)| {
            project_into(
                view,
                Vec3::new(position[0] as f32, position[1] as f32, position[2] as f32),
                rect,
                size,
            )
        })
        .collect();
    for pair in projected.windows(2) {
        if let [Some(a), Some(b)] = pair {
            painter.line_segment(
                [*a, *b],
                egui::Stroke::new(1.5, crate::ui::style::EMBER_FORGE.blue),
            );
        }
    }
    for (index, (at, _)) in placed.iter().enumerate() {
        let Some(screen) = projected.get(index).copied().flatten() else {
            continue;
        };
        let selected = player.selected_point == Some(*at);
        painter.circle_filled(
            screen,
            if selected {
                MARKER_RADIUS + 2.0
            } else {
                MARKER_RADIUS
            },
            if selected {
                crate::ui::style::EMBER_FORGE.accent
            } else {
                crate::ui::style::EMBER_FORGE.text
            },
        );
        if let Some(spline::Look::Position(look)) =
            spline.points.get(*at).and_then(|point| point.look)
        {
            if let Some(target) = project_into(
                view,
                Vec3::new(look[0] as f32, look[1] as f32, look[2] as f32),
                rect,
                size,
            ) {
                painter.line_segment(
                    [screen, target],
                    egui::Stroke::new(1.0, crate::ui::style::EMBER_FORGE.mute),
                );
                painter.circle_stroke(
                    target,
                    3.0,
                    egui::Stroke::new(1.0, crate::ui::style::EMBER_FORGE.dim),
                );
            }
        }
    }
    // Grabbing a marker: the nearest projected point under the pointer.
    if response.drag_started() {
        if let Some(pointer) = response.interact_pointer_pos() {
            let nearest = placed
                .iter()
                .enumerate()
                .filter_map(|(index, (at, position))| {
                    let screen = projected.get(index).copied().flatten()?;
                    let distance = screen.distance(pointer);
                    (distance <= GRAB).then_some((distance, *at, position[2]))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, at, height)) = nearest {
                player.selected_point = Some(at);
                player.drag = Some((at, height as f32));
                player.rendered = None;
                *action = Some(Action::FocusPoint { index: at });
            }
        }
    }
    if response.dragged() {
        if let (Some(pointer), Some((at, height))) = (response.interact_pointer_pos(), player.drag)
        {
            if let Some(point) = point_on_plane(view, pointer, rect, size, height) {
                // The live drag previews on the spline the panel holds; the file is written once,
                // when the drag ends.
                if let Some(spline) = player.spline.as_mut() {
                    if let Some(entry) = spline.points.get_mut(at) {
                        entry.position = Some(point);
                    }
                }
                player.rendered = None;
            }
        }
    }
    if response.drag_stopped() {
        if let Some((at, _)) = player.drag.take() {
            if let (Some(reference), Some(position)) = (
                player.spline_reference.clone(),
                player
                    .spline
                    .as_ref()
                    .and_then(|spline| spline.points.get(at))
                    .and_then(|point| point.position),
            ) {
                *action = Some(Action::WriteSpline {
                    reference,
                    edit: spline::Edit::MovePoint {
                        index: at,
                        position,
                    },
                });
            }
        }
    }
}

/// The row under the picture: the followed actor, the free-fly steering and "add camera point
/// here". The map is the project's: the panel resolves it from the game folder (UX-21), so there
/// is no map field here.
fn scene_controls(ui: &mut egui::Ui, player: &mut PlayerState) -> Option<Action> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        follow_controls(ui, player);
        ui.separator();
        if ui
            .button("Add camera point here")
            .on_hover_text(
                "Inserts a spline point at the current view's eye and look, at the playhead's time",
            )
            .clicked()
        {
            action = add_point(player);
        }
        if let Some(point) = player.selected_point {
            ui.label(format!("point {point} selected"));
        }
    });
    if let Some(action) = action {
        match action {
            Action::Notice { error, text } => player.notice = Some((error, text)),
            other => return Some(other),
        }
    }
    if player.mode == Mode::FreeFly {
        free_fly_controls(ui, player);
    }
    if !player.notes.is_empty() {
        ui.label(egui::RichText::new(player.notes.join(" · ")).small().weak());
    }
    if let Some(note) = player.speech_note() {
        ui.label(
            egui::RichText::new(format!("speech: {note}"))
                .small()
                .color(crate::ui::style::EMBER_FORGE.accent),
        );
    }
    None
}

/// The "Follow actor" choice and, under it, what the followed actor's figure plays: the clip and a
/// phase bar, so motion is confirmed by the numbers as well as the picture.
fn follow_controls(ui: &mut egui::Ui, player: &mut PlayerState) {
    let mut chosen = player.followed();
    let figures = player.figure_npcs();
    let label = chosen.map_or_else(
        || "Scene camera".to_string(),
        |npc| player.speaker_name(npc),
    );
    egui::ComboBox::from_label("Follow actor")
        .selected_text(label)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut chosen, None, "Scene camera");
            for npc in figures {
                let name = player.speaker_name(npc);
                ui.selectable_value(&mut chosen, Some(npc), name);
            }
        })
        .response
        .on_hover_text("Frame one actor from the side, so its walking and talking can be seen");
    if chosen != player.followed() {
        player.set_follow(chosen);
    }
    if let Some(npc) = player.followed() {
        if let Some((clip, phase, length)) = player.actor_readout(npc) {
            let looped = if length > 1e-3 {
                phase.rem_euclid(length)
            } else {
                0.0
            };
            ui.label(format!("{clip:?} clip, {looped:.2} of {length:.2} s"));
            ui.add(
                egui::ProgressBar::new(if length > 1e-3 {
                    (looped / length) as f32
                } else {
                    0.0
                })
                .desired_width(110.0),
            );
        }
    }
}

/// The free-fly steering: WASD moves, Q/E the height, the arrows turn, Shift is faster.
fn free_fly_controls(ui: &mut egui::Ui, player: &mut PlayerState) {
    let ctx = ui.ctx().clone();
    let mut fly = player.free_fly;
    let mut moved = false;
    let typing = crate::ui::shortcuts::typing(&ctx);
    let step = if ctx.input(|i| i.modifiers.shift) {
        4.0
    } else {
        1.0
    };
    // While a text field has the keyboard the camera stays put: typing a subtitle or a name
    // must not fly the view (EDAUD-28).
    if !typing {
        ctx.input(|input| {
            let forward = fly.view().forward;
            let mut eye = fly.eye;
            if input.key_down(egui::Key::W) {
                eye = [
                    eye[0] + forward.x * step,
                    eye[1] + forward.y * step,
                    eye[2] + forward.z * step,
                ];
                moved = true;
            }
            if input.key_down(egui::Key::S) {
                eye = [
                    eye[0] - forward.x * step,
                    eye[1] - forward.y * step,
                    eye[2] - forward.z * step,
                ];
                moved = true;
            }
            let (sy, cy) = fly.yaw.sin_cos();
            if input.key_down(egui::Key::D) {
                eye = [eye[0] + cy * step, eye[1] + sy * step, eye[2]];
                moved = true;
            }
            if input.key_down(egui::Key::A) {
                eye = [eye[0] - cy * step, eye[1] - sy * step, eye[2]];
                moved = true;
            }
            if input.key_down(egui::Key::E) {
                eye[2] += step;
                moved = true;
            }
            if input.key_down(egui::Key::Q) {
                eye[2] -= step;
                moved = true;
            }
            if moved {
                fly.eye = eye;
            }
            if input.key_down(egui::Key::ArrowLeft) {
                fly.yaw -= 0.02;
                moved = true;
            }
            if input.key_down(egui::Key::ArrowRight) {
                fly.yaw += 0.02;
                moved = true;
            }
            if input.key_down(egui::Key::ArrowUp) {
                fly.pitch = (fly.pitch + 0.02).min(1.5);
                moved = true;
            }
            if input.key_down(egui::Key::ArrowDown) {
                fly.pitch = (fly.pitch - 0.02).max(-1.5);
                moved = true;
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Free fly: W A S D move, Q E height, arrows turn, Shift faster")
                .small()
                .weak(),
        );
        let mut eye = fly.eye;
        ui.label("eye");
        for slot in eye.iter_mut() {
            ui.add(egui::DragValue::new(slot).speed(0.5));
        }
        if eye != fly.eye {
            fly.eye = eye;
            moved = true;
        }
        if ui.button("Take the cutscene camera's place").clicked() {
            // The free-fly view starts where the cutscene camera is, so an added point is a small
            // move from the shipped shot.
            if let Some(view) = player.view.as_ref() {
                fly.eye = [view.eye.x, view.eye.y, view.eye.z];
                let forward = view.forward;
                fly.yaw = (-forward.x).atan2(forward.y);
                fly.pitch = forward.z.clamp(-1.0, 1.0).asin();
                moved = true;
            }
        }
    });
    if moved {
        player.free_fly = fly;
        player.rendered = None;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn stage() -> Stage {
        Stage {
            name: "Test".to_string(),
            seconds: 4.0,
            steps: vec![0.0, 2.0, 3.0, 4.0],
            cues: vec![Cue {
                start: 2.0,
                name: "CamA".to_string(),
                text: String::new(),
                window: 34.0,
            }],
            lines: vec![
                Line {
                    start: 2.0,
                    speaker: 3107,
                    text: "Willkommen".to_string(),
                    speech: None,
                    ..Line::default()
                },
                Line {
                    start: 3.0,
                    speaker: 0,
                    text: "Danke".to_string(),
                    speech: None,
                    ..Line::default()
                },
            ],
            actors: vec![Actor {
                npc: 3107,
                unit: 1002,
                cell: (68, 151),
                angle: 0,
            }],
            cast: vec![0, 3107],
            moves: vec![Move {
                at: 2.5,
                npc: 3107,
                cell: (70, 155),
            }],
            animations: Vec::new(),
            heights: vec![0; 16],
            side: 4,
            map_path: None,
            walk_speeds: BTreeMap::new(),
            jobs: None,
            routes: BTreeMap::new(),
        }
    }

    #[test]
    fn an_actor_stands_on_its_placement_and_walks_to_its_goto() {
        let stage = stage();
        assert_eq!(stage.cell_at(3107, 0.0), Some((68, 151)));
        assert_eq!(stage.cell_at(3107, 2.4), Some((68, 151)));
        assert_eq!(stage.cell_at(3107, 2.5), Some((70, 155)));
        assert_eq!(stage.cell_at(3107, 99.0), Some((70, 155)));
        // Npc 0 has no map placement: only a goto puts it somewhere.
        assert_eq!(stage.cell_at(0, 0.0), None);
    }

    #[test]
    fn an_actor_walks_its_goto_between_the_cells_and_faces_the_way_it_goes() {
        let stage = stage();
        // It stands at its placement, facing the placement's own angle, before the goto's time.
        let standing = stage.motion_at(3107, 0.0, 1.0).expect("the placed actor");
        assert_eq!(standing.at, (68.0, 151.0));
        assert!(!standing.walking);
        assert_eq!(standing.facing, 0.0);
        // The goto is 2 cells east and 4 north (4.472 cells): at a cell a second it is walked
        // over 4.472 s, half way at 2.236 s, and it faces the way it goes (atan2(4, 2)).
        let half = stage.motion_at(3107, 2.5 + 2.236, 1.0).expect("mid-walk");
        assert!(half.walking);
        assert!((half.at.0 - 69.0).abs() < 0.05, "{:?}", half.at);
        assert!((half.at.1 - 153.0).abs() < 0.05, "{:?}", half.at);
        assert!((half.facing - 63.4349).abs() < 0.01, "{}", half.facing);
        // Faster, the same walk takes less time; once it is over it stands on the target.
        assert!(!stage.motion_at(3107, 5.0, 2.0).expect("walked").walking);
        let end = stage.motion_at(3107, 20.0, 1.0).expect("the actor");
        assert_eq!(end.at, (70.0, 155.0));
        assert!(!end.walking);
        // The avatar has no placement and no unit: it is drawn as a marker, not a figure.
        assert!(stage.motion_at(0, 0.0, 1.0).is_none());
    }

    #[test]
    fn a_figure_walks_then_stands_and_talks_when_the_scene_says_so() {
        let mut stage = stage();
        // A line of the actor's own at 7 s, after its 4.47 s walk (the camera's program and the
        // other lines do not matter here).
        stage.lines.push(Line {
            start: 7.0,
            speaker: 3107,
            text: "Weiter".to_string(),
            speech: None,
            ..Line::default()
        });
        // Mid-walk it plays the walk clip, at the phase of the ground it has covered.
        let (clip, phase, motion) = clip_at(&stage, 3107, 3.5, 1.0).expect("the actor");
        assert_eq!(clip, ClipKind::Walk);
        assert!(motion.walking);
        assert!((phase - 1.0).abs() < 1e-9, "{phase}");
        // A line whose speaker it is plays the talking movie (`IS_TALKING`).
        let (clip, phase, motion) = clip_at(&stage, 3107, 7.5, 1.0).expect("the actor");
        assert_eq!(clip, ClipKind::Talk);
        assert!(!motion.walking);
        assert!((phase - 0.5).abs() < 1e-9, "{phase}");
        // A `TalkAnimPlay` the scene spells does the same, and its `TalkAnimStop` ends it.
        stage.animations.push(Anim {
            at: 9.0,
            npc: 3107,
            talking: true,
        });
        stage.animations.push(Anim {
            at: 10.0,
            npc: 3107,
            talking: false,
        });
        assert_eq!(
            clip_at(&stage, 3107, 9.5, 1.0).map(|(clip, _, _)| clip),
            Some(ClipKind::Talk)
        );
        // After the stop (and no line) it stands and plays its idle clip.
        assert_eq!(
            clip_at(&stage, 3107, 20.0, 1.0).map(|(clip, _, _)| clip),
            Some(ClipKind::Idle)
        );
        assert_eq!(clip_at(&stage, 0, 3.5, 1.0), None);
    }

    /// A goto walks the game's path search: with a wall between the walker and its target the
    /// route goes round it (eight-way steps, each one cell), and the figure is drawn on the route
    /// - never on the straight line through the wall.
    #[test]
    fn a_goto_walks_round_a_wall_on_the_game_grid() {
        use sf_game::map::cell_flags::BLOCKED;
        let mut grid = sf_game::MapGrid::flat(16);
        // A wall at x = 5 from y = 2 to y = 13: the walk must go round either end.
        for y in 2..14u16 {
            let cell = sf_game::Cell::new(5, y);
            let sector = grid.sector(cell);
            assert!(grid.set_dynamic(cell, BLOCKED, sector, 0));
        }
        let from = (2u16, 8u16);
        let to = (9u16, 8u16);
        let route = plan_route(&grid, from, to).expect("a way round the wall");
        assert_eq!(route.first().copied(), Some(from));
        assert_eq!(route.last().copied(), Some(to));
        assert!(
            route.len() > 8,
            "the detour is longer than the straight 7 cells: {route:?}"
        );
        // Every step is one cell, and no step lands on the wall.
        for pair in route.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let dx = i32::from(b.0) - i32::from(a.0);
            let dy = i32::from(b.1) - i32::from(a.1);
            assert!(
                dx.abs() <= 1 && dy.abs() <= 1 && (dx, dy) != (0, 0),
                "{a:?} -> {b:?}"
            );
            assert!(
                !(b.0 == 5 && (2..14).contains(&b.1)),
                "the route steps on the wall at {b:?}"
            );
        }
        // A target the map closes off has no route: the scene keeps the straight line.
        for y in 0..16u16 {
            let cell = sf_game::Cell::new(5, y);
            let sector = grid.sector(cell);
            grid.set_dynamic(cell, BLOCKED, sector, 0);
        }
        assert!(plan_route(&grid, from, to).is_none());

        // The stage draws the walk along the route: at half the walk it stands beside the wall,
        // not halfway across it.
        let mut stage = stage();
        let open = {
            let mut grid = sf_game::MapGrid::flat(16);
            for y in 2..14u16 {
                let cell = sf_game::Cell::new(3, y);
                let sector = grid.sector(cell);
                grid.set_dynamic(cell, BLOCKED, sector, 0);
            }
            plan_route(&grid, (1, 8), (5, 8)).expect("a way round")
        };
        stage.actors = vec![Actor {
            npc: 7,
            unit: 1,
            cell: (1, 8),
            angle: 0,
        }];
        stage.moves = vec![Move {
            at: 0.0,
            npc: 7,
            cell: (5, 8),
        }];
        stage.walk_speeds.insert(7, 100);
        stage.routes.insert(route_key(7, 0.0, (5, 8)), open);
        // A second into the walk it is on the route's first step, which the wall forces off the
        // straight line y = 8.
        let middle = stage.motion_at(7, 0.5, 1.0).expect("walking");
        assert!(middle.walking);
        assert!(
            (middle.at.1 - 8.0).abs() > 0.05,
            "the figure is off the straight line: {:?}",
            middle.at
        );
    }

    /// The route of a scene's gotos is chained: the second walk starts where the first ended.
    #[test]
    fn goto_routes_chain_from_one_walk_to_the_next() {
        let grid = sf_game::MapGrid::flat(16);
        let actors = vec![Actor {
            npc: 3,
            unit: 1,
            cell: (1, 1),
            angle: 0,
        }];
        let moves = vec![
            Move {
                at: 0.0,
                npc: 3,
                cell: (2, 2),
            },
            Move {
                at: 1.0,
                npc: 3,
                cell: (5, 5),
            },
        ];
        let routes = plan_goto_routes(&grid, &actors, &moves);
        assert_eq!(routes.len(), 2);
        let first = routes
            .get(&route_key(3, 0.0, (2, 2)))
            .expect("the first walk's route");
        assert_eq!(first.first().copied(), Some((1, 1)));
        assert_eq!(first.last().copied(), Some((2, 2)));
        let second = routes
            .get(&route_key(3, 1.0, (5, 5)))
            .expect("the second walk's route");
        assert_eq!(second.first().copied(), Some((2, 2)));
        assert_eq!(second.last().copied(), Some((5, 5)));
        // A walk with no actor placement starts where its own move says.
        let routes = plan_goto_routes(&grid, &[], &moves[1..]);
        let only = routes
            .get(&route_key(3, 1.0, (5, 5)))
            .expect("the one walk's route");
        assert_eq!(only.first().copied(), Some((5, 5)));
    }

    /// Routes are keyed by the walk, not by its place in the list: a goto that an edit moved or
    /// added cannot inherit another walk's route, and a walk with no entry is the straight line.
    #[test]
    fn an_edited_goto_never_wears_another_walks_route() {
        let mut grid = sf_game::MapGrid::flat(16);
        // A wall that forces the old walk round it.
        for y in 2..14u16 {
            let cell = sf_game::Cell::new(6, y);
            let sector = grid.sector(cell);
            grid.set_dynamic(cell, sf_game::map::cell_flags::BLOCKED, sector, 0);
        }
        let mut stage = stage();
        stage.actors = vec![Actor {
            npc: 9,
            unit: 1,
            cell: (2, 8),
            angle: 0,
        }];
        stage.moves = vec![Move {
            at: 1.0,
            npc: 9,
            cell: (10, 8),
        }];
        stage.walk_speeds.insert(9, 100);
        stage.routes = plan_goto_routes(&grid, &stage.actors, &stage.moves);
        let planned = stage.motion_at(9, 1.5, 1.0).expect("walking");
        assert!(planned.walking);
        assert!(
            (planned.at.1 - 8.0).abs() > 0.4,
            "the planned walk rounds the wall: {:?}",
            planned.at
        );
        // The author drags the goto to another cell and time *without* a rebuild: the old route
        // must not be worn by the new walk - it has no entry, so it is the straight line.
        stage.moves = vec![Move {
            at: 5.0,
            npc: 9,
            cell: (3, 2),
        }];
        let edited = stage.motion_at(9, 5.4, 1.0).expect("walking");
        assert!(edited.walking);
        // It is on the straight line (2,8) -> (3,2), and nowhere near the old wall detour.
        let p = edited.at.0 - 2.0;
        let expected_y = 8.0 - 6.0 * p;
        assert!(
            (edited.at.1 - expected_y).abs() < 0.05,
            "{:?} is off the straight line",
            edited.at
        );
        assert!(p > 0.0 && p < 1.0, "{:?}", edited.at);
    }

    /// A route's first step pays no turn penalty (the figure has not walked yet), and a real turn
    /// still does: a diagonal first cell costs what `goto_seconds` charges for the same cell, and
    /// the diagonal-then-east route is longer than its two cells taken apart.
    #[test]
    fn a_routes_first_step_is_not_a_turn() {
        let diagonal = step_durations(&[(0, 0), (1, 1)], Some(100), 1.0, HERO_WALK_ROW);
        let sum: f64 = diagonal.iter().sum();
        let straight = goto_seconds(1, 1, 100, HERO_WALK_ROW);
        assert!(
            (sum - straight).abs() < 1e-6,
            "route {sum} vs goto {straight}"
        );
        // Two clear cells in one direction: the same as walking them without a route.
        let lane = step_durations(&[(4, 4), (4, 5), (4, 6)], Some(100), 1.0, HERO_WALK_ROW);
        let lane_sum: f64 = lane.iter().sum();
        let two = goto_seconds(0, 2, 100, HERO_WALK_ROW);
        assert!((lane_sum - two).abs() < 1e-6, "{lane_sum} vs {two}");
        // A real turn (diagonal, then east) is charged on top of the two steps.
        let turned = step_durations(&[(0, 0), (1, 1), (2, 1)], Some(100), 1.0, HERO_WALK_ROW);
        let turned_sum: f64 = turned.iter().sum();
        let parts: f64 = sum
            + step_durations(&[(0, 0), (1, 0)], Some(100), 1.0, HERO_WALK_ROW)
                .iter()
                .sum::<f64>();
        assert!(turned_sum > parts, "{turned_sum} vs {parts}");
    }

    #[test]
    fn the_walk_row_is_the_goto_jobs_table_row() {
        assert_eq!(Stage::default().walk_row(), HERO_WALK_ROW);
        let mut stage = stage();
        assert_eq!(stage.walk_row(), HERO_WALK_ROW, "no table: the shipped row");
        stage.jobs = Some(sf_game::JobTable::from_millis(&[(
            sf_game::JobId::GOTO,
            1_000,
        )]));
        assert_eq!(stage.walk_row(), 10 << 16);
        stage.walk_speeds.insert(3107, 100);
        assert!(
            goto_seconds(2, 4, 100, stage.walk_row()) > goto_seconds(2, 4, 100, HERO_WALK_ROW),
            "a 10-tick row walks slower than the shipped 7-tick row"
        );
        assert!(
            stage
                .motion_at(3107, 2.5 + 0.5, 1.0)
                .is_some_and(|motion| motion.walking),
            "still walking half a second in"
        );
        // The install's own table (from its paks) says 790 ms = 7 ticks for `Goto`.
        if let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") {
            let install = install.to_string_lossy().into_owned();
            match load_jobs(&install) {
                Some(table) => {
                    assert_eq!(table.row(sf_game::JobId::GOTO), HERO_WALK_ROW);
                    assert_eq!(table.dwell(sf_game::JobId::GOTO), 7);
                }
                None => eprintln!("skipped the install's table: {install} carries no jobdata.des"),
            }
        }
    }

    #[test]
    fn the_engine_walks_a_flat_cell_in_about_eight_tenths_of_a_second() {
        // FIG-JOB-08 on flat ground at 100 %: 7 << 16 * 120 / 100 = 8.4 ticks a straight cell.
        let ten = goto_seconds(0, 10, 100, HERO_WALK_ROW);
        assert!((ten - 8.4).abs() < 0.11, "{ten}");
        // A diagonal cell costs 1.41 times as much; a faster walker takes proportionally less.
        let diagonal = goto_seconds(10, 10, 100, HERO_WALK_ROW);
        assert!((diagonal - 8.4 * 1.41 * 1.0).abs() < 0.2, "{diagonal}");
        assert!(goto_seconds(0, 10, 200, HERO_WALK_ROW) < ten * 0.55);
        assert_eq!(goto_seconds(0, 0, 100, HERO_WALK_ROW), 0.0);
    }

    #[test]
    fn a_walker_with_a_walk_speed_block_arrives_at_the_engines_time() {
        let mut stage = stage();
        stage.walk_speeds.insert(3107, 100);
        // The goto is 2 cells east and 4 north, walked as 2 diagonal and 2 straight cells.
        let seconds = goto_seconds(2, 4, 100, HERO_WALK_ROW);
        let before = stage
            .motion_at(3107, 2.5 + seconds - 0.2, 1.0)
            .expect("walking");
        assert!(before.walking);
        let after = stage
            .motion_at(3107, 2.5 + seconds + 0.2, 1.0)
            .expect("arrived");
        assert!(!after.walking);
        assert_eq!(after.at, (70.0, 155.0));
    }

    /// Rohen's first goto in Greyfell's opening takes the engine's time at his own walk speed.
    #[test]
    fn rohens_first_goto_takes_the_engines_time() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            return;
        };
        let cff = Path::new(&install).join("data").join("GameData.cff");
        let Ok(database) = sf_data::Database::load(&cff) else {
            return;
        };
        let speed = unit_walk_speed(&database, 856);
        eprintln!("Rohen's walk speed block: {speed}");
        // (69, 248) -> (69, 259): eleven straight cells.
        let seconds = goto_seconds(0, 11, speed, HERO_WALK_ROW);
        let expected = 11.0 * 8.4 * 100.0 / f64::from(speed) / 10.0;
        assert!((seconds - expected).abs() < 0.2, "{seconds} vs {expected}");
    }

    #[test]
    fn a_speaker_is_named_never_numbered() {
        let mut player = PlayerState::new();
        // The avatar is the avatar; an npc the map does not place is an unnamed character (the
        // subtitle never says "npc 3107").
        assert_eq!(player.speaker_name(0), "Avatar");
        assert_eq!(player.speaker_name(3107), "Unnamed character");
        assert!(!player.speaker_name(3107).contains("3107"));
    }

    /// Greyfell's messenger (npc 3107, unit 856) is named by the text behind his unit's row.
    #[test]
    fn a_unit_is_named_by_its_text_row_in_the_install() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            return;
        };
        let cff = Path::new(&install).join("data").join("GameData.cff");
        let Ok(database) = sf_data::Database::load(&cff) else {
            return;
        };
        let name = unit_name(&database, 856, 1).expect("the unit has a name");
        assert_eq!(name, "Rohen");
        // A language the text lacks falls back to the first it has; an unknown unit has no name.
        assert!(unit_name(&database, 856, 200).is_some());
        assert!(unit_name(&database, u16::MAX, 1).is_none());
    }

    #[test]
    fn a_line_lasts_as_long_as_its_voice_once_the_voice_is_measured() {
        let mut stage = stage();
        // A measured voice of 10 s holds the last line (it starts at 3 s) for 10 s.
        let last = stage.lines.len() - 1;
        stage.lines[last].audio_seconds = Some(10.0);
        assert!(stage.line_at(12.5).is_some());
        assert!(stage.line_at(13.5).is_none());
    }

    #[test]
    fn the_anchor_is_the_cell_scaled_and_lifted_by_the_ground() {
        let mut stage = stage();
        stage.actors = vec![Actor {
            npc: 3107,
            unit: 1002,
            cell: (1, 2),
            angle: 0,
        }];
        stage.heights = vec![100; 16];
        let anchor = stage.anchor(3107, 0.0).expect("the actor's anchor");
        assert!((anchor[0] - 1.0 * f64::from(CELL_SIZE)).abs() < 1e-9);
        assert!((anchor[1] - 2.0 * f64::from(CELL_SIZE)).abs() < 1e-9);
        assert!((anchor[2] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_click_in_the_scene_view_picks_the_cell_under_it() {
        let stage = stage();
        let cell = f32::from(10u8) * CELL_SIZE;
        // A camera straight above cell (10, 20), 8 cells up, looking down; +x is right on the
        // picture and +y is up.
        let view = View {
            eye: Vec3::new(cell, 20.0 * CELL_SIZE, 8.0 * CELL_SIZE),
            forward: Vec3::new(0.0, 0.0, -1.0),
            right: Vec3::new(1.0, 0.0, 0.0),
            up: Vec3::new(0.0, 1.0, 0.0),
            view_angles: None,
        };
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(640.0, 360.0));
        let size = (640, 360);
        let centre = rect.center();
        assert_eq!(
            ground_cell(&view, centre, rect, size, &stage),
            Some((10, 20)),
            "the middle of the picture is the cell below the eye"
        );
        // A click to the right of the middle lands on a larger x, one above it on a larger y; the
        // same pixel offset on both axes keeps the other coordinate.
        let right = ground_cell(&view, centre + egui::vec2(120.0, 0.0), rect, size, &stage)
            .expect("a cell to the right");
        assert!(right.0 > 10 && right.1 == 20, "{right:?}");
        let above = ground_cell(&view, centre - egui::vec2(0.0, 80.0), rect, size, &stage)
            .expect("a cell above");
        assert!(above.1 > 20 && above.0 == 10, "{above:?}");
        // A camera looking at the sky picks nothing.
        let sky = View {
            forward: Vec3::new(0.0, 1.0, 0.0),
            up: Vec3::new(0.0, 0.0, 1.0),
            ..view
        };
        assert_eq!(ground_cell(&sky, centre, rect, size, &stage), None);
    }

    #[test]
    fn a_long_line_wraps_and_its_band_grows_with_it() {
        let long = "Rohen: ".to_string() + &"word ".repeat(60);
        let wrapped = wrap(&long, 76);
        assert!(wrapped.lines().count() >= 4, "{wrapped}");
        assert!(wrapped.lines().all(|line| line.chars().count() <= 76));
        // Two lines take more room than one and the band never covers more than half the picture.
        let one = subtitle_band_height("Rohen: short", 360.0);
        let many = subtitle_band_height(&wrapped, 360.0);
        assert!(many > one, "{one} -> {many}");
        assert_eq!(subtitle_band_height(&wrapped, 40.0), 20.0);
    }

    #[test]
    fn a_line_is_up_from_its_step_until_the_next_one() {
        let stage = stage();
        assert!(stage.line_at(1.0).is_none());
        assert_eq!(
            stage.line_at(2.0).map(|line| line.text.as_str()),
            Some("Willkommen")
        );
        assert_eq!(
            stage.line_at(2.9).map(|line| line.text.as_str()),
            Some("Willkommen")
        );
        assert_eq!(
            stage.line_at(3.0).map(|line| line.text.as_str()),
            Some("Danke")
        );
        assert!(stage.line_at(3.1).is_some());
        assert!(stage.line_at(60.0).is_none());
    }

    #[test]
    fn the_running_program_and_its_clock_follow_the_steps() {
        let stage = stage();
        assert!(stage.cue_at(1.9).is_none());
        let (cue, clock) = stage.cue_at(5.5).expect("the program runs");
        assert_eq!(cue.name, "CamA");
        assert!((clock - 3.5).abs() < 1e-9);
    }

    /// Before the first program starts the picture is that program's first frame, not black: an
    /// opened scene shows something at the playhead's 0 s even though its camera starts at 2 s
    /// (UX-21). Once it runs, the clock is the program's own.
    #[test]
    fn a_scene_opens_on_its_first_camera_frame() {
        let stage = stage();
        let (cue, clock) = stage.cue_for_frame(0.0).expect("the first frame");
        assert_eq!(cue.name, "CamA");
        assert!(clock.abs() < 1e-9, "the frame is the program's own start");
        let (cue, clock) = stage.cue_for_frame(1.9).expect("still the first frame");
        assert_eq!(cue.name, "CamA");
        assert!(clock.abs() < 1e-9);
        let (cue, clock) = stage.cue_for_frame(5.5).expect("the running program");
        assert_eq!(cue.name, "CamA");
        assert!((clock - 3.5).abs() < 1e-9);
        let none = Stage {
            cues: Vec::new(),
            ..Stage::default()
        };
        assert!(none.cue_for_frame(0.0).is_none(), "a scene with no program");
    }

    #[test]
    fn the_step_index_is_the_last_key_at_or_before_the_playhead() {
        let stage = stage();
        assert_eq!(stage.step_index(2.5), Some(1));
        assert_eq!(stage.step_index(3.0), Some(2));
        assert_eq!(stage.step_index(0.0), Some(0));
    }

    #[test]
    fn the_program_windows_and_files_are_read_from_its_own_calls() {
        let text = "Camera:ScriptReset()\nCamera:ScriptAddSpline(0,12.5,1,\"script\\\\p63\\\\a.lua\")\nCamera:ScriptAddSpline(12.5,30,1,\"script\\\\p63\\\\b.lua\")";
        assert_eq!(flight_windows(text), vec![(0.0, 12.5), (12.5, 30.0)]);
        assert_eq!(
            flight_files(text),
            vec![
                "script\\\\p63\\\\a.lua".to_string(),
                "script\\\\p63\\\\b.lua".to_string()
            ]
        );
    }

    #[test]
    fn the_wrap_breaks_at_a_word_boundary() {
        assert_eq!(wrap("a b c", 3), "a b\nc");
        assert_eq!(wrap("short", 40), "short");
    }

    #[test]
    fn a_view_is_built_from_an_eye_and_a_forward() {
        let view = view_from(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 1.0, 0.0)).expect("a view");
        assert!((view.forward.y - 1.0).abs() < 1e-6);
        assert!(view.right.x > 0.99);
        assert!((view.up.z - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_point_on_the_picture_plane_comes_back_as_a_world_point() {
        let view = view_from(Vec3::new(0.0, 0.0, 10.0), Vec3::new(0.0, 0.0, -1.0)).expect("a view");
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 100.0));
        let point = point_on_plane(&view, rect.center(), rect, (200, 100), 0.0).expect("a hit");
        assert!(point[0].abs() < 1e-3 && point[1].abs() < 1e-3);
        assert!(point[2].abs() < 1e-3);
    }

    /// The install and its script tree, or `None` when the corpus is absent.
    fn corpus() -> Option<(PathBuf, PathBuf)> {
        let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?;
        let install = PathBuf::from(install);
        let lua_root = crate::cinematic::parse::lua_root(&install);
        Some((install, lua_root))
    }

    /// The Greyfell opening's first camera program (its text and the player that runs it).
    fn opening_player(lua_root: &Path) -> Option<(PlayerState, String)> {
        let bytes = std::fs::read(lua_root.join("script/p63/n0_CutsceneTheBeginning.lua")).ok()?;
        let programs = crate::cinematic::parse::programs(&bytes);
        let program = programs
            .values()
            .find(|program| !program.flights.is_empty() && !program.text.is_empty())?;
        let mut player = PlayerState::new();
        player.set_auto_map(false);
        player.paths = Paths {
            install: String::new(),
            lua_root: lua_root.to_path_buf(),
            mod_dir: None,
        };
        player.stage = Stage {
            name: "The Beginning".to_string(),
            seconds: 130.0,
            cues: vec![Cue {
                start: 0.0,
                name: program.name.clone(),
                text: program.text.clone(),
                window: program.duration(),
            }],
            ..Stage::default()
        };
        Some((player, program.text.clone()))
    }

    /// A backward seek rebuilds the camera and lands on the view the engine's own straight
    /// stepping gives: the eye is the same and the forward is the same to the last bit.
    #[test]
    fn a_backward_seek_shows_the_engine_s_own_view() {
        let Some((_, lua_root)) = corpus() else {
            println!("skip: the corpus is absent");
            return;
        };
        let Some((mut player, text)) = opening_player(&lua_root) else {
            println!("skip: the opening's first program is absent");
            return;
        };
        let forward = player.camera_at(6.5).expect("the flight has a view");
        assert_eq!(
            player.camera_at(3.2).expect("a backward seek").eye,
            straight_view(&text, &lua_root, 3.2)
                .expect("the engine's view")
                .eye
        );
        let back = player.camera_at(3.2).expect("a backward seek");
        let engine = straight_view(&text, &lua_root, 3.2).expect("the engine's view");
        assert!((back.eye - engine.eye).length() < 1e-4);
        assert!((back.forward - engine.forward).length() < 1e-4);
        // And forward again, the same way.
        let again = player.camera_at(9.0).expect("a forward seek");
        let engine = straight_view(&text, &lua_root, 9.0).expect("the engine's view");
        assert!((again.eye - engine.eye).length() < 1e-4);
        let _ = forward;
    }

    /// The engine's own view at `clock`: a fresh camera run from the program and advanced once.
    fn straight_view(text: &str, lua_root: &Path, clock: f64) -> Option<View> {
        let mut camera = CutsceneCamera::new();
        camera.run_program(text, &|path| {
            let found = spline::resolve(lua_root, path)?;
            let bytes = std::fs::read(found).ok()?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        });
        camera.advance_to(clock, &|_| None);
        let (eye, forward) = camera.view()?;
        view_from(eye, forward)
    }

    /// A point added from a view is a spline point with that eye and a look ahead; the edit
    /// applies to the shipped file's bytes and reads back.
    #[test]
    fn a_point_inserted_from_a_view_reads_back() {
        let Some((_, lua_root)) = corpus() else {
            println!("skip: the corpus is absent");
            return;
        };
        let reference = "script\\p63\\n0_CameraTheBeginningI.lua";
        let Some(path) = spline::resolve(&lua_root, reference) else {
            println!("skip: the opening's first spline is absent");
            return;
        };
        let bytes = std::fs::read(&path).expect("the spline file");
        let model = spline::parse(&bytes).expect("the spline parses");
        let mut player = PlayerState::new();
        player.spline = Some(model.clone());
        player.spline_reference = Some(reference.to_string());
        let view =
            view_from(Vec3::new(30.0, 40.0, 12.0), Vec3::new(0.0, 1.0, -0.2)).expect("a view");
        let aim = [
            30.0 + f64::from(view.forward.x) * LOOK_DISTANCE,
            40.0 + f64::from(view.forward.y) * LOOK_DISTANCE,
            12.0 + f64::from(view.forward.z) * LOOK_DISTANCE,
        ];
        player.view = Some(view);
        player.stage = Stage {
            cues: vec![Cue {
                start: 0.0,
                name: "CamA".to_string(),
                text:
                    "Camera:ScriptAddSpline(0,30,1,\"script\\\\p63\\\\n0_CameraTheBeginningI.lua\")"
                        .to_string(),
                window: 30.0,
            }],
            ..Stage::default()
        };
        player.time = 4.0;
        let Some(Action::WriteSpline { reference, edit }) = add_point(&mut player) else {
            panic!("the view inserts a point");
        };
        assert_eq!(reference, "script\\p63\\n0_CameraTheBeginningI.lua");
        let before = model.points.len();
        let written = spline::apply(&bytes, &edit).expect("the edit applies");
        let after = spline::parse(&written).expect("the written file parses");
        assert_eq!(after.points.len(), before + 1);
        // The inserted point is the view's eye and its look is LOOK_DISTANCE ahead.
        let inserted = after
            .points
            .iter()
            .find(|point| {
                point
                    .position
                    .is_some_and(|p| (p[2] - 12.0).abs() < 1e-6 && (p[0] - 30.0).abs() < 1e-6)
            })
            .expect("the inserted point is in the file");
        assert!((inserted.time.unwrap_or(-1.0) - 4.0).abs() < 1e-6);
        match inserted.look {
            Some(spline::Look::Position(look)) => {
                assert!((look[0] - aim[0]).abs() < 1e-3, "{look:?} against {aim:?}");
                assert!((look[1] - aim[1]).abs() < 1e-3, "{look:?} against {aim:?}");
                assert!((look[2] - aim[2]).abs() < 1e-3, "{look:?} against {aim:?}");
            }
            other => panic!("the inserted point looks at a position, got {other:?}"),
        }
    }

    /// EDAUD-28: the free-fly steering ignores W/A/S/D and the arrows while a text field has the
    /// keyboard; without a focused field the same held key moves the camera.
    #[test]
    fn free_fly_keys_wait_for_a_focused_field() {
        let ctx = egui::Context::default();
        let mut player = PlayerState::new();
        player.enter_free_fly();
        let start = player.free_fly.eye;
        let id = egui::Id::unique("free-fly-field-probe");
        let mut text = String::new();
        let screen = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        ));
        let mut first = ctx.run_pass(
            egui::RawInput {
                screen_rect: screen,
                ..egui::RawInput::default()
            },
            |ctx| {
                ctx.root_ui(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut text).id(id));
                    ui.memory_mut(|memory| memory.request_focus(id));
                });
            },
        );
        first.textures_delta.clear();
        let held_w = || egui::RawInput {
            screen_rect: screen,
            events: vec![egui::Event::Key {
                key: egui::Key::W,
                physical_key: Some(egui::Key::W),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_pass(held_w(), |ctx| {
            ctx.root_ui(|ui| {
                ui.add(egui::TextEdit::singleline(&mut text).id(id));
                free_fly_controls(ui, &mut player);
            });
        });
        output.textures_delta.clear();
        assert_eq!(
            player.free_fly.eye, start,
            "typing in a field must not fly the camera"
        );

        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(held_w(), |ctx| {
            ctx.root_ui(|ui| free_fly_controls(ui, &mut player));
        });
        output.textures_delta.clear();
        assert_ne!(
            player.free_fly.eye, start,
            "with no field focused the camera flies"
        );
    }

    /// The cutscene's platform resolves to its map file under the install or the corpus.
    #[test]
    fn the_cutscene_s_platform_names_its_map() {
        let Some((install, lua_root)) = corpus() else {
            println!("skip: the corpus is absent");
            return;
        };
        let mut player = PlayerState::new();
        player.paths = Paths {
            install: install.display().to_string(),
            lua_root,
            mod_dir: None,
        };
        let found = player.resolve_map_for_platform(63);
        assert!(
            found.is_some(),
            "Greyfell's map (platform 63) is under the install or the corpus"
        );
        if let Some(path) = found {
            assert!(path
                .to_string_lossy()
                .to_lowercase()
                .contains("000_greyfell"));
        }
    }
}
