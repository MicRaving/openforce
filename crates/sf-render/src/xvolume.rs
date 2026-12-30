// SPDX-License-Identifier: GPL-3.0-or-later
//! **Light in the air** at Lighting Extreme (ours, owner 2026-12-08;
//! RENDER-01-R36-xlight36-2). Nothing here runs below Extreme.
//!
//! For each pixel of a 480 x 270 image the view ray is taken up to the solid scene:
//!
//! * **Beams and halos.** The [`MAX_LIGHTS`] strongest lights with a volume (`ClassedLight`)
//!   give what the ray crosses of them, in closed form (the integral of `1 / (r^2 + core^2)`
//!   along the ray, so nothing is marched and nothing bands), inside the light's radius. A tall
//!   effect's light is stretched upwards into a column.
//! * **Sun and moon shafts, in fog only.** [`STEPS`] samples of the wide shadow map along the
//!   last [`SHAFT_LENGTH`] units of the ray: air the sun reaches glows a little, air behind a
//!   crown or a wall does not.
//!
//! The curve's pass (`crate::xscreen`) adds the image to the linear picture before exposure.

/// The volume image, whatever the window's size.
pub const WIDTH: u32 = 480;
/// See [`WIDTH`].
pub const HEIGHT: u32 = 270;
/// The most lights that show in the air at once (ours).
pub const MAX_LIGHTS: usize = 16;
/// The shaft march's samples and its length along the ray, world units.
pub const STEPS: u32 = 16;
/// See [`STEPS`].
pub const SHAFT_LENGTH: f32 = 36.0;
/// A light's share in the air: a ray through its middle adds about pi times this of its colour
/// (ours).
pub const BEAM_GAIN: f32 = 0.07;
/// The sun's (and the moon's) share in fog-filled air (ours).
pub const SHAFT_GAIN: f32 = 0.14;
/// The volume's radius as a share of the light's reach on surfaces (ours).
pub const RADIUS_SHARE: f32 = 0.6;

/// The share of the weather's fog in a blend from `from` to `to` at eased share `t` (ours, lane
/// xlight62): the sun shafts' strength follows it, 0 on a clear day whatever the map's distance
/// fog, 1 in settled fog.
pub fn fog_weather_share(
    from: crate::weather::WeatherKind,
    to: crate::weather::WeatherKind,
    t: f32,
) -> f32 {
    let fog = |k: crate::weather::WeatherKind| {
        if k == crate::weather::WeatherKind::Fog {
            1.0
        } else {
            0.0
        }
    };
    let t = t.clamp(0.0, 1.0);
    fog(from) * (1.0 - t) + fog(to) * t
}

/// What the frame puts in the air.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Volume {
    /// The wide sun box's view-projection.
    pub light_vp: [[f32; 4]; 4],
    /// The eye (world).
    pub eye: [f32; 4],
    /// The fog curve, as the frame's `fog_a` and `fog_b`.
    pub fog_a: [f32; 4],
    pub fog_b: [f32; 4],
    /// Towards the sun (or the moon).
    pub sun_dir: [f32; 4],
    /// The sun's colour; `w` the shafts' strength (0 without fog or without sun shadows).
    pub sun: [f32; 4],
    /// `x`: how many of `lights` count.
    pub info: [f32; 4],
    /// Per light: position and radius, linear colour and upward stretch.
    pub lights: [[[f32; 4]; 2]; MAX_LIGHTS],
}

impl Default for Volume {
    fn default() -> Self {
        bytemuck::Zeroable::zeroed()
    }
}

/// A light that may show in the air.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AirLight {
    pub pos: [f32; 3],
    /// Its radius in the air, world units.
    pub radius: f32,
    /// Linear colour, its volume strength folded in.
    pub colour: [f32; 3],
    pub stretch: f32,
}

impl Volume {
    /// Take the [`MAX_LIGHTS`] of `lights` that matter most at `focus`.
    pub fn take_lights(&mut self, lights: &[AirLight], focus: crate::math::Vec3) {
        let rank = |l: &AirLight| {
            let d = (crate::math::Vec3::from_array(l.pos) - focus)
                .length()
                .max(6.0);
            crate::math::luminance(l.colour) * l.radius / (d * d)
        };
        let mut best: Vec<&AirLight> = lights
            .iter()
            .filter(|l| l.radius > 0.5 && crate::math::luminance(l.colour) > 0.005)
            .collect();
        best.sort_by(|a, b| {
            rank(b)
                .total_cmp(&rank(a))
                .then(a.pos[0].total_cmp(&b.pos[0]))
                .then(a.pos[2].total_cmp(&b.pos[2]))
        });
        let mut count = 0;
        for (slot, l) in self.lights.iter_mut().zip(best) {
            *slot = [
                [l.pos[0], l.pos[1], l.pos[2], l.radius],
                [l.colour[0], l.colour[1], l.colour[2], l.stretch.max(1.0)],
            ];
            count += 1;
        }
        self.info = [count as f32, 0.0, 0.0, 0.0];
    }
}

const WGSL: &str = r#"
struct Params {
    inv_view: mat4x4<f32>,
    prev: mat4x4<f32>,
    lens: vec4<f32>,
    shape: vec4<f32>,
    eye: vec4<f32>,
    time: vec4<f32>,
};
struct Light {
    at: vec4<f32>,
    colour: vec4<f32>,
};
struct Volume {
    light_vp: mat4x4<f32>,
    eye: vec4<f32>,
    fog_a: vec4<f32>,
    fog_b: vec4<f32>,
    sun_dir: vec4<f32>,
    sun: vec4<f32>,
    info: vec4<f32>,
    lights: array<Light, 16>,
};
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var t_depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> v: Volume;
@group(0) @binding(3) var t_shadow: texture_depth_2d;
@group(0) @binding(4) var s_shadow: sampler_comparison;
@group(0) @binding(5) var<storage, read_write> air: array<vec4<f32>>;

const W: i32 = 480;
const H: i32 = 270;

// The fog's own curve (`shaders.rs` `fog_visibility`).
fn visibility(dist: f32) -> f32 {
    let a = v.fog_a.x;
    let b = v.fog_a.y;
    let c = v.fog_a.z;
    let d = v.fog_a.w;
    let e = v.fog_b.x;
    var out: f32;
    if (dist < b) {
        out = 1.0 + (c - 1.0) * (dist - a) / max(b - a, 0.001);
    } else {
        out = c + (e - c) * (dist - b) / max(d - b, 0.001);
    }
    return clamp(out, 0.0, 1.0);
}

@compute @workgroup_size(8, 8)
fn cs_volume(@builtin(global_invocation_id) id: vec3<u32>) {
    let q = vec2<i32>(id.xy);
    if (q.x >= W || q.y >= H) {
        return;
    }
    let uv = (vec2<f32>(q) + vec2<f32>(0.5)) / vec2<f32>(f32(W), f32(H));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    // The depth at the pixel's middle, whatever the depth image's size (the screen image's 960 x
    // 540 or the drawn frame's own).
    let dims = vec2<f32>(textureDimensions(t_depth));
    let at = vec2<i32>((vec2<f32>(q) + vec2<f32>(0.5)) * dims / vec2<f32>(f32(W), f32(H)));
    let d = textureLoad(t_depth, at, 0);
    let near = p.lens.x;
    let far = p.lens.y;
    var z = near * far / max(far - d * (far - near), 1e-6);
    z = min(z, 260.0);
    // The ray by view depth: eye + ray * t, t in 0..z.
    let ray = (p.inv_view * vec4<f32>(ndc.x * p.lens.w / p.lens.z, ndc.y / p.lens.z, 1.0, 0.0)).xyz;
    let pace = length(ray);
    var sum = vec3<f32>(0.0);
    let count = u32(v.info.x);
    for (var i = 0u; i < count; i = i + 1u) {
        let l = v.lights[i];
        let squash = vec3<f32>(1.0, 1.0 / l.colour.w, 1.0);
        let a = (v.eye.xyz - l.at.xyz) * squash;
        let b = ray * squash;
        let bb = dot(b, b);
        let ab = dot(a, b);
        let aa = dot(a, a);
        let r2 = l.at.w * l.at.w;
        let h2 = max(aa - ab * ab / bb, 0.0);
        if (h2 >= r2) {
            continue;
        }
        let half = sqrt((r2 - h2) / bb);
        let middle = -ab / bb;
        let t0 = max(middle - half, 0.0);
        let t1 = min(middle + half, z);
        if (t1 <= t0) {
            continue;
        }
        let core = 0.1 * l.at.w + 0.25;
        let s = sqrt(max(bb * (aa + core * core) - ab * ab, 1e-6));
        let integral = (atan((bb * t1 + ab) / s) - atan((bb * t0 + ab) / s)) / s;
        let window = 1.0 - h2 / r2;
        sum = sum + l.colour.rgb * (integral * pace * core * window * window * BEAM_GAIN);
    }
    if (v.sun.w > 0.0) {
        let start = max(z - SHAFT_LENGTH / pace, 0.0);
        let step = (z - start) / f32(STEPS);
        let jitter = fract(52.9829189 * fract(dot(vec2<f32>(q), vec2<f32>(0.06711056, 0.00583715))));
        var lit = 0.0;
        for (var k = 0u; k < STEPS; k = k + 1u) {
            let t = start + (f32(k) + jitter) * step;
            let at = v.light_vp * vec4<f32>(v.eye.xyz + ray * t, 1.0);
            let n = at.xyz / at.w;
            let m = vec2<f32>(n.x * 0.5 + 0.5, 0.5 - n.y * 0.5);
            var open = 1.0;
            if (m.x > 0.0 && m.x < 1.0 && m.y > 0.0 && m.y < 1.0 && n.z < 1.0) {
                open = textureSampleCompareLevel(t_shadow, s_shadow, m, n.z - 0.0005);
            }
            lit = lit + open;
        }
        // Towards the light the haze scatters more (Henyey-Greenstein, g = 0.4, 1 at a side).
        let towards = dot(ray / pace, v.sun_dir.xyz);
        let phase = pow(1.16 / max(1.16 - 0.8 * towards, 0.1), 1.5);
        let haze = 0.25 + (1.0 - visibility(z * pace));
        sum = sum + v.sun.rgb * (lit / f32(STEPS) * haze * phase * v.sun.w);
    }
    air[q.y * W + q.x] = vec4<f32>(sum, 0.0);
}
"#;

/// The shader with the Rust constants in.
pub fn source() -> String {
    format!(
        "const BEAM_GAIN: f32 = {BEAM_GAIN:?};\nconst STEPS: u32 = {STEPS}u;\nconst SHAFT_LENGTH: f32 = {SHAFT_LENGTH:?};\n{WGSL}"
    )
}

/// [`source`] reading a multisampled depth (the drawn frame's, its first sample; lane xlight62).
pub fn source_multisampled() -> String {
    source().replace(
        "var t_depth: texture_depth_2d;",
        "var t_depth: texture_depth_multisampled_2d;",
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_volume_shader_is_valid() {
        let multisampled = source_multisampled();
        assert!(multisampled.contains("texture_depth_multisampled_2d"));
        for source in [source(), multisampled] {
            let module = naga::front::wgsl::parse_str(&source).unwrap();
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap();
        }
        assert_eq!(std::mem::size_of::<Volume>(), 64 + 6 * 16 + MAX_LIGHTS * 32);
    }

    /// Lane xlight62: the sun shafts follow the weather's fog, not the map's distance fog (on
    /// in clear weather too): none on a clear day, all in settled fog, and a blend's share.
    #[test]
    fn the_shafts_follow_the_weathers_fog() {
        use crate::weather::WeatherKind as W;
        assert_eq!(fog_weather_share(W::Clear, W::Clear, 1.0), 0.0);
        assert_eq!(fog_weather_share(W::Fog, W::Fog, 1.0), 1.0);
        assert_eq!(fog_weather_share(W::Clear, W::Fog, 0.25), 0.25);
        assert_eq!(fog_weather_share(W::Fog, W::Clear, 0.25), 0.75);
        assert_eq!(fog_weather_share(W::Clear, W::Fog, 7.0), 1.0);
    }

    #[test]
    fn the_nearest_strong_lights_are_taken() {
        let light = |x: f32, v: f32| AirLight {
            pos: [x, 2.0, 0.0],
            radius: 8.0,
            colour: [v; 3],
            stretch: 1.0,
        };
        let mut many: Vec<AirLight> = (0..40).map(|i| light(10.0 * i as f32, 1.0)).collect();
        many.push(light(5.0, 0.0));
        let mut volume = Volume::default();
        volume.take_lights(&many, crate::math::Vec3::new(0.0, 0.0, 0.0));
        assert_eq!(volume.info[0], MAX_LIGHTS as f32);
        assert_eq!(volume.lights[0][0][0], 0.0);
        assert!(volume.lights.iter().all(|l| l[0][0] < 200.0));
    }
}
