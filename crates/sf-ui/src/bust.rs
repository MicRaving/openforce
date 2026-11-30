// SPDX-License-Identifier: GPL-3.0-or-later
//! The 3-D bust of a figure in the HUD's portrait windows (`CUiMainDetailView`, the avatar button).
//!
//! The original renders the figure's model into the detail view's own viewport: head and
//! shoulders in front of a flat background (UI-01-34). This module does the same on the CPU: the
//! model, seen from the front, orthographic, with a depth buffer, nearest texture sampling, an
//! alpha test (hair cards) and a light from the viewer. The model is posed by its clip (the idle
//! loop for the hero), so the arms hang as in the game, not in the bind pose.
//!
//! **The camera is the engine's** (0x00A33120, UI-01-34b): a fixed window in model units, the
//! same for every figure, centred on the model's own origin - not on its head. It runs from 1.285
//! up to 2.135, lowered by 0.1 (0.099 for the dialog's and the other views); the picture is the
//! window, so a speaker's talk movie sways the head inside a still frame exactly as far as the
//! movie moves it. The detail view's **grid mode** (a multi-selection fills it with small cells;
//! the control-group buttons show the same sized picture) uses the camera's second window, 1.0 up
//! to 1.97, its top lowered the same way ([`ENGINE_WINDOW_GRID`]). (Until r51 ours framed the top
//! quarter of the model and centred on the posed head every step: 1.5 times closer, and the body
//! swung under a pinned head.) Each view owns its own figure drawer (0x00A33A10 -> 0x007D8790)
//! that runs the same movie update as the world figure (0x007DC050 via 0x007D8B00), so a speaker
//! plays a talk movie whose variant the view draws for itself (0x008AEDD0); see
//! [`Bust::reposed_variant`].
//!
//! **r68 (UI-01-117): the cameras are perspective cut-outs.** The window is not drawn
//! orthographically: 0x00B07A50 stands the eye straight in front of the window's centre at
//! `1.2 * window * (screen / view) / (2 tan 0.4)` and looks through the view's share of the
//! screen-wide projection (0x00A31F30, 0x00B078F0), so the detail view shows 0.9 of the window.
//! The per-model cameras (camera.des) look through the same cut-out ([`crate::modelcam`]). The
//! 2-D quick-select faces have their own square camera ([`ENGINE_PORTRAIT`], 0x007DF350): 0.6
//! model units around the head. The functions [`window_bust_camera`] and
//! [`bust_camera_from_bounds`] give these cameras as plain numbers (the editor's previews).
//! (The "grid mode" reading above is r51's; 0x00A33120 picks the 1.0..1.97 window by the
//! figure's female bit, [`FigureClass`].)

// A fixed-size rasteriser over buffers it sized itself: indices are in range by construction.
#![allow(clippy::indexing_slicing)]

use sf_render::figure_anim::ClipKind;
use sf_render::figure_model::FigureModel;
use sf_render::hud::Surface;
use sf_render::scene::Vertex;
use sf_render::R;

/// The bottom of the engine's detail-view camera window, in model units (0x00A33120: the window
/// runs from 1.285 to 2.135 for a figure without the flag at +0x18 of the view's mode record).
const DETAIL_WINDOW_BOTTOM: f32 = 1.285;

/// The top of that window as drawn: 2.135 lowered by 0.1 for the main detail view (0.099 for
/// the others - the same picture at this precision).
const DETAIL_WINDOW_TOP: f32 = 2.135 - 0.1;

/// The bottom of the same camera's grid-mode window: model units 1.0 up to 1.97 with the mode
/// record's `+0x18` flag set (0x00A33120, UI-01-34b). The detail view itself becomes a grid when
/// a multi-selection fills it, and the control-group portraits use the same small cell; its window
/// sits lower than the main view's, so more of the figure shows in a small cell.
const GRID_WINDOW_BOTTOM: f32 = 1.0;

/// The top of the grid-mode window as drawn: 1.97 lowered by 0.1, like the main view.
const GRID_WINDOW_TOP: f32 = 1.97 - 0.1;

/// The `view` that asks [`Bust::render`] for the engine's fixed window (pass it as `close` to
/// [`Bust::framing`]): an upright figure is framed by the window, a low or wide one whole.
pub const ENGINE_WINDOW: f32 = 0.0;

/// The `view` that asks for the camera's grid-mode window ([`GRID_WINDOW_BOTTOM`]): the
/// multi-selection's portrait cells and the control-group buttons. A sentinel like
/// [`ENGINE_WINDOW`], never a fraction, so a caller cannot mix it up with a height fraction.
pub const ENGINE_WINDOW_GRID: f32 = -1.0;

/// The `view` that asks for the quick-select portrait camera (0x007DF350, UI-01-117): the 2-D
/// faces of the avatar and hero buttons, the group buttons and a hero's selection cell, which the
/// engine renders into a 4 x 4 portrait atlas. A sentinel like [`ENGINE_WINDOW`].
pub const ENGINE_PORTRAIT: f32 = -2.0;

/// The portrait camera's window height in model units (0x007DF350 passes 0.5 with a centre
/// offset of -0.25: the window is centred on the head point).
const PORTRAIT_WINDOW: f32 = 0.5;

/// The head point the portrait centres on, for a male and a female figure (0x007DF350's fixed
/// branch: the model is lowered by 1.69, or by 1.495 and moved 0.02 aside). The engine's other
/// branch centres on the model's point 3 (0x007D9D70); ours always takes the fixed heights.
const PORTRAIT_CENTRE: [f32; 2] = [1.69, 1.495];

/// The share of the portrait atlas one portrait has, per side (a 4 x 4 atlas, 0x007DEA70).
const PORTRAIT_SHARE: f32 = 0.25;

/// The portrait atlas's side in texels: 0x007DEED0 creates the render target at level 9 (512 x
/// 512, RGBA 8888) for the 4 x 4 cells 0x007DF1B0 renders into.
pub const PORTRAIT_ATLAS: u32 = 1 << 9;

/// The side of one quick-select portrait in texels: a quarter of the atlas, 128. The hero
/// monument's places and queue draw this picture scaled into their 46- and 47-px buttons (UI-01-120).
pub const PORTRAIT_CELL: u32 = PORTRAIT_ATLAS / 4;

/// How much more than its window a fixed-window camera's distance is set for (0x00B07A50: the
/// eye stands at `1.2 * window * (screen / view) / (2 * tan(0.4))`).
const WINDOW_DISTANCE_FACTOR: f32 = 1.2;

/// The model-unit window `(bottom, top)` a `view` asks for, when it names one of the engine's two
/// fixed windows; `None` for a height fraction (the older callers).
pub fn window_bounds(view: f32) -> Option<(f32, f32)> {
    if view <= ENGINE_PORTRAIT {
        let c = PORTRAIT_CENTRE[0];
        Some((c - PORTRAIT_WINDOW * 0.5, c + PORTRAIT_WINDOW * 0.5))
    } else if view <= ENGINE_WINDOW_GRID {
        Some((GRID_WINDOW_BOTTOM, GRID_WINDOW_TOP))
    } else if view <= ENGINE_WINDOW {
        Some((DETAIL_WINDOW_BOTTOM, DETAIL_WINDOW_TOP))
    } else {
        None
    }
}

/// The window a figure renders in: a figure taller than the engine's window is framed by a
/// window of the engine's own height lifted to the figure's top (plus the fraction's top
/// margin) — the head stays inside the frame and the framing stays head and shoulders (the
/// owner's `portrait_height` finding, round 62). A figure the window reaches is unchanged.
fn render_window(bottom: f32, top: f32, head_top: f32) -> (f32, f32) {
    if head_top > top {
        let height = top - bottom;
        (
            head_top + (top - bottom) * 0.04 - height,
            head_top + (top - bottom) * 0.04,
        )
    } else {
        (bottom, top)
    }
}

/// [`Bust::framing`] from a model's bounding box alone (`min`, `max` in renderer units, y up):
/// the `view` to pass to [`Bust::render`] for a portrait of aspect `aspect` (width over height).
/// For callers that hold the bounds but no bust, such as the editor's model previews (r59).
///
/// An upright figure that reaches the engine window's bottom gets `close` as it is (head and
/// shoulders); a figure lower than the window's bottom (a spider, a wolf), or, for the older
/// height-fraction callers, a wide one, is framed whole with a 10 % margin (never below 1.05).
pub fn framing_from_bounds(min: [f32; 3], max: [f32; 3], aspect: f32, close: f32) -> f32 {
    framing_in(min, max, aspect, close, FigureClass::HERO)
}

/// What the camera of a figure's view depends on (0x00A33A10, 0x007D8790): the window is the
/// fixed one only for a hero-class figure (the avatar, a rune hero), and which of the two fixed
/// windows it is follows the figure's own female bit (record dword `+0x16`, bit 11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FigureClass {
    /// The avatar or a summoned rune hero: the fixed window of 0x00A33120 applies.
    pub hero: bool,
    /// The figure's female bit: the window 1.0..1.97 instead of 1.285..2.135.
    pub female: bool,
}

impl FigureClass {
    /// A male hero-class figure: what a bust is until it is told otherwise.
    pub const HERO: FigureClass = FigureClass {
        hero: true,
        female: false,
    };

    /// The class of a figure of kind byte `kind` (the job record's figure kind, 0x006C4DD0) and
    /// race byte `race` (record `+0x1A`), 0x00A33A10: the fixed window is taken by kind 10 (an
    /// avatar) and by kind 9 (a rune hero) only when its race byte is 1. Every hero creature of
    /// the data has race 0, so a rune hero is framed by its meshes' `camera.des` row like any
    /// other figure; only the avatar keeps the fixed window.
    pub fn of_kind(kind: u8, race: u8, female: bool) -> FigureClass {
        FigureClass {
            hero: kind == KIND_AVATAR || (kind == KIND_RUNE_HERO && race == 1),
            female,
        }
    }
}

/// The figure kind byte of an avatar (0x00A33A10's first test).
const KIND_AVATAR: u8 = 10;
/// The figure kind byte of a rune hero (0x00A33A10's second test).
const KIND_RUNE_HERO: u8 = 9;

/// The fixed window a figure of `class` frames by in the mode `view` names; `None` for a figure
/// that is not hero-class (its camera is the per-model one, 0x00A33050 -> 0x00A32A10, whose table
/// row is unread here) or a view that names no window.
pub fn window_for(view: f32, class: FigureClass) -> Option<(f32, f32)> {
    if view <= ENGINE_PORTRAIT {
        // The portrait camera frames every figure it is asked for alike (the engine draws only
        // the avatar and the heroes this way).
        let c = PORTRAIT_CENTRE[usize::from(class.female)];
        return Some((c - PORTRAIT_WINDOW * 0.5, c + PORTRAIT_WINDOW * 0.5));
    }
    if !class.hero || view > ENGINE_WINDOW {
        return None;
    }
    // The main single view (mode 1) lowers the top by 0.1, every other mode by 0.099.
    let lower = if view <= ENGINE_WINDOW_GRID {
        0.099
    } else {
        0.1
    };
    let (bottom, top) = if class.female {
        (GRID_WINDOW_BOTTOM, 1.97)
    } else {
        (DETAIL_WINDOW_BOTTOM, 2.135)
    };
    Some((bottom, top - lower))
}

fn framing_in(min: [f32; 3], max: [f32; 3], aspect: f32, close: f32, class: FigureClass) -> f32 {
    let height = (max[1] - min[1]).max(0.0);
    let width = (max[0] - min[0]).max(0.0);
    let depth = (max[2] - min[2]).max(0.0);
    let windowed = close <= ENGINE_WINDOW;
    let bottom = window_for(
        close,
        FigureClass {
            hero: true,
            ..class
        },
    )
    .map_or(DETAIL_WINDOW_BOTTOM, |(b, _)| b);
    // A figure without the fixed window is shown whole (ours: its own camera's row is unread);
    // the portrait camera has no class test.
    let low = height < bottom || (windowed && !class.hero && close > ENGINE_PORTRAIT);
    let across = if low { width.max(depth) } else { width };
    // The engine's window frames every upright figure alike, whatever it holds out
    // (0x00A33120); only the fraction framing of older callers keeps the wide rule.
    let wide = close > ENGINE_WINDOW && across > height * 0.6;
    if low || wide {
        (across.max(height) / (height.max(1e-3) * aspect.max(0.1)) * 1.1).max(1.05)
    } else {
        close
    }
}
#[derive(Clone)]
struct Tri {
    v: [usize; 3],
    texture: Option<usize>,
    colour: [f32; 4],
}

/// One decoded texture: width, height, RGBA8 texels.
type Texels = (u32, u32, Vec<u8>);

/// A texture whose RGBA8 texels are decoded on first use (the shipped block form costs 0.5 to
/// 1.5 s to decode: done in the selecting click it froze the game, round 44), by whichever thread
/// renders first - the bust worker - and kept for every later pose and size.
struct LazyTex {
    data: Option<sf_render::scene::TextureData>,
    texels: std::sync::OnceLock<Option<Texels>>,
}

impl LazyTex {
    fn get(&self) -> Option<&Texels> {
        self.texels
            .get_or_init(|| {
                let data = self.data.as_ref()?;
                let px = data.texels().ok()?.into_owned();
                Some((data.width, data.height, px))
            })
            .as_ref()
    }
}

thread_local! {
    /// The textures by name: a model seen before shares the same texture, so its
    /// decode is done once.
    static TEXELS: std::cell::RefCell<
        std::collections::HashMap<String, std::sync::Arc<LazyTex>>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// A camera as a projection: the eye looking at the target, `tan_half` the tangent of half the
/// vertical angle the picture covers ([`crate::modelcam::view_tan_half`]), the world's up the
/// bust's +y.
struct Perspective {
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
    tan_half: f32,
    aspect: f32,
}

impl Perspective {
    fn new(cam: crate::modelcam::ModelCamera, aspect: f32, tan_half: f32) -> Option<Perspective> {
        let norm = |v: [f32; 3]| {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            (l > 1e-6).then(|| [v[0] / l, v[1] / l, v[2] / l])
        };
        let cross = |a: [f32; 3], b: [f32; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let forward = norm([
            cam.target[0] - cam.eye[0],
            cam.target[1] - cam.eye[1],
            cam.target[2] - cam.eye[2],
        ])?;
        let right = norm(cross(forward, [0.0, 1.0, 0.0]))?;
        let up = cross(right, forward);
        Some(Perspective {
            eye: cam.eye,
            right,
            up,
            forward,
            tan_half: tan_half.max(1e-4),
            aspect,
        })
    }

    /// The screen point and depth (the distance along the view axis) of a model point.
    fn project(&self, p: [f32; 3], sw: f32, sh: f32) -> (f32, f32, f32) {
        let d = [p[0] - self.eye[0], p[1] - self.eye[1], p[2] - self.eye[2]];
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let depth = dot(d, self.forward).max(1e-3);
        let half_h = depth * self.tan_half;
        let sx = (dot(d, self.right) / (half_h * self.aspect) * 0.5 + 0.5) * sw;
        let sy = (0.5 - dot(d, self.up) / half_h * 0.5) * sh;
        (sx, sy, depth)
    }

    /// How squarely a surface normal faces the eye, 0 edge-on to 1 straight on (negative: away).
    fn facing(&self, n: [f32; 3]) -> f32 {
        -(n[0] * self.forward[0] + n[1] * self.forward[1] + n[2] * self.forward[2])
    }
}

/// A posed model ready to be drawn at any size. The triangles and textures are shared between
/// the poses of one model ([`Bust::reposed`]).
#[derive(Clone)]
pub struct Bust {
    /// Shared (perf3-r68): a bust is cloned for every picture asked of the bust worker, and a
    /// copy of the posed vertices was most of the HUD's per-step preparation.
    vertices: std::sync::Arc<Vec<Vertex>>,
    tris: std::sync::Arc<Vec<Tri>>,
    textures: Vec<std::sync::Arc<LazyTex>>,
    min: [f32; 3],
    max: [f32; 3],
    /// The model is a map object (a building portrait): its meshes stood upright here, so the
    /// render centres on the whole model instead of a figure's head.
    object: bool,
    /// The face head asset's weights this bust poses with (FACE-02-20; `None`: the shipped
    /// head), and whether they move (a speaking figure's bust is posed at 25 fps).
    face: Option<(std::sync::Arc<Vec<f32>>, bool)>,
    /// (vertex count, index count) of the model the triangles were cut from. A re-pose from a
    /// model of another shape (the hero put on a helmet, so the live scene built a new mesh)
    /// would index the new vertices with the old triangles: shredded geometry (r60).
    shape: (usize, usize),
    /// Which camera the figure's view uses ([`FigureClass`]): a male hero-class figure until told.
    class: FigureClass,
    /// The figure is drawn as a hero body: the figure object its chest item names carries
    /// `additionalskins` (0x00871FB0; `sf_render::Recipe::additional_skins`: a hero chest, a
    /// robe, the naked default), which alone sends the view to the fixed window (0x00A31E20).
    hero_body: bool,
    /// The per-model camera row of the figure's model (data/camera.des, [crate::modelcam]):
    /// a figure that is not hero-class is framed by it when the install has the table.
    camera: Option<crate::modelcam::ModelCamera>,
    /// How far the per-model camera's eye is pulled back for the view this bust is drawn in
    /// ([`crate::modelcam::eye_pull_for`]; 0 until [`Bust::with_view`] says otherwise).
    eye_pull: f32,
    /// The view's size in UI canvas pixels ([`Bust::with_view`]); `None`: the detail view's.
    view_canvas: Option<(u32, u32)>,
    /// The view takes the screen's own camera angle (UI-01-195): the dialog's two portrait
    /// squares, whose `0x00A31F30` fov comes from the display's render target and whose rectangle
    /// only sets the viewport (and the `< 167` eye pull). False: the view's rectangle supplies the
    /// angle (UI-01-194, the HUD's single detail view).
    screen_angle: bool,
    /// The bust is a head crop ([`Bust::as_head_crop`]): a selection cell or group button of a
    /// unit the UiTypes table lacks, framed by [`HEAD_CROP`] and no camera row.
    head_crop: bool,
}

/// The `view` of a head crop: the top quarter of the model (ours; the stand-in picture of a unit
/// the engine's UiTypes table has no 2-D picture for, UI-01-110).
pub const HEAD_CROP: f32 = 0.25;

/// Ours: the view size a bust takes when it is not told its own: the single detail view (166 x 166
/// canvas pixels, [`crate::hud::DETAIL_WINDOW`]).
const DEFAULT_VIEW_CANVAS: (u32, u32) = (166, 166);

/// Ours: the screen a bust takes when its view's canvas size is not known (16:9; the angle the
/// formula of 0x00A31F30 gives barely changes between 4:3 and 16:9).
const DEFAULT_SCREEN: (u32, u32) = (1920, 1080);

/// The camera of a fixed model-unit window (0x00B07A50): the eye straight in front of the
/// window's centre at the distance the engine sets, and the tangent of half the vertical angle
/// the picture covers. `share` is the view's share of the projection's height (the canvas height
/// over 768 for a view, a quarter for a portrait of the atlas), `vertical_tan` the projection's
/// own (the screen's for a view, the portrait camera's tan 0.4 for the atlas). The picture shows
/// `1.2 * window * vertical_tan / tan(0.4)` of the model: 0.9 of the window in a view (the view
/// camera's vertical tangent is 0.75 tan 0.4), 1.2 of it in a portrait.
fn window_camera(window: f32, share: f32, vertical_tan: f32) -> (f32, f32) {
    let base = (crate::modelcam::BASE_FOV * 0.5).tan();
    let distance = WINDOW_DISTANCE_FACTOR * window / share.max(1e-3) / (2.0 * base);
    (distance, share * vertical_tan)
}

/// A portrait's camera in the bust's space (y up, the figure's front toward +z): the eye, the
/// point it looks at, the tangent of half the vertical angle the picture covers (the horizontal
/// one is that times the picture's aspect), and the model-unit rows `(bottom, top)` the picture
/// shows at the target's depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BustCamera {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub tan_half: f32,
    pub shown: (f32, f32),
}

/// The camera of a fixed engine window for a figure whose top is `head_top` (UI-01-117): the
/// detail view's window (0x00A33120 -> 0x00B07A50) or the portrait atlas's (`view` =
/// [`ENGINE_PORTRAIT`], 0x007DF350). `canvas_h` is the view's canvas height and `screen` the
/// screen in pixels (they set the view's share of the screen-wide projection; the portrait
/// atlas ignores both). `None` when `view` names no window or the figure has none.
pub fn window_bust_camera(
    head_top: f32,
    view: f32,
    class: FigureClass,
    canvas_h: f32,
    screen: (u32, u32),
) -> Option<BustCamera> {
    let (bottom, top) = window_for(view, class)?;
    let (share, vertical_tan) = if view <= ENGINE_PORTRAIT {
        (PORTRAIT_SHARE, (crate::modelcam::BASE_FOV * 0.5).tan())
    } else {
        (
            canvas_h / crate::modelcam::CANVAS_HEIGHT,
            crate::modelcam::screen_vertical_tan(screen.0, screen.1),
        )
    };
    let (distance, tan_half) = window_camera(top - bottom, share, vertical_tan);
    let half = distance * tan_half;
    let centre = (bottom + top) * 0.5;
    // The quick-select portrait's window is fixed (0x007DF350 lowers the model by 1.69 / 1.495
    // and never looks at its height): headgear above it is cut by the picture's top edge, as
    // the original cuts Warrior Ishtar's plume (UI-01-120). Only the detail view keeps our
    // r62 lift of a figure taller than its window.
    let shown = if view <= ENGINE_PORTRAIT {
        (centre - half, centre + half)
    } else {
        render_window(centre - half, centre + half, head_top)
    };
    let centre = (shown.0 + shown.1) * 0.5;
    Some(BustCamera {
        eye: [0.0, centre, distance],
        target: [0.0, centre, 0.0],
        tan_half,
        shown,
    })
}

/// The portrait camera of a model known only by its bounds (`min`, `max` in the bust's space),
/// for a picture of `aspect` (width over height): the engine's rules for the editor's previews,
/// which render with their own pipeline (the Editor row "a bounds-based bust framing fn").
///
/// * An upright hero-class figure (or any figure, for [`ENGINE_PORTRAIT`]) that reaches the
///   window's bottom gets [`window_bust_camera`].
/// * Any other figure (a creature, a low or wide model, a figure without a camera row) is shown
///   whole as [`Bust::render`] shows it (ours): the box's height, or its width over the aspect,
///   with a 10 % margin, looked at level from the front at the angle the view would have.
///
/// `canvas` is the view's canvas size and `screen` the screen (pixels).
pub fn bust_camera_from_bounds(
    min: [f32; 3],
    max: [f32; 3],
    aspect: f32,
    view: f32,
    class: FigureClass,
    canvas: (u32, u32),
    screen: (u32, u32),
) -> Option<BustCamera> {
    if !min.iter().chain(max.iter()).all(|v| v.is_finite()) {
        return None;
    }
    let canvas_h = canvas.1.max(1) as f32;
    let close = framing_in(min, max, aspect, view, class);
    if close <= ENGINE_WINDOW {
        if let Some(cam) = window_bust_camera(max[1], view, class, canvas_h, screen) {
            return Some(cam);
        }
    }
    let height = (max[1] - min[1]).max(1e-3);
    let across = (max[0] - min[0]).max(max[2] - min[2]).max(0.0);
    let shown_h = height.max(across / aspect.max(0.1)) * 1.1;
    let tan_half = crate::modelcam::view_tan_half(canvas_h, screen.0, screen.1);
    // At least clear of the box's front.
    let distance = (shown_h * 0.5 / tan_half).max((max[2] - min[2]) * 0.5 + 0.1);
    let centre = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    Some(BustCamera {
        eye: [centre[0], centre[1], centre[2] + distance],
        target: centre,
        tan_half,
        shown: (centre[1] - shown_h * 0.5, centre[1] + shown_h * 0.5),
    })
}

/// The face busts' cost (FACE-02-20): (poses, pose us, pictures, picture us) since the last
/// [`take_face_cost`]; the pictures are made on the bust worker, off the frame.
static FACE_COST: std::sync::Mutex<(u32, u64, u32, u64)> = std::sync::Mutex::new((0, 0, 0, 0));

/// The face busts' (poses, ms per pose, pictures, ms per picture) since the last call.
pub fn take_face_cost() -> (u32, f64, u32, f64) {
    FACE_COST.lock().map_or((0, 0.0, 0, 0.0), |mut c| {
        let per = |n: u32, us: u64| us as f64 / 1000.0 / f64::from(n.max(1));
        let out = (c.0, per(c.0, c.1), c.2, per(c.2, c.3));
        *c = (0, 0, 0, 0);
        out
    })
}

impl Bust {
    /// The bust of `model` in its bind pose (T-pose), turned by `yaw` radians about the vertical
    /// axis. A portrait of a living figure wants [`Bust::from_pose`] instead.
    pub fn from_model(model: &FigureModel, yaw: f32) -> Bust {
        Self::from_pose(model, None, 0.0, yaw)
    }

    /// The bust of `model` posed `seconds` into the clip `kind` (`None`: the bind pose), turned by
    /// `yaw` radians. The model falls back to its idle clip for a kind it does not ship.
    pub fn from_pose(model: &FigureModel, kind: Option<ClipKind>, seconds: f32, yaw: f32) -> Bust {
        Self::from_pose_with(model, None, kind, seconds, yaw)
    }

    /// [Bust::from_pose] for a model whose textures the live scene took (perf-r44): they are
    /// read again from rt by name, once per texture (a texture already seen is shared).
    pub fn from_pose_art(
        model: &FigureModel,
        art: &sf_render::Art,
        kind: Option<ClipKind>,
        seconds: f32,
        yaw: f32,
    ) -> Bust {
        Self::from_pose_with(model, Some(art), kind, seconds, yaw)
    }

    fn from_pose_with(
        model: &FigureModel,
        art: Option<&sf_render::Art>,
        kind: Option<ClipKind>,
        seconds: f32,
        yaw: f32,
    ) -> Bust {
        let vertices = model.pose(kind, seconds, yaw);
        let mut tris = Vec::new();
        for sub in &model.mesh.submeshes {
            // A face head's cornea is a clear shell over the eye (FACE-02-20): the GPU blends it,
            // a picture leaves it out so the iris and pupil show (ours).
            if model.face_head().is_some_and(|h| h.is_cornea(sub.material)) {
                continue;
            }
            let material = model.materials.get(sub.material);
            let texture = material.and_then(|m| m.texture);
            let colour = material.map_or([1.0; 4], |m| m.base_color);
            let end = sub.first_index + sub.index_count;
            let Some(idx) = model.mesh.indices.get(sub.first_index..end) else {
                continue;
            };
            for t in idx.as_chunks::<3>().0.iter() {
                let [a, b, c] = *t;
                {
                    tris.push(Tri {
                        v: [a as usize, b as usize, c as usize],
                        texture,
                        colour,
                    });
                }
            }
        }
        // The model's own textures when it still holds them, else its files read again by name.
        let named: Vec<(String, Option<&sf_render::scene::TextureData>)> =
            if model.textures.is_empty() {
                model
                    .texture_files
                    .iter()
                    .map(|n| (n.clone(), None))
                    .collect()
            } else {
                model
                    .textures
                    .iter()
                    .map(|t| (t.name.clone(), Some(t)))
                    .collect()
            };
        // The bust rasterises on the CPU: a texture in the shipped block form is decoded when the
        // first picture is rendered, once per texture (the hero's body).
        let textures = named
            .into_iter()
            .map(|(name, own)| {
                if let Some(found) = TEXELS.with(|c| c.borrow().get(&name).cloned()) {
                    if found.data.as_ref().is_some_and(|d| !d.pixels_released()) {
                        return found;
                    }
                }
                // A texture without pixels (a streaming load's shape-only answer, PERF-01-RAM)
                // is no texel source: the file is read by name, as for a taken texture.
                let held = own.filter(|t| !t.pixels_released());
                // A face head's texture has no file: it comes from the head asset (FACE-02-20).
                let data = held
                    .cloned()
                    .or_else(|| art.and_then(|a| a.texture(&name)))
                    .or_else(|| model.face_head().and_then(|h| h.texture(&name)))
                    .or_else(|| own.cloned());
                let entry = std::sync::Arc::new(LazyTex {
                    data,
                    texels: std::sync::OnceLock::new(),
                });
                // A shape-only texture is never remembered: a later bust with the art reads
                // the file instead.
                if entry.data.as_ref().is_some_and(|d| !d.pixels_released()) {
                    TEXELS.with(|c| {
                        let mut c = c.borrow_mut();
                        if c.len() >= 96 {
                            c.clear();
                        }
                        c.insert(name, entry.clone());
                    });
                }
                entry
            })
            .collect();
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for v in &vertices {
            for i in 0..3 {
                min[i] = min[i].min(v.position[i]);
                max[i] = max[i].max(v.position[i]);
            }
        }
        Bust {
            vertices: std::sync::Arc::new(vertices),
            tris: std::sync::Arc::new(tris),
            textures,
            min,
            max,
            object: false,
            face: None,
            shape: (model.mesh.vertices.len(), model.mesh.indices.len()),
            class: FigureClass::HERO,
            hero_body: model.additional_skins,
            // The row frames the unscaled model; the posed mesh carries the unit's own scale.
            camera: crate::modelcam::lookup(&model.name).map(|c| c.scaled(model.scale())),
            eye_pull: 0.0,
            view_canvas: None,
            screen_angle: false,
            head_crop: false,
        }
    }

    /// Whether this bust's triangles were cut from a model of `model`'s shape, so that
    /// [`Bust::reposed`] from `model` indexes the right vertices. A figure whose outfit changed
    /// has a new mesh: its old bust no longer matches and must be built again.
    pub fn matches(&self, model: &FigureModel) -> bool {
        self.object || self.shape == (model.mesh.vertices.len(), model.mesh.indices.len())
    }

    /// The bust of a map object's model (r48, the building portraits): an object mesh stands in
    /// the msb's own z-up space (the live scene's node transform carries the turn into the
    /// world, `to_render`), so the posed vertices are stood upright here - the mesh's z becomes
    /// the height - and then turned by `yaw` about it. Normals follow. The render then centres
    /// on the whole model: a building has no head.
    pub fn from_object_model(model: &FigureModel, yaw: f32) -> Bust {
        let mut bust = Self::from_pose(model, None, 0.0, 0.0);
        let (s, c) = yaw.sin_cos();
        for v in std::sync::Arc::make_mut(&mut bust.vertices).iter_mut() {
            let [mut x, mut y, z] = v.position;
            // The turn about the mesh's vertical, before the lift.
            (x, y) = (x * c - y * s, x * s + y * c);
            v.position = [x, z, y];
            let [nx, ny, nz] = v.normal;
            v.normal = [nx * c - ny * s, nz, nx * s + ny * c];
        }
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for v in bust.vertices.iter() {
            for i in 0..3 {
                min[i] = min[i].min(v.position[i]);
                max[i] = max[i].max(v.position[i]);
            }
        }
        bust.min = min;
        bust.max = max;
        bust.object = true;
        bust
    }

    /// How much of an object's model a square portrait frames: the whole of it, plus a margin.
    pub fn framing_object(&self) -> f32 {
        let (width, depth) = self.footprint();
        let across = width.max(depth).max(self.height());
        1.1 * across / self.height().max(1e-3)
    }

    /// The bust of a map object read straight from its meshes (r48, the building portraits):
    /// the parts' bind-pose vertices as the live scene's static mesh builds them
    /// (`Mesh::from_msb`), each submesh's texture by name. A static building ships no `.bob`,
    /// so [`Bust::from_object_model`] on a `FigureModel` does not apply (the object loader
    /// answers none for a clip-less stem); this one needs no clip. A stem without its file is
    /// skipped; nothing at all is `None`.
    pub fn from_object_parts(art: &sf_render::Art, stems: &[String], yaw: f32) -> Option<Bust> {
        use sf_assets::MsbDocument;
        use sf_render::scene::{Material, Mesh, SubMeshRange, Vertex};
        use std::collections::BTreeMap;
        let mut mesh = Mesh {
            name: "object portrait".to_string(),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        let mut materials: Vec<Material> = Vec::new();
        let mut textures: Vec<sf_render::scene::TextureData> = Vec::new();
        let mut texture_of: BTreeMap<String, usize> = BTreeMap::new();
        let mut read_parts = 0usize;
        for stem in stems.iter().filter(|s| !s.is_empty()) {
            // A stem whose file is missing is skipped, not fatal: a building row lists every
            // variant and only the ones the install ships can be drawn.
            let Some(bytes) = art.read(&format!("mesh/{stem}.msb")) else {
                continue;
            };
            let Ok(doc) = MsbDocument::parse(&bytes) else {
                continue;
            };
            let (part, _) = Mesh::from_msb(&doc, stem.clone(), None);
            let base_vertex = mesh.vertices.len();
            let base_index = mesh.indices.len();
            let base_material = materials.len();
            mesh.vertices.extend_from_slice(&part.vertices);
            mesh.indices
                .extend(part.indices.iter().map(|i| i + base_vertex as u32));
            for sm in &part.submeshes {
                mesh.submeshes.push(SubMeshRange {
                    first_index: sm.first_index + base_index,
                    index_count: sm.index_count,
                    material: sm.material + base_material,
                });
            }
            for sm in &doc.submeshes {
                let texture_name = sm.material_texture_name();
                let texture = texture_name.as_ref().and_then(|name| {
                    if let Some(at) = texture_of.get(name) {
                        return Some(*at);
                    }
                    let data = art.texture(name)?;
                    textures.push(data);
                    texture_of.insert(name.clone(), textures.len() - 1);
                    Some(textures.len() - 1)
                });
                let mut material =
                    Material::from_block(sm.material_name(), texture, &sm.material_raw);
                material.classify(0, Some(stem.as_str()), texture_name.as_deref());
                materials.push(material);
            }
            read_parts += 1;
        }
        if read_parts == 0 {
            return None;
        }
        // The bust's triangles: one per index triple, its material's texture and colour.
        let mut tris = Vec::new();
        for sub in &mesh.submeshes {
            let material = materials.get(sub.material);
            let texture = material.and_then(|m| m.texture);
            let colour = material.map_or([1.0; 4], |m| m.base_color);
            let end = sub.first_index + sub.index_count;
            let Some(idx) = mesh.indices.get(sub.first_index..end) else {
                continue;
            };
            for t in idx.as_chunks::<3>().0.iter() {
                let [a, b, c] = *t;
                tris.push(Tri {
                    v: [a as usize, b as usize, c as usize],
                    texture,
                    colour,
                });
            }
        }
        let textures = textures
            .into_iter()
            .map(|data| {
                std::sync::Arc::new(LazyTex {
                    data: Some(data),
                    texels: std::sync::OnceLock::new(),
                })
            })
            .collect();
        // Stand the z-up msb space upright (the mesh's z becomes the height) and turn it by
        // `yaw` about that axis; normals follow.
        let (s, c) = yaw.sin_cos();
        let vertices: Vec<Vertex> = mesh
            .vertices
            .iter()
            .map(|v| {
                let [x, y, z] = v.position;
                let (x, y) = (x * c - y * s, x * s + y * c);
                let [nx, ny, nz] = v.normal;
                Vertex {
                    position: [x, z, y],
                    normal: [nx * c - ny * s, nz, nx * s + ny * c],
                    ..*v
                }
            })
            .collect();
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for v in &vertices {
            for i in 0..3 {
                min[i] = min[i].min(v.position[i]);
                max[i] = max[i].max(v.position[i]);
            }
        }
        Some(Bust {
            vertices: std::sync::Arc::new(vertices),
            tris: std::sync::Arc::new(tris),
            textures,
            min,
            max,
            object: true,
            face: None,
            shape: (0, 0),
            class: FigureClass::HERO,
            hero_body: false,
            camera: None,
            eye_pull: 0.0,
            view_canvas: None,
            screen_angle: false,
            head_crop: false,
        })
    }

    /// This bust posed again: the model at `seconds` into the looping clip `kind`. The triangles,
    /// textures and the camera's bounds are kept, so the frames of an animation share one framing
    /// and cost only the skinning, not a rebuild.
    /// With face weights set ([`Bust::set_face`]) the model's face head asset is shown at them
    /// ([`FigureModel::pose_face`], FACE-02-20).
    pub fn reposed(&self, model: &FigureModel, kind: ClipKind, seconds: f32, yaw: f32) -> Bust {
        self.reposed_variant(model, kind, 0, seconds, yaw)
    }

    /// [`Bust::reposed`] in the variant `variant` of the movie (a library's talk movies are
    /// several; the engine's view picks one each time the movie starts, 0x008AEDD0). A variant
    /// the library does not ship is variant 0.
    pub fn reposed_variant(
        &self,
        model: &FigureModel,
        kind: ClipKind,
        variant: u8,
        seconds: f32,
        yaw: f32,
    ) -> Bust {
        // A model of another shape (an outfit change) cannot be posed into these triangles: keep
        // the picture as it was until the caller builds the bust again (r60 guard).
        if !self.matches(model) {
            return self.clone();
        }
        // A looping movie (`kDrwPlayLooped`) wraps over its own length.
        let time = model
            .clip_variant(kind, variant)
            .map_or(0.0, |(_, a)| a.looped_time(seconds));
        let vertices = match &self.face {
            Some((weights, _)) if model.face_head().is_some() => {
                let started = std::time::Instant::now();
                let v = model.pose_face_variant(Some((kind, variant)), time, yaw, weights);
                if let Ok(mut c) = FACE_COST.lock() {
                    c.0 += 1;
                    c.1 += started.elapsed().as_micros() as u64;
                }
                v
            }
            _ => model.pose_variant_carry_rest(
                Some((kind, variant, time)),
                None,
                yaw,
                None,
                sf_render::RestPose::default(),
            ),
        };
        Bust {
            vertices: std::sync::Arc::new(vertices),
            tris: self.tris.clone(),
            textures: self.textures.clone(),
            min: self.min,
            max: self.max,
            object: self.object,
            face: self.face.clone(),
            shape: self.shape,
            class: self.class,
            hero_body: self.hero_body,
            camera: self.camera,
            eye_pull: self.eye_pull,
            view_canvas: self.view_canvas,
            screen_angle: self.screen_angle,
            head_crop: self.head_crop,
        }
    }

    /// Pose this bust's later frames with the face head asset at `weights` (`None`: the
    /// shipped head); `moving` says the weights change (a speaking figure). Takes effect at the
    /// next [`Bust::reposed`].
    pub fn set_face(&mut self, weights: Option<Vec<f32>>, moving: bool) {
        self.face = weights.map(|w| (std::sync::Arc::new(w), moving));
    }

    /// Whether this bust's face weights move (it is re-posed at 25 fps then).
    pub fn face_moving(&self) -> bool {
        self.face.as_ref().is_some_and(|(_, m)| *m)
    }

    /// The model's height (renderer units).
    pub fn height(&self) -> f32 {
        (self.max[1] - self.min[1]).max(0.0)
    }

    /// The model's width across x and its depth across z (renderer units).
    pub fn footprint(&self) -> (f32, f32) {
        (
            (self.max[0] - self.min[0]).max(0.0),
            (self.max[2] - self.min[2]).max(0.0),
        )
    }

    /// How much of the model a portrait of aspect `aspect` (width over height) frames: head and
    /// shoulders (`close`) for an upright figure, the whole body for a low or wide one (a spider,
    /// a wolf, a beetle: their "head" is no portrait).
    ///
    /// The engine's detail camera is a fixed window in model units, from 1.285 up to 2.135
    /// (0x00A33120): a figure that does not reach the window's bottom has no head in it and is
    /// shown whole. The camera looks along z, so only the width across x widens the picture of a
    /// tall figure: the depth (a bow held out, a stride) does not, which showed every archer whole.
    /// The grid-mode window ([`ENGINE_WINDOW_GRID`]) reaches down to 1.0, so a short figure is
    /// shown whole only when it is shorter than that.
    pub fn framing(&self, aspect: f32, close: f32) -> f32 {
        if self.shows_nothing(close) {
            // The view keeps its mode: [`Bust::render`] then draws nothing (0x00A32A10).
            return close;
        }
        framing_in(self.min, self.max, aspect, close, self.window_class())
    }

    /// The model-unit rows `(bottom, top)` the picture of `view` shows at the model's depth: the
    /// fixed window's cut-out (0x00A33120 -> 0x00B07A50, 0.9 of the window, centred) with the
    /// r62 lift for a figure taller than it. `None` when `view` is not a fixed window for this
    /// figure (a `camera.des` row or a whole-figure framing frames it instead) or the view shows
    /// nothing of it. The rows are a function of the view, the figure's class and its *build*
    /// bounds - never of the pose the bust holds (UI-01-241).
    pub fn window_shown(&self, view: f32) -> Option<(f32, f32)> {
        if self.shows_nothing(view) {
            return None;
        }
        window_bust_camera(
            self.max[1],
            view,
            self.window_class(),
            DEFAULT_VIEW_CANVAS.1 as f32,
            DEFAULT_SCREEN,
        )
        .map(|c| c.shown)
    }

    /// The class the view's camera choice reads (0x00A31E20): the figure's own (0x00A33A10: an
    /// avatar, a race-1 rune hero), or hero-class anyway when the figure is a hero body.
    pub fn window_class(&self) -> FigureClass {
        FigureClass {
            hero: self.class.hero || self.hero_body,
            female: self.class.female,
        }
    }

    /// Tell the bust what kind of figure it shows (hero-class, female bit): which camera window
    /// its portrait frames by.
    pub fn with_class(mut self, class: FigureClass) -> Bust {
        self.class = class;
        self
    }

    /// This bust as the head crop of a selection cell or group button (ours): the camera row and
    /// the hero windows are left out, so any figure shows its top quarter.
    pub fn as_head_crop(mut self) -> Bust {
        self.camera = None;
        self.head_crop = true;
        self
    }

    /// The `view` this bust is drawn with in a small portrait: [`HEAD_CROP`] for a head crop,
    /// else `default`.
    pub fn portrait_view(&self, default: f32) -> f32 {
        if self.head_crop {
            HEAD_CROP
        } else {
            default
        }
    }

    /// Whether this bust is a head crop ([`Bust::as_head_crop`], ours: a selection cell or group
    /// button of a unit the UiTypes table lacks shows its model's top quarter). The scenario
    /// probe names a cell's drawing by it (TST-04).
    pub fn is_head_crop(&self) -> bool {
        self.head_crop
    }

    /// The figure class this bust frames by.
    pub fn class(&self) -> FigureClass {
        self.class
    }

    /// Tell the bust the size (UI canvas pixels) of the view it is drawn in: a view narrower
    /// than 167 pulls the per-model camera's eye back 1.2 units (0x00A32A10), and the view's
    /// height is its share of the screen-wide projection it cuts out (0x00B078F0,
    /// [`crate::modelcam::view_tan_half`]).
    pub fn with_view(mut self, canvas_width: u32, canvas_height: u32) -> Bust {
        self.eye_pull = crate::modelcam::eye_pull_for(canvas_width);
        self.view_canvas = Some((canvas_width.max(1), canvas_height.max(1)));
        self
    }

    /// Tell the bust the view it is drawn in takes the screen's own camera angle (UI-01-195):
    /// `0x00A31F30` builds the fov from the display's render target, so a view's rectangle is its
    /// viewport and the `< 167` eye pull only; the view's share of the screen (`view_tan_half`,
    /// 0.0694 for 168 rows) is not the angle the picture is drawn at. The dialog's two 167 x 167
    /// squares use this (0.3171 vertical half-tangent at 4:3). The HUD's single detail view keeps
    /// the view's own angle (`with_view` alone: 0.2947, r22's approved framing, UI-01-194).
    pub fn at_the_screens_angle(mut self) -> Bust {
        self.screen_angle = true;
        self
    }

    /// The screen (pixels) a `w` x `h` picture of this bust's view stands for: the canvas is
    /// stretched to the screen per axis, as the original stretches its 1024 x 768 layout.
    fn screen_for(&self, w: u32, h: u32) -> ((f32, f32), (u32, u32)) {
        match self.view_canvas {
            Some((cw, ch)) => {
                let sw = (crate::viewport::CANVAS_WIDTH as f32 * w as f32 / cw as f32).round();
                let sh = (crate::viewport::CANVAS_HEIGHT as f32 * h as f32 / ch as f32).round();
                (
                    (cw as f32, ch as f32),
                    (sw.max(1.0) as u32, sh.max(1.0) as u32),
                )
            }
            None => (
                (DEFAULT_VIEW_CANVAS.0 as f32, DEFAULT_VIEW_CANVAS.1 as f32),
                DEFAULT_SCREEN,
            ),
        }
    }

    /// Whether a detail view (`view` one of the engine windows' modes, [`ENGINE_WINDOW`] or
    /// [`ENGINE_WINDOW_GRID`]) shows nothing of this figure: it does not take the fixed window
    /// and its model has no `camera.des` row - 0x00A32A10 sets its camera only when the row
    /// lookup finds one (the row's found flag `+0x20`) and draws nothing otherwise (UI-01-119).
    pub fn shows_nothing(&self, view: f32) -> bool {
        let detail_view = view > ENGINE_PORTRAIT && window_bounds(view).is_some();
        detail_view && !self.object && !self.window_class().hero && self.camera.is_none()
    }

    /// Whether this bust is drawn through its model's camera row (not hero-class, not an object,
    /// a row found).
    pub fn uses_model_camera(&self) -> bool {
        !self.object && !self.window_class().hero && self.camera.is_some()
    }

    /// The vertical half-tangent a figure's **camera row** is drawn with. The engine builds the
    /// view's fov from the display's render target (`screen_vertical_tan`, UI-01-195), never from
    /// the view rectangle: the dialog's 167 square sees 0.3171 at 4:3, the whole creature. Ours
    /// keeps the view's own angle (0.2947 for 166 px, UI-01-194, r22's approved look) for the HUD's
    /// single detail view, and the share-based cut-out for a bust that was not told its view.
    fn row_tan_half(&self, canvas: (f32, f32), screen: (u32, u32)) -> f32 {
        if self.screen_angle {
            crate::modelcam::screen_vertical_tan(screen.0, screen.1)
        } else if self.view_canvas.is_some() {
            crate::modelcam::view_fov_tan(canvas.0, canvas.1)
        } else {
            crate::modelcam::view_tan_half(canvas.1, screen.0, screen.1)
        }
    }

    /// Draw the bust into a `w` x `h` surface (transparent background): the top `view` fraction
    /// of the model's height is framed, centred on the model's x, looking along -z with the
    /// model's front toward +z... `flip_z` looks from the other side.
    pub fn render(&self, w: u32, h: u32, view: f32, flip_z: bool) -> R<Surface> {
        let started = std::time::Instant::now();
        let out = self.render_inner(w, h, view, flip_z);
        if self.face.is_some() {
            if let Ok(mut c) = FACE_COST.lock() {
                c.2 += 1;
                c.3 += started.elapsed().as_micros() as u64;
            }
        }
        out
    }

    fn render_inner(&self, w: u32, h: u32, view: f32, flip_z: bool) -> R<Surface> {
        if self.shows_nothing(view) {
            // No row, no window: the original's view stays empty (0x00A32A10).
            return Surface::new(w, h);
        }
        // A speaking face bust (FACE-02-20) is drawn 25 times a second: without the 2x2
        // supersampling (a quarter of the pixels); a still bust keeps it.
        // A large picture (a dialog portrait at a high UI scale) has the pixels already: the
        // supersampling would quadruple a cost of 50-200 ms a picture (r51 measurement).
        let ss = if self.face_moving() || w * h > 40_000 {
            1u32
        } else {
            2u32
        };
        let (sw, sh) = (w * ss, h * ss);
        let mut colour = vec![[0u8; 4]; (sw * sh) as usize];
        let mut depth = vec![f32::MAX; (sw * sh) as usize];
        // The engine's fixed window (0x00A33120): model units, centred on the model's origin. The
        // grid mode (the multi-selection's cells, the control-group buttons) uses its own, lower
        // window.
        let sign = if flip_z { -1.0 } else { 1.0 };
        let aspect = w as f32 / h as f32;
        let ((canvas_w, canvas_h), (screen_w, screen_h)) = self.screen_for(w, h);
        // A fixed window is a perspective look from straight in front of its centre
        // (0x00A33120 -> 0x00B07A50; the portrait atlas 0x007DF350 the same with its own camera).
        // A figure taller than what the picture shows is lifted so its head stays inside (ours,
        // the owner's round-62 portrait_height finding).
        let window_view = if self.object {
            None
        } else {
            window_bust_camera(
                self.max[1],
                view,
                self.window_class(),
                canvas_h,
                (screen_w, screen_h),
            )
        }
        .map(|c| {
            let cam = crate::modelcam::ModelCamera {
                eye: [c.eye[0], c.eye[1], c.eye[2] * sign],
                target: c.target,
            };
            (
                Perspective::new(cam, aspect, c.tan_half),
                c.shown.0,
                c.shown.1,
            )
        });
        let window = window_view.as_ref().map(|(_, b, t)| (*b, *t));
        let engine = window.is_some();
        let view_h = match window {
            Some((bottom, top)) => top - bottom,
            None => (self.height() * view).max(1e-3),
        };
        let view_w = view_h * w as f32 / h as f32;
        // Centre on the head: the vertices in the top tenth of the model. A map object has no
        // head: the whole model centres. The engine's window centres on the origin.
        let cx = if engine {
            0.0
        } else if self.object {
            (self.min[0] + self.max[0]) * 0.5
        } else {
            let head_floor = self.max[1] - self.height() * 0.1;
            let (mut sum, mut n) = (0.0f32, 0u32);
            for v in self.vertices.iter() {
                if v.position[1] >= head_floor {
                    sum += v.position[0];
                    n += 1;
                }
            }
            if n > 0 {
                sum / n as f32
            } else {
                (self.min[0] + self.max[0]) * 0.5
            }
        };
        let top = match window {
            Some((_, top)) => top,
            None => self.max[1] + view_h * 0.04,
        };
        // A figure that is not hero-class is framed by its model's own camera row when the install's
        // table has one (0x00A33050 -> 0x00A32A10): a perspective look from the eye at the target,
        // through the view's cut-out of the screen-wide projection (0x00B078F0).
        let perspective = if let Some((p, _, _)) = window_view {
            p
        } else if self.object || self.window_class().hero {
            None
        } else {
            // A figure that is not hero-class is framed by its model's own camera row (0x00A33050
            // -> 0x00A32A10): a perspective look from the eye at the target through the view's
            // projection. The dialog's 167 x 167 squares take the screen's own angle (UI-01-195,
            // [`Bust::at_the_screens_angle`]: 0.3171, the whole creature); the HUD's 166 x 166
            // detail view keeps the view's own (0.2947, UI-01-194), and a bust that was not told
            // its view keeps the share-based cut-out.
            let tan_half =
                self.row_tan_half((canvas_w, canvas_h), (screen_w.max(1), screen_h.max(1)));
            self.camera
                .and_then(|c| Perspective::new(c.pulled(self.eye_pull), aspect, tan_half))
        };
        let project = |v: &Vertex| -> (f32, f32, f32) {
            if let Some(p) = &perspective {
                return p.project(v.position, sw as f32, sh as f32);
            }
            let sx = ((v.position[0] * sign - cx * sign) / view_w + 0.5) * sw as f32;
            let sy = ((top - v.position[1]) / view_h) * sh as f32;
            (sx, sy, -v.position[2] * sign)
        };
        for tri in self.tris.iter() {
            let (Some(a), Some(b), Some(c)) = (
                self.vertices.get(tri.v[0]),
                self.vertices.get(tri.v[1]),
                self.vertices.get(tri.v[2]),
            ) else {
                continue;
            };
            let (pa, pb, pc) = (project(a), project(b), project(c));
            let area = (pb.0 - pa.0) * (pc.1 - pa.1) - (pb.1 - pa.1) * (pc.0 - pa.0);
            if area.abs() < 1e-6 {
                continue;
            }
            let min_x = pa.0.min(pb.0).min(pc.0).floor().max(0.0) as u32;
            let max_x = (pa.0.max(pb.0).max(pc.0).ceil().max(0.0) as u32).min(sw.saturating_sub(1));
            let min_y = pa.1.min(pb.1).min(pc.1).floor().max(0.0) as u32;
            let max_y = (pa.1.max(pb.1).max(pc.1).ceil().max(0.0) as u32).min(sh.saturating_sub(1));
            if min_x > max_x || min_y > max_y {
                continue;
            }
            let tex = tri
                .texture
                .and_then(|i| self.textures.get(i))
                .and_then(|t| t.get());
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((pb.0 - px) * (pc.1 - py) - (pb.1 - py) * (pc.0 - px)) / area;
                    let w1 = ((pc.0 - px) * (pa.1 - py) - (pc.1 - py) * (pa.0 - px)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let z = w0 * pa.2 + w1 * pb.2 + w2 * pc.2;
                    let at = (y * sw + x) as usize;
                    if depth.get(at).is_none_or(|d| z >= *d) {
                        continue;
                    }
                    let u = w0 * a.uv[0] + w1 * b.uv[0] + w2 * c.uv[0];
                    let v = w0 * a.uv[1] + w1 * b.uv[1] + w2 * c.uv[1];
                    let mut texel = [255u8; 4];
                    if let Some((tw, th, px)) = tex {
                        let tx = ((u - u.floor()) * *tw as f32) as u32 % (*tw).max(1);
                        let ty = ((v - v.floor()) * *th as f32) as u32 % (*th).max(1);
                        let o = ((ty * *tw + tx) * 4) as usize;
                        if let Some(p) = px.get(o..o + 4) {
                            texel = [p[0], p[1], p[2], p[3]];
                        }
                    }
                    if texel[3] < 128 {
                        continue;
                    }
                    let nz = match &perspective {
                        Some(p) => p.facing([
                            w0 * a.normal[0] + w1 * b.normal[0] + w2 * c.normal[0],
                            w0 * a.normal[1] + w1 * b.normal[1] + w2 * c.normal[1],
                            w0 * a.normal[2] + w1 * b.normal[2] + w2 * c.normal[2],
                        ]),
                        None => (w0 * a.normal[2] + w1 * b.normal[2] + w2 * c.normal[2]) * -sign,
                    };
                    let light = 0.62 + 0.38 * nz.abs().min(1.0);
                    let rgb = [0, 1, 2].map(|i| {
                        (f32::from(texel[i]) * tri.colour[i].clamp(0.0, 1.0) * light).min(255.0)
                            as u8
                    });
                    if let Some(slot) = colour.get_mut(at) {
                        *slot = [rgb[0], rgb[1], rgb[2], 255];
                    }
                    if let Some(d) = depth.get_mut(at) {
                        *d = z;
                    }
                }
            }
        }
        let mut out = Surface::new(w, h)?;
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0u32; 4];
                for dy in 0..ss {
                    for dx in 0..ss {
                        let p = colour[((y * ss + dy) * sw + x * ss + dx) as usize];
                        // Premultiply while averaging so the edge keeps its colour.
                        let a = u32::from(p[3]);
                        acc[0] += u32::from(p[0]) * a;
                        acc[1] += u32::from(p[1]) * a;
                        acc[2] += u32::from(p[2]) * a;
                        acc[3] += a;
                    }
                }
                if acc[3] == 0 {
                    continue;
                }
                let a = acc[3] / (ss * ss);
                out.blend(
                    x,
                    y,
                    [
                        (acc[0] / acc[3]) as u8,
                        (acc[1] / acc[3]) as u8,
                        (acc[2] / acc[3]) as u8,
                        a as u8,
                    ],
                );
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    #[test]
    fn framing_from_bounds_matches_the_engine_window_rules() {
        use super::{framing_from_bounds, ENGINE_WINDOW};
        // An upright figure 1.9 high: the engine window as asked.
        assert_eq!(
            framing_from_bounds([-0.4, 0.0, -0.2], [0.4, 1.9, 0.2], 1.0, ENGINE_WINDOW),
            ENGINE_WINDOW
        );
        // A low wide one (0.8 high, 1.6 across): shown whole, never closer than 1.05.
        let v = framing_from_bounds([-0.8, 0.0, -0.3], [0.8, 0.8, 0.3], 1.0, ENGINE_WINDOW);
        assert!(v >= 1.05, "{v}");
        // The wider the picture, the less of its width the whole-figure view needs.
        let narrow = framing_from_bounds([-0.8, 0.0, -0.3], [0.8, 0.8, 0.3], 0.5, ENGINE_WINDOW);
        let wide = framing_from_bounds([-0.8, 0.0, -0.3], [0.8, 0.8, 0.3], 2.0, ENGINE_WINDOW);
        assert!(narrow > wide);
    }

    use super::*;

    /// A bust with no geometry and a camera row, for the camera-choice rules.
    fn test_bust() -> Bust {
        Bust {
            vertices: std::sync::Arc::new(Vec::new()),
            tris: std::sync::Arc::new(Vec::new()),
            textures: Vec::new(),
            min: [-0.4, 0.0, -0.2],
            max: [0.4, 1.9, 0.2],
            object: false,
            face: None,
            shape: (0, 0),
            class: FigureClass::HERO,
            hero_body: false,
            camera: Some(crate::modelcam::ModelCamera {
                eye: [0.0, 1.6, 3.0],
                target: [0.0, 1.6, 0.0],
            }),
            eye_pull: 0.0,
            view_canvas: None,
            screen_angle: false,
            head_crop: false,
        }
    }

    /// The two engine windows: the main detail view, and the grid mode's lower one (UI-01-34b).
    #[test]
    fn the_two_engine_windows_are_the_ones_the_camera_sets() {
        assert_eq!(window_bounds(ENGINE_WINDOW), Some((1.285, 2.135 - 0.1)));
        assert_eq!(window_bounds(ENGINE_WINDOW_GRID), Some((1.0, 1.97 - 0.1)));
        // The grid window starts lower and so shows more of the figure than the main one.
        let (main_bottom, main_top) = window_bounds(ENGINE_WINDOW).unwrap();
        let (grid_bottom, grid_top) = window_bounds(ENGINE_WINDOW_GRID).unwrap();
        assert!(grid_bottom < main_bottom);
        assert!(grid_top - grid_bottom > main_top - main_bottom);
    }

    /// A height fraction is not a window: those callers keep their own framing.
    #[test]
    fn the_window_follows_the_figures_female_bit_and_only_heroes_have_it() {
        use super::{window_for, FigureClass};
        let male = FigureClass::HERO;
        let female = FigureClass {
            hero: true,
            female: true,
        };
        // Both modes, by sex: 1.285..2.135 or 1.0..1.97; the main view lowers the top by 0.1,
        // the others by 0.099 (0x00A33120).
        assert_eq!(window_for(ENGINE_WINDOW, male), Some((1.285, 2.135 - 0.1)));
        assert_eq!(
            window_for(ENGINE_WINDOW_GRID, male),
            Some((1.285, 2.135 - 0.099))
        );
        assert_eq!(window_for(ENGINE_WINDOW, female), Some((1.0, 1.97 - 0.1)));
        assert_eq!(
            window_for(ENGINE_WINDOW_GRID, female),
            Some((1.0, 1.97 - 0.099))
        );
        // A creature has no fixed window and is framed whole.
        let creature = FigureClass {
            hero: false,
            female: false,
        };
        assert_eq!(window_for(ENGINE_WINDOW, creature), None);
        let tall = super::framing_in(
            [-0.4, 0.0, -0.2],
            [0.4, 1.9, 0.2],
            1.0,
            ENGINE_WINDOW,
            creature,
        );
        assert!(
            tall > 1.0,
            "a non-hero upright figure is framed whole: {tall}"
        );
    }

    #[test]
    fn a_fraction_is_not_a_window() {
        assert_eq!(window_bounds(0.17), None);
        assert_eq!(window_bounds(1.1), None);
    }

    /// A bust holding one triangle whose apex is at `top` (model units), on [`test_bust`]'s bind
    /// bounds (so the framing input never changes) - a standing figure, then a crouched one.
    fn posed_top(top: f32) -> Bust {
        let mut bust = test_bust();
        bust.vertices = std::sync::Arc::new(vec![
            Vertex {
                position: [-0.2, top - 0.15, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 0.0],
            },
            Vertex {
                position: [0.2, top - 0.15, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 0.0],
            },
            Vertex {
                position: [0.0, top, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 0.0],
            },
        ]);
        bust.tris = std::sync::Arc::new(vec![Tri {
            v: [0, 1, 2],
            texture: None,
            colour: [1.0; 4],
        }]);
        bust
    }

    /// The topmost row of a picture that has any ink in it.
    fn ink_top(pic: &Surface) -> Option<u32> {
        (0..pic.height())
            .find(|y| (0..pic.width()).any(|x| pic.pixel(x, *y).is_some_and(|p| p[3] > 0)))
    }

    /// Round 25 (portrait25b; UI-01-241): the detail view's camera is a fixed window
    /// in model space (0x00A33120), reading no bone, no pose and no posed bound - so a figure
    /// keeps the same picture whatever clip draws, and its head moves **inside** that frame. A
    /// camera that followed the head (or re-framed on the posed bounds) would hold the head at the
    /// same row of the picture; the rendered ink is the witness here.
    #[test]
    fn the_detail_window_does_not_follow_the_pose() {
        let idle = posed_top(1.90);
        let attack = posed_top(1.60);
        // The framing input is the bind bounds the bust was built with, not the pose.
        assert_eq!(idle.max, attack.max);
        let shown = idle.window_shown(ENGINE_WINDOW).expect("the hero window");
        assert_eq!(
            shown,
            attack.window_shown(ENGINE_WINDOW).expect("the hero window"),
            "the camera does not re-frame per pose"
        );
        // The picture shows 0.9 of the 0.75-unit window (0x00B07A50), 1.3225 .. 1.9975.
        assert!(
            (shown.1 - shown.0 - 0.675).abs() < 2e-3,
            "the fixed window's picture: {}..{}",
            shown.0,
            shown.1
        );
        let h = 64;
        let idle_top = ink_top(&idle.render(h, h, ENGINE_WINDOW, false).expect("a picture"));
        let attack_top = ink_top(
            &attack
                .render(h, h, ENGINE_WINDOW, false)
                .expect("a picture"),
        );
        let (idle_top, attack_top) = (idle_top.expect("ink"), attack_top.expect("ink"));
        // 0.30 model units is 0.44 of the picture's height: about 28 of the 64 rows.
        assert!(
            attack_top > idle_top + 20,
            "the crouch moves the head down inside the still frame: rows {idle_top} -> {attack_top}"
        );
    }

    /// 0x00A31E20: a figure dressed as a hero body (a hero chest, a robe or the naked default:
    /// the library's `additionalskins`) takes the fixed window whatever its kind; a unit's own
    /// body, a hero rig's legs or head alone do not. Base (r68): an NPC in hero clothes was
    /// framed by the per-model camera (or whole when its parts had no row).
    #[test]
    fn a_hero_body_takes_the_fixed_window() {
        let unit = test_bust().with_class(FigureClass::of_kind(11, 0, false));
        assert!(!unit.window_class().hero);
        assert!(unit.uses_model_camera());
        let mut bust = test_bust();
        bust.hero_body = true;
        let bust = bust.with_class(FigureClass::of_kind(11, 0, false));
        assert!(bust.window_class().hero);
        assert!(!bust.uses_model_camera());
    }

    /// 0x00A32A10: a figure the detail view frames by its row shows nothing when its model has
    /// no row (and it takes no fixed window); a height-fraction view (an older caller) and a
    /// hero body still draw. Base (r69 before): the figure was framed whole.
    #[test]
    fn a_figure_without_a_row_or_window_shows_nothing_in_the_detail_view() {
        let mut bust = test_bust().with_class(FigureClass::of_kind(11, 0, false));
        bust.camera = None;
        assert!(bust.shows_nothing(ENGINE_WINDOW));
        assert!(bust.shows_nothing(ENGINE_WINDOW_GRID));
        assert!(!bust.shows_nothing(ENGINE_PORTRAIT));
        assert!(!bust.shows_nothing(0.17));
        assert_eq!(bust.framing(1.0, ENGINE_WINDOW), ENGINE_WINDOW);
        let pic = bust.render(16, 16, ENGINE_WINDOW, false).unwrap();
        assert!(pic.rgba8().iter().all(|b| *b == 0), "an empty picture");
        let mut hero = bust.clone();
        hero.hero_body = true;
        assert!(!hero.shows_nothing(ENGINE_WINDOW));
        let mut rowed = bust;
        rowed.camera = test_bust().camera;
        assert!(!rowed.shows_nothing(ENGINE_WINDOW));
    }

    /// 0x00A33A10: the fixed window is the avatar's (kind 10) and a kind-9 figure's only with
    /// race byte 1; a rune hero of race 0 (every hero creature of the data) and a unit take the
    /// per-model camera. Base (r68): every summoned rune hero was hero-class.
    #[test]
    fn only_the_avatar_and_a_race_one_rune_hero_take_the_fixed_window() {
        assert!(FigureClass::of_kind(10, 0, false).hero);
        assert!(FigureClass::of_kind(10, 3, true).hero);
        assert!(FigureClass::of_kind(9, 1, false).hero);
        assert!(!FigureClass::of_kind(9, 0, false).hero);
        assert!(!FigureClass::of_kind(9, 2, false).hero);
        assert!(!FigureClass::of_kind(11, 1, false).hero);
        assert!(FigureClass::of_kind(9, 0, true).female);
    }

    /// 0x00B07A50 through the detail view's cut-out (UI-01-117): the picture shows 0.9 of the
    /// window, centred on it, from straight in front, at any 4:3..16:9 screen.
    #[test]
    fn the_detail_window_shows_nine_tenths_of_the_window() {
        let male = FigureClass::HERO;
        for screen in [(1024, 768), (1920, 1080), (3840, 2160)] {
            let c = window_bust_camera(1.8, ENGINE_WINDOW, male, 166.0, screen).unwrap();
            let window = 2.135 - 0.1 - 1.285;
            let shown = c.shown.1 - c.shown.0;
            assert!((shown - 0.9 * window).abs() < 2e-3, "{screen:?}: {shown}");
            let centre = (1.285 + 2.135 - 0.1) * 0.5;
            assert!((c.target[1] - centre).abs() < 1e-5);
            assert_eq!(c.eye[0], 0.0);
            assert!(c.eye[2] > 4.0, "a perspective look from {}", c.eye[2]);
        }
    }

    /// 0x007DF350 never looks at the figure's height: a figure whose headgear reaches above the
    /// portrait's window (Warrior Ishtar's plume) keeps the window 1.39..1.99, the top cut by the
    /// picture's edge as the original cuts it; the detail view keeps our r62 lift. Base (r69): the
    /// portrait was lifted to the figure's top, 2.3 + 0.02 (the head pushed down, UI-01-120).
    #[test]
    fn the_quick_select_portrait_window_does_not_follow_the_figures_height() {
        let tall = window_bust_camera(2.3, ENGINE_PORTRAIT, FigureClass::HERO, 42.0, (1920, 1080))
            .unwrap();
        assert!((tall.shown.0 - 1.39).abs() < 1e-4, "{:?}", tall.shown);
        assert!((tall.shown.1 - 1.99).abs() < 1e-4, "{:?}", tall.shown);
        let detail =
            window_bust_camera(2.3, ENGINE_WINDOW, FigureClass::HERO, 166.0, (1920, 1080)).unwrap();
        assert!(
            detail.shown.1 > 2.3,
            "the detail view still lifts: {:?}",
            detail.shown
        );
    }

    /// UI-01-194: a camera.des row is drawn through the **view's own** angle (0x00A31F30 fed with
    /// the view's rectangle): the 166 x 166 detail view sees 0.2947, so the troll titan's row
    /// (distance 10.66) frames its whole 5.2 units. A bust that was not told its view keeps the
    /// share-based cut-out of the screen (0.0685 at 166 rows of 768).
    #[test]
    fn a_row_camera_takes_the_views_own_angle_when_the_view_is_known() {
        let mut bust = test_bust();
        bust.camera = Some(crate::modelcam::ModelCamera {
            eye: [0.0, 2.5, 10.66],
            target: [0.0, 2.5, 0.0],
        });
        let detail = bust.clone().with_view(166, 166);
        let tan = detail.row_tan_half((166.0, 166.0), (1920, 1080));
        assert!((tan - 0.2947).abs() < 1e-3, "{tan}");
        let shown = 2.0 * tan * 10.66;
        assert!(
            (shown - 6.282).abs() < 0.02,
            "the picture shows {shown} units"
        );
        // Without a view size the old cut-out stands.
        let untold = bust.row_tan_half((166.0, 166.0), (1920, 1080));
        assert!((untold - 0.0685).abs() < 1e-3, "{untold}");
        assert!(detail.row_tan_half((166.0, 166.0), (1280, 1024)) > 0.29);
    }

    /// UI-01-195: the dialog's 167 x 167 speaker square takes the **screen's** angle, not the
    /// view's share of it. At 1024 x 768 that is 0.3171 - the troll titan's row (distance 10.66)
    /// frames 6.76 units for its 5.17-unit body, 77 % of the square. The square's 167 width is the
    /// eye-pull threshold exactly, so the row keeps its own distance.
    #[test]
    fn a_dialog_square_takes_the_screens_angle_and_keeps_the_rows_distance() {
        let mut bust = test_bust();
        bust.camera = Some(crate::modelcam::ModelCamera {
            eye: [0.0, 2.5, 10.66],
            target: [0.0, 2.5, 0.0],
        });
        let square = bust.clone().with_view(167, 167).at_the_screens_angle();
        assert_eq!(square.eye_pull, 0.0, "167 is not under the threshold");
        let tan = square.row_tan_half((167.0, 167.0), (1024, 768));
        assert!((tan - 0.3171).abs() < 1e-3, "{tan}");
        let shown = 2.0 * tan * 10.66;
        assert!((shown - 6.76).abs() < 0.05, "the picture shows {shown}");
        assert!(
            (5.17 / shown - 0.77).abs() < 0.02,
            "the titan fills 77 % of the square: 5.17 of {shown}"
        );
        // The share angle the old speaker square used is 4.6x narrower, a head crop.
        let share = bust.row_tan_half((167.0, 167.0), (1024, 768));
        assert!((share - 0.0689).abs() < 1e-3, "{share}");
        // A 167 square on a 16:9 screen reads the same formula (0.3171).
        let wide = square.row_tan_half((209.0, 156.0), (1280, 720));
        assert!((wide - 0.3169).abs() < 2e-3, "{wide}");
    }

    /// 0x007DF350: the quick-select portrait shows 1.2 times its 0.5 window (0.6 model units)
    /// around the head height, 1.69 for a male figure and 1.495 for a female one.
    #[test]
    fn the_quick_select_portrait_shows_point_six_units_round_the_head() {
        let male = window_bust_camera(1.8, ENGINE_PORTRAIT, FigureClass::HERO, 42.0, (1920, 1080))
            .unwrap();
        assert!((male.shown.1 - male.shown.0 - 0.6).abs() < 1e-4);
        assert!((male.target[1] - 1.69).abs() < 1e-5);
        let female = FigureClass {
            hero: true,
            female: true,
        };
        let f = window_bust_camera(1.7, ENGINE_PORTRAIT, female, 42.0, (1920, 1080)).unwrap();
        assert!((f.target[1] - 1.495).abs() < 1e-5);
        // Any figure may be asked for (the class test is the detail view's).
        let creature = FigureClass {
            hero: false,
            female: false,
        };
        assert!(window_bust_camera(1.8, ENGINE_PORTRAIT, creature, 42.0, (1920, 1080)).is_some());
        assert!(window_bust_camera(1.8, ENGINE_WINDOW, creature, 166.0, (1920, 1080)).is_none());
    }

    /// The editor's bounds-only framing: a hero reaching the window gets the window's camera,
    /// a creature or a low model is shown whole, a broken box is no camera.
    #[test]
    fn a_camera_from_bounds_follows_the_engine_rules() {
        let screen = (1920, 1080);
        let hero = bust_camera_from_bounds(
            [-0.4, 0.0, -0.2],
            [0.4, 1.9, 0.2],
            1.0,
            ENGINE_WINDOW,
            FigureClass::HERO,
            (166, 166),
            screen,
        )
        .unwrap();
        assert_eq!(
            Some(hero),
            window_bust_camera(1.9, ENGINE_WINDOW, FigureClass::HERO, 166.0, screen)
        );
        let wolf = bust_camera_from_bounds(
            [-0.3, 0.0, -0.9],
            [0.3, 0.9, 0.9],
            1.0,
            ENGINE_WINDOW,
            FigureClass::HERO,
            (166, 166),
            screen,
        )
        .unwrap();
        // Shown whole: the shown rows hold the whole model, centred on it.
        assert!(wolf.shown.0 < 0.0 && wolf.shown.1 > 0.9, "{:?}", wolf.shown);
        assert!((wolf.target[1] - 0.45).abs() < 1e-5);
        assert!(
            wolf.eye[2] > 0.9,
            "the eye stands clear of the model's front"
        );
        assert!(bust_camera_from_bounds(
            [f32::NAN, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            1.0,
            ENGINE_WINDOW,
            FigureClass::HERO,
            (166, 166),
            screen,
        )
        .is_none());
    }

    /// A figure taller than the engine's window is framed by a lifted window of the engine's
    /// own height (round 62, the owner's portrait_height finding): the head stays inside; a
    /// normal figure is unchanged.
    #[test]
    fn a_tall_figure_lifts_the_window_head_inside() {
        let (bottom, top) = window_bounds(ENGINE_WINDOW).unwrap();
        // A 1.95-high hero: the engine window as the camera sets it.
        assert_eq!(render_window(bottom, top, 1.95), (bottom, top));
        // A 3-unit giant: the window rides up with the head, its height (and framing) kept.
        let (b, t) = render_window(bottom, top, 3.0);
        assert!(t > 3.0, "the head is inside the frame");
        assert!(b > bottom, "the window moved up with the head");
        assert!((t - b - (top - bottom)).abs() < 1e-4, "the height is kept");
    }
}
