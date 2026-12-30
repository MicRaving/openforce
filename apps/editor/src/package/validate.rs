// SPDX-License-Identifier: GPL-3.0-or-later
//! The pre-export check: what a package would ship, and whether it would load (M-E9).
//!
//! # What is checked, and the severities
//!
//! * **Manifest** (`sfmod.json`): present, parses ([`sf_mod::ModManifest`]), its `id` is the
//!   project's, its version is the project's. A missing or foreign id is an **error**; a version
//!   that differs is a **warning**.
//! * **Content files** (the project's `content` list): each path stays inside the mod folder and
//!   exists (an **error** otherwise). A `map` is opened and linted with the terrain lint
//!   ([`crate::terrain::lint::lint_document`]): a map that does not parse, has no tile layer or
//!   no height field, or whose start point stands on a blocked cell is an **error**; a map with no
//!   start point, unreachable ground, a unit, building or portal on a blocked cell, or a height out
//!   of range is a **warning** (the game still loads it).
//! * **Text overlays** (`data/<chunk>.json`): each parses with [`sf_mod::TextOverlay::parse`]
//!   against its chunk's field map (an **error**); a file whose name is not a chunk id is a warning.
//! * **Imports** (`imports.json`): the manifest parses and every record validates; each file a
//!   record names (its target, sidecar and textures) exists (**error** when missing).
//! * **Scripts** (`script/**/*.lua`): each parses with the script editor's syntax check
//!   ([`crate::script::check::check`]); a syntax error is an **error**, a file that is not UTF-8 a
//!   warning.
//! * **Conflicts with other mods**, when a mods folder is given: the load list (`mods.json`) must
//!   load ([`sf_mod::LoadPlan`]; a problem is a warning, since the mod can still be exported), and
//!   every other enabled mod whose overlays write the same row as this one is listed per mod. A
//!   shared row is a **warning**: the later mod in the list wins, which is a decision for the author.
//! * **Licence** (`sfmod.json` `licence`, MODREPO-01-37): a missing licence is a **warning** (it
//!   blocks publishing, not exporting); a value that is not an SPDX expression is an **error**.
//! * **Originals check** (plan section 10.1, D8; [`super::publish::check_originals_dir`]): when an
//!   originals hash list is given (or found at `OPENFORCE_ORIGINALS_HASHES` /
//!   `originals.sha256` in the editor's config folder), a mod file byte-identical to an original
//!   game file, a converted output of an original, a whole-database `.cff`, or an edited derivative
//!   at an original's or converted path is an **error**.
//!
//! An **error** blocks export. A warning or info does not.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_mod::{ModFiles, ModManifest, ModVersion, TextOverlay, OVERLAY_DIR};

use super::export::{walk, walk_all};
use super::publish;
use crate::import::manifest::ImportManifest;
use crate::project::Project;
use crate::terrain::lint::{self, LintKind};
use crate::terrain::passability::PassabilityGrid;

/// The largest map source file the check opens, in bytes.
pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// The largest script the check reads, in bytes.
pub const MAX_SCRIPT_BYTES: u64 = 8 * 1024 * 1024;

/// How bad a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The package cannot be exported until this is fixed.
    Error,
    /// The package exports, and the author should look.
    Warning,
    /// A fact the author may want to know.
    Info,
}

impl Severity {
    /// The label the panel shows.
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

/// One finding: its severity, the file or mod it is about, and what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    /// A path relative to the mod folder, or a mod id, or `mods.json`.
    pub subject: String,
    pub message: String,
}

/// The findings of one check, in the order they were found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
}

impl Report {
    /// How many findings have this severity.
    pub fn count(&self, severity: Severity) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == severity)
            .count()
    }

    /// Whether any error stops the export.
    pub fn blocks_export(&self) -> bool {
        self.count(Severity::Error) > 0
    }

    /// Add a finding.
    pub fn push(
        &mut self,
        severity: Severity,
        subject: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.findings.push(Finding {
            severity,
            subject: subject.into(),
            message: message.into(),
        });
    }
}

/// Check the mod a project file describes. `mods_root` is the folder that holds `mods.json`
/// (the game's mount root), when the conflict check should run. The originals hash list is the
/// one configured for the editor's config folder (or `OPENFORCE_ORIGINALS_HASHES`); use
/// [`validate_with`] to name one explicitly.
pub fn validate(project_file: &Path, mods_root: Option<&Path>) -> Report {
    let originals = publish::discovered_originals();
    let converted = publish::discovered_converted();
    validate_with(
        project_file,
        mods_root,
        originals.as_deref(),
        converted.as_deref(),
    )
}

/// [`validate`] with the originals and converted-outputs hash lists named explicitly (either may
/// be `None`: no copyright check runs then).
pub fn validate_with(
    project_file: &Path,
    mods_root: Option<&Path>,
    originals: Option<&Path>,
    converted: Option<&Path>,
) -> Report {
    let mut report = Report::default();
    let project = match Project::load(project_file) {
        Ok(project) => project,
        Err(e) => {
            report.push(Severity::Error, "project", e.to_string());
            return report;
        }
    };
    let dir = project_dir(project_file);
    let id = project.mod_id.clone();

    if !sf_mod::is_plain_id(&id) {
        report.push(
            Severity::Error,
            "project",
            format!("mod id \"{id}\" is not a plain name"),
        );
    }
    for dep in &project.dependencies {
        if !sf_mod::is_plain_id(dep) {
            report.push(
                Severity::Error,
                "project",
                format!("dependency \"{dep}\" is not a plain id"),
            );
        }
    }

    check_manifest(&dir, &project, &mut report);
    check_content(&dir, &project, &mut report);

    let own = match overlays_in(&ModFiles::Folder(dir.clone())) {
        Ok(overlays) => overlays,
        Err(problems) => {
            for p in problems {
                report.push(Severity::Error, "data", p);
            }
            Vec::new()
        }
    };
    check_links(&dir, &mut report);
    check_imports(&dir, &mut report);
    check_scripts(&dir, &mut report);
    check_licence(&dir, &mut report);
    check_originals(&dir, originals, converted, &mut report);
    if let Some(root) = mods_root {
        check_conflicts(root, &id, &own, &mut report);
    }
    report
}

/// The licence check (MODREPO-01-37): a missing licence warns (it blocks publishing, not export);
/// a value that is not an SPDX expression is an error.
fn check_licence(dir: &Path, report: &mut Report) {
    let Ok(Some(manifest)) = ModManifest::load(dir) else {
        return;
    };
    let subject = sf_mod::MANIFEST_NAME;
    let licence = manifest.licence.trim();
    if licence.is_empty() {
        report.push(
            Severity::Warning,
            subject,
            "no licence set: add an SPDX licence (for example CC-BY-4.0) to publish to the mod repository",
        );
        return;
    }
    if let Some(why) = publish::licence_problem(licence) {
        report.push(Severity::Error, subject, why);
    }
}

/// The copyright guard (plan section 10.1): hashes only, never the files. A list that cannot be
/// read is a warning (the check did not run); every finding is an error that blocks the export.
fn check_originals(
    dir: &Path,
    originals: Option<&Path>,
    converted: Option<&Path>,
    report: &mut Report,
) {
    let Some(path) = originals else {
        return;
    };
    let list = match publish::load_hashlist(path) {
        Ok(list) => list,
        Err(e) => {
            report.push(
                Severity::Warning,
                "originals",
                format!("the originals check did not run: {e}"),
            );
            return;
        }
    };
    let converted_list = match converted {
        Some(path) => match publish::load_hashlist(path) {
            Ok(list) => Some(list),
            Err(e) => {
                report.push(
                    Severity::Warning,
                    "converted",
                    format!("the converted-outputs check did not run: {e}"),
                );
                None
            }
        },
        None => None,
    };
    match publish::check_originals_dir(dir, &list, converted_list.as_ref()) {
        Ok(findings) => {
            for finding in findings {
                report.push(Severity::Error, finding.path, finding.message);
            }
        }
        Err(e) => report.push(
            Severity::Warning,
            "originals",
            format!("the originals check did not finish: {e}"),
        ),
    }
}

/// The folder a project file sits in (`.` for a bare file name).
pub fn project_dir(project_file: &Path) -> PathBuf {
    match project_file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// A relative, `/`-or-`\`-separated path resolved inside `dir`. Refused: an absolute path, a
/// drive prefix, and any `..` or root component.
pub fn resolve_inside(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.trim().is_empty() {
        return Err("the path is empty".to_string());
    }
    // The same rule on every platform (a mod made on Linux must load on Windows): split on both
    // separators ourselves instead of the host's path parser, which reads `C:/x` and `a\..\b` as
    // plain names off Windows.
    let leaves = || Err(format!("\"{rel}\" leaves the mod folder"));
    if rel.starts_with(['/', '\\']) || rel.contains(':') {
        return leaves();
    }
    let mut out = dir.to_path_buf();
    for part in rel.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return leaves(),
            name => out.push(name),
        }
    }
    if out == dir {
        return Err(format!("\"{rel}\" names the mod folder itself"));
    }
    Ok(out)
}

fn check_manifest(dir: &Path, project: &Project, report: &mut Report) {
    let subject = sf_mod::MANIFEST_NAME;
    match ModManifest::load(dir) {
        Ok(None) => report.push(
            Severity::Error,
            subject,
            "the mod folder has no sfmod.json (saving the project writes one)",
        ),
        Err(e) => report.push(Severity::Error, subject, e),
        Ok(Some(manifest)) => {
            if manifest.id != project.mod_id {
                report.push(
                    Severity::Error,
                    subject,
                    format!(
                        "names mod \"{}\" but the project is \"{}\"",
                        manifest.id, project.mod_id
                    ),
                );
            }
            match ModVersion::parse(&project.version) {
                None => report.push(
                    Severity::Error,
                    "project",
                    format!("version \"{}\" is not dotted numeric", project.version),
                ),
                Some(v) if v != manifest.version => report.push(
                    Severity::Warning,
                    subject,
                    format!(
                        "version {} differs from the project's {}",
                        manifest.version, v
                    ),
                ),
                Some(_) => {}
            }
        }
    }
}

fn check_content(dir: &Path, project: &Project, report: &mut Report) {
    for item in &project.content {
        let path = match resolve_inside(dir, &item.path) {
            Ok(p) => p,
            Err(e) => {
                report.push(Severity::Error, &item.path, e);
                continue;
            }
        };
        if !path.is_file() {
            report.push(
                Severity::Error,
                &item.path,
                "the file is missing from the mod folder",
            );
            continue;
        }
        if item.kind == "map" {
            lint_map(&path, &item.path, report);
        }
    }
}

/// Open a map and run the terrain lint over it, mapping each issue to a severity.
fn lint_map(path: &Path, rel: &str, report: &mut Report) {
    let bytes = match read_bounded(path, MAX_SOURCE_BYTES) {
        Ok(b) => b,
        Err(e) => {
            report.push(Severity::Error, rel, e);
            return;
        }
    };
    let doc = match sf_map::MapDocument::parse(&bytes) {
        Ok(doc) => doc,
        Err(e) => {
            report.push(
                Severity::Error,
                rel,
                format!("does not parse as a map: {e}"),
            );
            return;
        }
    };
    let pass = match PassabilityGrid::analyse(&doc, None) {
        Ok(pass) => pass,
        Err(e) => {
            report.push(
                Severity::Error,
                rel,
                format!("passability cannot be computed: {e}"),
            );
            return;
        }
    };
    let Some(heights) = doc.height_field() else {
        report.push(
            Severity::Error,
            rel,
            "the height rows do not cover the map's side",
        );
        return;
    };
    let lint_report = lint::lint_document(&doc, &pass, &heights);
    // A shipped map is full of small islands no start point reaches (a map made from one of the
    // game's maps carries hundreds): one finding per map says how many, the Map tab's lint lists
    // them, so a real problem is not buried under a screenful of the same line.
    let islands: Vec<&lint::LintIssue> = lint_report
        .issues
        .iter()
        .filter(|issue| issue.kind == LintKind::UnreachableRegion)
        .collect();
    // The lint lists at most 200 of a kind and adds a line naming the rest.
    let unlisted = |issue: &&lint::LintIssue| {
        issue.kind == LintKind::Truncated && issue.message.contains("UnreachableRegion")
    };
    let more: usize = lint_report
        .issues
        .iter()
        .filter(unlisted)
        .filter_map(|issue| {
            issue
                .message
                .split_whitespace()
                .next()?
                .parse::<usize>()
                .ok()
        })
        .sum();
    if let Some(first) = islands.first() {
        report.push(
            Severity::Warning,
            rel,
            format!(
                "{} region{} of passable ground no start point reaches (the first at ({}, {})); \
                 the Map tab's lint lists them all",
                islands.len() + more,
                crate::ui::widgets::plural_suffix(islands.len() + more),
                first.cell.0,
                first.cell.1
            ),
        );
    }
    for issue in lint_report
        .issues
        .iter()
        .filter(|issue| issue.kind != LintKind::UnreachableRegion && !unlisted(issue))
    {
        let severity = match issue.kind {
            LintKind::StartBlocked => Severity::Error,
            _ => Severity::Warning,
        };
        report.push(
            severity,
            rel,
            format!("({}, {}) {}", issue.cell.0, issue.cell.1, issue.message),
        );
    }
}

/// The text overlays a mod carries, folder or package, read from `data/<chunk>.json`. A problem in
/// any file is returned as its message; the rest still load.
fn overlays_in(files: &ModFiles) -> Result<Vec<TextOverlay>, Vec<String>> {
    let names = files.list_dir(OVERLAY_DIR).map_err(|e| vec![e])?;
    let mut out = Vec::new();
    let mut problems = Vec::new();
    for name in names {
        let rel = format!("{OVERLAY_DIR}/{name}");
        let stem = name.strip_suffix(".json").unwrap_or(&name);
        let Ok(chunk) = stem.parse::<u16>() else {
            problems.push(format!("{rel}: the name is not a chunk id"));
            continue;
        };
        match files.read_limited(&rel, sf_mod::textoverlay::OVERLAY_MAX_BYTES) {
            Ok(Some(bytes)) => match TextOverlay::parse(chunk, &bytes) {
                Ok(overlay) => out.push(overlay),
                Err(e) => problems.push(format!("{rel}: {e}")),
            },
            Ok(None) => {}
            Err(e) => problems.push(e),
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}
/// A symbolic link in the mod folder is skipped by the export; the check says so for each one.
fn check_links(dir: &Path, report: &mut Report) {
    if let Ok(walked) = walk_all(dir) {
        for link in &walked.links {
            report.push(
                Severity::Warning,
                link.as_str(),
                "is a symbolic link or junction: the export skips it and does not pack it",
            );
        }
    }
}

fn check_imports(dir: &Path, report: &mut Report) {
    let manifest = match ImportManifest::load(dir) {
        Ok(m) => m,
        Err(e) => {
            if dir.join(crate::import::manifest::FILE_NAME).exists() {
                report.push(
                    Severity::Error,
                    crate::import::manifest::FILE_NAME,
                    e.to_string(),
                );
            }
            return;
        }
    };
    for record in &manifest.imports {
        if let Err(e) = record.validate() {
            report.push(Severity::Error, &record.target, e.to_string());
            continue;
        }
        let named = std::iter::once(&record.target)
            .chain(record.sidecar.iter())
            .chain(record.textures.iter());
        for rel in named {
            match resolve_inside(dir, rel) {
                Ok(path) if path.is_file() => {}
                Ok(_) => report.push(
                    Severity::Error,
                    rel,
                    format!(
                        "imports.json names this file for \"{}\", but it is missing",
                        record.source_name
                    ),
                ),
                Err(e) => report.push(Severity::Error, rel, e),
            }
        }
    }
}

fn check_scripts(dir: &Path, report: &mut Report) {
    let script_dir = dir.join("script");
    if !script_dir.is_dir() {
        return;
    }
    let Ok(files) = walk(dir) else {
        report.push(Severity::Error, "script", "cannot list the mod folder");
        return;
    };
    for file in files
        .iter()
        .filter(|f| f.rel.starts_with("script/") && f.rel.ends_with(".lua"))
    {
        let bytes = match read_bounded(&file.path, MAX_SCRIPT_BYTES) {
            Ok(b) => b,
            Err(e) => {
                report.push(Severity::Error, &file.rel, e);
                continue;
            }
        };
        let Ok(text) = String::from_utf8(bytes) else {
            report.push(
                Severity::Warning,
                &file.rel,
                "is not UTF-8; it was not syntax-checked",
            );
            continue;
        };
        for problem in crate::script::check::check(&file.rel, &text) {
            report.push(
                Severity::Error,
                &file.rel,
                format!("line {}: {}", problem.line, problem.message),
            );
        }
    }
}

/// The value each (chunk, row key, field) a set of overlays writes, rendered for comparison. A
/// row set stands under the field name `(row set)`, its rows as one value.
type Values = BTreeMap<(u16, u64, String), String>;

fn values_of(overlays: &[TextOverlay]) -> Values {
    let mut out = Values::new();
    for overlay in overlays {
        for row in &overlay.rows {
            for set in &row.fields {
                out.insert(
                    (overlay.chunk, row.key, set.field.to_string()),
                    format!("{:?}", set.value),
                );
            }
        }
        for set in &overlay.row_sets {
            out.insert(
                (overlay.chunk, set.key, "(row set)".to_string()),
                format!("{:?}", set.rows),
            );
        }
    }
    out
}

/// A conflict is a field two enabled mods both set to **different** values: the later mod's value
/// wins, which the author should know. Two mods that set a field to the same value do not conflict
/// and are only counted in the message.
fn check_conflicts(root: &Path, id: &str, own: &[TextOverlay], report: &mut Report) {
    let plan = match sf_mod::LoadPlan::build(root) {
        Ok(Ok(plan)) => plan,
        Ok(Err(errors)) => {
            for e in errors {
                report.push(Severity::Warning, "mods.json", e.describe());
            }
            return;
        }
        Err(reason) => {
            report.push(Severity::Warning, "mods.json", reason);
            return;
        }
    };
    if !plan.mods.iter().any(|m| m.id == id) {
        report.push(
            Severity::Info,
            "mods.json",
            format!("mod \"{id}\" is not enabled in the mod list, so no conflict is checked"),
        );
        return;
    }
    let mine = values_of(own);
    for other in plan.mods.iter().filter(|m| m.id != id) {
        // A mod whose overlays do not read is not this mod's problem; its own check reports it.
        let Ok(files) = ModFiles::open(&other.directory) else {
            continue;
        };
        let Ok(overlays) = overlays_in(&files) else {
            continue;
        };
        let theirs = values_of(&overlays);
        let mut differing: Vec<(u16, u64, String)> = Vec::new();
        let mut same = 0usize;
        for (key, value) in &theirs {
            match mine.get(key) {
                Some(mine_value) if mine_value == value => same += 1,
                Some(_) => differing.push(key.clone()),
                None => {}
            }
        }
        if differing.is_empty() {
            if same > 0 {
                report.push(
                    Severity::Info,
                    other.id.as_str(),
                    format!(
                        "sets {same} value{} to the same value this mod sets; no conflict",
                        crate::ui::widgets::plural_suffix(same)
                    ),
                );
            }
            continue;
        }
        let sample: Vec<String> = differing
            .iter()
            .take(3)
            .map(|(chunk, key, field)| format!("chunk {chunk} key {key} {field}"))
            .collect();
        let same_note = if same > 0 {
            format!("; {same} more set to the same value, which is no conflict")
        } else {
            String::new()
        };
        report.push(
            Severity::Warning,
            other.id.as_str(),
            format!("sets {} value{} this mod also sets to a different value ({}); the later mod in mods.json wins{same_note}",
                differing.len(), crate::ui::widgets::plural_suffix(differing.len()),
                sample.join(", ")
            ),
        );
    }
}
/// Read a file, refusing one larger than `max` before reading it.
pub fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if meta.len() > max {
        return Err(format!(
            "{} is {} bytes; the limit is {max}",
            path.display(),
            meta.len()
        ));
    }
    std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// The check as Problems-dock rows (UX-04). This is an adapter only: [`validate`] stays the one
/// definition of what the package check is, and the severities are its own.
///
/// `dir` is the mod folder the report was made for; a finding about a script or a map gets a
/// **Go** into the editor that opens it. The manifest findings a save repairs (a missing
/// `sfmod.json`, an id or a version that differs from the project's) carry that save as their
/// **Fix**; a manifest the editor cannot even read does not, because a save refuses to overwrite
/// it.
pub fn problems(report: &Report, dir: &Path) -> Vec<crate::ui::problems::Problem> {
    use crate::ui::problems::{Fix, Jump, Problem as Row};

    let mut rows = Vec::new();
    for finding in &report.findings {
        let severity = match finding.severity {
            Severity::Error => crate::ui::problems::Severity::Error,
            Severity::Warning => crate::ui::problems::Severity::Warning,
            Severity::Info => crate::ui::problems::Severity::Info,
        };
        let mut row = Row::new(
            severity,
            crate::ui::problems::Source::Package,
            finding.subject.as_str(),
            finding.message.as_str(),
        );
        let subject = Path::new(finding.subject.as_str());
        match subject.extension().and_then(|e| e.to_str()) {
            Some("lua") => {
                if let Some(line) = script_line(&finding.message) {
                    row = row.going_to(Jump::Line {
                        path: dir.join(subject),
                        line,
                    });
                }
            }
            Some("map") => {
                row = row.going_to(Jump::MapFile(dir.join(subject)));
            }
            _ => {}
        }
        if finding.subject == sf_mod::MANIFEST_NAME {
            let repairable = finding.message.contains("has no sfmod.json")
                || finding.message.contains("but the project is")
                || finding.message.contains("differs from the project's");
            if repairable {
                row = row.fixed_by(Fix::SyncManifest);
            }
        }
        rows.push(row);
    }
    rows
}

/// The line a script finding names (`line 12: ...`), if it names one.
fn script_line(message: &str) -> Option<usize> {
    let rest = message.strip_prefix("line ")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<usize>().ok().filter(|line| *line >= 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_inside_refuses_escapes_and_accepts_plain_paths() {
        let dir = Path::new("mods/x");
        assert!(resolve_inside(dir, "data/12.json").is_ok());
        assert!(resolve_inside(dir, "./texture/a.dds").is_ok());
        for bad in ["../evil", "a/../../b", "/abs/x", "C:/x", "", "."] {
            assert!(resolve_inside(dir, bad).is_err(), "{bad} must be refused");
        }
    }

    /// A project folder with a manifest that names `manifest_id`, for the manifest check.
    fn mod_with_manifest(name: &str, manifest_id: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("pkg-validate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        let project = Project {
            mod_id: "demo".to_string(),
            ..Project::new()
        };
        let project_file = root.join("demo.sfedit");
        std::fs::write(&project_file, project.to_json().expect("json")).expect("write");
        let manifest = format!(r#"{{"id":"{manifest_id}","version":"1.0.0"}}"#);
        std::fs::write(root.join("sfmod.json"), manifest).expect("write");
        project_file
    }

    #[test]
    fn a_clean_manifest_passes_and_a_foreign_id_is_an_error() {
        let good = mod_with_manifest("good", "demo");
        let report = validate(&good, None);
        assert!(!report.blocks_export(), "{:?}", report.findings);
        let bad = mod_with_manifest("bad", "other");
        let report = validate(&bad, None);
        assert!(report.blocks_export());
        assert!(report
            .findings
            .iter()
            .any(|f| f.subject == sf_mod::MANIFEST_NAME && f.message.contains("other")));
        let _ = std::fs::remove_dir_all(good.parent().expect("parent"));
        let _ = std::fs::remove_dir_all(bad.parent().expect("parent"));
    }

    #[test]
    fn report_blocks_only_on_errors() {
        let mut r = Report::default();
        r.push(Severity::Warning, "a", "w");
        r.push(Severity::Info, "b", "i");
        assert!(!r.blocks_export());
        r.push(Severity::Error, "c", "e");
        assert!(r.blocks_export());
        assert_eq!(r.count(Severity::Warning), 1);
    }

    /// A tiny v3 map: a 4 x 4 raw tile layer and four raw height rows, and no start point.
    fn tiny_map() -> Vec<u8> {
        tiny_map_with_rows(4)
    }

    /// The tiny map with `rows` height rows (four is whole; fewer leaves the height field short).
    fn tiny_map_with_rows(rows: u16) -> Vec<u8> {
        let side: u16 = 4;
        let mut tile_payload = Vec::new();
        tile_payload.extend_from_slice(&side.to_le_bytes());
        tile_payload.push(0);
        for i in 0..(side as usize * side as usize) {
            tile_payload.push((i % 3) as u8);
        }
        // Chunk 3 is the tile table: zeros read as passable entries.
        let mut chunks: Vec<(u32, Vec<u8>)> = vec![(0x2, tile_payload), (0x3, vec![0u8; 3570])];
        for row in 0..rows {
            let mut p = Vec::new();
            for x in 0..side {
                p.extend_from_slice(&(100 + x).to_le_bytes());
            }
            chunks.push(((u32::from(row) << 16) | 6, p));
        }
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (id, payload) in chunks {
            let version: u16 = match id {
                0x2 => 6,
                0x3 => 3,
                _ => 1,
            };
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        out
    }

    /// A fresh mod folder for `id` with `project_id` in its project file and the content `files`.
    fn project_with(name: &str, id: &str, files: &[(&str, Vec<u8>)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("pkg-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        let mut project = Project {
            mod_id: id.to_string(),
            version: "1.0.0".to_string(),
            ..Project::new()
        };
        for (rel, bytes) in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            std::fs::write(&path, bytes).expect("write");
            if rel.starts_with("maps/") {
                project.content.push(crate::project::ContentFile {
                    path: rel.to_string(),
                    kind: "map".to_string(),
                });
            }
        }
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
        root.join(format!("{id}.sfedit"))
    }

    #[test]
    fn a_map_that_does_not_parse_is_an_error_and_one_without_a_start_is_a_warning() {
        let bad = project_with(
            "map-bad",
            "demo",
            &[("maps/bad.map", b"not a map".to_vec())],
        );
        let report = validate(&bad, None);
        assert!(report
            .findings
            .iter()
            .any(|f| f.subject == "maps/bad.map" && f.severity == Severity::Error));
        let good = project_with("map-good", "demo", &[("maps/tiny.map", tiny_map())]);
        let report = validate(&good, None);
        let lint: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.subject == "maps/tiny.map")
            .collect();
        assert!(
            lint.iter()
                .any(|f| f.severity == Severity::Warning && f.message.contains("no start point")),
            "the map-lint path ran: {lint:?}"
        );
        assert!(!lint.iter().any(|f| f.severity == Severity::Error));
        let _ = std::fs::remove_dir_all(bad.parent().expect("parent"));
        let _ = std::fs::remove_dir_all(good.parent().expect("parent"));
    }

    /// The overlay file of a mod that sets unit 1's spells (chunk 2026) to `spell`.
    fn overlay(spell: u16) -> Vec<u8> {
        format!(
            r#"{{"chunk":2026,"row_sets":[{{"key":1,"rows":[{{"fields":{{"Count":0,"SpellID":{spell}}}}}]}}]}}"#
        )
        .into_bytes()
    }

    /// A root with mods.json naming `demo` (the project under test) and `other`, the other mod as
    /// a folder or as a package, writing the same row with `other_spell`.
    fn pair(name: &str, my_spell: u16, other_spell: u16, packed: bool) -> PathBuf {
        let mine = project_with(
            &format!("conflict-{name}"),
            "demo",
            &[("data/2026.json", overlay(my_spell))],
        );
        let root = mine.parent().expect("parent").to_path_buf();
        let other_files = [
            (
                "sfmod.json",
                br#"{"id":"other","version":"1.0.0"}"#.to_vec(),
            ),
            ("data/2026.json", overlay(other_spell)),
        ];
        let other_path = if packed {
            let bytes = sf_mod::package::build(
                "other",
                "1.0.0",
                None,
                other_files
                    .iter()
                    .map(|(r, b)| (r.to_string(), b.clone()))
                    .collect(),
            )
            .expect("build");
            std::fs::write(root.join("other.ofpak"), bytes).expect("write");
            "other.ofpak"
        } else {
            for (rel, bytes) in &other_files {
                let path = root.join("other").join(rel);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
                std::fs::write(path, bytes).expect("write");
            }
            "other"
        };
        std::fs::write(
            root.join("mods.json"),
            format!(
                r#"{{"mods":[{{"id":"demo","path":"."}},{{"id":"other","path":"{other_path}"}}]}}"#
            ),
        )
        .expect("write");
        mine
    }

    #[test]
    fn a_conflict_is_a_different_value_not_a_shared_row() {
        // The same value in both mods: no conflict, with a folder or a package.
        for packed in [false, true] {
            let project = pair(&format!("same-{packed}"), 3553, 3553, packed);
            let root = project.parent().expect("parent").to_path_buf();
            let report = validate(&project, Some(&root));
            assert!(
                !report
                    .findings
                    .iter()
                    .any(|f| f.subject == "other" && f.severity != Severity::Info),
                "same values are no conflict (packed {packed}): {:?}",
                report.findings
            );
            assert!(
                report.findings.iter().any(|f| f.subject == "other"
                    && f.severity == Severity::Info
                    && f.message.contains("no conflict")),
                "same values are a note (packed {packed}): {:?}",
                report.findings
            );
            let _ = std::fs::remove_dir_all(&root);
        }
        // A different value: a warning, folder or package alike.
        for packed in [false, true] {
            let project = pair(&format!("diff-{packed}"), 3553, 4000, packed);
            let root = project.parent().expect("parent").to_path_buf();
            let report = validate(&project, Some(&root));
            assert!(
                report.findings.iter().any(|f| f.subject == "other"
                    && f.severity == Severity::Warning
                    && f.message.contains("different value")),
                "packed {packed}: {:?}",
                report.findings
            );
            assert!(!report.blocks_export());
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_symbolic_link_is_skipped_with_a_warning_and_the_export_goes_on() {
        let project = project_with("link", "demo", &[("data/2026.json", overlay(3553))]);
        let root = project.parent().expect("parent").to_path_buf();
        let target = root.join("data").join("2026.json");
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&target, root.join("alias.json"));
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&target, root.join("alias.json"));
        if linked.is_err() {
            // Creating a link needs a privilege some sessions lack; the walk is covered by the
            // other tests in this module.
            eprintln!("symbolic links are not allowed here; the link test is skipped");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let report = validate(&project, None);
        assert!(report
            .findings
            .iter()
            .any(|f| f.subject == "alias.json" && f.severity == Severity::Warning));
        assert!(!report.blocks_export());
        let out = root.join("out");
        let done = crate::package::export::export(&project, &out, None).expect("export");
        assert_eq!(done.skipped_links, ["alias.json"]);
        assert_eq!(
            done.files, 2,
            "the manifest and the overlay; the link is not packed"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A junction is a folder link that needs no privilege: the walk must skip it with the same
    /// warning as a symbolic link, and must not descend into the folder it points at.
    #[cfg(windows)]
    #[test]
    fn a_junction_is_skipped_with_a_warning_and_not_descended() {
        let project = project_with("junction", "demo", &[("data/2026.json", overlay(3553))]);
        let root = project.parent().expect("parent").to_path_buf();
        // The target lives beside the mod folder, not inside it, so only the link can reach it.
        let elsewhere =
            std::env::temp_dir().join(format!("pkg-junction-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&elsewhere);
        std::fs::create_dir_all(&elsewhere).expect("dir");
        std::fs::write(elsewhere.join("extra.json"), b"{}").expect("write");
        let link = root.join("linked");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&elsewhere)
            .output();
        if !matches!(made, Ok(ref out) if out.status.success()) {
            eprintln!("cannot create a junction here; the junction test is skipped");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let report = validate(&project, None);
        assert!(report
            .findings
            .iter()
            .any(|f| f.subject == "linked" && f.severity == Severity::Warning));
        let out = root.join("out");
        let done = crate::package::export::export(&project, &out, None).expect("export");
        assert_eq!(done.skipped_links, ["linked"]);
        assert_eq!(done.files, 2, "the junction's target is not packed either");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    /// An edited map cut short mid-chunk: it does not parse, which is an error that blocks the
    /// export.
    #[test]
    fn a_truncated_map_does_not_parse_and_blocks_the_export() {
        let mut map = tiny_map();
        let keep = map.len() - 10;
        map.truncate(keep);
        let project = project_with("map-truncated", "demo", &[("maps/short.map", map)]);
        let report = validate(&project, None);
        assert!(
            report.findings.iter().any(|f| f.subject == "maps/short.map"
                && f.severity == Severity::Error
                && f.message.contains("does not parse")),
            "{:?}",
            report.findings
        );
        assert!(report.blocks_export());
        let _ = std::fs::remove_dir_all(project.parent().expect("parent"));
    }

    #[test]
    fn the_problems_adapter_gives_each_finding_its_place_and_the_manifest_fix() {
        use crate::ui::problems::{Fix, Jump};
        let project = project_with(
            "problems",
            "demo",
            &[
                ("script/bad.lua", b"x = = 1\n".to_vec()),
                ("maps/tiny.map", tiny_map()),
            ],
        );
        let root = project.parent().expect("parent").to_path_buf();
        // A manifest version that differs from the project's: a save repairs it.
        std::fs::write(
            root.join("sfmod.json"),
            br#"{"id":"demo","version":"0.1.0"}"#,
        )
        .expect("write");
        let report = validate(&project, None);
        let rows = problems(&report, &root);
        assert_eq!(rows.len(), report.findings.len(), "one row per finding");
        let manifest = rows
            .iter()
            .find(|row| row.place == "sfmod.json" && row.message.contains("differs"))
            .expect("the version row");
        assert_eq!(manifest.fix, Some(Fix::SyncManifest));
        assert!(
            manifest.jump.is_none(),
            "the manifest has no editor to open"
        );
        let script = rows
            .iter()
            .find(|row| row.place == "script/bad.lua")
            .expect("the script row");
        assert!(script.message.starts_with("line 1"), "{}", script.message);
        assert_eq!(
            script.jump,
            Some(Jump::Line {
                path: root.join("script").join("bad.lua"),
                line: 1
            })
        );
        let map = rows
            .iter()
            .find(|row| row.place == "maps/tiny.map")
            .expect("the map row");
        assert_eq!(
            map.jump,
            Some(Jump::MapFile(root.join("maps").join("tiny.map")))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_licence_check_warns_when_missing_and_refuses_a_non_spdx_value() {
        let project = project_with("licence", "demo", &[]);
        let root = project.parent().expect("parent").to_path_buf();
        let report = validate_with(&project, None, None, None);
        assert!(!report.blocks_export());
        assert!(report
            .findings
            .iter()
            .any(|f| f.subject == sf_mod::MANIFEST_NAME
                && f.severity == Severity::Warning
                && f.message.contains("no licence set")));

        std::fs::write(
            root.join("sfmod.json"),
            br#"{"id":"demo","version":"1.0.0","licence":"CC-BY-4.0"}"#,
        )
        .expect("write");
        let report = validate_with(&project, None, None, None);
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.message.contains("licence")),
            "{:?}",
            report.findings
        );

        std::fs::write(
            root.join("sfmod.json"),
            br#"{"id":"demo","version":"1.0.0","licence":"no licence!!"}"#,
        )
        .expect("write");
        let report = validate_with(&project, None, None, None);
        assert!(report.blocks_export());
        assert!(report
            .findings
            .iter()
            .any(|f| f.subject == sf_mod::MANIFEST_NAME
                && f.severity == Severity::Error
                && f.message.contains("SPDX")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Plan section 10.1: the validation refuses a mod file byte-identical to a fixture original
    /// when an originals hash list is given, and passes a mod of its own files.
    #[test]
    fn the_originals_check_refuses_a_fixture_original_from_validation() {
        let project = project_with("originals", "demo", &[("data/2026.json", overlay(3553))]);
        let root = project.parent().expect("parent").to_path_buf();
        let clean = validate_with(&project, None, None, None);
        assert!(!clean
            .findings
            .iter()
            .any(|f| f.message.contains("original")));

        let original_bytes = b"ORIGINAL GAME FILE FIXTURE";
        let hashlist = root
            .parent()
            .expect("parent")
            .join("originals-fixture.sha256");
        std::fs::write(
            &hashlist,
            format!(
                "{}  texture/original.dds\n",
                publish::sha256_hex(original_bytes)
            ),
        )
        .expect("write");
        std::fs::write(root.join("data").join("leaked.dds"), original_bytes).expect("write");
        let report = validate_with(&project, None, Some(&hashlist), None);
        assert!(report.blocks_export());
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.subject == "data/leaked.dds"
                    && f.severity == Severity::Error
                    && f.message.contains("texture/original.dds")),
            "{:?}",
            report.findings
        );
        let _ = std::fs::remove_file(&hashlist);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_manifest_is_a_fix_but_an_unreadable_one_is_not() {
        use crate::ui::problems::Fix;
        let project = project_with("manifest", "demo", &[]);
        let root = project.parent().expect("parent").to_path_buf();
        std::fs::remove_file(root.join("sfmod.json")).expect("remove");
        let rows = problems(&validate(&project, None), &root);
        assert!(rows
            .iter()
            .any(|row| row.message.contains("has no sfmod.json")
                && row.fix == Some(Fix::SyncManifest)));

        // A manifest the editor refuses to read: a save would refuse it too, so no Fix.
        std::fs::write(root.join("sfmod.json"), b"[ not an object").expect("write");
        let rows = problems(&validate(&project, None), &root);
        assert!(rows.iter().any(|row| row.place == "sfmod.json"));
        assert!(
            rows.iter().all(|row| row.fix.is_none()),
            "an unreadable manifest is not repaired by a save: {rows:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
