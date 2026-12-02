// SPDX-License-Identifier: GPL-3.0-or-later
//! The Wave-N capture: textured geometry and a posed figure at two ticks, written under the
//! project's run directory with their metadata sidecars (D19, `docs/AGENT_SURFACE.md` §3).
//!
//! These are the captures `evidence/wave-n-11-textures-skinning.md` reports. They exercise the
//! real offscreen path (`capture_scene`); on a machine with no adapter they skip with the reason
//! rather than fabricate a frame. The installation stays read-only: every write goes under
//! `.openforce-runs/`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::{Figure, JobTable, MapGrid, World};
use sf_render::{
    build_scene, capture_scene, Camera, CameraSpec, CaptureOutcome, CaptureRequest, FigureAssets,
    MeshSource, SceneBuildOptions, SceneContent,
};
use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The run directory: under `Rust/.openforce-runs`, never the process working directory.
fn run_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.openforce-runs/wn11-textures-skinning")
}

/// The Wave-U run directory, so a `.msh` tiling capture is not filed under the Wave-N report.
fn run_dir_wu() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.openforce-runs/wu11-msh")
}

fn world_with_one_entity() -> World {
    let mut world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
    world.insert(1, Figure::default());
    world
}

fn capture(
    scene: sf_render::Scene,
    dir: &Path,
    stem: &str,
    tick: u64,
    width: u32,
    height: u32,
) -> CaptureOutcome {
    let request = CaptureRequest {
        scene,
        image_path: dir.join(format!("{stem}.png")),
        metadata_path: dir.join(format!("{stem}.json")),
        width,
        height,
        tick,
        sim_hash: "0".repeat(16),
        build: "openforce-sf-render-tests".to_string(),
    };
    capture_scene(&request).unwrap()
}

/// Textured geometry: the arcanum's three material blocks resolve their own textures, and the
/// capture records how many loaded and how many materials resolved.
#[test]
fn a_capture_shows_textured_geometry() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("building_darkelf_arcanum.msb");
    if !mesh.is_file() {
        println!("skip: the golden .msb is absent");
        return;
    }
    let dir = run_dir();
    let options = SceneBuildOptions {
        content: SceneContent {
            object: Some(MeshSource::new(&mesh)),
            texture_root: Some(root.join("texture")),
            ..SceneContent::default()
        },
        // A camera that frames the model: eye above and in front, looking at the mesh centre.
        camera: Some(CameraSpec::named(
            "textured-object",
            Camera::look_at(
                sf_render::Vec3::new(6.0, 8.0, -10.0),
                sf_render::Vec3::new(0.0, 2.0, 0.0),
                sf_render::Vec3::Y,
            ),
        )),
        ..SceneBuildOptions::default()
    };
    let scene = build_scene(&world_with_one_entity(), &options).unwrap();
    assert!(scene.stats.textures > 0, "the capture must be textured");
    assert!(scene.stats.materials_textured > 0);

    let start = std::time::Instant::now();
    let outcome = capture(scene.clone(), &dir, "wn11-textured", 0, 800, 600);
    let elapsed = start.elapsed().as_secs_f64();
    match outcome {
        CaptureOutcome::Captured(result) => {
            assert!(result.image_path.is_file());
            assert!(result.metadata_path.is_file());
            let colors = distinct_colors(&result.image_path);
            assert!(
                colors > 1,
                "a blank frame would have a single colour; got {colors}"
            );
            println!(
                "captured {} ({} textures, {}/{} materials resolved, {} triangles, {} distinct \
                 colours) in {:.1} ms",
                result.image_path.display(),
                result.metadata.stats.textures,
                result.metadata.stats.materials_textured,
                result.metadata.stats.materials,
                result.metadata.stats.drawn_triangles,
                colors,
                elapsed * 1000.0
            );
        }
        CaptureOutcome::Skipped { reason } => println!("skip: {reason}"),
    }
}

/// The number of distinct RGB triples in a PNG — a frame that drew nothing has one.
fn distinct_colors(path: &Path) -> usize {
    let file = std::fs::File::open(path).unwrap();
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().unwrap();
    let Some(size) = reader.output_buffer_size() else {
        return 1;
    };
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).unwrap();
    let bytes = &buf[..info.buffer_size()];
    let mut set = std::collections::BTreeSet::new();
    for px in bytes.as_chunks::<4>().0 {
        set.insert([px[0], px[1], px[2]]);
    }
    set.len()
}

/// A posed figure at two ticks: the two captures must differ, because the poses differ.
#[test]
fn a_capture_shows_a_figure_at_two_ticks() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let stem = "figure_npc_saurian_undead";
    let skin_dir = root.join("skinning").join("b20");
    let mesh = skin_dir.join(format!("{stem}.msb"));
    let bsi = skin_dir.join(format!("{stem}.bsi"));
    let bor = root.join("animation").join(format!("{stem}.bor"));
    let bob = root.join("animation").join(format!("{stem}_walk.bob"));
    if !(mesh.is_file() && bsi.is_file() && bor.is_file() && bob.is_file()) {
        println!("skip: the figure asset set is incomplete");
        return;
    }
    let dir = run_dir();

    let mut figure = FigureAssets::new(&mesh);
    figure.skin = Some(bsi);
    figure.skeleton = Some(bor);
    figure.animation = Some(bob);
    let options = SceneBuildOptions {
        content: SceneContent {
            figure: Some(figure),
            texture_root: Some(root.join("texture")),
            ..SceneContent::default()
        },
        camera: Some(CameraSpec::named(
            "posed-figure",
            // The figure's own up-axis is +z (the mesh is z-up), so the camera's up is +z too.
            Camera::look_at(
                sf_render::Vec3::new(3.0, -6.0, 2.5),
                sf_render::Vec3::new(0.0, 0.0, 1.2),
                sf_render::Vec3::new(0.0, 0.0, 1.0),
            ),
        )),
        ..SceneBuildOptions::default()
    };

    let mut results = Vec::new();
    for (stem_name, tick) in [("wn11-figure-tick0", 0u64), ("wn11-figure-tick50", 50u64)] {
        let world = world_with_one_entity();
        let mut options = options.clone();
        options.tick = tick;
        let scene = build_scene(&world, &options).unwrap();
        assert_eq!(
            scene.stats.skinned_figures, 1,
            "{:?}",
            scene.stats.unskinned_reasons
        );
        assert!(
            scene.stats.skinned_vertices > 0,
            "the figure must skin vertices"
        );
        let start = std::time::Instant::now();
        let outcome = capture(scene, &dir, stem_name, tick, 640, 480);
        let elapsed = start.elapsed().as_secs_f64();
        match outcome {
            CaptureOutcome::Captured(result) => {
                println!(
                    "captured {} at tick {tick}: {} skinned vertices, {} textures, {} triangles, {:.1} ms",
                    result.image_path.display(),
                    result.metadata.stats.skinned_vertices,
                    result.metadata.stats.textures,
                    result.metadata.stats.drawn_triangles,
                    elapsed * 1000.0
                );
                results.push(Some(result));
            }
            CaptureOutcome::Skipped { reason } => {
                println!("skip: {reason}");
                results.push(None);
            }
        }
    }

    // If a device was present, the two frames must not be identical.
    if let (Some(a), Some(b)) = (&results[0], &results[1]) {
        let ia = std::fs::read(&a.image_path).unwrap();
        let ib = std::fs::read(&b.image_path).unwrap();
        assert_ne!(ia, ib, "two different ticks produced the same image");
        let ca = distinct_colors(&a.image_path);
        let cb = distinct_colors(&b.image_path);
        assert!(ca > 1 && cb > 1, "a posed figure must draw something");
        println!(
            "the two captures differ ({} vs {} bytes; {ca} vs {cb} distinct colours)",
            ia.len(),
            ib.len()
        );
    }
}

/// A project-authored textured quad whose material block carries `name` at the measured name
/// offset and `tiling` at the measured `TilingU` offset, written to a temp path
/// (`docs/ARCHITECTURE.md` section 5: never in the corpus). The geometry is original project work; the texture
/// it names is the corpus's, referenced by name.
fn planted_probe_msb(path: &Path, name: &str, tiling: f32) {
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
                vertex([1.0, 1.0, 0.0], [1.0, 1.0]),
            ],
            triangles: vec![
                sf_assets::MeshTriangle {
                    indices: [0, 1, 2],
                    control: 0,
                },
                sf_assets::MeshTriangle {
                    indices: [1, 3, 2],
                    control: 0,
                },
            ],
            material_raw: material,
        }],
        bounding_box: ([0.0, 0.0, 0.0], [1.0, 1.0, 0.0]),
    };
    std::fs::write(path, doc.write()).unwrap();
}

/// A capture that shows **both** decoded rules at once: a texture that exists only as a mip level
/// (`ui_splashscreen4` → `ui_splashscreen4_l9.tga`, 512×512) and the material block's own
/// `TilingU` applied as a UV scale.
///
/// The controls are captures of the *same* probe with other planted values, so the frame is
/// causal evidence rather than an illustration:
///
/// * `TilingU = 1` — the same texture, no scaling: the image must **differ** from the tiled one,
///   or the field is not being applied;
/// * `TilingU = 0` — the value the UI and font materials carry, which is deliberately **not**
///   applied: the image must be **byte-identical** to the `1` case, or a zero is being applied;
/// * `sky_saturn` — a name with no file at any level: zero textures, so the level rule cannot
///   fabricate a hit.
#[test]
fn a_capture_shows_a_mip_resolved_texture_with_its_tiling_applied() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let texture_root = root.join("texture");
    if !texture_root.is_dir() {
        println!("skip: the texture tree is absent");
        return;
    }
    let dir = run_dir();
    let work = std::env::temp_dir().join("openforce_wp11_capture_probes");
    if std::fs::create_dir_all(&work).is_err() {
        println!("skip: no temp directory");
        return;
    }

    // The camera frames the unit quad head-on: eye on +z, target the quad's centre, up +y.
    let options = |mesh: &Path| SceneBuildOptions {
        content: SceneContent {
            object: Some(MeshSource::new(mesh)),
            texture_root: Some(texture_root.clone()),
            ..SceneContent::default()
        },
        camera: Some(CameraSpec::named(
            "tiling-probe",
            Camera::look_at(
                sf_render::Vec3::new(0.5, 0.5, 2.0),
                sf_render::Vec3::new(0.5, 0.5, 0.0),
                sf_render::Vec3::Y,
            ),
        )),
        ..SceneBuildOptions::default()
    };

    // The subject: a name with no plain file, resolved through its level.
    let probe = work.join("mip_tiling_probe.msb");
    planted_probe_msb(&probe, "ui_splashscreen4", 4.0);
    let scene = build_scene(&world_with_one_entity(), &options(&probe)).unwrap();
    assert_eq!(
        scene.stats.textures, 1,
        "the name must resolve through a level"
    );
    assert_eq!(scene.stats.materials_textured, 1);
    assert_eq!(scene.stats.materials_tiled, 1);
    let texture_name = scene.textures[0].name.clone();
    let texture_size = (scene.textures[0].width, scene.textures[0].height);
    assert_eq!(texture_name, "ui_splashscreen4_l9.tga");
    assert_eq!(texture_size, (512, 512), "level 9 is 512x512");
    assert_eq!(scene.materials[0].uv_scale, [4.0, 4.0]);

    let mut frames: Vec<(String, PathBuf)> = Vec::new();
    let subject_path = match capture(scene, &dir, "wp11-mip-tiling", 0, 640, 480) {
        CaptureOutcome::Captured(result) => {
            let colors = distinct_colors(&result.image_path);
            assert!(colors > 1, "a blank frame has one colour; got {colors}");
            println!(
                "captured {} ({} texture [{}], {}/{} materials resolved, {} tiled, {} distinct \
                 colours)",
                result.image_path.display(),
                result.metadata.stats.textures,
                texture_name,
                result.metadata.stats.materials_textured,
                result.metadata.stats.materials,
                result.metadata.stats.materials_tiled,
                colors
            );
            result.image_path
        }
        CaptureOutcome::Skipped { reason } => {
            println!("skip: {reason}");
            return;
        }
    };

    // The controls.
    for (stem, tiling, name) in [
        ("wp11-tiling-one", 1.0f32, "ui_splashscreen4"),
        ("wp11-tiling-zero", 0.0f32, "ui_splashscreen4"),
        ("wp11-tiling-missing", 4.0f32, "sky_saturn"),
    ] {
        let path = work.join(format!("{stem}.msb"));
        planted_probe_msb(&path, name, tiling);
        let scene = build_scene(&world_with_one_entity(), &options(&path)).unwrap();
        if name == "sky_saturn" {
            assert_eq!(scene.stats.textures, 0, "no file exists at any level");
            assert_eq!(scene.stats.materials_textured, 0);
        } else if tiling == 0.0 {
            assert_eq!(scene.stats.textures, 1);
            assert_eq!(
                scene.stats.materials_tiled, 0,
                "a zero tiling must not be applied"
            );
            assert_eq!(scene.materials[0].uv_scale, [1.0, 1.0]);
        } else {
            // `TilingU = 1.0` is the corpus default, so the material is not "tiled".
            assert_eq!(scene.stats.materials_tiled, 0);
            assert_eq!(scene.materials[0].uv_scale, [1.0, 1.0]);
        }
        if let CaptureOutcome::Captured(result) = capture(scene, &dir, stem, 0, 640, 480) {
            frames.push((stem.to_string(), result.image_path));
        }
    }

    let read = |stem: &str| -> Vec<u8> {
        frames
            .iter()
            .find(|(name, _)| name == stem)
            .map(|(_, path)| std::fs::read(path).unwrap_or_default())
            .unwrap_or_default()
    };
    let subject_bytes = std::fs::read(&subject_path).unwrap_or_default();
    let one = read("wp11-tiling-one");
    let zero = read("wp11-tiling-zero");
    let missing = read("wp11-tiling-missing");
    assert!(
        !subject_bytes.is_empty() && !one.is_empty() && !zero.is_empty() && !missing.is_empty(),
        "every control must have produced a frame"
    );
    // The field is applied: 4x tiling must not look like no tiling.
    assert_ne!(
        subject_bytes, one,
        "the tiling was not applied: 4x and 1x produced the same image"
    );
    // …and a zero is not applied: it must look exactly like no tiling.
    assert_eq!(
        zero, one,
        "a zero tiling was applied: 0x and 1x should be the same frame"
    );
    // The missing name draws nothing textured, so its frame differs from the textured ones.
    assert_ne!(missing, one, "a missing name cannot have drawn the texture");
    println!(
        "tiling applied: 4x differs from 1x ({} vs {} bytes); 0x is byte-identical to 1x \
         ({} bytes); a missing name differs ({} bytes)",
        subject_bytes.len(),
        one.len(),
        zero.len(),
        missing.len()
    );
    let _ = std::fs::remove_dir_all(&work);
}

/// Many distinct textures resolved through the level rule at once: the main-menu background
/// atlas, whose material blocks name `ui_mainmenu<n>` — a name with no plain file, resolved to
/// its `_l8` (256×256) level.
#[test]
fn a_capture_shows_mip_resolved_ui_textures() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("ui_mainmenu_bg_daemon.msb");
    if !mesh.is_file() {
        println!("skip: the main-menu mesh is absent");
        return;
    }
    let dir = run_dir();
    let options = SceneBuildOptions {
        content: SceneContent {
            object: Some(MeshSource::new(&mesh)),
            texture_root: Some(root.join("texture")),
            ..SceneContent::default()
        },
        camera: Some(CameraSpec::named(
            "mainmenu-tiles",
            Camera::look_at(
                sf_render::Vec3::new(511.0, 1100.0, -384.0),
                sf_render::Vec3::new(511.0, 0.0, -384.0),
                sf_render::Vec3::new(0.0, 0.0, -1.0),
            ),
        )),
        ..SceneBuildOptions::default()
    };
    let scene = build_scene(&world_with_one_entity(), &options).unwrap();
    assert_eq!(scene.stats.materials, 20);
    assert_eq!(
        scene.stats.materials_textured, 20,
        "every main-menu material must resolve through its level"
    );
    // 20 materials name 20 `ui_mainmenu<n>` stems; some of those share one shipped level file, so
    // the texture list is shorter than the material list — measured, not assumed.
    assert_eq!(scene.stats.textures, 16);
    assert!(
        scene
            .textures
            .iter()
            .all(|t| t.width == 256 && t.height == 256),
        "every resolved level is 8 (256x256): {:?}",
        scene
            .textures
            .iter()
            .map(|t| (t.name.clone(), t.width, t.height))
            .collect::<Vec<_>>()
    );
    // The UI materials carry a zero tiling, which is deliberately **not** applied.
    assert_eq!(scene.stats.materials_tiled, 0);

    let outcome = capture(scene, &dir, "wp11-mip-ui", 0, 640, 480);
    match outcome {
        CaptureOutcome::Captured(result) => {
            let colors = distinct_colors(&result.image_path);
            assert!(colors > 1, "a blank frame has one colour; got {colors}");
            println!(
                "captured {} ({} textures, {}/{} materials resolved, {} tiled, {} triangles, \
                 {} distinct colours)",
                result.image_path.display(),
                result.metadata.stats.textures,
                result.metadata.stats.materials_textured,
                result.metadata.stats.materials,
                result.metadata.stats.materials_tiled,
                result.metadata.stats.drawn_triangles,
                colors
            );
        }
        CaptureOutcome::Skipped { reason } => println!("skip: {reason}"),
    }
}

/// The `.msh` route's tiling is **applied**, shown by a capture: the corpus subject
/// `mesh\landscape_island_textures.msh` declares `TilingU = 16` on its 101 base materials and `4`
/// on its 100 `D` materials, so the tiled frame must differ from the same scene with the scale
/// forced back to 1×.
///
/// The controls are causal: the same scene, the same mesh, the same camera, and the *only*
/// difference is the applied scale. A second pair plants two project-authored `.msh` files that
/// differ only in the `TilingU` record — `0` and `1` — and requires their frames to be
/// **byte-identical**, because a zero is deliberately not applied; a third plants `0.25` and
/// requires it to differ, so "identical" is not a frame that ignores the field.
#[test]
fn a_capture_shows_the_msh_tiling_applied() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("landscape_island_textures.msh");
    let texture_root = root.join("texture");
    if !mesh.is_file() || !texture_root.is_dir() {
        println!("skip: the .msh subject or the texture tree is absent");
        return;
    }
    let dir = run_dir_wu();

    // The quad lies in the x/z plane (y = 0), spanning x 0..11 and z -11..0.
    let options = |mesh: &Path| SceneBuildOptions {
        content: SceneContent {
            object: Some(MeshSource::new(mesh)),
            texture_root: Some(texture_root.clone()),
            ..SceneContent::default()
        },
        camera: Some(CameraSpec::named(
            "msh-tiling-probe",
            Camera::look_at(
                sf_render::Vec3::new(5.5, 14.0, -5.5),
                sf_render::Vec3::new(5.5, 0.0, -5.5),
                sf_render::Vec3::new(0.0, 0.0, -1.0),
            ),
        )),
        ..SceneBuildOptions::default()
    };

    let scene = build_scene(&world_with_one_entity(), &options(&mesh)).unwrap();
    assert_eq!(scene.stats.materials, 201);
    assert_eq!(
        scene.stats.materials_tiled, 201,
        "the .msh route must apply the 16x and 4x tilings"
    );
    assert_eq!(
        scene
            .materials
            .iter()
            .filter(|m| m.uv_scale == [16.0, 16.0])
            .count(),
        101
    );
    assert_eq!(
        scene
            .materials
            .iter()
            .filter(|m| m.uv_scale == [4.0, 4.0])
            .count(),
        100
    );

    // The `.msh` is a **material catalogue**: its 201 polygons are the same quad, so drawing all
    // of them is a depth fight between coincident faces. The capture therefore draws the mesh's
    // own submesh range for one base material (index 1, `landscape_island_001_base`, tiled 16x),
    // through the real loader and the real index buffer. Nothing about the material is changed.
    let subject = |scene: &mut sf_render::Scene| {
        let Some(mesh) = scene.meshes.first_mut().map(std::sync::Arc::make_mut) else {
            return;
        };
        let Some(range) = mesh.submeshes.iter().find(|r| r.material == 1).copied() else {
            return;
        };
        mesh.submeshes = vec![range];
        scene.stats.submeshes = 1;
        scene.stats.drawn_triangles = (range.index_count / 3) as u64;
        scene.stats.drawn_vertices = mesh.vertex_count() as u64;
    };
    let mut tiled_scene = scene.clone();
    subject(&mut tiled_scene);
    assert_eq!(
        tiled_scene.materials.first().map(|m| m.uv_scale),
        Some([16.0, 16.0])
    );
    assert_eq!(tiled_scene.stats.drawn_triangles, 1);

    let tiled = match capture(tiled_scene, &dir, "wu11-msh-tiled", 0, 640, 480) {
        CaptureOutcome::Captured(result) => {
            let colors = distinct_colors(&result.image_path);
            assert!(colors > 1, "a blank frame has one colour; got {colors}");
            println!(
                "captured {} ({} materials, {} tiled, {} second stages, {colors} distinct colours)",
                result.image_path.display(),
                result.metadata.stats.materials,
                result.metadata.stats.materials_tiled,
                result.metadata.stats.materials_second_textured
            );
            result.image_path
        }
        CaptureOutcome::Skipped { reason } => {
            println!("skip: {reason}");
            return;
        }
    };

    // The control: the same scene with the scale forced back to 1x on the first stage only.
    let mut flat = scene;
    for material in &mut flat.materials {
        material.uv_scale = [1.0, 1.0];
    }
    flat.stats.materials_tiled = 0;
    subject(&mut flat);
    let flat_path = match capture(flat, &dir, "wu11-msh-flat", 0, 640, 480) {
        CaptureOutcome::Captured(result) => result.image_path,
        CaptureOutcome::Skipped { reason } => {
            println!("skip: {reason}");
            return;
        }
    };

    let tiled_bytes = std::fs::read(&tiled).unwrap_or_default();
    let flat_bytes = std::fs::read(&flat_path).unwrap_or_default();
    assert!(
        !tiled_bytes.is_empty() && !flat_bytes.is_empty(),
        "both frames must have been written"
    );
    assert_ne!(
        tiled_bytes, flat_bytes,
        "the .msh tiling was not applied: the 16x/4x frame is byte-identical to the 1x frame"
    );
    println!(
        "msh tiling applied: the tiled frame differs from 1x ({} vs {} bytes)",
        tiled_bytes.len(),
        flat_bytes.len()
    );

    // The planted controls: identical files apart from the `TilingU` record.
    let work = std::env::temp_dir().join(format!(
        "openforce_wu11_msh_capture_probes_{}",
        std::process::id()
    ));
    if std::fs::create_dir_all(&work).is_err() {
        println!("skip: no temp directory for the planted controls");
        return;
    }
    let planted = |stem: &str, tiling: f32| -> PathBuf {
        let path = work.join(format!("{stem}.msh"));
        let text = format!(
            "[Vertex]\n{{\n\tNumOfV = 4\n\tV0 = 0.0, 0.0, 0.0\n\tV1 = 11.0, 0.0, 0.0\n\t\
             V2 = 11.0, 0.0, -11.0\n\tV3 = 0.0, 0.0, -11.0\n}}\n\n\
             [Material]\n{{\n\tNumOfM = 1\n\t[M0]\n\t{{\n\t\tName = \"planted\"\n\t\t\
             [Map_Diffuse]\n\t\t{{\n\t\t\tName = \"landscape_island_001_base\"\n\t\t\t\
             Bitmap = \"landscape_island_001_base\"\n\t\t\tMappingType = \"Explicit\"\n\t\t\t\
             TilingU = {tiling}\n\t\t\tTilingV = 1.0\n\t\t}}\n\t}}\n}}\n\n\
             [Polygon]\n{{\n\tNumOfP = 2\n\t[P0]\n\t{{\n\t\tG = 0\n\t\tV0 = 0\n\t\tV1 = 1\n\t\t\
             V2 = 2\n\t\tM = 0\n\t\tP0 = 0.0, 0.0\n\t\tP1 = 1.0, 0.0\n\t\tP2 = 1.0, 1.0\n\t}}\n\t\
             [P1]\n\t{{\n\t\tG = 0\n\t\tV0 = 0\n\t\tV1 = 2\n\t\tV2 = 3\n\t\tM = 0\n\t\t\
             P0 = 0.0, 0.0\n\t\tP1 = 1.0, 1.0\n\t\tP2 = 0.0, 1.0\n\t}}\n}}\n"
        );
        std::fs::write(&path, text.as_bytes()).unwrap();
        path
    };
    let frames = |stem: &str, tiling: f32, scene_stem: &str| -> Option<PathBuf> {
        let path = planted(stem, tiling);
        let scene = build_scene(&world_with_one_entity(), &options(&path)).unwrap();
        assert_eq!(scene.materials.len(), 1);
        match capture(scene, &dir, scene_stem, 0, 640, 480) {
            CaptureOutcome::Captured(result) => Some(result.image_path),
            CaptureOutcome::Skipped { reason } => {
                println!("skip: {reason}");
                None
            }
        }
    };
    let one = frames("planted_one", 1.0, "wu11-msh-tiling-one");
    let zero = frames("planted_zero", 0.0, "wu11-msh-tiling-zero");
    let quarter = frames("planted_quarter", 0.25, "wu11-msh-tiling-quarter");
    let _ = std::fs::remove_dir_all(&work);
    if let (Some(one), Some(zero), Some(quarter)) = (one, zero, quarter) {
        let one = std::fs::read(one).unwrap_or_default();
        let zero = std::fs::read(zero).unwrap_or_default();
        let quarter = std::fs::read(quarter).unwrap_or_default();
        assert!(!one.is_empty() && !zero.is_empty() && !quarter.is_empty());
        assert_eq!(
            zero, one,
            "a zero .msh tiling was applied: the 0x and 1x planted frames differ"
        );
        assert_ne!(
            quarter, one,
            "the planted 0.25 was ignored: the 0.25x and 1x frames are identical"
        );
        println!(
            "planted .msh controls: 0x is byte-identical to 1x ({} bytes); 0.25x differs ({} bytes)",
            zero.len(),
            quarter.len()
        );
    }
}
