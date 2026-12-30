// SPDX-License-Identifier: GPL-3.0-or-later
//! What a cut head has of its own (FACE-02-70): the closing lids, the mouth's inside, two rows of
//! teeth, and the fitted gums and tongue moved to the painted mouth.

use sf_assets::gltf::HdMesh;
use sf_core::error::R;
use sf_face::head_asset::{
    HeadAsset, HeadPrimitive, HeadTarget, HeadTexture, PartKind, TargetDelta,
};
use sf_face::synth::shape_index;

use super::head::{
    dot, fail, groups, inward, jaw, jaw_turn, outward, template_part, ways, Eye, Face, Fitted,
    Motion,
};
use super::maths::{
    add, blur, blur3, blur_table, cross, len, mix, quantile, scale, smooth, steps, sub, unit, MM, P,
};
use crate::export::{blend_skin, normalised, Exported};
use crate::ict::Part;

/// A part as it is made.
struct Own {
    kind: PartKind,
    place: Vec<P>,
    normal: Vec<P>,
    uv: Vec<[f64; 2]>,
    tris: Vec<[u32; 3]>,
    image: HeadTexture,
    ways: Vec<(usize, Vec<P>)>,
    /// Where it stands when it is seen: which way round its triangles go is decided there.
    seen: Vec<P>,
    /// Per vertex, the corner of the skin whose bones it hangs on.
    hangs_on: Vec<u32>,
}

/// The triangles of a sheet of `rows` by `n` vertices.
fn sheet(rows: usize, n: usize) -> Vec<[u32; 3]> {
    let n32 = n as u32;
    (0..rows - 1)
        .flat_map(|i| (0..n - 1).map(move |j| (i * n + j) as u32))
        .flat_map(|q| [[q, q + 1, q + n32], [q + 1, q + n32 + 1, q + n32]])
        .collect()
}

fn picture(rows: &[Vec<P>]) -> HeadTexture {
    let byte = |x: f64| x.clamp(0.0, 255.0) as u8;
    HeadTexture {
        width: rows.first().map_or(0, Vec::len) as u32,
        height: rows.len() as u32,
        rgba: rows
            .iter()
            .flatten()
            .flat_map(|c| [byte(c[0]), byte(c[1]), byte(c[2]), 255])
            .collect(),
    }
}

/// Texture places at the middle of the texels of a picture `n` wide; rows from `v`.
fn texels(n: usize, v: impl Iterator<Item = f64>) -> Vec<[f64; 2]> {
    v.flat_map(|v| (0..n).map(move |j| [(j as f64 + 0.5) / n as f64, v]))
        .collect()
}

/// The slope of `y` over `x` along a row.
fn slope(y: &[f64], x: &[f64]) -> Vec<f64> {
    let n = y.len();
    let step = |i: usize| (y[i + 1] - y[i]) / (x[i + 1] - x[i]);
    (0..n)
        .map(|i| match i {
            0 => step(0),
            i if i == n - 1 => step(n - 2),
            i => {
                let (a, b) = (x[i] - x[i - 1], x[i + 1] - x[i]);
                (step(i - 1) * b + step(i) * a) / (a + b)
            }
        })
        .collect()
}

/// The largest of each value and its two neighbours on both sides.
fn swell(v: &[f64]) -> Vec<f64> {
    (0..v.len())
        .map(|i| {
            let near = &v[i.saturating_sub(2)..(i + 3).min(v.len())];
            near.iter().copied().fold(f64::MIN, f64::max)
        })
        .collect()
}

/// Every own part into `asset`, with its picture and the bones of the skin beside it.
pub(super) fn add_all(
    face: &Face<'_>,
    fitted: &Fitted,
    moves: &Motion,
    fit: &Exported,
    mesh: &HdMesh,
    asset: &mut HeadAsset,
) -> R<()> {
    let mut own = Vec::new();
    if face.spec.blink {
        let tone = lid_tone(face);
        own.extend(face.eyes.iter().map(|e| lid(face, moves, e, &tone)));
    }
    own.push(pocket(face, moves));
    if face.spec.teeth {
        let seat = Seat::new(face, fitted);
        own.extend(teeth(face, &seat, fit)?);
        own.extend(gums(face, &seat, fit)?);
    }
    let bones: Vec<_> = mesh
        .submeshes
        .iter()
        .flat_map(|s| s.skin.iter().flatten())
        .map(|s| [0, 1, 2, 3].map(|k| (u32::from(s.bone[k]), s.weight[k])))
        .collect();
    let facing = face.skin.facing(|i| face.skin.spot(i));
    let skin_side: f64 = (0..face.skin.place.len())
        .map(|i| dot(face.skin.normal[i], facing[face.skin.point[i] as usize]).signum())
        .sum();
    for part in own {
        let n = part.place.len();
        if n > sf_face::head_asset::MAX_VERTICES || part.hangs_on.len() != n {
            return Err(fail("a part that does not hold together"));
        }
        let side: f64 = part
            .tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| part.seen[i as usize]);
                let out = t
                    .iter()
                    .fold([0.0; 3], |sum, i| add(sum, part.normal[*i as usize]));
                dot(cross(sub(b, a), sub(c, a)), out)
            })
            .sum();
        let turn = side.signum() != skin_side.signum();
        let hang = |i: &u32| {
            let on = face.skin.on[*i as usize];
            let at = on.iter().filter(|o| o.1 > 0.0);
            let corners: Vec<_> = at.map(|(v, w)| (bones[*v as usize], *w as f32)).collect();
            normalised(blend_skin(&corners))
        };
        let (joints, weights) = part.hangs_on.iter().map(hang).unzip();
        let targets = part.ways.iter().filter_map(|(shape, way)| {
            let moving = way.iter().enumerate().filter(|(_, w)| **w != [0.0; 3]);
            let deltas: Vec<TargetDelta> = moving
                .map(|(i, w)| TargetDelta {
                    vertex: i as u32,
                    position: outward(*w),
                    normal: [0.0; 3],
                })
                .collect();
            (!deltas.is_empty()).then_some(HeadTarget {
                shape: *shape,
                deltas,
            })
        });
        let mut targets: Vec<HeadTarget> = targets.collect();
        targets.sort_by_key(|t| t.shape);
        asset.primitives.push(HeadPrimitive {
            part: part.kind,
            positions: part.place.iter().map(|p| outward(*p)).collect(),
            normals: part.normal.iter().map(|p| outward(unit(*p))).collect(),
            uvs: part.uv.iter().map(|u| u.map(|x| x as f32)).collect(),
            joints,
            weights,
            indices: part
                .tris
                .iter()
                .flat_map(|[a, b, c]| if turn { [*a, *c, *b] } else { [*a, *b, *c] })
                .collect(),
            base_colour: Some(asset.textures.len()),
            normal_map: None,
            colour_factor: [1.0; 4],
            targets,
        });
        asset.textures.push(part.image);
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The eyelids
// ---------------------------------------------------------------------------------------------

/// Vertices across a lid (and texels), down it, and rows of its paint.
const LID: usize = 40;
const LID_ROWS: usize = 12;
const LID_PAINT: usize = 48;

/// Whether the eye lies on the side its lines run away from the nose on.
fn outer(face: &Face<'_>, e: &Eye) -> bool {
    e.up.middle() > face.mid[2]
}

/// The lids' own tone from the nose outward, the same for both eyes: the usual colour of the skin
/// right above the upper lid lines, of which the darkest part (lash, brow) and the brightest are
/// left out.
fn lid_tone(face: &Face<'_>) -> Vec<P> {
    let mut rows: Vec<Vec<P>> = Vec::new();
    for e in &face.eyes {
        let mut across = steps(e.up.from, e.up.to, LID);
        if !outer(face, e) {
            across.reverse();
        }
        for h in steps(1.0, 5.0, 9) {
            let at = |z: &f64| face.paint(*z, e.up.at(*z) + h * MM);
            rows.push(across.iter().map(at).collect());
        }
    }
    let light = |c: P| c[0] + c[1] + c[2];
    let tone: Vec<P> = (0..LID)
        .map(|j| {
            let all: Vec<f64> = rows.iter().map(|r| light(r[j])).collect();
            let (low, high) = (quantile(&all, 0.5), quantile(&all, 0.95));
            let taken: Vec<P> = rows
                .iter()
                .map(|r| r[j])
                .filter(|c| light(*c) >= low && light(*c) <= high)
                .collect();
            mean(&taken)
        })
        .collect();
    let tone = blur3(&tone, 4.0);
    // Between a low brow and the eye there is only shadow: a lid of it would look like a hole.
    let mut below = Vec::new();
    for e in &face.eyes {
        for h in [3.0, 4.0, 5.0, 6.0] {
            for z in steps(e.low.from, e.low.to, LID) {
                below.push(face.paint(z, e.low.at(z) - h * MM));
            }
        }
    }
    let under = scale(mean(&below), 0.85);
    // A black brow lies on the eye: the skin below it gives the tone.
    if face.spec.lid_under {
        return vec![under; LID];
    }
    let top = |c: P| c[0].max(c[1]).max(c[2]);
    let usual = tone.iter().map(|c| top(*c)).sum::<f64>() / LID as f64;
    let much = top(under) / usual.max(1e-6);
    let mut tone: Vec<P> = tone
        .iter()
        .map(|c| scale(*c, much.clamp(1.0, 1.6)))
        .collect();
    if much > 1.6 {
        // Nearly black there: its hue says nothing, the skin below the eye gives the rest.
        for c in &mut tone {
            *c = add(scale(*c, 1.6 / much), scale(under, 1.0 - 1.6 / much));
        }
    }
    tone
}

fn mean(of: &[P]) -> P {
    let sum = of.iter().fold([0.0; 3], |a, b| add(a, *b));
    scale(sum, 1.0 / of.len().max(1) as f64)
}

/// The lid's paint: it starts as the skin at the line, keeps a little of the skin's grain and ends
/// in a lash line.
fn lid_paint(face: &Face<'_>, e: &Eye, across: &[f64], tone: &[P]) -> Vec<Vec<P>> {
    let mut tone = tone.to_vec();
    if !outer(face, e) {
        tone.reverse();
    }
    let above = |z: f64, h: f64| face.paint(z, e.up.at(z) + h * MM);
    let light = |c: P| c[0] + c[1] + c[2];
    let line: Vec<P> = across
        .iter()
        .map(|z| {
            let q = [0.6, 1.2, 1.8, 2.4].map(|h| above(*z, h));
            let most = q
                .iter()
                .fold([0.0; 3], |a, b| [0, 1, 2].map(|c| f64::max(a[c], b[c])));
            mix(mean(&q), most, 0.5)
        })
        .collect();
    let line = if face.spec.lid_under {
        tone.iter().map(|c| scale(*c, 0.8)).collect()
    } else {
        blur3(&line, 3.0)
    };
    let down = steps(0.0, 1.0, LID_PAINT);
    let skin: Vec<Vec<f64>> = down
        .iter()
        .map(|t| {
            let h = 1.0 + 3.0 * (1.0 - t);
            across.iter().map(|z| light(above(*z, h))).collect()
        })
        .collect();
    let even = blur_table(&skin, 8.0, 5.0);
    let grain: Vec<Vec<f64>> = skin
        .iter()
        .zip(&even)
        .map(|(a, b)| {
            a.iter()
                .zip(b)
                .map(|(x, y)| (x / y.max(1.0)).clamp(0.94, 1.06))
                .collect()
        })
        .collect();
    let grain = blur_table(&grain, 1.2, 1.2);
    down.iter()
        .zip(&grain)
        .map(|(t, grain)| {
            let own = smooth(t / 0.22);
            let dark =
                (1.0 - 0.10 * smooth((t - 0.55) / 0.35)) * (1.0 - 0.55 * smooth((t - 0.84) / 0.12));
            (0..LID)
                .map(|j| scale(mix(line[j], scale(tone[j], grain[j]), own), dark))
                .collect()
        })
        .collect()
}

/// The straight line nearest to points: its height at 0 and its slope.
fn straight(points: &[[f64; 2]]) -> [f64; 2] {
    let n = points.len().max(1) as f64;
    let [x, y] = [0, 1].map(|c| points.iter().map(|p| p[c]).sum::<f64>() / n);
    let xx: f64 = points.iter().map(|p| (p[0] - x).powi(2)).sum();
    let xy: f64 = points.iter().map(|p| (p[0] - x) * (p[1] - y)).sum();
    let k = xy / xx.max(1e-18);
    [y - k * x, k]
}

/// The closing lid: a strip that lies folded behind the painted upper lid line and slides down in
/// front of the painted eye.
fn lid(face: &Face<'_>, moves: &Motion, e: &Eye, tone: &[P]) -> Own {
    let (up, front) = (&e.up, &face.front);
    let across = steps(up.from, up.to, LID);
    // The shipped paint's eye white can reach a little above the fitted upper lid line (darkhair
    // at the inner corner). Lift the lid's upper edge over any bright white paint found above the
    // line so the closed lid covers it; the folded rest place stays on the line.
    let mut lift: Vec<f64> = across
        .iter()
        .map(|z| {
            let line = up.at(*z);
            let step = 0.2 * MM;
            let mut top = 0.0f64;
            for i in 1..=30 {
                let h = i as f64 * step;
                if face.bright_paint_within(*z, line + h, 1.0 * MM) {
                    top = h + 0.6 * MM;
                }
            }
            top
        })
        .collect();
    // No dip between lifted columns, then smooth the edge.
    let spread = lift.clone();
    for i in 0..LID {
        let lo = i.saturating_sub(2);
        let hi = (i + 2).min(LID - 1);
        for j in lo..=hi {
            lift[i] = lift[i].max(spread[j]);
        }
    }
    for _ in 0..2 {
        let old = lift.clone();
        for i in 1..LID - 1 {
            lift[i] = (old[i - 1] + 2.0 * old[i] + old[i + 1]) / 4.0;
        }
    }
    let tops: Vec<f64> = across
        .iter()
        .zip(&lift)
        .map(|(z, l)| up.at(*z) + *l)
        .collect();
    let gap: Vec<f64> = across
        .iter()
        .enumerate()
        .map(|(j, z)| {
            // An eye painted a little past its line needs more.
            let bow = (std::f64::consts::PI * j as f64 / (LID - 1) as f64).sin();
            (tops[j] - e.low.at(*z)).max(0.0) + face.spec.lid_more * MM * bow.max(0.0).sqrt()
        })
        .collect();
    let down = steps(0.0, 1.0, LID_ROWS);
    let off: Vec<f64> = across.iter().map(|z| (z - face.mid[2]).abs()).collect();
    let inner = quantile(&off, 0.45);
    let mut seen: Vec<P> = Vec::new();
    for v in &down {
        let mut row: Vec<P> = across
            .iter()
            .enumerate()
            .zip(&gap)
            .map(|((j, z), gap)| {
                let wide = (gap / (2.0 * MM)).min(1.0);
                let y = tops[j] - v * (gap + 0.6 * MM * wide);
                let round = 0.13 * gap * (std::f64::consts::PI * v).sin();
                [front.at(*z, y) + 0.5 * MM * wide + round, y, *z]
            })
            .collect();
        if face.spec.hair {
            // A lock hangs before the eye: the lid closes behind it, on the skin.
            let clear: Vec<[f64; 2]> = row
                .iter()
                .zip(&off)
                .filter(|(_, off)| **off < inner)
                .map(|(p, _)| [p[2], front.at(p[2], p[1])])
                .collect();
            let [at, k] = straight(&clear);
            for p in &mut row {
                p[0] = p[0].min(at + k * p[2] + 0.8 * MM);
            }
        }
        seen.extend(row);
    }
    let folded: Vec<P> = across
        .iter()
        .map(|z| [front.at(*z, up.at(*z)) - 0.4 * MM, up.at(*z), *z])
        .collect();
    let place: Vec<P> = folded.iter().copied().cycle().take(seen.len()).collect();
    // The light of the skin above the line, turned a little as the lid is round.
    let light: Vec<P> = across
        .iter()
        .map(|z| {
            let at = |h: f64| {
                let i = face.corner(*z, up.at(*z) + h * MM);
                i.map_or([1.0, 0.0, 0.0], |i| face.skin.normal[i])
            };
            mean(&[1.0, 2.0, 3.0, 4.0].map(at))
        })
        .collect();
    let light = blur3(&light, 4.0);
    let normal = down
        .iter()
        .flat_map(|v| {
            light
                .iter()
                .map(move |n| unit(add(*n, [0.0, 0.2 * (0.35 - v), 0.0])))
        })
        .collect();
    let side = if e.left { "L" } else { "R" };
    let way: Vec<P> = seen.iter().zip(&place).map(|(a, b)| sub(*a, *b)).collect();
    let ways = [
        ("eyeBlink_", 1.0),
        ("eyeSquint_", 0.3),
        ("eyeLookDown_", 0.3),
    ]
    .iter()
    .filter_map(|(name, w)| {
        let k = moves.index(&format!("{name}{side}"))?;
        Some((moves.shapes[k], way.iter().map(|p| scale(*p, *w)).collect()))
    })
    .collect();
    let v = down
        .iter()
        .map(|v| (0.5 + v * (LID_PAINT - 1) as f64) / LID_PAINT as f64);
    let hangs_on = place
        .iter()
        .map(|p| beside(face, &e.rim[0], p[2]))
        .collect();
    Own {
        kind: PartKind::Lid,
        normal,
        uv: texels(LID, v),
        tris: sheet(LID_ROWS, LID),
        image: picture(&lid_paint(face, e, &across, tone)),
        ways,
        seen,
        hangs_on,
        place,
    }
}

/// The corner of a cut's rim nearest across.
fn beside(face: &Face<'_>, rim: &[u32], z: f64) -> u32 {
    let off = |i: &&u32| (face.skin.place[**i as usize][2] - z).abs();
    let near = rim.iter().min_by(|a, b| off(a).total_cmp(&off(b)));
    near.copied().unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// The mouth
// ---------------------------------------------------------------------------------------------

/// The way through the mouth's inside from the upper lip's edge to the lower one's, in
/// millimetres: back, up, and how much of the lower lip's motion it takes.
const THROUGH: [[f64; 3]; 17] = [
    [0.0, 0.0, 0.0],
    [0.8, 0.5, 0.0],
    [2.2, 1.6, 0.0],
    [4.5, 3.6, 0.0],
    [9.0, 7.0, 0.0],
    [18.0, 11.0, 0.0],
    [32.0, 13.0, 0.0],
    [44.0, 9.0, 0.15],
    [48.0, 0.0, 0.5],
    [45.0, -10.0, 0.85],
    [34.0, -16.0, 1.0],
    [18.0, -17.0, 1.0],
    [9.0, -11.0, 1.0],
    [4.5, -3.8, 1.0],
    [2.2, -1.8, 1.0],
    [0.8, -0.6, 1.0],
    [0.0, 0.0, 1.0],
];

/// The mouth's inside: one closed skin from the upper lip's edge over the palate, the throat and
/// the floor to the lower lip's edge, so nothing can be seen past it.
fn pocket(face: &Face<'_>, moves: &Motion) -> Own {
    let (s, spec) = (&face.skin, face.spec);
    let [up, low] = &face.rim;
    let n = up.len();
    let [deep, palate, floor] = spec.pocket;
    let path = THROUGH.map(|[back, high, w]| {
        let back = if back > 5.0 { back * deep / 48.0 } else { back };
        let high = if high > 5.0 {
            high * palate / 13.0
        } else if high < -5.0 {
            high * floor / 17.0
        } else {
            high
        };
        [back * MM, high * MM, w]
    });
    let full: Vec<f64> = (0..n)
        .map(|j| {
            let z = s.place[up[j] as usize][2];
            let end = (z - face.lips.from).min(face.lips.to - z);
            let taper = (end / (0.30 * face.wide)).clamp(0.0, 1.0).sqrt();
            taper * (j.min(n - 1 - j) as f64 / 2.0).clamp(0.0, 1.0)
        })
        .collect();
    let last = path.len() - 1;
    let mut place: Vec<P> = Vec::new();
    for (i, [back, high, w]) in path.iter().enumerate() {
        let rim = if *w < 0.5 { up } else { low };
        for (j, full) in full.iter().enumerate() {
            let mut p = s.place[rim[j] as usize];
            if i == 0 || i == last {
                place.push(p);
                continue;
            }
            p[0] -= back * full;
            p[1] += high * full;
            if spec.zigzag {
                // Behind a zigzag cut the pocket is even.
                let far = (back / (12.0 * MM)).clamp(0.0, 1.0);
                p[1] = p[1] * (1.0 - far) + (face.mid[1] + high * full) * far;
            }
            // Behind the face everywhere: it leans, a straight way back would come out of it.
            let skin = face.front.at(p[2], p[1]) - back.min(3.0 * MM) * full.max(0.6);
            p[0] = p[0].min(skin);
            place.push(p);
        }
    }
    // Its paint: the lip's own colour at the edge, soon the mouth's.
    let lip = [1.0, -1.0].map(|sign| {
        let at = |i: &u32| {
            let p = s.place[*i as usize];
            face.paint(p[2], p[1] + sign * spec.lip_colour * MM)
        };
        blur3(&up.iter().map(at).collect::<Vec<P>>(), 6.0)
    });
    let paint: Vec<Vec<P>> = path
        .iter()
        .map(|[back, _, w]| {
            let t = smooth(back / (6.0 * MM));
            let dim = 1.0 - 0.65 * ((back / MM - 6.0) / 24.0).clamp(0.0, 1.0);
            let lip = &lip[usize::from(*w >= 0.5)];
            lip.iter()
                .map(|c| mix(scale(*c, spec.lip_tone), scale(spec.deep, dim), t))
                .collect()
        })
        .collect();
    let rows = path.len();
    let at = |i: usize, j: usize| place[i * n + j];
    let mut normal = Vec::new();
    for i in 0..rows {
        for j in 0..n {
            let down = sub(at((i + 1).min(last), j), at(i.saturating_sub(1), j));
            let along = sub(at(i, (j + 1).min(n - 1)), at(i, j.saturating_sub(1)));
            let out = cross(down, along);
            normal.push(unit(if out[0] < 0.0 { scale(out, -1.0) } else { out }));
        }
    }
    let of = |i: u32| moves.of(s.point[i as usize] as usize);
    let ways = (0..moves.shapes.len())
        .map(|k| {
            let rows = path.iter().flat_map(|[_, _, w]| {
                up.iter()
                    .zip(low)
                    .map(move |(u, l)| mix(of(*u)[k], of(*l)[k], *w))
            });
            (moves.shapes[k], rows.collect())
        })
        .collect();
    let row = |i: usize| (i as f64 + 0.5) / rows as f64;
    Own {
        kind: PartKind::Mouth,
        normal,
        uv: texels(n, (0..rows).map(row)),
        tris: sheet(rows, n),
        image: picture(&paint),
        ways,
        seen: place.clone(),
        hangs_on: up.iter().copied().cycle().take(rows * n).collect(),
        place,
    }
}

/// How the fitted teeth and gums are moved to the painted mouth.
struct Seat {
    off: P,
    /// The fitted lips' middle across, and how much narrower the painted mouth is.
    middle: f64,
    zoom: f64,
    /// The corner of the skin they hang on.
    hangs_on: u32,
}

impl Seat {
    fn new(face: &Face<'_>, fitted: &Fitted) -> Seat {
        let (line, mid) = (&fitted.line, face.mid);
        let middle = line.iter().map(|p| p[2]).sum::<f64>() / line.len().max(1) as f64;
        let after = line.partition_point(|p| p[2] < mid[2]);
        let height = match (
            after.checked_sub(1).and_then(|i| line.get(i)),
            line.get(after),
        ) {
            (Some(a), Some(b)) => mix(*a, *b, (mid[2] - a[2]) / (b[2] - a[2]).max(1e-9))[1],
            (Some(p), None) | (None, Some(p)) => p[1],
            (None, None) => mid[1],
        };
        let near = |p: &&P| (p[2] - mid[2]).abs();
        let ahead = line.iter().min_by(|a, b| near(a).total_cmp(&near(b)));
        let ahead = ahead.map_or(0.0, |p| face.front.at(mid[2], mid[1]) - p[0]);
        Seat {
            off: [
                ahead.min(0.0) - face.spec.back * MM,
                mid[1] - height,
                mid[2] - middle,
            ],
            middle,
            zoom: face.spec.bite * (2.0 * face.wide / fitted.width().max(1e-6)).min(1.0),
            hangs_on: beside(face, &face.rim[0], mid[2]),
        }
    }

    fn at(&self, p: P) -> P {
        let across = (p[2] - self.middle) * self.zoom + self.middle;
        add([p[0], p[1], across], self.off)
    }
}

/// The picture a primitive of the fitted face wears.
fn picture_of<'a>(fit: &'a Exported, p: &HeadPrimitive) -> R<&'a HeadTexture> {
    p.base_colour
        .and_then(|i| fit.asset.textures.get(i))
        .filter(|t| t.width > 0 && t.height > 0)
        .ok_or_else(|| fail("a fitted part without its picture"))
}

fn texel(t: &HeadTexture, uv: [f64; 2]) -> P {
    let x = (uv[0].rem_euclid(1.0) * f64::from(t.width)) as usize;
    let y = (uv[1].rem_euclid(1.0) * f64::from(t.height)) as usize;
    let i = (y * t.width as usize + x) * 4;
    [0, 1, 2].map(|c| t.rgba.get(i + c).copied().map_or(128.0, f64::from))
}

/// The fitted gums and tongue. The lower ones sit on the jaw's bone, and all take the light that
/// falls in from ahead.
fn gums(face: &Face<'_>, seat: &Seat, fit: &Exported) -> R<Option<Own>> {
    let Some((p, _)) = template_part(fit, Part::GumsTongue) else {
        return Ok(None);
    };
    let place: Vec<P> = p.positions.iter().map(|q| seat.at(inward(*q))).collect();
    let mut ways = ways(p);
    for (shape, way) in &mut ways {
        if *shape == jaw() {
            for (w, p) in way.iter_mut().zip(&place) {
                let bone = jaw_turn(face.spec.hinge, *p);
                *w = scale(bone, smooth(len(*w) / len(bone).max(MM) / 0.8));
            }
        }
    }
    let ahead = scale([0.75, 0.25, 0.0], 0.55);
    let light = |n: &[f32; 3]| unit(add(scale(inward(*n), 0.45), ahead));
    Ok(Some(Own {
        kind: PartKind::Mouth,
        normal: p.normals.iter().map(light).collect(),
        uv: p.uvs.iter().map(|u| u.map(f64::from)).collect(),
        tris: p.indices.as_chunks::<3>().0.to_vec(),
        image: picture_of(fit, p)?.clone(),
        ways,
        seen: place.clone(),
        hangs_on: vec![seat.hangs_on; place.len()],
        place,
    }))
}

/// Points along one tooth.
const TOOTH: usize = 10;

/// Two rows of teeth of our own, where the fitted front teeth stand. The fitted ones cannot be
/// used as they are: the lower crowns climb towards the back, each point turns with the jaw by a
/// share of its own, only their width is fitted to the painted mouth, and they overlap where the
/// row bends. Here a row is one stiff strip along the mouth's own bend, with one even edge that
/// falls away to the corners, in the fitted front teeth's colour and one light.
fn teeth(face: &Face<'_>, seat: &Seat, fit: &Exported) -> R<Vec<Own>> {
    let Some((p, source)) = template_part(fit, Part::Teeth) else {
        return Ok(Vec::new());
    };
    let group = groups(source, p.indices.as_chunks::<3>().0);
    let ways = ways(p);
    let fall = |i: usize| {
        let way = ways.iter().find(|w| w.0 == jaw());
        way.map_or(0.0, |w| len(w.1[i]))
    };
    let deepest = (0..source.len()).map(fall).fold(0.0, f64::max);
    let mut each: std::collections::BTreeMap<u32, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, g) in group.iter().enumerate() {
        each.entry(*g).or_default().push(i);
    }
    let place: Vec<P> = p.positions.iter().map(|q| seat.at(inward(*q))).collect();
    let ahead = |tooth: &[usize]| {
        tooth.iter().map(|i| place[*i][0]).sum::<f64>() / tooth.len().max(1) as f64
    };
    let mut rows: [Vec<Vec<usize>>; 2] = Default::default();
    for tooth in each.into_values() {
        let mean = tooth.iter().map(|i| fall(*i)).sum::<f64>() / tooth.len() as f64;
        rows[usize::from(mean > 0.25 * deepest)].push(tooth);
    }
    for row in &mut rows {
        row.sort_by(|a, b| ahead(b).total_cmp(&ahead(a)));
        row.truncate(2);
    }
    if rows.iter().any(Vec::is_empty) {
        return Err(fail("the fitted face lacks a row of teeth"));
    }
    let uv = [0, 1].map(|c| {
        let all: Vec<f64> = rows[0]
            .iter()
            .flatten()
            .map(|i| f64::from(p.uvs[*i][c]))
            .collect();
        quantile(&all, 0.5)
    });
    let ivory = texel(picture_of(fit, p)?, uv);
    let row = |lower: bool| {
        let front: Vec<P> = rows[usize::from(lower)]
            .iter()
            .flatten()
            .map(|i| place[*i])
            .collect();
        let sign = if lower { 1.0 } else { -1.0 };
        let edges = rows[usize::from(lower)].iter().map(|tooth| {
            let top = tooth.iter().map(|i| sign * place[*i][1]);
            top.fold(f64::MIN, f64::max)
        });
        let edge = edges.sum::<f64>() / rows[usize::from(lower)].len() as f64 * sign;
        let ahead = front.iter().map(|p| p[0]).fold(f64::MIN, f64::max);
        tooth_row(face, seat, lower, edge, ahead, ivory)
    };
    Ok(vec![row(false), row(true)])
}

/// One row of teeth whose edge lies at height `line` and whose front stands at `front`.
fn tooth_row(face: &Face<'_>, seat: &Seat, lower: bool, line: f64, front: f64, ivory: P) -> Own {
    let spec = face.spec;
    let sign = if lower { 1.0 } else { -1.0 };
    // From the middle outwards, in shares of half the mouth's width.
    let sizes: &[f64] = if lower {
        &[0.20, 0.21, 0.24, 0.23, 0.23]
    } else {
        &[0.30, 0.24, 0.25, 0.23]
    };
    let all: f64 = sizes.iter().sum();
    let mut half: Vec<[f64; 2]> = Vec::new(); // the place, and the place on its tooth
    let mut at = 0.0;
    for size in sizes {
        for k in 0..TOOTH {
            let own = k as f64 / TOOTH as f64;
            half.push([(at + size * own) * spec.teeth_wide / all, own]);
        }
        at += size;
    }
    half.push([spec.teeth_wide, 1.0]);
    let left = half.iter().skip(1).rev().map(|[a, own]| [-a, *own]);
    let row: Vec<[f64; 2]> = left.chain(half.iter().copied()).collect();
    let n = row.len();
    let z: Vec<f64> = row.iter().map(|r| face.mid[2] + r[0] * face.wide).collect();
    // The face's bend at the mouth, evened out, and always behind the lips.
    let skin: Vec<f64> = z
        .iter()
        .map(|z| face.front.at(*z, face.lips.at(*z)))
        .collect();
    let skin: Vec<f64> = (0..n).map(|j| skin[j].min(skin[n - 1 - j])).collect();
    let bow = blur(&skin, 6.0);
    let top = bow.iter().copied().fold(f64::MIN, f64::max);
    let x: Vec<f64> = (0..n)
        .map(|j| {
            (front - (top - bow[j]))
                .min(skin[j] - 3.5 * MM)
                .min(front - 0.35 * face.wide * row[j][0].powi(2))
        })
        .collect();
    let x = blur(&x, 3.0);
    let turn = (spec.hinge[2] * 0.85).to_radians().tan();
    let round = |j: usize| (2.0 * row[j][1] - 1.0).abs().powi(6);
    let edge: Vec<f64> = (0..n)
        .map(|j| {
            let deep = if lower { turn * (front - x[j]) } else { 0.0 };
            let out = (row[j][0].abs() - 0.15).max(0.0).powf(1.5);
            line - sign * (spec.teeth_fall * MM * out + deep + 0.7 * MM * round(j))
        })
        .collect();
    // Down the front, over the edge, up the back.
    let path = [
        [1.0, 0.8],
        [0.5, 0.2],
        [0.12, 0.0],
        [0.03, 0.25],
        [0.0, 0.8],
        [0.0, 2.0],
        [0.5, 3.0],
    ];
    let mut rows: Vec<Vec<P>> = path
        .iter()
        .map(|[h, back]| {
            (0..n)
                .map(|j| {
                    let tall = 0.36 * face.wide * (1.0 - 0.55 * row[j][0].abs());
                    [
                        x[j] - back * MM - 0.35 * MM * round(j),
                        edge[j] - sign * h * tall,
                        z[j],
                    ]
                })
                .collect()
        })
        .collect();
    // Where a narrow cheek falls back, the row's end goes with it and does not come through.
    let out: Vec<f64> = (0..n)
        .map(|j| {
            let least = rows.iter().map(|r| face.front.behind(r[j]));
            (1.2 * MM - least.fold(f64::MAX, f64::min)).max(0.0)
        })
        .collect();
    if out.iter().any(|o| *o > 0.0) {
        let back = blur(&swell(&out), 3.0);
        for r in &mut rows {
            for (p, (a, b)) in r.iter_mut().zip(back.iter().zip(&out)) {
                p[0] -= a.max(*b);
            }
        }
    }
    let lean = slope(&x, &z);
    let normal: Vec<P> = (0..n)
        .map(|j| {
            let bulge = 0.18 * (2.0 * row[j][1] - 1.0) * (row[j][0] + 1e-9).signum();
            unit([1.0, 0.35, -0.6 * lean[j] + bulge])
        })
        .collect();
    let paint: Vec<Vec<P>> = [0.72, 0.95, 1.0, 1.0, 0.96, 0.7, 0.5]
        .iter()
        .map(|shade| {
            (0..n)
                .map(|j| {
                    let between = 1.0 - 0.45 * (2.0 * row[j][1] - 1.0).abs().powi(14);
                    let side = 1.0 - 0.25 * smooth((row[j][0].abs() - 0.35) / 0.6);
                    scale(ivory, shade * between * side)
                })
                .collect()
        })
        .collect();
    let place: Vec<P> = rows.concat();
    let falls: Vec<P> = place.iter().map(|p| jaw_turn(spec.hinge, *p)).collect();
    let deep = path.len();
    let v = (0..deep).map(|i| (i as f64 + 0.5) / deep as f64);
    Own {
        kind: PartKind::Teeth,
        normal: normal.iter().copied().cycle().take(n * deep).collect(),
        uv: texels(n, v),
        tris: sheet(deep, n),
        image: picture(&paint),
        ways: match (lower, shape_index("jawOpen")) {
            (true, Some(jaw)) => vec![(jaw, falls)],
            _ => Vec::new(),
        },
        seen: place.clone(),
        hangs_on: vec![seat.hangs_on; place.len()],
        place,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_covers_its_grid_and_a_slope_is_found() {
        assert_eq!(sheet(2, 2), [[0, 1, 2], [1, 3, 2]]);
        assert_eq!(sheet(4, 5).len(), 24);
        assert_eq!(texels(2, [0.25].into_iter()), [[0.25, 0.25], [0.75, 0.25]]);
        let x = [0.0, 1.0, 3.0, 4.0];
        let d = slope(&x.map(|x| 2.0 * x + 1.0), &x);
        assert!(d.iter().all(|d| (d - 2.0).abs() < 1e-12));
        assert_eq!(swell(&[0.0, 0.0, 0.0, 5.0, 0.0]), [0.0, 5.0, 5.0, 5.0, 5.0]);
        let [at, k] = straight(&[[1.0, 3.0], [2.0, 5.0], [4.0, 9.0]]);
        assert!((at - 1.0).abs() < 1e-12 && (k - 2.0).abs() < 1e-12);
    }
}
