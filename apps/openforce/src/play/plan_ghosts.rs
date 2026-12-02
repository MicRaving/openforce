// SPDX-License-Identifier: GPL-3.0-or-later
//! The ghosts of the shift-queued building plans (owner request 2026-11-25; the original has no
//! plan queue): each waiting plan of the global build menu stands in the world as a greyed-out,
//! translucent copy of its building, seen by the player only, and is replaced by the real site
//! the moment a worker takes the job (the plan leaves the queue and the world places the site).
//!
//! Purely visual: the nodes live in the render scene, the queue in the window's own state; the
//! simulation, its hash and the saves never see either.

use sf_game::Cell;
use sf_render::math::Mat4;
use sf_render::scene::Blend;
use sf_render::{Node, NodeKind};

use super::Game;

/// The ghost's body colour and opacity: a flat cool grey, half see-through.
const GHOST_COLOR: [f32; 4] = [0.62, 0.64, 0.70, 0.5];

/// What the ghosts keep between frames.
#[derive(Clone, Debug, Default)]
pub struct PlanGhosts {
    /// The ghost mesh of each building type (a grey, translucent twin of its preview mesh).
    pub meshes: std::collections::BTreeMap<u8, usize>,
    /// The scene nodes made for each building type, reused plan after plan.
    pub nodes: std::collections::BTreeMap<u8, Vec<usize>>,
    /// The plans' ghosts as drawn in the last frame, `(kind, cell)`: the scenario harness reads it.
    pub shown: Vec<(u8, Cell)>,
}

impl Game {
    /// Each tick while plans wait: make sure every queued plan has a ghost node to show.
    pub(super) fn ensure_plan_ghosts(&mut self) {
        let mut wanted: std::collections::BTreeMap<u8, usize> = std::collections::BTreeMap::new();
        for q in &self.rts.build_queue {
            *wanted.entry(q.kind).or_default() += 1;
        }
        for (kind, count) in wanted {
            let have = self.rts.ghosts.nodes.get(&kind).map_or(0, Vec::len);
            if have >= count {
                continue;
            }
            self.ensure_preview(kind);
            let Some(mesh) = self.ghost_mesh(kind) else {
                continue;
            };
            let hidden = sf_render::hidden_transform();
            for _ in have..count {
                self.live.scene.nodes.push(Node {
                    mesh,
                    transform: hidden,
                    kind: NodeKind::Object,
                    label: format!("plan ghost {kind}"),
                    skinned: false,
                });
                self.live.base_transforms.push(hidden);
                let node = self.live.scene.nodes.len() - 1;
                self.rts.ghosts.nodes.entry(kind).or_default().push(node);
            }
            self.scene_changed = Some(self.sim_tick());
        }
    }

    /// The grey, translucent twin of a building type's preview mesh, made once: every submesh
    /// takes a flat untextured material of the ghost colour (alpha-blended, no depth write), so
    /// the building reads as a shape with its own light and shade.
    fn ghost_mesh(&mut self, kind: u8) -> Option<usize> {
        if let Some(mesh) = self.rts.ghosts.meshes.get(&kind) {
            return Some(*mesh);
        }
        let body = *self.rts.preview.nodes.get(&kind)?;
        let source = self.live.scene.nodes.get(body)?.mesh;
        let mut mesh = sf_render::scene::Mesh::clone(self.live.scene.meshes.get(source)?);
        mesh.name = format!("plan ghost {kind}");
        mesh.skin = None;
        let mut remap: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
        for sm in &mut mesh.submeshes {
            let material = match remap.get(&sm.material) {
                Some(m) => *m,
                None => {
                    let mut ghost = self.live.scene.materials.get(sm.material)?.clone();
                    ghost.name = Some("plan ghost".into());
                    ghost.base_color = GHOST_COLOR;
                    ghost.texture = None;
                    ghost.second_texture = None;
                    ghost.blend = Blend::Alpha;
                    ghost.depth_write = false;
                    ghost.cull_back = true;
                    ghost.self_illum = [0.0; 3];
                    ghost.sway = 0.0;
                    ghost.coverage_sheet = false;
                    ghost.shading = sf_render::Shading::Standard;
                    self.live.scene.materials.push(ghost);
                    let index = self.live.scene.materials.len() - 1;
                    remap.insert(sm.material, index);
                    index
                }
            };
            sm.material = material;
        }
        self.live.scene.meshes.push(mesh.into());
        let index = self.live.scene.meshes.len() - 1;
        self.rts.ghosts.meshes.insert(kind, index);
        Some(index)
    }

    /// Each frame: stand the waiting plans' ghosts on their cells and hide every other one.
    pub(super) fn place_plan_ghosts(&mut self, transforms: &mut [Mat4]) {
        self.rts.ghosts.shown.clear();
        let hidden = sf_render::hidden_transform();
        for node in self.rts.ghosts.nodes.values().flatten() {
            if let Some(slot) = transforms.get_mut(*node) {
                *slot = hidden;
            }
        }
        let mut used: std::collections::BTreeMap<u8, usize> = std::collections::BTreeMap::new();
        for plan in &self.rts.build_queue {
            let n = used.entry(plan.kind).or_default();
            let node = self
                .rts
                .ghosts
                .nodes
                .get(&plan.kind)
                .and_then(|nodes| nodes.get(*n))
                .copied();
            *n += 1;
            let Some(slot) = node.and_then(|node| transforms.get_mut(node)) else {
                continue;
            };
            *slot = sf_render::objects::building_transform(
                &self.world,
                plan.kind,
                plan.cell,
                plan.angle,
            );
            self.rts.ghosts.shown.push((plan.kind, plan.cell));
        }
    }

    /// The ghosts the last frame showed, `(kind, cell)` (the scenario harness reads it).
    pub fn plan_ghosts_shown(&self) -> &[(u8, Cell)] {
        &self.rts.ghosts.shown
    }

    /// Whether a plan at `cell` would overlap the footprint of a plan already waiting: a second
    /// shift click may not stack two buildings on the same cells.
    pub(super) fn overlaps_queued_plan(&self, kind: u8, cell: Cell, angle: u16) -> bool {
        let cells = |kind: u8, anchor: Cell, angle: u16| -> Vec<(i32, i32)> {
            self.world
                .building_cells(kind, angle)
                .into_iter()
                .map(|(dx, dy, _)| (i32::from(anchor.x) + dx, i32::from(anchor.y) + dy))
                .collect()
        };
        let mine = cells(kind, cell, angle);
        self.rts.build_queue.iter().any(|q| {
            cells(q.kind, q.cell, q.angle)
                .iter()
                .any(|c| mine.contains(c))
        })
    }
}
