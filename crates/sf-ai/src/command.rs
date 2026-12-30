// SPDX-License-Identifier: GPL-3.0-or-later
//! The commands a seat sends (AI-02-03): the same orders the player's clicks send, applied at
//! the tick boundary, each refused unless it names the seat's own live figures and buildings.

use sf_game::figure::figure_flags;
use sf_game::rts::ProductionItem;
use sf_game::{Cell, World};

/// One player command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Right click on the ground.
    Walk { figure: u16, to: Cell, run: bool },
    /// Right click on the ground with several figures selected (the group walk's spiral).
    GroupWalk { figures: Vec<u16>, to: Cell },
    /// Right click on a hostile figure.
    Attack { figure: u16, target: u16 },
    /// Right click on a hostile building.
    AttackBuilding { figure: u16, building: u16 },
    /// Right click on a monument or bindstone another player holds (the engine's job 8, RTS-01-48;
    /// the AI has no claim: the claim `0xFC9` is the UI's, RTS-01-50).
    AttackMonument { figure: u16, object: u16 },
    /// A spell from the bar on a figure.
    Cast {
        figure: u16,
        spell: u16,
        target: u16,
    },
    /// A spell from the bar on the ground.
    CastAt { figure: u16, spell: u16, at: Cell },
    /// The stop button.
    Stop { figure: u16 },
    /// The claim the UI makes when the avatar arrives at a monument.
    Claim { object: u16 },
    /// The monument's worker button.
    QueueWorker { monument: u16 },
    /// The monument's unit button.
    QueueUnit { monument: u16, unit: u16 },
    /// The hero monument's rune slot.
    SummonHero { monument: u16, slot: u8 },
    /// A plan placed with the given builders.
    Place {
        kind: u8,
        cell: Cell,
        builders: Vec<u16>,
    },
    /// Workers right-clicked on an own construction site.
    Build { workers: Vec<u16>, building: u16 },
    /// A worker right-clicked on a tree, a stone or ore.
    Gather { worker: u16, object: u16 },
    /// A worker right-clicked on an own building that takes workers.
    Employ { worker: u16, building: u16 },
    /// The army-level button.
    BuyArmyLevel { level: u8 },
    /// Bring the dead avatar back at a bindstone the seat holds (the post-mortem screen's
    /// button, command `0xFF1`, CAMPAIGN-01-16).
    Respawn,
}

impl Command {
    /// Every figure the command orders.
    fn figures(&self) -> Vec<u16> {
        match self {
            Command::Walk { figure, .. }
            | Command::Attack { figure, .. }
            | Command::AttackBuilding { figure, .. }
            | Command::AttackMonument { figure, .. }
            | Command::Cast { figure, .. }
            | Command::CastAt { figure, .. }
            | Command::Stop { figure } => vec![*figure],
            Command::GroupWalk { figures, .. } => figures.clone(),
            Command::Place { builders, .. } => builders.clone(),
            Command::Build { workers, .. } => workers.clone(),
            Command::Gather { worker, .. } | Command::Employ { worker, .. } => vec![*worker],
            _ => Vec::new(),
        }
    }

    /// The command with `avatar` dropped from it, for a seat whose avatar another player drives
    /// (AI-02-07): the avatar's own orders and the avatar-only `Claim` go, the economy, army and
    /// hero-summon commands stay. `None` when nothing of the command is left.
    pub fn without_avatar(self, avatar: Option<u16>) -> Option<Command> {
        let Some(avatar) = avatar else {
            return Some(self);
        };
        match self {
            Command::GroupWalk { mut figures, to } => {
                figures.retain(|f| *f != avatar);
                (!figures.is_empty()).then_some(Command::GroupWalk { figures, to })
            }
            // The UI's claim is the avatar's: the planner makes it.
            Command::Claim { .. } => None,
            cmd if cmd.figures().contains(&avatar) => None,
            cmd => Some(cmd),
        }
    }

    /// A short name for the logs.
    pub fn name(&self) -> &'static str {
        match self {
            Command::Walk { .. } => "walk",
            Command::GroupWalk { .. } => "group_walk",
            Command::Attack { .. } => "attack",
            Command::AttackBuilding { .. } => "attack_building",
            Command::AttackMonument { .. } => "attack_monument",
            Command::Cast { .. } => "cast",
            Command::CastAt { .. } => "cast_at",
            Command::Stop { .. } => "stop",
            Command::Claim { .. } => "claim",
            Command::QueueWorker { .. } => "queue_worker",
            Command::QueueUnit { .. } => "queue_unit",
            Command::SummonHero { .. } => "summon_hero",
            Command::Place { .. } => "place",
            Command::Build { .. } => "build",
            Command::Gather { .. } => "gather",
            Command::Employ { .. } => "employ",
            Command::BuyArmyLevel { .. } => "army_level",
            Command::Respawn => "respawn",
        }
    }
}

thread_local! {
    /// Why the last refused production or placement was refused (for the notes).
    static LAST_ERROR: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Why the last refused production or placement was refused.
pub fn last_error() -> String {
    LAST_ERROR.with(|l| l.borrow().clone())
}

fn owns_figure(world: &World, owner: u16, index: u16) -> bool {
    world.figure(index).is_some_and(|f| {
        !f.is_free()
            && f.owner == owner
            && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
    })
}

fn owns_monument(world: &World, owner: u16, object: u16) -> bool {
    world
        .rts
        .monuments
        .get(&object)
        .is_some_and(|m| m.owner == owner)
}

fn owns_building(world: &World, owner: u16, building: u16) -> bool {
    world
        .rts
        .records
        .get(&building)
        .is_some_and(|r| r.owner == owner)
}

/// Apply one command for `owner`; `true` when the world took it.
pub fn apply(world: &mut World, owner: u16, command: &Command) -> bool {
    if command
        .figures()
        .iter()
        .any(|i| !owns_figure(world, owner, *i))
    {
        return false;
    }
    match command {
        Command::Walk { figure, to, run } => {
            world.order_walk(*figure, *to, *run);
            true
        }
        Command::GroupWalk { figures, to } => {
            !world.order_group_walk(figures, *to, true).is_empty()
        }
        Command::Attack { figure, target } => {
            if world.figure(*target).is_none_or(|f| f.is_free()) {
                return false;
            }
            // The same validator the player's click runs (0x006F85B2 through `World::issue`): a
            // seat that orders an unarmed figure, a pet or a non-enemy learns it was refused
            // instead of counting an order the world never took (INPUT-01-04, INPUT-01-39).
            world.order_attack_checked(*figure, *target, false, false)
        }
        Command::AttackBuilding { figure, building } => {
            let given = world.order_attack_building(*figure, *building);
            if given {
                world.mark_own_attack(*figure);
            }
            given
        }
        Command::AttackMonument { figure, object } => {
            let given = world.order_attack_monument(*figure, *object);
            if given {
                world.mark_own_attack(*figure);
            }
            given
        }
        Command::Cast {
            figure,
            spell,
            target,
        } => world.try_order_cast(*figure, *spell, *target).is_ok(),
        Command::CastAt { figure, spell, at } => {
            world.try_order_cast_at(*figure, *spell, *at).is_ok()
        }
        Command::Stop { figure } => {
            world.order_stop(*figure);
            true
        }
        Command::Claim { object } => world.claim_monument(owner, *object).is_ok(),
        Command::QueueWorker { monument } => {
            owns_monument(world, owner, *monument)
                && world
                    .queue_production(owner, *monument, ProductionItem::Worker)
                    .is_ok()
        }
        Command::QueueUnit { monument, unit } => {
            if !owns_monument(world, owner, *monument) {
                return false;
            }
            match world.queue_production(owner, *monument, ProductionItem::Unit(*unit)) {
                Ok(_) => true,
                Err(e) => {
                    LAST_ERROR.with(|l| *l.borrow_mut() = format!("{e:?}"));
                    false
                }
            }
        }
        Command::SummonHero { monument, slot } => {
            owns_monument(world, owner, *monument)
                && world
                    .queue_production(owner, *monument, ProductionItem::Hero(*slot))
                    .is_ok()
        }
        Command::Place {
            kind,
            cell,
            builders,
        } => match world.place_building(owner, *kind, *cell, 0, builders) {
            Ok(_) => true,
            Err(e) => {
                LAST_ERROR.with(|l| *l.borrow_mut() = format!("{e:?}"));
                false
            }
        },
        Command::Build { workers, building } => {
            if !owns_building(world, owner, *building) {
                return false;
            }
            world.order_build(workers, *building);
            true
        }
        Command::Gather { worker, object } => world.order_gather(*worker, *object),
        Command::Employ { worker, building } => {
            owns_building(world, owner, *building) && world.employ(*worker, *building)
        }
        Command::Respawn => {
            let dead = world
                .avatar_of(owner)
                .and_then(|a| world.figure(a))
                .is_some_and(|f| f.has_flag(figure_flags::DEAD));
            dead && world.request_respawn(owner)
        }
        Command::BuyArmyLevel { level } => {
            let Some(race) = world.player_race(owner) else {
                return false;
            };
            let side = sf_game::rts::goods::side_of_race(race);
            world.buy_army_level(owner, side, *level)
        }
    }
}
