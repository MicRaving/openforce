// SPDX-License-Identifier: GPL-3.0-or-later
//! UI skins (M-E8, first slice): the game's own UI art, by screen, previewed and replaced.
//!
//! The game has read a mod's UI art since r56 (`apps/openforce/src/shell/ui_art.rs`: the mod's
//! tree, then the install's loose files, then its paks). This panel is the editor's side of that
//! rule: it lists the textures the game's screens draw with ([`inventory`], derived from the
//! install's meshes and resolved with the engine's probe order - `docs/spec/UI-SKINS.md`), shows
//! them as thumbnails and large pictures, and writes a replacement into the project's mod folder
//! under the shipped file's own name ([`replace`]).
//!
//! # The panel contract
//!
//! ```
//! pub fn skins_panel(ui: &mut egui::Ui, state: &mut SkinState, install: Option<&Path>, mod_dir: Option<&Path>)
//! ```
//!
//! `install` is the tree the art is read from (`SPELLFORCE_INSTALL`, or the open map's folder);
//! `mod_dir` is the folder the project's mod content lives in (the project file's folder, `None`
//! until the project is saved). The panel draws and acts on its own: a replacement is written as
//! this frame's user action, and `state.take_changed()` tells the shell the mod's files changed.
//!
//! # Nothing blocks the frame
//!
//! Listing a screen's textures parses the family's meshes once (they are small) and resolves their
//! stems against a file index. The pictures - thumbnails and the large preview - are decoded on a
//! worker thread ([`thumbs::Decoder`]) and appear on a later frame.

// Accessors the scripted runs and the tests reach; the shell does not call them all.
#![allow(dead_code)]

mod inventory;
mod replace;
mod thumbs;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use inventory::{Inventory, SkinTexture, SCREENS};
use thumbs::Decoder;

pub use inventory::ScreenRule;
pub use replace::ReplaceReport;

/// A line the panel shows under its controls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Info(String),
    Warning(String),
    Error(String),
}

impl Message {
    pub fn text(&self) -> &str {
        match self {
            Message::Info(text) | Message::Warning(text) | Message::Error(text) => text,
        }
    }
}

/// The panel's state: the sources, the chosen screen and texture, the picture cache and the last
/// message.
pub struct SkinState {
    install: Option<PathBuf>,
    mod_dir: Option<PathBuf>,
    inventory: Inventory,
    /// The screen chosen, an index into [`SCREENS`].
    screen: usize,
    /// The chosen screen's textures, from the worker's listing (empty until it arrives).
    textures: Vec<SkinTexture>,
    /// How many of the chosen screen's meshes the listing parsed.
    screen_meshes: usize,
    /// The screen the listing in [`SkinState::textures`] belongs to.
    loaded: Option<usize>,
    /// The chosen texture's file path (`texture/ui_cnt16.dds`).
    selected: Option<String>,
    /// Which of the screen's files the mod already holds.
    replaced: BTreeSet<String>,
    decoder: Decoder,
    /// The source picture path field of "Replace…".
    source: String,
    /// Whether the large preview shows an empty alpha channel as stored (the Show alpha toggle).
    show_alpha: bool,
    message: Option<Message>,
    /// Whether a replacement or a restore changed the mod since the caller last asked.
    changed: bool,
}

impl Default for SkinState {
    fn default() -> Self {
        SkinState::new()
    }
}

impl SkinState {
    /// A panel on the main menu's screen, with no sources yet (the first [`skins_panel`] call
    /// sets them).
    pub fn new() -> SkinState {
        let screen = SCREENS
            .iter()
            .position(|rule| rule.key == "main-menu")
            .unwrap_or(0);
        SkinState {
            install: None,
            mod_dir: None,
            inventory: Inventory::open(None, None),
            screen,
            textures: Vec::new(),
            screen_meshes: 0,
            loaded: None,
            selected: None,
            replaced: BTreeSet::new(),
            decoder: Decoder::new(None, None),
            source: String::new(),
            show_alpha: false,
            message: None,
            changed: false,
        }
    }

    /// The source picture's path field (a scripted run fills it).
    #[allow(dead_code)] // kept for scripted runs and tests
    pub fn source_field(&mut self) -> &mut String {
        &mut self.source
    }

    /// The last message, if any.
    #[allow(dead_code)] // kept for scripted runs and tests
    pub fn message(&self) -> Option<&Message> {
        self.message.as_ref()
    }

    /// Whether the mod's files changed since the last ask.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The chosen screen's index in [`SCREENS`].
    #[allow(dead_code)] // kept for scripted runs and tests
    pub fn screen_index(&self) -> usize {
        self.screen
    }

    /// The chosen screen's rule.
    pub fn screen(&self) -> Option<&'static ScreenRule> {
        SCREENS.get(self.screen)
    }

    /// The chosen screen's textures.
    pub fn textures(&self) -> &[SkinTexture] {
        &self.textures
    }

    /// The chosen texture, if one is picked.
    pub fn selected_texture(&self) -> Option<&SkinTexture> {
        let path = self.selected.as_deref()?;
        self.textures.iter().find(|texture| texture.path == path)
    }

    /// Whether the chosen screen's file at `path` is the mod's own copy.
    #[allow(dead_code)] // kept for scripted runs and tests
    pub fn is_replaced(&self, path: &str) -> bool {
        self.replaced.contains(path)
    }

    /// Choose a screen by rule key (`main-menu`). `false` for an unknown key or the screen already
    /// shown.
    pub fn select_screen(&mut self, key: &str) -> bool {
        let Some(index) = SCREENS.iter().position(|rule| rule.key == key) else {
            return false;
        };
        self.select_screen_index(index)
    }

    /// Choose a screen by index. `false` for an index outside the table or the screen already
    /// shown.
    pub fn select_screen_index(&mut self, index: usize) -> bool {
        if index >= SCREENS.len() || index == self.screen {
            return false;
        }
        self.screen = index;
        self.forget_screen();
        self.message = None;
        true
    }

    /// Whether the screen on show is still being listed by the worker.
    pub fn is_loading(&self) -> bool {
        self.loaded != Some(self.screen)
    }

    /// Clear the chosen texture (the details pane then asks for a pick).
    #[allow(dead_code)] // kept for scripted runs and tests
    pub fn deselect(&mut self) {
        self.selected = None;
    }

    /// Forget the listing on show: the next panel frame asks the worker for the new screen.
    fn forget_screen(&mut self) {
        self.textures.clear();
        self.screen_meshes = 0;
        self.loaded = None;
        self.selected = None;
        self.replaced.clear();
    }

    /// Take what the worker finished. A listing for the screen on show fills the grid; a listing
    /// for a screen the user already left is dropped.
    fn poll(&mut self, ctx: &egui::Context) {
        self.decoder.poll(ctx);
        for (index, screen) in self.decoder.take_screens() {
            if index != self.screen {
                continue;
            }
            self.textures = screen.textures;
            self.screen_meshes = screen.meshes;
            self.loaded = Some(index);
            if self.selected.is_none() {
                self.selected = self.textures.first().map(|texture| texture.path.clone());
            }
            self.refresh_replaced();
        }
        if self.loaded != Some(self.screen) {
            self.decoder.request_screen(self.screen);
        }
    }

    /// Choose one of the screen's textures by file path. `false` when the screen does not draw it.
    pub fn select_texture(&mut self, path: &str) -> bool {
        if !self.textures.iter().any(|texture| texture.path == path) {
            return false;
        }
        self.selected = Some(path.to_string());
        true
    }

    /// Point the panel at an install and a mod (the [`skins_panel`] call does this every frame; a
    /// different pair rebuilds the listing).
    pub fn set_sources(&mut self, install: Option<&Path>, mod_dir: Option<&Path>) {
        let install = install.map(Path::to_path_buf);
        let mod_dir = mod_dir.map(Path::to_path_buf);
        if self.install == install && self.mod_dir == mod_dir {
            return;
        }
        self.install = install;
        self.mod_dir = mod_dir;
        self.inventory = Inventory::open(self.install.as_deref(), self.mod_dir.as_deref());
        self.decoder
            .set_source(self.install.clone(), self.mod_dir.clone());
        self.forget_screen();
    }

    /// Replace the chosen texture with the picture at `source` (PNG, DDS or TGA), written into the
    /// mod under the shipped file's own path.
    pub fn replace_from(&mut self, source: &Path) -> Result<ReplaceReport, String> {
        let Some(mod_dir) = self.mod_dir.clone() else {
            return Err("Save the project first: a replacement lands in the mod's folder".into());
        };
        let Some(texture) = self.selected_texture().cloned() else {
            return Err("Pick a texture first".into());
        };
        let shipped = self.inventory.assets().read_shipped(&texture.path);
        let report = replace::replace(&mod_dir, &texture, shipped.as_deref(), source)
            .map_err(|e| e.to_string())?;
        self.decoder.forget(&texture.path);
        self.refresh_replaced();
        let mut line = format!(
            "Replaced {} ({}x{}, {})",
            texture.path, report.width, report.height, report.bytes
        );
        if crate::staged::is_pending(&mod_dir.join(&texture.path)) {
            line.push_str(" — staged: Save writes it, Discard takes it back");
        }
        if !report.warnings.is_empty() {
            line.push_str(" — ");
            line.push_str(&report.warnings.join("; "));
            self.message = Some(Message::Warning(line));
        } else {
            self.message = Some(Message::Info(line));
        }
        self.changed = true;
        Ok(report)
    }

    /// Remove the mod's copy of the chosen texture: the install's own art is read again.
    pub fn restore(&mut self) -> Result<bool, String> {
        let Some(mod_dir) = self.mod_dir.clone() else {
            return Err("Save the project first: the mod's folder holds the copy".into());
        };
        let Some(texture) = self.selected_texture().cloned() else {
            return Err("Pick a texture first".into());
        };
        let removed = replace::restore(&mod_dir, &texture).map_err(|e| e.to_string())?;
        let held = crate::staged::is_pending(&mod_dir.join(&texture.path));
        self.message = Some(if removed {
            self.changed = true;
            self.decoder.forget(&texture.path);
            if held {
                Message::Info(format!(
                    "Restored {}: the mod's copy goes at Save (Discard keeps it)",
                    texture.path
                ))
            } else {
                Message::Info(format!("Restored {} (the shipped file)", texture.path))
            }
        } else {
            Message::Info(format!("{} is not replaced in this mod", texture.path))
        });
        self.refresh_replaced();
        Ok(removed)
    }

    /// Which files of the shown screen the mod holds (a replacement waiting for Save counts).
    fn refresh_replaced(&mut self) {
        self.replaced.clear();
        let Some(mod_dir) = &self.mod_dir else {
            return;
        };
        for texture in &self.textures {
            if crate::staged::is_file(&mod_dir.join(&texture.path)) {
                self.replaced.insert(texture.path.clone());
            }
        }
    }
}

/// Draw the UI-skins panel and carry out what the user asks of it.
///
/// `install` is the tree the game's art is read from, `mod_dir` the project's mod folder (`None`
/// until the project is saved: the panel shows the art, but "Replace…" explains why it is off).
pub fn skins_panel(
    ui: &mut egui::Ui,
    state: &mut SkinState,
    install: Option<&Path>,
    mod_dir: Option<&Path>,
) {
    state.set_sources(install, mod_dir);
    state.poll(ui.ctx());
    heading(ui, state);
    if state.inventory.is_empty() {
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "The UI's art is read from an install: set SPELLFORCE_INSTALL, or open a map \
                 from the install.",
            )
            .weak(),
        );
        return;
    }
    ui.separator();
    if state.is_loading() {
        ui.label(
            egui::RichText::new("Reading the screen's art…")
                .small()
                .weak(),
        );
        return;
    }
    ui.columns(2, |columns| {
        if let Some(left) = columns.first_mut() {
            grid(left, state);
        }
        if let Some(right) = columns.get_mut(1) {
            details(right, state);
        }
    });
}

/// The title, the source line and the screen chips.
fn heading(ui: &mut egui::Ui, state: &mut SkinState) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("UI skins").strong().size(15.0));
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(
                "The game's own UI art by screen; a replacement goes into this mod under the \
                 shipped file's name.",
            )
            .small()
            .weak(),
        );
    });
    if let Some(install) = state.install.clone() {
        let mounts = state.inventory.assets().paks();
        ui.label(
            egui::RichText::new(format!(
                "Art from {} ({} mounted source{}, {} meshes)",
                install.display(),
                mounts,
                crate::ui::widgets::plural_suffix(mounts),
                state.inventory.mesh_count()
            ))
            .small()
            .weak(),
        );
    }
    let mut chosen = state.screen;
    ui.horizontal_wrapped(|ui| {
        for (index, rule) in SCREENS.iter().enumerate() {
            let label = if state.loaded == Some(index) {
                format!("{} ({})", rule.name, state.textures.len())
            } else {
                rule.name.to_string()
            };
            if ui.selectable_label(chosen == index, label).clicked() {
                chosen = index;
            }
        }
    });
    if chosen != state.screen {
        state.select_screen_index(chosen);
    }
    let Some(rule) = state.screen() else {
        return;
    };
    let meshes = state.screen_meshes;
    ui.label(
        egui::RichText::new(format!(
            "{}: {} texture{} drawn by {meshes} mesh{}",
            rule.name,
            state.textures.len(),
            crate::ui::widgets::plural_suffix(state.textures.len()),
            crate::ui::widgets::plural_es(meshes)
        ))
        .small()
        .weak(),
    );
    if let Some(message) = state.message.clone() {
        let colour = match message {
            Message::Info(_) => ui.visuals().text_color(),
            Message::Warning(_) => ui.visuals().warn_fg_color,
            Message::Error(_) => ui.visuals().error_fg_color,
        };
        ui.colored_label(colour, message.text());
    }
}

/// The screen's textures as a grid of thumbnails.
fn grid(ui: &mut egui::Ui, state: &mut SkinState) {
    let screen = state.screen;
    let textures = &state.textures;
    let replaced = &state.replaced;
    let selected = state.selected.clone();
    let decoder = &mut state.decoder;
    let mut clicked: Option<String> = None;
    // A screen's texture list grows with mods; the rest wait behind the drawn count (EDAUD-45).
    const MAX_TILES: usize = 200;
    let (shown, hidden) = match textures.get(..MAX_TILES) {
        Some(shown) if textures.len() > MAX_TILES => (shown, textures.len() - MAX_TILES),
        _ => (&textures[..], 0usize),
    };
    egui::ScrollArea::vertical()
        .id_salt(("uiskin-grid", screen))
        .max_height(440.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for texture in shown.iter() {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(84.0, 84.0), egui::Sense::click());
                    if ui.is_rect_visible(rect) {
                        decoder.request(&texture.path, &texture.path, 72);
                    }
                    let is_selected = selected.as_deref() == Some(texture.path.as_str());
                    let border = if is_selected {
                        egui::Stroke::new(3.0, crate::ui::style::EMBER_FORGE.blue)
                    } else if response.hovered() {
                        egui::Stroke::new(1.0, ui.visuals().widgets.hovered.bg_stroke.color)
                    } else {
                        egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
                    };
                    // The selection is a frame, never a fill: the picture stays visible.
                    ui.painter()
                        .rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
                    let art = rect.shrink(5.0);
                    let mut failure: Option<String> = None;
                    match (
                        decoder.texture(&texture.path),
                        decoder.picture(&texture.path),
                    ) {
                        (Some(handle), Some(picture)) => {
                            let shown = fit(art, picture.width, picture.height);
                            checker(ui.painter(), shown, 6.0);
                            ui.painter().image(
                                handle.id(),
                                shown,
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                crate::ui::style::EMBER_FORGE.white,
                            );
                        }
                        _ if decoder.failed(&texture.path) => {
                            ui.painter().text(
                                art.center(),
                                egui::Align2::CENTER_CENTER,
                                "cannot be\nshown",
                                egui::FontId::proportional(11.0),
                                ui.visuals().error_fg_color,
                            );
                            failure = Some(
                                decoder
                                    .reason(&texture.path)
                                    .unwrap_or("the file did not decode")
                                    .to_string(),
                            );
                        }
                        _ => {
                            ui.painter().text(
                                art.center(),
                                egui::Align2::CENTER_CENTER,
                                "…",
                                egui::FontId::proportional(14.0),
                                ui.visuals().weak_text_color(),
                            );
                        }
                    }
                    ui.painter()
                        .rect_stroke(rect, 4.0, border, egui::StrokeKind::Inside);
                    let response = response.on_hover_ui(|ui| {
                        ui.label(egui::RichText::new(&texture.stem).strong());
                        ui.label(egui::RichText::new(texture.file_name()).small());
                        if let Some(why) = &failure {
                            ui.colored_label(ui.visuals().error_fg_color, why);
                        }
                        if replaced.contains(&texture.path) {
                            ui.label(
                                egui::RichText::new("Replaced in this mod")
                                    .small()
                                    .color(ui.visuals().warn_fg_color),
                            );
                        }
                    });
                    if response.clicked() {
                        clicked = Some(texture.path.clone());
                    }
                }
            });
            if hidden > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "… {} more texture{}: this screen's folder holds them all",
                        hidden,
                        crate::ui::widgets::plural_suffix(hidden)
                    ))
                    .weak()
                    .small(),
                );
            }
        });
    if let Some(path) = clicked {
        state.select_texture(&path);
    }
}

/// The largest rectangle of the picture's aspect that fits in `area`, centred in it.
fn fit(area: egui::Rect, width: u32, height: u32) -> egui::Rect {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (area.width() / w).min(area.height() / h).max(0.0);
    egui::Rect::from_center_size(area.center(), egui::vec2(w * scale, h * scale))
}

/// A two-tone checkerboard over `rect`: transparent art shows against it.
fn checker(painter: &egui::Painter, rect: egui::Rect, cell: f32) {
    painter.rect_filled(rect, 0.0, crate::ui::style::EMBER_FORGE.checker_light);
    let dark = crate::ui::style::EMBER_FORGE.checker_dark;
    let mut y = 0.0;
    let mut row = 0;
    while rect.min.y + y < rect.max.y {
        let mut x = 0.0;
        let mut col = row;
        while rect.min.x + x < rect.max.x {
            if col % 2 == 0 {
                let cell_rect =
                    egui::Rect::from_min_size(rect.min + egui::vec2(x, y), egui::vec2(cell, cell))
                        .intersect(rect);
                painter.rect_filled(cell_rect, 0.0, dark);
            }
            x += cell;
            col += 1;
        }
        y += cell;
        row += 1;
    }
}

/// The chosen texture: large, with its size and format, and the replace/restore controls.
fn details(ui: &mut egui::Ui, state: &mut SkinState) {
    let Some(texture) = state.selected_texture().cloned() else {
        ui.label(egui::RichText::new("Pick a texture to see it large.").weak());
        return;
    };
    ui.label(egui::RichText::new(&texture.stem).strong().size(13.0));
    ui.label(egui::RichText::new(texture.path.clone()).small().weak());
    let preview_key = format!("preview:{}", texture.path);
    state.decoder.request(&preview_key, &texture.path, 512);
    let replaced = state.replaced.contains(&texture.path);
    ui.horizontal_wrapped(|ui| {
        if replaced {
            ui.label(
                egui::RichText::new("Replaced in this mod")
                    .small()
                    .strong()
                    .color(ui.visuals().warn_fg_color),
            );
        } else {
            ui.label(
                egui::RichText::new("The shipped file")
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
        }
    });
    match state.decoder.picture(&preview_key) {
        Some(picture) => {
            ui.label(
                egui::RichText::new(format!(
                    "{} × {} · {}",
                    picture.source_width, picture.source_height, picture.format
                ))
                .small(),
            );
            let alpha_empty = picture.alpha_empty();
            if alpha_empty {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("The file's alpha is empty; shown without alpha.")
                            .small()
                            .weak(),
                    );
                    ui.checkbox(&mut state.show_alpha, "Show alpha");
                });
            }
            // The picture sits in a fixed box over a checkerboard, so transparent art is visible,
            // fitted to the box with its aspect kept.
            let width = ui.available_width().clamp(120.0, 440.0);
            let (frame, _) = ui.allocate_exact_size(egui::vec2(width, 290.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(frame, 4.0, ui.visuals().faint_bg_color);
            let shown = fit(
                frame.shrink(4.0),
                picture.source_width,
                picture.source_height,
            );
            checker(ui.painter(), shown, 8.0);
            let handle = if alpha_empty && state.show_alpha {
                state.decoder.texture_with_alpha(&preview_key)
            } else {
                state.decoder.texture(&preview_key)
            };
            if let Some(handle) = handle {
                ui.painter().image(
                    handle.id(),
                    shown,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    crate::ui::style::EMBER_FORGE.white,
                );
            }
        }
        None if state.decoder.failed(&preview_key) => {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!(
                    "This picture cannot be shown: {}.",
                    state
                        .decoder
                        .reason(&preview_key)
                        .unwrap_or("the file did not decode")
                ),
            );
        }
        None => {
            ui.label(egui::RichText::new("Decoding…").weak());
        }
    }
    ui.add_space(8.0);
    ui.separator();
    ui.label(egui::RichText::new("Replace the picture").strong());
    ui.label(
        egui::RichText::new(
            "A PNG, DDS or TGA; it is written to the mod under the shipped file's name. A \
             different size is a warning, not a refusal.",
        )
        .small()
        .weak(),
    );
    ui.horizontal(|ui| {
        ui.add(
            crate::ui::widgets::line_edit(&mut state.source)
                .desired_width(220.0)
                .hint_text("path/to/picture.png"),
        );
    });
    let typed = state.source.trim().to_string();
    let can_replace = !typed.is_empty() && state.mod_dir.is_some();
    let mut replace_now = false;
    let mut restore_now = false;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_replace, egui::Button::new("Replace…"))
            .on_disabled_hover_text(if state.mod_dir.is_some() {
                "Type the picture's path first"
            } else {
                "Save the project first: a replacement lands in the mod's folder"
            })
            .clicked()
        {
            replace_now = true;
        }
        if ui
            .add_enabled(replaced, egui::Button::new("Restore original"))
            .on_disabled_hover_text("This file is not replaced in this mod")
            .clicked()
        {
            restore_now = true;
        }
    });
    if replace_now {
        if let Err(why) = state.replace_from(Path::new(&typed)) {
            state.message = Some(Message::Error(why));
        }
    }
    if restore_now {
        if let Err(why) = state.restore() {
            state.message = Some(Message::Error(why));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of the panel over a bare context: the shapes it drew.
    fn frame(state: &mut SkinState, install: Option<&Path>, mod_dir: Option<&Path>) -> usize {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let mut shapes = 0;
        for _ in 0..2 {
            let mut output = ctx.run_ui(input.clone(), |ui| {
                skins_panel(ui, state, install, mod_dir);
            });
            shapes = output.shapes.len();
            output.textures_delta.clear();
        }
        shapes
    }

    /// Run frames until the screen's listing is in, or `seconds` pass. `None` when it never came.
    fn wait_for_listing(
        state: &mut SkinState,
        install: Option<&Path>,
        mod_dir: Option<&Path>,
        seconds: u64,
    ) -> Option<usize> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            frame(state, install, mod_dir);
            if !state.is_loading() {
                return Some(state.textures().len());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        None
    }

    #[test]
    fn a_panel_without_an_install_still_draws_and_says_why_it_is_empty() {
        let mut state = SkinState::new();
        assert_eq!(state.screen().map(|rule| rule.key), Some("main-menu"));
        assert!(frame(&mut state, None, None) > 0);
        // Choosing a screen that is already shown changes nothing.
        assert!(!state.select_screen("main-menu"));
        assert!(!state.select_screen("no-such-screen"));
        assert!(state.select_screen("hud"));
        assert_eq!(state.screen().map(|rule| rule.key), Some("hud"));
        assert!(state.is_loading(), "a new screen is listed off the frame");
        // A listing without an install answers empty rather than waiting.
        assert_eq!(wait_for_listing(&mut state, None, None, 5), Some(0));
        assert!(state.textures().is_empty());
        assert!(state.selected_texture().is_none());
    }

    #[test]
    fn replacing_without_a_mod_or_a_pick_is_refused_with_a_reason() {
        let mut state = SkinState::new();
        let err = state
            .replace_from(Path::new("picture.png"))
            .expect_err("no mod folder");
        assert!(err.contains("Save the project first"), "{err}");
        let mut state = SkinState::new();
        state.set_sources(None, Some(Path::new("mod")));
        let err = state
            .replace_from(Path::new("picture.png"))
            .expect_err("nothing picked");
        assert!(err.contains("Pick a texture first"), "{err}");
        let err = state.restore().expect_err("nothing picked");
        assert!(err.contains("Pick a texture first"), "{err}");
        assert!(!state.take_changed());
    }

    /// A synthetic install: an empty tree with the UI's folders. Without the corpus its listing
    /// is empty; with one over it, the install contributes nothing it does not have.
    fn fake_install(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("sfedit-uiskin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for folder in ["mesh", "texture", "cursor"] {
            std::fs::create_dir_all(root.join(folder)).expect("folder");
        }
        root
    }

    #[test]
    fn a_screen_change_lists_the_new_screen_and_drops_the_old_selection() {
        let install = fake_install("choose");
        let mut state = SkinState::new();
        state.set_sources(Some(&install), None);
        wait_for_listing(&mut state, Some(&install), None, 60);
        // Whatever the machine has, a fresh screen starts with no pick of the old one.
        let menu_selected = state.selected_texture().map(|texture| texture.path.clone());
        assert!(state.select_screen("dialogs"));
        assert!(state.is_loading());
        assert!(state.textures().is_empty());
        assert!(state.selected_texture().is_none());
        let listed = wait_for_listing(&mut state, Some(&install), None, 60);
        assert!(listed.is_some(), "the dialogs screen is listed");
        if let Some(dialogs) = state.selected_texture() {
            assert!(
                menu_selected.as_deref() != Some(dialogs.path.as_str()),
                "the dialogs' first texture is not the main menu's"
            );
        }
        assert!(frame(&mut state, Some(&install), None) > 0);
        let _ = std::fs::remove_dir_all(&install);
    }

    #[test]
    fn the_message_line_names_a_warning_apart_from_an_error() {
        let info = Message::Info("done".into());
        let warning = Message::Warning("size".into());
        let error = Message::Error("bad".into());
        assert_eq!(info.text(), "done");
        assert_eq!(warning.text(), "size");
        assert_eq!(error.text(), "bad");
    }
}
