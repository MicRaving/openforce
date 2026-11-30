// SPDX-License-Identifier: GPL-3.0-or-later
//! The hero preview of the character-creation screen (UI-01-21, `dvDetailViewMain`).
//!
//! One figure model stands alone in an offscreen view, idle-animated on a loop, and is drawn into
//! an RGBA picture whose background is transparent, so the shell can lay it over the screen's own
//! art at the preview rectangle. The model is the dressed hero ([`crate::Art::dress`]); a new
//! model is set whenever the head, the sex or the school changes.
//!
//! **A live 3-D figure (M-A L4 vis-l7).** The idle movie is `kDrwPlayLooped`
//! (`object/object_figure_init.lua`, `kGdJobDefault = {"idle"; mode = kDrwPlayLooped}`), so the
//! preview wraps its time over the clip's length ([`FigureModel::pose_looped`]) instead of
//! freezing on the last key after one pass; the hero also turns slowly about the vertical axis,
//! showing its profile and its front, so the panel reads as a figure and not a cut-out. The turn
//! is ours (draft): the engine's own `CUiDetailView` turn is not decoded.
//!
//! The background is transparent, not a black plate: the creation screen's own art stays behind
//! the hero, as in the original's `charactercreation_original.png`.

use crate::camera::{Camera, CameraSpec};
use crate::capture::gpu_lock;
use crate::error::R;
use crate::figure_anim::ClipKind;
use crate::figure_model::FigureModel;
use crate::gpu::{Frame, GpuContext, GpuRenderer};
use crate::math::{Mat4, Vec3};
use crate::scene::{Node, NodeKind, Scene};

/// The yaw (about the vertical axis) that turns the hero to face the camera: the model faces game
/// -y, which the preview camera looks at.
const FACING: f32 = -std::f32::consts::FRAC_PI_2;
/// How much of the preview's height the figure fills.
const FILL: f32 = 0.92;
/// How far the hero turns either way, radians (ours, draft: about 37 degrees; the original's
/// detail-view turn is not decoded).
const TURN_AMPLITUDE: f32 = 0.65;
/// How fast the turn swings, radians per second (a full there-and-back in about 26 s).
const TURN_RATE: f32 = 0.24;

/// The most models one preview renderer takes on before it is built afresh: each change of the
/// head, the sex or the school appends a model to the renderer's scene (ours, perf2-r39).
const MODELS_PER_RENDERER: usize = 12;

/// The hero model in its own offscreen view.
pub struct HeroPreview {
    context: GpuContext,
    shown: Option<Shown>,
    /// The last picture and what it was drawn for (pose frame, width, height): the creation
    /// screen asks every window frame, the pose moves at [`PREVIEW_FPS`] (perf2-r39).
    last: Option<((u64, u32, u32), Frame)>,
}

/// The rate the preview's idle clip and turn are posed at, frames a second: the game's own
/// figure pose rate (`play/figures.rs` `POSE_FPS`).
const PREVIEW_FPS: f64 = 30.0;

struct Shown {
    renderer: GpuRenderer,
    scene: Scene,
    model: FigureModel,
    /// The scene mesh of the model shown (the earlier models' nodes are hidden).
    mesh: usize,
    /// The model's bounds in the posed (renderer) space: its centre and height.
    centre: Vec3,
    height: f32,
}

/// The device the hero previews share (ours, perf2-r39): made once per process, not each time the
/// creation screen opens (a device is hundreds of milliseconds).
fn preview_context() -> R<Option<GpuContext>> {
    static CONTEXT: std::sync::Mutex<Option<GpuContext>> = std::sync::Mutex::new(None);
    let mut held = CONTEXT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if held.is_none() {
        *held = GpuContext::create()?;
    }
    Ok(held.clone())
}

impl HeroPreview {
    /// A preview over the previews' device, or `Ok(None)` when this machine has no GPU adapter.
    pub fn new() -> R<Option<HeroPreview>> {
        let _gpu = gpu_lock();
        Ok(preview_context()?.map(|context| HeroPreview {
            context,
            shown: None,
            last: None,
        }))
    }

    /// Show `model` from now on (replacing the previous one). The model is appended to the
    /// renderer it shares with the models shown before (their nodes hidden), so a click through
    /// the heads uploads a model and does not build every pipeline again (ours, perf2-r39).
    pub fn set_model(&mut self, model: FigureModel) -> R<()> {
        let _gpu = gpu_lock();
        self.last = None;
        let mut mesh = model.mesh.clone();
        mesh.vertices = model.pose_looped(Some(ClipKind::Idle), 0.0, FACING);
        let (lo, hi) = mesh
            .bounds()
            .unwrap_or((Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0)));
        let centre = (lo + hi).scale(0.5);
        let height = (hi.y - lo.y).max(0.1);
        let node = |mesh: usize| Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Figure,
            label: "hero preview".to_string(),
            skinned: true,
        };
        if let Some(mut shown) = self.shown.take() {
            if shown.scene.nodes.len() < MODELS_PER_RENDERER {
                let mut scene = shown.scene.clone();
                for n in &mut scene.nodes {
                    n.transform = crate::live::hidden_transform();
                }
                let index = scene.add_model(
                    mesh.clone(),
                    model.materials.clone(),
                    model.textures.clone(),
                );
                scene.push_node(node(index));
                scene.camera = CameraSpec::named("preview", camera_for(centre, height));
                if shown.renderer.extend(&self.context, &scene)? {
                    let transforms: Vec<Mat4> = scene.nodes.iter().map(|n| n.transform).collect();
                    shown.renderer.set_node_transforms(&transforms);
                    self.shown = Some(Shown {
                        renderer: shown.renderer,
                        scene,
                        model,
                        mesh: index,
                        centre,
                        height,
                    });
                    return Ok(());
                }
            }
        }
        let mut scene = Scene::empty();
        let index = scene.add_model(mesh, model.materials.clone(), model.textures.clone());
        scene.push_node(node(index));
        scene.camera = CameraSpec::named("preview", camera_for(centre, height));
        let mut renderer = GpuRenderer::new(&self.context, &scene, wgpu_format())?;
        // The figure is drawn on nothing: the screen's own art shows behind it.
        renderer.set_clear_alpha(0.0);
        self.shown = Some(Shown {
            renderer,
            scene,
            model,
            mesh: index,
            centre,
            height,
        });
        Ok(())
    }

    /// Whether a model is set.
    pub fn has_model(&self) -> bool {
        self.shown.is_some()
    }

    /// Draw the model `seconds` into its looping idle clip, `width` x `height` pixels, background
    /// transparent. `Ok(None)` when no model is set.
    pub fn render(&mut self, seconds: f32, width: u32, height: u32) -> R<Option<Frame>> {
        let Some(shown) = self.shown.as_mut() else {
            return Ok(None);
        };
        // The pose's frame: the picture changes at most PREVIEW_FPS times a second.
        let frame = (f64::from(seconds.max(0.0)) * PREVIEW_FPS).floor() as u64;
        let key = (frame, width, height);
        if let Some((held, picture)) = &self.last {
            if *held == key {
                return Ok(Some(picture.clone()));
            }
        }
        let seconds = (frame as f64 / PREVIEW_FPS) as f32;
        let _gpu = gpu_lock();
        let yaw = FACING + TURN_AMPLITUDE * (seconds * TURN_RATE).sin();
        let vertices = shown.model.pose_looped(Some(ClipKind::Idle), seconds, yaw);
        shown
            .renderer
            .update_mesh_vertices(&self.context.queue, shown.mesh, &vertices);
        shown
            .renderer
            .set_camera(camera_for(shown.centre, shown.height));
        let picture = shown.renderer.render_offscreen(
            &self.context.device,
            &self.context.queue,
            &shown.scene,
            width,
            height,
            wgpu_format(),
        )?;
        self.last = Some((key, picture.clone()));
        Ok(Some(picture))
    }
}

fn wgpu_format() -> wgpu::TextureFormat {
    wgpu::TextureFormat::Rgba8UnormSrgb
}

/// A frontal camera that frames the figure's height.
fn camera_for(centre: Vec3, height: f32) -> Camera {
    let fov = Camera::look_at(Vec3::ZERO, Vec3::Y, Vec3::Y).fov_y_radians();
    let distance = (height * 0.5 / FILL) / (fov * 0.5).tan();
    let eye = Vec3::new(centre.x, centre.y, centre.z - distance);
    Camera::look_at(eye, centre, Vec3::Y).with_clip(distance * 0.05, distance * 4.0)
}
