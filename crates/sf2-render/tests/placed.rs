// SPDX-License-Identifier: GPL-3.0-or-later
//! The placed things over the retail corpus (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-PLACED`,
//! `SF2-RENDER-MODELLIST`, `SF2-RENDER-ROTATION`): every record of the 112 Gold maps is drawn with
//! its own meshes or counted with a reason, every drawn thing's origin rests where the record says
//! over the ground, the database's model paths with their anomalies all come to a class, every
//! upgrade removes parts its building has, and wall and fence pieces meet end to end under the
//! engine's rotation and under none of the rival readings.
//! Without `SPELLFORCE2_INSTALL` it reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use sf2_data::tables::ObjectRecord;
use sf2_data::LayerStack;
use sf2_game::{Product, World};
use sf2_pak::{Mount, ProductMount};
use sf2_render::objects::{add_objects, row, Added, ObjectLibrary, PlacedStats, Skip, Visual};
use sf2_render::placed::{orientation, placements, Catalog, PlacedClass, Placement, Resolution};
use sf2_render::team::Palette;
use sf2_render::{MapArt, CELL_SIZE};
use sf_render::{Scene, Vec3};

fn stack(install: &Path) -> LayerStack {
    let mount = ProductMount::open(Product::Gold, install).unwrap();
    LayerStack::from_mount(&mount).unwrap()
}

fn catalog<'a>(stack: &'a LayerStack, mount: &'a Mount) -> Catalog<'a> {
    Catalog::new(stack, |path| mount.read(path).ok())
}

/// The lowest `y` of a thing's meshes in world space.
fn bottom(scene: &Scene, added: &Added) -> f32 {
    added
        .nodes
        .clone()
        .flat_map(|n| {
            let node = &scene.nodes[n];
            scene.mesh(node.mesh).unwrap().vertices.iter().map(|v| {
                node.transform
                    .transform_point(Vec3::from_array(v.position))
                    .y
            })
        })
        .fold(f32::MAX, f32::min)
}

#[derive(Default)]
struct Rest {
    origins: usize,
    resting: usize,
    bottoms: usize,
    on_ground: usize,
    buildings: usize,
    buildings_resting: usize,
}

impl Rest {
    /// Check every drawn record against the world's ground under it.
    fn check(
        &mut self,
        scene: &Scene,
        world: &World,
        placed: &[Placement],
        results: &[Result<Added, Skip>],
        size: (u32, u32),
    ) {
        let terrain = world.terrain().unwrap();
        for (thing, added) in placed.iter().zip(results) {
            let Ok(added) = added else { continue };
            for n in added.nodes.clone() {
                let at = scene.nodes[n].transform.0[3];
                assert_eq!(
                    [at[0], at[1], at[2]],
                    thing.position,
                    "a node stands where the record says"
                );
            }
            let [x, y, z] = thing.position;
            let on_map = x >= 0.0
                && z >= 0.0
                && x < (size.0 - 1) as f32 * CELL_SIZE
                && z < (size.1 - 1) as f32 * CELL_SIZE;
            let Some(ground) = terrain.height_at(x, z).filter(|_| on_map) else {
                continue;
            };
            match thing.offset {
                Some(offset) => {
                    self.origins += 1;
                    // The engine keeps `y` at 0 when ground plus offset is not above it.
                    self.resting += usize::from(((ground + offset).max(0.0) - y).abs() <= 0.01);
                    if offset == 0.0 && thing.rotation[0] == 0.0 && thing.rotation[2] == 0.0 {
                        self.bottoms += 1;
                        self.on_ground += usize::from(bottom(scene, added) <= ground + 0.5);
                    }
                }
                None => {
                    self.buildings += 1;
                    self.buildings_resting += usize::from((ground - y).abs() <= 0.01);
                }
            }
        }
    }
}

#[derive(Default)]
struct Cost {
    nodes: (usize, String),
    draws: (usize, String),
    triangles: (u64, String),
    texture_bytes: (usize, String),
}

impl Cost {
    fn take(&mut self, key: &str, stats: &PlacedStats, texture_bytes: usize) {
        if stats.nodes > self.nodes.0 {
            self.nodes = (stats.nodes, key.to_string());
        }
        if stats.draw_calls > self.draws.0 {
            self.draws = (stats.draw_calls, key.to_string());
        }
        if stats.triangles > self.triangles.0 {
            self.triangles = (stats.triangles, key.to_string());
        }
        if texture_bytes > self.texture_bytes.0 {
            self.texture_bytes = (texture_bytes, key.to_string());
        }
    }
}

/// The bytes of the textures the nodes from `first` on draw with.
fn texture_bytes(scene: &Scene, first: usize) -> usize {
    let used: BTreeSet<usize> = scene.nodes[first..]
        .iter()
        .flat_map(|n| scene.meshes[n.mesh].submeshes.iter())
        .filter_map(|s| scene.materials[s.material].texture)
        .collect();
    used.iter().map(|t| scene.textures[*t].bytes()).sum()
}

#[test]
fn every_placed_thing_of_the_gold_maps_is_drawn_or_counted() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    let stack = stack(&install);
    let catalog = catalog(&stack, &mount);
    let mut library = ObjectLibrary::new(common::team_colours(&mount), Palette::Rpg);
    let keys = common::map_keys(&mount);
    assert_eq!(keys.len(), 112);

    // One scene for all maps, so each model is read once; the maps' grounds are not kept.
    let mut scene = Scene::empty();
    let mut records = [0usize; 3];
    let mut drawn = [0usize; 3];
    let mut boxed = [0usize; 3];
    let mut skipped: [BTreeMap<Skip, usize>; 3] = Default::default();
    let mut left = BTreeMap::new();
    let mut rest = Rest::default();
    let mut cost = Cost::default();
    for key in &keys {
        let map = sf2_map::Map::parse(&mount.read(key).unwrap()).unwrap();
        let art = MapArt::from_map(&map).unwrap();
        let world = World::load_bare(&map, Product::Gold).unwrap();
        let placed = placements(&map).unwrap_or_else(|e| panic!("{key}: {e}"));
        let first = scene.nodes.len();
        let (stats, results) = add_objects(
            &mut scene,
            &placed,
            &|_| Visual::default(),
            &mut library,
            &catalog,
        );
        assert_eq!(results.len(), placed.len());
        for (i, class) in PlacedClass::ALL.into_iter().enumerate() {
            let tally = stats.tally(class);
            assert_eq!(
                tally.records,
                tally.drawn + tally.boxed + tally.skipped.values().sum::<usize>(),
                "{key}"
            );
            records[i] += tally.records;
            drawn[i] += tally.drawn;
            boxed[i] += tally.boxed;
            for (why, n) in &tally.skipped {
                *skipped[i].entry(*why).or_default() += n;
            }
        }
        for (why, n) in &stats.left {
            *left.entry(*why).or_insert(0) += n;
        }
        cost.take(key, &stats, texture_bytes(&scene, first));
        rest.check(
            &scene,
            &world,
            &placed,
            &results,
            (u32::from(art.ground.width()), u32::from(art.ground.depth())),
        );
    }
    for (i, class) in PlacedClass::ALL.into_iter().enumerate() {
        eprintln!(
            "{class:?}: {} records, {} drawn, {} boxed, not drawn {:?}",
            records[i], drawn[i], boxed[i], skipped[i]
        );
        assert!(!skipped[i].contains_key(&Skip::NoRecord), "{class:?}");
        assert!(!skipped[i].contains_key(&Skip::Missing), "{class:?}");
        assert!(!skipped[i].contains_key(&Skip::NoMesh), "{class:?}");
        assert!(!skipped[i].contains_key(&Skip::NotFinite), "{class:?}");
    }
    eprintln!("parts left out: {left:?}");
    eprintln!(
        "{} meshes, {} textures, {} bytes of textures, {} materials without a texture",
        scene.meshes.len(),
        scene.textures.len(),
        library.texture_bytes(),
        library.missing_textures()
    );
    for note in library.notes() {
        eprintln!("  {note}");
    }
    eprintln!(
        "busiest map: nodes {:?}, draw calls {:?}, triangles {:?}, texture bytes {:?}",
        cost.nodes, cost.draws, cost.triangles, cost.texture_bytes
    );
    eprintln!(
        "origins resting on ground + offset: {}/{}; mesh bottoms at or below the ground + 0.5 \
         (offset 0, upright): {}/{}; buildings at the ground: {}/{}",
        rest.resting,
        rest.origins,
        rest.on_ground,
        rest.bottoms,
        rest.buildings_resting,
        rest.buildings
    );
    assert_eq!(records, [245_076, 61_866, 2_174]);
    let total_boxed: usize = boxed.iter().sum();
    assert!(
        total_boxed * 1000 < records.iter().sum::<usize>(),
        "{boxed:?}"
    );
    assert!(drawn[0] > 150_000 && drawn[2] > 1_800, "{drawn:?}");
    assert!(rest.resting as f64 / rest.origins as f64 > 0.999);
    assert!(rest.on_ground as f64 / rest.bottoms as f64 > 0.9);
    assert!(rest.buildings_resting as f64 / rest.buildings as f64 > 0.95);
}

/// Every model path of the four database tables comes to a class, in each product's layer stack;
/// the shipped anomalies are counted.
#[test]
fn every_database_model_path_resolves_to_a_class() {
    for (variable, product) in [
        ("SPELLFORCE2_INSTALL", Product::Gold),
        ("SPELLFORCE2_FID", Product::FaithInDestiny),
        ("SPELLFORCE2_DOTP", Product::DemonsOfThePast),
    ] {
        let Some(install) = std::env::var_os(variable)
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            eprintln!("skipped: set {variable}");
            continue;
        };
        census(product, &install);
    }
}

fn census(product: Product, install: &Path) {
    let files = ProductMount::open(product, install).unwrap();
    let stack = LayerStack::from_mount(&files).unwrap();
    upgrades_remove_their_own_parts(product, &stack);
    let mut catalog = Catalog::new(&stack, |path| files.read(path).ok());

    let mut seen: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let mut slots: BTreeMap<(u8, bool), usize> = BTreeMap::new();
    let (mut capital, mut backslash, mut authoring, mut test_xml) = (0, 0, 0, 0);
    let mut unread = Vec::new();
    for (name, class, rts) in [
        ("9014", PlacedClass::Object, false),
        ("9015", PlacedClass::Resource, false),
        ("9007", PlacedClass::Building, false),
        ("9008", PlacedClass::Building, true),
    ] {
        for id in 0..=10_000u32 {
            let Some(parts) = catalog.model_list(class, id, rts) else {
                continue;
            };
            for (slot, path) in parts {
                capital += usize::from(path.starts_with("AddOn"));
                backslash += usize::from(path.contains('\\'));
                authoring += usize::from(path.contains(':'));
                test_xml += usize::from(path == "test.xml");
                let found = catalog.resolve(&path);
                let kind = match found {
                    Resolution::Model(_) => "model",
                    Resolution::Tree => "tree",
                    Resolution::Effect => "effect",
                    Resolution::Authoring => "authoring",
                    Resolution::Missing => "missing",
                    Resolution::NoMesh => "no mesh",
                };
                *seen.entry((name, kind)).or_default() += 1;
                let drawn = matches!(slot, 1 | 3 | 13 | 19..=22 | 25);
                *slots.entry((slot, drawn)).or_default() += 1;
                if drawn && matches!(found, Resolution::Missing | Resolution::NoMesh) {
                    unread.push(format!("{name} {id} slot {slot}: {path} ({kind})"));
                }
            }
        }
    }
    eprintln!("{product:?} paths: {seen:?}");
    eprintln!("{product:?} parts by (slot, drawn): {slots:?}");
    eprintln!(
        "{product:?} anomalies: AddOn capital {capital}, backslash {backslash}, authoring \
         {authoring}, test.xml {test_xml}; drawn-slot paths without a mesh ({}): {unread:#?}",
        unread.len()
    );
    // Demons of the Past re-lists the two rows with the authoring paths repaired.
    let expected = if product == Product::DemonsOfThePast {
        0
    } else {
        2
    };
    assert_eq!(authoring, expected, "{product:?}");
    assert_eq!(test_xml, 1, "{product:?}");
    assert!(capital > 0, "{product:?}: the addon rows spell AddOn1");
    let models: usize = seen
        .iter()
        .filter(|((_, kind), _)| *kind == "model")
        .map(|(_, n)| n)
        .sum();
    assert!(
        unread.len() * 20 < models,
        "{product:?}: {} unread",
        unread.len()
    );
}
/// `SF2-RENDER-MODELLIST`: the second list of an upgrade names parts of its building by their
/// entry ids (the base list's, or one an earlier upgrade added).
fn upgrades_remove_their_own_parts(product: Product, stack: &LayerStack) {
    let (mut upgrades, mut removed, mut foreign) = (0, 0, Vec::new());
    for id in 0..=10_000u32 {
        let Some(found) = row(stack, PlacedClass::Building, id, true) else {
            continue;
        };
        let own: BTreeSet<u32> = found
            .list
            .iter()
            .chain(found.upgrades.iter().flat_map(|u| &u.add))
            .map(|e| e.entry)
            .collect();
        for upgrade in &found.upgrades {
            upgrades += 1;
            removed += upgrade.remove.len();
            foreign.extend(
                upgrade
                    .remove
                    .iter()
                    .filter(|e| !own.contains(e))
                    .map(|e| (id, upgrade.id, *e)),
            );
        }
    }
    eprintln!("{product:?}: {upgrades} upgrades remove {removed} parts, foreign {foreign:?}");
    assert!(removed > 20, "{product:?}");
    assert!(foreign.len() * 20 <= removed, "{product:?}: {foreign:?}");
}

/// A model's bounds, minimum then maximum.
type Extent = ([f32; 3], [f32; 3]);

/// The ends of walls by 4-unit grid cell, each with its wall's index.
type EndGrid = HashMap<(i32, i32), Vec<(usize, [f32; 2])>>;

/// The wall and fence kinds of the object table: long, thin slot-1 models.
fn walls(
    catalog: &mut Catalog<'_>,
    stack: &LayerStack,
    cache: &mut HashMap<u32, Option<Extent>>,
    kind: u32,
) -> Option<Extent> {
    *cache.entry(kind).or_insert_with(|| {
        let record = ObjectRecord::of(stack.get(9014, kind)?.record)?;
        let sub = record.subcategory()?.to_ascii_lowercase();
        let name = record.name()?.to_ascii_lowercase();
        let named = |s: &str| {
            ["fence", "palisade", "stockade"]
                .iter()
                .any(|k| s.contains(k))
        };
        if !(sub.contains("wall") || named(&sub) || named(&name)) {
            return None;
        }
        let path = record.parts().into_iter().find(|p| p.slot == 1)?.path;
        let Resolution::Model(aabb) = catalog.resolve(&path) else {
            return None;
        };
        let (x, z) = (aabb.max[0] - aabb.min[0], aabb.max[2] - aabb.min[2]);
        (x.max(z) >= 2.5 * x.min(z)).then_some((aabb.min, aabb.max))
    })
}

/// One reading of the record's floats: the rotation and the scale it uses.
type Reading = fn([f32; 3], f32) -> ([f32; 3], f32);

/// The readings the wall test tells apart; the first is the crate's rule.
const READINGS: [(&str, Reading); 6] = [
    ("engine", |r, s| (r, s)),
    ("yaw negated", |r, s| ([r[0], -r[1], r[2]], s)),
    ("yaw + quarter", |r, s| {
        ([r[0], r[1] + std::f32::consts::FRAC_PI_2, r[2]], s)
    }),
    ("rotation ignored", |_, s| ([0.0; 3], s)),
    ("yaw in degrees", |r, s| {
        ([r[0], r[1].to_radians(), r[2]], s)
    }),
    ("scale ignored", |r, _| (r, 1.0)),
];

#[derive(Default, Clone, Copy)]
struct Share {
    ends: usize,
    met: usize,
}

impl Share {
    fn add(&mut self, met: bool) {
        self.ends += 1;
        self.met += usize::from(met);
    }

    fn share(self) -> f64 {
        self.met as f64 / self.ends.max(1) as f64
    }
}

/// The rotation proof: the two ends of a wall's long axis meet another wall's end (within 0.4
/// world units) under the engine's reading, and not under the rivals. Walls turned by a diagonal
/// yaw separate the sign; walls scaled well off 1 separate the scale.
#[test]
fn wall_pieces_meet_end_to_end_under_the_engines_rotation_only() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    let stack = stack(&install);
    let mut catalog = catalog(&stack, &mount);
    let mut kinds = HashMap::new();
    let mut all = [Share::default(); 6];
    let mut diagonal = [Share::default(); 6];
    let mut scaled = [Share::default(); 6];
    for key in common::map_keys(&mount) {
        let map = sf2_map::Map::parse(&mount.read(&key).unwrap()).unwrap();
        let found: Vec<(Placement, Extent)> = placements(&map)
            .unwrap()
            .into_iter()
            .filter(|p| p.class == PlacedClass::Object)
            .filter_map(|p| walls(&mut catalog, &stack, &mut kinds, p.kind).map(|b| (p, b)))
            .collect();
        for (h, (_, reading)) in READINGS.iter().enumerate() {
            let ends: Vec<[[f32; 2]; 2]> = found
                .iter()
                .map(|(p, (min, max))| {
                    let (rotation, scale) = reading(p.rotation, p.scale);
                    let m = orientation(rotation);
                    let along_x = max[0] - min[0] >= max[2] - min[2];
                    let long = if along_x { 0 } else { 2 };
                    [min[long], max[long]].map(|v| {
                        let mut local = [(min[0] + max[0]) * 0.5, 0.0, (min[2] + max[2]) * 0.5];
                        local[long] = v;
                        [0, 2].map(|k| {
                            p.position[k] + scale * (local[0] * m[0][k] + local[2] * m[2][k])
                        })
                    })
                })
                .collect();
            let cell = |p: [f32; 2]| ((p[0] / 4.0) as i32, (p[1] / 4.0) as i32);
            let mut grid = EndGrid::new();
            for (i, two) in ends.iter().enumerate() {
                for end in two {
                    grid.entry(cell(*end)).or_default().push((i, *end));
                }
            }
            for (i, two) in ends.iter().enumerate() {
                let p = &found[i].0;
                for end in two {
                    let (gx, gz) = cell(*end);
                    let met = (gx - 1..=gx + 1)
                        .flat_map(|x| (gz - 1..=gz + 1).map(move |z| (x, z)))
                        .filter_map(|k| grid.get(&k))
                        .flatten()
                        .any(|(j, q)| *j != i && (q[0] - end[0]).hypot(q[1] - end[1]) < 0.4);
                    all[h].add(met);
                    if (2.0 * p.rotation[1]).sin().abs() > 0.3 {
                        diagonal[h].add(met);
                    }
                    if (p.scale - 1.0).abs() > 0.15 {
                        scaled[h].add(met);
                    }
                }
            }
        }
    }
    let wall_kinds = kinds.values().filter(|k| k.is_some()).count();
    for (h, (name, _)) in READINGS.iter().enumerate() {
        eprintln!(
            "{name}: all {}/{} = {:.3}; diagonal {}/{} = {:.3}; scaled {}/{} = {:.3}",
            all[h].met,
            all[h].ends,
            all[h].share(),
            diagonal[h].met,
            diagonal[h].ends,
            diagonal[h].share(),
            scaled[h].met,
            scaled[h].ends,
            scaled[h].share()
        );
    }
    eprintln!("{wall_kinds} wall and fence kinds");
    assert!(diagonal[0].ends > 10_000);
    assert!(diagonal[0].share() > 0.6, "{}", diagonal[0].share());
    for h in 1..5 {
        assert!(diagonal[h].share() < 0.2, "{}", READINGS[h].0);
        // Walls on the axes read the same under a negated yaw, so the whole set separates less.
        assert!(all[h].share() < all[0].share() - 0.3, "{}", READINGS[h].0);
    }
    assert!(scaled[0].ends > 200);
    assert!(scaled[5].share() < 0.5 * scaled[0].share(), "scale");
}
