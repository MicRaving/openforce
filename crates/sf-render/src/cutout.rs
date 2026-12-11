// SPDX-License-Identifier: GPL-3.0-or-later
//! The magnified outline of a cut-out (ours, `docs/spec/RENDER-05-WORLD.md`,
//! RENDER-05-4): leaves, grass, hair, fences and banners seen closer than their
//! texels.
//!
//! The engine draws every texel with any alpha (`GREATER 0`, RENDER-01-03). Filtered, that set is
//! the union of the squares round every drawn texel, so a magnified outline is stairs whatever the
//! texture's size. HD copies, and in the Modern light every cut-out, are drawn smooth: the shader
//! (`shaders.rs`, `cutout_field`) blends the 36 nearest texels' drawn/not-drawn with a kernel six
//! texels wide and cuts the blend at [`OUTLINE_LEVEL`]; texels that are one thin (stalks, hairs,
//! and gaps between them) count again with a narrower kernel, so they stay.
//!
//! The texels are those of the **shipped mask**: an HD copy of a cut-out carries the shipped mask
//! on the shipped grid (ASSETS-02-CR4), so its outline is read from the mip level whose texel is
//! one shipped texel ([`outline_level`]). The level comes from the shipped texture's width, noted
//! when the HD copy loads ([`note_shipped_width`]); a texture without a note is its own mask.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Where the blended field is cut. With [`OUTLINE_STALK`] and [`OUTLINE_GAP`] measured on the
/// shipped leaves, ferns, grass, trees, hair and flags: the drawn area is the texels' own within 0 to
/// 3 % by kind (the filtered engine test draws 1 to 30 % more).
pub const OUTLINE_LEVEL: f32 = 0.47;
/// How often a drawn texel that is one thin counts again: a one-texel line keeps a blend of at
/// least 0.57 along a diagonal and 0.8 along a row, so it never breaks; a lone texel (0.44) goes.
pub const OUTLINE_STALK: f32 = 0.6;
/// How often a gap one texel thin counts again: a gap along a row stays open as a hairline (0.38),
/// a lone empty texel closes (0.69), as the filtered engine test closes both.
pub const OUTLINE_GAP: f32 = 0.3;

/// The pixels one mask texel covers (along the more minified axis) below which the plain test draws
/// alone, and above which the smooth outline draws alone; between them the two coverages are mixed.
/// The kernel is six texels wide, so one read a texel still follows the outline.
pub const MAGNIFIED: (f32, f32) = (0.8, 1.3);

/// 0 the light decides, 1 off, 2 on.
static OVERRIDE: AtomicU8 = AtomicU8::new(0);

/// Switch the smooth outline on (for all) or off whatever the light says (`None`: the light
/// decides): the captures' before and after.
pub fn set_smooth(on: Option<bool>) {
    OVERRIDE.store(on.map_or(0, |on| 1 + u8::from(on)), Ordering::Relaxed);
}

/// Which cut-outs this frame draws with the smooth outline: 0 none, 1 the HD copies (those with an
/// [`outline_level`]), 2 all. The Modern light (the settings' Moderate and High lighting) takes
/// all; the Classic and the original light the HD copies only, so a shipped texture there keeps
/// the engine's own test. `OPENFORCE_CUTOUT_EDGE=0` turns it off for a whole run (a measuring aid).
pub fn smooth() -> u8 {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    if !*ALLOWED.get_or_init(|| std::env::var("OPENFORCE_CUTOUT_EDGE").ok().as_deref() != Some("0"))
    {
        return 0;
    }
    match OVERRIDE.load(Ordering::Relaxed) {
        1 => 0,
        2 => 2,
        _ if crate::lighting::lighting_mode() == crate::lighting::LightingMode::Modern => 2,
        _ => 1,
    }
}

/// [`smooth`] as the shader reads it (`fog_b.z`): negative when the HD copies of black sheets keep
/// their coverage rule.
pub fn frame_word() -> f32 {
    let mode = f32::from(smooth());
    if SHEETS.load(Ordering::Relaxed) {
        mode
    } else {
        -mode
    }
}

/// Whether the HD copies of black sheets (RENDER-01-07: the firs, thorn bushes and dead trees, whose
/// HD masks are 1-bit) take the smooth outline too, where HD copies take it. Off is a capture's
/// switch: they then keep their coverage rule (r64, made for the shipped soft rims).
static SHEETS: AtomicBool = AtomicBool::new(true);

/// Set [`SHEETS`].
pub fn set_smooth_sheets(on: bool) {
    SHEETS.store(on, Ordering::Relaxed);
}

fn widths() -> &'static Mutex<HashMap<String, u32>> {
    static WIDTHS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    WIDTHS.get_or_init(Mutex::default)
}

/// A texture's key: its file stem in lower case, so the `.dds` and the `.ktx2` of one picture are
/// the same.
fn key(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.rsplit_once('.')
        .map_or(file, |(stem, _)| stem)
        .to_ascii_lowercase()
}

/// Note the width of the shipped texture an HD copy stands for.
pub fn note_shipped_width(name: &str, width: u32) {
    if width > 0 {
        widths()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key(name), width);
    }
}

/// Whether the shipped width of `name` is already noted.
pub fn shipped_width_known(name: &str) -> bool {
    widths()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&key(name))
}

/// The mip level of the texture `name`, `width` texels wide, whose texel is one texel of the
/// shipped mask: 0 without a note, for the shipped size itself and for a width that is no whole
/// power of two of it.
pub fn outline_level(name: &str, width: u32) -> u32 {
    let shipped = widths()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key(name))
        .copied();
    match shipped {
        Some(w)
            if w > 0 && width > w && width.is_multiple_of(w) && (width / w).is_power_of_two() =>
        {
            (width / w).trailing_zeros()
        }
        _ => 0,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::gpu::{GpuContext, GpuRenderer};
    use crate::math::{Mat4, Vec3};
    use crate::scene::{
        Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, TexturePixels, Vertex,
    };

    #[test]
    fn an_hd_copy_reads_the_outline_at_the_shipped_texel() {
        assert_eq!(outline_level("cutout_test_leaf.dds", 512), 0, "no note");
        note_shipped_width("cutout_test_leaf.dds", 256);
        assert_eq!(outline_level("CUTOUT_TEST_LEAF.ktx2", 512), 1);
        assert_eq!(outline_level("texture/cutout_test_leaf.dds", 1024), 2);
        assert_eq!(
            outline_level("cutout_test_leaf", 256),
            0,
            "the shipped size"
        );
        assert_eq!(outline_level("cutout_test_leaf", 768), 0, "no power of two");
    }

    /// The mask's side in texels, the pixels a texel covers, the frame's side.
    const TEXELS: usize = 64;
    const SCALE: usize = 8;
    const SIDE: usize = TEXELS * SCALE;

    /// The share of each pixel the mask covers, drawn by the real shader on a square that fills
    /// the frame, `copy` texels of the drawn texture to a mask texel (2: an HD copy of the mask on
    /// its grid). `None` without an adapter or four samples.
    fn drawn(
        context: &GpuContext,
        mask: &dyn Fn(usize, usize) -> bool,
        copy: usize,
        smooth: bool,
    ) -> Vec<f32> {
        let side = TEXELS * copy;
        let name = format!("cutout_test_mask{copy}.dds");
        note_shipped_width(&name, TEXELS as u32);
        let pixels: Vec<u8> = (0..side * side)
            .flat_map(|i| {
                let a = if mask(i % side / copy, i / side / copy) {
                    255
                } else {
                    0
                };
                [255, 255, 255, a]
            })
            .collect();
        let vertex = |x: f32, y: f32| Vertex {
            position: [x, y, 0.0],
            normal: [0.0, 1.0, 0.0],
            uv: [1.0 - x, 1.0 - y],
        };
        let mesh = Mesh {
            name: "card".into(),
            vertices: vec![
                vertex(0.0, 0.0),
                vertex(1.0, 0.0),
                vertex(1.0, 1.0),
                vertex(0.0, 1.0),
            ],
            indices: vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2],
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 12,
                material: 0,
            }],
            skin: None,
        };
        let mut scene = Scene::empty();
        let mut material = Material::flat(Some("card".into()), [1.0; 4]);
        material.texture = Some(0);
        let mesh = scene.add_model(
            mesh,
            vec![material],
            vec![TextureData {
                name,
                width: side as u32,
                height: side as u32,
                pixels: TexturePixels::rgba(pixels),
                verdicts: None,
            }],
        );
        scene.push_node(Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: "card".into(),
            skinned: false,
        });
        let distance = 0.5 / (crate::camera::DEFAULT_FOV_Y_DEGREES.to_radians() * 0.5).tan();
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = GpuRenderer::new(context, &scene, format).unwrap();
        renderer.set_camera(
            crate::camera::Camera::look_at(
                Vec3::new(0.5, 0.5, distance),
                Vec3::new(0.5, 0.5, 0.0),
                Vec3::Y,
            )
            .with_clip(0.05, 100.0),
        );
        set_smooth(Some(smooth));
        let frame = renderer.render_offscreen(
            &context.device,
            &context.queue,
            &scene,
            SIDE as u32,
            SIDE as u32,
            format,
        );
        set_smooth(None);
        let frame = frame.unwrap();
        if let Some(dir) = std::env::var_os("CUTOUT_EDGE_DUMP") {
            let n = DUMPED.fetch_add(1, Ordering::Relaxed);
            let file = format!(
                "mask{n}_x{copy}_{}.png",
                if smooth { "smooth" } else { "plain" }
            );
            crate::write_png(&std::path::Path::new(&dir).join(file), &frame).unwrap();
        }
        // The resolve averages the samples' linear light.
        let light = |i: usize| {
            let v = |c: usize| (f32::from(frame.rgba8[i * 4 + c]) / 255.0).powf(2.2);
            v(0) + v(1) + v(2)
        };
        let (solid, empty) = (
            (0..SIDE * SIDE).map(light).fold(f32::MIN, f32::max),
            (0..SIDE * SIDE).map(light).fold(f32::MAX, f32::min),
        );
        assert!(solid - empty > 0.05, "the card shows ({empty}..{solid})");
        (0..SIDE * SIDE)
            .map(|i| (light(i) - empty) / (solid - empty))
            .collect()
    }

    static DUMPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// What a picture of a diagonal measures: the largest distance from the ideal line in texels
    /// and the longest run of columns on one pixel row.
    fn diagonal(cover: &[f32], slope: f32) -> (f32, usize) {
        let (mut worst, mut run, mut longest, mut last) = (0.0f32, 0usize, 0usize, i64::MIN);
        for x in SIDE / 4..SIDE * 3 / 4 {
            // Empty above the edge, solid below it: the empty share of the column is its height.
            // (The border rows are left out: the texture repeats there.)
            let y: f32 = 16.0
                + (16..SIDE - 16)
                    .map(|y| 1.0 - cover[y * SIDE + x])
                    .sum::<f32>();
            let at = (x as f32 + 0.5) / SCALE as f32;
            let ideal = TEXELS as f32 / 2.0 + (at - TEXELS as f32 / 2.0) * slope;
            let off = (y / SCALE as f32 - ideal) / (1.0 + slope * slope).sqrt();
            worst = worst.max(off.abs());
            let row = y.round() as i64;
            run = if row == last { run + 1 } else { 1 };
            longest = longest.max(run);
            last = row;
        }
        (worst, longest)
    }

    /// What a picture of a disc measures: the largest distance from the ideal circle in texels and
    /// its area against the ideal one.
    fn disc(cover: &[f32], radius: f32) -> (f32, f32) {
        let mut worst = 0.0f32;
        for row in 0..SIDE {
            let y = (row as f32 + 0.5) / SCALE as f32 - TEXELS as f32 / 2.0;
            if y.abs() > radius * 0.7 {
                continue;
            }
            let half = (radius * radius - y * y).sqrt();
            for side in [0..SIDE / 2, SIDE / 2..SIDE] {
                let extent: f32 = side.map(|x| cover[row * SIDE + x]).sum();
                // Across the circle's own slope there.
                worst = worst.max((extent / SCALE as f32 - half).abs() * half / radius);
            }
        }
        let area: f32 = cover.iter().sum::<f32>() / (SCALE * SCALE) as f32;
        (worst, area / (std::f32::consts::PI * radius * radius))
    }

    /// Whether the drawn pixels join the two ends of a line.
    fn joined(cover: &[f32], from: (usize, usize), to: (usize, usize)) -> bool {
        let at = |(x, y): (usize, usize)| (y * SCALE + SCALE / 2) * SIDE + x * SCALE + SCALE / 2;
        let (start, end) = (at(from), at(to));
        let mut seen = vec![false; SIDE * SIDE];
        let mut open = vec![start];
        while let Some(i) = open.pop() {
            if std::mem::replace(&mut seen[i], true) || cover[i] < 0.4 {
                continue;
            }
            if i == end {
                return true;
            }
            let (x, y) = (i % SIDE, i / SIDE);
            if x > 0 {
                open.push(i - 1);
            }
            if x + 1 < SIDE {
                open.push(i + 1);
            }
            if y > 0 {
                open.push(i - SIDE);
            }
            if y + 1 < SIDE {
                open.push(i + SIDE);
            }
        }
        false
    }

    /// Owner 2026-11-30 ("blocky leafs"): magnified eight times, a cut-out's outline is a smooth
    /// line, not stairs of mask texels, for the shipped picture and for an HD copy whose mask is
    /// on the shipped grid; the plain test fails every measure.
    #[test]
    fn a_magnified_cut_out_has_a_smooth_outline() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let centre = TEXELS as f32 / 2.0;
        let texel = |v: usize| v as f32 + 0.5 - centre;
        let slope = 0.6f32;
        let line = |x: usize, y: usize| texel(y) > texel(x) * slope;
        let radius = 20.3f32;
        let round = |x: usize, y: usize| texel(x).hypot(texel(y)) < radius;
        // A one-texel line from (8, 12) to (56, 40), one texel a column.
        let stalk = |x: usize, y: usize| {
            (8..=56).contains(&x) && y == (12.0 + (x as f32 - 8.0) * 28.0 / 48.0).round() as usize
        };
        let ends = ((8, 12), (56, 40));
        for copy in [1, 2] {
            let (off, run) = diagonal(&drawn(&context, &line, copy, true), slope);
            let (round_off, area) = disc(&drawn(&context, &round, copy, true), radius);
            let stalk_whole = joined(&drawn(&context, &stalk, copy, true), ends.0, ends.1);
            let (plain_off, plain_run) = diagonal(&drawn(&context, &line, copy, false), slope);
            let (plain_round, plain_area) = disc(&drawn(&context, &round, copy, false), radius);
            println!(
                "x{copy}: diagonal off {off:.3} texel, run {run}; disc off {round_off:.3}, area \
                 {area:.4}; stalk whole {stalk_whole}; plain: {plain_off:.3}, {plain_run}; \
                 {plain_round:.3}, {plain_area:.4}"
            );
            assert!(off < 0.35, "x{copy}: {off} texels off the line");
            // The slope alone gives runs of two columns on one row.
            assert!(run <= 4, "x{copy}: a run of {run} pixels");
            assert!(
                round_off < 0.35,
                "x{copy}: {round_off} texels off the circle"
            );
            assert!((area - 1.0).abs() < 0.03, "x{copy}: the area is {area}");
            assert!(stalk_whole, "x{copy}: the one-texel line broke");
            assert!(
                plain_off > 0.35 && plain_run > 4,
                "x{copy}: the plain test is not stairs"
            );
        }
    }
}
