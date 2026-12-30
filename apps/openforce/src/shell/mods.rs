// SPDX-License-Identifier: GPL-3.0-or-later
//! The Mods page (MOD-OPT-01): the active mods and the options their `sfmod.json` offers, opened
//! by the Mods button of the settings page (main menu or game), edited on a screen of its own
//! and stored as `Mods.<id>.<key>` in the settings file.

use super::*;
use serde_json::json;
use sf_ui::modspage::{ModsEntry, ModsEvent, ModsPanel, OptionRow, RowKind};
use sf_ui::options_mods::{OptionSpec, SectionSpec};

/// A planned mod's manifest, read through [`sf_mod::ModFiles`] so a folder and an `.ofpak` package
/// answer alike (MOD-OPT-01). The setup installs the restored-content mod as
/// `<install>/mods/restored-content.ofpak`; reading `<directory>/sfmod.json` directly found no
/// manifest for a package, so its options were invisible in the settings. `ModFiles::open` reads
/// the package's index, not its payload, so this is cheap.
fn mod_manifest(directory: &std::path::Path) -> Option<sf_mod::ModManifest> {
    sf_mod::ModFiles::open(directory)
        .ok()
        .and_then(|files| files.manifest().ok().flatten())
}

/// Whether any active mod of the install offers an option (the settings page's Mods tab then lists
/// its rows; MOD-OPT-01).
pub(super) fn install_offers_mod_options(install: &std::path::Path) -> bool {
    let root = sf_mod::mods_root(install);
    let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) else {
        return false;
    };
    plan.mods
        .iter()
        .any(|m| mod_manifest(&m.directory).is_some_and(|man| !man.options.is_empty()))
}

/// The name the Mods page shows for a planned mod. When the mods folder holds another copy of
/// the same id (the editor's folder beside the published `.ofpak`), exactly one is mounted
/// (`sf_mod::Inventory`) and the title says which copy is not used.
fn mod_title(inventory: &sf_mod::Inventory, m: &sf_mod::PlannedMod) -> String {
    let shadowed = inventory
        .get(&m.id)
        .map(|e| e.shadowed.as_slice())
        .unwrap_or_default();
    match shadowed.first() {
        Some(other) => format!(
            "{} ({} is not used)",
            m.name,
            other
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| other.display().to_string())
        ),
        None => m.name.clone(),
    }
}

/// The page: its widget tree keeps the drawn picture (UI-TREE-12).
pub(super) struct ModsUi {
    pub(super) panel: ModsPanel,
}

impl Shell {
    /// The texture source probe (`texture_source.<stem>`): whether the run's mod set serves
    /// the texture, and under which path. The mods are mounted alone (no paks), so a key that
    /// VFS serves is a mod's own file, which the renderer's VFS serves over the install
    /// (MOD-02-42, MOD-02-56).
    pub(crate) fn texture_source_probe(&self, stem: &str) -> serde_json::Value {
        let root = sf_mod::mods_root(&self.options.install);
        let set = sf_mod::ModSet::resolve(&root);
        let mut mods = sf_io::vfs::Vfs::new();
        let _ = set.mount(&mut mods);
        let hit = ["ktx2", "dds", "tga"].iter().find_map(|ext| {
            let path = format!("texture/{stem}.{ext}");
            mods.read_virtual(&path).is_ok().then_some(path)
        });
        json!({
            "path": hit.clone().unwrap_or_default(),
            "source": if hit.is_some() { "mod" } else { "install" },
        })
    }

    /// The mounted mod sources, for the scenario probe: `(id, path under the mods root, is a
    /// package)` in load order. The merge (`sf_mod::Inventory`) already dropped every second
    /// copy of an id, so the list has exactly one entry per mod id.
    pub(crate) fn mod_sources_probe(&self) -> Vec<(String, String, bool)> {
        let root = sf_mod::mods_root(&self.options.install);
        let inventory = sf_mod::Inventory::read(&root).unwrap_or_default();
        inventory
            .entries
            .iter()
            .map(|e| {
                let path = e
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&e.path)
                    .to_string_lossy()
                    .replace('\\', "/");
                (e.id.clone(), path, e.package)
            })
            .collect()
    }

    /// The active mods as the settings' Mods tab shows them: one section per mod, in load order,
    /// with its name, version and one option per row (a one-line label and the description its
    /// tooltip shows; MOD-OPT-01).
    pub(super) fn mod_sections(&self) -> Vec<SectionSpec> {
        let root = sf_mod::mods_root(&self.options.install);
        let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) else {
            return Vec::new();
        };
        let inventory = sf_mod::Inventory::read(&root).unwrap_or_default();
        plan.mods
            .iter()
            .map(|m| SectionSpec {
                id: m.id.clone(),
                name: mod_title(&inventory, m),
                version: m.version.to_string(),
                options: mod_manifest(&m.directory)
                    .map(|man| man.options)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|o| {
                        let (_section, key) = o.setting_key(&m.id);
                        let kind = match &o.kind {
                            sf_mod::OptionKind::Bool => RowKind::Bool,
                            sf_mod::OptionKind::Int { min, max } => RowKind::Int {
                                min: *min,
                                max: *max,
                            },
                            sf_mod::OptionKind::Choice(c) => RowKind::Choice(c.clone()),
                        };
                        OptionSpec {
                            key,
                            label: o.label.clone(),
                            description: o.description.clone(),
                            kind,
                            default: o.default,
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    /// The active mods with their options and the values now stored, in load order.
    pub(crate) fn mod_entries(&self) -> Vec<ModsEntry> {
        let root = sf_mod::mods_root(&self.options.install);
        let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) else {
            return Vec::new();
        };
        let inventory = sf_mod::Inventory::read(&root).unwrap_or_default();
        plan.mods
            .iter()
            .map(|m| {
                let manifest = mod_manifest(&m.directory);
                let options = manifest
                    .map(|man| man.options)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|o| {
                        let (section, key) = o.setting_key(&m.id);
                        let value = o.clamp(self.settings.int(section, &key, o.default));
                        let kind = match &o.kind {
                            sf_mod::OptionKind::Bool => RowKind::Bool,
                            sf_mod::OptionKind::Int { min, max } => RowKind::Int {
                                min: *min,
                                max: *max,
                            },
                            sf_mod::OptionKind::Choice(c) => RowKind::Choice(c.clone()),
                        };
                        OptionRow {
                            key,
                            label: o.label.clone(),
                            kind,
                            value,
                            default: o.default,
                        }
                    })
                    .collect();
                ModsEntry {
                    id: m.id.clone(),
                    name: mod_title(&inventory, m),
                    version: m.version.to_string(),
                    options,
                    legacy: inventory.get(&m.id).map(|e| e.legacy).unwrap_or(false),
                }
            })
            .collect()
    }

    /// The ids of the active mods that count towards the set's identity under the values now in
    /// the settings file (not the boot snapshot, so a value switched on the Mods tab counts at
    /// once). A scenario probe uses it to show that a switch set on the page makes a packaged mod
    /// count (MOD-OPT-01).
    pub(crate) fn mods_counted_ids(&self) -> Vec<String> {
        let mut set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install));
        for (key, value) in super::settings::stored_mod_options(&self.settings.to_text()) {
            if let Some((id, option)) = key.split_once('.') {
                set = set.with_option(id, option, value);
            }
        }
        set.counted_ids()
    }

    /// The settings page's Mods button: show the page; closing it returns to where it came from.
    pub(super) fn open_mods(&mut self) {
        let entries = self.mod_entries();
        let mut loader = self.asset_loader();
        match ModsPanel::new(&mut loader, entries) {
            Ok(panel) => {
                self.mods_return = self.phase;
                self.mods_ui = Some(ModsUi { panel });
                self.enter(Phase::Mods);
            }
            Err(e) => self.note(format!("cannot build the Mods page: {e}")),
        }
    }

    /// The page as a window-sized image.
    pub(super) fn mods_image(
        &mut self,
        view: Viewport,
    ) -> R<std::sync::Arc<sf_render::gpu::Frame>> {
        let Some((_, fonts)) = self.ui_fonts.as_ref() else {
            return Err(err(ErrorKind::Schema, "no screen fonts"));
        };
        let Some(ui) = self.mods_ui.as_mut() else {
            return Err(err(ErrorKind::Schema, "no Mods page"));
        };
        ui.panel.image(fonts, view)
    }

    pub(super) fn mods_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let (x, y) = view
            .to_canvas(self.cursor.0 as i32, self.cursor.1 as i32)
            .unwrap_or((-1, -1));
        let mut event = None;
        if let Some(ui) = self.mods_ui.as_mut() {
            event = ui.panel.pointer(x, y, pressed);
        }
        self.mods_event(event);
    }

    pub(super) fn mods_key(&mut self, key: LiveKey) {
        let event = match key {
            LiveKey::Escape => self.mods_ui.as_mut().and_then(|ui| ui.panel.key(false)),
            LiveKey::Enter => self.mods_ui.as_mut().and_then(|ui| ui.panel.key(true)),
            _ => None,
        };
        self.mods_event(event);
    }

    pub(super) fn mods_wheel(&mut self, notches: f32) {
        if let Some(ui) = self.mods_ui.as_mut() {
            ui.panel.wheel(-(notches.round() as i32));
        }
    }

    fn mods_event(&mut self, event: Option<ModsEvent>) {
        let Some(event) = event else {
            return;
        };
        if let ModsEvent::Accepted(values) = event {
            let mut settings = self.settings.clone();
            for (key, value) in values {
                settings.set("Mods", &key, value);
            }
            self.note("mods: options accepted");
            self.accept_settings(settings);
        }
        self.mods_ui = None;
        self.enter(self.mods_return);
    }
}

// ---------------------------------------------------------------- MODREPO L5: hot-add, apply banner, LAN warning

/// The hot-add watcher (MODREPO-01-121, -125..-133): the state.json serial last seen and the
/// mounted set the next classification compares against.
#[derive(Default)]
pub(super) struct HotMods {
    pub serial: u64,
    pub running_ids: Vec<String>,
    last_poll: Option<std::time::Instant>,
    base_paths: Vec<String>,
    base_loaded: bool,
    /// The last classification's reason (`hot` or the restart rule).
    pub last_verdict: String,
    /// The ids hot-added in this session.
    pub added: Vec<String>,
    /// The newest hot-added campaign's name, for the "New campaign available" banner.
    pub new_campaign: Option<String>,
    /// The last action of the LAN warning screen (`fix-mods`, `join-anyway`, `back`).
    pub lan_action: String,
    /// Frames left before "Fix mods in setup" quits the game (MODREPO-01-142).
    pub quit_countdown: Option<u32>,
}

/// The LAN mod warning screen and the host's data its "Fix mods in setup" writes into
/// `handover.json` (owner 2026-12-20, MODREPO-01-141, -142).
pub(super) struct LanModsUi {
    pub panel: sf_ui::lanmods::LanModsPanel,
    pub host_name: String,
    pub host_address: String,
    pub return_address: String,
    pub target_set_hash: String,
    pub host_mods: Vec<sf_mod::handover::HandoverMod>,
}

/// Recover an interrupted mod transaction at boot (MODREPO-01-88) and return the notes to attach
/// to the boot's `ModSet::notes()`. Only a present journal is touched, so a run whose mods root
/// has no `.repo` writes nothing there.
pub(super) fn recover_mods_at_boot(root: &std::path::Path) -> Vec<String> {
    let journal = sf_mod::repo_dir(root).join(sf_mod::txn::JOURNAL_NAME);
    if !journal.is_file() {
        return Vec::new();
    }
    match sf_mod::txn::recover(root) {
        Ok(report) if report.found => {
            let mut notes = Vec::new();
            if report.committed_only {
                notes.push(
                    "the last mod change was interrupted after its commit and has been finished"
                        .to_string(),
                );
            } else {
                notes.push(format!(
                    "the last mod change was interrupted and has been undone ({} step(s))",
                    report.undone_steps
                ));
            }
            notes.extend(report.notes);
            notes
        }
        Ok(_) => Vec::new(),
        Err(e) => vec![format!(
            "the last mod change could not be undone; the journal is kept for recovery: {e}"
        )],
    }
}

/// Parse 64 lower-case hex digits into a 32-byte SHA-256 (`None` on any other spelling).
fn parse_sha256_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let pair = bytes.get(i * 2..i * 2 + 2)?;
        let pair = std::str::from_utf8(pair).ok()?;
        *slot = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().max(1))
        .unwrap_or(1)
}

fn copy_dir_all(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("cannot create {}: {e}", dst.display()))?;
    let entries =
        std::fs::read_dir(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)
                .map_err(|e| format!("cannot copy {} to {}: {e}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

/// Collect the file names inside base archives and the map/sfsf tree for the shadowing check
/// (MODREPO-01-129); names are normalised with `/` separators.
fn collect_base_paths(install: &std::path::Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let pak_dir = install.join("pak");
    if let Ok(entries) = std::fs::read_dir(&pak_dir) {
        let mut paks: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
            .collect();
        paks.sort();
        for path in paks {
            if let Ok(archive) = sf_pack::Archive::open(&path) {
                out.extend(archive.entries().iter().map(|e| e.name.clone()));
            }
        }
    }
    let base_ofpak = install.join("base.ofpak");
    if base_ofpak.is_file() {
        if let Ok(archive) = sf_pack::Archive::open(&base_ofpak) {
            out.extend(archive.entries().iter().map(|e| e.name.clone()));
        }
    }
    fn walk(dir: &std::path::Path, rel: &str, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if entry.path().is_dir() {
                walk(&entry.path(), &path, out);
            } else {
                out.push(path);
            }
        }
    }
    for sub in ["map", "sfsf"] {
        let dir = install.join(sub);
        if dir.is_dir() {
            walk(&dir, sub, &mut out);
        }
    }
    out
}

/// One frame of the "Fix mods in setup" quit delay: `true` when the game should quit now.
fn tick_quit_countdown(countdown: &mut Option<u32>) -> bool {
    let Some(left) = *countdown else {
        return false;
    };
    if left == 0 {
        *countdown = None;
        true
    } else {
        *countdown = Some(left - 1);
        false
    }
}

/// Write `.repo/handover.json` for the LAN warning screen's "Fix mods in setup" (MODREPO-01-142).
#[allow(clippy::too_many_arguments)]
fn write_handover(
    root: &std::path::Path,
    host_name: &str,
    host_address: &str,
    return_address: &str,
    target_set_hash: &str,
    host_mods: &[sf_mod::HandoverMod],
    local_set_hash: &str,
) -> Result<PathBuf, String> {
    let handover = sf_mod::Handover {
        created: now_unix(),
        game_version: env!("CARGO_PKG_VERSION").to_string(),
        reason: sf_mod::handover::HANDOVER_REASON_LAN_MISMATCH.to_string(),
        host: sf_mod::HandoverHost {
            name: host_name.to_string(),
            address: host_address.to_string(),
        },
        target: sf_mod::HandoverTarget {
            set_hash: target_set_hash.to_string(),
            mods: host_mods.to_vec(),
        },
        local_set_hash: local_set_hash.to_string(),
        ret: sf_mod::HandoverReturn {
            action: sf_mod::handover::HANDOVER_RETURN_JOIN.to_string(),
            address: return_address.to_string(),
        },
    };
    sf_mod::Handover::write_atomic(root, &handover)
}

impl Shell {
    /// The mod set with the boot recovery notes attached (MODREPO-01-88): every resolve the
    /// shell makes for identity, options and discovery carries them in `ModSet::notes()`.
    pub(super) fn mods_set(&self) -> sf_mod::ModSet {
        sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install))
            .with_notes(self.mod_set_notes.iter().cloned())
    }

    /// The mod set as a network game plays it: with the option values the next map load reads
    /// (MODREPO-01-162).
    fn lan_mod_set(&self) -> sf_mod::ModSet {
        let current = super::settings::stored_mod_options(&self.settings.to_text());
        self.mods_set().with_current_options(&current)
    }

    /// The gameplay mod-set identity folded for the LAN handshake (MODREPO-01-138, -160).
    pub(super) fn mods_gameplay_identity(&self) -> u64 {
        sf_net::lobby::fold_mod_hash(&self.lan_mod_set().gameplay_hash())
    }

    /// The gameplay `ModList` this install sends as a host (MODREPO-01-139, -160): only mods
    /// that can change gameplay, with sha256/repo from `.repo/state.json` when the mod has a row,
    /// and their options (MODREPO-01-162).
    pub(super) fn mod_list_data(&self) -> sf_net::proto::ModListData {
        let set = self.lan_mod_set();
        let root = sf_mod::mods_root(&self.options.install);
        let state = sf_mod::RepoState::load(&root).unwrap_or_default();
        let entries = set
            .lan_mods()
            .into_iter()
            .map(|m| {
                let row = state.get(&m.id);
                let sha256 = row.and_then(|r| parse_sha256_hex(&r.sha256));
                let repo = row
                    .and_then(|r| r.repo.as_ref())
                    .map(|r| sf_net::proto::ModListRepo {
                        id: r.id.clone(),
                        root_fingerprint: r.root_fingerprint.clone(),
                        url: r.url.clone(),
                    });
                sf_net::proto::ModListEntry {
                    id: m.id,
                    version: m.version,
                    mod_hash: sf_net::lobby::fold_mod_hash(&m.mod_hash),
                    sha256,
                    repo,
                    inert: m.inert,
                    options: m.options,
                }
            })
            .collect();
        sf_net::proto::ModListData {
            set_hash: sf_net::lobby::fold_mod_hash(&set.gameplay_hash()),
            entries,
        }
    }

    /// The state the scenario probes read for MODREPO L5 (`mods_runtime.*`).
    pub(crate) fn mods_runtime_probe(&self) -> serde_json::Value {
        let root = sf_mod::mods_root(&self.options.install);
        let handover = sf_mod::Handover::load(&root).ok().map(|h| {
            serde_json::json!({
                "format": sf_mod::handover::HANDOVER_FORMAT,
                "reason": h.reason,
                "host_name": h.host.name,
                "host_address": h.host.address,
                "target_set_hash": h.target.set_hash,
                "target_mods": h.target.mods.iter().map(|m| json!({
                    "id": m.id,
                    "version": m.version.to_string(),
                    "mod_hash": m.mod_hash,
                    "sha256": m.sha256,
                })).collect::<Vec<_>>(),
                "target_ids": h.target.mods.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
                "local_set_hash": h.local_set_hash,
                "return_action": h.ret.action,
                "return_address": h.ret.address,
            })
        });
        let dryrun = std::env::var_os(crate::pending::DRYRUN_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let (lan_title, lan_warning, lan_lines, lan_buttons) = match self.lanmods.as_ref() {
            Some(ui) => (
                ui.panel.title().to_string(),
                ui.panel.warning().to_string(),
                ui.panel.lines().to_vec(),
                ui.panel
                    .tree()
                    .buttons()
                    .filter_map(|b| b.action().map(|a| format!("{a:?}")))
                    .collect::<Vec<_>>(),
            ),
            None => (String::new(), String::new(), Vec::new(), Vec::new()),
        };
        json!({
            "notes": self.mods_set().notes(),
            "identity": format!("{:016x}", self.mods_gameplay_identity()),
            "apply_banner": self.mods_banner().unwrap_or_default(),
            // The strip's canvas rect [left, top, width, height] while a banner shows
            // (MODREPO-BANNER: the free bottom band, inset clear of the corner leaves).
            "apply_banner_rect": self.mods_banner().map(|_| {
                let l = crate::pending::ModsBannerLayout::for_viewport(
                    self.last_viewport.0,
                    self.last_viewport.1,
                );
                json!([l.left, l.top, l.width, l.height])
            }),
            "apply_serial": self.mods_apply.pending().map(|p| p.serial_after),
            "apply_restart": self.mods_apply.pending().map(|p| p.restart),
            "setup_dryrun": dryrun,
            "handover": handover,
            "hot_running": self.hot.running_ids,
            "hot_added": self.hot.added,
            "hot_verdict": self.hot.last_verdict,
            "new_campaign": self.hot.new_campaign,
            "lan_warning": self.lanmods.is_some(),
            "lan_title": lan_title,
            "lan_warning_text": lan_warning,
            "lan_lines": lan_lines,
            "lan_buttons": lan_buttons,
            "lan_action": self.hot.lan_action,
            "quit_scheduled": self.hot.quit_countdown.is_some(),
        })
    }

    /// The LAN warning screen's tree, for the scenario's `click button <Action>`.
    pub(crate) fn lanmods_tree(&self) -> Option<&sf_ui::tree::Tree<sf_ui::lanmods::LanModsAction>> {
        self.lanmods.as_ref().map(|ui| ui.panel.tree())
    }

    /// Recover a crashed transaction and resolve the boot set with its notes (called at the
    /// start of [`Shell::boot`], before any `ModSet::resolve`).
    pub(super) fn recover_mods_on_boot(&mut self, install: &std::path::Path) {
        let root = sf_mod::mods_root(install);
        let notes = recover_mods_at_boot(&root);
        let set = sf_mod::ModSet::resolve(&root).with_notes(notes);
        for note in set.notes() {
            if note.contains("interrupted") || note.contains("recovery") {
                self.note(format!("mods: {note}"));
            }
        }
        self.mod_set_notes = set.notes().to_vec();
        self.hot.running_ids = set.ids();
        self.hot.serial = sf_mod::RepoState::load(&root)
            .map(|s| s.serial)
            .unwrap_or(0);
        self.mods_apply = crate::pending::ModsApply::start(root);
    }

    /// Start the setup programme at the browser or the handover flow (MODREPO-01-124, -142,
    /// -150). `OPENFORCE_SETUP_DRYRUN=<file>` records the command line instead.
    pub(super) fn launch_setup(&mut self, args: &[&str]) -> bool {
        let install = self.options.install.clone();
        let mut full: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        full.push("--location".to_string());
        full.push(install.display().to_string());
        match crate::pending::run_setup(&install, &full) {
            Ok(()) => {
                self.note(format!("setup: {}", full.join(" ")));
                true
            }
            Err(e) => {
                self.note(format!("setup: {e}"));
                self.menu_notice = Some(e);
                false
            }
        }
    }

    /// The poll of the apply marker and the hot-add watcher; called every frame.
    pub(super) fn poll_mods_runtime(&mut self) {
        self.mods_apply.poll();
        if matches!(
            self.phase,
            Phase::MainMenu | Phase::PreGame | Phase::FreeGame
        ) {
            let root = sf_mod::mods_root(&self.options.install);
            self.poll_hot(&root);
        }
        self.sync_lobby_mod_warning();
        if tick_quit_countdown(&mut self.hot.quit_countdown) {
            self.exit = true;
            self.enter(Phase::Quit);
        }
    }

    /// Poll the state.json serial at most every 2 s (MODREPO-01-121).
    fn poll_hot(&mut self, root: &std::path::Path) {
        if self
            .hot
            .last_poll
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(2))
        {
            return;
        }
        self.hot.last_poll = Some(std::time::Instant::now());
        self.check_hot_add(root);
    }

    /// Check the mods root right now (a scenario fixture changed it mid-run).
    pub(super) fn poll_mods_now(&mut self) {
        self.mods_apply.poll_now();
        let root = sf_mod::mods_root(&self.options.install);
        self.hot.last_poll = Some(std::time::Instant::now());
        self.check_hot_add(&root);
        self.sync_lobby_mod_warning();
    }

    /// Re-run `sf_mod::apply::classify` after the state serial changed (MODREPO-01-121,
    /// -125..-133): hot additions mount additively and refresh the campaign and map lists;
    /// everything else is a restart change and stays unmounted.
    fn check_hot_add(&mut self, root: &std::path::Path) {
        let state = sf_mod::RepoState::load(root).unwrap_or_default();
        if state.serial == self.hot.serial {
            return;
        }
        self.hot.serial = state.serial;
        let current = sf_mod::ModSet::resolve(root);
        let current_ids = current.ids();
        let inventory = sf_mod::Inventory::read(root).unwrap_or_default();
        // Added mods: the loaded set's new ids, plus new inventory sources (a campaign or
        // overhaul package is played from the menu, not listed as a mod of the set).
        let mut added: Vec<String> = Vec::new();
        for id in &current_ids {
            if !self.hot.running_ids.contains(id) && !added.contains(id) {
                added.push(id.clone());
            }
        }
        for entry in &inventory.entries {
            if !self.hot.running_ids.contains(&entry.id)
                && !current_ids.contains(&entry.id)
                && !added.contains(&entry.id)
            {
                added.push(entry.id.clone());
            }
        }
        // Reorder or removal of an existing mod: a non-install operation makes it a restart.
        let common_running: Vec<&String> = self
            .hot
            .running_ids
            .iter()
            .filter(|id| current_ids.contains(id))
            .collect();
        let common_current: Vec<&String> = current_ids
            .iter()
            .filter(|id| self.hot.running_ids.contains(id))
            .collect();
        let reordered = common_running != common_current;
        let mut plan: Vec<sf_mod::TxnOp> = Vec::new();
        let zero_sha = "0".repeat(64);
        for id in &added {
            let to_sha256 = state
                .get(id)
                .map(|r| r.sha256.clone())
                .filter(|s| s.len() == 64)
                .unwrap_or_else(|| zero_sha.clone());
            plan.push(sf_mod::TxnOp {
                op: sf_mod::TxnOpKind::Install,
                id: id.clone(),
                from_sha256: None,
                to_sha256: Some(to_sha256),
            });
        }
        if reordered {
            if let Some(id) = common_running.first() {
                plan.push(sf_mod::TxnOp {
                    op: sf_mod::TxnOpKind::Update,
                    id: (*id).clone(),
                    from_sha256: Some(zero_sha.clone()),
                    to_sha256: Some("1".repeat(64)),
                });
            }
        }
        for id in &self.hot.running_ids {
            if !current_ids.contains(id) && !added.contains(id) {
                plan.push(sf_mod::TxnOp {
                    op: sf_mod::TxnOpKind::Remove,
                    id: id.clone(),
                    from_sha256: Some(zero_sha.clone()),
                    to_sha256: None,
                });
            }
        }
        // Candidates: the manifest facts and file list of every added mod.
        let load_plan = sf_mod::LoadPlan::build(root).ok().and_then(|r| r.ok());
        let mut candidates: Vec<sf_mod::HotCandidate> = Vec::new();
        let mut campaign_name: Option<String> = None;
        for id in &added {
            let directory = inventory.get(id).map(|e| e.path.clone()).or_else(|| {
                load_plan
                    .as_ref()
                    .and_then(|p| p.directory_of(id).map(Path::to_path_buf))
            });
            let Some(directory) = directory else {
                self.hot.last_verdict = format!("restart: \"{id}\" has no source folder");
                return;
            };
            let files = sf_mod::ModFiles::open(&directory)
                .and_then(|f| f.all_files())
                .unwrap_or_default();
            let manifest = mod_manifest(&directory);
            let kind = manifest.as_ref().map(|m| m.kind).unwrap_or_default();
            let depends = manifest
                .as_ref()
                .map(|m| m.depends.iter().map(|d| d.id.clone()).collect())
                .unwrap_or_default();
            let looks_campaign = kind == sf_mod::ModKind::Campaign
                || files.iter().any(|f| {
                    let lower = f.replace('\\', "/").to_lowercase();
                    lower == "campaign.json" || lower.starts_with("sfsf/campaigns/")
                });
            if looks_campaign {
                campaign_name = Some(
                    manifest
                        .as_ref()
                        .map(|m| m.name.clone())
                        .unwrap_or_else(|| id.clone()),
                );
            }
            candidates.push(sf_mod::HotCandidate {
                id: id.clone(),
                kind,
                files,
                depends,
            });
        }
        if !self.hot.base_loaded {
            self.hot.base_paths = collect_base_paths(&self.options.install);
            self.hot.base_loaded = true;
        }
        let mut existing = self.hot.base_paths.clone();
        for entry in &inventory.entries {
            if self.hot.running_ids.contains(&entry.id) {
                if let Ok(files) = sf_mod::ModFiles::open(&entry.path).and_then(|f| f.all_files()) {
                    existing.extend(files);
                }
            }
        }
        let lan_active =
            self.lobby.is_some() || self.game.as_ref().is_some_and(|g| g.mp().is_some());
        let context = sf_mod::HotContext {
            mounted_ids: self.hot.running_ids.clone(),
            existing_paths: existing,
            lan_active,
        };
        let verdict = sf_mod::apply::classify(&plan, &candidates, &context);
        match verdict {
            sf_mod::HotVerdict::Hot => {
                self.hot.last_verdict = "hot".to_string();
                let mut running = current_ids.clone();
                for id in &added {
                    if !running.contains(id) {
                        running.push(id.clone());
                    }
                }
                self.hot.running_ids = running;
                self.hot.added.extend(added.iter().cloned());
                self.note(format!("mods: hot-added {}", added.join(", ")));
                if let Some(name) = campaign_name {
                    self.hot.new_campaign = Some(name.clone());
                    self.mods_apply.set_hot_notice(sf_ui::own_text::tr_with(
                        "New campaign available: {}",
                        &name,
                    ));
                }
                self.refresh_mods_views();
            }
            sf_mod::HotVerdict::Restart(reason) => {
                self.hot.last_verdict = format!("restart: {reason}");
                self.note(format!("mods: change needs a restart ({reason})"));
            }
        }
    }

    /// After a hot-add: rebuild the open Custom Campaigns list and the free-game map list
    /// without a restart (MODREPO-01-121, -133).
    fn refresh_mods_views(&mut self) {
        sf_ui::options_mods::set_sections(&self.mod_sections());
        if self.custom_ui.is_some() {
            self.custom_ui = None;
            self.warm_custom = None;
            self.open_custom_in_line();
        }
        if self.phase == Phase::FreeGame && self.free_ui.is_some() {
            self.free_maps.clear();
            self.free_map_dirs.clear();
            let _ = self.open_free_game();
        }
    }

    /// The mod apply banner's line, when one is shown.
    pub(crate) fn mods_banner(&self) -> Option<String> {
        self.mods_apply.banner()
    }

    /// A press on the mod apply banner (MODREPO-01-122, -123): Later hides it for the session;
    /// Restart now writes `restart: true`, starts the setup helper and quits at the main menu.
    pub(super) fn mods_banner_press(&mut self) -> bool {
        if self.mods_apply.banner().is_none() {
            return false;
        }
        let layout = crate::pending::ModsBannerLayout::for_viewport(
            self.last_viewport.0,
            self.last_viewport.1,
        );
        match layout.hit(self.cursor.0 as i32, self.cursor.1 as i32) {
            None => false,
            Some(crate::pending::ModsBannerButton::None) => true,
            Some(crate::pending::ModsBannerButton::Later) => {
                self.mods_apply.dismiss();
                self.mods_banner_cache = None;
                self.note("mods: apply banner dismissed for this session".to_string());
                true
            }
            Some(crate::pending::ModsBannerButton::RestartNow) => {
                if self.mods_apply.is_hot_notice() {
                    return true;
                }
                let install = self.options.install.clone();
                match self.mods_apply.restart_now(&install) {
                    Ok(()) => {
                        self.note("mods: restart now: the setup applies the change and restarts");
                        if self.phase == Phase::MainMenu {
                            self.exit = true;
                            self.enter(Phase::Quit);
                        }
                    }
                    Err(e) => {
                        self.note(format!("mods: restart now: {e}"));
                        self.menu_notice = Some(e);
                    }
                }
                true
            }
        }
    }

    // ----- the LAN mod warning screen (MODREPO-01-141; owner 2026-12-20) -----------------------

    fn sf_modlist_to_lan(list: &sf_net::proto::ModListData) -> sf_ui::lanmods::LanModList {
        sf_ui::lanmods::LanModList {
            set_hash: format!("{:016x}", list.set_hash),
            mods: list
                .entries
                .iter()
                .map(|e| sf_ui::lanmods::LanMod {
                    id: e.id.clone(),
                    version: e.version.clone(),
                    mod_hash: format!("{:016x}", e.mod_hash),
                    sha256: e
                        .sha256
                        .map(|s| s.iter().map(|b| format!("{b:02x}")).collect()),
                    repo: e.repo.as_ref().map(|r| r.id.clone()),
                    inert: e.inert,
                    options: e.options.clone(),
                })
                .collect(),
        }
    }

    fn local_lan_list(&self) -> sf_ui::lanmods::LanModList {
        let set = self.lan_mod_set();
        sf_ui::lanmods::LanModList {
            set_hash: format!(
                "{:016x}",
                sf_net::lobby::fold_mod_hash(&set.gameplay_hash())
            ),
            mods: set
                .lan_mods()
                .into_iter()
                .map(|m| sf_ui::lanmods::LanMod {
                    id: m.id,
                    version: m.version,
                    mod_hash: m.mod_hash,
                    sha256: None,
                    repo: None,
                    inert: m.inert,
                    options: m.options,
                })
                .collect(),
        }
    }

    /// One differing option as a line: the mod, the option's label and both values. The names come
    /// from the mod installed here; an option it does not know keeps its key and its number.
    fn option_line(d: &sf_ui::lanmods::OptionDiff, installed: &[ModsEntry]) -> String {
        let entry = installed.iter().find(|e| e.id == d.mod_id);
        let full = format!("{}.{}", d.mod_id, d.key);
        let row = entry.and_then(|e| e.options.iter().find(|o| o.key == full));
        let shown = |value: Option<i32>| match (value, row) {
            (None, _) => sf_ui::own_text::tr(sf_ui::lanmods::OPTION_UNKNOWN),
            (Some(value), Some(row)) => {
                let text = ModsPanel::value_text(&OptionRow {
                    value,
                    ..row.clone()
                });
                if text.is_empty() {
                    value.to_string()
                } else {
                    text
                }
            }
            (Some(value), None) => value.to_string(),
        };
        format!(
            "  {}: {}: host {}, yours {}",
            entry.map_or(d.mod_id.as_str(), |e| e.name.as_str()),
            row.map_or(d.key.as_str(), |r| r.label.as_str()),
            shown(d.host),
            shown(d.local)
        )
    }

    fn lan_mods_texts(
        diff: &sf_ui::lanmods::ModDiff,
        installed: &[ModsEntry],
    ) -> sf_ui::lanmods::LanModsTexts {
        use sf_ui::own_text::tr;
        let mut lines: Vec<String> = Vec::new();
        if diff.matches() {
            lines.push(tr("Your mods already match the host's."));
        }
        if !diff.missing.is_empty() {
            lines.push(tr("Missing"));
            for m in &diff.missing {
                if m.sha256.is_none() {
                    lines.push(format!(
                        "  {} {} — {}",
                        m.id,
                        m.version,
                        tr("Not available: ask the host for it")
                    ));
                } else {
                    lines.push(format!("  {} {}", m.id, m.version));
                }
            }
        }
        if !diff.other_version.is_empty() {
            lines.push(tr("Other version"));
            for (host, local) in &diff.other_version {
                lines.push(format!(
                    "  {}: host {}, yours {}",
                    host.id, host.version, local.version
                ));
            }
        }
        if !diff.extra.is_empty() {
            lines.push(tr("Extra (will be switched off)"));
            for m in &diff.extra {
                lines.push(format!("  {} {}", m.id, m.version));
            }
        }
        if diff.order_differs {
            lines.push(tr("Order differs"));
        }
        let hint = !diff.options.is_empty();
        if hint {
            lines.push(tr(sf_ui::lanmods::OPTIONS_DIFFER));
            lines.extend(diff.options.iter().map(|d| Self::option_line(d, installed)));
        }
        // The way out stays on the page however many lines there are, and a list without options
        // still says how many lines were left out.
        let room = sf_ui::lanmods::MAX_LINES - usize::from(hint);
        if lines.len() > room {
            let more = lines.len() - (room - 1);
            lines.truncate(room - 1);
            lines.push(sf_ui::own_text::tr_with(
                sf_ui::custom::AND_MORE,
                &more.to_string(),
            ));
        }
        if hint {
            lines.push(tr(sf_ui::lanmods::OPTIONS_HINT));
        }
        sf_ui::lanmods::LanModsTexts {
            title: tr("The host plays with other mods"),
            warning: tr("The game may go out of sync."),
            lines,
        }
    }

    fn handover_mods(list: &sf_net::proto::ModListData) -> Vec<sf_mod::HandoverMod> {
        // The setup installs what counts; a mod that changes nothing here is no target, and a
        // session layer (an overhaul, a campaign) is started, not installed for a join.
        list.entries
            .iter()
            .filter(|e| !e.inert && !e.id.contains(':'))
            .filter_map(|e| {
                let version = sf_mod::ModVersion::parse(&e.version)?;
                Some(sf_mod::HandoverMod {
                    id: e.id.clone(),
                    version,
                    mod_hash: format!("{:016x}", e.mod_hash),
                    sha256: e
                        .sha256
                        .map(|s| s.iter().map(|b| format!("{b:02x}")).collect()),
                    repo: e.repo.as_ref().and_then(|r| {
                        let repo = sf_mod::RepoRef {
                            id: r.id.clone(),
                            root_fingerprint: r.root_fingerprint.clone(),
                            url: r.url.clone(),
                        };
                        repo.validate().ok().map(|()| repo)
                    }),
                })
            })
            .collect()
    }

    /// Open the LAN mod warning screen for the host's `ModList` (MODREPO-01-141; owner
    /// 2026-12-20). The game's lobby path and the scenario fixture both come through here.
    pub(super) fn show_lan_mismatch(
        &mut self,
        host_name: &str,
        host_address: &str,
        return_address: &str,
        host_list: &sf_net::proto::ModListData,
    ) -> Result<(), String> {
        let local = self.local_lan_list();
        let host_lan = Self::sf_modlist_to_lan(host_list);
        let diff = sf_ui::lanmods::diff(&host_lan, &local);
        let texts = Self::lan_mods_texts(&diff, &self.mod_entries());
        let mut loader = self.asset_loader();
        let panel =
            sf_ui::lanmods::LanModsPanel::new(&mut loader, &texts).map_err(|e| e.to_string())?;
        self.lanmods = Some(LanModsUi {
            panel,
            host_name: host_name.to_string(),
            host_address: host_address.to_string(),
            return_address: return_address.to_string(),
            target_set_hash: host_lan.set_hash,
            host_mods: Self::handover_mods(host_list),
        });
        self.note(format!(
            "LAN: mod warning: host {host_name} ({host_address}), {} missing, {} other version, {} extra, {} options",
            diff.missing.len(),
            diff.other_version.len(),
            diff.extra.len(),
            diff.options.len()
        ));
        for d in &diff.options {
            let side = |v: Option<i32>| v.map_or("unknown".to_string(), |v| v.to_string());
            self.note(format!(
                "LAN: mod option {}.{}: host {}, yours {}",
                d.mod_id,
                d.key,
                side(d.host),
                side(d.local)
            ));
        }
        Ok(())
    }

    /// Build the warning screen when the lobby received the host's `ModList` after a `Mods`
    /// warning (owner 2026-12-20).
    pub(super) fn sync_lobby_mod_warning(&mut self) {
        if self.lanmods.is_some() {
            return;
        }
        let data = {
            let Some(lobby) = self.lobby.as_ref() else {
                return;
            };
            if !matches!(
                lobby.client.refusal,
                Some((sf_net::proto::Refusal::Mods, _))
            ) {
                return;
            }
            let Some(list) = lobby.client.mod_list.clone() else {
                return;
            };
            let address = lobby.join_addr.map(|a| a.to_string()).unwrap_or_default();
            (lobby.host_name.clone(), address.clone(), address, list)
        };
        let (host, host_addr, ret_addr, list) = data;
        if let Err(e) = self.show_lan_mismatch(&host, &host_addr, &ret_addr, &list) {
            self.note(format!("LAN: cannot build the mod warning screen: {e}"));
            self.lanmods = None;
            // Avoid rebuilding every frame on a broken asset source.
            self.hot.lan_action = "screen-failed".to_string();
        }
    }

    pub(super) fn lanmods_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let (x, y) = view
            .to_canvas(self.cursor.0 as i32, self.cursor.1 as i32)
            .unwrap_or((-1, -1));
        let action = self
            .lanmods
            .as_mut()
            .and_then(|ui| ui.panel.pointer(x, y, pressed));
        if let Some(action) = action {
            self.lanmods_act(action);
        }
    }

    pub(super) fn lanmods_key(&mut self, key: LiveKey) {
        if key == LiveKey::Escape {
            self.lanmods_act(sf_ui::lanmods::LanModsAction::Back);
        }
    }

    pub(super) fn lanmods_act(&mut self, action: sf_ui::lanmods::LanModsAction) {
        use sf_ui::lanmods::LanModsAction;
        match action {
            LanModsAction::FixMods => self.fix_mods_in_setup(),
            LanModsAction::JoinAnyway => {
                self.hot.lan_action = "join-anyway".to_string();
                self.lanmods = None;
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.join_anyway();
                    self.note("LAN: joining anyway; the game may go out of sync");
                } else {
                    self.note("mods: join anyway (fixture)");
                }
            }
            LanModsAction::Back => {
                self.hot.lan_action = "back".to_string();
                self.lanmods = None;
                if self.lobby.is_some() {
                    self.lobby = None;
                    self.note("LAN: back to the join screen");
                }
            }
        }
    }

    /// "Fix mods in setup" (MODREPO-01-142): write `.repo/handover.json` atomically, start
    /// `openforce-setup --mods-handover <path> --location <install> --wait-pid <pid>` detached
    /// and quit the game.
    fn fix_mods_in_setup(&mut self) {
        let Some(ui) = self.lanmods.as_ref() else {
            return;
        };
        let root = sf_mod::mods_root(&self.options.install);
        let local_hash = format!(
            "{:016x}",
            sf_net::lobby::fold_mod_hash(&self.lan_mod_set().gameplay_hash())
        );
        let path = match write_handover(
            &root,
            &ui.host_name,
            &ui.host_address,
            &ui.return_address,
            &ui.target_set_hash,
            &ui.host_mods,
            &local_hash,
        ) {
            Ok(path) => path,
            Err(e) => {
                self.note(format!("mods: cannot write the handover: {e}"));
                return;
            }
        };
        let install = self.options.install.clone();
        let args = vec![
            "--mods-handover".to_string(),
            path.display().to_string(),
            "--location".to_string(),
            install.display().to_string(),
            "--wait-pid".to_string(),
            std::process::id().to_string(),
        ];
        match crate::pending::run_setup(&install, &args) {
            Ok(()) => {
                self.hot.lan_action = "fix-mods".to_string();
                self.lanmods = None;
                self.note(format!("mods: handover written to {}", path.display()));
                // Quit a few frames later so a scenario can read the written handover before
                // the window closes; a real player sees the same immediate quit.
                self.hot.quit_countdown = Some(60);
            }
            Err(e) => {
                self.note(format!("mods: fix mods in setup: {e}"));
                self.menu_notice = Some(e);
            }
        }
    }

    // ----- scenario fixtures (MODREPO-01-121, -141) --------------------------------------------

    /// Scenario fixture (`setup lan_mismatch <fixture>`): open the LAN mod warning screen from a
    /// fixture ModList file (`openforce.modlist.fixture.v1`, owner 2026-12-20).
    pub(crate) fn lan_mismatch_fixture(
        &mut self,
        path: &std::path::Path,
    ) -> Result<String, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{}: not JSON: {e}", path.display()))?;
        let text = |key: &str| -> Result<String, String> {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("{}: no \"{key}\" string", path.display()))
        };
        let host_name = text("host_name")?;
        let host_address = text("host_address")?;
        let return_address = value
            .get("return_address")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| host_address.clone());
        let set_hash_text = text("set_hash")?;
        let set_hash = u64::from_str_radix(set_hash_text.trim(), 16)
            .map_err(|_| format!("{}: bad set_hash", path.display()))?;
        let entries_value = value
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| format!("{}: no \"entries\" array", path.display()))?;
        if entries_value.len() > sf_net::proto::MAX_MODLIST_ENTRIES {
            return Err("too many entries in the fixture ModList".to_string());
        }
        let mut entries = Vec::with_capacity(entries_value.len());
        for entry in entries_value {
            let field = |key: &str| -> Result<&str, String> {
                entry
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| format!("entry has no \"{key}\" string"))
            };
            let id_text = field("id")?.to_string();
            let mod_hash_text = field("mod_hash")?;
            let mod_hash = u64::from_str_radix(mod_hash_text.trim(), 16)
                .map_err(|_| format!("entry {id_text}: bad mod_hash"))?;
            let sha256 = match entry.get("sha256").and_then(serde_json::Value::as_str) {
                None => None,
                Some(hex) => Some(
                    parse_sha256_hex(hex)
                        .ok_or_else(|| "entry sha256 is not 64 hex digits".to_string())?,
                ),
            };
            let repo = entry
                .get("repo")
                .and_then(serde_json::Value::as_object)
                .map(|r| sf_net::proto::ModListRepo {
                    id: r
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    root_fingerprint: r
                        .get("root_fingerprint")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    url: r
                        .get("url")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                });
            let mut options: Vec<(String, i32)> = entry
                .get("options")
                .and_then(serde_json::Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(key, v)| Some((key.clone(), i32::try_from(v.as_i64()?).ok()?)))
                .collect();
            options.sort();
            entries.push(sf_net::proto::ModListEntry {
                id: id_text,
                version: field("version")?.to_string(),
                mod_hash,
                sha256,
                repo,
                inert: entry
                    .get("inert")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                options,
            });
        }
        let list = sf_net::proto::ModListData { set_hash, entries };
        sf_net::proto::validate_modlist(&list)?;
        self.show_lan_mismatch(&host_name, &host_address, &return_address, &list)?;
        Ok(format!(
            "LAN mod warning fixture: host {host_name} ({host_address})"
        ))
    }

    /// Scenario fixture: copy a campaign fixture folder into the mods folder, append it to
    /// `mods.json` and bump `.repo/state.json`'s serial, then run the game's own hot-add
    /// classification (the running game sees the change without a restart).
    pub(crate) fn mods_hotadd_fixture(
        &mut self,
        source: &std::path::Path,
    ) -> Result<String, String> {
        let root = sf_mod::mods_root(&self.options.install);
        let manifest = sf_mod::ModFiles::open(source)
            .map_err(|e| e.to_string())?
            .manifest()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{} has no sfmod.json", source.display()))?;
        let folder = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| manifest.id.clone());
        let mods_dir = root.join("mods");
        std::fs::create_dir_all(&mods_dir)
            .map_err(|e| format!("cannot create {}: {e}", mods_dir.display()))?;
        let dest = mods_dir.join(&folder);
        if dest.is_file() {
            let _ = std::fs::remove_file(&dest);
        } else if dest.exists() {
            let _ = std::fs::remove_dir_all(&dest);
        }
        if source.is_file() {
            std::fs::copy(source, &dest).map_err(|e| {
                format!(
                    "cannot copy {} to {}: {e}",
                    source.display(),
                    dest.display()
                )
            })?;
        } else {
            copy_dir_all(source, &dest)?;
        }
        // A campaign or overhaul is played from the menu, never listed as a mod of the set.
        if !matches!(
            manifest.kind,
            sf_mod::ModKind::Campaign | sf_mod::ModKind::Overhaul
        ) {
            let mut list = sf_mod::LoadList::load(&root)?.unwrap_or_default();
            if !list.entries.iter().any(|e| e.id == manifest.id) {
                list.entries.push(sf_mod::LoadEntry {
                    id: manifest.id.clone(),
                    path: format!("mods/{folder}"),
                    enabled: true,
                });
                list.write_atomic(&root)?;
            }
        }
        let mut state = sf_mod::RepoState::load(&root)?;
        state.serial = state.serial.saturating_add(1);
        state.save(&root)?;
        self.poll_mods_now();
        Ok(format!(
            "mod \"{}\" hot-add fixture: serial {}, verdict {}",
            manifest.id, state.serial, self.hot.last_verdict
        ))
    }

    /// Scenario fixture: undo [`Shell::mods_hotadd_fixture`] so the next run starts from the
    /// clean fixture root (removes the copied folder, empties `mods.json`, serial 0).
    pub(crate) fn mods_hotadd_cleanup(
        &mut self,
        source: &std::path::Path,
    ) -> Result<String, String> {
        let root = sf_mod::mods_root(&self.options.install);
        let folder = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dest = root.join("mods").join(&folder);
        if dest.is_file() {
            std::fs::remove_file(&dest)
                .map_err(|e| format!("cannot remove {}: {e}", dest.display()))?;
        } else if dest.exists() {
            std::fs::remove_dir_all(&dest)
                .map_err(|e| format!("cannot remove {}: {e}", dest.display()))?;
        }
        let list = sf_mod::LoadList::default();
        list.write_atomic(&root)?;
        let state = sf_mod::RepoState::default();
        state.save(&root)?;
        self.hot.serial = 0;
        self.hot.running_ids.clear();
        self.hot.added.clear();
        self.hot.new_campaign = None;
        Ok(format!("mods root reset ({})", root.display()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Generate the scenario fixture (`modload50.scn` points OPENFORCE_MODS_ROOT at it). The
    /// editable folder and the published package carry one id; neither is in the list. Run
    /// before the scenario: `cargo test -p openforce --bin openforce generate_modload50_fixture
    /// -- --ignored`.
    #[test]
    #[ignore = "generator: writes target/modload50/modroot for the scenario"]
    fn generate_modload50_fixture() {
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/modload50/modroot");
        let _ = std::fs::remove_dir_all(&out);
        // The editable folder: version 2, one bool option, a text correction of the main
        // menu's label.
        let folder = out.join("mods").join("editor-mod");
        std::fs::create_dir_all(folder.join("ui/text")).unwrap();
        std::fs::create_dir_all(folder.join("data")).unwrap();
        std::fs::write(folder.join("data/2002.json"), br#"{ "rows": [] }"#).unwrap();
        std::fs::write(
            folder.join("sfmod.json"),
            br#"{ "id": "modload50", "name": "Modload test", "version": "2.0",
                  "options": [ { "key": "folder-copy", "label": "Folder copy", "kind": "bool" } ] }"#,
        )
        .unwrap();
        std::fs::write(
            folder.join("ui/text/own_text.json"),
            br#"{ "format": 1, "texts": { "Custom Campaigns": { "eng": "Custom Campaigns (mod)" } } }"#,
        )
        .unwrap();
        // The published package of the same id: version 1, another option, another correction.
        // It must not be mounted (the folder wins) and not load twice.
        let packed = out.join("mods").join("modload50.ofpak");
        let bytes = sf_mod::package::build(
            "modload50",
            "1.0",
            None,
            vec![
                (
                    "sfmod.json".to_string(),
                    br#"{ "id": "modload50", "name": "Modload test", "version": "1.0",
                          "options": [ { "key": "packed-copy", "label": "Packed copy", "kind": "bool" } ] }"#
                        .to_vec(),
                ),
                (
                    "ui/text/own_text.json".to_string(),
                    br#"{ "format": 1, "texts": { "Custom Campaigns": { "eng": "Custom Campaigns (pack)" } } }"#
                        .to_vec(),
                ),
            ],
        )
        .unwrap();
        std::fs::write(&packed, bytes).unwrap();
        // Neither is listed: the folder loads by itself and the package stays unmounted.
        std::fs::write(out.join("mods.json"), br#"{ "mods": [] }"#).unwrap();
        println!("wrote {}", out.display());
    }

    /// The Mods button (the page) is offered exactly when an active mod has options - an
    /// unpacked folder mod included.
    #[test]
    fn a_folder_mod_with_options_offers_the_mods_button() {
        let root = std::env::temp_dir().join(format!("openforce-modsbtn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let plain = root.join("mods").join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join("sfmod.json"), br#"{ "id": "plain" }"#).unwrap();
        assert!(!install_offers_mod_options(&root), "no options, no button");
        let with = root.join("mods").join("editor-mod");
        std::fs::create_dir_all(&with).unwrap();
        std::fs::write(
            with.join("sfmod.json"),
            br#"{ "id": "with", "options": [ { "key": "a", "label": "A" } ] }"#,
        )
        .unwrap();
        assert!(install_offers_mod_options(&root), "the folder's options");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Generator for the MODREPO L5 scenario fixtures (run with `--ignored`, or by the suite's
    /// `# prepare` when a fixture root is missing).
    #[test]
    #[ignore = "generator: writes target/modrepo fixtures for the modsget/modadd/modwarning scenarios"]
    fn generate_modrepo_l5_fixtures() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/modrepo");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // mods_apply_banner: a mods root whose prepared marker waits.
        let pending = base.join("pending_root");
        std::fs::create_dir_all(&pending).unwrap();
        std::fs::write(pending.join("mods.json"), br#"{ "mods": [] }"#).unwrap();
        let marker = sf_mod::PendingApply {
            created: 1,
            restart: false,
            actions: vec![sf_mod::PendingAction {
                id: "demo_campaign".to_string(),
                op: sf_mod::TxnOpKind::Install,
                version: sf_mod::ModVersion::parse("1.0.0"),
                hot: true,
            }],
            serial_after: 1,
        };
        sf_mod::PendingApply::write_atomic(&pending, &marker).unwrap();

        // mods_hotadd: a clean root and a campaign package fixture copied into it mid-run.
        let hot_root = base.join("hotadd_root");
        std::fs::create_dir_all(&hot_root).unwrap();
        sf_mod::LoadList::default().write_atomic(&hot_root).unwrap();
        sf_mod::RepoState::default().save(&hot_root).unwrap();
        let src_dir = base.join("hotadd_src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let campaign_files = vec![
            (
                "sfmod.json".to_string(),
                br#"{ "id": "alpha_campaign", "name": "Hot Add Campaign", "version": "1.0.0", "kind": "campaign" }"#
                    .to_vec(),
            ),
            (
                "campaign.json".to_string(),
                br#"{ "name": "Hot Add Campaign", "author": "OpenForce tests", "description": "A hot-added campaign", "campaign_folder": "alpha", "start_map": "alpha_start" }"#
                    .to_vec(),
            ),
            (
                "map/alpha/alpha_start.map".to_string(),
                b"stub".to_vec(),
            ),
        ];
        let pack = sf_mod::package::build("alpha_campaign", "1.0.0", None, campaign_files)
            .expect("the campaign package builds");
        std::fs::write(src_dir.join("alpha_campaign.ofpak"), pack).unwrap();
        // The dry-run files the setup-launch scenarios name exist before the prepare check.
        std::fs::write(base.join("modsget_dryrun.txt"), b"").unwrap();
        std::fs::write(base.join("lan_dryrun.txt"), b"").unwrap();

        // lan_mods_refused: a local gameplay set and a host ModList that differs from it.
        let lan_root = base.join("lan_warning_root");
        std::fs::create_dir_all(lan_root.join("mods/my_gameplay/script")).unwrap();
        std::fs::create_dir_all(lan_root.join("mods/demo_campaign/script")).unwrap();
        sf_mod::LoadList {
            entries: vec![
                sf_mod::LoadEntry {
                    id: "my_gameplay".to_string(),
                    path: "mods/my_gameplay".to_string(),
                    enabled: true,
                },
                sf_mod::LoadEntry {
                    id: "demo_campaign".to_string(),
                    path: "mods/demo_campaign".to_string(),
                    enabled: true,
                },
            ],
        }
        .write_atomic(&lan_root)
        .unwrap();
        std::fs::write(
            lan_root.join("mods/my_gameplay/sfmod.json"),
            br#"{ "id": "my_gameplay", "name": "My Gameplay Mod", "version": "1.0.0", "kind": "mod" }"#,
        )
        .unwrap();
        std::fs::write(
            lan_root.join("mods/my_gameplay/script/init.lua"),
            b"-- local",
        )
        .unwrap();
        std::fs::write(
            lan_root.join("mods/demo_campaign/sfmod.json"),
            br#"{ "id": "demo_campaign", "name": "Demo Campaign", "version": "1.1.0", "kind": "mod" }"#,
        )
        .unwrap();
        std::fs::write(
            lan_root.join("mods/demo_campaign/script/init.lua"),
            b"-- older",
        )
        .unwrap();
        let sha = "a".repeat(64);
        let host = serde_json::json!({
            "host_name": "Test Host",
            "host_address": "192.168.1.20:4711",
            "return_address": "192.168.1.20:4711",
            "set_hash": "00000000000000aa",
            "entries": [
                {
                    "id": "demo_campaign",
                    "version": "1.2.0",
                    "mod_hash": "1111111111111111",
                    "sha256": sha,
                    "repo": null
                },
                {
                    "id": "host_only_local",
                    "version": "1.0.0",
                    "mod_hash": "2222222222222222",
                    "sha256": null,
                    "repo": null
                }
            ]
        });
        std::fs::write(
            base.join("lan_mismatch.json"),
            serde_json::to_string_pretty(&host).unwrap(),
        )
        .unwrap();
        println!("wrote {}", base.display());
    }

    /// MODREPO-01-88: boot with a stale journal recovers the files and puts the note into
    /// `ModSet::notes()`.
    #[test]
    fn modrepo_01_88_boot_recovery_undoes_stale_journal_and_notes_it() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/modrepo_unit/recovery");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".repo")).unwrap();
        std::fs::write(root.join("mods.json"), br#"{ "mods": [] }"#).unwrap();
        let old = std::fs::read(root.join("mods.json")).unwrap();
        let journal = sf_mod::Journal {
            created: 1,
            plan: Vec::new(),
            steps: Vec::new(),
            committed: false,
            mods_json_backup: Some(old.iter().map(|b| format!("{b:02x}")).collect::<String>()),
            state_backup: None,
        };
        std::fs::write(
            sf_mod::Journal::path_for(&root),
            journal.to_json().as_bytes(),
        )
        .unwrap();
        std::fs::write(root.join("mods.json"), br#"{ "mods": [ { "id": "x" } ] }"#).unwrap();
        let notes = recover_mods_at_boot(&root);
        assert!(notes.iter().any(|n| n.contains("undone")), "{notes:?}");
        assert_eq!(std::fs::read(root.join("mods.json")).unwrap(), old);
        assert!(!sf_mod::Journal::path_for(&root).exists());
        let set = sf_mod::ModSet::resolve(&root).with_notes(notes);
        assert!(
            set.notes().iter().any(|n| n.contains("undone")),
            "{:?}",
            set.notes()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// MODREPO-01-142: "Fix mods in setup" writes the handover file from the host's gameplay mod
    /// list; the setup can read it back with the exact target entries.
    #[test]
    fn modrepo_01_142_fix_mods_writes_the_handover_file() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/modrepo_unit/handover");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let host_list = sf_net::proto::ModListData {
            set_hash: 0xaa,
            entries: vec![sf_net::proto::ModListEntry {
                id: "core_lib".into(),
                version: "0.4.0".into(),
                mod_hash: 0x1111_2222_3333_4444,
                sha256: Some([0xAB; 32]),
                repo: Some(sf_net::proto::ModListRepo {
                    id: "openforce-community".into(),
                    root_fingerprint: "cd".repeat(32),
                    url: "https://example.org/index/".into(),
                }),
                inert: false,
                options: Vec::new(),
            }],
        };
        let mods = Shell::handover_mods(&host_list);
        let path = write_handover(
            &root,
            "Test Host",
            "192.168.1.20:4711",
            "192.168.1.20:4711",
            "00000000000000aa",
            &mods,
            "00000000000000bb",
        )
        .unwrap();
        assert_eq!(path, sf_mod::Handover::path_for(&root));
        let read = sf_mod::Handover::load(&root).unwrap();
        assert_eq!(read.reason, "lan-mismatch");
        assert_eq!(read.host.name, "Test Host");
        assert_eq!(read.host.address, "192.168.1.20:4711");
        assert_eq!(read.target.set_hash, "00000000000000aa");
        assert_eq!(read.target.mods.len(), 1);
        let first = read
            .target
            .mods
            .first()
            .ok_or("the handover carries no mod")
            .unwrap();
        assert_eq!(first.id, "core_lib");
        assert_eq!(first.version.to_string(), "0.4.0");
        assert_eq!(first.mod_hash, "1111222233334444");
        assert_eq!(first.sha256.as_deref(), Some("ab".repeat(32).as_str()));
        assert_eq!(read.local_set_hash, "00000000000000bb");
        assert_eq!(read.ret.action, "join");
        assert_eq!(read.ret.address, "192.168.1.20:4711");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// MODREPO-01-162: the warning's line names the mod, the option and both values as the Mods page
    /// shows them; an option this install does not know keeps its key, and the way out stays on the
    /// page however many options differ.
    #[test]
    fn modrepo_01_162_the_warning_names_mod_option_and_both_values() {
        let installed = vec![ModsEntry {
            id: "restored-content".into(),
            name: "Restored Content".into(),
            version: "1".into(),
            options: vec![OptionRow {
                key: "restored-content.versus-solo".into(),
                label: "Play versus maps solo".into(),
                kind: RowKind::Bool,
                value: 0,
                default: 0,
            }],
            legacy: false,
        }];
        let differ = |key: &str, host, local| sf_ui::lanmods::OptionDiff {
            mod_id: "restored-content".into(),
            key: key.into(),
            host,
            local,
        };
        let diff = sf_ui::lanmods::ModDiff {
            options: vec![
                differ("versus-solo", Some(1), Some(0)),
                differ("later", Some(3), None),
            ],
            ..Default::default()
        };
        let texts = Shell::lan_mods_texts(&diff, &installed);
        assert_eq!(
            texts.lines.get(1..3).unwrap_or_default(),
            [
                "  Restored Content: Play versus maps solo: host On, yours Off",
                "  Restored Content: later: host 3, yours unknown",
            ]
        );

        let many = sf_ui::lanmods::ModDiff {
            options: (0..30)
                .map(|i| differ(&format!("o{i:02}"), Some(1), Some(0)))
                .collect(),
            ..Default::default()
        };
        let texts = Shell::lan_mods_texts(&many, &installed);
        assert_eq!(texts.lines.len(), sf_ui::lanmods::MAX_LINES);
        assert_eq!(
            texts.lines.last(),
            Some(&sf_ui::own_text::tr(sf_ui::lanmods::OPTIONS_HINT))
        );
        // Twelve of the thirty are shown under the heading, before "more" and the way out.
        assert!(texts.lines.iter().any(|l| l.contains("18")), "{texts:?}");

        // Without an option difference the list is capped too, with the "and N more" line.
        let missing = sf_ui::lanmods::ModDiff {
            missing: (0..16)
                .map(|i| sf_ui::lanmods::LanMod {
                    id: format!("m{i:02}"),
                    version: "1.0".into(),
                    mod_hash: "0123456789abcdef".into(),
                    sha256: Some("ab".repeat(32)),
                    repo: None,
                    inert: false,
                    options: Vec::new(),
                })
                .collect(),
            ..Default::default()
        };
        let texts = Shell::lan_mods_texts(&missing, &installed);
        assert_eq!(texts.lines.len(), sf_ui::lanmods::MAX_LINES);
        let more = sf_ui::own_text::tr_with(sf_ui::custom::AND_MORE, "3");
        assert_eq!(texts.lines.last(), Some(&more), "{texts:?}");
    }

    /// MODREPO-01-140 and -162: a real overhaul's layer list, its manifest id 64 bytes long and
    /// an override package named with a blank, an umlaut and `#`, is sent through the protocol
    /// and received again whole. One odd file name never keeps the list from being sent.
    #[test]
    fn modrepo_01_140_a_real_overhaul_layer_list_is_sent_and_received() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/modrepo_unit/overhaul_layer_list");
        let _ = std::fs::remove_dir_all(&root);
        let id = "a".repeat(64);
        let variant = root.join("mods").join("Big Overhaul");
        std::fs::create_dir_all(variant.join("game/data")).unwrap();
        std::fs::create_dir_all(variant.join("overrides")).unwrap();
        let manifest =
            format!(r#"{{"id":"{id}","name":"Big Overhaul","version":"2.0","kind":"overhaul"}}"#);
        std::fs::write(variant.join("sfmod.json"), manifest).unwrap();
        std::fs::write(variant.join("game/data/GameData.cff"), b"db").unwrap();
        std::fs::write(variant.join("overrides/Über Pak #1.ofpak"), b"pak").unwrap();
        let set = sf_mod::ModSet::resolve_session(&root, Some(&id), None);
        let mods = set.lan_mods();
        assert_eq!(mods.len(), 2, "{:?}", set.notes());
        let entries: Vec<sf_net::proto::ModListEntry> = mods
            .into_iter()
            .map(|m| sf_net::proto::ModListEntry {
                id: m.id,
                version: m.version,
                mod_hash: sf_net::lobby::fold_mod_hash(&m.mod_hash),
                sha256: None,
                repo: None,
                inert: m.inert,
                options: m.options,
            })
            .collect();
        assert_eq!(
            entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
            vec![
                format!("overhaul:{id}"),
                format!("overhaul:{id}#Über Pak #1"),
            ]
        );
        let list = sf_net::proto::ModListData {
            set_hash: sf_net::lobby::fold_mod_hash(&set.gameplay_hash()),
            entries,
        };
        let frames =
            sf_net::proto::encode_modlist_frames(&list).expect("the host sends the overhaul list");
        let mut assembly = sf_net::proto::ModListAssembly::new();
        let mut received = None;
        for frame in &frames {
            let message = sf_net::proto::decode(frame).expect("the joiner decodes the frame");
            if let Some(whole) = assembly.push(&message).expect("the joiner assembles it") {
                received = Some(whole);
            }
        }
        assert!(!frames.is_empty() && received.as_ref() == Some(&list));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The "Fix mods in setup" quit delay: schedules the quit, then fires once after the delay.
    #[test]
    fn fix_mods_quit_countdown_fires_after_the_delay() {
        let mut countdown = Some(2u32);
        assert!(!tick_quit_countdown(&mut countdown));
        assert_eq!(countdown, Some(1));
        assert!(!tick_quit_countdown(&mut countdown));
        assert_eq!(countdown, Some(0));
        assert!(tick_quit_countdown(&mut countdown));
        assert_eq!(countdown, None);
        assert!(!tick_quit_countdown(&mut countdown));
    }
}
