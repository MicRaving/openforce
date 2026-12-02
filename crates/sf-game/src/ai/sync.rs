// SPDX-License-Identifier: GPL-3.0-or-later
//! The strategy AI's share of the world hash (AI-01-60..64, MP-01-24).
//!
//! The engine's sync check sums the AI in its own record slot (`main +0x29`, `0x006CD500`): the
//! main's first-trigger word, then every clan-map node in key order - its race byte and, for a
//! clan that holds a strategy, the strategy's own sum (`0x007682F0`, which is its goal's vtable
//! slot 11 and 0 without a goal). A goal's sum reads its groups and their activities, so the
//! scout's 16 x 16 visit grid (`0x0077BFF0`) and the lookout's post, wait and last sighting
//! (`0x0077D558`) are in it.
//!
//! Ours writes the same state into the world hash, in the engine's order where it has one: the
//! main's own word, then the clan nodes in key order (race byte, then the goal checksum as a
//! sub-hash), then the rest of the strategy state in the declaration order below. Every struct
//! is destructured exhaustively, so a field added later does not compile until its author says
//! whether it is state (hashed here) or not (named with its reason) - the rule of
//! `crates/sf-game/src/sync.rs`.
//!
//! Two sums the AI's record slot reads need no stored counterpart here: the battle object's two
//! per-figure vectors (`0x006CAB0A`, `+0x4F04` friends and `+0xACD0` enemies) and the influence
//! layer (`0x0071CB70`). The engine *does* store the vectors - chunk `0x39` writes them for every
//! live figure (`0x006CAFB6`) - but the battle check rebuilds them at every check (AI-01-41's
//! reset and the collectors), so they are a function of the figure table. Our candidates are
//! collected per battle check too (`crates/sf-game/src/battle.rs`, the three arms of
//! `0x0075E491`, `World::battle_enemy_list`) and our influence peak is counted per attack from the
//! figure table (`ai/attack_target.rs`, `0x0077AD60`), so both are derived and nothing is written
//! twice (MP-01-24). The influence layer itself is not saved: its cells are raised and lowered by
//! figure placement and movement (`0x0071AE80`/`0x0071A850`), so a load that re-places figures
//! rebuilds it.

use std::collections::BTreeSet;

use super::activities::{Activity, Lookout, Scout};
use super::computers::ComputerSeats;
use super::{Clan, Goal, Group, SightLists, StrategyAi};
use crate::sync::{SyncHash, SyncHasher};

impl SyncHash for StrategyAi {
    /// The AI part of the world hash (see the module note for the engine's sums it mirrors).
    fn sync_hash(&self, h: &mut SyncHasher) {
        let StrategyAi {
            enabled,
            script,
            clans,
            member_of,
            attack_wave,
            vacant,
            settled,
            first_trigger,
            rebuild_pending,
            sight,
            computers,
        } = self;

        // 0x006CD500: the main's own word is the first-trigger flag (`+0x18`, the dump prints it
        // as `+0x20`), then the nodes. `enabled` is ours (the app arms the pass) and rides beside
        // it: a peer that did not arm its AI would walk no group.
        h.tag(1);
        h.bool(*first_trigger);
        h.bool(*enabled);

        // The clan map: `clans` holds the entries with a strategy, `vacant` those a save kept
        // without one (SAVE-01-T7); the engine's map has one node per clan, so the two are walked
        // together in key order.
        let ids: BTreeSet<u8> = clans.keys().chain(vacant.keys()).copied().collect();
        h.tag(2);
        h.len(ids.len());
        for id in ids {
            let clan = clans.get(&id);
            let race = clan.map_or_else(|| vacant.get(&id).copied().unwrap_or(0), |c| c.race);
            h.u8(id);
            h.u8(race);
            // 0x007682F0: a node without a strategy answers 0; a clan's sum is its goal's
            // checksum, written as its own sub-hash. The engine's AI-main sum skips a race-0
            // clan's strategy because such a clan never runs; ours writes that checksum too, so
            // a saved goal of a race-0 clan cannot differ between peers unseen.
            match clan {
                Some(c) => {
                    h.u8(1);
                    h.u64(goal_checksum(&c.goal));
                }
                None => h.u8(0),
            }
        }

        // The parts of a clan the engine's sum leaves out (its slot 11 reads only the goal): the
        // members, the home point and the clan it fights. State, so they are written here.
        h.tag(3);
        h.len(clans.len());
        for (id, clan) in clans {
            h.u8(*id);
            let Clan {
                // The node walk's, above.
                race: _race,
                members,
                home,
                enemy,
                // The node walk's goal checksum, above.
                goal: _goal,
            } = clan;
            h.len(members.len());
            for m in members {
                h.u16(*m);
            }
            h.u16(home.cell.x);
            h.u16(home.cell.y);
            h.u8(home.range);
            h.u8(*enemy);
        }

        // The rest of the strategy state, in declaration order.
        h.tag(4);
        h.debug(script);
        h.len(member_of.len());
        for (figure, clan) in member_of {
            h.u16(*figure);
            h.u8(*clan);
        }
        h.tag(5);
        match attack_wave {
            Some((clan, number, target)) => {
                h.u8(1);
                h.u8(*clan);
                h.u8(*number);
                h.u8(*target);
            }
            None => h.u8(0),
        }
        h.tag(6);
        h.len(settled.len());
        for i in settled {
            h.u16(*i);
        }
        h.bool(*rebuild_pending);
        h.tag(7);
        hash_sight(h, sight);
        h.tag(8);
        hash_computers(h, computers);
    }
}

/// A goal's checksum: what the clan's strategy answers for it (the goal vtable's slot 11), with
/// its groups, their members and their activity (`AI-01-61`, `AI-01-66`).
fn goal_checksum(goal: &Goal) -> u64 {
    let mut h = SyncHasher::new();
    hash_goal(&mut h, goal);
    h.finish()
}

fn hash_goal(h: &mut SyncHasher, goal: &Goal) {
    let Goal {
        kind,
        pool,
        groups,
        group_size,
        initialized,
        joins,
        detail,
    } = goal;
    h.u32(kind.number());
    h.u8(*pool);
    h.u8(*group_size);
    h.bool(*initialized);
    h.u8(*joins);
    h.len(groups.len());
    for (id, group) in groups {
        h.u8(*id);
        hash_group(h, group);
    }
    // The goal-specific state (the Ai.lua parameters, the script goal's plans): a leaf table.
    h.debug(detail);
}

fn hash_group(h: &mut SyncHasher, group: &Group) {
    let Group {
        kind,
        size,
        members,
        leader,
        leader_cell,
        leader_speed,
        status,
        result,
        alarmed,
        activity,
        formation,
    } = group;
    h.u8(*kind);
    h.u8(*size);
    h.len(members.len());
    for m in members {
        h.u16(*m);
    }
    h.u16(*leader);
    h.u16(leader_cell.x);
    h.u16(leader_cell.y);
    h.u16(*leader_speed);
    h.u8(*status);
    h.u8(*result);
    h.bool(*alarmed);
    h.u16(*formation);
    hash_activity(h, activity);
}

/// An activity, by its kind id (`AI-01-65`): the fields its own record carries.
fn hash_activity(h: &mut SyncHasher, activity: &Activity) {
    match activity {
        Activity::None => h.u8(0),
        Activity::Idle { counter } => {
            h.u8(1);
            h.u8(*counter);
        }
        Activity::Stroll { last, offset } => {
            h.u8(2);
            h.u16(last.x);
            h.u16(last.y);
            h.i32(offset.0);
            h.i32(offset.1);
        }
        Activity::Attack {
            enemy,
            area,
            target,
            record,
        } => {
            h.u8(3);
            h.u8(*enemy);
            hash_area(h, area);
            h.u16(target.x);
            h.u16(target.y);
            h.bytes(record);
        }
        Activity::Scout(scout) => {
            h.u8(4);
            hash_scout(h, scout);
        }
        Activity::Goto { target } => {
            h.u8(6);
            h.u16(target.x);
            h.u16(target.y);
        }
        Activity::Lookout(lookout) => {
            h.u8(7);
            hash_lookout(h, lookout);
        }
    }
}

/// The scout's record (`AI-01-63`, `0x0077B930`): its quadrant, the 16 x 16 visit grid every
/// count of which is part of the sum (`0x0077BFF0`), the alarm wait and its stage, and the
/// activity's own generator.
fn hash_scout(h: &mut SyncHasher, scout: &Scout) {
    let Scout {
        quadrant,
        area,
        counts,
        alarmed_wait,
        stage,
        stage_since,
        returning,
        seed,
        world_rng,
    } = scout;
    h.u8(*quadrant);
    hash_area(h, area);
    // Sixteen rows of sixteen counts, x outer, as the engine's sum reads them.
    for row in counts {
        for count in row {
            h.u8(*count);
        }
    }
    h.u32(*alarmed_wait);
    h.u8(*stage);
    h.u64(*stage_since);
    h.bool(*returning);
    h.u32(*seed);
    h.bool(*world_rng);
}

/// The lookout's record (`AI-01-64`, `0x0077CC15`): its post, the alarm's wait and start, where
/// its leader last saw the enemy, and the post's fight and spread (`0x0077D558`).
fn hash_lookout(h: &mut SyncHasher, lookout: &Lookout) {
    let Lookout {
        post,
        number,
        reserved,
        alarmed_wait,
        waiting_since,
        waiting,
        walk,
        enemy_at,
        fight,
        spread,
        returning,
    } = lookout;
    h.u16(post.x);
    h.u16(post.y);
    h.u8(*number);
    h.u32(*reserved);
    h.u32(*alarmed_wait);
    h.u64(*waiting_since);
    h.bool(*waiting);
    h.bool(*walk);
    h.u16(enemy_at.x);
    h.u16(enemy_at.y);
    h.i32(*fight);
    h.u8(*spread);
    h.bool(*returning);
}

fn hash_area(h: &mut SyncHasher, area: &super::Area) {
    h.u16(area.min.x);
    h.u16(area.min.y);
    h.u16(area.max.x);
    h.u16(area.max.y);
}

/// The sight pass's per-figure lists (`AI-01-20`): the friends and enemies each figure perceived
/// on its last look, and the scout's player reports (`UI-01-54`). The scout's reports are rebuilt
/// on the next look and not saved (SAVE-01-T7), but they decide the player-facing signal's next
/// step, so a peer holding another list is caught.
fn hash_sight(h: &mut SyncHasher, sight: &SightLists) {
    let SightLists {
        friends,
        seen,
        scout_seen,
    } = sight;
    for list in [friends, seen, scout_seen] {
        h.len(list.len());
        for (figure, others) in list {
            h.u16(*figure);
            h.len(others.len());
            for other in others {
                h.u16(*other);
            }
        }
    }
}

/// The free game's computer seats (`AI-01-27`): which owner the computer plays, its race, its
/// seat and its level. The player itself lives beside the world (`sf-ai`) and has its own digest.
fn hash_computers(h: &mut SyncHasher, seats: &ComputerSeats) {
    let ComputerSeats { free_game, seats } = seats;
    h.bool(*free_game);
    h.len(seats.len());
    for (owner, seat) in seats {
        h.u16(*owner);
        h.u8(seat.race);
        h.u16(seat.home.x);
        h.u16(seat.home.y);
        h.u8(seat.level);
    }
}
