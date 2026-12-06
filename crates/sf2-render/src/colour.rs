// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's own colour texture (chunk `9010`) as the ground's material (`SF2-RENDER-COLOUR`).
//!
//! The chunk is one texel per terrain cell, rows running **opposite** to the height grid: grid
//! cell `(x, y)` is texel `(x, height - 1 - y)` (`SF2-MAP-TEXTURE`, `src: 0x0079C6C0 [decomp]`).
//! A grid cell covers the ground from sample `(x, y)` to `(x + 1, y + 1)`
//! (`SF2-MAP-MATERIAL`: positions fall into cells by rounding down), so texel centres sit on cell
//! centres: the sample at `(x, y)` has `u = x / width`, `v = 1 - y / height`. The alpha channel is
//! a 0/255 mask whose meaning is unread, so the ground is drawn opaque.

use sf2_map::Texture;
use sf_render::error::{err, ErrorKind, R};
use sf_render::{Material, Mesh, TextureData, TexturePixels};

/// The texture as an opaque RGBA8 upload, rows as the chunk stores them.
///
/// # Errors
///
/// A texture whose texel count disagrees with its size.
pub fn colour_texture(texture: &Texture) -> R<TextureData> {
    let (width, height) = (u32::from(texture.width()), u32::from(texture.height()));
    let mut rgba = Vec::with_capacity(texture.texels().len().saturating_mul(4));
    for y in 0..height {
        for x in 0..width {
            let [r, g, b, _] = texture.rgba(x, y).ok_or_else(|| {
                err(
                    ErrorKind::Parse,
                    format!("colour map {width}x{height} has no texel {x},{y}"),
                )
            })?;
            rgba.extend_from_slice(&[r, g, b, u8::MAX]);
        }
    }
    Ok(TextureData {
        name: "sf2 colour map".to_string(),
        width,
        height,
        pixels: TexturePixels::rgba(rgba),
        verdicts: None,
    })
}

/// The texture coordinate of height sample `(x, y)` of a `width x height` map. The sampler
/// repeats, so the outermost samples stop half a texel inside the picture.
#[must_use]
pub fn uv(x: u32, y: u32, width: u32, height: u32) -> [f32; 2] {
    let edge = |at: f32, size: u32| {
        let half = 0.5 / size.max(1) as f32;
        at.clamp(half, 1.0 - half)
    };
    let x = x.min(width.saturating_sub(1));
    let y = y.min(height.saturating_sub(1));
    [
        edge(x as f32 / width.max(1) as f32, width),
        edge(1.0 - y as f32 / height.max(1) as f32, height),
    ]
}

/// Rewrite the ground mesh's texture coordinates for a colour map of `width x height` cells. The
/// mesh has `side` vertices per row; padding vertices repeat the edge's coordinate.
pub fn apply_uvs(mesh: &mut Mesh, side: u16, width: u16, height: u16) {
    let side = usize::from(side.max(1));
    for (i, vertex) in mesh.vertices.iter_mut().enumerate() {
        vertex.uv = uv(
            (i % side) as u32,
            (i / side) as u32,
            u32::from(width),
            u32::from(height),
        );
    }
}

/// The ground material: the colour map, untinted and opaque, drawn from both sides.
#[must_use]
pub fn colour_material() -> Material {
    let mut material = Material::flat(Some("sf2 colour map".to_string()), [1.0; 4]);
    material.texture = Some(0);
    material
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
    use sf2_map::MapTexture;

    /// A `width x height` chunk 9010 whose texel `(x, y)` has red `x` and green `y`.
    fn chunk(width: u16, height: u16) -> Vec<u8> {
        let mut out = vec![0u8];
        out.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..3 {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(&31u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&13u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(sf2_map::texture::TEXTURE_CREATOR);
        for y in 0..height {
            for x in 0..width {
                // B, G, R, A in the file; alpha 0 on odd columns, as a mask.
                let a = if x % 2 == 0 { 255 } else { 0 };
                out.extend_from_slice(&[7, y as u8, x as u8, a]);
            }
        }
        out
    }

    #[test]
    fn the_upload_is_opaque_rgba_in_the_chunks_row_order() {
        let map = MapTexture::parse(&chunk(8, 4)).unwrap();
        let data = colour_texture(map.texture()).unwrap();
        assert_eq!((data.width, data.height), (8, 4));
        let rgba = data.rgba8().unwrap();
        assert_eq!(rgba.len(), 8 * 4 * 4);
        // Texel (3, 2): red = x, green = y, blue 7, opaque although the mask says 0.
        assert_eq!(&rgba[(2 * 8 + 3) * 4..][..4], &[3, 2, 7, 255]);
    }

    /// The texel nearest the centre of grid cell `(x, y)` is `(x, height - 1 - y)`, at every
    /// corner of the grid and on a non-square map.
    #[test]
    fn the_centre_of_each_corner_cell_samples_its_flipped_texel() {
        let (w, h) = (16u32, 8u32);
        for (x, y) in [(0, 0), (w - 2, 0), (0, h - 2), (w - 2, h - 2), (5, 3)] {
            // Interpolating the cell's four samples gives the centre.
            let corners = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)];
            let mut centre = [0.0f32; 2];
            for (cx, cy) in corners {
                let at = uv(cx, cy, w, h);
                centre = [centre[0] + at[0] / 4.0, centre[1] + at[1] / 4.0];
            }
            let texel = (
                (centre[0] * w as f32).floor() as u32,
                (centre[1] * h as f32).floor() as u32,
            );
            assert_eq!(texel, (x, h - 1 - y), "cell {x},{y}");
        }
    }
}
