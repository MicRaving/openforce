// SPDX-License-Identifier: GPL-3.0-or-later
//! Which ground traces a frame makes (ours, `docs/spec/TRACES-01.md`): footprints where a drawn
//! foot treads, scorch marks where fire strikes or a burning building falls, blood where a figure
//! is hurt or dies. It reads the drawn figures and the sim's effect records and writes nothing
//! back; the renderer keeps and draws the marks (`sf_render::ground_marks`).

use std::sync::Arc;

use super::*;
use sf_game::effects::kind;
use sf_render::foot_shapes::ShapeBook;
use sf_render::ground_marks::{self as marks, Contact, Laid, Mark, MarkFrame, Shape};
use sf_render::std_camera::CELL_SIZE;

/// The spell lines whose hit is fire (TRACES-01-3).
const FIRE_LINES: [u16; 11] = [1, 13, 73, 134, 147, 159, 170, 202, 204, 234, 239];
/// Prints are made this near the eye, renderer units; the shader fades them out by 80.
const PRINT_REACH: f32 = 85.0;
/// Half a scorch mark's side: a meteor's, and any other fire hit's.
const METEOR_HALF: f32 = 1.7;
const FIRE_HALF: f32 = 0.95;
/// Seconds before fire marks the same spot (a cell and its neighbours) again.
const SCORCH_AGAIN: f32 = 20.0;
const SCORCH_LIFE: f32 = 150.0;
const SPLAT_LIFE: f32 = 60.0;
const POOL_LIFE: f32 = 120.0;
/// Seconds until a falling building's body has sunk: its mark waits under it until then.
const FALL_SECONDS: f32 = 3.0;
/// Walk clips looked at for their foot contacts in one frame at most.
const CONTACTS_A_FRAME: usize = 2;

/// What `Graphic.ShowBlood` allows (EFFECT-02-09, 0x007B0D10): 2 the race's colour, 1 black for
/// everyone, anything else none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blood {
    Race,
    Black,
    None,
}

impl Blood {
    pub fn of(settings: &sf_ui::Settings) -> Blood {
        match settings.int("Graphic", "ShowBlood", 2) {
            2 => Blood::Race,
            1 => Blood::Black,
            _ => Blood::None,
        }
    }

    /// Whether a victim of these race flags bleeds red; `None` for no blood at all.
    pub fn red(self, race_flags: u8) -> Option<bool> {
        match self {
            Blood::Race => Some(race_flags & sf_game::race::flags::RED_BLOOD != 0),
            Blood::Black => Some(false),
            Blood::None => None,
        }
    }
}

/// What the traces remember between frames.
#[derive(Default)]
pub(super) struct Traces {
    /// The clock the marks are born on starts here, seconds of game time; `None` before the first
    /// frame with the switch on.
    origin: Option<f64>,
    /// The newest effect record and the newest blow already looked at.
    effects_seen: u32,
    hurt_seen: u64,
    /// The drawn walk clip of each figure and how far through it the last frame was, 0..1.
    steps: BTreeMap<u16, (ClipKind, f32)>,
    /// Where a model's feet tread in a walk clip, by the shape stamped.
    contacts: BTreeMap<(usize, ClipKind, u8), Arc<Vec<Contact>>>,
    /// Footprint shape by unit and race, from the unit catalog read at load (TRACES-01-10).
    shapes: Option<Arc<ShapeBook>>,
    /// The figures that lived in the last frame.
    alive: BTreeSet<u16>,
    /// The standing buildings that burned in the last frame, and the falling ones known.
    burning: BTreeSet<u16>,
    falling: BTreeSet<u16>,
    scorched: BTreeMap<(u16, u16), f32>,
    /// Ground that moved since the last frame.
    cleared: Vec<[f32; 4]>,
}

impl Traces {
    /// The ground of these cells was moved: the marks on it and just beside it go.
    pub(super) fn ground_moved(&mut self, cells: &[Cell]) {
        let along = |v: fn(&Cell) -> u16| {
            let lo = cells.iter().map(v).min().unwrap_or(0);
            let hi = cells.iter().map(v).max().unwrap_or(0);
            (
                (f32::from(lo) - 1.0) * CELL_SIZE,
                (f32::from(hi) + 1.0) * CELL_SIZE,
            )
        };
        if self.origin.is_some() && !cells.is_empty() {
            let ((x0, x1), (z0, z1)) = (along(|c| c.x), along(|c| c.y));
            self.cleared.push([x0, z0, x1, z1]);
        }
    }

    /// Whether fire may mark `cell` now; notes it when so.
    fn scorches(&mut self, cell: Cell, now: f32) -> bool {
        self.scorched.retain(|_, at| now - *at < SCORCH_AGAIN);
        let near = |c: &(u16, u16)| c.0.abs_diff(cell.x) <= 1 && c.1.abs_diff(cell.y) <= 1;
        if self.scorched.keys().any(near) {
            return false;
        }
        self.scorched.insert((cell.x, cell.y), now);
        true
    }
}

/// `seed` as a number in `lo..=hi`.
fn spread(seed: u8, lo: f32, hi: f32) -> f32 {
    lo + (hi - lo) * f32::from(seed) / 255.0
}

/// How far through its clip a drawn walk went on, from the last share to this one, over the
/// clip's end; 0 when it stood or jumped.
fn walked(from: f32, to: f32) -> f32 {
    let step = (to - from).rem_euclid(1.0);
    if step < 0.5 {
        step
    } else {
        0.0
    }
}

/// A point of the figure's own space, turned to `heading`, renderer `(x, z)`.
fn turned([x, y]: [f32; 2], heading: f32) -> [f32; 2] {
    let (sin, cos) = (heading - sf_render::figure_model::MESH_FORWARD_YAW).sin_cos();
    [x * cos - y * sin, x * sin + y * cos]
}

/// How far from its first death's place a body lies in the death `variant`, in the figure's own
/// space: a carried movie may fall to another side (FIG-JOB-60). Read from the hip at the end.
fn lies_beside(model: &sf_render::FigureModel, variant: u8) -> [f32; 2] {
    if variant == 0 {
        return [0.0; 2];
    }
    let hip = |v: u8| {
        let end = model.variant_duration(ClipKind::Die, v);
        let bones = [sf_render::BoneLookup::Name("Pelvis")];
        let found = model.bone_points_variant(Some((ClipKind::Die, v)), end, &bones);
        found.first().copied().flatten()
    };
    match (hip(0), hip(variant)) {
        (Some(first), Some(own)) => [own[0] - first[0], own[1] - first[1]],
        _ => [0.0; 2],
    }
}

impl Game {
    /// The traces this frame makes. `transforms` are the nodes as they are drawn, the fog's hiding
    /// done; `clock` is the drawn sim tick with its fraction. A figure or a place the player does
    /// not see leaves nothing, whatever the camera (TRACES-01-6).
    pub(super) fn frame_traces(
        &mut self,
        transforms: &[sf_render::math::Mat4],
        clock: f64,
        eye: Vec3,
    ) -> MarkFrame {
        let wipe = MarkFrame {
            reset: true,
            ..MarkFrame::default()
        };
        if !marks::enabled() {
            self.traces = Traces::default();
            return wipe;
        }
        let mut traces = std::mem::take(&mut self.traces);
        let first = traces.origin.is_none();
        let origin = *traces.origin.get_or_insert(clock / 10.0);
        let now = (clock / 10.0 - origin) as f32;
        // The shapes by race come from the unit catalog (the game data), read once.
        let book = traces
            .shapes
            .get_or_insert_with(|| {
                let Some(units) = self.world.units.clone() else {
                    return Arc::new(ShapeBook::default());
                };
                Arc::new(ShapeBook::from_catalog(&units))
            })
            .clone();
        let mut fresh = Vec::new();
        self.trace_figures(&mut traces, &book, transforms, now, eye, &mut fresh);
        self.trace_blows(&mut traces, transforms, now, &mut fresh);
        self.trace_fire(&mut traces, now, &mut fresh);
        if first {
            // What happened before the switch or the game's start leaves nothing.
            fresh.clear();
            traces.scorched.clear();
        }
        let cleared = std::mem::take(&mut traces.cleared);
        self.traces = traces;
        MarkFrame {
            now,
            reset: first,
            fresh,
            cleared,
        }
    }

    fn lay_mark(&self, mark: &Mark, out: &mut Vec<Laid>) {
        let heights = &self.live.heights;
        out.extend(mark.lay(|x, z| sf_render::objects::grid_height_at(heights, x, z)));
    }

    /// Whether the player's side sees this cell now, whatever the camera shows.
    fn trace_seen(&self, cell: Cell) -> bool {
        self.fog_cloak.level(cell) >= sf_game::fog::LIGHT_SHOWS_UNITS
    }

    /// Where a figure is drawn, renderer `(x, z)`; `None` when the player does not see it.
    fn trace_place(
        &self,
        slot: u16,
        node: usize,
        figure: &Figure,
        transforms: &[sf_render::math::Mat4],
    ) -> Option<[f32; 2]> {
        let drawn = transforms.get(node)?;
        let hidden = drawn.0[0][0] == 0.0
            || !self.trace_seen(figure.cell)
            || (figure.owner != self.fog_seat() && self.world.hidden_from_enemies(slot));
        (!hidden).then(|| {
            let at = drawn.transform_point(Vec3::ZERO);
            [at.x, at.z]
        })
    }

    /// Footprints of the walking and pools of the dying.
    fn trace_figures(
        &self,
        traces: &mut Traces,
        book: &ShapeBook,
        transforms: &[sf_render::math::Mat4],
        now: f32,
        eye: Vec3,
        out: &mut Vec<Laid>,
    ) {
        let before = std::mem::take(&mut traces.alive);
        let mut steps = BTreeMap::new();
        let mut looked_at = 0;
        for fig in &self.live.figures {
            let Some(figure) = self.world.figure(fig.index).filter(|f| !f.is_free()) else {
                continue;
            };
            let Some(model) = fig.model.and_then(|m| self.live.models.get(m)) else {
                continue;
            };
            let place = self.trace_place(fig.index, fig.node, figure, transforms);
            // The figure's own size (RENDER-06-VAR): its feet and its stride are that much bigger.
            let size = 1.0 + fig.grow();
            if figure.has_flag(sf_game::figure::figure_flags::DEAD) {
                // A body moves to a cell of its own when Die ends (0x006E87C0): until then it is
                // still among the living here, and the pool is laid where it comes to lie.
                let dying = figure.job.id == sf_game::JobId::DIE;
                if dying && before.contains(&fig.index) {
                    traces.alive.insert(fig.index);
                }
                let place = place.map(|_| {
                    [
                        f32::from(figure.cell.x) * CELL_SIZE,
                        f32::from(figure.cell.y) * CELL_SIZE,
                    ]
                });
                let fell = before.contains(&fig.index) && !dying;
                if let (true, Some(at)) = (fell, place) {
                    // The pool lies where the body comes to lie: thrown by the blow, or in a
                    // carried death. It spreads from the moment the body is down.
                    let corpse = figure.corpse_pose();
                    let drawn = self.poses.get(&fig.index).and_then(|p| p.death);
                    let death = drawn.unwrap_or_else(|| {
                        let count = model.variant_count(ClipKind::Die);
                        sf_render::figure_look::death_of(fig.index, corpse.as_ref(), count)
                    });
                    let heading = self.drawn_heading(fig.index, figure);
                    let aside = turned(lies_beside(model, death).map(|v| v * size), heading);
                    let throw = corpse
                        .filter(|_| self.ragdolls)
                        .map_or([0.0; 2], |c| sf_render::figure_motion::thrown(&c));
                    let at = [at[0] + aside[0] + throw[0], at[1] + aside[1] + throw[1]];
                    let height = model.height() * size;
                    let down = model
                        .clip_variant(ClipKind::Die, death)
                        .map_or(0.0, |(_, m)| {
                            sf_render::figure_motion::FallWindow::of(m).end
                        });
                    self.bleed(Shape::Pool, fig.index, figure, height, at, now + down, out);
                }
                continue;
            }
            traces.alive.insert(fig.index);
            // A figure on a ramp or a platform does not tread the ground.
            let lifted = self
                .motions
                .get(&fig.index)
                .is_some_and(|m| m.work_height().is_some());
            let rooted = self.world.rooted(fig.index);
            let (Some(at), Some((kind, time)), false) = (
                place,
                self.poses.get(&fig.index).and_then(|p| p.clip),
                lifted || sf_render::figure_anim::walking_clip(figure, rooted).is_none(),
            ) else {
                continue;
            };
            let duration = model.clip(kind).map_or(0.0, |(_, c)| c.duration);
            if duration <= 0.0 || (at[0] - eye.x).hypot(at[1] - eye.z) > PRINT_REACH {
                continue;
            }
            let share = (time / duration).rem_euclid(1.0);
            steps.insert(fig.index, (kind, share));
            let Some(&(last_kind, last)) = traces.steps.get(&fig.index) else {
                continue;
            };
            let step = walked(last, share);
            if last_kind != kind || step <= 0.0 {
                continue;
            }
            // The shape of this figure's race (through its body's home race); `None` leaves no
            // print at all (spectre, saurian, spider).
            let Some(shape) = book.shape_of(figure.unit_id, figure.race) else {
                continue;
            };
            let key = (fig.model.unwrap_or(0), kind, shape as u8);
            let contacts = match traces.contacts.get(&key) {
                Some(known) => known.clone(),
                None if looked_at < CONTACTS_A_FRAME => {
                    looked_at += 1;
                    let new = Arc::new(marks::contacts(model, kind, model.height(), shape));
                    traces.contacts.insert(key, new.clone());
                    new
                }
                None => continue,
            };
            let heading = self.drawn_heading(fig.index, figure);
            for contact in contacts.iter() {
                if !marks::passed(contact.phase, last, last + step) {
                    continue;
                }
                let step = turned(contact.at.map(|v| v * size), heading);
                let foot = [at[0] + step[0], at[1] + step[1]];
                let Some(cell) = self.trace_cell(foot) else {
                    continue;
                };
                let soil = self.live.soils.at(cell.x, cell.y);
                let seed = marks::own_seed(u32::from(fig.index), (now * 100.0) as u32);
                let mark = Mark {
                    shape: Shape::Foot,
                    at: foot,
                    heading: heading + spread(seed, -0.09, 0.09),
                    half: contact.half.map(|v| v * size),
                    soil,
                    red: false,
                    seed,
                    strength: soil.unwrap_or(marks::Soil::Snow).footprint_strength(),
                    born: now,
                    life: soil.unwrap_or(marks::Soil::Snow).footprint_life(),
                    // The race's shape, this foot's side.
                    stamp: shape.layer(contact.left) + 1,
                };
                self.lay_mark(&mark, out);
            }
        }
        traces.steps = steps;
    }

    /// The dry cell a renderer `(x, z)` point is on.
    fn trace_cell(&self, at: [f32; 2]) -> Option<Cell> {
        let [x, y] = at.map(|v| (v / CELL_SIZE).round().clamp(0.0, 65_535.0) as u16);
        let cell = Cell::new(x, y);
        (self.world.grid.cell(cell).is_some() && !self.in_water(cell)).then_some(cell)
    }

    /// Drops thrown by the blows since the last frame, one blow in three.
    fn trace_blows(
        &self,
        traces: &mut Traces,
        transforms: &[sf_render::math::Mat4],
        now: f32,
        out: &mut Vec<Laid>,
    ) {
        let seen = traces.hurt_seen;
        for &(slot, landed) in self.hit_fx.iter().filter(|(_, landed)| *landed > seen) {
            traces.hurt_seen = traces.hurt_seen.max(landed);
            if !marks::own_seed(u32::from(slot), landed as u32).is_multiple_of(3) {
                continue;
            }
            let shown = self.live.figures.iter().find(|f| f.index == slot);
            let (Some(fig), Some(figure)) = (shown, self.world.figure(slot)) else {
                continue;
            };
            let height = fig
                .model
                .and_then(|m| self.live.models.get(m))
                .map_or(0.0, sf_render::FigureModel::height)
                * (1.0 + fig.grow());
            if let Some(at) = self.trace_place(slot, fig.node, figure, transforms) {
                self.bleed(Shape::Splat, slot, figure, height, at, now, out);
            }
        }
    }

    /// One mark of blood under or beside a figure of `height`, by the player's blood setting.
    #[allow(clippy::too_many_arguments)]
    /// Blood of `figure` at `at` that begins at `born` on the traces' clock.
    fn bleed(
        &self,
        shape: Shape,
        slot: u16,
        figure: &Figure,
        height: f32,
        at: [f32; 2],
        born: f32,
        out: &mut Vec<Laid>,
    ) {
        let flags = self.world.handlers.spells.race_flags(figure.race);
        let Some(red) = Blood::of(&self.settings).red(flags) else {
            return;
        };
        let moment = (born * 100.0) as u32;
        let seed = |n: u32| marks::own_seed(u32::from(slot) + n * 0x1_0000, moment);
        let (half, away, life) = if shape == Shape::Pool {
            ((height * 0.36).clamp(0.3, 1.5), 0.0, POOL_LIFE)
        } else {
            let half = (height * 0.24).clamp(0.2, 1.1);
            (half, spread(seed(1), 0.1, 0.5), SPLAT_LIFE)
        };
        let half = half * spread(seed(2), 0.8, 1.05);
        let turn = spread(seed(3), 0.0, std::f32::consts::TAU);
        let at = [at[0] + away * turn.cos(), at[1] + away * turn.sin()];
        if self.trace_cell(at).is_none() {
            return;
        }
        let mark = Mark {
            shape,
            at,
            heading: turn,
            half: [half, half],
            soil: None,
            red,
            seed: seed(4),
            strength: 1.0,
            born,
            life,
            stamp: 0,
        };
        self.lay_mark(&mark, out);
    }

    /// Scorch marks: the fire hits since the last frame, and the buildings that burned and fall.
    fn trace_fire(&self, traces: &mut Traces, now: f32, out: &mut Vec<Laid>) {
        let mut found: Vec<([f32; 2], f32, f32)> = Vec::new();
        let place = |c: Cell| [f32::from(c.x) * CELL_SIZE, f32::from(c.y) * CELL_SIZE];
        let seen = traces.effects_seen;
        for (key, record) in self.world.visual_effects.iter().filter(|(k, _)| *k > seen) {
            traces.effects_seen = traces.effects_seen.max(key);
            let half = match record.kind {
                kind::METEOR_HIT => METEOR_HALF,
                kind::SPELL_HIT_WORLD | kind::SPELL_HIT_TARGET => FIRE_HALF,
                _ => continue,
            };
            if !FIRE_LINES.contains(&record.line) {
                continue;
            }
            let cell = self.world.effect_cell(record.target);
            if let Some(cell) = cell.filter(|c| self.trace_seen(*c)) {
                if self.trace_cell(place(cell)).is_some() && traces.scorches(cell, now) {
                    found.push((place(cell), half, now));
                }
            }
        }
        let falling: BTreeSet<u16> = self.world.rts.falling.keys().copied().collect();
        for id in falling.difference(&traces.falling) {
            let Some(r) = self.world.rts.records.get(id) else {
                continue;
            };
            if !traces.burning.contains(id) || !self.trace_seen(r.cell) {
                continue;
            }
            let cells = self.ground_of_building(r.kind, r.cell, r.angle);
            let n = cells.len().max(1) as f32;
            let mean = |v: fn(&Cell) -> u16| {
                cells.iter().map(|c| f32::from(v(c))).sum::<f32>() / n * CELL_SIZE
            };
            let at = if cells.is_empty() {
                place(r.cell)
            } else {
                [mean(|c| c.x), mean(|c| c.y)]
            };
            let half = (n.sqrt() * CELL_SIZE * 0.62).clamp(1.5, marks::MAX_SCORCH_HALF);
            found.push((at, half, now + FALL_SECONDS));
        }
        traces.burning = self
            .world
            .rts
            .records
            .iter()
            .filter(|(id, r)| {
                !falling.contains(*id)
                    && r.is_complete()
                    && sf_render::building_effects::burning_power(r.health, r.life_max).is_some()
            })
            .map(|(id, _)| *id)
            .collect();
        traces.falling = falling;
        for (at, half, born) in found {
            let seed = marks::own_seed((at[0] * 10.0) as u32, (at[1] * 10.0) as u32);
            let mark = Mark {
                shape: Shape::Scorch,
                at,
                heading: spread(seed, 0.0, std::f32::consts::TAU),
                half: [half, half],
                soil: None,
                red: false,
                seed,
                strength: 0.95,
                born,
                life: SCORCH_LIFE,
                stamp: 0,
            };
            self.lay_mark(&mark, out);
        }
    }

    /// The cells a building of `kind` stands on.
    pub(super) fn ground_of_building(&self, kind: u8, at: Cell, angle: u16) -> Vec<Cell> {
        let side = i32::from(self.world.grid.size());
        let shapes = self.world.rts.footprints.as_ref();
        shapes
            .and_then(|c| c.buildings.get(&kind).filter(|s| s.valid))
            .map(|shape| {
                shape
                    .mask(angle)
                    .cells()
                    .filter(|(_, _, bits)| bits & 3 != 0)
                    .filter_map(|(dx, dy, _)| {
                        let (x, y) = (i32::from(at.x) + dx, i32::from(at.y) + dy);
                        ((0..side).contains(&x) && (0..side).contains(&y))
                            .then(|| Cell::new(x as u16, y as u16))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// 0x007B0D10: 2 is the race's own colour and the default, 1 is black for every victim, and
    /// any other number is no blood.
    #[test]
    fn the_blood_follows_the_games_own_setting() {
        let red = sf_game::race::flags::RED_BLOOD;
        let mut s = sf_ui::Settings::defaults();
        assert_eq!(Blood::of(&s), Blood::Race);
        assert_eq!(Blood::Race.red(red), Some(true));
        assert_eq!(Blood::Race.red(0), Some(false));
        s.set("Graphic", "ShowBlood", 1);
        assert_eq!(Blood::of(&s).red(red), Some(false));
        s.set("Graphic", "ShowBlood", 0);
        assert_eq!(Blood::of(&s).red(red), None);
    }

    #[test]
    fn a_point_beside_the_figure_turns_with_it() {
        let ahead = sf_render::figure_model::MESH_FORWARD_YAW;
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-5;
        assert!(near(turned([0.3, -0.2], ahead), [0.3, -0.2]));
        let quarter = turned([1.0, 0.0], ahead + std::f32::consts::FRAC_PI_2);
        assert!(near(quarter, [0.0, 1.0]), "{quarter:?}");
    }

    #[test]
    fn a_walk_goes_on_over_its_clips_end_and_a_jump_does_not() {
        assert!((walked(0.9, 0.1) - 0.2).abs() < 1e-5);
        assert!((walked(0.2, 0.3) - 0.1).abs() < 1e-5);
        assert_eq!(walked(0.3, 0.3), 0.0);
        assert_eq!(walked(0.5, 0.4), 0.0, "backwards");
    }

    #[test]
    fn fire_marks_a_spot_once_in_a_while() {
        let mut t = Traces::default();
        assert!(t.scorches(Cell::new(10, 10), 0.0));
        assert!(!t.scorches(Cell::new(11, 9), 1.0));
        assert!(t.scorches(Cell::new(13, 10), 1.0));
        assert!(t.scorches(Cell::new(10, 10), SCORCH_AGAIN + 1.0));
    }

    #[test]
    fn moved_ground_clears_its_cells_and_the_ring_around_them() {
        let mut t = Traces::default();
        t.ground_moved(&[Cell::new(4, 5)]);
        assert!(t.cleared.is_empty(), "nothing is drawn yet");
        t.origin = Some(0.0);
        t.ground_moved(&[Cell::new(4, 5), Cell::new(6, 5)]);
        let c = CELL_SIZE;
        assert_eq!(t.cleared, [[3.0 * c, 4.0 * c, 7.0 * c, 6.0 * c]]);
    }
}
