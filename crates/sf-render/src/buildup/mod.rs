// SPDX-License-Identifier: GPL-3.0-or-later
//! Buildings assembled in parts (DESTRUCT-01-BUILDUP, ours): while workers build, the body's own
//! parts are lowered into place one after another instead of the whole body rising out of the
//! ground (the original, RTS-01-22, `objects::construction_transform`): every kind that workers
//! build, while `Graphic.BuildingCollapse` is on (the default).
//!
//! Picture only. The parts **grow** one after another over the work ([`plan::Part::from`] to
//! [`plan::Part::at`]) from the side that carries them, held a little over their place; a whole
//! part **settles** into it within [`DROP`] seconds of the sim's clock, while the next one already
//! grows. The work comes in strokes, so the drawn share runs after the record's over [`EASE`]
//! seconds. At rest the picture is a function of the record's work alone: a site seen for the
//! first time (a loaded save) starts there, and one whose workers left comes to it.
//!
//! One site draws one mesh, posed on the CPU: a part's vertices are written while it grows or
//! settles and once when it lies; a standing part costs nothing. Its materials are the body's own scene
//! materials. With the last part down the site's mesh goes back to the pool and the building's own
//! body node is drawn as ever.
#![allow(clippy::indexing_slicing)]

pub mod plan;

use crate::art::Art;
use crate::collapse::pieces::TemplatePieces;
use crate::effects::movie::Frame;
use crate::figure_anim::ClipKind;
use crate::figure_model::FigureModel;
use crate::live::{hidden_transform, MeshUpdate};
use crate::math::{Mat4, Quat, Vec3};
use crate::objects::PreparedBuilding;
use crate::scene::{
    Blend, Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, Vertex,
};
use plan::{BuildPlan, Skin};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// How long a part takes to settle, sim seconds.
pub const DROP: f64 = 0.7;
/// The quickest drop, when the work runs ahead of the parts.
const HURRY: f64 = 0.22;
/// The share of the drop after which the part has touched down (the rest is the settling).
const TOUCH: f64 = 0.8;
/// Parts that came with one stroke start at least this far apart.
const STAGGER: f64 = 0.08;
/// A submesh with a larger share of holes than this is a lattice, leaves or a net.
const SHEER: f32 = 0.08;
/// How long the drawn work takes to reach the record's: a little over the 0.8 s between two
/// strokes of one worker, so it never stands still between them.
const EASE: f64 = 1.0;
/// How long a growing part takes to be held up when the work begins again, and to be put down
/// when it stops.
const HOLD: f64 = 0.3;
/// More work than this share of the building at once is a jump (the fast-build cheat): it stands
/// without a drop.
const JUMP: f32 = 0.2;
/// How long a landing's dust lasts: the data's `Smoke` runs 4 s.
pub const PUFF_SECONDS: f32 = 4.0;
/// Puffs of one site at once.
const PUFFS: usize = 3;
/// How long the renderer may take to get a new mesh, sim seconds: until then a site that holds one
/// is drawn as in the original, not as a hole.
const UPLOAD: f64 = 0.8;

/// Whether buildings are assembled in parts (ours) or rise from the ground (the original): the
/// one switch of the falling and the growing building, `Graphic.BuildingCollapse`.
pub fn parts() -> bool {
    crate::collapse::pieces()
}

/// The share of a site's work that is done, 0 before the first stroke and 1 after the last.
pub fn progress(build_up: u16, build_max: u16) -> f32 {
    if build_up == 0 || build_max == 0 {
        return 1.0;
    }
    (1.0 - f32::from(build_up) / f32::from(build_max)).clamp(0.0, 1.0)
}

/// The sim's clock in seconds, with the frame's share of the running tick.
pub fn sim_seconds(tick: u64, alpha: f32) -> f64 {
    (tick as f64 + f64::from(alpha.clamp(0.0, 1.0))) / 10.0
}

/// A kind to cut that a site needs and no warm-up prepared (another player's, a loaded save's):
/// all a worker thread takes along.
pub struct CutJob {
    kind: u8,
    body: usize,
    mesh: Arc<Mesh>,
    looks: Vec<Look>,
    /// The model of a body with a moving part.
    model: Option<Arc<FigureModel>>,
}

impl CutJob {
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// The scene mesh of the body, whose materials the parts wear.
    pub fn body(&self) -> usize {
        self.body
    }

    /// The kind stands with this model, at rest while it is built.
    pub fn with_model(mut self, model: Option<Arc<FigureModel>>) -> CutJob {
        self.model = model;
        self
    }

    /// The cut; `art` reads a texture's holes ([`Look::holed`]).
    pub fn run(&self, art: Option<&Art>) -> Option<BuildPlan> {
        match &self.model {
            Some(model) => plan_of_model(model, &skins(&self.looks, &model.mesh, art)),
            None => plan::plan(&self.mesh, &skins(&self.looks, &self.mesh, art), &[]),
        }
    }
}

/// A kind's plan, made where its drawables are (the plan warm-up's worker thread): `None` for a
/// kind without a body.
pub fn plan_of(prepared: &PreparedBuilding, art: &Art) -> Option<BuildPlan> {
    // A kind with a moving part has no still body beside its model.
    if let Some(model) = prepared.anim_model() {
        let looks = looks(&model.materials, &model.textures, &model.mesh);
        return plan_of_model(model, &skins(&looks, &model.mesh, Some(art)));
    }
    let (scene, mesh) = prepared.body()?;
    let mesh = scene.meshes.get(mesh)?;
    let looks = looks(&scene.materials, &scene.textures, mesh);
    plan::plan(mesh, &skins(&looks, mesh, Some(art)), &[])
}

/// The plan of a body with a moving part (RENDER-01-31): its pose at rest, which is how it stands
/// until it works; what its movie moves is set on last.
fn plan_of_model(model: &FigureModel, skins: &[Skin]) -> Option<BuildPlan> {
    let mut mesh = model.mesh.clone();
    mesh.vertices = model.pose(Some(ClipKind::Idle), 0.0, 0.0);
    let length = model.clip_duration(ClipKind::Idle).unwrap_or(0.0);
    let mut moving = vec![false; mesh.vertices.len()];
    const LOOKS: u16 = 12;
    for k in 1..LOOKS {
        let at = length * f32::from(k) / f32::from(LOOKS);
        let posed = model.pose(Some(ClipKind::Idle), at, 0.0);
        for ((m, a), b) in moving.iter_mut().zip(&mesh.vertices).zip(&posed) {
            let d = Vec3::from_array(a.position) - Vec3::from_array(b.position);
            *m |= d.length() > 0.01;
        }
    }
    plan::plan(&mesh, skins, &moving)
}

/// A submesh's material as the scene knows it, its texture's pixels long handed over.
#[derive(Clone, Default)]
struct Look {
    culled: bool,
    blended: bool,
    /// The name of a texture with a hole or a translucent texel somewhere: whether this submesh
    /// shows any of them is read from the file.
    holed: Option<String>,
}

fn looks(materials: &[Material], textures: &[TextureData], mesh: &Mesh) -> Vec<Look> {
    mesh.submeshes
        .iter()
        .map(|sm| {
            let Some(m) = materials.get(sm.material) else {
                return Look::default();
            };
            let texture = m.texture.and_then(|t| textures.get(t));
            Look {
                culled: m.cull_back,
                blended: m.blend != Blend::Opaque,
                holed: texture
                    .filter(|t| t.verdicts().is_some_and(|v| !v.fully_opaque))
                    .map(|t| t.name.clone()),
            }
        })
        .collect()
}

/// What the plan has to know about each submesh's material.
fn skins(looks: &[Look], mesh: &Mesh, art: Option<&Art>) -> Vec<Skin> {
    let mut read: HashMap<&str, Option<Holes>> = HashMap::new();
    looks
        .iter()
        .zip(&mesh.submeshes)
        .map(|(look, sm)| {
            let holes = look.holed.as_deref().and_then(|name| {
                read.entry(name)
                    .or_insert_with(|| Holes::read(art?, name))
                    .as_ref()
            });
            Skin {
                culled: look.culled,
                sheer: look.blended || holes.is_some_and(|h| h.share(mesh, sm) > SHEER),
            }
        })
        .collect()
}

/// Where a texture has holes.
struct Holes {
    width: usize,
    height: usize,
    /// Per texel, whether it is less than half there.
    open: Vec<bool>,
}

impl Holes {
    fn read(art: &Art, name: &str) -> Option<Holes> {
        let texture = art.decoded_texture(name)?;
        let texels = texture.texels().ok()?;
        Some(Holes {
            width: texture.width as usize,
            height: texture.height as usize,
            open: texels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[3] < 128)
                .collect(),
        })
    }

    /// The share of a submesh's surface that is a hole.
    fn share(&self, mesh: &Mesh, sm: &SubMeshRange) -> f32 {
        /// Looks along each side of a triangle.
        const LOOKS: usize = 6;
        let (mut all, mut open) = (0.0f32, 0.0f32);
        let first = sm.first_index;
        let range = first..first + sm.index_count;
        for t in mesh
            .indices
            .get(range)
            .unwrap_or_default()
            .as_chunks::<3>()
            .0
        {
            let [Some(a), Some(b), Some(c)] = t.map(|i| mesh.vertices.get(i as usize)) else {
                continue;
            };
            let at = |v: &Vertex| Vec3::from_array(v.position);
            let area = (at(b) - at(a)).cross(at(c) - at(a)).length();
            for i in 0..LOOKS {
                for j in 0..LOOKS - i {
                    let (u, v) = (
                        (i as f32 + 0.33) / LOOKS as f32,
                        (j as f32 + 0.33) / LOOKS as f32,
                    );
                    let uv = |k: usize| a.uv[k] + (b.uv[k] - a.uv[k]) * u + (c.uv[k] - a.uv[k]) * v;
                    let texel = |x: f32, n: usize| {
                        ((x.rem_euclid(1.0) * n as f32) as usize).min(n.saturating_sub(1))
                    };
                    let at = texel(uv(1), self.height) * self.width + texel(uv(0), self.width);
                    all += area;
                    if self.open.get(at).copied().unwrap_or(false) {
                        open += area;
                    }
                }
            }
        }
        open / all.max(f32::MIN_POSITIVE)
    }
}

/// A kind's plan and its free meshes.
struct Kind {
    plan: Arc<BuildPlan>,
    debris: Option<Arc<TemplatePieces>>,
    /// `(mesh, node, when the renderer has it)`, hidden, every part away.
    pool: Vec<(usize, usize, f64)>,
}

/// A whole part on its way into its place.
#[derive(Clone, Copy, Debug)]
struct Drop {
    /// When it was whole; it is held up until `start` when its carriers still settle.
    whole: f64,
    /// When it starts down (sim seconds) and how long it takes; it stands from the sum on. A part
    /// that never moved starts at [`f64::NEG_INFINITY`].
    start: f64,
    takes: f64,
}

impl Drop {
    const LIES: Drop = Drop {
        whole: f64::NEG_INFINITY,
        start: f64::NEG_INFINITY,
        takes: DROP,
    };

    fn end(&self) -> f64 {
        self.start + self.takes
    }

    fn touch(&self) -> f64 {
        self.start + self.takes * TOUCH
    }
}

/// The drawn share of the work, on its way to the record's.
#[derive(Clone, Copy, Debug)]
struct Ease {
    from: f32,
    to: f32,
    start: f64,
    /// Since when the work has gone on without a rest.
    since: f64,
}

impl Ease {
    fn resting(at: f32) -> Ease {
        Ease {
            from: at,
            to: at,
            start: f64::NEG_INFINITY,
            since: f64::NEG_INFINITY,
        }
    }

    fn end(&self) -> f64 {
        self.start + EASE
    }

    fn at(&self, now: f64) -> f32 {
        if now >= self.end() {
            return self.to;
        }
        let u = ((now - self.start) / EASE).max(0.0) as f32;
        self.from + (self.to - self.from) * u
    }

    /// When the drawn share reaches `share`.
    fn when(&self, share: f32) -> f64 {
        let span = f64::from(self.to - self.from).max(1e-9);
        self.start + EASE * (f64::from(share - self.from) / span).clamp(0.0, 1.0)
    }

    /// How far a growing part is held over its place: 1 while the work goes on, 0 at rest.
    fn hold(&self, now: f64) -> f32 {
        let up = (now - self.since) / HOLD;
        let down = 1.0 - (now - self.end()) / HOLD;
        let u = up.min(down).clamp(0.0, 1.0) as f32;
        u * u * (3.0 - 2.0 * u)
    }
}

/// One building under construction.
struct Site {
    kind: u8,
    mesh: usize,
    node: usize,
    /// From when on the renderer has the mesh.
    ready: f64,
    base: Mat4,
    /// The drawn share of the work.
    ease: Ease,
    /// Per whole part its way down.
    drops: Vec<Drop>,
    /// The parts whose vertices still have to be written, from this index on.
    first_moving: usize,
    /// Parts written, whole or growing.
    posed: usize,
    /// The share and the hold the growing parts were last written with.
    grown: Option<(f32, f32)>,
    seed: u32,
}

/// The parts-look of a live scene: the plans, the sites and the pooled meshes.
#[derive(Default)]
pub struct BuildUpFx {
    kinds: BTreeMap<u8, Option<Kind>>,
    sites: BTreeMap<u16, Site>,
    /// The kinds a site needs and nobody cut yet.
    wanted: Vec<CutJob>,
    /// The kinds given out by [`BuildUpFx::take_wanted`], until they come back.
    out: BTreeSet<u8>,
}

/// What the app says about a building under construction each tick.
#[derive(Clone, Copy, Debug)]
pub struct SiteState {
    pub id: u16,
    pub kind: u8,
    /// The body's placed transform and its scene node.
    pub base: Mat4,
    pub body: usize,
    /// [`progress`] of the record.
    pub progress: f32,
}

/// The dust of one landing: the data's `Build` effect, small.
#[derive(Clone, Copy, Debug)]
pub struct Dust {
    /// The record's index.
    pub building: u16,
    /// Game space, z up.
    pub frame: Frame,
    pub age: f32,
    pub key: u32,
}

/// A half built site that was destroyed: what [`crate::collapse::CollapseFx::take_over`] needs to
/// let the parts that stood fall.
pub struct Fallen {
    pub kind: u8,
    pub mesh: usize,
    pub node: usize,
    pub base: Mat4,
    pub template: Arc<TemplatePieces>,
    /// Which parts stood.
    pub standing: usize,
}

impl BuildUpFx {
    /// The kinds that have to be cut for the sites seen so far. Until one comes back through
    /// [`BuildUpFx::adopt`] its sites rise as in the original.
    pub fn take_wanted(&mut self) -> Vec<CutJob> {
        self.out.extend(self.wanted.iter().map(|j| j.kind));
        std::mem::take(&mut self.wanted)
    }

    /// Keep a plan the warm-up made, and one hidden mesh of it, so the first site of the kind is
    /// in the renderer before it is placed. `true` when the scene gained a node.
    pub fn adopt(
        &mut self,
        scene: &mut Scene,
        base_transforms: &mut Vec<Mat4>,
        kind: u8,
        plan: Option<BuildPlan>,
        body_mesh: Option<usize>,
        now: f64,
    ) -> bool {
        self.out.remove(&kind);
        let entry = self.kinds.entry(kind).or_insert_with(|| {
            Some(Kind {
                plan: Arc::new(plan?),
                debris: None,
                pool: Vec::new(),
            })
        });
        let (Some(kind_plan), Some(body)) = (entry, body_mesh) else {
            return false;
        };
        if !parts() || !kind_plan.pool.is_empty() {
            return false; // Off: the first site after a switch makes its mesh.
        }
        let made = new_mesh(scene, base_transforms, kind, &kind_plan.plan, body);
        kind_plan
            .pool
            .extend(made.map(|(m, n)| (m, n, now + UPLOAD)));
        made.is_some()
    }

    /// Take the state of a site. `Some(true)` when the parts are drawn (the app hides the body),
    /// `None` when the kind has no plan (the building rises as in the original). The second value
    /// is whether the scene gained a node.
    pub fn site(
        &mut self,
        scene: &mut Scene,
        base_transforms: &mut Vec<Mat4>,
        state: &SiteState,
        now: f64,
    ) -> (bool, bool) {
        let Some(body) = scene.nodes.get(state.body).map(|n| n.mesh) else {
            return (false, false);
        };
        // Not warmed (another player's site, a loaded save): ask for it, once.
        let Some(known) = self.kinds.get(&state.kind) else {
            let asked =
                self.out.contains(&state.kind) || self.wanted.iter().any(|j| j.kind == state.kind);
            if let Some(mesh) = scene
                .meshes
                .get(body)
                .filter(|_| !asked && state.progress < 1.0)
            {
                self.wanted.push(CutJob {
                    kind: state.kind,
                    body,
                    mesh: Arc::clone(mesh),
                    looks: looks(&scene.materials, &scene.textures, mesh),
                    model: None,
                });
            }
            return (false, false);
        };
        let Some(kind) = known else {
            return (false, false);
        };
        let plan = Arc::clone(&kind.plan);
        // A building index is used again once its building is gone.
        if self
            .sites
            .get(&state.id)
            .is_some_and(|s| s.kind != state.kind || s.base != state.base)
        {
            self.release(scene, base_transforms, state.id);
        }
        let mut grew = false;
        let first_sight = !self.sites.contains_key(&state.id);
        if first_sight {
            if state.progress >= 1.0 {
                return (false, false); // Stood before it was ever seen as a site.
            }
            let Some(Some(kind)) = self.kinds.get_mut(&state.kind) else {
                return (false, false);
            };
            let pooled = kind.pool.pop();
            // A pooled mesh may still hold the last site's parts in the renderer.
            let posed = pooled.map_or(0, |_| plan.parts.len());
            let entry = pooled.or_else(|| {
                grew = true;
                let (mesh, node) = new_mesh(scene, base_transforms, state.kind, &plan, body)?;
                Some((mesh, node, now + UPLOAD))
            });
            let Some((mesh, node, ready)) = entry else {
                return (false, false);
            };
            if let Some(t) = base_transforms.get_mut(node) {
                *t = state.base;
            }
            if let Some(n) = scene.nodes.get_mut(node) {
                n.transform = state.base;
                n.label = format!("buildup {}", state.id);
            }
            self.sites.insert(
                state.id,
                Site {
                    kind: state.kind,
                    mesh,
                    node,
                    ready,
                    base: state.base,
                    ease: Ease::resting(state.progress),
                    drops: vec![Drop::LIES; plan.standing(state.progress)],
                    first_moving: 0,
                    posed,
                    grown: None,
                    seed: u32::from(state.id) * 7919 + u32::from(state.kind),
                },
            );
        }
        let Some(site) = self.sites.get_mut(&state.id) else {
            return (false, grew);
        };
        site.advance(&plan, state.progress, now);
        // The last part is down: the building's own body takes over.
        if state.progress >= 1.0
            && now >= site.ease.end()
            && site.drops.iter().all(|d| now >= d.end())
        {
            self.release(scene, base_transforms, state.id);
            return (false, grew);
        }
        let shown = now >= site.ready;
        if let Some(t) = base_transforms.get_mut(site.node) {
            *t = if shown { site.base } else { hidden_transform() };
        }
        (shown, grew)
    }

    /// The meshes made so far are in the renderer: the load hands the whole scene over before the
    /// first picture.
    pub fn uploaded(&mut self) {
        for site in self.sites.values_mut() {
            site.ready = f64::NEG_INFINITY;
        }
        for entry in self.kinds.values_mut().flatten().flat_map(|k| &mut k.pool) {
            entry.2 = f64::NEG_INFINITY;
        }
    }

    /// Give the sites back whose building is not among `alive` (torn down, or the look switched
    /// off).
    pub fn retain(
        &mut self,
        scene: &mut Scene,
        base_transforms: &mut [Mat4],
        alive: impl Fn(u16) -> bool,
    ) {
        let gone: Vec<u16> = self
            .sites
            .keys()
            .copied()
            .filter(|id| !alive(*id))
            .collect();
        for id in gone {
            self.release(scene, base_transforms, id);
        }
    }

    /// Whether this building is drawn in parts now.
    pub fn draws(&self, id: u16) -> bool {
        self.sites.contains_key(&id)
    }

    /// `(building, node, where it stands)` of every site, for the fog of war.
    pub fn nodes(&self) -> impl Iterator<Item = (u16, usize, Vec3)> + '_ {
        self.sites.iter().map(|(id, s)| {
            let [x, y, z, _] = s.base.0[3];
            (*id, s.node, Vec3::new(x, y, z))
        })
    }

    /// Whether a kind's parts are cut.
    pub fn knows(&self, kind: u8) -> bool {
        self.kinds.contains_key(&kind)
    }

    /// `(building, whole parts, parts in all, parts that settle or grow just now)` of every site,
    /// for the scenarios' probe.
    pub fn states(&self, now: f64) -> Vec<(u16, usize, usize, usize)> {
        self.sites
            .iter()
            .filter_map(|(id, s)| {
                let plan = &self.kinds.get(&s.kind)?.as_ref()?.plan;
                let share = s.ease.at(now);
                let whole = s.drops.iter().filter(|d| d.whole <= now).count();
                let settling = s
                    .drops
                    .iter()
                    .filter(|d| d.whole <= now && now < d.end())
                    .count();
                let growing = if s.ease.hold(now) > 0.0 {
                    plan.begun(share).saturating_sub(whole)
                } else {
                    0
                };
                Some((*id, whole, plan.parts.len(), settling + growing))
            })
            .collect()
    }

    /// Place a site's node (the classic fall sinks what stands with it).
    pub fn set_transform(&self, base_transforms: &mut [Mat4], id: u16, t: Mat4) {
        if let Some(slot) = self
            .sites
            .get(&id)
            .and_then(|s| base_transforms.get_mut(s.node))
        {
            *slot = t;
        }
    }

    /// Hand a destroyed site over to the collapse: its mesh and what stood of it.
    pub fn take_fallen(&mut self, id: u16) -> Option<Fallen> {
        let site = self.sites.remove(&id)?;
        let kind = self.kinds.get_mut(&site.kind)?.as_mut()?;
        let plan = &kind.plan;
        // The part that was growing falls with the rest.
        let standing = plan.begun(site.ease.from).max(site.posed);
        let template = kind
            .debris
            .get_or_insert_with(|| Arc::new(plan.debris()))
            .clone();
        Some(Fallen {
            kind: site.kind,
            mesh: site.mesh,
            node: site.node,
            base: site.base,
            template,
            standing,
        })
    }

    /// A mesh the collapse is done with. Every one is kept for the next site of its kind: the
    /// scene never frees a mesh, so one turned away here stayed in the scene and on the graphics
    /// card, unused, until the next load, and the next site made another
    /// (PERF-01-R27-perf207-1). The pool holds at most as many meshes as the kind once had sites
    /// at the same time.
    pub fn give_back(&mut self, scene: &mut Scene, kind: u8, mesh: usize, node: usize) {
        if let Some(Some(k)) = self.kinds.get_mut(&kind) {
            clear_mesh(scene, mesh, &k.plan);
            k.pool.push((mesh, node, f64::NEG_INFINITY));
        }
    }

    fn release(&mut self, scene: &mut Scene, base_transforms: &mut [Mat4], id: u16) {
        let Some(site) = self.sites.remove(&id) else {
            return;
        };
        if let Some(t) = base_transforms.get_mut(site.node) {
            *t = hidden_transform();
        }
        if let Some(n) = scene.nodes.get_mut(site.node) {
            n.transform = hidden_transform();
            n.label = "buildup pool".into();
        }
        self.give_back(scene, site.kind, site.mesh, site.node);
    }

    /// The vertices of the parts that move at `now` (sim seconds with the frame's fraction).
    pub fn updates(&mut self, scene: &mut Scene, now: f64) -> Vec<MeshUpdate> {
        let mut out = Vec::new();
        for site in self.sites.values_mut() {
            let Some(Some(kind)) = self.kinds.get(&site.kind) else {
                continue;
            };
            let from = out.len();
            site.pose(&kind.plan, now, &mut out);
            // The scene's own copy follows: a renderer built anew starts from it.
            if let Some(mesh) = out
                .get(from)
                .and_then(|_| scene.meshes.get_mut(site.mesh))
                .map(Arc::make_mut)
            {
                for u in &out[from..] {
                    if let Some(slot) = mesh.vertices.get_mut(u.first..u.first + u.vertices.len()) {
                        slot.copy_from_slice(&u.vertices);
                    }
                }
            }
        }
        out
    }

    /// The landings' dust at `now`.
    pub fn puffs(&self, now: f64) -> Vec<Dust> {
        let mut out = Vec::new();
        for (id, site) in &self.sites {
            let Some(Some(kind)) = self.kinds.get(&site.kind) else {
                continue;
            };
            let landed = |d: &Drop| d.start.is_finite() && d.touch() <= now;
            for (k, (part, d)) in kind
                .plan
                .parts
                .iter()
                .zip(&site.drops)
                .enumerate()
                .rev()
                .filter(|(_, (_, d))| landed(d))
                .take(PUFFS)
            {
                let age = (now - d.touch()) as f32;
                if age < PUFF_SECONDS {
                    let middle = (part.lo + part.hi).scale(0.5);
                    let pos = site
                        .base
                        .transform_point(Vec3::new(middle.x, part.lo.y, middle.z));
                    let size =
                        Vec3::new(part.hi.x - part.lo.x, 0.0, part.hi.z - part.lo.z).length();
                    let s = (0.10 + 0.05 * size).clamp(0.12, 0.35);
                    out.push(Dust {
                        building: *id,
                        frame: Frame {
                            pos: [pos.x, pos.z, pos.y],
                            rows: [[s, 0.0, 0.0], [0.0, s, 0.0], [0.0, 0.0, s]],
                        },
                        age,
                        key: u32::from(*id) * 8 + (k % 8) as u32,
                    });
                }
            }
        }
        out
    }
}

impl Site {
    /// Send the drawn work after the record's, and the parts it will make whole into their
    /// places.
    fn advance(&mut self, plan: &BuildPlan, progress: f32, now: f64) {
        if progress == self.ease.to {
            return;
        }
        let shown = self.ease.at(now);
        if progress < shown || progress - shown > JUMP {
            self.ease = Ease::resting(progress);
            self.drops.clear();
            self.drops.resize(plan.standing(progress), Drop::LIES);
            self.first_moving = 0;
            return;
        }
        self.ease = Ease {
            from: shown,
            to: progress,
            start: now,
            since: if now > self.ease.end() {
                now
            } else {
                self.ease.since
            },
        };
        // What is not whole yet comes at the new pace.
        while self.drops.last().is_some_and(|d| d.whole > now) {
            self.drops.pop();
        }
        self.first_moving = self.first_moving.min(self.drops.len());
        for i in self.drops.len()..plan.standing(progress) {
            let part = &plan.parts[i];
            let whole = self.ease.when(part.at);
            // Not before its carriers have touched down, and not in step with the part before.
            let start = part
                .carriers
                .iter()
                .filter_map(|c| self.drops.get(usize::from(*c)))
                .map(Drop::touch)
                .chain(self.drops.last().map(|d| d.start + STAGGER))
                .fold(whole, f64::max);
            // A crowd of builders works faster than parts can settle one on another: the
            // further behind, the quicker they come.
            let takes = (DROP - 0.8 * (start - whole)).max(HURRY);
            self.drops.push(Drop {
                whole,
                start,
                takes,
            });
        }
    }

    /// Write the parts that grow or settle, those that came to rest since the last frame, and
    /// those that went.
    fn pose(&mut self, plan: &BuildPlan, now: f64, out: &mut Vec<MeshUpdate>) {
        let share = self.ease.at(now);
        let hold = self.ease.hold(now);
        let whole = self.drops.partition_point(|d| d.whole <= now);
        let begun = plan.begun(share).max(whole);
        for i in begun..self.posed {
            let p = &plan.parts[i];
            out.push(MeshUpdate::vertices(
                self.mesh,
                p.first_vertex,
                vec![AWAY; p.vertex_count],
            ));
        }
        self.posed = begun;
        let mut resting = true;
        for i in self.first_moving..whole {
            let d = self.drops[i];
            let done = if now < d.start {
                0.0
            } else {
                ((now - d.start) / d.takes).min(1.0)
            };
            let part = &plan.parts[i];
            let m = (done < 1.0).then(|| drop_pose(part, done as f32, self.turn(i)));
            out.push(self.write(plan, part, 1.0, m));
            if done >= 1.0 && resting {
                self.first_moving = i + 1;
            } else {
                resting = false;
            }
        }
        if self.grown == Some((share, hold)) {
            return;
        }
        self.grown = Some((share, hold));
        for i in whole..begun {
            let part = &plan.parts[i];
            let grown = (share - part.from) / (part.at - part.from).max(1e-6);
            let m = (hold > 0.0).then(|| held_pose(part, hold, hold * grown, self.turn(i)));
            out.push(self.write(plan, part, grown, m));
        }
    }

    fn turn(&self, part: usize) -> u32 {
        self.seed.wrapping_add(part as u32 * 131)
    }

    /// The vertices of a part, the share `grown` of it there, moved by `m`.
    fn write(
        &self,
        plan: &BuildPlan,
        part: &plan::Part,
        grown: f32,
        m: Option<Mat4>,
    ) -> MeshUpdate {
        let front = part.front(grown);
        let vertices = plan.vertices[part.first_vertex..part.first_vertex + part.vertex_count]
            .iter()
            .map(|v| {
                let mut v = *v;
                if grown < 1.0 {
                    let along = &mut v.position[part.axis];
                    *along = if part.reversed {
                        along.max(front)
                    } else {
                        along.min(front)
                    };
                }
                if let Some(m) = &m {
                    v.position = m.transform_point(Vec3::from_array(v.position)).to_array();
                    v.normal = m
                        .transform_vector(Vec3::from_array(v.normal))
                        .normalize_or(Vec3::Y)
                        .to_array();
                }
                v
            })
            .collect();
        MeshUpdate::vertices(self.mesh, part.first_vertex, vertices)
    }
}

/// A vertex of a part that has not come: all of them on one point, so nothing is drawn.
const AWAY: Vertex = Vertex {
    position: [0.0; 3],
    normal: [0.0, 1.0, 0.0],
    uv: [0.0; 2],
};

/// Where a whole part is at `done` (0..1) of its way down: it comes down with gravity, touches at
/// [`TOUCH`] and rocks once by a hand's breadth.
fn drop_pose(part: &plan::Part, done: f32, seed: u32) -> Mat4 {
    let touch = TOUCH as f32;
    if done < touch {
        let fall = 1.0 - (done / touch).powi(2);
        held_pose(part, fall, fall.sqrt(), seed)
    } else {
        let u = (done - touch) / (1.0 - touch);
        held_pose(part, 0.08 * (u * std::f32::consts::PI).sin(), 0.0, seed)
    }
}

/// A part held over its place: `lift` and `lean` 1 is how it is held while it grows.
fn held_pose(part: &plan::Part, lift: f32, lean: f32, seed: u32) -> Mat4 {
    let height = (part.hi.y - part.lo.y).clamp(0.0, 3.0);
    let up = (0.35 + 0.1 * height) * lift;
    // A small lean about a level axis: less for a wide part, whose edge would swing.
    let wide = (part.hi.x - part.lo.x).max(part.hi.z - part.lo.z).max(0.5);
    let turn = (seed.wrapping_mul(2_654_435_761) >> 16) as f32 / 65536.0 * std::f32::consts::TAU;
    let (s, c) = ((0.16 / wide).min(0.12) * lean * 0.5).sin_cos();
    let rot = Quat::new(c, turn.cos() * s, 0.0, turn.sin() * s);
    let middle = (part.lo + part.hi).scale(0.5);
    let foot = Vec3::new(middle.x, part.lo.y, middle.z);
    Mat4::from_translation_rotation(Vec3::new(foot.x, foot.y + up, foot.z), rot)
        * Mat4::from_translation(foot.scale(-1.0))
}

/// A hidden mesh of the plan with every part away, in the body's own scene materials.
fn new_mesh(
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
    kind: u8,
    plan: &BuildPlan,
    body: usize,
) -> Option<(usize, usize)> {
    let materials: Vec<usize> = scene
        .meshes
        .get(body)?
        .submeshes
        .iter()
        .map(|sm| sm.material)
        .collect();
    let mut submeshes = plan.submeshes.clone();
    for sm in &mut submeshes {
        sm.material = *materials.get(sm.material)?;
    }
    let mut vertices = plan.vertices.clone();
    put_away(&mut vertices, plan);
    scene.meshes.push(
        Mesh {
            name: format!("buildup {kind}"),
            vertices,
            indices: plan.indices.clone(),
            submeshes,
            skin: None,
        }
        .into(),
    );
    let mesh = scene.meshes.len() - 1;
    scene.push_node(Node {
        mesh,
        transform: hidden_transform(),
        kind: NodeKind::Debris,
        label: "buildup pool".into(),
        skinned: false,
    });
    base_transforms.push(hidden_transform());
    Some((mesh, scene.nodes.len() - 1))
}

fn put_away(vertices: &mut [Vertex], plan: &BuildPlan) {
    let drawn = plan
        .parts
        .last()
        .map_or(0, |p| p.first_vertex + p.vertex_count);
    for v in vertices.iter_mut().take(drawn) {
        *v = AWAY;
    }
}

fn clear_mesh(scene: &mut Scene, mesh: usize, plan: &BuildPlan) {
    if let Some(m) = scene.meshes.get_mut(mesh).map(Arc::make_mut) {
        put_away(&mut m.vertices, plan);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::scene::{Material, SubMeshRange};

    /// Six blocks on top of each other, one unit high each.
    fn stack() -> (Scene, Vec<Mat4>) {
        let mut mesh = Mesh {
            name: "stack".into(),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        for level in 0..6 {
            let y = level as f32 * 1.02;
            let base = mesh.vertices.len() as u32;
            for i in 0..8 {
                let at = |bit: usize| if i & bit == 0 { 0.0 } else { 1.0 };
                mesh.vertices.push(Vertex {
                    position: [at(1) * 2.0, y + at(2), at(4) * 2.0],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                });
            }
            for q in [
                [0, 1, 3, 2],
                [4, 5, 7, 6],
                [0, 1, 5, 4],
                [2, 3, 7, 6],
                [0, 2, 6, 4],
                [1, 3, 7, 5],
            ] {
                for k in [0, 1, 2, 0, 2, 3] {
                    mesh.indices.push(base + q[k]);
                }
            }
        }
        mesh.submeshes.push(SubMeshRange {
            first_index: 0,
            index_count: mesh.indices.len(),
            material: 0,
        });
        let mut scene = Scene::empty();
        scene.materials.push(Material::flat(None, [1.0; 4]));
        scene.meshes.push(mesh.into());
        scene.push_node(Node {
            mesh: 0,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: "building 4 at 1,1".into(),
            skinned: false,
        });
        (scene, vec![Mat4::IDENTITY])
    }

    struct Rig {
        fx: BuildUpFx,
        scene: Scene,
        base: Vec<Mat4>,
    }

    impl Rig {
        fn new() -> Rig {
            let (scene, base) = stack();
            Rig {
                fx: BuildUpFx::default(),
                scene,
                base,
            }
        }

        fn at(&mut self, progress: f32, now: f64) -> bool {
            let state = SiteState {
                id: 9,
                kind: 4,
                base: Mat4::IDENTITY,
                body: 0,
                progress,
            };
            let mut shown = self.fx.site(&mut self.scene, &mut self.base, &state, now).0;
            for job in self.fx.take_wanted() {
                let (scene, base) = (&mut self.scene, &mut self.base);
                assert!(!shown, "drawn in parts before the kind was cut");
                self.fx.adopt(
                    scene,
                    base,
                    job.kind(),
                    job.run(None),
                    Some(job.body()),
                    now,
                );
                self.fx.uploaded();
                shown = self.fx.site(scene, base, &state, now).0;
            }
            self.fx.updates(&mut self.scene, now);
            shown
        }

        /// What the site's mesh draws, from the scene's own copy.
        fn drawn(&self) -> Vec<Vertex> {
            let site = &self.fx.sites[&9];
            self.scene.meshes[site.mesh].vertices.clone()
        }
    }

    /// A site first seen at 60 % (a loaded save) looks like one built up to 60 % and left alone:
    /// the easing and the settling are gone when the work rests.
    #[test]
    fn a_jump_to_a_state_equals_building_up_to_it() {
        let mut slow = Rig::new();
        for k in 0..=600 {
            assert!(slow.at(k as f32 / 1000.0, f64::from(k) * 0.05));
        }
        slow.at(0.6, 40.0);
        let mut jumped = Rig::new();
        assert!(jumped.at(0.6, 3.0));
        assert_eq!(slow.drawn(), jumped.drawn());
        let states = jumped.fx.states(3.0);
        assert_eq!(states.len(), 1);
        assert!(states[0].1 > 0 && states[0].1 < states[0].2 && states[0].3 == 0);
    }

    /// A paused game (the clock stands) draws the same thing again and again; when the work
    /// stops, what is in the air is put down and nothing moves any more.
    #[test]
    fn a_stopped_site_comes_to_rest() {
        let mut rig = Rig::new();
        rig.at(0.0, 0.0);
        rig.at(0.1, 1.0);
        rig.at(0.1, 1.5);
        assert_eq!(rig.fx.states(1.5)[0].3, 1, "grows");
        let there = rig.drawn();
        rig.at(0.1, 1.5);
        assert_eq!(there, rig.drawn(), "paused");
        rig.at(0.1, 1.1 + EASE + HOLD);
        let rest = rig.drawn();
        assert_ne!(there, rest);
        let low = |v: &[Vertex]| v.iter().map(|v| v.position[1]).fold(f32::MAX, f32::min);
        assert_eq!(low(&rest), 0.0, "put down");
        assert!(rig.fx.updates(&mut rig.scene, 50.0).is_empty(), "at rest");
    }

    /// When the work is done and the last part lies, the parts are the building's own surface and
    /// its body takes over; a building that stood when it was first seen is never cut up.
    #[test]
    fn a_finished_site_is_its_own_body_again() {
        let mut rig = Rig::new();
        rig.at(0.95, 0.0);
        let first = rig.at(1.0, 10.0);
        assert!(first, "the last parts are still coming down");
        rig.fx.updates(&mut rig.scene, 30.0);
        let plan = Arc::clone(&rig.fx.kinds[&4].as_ref().unwrap().plan);
        assert_eq!(rig.drawn(), plan.vertices, "every part whole in its place");
        assert!(!rig.at(1.0, 30.0));
        assert!(!rig.fx.draws(9));
        assert!(!Rig::new().at(1.0, 0.0));
    }

    /// The next site of the kind takes the pooled mesh, cleared of the last one's parts.
    #[test]
    fn a_pooled_mesh_starts_empty() {
        let mut rig = Rig::new();
        rig.at(0.5, 0.0);
        rig.at(1.0, 10.0);
        rig.at(1.0, 30.0);
        let meshes = rig.scene.meshes.len();
        let state = SiteState {
            id: 9,
            kind: 4,
            base: Mat4::IDENTITY,
            body: 0,
            progress: 0.0,
        };
        rig.fx.site(&mut rig.scene, &mut rig.base, &state, 31.0);
        assert_eq!(rig.scene.meshes.len(), meshes);
        // The renderer still holds the old parts: they are written away.
        let sent: usize = rig
            .fx
            .updates(&mut rig.scene, 31.0)
            .iter()
            .map(|u| u.vertices.len())
            .sum();
        assert!(sent > 0);
        let drawn = rig.drawn();
        assert!(drawn[..sent].iter().all(|v| *v == AWAY));
    }

    /// Six sites of one kind at once, finished, and six more: the second wave takes the meshes and
    /// nodes of the first, however many there were (PERF-01-R27-perf207-1).
    #[test]
    fn a_second_wave_of_sites_makes_no_new_meshes() {
        let mut rig = Rig::new();
        // The kind is cut by the first site.
        rig.at(0.5, 0.0);
        let mut wave = |first: u16, now: f64| {
            for id in first..first + 6 {
                let state = SiteState {
                    id,
                    kind: 4,
                    base: Mat4::IDENTITY,
                    body: 0,
                    progress: 0.5,
                };
                rig.fx.site(&mut rig.scene, &mut rig.base, &state, now);
                assert!(rig.fx.draws(id), "site {id} is a site");
            }
            let held = (rig.scene.meshes.len(), rig.scene.nodes.len());
            let meshes: std::collections::BTreeSet<usize> =
                rig.fx.sites.values().map(|s| s.mesh).collect();
            assert_eq!(meshes.len(), rig.fx.sites.len(), "one mesh a site");
            rig.fx.retain(&mut rig.scene, &mut rig.base, |id| id == 9);
            held
        };
        let first = wave(20, 1.0);
        let second = wave(40, 2.0);
        assert_eq!(first, second);
    }
}
