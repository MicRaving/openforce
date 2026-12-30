// SPDX-License-Identifier: GPL-3.0-or-later
//! The script-step entry points of the package panel (M-E9): `check:` and `export:` run these with
//! a folder and no window, so a scripted run can check and pack a mod the way the panel does.
//!
//! The folder is the mod folder. Its project file is the one `.sfedit` file at its top; a path that
//! names a project file is taken as it is. A folder with two project files is refused, so the
//! script never guesses which mod to pack.

use std::path::{Path, PathBuf};

use super::export::export;
use super::validate::{validate, Report, Severity};

/// What a check run from a script found: the project it checked and the findings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckReport {
    /// The project file that was checked, or `None` when the folder names none.
    pub project_file: Option<PathBuf>,
    /// The findings. A folder without a project file is one error on the subject `project`.
    pub report: Report,
}

impl CheckReport {
    /// How many findings have this severity.
    pub fn count(&self, severity: Severity) -> usize {
        self.report.count(severity)
    }

    /// One line for a status message: the counts of errors, warnings and notes.
    pub fn summary(&self) -> String {
        format!(
            "check: {} error{}, {} warning{}, {} note{}",
            self.count(Severity::Error),
            crate::ui::widgets::plural_suffix(self.count(Severity::Error)),
            self.count(Severity::Warning),
            crate::ui::widgets::plural_suffix(self.count(Severity::Warning)),
            self.count(Severity::Info),
            crate::ui::widgets::plural_suffix(self.count(Severity::Info))
        )
    }
}

/// Whether a path names a project file by its extension.
fn is_project_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some("sfedit")
}

/// The project file a mod folder holds: `dir` itself when it names one, else the single `.sfedit`
/// file at the top of the folder.
pub fn find_project(dir: &Path) -> Result<PathBuf, String> {
    if dir.is_file() {
        return if is_project_file(dir) {
            Ok(dir.to_path_buf())
        } else {
            Err(format!("{} is not a .sfedit project file", dir.display()))
        };
    }
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    let mut found: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot list {}: {e}", dir.display()))?
            .path();
        if path.is_file() && is_project_file(&path) {
            found.push(path);
        }
    }
    found.sort();
    match found.len() {
        0 => Err(format!("{} holds no .sfedit project file", dir.display())),
        1 => found
            .pop()
            .ok_or_else(|| format!("{} holds no .sfedit project file", dir.display())),
        n => Err(format!(
            "{} holds {n} .sfedit project files; name the one to use",
            dir.display()
        )),
    }
}

/// Check the mod in `dir` the way the panel's Check button does. `install`, when given, is the
/// game's install: its mount root (see [`sf_mod::mods_root`]) is read for the conflict check.
/// Nothing is written.
pub fn check_project(dir: &Path, install: Option<&Path>) -> CheckReport {
    let project_file = match find_project(dir) {
        Ok(path) => path,
        Err(message) => {
            let mut report = Report::default();
            report.push(Severity::Error, "project", message);
            return CheckReport {
                project_file: None,
                report,
            };
        }
    };
    let mods_root = install.map(sf_mod::mods_root);
    let report = validate(&project_file, mods_root.as_deref());
    CheckReport {
        project_file: Some(project_file),
        report,
    }
}

/// Export the mod in `dir` as an `.ofpak` into `out_dir` and return the package's path. The check
/// runs first, and an error stops the export. Only `out_dir` is written; the mod folder is read.
pub fn export_project(dir: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let project_file = find_project(dir)?;
    export(&project_file, out_dir, None).map(|done| done.path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::project::Project;

    /// A fresh folder under the temp dir, named for the test.
    fn fresh(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("pkg-steps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        root
    }

    /// A mod folder with a project file named `<id>.sfedit`, its manifest and one overlay.
    fn mod_folder(name: &str, id: &str) -> PathBuf {
        let root = fresh(name);
        let project = Project {
            mod_id: id.to_string(),
            version: "1.0.0".to_string(),
            ..Project::new()
        };
        std::fs::write(
            root.join(format!("{id}.sfedit")),
            project.to_json().expect("json"),
        )
        .expect("write");
        std::fs::write(
            root.join("sfmod.json"),
            format!(r#"{{"id":"{id}","version":"1.0.0"}}"#),
        )
        .expect("write");
        std::fs::create_dir_all(root.join("data")).expect("dir");
        std::fs::write(
            root.join("data").join("2026.json"),
            r#"{"chunk":2026,"row_sets":[{"key":1,"rows":[{"fields":{"Count":0,"SpellID":3553}}]}]}"#,
        )
        .expect("write");
        root
    }

    /// The sorted names of the entries directly under `dir` (recursively, relative paths).
    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = super::super::export::walk_all(dir)
            .expect("walk")
            .files
            .into_iter()
            .map(|f| f.rel)
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_folder_without_a_project_file_is_one_error() {
        let root = fresh("none");
        let checked = check_project(&root, None);
        assert!(checked.project_file.is_none());
        assert!(checked.report.blocks_export());
        assert_eq!(checked.count(Severity::Error), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_project_files_are_refused_and_a_named_file_is_taken() {
        let root = mod_folder("two", "demo");
        std::fs::write(root.join("other.sfedit"), "{}").expect("write");
        let err = find_project(&root).expect_err("two project files");
        assert!(err.contains("2 .sfedit"), "{err}");
        let named = find_project(&root.join("demo.sfedit")).expect("a named project file");
        assert!(named.ends_with("demo.sfedit"));
        assert!(find_project(&root.join("data").join("2026.json")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_clean_mod_checks_clean_and_the_summary_counts_findings() {
        let root = mod_folder("clean", "demo");
        let checked = check_project(&root, None);
        assert!(checked.project_file.is_some());
        assert!(
            !checked.report.blocks_export(),
            "{:?}",
            checked.report.findings
        );
        assert_eq!(
            checked.summary(),
            format!(
                "check: 0 errors, {} warning{}, {} note{}",
                checked.count(Severity::Warning),
                crate::ui::widgets::plural_suffix(checked.count(Severity::Warning)),
                checked.count(Severity::Info),
                crate::ui::widgets::plural_suffix(checked.count(Severity::Info))
            )
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_install_without_a_load_list_adds_no_error() {
        let root = mod_folder("install", "demo");
        let install = fresh("install-root");
        let checked = check_project(&root, Some(&install));
        assert!(
            !checked.report.blocks_export(),
            "{:?}",
            checked.report.findings
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&install);
    }

    #[test]
    fn export_project_writes_only_under_the_out_dir() {
        let root = mod_folder("export", "demo");
        let out = fresh("export-out");
        let before = listing(&root);
        let package = export_project(&root, &out).expect("export");
        assert!(package.starts_with(&out), "{}", package.display());
        assert!(package.ends_with("demo-1.0.0.ofpak"));
        assert_eq!(listing(&root), before, "the mod folder is only read");
        let opened = sf_mod::package::open(&package).expect("open");
        assert_eq!(opened.index.files.len(), 2, "the manifest and the overlay");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&out);
    }

    #[test]
    fn export_project_refuses_a_folder_with_an_error() {
        let root = mod_folder("refuse", "demo");
        std::fs::write(
            root.join("sfmod.json"),
            r#"{"id":"other","version":"1.0.0"}"#,
        )
        .expect("write");
        let out = root.join("out-not-created");
        let err = export_project(&root, &out).expect_err("a foreign manifest id blocks");
        assert!(err.contains("export refused"), "{err}");
        assert!(!out.exists(), "a refused export writes nothing");
        let _ = std::fs::remove_dir_all(&root);
    }
}
