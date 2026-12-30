// SPDX-License-Identifier: GPL-3.0-or-later
//! The parts of the real building bodies (DESTRUCT-01-BUILDUP): the whole surface, nothing before
//! what carries it, even steps. `the_census_of_every_kind` prints the table the roll-out
//! statement is made from. Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_game::rts::RtsCatalog;
use sf_render::buildup::plan::BuildPlan;
use sf_render::buildup::plan_of;
use sf_render::objects::{prepare_building, ObjectLibrary, PreparedBuilding};
use sf_render::scene::Mesh;
use sf_render::Art;

/// The human woodcutter's hut, the large headquarters and the crossbow tower.
const SAMPLES: [u8; 3] = [4, 3, 13];

struct Fixture {
    art: Art,
    library: ObjectLibrary,
    catalog: RtsCatalog,
}

fn fixture() -> Option<Fixture> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    if !install.join("pak").is_dir() {
        return None;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let library = ObjectLibrary::load(&art);
    Some(Fixture {
        art,
        library,
        catalog: RtsCatalog::from_database(&db),
    })
}

/// The body a kind stands with: the still mesh, or the moving one at rest.
fn body(prepared: &PreparedBuilding) -> Option<Mesh> {
    if let Some(model) = prepared.anim_model() {
        let mut mesh = model.mesh.clone();
        mesh.vertices = model.pose(Some(sf_render::figure_anim::ClipKind::Idle), 0.0, 0.0);
        return Some(mesh);
    }
    let (scene, mesh) = prepared.body()?;
    scene.meshes.get(mesh).map(|m| (**m).clone())
}

fn area(at: [[f32; 3]; 3]) -> f64 {
    let d = |i: usize, k: usize| f64::from(at[i][k] - at[0][k]);
    let (a, b) = ([d(1, 0), d(1, 1), d(1, 2)], [d(2, 0), d(2, 1), d(2, 2)]);
    let c = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() * 0.5
}

/// `(surface, everything)` of a submesh's triangles.
fn mesh_area(vertices: &[sf_render::scene::Vertex], indices: &[u32]) -> f64 {
    indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| area([0, 1, 2].map(|k| vertices[t[k] as usize].position)))
        .sum()
}

fn check(kind: u8, mesh: &Mesh, plan: &BuildPlan) {
    // The surface, submesh by submesh: a cut triangle's shares add up to it.
    for (s, (sm, source)) in plan.submeshes.iter().zip(&mesh.submeshes).enumerate() {
        let of = &mesh.indices[source.first_index..source.first_index + source.index_count];
        let want = mesh_area(&mesh.vertices, of);
        let run = plan.surface_of(s);
        let got = mesh_area(
            &plan.vertices,
            &plan.indices[sm.first_index..sm.first_index + run],
        );
        assert!(
            (got - want).abs() < 1e-3 * want.max(1.0),
            "kind {kind} submesh {s}: {got} of {want}"
        );
    }
    // Every index stays inside one part.
    for t in plan.indices.as_chunks::<3>().0 {
        let part = |i: u32| {
            plan.parts
                .partition_point(|p| p.first_vertex + p.vertex_count <= i as usize)
        };
        assert!(part(t[0]) == part(t[1]) && part(t[1]) == part(t[2]));
    }
    for (i, p) in plan.parts.iter().enumerate() {
        assert!(
            p.grounded || !p.carriers.is_empty(),
            "kind {kind} part {i} floats"
        );
        assert!(p.carriers.iter().all(|c| usize::from(*c) < i));
    }
    for w in plan.parts.windows(2) {
        assert!(
            w[0].at < w[1].at && w[1].from <= w[0].at,
            "kind {kind}: a gap"
        );
    }
    assert_eq!(plan.standing(0.0), 0);
    assert_eq!(plan.standing(1.0), plan.parts.len());
}

#[test]
fn the_prototypes_come_apart_whole_and_in_order() {
    let Some(f) = fixture() else {
        println!("skip: install absent");
        return;
    };
    // `BUILDUP_KINDS`: these instead, to see what comes when.
    let asked = std::env::var("BUILDUP_KINDS").unwrap_or_default();
    let mut kinds: Vec<u8> = asked.split(',').filter_map(|n| n.parse().ok()).collect();
    if kinds.is_empty() {
        kinds = SAMPLES.to_vec();
    }
    for kind in kinds {
        let prepared = prepare_building(&f.art, &f.library, kind);
        let began = std::time::Instant::now();
        let plan = plan_of(&prepared, &f.art).unwrap();
        let ms = began.elapsed().as_secs_f64() * 1e3;
        let mesh = body(&prepared).unwrap();
        check(kind, &mesh, &plan);
        println!(
            "kind {kind} {}: {} triangles, {} parts, cut in {ms:.1} ms",
            mesh.name,
            mesh.indices.len() / 3,
            plan.parts.len()
        );
        list(&plan);
    }
}

fn list(plan: &BuildPlan) {
    for (i, p) in plan.parts.iter().enumerate() {
        let middle = (p.lo + p.hi).scale(0.5);
        println!(
            "  {i:3} {:.3}..{:.3} axis {} at {:5.1},{:5.1} y {:5.2}..{:5.2} size {:5.2} x {:5.2} on {:?}{}{}",
            p.from,
            p.at,
            p.axis,
            middle.x,
            middle.z,
            p.lo.y,
            p.hi.y,
            p.hi.x - p.lo.x,
            p.hi.z - p.lo.z,
            p.carriers,
            if p.grounded { " ground" } else { "" },
            if p.loose { " LOOSE" } else { "" },
        );
    }
}

/// The owner's rule for the motion: while a site is worked on nothing stands still for longer than
/// about 0.3 s. One worker's stroke is 0.76 s on the sim's ticks; several strike out of step.
#[test]
fn a_site_worked_on_never_stands_still() {
    let Some(f) = fixture() else {
        println!("skip: install absent");
        return;
    };
    for kind in SAMPLES {
        let prepared = prepare_building(&f.art, &f.library, kind);
        let (source, body) = prepared.body().unwrap();
        let strokes = f.catalog.buildings[&kind].build_work();
        for workers in [1u64, 4, 14] {
            let mut scene = source.clone();
            scene.push_node(sf_render::scene::Node {
                mesh: body,
                transform: sf_render::math::Mat4::IDENTITY,
                kind: sf_render::scene::NodeKind::Object,
                label: "body".into(),
                skinned: false,
            });
            let node = scene.nodes.len() - 1;
            let mut base = vec![sf_render::math::Mat4::IDENTITY; scene.nodes.len()];
            let mut fx = sf_render::buildup::BuildUpFx::default();
            let plan = plan_of(&prepared, &f.art);
            fx.adopt(&mut scene, &mut base, kind, plan, Some(body), 0.0);
            fx.uploaded();
            // Three strokes in 23 ticks.
            let done = |tick: u64| -> u64 {
                (0..workers)
                    .map(|w| (tick + w * 5) * 3 / 23 - w * 15 / 23)
                    .sum::<u64>()
                    .min(u64::from(strokes))
            };
            let (mut still, mut longest, mut at, mut end) = (0.0f64, 0.0f64, 0.0, 0.0);
            for frame in 0u64.. {
                let (tick, now) = (frame / 3, frame as f64 / 30.0);
                let left = strokes - done(tick) as u16;
                let state = sf_render::buildup::SiteState {
                    id: 1,
                    kind,
                    base: sf_render::math::Mat4::IDENTITY,
                    body: node,
                    progress: sf_render::buildup::progress(left, strokes),
                };
                if frame % 3 == 0 && !fx.site(&mut scene, &mut base, &state, now).0 {
                    end = now;
                    break;
                }
                let before = scene.meshes.last().unwrap().vertices.clone();
                fx.updates(&mut scene, now);
                let after = &scene.meshes.last().unwrap().vertices;
                let moved = before
                    .iter()
                    .zip(after)
                    .any(|(a, b)| (0..3).any(|k| (a.position[k] - b.position[k]).abs() > 1e-5));
                still = if moved || done(tick) == 0 {
                    0.0
                } else {
                    still + 1.0 / 30.0
                };
                if still > longest {
                    (longest, at) = (still, now);
                }
            }
            println!(
                "kind {kind}, {workers:2} workers: {end:6.1} s, longest still {longest:.2} s at {at:.1} s"
            );
            assert!(longest <= 0.3, "kind {kind}, {workers} workers");
        }
    }
}

/// The parts of a plan in their order, one line each: where the part is and how big.
fn order_of(plan: &BuildPlan) -> Vec<String> {
    let at = |v: sf_render::math::Vec3| format!("{:.2} {:.2} {:.2}", v.x, v.y, v.z);
    plan.parts
        .iter()
        .map(|p| format!("{} to {}", at(p.lo), at(p.hi)))
        .collect()
}

/// The orders an earlier census wrote (`BUILDUP_ORDER`): kind, then its lines.
fn orders_in(text: &str) -> std::collections::BTreeMap<u8, Vec<String>> {
    let mut out: std::collections::BTreeMap<u8, Vec<String>> = Default::default();
    for (kind, line) in text.lines().filter_map(|l| l.split_once(' ')) {
        if let Ok(kind) = kind.parse() {
            out.entry(kind).or_default().push(line.to_string());
        }
    }
    out
}

/// Every kind the plans offer, for the roll-out statement; the same checks hold for all.
/// `BUILDUP_ORDER` names a file for every kind's order; with `BUILDUP_ORDER_BEFORE`, such a file of
/// another version of the planner, the kinds whose order changed are named, each with the parts
/// that are new, gone or at another place, and as one list for `BUILDUP_KINDS`.
/// The last lines are the memory of the plans, race by race (PERF-01-R27-measure208-2): one copy of the
/// vertices and indices. A kind that was built holds three, the plan's, the scene's and the
/// renderer's; the scene's and the renderer's once more for each site that stood at the same time.
#[test]
#[ignore = "heavy: builds every building kind's drawables, about a minute"]
fn the_census_of_every_kind() {
    let Some(f) = fixture() else {
        println!("skip: install absent");
        return;
    };
    let before = std::env::var_os("BUILDUP_ORDER_BEFORE")
        .map(|path| orders_in(&std::fs::read_to_string(path).unwrap()));
    let mut orders = String::new();
    let mut changed: Vec<String> = Vec::new();
    let mut moved = String::new();
    println!("kind race strokes tris height parts coursed caps loose tallest ms mesh verts inside KiB body_KiB");
    // Per race: kinds, the plans' bytes, the bodies' own, inside and cap triangles.
    let mut races: std::collections::BTreeMap<String, [usize; 5]> = Default::default();
    for (kind, def) in &f.catalog.buildings {
        if f.library.building(*kind).is_none() {
            continue;
        }
        let prepared = prepare_building(&f.art, &f.library, *kind);
        let Some(mesh) = body(&prepared) else {
            println!("{kind:3} {} {:4} no body", def.race, def.build_work());
            continue;
        };
        let began = std::time::Instant::now();
        let Some(plan) = plan_of(&prepared, &f.art) else {
            panic!("kind {kind} has a body and no plan: {}", mesh.name);
        };
        let ms = began.elapsed().as_secs_f64() * 1e3;
        check(*kind, &mesh, &plan);
        let order = order_of(&plan);
        for line in &order {
            orders += &format!("{kind} {line}\n");
        }
        if let Some(old) = before.as_ref() {
            let old = old.get(kind).map(Vec::as_slice).unwrap_or_default();
            if old != order {
                if def.build_work() > 0 {
                    changed.push(kind.to_string());
                }
                moved += &format!(
                    "kind {kind} race {} work {}: {} parts, before {}\n",
                    def.race,
                    def.build_work(),
                    order.len(),
                    old.len()
                );
                for (k, line) in order.iter().enumerate() {
                    match old.iter().position(|o| o == line) {
                        None => moved += &format!("  new  {k:3}      {line}\n"),
                        // A part more or less before it moves a place by one or two.
                        Some(was) if was.abs_diff(k) > 2 => {
                            moved += &format!("  from {was:3} to {k:3} {line}\n");
                        }
                        Some(_) => {}
                    }
                }
                for (k, line) in old.iter().enumerate().filter(|(_, l)| !order.contains(l)) {
                    moved += &format!("  gone {k:3}      {line}\n");
                }
            }
        }
        let (lo, hi) = mesh.bounds().unwrap();
        let tallest = plan
            .parts
            .iter()
            .map(|p| p.hi.y - p.lo.y)
            .fold(0.0, f32::max);
        let bytes = |vertices: usize, indices: usize| {
            vertices * sf_render::scene::VERTEX_BYTES + indices * std::mem::size_of::<u32>()
        };
        let held = bytes(plan.vertices.len(), plan.indices.len());
        let own = bytes(mesh.vertices.len(), mesh.indices.len());
        let race = races.entry(def.race.to_string()).or_default();
        for (sum, n) in
            race.iter_mut()
                .zip([1, held, own, plan.inside_triangles, plan.cap_triangles])
        {
            *sum += n;
        }
        println!(
            "{kind:3} {} {:4} {:5} {:5.1} {:3} {:2} {:4} {:2} {tallest:4.1} {ms:5.1} {} {} {} {} {}",
            def.race,
            def.build_work(),
            mesh.indices.len() / 3,
            hi.y - lo.y,
            plan.parts.len(),
            plan.coursed,
            plan.cap_triangles,
            plan.parts.iter().filter(|p| p.loose).count(),
            mesh.name,
            plan.vertices.len(),
            plan.inside_triangles,
            held >> 10,
            own >> 10,
        );
    }
    if let Some(path) = std::env::var_os("BUILDUP_ORDER") {
        std::fs::write(path, orders).unwrap();
    }
    if before.is_some() {
        println!(
            "{moved}{} kinds workers build come in another order",
            changed.len()
        );
        println!("BUILDUP_KINDS={}", changed.join(","));
    }
    let mib = |bytes: usize| bytes as f64 / f64::from(1u32 << 20);
    let mut all = [0usize; 5];
    for (race, n) in &races {
        let [kinds, held, own, inside, caps] = *n;
        println!(
            "race {race}: {kinds} kinds, one copy {:.1} MiB, three {:.1} MiB, the bodies alone {:.1} MiB, {inside} inside and {caps} cap triangles",
            mib(held),
            mib(held * 3),
            mib(own),
        );
        for (sum, n) in all.iter_mut().zip(n) {
            *sum += n;
        }
    }
    println!(
        "all races: {} kinds, one copy {:.1} MiB, three {:.1} MiB, the bodies alone {:.1} MiB",
        all[0],
        mib(all[1]),
        mib(all[1] * 3),
        mib(all[2]),
    );
    assert!(
        all[1] > all[2],
        "a plan holds more than the body it is cut from"
    );
}

/// Every kind that workers build at 25, 50, 75 and 90 % and whole, one strip a kind
/// (`BUILDUP_SHEETS`: the folder; `BUILDUP_KINDS`: only these; `BUILDUP_BACK`: from behind;
/// `BUILDUP_AT`: other shares, in %).
#[test]
#[ignore = "heavy: draws every building kind five times, minutes; a look, not a check"]
fn the_sheets_of_every_kind() {
    use sf_render::gpu::{GpuContext, GpuRenderer};
    use sf_render::math::{Mat4, Vec3};
    use sf_render::objects::{add_building, DrawableCache};
    use sf_render::scene::{Material, Node, NodeKind, Scene, SubMeshRange, Vertex};
    let (Some(f), Some(dir)) = (fixture(), std::env::var_os("BUILDUP_SHEETS")) else {
        println!("skip: install or BUILDUP_SHEETS absent");
        return;
    };
    let numbers = |name: &str| -> Vec<u32> {
        let text = std::env::var(name).unwrap_or_default();
        text.split(',')
            .filter_map(|n| n.trim().parse().ok())
            .collect()
    };
    let only = numbers("BUILDUP_KINDS");
    let back = std::env::var_os("BUILDUP_BACK").is_some();
    let mut shares = numbers("BUILDUP_AT");
    if shares.is_empty() {
        shares = vec![25, 50, 75, 90, 100];
    }
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no adapter");
        return;
    };
    const SIDE: u32 = 480;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let world = sf_game::World::new(sf_game::MapGrid::flat(64), sf_game::JobTable::default());
    for (kind, def) in &f.catalog.buildings {
        if def.build_work() == 0 || (!only.is_empty() && !only.contains(&u32::from(*kind))) {
            continue;
        }
        let mut scene = Scene::empty();
        let mut base = Vec::new();
        let mut ground = Material::flat(None, [0.30, 0.36, 0.24, 1.0]);
        ground.cull_back = false;
        scene.materials.push(ground);
        let corners = [(-60.0, -60.0), (60.0, -60.0), (60.0, 60.0), (-60.0, 60.0)];
        scene.meshes.push(
            Mesh {
                name: "ground".into(),
                vertices: corners
                    .map(|(x, z)| Vertex {
                        position: [x, 0.0, z],
                        normal: [0.0, 1.0, 0.0],
                        uv: [0.0; 2],
                    })
                    .to_vec(),
                indices: vec![0, 1, 2, 0, 2, 3],
                submeshes: vec![SubMeshRange {
                    first_index: 0,
                    index_count: 6,
                    material: 0,
                }],
                skin: None,
            }
            .into(),
        );
        let mut cache = DrawableCache::without_decals();
        let nodes = add_building(
            &world,
            &f.art,
            &f.library,
            &mut cache,
            *kind,
            sf_game::Cell::new(32, 32),
            0,
            &mut scene,
            &mut base,
        );
        let Some(body) = nodes.body else {
            println!("kind {kind}: no body");
            continue;
        };
        let bounds = scene.meshes[scene.nodes[body].mesh].bounds().unwrap();
        scene.push_node(Node {
            mesh: 0,
            transform: Mat4::from_translation(Vec3::new(
                nodes.base.0[3][0],
                0.0,
                nodes.base.0[3][2],
            )),
            kind: NodeKind::Object,
            label: "ground".into(),
            skinned: false,
        });
        base.push(scene.nodes.last().unwrap().transform);
        let mut fx = sf_render::buildup::BuildUpFx::default();
        let hide = |base: &mut Vec<Mat4>, n: Option<usize>| {
            if let Some(n) = n {
                base[n] = sf_render::hidden_transform();
            }
        };
        hide(&mut base, nodes.frame);
        hide(&mut base, nodes.decal);
        let (lo, hi) = bounds;
        let middle = nodes.base.transform_point((lo + hi).scale(0.5));
        let far = (hi - lo).length() * 1.12;
        let turn = if back { -1.0 } else { 1.0 };
        let eye = middle + Vec3::new(0.55 * turn, 0.55, 0.65 * turn).scale(far);
        scene.camera = sf_render::CameraSpec::named(
            "sheet",
            sf_render::Camera::look_at(eye, middle, Vec3::Y).with_clip(0.2, 500.0),
        );
        let mut light = sf_render::SceneLight::neutral();
        light.sun_dir = Vec3::new(-0.35 * turn, 0.9, 0.75 * turn)
            .normalize_or(Vec3::Y)
            .to_array();
        light.ambient = [0.45; 3];
        light.directed = [0.65; 3];
        light.fog_curve = None;
        light.shadows = true;
        scene.light = Some(light);
        let mut state = sf_render::buildup::SiteState {
            id: 1,
            kind: *kind,
            base: nodes.base,
            body,
            progress: 0.01,
        };
        fx.site(&mut scene, &mut base, &state, 0.0);
        let model = cache.anim_model(&f.art, &f.library, *kind);
        for job in fx.take_wanted() {
            let job = job.with_model(model.clone());
            fx.adopt(
                &mut scene,
                &mut base,
                *kind,
                job.run(Some(&f.art)),
                Some(job.body()),
                0.0,
            );
        }
        fx.uploaded();
        fx.site(&mut scene, &mut base, &state, 0.0);
        fx.updates(&mut scene, 0.0);
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        let mut frames = Vec::new();
        for share in &shares {
            fx.retain(&mut scene, &mut base, |_| false);
            state.progress = *share as f32 / 100.0;
            let parts = fx.site(&mut scene, &mut base, &state, 0.0).0;
            for u in fx.updates(&mut scene, 0.0) {
                renderer.apply_mesh_update(&context.queue, &u);
            }
            let mut now = base.clone();
            if parts {
                hide(&mut now, Some(body));
            }
            renderer.set_node_transforms(&now);
            frames.push(
                renderer
                    .render_offscreen(&context.device, &context.queue, &scene, SIDE, SIDE, format)
                    .unwrap(),
            );
        }
        let wide = SIDE * frames.len() as u32;
        let mut rgba8 = Vec::with_capacity((wide * SIDE * 4) as usize);
        for y in 0..SIDE as usize {
            for f in &frames {
                let row = SIDE as usize * 4;
                rgba8.extend_from_slice(&f.rgba8[y * row..(y + 1) * row]);
            }
        }
        if let Some(mut strip) = frames.pop() {
            strip.width = wide;
            strip.rgba8 = rgba8;
            let path = PathBuf::from(&dir).join(format!("{}_{kind:03}.png", def.race));
            sf_render::capture::write_png(&path, &strip).unwrap();
        }
    }
}
