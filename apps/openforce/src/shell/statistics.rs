// SPDX-License-Identifier: GPL-3.0-or-later
//! The free game's end statistics panel (UI-01-91c): the session end's screen, opened when the
//! player leaves a free game (`0x00583660`'s free-game branch -> `0x00599B80`, UI-01-97), closed
//! by its button, Enter or Escape, which returns to the main menu (the engine's order).
//!
//! Not the defeat's screen: a defeat only posts its message and the game runs on
//! (FREEGAME-01-07).

use super::*;
use sf_render::hud::Surface;
use sf_ui::skin::UiScale;
use sf_ui::statistics::{StatData, StatEvent, StatMode, StatRow, StatisticsPanel};
use sf_ui::tree::Kind;

/// The panel: its widget tree keeps the drawn picture (UI-TREE-11).
pub(super) struct StatsUi {
    pub(super) panel: StatisticsPanel,
}

impl Shell {
    /// The rows of the running game's players, from the world's counters.
    fn statistics_data(&self) -> Option<StatData> {
        let game = self.game.as_deref()?;
        let world = game.world_ref();
        let human = play::HERO_OWNER;
        let human_name = if self.hero_name.is_empty() {
            self.player.clone()
        } else {
            self.hero_name.clone()
        };
        let computers: Vec<(u16, String)> = self
            .free_start
            .as_ref()
            .map(|s| {
                s.computers()
                    .into_iter()
                    .map(|(owner, seat)| (owner, seat.label.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut owners: Vec<u16> = vec![human];
        owners.extend(computers.iter().map(|(o, _)| *o));
        let rows = owners
            .into_iter()
            .map(|owner| {
                let s = world.player_stats.get(owner).cloned().unwrap_or_default();
                let name = if owner == human {
                    human_name.clone()
                } else {
                    computers
                        .iter()
                        .find(|(o, _)| *o == owner)
                        .map(|(_, l)| l.clone())
                        .unwrap_or_default()
                };
                StatRow {
                    name,
                    team_byte: s.team_byte(),
                    efficiency: s.efficiency(),
                    score: s.score(),
                    units: [
                        s.created_units,
                        s.defeated_units(),
                        s.buildings_produced,
                        s.buildings_destroyed,
                        s.largest_army,
                    ],
                    resources: s.resources,
                }
            })
            .collect();
        // The winner line shows the name of the winning player's row, and "Unknown" only when no
        // row is the winner (`0x00A1C960`: the winner id looked up among the rows). The end
        // check's latched outcome says who won when it has spoken (`0x005862B0`); a session left
        // before it did is read by the engine's defeat test (`0x0096780E`): the human while his
        // clan is not defeated, else the first computer player that is not.
        let first_computer_standing = || {
            computers
                .iter()
                .find(|(owner, _)| !freegame::defeated(world, *owner))
                .map(|(_, label)| label.clone())
        };
        let winner = match self.free_outcome {
            Some(FreeOutcome::Won) => Some(human_name.clone()),
            Some(FreeOutcome::Lost) => first_computer_standing(),
            None if freegame::defeated(world, human) => first_computer_standing(),
            None => Some(human_name.clone()),
        };
        Some(StatData {
            seconds: u32::try_from(world.tick / u64::from(sf_game::TICKS_PER_SECOND))
                .unwrap_or(u32::MAX),
            winner,
            rows,
        })
    }

    /// A free game's session ended: show the statistics over the finished game (the engine's
    /// leave path, `0x00583660`: with the free-game byte set it builds `0x00599B80`'s panel
    /// instead of the main menu). `false` when the panel cannot be built, so the caller returns
    /// to the menu as any other game does.
    pub(super) fn open_statistics(&mut self) -> bool {
        let Some(data) = self.statistics_data() else {
            return false;
        };
        let mut loader = self.asset_loader();
        let Some(boot) = self.boot.as_ref() else {
            return false;
        };
        match StatisticsPanel::new(&mut loader, &boot.strings, data) {
            Ok(panel) => {
                self.stats_ui = Some(StatsUi { panel });
                self.enter(Phase::Statistics);
                true
            }
            Err(e) => {
                self.note(format!("cannot build the statistics panel: {e}"));
                false
            }
        }
    }

    /// What kind of session is running, for the end screen's rule (UIG-08): a campaign's end is
    /// its extro and the main menu, a free game's and a multiplayer game's is the statistics
    /// panel (`0x00599B80`'s free-game byte; PLAY-01-12).
    pub(super) fn session_end(&self) -> sf_ui::SessionEnd {
        match self.game_type {
            GameType::FreeGame => {
                if self.free_start.as_ref().is_some_and(|s| s.mp.is_some()) {
                    sf_ui::SessionEnd::Multiplayer
                } else {
                    sf_ui::SessionEnd::FreeGame
                }
            }
            _ => sf_ui::SessionEnd::Campaign,
        }
    }

    /// The player leaves the running game (the in-game menu's Main Menu, Escape without a menu):
    /// the session ends here, so the end-of-session autosave is written first (SAVE-01-19,
    /// `0x00583660` -> `0x00586B00` with flag 8 in single player / 3 otherwise: the same request
    /// the campaign end makes). That is the save a player keeps after quitting, and it carries
    /// the map being left as its dump - so leaving right after a portal loses nothing
    /// (CAMPAIGN-01-11: the map change itself writes no autosave). Then a free game's statistics
    /// panel opens (`0x00583660` -> `0x00599B80`, UI-01-97); any other game returns to the menu.
    pub(super) fn leave_running_game(&mut self) {
        self.autosave_on_session_end();
        if self.session_end().shows_score_screen() && self.game.is_some() && self.open_statistics()
        {
            return;
        }
        self.leave_game();
    }

    /// The end-of-session autosave (SAVE-01-19): one `AUTOSAVE` save of the running game, written
    /// before the session is dropped. Nothing happens without a running game; a failed write is
    /// noted and never blocks leaving. The campaign end has its own call (`flow::end_session`), so
    /// this one runs only on the leave paths that have not saved yet.
    pub(super) fn autosave_on_session_end(&mut self) {
        if self.game.is_none() {
            return;
        }
        if let Err(e) = self.save_with_label("AUTOSAVE") {
            self.note(format!("the end-of-session save failed: {e}"));
            // The player reads it on the next screen (PLAY-01-12): the menu, or the statistics
            // panel's menu after it.
            self.post_save_failed();
        }
    }

    /// The panel as a window-sized image.
    pub(super) fn statistics_image(
        &mut self,
        view: Viewport,
    ) -> R<std::sync::Arc<sf_render::gpu::Frame>> {
        let Some((_, fonts)) = self.ui_fonts.as_ref() else {
            return Err(err(ErrorKind::Schema, "no screen fonts"));
        };
        let Some(ui) = self.stats_ui.as_mut() else {
            return Err(err(ErrorKind::Schema, "no statistics panel"));
        };
        ui.panel.image(fonts, view)
    }

    /// The statistics panel as the scenario probe sees it: the shown mode, each row's team
    /// cell (the caption text/glyph codes/colour the pictogram rule `0x00A1CAE0` writes, its
    /// rectangle, and the pixels it actually draws in that rectangle) and the other cells'
    /// captions. `null` while no statistics panel is open.
    pub(crate) fn statistics_probe(&self) -> serde_json::Value {
        use serde_json::json;
        let Some(ui) = self.stats_ui.as_ref() else {
            return serde_json::Value::Null;
        };
        let panel = &ui.panel;
        let tree = panel.tree();
        let mode = match panel.mode() {
            StatMode::Overview => "Overview",
            StatMode::Units => "Units",
            StatMode::Resources => "Resources",
        };
        // Draw the panel and the same panel with the team captions blanked, so the drawn ink of
        // each team cell is measured in its own canvas rectangle.
        let fonts = self.ui_fonts.as_ref().map(|(_, fonts)| fonts);
        let mut bare = tree.clone();
        for r in 0..panel.row_count() {
            if let Some(id) = bare.id(&format!("grid.row{r}.cell{r}_0")) {
                bare.set_text(id, "");
            }
        }
        let draw = |t: &sf_ui::tree::Tree<sf_ui::statistics::StatAction>| -> Option<Surface> {
            let fonts = fonts?;
            let mut surface = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).ok()?;
            surface.fill([0, 0, 0, 255]);
            t.draw_scaled(&mut surface, fonts, UiScale::IDENTITY);
            Some(surface)
        };
        let full = draw(tree);
        let blank = draw(&bare);
        let cell_json = |r: usize, c: usize| -> serde_json::Value {
            let path = format!("grid.row{r}.cell{r}_{c}");
            let Some(node) = tree.find(&path) else {
                return json!(null);
            };
            let rect = node.canvas_rect();
            let text = node.text().unwrap_or("");
            let (font, align, colour) = match node.kind() {
                Kind::Text(caption) => (
                    caption.font,
                    match caption.align {
                        sf_ui::widget::Align::Left => "left",
                        sf_ui::widget::Align::Centre => "centre",
                        sf_ui::widget::Align::Right => "right",
                    },
                    caption.colour,
                ),
                _ => (0, "none", [255, 255, 255]),
            };
            let ink = match (full.as_ref(), blank.as_ref()) {
                (Some(full), Some(blank)) => {
                    let x0 = rect.x.max(0) as u32;
                    let y0 = rect.y.max(0) as u32;
                    let x1 = (rect.x + i32::try_from(rect.w).unwrap_or(i32::MAX))
                        .max(0)
                        .min(CANVAS_WIDTH as i32) as u32;
                    let y1 = (rect.y + i32::try_from(rect.h).unwrap_or(i32::MAX))
                        .max(0)
                        .min(CANVAS_HEIGHT as i32) as u32;
                    let (mut count, mut bx0, mut by0, mut bx1, mut by1) =
                        (0u32, u32::MAX, u32::MAX, 0u32, 0u32);
                    for y in y0..y1 {
                        for x in x0..x1 {
                            if full.pixel(x, y) != blank.pixel(x, y) {
                                count += 1;
                                bx0 = bx0.min(x);
                                by0 = by0.min(y);
                                bx1 = bx1.max(x + 1);
                                by1 = by1.max(y + 1);
                            }
                        }
                    }
                    if count == 0 {
                        json!({"pixels": 0})
                    } else {
                        json!({
                            "pixels": count,
                            "x": bx0,
                            "y": by0,
                            "w": bx1 - bx0,
                            "h": by1 - by0,
                        })
                    }
                }
                _ => json!(null),
            };
            json!({
                "text": text,
                "glyphs": text.chars().map(u32::from).collect::<Vec<_>>(),
                "colour": format!("{:02x}{:02x}{:02x}", colour[0], colour[1], colour[2]),
                "font": font,
                "align": align,
                "rect": [rect.x, rect.y, rect.w, rect.h],
                "visible": node.is_visible(),
                "ink": ink,
            })
        };
        let rows = panel.row_count();
        let team: Vec<serde_json::Value> = (0..rows).map(|r| cell_json(r, 0)).collect();
        let names: Vec<serde_json::Value> = (0..rows).map(|r| cell_json(r, 1)).collect();
        json!({
            "mode": mode,
            "rows": rows,
            "team": team,
            "names": names,
        })
    }

    pub(super) fn statistics_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let (x, y) = view
            .to_canvas(self.cursor.0 as i32, self.cursor.1 as i32)
            .unwrap_or((-1, -1));
        let mut event = None;
        if let Some(ui) = self.stats_ui.as_mut() {
            // One route through the tree: a move over a button with no hover skin damages nothing,
            // a press or release the one button (UI-TREE-04), a mode switch its captions.
            event = ui.panel.pointer(x, y, pressed);
        }
        self.statistics_event(event);
    }

    pub(super) fn statistics_key(&mut self, key: LiveKey) {
        if matches!(key, LiveKey::Escape | LiveKey::Enter) {
            let event = self.stats_ui.as_mut().and_then(|ui| ui.panel.key_close());
            self.statistics_event(event);
        }
    }

    fn statistics_event(&mut self, event: Option<StatEvent>) {
        if event == Some(StatEvent::Close) {
            self.stats_ui = None;
            self.leave_game();
        }
    }
}
