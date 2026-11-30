// SPDX-License-Identifier: GPL-3.0-or-later
//! The preview's GPU side: one model in a one-node scene, drawn offscreen into an RGBA picture.
//!
//! The editor's window has its own device (the shell's), but the preview cannot borrow it from
//! the panel code (`dbedit::view` has no `State`), so it keeps a device of its own, made once per
//! process exactly as the game's creation-screen preview does (`sf_render::hero_preview`). The
//! frame is rendered offscreen and read back; egui draws it as an ordinary texture, so no shell
//! wiring is needed for the picture.
//!
//! Two kinds of model share the scene: a dressed **figure** (posed per frame from one of its clips,
//! [`Shown::frame`]) and a **static** building or map object ([`super::static_model`]), whose mesh
//! never moves.

use super::camera::{camera, fit_camera, portrait_camera, Orbit, FACING};
use super::static_model::{self, StaticModel};
use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::scene::{Mesh, Scene};
use sf_render::{Camera, CameraSpec, ClipKind, FigureModel, Vec3};

/// The picture's format: sRGB bytes, the colour space egui's textures take (the creation preview
/// uses the same, `sf_render::hero_preview::wgpu_format`).
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The device the editor's previews share: made once per process (a device costs hundreds of
/// milliseconds), `None` on a machine without a GPU adapter.
pub fn context() -> Option<GpuContext> {
    static CONTEXT: std::sync::OnceLock<Option<GpuContext>> = std::sync::OnceLock::new();
    CONTEXT
        .get_or_init(|| match GpuContext::create() {
            Ok(context) => context,
            Err(error) => {
                eprintln!("editor: the preview has no device: {error}");
                None
            }
        })
        .clone()
}

/// What the scene holds.
enum Loaded {
    /// A dressed figure, posed from its clips (boxed: the model is by far the larger variant).
    Figure(Box<FigureModel>),
    /// A building or map object's static model: the scene's own nodes are the model, so only its
    /// name line is kept here.
    Static { parts: Vec<String>, animated: bool },
}

/// One loaded model in its scene, ready to be posed and drawn.
pub struct Shown {
    renderer: GpuRenderer,
    scene: Scene,
    loaded: Loaded,
    /// The model's bounds in the posed (renderer) space: where the orbit looks and how tall the
    /// framing is.
    centre: Vec3,
    height: f32,
    /// A static model's reach from its centre: `(footprint half diagonal, half height)`, which
    /// frames a building that is wider than it is tall (`camera::fit_camera`). `None` for a
    /// figure, which the height frames.
    extent: Option<(f32, f32)>,
}

impl Shown {
    /// Upload a figure as the preview's only node.
    pub fn new(context: &GpuContext, model: FigureModel) -> Result<Shown, String> {
        let vertices = model.pose_looped(Some(ClipKind::Idle), 0.0, FACING);
        let mut mesh = model.mesh.clone();
        mesh.vertices = vertices;
        let (low, high) = mesh
            .bounds()
            .ok_or_else(|| "the model has no vertices".to_string())?;
        // The vertical centre is the box's middle (feet to head), the horizontal one the mean of
        // the posed vertices: a two-handed weapon sticks out sideways and would otherwise pull the
        // figure off the picture's centre while its few vertices carry no weight.
        let mut sum = Vec3::new(0.0, 0.0, 0.0);
        let mut count = 0.0_f32;
        for vertex in &mesh.vertices {
            sum = sum + Vec3::new(vertex.position[0], 0.0, vertex.position[2]);
            count += 1.0;
        }
        let mean = sum.scale(1.0 / count.max(1.0));
        let centre = Vec3::new(mean.x, (low.y + high.y) * 0.5, mean.z);
        let height = (high.y - low.y).max(0.1);
        if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
            eprintln!(
                "editor: preview bounds low {low:?} high {high:?} -> centre {centre:?}, height {height}"
            );
        }
        let scene = scene_of(&model, mesh, camera(centre, height, Orbit::default()));
        let renderer = GpuRenderer::new(context, &scene, FORMAT).map_err(|e| e.to_string())?;
        Ok(Shown {
            renderer,
            scene,
            loaded: Loaded::Figure(Box::new(model)),
            centre,
            height,
            extent: None,
        })
    }

    /// Upload a building's or object's static model as the preview's own scene.
    pub fn new_static(context: &GpuContext, model: StaticModel) -> Result<Shown, String> {
        let centre = static_model::centre(&model);
        let height = static_model::height(&model);
        let extent = static_model::extent(&model);
        let mut scene = model.scene;
        scene.camera = CameraSpec::named(
            "object preview",
            fit_camera(centre, extent.0, extent.1, Orbit::default()),
        );
        let renderer = GpuRenderer::new(context, &scene, FORMAT).map_err(|e| e.to_string())?;
        Ok(Shown {
            renderer,
            scene,
            loaded: Loaded::Static {
                parts: model.parts,
                animated: model.animated,
            },
            centre,
            height,
            extent: Some(extent),
        })
    }

    /// The orbit camera of what is shown: a figure by its height, a building or object by the
    /// box it occupies.
    fn orbit_camera(&self, orbit: Orbit) -> Camera {
        match self.extent {
            Some((half_width, half_height)) => {
                fit_camera(self.centre, half_width, half_height, orbit)
            }
            None => camera(self.centre, self.height, orbit),
        }
    }

    /// The figure model, when the preview shows one.
    pub fn figure(&self) -> Option<&FigureModel> {
        match &self.loaded {
            Loaded::Figure(model) => Some(model.as_ref()),
            Loaded::Static { .. } => None,
        }
    }

    /// Every clip the model ships, in the animation family's order (`ClipKind`). Empty for a
    /// static model.
    pub fn clip_kinds(&self) -> Vec<ClipKind> {
        self.figure()
            .map(FigureModel::clip_kinds)
            .unwrap_or_default()
    }

    /// Whether the model is static (a building or a map object).
    pub fn is_static(&self) -> bool {
        matches!(self.loaded, Loaded::Static { .. })
    }

    /// Whether a static model's body is a kind with a moving part, shown at rest here.
    pub fn is_animated(&self) -> bool {
        matches!(self.loaded, Loaded::Static { animated: true, .. })
    }

    /// The library meshes a static model was built from (empty for a figure).
    pub fn parts(&self) -> &[String] {
        match &self.loaded {
            Loaded::Static { parts, .. } => parts,
            Loaded::Figure(_) => &[],
        }
    }

    /// Draw the model at clip time `seconds` (of `clip`, idle when `None`) from `orbit`, `width` x
    /// `height` pixels (background transparent: the panel's own tone shows behind the model).
    pub fn frame(
        &mut self,
        context: &GpuContext,
        clip: Option<ClipKind>,
        seconds: f32,
        orbit: Orbit,
        width: u32,
        height: u32,
    ) -> Result<Frame, String> {
        if let Loaded::Figure(model) = &self.loaded {
            let vertices = model.pose_looped(clip, seconds, FACING);
            self.renderer
                .update_mesh_vertices(&context.queue, 0, &vertices);
        }
        self.renderer.set_camera(self.orbit_camera(orbit));
        self.renderer
            .render_offscreen(
                &context.device,
                &context.queue,
                &self.scene,
                width.max(1),
                height.max(1),
                FORMAT,
            )
            .map_err(|e| e.to_string())
    }
}

impl Shown {
    /// Draw the model at clip time `seconds` as the game's portrait: the bust framing of
    /// `camera::portrait_camera`, a `size` x `size` picture. A static model is framed by the orbit
    /// camera instead (it has no head to crop at).
    pub fn frame_portrait(
        &mut self,
        context: &GpuContext,
        clip: Option<ClipKind>,
        seconds: f32,
        orbit: Orbit,
        size: u32,
    ) -> Result<Frame, String> {
        let camera = match &self.loaded {
            Loaded::Figure(model) => {
                let vertices = model.pose_looped(clip, seconds, FACING);
                let positions: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
                self.renderer
                    .update_mesh_vertices(&context.queue, 0, &vertices);
                portrait_camera(&positions, orbit.yaw)
                    .ok_or_else(|| "the model has no vertices".to_string())?
            }
            Loaded::Static { .. } => self.orbit_camera(orbit),
        };
        self.renderer.set_camera(camera);
        self.renderer
            .render_offscreen(
                &context.device,
                &context.queue,
                &self.scene,
                size.max(1),
                size.max(1),
                FORMAT,
            )
            .map_err(|e| e.to_string())
    }
}

/// A scene holding the model as one skinned figure node at the origin (`Scene::of_model`,
/// GAME-WINDOW: the one-model scene for previews).
fn scene_of(model: &FigureModel, mesh: Mesh, camera: Camera) -> Scene {
    Scene::of_model(model, mesh, camera)
}

/// Write `frame` as a PNG (the game-facing writer every capture uses).
pub fn write_png(path: &std::path::Path, frame: &Frame) -> Result<(), String> {
    sf_render::write_png(path, frame).map_err(|e| e.to_string())
}
