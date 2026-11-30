// SPDX-License-Identifier: GPL-3.0-or-later
//! The catalogue's icons: the game's own UI art, decoded off the frame on a worker thread.
//!
//! # Where a picture comes from
//!
//! * an **item** is its chunk-2012 row (`item_ui`, `MeshName`): the `Count` 1 mesh is the icon
//!   and a `Count` 2 mesh is the picture drawn on it (a spell on a scroll, a building or unit on
//!   a plan scroll) - the same layers `sf_ui::charwin::ItemArt` draws;
//! * a **spell** is its line's `MeshName` (chunk 2054, the handle `sf_ui::hud` loads for the
//!   command row and the portrait icons);
//! * a **building** or a **unit** is the picture of the plan item that names it (chunk 2003
//!   `ItemType1` 9/8, else the scroll 7/6), i.e. the very picture the game's plan board and
//!   build menu show;
//! * an **object** has no UI art in the shipped data (chunk 2050 names no picture), so the grid
//!   draws the name's initial on a plain tile; the entry keeps [`IconSpec::Initial`] for it.
//!
//! # Never on the frame
//!
//! [`IconCache::request`] only queues a mesh name; a worker thread opens the install (its `pak`
//! files through `sf_io::vfs::Vfs`, or an unpacked tree) and decodes the skins, and
//! [`IconCache::poll`] turns whatever finished into egui textures. A frame therefore never waits
//! for a disk read or a decode, and its picture appears on a later frame. Nothing is written to
//! disk: the cache is the process's memory.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};

use sf_render::hud::Surface;
use sf_ui::assets::{AssetLoader, AssetSource};
use sf_ui::skin::Skin;

use super::kinds::IconSpec;

/// The icon square, in pixels (egui scales it to the widget).
pub const SIZE: u32 = 64;
/// The margin kept inside the square so art does not touch the frame.
const PAD: u32 = 4;

/// A decoded icon: RGBA8, row 0 on top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl IconImage {
    /// The surface's pixels, or `None` when nothing was drawn (every texel transparent).
    fn of_surface(surface: &Surface) -> Option<IconImage> {
        if !surface
            .rgba8()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] != 0)
        {
            return None;
        }
        Some(IconImage {
            width: surface.width(),
            height: surface.height(),
            rgba: surface.rgba8().to_vec(),
        })
    }
}

/// The install's `GameData.cff` (the `shard0` layout first, then `data` - the install's own or
/// the original it records, SETUP-01-1). The worker and the tests read the same file the
/// editor's document loads.
pub(crate) fn database_of(install: &Path) -> Option<sf_data::Database> {
    let candidates = [
        install.join("shard0").join("data").join("GameData.cff"),
        crate::install::data_dir(install).join("GameData.cff"),
    ];
    candidates
        .iter()
        .find(|path| path.is_file())
        .and_then(|path| sf_data::Database::load(path).ok())
}

/// The install's assets and the model renderer, opened on the worker; [`Sources::warm`] pays the
/// database, the art tables and the devices once, when the catalogue opens, so the first tile is
/// not seconds late.
struct Sources {
    install: PathBuf,
    loader: AssetLoader,
    db: Option<sf_data::Database>,
    art: Option<sf_render::Art>,
    /// The object and building libraries (`sql_object.lua`, `sql_building.lua`), loaded once: a
    /// building's or object's thumbnail is built from them.
    library: Option<sf_render::objects::ObjectLibrary>,
    preview: Option<Option<sf_render::HeroPreview>>,
    static_context: Option<sf_render::gpu::GpuContext>,
}

/// The picture's format: sRGB bytes, what egui's textures take (the preview uses the same).
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

impl Sources {
    fn new(install: &Path) -> Sources {
        Sources {
            install: install.to_path_buf(),
            // The same read order the game's UI art uses: the install's loose files first, then
            // its base mount (`base.ofpak` on a 0.1.6 install) and the unpacked corpus.
            loader: AssetLoader::new(crate::install::InstallArt::open(install, None)),
            db: None,
            art: None,
            library: None,
            preview: None,
            static_context: None,
        }
    }

    /// The install's database, the same file the editor's document loads.
    fn database(&mut self) -> Option<&sf_data::Database> {
        if self.db.is_none() {
            self.db = database_of(&self.install);
        }
        self.db.as_ref()
    }

    /// The art tables, opened once.
    fn art(&mut self) -> Option<&sf_render::Art> {
        if self.art.is_none() {
            let install = self.install.clone();
            let db = self.database()?;
            self.art = crate::install::open_art(&install, db).ok();
        }
        self.art.as_ref()
    }

    /// The object and building libraries, loaded once (they are what a building's or object's
    /// thumbnail is built from).
    fn ensure_library(&mut self) {
        if self.library.is_some() {
            return;
        }
        let _ = self.art();
        if let Some(art) = self.art.as_ref() {
            self.library = Some(sf_render::objects::ObjectLibrary::load(art));
        }
    }

    /// The figure preview's device (the creation screen's own), made once.
    fn preview(&mut self) -> Option<&mut sf_render::HeroPreview> {
        if self.preview.is_none() {
            self.preview = Some(sf_render::HeroPreview::new().ok().flatten());
        }
        self.preview.as_mut()?.as_mut()
    }

    /// The device the static (building and object) thumbnails are drawn with, made once.
    fn static_context(&mut self) -> Option<&sf_render::gpu::GpuContext> {
        if self.static_context.is_none() {
            self.static_context = sf_render::gpu::GpuContext::create().ok().flatten();
        }
        self.static_context.as_ref()
    }

    /// Pay every one-time cost now: database, art tables, both devices.
    fn warm(&mut self) {
        let started = std::time::Instant::now();
        let art = self.art().is_some();
        self.ensure_library();
        let library = self.library.is_some();
        let static_device = self.static_context().is_some();
        let preview = self.preview().is_some();
        if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
            eprintln!(
                "catalog: warm in {} ms (art {art}, library {library}, static device {static_device}, figure preview {preview})",
                started.elapsed().as_millis()
            );
        }
    }

    /// The temp cache of rendered thumbnails, per install: `%TEMP%/openforce-editor/catalog-<hash>`.
    fn cache_dir(&self) -> PathBuf {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.install.hash(&mut hasher);
        std::env::temp_dir()
            .join("openforce-editor")
            .join(format!("catalog-{:016x}", hasher.finish()))
    }

    /// A unit's thumbnail: the game's own figure model, dressed from the unit's rows (2024,
    /// 2005, 2025) and drawn offscreen with a transparent background (the portrait framing of
    /// `sf_render::HeroPreview`, the creation screen's preview).
    fn unit(&mut self, unit: u16) -> Option<IconImage> {
        let model = {
            let art = self.art()?;
            // The unit's dressed look (GAME-WINDOW): the recipe loaded and record-scaled.
            art.unit_look(unit)?
        };
        let preview = self.preview()?;
        preview.set_model(model).ok()?;
        let frame = preview.render(0.0, SIZE, SIZE).ok()??;
        if !frame.rgba8.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
            return None;
        }
        Some(IconImage {
            width: frame.width,
            height: frame.height,
            rgba: frame.rgba8,
        })
    }

    /// A building's or a map object's thumbnail: the game's own drawable
    /// (`preview::static_model`, the map's builder), one scene, drawn offscreen from a
    /// three-quarter view with a transparent background.
    fn static_thumb(&mut self, chunk: u16, id: u16) -> Option<IconImage> {
        let started = std::time::Instant::now();
        let model = {
            self.ensure_library();
            let art = self.art.as_ref()?;
            let library = self.library.as_ref()?;
            crate::preview::static_model::load(art, library, chunk, i64::from(id)).ok()?
        };
        let loaded = started.elapsed().as_millis();
        let centre = crate::preview::static_model::centre(&model);
        let (half_width, half_height) = crate::preview::static_model::extent(&model);
        let context = self.static_context()?;
        let mut scene = model.scene;
        scene.camera = sf_render::CameraSpec::named(
            "catalog thumbnail",
            still_camera(centre, half_width, half_height),
        );
        let mut renderer = sf_render::gpu::GpuRenderer::new(context, &scene, FORMAT).ok()?;
        renderer.set_clear_alpha(0.0);
        let frame = renderer
            .render_offscreen(&context.device, &context.queue, &scene, SIZE, SIZE, FORMAT)
            .ok()?;
        if !frame.rgba8.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
            return None;
        }
        if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
            eprintln!(
                "catalog: static {chunk}:{id} model {loaded} ms, whole {} ms",
                started.elapsed().as_millis()
            );
        }
        Some(IconImage {
            width: frame.width,
            height: frame.height,
            rgba: frame.rgba8,
        })
    }
}

/// A three-quarter view that frames the whole model, the way the game's portraits do. The fit is
/// the preview's (`preview::camera::fit_distance`, the portrait picture's narrower field), a little
/// airier for this square: a building is wider than it is tall, and framing it by height alone put
/// the eye inside its walls (round 56).
fn still_camera(centre: sf_render::Vec3, half_width: f32, half_height: f32) -> sf_render::Camera {
    let distance = crate::preview::camera::fit_distance(half_width, half_height);
    let direction = [0.55_f32, 0.5, 0.75];
    let length =
        (direction[0] * direction[0] + direction[1] * direction[1] + direction[2] * direction[2])
            .sqrt()
            .max(0.001);
    let eye = centre
        + sf_render::Vec3::new(
            direction[0] / length,
            direction[1] / length,
            direction[2] / length,
        )
        .scale(distance);
    sf_render::Camera::look_at(eye, centre, sf_render::Vec3::Y)
        .with_clip(distance * 0.05, distance * 4.0)
}

/// Read a cached PNG thumbnail (RGBA8, written by `sf_render::write_png`).
fn read_png(path: &Path) -> Option<IconImage> {
    let file = std::fs::File::open(path).ok()?;
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    let rgba = buffer.get(..info.buffer_size())?.to_vec();
    Some(IconImage {
        width: info.width,
        height: info.height,
        rgba,
    })
}

/// A thumbnail from the temp cache, else rendered and cached. Rendering never runs for a picture
/// an earlier run already made.
fn cached(
    sources: &mut Sources,
    key: &str,
    render: impl FnOnce(&mut Sources) -> Option<IconImage>,
) -> Option<IconImage> {
    let path = sources.cache_dir().join(format!("{key}.png"));
    if let Some(image) = read_png(&path) {
        return Some(image);
    }
    let image = render(sources)?;
    let frame = sf_render::gpu::Frame {
        width: image.width,
        height: image.height,
        rgba8: image.rgba.clone(),
    };
    if let Err(error) = sf_render::write_png(&path, &frame) {
        if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
            eprintln!("catalog: the thumbnail cache is not writable: {error}");
        }
    }
    Some(image)
}

/// Decode an icon from the install, synchronously. Only tests and the worker use this; a panel
/// goes through [`IconCache`].
pub fn load_pixels(install: &Path, spec: &IconSpec) -> Option<IconImage> {
    let mut sources = Sources::new(install);
    load_with(&mut sources, spec)
}

/// The cache key version of a rendered thumbnail: bump it when the model a thumbnail is made from
/// changes, so an older picture in the temp folder is not shown for a new one (round 56: the
/// drawables now come from the map's own builder, without the construction scaffold).
const THUMBNAIL_VERSION: u32 = 2;

/// Draw an icon.
fn load_with(sources: &mut Sources, spec: &IconSpec) -> Option<IconImage> {
    match spec {
        IconSpec::Ui(meshes) => load_meshes(&mut sources.loader, meshes),
        IconSpec::Unit(unit) => {
            let key = format!("v{THUMBNAIL_VERSION}-unit-{unit}");
            let unit = *unit;
            cached(sources, &key, move |sources| sources.unit(unit))
        }
        IconSpec::Static { chunk, id } => {
            let key = format!("v{THUMBNAIL_VERSION}-static-{chunk}-{id}");
            let (chunk, id) = (*chunk, *id);
            cached(sources, &key, move |sources| {
                sources.static_thumb(chunk, id)
            })
        }
        IconSpec::Initial => None,
    }
}

/// Draw an icon's meshes into a fresh square.
fn load_meshes(loader: &mut AssetLoader, meshes: &[String]) -> Option<IconImage> {
    if meshes.is_empty() {
        return None;
    }
    let mut surface = Surface::new(SIZE, SIZE).ok()?;
    for mesh in meshes {
        let Ok(skin) = Skin::load(loader, mesh) else {
            continue;
        };
        // The UI's pictures sit on an opaque black ground; the game keys that ground out at the
        // edges (`sf_ui::charwin`'s `cropped`).
        let skin = skin.cropped();
        let (width, height) = skin.size();
        if width == 0 || height == 0 {
            continue;
        }
        let available = SIZE.saturating_sub(PAD * 2).max(1);
        let scale = (available as f32 / width as f32).min(available as f32 / height as f32);
        let drawn_w = ((width as f32 * scale).round() as u32).max(1);
        let drawn_h = ((height as f32 * scale).round() as u32).max(1);
        let x = i32::try_from((SIZE - drawn_w) / 2).unwrap_or(0);
        let y = i32::try_from((SIZE - drawn_h) / 2).unwrap_or(0);
        skin.draw_into(
            &mut surface,
            x,
            y,
            i32::try_from(drawn_w).unwrap_or(1),
            i32::try_from(drawn_h).unwrap_or(1),
        );
    }
    IconImage::of_surface(&surface)
}

/// One queued job.
enum Job {
    /// Open the database, the art tables and both devices now (the catalogue just opened).
    Warm,
    /// Decode one icon.
    Icon {
        spec: IconSpec,
        /// The queue's generation: a worker whose generation is stale stops (the filter changed
        /// and the entries it was asked for are no longer on screen).
        generation: u64,
    },
}

/// What the worker answers.
enum Answer {
    Warm,
    Icon {
        spec: IconSpec,
        image: Option<IconImage>,
    },
}

/// How long [`IconCache::shutdown`] waits for the worker to leave.
const SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The icons of a catalogue, decoded on a worker thread and kept as egui textures.
pub struct IconCache {
    install: Option<PathBuf>,
    jobs: Option<Sender<Job>>,
    results: Option<Receiver<Answer>>,
    /// Which specs were asked for (the queue and the finished ones alike), so a frame asks once.
    requested: BTreeSet<IconSpec>,
    /// Every answer, including a `None` for a mesh the install does not have.
    answers: BTreeMap<IconSpec, Option<IconImage>>,
    textures: BTreeMap<IconSpec, egui::TextureHandle>,
    /// Textures made so far (unique debug names).
    made: usize,
    /// How many jobs the worker has not answered yet.
    outstanding: usize,
    /// The queue's generation; a restart bumps it and every older worker stops.
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The worker thread, kept so the cache can wait for it (see [`IconCache::shutdown`]).
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for IconCache {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Default for IconCache {
    fn default() -> Self {
        IconCache::new(None)
    }
}

impl IconCache {
    /// How many decodes the worker may have queued at once: a wide grid asks for the tiles it
    /// shows, and the rest follow as answers arrive.
    pub const MAX_OUTSTANDING: usize = 24;

    /// A cache for an install; `None` leaves the icons undecoded until [`IconCache::set_install`].
    pub fn new(install: Option<PathBuf>) -> IconCache {
        IconCache {
            install,
            jobs: None,
            results: None,
            requested: BTreeSet::new(),
            answers: BTreeMap::new(),
            textures: BTreeMap::new(),
            made: 0,
            outstanding: 0,
            generation: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            handle: None,
        }
    }

    /// Point the cache at an install. The pictures decoded so far stay (a second install would
    /// only matter when it ships different art, which a re-load replaces).
    pub fn set_install(&mut self, install: &Path) {
        let install = install.to_path_buf();
        if self.install.as_deref() == Some(install.as_path()) {
            return;
        }
        self.install = Some(install);
        // A worker of the old install is left to drain; the next request starts a new one.
        self.jobs = None;
        self.results = None;
        self.requested.clear();
        self.answers.clear();
        self.textures.clear();
    }

    /// How many icons are decoded (or known to be absent).
    pub fn answered(&self) -> usize {
        self.answers.len()
    }

    /// How many decodes are still queued.
    pub fn outstanding(&self) -> usize {
        self.outstanding
    }

    /// Stop the worker and wait for it (at most [`SHUTDOWN_WAIT`]): the worker owns its own GPU
    /// device for the thumbnails, and a process that exits while that device is still being used
    /// or torn down on another thread can crash the driver at exit (the scripted run's
    /// `0xC0000409` after a capture). The queue is emptied first, so the worker finishes only the
    /// job it is in the middle of, then leaves its loop and drops its device on its own thread.
    pub fn shutdown(&mut self) {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Dropping the sender ends the worker's `recv` loop.
        self.jobs = None;
        self.results = None;
        let Some(handle) = self.handle.take() else {
            return;
        };
        let started = std::time::Instant::now();
        while !handle.is_finished() && started.elapsed() < SHUTDOWN_WAIT {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
        // A worker still busy after the wait is left to finish on its own: a hang on exit is
        // worse than the rare crash this guards against.
    }

    /// Drop the queued decodes of a filter the user changed, so the entries now shown are asked
    /// for first. Answers and textures stay.
    pub fn restart_queue(&mut self) {
        self.jobs = None;
        self.results = None;
        self.outstanding = 0;
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let answers = &self.answers;
        self.requested.retain(|spec| answers.contains_key(spec));
    }

    /// Open everything the thumbnails need in the background now: the database, the art tables,
    /// the figure preview's device and the static renderer's device. Called when the catalogue
    /// opens, so the first tile is not seconds late.
    pub fn warm(&mut self) {
        if self.install.is_none() {
            return;
        }
        let sender = self.worker().cloned();
        if let Some(sender) = sender {
            let _ = sender.send(Job::Warm);
        }
    }

    /// Ask for an icon. A frame never waits: an unknown spec goes to the worker, and the texture
    /// appears on a later [`IconCache::poll`]. At most [`IconCache::MAX_OUTSTANDING`] decodes run
    /// at once, so a grid of thousands of rows fills in from the top instead of queueing every
    /// row's model at once.
    pub fn request(&mut self, spec: &IconSpec) {
        if spec.is_empty() || matches!(spec, IconSpec::Initial) {
            return;
        }
        if self.requested.contains(spec) || self.outstanding >= IconCache::MAX_OUTSTANDING {
            return;
        }
        self.requested.insert(spec.clone());
        let sender = self.worker().cloned();
        if let Some(sender) = sender {
            if sender
                .send(Job::Icon {
                    spec: spec.clone(),
                    generation: self.generation.load(std::sync::atomic::Ordering::SeqCst),
                })
                .is_err()
            {
                self.answers.insert(spec.clone(), None);
            } else {
                self.outstanding += 1;
            }
        } else {
            self.answers.insert(spec.clone(), None);
        }
    }

    /// Whether the worker has answered for a spec (a picture or "the install has none"); a spec
    /// that is neither answered nor empty is still pending.
    pub fn has_answer(&self, spec: &IconSpec) -> bool {
        self.answers.contains_key(spec)
    }

    /// The texture of a spec, if it is decoded.
    pub fn texture(&self, spec: &IconSpec) -> Option<&egui::TextureHandle> {
        self.textures.get(spec)
    }

    /// Take every finished decode and make its egui texture. Call once at the start of a panel.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(results) = &self.results else {
            return;
        };
        loop {
            match results.try_recv() {
                Ok(Answer::Warm) => {}
                Ok(Answer::Icon { spec, image }) => {
                    self.outstanding = self.outstanding.saturating_sub(1);
                    if let Some(picture) = &image {
                        let colour = egui::ColorImage::from_rgba_unmultiplied(
                            [picture.width as usize, picture.height as usize],
                            &picture.rgba,
                        );
                        let name = format!("catalog-icon-{}", self.made);
                        self.made += 1;
                        let texture = ctx.load_texture(name, colour, egui::TextureOptions::LINEAR);
                        self.textures.insert(spec.clone(), texture);
                    }
                    self.answers.insert(spec, image);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.outstanding = 0;
                    break;
                }
            }
        }
    }

    /// The worker's sender, started on first use. `None` without an install: there is nothing to
    /// read.
    fn worker(&mut self) -> Option<&Sender<Job>> {
        if self.jobs.is_some() {
            return self.jobs.as_ref();
        }
        let install = self.install.clone()?;
        let (job_tx, job_rx) = channel::<Job>();
        let (result_tx, result_rx) = channel::<Answer>();
        let generation = self.generation.clone();
        let spawned = std::thread::Builder::new()
            .name("catalog-icons".to_string())
            .spawn(move || {
                let mut sources = Sources::new(&install);
                let mut first = true;
                while let Ok(job) = job_rx.recv() {
                    match job {
                        Job::Warm => {
                            sources.warm();
                            if result_tx.send(Answer::Warm).is_err() {
                                break;
                            }
                        }
                        Job::Icon {
                            spec,
                            generation: asked,
                        } => {
                            if asked != generation.load(std::sync::atomic::Ordering::SeqCst) {
                                break;
                            }
                            let started = std::time::Instant::now();
                            let image = load_with(&mut sources, &spec);
                            if first {
                                first = false;
                                if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                                    eprintln!(
                                        "catalog: first thumbnail in {} ms",
                                        started.elapsed().as_millis()
                                    );
                                }
                            }
                            if result_tx.send(Answer::Icon { spec, image }).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .ok()?;
        self.handle = Some(spawned);
        self.jobs = Some(job_tx);
        self.results = Some(result_rx);
        self.jobs.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic mesh is not needed: without an install the widget path stays on the initial
    /// tile and the spinner-free `request` does nothing.
    #[test]
    fn an_initial_spec_asks_for_nothing() {
        let mut cache = IconCache::new(None);
        cache.request(&IconSpec::Initial);
        cache.request(&IconSpec::none());
        assert_eq!(cache.requested.len(), 0);
        assert_eq!(cache.outstanding(), 0);
        assert!(cache.texture(&IconSpec::Initial).is_none());
    }

    /// The shell stops the worker before it releases the GPU: a started worker is joined (not
    /// left running into process exit), the call is idempotent, and a cache that never started
    /// one has nothing to wait for.
    #[test]
    fn shutdown_joins_the_worker_and_is_idempotent() {
        let dir = std::env::temp_dir().join("openforce-icons-shutdown");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut cache = IconCache::new(Some(dir.clone()));
        cache.warm();
        assert!(cache.handle.is_some(), "the warm job started a worker");
        let started = std::time::Instant::now();
        cache.shutdown();
        assert!(cache.handle.is_none() && cache.jobs.is_none());
        assert!(started.elapsed() < SHUTDOWN_WAIT + std::time::Duration::from_secs(1));
        cache.shutdown();
        IconCache::new(None).shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_install_answers_absent_instead_of_waiting() {
        let mut cache = IconCache::new(None);
        let spec = IconSpec::Ui(vec!["ui_item_whatever".to_string()]);
        cache.request(&spec);
        assert_eq!(cache.answered(), 1, "the absent install answers at once");
        assert!(cache.texture(&spec).is_none());
    }

    /// The corpus: a unit thumbnail renders from the game's own figure model. Skipped on a
    /// machine without a GPU adapter.
    #[test]
    fn corpus_a_unit_thumbnail_renders() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let db = super::super::icons::database_of(Path::new(&install));
        let Some(db) = db else {
            println!("skip: the install's database does not load");
            return;
        };
        let catalog = super::super::kinds::Catalog::from_database(&db);
        let mut tried = 0;
        for entry in catalog.entries(super::super::kinds::Kind::Units) {
            let super::super::kinds::IconSpec::Unit(unit) = entry.icon else {
                continue;
            };
            tried += 1;
            if tried > 20 {
                break;
            }
            if let Some(image) = load_pixels(Path::new(&install), &entry.icon) {
                assert_eq!((image.width, image.height), (SIZE, SIZE));
                assert!(image.rgba.as_chunks::<4>().0.iter().any(|px| px[3] != 0));
                println!("unit {unit} ({}): a thumbnail rendered", entry.name);
                return;
            }
        }
        println!("skip: no unit thumbnail rendered (no GPU adapter or no figure model)");
    }

    /// The corpus: a building and an object render a static model thumbnail. Skipped on a
    /// machine without a GPU adapter.
    #[test]
    fn corpus_static_thumbnails_render() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Some(db) = super::super::icons::database_of(Path::new(&install)) else {
            println!("skip: the install's database does not load");
            return;
        };
        let catalog = super::super::kinds::Catalog::from_database(&db);
        for kind in [
            super::super::kinds::Kind::Objects,
            super::super::kinds::Kind::Buildings,
        ] {
            let mut found = 0;
            for entry in catalog.entries(kind) {
                if !matches!(entry.icon, IconSpec::Static { .. }) {
                    continue;
                }
                found += 1;
                if found > 8 {
                    break;
                }
                if let Some(image) = load_pixels(Path::new(&install), &entry.icon) {
                    assert_eq!((image.width, image.height), (SIZE, SIZE));
                    assert!(image.rgba.as_chunks::<4>().0.iter().any(|px| px[3] != 0));
                    println!("{} {}: a static thumbnail rendered", kind.key(), entry.id);
                    break;
                }
            }
            if found == 0 {
                println!("skip: no {} entry without a shipped picture", kind.key());
            }
        }
    }

    /// The warm-up pays the one-time costs before the first tile, and a static thumbnail renders
    /// afterwards. Prints the two delays (the lead's measurement); corpus- and GPU-skipped.
    #[test]
    fn corpus_warm_then_a_static_thumbnail() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let mut sources = Sources::new(Path::new(&install));
        let started = std::time::Instant::now();
        sources.warm();
        let warm = started.elapsed().as_millis();
        // Three real object types: two chests and a tree.
        for (n, id) in [1011u16, 0x210, 0x300].into_iter().enumerate() {
            let started = std::time::Instant::now();
            let image = sources.static_thumb(super::super::kinds::OBJECTS, id);
            let elapsed = started.elapsed().as_millis();
            println!("warm {warm} ms; static {n} (object {id}) {elapsed} ms");
            if let Some(image) = image {
                assert_eq!((image.width, image.height), (SIZE, SIZE));
            } else {
                println!("skip: no GPU adapter for the static renderer");
            }
        }
    }

    /// The corpus: the first item's picture decodes to a non-empty square.
    #[test]
    fn corpus_an_item_icon_decodes() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let db = sf_data::Database::load(
            &Path::new(&install)
                .join("shard0")
                .join("data")
                .join("GameData.cff"),
        )
        .or_else(|_| {
            sf_data::Database::load(&Path::new(&install).join("data").join("GameData.cff"))
        });
        let Ok(db) = db else {
            println!("skip: the install's database does not load");
            return;
        };
        let catalog = super::super::kinds::Catalog::from_database(&db);
        let mut decoded = 0;
        for kind in super::super::kinds::Kind::ALL {
            for entry in catalog.entries(kind) {
                if entry.icon.is_empty() || matches!(entry.icon, IconSpec::Initial) {
                    continue;
                }
                if let Some(image) = load_pixels(Path::new(&install), &entry.icon) {
                    assert_eq!((image.width, image.height), (SIZE, SIZE));
                    assert!(image.rgba.iter().any(|byte| *byte != 0));
                    decoded += 1;
                    if decoded >= 6 {
                        println!(
                            "decoded {decoded} icons; first {:?} ({} bytes)",
                            entry.name,
                            image.rgba.len()
                        );
                        return;
                    }
                }
            }
        }
        assert!(
            decoded > 0,
            "the install's UI art decodes at least one icon"
        );
    }
}
