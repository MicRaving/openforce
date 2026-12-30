// SPDX-License-Identifier: GPL-3.0-or-later
//! How far ahead a head's surface lies, seen from ahead, on a grid of quarter millimetres.

use super::maths::{MM, P};
use crate::host::Image;

const CELL: f64 = 0.25 * MM;

/// A sheet of the surface: triangles and, where its paint cuts out, the picture that does.
pub type Sheet<'a> = (Vec<[u32; 3]>, Option<&'a Image>);

pub struct Front {
    from: [f64; 2],
    size: [usize; 2],
    ahead: Vec<f64>,
}

impl Front {
    /// The foremost of `sheets` over `area` (`across0, across1, up0, up1`; at least two cells
    /// each way).
    pub fn new(place: &[P], uv: &[[f64; 2]], sheets: &[Sheet<'_>], area: [f64; 4]) -> Front {
        let w = ((area[1] - area[0]) / CELL) as usize;
        let h = ((area[3] - area[2]) / CELL) as usize;
        let mut ahead = vec![f64::NEG_INFINITY; w * h];
        for (triangles, picture) in sheets {
            for t in triangles {
                let p = t.map(|i| {
                    let p = place[i as usize];
                    [(p[2] - area[0]) / CELL, (p[1] - area[2]) / CELL, p[0]]
                });
                let u = t.map(|i| uv[i as usize]);
                fill(&mut ahead, [w, h], p, u, *picture);
            }
        }
        close_holes(&mut ahead, w, h);
        Front {
            from: [area[0], area[2]],
            size: [w, h],
            ahead,
        }
    }

    /// How far ahead the surface lies at (across, up).
    pub fn at(&self, z: f64, y: f64) -> f64 {
        let [w, h] = self.size;
        let i = ((y - self.from[1]) / CELL - 0.5).clamp(0.0, h as f64 - 1.001);
        let j = ((z - self.from[0]) / CELL - 0.5).clamp(0.0, w as f64 - 1.001);
        let (a, b) = (i as usize, j as usize);
        let (f, g) = (i - a as f64, j - b as f64);
        let x = |r: usize, c: usize| self.ahead[r * w + c];
        (x(a, b) * (1.0 - g) + x(a, b + 1) * g) * (1.0 - f)
            + (x(a + 1, b) * (1.0 - g) + x(a + 1, b + 1) * g) * f
    }

    /// How far behind the front `p` lies (negative: before it).
    pub fn behind(&self, p: P) -> f64 {
        self.at(p[2], p[1]) - p[0]
    }
}

fn fill(
    ahead: &mut [f64],
    [w, h]: [usize; 2],
    [a, b, c]: [P; 3],
    uv: [[f64; 2]; 3],
    picture: Option<&Image>,
) {
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
    if area.abs() < 1e-9 {
        return;
    }
    let span = |k: usize, n: usize| {
        let low = a[k].min(b[k]).min(c[k]).floor().max(0.0) as usize;
        let high = a[k].max(b[k]).max(c[k]).ceil().min(n as f64 - 1.0);
        low..(high + 1.0).max(0.0) as usize
    };
    for y in span(1, h) {
        for x in span(0, w) {
            let (sx, sy) = (x as f64 + 0.5, y as f64 + 0.5);
            let i = ((b[0] - sx) * (c[1] - sy) - (c[0] - sx) * (b[1] - sy)) / area;
            let j = ((c[0] - sx) * (a[1] - sy) - (a[0] - sx) * (c[1] - sy)) / area;
            let k = 1.0 - i - j;
            if i < 0.0 || j < 0.0 || k < 0.0 {
                continue;
            }
            let far = i * a[2] + j * b[2] + k * c[2];
            let cell = &mut ahead[y * w + x];
            if far <= *cell {
                continue;
            }
            let at = |n: usize| i * uv[0][n] + j * uv[1][n] + k * uv[2][n];
            if picture.is_some_and(|t| alpha(t, at(0), at(1)) < 0.5) {
                continue;
            }
            *cell = far;
        }
    }
}

/// A picture's alpha between its texels.
fn alpha(t: &Image, u: f64, v: f64) -> f64 {
    let (w, h) = (f64::from(t.width), f64::from(t.height));
    let (x, y) = (u * w - 0.5, v * h - 0.5);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let at = |dx: f64, dy: f64| {
        let u = (x.floor() + dx + 0.5) / w;
        let v = (y.floor() + dy + 0.5) / h;
        f64::from(t.alpha(u as f32, v as f32))
    };
    (at(0.0, 0.0) * (1.0 - fx) + at(1.0, 0.0) * fx) * (1.0 - fy)
        + (at(0.0, 1.0) * (1.0 - fx) + at(1.0, 1.0) * fx) * fy
}

/// Cells nothing covers take the nearest covered one's depth.
fn close_holes(ahead: &mut [f64], w: usize, h: usize) {
    // Down every column the nearest covered row, then across the lower envelope of parabolas.
    let mut row: Vec<Option<usize>> = vec![None; w * h];
    for x in 0..w {
        for down in [true, false] {
            let mut last = None;
            for k in 0..h {
                let y = if down { k } else { h - 1 - k };
                let i = y * w + x;
                if ahead[i].is_finite() {
                    last = Some(y);
                }
                let nearer = match (last, row[i]) {
                    (Some(a), Some(b)) => a.abs_diff(y) < b.abs_diff(y),
                    (Some(_), None) => true,
                    _ => false,
                };
                if nearer {
                    row[i] = last;
                }
            }
        }
    }
    let source = ahead.to_vec();
    for y in 0..h {
        let f = |x: usize| row[y * w + x].map(|r| (r.abs_diff(y) as f64).powi(2));
        // The columns whose parabola is the lowest somewhere, and from where on.
        let mut low: Vec<(usize, f64)> = Vec::new();
        for x in 0..w {
            let Some(fx) = f(x) else { continue };
            let mut from = f64::NEG_INFINITY;
            while let Some(&(p, start)) = low.last() {
                let fp = f(p).unwrap_or(0.0);
                let (a, b) = (p as f64, x as f64);
                from = ((fx + b * b) - (fp + a * a)) / (2.0 * (b - a));
                if from > start {
                    break;
                }
                low.pop();
                from = f64::NEG_INFINITY;
            }
            low.push((x, from));
        }
        let mut k = 0;
        for x in 0..w {
            while low.get(k + 1).is_some_and(|n| n.1 <= x as f64) {
                k += 1;
            }
            let near = low.get(k).and_then(|n| Some((row[y * w + n.0]?, n.0)));
            ahead[y * w + x] = near.map_or(0.0, |(r, c)| source[r * w + c]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_front_is_the_foremost_sheet_and_closes_its_holes() {
        // A back wall over the left half and a small sheet before it.
        let place: Vec<P> = vec![
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.02],
            [0.0, 0.02, 0.0],
            [0.0, 0.02, 0.02],
            [0.01, 0.005, 0.005],
            [0.01, 0.005, 0.015],
            [0.01, 0.015, 0.005],
        ];
        let uv = vec![[0.5; 2]; 7];
        let wall = vec![[0, 1, 2], [1, 3, 2]];
        let clear = Image {
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 0],
        };
        let area = [0.0, 0.04, 0.0, 0.02];
        let front = |cut: Option<&Image>| {
            let sheets = [(wall.clone(), None), (vec![[4, 5, 6]], cut)];
            Front::new(&place, &uv, &sheets, area)
        };
        assert!((front(None).at(0.007, 0.007) - 0.01).abs() < 1e-9);
        assert!((front(None).behind([0.004, 0.007, 0.007]) - 0.006).abs() < 1e-9);
        assert!(front(Some(&clear)).at(0.007, 0.007).abs() < 1e-9, "cut out");
        assert!(front(None).at(0.035, 0.01).abs() < 1e-9, "the wall's edge");
    }

    #[test]
    fn a_hole_takes_the_nearest_cell() {
        let hole = f64::NEG_INFINITY;
        let mut a = vec![
            1.0, hole, hole, hole, //
            hole, hole, hole, hole, //
            hole, hole, hole, 2.0,
        ];
        close_holes(&mut a, 4, 3);
        assert_eq!(a[..3], [1.0, 1.0, 1.0]);
        assert_eq!(a[7], 2.0);
        assert_eq!((a[4], a[10]), (1.0, 2.0));
        let mut none = vec![hole; 4];
        close_holes(&mut none, 2, 2);
        assert_eq!(none, [0.0; 4]);
    }
}
