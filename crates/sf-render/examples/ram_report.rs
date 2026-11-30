// SPDX-License-Identifier: GPL-3.0-or-later
//! What a map load costs in RAM, stage by stage (the owner's "up to 7 GB while loading").
//!
//! `ram_report [map]` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS` set (map default:
//! Greyfell). Prints the process's private bytes, working set and peak working set after each
//! stage of the load, a sample every 20 ms in a file (`OPENFORCE_RAM_LOG`, a CSV), and what the
//! built scene holds (texture bytes by kind, mesh bytes, nodes, materials). `GPU=1` also builds
//! the GPU renderer (the phase that holds the map's textures before and during the upload) and
//! reports what the device holds, by category, after it.
//!
//! A tool, not a gate. The numbers are Windows' `GetProcessMemoryInfo` in MiB; the peak is what
//! the owner's task manager would have seen.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{JobTable, MapGrid, World};
use sf_render::{build_live_scene_with, Art, LiveArt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The process's memory: `(private bytes, working set, peak working set)` in MiB.
#[cfg(windows)]
fn memory() -> (f64, f64, f64) {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: `GetCurrentProcess` is a pseudo handle to this process and `counters` is a live,
    // correctly sized `PROCESS_MEMORY_COUNTERS`; the call only writes into it.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    let mib = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
    if ok == 0 {
        (f64::NAN, f64::NAN, f64::NAN)
    } else {
        (
            mib(counters.PagefileUsage),
            mib(counters.WorkingSetSize),
            mib(counters.PeakWorkingSetSize),
        )
    }
}

#[cfg(not(windows))]
fn memory() -> (f64, f64, f64) {
    (f64::NAN, f64::NAN, f64::NAN)
}

fn report(stage: &str, started: std::time::Instant) {
    let (private, now, peak) = memory();
    println!(
        "{stage:<44} private {private:8.1} MiB   working {now:8.1} MiB   peak {peak:8.1} MiB   {:7.2} s",
        started.elapsed().as_secs_f64()
    );
}

/// Samples the process's memory every 20 ms into a CSV, from a thread of its own: the peak of a
/// stage is only visible between two `report` calls.
struct Sampler {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Sampler {
    fn start() -> Sampler {
        let Some(path) = std::env::var_os("OPENFORCE_RAM_LOG") else {
            return Sampler {
                stop: Arc::new(AtomicBool::new(true)),
                thread: None,
            };
        };
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let started = std::time::Instant::now();
        let thread = std::thread::Builder::new()
            .name("ram-sampler".into())
            .spawn(move || {
                let Ok(mut file) = std::fs::File::create(&path) else {
                    return;
                };
                use std::io::Write;
                let _ = writeln!(file, "ms,private_mib,working_mib,peak_mib");
                while !flag.load(Ordering::Relaxed) {
                    let (private, working, peak) = memory();
                    let _ = writeln!(
                        file,
                        "{},{private:.1},{working:.1},{peak:.1}",
                        started.elapsed().as_millis()
                    );
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            })
            .ok();
        Sampler { stop, thread }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn main() {
    use std::time::Instant;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let map_path = args
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let sampler = Sampler::start();
    report("start", Instant::now());
    let t = Instant::now();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    report("database (GameData.cff)", t);
    let t = Instant::now();
    let art = Art::open(&install, &db).unwrap();
    if std::env::var_os("HD").is_some() {
        art.set_hd_textures(true);
    }
    if std::env::var("STREAM").map_or(true, |v| v != "0") {
        art.set_streaming(true);
    }
    report("art (paks mounted, figure tables)", t);
    let t = Instant::now();
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    report("map document", t);
    let t = Instant::now();
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.tick = 1296;
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    report("world (grid + figures)", t);
    let t = Instant::now();
    let live_art = LiveArt::from_map(&art, &doc);
    report("live art (object library, placements)", t);
    let t = Instant::now();
    let mut live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    report("live scene (terrain, objects, figures)", t);
    for note in &live.scene.notes {
        println!("note: {note}");
    }
    let model_tex: usize = live
        .models
        .iter()
        .map(|m| m.textures.iter().map(|t| t.bytes()).sum::<usize>())
        .sum();
    let anim_tex: usize = live
        .object_anims
        .iter()
        .map(|a| a.model.textures.iter().map(|t| t.bytes()).sum::<usize>())
        .sum();
    eprintln!(
        "textures kept by figure models: {:.1} MiB ({} models), by object clips: {:.1} MiB ({})",
        model_tex as f64 / 1048576.0,
        live.models.len(),
        anim_tex as f64 / 1048576.0,
        live.object_anims.len()
    );
    let breakdown = scene_breakdown(&live.scene);
    println!("{breakdown}");
    if std::env::var_os("GPU").is_some() {
        let t = Instant::now();
        let Some(context) = sf_render::gpu::GpuContext::create().unwrap() else {
            println!("no adapter");
            return;
        };
        report("GPU device", t);
        let t = Instant::now();
        let renderer = sf_render::gpu::GpuRenderer::new(
            &context,
            &live.scene,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        )
        .unwrap();
        report("GPU renderer (textures, meshes uploaded)", t);
        println!("renderer nodes: {}", renderer.node_count());
        if art.streaming() {
            let t = Instant::now();
            let uploader = |name: &str| match art.source_bytes(name) {
                Ok(sf_render::texture_source::Fetched::Raw(bytes)) => Some(bytes),
                Ok(sf_render::texture_source::Fetched::Blocks(blocks)) => {
                    sf_image::blocks_to_ktx2(&blocks, 3).ok()
                }
                Err(_) => None,
            };
            let bytes =
                renderer.upload_released(&context.device, &context.queue, &live.scene, &uploader);
            println!(
                "streamed upload: {:.1} MiB",
                bytes as f64 / (1024.0 * 1024.0)
            );
            report("streamed textures uploaded (one file at a time)", t);
        }
        if let Some(vram) = sf_render::vram::DeviceVram::of(&context.device) {
            for line in vram.lines() {
                println!("vram: {line}");
            }
        }
        let t = Instant::now();
        let freed = renderer.release_texture_data(&mut live.scene);
        println!(
            "released texture pixels: {:.1} MiB",
            freed as f64 / (1024.0 * 1024.0)
        );
        report(
            "after release_texture_data (the live window's steady state)",
            t,
        );
        // Keep the renderer alive to the end so the steady state is measured with it held.
        let _keep_renderer = &renderer;
    }
    // Keep the scene alive to the end so the peak is the whole load, not a freed stage.
    let _keep = (&db, &art, &doc, &world, &live_art, &live);
    report("end", Instant::now());
    drop(sampler);
}

/// What the scene's CPU copies hold, by kind: the textures (shipped blocks, decoded RGBA8, the
/// terrain's ground layers) and the meshes' vertex/index arrays.
fn scene_breakdown(scene: &sf_render::Scene) -> String {
    use sf_render::TexturePixels;
    let (mut blocks, mut rgba, mut blocks_n, mut rgba_n) = (0usize, 0usize, 0usize, 0usize);
    for t in &scene.textures {
        match &t.pixels {
            TexturePixels::Blocks(_) => {
                blocks += t.bytes();
                blocks_n += 1;
            }
            TexturePixels::Rgba8(_) => {
                rgba += t.bytes();
                rgba_n += 1;
            }
        }
    }
    let meshes: usize = scene
        .meshes
        .iter()
        .map(|m| {
            m.vertices.len() * std::mem::size_of::<sf_render::Vertex>()
                + m.indices.len() * std::mem::size_of::<u32>()
        })
        .sum();
    let (mut layers, mut detail, mut layer_n) = (0usize, 0usize, 0usize);
    if let Some(surface) = scene.terrain_surface.as_ref() {
        layer_n = surface.layers.len();
        layers = surface.layers.iter().map(|l| l.bytes()).sum();
        detail = surface.detail_layers.iter().map(|l| l.bytes()).sum();
    }
    let mib = |b: usize| b as f64 / 1048576.0;
    format!(
        "scene: {} nodes, {} meshes ({:.1} MiB), {} materials, {} textures ({:.1} MiB: {} block \
         surfaces {:.1} MiB, {} decoded RGBA8 {:.1} MiB), figures {}; terrain ground layers {} \
         ({:.1} MiB) + detail {:.1} MiB; uploads {:.1} MiB",
        scene.nodes.len(),
        scene.meshes.len(),
        mib(meshes),
        scene.materials.len(),
        scene.textures.len(),
        mib(blocks + rgba),
        blocks_n,
        mib(blocks),
        rgba_n,
        mib(rgba),
        scene.stats.entities,
        layer_n,
        mib(layers),
        mib(detail),
        mib(uploaded_texture_bytes(scene)),
    )
}

/// The texture bytes the renderer uploads: the shipped block surfaces for a native texture
/// (the levels from 4×4 up, which are the ones the GPU takes), and RGBA8 plus the CPU mip
/// chain for a decoded one — the volume the sampler actually reads.
fn uploaded_texture_bytes(scene: &sf_render::Scene) -> usize {
    scene
        .textures
        .iter()
        .map(|t| match &t.pixels {
            sf_render::TexturePixels::Blocks(blocks) => blocks
                .levels
                .iter()
                .take_while(|l| l.width >= 4 && l.height >= 4)
                .map(|l| l.data.len())
                .sum(),
            sf_render::TexturePixels::Rgba8(rgba8) => {
                let mut total = rgba8.len();
                let (mut w, mut h) = (t.width, t.height);
                while w > 1 && h > 1 && w % 2 == 0 && h % 2 == 0 {
                    w /= 2;
                    h /= 2;
                    total += (w as usize) * (h as usize) * 4;
                }
                total
            }
        })
        .sum()
}
