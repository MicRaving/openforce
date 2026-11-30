// SPDX-License-Identifier: GPL-3.0-or-later
//! A `.glb`'s own images, so an imported model carries its textures.
//!
//! A mesh's material block names its texture by stem (`sf-assets`, ASSETS-05-4), and the game
//! reads a mod's texture only as `texture/<stem>.dds` or `.tga` (`sf-render`'s `art.rs`,
//! ASSETS-05-1). The texture import writes KTX2, which that lookup does not read, so a model
//! import writes the images its materials name as DDS beside the mesh: the material then draws
//! with the picture the modder authored, with no data row to change.
//!
//! # What is read
//!
//! The glTF 2.0 binary container's JSON chunk and its binary chunk, with the same subset the
//! mesh reader uses: `meshes[].primitives[].material` -> `material.pbrMetallicRoughness
//! .baseColorTexture.index` -> `textures[].source` -> `images[]`. An image's bytes come from
//! the binary chunk (`bufferView`, the GLB's own buffer 0), from a `data:` URI (base64), or from
//! a relative file path resolved against the `.glb`'s folder. Anything else (a `.gltf`'s
//! external buffer, a JPEG whose decoder this build has not) is a warning naming the stem, and
//! the model still imports.
//!
//! The stem is `sf_assets::modelimport::texture_stem` of the image's name, its URI, or the
//! material's name — exactly the fallback the mesh converter applies, so the file written here
//! is the file the material block names.
//!
//! # Bounds
//!
//! Every offset and length is checked against the chunk it addresses, an image over
//! [`MAX_IMAGE_BYTES`] is refused, and the JSON is read with a size cap. No allocation is sized
//! from a count the file did not prove.

use std::path::Path;

use serde_json::Value;

use super::Error;

/// The largest single image this module reads, in bytes (an embedded picture, a data URI or a
/// file beside the `.glb`).
pub const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;

/// The largest JSON chunk accepted.
pub const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;

/// The GLB container magic, `"glTF"`.
const GLB_MAGIC: u32 = 0x4654_6C67;

/// The JSON chunk's type, `"JSON"`.
const CHUNK_JSON: u32 = 0x4E4F_534A;

/// The binary chunk's type, `"BIN\0"`.
const CHUNK_BIN: u32 = 0x004E_4942;

/// One image a model's material names, decoded to RGBA8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelTexture {
    /// The stem the material block names (no folder, no extension).
    pub stem: String,
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// What the source was (`PNG RGBA8`, `BC3`, …), for the import summary.
    pub source: String,
}

fn invalid(why: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("model textures: {why}"))
}

/// Split a GLB into its JSON and binary chunks, checking the magic and every chunk length.
fn split_glb(bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let word = |at: usize| -> Option<u32> {
        bytes
            .get(at..at + 4)
            .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
            .map(u32::from_le_bytes)
    };
    if word(0) != Some(GLB_MAGIC) {
        return Err(invalid("not a glTF 2.0 binary container"));
    }
    if word(4) != Some(2) {
        return Err(invalid("not a glTF 2.0 binary container (version)"));
    }
    let mut json: Option<Vec<u8>> = None;
    let mut bin: Vec<u8> = Vec::new();
    let mut at = 12usize;
    while at + 8 <= bytes.len() {
        let Some(length) = word(at).map(|n| n as usize) else {
            break;
        };
        let Some(kind) = word(at + 4) else {
            break;
        };
        let start = at + 8;
        let end = start.saturating_add(length);
        let Some(data) = bytes.get(start..end) else {
            return Err(invalid("a chunk runs past the end of the file"));
        };
        match kind {
            CHUNK_JSON => {
                if json.is_none() {
                    json = Some(data.to_vec());
                }
            }
            CHUNK_BIN => bin = data.to_vec(),
            _ => {}
        }
        at = end;
    }
    let json = json.ok_or_else(|| invalid("the container has no JSON chunk"))?;
    Ok((json, bin))
}

/// The base64 value of one alphabet byte.
fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decode standard base64 (padding optional, whitespace ignored). `None` when a byte is not in
/// the alphabet or the text is over the image bound.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    if text.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for byte in text.bytes() {
        if byte == b'=' || byte.is_ascii_whitespace() {
            continue;
        }
        let value = u32::from(base64_value(byte)?);
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// The bytes of an image: the binary chunk at its `bufferView`, a `data:` URI, or a file
/// beside the `.glb`.
fn image_bytes(
    image: &Value,
    views: &[Value],
    bin: &[u8],
    source_dir: Option<&Path>,
) -> Result<Vec<u8>, String> {
    if let Some(index) = image.get("bufferView").and_then(Value::as_u64) {
        let view = views
            .get(index as usize)
            .ok_or_else(|| format!("image names bufferView {index}, which the file lacks"))?;
        // Only the GLB's own binary chunk is read; an image in an external buffer has no bytes
        // here and is reported rather than sliced out of the wrong buffer.
        let buffer = view.get("buffer").and_then(Value::as_u64).unwrap_or(0);
        if buffer != 0 {
            return Err(format!(
                "the image is in buffer {buffer}, and only the container's own chunk is read"
            ));
        }
        let offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0);
        let length = view
            .get("byteLength")
            .and_then(Value::as_u64)
            .ok_or_else(|| "the image's bufferView has no length".to_string())?;
        let start = usize::try_from(offset).map_err(|_| "image offset too large".to_string())?;
        let len = usize::try_from(length).map_err(|_| "image length too large".to_string())?;
        if len > MAX_IMAGE_BYTES {
            return Err(format!(
                "the image is over the {MAX_IMAGE_BYTES}-byte limit"
            ));
        }
        let end = start
            .checked_add(len)
            .ok_or_else(|| "the image's range overflows".to_string())?;
        return bin
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| "the image's range is outside the binary chunk".to_string());
    }
    let Some(uri) = image.get("uri").and_then(Value::as_str) else {
        return Err("the image has neither bytes nor a URI".to_string());
    };
    if let Some(rest) = uri.strip_prefix("data:") {
        let Some((_, payload)) = rest.split_once(";base64,") else {
            return Err("a data URI that is not base64 is not read".to_string());
        };
        return decode_base64(payload)
            .ok_or_else(|| "the data URI's base64 is malformed".to_string());
    }
    if uri.contains(':') || uri.starts_with('/') || uri.starts_with('\\') {
        return Err(format!("'{uri}' is not a path inside the model's folder"));
    }
    let Some(dir) = source_dir else {
        return Err(format!(
            "'{uri}' is beside the .glb, and its folder was not read"
        ));
    };
    let path = dir.join(uri.replace('\\', "/"));
    let meta = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() as usize > MAX_IMAGE_BYTES {
        return Err(format!(
            "{} is over the {MAX_IMAGE_BYTES}-byte limit",
            path.display()
        ));
    }
    std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The stem a texture's material block stores, by the mesh converter's own fallback.
fn stem_of(image: Option<&Value>, material: Option<&Value>) -> Option<String> {
    let name = image
        .and_then(|i| {
            i.get("name")
                .and_then(Value::as_str)
                .or_else(|| i.get("uri").and_then(Value::as_str))
        })
        .or_else(|| material.and_then(|m| m.get("name")).and_then(Value::as_str))
        .map(sf_assets::modelimport::texture_stem)
        .unwrap_or_default();
    (!name.is_empty()).then_some(name)
}

/// Every image the model's materials name, decoded to RGBA8, in first-use order.
///
/// `source_dir` is the folder the `.glb` was read from, for an image stored as a relative file;
/// `None` leaves such an image unread (a warning). A stem two images claim keeps the first and
/// says so. The warnings are the modder's; none of them stops the mesh import.
pub fn resolve(bytes: &[u8], source_dir: Option<&Path>) -> (Vec<ModelTexture>, Vec<String>) {
    let mut warnings: Vec<String> = Vec::new();
    let mut out: Vec<ModelTexture> = Vec::new();
    let (json, bin) = match split_glb(bytes) {
        Ok(parts) => parts,
        Err(error) => return (out, vec![error.to_string()]),
    };
    if json.len() > MAX_JSON_BYTES {
        return (
            out,
            vec![format!(
                "the glb's JSON chunk is over {MAX_JSON_BYTES} bytes"
            )],
        );
    }
    let root: Value = match serde_json::from_slice(&json) {
        Ok(root) => root,
        Err(error) => return (out, vec![format!("the glb's JSON does not parse: {error}")]),
    };
    let empty: Vec<Value> = Vec::new();
    let views = root
        .get("bufferViews")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let images = root
        .get("images")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let textures = root
        .get("textures")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let materials = root
        .get("materials")
        .and_then(Value::as_array)
        .unwrap_or(&empty);

    // The stems already written: a second image reducing to the same stem would silently
    // replace the first picture, so it is reported and skipped.
    let mut claimed: Vec<String> = Vec::new();
    let mut seen: Vec<(usize, String)> = Vec::new();
    let Some(meshes) = root.get("meshes").and_then(Value::as_array) else {
        return (out, warnings);
    };
    for mesh in meshes {
        let Some(primitives) = mesh.get("primitives").and_then(Value::as_array) else {
            continue;
        };
        for primitive in primitives {
            let Some(material_index) = primitive.get("material").and_then(Value::as_u64) else {
                continue;
            };
            let material = materials.get(material_index as usize);
            let image_index = material
                .and_then(|m| m.get("pbrMetallicRoughness"))
                .and_then(|p| p.get("baseColorTexture"))
                .and_then(|t| t.get("index"))
                .and_then(Value::as_u64)
                .and_then(|i| textures.get(i as usize))
                .and_then(|t| t.get("source"))
                .and_then(Value::as_u64)
                .map(|i| i as usize);
            let Some(image_index) = image_index else {
                continue;
            };
            let image = images.get(image_index);
            let Some(stem) = stem_of(image, material) else {
                continue;
            };
            if seen.contains(&(image_index, stem.clone())) {
                continue;
            }
            seen.push((image_index, stem.clone()));
            let Some(image) = image else {
                warnings.push(format!(
                    "a material names image {image_index}, which the file does not hold"
                ));
                continue;
            };
            let bytes = match image_bytes(image, views, &bin, source_dir) {
                Ok(bytes) => bytes,
                Err(why) => {
                    warnings.push(format!(
                        "'{stem}': {why}; the material will draw a shipped texture of that name \
                         or none"
                    ));
                    continue;
                }
            };
            let label = image
                .get("mimeType")
                .and_then(Value::as_str)
                .or_else(|| image.get("uri").and_then(Value::as_str))
                .unwrap_or("an image")
                .to_string();
            let decoded = match super::texture::decode(&format!("{stem}: {label}"), &bytes) {
                Ok(decoded) => decoded,
                Err(error) => {
                    warnings.push(format!(
                        "'{stem}': {error}; the material will draw a shipped texture of that name \
                         or none"
                    ));
                    continue;
                }
            };
            if let Some(other) = claimed.iter().find(|other| **other == stem) {
                warnings.push(format!(
                    "two images reduce to the stem '{other}': the first is written"
                ));
                continue;
            }
            claimed.push(stem.clone());
            out.push(ModelTexture {
                stem,
                width: decoded.width,
                height: decoded.height,
                rgba: decoded.rgba,
                source: decoded.source,
            });
        }
    }
    (out, warnings)
}

/// The DDS file a model texture is written as: `texture/<stem>.dds`, encoded with the format
/// the picture's alpha class needs (`sf_image::dds_write`).
pub fn dds_of(texture: &ModelTexture) -> Result<(String, Vec<u8>), Error> {
    let format = sf_image::choose_format(&texture.rgba);
    let bytes = sf_image::write_dds(&texture.rgba, texture.width, texture.height, format, true)
        .map_err(|e| invalid(format!("'{}': {e}", texture.stem)))?;
    Ok((format!("texture/{}.dds", texture.stem), bytes))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// The GLB container of a JSON document and a binary chunk.
    pub(crate) fn glb_of(doc: &Value, bin: &[u8]) -> Vec<u8> {
        let mut text = serde_json::to_vec(doc).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let mut payload = bin.to_vec();
        while !payload.len().is_multiple_of(4) {
            payload.push(0);
        }
        let total = 12 + 8 + text.len() + 8 + payload.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        out.extend_from_slice(&text);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    /// A PNG of one colour.
    pub(crate) fn solid_png(w: u32, h: u32, texel: [u8; 4]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let data: Vec<u8> = (0..w * h).flat_map(|_| texel).collect();
            writer.write_image_data(&data).unwrap();
        }
        buf
    }

    fn doc_with_image(image: Value) -> Value {
        json!({
            "asset": { "version": "2.0" },
            "meshes": [{ "primitives": [{ "attributes": {}, "material": 0 }] }],
            "materials": [{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }],
            "textures": [{ "source": 0 }],
            "images": [image],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 4096 }],
            "buffers": [{ "byteLength": 4096 }],
        })
    }

    #[test]
    fn an_embedded_png_resolves_to_its_material_stem_and_rgba() {
        let png = solid_png(8, 8, [30, 200, 90, 255]);
        let doc = doc_with_image(
            json!({ "name": "BodySkin.TGA", "bufferView": 0, "mimeType": "image/png" }),
        );
        let mut bin = png.clone();
        bin.resize(4096, 0);
        let glb = glb_of(&doc, &bin);
        let (textures, warnings) = resolve(&glb, None);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(textures.len(), 1);
        let t = &textures[0];
        assert_eq!(t.stem, "bodyskin");
        assert_eq!((t.width, t.height), (8, 8));
        assert_eq!(t.rgba.len(), 8 * 8 * 4);
        assert!(t.source.contains("PNG"), "{}", t.source);
        assert_eq!(&t.rgba[..4], &[30, 200, 90, 255]);
    }

    #[test]
    fn a_base64_data_uri_resolves_and_a_broken_one_only_warns() {
        let png = solid_png(4, 4, [10, 20, 30, 255]);
        let uri = format!("data:image/png;base64,{}", base64_encode(&png));
        let doc = doc_with_image(json!({ "uri": uri }));
        let glb = glb_of(&doc, &[]);
        let (textures, warnings) = resolve(&glb, None);
        assert!(warnings.is_empty(), "{warnings:?}");
        // The stem is the one the mesh's material block will carry: the converter's own rule on
        // the image's URI, so the file and the material agree even for a nameless data URI.
        assert_eq!(textures[0].stem, sf_assets::modelimport::texture_stem(&uri));
        assert_eq!(&textures[0].rgba[..4], &[10, 20, 30, 255]);

        let doc = doc_with_image(json!({ "uri": "data:image/png;base64,!!!!" }));
        let (textures, warnings) = resolve(&glb_of(&doc, &[]), None);
        assert!(textures.is_empty());
        assert!(warnings[0].contains("base64"), "{warnings:?}");
    }

    #[test]
    fn a_file_beside_the_glb_resolves_through_the_source_folder() {
        let dir = std::env::temp_dir().join(format!("of_modeltex_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Skin.PNG"), solid_png(4, 4, [1, 2, 3, 255])).unwrap();
        let doc = doc_with_image(json!({ "uri": "Skin.PNG" }));
        let glb = glb_of(&doc, &[]);
        let (textures, warnings) = resolve(&glb, Some(&dir));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(textures[0].stem, "skin");
        assert_eq!(&textures[0].rgba[..3], &[1, 2, 3]);
        // Without the folder it is a warning, not a failure.
        let (textures, warnings) = resolve(&glb, None);
        assert!(textures.is_empty());
        assert!(warnings[0].contains("folder"), "{warnings:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_texture_names_the_material_when_the_image_has_no_name() {
        let doc = json!({
            "asset": { "version": "2.0" },
            "meshes": [{ "primitives": [{ "attributes": {}, "material": 0 }] }],
            "materials": [{
                "name": "Wall Stone",
                "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } },
            }],
            "textures": [{ "source": 0 }],
            "images": [{ "bufferView": 0, "mimeType": "image/png" }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 4096 }],
            "buffers": [{ "byteLength": 4096 }],
        });
        let mut bin = solid_png(4, 4, [9, 9, 9, 255]);
        bin.resize(4096, 0);
        let (textures, _) = resolve(&glb_of(&doc, &bin), None);
        assert_eq!(textures.len(), 1);
        assert_eq!(textures[0].stem, "wall_stone");
    }

    #[test]
    fn a_texture_becomes_a_dds_the_game_reads() {
        let png = solid_png(8, 8, [70, 140, 210, 255]);
        let doc =
            doc_with_image(json!({ "name": "cloth", "bufferView": 0, "mimeType": "image/png" }));
        let mut bin = png;
        bin.resize(4096, 0);
        let (textures, _) = resolve(&glb_of(&doc, &bin), None);
        let (target, bytes) = dds_of(&textures[0]).unwrap();
        assert_eq!(target, "texture/cloth.dds");
        let image = sf_image::decode(&bytes).unwrap();
        assert_eq!((image.width, image.height), (8, 8));
        assert_eq!(image.mip_levels, 4);
        for p in image.pixels.as_chunks::<4>().0 {
            assert!(p[0].abs_diff(70) <= 8 && p[1].abs_diff(140) <= 8 && p[2].abs_diff(210) <= 8);
            assert_eq!(p[3], 255);
        }
    }

    #[test]
    fn a_truncated_container_is_reported_not_a_panic() {
        let mut glb = glb_of(
            &doc_with_image(json!({ "name": "x", "bufferView": 0 })),
            &[],
        );
        glb.truncate(30);
        let (textures, warnings) = resolve(&glb, None);
        assert!(textures.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(resolve(b"not a glb", None).1[0].contains("glTF"));
        assert_eq!(decode_base64("AAAA"), Some(vec![0, 0, 0]));
        assert_eq!(decode_base64("!!"), None);
    }

    /// Standard base64 of bytes, for the tests' data URI.
    fn base64_encode(bytes: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b = [
                chunk.first().copied().unwrap_or(0),
                chunk.get(1).copied().unwrap_or(0),
                chunk.get(2).copied().unwrap_or(0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
                if i <= chunk.len() {
                    let index = ((n >> shift) & 0x3f) as usize;
                    out.push(ALPHABET[index] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }
}
