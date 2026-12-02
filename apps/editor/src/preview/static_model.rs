// SPDX-License-Identifier: GPL-3.0-or-later
//! A building's or a map object's model for the preview and the catalogue thumbnail, built by the
//! game's own drawable builder.
//!
//! The editor used to read the library row itself and assemble a simpler mesh; that showed a
//! different object from the one the game draws (round 56: the Data preview of the building "Iron
//! Armory" drew its **construction scaffold**, a wooden plank frame the game hides once the
//! building stands). The model now comes from `sf_render::objects::drawable_of`, the same function
//! the map's scene uses: its body, its ground decal draped on flat ground, a building's scaffold
//! built but not drawn, its materials and textures with the game's own class, alpha-blend and
//! tiling rules, and a chest drawn from the mesh its state clip poses.
//!
//! [`load`] takes a library the caller already holds (the catalogue loads one per install);
//! [`load_install`] loads it for a one-off caller.

use sf_render::objects::{drawable_of, DrawablePreview, ObjectLibrary, PlacedKind};
use sf_render::scene::Scene;
use sf_render::Vec3;

/// A building (chunk 2029): its meshes are the building library's entry.
pub const BUILDINGS: u16 = 2029;
/// A map object (chunk 2050): its meshes are the object library's entry.
pub const OBJECTS: u16 = 2050;

/// A static model, ready for a scene: the body, the decal draped at its feet and the materials and
/// textures the map gets.
pub struct StaticModel {
    /// The drawable in a scene of its own (body and decal nodes at the origin).
    pub scene: Scene,
    /// The body's mesh index.
    pub body: Option<usize>,
    /// The library meshes the model drew, for the panel's line.
    pub parts: Vec<String>,
    /// Whether the body is a kind with a moving part, posed at rest.
    pub animated: bool,
}

/// The placed kind of one of the editor's two tables, or `None` for any other.
pub fn kind_of(chunk: u16, id: i64) -> Option<PlacedKind> {
    match chunk {
        BUILDINGS => u8::try_from(id).ok().map(PlacedKind::Building),
        OBJECTS => u16::try_from(id).ok().map(PlacedKind::Object),
        _ => None,
    }
}

/// The static model of a building or object row, or why it has none.
pub fn load(
    art: &sf_render::Art,
    library: &ObjectLibrary,
    chunk: u16,
    id: i64,
) -> Result<StaticModel, String> {
    let Some(kind) = kind_of(chunk, id) else {
        return Err(format!("table {chunk} has no 3-D preview"));
    };
    let preview = drawable_of(art, library, kind).ok_or_else(|| match kind {
        PlacedKind::Building(building) => {
            format!("the building library names no mesh for building {building}")
        }
        PlacedKind::Object(object) => {
            format!("the object library names no mesh for object {object}")
        }
    })?;
    Ok(StaticModel::of(preview))
}

/// [`load`] with the install's libraries loaded here: for a caller that shows one model and keeps
/// no library. The tests use it; the panels keep a library in hand.
#[cfg(test)]
fn load_install(art: &sf_render::Art, chunk: u16, id: i64) -> Result<StaticModel, String> {
    let library = ObjectLibrary::load(art);
    load(art, &library, chunk, id)
}

impl StaticModel {
    fn of(preview: DrawablePreview) -> StaticModel {
        StaticModel {
            scene: preview.scene,
            body: preview.body,
            parts: preview.parts,
            animated: preview.animated,
        }
    }

    /// The body's mesh, the model the panel frames.
    pub fn mesh(&self) -> Option<&sf_render::scene::Mesh> {
        self.body
            .and_then(|m| self.scene.meshes.get(m))
            .map(std::sync::Arc::as_ref)
    }
}

/// The model's height, for the camera's framing: the body's own extent (the decal lying flat adds
/// nothing, and a scaffold is not drawn).
pub fn height(model: &StaticModel) -> f32 {
    model
        .mesh()
        .and_then(|mesh| mesh.bounds())
        .map(|(low, high)| (high.y - low.y).max(0.1))
        .unwrap_or(0.5)
}

/// The model's centre: the body box's middle, so an orbit turns about the model.
pub fn centre(model: &StaticModel) -> Vec3 {
    match model.mesh().and_then(|mesh| mesh.bounds()) {
        Some((low, high)) => Vec3::new(
            (low.x + high.x) * 0.5,
            (low.y + high.y) * 0.5,
            (low.z + high.z) * 0.5,
        ),
        None => Vec3::new(0.0, 0.5, 0.0),
    }
}

/// How far the model reaches from its centre: the footprint's half diagonal (the widest it can
/// look from any orbit yaw) and half its height. A building is wider than it is tall, so its
/// camera needs both numbers.
pub fn extent(model: &StaticModel) -> (f32, f32) {
    match model.mesh().and_then(|mesh| mesh.bounds()) {
        Some((low, high)) => {
            let (half_x, half_z) = ((high.x - low.x) * 0.5, (high.z - low.z) * 0.5);
            (
                (half_x * half_x + half_z * half_z).sqrt().max(0.05),
                ((high.y - low.y) * 0.5).max(0.05),
            )
        }
        None => (0.5, 0.5),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The two tables the preview answers map onto the two placed kinds; any other table has no
    /// model.
    #[test]
    fn the_two_tables_map_to_the_two_placed_kinds() {
        assert_eq!(kind_of(BUILDINGS, 30), Some(PlacedKind::Building(30)));
        assert_eq!(kind_of(OBJECTS, 0x303), Some(PlacedKind::Object(0x303)));
        assert_eq!(kind_of(2003, 1), None);
        assert_eq!(kind_of(BUILDINGS, -1), None);
        assert_eq!(kind_of(OBJECTS, 70000), None);
    }

    /// The corpus: a building and an object of the install each build a body, and the building's
    /// scaffold is built but not drawn (round 56: the "Iron Armory"'s wooden frame used to be the
    /// whole picture).
    #[test]
    fn corpus_a_building_and_an_object_load_their_model() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(doc) = crate::dbedit::model::TableDoc::load_install(std::path::Path::new(&install))
        else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = sf_render::Art::open(std::path::Path::new(&install), doc.baseline()) else {
            println!("skip: the install's paks do not open");
            return;
        };
        let library = ObjectLibrary::load(&art);
        let building = doc.keys(BUILDINGS).into_iter().find(|id| {
            kind_of(BUILDINGS, *id).is_some() && load(&art, &library, BUILDINGS, *id).is_ok()
        });
        let Some(building) = building else {
            println!("skip: no building row with a library entry");
            return;
        };
        let model = load(&art, &library, BUILDINGS, building).unwrap();
        assert!(model.mesh().is_some_and(|m| !m.vertices.is_empty()));
        assert!(!model.parts.is_empty());
        assert!(height(&model) > 0.0);
        // The scaffold is built (so a rising building can show it) but is not a node.
        assert_eq!(
            model.scene.nodes.len(),
            if model.scene.meshes.len() > 1 { 2 } else { 1 },
            "building {building}: body and decal nodes only"
        );
        let object = doc.keys(OBJECTS).into_iter().find(|id| {
            kind_of(OBJECTS, *id).is_some() && load(&art, &library, OBJECTS, *id).is_ok()
        });
        let Some(object) = object else {
            println!("skip: no object row with a library entry");
            return;
        };
        // A caller that keeps no library loads it itself.
        let model = load_install(&art, OBJECTS, object).unwrap();
        assert!(model.mesh().is_some_and(|m| !m.vertices.is_empty()));
    }
}
