// SPDX-License-Identifier: GPL-3.0-or-later
//! Player commands as data: the ordered queue the window thread hands to the sim, applied at the
//! start of a tick (PERF-02-multicore).
//!
//! The world is deterministic because *one* thread runs it: the tick reads and writes the world in
//! a fixed order and draws the single random stream only from that order. A player's click is not
//! that order - it arrives between ticks, and several can arrive in one frame - so what the player
//! asked for is recorded as a [`Command`] and the list is applied at the start of the next tick,
//! in arrival order: the same calls reach the world in the same sequence and the same random
//! stream comes out. The same queue serves a window frame, a headless tick and a test.

use std::collections::VecDeque;

use crate::orders::{CastTarget, Order, OrderMode};
use crate::{Cell, Direction, World};

/// One player command, applied to the world at the start of a tick.
///
/// Every variant names the world operation it runs ([`Command::apply`]); the arguments are the
/// ones the window thread computed from what it read (the selection, the clicked cell, the
/// figure under the pointer). Reading is free - the window thread reads the world's immutable
/// view - so only the writes travel.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Give a figure one order (`World::issue`; INPUT-01-02..07, INPUT-01-21).
    Issue {
        figure: u16,
        order: Order,
        mode: OrderMode,
    },
    /// The hero walks to a cell now (`World::order_walk`; the close-up walk, the chest and
    /// merchant walks, the claim walk).
    Walk { figure: u16, to: Cell, run: bool },
    /// A group walks to a cell with the engine's spread (`World::order_group_walk`,
    /// FORMATION-01-01).
    GroupWalk {
        group: Vec<u16>,
        to: Cell,
        run: bool,
    },
    /// A group appends a waypoint (`World::queue_group_walk`, INPUT-01-21).
    QueueGroupWalk {
        group: Vec<u16>,
        to: Cell,
        run: bool,
    },
    /// A figure takes the mark at `cell` out of its walk list: a Shift click on a cell that
    /// already carries a mark removes it (`World::unqueue_walk`, 0x00A3BC30/0x00A3BED0).
    UnqueueWalk { figure: u16, cell: Cell },
    /// A figure stops (`World::order_stop`, INPUT-01-02).
    Stop { figure: u16 },
    /// A figure follows `master` (or nothing) (`World::set_follow`, INPUT-01-06).
    Follow { figure: u16, master: Option<u16> },
    /// A figure holds its ground or lets go (`World::set_hold`, H10).
    Hold { figure: u16, hold: bool },
    /// A follower's role (`World::set_follower_role`, H11).
    FollowerRole {
        figure: u16,
        role: crate::stance::FollowerRole,
    },
    /// A formation is toggled on a group (`World::toggle_formation`, FORMATION-01).
    Formation { group: Vec<u16>, kind: u8 },
    /// The formations of a group are dissolved (ours, `World::dissolve_formation`,
    /// FORMATION-01-10).
    DissolveFormation { group: Vec<u16> },
    /// A group's attack-move (`World::order_group_attack_move`, FORMATION-01-11): a formation
    /// walks it as such while "Formations fight on the way" is on.
    GroupAttackMove { group: Vec<u16>, to: Cell },
    /// "Formations fight on the way" is switched on or off (ours, FORMATION-01-11,
    /// `Game.FormationFight`; a setting and world state, like [`Command::SetOrderStagger`]).
    SetFormationFight { on: bool },
    /// A cast, now or queued behind the caster's current order (`World::try_order_cast` /
    /// `World::try_queue_cast`, INPUT-01-08, INPUT-01-21): at a figure, or at a ground cell for
    /// the position spells (`World::try_order_cast_at` / `World::try_queue_cast_at`).
    Cast {
        caster: u16,
        spell: u16,
        target: CastTarget,
        queued: bool,
    },
    /// A figure walks to a portal and uses it (`World::order_use_portal`, INPUT-01-07).
    UsePortal { figure: u16, portal: usize },
    /// A figure loots a corpse (`World::order_loot`, LOOT-01-7).
    Loot { figure: u16, corpse: u16 },
    /// The player's click on a corpse inside the loot reach of one of their figures: the loot
    /// opens at once, no walk (`World::loot_now`, LOOT-01-17).
    LootNow { figure: u16, corpse: u16 },
    /// A figure talks to a scripted map object (`World::order_talk_object`, INPUT-01-07).
    TalkObject { figure: u16, object: u16 },
    /// A figure attacks a monument or bindstone (`World::order_attack_monument`, RTS-01-48; the
    /// engine's monument-attack order, command `0xFB8`). `all` is that command's attack-anything
    /// byte (RTS-01-122); the player's stone click never sets it.
    AttackMonument { figure: u16, object: u16, all: bool },
    /// A figure gathers a resource object (`World::order_gather`, RTS-01-16).
    Gather { figure: u16, object: u16 },
    /// A figure gathers the resource kind around a cell (`World::order_gather_area`).
    GatherArea {
        figure: u16,
        cell: Cell,
        resource: crate::rts::Resource,
    },
    /// Workers are employed at a finished building (`World::employ`, RTS-01-07).
    Employ { figure: u16, building: u16 },
    /// Workers build a site (`World::order_build`, RTS-01-22).
    Build { workers: Vec<u16>, building: u16 },
    /// A building is placed (`0xFB3` with the owner's crew rule, `World::place_building_with_backlog`,
    /// RTS-01-37): `ready` is the player's selection in its own order followed by the workers the
    /// menu adds - the first figure gives the site its level (the hero included), its workers walk
    /// to the site now - and `later` get it queued behind their own work.
    /// `keep_selection` is a plan from the worker's own row (RTS-01-103): its site keeps the crew
    /// the command sent, and the construction top-up leaves it alone
    /// (`World::keep_site_to_selection`).
    PlaceBuilding {
        player: u16,
        kind: u8,
        cell: Cell,
        angle: u16,
        ready: Vec<u16>,
        later: Vec<u16>,
        keep_selection: bool,
    },
    /// The staggered group-order planning is switched on or off (ours, PERF-01-STAGGER-18,
    /// `Game.OrderStagger`; `World::set_order_stagger`). A setting, not a click, but it changes the
    /// sim and is world state, so it travels as a command like every other world write (MP-01-17).
    SetOrderStagger { on: bool },
    /// What the avatar and the heroes answer on their own (`World::set_auto_attack`,
    /// `Game.AvatarAutoAttack` / `Game.HeroAutoAttack`, docs/PARITY.md): 0 off, 1 attack only,
    /// 2 attack and cast. A setting and hashed world state, so it travels as a command (MP-01-17).
    SetAutoAttack { avatar: u8, hero: u8 },
    /// The idle avatar chases a shooter out of its reach (ours, `World::set_avatar_chase`,
    /// docs/PARITY.md "Auto-attack"): read with the avatar's auto-attack row.
    SetAvatarChase { on: bool },
    /// A monument is claimed (`World::claim_monument`, RTS-01-33/34).
    ClaimMonument { player: u16, object: u16 },
    /// The Bind button of a bindstone's window (`0x1F95`, `World::bind_stone`, CAMPAIGN-01-13).
    BindStone { player: u16, cell: Cell },
    /// The holder gives a monument up (`0xFCA`, `World::release_monument`, UI-01-118).
    ReleaseMonument { player: u16, object: u16 },
    /// The player takes a rune-board place off its board (`0xFBF`, `World::unbind_monument_place`,
    /// HERO-01-09 / RTS-01-44): capacity-free, no figure dies, its own queue is cleaned.
    UnbindMonumentPlace { player: u16, place: u8 },
    /// A monument queues a production (`World::queue_production`, RTS-01-05).
    QueueProduction {
        player: u16,
        monument: u16,
        item: crate::rts::ProductionItem,
    },
    /// The player sets a monument's rally point (`World::set_rally_point`, command `0xFD4`,
    /// RTS-01-41): the cell its produced figures walk to.
    SetRallyPoint {
        player: u16,
        monument: u16,
        cell: Cell,
    },
    /// The player puts a monument's rally flag on one of their figures (`World::set_rally_follow`,
    /// ours, RTS-01-45): produced figures walk to wherever that figure stands.
    SetRallyFollow {
        player: u16,
        monument: u16,
        figure: u16,
    },
    /// The last queued production is cancelled (`World::cancel_production`).
    CancelProduction { player: u16, monument: u16 },
    /// A hero is summoned from a monument (`World::summon_hero`, HERO-01-06).
    SummonHero {
        player: u16,
        monument: u16,
        slot: u8,
    },
    /// The army level of a side is raised (`World::buy_army_level`, RTS-01-31).
    ArmyLevel { player: u16, side: usize, level: u8 },
    /// A building's upgrade is bought (`World::activate_upgrade`, RTS-01-37).
    Upgrade {
        player: u16,
        building: u16,
        upgrade: u16,
    },
    /// A player's figures are teleported (the debug key, the bind-point travel;
    /// `World::teleport_player`).
    Teleport { player: u16, to: Cell },
    /// The avatar's respawn is asked for (`World::request_respawn`, CAMPAIGN-01-16).
    RequestRespawn { player: u16 },
    /// A script's bindstone is placed (`World::spawn_bindstone`, CAMPAIGN-01-17).
    SpawnBindstone { at: Cell },
    /// The player's own figures are destroyed (K, `World::deal_damage`).
    Kill { figure: u16, amount: u16 },
    /// The close-up walk's running leg is re-aimed in place (CAM-01-14): the figure's current
    /// walk target moves, the plan and the waits stay.
    RetargetWalk { figure: u16, to: Cell },

    // The character window's writes (MP-01-17): every world write a player's click makes is
    // one of these, applied at a tick's start like any other command. The window queues them
    // against the world it read; a peer that was not the clicker applies the same values.
    /// A waiting hero's paperdoll wears an item (`World::equip_waiting_hero`, SCRIPT-02-16).
    EquipWaitingHero {
        owner: u16,
        place: u8,
        slot: u8,
        item: u16,
    },
    /// A waiting hero's paperdoll takes an item off (`World::unequip_waiting_hero`).
    UnequipWaitingHero { owner: u16, place: u8, slot: u8 },
    /// A recorded character wears an item (`World::equip_character`, HERO-01-11).
    EquipCharacter { subject: u16, slot: u8, item: u16 },
    /// A recorded character takes an item off (`World::unequip_character`).
    UnequipCharacter { subject: u16, slot: u8 },
    /// The avatar's own wear: the backpack entry at `index` onto `slot`, the displaced item
    /// back into the backpack (`World::equip_avatar_item`).
    EquipAvatar {
        owner: u16,
        hero: u16,
        index: u16,
        slot: u8,
    },
    /// The avatar's own take-off (`World::unequip_avatar_item`).
    UnequipAvatar { owner: u16, hero: u16, slot: u8 },
    /// A `+` on a stat line (`World::spend_stat_point`, FIG-STAT-T6); `stat` is the sheet's
    /// row (0 strength .. 6 charisma).
    SpendStat { owner: u16, stat: u8 },
    /// A `+` on an ability line (`World::spend_ability_point`).
    SpendAbility { owner: u16, slot: u16 },
    /// A `-` on a stat line (`World::lower_stat`).
    LowerStat { owner: u16, stat: u8 },
    /// A `-` on an ability line (`World::lower_ability`).
    LowerAbility { owner: u16, slot: u16 },
    /// An ability learned at a school (`World::spend_ability_point_learning`).
    LearnAbility { owner: u16, school: u8, spec: u8 },
    /// The auto-set button (`btAutoSet`): spend every attribute and ability point towards the
    /// level's recommended sheet of the build (`World::auto_set_points`, 0x009AA210).
    AutoSetPoints { owner: u16, build: u8 },
    /// A rune onto the board (`World::place_rune`); `None` takes the first place it fits
    /// ([`World::first_rune_place`]), so every peer computes the same place.
    PlaceRune {
        owner: u16,
        item: u16,
        slot: Option<crate::heroes::BoardSlot>,
    },
    /// A rune taken off the board (`World::take_rune`).
    TakeRune {
        owner: u16,
        slot: crate::heroes::BoardSlot,
    },
    /// A plan scroll onto the board (`World::learn_plan`, RTS-01-17).
    LearnPlan { owner: u16, item: u16 },
    /// A spell scroll learned into the book (`World::learn_spell`).
    LearnSpell { owner: u16, index: u16 },
    /// A spell memorised on a bar slot (`World::memorise_spell`, SPELL-01-25).
    MemoriseSpell {
        owner: u16,
        hero: u16,
        item: u16,
        slot: Option<u8>,
    },
    /// Two memory slots swapped (`World::swap_spell_memory`).
    MoveMemory {
        owner: u16,
        hero: u16,
        from: u8,
        to: u8,
    },
    /// A spell forgotten (`World::forget_spell`).
    ForgetSpell { owner: u16, hero: u16, slot: u8 },
    /// The inventory sort applied: the entries keep their table order, each takes the
    /// `(page, slot)` the window's sort computed (`World::sort_inventory_as`; the tie-break
    /// reads the localized names, which stay the UI's).
    SortInventory { owner: u16, places: Vec<(u8, u16)> },
    /// A backpack entry dropped on another cell (`World::move_inventory_item`).
    MoveInventoryItem { owner: u16, index: u16, slot: u16 },
    /// A backpack entry destroyed (`World::destroy_inventory_item`).
    DestroyItem { owner: u16, index: u16 },
    /// A chest's store taken through the chest rule (`World::take_from_chest`): the row
    /// `pick`, or everything when `None`.
    TakeFromChest {
        hero: u16,
        chest: u16,
        pick: Option<u8>,
    },
    /// One item taken off a corpse (`World::take_loot_item`).
    TakeLootItem { hero: u16, corpse: u16, index: u16 },
    /// A corpse's whole loot taken (`World::take_loot`).
    TakeLoot { hero: u16, corpse: u16 },
    /// A merchant purchase (`World::trade_buy`).
    TradeBuy {
        hero: u16,
        merchant: u16,
        item: u16,
        count: u8,
    },
    /// A sale to the merchant (`World::trade_sell`).
    TradeSell {
        hero: u16,
        merchant: u16,
        entry: u16,
        count: u8,
    },
    /// The loot window's scroll reveal, once at the open (`World::reveal_loot_scroll_replacement`;
    /// the roll is the loot RNG, so every peer rolls it).
    RevealLootScrolls {
        owner: u16,
        corpse: Option<u16>,
        chest: Option<u16>,
    },
    /// The loot take's window mode (`LootState::window_mode`, LOOT-01-7): on, a take opens
    /// the loot window instead of emptying the corpse.
    SetLootWindowMode { on: bool },
    /// A figure's talking flag (the dialog window's state, DIALOG-01): hashed figure state,
    /// so every peer applies it.
    SetTalking { figure: u16, on: bool },
    /// A dialog that no machine would take: the figure's dialog latch flags clear
    /// (`CUR_ACTIVE_DIALOG | IS_TALKING`, the window never opens).
    ClearDialogLatch { figure: u16 },
    /// The player destroys one of their own buildings (command `0xFAD`, handler `0x00756430`,
    /// RTS-01-98): the engine's fall (`World::destroy_own_building`).
    DestroyBuilding { player: u16, building: u16 },
}

/// A placement's answer ([`Command::PlaceBuilding`]): the site it made or why the world refused
/// it, with the player, kind, cell and angle it was asked for, so the window can name what it
/// asked for (the note and the refusal's blocker) even when the answer arrives with a later tick
/// and finds a peer's placement in the same batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub player: u16,
    pub kind: u8,
    pub cell: Cell,
    pub angle: u16,
    /// The site's index, or why no site was made.
    pub site: Result<u16, crate::rts::PlaceError>,
}

/// What a command did, when the window thread needs the answer for its own state (the walk
/// guide's target, the claim's spot, the teleport's landing cell).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandResult {
    /// `World::order_use_portal`'s answer: the hero walks to the portal.
    PortalAccepted(bool),
    /// `World::teleport_player`'s landing cell.
    Teleported(Option<Cell>),
    /// `World::request_respawn`'s answer.
    RespawnAsked(bool),
    /// `World::spawn_bindstone`'s object and cell.
    Bindstone(Option<(u16, Cell)>),
    /// `World::claim_monument`'s answer.
    Claimed(Result<(), crate::rts::ClaimError>),
    /// `World::place_building_with_backlog`'s answer ([`Placement`]).
    Placed(Placement),
    /// `World::queue_production`'s answer (the figure slot it reserved).
    Production(Result<u16, crate::rts::QueueError>),
    /// `World::set_rally_point`'s answer.
    Rally(Result<(), crate::rts::RallyError>),
    /// `World::summon_hero`'s answer.
    Summoned(Result<u16, crate::heroes::SummonError>),
    /// `World::buy_army_level`'s answer.
    ArmyLevel(bool),
    /// `World::activate_upgrade`'s answer.
    Upgrade(Result<(), crate::rts::upgrades::UpgradeError>),
    /// A cast's answer.
    Cast(Result<(), crate::spells::CastError>),
    /// A formation toggle's answer.
    Formation(bool),
    /// An order's answer (`World::issue` and the queue variants).
    Issued(bool),
    /// A spell book action's answer (the requirements notice, SPELL-01), with the page the spell
    /// was to land on (9 the book, 10 the memory; `None` for one taken out): the page picks the
    /// answer's sample (SOUND-01-24).
    SpellBook(Option<u8>, Result<(), crate::spellmemory::SpellError>),
    /// Whether a backpack entry was destroyed (the answer `0x1F4F`, SOUND-01-56).
    ItemDestroyed(bool),
    /// A trade's answer: what the deal was, and whether it was a purchase
    /// (`World::trade_buy` / `World::trade_sell`).
    Traded(Result<crate::trade::Deal, crate::trade::TradeError>, bool),
    /// A rune board action's answer (HERO-01).
    Rune(Result<(), crate::heroes::RuneError>),
    /// A plan scroll's answer (0x1F4D, 0x009786C0, RTS-01-17): the scroll was learned, the
    /// board holds the plan already, or the scroll was not one the player held.
    PlanLearned(crate::rts::LearnPlan),
    /// A character's equip or unequip answer (`World::equip_character` / `unequip_character`):
    /// `Ok` carries the item that went back to the backpack, if any; `Err` is the equip check's
    /// refusal (the answer `0x1F4D`'s first byte, SOUND-01-37).
    Equip(Result<Option<u16>, crate::heroes::EquipError>),
    /// Nothing to report (the order ran, or the figure was gone).
    Done,
}

/// A command waiting for the sim, with the place it was recorded at (the frame's number on the
/// window thread): the app matches answers to its own requests by that number, so a tick that
/// ran several frames' commands still hands each answer to the request that asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Queued {
    /// The recording frame (the window thread's counter).
    pub frame: u64,
    /// What to run.
    pub command: Command,
}

/// What the sim did with a command.
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    /// The recording frame of the command.
    pub frame: u64,
    /// The answer, when the window thread asked for one.
    pub result: CommandResult,
}

/// The player's commands, recorded on one thread and applied on the sim's.
///
/// The recording side ([`CommandQueue::push`]) is wait-free for the caller: it appends under a
/// short lock, which the sim holds only to take the whole batch at a tick's start. The answers
/// ([`CommandQueue::results`]) travel the other way, the same way.
#[derive(Debug, Default)]
pub struct CommandQueue {
    pending: Vec<Queued>,
    results: Vec<Applied>,
}

impl CommandQueue {
    /// An empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a command for the sim's next tick.
    pub fn push(&mut self, frame: u64, command: Command) {
        self.pending.push(Queued { frame, command });
    }

    /// How many commands wait for the sim.
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    /// Whether no command waits.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Take every recorded command, in arrival order (the sim's tick start).
    pub fn take(&mut self) -> Vec<Queued> {
        std::mem::take(&mut self.pending)
    }

    /// Hand an answer back to the recording thread.
    pub fn answer(&mut self, applied: Applied) {
        self.results.push(applied);
    }

    /// Take the answers the sim produced since the last call.
    pub fn take_results(&mut self) -> Vec<Applied> {
        std::mem::take(&mut self.results)
    }
}

impl Command {
    /// Run the command on the world and say what it answered.
    pub fn apply(self, world: &mut World) -> CommandResult {
        match self {
            Command::Issue {
                figure,
                order,
                mode,
            } => CommandResult::Issued(if orderable(world, figure) {
                world.issue(figure, order, mode)
            } else {
                false
            }),
            Command::Walk { figure, to, run } => {
                // A player's ground click: a blocked spot goes to the nearest standing cell
                // (INPUT-01-03, 0x006FBFF5's spiral).
                if orderable(world, figure) {
                    world.order_walk_near(figure, to, run);
                }
                CommandResult::Done
            }
            Command::GroupWalk { group, to, run } => {
                let group: Vec<u16> = group.into_iter().filter(|s| orderable(world, *s)).collect();
                world.order_group_walk(&group, to, run);
                CommandResult::Done
            }
            Command::QueueGroupWalk { group, to, run } => {
                let group: Vec<u16> = group.into_iter().filter(|s| orderable(world, *s)).collect();
                world.queue_group_walk(&group, to, run);
                CommandResult::Done
            }
            Command::UnqueueWalk { figure, cell } => {
                CommandResult::Issued(if orderable(world, figure) {
                    world.unqueue_walk(figure, cell)
                } else {
                    false
                })
            }
            Command::Stop { figure } => {
                if orderable(world, figure) {
                    world.order_stop(figure);
                }
                CommandResult::Done
            }
            Command::Follow { figure, master } => {
                if orderable(world, figure) {
                    world.set_follow(figure, master);
                }
                CommandResult::Done
            }
            Command::Hold { figure, hold } => {
                if orderable(world, figure) {
                    world.set_hold(figure, hold);
                }
                CommandResult::Done
            }
            Command::FollowerRole { figure, role } => {
                if orderable(world, figure) {
                    world.set_follower_role(figure, role);
                }
                CommandResult::Done
            }
            Command::Formation { group, kind } => {
                let group: Vec<u16> = group.into_iter().filter(|s| orderable(world, *s)).collect();
                CommandResult::Formation(world.toggle_formation(&group, kind))
            }
            Command::DissolveFormation { group } => {
                let group: Vec<u16> = group.into_iter().filter(|s| orderable(world, *s)).collect();
                CommandResult::Formation(world.dissolve_formation(&group))
            }
            Command::GroupAttackMove { group, to } => {
                let group: Vec<u16> = group.into_iter().filter(|s| orderable(world, *s)).collect();
                world.order_group_attack_move(&group, to);
                CommandResult::Done
            }
            Command::SetFormationFight { on } => {
                world.set_formation_fight(on);
                CommandResult::Done
            }
            Command::Cast {
                caster,
                spell,
                target,
                queued,
            } => CommandResult::Cast(match (target, queued) {
                (CastTarget::Figure(figure), false) => world.try_order_cast(caster, spell, figure),
                (CastTarget::Figure(figure), true) => world.try_queue_cast(caster, spell, figure),
                (CastTarget::Ground(cell), false) => world.try_order_cast_at(caster, spell, cell),
                (CastTarget::Ground(cell), true) => world.try_queue_cast_at(caster, spell, cell),
            }),
            Command::UsePortal { figure, portal } => {
                CommandResult::PortalAccepted(if orderable(world, figure) {
                    world.order_use_portal(figure, portal)
                } else {
                    false
                })
            }
            Command::Loot { figure, corpse } => {
                if orderable(world, figure) {
                    world.order_loot(figure, corpse);
                }
                CommandResult::Done
            }
            Command::LootNow { figure, corpse } => {
                if orderable(world, figure) {
                    world.loot_now(figure, corpse);
                }
                CommandResult::Done
            }
            Command::TalkObject { figure, object } => {
                CommandResult::Issued(if orderable(world, figure) {
                    world.order_talk_object(figure, object)
                } else {
                    false
                })
            }
            Command::AttackMonument {
                figure,
                object,
                all,
            } => CommandResult::Issued(if orderable(world, figure) {
                world.order_attack_monument_checked(figure, object, all)
            } else {
                false
            }),
            Command::Gather { figure, object } => {
                CommandResult::Issued(if orderable(world, figure) {
                    world.order_gather(figure, object)
                } else {
                    false
                })
            }
            Command::GatherArea {
                figure,
                cell,
                resource,
            } => CommandResult::Issued(if orderable(world, figure) {
                world.order_gather_area(figure, cell, resource)
            } else {
                false
            }),
            Command::Employ { figure, building } => {
                CommandResult::Issued(if orderable(world, figure) {
                    world.employ(figure, building)
                } else {
                    false
                })
            }
            Command::Build { workers, building } => {
                let workers: Vec<u16> = workers
                    .into_iter()
                    .filter(|s| orderable(world, *s))
                    .collect();
                world.order_build(&workers, building);
                CommandResult::Done
            }
            Command::PlaceBuilding {
                player,
                kind,
                cell,
                angle,
                ready,
                later,
                keep_selection,
            } => {
                let site =
                    world.place_building_with_backlog(player, kind, cell, angle, &ready, &later);
                if let (Ok(index), true) = (site, keep_selection) {
                    world.keep_site_to_selection(index);
                }
                CommandResult::Placed(Placement {
                    player,
                    kind,
                    cell,
                    angle,
                    site,
                })
            }
            Command::SetOrderStagger { on } => {
                world.set_order_stagger(on);
                CommandResult::Done
            }
            Command::SetAutoAttack { avatar, hero } => {
                world.set_auto_attack(avatar, hero);
                CommandResult::Done
            }
            Command::SetAvatarChase { on } => {
                world.set_avatar_chase(on);
                CommandResult::Done
            }
            Command::BindStone { player, cell } => {
                world.bind_stone(player, cell);
                CommandResult::Done
            }
            Command::ClaimMonument { player, object } => {
                let claimed = world.claim_monument(player, object);
                // The monument window sends the race's place bind (0xFBE) right after the
                // claim (0xFC9) of a race monument (0x00A4EDD0, RTS-01-44); ours is one command.
                if claimed.is_ok() {
                    let place = world.rts.monuments.get(&object).and_then(|m| {
                        crate::rts::monument::race_place(world.engine_monument(m.kind))
                    });
                    if let Some(place) = place {
                        world.bind_monument_place(player, object, place);
                    }
                }
                CommandResult::Claimed(claimed)
            }
            Command::ReleaseMonument { player, object } => {
                CommandResult::Issued(world.release_monument(player, object))
            }
            Command::UnbindMonumentPlace { player, place } => {
                CommandResult::Issued(world.unbind_monument_place(player, place))
            }
            Command::DestroyBuilding { player, building } => {
                CommandResult::Issued(world.destroy_own_building(player, building))
            }
            Command::QueueProduction {
                player,
                monument,
                item,
            } => CommandResult::Production(world.queue_production(player, monument, item)),
            Command::CancelProduction { player, monument } => {
                CommandResult::Issued(world.cancel_production(player, monument))
            }
            Command::SetRallyPoint {
                player,
                monument,
                cell,
            } => CommandResult::Rally(world.set_rally_point(player, monument, cell)),
            Command::SetRallyFollow {
                player,
                monument,
                figure,
            } => CommandResult::Rally(world.set_rally_follow(player, monument, figure)),
            Command::SummonHero {
                player,
                monument,
                slot,
            } => CommandResult::Summoned(world.summon_hero(player, monument, slot)),
            Command::ArmyLevel {
                player,
                side,
                level,
            } => CommandResult::ArmyLevel(world.buy_army_level(player, side, level)),
            Command::Upgrade {
                player,
                building,
                upgrade,
            } => CommandResult::Upgrade(world.activate_upgrade(player, building, upgrade)),
            Command::Teleport { player, to } => {
                CommandResult::Teleported(world.teleport_player(player, to))
            }
            Command::RequestRespawn { player } => {
                CommandResult::RespawnAsked(world.request_respawn(player))
            }
            Command::SpawnBindstone { at } => CommandResult::Bindstone(world.spawn_bindstone(at)),
            Command::Kill { figure, amount } => {
                world.deal_damage(0, figure, amount);
                CommandResult::Done
            }
            Command::RetargetWalk { figure, to } => {
                if let Some(f) = world.figure_mut(figure) {
                    f.job.walk_to = (to.x, to.y);
                }
                CommandResult::Done
            }
            // The character window's writes (MP-01-17): each maps onto its World rule.
            Command::EquipWaitingHero {
                owner,
                place,
                slot,
                item,
            } => CommandResult::Equip(world.equip_waiting_hero(owner, place, slot, item)),
            Command::UnequipWaitingHero { owner, place, slot } => {
                CommandResult::Equip(world.unequip_waiting_hero(owner, place, slot))
            }
            Command::EquipCharacter {
                subject,
                slot,
                item,
            } => CommandResult::Equip(world.equip_character(subject, slot, item)),
            Command::UnequipCharacter { subject, slot } => {
                CommandResult::Equip(world.unequip_character(subject, slot))
            }
            Command::EquipAvatar {
                owner,
                hero,
                index,
                slot,
            } => {
                world.equip_avatar_item(owner, hero, usize::from(index), slot);
                CommandResult::Done
            }
            Command::UnequipAvatar { owner, hero, slot } => {
                world.unequip_avatar_item(owner, hero, slot);
                CommandResult::Done
            }
            Command::SpendStat { owner, stat } => {
                const STATS: [crate::stats::AttributeId; 7] = [
                    crate::stats::AttributeId::Strength,
                    crate::stats::AttributeId::Stamina,
                    crate::stats::AttributeId::Dexterity,
                    crate::stats::AttributeId::Agility,
                    crate::stats::AttributeId::Intelligence,
                    crate::stats::AttributeId::Wisdom,
                    crate::stats::AttributeId::Charisma,
                ];
                if let Some(id) = STATS.get(usize::from(stat)) {
                    world.spend_stat_point(owner, *id);
                }
                CommandResult::Done
            }
            Command::SpendAbility { owner, slot } => {
                world.spend_ability_point(owner, usize::from(slot));
                CommandResult::Done
            }
            Command::LowerStat { owner, stat } => {
                const STATS: [crate::stats::AttributeId; 7] = [
                    crate::stats::AttributeId::Strength,
                    crate::stats::AttributeId::Stamina,
                    crate::stats::AttributeId::Dexterity,
                    crate::stats::AttributeId::Agility,
                    crate::stats::AttributeId::Intelligence,
                    crate::stats::AttributeId::Wisdom,
                    crate::stats::AttributeId::Charisma,
                ];
                if let Some(id) = STATS.get(usize::from(stat)) {
                    world.lower_stat(owner, *id);
                }
                CommandResult::Done
            }
            Command::LowerAbility { owner, slot } => {
                world.lower_ability(owner, usize::from(slot));
                CommandResult::Done
            }
            Command::LearnAbility {
                owner,
                school,
                spec,
            } => {
                world.spend_ability_point_learning(owner, school, spec);
                CommandResult::Done
            }
            Command::AutoSetPoints { owner, build } => {
                let _ = world.auto_set_points(owner, build);
                CommandResult::Done
            }
            Command::PlaceRune { owner, item, slot } => {
                let place = slot.or_else(|| world.first_rune_place(owner, item));
                match place {
                    Some(place) => {
                        CommandResult::Rune(world.place_rune(owner, item, place).map(|_| ()))
                    }
                    None => CommandResult::Rune(Err(crate::heroes::RuneError::SlotClosed)),
                }
            }
            Command::TakeRune { owner, slot } => {
                CommandResult::Rune(world.take_rune(owner, slot).map(|_| ()))
            }
            Command::LearnPlan { owner, item } => {
                CommandResult::PlanLearned(world.learn_plan(owner, item))
            }
            Command::LearnSpell { owner, index } => {
                let rules = world
                    .units
                    .as_ref()
                    .map_or_else(crate::items::ItemCatalog::default, |u| {
                        u.item_rules().clone()
                    });
                CommandResult::SpellBook(
                    Some(9),
                    world
                        .learn_spell(owner, usize::from(index), &rules)
                        .map(|_| ()),
                )
            }
            Command::MemoriseSpell {
                owner,
                hero,
                item,
                slot,
            } => {
                let rules = world
                    .units
                    .as_ref()
                    .map_or_else(crate::items::ItemCatalog::default, |u| {
                        u.item_rules().clone()
                    });
                CommandResult::SpellBook(
                    Some(10),
                    world
                        .memorise_spell(owner, 0, hero, item, slot.map(usize::from), &rules)
                        .map(|_| ()),
                )
            }
            Command::MoveMemory {
                owner,
                hero,
                from,
                to,
            } => CommandResult::SpellBook(
                Some(10),
                world.swap_spell_memory(owner, 0, hero, usize::from(from), usize::from(to)),
            ),
            Command::ForgetSpell { owner, hero, slot } => CommandResult::SpellBook(
                None,
                world.forget_spell(owner, 0, hero, usize::from(slot)),
            ),
            Command::SortInventory { owner, places } => {
                world.sort_inventory_as(owner, &places);
                CommandResult::Done
            }
            Command::MoveInventoryItem { owner, index, slot } => {
                world.move_inventory_item(owner, usize::from(index), slot);
                CommandResult::Done
            }
            Command::DestroyItem { owner, index } => CommandResult::ItemDestroyed(
                world.destroy_inventory_item(owner, usize::from(index)),
            ),
            Command::TakeFromChest { hero, chest, pick } => {
                world.take_from_chest(hero, chest, pick.map(usize::from));
                CommandResult::Done
            }
            Command::TakeLootItem {
                hero,
                corpse,
                index,
            } => {
                let _ = world.take_loot_item(hero, corpse, usize::from(index));
                CommandResult::Done
            }
            Command::TakeLoot { hero, corpse } => {
                let _ = world.take_loot(hero, corpse);
                CommandResult::Done
            }
            Command::TradeBuy {
                hero,
                merchant,
                item,
                count,
            } => CommandResult::Traded(world.trade_buy(hero, merchant, item, count), true),
            Command::TradeSell {
                hero,
                merchant,
                entry,
                count,
            } => CommandResult::Traded(
                world.trade_sell(hero, merchant, usize::from(entry), count),
                false,
            ),
            Command::RevealLootScrolls {
                owner,
                corpse,
                chest,
            } => {
                world.reveal_loot_scroll_replacement(owner, corpse, chest);
                CommandResult::Done
            }
            Command::SetLootWindowMode { on } => {
                world.loot.window_mode = on;
                CommandResult::Done
            }
            Command::SetTalking { figure, on } => {
                if let Some(f) = world.figure_mut(figure) {
                    if on {
                        f.flags |= crate::figure::figure_flags::IS_TALKING;
                    } else {
                        f.flags &= !crate::figure::figure_flags::IS_TALKING;
                    }
                }
                CommandResult::Done
            }
            Command::ClearDialogLatch { figure } => {
                if let Some(f) = world.figure_mut(figure) {
                    f.flags &= !(crate::figure::figure_flags::CUR_ACTIVE_DIALOG
                        | crate::figure::figure_flags::IS_TALKING);
                }
                CommandResult::Done
            }
        }
    }
}

/// A figure's facing, for the commands that need one (kept for the callers that read a
/// direction from the world before queueing).
pub fn facing(world: &World, figure: u16) -> Direction {
    world
        .figure(figure)
        .map_or(Direction::default(), |f| f.direction)
}

/// Whether the player may order this figure: a summoned creature (creation task 12, the
/// spell's pet, the Summon handler of SPELL-01's handler table) belongs to its caster - it
/// follows and fights for the owner's side on its own and takes no orders (the owner's
/// round-62 row; the original's UI never selects one, and its routine job 106 answers to no
/// command).
///
/// A tower's shooter takes none either: it is part of its building (flag `TOWER`, RTS-01-13;
/// the UI never selects it), so a group order that names it by mistake leaves it standing.
///
/// Nor does a figure that waits inside a monument (`RESERVED_ONLY`): an avatar on its way back
/// into the world cannot be ordered before its bindstone lets it out (CAMPAIGN-01-16c).
pub fn orderable(world: &World, figure: u16) -> bool {
    !world.figure(figure).is_some_and(|f| {
        f.job.task == crate::figure::KIND_PET
            || f.is_immobile()
            || f.has_flag(crate::figure::figure_flags::RESERVED_ONLY)
    })
}

/// A first-in, first-out list of commands that a caller can also apply directly (the serial
/// path): both paths run [`Command::apply`] on the same list in the same order.
pub type CommandBatch = VecDeque<Queued>;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A command's answer reaches the recording side once the sim applied it, and the queue
    /// hands the commands out in arrival order - the two properties the sim thread's hand-over
    /// relies on.
    #[test]
    fn commands_keep_their_arrival_order_and_their_answers() {
        let mut queue = CommandQueue::new();
        queue.push(7, Command::Stop { figure: 1 });
        queue.push(
            7,
            Command::Follow {
                figure: 2,
                master: None,
            },
        );
        queue.push(
            8,
            Command::Hold {
                figure: 3,
                hold: true,
            },
        );
        assert_eq!(queue.len(), 3);
        let batch = queue.take();
        assert!(queue.is_empty());
        let frames: Vec<u64> = batch.iter().map(|q| q.frame).collect();
        assert_eq!(frames, vec![7, 7, 8]);
        for q in batch {
            queue.answer(Applied {
                frame: q.frame,
                result: CommandResult::Done,
            });
        }
        let answers = queue.take_results();
        assert_eq!(answers.len(), 3);
        assert_eq!(answers[2].frame, 8);
        assert!(queue.take_results().is_empty());
    }

    /// The equip command answers with the sim's own result, so the window can play the engine's
    /// error sample on a refusal (`0x1F4D`'s first byte; SOUND-01-37). The check reads
    /// the item's requirement rows and the wearer's level; item 625 asks level 99.
    #[test]
    fn a_refused_equip_answers_with_its_error() {
        let mut world = World::new(crate::MapGrid::flat(16), crate::JobTable::from_millis(&[]));
        let avatar = world.free_slot().unwrap();
        world.insert(
            avatar,
            crate::Figure {
                owner: 1,
                job: crate::JobRecord {
                    task: crate::figure::KIND_AVATAR,
                    ..crate::JobRecord::default()
                },
                ..crate::Figure::default()
            },
        );
        let mut catalog = crate::loot::LootCatalog::default();
        catalog.items.insert_item(
            625,
            crate::items::ItemRow {
                kind: 1,
                kind2: 1,
                ..crate::items::ItemRow::default()
            },
        );
        catalog.items.insert_requirement(
            625,
            crate::items::Requirement {
                skill: 0,
                sub: 0,
                level: 99,
            },
        );
        world.loot.catalog = Some(catalog);
        let mut inv = crate::loot::Inventory::default();
        inv.put(625, 1, 1, |_| 1);
        world.loot.set_inventory(1, inv);
        assert_eq!(
            Command::EquipCharacter {
                subject: avatar,
                slot: 0,
                item: 625,
            }
            .apply(&mut world),
            CommandResult::Equip(Err(crate::heroes::EquipError::Requirements)),
            "the refusal reaches the recording side as the command's answer"
        );
    }
}
