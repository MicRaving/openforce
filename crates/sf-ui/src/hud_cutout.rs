// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutout of the quick-select buttons (UI-01-90): the blue ground and the picture of a
//! worker-race or control-group button are cut to the shape `ui_btn_qs_grouprace_alpha` (a rounded
//! square), then the border frame is drawn over the cut edge.

use sf_render::hud::Surface;

use crate::skin::{AlphaMask, Skin, UiScale};

/// The button's picture size in canvas pixels (the frame art is 43 x 43).
pub const BUTTON_SIZE: i32 = 43;
/// How far the 64 x 64 ground reaches past the button on each side (centred).
const GROUND_OVERHANG: i32 = 10;

/// Draw the ground and the picture of the button at canvas `(x, y)` through `mask`. `picture`
/// paints onto a scratch surface of the button's pixel size (origin 0, 0). Without a mask (an
/// install that lacks the texture) the ground is clipped to the button's rectangle and the picture
/// drawn as it is. Returns the texels written.
pub fn draw(
    surface: &mut Surface,
    mask: Option<&AlphaMask>,
    ground: &Skin,
    at: (i32, i32),
    scale: UiScale,
    picture: &dyn Fn(&mut Surface, i32, i32),
) -> u64 {
    let (x0, y0) = (scale.x(at.0), scale.y(at.1));
    let (w, h) = (
        (scale.x(at.0 + BUTTON_SIZE) - x0).max(1),
        (scale.y(at.1 + BUTTON_SIZE) - y0).max(1),
    );
    let (gw, gh) = ground.size();
    let (gw, gh) = (
        scale.x(i32::try_from(gw).unwrap_or(0)).max(1),
        scale.y(i32::try_from(gh).unwrap_or(0)).max(1),
    );
    let (gx, gy) = (
        scale.x(at.0 - GROUND_OVERHANG) - x0,
        scale.y(at.1 - GROUND_OVERHANG) - y0,
    );
    let paint = |scratch: &mut Surface| {
        ground.draw_into(scratch, gx, gy, gw, gh);
        picture(scratch, w, h);
    };
    match mask {
        Some(mask) => mask.paint(surface, (x0, y0, w, h), &paint),
        None => {
            let Ok(mut scratch) = Surface::new(w.unsigned_abs(), h.unsigned_abs()) else {
                return 0;
            };
            paint(&mut scratch);
            for row in 0..scratch.height() {
                for col in 0..scratch.width() {
                    if let (Some(p), Ok(dx), Ok(dy)) = (
                        scratch.pixel(col, row),
                        u32::try_from(x0 + col as i32),
                        u32::try_from(y0 + row as i32),
                    ) {
                        if p[3] != 0 {
                            surface.blend_premultiplied(dx, dy, p);
                        }
                    }
                }
            }
        }
    }
    u64::from(w.unsigned_abs()) * u64::from(h.unsigned_abs())
}
