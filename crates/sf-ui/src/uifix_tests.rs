// SPDX-License-Identifier: GPL-3.0-or-later
//! The interface faults of the picture review (uifix27): what must stay inside its frame.

use crate::viewport::CANVAS_HEIGHT;

/// The loading status line's baseline is the engine's 761 and its 16 px rectangle ends inside
/// the canvas (`0x00929E30`).
#[test]
fn the_loading_status_line_ends_inside_the_canvas() {
    let (_, baseline) = crate::loading::STATUS_POS;
    assert!(baseline - 13 + 16 <= CANVAS_HEIGHT as i32);
    assert_eq!(baseline, 761);
}

/// A long tip wraps within the width and keeps clear of the command strip; a short one stays one
/// line.
#[test]
fn a_long_notice_wraps_and_a_short_one_does_not() {
    let width = |s: &str| u32::try_from(s.chars().count()).unwrap_or(0) * 6;
    let max = u32::try_from(crate::hud::NOTICE_WRAP_W).unwrap_or(0);
    let long = "You can move the view with either the cursor keys or with the mouse by holding \
                down the right mouse button. You can also adjust the view by moving the mouse \
                pointer to the appropriate edge of the screen.";
    let lines = crate::hud::notice_lines(long, max, &width);
    assert!(lines.len() > 1, "{lines:?}");
    assert!(lines.iter().all(|l| width(l) <= max), "{lines:?}");
    assert_eq!(lines.join(" "), long);
    assert_eq!(
        crate::hud::notice_lines("Game saved", max, &width),
        ["Game saved"]
    );
}

/// An IPv6 address longer than a lobby line is cut after its colons, and nothing is lost.
#[test]
fn a_long_ipv6_address_is_cut_after_its_colons() {
    let address = "[2001:a61:491:9201:a53f:b540:9476:96c3]:25417";
    let lines = crate::freegame::wrap(address, 36);
    assert!(lines.len() == 2, "{lines:?}");
    assert!(lines.iter().all(|l| l.chars().count() <= 36), "{lines:?}");
    assert_eq!(lines.concat(), address);
    // A join code still stands alone, whole.
    let code = "A".repeat(50);
    assert_eq!(crate::freegame::wrap(&code, 36), [code]);
}

/// The character page's hero view ends above the experience bar (`dvDetailViewCharInfo`,
/// `0x009A4610`), so the figure's boots never cover the level.
#[test]
fn the_character_pages_hero_view_ends_above_the_xp_bar() {
    let (_, y, _, h) = crate::charwin::hero_frame_area();
    let (_, bar_top, _, _) = crate::charwin::hero_view_area();
    // The bar starts at window row 343; the equipment view's top is window row 92.
    assert!(y + h as i32 <= bar_top - 92 + 343, "{y} {h} {bar_top}");
}

/// The pre-game list reports the rows its mod-mismatch warning is drawn in.
#[test]
fn the_pregame_list_area_covers_the_mod_warning() {
    let area = crate::pregame::list_area();
    assert!(area.y <= 112, "{area:?}");
}
