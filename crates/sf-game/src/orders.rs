// SPDX-License-Identifier: GPL-3.0-or-later
//! Orders and the queue a figure holds behind its current one (INPUT-01-21).
//!
//! The engine gives a figure **one** pending-record slot (`next_job`, record +573): every order
//! clears it and writes its own job there, and the next pass of the job loop switches to it
//! (FIG-JOB-04). The one order that does not overwrite is a Shift move order: command `0xFEB`
//! hands the selection a list of waypoint cells, and the walk job (38) keeps the remaining cells
//! in the job record's own vector, popping one per arrival (`0x006C4CC0`); a fresh un-shifted
//! order clears the record — and with it the vector (`0x006C4E70`). See INPUT-01-21 for the
//! addresses.
//!
//! OpenForce generalises that vector to every order type: [`OrderMode::Queue`] appends the order
//! behind whatever the figure is doing, [`OrderMode::Now`] replaces the activity and drops the
//! queue, and a finished order starts the oldest queued one.

use crate::figure::{figure_flags, Figure};
use crate::handlers::{Switched, MELEE_ACTION};
use crate::job::{job_flags, JobId, JobRecord, JobTarget};
use crate::world::World;
use crate::Cell;

/// How many orders wait behind the current one. The engine's waypoint vector has no fixed bound
/// (a `std::vector` that grows); this is OpenForce's no-unbounded-growth bound.
pub const MAX_QUEUED_ORDERS: usize = 16;

/// How many Shift marks a figure's walk list holds at most: the engine's mark tool refuses an
/// eleventh cell (`0x00A3BC30` tests `(end - begin) & !3 != 0x28`, ten 4-byte cells; 0x00A3BED0
/// finds a cell, 0x00A3BF20 erases it).
pub const MAX_WALK_MARKS: usize = 10;

/// A cell mark that takes the cell out of a walk's standing places (0x100: a worker's work
/// mark, the same bit `nudge` and the script goto skip).
const WORK_MARK: u16 = 0x0100;

impl World {
    /// A ground click's walk (INPUT-01-03, owner finding 11-06): like [`World::order_walk`], but a
    /// destination the walker cannot stand on — no path bits, blocked, or in another walk sector —
    /// is replaced by the nearest standing cell in the engine's offset spiral around the click
    /// (0x006C1BA0, the table the group spread 0x006FBFF5 walks), so a click on a wall or the far
    /// side of a cliff walks to the closest reachable spot instead of stopping.
    pub fn order_walk_near(&mut self, index: u16, to: Cell, run: bool) {
        let target = match self.figure(index) {
            Some(f) if !self.standable_cell(f, to) => {
                self.standing_place_in_spiral(index, to).unwrap_or(to)
            }
            _ => to,
        };
        self.order_walk(index, target, run);
    }

    /// Whether `cell` is a place the walker may stand: on the map, has path bits, is not blocked
    /// and lies in the walker's own sector (PATH-01-07).
    fn standable_cell(&self, f: &Figure, cell: Cell) -> bool {
        let Some(state) = self.grid.cell(cell) else {
            return false;
        };
        state.path_bits != 0
            && state.flags & crate::map::cell_flags::BLOCKED == 0
            && state.sector == self.grid.sector(f.cell)
    }

    /// The nearest standing place around `centre` in the engine's offset-spiral order
    /// (0x006C1BA0, first [`crate::formation::SPREAD_LIMIT`]+1 entries): on the map, path bits,
    /// no work mark, the walker's sector, and not held by a figure that stays put. `None` when
    /// none qualifies.
    pub(crate) fn standing_place_in_spiral(&self, index: u16, centre: Cell) -> Option<Cell> {
        let own = self.figure(index)?.cell;
        let sector = self.grid.sector(own);
        let occupants = self.occupants(index);
        let size = i32::from(self.grid.size());
        for &(dx, dy) in crate::spells::spiral()
            .iter()
            .take(crate::formation::SPREAD_LIMIT + 1)
        {
            let x = i32::from(centre.x) + i32::from(dx);
            let y = i32::from(centre.y) + i32::from(dy);
            if x < 0 || y < 0 || x >= size || y >= size {
                continue;
            }
            let cell = Cell::new(x as u16, y as u16);
            let Some(state) = self.grid.cell(cell) else {
                continue;
            };
            if state.path_bits == 0 || state.flags & WORK_MARK != 0 || state.sector != sector {
                continue;
            }
            if occupants.get(&cell) == Some(&crate::path::Occupant::Stationary) {
                continue;
            }
            return Some(cell);
        }
        None
    }
}

/// One order a figure can be given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Walk to a cell (INPUT-01-03).
    Walk { to: Cell, run: bool },
    /// Attack a figure (INPUT-01-04).
    ///
    /// `all` is command `0xFB8`'s third byte (`0x006A0140` -> `0x006FBD4C` ->
    /// `0x006FAF7A`'s 3rd argument, the validator's `0x006F85B2` too): the relation test is
    /// skipped, so a non-hostile figure is a legal target - the engine's AttackAll cursor
    /// (`0x00A38BD0`, modifier mask `0x10` = Alt + right click). `forced` is its fourth byte
    /// (`0x006FAF7A`'s 4th argument): a figure target gets **50000** hate instead of 5000 - the
    /// AttackForced cursor (`0x00A38C00`, mask `0xC` = Ctrl + right click).
    Attack {
        target: u16,
        all: bool,
        forced: bool,
    },
    /// Attack a building (INPUT-01-04, target kind 2): job 141 walks to an access cell of the
    /// footprint and the blows land from there (COMBAT-01-14). `all` is the same `0xFB8` byte:
    /// the relation test `0x006DA2C0` is skipped, so a building of a non-hostile side (the
    /// player's own, an ally's) is a legal target only when it is set.
    AttackBuilding { building: u16, all: bool },
    /// Attack a monument or bindstone (target kind 3; 0x006FAF7A arms job 8): the figure walks
    /// to a standing place beside the stone and its blows drain the slot's power
    /// (0x006B7D70 -> 0x00754CB0, RTS-01-48). `all` is command `0xFB8`'s third byte, the
    /// attack-anything modifier: the engine's player click never sets it for a stone (no
    /// `...AttackMonumentAll` cursor, RTS-01-122), but a script's `AttackTarget{FriendlyFire =
    /// TRUE}` does (0x006F85B2's third argument, SCRIPT-02-37) and then the relation test
    /// 0x0069B5E0 is skipped - the only engine path onto a friendly stone.
    AttackMonument { object: u16, all: bool },
    /// Talk to a figure (INPUT-01-05); the merchant is the same walk.
    Talk { npc: u16 },
    /// Talk to a scripted map object (INPUT-01-07, target kind 3): the same job 110.
    TalkObject { object: u16 },
    /// Cast `spell` at a figure or a map position (INPUT-01-08).
    Cast { spell: u16, target: CastTarget },
    /// Stand the figure down (INPUT-01: the player's stop, the engine's order cancel). The step
    /// in progress finishes first (`may_switch`), so a walker is never left between two cells.
    Stop,
    /// Attack-move (H10, ours): walk to the cell and engage the enemies met on the way.
    AttackMove { to: Cell },
    /// Patrol (H10, ours): attack-walk to the cell and back to the start, again and again. With
    /// [`OrderMode::Queue`] the cell is one more waypoint.
    Patrol { to: Cell },
}

/// Where a cast order points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastTarget {
    Figure(u16),
    /// Target kinds 4/5: the position spells (SPELL-01).
    Ground(Cell),
}

/// How a new order meets the figure's current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderMode {
    /// Cancel the activity and drop every queued order (0x006FA3CE, 0x006C4E70).
    Now,
    /// Append behind the current order and behind the ones already queued (Shift).
    Queue,
}

impl World {
    /// Give a figure one order. Returns `false` when the figure does not exist or the queue is
    /// full ([`MAX_QUEUED_ORDERS`]).
    pub fn issue(&mut self, index: u16, order: Order, mode: OrderMode) -> bool {
        if let Order::AttackMove { to } | Order::Patrol { to } = order {
            let add = mode == OrderMode::Queue;
            if !add {
                self.leave_formation(index);
                self.leave_through_door(index);
            }
            return self.route_order(index, to, matches!(order, Order::Patrol { .. }), add);
        }
        // The talk validator (0x0069A020, DIALOG-01-27): a figure that is not in an idle job
        // (it fights, flees, casts) or is dead is no talk target; the order is not given.
        if let Order::Talk { npc } = order {
            if !self.talk_target_valid(npc) {
                return false;
            }
        }
        // The attack orders run their validator here (0x006F85B2, INPUT-01-04) - the player's
        // clicks reach the world through `Command::Issue`, so this is the load-bearing gate for
        // both the mouse and the scripts. A refused order changes nothing (no cancel, no job, no
        // hate): the validator runs before the record.
        if let Order::Attack { target, all, .. } = order {
            if !self.attack_order_valid(index, target, all) {
                return false;
            }
        }
        // Target kind 2: the building must stand and pass the relation test 0x006DA2C0 unless
        // the order's `all` byte skips it. No figure is ordered against its own player's
        // building without it (`World::own_building`).
        if let Order::AttackBuilding { building, all } = order {
            if !self.building_attack_order_valid(index, building, all) {
                return false;
            }
        }
        // Target kind 3: the relation test 0x0069B5E0 - a monument of the figure's own side is
        // no target, a stone another side holds is (`World::monument_attack_order_valid`). The
        // `all` byte skips it, as it skips the figure and building arms.
        if let Order::AttackMonument { object, all } = order {
            if !self.monument_attack_order_valid(index, object, all) {
                return false;
            }
        }
        // The stop order's validator (0x006F91AD, INPUT-01-09): the engine refuses the stop for
        // a figure of another player or in a job `0x006E3A40` names (7, 0x0E, 0x44, 0x45, 0x4A,
        // 0x51, 0x8A). The world sees only the job half — the issuing player is the caller's
        // selection, not the world's — so a figure in one of those jobs keeps its job.
        if matches!(order, Order::Stop)
            && self
                .figure(index)
                .is_some_and(|f| !crate::world::stop_job_allowed(f.job.id))
        {
            return false;
        }
        self.place_order(index, order, mode)
    }

    /// [World::issue]'s body once the target validators have run: the job record, the queue and
    /// the aggro. The battle check's stone action enters here directly, without the attack
    /// command's validator ([World::order_attack_monument_auto]).
    fn place_order(&mut self, index: u16, order: Order, mode: OrderMode) -> bool {
        let from = self.figure(index).map_or(Cell::default(), |f| f.cell);
        let record = self.order_record(order, from, index);
        let issued = match mode {
            OrderMode::Now => {
                // An order of its own takes a figure out of its formation (0x006FA3CE); a walk
                // also leaves its workplace (RTS-01-20).
                let manual = self.manual_order(&order);
                self.leave_formation(index);
                if matches!(order, Order::Walk { .. }) {
                    self.leave_through_door(index);
                }
                self.rts.build_backlog.remove(&index);
                // The same cancel takes away the post a fight of its own would walk the figure
                // back to (march46, `docs/spec/INPUT-01.md` INPUT-01-R46-march46-1): the avatar's
                // chase base and a rune hero's `hunt_origin` are ours, the engine's memory is the
                // base point emptied below. Without it the idle check at the walk's end took the
                // figure back to where its last fight began.
                if matches!(
                    order,
                    Order::Walk { .. }
                        | Order::Talk { .. }
                        | Order::TalkObject { .. }
                        | Order::Stop
                ) {
                    self.hunt_origin.remove(&index);
                    // The base point is the ordered figure's own (0x006FA3CE empties the base
                    // point of the figure the order is for): the chase base goes only with an
                    // order to the avatar that set it. A free game's computer seats have avatars
                    // of their own (kind 10) that their seats walk about; their orders emptied
                    // the player's chase base, and the player's avatar then measured its chase
                    // limit from wherever it had got to (fix47).
                    if self.avatar_chase_owner == Some(index) {
                        self.avatar_chase_base = None;
                        self.avatar_chase_owner = None;
                    }
                }
                let Some(f) = self.figure_mut(index) else {
                    return false;
                };
                f.order_queue.clear();
                f.route = None;
                // The order's cancel empties the base point (0x006FA3CE writes the zero cell
                // through 0x006B67C0), and every order kind runs it: the walk 0x006FBBFB, the
                // attack 0x006FAF7A, the cast 0x006FB310, the follow 0x006FBBA0, the walk to an
                // object 0x006FBC91, the carrier orders 0x006FB12A/-B1CC/-B26E, the walk list
                // 0x006FD2A8, go-to-work 0x006FD4C7 and the stop 0x006FD571 (SCRIPT-01-B3). A
                // figure ordered anywhere therefore has no post: a fight called off on the way
                // stands it down where it is (`stand_down` 0x006F471A starts no job 6 with an
                // empty base point; it marks the spot of the first fight again, 0x006FA35B).
                f.destination = Cell::default();
                // A new order replaces the one in force: a walk or a talk ends the remembered
                // attack or cast (None), an attack or a cast at a figure becomes the new one.
                f.manual = manual;
                f.next_job = record;
                true
            }
            OrderMode::Queue => {
                // A figure with nothing to do starts the first Shift order at once, as the
                // engine's one-cell waypoint list does (0x006FC5EC -> 0x006FBBFB).
                let idle = self.figure(index).is_some_and(|f| {
                    matches!(f.job.id, JobId::NOTHING | JobId::WARRIOR_NOTHING)
                        && f.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0
                });
                // The mark tool's list holds ten cells at most (0x00A3BC30): an eleventh Shift
                // click on the ground is refused, not queued.
                if matches!(order, Order::Walk { .. })
                    && self
                        .figure(index)
                        .is_some_and(|f| Self::walk_marks(f) >= MAX_WALK_MARKS)
                {
                    return false;
                }
                let manual = self.manual_order(&order);
                let Some(f) = self.figure_mut(index) else {
                    return false;
                };
                if idle {
                    f.manual = manual;
                    f.next_job = record;
                    true
                } else if f.order_queue.len() >= MAX_QUEUED_ORDERS {
                    false
                } else {
                    f.order_queue.push_back(record);
                    true
                }
            }
        };
        if !issued {
            return false;
        }
        // The figure target's aggro (0x006FAF7A): **5000** into the **attacker's** own table, or
        // 50000 when the order carries the command's `forced` byte. A building or object target
        // writes none.
        if let Order::Attack { target, forced, .. } = order {
            if let Some(f) = self.figure_mut(index) {
                crate::combat::add_hate(f, target, if forced { 50_000 } else { 5_000 });
            }
        }
        true
    }

    /// The manual order an order puts in force ([`Figure::manual`]): an attack and a cast at a
    /// figure are resumed by the battle check; a walk, a talk and a cast at a position are not.
    fn manual_order(&self, order: &Order) -> Option<crate::figure::ManualOrder> {
        match order {
            Order::Attack { target, .. } => Some(crate::figure::ManualOrder {
                target: *target,
                action: MELEE_ACTION,
                sub: 1,
            }),
            Order::Cast {
                spell,
                target: CastTarget::Figure(figure),
            } => Some(crate::figure::ManualOrder {
                target: *figure,
                action: self.handlers.spells.row(*spell).map_or(0, |s| s.line),
                sub: *spell,
            }),
            _ => None,
        }
    }

    /// The manual order a job record puts in force, for a queued order starting (the same rule
    /// as [`World::manual_order`], read back off the record).
    fn manual_from_record(&self, record: &JobRecord) -> Option<crate::figure::ManualOrder> {
        if record.target.kind != 1 {
            return None;
        }
        match record.action_type {
            MELEE_ACTION => Some(crate::figure::ManualOrder {
                target: record.target.index,
                action: MELEE_ACTION,
                sub: record.action_sub,
            }),
            // A spell's action type is below the weapons' (0x00679F40).
            line if (1..MELEE_ACTION).contains(&line) => Some(crate::figure::ManualOrder {
                target: record.target.index,
                action: line,
                sub: record.action_sub,
            }),
            _ => None,
        }
    }

    /// The job record an order becomes (INPUT-01-02: job, flags, target, action). `from` is the
    /// ordered figure's cell, for the orders that pick a spot by it.
    pub(crate) fn order_record(&self, order: Order, from: Cell, index: u16) -> JobRecord {
        match order {
            Order::Walk { to, run } => JobRecord {
                id: JobId::GOTO,
                flags: job_flags::MANUAL_JOB_CHANGE | if run { job_flags::RUN_MODE } else { 0 },
                walking_mode: 1,
                walk_to: (to.x, to.y),
                ..JobRecord::default()
            },
            Order::Attack { target, .. } => JobRecord {
                id: JobId::MANUAL_WALK_TO_TARGET,
                flags: job_flags::MANUAL_JOB_CHANGE,
                walking_mode: 1,
                target: JobTarget {
                    kind: 1,
                    index: target,
                    x: 0,
                    y: 0,
                },
                action_type: MELEE_ACTION,
                action_sub: 1,
                ..JobRecord::default()
            },
            Order::AttackBuilding { building, all } => {
                // INPUT-01-04 (kind 2): next.job = 141, walk_to = the building's access cell,
                // action 10000 (the blow, even for a figure with a bow). The access cell is a
                // free standing cell beside the footprint, chosen at order time; the traced
                // orders wrote a different one each time (T-001 ticks 8567, 8863). The order's
                // `all` byte rides the record as `ATTACK_ANYTHING`, so the blow applies it to the
                // listed deviation's owner test (RTS-01-121, `World::own_building`).
                let at = self.building_access(building, from).unwrap_or_default();
                JobRecord {
                    id: JobId::WALK_TO_ATTACK_BUILDING,
                    flags: job_flags::MANUAL_JOB_CHANGE
                        | if all { job_flags::ATTACK_ANYTHING } else { 0 },
                    walking_mode: 1,
                    target: JobTarget {
                        kind: 2,
                        index: building,
                        x: 0,
                        y: 0,
                    },
                    walk_to: (at.x, at.y),
                    action_type: MELEE_ACTION,
                    action_sub: 1,
                    ..JobRecord::default()
                }
            }
            Order::AttackMonument { object, .. } => {
                // Target kind 3 (0x006FAF7A arms job 8 for such a record): job 8 walks to a free
                // slot of the stone (RTS-01-110), then the blow (action 10000) lands there. The
                // validator refused an order with no free slot, so the pick answers a cell here.
                let at = self.monument_attack_spot(index, object).unwrap_or(from);
                JobRecord {
                    id: JobId::WALK_TO_ATTACK_MONUMENT,
                    flags: job_flags::MANUAL_JOB_CHANGE,
                    walking_mode: 1,
                    target: JobTarget {
                        kind: 3,
                        index: object,
                        x: 0,
                        y: 0,
                    },
                    walk_to: (at.x, at.y),
                    action_type: MELEE_ACTION,
                    action_sub: 1,
                    ..JobRecord::default()
                }
            }
            Order::Talk { npc } => JobRecord {
                id: JobId::WALK_TO_NPC,
                flags: job_flags::MANUAL_JOB_CHANGE,
                target: JobTarget {
                    kind: 1,
                    index: npc,
                    x: 0,
                    y: 0,
                },
                ..JobRecord::default()
            },
            Order::TalkObject { object } => {
                let at = self.map_objects.object(object).map_or(from, |o| o.cell);
                JobRecord {
                    id: JobId::WALK_TO_NPC,
                    flags: job_flags::MANUAL_JOB_CHANGE,
                    target: JobTarget {
                        kind: 3,
                        index: object,
                        x: at.x,
                        y: at.y,
                    },
                    ..JobRecord::default()
                }
            }
            Order::Cast { spell, target } => {
                let line = self.handlers.spells.row(spell).map_or(0, |s| s.line);
                let target = match target {
                    CastTarget::Figure(figure) => JobTarget {
                        kind: 1,
                        index: figure,
                        x: 0,
                        y: 0,
                    },
                    CastTarget::Ground(cell) => JobTarget {
                        kind: 4,
                        index: 0,
                        x: cell.x,
                        y: cell.y,
                    },
                };
                JobRecord {
                    id: JobId::MANUAL_WALK_TO_TARGET,
                    flags: job_flags::MANUAL_JOB_CHANGE,
                    walking_mode: 1,
                    target,
                    action_type: line,
                    action_sub: spell,
                    ..JobRecord::default()
                }
            }
            Order::AttackMove { to } | Order::Patrol { to } => JobRecord {
                id: JobId::GOTO,
                flags: job_flags::MANUAL_JOB_CHANGE | job_flags::RUN_MODE,
                walking_mode: 1,
                walk_to: (to.x, to.y),
                ..JobRecord::default()
            },
            // The stop enters the idle job; the walk step in progress finishes first
            // (FIG-JOB-04's `may_switch`).
            Order::Stop => JobRecord {
                id: JobId::WARRIOR_NOTHING,
                flags: job_flags::MANUAL_JOB_CHANGE,
                ..JobRecord::default()
            },
        }
    }

    // ---- the queue's wrappers, one per order kind ------------------------------------------

    /// Stand the figure down now: cancel the activity in force and drop the queue (INPUT-01's
    /// stop). The step in progress finishes, then the figure idles — the RPG walk's release and
    /// a stop key both use it.
    pub fn order_stop(&mut self, index: u16) {
        let _ = self.issue(index, Order::Stop, OrderMode::Now);
    }

    /// Queue a walk behind the figure's current order.
    pub fn queue_walk(&mut self, index: u16, to: Cell, run: bool) -> bool {
        self.issue(index, Order::Walk { to, run }, OrderMode::Queue)
    }

    /// Queue an attack behind the figure's current order.
    pub fn queue_attack(&mut self, index: u16, target: u16) -> bool {
        self.issue(
            index,
            Order::Attack {
                target,
                all: false,
                forced: false,
            },
            OrderMode::Queue,
        )
    }

    /// Order `index` to attack building `target` (INPUT-01-04, target kind 2). `all` skips the
    /// relation test `0x006DA2C0` (the player's attack-anything modifier, command `0xFB8`'s third
    /// byte).
    pub fn order_attack_building(&mut self, index: u16, target: u16) -> bool {
        self.issue(
            index,
            Order::AttackBuilding {
                building: target,
                all: false,
            },
            OrderMode::Now,
        )
    }

    /// A building attack the figure starts itself - its battle check's (0x0075BB20 -> 0x006F4916) or
    /// a wave member's beside the wall - and not an order: no manual bit, so the check goes on
    /// looking at the enemies around it.
    pub(crate) fn order_attack_building_auto(&mut self, index: u16, target: u16) -> bool {
        let given = self.order_attack_building(index, target);
        if given {
            self.mark_own_attack(index);
        }
        given
    }

    /// Marks the pending building or stone attack as the figure's own (`switch_pending` gives a
    /// record with `CHECK_BATTLE` no manual bit, as it does for the battle AI's casts). A computer
    /// seat uses it too: its army razes a town and still answers whoever hits it (ours).
    pub fn mark_own_attack(&mut self, index: u16) {
        if let Some(f) = self.figure_mut(index) {
            f.next_job.flags |= job_flags::CHECK_BATTLE;
        }
    }

    /// Queue an attack on a building behind the figure's current order.
    pub fn queue_attack_building(&mut self, index: u16, target: u16) -> bool {
        self.issue(
            index,
            Order::AttackBuilding {
                building: target,
                all: false,
            },
            OrderMode::Queue,
        )
    }

    /// Attack a monument or bindstone now (the engine's monument-attack order, command `0xFB8`,
    /// 0x00A3A5B0 -> 0x007568B0 -> 0x006FAF7A: a kind-3 target arms job 8; RTS-01-48). The
    /// player's click passes `all = false` (RTS-01-122); a script's `AttackTarget` passes its
    /// `FriendlyFire` byte ([`World::order_attack_checked`]).
    pub fn order_attack_monument(&mut self, index: u16, object: u16) -> bool {
        self.order_attack_monument_checked(index, object, false)
    }

    /// [`World::order_attack_monument`] with the attack-anything byte: `all` skips the relation
    /// test 0x0069B5E0, so a stone of the figure's own side is a legal target (SCRIPT-02-37's
    /// only path onto a friendly stone, RTS-01-122).
    pub fn order_attack_monument_checked(&mut self, index: u16, object: u16, all: bool) -> bool {
        self.issue(index, Order::AttackMonument { object, all }, OrderMode::Now)
    }

    /// The battle check's stone action (RTS-01-118): the engine's decision starts job 8 through
    /// the job dispatcher (0x006DEB30), not through the attack command, and that dispatcher asks
    /// 0x006BBF70 for a slot itself - it gives the figure its idle when every slot is taken. So
    /// the attack validator's free-slot arm (0x006F85B2's kind-3 branch, RTS-01-123) is not this
    /// path's gate: the pick already tested that the stone is held, powered and hostile
    /// (`World::battle_pick_monument`), and the figure still wins the pick when no slot is free
    /// (0x0075C5C1's -1 cost); ours returns `false` then, so the battle check falls through to its
    /// stand-down (the dispatcher's generic idle, RTS-01-110). Ours, a model of the decision; no
    /// trace holds the AI's stone action.
    pub(crate) fn order_attack_monument_auto(&mut self, index: u16, object: u16) -> bool {
        if self.monument_attack_spot(index, object).is_none() {
            return false;
        }
        let given = self.place_order(
            index,
            Order::AttackMonument { object, all: false },
            OrderMode::Now,
        );
        if given {
            self.mark_own_attack(index);
        }
        given
    }

    /// Queue an attack on a monument behind the figure's current order.
    pub fn queue_attack_monument(&mut self, index: u16, object: u16) -> bool {
        self.issue(
            index,
            Order::AttackMonument { object, all: false },
            OrderMode::Queue,
        )
    }

    /// Queue a talk order behind the figure's current order.
    pub fn queue_talk(&mut self, index: u16, npc: u16) -> bool {
        self.issue(index, Order::Talk { npc }, OrderMode::Queue)
    }

    /// Queue a cast at a figure behind the figure's current order.
    pub fn queue_cast(&mut self, index: u16, spell: u16, target: u16) -> bool {
        self.issue(
            index,
            Order::Cast {
                spell,
                target: CastTarget::Figure(target),
            },
            OrderMode::Queue,
        )
    }

    /// Queue a cast at a map position behind the figure's current order.
    pub fn queue_cast_at(&mut self, index: u16, spell: u16, at: Cell) -> bool {
        self.issue(
            index,
            Order::Cast {
                spell,
                target: CastTarget::Ground(at),
            },
            OrderMode::Queue,
        )
    }

    /// Queue a walk at a clicked cell for every figure of a selection, each getting its own cell
    /// of the offset spiral (FORMATION-01-01). A queued group order does not make a formation
    /// walk as one: every member queues its own leg (ours).
    pub fn queue_group_walk(
        &mut self,
        figures: &[u16],
        click: Cell,
        run: bool,
    ) -> Vec<(u16, Cell)> {
        let live: Vec<u16> = figures
            .iter()
            .copied()
            .filter(|&index| {
                self.figure(index).is_some_and(|f| {
                    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                })
            })
            .collect();
        let cells = crate::formation::spread_cells(&self.grid, click, live.len());
        let mut given = Vec::new();
        for (index, cell) in live.into_iter().zip(cells) {
            let there = self.figure(index).map(|f| f.cell);
            let same_region =
                there.is_some_and(|from| self.grid.sector(from) == self.grid.sector(cell));
            if !same_region {
                continue;
            }
            if self.queue_walk(index, cell, run) {
                given.push((index, cell));
            }
        }
        given
    }

    // ---- starting the next queued order ----------------------------------------------------

    /// Start the oldest queued order, as the engine's job dispatcher does when an order ends.
    /// Returns `true` when an order was started. Orders whose figure target died in the meantime
    /// are dropped (ours: the engine's vector holds cells, which cannot die).
    pub(crate) fn advance_queued_order(&mut self, index: u16) -> bool {
        loop {
            let Some(f) = self.figure_mut(index) else {
                return false;
            };
            let Some(record) = f.order_queue.pop_front() else {
                return false;
            };
            if !self.queued_target_usable(&record) {
                continue;
            }
            // Starting a queued order takes the figure out of its formation; a walk also leaves
            // its workplace, as the order would have done when it was clicked.
            let manual = self.manual_from_record(&record);
            self.leave_formation(index);
            if record.id == JobId::GOTO {
                self.leave_workplace(index);
            }
            let Some(f) = self.figure_mut(index) else {
                return false;
            };
            f.manual = manual;
            f.next_job = record;
            match self.switch_pending(index) {
                Switched::Walk => {
                    // A walk starts in this pass; its first step runs on the next one.
                    if let Some(f) = self.figure_mut(index) {
                        f.countdown = 0;
                    }
                }
                Switched::No | Switched::Other => {}
            }
            return true;
        }
    }

    /// Whether a queued order still has something to act on.
    fn queued_target_usable(&self, record: &JobRecord) -> bool {
        match record.target.kind {
            // A figure target must still be alive.
            1 => self
                .figure(record.target.index)
                .is_some_and(Self::target_alive),
            // A building target must still stand (health above 0, COMBAT-01-14).
            2 => self
                .rts
                .records
                .get(&record.target.index)
                .is_some_and(|r| r.health > 0),
            _ => true,
        }
    }

    /// How many Shift marks (walk cells) the figure's list holds: the leg in force or pending and
    /// the queued walks (INPUT-01-21: the engine's waypoint vector holds the current leg too).
    fn walk_marks(f: &Figure) -> usize {
        let is_goto = |r: &JobRecord| r.id == JobId::GOTO;
        let pending = f.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0 && is_goto(&f.next_job);
        let current = f.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0 && is_goto(&f.job);
        usize::from(pending || current) + f.order_queue.iter().filter(|r| is_goto(r)).count()
    }

    /// Whether `cell` is one of the figure's Shift marks: the walk in force (or the pending one)
    /// or a queued walk (0x00A3BED0's lookup in the tool's list; the current leg is in the list).
    pub fn walk_mark(&self, index: u16, cell: Cell) -> bool {
        let at = |r: &JobRecord| r.id == JobId::GOTO && r.walk_to == (cell.x, cell.y);
        self.figure(index).is_some_and(|f| {
            (f.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0 && at(&f.next_job))
                || (f.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0 && at(&f.job))
                || f.order_queue.iter().any(at)
        })
    }

    /// Take the mark at `cell` out of the figure's list: a Shift click on a cell that already
    /// carries a mark removes it (0x00A3BED0 finds the cell, 0x00A3BF20 erases it; the add in
    /// 0x00A3BC30 runs the lookup first, so the list never holds a cell twice). The engine
    /// re-sends the shorter list (0x006FD2A8 cancels first); ours cancels the leg in force when
    /// it was the mark and starts the next queued order, and drops a queued walk otherwise.
    /// Returns whether a mark was removed.
    pub fn unqueue_walk(&mut self, index: u16, cell: Cell) -> bool {
        let at = |r: &JobRecord| r.id == JobId::GOTO && r.walk_to == (cell.x, cell.y);
        let walking_now = self.figure(index).is_some_and(|f| {
            (f.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0 && at(&f.next_job))
                || (f.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0 && at(&f.job))
        });
        if walking_now {
            // The list is re-sent without the mark: the leg in force stands down where it is and
            // the first remaining mark starts (0x006FD2A8's cancel, then the list order).
            let idle = JobRecord {
                id: JobId::WARRIOR_NOTHING,
                flags: job_flags::MANUAL_JOB_CHANGE,
                ..JobRecord::default()
            };
            let Some(f) = self.figure_mut(index) else {
                return false;
            };
            f.next_job = idle;
            f.manual = None;
            f.destination = Cell::default();
            let _ = self.switch_pending(index);
            self.advance_queued_order(index);
            return true;
        }
        let Some(f) = self.figure_mut(index) else {
            return false;
        };
        // The engine's list cannot hold a cell twice; the most recent copy is the one a removal
        // made by hand before this rule existed would leave behind.
        if let Some(pos) = f.order_queue.iter().rposition(&at) {
            f.order_queue.remove(pos);
            return true;
        }
        false
    }

    fn target_alive(target: &Figure) -> bool {
        !target.is_free() && !target.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::stats::AttributeId;

    fn world() -> World {
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::GOTO, 790),
            (JobId::MANUAL_WALK_TO_TARGET, 790),
        ]);
        let mut world = World::new(MapGrid::flat(48), jobs);
        let mut hero = Figure {
            owner: 1,
            cell: Cell::new(8, 8),
            destination: Cell::new(8, 8),
            ..Figure::default()
        };
        hero.stats.get_mut(AttributeId::WalkSpeed).base = 100;
        hero.stats.get_mut(AttributeId::Life).base = 50;
        hero.stats.get_mut(AttributeId::Stamina).base = 50;
        hero.job.id = JobId::WARRIOR_NOTHING;
        // The attack validator (0x006F85B2) wants an armed figure - a non-zero weapon band on
        // melee slot 1 (0x006B3050); the queue tests order attacks, so the hero carries one.
        hero.melee.min_range = 1;
        hero.melee.max_range = 1;
        world.insert(1, hero);
        world
    }

    /// Step until `done` holds or the budget runs out; `true` when it held.
    fn run_until(world: &mut World, ticks: u32, done: impl Fn(&World) -> bool) -> bool {
        let mut planner = crate::world::GridPlanner;
        for _ in 0..ticks {
            if done(world) {
                return true;
            }
            world.step(&mut planner);
        }
        done(world)
    }

    fn cell_is(world: &World, cell: Cell) -> bool {
        world.figure(1).is_some_and(|f| f.cell == cell)
    }

    /// The figure has entered the walk order to `next` (the previous one has ended).
    fn walking_to(world: &World, next: (u16, u16)) -> bool {
        world
            .figure(1)
            .is_some_and(|f| f.job.id == JobId::GOTO && f.job.walk_to == next)
    }

    fn is_idle(world: &World) -> bool {
        world.figure(1).is_some_and(|f| {
            f.job.id == JobId::WARRIOR_NOTHING
                && f.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0
        })
    }

    #[test]
    fn a_first_shift_order_starts_now_and_the_rest_wait_in_fifo_order() {
        let mut w = world();
        assert!(w.queue_walk(1, Cell::new(12, 8), false));
        assert_eq!(
            w.figure(1).unwrap().next_job.walk_to,
            (12, 8),
            "an idle figure starts the first order at once"
        );
        assert!(w.queue_walk(1, Cell::new(12, 12), false));
        assert!(w.queue_walk(1, Cell::new(8, 12), false));
        let f = w.figure(1).unwrap();
        assert_eq!(f.order_queue.len(), 2);
        let targets: Vec<(u16, u16)> = f.order_queue.iter().map(|record| record.walk_to).collect();
        assert_eq!(targets, vec![(12, 12), (8, 12)], "oldest first");

        assert!(run_until(&mut w, 120, |w| walking_to(w, (12, 12))));
        let f = w.figure(1).unwrap();
        assert_eq!(f.order_queue.len(), 1, "the second order is next");
        assert_eq!(f.job.id, JobId::GOTO, "the second order took over");
        assert_eq!(f.job.walk_to, (12, 12));
        assert_eq!(f.cell, Cell::new(12, 8), "the first waypoint was reached");

        assert!(run_until(&mut w, 120, |w| walking_to(w, (8, 12))));
        let f = w.figure(1).unwrap();
        assert!(f.order_queue.is_empty());
        assert_eq!(f.job.id, JobId::GOTO);
        assert_eq!(f.job.walk_to, (8, 12));
        assert_eq!(f.cell, Cell::new(12, 12));

        assert!(run_until(&mut w, 120, |w| {
            cell_is(w, Cell::new(8, 12)) && is_idle(w)
        }));
        assert!(
            w.figure(1).unwrap().order_queue.is_empty(),
            "the queue is empty"
        );
    }

    #[test]
    fn an_unshifted_order_clears_the_queue_and_walks_where_it_says() {
        let mut w = world();
        assert!(w.queue_walk(1, Cell::new(12, 8), false));
        assert!(w.queue_walk(1, Cell::new(20, 8), false));
        assert!(w.queue_walk(1, Cell::new(20, 20), false));
        assert_eq!(w.figure(1).unwrap().order_queue.len(), 2);
        w.issue(
            1,
            Order::Walk {
                to: Cell::new(8, 20),
                run: false,
            },
            OrderMode::Now,
        );
        assert!(w.figure(1).unwrap().order_queue.is_empty());
        assert!(run_until(&mut w, 400, |w| is_idle(w) && cell_is(w, Cell::new(8, 20))));
        let f = w.figure(1).unwrap();
        assert_eq!(f.cell, Cell::new(8, 20), "only the new order ran");
    }

    /// Owner finding 11-06: a ground click on a blocked cell walks to the nearest standing cell
    /// in the engine's offset-spiral order (0x006C1BA0) instead of falling idle.
    #[test]
    fn a_click_on_a_blocked_cell_walks_to_the_nearest_standing_cell() {
        let mut w = world();
        // The clicked cell (10,8) is closed; the spiral's first ring starts at (+1,0).
        assert!(w.grid.set_dynamic(Cell::new(10, 8), 0, 1, 0));
        w.order_walk_near(1, Cell::new(10, 8), true);
        let next = w.figure(1).unwrap().next_job;
        assert_eq!(next.id, JobId::GOTO);
        assert_eq!((next.walk_to.0, next.walk_to.1), (11, 8));
        assert!(run_until(&mut w, 60, |w| cell_is(w, Cell::new(11, 8))));
        let f = w.figure(1).unwrap();
        assert_eq!(f.cell, Cell::new(11, 8));
        assert!(!f.has_flag(crate::figure::figure_flags::NO_WAY_TO_TARGET));
        // An open click is kept as it is.
        w.order_walk_near(1, Cell::new(12, 8), true);
        let next = w.figure(1).unwrap().next_job;
        assert_eq!((next.walk_to.0, next.walk_to.1), (12, 8));
    }

    /// The queue's own bound (ours, a no-unbounded-growth guard; the engine's vector has none).
    /// Walks have their own, smaller bound (the mark tool's ten cells), so the queue is filled
    /// with consecutive attacks - the metadata record each order clears is not walked here.
    #[test]
    fn the_queue_holds_at_most_its_bound() {
        let mut w = world();
        // The attacks name a hostile figure (INPUT-01-04: the validator refuses a missing or
        // friendly target before the record is written).
        w.insert(
            2,
            Figure {
                owner: 2,
                cell: Cell::new(20, 8),
                ..Figure::default()
            },
        );
        // The first order runs; the next MAX_QUEUED_ORDERS queue and the one after is refused.
        assert!(w.queue_attack(1, 2));
        for _ in 0..MAX_QUEUED_ORDERS {
            assert!(w.queue_attack(1, 2));
        }
        assert_eq!(w.figure(1).unwrap().order_queue.len(), MAX_QUEUED_ORDERS);
        assert!(!w.queue_attack(1, 2));
        assert_eq!(w.figure(1).unwrap().order_queue.len(), MAX_QUEUED_ORDERS);
    }

    /// A Shift click on a cell that already carries a mark removes it (0x00A3BED0 finds it,
    /// 0x00A3BF20 erases it; a plain click's one-cell goto is no list and is not a mark).
    #[test]
    fn a_mark_clicked_again_leaves_the_list() {
        let mut w = world();
        assert!(w.queue_walk(1, Cell::new(12, 8), false));
        assert!(w.queue_walk(1, Cell::new(20, 8), false));
        assert!(w.queue_walk(1, Cell::new(20, 20), false));
        assert!(w.walk_mark(1, Cell::new(20, 8)), "the middle mark");
        // The leg in force is in the list too (0x007A81D0 reads the whole vector).
        assert!(w.walk_mark(1, Cell::new(12, 8)));
        assert!(w.unqueue_walk(1, Cell::new(20, 8)));
        assert!(!w.walk_mark(1, Cell::new(20, 8)), "the mark is gone");
        assert_eq!(w.figure(1).unwrap().order_queue.len(), 1);
        // A cell without a mark is not a removal.
        assert!(!w.unqueue_walk(1, Cell::new(30, 30)));
        // The first mark is the leg in force: removing it stands the figure down and starts the
        // one queued behind it (the engine re-sends the shorter list, 0x006FD2A8).
        assert!(w.unqueue_walk(1, Cell::new(12, 8)));
        assert!(run_until(&mut w, 200, |w| walking_to(w, (20, 20))
            || cell_is(w, Cell::new(20, 20))));
        assert!(w.figure(1).unwrap().order_queue.is_empty());
    }

    /// The mark list holds ten cells at most (0x00A3BC30 refuses an eleventh:
    /// `(end - begin) & !3 != 0x28`).
    #[test]
    fn the_mark_list_holds_ten_walks_at_most() {
        let mut w = world();
        assert!(w.queue_walk(1, Cell::new(12, 8), false), "the leg in force");
        for n in 0..(MAX_WALK_MARKS - 1) {
            assert!(
                w.queue_walk(1, Cell::new(10 + n as u16, 12), false),
                "mark {}",
                n + 2
            );
        }
        assert_eq!(
            World::walk_marks(w.figure(1).unwrap()),
            MAX_WALK_MARKS,
            "ten marks"
        );
        assert!(
            !w.queue_walk(1, Cell::new(9, 9), false),
            "an eleventh ground mark is refused"
        );
    }

    #[test]
    fn a_queued_order_whose_target_died_is_skipped() {
        let mut w = world();
        let mut mark = Figure {
            owner: 2,
            cell: Cell::new(30, 8),
            destination: Cell::new(30, 8),
            ..Figure::default()
        };
        mark.stats.get_mut(AttributeId::Life).base = 50;
        mark.job.id = JobId::WARRIOR_NOTHING;
        w.insert(2, mark);
        assert!(w.queue_walk(1, Cell::new(12, 8), false));
        assert!(w.queue_attack(1, 2));
        assert!(w.queue_walk(1, Cell::new(12, 12), false));
        // The target dies before its turn.
        if let Some(t) = w.figure_mut(2) {
            t.flags |= figure_flags::DEAD;
        }
        assert!(run_until(&mut w, 120, |w| walking_to(w, (12, 12))));
        let f = w.figure(1).unwrap();
        assert!(f.order_queue.is_empty(), "the dead attack was dropped");
        assert_eq!(f.job.id, JobId::GOTO, "the queued walk behind it ran");
        assert_eq!(f.job.walk_to, (12, 12));
    }

    #[test]
    fn a_queued_cast_keeps_its_spell_behind_a_walk() {
        let mut w = world();
        assert!(w.queue_walk(1, Cell::new(12, 8), false));
        assert!(w.queue_cast(1, 14, 2));
        let queued = w.figure(1).unwrap().order_queue.front().copied().unwrap();
        assert_eq!(queued.id, JobId::MANUAL_WALK_TO_TARGET);
        assert_eq!(queued.action_sub, 14, "the spell id is the action sub");
        assert_eq!(queued.target.index, 2);
    }

    /// An NPC with a dialog standing at `cell` in job `job` (slot 2).
    fn npc_in_job(w: &mut World, cell: Cell, job: JobId) {
        let npc = Figure {
            cell,
            destination: cell,
            npc_id: 77,
            flags: figure_flags::HAS_DIALOG,
            job: JobRecord {
                id: job,
                ..JobRecord::default()
            },
            ..Figure::default()
        };
        w.insert(2, npc);
    }

    /// L4 (DIALOG-01-27): the talk validator 0x0069A020 refuses a target that is not in the idle
    /// class: the avatar is not given the order.
    #[test]
    fn a_talk_order_on_a_fighting_figure_is_refused() {
        let mut w = world();
        // Job 40 (fight), 39 (chase), 125 (attack walk): no talk target.
        for job in [40, 39, 125] {
            npc_in_job(&mut w, Cell::new(10, 8), JobId(job));
            assert!(!w.talk_target_valid(2), "job {job} is no talk target");
            w.order_talk(1, 2);
            assert_ne!(
                w.figure(1).unwrap().next_job.id,
                JobId::WALK_TO_NPC,
                "job {job}: no order"
            );
            assert!(!w.queue_talk(1, 2), "job {job}: no queued order either");
        }
        // The idle class and a walking figure are talk targets.
        for job in [1, 42, 106, 140, 38] {
            npc_in_job(&mut w, Cell::new(10, 8), JobId(job));
            assert!(w.talk_target_valid(2), "job {job} is a talk target");
        }
        npc_in_job(&mut w, Cell::new(10, 8), JobId(42));
        w.order_talk(1, 2);
        assert_eq!(w.figure(1).unwrap().next_job.id, JobId::WALK_TO_NPC);
        // A dead figure is none, whatever its job.
        npc_in_job(&mut w, Cell::new(10, 8), JobId(42));
        w.figure_mut(2).unwrap().flags |= figure_flags::DEAD;
        assert!(!w.talk_target_valid(2));
    }

    /// L4: the target turns to a fight while the avatar walks up (or during the delay before the
    /// window): no dialog starts.
    #[test]
    fn a_target_that_begins_to_fight_before_the_dialog_starts_none() {
        use crate::handlers::GameEvent;
        for (fight_at, label) in [(0u32, "on arrival"), (3, "in the delay")] {
            let mut w = world();
            npc_in_job(&mut w, Cell::new(9, 8), JobId(42));
            w.order_talk(1, 2);
            let mut planner = crate::world::GridPlanner;
            let mut started = false;
            for tick in 0..60u32 {
                if tick == fight_at {
                    w.figure_mut(2).unwrap().job.id = JobId(40);
                }
                w.step(&mut planner);
                w.run_scheduled();
                started |= w
                    .take_events()
                    .iter()
                    .any(|e| matches!(e, GameEvent::DialogStarted { .. }));
            }
            assert!(!started, "{label}: no dialog starts with a fighting figure");
        }
        // The control: the same walk to a figure that keeps standing starts the dialog.
        let mut w = world();
        npc_in_job(&mut w, Cell::new(9, 8), JobId(42));
        w.order_talk(1, 2);
        let mut planner = crate::world::GridPlanner;
        let mut started = false;
        for _ in 0..60 {
            w.step(&mut planner);
            w.run_scheduled();
            started |= w
                .take_events()
                .iter()
                .any(|e| matches!(e, GameEvent::DialogStarted { .. }));
        }
        assert!(started, "a standing figure is talked to");
    }
    /// A building attack ordered through the command path (`Command::Issue`, what the player's
    /// right click sends) claims a free entry cell when job 141 starts (0x006DEA40: 0x006D9EC0
    /// picks it, 0x006C84C0 writes the claim). The order record's plain access cell is shared by
    /// figures ordered from one spot; the claim spreads the squad over the building's entries.
    #[test]
    fn a_building_attack_claims_an_entry_when_job_141_starts() {
        use crate::commands::{Command, CommandResult};
        use crate::footprint::{BuildingShape, FootprintCatalog};
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        let c = 2 * 65536;
        let mut shape = BuildingShape {
            valid: true,
            ..BuildingShape::default()
        };
        shape.outlines[0] = vec![(-c, -c), (c, -c), (c, c), (-c, c)];
        let mut catalog = FootprintCatalog::default();
        catalog.buildings.insert(1, shape);
        w.rts.footprints = Some(std::sync::Arc::new(catalog));
        w.rts.records.insert(
            7,
            BuildingRecord {
                cell: Cell::new(30, 30),
                owner: 2,
                kind: 1,
                health: 500,
                ..BuildingRecord::default()
            },
        );
        let entries: Vec<Cell> = w
            .building_entry_cells(7)
            .expect("the footprint lists entries")
            .into_iter()
            .map(|e| e.cell)
            .collect();
        assert!(entries.len() >= 3, "the square has entries on every side");
        for (slot, cell) in [
            (1u16, Cell::new(20, 30)),
            (2, Cell::new(20, 29)),
            (3, Cell::new(20, 31)),
        ] {
            let mut f = Figure {
                owner: 1,
                cell,
                destination: cell,
                ..Figure::default()
            };
            f.stats.get_mut(AttributeId::Life).base = 50;
            f.stats.get_mut(AttributeId::Stamina).base = 50;
            f.job.id = JobId::WARRIOR_NOTHING;
            f.melee.min_range = 1;
            f.melee.max_range = 1;
            w.insert(slot, f);
        }
        for slot in [1u16, 2, 3] {
            let answer = Command::Issue {
                figure: slot,
                order: Order::AttackBuilding {
                    building: 7,
                    all: false,
                },
                mode: OrderMode::Now,
            }
            .apply(&mut w);
            assert!(
                matches!(answer, CommandResult::Issued(true)),
                "figure {slot}'s building attack is issued"
            );
            let _ = w.switch_pending(slot);
            assert_eq!(
                w.figure(slot).unwrap().job.id,
                JobId::WALK_TO_ATTACK_BUILDING
            );
        }
        let mut claimed = Vec::new();
        for slot in [1u16, 2, 3] {
            let f = w.figure(slot).unwrap();
            let at = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
            assert!(
                entries.contains(&at),
                "figure {slot} walks to an entry: {at:?}"
            );
            claimed.push(at);
            assert_eq!(
                w.rts.entry_claims.get(&(7, at.x, at.y)),
                Some(&slot),
                "the claim is recorded for figure {slot}"
            );
        }
        claimed.sort();
        claimed.dedup();
        assert_eq!(
            claimed.len(),
            3,
            "the three figures take three different entries"
        );
    }
}
