// SPDX-License-Identifier: GPL-3.0-or-later
//! The `hd_models` setting (options page Enhancements, row "HD models (subdivided)"; ASSETS-03):
//! whether the refined meshes of the game folder's `models_hd` are drawn instead of the shipped
//! `.msb`. The key is `[Graphic] HDModels`, on by default (r46); with no `models_hd` folder the
//! renderer draws the shipped mesh and the game log says so (ASSETS-03-12 rule 4). The setting is
//! handed to `sf_render::hd_models` before any map builds its models.

use sf_render::Art;

/// The scenario's override (`set hdmodels on|off`): `None` reads the file. Set once at start,
/// before any map builds its models.
static FORCED: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Force the setting for the scenario run (`None`: the settings file decides).
pub fn force(on: Option<bool>) {
    if let Ok(mut forced) = FORCED.lock() {
        *forced = on;
    }
}

/// The setting's value in `settings` (on when the file does not say), unless a scenario forced
/// it.
pub(super) fn enabled(settings: &sf_ui::Settings) -> bool {
    if let Ok(forced) = FORCED.lock() {
        if let Some(on) = *forced {
            return on;
        }
    }
    sf_ui::options_levels::Graphics::of(settings).hd_models
}

/// Hand Model quality to the renderer's model loader: HD models on or off, and with them the
/// 4-segment figures of Extreme (ASSETS-03-18; High while they are not installed). Returns
/// whether HD models are on.
pub(super) fn switch(settings: &sf_ui::Settings) -> bool {
    let on = enabled(settings);
    sf_render::hd_models::set_hd_models(on);
    let extreme = sf_ui::options_levels::Graphics::of(settings).figure_segments == 4;
    sf_render::hd_models::set_extreme_figures(on && extreme);
    on
}

/// Hand the setting to the renderer's model loader, and say so when it cannot do anything: the
/// refined meshes live in the curated folder's `models_hd`, and the owner's folder has none
/// (ASSETS-03-12 rule 4). The game log then names the command that makes them, instead of the
/// switch silently drawing the shipped meshes.
pub(super) fn apply(art: &Art, settings: &sf_ui::Settings) {
    if !switch(settings) {
        return;
    }
    let folder = sf_render::hd_models::gamedata_dir();
    let folder_has = folder.as_ref().is_some_and(|d| {
        d.root().join("models_hd").is_dir() || d.folder_pack_path("models_hd").is_file()
    });
    // A lane's or a player's own conversion may stand beside the install's `mesh` folder.
    let beside_install = art.exists("models_hd/manifest.json");
    if !folder_has && !beside_install {
        eprintln!(
            "WARNING: HD models is on, but no models_hd folder was found ({}) - every model \
             draws its shipped mesh. Make them with: sfkit hdmesh --category building|nature|figure",
            folder
                .as_ref()
                .map(|d| d.root().join("models_hd").display().to_string())
                .unwrap_or_else(|| "no curated folder".to_string())
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_by_default_and_off_when_the_file_says_so() {
        assert!(enabled(&sf_ui::Settings::from_text("")));
        assert!(enabled(&sf_ui::Settings::from_text("Graphic.HDModels=1\n")));
        assert!(!enabled(&sf_ui::Settings::from_text(
            "Graphic.HDModels=0\n"
        )));
    }
}
