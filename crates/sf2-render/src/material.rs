// SPDX-License-Identifier: GPL-3.0-or-later
//! Figure and part materials (`SF2-RENDER-MATERIAL`): the colour map a material names, found
//! beside its model, with its cut-out alpha, optionally painted in a player colour; and the
//! renderer material that draws it.
//!
//! **No oily look.** The specular map is read only as the team-colour mask. Its colour is never
//! shaded, the renderer material is [`Shading::Standard`] (no specular term and no environment
//! reflection), and [`Material::classify`] is never called, so no name can turn a figure part into
//! a reflective surface: the specular contribution is capped at zero until a capped specular term
//! exists in the renderer.

use std::collections::BTreeMap;

use sf2_assets::draw::ModelMaterial;
use sf_image::BlockImage;
use sf_render::environment::SwingKind;
use sf_render::error::{err, ErrorKind, R};
use sf_render::{Material, Shading, TextureData, TexturePixels};

use crate::team::{bake, has_mask, Rgba};

/// Reads a file of the mount (PAK or loose) by its path; `None` when it is not there.
pub type ReadFile<'a> = dyn Fn(&str) -> Option<Vec<u8>> + 'a;

/// A colour-map texel under this alpha is a hole, at or above it is drawn whole
/// (`SF2-ASSETS-CUTOUT`; the threshold is ours).
pub const CUTOUT_ALPHA: u8 = 128;

/// The grey a material without a readable colour map is drawn in.
const MISSING_COLOUR: [f32; 4] = [0.5, 0.5, 0.5, 1.0];

/// The file of a texture stem beside a model: `<dir>/<stem>.dds`, else `.tga`
/// (`SF2-ASSETS-MATERIAL`).
#[must_use]
pub fn find_texture(read: &ReadFile<'_>, dir: &str, stem: &str) -> Option<(String, Vec<u8>)> {
    ["dds", "tga"].into_iter().find_map(|extension| {
        let path = format!("{dir}/{stem}.{extension}");
        read(&path).map(|bytes| (path, bytes))
    })
}

/// A made texture's identity: the colour map's path, and for a painted one the mask's name and
/// the player colour.
type TextureKey = (String, Option<(String, [u8; 3])>);

/// The textures made so far: figures of one look and colour share one pixel buffer.
#[derive(Debug, Default)]
pub struct TextureCache {
    made: BTreeMap<TextureKey, TextureData>,
}

impl TextureCache {
    /// The distinct textures held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.made.len()
    }

    /// Whether nothing was made yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.made.is_empty()
    }

    /// The bytes of the pixel buffers held.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.made.values().map(TextureData::bytes).sum()
    }

    /// The colour map of `material`, painted in `team` where its specular map's alpha says so.
    /// `None` when the material names no colour map or the file is not beside the model.
    ///
    /// A material whose specular map paints nothing (or is absent) takes the unpainted texture, so
    /// it is shared by every player.
    ///
    /// # Errors
    ///
    /// A texture file that does not decode.
    pub fn colour_map(
        &mut self,
        read: &ReadFile<'_>,
        dir: &str,
        material: &ModelMaterial,
        team: Option<[u8; 3]>,
    ) -> R<Option<TextureData>> {
        let Some(stem) = material.colour.as_deref() else {
            return Ok(None);
        };
        let key: TextureKey = (
            format!("{dir}/{stem}").to_ascii_lowercase(),
            team.map(|team| {
                let mask = material.specular.as_deref().unwrap_or("");
                (mask.to_ascii_lowercase(), team)
            }),
        );
        if let Some(found) = self.made.get(&key) {
            return Ok(Some(found.clone()));
        }
        let Some((path, bytes)) = find_texture(read, dir, stem) else {
            return Ok(None);
        };
        let mask = match (team, material.specular.as_deref()) {
            (Some(team), Some(specular)) => find_texture(read, dir, specular)
                .map(|(path, bytes)| {
                    sf_image::decode(&bytes)
                        .map_err(|e| e.context(path))
                        .map(|picture| (team, picture))
                })
                .transpose()?
                .filter(|(_, picture)| {
                    has_mask(Rgba {
                        width: picture.width,
                        height: picture.height,
                        pixels: &picture.pixels,
                    })
                }),
            _ => None,
        };
        if mask.is_none() && team.is_some() {
            // Nothing to paint: the unpainted texture serves every player.
            return self.colour_map(read, dir, material, None);
        }
        let texture = match mask {
            None => unpainted(&path, &bytes)?,
            Some((team, specular)) => {
                let colour = sf_image::decode(&bytes).map_err(|e| e.context(path.clone()))?;
                let mut pixels = bake(
                    Rgba {
                        width: colour.width,
                        height: colour.height,
                        pixels: &colour.pixels,
                    },
                    Rgba {
                        width: specular.width,
                        height: specular.height,
                        pixels: &specular.pixels,
                    },
                    team,
                )?;
                cut_out(&mut pixels);
                rgba_texture(path, colour.width, colour.height, pixels)
            }
        };
        self.made.insert(key, texture.clone());
        Ok(Some(texture))
    }
}

/// The colour map as stored: the file's own compressed blocks when every texel is opaque, else
/// decoded with the cut-out alpha.
fn unpainted(path: &str, bytes: &[u8]) -> R<TextureData> {
    if let Ok(blocks) = BlockImage::parse(bytes) {
        if blocks.alpha.is_fully_opaque() {
            return TextureData::from_blocks(path, blocks);
        }
    }
    let picture = sf_image::decode(bytes).map_err(|e| e.context(path.to_string()))?;
    let want = (picture.width as usize)
        .saturating_mul(picture.height as usize)
        .saturating_mul(4);
    if picture.pixels.len() != want {
        return Err(err(
            ErrorKind::Schema,
            format!("{path}: {} bytes for {want}", picture.pixels.len()),
        ));
    }
    let mut pixels = picture.pixels;
    cut_out(&mut pixels);
    Ok(rgba_texture(
        path.to_string(),
        picture.width,
        picture.height,
        pixels,
    ))
}

/// Make every alpha 0 or 255 around [`CUTOUT_ALPHA`]: the renderer's opaque pass tests it, and no
/// texel is ever half-drawn.
pub fn cut_out(rgba: &mut [u8]) {
    for texel in rgba.as_chunks_mut::<4>().0 {
        texel[3] = if texel[3] < CUTOUT_ALPHA { 0 } else { 255 };
    }
}

fn rgba_texture(name: String, width: u32, height: u32, pixels: Vec<u8>) -> TextureData {
    TextureData {
        name,
        width,
        height,
        pixels: TexturePixels::rgba(pixels),
        verdicts: None,
    }
}

/// The renderer material of a figure or part sub-mesh: the colour map (`texture` indexes the
/// model's own texture list), opaque with the alpha test, drawn from both sides (the engine's cull
/// state is unread, and a cloak or hair card must not vanish), lit by the renderer alone.
#[must_use]
pub fn figure_material(name: Option<String>, texture: Option<usize>) -> Material {
    let colour = if texture.is_some() {
        [1.0; 4]
    } else {
        MISSING_COLOUR
    };
    let mut material = Material::flat(name, colour);
    material.texture = texture;
    material.shading = Shading::Standard;
    material
}

// --- Trees (`SF2-RENDER-TREE-MATERIAL`; all rules ours) ---------------------------------------

/// The rounds the foliage colour is spread into the holes around the leaves.
const BLEED_ROUNDS: u32 = 8;

/// A bark picture, drawn solid: the shipped bark pictures carry partial alpha that is not a hole.
///
/// # Errors
///
/// A picture that does not decode.
pub fn tree_bark_texture(path: &str, bytes: &[u8]) -> R<TextureData> {
    let (width, height, mut pixels) = rgba_of(path, bytes)?;
    for texel in pixels.as_chunks_mut::<4>().0 {
        texel[3] = 255;
    }
    Ok(rgba_texture(path.to_string(), width, height, pixels))
}

/// A leaf, frond or composite picture: cut out around [`CUTOUT_ALPHA`], with the leaf colour
/// spread into the holes so that filtering does not draw a dark rim round every leaf.
///
/// # Errors
///
/// A picture that does not decode.
pub fn tree_foliage_texture(path: &str, bytes: &[u8]) -> R<TextureData> {
    let (width, height, mut pixels) = rgba_of(path, bytes)?;
    cut_out(&mut pixels);
    bleed(&mut pixels, width as usize, height as usize);
    Ok(rgba_texture(path.to_string(), width, height, pixels))
}

fn rgba_of(path: &str, bytes: &[u8]) -> R<(u32, u32, Vec<u8>)> {
    let picture = sf_image::decode(bytes).map_err(|e| e.context(path.to_string()))?;
    let want = (picture.width as usize)
        .saturating_mul(picture.height as usize)
        .saturating_mul(4);
    if want == 0 || picture.pixels.len() != want {
        return Err(err(
            ErrorKind::Schema,
            format!("{path}: {} bytes for {want}", picture.pixels.len()),
        ));
    }
    Ok((picture.width, picture.height, picture.pixels))
}

/// Give every hole the colour of its drawn neighbours, ring by ring, and the holes farther out
/// the picture's mean leaf colour. Alpha is untouched.
fn bleed(pixels: &mut [u8], width: usize, height: usize) {
    let texels = width.saturating_mul(height);
    let mut known: Vec<bool> = pixels.as_chunks::<4>().0.iter().map(|t| t[3] > 0).collect();
    let colour = |pixels: &[u8], i: usize| -> [u32; 3] {
        let at = |k: usize| u32::from(pixels.get(i * 4 + k).copied().unwrap_or(0));
        [at(0), at(1), at(2)]
    };
    let (mut sum, mut count) = ([0u64; 3], 0u64);
    for i in (0..texels).filter(|i| known.get(*i) == Some(&true)) {
        for (s, c) in sum.iter_mut().zip(colour(pixels, i)) {
            *s += u64::from(c);
        }
        count += 1;
    }
    if count == 0 {
        return;
    }
    let mean = sum.map(|s| (s / count) as u8);
    for _ in 0..BLEED_ROUNDS {
        let mut found = Vec::new();
        for i in (0..texels).filter(|i| known.get(*i) == Some(&false)) {
            let (x, y) = (i % width, i / width);
            let neighbours = [
                (x > 0).then(|| i - 1),
                (x + 1 < width).then(|| i + 1),
                (y > 0).then(|| i - width),
                (y + 1 < height).then(|| i + width),
            ];
            let (mut total, mut n) = ([0u32; 3], 0u32);
            for j in neighbours.into_iter().flatten() {
                if known.get(j) == Some(&true) {
                    for (t, c) in total.iter_mut().zip(colour(pixels, j)) {
                        *t += c;
                    }
                    n += 1;
                }
            }
            if n > 0 {
                found.push((i, total.map(|t| (t / n) as u8)));
            }
        }
        if found.is_empty() {
            break;
        }
        for (i, rgb) in found {
            if let Some(texel) = pixels.get_mut(i * 4..i * 4 + 3) {
                texel.copy_from_slice(&rgb);
            }
            if let Some(slot) = known.get_mut(i) {
                *slot = true;
            }
        }
    }
    for i in (0..texels).filter(|i| known.get(*i) == Some(&false)) {
        if let Some(texel) = pixels.get_mut(i * 4..i * 4 + 3) {
            texel.copy_from_slice(&mean);
        }
    }
}

/// A tree surface: lit by the renderer alone (no specular, no reflection), both sides, swaying
/// as its species does. [`Material::classify`] is never called.
fn tree_material(name: Option<String>, colour: [f32; 4], swing: SwingKind) -> Material {
    let mut material = Material::flat(name, colour);
    material.shading = Shading::Standard;
    material.sway = 1.0;
    material.swing = swing;
    material
}

/// The trunk and branch material over the bark picture (the model sets the texture index).
#[must_use]
pub fn tree_bark_material(name: Option<String>, swing: SwingKind) -> Material {
    tree_material(name, [1.0; 4], swing)
}

/// The leaf card material: the alpha test of the opaque pass cuts the holes.
#[must_use]
pub fn tree_foliage_material(name: Option<String>, swing: SwingKind) -> Material {
    tree_material(name, [1.0; 4], swing)
}

/// A tree surface without a picture: a flat colour.
#[must_use]
pub fn tree_flat_material(colour: [f32; 4], swing: SwingKind) -> Material {
    tree_material(None, colour, swing)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use std::sync::Arc;

    /// An uncompressed 32-bit top-left TGA.
    fn tga(width: u16, texels: &[[u8; 4]]) -> Vec<u8> {
        let mut out = vec![0u8; 18];
        out[2] = 2;
        out[12..14].copy_from_slice(&width.to_le_bytes());
        out[14..16].copy_from_slice(&(texels.len() as u16 / width).to_le_bytes());
        out[16] = 32;
        out[17] = 0x28;
        for [r, g, b, a] in texels {
            out.extend_from_slice(&[*b, *g, *r, *a]);
        }
        out
    }

    fn material(colour: &str, specular: Option<&str>) -> ModelMaterial {
        ModelMaterial {
            class: 0x6426,
            block: 0xFADE_D002,
            flags: 0,
            colour: Some(colour.to_string()),
            specular: specular.map(str::to_string),
            normal: None,
            params: Vec::new(),
        }
    }

    fn files(path: &str) -> Option<Vec<u8>> {
        match path {
            "m/c.tga" => Some(tga(2, &[[100, 100, 100, 255], [90, 90, 90, 40]])),
            "m/painted.tga" => Some(tga(2, &[[0, 0, 0, 0], [0, 0, 0, 255]])),
            "m/plain.tga" => Some(tga(2, &[[0, 0, 0, 255], [0, 0, 0, 255]])),
            _ => None,
        }
    }

    #[test]
    fn a_colour_map_is_found_beside_the_model_and_its_holes_are_cut() {
        let mut cache = TextureCache::default();
        let made = cache
            .colour_map(&files, "m", &material("c", None), None)
            .unwrap()
            .unwrap();
        assert_eq!(
            made.rgba8().unwrap(),
            [100, 100, 100, 255, 90, 90, 90, 0],
            "alpha 40 is a hole"
        );
        let none = cache.colour_map(&files, "m", &material("absent", None), None);
        assert!(none.unwrap().is_none());
    }

    #[test]
    fn each_player_colour_is_baked_once_and_an_unmasked_material_is_shared() {
        let mut cache = TextureCache::default();
        let painted = material("c", Some("painted"));
        let take = |cache: &mut TextureCache, m: &ModelMaterial, team| {
            cache.colour_map(&files, "m", m, team).unwrap().unwrap()
        };
        let pixels = |t: &TextureData| match &t.pixels {
            TexturePixels::Rgba8(p) => Arc::clone(p),
            TexturePixels::Blocks(_) => panic!("blocks"),
        };
        let red = take(&mut cache, &painted, Some([200, 0, 0]));
        let blue = take(&mut cache, &painted, Some([0, 0, 200]));
        let again = take(&mut cache, &painted, Some([200, 0, 0]));
        assert!(Arc::ptr_eq(&pixels(&red), &pixels(&again)));
        assert_ne!(red.rgba8(), blue.rgba8());
        assert_eq!(cache.len(), 2);

        let plain = material("c", Some("plain"));
        let one = take(&mut cache, &plain, Some([200, 0, 0]));
        let other = take(&mut cache, &plain, Some([0, 0, 200]));
        assert!(Arc::ptr_eq(&pixels(&one), &pixels(&other)));
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn a_figure_material_never_reflects() {
        for texture in [Some(0), None] {
            let m = figure_material(Some("figure_human_guard_plate".to_string()), texture);
            assert_eq!(m.shading, Shading::Standard);
            assert_eq!(m.shading.reflectivity(), 0.0);
            assert_eq!(m.self_illum, [0.0; 3]);
            assert!(!m.cull_back && !m.unlit);
        }
    }
}
