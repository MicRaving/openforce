// SPDX-License-Identifier: GPL-3.0-or-later
//! The monument's animation (RENDER-01-26, FIG-JOB-T4 rule 12): the claim effect's banners.
//!
//! A monument's own object library row has no movies: the engine gives it a
//! `CDrwMonumentObject` and hangs the claim effect's sub-objects on it
//! (`object/object_nature_init.lua`: `AddNewMonument`; `object/object_effect_monument.lua`:
//! `MonumentClaim`). That effect is where the animation lives: two banners per monument, each a
//! skin (`flics.banner_*`, the `building_<race>_monument_flag_grey` meshes) played with
//! `Animation{file="building_monument_flag_anim", range=3}`, tinted by the owner
//! (`Color{dim=kDrwDimPlayer}`). The shipped mesh has a 19-bone skeleton and the clip 19 tracks,
//! bound ordinally; unlike a figure it has no `.bsi`, so its vertex weights come from the `.bor`
//! bindings (the same records a `.bsi` maps).
//!
//! The three states the owner asks for: **idle** (the banners wave), **working** while a
//! production runs (`progress > 0`; the engine's `kGdEffectMonumentActive` beam and smoke are the
//! effects pass's, see `apps/openforce/src/effects_view.rs`) and **summoning** while the hero
//! monument produces a hero (`ProductionItem::Hero`; the engine's `MaterializeInMonument`/
//! `kGdEffectHeroAppears`). A race monument's titan production (`kGdEffectTitanProduction`, the
//! `figure_titan_*` statue movies in `object_effect_monument.lua`) is not reached: the sim's
//! catalog has no titan production row yet.

use crate::anim::Animation;
use crate::art::Art;
use crate::math::{Mat4, Vec3};
use crate::objects::object_transform;
use crate::scene::{Material, Mesh, Skeleton, SubMeshRange, TextureData, Vertex};
use crate::std_camera::to_render as to_render_vec;
use sf_assets::{BorDocument, MsbDocument};
use sf_game::rts::monument::ProductionItem;
use sf_game::rts::Monument;
use sf_view::{Cell, MonumentSnap};

/// Mesh-space (game axes, z up) to renderer space (y up), as the objects and figures do.
fn to_render(a: [f32; 3]) -> [f32; 3] {
    to_render_vec(Vec3::from_array(a)).to_array()
}

/// The clip time the claim effect stretches the banner animation over (`MonumentClaim`:
/// `Animation{file="building_monument_flag_anim", range=3}`), seconds per loop.
pub const BANNER_RANGE: f32 = 3.0;

/// The rally point flag (RTS-01-43): the `Rally` test effect's skin (`flics.rallyflag`,
/// `object_effect_mesh.lua`) and its clip (`object_effect_tests.lua`:
/// `Animation{file="effect_flag_rallypoint", range=10, dim=kDrwDimTimeAbsolute}`).
pub const RALLY_FLAG_MESH: &str = "effect_flag_rallypoint";
/// The rally flag's clip, played over [`RALLY_FLAG_RANGE`] seconds a loop.
pub const RALLY_FLAG_CLIP: &str = "effect_flag_rallypoint";
/// Seconds per loop of the rally flag's clip (`range=10`).
pub const RALLY_FLAG_RANGE: f32 = 10.0;

/// Which of the monument's three drawing states it is in (ours for the names; the effects are
/// the engine's, see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonumentClip {
    /// Nothing queued: the banners wave.
    Idle,
    /// A production is running: the banners and the engine's `MonumentActive` beam/smoke.
    Working,
    /// The hero monument is producing a hero: the banners and `MaterializeInMonument`.
    Summoning,
}

/// The state a monument draws in. A `progress` over 0 is a production in progress
/// (`crates/sf-game/src/rts/monument.rs`); the queue's front names what is being produced.
pub fn monument_clip(m: &Monument) -> MonumentClip {
    if m.owner == 0 || m.progress == 0 {
        return MonumentClip::Idle;
    }
    match m.queue.front().map(|p| p.item) {
        Some(ProductionItem::Hero(_)) => MonumentClip::Summoning,
        _ => MonumentClip::Working,
    }
}

/// [`monument_clip`] on a monument as the view hands it out.
pub fn snap_clip(m: &MonumentSnap) -> MonumentClip {
    if m.owner == 0 || !m.active {
        return MonumentClip::Idle;
    }
    if m.summoning {
        MonumentClip::Summoning
    } else {
        MonumentClip::Working
    }
}

/// [`claimed_record`] on a monument as the view hands it out.
pub fn snap_claimed_record(m: &MonumentSnap) -> Option<(u32, u32)> {
    (m.owner != 0).then_some((crate::effects::library::MONUMENT_CLAIMED, m.kind))
}

impl MonumentClip {
    /// The state's name, for the scenario probes.
    pub fn name(self) -> &'static str {
        match self {
            MonumentClip::Idle => "Idle",
            MonumentClip::Working => "Working",
            MonumentClip::Summoning => "Summoning",
        }
    }
}

/// The effect object the engine hangs on a working monument of this object id
/// (`object_effect_register.lua`, `RegisterEffect(kGdEffectMonumentWorking, <id>, ...)`); the
/// bindstone (`0x301`) and an unknown id use the bindstone's `BindstoneActive`.
pub fn working_effect(kind: u16) -> &'static str {
    match kind {
        0x303 => "HumanMonumentActive",
        0x304 => "DwarfMonumentActive",
        0x305 => "ElfMonumentActive",
        0x306 => "DarkelfMonumentActive",
        0x307 => "OrcMonumentActive",
        0x308 => "TrollMonumentActive",
        0x309 => "HeroMonumentActive",
        _ => "BindstoneActive",
    }
}

/// The open-ended effect record a claimed monument carries (EFFECT-02-07): the claim
/// (0x006B9D30) fires `kGdEffectMonumentClaimed` from the special to itself with length 0, and
/// the record lives as long as the special's slot holds it - while the monument is held. The
/// register picks the object by the monument's object id, so the pair is `(kind, line)` =
/// `(21, object id)`. An unclaimed monument (owner 0) carries none.
///
/// What the record draws is the effect's sub-objects: the eyes' `StarBurst`s of `MonumentClaim`
/// and, on the hero monument (`HeroMonumentClaimed`), the six brazier fires. Its banner skins are
/// the scene's own nodes (`live.rs`), and the effect pass does not draw skins.
pub fn claimed_record(m: &Monument) -> Option<(u32, u32)> {
    (m.owner != 0).then_some((crate::effects::library::MONUMENT_CLAIMED, u32::from(m.kind)))
}

/// One banner of a monument: its mesh, its two placements and its scale, all from the engine's
/// `MonumentClaim` registrations (`object_effect_monument.lua`; `banner1`, `banner2`,
/// `bannerscale`, default 1). The offsets are game space (z up) from the monument's anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BannerLook {
    /// The chunk-2050 `ObjectID` of the monument.
    pub kind: u16,
    /// The banner skin (`flics.banner_*`, the `*_flag_grey` mesh).
    pub mesh: &'static str,
    pub first: [f32; 3],
    pub second: [f32; 3],
    pub scale: f32,
}

/// The banners of the seven monument types, in the effect script's registration order.
pub const BANNER_LOOKS: [BannerLook; 7] = [
    BannerLook {
        kind: 0x303,
        mesh: "building_human_monument_flag_grey",
        first: [2.9, -4.4, 4.2],
        second: [-2.9, -4.4, 4.2],
        scale: 1.0,
    },
    BannerLook {
        kind: 0x304,
        mesh: "building_dwarf_monument_flag_grey",
        first: [1.45, -3.45, 1.45],
        second: [-1.3, -3.45, 1.45],
        scale: 1.0,
    },
    BannerLook {
        kind: 0x305,
        mesh: "building_elf_monument_flag_grey",
        first: [1.85, -3.2, 2.45],
        second: [-1.9, -3.2, 2.45],
        scale: 1.0,
    },
    BannerLook {
        kind: 0x306,
        mesh: "building_darkelf_monument_flag_grey",
        first: [2.0, -4.0, 2.65],
        second: [-2.0, -4.0, 2.65],
        scale: 0.8,
    },
    BannerLook {
        kind: 0x307,
        mesh: "building_orc_monument_flag_grey",
        first: [1.85, -3.2, 2.55],
        second: [-1.9, -3.2, 2.55],
        scale: 1.0,
    },
    BannerLook {
        kind: 0x308,
        mesh: "building_troll_monument_flag_grey",
        first: [1.92, -3.0, 1.95],
        second: [-1.75, -3.2, 1.95],
        scale: 0.8,
    },
    BannerLook {
        kind: 0x309,
        mesh: "worlditem_hero_monument_flag_grey",
        first: [3.1, -4.0, 3.7],
        second: [-2.95, -4.0, 3.7],
        scale: 1.0,
    },
];

/// The banner look of a monument object id.
pub fn banner_look(kind: u16) -> Option<&'static BannerLook> {
    BANNER_LOOKS.iter().find(|b| b.kind == kind)
}

/// A posed banner model: the shipped skin, its `.bor` skeleton, the `.bor`'s vertex weights and
/// the claim effect's clip.
pub struct BannerModel {
    /// The bind-pose mesh, in renderer space (y up).
    pub mesh: Mesh,
    pub materials: Vec<Material>,
    pub textures: Vec<TextureData>,
    skeleton: Skeleton,
    reference_inverse: Vec<Mat4>,
    /// Per vertex: `(bone, weight)` from the `.bor` bindings, normalised at load.
    weights: Vec<Vec<(usize, f32)>>,
    animation: Animation,
    /// The bind-pose mesh in game space (z up), for the deformation.
    bind: Vec<Vertex>,
    /// Seconds the effect stretches one loop of the clip over (`Animation{range=..}`).
    range: f32,
}

impl BannerModel {
    /// Load a banner skin (`mesh/<name>.msb`), its skeleton (`animation/<name>.bor`), the
    /// `.bor`'s weights and the clip (`animation/building_monument_flag_anim.bob`). `None` when a
    /// file is missing or the skeleton and the clip do not pair.
    pub fn load(art: &Art, mesh_name: &str) -> Option<BannerModel> {
        Self::load_clip(art, mesh_name, "building_monument_flag_anim", BANNER_RANGE)
    }

    /// The rally point flag (RTS-01-43): the same kind of `.bor`-weighted skin as a banner, with
    /// its own clip looped over 10 s.
    pub fn load_rally_flag(art: &Art) -> Option<BannerModel> {
        Self::load_clip(art, RALLY_FLAG_MESH, RALLY_FLAG_CLIP, RALLY_FLAG_RANGE)
    }

    /// Load a `.bor`-weighted skin with the clip `animation/<clip>.bob`, played over `range`
    /// seconds a loop.
    pub fn load_clip(art: &Art, mesh_name: &str, clip: &str, range: f32) -> Option<BannerModel> {
        let bytes = art.read(&format!("mesh/{mesh_name}.msb"))?;
        let doc = MsbDocument::parse(&bytes).ok()?;
        let bor_bytes = art.read(&format!("animation/{mesh_name}.bor"))?;
        let bor = BorDocument::parse(&bor_bytes).ok()?;
        let skeleton = Skeleton::from_bor(&bor);
        let clip_bytes = art.read(&format!("animation/{clip}.bob"))?;
        let clip = Animation::from_bob(&sf_assets::BobDocument::parse(&clip_bytes).ok()?);
        // The engine's guard (RENDER-06-I6): no more tracks than bones.
        if !crate::anim::clip_fits(clip.track_count(), skeleton.bone_count()) {
            return None;
        }
        let (mesh, _) = Mesh::from_msb(&doc, mesh_name.to_string(), None);
        let mut materials = Vec::new();
        let mut textures: Vec<TextureData> = Vec::new();
        let mut texture_of: std::collections::BTreeMap<String, usize> = Default::default();
        for sm in &doc.submeshes {
            let texture_name = sm.material_texture_name();
            let texture = texture_name.as_deref().and_then(|name| {
                if let Some(i) = texture_of.get(name) {
                    return Some(*i);
                }
                let data = art.texture(name)?;
                textures.push(data);
                texture_of.insert(name.to_string(), textures.len() - 1);
                Some(textures.len() - 1)
            });
            let mut material = Material::from_block(sm.material_name(), texture, &sm.material_raw);
            material.promote_translucent_sheet(texture.and_then(|t| textures.get(t)));
            material.classify(0, Some(mesh_name), texture_name.as_deref());
            materials.push(material);
        }
        let reference_inverse = skeleton
            .world_reference()
            .iter()
            .map(|m| m.inverse_rigid())
            .collect();
        // The `.bor` binds **skinned-vertex numbers** (`[V<k>] { I }`); a mesh vertex carries its
        // number at `+0x24` (the `.msb` splits one number into several vertices at UV and normal
        // seams). Round 48: the bindings were read by mesh vertex index, which put the seams'
        // copies on the wrong bones.
        let bones = bor.bones();
        let numbers: usize = bones.iter().map(|b| b.bindings.len()).sum();
        let mut by_number: Vec<Vec<(usize, f32)>> = vec![Vec::new(); numbers];
        for (bone, block) in bones.iter().enumerate() {
            for binding in &block.bindings {
                if let Some(list) = by_number.get_mut(binding.index as usize) {
                    if binding.weight.is_finite() && binding.weight > 0.0 {
                        list.push((bone, binding.weight));
                    }
                }
            }
        }
        let mut weights: Vec<Vec<(usize, f32)>> = doc
            .submeshes
            .iter()
            .flat_map(|sm| sm.vertices.iter())
            .map(|v| {
                by_number
                    .get(u32::from_le_bytes(v.bone_indices) as usize)
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        weights.resize(mesh.vertices.len(), Vec::new());
        for list in &mut weights {
            let total: f32 = list.iter().map(|(_, w)| *w).sum();
            if total > 1e-6 && total.is_finite() {
                for (_, w) in list.iter_mut() {
                    *w /= total;
                }
            } else {
                list.clear();
            }
            if list.len() > 4 {
                list.truncate(4);
                let total: f32 = list.iter().map(|(_, w)| *w).sum();
                if total > 1e-6 {
                    for (_, w) in list.iter_mut() {
                        *w /= total;
                    }
                }
            }
        }
        let bind = mesh.vertices.clone();
        let mut static_mesh = mesh;
        for v in &mut static_mesh.vertices {
            v.position = to_render(v.position);
            v.normal = to_render(v.normal);
        }
        Some(BannerModel {
            mesh: static_mesh,
            materials,
            textures,
            skeleton,
            reference_inverse,
            weights,
            animation: clip,
            bind,
            range: if range.is_finite() && range > 0.0 {
                range
            } else {
                BANNER_RANGE
            },
        })
    }

    /// The scale of the clip in the effect (`Animation{range=3}` for a banner) applied to the
    /// clip's own length: the wave is stretched over `range` seconds and loops. 0..1.
    pub fn clip_phase(&self, seconds: f32) -> f32 {
        let t = if seconds.is_finite() {
            seconds.rem_euclid(self.range)
        } else {
            0.0
        };
        t / self.range
    }

    /// The banner posed `seconds` into the claim effect's loop, in renderer space (y up), around
    /// its own origin. The `.bor` bindings supply the skin weights (a banner has no `.bsi`).
    pub fn pose(&self, seconds: f32) -> Vec<Vertex> {
        let time = self.clip_phase(seconds) * self.animation.duration;
        let pose = self.animation.pose_at(time);
        let world = self.skeleton.world_pose(&pose);
        let matrices: Vec<Mat4> = world
            .iter()
            .zip(&self.reference_inverse)
            .map(|(w, r)| *w * *r)
            .collect();
        let mut out = Vec::with_capacity(self.bind.len());
        for (i, v) in self.bind.iter().enumerate() {
            let list = self.weights.get(i).map(Vec::as_slice).unwrap_or(&[]);
            if list.is_empty() {
                out.push(Vertex {
                    position: to_render(v.position),
                    normal: to_render(v.normal),
                    uv: v.uv,
                });
                continue;
            }
            let mut p = Vec3::ZERO;
            let mut n = Vec3::ZERO;
            for (bone, weight) in list {
                let Some(m) = matrices.get(*bone) else {
                    continue;
                };
                p = p + m
                    .transform_point(Vec3::from_array(v.position))
                    .scale(*weight);
                n = n + m
                    .transform_vector(Vec3::from_array(v.normal))
                    .scale(*weight);
            }
            out.push(Vertex {
                position: to_render(p.to_array()),
                normal: to_render(n.normalize_or(Vec3::Y).to_array()),
                uv: v.uv,
            });
        }
        out
    }

    /// The mesh index ranges are shared by every instance; a copy for one node.
    pub fn instance(&self, name: &str) -> Mesh {
        Mesh {
            name: name.to_string(),
            vertices: self.mesh.vertices.clone(),
            indices: self.mesh.indices.clone(),
            submeshes: self.mesh.submeshes.clone(),
            skin: None,
        }
    }

    /// The submesh ranges (for a caller that rebuilds the material list).
    pub fn ranges(&self) -> &[SubMeshRange] {
        &self.mesh.submeshes
    }

    /// The banner posed `seconds` into its clip **and carried by the wind** (RENDER-04, the one
    /// wind): the clip's own wave with the wind's push laid over it, the cloth twin of the figure
    /// capes (`cloth::wind_push`). `wind` is the frame's direction in game x/y (renderer x/z) and
    /// `speed` the effective wind's speed in world units a second.
    ///
    /// The bend is ours: the engine's banner is the shipped clip alone, and the owner's item is
    /// that a banner answers the same wind as every plant and flag. The hem - the banner's low
    /// edge, away from its pole - takes the most (the square of its share of the drop), and a
    /// travelling wave along the span keeps the cloth rippling instead of sliding as one sheet.
    pub fn pose_wind(&self, seconds: f32, wind: [f32; 2], speed: f32) -> Vec<Vertex> {
        let mut out = self.pose(seconds);
        if !(speed.is_finite() && speed > 0.0) || !(wind[0].is_finite() && wind[1].is_finite()) {
            return out;
        }
        let (lo, hi) = out.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| {
            (lo.min(v.position[1]), hi.max(v.position[1]))
        });
        let height = (hi - lo).max(0.05);
        let amp = speed * BANNER_SAIL;
        for v in &mut out {
            // Renderer space is y up; the hem is the low edge.
            let down = ((hi - v.position[1]) / height).clamp(0.0, 1.0);
            let along = v.position[0] * wind[0] + v.position[2] * wind[1];
            let phase = seconds * BANNER_WAVE - along * BANNER_RIPPLE + v.position[1] * 1.3;
            let wave = 0.55 + 0.45 * phase.sin();
            let k = amp * down * down * wave;
            v.position[0] += wind[0] * k;
            v.position[2] += wind[1] * k;
        }
        out
    }
}

/// How far the wind's speed carries a banner's hem (ours): a 20 u/s wind moves it about 0.4
/// world units, a visible sail on a banner two units tall, and nothing at calm.
pub const BANNER_SAIL: f32 = 0.02;
/// The banner's flap, radians a second (ours): a little quicker than the crowns' sway so the
/// cloth reads as cloth beside the trees.
pub const BANNER_WAVE: f32 = 2.6;
/// The flap's travel along the banner's span, radians a world unit (ours).
pub const BANNER_RIPPLE: f32 = 0.9;

/// The node transform of one banner: the monument's placed transform, the banner's offset in
/// game space (turned with the monument) and the effect's scale.
pub fn banner_transform(cell: Cell, ground: f32, angle: u16, at: [f32; 3], scale: f32) -> Mat4 {
    let base = object_transform(cell, ground, angle);
    let offset = Mat4::from_translation(to_render_vec(Vec3::from_array(at)));
    base * offset * Mat4::from_scale(scale)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use sf_game::rts::monument::Production;
    use sf_game::rts::Monument;
    use std::collections::VecDeque;

    fn monument(kind: u16, owner: u16) -> Monument {
        Monument {
            object: 7,
            kind,
            cell: Cell::new(10, 10),
            angle: 0,
            owner,
            capacity: 3,
            timer: 0,
            exit: None,
            progress: 0,
            duration: 30,
            power: 0,
            power_max: 0,
            queue: VecDeque::new(),
        }
    }

    #[test]
    fn a_monument_plays_idle_working_or_summoning() {
        let mut m = monument(0x303, 1);
        assert_eq!(monument_clip(&m), MonumentClip::Idle, "nothing queued");
        m.progress = 10;
        m.queue.push_back(Production {
            figure: 2,
            item: ProductionItem::Worker,
            creo: 0,
            tag: 0,
        });
        assert_eq!(monument_clip(&m), MonumentClip::Working);
        // The hero monument's hero is the summoning state.
        let mut hero = monument(0x309, 1);
        hero.progress = 10;
        hero.queue.push_back(Production {
            figure: 3,
            item: ProductionItem::Hero(0),
            creo: 0,
            tag: 0,
        });
        assert_eq!(monument_clip(&hero), MonumentClip::Summoning);
        // Unclaimed: idle whatever the queue says.
        let mut unowned = monument(0x303, 0);
        unowned.progress = 10;
        assert_eq!(monument_clip(&unowned), MonumentClip::Idle);
    }

    #[test]
    fn a_claimed_monument_carries_the_claim_record_of_its_object_id() {
        // 0x006B9D30: kind 0x15 with no length, keyed by the special's object id.
        assert_eq!(claimed_record(&monument(0x309, 1)), Some((21, 0x309)));
        assert_eq!(claimed_record(&monument(0x303, 2)), Some((21, 0x303)));
        // The bindstone carries one too; the register has no row for it (drawn: nothing).
        assert_eq!(claimed_record(&monument(0x301, 1)), Some((21, 0x301)));
        // Unclaimed: no record.
        assert_eq!(claimed_record(&monument(0x309, 0)), None);
    }

    #[test]
    fn every_monument_has_its_banner_and_working_effect() {
        // The seven object ids of `object_effect_register.lua` (0x303..0x309).
        for kind in 0x303..=0x309u16 {
            let look = banner_look(kind).unwrap_or_else(|| panic!("no banner for {kind:#x}"));
            assert!(!look.mesh.is_empty());
            assert!(!working_effect(kind).is_empty());
        }
        assert!(banner_look(0x301).is_none(), "the bindstone has no banner");
        assert_eq!(working_effect(0x301), "BindstoneActive");
        // The human banner sits on both sides of the monument (banner1/banner2).
        let human = banner_look(0x303).unwrap();
        assert!(human.first[0] > 0.0 && human.second[0] < 0.0);
        assert!((human.scale - 1.0).abs() < 1e-6);
        // Trolls and dark elves shrink theirs (`bannerscale = 0.8`).
        assert!((banner_look(0x308).unwrap().scale - 0.8).abs() < 1e-6);
        assert!((banner_look(0x306).unwrap().scale - 0.8).abs() < 1e-6);
    }
}
