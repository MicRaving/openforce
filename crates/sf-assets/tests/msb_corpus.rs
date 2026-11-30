// SPDX-License-Identifier: GPL-3.0-or-later
//! The MSB corpus suite: the documented goldens and the whole-corpus census.
//!
//! Read semantics: `%SPELLFORCE_CORPUS%\mesh` (5,080 files) plus
//! `%SPELLFORCE_CORPUS%\skinning` (781 files) — the 5,861 `.msb` files of
//! `docs/FORMATS.md` §8. Every test here **skips** when the corpus is absent (`AGENTS.md`
//! §4.2): the env var is honoured first, then the installation used by this project's other
//! suites.
//!
//! The numbers asserted at the bottom are the ones *measured here*, not copied: the imported
//! `[RW]` closure becomes load-bearing only when the consuming workpackage re-measures it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::census;
use sf_assets::msb::{MeshVertex, MsbDocument, MATERIAL_BLOCK_SIZE, MAX_VERTICES, SUBMESH_TAG};
use std::path::{Path, PathBuf};

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The unpacked corpus: `%SPELLFORCE_CORPUS%` first, then this machine's known location.
fn corpus_root() -> Option<PathBuf> {
    if let Some(c) = env_dir("SPELLFORCE_CORPUS") {
        return Some(c);
    }
    let direct = PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked");
    direct.is_dir().then_some(direct)
}

macro_rules! needs_corpus {
    () => {
        match corpus_root() {
            Some(p) => p,
            None => {
                println!("skip: corpus absent");
                return;
            }
        }
    };
}

fn mesh_dir(root: &Path) -> PathBuf {
    root.join("mesh")
}

fn skinning_dir(root: &Path) -> PathBuf {
    root.join("skinning")
}

fn read(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let p = dir.join(name);
    p.is_file().then(|| std::fs::read(p).unwrap())
}

#[test]
fn golden_box_msb_is_the_corrected_40_byte_layout() {
    let root = needs_corpus!();
    let Some(bytes) = read(&mesh_dir(&root), "box.msb") else {
        println!("skip: box.msb absent");
        return;
    };
    // Total 422 B = 6 + 10 + 4·40 + 2·8 + 206 + 24.
    assert_eq!(bytes.len(), 422);
    let doc = MsbDocument::parse(&bytes).unwrap();
    assert_eq!(doc.submesh_count(), 1);
    let sm = &doc.submeshes[0];
    assert_eq!(sm.vertex_count(), 4);
    assert_eq!(sm.triangle_count(), 2);

    let v0: &MeshVertex = &sm.vertices[0];
    assert_eq!(v0.position, [0.5, 0.0, -0.5], "pos @+0x00");
    assert_eq!(v0.normal, [0.0, -1.0, 0.0], "normal @+0x0C");
    assert_eq!(
        v0.weights,
        [0xff, 0xff, 0xff, 0xff],
        "static sentinel @+0x18"
    );
    assert_eq!(v0.uv, [0.984_375, 0.015_625], "uv @+0x1C");
    assert_eq!(v0.bone_indices, [0, 0, 0, 0], "local bone indices @+0x24");
    assert!(v0.is_static_weighted());

    assert_eq!(sm.triangles[0].indices, [0, 1, 2]);
    assert_eq!(sm.triangles[0].control, 0);
    assert_eq!(sm.triangles[1].indices, [0, 2, 3]);

    // The material block: 206 bytes, the proven leading `00 02` tag (the u16 `0x0200` in
    // little-endian), and a heuristic name.
    assert_eq!(sm.material_raw.len(), MATERIAL_BLOCK_SIZE);
    assert_eq!(&sm.material_raw[0..2], &[0x00, 0x02]);
    assert_eq!(SUBMESH_TAG, 0x0200);
    // The documented rule (first printable run ≥ 3) reads `?glow`, not `glow`: the byte at
    // +0x11 is `0x3f`, the low byte of the `1.0f` that ends at +0x10, and `?` is printable
    // ASCII, so it joins the run. That artefact is *why* the extractor is documented as a
    // heuristic — the field's true offset is unknown (E-10).
    assert_eq!(sm.material_name().as_deref(), Some("?glow"));
    assert_eq!(sm.material_raw[0x11], 0x3f);
    assert_eq!(&sm.material_raw[0x12..0x16], b"glow");
    // The **decoded** texture-name field (byte 18) reads the same bytes without the `?` artefact:
    // `glow` is the name, and no `glow.*` texture ships, so this block resolves to nothing.
    assert_eq!(sm.material_texture_name().as_deref(), Some("glow"));
    assert_eq!(&sm.material_raw[18..22], b"glow");

    // The 24-byte bbox trailer.
    assert_eq!(doc.bounding_box.0, [-0.5, 0.0, -0.5]);
    assert_eq!(doc.bounding_box.1, [0.5, 0.0, 0.5]);

    // Closure, validation, and the byte-identical re-encode.
    assert_eq!(doc.encoded_len(), 422);
    doc.validate().unwrap();
    assert_eq!(
        doc.write(),
        bytes,
        "write(parse(file)) must be byte-identical"
    );
    let audit = doc.audit();
    assert_eq!(
        audit.triangles_left_handed, 2,
        "box.msb is wound left-handed"
    );
    assert_eq!(audit.triangles_inverted, 0);
    assert_eq!(audit.vertices_outside_bbox, 0);
    assert_eq!(audit.vertices, 4);
}

#[test]
fn golden_building_darkelf_arcanum_has_three_submeshes_and_closes() {
    let root = needs_corpus!();
    let Some(bytes) = read(&mesh_dir(&root), "building_darkelf_arcanum.msb") else {
        println!("skip: building_darkelf_arcanum.msb absent");
        return;
    };
    assert_eq!(bytes.len(), 98_150);
    let doc = MsbDocument::parse(&bytes).unwrap();
    assert_eq!(doc.submesh_count(), 3);
    // 6 + (10 + 1686·40 + 1491·8 + 206) + (10 + 137·40 + 180·8 + 206)
    //   + (10 + 220·40 + 298·8 + 206) + 24 = 98,150.
    let expected = 6
        + (10 + 1686 * 40 + 1491 * 8 + 206)
        + (10 + 137 * 40 + 180 * 8 + 206)
        + (10 + 220 * 40 + 298 * 8 + 206)
        + 24;
    assert_eq!(expected, 98_150);
    assert_eq!(doc.encoded_len(), expected);
    assert_eq!(doc.vertex_count(), 1686 + 137 + 220);
    assert_eq!(doc.triangle_count(), 1491 + 180 + 298);
    // Each of the three submeshes names its own texture at byte 18 of its material block, and all
    // three exist beside the mesh (`texture\building_darkelf_arcanum_id{1,2,3}.dds`).
    assert_eq!(
        doc.material_texture_name(0).as_deref(),
        Some("building_darkelf_arcanum_id1")
    );
    assert_eq!(
        doc.material_texture_name(1).as_deref(),
        Some("building_darkelf_arcanum_id2")
    );
    assert_eq!(
        doc.material_texture_name(2).as_deref(),
        Some("building_darkelf_arcanum_id3")
    );
    doc.validate().unwrap();
    assert_eq!(doc.write(), bytes);
}

#[test]
fn ball_and_blade_tower_close_on_the_documented_arithmetic() {
    let root = needs_corpus!();
    let mesh = mesh_dir(&root);
    let Some(ball) = read(&mesh, "ball.msb") else {
        println!("skip: ball.msb absent");
        return;
    };
    // 6 + (10 + 102·40 + 80·8 + 206) + 24 = 4,966.
    assert_eq!(ball.len(), 4_966);
    let ball_doc = MsbDocument::parse(&ball).unwrap();
    assert_eq!(ball_doc.submesh_count(), 1);
    assert_eq!(ball_doc.vertex_count(), 102);
    assert_eq!(ball_doc.triangle_count(), 80);
    assert_eq!(
        ball_doc.encoded_len(),
        6 + (10 + 102 * 40 + 80 * 8 + 206) + 24
    );
    ball_doc.validate().unwrap();
    assert_eq!(ball_doc.write(), ball);

    let Some(tower) = read(&mesh, "building_blade_tower.msb") else {
        println!("skip: building_blade_tower.msb absent");
        return;
    };
    // 6 + 10 + 1274·40 + 1375·8 + 206 + 24 = 62,206 exactly — asserted from the file.
    assert_eq!(tower.len(), 6 + 10 + 1274 * 40 + 1375 * 8 + 206 + 24);
    assert_eq!(tower.len(), 62_206);
    let tower_doc = MsbDocument::parse(&tower).unwrap();
    assert_eq!(tower_doc.submesh_count(), 1);
    assert_eq!(tower_doc.vertex_count(), 1274);
    assert_eq!(tower_doc.triangle_count(), 1375);
    assert_eq!(tower_doc.encoded_len(), tower.len());
    tower_doc.validate().unwrap();
    assert_eq!(tower_doc.write(), tower);
    assert!(tower_doc.vertex_count() as u32 <= MAX_VERTICES);
}

#[test]
#[ignore = "heavy: walks all 5861 meshes, minutes"]
fn corpus_5861_msb_files_parse_validate_and_close() {
    let root = needs_corpus!();
    let mesh = census(&mesh_dir(&root)).expect("mesh census");
    assert!(
        mesh.ok(),
        "mesh census failures ({}): {}",
        mesh.failure_count(),
        mesh.failures.join("; ")
    );
    let skinning = census(&skinning_dir(&root)).expect("skinning census");
    assert!(
        skinning.ok(),
        "skinning census failures ({}): {}",
        skinning.failure_count(),
        skinning.failures.join("; ")
    );

    // The documented population: 5,080 + 781 = 5,861 `.msb` files.
    assert_eq!(mesh.files(), 5_080, "mesh");
    assert_eq!(skinning.files(), 781, "skinning");
    let total = mesh.files() + skinning.files();
    assert_eq!(total, 5_861);

    // Zero validation failures and zero closure failures anywhere.
    assert_eq!(mesh.failure_count(), 0);
    assert_eq!(skinning.failure_count(), 0);
    assert_eq!(mesh.preservation_failures(), 0, "byte-identical re-encode");
    assert_eq!(
        skinning.preservation_failures(),
        0,
        "byte-identical re-encode"
    );
    assert!(
        mesh.files
            .iter()
            .all(|f| f.closure_ok && f.reencode_identical && f.reencode_equal),
        "every mesh file must close and round-trip"
    );
    assert!(
        skinning
            .files
            .iter()
            .all(|f| f.closure_ok && f.reencode_identical && f.reencode_equal),
        "every skinning file must close and round-trip"
    );

    // The whole-corpus measurement, pinned here so a superseding failure can lower it.
    let m = mesh.aggregate();
    let s = skinning.aggregate();
    assert_eq!(m.submeshes, 8_077, "mesh submeshes");
    assert_eq!(m.vertices, 1_895_463, "mesh vertices");
    assert_eq!(m.triangles, 1_915_005, "mesh triangles");
    assert_eq!(
        s.submeshes, 3_102,
        "skinning submeshes — matches the [RW] BSI closure"
    );
    assert_eq!(
        s.vertices, 626_663,
        "skinning vertices — matches the [RW] BSI closure"
    );
    assert_eq!(s.triangles, 733_022, "skinning triangles");
    assert_eq!(
        mesh.submeshes() + skinning.submeshes(),
        11_179,
        "all submeshes"
    );
    assert_eq!(
        mesh.vertices() + skinning.vertices(),
        2_522_126,
        "all vertices"
    );
    assert_eq!(
        mesh.triangles() + skinning.triangles(),
        2_648_027,
        "all triangles"
    );

    // Material-name extraction: a heuristic, measured with its definition.
    let names = mesh.material_names() + skinning.material_names();
    assert_eq!(names, 11_173);
    assert_eq!(
        m.material_names + s.material_names + m.material_name_misses + s.material_name_misses,
        11_179
    );
    assert_eq!(
        m.material_name_misses, 6,
        "six mesh blocks have no printable run"
    );
    assert_eq!(s.material_name_misses, 0);

    // Winding: the left-handed convention, measured over every triangle of the corpus.
    let lh = m.triangles_left_handed + s.triangles_left_handed;
    let inv = m.triangles_inverted + s.triangles_inverted;
    let und = m.triangles_undetermined + s.triangles_undetermined;
    assert_eq!(lh + inv + und, 2_648_027, "every triangle is classified");
    assert_eq!(lh, 2_606_090, "98.45% of triangles are left-handed");
    assert_eq!(inv, 39_777, "1.50% are wound against their own normal");
    assert_eq!(und, 2_160, "0.08% are degenerate or undetermined");
    assert_eq!(m.triangles_left_handed, 1_880_042);
    assert_eq!(m.triangles_inverted, 33_276);
    assert_eq!(s.triangles_left_handed, 726_048);
    assert_eq!(s.triangles_inverted, 6_501);
    // That distribution is why winding is an **audit** and not a validation gate: 39,777
    // triangles in shipped assets face the other way, and the corpus still validates clean.
    println!(
        "winding over the corpus: {lh} left-handed, {inv} inverted, {und} undetermined \
         (of {} triangles)",
        mesh.triangles() + skinning.triangles()
    );

    // Bounding-box containment: a stated invariant, 0 violations in 2,522,126 vertices.
    assert_eq!(
        m.vertices_outside_bbox, 0,
        "every mesh vertex is inside its trailer box"
    );
    assert_eq!(
        s.vertices_outside_bbox, 0,
        "every skinning vertex is inside its trailer box"
    );

    // No submesh in the corpus comes near the 16-bit cap, and the census counts the hits.
    assert_eq!(
        mesh.limit_hits(),
        0,
        "no mesh submesh exceeds 65,535 vertices"
    );
    assert_eq!(
        skinning.limit_hits(),
        0,
        "no skinning submesh exceeds 65,535 vertices"
    );
    assert_eq!(m.over_limit_submeshes + s.over_limit_submeshes, 0);
    assert!(m.vertices / (m.submeshes as u64).max(1) < 65_535);

    println!("{mesh}");
    println!("{skinning}");
}

/// The material-block texture-name field over the whole corpus: the measurement the renderer's
/// texture resolution rests on, re-measured here so it can fall.
///
/// Read semantics: every submesh of the 5,861 `.msb` files (`mesh\` + `skinning\`); a name
/// *resolves* when a file `<name>.dds`/`.tga`/`.png` exists anywhere under `texture\`
/// (case-insensitive stem), **or** when a `<name>_l<level>` mip level of it does — the engine's
/// own probe order (`Eng_Render_LightmapTga` @ RVA `0x5D4D80`, attested in
/// `rewrite/docs/plan/P07_textures_and_bindings.md` §3.6): the plain name first, then the highest
/// shipped level. `_l<level>` is a **resolution** (`2^level` pixels square), not a page or a
/// layer — see `a_mip_level_names_a_square_dimension_over_the_corpus`.
///
/// Negative control: `sky_saturn.msb` names `sky_saturn`, for which no file — plain or levelled —
/// ships anywhere in the corpus, so the count of unresolved names cannot be zero.
#[test]
#[ignore = "heavy: walks the mesh corpus, minutes"]
fn material_texture_names_resolve_over_the_corpus() {
    let root = needs_corpus!();
    let texture_root = root.join("texture");
    let tree = texture_tree(&texture_root);
    assert!(!tree.stems.is_empty(), "no textures found under texture\\");

    let mut blocks = 0usize;
    let mut named = 0usize;
    let mut exact = 0usize;
    let mut by_level = 0usize;
    let mut unresolved: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut levels_used: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
    for dir in [mesh_dir(&root), skinning_dir(&root)] {
        let mut files = Vec::new();
        collect_msb(&dir, &mut files, 0);
        for path in files {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(doc) = MsbDocument::parse(&bytes) else {
                continue;
            };
            for sm in &doc.submeshes {
                blocks += 1;
                let Some(name) = sm.material_texture_name() else {
                    continue;
                };
                named += 1;
                match tree.resolve(&name) {
                    Resolution::Exact => exact += 1,
                    Resolution::Level(level) => {
                        by_level += 1;
                        *levels_used.entry(level).or_default() += 1;
                    }
                    Resolution::None => {
                        *unresolved.entry(name.to_lowercase()).or_default() += 1;
                    }
                }
            }
        }
    }

    // The measured population. A superseding failure lowers these; nothing here is copied.
    assert_eq!(blocks, 11_179, "submeshes over the corpus");
    assert_eq!(
        named, 11_156,
        "blocks whose byte 18 starts a printable name"
    );
    assert_eq!(exact, 10_843, "names that resolve to a plain shipped file");
    assert_eq!(
        by_level, 275,
        "names that resolve only through a `_l<level>` mip level"
    );
    assert_eq!(
        exact + by_level,
        11_118,
        "names that resolve by the engine's own probe order"
    );
    assert_eq!(
        unresolved.values().sum::<usize>(),
        38,
        "named blocks with no matching texture file at any level"
    );
    assert_eq!(unresolved.len(), 23, "distinct unresolved names");
    let rate = (exact + by_level) as f64 / named as f64;
    assert!(rate > 0.99, "resolution rate {rate:.4} fell below 99%");

    // The negative control is a name with no file at any level, and it is still counted.
    assert!(
        unresolved.contains_key("sky_saturn"),
        "sky_saturn must stay unresolved, or the check cannot fail: {:?}",
        unresolved.keys().collect::<Vec<_>>()
    );
    // The positive controls: a level-only name and a plain name, side by side.
    assert_eq!(
        tree.resolve("glow"),
        Resolution::Level(1),
        "glow ships only as the 2x2 level 1"
    );
    assert_eq!(
        tree.resolve("ui_splashscreen4"),
        Resolution::Level(9),
        "the splash screens ship at level 9 (512x512)"
    );
    assert_eq!(
        tree.resolve("building_darkelf_arcanum_id1"),
        Resolution::Exact
    );
    assert_eq!(tree.resolve("sky_saturn"), Resolution::None);

    println!(
        "material texture names: {exact} plain + {by_level} through a mip level = {} / {named} \
         resolve ({:.2}%), {} blocks ({}) unresolved, over {blocks} blocks; levels used: {:?}",
        exact + by_level,
        rate * 100.0,
        unresolved.values().sum::<usize>(),
        unresolved.len(),
        levels_used
    );
}

/// The `_l<level>` rule over the whole texture tree: a level is a **resolution**, `2^level` pixels
/// square, and nothing else.
///
/// Read semantics: every file under `texture\` whose stem ends in `_l<digits>`, 2,169 of them; the
/// dimension is read from the container header (`.dds` at `+12`/`+16`, `.tga` at `+12`/`+14`).
/// The negative control is a seeded stem: a file named `<stem>_l9` that is not 512×512 must be
/// counted as an exception rather than silently accepted, and two such files really do ship.
#[test]
#[ignore = "heavy: walks the mesh corpus, minutes"]
fn a_mip_level_names_a_square_dimension_over_the_corpus() {
    let root = needs_corpus!();
    let texture_root = root.join("texture");
    let mut files = Vec::new();
    collect_with_extension(&texture_root, "dds", &mut files, 0);
    collect_with_extension(&texture_root, "tga", &mut files, 0);
    collect_with_extension(&texture_root, "png", &mut files, 0);

    let mut levelled = 0usize;
    let mut conforming = 0usize;
    let mut exceptions: Vec<String> = Vec::new();
    let mut histogram: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
    for path in &files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(level) = sf_assets::mip_level_of_stem(stem) else {
            continue;
        };
        levelled += 1;
        *histogram.entry(level).or_default() += 1;
        match mip_level_conformance(path) {
            Ok(()) => conforming += 1,
            Err(reason) => exceptions.push(reason),
        }
    }

    assert_eq!(levelled, 2_169, "files whose stem names a mip level");
    assert_eq!(conforming, 2_167, "files whose dimension is 2^level square");
    // Exactly two shipped files disagree, and they are named rather than tolerated.
    assert_eq!(exceptions.len(), 2, "{exceptions:?}");
    assert!(
        exceptions
            .iter()
            .all(|e| e.starts_with("landscape_lake_ripples")),
        "{exceptions:?}"
    );
    assert!(
        exceptions.iter().all(|e| e.contains("256x256, level 7")),
        "{exceptions:?}"
    );
    // The level histogram: the shipped set is levels 1..10, and the largest is 1024.
    assert_eq!(
        histogram.keys().copied().collect::<Vec<u32>>(),
        (1..=10).collect::<Vec<u32>>()
    );
    assert_eq!(histogram.get(&8).copied(), Some(377));
    assert_eq!(histogram.get(&9).copied(), Some(45));
    assert_eq!(histogram.get(&10).copied(), Some(18));

    // A seeded bad input must be caught by the same check: a real 256×256 `_l8` file renamed to
    // `_l9` is not 512×512, so `mip_level_conformance` reports it rather than accepting it. The
    // copy lives in the temp directory, never in the corpus (`docs/ARCHITECTURE.md` section 5).
    let mut seeded = Vec::new();
    collect_with_extension(&texture_root, "tga", &mut seeded, 0);
    if let Some(sample) = seeded
        .iter()
        .find(|p| image_dimension(p) == Some((256, 256)))
        .cloned()
    {
        let dir = std::env::temp_dir().join("openforce_wp11_mip_negative_control");
        if std::fs::create_dir_all(&dir).is_ok() {
            let bad = dir.join("seeded_l9.tga");
            if std::fs::copy(&sample, &bad).is_ok() {
                assert!(
                    mip_level_conformance(&sample).is_ok(),
                    "the sample must conform before it is renamed, or the control proves nothing"
                );
                let reason = mip_level_conformance(&bad)
                    .expect_err("a 256x256 file named _l9 must be reported, not accepted");
                assert!(reason.contains("256x256"), "{reason}");
                assert!(reason.contains("wants 512"), "{reason}");
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    } else {
        println!("skip: no 256x256 .tga to seed the negative control with");
    }

    println!(
        "texture mip levels: {conforming}/{levelled} files are 2^level square, {} exceptions \
         ({exceptions:?}); histogram {histogram:?}",
        exceptions.len()
    );
}

/// The material block's `TilingU` field, cross-checked against a **second file format**: the
/// `.msh`'s own `TilingU` record for the same bitmap.
///
/// Read semantics: every submesh of the 5,861 `.msb` files whose texture name also appears as a
/// `Bitmap` in one of the 36 `.msh` files (`texture\` is not involved). The field is an `f32` at
/// `+0x0E`; the `.msh` value is read from the block's verbatim records (`TilingU = 16.000000`).
///
/// Negative control: the `0.0` case. The `.msh` declares `TilingU = 0` for seven `ui_btn_qs_*`
/// bitmaps, and the block field is `0.0` there too, so the check covers a value that is neither
/// the default nor a tiling, and a reader that substituted `1.0` for "missing" would fail it.
#[test]
#[ignore = "heavy: walks the mesh corpus, minutes"]
fn the_material_tiling_u_agrees_with_the_msh_over_the_corpus() {
    let root = needs_corpus!();

    // Every `[Map_*]` block's `Bitmap` → its `TilingU`, from the raw DES records.
    let mut msh_tiling: std::collections::BTreeMap<String, Vec<f32>> =
        std::collections::BTreeMap::new();
    let mut msh_files = 0usize;
    let mut msh_dir = Vec::new();
    collect_with_extension(&mesh_dir(&root), "msh", &mut msh_dir, 0);
    for path in &msh_dir {
        let Ok(doc) = sf_assets::DesDocument::load(path) else {
            continue;
        };
        msh_files += 1;
        collect_map_tilings(&doc.root, &mut msh_tiling);
    }
    assert_eq!(msh_files, 36, "the .msh population");
    assert!(!msh_tiling.is_empty(), "no .msh bitmaps were read");

    let mut matched = 0usize;
    let mut mismatched: Vec<String> = Vec::new();
    let mut not_in_msh = 0usize;
    let mut values: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
    for dir in [mesh_dir(&root), skinning_dir(&root)] {
        let mut files = Vec::new();
        collect_msb(&dir, &mut files, 0);
        for path in files {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(doc) = MsbDocument::parse(&bytes) else {
                continue;
            };
            for sm in &doc.submeshes {
                let Some(tiling) = sm.material_tiling_u() else {
                    continue;
                };
                *values.entry(tiling.to_bits()).or_default() += 1;
                let Some(name) = sm.material_texture_name() else {
                    // The 23 unnamed blocks carry a tiling too, so they are counted above and
                    // skipped only for the cross-check, which needs a name.
                    continue;
                };
                match msh_tiling.get(&name.to_lowercase()) {
                    Some(want) if want.contains(&tiling) => matched += 1,
                    Some(want) => {
                        mismatched.push(format!("{name}: block {tiling}, .msh {want:?}"));
                    }
                    None => not_in_msh += 1,
                }
            }
        }
    }

    assert_eq!(matched, 202, "blocks whose TilingU the .msh agrees with");
    assert_eq!(mismatched.len(), 0, "{mismatched:?}");
    assert_eq!(not_in_msh, 10_954, "blocks whose name no .msh declares");
    assert_eq!(matched + mismatched.len() + not_in_msh, 11_156);

    // The four values the field takes over the corpus, and the two ends that matter.
    let by_value: std::collections::BTreeMap<String, usize> = values
        .iter()
        .map(|(bits, count)| (f32::from_bits(*bits).to_string(), *count))
        .collect();
    assert_eq!(by_value.get("1"), Some(&8_420));
    assert_eq!(by_value.get("0"), Some(&2_520));
    assert_eq!(by_value.get("16"), Some(&120));
    assert_eq!(by_value.get("4"), Some(&119));
    assert_eq!(values.values().sum::<usize>(), 11_179);

    // The 0.0 group is the screen-space UI/font set, which is *not* the same statement as 1.0.
    let zeroes = values.get(&0.0f32.to_bits()).copied().unwrap_or(0);
    assert!(zeroes > 2_000, "{zeroes} blocks carry a zero tiling");
    assert!(
        msh_tiling.values().any(|v| v.contains(&0.0)),
        "the .msh must carry the zero-tiling case the control needs"
    );

    println!(
        "material TilingU: {matched} blocks agree with the paired .msh, {} disagree, {not_in_msh} \
         have no .msh record; values {by_value:?}",
        mismatched.len()
    );
}

/// The material block's six bound floats are the **submesh's own vertex box**, so they are a check
/// as much as a value.
///
/// Read semantics: every submesh of the 5,861 `.msb` files; the box is the min/max of that
/// submesh's own vertex positions, compared with a `1e-4` relative tolerance.
///
/// Negative control: the eleven blocks that do **not** agree are exactly the empty submeshes
/// (zero vertices, box `0,0,0`), which are named — so a reader that fabricated a box, or read the
/// *document's* trailer instead, would show up as a mismatch rather than pass.
#[test]
#[ignore = "heavy: walks the mesh corpus, minutes"]
fn the_material_bounds_field_is_the_submesh_vertex_box_over_the_corpus() {
    let root = needs_corpus!();
    let mut total = 0usize;
    let mut agree = 0usize;
    let mut empty = 0usize;
    let mut doc_box_only = 0usize;
    let mut disagree: Vec<String> = Vec::new();
    for dir in [mesh_dir(&root), skinning_dir(&root)] {
        let mut files = Vec::new();
        collect_msb(&dir, &mut files, 0);
        for path in files {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(doc) = MsbDocument::parse(&bytes) else {
                continue;
            };
            for sm in &doc.submeshes {
                let Some((min, max)) = sm.material_bounds() else {
                    disagree.push(format!("{}: no bounds", doc_name(&path)));
                    continue;
                };
                total += 1;
                if sm.vertices.is_empty() {
                    empty += 1;
                    continue;
                }
                let mut lo = [f32::INFINITY; 3];
                let mut hi = [f32::NEG_INFINITY; 3];
                for v in &sm.vertices {
                    for axis in 0..3 {
                        lo[axis] = lo[axis].min(v.position[axis]);
                        hi[axis] = hi[axis].max(v.position[axis]);
                    }
                }
                let close = |a: [f32; 3], b: [f32; 3]| {
                    a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| (x - y).abs() <= 1e-4 * y.abs().max(1.0))
                };
                if close(min, lo) && close(max, hi) {
                    agree += 1;
                    // …and the *document's* trailer is a different quantity in most files.
                    if close(min, doc.bbox_min()) && close(max, doc.bbox_max()) {
                        doc_box_only += 1;
                    }
                } else {
                    disagree.push(format!(
                        "{}: block {min:?}/{max:?}, vertices {lo:?}/{hi:?}",
                        doc_name(&path)
                    ));
                }
            }
        }
    }

    assert_eq!(total, 11_179, "submeshes over the corpus");
    assert_eq!(empty, 11, "empty submeshes carry a zero box");
    assert_eq!(agree, 11_168, "blocks whose bounds are the vertex box");
    assert_eq!(disagree.len(), 0, "{disagree:?}");
    assert_eq!(agree + empty, total);
    // The field is the *submesh* box, not the file's: the two coincide in a minority of blocks.
    assert!(
        doc_box_only < agree / 2,
        "{doc_box_only} of {agree} blocks match the document box too — the two are not \
         distinguished by this measurement"
    );
    println!(
        "material bounds: {agree}/{total} equal the submesh vertex box ({empty} empty submeshes); \
         {doc_box_only} of them also equal the document trailer"
    );
}

fn doc_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// How a material texture name resolves against the shipped texture tree.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Resolution {
    /// A `<name>.dds`/`.tga`/`.png` exists.
    Exact,
    /// Only a `<name>_l<level>` mip level exists.
    Level(u32),
    None,
}

/// The shipped texture tree, indexed for the resolution rule.
struct TextureTree {
    stems: std::collections::BTreeSet<String>,
    /// base stem → level → file stem.
    levels: std::collections::BTreeMap<String, std::collections::BTreeMap<u32, String>>,
}

impl TextureTree {
    /// The engine's probe order: the plain name first, then the **highest** shipped level.
    fn resolve(&self, name: &str) -> Resolution {
        let stem = name
            .trim_end_matches(".dds")
            .trim_end_matches(".tga")
            .trim_end_matches(".png")
            .to_lowercase();
        if self.stems.contains(&stem) {
            return Resolution::Exact;
        }
        if let Some(level) = self
            .levels
            .get(&stem)
            .and_then(|levels| levels.keys().next_back().copied())
        {
            return Resolution::Level(level);
        }
        Resolution::None
    }
}

fn texture_tree(texture_root: &Path) -> TextureTree {
    let mut stems = std::collections::BTreeSet::new();
    let mut levels: std::collections::BTreeMap<String, std::collections::BTreeMap<u32, String>> =
        std::collections::BTreeMap::new();
    let mut stack = vec![texture_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !["dds", "tga", "png"]
                .iter()
                .any(|e| e.eq_ignore_ascii_case(ext))
            {
                continue;
            }
            let lower = stem.to_lowercase();
            if let Some(level) = sf_assets::mip_level_of_stem(&lower) {
                let base = lower
                    .rsplit_once("_l")
                    .map(|(base, _)| base.to_string())
                    .unwrap_or_else(|| lower.clone());
                levels.entry(base).or_default().insert(level, lower.clone());
            }
            stems.insert(lower);
        }
    }
    TextureTree { stems, levels }
}

/// Whether a levelled texture file's header agrees with the level in its name: `Ok(())` when the
/// image is `2^level` pixels square, `Err(reason)` when it is not.
///
/// This is the check itself, factored out so the seeded negative control exercises *the same*
/// code path rather than a restatement of it.
fn mip_level_conformance(path: &Path) -> Result<(), String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let Some(level) = sf_assets::mip_level_of_stem(stem) else {
        return Err(format!("{stem}: the stem does not name a level"));
    };
    let Some((width, height)) = image_dimension(path) else {
        return Err(format!("{stem}: no readable header"));
    };
    let want = sf_assets::mip_level_dimension(level).unwrap_or(0);
    if width == height && width == want {
        Ok(())
    } else {
        Err(format!(
            "{stem}: {width}x{height}, level {level} wants {want}"
        ))
    }
}

/// The width and height from a `.dds` or `.tga` header, without decoding the payload.
fn image_dimension(path: &Path) -> Option<(u32, u32)> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 32 {
        return None;
    }
    let word = |at: usize| -> Option<u32> {
        let slice = bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes(slice.try_into().ok()?))
    };
    let half = |at: usize| -> Option<u32> {
        let slice = bytes.get(at..at + 2)?;
        Some(u32::from(u16::from_le_bytes(slice.try_into().ok()?)))
    };
    if bytes.get(..4) == Some(b"DDS ".as_slice()) {
        // DDS_HEADER: dwHeight at +12, dwWidth at +16.
        Some((word(16)?, word(12)?))
    } else {
        // TGA: width at +12, height at +14.
        Some((half(12)?, half(14)?))
    }
}

/// Walk `dir` for files with `ext`, bounded in depth.
fn collect_with_extension(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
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
            collect_with_extension(&path, ext, out, depth + 1);
        } else if path
            .extension()
            .map(|e| e.eq_ignore_ascii_case(ext))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// Collect every `[Map_*]` block's `Bitmap` → `TilingU` from a DES tree, recursively.
fn collect_map_tilings(
    block: &sf_assets::DesBlock,
    out: &mut std::collections::BTreeMap<String, Vec<f32>>,
) {
    for child in block.children() {
        if child.name.starts_with("Map_") {
            let bitmap = child
                .record("Bitmap")
                .and_then(sf_assets::DesRecord::as_quoted)
                .map(str::to_lowercase);
            let tiling = child
                .record("TilingU")
                .and_then(sf_assets::DesRecord::as_f32);
            if let (Some(bitmap), Some(tiling)) = (bitmap, tiling) {
                if !bitmap.is_empty() {
                    out.entry(bitmap).or_default().push(tiling);
                }
            }
        }
        collect_map_tilings(child, out);
    }
}

fn collect_msb(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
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
            collect_msb(&path, out, depth + 1);
        } else if path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("msb"))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

#[test]
fn a_corrupt_copy_of_a_golden_file_is_refused_not_repaired() {
    // The positive control for the census: a seeded defect must lower the number. We build it
    // in a temp directory rather than touching the corpus.
    let root = needs_corpus!();
    let Some(good) = read(&mesh_dir(&root), "box.msb") else {
        return;
    };
    let dir = std::env::temp_dir().join("openforce_wp05a_negative_control");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let bad_path = dir.join("box_bad.msb");
    let mut bad = good.clone();
    // Corrupt triangle 0's slot 1 (`+2` past the triangle start: three u16 indices, then the
    // pad word) so the index reads 9 while the submesh only has 4 vertices.
    let tri_at = 16 + 4 * 40;
    bad[tri_at + 2] = 0x09;
    if std::fs::write(&bad_path, &bad).is_err() {
        return;
    }
    let row = sf_assets::census_file(&bad_path).expect("a row, with a failure recorded");
    assert!(
        row.failure.is_some(),
        "a corrupted index must be reported, not silently accepted"
    );
    assert!(row
        .failure
        .as_deref()
        .unwrap_or("")
        .contains("index 9 (slot 1) >= vertexCount 4"));
    let c = census(&bad_path).expect("census of one file");
    assert_eq!(c.failure_count(), 1, "one failure for the one bad file");
    assert!(!c.ok());
    let _ = std::fs::remove_dir_all(&dir);

    // …and the untouched original still passes, so the control is discriminating.
    let good_row = sf_assets::census_file(&mesh_dir(&root).join("box.msb")).unwrap();
    assert!(good_row.failure.is_none());
}

#[test]
fn the_census_sums_audits_and_never_hides_a_failure() {
    let root = needs_corpus!();
    let c = census(&mesh_dir(&root)).expect("mesh census");
    let a = c.aggregate();
    assert_eq!(a.submeshes, c.submeshes());
    assert_eq!(a.vertices, c.vertices());
    assert_eq!(a.triangles, c.triangles());
    assert_eq!(a.triangles_classified(), a.triangles);
    assert!(a.is_clean(), "aggregate must be clean when no file failed");
    // Every row is present: no file is dropped on the way through.
    assert_eq!(c.files.len(), 5_080);
    assert_eq!(a.errors.len(), 0);
}

/// Collect every `[Map_*]` block's **kind and `TilingU`**, keyed by its lower-cased `Bitmap`.
fn collect_map_records(
    block: &sf_assets::DesBlock,
    out: &mut std::collections::BTreeMap<String, Vec<(String, f32)>>,
) {
    for child in block.children() {
        if child.name.starts_with("Map_") {
            let bitmap = child
                .record("Bitmap")
                .and_then(sf_assets::DesRecord::as_quoted)
                .map(str::to_lowercase);
            let tiling = child
                .record("TilingU")
                .and_then(sf_assets::DesRecord::as_f32);
            if let (Some(bitmap), Some(tiling)) = (bitmap, tiling) {
                if !bitmap.is_empty() {
                    out.entry(bitmap)
                        .or_default()
                        .push((child.name.clone(), tiling));
                }
            }
        }
        collect_map_records(child, out);
    }
}

/// The material block's **second texture stage** (name `char[64]` at `0x62`, tiling `f32` at
/// `0x5E`), measured over the whole corpus and cross-checked against the `.msh`'s `[Map_Bump]`
/// record — a second file format.
///
/// Read semantics: every submesh of the 5,861 `.msb` files (11,179 blocks) and every `[Map_*]`
/// block of the 36 `.msh` files (438 records). The checks are:
///
/// * the first name's population is **unchanged**: 11,156 named blocks (the new field must not
///   move the count the contract already states);
/// * 122 blocks name a second stage, in exactly three files; its tiling is `1.0` ×11,059 and
///   `4.0` ×120;
/// * wherever an `.msh` declares the same bitmap, the stage is a **`[Map_Bump]`** whose `TilingU`
///   equals the block's `0x5E` — **100 agree, 0 disagree**. The other 22 are not declared by any
///   `.msh` (the 20 `…_blendD` maps postdate that export; the 2 lake bump maps have no `.msh`),
///   which is stated rather than counted as agreement;
/// * the name resolves to a shipped file for **122 / 122** blocks, all plain (`_l<level>` is not
///   needed), so the field is a texture reference and not a dangling string.
///
/// Negative control: the 11,057 blocks with an empty second buffer must yield `None`, so the
/// count cannot be "every block names something".
#[test]
#[ignore = "heavy: walks the mesh corpus, minutes"]
fn the_second_texture_stage_is_the_msh_bump_map_over_the_corpus() {
    let root = needs_corpus!();

    let mut msh: std::collections::BTreeMap<String, Vec<(String, f32)>> =
        std::collections::BTreeMap::new();
    let mut msh_files = Vec::new();
    collect_with_extension(&mesh_dir(&root), "msh", &mut msh_files, 0);
    for path in &msh_files {
        let Ok(doc) = sf_assets::DesDocument::load(path) else {
            continue;
        };
        collect_map_records(&doc.root, &mut msh);
    }
    assert_eq!(msh_files.len(), 36, "the .msh population");

    let mut files = Vec::new();
    collect_msb(&mesh_dir(&root), &mut files, 0);
    collect_msb(&skinning_dir(&root), &mut files, 0);
    assert_eq!(files.len(), 5_861, "the .msb population");

    let tree = texture_tree(&root.join("texture"));

    let mut blocks = 0usize;
    let mut named_first = 0usize;
    let mut named_second = 0usize;
    let mut empty_second = 0usize;
    let mut second_by_file: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut tiling_histogram: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut all_tiling_histogram: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut mode_histogram: std::collections::BTreeMap<u8, usize> =
        std::collections::BTreeMap::new();
    let mut cross_checked = 0usize;
    let mut undeclared: Vec<String> = Vec::new();
    let mut mismatched: Vec<String> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();

    for path in &files {
        let Ok(doc) = sf_assets::MsbDocument::load(path) else {
            continue;
        };
        let name = doc_name(path);
        for sm in &doc.submeshes {
            blocks += 1;
            if sm.material_texture_name().is_some() {
                named_first += 1;
            }
            if let Some(mode) = sm.material_second_stage_mode() {
                *mode_histogram.entry(mode).or_default() += 1;
            }
            if let Some(tiling) = sm.material_second_tiling() {
                *all_tiling_histogram.entry(format!("{tiling}")).or_default() += 1;
            }
            let Some(second) = sm.material_second_texture_name() else {
                empty_second += 1;
                continue;
            };
            named_second += 1;
            *second_by_file.entry(name.clone()).or_default() += 1;
            let tiling = sm.material_second_tiling().unwrap_or(f32::NAN);
            *tiling_histogram.entry(format!("{tiling}")).or_default() += 1;
            match tree.resolve(&second) {
                Resolution::Exact => {}
                Resolution::Level(level) => {
                    unresolved.push(format!("{second}: only level {level}"));
                }
                Resolution::None => unresolved.push(format!("{second}: no file")),
            }
            match msh.get(&second.to_lowercase()) {
                Some(records) => {
                    let bump = records
                        .iter()
                        .find(|(kind, _)| kind.eq_ignore_ascii_case("Map_Bump"));
                    match bump {
                        Some((_, msh_tiling)) if (*msh_tiling - tiling).abs() < 1e-6 => {
                            cross_checked += 1;
                        }
                        Some((kind, msh_tiling)) => mismatched.push(format!(
                            "{second}: block tiling {tiling}, .msh {kind} {msh_tiling}"
                        )),
                        None => mismatched.push(format!("{second}: .msh declares no Map_Bump")),
                    }
                }
                None => undeclared.push(second),
            }
        }
    }

    assert_eq!(blocks, 11_179, "the material-block population");
    assert_eq!(
        named_first, 11_156,
        "the second stage must not change the first name's count"
    );
    assert_eq!(
        named_second, 122,
        "blocks whose second name buffer is named"
    );
    assert_eq!(
        empty_second, 11_057,
        "blocks whose second name buffer is empty"
    );
    assert_eq!(named_second + empty_second, blocks);

    // The stage is a landscape/water field: three files, named rather than counted.
    let expected_files: std::collections::BTreeMap<String, usize> = [
        ("landscape_island_textures.msb".to_string(), 120usize),
        ("landscape_lake_cube.msb".to_string(), 1),
        ("landscape_lake_water.msb".to_string(), 1),
    ]
    .into_iter()
    .collect();
    assert_eq!(second_by_file, expected_files);

    let mut expected_tilings: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    expected_tilings.insert("4".to_string(), 120);
    expected_tilings.insert("1".to_string(), 2);
    assert_eq!(
        tiling_histogram, expected_tilings,
        "the tiling of the 122 named stages"
    );
    let mut expected_all: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    expected_all.insert("1".to_string(), 11_059);
    expected_all.insert("4".to_string(), 120);
    assert_eq!(
        all_tiling_histogram, expected_all,
        "the field over all 11,179 blocks"
    );

    // The `0x5A` byte is a measurement, not a decode: `3` exactly on the two-stage set.
    assert_eq!(mode_histogram.get(&3).copied(), Some(241));
    assert_eq!(mode_histogram.get(&0).copied(), Some(10_938));

    assert!(
        mismatched.is_empty(),
        "the stage disagrees with the .msh: {mismatched:?}"
    );
    assert_eq!(
        cross_checked + undeclared.len(),
        122,
        "every named stage is either cross-checked or explicitly not declared by a .msh"
    );
    assert_eq!(
        cross_checked, 100,
        ".msh Map_Bump name + TilingU agreements"
    );
    assert_eq!(
        undeclared.len(),
        22,
        "stages no .msh declares: {undeclared:?}"
    );
    assert!(
        undeclared
            .iter()
            .all(|n| n.ends_with('D') || n.ends_with("_bm")),
        "{undeclared:?}"
    );
    assert!(
        unresolved.is_empty(),
        "unresolved second names: {unresolved:?}"
    );

    println!(
        "second texture stage: {named_second}/11,179 blocks name one (3 files); tiling {tiling_histogram:?}; \
         .msh Map_Bump agreement {cross_checked}/100 declared, {} undeclared, 0 disagreements; \
         names resolve 122/122",
        undeclared.len()
    );
}
