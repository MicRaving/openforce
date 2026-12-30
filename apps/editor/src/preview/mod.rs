// SPDX-License-Identifier: GPL-3.0-or-later
//! The live 3-D preview of the database editor (`docs/EDITOR-PLAN.md` M-E3, §4.2).
//!
//! The selected **unit** (or **item**, as the unit that wears it) is drawn beside the fields: the
//! figure's model from `sf-render`, its equipment, one of its animation clips playing, orbit by
//! drag and zoom by the wheel. A **building** or a **map object** is drawn from the game's own
//! library meshes ([`static_model`]) instead. It reads the row through the editor's document, so an
//! overlay edit that changes the worn items, the race, the size or the model shows without
//! reopening anything (`preview::model` holds the unit → model chain).
//!
//! The picture is rendered offscreen and shown as an egui texture: the panel needs no device from
//! the shell, and nothing about the terrain viewport (the lead's `shell.rs`) changes.
//!
//! # Animation
//!
//! A figure ships a family of clips (`FigureModel::clip_kinds`: idle, walk, run, attack, cast, …).
//! The picker lists every clip the model has, plays or pauses it and scales its speed; the clip
//! time is the panel's own clock, so pausing holds the pose and the speed does not touch the game.
//! A static model has no clip and says so.
//!
//! The panel's entry point is [`show`]; the database editor calls it beside the field grid
//! (`dbedit/view.rs`) and the Data tab in its model column (`dbedit/data.rs`).

pub mod camera;
pub mod model;
pub mod render;
pub mod static_model;

use crate::dbedit::model::TableDoc;
use camera::{Orbit, PORTRAIT};
use sf_data::Database;
use sf_render::{Art, ClipKind, GpuContext};
use std::path::{Path, PathBuf};

/// How often the clip is re-posed, frames a second (the game's own pose rate,
/// `apps/openforce/src/play/figures.rs` `POSE_FPS`, is 30): so the panel does not re-render every
/// frame.
const POSE_FPS: f64 = 30.0;

/// The preview's state: the orbit, the loaded model, the chosen clip, the install's art and the
/// last picture.
pub struct PreviewState {
    orbit: Orbit,
    /// The install's art, opened once per install folder.
    art: Option<(PathBuf, std::rc::Rc<Art>)>,
    /// The install's object and building libraries (`sql_object.lua`, `sql_building.lua`), loaded
    /// once per install folder: a row's static model is built from them.
    library: Option<(PathBuf, std::rc::Rc<sf_render::objects::ObjectLibrary>)>,
    /// The preview's own device (see `render::context`).
    context: Option<GpuContext>,
    /// The model shown and what it was loaded for.
    shown: Option<render::Shown>,
    dressing: Option<model::Dressing>,
    /// A static model's name line.
    static_label: Option<String>,
    key: Option<Key>,
    /// The row the loaded model belongs to, so the chosen clip survives a field edit (an edit
    /// bumps the document revision, which reloads the model but not the animation).
    row: Option<(PathBuf, u16, i64)>,
    /// The clip shown; `None` is the idle clip.
    clip: Option<ClipKind>,
    /// Whether the clip advances.
    playing: bool,
    /// How fast the clip plays (1.0 = the game's own timing).
    speed: f32,
    /// The clip time, seconds: the panel's own clock.
    clock: f32,
    /// The last frame's input time, for the clock's step.
    last_time: Option<f64>,
    /// The last picture and what it was drawn for.
    texture: Option<egui::TextureHandle>,
    picture: Option<PictureKey>,
    /// Why there is no picture (no unit wears the item, no adapter, a model that does not load).
    notice: Option<String>,
    /// Where the portrait button writes.
    portrait: String,
    /// The last portrait written, for the panel's own line.
    saved: Option<String>,
}

impl Default for PreviewState {
    fn default() -> Self {
        PreviewState {
            orbit: Orbit::default(),
            art: None,
            library: None,
            context: None,
            shown: None,
            dressing: None,
            static_label: None,
            key: None,
            row: None,
            clip: None,
            // The idle clip plays from the start, as the game's own preview does.
            playing: true,
            speed: 1.0,
            clock: 0.0,
            last_time: None,
            texture: None,
            picture: None,
            notice: None,
            portrait: String::new(),
            saved: None,
        }
    }
}

/// What the loaded model was loaded for: the install, the table and row, and the document's
/// revision (an edit bumps it, and an edit can change the model).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    install: PathBuf,
    chunk: u16,
    key: i64,
    revision: u64,
}

/// The picture's key: the clip time, the pixel size, the orbit, the clip and its speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PictureKey(u64, u32, u32, [u32; 3], u32, u32);

/// Whether a table of the database editor has a 3-D preview (units, items, buildings, objects).
pub fn previews(chunk: u16) -> bool {
    model::previews(chunk)
}

/// The panel's entry point: draw the preview of `(chunk, key)` beside the fields.
///
/// `revision` is the database editor's document revision (an edit bumps it, and an edit can change
/// the model); `install` the folder `/data/GameData.cff` was loaded from.
pub fn show(
    ui: &mut egui::Ui,
    state: &mut PreviewState,
    doc: &TableDoc,
    install: &str,
    chunk: u16,
    key: i64,
    revision: u64,
) {
    state.show(ui, doc, install, chunk, key, revision);
}

/// A clip's name in words.
pub fn clip_label(kind: ClipKind) -> String {
    match kind {
        ClipKind::Idle => "Idle".to_string(),
        ClipKind::Walk => "Walk".to_string(),
        ClipKind::Run => "Run".to_string(),
        ClipKind::War => "War walk".to_string(),
        ClipKind::Attack => "Attack".to_string(),
        ClipKind::Aim => "Aim".to_string(),
        ClipKind::Shoot => "Shoot".to_string(),
        ClipKind::Cast => "Cast".to_string(),
        ClipKind::Resolve => "Cast (release)".to_string(),
        ClipKind::ResolveSelf => "Cast on itself".to_string(),
        ClipKind::Hit => "Hit".to_string(),
        ClipKind::Die => "Die".to_string(),
        ClipKind::Special(n) => format!("Idle variant {n}"),
        ClipKind::IdleWar => "War idle".to_string(),
        ClipKind::TalkIdle => "Talking (listening)".to_string(),
        ClipKind::Talk => "Talking".to_string(),
        ClipKind::Retreat => "Wounded walk".to_string(),
        ClipKind::CarryFront => "Carrying in front".to_string(),
        ClipKind::CarryShoulder => "Carrying on the shoulder".to_string(),
        ClipKind::CarryMagic => "Carrying, magic".to_string(),
        ClipKind::CarryFish => "Carrying the net".to_string(),
        ClipKind::Work(job) => format!("Work (job {job})"),
        ClipKind::Movie(key) => movie_label(key.job, key.sub),
    }
}

/// A library's own row in words: what it is for, and the number the script keys it with.
fn movie_label(job: u16, sub: u16) -> String {
    use sf_render::movie_library::job as movie;
    let what = match job {
        movie::STRIKE => "Strike",
        movie::STAB => "Stab",
        movie::PUNCH => "Punch",
        movie::AIM => "Aim",
        movie::SHOOT => "Shoot",
        movie::MELEE_ABILITY => "Melee ability",
        movie::STOOP => "Setting down",
        movie::NOTHING => "Standing with a load",
        _ => return format!("Job {job} ({sub})"),
    };
    if sub == 0 {
        what.to_string()
    } else {
        format!("{what} ({sub})")
    }
}

/// A clip as a stable number, for the picture key.
fn clip_code(kind: Option<ClipKind>) -> u32 {
    match kind {
        None | Some(ClipKind::Idle) => 0,
        Some(ClipKind::Walk) => 1,
        Some(ClipKind::Run) => 2,
        Some(ClipKind::War) => 3,
        Some(ClipKind::Attack) => 4,
        Some(ClipKind::Aim) => 5,
        Some(ClipKind::Shoot) => 6,
        Some(ClipKind::Cast) => 7,
        Some(ClipKind::Resolve) => 8,
        Some(ClipKind::ResolveSelf) => 9,
        Some(ClipKind::Hit) => 10,
        Some(ClipKind::Die) => 11,
        Some(ClipKind::IdleWar) => 12,
        Some(ClipKind::TalkIdle) => 13,
        Some(ClipKind::Talk) => 14,
        Some(ClipKind::Retreat) => 15,
        Some(ClipKind::CarryFront) => 16,
        Some(ClipKind::CarryShoulder) => 17,
        Some(ClipKind::CarryMagic) => 18,
        Some(ClipKind::CarryFish) => 19,
        Some(ClipKind::Special(n)) => 20 + u32::from(n),
        Some(ClipKind::Work(job)) => 1000 + u32::from(job),
        Some(ClipKind::Movie(key)) => 0x1_0000 + (u32::from(key.job) << 8) + u32::from(key.sub),
    }
}

impl PreviewState {
    /// Draw the preview of `(chunk, key)` beside the fields, loading the model when the row, the
    /// install or the document changed. `revision` is the editor's document revision; `install` the
    /// folder `/data/GameData.cff` was loaded from (the art's paks live beside it).
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &TableDoc,
        install: &str,
        chunk: u16,
        key: i64,
        revision: u64,
    ) {
        if !model::previews(chunk) {
            return;
        }
        ui.vertical(|ui| {
            ui.label(egui::RichText::new("3-D preview").strong());
            let row = (PathBuf::from(install), chunk, key);
            if self.row.as_ref() != Some(&row) {
                // Another row: its own clips, from the start.
                self.row = Some(row);
                self.clip = None;
                self.clock = 0.0;
                self.key = None;
            }
            let want = Key {
                install: PathBuf::from(install),
                chunk,
                key,
                revision,
            };
            if self.key.as_ref() != Some(&want) {
                self.key = Some(want);
                self.load(doc, install, chunk, key);
            }
            self.viewport(ui);
            self.controls(ui);
            self.animation(ui);
        });
    }

    /// Resolve the row and load its model, or keep the notice that says why there is none.
    fn load(&mut self, doc: &TableDoc, install: &str, chunk: u16, key: i64) {
        self.shown = None;
        self.texture = None;
        self.picture = None;
        self.dressing = None;
        self.static_label = None;
        self.notice = None;
        self.saved = None;
        // The box names the row on show before anything is loaded: a row whose model cannot be
        // drawn (an item no unit wears) used to keep the previous row's file, so an item showed a
        // building's portrait name.
        self.portrait = portrait_of(chunk, key).unwrap_or_default();
        let resolved = match model::resolve_model(doc, chunk, key) {
            Ok(resolved) => resolved,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        let art = match self.art_for(Path::new(install), doc.baseline()) {
            Ok(art) => art,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        let Some(context) = render::context() else {
            self.notice = Some("this machine has no GPU adapter for the preview".to_string());
            return;
        };
        match resolved {
            model::Model::Figure(dressing) => {
                let loaded = match model::load(&art, &dressing) {
                    Ok(model) => model,
                    Err(error) => {
                        self.notice = Some(error);
                        return;
                    }
                };
                let shown = match render::Shown::new(&context, loaded) {
                    Ok(shown) => shown,
                    Err(error) => {
                        self.notice = Some(format!("the model does not upload: {error}"));
                        return;
                    }
                };
                self.portrait =
                    portrait_of(chunk, key).unwrap_or_else(|| default_portrait(&dressing));
                self.context = Some(context);
                self.shown = Some(shown);
                self.dressing = Some(dressing);
            }
            model::Model::Static(spec) => {
                let Some(library) = self.library_for(Path::new(install), &art) else {
                    self.notice = Some("the install's object libraries do not load".to_string());
                    return;
                };
                let loaded = match static_model::load(&art, &library, spec.chunk, spec.id) {
                    Ok(model) => model,
                    Err(error) => {
                        self.notice = Some(error);
                        return;
                    }
                };
                let label = spec.label.clone();
                let shown = match render::Shown::new_static(&context, loaded) {
                    Ok(shown) => shown,
                    Err(error) => {
                        self.notice = Some(format!("the model does not upload: {error}"));
                        return;
                    }
                };
                self.portrait = portrait_of(chunk, key).unwrap_or_else(|| static_portrait(&spec));
                self.context = Some(context);
                self.shown = Some(shown);
                self.static_label = Some(label);
            }
        }
    }

    /// The install's art, opened once per install folder.
    fn art_for(&mut self, install: &Path, db: &Database) -> Result<std::rc::Rc<Art>, String> {
        if let Some((cached, art)) = &self.art {
            if cached == install {
                return Ok(art.clone());
            }
        }
        let art = crate::install::open_art(install, db).map_err(|e| {
            if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                eprintln!("editor: preview art: {e:?} (install {})", install.display());
            }
            format!(
                "the install's art does not open ({}): {e}",
                install.display()
            )
        })?;
        let art = std::rc::Rc::new(art);
        self.art = Some((install.to_path_buf(), art.clone()));
        Ok(art)
    }

    /// The install's object and building libraries, loaded once per install folder.
    fn library_for(
        &mut self,
        install: &Path,
        art: &Art,
    ) -> Option<std::rc::Rc<sf_render::objects::ObjectLibrary>> {
        if let Some((cached, library)) = &self.library {
            if cached == install {
                return Some(library.clone());
            }
        }
        let library = std::rc::Rc::new(sf_render::objects::ObjectLibrary::load(art));
        self.library = Some((install.to_path_buf(), library.clone()));
        Some(library)
    }

    /// The picture, its drag and its wheel.
    fn viewport(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().clamp(140.0, 320.0);
        let height = (width * 1.15).round();
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click_and_drag());
        if let Some(error) = &self.notice {
            ui.painter()
                .rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
            ui.put(
                rect.shrink(6.0),
                egui::Label::new(
                    egui::RichText::new(error)
                        .small()
                        .color(ui.visuals().weak_text_color()),
                )
                .wrap(),
            );
            return;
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
                self.orbit = self.orbit.zoomed(scroll);
            }
        }
        // The panel's own clock: it advances only while the animation plays.
        let now = ui.input(|i| i.time);
        let dt = self
            .last_time
            .map_or(0.0, |last| (now - last).clamp(0.0, 1.0) as f32);
        self.last_time = Some(now);
        if self.playing {
            self.clock = (self.clock + dt * self.speed.max(0.0)) % 86_400.0;
        }
        let pixels_per_point = ui.ctx().pixels_per_point().max(0.5);
        let px = ((rect.width() * pixels_per_point).round() as u32).clamp(16, 2048);
        let py = ((rect.height() * pixels_per_point).round() as u32).clamp(16, 2048);
        let key = PictureKey(
            (self.clock * POSE_FPS as f32).floor().max(0.0) as u64,
            px,
            py,
            orbit_bits(self.orbit),
            clip_code(self.clip),
            (self.speed * 100.0).round() as u32,
        );
        if self.picture != Some(key) {
            self.draw(ui.ctx(), key);
        }
        if let Some(texture) = &self.texture {
            ui.painter().image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                crate::ui::style::EMBER_FORGE.white,
            );
        }
        ui.painter().rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
            egui::StrokeKind::Inside,
        );
        // The clip is playing: the picture changes at POSE_FPS, not on every input.
        if self.playing {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(1_000 / POSE_FPS as u64));
        }
    }

    /// Render one picture into the preview's texture.
    fn draw(&mut self, ctx: &egui::Context, key: PictureKey) {
        let (Some(shown), Some(context)) = (self.shown.as_mut(), self.context.as_ref()) else {
            return;
        };
        match shown.frame(context, self.clip, self.clock, self.orbit, key.1, key.2) {
            Ok(frame) => {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [key.1 as usize, key.2 as usize],
                    &frame.rgba8,
                );
                self.texture =
                    Some(ctx.load_texture("model preview", image, egui::TextureOptions::LINEAR));
                self.picture = Some(key);
            }
            Err(error) => {
                self.notice = Some(format!("the picture does not render: {error}"));
                self.picture = Some(key);
            }
        }
    }

    /// The animation picker: every clip the model has, play/pause and the speed.
    fn animation(&mut self, ui: &mut egui::Ui) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        if shown.is_static() {
            ui.label(
                egui::RichText::new(if shown.is_animated() {
                    "its moving part is shown at rest (the map loops it)"
                } else {
                    "a static model: it has no animation clips"
                })
                .small()
                .weak(),
            );
            return;
        }
        ui.label(egui::RichText::new("Animation").strong());
        ui.horizontal(|ui| {
            let clips = shown.clip_kinds();
            let current = self.clip.unwrap_or(ClipKind::Idle);
            let mut pick = None;
            egui::ComboBox::from_id_salt("preview_clip")
                .selected_text(clip_label(current))
                .show_ui(ui, |ui| {
                    for clip in &clips {
                        if ui
                            .add(egui::Button::selectable(
                                *clip == current,
                                clip_label(*clip),
                            ))
                            .clicked()
                        {
                            pick = Some(*clip);
                            ui.close();
                        }
                    }
                });
            if let Some(clip) = pick {
                self.clip = Some(clip);
                self.clock = 0.0;
                self.picture = None;
            }
            let label = if self.playing { "Pause" } else { "Play" };
            if ui
                .button(label)
                .on_hover_text("the clip time is the editor's own: it never steps the game")
                .clicked()
            {
                self.playing = !self.playing;
                self.picture = None;
            }
            if ui
                .button("Restart")
                .on_hover_text("back to the clip's first frame")
                .clicked()
            {
                self.clock = 0.0;
                self.picture = None;
            }
            ui.label("Speed");
            let mut speed = self.speed;
            if ui
                .add(
                    egui::DragValue::new(&mut speed)
                        .range(0.05..=4.0)
                        .speed(0.05)
                        .suffix(" x"),
                )
                .on_hover_text("1 x is the game's own timing")
                .changed()
            {
                self.speed = speed;
                self.picture = None;
            }
        });
        ui.horizontal(|ui| {
            let clips = shown.clip_kinds().len();
            let seconds = shown
                .figure()
                .and_then(|model| model.clip_duration(self.clip.unwrap_or(ClipKind::Idle)));
            let duration = match seconds {
                Some(seconds) => format!("{seconds:.2} s"),
                None => "no duration".to_string(),
            };
            ui.label(
                egui::RichText::new(format!(
                    "{clips} clip{} · {duration} · t = {:.2} s",
                    crate::ui::widgets::plural_suffix(clips),
                    self.clock
                ))
                .small()
                .weak(),
            );
        });
    }

    /// The name line, the reset button and the portrait capture.
    fn controls(&mut self, ui: &mut egui::Ui) {
        if let Some(label) = &self.static_label {
            ui.label(egui::RichText::new(label).strong());
        }
        if let Some(dressing) = &self.dressing {
            ui.label(egui::RichText::new(&dressing.label).strong());
            let subject = match dressing.subject {
                model::Subject::Unit { unit } => format!("unit {unit}"),
                model::Subject::Item { item, unit } => format!("item {item} on unit {unit}"),
                model::Subject::Building { building } => format!("building {building}"),
                model::Subject::Object { object } => format!("object {object}"),
            };
            ui.label(
                egui::RichText::new(format!("{subject} · race {}", dressing.race))
                    .small()
                    .weak(),
            );
        }
        if let Some(shown) = &self.shown {
            if shown.is_static() {
                let parts = shown.parts();
                if !parts.is_empty() {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} mesh{}: {}",
                            parts.len(),
                            crate::ui::widgets::plural_es(parts.len()),
                            parts.join(", ")
                        ))
                        .small()
                        .weak(),
                    );
                }
            } else if let Some(figure) = shown.figure() {
                if !model::has_idle(figure) {
                    ui.label(
                        egui::RichText::new("no idle movie: the model is drawn in its first pose")
                            .small()
                            .weak(),
                    );
                }
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Reset view").clicked() {
                self.orbit = Orbit::default();
            }
            let ready = self.shown.is_some();
            if ui
                .add_enabled(ready, egui::Button::new("Save portrait"))
                .on_hover_text(format!(
                    "write the preview as the game's portrait, {PORTRAIT} x {PORTRAIT} pixels \
                     (the size of the HUD's detail window)"
                ))
                .clicked()
            {
                match self.save_portrait() {
                    Ok(path) => self.saved = Some(path.display().to_string()),
                    Err(error) => self.notice = Some(error),
                }
            }
        });
        // The preview sits in a narrow column: the label above, the field and the button
        // below it, the field taking what the button leaves.
        ui.label("Portrait file");
        let field = (ui.available_width() - 120.0).clamp(80.0, 260.0);
        // The box shows the file's name only (the whole path is in the hover); typing a bare
        // name keeps the folder, typing a path replaces it.
        ui.horizontal(|ui| {
            let full = self.portrait.clone();
            let mut shown = Path::new(&full)
                .file_name()
                .map_or_else(|| full.clone(), |n| n.to_string_lossy().to_string());
            let response = ui
                .add(
                    crate::ui::widgets::line_edit(&mut shown)
                        .desired_width(field)
                        .hint_text("where the portrait goes"),
                )
                .on_hover_text(if full.is_empty() {
                    "where the portrait goes"
                } else {
                    full.as_str()
                });
            if response.changed() {
                self.portrait = if shown.contains(['/', '\\']) {
                    shown
                } else {
                    match Path::new(&full).parent() {
                        Some(dir) if !full.is_empty() => dir.join(&shown).display().to_string(),
                        _ => shown,
                    }
                };
            }
            if ui
                .button("Choose file...")
                .on_hover_text("Open the system's file dialog")
                .clicked()
            {
                if let Some(chosen) = crate::ui::dialog::browse(
                    crate::ui::dialog::Pick::Save(crate::ui::dialog::PICTURES),
                    &self.portrait,
                ) {
                    self.portrait = chosen;
                }
            }
        });
        if let Some(path) = &self.saved {
            // The file's name and size, not its whole path (the path is in the field above and
            // in the hover).
            ui.label(egui::RichText::new(written_label(path)).small().weak())
                .on_hover_text(path.as_str());
        }
    }

    /// Write the preview as a portrait PNG at the game's detail-window size.
    pub fn save_portrait(&mut self) -> Result<PathBuf, String> {
        let (Some(shown), Some(context)) = (self.shown.as_mut(), self.context.as_ref()) else {
            return Err("no model is shown".to_string());
        };
        let path = self.portrait.trim();
        if path.is_empty() {
            return Err("name a file for the portrait first".to_string());
        }
        let frame = shown.frame_portrait(context, self.clip, self.clock, self.orbit, PORTRAIT)?;
        render::write_png(Path::new(path), &frame)?;
        Ok(PathBuf::from(path))
    }

    /// Write the portrait to `path` (the scripted `portrait:PATH` step; the button uses the
    /// panel's own field).
    pub fn save_portrait_to(&mut self, path: &Path) -> Result<PathBuf, String> {
        self.portrait = path.display().to_string();
        self.save_portrait()
    }
}

/// What the panel says after a portrait was written: the file's name and size, never its path.
fn written_label(path: &str) -> String {
    let file = Path::new(path);
    let name = file.file_name().map_or_else(
        || path.to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let size = std::fs::metadata(file)
        .map(|meta| format!(", {} KB", meta.len().div_ceil(1024)))
        .unwrap_or_default();
    format!("portrait written: {name}{size}")
}

/// The portrait file of a table row, named after the row's kind and id, in the editor's scratch
/// folder's `portraits/`: `portrait-unit-117.png`, `portrait-item-684.png`,
/// `portrait-building-12.png`, `portrait-object-3.png`. `None` for a table the preview does not
/// show. The table says which kind, so the name is right even when the model cannot load.
fn portrait_of(chunk: u16, key: i64) -> Option<String> {
    let kind = match chunk {
        model::UNITS | model::CREATURES => "unit",
        model::ITEMS | model::ITEM_STATS | model::ITEM_UI | model::ITEM_WEAPON => "item",
        model::BUILDINGS => "building",
        model::OBJECTS => "object",
        _ => return None,
    };
    let key = u16::try_from(key).ok()?;
    Some(
        crate::terrain::ui::scratch_dir()
            .join("portraits")
            .join(format!("portrait-{kind}-{key}.png"))
            .display()
            .to_string(),
    )
}

/// The default portrait path of a dressing, named after the row, in the editor's scratch folder's
/// `portraits/` (`terrain::ui::scratch_dir`: `target/editor-out` in a source checkout, else the
/// temp dir), never a path relative to wherever the editor was started.
fn default_portrait(dressing: &model::Dressing) -> String {
    let name = match dressing.subject {
        model::Subject::Unit { unit } => format!("portrait-unit-{unit}.png"),
        model::Subject::Item { item, .. } => format!("portrait-item-{item}.png"),
        model::Subject::Building { building } => format!("portrait-building-{building}.png"),
        model::Subject::Object { object } => format!("portrait-object-{object}.png"),
    };
    crate::terrain::ui::scratch_dir()
        .join("portraits")
        .join(name)
        .display()
        .to_string()
}

/// The default portrait path of a static model.
fn static_portrait(spec: &model::StaticSpec) -> String {
    let name = match spec.subject {
        model::Subject::Building { building } => format!("portrait-building-{building}.png"),
        model::Subject::Object { object } => format!("portrait-object-{object}.png"),
        model::Subject::Unit { unit } => format!("portrait-unit-{unit}.png"),
        model::Subject::Item { item, .. } => format!("portrait-item-{item}.png"),
    };
    crate::terrain::ui::scratch_dir()
        .join("portraits")
        .join(name)
        .display()
        .to_string()
}

fn orbit_bits(orbit: Orbit) -> [u32; 3] {
    [
        orbit.yaw.to_bits(),
        orbit.pitch.to_bits(),
        orbit.zoom.to_bits(),
    ]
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

    fn dressing(subject: model::Subject) -> model::Dressing {
        model::Dressing {
            subject,
            label: "Anything".to_string(),
            unit: 117,
            race: 3,
            slots: [0; model::SLOTS],
            scale: 1.0,
        }
    }

    /// The portrait's default name says which row it shows, under the scratch folder.
    #[test]
    fn the_written_label_names_the_file_and_its_size_not_the_path() {
        let dir = std::env::temp_dir().join("openforce-portrait-label");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("portrait-unit-117.png");
        std::fs::write(&file, vec![0u8; 2048]).expect("write");
        let text = written_label(&file.display().to_string());
        assert_eq!(text, "portrait written: portrait-unit-117.png, 2 KB");
        assert_eq!(
            written_label("nowhere/missing.png"),
            "portrait written: missing.png"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_row_whose_model_cannot_load_still_names_its_own_portrait() {
        // The default catalogue view loads building 1 before the author switches to the items; an
        // item no unit wears cannot be drawn, and its box must not keep the building's file.
        let doc = crate::dbedit::model::testutil::spells_doc();
        let mut state = PreviewState {
            portrait: "portraits/portrait-building-1.png".to_string(),
            ..PreviewState::default()
        };
        state.load(&doc, "", model::ITEMS, 684);
        assert!(state.notice.is_some(), "the item has no wearer to draw");
        assert!(
            state
                .portrait
                .replace('\\', "/")
                .ends_with("portraits/portrait-item-684.png"),
            "the box names the item: {}",
            state.portrait
        );
    }

    #[test]
    fn the_portrait_is_named_after_the_row() {
        let unit = default_portrait(&dressing(model::Subject::Unit { unit: 117 }));
        assert!(
            Path::new(&unit).starts_with(crate::terrain::ui::scratch_dir().join("portraits")),
            "{unit}"
        );
        assert!(
            unit.replace('\\', "/")
                .ends_with("portraits/portrait-unit-117.png"),
            "{unit}"
        );
        let item = default_portrait(&dressing(model::Subject::Item {
            item: 684,
            unit: 117,
        }));
        assert!(
            item.replace('\\', "/").ends_with("portrait-item-684.png"),
            "{item}"
        );
        let building = default_portrait(&dressing(model::Subject::Building { building: 12 }));
        assert!(
            building
                .replace('\\', "/")
                .ends_with("portrait-building-12.png"),
            "{building}"
        );
    }

    /// The picture is redrawn when the orbit, the clip or the speed moves, and not while nothing
    /// changes.
    #[test]
    fn the_picture_key_follows_the_orbit_the_clip_and_the_speed() {
        let still = orbit_bits(Orbit::default());
        assert_eq!(still, orbit_bits(Orbit::default()));
        assert_ne!(still, orbit_bits(Orbit::default().dragged(10.0, 0.0)));
        assert_ne!(still, orbit_bits(Orbit::default().zoomed(50.0)));
        assert_ne!(clip_code(None), clip_code(Some(ClipKind::Walk)));
        assert_eq!(clip_code(None), clip_code(Some(ClipKind::Idle)));
        assert_ne!(
            clip_code(Some(ClipKind::Special(1))),
            clip_code(Some(ClipKind::Special(2)))
        );
    }

    /// Every clip the model can pick has a name of its own.
    #[test]
    fn every_clip_has_a_plain_name() {
        for kind in [
            ClipKind::Idle,
            ClipKind::Walk,
            ClipKind::Run,
            ClipKind::War,
            ClipKind::Attack,
            ClipKind::Cast,
            ClipKind::Die,
            ClipKind::Special(2),
            ClipKind::Talk,
            ClipKind::Retreat,
        ] {
            let label = clip_label(kind);
            assert!(!label.is_empty());
            assert!(!label.contains('_'), "{label}");
            assert!(!label.contains("ClipKind"), "{label}");
        }
        assert_eq!(clip_label(ClipKind::Idle), "Idle");
        assert_eq!(clip_label(ClipKind::Special(3)), "Idle variant 3");
    }
}
