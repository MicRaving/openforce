// SPDX-License-Identifier: GPL-3.0-or-later
//! The building flags (RENDER-01-37): the owner's flag every standing building flies, and the
//! "occupied" pennant under it.
//!
//! The engine's building draw (`CDrwBuildingObject`, 0x0089D5D0) runs the building effect pass
//! 0x0089DA20 every frame. Two of its slots hang on the building's **flag attachments** (the
//! `.bor` bones named `flag ..`, registered by `building:AddAttachments(mesh..".bor")` in
//! `object_building_init.lua`; the pass's attachment list 2):
//!
//! - slot 6, `kDrwBuildingEffectFlag` -> `BuildingFlag` (`object_effect_tests.lua`): the pole
//!   `building_flag_pole` and the skin `building_flag`, played with
//!   `Animation{file="building_flag", range=10, dim=kDrwDimTimeAbsolute}`, tinted with the owner
//!   (`Color{dim=kDrwDimPlayer}`), `restriction=kDrwCsWorld` (world-aligned: only the bone's
//!   position is taken, not its turn);
//! - slot 5, `kDrwBuildingEffectOccupied` -> `BuildingFlagOccupied`: the same flag and pole plus
//!   the skin `building_flag_occupied` (`Animation{file="building_flag_occupied", range=11}`, no
//!   owner tint). It plays when the building's kind is **not** one of the worker buildings of
//!   0x006C7600 (a tower, a hut, a headquarters: always), or when one is and its worker count
//!   (record `@45`, decomp `+0x31`) is not 0.
//!
//! The slot numbers are the order of the `kDrwBuildingEffect*` constants the tolua table
//! 0x007D42C0 registers (Flame 0, FlameSound 1, Build 2, Smoke 3, Destroy 4, Occupied 5, Flag 6,
//! Light 7 ..). The garrison shooter of a tower (unit 833) itself is invisible by data (body
//! item 2323 `system_element_invis`, a crossbow with no mesh): what the original shows on a
//! tower is this flag and pennant, and the tower's arrows.

use crate::art::Art;
use crate::math::Vec3;
use crate::scene::{Material, Mesh, Skeleton, TextureData};
use crate::std_camera::to_render;
use sf_assets::{BorDocument, MsbDocument};

/// The flag's skin and clip (`flics.flag`).
pub const FLAG_MESH: &str = "building_flag";
/// Seconds per loop of the flag's clip (`range=10`, absolute time).
pub const FLAG_RANGE: f32 = 10.0;
/// The occupied pennant's skin and clip (`flics.flag_occupied`).
pub const OCCUPIED_MESH: &str = "building_flag_occupied";
/// Seconds per loop of the pennant's clip (`range=11`).
pub const OCCUPIED_RANGE: f32 = 11.0;
/// The pole both hang on (`flics.flagpole`).
pub const POLE_MESH: &str = "building_flag_pole";

/// The building kinds 0x006C7600 answers "yes" for: the ones that fly the occupied pennant only
/// while a worker is in them. Every other kind flies it always. (No `GameData.cff` column
/// matches the list: `WorkerPlaces` is 1 for the towers too, `MaxWorkers` 0 for some of these.)
const WORKER_KINDS: [u8; 61] = [
    4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 23, 24, 26, 27, 28, 29, 31, 33, 34, 36, 44, 46,
    47, 48, 49, 51, 52, 53, 55, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 75, 77, 78, 79, 80, 82, 83,
    88, 89, 90, 91, 92, 93, 94, 95, 96, 99, 100, 137,
];

/// Whether a building of `kind` with `workers` inside flies the occupied pennant (0x0089DA20
/// with 0x006C7600 and 0x006C69E0).
pub fn flies_occupied(kind: u8, workers: u8) -> bool {
    !WORKER_KINDS.contains(&kind) || workers > 0
}

/// The flag attachment points of a building drawn from `stems` (its body meshes): every bone
/// whose name holds `flag` (`Bip Bone flag 01`, `Bip Bone flag01`) in the stems' `.bor`s, at its
/// reference position, in mesh space (game axes, z up).
pub fn flag_points(art: &Art, stems: &[String]) -> Vec<[f32; 3]> {
    let mut out = Vec::new();
    for stem in stems {
        if stem.contains("decal") || stem.contains("frame") {
            continue;
        }
        let Some(bytes) = art.read(&format!("animation/{stem}.bor")) else {
            continue;
        };
        let Ok(bor) = BorDocument::parse(&bytes) else {
            continue;
        };
        let skeleton = Skeleton::from_bor(&bor);
        let world = skeleton.world_reference();
        for (bone, m) in skeleton.bones.iter().zip(&world) {
            if bone.name.to_ascii_lowercase().contains("flag") {
                let p = m.transform_point(Vec3::ZERO).to_array();
                if p.iter().all(|v| v.is_finite()) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// A static mesh in renderer space (y up) with its materials and textures: the flag pole.
pub fn load_static(art: &Art, name: &str) -> Option<(Mesh, Vec<Material>, Vec<TextureData>)> {
    let bytes = art.read(&format!("mesh/{name}.msb"))?;
    let doc = MsbDocument::parse(&bytes).ok()?;
    let (mut mesh, _) = Mesh::from_msb(&doc, name.to_string(), None);
    let mut materials = Vec::new();
    let mut textures: Vec<TextureData> = Vec::new();
    for sm in &doc.submeshes {
        let texture_name = sm.material_texture_name();
        let texture = texture_name.as_deref().and_then(|t| {
            let data = art.texture(t)?;
            textures.push(data);
            Some(textures.len() - 1)
        });
        let mut material = Material::from_block(sm.material_name(), texture, &sm.material_raw);
        material.promote_translucent_sheet(texture.and_then(|t| textures.get(t)));
        material.classify(0, Some(name), texture_name.as_deref());
        materials.push(material);
    }
    for v in &mut mesh.vertices {
        v.position = to_render(Vec3::from_array(v.position)).to_array();
        v.normal = to_render(Vec3::from_array(v.normal)).to_array();
    }
    Some((mesh, materials, textures))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_tower_always_flies_the_pennant_a_workshop_only_when_manned() {
        // The crossbow tower (13) is not a worker building: always.
        assert!(flies_occupied(13, 0));
        // The human sawmill (4): only with a worker in it.
        assert!(!flies_occupied(4, 0));
        assert!(flies_occupied(4, 1));
        assert!(!flies_occupied(137, 0));
    }

    #[test]
    fn the_worker_list_is_sorted_and_unique() {
        assert!(WORKER_KINDS.is_sorted_by(|a, b| a < b));
    }
}
