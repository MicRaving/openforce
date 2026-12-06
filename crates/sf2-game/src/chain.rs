// SPDX-License-Identifier: GPL-3.0-or-later
//! Chains and the per-figure job manager (`SF2-RULES-C-JOBS`, `SF2-WORLD-JOBS`).
//!
//! A figure owns one manager: an ordered list of chains, index 0 running, an idle chain when it
//! would be empty (`src: 0x0082E8A0`, `0x0082E990`, `0x0084E200` [decomp]). A running chain owns
//! at most one job. The queue rules live here and are pure; what a job does to the world (walk,
//! strike, die) is `jobs.rs`.

use crate::job::{Job, JobKind, JobResult};
use crate::path::{Node, RequestId};
use crate::spells::CastTarget;
use crate::world::EntityId;

/// What a chain is: the figure's current activity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChainKind {
    /// `CGdJobChainIdle`: one idle job after another (`src: 0x0084E3E0` [decomp]).
    Idle,
    /// Walk to a point `[x, z]` in world units.
    Goto {
        /// Where.
        dest: [f32; 2],
    },
    /// `CGdJobChainAttackMelee`: walk into reach of the target, then land one blow
    /// (`src: 0x0086CB80` [decomp]).
    AttackMelee {
        /// The figure to hit.
        target: EntityId,
    },
    /// `CGdJobChainDie`: the die job, then the corpse-rot job (`src: 0x00877A90` [decomp]).
    Die,
    /// `CGdJobChainAttackRanged`: walk into range of the target, draw (job 6), launch the
    /// projectile at the end of the draw, follow through (job 7) (`src: 0x0086BA50`, `0x0086BDD0`
    /// [decomp], `SF2-RULES-D-RANGED`).
    AttackRanged {
        /// The figure to shoot.
        target: EntityId,
    },
    /// The ranged command of `SF2-RULES-E-MELEE` (Salvo, 136 / 298): the draw job starts at once
    /// (no walk, the cast chain already walked into the spell's range), then the ordinary
    /// follow-through (`src: 0x0083E800`).
    RangedSpecial {
        /// The command record's id.
        spell: u32,
        /// The figure to shoot.
        target: EntityId,
    },
    /// `CGdJobChainCastSpell`: walk into range, cast job, payment and effect
    /// (`src: 0x0083F190`, `0x0083EF00` [decomp], `SF2-RULES-E-CAST`).
    Cast {
        /// The spell record's id.
        spell: u32,
        /// What it aims at.
        target: CastTarget,
    },
}

impl ChainKind {
    /// The chain's name for events.
    #[must_use]
    pub fn tag(self) -> ChainTag {
        match self {
            Self::Idle => ChainTag::Idle,
            Self::Goto { .. } => ChainTag::Goto,
            Self::AttackMelee { .. } => ChainTag::AttackMelee,
            Self::Die => ChainTag::Die,
            Self::AttackRanged { .. } => ChainTag::AttackRanged,
            Self::RangedSpecial { .. } => ChainTag::RangedSpecial,
            Self::Cast { .. } => ChainTag::Cast,
        }
    }
}

/// The kind of a chain without its data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChainTag {
    /// An idle chain.
    Idle,
    /// A walk chain.
    Goto,
    /// A melee attack chain.
    AttackMelee,
    /// A die chain.
    Die,
    /// A ranged attack chain.
    AttackRanged,
    /// A ranged command's chain (the draw job at once, `SF2-RULES-E-MELEE`).
    RangedSpecial,
    /// A cast chain.
    Cast,
}

/// One chain: its kind, the flag word's bits and the job it runs now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chain {
    /// What it is.
    pub kind: ChainKind,
    /// Flag bit 0: the chain has been attached (started) once.
    pub attached: bool,
    /// Flag bit 1: suspended. Nothing suspends a chain yet (the critical-hit chain is open).
    pub suspended: bool,
    /// The cancel mark (`+0xc`).
    pub cancelled: bool,
    /// The job it runs, if any.
    pub job: Option<Job>,
}

impl Chain {
    /// A fresh, unattached chain.
    #[must_use]
    pub fn new(kind: ChainKind) -> Self {
        Self {
            kind,
            attached: false,
            suspended: false,
            cancelled: false,
            job: None,
        }
    }
}

/// How far a figure is through its death (`SF2-RULES-C-JOBS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// Alive (or never tracked).
    Alive,
    /// The die job runs.
    Dying,
    /// The corpse lies; the rot job runs.
    Corpse,
    /// The figure has left the world (no corpse, or the rot ended).
    Gone,
}

/// The walk of a Goto job: the path asked of the scheduler and the waypoints walked.
#[derive(Debug, Clone, PartialEq)]
pub struct Motion {
    /// Where the walk ends, `[x, z]`.
    pub dest: [f32; 2],
    /// The attack target a melee approach follows.
    pub follow: Option<EntityId>,
    /// The attack range `(min, max)` a ranged approach stops in (`SF2-RULES-D-RANGED`); `None`
    /// for a walk that stops on arrival or in melee reach.
    pub range: Option<crate::ranged::RangedAttack>,
    /// The path request still waiting in the scheduler.
    pub request: Option<RequestId>,
    /// The goal node the last request asked for.
    pub goal: Node,
    /// The waypoints, `[x, z]` in world units.
    pub waypoints: Vec<[f32; 2]>,
    /// The next waypoint to walk to.
    pub next: usize,
    /// Ticks the figure could not move (steered into a wall of figures).
    pub stuck: u32,
    /// Ticks spent waiting for a path.
    pub waited: u32,
    /// The earliest tick a followed target may cause another path request.
    pub repath_at: u64,
}

/// What the job machine tells the outside (the "AI is notified" calls of the original, and the
/// moments a test or a renderer wants to see).
#[derive(Debug, Clone, PartialEq)]
pub enum JobEvent {
    /// A chain finished. `ai_code` is the code the original passes to the figure's AI
    /// (`src: 0x00801DE0` [decomp]): 1 after a melee chain ended in a blow or in reach lost,
    /// 3 to 5 after a failure, 0 for no notification.
    ChainEnded {
        /// The tick.
        tick: u64,
        /// Whose chain.
        entity: EntityId,
        /// Which chain.
        chain: ChainTag,
        /// The chain's result.
        result: JobResult,
        /// The code handed to the AI, 0 for none.
        ai_code: u8,
    },
    /// A melee blow was struck (step 3 of the hit job).
    Blow {
        /// The tick.
        tick: u64,
        /// The tick the hit job started on.
        job_start: u64,
        /// The attacker.
        attacker: EntityId,
        /// The victim.
        victim: EntityId,
        /// Did the hit roll succeed?
        hit: bool,
        /// The health taken.
        damage: f32,
        /// Did the victim reach 0 health?
        killed: bool,
    },
    /// The die job of a figure started.
    Died {
        /// The tick.
        tick: u64,
        /// The figure.
        entity: EntityId,
    },
    /// The figure left the world: its die job left no corpse, or its corpse rotted.
    Removed {
        /// The tick.
        tick: u64,
        /// The figure.
        entity: EntityId,
    },
}

/// One figure's job state: the chain queue, the walk and how far its death has gone.
#[derive(Debug, Clone, PartialEq)]
pub struct FigureJobs {
    /// The queue; index 0 runs.
    pub chains: Vec<Chain>,
    /// The walk of the running Goto job.
    pub motion: Option<Motion>,
    /// The death phase.
    pub phase: Phase,
}

impl FigureJobs {
    /// A figure standing idle: one idle chain (the manager never holds none).
    #[must_use]
    pub fn new() -> Self {
        Self {
            chains: vec![Chain::new(ChainKind::Idle)],
            motion: None,
            phase: Phase::Alive,
        }
    }

    /// The running chain.
    #[must_use]
    pub fn front(&self) -> Option<&Chain> {
        self.chains.first()
    }

    /// The kind of the running job.
    #[must_use]
    pub fn running_job(&self) -> Option<JobKind> {
        self.front()?.job.map(|job| job.kind)
    }

    /// Append a chain (`addChain`, `src: 0x0082E8A0` [decomp]) after dropping the chains that are
    /// waiting. Dropping the waiting ones is **OpenForce's choice**: an order replaces whatever
    /// the figure had queued behind its current chain, so the newest order wins. Returns `true`
    /// when the new chain is not the only one, i.e. the running chain must now be cancelled
    /// (soft or hard as the caller says, `interrupt`).
    pub fn add_chain(&mut self, kind: ChainKind) -> bool {
        self.chains.truncate(1);
        self.chains.push(Chain::new(kind));
        self.chains.len() > 1
    }

    /// Remove the running chain (`removeChain`, `src: 0x0082E990` [decomp]); an empty queue gets a
    /// fresh idle chain. Returns the removed chain.
    pub fn remove_front(&mut self) -> Option<Chain> {
        if self.chains.is_empty() {
            return None;
        }
        let removed = self.chains.remove(0);
        if self.chains.is_empty() {
            self.chains.push(Chain::new(ChainKind::Idle));
        }
        Some(removed)
    }

    /// A digest of the queue for the world's state hash.
    #[must_use]
    pub fn digest(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        let mut put = |v: u64| {
            for b in v.to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        put(self.phase as u64);
        for chain in &self.chains {
            put(chain.kind.tag() as u64);
            match chain.kind {
                ChainKind::Goto { dest } => {
                    put(u64::from(dest[0].to_bits()));
                    put(u64::from(dest[1].to_bits()));
                }
                ChainKind::AttackMelee { target } | ChainKind::AttackRanged { target } => {
                    put(u64::from(target.0));
                }
                ChainKind::RangedSpecial { spell, target } => {
                    put(u64::from(spell));
                    put(u64::from(target.0));
                }
                ChainKind::Cast { spell, target } => {
                    put(u64::from(spell));
                    for word in target.words() {
                        put(word);
                    }
                }
                _ => {}
            }
            put(u64::from(chain.attached) | u64::from(chain.cancelled) << 1);
            if let Some(job) = chain.job {
                put(job.kind.id().into());
                put(job.start);
                put(job.end);
                put(job.blow.unwrap_or(0));
                put(u64::from(job.blow_done));
            }
        }
        if let Some(motion) = &self.motion {
            put(motion.next as u64);
            put(motion.waypoints.len() as u64);
            put(u64::from(motion.stuck));
        }
        h
    }
}

impl Default for FigureJobs {
    fn default() -> Self {
        Self::new()
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(ChainKind {
    0 => Idle {},
    1 => Goto { dest: dest },
    2 => AttackMelee { target: target },
    3 => Die {},
    4 => AttackRanged { target: target },
    5 => Cast { spell: spell, target: target },
    6 => RangedSpecial { spell: spell, target: target },
});
crate::codec::codec_enum!(ChainTag {
    0 => Idle {}, 1 => Goto {}, 2 => AttackMelee {}, 3 => Die {}, 4 => AttackRanged {},
    5 => Cast {}, 6 => RangedSpecial {},
});
crate::codec::codec_struct!(Chain {
    kind,
    attached,
    suspended,
    cancelled,
    job
});
crate::codec::codec_enum!(Phase { 0 => Alive {}, 1 => Dying {}, 2 => Corpse {}, 3 => Gone {} });
crate::codec::codec_struct!(Motion {
    dest,
    follow,
    range,
    request,
    goal,
    waypoints,
    next,
    stuck,
    waited,
    repath_at,
});
crate::codec::codec_enum!(JobEvent {
    0 => ChainEnded { tick: tick, entity: entity, chain: chain, result: result, ai_code: ai_code },
    1 => Blow {
        tick: tick, job_start: job_start, attacker: attacker, victim: victim, hit: hit,
        damage: damage, killed: killed
    },
    2 => Died { tick: tick, entity: entity },
    3 => Removed { tick: tick, entity: entity },
});
crate::codec::codec_struct!(FigureJobs {
    chains,
    motion,
    phase
});

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn a_manager_starts_idle_and_a_new_chain_asks_the_running_one_to_stop() {
        let mut jobs = FigureJobs::new();
        assert_eq!(jobs.chains.len(), 1);
        assert_eq!(jobs.chains[0].kind, ChainKind::Idle);
        let must_cancel = jobs.add_chain(ChainKind::Goto { dest: [1.0, 2.0] });
        assert!(
            must_cancel,
            "not the only chain: the running one is cancelled"
        );
        assert_eq!(jobs.chains.len(), 2);
    }

    #[test]
    fn a_newer_order_replaces_the_chains_waiting_behind_the_running_one() {
        let mut jobs = FigureJobs::new();
        jobs.add_chain(ChainKind::Goto { dest: [1.0, 1.0] });
        jobs.add_chain(ChainKind::Goto { dest: [9.0, 9.0] });
        assert_eq!(jobs.chains.len(), 2, "idle (running) and the newest order");
        assert_eq!(jobs.chains[1].kind, ChainKind::Goto { dest: [9.0, 9.0] });
    }

    #[test]
    fn removing_the_last_chain_leaves_an_idle_one() {
        let mut jobs = FigureJobs::new();
        let removed = jobs.remove_front().unwrap();
        assert_eq!(removed.kind, ChainKind::Idle);
        assert_eq!(jobs.chains.len(), 1);
        assert_eq!(jobs.chains[0].kind, ChainKind::Idle);
        assert!(!jobs.chains[0].attached, "a fresh chain, not yet started");
    }

    #[test]
    fn removing_the_front_starts_the_next_chain_in_line() {
        let mut jobs = FigureJobs::new();
        jobs.add_chain(ChainKind::Die);
        jobs.remove_front();
        assert_eq!(jobs.chains.len(), 1);
        assert_eq!(jobs.chains[0].kind, ChainKind::Die);
    }
}
