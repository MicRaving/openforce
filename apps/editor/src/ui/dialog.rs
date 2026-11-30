// SPDX-License-Identifier: GPL-3.0-or-later
//! Native file and folder dialogs, for every place the editor asks for a path.
//!
//! A path field stays a text field (a path can be pasted, and a scripted run types it), with a
//! **Browse...** button beside it that opens the system's own dialog on the folder the field
//! already names and writes the choice back. The dialog blocks the frame while it is open, as the
//! system's modal dialogs do; nothing calls it from a scripted run (only a click reaches it).

use std::path::{Path, PathBuf};

/// What a dialog picks.
#[derive(Clone, Copy, Debug)]
pub enum Pick {
    /// A folder (the game folder, a mod project).
    Folder,
    /// An existing file; the filters are `(name, extensions)`.
    File(&'static [(&'static str, &'static [&'static str])]),
    /// A file to write; the filters are `(name, extensions)`.
    Save(&'static [(&'static str, &'static [&'static str])]),
}

/// Map files (`.map`).
pub const MAPS: &[(&str, &[&str])] = &[("SpellForce maps", &["map"])];
/// Editor projects (`.sfedit`).
pub const PROJECTS: &[(&str, &[&str])] = &[("Editor projects", &["sfedit"])];
/// Saved games (`.sav`).
pub const SAVES: &[(&str, &[&str])] = &[("Saved games", &["sav"])];
/// Pictures.
pub const PICTURES: &[(&str, &[&str])] = &[("PNG pictures", &["png"])];
/// What the import manager reads.
pub const IMPORTS: &[(&str, &[&str])] = &[
    (
        "Pictures, sounds and models",
        &["png", "dds", "tga", "wav", "mp3", "aac", "glb"],
    ),
    ("All files", &["*"]),
];
/// A recorded cutscene line (the engine reads MP3 speech only).
pub const SPEECH: &[(&str, &[&str])] = &[("MP3 recordings", &["mp3"]), ("All files", &["*"])];
/// A mod package.
pub const PACKAGES: &[(&str, &[&str])] = &[("Mod packages", &["ofpak"])];

/// The folder a dialog opens in: the field's value when it names a folder, else the folder of
/// the file it names, else nothing (the system's last place).
pub fn start_dir(current: &str) -> Option<PathBuf> {
    let text = current.trim().trim_matches('"');
    if text.is_empty() {
        return None;
    }
    let path = Path::new(text);
    if path.is_dir() {
        return Some(path.to_path_buf());
    }
    path.parent()
        .filter(|parent| parent.is_dir())
        .map(Path::to_path_buf)
}

/// Open the system dialog for `pick` starting from the field's `current` text; the chosen path,
/// or `None` when the dialog was cancelled.
pub fn browse(pick: Pick, current: &str) -> Option<String> {
    let mut dialog = rfd::FileDialog::new();
    if let Some(dir) = start_dir(current) {
        dialog = dialog.set_directory(dir);
    }
    let filters = match pick {
        Pick::Folder => &[][..],
        Pick::File(filters) | Pick::Save(filters) => filters,
    };
    for (name, extensions) in filters {
        dialog = dialog.add_filter(*name, extensions);
    }
    let chosen = match pick {
        Pick::Folder => dialog.pick_folder(),
        Pick::File(_) => dialog.pick_file(),
        Pick::Save(_) => {
            // A save dialog proposes the file the field already names.
            if let Some(name) = Path::new(current.trim())
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
            {
                dialog = dialog.set_file_name(name);
            }
            dialog.save_file()
        }
    };
    chosen.map(|path| path.display().to_string())
}

/// A path field with a **Browse...** button: the text box (`width` points), then the button.
/// Returns whether the value changed through the dialog (typing is the caller's own `changed`).
pub fn path_row(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    pick: Pick,
) -> PathRow {
    let mut out = PathRow::default();
    ui.horizontal(|ui| {
        let response = ui.add(
            crate::ui::widgets::line_edit(value)
                .desired_width(width)
                .hint_text(hint),
        );
        out.edited = response.changed();
        out.submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let label = match pick {
            Pick::Folder => "Browse folder...",
            Pick::File(_) => "Browse...",
            Pick::Save(_) => "Choose file...",
        };
        if ui
            .button(label)
            .on_hover_text("Open the system's file dialog")
            .clicked()
        {
            if let Some(chosen) = browse(pick, value) {
                *value = chosen;
                out.picked = true;
            }
        }
    });
    out
}

/// What a [`path_row`] did this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct PathRow {
    /// The text was typed into.
    pub edited: bool,
    /// Enter was pressed in the box.
    pub submitted: bool,
    /// The dialog gave a path.
    pub picked: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_opens_where_the_field_already_points() {
        let dir = std::env::temp_dir();
        let text = dir.display().to_string();
        assert_eq!(start_dir(&text), Some(dir.clone()));
        // A file that does not exist yet opens its folder.
        let file = dir.join("not-yet-there.sav");
        assert_eq!(start_dir(&file.display().to_string()), Some(dir));
        // A quoted path (copied from Explorer) works, an empty or hopeless one has no start.
        assert!(start_dir(&format!("\"{text}\"")).is_some());
        assert_eq!(start_dir(""), None);
        assert_eq!(start_dir("Z:\\no\\such\\place\\file.map"), None);
    }
}
