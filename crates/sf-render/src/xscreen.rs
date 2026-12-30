// SPDX-License-Identifier: GPL-3.0-or-later
//! Lighting Extreme's screen-space parts (ours, owner 2026-12-08; `docs/spec/RENDER-01.md`
//! RENDER-01-R35-xlight35-3..5). Nothing here runs below Extreme.
//!
//! * **Ambient occlusion**: ground-truth ambient occlusion (Jimenez, Wu, Pesce, Jarabo,
//!   *Practical Realtime Strategies for Accurate Indirect Occlusion*, SIGGRAPH 2016) from a
//!   depth image of the solid scene, terrain and figures included, [`WIDTH`] x [`HEIGHT`].
//! * **One bounce of indirect light**: the same depth image and the last frame's lit opaque
//!   surfaces (kept before anything blended is drawn, [`Screen::keep`]), gathered over a few units round each point (screen space), so lit ground warms the walls
//!   and figures beside it.
//! * **Eye adaptation and the tone curve**: the exposure follows the picture's log-average
//!   luminance slowly and within bounds, and Uchimura's curve (H. Uchimura, *HDR theory and
//!   practice*, CEDEC 2017: linear in the middle, a soft shoulder) rolls the highlights off.
//!
//! The occlusion and the indirect light go into a storage buffer the Extreme world shaders read
//! (no sampled-texture place: the terrain's and the water's layouts have none to spare). The
//! bounce, the adaptation and the curve need the window's linear `Rgba16Float` picture; without
//! it only the occlusion draws.

use crate::math::Vec3;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// The side of the depth, occlusion and bounce images, whatever the window's size.
pub const WIDTH: u32 = 960;
/// See [`WIDTH`].
pub const HEIGHT: u32 = 540;
/// The last frame's lit picture the bounce and the adaptation read.
const HISTORY: (u32, u32) = (WIDTH / 2, HEIGHT / 2);

/// The occlusion's radius, world units (ours: a figure is about 1.8 tall, so a foot, a rock's
/// base and a house's corner are inside it).
pub const AO_RADIUS: f32 = 2.2;
/// The exponent on the visibility: how strong the occlusion draws (ours).
pub const AO_POWER: f32 = 1.7;
/// How far the bounce gathers, world units (ours).
pub const BOUNCE_RADIUS: f32 = 5.0;
/// The bounce's gain on the gathered light (ours).
pub const BOUNCE_GAIN: f32 = 2.0;
/// The log-average luminance the adaptation leaves alone (ours, a day's meadow).
pub const KEY: f32 = 0.10;
/// How far the exposure goes towards the key: 1 would make every scene the same grey (ours).
pub const ADAPT: f32 = 0.30;
/// The exposure's bounds: night stays night, and snow at noon is not dimmed away (ours).
pub const EXPOSURE: (f32, f32) = (0.88, 1.20);
/// The adaptation's time constants in seconds: towards brighter exposure (into the dark) and
/// towards darker (ours).
pub const ADAPT_SECONDS: (f32, f32) = (2.5, 0.8);

/// The step that makes the eye take its target at once (the shader snaps for any step above one
/// second). A fixed-clock run passes it every frame: the exposure then is a function of the
/// frame alone, not of how many frames were drawn before it.
pub const SNAP_SECONDS: f32 = 10.0;

/// Uchimura's curve with the paper's parameters but a gentler toe: `peak` is the display's
/// top (1 on SDR), contrast 1, the straight part from 0.22 over 0.4 of the range, toe 1.1.
pub fn tone_curve(x: f32, peak: f32) -> f32 {
    let (a, m, l, c) = (1.0f32, 0.22f32, 0.4f32, 1.1f32);
    let x = x.max(0.0);
    let l0 = (peak - m) * l / a;
    let s0 = m + l0;
    let s1 = m + a * l0;
    let c2 = a * peak / (peak - s1);
    if x < m {
        let t = x / m;
        let blend = t * t * (3.0 - 2.0 * t);
        m * t.powf(c) * (1.0 - blend) + (m + a * (x - m)) * blend
    } else if x < s0 {
        m + a * (x - m)
    } else {
        peak - (peak - s1) * (-c2 * (x - s0) / peak).exp()
    }
}

/// The exposure the adaptation settles at for a log-average luminance.
pub fn target_exposure(average: f32) -> f32 {
    (KEY / average.max(1e-4))
        .powf(ADAPT)
        .clamp(EXPOSURE.0, EXPOSURE.1)
}

/// The contact shadows' march, world units (ours: a figure's foot to its ankle, a rock's base).
pub const CONTACT_LENGTH: f32 = 0.6;

/// The numbers of this frame's passes, from the tuning registry (`crate::xtune`): phase 4's
/// constants while the HDR chain and the global illumination are off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuned {
    /// The occlusion's radius and power, the bounce's radius and gain.
    pub shape: [f32; 4],
    /// The key, the adaptation's share, the exposure's bounds.
    pub eye: [f32; 4],
    /// The share of the last frames the occlusion and bounce keep.
    pub temporal: f32,
    pub contact: bool,
    /// The adaptation's time constants (brightening, darkening), seconds.
    pub seconds: (f32, f32),
}

impl Tuned {
    /// `sun_on`: the sun (or moon) shines, so the contact shadows have a direction. The
    /// lighting lab's rows (`devtweak::Lab`, lane xlab36) keep their say: the occlusion's
    /// radius and strength, the bounce's gain (as a factor on this chain's at its default), and
    /// a fixed exposure when the lab turns the adaptation off.
    pub fn now(sun_on: bool) -> Self {
        use crate::devtweak::{lab, Lab};
        use crate::xtune::{get, on, K};
        let gi = on(K::Gi);
        let shape = if gi {
            [
                lab(Lab::AoRadius),
                lab(Lab::AoStrength),
                get(K::SsgiRadius),
                get(K::SsgiGain) * lab(Lab::Bounce) / BOUNCE_GAIN,
            ]
        } else {
            [
                lab(Lab::AoRadius),
                lab(Lab::AoStrength),
                BOUNCE_RADIUS,
                lab(Lab::Bounce),
            ]
        };
        let adapt = lab(Lab::EyeAdapt) != 0.0;
        let eye = if !adapt {
            let fixed = lab(Lab::Exposure);
            [KEY, ADAPT, fixed, fixed]
        } else if on(K::Hdr) {
            // The lab's bounds scale this chain's (factors, 1 at their defaults).
            let low = get(K::ExposureMin) * lab(Lab::ExposureMin) / EXPOSURE.0;
            let high = get(K::ExposureMax) * lab(Lab::ExposureMax) / EXPOSURE.1;
            [
                hdr_key(crate::xtune::night()),
                get(K::Adapt),
                low,
                high.max(low),
            ]
        } else {
            let low = lab(Lab::ExposureMin);
            [KEY, ADAPT, low, lab(Lab::ExposureMax).max(low)]
        };
        Self {
            shape,
            eye,
            temporal: if gi { get(K::SsgiHistory) } else { 0.0 },
            contact: sun_on && on(K::Contact),
            seconds: if adapt { ADAPT_SECONDS } else { (0.01, 0.01) },
        }
    }
}

/// The HDR chain's key at a share of the night (RENDER-01-R38-xgi38-4): the day's and the
/// night's keys mixed in log space, so dusk passes smoothly from one to the other.
pub fn hdr_key(night: f32) -> f32 {
    use crate::xtune::{get, K};
    let night = night.clamp(0.0, 1.0);
    let day = get(K::KeyDay).max(1e-4).ln();
    let dark = get(K::KeyNight).max(1e-4).ln();
    (day + (dark - day) * night).exp()
}

/// The HDR chain's exposure for a log-average luminance at a share of the night.
pub fn hdr_exposure(average: f32, night: f32) -> f32 {
    use crate::xtune::{get, K};
    (hdr_key(night) / average.max(1e-4))
        .powf(get(K::Adapt))
        .clamp(get(K::ExposureMin), get(K::ExposureMax))
}

/// The compute passes' parameters (`Params` in [`COMPUTE_WGSL`]).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view: [[f32; 4]; 4],
    /// The last frame's view-projection, for the history's lookups.
    prev: [[f32; 4]; 4],
    /// near, far, `1 / tan(fov_y / 2)`, aspect.
    lens: [f32; 4],
    /// The occlusion's radius and power, the bounce's radius and gain.
    shape: [f32; 4],
    /// The key, the adaptation's share, the exposure's bounds.
    eye: [f32; 4],
    /// The seconds since the last frame, the two time constants, 1 when the history holds a
    /// picture.
    time: [f32; 4],
    /// The temporal parts (RENDER-01-R38-xgi38-2/3): the frame's number (the noise turns with
    /// it), the share of the last frames the occlusion and bounce keep (0 none), 1 when the
    /// contact shadows march, their length in world units.
    extra: [f32; 4],
    /// The sun's (or moon's) direction towards it in view space; w 1 while it shines.
    sun_view: [f32; 4],
    /// The camera's view (world to view) of this frame, for the history's lookups.
    view: [[f32; 4]; 4],
    /// The last frame's view.
    prev_view: [[f32; 4]; 4],
    /// Extreme's wide and near cascade boxes, for the sun visibility sampled in
    /// `cs_screen` (lane shadowflicker82 follow-up; the temporal accumulation).
    far_vp: [[f32; 4]; 4],
    near_vp: [[f32; 4]; 4],
    /// The cascades' half widths (near, far) for the visibility estimate's penumbra.
    cascade_half: [f32; 4],
}

const COMPUTE_WGSL: &str = r#"
struct Params {
    inv_view: mat4x4<f32>,
    prev: mat4x4<f32>,
    lens: vec4<f32>,
    shape: vec4<f32>,
    eye: vec4<f32>,
    time: vec4<f32>,
    extra: vec4<f32>,
    sun_view: vec4<f32>,
    view: mat4x4<f32>,
    prev_view: mat4x4<f32>,
    far_vp: mat4x4<f32>,
    near_vp: mat4x4<f32>,
    cascade_half: vec4<f32>,
};
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var t_depth: texture_depth_2d;
@group(0) @binding(2) var t_history: texture_2d<f32>;
@group(0) @binding(3) var s_linear: sampler;
// (occlusion, view depth, bounce r and g, bounce b).
@group(0) @binding(4) var<storage, read_write> raw: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> out_screen: array<vec4<f32>>;
// (exposure, log-average luminance, unused, unused).
@group(0) @binding(6) var<storage, read_write> eye_state: vec4<f32>;
// The last frame's result (RENDER-01-R38-xgi38-2): the temporal accumulation reads it.
@group(0) @binding(7) var<storage, read> prev_screen: array<vec4<f32>>;
// The sun's visibility (lane shadowflicker82 follow-up): this frame's single-tap reading
// at each texel's world point, sampled in `cs_screen` from the two cascades; the blur
// accumulates it over frames (reprojected, depth-gated, clamped to this frame's
// neighbourhood) and the world shaders blend toward the accumulated value, so a caster
// texel flipping coverage under the gliding sun no longer steps the shade frame to frame.
@group(0) @binding(8) var t_far: texture_depth_2d;
@group(0) @binding(9) var t_near: texture_depth_2d;
@group(0) @binding(10) var s_compare: sampler_comparison;
@group(0) @binding(11) var<storage, read_write> sun_raw: array<vec4<f32>>;
@group(0) @binding(12) var<storage, read> sun_prev: array<vec4<f32>>;
@group(0) @binding(13) var<storage, read_write> sun_out: array<vec4<f32>>;

// The map's depth at `uv`, blended over the four texel centres round it (the world
// shaders' blocker read, `xlight::x_blocker_depth`).
fn vis_depth(map: texture_depth_2d, uv: vec2<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(map));
    let top = vec2<i32>(size) - vec2<i32>(1);
    let p = uv * size - vec2<f32>(0.5);
    let base = vec2<i32>(floor(p));
    let f = p - vec2<f32>(base);
    var sum = 0.0;
    for (var k = 0; k < 4; k = k + 1) {
        let o = vec2<i32>(k & 1, k >> 1);
        let q = clamp(base + o, vec2<i32>(0), top);
        let side = select(vec2<f32>(1.0) - f, f, o == vec2<i32>(1));
        sum = sum + textureLoad(map, q, 0) * (side.x * side.y);
    }
    return sum;
}

fn vis_disc(i: u32, n: u32) -> vec2<f32> {
    let r = sqrt((f32(i) + 0.5) / f32(n));
    let a = f32(i) * 2.39996323;
    return vec2<f32>(cos(a), sin(a)) * r;
}

// The sun's share at (uv, z) in one cascade of half width `half`, PCSS-lite (lane
// shadowflicker82 follow-up): the world shaders' blocker search and penumbra at fewer
// taps (4 + 8), so the accumulated value the blur keeps is the same soft shadow they
// draw, averaged over frames - a single-tap source flattened the penumbra away.
fn vis_cascade(map: texture_depth_2d, uv: vec2<f32>, z: f32, half: f32) -> f32 {
    let size = vec2<f32>(textureDimensions(map));
    let texel = 1.0 / size.x;
    let search = max(0.45 / (2.0 * half), texel * 2.0);
    var depth = 0.0;
    var found = 0.0;
    for (var i = 0u; i < 4u; i = i + 1u) {
        let d = vis_depth(map, uv + vis_disc(i, 4u) * search);
        let w = smoothstep(0.0, 0.0002, (z - 0.00005) - d);
        depth = depth + d * w;
        found = found + w;
    }
    if (found < 0.01) {
        return textureSampleCompareLevel(map, s_compare, uv, z - 0.00005);
    }
    let gap = max(z - depth / max(found, 1e-4), 0.0) * 1200.0 * min(found, 1.0);
    let width = max(min(gap * 0.045, 0.7) / (2.0 * half), texel * 1.2);
    var lit = 0.0;
    for (var i = 0u; i < 8u; i = i + 1u) {
        lit = lit + textureSampleCompareLevel(map, s_compare, uv + vis_disc(i, 8u) * width, z - 0.00005);
    }
    return lit / 8.0;
}

// The sun's share at a world point: the near cascade round the focus, the wide beyond it.
fn sun_vis_at(world: vec3<f32>) -> f32 {
    if (p.sun_view.w < 0.5) {
        return 1.0;
    }
    let fp = p.far_vp * vec4<f32>(world, 1.0);
    let fn2 = fp.xyz / fp.w;
    let np = p.near_vp * vec4<f32>(world, 1.0);
    let nn = np.xyz / np.w;
    let rim = max(abs(nn.x), abs(nn.y));
    let near_share = 1.0 - smoothstep(0.82, 0.95, rim);
    var acc = 0.0;
    if (near_share > 0.0) {
        var near = 1.0;
        if (nn.z < 1.0 && nn.z > 0.0) {
            let uv = vec2<f32>(nn.x * 0.5 + 0.5, 0.5 - nn.y * 0.5);
            near = vis_cascade(t_near, uv, nn.z, p.cascade_half.x);
        }
        acc = acc + near * near_share;
    }
    if (near_share < 1.0) {
        var far = 1.0;
        if (fn2.z < 1.0 && fn2.z > 0.0) {
            let uv = vec2<f32>(fn2.x * 0.5 + 0.5, 0.5 - fn2.y * 0.5);
            far = vis_cascade(t_far, uv, fn2.z, p.cascade_half.y);
        }
        acc = acc + far * (1.0 - near_share);
    }
    return acc;
}

const W: i32 = 960;
const H: i32 = 540;
const PI: f32 = 3.14159265;

fn depth_at(q: vec2<i32>) -> f32 {
    return textureLoad(t_depth, clamp(q, vec2<i32>(0), vec2<i32>(W - 1, H - 1)), 0);
}

fn view_z(d: f32) -> f32 {
    let near = p.lens.x;
    let far = p.lens.y;
    return near * far / max(far - d * (far - near), 1e-6);
}

// The view-space point of pixel `q` (x right, y up, z forward).
fn view_at(q: vec2<i32>) -> vec3<f32> {
    let uv = (vec2<f32>(q) + vec2<f32>(0.5)) / vec2<f32>(f32(W), f32(H));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let z = view_z(depth_at(q));
    return vec3<f32>(ndc.x * z * p.lens.w / p.lens.z, ndc.y * z / p.lens.z, z);
}

fn normal_at(q: vec2<i32>, c: vec3<f32>) -> vec3<f32> {
    let r = view_at(q + vec2<i32>(1, 0)) - c;
    let l = c - view_at(q - vec2<i32>(1, 0));
    let d = view_at(q + vec2<i32>(0, 1)) - c;
    let u = c - view_at(q - vec2<i32>(0, 1));
    let dx = select(r, l, abs(l.z) < abs(r.z));
    let dy = select(d, u, abs(u.z) < abs(d.z));
    var n = normalize(cross(dy, dx));
    if (dot(n, c) > 0.0) {
        n = -n;
    }
    return n;
}

fn noise(q: vec2<i32>) -> f32 {
    return fract(52.9829189 * fract(dot(vec2<f32>(q), vec2<f32>(0.06711056, 0.00583715))));
}

// The light the point `s` (view space) showed in the last frame.
fn history_at(s: vec3<f32>) -> vec3<f32> {
    let world = p.inv_view * vec4<f32>(s, 1.0);
    let clip = p.prev * world;
    if (clip.w <= 0.0) {
        return vec3<f32>(0.0);
    }
    let ndc = clip.xy / clip.w;
    if (abs(ndc.x) >= 1.0 || abs(ndc.y) >= 1.0) {
        return vec3<f32>(0.0);
    }
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    return min(textureSampleLevel(t_history, s_linear, uv, 0.0).rgb, vec3<f32>(2.0));
}

@compute @workgroup_size(8, 8)
fn cs_screen(@builtin(global_invocation_id) id: vec3<u32>) {
    let q = vec2<i32>(id.xy);
    if (q.x >= W || q.y >= H) {
        return;
    }
    let index = q.y * W + q.x;
    let d = depth_at(q);
    if (d >= 1.0) {
        raw[index] = vec4<f32>(1.0, p.lens.y, 0.0, 0.0);
        sun_raw[index] = vec4<f32>(1.0, 0.0, 0.0, 0.0);
        return;
    }
    let c = view_at(q);
    let n = normal_at(q, c);
    let v = -normalize(c);
    // Pixels per world unit at this depth.
    let scale = 0.5 * f32(H) * p.lens.z / c.z;
    let radius = p.shape.x;
    let reach = clamp(radius * scale, 3.0, 96.0);
    // With the temporal accumulation the noise turns every frame (a golden-ratio step), so the
    // frames' samples differ and their mean converges; without it it stands still.
    let turn = fract(noise(q) + p.extra.x * 0.61803399);
    let jitter = fract(turn * 7.31);

    // The contact shadow (RENDER-01-R38-xgi38-3): a short march towards the sun or moon in
    // view space; a sample behind the depth image (within a thickness) is a blocker.
    var contact = 1.0;
    if (p.extra.z > 0.5 && p.sun_view.w > 0.5 && dot(n, p.sun_view.xyz) > 0.05) {
        let steps = 10;
        for (var k = 1; k <= steps; k = k + 1) {
            let t = (f32(k) - 0.5 + jitter * 0.9) / f32(steps) * p.extra.w;
            let s = c + n * 0.03 + p.sun_view.xyz * t;
            if (s.z <= p.lens.x) {
                break;
            }
            let ndc = vec2<f32>(s.x * p.lens.z / (s.z * p.lens.w), s.y * p.lens.z / s.z);
            let at = vec2<i32>(vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * vec2<f32>(f32(W), f32(H)));
            if (at.x < 0 || at.y < 0 || at.x >= W || at.y >= H) {
                break;
            }
            let scene = view_z(depth_at(at));
            let behind = s.z - scene;
            if (behind > 0.02 + 0.004 * s.z && behind < 0.45) {
                contact = 1.0 - (1.0 - f32(k) / f32(steps + 1)) * 0.85;
                break;
            }
        }
    }

    // Ground-truth ambient occlusion: three slices through the view ray, the horizon on each
    // side, the cosine-weighted arc integrated over the normal's projection.
    var visibility = 0.0;
    for (var s = 0; s < 3; s = s + 1) {
        let phi = (f32(s) + turn) * PI / 3.0;
        let dir = vec2<f32>(cos(phi), sin(phi));
        // Screen y runs down, view y up.
        let dir_view = vec3<f32>(dir.x, -dir.y, 0.0);
        let ortho = dir_view - v * dot(dir_view, v);
        let axis = normalize(cross(ortho, v));
        let projected = n - axis * dot(n, axis);
        let length_n = max(length(projected), 1e-5);
        let cos_n = clamp(dot(projected, v) / length_n, -1.0, 1.0);
        let angle = sign(dot(ortho, projected)) * acos(cos_n);
        var h: array<f32, 2>;
        for (var side = 0; side < 2; side = side + 1) {
            let way = select(-1.0, 1.0, side == 1);
            // The lowest horizon the normal allows.
            let low = cos(angle + way * PI * 0.5);
            var best = low;
            for (var k = 0; k < 6; k = k + 1) {
                var t = (f32(k) + jitter) / 6.0;
                t = t * t;
                let step = dir * way * max(t * reach, 1.0 + f32(k));
                let delta = view_at(q + vec2<i32>(round(step))) - c;
                let dist = max(length(delta), 1e-4);
                let share = clamp(2.0 - 2.0 * dist / radius, 0.0, 1.0);
                best = max(best, mix(low, dot(delta / dist, v), share));
            }
            h[side] = way * acos(clamp(best, -1.0, 1.0));
        }
        let h0 = angle + max(h[0] - angle, -PI * 0.5);
        let h1 = angle + min(h[1] - angle, PI * 0.5);
        let arc0 = cos_n + 2.0 * h0 * sin(angle) - cos(2.0 * h0 - angle);
        let arc1 = cos_n + 2.0 * h1 * sin(angle) - cos(2.0 * h1 - angle);
        visibility = visibility + length_n * (arc0 + arc1) * 0.25;
    }
    let ao = pow(clamp(visibility / 3.0, 0.0, 1.0), p.shape.y);

    // One bounce: points round this one that lie above its plane send it the light they
    // showed last frame.
    var gathered = vec3<f32>(0.0);
    if (p.time.w > 0.5) {
        let far_reach = clamp(p.shape.z * scale, 6.0, 160.0);
        for (var k = 0; k < 16; k = k + 1) {
            let t = (f32(k) + jitter) / 16.0;
            let a = f32(k) * 2.39996323 + turn * 2.0 * PI;
            let step = vec2<f32>(cos(a), sin(a)) * sqrt(t) * far_reach;
            let at = q + vec2<i32>(round(step));
            if (at.x < 0 || at.y < 0 || at.x >= W || at.y >= H || depth_at(at) >= 1.0) {
                continue;
            }
            let s = view_at(at);
            let delta = s - c;
            let dist = max(length(delta), 1e-4);
            if (dist >= p.shape.z) {
                continue;
            }
            let facing = max(dot(n, delta / dist) - 0.08, 0.0);
            if (facing <= 0.0) {
                continue;
            }
            let fall = 1.0 - (dist * dist) / (p.shape.z * p.shape.z);
            gathered = gathered + history_at(s) * (facing * fall);
        }
        gathered = gathered * (p.shape.w / 16.0);
    }
    raw[index] = vec4<f32>(
        ao,
        c.z,
        bitcast<f32>(pack2x16float(gathered.rg)),
        bitcast<f32>(pack2x16float(vec2<f32>(gathered.b, contact))),
    );
    let world = (p.inv_view * vec4<f32>(c, 1.0)).xyz;
    // The world shaders stand their lookup off the surface along its normal
    // (`SHADOW_NORMAL_OFFSET` 0.06, lane shadowflicker82 follow-up): without it the
    // accumulated reading self-shadows foliage the drawn shadow leaves lit.
    let world_n = normalize((p.inv_view * vec4<f32>(n, 0.0)).xyz);
    sun_raw[index] = vec4<f32>(sun_vis_at(world + world_n * 0.06), 0.0, 0.0, 0.0);
}

// Where the view-space point `c` of this frame stood in the last frame's 960 x 540 image, and
// its depth there; x < 0 when it was off the image.
fn reproject(c: vec3<f32>) -> vec3<f32> {
    let world = p.inv_view * vec4<f32>(c, 1.0);
    let clip = p.prev * world;
    if (clip.w <= 0.0) {
        return vec3<f32>(-1.0, 0.0, 0.0);
    }
    let ndc = clip.xy / clip.w;
    if (abs(ndc.x) >= 1.0 || abs(ndc.y) >= 1.0) {
        return vec3<f32>(-1.0, 0.0, 0.0);
    }
    // The view is left-handed: z runs forward.
    let then = p.prev_view * world;
    return vec3<f32>((ndc.x * 0.5 + 0.5) * f32(W), (0.5 - ndc.y * 0.5) * f32(H), then.z);
}

// A 4 x 4 blur that stays on the surface (the noise's own period).
@compute @workgroup_size(8, 8)
fn cs_blur(@builtin(global_invocation_id) id: vec3<u32>) {
    let q = vec2<i32>(id.xy);
    if (q.x >= W || q.y >= H) {
        return;
    }
    let centre = raw[q.y * W + q.x];
    var ao = 0.0;
    var gi = vec3<f32>(0.0);
    var contact = 0.0;
    var total = 0.0;
    for (var j = -2; j < 2; j = j + 1) {
        for (var i = -2; i < 2; i = i + 1) {
            let a = clamp(q + vec2<i32>(i, j), vec2<i32>(0), vec2<i32>(W - 1, H - 1));
            let t = raw[a.y * W + a.x];
            let w = max(1.0 - abs(t.y - centre.y) / (0.35 + 0.01 * centre.y), 0.0);
            ao = ao + t.x * w;
            let bc = unpack2x16float(bitcast<u32>(t.w));
            gi = gi + vec3<f32>(unpack2x16float(bitcast<u32>(t.z)), bc.x) * w;
            contact = contact + bc.y * w;
            total = total + w;
        }
    }
    let k = 1.0 / max(total, 1e-5);
    ao = ao * k;
    gi = gi * k;
    contact = contact * k;
    // The temporal accumulation (RENDER-01-R38-xgi38-2): the point's own value of the last
    // frames, where it was then and at the same depth, keeps the share `extra.y`; a point
    // newly seen (a moved figure's trail, the screen's rim) takes this frame's alone.
    if (p.extra.y > 0.0 && p.time.w > 0.5 && centre.y < p.lens.y * 0.99) {
        let uv = (vec2<f32>(q) + vec2<f32>(0.5)) / vec2<f32>(f32(W), f32(H));
        let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let c = vec3<f32>(ndc.x * centre.y * p.lens.w / p.lens.z, ndc.y * centre.y / p.lens.z, centre.y);
        let then = reproject(c);
        if (then.x >= 0.0) {
            let at = clamp(vec2<i32>(then.xy), vec2<i32>(0), vec2<i32>(W - 1, H - 1));
            let old = prev_screen[at.y * W + at.x];
            let same = 1.0 - smoothstep(0.02, 0.06, abs(old.y - then.z) / max(then.z, 0.1));
            let keep = p.extra.y * same;
            let ob = unpack2x16float(bitcast<u32>(old.w));
            let old_gi = vec3<f32>(unpack2x16float(bitcast<u32>(old.z)), ob.x);
            // The history is held to this frame's neighbourhood's range (no ghosts).
            ao = mix(ao, clamp(old.x, ao - 0.25, ao + 0.25), keep);
            gi = mix(gi, clamp(old_gi, gi * 0.5, gi * 2.0 + vec3<f32>(0.02)), keep);
            contact = mix(contact, ob.y, keep * 0.8);
        }
    }
    out_screen[q.y * W + q.x] = vec4<f32>(
        ao,
        centre.y,
        bitcast<f32>(pack2x16float(gi.rg)),
        bitcast<f32>(pack2x16float(vec2<f32>(gi.b, contact))),
    );
    // The sun visibility's own accumulation (lane shadowflicker82 follow-up): the same
    // reprojected, depth-gated history as the occlusion above, held to this frame's
    // neighbourhood so a moved caster's shade cannot ghost past a quarter of its range.
    var sun_acc = sun_raw[(q.y * W + q.x)].x;
    var sun_valid = 0.0;
    if (p.extra.y > 0.0 && p.time.w > 0.5 && centre.y < p.lens.y * 0.99) {
        let uv = (vec2<f32>(q) + vec2<f32>(0.5)) / vec2<f32>(f32(W), f32(H));
        let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let c = vec3<f32>(ndc.x * centre.y * p.lens.w / p.lens.z, ndc.y * centre.y / p.lens.z, centre.y);
        let then = reproject(c);
        if (then.x >= 0.0) {
            let at = clamp(vec2<i32>(then.xy), vec2<i32>(0), vec2<i32>(W - 1, H - 1));
            let old = prev_screen[at.y * W + at.x];
            let same = 1.0 - smoothstep(0.02, 0.06, abs(old.y - then.z) / max(then.z, 0.1));
            let keep = p.extra.y * same;
            let cur = sun_raw[(q.y * W + q.x)].x;
            let old_sun = sun_prev[at.y * W + at.x].x;
            sun_acc = mix(cur, clamp(old_sun, cur - 0.25, cur + 0.25), keep);
            sun_valid = select(0.0, 1.0, keep > 0.001);
        }
    }
    sun_out[(q.y * W + q.x)] = vec4<f32>(sun_acc, sun_valid, 0.0, 0.0);
}

// The eye: the log-average luminance of the finished picture, followed slowly.
@compute @workgroup_size(1)
fn cs_adapt() {
    var sum = 0.0;
    for (var j = 0; j < 27; j = j + 1) {
        for (var i = 0; i < 48; i = i + 1) {
            let uv = (vec2<f32>(f32(i), f32(j)) + vec2<f32>(0.5)) / vec2<f32>(48.0, 27.0);
            let c = textureSampleLevel(t_history, s_linear, uv, 0.0).rgb;
            sum = sum + log(max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.002));
        }
    }
    let average = exp(sum / (48.0 * 27.0));
    let target_exposure = clamp(pow(p.eye.x / average, p.eye.y), p.eye.z, p.eye.w);
    var exposure = eye_state.x;
    if (exposure <= 0.0 || p.time.x > 1.0) {
        exposure = target_exposure;
    } else {
        let tau = select(p.time.z, p.time.y, target_exposure > exposure);
        exposure = mix(exposure, target_exposure, 1.0 - exp(-p.time.x / tau));
    }
    eye_state = vec4<f32>(exposure, average, 0.0, 0.0);
}
"#;

const RENDER_WGSL: &str = r#"
@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_linear: sampler;
// x: the display's peak; y: 1 for the HDR chain's grade (RENDER-01-R38-xgi38-4); z its
// contrast, w its saturation. `look.x` the share of a highlight that keeps its hue.
struct Grade {
    main: vec4<f32>,
    // x: the highlights' hue kept; y: the night's scotopic shift.
    look: vec4<f32>,
    // The lighting lab's rows (`devtweak::Lab`): phase 4's curve on, saturation, contrast.
    lab: vec4<f32>,
};
@group(0) @binding(2) var<uniform> grade_u: Grade;
@group(0) @binding(3) var<storage, read> eye_state: vec4<f32>;
// The light in the air (`crate::xvolume`), 480 x 270.
@group(0) @binding(4) var<storage, read> air: array<vec4<f32>>;

fn air_at(uv: vec2<f32>) -> vec3<f32> {
    let g = uv * vec2<f32>(480.0, 270.0) - vec2<f32>(0.5);
    let base = floor(g);
    let f = g - base;
    let a = vec2<i32>(base);
    let top = vec2<i32>(479, 269);
    let p00 = clamp(a, vec2<i32>(0), top);
    let p11 = clamp(a + vec2<i32>(1), vec2<i32>(0), top);
    let low = mix(air[p00.y * 480 + p00.x].rgb, air[p00.y * 480 + p11.x].rgb, f.x);
    let high = mix(air[p11.y * 480 + p00.x].rgb, air[p11.y * 480 + p11.x].rgb, f.x);
    return mix(low, high, f.y);
}

struct FullOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// A figure's footprint blacked out of the kept picture: its see-through tint is no light.
// The frame uniform's first member is all it reads.
struct Camera {
    view_proj: mat4x4<f32>,
};
@group(1) @binding(0) var<uniform> camera: Camera;

@vertex
fn vs_mask(
    @location(0) position: vec3<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    return camera.view_proj * mat4x4<f32>(m0, m1, m2, m3) * vec4<f32>(position, 1.0);
}

@fragment
fn fs_mask() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

@vertex
fn vs_full(@builtin(vertex_index) index: u32) -> FullOut {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let corner = corners[index];
    var out: FullOut;
    out.clip = vec4<f32>(corner, 0.0, 1.0);
    out.uv = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5);
    return out;
}

@fragment
fn fs_copy(in: FullOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(t_src, s_linear, in.uv, 0.0);
}

// Uchimura's curve (`tone_curve`), one channel.
fn curve(x: f32, peak: f32) -> f32 {
    let m = 0.22;
    let l0 = (peak - m) * 0.4;
    let s0 = m + l0;
    let c2 = peak / (peak - s0);
    if (x < m) {
        let t = max(x, 0.0) / m;
        let blend = t * t * (3.0 - 2.0 * t);
        return m * pow(t, 1.1) * (1.0 - blend) + x * blend;
    }
    if (x < s0) {
        return x;
    }
    return peak - (peak - s0) * exp(-c2 * (x - s0) / peak);
}

@fragment
fn fs_grade(in: FullOut) -> @location(0) vec4<f32> {
    let src = textureLoad(t_src, vec2<i32>(in.clip.xy), 0);
    var exposure = eye_state.x;
    if (exposure <= 0.0) {
        exposure = 1.0;
    }
    let peak = grade_u.main.x;
    var c = (src.rgb + air_at(in.uv)) * exposure;
    if (grade_u.main.y < 0.5) {
        // Phase 4's curve (the lab may switch it off).
        if (grade_u.lab.x >= 0.5) {
            c = vec3<f32>(curve(c.r, peak), curve(c.g, peak), curve(c.b, peak));
        }
    } else {
        // The HDR chain's grade (RENDER-01-R38-xgi38-4): contrast about mid grey in log space
        // (the toe deepens the blacks, mid grey stays), the night's scotopic shift (dim
        // moonlit tones lose their colour to the moon's blue, the lit pools keep theirs), then
        // the shoulder - per channel (a fire burns towards yellow and white) mixed with the
        // luminance's own (the hue kept) - then the saturation.
        // The contrast acts on the luminance and scales the colour by it: per channel it raised
        // a warm pool's green against its red and crushed its blue, which turned orange light on
        // grass an acid yellow (RENDER-01-R38-xgi38-4, round 2).
        c = max(c, vec3<f32>(0.0));
        let lc = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        c = c * (0.18 * pow(max(lc, 1e-6) / 0.18, grade_u.main.z) / max(lc, 1e-6));
        let l0 = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        let scotopic = grade_u.look.y * (1.0 - smoothstep(0.02, 0.16, l0));
        // The night's colour (ours): a moonlit blue-teal of luminance 1, the rods' hue.
        c = mix(c, l0 * vec3<f32>(0.53, 1.04, 1.97), scotopic);
        // The lab's tone-curve row switches the shoulder off here too.
        if (grade_u.lab.x >= 0.5) {
            let per = vec3<f32>(curve(c.r, peak), curve(c.g, peak), curve(c.b, peak));
            let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
            var kept = c * (curve(l, peak) / max(l, 1e-5));
            let top = max(kept.r, max(kept.g, kept.b));
            kept = kept / max(top / peak, 1.0);
            c = mix(per, kept, grade_u.look.x);
        }
        let l2 = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        c = max(vec3<f32>(l2) + (c - vec3<f32>(l2)) * grade_u.main.w, vec3<f32>(0.0));
        c = min(c, vec3<f32>(peak));
    }
    // The lab's grade: saturation about the luminance, contrast about mid grey (both 1 = none).
    if (grade_u.lab.y != 1.0 || grade_u.lab.z != 1.0) {
        let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        c = max(vec3<f32>(luma) + (c - vec3<f32>(luma)) * grade_u.lab.y, vec3<f32>(0.0));
        c = max((c - vec3<f32>(0.18)) * grade_u.lab.z + vec3<f32>(0.18), vec3<f32>(0.0));
    }
    return vec4<f32>(c, src.a);
}
"#;

/// The exposure and luminance the GPU last reported (bits of two `f32`).
static REPORT: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// The last reported `(exposure, log-average luminance)`; zeros before the first report.
pub fn last_exposure() -> (f32, f32) {
    (
        f32::from_bits(REPORT[0].load(Ordering::Relaxed)),
        f32::from_bits(REPORT[1].load(Ordering::Relaxed)),
    )
}

/// The frame's own state between frames.
struct Held {
    prev: Option<crate::math::Mat4>,
    /// The last frame's view (world to view).
    prev_view: Option<crate::math::Mat4>,
    /// Frames drawn (the temporal noise's turn).
    frame: u32,
    /// The history holds a picture.
    history: bool,
    last: Option<std::time::Instant>,
    /// The scratch picture of the curve's pass, with its size.
    scratch: Option<(u32, u32, wgpu::TextureView)>,
}

/// The GPU resources of the screen-space parts.
pub struct Screen {
    depth: wgpu::TextureView,
    history_view: wgpu::TextureView,
    out: wgpu::Buffer,
    state: wgpu::Buffer,
    params: wgpu::Buffer,
    grade: wgpu::Buffer,
    sampler: wgpu::Sampler,
    screen_pipeline: wgpu::ComputePipeline,
    blur_pipeline: wgpu::ComputePipeline,
    adapt_pipeline: wgpu::ComputePipeline,
    screen_group: wgpu::BindGroup,
    /// The light in the air (`crate::xvolume`): its pass, its uniform and its image.
    volume_pipeline: wgpu::ComputePipeline,
    /// The same over a multisampled depth (the drawn frame's; lane xlight62).
    volume_ms_pipeline: wgpu::ComputePipeline,
    volume_group: wgpu::BindGroup,
    /// The sun's wide map and its sampler, for the per-frame groups over the frame's depth.
    shadow_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    volume: wgpu::Buffer,
    air: wgpu::Buffer,
    blur_group: wgpu::BindGroup,
    render_layout: wgpu::BindGroupLayout,
    history_pipeline: wgpu::RenderPipeline,
    mask_pipeline: wgpu::RenderPipeline,
    grade_pipeline: wgpu::RenderPipeline,
    copy_pipeline: wgpu::RenderPipeline,
    readback: Arc<wgpu::Buffer>,
    reading: Arc<AtomicBool>,
    held: Mutex<Held>,
    /// The last frame's result (the temporal accumulation's history).
    prev: wgpu::Buffer,
    /// The sun visibility buffers (lane shadowflicker82 follow-up): this frame's reading,
    /// the last frame's accumulation, and the accumulation the world shaders read.
    /// `sun_raw` is read only by the passes' bind groups, never on the CPU.
    #[allow(dead_code)]
    sun_raw: wgpu::Buffer,
    sun_prev: wgpu::Buffer,
    sun_out: wgpu::Buffer,
    /// The HDR chain's wide bloom (`crate::xbloom`).
    bloom: crate::xbloom::Bloom,
}

impl Screen {
    pub fn new(
        device: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        shadow_map: wgpu::BindingResource<'_>,
        shadow_sampler: wgpu::BindingResource<'_>,
        near_map: wgpu::BindingResource<'_>,
    ) -> Self {
        let texture = |label: &str, w: u32, h: u32, format: wgpu::TextureFormat| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let buffer = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let depth = texture(
            "sf-render xscreen depth",
            WIDTH,
            HEIGHT,
            wgpu::TextureFormat::Depth32Float,
        );
        let history_view = texture(
            "sf-render xscreen history",
            HISTORY.0,
            HISTORY.1,
            wgpu::TextureFormat::Rgba16Float,
        );
        let screen_bytes = u64::from(WIDTH * HEIGHT) * 16;
        let raw = buffer(
            "sf-render xscreen raw",
            screen_bytes,
            wgpu::BufferUsages::STORAGE,
        );
        let out = buffer(
            "sf-render xscreen result",
            screen_bytes,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let state = buffer(
            "sf-render xscreen eye",
            16,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let params = buffer(
            "sf-render xscreen params",
            std::mem::size_of::<Params>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let grade = buffer(
            "sf-render xscreen grade",
            48,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        // The last frame's result, for the temporal accumulation (RENDER-01-R38-xgi38-2).
        let prev = buffer(
            "sf-render xscreen previous",
            screen_bytes,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        let sun_raw = buffer(
            "sf-render xscreen sun raw",
            screen_bytes,
            wgpu::BufferUsages::STORAGE,
        );
        let sun_prev = buffer(
            "sf-render xscreen sun previous",
            screen_bytes,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        let sun_out = buffer(
            "sf-render xscreen sun accumulated",
            screen_bytes,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let readback = Arc::new(buffer(
            "sf-render xscreen readback",
            16,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        ));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render xscreen sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let compute = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render xscreen compute"),
            source: wgpu::ShaderSource::Wgsl(COMPUTE_WGSL.into()),
        });
        // Each entry point's layout is its own: it declares only what it reads.
        let pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("sf-render xscreen compute"),
                layout: None,
                module: &compute,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let screen_pipeline = pipeline("cs_screen");
        let blur_pipeline = pipeline("cs_blur");
        let adapt_pipeline = pipeline("cs_adapt");
        let group = |pipeline: &wgpu::ComputePipeline, entries: &[(u32, wgpu::BindingResource)]| {
            let entries: Vec<wgpu::BindGroupEntry<'_>> = entries
                .iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sf-render xscreen group"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            })
        };
        let view = wgpu::BindingResource::TextureView;
        let screen_group = group(
            &screen_pipeline,
            &[
                (0, params.as_entire_binding()),
                (1, view(&depth)),
                (2, view(&history_view)),
                (3, wgpu::BindingResource::Sampler(&sampler)),
                (4, raw.as_entire_binding()),
                (8, shadow_map.clone()),
                (9, near_map.clone()),
                (10, shadow_sampler.clone()),
                (11, sun_raw.as_entire_binding()),
            ],
        );
        let blur_group = group(
            &blur_pipeline,
            &[
                (0, params.as_entire_binding()),
                (4, raw.as_entire_binding()),
                (5, out.as_entire_binding()),
                (7, prev.as_entire_binding()),
                (11, sun_raw.as_entire_binding()),
                (12, sun_prev.as_entire_binding()),
                (13, sun_out.as_entire_binding()),
            ],
        );
        let volume = buffer(
            "sf-render xvolume params",
            std::mem::size_of::<crate::xvolume::Volume>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let air = buffer(
            "sf-render xvolume image",
            u64::from(crate::xvolume::WIDTH * crate::xvolume::HEIGHT) * 16,
            wgpu::BufferUsages::STORAGE,
        );
        let volume_compute = |source: String| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("sf-render xvolume"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("sf-render xvolume"),
                layout: None,
                module: &module,
                entry_point: Some("cs_volume"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let volume_pipeline = volume_compute(crate::xvolume::source());
        let volume_ms_pipeline = volume_compute(crate::xvolume::source_multisampled());
        // Owned copies of the sun map and its sampler for the frame's own groups.
        let (air_shadow_view, air_shadow_sampler) = match (&shadow_map, &shadow_sampler) {
            (wgpu::BindingResource::TextureView(view), wgpu::BindingResource::Sampler(sampler)) => {
                ((*view).clone(), (*sampler).clone())
            }
            _ => (
                depth.clone(),
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("sf-render xvolume shadow sampler"),
                    compare: Some(wgpu::CompareFunction::LessEqual),
                    ..Default::default()
                }),
            ),
        };
        let volume_group = group(
            &volume_pipeline,
            &[
                (0, params.as_entire_binding()),
                (1, view(&depth)),
                (2, volume.as_entire_binding()),
                (3, shadow_map),
                (4, shadow_sampler),
                (5, air.as_entire_binding()),
            ],
        );
        let render = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render xscreen passes"),
            source: wgpu::ShaderSource::Wgsl(RENDER_WGSL.into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let uniform = |ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let render_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render xscreen layout"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                entry(2, uniform(wgpu::BufferBindingType::Uniform)),
                entry(
                    3,
                    uniform(wgpu::BufferBindingType::Storage { read_only: true }),
                ),
                entry(
                    4,
                    uniform(wgpu::BufferBindingType::Storage { read_only: true }),
                ),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render xscreen pipeline layout"),
            bind_group_layouts: &[Some(&render_layout)],
            immediate_size: 0,
        });
        let render_pipeline = |fragment: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sf-render xscreen pass"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &render,
                    entry_point: Some("vs_full"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &render,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba16Float,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let history_pipeline = render_pipeline("fs_copy");
        // The mask draws the renderer's own vertex and instance streams.
        let mask_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render xscreen mask layout"),
            bind_group_layouts: &[Some(&render_layout), Some(frame_bgl)],
            immediate_size: 0,
        });
        let position = [wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        }];
        let model: [wgpu::VertexAttribute; 4] = std::array::from_fn(|i| wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 16 * i as u64,
            shader_location: 3 + i as u32,
        });
        let mask_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render xscreen mask"),
            layout: Some(&mask_layout),
            vertex: wgpu::VertexState {
                module: &render,
                entry_point: Some("vs_mask"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: crate::scene::VERTEX_BYTES as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &position,
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: crate::gpu::INSTANCE_BYTES,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &model,
                    }),
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: &render,
                entry_point: Some("fs_mask"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::TextureFormat::Rgba16Float.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let grade_pipeline = render_pipeline("fs_grade");
        let copy_pipeline = render_pipeline("fs_copy");
        Self {
            depth,
            history_view,
            out,
            state,
            params,
            grade,
            sampler,
            screen_pipeline,
            blur_pipeline,
            adapt_pipeline,
            screen_group,
            volume_pipeline,
            volume_ms_pipeline,
            volume_group,
            shadow_view: air_shadow_view,
            shadow_sampler: air_shadow_sampler,
            volume,
            air,
            blur_group,
            render_layout,
            history_pipeline,
            mask_pipeline,
            grade_pipeline,
            copy_pipeline,
            readback,
            reading: Arc::new(AtomicBool::new(false)),
            held: Mutex::new(Held {
                prev: None,
                prev_view: None,
                frame: 0,
                history: false,
                last: None,
                scratch: None,
            }),
            prev,
            sun_raw,
            sun_prev,
            sun_out,
            bloom: crate::xbloom::Bloom::new(device),
        }
    }

    /// The eye's state `(exposure, log-average luminance, 0, 0)` (a storage buffer).
    pub fn eye_buffer(&self) -> &wgpu::Buffer {
        &self.state
    }

    /// The depth image the caller draws the solid scene into, from the camera.
    pub fn depth_view(&self) -> &wgpu::TextureView {
        &self.depth
    }

    /// The buffer the Extreme world shaders read.
    pub fn result(&self) -> &wgpu::Buffer {
        &self.out
    }

    /// The accumulated sun visibility the Extreme world shaders blend toward (lane
    /// shadowflicker82 follow-up): `(visibility, history valid, 0, 0)` per texel.
    pub fn sun_hist(&self) -> &wgpu::Buffer {
        &self.sun_out
    }

    /// Occlusion and bounce from the depth image, after it is drawn and before the world is.
    /// `lens` is `(near, far, 1 / tan(fov_y / 2), aspect)`; `now_vp` this frame's
    /// view-projection.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera: &crate::camera::Camera,
        lens: [f32; 4],
        now_vp: &crate::math::Mat4,
        volume: &crate::xvolume::Volume,
        frame_dt: Option<f32>,
        far_vp: &crate::math::Mat4,
        near_vp: &crate::math::Mat4,
        cascade_half: [f32; 2],
    ) {
        queue.write_buffer(&self.volume, 0, bytemuck::bytes_of(volume));
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The seconds since the last frame feed the eye's adaptation. A run with a pinned clock
        // (the scenario harness's fixed clock) names the step itself, so two runs adapt alike;
        // a live run measures it.
        let measured = held
            .last
            .replace(std::time::Instant::now())
            .map(|t| t.elapsed().as_secs_f32());
        let dt = frame_dt.or(measured).unwrap_or(SNAP_SECONDS);
        let prev = held.prev.replace(*now_vp).unwrap_or(*now_vp);
        let view = camera.view();
        let prev_view = held.prev_view.replace(view).unwrap_or(view);
        held.frame = held.frame.wrapping_add(1);
        let mut tuned = Tuned::now(volume.sun_dir[3] > 0.5 && volume.sun_dir[1] > -0.2);
        // RENDER-01-R37-det41-1: at a pinned clock nothing is carried over from frame to frame.
        // The temporal accumulation (RENDER-01-R38-xgi38-2) is off and the noise stands still, so
        // a capture is a function of its own frame, however many frames came before it.
        if frame_dt.is_some() {
            tuned.temporal = 0.0;
        }
        let sun = Vec3::new(volume.sun_dir[0], volume.sun_dir[1], volume.sun_dir[2]);
        let sun_view = view
            .transform_vector(sun)
            .normalize_or(Vec3::new(0.0, 1.0, 0.0));
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::bytes_of(&Params {
                inv_view: view.inverse_rigid().to_arrays(),
                prev: prev.to_arrays(),
                lens,
                shape: tuned.shape,
                eye: tuned.eye,
                time: [
                    dt,
                    tuned.seconds.0,
                    tuned.seconds.1,
                    f32::from(u8::from(held.history)),
                ],
                extra: [
                    if tuned.temporal > 0.0 {
                        (held.frame % 4096) as f32
                    } else {
                        0.0
                    },
                    tuned.temporal,
                    f32::from(u8::from(tuned.contact)),
                    CONTACT_LENGTH,
                ],
                sun_view: [
                    sun_view.x,
                    sun_view.y,
                    sun_view.z,
                    f32::from(u8::from(volume.sun_dir[3] > 0.5)),
                ],
                view: view.to_arrays(),
                prev_view: prev_view.to_arrays(),
                far_vp: far_vp.to_arrays(),
                near_vp: near_vp.to_arrays(),
                cascade_half: [cascade_half[0], cascade_half[1], 0.0, 0.0],
            }),
        );
        // The history of the temporal accumulation: this frame's blur reads the last result.
        if tuned.temporal > 0.0 {
            encoder.copy_buffer_to_buffer(&self.out, 0, &self.prev, 0, self.prev.size());
            encoder.copy_buffer_to_buffer(
                &self.sun_out,
                0,
                &self.sun_prev,
                0,
                self.sun_prev.size(),
            );
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("sf-render xscreen occlusion"),
            timestamp_writes: None,
        });
        let (x, y) = (WIDTH.div_ceil(8), HEIGHT.div_ceil(8));
        pass.set_pipeline(&self.screen_pipeline);
        pass.set_bind_group(0, &self.screen_group, &[]);
        pass.dispatch_workgroups(x, y, 1);
        pass.set_pipeline(&self.blur_pipeline);
        pass.set_bind_group(0, &self.blur_group, &[]);
        pass.dispatch_workgroups(x, y, 1);
    }

    /// The light in the air (`crate::xvolume`), once the scene is drawn: along each view ray up
    /// to `depth` (the drawn frame's, `true` when multisampled), else up to the screen image's
    /// depth (lane xlight62).
    fn air(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: Option<(&wgpu::TextureView, bool)>,
    ) {
        let frame_group = depth.map(|(view, multisampled)| {
            let pipeline = if multisampled {
                &self.volume_ms_pipeline
            } else {
                &self.volume_pipeline
            };
            let entries = [
                (0, self.params.as_entire_binding()),
                (1, wgpu::BindingResource::TextureView(view)),
                (2, self.volume.as_entire_binding()),
                (3, wgpu::BindingResource::TextureView(&self.shadow_view)),
                (4, wgpu::BindingResource::Sampler(&self.shadow_sampler)),
                (5, self.air.as_entire_binding()),
            ]
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource });
            (
                pipeline,
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sf-render xvolume frame group"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &entries,
                }),
            )
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("sf-render xvolume"),
            timestamp_writes: None,
        });
        match &frame_group {
            Some((pipeline, group)) => {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group, &[]);
            }
            None => {
                pass.set_pipeline(&self.volume_pipeline);
                pass.set_bind_group(0, &self.volume_group, &[]);
            }
        }
        pass.dispatch_workgroups(
            crate::xvolume::WIDTH.div_ceil(8),
            crate::xvolume::HEIGHT.div_ceil(8),
            1,
        );
    }

    fn group(&self, device: &wgpu::Device, source: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render xscreen pass group"),
            layout: &self.render_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.grade.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.state.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.air.as_entire_binding(),
                },
            ],
        })
    }

    /// A single-sample picture of the frame's size: where the caller resolves the opaque pass
    /// to for [`Screen::keep`], and the curve's scratch afterwards.
    pub fn source(&self, device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((w, h, view)) = &held.scratch {
            if (*w, *h) == (width, height) {
                return view.clone();
            }
        }
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("sf-render xscreen scratch"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        held.scratch = Some((width, height, view.clone()));
        view
    }

    fn full(
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
        view: &wgpu::TextureView,
        then: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sf-render xscreen pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
        then(&mut pass);
    }

    /// Keep the lit opaque surfaces for the next frame's bounce: `source` holds the picture
    /// before any blended effect, water, weather or overlay is drawn. `mask` then draws what of
    /// it is an overlay all the same (the hidden figures' tint), with the vertex and instance
    /// streams of the world and `frame` as group 1; those places send nothing.
    pub fn keep(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        frame: &wgpu::BindGroup,
        mask: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) {
        let group = self.group(device, source);
        Self::full(
            encoder,
            &self.history_pipeline,
            &group,
            &self.history_view,
            |pass| {
                pass.set_pipeline(&self.mask_pipeline);
                pass.set_bind_group(1, frame, &[]);
                mask(pass);
            },
        );
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .history = true;
    }

    /// After the whole scene is in the linear `target` (`size` pixels): the light in the air
    /// along each view ray up to `depth` (the drawn frame's, `true` when multisampled; `None`
    /// takes the screen image's), then adapt the exposure to the picture and put the curve over
    /// it. `peak` is the display's top over white.
    #[allow(clippy::too_many_arguments)]
    pub fn finish(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        peak: f32,
        depth: Option<(&wgpu::TextureView, bool)>,
    ) {
        use crate::devtweak::{lab, Lab};
        use crate::xtune::{get, on, K};
        let (width, height) = size;
        self.air(device, encoder, depth);
        let hdr = on(K::Hdr);
        // The curve's peak and the HDR grade's rows, then the lighting lab's tone-curve switch,
        // saturation and contrast (lane xlab36).
        let grade: [f32; 12] = [
            peak.max(1.0),
            f32::from(u8::from(hdr)),
            // The contrast is the night's whole and 0.4 of it by day, so a sunlit white floor
            // keeps its texture.
            if hdr {
                1.0 + (get(K::Contrast) - 1.0) * (0.4 + 0.6 * crate::xtune::night())
            } else {
                1.0
            },
            if hdr { get(K::Saturation) } else { 1.0 },
            if hdr { get(K::HueKeep) } else { 0.0 },
            if hdr {
                get(K::NightDesat) * crate::xtune::night()
            } else {
                0.0
            },
            0.0,
            0.0,
            lab(Lab::ToneCurve),
            lab(Lab::Saturation),
            lab(Lab::Contrast),
            0.0,
        ];
        queue.write_buffer(&self.grade, 0, bytemuck::cast_slice(&grade));
        // The HDR chain's wide bloom, on the linear picture before the eye reads it, only with
        // the Bloom setting on (RENDER-01-91): Extreme honours the setting like every
        // other lighting level. Phase 4 used the cautious bloom, which the caller then skips.
        if hdr && crate::quality::bloom() {
            self.bloom
                .encode(device, queue, encoder, target, width, height, &self.state);
        }
        let scratch = self.source(device, width, height);
        let adapt = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render xscreen eye group"),
            layout: &self.adapt_pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(target),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: self.state.as_entire_binding(),
                },
            ],
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("sf-render xscreen adaptation"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.adapt_pipeline);
            pass.set_bind_group(0, &adapt, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        let from_target = self.group(device, target);
        Self::full(
            encoder,
            &self.grade_pipeline,
            &from_target,
            &scratch,
            |_| {},
        );
        let from_scratch = self.group(device, &scratch);
        Self::full(encoder, &self.copy_pipeline, &from_scratch, target, |_| {});
        if !self.reading.load(Ordering::Acquire) {
            encoder.copy_buffer_to_buffer(&self.state, 0, &self.readback, 0, 16);
        }
    }

    /// After the frame's submit: read the exposure back for the probe, without waiting.
    pub fn report(&self) {
        if self.reading.swap(true, Ordering::AcqRel) {
            return;
        }
        let buffer = self.readback.clone();
        let reading = self.reading.clone();
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |ok| {
                if ok.is_ok() {
                    if let Ok(data) = buffer.slice(..).get_mapped_range() {
                        for (i, slot) in REPORT.iter().enumerate() {
                            if let Some(bytes) = data.get(i * 4..i * 4 + 4) {
                                slot.store(
                                    u32::from_le_bytes(bytes.try_into().unwrap_or_default()),
                                    Ordering::Relaxed,
                                );
                            }
                        }
                    }
                    buffer.unmap();
                }
                reading.store(false, Ordering::Release);
            });
    }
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

    /// RENDER-01-R35-xlight35-3: the curve leaves the mid-tones as they are, rolls the
    /// highlights off below the display's top and never turns back.
    #[test]
    fn the_curve_keeps_the_middle_and_rolls_off_the_top() {
        for x in [0.23, 0.3, 0.45, 0.5] {
            assert!((tone_curve(x, 1.0) - x).abs() < 1e-4, "{x}");
        }
        assert!((tone_curve(0.05, 1.0) - 0.05).abs() < 0.01);
        assert!(tone_curve(1.0, 1.0) > 0.8 && tone_curve(1.0, 1.0) < 0.9);
        assert!(tone_curve(4.0, 1.0) <= 1.0);
        let mut last = 0.0;
        for i in 0..400 {
            let y = tone_curve(i as f32 * 0.01, 1.0);
            assert!(y >= last, "{i}");
            last = y;
        }
    }

    /// The compute and render passes parse and validate.
    #[test]
    fn the_passes_validate() {
        for source in [COMPUTE_WGSL, RENDER_WGSL] {
            let module = naga::front::wgsl::parse_str(source).expect("parses");
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .expect("validates");
        }
    }

    /// RENDER-01-R38-xgi38-4: the HDR key runs from the day's to the night's in log space, and
    /// the night's exposure leaves a dark picture dark (no lift above the upper bound).
    #[test]
    fn the_hdr_key_runs_from_day_to_night() {
        use crate::xtune::{K, KNOBS};
        let day = KNOBS[K::KeyDay as usize].def;
        let night = KNOBS[K::KeyNight as usize].def;
        assert!((hdr_key(0.0) - day).abs() < 1e-5);
        assert!((hdr_key(1.0) - night).abs() < 1e-5);
        assert!((hdr_key(0.5) - (day * night).sqrt()).abs() < 1e-4);
        let top = KNOBS[K::ExposureMax as usize].def;
        assert!(hdr_exposure(1e-4, 1.0) <= top + 1e-6);
        // A moonlit picture at the night's key keeps exposure 1.
        assert!((hdr_exposure(night, 1.0) - 1.0).abs() < 1e-4);
    }

    /// Night stays night: the exposure never leaves its bounds, and a day meadow keeps 1.
    #[test]
    fn the_exposure_is_bounded() {
        assert!((target_exposure(KEY) - 1.0).abs() < 1e-5);
        assert_eq!(target_exposure(0.0), EXPOSURE.1);
        assert_eq!(target_exposure(10.0), EXPOSURE.0);
    }
}
