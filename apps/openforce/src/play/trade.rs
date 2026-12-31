// SPDX-License-Identifier: GPL-3.0-or-later
//! Merchants: the right click on one, the walk up to it and the opening of its window
//! (INPUT-01-05, ITEM-01-8).

use super::*;
use sf_game::Command;

/// How long the hero may walk to a merchant before the order is given up (ticks).
const TRADE_WALK_TICKS: u64 = 600;
/// How many cells the hero stays away from a merchant he walks up to (ours): one cell between
/// the two.
const TRADE_GAP: i32 = 2;

impl Game {
    /// A click on a merchant: open its window when the hero is within the merchant behaviour's
    /// reach (fewer than [`sf_game::trade::REACH`] steps, 0x006F9FA1), else walk up to it first
    /// and open it on arrival (kept: an OpenForce improvement, owner 2026-12-30; the engine shows
    /// the "too far" cursor instead).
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
        let spot = self.beside_merchant(merchant, here, there);
        self.ui_sound(sf_sound::UiCue::TradeSuccess);
        self.queue(Command::Walk {
            figure: self.hero,
            to: spot,
            run: true,
        });
        self.trade_order = Some((merchant, self.sim_tick() + TRADE_WALK_TICKS));
    }

    /// Where the hero stops in front of a merchant: a free cell [`TRADE_GAP`] cells from him, the
    /// one nearest to the hero, so the walk neither ends on his cell nor crosses it - an idle
    /// figure there would swap places with the hero (0x007693A0). Cells the hero's own sector
    /// joins come first; with none free the gap grows up to the trade's reach.
    fn beside_merchant(&self, merchant: u16, here: Cell, there: Cell) -> Cell {
        let grid = &self.world.grid;
        let side = i32::from(grid.size());
        let sector = grid.cell(here).map(|c| c.sector);
        (TRADE_GAP..sf_game::trade::REACH as i32)
            .find_map(|gap| {
                (-gap..=gap)
                    .flat_map(|dy| (-gap..=gap).map(move |dx| (dx, dy)))
                    .filter(|(dx, dy)| dx.abs().max(dy.abs()) == gap)
                    .map(|(dx, dy)| (i32::from(there.x) + dx, i32::from(there.y) + dy))
                    .filter(|&(x, y)| (0..side).contains(&x) && (0..side).contains(&y))
                    .map(|(x, y)| Cell::new(x as u16, y as u16))
                    .filter(|&cell| {
                        looting::octile(cell, there) < sf_game::trade::REACH
                            && grid.passable(cell)
                            && grid.cell(cell).map(|c| c.sector) == sector
                            && self.world.figure_at(cell, self.hero).is_none()
                    })
                    .min_by_key(|&cell| (looting::octile(here, cell), cell.y, cell.x))
            })
            // No free cell he can be reached from: the cell nearest to him nobody stands on.
            .or_else(|| {
                feedback::spread(&self.world, there, 9)
                    .into_iter()
                    .find(|&cell| self.world.figure_at(cell, self.hero).is_none())
            })
            .unwrap_or_else(|| {
                eprintln!("spellforce: no free cell beside merchant {merchant}");
                here
            })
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
