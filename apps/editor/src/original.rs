// SPDX-License-Identifier: GPL-3.0-or-later
//! "Export for the original SpellForce": the window over `sf_mod::original` and the "Works in
//! the original?" check's adapter into the Problems service (`docs/MODDING-COMPAT.md` 2).
//!
//! The window picks the parts and the folder and shows the report. All rules (what goes where,
//! which folders are refused, what the original does not run) are `sf_mod`'s.

use std::path::{Path, PathBuf};

use egui::RichText;
use sf_mod::original::{export, Level, Note, Outcome, Parts, Request};

use crate::ui::problems::{Jump, Problem, Severity, Source};
use crate::ui::style::EMBER_FORGE;

/// The window's state.
#[derive(Default)]
pub struct OriginalState {
    pub open: bool,
    /// The export folder as typed.
    pub out_text: String,
    pub parts: Parts,
    /// The last export: its outcome, or why it did not run.
    pub last: Option<Result<Outcome, String>>,
}

/// What the window asked the shell to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Response {
    /// The "Works in the original?" switch was set to this.
    pub check: Option<bool>,
}

/// The mod the window exports: the saved project's folder.
pub struct Project<'a> {
    pub mod_dir: Option<&'a Path>,
    /// Whether the editor holds changes the files do not have yet.
    pub unsaved: bool,
    pub install: Option<&'a Path>,
}

fn level_colour(level: Level) -> egui::Color32 {
    match level {
        Level::Error => EMBER_FORGE.error,
        Level::Warning => EMBER_FORGE.warn,
        Level::Info => EMBER_FORGE.blue,
    }
}

impl OriginalState {
    /// Export with the window's choices; the outcome (or the refusal) is kept for the report.
    pub fn run(&mut self, mod_dir: Option<&Path>, install: Option<&Path>) {
        let result = match mod_dir {
            None => Err("save the project first: the export reads its files".to_string()),
            Some(mod_dir) => export(&Request {
                mod_dir: mod_dir.to_path_buf(),
                out: PathBuf::from(self.out_text.trim()),
                install: install.map(Path::to_path_buf),
                parts: self.parts,
            }),
        };
        match &result {
            Ok(done) => {
                eprintln!("editor: original export: {}", done.summary());
                for collision in &done.collisions {
                    eprintln!("editor: collision {}: {}", collision.path, collision.why);
                }
                for note in &done.notes {
                    eprintln!("editor: {}", note.line());
                }
            }
            Err(e) => eprintln!("editor: original export refused: {e}"),
        }
        self.last = Some(result);
    }

    /// One scripted step: `open`, `close`, `out=PATH`, `folder=0|1`, `convert=0|1`,
    /// `gamedata=0|1`, `stub=0|1`. (`run` and `check=on|off` are the shell's.)
    pub fn apply_step(&mut self, step: &str) -> Result<(), String> {
        let (verb, value) = step.split_once('=').unwrap_or((step, ""));
        let flag = || match value {
            "1" | "on" => Ok(true),
            "0" | "off" => Ok(false),
            other => Err(format!("{verb} takes 0 or 1, not '{other}'")),
        };
        match verb {
            "open" => self.open = true,
            "close" => self.open = false,
            "out" => self.out_text = value.to_string(),
            "folder" => self.parts.folder = flag()?,
            "convert" => self.parts.convert = flag()?,
            "gamedata" => self.parts.gamedata = flag()?,
            "stub" => self.parts.stub = flag()?,
            other => return Err(format!("no step '{other}'")),
        }
        Ok(())
    }

    /// Draw the window when it is open. `check_on` is the switch's state.
    pub fn window(
        &mut self,
        ctx: &egui::Context,
        project: &Project<'_>,
        check_on: bool,
    ) -> Response {
        let mut response = Response::default();
        if !self.open {
            return response;
        }
        let mut open = true;
        egui::Window::new("Export for the original SpellForce")
            .open(&mut open)
            .default_pos([180.0, 48.0])
            .resizable(true)
            .default_size([760.0, 600.0])
            .show(ctx, |ui| {
                self.contents(ui, project, check_on, &mut response);
            });
        self.open = open;
        response
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project<'_>,
        check_on: bool,
        response: &mut Response,
    ) {
        ui.label(
            "Writes the saved mod the way the original SpellForce 1.66 reads it, into a folder \
             you choose. Copy the files into your game folder yourself, after a backup.",
        );
        match project.mod_dir {
            Some(dir) => ui.label(RichText::new(dir.display().to_string()).monospace().weak()),
            None => ui.colored_label(EMBER_FORGE.warn, "Save the project first."),
        };
        if project.unsaved {
            ui.colored_label(
                EMBER_FORGE.warn,
                "There are unsaved changes: the export reads the saved files. Save first.",
            );
        }
        ui.horizontal(|ui| {
            ui.label("Export folder:");
            crate::ui::dialog::path_row(
                ui,
                &mut self.out_text,
                "an empty folder outside the game and the mod",
                440.0,
                crate::ui::dialog::Pick::Folder,
            );
        });
        ui.add_space(4.0);
        ui.checkbox(
            &mut self.parts.folder,
            "Game files in the original's folders (maps, scripts, textures, models, sounds, \
             campaign list)",
        );
        ui.indent("original-convert", |ui| {
            ui.add_enabled(
                self.parts.folder,
                egui::Checkbox::new(
                    &mut self.parts.convert,
                    "Write KTX2 pictures as DDS and other sounds as WAV",
                ),
            );
        });
        ui.checkbox(
            &mut self.parts.gamedata,
            "data\\GameData.cff with the mod's data edits",
        );
        if self.parts.gamedata {
            ui.indent("original-share", |ui| {
                ui.colored_label(EMBER_FORGE.warn, sf_mod::original::gamedata::SHARE_WARNING);
            });
        }
        ui.checkbox(
            &mut self.parts.stub,
            "SFSF plugin stub in C++ (spell job registrations, custom buildings); not compiled",
        );
        ui.add_space(4.0);
        let mut check = check_on;
        if ui
            .checkbox(
                &mut check,
                "Works in the original?  (adds these rules to Check mod)",
            )
            .on_hover_text(
                "Each finding names its row of docs/MODDING-COMPAT.md and appears in Problems",
            )
            .changed()
        {
            response.check = Some(check);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let ready =
                project.mod_dir.is_some() && !self.out_text.trim().is_empty() && self.parts.any();
            if ui
                .add_enabled(ready, egui::Button::new("Export"))
                .on_disabled_hover_text("save the project, choose a folder and at least one part")
                .clicked()
            {
                self.run(project.mod_dir, project.install);
            }
            ui.label(
                RichText::new("Colliding paths refuse the whole export; nothing is written then.")
                    .small()
                    .color(EMBER_FORGE.mute),
            );
        });
        if let Some(last) = &self.last {
            ui.separator();
            report(ui, last);
        }
    }
}

fn report(ui: &mut egui::Ui, last: &Result<Outcome, String>) {
    let done = match last {
        Err(e) => {
            ui.colored_label(EMBER_FORGE.error, format!("Nothing exported: {e}"));
            return;
        }
        Ok(done) => done,
    };
    let colour = if done.refused() {
        EMBER_FORGE.error
    } else {
        EMBER_FORGE.ok
    };
    ui.colored_label(colour, done.summary());
    if let Some(report) = &done.report {
        ui.label(
            RichText::new(format!("Report: {}", report.display()))
                .monospace()
                .small(),
        );
    }
    egui::ScrollArea::vertical()
        .id_salt("original-report")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for collision in &done.collisions {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(EMBER_FORGE.error, "collision");
                    ui.label(RichText::new(&collision.path).monospace());
                    ui.label(&collision.why);
                });
            }
            if !done.written.is_empty() {
                egui::CollapsingHeader::new(format!("Files written ({})", done.written.len()))
                    .id_salt("original-files")
                    .default_open(done.written.len() <= 8)
                    .show(ui, |ui| {
                        for rel in &done.written {
                            ui.label(RichText::new(rel).monospace().small());
                        }
                    });
            }
            for note in &done.notes {
                note_row(ui, note);
            }
        });
}

fn note_row(ui: &mut egui::Ui, note: &Note) {
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(level_colour(note.level), note.level.label());
        if !note.row.is_empty() {
            ui.label(RichText::new(note.row).monospace().strong());
        }
        ui.label(RichText::new(&note.subject).monospace());
        ui.label(&note.message);
    });
}

/// The check's findings as Problems rows: the row id leads the message, and a script or map gets
/// a **Go**.
pub fn problems(notes: &[Note], mod_dir: &Path) -> Vec<Problem> {
    notes
        .iter()
        .map(|note| {
            let severity = match note.level {
                Level::Error => Severity::Error,
                Level::Warning => Severity::Warning,
                Level::Info => Severity::Info,
            };
            let message = if note.row.is_empty() {
                note.message.clone()
            } else {
                format!("[{}] {}", note.row, note.message)
            };
            let mut row = Problem::new(severity, Source::Original, note.subject.clone(), message);
            let path = Path::new(&note.subject);
            match path.extension().and_then(|e| e.to_str()) {
                Some("lua") => {
                    row = row.going_to(Jump::Line {
                        path: mod_dir.join(path),
                        line: 1,
                    });
                }
                Some("map") => row = row.going_to(Jump::MapFile(mod_dir.join(path))),
                _ => {}
            }
            row
        })
        .collect()
}

/// Run the check over a mod folder. `base` is the player's database; without it the id rules say
/// they did not run.
pub fn check(
    mod_dir: &Path,
    install: Option<&Path>,
    base: Option<&sf_data::Database>,
) -> Result<Vec<Note>, String> {
    let maps = install.map(sf_mod::original::folder::MapIndex::of_install);
    sf_mod::original::check::check(
        mod_dir,
        &sf_mod::original::check::Context {
            base,
            maps: maps.as_ref(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(state: &mut OriginalState, project: &Project<'_>) -> Response {
        let ctx = egui::Context::default();
        let mut answer = Response::default();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                answer = state.window(ui.ctx(), project, true);
            });
            output.textures_delta.clear();
        }
        answer
    }

    #[test]
    fn the_window_draws_closed_open_and_with_a_report_without_a_click() {
        let mut state = OriginalState::default();
        let project = Project {
            mod_dir: None,
            unsaved: true,
            install: None,
        };
        assert_eq!(frame(&mut state, &project), Response::default());
        state.apply_step("open").unwrap();
        state.apply_step("gamedata=1").unwrap();
        state.apply_step("stub=1").unwrap();
        assert_eq!(frame(&mut state, &project), Response::default());
        state.run(None, None);
        assert!(matches!(&state.last, Some(Err(why)) if why.contains("save the project")));
        assert_eq!(frame(&mut state, &project), Response::default());
        assert!(state.open);
        assert!(state.apply_step("folder=maybe").is_err());
        assert!(state.apply_step("fly").is_err());
    }

    #[test]
    fn the_defaults_export_the_files_and_not_the_games_data() {
        let state = OriginalState::default();
        assert!(state.parts.folder && state.parts.convert);
        assert!(!state.parts.gamedata && !state.parts.stub);
    }

    #[test]
    fn a_finding_becomes_a_problem_with_its_row_and_a_place_to_go() {
        let notes = vec![
            Note::new(Level::Error, "S4", "script/a.lua", "uses SFSF"),
            Note::new(Level::Warning, "M2", "maps/x_edited.map", "renamed"),
            Note::new(Level::Info, "", "data", "not run"),
        ];
        let rows = problems(&notes, Path::new("mod"));
        assert_eq!(rows[0].source, Source::Original);
        assert_eq!(rows[0].message, "[S4] uses SFSF");
        assert!(matches!(rows[0].jump, Some(Jump::Line { line: 1, .. })));
        assert!(matches!(rows[1].jump, Some(Jump::MapFile(_))));
        assert_eq!(rows[2].message, "not run");
        assert!(rows[2].jump.is_none());
    }
}
