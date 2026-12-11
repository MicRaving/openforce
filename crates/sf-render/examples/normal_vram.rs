// SPDX-License-Identifier: GPL-3.0-or-later
//! What the renderer's **normal maps** cost on the GPU (RENDER-01-R28-normbc5-1).
//!
//! `normal_vram` builds an SF1 scene of a map with normal maps on (Medium, the level "on" picks)
//! and off, uploads each to a real device and reports the bytes its normal-map textures occupy,
//! split by the map's form. The normal maps of an SF1 scene are the HD tier's generated
//! `<stem>_n.ktx2` (RENDER-01-R26-visnorm31-2), BC5 on the disk; the object material's own packed
//! map (`TextureData::packed_normal_map`) is the other family this rule compresses, so the probe
//! also builds and round-trips one as a check.
//!
//! A tool, not a gate. Needs `SPELLFORCE_INSTALL`, `SPELLFORCE_CORPUS` and
//! `OPENFORCE_GAMEDATA` (a converted folder with the generated maps, i.e. `OPENFORCE_GOLDEN_GAMEDATA`);
//! `MAP=` picks the map (default Greyfell).
//!
//! Output: one line per form with its bytes and count, the total normal-map VRAM, and the whole
//! device's VRAM at the end.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

fn main() {
    let install = env_path("SPELLFORCE_INSTALL").expect("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS").expect("SPELLFORCE_CORPUS");
    let gamedata = env_path("OPENFORCE_GAMEDATA").expect("OPENFORCE_GAMEDATA");
    let map_path = std::env::var_os("MAP")
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));

    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let doc = sf_map::MapDocument::load(&map_path).unwrap();

    // The object material's own packed map: a 512^2 SF2-style map (x in alpha, y in green) as
    // BC5, against the RGBA8 it would have been — a check the probe runs on the CPU.
    let side = 512u32;
    let image = sf_image::DecodedImage {
        format: sf_image::PixelFormat::Masked { bits: 32 },
        width: side,
        height: side,
        mip_levels: 1,
        faces: 1,
        pixels: (0..side * side)
            .flat_map(|_| [128u8, 128, 0, 200])
            .collect(),
        raw: Vec::new(),
    };
    let packed = sf_render::TextureData::packed_normal_map("probe_n", &image, 3, 1).unwrap();
    println!(
        "one packed {side}x{side} normal map: {} bytes as {:?} ({} bytes as RGBA8, x{:.0} smaller)",
        packed.bytes(),
        packed.pixel_format().unwrap(),
        (side * side * 4) as usize,
        (side * side * 4) as f64 / packed.bytes() as f64,
    );

    for (label, medium) in [("off", false), ("medium", true)] {
        sf_render::devtweak::set_normal_maps(if medium {
            sf_render::devtweak::NormalMaps::Medium
        } else {
            sf_render::devtweak::NormalMaps::Off
        });
        let Some(context) = sf_render::gpu::GpuContext::create().unwrap() else {
            println!("{label}: no wgpu adapter on this machine");
            return;
        };
        let art = sf_render::Art::open(&install, &db).unwrap();
        let folder = sf_assets::GamedataDir::at(&gamedata);
        art.set_curated_textures(Some(folder));
        art.set_hd_textures(true);
        art.set_streaming(true);
        let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
        let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
        let mut world = sf_game::World::new(grid, sf_game::JobTable::from_millis(&[]));
        world.tick = 1296;
        let units = sf_game::units::UnitCatalog::from_database(&db);
        world.populate_from_map(&doc, &units);
        let live_art = sf_render::LiveArt::from_map(&art, &doc);
        let mut live = sf_render::build_live_scene_with(&world, None, Some(&live_art)).unwrap();
        let renderer = sf_render::gpu::GpuRenderer::new(
            &context,
            &live.scene,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        )
        .unwrap();
        // Fill the streamed textures from their files, then release the CPU copies.
        let source = |name: &str| match art.source_bytes(name) {
            Ok(sf_render::texture_source::Fetched::Raw(bytes)) => Some(bytes),
            Ok(sf_render::texture_source::Fetched::Blocks(blocks)) => {
                sf_image::blocks_to_ktx2(&blocks, 3).ok()
            }
            Err(_) => None,
        };
        renderer.upload_released(&context.device, &context.queue, &live.scene, &source);

        // The scene's normal maps: the textures a material names as its normal map, by form,
        // measured **before** the CPU pixels are released (the scene's own bytes).
        let mut bc5 = (0usize, 0u64);
        let mut rgba8 = (0usize, 0u64);
        let mut other = (0usize, 0u64);
        let mut seen = std::collections::BTreeSet::new();
        for material in &live.scene.materials {
            let Some(index) = material.normal_map else {
                continue;
            };
            if !seen.insert(index) {
                continue;
            }
            let Some(texture) = live.scene.textures.get(index) else {
                continue;
            };
            let bytes = texture.bytes() as u64;
            match texture.pixel_format() {
                Some(sf_image::PixelFormat::Bc5) => {
                    bc5.0 += 1;
                    bc5.1 += bytes;
                }
                Some(sf_image::PixelFormat::Masked { .. }) => {
                    rgba8.0 += 1;
                    rgba8.1 += bytes;
                }
                _ => {
                    other.0 += 1;
                    other.1 += bytes;
                }
            }
        }
        let scene_bytes: u64 = live.scene.textures.iter().map(|t| t.bytes() as u64).sum();
        let [curated, shipped, decoded] = renderer.texture_memory();
        println!(
            "{label}: materials' normal maps {} BC5 ({:.1} MiB), {} RGBA8 ({:.1} MiB), {} other \
             ({:.1} MiB); the scene {} textures {:.1} MiB (GPU: {} curated {:.1} MiB, {} shipped \
             blocks {:.1} MiB, {} RGBA8 {:.1} MiB)",
            bc5.0,
            bc5.1 as f64 / 1048576.0,
            rgba8.0,
            rgba8.1 as f64 / 1048576.0,
            other.0,
            other.1 as f64 / 1048576.0,
            live.scene.textures.len(),
            scene_bytes as f64 / 1048576.0,
            curated.0,
            curated.1 as f64 / 1048576.0,
            shipped.0,
            shipped.1 as f64 / 1048576.0,
            decoded.0,
            decoded.1 as f64 / 1048576.0,
        );
        // The ground's generated normal bundle (RENDER-01-83): the SF1 carrier, already BC5.
        for array in sf_render::gpu::ground_arrays() {
            if array.stage == "normal" {
                println!(
                    "{label}: the ground normal array {} slices of {}x{}, {}, {:.2} MiB",
                    array.slices,
                    array.side,
                    array.side,
                    array.form,
                    array.bytes as f64 / 1048576.0,
                );
            }
        }
        renderer.release_texture_data(&mut live.scene);
        if let Some(vram) = sf_render::vram::DeviceVram::of(&context.device) {
            println!(
                "{label}: device holds {:.1} MiB allocated",
                vram.allocated as f64 / 1048576.0
            );
        }
        drop(renderer);
        drop(live);
    }
}
