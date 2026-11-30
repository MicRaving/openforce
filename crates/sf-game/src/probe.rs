// SPDX-License-Identifier: GPL-3.0-or-later
//! The step's timing probe (ours, perf-r38): names the stage of [`crate::World::step`] that runs,
//! so a host can measure where a tick's time goes.
//!
//! The sim keeps no clock: it only calls a hook the host installed, on entering and leaving a
//! stage; with no hook installed a span is one thread-local read. The hook must not touch the
//! world (it gets no access to it), so a measured run steps exactly like an unmeasured one.

use std::cell::Cell;

/// A stage of the tick (CORE-01-06's order), plus the nested work measured on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    /// The strategy pass of the creature clans.
    Creatures,
    /// The AI players' economy (AI-01-26; retired in ai-r38: the computer players of AI-02 run
    /// before the tick). Kept so the probe's columns stay; always zero.
    AiPlayers,
    /// The formations' trigger.
    Formations,
    /// The battle AI's sight pass.
    Sight,
    /// The figure jobs (the whole pass; its nested stages are counted on their own).
    Figures,
    /// The battle check of one figure's turn (target and action choice, the AI's casts).
    Battle,
    /// A path search ([`crate::world::GridPlanner`]).
    Path,
    /// The spell timers and the scheduled events.
    Spells,
    /// Regeneration.
    Regen,
    /// Spell projectiles and effect records.
    Projectiles,
    /// The hero, monument, building, visual-effect, loot and respawn passes.
    Rest,
}

impl Stage {
    /// Every stage, in the tick's order.
    pub const ALL: [Stage; 11] = [
        Stage::Creatures,
        Stage::AiPlayers,
        Stage::Formations,
        Stage::Sight,
        Stage::Figures,
        Stage::Battle,
        Stage::Path,
        Stage::Spells,
        Stage::Regen,
        Stage::Projectiles,
        Stage::Rest,
    ];

    /// A short name for reports.
    pub fn name(self) -> &'static str {
        match self {
            Stage::Creatures => "creatures",
            Stage::AiPlayers => "ai_players",
            Stage::Formations => "formations",
            Stage::Sight => "sight",
            Stage::Figures => "figures",
            Stage::Battle => "battle",
            Stage::Path => "path",
            Stage::Spells => "spells",
            Stage::Regen => "regen",
            Stage::Projectiles => "projectiles",
            Stage::Rest => "rest",
        }
    }
}

/// The host's hook: called with the stage and `true` on entering it, `false` on leaving it.
pub type Hook = fn(Stage, bool);

thread_local! {
    static HOOK: Cell<Option<Hook>> = const { Cell::new(None) };
}

/// Install (or with `None` remove) this thread's hook.
pub fn set_hook(hook: Option<Hook>) {
    HOOK.with(|h| h.set(hook));
}

/// A stage that lasts until the value is dropped.
#[must_use]
pub struct Span(Option<(Hook, Stage)>);

/// Enter `stage`; leaving it is the drop of the returned span.
pub fn span(stage: Stage) -> Span {
    let hook = HOOK.with(Cell::get);
    if let Some(h) = hook {
        h(stage, true);
    }
    Span(hook.map(|h| (h, stage)))
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some((h, stage)) = self.0 {
            h(stage, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static SEEN: std::cell::RefCell<Vec<(Stage, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn record(stage: Stage, enter: bool) {
        SEEN.with(|s| s.borrow_mut().push((stage, enter)));
    }

    #[test]
    fn a_span_reports_its_entry_and_exit_only_with_a_hook() {
        {
            let _s = span(Stage::Sight);
        }
        assert!(SEEN.with(|s| s.borrow().is_empty()));
        set_hook(Some(record));
        {
            let _outer = span(Stage::Figures);
            let _inner = span(Stage::Path);
        }
        set_hook(None);
        let seen = SEEN.with(|s| s.borrow().clone());
        assert_eq!(
            seen,
            vec![
                (Stage::Figures, true),
                (Stage::Path, true),
                (Stage::Path, false),
                (Stage::Figures, false)
            ]
        );
    }
}
