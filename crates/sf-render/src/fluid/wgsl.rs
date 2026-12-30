// SPDX-License-Identifier: GPL-3.0-or-later
//! The fluid water's shaders (RENDER-01-15, ours): the compute passes (the ocean tiles, the
//! ripple simulation's shift, step and surface) and the water's vertex and fragment stages.
//!
//! [`FLUID_COMMON`] is shared: the `Fluid` uniform and the field lookups. The compute module
//! binds it at group 0 ([`compute_source`]); the render module (after the world's
//! `COMMON_WGSL`) at group 3 ([`render_source`]).

/// The `Fluid` uniform and the lookups both modules use. The module that includes it declares
/// `fluid` and `field_a`.
pub const FLUID_COMMON: &str = r#"
// The fluid's frame (`crate::fluid::gpu::FluidUniform`):
// window = (corner x, corner z, texel size, texels a side) of the ripple simulation;
// step = (shift x, shift z in texels, the step's seconds, the time);
// cascade = (tile 0 size, tile 1 size, the lakes' share of tile 1, choppiness);
// grid = (the sea grid's centre x, z, its spacing, its core rings);
// grid2 = (the grid's growth tau, the sea level, the ripples' top speed, disturbances);
// shore = (the shore waves' amplitude, wavelength, speed, the lakes' share);
// look = (refraction on, viewport width, height, base reflectance);
// sea_absorb / lake_absorb = (absorption per unit r, g, b; the body's share of the fog colour);
// tone = (night chroma, detail normal strength, caustics, foam);
// layers_sea / layers_lake / sizes: the original's two normal layers (offsets, repeat sizes);
// map = (cell size, cells a side, field present, debug view); lake_waves = (the wind train's
// density, amplitude, the two trains' phases, each wrapped at its own turn);
// wind = (direction x, z, speed, -); reflection = (plane height, present, distortion, depth
// resolved); sea = (the look 0 calm / 1 swell / 2 magic / 3 flash, the lightning flash, the sea
// fog's scale over the land's fog curve — the weather's `oceanfog` (RENDER-03-14), -);
// depth_range = (near, far, -, -);
// align = (cos, sin of the turn from the baked spectrum's wind to the resolved wind, the pivot
// x, z — round 39 I7; (1, 0) reads the tiles as baked);
// calm = (the fine detail maps' strength, the mini ripples' strength, 1 when the surface is turned
// to the wind (Modern: one direction source, round 39 I7), the mirror lookup's greatest carry as
// a share of its reach - the clamp `mirror_point` holds to, PERF-01-WATER-16).
struct Fluid {
    window: vec4<f32>,
    step: vec4<f32>,
    cascade: vec4<f32>,
    grid: vec4<f32>,
    grid2: vec4<f32>,
    shore: vec4<f32>,
    look: vec4<f32>,
    sea_absorb: vec4<f32>,
    lake_absorb: vec4<f32>,
    tone: vec4<f32>,
    layers_sea: vec4<f32>,
    layers_lake: vec4<f32>,
    sizes: vec4<f32>,
    map: vec4<f32>,
    lake_waves: vec4<f32>,
    wind: vec4<f32>,
    reflection: vec4<f32>,
    sea: vec4<f32>,
    depth_range: vec4<f32>,
    align: vec4<f32>,
    calm: vec4<f32>,
};

const G: f32 = 9.81;
const TAU: f32 = 6.2831853;
const PATTERN_CELLS: f32 = 8.0;
// The ripple simulation's slopes drawn a little steeper than they are (ours, RENDER-01-23: the
// owner's "calm water"; 2.5 read as a storm from the standard camera).
const RIPPLE_SHADING: f32 = 1.3;
// How far under the ground the drawn surface stays where the ground reaches it, world units
// (ours, RENDER-01-28): the engine's water is a flat plane, so a crest cannot climb the bank and
// the waterline stays where the ground crosses the level.
const SHORE_CLEARANCE: f32 = 0.05;
// NEAR_WATER_NEAR/NEAR_WATER_FAR come in as generated constants (`near_water_wgsl`), shared with
// the Rust side (`fluid::NEAR_WATER_*`, one constant, no drift). `fs_water` scales the sea's
// mirror and the simulation's wake/splash slopes by `near_gain` over the band; a lake is always
// near-scale and keeps everything. `LAKE_QUALITY_REACH` comes with them (`fluid::LAKE_QUALITY_REACH`):
// how much further out the on-map water keeps its high-quality look than the sea's own bands.

// The ground (bilinear over the grid points), the water level (the cell's) and whether a lake's
// own surface covers the point at a point; the void (past the coast's last half cell) and the
// world off the map are very deep. The lake flag (`x.w` of the field, round 36) lets the sea's
// grid leave a lake's cells to the lake's own mesh (finding 5).
fn ground_level(p: vec2<f32>) -> vec3<f32> {
    let sea = fluid.grid2.y;
    if (fluid.map.z < 0.5) {
        return vec3<f32>(-1000.0, sea, 0.0);
    }
    let size = vec2<f32>(textureDimensions(field_a));
    // Beyond the map the edge texels hold (round 48, the horizon sparkles' last root): the
    // guard's -1000 against the edge cells' own ground put a jagged depth discontinuity into
    // the far field - the sea grid's vertices cross the map's rectangular edge inside one
    // triangle, and the interpolated ground drew a static speckle along the sea's horizon. The
    // field clamps to its edge texels instead, so the water past the map continues the edge's
    // ground and no boundary remains.
    let g = clamp(p / fluid.map.x, vec2<f32>(0.0), size - 2.0);
    let base = floor(g);
    let f = g - base;
    let c = vec2<i32>(base);
    let a = textureLoad(field_a, c, 0);
    let b = textureLoad(field_a, c + vec2<i32>(1, 0), 0);
    let d = textureLoad(field_a, c + vec2<i32>(0, 1), 0);
    let e = textureLoad(field_a, c + vec2<i32>(1, 1), 0);
    // The drawn ground and the void's share (`crate::fluid::deep_ground`): the void is drawn at
    // height 0 but stands for deep water past its first half cell.
    let gv = mix(mix(a.xz, b.xz, f.x), mix(d.xz, e.xz, f.x), f.y);
    let t = smoothstep(0.5, 1.0, gv.y);
    return vec3<f32>(gv.x - 1000.0 * t, a.y, a.w);
}

fn hash_cell(c: vec2<i32>) -> u32 {
    var h = (u32(c.x) * 1597334677u) ^ (u32(c.y) * 3812015801u);
    h = h * 2654435769u;
    h = h ^ (h >> 16u);
    h = h * 2246822507u;
    h = h ^ (h >> 13u);
    return h;
}

fn hash01(c: vec2<i32>, salt: u32) -> f32 {
    return f32((hash_cell(c) ^ (salt * 668265263u)) & 16777215u) / 16777216.0;
}

// Smooth value noise in 0..1.
fn noise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = p - i;
    let c = vec2<i32>(i);
    let u = f * f * (vec2<f32>(3.0) - 2.0 * f);
    let a = hash01(c, 0u);
    let b = hash01(c + vec2<i32>(1, 0), 0u);
    let d = hash01(c + vec2<i32>(0, 1), 0u);
    let e = hash01(c + vec2<i32>(1, 1), 0u);
    return mix(mix(a, b, u.x), mix(d, e, u.x), u.y);
}
"#;

/// The compute passes: the ocean's two tiles, and the ripple simulation's shift, step and
/// surface.
const COMPUTE: &str = r#"
@group(0) @binding(0) var<uniform> fluid: Fluid;
// Per tile WAVES waves: (k x, k z, amplitude, phase).
@group(0) @binding(1) var<storage, read> waves: array<vec4<f32>>;
// The tiles: (displacement x, y, z, Jacobian) and (slope x, slope z, d Dx/dx, d Dz/dz).
@group(0) @binding(2) var ocean_a_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(3) var ocean_b_out: texture_storage_2d_array<rgba16float, write>;
// The simulation's state: (height, vertical speed, foam, wet).
@group(0) @binding(4) var state_in: texture_2d<f32>;
@group(0) @binding(5) var state_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(6) var field_a: texture_2d<f32>;
// Per disturbance two entries: (x, z, radius, force) and (foam per second, -, -, -).
@group(0) @binding(7) var<storage, read> pokes: array<vec4<f32>>;
// What the water is drawn from: (height, d/dx, d/dz, foam).
@group(0) @binding(8) var surface_out: texture_storage_2d<rgba16float, write>;
// The caustics' and the foam's cell patterns, one repeat of PATTERN_CELLS cells.
@group(0) @binding(9) var patterns_out: texture_storage_2d<rgba16float, write>;

// Animated Voronoi with a period of `period` cells: (nearest distance, second nearest -
// nearest).
fn cells(p: vec2<f32>, t: f32, period: i32) -> vec2<f32> {
    let i = floor(p);
    let f = p - i;
    var d1 = 8.0;
    var d2 = 8.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let o = vec2<f32>(f32(x), f32(y));
            let c = ((vec2<i32>(i + o) % period) + vec2<i32>(period)) % period;
            let h = vec2<f32>(hash01(c, 1u), hash01(c, 2u));
            let q = o + vec2<f32>(0.5) + 0.42 * sin(vec2<f32>(t) * (0.6 + h) + TAU * h) - f;
            let d = dot(q, q);
            if (d < d1) {
                d2 = d1;
                d1 = d;
            } else if (d < d2) {
                d2 = d;
            }
        }
    }
    return vec2<f32>(sqrt(d1), sqrt(d2) - sqrt(d1));
}

// The patterns: the caustics' net (cell edges, drifting at 0.8) and the foam's bubbles (cell
// centres, drifting at 0.4), PATTERN_CELLS cells a repeat.
@compute @workgroup_size(8, 8, 1)
fn cs_patterns(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(patterns_out);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let q = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / f32(size.x) * PATTERN_CELLS;
    let t = fluid.step.w;
    let n = i32(PATTERN_CELLS);
    let edge = cells(q, t * 0.8, n).y;
    let bubble = cells(q + vec2<f32>(0.37, 0.71), t * 0.4, n).x;
    textureStore(patterns_out, vec2<i32>(id.xy), vec4<f32>(edge, bubble, 0.0, 0.0));
}

const WAVES: u32 = 64u;
// How fast the foam fades, seconds; the gentle pull back to rest, 1/s^2.
const FOAM_LIFE: f32 = 3.0;
const RESTORE: f32 = 0.6;

@compute @workgroup_size(8, 8, 1)
fn cs_ocean(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(ocean_a_out);
    if (id.x >= size.x || id.y >= size.y || id.z > 1u) {
        return;
    }
    let tile = select(fluid.cascade.x, fluid.cascade.y, id.z == 1u);
    let p = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / f32(size.x) * tile;
    let t = fluid.step.w;
    let q = fluid.cascade.w;
    var d = vec3<f32>(0.0);
    var slope = vec2<f32>(0.0);
    var dxx = 0.0;
    var dzz = 0.0;
    var dxz = 0.0;
    for (var i = 0u; i < WAVES; i = i + 1u) {
        let w = waves[id.z * WAVES + i];
        let k = w.xy;
        let kl = max(length(k), 1e-5);
        let dir = k / kl;
        let a = w.z;
        let theta = dot(k, p) - sqrt(G * kl) * t + w.w;
        let s = sin(theta);
        let c = cos(theta);
        d = d + vec3<f32>(-q * a * dir.x * s, a * c, -q * a * dir.y * s);
        slope = slope - a * k * s;
        dxx = dxx - q * a * dir.x * k.x * c;
        dzz = dzz - q * a * dir.y * k.y * c;
        dxz = dxz - q * a * dir.x * k.y * c;
    }
    let jacobian = (1.0 + dxx) * (1.0 + dzz) - dxz * dxz;
    textureStore(ocean_a_out, vec2<i32>(id.xy), i32(id.z), vec4<f32>(d, jacobian));
    textureStore(ocean_b_out, vec2<i32>(id.xy), i32(id.z), vec4<f32>(slope, dxx, dzz));
}

fn window_point(c: vec2<i32>) -> vec2<f32> {
    return fluid.window.xy + (vec2<f32>(c) + vec2<f32>(0.5)) * fluid.window.z;
}

// The window moved by `step.xy` texels: carry the state along.
@compute @workgroup_size(8, 8, 1)
fn cs_shift(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = i32(fluid.window.w);
    let c = vec2<i32>(id.xy);
    if (c.x >= n || c.y >= n) {
        return;
    }
    let src = c + vec2<i32>(fluid.step.xy);
    var s = vec4<f32>(0.0);
    if (src.x >= 0 && src.y >= 0 && src.x < n && src.y < n) {
        s = textureLoad(state_in, src, 0);
    }
    textureStore(state_out, c, s);
}

// A neighbour's height for the Laplacian: open (still water) past the window, the centre's own
// height where the neighbour is dry ground (the wave reflects off it).
fn neighbour(c: vec2<i32>, n: i32, centre: f32) -> f32 {
    if (c.x < 0 || c.y < 0 || c.x >= n || c.y >= n) {
        return 0.0;
    }
    let s = textureLoad(state_in, c, 0);
    return select(centre, s.x, s.w > 0.5);
}

// One step of the damped wave equation: speed sqrt(g depth) capped, symplectic Euler.
@compute @workgroup_size(8, 8, 1)
fn cs_step(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = i32(fluid.window.w);
    let c = vec2<i32>(id.xy);
    if (c.x >= n || c.y >= n) {
        return;
    }
    let dt = fluid.step.z;
    let dx = fluid.window.z;
    let p = window_point(c);
    let gl = ground_level(p);
    let depth = gl.y - gl.x;
    let s = textureLoad(state_in, c, 0);
    if (depth <= 0.0) {
        textureStore(state_out, c, vec4<f32>(0.0, 0.0, s.z * exp(-dt / FOAM_LIFE), 0.0));
        return;
    }
    let lap = neighbour(c + vec2<i32>(1, 0), n, s.x) + neighbour(c - vec2<i32>(1, 0), n, s.x)
        + neighbour(c + vec2<i32>(0, 1), n, s.x) + neighbour(c - vec2<i32>(0, 1), n, s.x)
        - 4.0 * s.x;
    let speed = min(sqrt(G * depth), fluid.grid2.z);
    var v = s.y + dt * (speed * speed * lap / (dx * dx) - RESTORE * s.x);
    var foam = s.z * exp(-dt / FOAM_LIFE);
    let count = u32(fluid.grid2.w);
    for (var i = 0u; i < count; i = i + 1u) {
        let a = pokes[2u * i];
        let b = pokes[2u * i + 1u];
        let r2 = dot(p - a.xy, p - a.xy) / (a.z * a.z);
        if (r2 < 9.0) {
            let w = exp(-r2);
            v = v + dt * a.w * w;
            foam = foam + dt * b.x * w;
        }
    }
    // Damping: a little everywhere, much in the shallows (the waves break and die), and a
    // sponge along the window's edge so nothing reflects off it.
    let edge = f32(min(min(c.x, c.y), min(n - 1 - c.x, n - 1 - c.y)));
    let sponge = 1.0 - smoothstep(0.0, 24.0, edge);
    let shallow = 1.0 - smoothstep(0.02, 0.25, depth);
    v = v * exp(-dt * (0.25 + 5.0 * shallow + 30.0 * sponge));
    // The surface never parts from the bottom nor climbs much: a deep push is a crater's worth.
    let h = clamp(s.x + dt * v, -0.7 * depth, 0.45);
    // Foam where the water moves fast, and where it breaks in the shallows.
    foam = foam + dt * (0.8 * max(abs(v) - 0.35, 0.0) + 1.5 * shallow * min(abs(v) * 4.0, 1.0));
    textureStore(state_out, c, vec4<f32>(h, v, clamp(foam, 0.0, 1.0), 1.0));
}

// The surface the water is drawn from: the height, its gradient and the foam, fading out
// towards the window's edge.
@compute @workgroup_size(8, 8, 1)
fn cs_surface(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = i32(fluid.window.w);
    let c = vec2<i32>(id.xy);
    if (c.x >= n || c.y >= n) {
        return;
    }
    let lo = vec2<i32>(0);
    let hi = vec2<i32>(n - 1);
    let s = textureLoad(state_in, c, 0);
    let l = textureLoad(state_in, clamp(c - vec2<i32>(1, 0), lo, hi), 0).x;
    let r = textureLoad(state_in, clamp(c + vec2<i32>(1, 0), lo, hi), 0).x;
    let d = textureLoad(state_in, clamp(c - vec2<i32>(0, 1), lo, hi), 0).x;
    let u = textureLoad(state_in, clamp(c + vec2<i32>(0, 1), lo, hi), 0).x;
    let dx = fluid.window.z;
    let edge = f32(min(min(c.x, c.y), min(n - 1 - c.x, n - 1 - c.y)));
    let fade = smoothstep(4.0, 32.0, edge);
    textureStore(surface_out, c, vec4<f32>(s.x, (r - l) / (2.0 * dx), (u - d) / (2.0 * dx), s.z) * fade);
}
"#;

/// The water's vertex and fragment stages.
const RENDER: &str = r#"
// `material` is the body's: its colour (the script's bytes, encoded) and `shading.y` 1 sea,
// 2 lake. The struct is `ColorUniform`'s (a uniform block is matched whole), so it carries the
// lanes the water does not read.
struct Material {
    color: vec4<f32>,
    uv_scale: vec2<f32>,
    alpha_cut: f32,
    fog_mode: f32,
    shading: vec4<f32>,
    sway: vec4<f32>,
    swing: vec4<f32>,
    specular: vec4<f32>,
    normal: vec4<f32>,
    emission: vec4<f32>,
};
@group(1) @binding(0) var t_unused: texture_2d<f32>;
@group(1) @binding(1) var s_unused: sampler;
@group(1) @binding(2) var<uniform> material: Material;

@group(3) @binding(0) var<uniform> fluid: Fluid;
// The original's two water normal maps (`waternormal`, `waternormal2`): the finest detail.
@group(3) @binding(1) var detail_a: texture_2d<f32>;
@group(3) @binding(2) var detail_b: texture_2d<f32>;
@group(3) @binding(3) var wrap_sampler: sampler;
// (ground, level, -, -) per grid point / cell, and (shore distance, its gradient x, z, -) per cell.
@group(3) @binding(4) var field_a: texture_2d<f32>;
@group(3) @binding(5) var field_b: texture_2d<f32>;
@group(3) @binding(6) var edge_sampler: sampler;
@group(3) @binding(7) var ocean_a: texture_2d_array<f32>;
@group(3) @binding(8) var ocean_b: texture_2d_array<f32>;
@group(3) @binding(9) var ripples: texture_2d<f32>;
// The opaque scene behind the water (the multisampled pass resolved), for the refraction.
@group(3) @binding(10) var scene_colour: texture_2d<f32>;
// The animated cell patterns (`cs_patterns`): (edge distance, nearest distance, -, -).
@group(3) @binding(11) var patterns: texture_2d<f32>;
// The planar reflection of the scene at the water's own screen position (RENDER-01-23), and the
// opaque pass's depth as linear eye distances (the soft shoreline).
@group(3) @binding(12) var reflection_map: texture_2d<f32>;
@group(3) @binding(13) var scene_depth: texture_2d<f32>;
// The original lakes' 64 bump frames in an 8 x 8 atlas (lane classic-r39, C8).
@group(3) @binding(14) var lake_frames: texture_2d<f32>;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

// `weights` = (lake, the coarse tile's share, the fine tile's, the height over the level).
struct WaterOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) base: vec2<f32>,
    @location(2) level: f32,
    @location(3) light_pos: vec4<f32>,
    @location(4) weights: vec4<f32>,
    @location(5) swell: vec2<f32>,
    // The sea's swell before the shore weakens it (its height over its share), for the surge.
    @location(6) raw: f32,
};

// The sea's swell scale (ours, RENDER-01-26): the wild study's storm grows the sampled ocean
// tiles, in the vertex (the drawn surface) and the fragment (its slopes) alike so they agree.
// The director's chop (`fluid.sea.w`, the wind raises it) scales the fine cascade fully - the
// wind's energy lands in short waves - but the coarse cascade (5.5..160 m wavelengths) only up
// to [`SWELL_COARSE_CAP`]: the whole plane heaving with one giant slow train was the round-40
// "gelatine" (J11), so the storm's growth goes to the capillary band (J11: `wind_ripples`)
// instead of the long swell.
fn sea_chop() -> f32 {
    return max(fluid.sea.w, 0.0);
}

fn sea_swell() -> f32 {
    // The wild looks' swell, times the director's sea state (RENDER-03-18: the wind raises it).
    return select(1.0, 3.2, fluid.sea.x > 0.5) * sea_chop();
}

fn sea_swell_coarse() -> f32 {
    return select(1.0, 3.2, fluid.sea.x > 0.5) * min(sea_chop(), SWELL_COARSE_CAP);
}

// The coarse cascade's growth cap (ours, J11): past it the sea keeps its swell and the wind
// reads as chop, not as a heaving plane. Calm water (chop <= 1.6) is untouched.
const SWELL_COARSE_CAP: f32 = 1.6;

// The wind's capillary ripples (ours, J11): two short trains travelling down the wind (the
// second a little across it), fast phases so they run like wind waves, their amplitude on the
// calm curve `((speed - 2) / 12)` - exactly zero at the calm mirror (RENDER-03-12's curve).
// Slopes only: a few centimetres of height, read through the normals.
fn wind_ripples(p: vec2<f32>, t: f32, foot: f32) -> vec2<f32> {
    let rise = clamp((fluid.wind.z - 2.0) / 12.0, 0.0, 1.0);
    if (rise <= 0.0) {
        return vec2<f32>(0.0);
    }
    let wd = normalize(fluid.wind.xy);
    let ca = 0.98387014;  // cos 0.18
    let sa = 0.17902957;  // sin 0.18
    let wd2 = vec2<f32>(ca * wd.x - sa * wd.y, sa * wd.x + ca * wd.y);
    let a = rise * 0.05;
    let k1 = 6.2831853 / 2.1;  // a 2.1 m train
    let k2 = 6.2831853 / 0.9;  // a 0.9 m train
    // Each train fades out where a pixel spans more than half its wavelength, from a sixth of it
    // (the sampling limit; round 45, the distant sea's flicker): a train a pixel cannot resolve
    // aliased into a crawl that the old 0.45..1.6 footprint ramp let through at a grazing view.
    let keep1 = 1.0 - smoothstep(0.35, 1.05, foot);
    let keep2 = 1.0 - smoothstep(0.15, 0.45, foot);
    let s1 = cos(k1 * dot(p, wd) - t * 3.6) * k1 * a * keep1;
    let s2 = cos(k2 * dot(p, wd2) - t * 6.4 + 1.7) * k2 * a * 0.6 * keep2;
    return vec2<f32>(s1) * wd + vec2<f32>(s2) * wd2;
}

// The point whose screen position the planar mirror is sampled at: the water pixel carried along
// the difference between the rippled and the flat reflected ray, at `reflection.z` world units
// and less far out (ours, RENDER-01-26). Projecting the ray keeps the ripple tied to the view; a
// screen-space share would slide the whole mirror picture.
//
// The carry is clamped to the frame's bound on it (`fluid.calm.w`,
// `crate::fluid::gpu::mirror_displacement_bound`): the mirror pass is scissored to the water's own
// screen rectangle grown by exactly that bound (PERF-01-WATER-16), so a lookup can never read
// outside what the pass drew. The bound is derived from the shader's own slope terms (the detail
// maps' tilt, the lake's train, the mini ripples, each within -1..1 and eased by terms <= 1), so
// on the shipped water the clamp never binds: it is the guarantee, not the look.
fn mirror_point(world: vec3<f32>, n: vec3<f32>, v: vec3<f32>, dist: f32) -> vec3<f32> {
    let flat = reflect(-v, vec3<f32>(0.0, 1.0, 0.0));
    let reach = fluid.reflection.z * mix(1.0, 0.35, smoothstep(40.0, 700.0, dist));
    let carried = reflect(-v, n) - flat;
    let len = length(carried);
    let cap = fluid.calm.w;
    let held = select(1.0, cap / max(len, 1e-6), len > cap);
    return world + carried * held * reach;
}

// A frame-space lookup (0..1 over the viewed frame) into the mirror target, which covers the frame
// plus a guard band of `MIRROR_GUARD` times the field of view (ours, round 45).
fn mirror_uv(frame_uv: vec2<f32>) -> vec2<f32> {
    let uv = (frame_uv - vec2<f32>(0.5)) / MIRROR_GUARD + vec2<f32>(0.5);
    return clamp(uv, vec2<f32>(0.001), vec2<f32>(0.999));
}

// How much of the planar mirror a pixel takes, the rest being the sky (ours, RENDER-01-26). The
// pixel's level against the mirrored plane, its distance and its facing are continuous weights,
// so the water never switches between with and without a reflection.
fn mirror_weight(level: f32, plane: f32, distance: f32, normal_y: f32) -> f32 {
    let level_w = 1.0 - smoothstep(0.10, 0.45, abs(level - plane));
    let far_w = 1.0 - smoothstep(700.0, 2200.0, distance);
    let face_w = smoothstep(0.35, 0.85, normal_y);
    return clamp(level_w * far_w * face_w, 0.0, 1.0);
}

fn ripple(p: vec2<f32>) -> vec4<f32> {
    let uv = (p - fluid.window.xy) / (fluid.window.z * fluid.window.w);
    if (uv.x <= 0.0 || uv.y <= 0.0 || uv.x >= 1.0 || uv.y >= 1.0) {
        return vec4<f32>(0.0);
    }
    return textureSampleLevel(ripples, edge_sampler, uv, 0.0);
}

fn shore_at(p: vec2<f32>) -> vec4<f32> {
    if (fluid.map.z < 0.5) {
        return vec4<f32>(1000.0, 0.0, 0.0, 0.0);
    }
    // Clamped past the map like `ground_level` (round 48): the water beyond the edge continues
    // the edge cells' shore distance instead of stepping to the no-shore sentinel on the same
    // triangles that cross the boundary.
    let uv = clamp(p / (fluid.map.x * fluid.map.y), vec2<f32>(0.0), vec2<f32>(1.0));
    return textureSampleLevel(field_b, edge_sampler, uv, 0.0);
}

// The waves that run up a shelving shore: (height, its gradient x, z, foam). They build over
// the last stretch before the shore (the distance field `sh`) where the water is shallow
// (`depth`: a cliff in deep water has none), steepen at the front and are spent at the
// waterline; noise varies them along the shore and breaks their crests into lengths.
fn shore_wave(p: vec2<f32>, sh: vec4<f32>, lake: bool, depth: f32) -> vec4<f32> {
    var reach = 28.0;
    var amp = fluid.shore.x;
    var lambda = fluid.shore.y;
    if (lake) {
        reach = 9.0;
        amp = amp * fluid.shore.w;
        lambda = lambda / 3.0;
    }
    let d = sh.x;
    if (d >= reach || d <= 0.0) {
        return vec4<f32>(0.0);
    }
    let shoal = 1.0 - smoothstep(0.8, 3.5, depth);
    if (shoal <= 0.0) {
        return vec4<f32>(0.0);
    }
    let k = TAU / lambda;
    let t = fluid.step.w;
    let n = noise2(p * 0.035 + vec2<f32>(t * 0.013, 0.0));
    let lengths = smoothstep(0.25, 0.65, noise2(p * 0.09 + vec2<f32>(t * 0.05, -t * 0.03)));
    let phase = k * d + k * fluid.shore.z * t + n * 4.0;
    let rise = smoothstep(reach, reach * 0.3, d);
    let spent = smoothstep(0.0, 2.5, d);
    let skew = 0.75 * rise;
    let ph = phase + skew * cos(phase);
    let s = 0.5 + 0.5 * cos(ph);
    let crest = s * s * s;
    let a = amp * rise * spent * shoal * (0.35 + 0.65 * lengths) * (0.55 + 0.45 * n);
    let dcrest = 3.0 * s * s * (-0.5 * sin(ph)) * k * (1.0 - skew * sin(phase));
    let foam = rise * rise * smoothstep(0.6, 0.95, s) * (1.0 - smoothstep(4.0, 16.0, d)) * spent
        * shoal * lengths * select(1.0, 0.3, lake);
    return vec4<f32>(a * (crest - 0.2), a * dcrest * sh.yz, foam);
}

// The sea's swell weakens towards the shore.
fn sea_share(d: f32) -> f32 {
    return mix(0.3, 1.0, smoothstep(0.0, 30.0, d));
}

// The topdown mini ripples (the owner's round-33 finding): short wind-carried waves that take
// over where the fine detail fades, so the on-map water reads as water at every zoom. Two
// travelling pairs, one along the wind and one a little across it; the slopes are small - they
// texture the surface seen from above, they do not raise it.
fn mini_ripples(p: vec2<f32>, t: f32) -> vec2<f32> {
    let wd = normalize(fluid.wind.xy);
    let across = vec2<f32>(-wd.y, wd.x);
    let k1 = TAU / 2.6;
    let k2 = TAU / 4.1;
    let ph1 = k1 * dot(p, wd) - t * 2.2;
    let ph2 = k2 * dot(p, across * 0.31 + wd * 0.95) - t * 1.7;
    return 0.012 * k1 * cos(ph1) * wd + 0.008 * k2 * cos(ph2) * normalize(across * 0.31 + wd * 0.95);
}

// The baked swell turned to the resolved wind (ours, round 39 I7). The ocean's spectrum is solved
// once, for the shipped layer's wind; the director's wind turns the train, the ripples and the
// mini ripples, and the swell used to keep running the baked way underneath them - two wave sets
// crossing, the owner's "caro pattern". The tiles are periodic, so reading them in a turned
// frame is a rotated copy of the same spectrum: `spec_p` takes a world point into the baked
// frame, `spec_v` a vector of the baked frame (a slope, a displacement) back to the world, and
// `spec_d` a per-axis derivative of it. The turn is about the map's centre, so a wind that
// veers swings the pattern slowly instead of sweeping it. (1, 0) leaves every read untouched.
fn spec_p(p: vec2<f32>) -> vec2<f32> {
    let c = fluid.align.x;
    let s = fluid.align.y;
    if (c == 1.0 && s == 0.0) {
        return p;
    }
    let q = p - fluid.align.zw;
    return vec2<f32>(c * q.x + s * q.y, -s * q.x + c * q.y) + fluid.align.zw;
}

fn spec_v(v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(fluid.align.x * v.x - fluid.align.y * v.y, fluid.align.y * v.x + fluid.align.x * v.y);
}

fn spec_d(d: vec2<f32>) -> vec2<f32> {
    let c2 = fluid.align.x * fluid.align.x;
    let s2 = fluid.align.y * fluid.align.y;
    return vec2<f32>(c2 * d.x + s2 * d.y, s2 * d.x + c2 * d.y);
}

fn ring_radius(rho: f32) -> f32 {
    let core = fluid.grid.w;
    let s = fluid.grid.z;
    if (rho <= core) {
        return s * rho;
    }
    let tau = fluid.grid2.x;
    return s * (core + tau * (exp(min((rho - core) / tau, 80.0)) - 1.0));
}

// The second sample of the fine tile: rotated 36 degrees and 1.618034 times larger (ours,
// RENDER-01-23). With the first sample it has no visible period near the camera.
fn fine_uv(p: vec2<f32>) -> vec2<f32> {
    // Turned to the wind (Modern, round 39 I7), the second sample keeps the tile's orientation:
    // a copy rotated 36 degrees carries its waves 36 degrees off the wind, a second wave set
    // crossing the first at that angle. The irrational 1.618034 scale and the offset alone
    // already keep the two samples from sharing a period.
    if (fluid.calm.z > 0.5) {
        return p / (fluid.cascade.y * 1.618034) + vec2<f32>(0.37, 0.71);
    }
    let c = 0.80901699;
    let s = 0.58778525;
    let q = vec2<f32>(c * p.x - s * p.y, s * p.x + c * p.y);
    return q / (fluid.cascade.y * 1.618034) + vec2<f32>(0.37, 0.71);
}

// How far under the ground the sea's grid sinks over a lake's own cells, world units (ours,
// round 36): enough that the terrain always occludes it, so the sea's plane never covers a pond
// or lake (finding 5).
const SEA_LAKE_SINK: f32 = 20.0;

fn place(xz: vec2<f32>, level: f32, lake: bool) -> WaterOut {
    // The original water (lane classic-r39, C8): the engine's planes - the ocean flat at its
    // level (its vertex shader 0x00BF3A50 reads no wave), a lake with its own small wave.
    if (frame.classic.x > 0.5) {
        var y = level;
        if (lake) {
            y = y + original_lake_wave(xz, fluid.step.w);
        }
        let world = vec3<f32>(xz.x, y, xz.y);
        var flat: WaterOut;
        flat.clip = frame.view_proj * vec4<f32>(world, 1.0);
        flat.world = world;
        flat.base = xz;
        flat.level = level;
        flat.light_pos = frame.light_vp * vec4<f32>(world, 1.0);
        flat.weights = vec4<f32>(select(0.0, 1.0, lake), 0.0, 0.0, y - level);
        flat.swell = vec2<f32>(0.0);
        flat.raw = 0.0;
        return flat;
    }
    let eye_dist = distance(vec3<f32>(xz.x, level, xz.y), frame.eye.xyz);
    let gl = ground_level(xz);
    let depth = level - gl.x;
    let sh = shore_at(xz);
    var w0 = 0.0;
    var w1 = fluid.cascade.z;
    // The swell weights the fragment reads leave out the shore's depth fade (render2-r66): the
    // fragment applies it from its own depth (`fs_water`, `shore_k`). Faded per vertex, the
    // weights ramped linearly across each grid triangle between a wet and a dry vertex, and the
    // shore band's foam and slope drew a sawtooth, one tooth per vertex (`shoreline.png`).
    var out_w0 = 0.0;
    var out_w1 = fluid.cascade.z;
    if (!lake) {
        let share = sea_share(sh.x);
        let s = share * smoothstep(-0.3, 1.0, depth);
        // The coarse cascade's growth caps at SWELL_COARSE_CAP (J11); the fine one carries the
        // storm.
        let far0 = (1.0 - smoothstep(1800.0, 3500.0, eye_dist)) * sea_swell_coarse();
        let far1 = (1.0 - smoothstep(90.0, 280.0, eye_dist)) * sea_swell();
        w0 = s * far0;
        out_w0 = share * far0;
        if (i32(fluid.map.w + 0.5) == 18) { w0 = 0.0; out_w0 = 0.0; }
        w1 = s * far1;
        out_w1 = share * far1;
    }
    var off = vec3<f32>(0.0);
    let sp = spec_p(xz);
    let coarse = textureSampleLevel(ocean_a, wrap_sampler, sp / fluid.cascade.x, 0, 0.0).xyz;
    off = off + coarse * w0;
    // The fine tile plus a second, rotated sample at an irrational 1.618034 scale (ours,
    // RENDER-01-23): the 23.7-unit tile alone would visibly repeat near the camera.
    let fine = textureSampleLevel(ocean_a, wrap_sampler, sp / fluid.cascade.y, 1, 0.0).xyz;
    let fine2 = textureSampleLevel(ocean_a, wrap_sampler, fine_uv(sp), 1, 0.0).xyz;
    off = off + (fine * 0.7 + fine2 * 0.3) * w1;
    // The horizon flattens with the distance (round 48, the r45 "single-pixel sparkles"): the
    // far field's displaced silhouette saw the sea-sky boundary into a two-row band of
    // single-pixel specks that never fully calmed (the r45 fit calmed the shading, not the
    // geometry). The displacement dies to a flat plane across 900..1800 units — the shading
    // keeps its swell (the weight `w0` below is unchanged) and the near sea is untouched.
    let still = 1.0 - smoothstep(SEA_STILL_NEAR, SEA_STILL_FAR, eye_dist);
    off = off * still;
    // The baked frame's horizontal displacement, turned to the world's.
    let turned = spec_v(vec2<f32>(off.x, off.z));
    off = vec3<f32>(turned.x, off.y, turned.y);
    off.y = off.y + ripple(xz).x + shore_wave(xz, sh, lake, depth).x;
    var swell = vec2<f32>(0.0);
    if (lake) {
        // `Lake.Water:SetWaves(density, amplitude, speed)` as the wind's travelling train (the
        // owner's round-33 finding): both waves run with the wind (the second a little across
        // it) at `WIND_RIPPLE_FREQUENCY` of the data's density - a quarter - so the crests run
        // four times longer and the surface reads as a train travelling down the wind instead
        // of a pulsing chop across fixed diagonals. The amplitude and the phase speed stay the
        // data's; the two phases arrive wrapped each at its own turn (the clock finding: the
        // shared phase used to wrap under the second wave's irrational speed ratio, so the
        // surface jumped every 10 s), and the ratio itself lives in the second phase now.
        let d = fluid.lake_waves.x;
        let a = fluid.lake_waves.y;
        let wd = normalize(fluid.wind.xy);
        let ca = 0.98387014;  // cos 0.18
        let sa = 0.17902957;  // sin 0.18
        let wd2 = vec2<f32>(ca * wd.x - sa * wd.y, sa * wd.x + ca * wd.y);
        let ph1 = d * dot(xz, wd) + fluid.lake_waves.z;
        let ph2 = d * dot(xz, wd2) + fluid.lake_waves.w;
        off.y = off.y + a * (0.6 * sin(ph1) + 0.4 * sin(ph2));
        swell = a * d * (0.6 * cos(ph1) * wd + 0.4 * cos(ph2) * wd2);
    }
    // At the waterline the surface settles to its level, so its edge stays under the bank, and it
    // stays `SHORE_CLEARANCE` under the ground it rests on (ours, RENDER-01-28): the engine's water
    // is a flat plane at the body's level (RENDER-01-13), so a crest cannot climb over the bank -
    // and where the surface crosses the slope at all, the gap between two grid vertices is an
    // opening over dry ground in the pattern of the grid's own triangles, with the lapping foam and
    // the shallow caustics filling it white. A clearance under the ground (not a share of the
    // depth: the lift and the ground are interpolated alike, so a fixed gap holds between the
    // vertices too) leaves the edge where the ground crosses the level, as a plane's would.
    let wet = smoothstep(-0.1, 0.4, depth);
    // The crest light reads the lift before the shore's fade and clamp; the fragment fades it by
    // its own depth (the sawtooth note above).
    let lift = off.y;
    off = off * wet;
    off.y = min(off.y, depth - SHORE_CLEARANCE);
    swell = swell * wet;
    let world = vec3<f32>(xz.x + off.x, level + off.y, xz.y + off.z);
    var out: WaterOut;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.base = xz;
    out.level = level;
    out.light_pos = frame.light_vp * vec4<f32>(world, 1.0);
    out.weights = vec4<f32>(select(0.0, 1.0, lake), out_w0, out_w1, lift);
    out.swell = swell;
    out.raw = select(coarse.y, 0.0, lake);
    return out;
}

// The sea: the camera-following grid (each vertex its integer ring position).
@vertex
fn vs_sea(in: VsIn, inst: Instance) -> WaterOut {
    let ij = in.position.xz;
    let rho = max(abs(ij.x), abs(ij.y));
    var xz = fluid.grid.xy;
    if (rho > 0.0) {
        // The outermost ring is the skirt to the horizon (vis-ocean-r48, RENDER-01-36): the sea
        // used to stop at the grid's reach, under the horizon from any raised camera.
        var radius = ring_radius(rho);
        if (rho >= SEA_GRID_HALF) {
            radius = SEA_HORIZON;
        }
        xz = xz + ij / rho * radius;
    }
    let gl = ground_level(xz);
    // A lake's own cells belong to the lake's mesh (round 36, finding 5: the pond north of the
    // monument read as the sea's plane, so a lake's quality reach never showed there). The sea's
    // grid sinks under the ground over those cells, so the terrain occludes it and the sea's
    // plane can never cover a lake, whatever the lake's level is against the sea's.
    var out: WaterOut;
    if (gl.z > 0.5) {
        out = place(xz, gl.y - SEA_LAKE_SINK, true);
    } else {
        out = place(xz, fluid.grid2.y, false);
    }
    // The skirt runs past the camera's far plane: its depth is held just inside it (only a
    // point in front of the camera can exceed it; a point behind keeps its own), so the far
    // triangles are not clipped and nothing on the map, all nearer than the grid's reach, is
    // covered.
    if (out.clip.w > 0.0) {
        out.clip.z = min(out.clip.z, out.clip.w * 0.99999);
    }
    return out;
}

// A lake: its cells at its level.
@vertex
fn vs_lake(in: VsIn, inst: Instance) -> WaterOut {
    let w = model_of(inst) * vec4<f32>(in.position, 1.0);
    return place(w.xz, w.y, true);
}

// A sea drawn at its **own** surface rather than on the camera-following grid (SF2-RENDER-WATER;
// ours): the submesh's vertices at their height, with the sea's look. SF1's ocean keeps `vs_sea`
// and its grid at the engine's own level (0x00893A70, `Ocean:SetLevel`); a scene whose ocean
// bodies carry their own heights (SpellForce 2's 22 `Ocean*` records sit at 6.5..100 world units)
// sets `Material::water_level` and the surface draws here, as a lake does, in the sea's shading.
@vertex
fn vs_sea_body(in: VsIn, inst: Instance) -> WaterOut {
    let w = model_of(inst) * vec4<f32>(in.position, 1.0);
    return place(w.xz, w.y, false);
}

fn tangent_normal(t: texture_2d<f32>, uv: vec2<f32>) -> vec3<f32> {
    return textureSample(t, wrap_sampler, uv).xyz * 2.0 - vec3<f32>(1.0);
}

// The patterns tile (`cs_patterns`): PATTERN_CELLS cells a repeat.
fn pattern(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(patterns, wrap_sampler, uv / PATTERN_CELLS, 0.0);
}

// Caustics: the bright net where two drifting cell patterns' edges meet.
fn caustics(p: vec2<f32>) -> f32 {
    let a = pattern(p * 1.5).x;
    let b = pattern(p * 2.1 + vec2<f32>(3.7, 1.3)).x;
    let e = 1.0 - smoothstep(0.0, 0.22, min(a, b));
    return e * e;
}

// Foam's lace, 0..1: the edges of two drifting cell patterns, with bubbles between.
//
// `foot` is the world size of a pixel (round 45): the lace's two cell patterns are read at level 0,
// so a pixel that spans more than about a third of a cell aliased into a crawling, streaky sparkle
// on the distant sea. Each cell scale gives way to its mean (0.3, measured over the patterns) as
// the footprint passes a third to a whole cell of it; the 0.6 m lace first, the 0.23 m one before.
fn foam_pattern(p: vec2<f32>, t: f32, foot: f32) -> f32 {
    // Warped, so the cells lose their straight edges and the lace streaks.
    let warp = vec2<f32>(noise2(p * 0.9), noise2(p * 0.9 + vec2<f32>(5.2, 1.3))) - vec2<f32>(0.5);
    let q = p + warp * 0.9;
    let a = pattern(q * 1.7 + vec2<f32>(t * 0.05, 0.0));
    let b = pattern(q * 4.3 - vec2<f32>(0.0, t * 0.04));
    let fine_keep = 1.0 - smoothstep(0.075, 0.23, foot);
    let coarse_keep = 1.0 - smoothstep(0.2, 0.6, foot);
    let lace_a = mix(0.3, 1.0 - smoothstep(0.0, 0.3, a.x), coarse_keep);
    let lace_b = mix(0.3, 1.0 - smoothstep(0.0, 0.6, b.y), fine_keep);
    let lace = 0.5 * lace_a + 0.5 * lace_b;
    let patches = smoothstep(0.25, 0.75, noise2(p * 0.6 + vec2<f32>(t * 0.02, 0.0)));
    return clamp(lace * (0.6 + 0.4 * patches), 0.0, 1.0);
}


// ---- The original water (lane classic2-r40, C8; docs/spec/RENDER-08-CLASSIC.md §2) ----
//
// The stock player's GPU takes the shader paths: the ocean (`+0x48`, set when the device has
// ps_1_1, 0x008929F0) draws with the vertex shader 0x00BF3A50 and the pixel shader 0x00BF3D08;
// a lake of the water kind is a `CDrwLakePS11` (0x008BCCC0) drawn with the bump-environment
// pass 0x00BF4950 / 0x00BF4CB0. The world here is the renderer's (y up); the engine's game
// axes are (x, z, y) of it - its up is our y.

// The ocean's shader constants (0x0094E8C0, read in full for renderwater125): the pixel
// constants go through the pixel-constant setter 0x005D0000 at slots 0, 1, 2 - c0 =
// (1,1,1,1) (its .z is the opaque alpha), c1 and c2 below. The vertex constants go through
// the vertex-constant setter 0x005D7830: c2 = the camera position, c41 = argument 3,
// c30 = (0.5,0.5,0.5,0.5), c31 = (a, -a, 0, a + 0.5) from the ocean's +0x44, c32 = the sun
// position, c42 = (2,2,2,2); and through the matrix setter 0x0093FE40: constants 34..37 =
// the renderer's cached 3x4 (0x005F4DF0, expanded by 0x0094E850), and the axis rows
// c38 = (0,1,0,1), c39 = (1,0,0,1), c40 = (0,0,1,1). The c30/c34..c40 chain (the ocean
// vertex shader 0x00BF3A50's operands) builds the texture coordinates' w components from
// the world position; the ocean pixel shader (0x00BF3D08) samples with plain texld, which
// reads only the xy coordinates, so that chain never reaches the colour - ours computes
// the xy samples directly and needs no w. (The lake vertex shader's same chain does reach
// its colour through texm3x3vspec; `original_lake` computes that direction itself.)
const OCEAN_C1: vec3<f32> = vec3<f32>(0.3, 0.3, 0.4);
const OCEAN_C2: vec3<f32> = vec3<f32>(0.05, 0.12, 0.5);
// The ocean grid's texture coordinates: 1.28 per 200-unit cell (0x00893BC0).
const OCEAN_UV_PER_UNIT: f32 = 0.0064;
// The three normal samples are offset by the sun's orbit angle in DEGREES read as uv units,
// doubled by the vertex constant c42 = (2,2,2,2) (0x00BF3A50; c31 = (a, -a, 0, a + 0.5),
// 0x0094E8C0). There is no time-based scroll in the ps_1_1 ocean.
const OCEAN_UV_DOUBLE: f32 = 2.0;
// The half-vector light sits at sun_dir * 5000 on the horizon plane (c32, 0x0094E8C0) - the
// glint sweeps across the sea as the sun crosses the sky.
const OCEAN_LIGHT_DIST: f32 = 5000.0;
// `Ocean:SetFog(0.01, 0)` (AtmoInit): the fog factor 1 / (1 + 0.01 d) + offset (c64).
const OCEAN_FOG_DENSITY: f32 = 0.01;
// The lake's pixel constant c0 (0x00951F10) and its alpha's view term c44 = 0.4.
const LAKE_C0: vec3<f32> = vec3<f32>(0.8, 0.9, 0.8);
const LAKE_VIEW_ALPHA: f32 = 0.4;
// The bump frames: 64 over 3 seconds (0x008BCCC0, 0x00B095E0), one repeat per 4 units
// (0x008BD650).
const LAKE_FRAME_PERIOD: f32 = 3.0;
const LAKE_FRAME_REPEAT: f32 = 4.0;
// The lake's wave (0x008BD650 / 0x008BDBE0 / 0x00BF4950): the phase phi from the cells'
// sines at density 0.8 with the pi/2 scale, displaced 0.1 (the normal slot) x 1.5 (the wave
// direction's length) = 0.15, the direction's angle advancing 0.1 rad a second.
const LAKE_WAVE_AMPLITUDE: f32 = 0.15;
const LAKE_WAVE_DENSITY: f32 = 0.8;
const LAKE_WAVE_TURN: f32 = 0.1;
const LAKE_CELL: f32 = 1.4;

fn to_game(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(v.x, v.z, v.y);
}

fn from_game(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(v.x, v.z, v.y);
}

// The original lake's vertical wave at a point (RENDER-08-CLASSIC rule 9): the vertex's normal
// slot is `(0.1 cos phi, 0.1 sin phi, 0)` and the shader adds `dot(slot, 1.5 * (cos t, sin t))`
// to z (0x00BF4950's dp3), i.e. `0.15 * cos(phi - t)`; the direction's angle advances 0.1 rad/s
// (0x008BDBE0). Ours drew `sin(phi + t)`: the wrong trig and the wrong sign of the turn.
fn original_lake_wave(xz: vec2<f32>, t: f32) -> f32 {
    let cell = xz / LAKE_CELL;
    let phi = 1.5707964 * (sin(cell.x * LAKE_WAVE_DENSITY) + sin(cell.y * LAKE_WAVE_DENSITY));
    return LAKE_WAVE_AMPLITUDE * cos(phi - t * LAKE_WAVE_TURN);
}

fn ocean_normal(uv: vec2<f32>) -> vec3<f32> {
    return textureSample(detail_a, wrap_sampler, uv).xyz * 2.0 - vec3<f32>(1.0);
}

// The ocean (0x00BF3A50 / 0x00BF3D08): three samples of `waternormal` offset by the sun's
// angle in degrees (oT0 mirrored, the other two shifted one way and the other), lit by the
// half vector of the eye direction and the direction to the light's position
// (sun_dir * 5000, c32); `lit = saturate(s * c1 + c1)` with `s = (d0 d1)^2 d2 + c2`, the
// result squared; opaque; the fog 1 / (1 + 0.01 d) over the weather's fog colour.
fn original_ocean(in: WaterOut) -> vec4<f32> {
    let uv = in.base * OCEAN_UV_PER_UNIT;
    let a = frame.classic.w * 57.2957795;
    let n0 = ocean_normal(-OCEAN_UV_DOUBLE * (uv + vec2<f32>(a, -a)));
    let n1 = ocean_normal(OCEAN_UV_DOUBLE * (uv - vec2<f32>(a)));
    let n2 = ocean_normal(OCEAN_UV_DOUBLE * (uv + vec2<f32>(a)));
    let world = to_game(in.world);
    let sun = vec3<f32>(cos(frame.classic.w), 0.0, sin(frame.classic.w)) * OCEAN_LIGHT_DIST;
    let h = normalize(normalize(to_game(frame.eye.xyz) - world) + normalize(world - sun));
    let d0 = dot(n0, h);
    let d1 = dot(n1, h);
    let s = (d0 * d1) * (d0 * d1) * dot(n2, h);
    let lit = clamp((vec3<f32>(s) + OCEAN_C2) * OCEAN_C1 + OCEAN_C1, vec3<f32>(0.0), vec3<f32>(1.0));
    let encoded = lit * lit;
    let dist = distance(in.world, frame.eye.xyz);
    let f = 1.0 / (1.0 + OCEAN_FOG_DENSITY * dist);
    return vec4<f32>(decode(mix(frame.fog_colour.rgb, encoded, f)), 1.0);
}

// A sky cube texel as the engine's 16-bit environment cube would hold it (the cube's texel
// format is not decoded - ours, RENDER-08 §7).
fn quantised_565(c: vec3<f32>) -> vec3<f32> {
    let steps = vec3<f32>(31.0, 63.0, 31.0);
    return floor(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)) * steps + vec3<f32>(0.5)) / steps;
}

// A lake (0x00BF4950 / 0x00BF4CB0): `texm3x3vspec` reflects the eye ray about the bump
// frame's texel - the matrix rows (0,1,0), (1,0,0), (0,0,1) make the normal the
// channel-swapped texel (g, r, b), read unsigned (no `_bx2`) - and the eye ray comes from
// the texture coordinates' w, which the vertex shader fills with normalize(world position)
// (the direction from the world origin, position-fixed). The colour is `(c0 cube)^2` plus
// the engine's small per-vertex tint term (not decoded; omitted, RENDER-08 §7); the alpha is
// `(1 - 0.4 view.z) * clamp(depth, 0.4, 1)` (the c44 view term, the builder's depth clamp)
// and the fog is the weather's.
// The lake's second draw pass (RENDER-01-58): the same surface again with the atmosphere colour
// halved (0x007B8C60 halves the renderer's colour word's three bytes before 0x0094E320 uploads
// it), a darker pass over the first.
const LAKE_SECOND_HALF: f32 = 0.5;
// The engine's per-part bump window (`SetEffect`'s 10 s, 0x0088E250) and the pause the lake's
// 15-bit LCG draws between two windows (0x0088DAA0). A part's bump animation advances only
// inside its window and holds its frame during the pause.
const LAKE_WINDOW: f32 = 10.0;

// Where a lake part's bump animation stands at `t`: `anim.x` is its first window's start,
// `anim.z` the pause after each window (RENDER-01-58).
fn lake_bump_clock(anim: vec4<f32>, t: f32) -> f32 {
    let pause = max(anim.z, 0.0);
    let period = LAKE_WINDOW + pause;
    let local = max(t - anim.x, 0.0);
    let within = local - floor(local / period) * period;
    return min(within, LAKE_WINDOW);
}

fn original_lake(in: WaterOut, t: f32) -> vec4<f32> {
    let second = material.shading.y > 2.5;
    let frame_index = floor(fract(lake_bump_clock(material.shading, t) / LAKE_FRAME_PERIOD) * 64.0);
    let cell = vec2<f32>(frame_index % 8.0, floor(frame_index / 8.0));
    let tile = fract(vec2<f32>(-in.base.x, in.base.y) / LAKE_FRAME_REPEAT);
    let inset = clamp(tile, vec2<f32>(0.5 / 64.0), vec2<f32>(63.5 / 64.0));
    let texel = textureSampleLevel(lake_frames, wrap_sampler, (cell + inset) / 8.0, 0.0).xyz;
    let n = vec3<f32>(texel.y, texel.x, texel.z);
    let world = to_game(in.world);
    let e = normalize(world);
    let r = 2.0 * n * dot(n, e) / max(dot(n, n), 1e-4) - e;
    let cube = quantised_565(encode(sky_reflection(normalize(from_game(r)), 0.0)));
    let tinted = LAKE_C0 * cube;
    var encoded = tinted * tinted;
    // The second pass is the same shading under half the atmosphere (fog) colour: 0x007B8C60
    // halves the renderer's colour word and 0x0094D8B0 uploads it as the body colour, so it
    // scales the shaded surface, not the reflection the square above shapes.
    if (second) {
        encoded = encoded * decode(frame.fog_colour.rgb) * LAKE_SECOND_HALF;
    }
    let depth = in.level - ground_level(in.base).x;
    let view = normalize(to_game(frame.eye.xyz) - world);
    let alpha = (1.0 - LAKE_VIEW_ALPHA * view.z) * clamp(depth, 0.4, 1.0);
    let dist = distance(in.world, frame.eye.xyz);
    return vec4<f32>(apply_fog(decode(encoded), dist, 0.0), clamp(alpha, 0.0, 1.0));
}

// The distant sea (ours, vis-ocean-r48, RENDER-01-36). Past FAR_SEA_START a pixel spans more
// sea than any wave tile or detail map resolves: their slopes there were a coarse, drifting
// average that read as a random blue sheet with the tiles' repeat in it. The far sea is drawn
// from the statistics of its waves instead: the wind's mean-square slope (Cox and Munk's linear
// fit, ~0.003 + 0.005 per m/s of wind), carried in broad patches along the wind - the slicks and
// roughened lanes a real sea shows - from which follow the mean Fresnel, the sky the rough
// surface reflects (the cube's level by roughness, the reflected rays lifted by the slopes) and
// the sun's glint path (a Beckmann lobe with Smith shadowing). Nothing in it is finer than its
// pixel, so it holds still under a moving camera; it fades into the sky's own horizon colour.

// The far sea's patches: (along the wind, across it) in world units, and their drift (units/s).
const FAR_PATCH: vec2<f32> = vec2<f32>(900.0, 260.0);
const FAR_PATCH_DRIFT: f32 = 6.0;
// The haze's reach (world units past FAR_SEA_START for 1 - 1/e towards the horizon's colour),
// and the distance over which the haze's own colour settles from the sky's horizon in the view's
// direction to the fog colour (the sky draws the fog colour at elevation 0, and the land's fog
// curve leaves a few percent of the surface at any distance, so the last rows must be it).
const FAR_HAZE_REACH: f32 = 8000.0;
const FAR_HAZE_SETTLE: vec2<f32> = vec2<f32>(6000.0, 60000.0);
// The far glint's brightness against the sun's (the frame is not HDR: the lobe's peak is kept
// under white so the path reads as a band of light, not a clipped stripe). The microfacet
// term's foreshortening, 1 / cos(view), is left out: it grows without bound towards the
// horizon, where it lit a second spot and a hot streak detached from the path; without it the
// path falls off from the mirror point alone, one continuous band.
const FAR_GLINT: f32 = 0.035;
// The patches' share of the far sea's tone (rougher water reflects more of the higher sky).
const FAR_PATCH_TONE: f32 = 0.08;
// How much the body darkens with the distance (the longer, grazing path out of the water).
const FAR_DEPTH: f32 = 0.2;
// The share of the slopes' statistical shift of the Fresnel and of the reflected rays' lift.
const FAR_TILT: f32 = 0.4;
// The pixel footprint (world units of sea) across which the far shading takes over whatever the
// distance: only a grazing view's last rows under the horizon reach it.
const FAR_FOOT: vec2<f32> = vec2<f32>(16.0, 40.0);

fn far_wind_dir() -> vec2<f32> {
    let w = fluid.wind.xy;
    if (dot(w, w) < 1e-8) {
        return vec2<f32>(1.0, 0.0);
    }
    return normalize(w);
}

// The far surface's total mean-square slope at a world point, and the patch's factor on the
// wind's mean (1 where a pixel sees the mean).
fn far_slope_variance(p: vec2<f32>, foot: f32) -> vec2<f32> {
    let u = clamp(fluid.wind.z, 2.0, 14.0);
    let base = (0.003 + 0.0045 * u) * max(sea_chop(), 0.25);
    let wd = far_wind_dir();
    let t = fluid.step.w;
    let q = vec2<f32>(dot(p, wd) - t * FAR_PATCH_DRIFT, dot(p, vec2<f32>(-wd.y, wd.x))) / FAR_PATCH;
    let n = noise2(q) * 0.65 + noise2(q * 2.7 + vec2<f32>(13.1, 7.7)) * 0.35;
    // Where one pixel spans a patch it sees their mean (the patches never alias).
    let seen = 1.0 - smoothstep(FAR_PATCH.y * 0.25, FAR_PATCH.y, foot);
    let lane = mix(1.0, mix(0.4, 1.7, n), seen);
    return vec2<f32>(base * lane, lane);
}

// Beckmann's shadowing term for one direction (`c` its cosine to the mean normal, `m` the rms
// slope), the usual rational fit.
fn far_lambda(c: f32, m: f32) -> f32 {
    let s = sqrt(max(1.0 - c * c, 1e-6));
    let a = c / max(m * s, 1e-6);
    if (a >= 1.6) {
        return 0.0;
    }
    return (1.0 - 1.259 * a + 0.396 * a * a) / (3.535 * a + 2.181 * a * a);
}

// The sea's body seen from afar: the near water's scatter (the script's colour with the air's
// share, the night's chroma, the day's light) on the mean, level surface - no tilt towards the
// sun, and no refracted bottom (a far shelf's bottom is a few pixels under the haze).
fn far_body() -> vec3<f32> {
    var hazed = mix(material.color.rgb, frame.fog_colour.rgb, fluid.sea_absorb.w);
    let grey = dot(hazed, vec3<f32>(0.299, 0.587, 0.114));
    hazed = vec3<f32>(grey) + (hazed - vec3<f32>(grey)) * fluid.tone.x;
    return decode(hazed * frame.terrain2.w);
}

// The far sea's colour before the fog: `v` the direction to the eye, `foot` the pixel's
// footprint on the surface (world units).
fn far_sea(world: vec3<f32>, v: vec3<f32>, dist: f32, foot: f32) -> vec3<f32> {
    let f0 = fluid.look.w;
    let night = frame.sky_misc.y > 0.5;
    var glint_colour = decode(frame.sun_colour.rgb) * frame.sun_colour.a * 4.0;
    if (night) {
        glint_colour = vec3<f32>(0.5, 0.55, 0.65);
    }
    let slopes = far_slope_variance(world.xz, foot);
    let s2 = slopes.x;
    let m = sqrt(s2);
    let cos_v = clamp(v.y, 0.0, 1.0);
    // The mean Fresnel over the slopes: the facets tilted towards the eye see it less grazingly.
    // (FAR_TILT keeps it, and the lift below, to a share of the full statistical shift: the
    // medium sea it continues reads the flat horizon's sky at a grazing view, and the full shift
    // drew the far field as a dark stripe between the bright medium sea and the hazy sky.)
    let cos_eff = sqrt(cos_v * cos_v + FAR_TILT * 0.5 * s2);
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - cos_eff, 5.0);
    // The rough surface's sky: the reflected rays lifted off the horizon by the slopes, the cube
    // read at the level of their spread.
    let r = normalize(vec3<f32>(-v.x, v.y + FAR_TILT * 0.8 * m, -v.z));
    var sky = sky_reflection(r, 2.0 + 6.0 * m);
    let body = far_body() * (1.0 - FAR_DEPTH * smoothstep(FAR_SEA_START, 4000.0, dist));
    var colour = mix(body, sky, fresnel) * (1.0 + FAR_PATCH_TONE * (slopes.y - 1.0));
    // The sun's glint path.
    let sun = normalize(frame.sun_dir.xyz);
    if (frame.sun_dir.y > 0.0 && i32(fluid.map.w + 0.5) != 15) {
        let h = normalize(v + sun);
        let ch = max(h.y, 1e-3);
        let tan2 = (1.0 - ch * ch) / (ch * ch);
        let d = exp(-tan2 / s2) / (3.14159265 * s2 * ch * ch * ch * ch);
        let fh = f0 + (1.0 - f0) * pow(1.0 - clamp(dot(v, h), 0.0, 1.0), 5.0);
        let g = 1.0 / (1.0 + far_lambda(max(cos_v, 1e-3), m) + far_lambda(sun.y, m));
        let glint = min(fh * d * g * FAR_GLINT, 1.2);
        // The clouds' shade on the path (the deck's density is the costly read: only where the
        // glint shows at all, as the near water does).
        if (glint > 0.002) {
            colour = colour + glint_colour * glint * cloud_visibility(world);
        }
    }
    // The haze towards the sky's own horizon in this direction (the cube's level 0 row at
    // elevation 0 is what the sky draws behind the sea's edge), so the far sea and the sky meet
    // without a seam; the land's fog curve still runs over it after.
    let fog = decode(frame.fog_colour.rgb);
    let horizon = mix(
        sky_reflection(normalize(vec3<f32>(-v.x, 0.0, -v.z)), 3.0),
        fog,
        smoothstep(FAR_HAZE_SETTLE.x, FAR_HAZE_SETTLE.y, dist),
    );
    let haze = 1.0 - exp(-max(dist - FAR_SEA_START, 0.0) / FAR_HAZE_REACH);
    colour = mix(colour, horizon, haze);
    // The rain darkens the far body as it does the near one (RENDER-03).
    if (frame.weather.z > 0.003) {
        let grey = vec3<f32>(dot(colour, vec3<f32>(0.299, 0.587, 0.114)));
        colour = mix(colour, grey * vec3<f32>(0.62, 0.66, 0.74), frame.weather.z);
    }
    return colour;
}

// What the fog leaves of the water at `dist`. In clear weather the modern sea keeps its long view
// (ours: the land's curve stretched to `oceanfog`). As a dull weather closes in, the engine's own
// laws take over (RENDER-01-99): the sea `1 / (1 + 0.01 d)`, a lake the land's curve. The
// engine's draw never reads `oceanfog`.
fn water_visibility(dist: f32, lake: bool) -> f32 {
    let long = fog_visibility(dist * fluid.sea.z);
    let own = select(1.0 / (1.0 + OCEAN_FOG_DENSITY * dist), fog_visibility(dist), lake);
    return mix(long, min(long, own), weather_closing());
}

@fragment
fn fs_water(in: WaterOut) -> @location(0) vec4<f32> {
    // The lake's second pass belongs to the engine's lake shader (RENDER-01-58, Classic): the
    // modern water is our own look and draws one pass. `OPENFORCE_WATER_DEBUG=23` turns the
    // second pass off for the A/B that measures its share of the surface; 24 paints it flat red,
    // which proves the pass is drawn at all.
    if (material.shading.y > 2.5) {
        if (i32(fluid.map.w + 0.5) == 24) {
            return vec4<f32>(1.0, 0.0, 0.0, 1.0);
        }
        if (frame.classic.x <= 0.5 || i32(fluid.map.w + 0.5) == 23) {
            return vec4<f32>(0.0);
        }
    }
    let lake = in.weights.x > 0.5;
    if (frame.classic.x > 0.5) {
        if (lake) {
            return original_lake(in, fluid.step.w);
        }
        return original_ocean(in);
    }
    // The on-map water keeps its high-quality look LAKE_QUALITY_REACH times further out than
    // the sea's own bands (the owner's round-33 finding: "2-3x the current distance"; the sea
    // keeps its bands, water2). The reach scales the two distance fades below - the detail
    // layers' and the caustics' - keeping each band's shape.
    let reach = select(1.0, LAKE_QUALITY_REACH, lake);
    let p = in.base;
    let t = fluid.step.w;
    let dist = distance(in.world, frame.eye.xyz);
    let gl = ground_level(p);
    // How deep the water stands under the moving surface.
    let depth = in.world.y - gl.x;
    // The shore's fades by this pixel's own depth under the body's level (render2-r66): the
    // vertex sends the swell weights and the crest lift without them (`place`), so the shore band
    // follows the ground's contour instead of the grid's triangles.
    let level_depth = in.level - gl.x;
    let shore_k = select(smoothstep(-0.3, 1.0, level_depth), 1.0, lake);
    let crest_lift = min(in.weights.w * smoothstep(-0.1, 0.4, level_depth), level_depth - SHORE_CLEARANCE);
    let wy = in.weights.y * shore_k;
    let wz = in.weights.z * shore_k;

    // The surface's slopes: the ocean's tiles (fading where a pixel covers several of their
    // texels), the ripples, the shore's waves, the lake's swell.
    let foot = length(fwidth(p));
    // Past FAR_SEA_FULL the far shading is the whole picture (vis-ocean-r48): the near terms -
    // the tiles, the detail maps, the refraction, the mirror's five taps - would be computed only
    // to be replaced, so the sea's distant pixels (most of a raised view's water) skip them. The
    // switches that measure the near terms (10..20, without 15's glint) still take the long path
    // only where it matters: the far sea honours 15 itself.
    // The far shading also takes the pixels whose footprint spans tens of units of sea, whatever
    // their distance (FAR_FOOT): from the RPG eye a pixel 350 units out covers ~50 units along
    // the view, where the near terms alias into the horizon's dashed row (RENDER-01-34's
    // residual). From any raised camera those footprints are centimetres: untouched.
    // The footprint is the analytic one - the pixel's angle times the distance over the view's
    // cosine - smooth from pixel to pixel; `fwidth` steps per 2x2 quad at a grazing view and
    // drew the takeover as blocks.
    let pixel_angle = 2.0 * frame.sky_misc.w / max(fluid.look.z, 1.0);
    let along = dist * pixel_angle / max(abs(frame.eye.y - in.world.y) / max(dist, 1e-3), 1e-4);
    let far_reach = max(smoothstep(FAR_SEA_START, FAR_SEA_FULL, dist), smoothstep(FAR_FOOT.x, FAR_FOOT.y, along));
    let mode = i32(fluid.map.w + 0.5);
    let far_alone = mode == 0 || (mode >= 10 && mode <= 20);
    if (!lake && fluid.sea.x < 0.5 && far_reach >= 1.0 && far_alone) {
        let edge = 1.0 - smoothstep(SEA_EDGE_FADE_START, SEA_EDGE_FADE_END, dist);
        let colour = far_sea(in.world, normalize(frame.eye.xyz - in.world), dist, foot);
        return vec4<f32>(fog_over(colour, water_visibility(dist, lake), 0.0), edge);
    }
    let t0 = fluid.cascade.x / 256.0;
    let t1 = fluid.cascade.y / 256.0;
    let w0 = wy * (1.0 - smoothstep(t0 * 0.75, t0 * 3.0, foot));
    let w1 = wz * (1.0 - smoothstep(t1 * 0.75, t1 * 3.0, foot));
    let swell = sea_swell();
    // The sea's distant fit (ours, the owner's round-35 finding: "ripples on the ocean look
    // weirdly distorted, especially in the RPG camera; implement a distant view fit for the
    // scenic distant ocean"). Far from the eye the sea's chop and its finest detail ease off to a
    // broad, calm surface, so the ocean to the horizon reads as water and not as a shimmering,
    // aliasing sheet. A lake is a near body and keeps its look; the sea's near field is untouched.
    // Round 36 lightens the fit (the owner's "the ocean must be more active, with larger waves -
    // a previous lane was told to still the in-bounds water and instead stilled the ocean"):
    // 0.45 of the chop from 140 units (was 0.7 from 90), so the distant ocean keeps its swell.
    let sea_far = select(1.0 - 0.45 * smoothstep(140.0, 650.0, dist), 1.0, lake);
    // (The tiles have one level: sampled at it, only where they count.)
    var slope = vec2<f32>(0.0);
    var jacobian = 1.0;
    let sp = spec_p(p);
    if (wy > 0.001) {
        let a0 = textureSampleLevel(ocean_a, wrap_sampler, sp / fluid.cascade.x, 0, 0.0);
        let b0 = textureSampleLevel(ocean_b, wrap_sampler, sp / fluid.cascade.x, 0, 0.0);
        slope = slope + b0.xy * w0 * sea_far * sea_swell_coarse() / max(1.0 + spec_d(vec2<f32>(b0.z, b0.w)) * w0 * sea_swell_coarse(), vec2<f32>(0.2));
        jacobian = jacobian + (a0.w - 1.0) * wy * sea_far * sea_swell_coarse();
    }
    if (wz > 0.001) {
        let a1 = textureSampleLevel(ocean_a, wrap_sampler, sp / fluid.cascade.y, 1, 0.0);
        let b1 = textureSampleLevel(ocean_b, wrap_sampler, sp / fluid.cascade.y, 1, 0.0);
        let a1b = textureSampleLevel(ocean_a, wrap_sampler, fine_uv(sp), 1, 0.0);
        let b1b = textureSampleLevel(ocean_b, wrap_sampler, fine_uv(sp), 1, 0.0);
        let slope1 = b1.xy * 0.7 + b1b.xy * 0.3;
        let d1 = spec_d(vec2<f32>(b1.z, b1.w) * 0.7 + vec2<f32>(b1b.z, b1b.w) * 0.3);
        slope = slope + slope1 * w1 * sea_far * swell / max(1.0 + d1 * w1 * swell, vec2<f32>(0.2));
        jacobian = jacobian + ((a1.w * 0.7 + a1b.w * 0.3) - 1.0) * wz * sea_far * swell;
    }
    // The slopes of the baked frame, turned to the world's (one spectrum, the wind's direction).
    slope = spec_v(slope);
    // Measurement switches of round 45 (`OPENFORCE_WATER_DEBUG`): 10 tile slopes off, 11 detail
    // layers off, 12 no mirror (the sky cube alone), 13 no lookup distortion, 14 no foam, 15 no
    // glint, 16 no wind chop, 17 flat surface (all slopes), 18 no coarse swell, 19 constant sky,
    // 20 no dynamic lights on the water (round 48's A/B switch), 21 the old far sea (no
    // statistical far shading, vis-ocean-r48).
    let kill = i32(fluid.map.w + 0.5);
    if (kill == 10 || kill == 17) { slope = vec2<f32>(0.0); }
    let rip = ripple(p);
    let sh = shore_at(p);
    let sw = shore_wave(p, sh, lake, in.level - gl.x);
    // The near water's takeover (ours, water2: the owner's "the ocean stays the distant version
    // until way closer proximity"). The camera's height over this surface point decides: the
    // shipped distant look holds while it is NEAR_WATER_FAR (metres) and more, and the full look
    // is inside NEAR_WATER_NEAR, faded across the band in between (three times the near range,
    // so a zoom crosses it without a step). A lake is always near-scale: it keeps everything.
    let near_gain = select(
        1.0 - smoothstep(NEAR_WATER_NEAR, NEAR_WATER_FAR, frame.eye.y - in.world.y),
        1.0,
        lake,
    );
    // The ripples' slopes drawn steeper than they are (ours), so a wake or a ring reads from
    // the camera's height. The simulation's wake and splash slopes stay a near feature (the
    // coast's breaking train and the lake's swell read at every distance and are not gated).
    slope = slope + rip.yz * RIPPLE_SHADING * near_gain + sw.yz + in.swell;
    // The wind's capillary chop (J11): small, fast, along the wind; zero at the calm mirror.
    // Round 41's owner finding ("the distant sea shows a checkerboard (caro) again, not there
    // before round 40"): a train a pixel cannot resolve aliases into a moire - the sum of its
    // two near-parallel trains beats with the baked tiles - so the chop fades out with the
    // screen-space footprint (the same anti-alias rule the ocean tiles take above) and with the
    // distance to the eye. The near sea keeps it; the sea to the horizon stays a broad surface
    // (RENDER-04-WIND §11, ours).
    let chop_cap = 1.0 - smoothstep(200.0, 1200.0, dist);
    slope = slope + wind_ripples(p, t, foot) * chop_cap * select(1.0, 0.0, kill == 16 || kill == 17);
    // The rain answers the water (RENDER-03, ours): the drops beat a field of small steep
    // waves into the surface. The row's `w` is the ground's snow cover now; the ripple rides
    // the rain row. Near water only: at the surveillance distance the beat is not readable.
    if (frame.weather.x > 0.003) {
        // Two octaves of drifting value noise per slope component (round 39, I7): the beat used
        // to be sines of x alone for the x slope and of z alone for the z slope, a separable
        // lattice - a checker of crossing axis-aligned wave sets over the whole surface. Noise
        // has no axis and no period, so rain stipples the water without a pattern of its own.
        let beat = frame.weather.x * near_gain;
        let r1 = vec2<f32>(
            noise2(p * 4.1 + vec2<f32>(t * 3.1, -t * 2.3)),
            noise2(p * 4.1 + vec2<f32>(17.3 - t * 2.7, -9.1 + t * 3.3)),
        ) - vec2<f32>(0.5);
        let r2 = vec2<f32>(
            noise2(p * 9.7 + vec2<f32>(3.7 - t * 6.1, 1.9 + t * 4.9)),
            noise2(p * 9.7 + vec2<f32>(41.1 + t * 5.3, 7.3 - t * 6.7)),
        ) - vec2<f32>(0.5);
        slope = slope + beat * (r1 * 1.5 + r2) * 0.11;
    }
    // The topdown mini ripples (the owner's round-33 finding): the on-map water textures
    // itself as the camera rises over it, where the detail maps fade and the surface used to
    // read as a flat sheet.
    let mini = mini_ripples(p, t) * fluid.calm.y * select(0.0, smoothstep(14.0, 40.0, frame.eye.y - in.world.y), lake);
    slope = slope + mini;
    // The original's two drifting normal maps as the finest detail.
    let offsets = select(fluid.layers_sea, fluid.layers_lake, lake);
    let sizes = select(fluid.sizes.xy, fluid.sizes.zw, lake);
    // The detail maps are read in the wind's frame too (round 39, I7): their ripples were the one
    // layer still fixed to the baked direction, crossing the wind's own.
    // Turned to the wind the layers do not drift along their own two fixed (orthogonal, for the
    // lakes) directions: both are carried by the wind, a few percent of its speed, so the sum
    // of the two layers moves one way (the wind's integral is the director's drift).
    let turned = fluid.calm.z > 0.5;
    let carry = select(vec2<f32>(0.0), frame.drift.xy * max(frame.cloud_deck.y, 1.0), turned);
    let keep = select(1.0, 0.0, turned);
    let n1 = tangent_normal(detail_a, spec_p(p - carry * 0.02) / sizes.x + offsets.xy * keep);
    let n2 = tangent_normal(detail_b, spec_p(p - carry * 0.03) / sizes.y + offsets.zw * keep);
    // A third, broad octave of the second map at an irrational 5.3x scale and 0.37x drift (ours,
    // RENDER-01-13/23): it breaks the two engine layers' tiling without adding a third engine
    // layer.
    let n3 = tangent_normal(detail_b, spec_p(p - carry * 0.012) / (sizes.y * 5.3) + offsets.zw * 0.37 * keep);
    // Round 36 (finding 1): the map water carries more of the finest detail art - the sea keeps a
    // higher floor far out (0.3, was 0.12) and a lake takes 0.8 of it (was 0.6) - so the in-bounds
    // water reads like the moderate far-ocean view, not a still sheet.
    let detail = fluid.tone.y * mix(1.0, select(0.45, 0.3, !lake), smoothstep(30.0 * reach, 300.0 * reach, dist)) * select(1.0, 0.8, lake);
    // The detail maps' footprint fade (ours, round 45: "the distant ocean flickers"): where one
    // pixel spans more than about a texel of a layer, that layer's slope is a coarse mip average
    // that still crawls with the drift, so its share eases to a quarter by a footprint of three
    // texels (the layer's own mip chain carries the rest). The finest layer goes first, the broad
    // third octave last; near water, where a pixel covers a fraction of a texel, is untouched.
    let texel_a = sizes.x / f32(textureDimensions(detail_a).x);
    let texel_b = sizes.y / f32(textureDimensions(detail_b).x);
    let keep_a = mix(1.0, 0.25, smoothstep(0.5, 3.0, foot / texel_a));
    let keep_b = mix(1.0, 0.25, smoothstep(0.5, 3.0, foot / texel_b));
    let keep_c = mix(1.0, 0.25, smoothstep(0.5, 3.0, foot / (texel_b * 5.3)));
    var tilt = spec_v((n1.xy * keep_a + n2.xy * keep_b + n3.xy * 0.5 * keep_c) * detail * fluid.calm.x);
    if (kill == 11 || kill == 17) { tilt = vec2<f32>(0.0); }
    // The distant surface's shading normal calms with the distance (ours, round 45): at a grazing
    // view the reflected ray runs along the horizon, where the sky's brightness changes faster
    // than anywhere else, so a slope too fine to resolve there turned into streaks that flickered
    // frame to frame. Out to the horizon the slope eases to 0.4 of itself (the swell's broad
    // shape stays; the near water and the lake are untouched inside 80 units).
    let calm_far = 1.0 - 0.7 * smoothstep(60.0, 500.0, dist) - 0.15 * smoothstep(500.0, 2000.0, dist);
    // The slope that shades the surface is filtered by the pixel footprint (round 45): a slope
    // the pixel cannot resolve is a roughness, not a tilt. At a grazing view one pixel spans
    // metres of sea (`foot`), so the slopes of the fine waves are scaled by 1 / (1 + 30 foot^2)
    // and the pixel keeps the swell's broad shading; from above, where a pixel covers
    // centimetres, the factor is 1 and the look is untouched.
    let calm_x = calm_far / (1.0 + 30.0 * foot * foot);
    let n = normalize(vec3<f32>((tilt.x - slope.x) * calm_x, 1.0, (tilt.y - slope.y) * calm_x));

    let v = normalize(frame.eye.xyz - in.world);
    var r = reflect(-v, n);
    r.y = abs(r.y);
    // The Fresnel and the mirror's facing weight read a normal calmed with the distance (round 45,
    // the measured cause of the distant flicker): at a grazing view `cos_v` and `n.y` sit on the
    // steep part of their curves, so a slope change of a few percent flipped the pixel between the
    // mirror and the sky cube, frame after frame. The slope eases to 0.1 over 40..300 units.
    let opt_k = mix(1.0, 0.1, smoothstep(40.0, 300.0, dist));
    let n_opt = normalize(vec3<f32>(n.x * opt_k, n.y, n.z * opt_k));
    let cos_v = clamp(dot(n_opt, v), 0.0, 1.0);
    let f0 = fluid.look.w;
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - cos_v, 5.0);
    let sun = normalize(frame.sun_dir.xyz);
    let night = frame.sky_misc.y > 0.5;
    let day = frame.terrain2.w;
    let look = fluid.sea.x;
    let wild = select(0.0, 1.0, look > 0.5);
    let magic = select(0.0, 1.0, look > 1.5 && look < 2.5);
    let flash = fluid.sea.y;
    let absorb = select(fluid.sea_absorb, fluid.lake_absorb, lake);

    // The body: the script's colour with a share of the air's, keeping at night only the
    // night's chroma, dimmed with the day, brighter where the surface faces the light.
    var hazed = mix(material.color.rgb, frame.fog_colour.rgb, absorb.w);
    let grey = dot(hazed, vec3<f32>(0.299, 0.587, 0.114));
    hazed = vec3<f32>(grey) + (hazed - vec3<f32>(grey)) * fluid.tone.x;
    let facing = dot(n, sun) - sun.y;
    let scatter = decode(hazed * day * clamp(1.0 + facing * 0.8, 0.8, 1.25));

    // Under the surface: the scene behind it, bent by the surface and absorbed along the way.
    var under = scatter;
    var alpha = 1.0;
    // How far the water is from the ground it meets, 0 at the waterline and 1 from 0.7 units
    // out (the soft shoreline below): the surface's own reflection and glint fade with it, so
    // the sky's white at a grazing view is not painted on the last pixel of water (RENDER-05-B6).
    var shore_open = 1.0;
    // The water's depth for the shading below is at least the depth of the bottom the opaque pass
    // drew behind this pixel (ours, r65 render2): past a cliff coast the height field still rises
    // towards the cliff over the void's first cells (a few units under the surface) while nothing
    // is drawn there, so the refraction showed the empty background through "shallow" water - a
    // bright stripe along the cliff foot, ending at the void's per-cell contour in steps. The
    // eye-space gap (the linear depths' difference along the ray, back to vertical) sees no
    // bottom there and the water keeps its own body; where the ground is drawn both agree.
    var thick = max(depth, 0.0);
    // Measurement switch 24: the height field's depth alone (the shading before round 65).
    // The bottom is the deepest of this pixel's and its four neighbours' (world-r67, the cyan
    // hairlines): the depth pass keeps the nearest of a pixel's samples, so on the outline of a
    // region with no bottom drawn (past the drawn ground) the pixel read as shallow water over
    // ground while its resolved colour is half the empty background - the refraction showed that
    // background as a bright one-pixel line along the outline, in steps along the ground's edge.
    // Read through the neighbours, the outline takes the bottomless side's look.
    if (fluid.look.x > 0.5 && fluid.reflection.w > 0.5 && kill != 24) {
        let px = vec2<i32>(in.clip.xy);
        let top = vec2<i32>(textureDimensions(scene_depth)) - vec2<i32>(1);
        var behind_z = textureLoad(scene_depth, px, 0).x;
        for (var k = 0; k < 4; k = k + 1) {
            let o = select(vec2<i32>(select(-1, 1, k == 1), 0), vec2<i32>(0, select(-1, 1, k == 3)), k >= 2);
            behind_z = max(behind_z, textureLoad(scene_depth, clamp(px + o, vec2<i32>(0), top), 0).x);
        }
        let near_z = fluid.depth_range.x;
        let far_z = fluid.depth_range.y;
        let surface_z = near_z * far_z / max(far_z - in.clip.z * (far_z - near_z), 1e-4);
        let seen = max(behind_z - surface_z, 0.0) * dist / max(surface_z, 1e-3) * v.y;
        thick = max(thick, seen);
    }
    if (fluid.look.x > 0.5) {
        let path = thick / max(v.y, 0.12);
        let bend = vec3<f32>(n.x, 0.0, n.z) * (-0.8 * min(thick, 1.5));
        let q = frame.view_proj * vec4<f32>(in.world + bend, 1.0);
        var uv = in.clip.xy / fluid.look.yz;
        if (q.w > 0.01) {
            let bent = vec2<f32>(q.x / q.w * 0.5 + 0.5, 0.5 - q.y / q.w * 0.5);
            // A bend that lands where no bottom is drawn reads the empty background (world-r67,
            // the hairlines' second half): the refraction keeps this pixel's own bottom there.
            // The colour is read bilinearly, so the lookup's neighbours count too.
            let size = vec2<f32>(textureDimensions(scene_depth));
            let last = vec2<i32>(size) - vec2<i32>(1);
            let at = vec2<i32>(bent * size);
            var deepest = textureLoad(scene_depth, clamp(at, vec2<i32>(0), last), 0).x;
            for (var k = 0; k < 4; k = k + 1) {
                let o = select(vec2<i32>(select(-1, 1, k == 1), 0), vec2<i32>(0, select(-1, 1, k == 3)), k >= 2);
                deepest = max(deepest, textureLoad(scene_depth, clamp(at + o, vec2<i32>(0), last), 0).x);
            }
            let open = deepest >= fluid.depth_range.y * 0.99;
            if (!open || fluid.reflection.w < 0.5) {
                uv = bent;
            }
        }
        var bottom = textureSampleLevel(scene_colour, edge_sampler, clamp(uv, vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).rgb;
        // Caustics on the shallow bottom, where the sun reaches it. They stop short of the
        // waterline (ours, RENDER-01-28): over the last half metre of depth the net of a bottom
        // seen almost without water reads as a white rim along the whole coast.
        let floor_p = p - v.xz / max(v.y, 0.2) * thick;
        let lit = select(max(sun.y, 0.0), 0.0, night);
        let shallow = (1.0 - smoothstep(0.15, 2.5, thick)) * smoothstep(0.05, 0.6, thick)
            * (1.0 - smoothstep(60.0 * reach, 160.0 * reach, dist));
        if (lit * shallow > 0.01) {
            bottom = bottom * (1.0 + fluid.tone.z * caustics(floor_p * 0.9) * lit * shallow);
        }
        let trans = exp(-absorb.rgb * path);
        // In the last half metre the water's own body carries the look (ours, RENDER-01-28): the
        // engine's water is one substance right up to the shore (RENDER-01-13's shallow tint),
        // while a nearly clear window onto a bright seabed just under the surface read as a white
        // rim along the whole coast. Round 36 widens the body's share a little (0.45 -> 0.6,
        // 0.6 -> 0.7) so the island's submerged slope cannot bleed through the water at the
        // coast seam (finding 4: "islands still bleed through the void at the ocean/island
        // seams"); the near lake shore's approved look (RENDER-01-28) moves only slightly.
        let clear = smoothstep(0.6, 0.05, thick);
        under = mix(bottom, scatter, clear * 0.7) * trans + scatter * (vec3<f32>(1.0) - trans);
        // The soft shoreline: the opaque depth resolved to eye distances. Where the ground
        // meets the surface the water fades instead of ending in a hard seam (RENDER-01-23). In
        // eye units it also catches the vertical face of a cliff, but only over a hairline there,
        // which is what keeps the water's edge at a wall from being a cut; fading by the ground's
        // height instead (the height field's own depth) reads the cliff's top over the water at
        // its foot and opened a wide bright window (RENDER-01-28 tried it).
        if (fluid.reflection.w > 0.5) {
            let scene_z = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0).x;
            // `in.clip.z` is the framebuffer depth (0..1); its w is 1/w_clip.
            let ndc_z = in.clip.z;
            let near = fluid.depth_range.x;
            let far = fluid.depth_range.y;
            let water_z = near * far / max(far - ndc_z * (far - near), 1e-4);
            // Round 36 (finding 3: "a bright pixel/line separates the island edge from the
            // ocean"): at a cinematic's range the water keeps a floor of its own body at the very
            // edge and softens over a wider band, so the bank's lit slope is not revealed as a
            // cut-out rim. The floor rises with the distance (0 near, 0.45 by 220 units) so the
            // near lake shore's approved look (RENDER-01-28) is untouched.
            // The floor reaches 1 by 110 units (RENDER-05-B6): with any less the last water pixel
            // of the shore blended a sliver of alpha over samples the opaque pass left at the sky,
            // a white dotted seam along the coast; a wholly opaque edge is clean (measured with
            // `OPENFORCE_WATER_DEBUG`, shore pixels at alpha 1 show none).
            let edge_floor = mix(0.0, 1.0, smoothstep(25.0, 110.0, dist));
            shore_open = smoothstep(0.0, 0.7, scene_z - water_z);
            alpha = mix(edge_floor, 1.0, shore_open);
        }
    } else {
        if (lake) {
            alpha = mix(material.color.a, 1.0, fresnel);
        }
        alpha = alpha * smoothstep(0.0, 0.3, depth);
    }
    // The sky the surface reflects reads a calmer normal with the distance (round 45): past the
    // mirror's reach the sky cube alone is shown, and at a grazing view its brightness races along
    // the horizon band, so the slightest slope flickered it (kill-12 measurement: 3x the mirror
    // path's change per frame). The slope eases to 0.15 of itself over 150..700 units.
    let env_k = mix(1.0, 0.15, smoothstep(150.0, 700.0, dist));
    var r_env = reflect(-v, normalize(vec3<f32>(n.x * env_k, n.y, n.z * env_k)));
    r_env.y = abs(r_env.y);
    // The cube's own mip with the distance (round 48, the horizon sparkles' last root): the
    // cube's horizon is quantized to its 128-texel faces, and the far sea's reflected ray runs
    // along that texel row - each pixel stepped between the cube's horizon texels, a static
    // row of single-pixel specks no surface term could calm (the kill switches left it; only
    // dissolving the whole far sea removed it). Past a few hundred units the lookup takes the
    // cube's coarser levels, where the horizon ramp spans whole texels and the steps smooth
    // out; the near water keeps the full cube.
    var env = sky_reflection(r_env, smoothstep(300.0, 1500.0, dist) * 3.0);
    // Kill 19: a constant environment (no cloud/sky variation in the reflection).
    if (kill == 19) { env = vec3<f32>(0.5, 0.6, 0.8); }
    // The planar reflection (RENDER-01-23/26): the scene's mirror at this water pixel, bent by
    // the surface's tilt. A body at another level (a lake when the sea's plane was mirrored) keeps
    // the sky cube, blended continuously so no coastline or camera move can switch it.
    if (fluid.reflection.y > 0.5) {
        var ruv = in.clip.xy / fluid.look.yz;
        // The fine ripple plus the wind's and the mini trains' slopes, so the mirror wobbles at
        // ripple scale and stays aligned with the bank (ours, RENDER-01-26); the Gerstner swell
        // already moves the surface itself. The distortion's reach itself rose on the owner's
        // round-33 finding (REFLECTION_DISTORTION, `fluid::gpu`).
        // Far out the wobble's fine part eases off (round 45): the lookup is bent by a slope a
        // pixel cannot resolve there, and the reflected horizon and cloud deck crawled.
        let far_calm = mix(1.0, 0.3, smoothstep(60.0, 400.0, dist));
        let wobble = (tilt + (in.swell + mini) * 0.9) * far_calm / (1.0 + 12.0 * foot * foot) * select(1.0, 0.0, kill == 13);
        let mn = normalize(vec3<f32>(wobble.x * 0.55, 1.0, wobble.y * 0.55));
        let q = frame.view_proj * vec4<f32>(mirror_point(in.world, mn, v, dist), 1.0);
        if (q.w > 0.01) {
            ruv = vec2<f32>(q.x / q.w * 0.5 + 0.5, 0.5 - q.y / q.w * 0.5);
        }
        ruv = mirror_uv(ruv);
        // The target has no mip chain: far out a pixel spans many mirror texels, so the lookup
        // takes a five-tap cross whose reach grows with the distance (a cheap stand-in for the
        // mip a reflection of this size would need), steady under the clock's wobble.
        let mdim = vec2<f32>(textureDimensions(reflection_map));
        let spread = (5.0 * smoothstep(60.0, 500.0, dist)) / mdim;
        var mirror = textureSampleLevel(reflection_map, edge_sampler, ruv, 0.0).rgb * 0.4;
        mirror = mirror + textureSampleLevel(reflection_map, edge_sampler, clamp(ruv + vec2<f32>(spread.x, 0.0), vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).rgb * 0.15;
        mirror = mirror + textureSampleLevel(reflection_map, edge_sampler, clamp(ruv - vec2<f32>(spread.x, 0.0), vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).rgb * 0.15;
        mirror = mirror + textureSampleLevel(reflection_map, edge_sampler, clamp(ruv + vec2<f32>(0.0, spread.y), vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).rgb * 0.15;
        mirror = mirror + textureSampleLevel(reflection_map, edge_sampler, clamp(ruv - vec2<f32>(0.0, spread.y), vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).rgb * 0.15;
        // The near gate (water2): the sea's mirror takes over only with the camera near the
        // surface; a lake keeps its mirror at every distance. The camera's own tilt (the
        // view pitch, radians, positive down, `depth_range.z`) hands the planar mirror over
        // to the sky cube across 25..45 degrees, so a top-down tilt never shows the mirror's
        // stretched steep view — one weight, one picture, no pop.
        let tilt = abs(fluid.depth_range.z);
        let handover = smoothstep(REFLECTION_HANDOVER_START, REFLECTION_HANDOVER_END, tilt);
        let mw = mirror_weight(in.level, fluid.reflection.x, dist, n_opt.y) * near_gain
            * (1.0 - handover) * select(1.0, 0.0, kill == 12);
        if (fluid.map.w > 3.5 && fluid.map.w < 4.5) {
            // Debug 4: the mirror's weight alone (the plane work's read on why a view mixes
            // the mirror or not).
            return vec4<f32>(vec3<f32>(mw), 1.0);
        }
        if (fluid.map.w > 4.5 && fluid.map.w < 5.5) {
            // Debug 5: the mirror's own lookup (u, v) and the plane it reads (height / 64).
            return vec4<f32>(ruv.x, ruv.y, fluid.reflection.x / 64.0, 1.0);
        }
        env = mix(env, mirror, mw);
        // The storm's overcast: the wild study's sea reflects a leaden sky (ours).
        env = env * select(1.0, 0.55, wild > 0.5);
    }
    let lap = fresnel * mix(0.2, 1.0, shore_open);
    var colour = mix(under, env, lap);
    // The dynamic lights reach the water (round 48, RENDER-02-08's open half): a gate torch's
    // or a spell's light lies on the surface around it, in the light's own colour and falloff,
    // over the wave's tilted normal. The water keeps half the land's share — it absorbs most
    // of what it receives — and the contribution is coded like every other light read here.
    if (kill != 20) {
        colour = colour + effect_light_on(in.world, n, false) * 0.5;
    }
    // The rain darkens the body (RENDER-03, ours): the sheeting surface loses its scatter's
    // colour into the grey of its own sky.
    if (frame.weather.z > 0.003) {
        let grey = vec3<f32>(dot(colour, vec3<f32>(0.299, 0.587, 0.114)));
        colour = mix(colour, grey * vec3<f32>(0.62, 0.66, 0.74), frame.weather.z);
    }
    // The snow's shallows whiten (RENDER-03, ours): the banks fill with a slushy pale sheet
    // where the water is barely over the ground, breaking up in its noise.
    if (frame.weather.y > 0.003) {
        let slush = frame.weather.y * (1.0 - smoothstep(0.3, 2.0, depth))
            * (0.45 + 0.55 * noise2(p * 0.31 + vec2<f32>(t * 0.4, 0.0)));
        colour = mix(colour, vec3<f32>(0.82, 0.86, 0.90) * (0.45 + 0.55 * day), slush * 0.55);
    }
    // The wild-sea study (ours, RENDER-01-26): a leaden swell, a magic-lit storm, a lightning
    // flash. Selected only by a scenario step; the shipped look is `Calm`.
    if (wild > 0.5) {
        let crest_w = clamp(crest_lift / 0.45, 0.0, 1.0);
        let slate = vec3<f32>(0.26, 0.32, 0.34);
        colour = mix(colour, slate * (0.45 + 0.55 * day), 0.45);
        colour = colour + vec3<f32>(0.10, 0.55, 0.48) * crest_w * magic * (0.35 + 0.95 * pow(clamp(dot(-v, sun), 0.0, 1.0), 3.0));
        colour = colour + vec3<f32>(0.22, 0.08, 0.40) * (1.0 - crest_w) * magic * 0.35;
        colour = colour + vec3<f32>(0.55, 0.68, 0.85) * flash * (0.25 + 0.75 * crest_w);
    }

    // The sun through the crests (ours): a wave lit from behind glows green-blue.
    let crest = clamp(crest_lift / 0.45, 0.0, 1.0);
    let back = pow(clamp(dot(-v, sun), 0.0, 1.0), 3.0);
    let glow = decode(frame.sun_colour.rgb) * vec3<f32>(0.15, 0.45, 0.4) * crest * (0.25 + 1.5 * back);
    colour = colour + glow * select(1.0, 0.0, night || sun.y <= 0.0) * (1.0 - fresnel);

    // The glint of the sun (by day, in its colour and alpha) or the moon (by night, faint).
    let glint_power = select(320.0, 700.0, night);
    // The glint's lobe widens with the distance (ours, round 45): a pixel far out covers many
    // facets, and the lobe at its near-field power sparkled from frame to frame there. The wider
    // lobe keeps the lobe's energy (peak scaled by the `(p + 2)` ratio), so the sun's path reads
    // as the same light, smoother.
    let glint_wide = glint_power / (1.0 + 7.0 * smoothstep(30.0, 300.0, dist));
    let glint = pow(max(dot(r, sun), 0.0), glint_wide) * (glint_wide + 2.0) / (glint_power + 2.0) * select(1.0, 0.0, kill == 15);
    var glint_colour = decode(frame.sun_colour.rgb) * frame.sun_colour.a * 4.0;
    if (night) {
        glint_colour = vec3<f32>(0.5, 0.55, 0.65);
    }
    var seen = 1.0;
    if (frame.sun_dir.y > 0.0 && glint > 0.001) {
        seen = sun_visibility(in.light_pos) * cloud_visibility(in.world);
    }
    colour = colour + glint_colour * glint * seen * lap * 2.0;

    // Foam: where the ocean folds, the shore's waves break, the ripples run fast (wakes,
    // splashes), and a lapping line at the waterline. `breaking` keeps the shore train's white off
    // the last half metre of depth (ours, RENDER-01-28): a crest that is spent at the bank piled
    // its lace into a white ring around the whole coast (`Screenshots/Sea_seams.png`); the train
    // breaks on the shallows and the lapping line alone meets the shore.
    let breaking = smoothstep(0.1, 0.9, depth);
    var foam = rip.w + sw.w * breaking;
    if (!lake) {
        foam = foam + smoothstep(0.75, 0.25, jacobian) * 0.9;
        // The wild study's storm: the crests fold into foam far more (ours).
        foam = foam + smoothstep(0.55, 0.15, jacobian) * wild * 0.7;
        // Where the swell's crests run against a cliff they burst into foam (ours). A burst at the
        // rock, not a band: within two units of the shore and only where the water there is deep
        // (RENDER-01-28). Six units out over anything, as it was, it painted a white hem along
        // every coast; over a beach the shore train already breaks the waves. Round 36 fades the
        // burst with distance (finding 3: at a cinematic's range this white band read as a bright
        // line outlining the island's silhouette against the ocean).
        let surge = (1.0 - smoothstep(0.4, 2.2, sh.x)) * smoothstep(0.05, 0.3, in.raw)
            * smoothstep(0.6, 2.5, depth) * (1.0 - smoothstep(150.0, 450.0, dist));
        if (surge > 0.0) {
            foam = foam + surge * (0.6 + 0.4 * noise2(p * 0.4 + vec2<f32>(t * 0.3, 0.0)));
        }
    }
    var lapping = 0.0;
    if (depth < 0.08) {
        let lap = 0.05 + 0.03 * sin(t * 1.6 + sh.x * 1.3 + noise2(p * 0.3) * 6.0);
        // The waterline's own line, faint (RENDER-01-13's 0.25; ours, RENDER-01-28): a thin lace,
        // not the white ring the coast had.
        lapping = (1.0 - smoothstep(0.0, lap, depth)) * select(0.18, 0.2, lake);
        // The line is a few centimetres wide: from a distance it is narrower than a pixel and
        // the rasteriser keeps the pixels it happens to touch, a dotted white seam along every
        // coast (RENDER-05-B6). It fades out where one pixel spans more than the line does.
        lapping = lapping * (1.0 - smoothstep(25.0 * reach, 70.0 * reach, dist));
    }
    foam = foam + lapping;
    // The debug views (`OPENFORCE_WATER_DEBUG`): 1 the foam's sources (ripples, shore waves,
    // lapping), 2 the field (depth / 4, shore distance / 30, the fine tile's share), 3 the
    // planar reflection at the water's screen position, 4 the mirror's mix weight alone, 5 the
    // mirror's lookup (u, v) and the plane it reads (height / 64).
    if (fluid.map.w > 0.5 && fluid.map.w < 1.5) {
        return vec4<f32>(rip.w, sw.w, lapping, 1.0);
    }
    if (fluid.map.w > 1.5 && fluid.map.w < 2.5) {
        return vec4<f32>(clamp(depth / 4.0, 0.0, 1.0), clamp(sh.x / 30.0, 0.0, 1.0), w1, 1.0);
    }
    if (fluid.map.w > 2.5 && fluid.map.w < 3.5) {
        var ruv = in.clip.xy / fluid.look.yz;
        let q = frame.view_proj * vec4<f32>(mirror_point(in.world, n, v, dist), 1.0);
        if (q.w > 0.01) {
            ruv = vec2<f32>(q.x / q.w * 0.5 + 0.5, 0.5 - q.y / q.w * 0.5);
        }
        ruv = mirror_uv(ruv);
        return vec4<f32>(textureSampleLevel(reflection_map, edge_sampler, ruv, 0.0).rgb, 1.0);
    }
    foam = clamp(foam * fluid.tone.w, 0.0, 1.0) * select(1.0, 0.0, kill == 14);
    if (foam > 0.02) {
        let pattern = foam_pattern(p, t, foot);
        let cover = smoothstep(0.12, 0.75, foam * (0.45 + 0.9 * pattern));
        let foam_light = decode(vec3<f32>(day)) * (0.7 + 0.3 * max(dot(n, sun), 0.0));
        colour = mix(colour, vec3<f32>(0.85, 0.89, 0.92) * foam_light, cover * 0.9);
    }
    // The distant sea takes over across FAR_SEA_START..FAR_SEA_FULL (vis-ocean-r48,
    // RENDER-01-36); inside the band the sea is drawn exactly as before. The lakes and the wild
    // study keep their own look. Kill 21 draws the far sea the old way (the A/B switch).
    let far_w = select(far_reach, 0.0, lake || wild > 0.5 || kill == 21);
    if (far_w > 0.0) {
        colour = mix(colour, far_sea(in.world, v, dist, foot), far_w);
    }
    if (kill == 22) {
        // Debug 22: the far band (the eye distance over SEA_HORIZON, the sea fog's visibility,
        // the far weight).
        return vec4<f32>(sqrt(dist / SEA_HORIZON), water_visibility(dist, lake), far_w, 1.0);
    }

    // The lightning: a strike lights the whole surface, the crests and the foam most
    // (ours, RENDER-01-26).
    colour = colour + vec3<f32>(0.35, 0.42, 0.55) * flash * (0.25 + 0.75 * (1.0 - smoothstep(0.0, 0.4, foam)));

    // The grid's far edge dissolves into the sky (round 48, the horizon sparkles): the sea's
    // camera-following grid ends at its reach, and the edge's sub-pixel polygon steps aliased
    // into a row of single-pixel specks against the hazy sky (the displaced far field was
    // flattened first - SEA_STILL - but the edge itself kept them). The last stretch fades the
    // surface out: the sea there is fog colour and the sky below the horizon is the same fog
    // colour, so the dissolve reads as nothing.
    alpha = alpha * (1.0 - smoothstep(SEA_EDGE_FADE_START, SEA_EDGE_FADE_END, dist));

    return vec4<f32>(fog_over(colour, water_visibility(dist, lake), 0.0), alpha);
}
"#;

/// The depth resolve (ours, RENDER-01-23): the opaque pass's multisampled depth, the nearest
/// sample turned into the linear eye distance the water's shoreline fade compares against.
const DEPTH: &str = r#"
@group(0) @binding(0) var depth_tex: texture_depth_multisampled_2d;
@group(0) @binding(1) var<uniform> range: vec4<f32>;

struct DepthOut {
    @builtin(position) clip: vec4<f32>,
};

@vertex
fn vs_depth(@builtin(vertex_index) index: u32) -> DepthOut {
    let x = f32((index << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(index & 2u) * 2.0 - 1.0;
    var out: DepthOut;
    out.clip = vec4<f32>(x, y, 0.0, 1.0);
    return out;
}

@fragment
fn fs_depth(in: DepthOut) -> @location(0) f32 {
    let c = vec2<i32>(in.clip.xy);
    var d = 1.0;
    for (var s = 0; i32(s) < 4; s = s + 1) {
        d = min(d, textureLoad(depth_tex, c, s));
    }
    // The left-handed projection: near at 0, far at 1.
    let near = range.x;
    let far = range.y;
    return near * far / max(far - d * (far - near), 1e-4);
}
"#;

/// The compute module.
pub fn compute_source() -> String {
    format!("{FLUID_COMMON}{COMPUTE}")
}

/// The depth-resolve module.
pub fn depth_source() -> String {
    DEPTH.to_string()
}

/// The depth-resolve module for a single-sample frame (lane clouds-r46): the same pass with a
/// plain depth texture, so a frame without multisampling still resolves its depth for the
/// clouds' march (the water's shoreline does not need it there).
pub fn depth_source_single() -> String {
    DEPTH
        .replace("texture_depth_multisampled_2d", "texture_depth_2d")
        .replace(
            "for (var s = 0; i32(s) < 4; s = s + 1) {\n        d = min(d, textureLoad(depth_tex, c, s));\n    }",
            "d = textureLoad(depth_tex, c, 0);",
        )
}

/// The water's render module (after the world's common part).
pub fn render_source() -> String {
    format!(
        "{}{FLUID_COMMON}{}{RENDER}",
        crate::shaders::common_source(),
        near_water_wgsl()
    )
}

/// The near-water band as the shader's constants, shared with the Rust side
/// ([`super::NEAR_WATER_NEAR`] / [`super::NEAR_WATER_FAR`], one constant, no drift), with the
/// on-map water's quality reach ([`super::LAKE_QUALITY_REACH`]) and the reflection handover
/// band (RENDER-01-33).
pub fn near_water_wgsl() -> String {
    format!(
        "const NEAR_WATER_NEAR: f32 = {:.1};\nconst NEAR_WATER_FAR: f32 = {:.1};\nconst LAKE_QUALITY_REACH: f32 = {:.1};\nconst MIRROR_GUARD: f32 = {:.3};\nconst REFLECTION_HANDOVER_START: f32 = {:.3};\nconst REFLECTION_HANDOVER_END: f32 = {:.3};\nconst SEA_STILL_NEAR: f32 = {:.1};\nconst SEA_STILL_FAR: f32 = {:.1};\nconst SEA_EDGE_FADE_START: f32 = {:.1};\nconst SEA_EDGE_FADE_END: f32 = {:.1};\nconst SEA_HORIZON: f32 = {:.1};\nconst SEA_GRID_HALF: f32 = {:.1};\nconst FAR_SEA_START: f32 = {:.1};\nconst FAR_SEA_FULL: f32 = {:.1};\n",
        crate::fluid::NEAR_WATER_NEAR,
        crate::fluid::NEAR_WATER_FAR,
        crate::fluid::LAKE_QUALITY_REACH,
        crate::fluid::gpu::mirror_guard(),
        super::REFLECTION_HANDOVER_START,
        super::REFLECTION_HANDOVER_END,
        crate::fluid::SEA_STILL_NEAR,
        crate::fluid::SEA_STILL_FAR,
        crate::fluid::SEA_EDGE_FADE_START,
        crate::fluid::SEA_EDGE_FADE_END,
        crate::fluid::SEA_HORIZON,
        (crate::fluid::SEA_GRID.side / 2) as f32,
        crate::fluid::FAR_SEA_START,
        crate::fluid::FAR_SEA_FULL,
    )
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    /// Round 39 (I7): every periodic field the surface sums reads one direction. The pieces that
    /// carried their own axes are gone from the render module: the rain's beat is noise (no
    /// `sin(p.x ..)` / `cos(p.y ..)` lattice), the second tile sample is not turned off the wind
    /// when the surface is turned, the detail layers are carried by the wind, and the tiles, the
    /// detail maps and their slopes are read through the one turn (`spec_p` / `spec_v`).
    #[test]
    fn the_mirror_is_read_through_its_guard_band_and_the_far_water_calms() {
        let src = render_source();
        assert!(
            src.contains("const MIRROR_GUARD: f32 = 1.150;"),
            "{}",
            &src[..0]
        );
        assert_eq!(src.matches("mirror_uv(ruv)").count(), 2);
        assert!(
            src.contains("calm_far"),
            "the distant shading normal's calm is gone"
        );
        assert!(src.contains("foam_pattern(p, t, foot)"));
    }

    /// PERF-01-WATER-16: the mirror lookup's clamp is the frame's own, and the CPU's bound
    /// (`crate::fluid::gpu::mirror_slope_bound`) covers exactly the terms the shader sums into
    /// the lookup's normal: `wobble * 0.55` over the detail maps' `tilt`, the lake's `in.swell`
    /// and the `mini` ripples. A change to any of these must move the Rust bound with it.
    #[test]
    fn the_mirrors_carry_is_clamped_to_the_frames_bound() {
        let src = render_source();
        assert!(
            src.contains("let cap = fluid.calm.w;"),
            "the lookup is no longer clamped to the frame's bound"
        );
        // The slope terms the bound sums, and their weights.
        assert!(src.contains("let wobble = (tilt + (in.swell + mini) * 0.9)"));
        assert!(
            src.contains("let mn = normalize(vec3<f32>(wobble.x * 0.55, 1.0, wobble.y * 0.55));")
        );
        assert!(
            src.contains("(n1.xy * keep_a + n2.xy * keep_b + n3.xy * 0.5 * keep_c)"),
            "the detail maps' tilt no longer has three samples with the third at half weight"
        );
        assert!(src.contains("var tilt = spec_v("));
        // The mini ripples: their amplitudes and wave numbers are `MINI_RIPPLE_SLOPE`'s.
        assert!(src.contains("0.012 * k1 * cos(ph1) * wd + 0.008 * k2 * cos(ph2)"));
        assert!(src.contains("let k1 = TAU / 2.6;"));
        assert!(src.contains("let k2 = TAU / 4.1;"));
        // The lake's train: `a * d * (0.6 cos + 0.4 cos)` over unit directions.
        assert!(src.contains("swell = a * d * (0.6 * cos(ph1) * wd + 0.4 * cos(ph2) * wd2);"));
        // The mirror's weight reaches zero at `crate::fluid::MIRROR_REACH`: past it the scissor
        // leaves water out (and skips the pass when nothing is nearer).
        assert!(
            src.contains(&format!(
                "1.0 - smoothstep(700.0, {:.1}, distance)",
                crate::fluid::MIRROR_REACH
            )),
            "the mirror weight's far term moved: MIRROR_REACH no longer matches it"
        );
    }

    #[test]
    fn the_surface_has_one_direction_source() {
        let src = render_source();
        assert!(!src.contains("sin(p.x"), "a separable rain lattice is back");
        assert!(!src.contains("cos(p.y"), "a separable rain lattice is back");
        assert!(
            src.contains("if (fluid.calm.z > 0.5)"),
            "fine_uv turns off the wind"
        );
        // Every read of the baked tiles goes through the turned point.
        for line in src
            .lines()
            .filter(|l| l.contains("textureSampleLevel(ocean_"))
        {
            assert!(
                line.contains("sp /") || line.contains("fine_uv(sp)"),
                "{line}"
            );
        }
        // Every detail-map read goes through the turn too.
        for line in src.lines().filter(|l| l.contains("tangent_normal(detail_")) {
            assert!(line.contains("spec_p("), "{line}");
        }
        assert!(src.contains("slope = spec_v(slope);"));
        assert!(src.contains("var tilt = spec_v("));
    }

    #[test]
    fn the_modules_declare_their_entry_points() {
        let c = compute_source();
        for e in [
            "fn cs_ocean",
            "fn cs_shift",
            "fn cs_step",
            "fn cs_surface",
            "fn cs_patterns",
        ] {
            assert!(c.contains(e), "{e}");
        }
        let r = render_source();
        for e in ["fn vs_sea", "fn vs_lake", "fn vs_sea_body", "fn fs_water"] {
            assert!(r.contains(e), "{e}");
        }
    }

    /// A sea body at its own height (SF2-RENDER-WATER): the submesh's vertices, at their own
    /// height, in the sea's look - not the camera-following grid. SF1's `vs_sea` keeps its grid
    /// at the engine's own level (`Ocean:SetLevel`, 0x00893A70), untouched.
    #[test]
    fn a_sea_body_of_its_own_draws_its_submesh_in_the_sea_look() {
        let r = render_source();
        let Some(start) = r.find("fn vs_sea_body") else {
            panic!("the sea-body stage is missing");
        };
        let body = &r[start..start + r[start..].find("}\n").unwrap_or(0) + 2];
        assert!(body.contains("model_of(inst)"), "{body}");
        assert!(
            body.contains("return place(w.xz, w.y, false);"),
            "the sea body must stand at its submesh's own height, in the sea look: {body}"
        );
        let sf1_stage = ["vs", "sea("].concat();
        assert!(
            !body.contains("fluid.grid2.y") && !body.contains(&sf1_stage),
            "the sea body must not read SF1's sea plane: {body}"
        );
        // SF1's own path is unchanged.
        let Some(grid_start) = r.find("fn vs_sea(") else {
            panic!("vs_sea is missing");
        };
        let grid = &r[grid_start..];
        assert!(grid.contains("out = place(xz, fluid.grid2.y, false);"));
    }

    /// The near gate (water2, the owner's "the ocean stays the distant version until way
    /// closer"): the band's constants reach the shader from the one Rust constant, the mirror's
    /// mix and the wakes' slopes are scaled by `near_gain`, a lake skips the gate, and the sea's
    /// blend fades over the band only — nothing switches.
    #[test]
    fn the_sea_holds_the_distant_look_until_near() {
        let r = render_source();
        // One shared constant, no drift: the Rust constants reach the shader verbatim.
        assert!(
            r.contains(&format!(
                "const NEAR_WATER_NEAR: f32 = {:.1};",
                crate::fluid::NEAR_WATER_NEAR
            )) && r.contains(&format!(
                "const NEAR_WATER_FAR: f32 = {:.1};",
                crate::fluid::NEAR_WATER_FAR
            )),
            "the band constants must reach the shader"
        );
        // The per-pixel gain: the camera's height over the surface point, a lake always full.
        assert!(
            r.contains("smoothstep(NEAR_WATER_NEAR, NEAR_WATER_FAR, frame.eye.y - in.world.y)"),
            "the gain must read the camera's height over the surface"
        );
        assert!(
            r.contains("1.0,\n        lake,\n"),
            "a lake keeps the full look"
        );
        // The two gated consumers.
        assert!(
            r.contains("mirror_weight(in.level, fluid.reflection.x, dist, n_opt.y) * near_gain"),
            "the mirror fades in with the near gate"
        );
        assert!(
            r.contains("rip.yz * RIPPLE_SHADING * near_gain"),
            "the wake slopes fade in too"
        );
    }

    /// Round 36, finding 5: the sea's grid reads the field's lake flag and sinks under the ground
    /// over a lake's own cells, so the sea's plane never covers a lake (the pond north of the
    /// monument read as the sea's plane before).
    #[test]
    fn the_sea_leaves_a_lakes_cells_to_the_lake() {
        let r = render_source();
        assert!(
            r.contains("if (gl.z > 0.5) {\n        out = place(xz, gl.y - SEA_LAKE_SINK, true);"),
            "the sea's grid must sink over a lake's cells"
        );
        assert!(
            r.contains("return vec3<f32>(gv.x - 1000.0 * t, a.y, a.w);"),
            "the field's lake flag must reach the shader"
        );
    }

    /// Kept, by the owner's 2026-12-18 rule (renderwater125): the engine's lake vertex
    /// alpha saturates at 0.6 units of depth (0x0088DE60 path 0), but our soft shoreline
    /// (RENDER-01-23) is the deliberate improvement - the single-sample fade stays
    /// `smoothstep(0.0, 0.3, depth)` and this test names the lines that keep it so.
    #[test]
    fn our_soft_shoreline_keeps_its_own_fade() {
        let r = render_source();
        assert!(
            r.contains("alpha = alpha * smoothstep(0.0, 0.3, depth);"),
            "our shoreline fade (RENDER-01-23) must stay"
        );
        assert!(!r.contains("LAKE_DEPTH_ALPHA_RAMP"), "our shore fade stays");
    }

    /// The ocean's constants are the pixel-shader constants of 0x0094E8C0 (renderwater125):
    /// c1/c2 reach the shader, and the c30/c38..c40 vertex chain that builds the texture
    /// coordinates' w is documented where the constants are named - the ocean pixel
    /// shader's plain texld never reads w, so no term is missing from the colour.
    #[test]
    fn the_ocean_constants_are_the_pixel_constants_of_0094e8c0() {
        let r = render_source();
        assert!(r.contains("const OCEAN_C1: vec3<f32> = vec3<f32>(0.3, 0.3, 0.4);"));
        assert!(r.contains("const OCEAN_C2: vec3<f32> = vec3<f32>(0.05, 0.12, 0.5);"));
        assert!(r.contains("c30 = (0.5,0.5,0.5,0.5)"), "c30 must be named");
        assert!(r.contains("c38 = (0,1,0,1)"), "c38 must be named");
    }

    /// The shore band follows the ground per pixel, not the sea grid per vertex (render2-r66,
    /// the sawtooth along the cliff foot in `shoreline.png`): the vertex sends the swell weights
    /// and the crest lift without the shore's depth fade, and the fragment fades them by its own
    /// depth. Before, `out.weights` carried the per-vertex faded `w0`, `w1` and the clamped lift.
    #[test]
    fn the_shore_fades_per_pixel() {
        let r = render_source();
        assert!(
            r.contains("out.weights = vec4<f32>(select(0.0, 1.0, lake), out_w0, out_w1, lift);"),
            "the vertex must send the weights before the shore's fade"
        );
        assert!(
            r.contains("let shore_k = select(smoothstep(-0.3, 1.0, level_depth), 1.0, lake);"),
            "the fragment must fade the swell by its own depth"
        );
    }

    /// The cyan hairlines along the shore (world-r67): the outline of a region with no bottom
    /// drawn read as shallow water over the half-background colour the resolve left there. The
    /// water's bottom is the deepest of the pixel and its four neighbours, and a bend that lands
    /// on (or next to) a bottomless pixel keeps the pixel's own lookup. Before, the depth gap read
    /// the pixel alone and the refraction always took the bent lookup.
    #[test]
    fn the_refraction_never_reads_the_empty_background_at_an_outline() {
        let r = render_source();
        assert!(
            r.contains("behind_z = max(behind_z, textureLoad(scene_depth, clamp(px + o, vec2<i32>(0), top), 0).x);"),
            "the depth gap must read the deepest of the pixel's cross"
        );
        assert!(
            r.contains("let open = deepest >= fluid.depth_range.y * 0.99;")
                && r.contains(
                    "if (!open || fluid.reflection.w < 0.5) {\n                uv = bent;"
                ),
            "a bend onto a bottomless pixel must keep the pixel's own lookup"
        );
    }

    #[test]
    fn the_modules_parse_and_validate() {
        for (name, src) in [
            ("compute", compute_source()),
            ("render", render_source()),
            ("depth", depth_source()),
        ] {
            let module = naga::front::wgsl::parse_str(&src)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&src)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }
}
