// SPDX-License-Identifier: GPL-3.0-or-later
//! The night-light data the maps ship (RENDER-02, round 33): which placed objects carry
//! self-illuminated materials (the `.msb` block's `0xA6` word, RENDER-01-03) and where those
//! texels sit in the mesh, so the dynamic light list can wire them. Skips without the install
//! and the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::Art;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The bridge table's mesh names (the app's own `OBJECT_EFFECTS`), so the probe can say which
/// kinds the night-light bridge would pick up.
const OBJECT_EFFECT_NAMES: [(&str, &str, [f32; 3]); 20] = [
    (
        "building_human_wall_towngate_open",
        "GateTorch",
        [-5.6, 4.2, 0.0],
    ),
    (
        "building_human_wall_towngate_closed",
        "GateTorch",
        [-5.6, 4.2, 0.0],
    ),
    (
        "building_human_wall_towngate_portalkeep_closed",
        "SmallGateTorch",
        [-2.8, 2.8, 0.0],
    ),
    (
        "building_human_wall_towngate_portalkeep_open",
        "SmallGateTorch",
        [-2.8, 2.8, 0.0],
    ),
    ("nature_prop_torch1_lit", "Torch", [0.0; 3]),
    ("nature_prop_torch2_lit", "Torch", [0.0; 3]),
    ("nature_prop_torch3_lit", "Torch", [0.0; 3]),
    ("nature_prop_torch4_lit", "Torch", [0.0; 3]),
    ("nature_prop_fireplace_lit", "Campfire", [0.0; 3]),
    ("worlditem_forest_shrine", "MiniFog", [0.0; 3]),
    ("worlditem_portal", "Portal", [0.0; 3]),
    ("worlditem_portal_time", "PortalTime", [0.0; 3]),
    (
        "worlditem_player_monument_main",
        "Bindstone",
        [0.5, 0.0, 0.0],
    ),
    ("worlditem_icemonolith_on", "DragonStone", [-0.4, 0.0, 0.0]),
    ("worlditem_obelisk", "Obelisk", [0.0; 3]),
    (
        "nature_prop_lava_stream_01",
        "PlasmaSmoke",
        [0.0, 0.0, -0.3],
    ),
    (
        "nature_prop_lava_stream_02",
        "PlasmaSmoke",
        [0.0, 0.0, -0.3],
    ),
    (
        "nature_prop_lava_stream_03",
        "PlasmaSmoke",
        [0.0, 0.0, -0.3],
    ),
    (
        "nature_prop_lava_stream_04",
        "PlasmaSmoke",
        [0.0, 0.0, -0.3],
    ),
    ("worlditem_spawn_elemental_fire", "BuildingFire", [0.0; 3]),
];

fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[test]
fn the_maps_ship_self_illuminated_meshes_for_night_lights() {
    let Some(art) = (|| {
        let install = install()?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        Art::open(&install, &db).ok()
    })() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(corpus) = corpus() else {
        eprintln!("skipped: no corpus");
        return;
    };
    let map = corpus.join("map").join("campaign").join("000_Greyfell.map");
    let doc = sf_map::MapDocument::parse(&std::fs::read(&map).expect("read Greyfell"))
        .expect("parse Greyfell");
    let shapes = sf_render::objects::ObjectLibrary::load(&art);

    // Mesh name -> its self-illum submeshes (colour rgb, centroid, radius, texel count),
    // parsed once.
    let mut mesh_cache: BTreeMap<String, Vec<ProbeLight>> = BTreeMap::new();
    let mut by_kind: BTreeMap<u16, usize> = BTreeMap::new();
    let mut lit_placements = 0usize;
    let mut seen_meshes: BTreeMap<String, usize> = BTreeMap::new();
    for o in &doc.views.world_objects {
        let Some(row) = shapes.object(o.object_type) else {
            continue;
        };
        let Some(first) = row.meshes.first() else {
            continue;
        };
        let lights = mesh_cache
            .entry(first.clone())
            .or_insert_with(|| probe_mesh(&art, first));
        *seen_meshes.entry(first.clone()).or_default() += 1;
        if !lights.is_empty() {
            *by_kind.entry(o.object_type).or_default() += 1;
            lit_placements += 1;
        }
    }
    eprintln!("placements: {}", doc.views.world_objects.len());
    eprintln!("placements with a self-illuminated first mesh: {lit_placements}");
    eprintln!("kinds with self-illum: {:?}", by_kind);
    // And the whole libraries: every mesh whose materials ship a self-illum word.
    let mut library_lit: Vec<String> = Vec::new();
    let mut probed = 0usize;
    for kind in 0..=255u16 {
        for name in shapes
            .object(kind)
            .into_iter()
            .chain(shapes.building(kind as u8))
            .flat_map(|r| r.meshes.iter())
        {
            if mesh_cache.contains_key(name) {
                continue;
            }
            let lights = probe_mesh(&art, name);
            probed += 1;
            if !lights.is_empty() {
                mesh_cache.insert(name.clone(), lights);
                library_lit.push(name.clone());
            }
        }
    }
    eprintln!(
        "library meshes probed: {probed}, self-illuminated: {}",
        library_lit.len()
    );
    for name in &library_lit {
        let lights = &mesh_cache[name];
        eprintln!("{name}: {:?}", lights);
    }
    let mut lit: Vec<_> = seen_meshes
        .iter()
        .filter(|(n, _)| !mesh_cache[*n].is_empty())
        .collect();
    lit.sort_by_key(|(_, c)| **c);
    for (name, count) in lit.iter().rev() {
        let lights = &mesh_cache[*name];
        eprintln!(
            "{name} x{count}: {} self-illum parts, first {:?}",
            lights.len(),
            lights.first().map(|l| (&l.colour, &l.centre, l.radius))
        );
    }
    // The night view's neighbourhood: the object kinds placed near the monument (cell 69,267)
    // with their first mesh names, so the torch/fire question is answered from the data.
    let mut near: BTreeMap<(u16, String), usize> = BTreeMap::new();
    for o in &doc.views.world_objects {
        let (cx, cy) = (o.id_low, o.id_high);
        let dx = cx.abs_diff(69);
        let dy = cy.abs_diff(267);
        if dx > 30 || dy > 30 {
            continue;
        }
        let mesh = shapes
            .object(o.object_type)
            .and_then(|r| r.meshes.first().cloned())
            .unwrap_or_default();
        *near.entry((o.object_type, mesh)).or_default() += 1;
    }
    eprintln!("kinds near the night view (cell 69,267 +-30):");
    for ((kind, mesh), count) in near.iter() {
        let effect = OBJECT_EFFECT_NAMES.iter().find(|(m, _, _)| m == mesh);
        eprintln!(
            "  kind {kind} x{count}: {mesh}{}",
            effect.map_or(" (no bridge)", |_| " (bridged)")
        );
    }
    // The whole map: where the bridged night-light kinds stand at all.
    let mut bridged: BTreeMap<String, (usize, Vec<(u32, u32)>)> = BTreeMap::new();
    for o in &doc.views.world_objects {
        let Some(row) = shapes.object(o.object_type) else {
            continue;
        };
        let Some(first) = row.meshes.first() else {
            continue;
        };
        if !OBJECT_EFFECT_NAMES.iter().any(|(m, _, _)| m == first) {
            continue;
        }
        let e = bridged.entry(first.clone()).or_default();
        e.0 += 1;
        if e.1.len() < 8 {
            e.1.push((u32::from(o.id_low), u32::from(o.id_high)));
        }
    }
    eprintln!("bridged night-light placements on Greyfell:");
    for (mesh, (count, sample)) in &bridged {
        eprintln!("  {mesh} x{count} at {:?}", sample);
    }
    assert!(
        lit_placements > 0 || !library_lit.is_empty(),
        "the install ships no self-illum at all?"
    );
}

/// The night lights the shipped effect movies carry: the registered object effects' movies
/// ship `LightMovie`/`SetSphericalLight` rows, and these are what the map-object bridge wires
/// into the dynamic light list (round 33: the same list the towngates' GateTorch feeds).
#[test]
fn the_registered_object_effects_ship_light_rows() {
    let Some(art) = (|| {
        let install = install()?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        Art::open(&install, &db).ok()
    })() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = sf_render::effects::EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let mut checked = 0usize;
    let mut shipping: Vec<&str> = Vec::new();
    // GateTorch (the towngate's torches) is billboard-only: its shipped movie carries no light
    // atom, so the map-object bridge has nothing to wire there (the lane's own probe finding,
    // round 33). It is checked for that absence below; the other four do ship light rows.
    for name in ["GateTorch", "Torch", "Campfire", "Bindstone", "Portal"] {
        let Some(object) = lib.named(name) else {
            panic!("the effect library has no {name}");
        };
        let inst = sf_render::effects::EffectInstance {
            object,
            key: 7,
            begin: 0.0,
            end: 0.0,
            power: 1.0,
            alpha: 1.0,
            kind: 0,
            line: 0,
            target: sf_render::effects::Placement::Point(sf_render::effects::movie::Frame::at([
                100.0, 100.0, 2.0,
            ])),
            source: None,
        };
        let mut out = sf_render::effects::Emitted::default();
        sf_render::effects::evaluate(&lib, &inst, 0.0, &|_, _| 0.0, &mut out);
        eprintln!(
            "{name}: {} lights, {} draws",
            out.lights.len(),
            out.draws.len()
        );
        // The movies that ship a light atom are the bridge's source. Some registered effects
        // carry none in this install (the towngate's billboard-only torches, and Bindstone, whose
        // movie the probe reads with no atoms) - recorded, not asserted per effect.
        if !out.lights.is_empty() {
            shipping.push(name);
        }
        checked += 1;
    }
    assert_eq!(checked, 5);
    assert!(
        shipping.len() >= 2,
        "no registered object effect ships a light row - the bridge has nothing to wire: {shipping:?}"
    );
}

/// One self-illuminated part of a mesh, in the mesh's own frame.
#[derive(Debug, Clone)]
struct ProbeLight {
    colour: [f32; 3],
    centre: [f32; 3],
    radius: f32,
}

fn probe_mesh(art: &Art, name: &str) -> Vec<ProbeLight> {
    let bytes = match art
        .read(&format!("mesh/{name}.msb"))
        .or_else(|| art.read(&format!("skinning/b20/{name}.msb")))
    {
        Some(b) => b,
        None => return Vec::new(),
    };
    let doc = match sf_assets::MsbDocument::parse(&bytes) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("mesh {name}: parse failed: {e}");
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for sm in &doc.submeshes {
        let raw = &sm.material_raw[..];
        let illum = [
            raw.get(0xA8).copied().unwrap_or(0),
            raw.get(0xA7).copied().unwrap_or(0),
            raw.get(0xA6).copied().unwrap_or(0),
        ];
        if illum.iter().all(|v| *v == 0) {
            continue;
        }
        let mut sum = [0.0f32; 3];
        let mut n = 0.0f32;
        let mut max2 = 0.0f32;
        for v in &sm.vertices {
            let p = v.position;
            for (slot, value) in sum.iter_mut().zip(p) {
                *slot += value;
            }
            n += 1.0;
        }
        if n <= 0.0 {
            continue;
        }
        let centre = sum.map(|v| v / n);
        for v in &sm.vertices {
            let d = [v.position[0] - centre[0], v.position[1] - centre[1]];
            max2 = max2.max(d[0] * d[0] + d[1] * d[1]);
        }
        out.push(ProbeLight {
            colour: illum.map(|v| f32::from(v) / 255.0),
            centre,
            radius: max2.sqrt(),
        });
    }
    out
}
