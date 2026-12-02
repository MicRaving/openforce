// SPDX-License-Identifier: GPL-3.0-or-later
//! The loading screen (`UI-01-22`): the full-screen loading picture and a status line.
//!
//! # What is exact
//!
//! * `AppMenu` builds a screen container `<Cont>Splash` and a second container `<Cont>IndDisp`
//!   (`0x0058E440`, the function the SFSF vanilla fix hooks as `createSplashScreen`). The picture
//!   is chosen by the campaign index at `AppMenu + 0x49C`: 0 `ui_mainmenu_bg_loading_sf1`,
//!   1 `..._sf1addon01`, 2 `..._sf1addon02`; the picture fills the screen like the menu's.
//! * The status line is the label `<Ctrl>lbSplash`, font index 7 (the *neg* face: black ink),
//!   left aligned at x = 308.0 (`0x439A0000`) with its **baseline** at 761.0 (`0x443E4000`,
//!   passed to the label's baseline setter `0x00929E30`): the whole line, descenders included,
//!   lies inside the 768 canvas.
//! * The strings are literals of the executable, written to that label as the start proceeds
//!   (`CAppMenu::StartGame`, `0x00599040`; new game: `0x005855A0`): "Initializing Platform",
//!   "Presetting Inventory", "Presetting Inventory - Starterkit" (the starter kit is read),
//!   "Saved Game" / "Quicksaved Game" (a save is loaded), "Almost there" (the last step).
//!
//! # What is draft
//!
//! The "LOADING..." caption (top right in the original's screenshot) is part of the picture's
//! art (checked on the captures of all three pictures' sf1 variant), so nothing draws it.
//!
//! # A mod's own loading screen (DOC-05)
//!
//! SFSF's `createSplashScreen` hook (`sf_vanilla_fix_hook.c`, `CreateSplashScreenHelper`) reads
//! the map the splash is built for and puts the mesh `sfsf\screens.json` names for it into the
//! container's `.bgr`, in place of the campaign picture; with no entry the slot's picture stands.
//! [`build_with_backdrop`] is that rule: the map's entry, drawn full-screen, else the picture.

use sf_render::hud::Rect;
use sf_render::R;

use crate::assets::AssetLoader;
use crate::hud::Area;
use crate::skin::Skin;
use crate::viewport::{CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Image, Label, Screen, Widget};

/// The status label's x and **baseline** (`0x0058E440`; the label's baseline setter `0x00929E30`,
/// reached through the base class's slot `0x2C` = `0x00911A00`, which scales 761 to the display
/// height, moves the rectangle up by the face's ascent).
pub const STATUS_POS: (i32, i32) = (308, 761);
/// The label's rectangle starts this far above the baseline (the 16 px line every other
/// baseline-placed label uses, `freegame.rs` `BASELINE_UP`; the rectangle is ours).
const STATUS_BASELINE_UP: i32 = 13;
/// The status label's font index: the black face.
pub const STATUS_FONT: u8 = 7;

/// A step the start reports on the status line (`CAppMenu::StartGame`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadStep {
    InitializingPlatform,
    PresettingInventory,
    PresettingStarterkit,
    SavedGame,
    QuicksavedGame,
    AlmostThere,
}

impl LoadStep {
    /// The executable's literal.
    pub fn text(self) -> &'static str {
        match self {
            LoadStep::InitializingPlatform => "Initializing Platform",
            LoadStep::PresettingInventory => "Presetting Inventory",
            LoadStep::PresettingStarterkit => "Presetting Inventory - Starterkit",
            LoadStep::SavedGame => "Saved Game",
            LoadStep::QuicksavedGame => "Quicksaved Game",
            LoadStep::AlmostThere => "Almost there",
        }
    }
}

/// The loading picture of campaign index `0` (base), `1` (add-on 1) or `2` (add-on 2); any
/// other index has none (the engine builds no picture then).
pub fn background_mesh(campaign_index: u8) -> Option<&'static str> {
    match campaign_index {
        0 => Some("ui_mainmenu_bg_loading_sf1"),
        1 => Some("ui_mainmenu_bg_loading_sf1addon01"),
        2 => Some("ui_mainmenu_bg_loading_sf1addon02"),
        _ => None,
    }
}

/// Build the loading screen for a campaign with `status` on its status line.
pub fn build(loader: &mut AssetLoader, campaign_index: u8, status: &str) -> R<Screen<()>> {
    build_with_backdrop(loader, campaign_index, None, status)
}

/// Build the loading screen with a **mod's** backdrop (`sfsf/screens.json`, DOC-05): the `.msb`
/// the enabled mod set names for the map being loaded. SFSF's `createSplashScreen` hook puts that
/// mesh into the splash container's `.bgr` in place of the campaign picture (`sf_vanilla_fix_hook.c`
/// `CreateSplashScreenHelper`), so the mod's mesh is drawn full-screen exactly where the campaign
/// picture would be; a mesh the art source does not hold falls back to the campaign picture.
///
/// The mod's mesh is drawn **stretched**: a container background fills the screen whatever size
/// the mesh is authored at, while the shipped pictures are already canvas-sized (and keep the
/// plain draw, so their pixels are the ones the goldens pin).
pub fn build_with_backdrop(
    loader: &mut AssetLoader,
    campaign_index: u8,
    backdrop: Option<&str>,
    status: &str,
) -> R<Screen<()>> {
    let mut screen = Screen::new("Splash");
    let modded = backdrop.and_then(|mesh| Skin::load(loader, mesh).ok().map(|skin| (mesh, skin)));
    if let Some((_, skin)) = modded {
        screen.push(Widget::Stretched(Image {
            name: "Background".to_string(),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skin,
        }));
    } else if let Some(mesh) = background_mesh(campaign_index) {
        screen.push(Widget::Image(Image {
            name: "Background".to_string(),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skin: Skin::load(loader, mesh)?,
        }));
    }
    screen.push(Widget::Label(Label {
        name: "lbSplash".to_string(),
        rect: Rect::new(
            STATUS_POS.0,
            STATUS_POS.1 - STATUS_BASELINE_UP,
            CANVAS_WIDTH - 308,
            16,
        ),
        text: status.to_string(),
        font: STATUS_FONT,
        align: Align::Left,
        colour: [0, 0, 0],
    }));
    Ok(screen)
}

// ----- The between-maps progress bar (CAMPAIGN-01-06) -----------------------------------------
//
// The pre-load menu `CUiMenuPreLoad` is the pre-game screen (its `+0xFC` modes 1..4 pick the
// start path; `0x00A06620`), not a per-map briefing: the install's text table has no map-name or
// briefing text (checked; table 2052's `StringID` is not the map name). Between two maps the
// world stays on screen and only a thin bar with the destination's small name is drawn over it
// (the owner's finding: no loading box in the centre, no dimming of the world). The bar's
// rectangle and the name's position are ours; the bar's picture is the install's
// `ui_oth_progressbar` (150 x 30, a filled bar, not a frame).

/// The thin progress bar, just above the HUD's bottom panel (canvas pixels; ours).
pub const TRAVEL_BAR: Area = (392, 736, 240, 8);
/// The destination's name, small and centred above the bar (ours).
pub const TRAVEL_NAME: (i32, i32) = (CANVAS_WIDTH as i32 / 2, 720);

/// The between-maps overlay's art: the install's progress-bar picture.
#[derive(Clone, Debug, Default)]
pub struct TravelBarArt {
    pub bar: Option<Skin>,
}

impl TravelBarArt {
    pub fn load(loader: &mut AssetLoader) -> TravelBarArt {
        TravelBarArt {
            bar: Skin::load(loader, "ui_oth_progressbar").ok(),
        }
    }
}

/// Draw the between-maps overlay over the frozen world: a one-line destination name in the small
/// face and a thin bar with `progress` percent filled. No background, no dimming, no box.
pub fn draw_travel_bar(
    paint: &mut crate::paint::Paint,
    art: &TravelBarArt,
    map_name: &str,
    progress: u32,
) {
    use crate::paint::TextAlign;
    // Small name with a black shadow so it stays readable over any terrain.
    paint.text(
        6,
        TRAVEL_NAME.0 + 1,
        TRAVEL_NAME.1 + 1,
        map_name,
        [0, 0, 0],
        TextAlign::Centre,
    );
    paint.text(
        6,
        TRAVEL_NAME.0,
        TRAVEL_NAME.1,
        map_name,
        [235, 225, 200],
        TextAlign::Centre,
    );
    // A one-pixel dark edge only; the bar itself is the filled picture at its progress width.
    paint.fill(
        (
            TRAVEL_BAR.0 - 1,
            TRAVEL_BAR.1 - 1,
            TRAVEL_BAR.2 + 2,
            TRAVEL_BAR.3 + 2,
        ),
        [0, 0, 0, 190],
    );
    if let Some(bar) = art.bar.as_ref() {
        let w = (TRAVEL_BAR.2 * progress.min(100) / 100).max(1);
        paint.skin_in(bar, (TRAVEL_BAR.0, TRAVEL_BAR.1, w, TRAVEL_BAR.3));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// An in-memory art source: a path to its bytes.
    struct Bytes(std::collections::HashMap<String, Vec<u8>>);

    impl crate::AssetSource for Bytes {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }

    /// A 2 x 2 quad covering the canvas, its material naming `mod_loading` at the block's name
    /// offset, plus that texture (a 24-bit TGA of the same size, pure red).
    fn mod_screen_source() -> Bytes {
        use sf_assets::{MeshTriangle, MeshVertex, MsbDocument, SubMesh};
        let vertex = |x: f32, z: f32, u: f32, v: f32| MeshVertex {
            position: [x, 0.0, z],
            normal: [0.0, 0.0, -1.0],
            weights: [0xff; 4],
            uv: [u, v],
            bone_indices: [0; 4],
        };
        let mut material = vec![0u8; sf_assets::MATERIAL_BLOCK_SIZE];
        let name = b"mod_loading";
        material[sf_assets::msb::MATERIAL_TEXTURE_NAME_OFFSET
            ..sf_assets::msb::MATERIAL_TEXTURE_NAME_OFFSET + name.len()]
            .copy_from_slice(name);
        let doc = MsbDocument {
            submeshes: vec![SubMesh {
                vertices: vec![
                    vertex(0.0, 0.0, 0.0, 1.0),
                    vertex(1024.0, 0.0, 1.0, 1.0),
                    vertex(1024.0, 768.0, 1.0, 0.0),
                    vertex(0.0, 768.0, 0.0, 0.0),
                ],
                triangles: vec![
                    MeshTriangle {
                        indices: [0, 1, 2],
                        control: 0,
                    },
                    MeshTriangle {
                        indices: [0, 2, 3],
                        control: 0,
                    },
                ],
                material_raw: material,
            }],
            bounding_box: ([0.0, 0.0, 0.0], [1024.0, 768.0, 0.0]),
        };
        // A 2 x 2, 24-bit, uncompressed TGA (bottom-up), every texel red.
        let mut tga = vec![0u8; 18];
        tga[2] = 2; // uncompressed true colour
        tga[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga[14..16].copy_from_slice(&2u16.to_le_bytes());
        tga[16] = 24;
        for _ in 0..4 {
            tga.extend_from_slice(&[0, 0, 255]); // B, G, R
        }
        let mut map = std::collections::HashMap::new();
        map.insert("mesh/mod_loading.msb".to_string(), doc.write());
        map.insert("texture/mod_loading.tga".to_string(), tga);
        Bytes(map)
    }

    #[test]
    fn the_picture_follows_the_campaign_index() {
        assert_eq!(background_mesh(0), Some("ui_mainmenu_bg_loading_sf1"));
        assert_eq!(
            background_mesh(2),
            Some("ui_mainmenu_bg_loading_sf1addon02")
        );
        assert_eq!(background_mesh(3), None);
    }

    #[test]
    fn the_first_status_is_the_platform_step() {
        assert_eq!(
            LoadStep::InitializingPlatform.text(),
            "Initializing Platform"
        );
    }

    #[test]
    fn the_travel_bar_sits_at_the_bottom_of_the_loading_screen_and_stays_small() {
        // A map change draws the original loading screen (no world, no HUD): the destination's name
        // and the thin bar sit at the bottom of that picture, above the status line, and the bar is
        // a modest strip. (The owner: keep the screen, move the text - no centred box.)
        assert!(TRAVEL_BAR.1 + TRAVEL_BAR.3 as i32 <= CANVAS_HEIGHT as i32);
        assert!(TRAVEL_BAR.3 <= 10);
        assert!(TRAVEL_BAR.2 <= 320);
        assert!(TRAVEL_NAME.1 < TRAVEL_BAR.1);
        assert!(
            TRAVEL_BAR.1 > crate::hud::BOTTOM_Y,
            "below the HUD line: the loading screen covers it"
        );
        assert_eq!(TRAVEL_NAME.0, CANVAS_WIDTH as i32 / 2);
    }

    /// DOC-05: the mod's mesh is the splash's backdrop and it is **drawn** - the screen renders
    /// the mesh's texture over the canvas, where the campaign picture would be.
    #[test]
    fn a_mods_loading_screen_is_drawn_in_place_of_the_campaign_picture() {
        let mut loader = AssetLoader::new(mod_screen_source());
        // The fixture itself is readable: a mesh that does not parse would silently fall back.
        loader
            .mesh("mod_loading.msb")
            .expect("the fixture mesh parses");
        let screen = build_with_backdrop(
            &mut loader,
            3, // no campaign picture: whatever shows is the mod's
            Some("mod_loading.msb"),
            LoadStep::InitializingPlatform.text(),
        )
        .expect("the screen builds");
        match screen.widgets().first() {
            Some(Widget::Stretched(image)) => assert_eq!(image.skin.name(), "mod_loading.msb"),
            other => panic!("the mod's mesh is the backdrop: {other:?}"),
        }
        let (surface, _) =
            crate::render_filling(&screen, &crate::FontSet::new(), 64, 48).expect("renders");
        // The middle of the screen is the mesh's red texture, not the black fill.
        assert_eq!(surface.pixel(32, 24), Some([255, 0, 0, 255]));
        assert_eq!(
            surface.pixel(2, 2),
            Some([255, 0, 0, 255]),
            "full screen, not a corner"
        );
    }

    /// A backdrop the art source does not hold is not an error: the slot's campaign picture is
    /// the fallback (SFSF's hook substitutes the name before the engine reads it; ours cannot, so
    /// a missing mesh keeps the picture).
    #[test]
    fn a_missing_mod_mesh_keeps_the_campaign_picture() {
        let mut loader = AssetLoader::new(mod_screen_source());
        let screen = build_with_backdrop(
            &mut loader,
            3,
            Some("not_there.msb"),
            LoadStep::AlmostThere.text(),
        )
        .expect("the screen builds");
        assert_eq!(
            screen.widgets().len(),
            1,
            "only the status label: no picture for slot 3 and no mod mesh"
        );
        let picture = build_with_backdrop(&mut loader, 0, None, "x");
        // Slot 0's picture is not in this test's source either, so the call is the honest check
        // that a missing picture is reported rather than swallowed.
        assert!(
            picture.is_err(),
            "the campaign picture is loaded: {picture:?}"
        );
    }
}
