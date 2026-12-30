// SPDX-License-Identifier: GPL-3.0-or-later
//! The live preview: the effect playing offscreen through the renderer's own effect pass.
//!
//! The picture is the engine's: [`EffectArt::load`] loads the meshes and textures the effect's
//! elements name, [`sf_render::effects::evaluate`] walks the object tree for one moment, and
//! [`EffectBatch::build`] turns what it emits into the triangles the effect pass draws
//! (EFFECT-01-11). [`GpuRenderer::attach_effects`] and `set_effect_batch` are the renderer's own
//! entry points, and `render_offscreen` reads the frame back, which is drawn as an egui texture.
//! Read-only use of the renderer: nothing here changes what the game draws.
//!
//! The scene is a stand-in, not a map: a ground plane, and - in the figure mode - a plain body of
//! 1.8 world units the size of a person, so a light and a ground pool can be judged against
//! something. The effect is placed at the origin, at a point or on the stand-in figure's bones
//! (`Anchor::standing`), and the scene's neutral light is the renderer's default.
//!
//! Cost: the device is made once per process (as the unit preview's is), the art and the renderer
//! are rebuilt only when the effect's meshes change, and a picture is rendered only when the clock,
//! the camera or the effect changed, at about twenty a second (a still effect costs nothing).

use std::collections::BTreeSet;

use crate::ui::icons::Icon;
use crate::ui::widgets::{self, ButtonKind};

use egui::RichText;
use sf_render::effects::eval::Anchor;
use sf_render::effects::movie::Frame as FxFrame;
use sf_render::effects::{
    evaluate, EffectArt, EffectBatch, EffectInstance, EffectLibrary, Emitted, Placement,
};
use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::Mat4;
use sf_render::scene::{Material, Mesh, Node, NodeKind, Scene, SubMeshRange, Vertex};
use sf_render::{Art, Camera, CameraSpec, Vec3};

use super::bounds;
use super::doc::FxDoc;

/// The picture's format: sRGB bytes, the colour space egui's textures take.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// How often a playing preview is redrawn (frames per second).
const PREVIEW_FPS: f32 = 20.0;
/// The stand-in figure's height, world units (a person).
pub const FIGURE_HEIGHT: f32 = 1.8;
/// How far behind the target the caster is put for a flown effect, world units (a few paces).
const CASTER_DISTANCE: f32 = 8.0;
/// The ground plane's height when an effect has not been framed (just under the origin, so a
/// ground-level effect does not sink into it).
const GROUND_Y: f32 = -0.02;
/// How far below the lowest thing an effect draws the ground is put.
const GROUND_CLEARANCE: f32 = 0.05;
/// The smallest radius a single moment is framed at, world units: the same floor the whole-effect
/// box has, so a still speck is framed as before and never flown into.
const MOMENT_MIN_RADIUS: f32 = bounds::MIN_RADIUS;
/// The panel's shape before it has been drawn: the 16:9 the preview is laid out in.
const DEFAULT_ASPECT: f32 = 16.0 / 9.0;

/// The camera around the effect: a turn and a tilt in radians and a distance in world units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Orbit {
            yaw: 0.6,
            pitch: 0.45,
            distance: 7.0,
        }
    }
}

impl Orbit {
    /// Dragged by `(dx, dy)` pixels.
    pub fn dragged(self, dx: f32, dy: f32) -> Orbit {
        Orbit {
            yaw: self.yaw + dx * 0.01,
            pitch: (self.pitch + dy * 0.01).clamp(0.05, 1.5),
            ..self
        }
    }

    /// The wheel's zoom.
    pub fn zoomed(self, scroll: f32) -> Orbit {
        Orbit {
            distance: (self.distance * (1.0 - scroll * 0.002))
                .clamp(bounds::MIN_DISTANCE, bounds::MAX_DISTANCE),
            ..self
        }
    }

    /// The same orbit with its distance set to frame `distance` (a framed effect).
    pub fn at_distance(self, distance: f32) -> Orbit {
        Orbit {
            distance: distance.clamp(bounds::MIN_DISTANCE, bounds::MAX_DISTANCE),
            ..self
        }
    }

    /// The camera looking at `target` from this orbit.
    pub fn camera(self, target: Vec3) -> Camera {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        let offset = Vec3::new(
            cos_pitch * sin_yaw * self.distance,
            sin_pitch * self.distance,
            cos_pitch * cos_yaw * self.distance,
        );
        Camera::look_at(target + offset, target, Vec3::Y)
    }
}

/// The preview's state: the clock, the camera, the picture and what it was built for.
pub struct Preview {
    context: Option<GpuContext>,
    texture: Option<egui::TextureHandle>,
    rig: Option<Rig>,
    /// The meshes the rig's art was loaded for; the art is rebuilt when they change.
    built_for: Option<BTreeSet<String>>,
    /// The document revision the library was copied at.
    library_revision: Option<u64>,
    /// What the picture was drawn for (so a still picture is not redrawn every frame).
    shown: Option<ShownKey>,
    pub playing: bool,
    /// The effect clock in seconds.
    pub clock: f32,
    /// How fast the clock runs.
    pub speed: f32,
    pub orbit: Orbit,
    /// Whether the effect is placed on the stand-in figure's bones instead of a point.
    pub on_figure: bool,
    /// The panel's width over its height, from the last frame (the framing needs it).
    aspect: f32,
    /// The point the camera looks at once the effect was framed (the middle of what it draws);
    /// `None` is the stand-in's own middle.
    focus: Option<Vec3>,
    /// Where the effect is drawn moment by moment (the last [`Preview::frame`]); the camera
    /// follows it while [`Preview::each_moment`] is on.
    track: Option<bounds::Track>,
    /// Frame each moment on its own: the camera follows the drawing, so a small burst fills the
    /// view while it burns. Off, the whole effect's box is framed once.
    pub each_moment: bool,
    /// The wheel's zoom on top of the per-moment framing (1 = the framing as it is).
    zoom: f32,
    /// How far behind the target the caster stands, world units: the length of a flown effect's line.
    pub caster_distance: f32,
    /// Whether the effect has a flown object, so the picture places a caster for it.
    flown: bool,
    /// The ground plane's height (renderer y): below everything the effect draws, so no particle
    /// is hidden by it.
    ground_y: f32,
    /// What the rig's scene was built with (the figure mode and the ground's height).
    built_scene: Option<(bool, f32)>,
    pub error: Option<String>,
}

impl Default for Preview {
    fn default() -> Self {
        Preview::new()
    }
}

/// What a drawn picture was made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShownKey {
    /// The clock and the mesh set, in a comparable form, at the frame's size.
    clock: u32,
    revision: u64,
    camera: [u32; 3],
    /// The camera's focus and the ground's height, in thousandths.
    scene: [u32; 5],
    size: [u32; 2],
}

struct Rig {
    renderer: GpuRenderer,
    scene: Scene,
    art: EffectArt,
    library: EffectLibrary,
    root: usize,
    duration: f32,
}

impl Preview {
    pub fn new() -> Preview {
        Preview {
            context: sf_render::gpu::GpuContext::create().ok().flatten(),
            texture: None,
            rig: None,
            built_for: None,
            library_revision: None,
            shown: None,
            playing: true,
            clock: 0.0,
            speed: 1.0,
            orbit: Orbit::default(),
            on_figure: false,
            aspect: DEFAULT_ASPECT,
            focus: None,
            track: None,
            each_moment: true,
            zoom: 1.0,
            caster_distance: CASTER_DISTANCE,
            flown: false,
            ground_y: GROUND_Y,
            built_scene: None,
            error: None,
        }
    }

    /// Frame the effect: the camera looks at the middle of what the effect draws and moves until
    /// that fills [`bounds::FRAME_FILL`] of the view (see [`bounds::drawn`] and
    /// [`bounds::framed_distance`]); the ground drops below the lowest thing drawn. The orbit's
    /// turn and tilt stay as they are. An effect that draws nothing keeps the stand-in's middle.
    pub fn frame(&mut self, doc: &FxDoc) {
        self.flown = bounds::has_flight(doc);
        self.zoom = 1.0;
        let measured = bounds::measure(doc, &placement(self.on_figure), self.source().as_ref());
        self.track = measured.as_ref().map(|(_, track)| track.clone());
        match measured.map(|(drawn, _)| drawn) {
            Some(drawn) => {
                let fov = sf_render::DEFAULT_FOV_Y_DEGREES;
                self.focus = Some(Vec3::new(drawn.centre[0], drawn.centre[1], drawn.centre[2]));
                self.orbit =
                    self.orbit
                        .at_distance(bounds::framed_distance(drawn.radius, fov, self.aspect));
                self.ground_y = (drawn.lowest - GROUND_CLEARANCE).min(GROUND_Y);
            }
            None => {
                self.focus = None;
                self.ground_y = GROUND_Y;
            }
        }
    }

    /// With [`Preview::each_moment`] on, point the camera at the drawing as it is at the clock:
    /// its middle, and the distance at which it fills the view (never closer than
    /// [`MOMENT_MIN_RADIUS`], so a single speck does not fly the camera into it). The wheel's
    /// zoom scales that distance.
    fn follow_moment(&mut self) {
        if !self.each_moment {
            return;
        }
        let Some((centre, radius)) = self.track.as_ref().and_then(|track| track.at(self.clock))
        else {
            return;
        };
        self.focus = Some(Vec3::new(centre[0], centre[1], centre[2]));
        let fov = sf_render::DEFAULT_FOV_Y_DEGREES;
        let distance = bounds::framed_distance(radius.max(MOMENT_MIN_RADIUS), fov, self.aspect);
        self.orbit = self.orbit.at_distance(distance * self.zoom);
    }

    /// The moment (seconds) the effect's drawing is at its widest, for a capture or a "show me the
    /// burst" button; `None` when it draws nothing.
    pub fn peak_time(&self, doc: &FxDoc) -> Option<f32> {
        let source = bounds::has_flight(doc).then(|| caster(self.caster_distance));
        bounds::drawn(doc, &placement(self.on_figure), source.as_ref()).map(|drawn| drawn.peak)
    }

    /// The caster placement a flown effect is drawn from, None for an effect that is not flown.
    fn source(&self) -> Option<Placement> {
        self.flown.then(|| caster(self.caster_distance))
    }

    /// The point the camera looks at.
    fn look_at(&self) -> Vec3 {
        self.focus.unwrap_or_else(|| target_centre(self.on_figure))
    }

    /// The picture and its controls; `revision` changes whenever the document was edited.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &FxDoc,
        revision: u64,
        art: Option<&Art>,
        height: f32,
    ) {
        self.controls(ui, doc);
        let width = ui.available_width().clamp(200.0, 720.0);
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(width, height.max(160.0)),
            egui::Sense::click_and_drag(),
        );
        if rect.height() > 0.0 {
            self.aspect = rect.width() / rect.height();
        }
        if response.dragged() {
            let delta = response.drag_delta();
            if delta != egui::Vec2::ZERO {
                self.orbit = self.orbit.dragged(delta.x, delta.y);
            }
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                if self.each_moment && self.track.is_some() {
                    // The framing owns the distance; the wheel scales it.
                    self.zoom = (self.zoom * (1.0 - scroll * 0.002)).clamp(0.1, 10.0);
                } else {
                    self.orbit = self.orbit.zoomed(scroll);
                }
            }
        }
        let pixels_per_point = ui.ctx().pixels_per_point().max(0.5);
        let px = ((rect.width() * pixels_per_point).round() as u32).clamp(16, 2048);
        let py = ((rect.height() * pixels_per_point).round() as u32).clamp(16, 2048);
        // The clock: it runs while playing and wraps at the effect's length.
        let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.1);
        let duration = doc.duration();
        if self.playing {
            self.clock += dt * self.speed.max(0.0);
            // The clock never leaves the effect: a playing effect restarts at its end.
            if self.clock > duration || self.clock < 0.0 {
                self.clock = 0.0;
            }
        }
        self.follow_moment();
        let key = ShownKey {
            clock: (self.clock * 100.0).round().max(0.0) as u32,
            revision,
            camera: [
                (self.orbit.yaw * 1000.0) as i32 as u32,
                (self.orbit.pitch * 1000.0) as i32 as u32,
                (self.orbit.distance * 1000.0) as i32 as u32,
            ],
            scene: {
                let at = self.look_at();
                [
                    (at.x * 1000.0) as i32 as u32,
                    (at.y * 1000.0) as i32 as u32,
                    (at.z * 1000.0) as i32 as u32,
                    (self.ground_y * 1000.0) as i32 as u32,
                    (self.caster_distance * 1000.0) as i32 as u32 + u32::from(self.flown),
                ]
            },
            size: [px, py],
        };
        if self.shown != Some(key) {
            self.draw(ui.ctx(), doc, art, revision, px, py);
            self.shown = Some(key);
        }
        if let Some(texture) = &self.texture {
            ui.painter().image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                crate::ui::style::EMBER_FORGE.white,
            );
        }
        if let Some(error) = &self.error {
            ui.painter()
                .rect_filled(rect, 4.0, crate::ui::style::EMBER_FORGE.preview_bg);
            ui.put(
                rect.shrink(8.0),
                egui::Label::new(
                    RichText::new(error)
                        .small()
                        .color(crate::ui::style::EMBER_FORGE.preview_error),
                )
                .wrap(),
            );
        }
        ui.painter().rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
            egui::StrokeKind::Inside,
        );
        if self.playing && self.rig.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(
                    (1000.0 / PREVIEW_FPS) as u64,
                ));
        }
    }

    /// Play/pause, restart, speed and the clock.
    fn controls(&mut self, ui: &mut egui::Ui, doc: &FxDoc) {
        let duration = doc.duration();
        ui.horizontal_wrapped(|ui| {
            let (icon, word) = if self.playing {
                (Icon::Pause, "Pause")
            } else {
                (Icon::Play, "Play")
            };
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(icon),
                word,
                true,
                "run or hold the effect's clock",
            )
            .clicked()
            {
                self.playing = !self.playing;
            }
            if widgets::button(
                ui,
                ButtonKind::Default,
                None,
                "Restart",
                true,
                "play the effect from its start",
            )
            .clicked()
            {
                self.clock = 0.0;
                self.playing = true;
            }
            ui.label("Speed");
            ui.add(
                egui::DragValue::new(&mut self.speed)
                    .speed(0.01)
                    .range(0.0..=4.0)
                    .suffix("×"),
            );
            if widgets::button(
                ui,
                ButtonKind::Default,
                None,
                "Frame effect",
                true,
                "move the camera until the effect's reach fills most of the view",
            )
            .clicked()
            {
                self.frame(doc);
            }
            if widgets::chip(ui, "Frame each moment", self.each_moment)
                .on_hover_text(
                    "the camera follows the drawing, so a small burst fills the view while it \
                     burns; off, the whole effect's box is framed once (Frame effect)",
                )
                .clicked()
            {
                self.each_moment = !self.each_moment;
                self.frame(doc);
            }
            // A flown effect is drawn from a caster this far behind the target.
            self.flown = bounds::has_flight(doc);
            if self.flown {
                ui.label("Caster distance");
                if ui
                    .add(
                        egui::DragValue::new(&mut self.caster_distance)
                            .speed(0.1)
                            .range(0.5..=60.0)
                            .suffix(" units"),
                    )
                    .on_hover_text(
                        "how far behind the target the caster stands; the effect flies this far",
                    )
                    .changed()
                {
                    self.frame(doc);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Placement");
            egui::ComboBox::from_id_salt("particle-placement")
                .selected_text(if self.on_figure {
                    "on a figure"
                } else {
                    "a point on the ground"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.on_figure, false, "a point on the ground");
                    ui.selectable_value(&mut self.on_figure, true, "on a figure");
                });
        });
        ui.horizontal(|ui| {
            ui.label("Time");
            ui.add(
                egui::Slider::new(&mut self.clock, 0.0..=duration.max(0.1))
                    .suffix(" s")
                    .fixed_decimals(2),
            )
            .on_hover_text("the effect's own clock; dragging it holds the effect still");
            ui.label(RichText::new(format!("of {duration:.2} s")).small().weak());
        });
    }

    /// Render one picture into the texture: the art and the renderer when they are missing or the
    /// effect's meshes changed, then one frame of the effect pass.
    fn draw(
        &mut self,
        ctx: &egui::Context,
        doc: &FxDoc,
        art: Option<&Art>,
        revision: u64,
        width: u32,
        height: u32,
    ) {
        let Some(context) = self.context.as_ref() else {
            self.error =
                Some("this machine has no GPU adapter: the preview cannot draw".to_string());
            return;
        };
        let Some(art) = art else {
            self.error = Some("no install loaded: the effect's meshes cannot be read".to_string());
            return;
        };
        let meshes: BTreeSet<String> = doc
            .objects_in_tree()
            .into_iter()
            .filter_map(|id| doc.object(id))
            .flat_map(|object| object.elements.iter())
            .filter_map(|element| element.mesh().map(str::to_string))
            .collect();
        // A new art is needed when the effect names meshes the current art was not loaded for.
        let names_all = self
            .built_for
            .as_ref()
            .is_some_and(|built| built == &meshes);
        // The scene is rebuilt when the figure mode or the ground's height changed.
        let scene_now = Some((self.on_figure, self.ground_y));
        let want_rig = self.rig.is_none() || !names_all || self.built_scene != scene_now;
        if want_rig {
            let library = doc.to_library();
            // Only what the tree reaches: an orphaned sub-object's meshes are not loaded.
            let effect_art = EffectArt::load(art, &doc.pruned().to_library());
            let scene = stand_in(self.on_figure, self.ground_y);
            match GpuRenderer::new(context, &scene, FORMAT) {
                Ok(renderer) => {
                    self.rig = Some(Rig {
                        renderer,
                        scene,
                        art: effect_art,
                        library,
                        root: doc.root,
                        duration: doc.duration(),
                    });
                    self.built_for = Some(meshes);
                    self.built_scene = scene_now;
                    self.library_revision = Some(revision);
                }
                Err(error) => {
                    self.error = Some(format!("the preview cannot be built: {error}"));
                    return;
                }
            }
        }
        // A changed document (a colour, a count, a timing) needs only the library, not the art.
        if let Some(rig) = self.rig.as_mut() {
            if self.library_revision != Some(revision) {
                rig.library = doc.to_library();
                rig.root = doc.root;
                rig.duration = doc.duration();
                self.library_revision = Some(revision);
            }
        }
        match self.render_once(width, height) {
            Ok(frame) => {
                self.error = None;
                self.show_frame(ctx, frame, width, height);
            }
            Err(error) => {
                // A preview that cannot draw says so in the panel and once on the console, so a
                // scripted capture's log tells whether the picture is the effect or the error.
                if self.error.as_deref() != Some(error.as_str()) {
                    eprintln!("particles: {error}");
                }
                self.error = Some(error);
            }
        }
    }

    /// One frame of the effect pass, built from the rig and the clock.
    fn render_once(&mut self, width: u32, height: u32) -> Result<Frame, String> {
        let Some(context) = self.context.clone() else {
            return Err("this machine has no GPU adapter: the preview cannot draw".to_string());
        };
        let look_at = self.look_at();
        let source = self.source();
        let Some(rig) = self.rig.as_mut() else {
            return Err("the preview is not built".to_string());
        };
        let Rig {
            renderer,
            scene,
            art: effect_art,
            library,
            root,
            duration,
        } = rig;
        // The effect's placement: a point on the ground, or a figure's own bones.
        let target = placement(self.on_figure);
        let instance = EffectInstance {
            object: *root,
            key: 7,
            begin: 0.0,
            end: (*duration).max(0.1),
            power: 1.0,
            alpha: 1.0,
            kind: 0,
            line: 0,
            target,
            source,
        };
        let mut emitted = Emitted::default();
        evaluate(library, &instance, self.clock, &|_, _| 0.0, &mut emitted);
        let camera = self.orbit.camera(look_at);
        let aspect = width.max(1) as f32 / height.max(1) as f32;
        let batch = EffectBatch::build(effect_art, &[emitted], &camera, aspect);
        if !renderer.has_effects() {
            renderer
                .attach_effects(&context, effect_art)
                .map_err(|error| format!("the preview's effect pass does not build: {error}"))?;
        }
        renderer.set_effect_batch(batch);
        renderer.set_camera(camera);
        renderer
            .render_offscreen(
                &context.device,
                &context.queue,
                scene,
                width.max(1),
                height.max(1),
                FORMAT,
            )
            .map_err(|error| format!("the preview does not render: {error}"))
    }

    /// Put a rendered frame into the panel's texture.
    fn show_frame(&mut self, ctx: &egui::Context, frame: Frame, width: u32, height: u32) {
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            &frame.rgba8,
        );
        match self.texture.as_mut() {
            Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
            None => {
                self.texture =
                    Some(ctx.load_texture("particle preview", image, egui::TextureOptions::LINEAR));
            }
        }
    }

    /// Forget the built art and the picture (a new effect was loaded).
    pub fn reset(&mut self) {
        self.rig = None;
        self.built_for = None;
        self.built_scene = None;
        self.focus = None;
        self.track = None;
        self.zoom = 1.0;
        self.ground_y = GROUND_Y;
        self.library_revision = None;
        self.shown = None;
        self.clock = 0.0;
        self.error = None;
    }

    /// A preview that owns no device: what the headless tests and a machine without an adapter
    /// get (the panel says so instead of drawing).
    #[cfg(test)]
    fn headless() -> Preview {
        Preview {
            context: None,
            texture: None,
            rig: None,
            built_for: None,
            library_revision: None,
            shown: None,
            playing: true,
            clock: 0.0,
            speed: 1.0,
            orbit: Orbit::default(),
            on_figure: false,
            aspect: DEFAULT_ASPECT,
            focus: None,
            track: None,
            each_moment: true,
            zoom: 1.0,
            caster_distance: CASTER_DISTANCE,
            flown: false,
            ground_y: GROUND_Y,
            built_scene: None,
            error: None,
        }
    }
}

/// Where the effect is placed: a point on the ground at the origin, or a stand-in figure's own
/// bones standing there. Evaluated by the picture and measured by the framing alike.
fn placement(on_figure: bool) -> Placement {
    if on_figure {
        Placement::Figure(Box::new(Anchor::standing(
            FxFrame::at([0.0, 0.0, 0.0]),
            FIGURE_HEIGHT,
        )))
    } else {
        Placement::Point(FxFrame::at([0.0, 0.0, 0.0]))
    }
}

/// The caster of a flown effect: distance behind the target on the ground (game y is horizontal).
fn caster(distance: f32) -> Placement {
    Placement::Point(FxFrame::at([0.0, -distance, 0.0]))
}

/// The point the camera looks at before an effect is framed: the stand-in's middle, above the
/// ground or on the body.
fn target_centre(on_figure: bool) -> Vec3 {
    Vec3::new(0.0, if on_figure { FIGURE_HEIGHT * 0.55 } else { 0.6 }, 0.0)
}

/// A scene to see an effect in: a ground plane at height `ground_y`, and in the figure mode a
/// plain stand-in body.
fn stand_in(figure: bool, ground_y: f32) -> Scene {
    let mut scene = Scene::empty();
    let mut meshes: Vec<Mesh> = Vec::new();
    // The ground: 24 x 24 units.
    meshes.push(quad("ground", 24.0, ground_y));
    let mut nodes = vec![Node {
        mesh: 0,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: "the preview's ground".to_string(),
        skinned: false,
    }];
    let mut colours = vec![[0.30f32, 0.31, 0.28, 1.0]];
    if figure {
        meshes.push(box_mesh("figure"));
        colours.push([0.22, 0.19, 0.16, 1.0]);
        nodes.push(Node {
            mesh: 1,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Figure,
            label: "a stand-in figure".to_string(),
            skinned: false,
        });
    }
    scene.materials = colours
        .into_iter()
        .zip(&meshes)
        .map(|(colour, mesh)| Material::flat(Some(mesh.name.clone()), colour))
        .collect();
    scene.meshes = meshes.into_iter().map(std::sync::Arc::new).collect();
    scene.nodes = nodes;
    scene.camera = CameraSpec::named(
        "particle preview",
        Orbit::default().camera(Vec3::new(0.0, 0.6, 0.0)),
    );
    scene
}

/// A horizontal quad of `size` units with its centre at `(0, y, 0)` (renderer space).
fn quad(name: &str, size: f32, y: f32) -> Mesh {
    let half = size * 0.5;
    let vertices = vec![
        Vertex {
            position: [-half, y, -half],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        },
        Vertex {
            position: [half, y, -half],
            normal: [0.0, 1.0, 0.0],
            uv: [1.0, 0.0],
        },
        Vertex {
            position: [half, y, half],
            normal: [0.0, 1.0, 0.0],
            uv: [1.0, 1.0],
        },
        Vertex {
            position: [-half, y, half],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 1.0],
        },
    ];
    Mesh {
        name: name.to_string(),
        vertices,
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: 6,
            material: 0,
        }],
        skin: None,
    }
}

/// A plain body: a 0.4 x 1.8 x 0.25 box standing on the ground (renderer space).
fn box_mesh(name: &str) -> Mesh {
    let (half_x, half_z, height) = (0.2f32, 0.125f32, FIGURE_HEIGHT);
    let corners = [
        [-half_x, 0.0, -half_z],
        [half_x, 0.0, -half_z],
        [half_x, 0.0, half_z],
        [-half_x, 0.0, half_z],
        [-half_x, height, -half_z],
        [half_x, height, -half_z],
        [half_x, height, half_z],
        [-half_x, height, half_z],
    ];
    let mut vertices = Vec::with_capacity(8);
    for at in corners {
        vertices.push(Vertex {
            position: at,
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        });
    }
    let faces: [[u32; 4]; 6] = [
        [0, 1, 2, 3],
        [4, 5, 6, 7],
        [0, 1, 5, 4],
        [1, 2, 6, 5],
        [2, 3, 7, 6],
        [3, 0, 4, 7],
    ];
    let mut indices = Vec::with_capacity(36);
    for [a, b, c, d] in faces {
        indices.extend_from_slice(&[a, b, c, a, c, d]);
    }
    Mesh {
        name: name.to_string(),
        vertices,
        indices,
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: 36,
            material: 0,
        }],
        skin: None,
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_orbit_looks_at_the_effect() {
        let target = Vec3::new(0.0, 0.6, 0.0);
        let camera = Orbit::default().camera(target);
        assert_eq!(camera.target, target);
        assert!(camera.eye.y > target.y, "the camera sits above the effect");
        let distance = (camera.eye - target).length();
        assert!((distance - 7.0).abs() < 1e-3);
        // A drag turns and tilts, the wheel zooms within bounds.
        let turned = Orbit::default().dragged(40.0, 20.0);
        assert!(turned.yaw > Orbit::default().yaw);
        assert!(turned.pitch > Orbit::default().pitch);
        let zoomed = Orbit::default().zoomed(400.0);
        assert!(zoomed.distance < Orbit::default().distance);
        assert!(Orbit::default().zoomed(1e9).distance >= bounds::MIN_DISTANCE);
    }

    #[test]
    fn the_stand_in_scene_has_a_ground_and_optionally_a_body() {
        let point = stand_in(false, GROUND_Y);
        assert_eq!(point.nodes.len(), 1);
        assert_eq!(point.meshes.len(), 1);
        assert_eq!(point.materials.len(), 1);
        let figure = stand_in(true, GROUND_Y);
        assert_eq!(figure.nodes.len(), 2);
        assert_eq!(figure.nodes[1].kind, NodeKind::Figure);
        // The body stands on the ground, a person's height.
        let (low, high) = figure.meshes[1].bounds().expect("the body has bounds");
        assert!(low.y.abs() < 1e-5);
        assert!((high.y - FIGURE_HEIGHT).abs() < 1e-5);
        // Triangles are wound and complete.
        for mesh in &figure.meshes {
            assert_eq!(mesh.indices.len() % 3, 0);
            assert_eq!(mesh.submeshes[0].index_count, mesh.indices.len());
        }
    }

    #[test]
    fn a_preview_without_a_device_says_so_instead_of_drawing() {
        let mut preview = Preview::headless();
        let doc = FxDoc::scratch("NoGpu", Some("effect_spell_flare"));
        preview.draw(&egui::Context::default(), &doc, None, 1, 320, 180);
        assert!(
            preview.error.is_some(),
            "{}",
            preview.error.unwrap_or_default()
        );
        // And its panel draws the message without panicking.
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
            ctx.root_ui(|ui| {
                preview.ui(ui, &doc, 1, None, 200.0);
            });
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    }

    /// The camera frames each moment: while the burst is small it sits closer than the whole
    /// effect's box needs, and the wheel scales the per-moment distance.
    #[test]
    fn the_camera_frames_the_moment_not_the_whole_effect() {
        use super::super::doc::Role;
        use sf_render::effects::movie::TrackKind;
        let mut doc = FxDoc::scratch("Grow", Some("effect_spell_flare"));
        doc.movies[0].transforms.clear();
        doc.movies[0].particles = 1;
        doc.add_track(
            0,
            Role::Transform,
            TrackKind::Scale {
                from: [0.1; 3],
                to: [4.0; 3],
            },
        );
        let mut preview = Preview::headless();
        preview.frame(&doc);
        let union = preview.orbit.distance;
        preview.clock = 0.0;
        preview.follow_moment();
        let early = preview.orbit.distance;
        assert!(
            early < union * 0.5,
            "early {early} against the union {union}"
        );
        preview.clock = doc.duration();
        preview.follow_moment();
        let late = preview.orbit.distance;
        assert!(late > early * 2.0, "late {late} against early {early}");
        // The wheel scales the framing; off, the union stays as framed.
        preview.zoom = 0.5;
        preview.follow_moment();
        assert!(preview.orbit.distance < late);
        preview.each_moment = false;
        preview.orbit = preview.orbit.at_distance(union);
        preview.follow_moment();
        assert_eq!(
            preview.orbit.distance,
            union.clamp(bounds::MIN_DISTANCE, bounds::MAX_DISTANCE)
        );
    }

    #[test]
    fn the_clock_runs_and_wraps_at_the_effects_length() {
        let mut preview = Preview::headless();
        let doc = FxDoc::scratch("Clock", None);
        assert_eq!(doc.duration(), 1.0);
        preview.clock = 0.99;
        preview.playing = true;
        preview.speed = 1.0;
        // A panel frame advances the clock; past the end it restarts.
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
            ctx.root_ui(|ui| {
                preview.ui(ui, &doc, 1, None, 180.0);
            });
        });
        output.textures_delta.clear();
        // The clock stays inside the effect's own span.
        assert!((0.0..=doc.duration() + 0.1).contains(&preview.clock));
    }

    /// Every mesh the shipped fire burst names loads, and each part has a texture layer (layer 0
    /// is the white fallback: a part drawn with it is a flat colour, not a picture). Prints each
    /// mesh's parts for the capture's diagnosis. Skipped without the install.
    #[test]
    fn corpus_the_fire_burst_meshes_load_with_their_textures() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = Art::open(&install, &db) else {
            println!("skip: the install's art does not open");
            return;
        };
        let Ok(library) = crate::spells::cues::load(&install, &db) else {
            println!("skip: the effect library does not load");
            return;
        };
        let Some(object) = library.named("FireBurst") else {
            println!("skip: the library has no FireBurst");
            return;
        };
        let Some(doc) = FxDoc::from_library(&library, object, "FireBurstProbe") else {
            println!("skip: the effect does not copy");
            return;
        };
        let own = doc.pruned().to_library();
        let effect_art = EffectArt::load(&art, &own);
        println!(
            "meshes {}, layers {}, missing {:?}",
            effect_art.mesh_count(),
            effect_art.layer_count(),
            effect_art.missing
        );
        assert!(
            effect_art.missing.is_empty(),
            "meshes that did not load: {:?}",
            effect_art.missing
        );
        for name in own.objects.iter().flat_map(|o| {
            o.elements
                .iter()
                .filter_map(|e| e.mesh().map(str::to_string))
        }) {
            let info = effect_art.mesh_info(&name);
            println!("mesh {name}: {info:?}");
            let Some((parts, _)) = info else {
                panic!("mesh {name} has no loaded parts");
            };
            for (blend, opacity, layer) in parts {
                println!("  part: blend {blend:?}, opacity {opacity:.2}, layer {layer}");
            }
        }
    }

    /// What the effect pass emits for the shipped burst at two moments, the same instance the
    /// preview evaluates (a point on the ground, at the origin). The capture diagnosis: the draws
    /// must change with the clock. Skipped without the install.
    #[test]
    fn corpus_the_fire_burst_emits_draws_that_move_with_the_clock() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(library) = crate::spells::cues::load(&install, &db) else {
            println!("skip: the effect library does not load");
            return;
        };
        let Some(object) = library.named("FireBurst") else {
            println!("skip: the library has no FireBurst");
            return;
        };
        let Some(doc) = FxDoc::from_library(&library, object, "FireBurstProbe") else {
            println!("skip: the effect does not copy");
            return;
        };
        let own = doc.to_library();
        let instance = EffectInstance {
            object: doc.root,
            key: 7,
            begin: 0.0,
            end: doc.duration().max(0.1),
            power: 1.0,
            alpha: 1.0,
            kind: 0,
            line: 0,
            target: Placement::Point(FxFrame::at([0.0, 0.0, 0.0])),
            source: None,
        };
        let mut counts = Vec::new();
        for now in [0.15f32, 0.688] {
            let mut emitted = Emitted::default();
            evaluate(&own, &instance, now, &|_, _| 0.0, &mut emitted);
            // Where the billboards' centres are, in the evaluation's own space (x, y, z up): the
            // renderer's ground is at its y, which is the evaluation's z.
            let mut above = 0usize;
            let (mut low, mut high, mut widest) = ([f32::MAX; 3], [f32::MIN; 3], 0.0f32);
            for draw in &emitted.draws {
                if let sf_render::effects::eval::Draw::Billboard { centre, width, .. } = draw {
                    if centre[2] > -0.02 {
                        above += 1;
                    }
                    for k in 0..3 {
                        low[k] = low[k].min(centre[k]);
                        high[k] = high[k].max(centre[k]);
                    }
                    widest = widest.max(*width);
                }
            }
            println!(
                "t {now:.3} s: {} draw{}, {} light{}; billboards above the ground {above}; \
                 centres x {:.2}..{:.2}, y {:.2}..{:.2}, z {:.2}..{:.2}; widest {widest:.3}",
                emitted.draws.len(),
                crate::ui::widgets::plural_suffix(emitted.draws.len()),
                emitted.lights.len(),
                crate::ui::widgets::plural_suffix(emitted.lights.len()),
                low[0],
                high[0],
                low[1],
                high[1],
                low[2],
                high[2]
            );
            counts.push(format!("{:?}", emitted.draws));
        }
        assert_ne!(
            counts[0], counts[1],
            "the draws do not change with the clock"
        );
    }

    /// Framing looks at the middle of what the effect draws and moves the camera with its size: a
    /// small burst is framed close, a burst that flies far is framed far back, the turn and tilt
    /// the user set are kept, and the ground drops below the lowest thing drawn.
    #[test]
    fn framing_follows_what_is_drawn_and_keeps_the_turn() {
        let mut preview = Preview::headless();
        preview.orbit = Orbit {
            yaw: 1.1,
            pitch: 0.3,
            distance: 7.0,
        };
        let mut small = FxDoc::scratch("Small", Some("effect_spell_flare"));
        small.movies[0].transforms.clear();
        small.movies[0].particles = 1;
        preview.frame(&small);
        let small_distance = preview.orbit.distance;
        let small_focus = preview.focus.expect("a drawn effect has a focus");
        let mut large = small.clone();
        large.add_track(
            0,
            super::super::doc::Role::Transform,
            sf_render::effects::movie::TrackKind::Translation {
                from: [0.0; 3],
                to: [0.0, 0.0, 12.0],
            },
        );
        preview.frame(&large);
        let large_distance = preview.orbit.distance;
        assert!(
            large_distance > small_distance * 2.5,
            "small {small_distance}, large {large_distance}"
        );
        assert!((bounds::MIN_DISTANCE..=bounds::MAX_DISTANCE).contains(&large_distance));
        // The camera looks up at the middle of a burst that rises (game z is up).
        let large_focus = preview.focus.expect("a drawn effect has a focus");
        assert!(large_focus.y > small_focus.y + 2.0, "{large_focus:?}");
        // Only the distance and the focus change: the turn and the tilt are the user's.
        assert!((preview.orbit.yaw - 1.1).abs() < 1e-6);
        assert!((preview.orbit.pitch - 0.3).abs() < 1e-6);
        // The ground is below everything drawn, never above the default.
        assert!(preview.ground_y <= GROUND_Y);
    }

    /// A burst that draws below the default ground (a downward travel) lowers the ground under
    /// it, so the ground never hides particles; an effect that draws nothing keeps the default.
    #[test]
    fn the_ground_drops_below_what_is_drawn() {
        let mut preview = Preview::headless();
        let mut doc = FxDoc::scratch("Sinks", Some("effect_spell_flare"));
        doc.movies[0].transforms.clear();
        doc.movies[0].particles = 1;
        doc.add_track(
            0,
            super::super::doc::Role::Transform,
            sf_render::effects::movie::TrackKind::Translation {
                from: [0.0; 3],
                to: [0.0, 0.0, -3.0],
            },
        );
        preview.frame(&doc);
        assert!(preview.ground_y < -3.0, "ground at {}", preview.ground_y);
        let empty = FxDoc::scratch("Empty", None);
        preview.frame(&empty);
        assert_eq!(preview.ground_y, GROUND_Y);
        assert!(preview.focus.is_none());
    }

    /// A shipped effect copied into the preview's own document is drawn by the renderer's effect
    /// pass: the art loads its meshes, the evaluation emits geometry and the frame comes back.
    /// Skipped on a machine without a GPU adapter or without the install.
    #[test]
    fn corpus_a_shipped_effect_is_drawn_by_the_preview() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = Art::open(&install, &db) else {
            println!("skip: the install's art does not open");
            return;
        };
        let Ok(library) = crate::spells::cues::load(&install, &db) else {
            println!("skip: the effect library does not load");
            return;
        };
        let Some(object) = library.named("FireBurst") else {
            println!("skip: the library has no FireBurst");
            return;
        };
        let Some(doc) = FxDoc::from_library(&library, object, "FireBurstProbe") else {
            println!("skip: the effect does not copy");
            return;
        };
        // The pieces the preview draws with, without a device: the evaluation must emit geometry.
        let own = doc.to_library();
        let effect_art = EffectArt::load(&art, &own);
        assert!(effect_art.mesh_count() > 0, "the effect's meshes load");
        assert!(effect_art.layer_count() > 0, "the effect's textures load");
        let instance = EffectInstance {
            object: doc.root,
            key: 7,
            begin: 0.0,
            end: doc.duration(),
            power: 1.0,
            alpha: 1.0,
            kind: 0,
            line: 0,
            target: Placement::Point(FxFrame::at([0.0, 0.0, 0.0])),
            source: None,
        };
        let camera = Orbit::default().camera(Vec3::new(0.0, 0.6, 0.0));
        let mut any = false;
        for step in 0..10 {
            let now = doc.duration() * step as f32 / 10.0;
            let mut emitted = Emitted::default();
            evaluate(&own, &instance, now, &|_, _| 0.0, &mut emitted);
            if !emitted.draws.is_empty() {
                any = true;
            }
            let _ = EffectBatch::build(&effect_art, &[emitted], &camera, 16.0 / 9.0);
        }
        assert!(any, "the effect emits no draw over its whole length");

        // And with a device, a picture comes out and no error is reported.
        let mut preview = Preview::new();
        if preview.context.is_none() {
            println!("skip: no GPU adapter on this machine");
            return;
        }
        preview.clock = doc.duration() * 0.3;
        preview.playing = false;
        let ctx = egui::Context::default();
        preview.draw(&ctx, &doc, Some(&art), 1, 480, 270);
        assert_eq!(preview.error, None);
        assert!(preview.rig.is_some(), "the preview built its renderer");
        assert!(
            preview.texture.is_some(),
            "the picture reached the panel's texture"
        );
        // And on the stand-in figure's bones, the other placement.
        preview.on_figure = true;
        preview.rig = None;
        preview.draw(&ctx, &doc, Some(&art), 2, 480, 270);
        assert_eq!(preview.error, None, "the figure placement draws too");
    }
}
