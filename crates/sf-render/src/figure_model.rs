// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure model: its skinned meshes, materials, clips, and the CPU skinning that poses it.
//!
//! The live view re-poses a figure's vertex buffer only when its clip frame or facing changes
//! ([`FigureModel::pose`]); the result is already in renderer space (y up) and rotated to face
//! the figure's heading, so the node's transform is a plain translation.

use crate::anim::Animation;
use crate::art::{Art, Mount, Recipe};
use crate::error::R;
use crate::figure_anim::{ClipKind, Grip};
use crate::math::{Mat4, Vec3};
use crate::movie_library::{self, Blow, MovieLibrary, PlayMode};
use crate::scene::{
    Material, Mesh, Skeleton, SkinBinding, SkinVertex, SubMeshRange, TextureData, Vertex,
};
use crate::skinning::{SkinPose, SkinSource};
use sf_game::handlers::SpecialBlow;
use std::collections::BTreeMap;
use std::sync::Arc;
/// The angle, about the game-space vertical axis, between a mesh's forward axis and game +x.
/// (Measured: the bind-pose toes of the hero's legs mesh point to -y.)
pub const MESH_FORWARD_YAW: f32 = -std::f32::consts::FRAC_PI_2;

/// What is laid on a figure after the clip has posed the mesh (ours). A corpse's rest: the body
/// rolls about its own long axis and is grounded (FIG-JOB-14, no longer drawn), or slides, follows
/// the ground's height and leans with its slope (a ragdoll, H9; the original's body by half of it,
/// FIG-JOB-62). Any figure's own size: `grow`
/// ([`crate::figure_look`]). The default draws the plain pose.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RestPose {
    /// The roll about the horizontal axis the drawn yaw points along, radians.
    pub roll: f32,
    /// The slide in renderer space (metres), x and z.
    pub slide: [f32; 2],
    /// Move the lowest vertex to y = 0 so nothing goes through the ground.
    pub ground: bool,
    /// A lift above the ground, metres, laid after the grounding: the hop of a ragdoll thrown by
    /// the killing blow (H9, ours). Zero for the plain rest pose.
    pub lift: f32,
    /// The rise per metre along renderer x and z of the plane the body leans with, so that one on a
    /// hillside lies on it instead of half in it. Zero stands upright.
    pub slope: [f32; 2],
    /// The figure's size over its model's, less 1.
    pub grow: f32,
}

/// A bone an effect hangs on, as the engine finds it in a skeleton (EFFECT-01-08, 0x008B6930):
/// by a name matched at the end of a bone's own name (`Bip01 Head` for `Head`, 0x007D9510), or -
/// for the one positional bone, `kDrwBoneCrown` - by the bone that follows a named one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoneLookup<'a> {
    /// The bone whose name ends with this text, case-insensitively.
    Name(&'a str),
    /// The bone **after** the one whose name ends with this text, in the skeleton's own order:
    /// the engine adds one to the index its name lookup found (0x008B6930).
    After(&'a str),
}

impl<'a> BoneLookup<'a> {
    /// The text a skeleton's bone names are matched against.
    pub fn name(&self) -> &'a str {
        match self {
            BoneLookup::Name(name) | BoneLookup::After(name) => name,
        }
    }

    /// The index of the bone this lookup names among a skeleton's `names` (0x008B6930): the first
    /// bone whose name ends with [`BoneLookup::name`] (`Bip01 Head` for `Head`), or for
    /// [`BoneLookup::After`] the next bone in the skeleton's order. `None` when no bone carries
    /// the name, or when nothing follows it (the engine reads the next array entry there; ours
    /// takes the miss, which an anchor answers with its height share).
    pub fn index_in<'s>(&self, names: impl IntoIterator<Item = &'s str>) -> Option<usize> {
        let want = self.name();
        let mut names = names.into_iter();
        let found = names.position(|name| {
            name.get(name.len().saturating_sub(want.len())..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(want))
        })?;
        match self {
            BoneLookup::Name(_) => Some(found),
            BoneLookup::After(_) => names.next().map(|_| found + 1),
        }
    }
}

struct Part {
    /// The mesh the part was loaded from (cloth reads which parts are robes).
    stem: String,
    /// Where a refined part's vertices lie on the shipped file's polygons (RENDER-10).
    file: Option<Arc<crate::cloth::FileTable>>,
    /// This part's vertices in the combined mesh.
    range: std::ops::Range<usize>,
    skin: Option<Vec<SkinVertex>>,
    skeleton: Skeleton,
    reference_inverse: Vec<Mat4>,
    /// A rigid item whose mount bone the body lacks: drawn at the figure's own frame raised
    /// 3.0 m up (0x007DADE0's negative-bone branch), not on a bone and not reference-scaled.
    free: bool,
    /// The first part with the same skeleton and reference (its own index when none came
    /// before): a pose composes each rig once (ours, perf4-r40; the equipment hangs on a clone
    /// of the body's skeleton and the body parts ship identical `.bor`s).
    rig: usize,
    /// The part's **own** movie (RENDER-01-31): a building row lists its moving sub-meshes
    /// (`_crane`, `_saw`, `_ramp`, `_box`) next to the still ones, each with its own `.bob`.
    /// `None` for a figure part and for an object posed through the model's state clip.
    clip: Option<Animation>,
    /// An object part's **normal source** per vertex (in-part index), when the part is skinned
    /// by skinned-vertex numbers: every vertex of one number takes the skinned normal of that
    /// number's **last** vertex. The engine's skin keeps one entry per number, filled from the
    /// mesh's vertices in order (the last write wins, VCA_Skin::SetMesh 0x00AD7EC0), and writes
    /// that entry's posed position and normal back to each vertex of the number
    /// (VCA_Skin::ComputeAnimatedMesh 0x00AD7220). Positions of one number never differ in the
    /// shipped objects (measured, round 48); normals do at hard edges. `None` for figures.
    normal_from: Option<Vec<u32>>,
}

/// One submesh's material block of a `.msb`, kept until the model's textures are loaded.
struct MsbSubmeshMaterial {
    name: Option<String>,
    texture: Option<String>,
    raw: Vec<u8>,
}

/// The rig index of a part about to be pushed after `parts`.
fn rig_of(parts: &[Part], skeleton: &Skeleton, reference_inverse: &[Mat4]) -> usize {
    parts
        .iter()
        .find(|p| p.skeleton == *skeleton && p.reference_inverse == reference_inverse)
        .map_or(parts.len(), |p| p.rig)
}

/// [`rig_of`] for the parts a [`FigurePlan`] holds before they become [`Part`]s.
fn rig_of_planned(parts: &[PlannedPart], skeleton: &Skeleton, reference_inverse: &[Mat4]) -> usize {
    parts
        .iter()
        .find(|p| p.skeleton == *skeleton && p.reference_inverse == reference_inverse)
        .map_or(parts.len(), |p| p.rig)
}

/// A figure's poseable model.
pub struct FigureModel {
    pub name: String,
    /// The bind-pose mesh, in mesh space, all parts concatenated.
    pub mesh: Mesh,
    pub materials: Vec<Material>,
    pub textures: Vec<TextureData>,
    /// The file stem of each entry of `textures`, kept after the live scene takes the textures:
    /// a portrait reloads them by name ([FigureModel::reload_textures]).
    pub texture_files: Vec<String>,
    parts: Vec<Part>,
    /// The parts that are a carried good: `(good byte, part index)`. All but the carried one are
    /// collapsed by [`FigureModel::pose_blended_carry`].
    carry_parts: Vec<(u8, usize)>,
    clips: BTreeMap<ClipKind, Animation>,
    /// The further variants of a movie the library registers several of
    /// ([`ClipKind::variants_for`]): variant `n >= 1` is `variants[kind][n - 1]`; variant 0 is
    /// `clips[kind]`. Only the variants that ship are kept, in the library's order.
    variants: BTreeMap<ClipKind, Vec<Animation>>,
    /// The movies carried over from another library (ours, [`crate::carried_clip`]): further
    /// variants after the library's own, chosen with the variety of figures on
    /// ([`crate::figure_look::enabled`]). Shared by the library's models, empty until made.
    carried: crate::art::CarriedClips,
    /// The movies the figure's library registers and what its hands hold: which blow, shot, cast
    /// or load movie it plays ([`crate::movie_library`]). `None` when the script knows no library
    /// of the name (a bare mesh); such a model plays the clips its files are named after.
    library: Option<Arc<MovieLibrary>>,
    grip: Grip,
    /// The figure library the clips come from (`recipe.animset`): which `walkcycle` row applies
    /// (`figure_anim::walk_cycle`).
    animset: String,
    /// The figure's uniform size factor (the creature row's `Scaling` percent / 100), applied
    /// about the feet by [`FigureModel::pose`]. 1.0 unless [`FigureModel::with_scale`] sets it.
    scale: f32,
    /// The yaw the mesh is authored facing, taken off the pose's yaw: a figure's meshes face game
    /// +y ([`MESH_FORWARD_YAW`], the toes' measurement), a map object's mesh is authored in its
    /// own frame and takes no facing at all (0). RENDER-01-31.
    facing: f32,
    /// The bind mesh and skin binding the GPU skins from, made on the first GPU pose.
    skin_source: std::sync::OnceLock<Arc<SkinSource>>,
    /// The model's cloth (capes, robe skirts), made on the first pose with the setting on.
    cloth: std::sync::OnceLock<Option<Arc<crate::cloth::ClothSource>>>,
    /// The bind mesh's box, measured once ([`FigureModel::size`] and [`FigureModel::height`] are
    /// read per figure per frame by the effects' anchors).
    bounds: std::sync::OnceLock<Option<(Vec3, Vec3)>>,
    /// face2-ingame (FACE-02-20): the head asset appended to the mesh, when one exists for a
    /// part ([`crate::face_head`]).
    face_head: Option<Arc<crate::face_head::FaceHead>>,
    /// The recipe's [`Recipe::additional_skins`]: the figure is drawn as a hero body, which the
    /// detail view frames with the fixed hero window (0x00A31E20, UI-01-119).
    pub additional_skins: bool,
    /// The equipment items the model wears as rigid meshes ([`FigureModel::held_frames`]).
    held: Vec<HeldItem>,
}

/// The names of a model's textures in index order, from the name -> index map the build kept.
fn texture_names_of(texture_of: &BTreeMap<String, usize>) -> Vec<String> {
    let mut named: Vec<(usize, String)> = texture_of.iter().map(|(n, i)| (*i, n.clone())).collect();
    named.sort();
    named.into_iter().map(|(_, n)| n).collect()
}

/// The generated normal map of a worn equipment texture (ours, `RENDER-01-R36-reliefeq59-1`):
/// its index in the model's texture list, appended once per texture name (`loaded` keeps them).
/// `None` when the Surface relief row is Off - nothing is read or appended, so the model is
/// exactly the one it was - or when the HD tier holds no `<name>_n.ktx2` for the texture.
fn equipment_normal(
    art: &Art,
    name: Option<&str>,
    textures: &mut Vec<TextureData>,
    loaded: &mut BTreeMap<String, usize>,
) -> Option<usize> {
    if !crate::devtweak::normal_maps_on() {
        return None;
    }
    let name = name?;
    if let Some(at) = loaded.get(name) {
        return Some(*at);
    }
    let data = art.normal_texture(name)?;
    textures.push(data);
    let at = textures.len() - 1;
    loaded.insert(name.to_string(), at);
    Some(at)
}

impl FigureModel {
    /// The model's textures again, read by name from `art` (the live scene took the model's own
    /// copies, perf-r44): what a portrait draws with. An entry that does not load is skipped,
    /// so a position is `texture_files`' only while every file loads.
    pub fn reload_textures(&self, art: &Art) -> Vec<Option<TextureData>> {
        self.texture_files
            .iter()
            .map(|n| match &self.face_head {
                Some(head) if n.starts_with(crate::face_head::TEXTURE_PREFIX) => head.texture(n),
                _ => art.texture(n),
            })
            .collect()
    }

    /// The names of the texture files the model draws, in index order.
    pub fn texture_files(&self) -> &[String] {
        &self.texture_files
    }

    /// Load the model a recipe names.
    pub fn load(art: &Art, recipe: &Recipe) -> R<FigureModel> {
        FigurePlan::of(art, recipe).build(art)
    }

    /// The texture files the model of `recipe` draws, in the order it asks for them (PERF-01,
    /// perf-r44): what a build reads ahead of itself. The files the model is made of (its
    /// meshes, rigs and clips) are read here too, but they are small next to a curated HD
    /// texture; the texture names are the ones [`FigureModel::load`] will ask for.
    pub fn texture_names(art: &Art, recipe: &Recipe) -> Vec<String> {
        // The clips name no texture: only the parts are read (perf-r68; the clips and their
        // variants were most of a read-ahead's parse).
        FigurePlan::parts_of(art, recipe).2
    }
}

/// A figure model's files, read and parsed, before its textures are loaded: the body parts
/// first, then the rigid equipment hung on the body's bones, then the goods a worker can carry
/// (all hidden until one is). An attachment carries its item's chunk-2015 `WeaponMaterial`
/// (RENDER-01-24); body parts and goods have no column.
///
/// The split exists so a scene build can read a figure's texture files ahead of the model that
/// draws them ([`FigureModel::texture_names`]); [`FigureModel::load`] is the two steps in one.
struct FigurePlan {
    name: String,
    parts: Vec<PlannedPart>,
    carry_parts: Vec<(u8, usize)>,
    clips: BTreeMap<ClipKind, Animation>,
    variants: BTreeMap<ClipKind, Vec<Animation>>,
    carried: crate::art::CarriedClips,
    library: Option<Arc<MovieLibrary>>,
    grip: Grip,
    animset: String,
    additional_skins: bool,
}

/// One part of a [`FigurePlan`]: its mesh and skin binding, its rig, and the material blocks
/// its submeshes draw with.
struct PlannedPart {
    stem: String,
    /// [`Part::file`].
    file: Option<Arc<crate::cloth::FileTable>>,
    mesh: Mesh,
    /// The item's chunk-2015 `WeaponMaterial` (RENDER-01-24), 0 for a body part or a good.
    weapon_material: u16,
    skeleton: Skeleton,
    reference_inverse: Vec<Mat4>,
    rig: usize,
    materials: Vec<MsbSubmeshMaterial>,
    /// The body bone a rigid mesh hangs on, or that the body lacks it (`Free`; 0x007DADE0's
    /// negative-bone branch); `None` for a body part.
    mounting: Option<HeldMount>,
    /// The equipment item a rigid mesh is worn for ([`FigureModel::held_frames`]).
    held: Option<HeldItem>,
}

/// Where a rigid equipment mesh hangs (0x007DC5C0 / 0x007DADE0).
#[derive(Clone, Copy, Debug, PartialEq)]
enum HeldMount {
    /// The bone 0x007DC5C0 found by its name suffix.
    Bone(usize),
    /// No bone carries the slot's suffix (the slot's bone index stays -1): the engine takes its
    /// negative-bone branch, drawing the item in the caller's figure matrix with the matrix's
    /// translation Z raised by 3.0.
    Free,
}

/// One rigid equipment mesh a model wears: its `sql_item` id, the body bone it hangs on and its
/// own scale about that bone's anchor (FIG-STAT-T4 rule 6). The engine draws the item's equipment
/// object in that slot frame, and the effects `object_equipment_init.lua`'s `AttachEffect` hangs
/// on the object (`ElementSubObject`) draw in it too: a staff's sparks at its head (lights21).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldItem {
    pub item: u16,
    mount: HeldMount,
    scale: f32,
}

/// One part to load in [`FigurePlan::of`]: its mesh stem, the bone it hangs on (`None` for a
/// body part), the good byte it is hidden until (`None` but for a carried good), its item's
/// `WeaponMaterial`, and its own scale about its bone anchor (FIG-STAT-T4 rule 6).
struct PlannedStem<'a> {
    stem: &'a String,
    /// The item an attachment is worn for: its effects hang in the mesh's frame.
    item: Option<u16>,
    mount: Option<Mount>,
    good: Option<u8>,
    weapon_material: u16,
    scale: f32,
}

impl FigurePlan {
    /// Read and parse the recipe's files (no texture is read).
    fn of(art: &Art, recipe: &Recipe) -> FigurePlan {
        let (parts, carry_parts, _) = FigurePlan::parts_of(art, recipe);
        let library = art.movie_library(&recipe.animset);
        let (clips, variants) = FigurePlan::clips_of(art, recipe, library.as_deref());
        FigurePlan {
            name: recipe.meshes.join("+"),
            parts,
            carry_parts,
            clips,
            variants,
            carried: art.carried_clips(&recipe.animset),
            library,
            grip: recipe.grip,
            animset: recipe.animset.clone(),
            additional_skins: recipe.additional_skins,
        }
    }

    /// The recipe's parts, the carried goods' part indices and the texture files the parts
    /// draw, first use first, distinct.
    #[allow(clippy::type_complexity)]
    fn parts_of(art: &Art, recipe: &Recipe) -> (Vec<PlannedPart>, Vec<(u8, usize)>, Vec<String>) {
        let mut parts: Vec<PlannedPart> = Vec::new();
        let mut carry_parts: Vec<(u8, usize)> = Vec::new();
        let mut texture_names: Vec<String> = Vec::new();
        // (stem, mount, good, weapon material, the part's own scale about its bone anchor).
        // The body's parts and the goods draw at the body's size; a rigid equipment mesh is
        // normalised from its item's registered reference to the body's (`0x007DADE0`, the
        // `fdivr` at `0x007DAF03`: body_reference / item_reference, FIG-STAT-T4 rule 6).
        let body_scale = f32::from(recipe.body_scale.max(1));
        let stems: Vec<PlannedStem<'_>> = recipe
            .meshes
            .iter()
            .map(|m| PlannedStem {
                stem: m,
                item: None,
                mount: None,
                good: None,
                weapon_material: 0,
                scale: 1.0,
            })
            .chain(recipe.attachments.iter().map(|a| PlannedStem {
                stem: &a.mesh,
                item: Some(a.item),
                mount: Some(a.mount),
                good: None,
                weapon_material: a.weapon_material,
                scale: body_scale / f32::from(a.item_scale.max(1)),
            }))
            .chain(recipe.carry.iter().map(|c| PlannedStem {
                stem: &c.mesh,
                item: None,
                mount: Some(c.mount),
                good: Some(c.good),
                weapon_material: 0,
                scale: 1.0,
            }))
            .collect();
        for PlannedStem {
            stem,
            item,
            mount,
            good,
            weapon_material,
            scale,
        } in stems
        {
            // A part whose mesh does not load is skipped, as it always was.
            let Some(mut part) = FigurePlan::part(
                art,
                &parts,
                stem,
                mount,
                weapon_material,
                scale,
                &mut texture_names,
            ) else {
                continue;
            };
            // The item's equipment object draws its effects in the rigid mesh's frame: the hook
            // bone, scaled about its anchor like the mesh (lights21). A free item (a missing
            // bone) is not reference-scaled (0x007DADE0's negative branch).
            if let (Some(item), Some(mounting)) = (item, part.mounting) {
                let scale = match mounting {
                    HeldMount::Bone(_) => scale,
                    HeldMount::Free => 1.0,
                };
                part.held = Some(HeldItem {
                    item,
                    mount: mounting,
                    scale,
                });
            }
            parts.push(part);
            if let Some(good) = good {
                carry_parts.push((good, parts.len() - 1));
            }
        }
        (parts, carry_parts, texture_names)
    }

    /// The recipe's clips and their further variants.
    #[allow(clippy::type_complexity)]
    fn clips_of(
        art: &Art,
        recipe: &Recipe,
        library: Option<&MovieLibrary>,
    ) -> (
        BTreeMap<ClipKind, Animation>,
        BTreeMap<ClipKind, Vec<Animation>>,
    ) {
        // A library's `base_name` is not always its key (`figure_animal_cattle` registers its
        // movies as `figure_animal_cattle_normal_*`), so the `_normal` set is tried too. A
        // recipe without an animset contributes nothing: its `_normal` namesake is a lookup
        // with an empty figure name (`animation/_normal_work_sawmill.bob`) that no library
        // ships (LOG-MISSES).
        let normal = format!("{}_normal", recipe.animset);
        let mut bases: Vec<&str> = Vec::new();
        if !recipe.animset.is_empty() {
            bases.push(recipe.animset.as_str());
            bases.push(normal.as_str());
        }
        bases.extend(recipe.meshes.iter().map(String::as_str));
        // The kinds the library's own rows answer (below).
        let by_row = |kind: ClipKind| library.is_some() && kind.by_library();
        let mut clips = BTreeMap::new();
        for kind in ClipKind::ALL {
            if by_row(kind) {
                continue;
            }
            if let Some(clip) = art.clip_for(&bases, kind, recipe.grip) {
                clips.insert(kind, clip);
            }
        }
        if clips.is_empty() {
            // LOG-MISSES: the candidate misses above are the lookup's normal answers (the
            // engine's non-strict library candidates, most of which a set does not ship);
            // the one line a figure owes is this one, when not one candidate shipped.
            let named = recipe
                .meshes
                .first()
                .map(String::as_str)
                .unwrap_or(&recipe.animset);
            crate::art::log_once(
                &format!("clips:{named}"),
                &format!(
                    "sf-render: {named}: no clip ships under any of its bases ({})",
                    bases.join(", ")
                ),
            );
        }
        // A movie's variants (0x008AEB10 registers each shipped name of the list as one): the
        // first base that ships any of them is the library; its first shipped variant is the
        // clip above, the others follow in the list's order.
        let mut variants = BTreeMap::new();
        for kind in ClipKind::ALL {
            if by_row(kind) {
                continue;
            }
            for base in bases.iter().filter(|b| !b.is_empty()) {
                let shipped: Vec<Animation> = art.variant_clips(base, kind);
                if shipped.is_empty() {
                    continue;
                }
                if shipped.len() > 1 {
                    variants.insert(kind, shipped.into_iter().skip(1).collect());
                }
                break;
            }
        }
        // The blows, shots, casts, hurts and loads as the library registers them. A row it lacks is
        // left out: the engine's lookup ends in the idle, and so does [`FigureModel::clip`].
        if let Some(library) = library {
            let rows = library.reachable(recipe.grip).into_iter();
            let whole = ClipKind::ALL.into_iter().filter(|k| k.by_library());
            for kind in rows.map(ClipKind::Movie).chain(whole) {
                let mut movies = library
                    .row_of(kind)
                    .map(|row| art.row_clips(row))
                    .unwrap_or_default()
                    .into_iter();
                if let Some(first) = movies.next() {
                    clips.insert(kind, first);
                }
                let more: Vec<Animation> = movies.collect();
                if !more.is_empty() {
                    variants.insert(kind, more);
                }
            }
        }
        (clips, variants)
    }

    /// One part of the model: its mesh, rig and material blocks, and the texture files it
    /// draws (appended to `texture_names`). `scale` is the part's own factor about its bone
    /// anchor (1.0 for body parts and goods; an attachment's `body_reference/item_reference`,
    /// FIG-STAT-T4 rule 6).
    fn part(
        art: &Art,
        parts: &[PlannedPart],
        stem: &str,
        mount: Option<Mount>,
        weapon_material: u16,
        scale: f32,
        texture_names: &mut Vec<String>,
    ) -> Option<PlannedPart> {
        // The bone a rigid mesh hangs on, and the body it hangs on. A rigid item whose body
        // lacks the named bone stays in the engine's slot table with bone index -1 (0x007DC5C0
        // leaves it; the drawable figure ctor 0x007D8530 seeds every slot with -1), and
        // 0x007DADE0's negative branch draws it in the caller's figure matrix with the
        // translation raised 3.0 in Z (`fStack_e0 = param_2[5] + 3.0`), without the bone frame
        // and without the body/item reference scaling.
        let rigid = mount.is_some();
        enum Hook {
            Bone {
                bone: usize,
                skeleton: Skeleton,
                reference_inverse: Vec<Mat4>,
            },
            Free,
        }
        let hook = match mount {
            None => None,
            Some(mount) => {
                let suffix = mount.bone_suffix().to_ascii_lowercase();
                let found = parts
                    .iter()
                    .find(|p| !p.skeleton.bones.is_empty())
                    .and_then(|body| {
                        let bone = body
                            .skeleton
                            .bones
                            .iter()
                            .position(|b| b.name.to_ascii_lowercase().ends_with(&suffix))?;
                        Some(Hook::Bone {
                            bone,
                            skeleton: body.skeleton.clone(),
                            reference_inverse: body.reference_inverse.clone(),
                        })
                    });
                Some(found.unwrap_or(Hook::Free))
            }
        };
        let mounting = match &hook {
            Some(Hook::Bone { bone, .. }) => Some(HeldMount::Bone(*bone)),
            Some(Hook::Free) => Some(HeldMount::Free),
            None => None,
        };
        let msb_path = if !rigid && art.exists(&format!("skinning/b20/{stem}.msb")) {
            format!("skinning/b20/{stem}.msb")
        } else {
            format!("mesh/{stem}.msb")
        };
        let doc = art.msb(&msb_path)?;
        let free_skeleton = || Skeleton {
            bones: vec![crate::scene::SkeletonBone {
                index: 0,
                name: "free".to_string(),
                id: Some(0),
                parent: None,
                reference_position: Vec3::ZERO,
                reference_rotation: crate::math::Quat::IDENTITY,
            }],
        };
        let skeleton = match &hook {
            Some(Hook::Bone { skeleton, .. }) => skeleton.clone(),
            Some(Hook::Free) => free_skeleton(),
            None => art
                .bor(&format!("animation/{stem}.bor"))
                .map(|b| Skeleton::from_bor(&b))
                .unwrap_or(Skeleton { bones: Vec::new() }),
        };
        let binding = if rigid {
            None
        } else {
            art.bsi(&format!("skinning/b20/{stem}.bsi"))
                .and_then(|b| SkinBinding::from_bsi(&b, doc.submesh_count()).ok())
        };
        // `hd_models` (ASSETS-03-9): the refined mesh when it fits, else the shipped one.
        let mut file = None;
        let (mut part_mesh, _gap) = match (&binding, skeleton.bones.is_empty()) {
            (Some(binding), false) => {
                if art.is_head_mesh(stem) {
                    // FACE-02-44: the refined face stays under the hair the shipped one is under.
                    crate::hd_models::skinned_head_mesh(stem, &doc, &skeleton, || {
                        Mesh::from_msb(&doc, stem.to_string(), Some((binding, &skeleton))).0
                    })
                } else {
                    crate::hd_models::skinned_mesh(stem, &doc, &skeleton)
                }
                .inspect(|_| file = crate::hd_models::file_polygons(stem).map(Arc::new))
                .map(|m| (m, None))
                .unwrap_or_else(|| {
                    Mesh::from_msb(&doc, stem.to_string(), Some((binding, &skeleton)))
                })
            }
            _ => crate::hd_models::static_mesh(stem, &doc)
                .map(|m| (m, None))
                .unwrap_or_else(|| Mesh::from_msb(&doc, stem.to_string(), None)),
        };
        match &hook {
            Some(Hook::Bone { bone, .. }) => {
                // A rigid mesh is authored in its bone's frame: put it where the bone stands in
                // the bind pose and skin every vertex wholly to that bone. The mesh-space origin
                // is the bone's anchor, so the part's own scale (the engine scales the slot
                // matrix's 3x3 about the anchor's translation, `0x007DADE0`) is a plain multiply
                // here, before the bone's transform.
                let scaled = scale.is_finite() && scale > 0.0 && (scale - 1.0).abs() > 1e-6;
                if scaled {
                    for v in &mut part_mesh.vertices {
                        v.position = v.position.map(|c| c * scale);
                    }
                }
                let at = skeleton.world_reference().get(*bone).copied();
                if let Some(at) = at {
                    for v in &mut part_mesh.vertices {
                        v.position = at.transform_point(Vec3::from_array(v.position)).to_array();
                        v.normal = at
                            .transform_vector(Vec3::from_array(v.normal))
                            .normalize_or(Vec3::Y)
                            .to_array();
                    }
                }
                part_mesh.skin = Some(vec![
                    SkinVertex {
                        bone: [*bone as u32, 0, 0, 0],
                        weight: [1.0, 0.0, 0.0, 0.0],
                    };
                    part_mesh.vertices.len()
                ]);
            }
            Some(Hook::Free) => {
                // 0x007DADE0's negative-bone branch: the mesh stays in its own coordinates
                // (no bone, no reference scaling); one synthetic bone carries the +3.0 Z lift in
                // the pose's rig matrices (so both the CPU pose and the GPU skinning apply it).
                part_mesh.skin = Some(vec![
                    SkinVertex {
                        bone: [0, 0, 0, 0],
                        weight: [1.0, 0.0, 0.0, 0.0],
                    };
                    part_mesh.vertices.len()
                ]);
            }
            None => {}
        }
        if let Some(mut skin) = part_mesh.skin.take() {
            // Nested layers that pass through each other when posed (layer_fix; Rohen).
            crate::layer_fix::apply_to_part(stem, &mut part_mesh, &mut skin);
            part_mesh.skin = Some(skin);
        }
        let mut materials: Vec<MsbSubmeshMaterial> = Vec::with_capacity(doc.submeshes.len());
        for sm in &doc.submeshes {
            let texture = sm.material_texture_name();
            if let Some(name) = texture
                .as_deref()
                .filter(|n| !texture_names.iter().any(|t| t == n))
            {
                texture_names.push(name.to_string());
            }
            materials.push(MsbSubmeshMaterial {
                name: sm.material_name(),
                texture,
                raw: sm.material_raw.clone(),
            });
        }
        let reference_inverse = match &hook {
            Some(Hook::Bone {
                reference_inverse, ..
            }) => reference_inverse.clone(),
            Some(Hook::Free) => vec![Mat4::IDENTITY],
            None => skeleton
                .world_reference()
                .iter()
                .map(|m| m.inverse_rigid())
                .collect(),
        };
        let rig = rig_of_planned(parts, &skeleton, &reference_inverse);
        Some(PlannedPart {
            stem: stem.to_string(),
            file,
            mesh: part_mesh,
            weapon_material,
            skeleton,
            reference_inverse,
            rig,
            materials,
            mounting,
            held: None,
        })
    }

    /// The model, its textures loaded from `art` (the files the plan named).
    fn build(self, art: &Art) -> R<FigureModel> {
        let FigurePlan {
            name,
            parts: planned,
            carry_parts,
            clips,
            variants,
            carried,
            library,
            grip,
            animset,
            additional_skins,
        } = self;
        let mut mesh = Mesh {
            name: name.clone(),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        let mut materials = Vec::new();
        let mut textures: Vec<TextureData> = Vec::new();
        let mut texture_of: BTreeMap<String, usize> = BTreeMap::new();
        // The generated normal maps the worn equipment already took, by colour texture name.
        let mut equipment_normals: BTreeMap<String, usize> = BTreeMap::new();
        let mut parts = Vec::new();
        let mut held = Vec::new();
        for planned in planned {
            let PlannedPart {
                stem,
                file,
                mesh: part_mesh,
                weapon_material,
                skeleton,
                reference_inverse,
                rig,
                materials: blocks,
                mounting,
                held: worn,
            } = planned;
            // A worn equipment piece (an attachment hung on a bone) is the only figure part
            // whose textures may take a generated normal map (ours, RENDER-01-R36-reliefeq59-1);
            // a body part, a head and a carried good keep the vertex normal.
            let worn_equipment = worn.is_some();
            held.extend(worn);
            let base_vertex = mesh.vertices.len();
            let base_index = mesh.indices.len();
            let base_material = materials.len();
            mesh.vertices.extend_from_slice(&part_mesh.vertices);
            mesh.indices
                .extend(part_mesh.indices.iter().map(|i| i + base_vertex as u32));
            for sm in &part_mesh.submeshes {
                mesh.submeshes.push(SubMeshRange {
                    first_index: sm.first_index + base_index,
                    index_count: sm.index_count,
                    material: sm.material + base_material,
                });
            }
            let mesh_casts = blocks
                .iter()
                .any(|b| crate::scene::Blend::block_in_shadow_mask(&b.raw));
            for block in &blocks {
                let texture_name = block.texture.clone();
                let texture = texture_name.as_deref().and_then(|name| {
                    if let Some(i) = texture_of.get(name) {
                        return Some(*i);
                    }
                    let data = art.figure_texture(name)?;
                    textures.push(data);
                    texture_of.insert(name.to_string(), textures.len() - 1);
                    Some(textures.len() - 1)
                });
                let mut material = Material::from_block(block.name.clone(), texture, &block.raw);
                material.cast_with_mesh(mesh_casts);
                material.classify(
                    weapon_material,
                    Some(stem.as_str()),
                    texture_name.as_deref(),
                );
                // The Surface relief row's generated map on a worn equipment piece (ours,
                // RENDER-01-R36-reliefeq59-1): Off appends nothing, so the model is exactly the
                // one it was; the level is the row's strength on the material.
                if worn_equipment {
                    if let Some(at) = equipment_normal(
                        art,
                        texture_name.as_deref(),
                        &mut textures,
                        &mut equipment_normals,
                    ) {
                        material.normal_map = Some(at);
                        material.normal_strength = crate::devtweak::normal_strength();
                    }
                }
                materials.push(material);
            }
            parts.push(Part {
                stem,
                file,
                range: base_vertex..mesh.vertices.len(),
                skin: part_mesh.skin,
                reference_inverse,
                skeleton,
                free: mounting == Some(HeldMount::Free),
                rig,
                clip: None,
                normal_from: None,
            });
        }
        let mut model = FigureModel {
            name,
            mesh,
            materials,
            texture_files: texture_names_of(&texture_of),
            textures,
            parts,
            carry_parts,
            clips,
            variants,
            carried,
            library,
            grip,
            animset,
            scale: 1.0,
            facing: MESH_FORWARD_YAW,
            skin_source: std::sync::OnceLock::new(),
            cloth: std::sync::OnceLock::new(),
            bounds: std::sync::OnceLock::new(),
            face_head: None,
            additional_skins,
            held,
        };
        model.attach_face_head();
        Ok(model)
    }
}

impl FigureModel {
    /// face2-ingame hook (FACE-02-20): append the head asset the provider has for one of the
    /// model's skinned parts ([`crate::face_head::append`]); the model stays as it was when
    /// there is none or it is refused.
    fn attach_face_head(&mut self) {
        for index in 0..self.parts.len() {
            let Some(part) = self.parts.get(index) else {
                continue;
            };
            let Some(input) = crate::face_head::find(&part.stem) else {
                continue;
            };
            let Some(skin) = part.skin.as_ref() else {
                continue;
            };
            let host = crate::face_head::HostPart {
                range: part.range.clone(),
                skin,
                bone_names: part.skeleton.bone_names(),
                reference: part
                    .reference_inverse
                    .iter()
                    .map(|m| m.inverse_rigid())
                    .collect(),
                parents: part.skeleton.bones.iter().map(|b| b.parent).collect(),
                unmoved: input
                    .cut
                    .as_ref()
                    .and_then(|_| crate::hd_models::places(&part.stem)),
            };
            let appended = crate::face_head::append(
                &input,
                &host,
                &mut self.mesh,
                &mut self.materials,
                &mut self.textures,
                &mut self.texture_files,
                self.parts.len(),
            );
            let stem = part.stem.clone();
            match appended {
                Ok(a) => {
                    // The hidden host copies, then the head, on the host's rig; the head is a
                    // good never carried, so the model's own poses keep the shipped face.
                    let like = |stem: String, range, skin| Part {
                        stem,
                        file: None,
                        range,
                        skin: Some(skin),
                        skeleton: part.skeleton.clone(),
                        reference_inverse: part.reference_inverse.clone(),
                        free: false,
                        rig: part.rig,
                        clip: None,
                        normal_from: None,
                    };
                    let head = a.head;
                    let hidden = like(
                        format!("{stem}#hidden"),
                        head.hidden.start as usize..head.hidden.end as usize,
                        a.hidden_skin,
                    );
                    let face = like(
                        format!("{stem}#face"),
                        head.first_vertex as usize..self.mesh.vertices.len(),
                        a.head_skin,
                    );
                    eprintln!(
                        "spellforce: face head {stem}: {} vertices, {} host triangles hidden",
                        head.vertex_count, head.hidden_triangles
                    );
                    self.parts.push(hidden);
                    self.parts.push(face);
                    self.carry_parts
                        .push((crate::face_head::HEAD_GOOD, self.parts.len() - 1));
                    let mut head = head;
                    head.input = Some(input.clone());
                    self.face_head = Some(Arc::new(head));
                    return;
                }
                Err(e) => eprintln!("spellforce: face head {stem} refused: {e}"),
            }
        }
    }

    /// The appended head asset (face2-ingame), when the model has one.
    pub fn face_head(&self) -> Option<&Arc<crate::face_head::FaceHead>> {
        self.face_head.as_ref()
    }
}

impl FigureModel {
    /// This model drawn `scale` times its authored size (FIG-STAT-T4 rule 6, draft). A value
    /// that is not finite and positive leaves it as it is.
    pub fn with_scale(mut self, scale: f32) -> FigureModel {
        if scale.is_finite() && scale > 0.0 {
            self.scale = scale;
        }
        self
    }

    /// The model of `recipe` posed by `clip` alone, as its `kind` movie (BIRDS-01-4): a mesh whose
    /// rig ships one clip no figure library registers (the cut bird's `figure_animal_bird_fly`).
    /// Only the parts are read - none of the clip names [`FigureModel::load`] looks up for a
    /// figure's animset (work, attack, hit, walk, die, ...), so a rig without them adds no misses
    /// to the log.
    pub(crate) fn load_with_clip(
        art: &Art,
        recipe: &Recipe,
        kind: ClipKind,
        clip: Animation,
    ) -> R<FigureModel> {
        let (parts, carry_parts, _) = FigurePlan::parts_of(art, recipe);
        FigurePlan {
            name: recipe.meshes.join("+"),
            parts,
            carry_parts,
            clips: BTreeMap::from([(kind, clip)]),
            variants: BTreeMap::new(),
            carried: Default::default(),
            library: None,
            grip: recipe.grip,
            animset: recipe.animset.clone(),
            additional_skins: recipe.additional_skins,
        }
        .build(art)
    }

    /// The model of a **building part whose mesh ships its own clip** (OBJECT-01-01, RENDER-01-31):
    /// the meshes of `stems` in one mesh, the first stem that ships `animation/<stem>.bob` skinned
    /// to the skeleton `animation/<the same stem>.bor` and posed by that clip. `None` when no stem
    /// of the row ships a clip — the element is drawn as the static mesh it is. A map **object**
    /// ships no such pair (`object_nature_init.lua` registers it as a plain `ElementMesh`), so a
    /// gate moves only by its script's door-leaf effect and never through here.
    ///
    /// The `.msb` vertex's `+0x24` field is its **skinned-vertex number**, and the `.bor` binds
    /// each number to up to four bones with byte weights - it is not a bone index carried by the
    /// mesh (VCA_Skin::SetMesh 0x00AD7EC0, the skin load 0x00AD73A0; OBJECT-01-02/03). The clip's
    /// track `i` drives bone `i` (OBJECT-01-05).
    ///
    /// The model carries **no authored facing** (`facing` 0): the object's pose at clip time 0 is
    /// its static `.msb` mesh in the renderer's space, so the node transform places a posed object
    /// exactly where the static one stands (round 48: the figure facing turned every animating
    /// object a quarter turn).
    pub fn load_object(art: &Art, stems: &[String]) -> Option<FigureModel> {
        FigureModel::load_object_clip(art, stems, None, None)
    }

    /// [`FigureModel::load_object`] with the skeleton and the clip named explicitly: `rig` is the
    /// stem whose `.bor` the mesh is skinned to (default: the mesh's own) and `clip_name` the
    /// `.bob` (default: the mesh's own). A map object's **state** picks its clip this way: a chest
    /// mesh `nature_prop_treasurechest_03` is skinned to `nature_prop_treasurechest.bor` and its
    /// lid is `nature_prop_treasurechest_close` / `_open` (SCRIPT-02-13). The rig stem is looked up
    /// by the files that exist, never by a guessed suffix list (the r38 A4 glitch).
    pub fn load_object_clip(
        art: &Art,
        stems: &[String],
        rig: Option<&str>,
        clip_name: Option<&str>,
    ) -> Option<FigureModel> {
        let mut mesh = Mesh {
            name: stems.join("+"),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        let mut materials = Vec::new();
        let mut textures: Vec<TextureData> = Vec::new();
        let mut texture_of: BTreeMap<String, usize> = BTreeMap::new();
        let mut parts = Vec::new();
        let mut clip: Option<Animation> = None;
        for stem in stems.iter().filter(|s| !s.is_empty()) {
            let msb_path = if art.exists(&format!("skinning/b20/{stem}.msb")) {
                format!("skinning/b20/{stem}.msb")
            } else {
                format!("mesh/{stem}.msb")
            };
            let Some(doc) = art.msb(&msb_path) else {
                continue;
            };
            // The clip is the object's own mesh name, or the state clip it names; the skeleton is
            // the stem's own `.bor` (or the rig stem's, for a mesh variant).
            let clip_stem = clip_name.unwrap_or(stem);
            let animation = art.movie(&format!("animation/{clip_stem}.bob"));
            let rigged = animation
                .as_ref()
                .and_then(|_| object_skeleton(art, rig.unwrap_or(stem)));
            let (skeleton, bone_of) = match rigged {
                Some((skeleton, bone_of)) => (Some(skeleton), bone_of),
                None => (None, Vec::new()),
            };
            let (mut part_mesh, _gap) = Mesh::from_msb(&doc, stem.clone(), None);
            // The rig binds this mesh only when it binds exactly the mesh's numbers (`0..=max`):
            // a chest variant drawn from another mesh (`nature_prop_treasurechest_03`, numbers
            // 0..179) on the base chest's rig (329 numbers) would hang its floor on the lid's
            // hinge. Such a mesh is drawn static.
            let numbers = doc
                .submeshes
                .iter()
                .flat_map(|sm| sm.vertices.iter())
                .map(|v| u32::from_le_bytes(v.bone_indices) as usize)
                .max()
                .map_or(0, |m| m + 1);
            let mut normal_from: Option<Vec<u32>> = None;
            if let (Some(skeleton), Some(animation)) = (&skeleton, animation.as_ref()) {
                if crate::anim::clip_fits(animation.track_count(), skeleton.bone_count())
                    && numbers == bone_of.len()
                {
                    // A vertex's `+0x24` field (u32, the static-weight sentinel `ff ff ff ff` in
                    // front of it) is its **skinned-vertex number**; the `.bor` names the bone
                    // that bind each number (`[B<n>] [SV0] [V<k>] { I = number, W }`). Bind each
                    // vertex to its number's bones (round 48: the field was read as a bone index,
                    // which bound almost every vertex to the root and left the crane, saw and lid
                    // nearly still).
                    let bones = skeleton.bone_count() as u32;
                    let mut skin = Vec::with_capacity(part_mesh.vertices.len());
                    let mut last_of: BTreeMap<usize, u32> = BTreeMap::new();
                    for (k, v) in doc
                        .submeshes
                        .iter()
                        .flat_map(|sm| sm.vertices.iter())
                        .enumerate()
                    {
                        let number = u32::from_le_bytes(v.bone_indices) as usize;
                        skin.push(match bone_of.get(number) {
                            Some(sv) if sv.bone.iter().all(|b| *b < bones) => *sv,
                            _ => SkinVertex::ZERO,
                        });
                        last_of.insert(number, k as u32);
                    }
                    normal_from = Some(
                        doc.submeshes
                            .iter()
                            .flat_map(|sm| sm.vertices.iter())
                            .enumerate()
                            .map(|(k, v)| {
                                let number = u32::from_le_bytes(v.bone_indices) as usize;
                                last_of.get(&number).copied().unwrap_or(k as u32)
                            })
                            .collect(),
                    );
                    part_mesh.skin = Some(skin);
                    // `hd_models` (OBJECT-01-08): the refined mesh when its conversion carried the
                    // binding (each refined vertex skinned like the source vertex it came from, on
                    // this skeleton); it then replaces the shipped list, skin and all. A refined
                    // vertex has no number, so the per-number normal rule stays with the shipped
                    // mesh.
                    if let Some(hd) = crate::hd_models::skinned_mesh(stem, &doc, skeleton)
                        .filter(|m| m.skin.as_ref().is_some_and(|s| s.len() == m.vertices.len()))
                    {
                        part_mesh = hd;
                        normal_from = None;
                    }
                    clip = clip.or_else(|| Some(animation.clone()));
                }
            }
            if let Some(mut skin) = part_mesh.skin.take() {
                // Nested layers that pass through each other when posed (layer_fix; Rohen).
                crate::layer_fix::apply_to_part(stem, &mut part_mesh, &mut skin);
                part_mesh.skin = Some(skin);
            }
            let base_vertex = mesh.vertices.len();
            let base_index = mesh.indices.len();
            let base_material = materials.len();
            mesh.vertices.extend_from_slice(&part_mesh.vertices);
            mesh.indices
                .extend(part_mesh.indices.iter().map(|i| i + base_vertex as u32));
            for sm in &part_mesh.submeshes {
                mesh.submeshes.push(SubMeshRange {
                    first_index: sm.first_index + base_index,
                    index_count: sm.index_count,
                    material: sm.material + base_material,
                });
            }
            let mesh_casts = crate::scene::msb_in_shadow_mask(&doc);
            for sm in &doc.submeshes {
                let texture_name = sm.material_texture_name();
                let texture = texture_name.as_deref().and_then(|name| {
                    if let Some(i) = texture_of.get(name) {
                        return Some(*i);
                    }
                    let data = art.figure_texture(name)?;
                    textures.push(data);
                    texture_of.insert(name.to_string(), textures.len() - 1);
                    Some(textures.len() - 1)
                });
                let mut material =
                    Material::from_block(sm.material_name(), texture, &sm.material_raw);
                material.cast_with_mesh(mesh_casts);
                material.classify(0, Some(stem.as_str()), texture_name.as_deref());
                materials.push(material);
            }
            let reference_inverse: Vec<Mat4> = skeleton
                .as_ref()
                .map(|s| {
                    s.world_reference()
                        .iter()
                        .map(|m| m.inverse_rigid())
                        .collect()
                })
                .unwrap_or_default();
            let skeleton = skeleton.unwrap_or(Skeleton { bones: Vec::new() });
            let rig = rig_of(&parts, &skeleton, &reference_inverse);
            // A stem with its own movie keeps it on the part (a building's crane/saw); the
            // state-clip path (`clip_name` set) poses every part through the model's clip.
            let normal_from = normal_from.filter(|_| part_mesh.skin.is_some());
            let part_clip = if clip_name.is_some() {
                None
            } else {
                animation.clone()
            };
            parts.push(Part {
                stem: stem.clone(),
                file: None,
                range: base_vertex..mesh.vertices.len(),
                skin: part_mesh.skin,
                reference_inverse,
                skeleton,
                free: false,
                rig,
                clip: part_clip,
                normal_from,
            });
        }
        let clip = clip?;
        // The object's clip is the only one it has; it is stored as the idle so the pose path
        // (`clip`, `clip_duration`, `pose`) reads it without a second kind.
        let mut clips = BTreeMap::new();
        clips.insert(ClipKind::Idle, clip);
        Some(FigureModel {
            name: mesh.name.clone(),
            mesh,
            materials,
            texture_files: texture_names_of(&texture_of),
            textures,
            parts,
            carry_parts: Vec::new(),
            clips,
            variants: BTreeMap::new(),
            carried: Default::default(),
            library: None,
            grip: Grip::default(),
            animset: String::new(),
            scale: 1.0,
            facing: 0.0,
            skin_source: std::sync::OnceLock::new(),
            cloth: std::sync::OnceLock::new(),
            bounds: std::sync::OnceLock::new(),
            face_head: None,
            additional_skins: false,
            held: Vec::new(),
        })
    }

    /// The size factor [`FigureModel::pose`] applies.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The ground one walk cycle of this model's library spans, in cells (`walkcycle` of the
    /// set's `CreateMovieLib` row; `figure_anim::walk_cycle`).
    pub fn walk_cycle(&self, kind: ClipKind) -> f32 {
        crate::figure_anim::walk_cycle(&self.animset, kind)
    }

    /// The figure library the clips come from.
    pub fn animset(&self) -> &str {
        &self.animset
    }

    /// Whether this figure's library plays `kind` looped (`kDrwPlayLooped` of its `CreateMovieLib`
    /// row): an economy movie's mode is the library's (RACE-01-39: the elf's sawmill loops, the
    /// human's and the dwarf's forge stretch over the stroke), every other kind is the same in
    /// every library ([`crate::figure_anim::ClipKind::loops_for`]).
    pub fn clip_looped(&self, kind: ClipKind) -> bool {
        match self.play_mode(kind) {
            Some(mode) => mode == PlayMode::Looped,
            None => kind.loops_for(&self.animset),
        }
    }

    /// The play mode of the library's row for a kind it registers one for.
    fn play_mode(&self, kind: ClipKind) -> Option<PlayMode> {
        Some(self.library.as_ref()?.row_of(kind)?.play)
    }

    /// Whether the library plays `kind` at its own speed from the job's start and holds the last
    /// frame, instead of stretching it over the job: a row without a mode.
    pub fn clip_clamped(&self, kind: ClipKind) -> bool {
        self.play_mode(kind) == Some(PlayMode::Clamped)
    }

    /// The movie of a blow (job 40): the left hand's when `left` and the figure holds a second
    /// weapon. The idle when the library has none, `None` when the model has no library.
    pub fn blow_kind(
        &self,
        left: bool,
        stab: bool,
        special: Option<SpecialBlow>,
    ) -> Option<ClipKind> {
        let blow = Blow {
            right: self.grip.weapon,
            left: self.grip.left_weapon().filter(|_| left),
            shield: self.grip.shield,
            stab,
            special,
        };
        Some(movie_library::kind_of(self.library.as_ref()?.blow(&blow)))
    }

    /// The movie of a shot's draw (`aim`) or release in one of the two shooting styles; as
    /// [`FigureModel::blow_kind`] otherwise.
    pub fn shot_kind(&self, aim: bool, second_style: bool) -> Option<ClipKind> {
        let half = if aim {
            movie_library::job::AIM
        } else {
            movie_library::job::SHOOT
        };
        self.job_kind(half, self.grip.shot_style(second_style))
    }

    /// The movie the library plays for a movie job and a modifier (the melee ability, the stoop
    /// and the standing with a load); as [`FigureModel::blow_kind`] otherwise.
    pub fn job_kind(&self, job: u16, sub: u16) -> Option<ClipKind> {
        Some(movie_library::kind_of(
            self.library.as_ref()?.find(job, sub),
        ))
    }

    /// What a bare "attack", "aim" or "shoot" is with this figure's library and hands: the right
    /// hand's blow, the first shooting style. The game asks for the running blow's own movie
    /// ([`FigureModel::blow_kind`]); a tool that shows a figure asks for this one.
    fn asked(&self, kind: ClipKind) -> ClipKind {
        match kind {
            ClipKind::Attack => self.blow_kind(false, false, None),
            ClipKind::Aim => self.shot_kind(true, false),
            ClipKind::Shoot => self.shot_kind(false, false),
            _ => None,
        }
        .unwrap_or(kind)
    }

    /// The clip of `kind`, falling back to idle, then to none.
    pub fn clip(&self, kind: ClipKind) -> Option<(ClipKind, &Animation)> {
        let kind = self.asked(kind);
        self.clips
            .get(&kind)
            .or_else(|| self.carried(kind).first())
            .map(|c| (kind, c))
            .or_else(|| self.clips.get(&ClipKind::Idle).map(|c| (ClipKind::Idle, c)))
            // A model without the asked clip and without an idle clip still has to move: the
            // first clip it ships beats standing in the bind pose (the owner's t-posing actors).
            .or_else(|| self.clips.iter().next().map(|(k, c)| (*k, c)))
    }

    /// The movies of `kind` carried over from another library that a figure may choose now: none
    /// with the setting off.
    fn carried(&self, kind: ClipKind) -> &[Animation] {
        if crate::figure_look::enabled() {
            self.carried_movies(kind)
        } else {
            &[]
        }
    }

    /// Those movies whatever the setting says: a body keeps the death it died when it is switched.
    fn carried_movies(&self, kind: ClipKind) -> &[Animation] {
        self.carried
            .get()
            .and_then(|movies| movies.get(&kind))
            .map_or(&[], Vec::as_slice)
    }

    /// How many variants of `kind` the library itself ships.
    fn own_variants(&self, kind: ClipKind) -> usize {
        if !self.clips.contains_key(&kind) {
            return 0;
        }
        1 + self.variants.get(&kind).map_or(0, Vec::len)
    }

    /// The variant `variant` of the movie `kind` ([`ClipKind::variants_for`]): 0 is
    /// [`FigureModel::clip`]; the carried movies follow the library's own; a variant that is
    /// neither is variant 0.
    pub fn clip_variant(&self, kind: ClipKind, variant: u8) -> Option<(ClipKind, &Animation)> {
        if variant > 0 {
            if let Some(a) = self
                .variants
                .get(&kind)
                .and_then(|list| list.get(usize::from(variant) - 1))
            {
                return Some((kind, a));
            }
            let carried = usize::from(variant).checked_sub(self.own_variants(kind));
            if let Some(a) = carried.and_then(|n| self.carried_movies(kind).get(n)) {
                return Some((kind, a));
            }
        }
        self.clip(kind)
    }

    /// How many variants of `kind` there are to choose from: the shipped ones (1 for a movie of one,
    /// 0 when none ships), then the carried ones while the setting is on.
    pub fn variant_count(&self, kind: ClipKind) -> usize {
        self.own_variants(kind) + self.carried(kind).len()
    }

    /// The length of the variant `variant` of `kind`, 0 when none ships.
    pub fn variant_duration(&self, kind: ClipKind, variant: u8) -> f32 {
        self.clip_variant(kind, variant)
            .map_or(0.0, |(_, a)| a.duration)
    }

    /// Which kinds have a shipped clip.
    pub fn clip_kinds(&self) -> Vec<ClipKind> {
        self.clips.keys().copied().collect()
    }

    /// The vertices of the model posed at `seconds` into the clip of `kind` (`None` = bind
    /// pose), turned to `yaw` and moved to renderer space. `yaw` is the model's facing: a figure's
    /// heading, whose meshes are authored facing game +y (so the turn is `yaw - MESH_FORWARD_YAW`);
    /// an object's mesh has no authored facing, so its pose is its own frame (RENDER-01-31).
    pub fn pose(&self, kind: Option<ClipKind>, seconds: f32, yaw: f32) -> Vec<Vertex> {
        self.pose_blended(kind.map(|k| (k, seconds)), None, yaw)
    }

    /// [`FigureModel::pose`] for a looping movie (`kDrwPlayLooped`): `seconds` wraps over the
    /// clip's length, so the idle breathes forever instead of freezing on its last key.
    pub fn pose_looped(&self, kind: Option<ClipKind>, seconds: f32, yaw: f32) -> Vec<Vertex> {
        let time = kind
            .and_then(|k| self.clip(k))
            .map_or(0.0, |(_, a)| a.looped_time(seconds));
        self.pose(kind, time, yaw)
    }

    /// The length of the clip of `kind` (`None` when it does not ship).
    pub fn clip_duration(&self, kind: ClipKind) -> Option<f32> {
        self.clips.get(&self.asked(kind)).map(|a| a.duration)
    }

    /// [`FigureModel::pose`] mid-crossfade: the clip `to` at its time, mixed with the outgoing
    /// clip `from` (kind, time, weight of the outgoing one, `0..=1`).
    pub fn pose_blended(
        &self,
        to: Option<(ClipKind, f32)>,
        from: Option<(ClipKind, f32, f32)>,
        yaw: f32,
    ) -> Vec<Vertex> {
        self.pose_blended_carry(to, from, yaw, None)
    }

    /// [`FigureModel::pose_blended`] with the good a worker carries home (`None` = empty-handed):
    /// the model carries the mesh of every good its race can show (`RegisterGood`), and all but
    /// `carry` are collapsed to nothing here.
    pub fn pose_blended_carry(
        &self,
        to: Option<(ClipKind, f32)>,
        from: Option<(ClipKind, f32, f32)>,
        yaw: f32,
        carry: Option<u8>,
    ) -> Vec<Vertex> {
        self.pose_blended_carry_rest(to, from, yaw, carry, RestPose::default())
    }

    /// [`FigureModel::pose_blended_carry`] with a corpse's rest transform on top of the clip's
    /// pose (FIG-JOB-14): a roll about the body's long axis, a slide, and the grounding that puts
    /// the lowest vertex on the ground. A resting body never goes below y = 0.
    pub fn pose_blended_carry_rest(
        &self,
        to: Option<(ClipKind, f32)>,
        from: Option<(ClipKind, f32, f32)>,
        yaw: f32,
        carry: Option<u8>,
        rest: RestPose,
    ) -> Vec<Vertex> {
        self.pose_variant_carry_rest(
            to.map(|(k, s)| (k, 0, s)),
            from.map(|(k, s, w)| (k, 0, s, w)),
            yaw,
            carry,
            rest,
        )
    }

    /// [`FigureModel::pose_blended_carry_rest`] for chosen variants of the movies.
    pub fn pose_variant_carry_rest(
        &self,
        to: Option<(ClipKind, u8, f32)>,
        from: Option<(ClipKind, u8, f32, f32)>,
        yaw: f32,
        carry: Option<u8>,
        rest: RestPose,
    ) -> Vec<Vertex> {
        self.pose_from(
            self.mesh.vertices.clone(),
            to,
            from,
            yaw,
            carry,
            rest,
            false,
        )
    }

    /// [`FigureModel::pose`] with the face head asset shown and its shapes at `weights`
    /// (FACE-02-20; the CPU twin of the skinning pass's head mode, for a dialog bust or a
    /// portrait). A model without a head poses as [`FigureModel::pose`].
    pub fn pose_face(
        &self,
        kind: Option<ClipKind>,
        seconds: f32,
        yaw: f32,
        weights: &[f32],
    ) -> Vec<Vertex> {
        self.pose_face_variant(kind.map(|k| (k, 0)), seconds, yaw, weights)
    }

    /// [`FigureModel::pose_face`] in the variant `variant` of the movie (0x008AEDD0 picks one of
    /// a library's variants each time the movie starts; a dialog bust picks its own).
    pub fn pose_face_variant(
        &self,
        movie: Option<(ClipKind, u8)>,
        seconds: f32,
        yaw: f32,
        weights: &[f32],
    ) -> Vec<Vertex> {
        let Some(head) = &self.face_head else {
            return self.pose_variant_carry_rest(
                movie.map(|(k, v)| (k, v, seconds)),
                None,
                yaw,
                None,
                RestPose::default(),
            );
        };
        let mut start = self.mesh.vertices.clone();
        let first = head.first_vertex as usize;
        let end = first + head.vertex_count as usize;
        for (i, v) in start.iter_mut().enumerate().take(end).skip(first) {
            let (p, n) = head
                .morph
                .morphed_vertex(i as u32, v.position, v.normal, weights);
            v.position = p;
            v.normal = n;
        }
        let to = movie.map(|(k, v)| (k, v, seconds));
        self.pose_from(start, to, None, yaw, None, RestPose::default(), true)
    }

    #[allow(clippy::too_many_arguments)]
    fn pose_from(
        &self,
        start: Vec<Vertex>,
        to: Option<(ClipKind, u8, f32)>,
        from: Option<(ClipKind, u8, f32, f32)>,
        yaw: f32,
        carry: Option<u8>,
        rest: RestPose,
        head_shown: bool,
    ) -> Vec<Vertex> {
        let rigs = self.rig_matrices_variant(to, from);
        let mut out = start;
        for (part, matrices) in self.parts.iter().zip(&rigs) {
            let (Some(matrices), Some(skin)) = (matrices, &part.skin) else {
                continue;
            };
            let Some(slice) = out.get_mut(part.range.clone()) else {
                continue;
            };
            for (v, sv) in slice.iter_mut().zip(skin) {
                let total = sv.total_weight();
                if !total.is_finite() || total <= 1e-6 {
                    continue;
                }
                let mut p = Vec3::ZERO;
                let mut n = Vec3::ZERO;
                for (w, bone) in sv.weight.iter().zip(sv.bone) {
                    if *w <= 0.0 {
                        continue;
                    }
                    let Some(m) = matrices.get(bone as usize) else {
                        continue;
                    };
                    p = p + m.transform_point(Vec3::from_array(v.position)).scale(*w);
                    n = n + m.transform_vector(Vec3::from_array(v.normal)).scale(*w);
                }
                v.position = p.scale(1.0 / total).to_array();
                v.normal = n.normalize_or(Vec3::Y).to_array();
            }
            // An object's vertices of one skinned-vertex number share that number's normal.
            if let Some(from) = &part.normal_from {
                let normals: Vec<[f32; 3]> = from
                    .iter()
                    .enumerate()
                    .map(|(k, src)| {
                        slice
                            .get(*src as usize)
                            .or_else(|| slice.get(k))
                            .map_or([0.0, 0.0, 1.0], |v| v.normal)
                    })
                    .collect();
                for (v, n) in slice.iter_mut().zip(normals) {
                    v.normal = n;
                }
            }
        }
        let (sin, cos) = (yaw - self.facing).sin_cos();
        let orient = |a: [f32; 3]| {
            // Mesh space is z-up like the game; turn about z, then swap to y-up.
            let x = a[0] * cos - a[1] * sin;
            let y = a[0] * sin + a[1] * cos;
            [x, a[2], y]
        };
        for v in &mut out {
            v.position = orient(v.position).map(|c| c * self.scale);
            v.normal = orient(v.normal);
        }
        apply_rest(&mut out, yaw, rest);
        // The goods the worker is not carrying: collapse to a point so nothing shows (a
        // zero-area triangle is not rasterised). The carried one is left where its bone is.
        for (good, part) in &self.carry_parts {
            if Some(*good) == carry || (head_shown && *good == crate::face_head::HEAD_GOOD) {
                continue;
            }
            let Some(part) = self.parts.get(*part) else {
                continue;
            };
            if let Some(slice) = out.get_mut(part.range.clone()) {
                for v in slice {
                    v.position = [0.0; 3];
                }
            }
        }
        // With the head shown, the hidden host triangles' private corners go instead.
        if let (true, Some(head)) = (head_shown, &self.face_head) {
            let hidden = head.hidden.start as usize..head.hidden.end as usize;
            if let Some(slice) = out.get_mut(hidden) {
                for v in slice {
                    v.position = [0.0; 3];
                }
            }
        }
        out
    }

    /// The skinning matrices (`world_pose * inverse(world_reference)`) of every part the pose
    /// skins: `None` for a part without a skin binding, without a pose, or whose skeleton has
    /// fewer bones than the clip has tracks (it keeps its bind pose, RENDER-06-I6). Parts of one
    /// rig share one composition.
    /// Each movie is a `(kind, variant, time)`, the outgoing one with its weight.
    fn rig_matrices_variant(
        &self,
        to: Option<(ClipKind, u8, f32)>,
        from: Option<(ClipKind, u8, f32, f32)>,
    ) -> Vec<Option<std::rc::Rc<Vec<Mat4>>>> {
        let animation = to
            .and_then(|(k, v, _)| self.clip_variant(k, v))
            .map(|(_, a)| a);
        let mut pose = to.and_then(|(k, v, s)| self.clip_variant(k, v).map(|(_, a)| a.pose_at(s)));
        if let (Some(target), Some((kind, variant, seconds, weight))) = (pose.as_ref(), from) {
            if let Some((_, outgoing)) = self.clip_variant(kind, variant) {
                pose = Some(target.mix(&outgoing.pose_at(seconds), weight));
            }
        }
        // Every movie, the talk movies included, drives every bone with its own keys: the
        // sampled position and rotation go straight into the bone and nothing of the reference
        // pose enters (0x00ADFCF0, 0x00ADADF0; RENDER-06-FIGURES). The talk movies keep the
        // feet planted by moving the root under the swaying body, so pinning the root's
        // position while keeping its rotation pivots the body at the pelvis and swings the legs
        // (the round-47 pin, removed in round 48; `tests/talk_pose.rs`).
        // A part with its own movie (a building's crane/saw) plays it **looped**: the engine's
        // building movies are added with `kDrwPlayLooped` (`object_building_init.lua`), so the
        // part's time wraps over its own clip length while the still parts keep their bind pose.
        let seconds = to.map_or(0.0, |(_, _, s)| s);
        let mut by_rig: Vec<Option<std::rc::Rc<Vec<Mat4>>>> = vec![None; self.parts.len()];
        let scale = if self.scale.is_finite() && self.scale > 0.0 {
            self.scale
        } else {
            1.0
        };
        self.parts
            .iter()
            .map(|part| {
                // 0x007DADE0's negative-bone branch: the item is drawn in the caller's figure
                // matrix with its translation Z raised 3.0 (world metres, not scaled by the
                // record size), and with no reference scale. The pose applies the model scale
                // and up-axis swap after these matrices, so the lift is 3.0 / scale in mesh Z.
                if part.free {
                    let lift = Mat4::from_translation(Vec3::new(0.0, 0.0, 3.0 / scale));
                    return Some(std::rc::Rc::new(vec![lift]));
                }
                part.skin.as_ref()?;
                let own = part.clip.as_ref().map(|a| {
                    let t = if a.duration > 0.0 {
                        seconds.rem_euclid(a.duration)
                    } else {
                        0.0
                    };
                    a.pose_at(t)
                });
                let (pose, animation) = match own {
                    Some(own) => (own, part.clip.as_ref()),
                    None => (pose.as_ref()?.clone(), animation),
                };
                // The engine's guard (RENDER-06-I6): a clip with more tracks than the part's
                // skeleton has bones binds nothing; one with fewer leaves the rest unbound.
                if animation.is_some_and(|a| {
                    !crate::anim::clip_fits(a.track_count(), part.skeleton.bone_count())
                }) {
                    return None;
                }
                // Parts that play their own movie do not share a rig with the still ones.
                if part.clip.is_none() {
                    if let Some(done) = by_rig.get(part.rig).cloned().flatten() {
                        return Some(done);
                    }
                }
                let world = part.skeleton.world_pose(&pose);
                let matrices: Vec<Mat4> = world
                    .iter()
                    .zip(&part.reference_inverse)
                    .map(|(w, r)| *w * *r)
                    .collect();
                let matrices = std::rc::Rc::new(matrices);
                if part.clip.is_none() {
                    if let Some(slot) = by_rig.get_mut(part.rig) {
                        *slot = Some(matrices.clone());
                    }
                }
                Some(matrices)
            })
            .collect()
    }

    /// The model's cloth ([`crate::cloth`]): its capes and the skirts of its robes, and the body
    /// and items the cloth of the figures near it meets (RENDER-10-J). A humanoid without cloth
    /// has a source with no particles; `None` for a model that is neither (a creature).
    pub fn cloth_source(&self) -> Option<Arc<crate::cloth::ClothSource>> {
        self.cloth
            .get_or_init(|| {
                let inputs: Vec<crate::cloth::PartInput<'_>> = self
                    .parts
                    .iter()
                    .map(|p| crate::cloth::PartInput {
                        stem: &p.stem,
                        range: p.range.clone(),
                        file: p.file.as_deref(),
                        skin: p.skin.as_deref(),
                        skeleton: &p.skeleton,
                    })
                    .collect();
                crate::cloth::build(&self.mesh.vertices, &self.mesh.indices, &inputs).map(Arc::new)
            })
            .clone()
    }

    /// The parts a clip of this model binds only in part (fewer tracks than the part's
    /// skeleton has bones, RENDER-06-I6): one line per part, clip and variant. For the census
    /// tool and the corpus test.
    pub fn short_clips(&self) -> Vec<String> {
        let mut out = Vec::new();
        for part in self.parts.iter().filter(|p| p.skin.is_some()) {
            let bones = part.skeleton.bone_count();
            let clips = self
                .clips
                .iter()
                .map(|(k, a)| (Some(*k), 0usize, a))
                .chain(self.variants.iter().flat_map(|(k, list)| {
                    list.iter().enumerate().map(|(i, a)| (Some(*k), i + 1, a))
                }))
                .chain(part.clip.iter().map(|a| (None, 0usize, a)));
            for (kind, variant, clip) in clips {
                let tracks = clip.track_count();
                if tracks > 0 && tracks < bones {
                    out.push(format!(
                        "part {} {kind:?}.{variant}: {tracks} tracks on {bones} bones",
                        part.stem
                    ));
                }
            }
        }
        out
    }

    /// The model's bind mesh and skin binding for the GPU, made once.
    /// The vertex range of each part in [`FigureModel::mesh`], in recipe order (the body meshes
    /// first). faceF1-r41: the app finds a head part's vertices with it.
    pub fn part_vertex_ranges(&self) -> Vec<std::ops::Range<usize>> {
        self.parts.iter().map(|p| p.range.clone()).collect()
    }

    /// The vertex ranges of the rigid items hanging on the right hand's weapon hook
    /// (`<rig> R Hand weapon`, [`crate::art::Mount::RightHand`]) that are not a carried good: a
    /// worker's tool (axe, pick, net, sickle). O5-25 (RTS-01-97) measures the tool's tip on them.
    pub fn hand_tool_ranges(&self) -> Vec<std::ops::Range<usize>> {
        let suffix = crate::art::Mount::RightHand
            .bone_suffix()
            .to_ascii_lowercase();
        self.parts
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.carry_parts.iter().any(|(_, p)| p == index))
            .filter_map(|(_, part)| {
                let hook = part
                    .skeleton
                    .bones
                    .iter()
                    .position(|b| b.name.to_ascii_lowercase().ends_with(&suffix))?;
                let skin = part.skin.as_ref()?;
                let rigid = !skin.is_empty()
                    && skin
                        .iter()
                        .all(|s| s.bone[0] as usize == hook && s.weight[0] >= 0.999);
                rigid.then(|| part.range.clone())
            })
            .collect()
    }

    fn skin_source(&self) -> Arc<SkinSource> {
        self.skin_source
            .get_or_init(|| {
                // Each vertex's part and skin entry; the parts are contiguous ranges in order.
                let mut owner: Vec<(u16, Option<SkinVertex>)> =
                    vec![(u16::MAX, None); self.mesh.vertices.len()];
                for (index, part) in self.parts.iter().enumerate() {
                    let index = u16::try_from(index).unwrap_or(u16::MAX);
                    for (k, vertex) in part.range.clone().enumerate() {
                        if let Some(slot) = owner.get_mut(vertex) {
                            *slot = (index, part.skin.as_ref().and_then(|s| s.get(k)).copied());
                        }
                    }
                }
                let bones: Vec<usize> = self
                    .parts
                    .iter()
                    .map(|p| p.skeleton.bone_count().min(p.reference_inverse.len()))
                    .collect();
                Arc::new(SkinSource::new(
                    &self.mesh.vertices,
                    |i| owner.get(i).copied().unwrap_or((u16::MAX, None)),
                    &bones,
                ))
            })
            .clone()
    }

    /// [`FigureModel::pose_blended_carry_rest`] for the GPU (ours, perf4-r40,
    /// [`crate::skinning`]): the bone palette, the parts' modes, the turn and the size instead of
    /// the vertices. A slide, a lift, a lean and a size are laid on the palette. `None` for a rest
    /// that rolls or grounds the body (the grounding reads every posed vertex; that pose is skinned
    /// on the CPU), for one of a model with a part no bone moves, and for a model of more than
    /// 65535 parts.
    pub fn skin_pose(
        &self,
        to: Option<(ClipKind, f32)>,
        from: Option<(ClipKind, f32, f32)>,
        yaw: f32,
        carry: Option<u8>,
        rest: RestPose,
    ) -> Option<SkinPose> {
        self.skin_pose_variant(
            to.map(|(k, s)| (k, 0, s)),
            from.map(|(k, s, w)| (k, 0, s, w)),
            yaw,
            carry,
            rest,
        )
    }

    /// [`FigureModel::skin_pose`] for chosen variants of the movies (`(kind, variant, time)`,
    /// the outgoing one with its weight).
    pub fn skin_pose_variant(
        &self,
        to: Option<(ClipKind, u8, f32)>,
        from: Option<(ClipKind, u8, f32, f32)>,
        yaw: f32,
        carry: Option<u8>,
        rest: RestPose,
    ) -> Option<SkinPose> {
        if rest.ground || rest.roll != 0.0 || self.parts.len() >= usize::from(u16::MAX) {
            return None;
        }
        let rigs = self.rig_matrices_variant(to, from);
        let turn = (yaw - self.facing).sin_cos();
        let scale = self.scale * (1.0 + rest.grow);
        let moved = (rest.slide != [0.0; 2] || rest.lift != 0.0 || rest.slope != [0.0; 2])
            .then(|| rest_in_mesh_space(rest, yaw, turn, scale));
        let mut palette: Vec<Mat4> = Vec::new();
        let mut placed: Vec<(*const Vec<Mat4>, u32)> = Vec::new();
        let mut parts = Vec::with_capacity(self.parts.len());
        for (index, matrices) in rigs.iter().enumerate() {
            let mut entry = crate::skinning::PartPose {
                palette: 0,
                bones: 0,
                mode: 0,
            };
            if let Some(matrices) = matrices {
                let key = std::rc::Rc::as_ptr(matrices);
                let at = match placed.iter().find(|(k, _)| *k == key) {
                    Some((_, at)) => *at,
                    None => {
                        let at = palette.len() as u32;
                        palette.extend_from_slice(matrices);
                        placed.push((key, at));
                        at
                    }
                };
                entry.palette = at;
                entry.bones = matrices.len() as u32;
                entry.mode |= crate::skinning::PART_SKINNED;
            }
            let carried = self
                .carry_parts
                .iter()
                .any(|(good, p)| *p == index && Some(*good) != carry);
            if carried {
                entry.mode |= crate::skinning::PART_COLLAPSED;
            }
            if entry.mode == 0 && moved.is_some() {
                return None;
            }
            parts.push(entry);
        }
        if let Some(moved) = moved {
            for m in &mut palette {
                *m = moved * *m;
            }
        }
        Some(SkinPose {
            source: self.skin_source(),
            palette,
            parts,
            turn,
            scale,
            cloth: if crate::cloth::enabled() {
                self.cloth_source()
            } else {
                None
            },
        })
    }

    /// Where the bones of the effect table are in this figure's own skeleton, by bone code
    /// (0x008B6930): each [`BoneLookup`] finds its bone - a name matched at the end of a bone's
    /// name (`Bip01 Head` for `Head`), or the bone after one (the crown, index 4, which the
    /// engine finds as the bone after `Head`) - posed at `seconds` into the clip of `kind`
    /// (`None` = the bind pose): mesh space (z up, not turned), times the model's size factor. A
    /// bone the body's skeleton lacks gives `None` (EFFECT-01-09: effects hang on these bones).
    pub fn bone_points(
        &self,
        kind: Option<ClipKind>,
        seconds: f32,
        lookups: &[BoneLookup<'_>],
    ) -> Vec<Option<[f32; 3]>> {
        self.bone_points_variant(kind.map(|k| (k, 0)), seconds, lookups)
    }

    /// [`FigureModel::bone_points`] in a chosen variant of the movie: a corpse's light hangs on the
    /// death it died.
    pub fn bone_points_variant(
        &self,
        movie: Option<(ClipKind, u8)>,
        seconds: f32,
        lookups: &[BoneLookup<'_>],
    ) -> Vec<Option<[f32; 3]>> {
        let Some(part) = self
            .parts
            .iter()
            .find(|p| !p.free && p.skeleton.bone_count() > 0)
        else {
            return vec![None; lookups.len()];
        };
        let animation = movie
            .and_then(|(k, v)| self.clip_variant(k, v))
            .map(|(_, a)| a)
            .filter(|a| crate::anim::clip_fits(a.track_count(), part.skeleton.bone_count()));
        let bones = &part.skeleton.bones;
        let at: Vec<Option<usize>> = lookups
            .iter()
            // A case-insensitive suffix test without the per-bone-name lowercase `String` the
            // old `bone_names().iter().position(|n| n.to_ascii_lowercase().ends_with(..))`
            // built (ours, perf3-r40: `bone_points` runs once per drawn figure per frame for
            // the effects' anchors, so the allocations dominated a fight's frame).
            .map(|lookup| lookup.index_in(bones.iter().map(|b| b.name.as_str())))
            .collect();
        // Only the wanted bones' chains are composed, each bone once, and only their tracks
        // sampled (ours, perf4-r40): the same products as those entries of the whole skeleton's
        // world pose (`Skeleton::world_of_bones`), without the bones no anchor hangs on.
        let wanted = at.iter().flatten().copied();
        let world = match animation {
            Some(a) => part.skeleton.world_of_bones(wanted, |b| {
                a.tracks
                    .get(b)
                    .map_or_else(|| part.skeleton.reference_local(b), |t| t.sample(seconds))
            }),
            None => part
                .skeleton
                .world_of_bones(wanted, |b| part.skeleton.reference_local(b)),
        };
        at.iter()
            .map(|at| {
                let p = (*world.get((*at)?)?)?.transform_point(Vec3::ZERO);
                Some([p.x * self.scale, p.y * self.scale, p.z * self.scale])
            })
            .collect()
    }

    /// For each bind-pose vertex, the vertex's index in `self.mesh.vertices` and the name of the
    /// bone that carries the most weight on it (the first bone of the skeleton on ties): for
    /// tools that pick a foot the skeleton names no foot bone for (`examples/feet_review.rs`).
    pub fn bind_vertex_bones(&self) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        for part in &self.parts {
            let Some(skin) = part.skin.as_ref().filter(|_| part.clip.is_none()) else {
                continue;
            };
            let bones = part.skeleton.bone_count();
            for (k, sv) in skin.iter().enumerate() {
                let vertex = part.range.start + k;
                if vertex >= self.mesh.vertices.len() {
                    continue;
                }
                let mut best: Option<(usize, f32)> = None;
                for (b, w) in sv.bone.iter().zip(sv.weight) {
                    let b = *b as usize;
                    if w <= 0.0 || b >= bones {
                        continue;
                    }
                    if best.is_none_or(|(_, bw)| w > bw) {
                        best = Some((b, w));
                    }
                }
                let Some((b, _)) = best else { continue };
                if let Some(bone) = part.skeleton.bones.get(b) {
                    out.push((vertex as u32, bone.name.clone()));
                }
            }
        }
        out
    }

    /// The indices into `self.mesh.vertices` of the bind-pose vertices skinned to any of
    /// `lookups`' bones with at least `share` of their weight: the limb's own mesh as authored,
    /// for tools that draw a foot alone with its texture (`examples/feet_review.rs`).
    pub fn bind_limb_vertex_ids(&self, lookups: &[BoneLookup<'_>], share: f32) -> Vec<u32> {
        let mut ids = Vec::new();
        for part in &self.parts {
            let Some(skin) = part.skin.as_ref().filter(|_| part.clip.is_none()) else {
                continue;
            };
            let wanted: Vec<usize> = lookups
                .iter()
                .filter_map(|l| l.index_in(part.skeleton.bones.iter().map(|b| b.name.as_str())))
                .collect();
            if wanted.is_empty() {
                continue;
            }
            let bones = part.skeleton.bone_count().min(part.reference_inverse.len());
            for (k, sv) in skin.iter().enumerate() {
                let vertex = part.range.start + k;
                if vertex >= self.mesh.vertices.len() {
                    continue;
                }
                let total = sv.total_weight();
                if !total.is_finite() || total <= 1e-6 {
                    continue;
                }
                let on: f32 = sv
                    .bone
                    .iter()
                    .zip(sv.weight)
                    .filter(|(b, w)| {
                        *w > 0.0 && (**b as usize) < bones && wanted.contains(&(**b as usize))
                    })
                    .map(|(_, w)| w)
                    .sum();
                if on / total >= share {
                    ids.push(vertex as u32);
                }
            }
        }
        ids
    }

    /// The equipment items the model wears as rigid meshes.
    pub fn held(&self) -> &[HeldItem] {
        &self.held
    }

    /// Each worn item's slot frame posed at `seconds` into the clip of `kind` (`None` = the bind
    /// pose): the item, the frame's origin and its three rows (the linear part, `point = origin +
    /// rows * p`), in mesh space (z up, not turned) and times the model's size factor - the frame
    /// the rigid mesh is drawn in, and so the frame its equipment object's effects draw in
    /// (`AttachEffect`'s offset `{0,0,0.7}` is the staff's head). Empty when the model wears no
    /// rigid item (lights21).
    pub fn held_frames(
        &self,
        kind: Option<ClipKind>,
        seconds: f32,
    ) -> Vec<(u16, [f32; 3], [[f32; 3]; 3])> {
        self.held_frames_variant(kind.map(|k| (k, 0)), seconds)
    }

    /// [`FigureModel::held_frames`] in a chosen variant of the movie.
    pub fn held_frames_variant(
        &self,
        movie: Option<(ClipKind, u8)>,
        seconds: f32,
    ) -> Vec<(u16, [f32; 3], [[f32; 3]; 3])> {
        if self.held.is_empty() {
            return Vec::new();
        }
        let body = self
            .parts
            .iter()
            .find(|p| !p.free && p.skeleton.bone_count() > 0);
        let want_bones = body.is_some();
        let animation = body
            .zip(
                movie
                    .and_then(|(k, v)| self.clip_variant(k, v))
                    .map(|(_, a)| a),
            )
            .filter(|(p, a)| crate::anim::clip_fits(a.track_count(), p.skeleton.bone_count()))
            .map(|(_, a)| a);
        let wanted: Vec<usize> = if want_bones {
            self.held
                .iter()
                .filter_map(|h| match h.mount {
                    HeldMount::Bone(b) => Some(b),
                    HeldMount::Free => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        let world = match (body, animation) {
            (Some(part), Some(a)) => {
                Some(part.skeleton.world_of_bones(wanted.iter().copied(), |b| {
                    a.tracks
                        .get(b)
                        .map_or_else(|| part.skeleton.reference_local(b), |t| t.sample(seconds))
                }))
            }
            (Some(part), None) => Some(
                part.skeleton
                    .world_of_bones(wanted.iter().copied(), |b| part.skeleton.reference_local(b)),
            ),
            (None, _) => None,
        };
        self.held
            .iter()
            .filter_map(|h| {
                let s = self.scale;
                let HeldMount::Bone(bone) = h.mount else {
                    // The negative-bone frame: the figure's own frame plus 3.0 m up, in the
                    // already-scaled mesh space the caller expects (z up, not turned).
                    return Some((
                        h.item,
                        [0.0, 0.0, 3.0],
                        [[s, 0.0, 0.0], [0.0, s, 0.0], [0.0, 0.0, s]],
                    ));
                };
                let m = (*world.as_ref()?.get(bone)?)?.0;
                let k = s * h.scale;
                // Column-major: column c, row r is m[c][r]; a frame row r is (m[0][r], m[1][r],
                // m[2][r]).
                let row = |r: usize| -> Option<[f32; 3]> {
                    Some([
                        *m.first()?.get(r)? * k,
                        *m.get(1)?.get(r)? * k,
                        *m.get(2)?.get(r)? * k,
                    ])
                };
                let origin = m.get(3)?;
                Some((
                    h.item,
                    [
                        *origin.first()? * s,
                        *origin.get(1)? * s,
                        *origin.get(2)? * s,
                    ],
                    [row(0)?, row(1)?, row(2)?],
                ))
            })
            .collect()
    }

    /// The figure size an effect scales by (`kDrwDimTargetSize`, 0x00870DE0): the length of the
    /// diagonal of the body mesh's box as the skin element reports it (0x008B3680), which makes the
    /// footprint square first - both horizontal extents run from the smaller of the two minima to
    /// the larger of the two maxima - so it is `sqrt(2 h^2 + z^2)` with `h` that horizontal span
    /// and `z` the height. It is the mesh's own box, not the creature's drawn size (EFFECT-02-03d).
    pub fn size(&self) -> f32 {
        self.bounds().map_or(0.0, |(a, b)| {
            let span = b.x.max(b.y) - a.x.min(a.y);
            (2.0 * span * span + (b.z - a.z) * (b.z - a.z)).sqrt()
        })
    }

    /// A skin box's pick box (RENDER-06-D21, 0x008B36D0): each axis doubled about its pair's
    /// centre (`(v - centre) * 2 + centre`), then the x and y footprint squared - both minima
    /// the smaller, both maxima the larger. The figure ray test's broad phase reads this box
    /// (0x008AC690, inline the same doubling); the plain squared box is [`Self::size`]'s.
    pub fn pick_box(lo: Vec3, hi: Vec3) -> (Vec3, Vec3) {
        let doubled = |v: f32, a: f32, b: f32| {
            let centre = (a + b) * 0.5;
            (v - centre) * 2.0 + centre
        };
        let (lo, hi) = (
            Vec3::new(
                doubled(lo.x, lo.x, hi.x),
                doubled(lo.y, lo.y, hi.y),
                doubled(lo.z, lo.z, hi.z),
            ),
            Vec3::new(
                doubled(hi.x, lo.x, hi.x),
                doubled(hi.y, lo.y, hi.y),
                doubled(hi.z, lo.z, hi.z),
            ),
        );
        let (min_x, max_x) = (lo.x.min(lo.y), hi.x.max(hi.y));
        (Vec3::new(min_x, min_x, lo.z), Vec3::new(max_x, max_x, hi.z))
    }

    /// The bind mesh's box ([`Mesh::bounds`]), measured on the first call.
    fn bounds(&self) -> Option<(Vec3, Vec3)> {
        *self.bounds.get_or_init(|| self.mesh.bounds())
    }

    /// The height of the bind pose in mesh units (for scaling and framing).
    pub fn height(&self) -> f32 {
        self.bounds().map_or(0.0, |(a, b)| b.z - a.z)
    }
}

/// The reference skeleton of an animated mesh: `animation/<stem>.bor`, the **same stem** as the
/// mesh and its clip - the engine animates a mesh only when `FindBones(mesh) and FindAnim(mesh)`
/// hold for one name (`object_building_init.lua`); no suffix is stripped.
///
/// With it, the skin of every **skinned-vertex number** the `.bor` binds (`[V<k>] { I, W }`
/// under each bone's reference record; the mesh vertex carries the number at `+0x24`): its
/// heaviest four bones, normalised. A number bound by no bone has no weight. The cranes, saws,
/// food stores, the chest and the town gate bind each number once at weight 1 (measured,
/// round 48).
fn object_skeleton(art: &Art, stem: &str) -> Option<(Skeleton, Vec<SkinVertex>)> {
    let bor = art.bor(&format!("animation/{stem}.bor"))?;
    let skeleton = Skeleton::from_bor(&bor);
    if skeleton.bones.is_empty() {
        return None;
    }
    let bones = bor.bones();
    // Bounded by the bindings the file holds: the numbers run `0..=` the highest one bound, and
    // a number can never exceed the binding count.
    let total: usize = bones.iter().map(|b| b.bindings.len()).sum();
    let numbers = bones
        .iter()
        .flat_map(|b| b.bindings.iter())
        .map(|v| v.index as usize)
        .filter(|i| *i < total)
        .max()
        .map_or(0, |m| m + 1);
    let mut lists: Vec<Vec<(u32, f32)>> = vec![Vec::new(); numbers];
    for (index, bone) in bones.iter().enumerate() {
        for binding in &bone.bindings {
            if let Some(list) = lists.get_mut(binding.index as usize) {
                if binding.weight.is_finite() && binding.weight > 0.0 {
                    list.push((index as u32, binding.weight));
                }
            }
        }
    }
    let skin = lists
        .into_iter()
        .map(|mut list| {
            // The four heaviest bones, normalised (the skinning path's width).
            list.sort_by(|a, b| b.1.total_cmp(&a.1));
            list.truncate(4);
            let sum: f32 = list.iter().map(|(_, w)| w).sum();
            let mut out = SkinVertex::ZERO;
            if sum > 1e-6 {
                for (slot, (bone, weight)) in list.into_iter().enumerate() {
                    if let (Some(b), Some(w)) = (out.bone.get_mut(slot), out.weight.get_mut(slot)) {
                        *b = bone;
                        *w = weight / sum;
                    }
                }
            }
            out
        })
        .collect();
    Some((skeleton, skin))
}

/// Roll the posed vertices about the body's long axis (`yaw`'s horizontal bearing), slide them,
/// and lift the lowest point onto the ground (FIG-JOB-14). Rotating a lying body about that axis
/// through its feet tips it onto its side without moving it off its cell.
fn apply_rest(vertices: &mut [Vertex], yaw: f32, rest: RestPose) {
    if rest == RestPose::default() {
        return;
    }
    let laid = RestPose { lift: 0.0, ..rest };
    for v in vertices.iter_mut() {
        v.position = rest_point(v.position, yaw, laid);
        v.normal = rest_direction(v.normal, yaw, rest);
    }
    if rest.ground {
        let low = vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        if low.is_finite() {
            for v in vertices.iter_mut() {
                v.position[1] -= low;
            }
        }
    }
    if rest.lift != 0.0 {
        for v in vertices.iter_mut() {
            v.position[1] += rest.lift;
        }
    }
}

/// The rest transform of a single point in a figure's own space (the rule [`apply_rest`] lays on
/// the posed vertices, without the grounding): a corpse's roll about the body's long axis and its
/// slide. The effect anchors (a corpse's loot shimmer) use it so a bone lands on the body the
/// scene actually draws (FIG-JOB-14).
pub fn rest_point(p: [f32; 3], yaw: f32, rest: RestPose) -> [f32; 3] {
    let d = rest_direction(p, yaw, rest).map(|c| c * (1.0 + rest.grow));
    [d[0] + rest.slide[0], d[1] + rest.lift, d[2] + rest.slide[1]]
}

/// The slide, lift and lean of `rest` as a matrix in mesh space, to lay on a bone palette whose
/// pose is then turned by `turn` (its sine and cosine), swapped to y up and scaled by `scale`: the
/// same points as [`rest_point`] on the turned mesh.
fn rest_in_mesh_space(rest: RestPose, yaw: f32, turn: (f32, f32), scale: f32) -> Mat4 {
    let (sin, cos) = turn;
    let there = |a: [f32; 3]| [a[0] * cos - a[1] * sin, a[2], a[0] * sin + a[1] * cos];
    let back = |b: [f32; 3]| [b[0] * cos + b[2] * sin, b[2] * cos - b[0] * sin, b[1]];
    let column = |a: [f32; 3]| {
        let [x, y, z] = back(rest_direction(there(a), yaw, rest));
        [x, y, z, 0.0]
    };
    let [x, y, z] = back([rest.slide[0], rest.lift, rest.slide[1]]).map(|c| c / scale.max(1e-6));
    Mat4([
        column([1.0, 0.0, 0.0]),
        column([0.0, 1.0, 0.0]),
        column([0.0, 0.0, 1.0]),
        [x, y, z, 1.0],
    ])
}

/// The rotation part of the rest transform (no slide), for a point or a direction: the roll, then
/// the lean.
fn rest_direction(p: [f32; 3], yaw: f32, rest: RestPose) -> [f32; 3] {
    leaned(rolled(p, yaw, rest), rest.slope)
}

/// `p` turned by the shortest way that takes the vertical to the ground's normal.
fn leaned(p: [f32; 3], slope: [f32; 2]) -> [f32; 3] {
    if slope == [0.0; 2] {
        return p;
    }
    let up = 1.0 / (1.0 + slope[0] * slope[0] + slope[1] * slope[1]).sqrt();
    // The normal is (-slope x, 1, -slope z) * up; the axis y x n = (nz, 0, -nx), its length the
    // turn's sine and `up` its cosine.
    let (ax, az) = (-slope[1] * up, slope[0] * up);
    let [x, y, z] = p;
    let along = (ax * x + az * z) / (1.0 + up);
    [
        x * up - az * y + ax * along,
        y * up + az * x - ax * z,
        z * up + ax * y + az * along,
    ]
}

/// `p` rolled about the body's long axis.
fn rolled(p: [f32; 3], yaw: f32, rest: RestPose) -> [f32; 3] {
    if rest.roll == 0.0 {
        return p;
    }
    // Rodrigues about the unit axis k = (cos yaw, 0, sin yaw).
    let (kr, cr) = rest.roll.sin_cos();
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (kx, kz) = (cos_yaw, sin_yaw);
    let [px, py, pz] = p;
    let one = 1.0 - cr;
    let dot = kx * px + kz * pz;
    // k x p = (-kz * py, kz * px - kx * pz, kx * py).
    [
        px * cr - kz * py * kr + kx * dot * one,
        py * cr + (kz * px - kx * pz) * kr,
        pz * cr + kx * py * kr + kz * dot * one,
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
    use crate::scene::Mesh;

    #[test]
    fn the_pick_box_doubles_each_axis_and_squares_the_footprint() {
        // RENDER-06-D21 (0x008B36D0): box x 0..2, y 0..1, z 0..3 doubles to x -1..3, y -0.5..1.5,
        // z -1.5..4.5, then the footprint squares over both spans: x and y both -1..3.
        let (lo, hi) = FigureModel::pick_box(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 1.0, 3.0));
        assert_eq!(lo, Vec3::new(-1.0, -1.0, -1.5));
        assert_eq!(hi, Vec3::new(3.0, 3.0, 4.5));
    }

    fn vertex(x: f32, y: f32, z: f32) -> Vertex {
        Vertex {
            position: [x, y, z],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
        }
    }

    /// A thin standing body in mesh space: feet at z = 0, head at z = 1, 0.2 thick in y. No
    /// clips, no skin: the pose is the bind pose and only the rest transform moves it.
    fn body() -> FigureModel {
        FigureModel {
            name: "test".to_string(),
            mesh: Mesh {
                name: "test".to_string(),
                vertices: vec![
                    vertex(-0.1, -0.1, 0.0),
                    vertex(0.1, -0.1, 0.0),
                    vertex(-0.1, 0.1, 0.0),
                    vertex(0.1, 0.1, 0.0),
                    vertex(-0.1, -0.1, 1.0),
                    vertex(0.1, -0.1, 1.0),
                    vertex(-0.1, 0.1, 1.0),
                    vertex(0.1, 0.1, 1.0),
                ],
                indices: Vec::new(),
                submeshes: Vec::new(),
                skin: None,
            },
            materials: Vec::new(),
            textures: Vec::new(),
            texture_files: Vec::new(),
            parts: Vec::new(),
            carry_parts: Vec::new(),
            clips: std::collections::BTreeMap::new(),
            variants: std::collections::BTreeMap::new(),
            carried: Default::default(),
            library: None,
            grip: Grip::default(),
            animset: "figure_human".to_string(),
            scale: 1.0,
            facing: MESH_FORWARD_YAW,
            skin_source: std::sync::OnceLock::new(),
            cloth: std::sync::OnceLock::new(),
            bounds: std::sync::OnceLock::new(),
            face_head: None,
            additional_skins: false,
            held: Vec::new(),
        }
    }

    fn free_item_body() -> FigureModel {
        let mut model = body();
        model.mesh.vertices = vec![vertex(0.0, 0.0, 0.0), vertex(1.0, 0.0, 0.0)];
        let skeleton = Skeleton {
            bones: vec![crate::scene::SkeletonBone {
                index: 0,
                name: "free".to_string(),
                id: Some(0),
                parent: None,
                reference_position: Vec3::ZERO,
                reference_rotation: crate::math::Quat::IDENTITY,
            }],
        };
        let skin = vec![
            SkinVertex {
                bone: [0, 0, 0, 0],
                weight: [1.0, 0.0, 0.0, 0.0],
            };
            2
        ];
        model.parts = vec![Part {
            stem: "equipment_weapon_orc_dagger".to_string(),
            file: None,
            range: 0..2,
            skin: Some(skin),
            skeleton,
            reference_inverse: vec![Mat4::IDENTITY],
            free: true,
            rig: 0,
            clip: None,
            normal_from: None,
        }];
        model.held = vec![HeldItem {
            item: 1128,
            mount: HeldMount::Free,
            scale: 1.0,
        }];
        model
    }

    /// PICTURE-SMALL / 0x007DADE0: a rigid item whose slot bone index is negative (the body
    /// lacks the bone) takes the caller's figure frame with its translation raised 3.0 in Z,
    /// unscaled by the body/item reference ratio; the record scale still applies to the mesh.
    #[test]
    fn a_rigid_item_with_no_bone_is_drawn_at_the_figure_frame_raised_three_metres() {
        let model = free_item_body();
        let posed = model.pose(None, 0.0, MESH_FORWARD_YAW);
        assert_eq!(posed[0].position, [0.0, 3.0, 0.0]);
        assert_eq!(posed[1].position, [1.0, 3.0, 0.0]);
        let frames = model.held_frames(None, 0.0);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].0, 1128);
        assert_eq!(frames[0].1, [0.0, 0.0, 3.0]);
        assert_eq!(
            frames[0].2,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );

        let scaled = free_item_body().with_scale(0.5);
        let posed = scaled.pose(None, 0.0, MESH_FORWARD_YAW);
        assert_eq!(posed[0].position, [0.0, 3.0, 0.0]);
        assert_eq!(posed[1].position, [0.5, 3.0, 0.0]);
        let frames = scaled.held_frames(None, 0.0);
        assert_eq!(frames[0].1, [0.0, 0.0, 3.0]);
        assert_eq!(
            frames[0].2,
            [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 0.5]]
        );
    }

    fn low(vertices: &[Vertex]) -> f32 {
        vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min)
    }

    fn high(vertices: &[Vertex]) -> f32 {
        vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max)
    }

    /// The body's death is chosen once; the setting is off in a test process, so this is a body
    /// that died with it on.
    #[test]
    fn a_body_keeps_its_carried_death_with_the_setting_off() {
        let movie = |duration| Animation {
            tracks: Default::default(),
            duration,
        };
        let mut model = body();
        model.clips.insert(ClipKind::Die, movie(2.0));
        assert_eq!(
            model.variant_duration(ClipKind::Die, 1),
            2.0,
            "none is made"
        );
        let made = BTreeMap::from([(ClipKind::Die, vec![movie(3.0)])]);
        assert!(model.carried.set(made).is_ok());
        assert_eq!(model.variant_duration(ClipKind::Die, 1), 3.0);
        assert_eq!(model.variant_count(ClipKind::Die), 1, "none to choose");
    }

    #[test]
    fn a_rest_pose_grounds_the_lowest_vertex_and_slides_in_renderer_space() {
        let model = body();
        let plain = model.pose_blended_carry(None, None, 0.0, None);
        assert!(low(&plain).abs() < 1e-6);
        let rest = RestPose {
            roll: 30f32.to_radians(),
            slide: [0.05, -0.02],
            ground: true,
            ..RestPose::default()
        };
        let posed = model.pose_blended_carry_rest(None, None, 0.0, None, rest);
        assert!(
            low(&posed).abs() < 1e-5,
            "the lowest point is on the ground: {}",
            low(&posed)
        );
        assert!(
            high(&posed) < high(&plain),
            "the standing body was tipped over"
        );
        // The slide is x/z in renderer space, independent of the roll: compare with the same
        // roll and no slide.
        let rolled = model.pose_blended_carry_rest(
            None,
            None,
            0.0,
            None,
            RestPose {
                slide: [0.0, 0.0],
                ..rest
            },
        );
        for (a, b) in posed.iter().zip(&rolled) {
            assert!((a.position[0] - b.position[0] - 0.05).abs() < 1e-5);
            assert!((a.position[2] - b.position[2] + 0.02).abs() < 1e-5);
        }
    }

    #[test]
    fn a_body_on_a_slope_lies_along_it_and_keeps_its_shape() {
        // Ground rising 0.5 m per metre of x and falling 0.2 per metre of z: a point flat on the
        // level lands on the plane, the vertical on its normal, and no length changes.
        let slope = [0.5, -0.2];
        let len = |p: [f32; 3]| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        for p in [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.6, 0.0, -0.8]] {
            let q = leaned(p, slope);
            assert!(
                (q[1] - (slope[0] * q[0] + slope[1] * q[2])).abs() < 1e-5,
                "{q:?}"
            );
            assert!((len(q) - 1.0).abs() < 1e-5);
        }
        let up = leaned([0.0, 1.0, 0.0], slope);
        assert!((up[0] / up[1] + 0.5).abs() < 1e-5 && (up[2] / up[1] - 0.2).abs() < 1e-5);
    }

    #[test]
    fn a_rest_on_the_palette_is_the_rest_on_the_vertices() {
        // A mesh-space point through the palette's matrix, then the turn, the swap and the size,
        // against the same point turned first and laid down after.
        let rest = RestPose {
            slide: [0.7, -0.3],
            lift: -0.15,
            slope: [0.3, 0.1],
            grow: 0.03,
            ..RestPose::default()
        };
        let (yaw, base) = (0.8f32, 1.1f32);
        let turn = (yaw - MESH_FORWARD_YAW).sin_cos();
        let grown = base * (1.0 + rest.grow);
        let turned = |p: Vec3, size: f32| {
            [
                (p.x * turn.1 - p.y * turn.0) * size,
                p.z * size,
                (p.x * turn.0 + p.y * turn.1) * size,
            ]
        };
        let m = rest_in_mesh_space(rest, yaw, turn, grown);
        for p in [Vec3::new(0.2, -0.4, 1.6), Vec3::new(-1.0, 0.3, 0.0)] {
            let gpu = turned(m.transform_point(p), grown);
            let cpu = rest_point(turned(p, base), yaw, rest);
            for (a, b) in gpu.iter().zip(cpu) {
                assert!((a - b).abs() < 1e-5, "{gpu:?} {cpu:?}");
            }
        }
    }

    #[test]
    fn the_roll_axis_is_the_drawn_bearing() {
        let model = body();
        // Facing +z (yaw = 90 degrees): the body tips about the z axis, so it falls sideways in
        // x, not in z.
        let yaw = std::f32::consts::FRAC_PI_2;
        let rest = RestPose {
            roll: 30f32.to_radians(),
            slide: [0.0, 0.0],
            ground: false,
            ..RestPose::default()
        };
        let posed = model.pose_blended_carry_rest(None, None, yaw, None, rest);
        // The head (plain y = 1, renderer) moved; the feet stayed. No point went lower than the
        // foot ring's own lowest rotated corner.
        assert!(low(&posed) < 0.0);
        assert!(high(&posed) < 1.0);
        assert!(posed.iter().any(|v| v.position[0].abs() > 0.3));
    }
}
