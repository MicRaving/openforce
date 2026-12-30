// SPDX-License-Identifier: GPL-3.0-or-later
//! The viewport's placed entities: figures, start-point markers, the selection and the ghost.
//!
//! # What is drawn here
//!
//! The map's static part (ground, water, objects, buildings) is
//! [`crate::terrain::scene`]'s. This module adds what the place editor owns:
//!
//! * a **unit** as its dressed figure in the idle pose ([`super::art`]), standing on its cell,
//!   turned by the record's whole-degree angle, with a flat ring in its owner's colour;
//! * a **start point** as a marker column and a ring (it has no model of its own);
//! * the **selection**: one wide white ring, moved to the selected record;
//! * the **ghost** of the held type: a column and a ring at the cell under the cursor, plus the
//!   held type's word in the status line.
//!
//! # Why a model per type, not per entity
//!
//! A figure is posed once per unit type at yaw 0 and shared by every placement of that type; the
//! record's angle is the node's transform ([`sf_render::objects::object_transform`]'s own turn),
//! so rotating a unit in the editor moves a matrix and re-poses nothing.
//!
//! # Moving without a rebuild
//!
//! [`append`] builds the nodes at a scene build. [`sync`] then re-points the nodes of the records
//! that moved, the selection and the ghost ([`Handles`] keeps each node index), and hands the
//! renderer the new node transforms — a drag never rebuilds the scene or uploads a mesh. Adding
//! or deleting a record is a scene rebuild, which the shell's signature sees through
//! [`super::model::PlaceState::scene_signature`].

use sf_game::Cell;
use sf_render::math::{Mat4, Vec3};
use sf_render::objects::object_transform;
use sf_render::scene::{Blend, Material, Mesh, Node, NodeKind, Scene, SubMeshRange, Vertex};
use sf_render::std_camera::{CELL_SIZE, HEIGHT_UNIT};
use sf_render::Art;

use super::model::PlaceState;
use crate::terrain::map::OpenMap;

/// How far above the ground the rings float, in renderer units (ours: an editor marker must not
/// fight the ground's depth test on a slope).
pub const LIFT: f32 = 0.06;
/// A selection ring's radius, in cells (ours: wide enough to read around a figure).
pub const SELECT_RADIUS: f32 = 0.85;
/// A unit's owner ring radius, in cells (ours).
pub const UNIT_RING: f32 = 0.45;
/// The held type's ground ring radius, in cells (ours: wider than the selection ring, so it
/// shows around a figure already standing on the cell).
pub const GHOST_RING: f32 = 1.1;
/// A start point's ring radius, in cells (ours).
pub const START_RING: f32 = 0.7;
/// A marker column's height, in renderer units (ours: 1.2 cells).
pub const COLUMN_HEIGHT: f32 = 1.2 * CELL_SIZE;
/// A ring's segments (ours: round at the default camera).
const SEGMENTS: usize = 40;

/// What [`append`] added to the scene.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Placed units drawn.
    pub units: usize,
    /// Unit types whose model loaded.
    pub types: usize,
    /// Start points drawn.
    pub start_points: usize,
    /// Units whose type has no model in the install's art.
    pub without_art: usize,
    /// Nodes this module added.
    pub nodes: usize,
}

/// The node indices [`append`] created, so [`sync`] can move them without a rebuild.
#[derive(Clone, Debug, Default)]
pub struct Handles {
    /// Per unit record: `(record index, body node, owner-ring node)`.
    units: Vec<(usize, usize, usize)>,
    /// Per start-point record: `(record index, column node, ring node)`.
    starts: Vec<(usize, usize, usize)>,
    /// The selection's ring node.
    selection: Option<usize>,
    /// The ghost: its column node.
    ghost: Option<usize>,
    /// The ghost where the placement rule refuses the cell: a red column (EDITOR-PLACE-03).
    ghost_refused: Option<usize>,
    /// The ghost's ground rings, `(may stand, refused)`: wider than a body, so a figure standing
    /// on the hovered cell cannot hide the marker (the column alone stood inside it).
    ghost_rings: Option<(usize, usize)>,
    /// Rings for the other records of a multi-selection, the first [`GROUP_RINGS`] of them.
    group_rings: Vec<usize>,
    /// The merged-blocking hint's triangle pools (EDITOR-PLACE-06): two triangles per blocked
    /// cell so each follows one triangle of the terrain mesh. Amber is one piece, red two or more.
    blocking_amber: [Vec<usize>; 2],
    blocking_red: [Vec<usize>; 2],
    /// The last selection a silhouette was asked for.
    silhouette: Option<usize>,
    /// The shared meshes and materials of the scene build ([`Furniture`]).
    furniture: Option<Furniture>,
    /// The scene mesh of each unit type's figure (`None`: the type has no model), kept so a
    /// later placement of a known type adds a node and no mesh.
    type_meshes: std::collections::BTreeMap<u16, Option<usize>>,
    /// The structural edits the scene shows ([`PlaceState::epoch`]).
    epoch: u64,
    /// The world objects the scene shows, by cell: `(object type, angle)`.
    objects: std::collections::BTreeMap<Cell, (u16, u16)>,
    /// The scene meshes of each object type's drawable: `(body, decal)`, `None` when no art.
    drawables: std::collections::BTreeMap<u16, Option<(usize, Option<usize>)>>,
    /// What the starting buildings were drawn from ([`buildings_key`]).
    buildings_key: Option<u64>,
    /// Nodes hidden by a live refresh and never reused: the scene grows by this much until a
    /// full rebuild ([`MAX_RETIRED`]) takes them out.
    retired: usize,
}

/// How many records of a multi-selection get a ring of their own (ours: a box over a forest
/// selects hundreds; the rest are counted in the panels).
const GROUP_RINGS: usize = 64;

/// How many cells around the focus the blocking hint covers (ours: a kitbash is a few cells wide).
const BLOCKING_RADIUS: i32 = 12;
/// Every cell in the `(2 * radius + 1)²` window, for each triangle and colour. A dense field of
/// anchor blockers therefore cannot be silently truncated.
const BLOCKING_AMBER: usize = (BLOCKING_RADIUS as usize * 2 + 1).pow(2);
const BLOCKING_RED: usize = BLOCKING_AMBER;
/// How far above the ground the hint's triangles float, renderer units.
const BLOCKING_LIFT: f32 = 0.3;

/// How many hidden nodes a scene may carry before the next change builds the scene anew. A
/// retired node costs a transform and a draw-list entry, nothing on the GPU, so this is generous.
const MAX_RETIRED: usize = 20_000;

impl Handles {
    /// Whether a scene was built with these handles.
    pub fn is_built(&self) -> bool {
        self.selection.is_some()
    }

    /// A unit record's `(index, body node, ring node)`.
    pub fn unit_node(&self, index: usize) -> Option<(usize, usize, usize)> {
        self.units
            .iter()
            .find(|(record, _, _)| *record == index)
            .copied()
    }

    /// A start point's column node.
    pub fn start_node(&self, index: usize) -> Option<usize> {
        self.starts
            .iter()
            .find(|(record, _, _)| *record == index)
            .map(|(_, column, _)| *column)
    }
}

/// What [`sync`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Synced {
    /// Nodes whose transform moved.
    pub moved: usize,
    /// Whether the renderer's node transforms were handed over.
    pub uploaded: bool,
    /// Whether the silhouette (the selection's outline) changed.
    pub silhouette: bool,
}

/// The scene's fixed furniture: the ring material of each owner, the selection's and the ghost's.
#[derive(Clone, Debug)]
struct Materials {
    owners: Vec<usize>,
    selection: usize,
    ghost: usize,
    refused: usize,
    group: usize,
    start: usize,
}

/// The scene's shared marker meshes and materials, made once per scene build and reused by every
/// live refresh.
#[derive(Clone, Debug)]
struct Furniture {
    materials: Materials,
    unit_ring: usize,
    column: usize,
    start_ring: usize,
}

/// Append the placed entities to a freshly built scene.
///
/// `art` and the catalogue's database are needed for a unit's figure; without them the units are
/// drawn as their owner ring only and the report counts them in `without_art`.
pub fn append(
    scene: &mut Scene,
    state: &mut PlaceState,
    map: &OpenMap,
    heights: &[u16],
    side: u16,
    art: Option<&Art>,
) -> Stats {
    state.handles = Handles::default();
    let materials = add_materials(scene);
    let select_ring = add_ring(scene, materials.selection);
    let unit_ring = add_ring(
        scene,
        materials
            .owners
            .first()
            .copied()
            .unwrap_or(materials.selection),
    );
    let column = add_column(scene, materials.start);
    let ghost_column = add_column(scene, materials.ghost);
    // The selection and the ghost stand hidden until they are needed.
    state.handles.selection = Some(add_node(
        scene,
        select_ring,
        hidden(),
        NodeKind::Object,
        "place:selection",
    ));
    state.handles.ghost = Some(add_node(
        scene,
        ghost_column,
        hidden(),
        NodeKind::Object,
        "place:ghost",
    ));
    let refused_column = add_column(scene, materials.refused);
    state.handles.ghost_refused = Some(add_node(
        scene,
        refused_column,
        hidden(),
        NodeKind::Object,
        "place:ghost-refused",
    ));
    let ok_ring = add_ring(scene, materials.ghost);
    let refused_ring = add_ring(scene, materials.refused);
    state.handles.ghost_rings = Some((
        add_node(
            scene,
            ok_ring,
            hidden(),
            NodeKind::Object,
            "place:ghost-ring",
        ),
        add_node(
            scene,
            refused_ring,
            hidden(),
            NodeKind::Object,
            "place:ghost-ring-refused",
        ),
    ));
    let group_ring = add_ring(scene, materials.group);
    state.handles.group_rings = (0..GROUP_RINGS)
        .map(|i| {
            add_node(
                scene,
                group_ring,
                hidden(),
                NodeKind::Object,
                &format!("place:group-ring:{i}"),
            )
        })
        .collect();
    let amber = flat(scene, "place: blocking", [0.98, 0.68, 0.12, 0.5]);
    let red = flat(scene, "place: blocking merged", [0.92, 0.2, 0.15, 0.6]);
    let amber_triangles = [
        add_triangle(scene, amber, false),
        add_triangle(scene, amber, true),
    ];
    let red_triangles = [
        add_triangle(scene, red, false),
        add_triangle(scene, red, true),
    ];
    let pool = |scene: &mut Scene, triangle: usize, count: usize, name: &str| -> Vec<usize> {
        (0..count)
            .map(|i| {
                add_node(
                    scene,
                    triangle,
                    hidden(),
                    NodeKind::Object,
                    &format!("place:blocking-{name}:{i}"),
                )
            })
            .collect()
    };
    state.handles.blocking_amber =
        amber_triangles.map(|triangle| pool(scene, triangle, BLOCKING_AMBER, "one"));
    state.handles.blocking_red =
        red_triangles.map(|triangle| pool(scene, triangle, BLOCKING_RED, "merged"));
    let start_ring = add_ring(scene, materials.start);
    state.handles.furniture = Some(Furniture {
        materials,
        unit_ring,
        column,
        start_ring,
    });
    state.handles.epoch = state.epoch();
    state.handles.objects = shown_objects(map.document());

    let mut stats = add_records(scene, state, heights, side, art);
    // The handles' caches are the scene's own; the first sync uploads nothing.
    state.applied = scene.nodes.iter().map(|node| node.transform).collect();
    stats.nodes = stats
        .nodes
        .saturating_add(5 + GROUP_RINGS + 2 * BLOCKING_AMBER + 2 * BLOCKING_RED);
    stats
}

/// The world objects the document draws, by cell: `(object type, angle)`. A scattered foliage
/// instance is no object of the map and stays out.
fn shown_objects(doc: &sf_map::MapDocument) -> std::collections::BTreeMap<Cell, (u16, u16)> {
    sf_render::objects::map_placements(doc)
        .into_iter()
        .filter_map(|placement| match placement.kind {
            sf_render::objects::PlacedKind::Object(kind) if placement.adorn.is_none() => {
                Some((placement.cell, (kind, placement.angle)))
            }
            _ => None,
        })
        .collect()
}

/// What the starting buildings of a scene were drawn from: their records and the selected row.
pub fn buildings_key(
    records: &[crate::terrain::startbuildings::StartBuilding],
    selected: Option<usize>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    for b in records {
        (b.x, b.y, b.owner, b.building_type, b.angle).hash(&mut hash);
    }
    selected.hash(&mut hash);
    hash.finish()
}

/// Add the nodes of the unit and start-point records to the scene (and their handles): a figure
/// per unit with its owner ring, a column and a ring per start point. The shared meshes and
/// materials are [`Furniture`]'s; a unit type's figure mesh is made on first use and kept.
fn add_records(
    scene: &mut Scene,
    state: &mut PlaceState,
    heights: &[u16],
    side: u16,
    art: Option<&Art>,
) -> Stats {
    let mut stats = Stats::default();
    let Some(furniture) = state.handles.furniture.clone() else {
        return stats;
    };
    let (materials, unit_ring, column) =
        (&furniture.materials, furniture.unit_ring, furniture.column);
    // The records are copied first: the loop appends nodes to the scene and indices to the
    // handles, and neither may borrow the state's own lists.
    let units: Vec<(u16, u16, u16, u8)> = state
        .unit_records()
        .iter()
        // A unit with its own stats (an instance variant) wears its base type's look.
        .map(|r| (r.x, r.y, state.display_unit(r.unit), r.owner_clan))
        .collect();
    let angles: Vec<u16> = state.unit_records().iter().map(|r| r.word4).collect();
    let starts: Vec<(u16, u16)> = state
        .start_point_records()
        .iter()
        .map(|r| (r.word0, r.word2))
        .collect();
    for (index, (x, y, key, owner)) in units.iter().copied().enumerate() {
        let angle = angles.get(index).copied().unwrap_or(0);
        let mesh = match state.handles.type_meshes.get(&key) {
            Some(mesh) => *mesh,
            None => {
                let database = state.database.as_ref();
                let mesh = match (art, database) {
                    (Some(art), Some(database)) => {
                        state.figures.model(art, database, key).map(|model| {
                            let posed = super::art::posed(model);
                            append_figure(scene, model, posed)
                        })
                    }
                    _ => None,
                };
                state.handles.type_meshes.insert(key, mesh);
                mesh
            }
        };
        let transform = object_transform(Cell::new(x, y), ground(heights, side, x, y), angle);
        let body = match mesh {
            Some(mesh) => {
                stats.types = state
                    .handles
                    .type_meshes
                    .values()
                    .filter(|m| m.is_some())
                    .count();
                add_node(
                    scene,
                    mesh,
                    transform,
                    NodeKind::Figure,
                    &format!("place:unit:{index}"),
                )
            }
            None => {
                stats.without_art = stats.without_art.saturating_add(1);
                // No model: the ring alone stands for the unit.
                add_node(
                    scene,
                    unit_ring,
                    transform,
                    NodeKind::Object,
                    &format!("place:unit:{index}"),
                )
            }
        };
        let ring_mesh = owner_ring(scene, materials, owner);
        let ring = add_node(
            scene,
            ring_mesh,
            ring_transform(x, y, heights, side, UNIT_RING),
            NodeKind::Object,
            &format!("place:unit-ring:{index}"),
        );
        state.handles.units.push((index, body, ring));
        stats.units = stats.units.saturating_add(1);
        stats.nodes = stats.nodes.saturating_add(2);
    }

    for (index, (x, y)) in starts.iter().copied().enumerate() {
        let column_node = add_node(
            scene,
            column,
            object_transform(Cell::new(x, y), ground(heights, side, x, y), 0),
            NodeKind::Object,
            &format!("place:start:{index}"),
        );
        let ring = add_node(
            scene,
            furniture.start_ring,
            ring_transform(x, y, heights, side, START_RING),
            NodeKind::Object,
            &format!("place:start-ring:{index}"),
        );
        state.handles.starts.push((index, column_node, ring));
        stats.start_points = stats.start_points.saturating_add(1);
        stats.nodes = stats.nodes.saturating_add(2);
    }

    stats
}

/// Move the nodes of the records that changed, the selection and the ghost, and hand the renderer
/// the new transforms. Cheap: no mesh, material or texture is touched.
pub fn sync(
    scene: &mut Scene,
    renderer: &mut sf_render::GpuRenderer,
    state: &mut PlaceState,
    map: &OpenMap,
    heights: &[u16],
    side: u16,
) -> Synced {
    let mut report = Synced::default();
    if !state.handles.is_built() {
        return report;
    }
    let mut place = |state: &mut PlaceState, node: usize, transform: Mat4, report: &mut Synced| {
        if let Some(slot) = scene.nodes.get_mut(node) {
            if slot.transform != transform {
                slot.transform = transform;
                report.moved = report.moved.saturating_add(1);
            }
        }
        if let Some(slot) = state.applied.get_mut(node) {
            if *slot != transform {
                *slot = transform;
                report.uploaded = true;
            }
        }
    };

    let units = state.unit_records().to_vec();
    for (index, body, ring) in state.handles.units.clone() {
        let Some(record) = units.get(index) else {
            continue;
        };
        let transform = object_transform(
            Cell::new(record.x, record.y),
            ground(heights, side, record.x, record.y),
            record.word4,
        );
        place(state, body, transform, &mut report);
        place(
            state,
            ring,
            ring_transform(record.x, record.y, heights, side, UNIT_RING),
            &mut report,
        );
    }
    let starts = state.start_point_records().to_vec();
    for (index, column, ring) in state.handles.starts.clone() {
        let Some(record) = starts.get(index) else {
            continue;
        };
        let (x, y) = (record.word0, record.word2);
        place(
            state,
            column,
            object_transform(Cell::new(x, y), ground(heights, side, x, y), 0),
            &mut report,
        );
        place(
            state,
            ring,
            ring_transform(x, y, heights, side, START_RING),
            &mut report,
        );
    }

    // The selection ring, and the silhouette of the selected record's body.
    let selection = state.selection;
    let ring_at = state
        .cell_of(map, selection)
        .map(|(x, y)| ring_transform(x, y, heights, side, SELECT_RADIUS))
        .unwrap_or_else(hidden);
    if let Some(node) = state.handles.selection {
        place(state, node, ring_at, &mut report);
    }
    let silhouette = state.silhouette_node();
    if state.handles.silhouette != silhouette {
        renderer.set_silhouette_nodes(&silhouette.map(|node| [(node, 0)]).unwrap_or_default());
        state.handles.silhouette = silhouette;
        report.silhouette = true;
    }

    // The other records of a multi-selection: one ring each.
    let group: Vec<Mat4> = state
        .group
        .iter()
        .filter_map(|record| state.cell_of(map, *record))
        .map(|(x, y)| ring_transform(x, y, heights, side, SELECT_RADIUS))
        .collect();
    for (i, node) in state.handles.group_rings.clone().into_iter().enumerate() {
        let at = group.get(i).copied().unwrap_or_else(hidden);
        place(state, node, at, &mut report);
    }

    // The ghost of the held type under the cursor: green where it may stand, red where the
    // placement rule refuses the cell.
    let refused = state.verdict.is_invalid();
    let ghost_at = match (state.held.as_ref(), state.hover) {
        (Some(_), Some((x, y))) if x < side && y < side => {
            object_transform(Cell::new(x, y), ground(heights, side, x, y), 0)
        }
        _ => hidden(),
    };
    let (green, red) = if refused {
        (hidden(), ghost_at)
    } else {
        (ghost_at, hidden())
    };
    if let Some(node) = state.handles.ghost {
        place(state, node, green, &mut report);
    }
    if let Some(node) = state.handles.ghost_refused {
        place(state, node, red, &mut report);
    }
    // The ground ring under the ghost, in the verdict's colour.
    let ring_at = match (state.held.as_ref(), state.hover) {
        (Some(_), Some((x, y))) if x < side && y < side => {
            ring_transform(x, y, heights, side, GHOST_RING)
        }
        _ => hidden(),
    };
    if let Some((ok, no)) = state.handles.ghost_rings {
        let (ok_at, no_at) = if refused {
            (hidden(), ring_at)
        } else {
            (ring_at, hidden())
        };
        place(state, ok, ok_at, &mut report);
        place(state, no, no_at, &mut report);
    }

    // The merged blocking footprint around the selection (else the cursor): two triangles per
    // blocked cell, each laid exactly on one triangle of the terrain mesh (EDITOR-PLACE-06).
    let (mut one, mut merged) = (Vec::new(), Vec::new());
    if state.show_blocking {
        let focus = state.cell_of(map, state.selection).or(state.hover);
        if let Some(focus) = focus {
            let min = (
                i32::from(focus.0) - BLOCKING_RADIUS,
                i32::from(focus.1) - BLOCKING_RADIUS,
            );
            let max = (min.0 + 2 * BLOCKING_RADIUS, min.1 + 2 * BLOCKING_RADIUS);
            if let Some(cells) = state.blocking_near(map, focus, BLOCKING_RADIUS).cloned() {
                for ((x, y), count) in cells {
                    if x < min.0 || x > max.0 || y < min.1 || y > max.1 {
                        continue;
                    }
                    let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                        continue;
                    };
                    if x.saturating_add(1) >= side || y.saturating_add(1) >= side {
                        continue;
                    }
                    if count > 1 {
                        merged.push((x, y));
                    } else {
                        one.push((x, y));
                    }
                }
            }
        }
    }
    for (pools, wanted) in [
        (state.handles.blocking_amber.clone(), one),
        (state.handles.blocking_red.clone(), merged),
    ] {
        let mut triangles: [Vec<Mat4>; 2] = [Vec::new(), Vec::new()];
        for (x, y) in wanted {
            let [a, b] = cell_triangles(x, y, heights, side);
            triangles[0].push(a);
            triangles[1].push(b);
        }
        for (pool, wanted) in pools.into_iter().zip(triangles) {
            for (i, node) in pool.into_iter().enumerate() {
                let at = wanted.get(i).copied().unwrap_or_else(hidden);
                place(state, node, at, &mut report);
            }
        }
    }

    if report.uploaded {
        let transforms: Vec<Mat4> = scene.nodes.iter().map(|node| node.transform).collect();
        renderer.set_node_transforms(&transforms);
    }
    report
}

/// The two transforms that lay the hint's local triangles on cell `(x, y)`'s own terrain
/// triangles. The terrain alternates its diagonal by `(x + y) % 2`; the odd case rotates the local
/// square 90 degrees so the same two triangle meshes follow that diagonal too.
fn cell_triangles(x: u16, y: u16, heights: &[u16], side: u16) -> [Mat4; 2] {
    let corner = |dx: u16, dy: u16| {
        let (x, y) = (x + dx, y + dy);
        let raw = heights
            .get(usize::from(y) * usize::from(side) + usize::from(x))
            .copied()
            .unwrap_or(0);
        Vec3::new(
            f32::from(x) * CELL_SIZE,
            crate::terrain::scene::drawn_height(raw) + BLOCKING_LIFT,
            f32::from(y) * CELL_SIZE,
        )
    };
    let (h00, h10, h01, h11) = (corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1));
    let first = [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0)];
    let second = [(0.0f32, 0.0f32), (0.0, 1.0), (1.0, 1.0)];
    if (x + y).is_multiple_of(2) {
        [
            triangle_transform(first, [h00, h10, h11]),
            triangle_transform(second, [h00, h01, h11]),
        ]
    } else {
        // The 90-degree turn maps local (u,v) to world (1-v,u).
        [
            triangle_transform(first, [h10, h11, h01]),
            triangle_transform(second, [h10, h00, h01]),
        ]
    }
}

/// The affine transform from a local triangle in the x/z plane to three world corners.
fn triangle_transform(local: [(f32, f32); 3], world: [Vec3; 3]) -> Mat4 {
    let [p0, p1, p2] = local;
    let [q0, q1, q2] = world;
    let (ux, uy) = (p1.0 - p0.0, p1.1 - p0.1);
    let (vx, vy) = (p2.0 - p0.0, p2.1 - p0.1);
    let det = ux * vy - vx * uy;
    let (e1, e2) = (q1 - q0, q2 - q0);
    let ex = Vec3::new(
        (e1.x * vy - e2.x * uy) / det,
        (e1.y * vy - e2.y * uy) / det,
        (e1.z * vy - e2.z * uy) / det,
    );
    let ez = Vec3::new(
        (ux * e2.x - vx * e1.x) / det,
        (ux * e2.y - vx * e1.y) / det,
        (ux * e2.z - vx * e1.z) / det,
    );
    Mat4([
        [ex.x, ex.y, ex.z, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [ez.x, ez.y, ez.z, 0.0],
        [q0.x, q0.y, q0.z, 1.0],
    ])
}

/// One upward-facing unit triangle. `second` chooses the other half of the square; together they
/// cover the cell exactly, with no overlapping interior.
fn add_triangle(scene: &mut Scene, material: usize, second: bool) -> usize {
    let points = if second {
        [(0.0f32, 0.0f32), (0.0, 1.0), (1.0, 1.0)]
    } else {
        [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0)]
    };
    let vertices = points
        .iter()
        .map(|&(x, z)| Vertex {
            position: [x, 0.0, z],
            normal: [0.0, 1.0, 0.0],
            uv: [x, z],
        })
        .collect();
    let indices = if second { vec![0, 1, 2] } else { vec![0, 2, 1] };
    scene.meshes.push(
        Mesh {
            name: if second {
                "place: blocking triangle b".to_string()
            } else {
                "place: blocking triangle a".to_string()
            },
            vertices,
            indices,
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 3,
                material,
            }],
            skin: None,
        }
        .into(),
    );
    scene.meshes.len() - 1
}

/// What a live refresh did.
#[derive(Clone, Debug, PartialEq)]
pub enum Refresh {
    /// The scene already shows the records; nothing was done.
    Current,
    /// The scene was changed in place.
    Updated(RefreshReport),
    /// The scene cannot take the change in place: the caller builds it anew.
    Rebuild,
}

/// What a live refresh changed, and how long each step took (milliseconds).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RefreshReport {
    /// Unit and start-point nodes hidden and added again.
    pub records: usize,
    /// World-object nodes hidden or added.
    pub objects: usize,
    /// Whether the starting buildings were drawn again.
    pub buildings: bool,
    /// Time to change the records' and the objects' nodes.
    pub nodes_ms: f64,
    /// Time to draw the starting buildings again.
    pub buildings_ms: f64,
    /// Time the renderer took to upload what was added.
    pub upload_ms: f64,
}

/// What a live refresh reads besides the scene and the place state.
pub struct RefreshInputs<'a> {
    /// The open map (its document holds the objects the static scene draws).
    pub map: &'a OpenMap,
    /// The map's heights.
    pub heights: &'a [u16],
    /// The install's art, `None` when no install is open.
    pub art: Option<&'a Art>,
    /// The install the starting buildings' models come from.
    pub install: Option<&'a std::path::Path>,
    /// The project's mod folder: its own `sql_object.lua` rows go over the library's
    /// ([`map_library`]).
    pub mod_dir: Option<&'a std::path::Path>,
    /// The starting-building row selected in the panel.
    pub selected_building: Option<usize>,
}

/// The object library the map tab draws its objects from: the install's two scripts with the
/// project mod's own `script/sql_object.lua` rows over them — the project folder is the mod,
/// and the game mounts it over the base, so its row wins (`docs/MODS.md` 3a). The editor's map
/// draws what the game draws: an overwritten library row shows here as it shows in the game
/// (the monument repair's bug, FACTION-01-6), and after the repair wrote the mod's file the
/// library is read again and the map draws the repaired rows.
pub fn map_library(
    art: &Art,
    mod_dir: Option<&std::path::Path>,
) -> sf_render::objects::ObjectLibrary {
    let mut library = sf_render::objects::ObjectLibrary::load(art);
    if let Some(rows) = mod_dir.and_then(mod_object_rows) {
        library.mount_object_rows(rows);
    }
    library
}

/// The mod's own `script/sql_object.lua` rows as `(kind, meshes)`, read with the editor's own
/// Lua reader (the file is source text; a file that is absent or does not read contributes
/// nothing — the shipped rows show, and the project check names the file's fault).
fn mod_object_rows(mod_dir: &std::path::Path) -> Option<Vec<(u16, Vec<String>)>> {
    let path = mod_dir.join(crate::luadata::sources::SQL_OBJECT);
    let bytes = crate::staged::read(&path)?;
    if bytes.first() == Some(&0x1b) {
        return None;
    }
    let table = crate::luadata::value::read(&path.to_string_lossy(), &bytes).ok()?;
    Some(
        table
            .indexed()
            .into_iter()
            .filter_map(|(key, value)| {
                let kind = u16::try_from(key).ok()?;
                let row = value.as_table()?;
                Some((kind, crate::luadata::value::row_meshes(row)))
            })
            .collect(),
    )
}

/// Bring the built scene up to date with the placement records **without building it again**.
///
/// A place, delete, duplicate or undo used to change the scene's signature and so build the
/// whole scene and the renderer anew — seconds on a big map. What a placement changes is small:
///
/// * the unit and start-point nodes (this module's own): the old ones are hidden and the records'
///   nodes added again, sharing every unit type's figure mesh;
/// * the world objects (the static scene's, drawn from the document): the nodes of the cells that
///   changed are hidden and the new objects added from their drawable
///   ([`sf_render::objects::drawable_of`], built once per type);
/// * the starting buildings: their nodes are hidden and drawn again from the building art kept
///   by the viewport.
///
/// [`sf_render::GpuRenderer::extend`] then uploads only what was appended. [`Refresh::Rebuild`]
/// is the way out when the scene cannot take it (the renderer refuses the growth, or too many
/// hidden nodes piled up).
pub fn refresh(
    scene: &mut Scene,
    renderer: &mut sf_render::GpuRenderer,
    context: &sf_render::gpu::GpuContext,
    state: &mut PlaceState,
    library: &mut Option<sf_render::objects::ObjectLibrary>,
    inputs: &RefreshInputs<'_>,
) -> Refresh {
    if !state.handles.is_built() {
        return Refresh::Rebuild;
    }
    let key = buildings_key(
        inputs.map.start_buildings().records(),
        inputs.selected_building,
    );
    let records_stale = state.handles.epoch != state.epoch();
    // The first call after a scene build only learns what the build drew the buildings from.
    let built_from = state.handles.buildings_key.replace(key);
    let buildings_stale = built_from.is_some_and(|built| built != key);
    if !records_stale && !buildings_stale {
        return Refresh::Current;
    }
    if state.handles.retired > MAX_RETIRED {
        return Refresh::Rebuild;
    }
    let mut report = RefreshReport::default();
    let started = std::time::Instant::now();
    let side = inputs.map.side();
    if records_stale {
        // The unit and start-point nodes: out with the old, in with the records' own.
        let old: Vec<usize> = state
            .handles
            .units
            .iter()
            .flat_map(|(_, body, ring)| [*body, *ring])
            .chain(
                state
                    .handles
                    .starts
                    .iter()
                    .flat_map(|(_, column, ring)| [*column, *ring]),
            )
            .collect();
        report.records = old.len();
        retire(scene, state, &old);
        state.handles.units.clear();
        state.handles.starts.clear();
        add_records(scene, state, inputs.heights, side, inputs.art);
        // The static scene's world objects, by what changed in the document.
        report.objects = refresh_objects(scene, state, library, inputs);
        state.handles.epoch = state.epoch();
    }
    report.nodes_ms = started.elapsed().as_secs_f64() * 1000.0;
    if buildings_stale {
        let started = std::time::Instant::now();
        let old: Vec<usize> = scene
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.label.starts_with("start building"))
            .filter(|(_, node)| node.transform != sf_render::live::hidden_transform())
            .map(|(index, _)| index)
            .collect();
        retire(scene, state, &old);
        crate::terrain::scene::add_start_buildings(
            scene,
            inputs.heights,
            side,
            inputs.map.start_buildings().records(),
            inputs.selected_building,
            inputs.install,
        );
        report.buildings = true;
        report.buildings_ms = started.elapsed().as_secs_f64() * 1000.0;
    }
    let started = std::time::Instant::now();
    match renderer.extend(context, scene) {
        Ok(true) => {}
        _ => return Refresh::Rebuild,
    }
    let transforms: Vec<Mat4> = scene.nodes.iter().map(|node| node.transform).collect();
    renderer.set_node_transforms(&transforms);
    state.applied = transforms;
    report.upload_ms = started.elapsed().as_secs_f64() * 1000.0;
    Refresh::Updated(report)
}

/// How far from a changed ground cell a world object is laid on the ground again, in cells: a
/// placement's own height is its cell's, and its decal is draped over a few cells around it.
const REGROUND_MARGIN: u16 = 5;

/// Lay the world objects near the cells in `state.reground_cells` on the ground again (a height
/// stroke moved it): their nodes are hidden and drawn anew from the drawable, so the object
/// stands on the new ground and its draped decal follows it. Returns [`Refresh::Rebuild`] when the
/// scene cannot take the growth, [`Refresh::Current`] when nothing stood near the cells.
pub fn reground(
    scene: &mut Scene,
    renderer: &mut sf_render::GpuRenderer,
    context: &sf_render::gpu::GpuContext,
    state: &mut PlaceState,
    library: &mut Option<sf_render::objects::ObjectLibrary>,
    inputs: &RefreshInputs<'_>,
) -> Refresh {
    let changed = std::mem::take(&mut state.reground_cells);
    if changed.is_empty() || !state.handles.is_built() {
        return Refresh::Current;
    }
    if state.handles.retired > MAX_RETIRED {
        return Refresh::Rebuild;
    }
    let near = |cell: &Cell| {
        changed.iter().any(|(x, y)| {
            cell.x.abs_diff(*x) <= REGROUND_MARGIN && cell.y.abs_diff(*y) <= REGROUND_MARGIN
        })
    };
    let affected: std::collections::BTreeSet<Cell> = state
        .handles
        .objects
        .keys()
        .filter(|cell| near(cell))
        .copied()
        .collect();
    if affected.is_empty() {
        return Refresh::Current;
    }
    let old: Vec<usize> = scene
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| {
            sf_render::objects::parse_object_label(&node.label)
                .is_some_and(|(_, cell)| affected.contains(&cell))
        })
        .map(|(index, _)| index)
        .collect();
    retire(scene, state, &old);
    // Forget them, so the object diff draws them again on the new ground.
    for cell in &affected {
        state.handles.objects.remove(cell);
    }
    let mut report = RefreshReport {
        objects: refresh_objects(scene, state, library, inputs),
        ..RefreshReport::default()
    };
    let started = std::time::Instant::now();
    match renderer.extend(context, scene) {
        Ok(true) => {}
        _ => return Refresh::Rebuild,
    }
    let transforms: Vec<Mat4> = scene.nodes.iter().map(|node| node.transform).collect();
    renderer.set_node_transforms(&transforms);
    state.applied = transforms;
    report.upload_ms = started.elapsed().as_secs_f64() * 1000.0;
    Refresh::Updated(report)
}

/// Hide nodes the scene no longer wants (a zero-scale transform; the renderer keeps the slot).
fn retire(scene: &mut Scene, state: &mut PlaceState, nodes: &[usize]) {
    let hidden = sf_render::live::hidden_transform();
    for &index in nodes {
        if let Some(node) = scene.nodes.get_mut(index) {
            node.transform = hidden;
            state.handles.retired = state.handles.retired.saturating_add(1);
        }
    }
}

/// The cells whose object differs between what the scene shows and what the document holds:
/// `(cells to clear, objects to draw as (cell, type, angle))`.
fn object_changes(
    shown: &std::collections::BTreeMap<Cell, (u16, u16)>,
    wanted: &std::collections::BTreeMap<Cell, (u16, u16)>,
) -> (Vec<Cell>, Vec<(Cell, u16, u16)>) {
    let mut clear = Vec::new();
    let mut draw = Vec::new();
    for (cell, old) in shown {
        if wanted.get(cell) != Some(old) {
            clear.push(*cell);
        }
    }
    for (cell, (kind, angle)) in wanted {
        if shown.get(cell) != Some(&(*kind, *angle)) {
            draw.push((*cell, *kind, *angle));
        }
    }
    (clear, draw)
}

/// Hide the changed world objects' nodes and draw the new ones; returns the node count touched.
fn refresh_objects(
    scene: &mut Scene,
    state: &mut PlaceState,
    library: &mut Option<sf_render::objects::ObjectLibrary>,
    inputs: &RefreshInputs<'_>,
) -> usize {
    let wanted = shown_objects(inputs.map.document());
    let (clear, draw) = object_changes(&state.handles.objects, &wanted);
    if clear.is_empty() && draw.is_empty() {
        return 0;
    }
    let mut touched = 0usize;
    if !clear.is_empty() {
        let cells: std::collections::BTreeSet<Cell> = clear.into_iter().collect();
        let old: Vec<usize> = scene
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                sf_render::objects::parse_object_label(&node.label)
                    .is_some_and(|(_, cell)| cells.contains(&cell))
            })
            .map(|(index, _)| index)
            .collect();
        touched = touched.saturating_add(old.len());
        retire(scene, state, &old);
    }
    if let Some(art) = inputs.art {
        for (cell, kind, angle) in draw {
            if library.is_none() {
                *library = Some(map_library(art, inputs.mod_dir));
            }
            let Some(library) = library.as_ref() else {
                continue;
            };
            let Some((body, decal)) = drawable_meshes(scene, state, art, library, kind) else {
                continue;
            };
            let transform = object_transform(
                cell,
                ground(inputs.heights, inputs.map.side(), cell.x, cell.y),
                angle,
            );
            let label = sf_render::objects::object_label(kind, cell);
            let mut body_mesh = body;
            if let Some(flat) = decal {
                // The decal lies draped on the ground under this placement and rides in the
                // body's own mesh, as a rebuilt scene draws it (RENDER-01-02).
                let side = inputs.map.side();
                let combined = match (scene.meshes.get(body), scene.meshes.get(flat)) {
                    (Some(b), Some(d)) => Some(sf_render::objects::drape_decal_onto(
                        b,
                        d,
                        &|x, z| {
                            sf_render::objects::plane_height_at(
                                side,
                                &|cx, cy| ground(inputs.heights, side, cx, cy),
                                x,
                                z,
                            )
                        },
                        &transform,
                    )),
                    _ => None,
                };
                if let Some(mesh) = combined {
                    scene.meshes.push(mesh.into());
                    body_mesh = scene.meshes.len() - 1;
                }
            }
            add_node(scene, body_mesh, transform, NodeKind::Object, &label);
            touched = touched.saturating_add(1);
        }
    }
    state.handles.objects = wanted;
    touched
}

/// The scene meshes `(body, decal)` of an object type's drawable, appended to the scene on first
/// use ([`sf_render::objects::drawable_of`] builds it as the map's scene does).
fn drawable_meshes(
    scene: &mut Scene,
    state: &mut PlaceState,
    art: &Art,
    library: &sf_render::objects::ObjectLibrary,
    kind: u16,
) -> Option<(usize, Option<usize>)> {
    if let Some(found) = state.handles.drawables.get(&kind) {
        return *found;
    }
    let merged =
        sf_render::objects::drawable_of(art, library, sf_render::objects::PlacedKind::Object(kind))
            .and_then(|preview| {
                let body = preview.body?;
                let base_texture = scene.textures.len();
                let base_material = scene.materials.len();
                let base_mesh = scene.meshes.len();
                scene
                    .textures
                    .extend(preview.scene.textures.iter().cloned());
                for material in &preview.scene.materials {
                    let mut material = material.clone();
                    material.texture = material.texture.map(|t| t + base_texture);
                    material.second_texture = material.second_texture.map(|t| t + base_texture);
                    scene.materials.push(material);
                }
                for mesh in &preview.scene.meshes {
                    let mut mesh = sf_render::scene::Mesh::clone(mesh);
                    for submesh in &mut mesh.submeshes {
                        submesh.material = submesh.material.saturating_add(base_material);
                    }
                    scene.meshes.push(mesh.into());
                }
                Some((base_mesh + body, preview.decal.map(|d| base_mesh + d)))
            });
    state.handles.drawables.insert(kind, merged);
    merged
}

/// Where the selection ring is hidden: far below any map.
pub fn hidden() -> Mat4 {
    Mat4([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, -10_000.0, 0.0, 1.0],
    ])
}

/// The drawn height of a cell (raw engine units to renderer units), 0 outside the map.
fn ground(heights: &[u16], side: u16, x: u16, y: u16) -> f32 {
    if x >= side || y >= side {
        return 0.0;
    }
    heights
        .get(usize::from(y) * usize::from(side) + usize::from(x))
        .map_or(0.0, |raw| f32::from(*raw) * HEIGHT_UNIT)
}

/// A flat marker's transform: on the cell, lifted, scaled to `radius`.
fn ring_transform(x: u16, y: u16, heights: &[u16], side: u16, radius: f32) -> Mat4 {
    object_transform(Cell::new(x, y), ground(heights, side, x, y) + LIFT, 0)
        * Mat4::from_scale(radius)
}

/// The owner-colour table of the editor's markers (ours): 0 neutral is grey, the others cycle
/// through six distinct hues. The same intent as the starting buildings' rings.
fn owner_colour(owner: u8) -> [f32; 4] {
    match owner % 7 {
        0 => [0.72, 0.72, 0.72, 1.0],
        1 => [0.35, 0.55, 0.95, 1.0],
        2 => [0.95, 0.80, 0.30, 1.0],
        3 => [0.40, 0.85, 0.45, 1.0],
        4 => [0.90, 0.50, 0.30, 1.0],
        5 => [0.80, 0.45, 0.85, 1.0],
        _ => [0.45, 0.85, 0.90, 1.0],
    }
}

/// The materials every scene build needs: one ring per owner, the selection's, the ghost's and
/// the start points'.
fn add_materials(scene: &mut Scene) -> Materials {
    let mut owner_materials = Vec::new();
    for owner in 0..=6u8 {
        owner_materials.push(flat(scene, "place: owner ring", owner_colour(owner)));
    }
    Materials {
        owners: owner_materials,
        selection: flat(scene, "place: selection", [1.0, 1.0, 1.0, 0.95]),
        ghost: flat(scene, "place: ghost", [0.4, 0.95, 0.55, 0.55]),
        refused: flat(scene, "place: ghost refused", [0.95, 0.25, 0.2, 0.6]),
        group: flat(scene, "place: group selection", [0.55, 0.75, 1.0, 0.9]),
        start: flat(scene, "place: start point", [0.98, 0.85, 0.35, 1.0]),
    }
}

fn flat(scene: &mut Scene, name: &str, colour: [f32; 4]) -> usize {
    let mut material = Material::flat(Some(name.to_string()), colour);
    material.unlit = true;
    if colour[3] < 1.0 {
        material.blend = Blend::Alpha;
        material.depth_write = false;
    }
    scene.materials.push(material);
    scene.materials.len() - 1
}

fn add_node(scene: &mut Scene, mesh: usize, transform: Mat4, kind: NodeKind, label: &str) -> usize {
    scene.nodes.push(Node {
        mesh,
        transform,
        kind,
        label: label.to_string(),
        skinned: false,
    });
    scene.nodes.len() - 1
}

/// One flat annulus of outer radius 1 in the x/z plane (scaled by the node's transform).
fn add_ring(scene: &mut Scene, material: usize) -> usize {
    let mut vertices = Vec::with_capacity(SEGMENTS * 2);
    let mut indices = Vec::with_capacity(SEGMENTS * 6);
    for segment in 0..SEGMENTS {
        let angle = std::f32::consts::TAU * segment as f32 / SEGMENTS as f32;
        let (sin, cos) = angle.sin_cos();
        for radius in [0.82f32, 1.0f32] {
            vertices.push(Vertex {
                position: [cos * radius, 0.0, sin * radius],
                normal: [0.0, 1.0, 0.0],
                uv: [cos * radius, sin * radius],
            });
        }
    }
    for segment in 0..SEGMENTS {
        let at = u32::try_from(segment * 2).unwrap_or(0);
        let next = u32::try_from(((segment + 1) % SEGMENTS) * 2).unwrap_or(0);
        indices.extend_from_slice(&[at, next, at + 1, next, next + 1, at + 1]);
    }
    scene.meshes.push(
        Mesh {
            name: "place: ring".to_string(),
            vertices,
            indices,
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: SEGMENTS * 6,
                material,
            }],
            skin: None,
        }
        .into(),
    );
    scene.meshes.len() - 1
}

/// A marker column: a four-sided prism one cell wide, [`COLUMN_HEIGHT`] tall, standing on y = 0.
fn add_column(scene: &mut Scene, material: usize) -> usize {
    let half = CELL_SIZE * 0.18;
    let mut vertices = Vec::with_capacity(8);
    let mut indices = Vec::with_capacity(24);
    for (x, z) in [(-half, -half), (half, -half), (half, half), (-half, half)] {
        vertices.push(Vertex {
            position: [x, 0.0, z],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        });
        vertices.push(Vertex {
            position: [x, COLUMN_HEIGHT, z],
            normal: [0.0, 1.0, 0.0],
            uv: [1.0, 1.0],
        });
    }
    for side in 0..4u32 {
        let (a, b) = (side * 2, ((side + 1) % 4) * 2);
        indices.extend_from_slice(&[a, b, a + 1, b, b + 1, a + 1]);
    }
    scene.meshes.push(
        Mesh {
            name: "place: marker".to_string(),
            vertices,
            indices,
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 24,
                material,
            }],
            skin: None,
        }
        .into(),
    );
    scene.meshes.len() - 1
}

/// The owner's ring mesh: the first ring mesh is owner 0's; the others are built on demand and
/// cached by the mesh's name (cheap: 40 segments).
fn owner_ring(scene: &mut Scene, materials: &Materials, owner: u8) -> usize {
    let material = materials
        .owners
        .get(usize::from(owner % 7))
        .copied()
        .unwrap_or(materials.selection);
    // A ring mesh per material, kept by name so a scene build reuses the one it made.
    let name = format!("place: owner ring {material}");
    if let Some(at) = scene.meshes.iter().position(|mesh| mesh.name == name) {
        return at;
    }
    let mesh = add_ring(scene, material);
    if let Some(slot) = scene.meshes.get_mut(mesh).map(std::sync::Arc::make_mut) {
        slot.name = name;
    }
    mesh
}

/// Append a posed figure model to the scene as one static (non-skinned) mesh, with its materials
/// and textures, and return the mesh index. Every index into the model's own lists is rebased onto
/// the scene's.
fn append_figure(scene: &mut Scene, model: &sf_render::FigureModel, posed: Vec<Vertex>) -> usize {
    let base_texture = scene.textures.len();
    let base_material = scene.materials.len();
    scene.textures.extend(model.textures.iter().cloned());
    for material in &model.materials {
        let mut material = material.clone();
        material.texture = material.texture.map(|t| t + base_texture);
        material.second_texture = material.second_texture.map(|t| t + base_texture);
        scene.materials.push(material);
    }
    let mut mesh = model.mesh.clone();
    mesh.name = "place: figure".to_string();
    mesh.vertices = posed;
    for submesh in &mut mesh.submeshes {
        submesh.material = submesh.material.saturating_add(base_material);
    }
    scene.meshes.push(mesh.into());
    scene.meshes.len() - 1
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)]

    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn an_added_removed_or_turned_object_changes_only_its_own_cell() {
        let mut shown = BTreeMap::new();
        shown.insert(Cell::new(1, 1), (100u16, 0u16));
        shown.insert(Cell::new(2, 2), (101, 90));
        shown.insert(Cell::new(3, 3), (102, 0));
        let mut wanted = shown.clone();
        // A new object, a removed one and a turned one.
        wanted.insert(Cell::new(9, 9), (103, 0));
        wanted.remove(&Cell::new(1, 1));
        wanted.insert(Cell::new(2, 2), (101, 180));
        let (clear, draw) = object_changes(&shown, &wanted);
        assert_eq!(clear, vec![Cell::new(1, 1), Cell::new(2, 2)]);
        assert_eq!(
            draw,
            vec![(Cell::new(2, 2), 101, 180), (Cell::new(9, 9), 103, 0)]
        );
        // Nothing changed: nothing to do.
        assert_eq!(object_changes(&shown, &shown), (Vec::new(), Vec::new()));
    }

    #[test]
    fn the_buildings_key_follows_the_records_and_the_selection() {
        let a: Vec<crate::terrain::startbuildings::StartBuilding> = Vec::new();
        assert_eq!(buildings_key(&a, None), buildings_key(&a, None));
        assert_ne!(buildings_key(&a, None), buildings_key(&a, Some(0)));
    }

    #[test]
    fn blocking_pools_cover_every_cell_of_the_window() {
        let window = (BLOCKING_RADIUS as usize * 2 + 1).pow(2);
        assert!(
            BLOCKING_AMBER >= window,
            "amber pool {BLOCKING_AMBER} < {window}"
        );
        assert!(BLOCKING_RED >= window, "red pool {BLOCKING_RED} < {window}");
    }

    #[test]
    fn blocking_triangles_match_all_four_terrain_corners_on_both_diagonals() {
        let first = [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0)];
        let second = [(0.0f32, 0.0f32), (0.0, 1.0), (1.0, 1.0)];
        let check = |transform: Mat4, local: (f32, f32), corner: (u16, u16, u16)| {
            let point = transform.transform_point(Vec3::new(local.0, 0.0, local.1));
            let expected = [
                f32::from(corner.0) * CELL_SIZE,
                crate::terrain::scene::drawn_height(corner.2) + BLOCKING_LIFT,
                f32::from(corner.1) * CELL_SIZE,
            ];
            for (actual, wanted) in point.to_array().into_iter().zip(expected) {
                assert!(
                    (actual - wanted).abs() < 1.0e-4,
                    "{point:?} != {expected:?}"
                );
            }
        };

        // Even cell: terrain diagonal (0,0)-(1,1), raw heights 0, 0, 100, 0.
        let even = cell_triangles(0, 0, &[0, 0, 100, 0], 2);
        for (local, corner) in first.into_iter().zip([(0, 0, 0), (1, 0, 0), (1, 1, 0)]) {
            check(even[0], local, corner);
        }
        for (local, corner) in second.into_iter().zip([(0, 0, 0), (0, 1, 100), (1, 1, 0)]) {
            check(even[1], local, corner);
        }

        // Odd cell: terrain diagonal (1,0)-(0,1); the local square turns 90 degrees.
        let odd = cell_triangles(1, 0, &[0, 0, 0, 100, 0, 100, 0, 0, 0], 3);
        for (local, corner) in first.into_iter().zip([(2, 0, 0), (2, 1, 100), (1, 1, 0)]) {
            check(odd[0], local, corner);
        }
        for (local, corner) in second.into_iter().zip([(2, 0, 0), (1, 0, 0), (1, 1, 0)]) {
            check(odd[1], local, corner);
        }
    }
}
