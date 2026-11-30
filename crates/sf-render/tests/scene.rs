// SPDX-License-Identifier: GPL-3.0-or-later
//! Scene-build tests with teeth (D19, `docs/PARITY.md` §4).
//!
//! A scene is CPU data, so every test here runs **without a GPU**. Tests that need the corpus
//! skip with a printed reason when `SPELLFORCE_CORPUS` is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::{MsbDocument, MshDocument};
use sf_game::{Cell, Figure, JobTable, MapGrid, World};
use sf_render::{
    build_scene, world_from_map_file, FigureAssets, MeshSource, SceneBuildOptions, SceneContent,
    TerrainScale,
};
use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn files_with(dir: &Path, ext: &str) -> Vec<PathBuf> {
    fn go(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
        if depth > 5 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                go(&p, ext, out, depth.saturating_add(1));
            } else if p
                .extension()
                .map(|x| x.eq_ignore_ascii_case(ext))
                .unwrap_or(false)
            {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    go(dir, ext, &mut out, 0);
    out.sort();
    out
}

/// The smallest map in the corpus, deterministically (by size, then path) — a fast world to build.
fn smallest_map(root: &Path) -> Option<PathBuf> {
    let mut maps = Vec::new();
    for rel in ["map", "Editor/maps", "Editor\\maps"] {
        let dir = root.join(rel);
        if dir.is_dir() {
            maps.extend(files_with(&dir, "map"));
        }
    }
    maps.sort_by_key(|p| {
        (
            std::fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX),
            p.clone(),
        )
    });
    maps.into_iter().next()
}

/// A map's real grid with `count` figures standing on distinct cells along the first row.
fn map_world(map: &Path, count: u16) -> sf_game::World {
    let mut world = world_from_map_file(map).unwrap();
    for i in 0..count {
        world.insert(
            i + 1,
            Figure {
                cell: Cell::new(i + 1, 1),
                ..Figure::default()
            },
        );
    }
    world
}

/// The negative control, device-less: an empty world contributes no geometry.
#[test]
fn an_empty_world_has_no_geometry() {
    let world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
    let scene = build_scene(&world, &SceneBuildOptions::default()).unwrap();
    assert_eq!(scene.stats.entities, 0);
    assert_eq!(scene.stats.nodes, 0);
    assert_eq!(scene.stats.drawn_triangles, 0);
    assert_eq!(scene.stats.drawn_vertices, 0);
    assert_eq!(scene.mesh_count(), 0);
    assert!(!scene.stats.has_geometry());
}

/// A missing mesh file is refused **with its name**, never silently drawn as nothing.
#[test]
fn a_missing_mesh_file_is_refused_with_its_name() {
    let mut world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
    world.insert(1, Figure::default());
    let options = SceneBuildOptions {
        content: SceneContent {
            object: Some(MeshSource::new("no/such/mesh.msb")),
            ..SceneContent::default()
        },
        ..SceneBuildOptions::default()
    };
    let message = build_scene(&world, &options).unwrap_err().to_string();
    assert!(message.contains("no/such/mesh.msb"), "{message}");
}

/// A real map plus a real `.msb`: the scene's counts equal what the data readers report.
#[test]
fn a_real_map_scene_matches_the_data_readers() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let Some(map) = smallest_map(&root) else {
        println!("skip: no .map in the corpus");
        return;
    };
    let mesh_path = root.join("mesh").join("building_darkelf_arcanum.msb");
    if !mesh_path.is_file() {
        println!("skip: the golden .msb is absent");
        return;
    }
    let doc = MsbDocument::load(&mesh_path).unwrap();
    let world = map_world(&map, 5);

    let options = SceneBuildOptions {
        content: SceneContent {
            object: Some(MeshSource::new(&mesh_path)),
            ..SceneContent::default()
        },
        ..SceneBuildOptions::default()
    };
    let scene = build_scene(&world, &options).unwrap();
    let stats = &scene.stats;

    // One object node per live figure, none missing a mesh.
    assert_eq!(stats.entities, 5);
    assert_eq!(stats.object_nodes, 5);
    assert_eq!(stats.entities_without_mesh, 0);

    // The object mesh's own counts are exactly the reader's.
    let object_mesh = scene
        .meshes
        .iter()
        .find(|m| m.name.contains("building_darkelf_arcanum"))
        .expect("the object mesh is in the scene");
    assert_eq!(object_mesh.triangle_count(), doc.triangle_count());
    assert_eq!(object_mesh.submesh_count(), doc.submesh_count());
    assert_eq!(object_mesh.vertex_count(), doc.vertex_count());

    // Drawn triangles = terrain + (the object mesh, once per node).
    // The terrain is the map's real height field: one vertex per cell of the `size x size` field.
    let side = u64::from(world.grid.size());
    let field = sf_map::MapDocument::load(&map)
        .unwrap()
        .height_field()
        .unwrap();
    assert_eq!(field.len() as u64, side * side);
    assert_eq!(stats.terrain_cells, side * side);
    let terrain_triangles = 2 * (side - 1) * (side - 1);
    assert_eq!(
        stats.drawn_triangles,
        terrain_triangles + doc.triangle_count() as u64 * stats.object_nodes as u64
    );

    // Materials and submeshes: the terrain's one plus the mesh's own.
    assert_eq!(stats.materials, 1 + doc.submesh_count());
    assert_eq!(stats.submeshes, 1 + doc.submesh_count());

    println!(
        "map {} ({}x{} cells): entities {}, object nodes {}, terrain cells {}, drawn triangles {}, \
         meshes {}, submeshes {}, materials {}, unique vertices {}",
        map.display(),
        world.grid.size(),
        world.grid.size(),
        stats.entities,
        stats.object_nodes,
        stats.terrain_cells,
        stats.drawn_triangles,
        stats.meshes,
        stats.submeshes,
        stats.materials,
        stats.unique_vertices,
    );
}

/// A figure with a full `.msb`+`.bsi`+`.bor`+`.bob` set is skinned; the binding is applied.
#[test]
fn a_full_figure_asset_set_is_skinned() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let Some(map) = smallest_map(&root) else {
        println!("skip: no .map in the corpus");
        return;
    };
    let stem = "figure_npc_sleepingdwarf";
    let skin_dir = root.join("skinning").join("b20");
    let animation_dir = root.join("animation");
    let mesh = skin_dir.join(format!("{stem}.msb"));
    let bsi = skin_dir.join(format!("{stem}.bsi"));
    let bor = animation_dir.join(format!("{stem}.bor"));
    let bob = animation_dir.join(format!("{stem}.bob"));
    if !(mesh.is_file() && bsi.is_file() && bor.is_file() && bob.is_file()) {
        println!("skip: the figure asset set is incomplete");
        return;
    }

    let world = map_world(&map, 1);

    let mut figure = FigureAssets::new(&mesh);
    figure.skin = Some(bsi);
    figure.skeleton = Some(bor);
    figure.animation = Some(bob);
    let options = SceneBuildOptions {
        tick: 5,
        content: SceneContent {
            figure: Some(figure),
            ..SceneContent::default()
        },
        ..SceneBuildOptions::default()
    };
    let scene = build_scene(&world, &options).unwrap();

    assert_eq!(scene.stats.figure_nodes, 1);
    assert_eq!(
        scene.stats.skinned_figures, 1,
        "the figure should be skinned; reasons: {:?}",
        scene.stats.unskinned_reasons
    );
    assert_eq!(scene.stats.unskinned_figures, 0);
    println!(
        "skinned figure: nodes {}, drawn triangles {}, unskinned {}",
        scene.stats.figure_nodes, scene.stats.drawn_triangles, scene.stats.unskinned_figures
    );
}

/// A figure whose `.bob` is absent is drawn **unskinned** and the reason is recorded — the brief's
/// "say so rather than inventing a bone map".
#[test]
fn a_figure_without_an_animation_is_drawn_unskinned_with_a_reason() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let Some(map) = smallest_map(&root) else {
        println!("skip: no .map in the corpus");
        return;
    };
    let stem = "figure_animal_bear_black";
    let skin_dir = root.join("skinning").join("b20");
    let animation_dir = root.join("animation");
    let mesh = skin_dir.join(format!("{stem}.msb"));
    let bsi = skin_dir.join(format!("{stem}.bsi"));
    let bor = animation_dir.join(format!("{stem}.bor"));
    if !(mesh.is_file() && bsi.is_file() && bor.is_file()) {
        println!("skip: the figure asset set is incomplete");
        return;
    }
    if animation_dir.join(format!("{stem}.bob")).is_file() {
        println!("skip: this figure unexpectedly has a .bob; the test needs one without");
        return;
    }

    let world = map_world(&map, 1);

    let mut figure = FigureAssets::new(&mesh);
    figure.skin = Some(bsi);
    figure.skeleton = Some(bor);
    let options = SceneBuildOptions {
        content: SceneContent {
            figure: Some(figure),
            ..SceneContent::default()
        },
        ..SceneBuildOptions::default()
    };
    let scene = build_scene(&world, &options).unwrap();

    assert_eq!(scene.stats.figure_nodes, 1);
    assert_eq!(scene.stats.skinned_figures, 0);
    assert_eq!(scene.stats.unskinned_figures, 1);
    assert!(
        !scene.stats.unskinned_reasons.is_empty(),
        "an unskinned figure must say why"
    );
    println!("unskinned reason: {:?}", scene.stats.unskinned_reasons);
}

/// A Krass `.msh` converts: every polygon is one triangle, submeshes group by material, and the
/// vertices are expanded three per triangle (the `.msh` carries one UV set per corner).
#[test]
fn a_krass_msh_mesh_converts_with_its_polygons_and_materials() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh_dir = root.join("mesh");
    let mut files = files_with(&mesh_dir, "msh");
    if files.is_empty() {
        println!("skip: no .msh in the corpus");
        return;
    }
    let path = files.remove(0);
    let doc = MshDocument::load(&path).unwrap();
    let mesh = sf_render::Mesh::from_msh(&doc, "msh");
    assert!(
        mesh.triangle_count() > 0,
        "{}: no triangle converted",
        path.display()
    );
    assert!(
        mesh.triangle_count() <= doc.polygons().len(),
        "{}: more triangles than polygons",
        path.display()
    );
    assert_eq!(mesh.vertex_count(), mesh.triangle_count() * 3);
    assert!(mesh.submesh_count() >= 1);
    assert!(mesh.submesh_count() <= doc.materials().len().max(1));
    println!(
        "{}: polygons {}, triangles {}, submeshes {}, materials {}, vertices {}",
        path.display(),
        doc.polygons().len(),
        mesh.triangle_count(),
        mesh.submesh_count(),
        doc.materials().len(),
        mesh.vertex_count()
    );
}

/// The scene-build cost on this machine, with semantics: a machine-specific observation, **not a
/// frame-time budget** (`docs/PARITY.md` §6.1's rule).
#[test]
fn the_scene_build_cost_is_measured() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let Some(map) = smallest_map(&root) else {
        println!("skip: no .map in the corpus");
        return;
    };
    let mesh_path = root.join("mesh").join("building_darkelf_arcanum.msb");
    if !mesh_path.is_file() {
        println!("skip: the golden .msb is absent");
        return;
    }
    let world = map_world(&map, 5);
    let options = SceneBuildOptions {
        content: SceneContent {
            object: Some(MeshSource::new(&mesh_path)),
            ..SceneContent::default()
        },
        terrain_scale: TerrainScale::default(),
        ..SceneBuildOptions::default()
    };

    let runs = 3u32;
    let mut best = f64::MAX;
    let mut stats = None;
    for _ in 0..runs {
        let start = std::time::Instant::now();
        let scene = build_scene(&world, &options).unwrap();
        let elapsed = start.elapsed().as_secs_f64();
        best = best.min(elapsed);
        stats = Some(scene.stats);
    }
    let stats = stats.expect("at least one build");
    println!(
        "scene build (device-less): best of {runs} = {:.3} ms for {} entities, {} drawn triangles, \
         {} unique vertices, map {}",
        best * 1000.0,
        stats.entities,
        stats.drawn_triangles,
        stats.unique_vertices,
        map.display()
    );
}
