// SPDX-License-Identifier: GPL-3.0-or-later
//! New map (EDAUD-47): a blank map of a chosen size, ground, height and climate, written where
//! the project keeps its maps and opened in the Map tab.
//!
//! # The game's options
//!
//! Every choice is the game's own, not a number of ours:
//!
//! * **Size** ([`SIDES`]): the sizes the shipped maps use. The install's 166 maps are 256, 512 and
//!   1024 cells a side (22 / 142 / 2), and `docs/spec/MAP-01.md` MAP-01-01 says the world grid is
//!   1024 cells wide whatever the map's size.
//! * **Ground** ([`GROUNDS`]): the 31 base texture slots of the map's ground table (chunk 3,
//!   MAP-01-05): tile `n` draws texture slot `n`, which chunk 4 maps to material row `n`
//!   (`terrain::tilenames`).
//! * **Climate** (`terrain::climate::TYPES`): the eight weather types the shipped `Weather0..7.lua`
//!   tables name (RENDER-03-14), written into the settings chunk `0x1F40`.
//! * **Height**: a flat height field, in the engine's height units, bounded by the editor's
//!   provisional range (`terrain::HEIGHT_MIN..=HEIGHT_MAX`).
//!
//! The map itself is [`crate::hub::seed::empty_map`]: the same writer the project templates use,
//! so the game and the editor load it like any map. Its file is written at once (a new file: the
//! project lists it as content and the Map tab opens it), not held for Save.

use std::path::{Path, PathBuf};

/// The map sizes the shipped maps use, in cells per side: 256, 512 and 1024 (measured over the
/// install's 166 maps; MAP-01-01).
pub const SIDES: [u16; 3] = [256, 512, 1024];

/// The ground choices: the ground table's 31 base texture slots, each mapping to its own
/// material row (`terrain::tilenames`, MAP-01-05).
pub const GROUNDS: std::ops::RangeInclusive<u8> = 1..=31;

/// What the dialog asks the editor to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewMapRequest {
    pub path: PathBuf,
    pub side: u16,
    pub tile: u8,
    pub height: u16,
    pub climate: u8,
}

/// What the New map window answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewMapAction {
    /// Write this map and open it.
    Create(NewMapRequest),
    /// The window's Cancel (or Esc).
    Close,
}

/// The New map dialog's fields.
pub struct NewMapState {
    /// Where the map is written, as typed.
    pub path: String,
    pub side: u16,
    pub tile: u8,
    pub height: u16,
    pub climate: u8,
    /// Why the last Create was refused.
    pub problem: Option<String>,
    /// The grounds' preview swatches, decoded once per row (EDNAV-1).
    swatches: std::collections::BTreeMap<u8, egui::TextureHandle>,
}

impl NewMapState {
    /// A dialog for a project folder: its `maps/` folder and the first size.
    pub fn new(folder: Option<&Path>) -> Self {
        let path = folder
            .map(|dir| dir.join("maps").join("new_map.map"))
            .unwrap_or_else(|| PathBuf::from("new_map.map"));
        Self {
            path: path.display().to_string(),
            side: SIDES[0],
            tile: 1,
            height: 0,
            climate: 0,
            problem: None,
            swatches: std::collections::BTreeMap::new(),
        }
    }

    /// A ground slot's label: the install's kind word for the material row the slot draws
    /// (`landscape_island_025_flowers` -> "Flowers"; EDNAV-1), else the plain "Ground N".
    fn ground_label(art: Option<&sf_render::Art>, tile: u8) -> String {
        let kind = art
            .and_then(|art| art.landscape_texture(u16::from(tile)))
            .and_then(super::tilenames::kind_of_texture_name);
        match kind {
            Some(kind) => format!("{tile}  {kind}"),
            None => format!("Ground {tile}"),
        }
    }

    /// The selected ground's label, for the probes (`newmap.ground`).
    pub fn ground_label_text(&self, art: Option<&sf_render::Art>) -> String {
        Self::ground_label(art, self.tile)
    }

    /// A ground slot's swatch texture, decoded once from the install's texture for its material
    /// row (EDNAV-1); `None` when the art is absent or the texture does not decode.
    fn ground_swatch(
        &mut self,
        ctx: &egui::Context,
        art: &sf_render::Art,
        tile: u8,
    ) -> Option<egui::TextureId> {
        if let Some(texture) = self.swatches.get(&tile) {
            return Some(texture.id());
        }
        let image = super::panels::ground_swatch(art, None, tile)?;
        let texture = ctx.load_texture(
            format!("new-map-ground-{tile}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        let id = texture.id();
        self.swatches.insert(tile, texture);
        Some(id)
    }

    /// The request the fields name, or why they cannot make one.
    pub fn check(&self) -> Result<NewMapRequest, String> {
        let typed = self.path.trim();
        if typed.is_empty() {
            return Err("Type a file for the new map".to_string());
        }
        let mut path = PathBuf::from(typed);
        if path.extension().is_none() {
            path.set_extension("map");
        }
        if path.is_dir() {
            return Err(format!("{} is a folder: name the file", path.display()));
        }
        if path.exists() {
            return Err(format!(
                "{} is already there: choose another name",
                path.display()
            ));
        }
        if !SIDES.contains(&self.side) {
            return Err(format!(
                "{} cells a side is not one of the game's sizes ({})",
                self.side,
                SIDES
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !GROUNDS.contains(&self.tile) {
            return Err(format!(
                "Ground {} is not one of the map's {} base texture slots ({}..={})",
                self.tile,
                GROUNDS.clone().count(),
                GROUNDS.start(),
                GROUNDS.end()
            ));
        }
        if !(0..=7).contains(&self.climate) {
            return Err(format!(
                "Climate {} is not one of the eight shipped weather types (0..=7)",
                self.climate
            ));
        }
        Ok(NewMapRequest {
            path,
            side: self.side,
            tile: self.tile,
            height: self.height,
            climate: self.climate,
        })
    }

    /// The dialog's window. `None` while it is open with nothing decided; a Create or a Close
    /// once one was pressed (the caller then drops the state). `art` names the grounds and draws
    /// their swatches (EDNAV-1); without it the picker falls back to "Ground N".
    pub fn window(
        &mut self,
        ctx: &egui::Context,
        art: Option<&sf_render::Art>,
    ) -> Option<NewMapAction> {
        use crate::ui::style::EMBER_FORGE;
        let mut action = None;
        // A modal, not a plain window (EDAUD-51): the backdrop eats the clicks behind it.
        let modal = egui::Modal::new(egui::Id::unique("new-map")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.strong("New map");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Size");
                for side in SIDES {
                    ui.selectable_value(&mut self.side, side, format!("{side} × {side}"));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Ground");
                let selected = Self::ground_label(art, self.tile);
                egui::ComboBox::from_id_salt("new-map-ground")
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for tile in GROUNDS {
                            let label = Self::ground_label(art, tile);
                            let swatch = match art {
                                Some(art) => self.ground_swatch(ui.ctx(), art, tile),
                                None => None,
                            };
                            let response = ui.horizontal(|ui| {
                                if let Some(id) = swatch {
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(18.0, 18.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().image(
                                        id,
                                        rect,
                                        egui::Rect::from_min_max(
                                            egui::pos2(0.0, 0.0),
                                            egui::pos2(1.0, 1.0),
                                        ),
                                        crate::ui::style::EMBER_FORGE.white,
                                    );
                                }
                                ui.selectable_value(&mut self.tile, tile, label)
                            });
                            let kind = art
                                .and_then(|art| art.landscape_texture(u16::from(tile)))
                                .unwrap_or("(the install names no texture for this row)");
                            response.response.on_hover_text(format!(
                                "texture slot {tile}, material row {tile}: {kind}"
                            ));
                        }
                    })
                    .response
                    .on_hover_text(
                        "Texture slot of the map's ground table: the material row of the \
                         same number",
                    );
            });
            ui.horizontal(|ui| {
                ui.label("Height");
                ui.add(egui::Slider::new(
                    &mut self.height,
                    super::HEIGHT_MIN..=super::HEIGHT_MAX,
                ));
                ui.label("flat, in the engine's height units");
            });
            ui.horizontal(|ui| {
                ui.label("Climate");
                egui::ComboBox::from_id_salt("new-map-climate")
                    .selected_text(format!(
                        "{}  {}",
                        self.climate,
                        super::climate::type_name(self.climate)
                    ))
                    .show_ui(ui, |ui| {
                        for (byte, name) in super::climate::TYPES {
                            ui.selectable_value(&mut self.climate, byte, format!("{byte}  {name}"));
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("File");
                ui.add(
                    crate::ui::widgets::line_edit(&mut self.path)
                        .desired_width(380.0)
                        .hint_text("maps/new_map.map"),
                );
            });
            if let Some(problem) = &self.problem {
                ui.colored_label(EMBER_FORGE.warn, problem);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .button("Create the map")
                    .on_hover_text("Write the map and open it in the Map tab")
                    .clicked()
                {
                    match self.check() {
                        Ok(request) => action = Some(NewMapAction::Create(request)),
                        Err(problem) => self.problem = Some(problem),
                    }
                }
                if ui
                    .button("Cancel")
                    .on_hover_text("Make nothing (Esc)")
                    .clicked()
                {
                    action = Some(NewMapAction::Close);
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                action = Some(NewMapAction::Close);
            }
        });
        // A click on the backdrop closes.
        if action.is_none() && modal.should_close() {
            action = Some(NewMapAction::Close);
        }
        action
    }
}

/// Write the map the dialog checked: a whole new file, so it is on disk at once for the Map tab
/// to open (never a half-written one: the write goes through the temporary file and rename).
pub fn write(request: &NewMapRequest) -> Result<(), String> {
    let bytes =
        crate::hub::seed::empty_map(request.side, request.tile, request.height, request.climate);
    crate::staged::write_now(&request.path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-new-map-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Without art the grounds keep their plain names; with the install's texture list they take
    /// the texture's kind word (EDNAV-1).
    #[test]
    fn ground_labels_fall_back_without_art() {
        assert_eq!(NewMapState::ground_label(None, 3), "Ground 3");
    }

    #[test]
    fn the_fields_make_a_request_and_the_bad_ones_are_refused() {
        let mut state = NewMapState::new(None);
        state.path = "made/new_map.map".to_string();
        state.side = 512;
        state.tile = 9;
        state.height = 120;
        state.climate = 3;
        let request = state.check().expect("valid fields");
        assert_eq!(request.path, PathBuf::from("made/new_map.map"));
        assert_eq!(
            (request.side, request.tile, request.height, request.climate),
            (512, 9, 120, 3)
        );
        // No extension: `.map` is added.
        state.path = "made/other".to_string();
        assert_eq!(
            state.check().expect("valid").path,
            PathBuf::from("made/other.map")
        );
        // Each field's bound and the empty path are refused with a sentence.
        state.path = " ".to_string();
        assert!(state.check().is_err());
        state.path = "made/ok.map".to_string();
        state.side = 100;
        assert!(state.check().is_err());
        state.side = 256;
        state.tile = 0;
        assert!(state.check().is_err());
        state.tile = 32;
        assert!(state.check().is_err());
        state.tile = 31;
        state.climate = 8;
        assert!(state.check().is_err());
    }

    /// The written map is a map: the game's and the editor's readers parse it, its side, ground,
    /// height and climate are the fields', and an existing file is never overwritten.
    #[test]
    fn the_written_map_reads_back_with_the_chosen_size_ground_height_and_climate() {
        let dir = scratch("write");
        let request = NewMapRequest {
            path: dir.join("maps/tiny.map"),
            side: 256,
            tile: 7,
            height: 333,
            climate: 2,
        };
        write(&request).expect("the map is written");
        let bytes = std::fs::read(&request.path).expect("the file is there");
        let doc = sf_map::MapDocument::parse(&bytes).expect("the map parses");
        let tiles = doc.views.tile_layer.as_ref().expect("a tile layer");
        assert_eq!(tiles.map_size, 256);
        assert!(tiles.tiles.iter().all(|tile| *tile == 7));
        let heights = doc.height_field().expect("a height field");
        assert_eq!(heights.len(), 256 * 256);
        assert!(heights.iter().all(|height| *height == 333));
        assert_eq!(
            doc.views
                .settings
                .as_ref()
                .and_then(|settings| settings.weather),
            Some(2)
        );
        assert_eq!(doc.views.start_points.len(), 1);
        assert!(doc.views.objects.is_empty());
        // The editor's own reader takes it as well.
        let open = crate::terrain::map::OpenMap::open(&request.path).expect("the editor opens it");
        assert_eq!(open.side(), 256);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The dialog refuses a path that is already a file: a New map never overwrites one.
    #[test]
    fn an_existing_file_is_refused() {
        let dir = scratch("exists");
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("taken.map");
        std::fs::write(&path, b"keep me").expect("file");
        let mut state = NewMapState::new(Some(&dir));
        state.path = path.display().to_string();
        assert!(state.check().is_err());
        assert_eq!(std::fs::read(&path).expect("still there"), b"keep me");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
