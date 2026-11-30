// SPDX-License-Identifier: GPL-3.0-or-later
//! The picture of an insert: a small z-buffered rasteriser over several parts, each with its own
//! texture or flat colour, smooth vertex normals and one key light. `sf-face`'s previewer draws
//! one mesh with one texture (the landmark finder's needs); an insert has skin, teeth, gums,
//! tongue, socket and two eyes, so this crate has its own, in the same projection as
//! [`sf_face::preview::View`] so host and insert pictures line up exactly.

use sf_face::plot::{Canvas, Rgba};
use sf_face::preview::View;
use sf_face::v3::{self, V3};

/// A picture to sample.
#[derive(Clone, Copy)]
pub struct ImageRef<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

impl ImageRef<'_> {
    /// Bilinear colour; `None` where the picture has no data (alpha 0).
    pub fn sample(&self, uv: [f32; 2]) -> Option<[f32; 3]> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let texel = |x: i64, y: i64| -> Option<[f32; 3]> {
            let xi = x.rem_euclid(i64::from(self.width)) as u32;
            let yi = y.rem_euclid(i64::from(self.height)) as u32;
            let i = ((yi as usize) * (self.width as usize) + xi as usize) * 4;
            match self.rgba.get(i..i + 4) {
                Some([r, g, b, a]) if *a != 0 => Some([
                    f32::from(*r) / 255.0,
                    f32::from(*g) / 255.0,
                    f32::from(*b) / 255.0,
                ]),
                _ => None,
            }
        };
        let fx = uv[0].rem_euclid(1.0) * self.width as f32 - 0.5;
        let fy = uv[1].rem_euclid(1.0) * self.height as f32 - 0.5;
        let x0 = fx.floor() as i64;
        let y0 = fy.floor() as i64;
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let mut sum = [0.0f32; 3];
        let mut weight = 0.0f32;
        for (dx, dy, w) in [
            (0, 0, (1.0 - tx) * (1.0 - ty)),
            (1, 0, tx * (1.0 - ty)),
            (0, 1, (1.0 - tx) * ty),
            (1, 1, tx * ty),
        ] {
            if let Some(c) = texel(x0 + dx, y0 + dy) {
                sum = v3::add(sum, v3::scale(c, w));
                weight += w;
            }
        }
        (weight > 1e-4).then(|| v3::scale(sum, 1.0 / weight))
    }
}

/// How a part is coloured.
pub enum Paint<'a> {
    Flat([f32; 3]),
    Texture(ImageRef<'a>),
    /// One colour per vertex, interpolated.
    Vertex(Vec<[f32; 3]>),
}

/// One part of the picture.
pub struct Part<'a> {
    pub name: String,
    pub positions: Vec<V3>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
    pub paint: Paint<'a>,
    /// 0 = matte (skin), 1 = wet (gums, eyes): the key light's highlight strength.
    pub gloss: f32,
    /// Shading normals per vertex; `None` computes smooth ones, shared by every vertex at the
    /// same position (so UV seams do not show as shading seams).
    pub normals: Option<Vec<V3>>,
}

impl<'a> Part<'a> {
    /// A part with flat colour.
    pub fn flat(
        name: &str,
        positions: Vec<V3>,
        triangles: Vec<[u32; 3]>,
        colour: [f32; 3],
    ) -> Self {
        Self {
            name: name.to_string(),
            uvs: vec![[0.0; 2]; positions.len()],
            positions,
            triangles,
            paint: Paint::Flat(colour),
            gloss: 0.0,
            normals: None,
        }
    }

    /// Per-vertex normals: the given ones, or area-weighted ones welded by position.
    fn normals(&self) -> Vec<V3> {
        if let Some(n) = &self.normals {
            if n.len() == self.positions.len() {
                return n.clone();
            }
        }
        let mut weld: std::collections::HashMap<[u32; 3], u32> = std::collections::HashMap::new();
        let ids: Vec<u32> = self
            .positions
            .iter()
            .enumerate()
            .map(|(i, p)| *weld.entry(p.map(f32::to_bits)).or_insert(i as u32))
            .collect();
        let mut n = vec![[0.0f32; 3]; self.positions.len()];
        for t in &self.triangles {
            let (Some(a), Some(b), Some(c)) = (
                self.positions.get(t[0] as usize),
                self.positions.get(t[1] as usize),
                self.positions.get(t[2] as usize),
            ) else {
                continue;
            };
            let f = v3::cross(v3::sub(*b, *a), v3::sub(*c, *a));
            for k in [t[0], t[1], t[2]] {
                let w = ids.get(k as usize).copied().unwrap_or(k);
                if let Some(slot) = n.get_mut(w as usize) {
                    *slot = v3::add(*slot, f);
                }
            }
        }
        ids.iter()
            .map(|w| v3::normalize(n.get(*w as usize).copied().unwrap_or([0.0; 3])))
            .collect()
    }
}

/// Render parts into a square picture. `supersample` is 1 or 2 (2 x 2 samples per pixel).
pub fn render_parts(
    parts: &[Part<'_>],
    view: View,
    size: u32,
    supersample: u32,
    background: Rgba,
) -> Canvas {
    let ss = supersample.clamp(1, 4);
    let mut canvas = Canvas::new(size, size, background);
    let mut depth = vec![f32::MIN; (size as usize) * (size as usize)];
    let mut colour = vec![[0.0f32; 3]; (size as usize) * (size as usize)];
    let mut filled = vec![false; (size as usize) * (size as usize)];
    let az = view.azimuth_deg.to_radians();
    let to_cam = v3::normalize([-az.sin(), -az.cos(), 0.35]);
    let right = [az.cos(), -az.sin(), 0.0];
    let light = v3::normalize(v3::add(
        v3::add(to_cam, v3::scale(right, 0.35)),
        [0.0, 0.0, 0.55],
    ));
    for part in parts {
        let normals = part.normals();
        for t in &part.triangles {
            let (Some(&p0), Some(&p1), Some(&p2)) = (
                part.positions.get(t[0] as usize),
                part.positions.get(t[1] as usize),
                part.positions.get(t[2] as usize),
            ) else {
                continue;
            };
            let proj = [
                view.project(p0, size),
                view.project(p1, size),
                view.project(p2, size),
            ];
            let area = (proj[1][0] - proj[0][0]) * (proj[2][1] - proj[0][1])
                - (proj[1][1] - proj[0][1]) * (proj[2][0] - proj[0][0]);
            if area.abs() < 1e-9 {
                continue;
            }
            let x0 = proj
                .iter()
                .map(|p| p[0])
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as i32;
            let x1 = (proj.iter().map(|p| p[0]).fold(f32::MIN, f32::max).ceil())
                .min(size as f32 - 1.0) as i32;
            let y0 = proj
                .iter()
                .map(|p| p[1])
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as i32;
            let y1 = (proj.iter().map(|p| p[1]).fold(f32::MIN, f32::max).ceil())
                .min(size as f32 - 1.0) as i32;
            let n = [
                normals
                    .get(t[0] as usize)
                    .copied()
                    .unwrap_or([0.0, 0.0, 1.0]),
                normals
                    .get(t[1] as usize)
                    .copied()
                    .unwrap_or([0.0, 0.0, 1.0]),
                normals
                    .get(t[2] as usize)
                    .copied()
                    .unwrap_or([0.0, 0.0, 1.0]),
            ];
            for y in y0..=y1 {
                for x in x0..=x1 {
                    for sy in 0..ss {
                        for sx in 0..ss {
                            let (px, py) = (
                                x as f32 + (sx as f32 + 0.5) / ss as f32,
                                y as f32 + (sy as f32 + 0.5) / ss as f32,
                            );
                            let w0 = ((proj[1][0] - px) * (proj[2][1] - py)
                                - (proj[1][1] - py) * (proj[2][0] - px))
                                / area;
                            let w1 = ((proj[2][0] - px) * (proj[0][1] - py)
                                - (proj[2][1] - py) * (proj[0][0] - px))
                                / area;
                            let w2 = 1.0 - w0 - w1;
                            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                                continue;
                            }
                            let z = w0 * proj[0][2] + w1 * proj[1][2] + w2 * proj[2][2];
                            let i = (y as usize) * (size as usize) + x as usize;
                            let Some(slot) = depth.get_mut(i) else {
                                continue;
                            };
                            if z <= *slot {
                                continue;
                            }
                            // A subsample that is nearer wins the whole pixel: the picture is
                            // only compared by eye, and this keeps the edges clean.
                            *slot = z;
                            let uv = match &part.paint {
                                Paint::Texture(_) => {
                                    let (Some(a), Some(b), Some(c)) = (
                                        part.uvs.get(t[0] as usize),
                                        part.uvs.get(t[1] as usize),
                                        part.uvs.get(t[2] as usize),
                                    ) else {
                                        continue;
                                    };
                                    Some([
                                        a[0] * w0 + b[0] * w1 + c[0] * w2,
                                        a[1] * w0 + b[1] * w1 + c[1] * w2,
                                    ])
                                }
                                Paint::Flat(_) | Paint::Vertex(_) => None,
                            };
                            let Some(base) = (match &part.paint {
                                Paint::Flat(c) => Some(*c),
                                Paint::Vertex(cols) => {
                                    let c = |k: usize| {
                                        cols.get(t[k] as usize).copied().unwrap_or([0.5; 3])
                                    };
                                    let (a, b, d) = (c(0), c(1), c(2));
                                    Some([0, 1, 2].map(|i| a[i] * w0 + b[i] * w1 + d[i] * w2))
                                }
                                Paint::Texture(img) => uv.and_then(|u| img.sample(u)),
                            }) else {
                                continue;
                            };
                            let nn = v3::normalize([
                                n[0][0] * w0 + n[1][0] * w1 + n[2][0] * w2,
                                n[0][1] * w0 + n[1][1] * w1 + n[2][1] * w2,
                                n[0][2] * w0 + n[1][2] * w1 + n[2][2] * w2,
                            ]);
                            // Two-sided: winding is only as good as the template's.
                            let lam = v3::dot(nn, light).abs();
                            let k = 0.32 + 0.68 * lam;
                            let mut c = v3::scale(base, k);
                            if part.gloss > 0.0 {
                                let spec = lam.powf(24.0) * part.gloss * 0.6;
                                c = v3::add(c, [spec, spec, spec]);
                            }
                            if let Some(slot) = colour.get_mut(i) {
                                *slot = c;
                            }
                            if let Some(f) = filled.get_mut(i) {
                                *f = true;
                            }
                        }
                    }
                }
            }
        }
    }
    for y in 0..size {
        for x in 0..size {
            let i = (y as usize) * (size as usize) + x as usize;
            if filled.get(i).copied().unwrap_or(false) {
                let c = colour.get(i).copied().unwrap_or([0.0; 3]);
                canvas.put(
                    x as i32,
                    y as i32,
                    [
                        (c[0].clamp(0.0, 1.0) * 255.0) as u8,
                        (c[1].clamp(0.0, 1.0) * 255.0) as u8,
                        (c[2].clamp(0.0, 1.0) * 255.0) as u8,
                        255,
                    ],
                );
            }
        }
    }
    canvas
}

/// Put `src` into `dst` at `(x, y)` (top-left), clipped.
pub fn blit(dst: &mut Canvas, src: &Canvas, x: i32, y: i32) {
    for sy in 0..src.height {
        for sx in 0..src.width {
            let i = ((sy as usize) * (src.width as usize) + sx as usize) * 4;
            if let Some(&[r, g, b, _]) = src.pixels.get(i..i + 4) {
                dst.put(x + sx as i32, y + sy as i32, [r, g, b, 255]);
            }
        }
    }
}

/// A view centred between the eyes and the mouth, the same one FACE-01's rig sheets use.
pub fn face_view(centre: V3, half_extent: f32, azimuth: f32) -> View {
    View {
        azimuth_deg: azimuth,
        centre,
        half_extent,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_flat_triangle_covers_the_middle_of_the_picture() {
        let part = Part::flat(
            "t",
            vec![[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [0.0, 0.0, 1.0]],
            vec![[0, 1, 2]],
            [1.0, 0.0, 0.0],
        );
        let view = View {
            azimuth_deg: 0.0,
            centre: [0.0; 3],
            half_extent: 1.0,
        };
        let pic = render_parts(&[part], view, 33, 1, [0, 0, 0, 255]);
        let i = (16 * 33 + 16) * 4;
        assert!(pic.pixels[i] > 20, "the middle is drawn");
        let corner = 0;
        assert_eq!(pic.pixels[corner], 0, "the corner is background");
    }

    #[test]
    fn an_image_texel_reads_back_its_colour_and_none_where_empty() {
        let rgba = [255u8, 0, 0, 255, 0, 0, 0, 0];
        let img = ImageRef {
            width: 2,
            height: 1,
            rgba: &rgba,
        };
        let c = img.sample([0.1, 0.5]).expect("colour");
        assert!(c[0] > 0.9);
        // Nothing painted at all: no colour anywhere.
        let empty = [0u8; 8];
        let img = ImageRef {
            width: 2,
            height: 1,
            rgba: &empty,
        };
        assert_eq!(img.sample([0.5, 0.5]), None);
    }
}
