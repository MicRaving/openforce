// SPDX-License-Identifier: GPL-3.0-or-later
//! Model import: a glTF 2.0 binary mesh (`.glb`) into the game's own mesh format
//! (`docs/spec/ASSETS-05-IMPORT.md`).
//!
//! # What the mod receives
//!
//! The game draws a figure part from `skinning/b20/<stem>.msb` and a rigid piece from
//! `mesh/<stem>.msb` (`sf-render`'s `art.rs`); a skinned mesh's local bone indices are mapped to
//! the rig by the `.bsi` sidecar beside it, and its rig is `animation/<stem>.bor`
//! (ASSETS-05-1). So a skinned import writes
//!
//! * `skinning/b20/<stem>.msb` — the converted mesh,
//! * `skinning/b20/<stem>.bsi` — its local bone palette (the record's sidecar),
//!
//! and a static one writes `mesh/<stem>.msb` with no sidecar. The **skeleton is not written**: the
//! mod keeps the game's own rig, which is what makes the game's own clips play on the imported
//! mesh (ASSETS-05-5). The rig's bone names must match the glTF's joint names; the mismatches are
//! reported by name and a weighted joint the rig does not name refuses the import.
//!
//! # Naming
//!
//! The stem is the source file's stem (`super::target_stem`). Naming it after the mesh it
//! replaces — a body mesh such as `figure_hero_human_male_body` — makes the mod shadow the
//! shipped file in the mounted loose tree (`docs/MODS.md` §3a.1), so no data row has to change.
//!
//! # Textures
//!
//! A material block names its texture by stem, and the renderer reads a mod's texture from
//! `texture/<stem>.{dds,tga}` (ASSETS-05-1). The images the materials name are therefore written
//! beside the mesh as `texture/<stem>.dds` ([`super::modeltex`], the DDS writer in `sf-image`),
//! so an imported model draws its own picture with no data row to change. An image this build
//! cannot decode (a JPEG, a `.gltf`'s external buffer) is a warning naming the stem: the name
//! then resolves to a shipped texture of that stem, or not at all.

use std::path::{Path, PathBuf};

use sf_assets::modelimport;

use super::{target_stem, Error, Kind, Prepared};

/// The folder (inside the mod) a skinned figure mesh goes to.
pub const SKINNED_DIR: &str = "skinning/b20";
/// The folder (inside the mod) a static mesh goes to.
pub const MESH_DIR: &str = "mesh";
/// The folder (inside the mod, and in the install) the skeletons live in.
pub const ANIMATION_DIR: &str = "animation";
/// The folder (inside the mod) a model's texture must be in, in the two formats the renderer
/// reads for a mesh's texture.
pub const TEXTURE_DIR: &str = "texture";

/// What a queued model file is, for the queue's preview line.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelInfo {
    /// Whether the file carries skin data.
    pub skinned: bool,
    pub submeshes: usize,
    pub vertices: usize,
    pub triangles: usize,
    /// The joint names the skins carry, in first-use order.
    pub joints: Vec<String>,
    /// The texture stems the materials name.
    pub textures: Vec<String>,
}

impl ModelInfo {
    /// One line for the import queue.
    pub fn line(&self) -> String {
        let skin = if self.skinned {
            format!(", {} joints", self.joints.len())
        } else {
            ", static".to_string()
        };
        let texture = match self.textures.as_slice() {
            [] => ", no texture".to_string(),
            [one] => format!(", texture '{one}'"),
            many => format!(", textures {}", many.join(", ")),
        };
        format!(
            "glTF 2.0 mesh, {} submeshes, {} vertices, {} triangles{skin}{texture}",
            self.submeshes, self.vertices, self.triangles
        )
    }
}

/// Read a source file to say what it is, without converting it.
pub fn probe(bytes: &[u8]) -> Result<ModelInfo, Error> {
    let model = modelimport::read_model(bytes).map_err(conversion)?;
    let mut textures: Vec<String> = Vec::new();
    for sm in &model.submeshes {
        if let Some(texture) = &sm.texture {
            if !textures.contains(texture) {
                textures.push(texture.clone());
            }
        }
    }
    Ok(ModelInfo {
        skinned: model.is_skinned(),
        submeshes: model.submeshes.len(),
        vertices: model.vertex_count(),
        triangles: model.triangle_count(),
        joints: model.joint_names(),
        textures,
    })
}

/// The skeleton's bone names for the model named `stem`: the mod's own `animation/<stem>.bor`
/// first, then the install's. `None` when neither has one (the import then warns).
pub fn skeleton_bones(mod_dir: &Path, stem: &str) -> Option<(PathBuf, Vec<String>)> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let mut candidates: Vec<PathBuf> =
        vec![mod_dir.join(ANIMATION_DIR).join(format!("{stem}.bor"))];
    if let Some(install) = install {
        candidates.push(install.join(ANIMATION_DIR).join(format!("{stem}.bor")));
    }
    for path in candidates {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        match modelimport::skeleton_bone_names(&bytes) {
            Ok(names) => return Some((path, names)),
            Err(_) => continue,
        }
    }
    None
}

/// Convert one glTF source into the mesh file(s) a mod carries.
///
/// `skeleton` is the rig's bone names when one was found ([`skeleton_bones`]); without one the
/// joint order is written as the bone ids and the result says so in its warnings. `source_dir`
/// is the folder the `.glb` was read from, for images stored as files beside it.
pub fn prepare(
    name: &str,
    bytes: &[u8],
    skeleton: Option<&(PathBuf, Vec<String>)>,
    source_dir: Option<&Path>,
) -> Result<Prepared, Error> {
    let stem = target_stem(name)?;
    let model = modelimport::read_model(bytes).map_err(conversion)?;
    let bones = skeleton.map(|(_, names)| names.clone());
    let written = modelimport::to_msb(&model, bones.as_deref()).map_err(conversion)?;
    let (target, sidecar) = if written.bsi.is_some() {
        (
            format!("{SKINNED_DIR}/{stem}.msb"),
            Some(format!("{SKINNED_DIR}/{stem}.bsi")),
        )
    } else {
        (format!("{MESH_DIR}/{stem}.msb"), None)
    };
    let mut warnings = written.warnings.clone();
    let bound = match skeleton {
        Some((path, names)) => format!(
            "bound to {} ({} bones, {} used)",
            path.display(),
            names.len(),
            written.bones.len()
        ),
        None if model.is_skinned() => "not bound: no skeleton of that name".to_string(),
        None => "static".to_string(),
    };
    // The images the materials name, written as the DDS the game reads for a mesh's texture.
    let (images, image_warnings) = super::modeltex::resolve(bytes, source_dir);
    warnings.extend(image_warnings);
    let mut textures: Vec<(String, Vec<u8>)> = Vec::new();
    for image in &images {
        match super::modeltex::dds_of(image) {
            Ok(file) => textures.push(file),
            Err(error) => warnings.push(error.to_string()),
        }
    }
    // A material whose picture was not written falls back to a shipped texture of that stem.
    let mut named: Vec<String> = Vec::new();
    for submesh in &model.submeshes {
        if let Some(texture) = &submesh.texture {
            if !named.contains(texture) {
                named.push(texture.clone());
            }
        }
    }
    for texture in named
        .iter()
        .filter(|t| !images.iter().any(|i| &i.stem == *t))
    {
        warnings.push(texture_note(texture));
    }
    let summary = format!(
        "glTF 2.0 -> .msb, {} submeshes, {} vertices, {} triangles, {bound}{}",
        model.submeshes.len(),
        written.vertices,
        written.triangles,
        texture_summary(&images)
    );
    Ok(Prepared {
        kind: Kind::Model,
        target,
        bytes: written.msb,
        sidecar: sidecar.zip(written.bsi),
        textures,
        summary,
        warnings,
    })
}

/// The texture clause of an import summary: what was written, or nothing.
fn texture_summary(images: &[super::modeltex::ModelTexture]) -> String {
    match images {
        [] => String::new(),
        [one] => format!(
            ", texture '{}' {}x{} -> DDS",
            one.stem, one.width, one.height
        ),
        many => {
            let stems: Vec<&str> = many.iter().map(|t| t.stem.as_str()).collect();
            format!(", {} textures ({}) -> DDS", many.len(), stems.join(", "))
        }
    }
}

/// What to tell the modder about a texture a material names but no image supplied.
fn texture_note(texture: &str) -> String {
    format!(
        "the material names the texture '{texture}', and the model carries no picture of that \
         name: the game reads a mod's own texture as texture/{texture}.dds or .tga, so the name \
         resolves to a shipped texture of that stem or not at all"
    )
}

/// A conversion failure as an import error.
fn conversion(error: sf_core::error::Error) -> Error {
    let text = format!("{error}");
    if error.kind() == sf_core::error::ErrorKind::Io {
        Error::Io {
            path: PathBuf::from("."),
            source: std::io::Error::other(text),
        }
    } else {
        Error::Invalid(text)
    }
}

/// The texture file the mod carries for `name`, if it carries one (`.dds` or `.tga`).
pub fn texture_present(mod_dir: &Path, name: &str) -> bool {
    ["dds", "tga"].into_iter().any(|ext| {
        mod_dir
            .join(TEXTURE_DIR)
            .join(format!("{name}.{ext}"))
            .is_file()
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::import::manifest::ImportManifest;
    use crate::import::{import_file, Options, Provenance};
    use serde_json::json;
    use sf_assets::msb::MsbDocument;
    use sf_assets::BsiDocument;

    /// A synthetic `.bor` rig of two bones, in the format's own dialect.
    const BOR: &str = "// Massive Bone Reference Frame Exporter, v1.0\r\n[AnimData]\r\n{\r\n\tNOB = 2\r\n\tNOSV = 3\r\n\t[B0]\r\n\t{\r\n\t\tN = \"root\"\r\n\t\tId = 0\r\n\t\tF = -1\r\n\t\t[SV0]\r\n\t\t{\r\n\t\t\tT = 0.000000\r\n\t\t\tP = 0.000000, 0.000000, 0.000000\r\n\t\t\tRre = 1.000000\r\n\t\t\tRim = 0.000000, 0.000000, 0.000000\r\n\t\t}\r\n\t}\r\n\t[B1]\r\n\t{\r\n\t\tN = \"child\"\r\n\t\tId = 1\r\n\t\tF = 0\r\n\t\t[SV0]\r\n\t\t{\r\n\t\t\tT = 0.000000\r\n\t\t\tP = 0.000000, 0.000000, 0.500000\r\n\t\t\tRre = 1.000000\r\n\t\t\tRim = 0.000000, 0.000000, 0.000000\r\n\t\t}\r\n\t}\r\n}\r\n";

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of_model_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The glTF binary of one triangle: positions, normals, uvs, indices, and (when `skinned`)
    /// a four-weight skin whose joint names are `root` and `child`.
    fn glb_triangle(skinned: bool) -> Vec<u8> {
        glb_triangle_with_png(skinned, None)
    }

    /// [`glb_triangle`], with an optional PNG stored in the binary chunk and named by the
    /// material's image (the embedded-image case a model import writes a DDS for).
    fn glb_triangle_with_png(skinned: bool, png: Option<&[u8]>) -> Vec<u8> {
        let mut bin: Vec<u8> = Vec::new();
        let mut views: Vec<serde_json::Value> = Vec::new();
        let mut accessors: Vec<serde_json::Value> = Vec::new();
        let floats = |values: &[f32],
                      components: usize,
                      bin: &mut Vec<u8>,
                      views: &mut Vec<serde_json::Value>,
                      accessors: &mut Vec<serde_json::Value>|
         -> usize {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let offset = bin.len();
            for v in values {
                bin.extend_from_slice(&v.to_le_bytes());
            }
            views.push(json!({
                "buffer": 0,
                "byteOffset": offset,
                "byteLength": values.len() * 4,
            }));
            accessors.push(json!({
                "bufferView": views.len() - 1,
                "componentType": 5_126,
                "count": values.len() / components,
                "type": match components {
                    2 => "VEC2",
                    3 => "VEC3",
                    _ => "VEC4",
                },
            }));
            accessors.len() - 1
        };
        let position = floats(
            &[0.0, 0.0, 0.0, 1.5, 0.0, 0.0, 0.0, 2.0, 0.0],
            3,
            &mut bin,
            &mut views,
            &mut accessors,
        );
        let normal = floats(
            &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            3,
            &mut bin,
            &mut views,
            &mut accessors,
        );
        let uv = floats(
            &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            2,
            &mut bin,
            &mut views,
            &mut accessors,
        );
        let weights = if skinned {
            Some(floats(
                &[1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                4,
                &mut bin,
                &mut views,
                &mut accessors,
            ))
        } else {
            None
        };
        // The joint indices, one VEC4 of u16 per vertex.
        let joints = if skinned {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let offset = bin.len();
            for _ in 0..3 {
                for slot in [0u16, 1, 0, 0] {
                    bin.extend_from_slice(&slot.to_le_bytes());
                }
            }
            views.push(json!({
                "buffer": 0,
                "byteOffset": offset,
                "byteLength": 24,
            }));
            accessors.push(json!({
                "bufferView": views.len() - 1,
                "componentType": 5_123,
                "count": 3,
                "type": "VEC4",
            }));
            Some(accessors.len() - 1)
        } else {
            None
        };
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let index_offset = bin.len();
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        views.push(json!({ "buffer": 0, "byteOffset": index_offset, "byteLength": 6 }));
        accessors.push(json!({
            "bufferView": views.len() - 1,
            "componentType": 5_123,
            "count": 3,
            "type": "SCALAR",
        }));
        let indices = accessors.len() - 1;
        let image_view = png.map(|bytes| {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let offset = bin.len();
            bin.extend_from_slice(bytes);
            views.push(json!({
                "buffer": 0,
                "byteOffset": offset,
                "byteLength": bytes.len(),
            }));
            views.len() - 1
        });

        let mut attributes = json!({
            "POSITION": position,
            "NORMAL": normal,
            "TEXCOORD_0": uv,
        });
        let mut nodes = vec![json!({ "mesh": 0, "name": "body" })];
        let mut skins: Vec<serde_json::Value> = Vec::new();
        if let (Some(joints), Some(weights)) = (joints, weights) {
            attributes["JOINTS_0"] = json!(joints);
            attributes["WEIGHTS_0"] = json!(weights);
            nodes.push(json!({ "name": "root" }));
            nodes.push(json!({ "name": "child" }));
            skins.push(json!({ "joints": [1, 2] }));
            nodes[0] = json!({ "mesh": 0, "name": "body", "skin": 0 });
        }
        let mut doc = json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": nodes,
            "meshes": [{ "name": "body", "primitives": [{
                "attributes": attributes,
                "indices": indices,
                "material": 0,
            }] }],
            "materials": [{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }],
            "textures": [{ "source": 0 }],
            "images": [match image_view {
                Some(view) => json!({ "name": "BodySkin.TGA", "bufferView": view, "mimeType": "image/png" }),
                None => json!({ "name": "BodySkin.TGA" }),
            }],
            "bufferViews": views,
            "accessors": accessors,
            "buffers": [{ "byteLength": bin.len() }],
        });
        if !skins.is_empty() {
            doc["skins"] = json!(skins);
        }
        let mut text = serde_json::to_vec(&doc).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let total = 12 + 8 + text.len() + 8 + bin.len();
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        out.extend_from_slice(&text);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
        out
    }

    fn provenance() -> Provenance {
        Provenance {
            licence: "CC0".to_string(),
            author: "Test Author".to_string(),
            attribution: "Tri by Test Author".to_string(),
        }
    }

    /// A static glTF model imports as `mesh/<stem>.msb`, reads back through the game's reader with
    /// the same counts, and is recorded as a model.
    #[test]
    fn a_static_model_imports_as_a_game_mesh_and_reads_back() {
        let root = scratch("static");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let source = root.join("StoneLamp.glb");
        std::fs::write(&source, glb_triangle(false)).unwrap();

        let report = import_file(
            &mod_dir,
            &source,
            &provenance(),
            &Options::default(),
            "2026-11-09",
        )
        .expect("the model imports");
        assert_eq!(report.kind, Kind::Model);
        assert_eq!(report.target, "mesh/stonelamp.msb");
        assert_eq!(report.sidecar, None);
        assert!(
            report.summary.contains("3 vertices, 1 triangles"),
            "{}",
            report.summary
        );
        assert!(!report.replaced);

        let bytes = std::fs::read(mod_dir.join("mesh/stonelamp.msb")).unwrap();
        let doc = MsbDocument::parse(&bytes).expect("the written mesh reads back");
        assert_eq!(doc.submeshes.len(), 1);
        assert_eq!(doc.submeshes[0].vertex_count(), 3);
        assert_eq!(doc.submeshes[0].triangle_count(), 1);
        assert_eq!(
            doc.submeshes[0].material_texture_name().as_deref(),
            Some("bodyskin")
        );

        let manifest = ImportManifest::load(&mod_dir).unwrap();
        let record = manifest.find("mesh/stonelamp.msb").expect("recorded");
        assert_eq!(record.kind, "model");
        assert_eq!(record.licence, "CC0");
        assert_eq!(record.sidecar, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A skinned model with joints named after the mod's own rig imports as
    /// `skinning/b20/<stem>.msb` + `.bsi`; the palette maps the local indices to the rig's bones.
    #[test]
    fn a_skinned_model_binds_to_the_skeleton_and_writes_its_palette() {
        let root = scratch("skinned");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(mod_dir.join("animation")).unwrap();
        std::fs::write(mod_dir.join("animation/hero.bor"), BOR).unwrap();
        let source = root.join("Hero.glb");
        std::fs::write(&source, glb_triangle(true)).unwrap();

        let skeleton = skeleton_bones(&mod_dir, "hero");
        let found = skeleton.as_ref().expect("the mod's own rig is found");
        assert!(found.0.ends_with("hero.bor"));
        assert_eq!(found.1, vec!["root".to_string(), "child".to_string()]);

        let report = import_file(
            &mod_dir,
            &source,
            &provenance(),
            &Options {
                kind: None,
                skeleton,
            },
            "2026-11-09",
        )
        .expect("the skinned model imports");
        assert_eq!(report.target, "skinning/b20/hero.msb");
        assert_eq!(report.sidecar.as_deref(), Some("skinning/b20/hero.bsi"));
        assert!(report.summary.contains("bound to"), "{}", report.summary);

        let palette =
            BsiDocument::parse(&std::fs::read(mod_dir.join("skinning/b20/hero.bsi")).unwrap())
                .expect("the written bsi reads back");
        assert_eq!(palette.submesh_count, 1);
        assert_eq!(palette.first_palette, vec![0, 1]);
        let doc =
            MsbDocument::parse(&std::fs::read(mod_dir.join("skinning/b20/hero.msb")).unwrap())
                .expect("the written mesh reads back");
        let vertices = &doc.submeshes[0].vertices;
        assert_eq!(vertices[1].bone_indices, [0, 1, 0, 0]);
        assert_eq!(
            ImportManifest::load(&mod_dir)
                .unwrap()
                .find("skinning/b20/hero.msb")
                .unwrap()
                .sidecar
                .as_deref(),
            Some("skinning/b20/hero.bsi")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The queue's probe says what the file is without converting it, and the kind is detected
    /// from the container magic (never the extension).
    #[test]
    fn a_model_is_detected_from_its_bytes_and_probed() {
        let bytes = glb_triangle(true);
        assert_eq!(crate::import::detect_kind(&bytes), Some(Kind::Model));
        let info = probe(&bytes).unwrap();
        assert!(info.skinned);
        assert_eq!((info.submeshes, info.vertices, info.triangles), (1, 3, 1));
        assert_eq!(info.joints, vec!["root".to_string(), "child".to_string()]);
        assert_eq!(info.textures, vec!["bodyskin".to_string()]);
        assert!(info.line().contains("2 joints"), "{}", info.line());
        assert!(probe(b"not a model").is_err());
    }

    /// A joint the rig does not name refuses the import, and the reason names it.
    #[test]
    fn a_weighted_joint_the_rig_lacks_refuses_the_import() {
        let root = scratch("mismatch");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(mod_dir.join("animation")).unwrap();
        // A rig whose second bone is not the glTF's 'child'.
        let rig = BOR.replace("N = \"child\"", "N = \"tail\"");
        std::fs::write(mod_dir.join("animation/hero.bor"), rig).unwrap();
        let source = root.join("hero.glb");
        std::fs::write(&source, glb_triangle(true)).unwrap();
        let options = Options {
            kind: None,
            skeleton: skeleton_bones(&mod_dir, "hero"),
        };
        let error = import_file(&mod_dir, &source, &provenance(), &options, "2026-11-09")
            .expect_err("a weighted missing bone is refused");
        assert!(format!("{error}").contains("child"), "{error}");
        assert!(!mod_dir.join("skinning/b20/hero.msb").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The texture a material names is reported, and the note is only a warning.
    #[test]
    fn the_material_texture_is_reported() {
        let root = scratch("texture");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let source = root.join("lamp.glb");
        std::fs::write(&source, glb_triangle(false)).unwrap();
        let report = import_file(
            &mod_dir,
            &source,
            &provenance(),
            &Options::default(),
            "2026-11-09",
        )
        .unwrap();
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("bodyskin") && w.contains("texture/")),
            "{:?}",
            report.warnings
        );
        assert!(!texture_present(&mod_dir, "bodyskin"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A model's embedded picture is written beside the mesh as the DDS the game reads, the
    /// material names its stem, the record lists it, and removing the model removes it too.
    #[test]
    fn a_model_carries_its_embedded_texture_as_a_dds_the_material_names() {
        let root = scratch("embedded-texture");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let source = root.join("StoneLamp.glb");
        let png = crate::import::modeltex::tests::solid_png(8, 8, [40, 80, 160, 255]);
        std::fs::write(&source, glb_triangle_with_png(false, Some(&png))).unwrap();

        let report = import_file(
            &mod_dir,
            &source,
            &provenance(),
            &Options::default(),
            "2026-11-09",
        )
        .expect("the model imports");
        assert_eq!(report.textures, vec!["texture/bodyskin.dds".to_string()]);
        assert!(
            report.summary.contains("texture 'bodyskin'"),
            "{}",
            report.summary
        );

        let texture = std::fs::read(mod_dir.join("texture/bodyskin.dds")).unwrap();
        let image = sf_image::decode(&texture).expect("the game's reader takes the written DDS");
        assert_eq!((image.width, image.height), (8, 8));
        assert_eq!(image.mip_levels, 4);
        for texel in image.pixels.as_chunks::<4>().0 {
            assert!(
                texel[0].abs_diff(40) <= 8
                    && texel[1].abs_diff(80) <= 8
                    && texel[2].abs_diff(160) <= 8
            );
            assert_eq!(texel[3], 255);
        }

        let doc = MsbDocument::parse(&std::fs::read(mod_dir.join("mesh/stonelamp.msb")).unwrap())
            .unwrap();
        assert_eq!(
            doc.submeshes[0].material_texture_name().as_deref(),
            Some("bodyskin")
        );
        let record = ImportManifest::load(&mod_dir)
            .unwrap()
            .find("mesh/stonelamp.msb")
            .cloned()
            .expect("recorded");
        assert_eq!(record.textures, vec!["texture/bodyskin.dds".to_string()]);

        crate::import::remove_import(&mod_dir, "mesh/stonelamp.msb").unwrap();
        assert!(
            !mod_dir.join("texture/bodyskin.dds").exists(),
            "the model's own texture leaves with it"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Two models naming one texture stem: the newest import owns the file in the manifest, so
    /// removing the first model does not delete a texture the second one draws.
    #[test]
    fn a_shared_texture_moves_to_the_newest_model_and_stays_for_the_other() {
        let root = scratch("shared-texture");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let png = crate::import::modeltex::tests::solid_png(8, 8, [200, 20, 20, 255]);
        let lamp = root.join("StoneLamp.glb");
        let brazier = root.join("Brazier.glb");
        std::fs::write(&lamp, glb_triangle_with_png(false, Some(&png))).unwrap();
        std::fs::write(&brazier, glb_triangle_with_png(false, Some(&png))).unwrap();
        for source in [&lamp, &brazier] {
            import_file(
                &mod_dir,
                source,
                &provenance(),
                &Options::default(),
                "2026-11-09",
            )
            .expect("both models import");
        }
        let manifest = ImportManifest::load(&mod_dir).unwrap();
        assert_eq!(
            manifest.find("mesh/stonelamp.msb").unwrap().textures,
            Vec::<String>::new(),
            "the older record hands the texture over"
        );
        assert_eq!(
            manifest.find("mesh/brazier.msb").unwrap().textures,
            vec!["texture/bodyskin.dds".to_string()]
        );
        crate::import::remove_import(&mod_dir, "mesh/stonelamp.msb").unwrap();
        assert!(
            mod_dir.join("texture/bodyskin.dds").is_file(),
            "the texture stays for the model that still names it"
        );
        assert!(mod_dir.join("mesh/brazier.msb").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The case the lane's capture shows: a mod folder with one finished model import and the
    /// project file that makes it a mod, written where `OPENFORCE_MODEL_CAPTURE` points (the
    /// lane's `target/captures` folder). Without the variable the test does nothing.
    ///
    /// With `SPELLFORCE_CORPUS` set the model is a real shipped figure's mesh sent through the glTF
    /// container (the path a modder's file takes, on the game's own geometry); without it the
    /// synthetic triangle and the two-bone rig stand in.
    #[test]
    fn the_capture_case_is_written_when_asked() {
        let Some(dir) = std::env::var_os("OPENFORCE_MODEL_CAPTURE") else {
            println!("skip: OPENFORCE_MODEL_CAPTURE is not set");
            return;
        };
        let dir = PathBuf::from(dir);
        let mod_dir = dir.join("capture-mod");
        let sources = dir.join("source");
        let _ = std::fs::remove_dir_all(&mod_dir);
        std::fs::create_dir_all(mod_dir.join(ANIMATION_DIR)).unwrap();
        std::fs::create_dir_all(&sources).unwrap();

        let corpus = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from);
        let case = corpus.as_deref().and_then(real_skinned_glb);
        let (stem, glb, rig) = match case {
            Some((stem, glb, rig)) => (stem, glb, rig),
            None => (
                "capture_demo".to_string(),
                glb_triangle_with_png(true, Some(&demo_png(64))),
                BOR.as_bytes().to_vec(),
            ),
        };
        std::fs::write(mod_dir.join(ANIMATION_DIR).join(format!("{stem}.bor")), rig).unwrap();
        let source = sources.join(format!("{stem}.glb"));
        std::fs::write(&source, glb).unwrap();

        let mut project = crate::project::Project::new();
        project.mod_id = "model-import-demo".to_string();
        project.display_name = "Model import demo".to_string();
        project
            .save(&mod_dir.join("model-import-demo.sfedit"))
            .expect("the project writes");

        let skeleton = skeleton_bones(&mod_dir, &stem);
        let report = import_file(
            &mod_dir,
            &source,
            &provenance(),
            &Options {
                kind: None,
                skeleton,
            },
            "2026-11-09",
        )
        .expect("the capture's model imports");
        println!("capture mod: {}", mod_dir.display());
        println!(
            "{} -> {}: {}",
            report.source_name, report.target, report.summary
        );
        println!("textures: {}", report.textures.join(", "));
    }

    /// A `side x side` RGBA PNG checker of two colours, for the capture's visible picture.
    fn demo_png(side: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, side, side);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let mut data = Vec::with_capacity(side as usize * side as usize * 4);
            let cell = (side / 8).max(1);
            for y in 0..side {
                for x in 0..side {
                    let light = ((x / cell) + (y / cell)).is_multiple_of(2);
                    data.extend_from_slice(if light {
                        &[232, 214, 178, 255]
                    } else {
                        &[56, 84, 48, 255]
                    });
                }
            }
            writer.write_image_data(&data).unwrap();
        }
        buf
    }

    /// A shipped figure's skinned mesh as a glTF binary plus its rig: the first mesh in
    /// `skinning/b20` that has a palette and a rig, sent through our own HD container (which keeps
    /// the game's axes, so the importer reads it back unchanged).
    fn real_skinned_glb(corpus: &Path) -> Option<(String, Vec<u8>, Vec<u8>)> {
        use sf_assets::gltf::{write_glb, HdBone, HdMesh, HdSkin, HdSubMesh, HdVertex};

        let dir = corpus.join("skinning/b20");
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.strip_suffix(".msb").map(str::to_string)
            })
            .collect();
        names.sort();
        let stem = names.into_iter().find(|stem| {
            dir.join(format!("{stem}.bsi")).is_file()
                && corpus
                    .join("animation")
                    .join(format!("{stem}.bor"))
                    .is_file()
        })?;
        let mesh = sf_assets::MsbDocument::load(&dir.join(format!("{stem}.msb"))).ok()?;
        let palette = sf_assets::BsiDocument::load(&dir.join(format!("{stem}.bsi"))).ok()?;
        let rig = std::fs::read(corpus.join("animation").join(format!("{stem}.bor"))).ok()?;
        let bones = sf_assets::modelimport::skeleton_bone_names(&rig).ok()?;
        let mut submeshes: Vec<HdSubMesh> = Vec::new();
        for (index, sm) in mesh.submeshes.iter().enumerate() {
            let map = palette.map(index).unwrap_or_default();
            let skin: Vec<HdSkin> = sm
                .vertices
                .iter()
                .map(|v| HdSkin {
                    bone: v.bone_indices.map(|local| {
                        u8::try_from(map.get(usize::from(local)).copied().unwrap_or(0)).unwrap_or(0)
                    }),
                    weight: v.weights.map(|w| f32::from(w) / 255.0),
                })
                .collect();
            submeshes.push(HdSubMesh {
                vertices: sm
                    .vertices
                    .iter()
                    .map(|v| HdVertex {
                        position: v.position,
                        normal: v.normal,
                        uv: v.uv,
                    })
                    .collect(),
                indices: sm
                    .triangles
                    .iter()
                    .flat_map(|t| t.indices.iter().map(|&i| u32::from(i)))
                    .collect(),
                texture: sm.material_texture_name(),
                skin: Some(skin),
                file: None,
            });
        }
        let hd = HdMesh {
            submeshes,
            bones: bones
                .iter()
                .map(|name| HdBone { name: name.clone() })
                .collect(),
            bounds: mesh.bounding_box,
        };
        Some((stem, write_glb(&hd), rig))
    }
}
