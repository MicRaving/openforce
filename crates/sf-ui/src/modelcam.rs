// SPDX-License-Identifier: GPL-3.0-or-later
//! The detail view's per-model cameras (`data/camera.des`, round 64).
//!
//! The detail view of every figure that is not hero-class (the avatar and the rune heroes use
//! the fixed window, [`crate::bust::ENGINE_WINDOW`]) is drawn by the per-model camera
//! 0x00A33050 -> 0x00A32A10: it looks a row up by the figure's model name in a table the
//! function 0x00A321C0 fills from `data/camera.des` (log strings "Camera description file not
//! found!" / "not loaded!", channel "DetailView"). A row is `name`, `from` (the eye), `to` (the
//! target), `light` (reserved) and `distance` (debugging only), in the model's own z-up space;
//! the camera looks at the target from the file's eye moved out to 2.41 times its distance
//! ([`EYE_STRETCH`]).
//!
//! **The projection is a cut-out of a screen-wide one** (UI-01-117). The view creates its camera
//! with the world camera's kind of frustum for the whole screen (0x00A31F30: near 0.5, the
//! horizontal angle [`screen_fov`] from the screen's aspect, the vertical one through that
//! aspect), and every draw shifts that projection so the view rectangle's centre is its centre
//! (0x00B078F0) and clips to the rectangle (0x00B07D90 -> 0x007B5040). So the angle the view sees
//! is the screen's angle times the view's share of the screen: [`view_tan_half`]. The 166 x 166
//! detail view sees about 7 degrees, not the whole-view 30 degrees ours used until r68 (30.0 is
//! the `[0]` row's `distance` field, UI-01-111).
//!
//! Our busts stand y-up with the figure's front toward +z, so a row's `(x, y, z)` becomes
//! `(x, z, -y)`.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The UI canvas height the view rectangles are given in (the 1024 x 768 layout, UI-01-02):
/// the screen's share of a view is its canvas height over this.
pub const CANVAS_HEIGHT: f32 = 768.0;

/// The divisor 0x00A31F30 applies to the half screen width over the screen height before the
/// arc tangent: it makes a 4:3 screen's angle exactly the base angle [`BASE_FOV`].
const FOV_ASPECT_DIVISOR: f64 = 0.647464;

/// The base angle of 0x00A31F30's formula (radians): a 4:3 screen's horizontal angle.
pub const BASE_FOV: f32 = 0.8;

/// How fast the angle widens past the base on a wider screen (0x00A31F30).
const FOV_WIDENING: f32 = 1.6;

/// The detail view camera's horizontal angle (radians) for a `screen_w` x `screen_h` screen
/// (0x00A31F30): `(atan((w/2) / h / 0.647464) - 0.8) * 1.6 + 0.8`, `w/2` an integer halving.
/// 0.8 on a 4:3 screen, about 1.026 on 16:9.
pub fn screen_fov(screen_w: u32, screen_h: u32) -> f32 {
    let half = f64::from(screen_w / 2);
    let h = f64::from(screen_h.max(1));
    let a = (half / h / FOV_ASPECT_DIVISOR).atan() as f32;
    (a - BASE_FOV) * FOV_WIDENING + BASE_FOV
}

/// The tangent of half the screen's vertical angle: the frustum's half width at the near plane
/// is `0.5 * tan(fov / 2)` and its half height that over the screen's aspect (0x00A31F30). The
/// formula keeps it nearly constant (0.3171 on 4:3, 0.3170 on 16:9; 0.300 on 21:9).
pub fn screen_vertical_tan(screen_w: u32, screen_h: u32) -> f32 {
    let aspect = screen_w.max(1) as f32 / screen_h.max(1) as f32;
    (screen_fov(screen_w, screen_h) * 0.5).tan() / aspect
}

/// The tangent of half the vertical angle a view `canvas_h` canvas rows high sees through the
/// screen-wide projection (0x00B078F0 shifts it to the view's centre, the clip is the view): the
/// view's share of the screen's height times the screen's [`screen_vertical_tan`].
pub fn view_tan_half(canvas_h: f32, screen_w: u32, screen_h: u32) -> f32 {
    (canvas_h.max(1.0) / CANVAS_HEIGHT) * screen_vertical_tan(screen_w, screen_h)
}

/// How far the loader moves every row's eye on along the line from the target through the file's
/// eye, as a multiple of that line (`0x00A321C0`, per component: `eye = from + 1.41 x (from -
/// to)`), so the eye stands 2.41 times as far as the file says. Until uifix27 ours took the file's
/// eye and widened the view's angle (0.2947, 0.3171) to make up for it.
pub const EYE_STRETCH: f32 = 1.41;

/// How far 0x00A32A10 pulls the eye back from the target, along the target-to-eye line, in a
/// view narrower than [`PULL_BELOW_WIDTH`] (model units).
pub const EYE_PULL: f32 = 1.2;

/// The view width (UI canvas pixels, the control rectangle's third value) below which the eye is
/// pulled back: the single detail view (166 wide) is; the dialog's 167 x 167 speaker square is
/// exactly the threshold and keeps the row's own distance (UI-01-195).
pub const PULL_BELOW_WIDTH: u32 = 167;

/// The eye pull of a view `canvas_width` canvas pixels wide.
pub fn eye_pull_for(canvas_width: u32) -> f32 {
    if canvas_width < PULL_BELOW_WIDTH {
        EYE_PULL
    } else {
        0.0
    }
}

impl ModelCamera {
    /// This camera for a model drawn `scale` times its authored size (a unit's own scale, as a
    /// Troll Titan or Sharknar carry): a row is authored on the unscaled model and aims at its
    /// chin, so the eye and the target grow with the model about its feet (the origin) and the
    /// head stays in the picture. A scale that is not a positive number leaves the row as it is.
    pub fn scaled(self, scale: f32) -> ModelCamera {
        if !(scale.is_finite() && scale > 0.0) {
            return self;
        }
        let by = |p: [f32; 3]| [p[0] * scale, p[1] * scale, p[2] * scale];
        ModelCamera {
            eye: by(self.eye),
            target: by(self.target),
        }
    }

    /// This camera with its eye moved `pull` units further from the target (0x00A32A10).
    pub fn pulled(self, pull: f32) -> ModelCamera {
        let d = [
            self.eye[0] - self.target[0],
            self.eye[1] - self.target[1],
            self.eye[2] - self.target[2],
        ];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len <= 0.0 || pull == 0.0 {
            return self;
        }
        let k = pull / len;
        ModelCamera {
            eye: [
                self.eye[0] + d[0] * k,
                self.eye[1] + d[1] * k,
                self.eye[2] + d[2] * k,
            ],
            target: self.target,
        }
    }
}

/// One camera row in the busts' y-up space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelCamera {
    pub eye: [f32; 3],
    pub target: [f32; 3],
}

/// The rows of `camera.des` by model name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelCameras {
    rows: HashMap<String, ModelCamera>,
}

/// The file's field names.
const NAME_KEY: &str = "name";
const EYE_KEY: &str = "from";
const TARGET_KEY: &str = "to";

/// The value of key = value when the line is that field.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (k, v) = line.split_once('=')?;
    (k.trim() == key).then(|| v.trim())
}

fn triple(text: &str) -> Option<[f32; 3]> {
    let mut parts = text.split(',').map(|p| p.trim().parse::<f32>());
    let x = parts.next()?.ok()?;
    let y = parts.next()?.ok()?;
    let z = parts.next()?.ok()?;
    Some([x, y, z])
}

/// A file row's eye moved out from its target as the loader stores it ([`EYE_STRETCH`]).
fn stretched_eye([x, y, z]: [f32; 3], [tx, ty, tz]: [f32; 3]) -> [f32; 3] {
    let out = |from: f32, to: f32| from + EYE_STRETCH * (from - to);
    [out(x, tx), out(y, ty), out(z, tz)]
}

/// The model's z-up point as the busts' y-up point (front toward +z).
fn to_bust_space(p: [f32; 3]) -> [f32; 3] {
    [p[0], p[2], -p[1]]
}

impl ModelCameras {
    /// Read the table. A row without a name (the default row `[0]`), eye or target is skipped.
    pub fn parse(text: &str) -> ModelCameras {
        let mut rows = HashMap::new();
        let (mut name, mut from, mut to): (Option<String>, Option<[f32; 3]>, Option<[f32; 3]>) =
            (None, None, None);
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with("//") {
                continue;
            }
            if line.starts_with('[') || line == "}" {
                if let (Some(n), Some(f), Some(t)) = (name.take(), from.take(), to.take()) {
                    if !n.is_empty() {
                        rows.insert(
                            n,
                            ModelCamera {
                                eye: to_bust_space(stretched_eye(f, t)),
                                target: to_bust_space(t),
                            },
                        );
                    }
                }
                (name, from, to) = (None, None, None);
                continue;
            }
            if let Some(v) = field(line, NAME_KEY) {
                name = Some(v.trim_matches('"').to_string());
            } else if let Some(v) = field(line, EYE_KEY) {
                from = triple(v);
            } else if let Some(v) = field(line, TARGET_KEY) {
                to = triple(v);
            }
        }
        ModelCameras { rows }
    }

    /// The camera of the model `name`.
    pub fn get(&self, name: &str) -> Option<ModelCamera> {
        self.rows.get(name).copied()
    }

    /// How many rows the table has.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the table has no row.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

static TABLE: OnceLock<ModelCameras> = OnceLock::new();

/// Keep the install's table for the run (the first one read stays).
pub fn install(table: ModelCameras) {
    let _ = TABLE.set(table);
}

/// How many rows the loaded table has (0: none loaded).
pub fn rows() -> usize {
    TABLE.get().map_or(0, ModelCameras::len)
}

/// The camera of a figure model named `name` (`+` joins the stems of a dressed figure's parts:
/// the first stem that has a row wins), when the install's table is loaded and has one.
pub fn lookup(name: &str) -> Option<ModelCamera> {
    let table = TABLE.get()?;
    name.split('+').find_map(|stem| table.get(stem))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "// Camera Settings for the DetailView.\n\n[0]\n{\n        name = \"\"\n        from = 30.000000 , 0.000000 , 0.000000\n          to = 0.000000 , 0.000000 , 0.000000\n}\n[127]\n{\n        name = \"figure_animal_bear_black\"\n        from = -1.241362 , -4.578969 , 1.243744\n          to = 0.066944 , -0.104766 , 0.570001\n       light = 0.000000 , 0.000000 , 0.000000\n    distance = 4.709998\n}\n";

    #[test]
    fn a_row_is_read_by_name_and_turned_to_the_busts_y_up_space() {
        let table = ModelCameras::parse(SAMPLE);
        // The unnamed default row is not a model's.
        assert_eq!(table.len(), 1);
        let cam = table.get("figure_animal_bear_black").unwrap();
        // z-up (x, y, z) -> y-up (x, z, -y): the bear's front (-y) looks toward +z.
        // The eye is moved out by 1.41 times the file's eye-to-target line (0x00A321C0).
        let out = |from: f32, to: f32| from + EYE_STRETCH * (from - to);
        assert_eq!(
            cam.eye,
            [
                out(-1.241_362, 0.066_944),
                out(1.243_744, 0.570_001),
                -out(-4.578_969, -0.104_766),
            ]
        );
        assert_eq!(cam.target, [0.066_944, 0.570_001, 0.104_766]);
        assert!(table.get("figure_unknown").is_none());
    }

    #[test]
    fn a_narrow_view_pulls_the_eye_back_along_the_view_line() {
        // The single detail view is 166 wide: pulled; the dialog's square (174) is not.
        assert_eq!(eye_pull_for(166), 1.2);
        assert_eq!(eye_pull_for(174), 0.0);
        let cam = ModelCamera {
            eye: [0.0, 1.0, 2.0],
            target: [0.0, 1.0, 0.0],
        };
        let pulled = cam.pulled(1.2);
        assert!((pulled.eye[2] - 3.2).abs() < 1e-6);
        assert_eq!(pulled.target, cam.target);
    }

    /// 0x00A31F30: the angle is the base 0.8 on a 4:3 screen and widens with the aspect, the
    /// vertical angle staying (nearly) the same.
    #[test]
    fn the_view_cameras_angle_follows_the_screens_aspect() {
        assert!((screen_fov(1024, 768) - 0.8).abs() < 1e-4);
        assert!((screen_fov(1920, 1080) - 1.0262).abs() < 1e-3);
        let v43 = screen_vertical_tan(1024, 768);
        let v169 = screen_vertical_tan(1920, 1080);
        assert!((v43 - 0.3171).abs() < 1e-3, "{v43}");
        assert!((v43 - v169).abs() < 1e-3, "{v43} {v169}");
        assert!(screen_vertical_tan(2560, 1080) < v169);
    }

    /// 0x00B078F0: the view is a cut-out of the screen-wide projection, so the detail view
    /// (166 canvas rows of 768) sees about 7 degrees, far narrower than the 30 ours used.
    #[test]
    fn the_detail_view_sees_its_share_of_the_screens_angle() {
        let t = view_tan_half(166.0, 1920, 1080);
        let degrees = (t.atan() * 2.0).to_degrees();
        assert!((7.5..8.5).contains(&degrees), "{degrees}");
        // A view twice as high sees (the tangent of) twice the angle.
        assert!((view_tan_half(332.0, 1920, 1080) - 2.0 * t).abs() < 1e-6);
    }

    /// O2-7: a row is authored on the unscaled model; a unit drawn at its own scale (Sharknar's
    /// mentalist body 1.08, a Troll Titan 0.9) takes the row grown about the feet, so the picture
    /// shows the same part of the model whatever the unit's scale. Sharknar's head was cut off
    /// at the top with the row left as it is.
    #[test]
    fn a_scaled_model_takes_its_row_scaled_about_its_feet() {
        let cam = ModelCamera {
            eye: [1.0, 1.8, 3.3],
            target: [0.0, 1.58, 0.0],
        };
        let scaled = cam.scaled(1.08);
        assert!((scaled.target[1] - 1.58 * 1.08).abs() < 1e-5);
        assert!((scaled.eye[2] - 3.3 * 1.08).abs() < 1e-5);
        assert_eq!(cam.scaled(1.0), cam);
        assert_eq!(cam.scaled(0.0), cam);
        assert_eq!(cam.scaled(f32::NAN), cam);
    }

    /// 0x00A321C0 with the retail rows of the Coldmark dwarf and the Wulfgar soldier: the eye
    /// stands 2.41 times the file's distance out, and the dialog's 167 square (no pull) then
    /// shows about 1 and 1.2 model units round the target - head and chest.
    #[test]
    fn a_human_row_frames_head_and_chest() {
        let table = ModelCameras::parse(
            "[1]\n{\n name = \"dwarf\"\n from = 0.814584 , -2.779578 , 1.509289\n to = -0.000480 , 0.028795 , 0.990002\n}\n[2]\n{\n name = \"soldier\"\n from = 1.036982 , -3.343402 , 1.798406\n to = 0.008949 , 0.005553 , 1.580000\n}\n[3]\n",
        );
        let shown = |name: &str| {
            let cam = table.get(name).unwrap();
            let d: f32 = (0..3)
                .map(|i| (cam.eye[i] - cam.target[i]).powi(2))
                .sum::<f32>()
                .sqrt();
            let half = d * view_tan_half(167.0, 1280, 720);
            (d, cam.target[1] - half, cam.target[1] + half)
        };
        let (d, low, high) = shown("dwarf");
        assert!((d - 2.41 * 2.970_007).abs() < 1e-2, "{d}");
        // The dwarf stands 1.47: waist to just over the helmet.
        assert!(
            (low - 0.50).abs() < 0.03 && (high - 1.48).abs() < 0.03,
            "{low} {high}"
        );
        let (d, low, high) = shown("soldier");
        assert!((d - 2.41 * 3.509_993).abs() < 1e-2, "{d}");
        assert!(
            (low - 1.00).abs() < 0.03 && (high - 2.16).abs() < 0.03,
            "{low} {high}"
        );
    }

    #[test]
    fn a_dressed_figures_joined_stems_find_the_first_row() {
        install(ModelCameras::parse(SAMPLE));
        assert!(lookup("figure_human_armsman_cold+figure_animal_bear_black").is_some());
        assert!(lookup("figure_human_armsman_cold").is_none());
    }
}
