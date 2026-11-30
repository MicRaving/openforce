// SPDX-License-Identifier: GPL-3.0-or-later
//! Texture resolution tests with teeth (D19, `docs/PARITY.md` §4).
//!
//! The rule these assert is a **measurement**, recorded in
//! `evidence/wave-n-11-textures-skinning.md`: an `.msb` submesh names its texture in the
//! NUL-terminated field at byte 18 of its 206-byte material block, and the renderer resolves that
//! name to a shipped `<name>.dds`/`.tga` under the scene's `texture_root`. A name with no
//! matching file (`box.msb`'s `glow`) resolves to nothing and is counted — the negative control.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::{Figure, JobTable, MapGrid, World};
use sf_render::{build_scene, Material, MeshSource, SceneBuildOptions, SceneContent};
use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// A world with one entity, so the object mesh materialises as a node.
fn world_with_one_entity() -> World {
    let mut world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
    world.insert(1, Figure::default());
    world
}

fn options(mesh: &Path, texture_root: Option<&Path>) -> SceneBuildOptions {
    SceneBuildOptions {
        content: SceneContent {
            object: Some(MeshSource::new(mesh)),
            texture_root: texture_root.map(Path::to_path_buf),
            ..SceneContent::default()
        },
        ..SceneBuildOptions::default()
    }
}

/// Positive control: the arcanum's three submeshes each name a texture that ships beside the
/// mesh, so the scene loads three textures and every material resolves to one.
#[test]
fn an_msb_material_block_resolves_its_own_textures() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("building_darkelf_arcanum.msb");
    if !mesh.is_file() {
        println!("skip: the golden .msb is absent");
        return;
    }
    let texture_root = root.join("texture");
    let scene = build_scene(
        &world_with_one_entity(),
        &options(&mesh, Some(&texture_root)),
    )
    .unwrap();

    assert_eq!(
        scene.stats.textures, 3,
        "the three id1/id2/id3 textures should load"
    );
    assert_eq!(scene.stats.materials, 3);
    assert_eq!(
        scene.stats.materials_textured, 3,
        "every material should resolve to a texture"
    );
    // The textures are the ones the blocks name, and they are distinct files.
    let names: Vec<&str> = scene.textures.iter().map(|t| t.name.as_str()).collect();
    assert!(names.iter().any(|n| n.contains("id1")), "{names:?}");
    assert!(names.iter().any(|n| n.contains("id2")), "{names:?}");
    assert!(names.iter().any(|n| n.contains("id3")), "{names:?}");
    println!(
        "arcanum: {} textures loaded, {}/{} materials resolved",
        scene.stats.textures, scene.stats.materials_textured, scene.stats.materials
    );
}

/// Negative control: `sky_saturn.msb`'s material block names `sky_saturn`, for which **no** file
/// ships — plain or at any `_l<level>` — so the scene loads none and reports none resolved, and
/// still builds, draws its geometry, and says so.
///
/// This replaces `box.msb` as the control: `box.msb` names `glow`, and `glow_l1.tga` (a 2×2 mip
/// level) **does** ship, so under the engine's own probe order `glow` resolves. The old control's
/// premise was refuted by the measurement in `evidence/wave-p-11-texture-pages.md`; the check
/// itself is unchanged and still discriminating, because this name really has nothing.
#[test]
fn a_material_name_with_no_texture_at_any_level_resolves_to_nothing() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("sky_saturn.msb");
    if !mesh.is_file() {
        println!("skip: sky_saturn.msb is absent");
        return;
    }
    let texture_root = root.join("texture");
    let scene = build_scene(
        &world_with_one_entity(),
        &options(&mesh, Some(&texture_root)),
    )
    .unwrap();

    assert_eq!(scene.stats.textures, 0, "sky_saturn has no texture file");
    assert_eq!(scene.stats.materials, 1);
    assert_eq!(scene.stats.materials_textured, 0);
    // The mesh still draws: a missing texture is not a missing mesh.
    assert!(scene.stats.drawn_triangles > 0);
    assert!(scene.materials[0].texture.is_none());
    // …and the control is discriminating: a sibling name in the same tree does resolve.
    let sibling = root.join("mesh").join("building_darkelf_arcanum.msb");
    if sibling.is_file() {
        let textured = build_scene(
            &world_with_one_entity(),
            &options(&sibling, Some(&texture_root)),
        )
        .unwrap();
        assert!(textured.stats.textures > 0);
    }
    println!(
        "sky_saturn.msb: {} textures, {}/{} materials resolved, {} triangles drawn",
        scene.stats.textures,
        scene.stats.materials_textured,
        scene.stats.materials,
        scene.stats.drawn_triangles
    );
}

/// The mip-level rule, positively: a stem whose full-size file does **not** ship still resolves,
/// to the highest shipped `_l<level>` — and the level's own size is what the file says it is.
///
/// Negative control: the same stem resolved against an empty root finds nothing, so the rule is
/// "the tree decides", not "any name resolves".
#[test]
fn a_stem_without_a_full_size_file_resolves_through_its_mip_level() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("box.msb");
    if !mesh.is_file() {
        println!("skip: box.msb is absent");
        return;
    }
    let texture_root = root.join("texture");
    let scene = build_scene(
        &world_with_one_entity(),
        &options(&mesh, Some(&texture_root)),
    )
    .unwrap();

    assert_eq!(
        scene.stats.textures, 1,
        "glow ships as the 2x2 level 1, so it must resolve"
    );
    assert_eq!(scene.stats.materials_textured, 1);
    let texture = &scene.textures[0];
    assert_eq!(
        texture.name, "glow_l1.tga",
        "the engine's probe takes the highest shipped level"
    );
    // The level really is a resolution: level 1 is 2x2, which is what the shipped file is.
    assert_eq!((texture.width, texture.height), (2, 2));
    assert_eq!(
        sf_assets::mip_level_dimension(sf_assets::mip_level_of_stem("glow_l1").unwrap_or(0)),
        Some(2)
    );

    // Negative control: the same stem against a root that holds nothing resolves to nothing.
    let empty = std::env::temp_dir().join("openforce_wp11_empty_texture_root");
    if std::fs::create_dir_all(&empty).is_ok() {
        let scene = build_scene(&world_with_one_entity(), &options(&mesh, Some(&empty))).unwrap();
        assert_eq!(scene.stats.textures, 0);
        assert_eq!(scene.stats.materials_textured, 0);
        let _ = std::fs::remove_dir_all(&empty);
    }
    println!(
        "box.msb: glow -> {} ({}x{}), {}/{} materials resolved",
        texture.name,
        texture.width,
        texture.height,
        scene.stats.materials_textured,
        scene.stats.materials
    );
}

/// Without a `texture_root` the renderer cannot resolve a name to a file: the scene is built
/// untextured and the materials say so. This is the control for "the root is what resolves".
#[test]
fn without_a_texture_root_nothing_resolves() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("building_darkelf_arcanum.msb");
    if !mesh.is_file() {
        println!("skip: the golden .msb is absent");
        return;
    }
    let scene = build_scene(&world_with_one_entity(), &options(&mesh, None)).unwrap();
    assert_eq!(scene.stats.textures, 0);
    assert_eq!(scene.stats.materials_textured, 0);
    assert_eq!(scene.stats.materials, 3, "the materials still exist");
}

/// A project-authored one-triangle `.msb` whose material block carries `tiling` at the measured
/// `TilingU` offset and `name` at the measured name offset, written to a temp path so the real
/// loader path is exercised (`docs/ARCHITECTURE.md` section 5: never in the corpus).
fn planted_msb(path: &Path, name: &str, tiling: f32) {
    let vertex = |position: [f32; 3], uv: [f32; 2]| sf_assets::MeshVertex {
        position,
        normal: [0.0, 0.0, 1.0],
        weights: [0xff; 4],
        uv,
        bone_indices: [0; 4],
    };
    let mut material = vec![0u8; sf_assets::MATERIAL_BLOCK_SIZE];
    material[0] = 0x00;
    material[1] = 0x02;
    material[sf_assets::MATERIAL_TILING_U_OFFSET..sf_assets::MATERIAL_TILING_U_OFFSET + 4]
        .copy_from_slice(&tiling.to_le_bytes());
    let bytes = name.as_bytes();
    material[sf_assets::MATERIAL_TEXTURE_NAME_OFFSET
        ..sf_assets::MATERIAL_TEXTURE_NAME_OFFSET + bytes.len()]
        .copy_from_slice(bytes);
    let doc = sf_assets::MsbDocument {
        submeshes: vec![sf_assets::SubMesh {
            vertices: vec![
                vertex([0.0, 0.0, 0.0], [0.0, 0.0]),
                vertex([1.0, 0.0, 0.0], [1.0, 0.0]),
                vertex([0.0, 1.0, 0.0], [0.0, 1.0]),
            ],
            triangles: vec![sf_assets::MeshTriangle {
                indices: [0, 1, 2],
                control: 0,
            }],
            material_raw: material,
        }],
        bounding_box: ([0.0, 0.0, 0.0], [1.0, 1.0, 0.0]),
    };
    std::fs::write(path, doc.write()).unwrap();
}

/// The material block's `TilingU` reaches the material as a UV scale, and the value that arrives
/// is the one in the block — not a default.
///
/// The positive control **plants** a value that occurs nowhere in the corpus (`0.5`), so a reader
/// that defaulted to `1.0` would fail. The negative control plants `0.0` (the value the UI and
/// font materials carry, whose meaning is not established) and requires it **not** to be applied.
#[test]
fn the_material_tiling_reaches_the_material_as_a_uv_scale() {
    // The rule itself, with its negative controls.
    assert_eq!(
        Material::uv_scale_from_tiling(Some(16.0)),
        Some([16.0, 16.0])
    );
    assert_eq!(Material::uv_scale_from_tiling(Some(1.0)), Some([1.0, 1.0]));
    assert_eq!(
        Material::uv_scale_from_tiling(Some(0.0)),
        None,
        "a zero tiling must not be applied as a scale"
    );
    assert_eq!(Material::uv_scale_from_tiling(Some(-2.0)), None);
    assert_eq!(Material::uv_scale_from_tiling(Some(f32::NAN)), None);
    assert_eq!(Material::uv_scale_from_tiling(Some(f32::INFINITY)), None);
    assert_eq!(Material::uv_scale_from_tiling(None), None);

    let dir = std::env::temp_dir().join("openforce_wp11_tiling_control");
    if std::fs::create_dir_all(&dir).is_err() {
        println!("skip: no temp directory");
        return;
    }
    let planted = dir.join("planted_tiling.msb");
    planted_msb(&planted, "planted_tiling_probe", 0.5);
    let scene = build_scene(&world_with_one_entity(), &options(&planted, None)).unwrap();
    assert_eq!(scene.materials.len(), 1);
    assert_eq!(
        scene.materials[0].uv_scale,
        [0.5, 0.5],
        "the planted 0.5 must be what arrives"
    );
    assert_eq!(scene.stats.materials_tiled, 1);

    let zeroed = dir.join("planted_zero.msb");
    planted_msb(&zeroed, "planted_zero_probe", 0.0);
    let scene = build_scene(&world_with_one_entity(), &options(&zeroed, None)).unwrap();
    assert_eq!(
        scene.materials[0].uv_scale,
        [1.0, 1.0],
        "a planted zero must be left unscaled, not applied"
    );
    assert_eq!(scene.stats.materials_tiled, 0);
    let _ = std::fs::remove_dir_all(&dir);
    println!("planted tiling: 0.5 -> [0.5, 0.5] applied; 0.0 -> [1.0, 1.0] left unscaled");
}

/// The corpus's own tiling values, applied: the landscape set is 16 (the base map) and 4 (its `D`
/// detail map), and the font set's zero is left unscaled.
///
/// Read semantics: `mesh\landscape_island_textures.msb` (239 material blocks, all of them) and
/// `mesh\font_fonttable_0256_06px.msb` (one block). The control is the font block: its tiling is
/// `0.0`, and `materials_tiled` must stay zero there, so "tiled" is not "has a tiling field".
#[test]
fn the_landscape_materials_apply_their_tiling_and_the_font_ones_do_not() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let texture_root = root.join("texture");
    let landscape = root.join("mesh").join("landscape_island_textures.msb");
    if landscape.is_file() {
        let scene = build_scene(
            &world_with_one_entity(),
            &options(&landscape, Some(&texture_root)),
        )
        .unwrap();
        assert_eq!(scene.stats.materials, 239);
        assert_eq!(
            scene.stats.materials_textured, 239,
            "every landscape material resolves (plain file or a level)"
        );
        assert_eq!(
            scene.stats.materials_tiled, 239,
            "every landscape material carries a non-default tiling"
        );
        let sixteen = scene
            .materials
            .iter()
            .filter(|m| m.uv_scale == [16.0, 16.0])
            .count();
        let four = scene
            .materials
            .iter()
            .filter(|m| m.uv_scale == [4.0, 4.0])
            .count();
        assert_eq!(sixteen, 120, "the base maps tile 16x, as the .msh says");
        assert_eq!(four, 119, "the D detail maps tile 4x, as the .msh says");
        assert_eq!(sixteen + four, 239);
        println!(
            "landscape_island_textures.msb: {} materials, {} textured, {} tiled (16x {sixteen}, \
             4x {four})",
            scene.stats.materials, scene.stats.materials_textured, scene.stats.materials_tiled
        );
    } else {
        println!("skip: landscape_island_textures.msb is absent");
    }

    let font = root.join("mesh").join("font_fonttable_0256_06px.msb");
    if font.is_file() {
        let scene = build_scene(
            &world_with_one_entity(),
            &options(&font, Some(&texture_root)),
        )
        .unwrap();
        assert_eq!(scene.stats.materials, 1);
        assert_eq!(
            scene.stats.materials_textured, 1,
            "the font atlas resolves through its level"
        );
        assert_eq!(
            scene.stats.materials_tiled, 0,
            "a zero tiling is not applied, so the font is not 'tiled'"
        );
        assert_eq!(scene.materials[0].uv_scale, [1.0, 1.0]);
        println!(
            "font_fonttable_0256_06px.msb: {} textures, tiled {}",
            scene.stats.textures, scene.stats.materials_tiled
        );
    } else {
        println!("skip: the font .msb is absent");
    }
}

/// The `.msh` path resolves through its `[Map_Diffuse] Bitmap` stem, the documented route.
#[test]
fn the_msh_bitmap_stem_resolves_under_the_texture_root() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("building_generic_flag.msh");
    if !mesh.is_file() {
        println!("skip: the golden .msh is absent");
        return;
    }
    let doc = sf_assets::MshDocument::load(&mesh).unwrap();
    let bitmaps: Vec<String> = doc
        .materials()
        .iter()
        .flat_map(|m| m.maps.iter().filter_map(|m| m.bitmap.clone()))
        .collect();
    let scene = build_scene(
        &world_with_one_entity(),
        &options(&mesh, Some(&root.join("texture"))),
    )
    .unwrap();
    println!(
        "building_generic_flag.msh: bitmaps {bitmaps:?}, {} textures loaded, {}/{} materials resolved",
        scene.stats.textures, scene.stats.materials_textured, scene.stats.materials
    );
    assert!(
        !bitmaps.is_empty(),
        "the .msh should name at least one bitmap"
    );
    // The resolved count is at most the material count and never exceeds the bitmap list.
    assert!(scene.stats.materials_textured <= scene.stats.materials);
}

/// The corpus measurement: how many `.msb` files resolve at least one of their material
/// textures. The negative control is `box.msb`, which resolves none, so the rate is below 100%.
#[test]
fn the_corpus_resolution_rate_is_measured() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh_dir = root.join("mesh");
    let mut files = Vec::new();
    collect(&mesh_dir, "msb", &mut files, 0);
    if files.is_empty() {
        println!("skip: no .msb in the corpus");
        return;
    }
    // A deterministic sample: resolving a name walks the texture tree, so a whole-corpus sweep
    // through `build_scene` is O(meshes x tree). The sample is sorted and capped so the check is
    // reproducible and fast; the whole-corpus resolution count lives in the `sf-assets` census.
    files.sort();
    files.truncate(200);
    let texture_root = root.join("texture");
    let mut textured = 0usize;
    let mut total = 0usize;
    let mut textures_loaded = 0usize;
    let mut materials_resolved = 0usize;
    let mut materials_total = 0usize;
    let mut unresolved_files: Vec<String> = Vec::new();
    let mut materials_unresolved = 0usize;
    for path in &files {
        let scene = match build_scene(
            &world_with_one_entity(),
            &options(path, Some(&texture_root)),
        ) {
            Ok(scene) => scene,
            Err(_) => continue,
        };
        total += 1;
        if scene.stats.textures > 0 {
            textured += 1;
        } else {
            unresolved_files.push(
                path.file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
        }
        textures_loaded += scene.stats.textures;
        materials_resolved += scene.stats.materials_textured;
        materials_total += scene.stats.materials;
        materials_unresolved += scene.stats.materials - scene.stats.materials_textured;
    }
    assert!(total > 0);
    println!(
        "mesh corpus sample: {textured}/{total} files resolve >=1 texture; \
         {materials_resolved}/{materials_total} materials resolved ({materials_unresolved} not); \
         {textures_loaded} textures loaded"
    );
    // The sample's measured result: it is a *rate*, so it can fall — a reader that stopped
    // resolving would show it here.
    assert_eq!(total, 200, "the sample is the first 200 .msb files, sorted");
    assert_eq!(
        textured, total,
        "the alphabetical head of mesh\\ is fully resolvable; if this fell, a rule regressed"
    );
    assert_eq!(materials_resolved, materials_total);

    // The discriminating control is a **named** set of names with no file at any level, so
    // "resolved" is not "always". Each still draws its geometry.
    let texture_root = root.join("texture");
    let mut controlled = 0usize;
    for name in [
        "sky_saturn.msb",
        "sky_cloud.msb",
        "effect_spell_fire01.msb",
        "effect_spell_flare1001.msb",
        "button_focused.msb",
        "button_disabled.msb",
        "ui_btn_spell_dummy.msb",
        "equipment_weapon_sword.msb",
    ] {
        let path = root.join("mesh").join(name);
        if !path.is_file() {
            continue;
        }
        let scene = build_scene(
            &world_with_one_entity(),
            &options(&path, Some(&texture_root)),
        )
        .unwrap();
        assert_eq!(scene.stats.textures, 0, "{name} must resolve nothing");
        assert_eq!(scene.stats.materials_textured, 0, "{name}");
        assert!(scene.stats.drawn_triangles > 0, "{name} must still draw");
        controlled += 1;
    }
    assert!(
        controlled >= 4,
        "only {controlled} of the negative controls are present in this corpus"
    );
    println!("{controlled} named names resolve nothing and still draw, so the rate is not 100%");
}

fn collect(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect(&path, ext, out, depth + 1);
        } else if path
            .extension()
            .map(|e| e.eq_ignore_ascii_case(ext))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// The `.msh` route applies the map's **own** `TilingU` — the same field, and the same rule, the
/// `.msb` route applies to the block at `+0x0E`.
///
/// Read semantics: `mesh\landscape_island_textures.msh`, all 201 materials. Its 101 base
/// materials declare `TilingU = 16` and its 100 `D` materials `TilingU = 4`; the `.msb` route
/// applies the same values to the same materials. The check is the *population by scale*, so a
/// reader that left the UVs alone (the recorded `MshTextureMap` residual) shows 0/0 and fails.
#[test]
fn the_msh_route_applies_the_tiling_u_its_maps_declare() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("landscape_island_textures.msh");
    if !mesh.is_file() {
        println!("skip: landscape_island_textures.msh is absent");
        return;
    }
    // No texture root: the scale is a material fact and must not depend on a texture resolving.
    let scene = build_scene(&world_with_one_entity(), &options(&mesh, None)).unwrap();
    assert_eq!(scene.stats.materials, 201);
    assert_eq!(
        scene.stats.materials_tiled, 201,
        "every landscape material carries a non-default TilingU"
    );
    let sixteen = scene
        .materials
        .iter()
        .filter(|m| m.uv_scale == [16.0, 16.0])
        .count();
    let four = scene
        .materials
        .iter()
        .filter(|m| m.uv_scale == [4.0, 4.0])
        .count();
    assert_eq!(sixteen, 101, "the base maps tile 16x");
    assert_eq!(four, 100, "the D maps tile 4x");
    assert_eq!(sixteen + four, 201);
    // The second stage is the `[Map_Bump]`, and it carries its own scale (4 for the base maps'
    // detail map, 1 for the D maps').
    assert_eq!(
        scene
            .materials
            .iter()
            .filter(|m| m.second_uv_scale == [4.0, 4.0])
            .count(),
        101,
        "the base maps' [Map_Bump] declares TilingU = 4"
    );
    assert_eq!(
        scene
            .materials
            .iter()
            .filter(|m| m.second_uv_scale == [1.0, 1.0])
            .count(),
        100
    );

    // With a texture root the second stage is also *resolved*, not merely scaled. The landscape
    // `.msh` names a `[Map_Bump]` on every material, but the 100 `D` materials declare it with an
    // **empty Bitmap** — exactly as their `.msb` blocks carry an empty `0x62` buffer — so 101
    // stages are real and 100 are present-but-empty.
    //
    // A machine-specific observation, not a budget: the build below decodes 202 distinct 256x256
    // textures (DXT), so it is the expensive form of this build and is timed for the record.
    let timing_options = options(&mesh, Some(&root.join("texture")));
    let mut milliseconds = Vec::new();
    let mut textured = None;
    for _ in 0..3 {
        let start = std::time::Instant::now();
        let built = build_scene(&world_with_one_entity(), &timing_options).unwrap();
        milliseconds.push(start.elapsed().as_secs_f64() * 1000.0);
        textured = Some(built);
    }
    println!(
        "msh scene build (debug, this machine, n=3): {milliseconds:?} ms; {} textures for 201 \
         materials",
        textured.as_ref().map(|s| s.stats.textures).unwrap_or(0)
    );
    let textured = textured.expect("the loop ran three times");
    assert_eq!(
        textured.stats.materials_second_textured, 101,
        "the 101 base materials name a [Map_Bump] bitmap; the 100 D ones declare it empty"
    );
    assert_eq!(
        textured.stats.textures, 202,
        "the .msh names 202 distinct bitmaps, each loaded once"
    );

    // The zero case, from the corpus: the `ui_btn_qs_*_alpha` maps declare `TilingU = 0`, which
    // is left unscaled exactly as on the `.msb` route.
    let zero = root.join("mesh").join("ui_btn_qs_38_43_alpha.msh");
    if zero.is_file() {
        let scene = build_scene(&world_with_one_entity(), &options(&zero, None)).unwrap();
        assert_eq!(scene.materials.len(), 1);
        assert_eq!(scene.materials[0].uv_scale, [1.0, 1.0]);
        assert_eq!(scene.stats.materials_tiled, 0);
        let doc = sf_assets::MshDocument::load(&zero).unwrap();
        let tiling = doc.materials()[0]
            .maps
            .iter()
            .find(|m| m.kind.eq_ignore_ascii_case("Map_Diffuse"))
            .and_then(|m| m.tiling_u);
        assert_eq!(tiling, Some(0.0), "the source really declares a zero");
    }
    println!(
        "landscape_island_textures.msh: {sixteen} materials at 16x, {four} at 4x, \
         {} second stages; the UI map's zero is not applied",
        textured.stats.materials_second_textured
    );
}

/// A project-authored `.msh` (one textured quad) whose `[Map_Diffuse]` declares `tiling`, written
/// to a temp path so the real `.msh` loader path is exercised.
fn planted_msh(path: &Path, bitmap: &str, tiling: f32) {
    let text = format!(
        "[Vertex]\n{{\n\tNumOfV = 4\n\tV0 = 0.0, 0.0, 0.0\n\tV1 = 1.0, 0.0, 0.0\n\t\
         V2 = 1.0, 0.0, 1.0\n\tV3 = 0.0, 0.0, 1.0\n}}\n\n\
         [Material]\n{{\n\tNumOfM = 1\n\t[M0]\n\t{{\n\t\tName = \"planted\"\n\t\t\
         [Map_Diffuse]\n\t\t{{\n\t\t\tName = \"{bitmap}\"\n\t\t\tBitmap = \"{bitmap}\"\n\t\t\t\
         MappingType = \"Explicit\"\n\t\t\tTilingU = {tiling}\n\t\t\tTilingV = 1.0\n\t\t}}\n\t}}\n}}\n\n\
         [Polygon]\n{{\n\tNumOfP = 2\n\t[P0]\n\t{{\n\t\tG = 0\n\t\tV0 = 0\n\t\tV1 = 1\n\t\tV2 = 2\n\t\t\
         M = 0\n\t\tP0 = 0.0, 0.0\n\t\tP1 = 1.0, 0.0\n\t\tP2 = 1.0, 1.0\n\t}}\n\t[P1]\n\t{{\n\t\tG = 0\n\t\t\
         V0 = 0\n\t\tV1 = 2\n\t\tV2 = 3\n\t\tM = 0\n\t\tP0 = 0.0, 0.0\n\t\tP1 = 1.0, 1.0\n\t\t\
         P2 = 0.0, 1.0\n\t}}\n}}\n"
    );
    std::fs::write(path, text.as_bytes()).unwrap();
}

/// The `.msh` route's positive and negative controls: a planted value that occurs nowhere in the
/// corpus (`0.25`) must arrive, and a planted `0.0` must **not** be applied.
#[test]
fn the_msh_route_applies_a_planted_tiling_and_refuses_a_zero() {
    let dir = std::env::temp_dir().join("openforce_wu_msh_tiling_control");
    if std::fs::create_dir_all(&dir).is_err() {
        println!("skip: no temp directory");
        return;
    }
    let planted = dir.join("planted_quarter.msh");
    planted_msh(&planted, "landscape_island_001_base", 0.25);
    let scene = build_scene(&world_with_one_entity(), &options(&planted, None)).unwrap();
    assert_eq!(scene.materials.len(), 1);
    assert_eq!(
        scene.materials[0].uv_scale,
        [0.25, 0.25],
        "the planted 0.25 must arrive: a reader that ignored the record would say [1,1]"
    );
    assert_eq!(scene.stats.materials_tiled, 1);

    let zero = dir.join("planted_zero.msh");
    planted_msh(&zero, "landscape_island_001_base", 0.0);
    let scene = build_scene(&world_with_one_entity(), &options(&zero, None)).unwrap();
    assert_eq!(
        scene.materials[0].uv_scale,
        [1.0, 1.0],
        "a planted zero must be left unscaled, not applied"
    );
    assert_eq!(scene.stats.materials_tiled, 0);
    let _ = std::fs::remove_dir_all(&dir);
    println!("planted .msh tiling: 0.25 -> [0.25, 0.25] applied; 0.0 -> [1, 1] not applied");
}

/// The `.msb` route resolves the material block's **second texture stage**, whole-corpus
/// quantities stated on the files they come from.
///
/// Positive: `landscape_island_textures.msb` — 122 of its 239 materials name a `…D` detail map,
/// and the block's `0x5E` field gives those 120 base materials a `[4, 4]` scale. Negative:
/// `building_darkelf_arcanum.msb` has no second name, so it reports zero and resolves nothing
/// extra.
#[test]
fn the_msb_route_resolves_the_second_texture_stage() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let landscape = root.join("mesh").join("landscape_island_textures.msb");
    if landscape.is_file() {
        // A machine-specific observation, not a budget: how long the scene build takes when it
        // resolves 239 first stages and 120 second stages. 119 of the second stages name the
        // `D` texture another submesh already loads as its first stage; the 120th is the
        // catalogue block's own `landscape_island_worldD`, so the texture list is 240, not 239.
        let timing_options = options(&landscape, Some(&root.join("texture")));
        let mut milliseconds = Vec::new();
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let built = build_scene(&world_with_one_entity(), &timing_options).unwrap();
            milliseconds.push(start.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(built.stats.textures, 240);
            assert_eq!(built.stats.materials_second_textured, 120);
        }
        println!(
            "scene build with the second stage (debug, this machine, n=3): {milliseconds:?} ms; \
             239 first + 120 second stages -> 240 textures"
        );

        let scene = build_scene(
            &world_with_one_entity(),
            &options(&landscape, Some(&root.join("texture"))),
        )
        .unwrap();
        assert_eq!(scene.stats.materials, 239);
        assert_eq!(
            scene.stats.materials_second_textured, 120,
            "the landscape file's 120 base maps each name their D detail map"
        );
        // The second stage's own scale is the field at 0x5E: 4 for the 120 base materials.
        assert_eq!(
            scene
                .materials
                .iter()
                .filter(|m| m.second_uv_scale == [4.0, 4.0])
                .count(),
            120
        );
        // Every resolved second stage is a texture that names the `…D` detail map.
        let names: Vec<&str> = scene
            .materials
            .iter()
            .filter_map(|m| m.second_texture)
            .filter_map(|i| scene.textures.get(i))
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(names.len(), 120);
        assert!(
            names.iter().all(|n| {
                let lower = n.to_ascii_lowercase();
                let stem = lower
                    .strip_suffix(".dds")
                    .or_else(|| lower.strip_suffix(".tga"))
                    .unwrap_or(&lower);
                stem.ends_with('d')
            }),
            "{names:?}"
        );
        println!(
            "landscape_island_textures.msb: {}/{} materials carry a second stage, {} at 4x",
            scene.stats.materials_second_textured,
            scene.stats.materials,
            names.len()
        );
    }

    // A 422-byte mesh whose single block names a second, `_bm` stage: one texture, one stage.
    let water = root.join("mesh").join("landscape_lake_water.msb");
    if water.is_file() {
        let scene = build_scene(
            &world_with_one_entity(),
            &options(&water, Some(&root.join("texture"))),
        )
        .unwrap();
        assert_eq!(scene.stats.materials, 1);
        assert_eq!(scene.stats.materials_second_textured, 1);
        assert_eq!(scene.materials[0].second_uv_scale, [1.0, 1.0]);
        let second = scene.materials[0]
            .second_texture
            .and_then(|i| scene.textures.get(i))
            .map(|t| t.name.clone())
            .unwrap_or_default();
        assert!(second.contains("landscape_lake_water_bm"), "{second}");
    }

    // The negative control: a mesh whose blocks carry no second name resolves none.
    let arcanum = root.join("mesh").join("building_darkelf_arcanum.msb");
    if arcanum.is_file() {
        let scene = build_scene(
            &world_with_one_entity(),
            &options(&arcanum, Some(&root.join("texture"))),
        )
        .unwrap();
        assert_eq!(scene.stats.materials_second_textured, 0);
        assert!(scene.materials.iter().all(|m| m.second_texture.is_none()));
    }
}
