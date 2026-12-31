// SPDX-License-Identifier: GPL-3.0-or-later
//! The first-run hint: while the editor does not know where SpellForce is installed, one line
//! under the title bar asks for the game folder, and the folder it is given is kept in the
//! editor's settings file so the question is asked once.
//!
//! The editor finds the game folder from, in order: the open map's own tree, the
//! `SPELLFORCE_INSTALL` environment variable, and the settings (`crate::ui::settings`).

use std::path::{Path, PathBuf};

/// Whether `folder` looks like a SpellForce install: it holds `data\GameData.cff`. Both layouts
/// count, the original tree (`pak/`) and the packed install the setup writes (`base.ofpak` and
/// the folder packs, no `pak/`); `data/` stays loose in both.
pub fn is_game_folder(folder: &Path) -> bool {
    folder.join("data").join("GameData.cff").is_file() && sf_install::is_install(folder)
}

/// The first-run line's own state: the text field and the last answer.
#[derive(Clone, Debug, Default)]
pub struct FirstRun {
    /// What the user typed.
    pub field: String,
    /// Why the last folder was refused, in words.
    pub problem: Option<String>,
}

impl FirstRun {
    /// Check the typed folder: the folder to keep, or the sentence that says what is wrong.
    pub fn check(&self) -> Result<PathBuf, String> {
        let typed = self.field.trim().trim_matches('"');
        if typed.is_empty() {
            return Err("Type the folder SpellForce is installed in.".to_string());
        }
        let folder = sf_install::install_in(Path::new(typed));
        if !folder.is_dir() {
            return Err("That folder does not exist.".to_string());
        }
        if !is_game_folder(&folder) {
            return Err(
                "That folder has no data\\GameData.cff: pick the folder SpellForce is installed in."
                    .to_string(),
            );
        }
        Ok(folder)
    }
}

/// Draw the one-line hint. Returns the folder the user chose this frame, once it checks out.
pub fn first_run_line(ui: &mut egui::Ui, state: &mut FirstRun) -> Option<PathBuf> {
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Choose your SpellForce folder to start")
                .strong()
                .color(crate::ui::style::EMBER_FORGE.warn),
        );
        let field = ui.add(
            crate::ui::widgets::line_edit(&mut state.field)
                .desired_width(380.0)
                .hint_text("e.g. C:\\Games\\SpellForce"),
        );
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let pressed = ui
            .button("Use this folder")
            .on_hover_text(
                "The folder that holds the game's data\\ folder and its pak\\ folder or \
                 base.ofpak; the editor remembers it",
            )
            .clicked();
        if pressed || enter {
            match state.check() {
                Ok(folder) => {
                    state.problem = None;
                    chosen = Some(folder);
                }
                Err(problem) => state.problem = Some(problem),
            }
        }
        if let Some(problem) = &state.problem {
            ui.colored_label(crate::ui::style::EMBER_FORGE.error, problem);
        }
    });
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("openforce-first-run-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_typed_folder_is_checked_in_words() {
        let mut state = FirstRun::default();
        assert!(state.check().is_err());
        state.field = "Z:\\no\\such\\folder".to_string();
        assert_eq!(
            state.check(),
            Err("That folder does not exist.".to_string())
        );
        let dir = temp("folder");
        std::fs::create_dir_all(&dir).expect("dir");
        state.field = dir.display().to_string();
        assert!(state.check().is_err_and(|e| e.contains("GameData.cff")));
        std::fs::create_dir_all(dir.join("data")).expect("data");
        std::fs::write(dir.join("data").join("GameData.cff"), b"x").expect("cff");
        // A data/ tree alone is not an installation: the marker (`pak/`, or a packed install's
        // `base.ofpak`) is part of "looks like SpellForce".
        assert!(state.check().is_err_and(|e| e.contains("GameData.cff")));
        std::fs::create_dir_all(dir.join("pak")).expect("pak");
        state.field = format!("\"{}\"", dir.display());
        assert_eq!(state.check(), Ok(dir.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_line_draws_and_chooses_nothing_without_a_click() {
        let ctx = egui::Context::default();
        let mut state = FirstRun::default();
        let mut chosen = Some(PathBuf::new());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            chosen = first_run_line(ui, &mut state);
        });
        output.textures_delta.clear();
        assert_eq!(chosen, None);
        assert!(!output.shapes.is_empty());
    }
}
