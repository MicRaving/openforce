// SPDX-License-Identifier: GPL-3.0-or-later
//! The package panel: check, export and install, drawn with egui (M-E9).
//!
//! The panel never writes until the author presses Export or Install. Check only reads. Export
//! refuses while the check has an error, and runs the check again itself, so a stale panel
//! cannot ship a broken package.

use std::path::{Path, PathBuf};

use egui::RichText;

use super::export::{default_out_dir, export, publish_cancelled, publish_target, Exported};
use super::install::{install, install_campaign, Installed};
use super::publish::{
    self, AuthorKey, PublishRequest, Published, DEFAULT_RELEASE_PAGE_BASE, DEFAULT_SUBMISSION_URL,
    KIND_WORDS, TAGS,
};
use super::validate::{validate_with, Report, Severity};
use crate::campaign::manifest::{Manifest, MANIFEST_NAME};

/// The release metadata typed in the publish section (plan section 10, MODREPO L6).
#[derive(Clone, Debug)]
pub struct ReleaseFields {
    pub name: String,
    pub summary: String,
    pub description: String,
    pub authors: String,
    pub licence: String,
    pub redistributable: bool,
    pub kind: String,
    pub tags: String,
    pub homepage: String,
    /// One download URL per line (`https://`).
    pub urls: String,
    pub requires_openforce: String,
    pub changelog: String,
    /// Where "Open my release page" goes (the index site's base URL).
    pub release_page_base: String,
    /// Where "Open submission form" goes (the index repository's issue form).
    pub submission_url: String,
}

impl Default for ReleaseFields {
    fn default() -> Self {
        Self {
            name: String::new(),
            summary: String::new(),
            description: String::new(),
            authors: String::new(),
            licence: String::new(),
            redistributable: false,
            kind: "mod".to_string(),
            tags: String::new(),
            homepage: String::new(),
            urls: String::new(),
            requires_openforce: "*".to_string(),
            changelog: String::new(),
            release_page_base: DEFAULT_RELEASE_PAGE_BASE.to_string(),
            submission_url: DEFAULT_SUBMISSION_URL.to_string(),
        }
    }
}

/// The panel's state: the mods folder it checks against, its text fields, the last check and the
/// last result.
#[derive(Clone, Debug, Default)]
pub struct PackageState {
    /// The folder with `mods.json` (the game's mount root), for the conflict check, as typed.
    /// Empty: no conflict check.
    mods_root_text: String,
    /// The output folder field; empty means the default ([`default_out_dir`]).
    out_dir_text: String,
    /// The package file to install.
    install_file_text: String,
    /// The mods folder to install into (the player's, explicitly).
    install_dir_text: String,
    /// The last check, and the project it was for.
    report: Option<(PathBuf, Report)>,
    /// The last export, when one succeeded.
    exported: Option<Exported>,
    /// A publish that would replace the mod's previous package: the target waiting for the
    /// confirmation click.
    publish_confirm: Option<PathBuf>,
    /// The last publish into the game's mods folder, when one succeeded.
    published: Option<Exported>,
    /// The last install, when one succeeded.
    installed: Option<Installed>,
    /// The Custom Campaigns folder a campaign package is copied into, as
    /// typed. Empty: the game's own (`Documents\OpenForce\campaigns`).
    campaigns_dir_text: String,
    /// The campaign manifest's fields (`campaign.json` in the mod folder), as typed.
    campaign: CampaignFields,
    /// The project the campaign fields were last read for.
    campaign_for: Option<PathBuf>,
    /// The originals hash list for the copyright guard, as typed. Empty: the editor's default
    /// (`originals.sha256` in its config folder or `OPENFORCE_ORIGINALS_HASHES`).
    originals_text: String,
    /// The publisher folder holding the author key, as typed. Empty: the editor's default.
    publisher_text: String,
    /// The author key's password (never stored; only kept while the panel is open).
    password: String,
    /// The author key loaded from the publisher folder (`None` until loaded).
    author_key: Option<AuthorKey>,
    /// The publisher folder the author key was last read from.
    key_for: Option<PathBuf>,
    /// The release metadata of the publish section.
    release: ReleaseFields,
    /// The project the release metadata was last read for.
    release_for: Option<PathBuf>,
    /// The last published release.
    published_release: Option<Published>,
    /// The publish running off the UI thread (EDAUD-46).
    publish_job: Option<crate::background::Job<Result<Exported, String>>>,
    /// The cancel flag the running publish's writer checks before it replaces the target
    /// (EDAUD-46 review): a Cancel stops the publish before the rename.
    publish_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// A one-shot scroll target a script asked for (`package` or `publish`).
    focus: Option<String>,
    /// The last message: an error or a success, in words.
    message: Option<(bool, String)>,
}

/// The campaign manifest's text fields.
#[derive(Clone, Debug, Default)]
struct CampaignFields {
    name: String,
    author: String,
    description: String,
    folder: String,
    start_map: String,
}

impl PackageState {
    /// A fresh state with nothing checked.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the mods folder the conflict check reads (`None` clears it).
    pub fn set_mods_root(&mut self, root: Option<PathBuf>) {
        self.mods_root_text = root
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
    }

    /// Whether a mods folder is set (typed or given).
    pub fn has_mods_root(&self) -> bool {
        !self.mods_root_text.trim().is_empty()
    }

    /// The mods folder the check uses, from the field (an empty field is `None`).
    fn mods_root(&self) -> Option<PathBuf> {
        let text = self.mods_root_text.trim();
        if text.is_empty() {
            None
        } else {
            Some(PathBuf::from(text))
        }
    }

    /// Run the check for a project and keep its report.
    fn check(&mut self, project: &Path) {
        let root = self.mods_root();
        let originals = self.originals();
        let converted = publish::discovered_converted();
        let report = validate_with(
            project,
            root.as_deref(),
            originals.as_deref(),
            converted.as_deref(),
        );
        let (errors, warnings) = (
            report.count(Severity::Error),
            report.count(Severity::Warning),
        );
        self.message = Some((
            errors > 0,
            format!(
                "check: {errors} error{}, {warnings} warning{}",
                crate::ui::widgets::plural_suffix(errors),
                crate::ui::widgets::plural_suffix(warnings)
            ),
        ));
        self.report = Some((project.to_path_buf(), report));
    }

    /// The originals hash list named in the field, else the editor's discovered one.
    fn originals(&self) -> Option<PathBuf> {
        let text = self.originals_text.trim();
        if text.is_empty() {
            publish::discovered_originals()
        } else {
            Some(PathBuf::from(text))
        }
    }

    /// The publisher folder named in the field, else the editor's default.
    fn publisher_dir(&self) -> Option<PathBuf> {
        let text = self.publisher_text.trim();
        if text.is_empty() {
            publish::default_publisher_dir()
        } else {
            Some(PathBuf::from(text))
        }
    }

    /// Read the author key from the publisher folder when it changed.
    fn ensure_key(&mut self) {
        let dir = self.publisher_dir();
        if self.key_for == dir {
            return;
        }
        self.key_for = dir.clone();
        self.author_key = dir
            .as_deref()
            .and_then(|dir| publish::load_author_key(dir).ok().flatten());
    }

    /// One scripted step of the publish panel's own vocabulary (`publish:STEP` in the editor
    /// script; the project-dependent `release` step is the shell's). Keeps the author key and
    /// release files inside the folders named; never touches the machine's own settings.
    pub fn apply_step(&mut self, step: &str) -> Result<(), String> {
        let (verb, value) = step.split_once('=').unwrap_or((step, ""));
        match verb {
            "publisher" => {
                self.publisher_text = value.to_string();
                self.key_for = None;
            }
            "out" => self.out_dir_text = value.to_string(),
            "originals" => self.originals_text = value.to_string(),
            "password" => self.password = value.to_string(),
            "name" => self.release.name = value.to_string(),
            "summary" => self.release.summary = value.to_string(),
            "description" => self.release.description = value.to_string(),
            "authors" => self.release.authors = value.to_string(),
            "licence" => self.release.licence = value.to_string(),
            "redistributable" => {
                self.release.redistributable = match value {
                    "1" | "on" | "true" => true,
                    "0" | "off" | "false" => false,
                    other => return Err(format!("redistributable takes 0 or 1, not '{other}'")),
                }
            }
            "kind" => self.release.kind = value.to_string(),
            "tags" => self.release.tags = value.to_string(),
            "homepage" => self.release.homepage = value.to_string(),
            "urls" => self.release.urls = value.to_string(),
            "requires" => self.release.requires_openforce = value.to_string(),
            "changelog" => self.release.changelog = value.to_string(),
            "focus" => {
                self.focus = match value {
                    "" | "none" => None,
                    other => Some(other.to_string()),
                }
            }
            "createkey" => self.create_key(),
            other => return Err(format!("no publish step '{other}'")),
        }
        Ok(())
    }

    /// One probe of the publish panel (`probe:publish.KEY` in the editor script).
    pub fn probe(&self, key: &str) -> Option<String> {
        let yes_no = |b: bool| if b { "yes" } else { "no" }.to_string();
        match key {
            "key" | "keyid" => Some(
                self.author_key
                    .as_ref()
                    .map(|k| k.keyid.clone())
                    .unwrap_or_else(|| "none".to_string()),
            ),
            "keyfile" => Some(
                self.author_key
                    .as_ref()
                    .map(|k| k.secret_path.display().to_string())
                    .unwrap_or_default(),
            ),
            "message" => Some(
                self.message
                    .as_ref()
                    .map(|(_, text)| text.clone())
                    .unwrap_or_default(),
            ),
            "message.failed" => Some(yes_no(self.message.as_ref().is_some_and(|(f, _)| *f))),
            "published" => Some(yes_no(self.published_release.is_some())),
            "release_json" => Some(
                self.published_release
                    .as_ref()
                    .map(|d| d.release_json.display().to_string())
                    .unwrap_or_default(),
            ),
            "signature" => Some(
                self.published_release
                    .as_ref()
                    .map(|d| d.signature_path.display().to_string())
                    .unwrap_or_default(),
            ),
            "publisher" => Some(
                self.publisher_dir()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            ),
            "originals" => Some(self.originals_text.clone()),
            "out" => Some(self.out_dir_text.clone()),
            _ => None,
        }
    }

    /// Export the project into the output folder (the default when the field is empty).
    fn export(&mut self, project: &Path) {
        let out = if self.out_dir_text.trim().is_empty() {
            default_out_dir(project)
        } else {
            PathBuf::from(self.out_dir_text.trim())
        };
        let root = self.mods_root();
        let originals = self.originals();
        let converted = publish::discovered_converted();
        let pre = validate_with(
            project,
            root.as_deref(),
            originals.as_deref(),
            converted.as_deref(),
        );
        if pre.blocks_export() {
            let errors: Vec<String> = pre
                .findings
                .iter()
                .filter(|f| f.severity == Severity::Error)
                .map(|f| format!("{}: {}", f.subject, f.message))
                .collect();
            self.message = Some((
                true,
                format!(
                    "export refused, {} error{}: {}",
                    errors.len(),
                    crate::ui::widgets::plural_suffix(errors.len()),
                    errors.join("; ")
                ),
            ));
            self.exported = None;
            self.report = Some((project.to_path_buf(), pre));
            return;
        }
        match export(project, &out, root.as_deref()) {
            Ok(done) => {
                self.message = Some((
                    false,
                    format!(
                        "exported {} files ({} bytes) to {}",
                        done.files,
                        done.bytes,
                        done.path.display()
                    ),
                ));
                self.exported = Some(done);
            }
            Err(e) => {
                self.message = Some((true, e));
                self.exported = None;
            }
        }
    }

    /// Read the release metadata from the manifest and project once per project.
    fn load_release_fields(&mut self, project: &Path) {
        if self.release_for.as_deref() == Some(project) {
            return;
        }
        self.release_for = Some(project.to_path_buf());
        let dir = super::validate::project_dir(project);
        let (id, version, display) = match crate::project::Project::load(project) {
            Ok(p) => (p.mod_id, p.version, p.display_name),
            Err(_) => (String::new(), String::new(), String::new()),
        };
        let manifest = sf_mod::ModManifest::load(&dir).ok().flatten();
        let mut next = ReleaseFields {
            release_page_base: self.release.release_page_base.clone(),
            submission_url: self.release.submission_url.clone(),
            ..ReleaseFields::default()
        };
        if let Some(manifest) = manifest {
            next.name = if manifest.name.is_empty() || manifest.name == id {
                display
            } else {
                manifest.name
            };
            next.description = manifest.description;
            next.authors = manifest.author;
            next.licence = manifest.licence;
            next.kind = manifest.kind.as_str().to_string();
            if next.kind == "campaign" {
                next.tags = "campaign".to_string();
            }
        } else {
            next.name = display;
        }
        if next.name.is_empty() {
            next.name = id;
        }
        let _ = version;
        self.release = next;
    }

    /// The package a publish signs: the exported `<id>-<version>.ofpak` in the output folder
    /// (or the last export when that file exists).
    fn package_for(&self, project: &Path) -> Option<PathBuf> {
        let dir = super::validate::project_dir(project);
        let manifest = sf_mod::ModManifest::load(&dir).ok().flatten()?;
        let out = if self.out_dir_text.trim().is_empty() {
            default_out_dir(project)
        } else {
            PathBuf::from(self.out_dir_text.trim())
        };
        let version = crate::project::Project::load(project)
            .map(|p| p.version)
            .unwrap_or_else(|_| manifest.version.to_string());
        let candidate = out.join(format!("{}-{}.ofpak", manifest.id, version));
        if candidate.is_file() {
            return Some(candidate);
        }
        self.exported
            .as_ref()
            .map(|e| e.path.clone())
            .filter(|p| p.is_file())
    }

    /// Create the author key in the publisher folder (password-protected, backed up by the
    /// author).
    pub(crate) fn create_key(&mut self) {
        let Some(dir) = self.publisher_dir() else {
            self.message = Some((
                true,
                "no editor config folder to keep the author key in".to_string(),
            ));
            return;
        };
        match publish::create_author_key(&dir, &self.password) {
            Ok(key) => {
                self.message = Some((
                    false,
                    format!(
                        "author key {} created; back up {} and {} now",
                        key.keyid,
                        key.secret_path.display(),
                        key.public_path.display()
                    ),
                ));
                self.author_key = Some(key);
                self.key_for = self.publisher_dir();
            }
            Err(e) => self.message = Some((true, e)),
        }
    }

    /// Publish (sign) the exported package: writes the release record and the package
    /// signature. No network call is made.
    pub(crate) fn publish_release(&mut self, project: &Path) {
        let Some(package) = self.package_for(project) else {
            self.published_release = None;
            self.message = Some((
                true,
                "export the .ofpak first: Publish signs the exported package".to_string(),
            ));
            return;
        };
        let Some(dir) = self.publisher_dir() else {
            self.published_release = None;
            self.message = Some((
                true,
                "no editor config folder to hold the author key".to_string(),
            ));
            return;
        };
        let key = match publish::load_author_key(&dir) {
            Ok(Some(key)) => key,
            Ok(None) => {
                self.message = Some((
                    true,
                    format!(
                        "no author key in {}: create one first (it is stored password-protected)",
                        dir.display()
                    ),
                ));
                return;
            }
            Err(e) => {
                self.message = Some((true, e));
                return;
            }
        };
        self.author_key = Some(key.clone());
        let project_loaded = match crate::project::Project::load(project) {
            Ok(p) => p,
            Err(e) => {
                self.message = Some((true, e.to_string()));
                return;
            }
        };
        let urls: Vec<String> = self
            .release
            .urls
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        let req = PublishRequest {
            mod_dir: super::validate::project_dir(project),
            package,
            out_dir: PathBuf::new(),
            id: project_loaded.mod_id.clone(),
            version: project_loaded.version.clone(),
            name: self.release.name.clone(),
            summary: self.release.summary.clone(),
            description: self.release.description.clone(),
            authors: self.release.authors.clone(),
            licence: self.release.licence.trim().to_string(),
            redistributable: self.release.redistributable,
            kind: self.release.kind.clone(),
            tags: self.release.tags.clone(),
            homepage: self.release.homepage.clone(),
            urls,
            requires_openforce: self.release.requires_openforce.clone(),
            changelog: self.release.changelog.clone(),
            key: key.secret_path.clone(),
            password: Some(self.password.clone()),
            originals: self.originals(),
            converted: publish::discovered_converted(),
        };
        match publish::publish_release(&req) {
            Ok(done) => {
                self.message = Some((
                    false,
                    format!(
                        "published {}: sha256 {}, mod hash {}, key {}; wrote {} and {}",
                        done.package.display(),
                        done.sha256,
                        done.mod_hash,
                        done.keyid,
                        done.release_json.display(),
                        done.signature_path.display()
                    ),
                ));
                self.published_release = Some(done);
            }
            Err(e) => {
                self.message = Some((true, e));
                self.published_release = None;
            }
        }
    }

    /// Publish the project's package into the game's mods folder (`<id>.ofpak`), replacing the
    /// mod's own previous package when it is there. A second publish while one runs is refused
    /// (EDAUD-46 review): the first thread still owns the target's write.
    fn publish(&mut self, project: &Path, mods_dir: &Path) {
        self.publish_confirm = None;
        if self.publish_job.is_some() {
            self.message = Some((
                true,
                "a publish is already running; wait for it or cancel it first".to_string(),
            ));
            return;
        }
        // The packing, the hashing and the signing run off the UI thread (EDAUD-46); the panel
        // stays live and applies the result when the thread has ended. The Cancel sets the
        // flag the writer checks before it replaces the target, so a cancelled publish never
        // touches the game's mods folder (EDAUD-46 review).
        let project = project.to_path_buf();
        let mods = mods_dir.to_path_buf();
        let root = self.mods_root();
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.publish_cancel = Some(flag.clone());
        self.publish_job = Some(crate::background::Job::start(
            "Publishing the package",
            move |report| {
                report.step("packing and signing");
                publish_cancelled(&project, &mods, root.as_deref(), &flag)
            },
        ));
    }

    /// Apply the publish's result when its thread has ended (EDAUD-46). A thread that never
    /// started or died without a result (a panic included) clears the job and says so
    /// (EDAUD-46 review); a cancelled publish says it wrote nothing.
    pub fn follow_publish(&mut self) {
        let Some(job) = self.publish_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.publish_job = None;
                self.publish_cancel = None;
                self.message = Some((true, format!("the publish failed: {}", failure.describe())));
            }
            crate::background::Polled::Done(done) => {
                self.publish_job = None;
                self.publish_cancel = None;
                match done {
                    Ok(done) => {
                        self.message = Some((
                            false,
                            format!(
                                "published {} files ({} bytes) to {}",
                                done.files,
                                done.package_bytes,
                                done.path.display()
                            ),
                        ));
                        self.published = Some(done);
                    }
                    Err(e) => {
                        self.message = Some((true, e));
                        self.published = None;
                    }
                }
            }
        }
    }

    pub fn cancel_publish(&mut self) {
        // The thread checks the flag before it replaces the target: the Cancel stops the
        // publish before the rename, and the thread's packing runs to its end detached
        // (EDAUD-46 review).
        if let Some(flag) = &self.publish_cancel {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        if let Some(job) = self.publish_job.as_mut() {
            job.cancel();
        }
        self.publish_job = None;
        self.publish_cancel = None;
    }

    /// The publish the status bar names, with its progress (EDAUD-46).
    pub fn publish_job(&self) -> Option<&crate::background::Job<Result<Exported, String>>> {
        self.publish_job.as_ref()
    }

    /// Read `campaign.json` of the project's folder into the fields, once per project.
    fn load_campaign(&mut self, project: &Path) {
        if self.campaign_for.as_deref() == Some(project) {
            return;
        }
        self.campaign_for = Some(project.to_path_buf());
        self.campaign = CampaignFields::default();
        let dir = super::validate::project_dir(project);
        if let Ok(bytes) = std::fs::read(dir.join(MANIFEST_NAME)) {
            if let Ok(def) = sf_mod::campaign::parse_manifest(&bytes) {
                self.campaign = CampaignFields {
                    name: def.name,
                    author: def.author,
                    description: def.description,
                    folder: def.campaign_folder,
                    start_map: def.start_map,
                };
            }
        }
    }

    /// Write `campaign.json` into the project's folder from the fields.
    fn write_campaign(&mut self, project: &Path) {
        let manifest = Manifest {
            name: self.campaign.name.trim().to_string(),
            author: self.campaign.author.trim().to_string(),
            description: self.campaign.description.trim().to_string(),
            campaign_folder: self.campaign.folder.trim().to_string(),
            start_map: self.campaign.start_map.trim().to_string(),
            avatar_type: None,
        };
        let dir = super::validate::project_dir(project);
        self.message = Some(match manifest.write(&dir) {
            Ok(path) => (false, format!("wrote {}", path.display())),
            Err(e) => (true, e),
        });
    }

    /// Install the package named in the field into the mods folder named in the other field.
    fn install(&mut self) {
        let file = self.install_file_text.trim();
        let dir = self.install_dir_text.trim();
        if file.is_empty() || dir.is_empty() {
            self.message = Some((true, "choose a package file and a mods folder".to_string()));
            return;
        }
        match install(Path::new(file), Path::new(dir)) {
            Ok(done) => {
                let mut text = format!(
                    "installed {} {} ({} files) as {}",
                    done.mod_id,
                    done.version,
                    done.files,
                    done.path.display()
                );
                // A campaign's pack is copied where the Custom Campaigns screen looks.
                let campaigns = match self.campaigns_dir_text.trim() {
                    "" => sf_mod::default_openforce_dir(),
                    typed => Some(PathBuf::from(typed)),
                };
                let mut failed = false;
                if let Some(campaigns) = campaigns {
                    match install_campaign(Path::new(file), &campaigns) {
                        Ok(Some(c)) => text.push_str(&format!(
                            "; campaign pack copied to {} ({} files)",
                            c.dir.display(),
                            c.files
                        )),
                        Ok(None) => {}
                        Err(e) => {
                            failed = true;
                            text.push_str(&format!("; the campaign pack was not installed: {e}"));
                        }
                    }
                }
                self.message = Some((failed, text));
                self.installed = Some(done);
            }
            Err(e) => {
                self.message = Some((true, e));
                self.installed = None;
            }
        }
    }
}

/// Draw the package panel for a project (`project` is the `.sfedit` file). `mods_dir` is the
/// game's mods folder (`<mods root>\mods`) when the editor knows an install: the publish target.
pub fn show(ui: &mut egui::Ui, state: &mut PackageState, project: &Path, mods_dir: Option<&Path>) {
    state.follow_publish();
    if state.publish_job().is_some() {
        // The window sleeps without input; the publish's end must show by itself.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
    state.load_campaign(project);
    state.load_release_fields(project);
    state.ensure_key();
    let package_title = ui.heading("Package and publish");
    if state.focus.as_deref() == Some("package") {
        state.focus = None;
        package_title
            .scroll_to_me_animation(Some(egui::Align::Min), egui::style::ScrollAnimation::none());
    }
    ui.label(
        RichText::new(project.display().to_string())
            .monospace()
            .weak(),
    );
    ui.horizontal(|ui| {
        ui.label("Mods folder (for the conflict check):");
        crate::ui::dialog::path_row(
            ui,
            &mut state.mods_root_text,
            "the folder with mods.json",
            360.0,
            crate::ui::dialog::Pick::Folder,
        );
    });
    ui.horizontal(|ui| {
        ui.label("Output folder:");
        crate::ui::dialog::path_row(
            ui,
            &mut state.out_dir_text,
            "empty = dist\\ beside the project, or target\\editor-out in the repo",
            360.0,
            crate::ui::dialog::Pick::Folder,
        );
    });
    ui.horizontal(|ui| {
        ui.label("Originals hash list (publish check):");
        crate::ui::dialog::path_row(
            ui,
            &mut state.originals_text,
            "empty = originals.sha256 in the editor's config folder; hashes only",
            360.0,
            crate::ui::dialog::Pick::File(&[("Hash lists", &["sha256", "txt"])]),
        );
    });
    ui.label(
        RichText::new(
            "The originals check compares your mod against the hashes of the original game \
             files (sfkit mods.repo originals-hashlist). A byte-identical original, a whole \
             GameData.cff, a converted output of an original or an edited derivative blocks \
             the export until D8 is decided.",
        )
        .small()
        .weak(),
    );
    let blocked = state
        .report
        .as_ref()
        .is_some_and(|(p, r)| p == project && r.blocks_export());
    ui.horizontal(|ui| {
        if ui.button("Check").clicked() {
            state.check(project);
        }
        let can_export = !blocked;
        if ui
            .add_enabled(can_export, egui::Button::new("Export .ofpak"))
            .on_disabled_hover_text("the check has errors; fix them and check again")
            .clicked()
        {
            state.export(project);
        }
    });
    show_message(ui, state);

    // Publishing: the package the game loads, in its own mods folder, under the manifest's id
    // (the same id the editable folder carries, so one mod never loads twice).
    ui.separator();
    ui.heading("Publish into the game");
    match mods_dir {
        Some(mods) => match publish_target(project, mods) {
            Ok(target) => {
                ui.label(format!("Writes {}", target.display()));
                ui.label(
                    RichText::new(
                        "The game loads it at its next start. While the editable folder of this \
                         mod exists under mods\\, the game uses that folder copy instead of the \
                         package.",
                    )
                    .small()
                    .weak(),
                );
                let confirming = state.publish_confirm.as_deref() == Some(target.as_path());
                let publishing = state.publish_job().is_some();
                if let Some(job) = state.publish_job() {
                    // The packing and signing run off the UI thread (EDAUD-46): the section
                    // names the publish and offers the Cancel that stops it before the rename
                    // (EDAUD-46 review) — the game's own package survives a Cancel.
                    ui.label(
                        RichText::new(format!("{} — packing…", job.line()))
                            .small()
                            .weak(),
                    );
                    if ui.button("Cancel").clicked() {
                        state.cancel_publish();
                        state.message = Some((
                            false,
                            "the publish was cancelled before it wrote".to_string(),
                        ));
                    }
                }
                ui.horizontal(|ui| {
                    if confirming {
                        ui.colored_label(
                            crate::ui::style::EMBER_FORGE.warn,
                            "This replaces the mod's previous package.",
                        );
                        if ui.button("Replace").clicked() {
                            state.publish(project, mods);
                        }
                        if ui.button("Cancel").clicked() {
                            state.publish_confirm = None;
                        }
                    } else if ui
                        .add_enabled(!publishing, egui::Button::new("Publish"))
                        .on_disabled_hover_text("a publish is already running")
                        .clicked()
                    {
                        if target.exists() {
                            // The mod's own earlier package: ask once, then replace it.
                            state.publish_confirm = Some(target.clone());
                        } else {
                            state.publish(project, mods);
                        }
                    }
                });
            }
            Err(e) => {
                ui.colored_label(crate::ui::style::EMBER_FORGE.error, e);
            }
        },
        None => {
            ui.label(
                RichText::new(
                    "No game folder is known: choose one in Settings to publish into its mods \
                     folder.",
                )
                .weak(),
            );
        }
    }

    // Publishing to the mod repository (MODREPO L6): local files only. The editor uploads
    // nothing and makes no network call (D13).
    ui.separator();
    let publish_title = ui.heading("Publish to the mod repository");
    if state.focus.as_deref() == Some("publish") {
        state.focus = None;
        publish_title
            .scroll_to_me_animation(Some(egui::Align::Min), egui::style::ScrollAnimation::none());
    }
    ui.label(
        RichText::new(
            "The editor uploads nothing and makes no network call. Host the exported .ofpak \
             yourself (for example as a GitHub release asset), paste its URL below, then press \
             Publish release: it signs the package and writes <id>-<version>.release.json and \
             <package>.minisig for the submission form.",
        )
        .small()
        .weak(),
    );
    egui::Grid::new("package-publish-key")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Publisher folder:");
            crate::ui::dialog::path_row(
                ui,
                &mut state.publisher_text,
                "empty = the editor's config folder \\OpenForce\\publisher",
                360.0,
                crate::ui::dialog::Pick::Folder,
            );
            ui.end_row();
            ui.label("Author key password:");
            ui.add(
                egui::TextEdit::singleline(&mut state.password)
                    .password(true)
                    .desired_width(240.0),
            );
            ui.end_row();
        });
    match state.author_key.clone() {
        Some(key) => {
            ui.label(format!(
                "Author key {} in {}",
                key.keyid,
                key.secret_path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ));
            ui.colored_label(
                crate::ui::style::EMBER_FORGE.warn,
                "Back up author.key and author.pub and keep them safe: without author.key you \
                 cannot sign updates of this mod.",
            );
        }
        None => {
            ui.label(
                RichText::new(
                    "No author key yet: choose a password (at least 8 characters) and press \
                     Create author key. It is stored password-protected in the publisher folder.",
                )
                .weak(),
            );
        }
    }
    if state.author_key.is_none()
        && ui
            .add_enabled(
                state.password.len() >= 8,
                egui::Button::new("Create author key"),
            )
            .on_disabled_hover_text("choose a password of at least 8 characters first")
            .clicked()
    {
        state.create_key();
    }
    let has_package = state.package_for(project).is_some();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                has_package && state.author_key.is_some(),
                egui::Button::new("Publish release"),
            )
            .on_disabled_hover_text("export the .ofpak first and create (or unlock) the author key")
            .clicked()
        {
            state.publish_release(project);
        }
        if !has_package {
            ui.label(
                RichText::new("Export the .ofpak first (the check must pass).")
                    .small()
                    .weak(),
            );
        }
    });
    show_message(ui, state);
    if let Some(done) = state.published_release.clone() {
        ui.label(format!("Release record: {}", done.release_json.display()));
        ui.label(format!(
            "Package signature: {}",
            done.signature_path.display()
        ));
        let project_id = crate::project::Project::load(project)
            .map(|p| p.mod_id)
            .unwrap_or_default();
        let page = publish::release_page_url(&state.release.release_page_base, &project_id);
        let form = state.release.submission_url.trim().to_string();
        ui.horizontal(|ui| {
            if ui.button("Open my release page").clicked() {
                state.message = Some(match publish::open_external(&page) {
                    Ok(()) => (false, format!("opened {page} in your browser")),
                    Err(e) => (true, e),
                });
            }
            if ui.button("Open submission form").clicked() {
                state.message = Some(match publish::open_external(&form) {
                    Ok(()) => (false, format!("opened {form} in your browser")),
                    Err(e) => (true, e),
                });
            }
        });
        ui.label(
            RichText::new(
                "Attach the .release.json, .ofpak.minisig and your author.pub to the submission \
                 (the form asks for them). The editor sends nothing itself.",
            )
            .small()
            .weak(),
        );
    }
    egui::CollapsingHeader::new("Release details")
        .id_salt("package-publish-details")
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("package-publish-fields")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.release.name).desired_width(360.0),
                    );
                    ui.end_row();
                    ui.label("Summary");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.release.summary)
                            .desired_width(360.0),
                    );
                    ui.end_row();
                    ui.label("Description");
                    ui.add(
                        egui::TextEdit::multiline(&mut state.release.description)
                            .desired_width(360.0)
                            .desired_rows(3),
                    );
                    ui.end_row();
                    ui.label("Authors");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.release.authors)
                            .desired_width(360.0),
                    );
                    ui.end_row();
                    ui.label("Licence (SPDX, required)");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.release.licence)
                            .desired_width(240.0),
                    );
                    ui.end_row();
                    ui.label("Redistributable (may be mirrored)");
                    ui.checkbox(&mut state.release.redistributable, "redistributable");
                    ui.end_row();
                    ui.label("Kind");
                    egui::ComboBox::from_id_salt("package-publish-kind")
                        .selected_text(state.release.kind.clone())
                        .show_ui(ui, |ui| {
                            for kind in KIND_WORDS {
                                ui.selectable_value(
                                    &mut state.release.kind,
                                    kind.to_string(),
                                    kind,
                                );
                            }
                        });
                    ui.end_row();
                    ui.label("Tags");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.release.tags).desired_width(360.0),
                    );
                    ui.end_row();
                    ui.label(format!("(from: {})", TAGS.join(", ")));
                    ui.end_row();
                    ui.label("Homepage (https)");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.release.homepage)
                            .desired_width(360.0),
                    );
                    ui.end_row();
                    ui.label("Download URLs (one per line, https)");
                    ui.add(
                        egui::TextEdit::multiline(&mut state.release.urls)
                            .desired_width(360.0)
                            .desired_rows(2),
                    );
                    ui.end_row();
                    ui.label("Requires OpenForce");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.release.requires_openforce)
                            .desired_width(120.0),
                    );
                    ui.end_row();
                    ui.label("Changelog");
                    ui.add(
                        egui::TextEdit::multiline(&mut state.release.changelog)
                            .desired_width(360.0)
                            .desired_rows(2),
                    );
                    ui.end_row();
                });
        });

    if let Some((_, report)) = state.report.as_ref() {
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("package-findings")
            .max_height(260.0)
            .show(ui, |ui| {
                if report.findings.is_empty() {
                    ui.label("No findings: the mod is ready to export.");
                }
                // A publish's findings grow with the mod; the rest wait in the report (EDAUD-45).
                const MAX_FINDINGS: usize = 200;
                let (shown, hidden) = match report.findings.get(..MAX_FINDINGS) {
                    Some(shown) if report.findings.len() > MAX_FINDINGS => {
                        (shown, report.findings.len() - MAX_FINDINGS)
                    }
                    _ => (&report.findings[..], 0usize),
                };
                for finding in shown {
                    let color = match finding.severity {
                        Severity::Error => crate::ui::style::EMBER_FORGE.error,
                        Severity::Warning => crate::ui::style::EMBER_FORGE.warn,
                        Severity::Info => crate::ui::style::EMBER_FORGE.blue,
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(color, finding.severity.label());
                        ui.label(RichText::new(&finding.subject).monospace());
                        ui.label(&finding.message);
                    });
                }
                if hidden > 0 {
                    ui.label(
                        RichText::new(format!(
                            "… {} more finding{}: the report holds them all",
                            hidden,
                            crate::ui::widgets::plural_suffix(hidden)
                        ))
                        .weak()
                        .small(),
                    );
                }
            });
    }

    ui.separator();
    egui::CollapsingHeader::new("Campaign (listed in Custom Campaigns)")
        .id_salt("package-campaign")
        .show(ui, |ui| {
            ui.label("Fill this in when the mod adds maps to a campaign of its own. It writes campaign.json in the mod folder; the maps go in map\\<folder>\\.");
            egui::Grid::new("package-campaign-fields").num_columns(2).show(ui, |ui| {
                for (label, field) in [
                    ("Name", &mut state.campaign.name),
                    ("Author", &mut state.campaign.author),
                    ("Description", &mut state.campaign.description),
                    ("Map folder", &mut state.campaign.folder),
                    ("First map", &mut state.campaign.start_map),
                ] {
                    ui.label(label);
                    ui.add(crate::ui::widgets::line_edit(field).desired_width(360.0));
                    ui.end_row();
                }
            });
            if ui.button("Write campaign.json").clicked() {
                state.write_campaign(project);
            }
        });

    ui.separator();
    ui.heading("Install a package");
    ui.horizontal(|ui| {
        ui.label("Package (.ofpak):");
        crate::ui::dialog::path_row(
            ui,
            &mut state.install_file_text,
            "the .ofpak file",
            360.0,
            crate::ui::dialog::Pick::File(crate::ui::dialog::PACKAGES),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Into mods folder:");
        crate::ui::dialog::path_row(
            ui,
            &mut state.install_dir_text,
            "the folder with mods.json",
            360.0,
            crate::ui::dialog::Pick::Folder,
        );
        if ui.button("Install").clicked() {
            state.install();
        }
    });
    ui.horizontal(|ui| {
        ui.label("Campaign maps into:");
        crate::ui::dialog::path_row(
            ui,
            &mut state.campaigns_dir_text,
            "empty = Documents\\OpenForce\\campaigns",
            360.0,
            crate::ui::dialog::Pick::Folder,
        );
    });
}

/// The last message of the panel (an error in red, a success in green).
fn show_message(ui: &mut egui::Ui, state: &PackageState) {
    if let Some((failed, text)) = state.message.as_ref() {
        ui.add_space(4.0);
        let color = if *failed {
            crate::ui::style::EMBER_FORGE.error
        } else {
            crate::ui::style::EMBER_FORGE.ok
        };
        ui.colored_label(color, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The panel draws headless over a fresh state, with a mods folder and a message set, twice.
    #[test]
    fn the_panel_draws_headless() {
        let mut state = PackageState::new();
        state.set_mods_root(Some(PathBuf::from("target/none")));
        state.message = Some((true, "check: 1 error, 0 warnings".to_string()));
        let context = egui::Context::default();
        for _ in 0..2 {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                show(ui, &mut state, Path::new("target/none/demo.sfedit"), None);
            });
            output.textures_delta.clear();
        }
    }

    /// EDAUD-46: the publish runs off the UI thread — the job is running right after the
    /// click, and the panel applies the finished package.
    #[test]
    fn a_publish_runs_off_the_ui_thread() {
        // A minimal exportable mod (the export tests' fixture).
        let root = std::env::temp_dir().join(format!("package-publish-bg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("src");
        std::fs::create_dir_all(src.join("texture")).expect("dir");
        std::fs::create_dir_all(src.join("script")).expect("dir");
        let project = crate::project::Project {
            mod_id: "demo".to_string(),
            display_name: "Demo".to_string(),
            version: "1.0.0".to_string(),
            ..crate::project::Project::new()
        };
        let project_file = src.join("demo.sfedit");
        std::fs::write(&project_file, project.to_json().expect("json")).expect("write");
        std::fs::write(
            src.join("sfmod.json"),
            br#"{"id":"demo","name":"Demo","version":"1.0.0"}"#,
        )
        .expect("write");
        std::fs::write(src.join("texture").join("a.dds"), [0u8, 1, 2, 3, 255]).expect("write");
        std::fs::write(src.join("script").join("a.lua"), b"local a = 1\n").expect("write");

        let mods = root.join("install").join("mods");
        std::fs::create_dir_all(&mods).expect("mods");
        let mut state = PackageState::default();
        state.publish(&project_file, &mods);
        assert!(
            state.publish_job().is_some(),
            "the publish's job is running; the window is not blocked"
        );
        for _ in 0..600 {
            state.follow_publish();
            if state.publish_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(state.publish_job().is_none(), "the publish is applied");
        let (_, message) = state.message.expect("a message");
        assert!(message.contains("published"), "{message}");
        assert!(mods.join("demo.ofpak").is_file(), "{message}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// EDAUD-46 review: a publish whose thread dies without a result (a panic included) is
    /// never mistaken for one still running — the job is cleared and the section says why.
    #[test]
    fn a_panicking_publish_clears_its_job_and_says_so() {
        let mut state = PackageState {
            publish_job: Some(crate::background::Job::start(
                "Publishing the package",
                |_: &_| -> Result<Exported, String> {
                    panic!("the publish blew up");
                },
            )),
            ..PackageState::default()
        };
        for _ in 0..500 {
            state.follow_publish();
            if state.publish_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.publish_job().is_none(), "the failed slot is cleared");
        assert!(state.publish_cancel.is_none(), "no flag outlives the job");
        let (is_error, text) = state.message.expect("the section says why");
        assert!(is_error);
        assert!(text.contains("the publish failed"), "{text}");
        assert!(text.contains("panic"), "{text}");
    }

    /// EDAUD-46 review: a second publish while one runs is refused — the first thread still
    /// owns the target's write, and its flag and job stay untouched.
    #[test]
    fn a_second_publish_is_refused_while_one_runs() {
        let mut state = PackageState {
            publish_job: Some(crate::background::Job::start(
                "Publishing the package",
                |_: &_| -> Result<Exported, String> {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    Err("the first publish's own end".to_string())
                },
            )),
            ..PackageState::default()
        };
        state.publish(Path::new("Z:/no-such/demo.sfedit"), Path::new("Z:/mods"));
        let (is_error, text) = state.message.as_ref().expect("the refusal is said");
        assert!(is_error);
        assert!(text.contains("already running"), "{text}");
        assert!(state.publish_job().is_some(), "the first publish owns on");
        assert!(
            state.publish_cancel.is_none(),
            "the refused publish raised no second flag"
        );
        // Cancel it and the section is free again.
        state.cancel_publish();
        std::thread::sleep(std::time::Duration::from_millis(300));
        state.follow_publish();
        assert!(
            state.publish_job().is_none(),
            "the cancelled slot is cleared"
        );
    }
}
