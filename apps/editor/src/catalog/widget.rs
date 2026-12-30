// SPDX-License-Identifier: GPL-3.0-or-later
//! The catalogue's widgets: the icon grid (the right bar) and the list (the Data tab), both with
//! the category flyout, the search field and the "placed on this map" filter.
//!
//! The shell owns the panels; these are free functions over [`CatalogState`]:
//!
//! * [`palette`] - the icon grid, `Option<Pick>` when the user picks an entry;
//! * [`palette_with_placed`] - the same with the map's placed set, which shows the filter;
//! * [`list`] - the same entries as rows for the Data tab;
//! * [`show`] - a temporary demo panel (one palette and one list, a kind switch) so a capture can
//!   reach the widgets before the shell's Data tab and right bar are joined.
//!
//! Everything is read-only over the catalogue; a pick is a [`Pick`] (kind and id) the caller
//! turns into its own selection.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::icons::IconCache;
use super::kinds::{Catalog, Category, CategorySummary, Entry, Filter, IconSpec, Kind, PlacedSet};

/// What the palette and the list hand back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    pub kind: Kind,
    pub id: u16,
}

/// What one icon grid did this frame: the tile clicked, and the tile dragged (UX-15: a drag is the
/// palette's other way to place a type, so the Map tab needs to know it started).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridAnswer {
    pub clicked: Option<u16>,
    pub dragged: Option<u16>,
}

/// The catalogue, its filters and the icons, owned by the shell.
pub struct CatalogState {
    catalog: Catalog,
    install: Option<PathBuf>,
    icons: IconCache,
    filter: Filter,
    selected: Option<Pick>,
    /// A row chosen from outside the list (a jump, a finder hit, a script step) that
    /// [`CatalogState::list`] brings into view, with the frames it may still spend on it.
    reveal: Option<(Pick, u8)>,
    /// The row pitch and row height of the last frame the list drew. A jump computes its scroll
    /// offset from them **before** the rows are laid out, so the frame that honours it already
    /// paints the row in view (`ScrollArea::scroll_to_rect` could only move the picture on the
    /// frame after the request, and a capture could land on that frame).
    row_pitch: Option<f32>,
    row_height: Option<f32>,
    /// The kind the demo panel shows and the last palette drew.
    shown: Kind,
    /// Why the last load failed (shown above the grid).
    notice: Option<String>,
    /// A Find command asked to focus the search field (EDAUD-29).
    focus_search: bool,
}

impl Default for CatalogState {
    fn default() -> Self {
        CatalogState::new()
    }
}

impl CatalogState {
    pub fn new() -> CatalogState {
        CatalogState {
            catalog: Catalog::default(),
            install: None,
            icons: IconCache::new(None),
            filter: Filter::default(),
            selected: None,
            reveal: None,
            row_pitch: None,
            row_height: None,
            shown: Kind::Buildings,
            notice: None,
            focus_search: false,
        }
    }

    /// EDAUD-29: the Find command focuses the palette's search field.
    pub fn request_find(&mut self) {
        self.focus_search = true;
    }

    /// The search text the field holds (a scenario probe).
    pub fn search_text(&self) -> &str {
        &self.filter.search
    }

    /// Stop the icon worker and wait for it (the shell calls this before it releases the window's
    /// GPU state, so the worker's own device goes first).
    pub fn shutdown(&mut self) {
        self.icons.shutdown();
    }

    /// Load `<install>/data/GameData.cff` (or its `shard0` layout) and point the icons at the
    /// install's art.
    pub fn load_install(&mut self, install: &Path) -> Result<(), String> {
        let doc = crate::dbedit::model::TableDoc::load_install(install)?;
        self.use_install(install, doc.baseline());
        Ok(())
    }

    /// Take the catalogue and the icons from a database the caller already read: the shell's
    /// database load reads the file once for the tables and this catalogue both (EDAUD-46),
    /// and the icons' own warm-up stays on the UI thread.
    pub fn use_install(&mut self, install: &Path, db: &sf_data::Database) {
        self.catalog = Catalog::from_database(db);
        self.install = Some(install.to_path_buf());
        self.icons.set_install(install);
        // Open the database, the art tables and the devices now: the first tile does not wait.
        self.icons.warm();
        self.filter = Filter::default();
        self.selected = None;
        self.notice = None;
    }

    /// Build from a database the caller already has (tests and the shell's own document).
    pub fn load_database(&mut self, db: &sf_data::Database) {
        self.catalog = Catalog::from_database(db);
        self.filter = Filter::default();
        self.selected = None;
        self.notice = None;
    }

    /// The catalogue.
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// The install folder the catalogue was built from (`use_install` sets it): the database
    /// load's result carries its own folder, and the tests read it back (EDAUD-46 review).
    pub fn install(&self) -> Option<&Path> {
        self.install.as_deref()
    }

    /// The filter (search, chosen categories, map toggle).
    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    pub fn filter_mut(&mut self) -> &mut Filter {
        &mut self.filter
    }

    /// The last pick.
    pub fn selected(&self) -> Option<Pick> {
        self.selected
    }

    /// Choose an entry from outside (a script step, a jump to a row): the Data tab's list scrolls
    /// to it the next time it draws, clearing a filter that would hide it.
    pub fn select(&mut self, kind: Kind, id: u16) {
        self.selected = Some(Pick { kind, id });
        self.reveal = Some((Pick { kind, id }, REVEAL_FRAMES));
    }

    /// The kind the demo panel shows.
    pub fn shown(&self) -> Kind {
        self.shown
    }

    pub fn set_shown(&mut self, kind: Kind) {
        if self.shown != kind {
            // A category of another kind matches nothing here: the flyout starts clear.
            self.filter.chosen.clear();
            self.icons.restart_queue();
        }
        self.shown = kind;
    }

    /// The load error, if the last load failed.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Whether a catalogue is loaded.
    pub fn is_loaded(&self) -> bool {
        !self.catalog.entries(Kind::Buildings).is_empty()
            || !self.catalog.entries(Kind::Units).is_empty()
            || !self.catalog.entries(Kind::Objects).is_empty()
            || !self.catalog.entries(Kind::Items).is_empty()
            || !self.catalog.entries(Kind::Spells).is_empty()
    }

    /// The icon texture of a spec, requesting it if unknown. Call it after a [`CatalogState`]
    /// panel has polled the icons this frame (the panels do that themselves).
    pub fn texture_for(
        &mut self,
        ctx: &egui::Context,
        spec: &IconSpec,
    ) -> Option<egui::TextureHandle> {
        self.icons.poll(ctx);
        self.icons.request(spec);
        self.icons.texture(spec).cloned()
    }

    /// Decode every icon the filter currently shows, so a later frame has them (a capture waits
    /// a few frames). Never blocks.
    pub fn prefetch(&mut self, kind: Kind, placed: Option<&PlacedSet>) {
        let specs: Vec<IconSpec> = self
            .catalog
            .entries(kind)
            .iter()
            .filter(|entry| self.filter.matches_on(entry, placed))
            .map(|entry| entry.icon.clone())
            .collect();
        for spec in specs {
            self.icons.request(&spec);
        }
    }

    /// One script step of the catalogue's vocabulary: `load=INSTALL`, `kind=units`,
    /// `search=orc`, `category=race:human` (toggles), `placed=1`.
    pub fn apply_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        let value = rest.trim();
        match verb.trim() {
            "load" if !value.is_empty() => self.load_install(Path::new(value)),
            "kind" => {
                let kind = Kind::from_key(value)
                    .ok_or_else(|| format!("catalog: unknown kind '{value}'"))?;
                self.shown = kind;
                self.filter.chosen.clear();
                self.icons.restart_queue();
                Ok(())
            }
            "search" => {
                self.filter.search = value.to_string();
                self.icons.restart_queue();
                Ok(())
            }
            "category" if !value.is_empty() => {
                if !self.filter.chosen.remove(value) {
                    self.filter.chosen.insert(value.to_string());
                }
                self.icons.restart_queue();
                Ok(())
            }
            "placed" => {
                self.filter.placed_only = !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "0" | "false" | "off" | ""
                );
                self.icons.restart_queue();
                Ok(())
            }
            _ => Err(format!("catalog: unknown step '{text}'")),
        }
    }

    /// The category flyout and the search field; returns whether the search changed.
    fn header(&mut self, ui: &mut egui::Ui, kind: Kind, placed: Option<&PlacedSet>) -> bool {
        let summaries = self.catalog.categories(kind).to_vec();
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            let chosen = self.filter.chosen.len();
            let title = if chosen == 0 {
                "Categories".to_string()
            } else {
                format!("Categories ({chosen})")
            };
            ui.menu_button(title, |ui| {
                let mut toggles: Vec<(String, bool)> = Vec::new();
                let mut group = "";
                for summary in &summaries {
                    if summary.category.group != group {
                        group = summary.category.group;
                        ui.separator();
                        ui.label(
                            egui::RichText::new(group)
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                    let mut on = self.filter.chosen.contains(&summary.category.id);
                    let label = format!("{} ({})", summary.category.label, summary.count);
                    let checkbox = ui.checkbox(&mut on, label);
                    // The data's own label behind the display name (EDAUD-42).
                    let checkbox = match &summary.category.raw {
                        Some(raw) => checkbox.on_hover_text(format!("the data's race row: {raw}")),
                        None => checkbox,
                    };
                    if checkbox.changed() {
                        toggles.push((summary.category.id.clone(), on));
                    }
                }
                if !self.filter.chosen.is_empty() && ui.button("Clear all").clicked() {
                    for summary in &summaries {
                        self.filter.chosen.remove(&summary.category.id);
                    }
                    changed = true;
                    ui.close();
                }
                for (id, on) in toggles {
                    if on {
                        self.filter.chosen.insert(id);
                    } else {
                        self.filter.chosen.remove(&id);
                    }
                    changed = true;
                }
            });
            let search = crate::ui::widgets::search_field(
                ui,
                &mut self.filter.search,
                "Search by name, id or category",
            );
            if self.focus_search {
                search.request_focus();
                self.focus_search = false;
            }
            if search.changed() {
                changed = true;
            }
            if let Some(placed) = placed {
                if ui
                    .checkbox(&mut self.filter.placed_only, "Placed on this map")
                    .on_hover_text(format!("{} placements on this map", placed.len()))
                    .changed()
                {
                    changed = true;
                }
            } else {
                self.filter.placed_only = false;
            }
        });
        changed
    }

    /// The icon grid. The brief's contract: `palette(ui, &mut CatalogState, kind) -> Option<Pick>`.
    pub fn palette(&mut self, ui: &mut egui::Ui, kind: Kind) -> Option<Pick> {
        self.palette_with_placed(ui, kind, None)
    }

    /// [`CatalogState::palette`] with the map's placed set: shows and applies the
    /// "placed on this map" filter.
    pub fn palette_with_placed(
        &mut self,
        ui: &mut egui::Ui,
        kind: Kind,
        placed: Option<&PlacedSet>,
    ) -> Option<Pick> {
        self.palette_with_placed_drag(ui, kind, placed)
            .clicked
            .map(|id| Pick { kind, id })
    }

    /// The icon grid as the Map tab's palette uses it (UX-15): the clicked tile **and** the tile a
    /// drag started on, so a type can be dragged into the 3-D view as well as clicked. The drag
    /// starts on the tile that is under the pointer while the button is held down.
    pub fn palette_with_placed_drag(
        &mut self,
        ui: &mut egui::Ui,
        kind: Kind,
        placed: Option<&PlacedSet>,
    ) -> GridAnswer {
        self.set_shown(kind);
        self.icons.poll(ui.ctx());
        if self.header(ui, kind, placed) {
            self.icons.restart_queue();
        }
        if let Some(notice) = &self.notice {
            ui.colored_label(ui.visuals().warn_fg_color, notice);
        }
        let visible: Vec<Entry> = self
            .catalog
            .entries(kind)
            .iter()
            .filter(|entry| self.filter.matches_on(entry, placed))
            .cloned()
            .collect();
        let total = self.catalog.entries(kind).len();
        ui.label(
            egui::RichText::new(format!(
                "{} of {total} {}",
                visible.len(),
                kind.title().to_lowercase()
            ))
            .small()
            .color(ui.visuals().weak_text_color()),
        );
        let mut answer = GridAnswer::default();
        // A search or a chosen category opens every cluster: what matches is what shows.
        let filtering = !self.filter.search.trim().is_empty() || !self.filter.chosen.is_empty();
        let (outer, inner) = super::kinds::cluster_groups(kind);
        let refs: Vec<&Entry> = visible.iter().collect();
        let selected = self.selected;
        egui::ScrollArea::vertical()
            .id_salt(("catalog-palette", kind.key()))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for cluster in super::kinds::clusters(&refs, outer) {
                    let title = format!("{} ({})", cluster.label, cluster.entries.len());
                    let header = egui::CollapsingHeader::new(egui::RichText::new(title).strong())
                        .id_salt(("palette-cluster", kind.key(), cluster.label.as_str()))
                        .default_open(false);
                    let header = if filtering {
                        header.open(Some(true))
                    } else {
                        header
                    };
                    header.show(ui, |ui| {
                        // A big cluster is split once more (a role by race, a kind by group).
                        let split = inner.filter(|_| cluster.entries.len() > CLUSTER_SPLIT);
                        match split {
                            Some(inner) => {
                                for sub in super::kinds::clusters(&cluster.entries, inner) {
                                    let title = format!("{} ({})", sub.label, sub.entries.len());
                                    let header = egui::CollapsingHeader::new(title)
                                        .id_salt((
                                            "palette-sub",
                                            kind.key(),
                                            cluster.label.as_str(),
                                            sub.label.as_str(),
                                        ))
                                        .default_open(false);
                                    let header = if filtering {
                                        header.open(Some(true))
                                    } else {
                                        header
                                    };
                                    header.show(ui, |ui| {
                                        let tiles = tiles(
                                            ui,
                                            &sub.entries,
                                            &mut self.icons,
                                            selected,
                                            kind,
                                        );
                                        take_answer(&mut answer, tiles);
                                    });
                                }
                            }
                            None => {
                                let tiles =
                                    tiles(ui, &cluster.entries, &mut self.icons, selected, kind);
                                take_answer(&mut answer, tiles);
                            }
                        }
                    });
                }
            });
        if let Some(id) = answer.clicked {
            self.selected = Some(Pick { kind, id });
        }
        answer
    }

    /// Set (or clear) the highlighted entry from outside: the right bar shows the held type, and
    /// nothing once the author lets go.
    pub fn set_selected(&mut self, pick: Option<Pick>) {
        self.selected = pick;
    }

    /// One row of small named tiles for the given ids (the palette's "Recently used"); a click
    /// returns the pick. Ids the catalogue does not hold are skipped.
    pub fn recent_row(&mut self, ui: &mut egui::Ui, kind: Kind, ids: &[u16]) -> Option<Pick> {
        self.icons.poll(ui.ctx());
        let entries: Vec<Entry> = ids
            .iter()
            .filter_map(|id| self.catalog.entry(kind, *id).cloned())
            .collect();
        if entries.is_empty() {
            return None;
        }
        let refs: Vec<&Entry> = entries.iter().collect();
        let selected = self.selected;
        tiles(ui, &refs, &mut self.icons, selected, kind)
            .clicked
            .map(|id| Pick { kind, id })
    }
}

/// A cluster with more entries than this is split by the kind's inner category group.
const CLUSTER_SPLIT: usize = 48;

/// Fold one cluster's answer into the grid's (the first click or drag of the frame wins).
fn take_answer(answer: &mut GridAnswer, tiles: GridAnswer) {
    if answer.clicked.is_none() {
        answer.clicked = tiles.clicked;
    }
    if answer.dragged.is_none() {
        answer.dragged = tiles.dragged;
    }
}

/// A wrapped grid of named tiles; the clicked tile's id and the tile a drag started on.
fn tiles(
    ui: &mut egui::Ui,
    entries: &[&Entry],
    icons: &mut IconCache,
    selected: Option<Pick>,
    kind: Kind,
) -> GridAnswer {
    let mut answer = GridAnswer::default();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for entry in entries {
            let on = selected.is_some_and(|pick| pick.kind == kind && pick.id == entry.id);
            let response = tile(ui, entry, icons, on);
            if response.clicked() {
                answer.clicked = Some(entry.id);
            }
            if response.dragged() {
                answer.dragged = Some(entry.id);
            }
        }
    });
    answer
}

impl CatalogState {
    /// The rows of a kind for the Data tab: icon, name, subtitle; the row's raw id and
    /// categories on hover. A click returns the pick.
    pub fn list(
        &mut self,
        ui: &mut egui::Ui,
        kind: Kind,
        placed: Option<&PlacedSet>,
    ) -> Option<Pick> {
        self.set_shown(kind);
        self.icons.poll(ui.ctx());
        if self.header(ui, kind, placed) {
            self.icons.restart_queue();
        }
        let reveal = self
            .reveal
            .map(|(pick, _)| pick)
            .filter(|pick| pick.kind == kind);
        let hidden = reveal
            .and_then(|pick| self.catalog.entry(kind, pick.id))
            .is_some_and(|entry| !self.filter.matches_on(entry, placed));
        if hidden {
            self.filter = Filter::default();
            self.icons.restart_queue();
        }
        let visible: Vec<Entry> = self
            .catalog
            .entries(kind)
            .iter()
            .filter(|entry| self.filter.matches_on(entry, placed))
            .cloned()
            .collect();
        let total = self.catalog.entries(kind).len();
        ui.label(
            egui::RichText::new(format!(
                "{} of {total} {}",
                visible.len(),
                kind.title().to_lowercase()
            ))
            .small()
            .color(ui.visuals().weak_text_color()),
        );
        let mut picked = None;
        // Whether the jumped row is inside the viewport this frame.
        let mut revealed = false;
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("catalog-list", kind.key()))
            .auto_shrink([false, false])
            .animated(false);
        // A jump scrolls the list itself, with the offset its row's index and the last frame's
        // row pitch give: the offset is in place before the rows are laid out, so the very frame
        // that honours the jump draws the row in view.
        if let (Some(pick), Some(pitch), Some(height)) = (reveal, self.row_pitch, self.row_height) {
            if let Some(index) = visible.iter().position(|entry| entry.id == pick.id) {
                let centred = index as f32 * pitch - (ui.available_height() - height) * 0.5;
                area = area.vertical_scroll_offset(centred.max(0.0));
            }
        }
        let mut first_row: Option<egui::Rect> = None;
        let mut second_row: Option<egui::Rect> = None;
        area.show(ui, |ui| {
            for entry in &visible {
                let selected = self
                    .selected
                    .is_some_and(|pick| pick.kind == kind && pick.id == entry.id);
                // A row outside the scroll viewport is not decoded yet: the list stays cheap
                // on a kind with thousands of rows.
                let row = ui.cursor();
                let shown = ui.is_rect_visible(row);
                let response = ui
                    .horizontal(|ui| {
                        thumb(ui, entry, self.icons.texture(&entry.icon), 20.0);
                        ui.vertical(|ui| {
                            let text = egui::RichText::new(&entry.name);
                            if ui.selectable_label(selected, text).clicked() {
                                picked = Some(Pick { kind, id: entry.id });
                            }
                            ui.label(
                                egui::RichText::new(&entry.subtitle)
                                    .small()
                                    .color(ui.visuals().weak_text_color()),
                            );
                        });
                    })
                    .response;
                // The first two rows give the next frame's jump its pitch and height.
                match (first_row, second_row) {
                    (None, _) => first_row = Some(response.rect),
                    (Some(_), None) => second_row = Some(response.rect),
                    _ => {}
                }
                if reveal.is_some_and(|pick| pick.id == entry.id) {
                    revealed = ui.clip_rect().y_range().contains(response.rect.top())
                        && ui.clip_rect().y_range().contains(response.rect.bottom());
                }
                if shown {
                    self.icons.request(&entry.icon);
                }
                response.on_hover_ui(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{} {}", kind.singular(), entry.id)).small(),
                    );
                    for category in &entry.categories {
                        ui.label(format!("{}: {}", category.group, category.label));
                    }
                });
            }
        });
        if let (Some(first), Some(second)) = (first_row, second_row) {
            let pitch = second.top() - first.top();
            if pitch > 0.0 {
                self.row_pitch = Some(pitch);
            }
        }
        self.row_height = first_row.map(|row| row.height());
        // The request stands until a frame has shown the row (one frame can be thrown away or
        // laid out before the list has its size), and never longer than its few frames.
        if reveal.is_some() {
            self.reveal = match self.reveal {
                Some((pick, left)) if !revealed && left > 0 => {
                    ui.ctx().request_repaint();
                    Some((pick, left - 1))
                }
                _ => None,
            };
        }
        if let Some(pick) = picked {
            self.selected = Some(pick);
        }
        picked
    }
}

/// The most frames a jumped row is asked into view before the list gives the scroll back.
const REVEAL_FRAMES: u8 = 8;

/// One icon tile: the picture (or the name's initial), a hover card and the selection ring. The
/// request goes only for a tile the scroll viewport shows, so a kind with thousands of rows does
/// not queue thousands of decodes.
fn tile(ui: &mut egui::Ui, entry: &Entry, icons: &mut IconCache, selected: bool) -> egui::Response {
    // The picture over the name: a map maker finds a type by its look and its word, never by
    // an id.
    let size = egui::vec2(TILE_WIDTH, TILE_WIDTH - 8.0 + NAME_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        icons.request(&entry.icon);
    }
    let texture = icons.texture(&entry.icon);
    let picture = egui::Rect::from_min_size(
        rect.min + egui::vec2(4.0, 0.0),
        egui::vec2(TILE_WIDTH - 8.0, TILE_WIDTH - 8.0),
    );
    paint_tile(ui, picture, entry, texture, &response, selected);
    paint_name(ui, rect, &entry.name, selected);
    let response = response.on_hover_ui(|ui| {
        ui.label(egui::RichText::new(&entry.name).strong());
        ui.label(
            egui::RichText::new(&entry.subtitle)
                .small()
                .color(ui.visuals().weak_text_color()),
        );
        for category in &entry.categories {
            ui.label(
                egui::RichText::new(format!("{}: {}", category.group, category.label)).small(),
            );
        }
        ui.label(
            egui::RichText::new(format!("{} {}", entry.kind.singular(), entry.id))
                .small()
                .color(ui.visuals().weak_text_color()),
        );
    });
    response
}

/// A named tile's width, points.
const TILE_WIDTH: f32 = 64.0;
/// The height of a tile's name, two small lines.
const NAME_HEIGHT: f32 = 24.0;

/// The name under a tile's picture: at most two small lines, cut with an ellipsis.
fn paint_name(ui: &egui::Ui, rect: egui::Rect, name: &str, selected: bool) {
    let mut job = egui::text::LayoutJob::single_section(
        name.to_string(),
        egui::TextFormat {
            font_id: egui::FontId::proportional(9.5),
            color: if selected {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().text_color()
            },
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: rect.width(),
        max_rows: 2,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    job.halign = egui::Align::Center;
    let galley = ui.painter().layout_job(job);
    let top = rect.max.y - NAME_HEIGHT + 1.0;
    ui.painter().galley(
        egui::pos2(rect.center().x, top),
        galley,
        ui.visuals().text_color(),
    );
}

/// A small icon in a row (the list's leading square).
fn thumb(
    ui: &mut egui::Ui,
    entry: &Entry,
    texture: Option<&egui::TextureHandle>,
    side: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    paint_art(ui, rect, entry, texture);
    response
}

/// Paint a tile's background, art or initial, and its selection ring.
fn paint_tile(
    ui: &egui::Ui,
    rect: egui::Rect,
    entry: &Entry,
    texture: Option<&egui::TextureHandle>,
    response: &egui::Response,
    selected: bool,
) {
    let visuals = ui.visuals();
    let background = if selected {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.bg_fill
    } else {
        visuals.faint_bg_color
    };
    ui.painter().rect_filled(rect, 4.0, background);
    paint_art(ui, rect.shrink(3.0), entry, texture);
    let stroke = if selected {
        egui::Stroke::new(2.0, visuals.selection.stroke.color)
    } else if response.hovered() {
        egui::Stroke::new(1.0, visuals.widgets.hovered.bg_stroke.color)
    } else {
        egui::Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color)
    };
    ui.painter()
        .rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
}

/// The entry's picture, or its initial in a plain colour where the game has none.
fn paint_art(
    ui: &egui::Ui,
    rect: egui::Rect,
    entry: &Entry,
    texture: Option<&egui::TextureHandle>,
) {
    if let Some(texture) = texture {
        ui.painter().image(
            texture.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            crate::ui::style::EMBER_FORGE.white,
        );
        return;
    }
    // No picture (an object kind) or the decode is still running: the name's first letter on a
    // tone that is stable per entry.
    let hue = (u32::from(entry.id).wrapping_mul(47) % 360) as f32;
    let colour = egui::epaint::Hsva::new(hue / 360.0, 0.35, 0.55, 1.0);
    ui.painter()
        .rect_filled(rect, 3.0, egui::Color32::from(colour));
    let initial = entry
        .name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initial,
        egui::FontId::proportional((rect.height() * 0.5).max(9.0)),
        crate::ui::style::EMBER_FORGE.white,
    );
}

/// Draw a kind switch and both widgets: the temporary way a capture reaches the catalogue.
/// The lead replaces this with the right bar's palette and the Data tab's list.
pub fn show(ui: &mut egui::Ui, state: &mut CatalogState) {
    ui.horizontal_wrapped(|ui| {
        for kind in Kind::ALL {
            if ui
                .selectable_label(state.shown == kind, kind.title())
                .clicked()
            {
                state.set_shown(kind);
            }
        }
    });
    ui.separator();
    if let Some(notice) = state.notice().map(str::to_string) {
        ui.colored_label(ui.visuals().warn_fg_color, notice);
    }
    ui.columns(2, |columns| {
        if let Some(first) = columns.first_mut() {
            first.heading("Palette");
            let kind = state.shown;
            palette(first, state, kind);
        }
        if let Some(second) = columns.get_mut(1) {
            second.heading("List");
            let kind = state.shown;
            list(second, state, kind, None);
        }
    });
}

/// The contract's free function: the icon grid of one kind.
pub fn palette(ui: &mut egui::Ui, state: &mut CatalogState, kind: Kind) -> Option<Pick> {
    state.palette(ui, kind)
}

/// The contract's free function: the icon grid with the map's placed set.
pub fn palette_with_placed(
    ui: &mut egui::Ui,
    state: &mut CatalogState,
    kind: Kind,
    placed: &PlacedSet,
) -> Option<Pick> {
    state.palette_with_placed(ui, kind, Some(placed))
}

/// The contract's free function: the Data tab's row list.
pub fn list(
    ui: &mut egui::Ui,
    state: &mut CatalogState,
    kind: Kind,
    placed: Option<&PlacedSet>,
) -> Option<Pick> {
    state.list(ui, kind, placed)
}

/// The flyout's categories of a kind, for a caller that draws its own filter (the category
/// flyout data itself: group, label, count).
pub fn category_rows(
    catalog: &Catalog,
    kind: Kind,
) -> BTreeMap<&'static str, Vec<CategorySummary>> {
    let mut out: BTreeMap<&'static str, Vec<CategorySummary>> = BTreeMap::new();
    for summary in catalog.categories(kind) {
        out.entry(summary.category.group)
            .or_default()
            .push(summary.clone());
    }
    out
}

/// A category's label by id, for a chip in the shell's status line.
pub fn category_label(catalog: &Catalog, kind: Kind, id: &str) -> Option<Category> {
    catalog
        .categories(kind)
        .iter()
        .find(|summary| summary.category.id == id)
        .map(|summary| summary.category.clone())
}

#[cfg(test)]
mod tests;
