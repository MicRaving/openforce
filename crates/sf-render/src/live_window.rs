// SPDX-License-Identifier: GPL-3.0-or-later
//! The real-time window: a `winit` event loop that redraws continuously and hands input to a
//! [`LiveApp`], which owns the simulation and the camera.
//!
//! The renderer reads and never decides: each frame the app returns the camera and the node
//! transforms to draw, and this module uploads them and presents. The fixed-tick loop
//! (`docs/PLAN.md` B.5) lives in the app, not here, so the renderer stays a reader of the world.

use crate::camera::Camera;
use crate::error::{err, ErrorKind, R};
use crate::gpu::{
    choose_surface, Frame, GpuContext, GpuRenderer, HdrEncoding, HdrLevels, HdrOutput, HdrPresent,
    SharedTexture,
};
use crate::math::Mat4;
use crate::math::Vec3;
use crate::scene::Scene;
use crate::ui_window::{HudLayer, MarksLayer, MenuLayer, UiPresenter};
use crate::window::WindowOptions;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

/// How the window sits on the desktop (the settings' window mode row, r70).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    Windowed,
    /// Borderless over the current monitor.
    Borderless,
    /// Fullscreen: the same borderless cover (an exclusive video mode would change the desktop).
    Fullscreen,
}

/// What the settings ask of the window: its mode, its size when windowed, and vsync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowRequest {
    pub mode: WindowMode,
    pub size: (u32, u32),
    pub vsync: bool,
}

/// A scenario's `handover` step (`docs/TESTING.md`): from here on the window is the player's.
/// The injected-run rules (no focus, the operating system's events dropped, no pointer grab), the
/// pinned water, cloud and wind clock and the uncapped present mode stop applying.
static HANDED_OVER: AtomicBool = AtomicBool::new(false);
/// The host's one-off work for a hand-over (focus the window, vsync) is still due.
static HANDOVER_DUE: AtomicBool = AtomicBool::new(false);

/// Give the open window to the player (a scenario's `handover`); one way for the process.
pub fn hand_over_to_player() {
    HANDED_OVER.store(true, Ordering::Relaxed);
    HANDOVER_DUE.store(true, Ordering::Relaxed);
}

/// Whether [`hand_over_to_player`] ran.
fn handed_over() -> bool {
    HANDED_OVER.load(Ordering::Relaxed)
}

/// The settings' latest request and the one the window last carried out. A test harness window
/// (`OPENFORCE_WINDOW_PHYSICAL`) or an injected run keeps the size and mode it asked for: the
/// request is not stored there.
static WINDOW_REQUEST: std::sync::Mutex<(Option<WindowRequest>, Option<WindowRequest>)> =
    std::sync::Mutex::new((None, None));

/// Ask the window for a mode, size and vsync: the open window changes at once (the next frame),
/// a window not yet open starts so ([`window_request`]).
pub fn request_window(request: WindowRequest) {
    if window_physical() || inject_only() {
        return;
    }
    if let Ok(mut slot) = WINDOW_REQUEST.lock() {
        slot.0 = Some(request);
    }
}

/// The size a scenario's `window` step asks its own window for, until the window took it.
static HARNESS_SIZE: std::sync::Mutex<Option<(u32, u32)>> = std::sync::Mutex::new(None);

/// Give the test harness's window another size while it is open, in device pixels: what
/// [`request_window`] refuses there.
pub fn resize_harness_window(width: u32, height: u32) {
    if let Ok(mut slot) = HARNESS_SIZE.lock() {
        *slot = Some((width.max(1), height.max(1)));
    }
}

/// The request the window opens with, if the settings made one.
pub fn window_request() -> Option<WindowRequest> {
    WINDOW_REQUEST.lock().ok().and_then(|slot| slot.0)
}

/// A request the window has not carried out yet (and marks it carried out).
fn take_window_request() -> Option<WindowRequest> {
    let mut slot = WINDOW_REQUEST.lock().ok()?;
    let wanted = slot.0?;
    if slot.1 == Some(wanted) {
        return None;
    }
    slot.1 = Some(wanted);
    Some(wanted)
}

/// The window is open with what the settings asked so far: only later requests change it.
fn window_opened() {
    if let Ok(mut slot) = WINDOW_REQUEST.lock() {
        slot.1 = slot.0;
    }
}

/// The HDR setting this process presents with (`Graphic.Hdr`, RENDER-02, hdr-r51). The window
/// is configured once, when it opens, so the game sets this before [`run_live`].
static HDR_SETTING: std::sync::Mutex<Option<HdrOutput>> = std::sync::Mutex::new(None);

/// Ask the window for an HDR surface: off, auto (only where the surface offers an HDR colour
/// space, the default) or on.
pub fn set_hdr(setting: HdrOutput) {
    if let Ok(mut slot) = HDR_SETTING.lock() {
        *slot = Some(setting);
    }
}

/// The HDR setting the window opens with: `OPENFORCE_HDR` (`off`, `auto`, `on`) first, so a
/// review run or a scenario can ask for one without touching the player's settings file, then
/// the game's `Graphic.Hdr` (via [`set_hdr`]), else auto.
pub fn hdr_setting() -> HdrOutput {
    if let Some(setting) = std::env::var("OPENFORCE_HDR")
        .ok()
        .and_then(|text| HdrOutput::parse(&text))
    {
        return setting;
    }
    HDR_SETTING
        .lock()
        .ok()
        .and_then(|slot| *slot)
        .unwrap_or_default()
}

// Per thread, not per process: the frame loop sets and reads it on one thread, and the app's
// tests (one thread each, run in parallel) set it to 1, 100 or 200 and back to 0 - a shared
// static let one test's clock change another's tick count (the skerg toggle test's flake).
thread_local! {
    /// The fixed frame clock of a scenario run (`docs/TESTING.md`): the sim advances exactly this
    /// many ticks per presented frame instead of following the wall clock. `0` is the real clock.
    ///
    /// It is the harness's clock, not a game rule: nothing changes for a played session, and the
    /// fixed run executes the same ticks the real-time frame loop would. The app reads it in its
    /// fixed-step loop (`play::Game::frame`), the scenario driver sets it before each frame.
    static FRAME_TICK_BUDGET: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Run the sim at exactly `ticks` per presented frame; `0` restores the wall clock.
pub fn set_frame_tick_budget(ticks: u32) {
    FRAME_TICK_BUDGET.with(|b| b.set(ticks));
}

/// The ticks every presented frame runs of the fixed clock; `0` when real time drives the sim.
pub fn frame_tick_budget() -> u32 {
    FRAME_TICK_BUDGET.with(std::cell::Cell::get)
}

/// Whether the window host asks for the figure poses late (ours, perf2-r39): the app leaves the
/// poses of the figures out of [`LiveFrame::mesh_updates`] and hands over, through
/// [`LiveApp::late_mesh_updates`], only those of the nodes the renderer will draw this frame
/// ([`GpuRenderer::drawn_figure_nodes`]). Set by [`run_live`]; any other drawing path keeps every pose
/// in the frame.
/// Whether the last save screenshot was read from the bare scene, before the UI layers (a probe
/// for the scenarios: `saveload.scene_only`).
static THUMB_BEFORE_UI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// See [`THUMB_BEFORE_UI`].
pub fn thumbnail_before_ui() -> bool {
    THUMB_BEFORE_UI.load(std::sync::atomic::Ordering::Relaxed)
}

static LATE_POSES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Ask the app for the figure poses late (see [`late_poses`]).
pub fn set_late_poses(on: bool) {
    LATE_POSES.store(on, Ordering::Relaxed);
}

/// Whether the drawing path asks for the figure poses late, once it knows which nodes it draws.
pub fn late_poses() -> bool {
    LATE_POSES.load(Ordering::Relaxed)
}

/// The keys the live view reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LiveKey {
    Up,
    Down,
    Left,
    Right,
    W,
    A,
    S,
    D,
    Q,
    E,
    I,
    PageUp,
    PageDown,
    Escape,
    Space,
    F5,
    F9,
    F10,
    Enter,
    Backspace,
    /// A digit key of the top row, 0..=9 (the control groups use 1..=6).
    Digit(u8),
    /// Either shift key (a modifier: toggles in the selection).
    Shift,
    /// Either control key.
    Ctrl,
    /// The Insert key (the developer menu opens on Ctrl+Insert).
    Insert,
    /// Either Alt key (a modifier: the patrol marks and the debug tooltips).
    Alt,
    /// The Tab key (the strongest enemy is cycled with it).
    Tab,
    Home,
    End,
    Delete,
    /// The Pause key.
    Pause,
    /// The letter keys the in-game shortcuts read that the movement set above does not carry.
    B,
    C,
    F,
    G,
    H,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    R,
    T,
    U,
    V,
    X,
    Y,
    Z,
    /// The function keys the in-game shortcuts read (F5, F9 and F10 are above).
    F1,
    F2,
    F3,
    F4,
    F6,
    F7,
    F8,
    F11,
    F12,
    /// A digit of the numeric keypad, 0..=9 (the group keys' numpad aliases).
    Numpad(u8),
    /// The keypad's plus, minus and star (the game-speed keys, ours).
    NumpadPlus,
    NumpadMinus,
    NumpadStar,
}

/// The mouse buttons the live view reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveButton {
    Left,
    Middle,
    Right,
}

/// One input event, in physical window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LiveEvent {
    Key {
        key: LiveKey,
        pressed: bool,
    },
    /// Wheel travel in notches; positive is away from the user.
    Wheel(f32),
    Cursor {
        x: f32,
        y: f32,
    },
    /// The mouse's raw travel in device counts (the engine reads DirectInput's relative axes,
    /// INPUT-01-24). Sent only while the host holds the pointer ([`PointerLock`]): the pointer
    /// itself cannot move then, so no `Cursor` event reports the travel.
    Motion {
        dx: f32,
        dy: f32,
    },
    CursorLeft,
    Button {
        button: LiveButton,
        pressed: bool,
    },
    Focus(bool),
    /// A character typed (text entry: the name field). Sent for printable text only, on key
    /// press and repeat.
    Text(char),
}

/// How the host holds the real pointer (INPUT-01-24). The engine clips the pointer to a single
/// pixel while a camera drag runs (`ClipCursor`, 0x00912BC0, called by the scroll tool's press
/// 0x00A35AA0 for the right and the middle button): the cursor stays where it is and the view
/// follows the raw mouse travel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerLock {
    /// The pointer moves freely.
    #[default]
    Free,
    /// Held where it is now; the travel arrives as [`LiveEvent::Motion`].
    Pin,
    /// Moved to the window centre first, then held there (the middle button and the right+left
    /// look, 0x00A35AA0 / 0x00912D70).
    Centre,
}

/// A picture the window shows as its own mouse pointer: the operating system draws and moves it,
/// so it never trails the hand the way a picture composed into the frame does (the owner's I8).
#[derive(Clone, Debug)]
pub struct CursorImage {
    /// Identifies the picture: the host builds the system cursor once per key.
    pub key: u64,
    pub width: u16,
    pub height: u16,
    /// The pixel that clicks, inside the picture.
    pub hotspot: (u16, u16),
    /// Straight-alpha RGBA rows from the top.
    pub rgba: Arc<Vec<u8>>,
}

/// Whether the pointer is the window's own cursor (true) or a picture the app composes into its
/// frame (false). A scenario run injects its input and its captures are read back from the
/// swap chain, which holds no system cursor, so it draws the cursor itself; so does a session
/// started with `OPENFORCE_SOFTWARE_CURSOR`. `OPENFORCE_HARDWARE_CURSOR` forces the system cursor
/// even for an injected run (a check that the shipped pictures build as system cursors).
pub fn hardware_cursor() -> bool {
    static FORCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static SOFTWARE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FORCED.get_or_init(|| std::env::var_os("OPENFORCE_HARDWARE_CURSOR").is_some())
        || (!inject_only()
            && !*SOFTWARE.get_or_init(|| std::env::var_os("OPENFORCE_SOFTWARE_CURSOR").is_some()))
}

/// A finished window capture: where it went and its size, or why it failed.
type CaptureDone = (std::path::PathBuf, Result<(u32, u32), String>);

/// What a 2-D frame's draw found: a capture, when one was asked for, and a save screenshot.
type CaptureReport = (Option<CaptureDone>, Option<Vec<u8>>);

/// What to draw this frame.
#[derive(Clone, Debug)]
pub struct LiveFrame {
    pub camera: Camera,
    /// One transform per scene node.
    pub transforms: Vec<Mat4>,
    /// Re-posed figure meshes to upload before drawing.
    pub mesh_updates: Vec<crate::live::MeshUpdate>,
    /// A new window title, when it changed.
    pub title: Option<String>,
    /// A finished window-sized image (a menu, a loading screen) shown instead of the 3D scene.
    /// The image is stretched over the whole surface, so the app sizes it to the viewport.
    pub overlay: Option<std::sync::Arc<Frame>>,
    /// A rectangle of the `overlay` image drawn afresh every frame (the 3-D hero of the creation
    /// screens): the image itself stays the shared picture, and the window writes only this
    /// rectangle over it. Ignored without an `overlay`.
    pub image_patch: Option<ImagePatch>,
    /// A HUD laid **over** the drawn 3D scene: a surface-sized frame with premultiplied alpha
    /// (transparent where the world shows), shared and revised in place so that only the
    /// rectangles that changed are uploaded. Ignored when `overlay` is set.
    pub hud: Option<HudLayer>,
    /// The rings and bars of the figures, laid over the 3D scene and under the HUD. Over an
    /// `overlay` image they are drawn on top of that image (the between-maps loading screen's
    /// destination name and bar); the HUD stays ignored then.
    pub marks: Option<MarksLayer>,
    /// A picture laid over everything else, the HUD included (the developer menu). Ignored when
    /// `overlay` is set.
    pub top: Option<MarksLayer>,
    /// The in-game menu: a HUD-sized picture of the dialog over the HUD, and the veil under it
    /// (menuperf2-r59). The HUD picture is drawn dimmed while it is set.
    pub menu: Option<MenuLayer>,
    /// How the host holds the real pointer this frame (a camera drag, INPUT-01-24).
    pub pointer_lock: PointerLock,
    /// The picture of the window's own pointer ([`hardware_cursor`]); `None` leaves the arrow.
    pub cursor: Option<Arc<CursorImage>>,
    /// Whether the app composes its own cursor into the frame: the system pointer hides.
    pub target_cursor: bool,
    /// The game clock as a fraction of the day since midnight (`0..1`): the sun, the light, the
    /// fog and the sky follow it (RENDER-01-05). `None` keeps the light the scene was built with.
    pub day_fraction: Option<f32>,
    /// The camera's distance to what it looks at (the standard camera's zoom distance): the fog
    /// curve begins that far beyond it (RENDER-01-10). `None`: the camera's target distance.
    pub fog_shift: Option<f32>,
    /// The half width of the original's shadow box for this frame's camera mode
    /// (`gpu::standard_shadow_half`, `gpu::THIRD_PERSON_SHADOW_HALF`): the ground's shadow edge
    /// is as wide as the original's map of that box draws it (RENDER-01-70). `None`: the camera's
    /// target distance plus the standard margin.
    pub shadow_half: Option<f32>,
    /// The standard camera's zoom distance, for our own shadow box: its centre lies this far
    /// along the view and its width follows it (`gpu::sun_box_half_width`; RENDER-01-81).
    /// `None` (third person, directed and pinned views): the camera's target distance.
    pub shadow_focus: Option<f32>,
    /// The visual effects to draw over the scene this frame (EFFECT-01-11); `None` draws none.
    pub effects: Option<crate::effects::EffectBatch>,
    /// Scene nodes an effect fades or tints, `(node, value)` with the value made by `effects::pack_fade_tint` (EFFECT-01-10).
    pub fades: Vec<(usize, f32)>,
    /// The figures' own shades, `(node, word)` ([`crate::live::LiveScene::node_looks`]).
    pub looks: Vec<(usize, u16)>,
    /// Water splashes to start this frame, `(position in renderer space, strength)`
    /// (RENDER-01-15, [`crate::GpuRenderer::splash`]).
    pub splashes: Vec<(Vec3, f32)>,
    /// The ground traces of this frame (TRACES-01, ours); `None` leaves the ones that stand.
    pub ground_marks: Option<crate::ground_marks::MarkFrame>,
    /// The sea's look this frame (ours, RENDER-01-26: the wild-sea study). `None` keeps the
    /// renderer's current look, so a normal game and most captures use the calm water.
    pub sea: Option<(crate::fluid::SeaLook, f32)>,
    /// The clock the water and the clouds move by, seconds (a scenario's `clock` step); `None`
    /// follows `OPENFORCE_CLOCK`, else the wall clock.
    pub clock: Option<f32>,
    /// The weather to force this frame (RENDER-03, ours; a scenario's `weather` step or the
    /// run's own rule). `None` lets the map's machine run; the kind's hold rides
    /// [`LiveFrame::weather_hold`].
    pub weather: Option<crate::weather::WeatherKind>,
    /// The hold the forced kind plays for, sim seconds (`0` = for the run).
    pub weather_hold: f32,
    /// The transition of the forced kind (`0x00879330`'s third argument, RENDER-03): below 1
    /// snaps to it, anything else blends over the ramp; `None` blends.
    pub weather_transition: Option<f32>,
    /// The game's sim tick: the weather machine's own clock (its picks and the snow cover
    /// (RENDER-03-10, ours). 0 before the game runs.
    pub tick: u64,
    /// A scenario's clock for the cloth solver, seconds (`None`: the wall clock of the game's
    /// frames). It rides with the frame: the render half may draw a frame later or skip one, and
    /// a clock read from a shared cell then gave the solver another count of steps each run
    /// (nondet28; [`crate::cloth::set_scenario_clock`]).
    pub cloth_clock: Option<f64>,
    /// The tick this game's clock began at (`None`: unknown), and whether this game drew a frame
    /// before: the weather machine of a renderer's first frame starts at the origin
    /// ([`crate::GpuRenderer::set_weather_origin`]), and the ticks a game ran between two of
    /// its drawn frames (a fast-forward) are integrated, however many (nondet28).
    pub weather_origin: Option<(u64, bool)>,
    /// Whether precipitation draws at all (the video setting's "weather effects" row,
    /// RENDER-03-11). `None` keeps the renderer's last; the setting reads each time the game
    /// applies its settings.
    pub precipitation: Option<bool>,
    /// The sim's weather scheduler this frame (RENDER-03-19, chunk `0x2B`): its slot and the
    /// ramp share of its last roll. The render director follows it instead of its own picks
    /// (RENDER-03-19's seam); `None` leaves the machine's own rule.
    pub sim_weather: Option<(u8, f32)>,
    /// The scene nodes whose faint silhouette draws through obscuring objects (ours, UI-01,
    /// the shine-through setting); empty is today's look.
    pub silhouette: Vec<(usize, u8)>,
    /// The player's game speed (ours, CORE-01-15): the rate the wall-clock motion runs at
    /// and the seconds it has built up ahead of the wall clock. `(1.0, 0.0)` is the plain game.
    pub pace: (f32, f64),
}

/// A rectangle of pixels laid over a shown image (see [`LiveFrame::image_patch`]): `frame` is
/// the finished picture of the rectangle at `(x, y)` (the image's pixels under it blended in),
/// so writing it is the same as having drawn it into the image.
#[derive(Clone, Debug)]
pub struct ImagePatch {
    pub x: u32,
    pub y: u32,
    pub frame: Frame,
}

impl LiveFrame {
    /// This frame, to be drawn again later (a window's frozen background, a travel): without what
    /// happens once, the new ground traces and the splashes. Each further drawing would lay the
    /// same marks and start the same splashes again.
    pub fn kept(&self) -> Self {
        let mut kept = self.clone();
        kept.ground_marks = None;
        kept.splashes.clear();
        kept
    }

    /// A frame that shows only `image`: no 3D scene is drawn.
    pub fn image(image: impl Into<std::sync::Arc<Frame>>) -> Self {
        Self {
            camera: Camera::look_at(Vec3::new(0.0, 0.0, -1.0), Vec3::ZERO, Vec3::Y),
            transforms: Vec::new(),
            mesh_updates: Vec::new(),
            title: None,
            overlay: Some(image.into()),
            image_patch: None,
            hud: None,
            marks: None,
            top: None,
            menu: None,
            pointer_lock: PointerLock::Free,
            cursor: None,
            target_cursor: false,
            day_fraction: None,
            fog_shift: None,
            shadow_half: None,
            shadow_focus: None,
            effects: None,
            fades: Vec::new(),
            looks: Vec::new(),
            splashes: Vec::new(),
            ground_marks: None,
            sea: None,
            clock: None,
            weather: None,
            weather_hold: 0.0,
            weather_transition: None,
            tick: 0,
            cloth_clock: None,
            weather_origin: None,
            precipitation: None,
            sim_weather: None,
            silhouette: Vec::new(),
            pace: (1.0, 0.0),
        }
    }
}

/// The fog of war veil of the app's frames (FOG-01). Every [`LiveApp`] answers it: there is no
/// default, so no app can silently draw without its veil.
pub trait VeilSource {
    /// The veil of the frame [`LiveApp::frame`] just made, asked once per frame. It travels to
    /// the render half with that frame: the app is on its next step while the frame draws.
    fn fog_veil(&mut self) -> crate::fogveil::VeilState;
}

/// The game side of the live window.
pub trait LiveApp: VeilSource {
    /// An input event; `viewport` is the surface size in pixels.
    fn event(&mut self, event: LiveEvent, viewport: (u32, u32));
    /// Advance to now (simulate, move the camera) and say what to draw.
    fn frame(&mut self, viewport: (u32, u32)) -> LiveFrame;
    /// Whether the app wants the window closed.
    fn wants_exit(&self) -> bool;
    /// A new scene to draw from now on (the renderer is rebuilt for it), polled once a frame.
    fn take_scene(&mut self) -> Option<Scene> {
        None
    }
    /// The effect meshes and layers to attach to the renderer (EFFECT-01-11), polled once a
    /// frame; a new one (another `Arc`) is attached in place of the old.
    fn effect_art(&mut self) -> Option<Arc<crate::effects::EffectArt>> {
        None
    }
    /// A PNG path to write the next presented window image to (the windowed test harness,
    /// `docs/TESTING.md`); polled once a frame, after the frame was drawn and before it is shown.
    fn capture_request(&mut self) -> Option<std::path::PathBuf> {
        None
    }
    /// Whether the frame about to be shown is wanted as a save screenshot (polled once a frame,
    /// like [`LiveApp::capture_request`]); the answer is [`LiveApp::thumbnail_taken`].
    fn thumbnail_wanted(&mut self) -> bool {
        false
    }
    /// The save screenshot: the shown frame squeezed to 128 x 128, as BGR bytes (the save-info
    /// chunk's display export, SAVE-01 `0x2F`).
    fn thumbnail_taken(&mut self, _bgr: Vec<u8>) {}
    /// The outcome of a [`LiveApp::capture_request`]: the image size, or why it failed.
    fn capture_done(&mut self, _path: &std::path::Path, _result: Result<(u32, u32), String>) {}
    /// Whether a close request (the window's X, Alt+F4, the session manager) must be ignored.
    /// An unattended scenario run closes its own window and must not end early because something
    /// else asked it to.
    fn ignores_close_request(&self) -> bool {
        false
    }
    /// The scene handed to [`LiveApp::take_scene`] is uploaded: the app may free its own CPU
    /// copies of the textures (the owner's RAM finding, RENDER-01-22). Polled once after a
    /// scene change was uploaded. `textures` is how many of the scene's textures the renderer
    /// holds: only those may be freed, later ones are still to upload.
    fn scene_uploaded(&mut self, _textures: usize) {}
    /// How the scene change just reported by [`LiveApp::scene_uploaded`] was taken: `true` when
    /// the renderer grew in place, `false` when it was rebuilt (its GPU state, such as the
    /// figures' poses, is new then). Called before `scene_uploaded`.
    fn scene_extended(&mut self, _extended: bool) {}
    /// The renderer's copy was not the scene a growth hand-over
    /// ([`crate::scene::Scene::growth_since`]) was made against: nothing was taken, and the app
    /// must hand over a whole scene next (PERF-01-SCENE-61).
    fn scene_rejected(&mut self) {}
    /// The art a **streamed** scene's textures are read from (PERF-01-RAM): the window reads and
    /// uploads each streamed texture once, at the scene change. `None` when the app has none.
    fn texture_art(&mut self) -> Option<crate::art::Art> {
        None
    }
    /// The mesh updates the last [`LiveApp::frame`] held back while [`late_poses`] is on, for
    /// the nodes the renderer draws (`drawn[node]`, [`GpuRenderer::drawn_figure_nodes`]). Asked once
    /// per frame that draws the 3D scene, after the frame's camera and transforms are set.
    fn late_mesh_updates(&mut self, _drawn: &[bool]) -> Vec<crate::live::MeshUpdate> {
        Vec::new()
    }
}

/// What a live run did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveReport {
    pub frames_presented: u64,
    pub adapter: String,
}

/// Open a window and run `app` until it is closed (or `max_frames` frames were presented).
/// An error when no window or adapter can be had: a live view has no offscreen fallback.
pub fn run_live(
    scene: &Scene,
    options: &WindowOptions,
    app: &mut dyn LiveApp,
    max_frames: Option<u64>,
) -> R<LiveReport> {
    let event_loop =
        EventLoop::new().map_err(|e| err(ErrorKind::Io, format!("event loop: {e}")))?;
    // This host asks for the figure poses once it knows what it draws (perf2-r39);
    // `OPENFORCE_LATE_POSES=0` keeps every pose in the frame (the A/B of PERF-01).
    set_late_poses(std::env::var("OPENFORCE_LATE_POSES").ok().as_deref() != Some("0"));
    let mut host = Host {
        harness_size: None,
        initial_scene: Some(scene.clone()),
        options,
        app,
        max_frames,
        render: None,
        screen: None,
        frames: 0,
        failure: None,
        adapter: String::new(),
        cursor: (0.0, 0.0),
        lock: PointerLock::Free,
        cursors: std::collections::HashMap::new(),
        vram_first_frame: true,
        shown_cursor: None,
        last_pose_ms: 0.0,
        last_redraw_ms: 0.0,
        hud_rev: None,
        menu_rev: None,
        menu_slot: 0,
        menu_scratch: [
            std::sync::Arc::new(Frame {
                width: 0,
                height: 0,
                rgba8: Vec::new(),
            }),
            std::sync::Arc::new(Frame {
                width: 0,
                height: 0,
                rgba8: Vec::new(),
            }),
        ],
        hud_scratch: [
            std::sync::Arc::new(Frame {
                width: 0,
                height: 0,
                rgba8: Vec::new(),
            }),
            std::sync::Arc::new(Frame {
                width: 0,
                height: 0,
                rgba8: Vec::new(),
            }),
        ],
        hud_slot: 0,
        effect_art: None,
        profile: None,
        scene_job: false,
    };
    // The app's gushes travel with its frames (`redraw` takes them).
    crate::wind::defer_orders(true);
    let ran = event_loop.run_app(&mut host);
    crate::wind::defer_orders(false);
    ran.map_err(|e| err(ErrorKind::Io, format!("winit run: {e}")))?;
    if let Some(render) = host.render.as_mut() {
        render.shutdown();
    }
    if let Some(reason) = host.failure {
        return Err(err(ErrorKind::Io, reason));
    }
    Ok(LiveReport {
        frames_presented: host.frames,
        adapter: host.adapter,
    })
}

/// The window's linear path: the scene and the HUD draw into this `Rgba16Float` image, and the
/// present pass writes the swap chain from it (RENDER-02, hdr-r51; lane visao31 for the bloom).
/// `hdr` says whether the surface itself is an HDR one: then the HUD draws into the linear image
/// (as it always has on this path) and the paper white maps it; otherwise the image is the SDR
/// scene at white 1.0, the HUD draws onto the surface after it, and a capture reads the surface.
struct HdrTarget {
    pass: HdrPresent,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
    levels: HdrLevels,
    hdr: bool,
}

impl HdrTarget {
    fn new(
        context: &GpuContext,
        target_format: wgpu::TextureFormat,
        encoding: HdrEncoding,
        levels: HdrLevels,
        width: u32,
        height: u32,
        hdr: bool,
    ) -> HdrTarget {
        let pass = HdrPresent::new(context, target_format, encoding);
        let (texture, view) = linear_scene_target(&context.device, width, height);
        let bind = pass.bind(&context.device, &view);
        HdrTarget {
            pass,
            texture,
            view,
            bind,
            levels,
            hdr,
        }
    }

    /// Follow a window resize: the linear target and its bind group are the swap-chain image's
    /// size, so they are rebuilt with it.
    fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let (texture, view) = linear_scene_target(device, width, height);
        self.bind = self.pass.bind(device, &view);
        self.texture = texture;
        self.view = view;
    }

    /// Write the swap-chain image: the scene scaled to the paper white, the shoulder up to the
    /// display's peak.
    fn present(&self, context: &GpuContext, target: &wgpu::TextureView) {
        self.pass.draw(
            &context.device,
            &context.queue,
            target,
            &self.bind,
            &self.levels,
        );
    }
}

/// The linear `Rgba16Float` image the HDR path draws into (`COPY_SRC` for the capture).
fn linear_scene_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sf-render HDR scene target"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// The render thread's half of the window (perf-r47): everything that talks to the GPU - the
/// surface, the renderer, the HUD presenter, the depth target and a frame's capture. The window
/// thread runs the app and hands each frame over (`RenderClient`); with
/// `OPENFORCE_RENDER_THREAD=0` the same object runs the same calls on the window thread, in the
/// same order, which is the A/B.
struct RenderHost {
    surface: wgpu::Surface<'static>,
    context: GpuContext,
    renderer: GpuRenderer,
    /// The scene the renderer uploaded: the worker's copy, kept after the app's hand-over.
    scene: Scene,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::TextureView,
    /// The format the scene and the HUD draw into: the swap chain's own on the SDR path, the
    /// linear float target on the HDR one (RENDER-02, hdr-r51).
    render_format: wgpu::TextureFormat,
    /// The format the HUD draws into: [`RenderHost::render_format`] on an HDR surface, the swap
    /// chain's own sRGB format when the linear target only carries the bloom (lane visao31).
    ui_format: wgpu::TextureFormat,
    /// The HDR path, when the surface carries an HDR colour space.
    hdr: Option<HdrTarget>,
    presenter: Option<UiPresenter>,
    /// `OPENFORCE_PROFILE`: the renderer's own phase lines (a scene change, the streamed upload).
    profile: bool,
    /// The effect art the renderer's effects pass was built for.
    effect_art: Option<Arc<crate::effects::EffectArt>>,
    /// Where the frame being drawn is written before it is shown (`LiveApp::capture_request`).
    capture_to: Option<std::path::PathBuf>,
    /// Whether the frame being drawn is read back as a save screenshot.
    thumb_wanted: bool,
    /// Whether the surface can be read back (it carries `COPY_SRC`).
    can_capture: bool,
    /// The first in-game frame's VRAM report is taken once (`OPENFORCE_VRAM_LOG`).
    first_frame: bool,
    /// The scene hand-over in progress, when one is: its slices run one per window frame.
    pending: Option<Handover>,
    /// A growth hand-over did not fit this host's scene: the next slice reports it
    /// (PERF-01-SCENE-61).
    rejected: bool,
}

/// The window's own half: the winit window and what shows on it (perf-r47).
struct Screen {
    window: Arc<Window>,
    width: u32,
    height: u32,
    /// How many times a harness window may ask for its size back before it accepts a resize.
    restore_left: u32,
    /// Whether the window shows the targeting cross now.
    target_cursor: bool,
    title: String,
}

impl Screen {
    fn viewport(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// What the pose question needs from a frame: the view the frame is drawn with. Applying it is the
/// set of calls a serial draw made before it asked (`set_camera` ... `set_silhouette_nodes`).
struct PoseInput {
    camera: Camera,
    /// One transform per scene node.
    transforms: Vec<Mat4>,
    silhouette: Vec<(usize, u8)>,
    day_fraction: Option<f32>,
    weather: Option<crate::weather::WeatherKind>,
    weather_hold: f32,
    weather_transition: Option<f32>,
    tick: u64,
    cloth_clock: Option<f64>,
    weather_origin: Option<(u64, bool)>,
    clock: Option<f32>,
    sea: Option<(crate::fluid::SeaLook, f32)>,
    precipitation: Option<bool>,
    sim_weather: Option<(u8, f32)>,
    pace: (f32, f64),
    /// The fog of war veil ([`LiveApp::fog_veil`]).
    veil: crate::fogveil::VeilState,
    /// The spell gushes the app made for this frame (RENDER-04).
    gushes: Vec<crate::wind::Gush>,
    /// The harness's fixed clock of this frame ([`frame_tick_budget`], 0: the real clock). The
    /// budget is a per-thread cell the app sets on the window thread: the draw reads the frame's.
    tick_budget: u32,
}

/// What a frame's draw needs after the pose question: the rest of the frame's payload.
struct FrameJob {
    effects: Option<crate::effects::EffectBatch>,
    fades: Vec<(usize, f32)>,
    looks: Vec<(usize, u16)>,
    splashes: Vec<(Vec3, f32)>,
    ground_marks: Option<crate::ground_marks::MarkFrame>,
    fog_shift: Option<f32>,
    shadow_half: Option<f32>,
    shadow_focus: Option<f32>,
    mesh_updates: Vec<crate::live::MeshUpdate>,
    hud: Option<HudLayer>,
    marks: Option<MarksLayer>,
    top: Option<MarksLayer>,
    menu: Option<MenuLayer>,
    /// Where this frame is written as a picture (`LiveApp::capture_request`).
    capture: Option<std::path::PathBuf>,
    thumbnail: bool,
    /// The app's own time for this frame, ms (the frame log's line reads it back).
    app_ms: f64,
    /// [`PoseInput::tick_budget`] of the same frame.
    tick_budget: u32,
}

/// What a drawn frame reports back to the window: its capture, its phases and its renderer spans.
#[derive(Default)]
struct FrameDone {
    capture: Option<CaptureDone>,
    thumbnail: Option<Vec<u8>>,
    stats: crate::gpu::RenderStats,
    spans: Vec<(&'static str, f64)>,
    gpu: Vec<(&'static str, f64)>,
    f_scene: f64,
    f_hud: f64,
    f_acquire: f64,
    f_present: f64,
    app_ms: f64,
    /// How long the window waited for the pose answer, ms.
    pose_ms: f64,
    /// The window's whole redraw span, ms.
    redraw_ms: f64,
    /// The HUD revision the render half's texture holds after this frame (perf-r47).
    hud_rev: Option<u64>,
    /// The menu texture's revision after this frame (`None`: the render half holds none).
    menu_rev: Option<u64>,
    /// The whole job on the render thread, GPU waits included (the pipeline's own frame time).
    job_ms: f64,
    /// The frame had no swap-chain image (a resize in flight); nothing was drawn.
    skipped: bool,
}

/// What a scene hand-over did: whether the renderer grew, how long it took, and how many textures
/// the streamed upload filled.
struct SceneDone {
    extended: bool,
    ms: f64,
    textures: usize,
    /// A growth hand-over that did not fit the renderer's copy: nothing was taken
    /// (PERF-01-SCENE-61).
    rejected: bool,
}

/// A scene hand-over in progress (PERF-01-SCENE-47): the window keeps presenting while the scene
/// uploads in slices. The GPU side of the change (a rebuild or a grow, then the streamed upload)
/// is done one bounded slice per window frame, so the loading screen's frames are served between
/// them instead of waiting behind one 10-17 s command. A rebuild runs on a worker thread of its
/// own; only the streamed upload needs the render thread's slices.
struct Handover {
    /// The scene: out with the build worker while that runs.
    scene: Option<Scene>,
    /// A growth hand-over joined onto the host's own scene in place (PERF-01-SCENE-61): the
    /// scene to upload from is `RenderHost::scene`, and `scene` is `None`.
    in_place: bool,
    art: Option<crate::art::Art>,
    /// The renderer being built for it, while the worker has it.
    build: Option<BuildJob>,
    /// The rebuilt renderer, held while the live one keeps drawing a same-map reload
    /// (PERF-01-SCENE-47): its ground and few new textures fill over the slices, then it swaps.
    built: Option<GpuRenderer>,
    /// The effect art the build worker already attached to `built` (texswap36): a swap that finds
    /// the host's art is that one attaches nothing, so the 3 s of the effects pass's upload and
    /// pipelines are not part of the frame that swaps.
    built_effects: Option<Arc<crate::effects::EffectArt>>,
    /// A Texture quality switch (texswap36): the upload takes small slices, so the frames drawn
    /// through it stay short (the swap takes longer, the game does not hitch).
    gentle: bool,
    /// The scene's renderer was grown (`extend`) rather than rebuilt.
    extended: bool,
    /// The old renderer is whole and still drawing (PERF-01-SCENE-47): this reload names the same
    /// map as the renderer's scene, so its textures are shared and the 3-D frames may keep drawing
    /// through the build instead of waiting for it.
    keep_old: bool,
    /// The textures the build took from the old renderer, by name and size: the old renderer is
    /// released with exactly these kept, so both point at one GPU copy.
    shared_keys: Vec<(String, u32, u32)>,
    /// Where the streamed upload resumes.
    upload_at: usize,
    uploaded: u64,
    started: std::time::Instant,
    /// Reads the streamed textures' files ahead of the upload, on threads of their own
    /// (PERF-01-LOAD-61).
    prefetch: Option<Prefetch>,
}

/// Reads and inflates the next streamed textures' files on worker threads while the render
/// thread writes the previous ones to the GPU: the upload of a map was 3.8 s of file reading
/// and 3.4 s of GPU writes one after the other. At most [`PREFETCH_BYTES`] wait unused.
struct Prefetch {
    shared: Arc<(std::sync::Mutex<PrefetchState>, std::sync::Condvar)>,
}

#[derive(Default)]
struct PrefetchState {
    names: Vec<String>,
    next: usize,
    claimed: std::collections::HashSet<String>,
    ready: std::collections::HashMap<String, Option<Vec<u8>>>,
    buffered: u64,
    stop: bool,
}

const PREFETCH_BYTES: u64 = 192 << 20;

impl Prefetch {
    fn start(art: &crate::art::Art, names: Vec<String>) -> Prefetch {
        let shared = Arc::new((
            std::sync::Mutex::new(PrefetchState {
                names,
                ..PrefetchState::default()
            }),
            std::sync::Condvar::new(),
        ));
        let threads = crate::live::scene_build_threads().clamp(1, 4);
        for _ in 0..threads {
            let (shared, art) = (Arc::clone(&shared), art.clone());
            let _ = std::thread::Builder::new()
                .name("texture-read".into())
                .spawn(move || {
                    let (lock, wake) = &*shared;
                    loop {
                        let name = {
                            let Ok(mut state) = lock.lock() else {
                                return;
                            };
                            loop {
                                if state.stop || state.next >= state.names.len() {
                                    return;
                                }
                                if state.buffered < PREFETCH_BYTES {
                                    break;
                                }
                                state = match wake.wait(state) {
                                    Ok(state) => state,
                                    Err(_) => return,
                                };
                            }
                            let Some(name) = state.names.get(state.next).cloned() else {
                                return;
                            };
                            state.next += 1;
                            state.claimed.insert(name.clone());
                            name
                        };
                        let bytes = read_streamed(&art, &name);
                        let Ok(mut state) = lock.lock() else {
                            return;
                        };
                        state.buffered += bytes.as_ref().map_or(0, |b| b.len() as u64);
                        state.ready.insert(name, bytes);
                        wake.notify_all();
                    }
                });
        }
        Prefetch { shared }
    }

    /// The file of `name` when a reader has it or is on it (waits for that); `None` when no
    /// reader claimed it (the caller reads it itself).
    fn take(&self, name: &str) -> Option<Option<Vec<u8>>> {
        let began = std::time::Instant::now();
        let out = self.take_inner(name);
        STREAM_WAIT_NS.fetch_add(
            began.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        out
    }

    fn take_inner(&self, name: &str) -> Option<Option<Vec<u8>>> {
        let (lock, wake) = &*self.shared;
        let mut state = lock.lock().ok()?;
        loop {
            if let Some(bytes) = state.ready.remove(name) {
                state.buffered = state
                    .buffered
                    .saturating_sub(bytes.as_ref().map_or(0, |b| b.len() as u64));
                state.claimed.remove(name);
                wake.notify_all();
                return Some(bytes);
            }
            if !state.claimed.contains(name) {
                return None;
            }
            state = wake.wait(state).ok()?;
        }
    }
}

impl Drop for Prefetch {
    fn drop(&mut self) {
        let (lock, wake) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.stop = true;
            wake.notify_all();
        }
    }
}

/// A streamed texture's file as the GPU upload reads it.
fn read_streamed(art: &crate::art::Art, name: &str) -> Option<Vec<u8>> {
    let began = std::time::Instant::now();
    let out = read_streamed_inner(art, name);
    STREAM_READ_NS.fetch_add(
        began.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    out
}

/// What the streamed textures' file reads (all threads summed) and the render thread's waits for
/// them cost, ns: the boot trace's split of the upload (`OPENFORCE_PROFILE`).
static STREAM_READ_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STREAM_WAIT_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn read_streamed_inner(art: &crate::art::Art, name: &str) -> Option<Vec<u8>> {
    match art.source_bytes(name) {
        // A DDS without its full mip chain (a mod's one-level file) gets the levels it lacks
        // here, on the reader thread: the placeholder has them all, and the render thread's
        // fill then writes every one as it is (blackrect152, `crate::mip_fill`).
        Ok(crate::texture_source::Fetched::Raw(bytes)) => {
            Some(crate::mip_fill::complete_chain(&bytes).unwrap_or(bytes))
        }
        Ok(crate::texture_source::Fetched::Blocks(blocks)) => {
            sf_image::blocks_to_ktx2(&blocks, 3).ok()
        }
        Err(_) => None,
    }
}

/// One hand-over slice's answer (PERF-01-SCENE-47).
enum HandoverStep {
    /// The scene is in use by the renderer.
    Done(SceneDone),
    /// Still working; the renderer is cold, so a 3-D frame must wait (`finish_handover`).
    Busy,
    /// Still building, but the previous renderer is whole and may keep drawing (a same-map
    /// reload): the 3-D frames continue through the build.
    Drawing,
}

/// A `GpuRenderer` being built on a thread of its own (PERF-01-SCENE-47): the map change's
/// rebuild is 1-2.4 s of the render thread's time, and the loading screen would wait behind it.
/// wgpu's device is shared across threads, so the build needs nothing from the render thread; the
/// renderer and the scene it was built from come back together.
struct BuildJob {
    result: std::sync::mpsc::Receiver<BuiltScene>,
}

/// What a build worker sends back: the scene, its renderer and the effect art the worker attached.
type BuiltScene = (
    Scene,
    R<GpuRenderer>,
    Option<Arc<crate::effects::EffectArt>>,
);

/// [`GpuRenderer::new_deferred_ground_sharing`] and, when `effects` is given, the effects pass on
/// it: both are GPU uploads and pipeline builds the render thread would otherwise pay in a frame.
fn build_renderer(
    context: &GpuContext,
    scene: Scene,
    format: wgpu::TextureFormat,
    shared: &[SharedTexture],
    effects: Option<Arc<crate::effects::EffectArt>>,
) -> BuiltScene {
    // The ground layers are left for the hand-over's slices (perf-r48).
    let built = GpuRenderer::new_deferred_ground_sharing(context, &scene, format, shared);
    let attached = match (built, effects) {
        (Ok(mut renderer), Some(art)) => match renderer.attach_effects(context, &art) {
            Ok(()) => (Ok(renderer), Some(art)),
            Err(e) => {
                eprintln!("sf-render: effects pass not attached: {e}");
                (Ok(renderer), None)
            }
        },
        (built, _) => (built, None),
    };
    (scene, attached.0, attached.1)
}

impl BuildJob {
    /// Start the build on a thread of its own; a thread that cannot be made runs it here.
    /// `shared` are the GPU textures an earlier renderer of the same scene holds (PERF-01-SCENE-47).
    fn spawn(
        context: GpuContext,
        scene: Scene,
        format: wgpu::TextureFormat,
        shared: Vec<SharedTexture>,
        effects: Option<Arc<crate::effects::EffectArt>>,
    ) -> BuildJob {
        let (tx, result) = std::sync::mpsc::channel();
        type Payload = (
            GpuContext,
            Scene,
            wgpu::TextureFormat,
            Vec<SharedTexture>,
            Option<Arc<crate::effects::EffectArt>>,
        );
        let held = std::sync::Arc::new(std::sync::Mutex::new(Some((
            context, scene, format, shared, effects,
        ) as Payload)));
        let theirs = std::sync::Arc::clone(&held);
        let sender = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("scene-build".into())
            .spawn(move || {
                let taken = theirs
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                if let Some((context, scene, format, shared, effects)) = taken {
                    let _ = sender.send(build_renderer(&context, scene, format, &shared, effects));
                }
            });
        if let Err(e) = spawned {
            eprintln!("sf-render: no scene-build thread ({e}); building in place");
            let taken = held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((context, scene, format, shared, effects)) = taken {
                let _ = tx.send(build_renderer(&context, scene, format, &shared, effects));
            }
        }
        BuildJob { result }
    }
}

/// The frame-time breakdown `OPENFORCE_PROFILE` prints: where a frame's wall time goes (the app's
/// simulation and HUD, the scene's upload and encoding, the HUD upload, the wait for a swap-chain
/// image, the present) and what the renderer drew.
struct Profile {
    since: std::time::Instant,
    frames: u32,
    app: f64,
    scene: f64,
    hud: f64,
    acquire: f64,
    present: f64,
    worst: f64,
    last: std::time::Instant,
    /// The renderer's CPU spans and (with `OPENFORCE_GPU_PROFILE=1`) its GPU passes, summed.
    spans: std::collections::BTreeMap<&'static str, f64>,
    gpu: std::collections::BTreeMap<&'static str, f64>,
    /// Frames that drew the 3D scene (the spans' denominator).
    scene_frames: u32,
    /// Every frame's wall time of the window, ms, for the percentiles.
    walls: Vec<f64>,
}

/// The `q` quantile (`0..=1`) of `values`, nearest rank; 0 for none.
fn quantile(values: &mut [f64], q: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let rank = ((values.len() as f64 * q).ceil() as usize).clamp(1, values.len());
    values.get(rank - 1).copied().unwrap_or(0.0)
}

impl Profile {
    fn new() -> Self {
        let now = std::time::Instant::now();
        Self {
            since: now,
            frames: 0,
            app: 0.0,
            scene: 0.0,
            hud: 0.0,
            acquire: 0.0,
            present: 0.0,
            worst: 0.0,
            last: now,
            spans: std::collections::BTreeMap::new(),
            gpu: std::collections::BTreeMap::new(),
            scene_frames: 0,
            walls: Vec::new(),
        }
    }

    /// Add a drawn frame's renderer spans, its phases and its app time (perf-r47: they come back
    /// from the render half with the frame).
    fn frame(&mut self, viewport: (u32, u32), stats: crate::gpu::RenderStats, done: &FrameDone) {
        self.scene_frames += 1;
        for (name, ms) in &done.spans {
            *self.spans.entry(name).or_insert(0.0) += ms;
        }
        for (name, ms) in &done.gpu {
            *self.gpu.entry(name).or_insert(0.0) += ms;
        }
        self.app += done.app_ms;
        self.scene += done.f_scene;
        self.hud += done.f_hud;
        self.acquire += done.f_acquire;
        self.present += done.f_present;
        let now = std::time::Instant::now();
        let wall = now.saturating_duration_since(self.last).as_secs_f64() * 1000.0;
        self.last = now;
        self.worst = self.worst.max(wall);
        self.walls.push(wall);
        self.frames += 1;
        self.frame_log_line(wall, done);
        let elapsed = now.saturating_duration_since(self.since).as_secs_f64();
        if elapsed < 2.0 {
            return;
        }
        let n = f64::from(self.frames.max(1));
        let (p50, p95, p99) = (
            quantile(&mut self.walls, 0.5),
            quantile(&mut self.walls, 0.95),
            quantile(&mut self.walls, 0.99),
        );
        eprintln!(
            "profile {}x{}: {:.1} fps, frame {:.2} ms (p50 {p50:.2}, p95 {p95:.2}, p99 {p99:.2}, worst {:.1}) = app {:.2} + scene {:.2} + hud {:.2} + acquire {:.2} + present {:.2} ms; {} draws, {} triangles, {} nodes, {} casters ({} shadow draws), {} terrain chunks, shadow map redrawn {}, {} pipeline changes",
            viewport.0,
            viewport.1,
            n / elapsed,
            elapsed * 1000.0 / n,
            self.worst,
            self.app / n,
            self.scene / n,
            self.hud / n,
            self.acquire / n,
            self.present / n,
            stats.draws,
            stats.triangles,
            stats.nodes,
            stats.casters,
            stats.shadow_draws,
            stats.terrain_chunks,
            stats.static_shadow_redrawn,
            stats.pipeline_changes,
        );
        if self.scene_frames > 0 {
            let n = f64::from(self.scene_frames);
            let mut line = String::from("profile render cpu [");
            for (name, ms) in &self.spans {
                line.push_str(&format!(" {name} {:.2}", ms / n));
            }
            line.push_str(" ]");
            if !self.gpu.is_empty() {
                line.push_str(&format!(" gpu {:.2} [", self.gpu.values().sum::<f64>() / n));
                for (name, ms) in &self.gpu {
                    line.push_str(&format!(" {name} {:.2}", ms / n));
                }
                line.push_str(" ]");
            }
            eprintln!("{line}");
        }
        *self = Self {
            last: now,
            ..Self::new()
        };
    }

    /// One line to the frame log (`OPENFORCE_FRAME_LOG`): the wall time, the phase sums of this
    /// frame, the render half's job time and the renderer's spans and GPU passes of it.
    fn frame_log_line(&mut self, wall: f64, done: &FrameDone) {
        let (f_app, f_scene, f_hud, f_acquire, f_present) = (
            done.app_ms,
            done.f_scene,
            done.f_hud,
            done.f_acquire,
            done.f_present,
        );
        let (spans, gpu) = (done.spans.clone(), done.gpu.clone());
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let mut out = format!(
            "F {unix} wall {wall:.2} app {f_app:.2} pose {:.2} scene {f_scene:.2} hud {f_hud:.2} acquire {f_acquire:.2} present {f_present:.2} job {:.2} redraw {:.2}",
            done.pose_ms,
            done.job_ms,
            done.redraw_ms
        );
        if let Some(mut slot) = frame_log() {
            if let Some(log) = slot.as_mut() {
                if let Some(app) = log.app.take() {
                    out.push_str(&format!(" {app}"));
                }
                if !spans.is_empty() {
                    out.push_str(&format!(" render [ {} ]", frame_log_spans(&spans)));
                }
                if !gpu.is_empty() {
                    out.push_str(&format!(" gpu [ {} ]", frame_log_spans(&gpu)));
                }
                let _ = std::io::Write::write_all(&mut log.file, format!("{out}\n").as_bytes());
            }
        }
    }
}

fn ms_since(t: std::time::Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// The per-frame frame log (`OPENFORCE_FRAME_LOG=<path>`, framerate-r45): one line per drawn
/// frame with its wall time and every span the frame recorded, so the percentile spikes of
/// `OPENFORCE_PROFILE`'s two-second lines can be attributed to a phase (PERF-01-FRAME). The
/// app's share (its ticks and laps) arrives through [`frame_log_app`] on the same thread before
/// the window closes the line. Nothing here runs unless the variable is set.
struct FrameLog {
    file: std::io::LineWriter<std::fs::File>,
    /// The app's share of the frame being drawn (set by [`frame_log_app`]).
    app: Option<String>,
}

static FRAME_LOG: std::sync::Mutex<Option<FrameLog>> = std::sync::Mutex::new(None);

fn frame_log() -> Option<std::sync::MutexGuard<'static, Option<FrameLog>>> {
    FRAME_LOG.lock().ok()
}

/// Open the frame log (once; a second open keeps the first).
fn open_frame_log() {
    let Some(path) = std::env::var_os("OPENFORCE_FRAME_LOG") else {
        return;
    };
    let mut slot = FRAME_LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot.is_some() {
        return;
    }
    match std::fs::File::create(&path) {
        Ok(file) => {
            *slot = Some(FrameLog {
                file: std::io::LineWriter::new(file),
                app: None,
            });
        }
        Err(e) => eprintln!("frame log {path:?}: {e}"),
    }
}

/// The app's share of the frame now being drawn: the sim ticks it ran, their wall time and the
/// drawing laps (`perf_probe`). Called on the window thread before the frame's draw closes.
pub fn frame_log_app(ticks: u32, step_ms: f64, laps: &[(&'static str, f64)]) {
    let Some(mut slot) = frame_log() else {
        return;
    };
    let Some(log) = slot.as_mut() else {
        return;
    };
    let laps = laps
        .iter()
        .map(|(n, ms)| format!("{n} {ms:.2}"))
        .collect::<Vec<_>>()
        .join(", ");
    log.app = Some(format!("step {step_ms:.2} ticks {ticks} laps [ {laps} ]"));
}

/// The spans of one frame, as the frame log writes them: `name ms` pairs.
fn frame_log_spans(spans: &[(&'static str, f64)]) -> String {
    spans
        .iter()
        .map(|(n, ms)| format!("{n} {ms:.2}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The last drawn frame's weather line (RENDER-09, `print weather`): the window writes it each
/// frame, the scenario's probe reads it.
static WEATHER_PROBE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The weather line of the last drawn frame, if a window drew one.
pub fn weather_probe() -> String {
    WEATHER_PROBE
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .unwrap_or_else(|| "(no weather frame yet)".to_string())
}

impl RenderHost {
    /// The renderer's weather line for the scenario log (`print weather`, RENDER-09): the last
    /// drawn frame's state, read through the window's own slot.
    fn weather_probe(&self) -> String {
        let line = self.renderer.weather_probe();
        if let Ok(mut slot) = WEATHER_PROBE.lock() {
            *slot = Some(line.clone());
        }
        line
    }

    /// Change the swap chain's present mode to a vsync choice (r70).
    fn set_vsync(&mut self, on: bool) {
        let capabilities = self.surface.get_capabilities(&self.context.adapter);
        let mode = present_mode_for(&capabilities, on);
        if self.config.present_mode != mode {
            self.config.present_mode = mode;
            self.surface.configure(&self.context.device, &self.config);
        }
    }

    fn resize(&mut self, width: u32, height: u32) -> (u32, u32) {
        let max = self.context.device.limits().max_texture_dimension_2d.max(1);
        self.config.width = width.clamp(1, max);
        self.config.height = height.clamp(1, max);
        self.surface.configure(&self.context.device, &self.config);
        self.depth = create_depth(&self.context.device, self.config.width, self.config.height);
        if let Some(hdr) = self.hdr.as_mut() {
            hdr.resize(&self.context.device, self.config.width, self.config.height);
        }
        (self.config.width, self.config.height)
    }

    /// Show a drawn surface image, first writing it to the requested capture path, and return
    /// what the capture and the thumbnail found (perf-r47: the window gets them back rather than
    /// holding them).
    ///
    /// On the HDR path the readback is the linear scene target, converted to the picture an SDR
    /// window would have shown (RENDER-02, hdr-r51): the paper white becomes white, so a capture
    /// does not depend on whether the display was in HDR mode.
    fn show(&mut self, texture: wgpu::SurfaceTexture) -> CaptureReport {
        let capture = self.capture_to.take().map(|path| {
            let result = match self.hdr_readback() {
                Some((source, white)) => self.write_capture_hdr(&source, white, &path),
                None if self.can_capture => self.write_capture(&texture.texture, &path),
                None => Err("the surface cannot be read back (no COPY_SRC)".to_string()),
            };
            (path, result)
        });
        let wanted = std::mem::take(&mut self.thumb_wanted);
        let thumb = self.take_thumbnail(wanted, &texture.texture);
        self.context.queue.present(texture);
        (capture, thumb)
    }

    /// The save screenshot, when one was asked for: the 128 x 128 squeeze of the picture the
    /// target holds now. A 3-D frame calls it right after the scene is drawn, before the HUD and
    /// the menu are composited, so the picture is the bare scene (the original renders a frame
    /// without its UI for the read-back, `CAppMenu::UiOptions` 0x00586120, SAVE-01 0x2F).
    fn take_thumbnail(&self, wanted: bool, texture: &wgpu::Texture) -> Option<Vec<u8>> {
        if !wanted {
            return None;
        }
        match self.hdr_readback() {
            Some((source, white)) => self.read_thumbnail_hdr(&source, white),
            None if self.can_capture => self.read_thumbnail(texture),
            None => None,
        }
    }

    /// The HDR surface's linear target and its paper white, when the frame came from that path.
    /// A linear target that only carries the bloom (an SDR surface) is not read back: the picture
    /// is already on the surface, and that surface's readback is the exact one.
    fn hdr_readback(&self) -> Option<(wgpu::Texture, f32)> {
        self.hdr
            .as_ref()
            .filter(|hdr| hdr.hdr)
            .map(|hdr| (hdr.texture.clone(), hdr.levels.white_scale()))
    }

    /// The window image squeezed to 128 x 128 (box average) as BGR bytes: the save screenshot.
    fn read_thumbnail(&self, texture: &wgpu::Texture) -> Option<Vec<u8>> {
        let (width, height) = (self.config.width, self.config.height);
        let rgba8 = crate::gpu::read_texture_rgba8(
            &self.context.device,
            &self.context.queue,
            texture,
            width,
            height,
        )
        .ok()?;
        let bgra = matches!(
            self.config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        Some(crate::capture::squeeze_bgr(
            &rgba8, width, height, bgra, 128,
        ))
    }

    fn write_capture(
        &self,
        texture: &wgpu::Texture,
        path: &std::path::Path,
    ) -> Result<(u32, u32), String> {
        let (width, height) = (self.config.width, self.config.height);
        let mut rgba8 = crate::gpu::read_texture_rgba8(
            &self.context.device,
            &self.context.queue,
            texture,
            width,
            height,
        )
        .map_err(|e| e.to_string())?;
        if matches!(
            self.config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            for px in rgba8.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        // The window is opaque: the surface's alpha byte is not part of the picture.
        for px in rgba8.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        crate::capture::write_png(
            path,
            &Frame {
                width,
                height,
                rgba8,
            },
        )
        .map_err(|e| e.to_string())?;
        Ok((width, height))
    }

    /// The save screenshot of an HDR frame: the same 128 x 128 box average of the SDR picture
    /// (`read_thumbnail_hdr` produces it, so the bytes are RGB, not BGRA).
    fn thumbnail_from_rgba8(&self, rgba8: &[u8]) -> Vec<u8> {
        let (width, height) = (self.config.width, self.config.height);
        crate::capture::squeeze_bgr(rgba8, width, height, false, 128)
    }

    /// The window image of an HDR frame, written as the SDR picture a capture shows.
    fn write_capture_hdr(
        &self,
        source: &wgpu::Texture,
        white_scale: f32,
        path: &std::path::Path,
    ) -> Result<(u32, u32), String> {
        let (width, height) = (self.config.width, self.config.height);
        let rgba8 = crate::gpu::read_texture_rgba16f_sdr(
            &self.context.device,
            &self.context.queue,
            source,
            width,
            height,
            white_scale,
        )
        .map_err(|e| e.to_string())?;
        crate::capture::write_png(
            path,
            &Frame {
                width,
                height,
                rgba8,
            },
        )
        .map_err(|e| e.to_string())?;
        Ok((width, height))
    }

    /// The save screenshot of an HDR frame (128 x 128, BGR bytes, as the SDR path's).
    fn read_thumbnail_hdr(&self, source: &wgpu::Texture, white_scale: f32) -> Option<Vec<u8>> {
        let (width, height) = (self.config.width, self.config.height);
        let rgba8 = crate::gpu::read_texture_rgba16f_sdr(
            &self.context.device,
            &self.context.queue,
            source,
            width,
            height,
            white_scale,
        )
        .ok()?;
        Some(self.thumbnail_from_rgba8(&rgba8))
    }

    /// A frame that shows only `image` (a menu, a loading screen): stretched over the surface,
    /// with the marks layer over it when the between-maps screen has one. Returns what the
    /// capture and the save screenshot found.
    fn image(
        &mut self,
        image: &Arc<Frame>,
        patch: Option<&ImagePatch>,
        marks: Option<&MarksLayer>,
        thumbnail: bool,
        capture: Option<std::path::PathBuf>,
    ) -> CaptureReport {
        if self.presenter.is_none() {
            self.presenter = UiPresenter::new(&self.context, self.ui_format).ok();
        }
        let Some(presenter) = self.presenter.as_mut() else {
            return (None, None);
        };
        let texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            _ => return (None, None),
        };
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        // The HDR path writes the 2-D picture into its linear target first; the present pass
        // then puts it at the paper white (RENDER-02, hdr-r51). The linear target of a bloomed
        // SDR frame carries no picture here: a menu draws straight onto the surface.
        let hdr_surface = self.hdr.as_ref().is_some_and(|hdr| hdr.hdr);
        let target = self
            .hdr
            .as_ref()
            .filter(|_| hdr_surface)
            .map_or(&view, |hdr| &hdr.view);
        if presenter.present_shared(image, patch, target).is_ok() {
            // The between-maps screen puts its destination name and bar in the marks layer:
            // an overlay image would otherwise return before any layer is drawn.
            if let Some(marks) = marks {
                let _ = presenter.present_layers_over(
                    None,
                    Some(marks),
                    None,
                    target,
                    (self.config.width, self.config.height),
                );
            }
            if let Some(hdr) = self.hdr.as_ref().filter(|_| hdr_surface) {
                hdr.present(&self.context, &view);
            }
            self.thumb_wanted = thumbnail;
            // The capture requested for this 2-D frame (a menu, a loading screen): the surface
            // is read back by `show`, as a 3-D frame's is (r47: the overlay path never passed
            // the path, so a menu capture waited its whole patience and failed).
            self.capture_to = capture;
            return self.show(texture);
        }
        // The image was refused: the surface image goes back unpresented.
        self.context.queue.present(texture);
        if let Some(path) = capture {
            return (
                Some((
                    path,
                    Err("the 2-D frame was refused by the presenter".into()),
                )),
                None,
            );
        }
        (None, None)
    }

    /// Apply a frame's view and answer which figure nodes it draws (the pose question, ours,
    /// perf2-r39): a serial draw asked right after it had set the same view.
    fn pose(&mut self, input: PoseInput) -> Vec<bool> {
        // A scenario's `view` step pins the capture camera for the rest of the run (the sky and
        // the sun are spots the game's own camera cannot reach). The app hands the renderer the
        // game's camera every frame, so the pin is re-applied here, not only at the step.
        let camera = scenario_camera()
            .or_else(view_override)
            .unwrap_or(input.camera);
        self.renderer.set_camera(camera);
        if let Some(day) = day_override().or(input.day_fraction) {
            self.renderer.set_day_fraction(day);
        }
        // The weather's tick reads the frame's clock on this thread; between commands the cell
        // is the caller's again (inline, the same thread and the same value).
        let held_budget = frame_tick_budget();
        set_frame_tick_budget(input.tick_budget);
        // The sim's scheduler before the machine's tick: the director follows the sim's slot
        // on the sim second this frame reads (RENDER-03-19).
        // A warm reset's frames are posed before its scene hand-over lands (the window builds the
        // renderer on a worker thread), so the forget is asked for here too. The hand-over asks
        // again for the renderer it swapped in, which then starts a fresh one's frame sequence.
        if take_forget() && std::env::var_os("OPENFORCE_WARM_NOFORGET").is_none() {
            self.renderer.forget_temporal_state();
        }
        self.renderer.set_sim_weather(input.sim_weather);
        // The weather machine's ticking first: a `weather` step forced this frame lands on the
        // sim second it reads (RENDER-03-10).
        let continuous = input.weather_origin.is_some_and(|(_, drawn)| drawn);
        if let Some((origin, _)) = input.weather_origin.filter(|(o, _)| *o < input.tick) {
            self.renderer.set_weather_origin(origin);
        }
        self.renderer.set_weather_clock_from(input.tick, continuous);
        // A warm reset poses its first frames before its scene hand-over lands (the window builds
        // the renderer on a worker thread), so the renderer is told to forget its frame-by-frame
        // state here too (`docs/TESTING.md`, "Warm runner").
        if take_forget() {
            self.renderer.forget_temporal_state();
        }
        self.renderer.set_sim_weather(input.sim_weather);
        crate::cloth::set_scenario_clock(input.cloth_clock);
        crate::cloth::set_pace(input.pace.0);
        self.renderer.set_pace_offset(input.pace.1);
        self.renderer.set_fog_veil(&input.veil);
        crate::wind::admit(input.gushes);
        if let Some(kind) = input.weather {
            self.renderer.set_weather_for_transition(
                kind,
                input.weather_transition,
                input.weather_hold,
            );
        }
        if let Some(on) = input.precipitation {
            self.renderer.set_precipitation(on);
        }
        // The weather line for the scenario's `print weather` (RENDER-09).
        let _ = self.weather_probe();
        if let Some(seconds) = input.clock.or_else(clock_override) {
            self.renderer.set_clock(Some(seconds));
        } else if handed_over() {
            // The renderer holds the last pinned second until it is told to follow the wall.
            self.renderer.set_clock(None);
        }
        if let Some((look, flash)) = input.sea {
            self.renderer.set_sea_look(look, flash);
        }
        self.renderer.set_node_transforms(&input.transforms);
        self.renderer.set_silhouette_nodes(&input.silhouette);
        set_frame_tick_budget(held_budget);
        let width = self.config.width;
        let height = self.config.height;
        self.renderer.drawn_figure_nodes(&self.scene, width, height)
    }

    /// The next swap-chain image. A frame that is wanted as a picture does not give up on the
    /// first refusal (a resize in flight): the surface is configured again and asked again, so
    /// the capture is drawn at its own tick.
    fn acquire(&mut self, wanted: bool) -> Option<wgpu::SurfaceTexture> {
        let tries = if wanted { 4 } else { 1 };
        for attempt in 0..tries {
            if attempt > 0 {
                self.surface.configure(&self.context.device, &self.config);
            }
            match self.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(t)
                | wgpu::CurrentSurfaceTexture::Suboptimal(t) => return Some(t),
                _ => {}
            }
        }
        None
    }

    /// Draw and present one frame; the view was applied by [`RenderHost::pose`].
    fn frame(&mut self, job: FrameJob) -> FrameDone {
        let started = std::time::Instant::now();
        let mut done = FrameDone {
            app_ms: job.app_ms,
            ..FrameDone::default()
        };
        if job.fog_shift.is_some() {
            self.renderer.set_fog_shift(job.fog_shift);
        }
        self.renderer.set_original_shadow_half(job.shadow_half);
        self.renderer.set_shadow_focus(job.shadow_focus);
        for (at, strength) in &job.splashes {
            self.renderer.splash(*at, *strength);
        }
        self.renderer.set_ground_marks(
            &self.context.device,
            &self.context.queue,
            job.ground_marks.as_ref(),
        );
        self.renderer.set_node_fades(&job.fades);
        self.renderer.set_node_looks(&job.looks);
        // The batch is moved out of the frame, not cloned: the app builds it once per frame
        // (~7k vertices) and the copy was pure waste (framerate-r45).
        self.renderer
            .set_effect_batch(job.effects.unwrap_or_default());
        if job.capture.is_some() {
            self.renderer.settle_for_capture();
        }
        self.capture_to = job.capture;
        self.thumb_wanted = job.thumbnail;
        // The poses the app held back (its late answer to the pose question).
        for update in &job.mesh_updates {
            self.renderer.apply_mesh_update(&self.context.queue, update);
        }
        let uploaded = ms_since(started);
        let acquiring = std::time::Instant::now();
        let wanted = self.capture_to.is_some() || self.thumb_wanted;
        let Some(texture) = self.acquire(wanted) else {
            if wanted {
                eprintln!("sf-render: no surface image for a capture frame; it is asked again");
            }
            done.skipped = true;
            done.job_ms = ms_since(started);
            return done;
        };
        let acquired = ms_since(acquiring);
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        // On the linear path (an HDR surface, or the bloom's float image on SDR) the scene draws
        // into the float target and the present pass writes the swap-chain image afterwards
        // (RENDER-02, hdr-r51; lane visao31); otherwise it draws straight in.
        let target = self.hdr.as_ref().map_or(&view, |hdr| &hdr.view);
        // Post-AA (ours, V-10, RENDER-01-R28-visaa31-1): with the setting on, the scene draws
        // into the pass's own image and the pass resolves it into this frame's target before the
        // HUD is composited, so the interface and its text stay pixel-for-pixel as they were.
        let post_aa = self.renderer.post_aa(
            &self.context,
            self.render_format,
            self.config.width,
            self.config.height,
        );
        let scene_target = post_aa.as_ref().map_or(target, |pass| pass.source());
        let linear = self.hdr.as_ref();
        let encoding = std::time::Instant::now();
        // The draw reads this frame's clock on this thread; between draws the cell is the
        // caller's again (inline, the same thread and the same value).
        let held_budget = frame_tick_budget();
        set_frame_tick_budget(job.tick_budget);
        self.renderer.set_display_peak(
            self.hdr
                .as_ref()
                .filter(|h| h.hdr)
                .map_or(1.0, |h| h.levels.peak_scale() / h.levels.white_scale()),
        );
        self.renderer.render_to(
            &self.context.device,
            &self.context.queue,
            &self.scene,
            scene_target,
            &self.depth,
            self.config.width,
            self.config.height,
        );
        set_frame_tick_budget(held_budget);
        if let Some(pass) = &post_aa {
            pass.run(&self.context, target);
        }
        let scene_ms = uploaded + ms_since(encoding);
        // On an SDR surface the linear image is put on the swap chain *before* the HUD, so the HUD
        // draws onto an sRGB image exactly as it does without the linear path (and a capture reads
        // the surface). On an HDR surface the HUD draws into the linear image and the present pass
        // maps it afterwards, as it always has.
        if let Some(hdr) = linear.filter(|h| !h.hdr) {
            hdr.present(&self.context, &view);
        }
        // The save screenshot is read now, from the bare scene (before the HUD layers).
        let wanted = std::mem::take(&mut self.thumb_wanted);
        let scene_thumbnail = self.take_thumbnail(wanted, &texture.texture);
        if scene_thumbnail.is_some() {
            THUMB_BEFORE_UI.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let ui_target = if linear.is_some_and(|h| h.hdr) {
            target
        } else {
            &view
        };
        let hud_started = std::time::Instant::now();
        if job.hud.is_some() || job.marks.is_some() || job.top.is_some() || job.menu.is_some() {
            if self.presenter.is_none() {
                self.presenter = UiPresenter::new(&self.context, self.ui_format).ok();
            }
            let size = (self.config.width, self.config.height);
            if let Some(presenter) = self.presenter.as_mut() {
                // A HUD that fails to draw leaves the scene as it is.
                let _ = presenter.present_layers_over(
                    job.hud.as_ref(),
                    job.marks.as_ref(),
                    job.menu.as_ref(),
                    ui_target,
                    size,
                );
                if let Some(top) = job.top.as_ref() {
                    let _ = presenter.present_top_over(top, ui_target, size);
                }
            }
        }
        let hud_ms = ms_since(hud_started);
        let presenting = std::time::Instant::now();
        if let Some(hdr) = linear.filter(|h| h.hdr) {
            hdr.present(&self.context, &view);
        }
        let (capture, thumbnail) = self.show(texture);
        // Let wgpu retire the staging buffers of the uploads this frame's work has finished
        // (gpumem-r60): without a poll they were released in bursts and one process held up to
        // 2.4 GB of them at once.
        let _ = self.context.device.poll(wgpu::PollType::Poll);
        let present_ms = ms_since(presenting);
        done.capture = capture;
        done.thumbnail = scene_thumbnail.or(thumbnail);
        done.stats = self.renderer.last_stats();
        done.hud_rev = self.presenter.as_ref().and_then(UiPresenter::hud_rev);
        done.menu_rev = self.presenter.as_ref().and_then(UiPresenter::menu_rev);
        if self.profile {
            let cpu = self.renderer.last_timings();
            let gpu = if crate::perf::gpu_profile_requested() {
                self.renderer.read_gpu_timings(&self.context.device)
            } else {
                Vec::new()
            };
            done.spans = cpu.spans.clone();
            done.gpu = gpu;
        }
        done.f_scene = scene_ms;
        done.f_hud = hud_ms;
        done.f_acquire = acquired;
        done.f_present = present_ms;
        done.job_ms = ms_since(started);
        if self.first_frame {
            self.first_frame = false;
            vram_log(&self.context.device, "first in-game frame");
        }
        crate::vram::answer(&self.context.device);
        done
    }

    /// Take the app's new scene (perf-r47): grow the renderer when the scene did, else rebuild it
    /// on a worker thread, then fill a streaming build's textures from their files.
    ///
    /// Since PERF-01-SCENE-47 this is the hand-over's *first* slice only: the map change's GPU
    /// work (the rebuild on a thread, then the streamed upload in bounded slices) runs through
    /// [`RenderHost::scene_slice`], so the window keeps presenting its loading screen meanwhile.
    fn scene_begin(&mut self, scene: Scene, art: Option<crate::art::Art>) -> R<()> {
        if scene.delta_base.is_some() {
            return self.scene_begin_growth(scene, art);
        }
        // A warm reset's first frame is a fresh start's: the renderer forgets the sky cube's
        // light and cloud time, the weather director's own frame state and the fog veil's fade,
        // so nothing it drew for the previous scenario reaches this one
        // (`docs/TESTING.md`, "Warm runner").
        if scene.cold_reset && std::env::var_os("OPENFORCE_WARM_NOFORGET").is_none() {
            self.renderer.forget_temporal_state();
        }
        let started = std::time::Instant::now();
        // A grown scene fills only the textures it appended (PERF-01-EXTEND-61): starting the
        // streamed fill at 0 read and uploaded every file of the map again (2.4 GB, 6-8 s at
        // 4K HD) each time a new figure or object came into the scene.
        // A hand-over still filling when the scene grew again resumes where it stood.
        let held_textures = match self.pending.as_ref() {
            Some(p) => p.upload_at.min(self.renderer.texture_count()),
            None => self.renderer.texture_count(),
        };
        // A warm runner's reset is a cold start: the fresh game is built over the same map, so
        // its scene is a superset of the renderer's and would normally *grow* it in place,
        // keeping the renderer's accumulated light, clock and veil. The scene says it is a reset
        // (`Scene::cold_reset`), and the reset takes the rebuild path instead, so the renderer's
        // first frame is the one a fresh process draws (`docs/TESTING.md`, "Warm runner").
        let extended = if scene.cold_reset {
            false
        } else {
            self.renderer
                .extend_deferring_heads(&self.context, &scene)?
        };
        let mut build = None;
        let mut keep_old = false;
        let mut gentle = false;
        let mut shared_keys: Vec<(String, u32, u32)> = Vec::new();
        let mut scene = Some(scene);
        if !extended {
            // A reload names the same files (PERF-01-SCENE-47): the streamed textures it needs are
            // the ones the old renderer already holds, so they are shared and the old renderer
            // keeps drawing through the build. A different map shares only the files both maps
            // load (PERF-01-MAPSHARE-50): those handles are kept while the old map's own textures
            // are freed, and the build takes them instead of uploading the file again.
            let needed: Vec<(String, u32, u32)> = scene
                .as_ref()
                .map(|s| {
                    s.textures
                        .iter()
                        .filter(|t| t.pixels_released())
                        .map(|t| (t.name.clone(), t.width, t.height))
                        .collect()
                })
                .unwrap_or_default();
            let mut shared: Vec<SharedTexture> = self
                .renderer
                .share_textures()
                .into_iter()
                .filter(|s| {
                    needed
                        .iter()
                        .any(|(n, w, h)| *n == s.name && *w == s.width && *h == s.height)
                })
                .collect();
            // A reload of the map the renderer drew can keep the old renderer *drawing* through
            // the build: its terrain is the same, so the 3-D frames continue. A *different* map
            // has another terrain and its ground arrays must not be resident twice (PERF-01-VRAM),
            // so it never keeps the old renderer; only the matched textures stay (below).
            // A warm runner's reset is a reload of the same map that must land in the *cold*
            // renderer's state (`docs/TESTING.md`, "Warm runner"): the scenario that follows must
            // draw exactly the picture a fresh process would, so the old renderer's frame-by-frame
            // carry-over (`take_over_temporal_state`: the weather's followed wind, the fog veil's
            // fade, the held sun and clock) is not taken for a reset's scene.
            let cold_reset = scene.as_ref().is_some_and(|s| s.cold_reset);
            let same_map = scene
                .as_ref()
                .is_some_and(|s| self.renderer.terrain_matches(s))
                && !cold_reset;
            // A Texture quality switch in play (texswap36) shares nothing when every texture
            // changed its file: the old renderer keeps drawing all the same, the world never
            // shows a texture that is not there yet.
            let tier_switch = scene.as_ref().is_some_and(|s| s.tier_switch);
            gentle = tier_switch && !cold_reset;
            keep_old = !needed.is_empty() && same_map && (!shared.is_empty() || tier_switch);
            if self.profile {
                let missing = needed
                    .iter()
                    .filter(|k| {
                        !shared
                            .iter()
                            .any(|s| s.name == k.0 && s.width == k.1 && s.height == k.2)
                    })
                    .count();
                eprintln!(
                    "profile: scene hand-over: {} needed, {} held, {missing} missing, terrain {}",
                    needed.len(),
                    shared.len(),
                    if same_map { "same" } else { "different" }
                );
            }
            if !shared.is_empty() {
                shared_keys = shared
                    .iter()
                    .map(|s| (s.name.clone(), s.width, s.height))
                    .collect();
            }
            // The A/B (PERF-01-MAPSHARE-50): without the sharing a map change takes the old
            // release-then-upload path, so a run can measure what the shared textures save.
            let cross_map_share = std::env::var_os("OPENFORCE_NO_TEXTURE_SHARE").is_none();
            if keep_old {
                if self.profile {
                    eprintln!(
                        "profile: same-map reload, sharing {} textures with the old renderer",
                        shared_keys.len()
                    );
                }
            } else if cross_map_share && !shared.is_empty() {
                // A different map (PERF-01-MAPSHARE-50): the files both maps load are already on
                // the GPU, so their handles are kept while everything of the old map is freed -
                // the kept set is a subset of the new map's own textures, so the peak stays at
                // one map's textures (PERF-01-VRAM). The build takes them and skips their upload.
                self.renderer
                    .release_scene_except(&self.context.device, &shared_keys);
                if self.profile {
                    eprintln!(
                        "profile: map change, sharing {} textures with the map before it",
                        shared_keys.len()
                    );
                }
            } else {
                // Nothing matches: the old scene is freed before the new one uploads
                // (PERF-01-VRAM), and its textures' pixels are read back from their files by the
                // upload below.
                self.renderer.release_scene(&self.context.device);
                shared.clear();
                shared_keys.clear();
            }
            // The effect art is kept: the rebuilt renderer takes the effects pass when it is
            // swapped in (`scene_slice`), whenever the art arrived.
            if let Some(scene) = scene.take() {
                build = Some(BuildJob::spawn(
                    self.context.clone(),
                    scene,
                    self.render_format,
                    shared,
                    // The effects pass is attached on the worker when the swap will be a
                    // drawn-through one (texswap36); a cold rebuild attaches at the swap as before.
                    if keep_old {
                        self.effect_art.clone()
                    } else {
                        None
                    },
                ));
            }
            if self.profile {
                eprintln!("profile: renderer build started on a worker thread");
            }
        } else if self.profile {
            eprintln!(
                "profile: scene change, renderer extended in {:.1} ms",
                ms_since(started)
            );
        }
        vram_log(&self.context.device, "scene handed over");
        self.pending = Some(Handover {
            scene,
            in_place: false,
            art,
            build,
            built: None,
            built_effects: None,
            gentle,
            extended,
            keep_old,
            shared_keys,
            upload_at: if extended { held_textures } else { 0 },
            uploaded: 0,
            started,
            prefetch: None,
        });
        // Nothing left to upload (an `extend`, or a scene without streamed textures) is done by
        // the first slice the window asks for.
        Ok(())
    }

    /// A growth hand-over ([`Scene::growth_since`], PERF-01-SCENE-61): joined onto this host's own
    /// scene in place, so the hand-over carries only the new meshes and textures, and the renderer
    /// grown from it. A scene that does not fit (another base, a hand-over still filling) is
    /// rejected - nothing is taken and the next slice says so - and the app sends a whole one.
    fn scene_begin_growth(&mut self, growth: Scene, art: Option<crate::art::Art>) -> R<()> {
        let started = std::time::Instant::now();
        if self.pending.is_some() || !self.scene.join_growth(growth) {
            self.rejected = true;
            return Ok(());
        }
        let held_textures = self.renderer.texture_count();
        let extended = self
            .renderer
            .extend_deferring_heads(&self.context, &self.scene)?;
        if !extended {
            // The scene did not grow from the renderer's (rare): rebuild from a whole copy.
            let whole = self.scene.clone();
            return self.scene_begin(whole, art);
        }
        if self.profile {
            eprintln!(
                "profile: scene change, renderer extended in {:.1} ms (growth)",
                ms_since(started)
            );
        }
        self.pending = Some(Handover {
            scene: None,
            in_place: true,
            art,
            build: None,
            built: None,
            built_effects: None,
            gentle: false,
            extended: true,
            keep_old: false,
            shared_keys: Vec::new(),
            upload_at: held_textures,
            uploaded: 0,
            started,
            prefetch: None,
        });
        Ok(())
    }

    /// One slice of the hand-over: collect the rebuilt renderer when the worker has it, else
    /// upload a bounded share of the streamed textures (PERF-01-SCENE-47). `Some` once the scene
    /// is fully uploaded and in use by the renderer.
    fn scene_slice(&mut self, max_ms: f64, wait: bool) -> R<Option<SceneDone>> {
        if self.rejected {
            self.rejected = false;
            return Ok(Some(SceneDone {
                extended: false,
                ms: 0.0,
                textures: 0,
                rejected: true,
            }));
        }
        if self.pending.as_ref().is_none_or(|p| p.build.is_none()) {
            return self.upload_slice(max_ms);
        }
        let Some(pending) = self.pending.as_mut() else {
            return Ok(None);
        };
        let Some(job) = pending.build.as_ref() else {
            return Ok(None);
        };
        // A same-map reload keeps the old renderer drawing, so a slice never waits on its build
        // (PERF-01-SCENE-47): the 3-D frames run through it.
        let wait = wait && !pending.keep_old;
        let got = if wait {
            match job.result.recv() {
                Ok(built) => Some(built),
                Err(_) => return Err(err(ErrorKind::Io, "the scene build thread died")),
            }
        } else {
            match job.result.try_recv() {
                Ok(built) => Some(built),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return Err(err(ErrorKind::Io, "the scene build thread died"))
                }
            }
        };
        let Some((scene, built, attached)) = got else {
            return Ok(None);
        };
        let built = built?;
        if pending.keep_old {
            // Hold the rebuilt renderer: the live one keeps drawing while it is filled, so a
            // visible 3-D frame never waits for the map's ground (PERF-01-SCENE-47). The swap is
            // the last step of the upload below.
            pending.build = None;
            pending.scene = Some(scene);
            pending.built = Some(built);
            pending.built_effects = attached;
        } else {
            let keep = std::mem::take(&mut pending.shared_keys);
            swap_in_rebuilt(
                &self.context,
                &mut self.renderer,
                built,
                self.effect_art.as_deref(),
                None,
                !keep.is_empty(),
                &keep,
            );
            pending.build = None;
            pending.scene = Some(scene);
        }
        if self.profile {
            eprintln!(
                "profile: scene change, renderer rebuilt in {:.1} ms",
                ms_since(pending.started)
            );
        }
        vram_log(&self.context.device, "renderer rebuilt");
        self.upload_slice(max_ms)
    }

    /// Whether a hand-over in flight keeps the old renderer whole and drawable (a same-map reload
    /// whose textures are shared, PERF-01-SCENE-47): while its build runs and its rebuilt renderer
    /// is being filled, a 3-D frame may draw with the old renderer instead of waiting.
    fn handover_drawing(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            // A grown renderer is whole and drawable while its remaining textures fill
            // (PERF-01-SCENE-61); only a rebuild is cold.
            p.extended || (p.keep_old && (p.build.is_some() || p.built.is_some()))
        })
    }

    /// One slice of the streamed upload: fill a bounded share of the scene's textures from their
    /// files.
    fn upload_slice(&mut self, max_ms: f64) -> R<Option<SceneDone>> {
        let Some(pending) = self.pending.as_mut() else {
            return Ok(None);
        };
        // A load with many streamed files reads them ahead on worker threads, from where this
        // upload stands (PERF-01-LOAD-61). A same-map reload shares most of its textures: it
        // reads on demand, as before.
        if pending.prefetch.is_none()
            && !pending.keep_old
            && std::env::var_os("OPENFORCE_NO_PREFETCH").is_none()
        {
            let scene = if pending.in_place {
                Some(&self.scene)
            } else {
                pending.scene.as_ref()
            };
            if let (Some(scene), Some(art)) = (scene, pending.art.as_ref()) {
                let target = pending.built.as_ref().unwrap_or(&self.renderer);
                let names: Vec<String> = scene
                    .textures
                    .iter()
                    .enumerate()
                    .skip(pending.upload_at)
                    .filter(|(index, _)| !target.draws_earlier_file(*index))
                    .map(|(_, t)| t)
                    .filter(|t| {
                        t.pixels_released()
                            && !pending
                                .shared_keys
                                .iter()
                                .any(|(n, w, h)| *n == t.name && *w == t.width && *h == t.height)
                    })
                    .map(|t| t.name.clone())
                    .collect();
                if names.len() >= 8 {
                    pending.prefetch = Some(Prefetch::start(art, names));
                }
            }
        }
        let scene = if pending.in_place {
            &self.scene
        } else {
            match pending.scene.as_ref() {
                Some(scene) => scene,
                None => return Ok(None),
            }
        };
        let state = &self.context;
        // Nothing of the game is on screen while a rebuilt renderer fills (PERF-01-102):
        // the slices take more at a time. A grown or still-drawing renderer keeps the small ones.
        let cold = !pending.extended && !pending.keep_old;
        let gentle = pending.gentle;
        let budget = |max_ms: f64| {
            if frame_tick_budget() > 0 {
                // A scenario's fixed clock draws a frame per tick: how many frames a hand-over
                // took (a wall-clock slice) was how many ticks a new outfit's figure came late
                // by, so two runs of one scenario drew different ticks (nondet28). One slice.
                return crate::vram::SliceBudget {
                    bytes: 0,
                    ms: f64::INFINITY,
                };
            }
            let mut budget = slice_budget(max_ms);
            if gentle {
                // The old renderer draws through a tier switch: a slice stays small enough for
                // the frame it rides on to stay near the frame time.
                budget.ms = budget.ms.min(tier_slice_ms());
                budget.bytes = budget.bytes.min(tier_slice_bytes());
            }
            if cold {
                if std::env::var_os("OPENFORCE_UPLOAD_SLICE_MS").is_none() {
                    budget.ms = COLD_SLICE_MS;
                }
                if std::env::var_os("OPENFORCE_UPLOAD_SLICE_MB").is_none() {
                    budget.bytes = COLD_SLICE_BYTES;
                }
            }
            budget
        };
        // A streaming build (PERF-01-RAM) left the textures' pixels out: they are read and
        // uploaded here, one file at a time, and dropped again.
        let uploader = |name: &str| {
            if let Some(ahead) = pending.prefetch.as_ref().and_then(|p| p.take(name)) {
                return ahead;
            }
            let art = pending.art.as_ref()?;
            read_streamed(art, name)
        };
        let streamed = streamed_textures(scene);
        // The renderer the slices fill: the held rebuild while a same-map reload keeps the live
        // renderer drawing (PERF-01-SCENE-47), else the live renderer itself (its old scene was
        // released before the build).
        let target = match pending.built.as_mut() {
            Some(built) => built,
            None => &mut self.renderer,
        };
        // The rebuild left the terrain's ground layers out (perf-r48): they come first, one
        // layer per step, under the same budget.
        let ground_clock = std::time::Instant::now();
        let ground_done = target.fill_ground(&state.device, &state.queue, scene, budget(max_ms));
        if self.profile {
            eprintln!(
                "profile: boot, ground layers slice {:.1} ms ({})",
                ms_since(ground_clock),
                if ground_done { "done" } else { "more to come" }
            );
        }
        if !ground_done {
            return Ok(None);
        }
        let slice_clock = std::time::Instant::now();
        // Face heads' textures that joined as placeholders are filled by the same slices
        // (FACE-02-36).
        let (bytes, done) = if streamed == 0 && !target.deferred_heads_from(pending.upload_at) {
            (0, true)
        } else {
            target.upload_released_slice(
                &state.device,
                &state.queue,
                scene,
                &uploader,
                &mut pending.upload_at,
                budget(max_ms),
            )
        };
        pending.uploaded = pending.uploaded.saturating_add(bytes);
        if self.profile {
            eprintln!(
                "profile: boot, texture slice {:.1} ms, {:.1} MiB",
                ms_since(slice_clock),
                bytes as f64 / (1024.0 * 1024.0)
            );
        }
        if !done {
            return Ok(None);
        }
        let Some(pending) = self.pending.take() else {
            return Ok(None);
        };
        if self.profile {
            eprintln!(
                "profile: {streamed} streamed textures, {:.1} MiB uploaded in {:.1} ms (files {:.0} ms, GPU writes {:.0} ms)",
                pending.uploaded as f64 / (1024.0 * 1024.0),
                ms_since(pending.started),
                GpuRenderer::stream_split_ms().0,
                GpuRenderer::stream_split_ms().1
            );
            eprintln!(
                "profile: boot, streamed upload: file reads and block conversion {:.0} ms summed over the reader threads, render thread waited {:.0} ms for them",
                STREAM_READ_NS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6,
                STREAM_WAIT_NS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6
            );
        }
        vram_log(&self.context.device, "streamed upload done");
        let in_place = pending.in_place;
        let scene = match pending.scene {
            Some(scene) => Some(scene),
            None if in_place => None,
            None => return Ok(None),
        };
        // A held rebuild swaps in only now, its ground and textures whole: the live renderer is
        // released with the shared textures kept, so the swap itself destroys nothing in use.
        if let Some(built) = pending.built {
            swap_in_rebuilt(
                &self.context,
                &mut self.renderer,
                built,
                self.effect_art.as_deref(),
                pending.built_effects.as_deref(),
                pending.keep_old || !pending.shared_keys.is_empty(),
                &pending.shared_keys,
            );
        }
        let lap0 = std::time::Instant::now();
        if let Some(scene) = scene {
            // The scene it replaces (the previous hand-over's clone: its meshes are tens of ms
            // to free) goes to a thread of its own (PERF-01-SCENE-61); the render thread draws on.
            let old = std::mem::replace(&mut self.scene, scene);
            let _ = std::thread::Builder::new()
                .name("scene-drop".into())
                .spawn(move || drop(old));
        }
        let lap_drop = ms_since(lap0);
        // A rebuilt renderer starts from the setting's default; the run's own choice (a scenario's
        // `clouds` step, the video options) is put back (lane clouds-r46).
        self.renderer
            .set_cloud_quality(crate::clouds::CloudQuality::from_env());
        let lap_cloud = ms_since(lap0);
        // The pixels are on the GPU now; the scene beside the renderer only needs its identities.
        self.renderer.release_texture_data(&mut self.scene);
        if self.profile {
            eprintln!(
                "profile: slice tail: drop {lap_drop:.1} ms, clouds {:.1} ms, release {:.1} ms",
                lap_cloud - lap_drop,
                ms_since(lap0) - lap_cloud
            );
        }
        Ok(Some(SceneDone {
            extended: pending.extended,
            ms: ms_since(pending.started),
            textures: self.scene.textures.len(),
            rejected: false,
        }))
    }

    /// Attach the effects pass when its art changed (EFFECT-01-11).
    fn effects(&mut self, art: Arc<crate::effects::EffectArt>) {
        let attached = self
            .effect_art
            .as_ref()
            .is_some_and(|a| Arc::ptr_eq(a, &art));
        if !attached {
            if let Err(e) = self.renderer.attach_effects(&self.context, &art) {
                eprintln!("sf-render: effects pass not attached: {e}");
            }
            self.effect_art = Some(art);
        }
    }
}

/// Put a renderer the build worker made in `slot`, with the effects pass for `art`.
///
/// A rebuilt renderer has no effects pass. It takes it here, at the swap, and not from the
/// window's next `Effects` command: that command can arrive while the worker is still
/// building, reach the old renderer, and mark the art attached, so the rebuilt renderer drew
/// no effect at all (vis-gate-r48: a script's `ChangeObject` - the town gate's
/// `OnPortalEvent` init - rebuilt the scene, and every effect was gone after it, the gate's
/// door leaves and torches first).
fn swap_in_rebuilt(
    context: &GpuContext,
    slot: &mut GpuRenderer,
    built: GpuRenderer,
    art: Option<&crate::effects::EffectArt>,
    attached: Option<&crate::effects::EffectArt>,
    same_map: bool,
    keep: &[(String, u32, u32)],
) {
    let clock = std::time::Instant::now();
    let mut built = built;
    // A warm runner's reset is a cold start: the fresh renderer keeps its own first frame's
    // state, never the previous scenario's fade, sun and clocks (`Scene::cold_reset`, which the
    // caller checked).
    if same_map && slot.same_terrain(&built) {
        built.take_over_temporal_state(slot);
    }
    let taken = clock.elapsed();
    if same_map {
        // A same-map reload (PERF-01-SCENE-47): the old renderer's textures are the new one's now.
        // Its handles are dropped and the rest freed; the shared ones only lose a reference, so
        // `destroy` must not run on them. (Freeing them on a thread of its own was tried for a
        // Texture quality switch, texswap36: the new renderer's first frame then waited ~1 s for
        // the device, five times what the inline release costs.)
        slot.release_scene_except(&context.device, keep);
    }
    let released = clock.elapsed();
    *slot = built;
    let swapped = clock.elapsed();
    // The worker attached this art already (the same one the host holds): nothing to do.
    let done = attached.zip(art).is_some_and(|(a, b)| std::ptr::eq(a, b)) && slot.has_effects();
    if let (Some(art), false) = (art, done) {
        if let Err(e) = slot.attach_effects(context, art) {
            eprintln!("sf-render: effects pass not attached: {e}");
        }
    }
    if std::env::var_os("OPENFORCE_PROFILE").is_some() {
        eprintln!(
            "profile: swap in the rebuilt renderer: temporal state {:.1} ms, release old scene {:.1} ms, drop old renderer {:.1} ms, effects {:.1} ms{}",
            taken.as_secs_f64() * 1000.0,
            (released - taken).as_secs_f64() * 1000.0,
            (swapped - released).as_secs_f64() * 1000.0,
            (clock.elapsed() - swapped).as_secs_f64() * 1000.0,
            if done { " (attached by the worker)" } else { "" },
        );
    }
}

/// Wait for the report of the last frame sent and return every outstanding one, oldest first;
/// fewer when the render thread stopped.
fn reports_through_last<T>(done: &std::sync::mpsc::Receiver<T>, in_flight: &mut u32) -> Vec<T> {
    let mut reports = Vec::new();
    while *in_flight > 0 {
        let Ok(report) = done.recv() else {
            *in_flight = 0;
            break;
        };
        *in_flight -= 1;
        reports.push(report);
    }
    reports
}

/// Ask the render half to forget its frame-by-frame state before the next frame poses: a warm
/// batch's reset calls it, because the reset's first frame is posed before its scene hand-over
/// lands, and that frame must already be a fresh start's (`docs/TESTING.md`, "Warm runner").
static FORGET_NEXT_FRAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn forget_temporal_state_before_next_frame() {
    FORGET_NEXT_FRAME.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether a reset asked for the render half to forget its frame state (`take_forget`).
fn take_forget() -> bool {
    FORGET_NEXT_FRAME.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// The window's handle to its render half (perf-r47). `Inline` runs the same calls on the calling
/// thread, in the same order (`OPENFORCE_RENDER_THREAD=0`): the A/B, and the fallback when the
/// thread cannot be spawned.
enum RenderClient {
    Inline(Box<RenderHost>),
    Thread {
        tx: std::sync::mpsc::Sender<RenderCmd>,
        done: std::sync::mpsc::Receiver<FrameDone>,
        /// Frames sent whose report has not been received: one report answers each frame, in
        /// order.
        in_flight: u32,
        join: Option<std::thread::JoinHandle<()>>,
        /// The answer to a hand-over slice already sent (PERF-01-SCENE-61): the window polls it
        /// instead of waiting, so the render thread's extension or upload slice costs the
        /// window thread nothing while the old frame keeps drawing.
        slice_reply: Option<std::sync::mpsc::Receiver<Result<HandoverStep, String>>>,
    },
}

/// What the window asks its render thread.
enum RenderCmd {
    /// The render half itself, handed over when the thread starts (so a failed spawn keeps it).
    Start(Box<RenderHost>),
    Pose(Box<PoseInput>, std::sync::mpsc::Sender<Vec<bool>>),
    Frame(Box<FrameJob>),
    /// A scene hand-over's GPU work, a slice at a time (PERF-01-SCENE-47).
    SceneStart(Box<(Scene, Option<crate::art::Art>)>),
    SceneSlice(bool, std::sync::mpsc::Sender<Result<HandoverStep, String>>),
    Effects(Arc<crate::effects::EffectArt>, std::sync::mpsc::Sender<()>),
    Resize(u32, u32, std::sync::mpsc::Sender<(u32, u32)>),
    /// The vsync choice: the swap chain's present mode changes.
    Vsync(bool),
    Image(
        Arc<Frame>,
        Option<ImagePatch>,
        Option<Box<MarksLayer>>,
        bool,
        Option<std::path::PathBuf>,
        std::sync::mpsc::Sender<CaptureReport>,
    ),
    Stop,
}

/// The render thread: one message at a time, in the window's order.
fn render_loop(rx: std::sync::mpsc::Receiver<RenderCmd>, done: std::sync::mpsc::Sender<FrameDone>) {
    let mut host: Option<RenderHost> = None;
    while let Ok(cmd) = rx.recv() {
        let Some(h) = host.as_mut() else {
            let RenderCmd::Start(started) = cmd else {
                continue;
            };
            host = Some(*started);
            continue;
        };
        match cmd {
            RenderCmd::Start(_) => {}
            RenderCmd::Pose(input, reply) => {
                let drawn = h.pose(*input);
                let _ = reply.send(drawn);
            }
            RenderCmd::Frame(job) => {
                let at = std::time::Instant::now();
                let frame_done = h.frame(*job);
                if h.profile && ms_since(at) > 60.0 {
                    eprintln!("profile: render thread Frame {:.1} ms", ms_since(at));
                }
                let _ = done.send(frame_done);
            }
            RenderCmd::SceneStart(scene) => {
                let (scene, art) = *scene;
                let at = std::time::Instant::now();
                if let Err(e) = h.scene_begin(scene, art) {
                    eprintln!("sf-render: the scene hand-over did not start: {e}");
                }
                if h.profile {
                    eprintln!("profile: render thread SceneStart {:.1} ms", ms_since(at));
                }
            }
            RenderCmd::SceneSlice(wait, reply) => {
                let at = std::time::Instant::now();
                let sliced = h.scene_slice(upload_slice(), wait);
                if h.profile {
                    eprintln!("profile: render thread SceneSlice {:.1} ms", ms_since(at));
                }
                let result = match sliced {
                    Ok(Some(done)) => Ok(HandoverStep::Done(done)),
                    Ok(None) if h.handover_drawing() => Ok(HandoverStep::Drawing),
                    Ok(None) => Ok(HandoverStep::Busy),
                    Err(e) => Err(e.to_string()),
                };
                let _ = reply.send(result);
            }
            RenderCmd::Effects(art, reply) => {
                h.effects(art);
                let _ = reply.send(());
            }
            RenderCmd::Resize(width, height, reply) => {
                let size = h.resize(width, height);
                let _ = reply.send(size);
            }
            RenderCmd::Vsync(on) => h.set_vsync(on),
            RenderCmd::Image(image, patch, marks, thumbnail, capture, reply) => {
                let found = h.image(&image, patch.as_ref(), marks.as_deref(), thumbnail, capture);
                let _ = reply.send(found);
            }
            RenderCmd::Stop => break,
        }
    }
}

impl Drop for RenderClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl RenderClient {
    /// The client the run asks for: the render thread, or the inline path
    /// (`OPENFORCE_RENDER_THREAD=0`).
    fn new(host: RenderHost) -> RenderClient {
        if !render_thread_enabled() {
            return RenderClient::Inline(Box::new(host));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (done_tx, done) = std::sync::mpsc::channel();
        match std::thread::Builder::new()
            .name("render".into())
            .spawn(move || render_loop(rx, done_tx))
        {
            Ok(join) => match tx.send(RenderCmd::Start(Box::new(host))) {
                Ok(()) => RenderClient::Thread {
                    tx,
                    done,
                    in_flight: 0,
                    join: Some(join),
                    slice_reply: None,
                },
                Err(std::sync::mpsc::SendError(cmd)) => {
                    // The thread stopped at once: draw inline with the host it gave back.
                    let _ = join.join();
                    match cmd {
                        RenderCmd::Start(started) => RenderClient::Inline(started),
                        _ => RenderClient::Thread {
                            tx,
                            done,
                            in_flight: 0,
                            join: None,
                            slice_reply: None,
                        },
                    }
                }
            },
            Err(e) => {
                eprintln!("sf-render: no render thread ({e}); drawing inline");
                RenderClient::Inline(Box::new(host))
            }
        }
    }

    /// The pose question; `None` when the render half stopped.
    fn pose(&mut self, input: PoseInput) -> Option<Vec<bool>> {
        match self {
            RenderClient::Inline(host) => Some(host.pose(input)),
            RenderClient::Thread { tx, .. } => {
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                tx.send(RenderCmd::Pose(Box::new(input), reply_tx)).ok()?;
                reply_rx.recv().ok()
            }
        }
    }

    /// Hand a frame over and return the reports to book now, oldest first. Inline the frame is
    /// drawn at once and reports itself; threaded it is drawn beside the next frame and
    /// [`RenderClient::poll`] returns its report. A frame that carries a capture or a save
    /// screenshot waits for **its own** report (perf-r47): the harness advances on
    /// `capture_done`, so a pipelined capture would move a scenario's own clock by a frame, and
    /// the report of the frame before it, taken for its own, had the capture asked for again and
    /// drawn a second time, a tick later, over the first file.
    fn frame(&mut self, job: FrameJob) -> Vec<FrameDone> {
        let wants_report = job.capture.is_some() || job.thumbnail;
        match self {
            RenderClient::Inline(host) => vec![host.frame(job)],
            RenderClient::Thread {
                tx,
                done,
                in_flight,
                ..
            } => {
                if tx.send(RenderCmd::Frame(Box::new(job))).is_err() {
                    return Vec::new();
                }
                *in_flight += 1;
                if wants_report {
                    reports_through_last(done, in_flight)
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// Whether the render half draws on its own thread (`false`: the inline A/B).
    fn is_threaded(&self) -> bool {
        matches!(self, RenderClient::Thread { .. })
    }

    /// A frame the render thread finished, when one is waiting.
    fn poll(&mut self) -> Option<FrameDone> {
        match self {
            RenderClient::Inline(_) => None,
            RenderClient::Thread {
                done, in_flight, ..
            } => {
                let report = done.try_recv().ok()?;
                *in_flight = in_flight.saturating_sub(1);
                Some(report)
            }
        }
    }

    /// Hand the app's new scene over and begin the hand-over (PERF-01-SCENE-47).
    fn scene_start(&mut self, scene: Scene, art: Option<crate::art::Art>) -> Result<(), String> {
        match self {
            RenderClient::Inline(host) => host.scene_begin(scene, art).map_err(|e| e.to_string()),
            RenderClient::Thread { tx, .. } => tx
                .send(RenderCmd::SceneStart(Box::new((scene, art))))
                .map_err(|_| "the render thread stopped".to_string()),
        }
    }

    /// One slice of the hand-over; [`HandoverStep::Done`] once the scene is in use. `wait` blocks
    /// until the rebuild worker answers (a 3-D frame cannot be drawn without it), except for a
    /// same-map reload, where the old renderer keeps drawing ([`HandoverStep::Drawing`]).
    fn scene_step(&mut self, wait: bool) -> Result<HandoverStep, String> {
        match self {
            RenderClient::Inline(host) => match host.scene_slice(upload_slice(), wait) {
                Ok(Some(done)) => Ok(HandoverStep::Done(done)),
                Ok(None) if host.handover_drawing() => Ok(HandoverStep::Drawing),
                Ok(None) => Ok(HandoverStep::Busy),
                Err(e) => Err(e.to_string()),
            },
            RenderClient::Thread {
                tx, slice_reply, ..
            } => {
                if slice_reply.is_none() {
                    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                    tx.send(RenderCmd::SceneSlice(wait, reply_tx))
                        .map_err(|_| "the render thread stopped".to_string())?;
                    *slice_reply = Some(reply_rx);
                }
                let Some(rx) = slice_reply.as_ref() else {
                    return Ok(HandoverStep::Busy);
                };
                let answer = if wait {
                    Some(
                        rx.recv()
                            .map_err(|_| "the render thread stopped".to_string())?,
                    )
                } else {
                    match rx.try_recv() {
                        Ok(answer) => Some(answer),
                        Err(std::sync::mpsc::TryRecvError::Empty) => None,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            return Err("the render thread stopped".to_string())
                        }
                    }
                };
                match answer {
                    Some(answer) => {
                        *slice_reply = None;
                        // Not done: the next slice is asked for at once, so the render thread
                        // always has one queued and the fill runs at its own pace, not one
                        // slice per window frame.
                        if !wait && matches!(answer, Ok(HandoverStep::Busy | HandoverStep::Drawing))
                        {
                            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                            tx.send(RenderCmd::SceneSlice(false, reply_tx))
                                .map_err(|_| "the render thread stopped".to_string())?;
                            *slice_reply = Some(reply_rx);
                        }
                        answer
                    }
                    // The slice is still running on the render thread: the window goes on with
                    // its frame, and the reply is polled again on the next one.
                    None => Ok(HandoverStep::Drawing),
                }
            }
        }
    }

    fn effects(&mut self, art: Arc<crate::effects::EffectArt>) {
        match self {
            RenderClient::Inline(host) => host.effects(art),
            RenderClient::Thread { tx, .. } => {
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                if tx.send(RenderCmd::Effects(art, reply_tx)).is_ok() {
                    let _ = reply_rx.recv();
                }
            }
        }
    }

    fn set_vsync(&mut self, on: bool) {
        match self {
            RenderClient::Inline(host) => host.set_vsync(on),
            RenderClient::Thread { tx, .. } => {
                let _ = tx.send(RenderCmd::Vsync(on));
            }
        }
    }

    fn resize(&mut self, width: u32, height: u32) -> (u32, u32) {
        match self {
            RenderClient::Inline(host) => host.resize(width, height),
            RenderClient::Thread { tx, .. } => {
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                if tx.send(RenderCmd::Resize(width, height, reply_tx)).is_ok() {
                    if let Ok(size) = reply_rx.recv() {
                        return size;
                    }
                }
                (width, height)
            }
        }
    }

    /// A whole 2-D frame (a menu, a loading screen): drawn and presented now, in either mode.
    fn image(
        &mut self,
        image: &Arc<Frame>,
        patch: Option<&ImagePatch>,
        marks: Option<&MarksLayer>,
        thumbnail: bool,
        capture: Option<std::path::PathBuf>,
    ) -> CaptureReport {
        match self {
            RenderClient::Inline(host) => host.image(image, patch, marks, thumbnail, capture),
            RenderClient::Thread { tx, .. } => {
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                if tx
                    .send(RenderCmd::Image(
                        Arc::clone(image),
                        patch.cloned(),
                        marks.map(|m| Box::new(m.clone())),
                        thumbnail,
                        capture,
                        reply_tx,
                    ))
                    .is_err()
                {
                    return (None, None);
                }
                reply_rx.recv().unwrap_or((None, None))
            }
        }
    }

    fn shutdown(&mut self) {
        if let RenderClient::Thread { tx, join, .. } = self {
            let _ = tx.send(RenderCmd::Stop);
            if let Some(join) = join.take() {
                let _ = join.join();
            }
        }
    }
}

/// Whether the window draws on a thread of its own (`OPENFORCE_RENDER_THREAD`, on unless `0`).
fn render_thread_enabled() -> bool {
    std::env::var("OPENFORCE_RENDER_THREAD").ok().as_deref() != Some("0")
}

/// Whether the window freezes the HUD's hand-over (`OPENFORCE_HUD_FREEZE`, on unless `0`; the
/// A/B of the copy, perf-r47).
fn hud_freeze() -> bool {
    std::env::var("OPENFORCE_HUD_FREEZE").ok().as_deref() != Some("0")
}

/// A slice of a **cold** hand-over (a rebuilt renderer, only the loading screen behind): it may
/// take this long and this many bytes, so the map's textures go up in fewer frames and fewer
/// submissions (PERF-01-102; a 1.8 GiB save's upload). While anything of the game is
/// drawn, the slices below hold.
const COLD_SLICE_MS: f64 = 200.0;
const COLD_SLICE_BYTES: u64 = 256 << 20;

/// How long one hand-over slice may upload streamed textures (PERF-01-SCENE-47): the window
/// spends this much of a frame on the map's textures and presents the loading screen for the
/// rest. `OPENFORCE_UPLOAD_SLICE_MS` is the A/B and the slower-card lever; 0 means one texture a
/// slice.
fn upload_slice() -> f64 {
    std::env::var("OPENFORCE_UPLOAD_SLICE_MS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(60.0)
}

/// How long one slice of a Texture quality switch may upload (`OPENFORCE_TIER_SLICE_MS`): the
/// game keeps drawing the old textures through it, so a frame must stay short.
fn tier_slice_ms() -> f64 {
    std::env::var("OPENFORCE_TIER_SLICE_MS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(10.0)
}

/// The most bytes one slice of a Texture quality switch writes (`OPENFORCE_TIER_SLICE_MB`).
fn tier_slice_bytes() -> u64 {
    std::env::var("OPENFORCE_TIER_SLICE_MB")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(16 << 20, |mb| mb << 20)
}

/// The most texture bytes one hand-over slice writes (gpumem-r60). The 20 ms of a slice is CPU
/// time, and copying into wgpu's staging memory is fast: a slice staged whole hundreds of MiB and
/// a loading burst held up to 2.4 GiB of staging at once (measured, `docs/TESTING.md`), which on a
/// card shared with other windows ended in `Out of Memory`.
/// `OPENFORCE_UPLOAD_SLICE_MB` is the lever (0: no byte limit).
fn upload_slice_bytes() -> u64 {
    std::env::var("OPENFORCE_UPLOAD_SLICE_MB")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(96 << 20, |mb| mb << 20)
}

/// The budget a hand-over step gets: [`upload_slice`] milliseconds and [`upload_slice_bytes`]
/// (the ground layers and the streamed textures share it).
fn slice_budget(max_ms: f64) -> crate::vram::SliceBudget {
    crate::vram::SliceBudget {
        bytes: upload_slice_bytes(),
        ms: max_ms,
    }
}

struct Host<'a> {
    /// The run's first scene, handed to the render half when the window is created.
    initial_scene: Option<Scene>,
    options: &'a WindowOptions,
    /// The size a scenario's `window` step gave the open window: it counts instead of the
    /// options' from then on.
    harness_size: Option<(u32, u32)>,
    app: &'a mut dyn LiveApp,
    max_frames: Option<u64>,
    /// The render half: its thread, or the inline A/B path (`OPENFORCE_RENDER_THREAD=0`).
    render: Option<RenderClient>,
    /// The window side.
    screen: Option<Screen>,
    frames: u64,
    failure: Option<String>,
    adapter: String,
    /// The last real pointer position, physical pixels.
    cursor: (f32, f32),
    /// How the real pointer is held now (what the last frame asked and the host did).
    lock: PointerLock,
    /// The system cursors built so far, by [`CursorImage::key`].
    cursors: std::collections::HashMap<u64, winit::window::CustomCursor>,
    /// The first in-game frame's VRAM report is taken once (OPENFORCE_VRAM_LOG).
    vram_first_frame: bool,
    /// The key of the system cursor the window shows now (`None`: the arrow).
    shown_cursor: Option<u64>,
    /// The last frame's wait for the pose answer, ms (booked with the frame).
    last_pose_ms: f64,
    /// The HUD revision the render half's texture holds (perf-r47): the window freezes only the
    /// box the next upload will read.
    hud_rev: Option<u64>,
    /// The two buffers the frozen HUD copies use, ping-ponged so a frame in flight never shares
    /// one with the frame being frozen.
    hud_scratch: [std::sync::Arc<Frame>; 2],
    hud_slot: usize,
    /// The menu texture's revision and the buffers its frozen copies use (like the HUD's).
    menu_rev: Option<u64>,
    menu_scratch: [std::sync::Arc<Frame>; 2],
    menu_slot: usize,
    /// The last redraw's own span, ms.
    last_redraw_ms: f64,
    /// The effect art the render half has attached (the app offers it every frame).
    effect_art: Option<Arc<crate::effects::EffectArt>>,
    /// A scene hand-over is in flight: its slices run one per frame (PERF-01-SCENE-47).
    scene_job: bool,
    /// `OPENFORCE_PROFILE`: the frame-time breakdown, printed every two seconds (perf-r47: the
    /// window's own frame time and the render half's, booked together).
    profile: Option<Profile>,
}

impl Host<'_> {
    fn viewport(&self) -> (u32, u32) {
        self.screen.as_ref().map_or((1, 1), Screen::viewport)
    }

    /// Book a frame the render half finished: its capture, its thumbnail, its stages and the
    /// profile's totals (perf-r47). A threaded frame is booked one window frame after it was
    /// handed over; its own app time and renderer spans travel with it, so a line stays one
    /// frame's.
    fn book(&mut self, mut done: FrameDone, viewport: (u32, u32)) {
        done.pose_ms = self.last_pose_ms;
        done.redraw_ms = self.last_redraw_ms;
        if let Some((path, result)) = done.capture.take() {
            self.app.capture_done(&path, result);
        }
        if let Some(thumb) = done.thumbnail.take() {
            self.app.thumbnail_taken(thumb);
        }
        if let Some(profile) = self.profile.as_mut() {
            profile.frame(viewport, done.stats, &done);
        }
        if let Some(rev) = done.hud_rev {
            self.hud_rev = Some(rev);
        }
        if !done.skipped {
            self.menu_rev = done.menu_rev;
        }
    }

    /// Every frame the render thread has finished, booked in order.
    fn drain(&mut self) {
        let viewport = self.viewport();
        let mut finished = Vec::new();
        if let Some(render) = self.render.as_mut() {
            while let Some(done) = render.poll() {
                finished.push(done);
            }
        }
        for done in finished {
            self.book(done, viewport);
        }
    }

    /// Hold or free the real pointer to match what the app asked for this frame. The engine
    /// clips the pointer to one pixel for the whole drag (0x00912BC0) and, for a look begun with
    /// the middle button or the second button of a chord, first warps it to the window centre
    /// (0x00912D70); the release only unclips, so the pointer stays where the drag left it.
    fn set_pointer_lock(&mut self, want: PointerLock) {
        if inject_only() {
            // The injected cursor is the driver's: nothing to hold or warp.
            return;
        }
        let Some(screen) = self.screen.as_ref() else {
            return;
        };
        let viewport = screen.viewport();
        match (want, self.lock) {
            (PointerLock::Free, PointerLock::Free) => {}
            (PointerLock::Free, _) => {
                let _ = screen
                    .window
                    .set_cursor_grab(winit::window::CursorGrabMode::None);
                self.lock = PointerLock::Free;
                // The app's cursor is where the real pointer ended up.
                let (x, y) = self.cursor;
                self.app.event(LiveEvent::Cursor { x, y }, viewport);
            }
            (PointerLock::Pin, PointerLock::Free) => {
                if screen
                    .window
                    .set_cursor_grab(winit::window::CursorGrabMode::Locked)
                    .is_ok()
                {
                    self.lock = PointerLock::Pin;
                }
            }
            // A look that began as a pin stays where it is once the chord's left button goes.
            (PointerLock::Pin, _) => {}
            (PointerLock::Centre, PointerLock::Centre) => {}
            (PointerLock::Centre, held) => {
                if held != PointerLock::Free {
                    let _ = screen
                        .window
                        .set_cursor_grab(winit::window::CursorGrabMode::None);
                }
                let centre = centre_of(screen.window.inner_size());
                let _ = screen.window.set_cursor_position(centre);
                if screen
                    .window
                    .set_cursor_grab(winit::window::CursorGrabMode::Locked)
                    .is_ok()
                {
                    self.lock = PointerLock::Centre;
                    self.cursor = (centre.x as f32, centre.y as f32);
                }
            }
        }
    }

    /// The app's new scene goes to the render half and the app learns how many textures it holds.
    ///
    /// The hand-over is sliced (PERF-01-SCENE-47): one frame starts it, each later frame runs one
    /// slice, so the window keeps presenting (the loading screen animates and input is answered)
    /// while the map's textures upload. A 3-D frame finishes it first (see `redraw`).
    fn hand_scene(&mut self) -> bool {
        if self.render.is_none() {
            return true;
        }
        if self.scene_job {
            let stepped = match self.render.as_mut() {
                Some(render) => render.scene_step(false),
                None => return true,
            };
            match stepped {
                Ok(HandoverStep::Done(done)) => {
                    self.scene_job = false;
                    self.scene_handed_over(done);
                }
                Ok(HandoverStep::Busy | HandoverStep::Drawing) => {}
                Err(e) => {
                    self.failure = Some(format!("scene change: {e}"));
                    return false;
                }
            }
            if self.scene_job {
                return true;
            }
        }
        let Some(scene) = self.app.take_scene() else {
            return true;
        };
        let art = self.app.texture_art();
        // Start it, then let this frame run its first slice (the rebuild or the grow).
        let started = match self.render.as_mut() {
            Some(render) => render.scene_start(scene, art),
            None => return true,
        };
        if let Err(e) = started {
            self.failure = Some(format!("scene change: {e}"));
            return false;
        }
        self.scene_job = true;
        let stepped = match self.render.as_mut() {
            Some(render) => render.scene_step(false),
            None => return true,
        };
        match stepped {
            Ok(HandoverStep::Done(done)) => {
                self.scene_job = false;
                self.scene_handed_over(done);
            }
            Ok(HandoverStep::Busy | HandoverStep::Drawing) => {}
            Err(e) => {
                self.failure = Some(format!("scene change: {e}"));
                return false;
            }
        }
        true
    }

    /// A captured frame shows the whole scene (PERF-01-103): every hand-over in flight,
    /// and every scene the app made while one ran, is finished before it is drawn, at the same
    /// tick. How much of a reload was in its renderer depended on how fast the slices went, so
    /// a capture could come from the old renderer still drawing or from a scene half grown.
    fn complete_scene_for_capture(&mut self) -> bool {
        loop {
            if !self.finish_handover(true) || !self.hand_scene() {
                return false;
            }
            if !self.scene_job {
                return true;
            }
        }
    }

    /// Finish a scene hand-over now, because this frame draws the 3-D scene and needs the whole
    /// renderer (PERF-01-SCENE-47). A same-map reload's build keeps the old renderer whole
    /// ([`HandoverStep::Drawing`]): the frame draws with it and the hand-over finishes later,
    /// unless the frame must be `complete`.
    fn finish_handover(&mut self, complete: bool) -> bool {
        if !self.scene_job {
            return true;
        }
        let at = std::time::Instant::now();
        loop {
            let step = match self.render.as_mut() {
                Some(render) => render.scene_step(true),
                None => return true,
            };
            match step {
                Ok(HandoverStep::Done(done)) => {
                    self.scene_job = false;
                    if self.profile.is_some() {
                        eprintln!(
                            "profile: hand-over finished in a 3-D frame after {:.1} ms",
                            ms_since(at)
                        );
                    }
                    self.scene_handed_over(done);
                    return true;
                }
                // The old renderer is whole and drawing this same map: let the frame go.
                Ok(HandoverStep::Drawing) if !complete => return true,
                // The build is on its own thread: this one waits for it.
                Ok(HandoverStep::Drawing) => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Ok(HandoverStep::Busy) => {}
                Err(e) => {
                    self.failure = Some(format!("scene change: {e}"));
                    return false;
                }
            }
        }
    }

    /// Book a finished hand-over: the app learns how many textures the renderer holds, and a
    /// rebuilt renderer needs its effects pass again.
    fn scene_handed_over(&mut self, done: SceneDone) {
        if done.rejected {
            self.app.scene_rejected();
            return;
        }
        if self.profile.is_some() {
            eprintln!(
                "profile: scene change, renderer {} in {:.1} ms",
                if done.extended { "extended" } else { "rebuilt" },
                done.ms
            );
        }
        self.app.scene_extended(done.extended);
        self.app.scene_uploaded(done.textures);
        if !done.extended {
            self.effect_art = None;
        }
    }

    /// One redraw: the render half's finished frames, the app's frame, and its hand-over.
    /// Carry out a window request of the settings (r70): the mode, the size when windowed, the
    /// present mode. Borderless and fullscreen cover the monitor, so the size applies when the
    /// window goes back to windowed.
    fn apply_window_request(&mut self) {
        let harness = HARNESS_SIZE.lock().ok().and_then(|mut slot| slot.take());
        if let (Some((width, height)), Some(screen)) = (harness, self.screen.as_ref()) {
            // The size the window keeps from here on (`WindowEvent::Resized` restores it).
            self.harness_size = Some((width, height));
            let _ = screen
                .window
                .request_inner_size(winit::dpi::PhysicalSize::new(width, height));
        }
        let Some(request) = take_window_request() else {
            return;
        };
        if let Some(screen) = self.screen.as_ref() {
            match request.mode {
                WindowMode::Windowed => {
                    screen.window.set_fullscreen(None);
                    let _ = screen
                        .window
                        .request_inner_size(winit::dpi::PhysicalSize::new(
                            request.size.0.max(1),
                            request.size.1.max(1),
                        ));
                }
                WindowMode::Borderless | WindowMode::Fullscreen => {
                    screen
                        .window
                        .set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
                }
            }
        }
        if let Some(render) = self.render.as_mut() {
            render.set_vsync(request.vsync);
        }
    }

    /// The window's share of a hand-over: it comes to the front and presents with vsync again,
    /// as a game window does.
    fn take_handover(&mut self) {
        if !HANDOVER_DUE.swap(false, Ordering::Relaxed) {
            return;
        }
        if let Some(screen) = self.screen.as_ref() {
            screen.window.focus_window();
        }
        if let Some(render) = self.render.as_mut() {
            render.set_vsync(true);
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let redraw_started = std::time::Instant::now();
        let mut laps: Vec<(&'static str, f64)> = Vec::new();
        let mut spent = 0.0;
        macro_rules! lap {
            ($name:expr) => {
                if self.profile.is_some() {
                    let now = ms_since(redraw_started);
                    laps.push(($name, now - spent));
                    spent = now;
                }
            };
        }
        self.apply_window_request();
        self.take_handover();
        self.drain();
        lap!("drain");
        if !self.hand_scene() {
            event_loop.exit();
            return;
        }
        lap!("hand_scene");
        if let Some(art) = self.app.effect_art() {
            // Attach only when the art changed (perf-r47): the app offers it every frame, and a
            // command to the render half queues behind the frame it is drawing.
            let attached = self
                .effect_art
                .as_ref()
                .is_some_and(|a| Arc::ptr_eq(a, &art));
            if !attached {
                if let Some(render) = self.render.as_mut() {
                    render.effects(Arc::clone(&art));
                }
                self.effect_art = Some(art);
            }
        }
        let viewport = self.viewport();
        let app_started = std::time::Instant::now();
        let frame = self.app.frame(viewport);
        let app_ms = ms_since(app_started);
        lap!("app");
        let mut pose_wait_ms = self.last_pose_ms;
        let capture = self.app.capture_request();
        let thumbnail = self.app.thumbnail_wanted();
        let veil = self.app.fog_veil();
        let gushes = crate::wind::take_orders();
        let tick_budget = frame_tick_budget();
        let LiveFrame {
            camera,
            transforms,
            mesh_updates,
            title,
            overlay,
            image_patch,
            hud,
            marks,
            top,
            menu,
            pointer_lock,
            cursor,
            target_cursor,
            day_fraction,
            fog_shift,
            shadow_half,
            shadow_focus,
            effects,
            fades,
            looks,
            splashes,
            ground_marks,
            sea,
            clock,
            weather,
            weather_hold,
            weather_transition,
            tick,
            cloth_clock,
            weather_origin,
            precipitation,
            sim_weather,
            silhouette,
            pace,
        } = frame;
        if let Some(title) = &title {
            if let Some(screen) = self.screen.as_mut() {
                if *title != screen.title {
                    screen.window.set_title(title);
                    screen.title.clone_from(title);
                }
            }
        }
        if let Some(image) = overlay {
            // No 3-D frame is drawn: the gushes wait on the render half's list.
            crate::wind::admit(gushes);
            // A whole 2-D frame: drawn and presented by the render half, now. It is a frame like
            // any other - the loading screen and the menus are what the profile must show a
            // map change's cost against (PERF-01-SCENE-47).
            let present_started = std::time::Instant::now();
            let (capture_done, thumb) = self
                .render
                .as_mut()
                .map(|render| {
                    render.image(
                        &image,
                        image_patch.as_ref(),
                        marks.as_ref(),
                        thumbnail,
                        capture,
                    )
                })
                .unwrap_or((None, None));
            // The picture waited behind every 3-D frame sent before it: book those first.
            self.drain();
            if let Some((path, result)) = capture_done {
                self.app.capture_done(&path, result);
            }
            if let Some(thumb) = thumb {
                self.app.thumbnail_taken(thumb);
            }
            let done = FrameDone {
                app_ms,
                f_hud: ms_since(present_started),
                redraw_ms: ms_since(redraw_started),
                pose_ms: pose_wait_ms,
                ..FrameDone::default()
            };
            self.book(done, viewport);
        } else {
            // The 3-D scene needs the whole renderer: a hand-over still in flight is finished
            // here (only a visible 3-D frame does this; the loading screen's slices never do).
            // On the harness's fixed clock no frame draws with the old renderer of a same-map
            // reload: which frame the rebuilt one took over at was the build's wall time, and
            // what it does not take over then differed in a later capture (PERF-01-R26).
            let whole = if capture.is_some() {
                self.complete_scene_for_capture()
            } else {
                self.finish_handover(tick_budget > 0)
            };
            if !whole {
                event_loop.exit();
                return;
            }
            let pose = PoseInput {
                camera,
                transforms,
                silhouette,
                day_fraction,
                weather,
                weather_hold,
                weather_transition,
                tick,
                cloth_clock,
                weather_origin,
                clock,
                sea,
                precipitation,
                sim_weather,
                pace,
                veil,
                gushes,
                tick_budget,
            };
            let drawn = {
                let pose_started = std::time::Instant::now();
                let drawn = self.render.as_mut().and_then(|render| render.pose(pose));
                pose_wait_ms = ms_since(pose_started);
                drawn
            };
            let Some(drawn) = drawn else {
                self.failure = Some("the render thread stopped".to_string());
                event_loop.exit();
                return;
            };
            let late = self.app.late_mesh_updates(&drawn);
            // The HUD's picture is the app's own surface, revised in place: the box the render
            // half's next upload will read is copied into a window buffer, so the app may paint
            // the next revision while this frame uploads (perf-r47).
            let threaded = self.render.as_ref().is_some_and(RenderClient::is_threaded);
            let hud = match hud {
                Some(layer) if threaded && hud_freeze() => {
                    let slot = self.hud_slot;
                    self.hud_slot ^= 1;
                    match self.hud_scratch.get_mut(slot) {
                        Some(scratch) => Some(layer.frozen(self.hud_rev, scratch)),
                        None => Some(layer),
                    }
                }
                hud => hud,
            };
            let menu = match menu {
                Some(layer) if threaded && hud_freeze() => {
                    let slot = self.menu_slot;
                    self.menu_slot ^= 1;
                    match self.menu_scratch.get_mut(slot) {
                        Some(scratch) => Some(layer.frozen(self.menu_rev, scratch)),
                        None => Some(layer),
                    }
                }
                menu => menu,
            };
            let mut job = FrameJob {
                effects,
                fades,
                looks,
                splashes,
                ground_marks,
                fog_shift,
                shadow_half,
                shadow_focus,
                mesh_updates,
                hud,
                marks,
                top,
                menu,
                capture,
                thumbnail,
                app_ms,
                tick_budget,
            };
            job.mesh_updates.extend(late);
            if let Some(render) = self.render.as_mut() {
                for done in render.frame(job) {
                    self.book(done, viewport);
                }
            }
        }
        lap!("draw");
        self.last_pose_ms = pose_wait_ms;
        self.last_redraw_ms = ms_since(redraw_started);
        if self.last_redraw_ms > 200.0 && self.profile.is_some() {
            let parts = laps
                .iter()
                .map(|(n, ms)| format!("{n} {ms:.1}"))
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!(
                "profile: slow redraw {:.1} ms [ {parts}, rest {:.1} ]",
                self.last_redraw_ms,
                self.last_redraw_ms - spent
            );
        }
        self.set_pointer_lock(pointer_lock);
        if self.vram_first_frame {
            self.vram_first_frame = false;
        }
        // The window's own pointer shows the picture the app chose (I8).
        let want = cursor
            .as_ref()
            .filter(|_| hardware_cursor())
            .map(|image| image.key);
        if want != self.shown_cursor {
            let built = cursor.as_ref().and_then(|image| {
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    self.cursors.entry(image.key)
                {
                    let source = winit::window::CustomCursor::from_rgba(
                        image.rgba.as_ref().clone(),
                        image.width,
                        image.height,
                        image.hotspot.0,
                        image.hotspot.1,
                    )
                    .map_err(|e| {
                        eprintln!("sf-render: cursor picture {} refused: {e}", image.key);
                    })
                    .ok()?;
                    slot.insert(event_loop.create_custom_cursor(source));
                }
                self.cursors.get(&image.key).cloned()
            });
            if let Some(screen) = self.screen.as_mut() {
                match (want, built) {
                    (Some(key), Some(cursor)) => {
                        screen.window.set_cursor(cursor);
                        self.shown_cursor = Some(key);
                    }
                    _ => {
                        screen.window.set_cursor(winit::window::CursorIcon::Default);
                        self.shown_cursor = None;
                    }
                }
            }
        }
        if let Some(screen) = self.screen.as_mut() {
            if screen.target_cursor != target_cursor {
                screen.target_cursor = target_cursor;
                // The app composes its own cursor while the flag is set (the software path,
                // UI-01-35): the system pointer hides.
                screen.window.set_cursor_visible(!target_cursor);
            }
        }
        self.frames = self.frames.saturating_add(1);
        let done = self.max_frames.is_some_and(|m| self.frames >= m);
        if done || self.app.wants_exit() {
            event_loop.exit();
        } else if let Some(screen) = self.screen.as_ref() {
            screen.window.request_redraw();
        }
    }
}
/// one instance holds at a load step, so a streaming and a non-streaming load compare directly.
fn vram_log(device: &wgpu::Device, step: &str) {
    if std::env::var_os("OPENFORCE_VRAM_LOG").is_none() {
        return;
    }
    match crate::vram::DeviceVram::of(device) {
        Some(vram) => eprintln!(
            "vram [{step}]: {:.1} MiB allocated, {:.1} MiB reserved | {}",
            crate::vram::mib(vram.allocated),
            crate::vram::mib(vram.reserved),
            vram.lines().join(" | ")
        ),
        None => eprintln!("vram [{step}]: no allocator report"),
    }
}

/// Read and upload the textures `scene` carries without pixels (a streaming load), one file at
/// a time, into the placeholders `state`'s renderer made for them. Every renderer the window
/// builds or extends needs this: the first one and each scene change.
fn upload_streamed(state: &RenderHost, scene: &Scene, art: Option<&crate::art::Art>) {
    let streamed = streamed_textures(scene);
    if streamed == 0 {
        return;
    }
    let upload_started = std::time::Instant::now();
    let uploader = |name: &str| {
        let art = art?;
        match art.source_bytes(name) {
            Ok(crate::texture_source::Fetched::Raw(bytes)) => Some(bytes),
            Ok(crate::texture_source::Fetched::Blocks(blocks)) => {
                sf_image::blocks_to_ktx2(&blocks, 3).ok()
            }
            Err(_) => None,
        }
    };
    let bytes = state.renderer.upload_released(
        &state.context.device,
        &state.context.queue,
        scene,
        &uploader,
    );
    if state.profile {
        eprintln!(
            "profile: {streamed} streamed textures, {:.1} MiB uploaded in {:.1} ms",
            bytes as f64 / (1024.0 * 1024.0),
            ms_since(upload_started)
        );
    }
    vram_log(&state.context.device, "streamed upload done");
}

fn streamed_textures(scene: &Scene) -> usize {
    scene
        .textures
        .iter()
        .filter(|t| t.pixels_released() && t.width > 0)
        .count()
}

fn centre_of(size: winit::dpi::PhysicalSize<u32>) -> PhysicalPosition<f64> {
    PhysicalPosition::new(f64::from(size.width) / 2.0, f64::from(size.height) / 2.0)
}

impl ApplicationHandler for Host<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.screen.is_some() {
            return;
        }
        let scene = self.initial_scene.take().unwrap_or_else(Scene::empty);
        match build_state(event_loop, self.options, scene) {
            Ok((screen, mut host)) => {
                self.adapter = host.context.description();
                // The first scene of a streaming load (PERF-01-RAM) has no pixels either: they
                // are read and uploaded now, as at a scene change (round 46: the first renderer
                // used to keep its placeholders, a white portrait and no objects).
                let art = self.app.texture_art();
                upload_streamed(&host, &host.scene, art.as_ref());
                // The scene's pixels are on the GPU now; the app's live scene keeps only its
                // identities (RENDER-01-22: the process held two full copies of Greyfell's
                // 617.5 MiB of textures).
                host.renderer.release_texture_data(&mut host.scene);
                self.app.scene_uploaded(host.scene.textures.len());
                self.render = Some(RenderClient::new(host));
                self.profile = std::env::var_os("OPENFORCE_PROFILE").map(|_| Profile::new());
                open_frame_log();
                if hidden_window() {
                    // An invisible window is sent no paint events, so the frames are driven by
                    // the loop itself (`about_to_wait`).
                    event_loop.set_control_flow(winit::event_loop::ControlFlow::Poll);
                }
                screen.window.request_redraw();
                self.screen = Some(screen);
            }
            Err(e) => {
                self.failure = Some(format!("create window: {e}"));
                event_loop.exit();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // A hidden window gets no `RedrawRequested`: draw the next frame from here.
        if hidden_window() && self.screen.is_some() {
            self.redraw(event_loop);
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        // The raw travel of a held pointer is the camera drag's input (INPUT-01-24).
        let DeviceEvent::MouseMotion { delta } = event else {
            return;
        };
        if self.lock == PointerLock::Free || inject_only() {
            return;
        }
        if self.screen.is_none() {
            return;
        }
        let viewport = self.viewport();
        self.app.event(
            LiveEvent::Motion {
                dx: delta.0 as f32,
                dy: delta.1 as f32,
            },
            viewport,
        );
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(screen) = self.screen.as_mut() else {
            return;
        };
        let viewport = screen.viewport();
        if inject_only()
            && matches!(
                event,
                WindowEvent::Focused(_)
                    | WindowEvent::CursorMoved { .. }
                    | WindowEvent::CursorLeft { .. }
                    | WindowEvent::MouseInput { .. }
                    | WindowEvent::MouseWheel { .. }
                    | WindowEvent::KeyboardInput { .. }
            )
        {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                if self.app.ignores_close_request() {
                    // An unattended run: recorded, not obeyed (the scenario's own end closes it).
                    eprintln!("sf-render: window close request ignored (unattended run)");
                } else {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                // The harness keeps the size it asked for: something (the start-up info, a
                // window-manager gesture) that maximised the window is undone.
                if window_physical() && !self.options.fullscreen {
                    if screen.window.is_maximized() {
                        screen.window.set_maximized(false);
                    }
                    let (width, height) = self
                        .harness_size
                        .unwrap_or((self.options.width, self.options.height));
                    let wanted = winit::dpi::PhysicalSize::new(width, height);
                    if size != wanted && screen.restore_left > 0 {
                        // A window that lost its size (a desktop change, another window's snap)
                        // gets it back, a few tries only: the captures need the exact surface.
                        screen.restore_left -= 1;
                        let _ = screen.window.request_inner_size(wanted);
                    }
                }
                if size.width > 0 && size.height > 0 {
                    if let Some(render) = self.render.as_mut() {
                        let (width, height) = render.resize(size.width, size.height);
                        screen.width = width;
                        screen.height = height;
                    }
                }
            }
            WindowEvent::Focused(focused) => self.app.event(LiveEvent::Focus(focused), viewport),
            WindowEvent::CursorMoved { position, .. } => {
                // Held, the pointer reports only the warp to its place: the raw travel is the
                // app's input then (`LiveEvent::Motion`).
                if self.lock == PointerLock::Free {
                    let (px, py) = (position.x as f32, position.y as f32);
                    self.cursor = (px, py);
                    self.app.event(LiveEvent::Cursor { x: px, y: py }, viewport);
                }
            }
            WindowEvent::CursorLeft { .. } => self.app.event(LiveEvent::CursorLeft, viewport),
            WindowEvent::MouseInput {
                state: s, button, ..
            } => {
                let button = match button {
                    MouseButton::Left => Some(LiveButton::Left),
                    MouseButton::Middle => Some(LiveButton::Middle),
                    MouseButton::Right => Some(LiveButton::Right),
                    _ => None,
                };
                if let Some(button) = button {
                    // A button message carries no position, and the system delivers a button
                    // ahead of a pending move: a quick stroke pressed and released at positions
                    // the app had not been told yet (O5-18). The press and the release are read
                    // at the pointer's real place.
                    if self.lock == PointerLock::Free {
                        let real = os_pointer_in_window(&screen.window);
                        if let Some((px, py)) = pointer_to_report(self.cursor, real) {
                            self.cursor = (px, py);
                            self.app.event(LiveEvent::Cursor { x: px, y: py }, viewport);
                        }
                    }
                    self.app.event(
                        LiveEvent::Button {
                            button,
                            pressed: s == ElementState::Pressed,
                        },
                        viewport,
                    );
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                self.app.event(LiveEvent::Wheel(notches), viewport);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    if let Some(text) = event.text.as_ref() {
                        for c in text.chars().filter(|c| !c.is_control()) {
                            self.app.event(LiveEvent::Text(c), viewport);
                        }
                    }
                }
                if event.repeat {
                    return;
                }
                // The scancode first; a layout or a remote session that reports none (an
                // unidentified key) still gets its letters through the logical key.
                let key = match event.physical_key {
                    PhysicalKey::Code(code) => live_key(code),
                    PhysicalKey::Unidentified(_) => live_key_logical(&event.logical_key),
                };
                if let Some(key) = key {
                    self.app.event(
                        LiveEvent::Key {
                            key,
                            pressed: event.state == ElementState::Pressed,
                        },
                        viewport,
                    );
                }
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }
}

/// The pointer's place in the window's client area right now, read from the system instead of
/// from the last move event (winit's Windows button events carry no position).
#[cfg(windows)]
fn os_pointer_in_window(window: &winit::window::Window) -> Option<(f32, f32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let origin = window.inner_position().ok()?;
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: `GetCursorPos` writes one POINT through a valid pointer.
    let ok = unsafe { GetCursorPos(&mut at) };
    (ok != 0).then_some((at.x as f32 - origin.x as f32, at.y as f32 - origin.y as f32))
}

/// The position a button event must report first: the real pointer place when the app's last
/// known one differs (a move still queued behind the button), nothing when they agree.
fn pointer_to_report(known: (f32, f32), real: Option<(f32, f32)>) -> Option<(f32, f32)> {
    real.filter(|r| *r != known)
}

#[cfg(not(windows))]
fn os_pointer_in_window(_window: &winit::window::Window) -> Option<(f32, f32)> {
    None
}

/// The keys the live view reads, by what the key types, for a key without a scancode.
fn live_key_logical(key: &Key) -> Option<LiveKey> {
    Some(match key {
        Key::Named(NamedKey::ArrowUp) => LiveKey::Up,
        Key::Named(NamedKey::ArrowDown) => LiveKey::Down,
        Key::Named(NamedKey::ArrowLeft) => LiveKey::Left,
        Key::Named(NamedKey::ArrowRight) => LiveKey::Right,
        Key::Named(NamedKey::PageUp) => LiveKey::PageUp,
        Key::Named(NamedKey::PageDown) => LiveKey::PageDown,
        Key::Named(NamedKey::Escape) => LiveKey::Escape,
        Key::Named(NamedKey::Space) => LiveKey::Space,
        Key::Named(NamedKey::F5) => LiveKey::F5,
        Key::Named(NamedKey::F9) => LiveKey::F9,
        Key::Named(NamedKey::F10) => LiveKey::F10,
        Key::Named(NamedKey::Enter) => LiveKey::Enter,
        Key::Named(NamedKey::Backspace) => LiveKey::Backspace,
        Key::Named(NamedKey::Shift) => LiveKey::Shift,
        Key::Named(NamedKey::Control) => LiveKey::Ctrl,
        Key::Named(NamedKey::Insert) => LiveKey::Insert,
        Key::Named(NamedKey::Alt) => LiveKey::Alt,
        Key::Named(NamedKey::Tab) => LiveKey::Tab,
        Key::Named(NamedKey::Home) => LiveKey::Home,
        Key::Named(NamedKey::End) => LiveKey::End,
        Key::Named(NamedKey::Delete) => LiveKey::Delete,
        Key::Named(NamedKey::Pause) => LiveKey::Pause,
        Key::Named(NamedKey::F1) => LiveKey::F1,
        Key::Named(NamedKey::F2) => LiveKey::F2,
        Key::Named(NamedKey::F3) => LiveKey::F3,
        Key::Named(NamedKey::F4) => LiveKey::F4,
        Key::Named(NamedKey::F6) => LiveKey::F6,
        Key::Named(NamedKey::F7) => LiveKey::F7,
        Key::Named(NamedKey::F8) => LiveKey::F8,
        Key::Named(NamedKey::F11) => LiveKey::F11,
        Key::Named(NamedKey::F12) => LiveKey::F12,
        Key::Character(text) => match text.to_ascii_lowercase().as_str() {
            "w" => LiveKey::W,
            "a" => LiveKey::A,
            "s" => LiveKey::S,
            "d" => LiveKey::D,
            "q" => LiveKey::Q,
            "e" => LiveKey::E,
            "i" => LiveKey::I,
            "b" => LiveKey::B,
            "c" => LiveKey::C,
            "f" => LiveKey::F,
            "g" => LiveKey::G,
            "h" => LiveKey::H,
            "j" => LiveKey::J,
            "k" => LiveKey::K,
            "l" => LiveKey::L,
            "m" => LiveKey::M,
            "n" => LiveKey::N,
            "o" => LiveKey::O,
            "p" => LiveKey::P,
            "r" => LiveKey::R,
            "t" => LiveKey::T,
            "u" => LiveKey::U,
            "v" => LiveKey::V,
            "x" => LiveKey::X,
            "y" => LiveKey::Y,
            "z" => LiveKey::Z,
            d => match d.chars().next().and_then(|c| c.to_digit(10)) {
                Some(n) if d.len() == 1 => LiveKey::Digit(u8::try_from(n).unwrap_or(0)),
                _ => return None,
            },
        },
        _ => return None,
    })
}

fn live_key(code: KeyCode) -> Option<LiveKey> {
    Some(match code {
        KeyCode::ArrowUp => LiveKey::Up,
        KeyCode::ArrowDown => LiveKey::Down,
        KeyCode::ArrowLeft => LiveKey::Left,
        KeyCode::ArrowRight => LiveKey::Right,
        KeyCode::KeyW => LiveKey::W,
        KeyCode::KeyA => LiveKey::A,
        KeyCode::KeyS => LiveKey::S,
        KeyCode::KeyD => LiveKey::D,
        KeyCode::KeyQ => LiveKey::Q,
        KeyCode::KeyE => LiveKey::E,
        KeyCode::KeyI => LiveKey::I,
        KeyCode::PageUp => LiveKey::PageUp,
        KeyCode::PageDown => LiveKey::PageDown,
        KeyCode::Escape => LiveKey::Escape,
        KeyCode::Space => LiveKey::Space,
        KeyCode::F5 => LiveKey::F5,
        KeyCode::F9 => LiveKey::F9,
        KeyCode::F10 => LiveKey::F10,
        KeyCode::Enter | KeyCode::NumpadEnter => LiveKey::Enter,
        KeyCode::Backspace => LiveKey::Backspace,
        KeyCode::Digit1 => LiveKey::Digit(1),
        KeyCode::Digit2 => LiveKey::Digit(2),
        KeyCode::Digit3 => LiveKey::Digit(3),
        KeyCode::Digit4 => LiveKey::Digit(4),
        KeyCode::Digit5 => LiveKey::Digit(5),
        KeyCode::Digit6 => LiveKey::Digit(6),
        KeyCode::Digit7 => LiveKey::Digit(7),
        KeyCode::Digit8 => LiveKey::Digit(8),
        KeyCode::Digit9 => LiveKey::Digit(9),
        KeyCode::Digit0 => LiveKey::Digit(0),
        KeyCode::ShiftLeft | KeyCode::ShiftRight => LiveKey::Shift,
        KeyCode::ControlLeft | KeyCode::ControlRight => LiveKey::Ctrl,
        KeyCode::Insert => LiveKey::Insert,
        KeyCode::AltLeft | KeyCode::AltRight => LiveKey::Alt,
        KeyCode::Tab => LiveKey::Tab,
        KeyCode::Home => LiveKey::Home,
        KeyCode::End => LiveKey::End,
        KeyCode::Delete => LiveKey::Delete,
        KeyCode::Pause => LiveKey::Pause,
        KeyCode::KeyB => LiveKey::B,
        KeyCode::KeyC => LiveKey::C,
        KeyCode::KeyF => LiveKey::F,
        KeyCode::KeyG => LiveKey::G,
        KeyCode::KeyH => LiveKey::H,
        KeyCode::KeyJ => LiveKey::J,
        KeyCode::KeyK => LiveKey::K,
        KeyCode::KeyL => LiveKey::L,
        KeyCode::KeyM => LiveKey::M,
        KeyCode::KeyN => LiveKey::N,
        KeyCode::KeyO => LiveKey::O,
        KeyCode::KeyP => LiveKey::P,
        KeyCode::KeyR => LiveKey::R,
        KeyCode::KeyT => LiveKey::T,
        KeyCode::KeyU => LiveKey::U,
        KeyCode::KeyV => LiveKey::V,
        KeyCode::KeyX => LiveKey::X,
        KeyCode::KeyY => LiveKey::Y,
        KeyCode::KeyZ => LiveKey::Z,
        KeyCode::F1 => LiveKey::F1,
        KeyCode::F2 => LiveKey::F2,
        KeyCode::F3 => LiveKey::F3,
        KeyCode::F4 => LiveKey::F4,
        KeyCode::F6 => LiveKey::F6,
        KeyCode::F7 => LiveKey::F7,
        KeyCode::F8 => LiveKey::F8,
        KeyCode::F11 => LiveKey::F11,
        KeyCode::F12 => LiveKey::F12,
        KeyCode::Numpad0 => LiveKey::Numpad(0),
        KeyCode::Numpad1 => LiveKey::Numpad(1),
        KeyCode::Numpad2 => LiveKey::Numpad(2),
        KeyCode::Numpad3 => LiveKey::Numpad(3),
        KeyCode::Numpad4 => LiveKey::Numpad(4),
        KeyCode::Numpad5 => LiveKey::Numpad(5),
        KeyCode::Numpad6 => LiveKey::Numpad(6),
        KeyCode::Numpad7 => LiveKey::Numpad(7),
        KeyCode::Numpad8 => LiveKey::Numpad(8),
        KeyCode::Numpad9 => LiveKey::Numpad(9),
        KeyCode::NumpadAdd => LiveKey::NumpadPlus,
        KeyCode::NumpadSubtract => LiveKey::NumpadMinus,
        KeyCode::NumpadMultiply => LiveKey::NumpadStar,
        _ => return None,
    })
}

fn build_state(
    event_loop: &ActiveEventLoop,
    options: &WindowOptions,
    scene: Scene,
) -> R<(Screen, RenderHost)> {
    let attributes = Window::default_attributes().with_title(options.title.clone());
    // `OPENFORCE_WINDOW_PHYSICAL`: the size is in device pixels whatever the display's scale (the
    // test harness wants the same surface on every machine).
    let physical = window_physical();
    let attributes = if physical {
        // A harness window is exactly its client area: no decorations for a window manager to
        // fit (or a taskbar to shave), so several scenario windows side by side all keep the
        // size the scenario asked for — the captures are compared at that size.
        attributes
            .with_inner_size(winit::dpi::PhysicalSize::new(options.width, options.height))
            .with_decorations(false)
    } else {
        attributes.with_inner_size(LogicalSize::new(
            f64::from(options.width),
            f64::from(options.height),
        ))
    };
    // An injected scenario run opens behind whatever the person is working in.
    let attributes = attributes.with_active(!inject_only());
    // A live playtest session can run with no window on the desktop at all (`OPENFORCE_HIDDEN=1`,
    // `docs/TESTING.md`): the window is created invisible and still renders and reads back.
    let attributes = attributes.with_visible(!hidden_window());
    let window = Arc::new(
        event_loop
            .create_window(attributes)
            .map_err(|e| err(ErrorKind::Io, format!("create window: {e}")))?,
    );
    window_opened();
    // `OPENFORCE_WINDOW_AT=x,y`: the window's top-left corner in desktop pixels, so two windows
    // of a multiplayer review (`mp_prev`) lie side by side instead of on top of each other.
    if let Some((x, y)) = window_at() {
        window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
    }
    if options.fullscreen {
        // Borderless over the current monitor: a review/demo run is judged at the display's own
        // resolution, not at a window's. The surface then reports the monitor's size.
        window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
    }
    if window_physical() && !options.fullscreen {
        // The test harness wants the size it asked for even when the start-up info of the
        // process maximises its first window.
        window.set_maximized(false);
        let _ =
            window.request_inner_size(winit::dpi::PhysicalSize::new(options.width, options.height));
    }
    let size = window.inner_size();
    let boot_trace = std::env::var_os("OPENFORCE_PROFILE").is_some();
    let boot_began = std::time::Instant::now();
    let Some(context) = GpuContext::create()? else {
        return Err(err(
            ErrorKind::Unsupported,
            "no wgpu adapter is available on this machine",
        ));
    };
    if boot_trace {
        eprintln!(
            "profile: boot, window opened; adapter and device ready in {:.1} ms ({})",
            boot_began.elapsed().as_secs_f64() * 1000.0,
            context.description()
        );
    }
    let surface = context
        .instance
        .create_surface(window.clone())
        .map_err(|e| err(ErrorKind::Io, format!("create surface: {e}")))?;
    let capabilities = surface.get_capabilities(&context.adapter);
    // The surface the setting asks for (RENDER-02, hdr-r51): the SDR swap chain, exactly as
    // before HDR existed, or a linear float / PQ one on a display that offers it.
    let setting = hdr_setting();
    let setup = choose_surface(&capabilities, setting);
    let format = setup.format;
    let max = context.device.limits().max_texture_dimension_2d.max(1);
    let (width, height) = (size.width.clamp(1, max), size.height.clamp(1, max));
    // COPY_SRC lets the test harness read the shown picture back, where the surface offers it.
    let can_capture = capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC);
    let config = wgpu::SurfaceConfiguration {
        usage: if can_capture {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        },
        format,
        color_space: setup.color_space,
        width,
        height,
        present_mode: present_mode(&capabilities),
        alpha_mode: capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto),
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&context.device, &config);
    // Lighting Extreme's bounce and tone curve need the linear picture too (xlight35).
    let bloom = crate::quality::bloom() || crate::quality::extreme_lights();
    let hdr = if setup.hdr || bloom {
        // An HDR surface maps the linear scene to the paper white; the bloom on an SDR surface uses
        // the same linear path at white 1.0, which is then exactly the picture the direct draw
        // would have made.
        let (encoding, levels, hdr) = if setup.hdr {
            let display = surface.display_hdr_info(&context.adapter);
            let levels = HdrLevels::of_display(
                &display,
                sf_config::f32(sf_config::render::HDR_PAPER_WHITE_NITS),
            );
            eprintln!(
                "sf-render: window surface {format:?} {:?} (HDR, {}), paper white {} nits, peak {} nits",
                setup.color_space,
                HdrEncoding::of(setup.color_space).label(),
                levels.paper_white_nits,
                levels.peak_nits
            );
            (HdrEncoding::of(setup.color_space), levels, true)
        } else {
            eprintln!(
                "sf-render: window surface {format:?} sRGB (SDR; HDR setting {}), bloom, paper white {} nits",
                setting.name(),
                sf_config::f32(sf_config::render::HDR_PAPER_WHITE_NITS)
            );
            // 80 nits is 1.0 in the pass's scRGB units: the scene goes to the surface unchanged.
            (
                HdrEncoding::Scrgb,
                HdrLevels::at_paper_white(crate::gpu::SCRGB_WHITE_NITS),
                false,
            )
        };
        Some(HdrTarget::new(
            &context, format, encoding, levels, width, height, hdr,
        ))
    } else {
        eprintln!(
            "sf-render: window surface {format:?} sRGB (SDR; HDR setting {}), paper white {} nits",
            setting.name(),
            sf_config::f32(sf_config::render::HDR_PAPER_WHITE_NITS)
        );
        None
    };
    let render_format = hdr
        .as_ref()
        .map_or(format, |_| wgpu::TextureFormat::Rgba16Float);
    // Where the UI draws: the linear image on an HDR surface (the present pass maps it), the
    // swap-chain image itself on an SDR one.
    let ui_format = if hdr.as_ref().is_some_and(|t| t.hdr) {
        wgpu::TextureFormat::Rgba16Float
    } else {
        format
    };
    eprintln!(
        "sf-render: post ao {} bloom {} (scene {render_format:?}, ui {ui_format:?}, linear {})",
        crate::quality::ao(),
        crate::quality::bloom(),
        hdr.is_some()
    );
    if boot_trace {
        eprintln!(
            "profile: boot, surface configured at {:.1} ms",
            boot_began.elapsed().as_secs_f64() * 1000.0
        );
    }
    let renderer = GpuRenderer::new(&context, &scene, render_format)?;
    if boot_trace {
        eprintln!(
            "profile: boot, first renderer built at {:.1} ms",
            boot_began.elapsed().as_secs_f64() * 1000.0
        );
    }
    let depth = create_depth(&context.device, width, height);
    let screen = Screen {
        window,
        width,
        height,
        restore_left: 3,
        target_cursor: false,
        title: options.title.clone(),
    };
    let host = RenderHost {
        surface,
        context,
        renderer,
        scene,
        config,
        depth,
        render_format,
        ui_format,
        hdr,
        presenter: None,
        profile: std::env::var_os("OPENFORCE_PROFILE").is_some(),
        effect_art: None,
        capture_to: None,
        thumb_wanted: false,
        can_capture,
        first_frame: true,
        pending: None,
        rejected: false,
    };
    Ok((screen, host))
}

/// Whether `OPENFORCE_INJECT_ONLY` is set (read once): a scenario run whose input is injected
/// into the app. Such a window never touches the machine's pointer or focus: it opens without
/// taking the foreground, never warps or hides the real cursor for a captured look, and drops the
/// operating system's own pointer, key and focus events (the driver supplies every one, so a
/// real mouse moving over the window cannot leak into a run).
fn inject_only() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !handed_over() && *ON.get_or_init(|| std::env::var_os("OPENFORCE_INJECT_ONLY").is_some())
}

/// Whether `OPENFORCE_HIDDEN` is set to something other than empty or `0` (read once): the window
/// is created invisible (a live playtest session that must not show on the owner's desktop).
fn hidden_window() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("OPENFORCE_HIDDEN").is_some_and(|v| !v.is_empty() && v != "0")
    })
}

/// `OPENFORCE_WINDOW_AT=x,y` (read once): where the window's top-left corner goes, in desktop
/// pixels; `None` when unset or malformed (the window manager places it).
fn window_at() -> Option<(i32, i32)> {
    static AT: std::sync::OnceLock<Option<(i32, i32)>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| {
        let text = std::env::var("OPENFORCE_WINDOW_AT").ok()?;
        let (x, y) = text.split_once(',')?;
        Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
    })
}

/// Whether `OPENFORCE_WINDOW_PHYSICAL` is set (read once): the harness's window size is in device
/// pixels whatever the display's scale.
fn window_physical() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_WINDOW_PHYSICAL").is_some())
}

/// The swap chain's present mode: vsync (`Fifo`), or with `OPENFORCE_NOVSYNC` set the first of
/// `Immediate` and `Mailbox` the surface offers (a measuring run sees the uncapped frame rate).
fn present_mode(capabilities: &wgpu::SurfaceCapabilities) -> wgpu::PresentMode {
    let vsync = window_request().is_none_or(|r| r.vsync);
    present_mode_for(capabilities, vsync)
}

/// The present mode for a vsync choice: `Fifo` with vsync, else the first of `Immediate` and
/// `Mailbox` the surface offers; `OPENFORCE_NOVSYNC` asks for the latter whatever the choice.
fn present_mode_for(capabilities: &wgpu::SurfaceCapabilities, vsync: bool) -> wgpu::PresentMode {
    if vsync && (handed_over() || std::env::var_os("OPENFORCE_NOVSYNC").is_none()) {
        return wgpu::PresentMode::Fifo;
    }
    [wgpu::PresentMode::Immediate, wgpu::PresentMode::Mailbox]
        .into_iter()
        .find(|m| capabilities.present_modes.contains(m))
        .unwrap_or(wgpu::PresentMode::Fifo)
}

/// The capture camera a scenario's `view` step pins (`ex,ey,ez,tx,ty,tz`, renderer space, y
/// up), set by the app for the rest of the run.
static SCENARIO_VIEW: std::sync::Mutex<Option<[f32; 6]>> = std::sync::Mutex::new(None);

/// Pin (or clear) the scenario's capture camera (the app's `view` step).
pub fn set_scenario_view(view: Option<[f32; 6]>) {
    if let Ok(mut slot) = SCENARIO_VIEW.lock() {
        *slot = view;
    }
}

/// The capture camera a scenario's `view` step pins: the app sets it for the run, and the
/// window applies it every frame, so the game's own camera never takes back over (lane
/// clouds-r46: the sky captures were drawn from the game's camera).
pub fn scenario_camera() -> Option<Camera> {
    let v = SCENARIO_VIEW.lock().ok().and_then(|v| *v)?;
    let mut camera = Camera::look_at(
        Vec3::new(v[0], v[1], v[2]),
        Vec3::new(v[3], v[4], v[5]),
        Vec3::Y,
    )
    .with_clip(0.4, 30_000.0);
    camera.fov_y_degrees = 55.0;
    Some(camera)
}

/// `OPENFORCE_VIEW=ex,ey,ez,tx,ty,tz` (renderer space, y up): draw from this eye towards this
/// target instead of the app's camera. A measuring aid: the same spot before and after a change.
fn view_override() -> Option<Camera> {
    let spec = std::env::var("OPENFORCE_VIEW").ok()?;
    let v: Vec<f32> = spec
        .split(',')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    let [ex, ey, ez, tx, ty, tz] = v[..] else {
        return None;
    };
    let mut camera = Camera::look_at(Vec3::new(ex, ey, ez), Vec3::new(tx, ty, tz), Vec3::Y)
        .with_clip(
            sf_config::f32(sf_config::camera::NEAR),
            sf_config::f32(sf_config::camera::FAR),
        );
    camera.fov_y_degrees = 50.0;
    Some(camera)
}

/// `OPENFORCE_HOUR=h` (0..24): draw the world's light, fog and sky at this hour instead of the
/// game clock's. A measuring aid for the day/night captures. A scenario's `hour` step
/// ([`set_day_override`]) changes it mid-run.
pub fn day_override() -> Option<f32> {
    static VALUE: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    let env = *VALUE.get_or_init(|| {
        let hour: f32 = std::env::var("OPENFORCE_HOUR").ok()?.trim().parse().ok()?;
        hour.is_finite().then(|| (hour / 24.0).rem_euclid(1.0))
    });
    if FOLLOW_GAME_DAY.load(Ordering::Relaxed) {
        return None;
    }
    let set = f32::from_bits(OVERRIDE.load(Ordering::Relaxed));
    set.is_finite().then_some(set).or(env)
}

static OVERRIDE: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// Set while a scenario's `hour H run` hands the day back to the game's frames, over both pins.
static FOLLOW_GAME_DAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Draw the day each frame brings, over the `hour` step's pin and `OPENFORCE_HOUR`.
pub fn follow_game_day(on: bool) {
    FOLLOW_GAME_DAY.store(on, Ordering::Relaxed);
}

/// Pin the day hour from here on (the scenario `hour` step); `None` gives the hour back to the
/// boot pin or the game clock.
pub fn set_day_override(hour: Option<f32>) {
    OVERRIDE.store(
        hour.map(|h| (h / 24.0).rem_euclid(1.0))
            .unwrap_or(f32::NAN)
            .to_bits(),
        Ordering::Relaxed,
    );
}

/// `OPENFORCE_CLOCK=s`: pin the clock the water and the clouds move by (the scenario harness
/// sets it, so its captures can be compared with approved ones).
fn clock_override() -> Option<f32> {
    if handed_over() {
        return None;
    }
    static VALUE: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *VALUE.get_or_init(|| {
        let seconds: f32 = std::env::var("OPENFORCE_CLOCK").ok()?.trim().parse().ok()?;
        seconds.is_finite().then_some(seconds)
    })
}

fn create_depth(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render live depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_waits_for_its_own_report_and_keeps_the_earlier_ones() {
        let (tx, rx) = std::sync::mpsc::channel();
        // Two pipelined frames have reported; the capture frame's report comes later.
        tx.send(1).unwrap();
        tx.send(2).unwrap();
        let mut in_flight = 3;
        let render = std::thread::spawn(move || tx.send(3).unwrap());
        assert_eq!(reports_through_last(&rx, &mut in_flight), vec![1, 2, 3]);
        assert_eq!(in_flight, 0);
        render.join().unwrap();
        // A render thread that stopped ends the wait.
        let mut in_flight = 2;
        assert!(reports_through_last(&rx, &mut in_flight).is_empty());
        assert_eq!(in_flight, 0);
    }

    /// The save window draws the kept frame as long as it is open: the game frame's marks and
    /// splashes stay the ones it made, however often that is.
    #[test]
    fn a_kept_frame_drawn_a_hundred_times_lays_no_mark_again() {
        use crate::ground_marks::{Class, Laid, MarkFrame, MarkVertex, Rings};
        let mark = Laid {
            class: Class::Blood,
            at: [4.0, 4.0],
            needs_snow: false,
            end: 60.0,
            vertices: vec![MarkVertex::default(); 3],
        };
        let mut frame = LiveFrame::image(Frame {
            width: 1,
            height: 1,
            rgba8: vec![0; 4],
        });
        frame.ground_marks = Some(MarkFrame {
            now: 1.0,
            fresh: vec![mark],
            ..MarkFrame::default()
        });
        frame.splashes.push((Vec3::ZERO, 1.0));
        let (mut rings, mut splashes) = (Rings::default(), 0);
        let mut draw = |frame: &LiveFrame, rings: &mut Rings| {
            splashes += frame.splashes.len();
            if let Some(marks) = &frame.ground_marks {
                rings.take(marks, |_| false, |_, _| {});
            }
        };
        draw(&frame, &mut rings);
        assert_eq!(rings.counts(), [0, 1, 0]);
        let kept = frame.kept();
        for _ in 0..100 {
            draw(&kept, &mut rings);
        }
        assert_eq!(rings.counts(), [0, 1, 0], "still the one mark");
        assert_eq!(splashes, 1);
    }

    /// The settings' window request (r70): the window carries a request out once, a repeat of
    /// it does nothing, and a different one is carried out again.
    #[test]
    fn a_window_request_is_carried_out_once() {
        window_opened();
        assert_eq!(take_window_request(), None, "nothing asked yet");
        let windowed = WindowRequest {
            mode: WindowMode::Windowed,
            size: (1280, 720),
            vsync: true,
        };
        request_window(windowed);
        assert_eq!(window_request(), Some(windowed));
        assert_eq!(take_window_request(), Some(windowed));
        assert_eq!(
            take_window_request(),
            None,
            "the same request is not repeated"
        );
        let borderless = WindowRequest {
            mode: WindowMode::Borderless,
            vsync: false,
            ..windowed
        };
        request_window(borderless);
        assert_eq!(take_window_request(), Some(borderless));
        // A request made before the window opened is its opening state, not a change.
        window_opened();
        assert_eq!(take_window_request(), None);
    }

    /// vis-gate-r48: a renderer the build worker made carries the effects pass the old one had
    /// once it is swapped in, whatever order the window's `Effects` command came in.
    #[test]
    fn a_rebuilt_renderer_keeps_the_effects_pass() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let scene = Scene::empty();
        let art = crate::effects::EffectArt::default();
        let mut live = GpuRenderer::new(&context, &scene, format).unwrap();
        live.attach_effects(&context, &art).unwrap();
        assert!(live.has_effects());
        // The build worker's renderer comes without one.
        let built = GpuRenderer::new(&context, &scene, format).unwrap();
        assert!(!built.has_effects());
        swap_in_rebuilt(&context, &mut live, built, Some(&art), None, false, &[]);
        assert!(live.has_effects(), "the rebuilt renderer drew no effect");
        // Before the art ever arrived there is nothing to attach.
        let built = GpuRenderer::new(&context, &scene, format).unwrap();
        swap_in_rebuilt(&context, &mut live, built, None, None, false, &[]);
        assert!(!live.has_effects());
    }
}

#[cfg(test)]
mod pointer_sync_tests {
    use super::pointer_to_report;

    #[test]
    fn a_button_behind_a_queued_move_reports_the_real_place_first() {
        // The stroke: the app last heard (10, 10); the button arrives with the pointer at (400, 300).
        assert_eq!(
            pointer_to_report((10.0, 10.0), Some((400.0, 300.0))),
            Some((400.0, 300.0))
        );
        assert_eq!(pointer_to_report((5.0, 5.0), Some((5.0, 5.0))), None);
        assert_eq!(pointer_to_report((5.0, 5.0), None), None);
    }
}
