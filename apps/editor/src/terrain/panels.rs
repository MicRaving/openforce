// SPDX-License-Identifier: GPL-3.0-or-later
//! The Map tab's inspector content and the pictures that float over the 3-D view (UX-15).
//!
//! These were `terrain::ui`'s panel methods while the right bar kept them in a *Map painting*
//! category that started folded. The category is gone: the active tool's settings stand at the top
//! of the inspector ([`tool_options`]), the map-wide settings under them ([`map_settings`]), and the
//! minimap floats in the viewport's corner ([`floating_minimap`]). The state itself stays in
//! [`TerrainEditor`]; this module only draws it, as `ui` does.

use super::brush::{self, BrushKind};
use super::climate;
use super::lint::LintKind;
use super::minimap;
use super::overlay;
use super::passability::{PassabilityGrid, Reason, TileTable};
use super::tilenames::{ground_category, GroundCategory, Pickable};
use super::ui::{OverlayMode, TerrainEditor, ViewMode, WaterBodyInfo};
use super::water;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, ButtonKind, ComboWidth, ListRow, PropertyField, PropertyState};

/// One field row of the kit: the label column, then `add`'s widget filling the value column.
fn field<R: Default>(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    widgets::property_row(
        ui,
        label,
        &PropertyState::new("", None),
        PropertyField::Widget,
        None,
        hint,
        add,
    )
    .value
}

/// A slider in a field row: the kit's row makes every control as wide as the value column, so the
/// slider's own number box is given a narrow width and the rail takes the rest.
fn slider_field(ui: &mut egui::Ui, label: &str, slider: egui::Slider<'_>) {
    field(ui, label, "", |ui| {
        let width = ui.available_width();
        ui.spacing_mut().interact_size.x = SLIDER_NUMBER;
        ui.spacing_mut().slider_width = (width - SLIDER_NUMBER - style::SPACE_6).max(40.0);
        ui.add(slider);
    });
}

/// The width of a slider's number box.
const SLIDER_NUMBER: f32 = 48.0;

impl TerrainEditor {
    /// The height brush's controls.
    pub(crate) fn height_tools(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for kind in BrushKind::ALL {
                if widgets::chip(ui, kind.label(), self.brush.kind == kind).clicked() {
                    self.brush.kind = kind;
                }
            }
        });
        slider_field(
            ui,
            "Size (cells)",
            egui::Slider::new(
                &mut self.brush.radius,
                brush::BRUSH_MIN_RADIUS..=brush::BRUSH_MAX_RADIUS,
            ),
        );
        slider_field(
            ui,
            "Strength",
            egui::Slider::new(&mut self.brush.strength, 0.0..=1.0),
        );
        ui.label(
            egui::RichText::new(
                "Left-drag paints · right-drag turns about the ground point under the pointer · \
                 middle-drag moves the map by exactly the dragged path · wheel zooms · Ctrl+Z \
                 undo · Ctrl+Y redo",
            )
            .small()
            .weak(),
        );
    }

    /// The paint brush's controls: the radius and the map's own picker.
    ///
    /// The **textured** view offers *ground types* — the ground's own texture as a swatch and its
    /// name ([`tilenames`]) — because that is what the author sees on the map; the **tile** view
    /// keeps the tile-id grid, because there the id is what the map stores.
    pub(crate) fn paint_tools(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        slider_field(
            ui,
            "Size (cells)",
            egui::Slider::new(
                &mut self.paint.radius,
                brush::BRUSH_MIN_RADIUS..=brush::BRUSH_MAX_RADIUS,
            ),
        );
        let Some(table) = self.tile_table.clone() else {
            ui.label("the map carries no tile table");
            return;
        };
        let defined = (0..=254u8).filter(|&t| table.is_defined(t)).count();
        match self.mode {
            ViewMode::Textured => self.ground_picker(ui, defined),
            ViewMode::Tiles => self.tile_picker(ui, &table, defined),
        }
        ui.label(
            egui::RichText::new(
                "Left-drag paints the disc · Ctrl+Z undoes a paint stroke (the map's last edit, \
                 whatever tool made it)",
            )
            .small()
            .weak(),
        );
    }

    /// The textured view's picker: the grounds the map's own table can paint, as the catalogue's
    /// icon grid — a square swatch of the ground's own texture, its name on hover, the selection
    /// highlight and a search field (owner, 2026-11-09: "ground types as tiles like the
    /// buildings").
    pub(crate) fn ground_picker(&mut self, ui: &mut egui::Ui, defined: usize) {
        let picks: Vec<(Pickable, String, String)> = match self.tile_names.as_ref() {
            Some(names) => names
                .pickable()
                .iter()
                .map(|pick| {
                    (
                        *pick,
                        names.ground_label(pick.row()),
                        names.ground_tooltip(pick),
                    )
                })
                .collect(),
            None => Vec::new(),
        };
        ui.label(
            egui::RichText::new(format!(
                "Ground · painting tile {} · {defined} defined id{}",
                self.paint.tile,
                crate::ui::widgets::plural_suffix(defined)
            ))
            .small(),
        );
        if picks.is_empty() {
            ui.label(
                egui::RichText::new(
                    "This map's tile table names no ground to paint (no entry carries a \
                     texture slot).",
                )
                .small()
                .weak(),
            );
            return;
        }
        let total = picks.len();
        crate::ui::widgets::search_field(
            ui,
            &mut self.ground_search,
            "Name, ground row or tile id",
        );
        let needle = self.ground_search.trim();
        let visible: Vec<(Pickable, String, String)> = picks
            .into_iter()
            .filter(|(pick, label, _)| ground_matches(label, *pick, needle))
            .collect();
        ui.label(
            egui::RichText::new(format!(
                "{} of {total} ground{}",
                visible.len(),
                crate::ui::widgets::plural_suffix(total)
            ))
            .small()
            .color(ui.visuals().weak_text_color()),
        );
        if visible.is_empty() {
            ui.label(
                egui::RichText::new(format!(
                    "No ground matches \"{}\"",
                    self.ground_search.trim()
                ))
                .small()
                .weak(),
            );
            return;
        }
        // The swatches decode on first use; the tiles then draw without touching the cache.
        let mut shown: Vec<(Pickable, String, String, Option<egui::TextureId>)> =
            Vec::with_capacity(visible.len());
        for (pick, label, tip) in visible {
            let texture = self.swatch(ui.ctx(), pick.row());
            shown.push((pick, label, tip, texture));
        }
        let current = self.paint.tile;
        let mut picked: Option<(u8, String)> = None;
        // The grid draws into the caller's scroll area (the shell's category scrolls): a map
        // names at most a table's worth of grounds, so no nesting is needed.
        // Grouped by kind (grass, rock, sand ...): the author looks for "a sandy ground", not for
        // a row number. A group heading shows only when it has a match.
        for group in GroundCategory::ALL {
            let members: Vec<_> = shown
                .iter()
                .filter(|(_, label, _, _)| ground_category(label) == group)
                .collect();
            if members.is_empty() {
                continue;
            }
            ui.label(
                egui::RichText::new(format!("{} · {}", group.label(), members.len()))
                    .small()
                    .strong(),
            );
            ui.horizontal_wrapped(|ui| {
                for (pick, label, tip, texture) in members {
                    let colour = colour32(overlay::tile_colour(usize::from(pick.tile)));
                    let response = ground_tile(ui, *texture, colour, current == pick.tile);
                    let response = response.on_hover_ui(|ui| {
                        ui.label(egui::RichText::new(label).strong());
                        for line in tip.lines() {
                            ui.label(egui::RichText::new(line).small());
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "ground row {} · tile {}",
                                pick.row(),
                                pick.tile
                            ))
                            .small()
                            .color(ui.visuals().weak_text_color()),
                        );
                    });
                    if response.clicked() {
                        picked = Some((pick.tile, label.clone()));
                    }
                }
            });
        }
        if let Some((tile, label)) = picked {
            self.paint.tile = tile;
            self.notice = Some(format!("Painting with {label} (tile {tile})"));
        }
    }

    /// The tile view's picker: the map's defined tile ids as a grid, each button carrying its
    /// swatch, its id and its ground's name on hover.
    pub(crate) fn tile_picker(&mut self, ui: &mut egui::Ui, table: &TileTable, defined: usize) {
        ui.label(
            egui::RichText::new(format!(
                "Tile {} selected · {defined} defined id{} in the map's table",
                self.paint.tile,
                crate::ui::widgets::plural_suffix(defined)
            ))
            .small(),
        );
        let rows: Vec<(u8, String, String)> = (0..=254u8)
            .filter(|id| table.is_defined(*id))
            .map(|id| {
                let name = self
                    .tile_names
                    .as_ref()
                    .map(|names| names.tile_name(id))
                    .unwrap_or_else(|| "No ground".to_string());
                let tip = self
                    .tile_names
                    .as_ref()
                    .map(|names| names.tile_tooltip(id))
                    .unwrap_or_default();
                (id, name, tip)
            })
            .collect();
        let current = self.paint.tile;
        let mut picked = None;
        egui::CollapsingHeader::new("Tile picker")
            .default_open(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("terrain-tile-picker")
                    .max_height(180.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        egui::Grid::new("paint-tiles")
                            .num_columns(6)
                            .spacing([3.0, 3.0])
                            .show(ui, |ui| {
                                let mut column = 0;
                                for (id, name, tip) in &rows {
                                    let colour = colour32(overlay::tile_colour(usize::from(*id)));
                                    let text = if luminance(colour) > 0.55 {
                                        crate::ui::style::EMBER_FORGE.black
                                    } else {
                                        crate::ui::style::EMBER_FORGE.white
                                    };
                                    let button = egui::Button::new(
                                        egui::RichText::new(format!("{id}")).small().color(text),
                                    )
                                    .fill(colour)
                                    .selected(current == *id);
                                    if ui
                                        .add(button)
                                        .on_hover_text(format!("{name}\n{tip}"))
                                        .clicked()
                                    {
                                        picked = Some(*id);
                                    }
                                    column += 1;
                                    if column % 6 == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
            });
        if let Some(id) = picked {
            self.paint.tile = id;
        }
    }

    /// The water tool (r70): one gesture, no dialog flow. Click dry ground to add water there,
    /// click water to select it; the panel shows the surface level and the depth that sets it.
    pub(crate) fn water_tools(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        self.refresh_water_if_stale();
        let Some((empty, sources, has_chunk)) = self.map.as_ref().map(|m| {
            (
                m.water().is_empty(),
                m.water().len(),
                m.water_source().is_some(),
            )
        }) else {
            ui.label("No map open. File > Open map…");
            return;
        };
        ui.label(
            egui::RichText::new(if empty {
                "No water yet".to_string()
            } else {
                format!(
                    "{sources} water area{}",
                    crate::ui::widgets::plural_suffix(sources)
                )
            })
            .small(),
        );
        ui.label(
            egui::RichText::new(
                "Click dry ground to add water there · click water to select it. The surface \
                 stands at the clicked ground plus the depth below; water cannot start under an \
                 object or building, and a level that would flood a building is refused.",
            )
            .small()
            .weak(),
        );
        let _ = has_chunk;
        let hint = "Height units above the ground where you click (50 is wading depth)";
        field(ui, "New water depth", hint, |ui| {
            ui.add(
                egui::DragValue::new(&mut self.new_water_depth)
                    .range(1..=u16::MAX)
                    .speed(1.0),
            )
            .on_hover_text(hint);
        });
        let rows: Vec<WaterBodyInfo> = self.water_bodies.clone();
        egui::ScrollArea::vertical()
            .id_salt("terrain-water-bodies")
            .max_height(140.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (index, body) in rows.iter().enumerate() {
                    let flooding = body.covered_fixed > 0;
                    let title = format!("Water {}", index + 1);
                    let subtitle = format!("surface {} \u{b7} {} cells", body.level, body.cells);
                    let tip = format!("{title} \u{b7} {subtitle}");
                    let content = ListRow {
                        icon: Some(if flooding { Icon::Alert } else { Icon::Drop }),
                        subtitle: Some(&subtitle),
                        selected: self.selected_water == Some(index),
                        badge: flooding.then_some(("floods", widgets::BadgeTone::Warn)),
                        tooltip: Some(&tip),
                        ..ListRow::new(&title)
                    };
                    let id = egui::Id::unique(("terrain-water", index));
                    if widgets::list_row(ui, id, content).clicked() {
                        self.select_water(index);
                        if let Some((x, y)) = rows.get(index).map(|b| b.seed) {
                            self.look_at(x, y);
                        }
                    }
                }
            });
        let Some(index) = self.selected_water else {
            return;
        };
        let Some(body) = rows.get(index).copied() else {
            self.selected_water = None;
            return;
        };
        ui.separator();
        ui.label(egui::RichText::new(format!("Water {} selected", index + 1)).strong());
        // The depth field edits a draft and writes on release: one undo entry and one scene
        // rebuild per edit, not one per frame of the drag.
        let mut depth = match self.water_draft {
            Some((i, d)) if i == index => d,
            _ => body.depth,
        };
        let response = field(
            ui,
            "Depth",
            "The water's surface over the ground it started on",
            |ui| Some(ui.add(egui::DragValue::new(&mut depth).speed(1.0))),
        );
        if response.as_ref().is_some_and(egui::Response::changed) {
            self.water_draft = Some((index, depth));
        }
        if response.is_some_and(|r| !r.dragged() && !r.has_focus()) {
            if let Some((i, d)) = self.water_draft.take() {
                if i == index && d != body.depth {
                    self.set_water_depth(index, d);
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Surface").color(style::theme(ui.ctx()).dim));
            for (text, delta) in [("-100", -100), ("-10", -10), ("+10", 10), ("+100", 100)] {
                if widgets::button(
                    ui,
                    ButtonKind::Default,
                    None,
                    text,
                    true,
                    "Raise or lower the water's surface by this much",
                )
                .clicked()
                {
                    self.adjust_water_level(index, delta);
                }
            }
        });
        if widgets::button(
            ui,
            ButtonKind::Danger,
            Some(Icon::Trash),
            "Remove this water",
            true,
            "Take this water area off the map",
        )
        .clicked()
        {
            self.remove_water_body(index);
            return;
        }
        ui.label(
            egui::RichText::new(format!(
                "surface {} = ground {} + depth {} · {} cell{} too deep to wade (more than {} \
                 below the surface)",
                body.level,
                body.level.saturating_sub(u32::from(body.depth)),
                body.depth,
                body.deep,
                crate::ui::widgets::plural_suffix(body.deep),
                water::WADING_DEPTH
            ))
            .small(),
        );
        if body.covered_fixed > 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "{} {} building{} or start point{} stand in this water: lower the surface \
                     or move them",
                    crate::ui::icons::Icon::Alert.glyph(),
                    body.covered_fixed,
                    crate::ui::widgets::plural_suffix(body.covered_fixed),
                    crate::ui::widgets::plural_suffix(body.covered_fixed)
                ),
            );
        }
        if body.covered_loose > 0 {
            ui.label(
                egui::RichText::new(format!(
                    "{} object{} or unit{} stand in this water",
                    body.covered_loose,
                    crate::ui::widgets::plural_suffix(body.covered_loose),
                    crate::ui::widgets::plural_suffix(body.covered_loose)
                ))
                .small()
                .weak(),
            );
        }
        ui.label(
            egui::RichText::new(format!(
                "{} water undo · {} redo (Ctrl+Z / Ctrl+Y)",
                self.water_history.undo_len(),
                self.water_history.redo_len()
            ))
            .small()
            .weak(),
        );
    }

    /// The climate picker: the map's own weather type (chunk `0x1F40`) or another shipped type,
    /// and the sky, fog and light tables the viewport draws with it.
    pub(crate) fn climate_tools(&mut self, ui: &mut egui::Ui) {
        if self.map.is_none() {
            return;
        }
        let own = self.map.as_ref().and_then(|m| m.source_climate_type());
        let mut pick = self.climate;
        let current = self.climate.label();
        field(ui, "Weather", "The weather type the viewport draws", |ui| {
            widgets::combo(
                ui,
                "terrain-climate",
                current.as_str(),
                ComboWidth::Fill,
                |ui| {
                    ui.selectable_value(
                        &mut pick,
                        climate::ClimateChoice::Map,
                        climate::ClimateChoice::Map.label(),
                    );
                    for (byte, name) in climate::TYPES {
                        ui.selectable_value(
                            &mut pick,
                            climate::ClimateChoice::Type(byte),
                            format!("{byte}  {name}"),
                        );
                    }
                },
            );
        });
        if pick != self.climate {
            if let Err(e) = self.set_climate_type(pick) {
                self.notice = Some(e);
            }
        }
        let own_text = own.map_or_else(
            || "the map carries no weather byte".to_string(),
            |byte| format!("the map's own: {byte}  {}", climate::type_name(byte)),
        );
        ui.label(egui::RichText::new(own_text).small().weak());
        let drawing = self.map.as_ref().and_then(|m| m.climate_type());
        ui.label(
            egui::RichText::new(drawing.map_or_else(
                || "drawing: no climate".to_string(),
                |byte| format!("drawing: type {byte}  {}", climate::type_name(byte)),
            ))
            .small()
            .weak(),
        );
        ui.label(
            egui::RichText::new(
                "The viewport draws the type's shipped sky, fog and light \
                 (script/WeatherN.lua) at the map's time of day; Save writes the weather byte \
                 when the map carries one.",
            )
            .small()
            .weak(),
        );
    }

    /// The minimap overview: whether the map carries chunk `0x35`, the regenerate button and the
    /// stored and generated pictures side by side.
    pub(crate) fn minimap_tools(&mut self, ui: &mut egui::Ui) {
        let Some(map) = self.map.as_ref() else {
            return;
        };
        let has = map.stored_minimap().is_some();
        let text = if has {
            "The map carries the 128x128 overview. Regenerate builds a new one from the tiles \
             and the map's ground colours; Save writes it **only after** the button, so an \
             edit never replaces the map's own picture."
        } else {
            "The map carries no overview: the game draws such a minimap flat blue. Regenerate \
             builds one from the tiles; Save then adds it."
        };
        ui.label(egui::RichText::new(text).small().weak());
        ui.horizontal_wrapped(|ui| {
            for rule in minimap::MinimapRule::ALL {
                if widgets::chip(ui, rule.label(), self.minimap_rule == rule).clicked() {
                    self.minimap_rule = rule;
                }
            }
        });
        if widgets::button(
            ui,
            ButtonKind::Default,
            Some(Icon::Redo),
            "Regenerate minimap",
            true,
            "Build a new overview from the tiles; Save then writes it",
        )
        .clicked()
        {
            self.regenerate_minimap();
        }
        let Some(map) = self.map.as_ref() else {
            return;
        };
        let stored = map.stored_minimap();
        let generated = map.generated_minimap();
        let Some(generated) = generated else {
            return;
        };
        let side = minimap::SIDE;
        if self.minimap_preview.is_none() {
            self.minimap_preview = Some(texture_of_raster(
                ui.ctx(),
                "terrain-minimap-generated",
                &generated,
            ));
        }
        if self.minimap_stored.is_none() {
            if let Some(stored) = stored.as_deref() {
                self.minimap_stored = Some(texture_of_raster(
                    ui.ctx(),
                    "terrain-minimap-stored",
                    stored,
                ));
            }
        }
        let width = (ui.available_width() * 0.5 - 6.0).clamp(96.0, 150.0);
        ui.horizontal(|ui| {
            for (label, texture) in [
                ("stored (the file)", self.minimap_stored.as_ref()),
                ("generated", self.minimap_preview.as_ref()),
            ] {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(label).small().weak());
                    match texture {
                        Some(texture) => {
                            ui.add(egui::Image::new((texture.id(), egui::vec2(width, width))));
                        }
                        None => {
                            ui.label(egui::RichText::new("(none)").small().weak());
                        }
                    }
                });
            }
        });
        if let Some(stored) = stored.as_deref() {
            if let Some((mean, void_stored, void_ours)) =
                minimap_difference(Some(stored), &generated)
            {
                ui.label(
                    egui::RichText::new(format!(
                        "mean |Δ| {mean:.1} per channel · void {:.1} % stored, {:.1} % ours · \
                         {side}×{side}",
                        void_stored * 100.0,
                        void_ours * 100.0
                    ))
                    .small()
                    .weak(),
                );
            }
        }
    }

    /// The overlay selector, its legend and the passability minimap.
    pub(crate) fn overlay_tools(&mut self, ui: &mut egui::Ui) {
        let mut mode = self.overlay;
        let chosen = ui
            .horizontal(|ui| {
                widgets::segmented(
                    ui,
                    &mut mode,
                    &[OverlayMode::None, OverlayMode::Passability],
                    |mode| mode.label().to_string(),
                )
            })
            .inner;
        if let Some(mode) = chosen {
            self.set_overlay(mode);
        }
        if self.overlay != OverlayMode::Passability {
            return;
        }
        if let Some(note) = &self.passability_note {
            ui.label(egui::RichText::new(note).small());
        }
        let Some(counts) = self.passability.as_ref().map(PassabilityGrid::counts) else {
            return;
        };
        egui::Grid::new("passability-legend")
            .num_columns(2)
            .spacing([6.0, 2.0])
            .show(ui, |ui| {
                for (reason, cells) in &counts {
                    if *reason == Reason::Open {
                        continue;
                    }
                    let colour = colour32(reason.colour());
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, colour);
                    ui.label(egui::RichText::new(format!("{}: {cells}", reason.label())).small());
                    ui.end_row();
                }
            });
        ui.label(
            egui::RichText::new(
                "The tint is drawn over the ground in the viewport; open cells stay clear.",
            )
            .small()
            .weak(),
        );
        self.passability_minimap(ui);
    }

    /// The passability minimap: one texel per cell, the reason's colour over the panel's grey.
    pub(crate) fn passability_minimap(&mut self, ui: &mut egui::Ui) {
        let Some(side) = self.passability.as_ref().map(|p| usize::from(p.side())) else {
            return;
        };
        if side == 0 {
            return;
        }
        if self.passability_texture.is_none() {
            let Some(grid) = self.passability.as_ref().map(PassabilityGrid::colour_grid) else {
                return;
            };
            let background = 0.16f32;
            let mut pixels = Vec::with_capacity(side * side);
            for c in grid {
                let alpha = c.get(3).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                let mix = |v: f32| {
                    let over = v.clamp(0.0, 1.0) * alpha + background * (1.0 - alpha);
                    (over * 255.0 + 0.5) as u8
                };
                pixels.push(egui::Color32::from_rgb(
                    mix(c.first().copied().unwrap_or(0.0)),
                    mix(c.get(1).copied().unwrap_or(0.0)),
                    mix(c.get(2).copied().unwrap_or(0.0)),
                ));
            }
            let image = egui::ColorImage::new([side, side], pixels);
            self.passability_texture = Some(ui.ctx().load_texture(
                "passability-minimap",
                image,
                egui::TextureOptions::NEAREST,
            ));
        }
        if let Some(texture) = &self.passability_texture {
            let width = ui.available_width().clamp(64.0, 280.0);
            ui.add(egui::Image::new((texture.id(), egui::vec2(width, width))));
        }
    }

    /// The lint: run it, list the findings, and click one to go to its cell.
    pub(crate) fn lint_tools(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let run = widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Check),
                "Run lint",
                true,
                "Check the map again now",
            )
            .clicked();
            if self.lint_stale {
                ui.label(
                    egui::RichText::new("the map changed since the last run")
                        .small()
                        .weak(),
                );
            }
            if run {
                self.run_lint();
            }
        });
        let Some(report) = &self.lint else {
            ui.label(egui::RichText::new("No lint run yet").small().weak());
            return;
        };
        if report.is_clean() {
            ui.label("The map lints clean.");
            return;
        }
        let summary = format!(
            "{} issue{} · {} unreachable · {} on blocked cells · {} water body{} the game drops",
            report.issues.len(),
            crate::ui::widgets::plural_suffix(report.issues.len()),
            report.count(LintKind::UnreachableRegion),
            report.count(LintKind::UnitOnBlocked)
                + report.count(LintKind::BuildingOnBlocked)
                + report.count(LintKind::PortalOnBlocked)
                + report.count(LintKind::StartBlocked),
            report.count(LintKind::WaterSeedDropped),
            crate::ui::widgets::plural_suffix(report.count(LintKind::WaterSeedDropped))
        );
        ui.label(egui::RichText::new(summary).small().strong());
        let rows: Vec<(usize, String, (u16, u16))> = report
            .issues
            .iter()
            .enumerate()
            .map(|(i, issue)| {
                (
                    i,
                    format!("({}, {})  {}", issue.cell.0, issue.cell.1, issue.message),
                    issue.cell,
                )
            })
            .collect();
        // A big map's lint grows with its issues; the rest stay in `rows` (EDAUD-45).
        const MAX_ROWS: usize = 200;
        let (shown, hidden) = match rows.get(..MAX_ROWS) {
            Some(shown) if rows.len() > MAX_ROWS => (shown, rows.len() - MAX_ROWS),
            _ => (&rows[..], 0usize),
        };
        egui::ScrollArea::vertical()
            .id_salt("terrain-lint")
            .max_height(200.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (index, line, cell) in shown {
                    if ui
                        .selectable_label(
                            self.selected_issue == Some(*index),
                            egui::RichText::new(line).small(),
                        )
                        .clicked()
                    {
                        self.selected_issue = Some(*index);
                        self.look_at(cell.0, cell.1);
                    }
                }
                if hidden > 0 {
                    ui.label(
                        egui::RichText::new(format!(
                            "… {} more issue{}: fix or filter the listed ones first",
                            hidden,
                            crate::ui::widgets::plural_suffix(hidden)
                        ))
                        .weak()
                        .small(),
                    );
                }
            });
    }

    /// The tiling view's legend.
    pub(crate) fn legend(&mut self, ui: &mut egui::Ui) {
        let Some(map) = self.map.as_ref() else {
            return;
        };
        let doc = map.document();
        let names: Vec<(u8, String)> = overlay::legend(doc)
            .into_iter()
            .take(24)
            .map(|row| {
                let name = self
                    .tile_names
                    .as_ref()
                    .and_then(|names| names.legend_name(row.tile))
                    .unwrap_or_else(|| format!("Tile {}", row.tile));
                (row.tile, name)
            })
            .collect();
        let rows: Vec<(u8, u64, f32)> = overlay::legend(doc)
            .into_iter()
            .take(24)
            .map(|row| (row.tile, row.cells, row.share))
            .collect();
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("Tile legend (cells, share)")
                .small()
                .strong(),
        );
        egui::Grid::new("tile-legend")
            .num_columns(3)
            .spacing([8.0, 2.0])
            .show(ui, |ui| {
                for ((tile, name), (_, cells, share)) in names.iter().zip(rows.iter()) {
                    let colour = colour32(overlay::tile_colour(usize::from(*tile)));
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, colour);
                    ui.label(egui::RichText::new(format!("{name}  (tile {tile})")).small());
                    ui.label(
                        egui::RichText::new(format!("{cells}  ({:.1} %)", share * 100.0)).small(),
                    );
                    ui.end_row();
                }
            });
    }
    /// The left bar's picture of the map: the map's own `0x35` raster when it carries one, else a
    /// picture generated from the tiles and the palette (never written to the map).
    pub(crate) fn ensure_minimap_picture(&mut self, ctx: &egui::Context) {
        let Some(map) = self.map.as_ref() else {
            self.minimap_picture = None;
            self.minimap_key = None;
            return;
        };
        let key = (
            map.side(),
            map.changed_tile_cells(),
            self.minimap_stamp.wrapping_mul(2) + u64::from(self.art.is_some()),
        );
        if self.minimap_picture.is_some() && self.minimap_key == Some(key) {
            return;
        }
        // The map's own picture when it carries one (the game shows it); else the game's own
        // fallback for such a map (texture averages, water tint, relief), never written back.
        let raster = match map
            .stored_minimap()
            .filter(|r| r.len() == minimap::SIDE * minimap::SIDE * minimap::TEXEL)
        {
            Some(stored) => stored,
            None => {
                let colours = minimap::fallback_colours(map.document(), self.art.as_deref());
                minimap::generate(map.side(), map.tiles().tiles(), &colours)
            }
        };
        self.minimap_picture = Some(texture_of_raster(ctx, "terrain-minimap-left", &raster));
        self.minimap_key = Some(key);
    }
    /// The swatch texture of a ground's own base texture (decoded once, downscaled to
    /// [`SWATCH_PX`]), `None` when the install's art is not open or the file does not decode.
    pub(crate) fn swatch(&mut self, ctx: &egui::Context, row: u8) -> Option<egui::TextureId> {
        if let Some(texture) = self.swatches.get(&row) {
            return Some(texture.id());
        }
        let stem = self
            .tile_names
            .as_ref()
            .and_then(|names| names.ground_file(row))
            .map(str::to_string);
        let art = self.art.clone()?;
        let image = ground_swatch(art.as_ref(), stem.as_deref(), row)?;
        let texture = ctx.load_texture(
            format!("terrain-ground-swatch-{row}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        let id = texture.id();
        self.swatches.insert(row, texture);
        Some(id)
    }
    /// The map's quick actions: where it was saved, the last play, and the histories' counts. The
    /// one Save (Ctrl+S) and Play (F5) live in the title bar (UX-07).
    pub(crate) fn file_tools(&mut self, ui: &mut egui::Ui) {
        if let Some(path) = &self.saved_path {
            ui.label(
                egui::RichText::new(format!("saved: {}", path.display()))
                    .small()
                    .weak(),
            );
        }
        if let Some(line) = &self.play_line {
            ui.label(egui::RichText::new(line).small().weak());
        }
        let last = self
            .last_edit()
            .map_or("no edit yet".to_string(), |k| k.label().to_string());
        ui.label(
            egui::RichText::new(format!(
                "{} height undo · {} tile undo · {} water undo · last edit {last} · \
                 {} height redo, {} tile redo, {} water redo",
                self.history.undo_len(),
                self.paint_history.undo_len(),
                self.water_history.undo_len(),
                self.history.redo_len(),
                self.paint_history.redo_len(),
                self.water_history.redo_len()
            ))
            .small()
            .weak(),
        );
    }
}

/// The swatch size of a ground in the picker, in texels (square): the picker's tiles are 52
/// points wide, so the picture is decoded once at nearly that size.
pub const SWATCH_PX: usize = 48;

/// A ground tile's size, in points: the catalogue's icon tile (52 × 52), so the grounds read as
/// the same kind of grid as the building palettes.
pub const GROUND_TILE_PX: f32 = 52.0;

/// Whether a ground's tile is shown for a search needle: the one search rule (EDAUD-15) over
/// the name — every word, any order, case-insensitive — or the needle is the tile id or the
/// ground's material row. An empty needle shows everything.
pub fn ground_matches(label: &str, pick: Pickable, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if crate::ui::widgets::search_matches(needle, label) {
        return true;
    }
    let id = needle.trim();
    id.parse::<u8>()
        .is_ok_and(|n| n == pick.tile || n == pick.row())
}

/// One ground tile, drawn like a catalogue icon tile: the ground's own texture (or its flat
/// colour where the install's art has none), a hover background and the selection ring.
pub fn ground_tile(
    ui: &mut egui::Ui,
    texture: Option<egui::TextureId>,
    fallback: egui::Color32,
    selected: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(GROUND_TILE_PX, GROUND_TILE_PX),
        egui::Sense::click(),
    );
    let visuals = ui.visuals();
    let background = if selected {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.bg_fill
    } else {
        visuals.faint_bg_color
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, background);
    let inner = rect.shrink(3.0);
    match texture {
        Some(id) => {
            painter.image(
                id,
                inner,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                crate::ui::style::EMBER_FORGE.white,
            );
        }
        None => {
            painter.rect_filled(inner, 3.0, fallback);
        }
    }
    let stroke = if selected {
        egui::Stroke::new(2.0, visuals.selection.stroke.color)
    } else if response.hovered() {
        egui::Stroke::new(1.0, visuals.widgets.hovered.bg_stroke.color)
    } else {
        egui::Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color)
    };
    painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
    response
}

/// A ground's own picture as a small swatch: the base texture at the largest shipped level,
/// box-averaged down to [`SWATCH_PX`]. `stem` is the material texture name the install's mesh
/// carries (`landscape_island_025_flowers`); `row` is the fallback the texture list names.
/// Also the New map dialog's ground swatch (EDNAV-1, called with `stem = None`).
pub(crate) fn ground_swatch(
    art: &sf_render::Art,
    stem: Option<&str>,
    row: u8,
) -> Option<egui::ColorImage> {
    let texture = stem
        .and_then(|stem| {
            (1..=12)
                .rev()
                .find_map(|level| {
                    art.terrain_texture_at(&format!("texture/terrain/{stem}_l{level}.tga"))
                })
                .or_else(|| art.texture_at(&format!("texture/{stem}.dds")))
                .or_else(|| art.texture_at(stem))
        })
        .or_else(|| {
            art.landscape_texture(u16::from(row))
                .and_then(|path| art.texture_at(path))
        })?;
    let texels = texture.texels().ok()?;
    let (w, h) = (texture.width as usize, texture.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let mut pixels = Vec::with_capacity(SWATCH_PX * SWATCH_PX);
    for y in 0..SWATCH_PX {
        for x in 0..SWATCH_PX {
            let x0 = x * w / SWATCH_PX;
            let x1 = (((x + 1) * w) / SWATCH_PX).max(x0 + 1).min(w);
            let y0 = y * h / SWATCH_PX;
            let y1 = (((y + 1) * h) / SWATCH_PX).max(y0 + 1).min(h);
            let mut sum = [0u32; 3];
            let mut count = 0u32;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let at = (sy * w + sx) * 4;
                    for (channel, out) in sum.iter_mut().enumerate() {
                        *out += u32::from(texels.get(at + channel).copied().unwrap_or(0));
                    }
                    count += 1;
                }
            }
            let count = count.max(1);
            pixels.push(egui::Color32::from_rgb(
                u8::try_from(sum[0] / count).unwrap_or(255),
                u8::try_from(sum[1] / count).unwrap_or(255),
                u8::try_from(sum[2] / count).unwrap_or(255),
            ));
        }
    }
    Some(egui::ColorImage::new([SWATCH_PX, SWATCH_PX], pixels))
}

/// A minimap raster as an egui texture (the panel draws the stored and the generated one). The
/// bytes are the file's `B, G, R` order, so they are converted to display RGB first.
fn texture_of_raster(ctx: &egui::Context, name: &str, raster: &[u8]) -> egui::TextureHandle {
    let side = minimap::SIDE;
    let rgb = minimap::to_rgb(raster);
    let pixels: Vec<egui::Color32> = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            egui::Color32::from_rgb(
                p.first().copied().unwrap_or(0),
                p.get(1).copied().unwrap_or(0),
                p.get(2).copied().unwrap_or(0),
            )
        })
        .collect();
    let image = egui::ColorImage::new([side, side], pixels);
    ctx.load_texture(name, image, egui::TextureOptions::NEAREST)
}

/// How a regenerated minimap differs from the stored one: `(mean |Δ| per channel, share of the
/// stored raster's void texels, share of the regenerated one's)`. `None` when the map has no
/// stored raster to compare with.
pub(crate) fn minimap_difference(
    stored: Option<&[u8]>,
    generated: &[u8],
) -> Option<(f64, f64, f64)> {
    let stored = stored?;
    if stored.len() != generated.len() || stored.is_empty() {
        return None;
    }
    let mean = stored
        .iter()
        .zip(generated.iter())
        .map(|(a, b)| (f64::from(*a) - f64::from(*b)).abs())
        .sum::<f64>()
        / stored.len() as f64;
    let share = |raster: &[u8]| {
        raster
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| **p == minimap::EMPTY)
            .count() as f64
            / (raster.len() / 3).max(1) as f64
    };
    Some((mean, share(stored), share(generated)))
}

/// A flat `0..=1` RGBA as an egui colour (the palette's own values, alpha included).
fn colour32(c: [f32; 4]) -> egui::Color32 {
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    egui::Color32::from_rgba_unmultiplied(
        channel(c.first().copied().unwrap_or(0.0)),
        channel(c.get(1).copied().unwrap_or(0.0)),
        channel(c.get(2).copied().unwrap_or(0.0)),
        channel(c.get(3).copied().unwrap_or(0.0)),
    )
}

/// The perceived luminance of a colour, `0..=1` (which text colour a swatch needs).
fn luminance(c: egui::Color32) -> f32 {
    let [r, g, b, _] = c.to_array();
    (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) / 255.0
}

/// The Map tab's inspector, top: the active tool's own settings, always open (UX-15).
///
/// The *Map painting* category that started folded is gone — the tool strip in the viewport picks
/// the tool, and its settings stand here. Returns whether the frame changed the map.
pub fn tool_options(ui: &mut egui::Ui, state: &mut TerrainEditor) -> bool {
    state.refresh_tile_names();
    if state.tool_released {
        ui.label(
            egui::RichText::new("Pick a tool in the strip to paint the ground")
                .small()
                .color(ui.visuals().weak_text_color()),
        );
        return std::mem::take(&mut state.edited_frame);
    }
    match state.tool {
        super::ui::Tool::Height => state.height_tools(ui),
        super::ui::Tool::Paint => {
            state.paint_tools(ui);
            if state.mode == ViewMode::Tiles {
                state.legend(ui);
            }
        }
        super::ui::Tool::Water => state.water_tools(ui),
        super::ui::Tool::Measure => measure_tools(ui, state),
    }
    std::mem::take(&mut state.edited_frame)
}

/// The measure tool's settings: the two ends, the distance and the way to clear it (UX-15). The
/// tool changes nothing on the map, so there is nothing to undo.
fn measure_tools(ui: &mut egui::Ui, state: &mut TerrainEditor) {
    ui.label(
        egui::RichText::new(
            "Click one cell, then another. The line and its distance show over the map; a third \
             click moves the far end.",
        )
        .small()
        .weak(),
    );
    match state.measure_line() {
        Some(line) => {
            ui.label(egui::RichText::new(line).small().strong());
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Close),
                "Clear the line",
                true,
                "Forget both ends of the measure",
            )
            .clicked()
            {
                state.measure = None;
            }
        }
        None => {
            ui.label(
                egui::RichText::new("No line yet: click the first cell")
                    .small()
                    .weak(),
            );
        }
    }
    ui.label(
        egui::RichText::new(
            "The count is the walk grid's: one cell's eight neighbours are one step each",
        )
        .small()
        .weak(),
    );
}

/// The Map tab's inspector, lower part: the map-wide settings, folded under their headings.
/// The Textured/Tiles view toggle lives in the tab's toolbar alone (EDAUD-38: one view toggle).
pub fn map_settings(ui: &mut egui::Ui, state: &mut TerrainEditor) -> bool {
    egui::CollapsingHeader::new("Overlays")
        .default_open(state.overlay != OverlayMode::None)
        .show(ui, |ui| state.overlay_tools(ui));
    egui::CollapsingHeader::new("Climate")
        .default_open(false)
        .show(ui, |ui| state.climate_tools(ui));
    egui::CollapsingHeader::new("Minimap picture")
        .default_open(false)
        .show(ui, |ui| state.minimap_tools(ui));
    egui::CollapsingHeader::new("Lint")
        .default_open(state.lint.is_some() && state.lint_stale)
        .show(ui, |ui| state.lint_tools(ui));
    egui::CollapsingHeader::new("Map file")
        .default_open(false)
        .show(ui, |ui| state.file_tools(ui));
    std::mem::take(&mut state.edited_frame)
}

/// The lint's state for the toolbar chip (UX-15): `None` before the first run, else the number of
/// findings, and whether the map changed since that run.
pub fn lint_state(state: &TerrainEditor) -> (Option<usize>, bool) {
    (
        state.lint.as_ref().map(|report| report.issues.len()),
        state.lint_stale,
    )
}

/// The words the lint chip shows, with the tone it wants.
pub fn lint_chip_text(state: &TerrainEditor) -> (String, crate::ui::widgets::BadgeTone) {
    use crate::ui::widgets::BadgeTone;
    match lint_state(state) {
        (None, _) => ("Lint map".to_string(), BadgeTone::Neutral),
        (Some(0), false) => ("Lint: clean".to_string(), BadgeTone::Ok),
        (Some(0), true) => ("Lint: changed".to_string(), BadgeTone::Warn),
        (Some(n), stale) => (
            if stale {
                format!("Lint: {n} · changed")
            } else {
                format!("Lint: {n} issue{}", crate::ui::widgets::plural_suffix(n))
            },
            BadgeTone::Warn,
        ),
    }
}
