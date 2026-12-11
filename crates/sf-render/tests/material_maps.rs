// SPDX-License-Identifier: GPL-3.0-or-later
//! A material's own specular term and tangent-space normal map (RENDER-01-R28-matlook-1/2, the
//! SF2 request of 2026-12-05: "image lacks depth"). Both are ours — SF1's engine has neither —
//! so the first claim is that **an unset field changes nothing**: a scene with no term must draw
//! the same bytes as one that names a term that draws nothing, and both must be the frame the
//! renderer drew before the fields existed (the golden scenarios prove *that* against `main`;
//! here the off switch is the control).
//!
//! The positive claims: a specular term puts a highlight on a face the sun grazes and the term is
//! capped; a normal map bends the lit result towards its own normal (a +x tilt lights differently
//! under a sun in +x). They are pixel tests on the real offscreen path and skip without an
//! adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{
    Material, Mesh, Node, NodeKind, Scene, Specular, SubMeshRange, TextureData, TexturePixels,
    Vertex,
};
use sf_render::SceneLight;

const WIDTH: u32 = 256;
const HEIGHT: u32 = 192;

/// A flat quad in the x/z plane at `y = 0`, normal +y, uv the world x/z (so a normal map tiles
/// as a still picture across it).
fn quad() -> Mesh {
    let corners = [(-8.0, -8.0), (8.0, -8.0), (8.0, 8.0), (-8.0, 8.0)];
    Mesh {
        name: "floor".to_string(),
        vertices: corners
            .iter()
            .map(|&(x, z)| Vertex {
                position: [x, 0.0, z],
                normal: [0.0, 1.0, 0.0],
                uv: [x / 8.0 * 0.5 + 0.5, z / 8.0 * 0.5 + 0.5],
            })
            .collect(),
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: 6,
            material: 0,
        }],
        skin: None,
    }
}

/// A white 2x2 picture, so the quad's diffuse texel is a known constant.
fn white() -> TextureData {
    let px: Vec<u8> = (0..4).flat_map(|_| [255u8, 255, 255, 255]).collect();
    TextureData {
        name: "white".to_string(),
        width: 2,
        height: 2,
        pixels: TexturePixels::rgba(px),
        verdicts: None,
    }
}

/// A flat normal map of `width` x `height` texels whose every texel is `(x, y)` in `0..255`:
/// 128 is the neutral 0, and `218` is about +0.7 (a 45 degree tilt).
fn flat_normal(width: u32, height: u32, x: u8, y: u8) -> TextureData {
    let px: Vec<u8> = (0..width * height).flat_map(|_| [x, y, 0u8, 255]).collect();
    TextureData {
        name: "normal".to_string(),
        width,
        height,
        pixels: TexturePixels::rgba(px),
        verdicts: None,
    }
}

/// A white specular tint map (the `spcl` RGB's stand-in).
fn scene(material: Material) -> Scene {
    let mut scene = Scene::empty();
    scene.camera = sf_render::CameraSpec::named(
        "material maps",
        sf_render::Camera::look_at(Vec3::new(0.0, 9.0, -9.0), Vec3::ZERO, Vec3::Y)
            .with_clip(0.2, 500.0),
    );
    scene.textures.push(white());
    scene.materials.push(material);
    scene.meshes.push(quad().into());
    scene.nodes.push(Node {
        mesh: 0,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: "floor".to_string(),
        skinned: false,
    });
    // A sun well off the normal, so the highlight and the normal map both show: 45 degrees up,
    // from +x.
    let mut light = SceneLight::neutral();
    light.sun_dir = Vec3::new(1.0, 1.0, 0.0).normalize_or(Vec3::Y).to_array();
    light.ambient = [0.05; 3];
    light.directed = [0.95; 3];
    light.shadows = false;
    light.fog_curve = None;
    scene.light = Some(light);
    scene
}

/// The plain material: the white picture, no specular, no normal map.
fn plain() -> Material {
    let mut m = Material::flat(Some("plain".to_string()), [1.0; 4]);
    m.texture = Some(0);
    m
}

fn frame(context: &GpuContext, scene: &Scene) -> Frame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    renderer
        .render_offscreen(
            &context.device,
            &context.queue,
            scene,
            WIDTH,
            HEIGHT,
            format,
        )
        .unwrap()
}

/// The mean luminance of the pixels the quad covers (the lower two thirds of the frame, where the
/// floor is; the sky occupies the top).
fn floor_luma(frame: &Frame) -> f64 {
    let mut sum = 0u64;
    let mut n = 0u64;
    for y in frame.height / 2..frame.height {
        for x in 0..frame.width {
            let i = ((y * frame.width + x) * 4) as usize;
            sum += u64::from(frame.rgba8[i])
                + u64::from(frame.rgba8[i + 1])
                + u64::from(frame.rgba8[i + 2]);
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    sum as f64 / (n as f64 * 3.0)
}

#[test]
fn an_unset_specular_and_normal_map_change_no_byte() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    // The plain material, then the same with a term and a map that draw nothing: an exponent 0,
    // a strength 0, a normal strength 0. The frame must be byte for byte the same, which is what
    // "unset = today's draw" means for a caller that names the fields.
    let base = frame(&context, &scene(plain()));

    let mut off = plain();
    off.specular = Some(Specular::new(None, 0.0, 1.0));
    off.normal_map = Some(0);
    off.normal_strength = 0.0;
    let switched_off = frame(&context, &scene(off));

    assert_eq!(
        base.rgba8, switched_off.rgba8,
        "a term and a map that draw nothing changed the frame"
    );
}

#[test]
fn a_specular_term_lifts_the_floor_and_is_capped() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let plain_frame = frame(&context, &scene(plain()));
    let mut glossy = plain();
    glossy.specular = Some(Specular::new(Some(0), 16.0, 0.8));
    let glossy_frame = frame(&context, &scene(glossy));
    let (base, lit) = (floor_luma(&plain_frame), floor_luma(&glossy_frame));
    println!("specular: floor luma {base:.2} -> {lit:.2}");
    assert!(
        lit > base + 2.0,
        "the specular term did not lift the floor: {base:.2} -> {lit:.2}"
    );
    // The cap: a strength of 1 over a white map must not clip the whole floor to white. The
    // brightest pixel stays below the display's top (255) by the cap's own margin.
    let mut hot = plain();
    hot.specular = Some(Specular::new(Some(0), 400.0, 1.0));
    let hot = frame(&context, &scene(hot));
    let brightest = hot
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]))
        .max()
        .unwrap_or(0);
    println!("specular cap: brightest sum {brightest} of 765");
    assert!(
        brightest < 765,
        "the specular term blew the whole frame to white"
    );
}

#[test]
fn a_normal_map_bends_the_lit_result() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let plain_frame = frame(&context, &scene(plain()));
    // A map that tilts the normal to +x: 218 is about +0.71, 128 is 0. The sun is in +x, so a
    // face tilted towards it takes more light than the flat +y face (which faces the sun at 45
    // degrees).
    let mut tilted = plain();
    tilted.normal_map = Some(1);
    tilted.normal_strength = 1.0;
    let mut tilted_scene = scene(tilted);
    tilted_scene.textures.push(flat_normal(4, 4, 218, 128));
    let tilted_frame = frame(&context, &tilted_scene);
    // The control: the same map bound at strength 0 draws the plain frame.
    let mut neutral = plain();
    neutral.normal_map = Some(1);
    neutral.normal_strength = 0.0;
    let mut neutral_scene = scene(neutral);
    neutral_scene.textures.push(flat_normal(4, 4, 218, 128));
    let neutral_frame = frame(&context, &neutral_scene);
    assert_eq!(
        plain_frame.rgba8, neutral_frame.rgba8,
        "a normal map at strength 0 changed the frame"
    );

    let (base, bent) = (floor_luma(&plain_frame), floor_luma(&tilted_frame));
    println!("normal map: floor luma {base:.2} -> {bent:.2}");
    assert!(
        (bent - base).abs() > 1.0,
        "the normal map did not change the lit result: {base:.2} -> {bent:.2}"
    );
}

/// The map's own packing: `packed_normal_map` moves the two channels a packed DXT5 normal map
/// keeps (x in alpha, y in green) to the layout the shader reads (x in red, y in green).
#[test]
fn the_packed_normal_map_moves_x_and_y_to_red_and_green() {
    let texels = [200u8, 60, 0, 130]; // r, g, b, a
    let image = sf_image::DecodedImage {
        format: sf_image::PixelFormat::Masked { bits: 32 },
        width: 1,
        height: 1,
        mip_levels: 1,
        faces: 1,
        pixels: texels.to_vec(),
        raw: Vec::new(),
    };
    // SF2's `<stem>_n.dds`: x alpha, y green. A 1x1 picture is below a 4x4 block, so it keeps the
    // RGBA8 layout of the channels (x red, y green).
    let sf2 = TextureData::packed_normal_map("n", &image, 3, 1).unwrap();
    assert_eq!(sf2.rgba8().unwrap(), &[130, 60, 0, 255]);
    // A conventional RGB map: x red, y green.
    let rgb = TextureData::packed_normal_map("n", &image, 0, 1).unwrap();
    assert_eq!(rgb.rgba8().unwrap(), &[200, 60, 0, 255]);
}

/// A `side`x`side` packed picture whose x axis (alpha) and y axis (green) follow different
/// gradients, so the BC5 round trip can be measured on both channels.
fn packed_normal_picture(side: u32) -> sf_image::DecodedImage {
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for i in 0..side * side {
        let x = 40 + (i % side) as u8 * (200 / side as u8).max(1);
        let y = 40 + (i / side) as u8 * (200 / side as u8).max(1);
        // r, g, b, a: SF2's map carries x in alpha and y in green.
        pixels.extend_from_slice(&[128, y, 128, x]);
    }
    sf_image::DecodedImage {
        format: sf_image::PixelFormat::Masked { bits: 32 },
        width: side,
        height: side,
        mip_levels: 1,
        faces: 1,
        pixels,
        raw: Vec::new(),
    }
}

/// `packed_normal_map` of a whole-block picture is **BC5** (RENDER-01-R28-normbc5-1): two channels,
/// a quarter of the RGBA8 bytes, x in red and y in green, alpha opaque. The texels decode back to
/// the axis values within a stated error, and the mip chain stops at the last whole 4x4 block.
#[test]
fn a_whole_block_packed_normal_map_is_bc5_with_x_red_y_green() {
    let side = 64u32;
    let image = packed_normal_picture(side);
    let map = TextureData::packed_normal_map("n", &image, 3, 1).unwrap();
    // The form: BC5 blocks, its chain cut at the last level with a whole block.
    assert_eq!(map.pixel_format(), Some(sf_image::PixelFormat::Bc5));
    // BC5 is 16 bytes a 4x4 block (two BC4 channel blocks); the whole chain is a third of the
    // RGBA8 chain's 21,845 bytes.
    assert_eq!(
        map.bytes(),
        5456,
        "two channels of the whole chain, 16 bytes a block"
    );
    assert!(
        map.bytes() < (side * side * 4) as usize / 3,
        "BC5 must be well under the RGBA8 mip-0 size"
    );
    assert_eq!(
        map.bytes() / 16,
        16 * 16 + 8 * 8 + 4 * 4 + 2 * 2 + 1,
        "one block for every 4x4 of every level"
    );
    let TexturePixels::Blocks(blocks) = &map.pixels else {
        panic!("a whole-block map must be blocks, not RGBA8");
    };
    assert_eq!(blocks.format, sf_image::PixelFormat::Bc5);
    assert!(
        blocks.alpha.is_fully_opaque(),
        "a vector map is not a cut-out"
    );
    // 64, 32, 16, 8, 4: the chain stops at 4x4 (a block below it cannot be written).
    let sides: Vec<u32> = blocks.levels.iter().map(|l| l.width).collect();
    assert_eq!(sides, [64, 32, 16, 8, 4]);

    // The round trip: x on red, y on green, blue 0, alpha opaque; each axis within 8/255 of the
    // packed byte (the BC4 endpoints quantise to 4 bits of range).
    let decoded = blocks.decode_mip0().unwrap();
    let mut worst = 0i32;
    for (texel, source) in decoded
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(image.pixels.as_chunks::<4>().0)
    {
        assert_eq!(texel[2], 0, "blue is not read");
        assert_eq!(texel[3], 255, "alpha is opaque");
        worst = worst
            .max((i32::from(texel[0]) - i32::from(source[3])).abs())
            .max((i32::from(texel[1]) - i32::from(source[1])).abs());
    }
    assert!(worst <= 8, "BC5 axis error {worst}/255");
}

/// The normal map at whole-block size draws **as the RGBA8 layout did**: the BC5 map and the RGBA8
/// map of the same packed picture give the same frame (within BC5's own quantisation), so the
/// compression is a size change, not a look. The z is rebuilt from the two channels either way.
#[test]
fn a_bc5_normal_map_draws_as_the_rgba8_one() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    // A 64x64 picture of a real tilt: x follows a gradient (alpha), y is neutral (green).
    let side = 64u32;
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for i in 0..side * side {
        let x = 128 + i32::from((i % side) as u8) * 2 - 32;
        pixels.extend_from_slice(&[128, 128, 0, x.clamp(0, 255) as u8]);
    }
    let image = sf_image::DecodedImage {
        format: sf_image::PixelFormat::Masked { bits: 32 },
        width: side,
        height: side,
        mip_levels: 1,
        faces: 1,
        pixels: pixels.clone(),
        raw: Vec::new(),
    };
    let bc5 = TextureData::packed_normal_map("normal", &image, 3, 1).unwrap();
    assert_eq!(bc5.pixel_format(), Some(sf_image::PixelFormat::Bc5));
    // The same layout as RGBA8, the form the map was uploaded in before: x red, y green, alpha
    // opaque (the shader reads `.rg`, so B is not read either way).
    let rgba8 = TextureData {
        name: "normal".to_string(),
        width: side,
        height: side,
        pixels: TexturePixels::rgba(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|t| {
                    let [_, g, _, a] = *t;
                    [a, g, 0, 255]
                })
                .collect(),
        ),
        verdicts: None,
    };

    let render = |map: TextureData| {
        let mut material = plain();
        material.normal_map = Some(1);
        material.normal_strength = 1.0;
        let mut scene = scene(material);
        scene.textures.push(map);
        frame(&context, &scene)
    };
    let from_bc5 = render(bc5);
    let from_rgba8 = render(rgba8);

    // The difference is BC5's own quantisation, not a new look: no pixel moves by more than a
    // few steps (the encoder's endpoints are the block's extremes, so the tilt is kept).
    let worst = from_bc5
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(from_rgba8.rgba8.as_chunks::<4>().0)
        .flat_map(|(a, b)| {
            [
                a[0].abs_diff(b[0]),
                a[1].abs_diff(b[1]),
                a[2].abs_diff(b[2]),
            ]
        })
        .max()
        .unwrap_or(0);
    let changed = from_bc5
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(from_rgba8.rgba8.as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count();
    let total = from_bc5.rgba8.len() / 4;
    println!("bc5 vs rgba8: {changed} of {total} pixels differ, worst channel {worst}/255");
    assert!(
        changed * 4 < total,
        "BC5 changed too many pixels: {changed} of {total}"
    );
    assert!(worst <= 8, "BC5 pixels move by more than 8/255: {worst}");
}
