// SPDX-License-Identifier: GPL-3.0-or-later
//! The two notices of ours that name **what** the player lost or lacks (owner decision 2026-11-20,
//! tracker rows W1/W2): a building of the player's that fell, and the building whose worker is
//! missing for an army unit. The original's text table has neither sentence (uismall3-final
//! searched chunk 2058/2016: only 0x1156 "Sorry, not enough money", 0x1157 "Lore item already
//! exists", 0x1158 "No room in inventory", 0x11D4 "Spell already memorized" and 0x123F "Spell
//! already in book" exist for the trade and spell refusals), so the sentences are ours and are
//! English in every install - like every other notice of ours ("The queue is full", "Monument
//! claimed") - while the building's own name comes from the game data (chunk 2029's `StringID`)
//! and is therefore in the language of the install, as the existing `Needs <building>` line is.
//! Both are recorded as additions in `docs/PARITY.md` (UI-01-131).
//!
//! A full spell memory stays silent like the original: `ingame/spellbook.rs` keeps its log line.

use super::*;
use sf_game::rts::construction::{workplace, Work};

impl Game {
    /// The player's own buildings that fell this tick, each named on the notice line
    /// (`RtsEvent::Fallen`, RTS-01-32; the teardown follows `TEARDOWN_DELAY` ticks later). The
    /// event buffer is only *read* here: the sound pass drains it later in the same tick
    /// (`sound_tick`), so no cue is lost and no message is posted twice.
    pub(super) fn rts_notices(&mut self) {
        // (Also the monument's loss, below: `MonumentLost`.)
        let player = self.player();
        let fallen: Vec<String> = self
            .world
            .rts
            .events
            .iter()
            .filter_map(|event| match event {
                sf_game::rts::RtsEvent::Fallen {
                    player: owner,
                    kind,
                    ..
                } if *owner == player => Some(self.building_name(*kind)),
                _ => None,
            })
            .collect();
        for name in fallen {
            self.notice(&format!("Your {name} has been destroyed"));
        }
        // A monument or bindstone of the player's that blows emptied and reset (X4's other
        // half: `RtsEvent::MonumentLost`, RTS-01-48). The name is the object's own (chunk 2050,
        // as the monument window titles it); the sentence is ours like the building's.
        let lost: Vec<String> = self
            .world
            .rts
            .events
            .iter()
            .filter_map(|event| match event {
                sf_game::rts::RtsEvent::MonumentLost {
                    player: owner,
                    kind,
                    ..
                } if *owner == player => Some(
                    self.rts
                        .texts
                        .objects
                        .get(kind)
                        .cloned()
                        .unwrap_or_else(|| format!("Monument {kind}")),
                ),
                _ => None,
            })
            .collect();
        for name in lost {
            self.notice(&format!("Your {name} has been lost"));
        }
    }

    /// A building type's name as the game data spells it (chunk 2029, the RTS plan items'
    /// `StringID`); `Building <kind>` for a type the table lacks, as the panel's own names do.
    pub fn building_name(&self, kind: u8) -> String {
        self.rts
            .texts
            .buildings
            .get(&kind)
            .cloned()
            .unwrap_or_else(|| format!("Building {kind}"))
    }

    /// The red line of an army unit's button when one of its goods has no producer, naming the
    /// building whose worker is missing (W1: the forge). The engine's own map from a cost good to
    /// the building that makes it is the work flag's (RTS-01-20, `0x007028E5`): wood goes to the
    /// smiths (an orc's wood to its club makers), stone, moonsilver and iron to the smiths, aria
    /// and lenya to the priests - the buildings of the player and the unit's race with life left.
    /// `sf_game`'s `producer_category` gives the good's production category and `workplace` a
    /// building type's, so the two meet without a table of our own. The player's own building of
    /// that category comes first (a forge that stands), else the plan board's (a forge he may
    /// build): a unit whose goods need a building the race cannot make at all keeps the original
    /// sentence without a name.
    pub(super) fn no_producer_text(
        &self,
        w: &World,
        player: u16,
        race: u8,
        cost: &[(u8, u16)],
    ) -> String {
        const PLAIN: &str = "No worker produces the goods for this unit";
        for &(good, _) in cost.iter().take(4) {
            let Some(category) =
                sf_game::rts::monument::producer_category(w.engine_race(race), good)
            else {
                continue;
            };
            if w.producers(player, race, category) != 0 {
                continue;
            }
            if let Some(kind) = producing_building(w, player, race, category) {
                return format!("{PLAIN}: {}", self.building_name(kind));
            }
        }
        PLAIN.to_string()
    }
}

/// A building type of `race` whose workers make the army's goods of `category`: one of the
/// player's own with life left, else the first of the race's plan board (so the line names the
/// building the player would have to staff). The smallest kind wins, so the answer does not
/// depend on the order of a map's records.
fn producing_building(w: &World, player: u16, race: u8, category: u8) -> Option<u8> {
    let makes = |kind: u8| {
        workplace(w.engine_building(kind)).map(|p| p.work) == Some(Work::Produce(category))
    };
    let own = w
        .rts
        .records
        .values()
        .filter(|r| r.owner == player && r.race == race && r.health != 0 && makes(r.kind))
        .map(|r| r.kind)
        .min();
    own.or_else(|| {
        w.building_plans(player, race)
            .into_iter()
            .filter(|kind| makes(*kind))
            .min()
    })
}
