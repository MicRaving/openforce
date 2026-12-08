// SPDX-License-Identifier: GPL-3.0-or-later
//! Which files the ground is drawn from (MAP-01-22): the material row's own
//! `texture/<name>.dds` (0x008A34F0 -> 0x0079AC10), and a file put over it reaches the terrain's
//! layers, with the HD setting off and on. Skips without `SPELLFORCE_INSTALL` and
//! `SPELLFORCE_CORPUS`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_image::PixelFormat;
use sf_render::scene::{TextureData, TexturePixels};
use sf_render::{build_live_scene_with, world_from_map_file, Art, LiveArt};
use std::path::{Path, PathBuf};

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// A DXT1 file of `side` whose every block is `block`, with its whole chain.
fn dxt1(side: u32, block: [u8; 8]) -> Vec<u8> {
    let levels = side.ilog2() + 1;
    let mut out = b"DDS ".to_vec();
    let mut word = |v: u32| out.extend_from_slice(&v.to_le_bytes());
    for v in [124, 0x000A_1007, side, side, side * side / 2, 0, levels] {
        word(v);
    }
    for _ in 0..11 {
        word(0);
    }
    for v in [32, 4, u32::from_le_bytes(*b"DXT1"), 0, 0, 0, 0, 0] {
        word(v);
    }
    for v in [0x0040_1008, 0, 0, 0, 0] {
        word(v);
    }
    for level in 0..levels {
        let blocks = (side >> level).max(1).div_ceil(4).pow(2) as usize;
        out.extend(block.repeat(blocks));
    }
    out
}

/// An HD copy: a solid BC7 KTX2 of `side`.
fn ktx2(side: u32, colour: [u8; 4]) -> Vec<u8> {
    let blocks = sf_render::ground_bc7::flat(colour, side).unwrap();
    sf_image::blocks_to_ktx2(&blocks, 3).unwrap()
}

fn form(t: &TextureData) -> (u32, PixelFormat) {
    match &t.pixels {
        TexturePixels::Blocks(b) => (t.width, b.format),
        TexturePixels::Rgba8(_) => panic!("{} is decoded", t.name),
    }
}

fn mount(install: &Path, over: Option<&Path>) -> sf_io::vfs::Vfs {
    let mut vfs = sf_io::vfs::Vfs::new();
    sf_assets::gamedata::mount_install_base(&mut vfs, install, "").unwrap();
    if let Some(over) = over {
        vfs.add_directory("", over).unwrap();
    }
    vfs
}

#[test]
fn a_replaced_landscape_island_file_reaches_the_ground() {
    let (Some(install), Some(corpus)) = (
        env_path("SPELLFORCE_INSTALL"),
        env_path("SPELLFORCE_CORPUS"),
    ) else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let map = corpus.join("map/campaign/000_Greyfell.map");
    if !map.is_file() {
        eprintln!("skipped: no Greyfell");
        return;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let scratch = std::env::temp_dir().join(format!("of-ground-files-{}", std::process::id()));
    let over = scratch.join("over");
    std::fs::create_dir_all(over.join("texture")).unwrap();

    // The shipped files: the `.dds`, not a chart level, at its size and form with its own chain.
    let shipped = Art::from_vfs(mount(&install, None), &db).unwrap();
    shipped.set_curated_textures(None);
    let base = shipped
        .ground_file("landscape_island_001_base", false)
        .unwrap();
    assert_eq!(base.data.name, "texture/landscape_island_001_base.dds");
    assert_eq!(form(&base.data), (256, PixelFormat::Bc1));
    let detail = shipped
        .ground_file("landscape_island_001_baseD", false)
        .unwrap();
    assert_eq!(detail.data.name, "texture/landscape_island_001_based.dds");
    assert_eq!(form(&detail.data), (256, PixelFormat::Bc2));
    assert!(!detail.mirrored);
    // A chart level is the same picture with its rows the other way (the engine reads it bottom
    // first), so a copy made from a level is drawn turned round.
    let level = shipped
        .decoded_texture_at("texture/terrain/landscape_island_075_stonemudd_l8.tga")
        .unwrap();
    let own = shipped
        .ground_file("landscape_island_075_stonemudD", false)
        .unwrap();
    let (own, level) = (own.data.texels().unwrap(), level.texels().unwrap());
    let apart = |turned: bool| -> u64 {
        own.chunks(256 * 4)
            .enumerate()
            .map(|(y, row)| {
                let other = if turned { 255 - y } else { y };
                let other = &level[other * 256 * 4..][..256 * 4];
                row.iter()
                    .zip(other)
                    .map(|(a, b)| u64::from(a.abs_diff(*b)))
                    .sum::<u64>()
            })
            .sum()
    };
    assert!(apart(true) * 3 < apart(false), "the level is upside down");

    // Greyfell's own rows, so the replaced ones are drawn: every ground's base is replaced.
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let names: Vec<String> = {
        let msb = shipped.read("mesh/landscape_island_textures.msb").unwrap();
        let msb = sf_assets::MsbDocument::parse(&msb).unwrap();
        msb.submeshes
            .iter()
            .filter_map(|b| b.material_texture_name())
            .map(|n| n.to_ascii_lowercase())
            .collect()
    };
    for name in &names {
        std::fs::write(
            over.join(format!("texture/{name}.dds")),
            dxt1(1024, [0x00, 0xf8, 0x00, 0xf8, 0, 0, 0, 0]),
        )
        .unwrap();
    }
    // The HD folder holds our upscale of every chart level: complete, so the tier is HD.
    let gamedata = sf_assets::GamedataDir::at(scratch.join("gamedata"));
    std::fs::create_dir_all(gamedata.textures_hd_dir()).unwrap();
    let upscale = ktx2(64, [0, 0, 255, 255]);
    for name in &names {
        std::fs::write(gamedata.hd_texture(&format!("{name}_l8")), &upscale).unwrap();
    }
    let art = Art::from_vfs(mount(&install, Some(&over)), &db).unwrap();
    art.set_curated_textures(Some(gamedata.clone()));
    let world = world_from_map_file(&map).unwrap();
    for hd in [false, true] {
        art.set_hd_textures(hd);
        let live_art = LiveArt::from_map(&art, &doc);
        let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
        let surface = live.scene.terrain_surface.as_ref().unwrap();
        let held = surface.layers.iter().chain(surface.detail_layers.iter());
        let mut checked = 0;
        for layer in held.filter(|l| !l.pixels_released() && !l.name.starts_with("flat ")) {
            assert!(
                layer.name.starts_with("texture/landscape_island_"),
                "hd {hd}: {} is not the replaced file",
                layer.name
            );
            assert_eq!(
                form(layer),
                (1024, PixelFormat::Bc1),
                "hd {hd}: {}",
                layer.name
            );
            checked += 1;
        }
        assert!(checked > 20, "hd {hd}: {checked} layers");
        // A layer's file is held once however many layers draw it.
        let mut seen = std::collections::HashSet::new();
        for layer in surface
            .detail_layers
            .iter()
            .filter(|l| !l.pixels_released())
        {
            assert!(seen.insert(&layer.name), "{} is held twice", layer.name);
        }
    }

    // Nothing replaced: HD draws our upscale of the level until the HD folder has a copy of the
    // `.dds` itself (the HRT pack), which wins; HD off draws the shipped file.
    shipped.set_curated_textures(Some(gamedata.clone()));
    shipped.set_hd_textures(true);
    let found = shipped
        .ground_file("landscape_island_001_base", true)
        .unwrap();
    assert_eq!(
        found.data.name,
        "textures_hd/landscape_island_001_base_l8.ktx2"
    );
    assert!(found.mirrored, "our upscale of a level");
    std::fs::write(
        gamedata.hd_texture("landscape_island_001_base"),
        ktx2(128, [0, 255, 0, 255]),
    )
    .unwrap();
    shipped.set_curated_textures(Some(gamedata));
    let found = shipped
        .ground_file("landscape_island_001_base", true)
        .unwrap();
    assert_eq!(
        found.data.name,
        "textures_hd/landscape_island_001_base.ktx2"
    );
    assert_eq!(form(&found.data), (128, PixelFormat::Bc7));
    let found = shipped
        .ground_file("landscape_island_001_base", false)
        .unwrap();
    assert_eq!(found.data.name, "texture/landscape_island_001_base.dds");
    let _ = std::fs::remove_dir_all(&scratch);
}

/// A ground's HD copy is the **upscale of the ground's own file** (`textures_hd/<ground>.ktx2`,
/// from the near ground's `.dds`) or, when the folder has none, the upscale of one of the ground's
/// chart levels (`textures_hd/<ground>_l<N>.ktx2`, drawn turned round in `v`). The order is the
/// lookup's own rule (MAP-01-22): the `.dds` copy first, then the largest level.
///
/// Lane hdground29 measured the owner's HD pack: 240 of the 240 near grounds carry **only** a
/// `_l8` level, so the ground was drawn from the 512 px upscale of a 256 px thumbnail while the
/// pack's own base maps (1024/2048 px, HRT's art) went unused - the low-resolution ground the
/// owner saw. This test states which file wins and that a missing `.dds` copy falls back to a level.
#[test]
fn a_ground_prefers_its_own_hd_copy_and_falls_back_to_a_level() {
    let Some(install) = env_path("SPELLFORCE_INSTALL") else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let scratch = std::env::temp_dir().join(format!("of-hd-ground-{}", std::process::id()));
    let gamedata = sf_assets::GamedataDir::at(scratch.join("gamedata"));
    std::fs::create_dir_all(gamedata.textures_hd_dir()).unwrap();
    // A ground with only a level upscale (the owner's pack's shape), and one with both.
    std::fs::write(
        gamedata.hd_texture("landscape_island_002_grass_l8"),
        ktx2(512, [0, 200, 0, 255]),
    )
    .unwrap();
    std::fs::write(
        gamedata.hd_texture("landscape_island_001_base"),
        ktx2(1024, [200, 0, 0, 255]),
    )
    .unwrap();
    std::fs::write(
        gamedata.hd_texture("landscape_island_001_base_l8"),
        ktx2(512, [0, 0, 200, 255]),
    )
    .unwrap();
    let art = Art::from_vfs(mount(&install, None), &db).unwrap();
    art.set_curated_textures(Some(gamedata));
    art.set_hd_textures(true);
    // A level-only ground: the level's upscale, turned round in `v` (a level is the `.dds` mirror).
    let found = art.ground_file("landscape_island_002_grass", true).unwrap();
    assert_eq!(
        found.data.name,
        "textures_hd/landscape_island_002_grass_l8.ktx2"
    );
    assert_eq!(found.data.width, 512);
    assert!(found.mirrored, "a level is drawn turned round");
    // A ground with its own copy: the `.dds` upscale wins, unmirrored, above the level's size.
    let found = art.ground_file("landscape_island_001_base", true).unwrap();
    assert_eq!(
        found.data.name,
        "textures_hd/landscape_island_001_base.ktx2"
    );
    assert_eq!(found.data.width, 1024);
    assert!(!found.mirrored, "the .dds is drawn the way up it is");
    // HD off: the shipped `.dds` in both cases.
    for name in ["landscape_island_001_base", "landscape_island_002_grass"] {
        let found = art.ground_file(name, false).unwrap();
        assert_eq!(found.data.name, format!("texture/{name}.dds"));
        assert!(!found.mirrored);
    }
    let _ = std::fs::remove_dir_all(&scratch);
}

/// The CPU-texel lookup (`Art::decoded_texture`, ASSETS-02-R28-hdload30-1) is the same file the
/// GPU path uploads: with HD on, an effect sprite, a water normal or a sky layer whose HD copy is
/// 512/1024 px decodes at that size, and with HD off it is the shipped 256/512 px picture. Before
/// this rule the effect atlas, the environment maps, the lava and the minimap read the shipped file
/// while the HD setting was on, so 149 of the owner's 160 `effect_*` stems were never drawn.
#[test]
fn the_cpu_texel_lookup_takes_the_hd_copy_only_while_the_setting_is_on() {
    let Some(install) = env_path("SPELLFORCE_INSTALL") else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let scratch = std::env::temp_dir().join(format!("of-hd-decoded-{}", std::process::id()));
    let gamedata = sf_assets::GamedataDir::at(scratch.join("gamedata"));
    std::fs::create_dir_all(gamedata.textures_hd_dir()).unwrap();
    // A shipped file and its HD copy at twice the side.
    let shipped = Art::from_vfs(mount(&install, None), &db).unwrap();
    let probe = [
        "effect_spell_stone",
        "waternormal",
        "landscape_island_002_grass",
    ]
    .into_iter()
    .find(|n| shipped.read(&format!("texture/{n}.dds")).is_some())
    .expect("the install ships one of the probes");
    let own = shipped.decoded_texture(probe).unwrap();
    let own_side = own.width;
    std::fs::write(
        gamedata.hd_texture(probe),
        ktx2(own_side * 2, [10, 20, 30, 255]),
    )
    .unwrap();
    // A stem in a folder drops to the folder's flat name, as the curated folder is flat (the
    // lake frames are `texture/water/wm_0000`, the HD folder keeps `wm_0000`). Written before
    // the folder is read, because the lookup lists the folder once (`CuratedTextures::at`).
    std::fs::write(gamedata.hd_texture("wm_probe"), ktx2(16, [1, 2, 3, 255])).unwrap();
    let art = Art::from_vfs(mount(&install, None), &db).unwrap();
    art.set_curated_textures(Some(gamedata.clone()));
    art.set_hd_textures(false);
    assert_eq!(
        art.decoded_texture(probe).map(|t| t.width),
        Some(own_side),
        "off: the shipped file"
    );
    art.set_hd_textures(true);
    let hd = art.decoded_texture(probe).unwrap();
    assert_eq!(hd.width, own_side * 2, "on: the HD copy's own size");
    let px = hd.texels().unwrap();
    assert_eq!(
        px.get(..4),
        Some([10, 20, 30, 255].as_slice()),
        "the HD copy's own texels, decoded"
    );
    assert_eq!(
        art.decoded_texture("water/wm_probe").map(|t| t.width),
        Some(16),
        "a sub-folder stem finds the flat HD copy"
    );
    assert!(art.decoded_texture("wm_absent").is_none());
    let _ = std::fs::remove_dir_all(&scratch);
}

/// A stem the HD folder lacks is the shipped picture on every lookup, also where a packed install
/// keeps only the converted copy (its base pack drops the file a converted twin serves): the HD
/// setting never turns a gap into "no texture". A combined HD pack has such gaps on purpose.
#[test]
fn a_gap_in_the_hd_folder_falls_back_to_the_converted_copy() {
    let Some(install) = env_path("SPELLFORCE_INSTALL") else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let scratch = std::env::temp_dir().join(format!("of-hd-gap-{}", std::process::id()));
    let gamedata = sf_assets::GamedataDir::at(scratch.join("gamedata"));
    std::fs::create_dir_all(gamedata.textures_dir()).unwrap();
    std::fs::create_dir_all(gamedata.textures_hd_dir()).unwrap();
    // No install file of this name exists: the converted copy is the only one.
    std::fs::write(
        gamedata.converted_texture("hdgap_pruned"),
        ktx2(16, [255, 0, 0, 255]),
    )
    .unwrap();
    std::fs::write(
        gamedata.hd_texture("hdgap_held"),
        ktx2(32, [0, 0, 255, 255]),
    )
    .unwrap();
    let art = Art::from_vfs(mount(&install, None), &db).unwrap();
    art.set_curated_textures(Some(gamedata));
    art.set_hd_textures(true);
    for streaming in [false, true] {
        art.set_streaming(streaming);
        for (name, side) in [("hdgap_pruned", 16), ("hdgap_held", 32)] {
            let found = art.texture(name).map(|t| t.width);
            assert_eq!(found, Some(side), "texture {name}, streaming {streaming}");
            let found = art.texture_with_pixels(name).map(|t| t.width);
            assert_eq!(found, Some(side), "pixels {name}, streaming {streaming}");
            assert!(art.source_bytes(name).is_ok(), "bytes {name}");
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}

/// A BC5 KTX2 whose every texel is `(x, y)`: the container `assets.convert normal_maps` writes
/// (RENDER-01-R26-visnorm31-2).
fn bc5(side: u32, x: u8, y: u8) -> Vec<u8> {
    let rgba: Vec<u8> = (0..side * side).flat_map(|_| [x, y, 0, 255]).collect();
    let data = sf_assets::bc_encode::encode_bc5(&rgba, side, side);
    let blocks = sf_image::BlockImage {
        format: PixelFormat::Bc5,
        width: side,
        height: side,
        levels: vec![sf_image::BlockSurface {
            width: side,
            height: side,
            data,
        }],
        alpha: sf_image::AlphaCoverage {
            holes: false,
            opaque: true,
            partial: false,
        },
    };
    sf_image::blocks_to_ktx2(&blocks, 3).unwrap()
}

/// The channel means of an RGBA8 picture.
fn means(px: &[u8]) -> [f64; 4] {
    let n = (px.len() / 4).max(1) as f64;
    let mut sum = [0u64; 4];
    for t in px.as_chunks::<4>().0 {
        for (s, v) in sum.iter_mut().zip(t) {
            *s += u64::from(*v);
        }
    }
    sum.map(|s| s as f64 / n)
}

/// **The shipped second texture stage is not a normal map and not a height map**
/// (RENDER-01-R26-visnorm31-1): its 122 named blocks are the ground's `...D` detail pictures (a
/// colour, complete and tileable, whose alpha is the blend strip atlas), the grayscale `worldD`
/// detail, and the lake's bump map - a **flat** (128, 128, 255) normal with no relief. Reading a
/// few of them is the evidence the "shipped bump" state of the setting cannot draw.
#[test]
fn the_shipped_second_stage_is_a_detail_picture_not_a_normal_or_height_map() {
    let Some(install) = env_path("SPELLFORCE_INSTALL") else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::from_vfs(mount(&install, None), &db).unwrap();
    art.set_curated_textures(None);
    let texels = |stem: &str| {
        art.decoded_texture(stem)
            .unwrap()
            .texels()
            .unwrap()
            .into_owned()
    };

    // A ground's `...D` map: a colour picture, not the (128, 128, 255) a normal map is.
    let d = texels("landscape_island_002_grassd");
    let [r, g, b, _] = means(&d);
    assert!(
        b < r.min(g) - 10.0,
        "the D map's blue is not a normal's high blue: ({r:.0}, {g:.0}, {b:.0})"
    );
    let clear = d.as_chunks::<4>().0.iter().filter(|t| t[3] < 8).count();
    let opaque = d.as_chunks::<4>().0.iter().filter(|t| t[3] > 240).count();
    assert!(
        clear > 0 && opaque > 0,
        "the D map's alpha is the strip atlas: {clear} clear, {opaque} opaque"
    );

    // `worldD`: a grayscale detail picture (a height-like detail, not a tangent normal).
    let w = texels("landscape_island_worldd");
    let [r, g, b, _] = means(&w);
    assert!(
        (r - g).abs() < 8.0 && (g - b).abs() < 8.0 && b < 200.0,
        "worldD is not grayscale detail: ({r:.0}, {g:.0}, {b:.0})"
    );

    // The lake's bump map: already a tangent normal, and a flat one (no relief to draw).
    let bm = texels("landscape_lake_water_bm");
    let [r, g, b, _] = means(&bm);
    assert!(
        b > 250.0 && (r - 128.0).abs() < 4.0 && (g - 128.0).abs() < 4.0,
        "the lake bump map is not a flat normal: ({r:.0}, {g:.0}, {b:.0})"
    );
}

/// A generated normal map is read beside its HD colour only while the HD tier is on
/// (RENDER-01-R26-visnorm31-2): the file is `<stem>_n.ktx2`, a BC5 map the renderer binds linear.
#[test]
fn a_generated_normal_map_is_found_beside_the_hd_colour() {
    let Some(install) = env_path("SPELLFORCE_INSTALL") else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let scratch = std::env::temp_dir().join(format!("of-normal-map-{}", std::process::id()));
    let gamedata = sf_assets::GamedataDir::at(scratch.join("gamedata"));
    std::fs::create_dir_all(gamedata.textures_hd_dir()).unwrap();
    std::fs::write(
        gamedata.hd_texture("landscape_island_001_base_n"),
        bc5(8, 200, 60),
    )
    .unwrap();
    let art = Art::from_vfs(mount(&install, None), &db).unwrap();
    art.set_curated_textures(Some(gamedata));
    art.set_hd_textures(true);
    let map = art
        .normal_texture("landscape_island_001_base")
        .expect("the map");
    assert_eq!((map.width, map.height), (8, 8));
    assert_eq!(map.pixel_format(), Some(PixelFormat::Bc5));
    assert!(art.normal_texture("landscape_island_001_absent").is_none());
    art.set_hd_textures(false);
    assert!(
        art.normal_texture("landscape_island_001_base").is_none(),
        "a generated map is HD data: it is not read with the HD tier off"
    );
    let _ = std::fs::remove_dir_all(&scratch);
}
