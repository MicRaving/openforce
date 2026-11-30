// SPDX-License-Identifier: GPL-3.0-or-later
//! An animated object drawn from its **refined** mesh (OBJECT-01-08): the HD conversion carries
//! the object's binding (each refined vertex skinned like the source vertex it came from, on the
//! same-stem `.bor`), and the pose drives the refined vertices. Converted in-process into a scratch
//! folder; skips without `SPELLFORCE_INSTALL`. Its own test binary: the HD switch is process-wide.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::figure_anim::ClipKind;
use sf_render::figure_model::FigureModel;
use sf_render::math::Vec3;
use sf_render::Art;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?;
    let install = PathBuf::from(install);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// The objects whose mesh ships its own rig (mesh stem, clip stem).
const OBJECTS: [(&str, &str); 9] = [
    (
        "building_human_foodstore_crane",
        "building_human_foodstore_crane",
    ),
    (
        "building_darkelf_foodstore_crane",
        "building_darkelf_foodstore_crane",
    ),
    ("building_human_sawmill_saw", "building_human_sawmill_saw"),
    ("building_elf_sawmill_saw", "building_elf_sawmill_saw"),
    (
        "building_human_smeltingworks_ramp",
        "building_human_smeltingworks_ramp",
    ),
    ("building_troll_stone_cutter", "building_troll_stone_cutter"),
    ("worlditem_poisonplant", "worlditem_poisonplant"),
    ("building_orc_foodstore_box", "building_orc_foodstore_box"),
    (
        "nature_prop_treasurechest",
        "nature_prop_treasurechest_open",
    ),
];

/// The connected pieces of a mesh (triangles, and vertices at one position).
fn pieces(vertices: &[sf_render::Vertex], indices: &[u32]) -> Vec<Vec<usize>> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut parent: Vec<usize> = (0..vertices.len()).collect();
    let join = |parent: &mut Vec<usize>, a: usize, b: usize| {
        let (ra, rb) = (root(parent, a), root(parent, b));
        if ra != rb {
            parent[ra] = rb;
        }
    };
    for tri in indices.as_chunks::<3>().0 {
        let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        join(&mut parent, a, b);
        join(&mut parent, b, c);
    }
    let mut at: std::collections::HashMap<[i64; 3], usize> = Default::default();
    for (i, v) in vertices.iter().enumerate() {
        let key = v.position.map(|c| (c * 10_000.0).round() as i64);
        match at.get(&key) {
            Some(&j) => join(&mut parent, i, j),
            None => {
                at.insert(key, i);
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..vertices.len() {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    groups.into_values().collect()
}

fn distortion(rest: &[sf_render::Vertex], posed: &[sf_render::Vertex], piece: &[usize]) -> f32 {
    let step = (piece.len() / 48).max(1);
    let sample: Vec<usize> = piece.iter().step_by(step).copied().collect();
    let p = |vs: &[sf_render::Vertex], i: usize| Vec3::from_array(vs[i].position);
    let (mut size, mut worst) = (0.0f32, 0.0f32);
    for (k, &a) in sample.iter().enumerate() {
        for &b in &sample[k + 1..] {
            let d0 = (p(rest, a) - p(rest, b)).length();
            let d1 = (p(posed, a) - p(posed, b)).length();
            size = size.max(d0);
            worst = worst.max((d1 - d0).abs());
        }
    }
    if size < 1e-4 {
        0.0
    } else {
        worst / size.max(0.05)
    }
}

/// With HD models on and a tool-8 conversion, every animated object is drawn from its refined
/// mesh, posed by its clip, and every refined piece the conversion binds to one bone stays an
/// isometry at twelve clip times (within 0.1 % of its size), as the shipped pieces do.
#[test]
fn a_refined_animated_object_is_posed_and_keeps_its_rigid_pieces() {
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let root = std::env::temp_dir().join(format!("objectr2_hd_{}", std::process::id()));
    let models = root.join("models_hd");
    std::fs::create_dir_all(&models).unwrap();
    let mut skins: Vec<Vec<sf_assets::gltf::HdSkin>> = Vec::new();
    for (stem, _) in OBJECTS {
        let msb =
            sf_assets::MsbDocument::parse(&art.read(&format!("mesh/{stem}.msb")).unwrap()).unwrap();
        let bor =
            sf_assets::BorDocument::parse(&art.read(&format!("animation/{stem}.bor")).unwrap())
                .unwrap();
        let (hd, stats) = sf_meshhd::build(
            &msb,
            None,
            Some(&bor),
            sf_meshhd::Category::of_name(stem),
            &sf_meshhd::HdOptions::default(),
        );
        assert!(stats.skin_gap.is_none(), "{stem}: {:?}", stats.skin_gap);
        let skin: Vec<_> = hd
            .submeshes
            .iter()
            .flat_map(|sm| sm.skin.clone().unwrap_or_default())
            .collect();
        assert!(
            !hd.bones.is_empty() && !skin.is_empty(),
            "{stem}: the conversion carries a skin"
        );
        skins.push(skin);
        std::fs::write(
            models.join(format!("{stem}.glb")),
            sf_assets::gltf::write_glb(&hd),
        )
        .unwrap();
    }
    sf_render::hd_models::set_gamedata_dir(sf_assets::GamedataDir::at(&root));
    sf_render::hd_models::set_hd_models(true);
    let mut failures = Vec::new();
    for ((stem, clip), skin) in OBJECTS.iter().zip(&skins) {
        let clip_name = (clip != stem).then_some(*clip);
        let model = FigureModel::load_object_clip(&art, &[stem.to_string()], None, clip_name)
            .unwrap_or_else(|| panic!("{stem} loads"));
        let shipped =
            sf_assets::MsbDocument::parse(&art.read(&format!("mesh/{stem}.msb")).unwrap()).unwrap();
        let shipped_count: usize = shipped.submeshes.iter().map(|s| s.vertices.len()).sum();
        assert_eq!(
            model.mesh.vertices.len(),
            skin.len(),
            "{stem}: drawn from the refined mesh"
        );
        assert!(
            model.mesh.vertices.len() >= shipped_count,
            "{stem}: refined, never coarser"
        );
        let duration = model.clip_duration(ClipKind::Idle).unwrap();
        let rest = model.pose(Some(ClipKind::Idle), 0.0, 0.0);
        let one_bone = |i: usize| {
            let s = &skin[i];
            (s.weight[0] > 0.999).then_some(s.bone[0])
        };
        let rigid: Vec<Vec<usize>> = pieces(&model.mesh.vertices, &model.mesh.indices)
            .into_iter()
            .filter(|g| g.len() >= 3)
            .filter(|g| {
                one_bone(g[0]).is_some() && g.iter().all(|&i| one_bone(i) == one_bone(g[0]))
            })
            .collect();
        let (mut worst, mut moved) = (0.0f32, 0.0f32);
        for step in 1..=12 {
            let posed = model.pose(Some(ClipKind::Idle), duration * step as f32 / 12.0, 0.0);
            for (a, b) in rest.iter().zip(&posed) {
                moved = moved
                    .max((Vec3::from_array(a.position) - Vec3::from_array(b.position)).length());
            }
            for g in &rigid {
                worst = worst.max(distortion(&rest, &posed, g));
            }
        }
        eprintln!(
            "{stem}: refined {} vertices (shipped {shipped_count}), {} rigid pieces, worst {worst:.5}, moves {moved:.2}",
            model.mesh.vertices.len(),
            rigid.len()
        );
        assert!(moved > 0.05, "{stem}: the refined pose moves nothing");
        if worst > 1e-3 || rigid.is_empty() {
            failures.push((stem, worst, rigid.len()));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        failures.is_empty(),
        "refined rigid pieces that change shape: {failures:?}"
    );
}
