// SPDX-License-Identifier: GPL-3.0-or-later
//! The `normal_maps` setting (ours, `RENDER-01-R26-visnorm31-2`; owner decision 2026-12-06):
//! whether the renderer draws the **generated** tangent-space normal maps the HD tier carries
//! beside its colour textures (`<stem>_n.ktx2`), and how strongly. The key is `[Graphic]
//! NormalMaps`: 0 off (the SF1 look), 1 low (0.6), 2 medium (1.0), 3 high (1.5), **off** when the
//! file does not say; "on" picks medium. A map's art reads it as the scene is built, so a change
//! lands on the next map, as the engine's texture rows do.
//!
//! A scenario can force it (`set normalmaps off|low|medium|high`); the force wins over the file
//! and is applied at once, before any map's art is opened, like [`super::hdtextures`].

use sf_render::devtweak::NormalMaps;
use std::sync::Mutex;

/// The scenario's override (`set normalmaps …`): `None` reads the file.
static FORCED: Mutex<Option<NormalMaps>> = Mutex::new(None);

/// Force the setting for the scenario run (`None`: the settings file decides). Applied at once:
/// a scripted run without `set config` never reaches [`super::settings`]'s graphics pass, so the
/// scenario's word is the only place the renderer hears it (RENDER-01-R26-visnorm31-2).
pub fn force(mode: Option<NormalMaps>) {
    if let Ok(mut forced) = FORCED.lock() {
        *forced = mode;
    }
    if let Some(mode) = mode {
        sf_render::devtweak::set_normal_maps(mode);
    }
}

/// The setting's value in `g`, unless a scenario forced it.
pub(super) fn mode(g: &sf_ui::options_levels::Graphics) -> NormalMaps {
    if let Ok(forced) = FORCED.lock() {
        if let Some(mode) = *forced {
            return mode;
        }
    }
    g.normal_maps
}

/// Hand the row to the renderer (the scene build and every later material read it).
pub(super) fn apply(g: &sf_ui::options_levels::Graphics) {
    sf_render::devtweak::set_normal_maps(mode(g));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graphics(text: &str) -> sf_ui::options_levels::Graphics {
        sf_ui::options_levels::Graphics::of(&sf_ui::Settings::from_text(text))
    }

    #[test]
    fn off_by_default_and_the_file_names_a_level() {
        assert_eq!(graphics("").normal_maps, NormalMaps::Off);
        assert_eq!(
            graphics("Graphic.NormalMaps=1\n").normal_maps,
            NormalMaps::Low
        );
        assert_eq!(
            graphics("Graphic.NormalMaps=2\n").normal_maps,
            NormalMaps::Medium
        );
        assert_eq!(
            graphics("Graphic.NormalMaps=3\n").normal_maps,
            NormalMaps::High
        );
        assert_eq!(
            graphics("Graphic.NormalMaps=9\n").normal_maps,
            NormalMaps::Off
        );
        // Low 0.4 since relief56 (RENDER-01-R36-relief56-1).
        assert_eq!(NormalMaps::Low.strength(), 0.4);
        assert_eq!(NormalMaps::Medium.strength(), 1.0);
        assert_eq!(NormalMaps::High.strength(), 1.5);
        assert_eq!(NormalMaps::from_name("on"), Some(NormalMaps::Medium));
    }

    #[test]
    fn a_forced_run_wins_over_the_file() {
        // The force is process-wide, and a scenario run's pins (`scenario::apply`) force it too.
        let _settings = crate::test_locks::render_settings();
        force(Some(NormalMaps::High));
        assert_eq!(mode(&graphics("")), NormalMaps::High);
        force(None);
        // The force is gone; the file decides (this process's devtweak may keep the last mode).
        assert_eq!(mode(&graphics("")), NormalMaps::Off);
    }
}
