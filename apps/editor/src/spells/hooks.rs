// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell event hooks of `docs/spec/EVENTS-01.md`, read-only.
//!
//! The game dispatches these since rounds 51/52 (`sf-game` `script_events.rs`, EVENTS-01 5): the
//! panel marks them `live` and lists the contract a mod's handler is written against. The hook
//! point, payload, phase and what a handler may change are the spec's own terms (EVENTS-01 1).

/// One planned hook of the spell system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hook {
    /// The event name a handler registers on.
    pub event: &'static str,
    /// Where in the engine it would fire.
    pub point: &'static str,
    /// The arguments a handler receives.
    pub payload: &'static str,
    /// `before` (the handler may cancel or write) or `after` (read-only).
    pub phase: &'static str,
    /// What a handler may change, in the spec's terms.
    pub may_change: &'static str,
}

/// The one state every hook has today.
pub const STATE: &str = "live - the game dispatches these (round 51/52); a handler registered with Events.On runs in play";

/// The five hooks of a spell's life, in the order they would fire.
pub const HOOKS: &[Hook] = &[
    Hook {
        event: "figure.cast",
        point: "job 103 PreCast (0x006EC750), after the mana test, before the caster is revealed",
        payload: "caster, spell, line, target {kind, figure, x, y}, windup_ticks",
        phase: "before",
        may_change: "cancel (the figure idles, no mana, no recast); windup_ticks (at least 1)",
    },
    Hook {
        event: "spell.add",
        point: "AddSpell (0x00728D60), before the slot is allocated",
        payload: "slot, spell, line, caster, target {kind, figure, x, y}, origin",
        phase: "before / after",
        may_change: "before: cancel the add; after: nothing",
    },
    Hook {
        event: "spell.resolve",
        point: "the slot's first handler run (0x0074B700), after the resist roll",
        payload: "slot, spell, line, caster, target, resisted, amount",
        phase: "after",
        may_change: "nothing here: change the outcome on figure.damage or spell.add (families that push no record do not fire it yet)",
    },
    Hook {
        event: "spell.end",
        point: "spell_done, before the slot is removed (EndSpell 0x0074B0A0 / Done 0x0072A730)",
        payload: "slot, spell, line, caster, target, reason, undone",
        phase: "after",
        may_change: "nothing: the slot is already undone; re-apply with AddSpell (the end reason is not reported yet)",
    },
    Hook {
        event: "spell.refresh",
        point: "Refresh (0x00729F90), after the engine verdict, before any older slot ends",
        payload: "slot, spell, line, target, older = [{slot, spell, line}], verdict, rule",
        phase: "before",
        may_change: "verdict (keep_new | refuse_new | replace) and stack (keep every older slot)",
    },
    Hook {
        event: "figure.stealth",
        point: "the invisibility flag changes (add_spell / spell_done of lines 0x56 and 0x5D)",
        payload: "figure, hidden, line (0x56 | 0x5D), cause",
        phase: "after",
        may_change: "nothing: deny stealth by cancelling the line's spell.add",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_hook_names_its_point_payload_and_phase() {
        assert!(STATE.starts_with("live"));
        for hook in HOOKS {
            assert!(!hook.event.is_empty());
            assert!(!hook.point.is_empty(), "{} has no point", hook.event);
            assert!(!hook.payload.is_empty(), "{} has no payload", hook.event);
            assert!(!hook.may_change.is_empty(), "{} has no rule", hook.event);
            assert!(
                hook.phase == "before" || hook.phase == "before / after" || hook.phase == "after",
                "{}: unexpected phase {}",
                hook.event,
                hook.phase
            );
        }
    }

    #[test]
    fn the_hooks_are_unique_and_cover_the_spell_life() {
        let mut names: Vec<&str> = HOOKS.iter().map(|h| h.event).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "a hook is listed twice");
        for event in [
            "figure.cast",
            "spell.add",
            "spell.resolve",
            "spell.end",
            "spell.refresh",
        ] {
            assert!(names.contains(&event), "{event} is missing");
        }
    }
}
