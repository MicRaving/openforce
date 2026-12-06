// SPDX-License-Identifier: GPL-3.0-or-later
//! What a figure is doing and which clip that asks for (`SF2-RENDER-ANIM`).
//!
//! [`Sf2DrawFigure`] is what the renderer reads of one figure, [`Sf2FigurePolicy`] turns it into a
//! [`ClipRequest`] and says how long two jobs blend into each other, and [`JobPolicy`] is the
//! policy over `sf2-game`'s job machine. Nothing here loads a file or touches the sim: the live
//! driver ([`crate::live`]) does the loading and the time.

use sf2_assets::ams::{AnimSet, Select};
use sf2_assets::crossfade::Crossfade;
use sf2_assets::visjob;
use sf2_game::chain::Phase;
use sf2_game::{JobKind, TICK_MS};

/// One sim tick in seconds.
pub const TICK_SECONDS: f64 = TICK_MS as f64 / 1000.0;

/// Slower than this (world units per second) a walking job is standing, e.g. waiting for its path.
pub const MOVING_SPEED: f32 = 0.05;

/// What the sim says a figure does, as of the last tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimState {
    /// The running job; `None` for a figure the job machine has not touched (it is idle).
    pub job: Option<JobKind>,
    /// How far through its death it is.
    pub phase: Phase,
    /// The tick the running job started on.
    pub job_start: u64,
    /// The tick the running job ends on; `u64::MAX` for a job without a set end.
    pub job_end: u64,
    /// Ground speed over the last tick, world units per second.
    pub speed: f32,
    /// The spell of a running cast chain.
    pub spell: Option<u32>,
}

impl Default for AnimState {
    fn default() -> Self {
        Self {
            job: None,
            phase: Phase::Alive,
            job_start: 0,
            job_end: u64::MAX,
            speed: 0.0,
            spell: None,
        }
    }
}

/// What the renderer reads of one figure.
pub trait Sf2DrawFigure {
    /// The entity number: with a play's start tick it seeds the variant pick.
    fn id(&self) -> u32;
    /// What the sim says it does.
    fn anim(&self) -> AnimState;
    /// The main-hand weapon class the `.ams` `weapon` qualifier names, if the figure holds one.
    fn weapon_class(&self) -> Option<u32>;
    /// Whether the `.ams` `attitude` qualifier holds.
    fn at_war(&self) -> bool;
}

/// How the clip's time runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Timing {
    /// Round and round, `rate` clip seconds per render second.
    Loop {
        /// Playback rate.
        rate: f32,
    },
    /// Once over the job: the first frame at tick `start`, the last at tick `end`.
    Stretch {
        /// The job's start tick.
        start: u64,
        /// The job's end tick.
        end: u64,
    },
    /// Once at the clip's own rate from tick `start`, then the last frame.
    Once {
        /// The job's start tick.
        start: u64,
    },
    /// The last frame, held (a corpse).
    Hold,
}

/// The clip a figure's state asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipRequest {
    /// The visual job ([`sf2_assets::visjob`]).
    pub vis_job: u32,
    /// What the `.ams` selection is asked.
    pub select: Select,
    /// How its time runs.
    pub timing: Timing,
}

/// The rule from a figure's state to its animation.
pub trait Sf2FigurePolicy {
    /// The clip `figure` asks for, given the animation set of its look.
    fn clip(&self, figure: &dyn Sf2DrawFigure, set: Option<&AnimSet>) -> ClipRequest;
    /// Seconds of blend when a figure goes from visual job `from` to `to`.
    fn crossfade(&self, from: u32, to: u32) -> f32;
}

/// The policy over `sf2-game`'s job machine (`SF2-RENDER-ANIM`).
#[derive(Debug, Clone, Default)]
pub struct JobPolicy {
    crossfade: Crossfade,
    /// Above this speed a set without `distance` entries runs rather than walks.
    run_above: f32,
}

impl JobPolicy {
    /// A policy blending by the shipped table; `walk` and `run` are the speeds of the figures'
    /// walk type (`gdbasevalues.xml`), used only for a set that states no distance.
    #[must_use]
    pub fn new(crossfade: Crossfade, walk: f32, run: f32) -> Self {
        Self {
            crossfade,
            run_above: (walk + run) * 0.5,
        }
    }

    /// Walk or run at `speed`: the job whose nearest `distance` entry is closer, and the rate that
    /// plays its distance at that speed (1 without a distance).
    fn locomotion(&self, base: Select, set: Option<&AnimSet>, speed: f32) -> (u32, Select, f32) {
        let choice = |job| {
            let select = Select {
                job,
                speed: Some(speed),
                ..base
            };
            let entry = set?.select(&select)?;
            Some((job, select, entry.animation.distance_value))
        };
        let found = [choice(visjob::WALK), choice(visjob::RUN)];
        let gap = |c: &(u32, Select, Option<f32>)| c.2.map(|d| (d - speed).abs());
        let picked = match found {
            [Some(walk), Some(run)] => match (gap(&walk), gap(&run)) {
                (Some(w), Some(r)) => Some(if r < w { run } else { walk }),
                _ => Some(if speed > self.run_above { run } else { walk }),
            },
            [walk, run] => walk.or(run),
        };
        let (job, select, distance) = picked.unwrap_or_else(|| {
            let job = if speed > self.run_above {
                visjob::RUN
            } else {
                visjob::WALK
            };
            (
                job,
                Select {
                    job,
                    speed: Some(speed),
                    ..base
                },
                None,
            )
        });
        let rate = distance.filter(|d| *d > 0.0).map_or(1.0, |d| speed / d);
        (job, select, rate)
    }
}

impl Sf2FigurePolicy for JobPolicy {
    fn clip(&self, figure: &dyn Sf2DrawFigure, set: Option<&AnimSet>) -> ClipRequest {
        let state = figure.anim();
        let base = Select {
            job: visjob::IDLE,
            weapon: figure.weapon_class(),
            at_war: figure.at_war(),
            speed: None,
            spell: None,
        };
        let request = |vis_job, timing| ClipRequest {
            vis_job,
            select: Select {
                job: vis_job,
                ..base
            },
            timing,
        };
        let idle = request(visjob::IDLE, Timing::Loop { rate: 1.0 });
        let stretch = Timing::Stretch {
            start: state.job_start,
            end: state.job_end,
        };
        let once = Timing::Once {
            start: state.job_start,
        };
        match (state.phase, state.job) {
            (Phase::Corpse | Phase::Gone, _) | (_, Some(JobKind::CorpseRot)) => {
                request(visjob::DIE, Timing::Hold)
            }
            (Phase::Dying, _) | (_, Some(JobKind::Die)) => request(visjob::DIE, once),
            (_, None | Some(JobKind::Idle)) => idle,
            (_, Some(JobKind::Goto)) => {
                if state.speed < MOVING_SPEED {
                    return idle;
                }
                let (vis_job, select, rate) = self.locomotion(base, set, state.speed);
                ClipRequest {
                    vis_job,
                    select,
                    timing: Timing::Loop { rate },
                }
            }
            (_, Some(JobKind::HitMelee)) => request(visjob::HIT_TARGET_MELEE, stretch),
            // `kGdJobEvisceration` (23) has no visjob row read yet; its 10-tick action plays the
            // melee hit clip (`SF2-RULES-E-EVISCERATION`; the row is a render stand-in).
            (_, Some(JobKind::Evisceration)) => request(visjob::HIT_TARGET_MELEE, stretch),
            (_, Some(JobKind::HitRanged1)) => request(visjob::AIM, stretch),
            (_, Some(JobKind::HitRanged2)) => request(visjob::HIT_TARGET_RANGED, stretch),
            (_, Some(kind @ (JobKind::Cast | JobKind::CastResolve | JobKind::InstantCast))) => {
                let (vis_job, timing) = match kind {
                    JobKind::Cast => (SPELL_CAST, stretch),
                    JobKind::CastResolve => (SPELL_RESOLVE, stretch),
                    _ => (SPELL_RESOLVE, once),
                };
                let mut out = request(vis_job, timing);
                out.select.spell = state.spell;
                out
            }
        }
    }

    /// The table's pair `(job entered, job left)`; a pair it does not carry is a hard cut.
    fn crossfade(&self, from: u32, to: u32) -> f32 {
        self.crossfade.duration(to, from).unwrap_or(0.0).max(0.0)
    }
}

/// `kVisJobSpellCast`.
const SPELL_CAST: u32 = 18;
/// `kVisJobSpellResolve`.
const SPELL_RESOLVE: u32 = 19;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

    use super::*;

    struct Fake(AnimState, Option<u32>);

    impl Sf2DrawFigure for Fake {
        fn id(&self) -> u32 {
            1
        }
        fn anim(&self) -> AnimState {
            self.0
        }
        fn weapon_class(&self) -> Option<u32> {
            self.1
        }
        fn at_war(&self) -> bool {
            false
        }
    }

    const SET: &str = r#"<animationSet>
        <animation job="1" distance="2.3"><variant>walk.ska</variant></animation>
        <animation job="2" distance="4.8"><variant>run.ska</variant></animation>
    </animationSet>"#;

    fn ask(job: Option<JobKind>, phase: Phase, speed: f32) -> ClipRequest {
        let set = AnimSet::parse(SET.as_bytes());
        let state = AnimState {
            job,
            phase,
            job_start: 10,
            job_end: 24,
            speed,
            spell: Some(7),
        };
        JobPolicy::new(Crossfade::default(), 2.3, 4.8).clip(&Fake(state, Some(2)), Some(&set))
    }

    #[test]
    fn each_job_asks_for_its_visual_job_and_timing() {
        use JobKind as J;
        let alive = Phase::Alive;
        let stretch = Timing::Stretch { start: 10, end: 24 };
        for (job, vis, timing) in [
            (None, 0, Timing::Loop { rate: 1.0 }),
            (Some(J::Idle), 0, Timing::Loop { rate: 1.0 }),
            (Some(J::HitMelee), 8, stretch),
            (Some(J::HitRanged1), 15, stretch),
            (Some(J::HitRanged2), 10, stretch),
            (Some(J::Cast), 18, stretch),
            (Some(J::CastResolve), 19, stretch),
            (Some(J::InstantCast), 19, Timing::Once { start: 10 }),
        ] {
            let got = ask(job, alive, 0.0);
            assert_eq!((got.vis_job, got.timing), (vis, timing), "{job:?}");
            assert_eq!(got.select.weapon, Some(2));
        }
        assert_eq!(ask(Some(J::Cast), alive, 0.0).select.spell, Some(7));
        assert_eq!(ask(Some(J::Idle), alive, 0.0).select.spell, None);
        let die = ask(Some(J::Die), Phase::Dying, 0.0);
        assert_eq!((die.vis_job, die.timing), (12, Timing::Once { start: 10 }));
        let corpse = ask(Some(J::CorpseRot), Phase::Corpse, 0.0);
        assert_eq!((corpse.vis_job, corpse.timing), (12, Timing::Hold));
    }

    #[test]
    fn a_walk_picks_walk_or_run_by_speed_and_scales_the_rate_to_it() {
        let walk = Some(JobKind::Goto);
        let standing = ask(walk, Phase::Alive, 0.0);
        assert_eq!(standing.vis_job, 0, "waiting for the path");
        let slow = ask(walk, Phase::Alive, 2.3);
        assert_eq!((slow.vis_job, slow.timing), (1, Timing::Loop { rate: 1.0 }));
        let fast = ask(walk, Phase::Alive, 4.8);
        assert_eq!((fast.vis_job, fast.timing), (2, Timing::Loop { rate: 1.0 }));
        let Timing::Loop { rate } = ask(walk, Phase::Alive, 2.4).timing else {
            panic!("a walk loops");
        };
        assert!((rate - 2.4 / 2.3).abs() < 1e-6);
        // A set without distances: the walk type's speeds decide.
        let policy = JobPolicy::new(Crossfade::default(), 2.3, 4.8);
        let state = AnimState {
            job: walk,
            speed: 4.8,
            ..AnimState::default()
        };
        assert_eq!(policy.clip(&Fake(state, None), None).vis_job, 2);
    }

    #[test]
    fn the_crossfade_is_the_pair_entered_then_left_and_a_cut_when_unlisted() {
        let table = Crossfade::parse(
            br#"<crossFade startJob="kVisJobHit" duration="0.1">kVisJobIdle</crossFade>"#,
        );
        let policy = JobPolicy::new(table, 2.3, 4.8);
        assert!((policy.crossfade(0, 11) - 0.1).abs() < 1e-6);
        assert!(policy.crossfade(11, 0).abs() < 1e-9);
    }
}
