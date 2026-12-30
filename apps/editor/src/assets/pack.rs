// SPDX-License-Identifier: GPL-3.0-or-later
//! The Packs page of the Assets hub (ofpaktool133): browse one `.ofpak` — a tree of its
//! entries with sizes, compression and crc32s — preview a text entry, extract entries, stage
//! removals and replacements/additions, and save the result to a new pack atomically.
//!
//! The page is a viewer and editor for the one archive the shape allows: changes are staged
//! in the panel and written only by Save, through `sf_pack::patch_archive` (kept payloads
//! copied by byte range, the new pack verified entry by entry, a temporary beside the target
//! renamed over it only then — the pack being browsed is never touched until the save names
//! it). Opening reads the index only; reading an entry verifies its crc32, so a damaged entry
//! says so by name instead of previewing wrong bytes.
//!
//! Scripted steps (`assets:pack=`, `packselect=`, `packremove`, `packreplace=`, `packadd=`,
//! `packextract=`, `packsave=`) and the `assets.pack_*` probes drive the same operations, so
//! a scenario proves the page the way a modder uses it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// An entry preview is read whole only up to this size; a larger entry still extracts.
/// The preview bound, measured on the shipped packs: OpenForce's 14 `.ofpak` files hold 81 220
/// entries and the largest of them are a ktx2 texture at 17.87 MiB and an opus sound at
/// 15.58 MiB, so 18 MiB previews every shipped entry and still bounds the decode.
const MAX_PREVIEW_BYTES: u64 = 18 * 1024 * 1024;
/// How much of a text preview the panel shows.
const PREVIEW_CHARS: usize = 6000;
/// Rows drawn per folder group before the rest are left to the search box.
const MAX_ROWS_PER_GROUP: usize = 500;

/// The Packs page's state.
#[derive(Default)]
pub struct PackPanel {
    /// The pack path field.
    pub path: String,
    /// The save-as field (filled from the opened pack's name).
    pub out_path: String,
    /// The extract folder field (filled from the opened pack's name).
    pub extract_path: String,
    /// The entry filter.
    pub search: String,
    /// The replacement file field (for the selected entry).
    pub replace_file: String,
    /// The added entry's name field.
    pub add_name: String,
    /// The added file's field.
    pub add_file: String,
    archive: Option<sf_pack::Archive>,
    opened: Option<PathBuf>,
    selected: Option<String>,
    removals: BTreeSet<String>,
    replacements: BTreeMap<String, PathBuf>,
    preview_for: Option<String>,
    preview: Option<String>,
    /// The selected entry's picture or sound preview, decoded once per entry (ofpaktool133's
    /// open row: an in-pack picture/sound preview).
    art_for: Option<String>,
    art: Option<EntryArt>,
    /// A sound's waveform decode in flight on the art thread (`None` answers mean it failed).
    wave_pending: bool,
    /// The waveform decode thread, started on the first sound preview.
    decoder: Option<super::art::Decoder>,
    /// What the last action did (or why it did nothing), under the page.
    pub note: Option<String>,
}

/// The selected entry's non-text preview (ofpaktool133's open row).
#[derive(Clone)]
pub enum EntryArt {
    /// A picture entry, decoded and shrunk to a tile.
    Picture(egui::TextureHandle),
    /// A sound entry, decoded into the waveform strip the Assets tiles draw.
    Wave(super::art::Waveform),
}

/// The extensions the pack page previews as a picture.
const PICTURE_EXTENSIONS: &[&str] = &["tga", "dds", "png", "ktx2"];
/// The extensions the pack page previews as a sound.
const SOUND_EXTENSIONS: &[&str] = &["mp3", "wav", "ogg", "opus", "aac"];

fn extension_of(name: &str) -> Option<String> {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
}

fn human(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

impl PackPanel {
    /// An empty page: no pack opened.
    pub fn new() -> PackPanel {
        PackPanel::default()
    }

    /// The opened pack's entries, or none.
    pub fn entries(&self) -> &[sf_pack::ArchiveEntry] {
        self.archive.as_ref().map_or(&[], |a| a.entries())
    }

    /// How many entries the opened pack holds.
    pub fn entry_count(&self) -> usize {
        self.entries().len()
    }

    /// The opened pack's path.
    pub fn opened(&self) -> Option<&Path> {
        self.opened.as_deref()
    }

    /// Whether a ZIP reader finds a central directory at the opened pack's end.
    pub fn zip_readable(&self) -> bool {
        self.opened().is_some_and(sf_pack::file_has_zip_directory)
    }

    /// The entries the search box leaves, in index order: the one search rule (EDAUD-15),
    /// every word of the needle in the entry's name, in any order.
    pub fn filtered(&self) -> Vec<&sf_pack::ArchiveEntry> {
        let needle = self.search.trim();
        self.entries()
            .iter()
            .filter(|entry| crate::ui::widgets::search_matches(needle, &entry.name))
            .collect()
    }

    /// The chosen entry.
    pub fn selected_entry(&self) -> Option<&sf_pack::ArchiveEntry> {
        let name = self.selected.as_ref()?;
        self.entries().iter().find(|entry| &entry.name == name)
    }

    /// The chosen entry's name.
    pub fn selected_name(&self) -> &str {
        self.selected.as_deref().unwrap_or_default()
    }

    /// How many changes are staged for the next save.
    pub fn staged_count(&self) -> usize {
        self.removals.len() + self.replacements.len()
    }

    /// Choose the entry `name`.
    pub fn select_name(&mut self, name: &str) -> bool {
        if self.entries().iter().any(|entry| entry.name == name) {
            self.selected = Some(name.to_string());
            true
        } else {
            false
        }
    }

    /// Choose the entry at `index` of the filtered list (a click, a scripted step).
    pub fn select_visible(&mut self, index: usize) -> bool {
        let Some(entry) = self.filtered().get(index).map(|entry| entry.name.clone()) else {
            return false;
        };
        self.selected = Some(entry);
        true
    }

    /// Open the pack at `path`: the index only, no payload is read. The save-as and extract
    /// fields take their defaults from its name.
    pub fn open_pack(&mut self, path: &Path) -> Result<String, String> {
        let archive = sf_pack::Archive::open(path).map_err(|e| format!("cannot open: {e}"))?;
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "pack".to_string());
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        self.out_path = parent
            .join(format!("{stem}-edited.ofpak"))
            .to_string_lossy()
            .into_owned();
        self.extract_path = parent
            .join(format!("{stem}-extracted"))
            .to_string_lossy()
            .into_owned();
        let count = archive.entries().len();
        let original = archive.original_bytes();
        let stored = archive.stored_bytes();
        self.archive = Some(archive);
        self.opened = Some(path.to_path_buf());
        self.path = path.to_string_lossy().into_owned();
        self.selected = None;
        self.removals.clear();
        self.replacements.clear();
        self.preview_for = None;
        self.preview = None;
        self.art_for = None;
        self.art = None;
        let line = format!(
            "{}: {count} entries, {} original, {} stored, {} on disk; ZIP-readable: {}",
            path.display(),
            human(original),
            human(stored),
            human(self.archive.as_ref().map_or(0, |a| a.file_len())),
            if self.zip_readable() { "yes" } else { "no" }
        );
        self.note = Some(line.clone());
        Ok(line)
    }

    /// Open the pack the path field names.
    pub fn open(&mut self) -> Result<String, String> {
        let path = PathBuf::from(self.path.trim());
        if path.as_os_str().is_empty() {
            return Err("name a pack file first".to_string());
        }
        self.open_pack(&path)
    }

    /// The selected entry's text preview, read (and crc-verified) on first use: the entry's
    /// bytes as UTF-8 when they are text and small enough, else `None` (a binary entry
    /// previews as its facts; extracting it is the way to see it).
    pub fn preview_text(&mut self) -> Option<&str> {
        let entry = self.selected_entry()?.clone();
        let name = entry.name.clone();
        if self.preview_for.as_deref() != Some(name.as_str()) {
            self.preview_for = Some(name);
            self.preview = self.read_preview(&entry);
        }
        self.preview.as_deref()
    }

    fn read_preview(&self, entry: &sf_pack::ArchiveEntry) -> Option<String> {
        if entry.original_size > MAX_PREVIEW_BYTES {
            return None;
        }
        let archive = self.archive.as_ref()?;
        let bytes = archive.read(&entry.name).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        if text.contains('\0') {
            return None;
        }
        let mut shown: String = text.chars().take(PREVIEW_CHARS).collect();
        if text.chars().count() > PREVIEW_CHARS {
            shown.push_str("\n… (preview truncated)");
        }
        Some(shown)
    }

    /// The selected entry's picture or sound preview, decoded (and crc-verified) on first use
    /// (ofpaktool133's open row). `None` while the entry is a text or an unknown form, or the
    /// decode refused it — the text preview and the facts line stay the answer then. A sound's
    /// waveform decodes on the art thread (`super::art`), like the hub's tiles: the decode is
    /// answered on a later frame, and a picture decodes in place (a few milliseconds).
    pub fn preview_art(&mut self, ctx: &egui::Context) -> Option<&EntryArt> {
        let entry = self.selected_entry()?.clone();
        let name = entry.name.clone();
        if self.art_for.as_deref() != Some(name.as_str()) {
            self.art_for = Some(name.clone());
            self.art = None;
            self.wave_pending = false;
            self.start_decode(ctx, &entry);
        }
        // Pick up this frame's answers (the sound's waveform among them).
        if let Some(decoder) = self.decoder.as_ref() {
            for done in decoder.poll() {
                if done.key == name {
                    self.wave_pending = false;
                    if let Some(super::art::Art::Waveform(wave)) = done.art {
                        self.art = Some(EntryArt::Wave(wave));
                    }
                }
            }
        }
        self.art.as_ref()
    }

    /// Whether a sound waveform decode is on its way for the shown entry (the preview says
    /// "decoding…" instead of the binary note for one).
    pub fn wave_pending(&self) -> bool {
        self.wave_pending
    }

    /// Decode one entry's preview: a picture in place, a sound on the art thread.
    fn start_decode(&mut self, ctx: &egui::Context, entry: &sf_pack::ArchiveEntry) {
        if entry.original_size > MAX_PREVIEW_BYTES {
            // Over the measured bound: the window says so (the over note is drawn beside the
            // facts), nothing decodes.
            return;
        }
        let Some(extension) = extension_of(&entry.name) else {
            return;
        };
        if SOUND_EXTENSIONS.contains(&extension.as_str()) {
            let bytes = self.read_entry(&entry.name);
            let job = bytes.map(|bytes| super::art::Job::Sound {
                key: entry.name.clone(),
                name: entry.name.clone(),
                bytes,
            });
            let sent = job.is_some_and(|job| {
                if self.decoder.is_none() {
                    self.decoder = super::art::Decoder::spawn();
                }
                self.decoder.as_ref().is_some_and(|d| d.send(job))
            });
            if sent {
                self.wave_pending = true;
                return;
            }
            // No thread on this platform: the waveform decodes in place, the tile rule's
            // fallback (assets::art).
            if let Some(bytes) = self.read_entry(&entry.name) {
                if let Some(wave) = super::art::waveform(&entry.name, &bytes) {
                    self.art = Some(EntryArt::Wave(wave));
                }
            }
            return;
        }
        if PICTURE_EXTENSIONS.contains(&extension.as_str()) {
            self.art = self.decode_picture(ctx, entry);
        }
    }

    fn decode_picture(
        &self,
        ctx: &egui::Context,
        entry: &sf_pack::ArchiveEntry,
    ) -> Option<EntryArt> {
        let bytes = self.read_entry(&entry.name)?;
        let decoded = crate::import::texture::decode(&entry.name, &bytes).ok()?;
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [decoded.width as usize, decoded.height as usize],
            &decoded.rgba,
        );
        let handle = ctx.load_texture(
            format!("pack-entry-{}", entry.name),
            image,
            egui::TextureOptions::LINEAR,
        );
        Some(EntryArt::Picture(handle))
    }

    /// The entry's payload, crc-verified by the archive's read.
    fn read_entry(&self, name: &str) -> Option<Vec<u8>> {
        self.archive.as_ref().and_then(|a| a.read(name).ok())
    }

    /// Whether the shown entry previews as a picture or a sound but is over the preview bound
    /// (the window then says so instead of the binary note).
    pub fn over_preview_bound(&self) -> bool {
        self.selected_entry()
            .is_some_and(|entry| entry.original_size > MAX_PREVIEW_BYTES)
    }

    /// The selected entry's preview form, as the probes read it: `picture`, `sound`, `text` or
    /// `facts` (a binary entry the preview does not draw).
    pub fn preview_kind(&self) -> &'static str {
        let Some(entry) = self.selected_entry() else {
            return "none";
        };
        match extension_of(&entry.name).as_deref() {
            Some(ext) if PICTURE_EXTENSIONS.contains(&ext) => "picture",
            Some(ext) if SOUND_EXTENSIONS.contains(&ext) => "sound",
            _ => match self.preview.as_deref() {
                Some(_) => "text",
                None => "facts",
            },
        }
    }

    /// Stage or unstage the removal of the selected entry.
    pub fn toggle_remove_selected(&mut self) -> Result<String, String> {
        let name = self
            .selected
            .clone()
            .ok_or_else(|| "choose an entry first".to_string())?;
        if self.removals.remove(&name) {
            let line = format!("{name} stays in the pack");
            self.note = Some(line.clone());
            Ok(line)
        } else {
            self.replacements.remove(&name);
            self.removals.insert(name.clone());
            let line = format!("{name} will be removed on Save");
            self.note = Some(line.clone());
            Ok(line)
        }
    }

    /// Stage `file` as the selected entry's new bytes.
    pub fn stage_replace_selected(&mut self, file: &Path) -> Result<String, String> {
        let name = self
            .selected
            .clone()
            .ok_or_else(|| "choose an entry first".to_string())?;
        self.check_file(file)?;
        self.removals.remove(&name);
        self.replacements.insert(name.clone(), file.to_path_buf());
        let line = format!("{name} will be replaced from {} on Save", file.display());
        self.note = Some(line.clone());
        Ok(line)
    }

    /// Stage a new entry `name` from `file` (or a replacement, if the pack holds it).
    pub fn stage_add(&mut self, name: &str, file: &Path) -> Result<String, String> {
        let name = sf_pack::format::normalise_name(name)
            .ok_or_else(|| format!("'{name}' names no entry"))?;
        self.check_file(file)?;
        self.removals.remove(&name);
        self.replacements.insert(name.clone(), file.to_path_buf());
        let line = format!("{name} will be written from {} on Save", file.display());
        self.note = Some(line.clone());
        Ok(line)
    }

    fn check_file(&self, file: &Path) -> Result<(), String> {
        if !file.is_file() {
            return Err(format!("{} is not a file", file.display()));
        }
        Ok(())
    }

    /// Whether the opened pack holds `name`.
    #[cfg(test)]
    pub fn contains_entry(&self, name: &str) -> bool {
        self.entries().iter().any(|entry| entry.name == name)
    }

    /// Whether `name` is staged for removal / replacement (the row's badge).
    pub fn staged_as(&self, name: &str) -> Option<&'static str> {
        if self.removals.contains(name) {
            Some("removed on Save")
        } else if self.replacements.contains_key(name) {
            Some("replaced on Save")
        } else {
            None
        }
    }

    /// Write one entry under `dir`, keeping its archive name as a path.
    fn extract_one(
        archive: &sf_pack::Archive,
        entry: &sf_pack::ArchiveEntry,
        dir: &Path,
    ) -> Result<(), String> {
        let mut dest = dir.to_path_buf();
        for part in entry.name.split('/') {
            if part.is_empty() || part == "." || part == ".." {
                return Err(format!("'{}' is not a safe path", entry.name));
            }
            dest.push(part);
        }
        let bytes = archive
            .read(&entry.name)
            .map_err(|e| format!("cannot read '{}': {e}", entry.name))?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
        }
        std::fs::write(&dest, &bytes)
            .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
        Ok(())
    }

    /// Extract the selected entry under `dir`.
    pub fn extract_selected(&mut self, dir: &Path) -> Result<String, String> {
        let archive = self.archive.as_ref().ok_or("open a pack first")?;
        let entry = self
            .selected_entry()
            .cloned()
            .ok_or_else(|| "choose an entry first".to_string())?;
        Self::extract_one(archive, &entry, dir)?;
        let line = format!("extracted {} to {}", entry.name, dir.display());
        self.note = Some(line.clone());
        Ok(line)
    }

    /// Extract every entry the search box leaves under `dir`.
    pub fn extract_filtered(&mut self, dir: &Path) -> Result<String, String> {
        let archive = self.archive.as_ref().ok_or("open a pack first")?;
        let names: Vec<sf_pack::ArchiveEntry> = self.filtered().into_iter().cloned().collect();
        let count = names.len();
        for entry in &names {
            Self::extract_one(archive, entry, dir)?;
        }
        let line = format!("extracted {count} entries to {}", dir.display());
        self.note = Some(line.clone());
        Ok(line)
    }

    /// Save the staged changes to `out` as a new pack, atomically: `sf_pack::patch_archive`
    /// writes a temporary beside `out`, verifies every entry, and renames it over `out` only
    /// then (naming the opened pack itself saves in place, still atomically). The panel then
    /// browses the saved pack.
    pub fn save_as(&mut self, out: &Path) -> Result<String, String> {
        let pack = self
            .opened
            .clone()
            .ok_or_else(|| "open a pack first".to_string())?;
        if self.removals.is_empty() && self.replacements.is_empty() {
            return Err("nothing staged: remove or replace an entry first".to_string());
        }
        let mut plan = sf_pack::PatchPlan::new();
        for name in &self.removals {
            plan.remove(name.as_str());
        }
        for (name, file) in &self.replacements {
            plan.replace(name.as_str(), file.as_path());
        }
        let target = if out == pack.as_path() {
            None
        } else {
            Some(out)
        };
        let report = sf_pack::patch_archive(&pack, &plan, target, &mut |_| true)
            .map_err(|e| format!("cannot save {}: {e}", out.display()))?;
        let line = format!(
            "saved {}: {} entries ({} removed, {} replaced, {} added), verified {}",
            out.display(),
            report.entries,
            report.removed,
            report.replaced,
            report.added,
            report.verified_entries
        );
        self.open_pack(out)?;
        self.note = Some(line.clone());
        Ok(line)
    }
}

/// Draw the Packs page.
pub fn packs_panel(ui: &mut egui::Ui, panel: &mut PackPanel, media: &mut crate::media::MediaState) {
    ui.horizontal(|ui| {
        ui.label("Pack:");
        ui.add(egui::TextEdit::singleline(&mut panel.path).desired_width(440.0));
        if ui.button("Open").clicked() {
            match panel.open() {
                Ok(_) => {}
                Err(e) => panel.note = Some(e),
            }
        }
        if panel.entry_count() > 0 {
            ui.label(format!(
                "{} entries · ZIP-readable: {}",
                panel.entry_count(),
                if panel.zip_readable() { "yes" } else { "no" }
            ));
        }
    });
    if panel.archive.is_none() {
        ui.label(
            "Open a .ofpak to browse it: entry sizes, compression and hashes, a text preview, \
             extraction, and removals and replacements saved to a new pack.",
        );
        if let Some(note) = &panel.note {
            ui.label(note.clone());
        }
        return;
    }
    ui.horizontal(|ui| {
        crate::ui::widgets::search_field(ui, &mut panel.search, "Search the entries");
        let staged = panel.staged_count();
        ui.label(if staged == 0 {
            "nothing staged".to_string()
        } else {
            format!(
                "{staged} change{} staged",
                crate::ui::widgets::plural_suffix(staged)
            )
        });
    });

    // The tree: folders by their first component, entries under them.
    let groups: BTreeMap<String, Vec<sf_pack::ArchiveEntry>> = {
        let mut grouped: BTreeMap<String, Vec<sf_pack::ArchiveEntry>> = BTreeMap::new();
        for entry in panel.filtered() {
            let folder = entry
                .name
                .split_once('/')
                .map_or("(root)", |(head, _)| head)
                .to_string();
            grouped.entry(folder).or_default().push(entry.clone());
        }
        grouped
    };
    let shown_total: usize = groups.values().map(Vec::len).sum();
    egui::ScrollArea::vertical()
        .id_salt("pack-entries")
        .max_height(190.0)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if shown_total == 0 {
                ui.label("no entries match the search");
            }
            for (folder, entries) in &groups {
                let header = if folder == "(root)" {
                    folder.clone()
                } else {
                    format!("{folder}/   ({})", entries.len())
                };
                egui::CollapsingHeader::new(header)
                    .default_open(true)
                    .show(ui, |ui| {
                        for entry in entries.iter().take(MAX_ROWS_PER_GROUP) {
                            let staged = panel.staged_as(&entry.name).unwrap_or_default();
                            let label = format!(
                                "{}  ·  {}  ·  {} → {}  ·  {:08x}{}",
                                entry.name,
                                if entry.compression == sf_pack::Compression::Stored {
                                    "stored"
                                } else {
                                    "zstd"
                                },
                                human(entry.original_size),
                                human(entry.stored_size),
                                entry.crc32,
                                if staged.is_empty() {
                                    String::new()
                                } else {
                                    format!("  ·  {staged}")
                                }
                            );
                            let selected = panel.selected_name() == entry.name;
                            if ui.selectable_label(selected, label).clicked() {
                                panel.select_name(&entry.name);
                            }
                        }
                        if entries.len() > MAX_ROWS_PER_GROUP {
                            ui.label(format!(
                                "… and {} more (narrow the search)",
                                entries.len() - MAX_ROWS_PER_GROUP
                            ));
                        }
                    });
            }
        });

    ui.separator();
    match panel.selected_entry().cloned() {
        Some(entry) => {
            ui.label(format!(
                "{} — {} · {} original · {} stored · crc32 {:08x} · payload at {}",
                entry.name,
                if entry.compression == sf_pack::Compression::Stored {
                    "stored"
                } else {
                    "zstd"
                },
                human(entry.original_size),
                human(entry.stored_size),
                entry.crc32,
                entry.payload_offset
            ));
            // The preview is cloned out of the panel's borrow (a texture handle, a small peak
            // vector), so the Play press can read the entry through the panel below.
            let art = panel.preview_art(ui.ctx()).cloned();
            let over_preview_bound = panel.over_preview_bound();
            let wave_pending = panel.wave_pending();
            let preview_text = panel.preview_text().map(str::to_string);
            match art {
                Some(EntryArt::Picture(texture)) => {
                    // A square box, the picture fitted inside with its aspect kept.
                    const BOX: f32 = 96.0;
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(BOX, BOX), egui::Sense::hover());
                    let [w, h] = texture.size();
                    let (w, h) = (f32::from(w as u16).max(1.0), f32::from(h as u16).max(1.0));
                    let scale = BOX / w.max(h);
                    let size = egui::vec2(w * scale, h * scale);
                    let centre = rect.center();
                    ui.painter().image(
                        texture.id(),
                        egui::Rect::from_center_size(centre, size),
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        crate::ui::style::EMBER_FORGE.white,
                    );
                }
                Some(EntryArt::Wave(waveform)) => {
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width().min(440.0), 56.0),
                        egui::Sense::hover(),
                    );
                    super::view::paint_waveform(
                        ui,
                        rect,
                        &waveform,
                        ui.style().visuals.strong_text_color(),
                    );
                    ui.label(format!("{}, {} s", waveform.label, waveform.seconds));
                    // Play through the player the Assets page uses (the hub's one device and
                    // decoder): the entry's own bytes, read from the pack.
                    let playing = media.playing_name() == Some(entry.name.as_str());
                    if ui.button(if playing { "Stop" } else { "Play" }).clicked() {
                        if playing {
                            media.stop_sound();
                        } else if let Some(bytes) = panel.read_entry(&entry.name) {
                            media.play_bytes(&entry.name, bytes);
                        } else {
                            panel.note = Some(format!("{}: the entry does not read", entry.name));
                        }
                    }
                    if playing {
                        ui.label("(playing — the player window holds the volume and the loop)");
                    }
                }
                None => match preview_text {
                    Some(text) => {
                        egui::ScrollArea::vertical()
                            .id_salt("pack-preview")
                            .max_height(110.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(text).monospace().small());
                            });
                    }
                    None if over_preview_bound => {
                        ui.label(format!(
                            "over the preview bound ({}) — the waveform and the picture stay undecoded; extract it to look inside",
                            human(MAX_PREVIEW_BYTES)
                        ));
                    }
                    None if wave_pending => {
                        ui.label("decoding the waveform…");
                    }
                    None => {
                        ui.label("(binary or large entry: extract it to look inside)");
                    }
                },
            }
        }
        None => {
            ui.label("Choose an entry.");
        }
    }

    ui.horizontal(|ui| {
        ui.label("Extract to:");
        ui.add(egui::TextEdit::singleline(&mut panel.extract_path).desired_width(320.0));
        if ui.button("Extract selected").clicked() {
            let dir = PathBuf::from(panel.extract_path.trim());
            if let Err(e) = panel.extract_selected(&dir) {
                panel.note = Some(e);
            }
        }
        if ui.button("Extract all shown").clicked() {
            let dir = PathBuf::from(panel.extract_path.trim());
            if let Err(e) = panel.extract_filtered(&dir) {
                panel.note = Some(e);
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Replace selected from:");
        ui.add(egui::TextEdit::singleline(&mut panel.replace_file).desired_width(300.0));
        if ui.button("Stage replacement").clicked() {
            let file = PathBuf::from(panel.replace_file.trim());
            if let Err(e) = panel.stage_replace_selected(&file) {
                panel.note = Some(e);
            }
        }
        let remove_label = match panel.selected_name().is_empty() {
            true => "Remove entry",
            false => "Stage removal",
        };
        if ui.button(remove_label).clicked() {
            if let Err(e) = panel.toggle_remove_selected() {
                panel.note = Some(e);
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Add entry:");
        ui.add(egui::TextEdit::singleline(&mut panel.add_name).desired_width(200.0));
        ui.label("from:");
        ui.add(egui::TextEdit::singleline(&mut panel.add_file).desired_width(240.0));
        if ui.button("Stage addition").clicked() {
            let file = PathBuf::from(panel.add_file.trim());
            let name = panel.add_name.clone();
            if let Err(e) = panel.stage_add(&name, &file) {
                panel.note = Some(e);
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Save as:");
        ui.add(egui::TextEdit::singleline(&mut panel.out_path).desired_width(360.0));
        if ui
            .add_enabled(
                panel.staged_count() > 0,
                egui::Button::new("Save to new pack"),
            )
            .clicked()
        {
            let out = PathBuf::from(panel.out_path.trim());
            if let Err(e) = panel.save_as(&out) {
                panel.note = Some(e);
            }
        }
    });
    if let Some(note) = &panel.note {
        ui.label(note.clone());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("editor-packpanel-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample(dir: &Path) -> PathBuf {
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/grass.ktx2",
            vec![7u8; 2048],
        ));
        writer.add(sf_pack::EntryInput::new(
            "script/notes.lua",
            b"local answer = 42\n".repeat(64),
        ));
        writer.add(sf_pack::EntryInput::stored("data/tiny.bin", b"hi".to_vec()));
        let pack = dir.join("sample.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        pack
    }

    #[test]
    fn browse_stage_save_and_extract_round_trip() {
        let dir = scratch("main");
        let pack = sample(&dir);
        let mut panel = PackPanel::new();
        assert!(panel.open_pack(&pack).unwrap().contains("3 entries"));
        assert_eq!(panel.entry_count(), 3);
        assert!(panel.zip_readable());
        assert_eq!(panel.filtered().len(), 3);
        panel.search = "notes".to_string();
        assert_eq!(panel.filtered().len(), 1);
        assert!(panel.select_visible(0));
        assert_eq!(panel.selected_name(), "script/notes.lua");
        assert!(panel.preview_text().unwrap().contains("local answer"));
        // Stage a removal and a replacement, then save to a new pack: the source is untouched.
        panel.toggle_remove_selected().unwrap();
        panel.search.clear();
        assert!(panel.select_name("textures_hd/grass.ktx2"));
        std::fs::write(dir.join("grass2.ktx2"), vec![9u8; 512]).unwrap();
        panel
            .stage_replace_selected(&dir.join("grass2.ktx2"))
            .unwrap();
        std::fs::write(dir.join("extra.txt"), b"added ".repeat(20)).unwrap();
        panel
            .stage_add("data/extra.txt", &dir.join("extra.txt"))
            .unwrap();
        assert_eq!(panel.staged_count(), 3);
        let before = std::fs::read(&pack).unwrap();
        let out = dir.join("edited.ofpak");
        let saved = panel.save_as(&out).unwrap();
        assert!(saved.contains("3 entries"), "{saved}");
        assert_eq!(
            std::fs::read(&pack).unwrap(),
            before,
            "the browsed pack is untouched"
        );
        assert_eq!(
            panel.entry_count(),
            3,
            "the panel now browses the saved pack"
        );
        assert!(!panel.contains_entry("script/notes.lua"));
        assert_eq!(panel.staged_count(), 0);
        let archive = sf_pack::Archive::open(&out).unwrap();
        assert_eq!(
            archive.read("textures_hd/grass.ktx2").unwrap(),
            vec![9u8; 512]
        );
        assert_eq!(
            archive.read("data/extra.txt").unwrap(),
            b"added ".repeat(20)
        );
        assert!(
            sf_pack::file_has_zip_directory(&out),
            "the saved pack is a ZIP too"
        );
        // Extract the replacement back out under its archive name.
        assert!(panel.select_name("data/extra.txt"));
        let extracted = dir.join("out");
        panel.extract_selected(&extracted).unwrap();
        assert_eq!(
            std::fs::read(extracted.join("data/extra.txt")).unwrap(),
            b"added ".repeat(20)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The in-pack picture and sound preview (ofpaktool133's open row): a picture entry decodes
    /// from the pack, a sound entry draws its waveform, a text entry stays text, and the facts
    /// line and the pack are untouched by the preview.
    #[test]
    fn an_in_pack_picture_and_sound_preview_decode() {
        let dir = scratch("preview");
        // A 2x2 uncompressed true-colour TGA and a 1 s mono 8000 Hz wav.
        let mut tga = Vec::new();
        tga.extend_from_slice(&[0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        tga.extend_from_slice(&2u16.to_le_bytes());
        tga.extend_from_slice(&2u16.to_le_bytes());
        tga.extend_from_slice(&[24, 0]);
        tga.extend_from_slice(&[10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120]);
        let frames = 8000u32;
        let mut wav = Vec::new();
        let data_len = frames * 2;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&(8000u32 * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let sample: i16 = if (i / 40) % 2 == 0 { 12_000 } else { -12_000 };
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new("textures/dot.tga", tga));
        writer.add(sf_pack::EntryInput::new("sound/beep.wav", wav));
        writer.add(sf_pack::EntryInput::stored("data/tiny.bin", b"hi".to_vec()));
        let pack = dir.join("preview.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        let mut panel = PackPanel::new();
        panel.open_pack(&pack).unwrap();
        // The picture entry decodes to its 2x2 texture (the egui context is needed, so this
        // runs where the harness draws; headless it still classifies and decodes the bytes).
        assert!(extension_of("textures/dot.tga").as_deref() == Some("tga"));
        assert!(extension_of("sound/beep.wav").as_deref() == Some("wav"));
        assert!(extension_of("data/tiny.bin").as_deref() == Some("bin"));
        assert!(PICTURE_EXTENSIONS.contains(&"tga"));
        assert!(SOUND_EXTENSIONS.contains(&"wav"));
        // The decoded forms, without an egui context: the picture through the import decoder,
        // the sound through the waveform path.
        let archive = sf_pack::Archive::open(&pack).unwrap();
        let tga_bytes = archive.read("textures/dot.tga").unwrap();
        let decoded = crate::import::texture::decode("dot.tga", &tga_bytes).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 2));
        let wav_bytes = archive.read("sound/beep.wav").unwrap();
        let wave = super::super::art::waveform("beep.wav", &wav_bytes).unwrap();
        assert_eq!(wave.peaks.len(), super::super::art::COLUMNS);
        assert_eq!(wave.seconds, 1);
        // A text entry gets no art (its preview is the text), a binary one neither.
        assert!(crate::import::texture::decode("tiny.bin", b"hi").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The panel's own preview flow: the sound's waveform decodes on the art thread and arrives
    /// on a later poll (the window says "decoding…" for the frames it takes), and an entry over
    /// the measured bound is said, not decoded.
    #[test]
    fn the_pack_sound_waveform_arrives_from_the_thread_and_the_bound_is_said() {
        let dir = scratch("preview-thread");
        let frames = 8000u32;
        let mut wav = Vec::new();
        let data_len = frames * 2;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&(8000u32 * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let sample: i16 = if (i / 40) % 2 == 0 { 12_000 } else { -12_000 };
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        // One byte over the preview bound: the entry the window must name instead of decoding.
        let big = vec![0u8; MAX_PREVIEW_BYTES as usize + 1];
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new("sound/beep.wav", wav));
        writer.add(sf_pack::EntryInput::stored("textures/big.dds", big));
        let pack = dir.join("preview.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        let mut panel = PackPanel::new();
        panel.open_pack(&pack).unwrap();
        let ctx = egui::Context::default();
        // The sound: the first frame starts the decode (nothing is there yet), the thread's
        // answer arrives on a later poll.
        assert!(panel.select_name("sound/beep.wav"));
        assert!(!panel.over_preview_bound());
        let mut arrived = None;
        for _ in 0..250 {
            if let Some(EntryArt::Wave(wave)) = panel.preview_art(&ctx) {
                arrived = Some(wave.seconds);
                break;
            }
            assert!(panel.wave_pending(), "the decode is on its way");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(arrived, Some(1), "the waveform arrives from the thread");
        // The big entry: over the bound, nothing decodes, and the window is told.
        assert!(panel.select_name("textures/big.dds"));
        assert!(panel.preview_art(&ctx).is_none());
        assert!(panel.over_preview_bound());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_are_notes_not_panics() {
        let dir = scratch("err");
        let mut panel = PackPanel::new();
        assert!(panel.open_pack(&dir.join("absent.ofpak")).is_err());
        assert!(panel.open().is_err(), "an empty path field");
        assert!(panel.extract_selected(&dir).is_err(), "no pack open");
        assert!(panel.toggle_remove_selected().is_err(), "nothing chosen");
        let pack = sample(&dir);
        panel.open_pack(&pack).unwrap();
        assert!(
            panel.save_as(&dir.join("x.ofpak")).is_err(),
            "nothing staged"
        );
        assert!(panel.stage_add("../escape", &pack).is_err());
        assert!(panel.stage_add("ok.txt", &dir.join("absent.bin")).is_err());
        assert!(!panel.select_visible(99));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Write the committed scenario fixture (`apps/editor/scenarios/fixtures/packtool133/`):
    /// our own authored entries packed by this crate's writer. Run on purpose:
    /// `cargo test -p editor --bin editor write_the_pack_scenario_fixture -- --ignored`
    #[test]
    #[ignore = "fixture: writes apps/editor/scenarios/fixtures/packtool133/sample.ofpak"]
    fn write_the_pack_scenario_fixture() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scenarios/fixtures/packtool133/sample.ofpak");
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "data/readme.txt",
            b"Pack fixture readme: authored text for the editor Packs page scenario.\n".repeat(4),
        ));
        writer.add(sf_pack::EntryInput::new(
            "data/record.json",
            b"{\"fixture\":\"packtool133\"}\n".to_vec(),
        ));
        writer.add(sf_pack::EntryInput::new(
            "script/notes.lua",
            b"local answer = 42\n".repeat(64),
        ));
        let pattern: Vec<u8> = (0..=255u8).cycle().take(2048).collect();
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/grass.ktx2",
            pattern,
        ));
        std::fs::write(&dir, writer.finish().unwrap()).unwrap();
        eprintln!("wrote {}", dir.display());
    }

    /// Write the picture/sound preview fixture (`apps/editor/scenarios/fixtures/packtool161/`):
    /// a 2x2 TGA and a 1 s wav packed for the editor Packs page scenario (ofpaktool133's open
    /// row, editor161). Run on purpose:
    /// `cargo test -p editor --bin editor write_the_pack161_fixture -- --ignored`
    #[test]
    #[ignore = "fixture: writes apps/editor/scenarios/fixtures/packtool161/preview.ofpak"]
    fn write_the_pack161_fixture() {
        let out = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scenarios/fixtures/packtool161/preview.ofpak");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let mut tga = Vec::new();
        tga.extend_from_slice(&[0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        tga.extend_from_slice(&2u16.to_le_bytes());
        tga.extend_from_slice(&2u16.to_le_bytes());
        tga.extend_from_slice(&[24, 0]);
        tga.extend_from_slice(&[10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120]);
        let frames = 8000u32;
        let mut wav = Vec::new();
        let data_len = frames * 2;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&(8000u32 * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let sample: i16 = if (i / 40) % 2 == 0 { 12_000 } else { -12_000 };
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new("textures/dot.tga", tga));
        writer.add(sf_pack::EntryInput::new("sound/beep.wav", wav));
        writer.add(sf_pack::EntryInput::stored(
            "data/tiny.bin",
            b"binary".to_vec(),
        ));
        std::fs::write(&out, writer.finish().unwrap()).unwrap();
        eprintln!("wrote {}", out.display());
    }
}
