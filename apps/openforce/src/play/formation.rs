// SPDX-License-Identifier: GPL-3.0-or-later
//! The formation button of the bottom bar (FORMATION-01-08, UI-01-31).
//!
//! One button (owner's eighth playtest, UI-01-53): while the player's own figures are selected
//! and more than one (0x009E3920), a click sends command 0xFC8 (0x0069FC80 / CUiMain 0x009EC740)
//! for the group the orders go to. A selection that is no formation becomes a loose one (kind
//! 1, what the original's small button sends); a selection that is one formation steps its kind
//! on: loose -> circle -> two rows -> half circle -> block -> loose, the five kinds of
//! FORMATION-01-03.

use super::*;
use sf_game::Command;

use sf_game::figure::figure_flags;
use sf_game::formation::kind;
use sf_ui::FormationUi;

impl Game {
    /// The selected figures of the player that are alive, in the order the orders go to them; the
    /// group the formation command takes (no fallback to the hero).
    fn formation_group(&self) -> Vec<u16> {
        let owner = self.figure(self.hero).map(|f| f.owner);
        self.ordered_figures()
            .into_iter()
            .filter(|slot| {
                self.figure(*slot).is_some_and(|f| {
                    Some(f.owner) == owner && !f.is_free() && !f.has_flag(figure_flags::DEAD)
                })
            })
            .collect()
    }

    /// What the formation button shows for the selection now.
    pub(super) fn formation_ui(&self) -> FormationUi {
        let group = self.formation_group();
        if group.len() < 2 || group.len() != self.ordered_figures().len() {
            return FormationUi::Hidden;
        }
        match self.world.group_formation_kind(&group) {
            Some(shape) => FormationUi::Active(shape),
            None => FormationUi::Offered,
        }
    }

    /// A click on the one formation button: make a formation, or step its kind on.
    pub(super) fn press_formation(&mut self) {
        let kind = match self.formation_ui() {
            FormationUi::Hidden => return,
            FormationUi::Offered => kind::LOOSE,
            FormationUi::Active(kind) => sf_ui::next_formation_kind(kind),
        };
        let group = self.formation_group();
        eprintln!(
            "spellforce: formation kind {kind} for {} figure(s)",
            group.len()
        );
        self.queue(Command::Formation { group, kind });
    }
}
