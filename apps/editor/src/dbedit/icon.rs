// SPDX-License-Identifier: GPL-3.0-or-later
//! The icon of a row and its **Replace…** (`docs/spec/EDITOR-DATA.md` EDITOR-DATA-6).
//!
//! # What the game's icon is
//!
//! Not a picture file per item or spell: an **icon quad**. An item names it in `item_ui` (chunk
//! 2012) `MeshName`, a spell line in `spell_lines` (2054) `MeshName`. The quad is a 4-vertex mesh
//! (`mesh/<name>.msb`, 422 bytes in the shipped data) whose UVs select one cell of a shared atlas
//! texture (`ui_item18`, `ui_spell5`, …). The UI loads it through the mesh name only
//! (`sf_ui::charwin::ItemArt` → `Skin::load`), so no Lua library row is involved.
//!
//! # Why a replacement makes a new quad
//!
//! Rewriting the atlas would repaint every icon on it. Replace… therefore gives the row an icon of
//! its own:
//!
//! 1. the chosen image is decoded (`sf_image::decode`) and written as `texture/<stem>.dds` under
//!    the mod folder, with its mip chain (`sf_image::write_dds`);
//! 2. the shipped quad's bytes are copied, its UVs normalised to the full 0…1 square (the cell
//!    selector has no meaning on a dedicated texture) and its material block's texture name set
//!    to `<stem>`; the file is written as `mesh/<stem>.msb`;
//! 3. the row's icon column is set to `<stem>` through the document, so the edit lands in the
//!    project's overlay with every other table edit.
//!
//! `<stem>` is `ui_icon_<kind><id>` (lower-case letters, digits and `_`), e.g. `ui_icon_item684`.

use super::model::TableDoc;
use crate::catalog::Kind;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// `item_ui`: the item's icon row (`MeshName`).
pub const ITEM_UI: u16 = 2012;
/// `spell_lines`: the spell's icon (`MeshName`).
pub const SPELL_LINES: u16 = 2054;

/// What a row's icon is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconArt {
    /// The icon quad the row names.
    pub mesh: String,
    /// The atlas texture the shipped quad's material names, when it names one.
    pub atlas: Option<String>,
}

/// The category word in a replacement's stem.
fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Units => "unit",
        Kind::Buildings => "building",
        Kind::Objects => "object",
        Kind::Items => "item",
        Kind::Spells => "spell",
    }
}

/// The icon mesh a row names, when it names one.
pub fn icon_of(doc: &TableDoc, kind: Kind, id: i64) -> Option<IconArt> {
    let mesh = match kind {
        Kind::Items => doc
            .child_rows(ITEM_UI, id)
            .first()
            .and_then(|row| row.fields.iter().find(|f| f.name == "MeshName"))
            .and_then(|f| f.value.as_str().map(str::to_string)),
        Kind::Spells => doc
            .value_of(SPELL_LINES, id, "MeshName")
            .and_then(|v| v.as_str().map(str::to_string)),
        // Units, buildings and objects show a 3-D model, not an icon mesh: the game renders
        // their picture from the model (`sf_ui::bust`), so there is no image to replace.
        _ => None,
    }?;
    let mesh = mesh.trim().to_string();
    if mesh.is_empty() {
        return None;
    }
    Some(IconArt { mesh, atlas: None })
}

/// The atlas a shipped quad's material names, read from its `.msb` bytes.
pub fn atlas_of(bytes: &[u8]) -> Option<String> {
    let doc = sf_assets::MsbDocument::parse(bytes).ok()?;
    doc.material_texture_name(0)
}

/// The stem a replacement writes: `ui_icon_<kind><id>`.
pub fn stem(kind: Kind, id: i64) -> String {
    format!("ui_icon_{}{id}", kind_word(kind))
}

/// The texture name's place in a material block: a fixed 64-byte NUL-terminated buffer at byte 18
/// of the 206-byte record (`sf_assets::material_texture_name_from_block`).
const TEXTURE_NAME_AT: usize = 18;
/// The buffer's length.
const TEXTURE_NAME_SIZE: usize = 64;

/// Copy a shipped icon quad for a texture of its own: UVs to the whole image, material texture
/// name to `texture`, and the file written back.
///
/// The texture name lives in a fixed 64-byte buffer of the material block; a name that does not fit
/// it (63 bytes plus the NUL) is refused rather than truncated.
pub fn rebuild_icon(bytes: &[u8], texture: &str) -> Result<Vec<u8>, String> {
    let mut doc = sf_assets::MsbDocument::parse(bytes)
        .map_err(|e| format!("the shipped icon mesh does not parse: {e}"))?;
    let Some(submesh) = doc.submeshes.first_mut() else {
        return Err("the shipped icon mesh has no submesh".to_string());
    };
    let Some(old) = submesh.material_texture_name() else {
        return Err("the shipped icon mesh names no texture".to_string());
    };
    if texture.is_empty() || texture.len() >= TEXTURE_NAME_SIZE {
        return Err(format!(
            "the icon's texture name must be 1..={} bytes",
            TEXTURE_NAME_SIZE - 1
        ));
    }
    if !patch_texture_name(&mut submesh.material_raw, &old, texture) {
        return Err(format!(
            "the material block does not carry '{old}' where it can be replaced"
        ));
    }
    normalise_uvs(submesh);
    Ok(doc.write())
}

/// Replace the texture name in a material block, NUL-padded inside its fixed buffer. Returns
/// whether the old name was where the reader looks for it.
fn patch_texture_name(block: &mut [u8], old: &str, new: &str) -> bool {
    let Some(buffer) = block.get(TEXTURE_NAME_AT..TEXTURE_NAME_AT + TEXTURE_NAME_SIZE) else {
        return false;
    };
    let current = buffer.split(|b| *b == 0).next().unwrap_or_default();
    if current != old.as_bytes() {
        return false;
    }
    if new.len() >= TEXTURE_NAME_SIZE {
        return false;
    }
    if let Some(buffer) = block.get_mut(TEXTURE_NAME_AT..TEXTURE_NAME_AT + TEXTURE_NAME_SIZE) {
        buffer.iter_mut().for_each(|b| *b = 0);
        if let Some(target) = buffer.get_mut(..new.len()) {
            target.copy_from_slice(new.as_bytes());
        }
        true
    } else {
        false
    }
}

/// Stretch a quad's UVs over the whole 0…1 square (a cell of an atlas becomes its own image).
fn normalise_uvs(submesh: &mut sf_assets::SubMesh) {
    let mut low = [f32::INFINITY; 2];
    let mut high = [f32::NEG_INFINITY; 2];
    for vertex in &submesh.vertices {
        for axis in 0..2 {
            let value = vertex.uv.get(axis).copied().unwrap_or(0.0);
            if let Some(slot) = low.get_mut(axis) {
                *slot = slot.min(value);
            }
            if let Some(slot) = high.get_mut(axis) {
                *slot = slot.max(value);
            }
        }
    }
    for axis in 0..2 {
        let span = high.get(axis).copied().unwrap_or(0.0) - low.get(axis).copied().unwrap_or(0.0);
        if !(span.is_finite() && span > 1e-6) {
            if let Some(slot) = high.get_mut(axis) {
                *slot = low.get(axis).copied().unwrap_or(0.0) + 1.0;
            }
        }
    }
    for vertex in &mut submesh.vertices {
        for axis in 0..2 {
            let low = low.get(axis).copied().unwrap_or(0.0);
            let high = high.get(axis).copied().unwrap_or(1.0);
            let span = (high - low).max(1e-6);
            let value = vertex.uv.get(axis).copied().unwrap_or(0.0);
            if let Some(slot) = vertex.uv.get_mut(axis) {
                *slot = ((value - low) / span).clamp(0.0, 1.0);
            }
        }
    }
}

/// What a replacement wrote and changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    /// The new icon's name (its mesh file's stem and its texture's stem).
    pub stem: String,
    /// `texture/<stem>.dds` under the mod folder.
    pub texture: PathBuf,
    /// `mesh/<stem>.msb` under the mod folder.
    pub mesh: PathBuf,
    /// The picture's size.
    pub size: (u32, u32),
    /// The DDS encoding the picture needed.
    pub format: &'static str,
}

/// Replace a row's icon with `image`, through `art` (the install's files) and into `mod_dir`.
///
/// The row's icon column is edited through `doc`, so the caller's overlay carries the change. A
/// kind whose picture is a 3-D model has no icon to replace and is refused.
pub fn replace(
    art: &sf_render::Art,
    doc: &mut TableDoc,
    kind: Kind,
    id: i64,
    image: &Path,
    mod_dir: &Path,
) -> Result<Replacement, String> {
    let icon = icon_of(doc, kind, id).ok_or_else(|| {
        format!(
            "{} {id} has no icon picture: {}",
            kind.singular(),
            match kind {
                Kind::Units | Kind::Buildings | Kind::Objects =>
                    "the game draws its picture from the 3-D model",
                _ => "the row names no icon mesh",
            }
        )
    })?;
    let bytes = art
        .read(&format!("mesh/{}.msb", icon.mesh))
        .or_else(|| art.read(&format!("skinning/b20/{}.msb", icon.mesh)))
        .ok_or_else(|| format!("the install has no icon mesh '{}'", icon.mesh))?;
    let stem = stem(kind, id);
    let mesh = rebuild_icon(&bytes, &stem)?;
    let source = std::fs::read(image).map_err(|e| format!("{}: {e}", image.display()))?;
    let decoded = sf_image::decode(&source).map_err(|e| format!("{}: {e}", image.display()))?;
    if decoded.width == 0 || decoded.height == 0 {
        return Err(format!("{}: the picture is empty", image.display()));
    }
    let format = sf_image::dds_write::choose_format(&decoded.pixels);
    let dds = sf_image::dds_write::write_dds(
        &decoded.pixels,
        decoded.width,
        decoded.height,
        format,
        true,
    )
    .map_err(|e| format!("{}: the picture does not encode: {e}", image.display()))?;
    let texture_dir = mod_dir.join("texture");
    let mesh_dir = mod_dir.join("mesh");
    let texture = texture_dir.join(format!("{stem}.dds"));
    let mesh_path = mesh_dir.join(format!("{stem}.msb"));
    write_icon_files(&texture, &dds, &mesh_path, &mesh)?;
    set_icon_mesh(doc, kind, id, &stem)?;
    Ok(Replacement {
        stem,
        texture,
        mesh: mesh_path,
        size: (decoded.width, decoded.height),
        format: format.label(),
    })
}

/// Write a replacement's two files through the staging store: inside the project's mod folder they
/// wait for the one Save, so Discard drops them and the icon reaches the mod with everything else;
/// with no project folder they are written now (B4).
fn write_icon_files(
    texture: &Path,
    dds: &[u8],
    mesh: &Path,
    mesh_bytes: &[u8],
) -> Result<(), String> {
    crate::staged::write(texture, dds)?;
    crate::staged::write(mesh, mesh_bytes)
}

/// Point a row's icon column at `stem` through the document.
pub fn set_icon_mesh(doc: &mut TableDoc, kind: Kind, id: i64, stem: &str) -> Result<(), String> {
    match kind {
        Kind::Items => {
            let rows = doc.child_rows(ITEM_UI, id);
            if rows.is_empty() {
                return Err(format!(
                    "item {id} has no icon row in table {ITEM_UI}; add one in the field list first"
                ));
            }
            doc.set_child_field(ITEM_UI, id, 0, "MeshName", Value::String(stem.to_string()))
                .map_err(|e| e.to_string())
        }
        Kind::Spells => doc
            .set_field(SPELL_LINES, id, "MeshName", Value::String(stem.to_string()))
            .map_err(|e| e.to_string()),
        _ => Err(format!("{} has no icon column", kind.title())),
    }
}

/// The icon panel: what the row's icon is, and the Replace… button's file field.
#[derive(Default)]
pub struct IconState {
    /// The image file to import.
    pub file: String,
    /// What the last replacement wrote, or why it refused.
    pub notice: Option<(bool, String)>,
}

impl IconState {
    /// Draw the icon row: the mesh the row names, and Replace… above a file field.
    ///
    /// `art` is the install's art (for reading the shipped quad); `doc` the document whose row is
    /// edited; `mod_dir` the folder the files are written into. Returns whether the document
    /// changed.
    pub fn panel(
        &mut self,
        ui: &mut egui::Ui,
        art: Option<&sf_render::Art>,
        doc: &mut TableDoc,
        kind: Kind,
        id: i64,
        mod_dir: &str,
    ) -> bool {
        let Some(icon) = icon_of(doc, kind, id) else {
            if matches!(kind, Kind::Units | Kind::Buildings | Kind::Objects) {
                ui.label(
                    egui::RichText::new("the picture is the 3-D model, not an icon image").weak(),
                );
            }
            return false;
        };
        let mut edited = false;
        ui.label(egui::RichText::new("Icon").strong());
        ui.label(
            egui::RichText::new(format!("quad {}", icon.mesh))
                .small()
                .weak(),
        )
        .on_hover_text(
            "the row's icon mesh: a quad whose UVs select one cell of its atlas texture \
             (item_ui 2012 or spell_lines 2054 MeshName)",
        );
        if let Some(atlas) = art
            .and_then(|art| art.read(&format!("mesh/{}.msb", icon.mesh)))
            .as_deref()
            .and_then(atlas_of)
        {
            ui.label(egui::RichText::new(format!("atlas {atlas}")).small().weak());
        }
        ui.horizontal(|ui| {
            ui.add(
                crate::ui::widgets::line_edit(&mut self.file)
                    .desired_width(180.0)
                    .hint_text("a PNG, DDS or TGA picture"),
            );
            let enabled =
                art.is_some() && !self.file.trim().is_empty() && !mod_dir.trim().is_empty();
            let button = ui.add_enabled(enabled, egui::Button::new("Replace…"));
            if !enabled {
                button.clone().on_disabled_hover_text(
                    "name a picture, open the game's install and set the project's mod folder",
                );
            } else if button.clicked() {
                let Some(art) = art else {
                    return;
                };
                match replace(
                    art,
                    doc,
                    kind,
                    id,
                    Path::new(self.file.trim()),
                    Path::new(mod_dir.trim()),
                ) {
                    Ok(done) => {
                        // The two files wait for the one Save inside the project's folder (B4).
                        let held = crate::staged::is_pending(&done.texture);
                        self.notice = Some((
                            false,
                            format!(
                                "{} {} ({} x {}, {}) and {}{} — the row now names {}",
                                if held { "staged" } else { "wrote" },
                                file_name(&done.texture),
                                done.size.0,
                                done.size.1,
                                done.format,
                                file_name(&done.mesh),
                                if held { " until Save writes both" } else { "" },
                                done.stem
                            ),
                        ));
                        edited = true;
                    }
                    Err(e) => self.notice = Some((true, e)),
                }
            }
        });
        if let Some((is_error, text)) = &self.notice {
            let color = if *is_error {
                crate::ui::style::EMBER_FORGE.error
            } else {
                crate::ui::style::EMBER_FORGE.ok
            };
            ui.colored_label(color, text.as_str());
        }
        edited
    }
}

/// A path's file name for a notice (never the whole path).
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::dbedit::model::testutil::cff;
    use sf_data::Database;

    /// A 422-byte-shaped icon quad: one submesh, four vertices, two triangles, a 206-byte material
    /// block carrying `ui_item18` behind the `00 02` tag.
    fn quad(atlas: &str) -> Vec<u8> {
        let mut raw = vec![0u8; 206];
        raw[0] = 0x00;
        raw[1] = 0x02;
        raw[TEXTURE_NAME_AT..TEXTURE_NAME_AT + atlas.len()].copy_from_slice(atlas.as_bytes());
        let doc = sf_assets::MsbDocument {
            submeshes: vec![sf_assets::SubMesh {
                vertices: vec![
                    vertex([0.0, 0.0, 0.0], [0.25, 0.25]),
                    vertex([1.0, 0.0, 0.0], [0.5, 0.25]),
                    vertex([1.0, 1.0, 0.0], [0.5, 0.5]),
                    vertex([0.0, 1.0, 0.0], [0.25, 0.5]),
                ],
                triangles: vec![
                    sf_assets::MeshTriangle {
                        indices: [0, 1, 2],
                        control: 0,
                    },
                    sf_assets::MeshTriangle {
                        indices: [0, 2, 3],
                        control: 0,
                    },
                ],
                material_raw: raw,
            }],
            bounding_box: ([0.0, 0.0, 0.0], [1.0, 1.0, 0.0]),
        };
        doc.write()
    }

    fn vertex(position: [f32; 3], uv: [f32; 2]) -> sf_assets::MeshVertex {
        sf_assets::MeshVertex {
            position,
            normal: [0.0, 0.0, 1.0],
            weights: [0xff; 4],
            uv,
            bone_indices: [0; 4],
        }
    }

    /// The rebuilt quad names the new texture and stretches its UVs over the whole image.
    #[test]
    fn a_rebuilt_icon_names_its_own_texture_and_fills_the_quad() {
        let bytes = quad("ui_item18");
        let rebuilt = rebuild_icon(&bytes, "ui_icon_item684").unwrap();
        let doc = sf_assets::MsbDocument::parse(&rebuilt).unwrap();
        assert_eq!(
            doc.material_texture_name(0).as_deref(),
            Some("ui_icon_item684")
        );
        let uvs: Vec<[f32; 2]> = doc.submeshes[0].vertices.iter().map(|v| v.uv).collect();
        assert_eq!(uvs[0], [0.0, 0.0]);
        assert_eq!(uvs[2], [1.0, 1.0]);
        for uv in &uvs {
            assert!((0.0..=1.0).contains(&uv[0]));
            assert!((0.0..=1.0).contains(&uv[1]));
        }
    }

    /// A name longer than the buffer is refused, not cut.
    #[test]
    fn a_name_too_long_for_the_block_is_refused() {
        let bytes = quad("ui_item18");
        let long = "a".repeat(TEXTURE_NAME_SIZE);
        let error = rebuild_icon(&bytes, &long).unwrap_err();
        assert!(error.contains("1..="), "{error}");
    }

    /// A record of `chunk` with the given numbers written at the field list's own offsets.
    fn record(chunk: u16, values: &[(&str, i64)]) -> Vec<u8> {
        let spec = sf_data::fields::spec(chunk).unwrap();
        let mut row = vec![0u8; usize::from(spec.record_size)];
        let mut at = 0usize;
        for field in spec.fields {
            if let Some((_, value)) = values.iter().find(|(n, _)| *n == field.name) {
                match field.kind.size() {
                    1 => row[at] = *value as u8,
                    2 => row[at..at + 2].copy_from_slice(&(*value as u16).to_le_bytes()),
                    4 => row[at..at + 4].copy_from_slice(&(*value as u32).to_le_bytes()),
                    _ => {}
                }
            }
            at += field.kind.size();
        }
        row
    }

    /// Write one text field of a record at its own offset.
    fn put_str(row: &mut [u8], chunk: u16, field_name: &str, text: &str) {
        let spec = sf_data::fields::spec(chunk).unwrap();
        let mut at = 0usize;
        for field in spec.fields {
            if field.name == field_name {
                let end = (at + text.len()).min(at + field.kind.size() - 1);
                row[at..end].copy_from_slice(&text.as_bytes()[..end - at]);
                return;
            }
            at += field.kind.size();
        }
    }

    /// The icon lookup reads the item's `item_ui` row and the spell line's own column.
    #[test]
    fn the_icon_column_is_read_for_items_and_spell_lines() {
        let mut ui = record(2012, &[("ItemID", 100), ("Count", 1)]);
        put_str(&mut ui, 2012, "MeshName", "ui_item_00");
        let mut line = record(2054, &[("SpellLineID", 7), ("MagicBase", 1)]);
        put_str(&mut line, 2054, "MeshName", "ui_spell_em_1");
        let item = record(2003, &[("ItemID", 100)]);
        let db = Database::parse(&cff(&[(2012, 1, ui), (2054, 1, line), (2003, 1, item)])).unwrap();
        let doc = TableDoc::new(db);
        let item_icon = icon_of(&doc, Kind::Items, 100).unwrap();
        assert_eq!(item_icon.mesh, "ui_item_00");
        let spell_icon = icon_of(&doc, Kind::Spells, 7).unwrap();
        assert!(
            spell_icon.mesh.starts_with("ui_spell_em_1"),
            "{spell_icon:?}"
        );
        // A model-drawn kind has no icon to replace.
        assert_eq!(icon_of(&doc, Kind::Units, 1), None);
        assert_eq!(stem(Kind::Items, 684), "ui_icon_item684");
        assert_eq!(stem(Kind::Spells, 18), "ui_icon_spell18");
    }

    /// Pointing the row at the new quad is an overlay edit; an item without an icon row says so.
    #[test]
    fn the_row_is_pointed_at_the_new_icon() {
        let mut doc = {
            let mut ui = record(2012, &[("ItemID", 100), ("Count", 1)]);
            put_str(&mut ui, 2012, "MeshName", "ui_item_00");
            let item = record(2003, &[("ItemID", 100)]);
            let db = Database::parse(&cff(&[(2012, 1, ui), (2003, 1, item)])).unwrap();
            TableDoc::new(db)
        };
        set_icon_mesh(&mut doc, Kind::Items, 100, "ui_icon_item100").unwrap();
        assert_eq!(
            icon_of(&doc, Kind::Items, 100).unwrap().mesh,
            "ui_icon_item100"
        );
        assert!(doc.is_changed(2012, 100));
        let error = set_icon_mesh(&mut doc, Kind::Items, 999, "ui_icon_item999").unwrap_err();
        assert!(error.contains("no icon row"), "{error}");
    }

    /// B4: the two files a replacement makes wait for the one Save inside the project's folder, so
    /// Discard takes them back rather than leaving them in the mod.
    #[test]
    fn a_replacements_two_files_wait_for_save_and_discard_drops_them() {
        let dir = std::env::temp_dir().join(format!("editor-icon-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::discard();
        let texture = dir.join("texture/ui_icon_item684.dds");
        let mesh = dir.join("mesh/ui_icon_item684.msb");
        write_icon_files(&texture, b"dds", &mesh, b"msb").unwrap();
        assert!(
            !texture.is_file() && !mesh.is_file(),
            "nothing reaches the mod before Save"
        );
        assert!(crate::staged::is_pending(&texture));
        assert_eq!(crate::staged::read(&texture).as_deref(), Some(&b"dds"[..]));
        // Discard takes them back: the mod never held them.
        crate::staged::discard();
        assert!(!texture.exists() && !mesh.exists());
        // Save writes both at once.
        write_icon_files(&texture, b"dds", &mesh, b"msb").unwrap();
        assert_eq!(crate::staged::pending_count(), 2);
        assert_eq!(crate::staged::flush().unwrap(), 2);
        assert_eq!(std::fs::read(&texture).unwrap(), b"dds");
        assert_eq!(std::fs::read(&mesh).unwrap(), b"msb");
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
