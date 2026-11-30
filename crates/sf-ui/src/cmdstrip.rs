// SPDX-License-Identifier: GPL-3.0-or-later
//! The command strip: a horizontal bar of icons above the detail window's frame, aligned to the
//! frame's edges (owner findings H10, H11, I13 and, in round 44, the move above the portrait -
//! **ours**, the original has no such control; UI-01-70/71).
//!
//! Five icons: Move, Attack (attack-move), Patrol, Hold position and the follower role. Only the
//! icons are drawn (no frame, no panel). The art is picked from the shipped UI meshes:
//! `ui_btn_bottom_travelmonument` (Move), `ui_btn_qs_action_attack` (Attack),
//! `ui_btn_bottom_formation_circle_default` (Patrol, a loop), `ui_btn_qs_action_cancel` (Hold) and
//! `ui_btn_bottom_formation_block_default` (Role). An armed or switched-on mode is tinted warm; the
//! role icon is dimmed while no follower is selected.

use sf_render::hud::Surface;

use crate::assets::AssetLoader;
use crate::hud::{Area, DETAIL_WINDOW};
use crate::skin::{Skin, UiScale};

/// The five modes of the strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandMode {
    /// Walk, do not attack on the way (the plain walk order).
    Move,
    /// Attack-move.
    Attack,
    /// Patrol; with Shift held the clicks add waypoints.
    Patrol,
    /// Hold position (a toggle on the selection).
    Hold,
    /// The follower role switch (Auto, Aggressive, Defensive).
    Role,
}

impl CommandMode {
    pub const ALL: [CommandMode; 5] = [
        CommandMode::Move,
        CommandMode::Attack,
        CommandMode::Patrol,
        CommandMode::Hold,
        CommandMode::Role,
    ];
}

/// The bar of icons (canvas pixels; owner finding of round 44): a horizontal row **above** the
/// detail window's frame, its first icon on the window's left edge and its last on the right
/// edge (the frame-fit rule, [`crate::frame_fit`]: at draw time the edges come from the measured
/// window, [`crate::hud::Hud::window_px`]; these canvas values are the same measurement at the
/// 1024 x 768 canvas and serve the hit test). Nothing else of the HUD lies in the row: the
/// portrait's status icons (UI-01-81) stand inside the window, the notice line is centred.
pub const STRIP_X: i32 = DETAIL_WINDOW.0;
/// The icons' size (the glyph meshes are 36 to 64 px) and the gap that makes five of them span
/// the window's width (166 = 5 * 30 + 4 * 4).
pub const STRIP_SIZE: i32 = 30;
pub const STRIP_GAP: i32 = 4;
pub const STRIP_PITCH: i32 = STRIP_SIZE + STRIP_GAP;
/// The space between the bar's lower edge and the frame's inner top edge (the frame's gold
/// border is about 3 canvas pixels thick).
const STRIP_FRAME_CLEARANCE: i32 = 4;
pub const STRIP_Y: i32 = DETAIL_WINDOW.1 - STRIP_FRAME_CLEARANCE - STRIP_SIZE;

/// The canvas rectangle of icon `i`.
pub fn strip_button(i: usize) -> Area {
    (
        STRIP_X + STRIP_PITCH * i32::try_from(i).unwrap_or(0),
        STRIP_Y,
        STRIP_SIZE as u32,
        STRIP_SIZE as u32,
    )
}

/// The pixel rectangle of icon `i` on a surface stretched by `scale`, fitted to the measured
/// detail `window` (pixels): the first icon starts on its left edge, the last ends on its right
/// edge, the row lies [`STRIP_FRAME_CLEARANCE`] above its top.
pub fn strip_button_px(
    i: usize,
    scale: UiScale,
    window: (i32, i32, u32, u32),
) -> (i32, i32, u32, u32) {
    let (_, _, side, _) = crate::hud::scaled_rect(strip_button(0), scale);
    let last = i32::try_from(CommandMode::ALL.len() - 1)
        .unwrap_or(1)
        .max(1);
    let span = i32::try_from(window.2).unwrap_or(0) - i32::try_from(side).unwrap_or(0);
    let step = i32::try_from(i).unwrap_or(0);
    let x = window.0 + (span * step + last / 2) / last;
    let y = window.1 - scale.y(STRIP_FRAME_CLEARANCE) - i32::try_from(side).unwrap_or(0);
    (x, y, side, side)
}

/// The tint of an armed or switched-on icon.
const ON_TINT: [u8; 3] = [255, 215, 110];

/// What the strip shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StripState {
    /// The strip is shown (a figure of the player's is selected).
    pub visible: bool,
    /// The mode whose click tool is armed.
    pub armed: Option<CommandMode>,
    /// The whole selection holds position.
    pub hold: bool,
    /// The role of the selection's followers: 0 Auto, 1 Aggressive, 2 Defensive.
    pub role: u8,
    /// A follower is selected, so the role button works.
    pub followers: bool,
}

/// The strip's art.
pub struct CommandStrip {
    glyphs: Vec<Option<Skin>>,
}

impl CommandStrip {
    pub fn load(loader: &mut AssetLoader) -> Option<CommandStrip> {
        let glyph = |loader: &mut AssetLoader, name: &str| Skin::load(loader, name).ok();
        Some(CommandStrip {
            glyphs: [
                "ui_btn_bottom_travelmonument",
                "ui_btn_qs_action_attack",
                "ui_btn_bottom_formation_circle_default",
                "ui_btn_qs_action_cancel",
                "ui_btn_bottom_formation_block_default",
            ]
            .iter()
            .map(|n| glyph(loader, n))
            .collect(),
        })
    }

    pub fn draw(
        &self,
        surface: &mut Surface,
        scale: UiScale,
        state: StripState,
        window: (i32, i32, u32, u32),
    ) -> u64 {
        if !state.visible {
            return 0;
        }
        let mut texels = 0;
        for (i, mode) in CommandMode::ALL.iter().enumerate() {
            let on = state.armed == Some(*mode)
                || (*mode == CommandMode::Hold && state.hold)
                || (*mode == CommandMode::Role && state.role != 0);
            let (opacity, tint) = if *mode == CommandMode::Role && !state.followers {
                (110, [255; 3])
            } else if on {
                (255, ON_TINT)
            } else {
                (255, [255; 3])
            };
            if let Some(Some(glyph)) = self.glyphs.get(i) {
                let (x, y, w, h) = strip_button_px(i, scale, window);
                texels += glyph.draw_into_tinted(
                    surface,
                    (
                        x,
                        y,
                        i32::try_from(w).unwrap_or(0),
                        i32::try_from(h).unwrap_or(0),
                    ),
                    opacity,
                    tint,
                );
            }
        }
        texels
    }
}

/// The mode under a canvas position.
pub fn strip_at(x: i32, y: i32) -> Option<CommandMode> {
    CommandMode::ALL.iter().enumerate().find_map(|(i, m)| {
        let a = strip_button(i);
        let inside = x >= a.0
            && y >= a.1
            && x < a.0 + i32::try_from(a.2).unwrap_or(0)
            && y < a.1 + i32::try_from(a.3).unwrap_or(0);
        inside.then_some(*m)
    })
}

/// The tooltip of a mode.
pub fn strip_tip(mode: CommandMode, state: StripState) -> crate::tooltip::Tip {
    use crate::tooltip::Tip;
    match mode {
        CommandMode::Move => Tip::new(
            "Move",
            "Walk to the clicked place without fighting on the way.",
        ),
        CommandMode::Attack => Tip::new(
            "Attack",
            "Walk to the clicked place and attack the enemies met on the way.",
        ),
        CommandMode::Patrol => Tip::new(
            "Patrol",
            "Patrol between the clicked places and back. Hold Shift to add more places.",
        ),
        CommandMode::Hold => Tip::new(
            "Hold position",
            if state.hold {
                "On: the figures attack what is in reach and never move. Click to switch off."
            } else {
                "Off: the figures attack on their own. Click to hold position."
            },
        ),
        CommandMode::Role => Tip::new(
            match state.role {
                1 => "Follower role: aggressive",
                2 => "Follower role: defensive",
                _ => "Follower role: auto",
            },
            "Auto: the game's behaviour. Aggressive: attack everything in sight. \
             Defensive: fight only when attacked. Click to switch.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud::DETAIL_WINDOW;

    /// Round 44 (owner finding): the bar replaced the old column under the mana line; the old test
    /// of that column is retired with it and this one states the new layout.
    #[test]
    fn the_icons_form_a_row_above_the_detail_window_spanning_its_width() {
        let first = strip_button(0);
        let last = strip_button(CommandMode::ALL.len() - 1);
        assert_eq!(
            first.0, DETAIL_WINDOW.0,
            "the first icon is on the left edge"
        );
        assert_eq!(
            last.0 + last.2 as i32,
            DETAIL_WINDOW.0 + DETAIL_WINDOW.2 as i32,
            "the last icon is on the right edge"
        );
        assert!(
            first.1 + first.3 as i32 <= DETAIL_WINDOW.1,
            "above the window"
        );
        for (i, mode) in CommandMode::ALL.iter().enumerate() {
            let a = strip_button(i);
            assert_eq!(a.1, first.1, "icon {i} shares the row");
            if i > 0 {
                let prev = strip_button(i - 1);
                assert_eq!(a.0, prev.0 + prev.2 as i32 + STRIP_GAP);
            }
            let (cx, cy) = (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2);
            assert_eq!(strip_at(cx, cy), Some(*mode));
            assert_eq!(strip_at(a.0, a.1), Some(*mode));
            assert_eq!(
                strip_at(a.0 + a.2 as i32 - 1, a.1 + a.3 as i32 - 1),
                Some(*mode)
            );
            assert_eq!(strip_at(a.0 + a.2 as i32, cy), None);
            assert_eq!(strip_at(cx, a.1 - 1), None);
        }
    }

    #[test]
    fn the_pixel_row_fits_the_measured_window_at_any_scale() {
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440)] {
            let scale = UiScale::filling(w, h);
            let window = crate::hud::scaled_rect(DETAIL_WINDOW, scale);
            let first = strip_button_px(0, scale, window);
            let last = strip_button_px(CommandMode::ALL.len() - 1, scale, window);
            assert_eq!(first.0, window.0);
            assert_eq!(last.0 + last.2 as i32, window.0 + window.2 as i32);
            assert!(first.1 + first.3 as i32 <= window.1);
        }
    }
}
