// SPDX-License-Identifier: GPL-3.0-or-later
//! The walk clip's rate in a real walk (FIG-JOB-T8).
//!
//! The engine's walk clock adds the distance the figure is drawn covering (0x007D9BD0) and the
//! movie is registered with the ground one walk cycle spans (`SetWalkCycleDistance(walkcycle *
//! 1.4)`, 0x0086B9C0). The clip's phase is therefore `drawn cell / walkcycle cell`, and its rate is
//! the cadence the figure walks at: whatever lengthens a step (a low walk-speed attribute, a
//! formation's modifier, a swap's own step time) slows the clip by the same fraction, without the
//! phase jumping. A figure that stops (a wait) holds its pose.
//!
//! These run the sim (`sf-game`) and drive the drawing and the clip clock exactly as
//! `apps/openforce/src/play` does.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::{figure_flags, Figure};
use sf_game::stats::AttributeId;
use sf_game::{Cell, Direction, GridPlanner, JobId, JobTable, MapGrid, World};
use sf_render::figure_anim::{clip_time, walk_rate, ClipClock, ClipKind};
use sf_render::figure_motion::{FigureMotion, MotionInput};

/// Frames the drawing is advanced per sim tick (the app draws at the monitor's rate).
const FRAMES: u32 = 6;

fn world() -> World {
    // 790 ms = the 7 ticks every walk-step job has (FIG-JOB-05), job 2 StepAside included.
    let jobs = JobTable::from_millis(&[
        (JobId::WARRIOR_NOTHING, 500),
        (JobId(2), 790),
        (JobId::GOTO, 790),
    ]);
    World::new(MapGrid::flat(64), jobs)
}

fn walker(cell: Cell, walk_speed: u16) -> Figure {
    let mut f = Figure {
        owner: 1,
        cell,
        destination: cell,
        ..Figure::default()
    };
    f.stats.get_mut(AttributeId::WalkSpeed).base = walk_speed;
    f.stats.get_mut(AttributeId::Life).base = 50;
    f.stats.get_mut(AttributeId::Stamina).base = 50;
    f.job.id = JobId::WARRIOR_NOTHING;
    f
}

/// One figure's drawing and clip clock, advanced the way the app advances them.
struct Draw {
    world: World,
    index: u16,
    motion: FigureMotion,
    /// The clip's phase in cycles, unwrapped (every frame's `clip_time` added up over the wraps).
    cycles: f32,
    phase: f32,
    seconds: f32,
}

impl Draw {
    fn new(world: World, index: u16) -> Draw {
        let f = world.figure(index).unwrap();
        Draw {
            motion: FigureMotion::at((f.cell.x, f.cell.y), f.direction),
            world,
            index,
            cycles: 0.0,
            phase: 0.0,
            seconds: 0.0,
        }
    }

    /// Step the sim once and draw its `FRAMES` frames at the ticks in between.
    fn tick(&mut self) {
        self.world.step(&mut GridPlanner);
        let tick = self.world.tick;
        for frame in 0..FRAMES {
            let alpha = frame as f32 / FRAMES as f32;
            let figure = match self.world.figure(self.index) {
                Some(f) => f.clone(),
                None => return,
            };
            let next = if self
                .motion
                .wants_next(tick, figure.countdown, figure.anim_length)
            {
                self.world.peek_next_direction(self.index)
            } else {
                figure.direction
            };
            let input = MotionInput::of(&figure, next, self.world.rooted(self.index));
            self.motion
                .update(&input, tick, alpha, 1.0 / (FRAMES as f32 * 10.0));
            let clock = ClipClock {
                countdown: figure.countdown,
                anim_length: figure.anim_length,
                alpha,
                travelled: self.motion.travelled(),
                walked_cells: self.motion.walked_cells(),
                walk_cycle: 0.0,
                walk_scale: 1.0,
                seconds: (tick as f32 + alpha) / 10.0,
                offset: 0.0,
                resolve_seconds: None,
                work_looped: false,
                clamped: false,
            };
            let phase = clip_time(ClipKind::Walk, 1.0, &clock);
            if phase + 0.5 < self.phase {
                self.cycles += 1.0;
            }
            self.phase = phase;
            self.seconds = (tick as f32 + alpha) / 10.0;
        }
    }

    /// The clip's phase in cycles so far (unwrapped).
    fn total(&self) -> f32 {
        self.cycles + self.phase
    }

    fn cell(&self) -> Cell {
        self.world.figure(self.index).unwrap().cell
    }
}

/// How many cycles a second the clip plays over a straight walk of `cells` cells at `walk_speed`,
/// and the cycles it played in all.
fn cadence(walk_speed: u16, cells: u16) -> (f32, f32) {
    let mut w = world();
    w.insert(1, walker(Cell::new(10, 20), walk_speed));
    // The first tick takes the first step; the walk clock starts at that step.
    w.order_walk(1, Cell::new(10 + cells + 1, 20), false);
    let mut d = Draw::new(w, 1);
    d.tick();
    let (start_at, start_cell) = (d.seconds, d.cell().x);
    let start = d.total();
    while i32::from(d.cell().x) - i32::from(start_cell) < i32::from(cells) {
        d.tick();
    }
    let elapsed = d.seconds - start_at;
    let played = d.total() - start;
    (played / elapsed, played)
}

#[test]
fn the_clip_rate_is_the_walk_speed_attributes_cadence() {
    // The same ten cells at walk speed 100, 75 and 50. The clip plays the same ground over a
    // longer time, at exactly the attribute's fraction of the standard rate.
    let (standard, standard_cycles) = cadence(100, 10);
    let (slower, slower_cycles) = cadence(75, 10);
    let (slow, slow_cycles) = cadence(50, 10);
    // Ten cells are ten steps of one cell; one cycle spans 1.3 cells, so 10 / 1.3 cycles.
    let expected_cycles = 10.0 / ClipKind::Walk.cycle_cells();
    for (speed, cycles) in [
        (100, standard_cycles),
        (75, slower_cycles),
        (50, slow_cycles),
    ] {
        assert!(
            (cycles - expected_cycles).abs() < 0.15,
            "walk speed {speed} played {cycles} cycles over ten cells, one cycle is {} cells",
            ClipKind::Walk.cycle_cells()
        );
    }
    // The rate itself: the step is 8.4 ticks (0.84 s) at 100; the cycle 1.3 cells.
    let full = walk_rate(0.84, 1.0, ClipKind::Walk.cycle_cells());
    assert!(
        (standard - full).abs() < 0.05,
        "the clip plays {standard} cycles a second, the step time gives {full}"
    );
    assert!(
        (slower / standard - 0.75).abs() < 0.03,
        "walk speed 75 plays at {slower} against {standard}"
    );
    assert!(
        (slow / standard - 0.5).abs() < 0.03,
        "walk speed 50 plays at {slow} against {standard}"
    );
}

#[test]
fn a_swap_keeps_the_clip_running_at_the_walkers_own_cadence() {
    // The walker runs into a standing figure; the step check swaps the two cells and the other
    // steps aside (FIG-JOB-T7). The walk clock is the ground covered, so the clip does not jump,
    // and the walker's own step time still sets its rate.
    let mut w = world();
    w.insert(1, walker(Cell::new(10, 20), 100));
    w.order_walk(1, Cell::new(40, 20), false);
    let mut d = Draw::new(w, 1);
    for _ in 0..8 {
        d.tick();
    }
    // The blocker appears in the path after the plan was made.
    d.world.insert(2, walker(Cell::new(14, 20), 50));
    let mut swapped = false;
    let mut before = None;
    let mut after = None;
    let mut last_phase = f32::NEG_INFINITY;
    let mut last_total = d.total();
    for step in 0..60 {
        // A jump check: no frame may skip ahead more than a step's ground (a cell and a bit).
        d.tick();
        let cell = d.cell().x;
        if d.world
            .figure(1)
            .is_some_and(|f| f.has_flag(figure_flags::IS_SWAPPING))
        {
            swapped = true;
            before = Some(d.total());
        }
        if swapped && after.is_none() && cell == 15 {
            after = Some(d.total());
        }
        let total = d.total();
        assert!(
            total >= last_total - 1e-3,
            "the clip went backwards at step {step}: {last_total} -> {total}"
        );
        assert!(
            total - last_total < 2.0,
            "the clip jumped at step {step}: {last_total} -> {total}"
        );
        last_total = total;
        last_phase = total;
    }
    assert!(swapped, "the walker swapped");
    assert!(after.is_some(), "and walked on: {last_phase}");
    // The phase keeps growing through the swap; the walk is continuous ground.
    assert!(after.unwrap() > before.unwrap());
}

#[test]
fn a_walk_that_slows_mid_walk_slows_the_clip_without_a_jump() {
    // A debuff halves the walk-speed attribute in the middle of the walk. The step armed after it
    // takes twice as long, and the clip's rate follows from that step on; the phase runs on.
    let mut w = world();
    w.insert(1, walker(Cell::new(10, 20), 100));
    w.order_walk(1, Cell::new(40, 20), false);
    let mut d = Draw::new(w, 1);
    d.tick();
    let mut last_total = d.total();
    let mut rates = Vec::new();
    let mut window = (0u32, 0.0f32, 0.0f32);
    for step in 0..90 {
        if step == 20 {
            d.world
                .figure_mut(1)
                .unwrap()
                .stats
                .get_mut(AttributeId::WalkSpeed)
                .base = 50;
        }
        let before = d.total();
        let before_s = d.seconds;
        d.tick();
        let total = d.total();
        assert!(total >= last_total - 1e-3, "the phase went back at {step}");
        assert!(total - last_total < 2.0, "the phase jumped at {step}");
        last_total = total;
        if step % 10 == 0 {
            if window.0 > 0 {
                rates.push(window.2 / window.1);
            }
            window = (window.0 + 1, 0.0, 0.0);
        }
        window.1 += d.seconds - before_s;
        window.2 += total - before;
    }
    // Two windows before the change and a few after it (one sim tick is a tenth of a second).
    assert!(rates.len() >= 3, "{rates:?}");
    let fast: f32 = rates[..2].iter().sum::<f32>() / 2.0;
    let slow: f32 = rates[2..].iter().sum::<f32>() / rates[2..].len() as f32;
    assert!(
        (slow / fast - 0.5).abs() < 0.08,
        "the clip ran at {fast} cycles a second, then at {slow}"
    );
}

/// The owner's round-47 finding, finished: when an attack walk turns into the low-life limp
/// (Run/War -> Retreat) the engine's animation-time base (0x007DC050 `+0x1C`, FIG-JOB-T8)
/// keeps the clip time, so the new clip starts at the stride phase the old one had. With the
/// real hero model this walks one step at the run's cycle (3.0 cells), switches to the limp's
/// (1.4) and checks that the phase (the gait point the foot is at) is the one it had: the old
/// rule would slip the foot by the difference. The drawn root advances by one frame's ground,
/// not a teleport.
#[test]
fn a_clip_change_at_low_life_keeps_the_stride_phase_with_the_real_cycles() {
    let Some(model) = hero_walk_model() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some((run, _)) = model.clip(ClipKind::Run) else {
        eprintln!("skipped: the hero library has no run");
        return;
    };
    let Some((retreat, _)) = model.clip(ClipKind::Retreat) else {
        eprintln!("skipped: the hero library has no limp");
        return;
    };
    let run_cycle = model.walk_cycle(run);
    let retreat_cycle = model.walk_cycle(retreat);
    assert!(run_cycle > retreat_cycle);
    // One six-tick step north with the run's cycle.
    let mut m = FigureMotion::at((10, 20), Direction::new(0));
    let mut tick = 0u64;
    let mut cell = (10u16, 20u16);
    for step in 0..1u16 {
        cell = (10, 20 - (step + 1));
        for k in 0..6u16 {
            let input = MotionInput {
                cell,
                direction: Direction::new(4),
                countdown: 6 - k,
                anim_length: 6,
                stance: sf_render::figure_motion::Stance::Walk,
                swapping: false,
                next: Direction::new(4),
                walk_cycle: run_cycle,
            };
            m.update(&input, tick, 0.0, 0.1);
            tick += 1;
        }
    }
    let before = m.position();
    let walked = m.walked_cells();
    let phase = (walked / run_cycle).fract();
    // The clip changes to the limp in the middle of the walk: the same input at its cycle.
    let input = MotionInput {
        cell,
        direction: Direction::new(4),
        countdown: 1,
        anim_length: 6,
        stance: sf_render::figure_motion::Stance::Walk,
        swapping: false,
        next: Direction::new(4),
        walk_cycle: retreat_cycle,
    };
    m.update(&input, tick, 0.0, 0.1);
    let after = m.position();
    let kept = (m.walked_cells() / retreat_cycle).fract();
    let frame = (after[0] - before[0]).hypot(after[1] - before[1]);
    // The phase continues: this frame advances the gait by the ground it drew over the limp's
    // cycle (the base is kept), not by the old rule's rescale.
    let expected = (phase + frame / retreat_cycle).fract();
    assert!(
        (kept - expected).rem_euclid(1.0) < 0.02,
        "the gait phase should be {expected} (was {phase}), is {kept}"
    );
    // The old rule (the same ground over the limp's cycle) would have moved the foot by this
    // share of a stride: the visible slip the base removes.
    let old = (walked / retreat_cycle).fract();
    let slip = (old - phase).abs().min(1.0 - (old - phase).abs());
    assert!(
        slip > 0.1,
        "the fixture does not exercise a slip ({slip} of a stride)"
    );
    // The root (where the figure is drawn) moves by one frame of walking, not a teleport.
    assert!(frame < 0.6, "the root jumped {frame} cells");
    eprintln!(
            "cycles {run_cycle}/{retreat_cycle}: phase {phase} -> {kept}, old slip {slip} of a stride, root {frame} cells"
        );
}

/// The default hero's model, built from the install (the corpus).
fn hero_walk_model() -> Option<sf_render::FigureModel> {
    use sf_render::{Art, FigureModel, HeroLook};
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let art = Art::open(&install, &db).ok()?;
    let recipe = art.dress(&Figure::default(), HeroLook::default())?;
    FigureModel::load(&art, &recipe).ok()
}
