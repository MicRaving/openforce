// SPDX-License-Identifier: GPL-3.0-or-later
//! The review sheet of a face rig: the head from the front with its landmarks, then each shape
//! at full weight (with the overlays the face shader would paint), and the jaw from the side.

use crate::blend::FacePose;
use crate::head::HeadMesh;
use crate::overlay;
use crate::plot::{Canvas, Rgba};
use crate::preview::{render_with, PreviewMesh, Texture, View};
use crate::rig::FaceRig;
use crate::shapes::{BakedShapes, Shape};
use crate::v3;

/// The size of one cell of a sheet.
pub const CELL: u32 = 320;

fn blend(c: Rgba, rgb: [f32; 3], a: f32) -> Rgba {
    let mix = |d: u8, s: f32| (f32::from(d) * (1.0 - a) + s * 255.0 * a).clamp(0.0, 255.0) as u8;
    [mix(c[0], rgb[0]), mix(c[1], rgb[1]), mix(c[2], rgb[2]), 255]
}

/// Draw one face pose of `head` into a `CELL`-sized picture.
pub fn pose_picture(
    head: &HeadMesh,
    rig: &FaceRig,
    baked: &BakedShapes,
    tex: Option<&Texture<'_>>,
    pose: &FacePose,
    azimuth: f32,
) -> Canvas {
    let positions = baked.apply(&head.positions, &pose.shapes);
    let w = |i: u32| head.head_weight.get(i as usize).copied().unwrap_or(0.0);
    let mesh = PreviewMesh {
        positions,
        uvs: head.uvs.clone(),
        triangles: head
            .triangles
            .iter()
            .filter(|t| (w(t[0]) + w(t[1]) + w(t[2])) / 3.0 >= 0.5)
            .copied()
            .collect(),
    };
    let l = &rig.landmarks;
    let centre = v3::lerp(
        l.mouth_centre.pos,
        v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5),
        0.45,
    );
    let view = View {
        azimuth_deg: azimuth,
        centre,
        half_extent: 0.55 * rig.head_width.max(0.05),
    };
    let ov = rig.overlays;
    let (open, blink) = (pose.mouth_open, pose.blink[0]);
    let paint = move |uv: [f32; 2], c: Rgba| -> Rgba {
        let Some(ov) = ov.as_ref() else { return c };
        let mut c = c;
        if let Some((rgb, a)) = overlay::mouth(ov, uv, open) {
            c = blend(c, rgb, a);
        }
        if let Some((rgb, a)) = overlay::eyelid(ov, uv, blink) {
            c = blend(c, rgb, a);
        }
        c
    };
    render_with(&mesh, tex, view, CELL, false, &paint)
}

/// The sheet: neutral with landmarks, the six shapes, blink, jaw side view.
pub fn rig_sheet(head: &HeadMesh, rig: &FaceRig, tex: Option<&Texture<'_>>) -> Canvas {
    let baked = BakedShapes::bake(rig, &head.positions, Some(&head.head_weight));
    let mut cells: Vec<(String, FacePose, f32)> =
        vec![("neutral".into(), FacePose::default(), 0.0)];
    for s in Shape::ALL {
        let mut p = FacePose::default();
        if let Some(w) = p.shapes.get_mut(s as usize) {
            *w = 1.0;
        }
        if s == Shape::JawOpen {
            p.mouth_open = 1.0;
        }
        cells.push((s.label().into(), p, 0.0));
    }
    let blink = FacePose {
        blink: [1.0, 1.0],
        ..FacePose::default()
    };
    cells.push(("blink".into(), blink, 0.0));
    let mut jaw = FacePose::default();
    if let Some(w) = jaw.shapes.get_mut(Shape::JawOpen as usize) {
        *w = 1.0;
    }
    jaw.mouth_open = 1.0;
    cells.push(("jaw side".into(), FacePose::default(), 90.0));
    cells.push(("jaw side open".into(), jaw, 90.0));
    let cols = 5u32;
    let rows = (cells.len() as u32).div_ceil(cols);
    let mut sheet = Canvas::new(cols * CELL, rows * CELL + 24, [16, 16, 18, 255]);
    sheet.text(6, 4, 3, &rig.mesh, [255, 255, 255, 255]);
    for (k, (label, pose, az)) in cells.iter().enumerate() {
        let pic = pose_picture(head, rig, &baked, tex, pose, *az);
        let (cx, cy) = ((k as u32 % cols) * CELL, (k as u32 / cols) * CELL + 24);
        for y in 0..CELL {
            for x in 0..CELL {
                let i = ((y * CELL + x) * 4) as usize;
                if let Some(&[r, g, b, _]) = pic.pixels.get(i..i + 4) {
                    sheet.put((cx + x) as i32, (cy + y) as i32, [r, g, b, 255]);
                }
            }
        }
        if k == 0 {
            mark_landmarks(&mut sheet, rig, cx, cy);
        }
        sheet.text(cx as i32 + 6, cy as i32 + 6, 2, label, [255, 255, 0, 255]);
    }
    sheet
}

/// Mark the rig's landmarks on a front cell drawn by [pose_picture] at (cx, cy).
pub fn mark_landmarks(sheet: &mut Canvas, rig: &FaceRig, cx: u32, cy: u32) {
    let l = &rig.landmarks;
    let centre = v3::lerp(
        l.mouth_centre.pos,
        v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5),
        0.45,
    );
    let view = View {
        azimuth_deg: 0.0,
        centre,
        half_extent: 0.55 * rig.head_width.max(0.05),
    };
    let marks: [([f32; 3], Rgba); 10] = [
        (l.nose_tip.pos, [255, 255, 255, 255]),
        (l.chin.pos, [255, 255, 255, 255]),
        (l.mouth_centre.pos, [255, 60, 60, 255]),
        (l.mouth_left.pos, [255, 60, 60, 255]),
        (l.mouth_right.pos, [255, 60, 60, 255]),
        (l.upper_lip.pos, [255, 160, 60, 255]),
        (l.lower_lip.pos, [255, 160, 60, 255]),
        (l.eye_left.pos, [60, 220, 255, 255]),
        (l.eye_right.pos, [60, 220, 255, 255]),
        (l.jaw_pivot.pos, [60, 255, 60, 255]),
    ];
    for (p, c) in marks {
        let q = view.project(p, CELL);
        sheet.dot(cx as f32 + q[0], cy as f32 + q[1], 2, c);
    }
}
