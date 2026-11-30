// SPDX-License-Identifier: GPL-3.0-or-later
//! A tiny software rasteriser for head previews: textured, z-buffered, orthographic. It lets the
//! landmark finder look at a face as a picture (and map a pixel back to a triangle), and the
//! shapes be checked as pictures without a GPU. Tooling and offline conversion only.

use crate::plot::{Canvas, Rgba};

/// A triangle soup with texture coordinates, in the mesh's own frame (z up).
#[derive(Clone, Debug, Default)]
pub struct PreviewMesh {
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
}

/// An RGBA8 texture.
pub struct Texture<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

impl Texture<'_> {
    /// Nearest texel at `(u, v)` (wrapping).
    pub fn sample(&self, u: f32, v: f32) -> Rgba {
        if self.width == 0 || self.height == 0 {
            return [200, 200, 200, 255];
        }
        let x = ((u.rem_euclid(1.0)) * self.width as f32) as u32 % self.width;
        let y = ((v.rem_euclid(1.0)) * self.height as f32) as u32 % self.height;
        let i = ((y * self.width + x) * 4) as usize;
        match self.rgba.get(i..i + 4) {
            Some([r, g, b, _]) => [*r, *g, *b, 255],
            _ => [255, 0, 255, 255],
        }
    }
}

/// An orthographic view around the vertical axis: the azimuth in degrees (0 looks along +y,
/// so the picture's right is +x), the picture centre and half its height in mesh units.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub azimuth_deg: f32,
    pub centre: [f32; 3],
    pub half_extent: f32,
}

impl View {
    /// Project into picture coordinates `(px, py, depth)`; larger depth is nearer the camera.
    pub fn project(&self, p: [f32; 3], size: u32) -> [f32; 3] {
        let (s, c) = self.azimuth_deg.to_radians().sin_cos();
        let d = [
            p[0] - self.centre[0],
            p[1] - self.centre[1],
            p[2] - self.centre[2],
        ];
        let right = d[0] * c - d[1] * s;
        let toward = -(d[0] * s + d[1] * c);
        let k = size as f32 * 0.5 / self.half_extent;
        [
            size as f32 * 0.5 + right * k,
            size as f32 * 0.5 - d[2] * k,
            toward,
        ]
    }

    /// Mesh units per pixel.
    pub fn unit_per_pixel(&self, size: u32) -> f32 {
        2.0 * self.half_extent / size as f32
    }
}

/// Which triangle covers each pixel, and where in it.
pub struct GBuffer {
    pub size: u32,
    /// Triangle index per pixel, `u32::MAX` for the background.
    pub tri: Vec<u32>,
    pub bary: Vec<[f32; 3]>,
    pub depth: Vec<f32>,
}

impl GBuffer {
    /// The triangle and barycentrics at a pixel.
    pub fn at(&self, x: i32, y: i32) -> Option<(u32, [f32; 3])> {
        if x < 0 || y < 0 || x >= self.size as i32 || y >= self.size as i32 {
            return None;
        }
        let i = (y as usize) * (self.size as usize) + x as usize;
        let t = *self.tri.get(i)?;
        (t != u32::MAX).then(|| (t, self.bary.get(i).copied().unwrap_or([1.0, 0.0, 0.0])))
    }
}

/// Rasterise `mesh` into a G-buffer.
pub fn rasterize(mesh: &PreviewMesh, view: View, size: u32) -> GBuffer {
    let n = (size as usize) * (size as usize);
    let mut g = GBuffer {
        size,
        tri: vec![u32::MAX; n],
        bary: vec![[0.0; 3]; n],
        depth: vec![f32::MIN; n],
    };
    let proj: Vec<[f32; 3]> = mesh
        .positions
        .iter()
        .map(|&p| view.project(p, size))
        .collect();
    for (ti, t) in mesh.triangles.iter().enumerate() {
        let (Some(a), Some(b), Some(c)) = (
            proj.get(t[0] as usize),
            proj.get(t[1] as usize),
            proj.get(t[2] as usize),
        ) else {
            continue;
        };
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-6 {
            continue;
        }
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i32;
        let x1 = a[0].max(b[0]).max(c[0]).ceil().min(size as f32 - 1.0) as i32;
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i32;
        let y1 = a[1].max(b[1]).max(c[1]).ceil().min(size as f32 - 1.0) as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
                let i = (y as usize) * (size as usize) + x as usize;
                if let (Some(d), Some(tt), Some(bb)) =
                    (g.depth.get_mut(i), g.tri.get_mut(i), g.bary.get_mut(i))
                {
                    if z > *d {
                        *d = z;
                        *tt = ti as u32;
                        *bb = [w0, w1, w2];
                    }
                }
            }
        }
    }
    g
}

/// Interpolated texture coordinate of a G-buffer hit.
pub fn uv_at(mesh: &PreviewMesh, tri: u32, bary: [f32; 3]) -> Option<[f32; 2]> {
    let t = mesh.triangles.get(tri as usize)?;
    let mut uv = [0.0f32; 2];
    for (k, w) in t.iter().zip(bary) {
        let p = mesh.uvs.get(*k as usize)?;
        uv[0] += p[0] * w;
        uv[1] += p[1] * w;
    }
    Some(uv)
}

/// Interpolated bind position of a G-buffer hit.
pub fn pos_at(mesh: &PreviewMesh, tri: u32, bary: [f32; 3]) -> Option<[f32; 3]> {
    let t = mesh.triangles.get(tri as usize)?;
    let mut p = [0.0f32; 3];
    for (k, w) in t.iter().zip(bary) {
        let q = mesh.positions.get(*k as usize)?;
        p[0] += q[0] * w;
        p[1] += q[1] * w;
        p[2] += q[2] * w;
    }
    Some(p)
}

fn facing(mesh: &PreviewMesh, tri: u32, view: View) -> f32 {
    let Some(t) = mesh.triangles.get(tri as usize) else {
        return 1.0;
    };
    let (Some(a), Some(b), Some(c)) = (
        mesh.positions.get(t[0] as usize),
        mesh.positions.get(t[1] as usize),
        mesh.positions.get(t[2] as usize),
    ) else {
        return 1.0;
    };
    let n = crate::v3::normalize(crate::v3::cross(
        crate::v3::sub(*b, *a),
        crate::v3::sub(*c, *a),
    ));
    let az = view.azimuth_deg.to_radians();
    let to_cam = crate::v3::normalize([-az.sin(), -az.cos(), 0.3]);
    crate::v3::dot(n, to_cam).abs().clamp(0.25, 1.0)
}

/// Draw `mesh` into a square canvas. `paint` may change each pixel's texture colour given its
/// UV (the face overlays); `wire` overlays the edges.
pub fn render_with(
    mesh: &PreviewMesh,
    texture: Option<&Texture<'_>>,
    view: View,
    size: u32,
    wire: bool,
    paint: &dyn Fn([f32; 2], Rgba) -> Rgba,
) -> Canvas {
    let g = rasterize(mesh, view, size);
    let mut canvas = Canvas::new(size, size, [40, 44, 52, 255]);
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let Some((tri, bary)) = g.at(x, y) else {
                continue;
            };
            let shade = facing(mesh, tri, view);
            let col = match (texture, uv_at(mesh, tri, bary)) {
                (Some(tex), Some(uv)) => {
                    let s = paint(uv, tex.sample(uv[0], uv[1]));
                    let k = 0.55 + 0.45 * shade;
                    [
                        (f32::from(s[0]) * k) as u8,
                        (f32::from(s[1]) * k) as u8,
                        (f32::from(s[2]) * k) as u8,
                        255,
                    ]
                }
                _ => {
                    let v = (60.0 + 180.0 * shade) as u8;
                    [v, v, v, 255]
                }
            };
            canvas.put(x, y, col);
        }
    }
    if wire {
        for t in &mesh.triangles {
            for k in 0..3 {
                let (Some(i), Some(j)) = (t.get(k), t.get((k + 1) % 3)) else {
                    continue;
                };
                if let (Some(p), Some(q)) = (
                    mesh.positions.get(*i as usize),
                    mesh.positions.get(*j as usize),
                ) {
                    let (p, q) = (view.project(*p, size), view.project(*q, size));
                    canvas.line(p[0], p[1], q[0], q[1], [255, 255, 255, 50]);
                }
            }
        }
    }
    canvas
}

/// [`render_with`] without overlays.
pub fn render(
    mesh: &PreviewMesh,
    texture: Option<&Texture<'_>>,
    view: View,
    size: u32,
    wire: bool,
) -> Canvas {
    render_with(mesh, texture, view, size, wire, &|_, c| c)
}
