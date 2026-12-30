// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole-UI editor: a mod's own screens as one document (`sf_ui::mod_ui`,
//! `ui/screens.json`).
//!
//! The Layouts page's upper tool moves the buttons the game already has. This one authors a
//! whole interface: screens of elements (panel, button, label, image, bar, list, minimap,
//! portrait, action grid, custom), each anchored to an edge, a corner or the centre, measured in
//! design units that scale with the window (about 1.5 at 1080p, 2.0 at 1440p/4K) so a wider
//! screen shows more world instead of a bigger frame.
//!
//! The canvas previews the document at the four widescreen resolutions of the redesign
//! ([`RESOLUTIONS`]); a click picks the topmost element, a drag moves it, the fields below set
//! its anchor, rectangle, text, art, action or Lua handler exactly. A scripted button names a
//! function of the mod's own Lua scripts: the picker lists the functions it finds under the
//! project's `script/` folder and marks a name the scripts do not define.
//!
//! Every edit is one undo step; the document is written into the project's mod folder with
//! [`crate::staged`], so the one Save (Ctrl+S) puts it in the mod and the package exports it with
//! the rest of the mod's files.
//!
//! # Scripted steps
//!
//! `layout:doc.add=panel`, `layout:doc.screen=hud`, `layout:doc.res=3440x1440`,
//! `layout:doc.pick=NAME`, `layout:doc.move=NAME,X,Y`, `layout:doc.size=NAME,W,H`,
//! `layout:doc.anchor=NAME,ANCHOR`, `layout:doc.text=NAME,TEXT`, `layout:doc.script=NAME,HANDLER`,
//! `layout:doc.action=NAME,COMMAND`, `layout:doc.undo`, `layout:doc.redo`, `layout:doc.save`
//! (`DocEditor::apply_step` lists them all).

use std::path::{Path, PathBuf};

use sf_ui::mod_layout::Command;
use sf_ui::mod_ui::{self, Anchor, Base, Element, Kind, ModUi, ScaleClass, ScreenDoc, UiAction};

use crate::ui::style::EMBER_FORGE;

/// The widescreen resolutions the redesign targets, in the order the picker lists them
/// (`target/briefs/uimock-common.md`): 16:9 at 1080p, 1440p and 4K, then 21:9.
pub const RESOLUTIONS: [(u32, u32); 4] = [(1920, 1080), (2560, 1440), (3840, 2160), (3440, 1440)];

/// The most undo steps kept.
pub const UNDO_STEPS: usize = 64;

/// The most script files scanned for handler names.
pub const MAX_SCRIPT_FILES: usize = 512;

/// The most bytes of one script read for handler names.
pub const MAX_SCRIPT_BYTES: usize = 2 << 20;

/// A Lua function the mod's scripts define, offered to a scripted element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handler {
    pub name: String,
    /// The script file it was found in, relative to the mod folder.
    pub file: String,
}

/// The whole-UI editor's state.
pub struct DocEditor {
    install: Option<PathBuf>,
    mod_dir: Option<PathBuf>,
    /// The mod folder the document was read from (a changed folder re-reads it).
    loaded_from: Option<PathBuf>,
    /// The document as edited.
    doc: ModUi,
    /// The screen shown, an index into [`DocEditor::doc`]'s screens.
    screen: usize,
    /// The picked element of the shown screen, by index.
    selected: Option<usize>,
    /// The resolution previewed, an index into [`RESOLUTIONS`].
    resolution: usize,
    /// The player's UI scale multiplier (the `View`'s).
    multiplier: f32,
    undo: Vec<ModUi>,
    redo: Vec<ModUi>,
    /// The document differs from the file (the one Save writes it).
    dirty: bool,
    /// The last thing the tool did or refused, for its status line.
    message: Option<String>,
    /// The Lua functions of the mod's scripts, and the folder they were read from.
    handlers: Vec<Handler>,
    handlers_from: Option<PathBuf>,
    /// The name field of "New screen" and "New element".
    new_screen: String,
    new_element: String,
    /// The drag in progress: the element, the pointer it started at, and its rectangle then.
    drag: Option<(usize, egui::Pos2, [i32; 4])>,
    /// The install's loading-screen art as the canvas backdrop, with the install it was made
    /// from (a real game picture read from the install, never a committed screenshot).
    backdrop: Option<(PathBuf, egui::TextureHandle)>,
    /// The mean brightness (0..=255) of that picture, for the scenario probe
    /// `layout.doc.backdrop`: a black canvas reads 0.
    backdrop_luma: u32,
}

impl Default for DocEditor {
    fn default() -> Self {
        DocEditor::new()
    }
}

impl DocEditor {
    pub fn new() -> DocEditor {
        DocEditor {
            install: None,
            mod_dir: None,
            loaded_from: None,
            doc: ModUi::default(),
            screen: 0,
            selected: None,
            resolution: 0,
            multiplier: 1.0,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
            message: None,
            handlers: Vec::new(),
            handlers_from: None,
            new_screen: "hud".to_string(),
            new_element: String::new(),
            drag: None,
            backdrop: None,
            backdrop_luma: 0,
        }
    }

    /// The mean brightness of the canvas's game picture (0 while none is loaded).
    pub fn backdrop_luma(&self) -> u32 {
        self.backdrop_luma
    }

    /// The document as edited.
    pub fn document(&self) -> &ModUi {
        &self.doc
    }

    /// The shown screen.
    pub fn screen(&self) -> Option<&ScreenDoc> {
        self.doc.screens.get(self.screen)
    }

    /// The picked element.
    pub fn selected(&self) -> Option<&Element> {
        self.screen()?.elements.get(self.selected?)
    }

    /// The resolution previewed.
    pub fn resolution(&self) -> (u32, u32) {
        RESOLUTIONS
            .get(self.resolution)
            .copied()
            .unwrap_or(RESOLUTIONS[0])
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// The Lua functions found for the picker.
    pub fn handlers(&self) -> &[Handler] {
        &self.handlers
    }

    /// The path the document is written to.
    pub fn file(&self) -> Option<PathBuf> {
        self.mod_dir.as_ref().map(|d| d.join(mod_ui::UI_PATH))
    }

    /// Point the tool at an install and a mod folder: a changed folder reads its document and
    /// its scripts.
    pub fn set_sources(&mut self, install: Option<&Path>, mod_dir: Option<&Path>) {
        self.install = install.map(Path::to_path_buf);
        let key = mod_dir.map(Path::to_path_buf);
        if self.loaded_from == key {
            return;
        }
        self.loaded_from = key.clone();
        self.mod_dir = key.clone();
        self.undo.clear();
        self.redo.clear();
        self.dirty = false;
        self.selected = None;
        self.screen = 0;
        self.doc = match key
            .as_ref()
            .and_then(|dir| crate::staged::read(&dir.join(mod_ui::UI_PATH)))
        {
            Some(bytes) => match ModUi::parse(&bytes) {
                Ok(doc) => doc,
                Err(e) => {
                    self.message = Some(format!("ui/screens.json: {e}"));
                    ModUi::default()
                }
            },
            None => ModUi::default(),
        };
        self.rescan_handlers();
    }

    /// Read the mod folder's scripts again and list their Lua functions.
    pub fn rescan_handlers(&mut self) {
        self.handlers_from = self.mod_dir.clone();
        self.handlers = match &self.mod_dir {
            Some(dir) => scan_handlers(dir),
            None => Vec::new(),
        };
    }

    /// The handler names the picker offers.
    fn handler_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for handler in &self.handlers {
            if !names.contains(&handler.name) {
                names.push(handler.name.clone());
            }
        }
        names
    }

    /// Whether a scripted name is one the mod's scripts define.
    pub fn handler_known(&self, name: &str) -> bool {
        self.handlers.iter().any(|h| h.name == name)
    }

    fn push_undo(&mut self) {
        self.undo.push(self.doc.clone());
        if self.undo.len() > UNDO_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    /// Undo one edit.
    pub fn undo(&mut self) -> bool {
        let Some(doc) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.doc, doc));
        self.dirty = true;
        self.clamp_choice();
        true
    }

    /// Redo one edit.
    pub fn redo(&mut self) -> bool {
        let Some(doc) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.doc, doc));
        self.dirty = true;
        self.clamp_choice();
        true
    }

    /// Keep the shown screen and the picked element inside the document after a change.
    fn clamp_choice(&mut self) {
        self.screen = self.screen.min(self.doc.screens.len().saturating_sub(1));
        let count = self.screen().map_or(0, |s| s.elements.len());
        self.selected = self.selected.filter(|i| *i < count);
    }

    /// Add a screen called `key` (empty).
    pub fn add_screen(&mut self, key: &str) {
        let key = key.trim();
        if key.is_empty() {
            self.message = Some("name the screen first".to_string());
            return;
        }
        if self.doc.screen(key).is_some() {
            self.message = Some(format!("the document already has a screen '{key}'"));
            return;
        }
        self.push_undo();
        self.doc.screens.push(ScreenDoc {
            key: key.to_string(),
            title: key.to_string(),
            base: Base::Empty,
            scale: ScaleClass::Ui,
            replaces: Vec::new(),
            elements: Vec::new(),
            extra: serde_json::Map::new(),
        });
        self.screen = self.doc.screens.len() - 1;
        self.selected = None;
        self.message = Some(format!("screen '{key}' added"));
    }

    /// Add an element of `kind` to the shown screen, named by the field or by its kind.
    pub fn add_element(&mut self, kind: Kind) {
        let Some(screen) = self.doc.screens.get(self.screen) else {
            self.message = Some("make or pick a screen first".to_string());
            return;
        };
        let wanted = self.new_element.trim().to_string();
        let base = if wanted.is_empty() {
            kind.name().to_string()
        } else {
            wanted
        };
        let mut name = base.clone();
        let mut n = 1usize;
        while screen
            .elements
            .iter()
            .any(|e| e.name == name || e.children.iter().any(|c| c.name == name))
        {
            name = format!("{base}-{n}");
            n += 1;
        }
        self.push_undo();
        if let Some(screen) = self.doc.screens.get_mut(self.screen) {
            let mut element = Element::new(name.clone(), kind);
            element.text = matches!(kind, Kind::Label | Kind::Button | Kind::List | Kind::Custom)
                .then(|| kind.name().to_string());
            screen.elements.push(element);
            self.selected = Some(screen.elements.len() - 1);
        }
        self.message = Some(format!("'{name}' added"));
    }

    /// Remove the picked element.
    pub fn delete_selected(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        if self.screen().is_none_or(|s| index >= s.elements.len()) {
            return;
        }
        self.push_undo();
        if let Some(screen) = self.doc.screens.get_mut(self.screen) {
            screen.elements.remove(index);
        }
        self.selected = None;
        self.message = Some("element removed".to_string());
    }

    /// Put an edited copy of the picked element back as one undo step.
    pub fn replace_selected(&mut self, element: Element) {
        let Some(index) = self.selected else {
            return;
        };
        if self.screen().and_then(|s| s.elements.get(index)) == Some(&element) {
            return;
        }
        self.push_undo();
        if let Some(screen) = self.doc.screens.get_mut(self.screen) {
            if let Some(slot) = screen.elements.get_mut(index) {
                *slot = element;
            }
        }
    }

    /// Move the picked element to `(x, y)` in design units, as one undo step.
    pub fn move_element(&mut self, index: usize, rect: [i32; 4]) {
        let Some(screen) = self.doc.screens.get_mut(self.screen) else {
            return;
        };
        let Some(element) = screen.elements.get_mut(index) else {
            return;
        };
        if element.rect == rect {
            return;
        }
        self.push_undo();
        if let Some(screen) = self.doc.screens.get_mut(self.screen) {
            if let Some(element) = screen.elements.get_mut(index) {
                element.rect = rect;
            }
        }
    }

    /// Write the document into the mod folder (staged for the one Save). An empty document
    /// removes the file.
    pub fn save(&mut self) {
        let Some(file) = self.file() else {
            self.message =
                Some("Save the project first: the document goes into the mod folder.".into());
            return;
        };
        let result = if self.doc.is_empty() {
            crate::staged::remove(&file)
        } else {
            crate::staged::write(&file, self.doc.to_json().as_bytes())
        };
        match result {
            Ok(()) => {
                self.dirty = false;
                let screens = self.doc.screens.len();
                self.message = Some(if self.doc.is_empty() {
                    "Nothing to draw: the document file is removed at Save.".to_string()
                } else if crate::staged::is_pending(&file) {
                    format!(
                        "Staged {} ({screens} screen{}); Save writes it into the project.",
                        file.display(),
                        crate::ui::widgets::plural_suffix(screens)
                    )
                } else {
                    format!(
                        "Saved {} ({screens} screen{}).",
                        file.display(),
                        crate::ui::widgets::plural_suffix(screens)
                    )
                });
            }
            Err(e) => self.message = Some(format!("Could not write {}: {e}", file.display())),
        }
    }

    /// One scripted step (`layout:doc.…`); see the module doc for the vocabulary.
    pub fn apply_step(&mut self, step: &str) -> Result<(), String> {
        let (key, value) = step.split_once('=').unwrap_or((step, ""));
        let parts: Vec<&str> = value.splitn(2, ',').collect();
        // Words and numbers both read the whole comma list (text keeps its commas through
        // splitn above).
        let fields: Vec<&str> = value.split(',').collect();
        let name = || {
            parts
                .first()
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let word = |i: usize| {
            fields
                .get(i)
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let number = |i: usize| -> Result<i32, String> {
            fields
                .get(i)
                .and_then(|s| s.trim().parse().ok())
                .ok_or_else(|| format!("doc step '{step}': number {i} missing"))
        };
        let element_of = |this: &DocEditor| -> Result<usize, String> {
            let wanted = name();
            this.screen()
                .and_then(|s| s.elements.iter().position(|e| e.name == wanted))
                .ok_or_else(|| format!("no element '{wanted}' on this screen"))
        };
        match key {
            "doc.undo" => {
                if !self.undo() {
                    return Err("nothing to undo".to_string());
                }
            }
            "doc.redo" => {
                if !self.redo() {
                    return Err("nothing to redo".to_string());
                }
            }
            "doc.save" => self.save(),
            "doc.new" => self.add_screen(&name()),
            "doc.screen" => {
                let wanted = name();
                self.screen = self
                    .doc
                    .screens
                    .iter()
                    .position(|s| s.key == wanted)
                    .ok_or_else(|| format!("no screen '{wanted}'"))?;
                self.selected = None;
            }
            "doc.res" => {
                let wanted = name();
                self.resolution = RESOLUTIONS
                    .iter()
                    .position(|(w, h)| format!("{w}x{h}") == wanted)
                    .ok_or_else(|| {
                        format!(
                            "no resolution '{wanted}' (1920x1080, 2560x1440, 3840x2160, 3440x1440)"
                        )
                    })?;
            }
            "doc.multiplier" => {
                let m: f32 = value
                    .trim()
                    .parse()
                    .map_err(|_| format!("doc.multiplier: bad number '{value}'"))?;
                self.multiplier = m.clamp(0.5, 3.0);
            }
            "doc.add" => {
                let wanted = name();
                let kind = Kind::from_name(&wanted)
                    .ok_or_else(|| format!("no element kind '{wanted}'"))?;
                self.add_element(kind);
            }
            "doc.pick" => self.selected = Some(element_of(self)?),
            "doc.move" => {
                let index = element_of(self)?;
                let (x, y) = (number(1)?, number(2)?);
                let mut rect = self
                    .screen()
                    .and_then(|s| s.elements.get(index))
                    .map(|e| e.rect)
                    .unwrap_or_default();
                rect[0] = x;
                rect[1] = y;
                self.move_element(index, rect);
            }
            "doc.size" => {
                let index = element_of(self)?;
                let (w, h) = (number(1)?, number(2)?);
                let mut rect = self
                    .screen()
                    .and_then(|s| s.elements.get(index))
                    .map(|e| e.rect)
                    .unwrap_or_default();
                rect[2] = w.max(1);
                rect[3] = h.max(1);
                self.move_element(index, rect);
            }
            "doc.anchor" => {
                let wanted = word(1);
                let anchor =
                    Anchor::from_name(&wanted).ok_or_else(|| format!("no anchor '{wanted}'"))?;
                self.edit_selected(|e| e.anchor = anchor);
            }
            "doc.text" => {
                let text = parts.get(1).map(|s| s.to_string()).unwrap_or_default();
                self.edit_selected(|e| e.text = Some(text.clone()));
            }
            "doc.font" => {
                let font = number(1)?.clamp(4, 9) as u8;
                self.edit_selected(|e| e.font = Some(font));
            }
            "doc.art" => {
                let art = parts
                    .get(1)
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                self.edit_selected(|e| e.art = (!art.is_empty()).then_some(art.clone()));
            }
            "doc.tooltip" => {
                let tip = parts.get(1).map(|s| s.to_string()).unwrap_or_default();
                self.edit_selected(|e| e.tooltip = (!tip.is_empty()).then_some(tip.clone()));
            }
            "doc.action" => {
                let wanted = word(1);
                let (action, ui_action) = if wanted.is_empty() || wanted == "none" {
                    (None, None)
                } else if let Some(command) = Command::from_name(&wanted) {
                    (Some(command), None)
                } else {
                    (
                        None,
                        Some(
                            UiAction::from_name(&wanted)
                                .ok_or_else(|| format!("no command '{wanted}'"))?,
                        ),
                    )
                };
                self.edit_selected(|e| {
                    e.action = action;
                    e.ui_action = ui_action;
                });
            }
            "doc.script" => {
                // `NAME,HANDLER`, or the picked element's handler when one value is given.
                let handler = if fields.len() > 1 { word(1) } else { name() };
                self.edit_selected(|e| e.script = (!handler.is_empty()).then_some(handler.clone()));
            }
            "doc.value" => {
                let value = number(1)?.clamp(0, 100) as u32;
                self.edit_selected(|e| e.value = Some(value));
            }
            "doc.visible" => {
                let on = fields.get(1).map(|s| s.trim() != "0").unwrap_or(true);
                self.edit_selected(|e| e.visible = on);
            }
            "doc.base" => {
                let wanted = name();
                let base = Base::from_name(&wanted)
                    .ok_or_else(|| format!("no base '{wanted}' (hud, menu, empty)"))?;
                self.push_undo();
                if let Some(screen) = self.doc.screens.get_mut(self.screen) {
                    screen.base = base;
                }
            }
            "doc.scale" => {
                let wanted = name();
                let class = ScaleClass::from_name(&wanted)
                    .ok_or_else(|| format!("no scale '{wanted}' (ui, fixed)"))?;
                self.push_undo();
                if let Some(screen) = self.doc.screens.get_mut(self.screen) {
                    screen.scale = class;
                }
            }
            "doc.source" => {
                let source = word(1);
                self.edit_selected(|e| e.source = (!source.is_empty()).then_some(source.clone()));
            }
            "doc.replaces" => {
                let names: Vec<String> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                self.push_undo();
                if let Some(screen) = self.doc.screens.get_mut(self.screen) {
                    screen.replaces = names;
                }
            }
            "doc.inset" => {
                let inset = number(1)?.clamp(0, 512) as u32;
                self.edit_selected(|e| e.inset = (inset > 0).then_some(inset));
            }
            "doc.delete" => self.delete_selected(),
            "doc.handlers" => self.rescan_handlers(),
            other => return Err(format!("unknown doc step '{other}'")),
        }
        Ok(())
    }

    /// Edit the picked element through `edit`, as one undo step.
    fn edit_selected(&mut self, edit: impl FnOnce(&mut Element)) {
        let Some(mut element) = self.selected().cloned() else {
            return;
        };
        edit(&mut element);
        self.replace_selected(element);
    }

    /// The install's loading-screen art as a dark backdrop for the canvas, made once per
    /// install: a real game picture read from the install (never a committed screenshot).
    fn game_backdrop(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        let install = self.install.clone()?;
        if let Some((from, texture)) = &self.backdrop {
            if *from == install {
                return Some(texture.clone());
            }
        }
        let mut loader =
            sf_ui::assets::AssetLoader::new(crate::install::InstallArt::open(&install, None));
        let screen = sf_ui::loading::build(&mut loader, 0, "").ok()?;
        let fonts = sf_ui::text::FontSet::load(&mut loader, 768, &[6, 7, 8]).ok()?;
        let (surface, _) = sf_ui::render_filling(&screen, &fonts, 1024, 768).ok()?;
        let rgba = surface.rgba8();
        let pixels = (rgba.len() / 4).max(1) as u64;
        let (texels, _) = rgba.as_chunks::<4>();
        let sum: u64 = texels
            .iter()
            .map(|[r, g, b, _]| (u64::from(*r) + u64::from(*g) + u64::from(*b)) / 3)
            .sum();
        self.backdrop_luma = u32::try_from(sum / pixels).unwrap_or(0);
        let image = egui::ColorImage::from_rgba_unmultiplied([1024, 768], rgba);
        let texture = ctx.load_texture(
            format!("uidoc-backdrop-{}", install.display()),
            image,
            egui::TextureOptions::LINEAR,
        );
        self.backdrop = Some((install, texture.clone()));
        Some(texture)
    }

    /// The canvas: the document's screen at the picked resolution, the picked element outlined,
    /// over the game screen's own preview when one is built (darkened, so the elements read).
    fn canvas(&mut self, ui: &mut egui::Ui, backdrop: Option<&egui::TextureHandle>) {
        let Some(screen) = self.screen().cloned() else {
            ui.label(egui::RichText::new("No screen yet: make one on the left.").weak());
            return;
        };
        let (width, height) = self.resolution();
        let view = mod_ui::View {
            width,
            height,
            multiplier: self.multiplier,
        };
        let compiled = mod_ui::compile(&screen, view, &mod_ui::Skins::default());
        // The game screen under the canvas: for a HUD the install's own art (the world shows
        // through a HUD, and the button tool's HUD preview is black where the world goes); for
        // a menu the button tool's preview when it is built; else the loading-screen art.
        let fallback = self.game_backdrop(ui.ctx());
        let backdrop = if screen.base == Base::Hud {
            fallback.as_ref().or(backdrop)
        } else {
            backdrop.or(fallback.as_ref())
        };
        let avail = ui.available_width().max(160.0);
        // The preview keeps its aspect and never eats the page: the fields stay reachable
        // below it on a short window.
        let scale = (avail / width as f32).min(460.0 / height as f32);
        let size = egui::vec2(width as f32 * scale, height as f32 * scale);
        let (response, painter) = ui.allocate_painter(size, egui::Sense::click_and_drag());
        let origin = response.rect.min;
        painter.rect_filled(response.rect, 2.0, EMBER_FORGE.bg0);
        if let Some(backdrop) = backdrop {
            painter.image(
                backdrop.id(),
                response.rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                // Dimmed: the elements' own fills and text must read over it.
                egui::Color32::from_rgb(150, 150, 150),
            );
        }
        // The design-unit grid, every 100 units.
        let unit = view.unit() * scale;
        if unit > 2.0 {
            let step = 100.0 * unit;
            let mut at = 0.0;
            while at < size.x {
                painter.line_segment(
                    [
                        origin + egui::vec2(at, 0.0),
                        origin + egui::vec2(at, size.y),
                    ],
                    egui::Stroke::new(0.5, EMBER_FORGE.line),
                );
                at += step;
            }
            let mut at = 0.0;
            while at < size.y {
                painter.line_segment(
                    [
                        origin + egui::vec2(0.0, at),
                        origin + egui::vec2(size.x, at),
                    ],
                    egui::Stroke::new(0.5, EMBER_FORGE.line),
                );
                at += step;
            }
        }
        let to_canvas = |r: sf_render::hud::Rect| {
            egui::Rect::from_min_size(
                origin + egui::vec2(r.x as f32 * scale, r.y as f32 * scale),
                egui::vec2(r.w as f32 * scale, r.h as f32 * scale),
            )
        };
        let picked_name = self.selected().map(|e| e.name.clone());
        for (name, rect) in &compiled.rects {
            let r = to_canvas(*rect);
            let element = screen.elements.iter().find(|e| &e.name == name);
            let picked = picked_name.as_deref() == Some(name.as_str());
            let kind = element.map(|e| e.kind);
            // A fill per kind, so an author reads a screen at a glance: leather panels, gold
            // buttons, a green bar, a black minimap, a teal portrait, a red command grid.
            let (fill, ink) = match kind {
                Some(Kind::Panel | Kind::List) => (
                    egui::Color32::from_rgba_unmultiplied(58, 46, 28, 220),
                    EMBER_FORGE.text,
                ),
                Some(Kind::Button | Kind::Custom) => (
                    egui::Color32::from_rgba_unmultiplied(122, 94, 36, 235),
                    EMBER_FORGE.white,
                ),
                Some(Kind::Label) => (egui::Color32::TRANSPARENT, EMBER_FORGE.text),
                Some(Kind::Image) => (
                    egui::Color32::from_rgba_unmultiplied(40, 48, 40, 200),
                    EMBER_FORGE.text,
                ),
                Some(Kind::Portrait) => (
                    egui::Color32::from_rgba_unmultiplied(30, 64, 72, 220),
                    EMBER_FORGE.text,
                ),
                Some(Kind::Minimap | Kind::Dial) => (
                    egui::Color32::from_rgba_unmultiplied(12, 14, 12, 230),
                    EMBER_FORGE.text,
                ),
                Some(Kind::Bar) => (
                    egui::Color32::from_rgba_unmultiplied(34, 74, 40, 220),
                    EMBER_FORGE.text,
                ),
                Some(Kind::ActionGrid) => (
                    egui::Color32::from_rgba_unmultiplied(74, 34, 34, 220),
                    EMBER_FORGE.text,
                ),
                None => (EMBER_FORGE.bg2, EMBER_FORGE.text),
            };
            let fill = element
                .and_then(|e| e.colour)
                .map(|[r, g, b, a]| egui::Color32::from_rgba_unmultiplied(r, g, b, a))
                .unwrap_or(fill);
            if fill != egui::Color32::TRANSPARENT {
                painter.rect_filled(r, 1.5, fill);
            }
            if kind == Some(Kind::Bar) {
                let value = element.and_then(|e| e.value).unwrap_or(50).min(100);
                let filled = egui::Rect::from_min_size(
                    r.min,
                    egui::vec2(r.width() * value as f32 / 100.0, r.height()),
                );
                painter.rect_filled(filled, 1.0, egui::Color32::from_rgb(103, 199, 108));
            }
            painter.rect_stroke(
                r,
                1.5,
                egui::Stroke::new(
                    if picked { 2.0 } else { 1.0 },
                    if picked {
                        EMBER_FORGE.picked
                    } else {
                        EMBER_FORGE.accent_dark
                    },
                ),
                egui::StrokeKind::Inside,
            );
            if let Some(element) = element {
                let text = element.text.clone().unwrap_or_default();
                let inner = r.shrink(3.0);
                if !text.is_empty() && inner.height() > 8.0 {
                    painter.with_clip_rect(inner).text(
                        inner.min,
                        egui::Align2::LEFT_TOP,
                        text,
                        egui::FontId::proportional(11.0),
                        ink,
                    );
                }
            }
        }
        if response.clicked() || response.drag_started() {
            if let Some(p) = response.interact_pointer_pos() {
                let picked = compiled
                    .rects
                    .iter()
                    .rev()
                    .find(|(_, rect)| to_canvas(*rect).contains(p))
                    .and_then(|(name, _)| screen.elements.iter().position(|e| &e.name == name));
                self.selected = picked;
                if let Some(index) = picked {
                    let rect = screen
                        .elements
                        .get(index)
                        .map(|e| e.rect)
                        .unwrap_or_default();
                    self.drag = Some((index, p, rect));
                }
            }
        }
        if response.dragged() {
            if let (Some((index, from, rect)), Some(at)) =
                (self.drag, response.interact_pointer_pos())
            {
                let unit = view.unit() * scale;
                if unit > 0.0 {
                    let delta = (at - from) / unit;
                    let moved = [
                        rect[0] + delta.x.round() as i32,
                        rect[1] + delta.y.round() as i32,
                        rect[2],
                        rect[3],
                    ];
                    // While dragging, the document follows without one undo step per frame:
                    // the drag's start is the undo point.
                    if let Some(screen) = self.doc.screens.get_mut(self.screen) {
                        if let Some(element) = screen.elements.get_mut(index) {
                            element.rect = moved;
                            self.dirty = true;
                        }
                    }
                }
            }
        }
        if response.drag_stopped() {
            if let Some((index, _, before)) = self.drag.take() {
                let after = self
                    .screen()
                    .and_then(|s| s.elements.get(index))
                    .map(|e| e.rect)
                    .unwrap_or(before);
                if after != before {
                    // Restore the start and redo the move as one step.
                    if let Some(screen) = self.doc.screens.get_mut(self.screen) {
                        if let Some(element) = screen.elements.get_mut(index) {
                            element.rect = before;
                        }
                    }
                    self.move_element(index, after);
                }
            }
        }
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(format!(
                "{width} x {height}: one unit is {:.2} px{}",
                view.unit(),
                if view.logical() != (width, height) {
                    format!(" (logical {} x {})", view.logical().0, view.logical().1)
                } else {
                    String::new()
                }
            ))
            .small()
            .weak(),
        );
    }

    /// The panel: the document's screens and the canvas on the left, the fields on the right.
    pub fn panel(
        &mut self,
        ui: &mut egui::Ui,
        mod_dir: Option<&Path>,
        backdrop: Option<&egui::TextureHandle>,
    ) {
        // The sources are kept current by the page (it has the install and the mod folder).
        let _ = mod_dir;
        ui.separator();
        ui.label(egui::RichText::new("Whole UI (a mod's own screens)").strong());
        ui.label(
            egui::RichText::new(
                "Author a whole interface, not only the buttons the game has: screens of panels, \
                 buttons, labels, bars and scripted elements, anchored to the window's edges and \
                 scaled per resolution. Written into ui/screens.json of this mod.",
            )
            .small()
            .weak(),
        );
        if self.mod_dir.is_none() {
            ui.label(
                egui::RichText::new(
                    "Save the project first: the document goes into its mod folder.",
                )
                .small(),
            );
        }
        ui.horizontal(|ui| {
            if ui.button("Undo").clicked() {
                self.undo();
            }
            if ui.button("Redo").clicked() {
                self.redo();
            }
            if ui.button("Save document").clicked() {
                self.save();
            }
            if self.dirty {
                ui.label(
                    egui::RichText::new("unsaved")
                        .small()
                        .color(EMBER_FORGE.warn),
                );
            }
        });
        ui.horizontal(|ui| {
            ui.label("Screen");
            let current = self.screen().map(|s| s.title.clone()).unwrap_or_default();
            egui::ComboBox::from_id_salt("uidoc-screen")
                .selected_text(if current.is_empty() {
                    "-".to_string()
                } else {
                    current
                })
                .show_ui(ui, |ui| {
                    let titles: Vec<(usize, String)> = self
                        .doc
                        .screens
                        .iter()
                        .enumerate()
                        .map(|(i, s)| (i, s.title.clone()))
                        .collect();
                    for (index, title) in titles {
                        if ui.selectable_label(self.screen == index, title).clicked() {
                            self.screen = index;
                            self.selected = None;
                        }
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut self.new_screen)
                    .desired_width(80.0)
                    .hint_text("hud"),
            );
            if ui.button("New screen").clicked() {
                let key = self.new_screen.clone();
                self.add_screen(&key);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Resolution");
            for (index, (w, h)) in RESOLUTIONS.iter().enumerate() {
                if ui
                    .selectable_label(self.resolution == index, format!("{w}x{h}"))
                    .clicked()
                {
                    self.resolution = index;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("UI scale");
            ui.add(egui::Slider::new(&mut self.multiplier, 0.5..=3.0).step_by(0.05));
            if let Some(screen) = self.screen() {
                ui.label(
                    egui::RichText::new(format!("{} · {}", screen.key, screen.scale.name()))
                        .small(),
                );
            }
        });
        if let Some(screen) = self.screen().cloned() {
            let mut base = screen.base;
            let mut scale = screen.scale;
            let mut title = screen.title.clone();
            let mut replaces = screen.replaces.join(",");
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label("Base");
                for b in [Base::Hud, Base::Menu, Base::Empty] {
                    if ui.selectable_label(base == b, b.name()).clicked() {
                        base = b;
                        changed = true;
                    }
                }
                ui.label("Scale");
                for s in [ScaleClass::Ui, ScaleClass::Fixed] {
                    if ui.selectable_label(scale == s, s.name()).clicked() {
                        scale = s;
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Title");
                changed |= ui.text_edit_singleline(&mut title).changed();
                ui.label("Replaces");
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut replaces)
                            .desired_width(120.0)
                            .hint_text("hud"),
                    )
                    .changed();
                ui.label(
                    egui::RichText::new("(the game screens it draws instead of, comma separated)")
                        .small()
                        .weak(),
                );
            });
            if changed {
                self.push_undo();
                if let Some(slot) = self.doc.screens.get_mut(self.screen) {
                    slot.base = base;
                    slot.scale = scale;
                    slot.title = title;
                    slot.replaces = replaces
                        .split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string)
                        .collect();
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Add");
            for kind in Kind::ALL {
                if ui.small_button(kind.name()).clicked() {
                    self.add_element(kind);
                }
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.new_element)
                    .desired_width(90.0)
                    .hint_text("name"),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Element");
            let names: Vec<String> = self
                .screen()
                .map(|s| s.elements.iter().map(|e| e.name.clone()).collect())
                .unwrap_or_default();
            let selected = self.selected().map(|e| e.name.clone()).unwrap_or_default();
            egui::ComboBox::from_id_salt("uidoc-element")
                .selected_text(if selected.is_empty() {
                    "-".to_string()
                } else {
                    selected
                })
                .show_ui(ui, |ui| {
                    for (index, name) in names.iter().enumerate() {
                        if ui
                            .selectable_label(self.selected == Some(index), name)
                            .clicked()
                        {
                            self.selected = Some(index);
                        }
                    }
                });
            if ui.button("Delete").clicked() {
                self.delete_selected();
            }
        });
        self.canvas(ui, backdrop);
        self.fields(ui);
        if let Some(message) = self.message() {
            ui.label(egui::RichText::new(message).small());
        }
    }

    /// The picked element's fields.
    fn fields(&mut self, ui: &mut egui::Ui) {
        let Some(original) = self.selected().cloned() else {
            return;
        };
        let mut element = original.clone();
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("Name");
            changed |= ui.text_edit_singleline(&mut element.name).changed();
            ui.label("Kind");
            egui::ComboBox::from_id_salt("uidoc-kind")
                .selected_text(element.kind.name())
                .show_ui(ui, |ui| {
                    for kind in Kind::ALL {
                        if ui
                            .selectable_label(element.kind == kind, kind.name())
                            .clicked()
                        {
                            element.kind = kind;
                            changed = true;
                        }
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label("Anchor");
            egui::ComboBox::from_id_salt("uidoc-anchor")
                .selected_text(element.anchor.name())
                .show_ui(ui, |ui| {
                    for anchor in Anchor::ALL {
                        if ui
                            .selectable_label(element.anchor == anchor, anchor.name())
                            .clicked()
                        {
                            element.anchor = anchor;
                            changed = true;
                        }
                    }
                });
            ui.label("x");
            changed |= ui
                .add(egui::DragValue::new(&mut element.rect[0]).range(-4096..=4096))
                .changed();
            ui.label("y");
            changed |= ui
                .add(egui::DragValue::new(&mut element.rect[1]).range(-4096..=4096))
                .changed();
            ui.label("w");
            changed |= ui
                .add(egui::DragValue::new(&mut element.rect[2]).range(1..=4096))
                .changed();
            ui.label("h");
            changed |= ui
                .add(egui::DragValue::new(&mut element.rect[3]).range(1..=4096))
                .changed();
        });
        ui.horizontal(|ui| {
            ui.label("Text");
            let mut text = element.text.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut text).changed() {
                element.text = (!text.is_empty()).then_some(text);
                changed = true;
            }
            ui.label("Font");
            let mut font = element.font.unwrap_or(7);
            if ui
                .add(egui::DragValue::new(&mut font).range(4..=9))
                .changed()
            {
                element.font = Some(font);
                changed = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Art");
            let mut art = element.art.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut art).changed() {
                element.art = (!art.trim().is_empty()).then_some(art.trim().to_string());
                changed = true;
            }
            ui.label("Colour");
            let mut colour = element
                .colour
                .map(|[r, g, b, a]| format!("#{r:02x}{g:02x}{b:02x}{a:02x}"))
                .unwrap_or_default();
            if ui
                .add(egui::TextEdit::singleline(&mut colour).desired_width(90.0))
                .changed()
            {
                element.colour = parse_colour(&colour);
                changed = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Tooltip");
            let mut tip = element.tooltip.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut tip).changed() {
                element.tooltip = (!tip.is_empty()).then_some(tip);
                changed = true;
            }
            ui.label("Value");
            let mut value = element.value.unwrap_or(50);
            if ui.add(egui::Slider::new(&mut value, 0..=100)).changed() {
                element.value = Some(value);
                changed = true;
            }
            changed |= ui.checkbox(&mut element.visible, "visible").changed();
        });
        ui.horizontal(|ui| {
            ui.label("Action");
            let shown = element
                .action
                .map(|c| c.name().to_string())
                .or_else(|| element.ui_action.map(UiAction::name))
                .unwrap_or_else(|| "none".to_string());
            egui::ComboBox::from_id_salt("uidoc-action")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            element.action.is_none() && element.ui_action.is_none(),
                            "none",
                        )
                        .clicked()
                    {
                        element.action = None;
                        element.ui_action = None;
                        changed = true;
                    }
                    for command in Command::ALL {
                        if ui
                            .selectable_label(element.action == Some(command), command.name())
                            .clicked()
                        {
                            element.action = Some(command);
                            element.ui_action = None;
                            changed = true;
                        }
                    }
                    // The HUD's group tabs, Idle/Army and the main menu's buttons.
                    for action in UiAction::all() {
                        if ui
                            .selectable_label(element.ui_action == Some(action), action.name())
                            .clicked()
                        {
                            element.action = None;
                            element.ui_action = Some(action);
                            changed = true;
                        }
                    }
                });
            ui.label("Lua handler");
            let known = self.handler_names();
            let mut script = element.script.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("uidoc-script")
                .selected_text(if script.is_empty() {
                    "-".to_string()
                } else {
                    script.clone()
                })
                .show_ui(ui, |ui| {
                    if ui.selectable_label(script.is_empty(), "-").clicked() {
                        script.clear();
                        changed = true;
                    }
                    for name in &known {
                        if ui.selectable_label(&script == name, name).clicked() {
                            script = name.clone();
                            changed = true;
                        }
                    }
                });
            if ui.text_edit_singleline(&mut script).changed() {
                element.script = (!script.trim().is_empty()).then_some(script.trim().to_string());
                changed = true;
            }
            if let Some(name) = &element.script {
                if !self.handler_known(name) {
                    ui.label(
                        egui::RichText::new("the mod's scripts do not define it")
                            .small()
                            .color(EMBER_FORGE.warn),
                    );
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Live source");
            let mut source = element.source.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut source).changed() {
                element.source = (!source.trim().is_empty()).then_some(source.trim().to_string());
                changed = true;
            }
            ui.label("Inset");
            let mut inset = element.inset.unwrap_or(0);
            if ui
                .add(egui::DragValue::new(&mut inset).range(0..=512))
                .changed()
            {
                element.inset = (inset > 0).then_some(inset);
                changed = true;
            }
            ui.label(
                egui::RichText::new("(source: resource.0, selection.life, ...; inset: nine-slice)")
                    .small()
                    .weak(),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Min width");
            changed |= ui
                .add(egui::DragValue::new(&mut element.min_width).range(0..=8192))
                .changed();
            ui.label("Max width");
            changed |= ui
                .add(egui::DragValue::new(&mut element.max_width).range(0..=8192))
                .changed();
            ui.label(
                egui::RichText::new("(0: any window width, in design units)")
                    .small()
                    .weak(),
            );
        });
        // A closed frame, the inner padding, a bar's fill colour and text wrapping (UI-MOD-18).
        let hex = |c: Option<[u8; 4]>| {
            c.map(|[r, g, b, a]| format!("#{r:02x}{g:02x}{b:02x}{a:02x}"))
                .unwrap_or_default()
        };
        ui.horizontal(|ui| {
            ui.label("Border");
            let mut border = hex(element.border);
            if ui
                .add(egui::TextEdit::singleline(&mut border).desired_width(90.0))
                .changed()
            {
                element.border = parse_colour(&border);
                changed = true;
            }
            let mut width = element.border_width.unwrap_or(1);
            if ui
                .add(egui::DragValue::new(&mut width).range(1..=16))
                .changed()
            {
                element.border_width = Some(width);
                changed = true;
            }
            ui.label("Padding");
            let mut padding = element.padding.unwrap_or(0);
            if ui
                .add(egui::DragValue::new(&mut padding).range(0..=256))
                .changed()
            {
                element.padding = (padding > 0).then_some(padding);
                changed = true;
            }
            ui.label("Bar fill");
            let mut fill = hex(element.fill);
            if ui
                .add(egui::TextEdit::singleline(&mut fill).desired_width(90.0))
                .changed()
            {
                element.fill = parse_colour(&fill);
                changed = true;
            }
            changed |= ui.checkbox(&mut element.wrap, "wrap").changed();
            changed |= ui
                .checkbox(&mut element.fit, "fit")
                .on_hover_text("Shrink to the children that show (plus the padding).")
                .changed();
            let mut fixed = element.scale == Some(ScaleClass::Fixed);
            if ui.checkbox(&mut fixed, "canvas (fixed)").changed() {
                element.scale = fixed.then_some(ScaleClass::Fixed);
                changed = true;
            }
        });
        if changed {
            self.replace_selected(element);
        }
    }
}

/// `#rrggbb` or `#rrggbbaa` as a colour, or `None`.
pub fn parse_colour(text: &str) -> Option<[u8; 4]> {
    let trimmed = text.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok();
    Some([
        byte(0)?,
        byte(2)?,
        byte(4)?,
        if hex.len() == 8 { byte(6)? } else { 255 },
    ])
}

/// Every Lua function the mod's scripts define, bounded: the `function name(` and
/// `name = function` forms, global only (a `local function` is not reachable by name).
pub fn scan_handlers(mod_dir: &Path) -> Vec<Handler> {
    let mut files = Vec::new();
    walk_scripts(&mod_dir.join("script"), &mut files, 0);
    files.sort();
    let mut handlers: Vec<Handler> = Vec::new();
    for file in files.iter().take(MAX_SCRIPT_FILES) {
        let Ok(bytes) = std::fs::read(file) else {
            continue;
        };
        let bytes = bytes.get(..MAX_SCRIPT_BYTES).unwrap_or(&bytes);
        let text = String::from_utf8_lossy(bytes);
        let relative = file
            .strip_prefix(mod_dir)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with("--") {
                continue;
            }
            let Some(name) = function_name(line) else {
                continue;
            };
            if handlers.iter().any(|h| h.name == name) {
                continue;
            }
            handlers.push(Handler {
                name,
                file: relative.clone(),
            });
        }
    }
    handlers.sort_by(|a, b| a.name.cmp(&b.name));
    handlers
}

/// The global function a line defines, if it does.
fn function_name(line: &str) -> Option<String> {
    let valid = |name: &str| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':'))
            && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
    };
    if let Some(rest) = line.strip_prefix("function ") {
        let name = rest.split('(').next()?.trim();
        return valid(name).then(|| name.to_string());
    }
    // `name = function(...)`: the other form of a global function definition.
    let (lhs, rhs) = line.split_once('=')?;
    if lhs.trim_end().ends_with(['=', '~', '<', '>']) {
        return None;
    }
    rhs.trim_start()
        .starts_with("function")
        .then(|| lhs.trim())
        .filter(|name| valid(name))
        .map(str::to_string)
}

fn walk_scripts(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 6 || out.len() >= MAX_SCRIPT_FILES {
        return;
    }
    for entry in crate::staged::read_dir(dir) {
        if out.len() >= MAX_SCRIPT_FILES {
            return;
        }
        if crate::staged::is_dir(&entry) {
            walk_scripts(&entry, out, depth + 1);
        } else if entry.extension().is_some_and(|e| e == "lua") {
            out.push(entry);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("uidoc-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_document_round_trips_through_the_editor() {
        let dir = temp("round");
        let mut doc = DocEditor::new();
        doc.set_sources(None, Some(&dir));
        doc.apply_step("doc.new=hud").unwrap();
        doc.apply_step("doc.add=panel").unwrap();
        doc.apply_step("doc.anchor=panel,bottom-center").unwrap();
        doc.apply_step("doc.move=panel,0,0").unwrap();
        doc.apply_step("doc.size=panel,1280,108").unwrap();
        doc.apply_step("doc.add=button").unwrap();
        doc.apply_step("doc.text=button,Pause").unwrap();
        doc.apply_step("doc.script=button,ui.pause").unwrap();
        doc.save();
        assert!(!doc.is_dirty());
        let file = dir.join(mod_ui::UI_PATH);
        let bytes = crate::staged::read(&file).unwrap();
        let parsed = ModUi::parse(&bytes).unwrap();
        let screen = parsed.screen("hud").unwrap();
        assert_eq!(screen.elements.len(), 2);
        assert_eq!(screen.elements[1].script.as_deref(), Some("ui.pause"));
        // A re-open reads the same document.
        let mut again = DocEditor::new();
        again.set_sources(None, Some(&dir));
        assert_eq!(again.screen().unwrap().elements.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_edit_is_one_undo_step() {
        let dir = temp("undo");
        let mut doc = DocEditor::new();
        doc.set_sources(None, Some(&dir));
        doc.apply_step("doc.new=hud").unwrap();
        doc.apply_step("doc.add=panel").unwrap();
        doc.apply_step("doc.move=panel,40,50").unwrap();
        assert_eq!(doc.undo_depth(), 3);
        doc.undo();
        assert_eq!(doc.screen().unwrap().elements[0].rect, [0, 0, 100, 40]);
        doc.undo();
        assert_eq!(doc.screen().unwrap().elements.len(), 0);
        doc.redo();
        assert_eq!(doc.screen().unwrap().elements.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_name_is_checked_against_the_mods_scripts() {
        let dir = temp("scripts");
        std::fs::create_dir_all(dir.join("script/mod")).unwrap();
        std::fs::write(
            dir.join("script/mod/ui.lua"),
            "-- a comment\nfunction ui.pause()\nend\nlocal function helper()\nend\nui.go = function() end\n",
        )
        .unwrap();
        let handlers = scan_handlers(&dir);
        let names: Vec<&str> = handlers.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["ui.go", "ui.pause"]);
        let mut doc = DocEditor::new();
        doc.set_sources(None, Some(&dir));
        assert!(doc.handler_known("ui.pause"));
        assert!(!doc.handler_known("ui.missing"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_colour_field_reads_the_two_forms() {
        assert_eq!(parse_colour("#102030"), Some([0x10, 0x20, 0x30, 255]));
        assert_eq!(parse_colour("#10203040"), Some([0x10, 0x20, 0x30, 0x40]));
        assert_eq!(parse_colour("102030"), Some([0x10, 0x20, 0x30, 255]));
        assert_eq!(parse_colour("#12345"), None);
        assert_eq!(parse_colour(""), None);
    }

    /// Every caption fits inside its element, measured with the real font faces at each
    /// resolution, and every element lies inside the window: a label whose text wraps past its
    /// frame (or runs out of it) is a visible defect, not a matter of taste.
    #[test]
    fn text_fits_its_element_and_elements_fit_the_window() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            return; // no install: the font sheets are the game's
        };
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/ui-combined");
        let ui = ModUi::parse(&std::fs::read(root.join(mod_ui::UI_PATH)).unwrap()).unwrap();
        use sf_ui::widget::{Align, Widget};
        for screen in &ui.screens {
            for (width, height) in RESOLUTIONS {
                let mut loader = sf_ui::assets::AssetLoader::new(crate::install::InstallArt::open(
                    &install, None,
                ));
                let Ok(fonts) = sf_ui::text::FontSet::load(&mut loader, height, &[6, 7, 8, 9])
                else {
                    continue;
                };
                let view = mod_ui::View::new(width, height);
                let compiled = mod_ui::compile(screen, view, &mod_ui::Skins::default());
                for (name, rect) in &compiled.rects {
                    assert!(
                        rect.x >= 0
                            && rect.y >= 0
                            && rect.x + rect.w as i32 <= width as i32
                            && rect.y + rect.h as i32 <= height as i32,
                        "{}: '{name}' is outside the {width}x{height} window: {rect:?}",
                        screen.key
                    );
                }
                // The children of host-drawn elements (a portrait's level badge, a cell's
                // count) are text too, drawn over the host's content.
                for widget in compiled
                    .screen
                    .widgets()
                    .iter()
                    .chain(compiled.overlay.widgets())
                {
                    let (rect, text, font, align) = match widget {
                        Widget::Label(l) => (l.rect, l.text.as_str(), l.font, l.align),
                        Widget::Button(b) => (b.rect, b.caption.as_str(), b.font, Align::Centre),
                        _ => continue,
                    };
                    let Some(face) = fonts.get(font) else {
                        continue;
                    };
                    let (x, top, w, h) = text_box(face, rect, text, align);
                    assert!(
                        text.is_empty()
                            || (x >= rect.x
                                && top >= rect.y
                                && x + w <= rect.x + rect.w as i32
                                && top + h <= rect.y + rect.h as i32),
                        "{}: text '{text}' does not fit its element at {width}x{height}: \
                         element {rect:?}, text ({x}, {top}, {w}, {h})",
                        screen.key
                    );
                }
            }
        }
    }

    /// The box a caption takes in its rectangle, as the widget draw wraps and centres it.
    fn text_box(
        face: &sf_render::hud::FontAtlas,
        rect: sf_render::hud::Rect,
        text: &str,
        align: sf_ui::widget::Align,
    ) -> (i32, i32, i32, i32) {
        let mut lines: Vec<String> = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                let candidate = if line.is_empty() {
                    word.to_string()
                } else {
                    format!("{line} {word}")
                };
                if line.is_empty() || face.text_width(&candidate) <= rect.w {
                    line = candidate;
                } else {
                    lines.push(std::mem::take(&mut line));
                    line = word.to_string();
                }
            }
            lines.push(line);
        }
        let width = lines.iter().map(|l| face.text_width(l)).max().unwrap_or(0) as i32;
        let line_h = i32::from(face.table().line_height());
        let height = line_h * lines.len().max(1) as i32;
        let x = match align {
            sf_ui::widget::Align::Left => rect.x,
            sf_ui::widget::Align::Centre => rect.x + (rect.w as i32 - width) / 2,
            sf_ui::widget::Align::Right => rect.x + rect.w as i32 - width,
        };
        (x, rect.y + (rect.h as i32 - height) / 2, width, height)
    }

    fn script_names(elements: &[Element]) -> Vec<String> {
        let mut out = Vec::new();
        for element in elements {
            if let Some(name) = &element.script {
                out.push(name.clone());
            }
            out.extend(script_names(&element.children));
        }
        out
    }

    /// The elements of a document are laid out so that no two of them overlap (unless one is the
    /// other's parent) at any of the four widescreen resolutions: the frames, strips and bars of
    /// a screen sit beside each other, never on top of each other.
    #[test]
    fn no_two_elements_overlap_at_any_resolution() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/ui-combined");
        let bytes = std::fs::read(root.join(mod_ui::UI_PATH)).expect("the example document");
        let ui = ModUi::parse(&bytes).expect("a valid document");
        fn walk<'a>(
            elements: &'a [Element],
            parent: Option<&'a str>,
            out: &mut Vec<(&'a Element, Option<&'a str>)>,
        ) {
            for element in elements {
                out.push((element, parent));
                walk(&element.children, Some(&element.name), out);
            }
        }
        for screen in &ui.screens {
            for (width, height) in RESOLUTIONS {
                let view = mod_ui::View::new(width, height);
                let compiled = mod_ui::compile(screen, view, &mod_ui::Skins::default());
                let rect_of = |name: &str| {
                    compiled
                        .rects
                        .iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, r)| *r)
                };
                let mut flat: Vec<(&Element, Option<&str>)> = Vec::new();
                walk(&screen.elements, None, &mut flat);
                let ancestor = |a: &str, b: Option<&str>| {
                    let mut p = b;
                    while let Some(name) = p {
                        if name == a {
                            return true;
                        }
                        p = flat
                            .iter()
                            .find(|(e, _)| e.name == name)
                            .and_then(|(_, p)| *p);
                    }
                    false
                };
                for i in 0..flat.len() {
                    for j in (i + 1)..flat.len() {
                        let (a, b) = (&flat[i], &flat[j]);
                        if ancestor(&a.0.name, b.1) || ancestor(&b.0.name, a.1) {
                            continue;
                        }
                        let (Some(ra), Some(rb)) = (rect_of(&a.0.name), rect_of(&b.0.name)) else {
                            continue;
                        };
                        let overlap = ra.x < rb.x + rb.w as i32
                            && rb.x < ra.x + ra.w as i32
                            && ra.y < rb.y + rb.h as i32
                            && rb.y < ra.y + ra.h as i32;
                        assert!(
                            !overlap,
                            "{}: '{}' and '{}' overlap at {width}x{height}: {ra:?} {rb:?}",
                            screen.key, a.0.name, b.0.name
                        );
                    }
                }
            }
        }
    }

    /// The share of a `width` x `height` window the HUD's top-level elements cover: the union
    /// of their rectangles with every element shown (the worst case: a quest, a notice, a
    /// multi-selection and a full party at once), an action grid at its one-row rule (its
    /// frame around the command row, `UI-MOD-21`).
    fn hud_coverage(screen: &ScreenDoc, width: u32, height: u32) -> f64 {
        let view = mod_ui::View::new(width, height);
        let compiled = mod_ui::compile(screen, view, &mod_ui::Skins::default());
        let top: Vec<sf_render::hud::Rect> = screen
            .elements
            .iter()
            .filter_map(|e| {
                let (_, r) = compiled.rects.iter().find(|(n, _)| *n == e.name)?;
                if e.kind != Kind::ActionGrid {
                    return Some(*r);
                }
                let pad = (e.padding.unwrap_or(0) as f32 * view.unit()).round() as i32;
                sf_ui::hud::grid_band(*r, [true, false]).map(|b| {
                    sf_render::hud::Rect::new(
                        b.x - pad,
                        b.y - pad,
                        b.w + 2 * pad as u32,
                        b.h + 2 * pad as u32,
                    )
                })
            })
            .collect();
        let (w, h) = (width as usize, height as usize);
        let mut covered = vec![false; w * h];
        for r in &top {
            let (x0, y0) = (r.x.max(0) as usize, r.y.max(0) as usize);
            let (x1, y1) = (
                (r.x + r.w as i32).clamp(0, width as i32) as usize,
                (r.y + r.h as i32).clamp(0, height as i32) as usize,
            );
            for y in y0..y1 {
                covered[y * w + x0..y * w + x1].fill(true);
            }
        }
        covered.iter().filter(|c| **c).count() as f64 / (w * h) as f64
    }

    /// The owner's hudowner154 review: the HUD is compact clusters, each with its own frame and
    /// the world between them - no element spans the window (the old 1264-unit top strip and
    /// bottom bar did), the clusters keep to the edges and corners, and together they cover a
    /// small share of the window at every resolution: 17.2 % at 2560x1440 with every cluster shown,
    /// where the old document took 33.5 %.
    #[test]
    fn the_hud_is_compact_clusters_with_the_world_between() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/ui-combined");
        let ui = ModUi::parse(&std::fs::read(root.join(mod_ui::UI_PATH)).unwrap()).unwrap();
        let hud = ui.screen("hud").unwrap();
        for (width, height) in RESOLUTIONS {
            let compiled = mod_ui::compile(
                hud,
                mod_ui::View::new(width, height),
                &mod_ui::Skins::default(),
            );
            for element in &hud.elements {
                let Some((_, rect)) = compiled.rects.iter().find(|(n, _)| *n == element.name)
                else {
                    continue;
                };
                assert!(
                    rect.w * 5 <= width * 2,
                    "'{}' spans {} of {width} pixels: a cluster, not a strip",
                    element.name,
                    rect.w
                );
            }
            if std::env::var_os("UIDOC_PRINT").is_some() {
                for (name, r) in &compiled.rects {
                    eprintln!(
                        "RECT {width}x{height} {name} {} {} {} {} canvas-centre {} {}",
                        r.x,
                        r.y,
                        r.w,
                        r.h,
                        (r.x as f64 + r.w as f64 / 2.0) * 1024.0 / width as f64,
                        (r.y as f64 + r.h as f64 / 2.0) * 768.0 / height as f64
                    );
                }
            }
            let share = hud_coverage(hud, width, height);
            eprintln!("hud coverage at {width}x{height}: {:.1} %", share * 100.0);
            assert!(
                share < 0.18,
                "the HUD covers {:.1} % of {width}x{height}",
                share * 100.0
            );
        }
        // The document this lane replaced, for the report's before figure.
        if let Ok(bytes) = std::env::var("UIDOC_BEFORE").map(std::fs::read) {
            let before = ModUi::parse(&bytes.unwrap()).unwrap();
            let old = before.screen("hud").unwrap();
            for (width, height) in RESOLUTIONS {
                eprintln!(
                    "before: hud coverage at {width}x{height}: {:.1} %",
                    hud_coverage(old, width, height) * 100.0
                );
            }
        }
    }

    /// The combined UI example is a real mod project: its document parses, its five screens
    /// are there, every scripted element names a function its Lua defines, and the elements the
    /// owner's redesign lists are all present on the HUD and menu screens.
    #[test]
    fn the_combined_example_is_whole() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/ui-combined");
        let bytes = std::fs::read(root.join(mod_ui::UI_PATH)).expect("the example document");
        let ui = ModUi::parse(&bytes).expect("a valid document");
        // Nothing is dropped on reading (a child past `MAX_DEPTH` silently vanished once).
        assert!(ui.skipped.is_empty(), "{:?}", ui.skipped);
        let keys: Vec<&str> = ui.screens.iter().map(|s| s.key.as_str()).collect();
        // serde_json's object map is sorted, so screens come in name order, not file order.
        assert_eq!(
            keys,
            ["escape", "hud", "load-save", "main-menu", "settings"]
        );
        let handlers = scan_handlers(&root);
        for screen in &ui.screens {
            for name in script_names(&screen.elements) {
                assert!(
                    handlers.iter().any(|h| h.name == name),
                    "{} names '{name}', which the mod's scripts do not define",
                    screen.key
                );
            }
        }
        let hud = ui.screen("hud").unwrap();
        let mut all: Vec<&Element> = Vec::new();
        fn flatten<'a>(elements: &'a [Element], out: &mut Vec<&'a Element>) {
            for element in elements {
                out.push(element);
                flatten(&element.children, out);
            }
        }
        flatten(&hud.elements, &mut all);
        let has = |name: &str| all.iter().any(|e| e.name == name);
        let find = |name: &str| all.iter().find(|e| e.name == name).copied();
        // The owner's hudowner154 review: compact clusters, each its own frame - the resources
        // and the right cluster on top, the hero block with its quick commands bottom left, the
        // grid and the multi-selection in the middle, the minimap bottom right.
        for wanted in [
            "resources",
            "top-right",
            "hero-column",
            "quest-tracker",
            "hero-block",
            "group-tabs",
            "action-grid",
            "portrait-grid",
            "minimap-frame",
            "event-feed",
        ] {
            assert!(
                hud.elements.iter().any(|e| e.name == wanted),
                "the HUD has no top-level '{wanted}'"
            );
        }
        // No full-width strips and no "Pause + objectives" button any more.
        for gone in ["top-strip", "bottom-bar", "pause", "utility-column"] {
            assert!(!has(gone), "the HUD still has '{gone}'");
        }
        // The top-right cluster: the day/night dial beside the clock, the build, inventory and
        // menu buttons, each with the original art and a tooltip.
        let dial = find("day-dial").expect("the day/night dial");
        assert_eq!(dial.kind, Kind::Dial);
        assert!(has("clock"));
        for name in ["build-button", "inventory-button", "menu"] {
            let button = find(name).unwrap_or_else(|| panic!("no '{name}'"));
            assert!(
                button.art.is_some() && button.tooltip.is_some(),
                "'{name}' art + tip"
            );
        }
        assert_eq!(
            find("build-button").and_then(|e| e.ui_action),
            Some(UiAction::BuildMenu)
        );
        assert_eq!(
            find("inventory-button").and_then(|e| e.action),
            Some(Command::Inventory)
        );
        // The quick commands stand in a column right of the portrait, with original icons.
        let quick = find("quick-commands").expect("the quick commands");
        let modes: Vec<Option<UiAction>> = quick.children.iter().map(|e| e.ui_action).collect();
        assert_eq!(
            modes,
            [
                Some(UiAction::Mode(sf_ui::cmdstrip::CommandMode::Move)),
                Some(UiAction::Mode(sf_ui::cmdstrip::CommandMode::Attack)),
                Some(UiAction::Mode(sf_ui::cmdstrip::CommandMode::Patrol)),
                Some(UiAction::Mode(sf_ui::cmdstrip::CommandMode::Hold)),
                Some(UiAction::Stop),
            ]
        );
        assert!(quick
            .children
            .iter()
            .all(|e| e.art.is_some() && e.tooltip.is_some()));
        let portrait = find("portrait-detail").unwrap();
        assert_eq!(portrait.rect[2], portrait.rect[3], "the portrait is square");
        // Every button near the minimap has its original art and a tooltip.
        let minimap = find("minimap-frame").unwrap();
        for child in minimap.children.iter().filter(|e| e.kind == Kind::Button) {
            assert!(
                child.art.is_some() && child.tooltip.is_some(),
                "'{}' has no art or tooltip",
                child.name
            );
        }
        let grid = find("action-grid").unwrap();
        // The grid's cells are the HUD's own (drawn by the host), not document children.
        assert_eq!(grid.children.len(), 0);
        assert_eq!(grid.source.as_deref(), Some("commands"));
        // The multi-selection grid holds the twelve places the original's panel has.
        let multi = find("portrait-grid").unwrap();
        assert_eq!(multi.children.len(), sf_ui::hud::MULTI_MAX);
        let menu = ui.screen("main-menu").unwrap();
        assert_eq!(
            menu.elements
                .iter()
                .find(|e| e.name == "menu-continue")
                .map(|e| e.text.clone()),
            Some(Some("Continue (Enter)".to_string())),
            "Continue is the first button"
        );
        assert!(menu.elements.iter().any(|e| e.name == "side-card"));
        let escape = ui.screen("escape").unwrap();
        assert!(escape.elements.iter().any(|e| e.name == "escape-card"));
    }
}
