// SPDX-License-Identifier: GPL-3.0-or-later
//! UI layouts (M-E8): where a screen's buttons sit, and which action each runs.
//!
//! The panel shows the game's own screen (built with the game's builders, drawn with its art,
//! see [`preview`]) on the 1024 x 768 canvas. A button is dragged to move it; the fields below
//! set x, y, width and height exactly, and for the HUD's buttons a list picks the action from
//! the closed list of the game's own ([`Command::ALL`]). **Save layout** writes
//! `ui/layout/<screen>.json` in the project's mod folder with only the buttons that differ from
//! the game's own, and removes the file when nothing differs. The game reads that file when it
//! builds the screen (`sf_ui::mod_layout`, `docs/MODS.md` 10).
//!
//! The file format and its reader live in `sf-ui`; this module only edits and writes it.

// Every index here comes from `position()` on the same list or is clamped to a list that is never
// empty (the screens are a constant).
#![allow(clippy::indexing_slicing)]

mod doc;
mod preview;

use std::path::{Path, PathBuf};

use sf_ui::mod_layout::{layout_path, Command, ControlLayout, ModLayout};

use doc::DocEditor;
use preview::{Built, Preview};

/// The screens the editor previews: (layout file stem, title).
pub const SCREENS: [(&str, &str); 3] = [
    ("hud", "HUD"),
    ("main-menu", "Main menu"),
    ("custom-campaigns", "Custom campaigns"),
];
const CANVAS: (f32, f32) = (1024.0, 768.0);

#[derive(Clone, Debug)]
pub struct Control {
    pub name: String,
    pub default: [i32; 4],
    pub rect: [i32; 4],
    pub default_command: Option<Command>,
    pub command: Option<Command>,
    /// Whether the action can be rebound.
    pub rebindable: bool,
    /// The game refuses a layout for it (its picture is drawn outside the screen's widgets).
    pub fixed: bool,
}

impl Control {
    fn from_built(b: &Built) -> Control {
        Control {
            name: b.name.clone(),
            default: b.rect,
            rect: b.rect,
            default_command: b.command,
            command: b.command,
            rebindable: b.command.is_some() && !b.fixed,
            fixed: b.fixed,
        }
    }

    fn differs(&self) -> bool {
        !self.fixed && (self.rect != self.default || self.command != self.default_command)
    }

    fn reset(&mut self) {
        self.rect = self.default;
        self.command = self.default_command;
    }
}

struct View {
    stem: &'static str,
    controls: Vec<Control>,
    selected: usize,
    preview: Option<Preview>,
    /// The controls (and so the picture) need a refresh.
    dirty: bool,
    texture: Option<egui::TextureHandle>,
    /// Why the screen could not be built.
    error: Option<String>,
    /// The file has been read into the controls.
    filled: bool,
    /// A control was moved, resized or rebound since the file was read or written: the one Save
    /// writes it (UX-07).
    unsaved: bool,
}

impl View {
    fn new(stem: &'static str) -> View {
        View {
            stem,
            controls: Vec::new(),
            selected: 0,
            preview: None,
            dirty: true,
            texture: None,
            error: None,
            filled: false,
            unsaved: false,
        }
    }

    fn layout(&self) -> ModLayout {
        let mut layout = ModLayout::default();
        for c in self.controls.iter().filter(|c| c.differs()) {
            let mut l = ControlLayout::default();
            if c.rect != c.default {
                l.x = Some(c.rect[0]);
                l.y = Some(c.rect[1]);
                l.w = Some(c.rect[2].max(1) as u32);
                l.h = Some(c.rect[3].max(1) as u32);
            }
            if c.command != c.default_command {
                l.command = c.command;
            }
            layout.controls.push((c.name.clone(), l));
        }
        layout
    }

    fn set_built(&mut self, built: &[Built]) {
        self.controls = built.iter().map(Control::from_built).collect();
        self.selected = 0;
        self.dirty = true;
    }

    fn overlay(&mut self, layout: &ModLayout) {
        for (name, l) in &layout.controls {
            if let Some(c) = self
                .controls
                .iter_mut()
                .find(|c| &c.name == name && !c.fixed)
            {
                c.rect = [
                    l.x.unwrap_or(c.rect[0]),
                    l.y.unwrap_or(c.rect[1]),
                    l.w.map_or(c.rect[2], |v| v as i32),
                    l.h.map_or(c.rect[3], |v| v as i32),
                ];
                if l.command.is_some() && c.rebindable {
                    c.command = l.command;
                }
            }
        }
        self.dirty = true;
    }
}

pub struct LayoutState {
    install: Option<PathBuf>,
    mod_dir: Option<PathBuf>,
    views: Vec<View>,
    current: usize,
    loaded_from: Option<Option<PathBuf>>,
    message: Option<String>,
    /// A scripted run opens the section.
    force_open: Option<bool>,
    /// The page shows the whole-UI editor instead of the button tool.
    doc_mode: bool,
    /// The whole-UI editor: a mod's own screens as one document (`doc`).
    doc: DocEditor,
}

impl Default for LayoutState {
    fn default() -> Self {
        LayoutState::new()
    }
}

impl LayoutState {
    pub fn new() -> LayoutState {
        LayoutState {
            install: None,
            mod_dir: None,
            views: SCREENS.iter().map(|(stem, _)| View::new(stem)).collect(),
            current: 0,
            loaded_from: None,
            message: None,
            force_open: None,
            doc_mode: false,
            doc: DocEditor::new(),
        }
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// The whole-UI editor's state (the scenario probes read it).
    pub fn doc_editor(&self) -> &DocEditor {
        &self.doc
    }

    pub fn force_open(&mut self) -> Option<bool> {
        self.force_open
    }

    fn view(&self) -> &View {
        &self.views[self.current.min(self.views.len() - 1)]
    }

    fn view_mut(&mut self) -> &mut View {
        let i = self.current.min(self.views.len() - 1);
        &mut self.views[i]
    }

    /// The current screen's controls.
    pub fn controls(&self) -> &[Control] {
        &self.view().controls
    }

    /// Give the current screen its controls (the preview does this once it has built the
    /// screen; a test does it directly).
    pub fn set_controls(&mut self, built: &[Built]) {
        let file = self.file();
        let view = self.view_mut();
        view.set_built(built);
        view.filled = true;
        if let Some(Ok(layout)) = file
            .and_then(|f| crate::staged::read(&f))
            .map(|b| ModLayout::parse(&b))
        {
            self.view_mut().overlay(&layout);
        }
    }

    /// The current screen's layout: only what differs from the game's own.
    pub fn layout(&self) -> ModLayout {
        self.view().layout()
    }

    fn file(&self) -> Option<PathBuf> {
        let stem = self.view().stem;
        self.mod_dir.as_ref().map(|d| d.join(layout_path(stem)))
    }

    /// Point the panel at an install and a mod folder; a changed folder re-reads the files.
    pub fn set_sources(&mut self, install: Option<&Path>, mod_dir: Option<&Path>) {
        // The whole-UI editor has its own document and script list under the same folder.
        self.doc.set_sources(install, mod_dir);
        self.install = install.map(Path::to_path_buf);
        let key = mod_dir.map(Path::to_path_buf);
        if self.loaded_from.as_ref() == Some(&key) {
            return;
        }
        self.loaded_from = Some(key);
        self.mod_dir = mod_dir.map(Path::to_path_buf);
        for v in &mut self.views {
            v.filled = false;
            if !v.controls.is_empty() {
                for c in &mut v.controls {
                    c.reset();
                }
            }
        }
        self.message = None;
    }

    /// Read the current screen's file over its controls (once the controls exist).
    fn read_file(&mut self) {
        let Some(file) = self.file() else { return };
        let Some(bytes) = crate::staged::read(&file) else {
            return;
        };
        match ModLayout::parse(&bytes) {
            Ok(layout) => {
                self.view_mut().overlay(&layout);
                self.message = Some(format!("Read {}.", file.display()));
            }
            Err(e) => self.message = Some(format!("{}: {e}", file.display())),
        }
    }

    /// Build the current screen's preview when it is missing.
    fn ensure_preview(&mut self) {
        if self.view().preview.is_some() || self.view().error.is_some() {
            return;
        }
        let Some(install) = self.install.clone() else {
            self.view_mut().error = Some(
                "The UI's art is read from an install: set SPELLFORCE_INSTALL, or open a map \
                 from the install."
                    .into(),
            );
            return;
        };
        let stem = self.view().stem;
        match Preview::build(stem, &install) {
            Ok(preview) => {
                let built = preview.controls.clone();
                let view = self.view_mut();
                view.set_built(&built);
                view.preview = Some(preview);
                view.filled = false;
            }
            Err(e) => self.view_mut().error = Some(format!("Could not build the screen: {e}")),
        }
    }

    /// Write the current screen's layout (or remove the file when nothing differs).
    ///
    /// The write goes into the project's staging store: the notice says **staged** while the work
    /// waits for the one Save (EDT-11), and says *saved* only on a path outside the project.
    pub fn save(&mut self) {
        let Some(file) = self.file() else {
            self.message =
                Some("Save the project first: the layout goes into the mod folder.".into());
            return;
        };
        let layout = self.layout();
        let result = if layout.is_empty() {
            crate::staged::remove(&file)
        } else {
            crate::staged::write(&file, layout.to_json().as_bytes())
        };
        self.message = Some(match result {
            Ok(()) if layout.is_empty() => {
                if crate::staged::is_pending(&file) {
                    format!("Staged the removal of {}; Save writes it.", file.display())
                } else {
                    "Nothing differs from the game: no layout file.".into()
                }
            }
            Ok(()) => {
                let controls = layout.controls.len();
                if crate::staged::is_pending(&file) {
                    format!(
                        "Staged {} ({} control{}); Save writes it into the project.",
                        file.display(),
                        controls,
                        crate::ui::widgets::plural_suffix(controls)
                    )
                } else {
                    format!(
                        "Saved {} ({} control{}).",
                        file.display(),
                        controls,
                        crate::ui::widgets::plural_suffix(controls)
                    )
                }
            }
            Err(e) => format!("Could not write {}: {e}", file.display()),
        });
    }

    /// Whether a screen's layout differs from the file the project holds (one Save writes it).
    pub fn has_unsaved(&self) -> bool {
        self.views.iter().any(|view| view.unsaved)
    }

    /// Write every screen that changed and return how many were written. The one Save calls this;
    /// a screen the user never moved writes nothing.
    pub fn save_changed(&mut self) -> Result<usize, String> {
        let current = self.current;
        let mut written = 0;
        for index in 0..self.views.len() {
            if !self.views.get(index).is_some_and(|view| view.unsaved) {
                continue;
            }
            self.current = index;
            let Some(file) = self.file() else {
                continue;
            };
            let layout = self.layout();
            let want = if layout.is_empty() {
                None
            } else {
                Some(layout.to_json())
            };
            let result = match &want {
                Some(json) => crate::staged::write(&file, json.as_bytes()),
                None => crate::staged::remove(&file),
            };
            result?;
            if let Some(view) = self.views.get_mut(index) {
                view.unsaved = false;
            }
            written += 1;
        }
        self.current = current;
        Ok(written)
    }

    /// A scripted run: `open`, `screen=STEM`, `select=NAME`, `move=NAME,X,Y`, `size=NAME,W,H`,
    /// `bind=NAME,COMMAND`, `reset=NAME`, `save`, and the whole-UI editor's `doc.…` steps
    /// ([`DocEditor::apply_step`]).
    pub fn apply_step(&mut self, step: &str) -> Result<(), String> {
        let (key, value) = step.split_once('=').unwrap_or((step, ""));
        // The whole-UI document's own vocabulary.
        if key.starts_with("doc.") {
            self.doc_mode = true;
            if key == "doc.open" {
                return Ok(());
            }
            return self.doc.apply_step(step);
        }
        let parts: Vec<&str> = value.split(',').collect();
        let num = |i: usize| -> Result<i32, String> {
            parts
                .get(i)
                .and_then(|s| s.trim().parse().ok())
                .ok_or_else(|| format!("layout step '{step}': number {i} missing"))
        };
        match key {
            "open" => self.force_open = Some(true),
            "save" => self.save(),
            "screen" => {
                self.current = self
                    .views
                    .iter()
                    .position(|v| v.stem == value)
                    .ok_or_else(|| format!("no screen '{value}'"))?;
                self.ensure_preview();
                if self.view().controls.is_empty() {
                    return Err(self
                        .view()
                        .error
                        .clone()
                        .unwrap_or_else(|| "no controls".into()));
                }
                if !self.view().filled {
                    self.view_mut().filled = true;
                    self.read_file();
                }
            }
            "select" | "move" | "size" | "bind" | "reset" => {
                let name = parts.first().copied().unwrap_or("");
                let idx = self
                    .view()
                    .controls
                    .iter()
                    .position(|c| c.name == name)
                    .ok_or_else(|| format!("no control '{name}'"))?;
                let view = self.view_mut();
                view.selected = idx;
                view.dirty = true;
                if key == "select" {
                    return Ok(());
                }
                view.unsaved = true;
                let fixed = view.controls[idx].fixed;
                if fixed {
                    return Err(format!("'{name}' is fixed: the game cannot move it"));
                }
                match key {
                    "move" => {
                        let (x, y) = (num(1)?, num(2)?);
                        let c = &mut self.view_mut().controls[idx];
                        c.rect[0] = x;
                        c.rect[1] = y;
                    }
                    "size" => {
                        let (w, h) = (num(1)?, num(2)?);
                        let c = &mut self.view_mut().controls[idx];
                        c.rect[2] = w.max(1);
                        c.rect[3] = h.max(1);
                    }
                    "bind" => {
                        let cmd = Command::from_name(parts.get(1).copied().unwrap_or(""))
                            .ok_or("not a command of the closed list")?;
                        let c = &mut self.view_mut().controls[idx];
                        if !c.rebindable {
                            return Err(format!("'{}' cannot be rebound", c.name));
                        }
                        c.command = Some(cmd);
                    }
                    _ => self.view_mut().controls[idx].reset(),
                }
            }
            other => return Err(format!("unknown layout step '{other}'")),
        }
        Ok(())
    }
}

/// The panel: screen picker, the screen's picture with the buttons on it, fields, Save layout.
pub fn layout_panel(
    ui: &mut egui::Ui,
    state: &mut LayoutState,
    install: Option<&Path>,
    mod_dir: Option<&Path>,
) {
    state.set_sources(install, mod_dir);
    ui.horizontal(|ui| {
        if ui.selectable_label(!state.doc_mode, "Buttons").clicked() {
            state.doc_mode = false;
        }
        if ui.selectable_label(state.doc_mode, "Whole UI").clicked() {
            state.doc_mode = true;
        }
    });
    if state.doc_mode {
        // The game screen under the canvas: the same preview the button tool builds, when the
        // document's screen is one the game wires (hud, main-menu, custom-campaigns).
        let stem = state
            .doc
            .screen()
            .map(|s| s.key.clone())
            .unwrap_or_default();
        if let Some((index, _)) = SCREENS
            .iter()
            .enumerate()
            .find(|(_, (key, _))| *key == stem.as_str())
        {
            state.current = index;
            state.ensure_preview();
        }
        let backdrop = state
            .views
            .get(state.current)
            .and_then(|view| view.texture.clone());
        state.doc.panel(ui, mod_dir, backdrop.as_ref());
        return;
    }
    ui.label(
        egui::RichText::new(
            "Move a screen's buttons and choose what each does. Only buttons that differ from the \
             game are saved, into ui/layout/<screen>.json of this mod.",
        )
        .small()
        .weak(),
    );
    ui.horizontal(|ui| {
        for (i, (_, title)) in SCREENS.iter().enumerate() {
            if ui.selectable_label(state.current == i, *title).clicked() {
                state.current = i;
            }
        }
    });
    state.ensure_preview();
    if !state.view().filled && state.view().preview.is_some() {
        state.view_mut().filled = true;
        state.read_file();
    }
    if let Some(error) = state.view().error.clone() {
        ui.label(egui::RichText::new(error).weak());
        return;
    }
    refresh_picture(ui.ctx(), state);

    let width = ui.available_width().clamp(320.0, 560.0);
    let scale = width / CANVAS.0;
    let (response, painter) = ui.allocate_painter(
        egui::vec2(CANVAS.0 * scale, CANVAS.1 * scale),
        egui::Sense::click_and_drag(),
    );
    let origin = response.rect.min;
    painter.rect_filled(response.rect, 2.0, crate::ui::style::EMBER_FORGE.bg0);
    if let Some(texture) = &state.view().texture {
        painter.image(
            texture.id(),
            response.rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            crate::ui::style::EMBER_FORGE.white,
        );
    }
    let to_screen = |r: [i32; 4]| {
        egui::Rect::from_min_size(
            origin + egui::vec2(r[0] as f32 * scale, r[1] as f32 * scale),
            egui::vec2(r[2] as f32 * scale, r[3] as f32 * scale),
        )
    };
    let view = state.view_mut();
    // Pick on press; a drag moves the picked button (a fixed one stays put).
    if response.drag_started() || response.clicked() {
        if let Some(p) = response.interact_pointer_pos() {
            if let Some(i) = view
                .controls
                .iter()
                .rposition(|c| to_screen(c.rect).contains(p))
            {
                view.selected = i;
            }
        }
    }
    if response.dragged() {
        let d = response.drag_delta() / scale;
        let selected = view.selected;
        if let Some(c) = view.controls.get_mut(selected).filter(|c| !c.fixed) {
            c.rect[0] += d.x.round() as i32;
            c.rect[1] += d.y.round() as i32;
            view.dirty = true;
            view.unsaved = true;
        }
    }
    let hover = response.hover_pos();
    let mut label_for: Option<(usize, egui::Rect)> = None;
    for (i, c) in view.controls.iter().enumerate() {
        let r = to_screen(c.rect);
        let picked = i == view.selected;
        let hovered = hover.is_some_and(|p| r.contains(p));
        let colour = if picked {
            crate::ui::style::EMBER_FORGE.picked
        } else if c.differs() {
            crate::ui::style::EMBER_FORGE.ok
        } else if c.fixed {
            crate::ui::style::EMBER_FORGE.layout_grey_fill
        } else {
            crate::ui::style::EMBER_FORGE.layout_blue_fill
        };
        painter.rect_stroke(
            r,
            1.0,
            egui::Stroke::new(if picked { 2.0 } else { 1.0 }, colour),
            egui::StrokeKind::Outside,
        );
        if picked || hovered {
            label_for = Some((i, r));
        }
    }
    // The name appears beside the picked (or hovered) button only: no overlapping labels.
    if let Some((i, r)) = label_for {
        if let Some(c) = view.controls.get(i) {
            let text = c.name.clone();
            let galley = painter.layout_no_wrap(
                text,
                egui::FontId::proportional(11.0),
                crate::ui::style::EMBER_FORGE.white,
            );
            let size = galley.size() + egui::vec2(8.0, 4.0);
            let mut pos = egui::pos2(r.right() + 4.0, r.center().y - size.y / 2.0);
            if pos.x + size.x > response.rect.right() {
                pos.x = (r.left() - 4.0 - size.x).max(response.rect.left());
            }
            let bg = egui::Rect::from_min_size(pos, size);
            painter.rect_filled(bg, 3.0, crate::ui::style::EMBER_FORGE.scrim);
            painter.galley(
                pos + egui::vec2(4.0, 2.0),
                galley,
                crate::ui::style::EMBER_FORGE.white,
            );
        }
    }
    ui.add_space(4.0);
    let view = state.view_mut();
    let selected = view.selected;
    let mut changed = false;
    if let Some(c) = view.controls.get_mut(selected) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(c.name.clone()).strong());
            ui.add_enabled_ui(!c.fixed, |ui| {
                let before = c.rect;
                ui.label("x");
                ui.add(egui::DragValue::new(&mut c.rect[0]).range(-4096..=4096));
                ui.label("y");
                ui.add(egui::DragValue::new(&mut c.rect[1]).range(-4096..=4096));
                ui.label("w");
                ui.add(egui::DragValue::new(&mut c.rect[2]).range(1..=4096));
                ui.label("h");
                ui.add(egui::DragValue::new(&mut c.rect[3]).range(1..=4096));
                changed |= before != c.rect;
            });
        });
        ui.horizontal(|ui| {
            if c.fixed {
                ui.label(
                    egui::RichText::new(
                        "fixed: its picture is drawn by the game outside the screen's widgets",
                    )
                    .weak(),
                );
            } else if c.rebindable {
                ui.label("Action");
                let before = c.command;
                let label = c.command.map_or("-", Command::name);
                egui::ComboBox::from_id_salt("uilayout-command")
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for cmd in Command::ALL {
                            ui.selectable_value(&mut c.command, Some(cmd), cmd.name());
                        }
                    });
                changed |= before != c.command;
            } else {
                ui.label(egui::RichText::new("this screen's action stays as it is").weak());
            }
            if !c.fixed && ui.button("Reset control").clicked() {
                c.reset();
                changed = true;
            }
        });
    }
    if changed {
        view.dirty = true;
        view.unsaved = true;
    }
    ui.horizontal(|ui| {
        if ui.button("Save layout").clicked() {
            state.save();
        }
        if ui.button("Reset all").clicked() {
            let view = state.view_mut();
            for c in &mut view.controls {
                c.reset();
            }
            view.dirty = true;
            view.unsaved = true;
        }
    });
    if let Some(m) = state.message() {
        ui.label(egui::RichText::new(m).small());
    }
}

/// Draw the screen again when the controls changed, and upload it.
fn refresh_picture(ctx: &egui::Context, state: &mut LayoutState) {
    let view = state.view_mut();
    if !view.dirty && view.texture.is_some() {
        return;
    }
    let layout = view.layout();
    let Some(preview) = view.preview.as_ref() else {
        return;
    };
    let Some((rgba, _)) = preview.render(&layout) else {
        return;
    };
    let image = egui::ColorImage::from_rgba_unmultiplied([1024, 768], &rgba);
    match view.texture.as_mut() {
        Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
        None => {
            view.texture = Some(ctx.load_texture(
                format!("uilayout-{}", view.stem),
                image,
                egui::TextureOptions::LINEAR,
            ))
        }
    }
    view.dirty = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("uilayout-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn built() -> Vec<Built> {
        let b = |name: &str, rect: [i32; 4], command: Option<Command>, fixed: bool| Built {
            name: name.into(),
            rect,
            command,
            fixed,
        };
        vec![
            b("Options", [900, 0, 100, 30], Some(Command::Options), false),
            b(
                "Monument",
                [731, 718, 28, 46],
                Some(Command::Monument),
                false,
            ),
            b(
                "Inventory",
                [797, 718, 28, 46],
                Some(Command::Inventory),
                false,
            ),
            b("Avatar", [12, 50, 54, 62], Some(Command::Avatar), true),
            b("Command(0)", [197, 718, 43, 43], None, true),
        ]
    }

    fn state(dir: &Path) -> LayoutState {
        let mut s = LayoutState::new();
        s.set_sources(None, Some(dir));
        s.set_controls(&built());
        s
    }

    #[test]
    fn untouched_controls_write_no_file() {
        let dir = temp("none");
        let mut s = state(&dir);
        s.save();
        assert!(!dir.join("ui/layout/hud.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Save layout" stages the file for the one Save; its notice must say so instead of the old
    /// "Saved …" that read as if the file were on disk (EDT-11).
    #[test]
    fn a_staged_layout_says_staged_not_saved() {
        let dir = temp("staged");
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::discard();
        let mut s = state(&dir);
        s.apply_step("move=Inventory,300,20").unwrap();
        s.save();
        let file = dir.join("ui/layout/hud.json");
        let message = s.message().unwrap_or_default().to_string();
        assert!(message.contains("Staged"), "{message}");
        assert!(message.contains("Save"), "{message}");
        assert!(!message.contains("Saved"), "{message}");
        assert!(!file.is_file(), "nothing reaches the disk before Save");
        assert!(crate::staged::is_pending(&file));
        crate::staged::discard();
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_and_rebind_save_and_reload() {
        let dir = temp("save");
        let mut s = state(&dir);
        s.apply_step("move=Inventory,300,20").unwrap();
        s.apply_step("bind=Monument,options").unwrap();
        s.save();
        let text = std::fs::read_to_string(dir.join("ui/layout/hud.json")).unwrap();
        let parsed = ModLayout::parse(text.as_bytes()).unwrap();
        assert_eq!(parsed.controls.len(), 2, "only the two changed: {text}");
        let again = state(&dir);
        let inv = again
            .controls()
            .iter()
            .find(|c| c.name == "Inventory")
            .unwrap();
        assert_eq!(&inv.rect[..2], &[300, 20]);
        let mut again = again;
        again.apply_step("reset=Inventory").unwrap();
        again.apply_step("reset=Monument").unwrap();
        again.save();
        assert!(!dir.join("ui/layout/hud.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fixed_controls_neither_move_nor_rebind() {
        let dir = temp("fixed");
        let mut s = state(&dir);
        assert!(s.apply_step("move=Avatar,1,2").is_err());
        assert!(s.apply_step("move=Command(0),1,2").is_err());
        assert!(s.apply_step("bind=Options,rm").is_err());
        assert!(s.layout().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
