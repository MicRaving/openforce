// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua surface of the event bus (`docs/spec/EVENTS-01.md` §4.9): the five `Events` entries and
//! the event ids of its §4.1 table, each with the phase it runs in.
//!
//! The game dispatches these since rounds 51/52. Whether an id is live is read from the game's own
//! dispatch table (`sf_scriptapi::events`, [`is_live`]), not kept as a second list here: an id the
//! table does not know is marked planned in the completion list, so a script written against it
//! is written against the spec, not against a shipped engine.

/// Whether the game dispatches the event id `id` (it is in the bus's dispatch table).
pub fn is_live(id: &str) -> bool {
    sf_scriptapi::events::EventId::of(id).is_some()
}

/// Whether the game also runs a `before` phase for `id` (a handler may veto or change it).
pub fn has_before(id: &str) -> bool {
    sf_scriptapi::events::EventId::of(id).is_some_and(|e| e.before_supported())
}

/// One event id of the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventDecl {
    /// The id a script passes to `Events.On`, such as `figure.damage`.
    pub id: &'static str,
    /// The phase a handler can run in: `before` (it may change the event) or `after`.
    pub phase: &'static str,
    /// What the event reports, in a few words.
    pub what: &'static str,
}

/// The event ids, in the order of the spec's table (§4.1).
pub const EVENTS: [EventDecl; 26] = [
    EventDecl {
        id: "figure.cast",
        phase: "before",
        what: "a figure begins a cast",
    },
    EventDecl {
        id: "spell.add",
        phase: "before",
        what: "a spell enters the spell table",
    },
    EventDecl {
        id: "spell.resolve",
        phase: "after",
        what: "a spell's effect lands on its target",
    },
    EventDecl {
        id: "spell.end",
        phase: "after",
        what: "a lasting spell ends",
    },
    EventDecl {
        id: "spell.refresh",
        phase: "before",
        what: "a new spell meets an older one on the same target",
    },
    EventDecl {
        id: "figure.enter_cell",
        phase: "after",
        what: "a figure arrives on a new cell (filter by area or figure)",
    },
    EventDecl {
        id: "figure.stealth",
        phase: "after",
        what: "a figure becomes hidden from, or visible to, its enemies",
    },
    EventDecl {
        id: "figure.attack",
        phase: "before",
        what: "a figure makes a blow or releases a shot",
    },
    EventDecl {
        id: "figure.melee_hit",
        phase: "before",
        what: "a melee blow connects",
    },
    EventDecl {
        id: "figure.ranged_hit",
        phase: "before",
        what: "an arrow or physical effect lands",
    },
    EventDecl {
        id: "figure.damage",
        phase: "before",
        what: "a figure takes damage",
    },
    EventDecl {
        id: "figure.dying",
        phase: "before",
        what: "a figure is decided dead, before the death is final",
    },
    EventDecl {
        id: "figure.death",
        phase: "after",
        what: "a figure dies",
    },
    EventDecl {
        id: "building.done",
        phase: "before",
        what: "construction, upgrade or production completes",
    },
    EventDecl {
        id: "building.worker_enter",
        phase: "before",
        what: "a worker is assigned to or arrives at a workplace",
    },
    EventDecl {
        id: "building.worker_leave",
        phase: "after",
        what: "a worker leaves a workplace",
    },
    EventDecl {
        id: "building.hit",
        phase: "before",
        what: "a blow lands on a building",
    },
    EventDecl {
        id: "building.destroyed",
        phase: "after",
        what: "a building falls",
    },
    EventDecl {
        id: "building.removed",
        phase: "after",
        what: "a building is torn down",
    },
    EventDecl {
        id: "spell.tick",
        phase: "after",
        what: "a lasting spell's handler runs again",
    },
    EventDecl {
        id: "aura.apply",
        phase: "before",
        what: "an aura starts or reaches a figure",
    },
    EventDecl {
        id: "aura.remove",
        phase: "after",
        what: "an aura stops",
    },
    EventDecl {
        id: "spell.dispel",
        phase: "before",
        what: "a dispel decides on an aura",
    },
    EventDecl {
        id: "item.equip",
        phase: "before",
        what: "a figure puts an item on",
    },
    EventDecl {
        id: "item.unequip",
        phase: "before",
        what: "a figure takes an item off",
    },
    EventDecl {
        id: "figure.level_up",
        phase: "after",
        what: "a hero gains a level",
    },
];

/// The `Events` functions, as the spec names them: the bare name and a one-line signature.
pub const EVENT_CALLS: [(&str, &str); 5] = [
    (
        "On",
        "Events.On(id, fn, opts) registers a handler and returns its handle",
    ),
    ("Off", "Events.Off(handle) unregisters a handler"),
    (
        "Random",
        "Events.Random(bound) draws from the mod's own stream, 0 to bound",
    ),
    ("Tick", "Events.Tick() returns the simulation tick"),
    ("State", "Events.State is the mod's saved plain-data table"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_id_is_unique_and_dotted() {
        for (i, e) in EVENTS.iter().enumerate() {
            assert!(e.id.contains('.'), "{} is not dotted", e.id);
            assert!(
                !EVENTS.iter().skip(i + 1).any(|o| o.id == e.id),
                "{} is listed twice",
                e.id
            );
        }
    }

    #[test]
    fn every_listed_id_is_in_the_games_dispatch_table() {
        for e in &EVENTS {
            assert!(is_live(e.id), "{} is not dispatched by the game", e.id);
        }
        // The game's before phase is its own table (not every spec "before" has one yet).
        assert!(has_before("figure.cast"));
        assert!(!has_before("figure.death"));
        assert!(!is_live("figure.nonsense"));
    }

    #[test]
    fn phases_are_before_or_after() {
        assert!(EVENTS
            .iter()
            .all(|e| e.phase == "before" || e.phase == "after"));
        let figure_damage = EVENTS.iter().find(|e| e.id == "figure.damage");
        assert_eq!(figure_damage.map(|e| e.phase), Some("before"));
    }
}
