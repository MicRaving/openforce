// SPDX-License-Identifier: GPL-3.0-or-later
//! The camera: zoom, look, third-person walking and the scripted cutscene view.

use super::*;
use sf_game::Command;
use sf_render::figure_motion::{Pace, SteadyPace};

/// Third person: how many cells ahead a held walk key aims the hero (draft).
pub(super) const WALK_AHEAD_CELLS: f32 = 3.0;

/// The slight angle a close-up walk steers off a blocked direction while it rounds an obstacle
/// (ours, the owner's round-33 finding). Past half a radian the leg's first rounded sample
/// clears a trunk adjacent to the walker, and the veer still reads as a slide, not a turn.
const WALK_EVADE_ANGLE: f32 = 0.6;

/// Why a leg line's march stopped short (ours): the whole window was open, an obstacle stands
/// on the line (steer around it), or the line ran off the map (the world ends there - no steer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Open,
    Obstacle,
    Rim,
}

/// The view's travel direction turned by the steer angle to `side` (left = true) (ours).
fn steer_dir(view: [f32; 2], side: bool) -> [f32; 2] {
    steer_dir_by(view, side, WALK_EVADE_ANGLE)
}

/// The view's travel direction turned by `angle` radians to `side` (left = true) (ours).
fn steer_dir_by(view: [f32; 2], side: bool, angle: f32) -> [f32; 2] {
    let (sa, ca) = angle.sin_cos();
    let (sx, cx) = if side { (sa, ca) } else { (-sa, ca) };
    [view[0] * cx - view[1] * sx, view[0] * sx + view[1] * cx]
}

/// How far to either side of a wide obstacle's contact point the walk looks for the obstacle's
/// edge before it gives up and stands (cells, ours, r68).
const DETOUR_REACH: f32 = 6.0;

/// The angle off the view a slide along a wide obstacle aims at (ours, r68): a quarter turn, along
/// the obstacle's face. Any lean toward the view samples the obstacle's own row and finds no aim.
const DETOUR_SLIDE_ANGLE: f32 = std::f32::consts::FRAC_PI_2;

#[cfg(test)]
#[path = "camera_tests.rs"]
mod detour_tests;

/// How close to the blocked sample (cells along the walk's line) the contact is that starts the
/// steer (ours): the walker has arrived at the obstruction, not merely seen it.
const WALK_EVADE_CONTACT: f32 = 1.0;

/// How far off a walk's line the drawn body may be and still be put back on it (cells). One leg
/// spans [`WALK_AHEAD_CELLS`] cells and the planner's staircase along the line can put its
/// lateral step at either end, so the residual is at most half a leg; past that the walk is not
/// following the line any more (the planner rounds a figure, the step check steps aside) and the
/// body is drawn where the sim put it.
const WALK_LINE_REACH: f32 = WALK_AHEAD_CELLS * 0.5;

/// Two legs whose view directions agree this closely are drawn on one line: a held walk key
/// orders a new leg every few cells, and the body must not step sideways on the seam (about
/// 1.8 degrees).
const WALK_LINE_SAME: f32 = 0.9995;

/// The straight line a close-up walk is drawn on (ours; the engine walks the avatar directly,
/// CAM-01-14). The order still names a cell and the step check still owns every step: only the
/// drawn body is placed on the line the order was issued along, so the hero travels exactly
/// along the view's forward instead of along the curve through its cell staircase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WalkGuide {
    /// Where the body was drawn when the line began, in cells.
    origin: [f32; 2],
    /// The view's horizontal forward then, a unit vector in cells.
    dir: [f32; 2],
    /// The cell the order aims at: the line belongs to that leg and no other order.
    goal: Cell,
}

impl WalkGuide {
    /// The point of the line nearest `at`: where the line wants the drawn body (cells). A point
    /// further off than [`WALK_LINE_REACH`] is left alone, so a detour is never drawn across
    /// refused ground. The body does not go there at once: [`WalkPull`] takes it.
    pub(super) fn project(self, at: [f32; 2]) -> [f32; 2] {
        let (dx, dy) = (at[0] - self.origin[0], at[1] - self.origin[1]);
        let along = dx * self.dir[0] + dy * self.dir[1];
        let off = (dx * self.dir[1] - dy * self.dir[0]).abs();
        if off > WALK_LINE_REACH {
            return at;
        }
        [
            self.origin[0] + self.dir[0] * along,
            self.origin[1] + self.dir[1] * along,
        ]
    }

    /// The line's direction and the cell it aims at (the walk probe).
    pub(super) fn parts(self) -> ([f32; 2], (u16, u16)) {
        (self.dir, (self.goal.x, self.goal.y))
    }

    /// How far a point is from the line (cells).
    fn off_line(self, at: [f32; 2]) -> f32 {
        let (dx, dy) = (at[0] - self.origin[0], at[1] - self.origin[1]);
        (dx * self.dir[1] - dy * self.dir[0]).abs()
    }
}

/// Whether the walk the figure is under way to is the one to `goal`: the order that waits to be
/// switched in when there is one (the steer's new leg on the tick it was given, or a click that
/// replaces the walk), else the running job.
fn walks_to(me: &Figure, goal: Cell) -> bool {
    let pending = me.next_job.flags & sf_game::job::job_flags::MANUAL_JOB_CHANGE != 0;
    let job = if pending { &me.next_job } else { &me.job };
    job.id == sf_game::JobId::GOTO && job.walk_to == (goal.x, goal.y)
}

/// How far off its curve the line may still want the body per cell a walk has left to its end
/// (ours): under [`WALK_PULL_RATE`], so the body gets back as fast as this asks.
const WALK_END_PULL: f32 = 0.5;

/// The cells of ground the motion curve still covers in the step in progress, at least: the
/// curve moves on each tick but the one that ends the step. A walker that waits covers none.
fn step_left(me: &Figure) -> f32 {
    if me.has_flag(figure_flags::WALK_JOB_WAIT) {
        return 0.0;
    }
    f32::from(me.countdown.saturating_sub(1)) / f32::from(me.anim_length.max(1))
}

/// The cells a walk has left to its target, at least; 0 when the figure does not walk to one.
fn walk_left(me: &Figure) -> f32 {
    if me.job.id != sf_game::JobId::GOTO {
        return 0.0;
    }
    let cells = me
        .cell
        .x
        .abs_diff(me.job.walk_to.0)
        .max(me.cell.y.abs_diff(me.job.walk_to.1));
    f32::from(cells) + step_left(me)
}

/// The steady pace of the close-up's avatar (CAM-01-17) while it walks to a target and no other
/// order waits (a released key's Stop does). `open` is a held key's walk whose way ahead is not
/// closed: its aim moves on, so it has no end.
pub(super) fn steady_pace(me: &Figure, open: bool) -> Option<Pace> {
    let walks = me.job.id == sf_game::JobId::GOTO
        && me.next_job.flags & sf_game::job::job_flags::MANUAL_JOB_CHANGE == 0;
    walks.then(|| Pace {
        run: me.job.flags & sf_game::job::job_flags::RUN_MODE != 0,
        left: if open { f32::INFINITY } else { walk_left(me) },
    })
}

/// What a walk that is about to end at its target wants of the line's `wanted` point: no
/// further from the curve than the walk's remaining ground allows, so the offset is used up on
/// the way and is gone where the avatar stands.
pub(super) fn near_the_end(me: &Figure, curve: [f32; 2], wanted: [f32; 2]) -> [f32; 2] {
    let left = walk_left(me);
    let (dx, dy) = (wanted[0] - curve[0], wanted[1] - curve[1]);
    let (off, allowed) = (dx.hypot(dy), WALK_END_PULL * left);
    if off <= allowed {
        return wanted;
    }
    [curve[0] + dx * allowed / off, curve[1] + dy * allowed / off]
}

/// How fast the drawn body's offset from its motion curve may change, per cell the curve moves
/// (ours). A walk along its line needs the sine of the curve's angle to the line, at most that of
/// the 45 degrees between two step directions, so the line is followed exactly.
const WALK_PULL_RATE: f32 = 0.75;

/// The avatar's drawn offset from its motion curve (ours, CAM-01-14). The walk line wants the
/// body on its projection, and wants it back on the curve when a steer begins, the key comes up
/// or the walk leaves the line's reach. Taken at once, each of those was a sideways jump of up to
/// 1.5 cells. The offset instead moves toward what is wanted by at most [`WALK_PULL_RATE`] of the
/// ground the curve covers: the body never moves sideways by itself, and a body that stands stays
/// where it is drawn - after a released key up to a cell off its curve, until it walks again. A
/// walk that ends by itself (a wall, the rim, a click's target) uses the offset up on the way.
#[derive(Clone, Debug, Default)]
pub(super) struct WalkPull {
    /// The curve's point at the last frame (cells); `None` after the avatar was placed.
    curve: Option<[f32; 2]>,
    /// The walk line's point minus the curve (cells).
    offset: [f32; 2],
    /// The ground the curve moved in the last [`WalkPull::follow`] (cells).
    moved: f32,
    /// The steady pace the body follows that point at (CAM-01-17), and how far from it the body
    /// is drawn for that (cells).
    pace: SteadyPace,
    behind: [f32; 2],
    /// The point the last frame drew the body at (cells).
    body: Option<[f32; 2]>,
    /// The heading the close-up draws the avatar with (radians); `None` before the first frame of
    /// the close-up.
    facing: Option<f32>,
}

/// The body's most ground per cell of the curve while an offset is given up with no line to go to
/// (ours): straight sideways it is [`WALK_PULL_RATE`], from behind a quarter more pace, no rush.
const WALK_UNHURRIED: f32 = 1.25;

/// The part of an offset's `change` a frame may take while the curve moves by `step`, so the body
/// covers no more than [`WALK_UNHURRIED`] times that ground.
fn unhurried(step: [f32; 2], change: [f32; 2]) -> f32 {
    let a = change[0] * change[0] + change[1] * change[1];
    let b = step[0] * change[0] + step[1] * change[1];
    let c = (step[0] * step[0] + step[1] * step[1]) * (WALK_UNHURRIED * WALK_UNHURRIED - 1.0);
    if a <= f32::EPSILON {
        return 1.0;
    }
    (((b * b + a * c).sqrt() - b) / a).clamp(0.0, 1.0)
}

impl WalkPull {
    /// This frame's drawn heading of the close-up's avatar, turning toward `wanted` at the
    /// engine's turn rate (`turn_toward`, 0x007DA8A0). The walk's view line and the motion's own
    /// heading swap at a steer, a key release or a stop; taken at once that turned the avatar,
    /// and the pivot that hangs 0.22 behind its facing, by up to a right angle in one frame.
    pub(super) fn face(&mut self, wanted: f32, dt: f32) -> f32 {
        let heading = match self.facing {
            Some(from) if dt > 0.0 => sf_render::figure_motion::turn_toward(from, wanted, dt),
            Some(from) => from,
            None => wanted,
        };
        self.facing = Some(heading);
        heading
    }

    /// The heading the last frame drew the close-up's avatar with.
    pub(super) fn facing(&self) -> Option<f32> {
        self.facing
    }

    /// Outside the close-up the motion draws the facing.
    pub(super) fn forget_facing(&mut self) {
        self.facing = None;
    }

    /// This frame's drawn point, the curve being at `curve` and the walk line wanting `wanted`.
    pub(super) fn follow(&mut self, curve: [f32; 2], wanted: [f32; 2]) -> [f32; 2] {
        let want = [wanted[0] - curve[0], wanted[1] - curve[1]];
        let step = self
            .curve
            .map_or([0.0; 2], |last| [curve[0] - last[0], curve[1] - last[1]]);
        let moved = self
            .curve
            .map(|_| step[0].hypot(step[1]))
            // A figure the sim placed elsewhere is not walking there.
            .filter(|moved| *moved <= sf_render::figure_motion::TELEPORT);
        self.curve = Some(curve);
        self.moved = moved.unwrap_or(0.0);
        match moved {
            Some(moved) => {
                let change = [want[0] - self.offset[0], want[1] - self.offset[1]];
                let (len, limit) = (change[0].hypot(change[1]), WALK_PULL_RATE * moved);
                let mut part = if len <= limit { 1.0 } else { limit / len };
                if wanted == curve {
                    part = part.min(unhurried(step, change));
                }
                self.offset[0] += change[0] * part;
                self.offset[1] += change[1] * part;
            }
            None => self.offset = want,
        }
        [curve[0] + self.offset[0], curve[1] + self.offset[1]]
    }

    /// The steady pace is over (a released key, another order, another view): what the body is
    /// behind is part of its offset from now on, which only shrinks and only while the avatar walks.
    /// Called before [`WalkPull::follow`].
    pub(super) fn end_pace(&mut self) {
        self.offset[0] += self.behind[0];
        self.offset[1] += self.behind[1];
        self.behind = [0.0; 2];
        self.pace = SteadyPace::default();
    }

    /// The point this frame draws the body at: the walk's point `head` ([`WalkPull::follow`]) at the
    /// steady `pace` and on the walk's `line`, `ticks` after the last frame.
    pub(super) fn paced(
        &mut self,
        head: [f32; 2],
        ticks: f32,
        pace: Pace,
        line: Option<WalkGuide>,
    ) -> [f32; 2] {
        let mut at = self.pace.step(head, self.moved, ticks, pace);
        if let Some(line) = line {
            at = self.pace.bend(|p| line.project(p));
        }
        self.behind = [at[0] - head[0], at[1] - head[1]];
        at
    }

    /// The body is drawn at `at`: the ground it covered since the last frame (cells).
    pub(super) fn covered(&mut self, at: [f32; 2]) -> f32 {
        let last = self.body.replace(at).unwrap_or(at);
        (at[0] - last[0]).hypot(at[1] - last[1])
    }

    /// How far off its curve the body is drawn (cells).
    pub(super) fn length(&self) -> f32 {
        let [x, y] = self.apply([0.0, 0.0]);
        x.hypot(y)
    }

    /// The drawn point of the curve's point `at` as the last frame left the offset.
    fn apply(&self, at: [f32; 2]) -> [f32; 2] {
        [
            at[0] + self.offset[0] + self.behind[0],
            at[1] + self.offset[1] + self.behind[1],
        ]
    }
}

/// A walk line as the probes read it: origin and direction (cells), and the cell it aims at.
pub type WalkLine = ([f32; 2], [f32; 2], (u16, u16));

/// A drawn step of more than this in one tick (cells) is a jump: the run covers about a quarter
/// cell a tick, a diagonal of its curve about a third. So is a step of more than
/// `1 + WALK_PULL_RATE` times what the motion curve moved in that tick.
const DRAWN_JUMP: f32 = 0.6;

/// The drawn hero's steps, sampled on each tick's first frame (the scenario probes
/// `hero.drawn_step`, `hero.drawn_step_max` and `hero.drawn_jumps`).
#[derive(Clone, Copy, Debug, Default)]
pub struct DrawnSteps {
    /// The tick, the drawn point and the motion curve's point of the last sample (cells).
    last: Option<(u64, [f32; 2], [f32; 2])>,
    /// The step of the last sample, the largest one, and how many were jumps.
    pub step: f32,
    pub max: f32,
    pub jumps: u32,
}

impl DrawnSteps {
    /// Whether the drawn body moving `step` cells while its curve moved `walked` is a jump. A
    /// curve that moved more than a walk step in one tick did not walk there: the drawing snapped
    /// it onto its cell off a fight or a cast job (FIG-JOB-T7, "anything else stands on its cell"),
    /// so the step is held only to the share of the curve that the pull may add.
    pub(super) fn is_jump(step: f32, walked: f32) -> bool {
        let added = step > (1.0 + WALK_PULL_RATE) * walked + 2e-3;
        let walked = walked <= DRAWN_JUMP && step > DRAWN_JUMP;
        added || walked
    }

    pub(super) fn sample(&mut self, tick: u64, drawn: [f32; 2], curve: [f32; 2]) {
        if self.last.is_some_and(|(t, _, _)| t == tick) {
            return;
        }
        if let Some((t, p, c)) = self.last {
            // A figure the sim placed elsewhere (a teleport, a scenario's `hero_at`) and a
            // gap of several ticks (a skipped cutscene) are not steps of a walk.
            let walked = (curve[0] - c[0]).hypot(curve[1] - c[1]);
            if tick == t + 1 && walked <= sf_render::figure_motion::TELEPORT {
                self.step = (drawn[0] - p[0]).hypot(drawn[1] - p[1]);
                self.max = self.max.max(self.step);
                self.jumps += u32::from(Self::is_jump(self.step, walked));
            } else {
                self.step = 0.0;
            }
        }
        self.last = Some((tick, drawn, curve));
    }
}

/// How far (world units) a standard camera's focus may be from the avatar when a cutscene
/// begins before it is brought back (about one screen at the widest zoom).
const CUTSCENE_FRAMING_REACH: f32 = 45.0;

/// Two decimals, for the scenario probe's height comparisons (a scenario has no tolerance).
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

impl Game {
    /// Whether a scripted cutscene camera owns the view now (the scenario probe and tests).
    pub fn cutscene_camera_active(&self) -> bool {
        self.director.scripted()
    }

    /// The cutscene or dialog camera's eye and forward right now (smoke reports).
    pub fn directed_pose(&mut self) -> Option<([f32; 3], [f32; 3])> {
        self.directed_view()
            .map(|v| (v.eye.to_array(), v.forward.to_array()))
    }

    /// The dialog camera's last shot, for the scenario probe (DIALOG-01-20): whether the
    /// countershot option is on, the side of the shot, the eye and whether it is gliding. Round
    /// 25 (UIG-19) adds the shot's heights: the drawn eye's height above the listener's ground,
    /// the drawn aim's height above the figure the shot aims at, and the two figures' head-bone
    /// heights the shot was built from.
    pub fn dialog_shot_probe(&self) -> serde_json::Value {
        let open = self.ui.as_ref().is_some_and(GameUi::dialog_open);
        let shot = self.dialog_shots.last().filter(|_| open);
        let hero_ground = self.anchor(0);
        let npc = self.ui.as_ref().and_then(GameUi::dialog_npc);
        let talker_ground = npc.and_then(|slot| {
            let id = self.figure(slot)?.npc_id;
            self.anchor(i32::try_from(id).ok()?)
        });
        let head_hero = self
            .head_height(self.hero)
            .unwrap_or(sf_render::cutscene_camera::dialog_shot::HERO_HEAD);
        let head_talker = npc
            .and_then(|slot| self.head_height(slot))
            .unwrap_or(sf_render::cutscene_camera::dialog_shot::NPC_HEAD);
        // The figure the shot on screen aims at: the countershot stands over the talker and aims
        // at the hero, the original's shot the other way round.
        let counter = shot.is_some_and(|(side, _, _)| side == dialog_cam::Side::Talker);
        let (aim_point, aim_head) = if counter {
            (hero_ground, head_hero)
        } else {
            (talker_ground, head_talker)
        };
        // The aim's height read off the drawn shot: the eye plus the forward to the aimed-at
        // figure's own column (x, else y) minus that figure's ground.
        let aim_height = shot.zip(aim_point).map(|((_, pose, _), target)| {
            let (eye, fwd) = pose;
            let (ex, ey, ez) = (f64::from(eye.x), f64::from(eye.y), f64::from(eye.z));
            let reach = if f64::from(fwd.x).abs() >= f64::from(fwd.y).abs() {
                (target[0] - ex) / f64::from(fwd.x)
            } else {
                (target[1] - ey) / f64::from(fwd.y)
            };
            ez + f64::from(fwd.z) * reach - target[2]
        });
        serde_json::json!({
            "countershot": dialog_cam::countershot(),
            "side": shot.map(|(s, _, _)| format!("{s:?}")),
            "eye": shot.map(|(_, p, _)| p.0.to_array()),
            "eye_height": shot
                .zip(hero_ground)
                .map(|((_, p, _), g)| round2(f64::from(p.0.z) - g[2])),
            "aim_height": aim_height.map(round2),
            "aim_head": open.then_some(round2(aim_head)),
            "head_hero": open.then_some(round2(head_hero)),
            "head_talker": open.then_some(round2(head_talker)),
            "gliding": shot.is_some_and(|(_, _, g)| g),
        })
    }

    /// The figure the dialog camera's current shot stands over (round 47, talk-r47 item 1):
    /// its body is not drawn — the two bottom portraits show the two speakers, and the
    /// listener's own body would loom over the dialog panel (the owner's "overlapping avatar
    /// portrait"). The still shot (the option off) hides the hero, as the original's one shot
    /// over the hero's shoulder does; the countershot hides whoever's shoulder the camera is
    /// on, so every cut looks past a hidden listener at a visible speaker. `None` when no
    /// dialog runs or the shot aims at a speakerless object.
    pub(super) fn dialog_listener_hidden(&self) -> Option<u16> {
        if !self.ui.as_ref().is_some_and(GameUi::dialog_open) {
            return None;
        }
        let npc = self.ui.as_ref().and_then(GameUi::dialog_npc);
        match self.dialog_shots.last().map(|(side, _, _)| side) {
            Some(dialog_cam::Side::Talker) => npc,
            _ => Some(self.hero),
        }
    }

    /// Whether a cutscene runs (its camera or its screen).
    pub fn in_cutscene(&self) -> bool {
        self.director.scripted() || self.ui.as_ref().is_some_and(GameUi::in_cutscene)
    }

    /// A figure's ground position in world units by script id (0 = the avatar).
    pub(super) fn anchor(&self, id: i32) -> Option<[f64; 3]> {
        let slot = if id == 0 {
            Some(self.hero)
        } else {
            self.world.find_npc(u32::try_from(id).ok()?)
        }?;
        // A script looks at the figure's ground position: its cell (x 1.4 world units) and the
        // terrain height there, never the sub-cell point the drawing curve shows
        // (CUTSCENE-01-06). The cell is always known, so a figure that is not drawn yet (a
        // cutscene at load, a spawned speaker) still gives the camera its target.
        let f = self.figure(slot)?;
        let (x, y) = (
            f32::from(f.cell.x) * sf_render::std_camera::CELL_SIZE,
            f32::from(f.cell.y) * sf_render::std_camera::CELL_SIZE,
        );
        let z = self.live.heights.world_height(x, y);
        Some([f64::from(x), f64::from(y), f64::from(z)])
    }

    /// A figure's head-bone height above its own feet (round 25, UIG-19): the dialog shot's
    /// height source. The engine lifts the eye to the listener's `Head` matrix node
    /// (0x007E9BA0 -> 0x0086E120 with node 3) and aims at the talker's ground + its `Head`
    /// (the mode's vtable getter 0x007E6630); ours reads the same bone of the figure's live
    /// model in its bind pose (`FigureModel::bone_points`, the stable height a shot built once
    /// is held at). `None` for a figure with no model yet (not drawn, or a map object).
    pub fn head_height(&self, slot: u16) -> Option<f64> {
        let model = crate::ingame::bustanim::model_of(&self.live, slot)?;
        let points = model.bone_points(None, 0.0, &[sf_render::BoneLookup::Name("Head")]);
        let head = (*points.first()?)?;
        Some(f64::from(head[2]))
    }

    /// The first frame after a dialog: the player's camera comes back as the engine's does, from
    /// the entry step to its own (DIALOG-01-09).
    pub(super) fn leave_dialog_camera(&mut self) {
        if self.ui.as_ref().is_some_and(GameUi::dialog_open) {
            return;
        }
        if let Some((eye, forward)) = self.dialog_eye.take() {
            self.camera
                .return_from_dialog(&self.live.heights, eye, forward);
        }
    }

    /// The cutscene or dialog camera's view this frame, when one owns it.
    pub(super) fn directed_view(&mut self) -> Option<View> {
        let (eye, forward, view_angles) = if self.director.scripted() {
            let (tick, alpha) = (self.sim_tick(), self.fixed.alpha());
            let anchors: BTreeMap<i32, [f64; 3]> = self
                .director_anchors()
                .into_iter()
                .filter_map(|id| self.anchor(id).map(|p| (id, p)))
                .collect();
            // The followed figure's aim glides between its cells (round 41, CUTSCENE-01-19).
            let anchors = self.director.smooth_anchors(tick, alpha, &anchors);
            let (eye, forward) = self
                .director
                .scripted_view(tick, alpha, &|id| anchors.get(&id).copied())?;
            // The program's `SetViewAngles` lens (0x007E9CC0, CAM-01-08), applied to the shot.
            (eye, forward, self.director.view_angles())
        } else {
            let listener = self.anchor(0)?;
            let listener_head = self
                .head_height(self.hero)
                .unwrap_or(sf_render::cutscene_camera::dialog_shot::HERO_HEAD);
            let (talker, talker_head) =
                if let Some(npc) = self.ui.as_ref().and_then(GameUi::dialog_npc) {
                    let id = self.figure(npc).map(|f| f.npc_id)?;
                    (
                        self.anchor(i32::try_from(id).ok()?)?,
                        self.head_height(npc)
                            .unwrap_or(sf_render::cutscene_camera::dialog_shot::NPC_HEAD),
                    )
                } else {
                    // A scripted map object talks like a figure: the same shot at its ground
                    // cell, at the reference talker's head (an object has no model to measure).
                    let (cx, cy) = self.ui.as_ref().and_then(GameUi::dialog_object_cell)?;
                    let (x, y) = (
                        f32::from(cx) * sf_render::std_camera::CELL_SIZE,
                        f32::from(cy) * sf_render::std_camera::CELL_SIZE,
                    );
                    let z = self.live.heights.world_height(x, y);
                    (
                        [f64::from(x), f64::from(y), f64::from(z)],
                        sf_render::cutscene_camera::dialog_shot::NPC_HEAD,
                    )
                };
            // The original's one shot (over the hero's shoulder at the talker) and the
            // countershot for the option that cuts to the speaker's listener (DIALOG-01-20).
            // Each aims at its own talker's head bone (round 25, UIG-19).
            let original = CameraDirector::dialog_view_sized(listener, talker, talker_head)?;
            self.dialog_eye = Some(original);
            let counter = CameraDirector::dialog_view_sized(talker, listener, listener_head);
            let hero_speaks = self
                .ui
                .as_ref()
                .and_then(GameUi::dialog_view)
                .and_then(|v| v.speaker)
                .map(|s| s == sf_ui::Speaker::Hero);
            let now = self.sim_tick() as f64 + f64::from(self.fixed.alpha());
            let (eye, forward) = self.dialog_shots.pose(now, hero_speaks, original, counter);
            // The dialog shot keeps the standard lens: only the scripted camera sets angles.
            (eye, forward, None)
        };
        let right = forward
            .cross(Vec3::new(0.0, 0.0, 1.0))
            .normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let up = right.cross(forward).normalize_or(Vec3::new(0.0, 0.0, 1.0));
        Some(View {
            eye,
            forward,
            right,
            up,
            view_angles,
        })
    }

    /// The script ids a cutscene camera may look at: the avatar and every scripted figure.
    pub(super) fn director_anchors(&self) -> Vec<i32> {
        let mut ids = vec![0];
        ids.extend(
            self.world
                .figures()
                .filter(|(_, f)| f.npc_id != 0 && !f.is_free())
                .filter_map(|(_, f)| i32::try_from(f.npc_id).ok()),
        );
        ids
    }

    /// The hero's place and facing, for the camera hand-over (CAM-01-11).
    pub(super) fn hero_pose(&self) -> Option<HeroPose> {
        let f = self.figure(self.hero)?;
        let (dx, dy) = f.direction.delta();
        Some(HeroPose {
            position: [
                f32::from(f.cell.x) * sf_render::std_camera::CELL_SIZE,
                f32::from(f.cell.y) * sf_render::std_camera::CELL_SIZE,
            ],
            facing: [dx as f32, dy as f32],
        })
    }

    /// A zoom input (wheel or key) with the hand-over to and from third person.
    pub(super) fn zoom(&mut self, input: f32) {
        match self.camera.zoom_with_hero(input, self.hero_pose()) {
            ZoomOutcome::EnteredThirdPerson => eprintln!("spellforce: camera: third person"),
            ZoomOutcome::LeftThirdPerson => eprintln!("spellforce: camera: standard"),
            ZoomOutcome::Stepped => {}
        }
    }

    /// Third person: a held forward or back key walks the hero along the camera's line. The walk is
    /// an ordinary order, so it goes through the same step check as an RTS walk (PATH-01-08,
    /// FIG-JOB-07): the hero never stands on blocked ground (a building, a rock, a fence) and
    /// waits, swaps or steps aside for a figure in its way. The job is not re-issued while the key
    /// is held: its target moves forward along the line in the running walk job itself, so the
    /// figure never arrives between two legs, never falls idle for a tick and never resets the
    /// step cadence or a wait the step check armed. Only a walk that is not ours to steer (the
    /// key was just pressed, the hero was doing something else) goes through `order_walk`. The aim
    /// is the furthest cell along the walk's line that can be stood on, sampled along that line
    /// from where the hero stands on it (not from its rounded cell, which let every leg start a
    /// little off the line): a wall in front of the hero ends the walk at the wall instead of
    /// cancelling or detouring it. The drawn body is the line's projection of the walk's drawn
    /// point (ours, [`WalkGuide`]); the sim stays cell-based and the step check stays
    /// authoritative. Draft: the engine walks the avatar directly (CAM-01-14).
    ///
    /// An obstacle on the line is *steered around*, not ground into (ours, the owner's round-33
    /// finding): when the sampled line ahead is blocked and the hero has closed to within
    /// [`WALK_EVADE_CONTACT`] of it, the leg turns by [`WALK_EVADE_ANGLE`] to the side the steer
    /// still makes progress along and is ordered at **walk pace** - no run flag, so FIG-JOB-08's
    /// step time doubles and the drawn clip drops from the run to the walk. The steer holds its
    /// side until the view's line ahead is open for a whole leg again, then the walk resumes at
    /// run pace along the view. While it steers, the drawn body follows the sim's own curve - a
    /// straight guide line would pin it against the thing it rounds. No side makes progress (a
    /// wall, a corner): the walk stands at the obstacle, as it always has.
    pub(super) fn third_person_walk(&mut self) {
        // (the forward axis, `walk_axis`, holds the Numpad 0 lock - INPUT-02-07)
        if !self.camera.third_person {
            // The lock only exists in the shoulder view (INPUT-02-07).
            self.walk_lock = false;
        }
        self.walk_ending = false;
        if !self.camera.third_person || self.ui.as_ref().is_some_and(GameUi::dialog_open) {
            self.walk_guide = None;
            self.walk_evade = None;
            return;
        }
        // A locked walk holds the forward flag whatever else is held (the engine sets 0x334 and
        // the camera update lets forward win over back).
        let ahead = self.walk_axis();
        let Some(me) = self.figure(self.hero).cloned() else {
            self.walk_guide = None;
            self.walk_evade = None;
            return;
        };
        if ahead == 0.0 {
            // No walk key: the avatar stands down at once, the step in progress finishing. It
            // used to walk on to the leg's end, which the owner saw as a lingering walk pose
            // (round 35). What it is drawn off its curve then stays until it walks again
            // ([`WalkPull`]; owner 2026-11-27: "stop at once, keep offset"). A leg that is not
            // ours (an RTS or script order) is left alone.
            let left = self.walk_left.take();
            if let Some(goal) = self.walk_guide.take().map(|g| g.goal).or(left) {
                if walks_to(&me, goal) {
                    self.queue(Command::Stop { figure: self.hero });
                }
            }
            self.walk_evade = None;
            return;
        }
        let (sin, cos) = self.camera.yaw.sin_cos();
        // The direction of travel in cell space, along the camera's forward (or its back).
        let (vx, vy) = if ahead > 0.0 {
            (-sin, cos)
        } else {
            (sin, -cos)
        };
        // The line this walk is drawn on. A view still within [`WALK_LINE_SAME`] of it keeps
        // it, origin **and** direction: giving the old origin the camera's new yaw swung the
        // line around its far end (1.4 degrees after 55 cells of walking is 1.3 cells at the
        // body). A view that has left the line starts a new one where the body is drawn.
        let continues = self
            .walk_guide
            .is_some_and(|g| g.dir[0] * vx + g.dir[1] * vy > WALK_LINE_SAME);
        let sector = self.world.grid.sector(me.cell);
        let (base, dir) = match self.walk_guide {
            Some(guide) if continues => (guide.origin, guide.dir),
            _ => (self.new_line_origin(&me, sector), [vx, vy]),
        };
        // The hero's own place along that line. The march starts from here, not from the hero's
        // rounded cell: a leg aimed from the cell leaves every leg a little off the line, and the
        // next leg inherits the offset, so the cell path would drift away from the view and stay
        // away.
        let along =
            (f32::from(me.cell.x) - base[0]) * dir[0] + (f32::from(me.cell.y) - base[1]) * dir[1];
        // The view's line ahead: the furthest standable cell, how far ahead it is, and why the
        // march stopped where it did. The line is sampled from the walker's own place on it.
        let on_line = [base[0] + dir[0] * along, base[1] + dir[1] * along];
        let (aim, reach, stop) = self.march_leg(on_line, dir, me.cell, sector);
        // Which leg this frame keeps: the view's line at run pace, the steer at walk pace, or
        // none (the walk stands). The map's rim is no steer: the world ends there.
        let was_evading = self.walk_evade.is_some();
        let evading = if stop != Stop::Obstacle {
            None
        } else if was_evading || reach <= WALK_EVADE_CONTACT {
            // On contact with the obstruction, or while a steer is already rounding one: take
            // the side the steer still makes progress along, the side being rounded first, its
            // mirror when the held side ran into something. Neither moves: the walk stands.
            let held = self.walk_evade;
            let sides = held.map_or([true, false], |s| [s, !s]);
            // Where a side's aim is sampled from: the walker's cell, then, while a steer is
            // under way, its line's origin on the walker's curve. The cell alone flipped sides
            // beside an obstacle and the curve alone does too; trying both keeps the held side.
            // The first frame of a steer still holds the view's line, whose origin lies as far
            // behind as the walk is long: an aim sampled there ordered a step back toward where
            // the walk began, so it is not one of the places.
            let cell = [f32::from(me.cell.x), f32::from(me.cell.y)];
            let places = if was_evading {
                [Some(cell), Some(base)]
            } else {
                [Some(cell), None]
            };
            sides
                .into_iter()
                .find_map(|s| {
                    let steer = steer_dir(dir, s);
                    places
                        .into_iter()
                        .flatten()
                        .find_map(|from| self.steer_aim(from, steer, me.cell, sector))
                        .map(|aim| (s, steer, aim))
                })
                // The slight angle found nothing: the obstacle is wider than the walker's reach
                // along it (a building, a fence run). Slide along it toward the nearer edge when
                // one lies within `DETOUR_REACH`; a wall with no edge in reach stands the walk.
                .or_else(|| self.detour_steer(on_line, dir, me.cell, sector, held))
        } else {
            None
        };
        self.walk_evade = evading.as_ref().map(|(s, _, _)| *s);
        // The line ahead is closed and nothing steers round it: the walk ends at its aim.
        self.walk_ending = stop != Stop::Open && evading.is_none();
        match evading {
            Some((_, steer, aim)) => self.keep_leg(&me, base, steer, aim, false),
            None if reach == 0.0 => {
                // At the obstruction with no steer left: the walk stands. A steer's line is
                // dropped, so the body is drawn where the sim put it and not projected onto a
                // line that leans into the obstacle; the view's own line stays (the wall
                // behaviour).
                if was_evading {
                    // The steer's leg may still be under way: a release has to know it to stop
                    // it, the line no longer naming it.
                    self.walk_left = self.walk_guide.take().map(|g| g.goal);
                }
            }
            None => {
                // The obstruction is ahead but not reached: keep running the line toward it.
                self.keep_leg(&me, base, dir, aim, true);
            }
        }
    }

    /// Where a new walk line starts (cells): the point the avatar is drawn at. After a steer, and
    /// where that point is over ground the avatar cannot stand on, the line starts on its motion
    /// curve instead: the line also aims the order, and the drawn body comes over to it as it
    /// walks ([`WalkPull`]).
    fn new_line_origin(&self, me: &Figure, sector: u16) -> [f32; 2] {
        let cell = [f32::from(me.cell.x), f32::from(me.cell.y)];
        let Some(curve) = self.motions.get(&self.hero).map(|m| m.position()) else {
            return cell;
        };
        let drawn = self.drawn_point(self.hero, curve);
        if self.walk_evade.is_none() && self.standable(drawn, sector) {
            drawn
        } else {
            curve
        }
    }

    /// Whether a cell can be stood on in the walker's sector (ours): the map's inside, passable
    /// and not another sector.
    fn standable(&self, at: [f32; 2], sector: u16) -> bool {
        let limit = f32::from(self.world.grid.size().saturating_sub(1));
        if at[0] < 0.0 || at[1] < 0.0 || at[0] > limit || at[1] > limit {
            return false;
        }
        let cell = Cell::new(at[0].round() as u16, at[1].round() as u16);
        self.world.grid.passable(cell) && self.world.grid.sector(cell) == sector
    }

    /// The wide-obstacle steer (ours, r68): the view's line is blocked and the slight steer finds
    /// no way, so the walk slides along the obstacle toward its nearer edge. An edge is a place
    /// up to [`DETOUR_REACH`] cells to one side of the walker where the whole lateral path is
    /// standable and the view's line is open for a full leg again. The slide aims at
    /// [`DETOUR_SLIDE_ANGLE`] off the view, toward that side, and holds its side while that
    /// edge stays in reach. No edge on either side (a wall that runs on): `None`, the walk stands.
    fn detour_steer(
        &self,
        from: [f32; 2],
        view: [f32; 2],
        me: Cell,
        sector: u16,
        held: Option<bool>,
    ) -> Option<(bool, [f32; 2], Cell)> {
        let edge = |side: bool| -> Option<u32> {
            // The lateral unit toward `side`: the view turned a quarter turn.
            let lat = steer_dir_by(view, side, std::f32::consts::FRAC_PI_2);
            (1..=(DETOUR_REACH * 2.0) as u32).find(|&half| {
                let k = half as f32 * 0.5;
                // The lateral path to the candidate stays standable ...
                let lateral_open = (1..=half).all(|h| {
                    let j = h as f32 * 0.5;
                    self.standable([from[0] + lat[0] * j, from[1] + lat[1] * j], sector)
                });
                // ... and the view's line from there is open for a whole leg.
                let p = [from[0] + lat[0] * k, from[1] + lat[1] * k];
                lateral_open
                    && (1..=(WALK_AHEAD_CELLS * 2.0) as u32).all(|a| {
                        let s = a as f32 * 0.5;
                        self.standable([p[0] + view[0] * s, p[1] + view[1] * s], sector)
                    })
            })
        };
        let near = [(true, edge(true)), (false, edge(false))];
        let side = match (near[0].1, near[1].1) {
            (None, None) => return None,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(l), Some(r)) => match held {
                Some(s) if (if s { l } else { r }) <= (if s { r } else { l }) + 2 => s,
                _ => l <= r,
            },
        };
        let dir = steer_dir_by(view, side, DETOUR_SLIDE_ANGLE);
        self.steer_aim(from, dir, me, sector)
            .map(|aim| (side, dir, aim))
    }

    /// The steer's aim: the furthest cell along the slanted line, sampled a full cell at a time
    /// from the walker, that the line can still reach before it is blocked (ours). Full-cell
    /// samples: the steer is meant to step diagonally past the obstacle, and a half-cell sample
    /// would graze its corner and stop the steer before it started. The planner routes to the
    /// aim and the step check owns every step.
    fn steer_aim(&self, from: [f32; 2], dir: [f32; 2], me: Cell, sector: u16) -> Option<Cell> {
        let limit = f32::from(self.world.grid.size().saturating_sub(1));
        let mut aim = None;
        let mut step = 1.0;
        while step <= WALK_AHEAD_CELLS {
            let rx = from[0] + dir[0] * step;
            let ry = from[1] + dir[1] * step;
            if rx < 0.0 || ry < 0.0 || rx > limit || ry > limit {
                break;
            }
            let at = Cell::new(
                rx.round().clamp(0.0, limit) as u16,
                ry.round().clamp(0.0, limit) as u16,
            );
            if at == me {
                step += 1.0;
                continue;
            }
            if !self.world.grid.passable(at) || self.world.grid.sector(at) != sector {
                break;
            }
            aim = Some(at);
            step += 1.0;
        }
        aim
    }
    /// Keep or (re)issue the walk leg along `dir` to `aim`: a running leg of ours at the wanted
    /// pace only moves its target in place (the cadence, plan and waits survive), a turned view
    /// included (round 30); anything else is an ordinary walk order, at run pace when `run` says
    /// so. The running leg is ours when the guide the game still holds names its target. A view
    /// turned by more than the line's tolerance used to order a new job, once per frame of mouse
    /// look, and every one of them replaced the job at the step's end.
    fn keep_leg(&mut self, me: &Figure, base: [f32; 2], dir: [f32; 2], aim: Cell, run: bool) {
        let guide = WalkGuide {
            origin: base,
            dir,
            goal: aim,
        };
        let goal = Cell::new(me.job.walk_to.0, me.job.walk_to.1);
        let running = me.job.flags & sf_game::job::job_flags::RUN_MODE != 0;
        let on_our_leg = me.job.id == sf_game::JobId::GOTO
            && running == run
            && self.walk_guide.is_some_and(|g| g.goal == goal);
        if on_our_leg {
            if goal != aim {
                // The running leg's target moves in place: a command to the sim (PERF-02-multicore).
                self.queue(Command::RetargetWalk {
                    figure: self.hero,
                    to: aim,
                });
            }
            self.walk_guide = Some(guide);
            return;
        }
        self.walk_guide = Some(guide);
        self.walk_left = None;
        self.queue(Command::Walk {
            figure: self.hero,
            to: aim,
            run,
        });
    }

    /// The furthest cell along a leg line that can be stood on: the line through the walker's
    /// own place `from`, sampled every half cell up to [`WALK_AHEAD_CELLS`] ahead along `dir`.
    /// Returns that cell, how far ahead of the walker it is in cells, and why the march stopped
    /// where it did: [`Stop::Open`] when the whole window was open, [`Stop::Obstacle`] at a cell
    /// that cannot be stood on or belongs to another sector, [`Stop::Rim`] at the map's edge.
    fn march_leg(&self, from: [f32; 2], dir: [f32; 2], me: Cell, sector: u16) -> (Cell, f32, Stop) {
        let limit = f32::from(self.world.grid.size().saturating_sub(1));
        let mut aim = me;
        let mut reach = 0.0f32;
        let mut step = 0.5;
        let mut stop = Stop::Open;
        while step <= WALK_AHEAD_CELLS {
            let rx = from[0] + dir[0] * step;
            let ry = from[1] + dir[1] * step;
            if rx < 0.0 || ry < 0.0 || rx > limit || ry > limit {
                stop = Stop::Rim;
                break;
            }
            let at = Cell::new(
                rx.round().clamp(0.0, limit) as u16,
                ry.round().clamp(0.0, limit) as u16,
            );
            if at == aim {
                step += 0.5;
                continue;
            }
            if !self.world.grid.passable(at) || self.world.grid.sector(at) != sector {
                stop = Stop::Obstacle;
                break;
            }
            aim = at;
            reach = step;
            step += 0.5;
        }
        (aim, reach, stop)
    }

    /// Where the frame draws a figure in cells, `at` being its motion curve's point: the avatar
    /// carries the offset the last frame gave it (the close-up walk's line, [`WalkPull`]; ours,
    /// CAM-01-14), every other figure is on its curve.
    pub(crate) fn drawn_point(&self, slot: u16, at: [f32; 2]) -> [f32; 2] {
        if slot != self.hero {
            return at;
        }
        self.walk_pull.apply(at)
    }

    /// The walk line the frame may draw the hero on: [`Game::walk_guide`] while the hero walks the
    /// leg it was issued for, and through the instant between two contiguous legs while a walk
    /// key is still held (the next leg re-issues it on the same line). Never while the walk is
    /// steering around an obstacle, and never while the hero's job is not a walk: a fight that cut
    /// the walk short is drawn where the sim puts it, and what the body was drawn off its curve
    /// stays (the owner's "stop at once, keep offset").
    pub(super) fn active_walk_guide(&self) -> Option<WalkGuide> {
        if self.walk_evade.is_some() {
            return None;
        }
        let guide = self.walk_guide?;
        let f = self.figure(self.hero)?;
        if f.job.id != sf_game::JobId::GOTO {
            return None;
        }
        let goal = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
        let leg = goal == guide.goal;
        let held = self.walk_axis() != 0.0;
        (leg || held).then_some(guide)
    }

    /// How far the frame's drawn hero is from its walk's line (cells), for the scenario probes;
    /// `None` when no close-up walk is guided.
    pub fn walk_off_line(&self) -> Option<f32> {
        let guide = self.active_walk_guide()?;
        let at = self.motions.get(&self.hero)?.position();
        Some(guide.off_line(self.drawn_point(self.hero, at)))
    }

    /// The cell the frame's walk line aims at (the scenario probes); `None` when no close-up walk
    /// is guided.
    pub fn walk_goal(&self) -> Option<Cell> {
        self.active_walk_guide().map(|g| g.goal)
    }

    /// The line the frame draws the hero on (the scenario probe): origin, direction and goal in
    /// cells; `None` when the frame draws no line.
    pub fn walk_line(&self) -> Option<WalkLine> {
        self.active_walk_guide()
            .map(|g| (g.origin, g.dir, (g.goal.x, g.goal.y)))
    }

    /// Whether the game still holds a walk line (the scenario probe): the line may be held while
    /// the frame does not draw it, e.g. while a steer runs.
    pub fn walk_line_stored(&self) -> bool {
        self.walk_guide.is_some()
    }

    /// The drawn facing of the avatar while a third-person walk key is held (ours): the direction
    /// the walk travels - the steer's line while one rounds an obstacle, else the camera's travel
    /// direction - so the avatar faces where it walks instead of one of the eight step
    /// directions. `None` when no walk is requested or the camera is not in the close-up.
    pub(super) fn rpg_walk_yaw(&self) -> Option<f32> {
        if !self.camera.third_person || self.ui.as_ref().is_some_and(GameUi::dialog_open) {
            return None;
        }
        let ahead = self.walk_axis();
        if ahead == 0.0 {
            return None;
        }
        // While the walk steers around an obstacle the facing follows the sim's own curve: the
        // avatar faces the way it steps around the thing (ours).
        if self.walk_evade.is_some() {
            return None;
        }
        if let Some(guide) = self.active_walk_guide() {
            return Some(guide.dir[1].atan2(guide.dir[0]));
        }
        let (sin, cos) = self.camera.yaw.sin_cos();
        let (tx, ty) = if ahead > 0.0 {
            (-sin, cos)
        } else {
            (sin, -cos)
        };
        Some(ty.atan2(tx))
    }

    /// Whether the close-up walk is steering around an obstacle right now (the scenario probes;
    /// ours, `third_person_walk`).
    pub fn walk_evading(&self) -> bool {
        self.walk_evade.is_some()
    }

    /// Whether the mouse is turning the view (the camera's rotating flag, CAM-01-04).
    pub(super) fn looking(&self) -> bool {
        self.middle_down
            || self
                .right
                .is_some_and(|press| press.mode == Some(RightUse::Look))
    }

    /// What the client does as a cutscene begins (CUTSCENE-01-16, 0x009ECA40): the windows and
    /// the screen's tool state are put away and the pointer state is cleared, so nothing the
    /// player was doing - an open merchant window, an armed spell, a build placement, a held
    /// key, a drag in progress - carries into the letterbox or comes back stuck after it. Ours:
    /// a standard camera left further from the avatar than a screenful is brought back to it
    /// (the scene is staged around the avatar, and the flight may be seconds away).
    pub(super) fn cutscene_begin_safeguards(&mut self) {
        if let Some(ui) = self.ui.as_mut() {
            ui.cutscene_begin_reset(&mut self.world, &mut self.script, self.hero);
        }
        self.disarm();
        // The tools only: the global queue is kept across the cutscene (RTS-01-104, ours).
        self.put_away_build_tools();
        self.clear_pointer_state();
        self.walk_pull = WalkPull::default();
        if !self.camera.third_person {
            if let Some(f) = self.figure(self.hero) {
                let cell = sf_render::std_camera::CELL_SIZE;
                let (hx, hy) = (f32::from(f.cell.x) * cell, f32::from(f.cell.y) * cell);
                let [tx, ty] = self.camera.target;
                if (hx - tx).hypot(hy - ty) > CUTSCENE_FRAMING_REACH {
                    self.centre_on_hero();
                }
            }
        }
    }

    /// What the client does as a cutscene ends (CUTSCENE-01-16, 0x009A05D0): the camera's focus
    /// goes to the avatar's cell, wherever the scripted flights left it, and the pointer state
    /// is cleared once more (the events of the letterbox's time were not delivered).
    pub(super) fn cutscene_end_safeguards(&mut self) {
        self.centre_on_hero();
        self.clear_pointer_state();
    }

    /// Let go of every key and button the game thought held, and of a drag in progress.
    pub(super) fn clear_pointer_state(&mut self) {
        self.held.0.clear();
        self.right = None;
        self.middle_down = false;
        self.raw_motion = false;
        self.left_chord = false;
        self.left_press = None;
        self.walk_guide = None;
        self.walk_left = None;
        self.walk_evade = None;
        self.walk_ending = false;
    }

    /// A scenario's `setup centre_camera`: the camera jumps onto the hero.
    pub fn scenario_centre_camera(&mut self) {
        self.centre_on_hero();
    }

    pub(super) fn centre_on_hero(&mut self) {
        if let Some(cell) = self.hero_cell() {
            self.camera.target = [
                f32::from(cell.x) * sf_render::std_camera::CELL_SIZE,
                f32::from(cell.y) * sf_render::std_camera::CELL_SIZE,
            ];
        }
    }

    /// The object nodes near `cell` that the death camera must not sit behind (CAMPAIGN-01-16):
    /// each node's mesh is boxed in its own space, the eight corners are transformed into the
    /// world, and only boxes within reach of the orbit are kept. Gathered once, at the death.
    pub(super) fn death_camera_blockers(&self, cell: Cell) -> Vec<CameraBlocker> {
        let centre = Vec3::new(
            f32::from(cell.x) * sf_render::std_camera::CELL_SIZE,
            0.0,
            f32::from(cell.y) * sf_render::std_camera::CELL_SIZE,
        );
        let reach = DEATH_CAMERA_RADIUS.hypot(DEATH_CAMERA_HEIGHT) + 3.0;
        let mut out = Vec::new();
        for node in &self.live.scene.nodes {
            if node.kind != sf_render::NodeKind::Object {
                continue;
            }
            let Some(mesh) = self.live.scene.meshes.get(node.mesh) else {
                continue;
            };
            // Cheap pre-test on the node's own origin before the vertices are walked.
            let origin = node.transform.transform_point(Vec3::new(0.0, 0.0, 0.0));
            if (origin.x - centre.x).hypot(origin.z - centre.z) > reach + 4.0 {
                continue;
            }
            let Some(local) = mesh_bounds(mesh) else {
                continue;
            };
            let mut min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
            let mut max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
            for corner in 0..8 {
                let p = Vec3::new(
                    if corner & 1 == 0 {
                        local.0.x
                    } else {
                        local.1.x
                    },
                    if corner & 2 == 0 {
                        local.0.y
                    } else {
                        local.1.y
                    },
                    if corner & 4 == 0 {
                        local.0.z
                    } else {
                        local.1.z
                    },
                );
                let w = node.transform.transform_point(p);
                min = Vec3::new(min.x.min(w.x), min.y.min(w.y), min.z.min(w.z));
                max = Vec3::new(max.x.max(w.x), max.y.max(w.y), max.z.max(w.z));
            }
            if (min.x - centre.x).hypot(min.z - centre.z) > reach
                && (max.x - centre.x).hypot(max.z - centre.z) > reach
            {
                continue;
            }
            out.push(CameraBlocker { min, max });
        }
        out.sort_by(|a, b| {
            let da = (a.min.x - centre.x).hypot(a.min.z - centre.z);
            let db = (b.min.x - centre.x).hypot(b.min.z - centre.z);
            da.total_cmp(&db)
        });
        out.truncate(96);
        out
    }

    /// Keep the view's target on the map (INPUT-01-26, ours). The engine's `Move` has no such
    /// clamp (CAM-01-06: the map edge is handled by the terrain probes), but a held scroll key, a
    /// long drag or a border scroll left running for minutes took the target thousands of cells
    /// off the map in the playtest (pt-lia L9: y = -7915, a blank view), where only Space brought
    /// the view back. The target stops at the map's border cells instead.
    pub(super) fn clamp_camera_to_map(&mut self) {
        clamp_target_to_map(&mut self.camera, self.world.grid.size());
    }

    /// The camera view a save records (chunk `0xFA1`, CAM-01-10): the live standard view, or the
    /// third-person view with the avatar it follows as the **engine's figure handle** - the record
    /// id of the figure this world keeps under `self.hero` (the mode's writer stores the handle's
    /// kind byte 1 then its record id; SAV-07).
    pub fn camera_save(&self) -> sf_gamesave::camera::CameraSave {
        if self.camera.third_person {
            let (step, yaw, pitch) = self.camera.third_person_save();
            sf_gamesave::camera::CameraSave::ThirdPerson {
                figure: self.hero,
                step,
                yaw,
                pitch,
            }
        } else {
            let (target, yaw, roll, step) = self.camera.standard_save();
            sf_gamesave::camera::CameraSave::Standard {
                target: [target[0], target[1], 0.0],
                yaw,
                roll,
                step,
            }
        }
    }

    /// Put a save's camera view back into the live camera (CAM-01-10): the standard target, yaw
    /// and zoom step, or the third-person yaw and pitch on the avatar. A loaded standard target
    /// is kept on the map as the view's own clamp does (INPUT-01-26): a save whose block was
    /// written on another map may name coordinates this one does not have. The third-person
    /// block's figure word is the id of the engine's figure handle (kind 1); the camera follows
    /// this game's avatar, the only figure the mode is entered on (CAM-01-11), and an avatar of
    /// the same record is what the handle names in a save of ours.
    pub fn restore_camera(&mut self, view: &sf_gamesave::camera::CameraSave) {
        self.dialog_eye = None;
        match *view {
            sf_gamesave::camera::CameraSave::Standard {
                target, yaw, step, ..
            } => {
                self.camera
                    .restore_standard([target[0], target[1]], yaw, step);
                self.clamp_camera_to_map();
            }
            sf_gamesave::camera::CameraSave::ThirdPerson { yaw, pitch, .. } => {
                self.camera.restore_third_person(yaw, pitch);
                if let Some(figure) = self.world.figure(self.hero) {
                    self.camera.target = Self::cell_centre(figure.cell);
                }
            }
        }
        self.view = self.camera.view(&self.live.heights);
    }

    /// A map cell's centre in game-space world units.
    fn cell_centre(cell: Cell) -> [f32; 2] {
        let side = sf_render::std_camera::CELL_SIZE;
        [f32::from(cell.x) * side, f32::from(cell.y) * side]
    }

    pub(super) fn camera_inputs(&mut self, dt: f32) {
        let key_pan_input = sf_config::f32(sf_config::camera::KEY_PAN_INPUT);
        let key_rotate_input = sf_config::f32(sf_config::camera::KEY_ROTATE_INPUT);
        let border_scroll_area = sf_config::f32(sf_config::camera::BORDER_SCROLL_AREA);
        let third = self.camera.third_person;
        let ix = self.held.axis_actions(
            &self.keymap,
            sf_ui::Action::CameraPanRight,
            sf_ui::Action::CameraPanLeft,
        );
        let iy = self.held.axis_actions(
            &self.keymap,
            sf_ui::Action::CameraPanForward,
            sf_ui::Action::CameraPanBack,
        );
        // Third person: forward and back walk the hero (see `third_person_walk`); sideways
        // turns the view like Q and E.
        if !third && (ix != 0.0 || iy != 0.0) {
            self.camera.pan(
                ix * key_pan_input,
                iy * key_pan_input,
                dt,
                &self.live.heights,
            );
        }
        let mut turn = self.held.axis_actions(
            &self.keymap,
            sf_ui::Action::CameraRotateLeft,
            sf_ui::Action::CameraRotateRight,
        );
        if third {
            turn -= ix;
        }
        // Auto-north yields while the user moves the view (CAM-01-04's rotating flag). The engine
        // raises the flag for a look drag only - the middle button, right+left, or the right button
        // in the close-up (CAM-01-07). A right-button drag-scroll is a pan along the view's own
        // right and forward, and auto-north turns the whole view under the pointer while it runs;
        // ours holds it off from the first pointer movement until the button comes up (ours: the
        // engine's scroll tool leaves the flag clear, CAM-01-06).
        let dragging = self.middle_down || self.right.is_some_and(|press| press.moved);
        self.camera.rotating = turn != 0.0 || self.looking() || dragging;
        if turn != 0.0 {
            self.camera.rotate(turn * key_rotate_input, 0.0, dt);
        }
        let dragging = self.right.is_some_and(|press| press.mode.is_some());
        if self.border_scroll && self.focused && !third && !dragging && !self.middle_down {
            if let Some((cx, cy)) = self.cursor {
                let (w, h) = (self.viewport.0 as f32, self.viewport.1 as f32);
                if let Some((bx, by)) =
                    StdCamera::border_input(cx, cy, w, h, border_scroll_area, self.border_speed, dt)
                {
                    self.camera.pan(bx, by, dt, &self.live.heights);
                }
            }
        }
        if !third {
            self.clamp_camera_to_map();
        }
    }
}

/// Clamp the view target of `camera` to a map `side` cells wide ([`Game::clamp_camera_to_map`]).
pub(super) fn clamp_target_to_map(camera: &mut StdCamera, side: u16) {
    let side = f32::from(side) * sf_render::std_camera::CELL_SIZE;
    if side <= 0.0 {
        return;
    }
    for axis in &mut camera.target {
        *axis = if axis.is_finite() {
            axis.clamp(0.0, side)
        } else {
            side / 2.0
        };
    }
}

/// A mesh's bounding box in its own space.
fn mesh_bounds(mesh: &sf_render::Mesh) -> Option<(Vec3, Vec3)> {
    let first = mesh.vertices.first()?;
    let mut min = Vec3::new(first.position[0], first.position[1], first.position[2]);
    let mut max = min;
    for v in &mesh.vertices {
        let p = v.position;
        min = Vec3::new(min.x.min(p[0]), min.y.min(p[1]), min.z.min(p[2]));
        max = Vec3::new(max.x.max(p[0]), max.y.max(p[1]), max.z.max(p[2]));
    }
    Some((min, max))
}

/// The distance along the death camera's orbit (measured from the corpse `look` towards the eye)
/// the camera may use before the eye would come within `clearance` of an object. OpenForce's
/// renderer has no camera collision, so the death camera walks its own orbit outwards and stops
/// at the last clear sample (CAMPAIGN-01-16, ours).
pub(super) fn clear_orbit(
    look: Vec3,
    eye: Vec3,
    blockers: &[CameraBlocker],
    clearance: f32,
) -> f32 {
    let offset = eye - look;
    let max = offset.length();
    if !max.is_finite() || max <= 0.0 {
        return 0.0;
    }
    let dir = offset.normalize_or(Vec3::Y);
    const SAMPLES: u16 = 24;
    let mut clear = max;
    for i in 1..=SAMPLES {
        let d = max * f32::from(i) / f32::from(SAMPLES);
        let p = look + dir.scale(d);
        let near = blockers.iter().any(|b| {
            b.min.x - clearance <= p.x
                && p.x <= b.max.x + clearance
                && b.min.y - clearance <= p.y
                && p.y <= b.max.y + clearance
                && b.min.z - clearance <= p.z
                && p.z <= b.max.z + clearance
        });
        if near {
            clear = (max * f32::from(i - 1) / f32::from(SAMPLES)).max(2.0);
            break;
        }
    }
    clear
}
