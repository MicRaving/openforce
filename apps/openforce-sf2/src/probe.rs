// SPDX-License-Identifier: GPL-3.0-or-later
//! What a scripted run reads of the game: one plain snapshot ([`crate::app::Sf2Game::probe`]).
//!
//! The scenario paths of the design map to these fields: `phase`, `map`, `tick`, `errors`,
//! `avatar.{x,z,moved,job}`, `world.{figures,entities}`,
//! `render.{figures_drawn,figures_failed,boxes,things_drawn,trees_drawn,water_regions,frames}`,
//! `script.{build_failures,fired,fired_distinct,unknown_classes,unmodelled,cutscene,lines,choices,
//! last_line}`, `cutscene.{bars,hud,speaker,text}` and `camera.{x,z,yaw,distance,step,third}`.

/// The phase of a running game. The map is loaded before the window opens, so a game that exists is
/// in game.
pub const IN_GAME: &str = "InGame";

/// The avatar figure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AvatarProbe {
    /// Its SF2 position along `x` and `z`.
    pub x: f32,
    /// See `x`.
    pub z: f32,
    /// The kind of the job it runs (`Idle`, `Goto`, ...).
    pub job: String,
    /// Distance from where it stood at the last walk order of the player; before any, from where
    /// it stood when the map was entered.
    pub moved: f32,
}

/// The camera.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CameraProbe {
    /// The target along SF2 `x` and `z`.
    pub x: f32,
    /// See `x`.
    pub z: f32,
    /// Radians.
    pub yaw: f32,
    /// World units.
    pub distance: f32,
    /// The zoom step.
    pub step: usize,
    /// Whether the camera is the third-person one.
    pub third: bool,
    /// The picture camera's eye, in SF2 `(x, height, z)` units: the take's, the still camera's,
    /// or the player's rig when neither draws (`SF2-CUT-CAMERA`).
    pub eye: [f32; 3],
    /// The picture camera's look-at point, in the same units.
    pub look: [f32; 3],
    /// The picture camera's vertical field of view, degrees (a take's own; a still camera keeps
    /// the client's).
    pub fov: f32,
    /// The active take's file name, empty when no take draws (`SF2-CUT-TRACK`).
    pub take: String,
    /// Whether a take or a still camera draws instead of the player's rig (`SF2-CUT-HANDOVER`).
    pub cutscene: bool,
    /// Whether the picture comes from `CameraSet`'s still camera rather than a take.
    pub still: bool,
}

/// One snapshot of the game.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Probe {
    /// [`IN_GAME`].
    pub phase: String,
    /// The map's path as the campaign names it.
    pub map: String,
    /// The world's tick.
    pub tick: u64,
    /// Whether the player paused.
    pub paused: bool,
    /// Errors since the start: travel, save, load and stage failures.
    pub errors: usize,
    /// Living figures of the world.
    pub world_figures: usize,
    /// All entities of the world.
    pub world_entities: usize,
    /// Figures drawn as figures.
    pub render_figures_drawn: usize,
    /// Figures drawn as boxes because they could not be drawn.
    pub render_figures_failed: usize,
    /// Objects and buildings drawn as stand-in boxes.
    pub render_boxes: usize,
    /// Objects and buildings drawn with their own models.
    pub render_things_drawn: usize,
    /// Trees drawn this frame (`StageCounts::trees_drawn`, `SF2-RENDER-TREE-STAGE`).
    pub render_trees_drawn: usize,
    /// Water bodies in the scene.
    pub render_water_regions: usize,
    /// Frames the app produced.
    pub render_frames: u64,
    /// Scripts that failed to build on the current map.
    pub script_build_failures: usize,
    /// Transitions fired since the start (a travel step's own are not counted).
    pub script_fired: u64,
    /// Distinct transitions fired on the current map.
    pub script_fired_distinct: usize,
    /// Script classes no table knows.
    pub script_unknown_classes: usize,
    /// Distinct calls the world did not model.
    pub script_unmodelled: usize,
    /// Whether a cutscene runs.
    pub script_cutscene: bool,
    /// Script lines since the start.
    pub script_lines: u64,
    /// Choices offered and not yet answered.
    pub script_choices: usize,
    /// The newest script line as shown.
    pub script_last_line: String,
    /// Whether a cutscene's letterbox is drawn (`SF2-CUT-LETTERBOX`): true while a scene runs.
    pub cutscene_bars: bool,
    /// Whether the status/notice overlay is drawn: false while a scene's letterbox draws.
    pub cutscene_hud: bool,
    /// The speaker on the cutscene's subtitle, empty when no line is showing.
    pub cutscene_speaker: String,
    /// The cutscene's subtitle text, empty when no line is showing.
    pub cutscene_text: String,
    /// The avatar, when the world has one.
    pub avatar: Option<AvatarProbe>,
    /// The camera.
    pub camera: CameraProbe,
}
