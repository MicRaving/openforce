// SPDX-License-Identifier: GPL-3.0-or-later
//! The `hd_textures` setting (options page Video, row "HD textures"; ASSETS-02-CURATED): whether
//! the art prefers the upscaled textures of the game folder's `textures_hd` over the converted
//! and the original ones. The key is `[Graphic] HdTextures`, on by default; with no HD folder the
//! art behaves as if it were off. The art reads it when a map's art is opened.

/// The scenario's override (`set hdtextures on|off`): `None` reads the file. Set once at start,
/// before any map's art is opened.
static FORCED: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Force the setting for the scenario run (`None`: the settings file decides).
pub fn force(on: Option<bool>) {
    if let Ok(mut forced) = FORCED.lock() {
        *forced = on;
    }
}

/// The setting's value in `settings` (on when the file does not say), unless a scenario forced it.
pub(crate) fn enabled(settings: &sf_ui::Settings) -> bool {
    if let Ok(forced) = FORCED.lock() {
        if let Some(on) = *forced {
            return on;
        }
    }
    sf_ui::options_levels::Graphics::of(settings).hd_textures
}

/// Hand the setting to freshly opened art.
pub(super) fn apply(art: &sf_render::Art, settings: &sf_ui::Settings) {
    art.set_hd_textures(enabled(settings));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_by_default_and_off_when_the_file_says_so() {
        assert!(enabled(&sf_ui::Settings::from_text("")));
        assert!(enabled(&sf_ui::Settings::from_text(
            "Graphic.HdTextures=1\n"
        )));
        assert!(!enabled(&sf_ui::Settings::from_text(
            "Graphic.HdTextures=0\n"
        )));
    }
}
