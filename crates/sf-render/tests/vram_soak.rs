// SPDX-License-Identifier: GPL-3.0-or-later
//! The map-change VRAM soak (PERF-01-VRAM): one GPU device travels across six campaign maps and
//! back to the first, the renderer replaced on each hop as the live window does
//! ([`sf_render::gpu::GpuRenderer::replace`]), and logs the device's live allocations per
//! category after each hop.
//!
//! The budget: what stays resident besides the current map's own scene (textures, meshes,
//! figure arenas, terrain) is the same after every hop as after hop 1, within
//! [`CARRY_TOLERANCE`]; and the revisit of the first map holds what its first visit held, within
//! [`REVISIT_TOLERANCE`].
//!
//! Minutes of work, so it is ignored by default; run it in release:
//! `cargo test --release -p sf-render --test vram_soak -- --ignored --nocapture`.
//! Needs `SPELLFORCE_INSTALL`, `SPELLFORCE_CORPUS` and a GPU whose backend gives allocator
//! reports (Vulkan, DX12); skips otherwise. `VRAM_SOAK_HD=0` loads the original textures,
//! `VRAM_SOAK_HOPS=n` stops after n hops, `VRAM_SOAK_OLD_ORDER=1` builds each new renderer
//! beside the old one (the r41 order) and reports the peak that order reaches.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{JobTable, MapGrid, World};
use sf_render::effects::{EffectArt, EffectLibrary};
use sf_render::gpu::{GpuContext, GpuRenderer};
use sf_render::vram::{mib, settle, DeviceVram};
use sf_render::{build_live_scene_with, Art, LiveArt};
use std::path::PathBuf;
use std::time::Instant;

/// The maps of the soak, in travel order; the last hop returns to the first.
const MAPS: [&str; 7] = [
    "000_Greyfell",
    "001_liannon",
    "002_eloni",
    "003_leafshade",
    "004_the_shiel",
    "005_wildland_pass",
    "000_Greyfell",
];

/// The carry-over (resident minus the current map's scene) may grow by this much over hop 1:
/// the device's own pools (staging, command buffers) settle in steps.
const CARRY_TOLERANCE: u64 = 64 << 20;
/// The revisit may differ from the first visit by this share of the first visit's total.
const REVISIT_TOLERANCE: f64 = 0.05;

/// The categories that belong to the current map's scene.
const SCENE: [&str; 4] = ["textures", "meshes", "figure arenas", "terrain"];

fn carry_over(v: &DeviceVram) -> u64 {
    let scene: u64 = SCENE.iter().map(|c| v.bytes(c)).sum();
    v.allocated.saturating_sub(scene)
}

#[test]
#[ignore = "minutes of corpus and GPU work; run in release with --ignored"]
fn a_map_change_releases_the_previous_map() {
    let (Some(install), Some(corpus)) = (
        std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from),
        std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from),
    ) else {
        eprintln!("skip: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
        return;
    };
    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skip: no GPU adapter");
        return;
    };
    if DeviceVram::of(&context.device).is_none() {
        eprintln!("skip: the backend gives no allocator report");
        return;
    }
    let old_order = std::env::var_os("VRAM_SOAK_OLD_ORDER").is_some();
    let hd = std::env::var("VRAM_SOAK_HD").map_or(true, |v| v != "0");
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let footprints = FootprintCatalog::from_database(&db);
    let units = sf_game::units::UnitCatalog::from_database(&db);

    let mut renderer: Option<GpuRenderer> = None;
    let mut first: Option<DeviceVram> = None;
    let mut failures = Vec::new();
    let mut peak = 0u64;
    // `VRAM_SOAK_HOPS=n` stops after n hops (a timing probe; the budget needs all of them).
    let hops = std::env::var("VRAM_SOAK_HOPS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(MAPS.len())
        .clamp(1, MAPS.len());
    for (hop, name) in MAPS.iter().take(hops).enumerate() {
        let hop = hop + 1;
        let map = corpus.join(format!("map/campaign/{name}.map"));
        // The app opens the art for each load (`play::open_art_with`).
        let art = Art::open(&install, &db).unwrap();
        art.set_hd_textures(hd);
        let doc = sf_map::MapDocument::load(&map).unwrap();
        let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
        let mut world = World::new(grid, JobTable::from_millis(&[]));
        world.populate_from_map(&doc, &units);
        let live_art = LiveArt::from_map(&art, &doc);
        let started = Instant::now();
        let mut live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
        let scene_build = started.elapsed().as_secs_f64();
        for note in live
            .scene
            .notes
            .iter()
            .filter(|n| n.starts_with("scene build"))
        {
            eprintln!("    {note}");
        }
        let started = Instant::now();
        // The swap, step by step as `GpuRenderer::replace` takes it, so the allocation peak can
        // be read between the build and the first frame's submit (the upload's staging is
        // still held then).
        if let Some(old) = renderer.as_mut().filter(|_| !old_order) {
            old.release_scene(&context.device);
        }
        let next = GpuRenderer::new(&context, &live.scene, format).unwrap();
        settle(&context.device);
        let built = DeviceVram::of(&context.device).unwrap();
        peak = peak.max(built.allocated);
        eprintln!(
            "    after the build, before a submit: {:.1} MiB allocated, {:.1} MiB reserved",
            mib(built.allocated),
            mib(built.reserved)
        );
        if hop == 1 {
            for line in built.lines() {
                eprintln!("      {line}");
            }
        }
        renderer = Some(next);
        settle(&context.device);
        let r = renderer.as_mut().unwrap();
        let upload = started.elapsed().as_secs_f64();
        r.release_texture_data(&mut live.scene);
        // The map's effects pass, as the window attaches it to each new renderer.
        if let Ok(lib) = EffectLibrary::load(&|p: &str| art.read(p)) {
            let fx = EffectArt::load(&art, &lib);
            r.attach_effects(&context, &fx).unwrap();
        }
        // One frame, so the lazily made targets exist too.
        let _ = r.render_offscreen(
            &context.device,
            &context.queue,
            &live.scene,
            1280,
            720,
            format,
        );
        settle(&context.device);
        let v = DeviceVram::of(&context.device).unwrap();
        peak = peak.max(v.allocated);
        let [curated, shipped, decoded] = r.texture_memory();
        eprintln!(
            "hop {hop} {name}: scene build {scene_build:.1} s, upload {upload:.1} s; renderer \
             textures: {} curated ({:.1} MiB), {} shipped blocks ({:.1} MiB), {} RGBA8 ({:.1} MiB)",
            curated.0,
            mib(curated.1),
            shipped.0,
            mib(shipped.1),
            decoded.0,
            mib(decoded.1)
        );
        for line in v.lines() {
            eprintln!("    {line}");
        }
        eprintln!("    carry-over     {:9.1} MiB", mib(carry_over(&v)));
        // The build's own peak: the map plus at most one flush of staging
        // (`sf_render::vram::UploadFlush`).
        let build_peak = v.allocated + sf_render::vram::FLUSH_BYTES + CARRY_TOLERANCE;
        if !old_order && built.allocated > build_peak {
            failures.push(format!(
                "hop {hop} {name}: the build held {:.1} MiB before its first frame, the map holds \
                 {:.1} MiB",
                mib(built.allocated),
                mib(v.allocated)
            ));
        }
        match first.as_ref() {
            None => first = Some(v),
            Some(f) => {
                let grown = carry_over(&v).saturating_sub(carry_over(f));
                if grown > CARRY_TOLERANCE {
                    failures.push(format!(
                        "hop {hop} {name}: the carry-over grew {:.1} MiB over hop 1",
                        mib(grown)
                    ));
                }
                if hop == MAPS.len() {
                    let diff = v.allocated.abs_diff(f.allocated) as f64;
                    if diff > REVISIT_TOLERANCE * f.allocated as f64 {
                        failures.push(format!(
                            "revisit of {name}: {:.1} MiB against {:.1} MiB on hop 1",
                            mib(v.allocated),
                            mib(f.allocated)
                        ));
                    }
                }
            }
        }
        drop(live);
    }
    eprintln!("peak allocated after a hop: {:.1} MiB", mib(peak));
    assert!(failures.is_empty(), "VRAM budget: {failures:#?}");
}
