// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's starting buildings (chunk `0xB`): read, edit, encode.
//!
//! # The rule (RTS-01-41, `docs/spec/RTS-01.md`; src: 0x006DA6E0 [decomp])
//!
//! At map load the engine places the buildings of chunk `0xB`, complete and unpaid. The chunk
//! comes in three record versions and **the highest version present wins** (3, else 2, else 1,
//! else nothing). The record count is the payload length divided by the record size.
//!
//! | version | size | fields |
//! |---|---|---|
//! | 1 | 9 B | `x u16, y u16, angle u16, owner u16, type u8` |
//! | 2 | 10 B | version 1 + `level u8` |
//! | 3 | 11 B | version 2 + `race u8` |
//!
//! * `owner` 0 is neutral (every corpus record).
//! * `level` is the add's level argument — the building's life maximum is scaled by it; version 1
//!   records place at level 1.
//! * `race` — version 3 carries it; for versions 1 and 2 the engine takes it from the building
//!   type's registry row, which the editor does not read. A record upgraded to version 3 here
//!   therefore starts with race 0 ("take it from the type") that the author sets explicitly.
//!   **The race byte's value set is not read from the registry**; this module only stores it.
//! * A type whose registry row fails a byte test is refused by the engine at load; the editor
//!   does not know the registry, so it cannot warn about that (the building-type list in the
//!   game data decides it).
//!
//! The corpus carries versions 2 and 3 only (`sf-map` reads a non-3 chunk at 10 B).
//!
//! # Writing back
//!
//! [`StartBuildingList::encode_payload`] produces the chunk's payload bytes and
//! [`StartBuildingList::version`] its chunk version. `sf_map::ChunkEdit` stores them:
//! [`crate::terrain::map::OpenMap`] replaces the `0xB` chunk the list was read from (its version
//! may rise: a level or a race byte needs record version 2 or 3) or adds the chunk when the map
//! carried none, in the same save as the height and tile edits. `ChunkEdit::Replace` keeps the
//! chunk's stored-compressed flag, so a corpus chunk stays the zlib stream it was.

// The list's text form (`lines`) and the test constructor (`at`) are kept for the tests and a
// future export; the panel draws its own rows.

use sf_assets::MsbDocument;
use sf_game::footprint::FootprintCatalog;
use sf_map::MapDocument;
use sf_render::math::Vec3;
use sf_render::objects::ObjectLibrary;
use sf_render::scene::{Material, Mesh, Scene, SubMeshRange, Vertex};
use sf_render::std_camera::to_render;
use sf_render::Art;
use std::path::Path;

/// The chunk's base id.
pub const CHUNK_ID: u16 = 0xB;
/// The record version that carries only the position fields.
pub const VERSION_MIN: u16 = 1;
/// The newest record version.
pub const VERSION_MAX: u16 = 3;

/// Record size for a version (9, 10, 11 bytes), `None` for an unknown version.
pub fn record_size(version: u16) -> Option<usize> {
    match version {
        1 => Some(9),
        2 => Some(10),
        3 => Some(11),
        _ => None,
    }
}

/// What reading or editing the list can refuse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartBuildingError {
    /// The chunk version is not 1, 2 or 3.
    UnknownVersion(u16),
    /// The record index is past the end of the list.
    NoSuchRecord(usize),
    /// The cell is outside the map.
    OutsideMap { x: u16, y: u16, side: u16 },
}

impl std::fmt::Display for StartBuildingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartBuildingError::UnknownVersion(v) => {
                write!(
                    f,
                    "the starting-buildings block has version {v}, not 1, 2 or 3"
                )
            }
            StartBuildingError::NoSuchRecord(i) => write!(f, "there is no starting building {i}"),
            StartBuildingError::OutsideMap { x, y, side } => {
                write!(f, "cell ({x}, {y}) is outside the {side}-cell map")
            }
        }
    }
}

impl std::error::Error for StartBuildingError {}

/// One starting building.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartBuilding {
    pub x: u16,
    pub y: u16,
    /// The placement angle, as stored (the unit is the engine's whole degrees, MAP-01-07).
    pub angle: u16,
    /// The owner; 0 is neutral.
    pub owner: u16,
    /// The building type id (a row of the game data's building table).
    pub building_type: u8,
    /// The level argument of the building add (1 when the record has no level byte).
    pub level: u8,
    /// The race byte (0 when the record has none).
    pub race: u8,
}

impl StartBuilding {
    /// A neutral level-1 building at a cell, angle 0, race 0.
    #[allow(dead_code)]
    pub fn at(x: u16, y: u16, building_type: u8) -> StartBuilding {
        StartBuilding {
            x,
            y,
            angle: 0,
            owner: 0,
            building_type,
            level: 1,
            race: 0,
        }
    }
}

/// The starting-buildings list of one map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartBuildingList {
    version: u16,
    records: Vec<StartBuilding>,
    /// Bytes after the last whole record, kept so an untouched list encodes to the source.
    tail: Vec<u8>,
}

impl Default for StartBuildingList {
    /// An empty list at the newest version.
    fn default() -> Self {
        StartBuildingList {
            version: VERSION_MAX,
            records: Vec::new(),
            tail: Vec::new(),
        }
    }
}

fn le_u16(p: &[u8], at: usize) -> Option<u16> {
    let b = p.get(at..at + 2)?;
    Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
}

impl StartBuildingList {
    /// Read a payload at a record version.
    pub fn from_payload(
        version: u16,
        payload: &[u8],
    ) -> Result<StartBuildingList, StartBuildingError> {
        let size = record_size(version).ok_or(StartBuildingError::UnknownVersion(version))?;
        let count = payload.len() / size;
        let mut records = Vec::with_capacity(count);
        for i in 0..count {
            let at = i * size;
            let (Some(x), Some(y), Some(angle), Some(owner)) = (
                le_u16(payload, at),
                le_u16(payload, at + 2),
                le_u16(payload, at + 4),
                le_u16(payload, at + 6),
            ) else {
                break;
            };
            let byte = |off: usize| payload.get(at + off).copied();
            records.push(StartBuilding {
                x,
                y,
                angle,
                owner,
                building_type: byte(8).unwrap_or(0),
                level: if version >= 2 {
                    byte(9).unwrap_or(1)
                } else {
                    1
                },
                race: if version >= 3 {
                    byte(10).unwrap_or(0)
                } else {
                    0
                },
            });
        }
        Ok(StartBuildingList {
            version,
            records,
            tail: payload.get(count * size..).unwrap_or(&[]).to_vec(),
        })
    }

    /// Read the map's list: the chunk `0xB` of the highest version present (3, else 2, else 1).
    /// `None` when the map has no readable chunk 0xB (the engine then places nothing).
    pub fn from_document(doc: &MapDocument) -> Option<StartBuildingList> {
        let chunk = doc
            .chunks_with(CHUNK_ID)
            .into_iter()
            .filter(|c| (VERSION_MIN..=VERSION_MAX).contains(&c.version))
            .max_by_key(|c| c.version)?;
        StartBuildingList::from_payload(chunk.version, &chunk.payload).ok()
    }

    /// The chunk version the list encodes as.
    pub fn version(&self) -> u16 {
        self.version
    }

    /// The records, in file order.
    pub fn records(&self) -> &[StartBuilding] {
        &self.records
    }

    /// How many buildings the list places.
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether the list places nothing.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Encode the chunk payload at [`StartBuildingList::version`].
    pub fn encode_payload(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.records.len() * 11 + self.tail.len());
        for r in &self.records {
            out.extend_from_slice(&r.x.to_le_bytes());
            out.extend_from_slice(&r.y.to_le_bytes());
            out.extend_from_slice(&r.angle.to_le_bytes());
            out.extend_from_slice(&r.owner.to_le_bytes());
            out.push(r.building_type);
            if self.version >= 2 {
                out.push(r.level);
            }
            if self.version >= 3 {
                out.push(r.race);
            }
        }
        out.extend_from_slice(&self.tail);
        out
    }

    /// Raise the record version (the list keeps its records; the new fields take the defaults
    /// level 1 and race 0). Lowering is refused: it would drop fields the author set.
    pub fn upgrade_to(&mut self, version: u16) -> Result<(), StartBuildingError> {
        if record_size(version).is_none() {
            return Err(StartBuildingError::UnknownVersion(version));
        }
        if version > self.version {
            self.version = version;
        }
        Ok(())
    }

    fn check_cell(x: u16, y: u16, side: u16) -> Result<(), StartBuildingError> {
        if x >= side || y >= side {
            return Err(StartBuildingError::OutsideMap { x, y, side });
        }
        Ok(())
    }

    fn record_mut(&mut self, index: usize) -> Result<&mut StartBuilding, StartBuildingError> {
        self.records
            .get_mut(index)
            .ok_or(StartBuildingError::NoSuchRecord(index))
    }

    /// Add a building; returns its index. The cell must be inside the `side`-cell map. A level
    /// other than 1 raises the list to version 2, a race other than 0 to version 3, so the
    /// field is stored.
    pub fn add(&mut self, building: StartBuilding, side: u16) -> Result<usize, StartBuildingError> {
        Self::check_cell(building.x, building.y, side)?;
        if building.race != 0 {
            self.upgrade_to(3)?;
        } else if building.level != 1 {
            self.upgrade_to(2)?;
        }
        self.records.push(building);
        Ok(self.records.len() - 1)
    }

    /// Move a building to another cell.
    pub fn move_to(
        &mut self,
        index: usize,
        x: u16,
        y: u16,
        side: u16,
    ) -> Result<(), StartBuildingError> {
        Self::check_cell(x, y, side)?;
        let r = self.record_mut(index)?;
        r.x = x;
        r.y = y;
        Ok(())
    }

    /// Delete a building, returning it.
    pub fn remove(&mut self, index: usize) -> Result<StartBuilding, StartBuildingError> {
        if index >= self.records.len() {
            return Err(StartBuildingError::NoSuchRecord(index));
        }
        Ok(self.records.remove(index))
    }

    /// Change the owner (0 is neutral).
    pub fn set_owner(&mut self, index: usize, owner: u16) -> Result<(), StartBuildingError> {
        self.record_mut(index)?.owner = owner;
        Ok(())
    }

    /// Change the building type.
    ///
    /// The editor's path to a type is the Buildings palette (an icon places a record of that
    /// type); the setter stays because the record's type word is a map field the round-trip tests
    /// pin, and a record can be retyped without moving it.
    #[allow(dead_code)]
    pub fn set_type(&mut self, index: usize, building_type: u8) -> Result<(), StartBuildingError> {
        self.record_mut(index)?.building_type = building_type;
        Ok(())
    }

    /// Change the angle.
    pub fn set_angle(&mut self, index: usize, angle: u16) -> Result<(), StartBuildingError> {
        self.record_mut(index)?.angle = angle;
        Ok(())
    }

    /// Change the level; a version-1 list is raised to version 2 so the byte is stored.
    pub fn set_level(&mut self, index: usize, level: u8) -> Result<(), StartBuildingError> {
        self.record_mut(index)?.level = level;
        self.upgrade_to(2)
    }

    /// Change the race; the list is raised to version 3 so the byte is stored. The panel edits
    /// owner, type, level and angle only, so this is the API a scripted run uses.
    #[allow(dead_code)]
    pub fn set_race(&mut self, index: usize, race: u8) -> Result<(), StartBuildingError> {
        self.record_mut(index)?.race = race;
        self.upgrade_to(3)
    }

    /// One text line per building (the tests read this; the panel draws its own rows).
    #[allow(dead_code)]
    pub fn lines(&self) -> Vec<String> {
        self.records
            .iter()
            .enumerate()
            .map(|(i, r)| {
                format!(
                    "{i:>3}  ({}, {})  type {}  owner {}  level {}  race {}  angle {}",
                    r.x, r.y, r.building_type, r.owner, r.level, r.race, r.angle
                )
            })
            .collect()
    }
}

/// The install's building art: the mesh names of `script/sql_building.lua` (a building's mesh is
/// not a GameData column) and the 2029/2030 shapes that place the mesh on its footprint.
///
/// Opening it reads `data/GameData.cff` and the install's paks, so the viewport keeps one per
/// install (`scene::building_art`): a brush stroke rebuilds the scene.
pub struct BuildingArt {
    art: Art,
    library: ObjectLibrary,
    shapes: FootprintCatalog,
}

impl BuildingArt {
    /// Open an install's building art (`<install>/data/GameData.cff`): `None` when the database or
    /// the art is missing (a corpus folder without `data/`, which then draws the columns).
    pub fn open(install: &Path) -> Option<BuildingArt> {
        let cff = crate::install::data_dir(install).join("GameData.cff");
        let db = sf_data::Database::load(&cff).ok()?;
        let art = crate::install::open_art(install, &db).ok()?;
        let library = ObjectLibrary::load(&art);
        let shapes = FootprintCatalog::from_database(&db);
        Some(BuildingArt {
            art,
            library,
            shapes,
        })
    }

    /// The body stems of a building type: its `sql_building.lua` row without the ground decal and
    /// the construction scaffold - the building as it stands
    /// (`ObjectLibrary::building_portrait_stems`). Empty when the library has no row of the type.
    pub fn stems(&self, kind: u8) -> Vec<String> {
        self.library.building_portrait_stems(kind)
    }

    /// Where the model's own origin lies from the record's cell, in cells: the anchor is the
    /// footprint's rotation centre, so the mesh stands at `turn(-CenterOfRotation)` of it
    /// (`BuildingShape::mesh_offset`, RTS-01-18). `None` when the database has no shape for the
    /// type; the model then stands on the cell itself.
    pub fn mesh_offset(&self, kind: u8, angle: u16) -> Option<(f32, f32)> {
        self.shapes
            .buildings
            .get(&kind)
            .filter(|shape| shape.valid)
            .map(|shape| shape.mesh_offset(angle))
    }

    /// The radius of a type's footprint in cells: the farthest outline point from the rotation
    /// centre. `None` without an outline. (The viewport draws the outline itself now,
    /// [`BuildingArt::outline`]; this stays for the corpus test that measures the shapes and for a
    /// caller that wants one number.)
    #[allow(dead_code)]
    pub fn footprint_radius(&self, kind: u8) -> Option<f32> {
        let shape = self.shapes.buildings.get(&kind)?;
        let mut radius = 0.0f32;
        for points in &shape.outlines {
            for &(x, y) in points {
                let dx = (x - shape.origin.0) as f32 / 65536.0;
                let dy = (y - shape.origin.1) as f32 / 65536.0;
                radius = radius.max((dx * dx + dy * dy).sqrt());
            }
        }
        (radius > 0.0).then_some(radius)
    }

    /// The type's footprint outline in cells **relative to the placed anchor**, turned by `angle`:
    /// chunk 2030's points minus the 2029 rotation centre, rotated (`BuildingShape::mask`'s rule,
    /// RTS-01-18). One ring per outline; empty when the database has no shape for the type.
    ///
    /// The rotation uses full-precision `sin_cos`; the engine's own `rotate` (0x006B8250) goes
    /// through the 1000-step table, so a point can differ by under 1/1000 cell — invisible on the
    /// ground and not worth a truncated table here.
    pub fn outline(&self, kind: u8, angle: u16) -> Vec<Vec<(f32, f32)>> {
        let Some(shape) = self.shapes.buildings.get(&kind) else {
            return Vec::new();
        };
        let (sin, cos) = f32::from(angle).to_radians().sin_cos();
        let mut out = Vec::new();
        for points in &shape.outlines {
            if points.len() < 3 {
                continue;
            }
            let mut ring = Vec::with_capacity(points.len());
            for &(px, py) in points {
                let dx = (px - shape.origin.0) as f32 / 65536.0;
                let dy = (py - shape.origin.1) as f32 / 65536.0;
                ring.push((cos * dx - sin * dy, sin * dx + cos * dy));
            }
            out.push(ring);
        }
        out
    }

    /// Append one building type's model to the scene's lists as a single mesh in renderer space,
    /// and return its index. The rule is the one `sf_render::objects` draws a placed building's
    /// body with: every stem's `.msb` (the skinning folder first), one material and texture per
    /// submesh, a texture shared by name. `None` when no stem's mesh reads.
    pub fn add_model(&self, scene: &mut Scene, kind: u8) -> Option<usize> {
        let mut mesh = Mesh {
            name: format!("start building type {kind}"),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        let mut texture_of: std::collections::BTreeMap<String, usize> = Default::default();
        for stem in self.stems(kind) {
            if stem.is_empty() || stem.starts_with('<') {
                continue;
            }
            let path = if self.art.exists(&format!("skinning/b20/{stem}.msb")) {
                format!("skinning/b20/{stem}.msb")
            } else {
                format!("mesh/{stem}.msb")
            };
            let Some(bytes) = self.art.read(&path) else {
                continue;
            };
            let Ok(doc) = MsbDocument::parse(&bytes) else {
                continue;
            };
            let (part, _gap) = Mesh::from_msb(&doc, stem.clone(), None);
            if part.indices.is_empty() {
                continue;
            }
            let base_vertex = u32::try_from(mesh.vertices.len()).unwrap_or(u32::MAX);
            let base_index = mesh.indices.len();
            mesh.vertices
                .extend(part.vertices.iter().map(|vertex| Vertex {
                    position: to_render(Vec3::from_array(vertex.position)).to_array(),
                    normal: to_render(Vec3::from_array(vertex.normal)).to_array(),
                    uv: vertex.uv,
                }));
            mesh.indices
                .extend(part.indices.iter().map(|index| index + base_vertex));
            for (index, submesh) in part.submeshes.iter().enumerate() {
                let block = doc.submeshes.get(index);
                let texture_name = block.and_then(|block| block.material_texture_name());
                let texture = texture_name.as_deref().and_then(|name| {
                    if let Some(found) = texture_of.get(name) {
                        return Some(*found);
                    }
                    let data = self.art.texture(name)?;
                    scene.textures.push(data);
                    texture_of.insert(name.to_string(), scene.textures.len() - 1);
                    Some(scene.textures.len() - 1)
                });
                let raw = block.map_or(&[][..], |block| &block.material_raw[..]);
                let mut material = Material::from_block(
                    block.and_then(|block| block.material_name()),
                    texture,
                    raw,
                );
                material.promote_translucent_sheet(texture.and_then(|t| scene.textures.get(t)));
                material.classify(0, Some(stem.as_str()), texture_name.as_deref());
                scene.materials.push(material);
                mesh.submeshes.push(SubMeshRange {
                    first_index: submesh.first_index + base_index,
                    index_count: submesh.index_count,
                    material: scene.materials.len() - 1,
                });
            }
        }
        if mesh.indices.is_empty() {
            return None;
        }
        scene.meshes.push(mesh.into());
        Some(scene.meshes.len() - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn v3_payload() -> Vec<u8> {
        let mut p = Vec::new();
        // (10, 20), angle 90, owner 1, type 5, level 2, race 3
        for w in [10u16, 20, 90, 1] {
            p.extend_from_slice(&w.to_le_bytes());
        }
        p.extend_from_slice(&[5, 2, 3]);
        // (30, 40), angle 0, owner 0, type 7, level 1, race 4
        for w in [30u16, 40, 0, 0] {
            p.extend_from_slice(&w.to_le_bytes());
        }
        p.extend_from_slice(&[7, 1, 4]);
        p
    }

    #[test]
    fn record_sizes_follow_the_version() {
        assert_eq!(record_size(1), Some(9));
        assert_eq!(record_size(2), Some(10));
        assert_eq!(record_size(3), Some(11));
        assert_eq!(record_size(0), None);
        assert_eq!(record_size(4), None);
    }

    #[test]
    fn a_v3_payload_reads_and_encodes_byte_for_byte() {
        let payload = v3_payload();
        let list = StartBuildingList::from_payload(3, &payload).expect("reads");
        assert_eq!(list.len(), 2);
        let first = list.records()[0];
        assert_eq!(
            (first.x, first.y, first.angle, first.owner),
            (10, 20, 90, 1)
        );
        assert_eq!((first.building_type, first.level, first.race), (5, 2, 3));
        assert_eq!(list.encode_payload(), payload);
    }

    #[test]
    fn older_versions_default_the_missing_fields_and_round_trip() {
        // v1: 9 B records, no level, no race.
        let mut p = Vec::new();
        for w in [1u16, 2, 3, 4] {
            p.extend_from_slice(&w.to_le_bytes());
        }
        p.push(9);
        let v1 = StartBuildingList::from_payload(1, &p).expect("reads");
        assert_eq!(v1.records()[0].level, 1);
        assert_eq!(v1.records()[0].race, 0);
        assert_eq!(v1.encode_payload(), p);
        // v2 adds a level.
        let mut p2 = p.clone();
        p2.push(6);
        let v2 = StartBuildingList::from_payload(2, &p2).expect("reads");
        assert_eq!(v2.records()[0].level, 6);
        assert_eq!(v2.encode_payload(), p2);
    }

    #[test]
    fn a_trailing_partial_record_is_kept() {
        let mut payload = v3_payload();
        payload.extend_from_slice(&[1, 2, 3]);
        let list = StartBuildingList::from_payload(3, &payload).expect("reads");
        assert_eq!(list.len(), 2);
        assert_eq!(list.encode_payload(), payload);
    }

    #[test]
    fn an_unknown_version_is_an_error() {
        assert_eq!(
            StartBuildingList::from_payload(9, &[]),
            Err(StartBuildingError::UnknownVersion(9))
        );
    }

    #[test]
    fn editing_adds_moves_deletes_and_changes_fields() {
        let mut list = StartBuildingList::from_payload(3, &v3_payload()).expect("reads");
        let i = list.add(StartBuilding::at(50, 60, 8), 128).expect("adds");
        assert_eq!(i, 2);
        assert_eq!(
            list.add(StartBuilding::at(200, 0, 8), 128),
            Err(StartBuildingError::OutsideMap {
                x: 200,
                y: 0,
                side: 128
            })
        );
        list.move_to(0, 11, 21, 128).expect("moves");
        list.set_owner(0, 2).expect("owner");
        list.set_type(0, 6).expect("type");
        list.set_level(0, 3).expect("level");
        list.set_race(0, 1).expect("race");
        list.set_angle(0, 180).expect("angle");
        let r = list.records()[0];
        assert_eq!(
            (r.x, r.y, r.owner, r.building_type, r.level, r.race, r.angle),
            (11, 21, 2, 6, 3, 1, 180)
        );
        assert_eq!(list.remove(1).expect("removes").x, 30);
        assert_eq!(list.len(), 2);
        assert_eq!(list.remove(9), Err(StartBuildingError::NoSuchRecord(9)));
        // The edited list re-reads as itself.
        let again = StartBuildingList::from_payload(list.version(), &list.encode_payload())
            .expect("re-reads");
        assert_eq!(again, list);
    }

    #[test]
    fn setting_level_or_race_on_an_old_list_raises_its_version() {
        let mut list = StartBuildingList::default();
        list.upgrade_to(3).expect("known");
        let mut old = StartBuildingList::from_payload(1, &[0; 9]).expect("reads");
        old.set_level(0, 4).expect("level");
        assert_eq!(old.version(), 2);
        old.set_race(0, 2).expect("race");
        assert_eq!(old.version(), 3);
        assert_eq!(old.upgrade_to(1), Ok(()), "lowering is a no-op");
        assert_eq!(old.version(), 3);
        assert_eq!(
            old.upgrade_to(7),
            Err(StartBuildingError::UnknownVersion(7))
        );
    }

    /// One building of every player race resolves to a model the viewport can draw (M-E5 item 3):
    /// the type's `sql_building.lua` stems exist, the mesh loads, and the footprint places it.
    /// Corpus-skipped; the line per race is what the capture should show.
    #[test]
    fn corpus_each_player_races_building_resolves_to_a_model() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL absent");
            return;
        };
        let install = Path::new(&install);
        let Some(art) = BuildingArt::open(install) else {
            eprintln!("skipped: no GameData.cff / art under the install");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            eprintln!("skipped: no GameData.cff");
            return;
        };
        let table = db.table(2029).expect("the buildings table");
        for race in 1..=6u8 {
            let Some(kind) = table
                .iter()
                .find(|record| record.u8("RaceID") == Some(race))
                .and_then(|record| record.u8("BuildingID"))
            else {
                panic!("no building row of race {race}");
            };
            let stems = art.stems(kind);
            assert!(
                !stems.is_empty(),
                "race {race}: type {kind} has no sql_building row"
            );
            let mut scene = sf_render::scene::Scene::empty();
            let Some(mesh) = art.add_model(&mut scene, kind) else {
                panic!("race {race}: type {kind} ({stems:?}) has no readable mesh");
            };
            let vertices = scene.meshes[mesh].vertex_count();
            assert!(vertices > 0);
            let offset = art.mesh_offset(kind, 0);
            assert!(offset.is_some(), "type {kind} has no 2029/2030 shape");
            let radius = art.footprint_radius(kind).unwrap_or(0.0);
            assert!(radius > 0.0, "type {kind} has no outline");
            // The owner's mark is the 2030 outline itself, not a circle: at least one ring of
            // three points or more, whose points do not all sit at one distance from the anchor.
            let rings = art.outline(kind, 0);
            assert!(!rings.is_empty(), "type {kind} has no outline ring");
            assert!(rings.iter().all(|ring| ring.len() >= 3));
            let mut distances: Vec<f32> = Vec::new();
            for ring in &rings {
                for (x, y) in ring {
                    distances.push((x * x + y * y).sqrt());
                }
            }
            let (lo, hi) = distances
                .iter()
                .fold((f32::MAX, 0.0f32), |(lo, hi), d| (lo.min(*d), hi.max(*d)));
            if rings.iter().any(|ring| ring.len() > 8) {
                assert!(
                    hi - lo > 0.05,
                    "type {kind}: the outline's points all sit at one radius ({lo}..{hi}): a circle"
                );
            }
            // Turning by 180° negates every point.
            let turned = art.outline(kind, 180);
            assert_eq!(turned.len(), rings.len());
            for (a, b) in rings.iter().zip(&turned) {
                for ((ax, ay), (bx, by)) in a.iter().zip(b) {
                    assert!((ax + bx).abs() < 1e-2 && (ay + by).abs() < 1e-2);
                }
            }
            println!(
                "race {race}: type {kind}, {} stem{}, {vertices} vertices, {} material{}, \
                 offset {:?}, radius {radius:.2} cells, {} outline ring{}, radii {lo:.2}..{hi:.2}",
                stems.len(),
                crate::ui::widgets::plural_suffix(stems.len()),
                scene.materials.len(),
                crate::ui::widgets::plural_suffix(scene.materials.len()),
                offset,
                rings.len(),
                crate::ui::widgets::plural_suffix(rings.len())
            );
        }
    }

    /// The band the viewport draws for a building is its 2030 outline on the ground: with one
    /// record in an empty map, every band vertex lies within the outline's own cell bounds around
    /// the anchor (turned by the record's angle), at the ground height, not somewhere else.
    #[test]
    fn corpus_a_buildings_band_follows_its_outline() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL absent");
            return;
        };
        let art = BuildingArt::open(Path::new(&install));
        let Some(art) = art else {
            eprintln!("skipped: no building art under the install");
            return;
        };
        // A hut-sized type with a real outline (the woodcutter's hut's row is type 4).
        let kind = 4u8;
        let rings = art.outline(kind, 0);
        if rings.is_empty() {
            eprintln!("skipped: type {kind} has no 2030 outline");
            return;
        }
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for ring in &rings {
            for (x, y) in ring {
                lo = (lo.0.min(*x), lo.1.min(*y));
                hi = (hi.0.max(*x), hi.1.max(*y));
            }
        }
        let side = 32u16;
        let heights = vec![300u16; usize::from(side) * usize::from(side)];
        let anchor = (10u16, 10u16);
        let record = StartBuilding {
            x: anchor.0,
            y: anchor.1,
            angle: 0,
            owner: 1,
            building_type: kind,
            level: 1,
            race: 0,
        };
        let mut scene = sf_render::scene::Scene::empty();
        crate::terrain::scene::add_start_buildings(
            &mut scene,
            &heights,
            side,
            std::slice::from_ref(&record),
            Some(0),
            Some(Path::new(&install)),
        );
        let node = scene
            .nodes
            .iter()
            .find(|node| node.label == "start building outlines")
            .expect("the outline node");
        let mesh = scene.meshes.get(node.mesh).expect("its mesh");
        assert!(!mesh.vertices.is_empty());
        let ground = 300.0 * sf_render::std_camera::HEIGHT_UNIT;
        let margin = 1.0; // the band's own half width, in cells
        for vertex in &mesh.vertices {
            let x = vertex.position[0] / sf_render::std_camera::CELL_SIZE;
            let z = vertex.position[2] / sf_render::std_camera::CELL_SIZE;
            let dx = x - f32::from(anchor.0);
            let dz = z - f32::from(anchor.1);
            assert!(
                dx >= lo.0 - margin && dx <= hi.0 + margin,
                "a band vertex {dx} is outside the outline x {lo:?}..{hi:?}"
            );
            assert!(
                dz >= lo.1 - margin && dz <= hi.1 + margin,
                "a band vertex {dz} is outside the outline y {lo:?}..{hi:?}"
            );
            assert!(
                (vertex.position[1] - ground - crate::terrain::scene::OUTLINE_LIFT).abs() < 0.2,
                "the band is not on the ground: {}",
                vertex.position[1]
            );
        }
        println!(
            "type {kind}: outline {:.2}..{:.2} x {:.2}..{:.2} cells, {} band vertices",
            lo.0,
            hi.0,
            lo.1,
            hi.1,
            mesh.vertices.len()
        );
    }

    #[test]
    fn a_corpus_map_reads_and_round_trips_its_list() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = std::path::PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let doc = MapDocument::load(&path).expect("Greyfell parses");
        let Some(list) = StartBuildingList::from_document(&doc) else {
            eprintln!("Greyfell carries no chunk 0xB");
            return;
        };
        let chunk = doc
            .chunks_with(CHUNK_ID)
            .into_iter()
            .find(|c| c.version == list.version())
            .expect("the chunk the list came from");
        assert_eq!(list.encode_payload(), chunk.payload);
    }
}
