// SPDX-License-Identifier: GPL-3.0-or-later
//! The match referee (AI-02-10): who is defeated and how the seats stand. It reads the whole
//! world - it is the game's end test and the report, not a player - and no seat reads it.

use sf_game::figure::figure_flags;
use sf_game::World;

/// The engine's defeat test of a clan (`0x0096780E`, the free game's end check): defeated
/// unless it holds a bindstone or owns a living figure.
pub fn defeated(world: &World, owner: u16) -> bool {
    let bindstone = world
        .rts
        .monuments
        .values()
        .any(|m| m.owner == owner && m.is_bindstone());
    !bindstone && !world.figures().any(|(_, f)| f.owner == owner && alive(f))
}

fn alive(f: &sf_game::Figure) -> bool {
    !f.is_free() && f.flags & (figure_flags::DEAD | figure_flags::RESERVED_ONLY) == 0
}

/// A seat's standing at a moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub owner: u16,
    pub avatar_alive: bool,
    pub workers: u32,
    pub soldiers: u32,
    pub heroes: u32,
    pub buildings: u32,
    pub sites: u32,
    pub monuments: u32,
    pub bindstones: u32,
    /// The army's summed life times level (the brain's strength measure).
    pub army_strength: u64,
    /// Wood, stone, iron, food, aria, lenya, moonsilver, meat.
    pub stock: [u32; 8],
    pub defeated: bool,
}

impl Standing {
    /// A score for a match that runs out of time (ours): army, buildings, monuments.
    pub fn score(&self) -> u64 {
        if self.defeated {
            return 0;
        }
        self.army_strength / 10
            + u64::from(self.buildings) * 200
            + u64::from(self.monuments) * 500
            + u64::from(self.workers) * 50
            + if self.avatar_alive { 1000 } else { 0 }
    }
}

pub fn standing(world: &World, owner: u16, race: u8) -> Standing {
    let mut s = Standing {
        owner,
        defeated: defeated(world, owner),
        ..Standing::default()
    };
    for (i, f) in world.figures() {
        if f.owner != owner || !alive(f) {
            continue;
        }
        if world.avatar_of(owner) == Some(i) {
            s.avatar_alive = true;
        } else if f.job.task == sf_game::heroes::KIND_HERO {
            s.heroes += 1;
        } else if world.is_worker(i) {
            s.workers += 1;
        } else {
            s.soldiers += 1;
            s.army_strength += u64::try_from(f.stats.life.current().max(0)).unwrap_or(0)
                * u64::from(f.level.max(1));
        }
    }
    for r in world.rts.records.values().filter(|r| r.owner == owner) {
        // A ruin in its sink window is no building the match score counts (RTS-01-105).
        if r.health == 0 {
            continue;
        }
        if r.is_complete() {
            s.buildings += 1;
        } else {
            s.sites += 1;
        }
    }
    for m in world.rts.monuments.values().filter(|m| m.owner == owner) {
        if m.is_bindstone() {
            s.bindstones += 1;
        } else {
            s.monuments += 1;
        }
    }
    let side = sf_game::rts::goods::side_of_race(race);
    let st = world.rts.stocks.get(owner);
    use sf_game::rts::good;
    s.stock = [
        good::WOOD,
        good::STONE,
        good::IRON,
        good::FOOD,
        good::ARIA,
        good::LENYA,
        good::MOONSILVER,
        good::MEAT,
    ]
    .map(|g| st.amount(side, g));
    s
}
