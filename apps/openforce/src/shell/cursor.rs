// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's cursor on the menu screens (`UI-01-301`).
//!
//! The engine's cursor manager sets `ui_cursor_pointer_enabled` when it has loaded the hotspot
//! table (0x0093B0F0), and a menu screen only changes it while something is dragged over it
//! (0x0090E6B0: the enabled picture over a target that takes the drop, the disabled one over one
//! that refuses it; 0x0090B180 and 0x0090E700 put the enabled one back). So every menu screen
//! shows that picture. The in-game HUD and its menu keep the game's own cursor
//! ([`super::play`]'s context cursor).

use super::*;
use sf_render::gpu::Frame;
use sf_render::CursorImage;

/// Whether the phase draws a menu screen whose cursor is the shell's: every menu, the save and
/// load window and the credits movie (the intro and the extro are cutscenes, and the loading
/// screen takes no input).
pub(super) fn shows_menu_cursor(phase: Phase, video: VideoNext) -> bool {
    match phase {
        Phase::MainMenu
        | Phase::PreGame
        | Phase::CharCreate
        | Phase::FreeGame
        | Phase::Options
        | Phase::SaveLoad
        | Phase::Statistics
        | Phase::Mods => true,
        Phase::Video => video == VideoNext::Menu,
        Phase::Boot | Phase::Loading | Phase::InGame | Phase::Quit => false,
    }
}

/// Lay `image` with its top-left corner at `(left, top)` over `frame`: straight alpha over an
/// opaque picture or a premultiplied layer (the same arithmetic for both).
fn blit(frame: &mut Frame, image: &CursorImage, left: i64, top: i64) {
    for row in 0..i64::from(image.height) {
        for col in 0..i64::from(image.width) {
            let (x, y) = (left + col, top + row);
            if x < 0 || y < 0 || x >= i64::from(frame.width) || y >= i64::from(frame.height) {
                continue;
            }
            let at = ((row * i64::from(image.width) + col) * 4) as usize;
            let Some(&[r, g, b, a]) = image.rgba.get(at..at + 4) else {
                continue;
            };
            let to = ((y * i64::from(frame.width) + x) * 4) as usize;
            let Some(out) = frame.rgba8.get_mut(to..to + 4) else {
                continue;
            };
            let a = u32::from(a);
            let mix = |s: u8, d: u8| ((u32::from(s) * a + u32::from(d) * (255 - a)) / 255) as u8;
            for (d, s) in out.iter_mut().zip([r, g, b]) {
                *d = mix(s, *d);
            }
            if let Some(d) = out.get_mut(3) {
                *d = (a + u32::from(*d) * (255 - a) / 255).min(255) as u8;
            }
        }
    }
}

/// A screen picture with the cursor composed into it, kept while neither changes: a new picture
/// each frame would be copied and uploaded each frame (33 MB at 4K). The base is held weakly, so
/// the screen's own repaint of its kept picture never has to copy it for us.
#[derive(Default)]
pub(super) struct Composed {
    base: std::sync::Weak<Frame>,
    at: (i64, i64),
    out: Option<std::sync::Arc<Frame>>,
}

impl Composed {
    fn of(
        &mut self,
        base: &std::sync::Arc<Frame>,
        image: &CursorImage,
        at: (i64, i64),
    ) -> std::sync::Arc<Frame> {
        let same = self.at == at && self.base.ptr_eq(&std::sync::Arc::downgrade(base));
        if let Some(out) = self.out.as_ref().filter(|_| same) {
            return std::sync::Arc::clone(out);
        }
        let mut picture = (**base).clone();
        blit(&mut picture, image, at.0, at.1);
        let out = std::sync::Arc::new(picture);
        self.base = std::sync::Arc::downgrade(base);
        self.at = at;
        self.out = Some(std::sync::Arc::clone(&out));
        out
    }
}

/// Compose the cursor with its hotspot at `at` into the frame's topmost picture: the layer over
/// the screen's image when there is one, else the image (and the live rectangle drawn over it).
/// The shared pictures are copied, never drawn into.
pub(super) fn compose(
    frame: &mut LiveFrame,
    image: &CursorImage,
    at: (f32, f32),
    kept: &mut Composed,
) {
    let left = at.0.round() as i64 - i64::from(image.hotspot.0);
    let top = at.1.round() as i64 - i64::from(image.hotspot.1);
    if let Some(layer) = frame.marks.take() {
        let out = kept.of(&layer.frame, image, (left, top));
        frame.marks = Some(sf_render::MarksLayer::covering_shared(out));
        return;
    }
    if let Some(overlay) = frame.overlay.as_ref() {
        frame.overlay = Some(kept.of(overlay, image, (left, top)));
        if let Some(patch) = frame.image_patch.as_mut() {
            blit(
                &mut patch.frame,
                image,
                left - i64::from(patch.x),
                top - i64::from(patch.y),
            );
        }
    }
}

impl Shell {
    /// The picture of the menu screens' cursor, loaded once from the install.
    fn menu_cursor_image(&mut self) -> Option<std::sync::Arc<CursorImage>> {
        if self.menu_cursor_art.is_none() {
            let mut loader = ui_loader(&self.options.install, self.options.corpus.as_deref());
            let art = sf_ui::CursorArt::load(&mut loader);
            self.menu_cursor_art = Some(art.image(sf_ui::GameCursor::Enabled));
        }
        self.menu_cursor_art.clone().flatten()
    }

    /// Whether the menu screen up now has the game's cursor to show, for the scenario probe
    /// `menu.cursor`.
    pub(crate) fn menu_cursor_shown(&self) -> bool {
        self.menu_cursor_on
    }

    /// Give a menu screen's frame the game's cursor: the window's own pointer shows it, or the
    /// frame carries it (a scenario run, whose captures hold no system pointer).
    pub(super) fn add_menu_cursor(&mut self, frame: &mut LiveFrame) {
        self.menu_cursor_on = false;
        if !shows_menu_cursor(self.phase, self.video_next) {
            return;
        }
        let Some(image) = self.menu_cursor_image() else {
            return;
        };
        self.menu_cursor_on = true;
        frame.target_cursor = false;
        if sf_render::hardware_cursor() {
            frame.cursor = Some(image);
            return;
        }
        // No pointer yet: nothing to draw it at.
        if self.cursor == (0.0, 0.0) {
            return;
        }
        compose(frame, &image, self.cursor, &mut self.menu_cursor_composed);
        frame.cursor = Some(image);
        frame.target_cursor = true;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;

    fn image() -> CursorImage {
        CursorImage {
            key: 1,
            width: 2,
            height: 2,
            hotspot: (1, 1),
            rgba: std::sync::Arc::new([255u8, 0, 0, 255].repeat(4)),
        }
    }

    fn screen() -> std::sync::Arc<Frame> {
        std::sync::Arc::new(Frame {
            width: 8,
            height: 8,
            rgba8: [0u8, 0, 0, 255].repeat(64),
        })
    }

    fn red_at(f: &Frame, x: usize, y: usize) -> bool {
        f.rgba8.get((y * f.width as usize + x) * 4) == Some(&255)
    }

    /// UI-01-301: every menu screen, the save/load window and the credits take the
    /// cursor; the game, the loading screen and the cutscene movies do not.
    #[test]
    fn every_menu_screen_takes_the_menu_cursor() {
        use Phase::*;
        for phase in [
            MainMenu, PreGame, CharCreate, FreeGame, Options, SaveLoad, Statistics, Mods,
        ] {
            assert!(shows_menu_cursor(phase, VideoNext::Loading), "{phase:?}");
        }
        assert!(shows_menu_cursor(Video, VideoNext::Menu), "the credits");
        for (phase, next) in [
            (Video, VideoNext::Loading),
            (Video, VideoNext::ExtroEnd),
            (Loading, VideoNext::Loading),
            (InGame, VideoNext::Loading),
        ] {
            assert!(!shows_menu_cursor(phase, next), "{phase:?} {next:?}");
        }
    }

    /// The composed cursor sits at its hotspot on the layer over the screen when there is one,
    /// else on the screen's picture, and never draws into the shared picture.
    #[test]
    fn the_composed_cursor_goes_on_top_and_leaves_the_kept_picture() {
        let kept = screen();
        let mut frame = LiveFrame::image(std::sync::Arc::clone(&kept));
        let mut cache = Composed::default();
        compose(&mut frame, &image(), (4.0, 4.0), &mut cache);
        let first = frame.overlay.clone().expect("the screen");
        // The same screen under the same pointer is the same picture again (nothing to upload);
        // a moved pointer makes another.
        for (to, same) in [((4.0, 4.0), true), ((5.0, 4.0), false)] {
            let mut again = LiveFrame::image(std::sync::Arc::clone(&kept));
            compose(&mut again, &image(), to, &mut cache);
            let out = again.overlay.expect("the screen");
            assert_eq!(std::sync::Arc::ptr_eq(&first, &out), same, "{to:?}");
        }
        let drawn = frame.overlay.as_ref().map(std::sync::Arc::as_ref);
        assert!(drawn.is_some_and(|f| red_at(f, 3, 3) && red_at(f, 4, 4) && !red_at(f, 5, 5)));
        assert!(!red_at(&kept, 3, 3), "the kept picture is untouched");

        let mut frame = LiveFrame::image(screen());
        frame.marks = Some(sf_render::MarksLayer::covering(Frame {
            width: 8,
            height: 8,
            rgba8: vec![0; 256],
        }));
        compose(&mut frame, &image(), (4.0, 4.0), &mut Composed::default());
        assert!(frame.marks.is_some_and(|m| red_at(&m.frame, 3, 3)));
        assert!(frame.overlay.is_some_and(|f| !red_at(&f, 3, 3)));
    }
}
