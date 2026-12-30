// SPDX-License-Identifier: GPL-3.0-or-later
//! Picking: what is under the cursor, and where a figure is on screen.

use super::pickrule::{self, Hit, Picked};
use super::*;

/// How far into the world a click or a hover reaches, in world units (metres; a cell is 1.4):
/// a figure further away than this is never picked, however exactly its drawn dot sits under
/// the cursor (ours, the owner's round-33 finding: the RPG close-up must not reach across the
/// map). The standard camera's furthest zoom keeps every visible figure inside the cap.
pub(super) const PICK_MAX_METRES: f32 = 100.0;

/// The height of a figure's middle above its feet, world units (draft).
pub(super) const BODY_HEIGHT: f32 = 1.0;

/// What the broad column of a figure's pick leaves round its bind pose, world units (ours).
const BROAD_SPARE: f32 = 0.6;

/// How far past the terrain the ray's own first ground hit a body may still be picked: one world
/// unit (the collect's `+ 1.0` at 0x00894FF0, CAM-01-12). A body beyond the ground the ray reaches
/// is hidden by it and no object at all.
pub(super) const TERRAIN_SLACK: f32 = 1.0;

impl Game {
    /// The pick's own reach, metres ([`PICK_MAX_METRES`]): the scenario harness tells a body
    /// behind the terrain from one past this reach when it explains a click that cannot aim.
    pub(crate) fn pick_limit(&self) -> f32 {
        PICK_MAX_METRES
    }

    /// How far along the ray through a window pixel the terrain first rises to meet it
    /// (0x00894B70 -> the height-field march 0x00895C80, `DrwPicking.cpp:74`), `None` for the
    /// sky. The march stops at [`PICK_MAX_METRES`]: a ground farther than the pick reaches
    /// bounds nothing. The rectangle's pinned ground point asks the same march.
    pub(super) fn terrain_along(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        let above = |t: f32| {
            let p = origin + dir.scale(t);
            p.z - self.live.heights.world_height(p.x, p.y)
        };
        // The eye in the ground (a camera pushed into a hill) bounds nothing.
        if above(0.0) <= 0.0 {
            return None;
        }
        let mut near = 0.0f32;
        let mut far = 0.0f32;
        while far < PICK_MAX_METRES {
            far = (far + 0.5).min(PICK_MAX_METRES);
            if above(far) <= 0.0 {
                for _ in 0..24 {
                    let middle = (near + far) * 0.5;
                    if above(middle) > 0.0 {
                        near = middle;
                    } else {
                        far = middle;
                    }
                }
                return Some(far);
            }
            near = far;
        }
        None
    }

    /// How far a body the ray meets is still an object: up to [`PICK_MAX_METRES`] (ours), and no
    /// farther than one world unit past the ground the ray itself reaches (the collect's terrain
    /// cutoff at 0x00894FF0, CAM-01-12).
    fn pick_cap(&self, origin: Vec3, dir: Vec3) -> f32 {
        self.terrain_along(origin, dir)
            .map_or(PICK_MAX_METRES, |terrain| {
                (terrain + TERRAIN_SLACK).min(PICK_MAX_METRES)
            })
    }
}

/// Whether the ray (`origin`, unit `dir`) can meet a body whose ground footprint is `centre`
/// with half extents `(half_x, half_y)`: everything the ray covers within [`PICK_MAX_METRES`]
/// projects onto the segment of its own ground track, and no point of the body is farther from
/// the body's centre than the footprint's half-diagonal - so a body whose centre lies farther
/// from the track cannot be hit and its cells need not be walked (perf16). The test is necessary,
/// never sufficient: a body it passes is still tested exactly.
fn footprint_near_track(
    centre: (f32, f32),
    half_x: f32,
    half_y: f32,
    origin: Vec3,
    dir: Vec3,
) -> bool {
    let radius = half_x.hypot(half_y);
    let (span_x, span_y) = (dir.x * PICK_MAX_METRES, dir.y * PICK_MAX_METRES);
    let span = span_x * span_x + span_y * span_y;
    let t = if span > 0.0 {
        (((centre.0 - origin.x) * span_x + (centre.1 - origin.y) * span_y) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (near_x, near_y) = (origin.x + span_x * t, origin.y + span_y * t);
    (centre.0 - near_x).hypot(centre.1 - near_y) <= radius
}

impl Game {
    /// The terrain cell under a window pixel.
    pub(super) fn cell_under(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<Cell> {
        // Once a drawn frame (perf16): the tooltip, the hovered object, the stone and the talk
        // object all land the same ray on the same ground cell.
        if let Some(cell) = self.cached_cell(at, viewport) {
            return cell;
        }
        let cell = pick_terrain(
            &self.view,
            &self.live.heights,
            at.0,
            at.1,
            viewport.0,
            viewport.1,
        )
        .map(|(x, y)| Cell::new(x, y));
        self.store_cell(at, viewport, cell);
        cell
    }

    /// Every figure the ray meets, with its hit distance: the ray is
    /// tested against the figure's own posed mesh ([`Game::posed_figure_hit`]; a marker without
    /// a model keeps its silhouette bands), grown by the original's distance-scaled tolerance,
    /// and reaches at most [`PICK_MAX_METRES`] (ours). Dead ones count: they hold loot (the
    /// mesh in its die pose; a marker's lying body is a flat disc as long as it is tall); a dead
    /// one with no loot left is no object at all (not picked, not hovered, not selected). A
    /// tower's shooter is not picked at all - it is part of the building (flag `TOWER`). A figure the fog hides from the player
    /// is not picked either (FOG-01): nothing under the cursor in the dark is hovered, named or
    /// clicked.
    /// Every figure the ray at a pixel meets (the `pick_hits` walk's figure half).
    fn figure_hits_upto(
        &self,
        at: (f32, f32),
        viewport: (u32, u32),
        origin: Vec3,
        dir: Vec3,
        cap: &std::cell::OnceCell<f32>,
    ) -> Vec<Hit> {
        use sf_game::figure::figure_flags;
        let _ = (at, viewport);
        let solids: std::collections::BTreeMap<u16, sf_render::scene::Solid> = self
            .live
            .figures
            .iter()
            .filter_map(|v| Some((v.index, v.solid?)))
            .collect();
        self.world
            .figures()
            .filter(|(slot, f)| {
                self.drawn(*slot, f)
                    && self.seen_by_player(*slot)
                    && !f.has_flag(figure_flags::TOWER)
                    // A corpse with no loot left (HAS_LOOT cleared) is not an object to pick.
                    && (!f.has_flag(figure_flags::DEAD) || f.has_flag(figure_flags::HAS_LOOT))
            })
            .filter_map(|(slot, f)| {
                let (x, y, ground) = self.drawn_at(slot, f);
                let dead = f.has_flag(figure_flags::DEAD);
                let tall = self.head_of(slot);
                let distance = if let Some(hit) =
                    self.posed_figure_hit(slot, Vec3::new(x, y, ground), origin, dir)
                {
                    hit
                } else if dead {
                    pickrule::ray_lying(
                        origin,
                        dir,
                        Vec3::new(x, y, ground),
                        (tall * 0.5).clamp(0.5, 2.5),
                        0.5,
                    )
                } else if let Some(solid) = solids.get(&slot) {
                    pickrule::ray_body(
                        origin,
                        dir,
                        Vec3::new(x + solid.cx, y + solid.cy, ground),
                        solid,
                    )
                } else {
                    // A marker box has no mesh: a plain column as tall as it is drawn.
                    let fat = pickrule::fat_at((Vec3::new(x, y, ground) - origin).length());
                    pickrule::ray_cylinder(
                        origin,
                        dir,
                        (x, y),
                        0.4 + fat,
                        ground - fat,
                        ground + tall + fat,
                    )
                }?;
                (distance <= *cap.get_or_init(|| self.pick_cap(origin, dir))).then_some(Hit {
                    what: Picked::Figure(slot),
                    distance,
                })
            })
            .collect()
    }

    /// The ray against a model figure's **drawn** mesh: the vertices posed as the frame posed
    /// them (clip, time, crossfade, heading, carried good, corpse rest) at the drawn point,
    /// every triangle grown by the ray's tolerance at the figure's distance
    /// ([`pickrule::ray_grown_triangles`], the original's figure test `0x008AC410` ->
    /// `0x008B3EE0`). The outer `None` says the figure has no model (a marker), so the caller
    /// keeps its stand-in volumes. Only a figure whose generous bounding column the ray meets
    /// is posed.
    fn posed_figure_hit(
        &self,
        slot: u16,
        feet: Vec3,
        origin: Vec3,
        dir: Vec3,
    ) -> Option<Option<f32>> {
        let view = self.live.figures.iter().find(|v| v.index == slot)?;
        let model = self.live.models.get(view.model?)?;
        let mesh = self.live.scene.meshes.get(view.mesh)?;
        let fat = pickrule::fat_at((feet - origin).length());
        if let Some(s) = view.solid {
            // Broad, as the engine puts a doubled bounds test before its mesh test
            // (`0x008AC690`): a column round the bind pose with room for a clip's swings and
            // raised weapons; a corpse lies up to a body's length from its feet.
            let dead = self
                .figure(slot)
                .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD));
            let wide = s.profile.iter().copied().fold(0.0f32, f32::max);
            // The engine's broad box (RENDER-06-D21, 0x008B36D0 doubled and squared about the
            // footprint, read inline by its figure ray test 0x008AC690): its footprint
            // halfwidth after doubling is the mesh box's wider horizontal span (the scene
            // mesh stands y-up, so the footprint is its x/z spans). The column takes the
            // wider of the two broad phases; the grown-triangle test below still decides.
            let box_wide = mesh.bounds().map_or(0.0, |(lo, hi)| {
                let (plo, phi) = sf_render::figure_model::FigureModel::pick_box(
                    Vec3::new(lo.x, lo.z, lo.y),
                    Vec3::new(hi.x, hi.z, hi.y),
                );
                (phi.x - plo.x) * 0.5
            });
            let wide = wide.max(box_wide);
            let reach = if dead { s.height.max(wide) } else { wide };
            pickrule::ray_cylinder(
                origin,
                dir,
                (feet.x + s.cx, feet.y + s.cy),
                reach + BROAD_SPARE + fat,
                feet.z - BROAD_SPARE - fat,
                feet.z + s.height * 1.3 + BROAD_SPARE + fat,
            )?;
        }
        // Never posed yet (not drawn so far): the mesh the scene holds is what shows. A pose is
        // kept for the rest of the frame: the hover, the cast tool and the marks all ask it.
        let posed = self.posed_vertices(slot, model);
        let vertices = posed
            .as_deref()
            .map_or(&mesh.vertices[..], |v| v.as_slice());
        // Render space is y up; the ray is game space (z up).
        let point = |i: u32| {
            let v = vertices.get(i as usize)?.position;
            Some(feet + Vec3::new(v[0], v[2], v[1]))
        };
        let triangles = mesh
            .submeshes
            .iter()
            .flat_map(|sm| {
                let end = sm.first_index.saturating_add(sm.index_count);
                mesh.indices
                    .get(sm.first_index..end)
                    .unwrap_or(&[])
                    .as_chunks::<3>()
                    .0
                    .iter()
            })
            .filter_map(|[a, b, c]| Some([point(*a)?, point(*b)?, point(*c)?]));
        Some(pickrule::ray_grown_triangles(origin, dir, triangles, fat))
    }

    /// Where a ray meets the drawn mesh of a building exactly (its opaque triangles as the scene
    /// holds them, a ground decal or a banner's alpha cloth left out): the original's per-entity
    /// ray test is the mesh test (`CDrwObject` 0x00871310 -> slot +0x40, INPUT-01-34), with no
    /// widening for a building. The outer `None` says the scene holds no mesh for the building
    /// (a bare test world), so the caller keeps the footprint boxes.
    pub(super) fn building_mesh_hit(
        &self,
        kind: u8,
        cell: Cell,
        origin: Vec3,
        dir: Vec3,
    ) -> Option<Option<f32>> {
        let label = format!("building {kind} at {},{}", cell.x, cell.y);
        let scene = &self.live.scene;
        let node = scene.nodes.iter().find(|n| n.label == label)?;
        let mesh = scene.meshes.get(node.mesh)?;
        // The scene is y-up (render space); the ray is game space (z up): the swap is an isometry.
        let (o, d) = (
            sf_render::std_camera::to_render(origin),
            sf_render::std_camera::to_render(dir),
        );
        let world: Vec<Vec3> = mesh
            .vertices
            .iter()
            .map(|v| node.transform.transform_point(Vec3::from_array(v.position)))
            .collect();
        let triangles = mesh
            .submeshes
            .iter()
            .filter(|sm| {
                scene
                    .materials
                    .get(sm.material)
                    .is_some_and(|m| m.blend != sf_render::scene::Blend::Alpha)
            })
            .flat_map(|sm| {
                let end = sm.first_index.saturating_add(sm.index_count);
                mesh.indices
                    .get(sm.first_index..end)
                    .unwrap_or(&[])
                    .as_chunks::<3>()
                    .0
                    .iter()
            })
            .filter_map(|t| {
                Some([
                    *world.get(*t.first()? as usize)?,
                    *world.get(*t.get(1)? as usize)?,
                    *world.get(*t.get(2)? as usize)?,
                ])
            });
        Some(pickrule::ray_triangles(o, d, triangles))
    }

    /// Where a building's drawn body shows in the window: the middle of the screen rectangle its
    /// opaque mesh covers (what a player aims at when he clicks "the building"). The scenarios'
    /// `building_body` target reads it: a click there must select the building (select12 d).
    pub fn building_body_screen(&self, id: u16, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let r = self.world.rts.records.get(&id)?;
        let label = format!("building {} at {},{}", r.kind, r.cell.x, r.cell.y);
        let scene = &self.live.scene;
        let node = scene.nodes.iter().find(|n| n.label == label)?;
        let mesh = scene.meshes.get(node.mesh)?;
        let mut solid = vec![false; mesh.vertices.len()];
        for sm in &mesh.submeshes {
            if scene
                .materials
                .get(sm.material)
                .is_some_and(|m| m.blend == sf_render::scene::Blend::Alpha)
            {
                continue;
            }
            let end = sm.first_index.saturating_add(sm.index_count);
            for &i in mesh.indices.get(sm.first_index..end).unwrap_or(&[]) {
                if let Some(s) = solid.get_mut(i as usize) {
                    *s = true;
                }
            }
        }
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for (v, _) in mesh.vertices.iter().zip(&solid).filter(|(_, s)| **s) {
            let p = node.transform.transform_point(Vec3::from_array(v.position));
            // Render space is y up; the view works in game space (z up).
            let game = sf_render::std_camera::to_render(p);
            let Some((x, y)) = self.view.project(game, viewport.0, viewport.1) else {
                continue;
            };
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x), hi.1.max(y));
        }
        (hi.0 >= lo.0).then_some(((lo.0 + hi.0) * 0.5, (lo.1 + hi.1) * 0.5))
    }

    /// Every building the ray meets: its drawn mesh exactly (the footprint cells as boxes as
    /// tall as the mesh are the broad test, and stand in while the scene holds no mesh); a
    /// building with no owner is no object, and neither is a ruin in its sink window (life 0,
    /// RTS-01-105).
    pub(super) fn building_hits(&self, at: (f32, f32), viewport: (u32, u32)) -> Vec<Hit> {
        let (origin, dir) = self.view.pick_ray(at.0, at.1, viewport.0, viewport.1);
        self.building_hits_upto(origin, dir, &std::cell::OnceCell::new())
    }

    /// [`Game::building_hits`] for a ray already built.
    fn building_hits_upto(
        &self,
        origin: Vec3,
        dir: Vec3,
        cap: &std::cell::OnceCell<f32>,
    ) -> Vec<Hit> {
        use sf_render::std_camera::CELL_SIZE;
        let half = CELL_SIZE * 0.5;
        self.world
            .rts
            .records
            .iter()
            .filter(|(_, r)| {
                r.owner != sf_game::buildings::NO_OWNER
                    && r.health > 0
                    && self.cloak_shows_building(r.cell)
            })
            .filter_map(|(index, r)| {
                // A building under construction is drawn as tall as it has risen.
                let height = self.building_height(r.kind)
                    * sf_render::objects::construction_fraction(r.build_up, r.build_max).max(0.1);
                let footprint = self.footprint_cells(r.kind, r.angle);
                // The ray covers a segment of its first [`PICK_MAX_METRES`], and everything it
                // meets projects onto that segment's ground track: a building whose footprint box
                // lies farther from the track than the box's own half-diagonal cannot be hit, so
                // its cells are not walked at all (perf16 - the same hits, the same nearest).
                let reach = CELL_SIZE * 2.0;
                let (lo_x, hi_x, lo_y, hi_y) = footprint.bounds;
                let centre = (
                    (f32::from(r.cell.x) + lo_x as f32 * 0.5 + hi_x as f32 * 0.5) * CELL_SIZE,
                    (f32::from(r.cell.y) + lo_y as f32 * 0.5 + hi_y as f32 * 0.5) * CELL_SIZE,
                );
                let half_x = (hi_x - lo_x) as f32 * 0.5 * CELL_SIZE
                    + half
                    + reach
                    + pickrule::RAY_TOLERANCE_MAX;
                let half_y = (hi_y - lo_y) as f32 * 0.5 * CELL_SIZE
                    + half
                    + reach
                    + pickrule::RAY_TOLERANCE_MAX;
                if !footprint_near_track(centre, half_x, half_y, origin, dir) {
                    return None;
                }
                // The broad test: the footprint cells, each a box as tall as the mesh and a
                // couple of cells wider all round (an overhanging roof, a pole), so the exact
                // mesh test below is asked only for the buildings the ray comes near.
                let broad = footprint
                    .cells
                    .iter()
                    .filter_map(|(dx, dy, _)| {
                        let x = (f32::from(r.cell.x) + *dx as f32) * CELL_SIZE;
                        let y = (f32::from(r.cell.y) + *dy as f32) * CELL_SIZE;
                        let ground = self.live.heights.world_height(x, y);
                        pickrule::ray_fat_box(
                            origin,
                            dir,
                            [x - half - reach, y - half - reach, ground],
                            [x + half + reach, y + half + reach, ground + height],
                        )
                    })
                    .min_by(f32::total_cmp)?;
                let distance = match self.building_mesh_hit(r.kind, r.cell, origin, dir) {
                    Some(exact) => exact?,
                    None => footprint
                        .cells
                        .iter()
                        .filter_map(|(dx, dy, _)| {
                            let x = (f32::from(r.cell.x) + *dx as f32) * CELL_SIZE;
                            let y = (f32::from(r.cell.y) + *dy as f32) * CELL_SIZE;
                            let ground = self.live.heights.world_height(x, y);
                            pickrule::ray_fat_box(
                                origin,
                                dir,
                                [x - half, y - half, ground],
                                [x + half, y + half, ground + height],
                            )
                        })
                        .min_by(f32::total_cmp)
                        .unwrap_or(broad),
                };
                (distance <= *cap.get_or_init(|| self.pick_cap(origin, dir))).then_some(Hit {
                    what: Picked::Building(*index),
                    distance,
                })
            })
            .collect()
    }

    /// Every chest the ray meets (one that still holds loot, on a seen cell): its mesh's own
    /// bounds ([`Game::chest_boxes`]), widened by the ray's tolerance.
    pub(super) fn chest_hits(&self, at: (f32, f32), viewport: (u32, u32)) -> Vec<Hit> {
        let (origin, dir) = self.view.pick_ray(at.0, at.1, viewport.0, viewport.1);
        self.chest_hits_upto(origin, dir, &std::cell::OnceCell::new())
    }

    /// [`Game::chest_hits`] for a ray already built.
    fn chest_hits_upto(&self, origin: Vec3, dir: Vec3, cap: &std::cell::OnceCell<f32>) -> Vec<Hit> {
        let Some(ui) = self.ui.as_ref() else {
            return Vec::new();
        };
        ui.chests()
            .iter()
            .enumerate()
            .filter(|(_, c)| self.chest_has_loot(c) && self.cloak_shows_object(c.cell))
            .filter_map(|(i, c)| {
                let (min, max) = self.chest_box(i, c.cell);
                let distance = pickrule::ray_fat_box(origin, dir, min, max)?;
                (distance <= *cap.get_or_init(|| self.pick_cap(origin, dir))).then_some(Hit {
                    what: Picked::Chest(i),
                    distance,
                })
            })
            .collect()
    }

    /// Everything the ray meets, figures, buildings and chests alike.
    pub(super) fn pick_hits(&self, at: (f32, f32), viewport: (u32, u32)) -> Vec<Hit> {
        // Once a drawn frame: the hover, the click's figure pick and the cast tool ask the same
        // pixel, and the ray's walk (the terrain march included) answers them all (perf16).
        if let Some(hits) = self.cached_hits(at, viewport) {
            return hits.as_ref().clone();
        }
        let (origin, dir) = self.view.pick_ray(at.0, at.1, viewport.0, viewport.1);
        // The terrain march that caps the ray runs once, and only when a body is near enough to ask.
        let cap = std::cell::OnceCell::new();
        let mut hits = self.figure_hits_upto(at, viewport, origin, dir, &cap);
        hits.extend(self.building_hits_upto(origin, dir, &cap));
        hits.extend(self.chest_hits_upto(origin, dir, &cap));
        self.store_hits(at, viewport, &hits);
        hits
    }

    /// What the hover mark and a left click mean at a window pixel: the nearest hit of every
    /// body the ray meets, whatever its side or kind ([`pickrule::nearest`]; CAM-01-12's
    /// choose, `0x00A3E630`), the lower id on a tie. One rule for the hover ring, the click, an
    /// order, a cast and (through the same hit volumes) the box.
    pub(super) fn select_pick(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<Picked> {
        // Once a drawn frame: the hover mark, the tooltip, the object under the pointer and the
        // marks overlay all pick at the same pixel through the same rule (perf16). The frame's
        // first ask answers, the rest reuse it - the same hits, the same nearest.
        if let Some(pick) = self.cached_pick(at, viewport) {
            return pick;
        }
        let pick = pickrule::nearest(&self.pick_hits(at, viewport)).map(|h| h.what);
        self.store_pick(at, viewport, pick);
        pick
    }

    /// The figure a left click or the hover ring means: the select pick's winner when it is a
    /// figure.
    pub(super) fn select_figure_under(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<u16> {
        match self.select_pick(at, viewport)? {
            Picked::Figure(slot) => Some(slot),
            _ => None,
        }
    }

    /// The figure the ray meets first, any side: the nearest figure among the frame's hits
    /// (the same walk the hover and the click take), kept for the orders, a cast and the
    /// scenario harness's aim, which name a figure and nothing else.
    pub(super) fn figure_under(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<u16> {
        let figures: Vec<Hit> = self
            .pick_hits(at, viewport)
            .into_iter()
            .filter(|h| matches!(h.what, Picked::Figure(_)))
            .collect();
        match pickrule::nearest(&figures)?.what {
            Picked::Figure(slot) => Some(slot),
            _ => None,
        }
    }

    /// Where the middle of a figure's drawn body is: the centre of the body's own extent, half
    /// way up it (the point the scenario harness aims at, INPUT-01-36).
    ///
    /// The body is the **drawn** one: the pose the frame applied (the same vertices
    /// [`Game::posed_figure_hit`] tests), so the point stands on the body a player sees and not
    /// on the bind pose the scene was built with - a creature whose idle swings its body (a
    /// titan's wing, a worker's tools) leaves the bind-pose point in the air beside it, and a
    /// click aimed there names no body at all. A figure no frame has posed yet, or one drawn as a
    /// marker without a model, falls back to the bind silhouette the scene holds.
    pub(super) fn body_centre(&self, slot: u16, f: &Figure) -> Vec3 {
        let (x, y, ground) = self.drawn_at(slot, f);
        if let Some((cx, cy, height)) = self.drawn_body_extent(slot) {
            return Vec3::new(x + cx, y + cy, ground + height * 0.5);
        }
        let solid = self
            .live
            .figures
            .iter()
            .find(|v| v.index == slot)
            .and_then(|v| v.solid);
        match solid {
            Some(s) => Vec3::new(x + s.cx, y + s.cy, ground + s.height * 0.5),
            None => Vec3::new(x, y, ground + self.head_of(slot) * 0.5),
        }
    }

    /// The window pixel on the figure's **drawn surface** that lies nearest the middle of its body
    /// ([`Game::body_centre`]), for the scenario harness's aim (INPUT-01-36c). The middle is that
    /// of the box round every posed vertex, a weapon held out and an arm spread included, so on a
    /// thin or stooping body it can be a point in the air between them. A triangle's own middle is
    /// always on the body: a pick that names nothing there does not cover what is drawn. `None`
    /// for a marker without a model and for a figure no frame has posed yet.
    pub fn body_surface_point(&self, slot: u16, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let f = self.figure(slot)?;
        let view = self.live.figures.iter().find(|v| v.index == slot)?;
        let model = self.live.models.get(view.model?)?;
        let mesh = self.live.scene.meshes.get(view.mesh)?;
        let posed = self.posed_vertices(slot, model)?;
        let (x, y, ground) = self.drawn_at(slot, f);
        let feet = Vec3::new(x, y, ground);
        let centre = self.body_centre(slot, f) - feet;
        let triangles = mesh
            .submeshes
            .iter()
            .flat_map(|sm| {
                let end = sm.first_index.saturating_add(sm.index_count);
                mesh.indices.get(sm.first_index..end).unwrap_or(&[])
            })
            .copied()
            .collect::<Vec<u32>>();
        let on_body = surface_point_near(&posed, &triangles, centre)?;
        self.view.project(feet + on_body, viewport.0, viewport.1)
    }

    /// The drawn body's own horizontal centre (mesh render x and z) and height, read from the
    /// frame's posed vertices ([`Game::posed_vertices`], the same vertices
    /// [`Game::posed_figure_hit`] tests). `None` for a marker or a figure no frame has posed yet.
    fn drawn_body_extent(&self, slot: u16) -> Option<(f32, f32, f32)> {
        let view = self.live.figures.iter().find(|v| v.index == slot)?;
        let model = self.live.models.get(view.model?)?;
        let posed = self.posed_vertices(slot, model)?;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for v in posed.iter() {
            let p = v.position;
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
            min_z = min_z.min(p[2]);
            max_z = max_z.max(p[2]);
        }
        let height = max_y - min_y;
        if !height.is_finite() || height < 0.1 {
            return None;
        }
        Some(((min_x + max_x) * 0.5, (min_z + max_z) * 0.5, height))
    }
    /// The screen rectangle of the fixed world box the original gives a figure for the dragged
    /// rectangle (`0x00894820`): `0x0086ED90`'s drawn position, half a world unit to each side,
    /// two units high ([`pickrule::FIGURE_BOX_HALF`], [`pickrule::FIGURE_BOX_HEIGHT`]), its
    /// eight corners projected. `None` when no corner is in front of the eye.
    pub(super) fn figure_box_rect(
        &self,
        slot: u16,
        f: &Figure,
        viewport: (u32, u32),
    ) -> Option<(f32, f32, f32, f32)> {
        let (x, y, ground) = self.drawn_at(slot, f);
        let half = pickrule::FIGURE_BOX_HALF;
        let mut rect: Option<(f32, f32, f32, f32)> = None;
        for dx in [-half, half] {
            for dy in [-half, half] {
                for dz in [0.0, pickrule::FIGURE_BOX_HEIGHT] {
                    let corner = Vec3::new(x + dx, y + dy, ground + dz);
                    let Some((px, py)) = self.view.project(corner, viewport.0, viewport.1) else {
                        continue;
                    };
                    rect = Some(rect.map_or((px, py, px, py), |(x0, y0, x1, y1)| {
                        (x0.min(px), y0.min(py), x1.max(px), y1.max(py))
                    }));
                }
            }
        }
        rect
    }

    /// Whether a dragged rectangle `(x0, y0, x1, y1)` (window pixels) takes the figure, and the
    /// middle column of its box when it does: the original's test, the projected box
    /// ([`Game::figure_box_rect`]) overlapping the rectangle (`0x00894820`, INPUT-01-36), the
    /// same for every figure whatever its size. A rectangle that only skims the box takes it,
    /// however thin it is (select12 a).
    pub(super) fn box_reach(
        &self,
        slot: u16,
        f: &Figure,
        rect: (f32, f32, f32, f32),
        viewport: (u32, u32),
    ) -> Option<f32> {
        let (bx0, by0, bx1, by1) = self.figure_box_rect(slot, f, viewport)?;
        let (x0, y0, x1, y1) = rect;
        (x0 <= bx1 && bx0 < x1 && y0 <= by1 && by0 < y1).then_some((bx0 + bx1) * 0.5)
    }

    /// The window rectangle the figure's **posed mesh** covers: from the vertices the frame
    /// posed (a corpse's lying body, a worker in its work pose), `(x0, y0, x1, y1)`. The
    /// scenario harness aims a click inside it when the drawn body's centre is no pixel the
    /// click picks. Vertices collapsed to the mesh's origin (a good the worker does not carry)
    /// are left out. `None` without a model or in front of the eye.
    pub fn figure_body_rect(
        &self,
        slot: u16,
        viewport: (u32, u32),
    ) -> Option<(f32, f32, f32, f32)> {
        let view = self.live.figures.iter().find(|v| v.index == slot)?;
        let model = self.live.models.get(view.model?)?;
        let mesh = self.live.scene.meshes.get(view.mesh)?;
        let posed = self.posed_vertices(slot, model);
        let vertices = posed
            .as_deref()
            .map_or(&mesh.vertices[..], |v| v.as_slice());
        let f = self.figure(slot)?;
        let (x, y, ground) = self.drawn_at(slot, f);
        let mut rect: Option<(f32, f32, f32, f32)> = None;
        for v in vertices {
            let p = Vec3::new(v.position[0] + x, v.position[2] + y, v.position[1] + ground);
            let Some((px, py)) = self.view.project(p, viewport.0, viewport.1) else {
                continue;
            };
            rect = Some(rect.map_or((px, py, px, py), |(x0, y0, x1, y1)| {
                (x0.min(px), y0.min(py), x1.max(px), y1.max(py))
            }));
        }
        rect
    }

    /// The figure's posed vertices this frame ([`Game::posed_figure_hit`] poses the same mesh),
    /// posed now and kept for the frame.
    fn posed_vertices(
        &self,
        slot: u16,
        model: &sf_render::FigureModel,
    ) -> Option<std::rc::Rc<Vec<sf_render::scene::Vertex>>> {
        self.cached_posed(slot).or_else(|| {
            let p = self.poses.get(&slot).and_then(|p| p.drawn)?;
            let vertices = std::rc::Rc::new(model.pose_variant_carry_rest(
                Some(p.to),
                p.outgoing,
                p.yaw,
                p.carry,
                p.rest,
            ));
            self.store_posed(slot, &vertices);
            Some(vertices)
        })
    }

    /// Whether the UI owns this window pixel: a click there never reaches the world.
    pub fn pixel_over_ui(&self, at: (f32, f32), viewport: (u32, u32)) -> bool {
        self.ui.as_ref().is_some_and(|ui| {
            ui.modal_open()
                || GameUi::canvas_of(viewport, at.0, at.1).is_some_and(|(x, y)| ui.owns_point(x, y))
        })
    }

    /// Whether the select pick at this window pixel names this figure: the scenario harness aims
    /// a click on a figure at a pixel that click really picks. A figure's bind-pose body centre
    /// can be a pixel the ray meets nothing at (a worker inside a building's porch, a corpse
    /// lying on the ground whose centre is in the air above it), so the harness looks around it.
    pub fn pick_names_figure(&self, at: (f32, f32), viewport: (u32, u32), slot: u16) -> bool {
        self.select_pick(at, viewport) == Some(Picked::Figure(slot))
    }

    /// Whether a click at this window pixel would pick a figure (a corpse included) instead of
    /// the ground beneath: the scenario harness aims its ground clicks past them.
    pub fn picks_figure(&self, at: (f32, f32), viewport: (u32, u32)) -> bool {
        self.figure_under(at, viewport).is_some()
    }

    /// Whether the pick at this window pixel names any body at all (a figure, a building or a
    /// chest): the scenario harness's test that a figure's drawn centre is covered by a body the
    /// click would take (a formation's front row covers the row behind it), as opposed to the
    /// centre naming nothing at all - a hit volume that does not cover the drawn body (TST-14).
    pub fn picks_a_body(&self, at: (f32, f32), viewport: (u32, u32)) -> bool {
        self.select_pick(at, viewport).is_some()
    }

    /// What the pick names at a window pixel, as the scenario probe `pick.X.Y` reports it: the
    /// nearest body of the frame's own walk (`figure:7`, `building:123`, `chest:2`), `None` for
    /// the ground. Reading only; a scenario that asks whether a player's click on a drawn body
    /// would take it reads here (`pickmap.N` samples it over the body).
    pub fn pick_name(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<String> {
        Some(match self.select_pick(at, viewport)? {
            Picked::Figure(slot) => format!("figure:{slot}"),
            Picked::Building(id) => format!("building:{id}"),
            Picked::Chest(index) => format!("chest:{index}"),
        })
    }

    /// The pick's reach at a pixel for the scenario probe (`pickmap.N`): the distance the ray may
    /// travel before the terrain (`pick_cap`) and the distance at which the ray meets this
    /// figure's drawn mesh, uncapped. A figure whose mesh distance is beyond the cap stands
    /// behind the terrain the frame draws in front of it - the pick names the ground there, as it
    /// should, and the figure is not visible at that pixel either. Reading only.
    pub fn pick_reach(
        &self,
        slot: u16,
        at: (f32, f32),
        viewport: (u32, u32),
    ) -> (f32, Option<f32>) {
        let (origin, dir) = self.view.pick_ray(at.0, at.1, viewport.0, viewport.1);
        let cap = self.pick_cap(origin, dir);
        let Some(f) = self.figure(slot) else {
            return (cap, None);
        };
        let (x, y, ground) = self.drawn_at(slot, f);
        let feet = Vec3::new(x, y, ground);
        (
            cap,
            self.posed_figure_hit(slot, feet, origin, dir).flatten(),
        )
    }

    /// Where a figure is drawn, as the frame placed it (world x, y and the ground height there).
    pub(super) fn drawn_at(&self, slot: u16, f: &Figure) -> (f32, f32, f32) {
        use sf_render::std_camera::CELL_SIZE;
        match self.motions.get(&slot) {
            Some(m) => {
                // The same point the frame drew, close-up walk line included (CAM-01-14).
                let at = self.drawn_point(slot, m.position());
                sf_render::drawn_position(&self.live.heights, at)
            }
            None => {
                let (x, y) = (
                    f32::from(f.cell.x) * CELL_SIZE,
                    f32::from(f.cell.y) * CELL_SIZE,
                );
                (x, y, self.live.heights.world_height(x, y))
            }
        }
    }

    /// How a figure is drawn (its point and facing), for the scenario probes.
    pub fn motion_of(&self, slot: u16) -> Option<&FigureMotion> {
        self.motions.get(&slot)
    }

    /// Which way a figure is drawn facing (game heading, radians).
    pub(super) fn drawn_heading(&self, slot: u16, f: &Figure) -> f32 {
        if slot == self.hero {
            if let Some(yaw) = self.walk_pull.facing() {
                return yaw;
            }
        }
        self.motions.get(&slot).map_or_else(
            || heading_of_direction(f.direction.index()),
            FigureMotion::heading,
        )
    }

    /// The height of a figure's head above its feet (the model's bind pose; a marker box has
    /// none).
    pub(super) fn head_of(&self, slot: u16) -> f32 {
        self.heads.get(&slot).copied().unwrap_or(2.0 * BODY_HEIGHT)
    }

    /// Whether a figure can take part in the marks: a live figure whose mesh is the scene's.
    /// A tower's shooter is part of its building (flag `TOWER`): no hover ring, no selection,
    /// no orders — the garrison row is the tower's own, not a world figure.
    pub(super) fn markable(&self, slot: u16, f: &Figure) -> bool {
        !f.is_free()
            && self.seen_by_player(slot)
            && !f.has_flag(sf_game::figure::figure_flags::DEAD)
            && !f.has_flag(sf_game::figure::figure_flags::TOWER)
            && self.drawn(slot, f)
            // The dialog camera hides the listener's body: its ring and bar would float in the
            // scene on their own, a full-width bar at the near camera (ui-game-r52).
            && self.dialog_listener_hidden() != Some(slot)
    }

    /// The live figure under the cursor, none while the pointer is on the HUD or a button is
    /// down for a drag. A lootable corpse is hovered too (r63 item 2: it takes the chest's
    /// ring, and the loot cursor already knows it) - the other dead ones stay unhovable, and
    /// the live figures keep `markable`'s rule.
    pub(super) fn hover_target(&self, viewport: (u32, u32)) -> Option<u16> {
        if self.right.is_some() || self.middle_down || self.in_cutscene() {
            return None;
        }
        if self.ui.as_ref().is_some_and(GameUi::pointer_over_ui) {
            return None;
        }
        use sf_game::figure::figure_flags;
        let slot = self.select_figure_under(self.cursor?, viewport)?;
        let f = self.figure(slot)?;
        if f.has_flag(figure_flags::DEAD) {
            return f.has_flag(figure_flags::HAS_LOOT).then_some(slot);
        }
        self.markable(slot, f).then_some(slot)
    }

    /// Whether the player's seat may see this figure (always while the fog is off; FOG-01): its
    /// own, or one that is not hidden from enemies on a cell whose lit level shows units
    /// (`0x0089913F`; every cell while the camera does not draw the fog).
    pub(super) fn seen_by_player(&self, slot: u16) -> bool {
        if !self.world.visibility.is_enabled() {
            return true;
        }
        super::cloak::figure_shows(&self.world, &self.fog_cloak, self.fog_seat(), slot)
    }

    /// Whether the marks can show this figure (a live figure of the scene).
    pub fn can_mark(&self, slot: u16) -> bool {
        self.world
            .figure(slot)
            .is_some_and(|f| self.markable(slot, f))
    }

    /// Where the middle of a figure's body is on a window of `viewport` pixels (the smoke run
    /// aims its cursor with it).
    pub fn screen_of(&self, slot: u16, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let f = self.figure(slot)?;
        self.view
            .project(self.body_centre(slot, f), viewport.0, viewport.1)
    }

    /// Where a figure is in the window a scenario's `view` step pins (the capture camera): the
    /// same drawn body point `screen_of` uses, projected with that camera (renderer space, y up).
    /// `None` when no view is pinned or the figure is behind it. The review scenarios check the
    /// wave against the camera their captures use, which is not the game's own.
    pub fn scenario_screen_of(&self, slot: u16, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let f = self.figure(slot)?;
        let camera = sf_render::scenario_camera()?;
        let (x, y, ground) = self.drawn_at(slot, f);
        let point = sf_render::to_render(sf_render::Vec3::new(x, y, ground));
        let aspect = viewport.0 as f32 / viewport.1.max(1) as f32;
        let clip = camera.view_projection(aspect).transform_point4(point);
        if clip[3] <= 1e-4 {
            return None;
        }
        let (nx, ny) = (clip[0] / clip[3], clip[1] / clip[3]);
        Some((
            (nx + 1.0) * 0.5 * viewport.0 as f32,
            (1.0 - ny) * 0.5 * viewport.1 as f32,
        ))
    }

    /// Every figure the live scene holds a node for, for the `figures.drawn` observation
    /// (xray25): screen point of the body's middle, the figure's job and building, the fade its
    /// node last drew with and the side of its flat shade (null: no shade this frame).
    pub fn drawn_figures(&self, viewport: (u32, u32)) -> Vec<serde_json::Value> {
        let shades = self.silhouette_nodes();
        self.live
            .figures
            .iter()
            .filter_map(|fig| {
                let f = self.world.figure(fig.index)?;
                if f.is_free() || !self.drawn(fig.index, f) {
                    return None;
                }
                // Under a pinned `view` the window draws with that camera, not the game's own.
                let screen = match crate::scenario::view() {
                    Some(v) => pinned_point(&v, self.body_centre(fig.index, f), viewport),
                    None => self.screen_of(fig.index, viewport),
                }?;
                let shade = shades.iter().find(|(n, _)| *n == fig.node).map(|(_, s)| *s);
                Some(serde_json::json!({
                    "slot": fig.index, "unit": f.unit_id, "npc": f.npc_id, "owner": f.owner,
                    "cell": [f.cell.x, f.cell.y], "screen": [screen.0.round(), screen.1.round()],
                    "job": f.job.id.0, "building": f.building,
                    "worker": self.world.is_worker(fig.index),
                    "dead": f.has_flag(sf_game::figure::figure_flags::DEAD),
                    "tower": f.has_flag(sf_game::figure::figure_flags::TOWER),
                    "fade": crate::effects_view::figure_fx(fig.index).map(|x| x.alpha),
                    "shade": shade,
                }))
            })
            .collect()
    }

    /// Whether the figure in `slot` is the one its mesh shows (see `drawn_as`) and the live
    /// scene holds its body (a new owner stays out of [`LiveScene::figures`] until the scene
    /// hand-over): a hidden figure is neither drawn nor picked nor hovered.
    pub(super) fn drawn(&self, slot: u16, figure: &Figure) -> bool {
        is_drawn(&self.drawn_as, slot, figure) && self.live.figures.iter().any(|f| f.index == slot)
    }
}

/// The middle of the triangle that lies nearest `centre`, both in game axes (z up) from the body's
/// feet; the vertices are the posed mesh's (y up). A triangle without surface (a good the figure
/// does not carry is collapsed to one point) is none.
fn surface_point_near(
    vertices: &[sf_render::scene::Vertex],
    indices: &[u32],
    centre: Vec3,
) -> Option<Vec3> {
    let point = |i: u32| {
        let v = vertices.get(i as usize)?.position;
        Some(Vec3::new(v[0], v[2], v[1]))
    };
    indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|[a, b, c]| {
            let (a, b, c) = (point(*a)?, point(*b)?, point(*c)?);
            let surface = (b - a).cross(c - a).length();
            (surface > 1e-6).then(|| (a + b + c).scale(1.0 / 3.0))
        })
        .min_by(|p, q| {
            let far = |v: &Vec3| (*v - centre).length();
            far(p).total_cmp(&far(q))
        })
}

/// Where a game-space point shows under a scenario's pinned `view` (the camera `Game::frame`
/// builds for it).
fn pinned_point(v: &[f32; 6], point: Vec3, viewport: (u32, u32)) -> Option<(f32, f32)> {
    let mut camera = sf_render::Camera::look_at(
        Vec3::new(v[0], v[1], v[2]),
        Vec3::new(v[3], v[4], v[5]),
        Vec3::Y,
    );
    camera.fov_y_degrees = 55.0;
    let (w, h) = (viewport.0.max(1) as f32, viewport.1.max(1) as f32);
    let [x, y, _, depth] = camera
        .view_projection(w / h)
        .transform_point4(sf_render::std_camera::to_render(point));
    (depth > 1e-4).then(|| ((x / depth + 1.0) * 0.5 * w, (1.0 - y / depth) * 0.5 * h))
}

#[cfg(test)]
impl Game {
    /// A frame drawn `sub / of` of the way into a sim tick, the real clock held still (tests
    /// that read what the window would draw: the drawn position, the playing clip).
    pub(crate) fn frame_at(&mut self, sub: u32, of: u32) {
        self.fixed.acc = TICK.mul_f32(sub as f32 / of as f32);
        self.last = Instant::now();
        self.frame((1280, 720));
    }

    /// What figure `slot` plays this frame: the clip kind and time it is posed in, the kind its
    /// model resolved that to, and the resolved clip's length in seconds.
    pub(crate) fn pose_probe(&self, slot: u16) -> Option<(ClipKind, f32, ClipKind, f32)> {
        let (kind, seconds) = self.poses.get(&slot)?.clip?;
        let model = self
            .live
            .figures
            .iter()
            .find(|f| f.index == slot)
            .and_then(|f| f.model)
            .and_then(|m| self.live.models.get(m))?;
        let (resolved, anim) = model.clip(kind)?;
        Some((kind, seconds, resolved, anim.duration))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use sf_game::{JobTable, MapGrid, World};

    const VIEWPORT: (u32, u32) = (1280, 720);

    /// The hero (figure 1, owner 1) at (32, 32) and an enemy (figure 3, owner 0) at (33, 34).
    fn game() -> Game {
        game_of(1, &[(1, 1, Cell::new(32, 32)), (3, 0, Cell::new(33, 34))])
    }

    /// A flat map with these figures `(slot, owner, cell)`, `hero` the avatar.
    fn game_of(hero: u16, figures: &[(u16, u16, Cell)]) -> Game {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for &(slot, owner, cell) in figures {
            world.insert(
                slot,
                Figure {
                    owner,
                    cell,
                    ..Figure::default()
                },
            );
        }
        let live = sf_render::build_live_scene(&world, Some(hero)).unwrap();
        Game::new(world, live, hero, false)
    }

    #[test]
    fn a_figure_in_the_fog_is_neither_picked_nor_hovered() {
        let mut game = game();
        let side = game.world.grid.size();
        game.world.visibility.enable(&[1], side);
        // The enemy's cell was seen once: explored, not visible, so no units show (FOG-01).
        game.world
            .visibility
            .reveal(1, &game.world.grid, Cell::new(33, 34), 1);
        game.update_cloak(false);
        let enemy = game.screen_of(3, VIEWPORT).expect("the enemy is on screen");
        game.cursor = Some(enemy);
        assert_eq!(game.figure_under(enemy, VIEWPORT), None);
        assert_eq!(game.hover_target(VIEWPORT), None);
        let hero = game.screen_of(1, VIEWPORT).expect("the hero is on screen");
        game.cursor = Some(hero);
        assert_eq!(
            game.hover_target(VIEWPORT),
            Some(1),
            "the player's own figure is always hovered"
        );
        // With the fog off everything is visible again.
        game.world.visibility.disable();
        game.update_cloak(false);
        game.cursor = Some(enemy);
        assert_eq!(game.hover_target(VIEWPORT), Some(3));
    }

    #[test]
    fn a_corpse_with_no_loot_left_is_neither_picked_nor_hovered() {
        use sf_game::figure::figure_flags::{DEAD, HAS_LOOT};
        let mut game = game();
        let at = game.screen_of(3, VIEWPORT).expect("the enemy is on screen");
        game.cursor = Some(at);
        if let Some(f) = game.world.figure_mut(3) {
            f.flags |= DEAD | HAS_LOOT;
        }
        assert_eq!(
            game.figure_under(at, VIEWPORT),
            Some(3),
            "a corpse with loot is picked"
        );
        if let Some(f) = game.world.figure_mut(3) {
            f.flags &= !HAS_LOOT;
        }
        assert_eq!(
            game.figure_under(at, VIEWPORT),
            None,
            "a looted-out corpse is no object"
        );
        assert_eq!(game.hover_target(VIEWPORT), None);
    }

    /// A completed, standing building of the player's (record 2) on `cell`. The flat test map has
    /// no footprint table, so a building is its anchor cell as one box as tall as its mesh. Its life
    /// words are a real building's: the click pick takes no record at life 0, as `World::building_at`
    /// and the engine's pick do (INPUT-01-04), so a `Default` record (life 0) would be no object.
    fn own_building(cell: Cell) -> sf_game::rts::BuildingRecord {
        use sf_game::rts::construction::building_flags;
        sf_game::rts::BuildingRecord {
            cell,
            owner: 1,
            kind: 0,
            flags: building_flags::COMPLETE | building_flags::STANDING,
            health: 100,
            life_current_max: 100,
            life_max: 100,
            ..Default::default()
        }
    }

    /// [`own_building`] on the other side (owner 2): the right click's attack target
    /// (`World::building_attackable`, INPUT-01-04).
    fn hostile_building(cell: Cell) -> sf_game::rts::BuildingRecord {
        sf_game::rts::BuildingRecord {
            owner: 2,
            ..own_building(cell)
        }
    }

    /// The window point on a figure's feet, where the ray meets its body first.
    fn feet_at(game: &Game, slot: u16) -> (f32, f32) {
        let f = game.figure(slot).expect("the figure");
        let (x, y, ground) = game.drawn_at(slot, f);
        game.view
            .project(Vec3::new(x, y, ground + 0.05), VIEWPORT.0, VIEWPORT.1)
            .expect("the feet are on screen")
    }

    /// UI-01-331: of the plain map objects only a talk object takes a hover ring (the
    /// original rings what a cursor behaviour accepts, 0x00A3F050 / 0x00A3E630), and it is one
    /// ring of one colour however often the frame asks.
    #[test]
    fn a_prop_takes_no_hover_ring_and_a_talk_object_takes_one() {
        let mut game = game_of(1, &[(1, 1, Cell::new(32, 32))]);
        let prop = Cell::new(28, 36);
        let talker = Cell::new(36, 36);
        for (id, kind, cell, dialog) in [(1u16, 822u16, prop, false), (2, 2442, talker, true)] {
            assert!(game.world.map_objects.place_at(
                id,
                sf_game::objects::MapObject {
                    id,
                    kind,
                    cell,
                    angle: 0,
                    script_id: if dialog { 3322 } else { 0 },
                    xdata: Default::default(),
                    dialog,
                },
            ));
        }
        let point_at = |game: &mut Game, cell: Cell| {
            game.cursor = game.screen_of_cell(cell, VIEWPORT);
            assert!(game.cursor.is_some(), "the cell is on screen");
            game.hover = game.hover_target(VIEWPORT);
        };
        point_at(&mut game, prop);
        for _ in 0..3 {
            assert_eq!(game.hover_ring_sides(), Vec::<String>::new());
            assert_eq!(game.hovered_map_object(), None);
        }
        point_at(&mut game, talker);
        for _ in 0..3 {
            assert_eq!(game.hover_ring_sides(), ["Object"]);
            assert_eq!(game.hovered_map_object(), Some((2442, talker)));
        }
    }

    #[test]
    fn the_nearest_body_wins_whatever_the_side() {
        // The default view looks south from the north: the smaller y is nearer the eye. Two
        // bodies one cell apart on the view line, the click aimed at the farther one's feet, so
        // the nearer body stands in the ray first.
        let own_in_front = game_of(1, &[(1, 1, Cell::new(32, 32)), (3, 0, Cell::new(32, 33))]);
        let at = feet_at(&own_in_front, 3);
        assert_eq!(
            own_in_front.select_pick(at, VIEWPORT),
            Some(Picked::Figure(1)),
            "the player's own figure nearer the eye takes the click"
        );
        let enemy_in_front = game_of(1, &[(1, 1, Cell::new(32, 32)), (3, 0, Cell::new(32, 31))]);
        let at = feet_at(&enemy_in_front, 1);
        assert_eq!(
            enemy_in_front.select_pick(at, VIEWPORT),
            Some(Picked::Figure(3)),
            "another side's figure nearer the eye takes it, though the body behind is the player's"
        );
        assert_eq!(enemy_in_front.select_figure_under(at, VIEWPORT), Some(3));
    }

    #[test]
    fn a_unit_in_front_of_an_own_building_is_the_click() {
        // The enemy one cell north (nearer) of the player's own building: the click on the
        // building's body meets the enemy first, and the nearer body wins (CAM-01-12, the
        // owner's 2026-11-24 decision - the class order select19 had is gone).
        let mut with_enemy = game_of(1, &[(1, 1, Cell::new(30, 32)), (3, 0, Cell::new(32, 32))]);
        with_enemy
            .world
            .rts
            .records
            .insert(2, own_building(Cell::new(32, 33)));
        let building = with_enemy
            .screen_of_cell(Cell::new(32, 33), VIEWPORT)
            .expect("the building is on screen");
        assert_eq!(
            with_enemy.select_pick(building, VIEWPORT),
            Some(Picked::Figure(3)),
            "the enemy in front is nearer than the player's own building"
        );
        assert_eq!(with_enemy.select_figure_under(building, VIEWPORT), Some(3));
        // The same click with the enemy gone reaches the building's own body.
        let mut alone = game_of(1, &[(1, 1, Cell::new(30, 32))]);
        alone
            .world
            .rts
            .records
            .insert(2, own_building(Cell::new(32, 33)));
        let building = alone
            .screen_of_cell(Cell::new(32, 33), VIEWPORT)
            .expect("the building is on screen");
        assert_eq!(
            alone.select_pick(building, VIEWPORT),
            Some(Picked::Building(2))
        );
        assert_eq!(alone.select_figure_under(building, VIEWPORT), None);
    }

    #[test]
    fn an_own_building_in_front_of_an_enemy_unit_takes_the_click() {
        // The two swapped: the player's building one cell north (nearer) of the enemy, the click
        // aimed at the enemy's body. The building stands in the ray, so it wins.
        let mut game = game_of(1, &[(1, 1, Cell::new(30, 32)), (3, 0, Cell::new(32, 33))]);
        game.world
            .rts
            .records
            .insert(2, own_building(Cell::new(32, 32)));
        let at = feet_at(&game, 3);
        assert_eq!(game.select_pick(at, VIEWPORT), Some(Picked::Building(2)));
    }

    #[test]
    fn a_figures_hit_volume_is_its_drawn_body() {
        let game = game();
        let (feet, middle) = {
            let f = game.figure(3).expect("the enemy");
            let (x, y, ground) = game.drawn_at(3, f);
            (Vec3::new(x, y, ground + 0.05), game.body_centre(3, f))
        };
        let at = |p: Vec3| {
            game.view
                .project(p, VIEWPORT.0, VIEWPORT.1)
                .expect("on screen")
        };
        assert_eq!(game.figure_under(at(middle), VIEWPORT), Some(3));
        assert_eq!(game.figure_under(at(feet), VIEWPORT), Some(3));
        // Well beside the body (a metre to the side, on the ground): nothing.
        let beside = Vec3::new(feet.x + 1.4, feet.y - 1.4, feet.z);
        assert_eq!(game.figure_under(at(beside), VIEWPORT), None);
        // A hand's breadth past the body's top is still the ray's own tolerance, a long way up is not.
        let way_up = Vec3::new(middle.x, middle.y, middle.z + 4.0);
        assert_eq!(game.figure_under(at(way_up), VIEWPORT), None);
    }

    #[test]
    fn a_corpse_with_loot_is_picked_where_it_lies() {
        use sf_game::figure::figure_flags::{DEAD, HAS_LOOT};
        let mut game = game();
        if let Some(f) = game.world.figure_mut(3) {
            f.flags |= DEAD | HAS_LOOT;
        }
        let f = game.figure(3).expect("the corpse");
        let (x, y, ground) = game.drawn_at(3, f);
        let on_the_ground = game
            .view
            .project(Vec3::new(x, y, ground + 0.2), VIEWPORT.0, VIEWPORT.1)
            .expect("on screen");
        assert_eq!(game.figure_under(on_the_ground, VIEWPORT), Some(3));
        assert_eq!(
            game.select_pick(on_the_ground, VIEWPORT),
            Some(Picked::Figure(3)),
            "a corpse is picked where it lies"
        );
    }

    /// The ground-track test skips only bodies the ray cannot meet: wherever the exact per-cell
    /// test (the broad phase's own [`pickrule::ray_fat_box`]) finds a hit, the track test passes.
    #[test]
    fn a_body_the_track_test_skips_is_never_hit() {
        let game = game();
        let cell = sf_render::std_camera::CELL_SIZE;
        let half = cell * 0.5;
        let reach = cell * 2.0;
        let mut met = 0;
        for px in (0..VIEWPORT.0).step_by(53) {
            for py in (0..VIEWPORT.1).step_by(47) {
                let (origin, dir) = game
                    .view
                    .pick_ray(px as f32, py as f32, VIEWPORT.0, VIEWPORT.1);
                for gx in (0..64u16).step_by(3) {
                    for gy in (0..64u16).step_by(3) {
                        for z in [0.0f32, 2.0, 9.0] {
                            let x = f32::from(gx) * cell;
                            let y = f32::from(gy) * cell;
                            let hit = pickrule::ray_fat_box(
                                origin,
                                dir,
                                [x - half - reach, y - half - reach, z],
                                [x + half + reach, y + half + reach, z + 6.0],
                            );
                            let Some(_) = hit else { continue };
                            met += 1;
                            assert!(
                                footprint_near_track(
                                    (x, y),
                                    half + reach + pickrule::RAY_TOLERANCE_MAX,
                                    half + reach + pickrule::RAY_TOLERANCE_MAX,
                                    origin,
                                    dir
                                ),
                                "a met body must pass the track test (pixel {px},{py} cell {gx},{gy} z {z})"
                            );
                        }
                    }
                }
            }
        }
        assert!(met > 0, "the sweep met a body");
    }

    /// A drawn frame answers the pointer's pick once: the hover mark, the tooltip and the marks
    /// ask the same pixel through the same rule, so the first ask computes and the frame's next
    /// ones return it unchanged (`play/frame_cache.rs`). Between frames the answer is asked
    /// afresh.
    /// The frame's walk of the ray is kept: the click's own figure pick (an order, a cast)
    /// reads the hover's hits instead of walking every body again (perf16).
    #[test]
    fn a_frame_keeps_the_rays_hits_for_its_other_picks() {
        let game = game();
        let at = game.screen_of(3, VIEWPORT).expect("the enemy is on screen");
        let out_of_frame = game.pick_hits(at, VIEWPORT);
        assert!(
            game.cached_hits(at, VIEWPORT).is_none(),
            "no frame, no store"
        );
        game.frame_caches.borrow_mut().begin();
        assert_eq!(game.pick_hits(at, VIEWPORT), out_of_frame, "the same walk");
        assert_eq!(
            game.cached_hits(at, VIEWPORT).map(|h| h.as_ref().clone()),
            Some(out_of_frame.clone()),
            "the frame keeps the walk"
        );
        // The figure pick reads the kept walk: the same answer as before.
        assert_eq!(game.figure_under(at, VIEWPORT), Some(3));
        game.frame_caches.borrow_mut().end();
        assert!(game.cached_hits(at, VIEWPORT).is_none(), "the frame closes");
        assert_eq!(game.pick_hits(at, VIEWPORT), out_of_frame);
    }

    /// The orders take the one pick rule (TST-03, INPUT-01-34): the nearest body the ray meets
    /// is what a right click means, so a building another side holds **in front of** a figure is
    /// the target - its anchor cell, the attack (INPUT-01-04) - and not the figure behind it.
    /// The old order path asked `figure_under` first and only looked for the building when no
    /// figure answered, so the hover ring showed the nearer building and the order took the
    /// figure behind it.
    #[test]
    fn the_orders_take_the_one_pick_rule() {
        // The default view looks south from the north: the smaller y is nearer the eye.
        let mut game = game_of(1, &[(1, 1, Cell::new(30, 32)), (3, 0, Cell::new(32, 34))]);
        game.world
            .rts
            .records
            .insert(2, hostile_building(Cell::new(32, 33)));
        let at = feet_at(&game, 3);
        assert_eq!(
            game.select_pick(at, VIEWPORT),
            Some(Picked::Building(2)),
            "the hover and the click name the building nearer the eye"
        );
        assert_eq!(
            game.figure_under(at, VIEWPORT),
            Some(3),
            "the old order path's figure-first pick still names the figure behind it"
        );
        assert_eq!(
            game.click_cell(at, VIEWPORT, Some(Picked::Building(2))),
            Some(Cell::new(32, 33)),
            "the order acts on the building's anchor cell, so the click becomes the attack"
        );
        // The same pick on the player's own building is no attack: the ground under the cursor
        // stays the order's (a walk, or a worker's order at the cell).
        let mut own = game_of(1, &[(1, 1, Cell::new(30, 32)), (3, 0, Cell::new(32, 34))]);
        own.world
            .rts
            .records
            .insert(2, own_building(Cell::new(32, 33)));
        assert_eq!(
            own.select_pick(at, VIEWPORT),
            Some(Picked::Building(2)),
            "the player's own building is the nearer body too"
        );
        assert_ne!(
            own.click_cell(at, VIEWPORT, Some(Picked::Building(2))),
            Some(Cell::new(32, 33)),
            "an own building is no attack target; the click orders the ground"
        );
    }

    /// A scan of many pixels with the caches open (`pixel_scan_caches`, testspeed28b) answers
    /// every pixel exactly as the uncached calls do: the hits, the building under the pixel and
    /// the figure under it, over a sweep that meets a figure and a building; and the closed guard
    /// leaves no store behind.
    #[test]
    fn a_pixel_scan_with_the_caches_open_answers_as_the_uncached_calls() {
        let mut game = game_of(1, &[(1, 1, Cell::new(30, 32)), (3, 0, Cell::new(32, 34))]);
        game.world
            .rts
            .records
            .insert(2, hostile_building(Cell::new(32, 33)));
        let pixels: Vec<(f32, f32)> = (0..45)
            .flat_map(|j| (0..80).map(move |i| (i as f32 * 16.0, j as f32 * 16.0)))
            .collect();
        let ask = |game: &Game| -> Vec<(Vec<Hit>, Option<u16>, bool)> {
            pixels
                .iter()
                .map(|&at| {
                    (
                        game.pick_hits(at, VIEWPORT),
                        game.building_under(at, VIEWPORT),
                        game.picks_figure(at, VIEWPORT),
                    )
                })
                .collect()
        };
        let plain = ask(&game);
        assert!(
            plain.iter().any(|(_, b, _)| b.is_some()) && plain.iter().any(|(_, _, f)| *f),
            "the sweep meets a building and a figure"
        );
        let scanned = {
            let _scan = game.pixel_scan_caches();
            ask(&game)
        };
        assert_eq!(plain, scanned, "the scan answers the same");
        assert!(
            game.cached_hits((0.0, 0.0), VIEWPORT).is_none(),
            "the guard closed the store"
        );
        assert_eq!(
            ask(&game),
            plain,
            "and the uncached calls still answer the same"
        );
    }

    /// A body whose box's middle is in the air (a stooping back and a weapon held out before it):
    /// the harness's point is on one of the two, not between them (INPUT-01-36c).
    #[test]
    fn the_aim_at_a_hollow_body_is_a_point_of_its_surface() {
        let at = |x: f32, y: f32, z: f32| sf_render::scene::Vertex {
            position: [x, y, z],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        };
        // The back (x 0..0.3), the blade (x 1.8..2), and a good that is not carried.
        let vertices = [
            at(0.0, 0.0, 0.0),
            at(0.3, 0.0, 0.0),
            at(0.0, 2.0, 0.0),
            at(1.8, 0.0, 0.0),
            at(2.0, 0.0, 0.0),
            at(2.0, 2.0, 0.0),
            at(1.0, 1.0, 0.0),
            at(1.0, 1.0, 0.0),
            at(1.0, 1.0, 0.0),
        ];
        let indices: Vec<u32> = (0..9).collect();
        let centre = Vec3::new(1.0, 0.0, 1.0);
        let aim = surface_point_near(&vertices, &indices, centre).expect("a surface");
        let body = |origin: Vec3| {
            let triangles = vertices.as_chunks::<3>().0.iter().take(2).map(|corners| {
                corners.map(|v| {
                    let [x, height, z] = v.position;
                    Vec3::new(x, z, height)
                })
            });
            let dir = Vec3::new(0.0, 1.0, 0.0);
            pickrule::ray_grown_triangles(origin, dir, triangles, 0.1)
        };
        let before = Vec3::new(0.0, -5.0, 0.0);
        assert!(body(centre + before).is_none(), "the box's middle is air");
        assert!(
            body(aim + before).is_some(),
            "the aim is on the body: {aim:?}"
        );
        assert!(surface_point_near(&vertices[6..], &[0, 1, 2], centre).is_none());
    }

    #[test]
    fn a_frame_answers_the_pointer_pick_once() {
        let game = game();
        let at = game.screen_of(3, VIEWPORT).expect("the enemy is on screen");
        let direct = pickrule::nearest(&game.pick_hits(at, VIEWPORT)).map(|h| h.what);
        game.frame_caches.borrow_mut().begin();
        let first = game.select_pick(at, VIEWPORT);
        assert_eq!(first, direct, "the frame's answer is the full pick's");
        assert_eq!(game.select_pick(at, VIEWPORT), first);
        assert_eq!(game.select_pick(at, VIEWPORT), first);
        assert_eq!(
            game.frame_caches.borrow().computed,
            1,
            "one pick for the frame's three asks"
        );
        // A different pixel in the same frame still gets its own answer.
        let elsewhere = (4.0, 4.0);
        let other = pickrule::nearest(&game.pick_hits(elsewhere, VIEWPORT)).map(|h| h.what);
        assert_eq!(game.select_pick(elsewhere, VIEWPORT), other);
        assert_eq!(game.frame_caches.borrow().computed, 2);
        // The frame closes: the store is dropped and the next ask computes again.
        game.frame_caches.borrow_mut().end();
        assert_eq!(game.select_pick(at, VIEWPORT), direct);
        assert_eq!(game.frame_caches.borrow().computed, 0);
    }
}
