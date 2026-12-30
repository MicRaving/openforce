// SPDX-License-Identifier: GPL-3.0-or-later
//! Merchants: the right click on one, the walk up to it and the opening of its window
//! (INPUT-01-05, ITEM-01-8).

use super::*;
use sf_game::Command;

/// How long the hero may walk to a merchant before the order is given up (ticks).
const TRADE_WALK_TICKS: u64 = 600;

impl Game {
    /// A click on a merchant: open its window when the hero is within the merchant behaviour's
    /// reach (fewer than [`sf_game::trade::REACH`] steps, 0x006F9FA1), else walk up to it first
    /// and open it on arrival (draft: the engine shows the "too far" cursor instead).
    pub fn click_merchant(&mut self, merchant: u16) {
        let Some(there) = self.figure(merchant).map(|f| f.cell) else {
            return;
        };
        // A window open for another merchant goes away with this click (G2-1).
        if let Some(ui) = self.ui.as_mut() {
            ui.close_trade_for_other(merchant);
        }
        let Some(here) = self.figure(self.hero).map(|f| f.cell) else {
            return;
        };
        if looting::octile(here, there) < sf_game::trade::REACH {
            self.trade_order = None;
            let opened = self
                .ui
                .as_mut()
                .is_some_and(|ui| ui.open_trade(&self.world, self.hero, merchant));
            // The click's own answer; the window's opening sound comes with the window.
            self.ui_sound(if opened {
                sf_sound::UiCue::TradeSuccess
            } else {
                sf_sound::UiCue::TradeFailed
            });
            if !opened {
                eprintln!("spellforce: merchant {merchant} cannot be opened");
            }
            return;
        }
        let spot = feedback::spread(&self.world, there, 1)
            .first()
            .copied()
            .unwrap_or(there);
        self.ui_sound(sf_sound::UiCue::TradeSuccess);
        self.queue(Command::Walk {
            figure: self.hero,
            to: spot,
            run: true,
        });
        self.trade_order = Some((merchant, self.sim_tick() + TRADE_WALK_TICKS));
    }

    /// The walk to a merchant ends: open its window on arrival, give up after a while.
    pub(super) fn trade_walk(&mut self) {
        let Some((merchant, deadline)) = self.trade_order else {
            return;
        };
        let cells = (
            self.figure(self.hero).map(|f| f.cell),
            self.figure(merchant).map(|f| f.cell),
        );
        match cells {
            (Some(here), Some(there)) if looting::octile(here, there) < sf_game::trade::REACH => {
                self.trade_order = None;
                if let Some(ui) = self.ui.as_mut() {
                    ui.open_trade(&self.world, self.hero, merchant);
                }
            }
            (Some(_), Some(_)) if self.sim_tick() < deadline => {}
            _ => self.trade_order = None,
        }
    }
}
