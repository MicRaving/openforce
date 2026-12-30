// SPDX-License-Identifier: GPL-3.0-or-later
//! Facial animation in the running game (ours; `docs/spec/FACE-01.md` FACE-01-15 and
//! `docs/spec/FACE-02.md` FACE-02-20).
//!
//! A speaking figure's face moves with its voice: the shell tells the game when a line starts
//! ([`Game::face_speak`]) and stops, the line's `.lip` track comes from the converted game folder
//! (or is analysed from the clip on the spot, `sf_face::library`), and every frame a face command
//! ([`MeshUpdate::face`]) hands the renderer the weights. Figures near the eye that are not
//! speaking blink (and, with a head asset, look around). **Render only:** this reads the world
//! (who stands where, who speaks) and never writes it; the pose is a pure function of the wall
//! clock.
//!
//! The setting `Graphic.FacialAnimation` has three values (FACE-02-05): 0 off (the shipped face),
//! 1 basic (FACE-01: six procedural shapes and the painted overlays on the shipped head, fading
//! with the distance from the eye, full under [`FADE_FULL`], none beyond [`FADE_END`]), 2 full:
//! the figures of a **dialog** (its npc and the avatar), of a **cutscene** (the avatar and every
//! figure that spoke one of its lines) and the ones a **script** asked for
//! (`SFSF.Face.ModelledHead`) show their **head asset** (`<gamedata>/faces/heads/<stem>.glb`),
//! driven by `sf_face::synth` (the speech curves, blinks, gaze toward the partner, brows); every
//! other figure, and one without an asset, is basic (FACE-02-36, the owner's 2026-11-17 rule).
//! No model loads with its head: the director loads a headed copy of the figure's model off the
//! game thread when the figure is wanted, adds it to the scene as growth, and swaps the figure
//! onto it when its mouth rests; at the dialog's or cutscene's end it swaps back (mouth at rest)
//! and keeps the headed drawing for the next talk. The classic look draws no head asset.

use super::*;
use sf_face::library::FaceLibrary;
use sf_face::shapes::BakedShapes;
use sf_face::synth::{self, Curves, GazeTarget, PoseLibrary, N_SHAPES};
use sf_face::track::LipTrack;
use sf_render::face_head::{HeadHide, HeadInput, HeadPartInput, HeadPartKind};
use sf_render::face_morph::{
    face_submesh_vertices, FaceDraw, FaceMorph, FaceOverlay, FaceUpdate, MorphEntry,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

/// The distance (world units, about a metre each) within which the face is fully animated.
pub(super) const FADE_FULL: f32 = 12.0;
/// The distance beyond which the face is left as it ships.
pub(super) const FADE_END: f32 = 30.0;
/// The most faces animated at once (the speaker first, then the nearest).
const MAX_FACES: usize = 6;
/// The swap between the head asset and the procedural face waits for a mouth at rest: every
/// mouth and jaw weight under this (ours).
const REST: f32 = 0.05;
/// Frames a new headed drawing waits after its hand-over before a figure shows it (the window
/// takes a growth on its next frame; ours, a margin).
const HANDED_FRAMES: u32 = 2;

/// How far of the driver's jaw the game shows (ours, owner 2026-11-21, O3-3: "lipsync opens
/// mouths too wide"; FACE-01-16). The original has no jaw to take a range from (its heads are
/// rigid, FACE-01 "no jaw"), so this is a conservative scale on the `jawOpen` weight of the
/// head asset: the driver's widest vowel (0.85 of the dial) opens about half the template's jaw.
/// One place; a later lipsync round tunes it.
pub(super) const JAW_OPEN_SCALE: f32 = 0.6;

/// Scale the jaw of a head asset's weights by [`JAW_OPEN_SCALE`], keeping `mouthClose` under it
/// (the driver never lets the lips close further than the jaw is shut).
pub(super) fn soften_jaw(weights: &mut [f32]) {
    let Some(jaw) = synth::shape_index("jawOpen") else {
        return;
    };
    let Some(open) = weights.get_mut(jaw) else {
        return;
    };
    *open *= JAW_OPEN_SCALE;
    let open = *open;
    if let Some(close) = synth::shape_index("mouthClose").and_then(|k| weights.get_mut(k)) {
        *close = close.min(open.max(0.0));
    }
}

/// The strength of the face at `distance` from the eye: 1 up to [`FADE_FULL`], a smooth fall to 0
/// at [`FADE_END`] (ours).
pub(super) fn distance_fade(distance: f32) -> f32 {
    let t = ((FADE_END - distance) / (FADE_END - FADE_FULL)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Who speaks a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Who {
    Hero,
    Npc(u32),
    /// A figure slot a scenario made speak (`setup face_say`).
    Slot(u16),
}

/// The line being spoken.
struct SpokenLine {
    track: LipTrack,
    /// The speech curves of the head asset's driver, made on first use.
    curves: Option<Curves>,
    /// The wall-clock second the voice was started at.
    since: f32,
    who: Who,
}

/// The game's face state: the setting, the converted data, the baked heads and the line.
pub(super) struct FaceDirector {
    /// `Graphic.FacialAnimation`: 0 off, 1 basic, 2 full.
    pub(super) mode: u8,
    /// The global strength of the pose, 0..1 (tuned live with the owner; 1 by default).
    pub(super) strength: f32,
    library: Option<FaceLibrary>,
    /// The pose library of the head asset's driver (`sf_face/data/visemes.json`).
    poses: Option<PoseLibrary>,
    /// The empty speech curves an idle head blinks and looks around with.
    idle: Option<Curves>,
    /// The baked heads by model index, the [`HEAD_CACHE`] most recently used (FACE-02-17).
    morphs: Lru<usize, Arc<FaceMorph>>,
    /// The model indices without a face rig (cheap: kept for good).
    no_rig: BTreeSet<usize>,
    line: Option<SpokenLine>,
    /// The npc id of the cutscene line spoken last (0: the avatar).
    pub(super) cutscene_npc: u32,
    /// The meshes a face command was last sent for.
    active: BTreeSet<usize>,
    /// The meshes that show their head asset now.
    heads: BTreeSet<usize>,
    /// How many commands were sent (for the scenario probes).
    pub(super) sent: u64,
    /// How many speech lines were reported (the first few are logged).
    noted: u32,
    /// A scenario holds the avatar's face at (mouth opening, lid closure).
    force: Option<(f32, f32)>,
    /// A scenario holds a head asset's shapes (`setup face_force <shape> <weight> ...`).
    force_shapes: Vec<(usize, f32)>,
    /// The figure a scenario looks at (`setup face_view`): the forced shapes go to it.
    focus: Option<u16>,
    /// A scenario makes this figure speak the next line (`setup face_say`).
    speaker_override: Option<u16>,
    /// The scenario's capture camera eye, which the distance fade measures from instead of the game's.
    eye_override: Option<[f32; 3]>,
    /// The speaker's last mouth opening and jaw weight (the probe).
    last_open: (f32, f32),
    /// This frame's head-asset weights of the figures whose bust moves (the speaker, a figure
    /// a scenario forces), by slot (FACE-02-20: the dialog busts read them).
    pub(super) bust_weights: BTreeMap<u16, Vec<f32>>,
    /// Per bust figure: when its picture was last made and whether it was moving then.
    pub(super) bust_frames: BTreeMap<u16, (std::time::Instant, bool)>,
    /// The bust refreshes' cost for the profile: (count, rebuild ms, raster ms).
    pub(super) bust_cost: (u32, f64, f64),
    /// The modelled heads loaded for dialogs, cutscenes and scripts (FACE-02-36).
    pub(super) live: LiveHeads,
}

/// A figure model's headed copy (FACE-02-36), by the index of the plain model.
enum Headed {
    /// Loading on its own thread since then.
    Loading(
        std::sync::mpsc::Receiver<Option<sf_render::FigureModel>>,
        std::time::Instant,
    ),
    /// In the scene: the adopted model and its template mesh.
    Ready { model: usize, template: usize },
    /// The model has no head asset, or the head was refused.
    None,
}

/// One figure that has a headed drawing.
struct Swap {
    /// The plain model the headed one was made from.
    plain_model: usize,
    /// The figure's own drawing and the headed one.
    plain: sf_render::face_head::Drawing,
    headed: sf_render::face_head::Drawing,
    /// Whether the headed drawing is the one drawn now.
    shown: bool,
    /// Frames since the scene holding the headed drawing was handed to the window (`None`
    /// until then).
    handed_frames: Option<u32>,
}

/// The live loading of modelled heads (FACE-02-36): who wants one, the headed models, the
/// figures drawn with them.
#[derive(Default)]
pub(super) struct LiveHeads {
    models: BTreeMap<usize, Headed>,
    /// Headed drawings no figure shows, by plain model, for the next talk.
    spare: BTreeMap<usize, Vec<sf_render::face_head::Drawing>>,
    swaps: BTreeMap<u16, Swap>,
    /// Whether a plain model has a head file (one `stat` per model).
    has_file: BTreeMap<usize, bool>,
    /// The npc ids a script asked for (`SFSF.Face.ModelledHead`).
    script: BTreeSet<u32>,
    /// The figure slots a scenario asked for (`setup face_head`).
    wanted_slots: BTreeSet<u16>,
    /// How many scene meshes the window holds whole, textures written: the meshes of the last
    /// hand-over it finished (`None` before the first).
    resident_meshes: Option<usize>,
    /// Headed models of cutscene speakers the scripts spawn later, loaded ahead by dressing
    /// until the figure appears; dropped at the cutscene's end.
    ahead: BTreeMap<(sf_render::Recipe, u16), Headed>,
    /// Whether a cutscene ran last frame, and the last line seen (tick, npc).
    was_cutscene: bool,
    last_line: Option<(u64, u32)>,
    /// Per speaker of the latest cutscene, at its first line: (slot, its model has a head file,
    /// it was on its headed model then). For the probe.
    first_lines: Vec<(u16, bool, bool)>,
    /// The figures that spoke a line of the running cutscene.
    cutscene: BTreeSet<u16>,
    /// The figures wanted this frame.
    wanted: BTreeSet<u16>,
    /// The procedural mouth's weight of each animated figure last frame (absent: at rest).
    basic_mouth: BTreeMap<u16, f32>,
    /// Whether each figure's head asset was at rest last frame (absent: at rest).
    head_rest: BTreeMap<u16, bool>,
    /// Counters for the probe: loads started, loads finished with a head, swaps in, swaps out,
    /// and the longest load (ms).
    loads: u32,
    loaded: u32,
    shown: u32,
    released: u32,
    load_ms: f64,
    /// Frames a figure on its headed model was posed without its head (why, for the probe): too
    /// far from the eye, past the face budget, or its model has no head asset.
    bare_far: u32,
    bare_cap: u32,
    bare_nohead: u32,
    bare_first: String,
    /// Heads released while a dialog or cutscene ran.
    session_releases: u32,
}

impl LiveHeads {
    /// How many headed models are loading now.
    fn loading(&self) -> usize {
        self.models
            .values()
            .filter(|h| matches!(h, Headed::Loading(..)))
            .count()
    }
}

impl FaceDirector {
    pub(super) fn new() -> FaceDirector {
        install_head_provider();
        FaceDirector {
            mode: 2,
            strength: 1.0,
            library: None,
            poses: None,
            idle: None,
            morphs: Lru::new(HEAD_CACHE),
            no_rig: BTreeSet::new(),
            line: None,
            cutscene_npc: 0,
            active: BTreeSet::new(),
            heads: BTreeSet::new(),
            sent: 0,
            noted: 0,
            force: None,
            force_shapes: Vec::new(),
            focus: None,
            speaker_override: None,
            eye_override: None,
            last_open: (0.0, 0.0),
            bust_weights: BTreeMap::new(),
            bust_frames: BTreeMap::new(),
            bust_cost: (0, 0.0, 0.0),
            live: LiveHeads::default(),
        }
    }

    /// Whether head assets are drawn (full, and not the classic look).
    pub(super) fn full(&self) -> bool {
        self.mode >= 2 && !sf_render::classic::classic().light && self.strength > 0.0
    }

    /// The setting's value (anything above 2 is full, below 0 off).
    pub(super) fn set_mode(&mut self, value: i32) {
        self.mode = value.clamp(0, 2) as u8;
    }

    fn library(&mut self) -> &mut FaceLibrary {
        self.library
            .get_or_insert_with(|| FaceLibrary::open(Some(sf_face::convert::gamedata_dir())))
    }

    fn pose_library(&mut self) -> Option<&PoseLibrary> {
        if self.poses.is_none() {
            match PoseLibrary::builtin() {
                Ok(lib) => self.poses = Some(lib),
                Err(e) => {
                    eprintln!("spellforce: face: no pose library: {e}");
                    return None;
                }
            }
        }
        self.poses.as_ref()
    }

    /// The baked head of a model, made on first use.
    fn morph_for(
        &mut self,
        index: usize,
        model: &sf_render::FigureModel,
    ) -> Option<Arc<FaceMorph>> {
        if let Some(m) = self.morphs.get(&index) {
            return Some(m);
        }
        if self.no_rig.contains(&index) {
            return None;
        }
        let baked = bake_head(self.library(), model);
        eprintln!(
            "spellforce: face: model {} -> {}",
            model.name,
            baked.as_ref().map_or_else(
                || "no rig".to_string(),
                |m| {
                    format!(
                        "head vertices {}..{}, face {:?}, overlay {}",
                        m.first_vertex(),
                        m.first_vertex() + m.vertex_count(),
                        m.face_vertices(),
                        m.overlay().is_some()
                    )
                }
            )
        );
        match &baked {
            // The least recently used head goes; a figure still drawing it holds its own
            // reference until its face is cleared, which frees the renderer's buffers.
            Some(m) => drop(self.morphs.insert(index, m.clone())),
            None => drop(self.no_rig.insert(index)),
        }
        baked
    }

    /// Whether a line is being spoken at wall second `now`.
    fn speaking(&self, now: f32) -> bool {
        self.line
            .as_ref()
            .is_some_and(|l| now - l.since <= l.track.seconds() + 0.2)
    }
}

// ---------------------------------------------------------------------------------------------
// Head assets: read from the game folder and handed to the renderer's model loader.
// ---------------------------------------------------------------------------------------------

/// The folder a review build's test heads are read from (`OPENFORCE_FACE_HEADS`); it is tried
/// before the game folder's own heads.
fn heads_override_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("OPENFORCE_FACE_HEADS")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
}

/// The bytes of head asset `<stem>.glb`: the review folder first, then the game folder's
/// sources (`faces/heads/` loose, in `faces.ofpak` or in a mod layer: the installer's pack
/// removes the loose folder, so a plain file read found no head at all).
fn head_bytes(stem: &str) -> Option<Vec<u8>> {
    sf_face::library::read_face_file(&head_sources(), &format!("heads/{stem}.glb"))
}

/// Whether head asset `<stem>.glb` exists (without reading it from a pack).
fn head_exists(stem: &str) -> bool {
    head_sources().contains(&format!("faces/heads/{stem}.glb"))
}

/// The head assets' sources: the review folder (`OPENFORCE_FACE_HEADS`) as the first layer when it
/// is set, then the game folder's own face sources. The review folder goes through the same
/// `Sources` lookup as every other layer (so the read audit sees it and a name is answered by one
/// resolver), instead of a `std::fs` read in front of it.
fn head_sources() -> sf_assets::gamedata::Sources {
    let base = sf_face::library::face_sources(&sf_face::convert::gamedata_dir());
    let Some(dir) = heads_override_dir() else {
        return base;
    };
    let mut sources = sf_assets::gamedata::Sources::empty();
    sources.push(Arc::new(HeadsFolder(dir)));
    for source in base.all() {
        sources.push(Arc::clone(source));
    }
    sources
}

/// A review folder of head assets (`<stem>.glb` directly in it) answering the game folder's own
/// names (`faces/heads/<stem>.glb`).
#[derive(Debug)]
struct HeadsFolder(std::path::PathBuf);

impl HeadsFolder {
    fn path(&self, name: &str) -> Option<std::path::PathBuf> {
        let stem = name.strip_prefix("faces/heads/")?;
        (!stem.contains(['/', '\\'])).then(|| self.0.join(stem))
    }
}

impl sf_assets::gamedata::FileSource for HeadsFolder {
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(name)?).ok()
    }

    fn contains(&self, name: &str) -> bool {
        self.path(name).is_some_and(|p| p.is_file())
    }

    fn names_under(&self, prefix: &str) -> Vec<String> {
        if !"faces/heads/".starts_with(prefix) && !prefix.starts_with("faces/heads/") {
            return Vec::new();
        }
        let mut out: Vec<String> = std::fs::read_dir(&self.0)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().to_str().map(str::to_ascii_lowercase))
                    .map(|n| format!("faces/heads/{n}"))
                    .filter(|n| n.starts_with(prefix))
                    .collect()
            })
            .unwrap_or_default();
        out.sort_unstable();
        out
    }

    fn describe(&self) -> String {
        format!("review heads {}", self.0.display())
    }
}

/// Whether the game has any head assets at all (the tests' skip check). The review folder
/// (`OPENFORCE_FACE_HEADS`) or the curated game folder a test may read
/// (`GamedataDir::resolve_shard`: `OPENFORCE_GAMEDATA`, else the shard's own conversion) - never
/// the player's per-user cache, so a test cannot pass by whose box runs it (owner row
/// 2026-11-25). The production lookups read the same folder, because `sf_face::convert::gamedata_dir`
/// prefers the shard too.
#[cfg(test)]
fn heads_present() -> bool {
    heads_override_dir().is_some_and(|dir| dir.is_dir())
        || sf_assets::GamedataDir::resolve_shard().is_some_and(|dir| {
            !sf_face::library::face_sources(dir.root())
                .names_under("faces/heads/")
                .is_empty()
        })
}

/// How many head assets (and baked heads) stay loaded (FACE-02-03's LRU of 16, ours).
pub(super) const HEAD_CACHE: usize = 16;

/// A small least-recently-used map: [`Lru::get`] and [`Lru::insert`] mark an entry as used;
/// inserting past the capacity drops the entry used longest ago and hands it back.
#[derive(Debug)]
pub(super) struct Lru<K, V> {
    capacity: usize,
    clock: u64,
    entries: HashMap<K, (V, u64)>,
}

impl<K: std::hash::Hash + Eq + Clone, V: Clone> Lru<K, V> {
    pub(super) fn new(capacity: usize) -> Self {
        Lru {
            capacity: capacity.max(1),
            clock: 0,
            entries: HashMap::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn get<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        self.clock += 1;
        let now = self.clock;
        self.entries.get_mut(key).map(|(v, used)| {
            *used = now;
            v.clone()
        })
    }

    /// Insert (or refresh) an entry; returns the one evicted to make room.
    pub(super) fn insert(&mut self, key: K, value: V) -> Option<(K, V)> {
        self.clock += 1;
        let mut evicted = None;
        if !self.entries.contains_key(&key) && self.entries.len() >= self.capacity {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                evicted = self.entries.remove(&k).map(|(v, _)| (k, v));
            }
        }
        self.entries.insert(key, (value, self.clock));
        evicted
    }
}

/// Install the renderer's head provider once: a model load inside
/// `sf_render::face_head::with_heads` asks it for every recipe mesh (no other load does,
/// FACE-02-36); a stem without a file costs one failed `stat` (cached).
pub fn install_head_provider() {
    static CACHE: OnceLock<Mutex<HeadCache>> = OnceLock::new();
    sf_render::face_head::set_loading(sf_render::face_head::HeadLoading::OnRequest);
    sf_render::face_head::set_provider(|stem: &str| {
        let cache = CACHE.get_or_init(|| Mutex::new(HeadCache::new()));
        let lock = || {
            cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        {
            let mut guard = lock();
            if let Some(found) = guard.find(stem) {
                return Some(found);
            }
            if guard.missing.contains(stem) {
                return None;
            }
        }
        // The file is read and converted without the lock (perf-r68): the scene build loads
        // its figure models on several threads, and each head read held the others' lookups
        // for its whole read. A head is a pure function of its file, so two threads that both
        // read one stem get equal heads; the first to finish is kept.
        let head = load_head(stem).map(Arc::new);
        let mut guard = lock();
        if let Some(found) = guard.find(stem) {
            return Some(found);
        }
        match &head {
            Some(h) => guard.insert(stem, h),
            None => drop(guard.missing.insert(stem.to_string())),
        }
        head
    });
}

/// The head provider's store: the [`HEAD_CACHE`] most recently used heads, and a weak handle on
/// every head it handed out (perf-r68, PERF-01-68). A headed model keeps its head
/// (`FaceHead::input`) for as long as the scene holds the model, so a head the LRU dropped may
/// still be in memory; the weak handle revives such a head. It keeps nothing alive itself, so
/// the memory bound stays the LRU plus what the scene holds. Since FACE-02-36 only the face
/// director's headed loads (dialogs, cutscenes, script requests) reach it; the scene build and
/// spawns no longer do.
struct HeadCache {
    heads: Lru<String, Arc<HeadInput>>,
    held: HashMap<String, std::sync::Weak<HeadInput>>,
    missing: BTreeSet<String>,
}

impl HeadCache {
    fn new() -> HeadCache {
        HeadCache {
            heads: Lru::new(HEAD_CACHE),
            held: HashMap::new(),
            missing: BTreeSet::new(),
        }
    }

    /// The cached head of `stem`, or the one a live model still holds (cached again).
    fn find(&mut self, stem: &str) -> Option<Arc<HeadInput>> {
        if let Some(found) = self.heads.get(stem) {
            return Some(found);
        }
        let revived = self.held.get(stem)?.upgrade()?;
        drop(self.heads.insert(stem.to_string(), revived.clone()));
        Some(revived)
    }

    fn insert(&mut self, stem: &str, head: &Arc<HeadInput>) {
        drop(self.heads.insert(stem.to_string(), head.clone()));
        self.held.retain(|_, weak| weak.strong_count() > 0);
        self.held.insert(stem.to_string(), Arc::downgrade(head));
    }
}

/// Read and convert one head asset (`None` when there is none or it is refused, with a line).
fn load_head(stem: &str) -> Option<HeadInput> {
    let path = std::path::PathBuf::from(format!("faces/heads/{stem}.glb"));
    let bytes = head_bytes(stem)?;
    let asset = match sf_face::head_asset::read_glb(&bytes) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("spellforce: face head {}: {e}", path.display());
            return None;
        }
    };
    if !asset.host.eq_ignore_ascii_case(stem) {
        eprintln!(
            "spellforce: face head {}: made for '{}', not '{stem}'",
            path.display(),
            asset.host
        );
        return None;
    }
    eprintln!(
        "spellforce: face head {}: {} vertices, {} shapes",
        path.display(),
        asset.vertex_count(),
        asset.shapes().len()
    );
    Some(head_input(asset))
}

/// Morph targets as entries per vertex (`n` of them).
fn morph_entries(targets: &[sf_face::head_asset::HeadTarget], n: usize) -> Vec<Vec<MorphEntry>> {
    let mut out: Vec<Vec<MorphEntry>> = vec![Vec::new(); n];
    for t in targets {
        for d in &t.deltas {
            if let Some(list) = out.get_mut(d.vertex as usize) {
                list.push(MorphEntry {
                    shape: t.shape as u32,
                    position: d.position,
                    normal: d.normal,
                });
            }
        }
    }
    out
}

/// The renderer's form of a head asset: morph targets as per-vertex entries indexed by
/// [`synth::SHAPES`].
fn head_input(asset: sf_face::head_asset::HeadAsset) -> HeadInput {
    use sf_face::head_asset::{Hide, PartKind};
    let kind = |p: PartKind| match p {
        PartKind::Skin => HeadPartKind::Skin,
        PartKind::Hair => HeadPartKind::Hair,
        PartKind::Eye => HeadPartKind::Eye,
        PartKind::Cornea => HeadPartKind::Cornea,
        PartKind::Teeth => HeadPartKind::Teeth,
        PartKind::Mouth => HeadPartKind::Mouth,
        PartKind::Lashes => HeadPartKind::Lashes,
        PartKind::Brows => HeadPartKind::Brows,
        PartKind::Lid => HeadPartKind::Lid,
    };
    let parts = asset
        .primitives
        .into_iter()
        .map(|p| {
            let morph = morph_entries(&p.targets, p.positions.len());
            HeadPartInput {
                kind: kind(p.part),
                vertices: p
                    .positions
                    .iter()
                    .zip(&p.normals)
                    .zip(&p.uvs)
                    .map(|((pos, n), uv)| sf_render::scene::Vertex {
                        position: *pos,
                        normal: *n,
                        uv: *uv,
                    })
                    .collect(),
                joints: p.joints,
                weights: p.weights,
                indices: p.indices,
                texture: p.base_colour,
                colour: p.colour_factor,
                morph,
            }
        })
        .collect();
    let column = |m: &[f32; 16]| {
        let mut out = [[0.0f32; 4]; 4];
        for (c, col) in out.iter_mut().enumerate() {
            for (r, v) in col.iter_mut().enumerate() {
                *v = m.get(c * 4 + r).copied().unwrap_or(0.0);
            }
        }
        sf_render::math::Mat4(out)
    };
    HeadInput {
        host: asset.host,
        joints: asset.joints,
        inverse_bind: asset.inverse_bind.iter().map(column).collect(),
        hide: match asset.hide {
            Hide::HeadWeight(w) => HeadHide::HeadWeight(w),
            Hide::Triangles {
                ranges,
                host_triangles,
            } => HeadHide::Triangles {
                ranges,
                host_triangles,
            },
        },
        parts,
        cut: asset.cut.map(|c| sf_render::face_head::cut::HeadCut {
            host_hash: c.host_hash,
            jaw: synth::shape_index("jawOpen").unwrap_or(0) as u32,
            skins: c
                .skins
                .into_iter()
                .map(|s| sf_render::face_head::cut::CutSkin {
                    submesh: s.submesh,
                    corners: s
                        .corners
                        .iter()
                        .map(|c| (c.triangle, c.weights()))
                        .collect(),
                    morph: morph_entries(&s.targets, s.corners.len()),
                    indices: s.indices,
                })
                .collect(),
        }),
        textures: asset
            .textures
            .into_iter()
            .map(|t| (t.width, t.height, t.rgba))
            .collect(),
        targets: N_SHAPES as u32,
    }
}

/// Bake the shapes of the first part of `model` that has a rig into one dense morph.
fn bake_head(library: &mut FaceLibrary, model: &sf_render::FigureModel) -> Option<Arc<FaceMorph>> {
    let stems: Vec<&str> = model.name.split('+').collect();
    for (stem, range) in stems.iter().zip(model.part_vertex_ranges()) {
        let Some(rig) = library.rig(stem) else {
            continue;
        };
        let vertices = model.mesh.vertices.get(range.clone())?;
        let positions: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
        let baked = BakedShapes::bake(&rig, &positions, None);
        let (mut lo, mut hi) = (u32::MAX, 0u32);
        for target in &baked.targets {
            for (v, _) in target {
                lo = lo.min(*v);
                hi = hi.max(*v);
            }
        }
        if lo > hi {
            continue;
        }
        let Some(face) = face_submesh_vertices(
            &model.mesh.indices,
            &model.mesh.submeshes,
            range.clone(),
            rig.face_submesh,
        ) else {
            continue;
        };
        let targets: Vec<Vec<(u32, [f32; 3])>> = baked
            .targets
            .iter()
            .map(|t| t.iter().map(|(v, d)| (v - lo, *d)).collect())
            .collect();
        let overlay = rig.overlays.as_ref().map(|o| FaceOverlay {
            mouth_centre: o.mouth_uv_centre,
            mouth_half_width: o.mouth_uv_half_width,
            mouth_down: o.mouth_uv_down,
            eye_left: o.eye_left_uv,
            eye_right: o.eye_right_uv,
            lid_colour: o.lid_colour,
            lip_colour: o.lip_colour,
        });
        return Some(Arc::new(FaceMorph::from_sparse(
            range.start as u32 + lo,
            hi - lo + 1,
            &targets,
            face,
            overlay,
        )));
    }
    None
}

/// Whether every mouth and jaw weight of a head pose is at rest.
fn mouth_at_rest(weights: &[f32]) -> bool {
    synth::SHAPES
        .iter()
        .zip(weights)
        .filter(|(n, _)| n.starts_with("mouth") || n.starts_with("jaw") || n.starts_with("tongue"))
        .all(|(_, w)| w.abs() < REST)
}

/// An empty track: the idle face (blinks and gaze, no speech).
fn silent_track() -> LipTrack {
    LipTrack {
        frame_rate: 50,
        analyzer_version: 3,
        source_hash: 0,
        channel_ids: Vec::new(),
        values: Vec::new(),
        segments: Vec::new(),
    }
}

/// `angle` wrapped into `-pi..pi`.
fn wrap(angle: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    (angle + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI
}

impl Game {
    /// A speech line starts: find its lip track and the figure that speaks it (the dialog's npc,
    /// the cutscene line's npc, the avatar, or the figure a scenario named). Called by the shell
    /// when it starts the clip.
    pub fn face_speak(&mut self, speaker: sf_ui::Speaker, tag: &str, female: bool) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let tag = tag.trim().to_ascii_lowercase();
        let paths: Vec<String> = match speaker {
            sf_ui::Speaker::Npc => vec![format!("sound/speech/{tag}.mp3")],
            sf_ui::Speaker::Hero => {
                let banks = if female {
                    ["female", "male"]
                } else {
                    ["male", "female"]
                };
                banks
                    .iter()
                    .map(|b| format!("sound/speech/{b}/{tag}.mp3"))
                    .collect()
            }
        };
        // A converted install serves the clip's `.opus` twin instead of the MP3 the base pack
        // leaves out (ASSETS-04-PACK-9, `prune.rs`): the lip track is keyed by the clip's bank
        // and tag, so the twin gives the same track the MP3 does.
        let candidates: Vec<String> = paths
            .iter()
            .flat_map(|p| [Some(p.clone()), sf_audio::cues::opus_twin(p)].into_iter())
            .flatten()
            .collect();
        // The converted clip lives in the game folder (`<gamedata>/audio/sound/...opus`, loose or
        // in `audio.ofpak`); the audio pack's entries carry the `audio/` folder name because it is
        // mounted prefix-stripped for the mixer, so the second probe is the same file by its entry
        // name.
        let folder = sf_face::library::face_sources(&sf_face::convert::gamedata_dir());
        let read_clip = |path: &str| {
            folder
                .read(path)
                .or_else(|| folder.read(&format!("audio/{path}")))
        };
        let who = match (self.face.speaker_override.take(), speaker) {
            (Some(slot), _) => Who::Slot(slot),
            (None, sf_ui::Speaker::Hero) => Who::Hero,
            (None, sf_ui::Speaker::Npc) => {
                let id = self
                    .ui
                    .as_ref()
                    .and_then(GameUi::dialog_npc_id)
                    .unwrap_or(self.face.cutscene_npc);
                if id == 0 {
                    Who::Hero
                } else {
                    Who::Npc(id)
                }
            }
        };
        let since = self.face_seconds();
        for path in &candidates {
            // The install's own tree first (the shipped MP3, exactly as before a folder was
            // converted), then the game folder's sources - `audio.ofpak` is one of them and the
            // install's `base.ofpak` (`art`) is not.
            let Some(bytes) = art.read(path).or_else(|| read_clip(path)) else {
                continue;
            };
            let Some((track, source)) = self.face.library().track(path, &bytes) else {
                continue;
            };
            if self.face.noted < 12 {
                self.face.noted += 1;
                eprintln!(
                    "spellforce: face: first line {path} ({:.1} s, {source:?}) for {who:?}",
                    track.seconds()
                );
            }
            self.face.line = Some(SpokenLine {
                track,
                curves: None,
                since,
                who,
            });
            return;
        }
        self.face.line = None;
    }

    /// A capture camera (iew of the scenario harness, renderer space) on a figure's face,
    /// distance in front of it along its heading, swung `turn` degrees round the head: slot or
    /// the avatar. For the review scenarios.
    pub fn face_view(&self, slot: Option<u16>, distance: f32, turn: f32) -> Option<[f32; 6]> {
        let slot = slot.unwrap_or(self.hero);
        let figure = self.figure(slot)?;
        let (x, y, ground) = self.drawn_at(slot, figure);
        let yaw = self.drawn_heading(slot, figure);
        let height = self
            .live
            .figures
            .iter()
            .find(|f| f.index == slot)
            .and_then(|f| f.model)
            .and_then(|m| self.live.models.get(m))
            .map_or(1.8, sf_render::FigureModel::height);
        let head = ground + height * 0.92;
        let (s, c) = (yaw + turn.to_radians()).sin_cos();
        Some([x + c * distance, head + 0.03, y + s * distance, x, head, y])
    }

    /// The first live figure of unit type `unit` (the review scenarios name Rohen by his unit).
    pub fn face_figure_of_unit(&self, unit: u16) -> Option<u16> {
        self.live
            .figures
            .iter()
            .map(|f| f.index)
            .find(|slot| self.figure(*slot).is_some_and(|f| f.unit_id == unit))
    }

    /// The options row, or a scenario's `setup facial`.
    pub fn set_face_eye(&mut self, view: Option<[f32; 6]>) {
        self.face.eye_override = view.map(|v| [v[0], v[1], v[2]]);
    }

    /// The figure a scenario looks at (its forced shapes go to it).
    pub fn set_face_focus(&mut self, slot: Option<u16>) {
        self.face.focus = slot;
    }

    pub fn face_focus(&self) -> Option<u16> {
        self.face.focus
    }

    /// Facial animation: 0 off, 1 basic, 2 full (see above).
    pub fn set_facial_mode(&mut self, mode: u8) {
        self.face.mode = mode.min(2);
    }

    /// A scenario holds the avatar's face at (mouth opening, lid closure), or lets it go.
    pub fn force_face(&mut self, held: Option<(f32, f32)>) {
        self.face.force = held;
    }

    /// A scenario holds a head asset's shapes by name (on the focused figure, else the avatar);
    /// an empty list lets them go. Unknown names are refused.
    pub fn force_face_shapes(&mut self, shapes: &[(String, f32)]) -> Result<(), String> {
        let mut out = Vec::with_capacity(shapes.len());
        for (name, w) in shapes {
            let i = synth::shape_index(name).ok_or_else(|| format!("no shape '{name}'"))?;
            out.push((i, w.clamp(0.0, 1.0)));
        }
        self.face.force_shapes = out;
        Ok(())
    }

    /// A scenario makes figure `slot` speak the next line the shell starts.
    pub fn face_say_next(&mut self, slot: u16) {
        self.face.speaker_override = Some(slot);
    }

    /// The speech stopped (a skipped line, the end of a cutscene).
    pub fn face_stop(&mut self) {
        self.face.line = None;
    }

    /// The figure slot of the speaker of the line.
    fn face_speaker_slot(&self) -> Option<u16> {
        match self.face.line.as_ref()?.who {
            Who::Hero => Some(self.hero),
            Who::Slot(slot) => Some(slot),
            Who::Npc(id) => sf_scriptapi::pump::npc_slots(&self.world).get(&id).copied(),
        }
    }

    /// The figure `slot` speaks to: the avatar for anyone else, the dialog's npc for the avatar.
    fn face_partner(&self, slot: u16) -> Option<u16> {
        if slot != self.hero {
            return Some(self.hero);
        }
        let id = self.ui.as_ref().and_then(GameUi::dialog_npc_id)?;
        sf_scriptapi::pump::npc_slots(&self.world).get(&id).copied()
    }

    /// Where `slot` looks: toward its partner when it has one in front of it (ours: the gaze
    /// target in the head's frame, yaw toward the figure's left).
    fn face_gaze(&self, slot: u16) -> Option<GazeTarget> {
        let partner = self.face_partner(slot).filter(|p| *p != slot)?;
        let me = self.figure(slot)?;
        let other = self.figure(partner)?;
        let (x, y, _) = self.drawn_at(slot, me);
        let (px, py, _) = self.drawn_at(partner, other);
        let yaw = self.drawn_heading(slot, me);
        let toward = (py - y).atan2(px - x);
        let rel = wrap(toward - yaw);
        (rel.abs() < 1.4).then_some(GazeTarget {
            yaw: rel.clamp(-synth::GAZE_MAX, synth::GAZE_MAX),
            pitch: 0.0,
        })
    }

    /// A head asset's weights for figure `slot` at wall second `now`.
    fn head_weights(&mut self, slot: u16, speaking: bool, now: f32) -> Vec<f32> {
        let forced =
            !self.face.force_shapes.is_empty() && self.face.focus.unwrap_or(self.hero) == slot;
        if forced {
            let mut w = vec![0.0f32; N_SHAPES];
            for (i, v) in &self.face.force_shapes {
                if let Some(slot) = w.get_mut(*i) {
                    *slot = *v;
                }
            }
            return w;
        }
        let gaze = self.face_gaze(slot);
        let seed = u32::from(slot);
        if self.face.pose_library().is_none() {
            return vec![0.0; N_SHAPES];
        }
        let face = &mut self.face;
        let Some(lib) = face.poses.as_ref() else {
            return vec![0.0; N_SHAPES];
        };
        let pose = match (speaking, face.line.as_mut()) {
            (true, Some(line)) => {
                let t = now - line.since;
                let track = &line.track;
                let curves = line.curves.get_or_insert_with(|| Curves::build(lib, track));
                synth::face_at(curves, t, seed, gaze)
            }
            _ => {
                let idle = face
                    .idle
                    .get_or_insert_with(|| Curves::build(lib, &silent_track()));
                synth::face_at(idle, now, seed, gaze)
            }
        };
        let mut weights: Vec<f32> = pose
            .weights
            .as_slice()
            .iter()
            .map(|w| w * face.strength)
            .collect();
        soften_jaw(&mut weights);
        weights
    }

    /// This frame's face commands: the speaker's pose and the blinks of the figures near the eye;
    /// the shipped face is put back where a command ran last frame and none runs now.
    pub(super) fn face_updates(&mut self) -> Vec<MeshUpdate> {
        let now = self.face_seconds();
        if self.face.line.is_some() && !self.face.speaking(now) {
            self.face.line = None;
        }
        let full = self.face.mode >= 2 && !sf_render::classic::classic().light;
        self.face.bust_weights.clear();
        self.face.live.basic_mouth.clear();
        self.face.live.head_rest.clear();
        let mut wanted: BTreeMap<usize, (FaceDraw, u16)> = BTreeMap::new();
        let mut heads_now: BTreeSet<usize> = BTreeSet::new();
        if self.face.mode > 0 && self.face.strength > 0.0 {
            let speaker = self.face_speaker_slot();
            let mut eye = self.view.eye;
            if let Some(e) = self.face.eye_override {
                eye.x = e[0];
                eye.y = e[1];
                eye.z = e[2];
            }
            let mut near: Vec<(f32, usize)> = Vec::new();
            for (i, fig) in self.live.figures.iter().enumerate() {
                let Some(f) = self.figure(fig.index) else {
                    continue;
                };
                if fig.model.is_none() || f.has_flag(sf_game::figure::figure_flags::DEAD) {
                    continue;
                }
                let is_speaker = Some(fig.index) == speaker;
                let (x, y, z) = self.drawn_at(fig.index, f);
                let d =
                    ((x - eye.x).powi(2) + (z + 1.6 - eye.y).powi(2) + (y - eye.z).powi(2)).sqrt();
                // A figure on its modelled head keeps its posed face for the whole dialog or
                // cutscene, whatever the camera's distance (the cuts of a cutscene run from
                // close to far shots): the head swaps in at the beginning and out at the end,
                // nothing in between (FACE-02-36). Its key is negative like the speaker's.
                let held = self
                    .face
                    .live
                    .swaps
                    .get(&fig.index)
                    .is_some_and(|s| s.shown);
                if is_speaker || held || d < FADE_END {
                    near.push((if is_speaker || held { -1.0 } else { d }, i));
                }
            }
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            let in_session =
                self.in_cutscene() || self.ui.as_ref().is_some_and(|u| u.dialog_open());
            for (slot, swap) in &self.face.live.swaps {
                if !swap.shown || !in_session {
                    continue;
                }
                let at = self.live.figures.iter().position(|f| f.index == *slot);
                // Not in the scene this frame (a hand-over rebuilding it), gone or dead: nothing
                // to pose.
                let alive = self
                    .figure(*slot)
                    .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD));
                if at.is_none() || !alive {
                    continue;
                }
                match near.iter().position(|(_, i)| Some(*i) == at) {
                    None => {
                        self.face.live.bare_far += 1;
                        if self.face.live.bare_first.is_empty() {
                            self.face.live.bare_first = format!(
                                "slot {slot} at {at:?} cut {} dlg {} speaker {:?} nfig {}",
                                self.in_cutscene(),
                                self.ui.as_ref().is_some_and(|u| u.dialog_open()),
                                self.face_speaker_slot(),
                                near.len()
                            );
                        }
                    }
                    Some(rank) if rank >= MAX_FACES => self.face.live.bare_cap += 1,
                    Some(_) => {
                        let nohead = at
                            .and_then(|i| self.live.figures.get(i))
                            .and_then(|f| f.model)
                            .and_then(|m| self.live.models.get(m))
                            .is_none_or(|m| m.face_head().is_none());
                        if nohead {
                            self.face.live.bare_nohead += 1;
                        }
                    }
                }
            }
            for (key, i) in near.into_iter().take(MAX_FACES) {
                let Some(fig) = self.live.figures.get(i) else {
                    continue;
                };
                let (Some(model_index), mesh, slot) = (fig.model, fig.mesh, fig.index) else {
                    continue;
                };
                let Some(model) = self.live.models.get(model_index) else {
                    continue;
                };
                let head = model.face_head().cloned();
                let distance = if key < 0.0 {
                    // The speaker's distance is measured like the others'.
                    self.world
                        .figure(slot)
                        .map(|f| {
                            let (x, y, z) = self.drawn_at(slot, f);
                            ((x - eye.x).powi(2) + (z + 1.6 - eye.y).powi(2) + (y - eye.z).powi(2))
                                .sqrt()
                        })
                        .unwrap_or(0.0)
                } else {
                    key
                };
                let is_speaker = Some(slot) == speaker;
                // FACE-02-36: only a figure the director swapped onto its headed model has a
                // head here (a dialog, a cutscene, a script's request), and it shows it at any
                // distance; the swaps themselves wait for the mouth to rest
                // (`Game::face_heads_step`). The old distance switch (8 m / 10 m) is gone.
                if let (true, Some(head)) = (full, head.as_ref()) {
                    let weights = self.head_weights(slot, is_speaker, now);
                    let forced = !self.face.force_shapes.is_empty()
                        && self.face.focus.unwrap_or(self.hero) == slot;
                    if is_speaker || forced {
                        self.face.bust_weights.insert(slot, weights.clone());
                    }
                    self.face
                        .live
                        .head_rest
                        .insert(slot, mouth_at_rest(&weights));
                    {
                        let jaw = synth::shape_index("jawOpen")
                            .and_then(|k| weights.get(k))
                            .copied()
                            .unwrap_or(0.0);
                        if is_speaker {
                            self.face.last_open = (jaw, jaw);
                        }
                        heads_now.insert(mesh);
                        wanted.insert(
                            mesh,
                            (
                                FaceDraw {
                                    morph: head.morph.clone(),
                                    weights,
                                    mouth_open: jaw,
                                    blink: [0.0; 2],
                                },
                                slot,
                            ),
                        );
                        continue;
                    }
                }
                let Some(model) = self.live.models.get(model_index) else {
                    continue;
                };
                let Some(morph) = self.face.morph_for(model_index, model) else {
                    continue;
                };
                let strength = self.face.strength * distance_fade(distance);
                if strength <= 0.0 {
                    continue;
                }
                let track = self
                    .face
                    .line
                    .as_ref()
                    .filter(|_| is_speaker)
                    .map(|l| (&l.track, l.since));
                let mut pose = sf_face::blend::pose(track, now, u32::from(slot), strength);
                if let (Some((open, blink)), true) = (self.face.force, slot == self.hero) {
                    pose.shapes = [open, 0.0, 0.0, 0.0, 0.0, 0.0];
                    pose.mouth_open = open;
                    pose.blink = [blink, blink];
                }
                if track.is_some() {
                    self.face.last_open = (pose.mouth_open, pose.shapes[0]);
                }
                self.face
                    .live
                    .basic_mouth
                    .insert(slot, pose.mouth_open.max(pose.shapes[0]));
                let draw = FaceDraw {
                    morph,
                    weights: pose.shapes.to_vec(),
                    mouth_open: pose.mouth_open,
                    blink: pose.blink,
                };
                if draw.is_active() {
                    wanted.insert(mesh, (draw, slot));
                }
            }
        }
        let mut out = Vec::with_capacity(wanted.len() + 1);
        for stale in self
            .face
            .active
            .iter()
            .filter(|m| !wanted.contains_key(m))
            .copied()
            .collect::<Vec<_>>()
        {
            out.push(MeshUpdate::face(stale, FaceUpdate::Clear));
        }
        let mut now_active = BTreeSet::new();
        for (mesh, (draw, slot)) in wanted {
            // A figure whose pose was not re-sent since its face started (or changed between
            // the head asset and the procedural face) is posed again, so the renderer holds a
            // pose to skin the morph into.
            let swapped = heads_now.contains(&mesh) != self.face.heads.contains(&mesh);
            if !self.face.active.contains(&mesh) || swapped {
                if let Some(state) = self.poses.get_mut(&slot) {
                    state.uploaded = None;
                }
            }
            now_active.insert(mesh);
            out.push(MeshUpdate::face(mesh, FaceUpdate::Set(draw)));
        }
        self.face.sent += out.len() as u64;
        self.face.active = now_active;
        self.face.heads = heads_now;
        out
    }

    /// What the face director is doing, for the scenario probes.
    pub fn face_probe(&self) -> serde_json::Value {
        let now = self.face_seconds();
        serde_json::json!({
            "mode": self.face.mode,
            "enabled": self.face.mode > 0,
            "speaking": self.face.speaking(now),
            "faces": self.face.active.len(),
            "head_assets": self.face.heads.len(),
            "speaker": self.face_speaker_slot(),
            "open": self.face.last_open.0,
            "jaw": self.face.last_open.1,
            "line_who": self.face.line.as_ref().map(|l| format!("{:?}", l.who)),
            "line_t": self.face.line.as_ref().map(|l| now - l.since),
            "sent": self.face.sent,
            "heads": self.face.morphs.len(),
            "forced_shapes": self.face.force_shapes.len(),
            "live": self.face_heads_probe(),
        })
    }
}

/// The key a headed model loaded ahead by dressing is kept under (the scene's own model key:
/// the recipe and the size in percent).
fn dress_key(recipe: &sf_render::Recipe, scale: f32) -> (sf_render::Recipe, u16) {
    (recipe.clone(), (scale * 100.0).round() as u16)
}

/// The figures that want their modelled head (FACE-02-36): a dialog's npc and the avatar; in a
/// cutscene the avatar and every figure that spoke one of its lines; the figures scripts and
/// scenarios asked for. Nothing unless facial animation is full.
fn wanted_figures(
    full: bool,
    hero: u16,
    dialog_npc: Option<u16>,
    cutscene_speakers: Option<&BTreeSet<u16>>,
    asked: impl IntoIterator<Item = u16>,
) -> BTreeSet<u16> {
    let mut wanted = BTreeSet::new();
    if !full {
        return wanted;
    }
    if let Some(npc) = dialog_npc {
        wanted.insert(npc);
        wanted.insert(hero);
    }
    if let Some(speakers) = cutscene_speakers {
        wanted.insert(hero);
        wanted.extend(speakers.iter().copied());
    }
    wanted.extend(asked);
    wanted
}

impl Game {
    /// A scenario asks for (or releases) the modelled head of figure `slot`, like a script's
    /// `SFSF.Face.ModelledHead` does by npc id (FACE-02-36).
    pub fn face_want_head(&mut self, slot: u16, on: bool) {
        if on {
            self.face.live.wanted_slots.insert(slot);
        } else {
            self.face.live.wanted_slots.remove(&slot);
        }
    }

    /// The figures that want their modelled head this frame (see [`wanted_figures`]); takes the
    /// scripts' requests and follows the cutscene's speakers.
    fn face_wanted(&mut self) -> BTreeSet<u16> {
        // The screen's cutscene, or the scripts' own flag (the same thing, without a UI).
        let in_cutscene =
            self.in_cutscene() || self.script.as_ref().is_some_and(|s| s.cutscene().active());
        let mut unborn: Vec<u16> = Vec::new();
        if let Some(script) = self.script.as_mut() {
            for (npc, on) in script.take_face_head_requests() {
                if on {
                    self.face.live.script.insert(npc);
                } else {
                    self.face.live.script.remove(&npc);
                }
            }
            if in_cutscene {
                let speaker = script.cutscene().line.as_ref().and_then(|l| l.slot);
                self.face.live.cutscene.extend(speaker);
                // Every speaker of the cutscene's script, read when it began: their heads load
                // ahead, not at their first line (a figure the cutscene spawns later is found
                // once it stands in the world).
                let ahead = &script.cutscene().speakers;
                if ahead.iter().any(|n| *n != 0) {
                    let slots = sf_scriptapi::pump::npc_slots(&self.world);
                    self.face
                        .live
                        .cutscene
                        .extend(ahead.iter().filter_map(|n| slots.get(n)));
                    // A speaker a spawn brings in later: its head loads by its unit's dressing.
                    unborn = script
                        .cutscene()
                        .speaker_units
                        .iter()
                        .filter(|(npc, _)| !slots.contains_key(npc))
                        .map(|(_, unit)| *unit)
                        .collect();
                }
            }
        }
        if !in_cutscene {
            self.face.live.cutscene.clear();
            self.face.live.ahead.clear();
        }
        if self.face.full() {
            for unit in unborn {
                self.face_load_ahead(unit);
            }
        }
        self.face_note_first_lines(in_cutscene);
        let mut asked: Vec<u16> = self.face.live.wanted_slots.iter().copied().collect();
        if !self.face.live.script.is_empty() {
            let slots = sf_scriptapi::pump::npc_slots(&self.world);
            asked.extend(self.face.live.script.iter().filter_map(|n| slots.get(n)));
        }
        wanted_figures(
            self.face.full(),
            self.hero,
            self.ui.as_ref().and_then(GameUi::dialog_npc),
            in_cutscene.then_some(&self.face.live.cutscene),
            asked,
        )
    }

    /// Note, at each speaker's first line of a cutscene, whether it was on its headed model then
    /// (the probe's `first_lines`: the heads loaded ahead from the cutscene's script).
    fn face_note_first_lines(&mut self, in_cutscene: bool) {
        if in_cutscene && !self.face.live.was_cutscene {
            self.face.live.first_lines.clear();
            if let Some(c) = self.script.as_ref().map(ScriptApi::cutscene) {
                eprintln!(
                    "spellforce: face: cutscene speakers {:?}, spawned later {:?}",
                    c.speakers, c.speaker_units
                );
            }
        }
        self.face.live.was_cutscene = in_cutscene;
        if !in_cutscene {
            return;
        }
        let Some(line) = self.script.as_ref().and_then(|s| s.cutscene().line.clone()) else {
            return;
        };
        if self.face.live.last_line == Some((line.tick, line.npc)) {
            return;
        }
        self.face.live.last_line = Some((line.tick, line.npc));
        let slot = if line.npc == 0 {
            Some(self.hero)
        } else {
            line.slot
        };
        let Some(slot) = slot else {
            return;
        };
        if self.face.live.first_lines.iter().any(|(s, ..)| *s == slot) {
            return;
        }
        let plain = self
            .face
            .live
            .swaps
            .get(&slot)
            .map(|s| s.plain_model)
            .or_else(|| {
                self.live
                    .figures
                    .iter()
                    .find(|f| f.index == slot)
                    .and_then(|f| f.model)
            });
        let has_file = plain.is_some_and(|m| self.face_model_has_file(m));
        let on_head = self.face.live.swaps.get(&slot).is_some_and(|s| s.shown);
        self.face.live.first_lines.push((slot, has_file, on_head));
    }

    /// Whether plain model `index` has a head file for one of its meshes (asked once).
    fn face_model_has_file(&mut self, index: usize) -> bool {
        if let Some(found) = self.face.live.has_file.get(&index) {
            return *found;
        }
        let found = self
            .live
            .models
            .get(index)
            .is_some_and(|m| m.name.split('+').any(head_exists));
        self.face.live.has_file.insert(index, found);
        found
    }

    /// Load the headed copy of figure `slot`'s model (plain model `plain`) on its own thread:
    /// the same dressing and size the scene gave the figure, loaded inside
    /// `face_head::with_heads`.
    fn face_start_load(&mut self, slot: u16, plain: usize) {
        let dressed = self
            .world
            .figure(slot)
            .and_then(|f| self.face_dress(f, Some(slot)));
        let Some((recipe, scale)) = dressed else {
            self.face.live.models.insert(plain, Headed::None);
            return;
        };
        // A spawned cutscene speaker whose head was loaded ahead by its dressing: hand it over.
        if let Some(ahead) = self.face.live.ahead.remove(&dress_key(&recipe, scale)) {
            self.face.live.models.insert(plain, ahead);
            return;
        }
        let entry = self.face_spawn_load(recipe, scale);
        self.face.live.models.insert(plain, entry);
    }

    /// The dressing (recipe and size) the scene gives `figure` (`slot`: its place, for a rune
    /// hero's own look; `None` for a figure not in the world yet, dressed as the spawn will).
    fn face_dress(
        &self,
        figure: &sf_game::Figure,
        slot: Option<u16>,
    ) -> Option<(sf_render::Recipe, f32)> {
        let (art, avatar) = self.figure_art.as_ref()?;
        let record = slot.and_then(|s| self.world.hero_record_of(s));
        let look = if record.is_some() {
            super::figures::hero_look(figure, record)
        } else {
            *avatar
        };
        let recipe = art.dress_colour(figure, look, self.world.body_colour(figure.owner))?;
        let scale = sf_render::live::record_scale(figure.scale)
            .unwrap_or_else(|| art.unit_scale(figure.unit_id));
        Some((recipe, scale))
    }

    /// Load the headed model of a cutscene speaker the scripts spawn later (FACE-02-36), by the
    /// dressing its unit gives it, when one of its meshes has a head file: kept by dressing until
    /// the figure appears ([`Game::face_start_load`] takes it then).
    fn face_load_ahead(&mut self, unit: u16) {
        let Some(table) = self.world.units.as_ref() else {
            return;
        };
        let Some(figure) = table.build_figure(unit, sf_game::Cell::new(0, 0), 0, 0) else {
            return;
        };
        let Some((recipe, scale)) = self.face_dress(&figure, None) else {
            return;
        };
        let key = dress_key(&recipe, scale);
        if self.face.live.ahead.contains_key(&key) {
            return;
        }
        if !recipe.meshes.iter().any(|stem| head_exists(stem)) {
            // Asked once: no head for this dressing.
            self.face.live.ahead.insert(key, Headed::None);
            return;
        }
        let entry = self.face_spawn_load(recipe, scale);
        self.face.live.ahead.insert(key, entry);
    }

    /// Start the headed load of dressing `recipe` at size `scale` on its own thread.
    fn face_spawn_load(&mut self, recipe: sf_render::Recipe, scale: f32) -> Headed {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return Headed::None;
        };
        let art = art.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("face-head".to_string())
            .spawn(move || {
                let model = sf_render::face_head::with_heads(|| {
                    sf_render::FigureModel::load(&art, &recipe).ok()
                })
                .filter(|m| m.face_head().is_some())
                .map(|m| m.with_scale(scale));
                // The head's texture levels are made here too, so the window only writes them.
                if let Some(m) = model.as_ref() {
                    sf_render::face_head::stage_textures(m);
                }
                let _ = send.send(model);
            });
        self.face.live.loads += 1;
        match spawned {
            Ok(_) => Headed::Loading(receive, std::time::Instant::now()),
            Err(_) => Headed::None,
        }
    }

    /// The seconds the faces' idle life (blinks, gaze, a line's visemes) runs on: the game's own
    /// run time, and under a scenario's fixed clock the sim's - the wall time made two runs
    /// blink in different frames (nondet28).
    fn face_seconds(&self) -> f32 {
        if sf_render::frame_tick_budget() > 0 {
            self.sim_tick() as f32 * 0.1
        } else {
            self.started.elapsed().as_secs_f32()
        }
    }

    /// Adopt the headed models whose load finished.
    fn face_collect_loads(&mut self) {
        let mut done = Vec::new();
        for (plain, headed) in &self.face.live.models {
            if let Headed::Loading(receive, since) = headed {
                // A scenario's fixed clock waits for the load: which frame (tick) a head came
                // in at was the thread's wall time, and everything built on the head from
                // then on (hair, cloth) followed it (nondet28).
                let got = if sf_render::frame_tick_budget() > 0 {
                    receive
                        .recv()
                        .map_err(|_| std::sync::mpsc::TryRecvError::Disconnected)
                } else {
                    receive.try_recv()
                };
                match got {
                    Ok(model) => done.push((*plain, model, since.elapsed())),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        done.push((*plain, None, since.elapsed()))
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        }
        for (plain, model, took) in done {
            let ms = took.as_secs_f64() * 1000.0;
            let entry = match model {
                Some(model) => {
                    let name = model.name.clone();
                    // A scene mesh of the plain model: the headed one reuses its materials and
                    // textures, so only the head's join the scene.
                    let plain_mesh = self
                        .live
                        .figures
                        .iter()
                        .find(|f| f.model == Some(plain))
                        .map(|f| (plain, f.mesh));
                    let (model, template) =
                        sf_render::face_head::adopt_model(&mut self.live, model, plain_mesh);
                    self.face.live.loaded += 1;
                    self.face.live.load_ms = self.face.live.load_ms.max(ms);
                    eprintln!(
                        "spellforce: face: headed model {name} loaded off-thread in {ms:.0} ms"
                    );
                    Headed::Ready { model, template }
                }
                None => Headed::None,
            };
            self.face.live.models.insert(plain, entry);
        }
    }

    /// The live loading of modelled heads, once per frame before the poses (FACE-02-36): the
    /// wanted figures' headed models load off the game thread and join the scene as growth; a
    /// figure shows its headed drawing once the window holds it and its mouth rests, and goes
    /// back to its own when no longer wanted, again with the mouth at rest. A headed drawing
    /// no figure shows is kept for the next talk.
    pub(super) fn face_heads_step(&mut self) {
        let wanted = self.face_wanted();
        let in_session = self.in_cutscene()
            || self.ui.as_ref().is_some_and(|u| u.dialog_open())
            || self.script.as_ref().is_some_and(|s| s.cutscene().active());
        self.face_collect_loads();
        for &slot in &wanted {
            if self.live.has_pending_figure(slot) || self.face.live.swaps.contains_key(&slot) {
                continue;
            }
            let Some(at) = self.live.figures.iter().position(|f| f.index == slot) else {
                continue;
            };
            let Some(plain) = self.live.figures.get(at).and_then(|f| f.model) else {
                continue;
            };
            if !self.face_model_has_file(plain) {
                continue;
            }
            let (model, template) = match self.face.live.models.get(&plain) {
                None => {
                    self.face_start_load(slot, plain);
                    continue;
                }
                Some(Headed::Ready { model, template }) => (*model, *template),
                Some(_) => continue,
            };
            let spare = self.face.live.spare.get_mut(&plain).and_then(Vec::pop);
            let headed = match spare {
                Some(d) => d,
                None => {
                    let Some(d) =
                        sf_render::face_head::add_drawing(&mut self.live, model, template)
                    else {
                        continue;
                    };
                    self.scene_changed = Some(self.sim_tick());
                    d
                }
            };
            let Some(own) = sf_render::face_head::Drawing::of(&self.live, at) else {
                continue;
            };
            self.face.live.swaps.insert(
                slot,
                Swap {
                    plain_model: plain,
                    plain: own,
                    headed,
                    shown: false,
                    handed_frames: None,
                },
            );
        }
        let slots: Vec<u16> = self.face.live.swaps.keys().copied().collect();
        for slot in slots {
            if self.live.has_pending_figure(slot) {
                continue;
            }
            let at = self.live.figures.iter().position(|f| f.index == slot);
            let want = wanted.contains(&slot);
            let basic_rest = self
                .face
                .live
                .basic_mouth
                .get(&slot)
                .is_none_or(|m| *m < REST);
            let head_rest = self.face.live.head_rest.get(&slot).copied().unwrap_or(true);
            // The window holds the headed drawing, its head textures written, once the hand-over
            // that carried its mesh is done (`scene_extended`); no window: nothing to wait for.
            let resident = self.face.live.resident_meshes;
            let covered = |mesh: usize| self.handed.is_none() || resident.is_some_and(|n| n > mesh);
            let Some(swap) = self.face.live.swaps.get_mut(&slot) else {
                continue;
            };
            if covered(swap.headed.mesh) {
                swap.handed_frames = Some(swap.handed_frames.map_or(0, |n| n.saturating_add(1)));
            }
            let Some(at) = at else {
                // The figure left the scene: its headed drawing waits for the next talk.
                if let Some(s) = self.face.live.swaps.remove(&slot) {
                    self.face
                        .live
                        .spare
                        .entry(s.plain_model)
                        .or_default()
                        .push(s.headed);
                }
                continue;
            };
            if want && !swap.shown {
                let ready = swap.handed_frames.is_some_and(|n| n >= HANDED_FRAMES);
                if ready && basic_rest {
                    let headed = swap.headed;
                    swap.shown = true;
                    sf_render::face_head::show(&mut self.live, at, headed);
                    self.face.live.shown += 1;
                    eprintln!("spellforce: face: figure {slot} shows its modelled head");
                    if let Some(state) = self.poses.get_mut(&slot) {
                        state.uploaded = None;
                    }
                }
            } else if !want && (!swap.shown || head_rest) {
                let shown = swap.shown;
                let own = swap.plain;
                if shown {
                    sf_render::face_head::show(&mut self.live, at, own);
                    self.face.live.released += 1;
                    if in_session {
                        self.face.live.session_releases += 1;
                    }
                    if let Some(state) = self.poses.get_mut(&slot) {
                        state.uploaded = None;
                    }
                }
                if let Some(s) = self.face.live.swaps.remove(&slot) {
                    self.face
                        .live
                        .spare
                        .entry(s.plain_model)
                        .or_default()
                        .push(s.headed);
                }
            }
        }
        self.face.live.wanted = wanted;
    }

    /// The window finished a hand-over (its meshes and every texture, the face heads' filled over
    /// the frames before): the headed drawings it carried may be shown.
    pub(super) fn face_scene_resident(&mut self) {
        self.face.live.resident_meshes = self.handed.as_ref().map(|h| h.shapes.len());
    }

    /// Figure `slot` is about to leave the scene (a redraw, a taken-over slot): it goes back to
    /// its own drawing at once, so the scene retires the drawing it was built with.
    pub(super) fn face_head_release_now(&mut self, slot: u16) {
        let Some(swap) = self.face.live.swaps.remove(&slot) else {
            return;
        };
        if swap.shown {
            if let Some(at) = self.live.figures.iter().position(|f| f.index == slot) {
                sf_render::face_head::show(&mut self.live, at, swap.plain);
            }
            self.face.live.released += 1;
        }
        self.face
            .live
            .spare
            .entry(swap.plain_model)
            .or_default()
            .push(swap.headed);
    }

    /// The live loading's state for the probes.
    fn face_heads_probe(&self) -> serde_json::Value {
        let l = &self.face.live;
        let shown: Vec<u16> = l
            .swaps
            .iter()
            .filter(|(_, s)| s.shown)
            .map(|(slot, _)| *slot)
            .collect();
        serde_json::json!({
            "wanted": l.wanted.iter().collect::<Vec<_>>(),
            "loading": l.loading(),
            "loads": l.loads,
            "loaded": l.loaded,
            "shown": shown,
            "shown_count": shown.len(),
            "swaps_in": l.shown,
            "swaps_out": l.released,
            "session_releases": l.session_releases,
            "bare_far": l.bare_far,
            "bare_cap": l.bare_cap,
            "bare_nohead": l.bare_nohead,
            "bare_first": l.bare_first,
            "spare": l.spare.values().map(Vec::len).sum::<usize>(),
            "load_ms_max": l.load_ms,
            "first_lines": l.first_lines,
            // The speakers after the cutscene's first whose model has a head: how many began
            // their first line on it, and how many did not.
            "later_first_lines_on_head": l.first_lines.iter().skip(1).filter(|f| f.1 && f.2).count(),
            "later_first_lines_off_head": l.first_lines.iter().skip(1).filter(|f| f.1 && !f.2).count(),
            "models_with_head": self
                .live
                .models
                .iter()
                .filter(|m| m.face_head().is_some())
                .count(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_head_cache_keeps_the_16_most_recently_used() {
        let mut lru: Lru<u32, Arc<u32>> = Lru::new(HEAD_CACHE);
        for k in 0..16 {
            assert!(lru.insert(k, Arc::new(k)).is_none());
        }
        // Head 0 is used again: head 1 is now the oldest and goes first.
        assert_eq!(lru.get(&0).as_deref(), Some(&0));
        let gone = lru.insert(16, Arc::new(16)).unwrap();
        assert_eq!(gone.0, 1);
        assert_eq!(lru.len(), 16);
        assert!(lru.get(&1).is_none());
        // The evicted head is released when nobody else holds it (the renderer's buffers
        // follow its last reference).
        assert_eq!(Arc::strong_count(&gone.1), 1);
        // Refreshing an entry evicts nothing.
        assert!(lru.insert(0, Arc::new(0)).is_none());
        assert_eq!(lru.len(), 16);
    }

    #[test]
    fn a_head_the_cache_dropped_comes_back_while_a_model_holds_it() {
        let head = |stem: &str| {
            Arc::new(HeadInput {
                host: stem.to_string(),
                joints: Vec::new(),
                inverse_bind: Vec::new(),
                hide: HeadHide::HeadWeight(0.5),
                cut: None,
                parts: Vec::new(),
                textures: Vec::new(),
                targets: 0,
            })
        };
        let mut cache = HeadCache::new();
        // A model keeps head 0; head 1 is held by nobody but the cache.
        let kept = head("s0");
        cache.insert("s0", &kept);
        cache.insert("s1", &head("s1"));
        for k in 2..=HEAD_CACHE + 1 {
            let name = format!("s{k}");
            cache.insert(&name, &head(&name));
        }
        assert!(cache.heads.get("s0").is_none() && cache.heads.get("s1").is_none());
        // The held head comes back as the very same head, and is cached again.
        let back = cache.find("s0").unwrap();
        assert!(Arc::ptr_eq(&back, &kept));
        assert!(cache.heads.get("s0").is_some());
        // The released one is gone: it is read from its file again.
        assert!(cache.find("s1").is_none());
        assert_eq!(cache.heads.len(), HEAD_CACHE);
    }

    #[test]
    fn the_fade_is_full_near_and_gone_far() {
        assert_eq!(distance_fade(0.0), 1.0);
        assert_eq!(distance_fade(FADE_FULL), 1.0);
        assert_eq!(distance_fade(FADE_END), 0.0);
        assert_eq!(distance_fade(100.0), 0.0);
        let mid = distance_fade((FADE_FULL + FADE_END) / 2.0);
        assert!((mid - 0.5).abs() < 1e-6);
        assert!(distance_fade(15.0) > distance_fade(20.0));
    }

    #[test]
    fn a_head_asset_becomes_the_renderers_input() {
        let asset = sf_face::head_asset::synthetic();
        let input = head_input(asset);
        assert_eq!(input.parts.len(), 2);
        assert_eq!(input.targets as usize, N_SHAPES);
        let jaw = synth::shape_index("jawOpen").unwrap_or(0) as u32;
        assert_eq!(input.parts[0].morph[0][0].shape, jaw);
        assert_eq!(input.inverse_bind[0], sf_render::math::Mat4::IDENTITY);
        assert_eq!(input.hide, HeadHide::HeadWeight(0.5));
    }

    /// FACE-02-20 on a real host (corpus + a head asset in `OPENFORCE_FACE_HEADS`): the model's
    /// own poses keep the shipped face, `pose_face` shows the head, hides the covered host
    /// triangles and moves the jaw; every other vertex is the plain pose's.
    #[test]
    fn a_real_host_shows_its_head_only_in_the_face_pose() {
        let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty());
        let stem_env = std::env::var("OPENFORCE_FACE_TEST_STEM").ok();
        let stem = stem_env.as_deref().unwrap_or("figure_boss_rohen");
        let (Some(install), true) = (install, head_exists(stem)) else {
            eprintln!("skipped: no install or no head asset for {stem}");
            return;
        };
        let install = std::path::PathBuf::from(install);
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            eprintln!("skipped: no GameData.cff");
            return;
        };
        let art = sf_render::Art::open(&install, &db).unwrap();
        install_head_provider();
        // The head's hide list belongs to the refined (HD) host mesh the game draws.
        sf_render::hd_models::set_hd_models(true);
        let recipe = sf_render::Recipe {
            meshes: vec![stem.to_string()],
            animset: String::new(),
            attachments: Vec::new(),
            carry: Vec::new(),
            grip: sf_render::Grip::default(),
            body_scale: 100,
            select_size: 120, // `default` in the library's ShadowSize table
            additional_skins: false,
        };
        // FACE-02-36: the game's loads attach no head; the face director's headed load does.
        let plain = sf_render::FigureModel::load(&art, &recipe).unwrap();
        assert!(plain.face_head().is_none(), "no head at model load");
        let model =
            sf_render::face_head::with_heads(|| sf_render::FigureModel::load(&art, &recipe))
                .unwrap();
        let head = model.face_head().expect("the head attaches").clone();
        let (first, end) = (
            head.first_vertex as usize,
            (head.first_vertex + head.vertex_count) as usize,
        );
        let hidden = head.hidden.start as usize..head.hidden.end as usize;
        let plain = model.pose(None, 0.0, 0.0);
        let rest = model.pose_face(None, 0.0, 0.0, &vec![0.0; N_SHAPES]);
        let mut jaw = vec![0.0; N_SHAPES];
        jaw[synth::shape_index("jawOpen").unwrap()] = 1.0;
        let open = model.pose_face(None, 0.0, 0.0, &jaw);
        assert!(plain[first..end].iter().all(|v| v.position == [0.0; 3]));
        assert!(plain[hidden.clone()].iter().all(|v| v.position != [0.0; 3]));
        assert!(rest[hidden.clone()].iter().all(|v| v.position == [0.0; 3]));
        assert!(rest[first..end].iter().any(|v| v.position != [0.0; 3]));
        for (i, (a, b)) in plain.iter().zip(&rest).enumerate() {
            if !(first..end).contains(&i) && !hidden.contains(&i) {
                assert_eq!(a.position, b.position, "vertex {i}");
            }
        }
        let moved = rest[first..end]
            .iter()
            .zip(&open[first..end])
            .filter(|(a, b)| a.position != b.position)
            .count();
        assert!(moved > 100, "jawOpen moves {moved} head vertices");
        // The head's textures come from the asset, not a file.
        let textures = model.reload_textures(&art);
        let named = model
            .texture_files
            .iter()
            .zip(&textures)
            .filter(|(n, _)| n.starts_with(sf_render::face_head::TEXTURE_PREFIX));
        assert!(named.clone().count() > 0);
        assert!(named.into_iter().all(|(_, t)| t.is_some()));
        // The dialog bust with the head (FACE-02-20): its picture differs from the shipped one,
        // and what one costs once the textures are decoded.
        let idle = sf_render::figure_anim::ClipKind::Idle;
        let shipped = sf_ui::Bust::from_pose_art(&model, &art, Some(idle), 0.0, 1.57);
        let mut faced = shipped.clone();
        faced.set_face(Some(jaw.clone()), true);
        let faced = faced.reposed(&model, idle, 0.0, 1.57);
        let size = 640;
        let a = shipped.render(size, size, 0.3, false).unwrap();
        let _ = faced.render(size, size, 0.3, false).unwrap();
        let started = std::time::Instant::now();
        let b = faced.render(size, size, 0.3, false).unwrap();
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let posed = std::time::Instant::now();
        let _ = faced.reposed(&model, idle, 0.5, 1.57);
        let pose_ms = posed.elapsed().as_secs_f64() * 1000.0;
        let plain = std::time::Instant::now();
        let _ = shipped.render(size, size, 0.3, false).unwrap();
        let plain_ms = plain.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "face bust {size}x{size}: picture {ms:.1} ms (shipped {plain_ms:.1} ms), pose {pose_ms:.2} ms"
        );
        if let Some(dir) = std::env::var_os("OPENFORCE_FACE_BUST_DUMP") {
            let dir = std::path::PathBuf::from(dir);
            let _ = std::fs::write(dir.join("bust_shipped.rgba"), a.rgba8());
            let _ = std::fs::write(dir.join("bust_head.rgba"), b.rgba8());
        }
        assert_ne!(a.rgba8(), b.rgba8(), "the head shows in the bust");
    }

    /// FACE-02-36: a dialog wants exactly its npc and the avatar; a cutscene the avatar and its
    /// speakers; scripts and scenarios add theirs; nothing unless facial animation is full.
    #[test]
    fn a_dialog_wants_exactly_its_two_figures() {
        let none: [u16; 0] = [];
        assert_eq!(
            wanted_figures(true, 7, Some(44), None, none),
            BTreeSet::from([7, 44])
        );
        assert!(wanted_figures(true, 7, None, None, none).is_empty());
        assert!(wanted_figures(false, 7, Some(44), None, [9]).is_empty());
        let spoke = BTreeSet::from([3, 5]);
        assert_eq!(
            wanted_figures(true, 7, None, Some(&spoke), none),
            BTreeSet::from([3, 5, 7])
        );
        assert_eq!(
            wanted_figures(true, 7, None, None, [12]),
            BTreeSet::from([12])
        );
    }

    /// FACE-02-36 on Greyfell (install, corpus, HD models and the game folder's heads): the
    /// scene build attaches no head; asking for the wulfgar veteran (figure 44, the dialog
    /// scenarios' npc) and the avatar loads exactly their headed models off the game thread and
    /// swaps them on; the release swaps them back, and asking again loads nothing new.
    #[test]
    fn heads_load_for_the_wanted_figures_only_and_go_back_after() {
        let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty());
        let map = std::env::var_os("SPELLFORCE_CORPUS")
            .filter(|v| !v.is_empty())
            .map(|c| std::path::PathBuf::from(c).join("map/campaign/000_Greyfell.map"))
            .filter(|p| p.is_file());
        let (Some(install), Some(map)) = (install.map(std::path::PathBuf::from), map) else {
            eprintln!("skipped: no install or corpus");
            return;
        };
        if !heads_present() || sf_render::hd_models::gamedata_dir().is_none() {
            eprintln!("skipped: no game folder with heads and HD models");
            return;
        }
        install_head_provider();
        sf_render::hd_models::set_hd_models(true);
        let loaded = load_world(&map, Some(&install)).unwrap();
        let mut world = loaded.world;
        let hero = choose_hero(&mut world, None, Some(Cell::new(68, 154)), loaded.avatar).unwrap();
        let (art, doc) = open_art(&map, Some(&install));
        let (art, doc) = (art.expect("art opens"), doc.unwrap());
        let live_art = LiveArt::from_map(&art, &doc);
        let built = std::time::Instant::now();
        let live = sf_render::build_live_scene_with(&world, Some(hero), Some(&live_art)).unwrap();
        eprintln!(
            "scene build {:.0} ms, {} models",
            built.elapsed().as_secs_f64() * 1000.0,
            live.models.len()
        );
        drop(live_art);
        let headed = |live: &sf_render::LiveScene| {
            live.models
                .iter()
                .filter(|m| m.face_head().is_some())
                .count()
        };
        assert_eq!(headed(&live), 0, "no head at model load");
        let mut game = Game::new(world, live, hero, false);
        game.attach_art(Some(art), sf_render::HeroLook::default());
        let npc = 44u16;
        let with_file: Vec<u16> = [npc, hero]
            .into_iter()
            .filter(|slot| {
                let model = game
                    .live
                    .figures
                    .iter()
                    .find(|f| f.index == *slot)
                    .and_then(|f| f.model);
                model.is_some_and(|m| game.face_model_has_file(m))
            })
            .collect();
        if !with_file.contains(&npc) {
            eprintln!("skipped: figure {npc} has no head file in this game folder");
            return;
        }
        let plain: BTreeMap<u16, sf_render::face_head::Drawing> = with_file
            .iter()
            .map(|s| {
                let at = game
                    .live
                    .figures
                    .iter()
                    .position(|f| f.index == *s)
                    .unwrap();
                (
                    *s,
                    sf_render::face_head::Drawing::of(&game.live, at).unwrap(),
                )
            })
            .collect();
        let shown = |game: &Game| game.face.live.swaps.values().filter(|s| s.shown).count();
        let settle = |game: &mut Game, done: &dyn Fn(&Game) -> bool| {
            for _ in 0..1500 {
                game.face_heads_step();
                let _ = game.face_updates();
                if done(game) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            false
        };
        let textures_before = game.live.scene.textures.len();
        // A frame's step costs no load: it only starts the threads.
        let first = std::time::Instant::now();
        game.face_want_head(npc, true);
        game.face_want_head(hero, true);
        game.face_heads_step();
        let step_ms = first.elapsed().as_secs_f64() * 1000.0;
        let want = with_file.len();
        assert!(settle(&mut game, &|g| shown(g) == want), "the heads came");
        eprintln!(
            "first step {step_ms:.1} ms; longest headed load {:.0} ms off-thread",
            game.face.live.load_ms
        );
        assert!(
            step_ms < 50.0,
            "the request does not load on the game thread"
        );
        assert_eq!(
            game.face.live.loads as usize, want,
            "exactly the wanted heads load"
        );
        assert_eq!(game.face.live.loaded as usize, want);
        assert_eq!(headed(&game.live), want);
        // Only the heads' own textures joined the scene: the bodies reuse the plain models'.
        let added = &game.live.scene.textures[textures_before..];
        assert!(!added.is_empty());
        assert!(
            added
                .iter()
                .all(|t| t.name.starts_with(sf_render::face_head::TEXTURE_PREFIX)),
            "{:?}",
            added.iter().map(|t| &t.name).collect::<Vec<_>>()
        );
        let hidden = sf_render::hidden_transform();
        for (slot, own) in &plain {
            let fig = game.live.figures.iter().find(|f| f.index == *slot).unwrap();
            assert_ne!(fig.node, own.node, "figure {slot} is on its headed drawing");
            assert!(game.live.models[fig.model.unwrap()].face_head().is_some());
            assert_eq!(game.live.base_transforms[own.node], hidden);
        }
        // The end of the talk: both go back to their own drawings.
        game.face_want_head(npc, false);
        game.face_want_head(hero, false);
        assert!(settle(&mut game, &|g| g.face.live.swaps.is_empty()));
        assert_eq!(game.face.live.released as usize, want);
        for (slot, own) in &plain {
            let at = game
                .live
                .figures
                .iter()
                .position(|f| f.index == *slot)
                .unwrap();
            assert_eq!(
                sf_render::face_head::Drawing::of(&game.live, at),
                Some(*own),
                "figure {slot} is back on its own drawing"
            );
        }
        // The next talk takes the kept drawings: no load, no new scene mesh.
        let meshes = game.live.scene.meshes.len();
        game.face_want_head(npc, true);
        assert!(settle(&mut game, &|g| shown(g) == 1));
        assert_eq!(game.face.live.loads as usize, want);
        assert_eq!(game.live.scene.meshes.len(), meshes);
    }

    /// FACE-02-36 on Greyfell's opening, in real time (a tick per 100 ms, as the game runs it):
    /// the speakers read from the cutscene's script when it begins (Rohen, the avatar, the
    /// messenger a spawn brings in later) load their heads ahead, so every speaker after the
    /// first begins its first line on its modelled head.
    #[test]
    #[ignore = "heavy: plays Greyfell's opening in real time, ~2.5 min"]
    fn cutscene_speakers_begin_their_first_line_on_the_modelled_head() {
        let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty());
        let map = std::env::var_os("SPELLFORCE_CORPUS")
            .filter(|v| !v.is_empty())
            .map(|c| std::path::PathBuf::from(c).join("map/campaign/000_Greyfell.map"))
            .filter(|p| p.is_file());
        let (Some(install), Some(map)) = (install.map(std::path::PathBuf::from), map) else {
            eprintln!("skipped: no install or corpus");
            return;
        };
        if !heads_present() || sf_render::hd_models::gamedata_dir().is_none() {
            eprintln!("skipped: no game folder with heads and HD models");
            return;
        }
        install_head_provider();
        sf_render::hd_models::set_hd_models(true);
        let loaded = load_world(&map, Some(&install)).unwrap();
        let mut world = loaded.world;
        let hero = choose_hero(&mut world, None, None, loaded.avatar).unwrap();
        let (art, doc) = open_art(&map, Some(&install));
        let (art, doc) = (art.expect("art opens"), doc.unwrap());
        let live_art = LiveArt::from_map(&art, &doc);
        let live = sf_render::build_live_scene_with(&world, Some(hero), Some(&live_art)).unwrap();
        drop(live_art);
        let mut game = Game::new(world, live, hero, false);
        game.attach_art(Some(art), sf_render::HeroLook::default());
        game.attach_script(ScriptApi::new(&install, 63).expect("script host"));
        let mut begun = false;
        let mut speakers = (Vec::new(), Vec::new());
        for _ in 0..1500 {
            let tick_started = std::time::Instant::now();
            // No window: nothing is handed over, so a headed drawing is shown at once.
            game.step_once();
            game.face_heads_step();
            let _ = game.face_updates();
            let active = game.script.as_ref().is_some_and(|s| s.cutscene().active());
            if active && !begun {
                let c = game.script.as_ref().map(ScriptApi::cutscene).unwrap();
                speakers = (c.speakers.clone(), c.speaker_units.clone());
            }
            if begun && !active {
                break;
            }
            begun |= active;
            std::thread::sleep(
                std::time::Duration::from_millis(100).saturating_sub(tick_started.elapsed()),
            );
        }
        let first = game.face.live.first_lines.clone();
        eprintln!(
            "speakers at the begin {speakers:?}; first lines (slot, head file, on head) {first:?}"
        );
        assert!(begun, "the opening ran");
        // Rohen, the avatar and the messenger (npc 2916, spawned by another script mid-scene).
        assert!(
            [3107, 0, 2916].iter().all(|n| speakers.0.contains(n)),
            "{speakers:?}"
        );
        let later: Vec<_> = first.iter().skip(1).filter(|f| f.1).collect();
        assert!(!later.is_empty(), "{first:?}");
        assert!(
            later.iter().all(|f| f.2),
            "every later speaker began on its head: {first:?}"
        );
    }

    /// FACE-02-36's saving: Greyfell's scene build with every head attached at model load (the
    /// old rule) against none, alternated twice so the file cache favours neither.
    #[test]
    #[ignore = "heavy: four Greyfell scene builds with HD models, ~1-2 min"]
    fn measure_the_scene_build_without_heads() {
        use sf_render::face_head::{set_loading, HeadLoading};
        let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty());
        let map = std::env::var_os("SPELLFORCE_CORPUS")
            .filter(|v| !v.is_empty())
            .map(|c| std::path::PathBuf::from(c).join("map/campaign/000_Greyfell.map"))
            .filter(|p| p.is_file());
        let (Some(install), Some(map)) = (install.map(std::path::PathBuf::from), map) else {
            eprintln!("skipped: no install or corpus");
            return;
        };
        install_head_provider();
        sf_render::hd_models::set_hd_models(true);
        let loaded = load_world(&map, Some(&install)).unwrap();
        let mut world = loaded.world;
        let hero = choose_hero(&mut world, None, Some(Cell::new(68, 154)), loaded.avatar).unwrap();
        let (art, doc) = open_art(&map, Some(&install));
        let (art, doc) = (art.expect("art opens"), doc.unwrap());
        let live_art = LiveArt::from_map(&art, &doc);
        for loading in [
            HeadLoading::OnRequest,
            HeadLoading::AtModelLoad,
            HeadLoading::OnRequest,
            HeadLoading::AtModelLoad,
        ] {
            set_loading(loading);
            let began = std::time::Instant::now();
            let live =
                sf_render::build_live_scene_with(&world, Some(hero), Some(&live_art)).unwrap();
            let ms = began.elapsed().as_secs_f64() * 1000.0;
            let heads = live
                .models
                .iter()
                .filter(|m| m.face_head().is_some())
                .count();
            eprintln!("scene build {loading:?}: {ms:.0} ms, {heads} models with a head");
        }
        set_loading(HeadLoading::OnRequest);
    }

    #[test]
    fn the_mouth_rests_only_when_every_mouth_shape_does() {
        let mut w = vec![0.0f32; N_SHAPES];
        let blink = synth::shape_index("eyeBlink_L").unwrap_or(0);
        w[blink] = 1.0;
        assert!(mouth_at_rest(&w), "a blink does not move the mouth");
        w[synth::shape_index("jawOpen").unwrap_or(0)] = 0.2;
        assert!(!mouth_at_rest(&w));
        assert!(
            (wrap(3.0 * std::f32::consts::PI) - std::f32::consts::PI).abs() < 1e-5
                || (wrap(3.0 * std::f32::consts::PI) + std::f32::consts::PI).abs() < 1e-5
        );
    }
}

#[cfg(test)]
mod jaw_tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    /// O3-3: the widest jaw the driver asks for (the vowel dial 0.85 and the prosody's 1.0 at
    /// most) reaches the head scaled by [`JAW_OPEN_SCALE`], and `mouthClose` stays under the jaw.
    #[test]
    fn the_jaw_of_a_head_is_scaled_and_the_lips_stay_under_it() {
        let jaw = synth::shape_index("jawOpen").unwrap();
        let close = synth::shape_index("mouthClose").unwrap();
        let mut w = vec![0.0f32; N_SHAPES];
        w[jaw] = 1.0;
        w[close] = 0.9;
        soften_jaw(&mut w);
        assert!((w[jaw] - JAW_OPEN_SCALE).abs() < 1e-6, "{}", w[jaw]);
        assert!(w[close] <= w[jaw] + 1e-6);
        // Shut stays shut; a short vector is left alone.
        let mut shut = vec![0.0f32; N_SHAPES];
        soften_jaw(&mut shut);
        assert!(shut.iter().all(|v| *v == 0.0));
        soften_jaw(&mut []);
    }
}
