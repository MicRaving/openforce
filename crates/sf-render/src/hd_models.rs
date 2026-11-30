// SPDX-License-Identifier: GPL-3.0-or-later
//! The `hd_models` switch (`docs/spec/ASSETS-03-HDMESH.md`, ASSETS-03-9): when it is on and the
//! curated folder holds `models_hd/<stem>.glb`, a model loads that refined mesh instead of the
//! shipped `.msb`; otherwise the shipped mesh loads, exactly as before.
//!
//! The HD mesh becomes the engine's own [`Mesh`] (u32 indices, the same `Vertex` layout and, for
//! a figure, [`SkinVertex`]es indexing the same `.bor` skeleton), so the renderer draws it by
//! the one path it draws every mesh, and a figure goes through the same skinning (the GPU
//! compute pass of perf4) driven by the original `.bob` clips.
//!
//! The switch is process-wide, like [`crate::wind`]'s override: the app sets it from the
//! settings file ([`set_hd_models`]); tools and captures may set it with the environment
//! variable `OPENFORCE_HD_MODELS=1`. Models already built keep their mesh; the switch applies to
//! what loads next (a map load).
//!
//! An HD file is only taken when it fits the mesh it replaces: the same submesh count and
//! bounding box, and for a figure the same skeleton (bone count and names). Anything else is
//! the shipped mesh — never a half-matching model.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use sf_assets::gamedata::{GamedataDir, LooseFolder, Sources, ARCHIVE_ENV};
use sf_assets::gltf::{read_glb, HdMesh};
use sf_assets::MsbDocument;

use crate::scene::{Mesh, Skeleton, SkinVertex, SubMeshRange, Vertex};

/// The environment variable that switches HD models on for a tool or capture run.
pub const HD_MODELS_ENV: &str = "OPENFORCE_HD_MODELS";

/// Moved vertices as `(vertex, new position)`.
type VertexMoves = Vec<(u32, [f32; 3])>;

struct State {
    enabled: bool,
    dir: Option<GamedataDir>,
    /// Where the files are read from ([`pack_sources`]), built on the first lookup.
    sources: Option<Sources>,
    /// Parsed files by lower-case stem; `None` caches "no usable file".
    cache: HashMap<String, Option<Arc<HdMesh>>>,
    /// The moves of [`skinned_head_mesh`] by lower-case stem; dropped with `cache`.
    under_hair: HashMap<String, Arc<VertexMoves>>,
    /// The asset-layer generation the cache and the sources were built under.
    generation: u64,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        let enabled = std::env::var(HD_MODELS_ENV)
            .map(|v| v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        Mutex::new(State {
            enabled,
            dir: GamedataDir::resolve(),
            sources: None,
            cache: HashMap::new(),
            under_hair: HashMap::new(),
            generation: sf_assets::gamedata::layers_generation(),
        })
    })
}

/// Switch HD models on or off for the models that load from now on.
pub fn set_hd_models(enabled: bool) {
    if let Ok(mut s) = state().lock() {
        if s.enabled != enabled {
            s.cache.clear();
            s.under_hair.clear();
        }
        s.enabled = enabled;
    }
}

/// Whether HD models are on.
pub fn hd_models_enabled() -> bool {
    state().lock().map(|s| s.enabled).unwrap_or(false)
}

/// Objects within this distance of the camera (world units) draw their refined mesh; beyond it
/// the shipped twin (ASSETS-03-11). `OPENFORCE_HD_RADIUS` overrides it (`0` never draws one).
///
/// The default is **unbounded**: the original has no distance switch at all (ASSETS-03-12 rule 1:
/// one mesh per model, no LOD list in `VEC_Mesh::Load` 0x005F4220), so a refined mesh draws
/// wherever its model draws. The 60-unit default of round 41 was ours and hid every refined mesh
/// 60..120 units away, which is the whole town at the RPG camera's normal range.
pub fn lod_radius() -> f32 {
    static RADIUS: OnceLock<f32> = OnceLock::new();
    *RADIUS.get_or_init(|| {
        std::env::var("OPENFORCE_HD_RADIUS")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(DEFAULT_LOD_RADIUS)
    })
}

/// The default [`lod_radius`]: every distance (the original's rule).
pub const DEFAULT_LOD_RADIUS: f32 = f32::INFINITY;

/// The curated folder the refined meshes are read from (`None`: none resolved). The game's shell
/// reads it to say whether a `models_hd` folder exists at all (ASSETS-03-12 rule 4).
pub fn gamedata_dir() -> Option<GamedataDir> {
    state().lock().ok().and_then(|s| s.dir.clone())
}

/// Point the lookup at another curated folder (tests and tools; the game uses the resolved one).
pub fn set_gamedata_dir(dir: GamedataDir) {
    if let Ok(mut s) = state().lock() {
        s.dir = Some(dir);
        s.sources = None;
        s.cache.clear();
        s.under_hair.clear();
    }
}

/// Where the HD models of `dir` are read from: the pack (`openforce.ofpak`, ASSETS-04-PACK) first
/// with the loose `models_hd/` folder behind it, when the folder holds a pack and has no loose
/// `models_hd/` of its own (a published model set arrives as a pack) or
/// `OPENFORCE_GAMEDATA_ARCHIVE=1` asks for it; otherwise the loose folder alone, as before. A pack
/// that lacks a model never hides a loose file: the folder stays the fallback.
fn pack_sources(dir: &GamedataDir) -> Sources {
    let pack_wanted = dir.has_archive()
        && (!dir.models_hd_dir().is_dir()
            || std::env::var_os(ARCHIVE_ENV).is_some_and(|v| v == "1"));
    if pack_wanted {
        Sources::archive_then_folder(dir)
    } else if dir.folder_pack_path("models_hd").is_file() {
        // The installer's models_hd.ofpak: the loose folder first (it may still hold the
        // converter's manifest), the pack behind it.
        Sources::for_dir(dir)
    } else {
        // The session's asset layers (the enabled mods', a variant's) first, then the folder.
        let mut all = Sources::layers_only();
        all.push(Arc::new(LooseFolder::new(dir.root())));
        all
    }
}

/// How many distinct HD model files were found and parsed so far (gpumem-r60 probe: proof that the
/// `hd_models` switch took effect in a run).
static HD_MODELS_LOADED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The number of distinct HD model files loaded so far in this process.
pub fn hd_models_loaded() -> u64 {
    HD_MODELS_LOADED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The parsed HD file for `stem`, when the switch is on and one exists.
fn lookup(stem: &str) -> Option<Arc<HdMesh>> {
    let mut s = state().lock().ok()?;
    if !s.enabled {
        return None;
    }
    // The asset layers changed (a session started or ended, the mods were switched): what was
    // parsed under the old layers is dropped and the sources are built again.
    let generation = sf_assets::gamedata::layers_generation();
    if s.generation != generation {
        s.generation = generation;
        s.cache.clear();
        s.under_hair.clear();
        s.sources = None;
    }
    let key = stem.to_ascii_lowercase();
    if let Some(hit) = s.cache.get(&key) {
        return hit.clone();
    }
    if s.sources.is_none() {
        s.sources = s.dir.as_ref().map(pack_sources);
    }
    // The cooked twin first (`cooked_mesh`, ASSETS-03-17): a file that does not read falls back
    // to the glTF, so a stale or damaged cooked file never hides a model.
    let cooked = s
        .sources
        .as_ref()
        .and_then(|src| {
            src.read(&format!(
                "models_hd/{key}.{}",
                crate::cooked_mesh::EXTENSION
            ))
        })
        .and_then(|b| crate::cooked_mesh::read_ofm(&b).ok());
    let found = cooked.or_else(|| {
        let from_pack = s
            .sources
            .as_ref()
            .and_then(|src| src.read(&format!("models_hd/{key}.glb")));
        // The loose folder's own case-insensitive probe stays the fallback (a case-sensitive
        // file system, a name the converter wrote in mixed case).
        let bytes = from_pack.or_else(|| {
            s.dir
                .as_ref()
                .and_then(|d| d.hd_model(stem))
                .and_then(|path| std::fs::read(path).ok())
        });
        bytes.and_then(|b| read_glb(&b).ok())
    });
    let found = found.map(Arc::new);
    if found.is_some() {
        HD_MODELS_LOADED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    s.cache.insert(key, found.clone());
    found
}

/// Whether the HD file was made from this very mesh: the same submesh split and bounding box.
fn fits(hd: &HdMesh, doc: &MsbDocument) -> bool {
    if hd.submeshes.len() != doc.submeshes.len() {
        return false;
    }
    let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1e-3);
    close(hd.bounds.0, doc.bounding_box.0) && close(hd.bounds.1, doc.bounding_box.1)
}

/// The HD replacement of a static mesh (`None`: draw the shipped one).
pub fn static_mesh(stem: &str, doc: &MsbDocument) -> Option<Mesh> {
    let hd = lookup(stem)?;
    if !fits(&hd, doc) {
        return None;
    }
    Some(to_mesh(&hd, stem, false))
}

/// The HD replacement of a skinned figure part bound to `skeleton` (`None`: draw the shipped
/// one). The file's joints must be the skeleton's bones, in order.
pub fn skinned_mesh(stem: &str, doc: &MsbDocument, skeleton: &Skeleton) -> Option<Mesh> {
    let hd = lookup(stem)?;
    if !fits(&hd, doc) || hd.bones.len() != skeleton.bones.len() {
        return None;
    }
    let same_bones = hd
        .bones
        .iter()
        .zip(&skeleton.bones)
        .all(|(a, b)| a.name.eq_ignore_ascii_case(&b.name));
    let skinned = hd.submeshes.iter().all(|sm| sm.skin.is_some());
    if !same_bones || !skinned {
        return None;
    }
    Some(to_mesh(&hd, stem, true))
}

/// [`skinned_mesh`] of a **head** mesh (a `sql_head` row's): the refined face is held under the
/// hair pieces the shipped face lies under ([`crate::face_head::refined_under_hair`],
/// FACE-02-44). `shipped` builds the shipped mesh it is compared with; it is only called the first
/// time a stem is asked for (the moves are kept: the same files give the same moves).
pub fn skinned_head_mesh(
    stem: &str,
    doc: &MsbDocument,
    skeleton: &Skeleton,
    shipped: impl FnOnce() -> Mesh,
) -> Option<Mesh> {
    let mut mesh = skinned_mesh(stem, doc, skeleton)?;
    let key = stem.to_ascii_lowercase();
    let kept = state()
        .lock()
        .ok()
        .and_then(|s| s.under_hair.get(&key).cloned());
    let moves = match kept {
        Some(moves) => moves,
        None => {
            let shipped = shipped();
            let moves = Arc::new(crate::face_head::refined_under_hair(
                (&shipped.vertices, shipped.indices.as_chunks::<3>().0),
                (&mesh.vertices, mesh.indices.as_chunks::<3>().0),
            ));
            if let Ok(mut s) = state().lock() {
                s.under_hair.insert(key, moves.clone());
            }
            moves
        }
    };
    for (at, position) in moves.iter() {
        if let Some(v) = mesh.vertices.get_mut(*at as usize) {
            v.position = *position;
        }
    }
    Some(mesh)
}

/// Whether `stem`'s HD file (when the switch is on) carries a skin on every submesh: an animated
/// object can then be drawn refined, shut and posed alike (OBJECT-01-08).
pub fn has_skin(stem: &str) -> bool {
    lookup(stem)
        .is_some_and(|hd| !hd.bones.is_empty() && hd.submeshes.iter().all(|sm| sm.skin.is_some()))
}

/// An HD file as the engine's mesh: submeshes concatenated in order, `u32` indices rebased.
pub fn to_mesh(hd: &HdMesh, name: &str, with_skin: bool) -> Mesh {
    let vertex_total: usize = hd.submeshes.iter().map(|s| s.vertices.len()).sum();
    let mut vertices: Vec<Vertex> = Vec::with_capacity(vertex_total);
    let mut skin: Vec<SkinVertex> = Vec::with_capacity(if with_skin { vertex_total } else { 0 });
    let mut indices: Vec<u32> = Vec::new();
    let mut submeshes: Vec<SubMeshRange> = Vec::with_capacity(hd.submeshes.len());
    for (material, sm) in hd.submeshes.iter().enumerate() {
        let base = u32::try_from(vertices.len()).unwrap_or(u32::MAX);
        let first_index = indices.len();
        let count = u32::try_from(sm.vertices.len()).unwrap_or(0);
        vertices.extend(sm.vertices.iter().map(|v| Vertex {
            position: v.position,
            normal: v.normal,
            uv: v.uv,
        }));
        if with_skin {
            let source = sm.skin.as_deref().unwrap_or(&[]);
            skin.extend((0..sm.vertices.len()).map(|i| match source.get(i) {
                Some(s) => SkinVertex {
                    bone: s.bone.map(u32::from),
                    weight: s.weight,
                },
                None => SkinVertex::ZERO,
            }));
        }
        // An index past the submesh's vertices is dropped with its triangle, never drawn wild.
        for tri in sm.indices.as_chunks::<3>().0 {
            if tri.iter().all(|&i| i < count) {
                indices.extend(tri.iter().map(|&i| i + base));
            }
        }
        submeshes.push(SubMeshRange {
            first_index,
            index_count: indices.len() - first_index,
            material,
        });
    }
    Mesh {
        name: name.to_string(),
        vertices,
        indices,
        submeshes,
        skin: with_skin.then_some(skin),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing, clippy::unwrap_used)]

    use super::*;
    use sf_assets::gltf::{HdSkin, HdSubMesh, HdVertex};

    fn tri_mesh(skin: bool) -> HdMesh {
        let v = |x: f32| HdVertex {
            position: [x, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
        };
        let sm = HdSubMesh {
            vertices: vec![v(0.0), v(1.0), v(2.0)],
            indices: vec![0, 1, 2, 0, 1, 7],
            texture: None,
            skin: skin.then(|| {
                vec![
                    HdSkin {
                        bone: [3, 0, 0, 0],
                        weight: [1.0, 0.0, 0.0, 0.0]
                    };
                    3
                ]
            }),
        };
        HdMesh {
            submeshes: vec![sm.clone(), sm],
            bones: Vec::new(),
            bounds: ([0.0; 3], [2.0, 0.0, 0.0]),
        }
    }

    #[test]
    fn a_model_set_in_a_pack_loads_and_a_loose_file_is_the_fallback() {
        let root = std::env::temp_dir().join(format!("of-hdpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = GamedataDir::at(&root);
        std::fs::create_dir_all(&root).unwrap();
        let glb = sf_assets::gltf::write_glb(&tri_mesh(false));
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "models_hd/packed_one.glb",
            glb.clone(),
        ));
        std::fs::write(dir.archive_path(), writer.finish().unwrap()).unwrap();
        // A pack and no loose `models_hd/`: the pack is read, the folder stays behind it.
        let sources = pack_sources(&dir);
        assert_eq!(sources.all().len(), 2);
        assert!(sources.read("models_hd/packed_one.glb").is_some());
        // The mixed-case probe is not needed for a pack name: stems are lower-cased.
        set_gamedata_dir(dir.clone());
        set_hd_models(true);
        assert!(lookup("Packed_One").is_some());
        assert!(lookup("absent").is_none());
        // A loose `models_hd/` beside the pack wins the default: the folder alone is read.
        std::fs::create_dir_all(dir.models_hd_dir()).unwrap();
        std::fs::write(dir.models_hd_dir().join("loose_one.glb"), &glb).unwrap();
        assert_eq!(pack_sources(&dir).all().len(), 1);
        set_gamedata_dir(dir);
        assert!(lookup("loose_one").is_some());

        // The installer's models_hd.ofpak: the folder keeps only the converter's manifest and
        // the pack serves the models (the loose folder first, the pack behind it).
        let again = std::env::temp_dir().join(format!("of-hdm-folderpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&again);
        let folder = GamedataDir::at(&again);
        std::fs::create_dir_all(folder.models_hd_dir()).unwrap();
        std::fs::write(folder.models_hd_dir().join("manifest.json"), b"{}").unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new("models_hd/in_pack.glb", glb));
        std::fs::write(
            folder.folder_pack_path("models_hd"),
            writer.finish().unwrap(),
        )
        .unwrap();
        assert!(pack_sources(&folder)
            .read("models_hd/in_pack.glb")
            .is_some());
        set_gamedata_dir(folder);
        assert!(lookup("in_pack").is_some());
        let _ = std::fs::remove_dir_all(&again);

        set_hd_models(false);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn submeshes_concatenate_and_a_wild_index_is_dropped() {
        let mesh = to_mesh(&tri_mesh(true), "t", true);
        assert_eq!(mesh.vertices.len(), 6);
        assert_eq!(mesh.indices, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(mesh.submeshes[1].first_index, 3);
        assert_eq!(mesh.submeshes[1].material, 1);
        assert_eq!(mesh.skin.as_ref().map(|s| s[4].bone[0]), Some(3));
    }

    #[test]
    fn a_static_mesh_carries_no_skin() {
        assert!(to_mesh(&tri_mesh(false), "t", false).skin.is_none());
    }
}
