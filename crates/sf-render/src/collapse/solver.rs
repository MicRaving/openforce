// SPDX-License-Identifier: GPL-3.0-or-later
//! The collapse solver (DESTRUCT-01 §3 B): a hand-written impulse solver of rigid pieces
//! against the terrain height field. No physics crate, no piece-vs-piece contact (the pieces
//! start nested and hide in dust), fixed 1/60 s substeps driven by the sim clock so the same
//! scenario repeats pose for pose.
//!
//! Per body per substep: gravity, eight corner contacts against [`HeightGrid::world_height`]
//! (impulse along the ground normal, friction, positional correction), sleep when slow. The
//! inertia is the scalar of a box of the piece's bounds — rubble tumbles, it does not spin
//! precisely.
// The piece tables and the solver index their own, provably in-range arrays: the same
// convention the cloth and layer-fix modules use.
#![allow(clippy::indexing_slicing, clippy::chunks_exact_to_as_chunks)]

use crate::math::{Quat, Vec3};
use crate::std_camera::HeightGrid;

/// Gravity, world units per square second (a cell is 1.4 units; the original's sink is the
/// visual yardstick, not Earth).
const GRAVITY: f32 = 9.8;
/// Fixed substep, seconds (DESTRUCT-01: fixed 1/60 s substeps).
const SUBSTEP: f32 = 1.0 / 60.0;
/// Restitution against the ground.
const RESTITUTION: f32 = 0.1;
/// Ground friction coefficient.
const FRICTION: f32 = 0.7;
/// Below this (squared) speed a contact-holding body may sleep. Coarse on purpose: at the
/// RTS camera a resting piece crawling 0.3 units a second is invisible, and the sequential
/// corner impulses of a cheap solver keep a resting box breathing at about that size.
const SLEEP_SPEED_SQ: f32 = 0.09;
/// A resting piece rocks a little under the corner impulses: its spin may be this slow (rad/s squared).
const SLEEP_SPIN_SQ: f32 = 0.6;
/// Substeps of slowness before a body sleeps.
const SLEEP_SUBSTEPS: u32 = 8;
/// How deep a corner may sink before the body is pushed out (positional correction share).
const CORRECTION: f32 = 0.4;
/// Penetrations below this are the resting contact, not a hit: no impulse, no lift (the
/// slop keeps a resting body from re-launching itself every substep).
const CONTACT_SLOP: f32 = 0.004;
/// Per-second share of the linear speed a substep sheds (rubble is damped; without this the
/// sequential corner impulses keep a resting box creeping).
const LINEAR_DAMP: f32 = 1.2;
/// The same for the tumble.
const ANGULAR_DAMP: f32 = 3.0;
/// The extra damping of a grounded body (the ground absorbs; without it a resting box
/// micro-bounces forever).
const GROUNDED_DAMP: f32 = 6.0;
/// The ground normal the contacts impulse against (up).
const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// `a * b`: apply `b` first, then `a` (the usual quaternion product).
fn quat_mul(a: Quat, b: Quat) -> Quat {
    Quat::new(
        a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
        a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
    )
}

/// A rotation of `angle` radians about a unit axis.
fn quat_axis_angle(axis: Vec3, angle: f32) -> Quat {
    let half = angle * 0.5;
    let s = half.sin();
    Quat::new(half.cos(), axis.x * s, axis.y * s, axis.z * s)
}

/// Rotate a vector by a unit quaternion.
fn quat_rotate(q: Quat, v: Vec3) -> Vec3 {
    let u = Vec3::new(q.x, q.y, q.z);
    let uv = u.cross(v);
    let uuv = u.cross(uv);
    v + uv.scale(2.0 * q.w) + uuv.scale(2.0)
}

/// One rigid piece in world space (y up).
#[derive(Debug)]
pub struct Body {
    /// The template's piece id (the vertex pose table's index).
    pub piece: u16,
    /// The body origin (the piece's centroid at spawn), world space.
    pub pos: Vec3,
    pub vel: Vec3,
    /// Orientation; identity at spawn (the piece starts where the building built it).
    pub rot: Quat,
    /// Angular velocity, world axis-angle (radians per second about the axis).
    pub angvel: Vec3,
    /// The eight contact corners, relative to the body origin, body-local.
    pub corners: [Vec3; 8],
    pub inv_mass: f32,
    /// The scalar box inertia's inverse.
    pub inv_inertia: f32,
    /// Consecutive slow substeps while touching the ground.
    slow: u32,
    pub asleep: bool,
}

impl Body {
    /// A body from a piece's centroid (world), its contact corners (body-local, in world
    /// axes already — the body spawns in the building's own orientation) and its bounds
    /// extent (body-local half sizes, for the box inertia).
    pub fn new(piece: u16, centroid_world: Vec3, corners: [Vec3; 8], bounds: Vec3) -> Body {
        let extent = bounds.x.max(bounds.y).max(bounds.z).max(0.05);
        let volume = (bounds.x.max(0.05) * bounds.y.max(0.05) * bounds.z.max(0.05)).max(1e-4);
        let mass = volume * 600.0; // density: the number is a look, not a rule
        let inertia = mass * (extent * extent) / 12.0;
        Body {
            piece,
            pos: centroid_world,
            vel: Vec3::new(0.0, 0.0, 0.0),
            rot: Quat::IDENTITY,
            angvel: Vec3::new(0.0, 0.0, 0.0),
            corners,
            inv_mass: 1.0 / mass,
            inv_inertia: 1.0 / inertia.max(1e-6),
            slow: 0,
            asleep: false,
        }
    }

    /// Hold the body where it is: the solver leaves it untouched from now on.
    pub fn freeze(&mut self) {
        self.asleep = true;
    }

    /// Drop the body (its debris sinks into the ground): a downward drift the solver does
    /// not fight.
    pub fn sink(&mut self, down: f32) {
        self.pos = Vec3::new(self.pos.x, self.pos.y - down, self.pos.z);
    }
}

/// One solver: the falling pieces of one building.
#[derive(Debug, Default)]
pub struct Solver {
    pub bodies: Vec<Body>,
    /// Sim seconds already simulated.
    pub time: f32,
}

impl Solver {
    /// Advance to `until` (sim seconds since the fall) in fixed substeps.
    pub fn advance(&mut self, grid: &HeightGrid, until: f32) {
        while self.time + SUBSTEP <= until {
            self.step(grid);
            self.time += SUBSTEP;
        }
    }

    fn step(&mut self, grid: &HeightGrid) {
        for body in &mut self.bodies {
            if body.asleep {
                continue;
            }
            // Gravity, and the damping every real solver carries (rubble is not a
            // perpetual-motion machine).
            body.vel = body.vel.scale((1.0 - LINEAR_DAMP * SUBSTEP).max(0.0))
                + UP.scale(-GRAVITY * SUBSTEP);
            body.angvel = body.angvel.scale((1.0 - ANGULAR_DAMP * SUBSTEP).max(0.0));
            body.pos = body.pos + body.vel.scale(SUBSTEP);
            let w = body.angvel;
            let spin = w.length();
            if spin > 1e-5 {
                let axis = w.scale(1.0 / spin);
                let q = quat_axis_angle(axis, spin * SUBSTEP);
                body.rot = quat_mul(q, body.rot).normalize_or_identity();
            }
            // Contacts: eight corners against the terrain.
            let mut grounded = false;
            let mut deepest = 0.0_f32;
            for corner in &body.corners {
                let r = quat_rotate(body.rot, *corner);
                let p = body.pos + r;
                let ground = grid.world_height(p.x, p.z);
                let pen = ground - p.y;
                if pen <= CONTACT_SLOP {
                    continue;
                }
                grounded = true;
                deepest = deepest.max(pen);
                // The point's velocity; the impulse along the ground normal.
                let v_at = body.vel + body.angvel.cross(r);
                let vn = v_at.dot(UP);
                if vn < 0.0 {
                    let rn = r.cross(UP);
                    let k = body.inv_mass + rn.dot(rn) * body.inv_inertia;
                    let impulse = -(1.0 + RESTITUTION) * vn / k.max(1e-6);
                    body.vel = body.vel + UP.scale(impulse * body.inv_mass);
                    body.angvel = body.angvel + rn.scale(impulse * body.inv_inertia);
                    // Friction on the tangential velocity at the point, clamped to the
                    // normal impulse.
                    let v_after = body.vel + body.angvel.cross(r);
                    let tangent = Vec3::new(v_after.x, 0.0, v_after.z);
                    let speed = tangent.length();
                    if speed > 1e-4 {
                        let dir = tangent.scale(1.0 / speed);
                        let rt = r.cross(dir);
                        let kt = body.inv_mass + rt.dot(rt) * body.inv_inertia;
                        let jt =
                            (-speed / kt.max(1e-6)).clamp(-FRICTION * impulse, FRICTION * impulse);
                        body.vel = body.vel + dir.scale(jt * body.inv_mass);
                        body.angvel = body.angvel + rt.scale(jt * body.inv_inertia);
                    }
                }
            }
            if grounded {
                // The ground absorbs: shed the motion a cheap solver's sequential corner
                // impulses keep re-creating.
                body.vel = body.vel.scale((1.0 - GROUNDED_DAMP * SUBSTEP).max(0.0));
                body.angvel = body.angvel.scale((1.0 - GROUNDED_DAMP * SUBSTEP).max(0.0));
                // Positional correction: lift the body by the deepest penetration's share,
                // and never let the body origin sink under the ground.
                body.pos = body.pos + UP.scale(deepest * CORRECTION);
                let here = grid.world_height(body.pos.x, body.pos.z);
                if body.pos.y < here {
                    body.pos = Vec3::new(body.pos.x, here, body.pos.z);
                }
                // Sleep when slow.
                let slow = body.vel.dot(body.vel) < SLEEP_SPEED_SQ
                    && body.angvel.dot(body.angvel) < SLEEP_SPIN_SQ;
                body.slow = if slow { body.slow + 1 } else { 0 };
                if body.slow >= SLEEP_SUBSTEPS {
                    body.asleep = true;
                    body.vel = Vec3::new(0.0, 0.0, 0.0);
                    body.angvel = Vec3::new(0.0, 0.0, 0.0);
                }
            } else {
                body.slow = 0;
            }
        }
    }

    /// Whether every body is asleep or frozen.
    /// Put every body to sleep where it lies: the fall window is over, what still rocks has
    /// rocked enough, and a still pile costs no CPU.
    pub fn freeze_all(&mut self) {
        for body in &mut self.bodies {
            body.freeze();
        }
    }

    pub fn settled(&self) -> bool {
        self.bodies.iter().all(|b| b.asleep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat ground at raw 100 (1.0 world unit) over an 8x8 grid.
    fn flat_grid() -> HeightGrid {
        HeightGrid::new(8, vec![100; 64])
    }

    fn box_body(at: Vec3, half: f32) -> Body {
        let corners = [
            Vec3::new(-half, -half, -half),
            Vec3::new(half, -half, -half),
            Vec3::new(-half, half, -half),
            Vec3::new(half, half, -half),
            Vec3::new(-half, -half, half),
            Vec3::new(half, -half, half),
            Vec3::new(-half, half, half),
            Vec3::new(half, half, half),
        ];
        Body::new(
            0,
            at,
            corners,
            Vec3::new(2.0 * half, 2.0 * half, 2.0 * half),
        )
    }

    #[test]
    fn a_body_falls_and_settles_on_the_ground() {
        let grid = flat_grid();
        let mut solver = Solver::default();
        solver.bodies.push(box_body(Vec3::new(3.5, 5.0, 3.5), 0.5));
        solver.advance(&grid, 5.0);
        let body = &solver.bodies[0];
        assert!(solver.settled(), "the body sleeps");
        // The ground is at 1.0; the body rests with its corners on it.
        let ground = 1.0_f32;
        let lowest = body
            .corners
            .iter()
            .map(|c| quat_rotate(body.rot, *c))
            .map(|r| body.pos.y + r.y)
            .fold(f32::MAX, f32::min);
        assert!(
            (lowest - ground).abs() < 0.2,
            "rests on the ground, lowest corner {} vs {}",
            lowest,
            ground
        );
        assert!(
            body.pos.y.is_finite() && body.rot.is_finite(),
            "no runaway numbers"
        );
    }

    #[test]
    fn the_same_start_repeats_the_same_motion() {
        let grid = flat_grid();
        let mut a = Solver::default();
        let mut b = Solver::default();
        for solver in [&mut a, &mut b] {
            let mut body = box_body(Vec3::new(3.5, 4.0, 3.5), 0.4);
            body.vel = Vec3::new(0.3, 0.0, -0.2);
            body.angvel = Vec3::new(1.5, 0.4, 0.9);
            solver.bodies.push(body);
        }
        a.advance(&grid, 4.0);
        b.advance(&grid, 4.0);
        let (pa, pb) = (&a.bodies[0].pos, &b.bodies[0].pos);
        assert!((pa.x - pb.x).abs() < 1e-5 && (pa.y - pb.y).abs() < 1e-5);
        assert!((pa.z - pb.z).abs() < 1e-5);
        assert_eq!(a.bodies[0].rot.to_array(), b.bodies[0].rot.to_array());
    }

    #[test]
    fn a_body_never_sinks_under_the_terrain() {
        let grid = flat_grid();
        let mut solver = Solver::default();
        // Dropped fast, corner first: the worst case for the contacts.
        let mut body = box_body(Vec3::new(3.5, 3.0, 3.5), 0.6);
        body.vel = Vec3::new(0.0, -8.0, 0.0);
        body.angvel = Vec3::new(6.0, 3.0, 5.0);
        solver.bodies.push(body);
        for _ in 0..600 {
            solver.advance(&grid, solver.time + SUBSTEP);
            let body = &solver.bodies[0];
            for c in &body.corners {
                let r = quat_rotate(body.rot, *c);
                let p = body.pos + r;
                assert!(
                    p.y > grid.world_height(p.x, p.z) - 0.35,
                    "a corner sank through the ground"
                );
            }
            if solver.settled() {
                break;
            }
        }
    }

    #[test]
    fn frozen_bodies_do_not_move() {
        let grid = flat_grid();
        let mut solver = Solver::default();
        let mut body = box_body(Vec3::new(3.5, 0.9, 3.5), 0.5);
        body.freeze();
        solver.bodies.push(body);
        solver.advance(&grid, 2.0);
        assert_eq!(solver.bodies[0].pos, Vec3::new(3.5, 0.9, 3.5));
    }

    /// Developer timing (`cargo test -p sf-render --release -- --ignored --nocapture bench_ten`):
    /// the CPU cost of ten collapses of 100 pieces each at 60 frames a second, the solver and
    /// the posing of 6000 vertices each, per frame.
    #[test]
    #[ignore = "bench: prints the milliseconds of ten collapses per frame"]
    fn bench_ten_collapses_per_frame() {
        let grid = HeightGrid::new(64, vec![100; 64 * 64]);
        let mut solvers: Vec<Solver> = (0..10)
            .map(|k| {
                let mut s = Solver::default();
                for n in 0..100u16 {
                    let at = Vec3::new(
                        20.0 + (n % 10) as f32 * 0.8 + k as f32,
                        3.0 + (n / 10) as f32 * 0.6,
                        20.0 + (n % 7) as f32 * 0.7,
                    );
                    let mut b = box_body(at, 0.4);
                    b.vel = Vec3::new(
                        ((n % 5) as f32 - 2.0) * 0.8,
                        2.0,
                        ((n % 3) as f32 - 1.0) * 0.8,
                    );
                    s.bodies.push(b);
                }
                s
            })
            .collect();
        let verts: Vec<[f32; 3]> = (0..6000).map(|i| [i as f32 * 0.001, 0.5, 0.2]).collect();
        let mut out = vec![[0.0f32; 3]; 6000];
        let frames = 750; // 12.5 s at 60 fps
        let mut solve_ms = 0.0;
        let mut pose_ms = 0.0;
        let mut worst = 0.0f64;
        for f in 0..frames {
            let t0 = std::time::Instant::now();
            for s in &mut solvers {
                s.advance(&grid, (f + 1) as f32 / 60.0);
            }
            let t1 = std::time::Instant::now();
            // Posing: the awake pieces' vertices (here: every vertex while any body is awake).
            for s in &solvers {
                if s.settled() {
                    continue;
                }
                let b = &s.bodies[0];
                for (o, v) in out.iter_mut().zip(&verts) {
                    let p = quat_rotate(b.rot, Vec3::from_array(*v)) + b.pos;
                    *o = p.to_array();
                }
            }
            let t2 = std::time::Instant::now();
            solve_ms += (t1 - t0).as_secs_f64() * 1000.0;
            pose_ms += (t2 - t1).as_secs_f64() * 1000.0;
            worst = worst.max((t2 - t0).as_secs_f64() * 1000.0);
        }
        let awake: usize = solvers
            .iter()
            .map(|s| s.bodies.iter().filter(|b| !b.asleep).count())
            .sum();
        println!(
            "ten collapses x100 pieces: solver {:.3} ms/frame, posing (upper bound) {:.3} ms/frame, worst frame {:.3} ms, awake at the end {awake} (sum {})",
            solve_ms / frames as f64,
            pose_ms / frames as f64,
            worst,
            out[0][0]
        );
    }
}
