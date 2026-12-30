// SPDX-License-Identifier: GPL-3.0-or-later
//! The world's shaders (RENDER-01-05..10): objects and figures, the terrain, the shadow pass and
//! the sky. Each module is [`COMMON_WGSL`] followed by its own part ([`object_source`],
//! [`terrain_source`], [`sky_source`]).
//!
//! # Colour
//!
//! The original lights and fogs in its gamma-encoded colour space. The textures are sampled
//! linear (sRGB views), so a light factor is raised to 2.2 before it scales a texel (the same
//! product, encoded), and the fog is mixed with the encoded colour and turned back to linear
//! ([`COMMON_WGSL`]'s `apply_fog`).
//!
//! # Instances
//!
//! Every draw reads its placement from a per-instance vertex stream (locations 3..7: the model
//! matrix by columns, then `params`), so one draw covers every visible node of a mesh.

/// The frame's uniform, the fog and the shadow-map lookup, shared by every world shader.
pub const COMMON_WGSL: &str = r#"
// The shadow compare bias in depth units: the sun box is 1200 m deep, so 0.00005 is 6 cm along the
// light. (A bias of 0.0015, 1.8 m, left the feet and legs of a figure unshadowed.)
const SHADOW_BIAS: f32 = 0.00005;
// The normal offset of the shadow lookup (world units, ours, the round-35 finding): a thin,
// cut-out leaf or branch self-shadows at its edge with the depth bias alone, which read as a dark
// rim around the foliage. The lookup point stands this far off the surface along its own normal.
const SHADOW_NORMAL_OFFSET: f32 = 0.06;
const GAMMA: f32 = 2.2;

// A normal that is never NaN (ours, MOD-02-56): a texture that decodes to a zero vector, a
// degenerate triangle or a zero-length half vector would make `normalize` return NaN, and a NaN
// spread by a later pass blackens its whole footprint. The valid case is `normalize`'s own
// arithmetic, bit for bit; only a vector shorter than 1e-6 takes the fallback.
fn safe_normalize(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    return select(fallback, normalize(v), length(v) > 1e-6);
}

// The frame: the camera, the sun's box, the light (RENDER-01-05..07), the fog (RENDER-01-10) and
// the sky. `sun_dir.w` switches the shadow map, `ambient.w` is the exponent a light factor is
// raised to (2.2 for the world's light, 1 for the neutral one), `directed.w` the factor the
// saturated object light is multiplied by, `map_sun.w` the landscape's sun/sky ratio, `map_sky.w`
// its brightness, `terrain` = (cells per side, cells per texture repeat, light map present,
// shadow map texel), `terrain2` = (base repeats, base share, shadow strength, the unlit water's
// day light), `eye.w` the
// time in seconds, `fog_colour` = (encoded colour, fog on, plus how far a dull weather closes the
// far view in: 1 none, 2 all, `lighting::weather_closing`), `fog_a` = the shifted curve
// (a, b, c, d), `fog_b` = (e, -, -, -), `sky_sun.w` / `sky_moon.w` the horizon fog's height and
// density, `sun_colour` the disc's encoded colour and alpha, `sky_misc` = (stars' alpha, night,
// tan of the half horizontal view angle, tan of the half vertical one), `cam_right` /
// `cam_up` / `cam_forward` the view's basis, `cloud_sun` = (`layersun` encoded, environment
// reflections on), `cloud_moon` = (`layermoon` encoded, cloud layer present), `drift` = (the
// cloud layer's offset u, v, -, -), `cloud_shadow` = (the cloud texture's repeats per world unit
// on the ground, the cloud plane's height, the shadow strength, whether the layer exists).
struct Frame {
    view_proj: mat4x4<f32>,
    light_vp: mat4x4<f32>,
    sun_dir: vec4<f32>,
    ambient: vec4<f32>,
    directed: vec4<f32>,
    map_sun: vec4<f32>,
    map_sky: vec4<f32>,
    terrain: vec4<f32>,
    terrain2: vec4<f32>,
    // The ground's sampling options (round 46): the triplanar switch (x: 1 = blend the side
    // projections on steep faces), the scene's slope band's bounds (y = the low normal-y, z =
    // the high one, `terrain::GroundBand`; SF1 writes `SLOPE_LO`/`SLOPE_HI` from `gpu.rs`);
    // w unused.
    ground: vec4<f32>,
    eye: vec4<f32>,
    fog_colour: vec4<f32>,
    fog_a: vec4<f32>,
    // x the far value, y the ground overlay's fade scale, z the cut-outs' smooth outline, w the
    // ground's detail-normal strength (0 off, ours, RENDER-01-83).
    fog_b: vec4<f32>,
    sky_sun: vec4<f32>,
    sky_moon: vec4<f32>,
    sun_colour: vec4<f32>,
    sky_misc: vec4<f32>,
    cam_right: vec4<f32>,
    cam_up: vec4<f32>,
    cam_forward: vec4<f32>,
    cloud_sun: vec4<f32>,
    cloud_moon: vec4<f32>,
    drift: vec4<f32>,
    cloud_shadow: vec4<f32>,
    // The cloud deck (vis-r26): coverage (x), cloud size in world units (y), noise threshold (z),
    // present (w).
    cloud_deck: vec4<f32>,
    // The map's one wind (RENDER-01-27): direction (x, z), the sway strength 0..1, the wind's
    // own speed in world units a second (the rain shears with it, RENDER-03-05). The
    // scenario's override (`wind::set_wind_override`, RENDER-04) stands over the machine's.
    wind: vec4<f32>,
    // The wind's gustiness (RENDER-04): how much the gust field (`wind_gust_at` below) varies
    // around the base strength, 0..=1 (x); the foliage's coupling switch (y: 1 Modern, 0
    // Original; round 39 I7); the ground's wetness 0..1 (z, the director's, RENDER-03-18); w
    // unused.
    wind_gust: vec4<f32>,
    // Up to four spell gushes (RENDER-04): the origin (x, z), the radius and the push's weight
    // (strength x envelope, folded by the frame); a radius of 0 marks the slot unused.
    gushes: array<vec4<f32>, 4>,
    light_pos: array<vec4<f32>, 64>,
    light_colour: array<vec4<f32>, 64>,
    // The Modern light's one bounce term (``lighting.rs``'s `bounce_light`): the ground's colour
    // (linear) in rgb, its strength in w (0 draws no bounce, the Classic path).
    bounce: vec4<f32>,
    // The Modern light's headroom: x the landscape doubling stage's cap (1 Classic, 1.35
    // Modern), y the object light's cap (1 Classic, 1.8 Modern), z the spell/fire reach scale
    // (1 Classic, 1.45 Modern), w their brightness (1 Classic, 2.2 Modern). The exponent of a
    // light factor is `ambient.w` (2.2 Classic, 1.35 Modern).
    exposure: vec4<f32>,
    shafts: vec4<f32>,
    // The water's planar reflection (ours, RENDER-01-23): the plane's height and whether the
    // pass clips everything below it (1 in the mirror pass, 0 otherwise).
    reflection: vec4<f32>,
    // The weather (RENDER-03, ours): the rain over the camera's view (x), the snow (y), the
    // water's darkening (z) and the ground's snow cover (w).
    weather: vec4<f32>,
    // The Classic graphics switches (lane classic-r39): the original water (x), sky (y), light
    // (z); w the atmosphere's angle in radians (0 sunrise, pi sunset).
    classic: vec4<f32>,
    // The original sky's cloud layer offset (RENDER-03-21): xy, wrapped to 0..1; z the Modern
    // point lights; w the ground tone's word (`lighting::GroundTone::frame_word`).
    sky_layer: vec4<f32>,
    // The round-28 weather looks (`crate::quality`, ours, both off by default): x whether the
    // foliage cut-outs take the backlight/transmission term (V-04), y whether the still objects
    // draw the detailed snow cover (V-05); z the ground's detail-normal cap (`1 ± z`, 0 off,
    // RENDER-01-83), w whether the ground reads the sun's map between its taps (RENDER-01-100).
    look: vec4<f32>,
    // The post chain (lane visao31): x whether the ambient occlusion is on, y and z the frame's
    // reciprocal size (the AO image is sampled by screen position), w the AO's strength 0..1.
    post: vec4<f32>,
};
@group(0) @binding(0) var<uniform> frame: Frame;

struct Instance {
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    // x: 1 when the node takes the world's light, 0 when it is drawn unlit (water); y: how far
    // the node is faded out by an effect (0 whole, 1 gone; EFFECT-01-10); z: the target tint,
    // and above its 12 bits the figure's own look (figure_look.rs, 0 for none);
    // w: 1 for a figure, which takes no cast shadow (RENDER-06-J7).
    @location(7) params: vec4<f32>,
};

fn model_of(i: Instance) -> mat4x4<f32> {
    return mat4x4<f32>(i.m0, i.m1, i.m2, i.m3);
}

// How much of the view the fog leaves at a distance from the eye: the curve through the engine's
// three points (a, 1), (b, c), (d, e), the first line before b and the second after, clamped.
fn fog_visibility(dist: f32) -> f32 {
    if (frame.fog_colour.w < 0.5) {
        return 1.0;
    }
    let a = frame.fog_a.x;
    let b = frame.fog_a.y;
    let c = frame.fog_a.z;
    let d = frame.fog_a.w;
    let e = frame.fog_b.x;
    var v: f32;
    if (dist < b) {
        v = 1.0 + (c - 1.0) * (dist - a) / max(b - a, 0.001);
    } else {
        v = c + (e - c) * (dist - b) / max(d - b, 0.001);
    }
    return clamp(v, 0.0, 1.0);
}

// A linear colour seen through the fog at `dist`; `mode` says what the fog fades a blended
// material towards: 0 the fog colour, 1 nothing (added light), 2 white (a multiply), 3 grey (a
// doubling multiply).
fn apply_fog(colour: vec3<f32>, dist: f32, mode: f32) -> vec3<f32> {
    return fog_over(colour, fog_visibility(dist), mode);
}

// How far a dull weather closes the far view in (`lighting::weather_closing`, RENDER-01-99).
fn weather_closing() -> f32 {
    return clamp(frame.fog_colour.w - 1.0, 0.0, 1.0);
}

// The same with the visibility `v` already known (the sea has a law of its own).
fn fog_over(colour: vec3<f32>, v: f32, mode: f32) -> vec3<f32> {
    if (v >= 1.0) {
        return colour;
    }
    if (mode > 0.5 && mode < 1.5) {
        return colour * v;
    }
    var towards = frame.fog_colour.rgb;
    if (mode > 1.5 && mode < 2.5) {
        towards = vec3<f32>(1.0);
    } else if (mode > 2.5) {
        towards = vec3<f32>(0.5);
    }
    let encoded = pow(max(colour, vec3<f32>(0.0)), vec3<f32>(1.0 / GAMMA));
    return pow(mix(towards, encoded, v), vec3<f32>(GAMMA));
}

// A light factor's view colour: the Classic path lives in the engine's gamma-encoded light, the
// Modern path applies its own, softer tone from the linear sum (`frame.ambient.w` holds that
// exponent; it is 1 for the neutral light, which is already linear).
fn encoded_light(light: vec3<f32>) -> vec3<f32> {
    return pow(max(light, vec3<f32>(0.0)), vec3<f32>(frame.ambient.w));
}

// The same, for a *sum* the shader already assembled (the effect lights'): same exponent, so one
// tone governs the frame's term.
fn lit_decode(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(frame.ambient.w));
}

// The round-47 tone (lane tone-r47, RENDER-02): the owner's "the look is oversaturated - make it
// a bit more realistic, not as flat as the grey first-frame state". Measured on the Greyfell
// start's ground, mean HSV saturation is 0.58 (Classic and Modern) against 0.55 in
// `Screenshots/start_original.png`; the daylight scene reads a touch more saturated than the
// original. A luminance-preserving pull of 4 % (`mix(grey, colour, 0.96)`) takes the ground to
// 0.54 - the original's band - while every colour keeps its hue and its luminance, so it does
// not flatten the frame the way the unlit first frame did. Both light modes draw it: the tone is
// presentation, not a light table.
const TONE_SATURATION: f32 = 0.96;
const TONE_LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// Pull a final surface colour 4 % towards its own luminance (see `TONE_SATURATION`).
fn tone_saturation(colour: vec3<f32>) -> vec3<f32> {
    // Ours: the original light has no such pull (RENDER-01-74).
    if (frame.classic.z > 0.5) {
        return colour;
    }
    return mix(vec3<f32>(dot(colour, TONE_LUMA)), colour, TONE_SATURATION);
}

// How much deeper the round-47 casts a shadow than the calibrated strength (lane tone-r47,
// RENDER-02): the owner's "shadows are barely visible"; the bisect found no weakening since
// d6ad3a1d (the shadow/sun ratio under the same spot measured 6 % *deeper* than the pre-merge
// build, so nothing was lost), so this is a deliberate lift rather than a repair - the original
// screenshot's ground carries a much deeper tree shadow than ours (0.302 against 0.391). 1.33 takes a fully covered ground point to the light
// map's own ceiling - it loses 65 % of its light (the calibrated 49 %), which is the darkest the
// engine's `saturate(shadowmap . ShadowFactor) * light.a` can draw - and a covered building face
// a little more of its sun; the shade keeps its blue ambient, so it does not read as black.
const SHADOW_GAIN: f32 = 1.33;

// The mirror pass's shore skirt (round 48, `vs_terrain`): how far the terrain's clip position
// rises in the reflection, so the bank's lowest strip is covered by whole triangles instead of
// the near-plane slivers the mirrored sky shone through.
const MIRROR_SHORE_SKIRT: f32 = 0.12;
// The mirror pass's clip plane (ours, RENDER-01-23): everything below the water is not part of
// the reflected scene. The shore skirt (round 48, `vs_terrain`) raises the terrain's clip
// position, so the cut follows it down in the mirror pass — the picture's lowest strip is
// otherwise filled with exactly the fragments the discard then takes (the strip read as the
// mirrored sky through the bank); what leaks in is the bank's own top centimetres under the
// waterline, which reads as the wet bank.
fn below_reflection_plane(world: vec3<f32>) -> bool {
    let skirt = select(0.0, MIRROR_SHORE_SKIRT, frame.reflection.y > 0.5);
    return frame.reflection.y > 0.5 && world.y < frame.reflection.x - 0.02 - skirt;
}

@group(2) @binding(0) var shadow_map: texture_depth_2d;
@group(2) @binding(1) var shadow_sampler: sampler_comparison;
// The sky cube (RENDER-01-11/14): the dome, the cloud layer and the horizon fog seen from the
// world's centre, linear colour, redrawn as the sky changes.
@group(2) @binding(2) var sky_cube: texture_cube<f32>;
@group(2) @binding(3) var env_sampler: sampler;
// The weather's surface maps (RENDER-09-02, `wetness.rs`): per map cell the wetness (r), the
// snow cover (g, `0..SURFACE_SNOW_MAX`), the standing water (b) and, where a map exists,
// `0.5 + 0.5 * hollowness` in a (round 48: the puddle capacity; 0 means "no map").
@group(2) @binding(4) var surface_map: texture_2d<f32>;
@group(2) @binding(5) var surface_sampler: sampler;
// One texel per 4x4 map cells (`wetness::SURFACE_DOWN`); texel 0's centre lies 1.5 cells in.
const SURFACE_CELL: f32 = 5.6;
const SURFACE_SNOW_MAX: f32 = 0.45;

// How much of the sun reaches a world point under the cloud layer (1 = no cloud): the layer's
// cover projected along the sun to the cloud deck and sampled with the same 3-D density the sky
// draws, so the shadow on the ground belongs to a cloud that is visible. Ours: the engine's
// cloud shadow is not found; the layer's drift, size and speed are the weather's own
// `WeatherCloudLayer` (RENDER-01-11/16).
//
// Round 35 (`RENDER-02-09`): the shade is a **small patch** under one cloud, not a map-wide veil
// (the owner's "clouds shading small areas on the ground", and the second, soft shadow over the
// accurate cast shadow). Two changes make it so: the projection is capped at one cloud's own
// width, so a low sun cannot stretch a shadow across the map (the owner's "at the end of a light
// cycle the clouds move incredibly fast"), and the patch is squared so only a dense core shades.
//
// The deck (ours, vis-l7): a slab of 3-D noise whose base stands CLOUD_ALTITUDE world units above
// the map and which is CLOUD_THICKNESS deep; one cloud is CLOUD_FEATURE units across, and the
// shipped `sky_layer_cirrus` texture shapes it as detail. It drifts with `frame.drift` (the
// weather's 0.25 turns at the script's speed) and is marched along the view for the sky and
// along the sun for the shadow.
//
// Round 36 (`RENDER-02-10`, the owner's "the clouds are flat; give the deck real volume"): the
// slab was a pancake (45 deep against 110 across). `CLOUD_THICKNESS` 45 -> **90**, so a cloud is
// as tall as it is broad.
//
// Round 46 (lane clouds-r46, `RENDER-11-CLOUDS`): the sky no longer marches this density; the
// deck is a ray-marched volume in its own pass (`crate::clouds`), which carries a copy of the
// shape and the same constants (a test pins them together). The shadow here still reads this
// function, so a shadow on the ground belongs to a cloud that is drawn.
const CLOUD_ALTITUDE: f32 = 140.0;
const CLOUD_THICKNESS: f32 = 90.0;
const CLOUD_FEATURE: f32 = 110.0;
// The three octaves' weighted sum has a median of 0.513 (the value noise is uniform); the
// coverage turns into a threshold around it (RENDER-11-01).
const CLOUD_NOISE_MEDIAN: f32 = 0.513;
const CLOUD_COVER_SPREAD: f32 = 0.0605;

fn cloud_hash(p: vec3<f32>) -> f32 {
    let q = fract(p * vec3<f32>(0.1031, 0.1030, 0.0973));
    let r = q + dot(q, q.yzx + vec3<f32>(33.33));
    return fract((r.x + r.y) * r.z);
}

fn cloud_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = p - i;
    let u = f * f * (3.0 - 2.0 * f);
    let c000 = cloud_hash(i);
    let c100 = cloud_hash(i + vec3<f32>(1.0, 0.0, 0.0));
    let c010 = cloud_hash(i + vec3<f32>(0.0, 1.0, 0.0));
    let c110 = cloud_hash(i + vec3<f32>(1.0, 1.0, 0.0));
    let c001 = cloud_hash(i + vec3<f32>(0.0, 0.0, 1.0));
    let c101 = cloud_hash(i + vec3<f32>(1.0, 0.0, 1.0));
    let c011 = cloud_hash(i + vec3<f32>(0.0, 1.0, 1.0));
    let c111 = cloud_hash(i + vec3<f32>(1.0, 1.0, 1.0));
    let x00 = mix(c000, c100, u.x);
    let x10 = mix(c010, c110, u.x);
    let x01 = mix(c001, c101, u.x);
    let x11 = mix(c011, c111, u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
}

// The cloud's shape at a world point, three octaves of drifting value noise (0..1).
fn cloud_shape(world: vec3<f32>) -> f32 {
    let feature = max(frame.cloud_deck.y, 1.0);
    let q = vec3<f32>(
        world.x * (1.0 / feature),
        world.y * (1.0 / CLOUD_THICKNESS),
        world.z * (1.0 / feature),
    );
    // The deck travels WITH the wind (round 39, I7: the noise was read with the phase added, so a
    // feature moved towards `-drift`, against the wind that the drift integrates): the phase is
    // subtracted, a feature at `q0` now stands `drift` further along. The director integrates
    // `speed / size` (cloud widths), which is the lookup's own unit (`q` is in cloud widths).
    let drift = vec3<f32>(frame.drift.x, 0.0, frame.drift.y);
    let a = cloud_noise(q - drift);
    let b = cloud_noise(q * 2.6 - drift * 1.7 + vec3<f32>(0.37, 0.71, 0.19));
    let c = cloud_noise(q * 5.3 - drift * 2.9 + vec3<f32>(0.11, 0.43, 0.87));
    let n = a * 0.56 + b * 0.29 + c * 0.15;
    // The deck's coverage is the weather kind's (`frame.cloud_deck.x`): the noise's own median
    // (0.513, the three octaves' weighted sum) is the level a coverage of 50 % stands at, so
    // `threshold = median + (0.5 - coverage) x SPREAD` gives a sky share near the kind's
    // coverage - clear 8 % -> 0.82, overcast 55 % -> 0.47, storm 88 % -> 0.20 (round 46: the
    // old `0.86 - coverage` clamp never left 0.85, so every kind was a clear sky).
    let cover = clamp(frame.cloud_deck.x, 0.02, 0.98);
    let threshold = CLOUD_NOISE_MEDIAN - log(cover / (1.0 - cover)) * CLOUD_COVER_SPREAD;
    return smoothstep(threshold, threshold + 0.06, n);
}

// The optical density of the layer at a world point: the shape thinned towards the deck's floor
// and ceiling. The sky multiplies the shipped cirrus texture over it as detail; the shadow reads
// this smooth density (a shadow does not need the wisps).
fn cloud_density(world: vec3<f32>) -> f32 {
    let h = clamp((world.y - CLOUD_ALTITUDE) / CLOUD_THICKNESS, 0.0, 1.0);
    let body = sin(h * 3.14159265);
    return cloud_shape(world) * body;
}

// How much of the sun reaches a point inside the deck (1 = a fully lit top, low = a shaded
// base): the density here and one tap up along the sun, so a dense crown shadows the body
// under it (RENDER-02-10, the cloud deck's volume). A low sun rakes the layer and dims it.
fn cloud_sun_light(p: vec3<f32>, sun: vec3<f32>) -> f32 {
    let above = p + sun * (CLOUD_THICKNESS * 0.6 / max(sun.y, 0.35));
    let depth = cloud_density(p) + cloud_density(above) * 1.25;
    return exp(-depth * 1.3);
}

fn cloud_visibility(world: vec3<f32>) -> f32 {
    if (frame.cloud_shadow.w < 0.5) {
        return 1.0;
    }
    let sun = normalize(frame.sun_dir.xyz);
    // A low sun casts no cloud shadow: the projection below would stretch without bound and
    // sweep a whole cloud's shade across the map in a moment (RENDER-02-09).
    if (sun.y < 0.12) {
        return 1.0;
    }
    let h = CLOUD_ALTITUDE + CLOUD_THICKNESS * 0.5;
    // Project onto the deck, but never further than one cloud's own width: a small patch of
    // shade that belongs to one cloud, not a map-wide veil.
    let reach = min((h - world.y) / sun.y, frame.cloud_deck.y);
    let p = world + sun * reach;
    let cover = clamp(cloud_density(p) * 1.5, 0.0, 1.0);
    // Small areas: the shade is the dense core of a cloud squared, so the ground reads as
    // scattered cloud shade rather than a uniform dimming.
    let core_shade = cover * cover;
    return 1.0 - frame.cloud_shadow.z * core_shade * smoothstep(0.12, 0.30, sun.y);
}

// The map's wind field (RENDER-04). This is `wind.rs`'s gust field, written in WGSL: the same
// constants, the same hash and the same blend, so the foliage and the water read one field. A
// value near 1 is the weather's own strength; the value noise takes its samples from a
// 2^20-wrapped lattice of integer cells.
const WIND_GUST_CELL: f32 = 14.0;
const WIND_GUST_TIME: f32 = 3.2;
const WIND_GUST_SEED: u32 = 0x5A17B1E9u;
const WIND_LATTICE_MASK: i32 = 0xFFFFF;

fn wind_hash(x: u32) -> u32 {
    var h = x;
    h = h ^ (h >> 16u);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15u);
    h = h * 0x846ca68bu;
    h = h ^ (h >> 16u);
    return h;
}

fn wind_sample(i: u32, j: u32, k: u32) -> f32 {
    let first = wind_hash(i + WIND_GUST_SEED);
    let second = wind_hash(j ^ 0x9E3779B9u);
    let mixed = wind_hash((first + second) ^ wind_hash(k));
    return f32(mixed & 0x00ffffffu) / 16777215.0;
}

fn wind_octave(px: f32, pz: f32, pt: f32) -> f32 {
    let cell = vec3<i32>(i32(floor(px)), i32(floor(pz)), i32(floor(pt)));
    let f = vec3<f32>(px, pz, pt) - vec3<f32>(cell);
    let u = f * f * (3.0 - 2.0 * f);
    // Every axis wraps at 2^20, so a far map corner still lands inside the hash.
    let i0 = u32(cell.x & WIND_LATTICE_MASK);
    let j0 = u32(cell.y & WIND_LATTICE_MASK);
    let k0 = u32(cell.z & WIND_LATTICE_MASK);
    let i1 = u32((cell.x + 1) & WIND_LATTICE_MASK);
    let j1 = u32((cell.y + 1) & WIND_LATTICE_MASK);
    let k1 = u32((cell.z + 1) & WIND_LATTICE_MASK);
    let low = mix(
        mix(wind_sample(i0, j0, k0), wind_sample(i1, j0, k0), u.x),
        mix(wind_sample(i0, j1, k0), wind_sample(i1, j1, k0), u.x),
        u.y,
    );
    let high = mix(
        mix(wind_sample(i0, j0, k1), wind_sample(i1, j0, k1), u.x),
        mix(wind_sample(i0, j1, k1), wind_sample(i1, j1, k1), u.x),
        u.y,
    );
    return low + (high - low) * u.z;
}

// Two octaves at the shared scale: the low one carries a storm's whole sweep, the sharp one the
// tremble, mixed 2:1 and doubled into "1 = the weather's own strength".
fn wind_gust_at(x: f32, z: f32, t: f32) -> f32 {
    let px = x / WIND_GUST_CELL;
    let pz = z / WIND_GUST_CELL;
    let pt = max(t, 0.0) / WIND_GUST_TIME;
    let base = wind_octave(px, pz, pt);
    let detail = wind_octave((px + 0.31) * 2.1, (pz + 0.63) * 2.1, (pt + 0.17) * 2.1);
    return clamp((base * 0.65 + detail * 0.35) * 2.05, 0.35, 1.9);
}

// The light a spell's effect throws on a point (`RENDER-01-18`'s `SetSphericalLight`): each of
// the frame's effect lights falling off with its reach. The Classic pass is the calibrated
// window; the Modern pass (`lighting.rs`'s MODES, `frame.bounce.w` > 0) burns brighter near the
// source, follows an inverse square inside the window, wraps the diffuse so a fire lights a
// figure's underside, and adds each light's one floor bounce: the same irradiance reflected
// about the surface's own horizon, lit where the surface sees the mirrored light.
fn effect_light(world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    return effect_light_on(world, n, false);
}

// The effect light map's side in texels (0x008A8800: a 512 x 512 RGBA8 target).
const EFFECT_MAP_TEXELS: f32 = 512.0;
// A cell's side in world units (the engine's 1.4, `std_camera::CELL_SIZE`).
const EFFECT_MAP_CELL: f32 = 1.4;

// The pool share a light's colour alpha carries (`effects::eval`, 0x008A8910): `DISC_LIGHT`..+0.5
// the step lights' band, `POOL_LIGHT`..+0.5 the falloff lights', the fraction above the base the
// pool's half-size over the reach; 0 = no stamp (the light hangs under the ground or at its reach
// and higher - the engine's stamp skips both). The height is the light's own cell's, read once
// per light and frame: the engine samples the terrain at the light's x/y when it stamps.
fn stamp_share(a: f32) -> f32 {
    if (a >= 2.0 && a <= 2.6) {
        return clamp((a - 2.0) * 2.0, 0.0, 1.0);
    }
    if (a > 2.6) {
        return clamp((a - 3.0) * 2.0, 0.0, 1.0);
    }
    return 0.0;
}

// One light map texel as the engine fills it (RENDER-02-14): cleared to black (0x008A8AF0), then
// every light's sprite added (0x008A8910 sets the sprite material to mode 7, `ONE, ONE`) - the
// light's colour halved, the sprite's falloff texture `effect_terrainlight.dds` (measured: full to
// 0.45 of the half-size, nothing at it) read at the texel's centre - and the 8-bit target
// saturates each channel at 1.
fn effect_map_texel(centre: vec2<f32>) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 64; i = i + 1) {
        let l = frame.light_pos[i];
        let share = stamp_share(frame.light_colour[i].a);
        if (l.w <= 0.0 || share <= 0.0) {
            continue;
        }
        let half_size = share * l.w;
        let t = distance(l.xz, centre) / max(half_size, 1e-4);
        sum = sum + frame.light_colour[i].rgb * (0.5 * (1.0 - smoothstep(0.45, 1.0, t)));
    }
    return min(sum, vec3<f32>(1.0));
}

// The ground's effect light (RENDER-02-14): the light map spans the map, `(side - 1) x 1.4`
// world units over 512 texels (0x008A8910's `1 / ((side - 1) x 1.4)`; its `- 1/1024` is the
// D3D9 half-texel offset, so a sprite lands centred on the light), and the terrain reads it
// filtered: a pool is as coarse as the map's texels (2.8 world units on a 1024-cell map), never
// sharper than the grid the engine stores it in.
fn effect_light_map(p: vec2<f32>) -> vec3<f32> {
    let texel = max(frame.terrain.x - 1.0, 1.0) * EFFECT_MAP_CELL / EFFECT_MAP_TEXELS;
    // No stamp within reach of this pixel's four texels: nothing to filter.
    var near = false;
    for (var i = 0; i < 64; i = i + 1) {
        let l = frame.light_pos[i];
        let share = stamp_share(frame.light_colour[i].a);
        if (l.w > 0.0 && share > 0.0 && distance(l.xz, p) < share * l.w + 1.5 * texel) {
            near = true;
            break;
        }
    }
    if (!near) {
        return vec3<f32>(0.0);
    }
    let g = p / texel - vec2<f32>(0.5);
    let base = floor(g);
    let f = g - base;
    let c00 = effect_map_texel((base + vec2<f32>(0.5, 0.5)) * texel);
    let c10 = effect_map_texel((base + vec2<f32>(1.5, 0.5)) * texel);
    let c01 = effect_map_texel((base + vec2<f32>(0.5, 1.5)) * texel);
    let c11 = effect_map_texel((base + vec2<f32>(1.5, 1.5)) * texel);
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}

// `ground`: the terrain's reading. The engine lights the ground through its effect light map
// (`DrwEffectLightmap.cpp`, 0x008A8800: a 512 x 512 target the lights are drawn into as
// `effect_terrainlight.msh` sprites), a projection onto the map: a step light's pool on the
// ground is its reach across, wherever the light hangs above it (the Bindstone's 4 units up).
// The Modern point light's falloff (O5-40, ours, FX-01-4): a real light source's - the inverse
// square of the distance over a soft core a fifth of the reach wide, ended at the reach by the
// window `(1 - t^4)^2` so a light still stops where its data says. 2.6 at the source (the
// curve it replaces, `0.85 f^2 (1 + 2 f)`, burned 2.55 there), 0.43 at half the reach.
fn natural_falloff(dist: f32, reach: f32) -> f32 {
    let t = clamp(dist / reach, 0.0, 1.0);
    let t2 = t * t;
    let window = (1.0 - t2 * t2) * (1.0 - t2 * t2);
    let core = 0.2 * reach;
    let inverse_square = 1.0 / (1.0 + (dist * dist) / (core * core));
    return 2.6 * inverse_square * window;
}

// The Modern ground's effect light (O5-40, ours): every light of the frame lights the ground
// per pixel as a real source does - the natural falloff, the ground's own smooth normal against
// the light's direction - instead of the engine's coarse 512-texel light map (the Classic and
// Original light keep the map). Summed like the map, the ground saturates at 1 a channel.
fn modern_ground_light(world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 64; i = i + 1) {
        let l = frame.light_pos[i];
        if (l.w <= 0.0) {
            continue;
        }
        let reach = l.w * frame.exposure.z;
        let d = l.xyz - world;
        if (dot(d, d) >= reach * reach) {
            continue;
        }
        let dist = length(d);
        let dir = d / max(dist, 0.001);
        // A step light (the Bindstone's disc, `DISC_LIGHT`) stays a step on the ground too.
        let a = frame.light_colour[i].a;
        if ((a >= 2.0) && (a <= 2.6)) {
            let inside = 1.0 - smoothstep(0.9, 1.0, dist / reach);
            sum = sum + frame.light_colour[i].rgb * inside;
            continue;
        }
        let ndl = max(dot(n, dir), 0.0);
        sum = sum + frame.light_colour[i].rgb * natural_falloff(dist, reach) * ndl;
    }
    return min(sum, vec3<f32>(1.0));
}

fn effect_light_on(world: vec3<f32>, n: vec3<f32>, ground: bool) -> vec3<f32> {
    if (ground) {
        if (frame.sky_layer.z > 0.5) {
            return modern_ground_light(world, n);
        }
        return effect_light_map(world.xz);
    }
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 64; i = i + 1) {
        let l = frame.light_pos[i];
        if (l.w <= 0.0) {
            continue;
        }
        let d = l.xyz - world;
        let a = frame.light_colour[i].a;
        let step = (a >= 2.0) && (a <= 2.6);
        // Out of reach: nothing below reads the light (the window ends every falloff at the
        // reach), so skip the normalise and the divides for the pixels a lantern does not touch
        // (r59: the 16 slots cost 3.4 ms GPU at 4K on a lantern-lit village before this).
        let near_reach = l.w * select(1.0, frame.exposure.z, frame.sky_layer.z > 0.5);
        if (dot(d, d) >= near_reach * near_reach) {
            continue;
        }
        let dist = length(d);
        let dir = d / max(dist, 0.001);
        let ndl = max(dot(n, dir), 0.0);
        // A step light (`near == far`, the Bindstone's: `effects::DISC_LIGHT` in the colour's
        // alpha, H5): the engine's infinite falloff is full light inside the reach and none
        // outside it; ours softens the rim over its last tenth — that is the light on objects
        // (the stone and figures inside the sphere).
        if (step) {
            let reach = l.w * select(1.0, frame.exposure.z, frame.sky_layer.z > 0.5);
            let inside = 1.0 - smoothstep(0.9, 1.0, dist / reach);
            sum = sum + frame.light_colour[i].rgb * (inside * (ndl * 0.75 + 0.25));
            continue;
        }
        if (frame.sky_layer.z > 0.5) {
            // The Modern falloff: the reach's window (so a light ends where its data says) over
            // a curve that keeps the hot core but carries over its half-reach, so the light
            // visibly reaches the ground and the walls near it. The diffuse wraps half a turn;
            // the bounce lobe is the light mirrored through the surface's own horizon — the
            // fire's light off the ground onto undersides and up the lower walls.
            let reach = l.w * frame.exposure.z;
            let atten = natural_falloff(dist, reach);
            let wrapped = clamp(ndl + 0.5, 0.0, 1.0);
            let back = vec3<f32>(dir.x, -dir.y, dir.z);
            let bounce = max(dot(n, back), 0.0) * 0.5 * (max(dir.y, 0.0) + 0.12);
            sum = sum + frame.light_colour[i].rgb * atten * frame.exposure.w * (wrapped + bounce);
        } else {
            let fall = clamp(1.0 - dist / l.w, 0.0, 1.0);
            let tilted = ndl * 0.75 + 0.25;
            sum = sum + frame.light_colour[i].rgb * (fall * fall) * tilted;
        }
    }
    // The engine's lights saturate where they are gathered (item 32, world-r61): the ground
    // reads its effect lights from the 512 x 512 RGBA8888 light map the sprites are stamped
    // into (0x008A8800), so the sum of a village's lanterns clamps at 1 a channel - the
    // ground's clamp holds in both of our modes now (the Modern path's unclamped sum was the
    // flood of r63 item 5); the objects read theirs from the D3D7 vertex pipeline, whose
    // diffuse sum saturates the same way. Our per-pixel sum ran on unbounded, so nine
    // lanterns over one headquarters added to 6 and flooded the night - the halos alone are
    // the data's, the pile-up was ours. The Modern light keeps its own headroom (exposure.w)
    // on the objects, so its path sums on there.
    return select(min(sum, vec3<f32>(1.0)), sum, frame.sky_layer.z > 0.5 && !ground);
}

fn encode(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / GAMMA));
}

fn decode(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(GAMMA));
}

// What the sky cube shows along a direction, blurred by `rough` mip levels; black when the
// frame has no sky (`cloud_sun.w`).
fn sky_reflection(dir: vec3<f32>, rough: f32) -> vec3<f32> {
    if (frame.cloud_sun.w < 0.5) {
        return vec3<f32>(0.0);
    }
    return textureSampleLevel(sky_cube, env_sampler, dir, rough).rgb;
}

// The surface's weather at a world point (RENDER-09-02): (wetness 0..1, snow cover 0..1,
// standing water 0..1) from the maps when the frame turns them on (`wind_gust.w`); otherwise
// the director's scalars (the wetness, and its cover as the old ground read it) with no
// standing water.
fn surface_weather(world: vec3<f32>) -> vec3<f32> {
    if (frame.wind_gust.w < 0.5) {
        return vec3<f32>(frame.wind_gust.z, frame.weather.w, 0.0);
    }
    let size = vec2<f32>(textureDimensions(surface_map));
    let uv = (world.xz / SURFACE_CELL + vec2<f32>(0.125)) / size;
    let s = textureSampleLevel(surface_map, surface_sampler, uv, 0.0);
    if (s.a < 0.25) {
        return vec3<f32>(frame.wind_gust.z, frame.weather.w, 0.0);
    }
    return vec3<f32>(
        clamp(s.r, 0.0, 1.0),
        clamp(s.g / SURFACE_SNOW_MAX, 0.0, 1.0),
        clamp(s.b, 0.0, 1.0),
    );
}

// The puddle capacity at a world point (round 48, RENDER-09-11): the map's hollowness (how far
// the ground lies under its neighbourhood, zero on a slope), 0 without a map.
fn surface_capacity(world: vec3<f32>) -> f32 {
    if (frame.wind_gust.w < 0.5) {
        return 0.0;
    }
    let size = vec2<f32>(textureDimensions(surface_map));
    let uv = (world.xz / SURFACE_CELL + vec2<f32>(0.125)) / size;
    let a = textureSampleLevel(surface_map, surface_sampler, uv, 0.0).a;
    return clamp((a - 0.5) * 2.0, 0.0, 1.0);
}

// One lattice point's random value, 0..1: a single pass of the wind field's integer hash (the
// rain's surfaces call this per pixel, so one hash per point, not the wind field's three).
fn rain_hash(x: i32, y: i32, salt: u32) -> f32 {
    let h = wind_hash((u32(x & WIND_LATTICE_MASK) * 0x8da6b343u) ^ (u32(y & WIND_LATTICE_MASK) * 0xd8163841u) ^ salt);
    return f32(h & 0x00ffffffu) / 16777215.0;
}

// A smooth value noise over the plane, 0..1 (the puddles' outline and the wet patches).
fn rain_noise(p: vec2<f32>) -> f32 {
    let cell = vec2<i32>(floor(p));
    let f = p - floor(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(rain_hash(cell.x, cell.y, 7u), rain_hash(cell.x + 1, cell.y, 7u), u.x),
        mix(rain_hash(cell.x, cell.y + 1, 7u), rain_hash(cell.x + 1, cell.y + 1, 7u), u.x),
        u.y,
    );
}

// The puddles' depth pattern, 0..1 (high = deep): two octaves at about 6 and 2 world units, so
// a puddle is a few strides across with an irregular rim.
fn puddle_shape(xz: vec2<f32>) -> f32 {
    return rain_noise(xz * 0.17) * 0.7 + rain_noise(xz * 0.55 + vec2<f32>(3.7, 1.3)) * 0.3;
}

// How damp a surface looks for the map's wetness (polish12 render12, ours): one transfer for the
// ground and the objects, so everything stops looking wet together. Under `DAMP_GONE` the
// surface reads dry (the field's last tenth was a faint dark sheen that outlived the visible
// drying by many minutes on the objects, which showed any wetness over 0.003).
const DAMP_GONE: f32 = 0.10;
fn damp_of(wet: f32) -> f32 {
    return smoothstep(DAMP_GONE, 0.55, wet);
}

// The wetness drawn at a point from the map's wetness (round 48): the ground soaks and dries in
// patches (a noise threshold), so the onset spots the ground and the drying leaves damp patches,
// not one uniform fade; a full soak is uniform. Bounded by `damp_of`, so the last patch goes
// when the objects dry.
fn wet_patch(world: vec3<f32>, wet: f32) -> f32 {
    let n = rain_noise(world.xz * 0.4) * 0.65 + rain_noise(world.xz * 1.6) * 0.35;
    let start = DAMP_GONE + n * 0.45;
    return smoothstep(start, start + 0.3, wet) * damp_of(wet);
}

// The sheen of damp ground or a damp object (polish12 render12, ours; replaces round 48's film
// gloss, which read as oil: a dark surface with a sharp sun glint and a sky mirror). Damp soil,
// stone and wood are rough: the sun's highlight stays broad and faint, and the sky shows only
// as a dull, grey lift at a grazing angle, never as a reflection. `damp` scales both.
fn damp_sheen(n: vec3<f32>, world: vec3<f32>, sun_seen: f32, damp: f32) -> vec3<f32> {
    let v = normalize(world - frame.eye.xyz);
    let r = reflect(v, n);
    let cos_v = clamp(dot(-v, n), 0.0, 1.0);
    let fresnel = min(0.03 + 0.97 * pow(1.0 - cos_v, 5.0), 0.12);
    let sky = sky_reflection(r, 6.0);
    let env = vec3<f32>(dot(sky, vec3<f32>(0.30, 0.59, 0.11))) * fresnel * damp;
    let glint = pow(max(dot(r, normalize(frame.sun_dir.xyz)), 0.0), 28.0) * sun_seen
        * decode(frame.directed.rgb) * 0.10 * damp;
    return min(env + glint, vec3<f32>(0.4));
}

// The light a foliage card lets through (V-04, ours, `docs/spec/RENDER-01.md`
// RENDER-01-R28-visshade-1). A leaf is a thin, two-sided card: when it stands between the camera
// and the sun the light crosses it instead of being blocked, and comes out tinted by the leaf's
// own texel. The share is the view's own direction against the sun squared (a card seen edge-on
// to the sun passes least), scaled by the sun's strength (`frame.directed`, decoded like the damp
// sheen's), the shadow and the cloud cover (`sun_seen`), and capped so a crown against the sun
// glows instead of blowing out. `FOLIAGE_PROBE` is how far past the card the shadow is read
// towards the sun: the card's own depth then never shades the light it passes (its own face would
// otherwise extinguish the very leaves that glow), while a branch or a crown layer between the
// leaf and the sun still dims it.
const FOLIAGE_THROUGH: f32 = 0.55;
const FOLIAGE_THROUGH_CAP: f32 = 0.30;
const FOLIAGE_PROBE: f32 = 0.6;

fn foliage_through(texel: vec3<f32>, world: vec3<f32>, sun_seen: f32) -> vec3<f32> {
    let sun = normalize(frame.sun_dir.xyz);
    let to_surface = normalize(world - frame.eye.xyz);
    let back = dot(to_surface, sun);
    if (back <= 0.0) {
        return vec3<f32>(0.0);
    }
    let probe = frame.light_vp * vec4<f32>(world + sun * FOLIAGE_PROBE, 1.0);
    let shade = sun_visibility(probe);
    return min(
        texel * decode(frame.directed.rgb) * (back * back * sun_seen * shade * FOLIAGE_THROUGH),
        vec3<f32>(FOLIAGE_THROUGH_CAP),
    );
}

// The rain's rings on standing water (round 48, RENDER-09-11): drops land on a jittered grid of
// cells, each ring grows and fades over its cycle; a cell drops in proportion to the rain. The
// result is the surface slope (x, z) the rings add to a level normal.
fn rain_ripples(xz: vec2<f32>, t: f32, rain: f32, layers: u32) -> vec2<f32> {
    var slope = vec2<f32>(0.0);
    if (rain < 0.01) {
        return slope;
    }
    for (var layer = 0u; layer < layers; layer = layer + 1u) {
        let scale = select(0.62, 0.41, layer == 1u);
        let p = xz / scale + vec2<f32>(f32(layer) * 0.37, f32(layer) * 0.71);
        let base = floor(p);
        for (var j = -1; j <= 1; j = j + 1) {
            for (var i = -1; i <= 1; i = i + 1) {
                let c = base + vec2<f32>(f32(i), f32(j));
                let ci = vec2<i32>(c);
                let h1 = rain_hash(ci.x, ci.y, 11u + layer);
                let h3 = rain_hash(ci.x, ci.y, 31u + layer);
                let period = 0.7 + h3 * 0.5;
                let phase = t / period + h1;
                let cycle = floor(phase);
                let life = phase - cycle;
                // A cell rains on in proportion to the rain (a new pick each cycle, a new spot).
                let k = u32(i32(cycle) & WIND_LATTICE_MASK) * 0x9E3779B9u;
                let pick = rain_hash(ci.x, ci.y, (41u + layer) ^ k);
                if (pick > rain) {
                    continue;
                }
                let centre = c + vec2<f32>(
                    0.2 + 0.6 * rain_hash(ci.x, ci.y, (23u + layer) ^ k),
                    0.2 + 0.6 * rain_hash(ci.x, ci.y, (53u + layer) ^ k),
                );
                let d = p - centre;
                let dist = length(d);
                let radius = life * 0.55;
                let band = dist - radius;
                let fade = (1.0 - life) * (1.0 - life);
                let wave = sin(band * 38.0) * smoothstep(0.12, 0.0, abs(band)) * fade;
                slope = slope + d / max(dist, 1e-3) * wave;
            }
        }
    }
    return slope * 0.35;
}

// One shadow-map tap: the share of the four texels round `uv` that leave the surface at `z`
// lit (the hardware's bilinear comparison; the original's colour map is read bilinearly).
fn shadow_map_lit(uv: vec2<f32>, z: f32) -> f32 {
    return textureSampleCompareLevel(shadow_map, shadow_sampler, uv, z - SHADOW_BIAS);
}

// How much of the sun reaches a point: 1 outside the shadow map, else a 3x3 filtered compare,
// weakened by the shadow strength.
fn sun_visibility(light_pos: vec4<f32>) -> f32 {
    if (frame.sun_dir.w < 0.5) {
        return 1.0;
    }
    let ndc = light_pos.xyz / light_pos.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x <= 0.0 || uv.x >= 1.0 || uv.y <= 0.0 || uv.y >= 1.0 || ndc.z >= 1.0) {
        return 1.0;
    }
    let texel = frame.terrain.w;
    var lit = 0.0;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            lit = lit + shadow_map_lit(uv + vec2<f32>(f32(dx), f32(dy)) * texel, ndc.z);
        }
    }
    return 1.0 - clamp((1.0 - lit / 9.0) * frame.terrain2.z * SHADOW_GAIN, 0.0, 1.0);
}

// The ground's share of a cast shadow (RENDER-02-11, H2): how much of a ground point the casters
// cover, 0 lit .. 1 covered, read with the engine's soft receiver. The original's colour shadow
// map (ShadowType 2, the stock path) is a 1024 map over the box `focus distance + 7` either side
// (0x007E6000); its receivers average 16 taps at fixed offsets round the point
// (RENDER-01-70). Ours takes the same 16 offsets in the original map's texels, carried to our
// map's uv by the frame (`reflection.w` = one such texel). No strength here: the terrain's own
// rule weighs it.
/*@GROUND_SHADOW@*/

fn ground_shadow_cover(light_pos: vec4<f32>) -> f32 {
    if (frame.sun_dir.w < 0.5) {
        return 0.0;
    }
    let ndc = light_pos.xyz / light_pos.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x <= 0.0 || uv.x >= 1.0 || uv.y <= 0.0 || uv.y >= 1.0 || ndc.z >= 1.0) {
        return 0.0;
    }
    let texel = frame.reflection.w;
    var lit = 0.0;
    for (var k: u32 = 0u; k < taps; k = k + 1u) {
        let o = GROUND_SHADOW_TAPS[k] * texel;
        lit = lit + shadow_map_lit(uv + o, ndc.z);
    }
    // Between lit and covered each tap is read over the texel of the original's map it stands for
    // (RENDER-01-100): our map is finer, and single taps skip the texels between them, so every
    // leaf that crossed one made the ground flicker.
    if (frame.look.w < 0.5 || lit <= 0.0 || lit >= f32(taps)) {
        return 1.0 - lit / f32(taps);
    }
    lit = 0.0;
    for (var k: u32 = 0u; k < taps; k = k + 1u) {
        let c = uv + GROUND_SHADOW_TAPS[k] * texel;
        let h = 0.25 * texel;
        lit = lit + shadow_map_lit(c + vec2<f32>(-h, -h), ndc.z);
        lit = lit + shadow_map_lit(c + vec2<f32>(h, -h), ndc.z);
        lit = lit + shadow_map_lit(c + vec2<f32>(-h, h), ndc.z);
        lit = lit + shadow_map_lit(c + vec2<f32>(h, h), ndc.z);
    }
    return 1.0 - lit / f32(4u * taps);
}
"#;

/// Objects, figures and water: the material's texture and colour, the alpha test, the ambient +
/// directed light (`min(ambient + directed * max(n·sun, 0) * shadow, 1)`) and the fog; plus the
/// shadow pass (the same placement seen from the sun, the alpha test kept so leaves cast
/// leaf-shaped shadows).
const OBJECT_WGSL: &str = r#"
// `uv_scale` is the material block's own UV tiling factor (`TilingU`, `Material::uv_scale`);
// `alpha_cut` is the alpha test (RENDER-01-03: a texel at or below it is not drawn); `fog_mode`
// what the fog fades the material towards (`apply_fog`); `shading` = (the environment
// reflection's strength, the water body: 0 none, 1 sea, 2 lake, the reflective class's
// roughness, its kind: 0 none, 1 metal, 2 glass; RENDER-01-25).
struct Material {
    color: vec4<f32>,
    uv_scale: vec2<f32>,
    alpha_cut: f32,
    fog_mode: f32,
    shading: vec4<f32>,
    // x: how much the surface sways in the wind, 0..1 (RENDER-01-27); y..w the self-illumination
    // colour.
    sway: vec4<f32>,
    // The plant's own wind motion (RENDER-03-12, ours): (the sway period, the crown's
    // amplitude, the leaf flutter's share); w: 1 for a cut-out whose
    // magnified outline may be drawn smooth (RENDER-05-4); all else zeros.
    swing: vec4<f32>,
    // The specular term (RENDER-01-R28-matlook-1, **ours**): x whether a specular map is bound
    // (1) or the highlight is white (0), y the Blinn-Phong exponent, z the strength 0..1, w 0
    // (kept a vec4 for the uniform's 16-byte row). All zero for an SF1 material with no term.
    specular: vec4<f32>,
    // The normal map (RENDER-01-R28-matlook-2): x the strength 0..2 (0 = vertex normal; the
    // owner's levels 0.6 / 1.0 / 1.5, RENDER-01-90), yzw unused. Zero for a material
    // with no map.
    normal: vec4<f32>,
    // xyz: a flat emission colour added after the texture modulation (ours; zero for SF1).
    emission: vec4<f32>,
};

@group(1) @binding(0) var t_diffuse: texture_2d<f32>;
@group(1) @binding(1) var s_diffuse: sampler;
@group(1) @binding(2) var<uniform> material: Material;
// The material's specular colour map and its tangent-space normal map (RENDER-01-R28-matlook-1/
// 2): both sampled linearly (a highlight's tint and a vector, not colours). A material without
// one binds a 1-pixel stand-in whose value the flags in `material.specular.x`/`material.normal.x`
// ignore, so the same pipeline serves every material.
@group(1) @binding(3) var t_specular: texture_2d<f32>;
@group(1) @binding(4) var t_normal: texture_2d<f32>;
// The screen-space ambient occlusion's result (lane visao31, `crate::ao`): one screen-sized image
// every material's group holds (a 1-texel white when the setting is off).
@group(1) @binding(5) var t_ao: texture_2d<f32>;
@group(1) @binding(6) var s_ao: sampler;

// The ambient occlusion an object's fragment takes (`crate::ao`): sampled by the pixel's screen
// position, 1 (no occlusion) while the setting is off. It multiplies the frame's *ambient* term
// only - the sun's direct light, the self-illuminated texels and the effect lights are never
// darkened, which is what keeps it a hint of contact instead of a second shadow.
fn ambient_occlusion(clip: vec2<f32>) -> f32 {
    if (frame.post.x < 0.5) {
        return 1.0;
    }
    let uv = clip * frame.post.yz;
    return clamp(textureSampleLevel(t_ao, s_ao, uv, 0.0).r, 0.0, 1.0);
}

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) light_pos: vec4<f32>,
    @location(3) world: vec3<f32>,
    @location(4) lit: f32,
    @location(5) fade: f32,
    @location(6) tint: vec3<f32>,
    @location(7) figure: f32,
    // faceF1-r41: the face slot (1-based) of a vertex of a talking figure's face submesh, else 0.
    @location(8) @interpolate(flat) face: f32,
    // The figure's own look (figure_look.rs), 0 for a node without one: its wear is drawn by the
    // fragment stage, its shade is in `tint`.
    @location(9) @interpolate(flat) look: f32,
};

// The shade of a figure's look: brightness 3 % a step round 4, warmth 0.8 % a step round 7.
fn look_shade(look: u32) -> vec3<f32> {
    let light = 1.0 + 0.03 * (f32((look >> 8u) & 7u) - 4.0);
    let warm = 0.008 * (f32((look >> 4u) & 15u) - 7.0);
    return light * vec3<f32>(1.0 + warm, 1.0, 1.0 - warm);
}

// A smooth noise of 0..1 over the texture, for the wear.
fn wear_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = p - cell;
    let w = f * f * (3.0 - 2.0 * f);
    let k = vec2<f32>(127.1, 311.7);
    let a = fract(sin(dot(cell, k)) * 43758.547);
    let b = fract(sin(dot(cell + vec2<f32>(1.0, 0.0), k)) * 43758.547);
    let c = fract(sin(dot(cell + vec2<f32>(0.0, 1.0), k)) * 43758.547);
    let d = fract(sin(dot(cell + vec2<f32>(1.0, 1.0), k)) * 43758.547);
    return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

// The wear of a figure's look: dull, dirty patches over its texture, up to a quarter darker, at
// places of the figure's own.
fn look_wear(look: f32, uv: vec2<f32>) -> vec3<f32> {
    let amount = f32(u32(look + 0.5) & 15u) / 15.0;
    let at = uv + vec2<f32>(look * 0.137, look * 0.071);
    let patches = 0.65 * wear_noise(at * 9.0) + 0.35 * wear_noise(at * 31.0);
    let dirt = 0.25 * amount * smoothstep(0.42, 0.72, patches);
    return vec3<f32>(1.0) - dirt * vec3<f32>(0.85, 1.0, 1.15);
}

// The contact ambient occlusion that used to bed a placed thing into the ground here
// (`CONTACT_AO`, RENDER-01-29 §6) is **removed** in round 36 (`RENDER-02-10`): the owner read it
// as a second, soft shadow — a "blob" under figures and objects on top of the accurate cast
// shadow at noon. The *ground*'s own contact darkening (RENDER-01-29 §1, `terrain.rs`'s
// `contact_map`) stays: a building still beds its footprint into the terrain. Only this
// object-side second shadow is gone, so exactly one shadow remains at noon.

// A faded node is drawn as a screen-door dissolve: a pixel is left out when its 4x4 ordered
// dither threshold is below the fade.
fn faded_out(pixel: vec2<f32>, fade: f32) -> bool {
    if (fade <= 0.0) {
        return false;
    }
    let p = vec2<u32>(pixel) % vec2<u32>(4u);
    var order = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
    return (order[p.y * 4u + p.x] + 0.5) / 16.0 < fade;
}

// The sway of a plant in the map's wind (RENDER-03-12's mass model on RENDER-04's field), mesh
// space in and out. A crown leaning on its trunk is an inverted pendulum — the crown's mass
// against the trunk's stiffness swings at the species' period (`SwingKind::numbers`, a beech
// slower and less than a blade). The bend's weight is a height-normalised power curve (round 40
// J1): nothing at the root, the whole plant sways, the crown most — the trunk bends a little,
// the crown over its full length. The leaves flutter at a quick period on top, and a leafless
// crown's flutter share is 0. The gust's own strength rides `frame.wind.z`, mixed by the shared
// gust field at the plant's own anchor (`wind_gust_at`, `frame.wind_gust.x`), so a gale moves
// the same species more and a group never moves in lockstep.
//
// **The bend is a rotation, not a translation** (round 30, the owner's "polygons stretched
// unnaturally during heavy wind"): the species' amplitude is read as a slope, and each vertex is
// turned about the plant's base by the angle its height has (`bend_about`). Two vertices at one
// height turn by one angle, so their distance is untouched; two at different heights turn about
// the same base, so a quad only takes the arc's second-order compression (a few per cent at a
// storm) and the crown dips as it leans. The old rule moved every vertex along the wind by its
// own height's share - a shear that stretched each quad by the difference - and its per-cell
// hashes (a leaf's phase, a branch group's) gave the corners of one quad different amounts and
// tore it. The hashes are gone: the flutter and the branch motion are plant-wide clocks.
//
// The shape is borrowed and adapted (the reasoning is cited, the code is ours):
// * **SpeedTree's published wind model** (IDV, the Legacy UE4/Unity wind): global sway, branch
//   motion and leaf ripple as separate timescales, "global lower in frequency than leaf",
//   gusting as a strength that periodically rises and falls, and the plant responding to
//   strength changes rather than snapping — here the species' period (global), the branch and
//   the flutter (ripple) and the field (gusting).
// * **GPU Gems 3 ch. 16** (Sousa, Crytek): main bending growing with height and detail bending
//   as a second, faster timescale over the first (the chapter's two-part animation split, its
//   `fBF = z·s; (fBF+1)²` height growth; its per-leaf phase needs a painted channel, so ours is
//   plant-wide instead), and its wind sources summed per plant with attenuation — here the
//   gushes.
// * **Unreal's foliage WPO** (the `Wind` actor's direction/strength/speed split,
//   `SimpleGrassWind`'s weight): the same split of one wind vector into direction, strength
//   and speed, and the weight here is the bend curve instead of a painted map.
//
// Mesh space is the **renderer's**: `objects.rs` turns the msb's game axes into y-up before
// the mesh is uploaded, so the height is `mp.y` and the ground plane is `(x, z)` (round 39,
// finding I7: this function used to read `mp.z` as the height, which weighed a crown by its
// north-south offset and pushed the vertices along the vertical, so only the part of a tree
// north of its trunk moved, and little). The plant's own height is the material's `plant_h`
// (the mesh's top above its root, from the loaded vertices), so a 12-unit fir and a 1-unit
// tuft each bend over their own length.
//
// The coupling (`frame.wind_gust.y`: 1 Modern, 0 Original). Original keeps the species' table
// as the baseline (the excursion in world units at the top of a 4-unit plant, the gust field
// fixed in space). Modern (ours) adds: the lean grows with the plant's own height (the same
// slope, any height); the plant leans downwind with the swing on top of that lean instead of
// swinging evenly about its root; the crown trails the trunk (a phase lag with height); the
// branch motion runs at a middle period; the gust field is carried by the wind (the crests
// sweep across the map along the wind direction).
//
// `swing` = (the sway period in seconds, the crown's amplitude at a full gust, the flutter's
// share), as RENDER-03-12 packs it; `w` is no wind (the cut-outs' outline flag).
// Bend a plant's vertex by `angle` radians at the crown, in an arc of radius `height / angle`
// round the horizontal axis across `axis`: (x, z) is the vertex's ground offset from the plant's
// root, y its height. This is a **bend**, not a translation of each vertex by its own amount: a
// ring of vertices at one height turns rigidly (their distances are untouched) and the trunk's
// own length is the arc's, so the mesh keeps its shape and only leans - the owner's "polygons
// stretched unnaturally during heavy wind" finding (RENDER-04 section 15).
fn bend_about(h: vec2<f32>, up: f32, axis: vec2<f32>, angle: f32, height: f32) -> vec3<f32> {
    let across = vec2<f32>(-axis.y, axis.x);
    let along = dot(h, axis);
    let sideways = dot(h, across);
    // A zero axis (no wind direction, no gush this frame) or a vanishing angle bends nothing:
    // without the guard `axis * along2` would collapse every vertex onto the plant's root.
    if (dot(axis, axis) < 0.25 || abs(angle) < 1e-5) {
        return vec3<f32>(h.x, up, h.y);
    }
    // The vertex turns about the plant's base, round the axis across the bend: one angle for one
    // height (a ring of vertices turns rigidly), a smaller one near the root and the largest at
    // the crown. `height` is the plant's, so the caller can keep the angle a share of it.
    let c = cos(angle);
    let s = sin(angle);
    let along2 = along * c + up * s;
    let up2 = -along * s + up * c;
    return vec3<f32>(axis.x * along2 + across.x * sideways, up2, axis.y * along2 + across.y * sideways);
}

fn wind_shift(mp: vec3<f32>, model: mat4x4<f32>, swing: vec4<f32>, plant_h: f32, seconds: f32) -> vec3<f32> {
    let modern = frame.wind_gust.y;
    // The motion scales with the wind's own strength, straight: at the settings' zero wind
    // (`frame.wind.z` 0) a plant does not move at all. Round 41's owner finding: an "idle
    // breath" floor (`max(frame.wind.z, 0.1)`) kept every plant trembling at zero wind, so the
    // dev menu's wind-off still blew; the floor is gone (RENDER-04-WIND 11, ours).
    let strength = frame.wind.z;
    if (swing.y <= 0.0 || strength <= 0.001) {
        return mp;
    }
    let gust = clamp(strength, 0.0, 1.5);
    let height = select(4.0, max(plant_h, 0.5), plant_h > 0.0);
    // The plant's anchor (its mesh origin placed) and the shared field there: one mapped gust
    // over the whole plant, so a group never moves in lockstep and a plant never trembles. The
    // Modern field is read upwind by the distance the wind has carried the air (the deck's
    // drift is that integral), so a crest crosses the map along the wind.
    let anchor = (model * vec4<f32>(0.0, 0.0, 0.0, 1.0)).xyz;
    let carried = frame.drift.xy * max(frame.cloud_deck.y, 1.0) * modern;
    let field_at = anchor.xz - carried;
    let field = 1.0 + (wind_gust_at(field_at.x, field_at.y, seconds) - 1.0) * frame.wind_gust.x;
    // The bend's weight: a height-normalised power curve - nothing at the root, every part of
    // the plant sways, the crown most (round 40 J1, ours; the old hinge's smoothstep held the
    // plant still below its hinge's share of the height, so a tall tree moved only in its crown).
    let crown = clamp(mp.y / height, 0.0, 1.0);
    let bend = pow(crown, 1.6);
    // The wind's direction, in the mesh's own frame: the model carries the mesh into the world,
    // so the inverse (its transpose) turns the world direction back. A unit direction stays
    // unit through the uniform scale. The ground plane is (x, z).
    let w_world = vec3<f32>(frame.wind.x, 0.0, frame.wind.y);
    let dir_mesh = vec3<f32>(
        dot(model[0].xyz, w_world),
        dot(model[1].xyz, w_world),
        dot(model[2].xyz, w_world),
    );
    let dir_len = length(dir_mesh.xz);
    let dir = select(dir_mesh.xz / max(dir_len, 1e-6), vec2<f32>(0.0), dir_len <= 1e-6);
    let side = vec2<f32>(-dir.y, dir.x);
    // The plant's own phase, from where it stands (deterministic, from the anchor). The
    // species' period (mass over stiffness) carries the global sway; a faster second component
    // at 1.61x keeps the motion from reading mechanical (SpeedTree's global-over-leaf order).
    // The Modern crown trails the trunk: the phase lags with the height.
    let seed = dot(vec2<f32>(anchor.x, anchor.z), vec2<f32>(0.823, 0.417));
    let phase = seed + seconds * 6.2831853 / max(swing.x, 0.3) - crown * 0.9 * modern;
    let quick = phase * 1.61 + 1.3;
    let osc = 0.7 * sin(phase) + 0.3 * sin(quick);
    // Modern: the lean downwind with the swing on top (-0.1 .. 1 of the excursion), not an even
    // swing about the root.
    let swung = mix(osc, 0.45 + 0.55 * osc, modern);
    // The species' amplitude as a **slope** (radians) at the crown, not a distance per vertex:
    // the table names the distance at a 4-unit plant (Original; the same lean for any height),
    // and Modern's quarter-of-the-height lean capped at a tenth (round 41).
    let slope = select(swing.y / height, min(swing.y * 0.25, 0.1), modern > 0.5);
    // The bend's angle at this vertex's height, and the sideways sway (a quarter of the lean,
    // as before). Both are functions of the height and of plant-wide clocks only: the old
    // per-cell hashes (the leaves' and the branch groups') gave neighbouring vertices of one
    // quad different amounts and tore it, so they are gone (RENDER-04 section 15).
    let weight = bend * gust * field;
    var lean = swung * slope * weight;
    var aside = sin(quick + 0.7) * 0.12 * slope * weight;
    // The leaves: flutter at the quick period (its length falls as the share rises, as
    // RENDER-03-12 derives it), gone when the species has none (the bare trees). Plant-wide,
    // so a quad keeps its shape; the amount is the species' share of the gust alone (round 41).
    if (swing.z > 0.001) {
        let beat = sin(6.2831853 * seconds / (0.45 + 0.8 * (1.0 - swing.z)) + seed * 1.7);
        lean = lean + beat * swing.z * 0.2 * (1.0 + modern) * slope * bend * weight;
    }
    // Modern branches: the whole plant at a middle period (between the trunk's swing and the
    // leaf's flutter), mostly along the wind.
    if (modern > 0.5) {
        let branch = sin(6.2831853 * seconds / (1.6 + 0.35 * swing.x) + seed);
        lean = lean + branch * 0.3 * slope * weight;
        aside = aside + branch * 0.12 * slope * weight;
    }
    // The strongest storm never over-bends a plant: half a radian at the crown.
    lean = clamp(lean, -0.5, 0.5);
    aside = clamp(aside, -0.5, 0.5);
    // The gushes: each pushes outwards from the blast's centre, over the radius, and the frame
    // itself already folded the envelope into the weight; the push's own reach is 1.2x the
    // crown's full amplitude, so a blast out-bends a storm for its brief life. The push is an
    // angle too (the same reach as a slope), round its own direction.
    var push_world = vec3<f32>(0.0);
    for (var g = 0; g < 4; g++) {
        let blast = frame.gushes[g];
        if (blast.z <= 0.0 || blast.w <= 0.0) {
            continue;
        }
        let d = vec2<f32>(anchor.x, anchor.z) - blast.xy;
        let dist = length(d);
        if (dist >= blast.z) {
            continue;
        }
        let k = 1.0 - dist / blast.z;
        let bell = k * k * (3.0 - 2.0 * k);
        let out = select(vec2<f32>(1.0, 0.0), d / max(dist, 1e-4), dist > 1e-4);
        push_world = push_world + vec3<f32>(out.x, 0.0, out.y) * (bell * blast.w * 0.36);
    }
    // The push's world direction goes back through the same transpose the wind's did.
    let push_mesh = vec3<f32>(
        dot(model[0].xyz, push_world),
        dot(model[1].xyz, push_world),
        dot(model[2].xyz, push_world),
    );
    let push_len = length(push_mesh.xz);
    // A zero-length push (no blast this frame) contributes exactly nothing.
    let push_dir = select(push_mesh.xz / max(push_len, 1e-6), vec2<f32>(0.0), push_len <= 1e-6);
    let push_angle = select(min(push_len, 0.36) / height * bend, 0.0, push_len <= 1e-6);
    // Mesh space in, mesh space out: the root stays planted (bend 0 there), the trunk bends a
    // little and the crown a lot, and the crown dips as it leans (the vertex turns about its
    // base, so the top travels a share of the height instead of sliding sideways).
    var p = vec3<f32>(mp.x, mp.y, mp.z);
    p = bend_about(p.xz, p.y, dir, lean, height);
    p = bend_about(p.xz, p.y, side, aside, height);
    p = bend_about(p.xz, p.y, push_dir, push_angle, height);
    return p;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, in: VsIn, inst: Instance) -> VsOut {
    var out = object_vertex(in, inst);
    out.face = face_flag(inst.params.w, vertex);
    return out;
}

// The object's vertex, shared by the main pass and the shine-through silhouette.
fn object_vertex(in: VsIn, inst: Instance) -> VsOut {
    let model = model_of(inst);
    let mp = wind_shift(in.position, model, material.swing, material.sway.x, frame.eye.w);
    let raw = (model * vec4<f32>(mp, 1.0)).xyz;
    // No inverse-transpose: every instance matrix is a rotation, a translation and one uniform
    // scale (`objects::object_transform`, `Mat4::from_scale`), for which the model matrix turns a
    // normal correctly (the fragment stage normalises it). A non-uniform scale would need a
    // normal matrix here.
    let world_normal = (model * vec4<f32>(in.normal, 0.0)).xyz;
    var out: VsOut;
    out.clip = frame.view_proj * vec4<f32>(raw, 1.0);
    out.normal = world_normal;
    out.uv = in.uv * material.uv_scale;
    // The shadow lookup stands a hair off the surface along its own normal (a normal offset,
    // `SHADOW_NORMAL_OFFSET`): a thin, cut-out leaf or branch otherwise self-shadows at its edge
    // (the depth bias alone cannot cover a surface the light grazes), which read as a dark rim
    // around the foliage. The offset is a real world distance along the light's own depth.
    out.light_pos = frame.light_vp
        * vec4<f32>(raw + safe_normalize(world_normal, vec3<f32>(0.0, 1.0, 0.0)) * SHADOW_NORMAL_OFFSET, 1.0);
    out.world = raw;
    out.lit = inst.params.x;
    out.fade = inst.params.y;
    out.figure = inst.params.w;
    // A target colour's tint (EFFECT-01-10): three 4-bit channels, stored as 15 minus the
    // channel so a node without one (0) is white.
    let packed = u32(inst.params.z + 0.5);
    out.tint = vec3<f32>(1.0) - vec3<f32>(
        f32((packed >> 8u) & 15u),
        f32((packed >> 4u) & 15u),
        f32(packed & 15u),
    ) / 15.0;
    let look = packed >> 12u;
    out.look = f32(look);
    if (look != 0u) {
        out.tint = out.tint * look_shade(look);
    }
    return out;
}

// Alpha-to-coverage for the cut-out materials (RENDER-05-B2): the pipeline of an alpha-tested
// opaque material sets this to 1 and the fragment's alpha becomes its coverage. The engine's test is
// GREATER 0 (RENDER-01-03), so the silhouette is every texel with any alpha; the coverage ramps from
// that edge over the screen-space change of the alpha (one texel's worth magnified, a whole mip's
// worth minified) instead of stepping, so a branch card's edge is smooth at any distance and
// an interior of any partial alpha (>= that change) stays solid, as the engine draws it.
override a2c: f32 = 0.0;

// 1 for Lighting Extreme's near-cascade shadow pipeline (lane shadowflicker82, ours): a
// cut-out caster is discarded by the same outline field its colour pass draws (mip-free),
// not by the mip-sampled alpha cut, whose level changed with the sway's derivatives and
// flipped shadow texels frame to frame on moving foliage.
override shadow_outline: f32 = 0.0;

// 1 for the fading figures' pipeline (RENDER-06-XRAY-02): a figure whose draw alpha is not 1 is
// blended with that alpha (the engine queues it in its sorted transparent pass, 0x008AC1A0 /
// 0x00891C40), not dithered.
override blend_fade: f32 = 0.0;

// `a2c` 2 is a black sheet's pipeline (render2-r64): the coverage is the alpha as it is, so the
// sheet's faint black rim keeps about its own opacity instead of the ramp's solid edge.
fn cutout_coverage(a: f32) -> f32 {
    if (a2c < 0.5 || a2c > 1.5) {
        return a;
    }
    return clamp(a / max(fwidth(a), 1.0 / 255.0), 0.0, 1.0);
}

// The magnified outline of a cut-out (ours, RENDER-05-4, `cutout.rs`). Filtered,
// the engine's `alpha > 0` is the union of the squares round every drawn texel: stairs, however
// fine the texture. Here the texels of the shipped mask are taken as drawn or not drawn, blended
// with a kernel six texels wide, and cut at `OUTLINE_LEVEL`. That kernel alone would lose what is
// one texel thin, so the thin texels (drawn ones in no drawn 2x2 block, and gaps in no empty one)
// are counted again, `OUTLINE_STALK` and `OUTLINE_GAP` times, with a kernel four texels wide.
//
// The mask's texel is a texel of the level `cutout::outline_level` names, read texel by texel: a
// gather reads only the first level, and the water's layout (this one's group) has no texture
// binding left for a view of another.
fn cutout_level() -> i32 {
    return min(i32(abs(material.swing.w) - 0.5), i32(textureNumLevels(t_diffuse)) - 1);
}

// Whether the material's cut-out may take the smooth outline this frame.
fn cutout_smooth() -> bool {
    // The frame's word: 1 the HD copies, 2 every cut-out; negative without the black sheets.
    let which = abs(frame.fog_b.z);
    if (material.swing.w < 0.0) {
        return frame.fog_b.z > 0.5;
    }
    return material.swing.w > 0.5 && (which > 1.5 || (which > 0.5 && material.swing.w > 1.5));
}

// The wide kernel `(1 - (d / 3)^2)^3` at the six texels round a point `t` past the third one, or
// (`slope`) its derivative; both of the kernel divided by its sum.
fn cutout_wide(t: f32, slope: bool) -> array<f32, 6> {
    var weight: array<f32, 6>;
    var change: array<f32, 6>;
    var sum = 0.0;
    var sum_change = 0.0;
    for (var i = 0; i < 6; i = i + 1) {
        let d = t + 2.0 - f32(i);
        let k = max(1.0 - d * d / 9.0, 0.0);
        weight[i] = k * k * k;
        change[i] = k * k * d * (-2.0 / 3.0);
        sum = sum + weight[i];
        sum_change = sum_change + change[i];
    }
    for (var i = 0; i < 6; i = i + 1) {
        let w = weight[i] / sum;
        weight[i] = select(w, (change[i] - w * sum_change) / sum, slope);
    }
    return weight;
}

// The cubic B-spline's weights at the four texels round a point `t` past the second one, and its
// derivative's.
fn cutout_narrow(t: f32) -> vec4<f32> {
    let u = 1.0 - t;
    return vec4<f32>(u * u * u, (3.0 * t - 6.0) * t * t + 4.0, (3.0 * u - 6.0) * u * u + 4.0, t * t * t) / 6.0;
}

fn cutout_narrow_slope(t: f32) -> vec4<f32> {
    let u = 1.0 - t;
    return vec4<f32>(-u * u, (3.0 * t - 4.0) * t, (4.0 - 3.0 * u) * u, t * t) * 0.5;
}

// The texels of six rows of six bits that are in a full 2x2 block (an opening), exact for the
// inner four rows and columns.
fn cutout_solid(rows: array<u32, 6>, y: i32) -> u32 {
    let above = rows[y - 1] & rows[y];
    let below = rows[y] & rows[y + 1];
    let a = above & (above >> 1u);
    let b = below & (below >> 1u);
    return a | (a << 1u) | b | (b << 1u);
}

// The blend and its gradient per mask texel.
fn cutout_field(uv: vec2<f32>) -> vec3<f32> {
    let level = cutout_level();
    let size = vec2<i32>(textureDimensions(t_diffuse, level));
    let p = uv * vec2<f32>(size) - 0.5;
    let base = floor(p);
    let t = p - base;
    let first = vec2<i32>(base) - 2;
    // A black sheet's texel is drawn from the middle of its alpha on, as its 1-bit HD mask was made.
    let cut = select(material.alpha_cut, 0.5, material.swing.w < 0.0);
    let wx = cutout_wide(t.x, false);
    let wy = cutout_wide(t.y, false);
    let dx = cutout_wide(t.x, true);
    let dy = cutout_wide(t.y, true);
    var drawn: array<u32, 6>;
    var empty: array<u32, 6>;
    var field = vec3<f32>(0.0);
    for (var j = 0; j < 6; j = j + 1) {
        // The texels repeat past the border as the sampler repeats.
        let y = ((first.y + j) % size.y + size.y) % size.y;
        var row = 0u;
        var sum = vec2<f32>(0.0);
        for (var i = 0; i < 6; i = i + 1) {
            let x = ((first.x + i) % size.x + size.x) % size.x;
            if (textureLoad(t_diffuse, vec2<i32>(x, y), level).a * material.color.a > cut) {
                row = row | (1u << u32(i));
                sum = sum + vec2<f32>(wx[i], dx[i]);
            }
        }
        drawn[j] = row;
        empty[j] = ~row & 63u;
        field = field + vec3<f32>(sum.x * wy[j], sum.y * wy[j], sum.x * dy[j]);
    }
    let nx = cutout_narrow(t.x);
    let ny = cutout_narrow(t.y);
    let sx = cutout_narrow_slope(t.x);
    let sy = cutout_narrow_slope(t.y);
    var thin = vec3<f32>(0.0);
    for (var j = 1; j < 5; j = j + 1) {
        let stalk = drawn[j] & ~cutout_solid(drawn, j);
        let gap = empty[j] & ~cutout_solid(empty, j);
        let bits = vec4<u32>(2u, 4u, 8u, 16u);
        let one = vec4<f32>((vec4<u32>(stalk) & bits) != vec4<u32>(0u)) * OUTLINE_STALK
            - vec4<f32>((vec4<u32>(gap) & bits) != vec4<u32>(0u)) * OUTLINE_GAP;
        let along = vec2<f32>(dot(one, nx), dot(one, sx));
        thin = thin + vec3<f32>(along.x * ny[j - 1], along.y * ny[j - 1], along.x * sy[j - 1]);
    }
    return field + thin;
}

// How far the smooth outline replaces the plain test: 0 below `MAGNIFIED_LOW` pixels a mask texel,
// 1 above `MAGNIFIED_HIGH`, along the axis that shows the most texels a pixel: a card seen edge-on
// is magnified along itself only, and the blend read once a pixel would dot its thin stalks.
// `ddx`/`ddy` are the texture coordinate's change per pixel.
fn cutout_share(ddx: vec2<f32>, ddy: vec2<f32>) -> f32 {
    let dims = vec2<f32>(textureDimensions(t_diffuse, cutout_level()));
    let texels = max(length(ddx * dims), length(ddy * dims));
    return smoothstep(MAGNIFIED_LOW, MAGNIFIED_HIGH, 1.0 / max(texels, 1e-4));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (select(faded_out(in.clip.xy, in.fade), in.fade >= 1.0, blend_fade > 0.5)) {
        discard;
    }
    if (below_reflection_plane(in.world)) {
        discard;
    }
    var tex = textureSample(t_diffuse, s_diffuse, in.uv);
    if (in.face > 0.5) {
        tex = face_paint(u32(in.face + 0.5), in.uv, tex);
    }
    var tint = in.tint;
    if (in.look > 0.5) {
        tint = tint * look_wear(in.look, in.uv);
    }
    // RENDER-01-23: material diffuse (material.color.rgb, block +0xA2..+0xA4 when UserData bit
    // 0 is set) multiplies the lit texel; the self-illumination term (material.sway.yzw, block
    // +0xA6..+0xA8, shader constant c10) is added WITHOUT the material diffuse, as the object
    // vertex shaders do (0x00BEF5E0 etc.: oD0 = light * v2 * c8 + c10).
    var texel = tex.rgb * tint;
    var c = material.color * vec4<f32>(texel, tex.a);
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    var cover = select(cutout_coverage(c.a), 1.0 - in.fade, blend_fade > 0.5);
    // A magnified cut-out takes the smooth outline (RENDER-05-4): the
    // multisampled main pass only, whose pipelines have `a2c` 1 (2 for a black sheet).
    var smooth_share = 0.0;
    if (a2c > 0.5 && cutout_smooth()) {
        smooth_share = cutout_share(uv_dx, uv_dy);
    }
    if (smooth_share > 0.0) {
        // Four mask texels wide the mean alpha already says whether the whole neighbourhood is
        // drawn or empty (the levels are plain means); only an edge reads the texels.
        var field = vec3<f32>(1.0, 0.0, 0.0);
        let whole = cutout_level() + 2;
        let wide = textureSampleLevel(t_diffuse, s_diffuse, in.uv, f32(whole)).a;
        if (i32(textureNumLevels(t_diffuse)) <= whole || (wide < 0.9985 && wide > 0.0005)) {
            field = cutout_field(in.uv);
        } else if (wide <= 0.0005) {
            field.x = 0.0;
        }
        let dims = vec2<f32>(textureDimensions(t_diffuse, cutout_level()));
        // The blend's change over one pixel; on a thin stalk's ridge it vanishes, so it is never
        // below a tenth of a texel's step.
        let a = uv_dx * dims;
        let b = uv_dy * dims;
        let step = max(
            length(vec2<f32>(dot(field.yz, a), dot(field.yz, b))),
            0.1 * sqrt(abs(a.x * b.y - a.y * b.x)),
        );
        let outline = clamp((field.x - OUTLINE_LEVEL) / max(step, 1e-4) + 0.5, 0.0, 1.0);
        let plain = select(0.0, cover, c.a > material.alpha_cut);
        cover = mix(plain, outline, smooth_share);
        if (cover <= 0.0) {
            discard;
        }
        // At the outline the filtered colour is half the empty texels' colour (a pale or a dark
        // rim): it is read a little further in, along the blend's own slope. On a thin stalk's
        // ridge the slope is 0 and the colour stays where it is.
        if (field.x < OUTLINE_INSIDE && in.face < 0.5) {
            let inward = field.yz * ((OUTLINE_INSIDE - field.x) * smooth_share / max(dot(field.yz, field.yz), OUTLINE_SLOPE));
            let inner = textureSampleGrad(t_diffuse, s_diffuse, in.uv + inward / dims, uv_dx, uv_dy);
            texel = inner.rgb * tint;
            c = material.color * vec4<f32>(texel, tex.a);
        }
    } else if (c.a <= material.alpha_cut) {
        discard;
    }
    let dist = distance(in.world, frame.eye.xyz);
    if (in.lit < 0.5) {
        // Unlit (the water) keeps its own colour, dimmed with the day (`terrain2.w`).
        let dimmed = c.rgb * pow(vec3<f32>(frame.terrain2.w), vec3<f32>(frame.ambient.w));
        return vec4<f32>(apply_fog(dimmed, dist, material.fog_mode), cover);
    }
    // The material's own tangent-space normal map bends the shading normal (RENDER-01-R28-
    // matlook-2); with no map the vertex normal is returned unchanged, so SF1 draws exactly as
    // before. The perturbation reaches the sun's and the lights' diffuse term, the bounce and
    // the damp sheen; the shadow-map lookups keep the vertex normal (they are depth tests, not
    // shading, and a bent normal there would open peter-panning gaps at a silhouette).
    let base_n = safe_normalize(in.normal, vec3<f32>(0.0, 1.0, 0.0));
    let n = perturb_normal(base_n, in.world, in.uv);
    let facing = max(dot(n, frame.sun_dir.xyz), 0.0);
    // The sun's own visibility: the shadow map (1 outside its box) and the cloud cover. The
    // reflective highlight reads this too (RENDER-02-10): it used to fall back to 1 when the face
    // looked away, so a shaded metal or glass face still took the full sun highlight — the
    // light-bleed candidate. A face whose sun is occluded now takes no highlight.
    // A figure is not a receiver of the sun's shadow map (RENDER-06-J7: the original's map is
    // sampled by the terrain only); its own layers used to shade each other in hard patches.
    // The original light (C10, RENDER-08) goes further: the object pass binds no shadow map
    // (the colour shadow of ShadowType 2 reaches the ground only, the terrain shaders'
    // `Shadowmap` s3) and there is no cloud shade, so nothing's sun is ever occluded.
    let shadowed = select(sun_visibility(in.light_pos), 1.0, in.figure > 0.5);
    // The cloud cover on its own (the foliage's transmission reads it without the shadow map).
    let cloud = cloud_visibility(in.world);
    let vis = select(shadowed * cloud, 1.0, frame.classic.z > 0.5);
    let original = frame.classic.z > 0.5;
    // The vertex light saturates at its cap and is then scaled: Classic at 1 with the calibrated
    // doubling gain; Modern has the sun's light headroom (``lighting.rs``'s numbers) and puts the
    // boost in the colour itself, so full-facing texels can exceed the neutral doubling and the
    // tone (ambient.w) is the frame's own.
    // The object's own light. The ambient occlusion (lane visao31) scales only the ambient term;
    // with the setting off the expression is the one this shader has always computed.
    var ambient = frame.ambient.rgb;
    if (frame.post.x > 0.5) {
        ambient = ambient * mix(1.0, ambient_occlusion(in.clip.xy), frame.post.w);
    }
    let light = min(ambient + frame.directed.rgb * facing * vis, vec3<f32>(frame.exposure.y));
    var lit = c.rgb * encoded_light(light * frame.directed.w);
    lit = lit + c.rgb * lit_decode(effect_light(in.world, n));
    // The Modern light's bounce (``lighting.rs``'s `bounce_light`): the lit ground's light in
    // the colours the light map is already drawn with, on the share of the hemisphere below the
    // face — a figure's underside and every surface looking down the lighted ground. ``Classic``
    // draws none.
    if (frame.bounce.w > 0.0) {
        let below = clamp(0.5 - 0.5 * dot(n, vec3<f32>(0.0, 1.0, 0.0)), 0.0, 1.0);
        lit = lit + c.rgb * frame.bounce.rgb * frame.bounce.w * (below * below);
    }
    // Self-illuminated texels (RENDER-01-03's 0xA6 word, c10) glow on their own, so windows,
    // lanterns and fire meshes read at night even outside a spell's light. The texture factor
    // stays the texel; the material diffuse has already multiplied only the light above.
    lit = lit + texel * material.sway.yzw;
    // A flat emission (ours): not modulated by the texel; zero for every SF1 material.
    // Its w marks a glow that follows the texel's brightness (the lava golem's veins, ours).
    var glow = material.emission.xyz;
    if (material.emission.w > 0.5) {
        glow = glow * smoothstep(0.30, 0.70, dot(c.rgb, vec3<f32>(0.299, 0.587, 0.114)));
    }
    lit = lit + glow;
    // The weather on the surface (RENDER-09-02): a wet face darkens and takes the water film's
    // sheen; snow settles on the faces that look up (not on the figures, who walk through it).
    if (frame.wind_gust.w > 0.5) {
        let here = surface_weather(in.world);
        // Round 48: an object's own wetness is the air's (the map's wetness where it stands),
        // never the ground's standing water - a roof over a puddle is not a mirror. Faces that
        // look up catch the rain fully, walls and undersides less; a figure is soaked evenly.
        let up = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
        // polish12 render12: the ground's damp transfer (`damp_of`), so an object dries with
        // the ground around it; darker and a little glossier, never a film.
        let wet = damp_of(here.x) * select(mix(0.6, 1.0, up), 0.85, in.figure > 0.5);
        if (wet > 0.003) {
            lit = lit * (1.0 - 0.22 * wet) + damp_sheen(n, in.world, vis, wet) * select(0.7, 0.45, in.figure > 0.5);
        }
        if (here.y > 0.003 && in.figure < 0.5) {
            let snow_lit = vec3<f32>(0.90, 0.92, 0.96) * encoded_light(light * frame.directed.w);
            if (frame.look.y > 0.5) {
                // The detailed cover (V-05, ours, RENDER-09-R28-visshade-2): the world-up mask's
                // edge is irregular (the same value noise the puddles' rims read, a stride wide,
                // so a sloped roof's or a rock's snow is ragged and not a shape cut by the normal
                // alone), the cover's thickness wanders a little with it, and the surface's own
                // detail shows through (a dark plank or a carved ridge is snowed over less than a
                // smooth pale face) instead of one flat white sheet.
                let grain = rain_noise(in.world.xz * 0.8
                    + vec2<f32>(in.world.y * 0.6, in.world.y * 0.37));
                let up = smoothstep(0.35, 1.0, n.y + (grain - 0.5) * 0.7);
                let luma = dot(tex.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
                let lie = (0.62 + 0.38 * smoothstep(0.05, 0.55, luma)) * (0.85 + 0.15 * grain);
                lit = mix(lit, snow_lit, here.y * up * lie * 0.9);
            } else {
                let up = smoothstep(0.55, 0.9, n.y);
                lit = mix(lit, snow_lit, here.y * up * 0.9);
            }
        }
    }
    // The foliage's backlight (V-04, ours, RENDER-01-R28-visshade-1): a leaf lets the sun
    // through when it stands between the camera and the sun. Only a plant's cut-out card
    // (`material.sway.x` is the plant's height, RENDER-01-27, so a trunk card that is opaque
    // has `material.alpha_cut` -1 and takes nothing), never a figure; night and dawn take none
    // (the sun below the horizon, and `sky_misc.y` is the night), and the sun's own strength,
    // its shadow and the cloud cover scale it.
    if (frame.look.x > 0.5 && material.sway.x > 0.0 && material.alpha_cut > -0.5 && in.figure < 0.5 && frame.sky_misc.y < 0.5 && frame.sun_dir.y > 0.0) {
        lit = lit + foliage_through(c.rgb, in.world, cloud) * cover;
    }
    let strength = material.shading.x;
    if (original) {
        // `MODULATE2X` saturates the drawn texel (RENDER-08-C10); the original has no metal
        // highlight (RENDER-05-B9).
        return vec4<f32>(apply_fog(tone_saturation(min(lit, vec3<f32>(1.0))), dist, material.fog_mode), cover);
    }
    if (strength > 0.0 && frame.cloud_sun.w > 0.5) {
        lit = lit + reflection(c.rgb, n, in.world, vis) * strength;
    }
    // The material's own specular highlight (RENDER-01-R28-matlook-1), on the perturbed normal;
    // zero for a material with no term, so SF1 draws exactly as before.
    lit = lit + specular_term(in.uv, n, in.world, vis);
    return vec4<f32>(apply_fog(tone_saturation(lit), dist, material.fog_mode), cover);
}

// The units' flat shade (UI-01-SHADES, RENDER-06-XRAY-01): the engine's "Flat shades" pass
// (0x008919C0, render mode 3) draws every listed figure as one untextured colour where it lies
// behind what the depth holds (0x0094C480: depth test GREATER, no depth write, source alpha),
// before the figures themselves are drawn - so exactly the parts a building or a plant hides
// show. The colour is 0x00892570's: a light blue for every figure that is not hostile to the
// local player, red for a hostile one, both at alpha 0.706. The texels the lit draw cuts out
// (hair cards, leaves) are cut out here too (ours), so the shape stays the unit's.
@fragment
fn fs_silhouette(in: VsOut) -> @location(0) vec4<f32> {
    // A figure faded out altogether (a hidden one) leaves no shade.
    if (in.fade >= 1.0) {
        discard;
    }
    let tex = textureSample(t_diffuse, s_diffuse, in.uv);
    if (material.color.a * tex.a <= material.alpha_cut) {
        discard;
    }
    // The reach (ours, r44): only what stands within SHINE_NEAR..SHINE_FAR (world units, on the
    // ground) of the camera's focus - the hero in play - shows through, fading out towards
    // the far end; the original shades every listed figure.
    let focus = frame.eye.xyz + frame.cam_forward.xyz * frame.cam_forward.w;
    let away = length(in.world.xz - focus.xz);
    let reach = 1.0 - smoothstep(SHINE_NEAR, SHINE_FAR, away);
    if (reach <= 0.0) {
        discard;
    }
    // The side codes (worldfx-r47): 1 own, 2 neutral, 3 hostile.
    let tint = select(SHADE_FRIEND, SHADE_HOSTILE, in.face == 3.0);
    return vec4<f32>(tint, SHADE_ALPHA * reach);
}

// 0x00892570's colours: the stored floats (0x3F018182, 0x3F1A9A9B, 0x3F67E7E8, that is
// 129, 154, 231; red 1, 0, 0) are display values, and this target encodes sRGB on write, so
// they are given linear here.
const SHADE_FRIEND: vec3<f32> = vec3<f32>(0.219526, 0.323143, 0.799103);
const SHADE_HOSTILE: vec3<f32> = vec3<f32>(1.0, 0.0, 0.0);
// Its alpha, 0x3F34B4B5.
const SHADE_ALPHA: f32 = 0.705882;

// The shine-through reach (ours, r44): full strength within 20 units (about 14 cells) of the
// camera's focus on the ground, gone at 34 units (about 24 cells).
const SHINE_NEAR: f32 = 20.0;
const SHINE_FAR: f32 = 34.0;

// The shine-through silhouette (ours, UI-01, C11): how far towards the eye the silhouette pass
// pulls a figure before it tests "behind what is drawn". The pass draws where the stored depth
// is nearer than the figure; without the pull a figure's own front (its torso in front of its
// far arm, its cloak over its legs) counted as an occluder, so the tint lay over the figure
// itself and the figure read as transparent. A figure is about a unit deep: pulled 1.2 units
// forward, its own parts are all in front of the stored depth, and only a real occluder (a
// tree, a wall) further in front still hides the pulled figure.
const SILHOUETTE_PULL: f32 = 1.2;
@vertex
fn vs_silhouette(in: VsIn, inst: Instance) -> VsOut {
    var out = object_vertex(in, inst);
    // The overlay-slot lane carries the side code here (worldfx-r47): the gpu sets it on the
    // silhouette draw's own copy of the instance; fs_silhouette reads the tint from it.
    out.face = inst.params[3];
    let to_eye = frame.eye.xyz - out.world;
    let pulled = out.world + normalize(to_eye) * min(SILHOUETTE_PULL, length(to_eye) * 0.5);
    out.clip = frame.view_proj * vec4<f32>(pulled, 1.0);
    return out;
}

// The cap on a reflective material's specular sum (RENDER-02-10, ours): a bright sky plus the
// sun's own highlight on a metal or glass face summed past the display's range and clipped to a
// saturated streak — the light-bleed candidate. One (the display's own top) keeps the highlight a
// highlight instead of a white column.
const REFLECTION_CAP: f32 = 1.0;

// The cap on a material's own specular term (RENDER-01-R28-matlook-1, ours): a bright `spcl` map
// under a strong sun summed past the display's range and clipped to a white streak. One keeps the
// highlight a highlight; the term is also scaled by the material's strength (0..1), so a tasteful
// material stays under it.
const SPECULAR_CAP: f32 = 1.0;

// Whether the face is turned towards the eye relative to the derived tangent basis, so a
// mirrored UV layout on the same texture does not produce an inside-out perturbation. The basis
// is derived per pixel: `dpdx`/`dpdy` of the world position and the scaled UV give the tangent
// and bitangent (no per-mesh tangent attribute is carried, RENDER-01-R28-matlook-2).
fn tangent_basis(n: vec3<f32>, world: vec3<f32>, uv: vec2<f32>) -> mat3x3<f32> {
    let dp1 = dpdx(world);
    let dp2 = dpdy(world);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let det = duv1.x * duv2.y - duv2.x * duv1.y;
    // A degenerate UV island (a texel-thin fan) has no tangent: fall back to the vertex normal.
    if (abs(det) < 1e-9) {
        return mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), n);
    }
    let inv = 1.0 / det;
    let t = (dp1 * duv2.y - dp2 * duv1.y) * inv;
    let b = (dp2 * duv1.x - dp1 * duv2.x) * inv;
    // Gram-Schmidt: the tangent is made perpendicular to the vertex normal, then the bitangent
    // is their cross (its UV hand is kept by the sign of the vertex normal).
    let t_ortho = safe_normalize(t - n * dot(n, t), vec3<f32>(1.0, 0.0, 0.0));
    let sign = select(-1.0, 1.0, dot(cross(n, t_ortho), b) >= 0.0);
    let b_final = cross(n, t_ortho) * sign;
    return mat3x3<f32>(t_ortho, b_final, n);
}

// The shading normal a material's tangent-space map asks for (RENDER-01-R28-matlook-2): red and
// green are x and y in `0..1` (a texel of 128 is 0), z is reconstructed positive; the vector is
// taken into the surface's basis and blended from the vertex normal by the material's strength.
// `nothing` when no map is bound (the caller keeps the vertex normal, byte-identical to before).
fn perturb_normal(n: vec3<f32>, world: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let strength = material.normal.x;
    if (strength <= 0.0) {
        return n;
    }
    let s = textureSample(t_normal, s_diffuse, uv).rg;
    let xy = s * 2.0 - vec2<f32>(1.0);
    let z = sqrt(max(1.0 - dot(xy, xy), 0.0));
    let basis = tangent_basis(n, world, uv);
    let mapped = safe_normalize(basis * vec3<f32>(xy, z), n);
    return safe_normalize(mix(n, mapped, clamp(strength, 0.0, 2.0)), n);
}

// A material's own specular highlight (RENDER-01-R28-matlook-1, ours): a Blinn-Phong term for the
// sun and each of the frame's effect lights — the light direction against the surface normal
// and the half vector to the eye, raised to the material's exponent, weighted by the light's
// own visibility. The tint is the material's `spcl` map's RGB (white when it has none). Capped
// (SPECULAR_CAP) so a bright map cannot blow out. `sun_seen` scales the sun's share (the shadow
// map and the cloud cover). A material with no term returns 0 and changes nothing.
fn specular_term(uv: vec2<f32>, n: vec3<f32>, world: vec3<f32>, sun_seen: f32) -> vec3<f32> {
    let strength = material.specular.z;
    if (strength <= 0.0) {
        return vec3<f32>(0.0);
    }
    let v = safe_normalize(frame.eye.xyz - world, vec3<f32>(0.0, 0.0, 1.0));
    let exponent = max(material.specular.y, 1.0);
    // A `spcl` map is bound (flag 1): its RGB is the highlight's tint; no map is white.
    var tint = vec3<f32>(1.0);
    if (material.specular.x > 0.5) {
        tint = textureSample(t_specular, s_diffuse, uv).rgb;
    }
    var sum = vec3<f32>(0.0);
    // The sun.
    let sun = safe_normalize(frame.sun_dir.xyz, vec3<f32>(0.0, 1.0, 0.0));
    let sun_h = safe_normalize(sun + v, sun);
    sum = sum + decode(frame.directed.rgb)
        * pow(max(dot(n, sun_h), 0.0), exponent) * max(dot(n, sun), 0.0) * sun_seen;
    // The effect lights (RENDER-01-18).
    for (var i = 0; i < 4; i = i + 1) {
        let l = frame.light_pos[i];
        if (l.w <= 0.0) {
            continue;
        }
        let d = l.xyz - world;
        let dist = length(d);
        let fall = clamp(1.0 - dist / l.w, 0.0, 1.0);
        let li = d / max(dist, 0.001);
        let h = safe_normalize(li + v, li);
        sum = sum + decode(frame.light_colour[i].rgb)
            * pow(max(dot(n, h), 0.0), exponent) * max(dot(n, li), 0.0) * (fall * fall);
    }
    return min(sum * tint * strength, vec3<f32>(SPECULAR_CAP));
}


// The environment-mapped specular of a reflective material (RENDER-01-14/25): the sky cube
// along the reflected view, a Schlick Fresnel (metal reflects more face-on than glass), a
// highlight of the directed light and of a spell's lights, and a per-texel weight that keeps
// the coloured cloth and dark leather parts of a mixed texture dull. The strength, the class
// and the roughness come from the data-first label (RENDER-01-24).
fn reflection_lights(r: vec3<f32>, world: vec3<f32>, sharp: f32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 4; i = i + 1) {
        let l = frame.light_pos[i];
        if (l.w <= 0.0) {
            continue;
        }
        let d = l.xyz - world;
        let dist = length(d);
        let fall = clamp(1.0 - dist / l.w, 0.0, 1.0);
        let spot = pow(max(dot(r, d / max(dist, 0.001)), 0.0), sharp);
        sum = sum + decode(frame.light_colour[i].rgb) * (spot * fall * fall);
    }
    return sum;
}

fn reflection(texel: vec3<f32>, n: vec3<f32>, world: vec3<f32>, sun_seen: f32) -> vec3<f32> {
    let v = safe_normalize(world - frame.eye.xyz, vec3<f32>(0.0, 0.0, 1.0));
    let r = reflect(v, n);
    let cos_v = clamp(dot(-v, n), 0.0, 1.0);
    // The class's base reflectance: metal is high face-on, glass mostly at the rim (ours).
    let kind = material.shading.w;
    var f0 = 0.30;
    if (kind > 1.5) {
        f0 = 0.22;
    } else if (kind > 0.5) {
        f0 = 0.58;
    }
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - cos_v, 5.0);
    let e = encode(texel);
    let hi = max(e.r, max(e.g, e.b));
    let lo = min(e.r, min(e.g, e.b));
    let grey = 1.0 - (hi - lo) / max(hi, 1e-3);
    let luma = dot(e, vec3<f32>(0.2126, 0.7152, 0.0722));
    // Mixed textures stay mixed: a bright, grey texel reflects, a coloured or dark one less.
    // A metal label still lets gold and bronze through (0.45 of the weight), while the dark
    // leather strap of the same texture stays dull.
    let mask = (0.45 + 0.55 * grey) * smoothstep(0.08, 0.45, luma);
    let peak = max(texel.r, max(texel.g, texel.b));
    let tint = mix(vec3<f32>(1.0), texel / max(peak, 1e-3), 0.65);
    let rough = clamp(material.shading.z, 0.0, 1.0);
    let env = sky_reflection(r, 0.35 + 2.6 * rough) * fresnel;
    let sharp = mix(220.0, 24.0, rough);
    let highlight = pow(max(dot(r, safe_normalize(frame.sun_dir.xyz, vec3<f32>(0.0, 1.0, 0.0))), 0.0), sharp) * sun_seen
        * decode(frame.directed.rgb) * (1.4 - rough);
    let lamps = reflection_lights(r, world, sharp * 0.5);
    // The specular is capped (RENDER-02-10): a bright sky plus the sun's own highlight on a
    // metal or glass face summed past the display's range and clipped to a saturated streak
    // (the light-bleed candidate). The cap keeps the highlight a highlight.
    return min((env + highlight + lamps) * tint * mask, vec3<f32>(REFLECTION_CAP));
}

struct ShadowOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) fade: f32,
};

@vertex
fn vs_shadow(in: VsIn, inst: Instance) -> ShadowOut {
    var out: ShadowOut;
    let model = model_of(inst);
    let mp = wind_shift(in.position, model, material.swing, material.sway.x, frame.eye.w);
    let world = model * vec4<f32>(mp, 1.0);
    out.clip = frame.light_vp * vec4<f32>(world.xyz, 1.0);
    out.uv = in.uv * material.uv_scale;
    out.fade = inst.params.y;
    return out;
}

@fragment
fn fs_shadow(in: ShadowOut) {
    if (faded_out(in.clip.xy, in.fade)) {
        discard;
    }
    let a = textureSample(t_diffuse, s_diffuse, in.uv).a * material.color.a;
    // Where the sun's map magnifies the mask, the caster has the outline that is drawn
    // (RENDER-05-4); elsewhere the shadow's own cut stands.
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    if (shadow_outline > 0.5 && material.swing.w > 0.5 && cutout_smooth()) {
        // The near cascade's cut-outs at the drawn outline (lane shadowflicker82): the
        // field is read at its fixed level, so the silhouette stands where the colour
        // pass puts it however the caster sways across the map's texels.
        if (cutout_field(in.uv).x <= OUTLINE_LEVEL) {
            discard;
        }
    } else if (cutout_smooth() && cutout_share(uv_dx, uv_dy) > 0.5) {
        if (cutout_field(in.uv).x <= OUTLINE_LEVEL) {
            discard;
        }
    } else if (a <= max(material.alpha_cut, 0.5)) {
        discard;
    }
}

// The godray mask (crate::shafts): the same casters, white on black, at a quarter resolution.
struct MaskOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) fade: f32,
};

@vertex
fn vs_mask(in: VsIn, inst: Instance) -> MaskOut {
    var out: MaskOut;
    let model = model_of(inst);
    let mp = wind_shift(in.position, model, material.swing, material.sway.x, frame.eye.w);
    let world = model * vec4<f32>(mp, 1.0);
    out.clip = frame.view_proj * vec4<f32>(world.xyz, 1.0);
    out.uv = in.uv * material.uv_scale;
    out.fade = inst.params.y;
    return out;
}

@fragment
fn fs_mask(in: MaskOut) -> @location(0) vec4<f32> {
    if (faded_out(in.clip.xy, in.fade)) {
        discard;
    }
    let a = textureSample(t_diffuse, s_diffuse, in.uv).a * material.color.a;
    if (a <= max(material.alpha_cut, 0.5)) {
        discard;
    }
    return vec4<f32>(1.0);
}
"#;

/// The terrain: each pixel mixes the grounds of the four nearest cell centres (smoothstepped, as
/// `terrain_blend::texel_weights`), each sampled from the ground array at full resolution, and
/// lights the result with the light map (RENDER-01-05/06) and the contact map's darkening under
/// placed things (RENDER-01-02x): the sun plane `S` (times the shadow
/// map's visibility) and the sky plane `K` mixed with the sun and sky colours by the ratio `r`
/// (`r >= 0`: `sun·S·r + sky·K·(2-r)`; `r < 0`: `sun·S·(-r) + sky·K·(1+S·r)`), times the
/// brightness, clamped, and applied doubled (the brightness "1 = neutral" is half the range);
/// then the fog.
const TERRAIN_WGSL: &str = r#"
// The overlay's fade from the focus (0x007ABBC0: `0.75 * size` and `size - 4.2` of the
// 0x008A6C10 fade size, 44.8 units for the stock 14-cell detail radius).
const OVERLAY_FADE_START: f32 = 33.6;
const OVERLAY_FADE_END: f32 = 40.6;
// The ragged alpha strip of a `...D` map (the atlas's second quarter: opaque, a ragged edge,
// clear; over the shipped maps the edge's mean crossing is 13..24 of its 64 texels).
const STRIP_START: f32 = 0.25;
const STRIP_WIDTH: f32 = 0.25;
const STRIP_EDGE: f32 = 0.28;
// The light map's alpha, the shadow's share of a sunlit cell (0x00890860: the plane +0x200074).
const LIGHTMAP_SHADOW_SHARE: f32 = 0.65;
@group(1) @binding(0) var ground: texture_2d_array<f32>;
@group(1) @binding(1) var ground_sampler: sampler;
@group(1) @binding(2) var cell_layers: texture_2d<u32>;
@group(1) @binding(3) var cell_weights: texture_2d<f32>;
@group(1) @binding(4) var lightmap: texture_2d<f32>;
@group(1) @binding(5) var lightmap_sampler: sampler;
@group(1) @binding(6) var ground_second: texture_2d_array<f32>;
// The contact ground (RENDER-01-02x): the darkening under placed things, one byte per texel
// over the map, `CONTACT_TEXELS_PER_CELL` texels a cell. Sampled like the light map, by cell.
@group(1) @binding(7) var contact_map: texture_2d<f32>;
// The engine's ground overlay (MAP-01-T2, `terrain_overlay.rs`): per 2x2 block (centred on an
// odd grid vertex) the first layer record and the layer count; the records, two texels each.
@group(1) @binding(8) var overlay_index: texture_2d<u32>;
@group(1) @binding(9) var overlay_records: texture_2d<u32>;
// Where each ground layer is in the two arrays (`ground_array::table`, 16 a row): the base slice,
// the second stage's slice, and the first array level that is the layer's own in each (bit 7: the
// layer's rows run bottom first, so its `v` is turned round).
@group(1) @binding(10) var ground_table: texture_2d<u32>;
// The ground's generated normal bundle (ours, RENDER-01-83): BC5, one slice per second stage at
// the same slice indices (the layer table's `at[1]`/`at[3]` place it), capped at 256. The map is
// generated from the `...D` picture's luminance; its neutral texel is (128, 128), i.e. no tilt.
@group(1) @binding(11) var ground_normal: texture_2d_array<f32>;
// The floor of the macro normal's sun term in the detail ratio (ours, RENDER-01-83,
// `ground_normals::MACRO_FLOOR`): a grazing sun's small dot cannot drive the raw ratio to any
// value; the frame's cap (`frame.look.z`) bounds the swing.
const GROUND_DETAIL_FLOOR: f32 = 0.15;

// The ground's pictures are composited on the texture's own bytes in the Original and in the
// Modern light (RENDER-01-74): the engine samples, mixes the two stages and blends
// the overlay layers with no sRGB decode, and a blend in linear light reads 2..7 % brighter on
// the shipped ground maps. The calibrated light keeps the linear blend it always had.
fn ground_raw() -> bool {
    return frame.classic.z > 0.5 || frame.exposure.y > 1.0;
}

fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    let v = max(c, vec3<f32>(0.0));
    return select(
        1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055),
        v * 12.92,
        v <= vec3<f32>(0.0031308),
    );
}

fn srgb_decode(c: vec3<f32>) -> vec3<f32> {
    let v = max(c, vec3<f32>(0.0));
    return select(
        pow((v + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)),
        v / 12.92,
        v <= vec3<f32>(0.04045),
    );
}

// A ground sample as the compositing wants it (the arrays decode to linear on the way in).
fn ground_sample(s: vec4<f32>) -> vec4<f32> {
    if (ground_raw()) {
        return vec4<f32>(srgb_encode(s.rgb), s.a);
    }
    return s;
}

// The correction of the Modern ground (`light.ground_tone`, the roll-off by default;
// `lighting::ground_rolloff`): the encoded ground, scaled when `word` is positive, rolled off
// above the knee.
fn ground_toned(ground: vec3<f32>, word: f32) -> vec3<f32> {
    var v = srgb_encode(ground);
    if (word > 0.0) {
        v = v * word;
    }
    let room = 1.0 - GROUND_ROLLOFF_KNEE;
    let shoulder = vec3<f32>(GROUND_ROLLOFF_KNEE) + room * (vec3<f32>(1.0) - exp(-(v - vec3<f32>(GROUND_ROLLOFF_KNEE)) / room));
    return srgb_decode(select(shoulder, v, v <= vec3<f32>(GROUND_ROLLOFF_KNEE)));
}

const GROUND_ROLLOFF_KNEE: f32 = 0.7;

// One tap of a ground layer: `stage` 0 is the base array, 1 the second stage's. A layer smaller
// than its array keeps its footprint at its first own level: the ellipse's axes are lengthened to
// that level's texel (the 1.1 keeps the sampler's rounding off the level above).
fn ground_tap(stage: u32, tap: texture_2d_array<f32>, tap_sampler: sampler, at_uv: vec2<f32>, layer: i32, at_gx: vec2<f32>, at_gy: vec2<f32>) -> vec4<f32> {
    let at = textureLoad(ground_table, vec2<i32>(layer & 15, layer >> 4u), 0);
    let slice = i32(at[stage]);
    let first = at[stage + 2u] & 127u;
    let way = vec2<f32>(1.0, select(1.0, -1.0, at[stage + 2u] > 127u));
    let sample = ground_fetch(tap, tap_sampler, at_uv * way, slice, first, at_gx * way, at_gy * way);
    return ground_sample(sample);
}

// One gradient tap of a block-compressed ground array: the layer's first own level bounds the
// ellipse's axes (the sampler must not read a level the layer does not own).
fn ground_fetch(tap: texture_2d_array<f32>, tap_sampler: sampler, uv: vec2<f32>, slice: i32, first: u32, gx: vec2<f32>, gy: vec2<f32>) -> vec4<f32> {
    if (first == 0u) {
        return textureSampleGrad(tap, tap_sampler, uv, slice, gx, gy);
    }
    let least = 1.1 * f32(1u << first) / f32(textureDimensions(tap).x);
    let a = gx.x * gx.x + gy.x * gy.x;
    let b = gx.x * gx.y + gy.x * gy.y;
    let c = gx.y * gx.y + gy.y * gy.y;
    let mid = 0.5 * (a + c);
    let off = sqrt(max(0.25 * (a - c) * (a - c) + b * b, 0.0));
    var axis = vec2<f32>(1.0, 0.0);
    if (off > 0.0) {
        let turn = 0.5 * atan2(b, 0.5 * (a - c));
        axis = vec2<f32>(cos(turn), sin(turn));
    }
    let long = max(sqrt(mid + off), least);
    let short = max(sqrt(max(mid - off, 0.0)), least);
    return textureSampleGrad(tap, tap_sampler, uv, slice, axis * long, vec2<f32>(-axis.y, axis.x) * short);
}

// The generated normal map's tangent-space tilt (`xy`, red/green in -1..1) at a pixel of `layer`
// (ours, RENDER-01-83): the bundle's slices are the second stage's (`at[1]`), and its rows are
// turned with the same `way` the picture's `...D` stage uses (`at[3]`'s bit 7) - a mis-signed `v`
// would lean the relief the wrong way.
fn ground_normal_xy(layer: i32, at_uv: vec2<f32>, at_gx: vec2<f32>, at_gy: vec2<f32>) -> vec2<f32> {
    let at = textureLoad(ground_table, vec2<i32>(layer & 15, layer >> 4u), 0);
    let slice = i32(at[1]);
    let first = at[3] & 127u;
    let way = vec2<f32>(1.0, select(1.0, -1.0, at[3] > 127u));
    let sample = ground_fetch(ground_normal, ground_sampler, at_uv * way, slice, first, at_gx * way, at_gy * way);
    return sample.rg * vec2<f32>(2.0) - vec2<f32>(1.0);
}

// The overlay fan's ring around a block's centre, in the engine's order (0x008A52A0).
const OVERLAY_RING = array<vec2<f32>, 8>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 0.0),
    vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0), vec2<f32>(-1.0, 1.0), vec2<f32>(-1.0, 0.0),
);
// The edge pass's strip uv per strip state (vertex constants c16..c29, 0x00942AB0).
const STRIP_UV = array<vec2<f32>, 16>(
    vec2<f32>(0.25, 0.5), vec2<f32>(0.25, 0.0), vec2<f32>(0.375, 0.0), vec2<f32>(0.25, 1.0),
    vec2<f32>(0.375, 1.0), vec2<f32>(0.75, 0.5), vec2<f32>(0.75, 0.0), vec2<f32>(0.875, 0.0),
    vec2<f32>(0.75, 1.0), vec2<f32>(0.875, 1.0), vec2<f32>(0.0625, 0.0), vec2<f32>(0.0625, 1.0),
    vec2<f32>(0.5625, 0.0), vec2<f32>(0.5625, 1.0), vec2<f32>(1.0, 1.0), vec2<f32>(1.0, 1.0),
);

// What one ground sample needs: the planar uv and its gradients, the detail mix, the steep-face
// projection's shares.
struct GroundFrame {
    tuv: vec2<f32>,
    gx: vec2<f32>,
    gy: vec2<f32>,
    world: vec3<f32>,
    detail_share: f32,
    bias: f32,
    reps: f32,
    w_top: f32,
    side_wx: f32,
    side_wz: f32,
    world_period: f32,
    triplanar: bool,
    // The side projections' uv gradients, taken in uniform control flow.
    gxx: vec2<f32>,
    gyx: vec2<f32>,
    gxz: vec2<f32>,
    gyz: vec2<f32>,
};

// One ground's colour at the pixel: a base ground mixes its base map and its `...D` map by the
// detail share; a `...D`-variant layer (`d_layer`) draws its `...D` picture alone. Every picture
// is planar at `cell / repeat` (round 48, MAP-01-T2); steep faces add the side projections.
fn ground_picture(layer: i32, d_layer: bool, f: GroundFrame) -> vec3<f32> {
    // A fetch whose share is exactly 0 or 1 is not made (`mix` is exact at both ends): a
    // `...D` layer reads its second stage alone, and the detail share is 1 or 0 at the ends
    // (PERF-01-GPU-61).
    let det_only = d_layer || f.detail_share >= 1.0;
    let base_only = !d_layer && f.detail_share <= 0.0;
    var top: vec3<f32>;
    if (det_only) {
        top = ground_tap(1u, ground_second, ground_sampler, f.tuv, layer, f.gx * f.bias, f.gy * f.bias).rgb;
    } else if (base_only) {
        top = ground_tap(0u, ground, ground_sampler, f.tuv * f.reps, layer, f.gx * f.reps * f.bias, f.gy * f.reps * f.bias).rgb;
    } else {
        let top_base = ground_tap(0u, ground, ground_sampler, f.tuv * f.reps, layer, f.gx * f.reps * f.bias, f.gy * f.reps * f.bias).rgb;
        let top_det = ground_tap(1u, ground_second, ground_sampler, f.tuv, layer, f.gx * f.bias, f.gy * f.bias).rgb;
        top = mix(top_base, top_det, f.detail_share);
    }
    var here = f.w_top * top;
    if (f.triplanar) {
        let uv_x = vec2<f32>(f.world.z, f.world.y) / f.world_period;
        let uv_z = vec2<f32>(f.world.x, f.world.y) / f.world_period;
        let gxx = f.gxx;
        let gyx = f.gyx;
        let gxz = f.gxz;
        let gyz = f.gyz;
        if (f.side_wx > 0.0) {
            var s: vec3<f32>;
            if (det_only) {
                s = ground_tap(1u, ground_second, ground_sampler, uv_x, layer, gxx, gyx).rgb;
            } else if (base_only) {
                s = ground_tap(0u, ground, ground_sampler, uv_x * f.reps, layer, gxx * f.reps, gyx * f.reps).rgb;
            } else {
                let b = ground_tap(0u, ground, ground_sampler, uv_x * f.reps, layer, gxx * f.reps, gyx * f.reps).rgb;
                let d = ground_tap(1u, ground_second, ground_sampler, uv_x, layer, gxx, gyx).rgb;
                s = mix(b, d, f.detail_share);
            }
            here = here + f.side_wx * s;
        }
        if (f.side_wz > 0.0) {
            var s: vec3<f32>;
            if (det_only) {
                s = ground_tap(1u, ground_second, ground_sampler, uv_z, layer, gxz, gyz).rgb;
            } else if (base_only) {
                s = ground_tap(0u, ground, ground_sampler, uv_z * f.reps, layer, gxz * f.reps, gyz * f.reps).rgb;
            } else {
                let b = ground_tap(0u, ground, ground_sampler, uv_z * f.reps, layer, gxz * f.reps, gyz * f.reps).rgb;
                let d = ground_tap(1u, ground_second, ground_sampler, uv_z, layer, gxz, gyz).rgb;
                s = mix(b, d, f.detail_share);
            }
            here = here + f.side_wz * s;
        }
    }
    return here;
}

// The pixel's shading normal with the generated `...D` map bent onto it (ours, RENDER-01-83): one
// tangent frame per projection, blended by the same weights the picture takes on a steep face
// (top: u +x, v +z; the x face: u +z, v +y; the z face: u +x, v +y), then mixed from the pixel's
// own smooth normal by `strength` (0..1, the level's). `ground_normals::bend` is the Rust twin.
fn ground_bend(n: vec3<f32>, t: vec3<f32>, b: vec3<f32>, xy: vec2<f32>) -> vec3<f32> {
    let z = sqrt(max(1.0 - dot(xy, xy), 0.0));
    return safe_normalize(t * xy.x + b * xy.y + n * z, n);
}

fn ground_detail_normal(layer: i32, f: GroundFrame, n: vec3<f32>, strength: f32) -> vec3<f32> {
    var mapped = vec3<f32>(0.0);
    if (f.w_top > 0.0) {
        let xy = ground_normal_xy(layer, f.tuv, f.gx * f.bias, f.gy * f.bias);
        mapped = mapped + f.w_top * ground_bend(n, vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), xy);
    }
    if (f.triplanar && f.side_wx > 0.0) {
        let xy = ground_normal_xy(layer, vec2<f32>(f.world.z, f.world.y) / f.world_period, f.gxx, f.gyx);
        mapped = mapped + f.side_wx * ground_bend(n, vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(0.0, 1.0, 0.0), xy);
    }
    if (f.triplanar && f.side_wz > 0.0) {
        let xy = ground_normal_xy(layer, vec2<f32>(f.world.x, f.world.y) / f.world_period, f.gxz, f.gyz);
        mapped = mapped + f.side_wz * ground_bend(n, vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), xy);
    }
    return safe_normalize(mix(n, mapped, clamp(strength, 0.0, 1.0)), n);
}

fn overlay_alpha(t0: vec4<u32>, v: u32) -> f32 {    let word = select(select(t0.w, t0.z, v < 8u), t0.y, v < 4u);
    return f32((word >> (8u * (v % 4u))) & 0xFFu) / 255.0;
}

fn overlay_state(t1: vec4<u32>, v: u32) -> u32 {
    let word = select(t1.y, t1.x, v < 8u);
    return (word >> (4u * (v % 8u))) & 0xFu;
}

// The engine's ground overlay at a pixel (MAP-01-T2; 0x008A6490, 0x008A6240, the passes
// 0x009415D0 / 0x009414D0): the pixel's 2x2 block and its fan triangle (centre, ring a, ring b),
// the barycentric weights of the three vertices, and every slot layer of the block composited
// in order - `SRCALPHA / INVSRCALPHA`, the first layer opaque. A base slot's alpha is its
// interpolated vertex blend value; an edge slot's is the alpha of its own `...D` texture at the
// interpolated strip uv, its colour the planar `...D` picture mixed toward the block's flat
// colour by `block_share` (the texture factor's `1 - mix`). `a` is 0 where the block has no
// overlay (the caller keeps its cell blend).
fn overlay_ground(cell: vec2<f32>, cgx: vec2<f32>, cgy: vec2<f32>, f: GroundFrame, block_share: f32) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(overlay_index));
    let b = vec2<i32>(floor(cell * 0.5));
    if (any(b < vec2<i32>(0)) || any(b >= dims)) {
        return vec4<f32>(0.0);
    }
    let entry = textureLoad(overlay_index, b, 0).r;
    let count = entry >> 24u;
    if (count == 0u) {
        return vec4<f32>(0.0);
    }
    let first = entry & 0xFFFFFFu;
    let d = cell - (vec2<f32>(b) * 2.0 + vec2<f32>(1.0));
    // The fan's eight triangles are the octants around the centre: ring vertex t at angle
    // -135 + 45 t degrees.
    let angle = atan2(d.y, d.x);
    let t = u32(i32(floor((angle + 2.35619449) / 0.785398163) + 8.0) % 8);
    let tb = (t + 1u) % 8u;
    let ra = OVERLAY_RING[t];
    let rb = OVERLAY_RING[tb];
    let det = ra.x * rb.y - rb.x * ra.y;
    let wa = (d.x * rb.y - rb.x * d.y) / det;
    let wb = (ra.x * d.y - d.x * ra.y) / det;
    let wc = 1.0 - wa - wb;
    let dwa_x = (cgx.x * rb.y - rb.x * cgx.y) / det;
    let dwb_x = (ra.x * cgx.y - cgx.x * ra.y) / det;
    let dwa_y = (cgy.x * rb.y - rb.x * cgy.y) / det;
    let dwb_y = (ra.x * cgy.y - cgy.x * ra.y) / det;
    let va = t + 1u;
    let vb = tb + 1u;
    let rec_w = textureDimensions(overlay_records).x;
    var acc = vec3<f32>(0.0);
    for (var k = 0u; k < count; k = k + 1u) {
        let at = (first + k) * 2u;
        let t0 = textureLoad(overlay_records, vec2<u32>(at % rec_w, at / rec_w), 0);
        let t1 = textureLoad(overlay_records, vec2<u32>((at + 1u) % rec_w, (at + 1u) / rec_w), 0);
        let layer = i32(t0.x & 0xFFFFu);
        let edge = ((t0.x >> 16u) & 1u) == 1u;
        var alpha: f32;
        if (edge) {
            let uc = STRIP_UV[overlay_state(t1, 0u)];
            let ua = STRIP_UV[overlay_state(t1, va)];
            let ub = STRIP_UV[overlay_state(t1, vb)];
            let suv = uc * wc + ua * wa + ub * wb;
            let sgx = (ua - uc) * dwa_x + (ub - uc) * dwb_x;
            let sgy = (ua - uc) * dwa_y + (ub - uc) * dwb_y;
            alpha = ground_tap(1u, ground_second, ground_sampler, suv, layer, sgx * f.bias, sgy * f.bias).a;
        } else {
            alpha = overlay_alpha(t0, 0u) * wc + overlay_alpha(t0, va) * wa + overlay_alpha(t0, vb) * wb;
        }
        if (k == 0u) {
            alpha = 1.0;
        }
        // The picture is read only where the record shows (alpha above 0).
        if (alpha > 0.0) {
            var colour: vec3<f32>;
            if (edge) {
                // The block colour is an sRGB byte triple like the texels: it joins them as
                // bytes, or decoded where the blend is linear (`ground_raw`).
                let flat_srgb = vec3<f32>(
                    f32((t1.z >> 16u) & 0xFFu),
                    f32((t1.z >> 8u) & 0xFFu),
                    f32(t1.z & 0xFFu),
                ) / 255.0;
                let flat_colour = select(
                    pow((flat_srgb + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)),
                    flat_srgb / 12.92,
                    flat_srgb <= vec3<f32>(0.04045),
                );
                colour = mix(ground_picture(layer, true, f), select(flat_colour, flat_srgb, ground_raw()), block_share);
            } else {
                colour = ground_picture(layer, false, f);
            }
            acc = mix(acc, colour, clamp(alpha, 0.0, 1.0));
        }
    }
    return vec4<f32>(acc, 1.0);
}

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) cell: vec2<f32>,
    @location(1) light_pos: vec4<f32>,
    @location(2) world: vec3<f32>,
    @location(3) normal: vec3<f32>,
};

@vertex
fn vs_terrain(in: VsIn, inst: Instance) -> VsOut {
    let world = model_of(inst) * vec4<f32>(in.position, 1.0);
    var out: VsOut;
    // The mirror pass's shore skirt (round 48, "the shore in the mirror"): the mirror camera
    // stands under the water plane, and the bank's lowest strip above it is seen so grazing
    // that the near-plane-clipped triangles rasterize to sub-pixel slivers — between them the
    // mirrored sky leaked through as a bright band along every far shore. Raised clip-side by
    // a few centimetres the strip is covered by whole triangles; the fragment rule below
    // (`below_reflection_plane`, on the real position) keeps the picture itself unchanged
    // beyond the shift.
    var clip_y = world.y;
    if (frame.reflection.y > 0.5) {
        clip_y = clip_y + MIRROR_SHORE_SKIRT;
    }
    out.clip = frame.view_proj * vec4<f32>(world.x, clip_y, world.z, world.w);
    out.cell = in.uv;
    out.light_pos = frame.light_vp * world;
    out.world = world.xyz;
    // The ground's own smooth normal (the height field's central differences, `terrain.rs`): the
    // snow cover reads it, not the rasteriser's flat per-triangle derivative (RENDER-05-B8).
    out.normal = (model_of(inst) * vec4<f32>(in.normal, 0.0)).xyz;
    return out;
}

@fragment
fn fs_terrain(in: VsOut) -> @location(0) vec4<f32> {
    if (below_reflection_plane(in.world)) {
        discard;
    }
    let side = frame.terrain.x;
    let tuv = in.cell / frame.terrain.y;
    let gx = dpdx(tuv);
    let gy = dpdy(tuv);
    let g = in.cell - vec2<f32>(0.5);
    let base = floor(g);
    let f = g - base;
    let s = f * f * (vec2<f32>(3.0) - 2.0 * f);
    let last = i32(side) - 1;
    // The ground's detail share (RENDER-01-08, RENDER-02-11, C2/C3): the engine draws the
    // ground twice - the base mesh with each tile's baked texture (`0.65 D + 0.35 base`,
    // 0x008A13C0) and, near the focus, the detail overlay whose two stages are mixed by the
    // camera's distance (`Terrain:SetDetailTextureMix`, defaults 0x007AAEC0: 0.9 at 10 m, 0.75
    // at 50 m; the frame's `cam_right.w`), faded back to the bake between 33.6 and 40.6 units
    // from the focus (0x007ABBC0 from 0x008A6C10's `(14 + 2) * 2 * 1.4`).
    let focus = frame.eye.xyz + frame.cam_forward.xyz * frame.cam_forward.w;
    let from_focus = distance(in.world.xz, focus.xz);
    // `frame.fog_b.y` is the settings' fade scale (graphics tweaks, r70): 1 at the default.
    let overlay = 1.0 - smoothstep(OVERLAY_FADE_START * frame.fog_b.y, OVERLAY_FADE_END * frame.fog_b.y, from_focus);
    let detail_share = mix(1.0 - frame.terrain2.y, frame.cam_right.w, overlay);
    // The Modern ground's mip bias (RENDER-07 item 11): the engine's -0.8, which the stock
    // game drops; the frame scales the gradients by 2^-0.8 (1 in the Original light).
    let bias_killed = TERRAIN_NO_BIAS;
    let bias = select(frame.cam_up.w, 1.0, bias_killed) * select(1.0, 1.0e-4, TERRAIN_MIP0);
    let reps = frame.terrain2.x;
    // The steep-face mapping (round 46, behind the setting): the planar world-x/z projection
    // stretches a ground texture by 1/cos(slope) along a face's fall line - the owner's
    // "distorted" cliffs. When the switch is on, faces the normal's y puts below the slope band
    // blend in the two side projections (along y/z and y/x), weighted by the normal, so the
    // texture keeps its density down a cliff. Flat ground (normal y at or above the band's top)
    // skips the side samples and multiplies by exactly 1, so its pixels are unchanged.
    let ground_n = safe_normalize(in.normal, vec3<f32>(0.0, 1.0, 0.0));
    // With the switch off there are no side projections to make up the rest of the weight, so
    // the top projection keeps all of it: weighting it by the slope alone faded every steep face
    // towards black (ground17, the owner's black holes on the mountains).
    let w_top = select(1.0, smoothstep(frame.ground.y, frame.ground.z, ground_n.y), frame.ground.x > 0.5);
    let side_share = 1.0 - w_top;
    let triplanar = frame.ground.x > 0.5 && side_share > 0.0;
    var side_wx = 0.0;
    var side_wz = 0.0;
    if (triplanar) {
        let hx = ground_n.x * ground_n.x;
        let hz = ground_n.z * ground_n.z;
        let hsum = hx + hz;
        side_wx = select(side_share * (hx / max(hsum, 1.0e-5)), 0.0, hsum < 1.0e-5);
        side_wz = side_share - side_wx;
    }
    // One repeat of the ground textures in world units (cell_size * repeat_cells), for the
    // side projections' uvs: the height's v runs at the same world density as the planar u/v.
    let world_period = 1.4 * frame.terrain.y;
    let uv_x = vec2<f32>(in.world.z, in.world.y) / world_period;
    let uv_z = vec2<f32>(in.world.x, in.world.y) / world_period;
    let gf = GroundFrame(tuv, gx, gy, in.world, detail_share, bias, reps, w_top, side_wx, side_wz, world_period, triplanar, dpdx(uv_x) * bias, dpdy(uv_x) * bias, dpdx(uv_z) * bias, dpdy(uv_z) * bias);
    // The ground's generated detail normal (ours, RENDER-01-83): the pixel's dominant ground's
    // `...D` map bent onto its own smooth normal. The setting off (`frame.fog_b.w == 0`) reads no
    // map and keeps `(0, 1, 0)` for the Modern effect lights, so the shipped frame is unchanged.
    let detail_on = frame.fog_b.w > 0.0;
    let n_macro = ground_n;
    var detail_n = vec3<f32>(0.0, 1.0, 0.0);
    if (detail_on) {
        let here = clamp(vec2<i32>(floor(in.cell)), vec2<i32>(0), vec2<i32>(last));
        let nl = textureLoad(cell_layers, here, 0);
        detail_n = ground_detail_normal(i32(nl[0]), gf, n_macro, frame.fog_b.w);
    }
    // The engine's overlay fans (MAP-01-T2): where the map's overlay covers the pixel's block,
    // the ground is the block's slot layers composited as the engine's two overlay passes
    // draw them - the ragged borders come from the edge slots' strip masks. The edge pass's
    // texture factor mixes the block's flat colour in by `1 - mix` (0x009414D0), only where
    // the overlay is drawn (it fades back to the bake).
    let cgx = dpdx(in.cell);
    let cgy = dpdy(in.cell);
    let block_share = select((1.0 - frame.cam_right.w) * overlay, 0.0, TERRAIN_NO_STRIP);
    var fan = vec4<f32>(0.0);
    if (!TERRAIN_NO_FAN) {
        fan = overlay_ground(in.cell, cgx, cgy, gf, block_share);
    }
    var colour = fan.rgb;
    if (fan.a < 0.5) {

    // The distinct grounds of the four corners and their summed weights.
    var layers: array<u32, 12>;
    var weights: array<f32, 12>;
    var count = 0u;
    // The under ground an edge cell carries in the fourth channel (round 47 round 2): the tile
    // table's byte 7 names the base ground the cell's `...D` overlay is cut against, and the
    // weights' fourth byte flags it.
    var under_layer = 0u;
    var under_w = 0.0;
    for (var corner = 0; corner < 4; corner = corner + 1) {
        let ox = corner & 1;
        let oy = corner >> 1u;
        let wx = select(1.0 - s.x, s.x, ox == 1);
        let wy = select(1.0 - s.y, s.y, oy == 1);
        let cw = wx * wy;
        if (cw <= 0.0) {
            continue;
        }
        let c = clamp(vec2<i32>(base) + vec2<i32>(ox, oy), vec2<i32>(0), vec2<i32>(last));
        let l = textureLoad(cell_layers, c, 0);
        let w = textureLoad(cell_weights, c, 0);
        if (w[3] > 0.0) {
            under_layer = l[3];
            under_w = max(under_w, cw);
        }
        for (var k = 0; k < 3; k = k + 1) {
            let wk = w[k] * cw;
            if (wk <= 0.0) {
                continue;
            }
            var found = false;
            for (var j = 0u; j < count; j = j + 1u) {
                if (layers[j] == l[k]) {
                    weights[j] = weights[j] + wk;
                    found = true;
                    break;
                }
            }
            if (!found) {
                layers[count] = l[k];
                weights[count] = wk;
                count = count + 1u;
            }
        }
    }

    // The two strongest grounds meet at a ragged edge, not a cross-fade (C3, B7): the engine's
    // overlay layer is opaque where the tile holds its ground and cut by the alpha strip of its
    // `...D` map across the transition (the vertex writer 0x008A6240 hands each overlay vertex
    // the tile's weight and a strip pick; RENDER-02-11). The upper ground of the pair (ours: the
    // higher layer) is laid over the lower with its own ragged strip, sampled across the
    // border by the pair's share; inside one mixed tile (the four corners agree) the tile's own
    // lerp stays.
    var first = 0u;
    var second_i = 0u;
    var best = -1.0;
    var next = -1.0;
    for (var j = 0u; j < count; j = j + 1u) {
        if (weights[j] > best) {
            next = best;
            second_i = first;
            best = weights[j];
            first = j;
        } else if (weights[j] > next) {
            next = weights[j];
            second_i = j;
        }
    }
    if (count > 1u && next > 0.0) {
        var over = first;
        var under = second_i;
        if (layers[second_i] > layers[first]) {
            over = second_i;
            under = first;
        }
        let pair = weights[over] + weights[under];
        let t = weights[over] / max(pair, 1e-4);
        // How much the over ground's share changes between the four corners: 1 across a
        // border, 0 inside a tile whose own mix holds it.
        var lo = 1.0;
        var hi = 0.0;
        for (var corner = 0; corner < 4; corner = corner + 1) {
            let c = clamp(vec2<i32>(base) + vec2<i32>(corner & 1, corner >> 1u), vec2<i32>(0), vec2<i32>(last));
            let l = textureLoad(cell_layers, c, 0);
            let w = textureLoad(cell_weights, c, 0);
            var share = 0.0;
            for (var k = 0; k < 3; k = k + 1) {
                if (l[k] == layers[over]) {
                    share = share + w[k];
                }
            }
            lo = min(lo, share);
            hi = max(hi, share);
        }
        let border = select(clamp((hi - lo) * 2.0, 0.0, 1.0), 0.0, TERRAIN_NO_STRIP);
        // Across the strip: opaque at the over ground's own side (u 0), its ragged edge at the
        // pair's middle (u = STRIP_EDGE, the shipped strips' mean crossing), clear at the far
        // side (u 1).
        let u = select(STRIP_EDGE + (1.0 - STRIP_EDGE) * (1.0 - 2.0 * t), STRIP_EDGE * (2.0 - 2.0 * t), t >= 0.5);
        let along = (in.cell.x + in.cell.y) / frame.terrain.y;
        let suv = vec2<f32>(STRIP_START + STRIP_WIDTH * clamp(u, 0.0, 1.0), along);
        let cells_x = length(gx) * frame.terrain.y;
        let cells_y = length(gy) * frame.terrain.y;
        let sgx = vec2<f32>(STRIP_WIDTH * cells_x, gx.x + gx.y);
        let sgy = vec2<f32>(STRIP_WIDTH * cells_y, gy.x + gy.y);
        let strip = ground_tap(1u, ground_second, ground_sampler, suv, i32(layers[over]), sgx, sgy).a;
        // A ground whose `...D` map carries no strip (alpha 1 at the strip's clear end) keeps
        // the cross-fade.
        let clear_end = ground_tap(1u, ground_second, ground_sampler, vec2<f32>(STRIP_START + STRIP_WIDTH * 0.95, along), i32(layers[over]), sgx, sgy).a;
        let has_strip = 1.0 - smoothstep(0.3, 0.6, clear_end);
        // Inside a tile (border 0) the pair keeps the tile's own lerp `t`; across a border the
        // over ground's strip cuts it. (Round 46 replaced this with `mix(t, border * has_strip
        // * t, t)`, which hands the over ground `t - t^2` inside a tile: hard cell-sized blocks
        // of the minor ground - tests/terrain_ragged.rs.)
        let ragged = mix(t, strip, border * has_strip);
        weights[over] = pair * ragged;
        weights[under] = pair * (1.0 - ragged);
    }
    // The strip's sampling frame, shared with the edge cells' own cut below.
    let along = (in.cell.x + in.cell.y) / frame.terrain.y;
    let cells_x = length(gx) * frame.terrain.y;
    let cells_y = length(gy) * frame.terrain.y;
    let sgx = vec2<f32>(STRIP_WIDTH * cells_x, gx.x + gx.y);
    let sgy = vec2<f32>(STRIP_WIDTH * cells_y, gy.x + gy.y);
    // An edge cell's own cut (round 47 round 2, MAP-01-T2): the tile table's byte 7 names the
    // base ground an edge tile's `...D` overlay is cut against; where the edge ground meets
    // another, the under ground shows through the `...D` strip's ragged shape. (The writer
    // 0x008A6240's per-vertex quarter pick, `((x & ~1) + y) & 6 >> 1` in the colour word's
    // green bits, is decoded but how the engine's stages turn it into a strip offset is not;
    // sweeping the atlas's quarters by it within a cell drew hard lines at every quarter
    // boundary, so the cut reads the pair rule's own strip quarter, MAP-01-T2 round 48.)
    var d_idx = 0u;
    var d_share = 0.0;
    if (under_w > 0.0 && count < 11u) {
        var d_best = -1.0;
        var d_total = 0.0;
        for (var j = 0u; j < count; j = j + 1u) {
            d_total = d_total + weights[j];
            if (weights[j] > d_best && layers[j] >= u32(frame.ground.w)) {
                d_best = weights[j];
                d_idx = j;
            }
        }
        // Where the cut runs (round 48, vis-decal-r48): the engine's overlay is a fan around a
        // grid vertex whose layout the four quadrants' "same ground or not" bits pick
        // (0x008A6490 / 0x008A60A0) and whose alpha is the pair value interpolated per vertex
        // across the fan (0x008A6240) - so the cut follows the edge ground's share across the
        // boundary, and four quadrants of one ground draw it whole. Ours: the edge ground's
        // share change over the four corners (the pair rule's `border`) gates the cut, and the
        // share itself places the strip's u. The cell-centre-to-rim distance used before cut
        // every edge cell to a square, even inside a path of edge tiles: a grid of frames
        // showing the under ground, and the strip column's colour smeared into streaks.
        var d_lo = 1.0;
        var d_hi = 0.0;
        for (var corner = 0; corner < 4; corner = corner + 1) {
            let c = clamp(vec2<i32>(base) + vec2<i32>(corner & 1, corner >> 1u), vec2<i32>(0), vec2<i32>(last));
            let l = textureLoad(cell_layers, c, 0);
            let w = textureLoad(cell_weights, c, 0);
            var share = 0.0;
            for (var k = 0; k < 3; k = k + 1) {
                if (l[k] == layers[d_idx]) {
                    share = share + w[k];
                }
            }
            d_lo = min(d_lo, share);
            d_hi = max(d_hi, share);
        }
        d_share = clamp((d_hi - d_lo) * 2.0, 0.0, 1.0);
        // The share's place across the strip, as the pair rule places it (`along` for v); the
        // `...D` picture keeps its own uv for colour - its RGB is the ground's whole picture,
        // the strip lives in the alpha alone (MAP-01-T2), and colour read at the strip's uv
        // smeared one atlas column into diagonal streaks.
        let t_d = d_best / max(d_total, 1e-4);
        let u_d = select(STRIP_EDGE + (1.0 - STRIP_EDGE) * (1.0 - 2.0 * t_d), STRIP_EDGE * (2.0 - 2.0 * t_d), t_d >= 0.5);
        let duv = vec2<f32>(STRIP_START + STRIP_WIDTH * clamp(u_d, 0.0, 1.0), along);
        if (d_best > 0.0 && d_share > 0.0) {
            let strip_a = ground_tap(1u, ground_second, ground_sampler, duv, i32(layers[d_idx]), sgx, sgy).a;
            let cut = mix(1.0, strip_a, d_share);
            weights[d_idx] = weights[d_idx] * cut;
            layers[count] = under_layer;
            weights[count] = under_w * (1.0 - cut);
            count = count + 1u;
        }
    }

    colour = vec3<f32>(0.0);
    var total = 0.0;
    for (var j = 0u; j < count; j = j + 1u) {
        if (weights[j] <= 0.0) {
            continue;
        }
        let layer = i32(layers[j]);
        // A `...D`-variant layer (round 47, MAP-01-T2: the edge tiles' own picture) draws the
        // second stage alone - one picture at one repeat.
        colour = colour + weights[j] * ground_picture(layer, layer >= i32(frame.ground.w), gf);
        total = total + weights[j];
    }
    colour = colour / max(total, 1e-4);
    }

    // The composite as the passes left it; `colour` is linear from here on.
    let albedo_bytes = colour;
    if (ground_raw()) {
        colour = srgb_decode(colour);
    }

    var factor = vec3<f32>(1.0);
    // The original light's multiply on the bytes (`2 * light`); negative where there is none.
    var byte_light = vec3<f32>(-1.0);
    // The effect lights on the ground (RENDER-01-18): the engine adds its effect light map to
    // the light before the doubling (the terrain shader 0x7F3830: `light * (1 - shade) +
    // effect`, then `x2` with the ground), so a spell's pool on the ground is doubled like the
    // sun's light. The Modern light keeps its own additive pool.
    let effect = effect_light_on(in.world, detail_n, true);
    var point = lit_decode(effect);
    if (frame.terrain.z > 0.5) {
        let lm = textureSampleLevel(lightmap, lightmap_sampler, in.cell / side, 0.0).rg;
        // Our cloud shade (C5, ours: the original's terrain has none) dims the sun plane.
        var sun = lm.r * select(cloud_visibility(in.world), 1.0, frame.classic.z > 0.5);
        if (detail_on) {
            // RENDER-01-83: the bake's sun times the generated map's own slope ratio - the detail
            // normal's n.L over the pixel's smooth normal's, floored and capped. A flat map is
            // exactly 1 (the difference below is 0); the macro shading, the horizon shadow and
            // the sky plane are untouched. One sun direction for the bake and the ratio: the
            // engine's light map knows only an azimuth along map x (`SceneLight::at_tables_mode`'s
            // sun_dir), which is `frame.sun_dir`. `1 + (f' - f)/max(f, floor)` rather than
            // `f'/max(f, floor)`: the two agree wherever f is above the floor, and this one stays
            // exactly 1 for a flat map at a sun below it (`ground_normals::ratio`).
            let l = normalize(frame.sun_dir.xyz);
            let macro_dot = dot(n_macro, l);
            let ratio = clamp(1.0 + (dot(detail_n, l) - macro_dot) / max(macro_dot, GROUND_DETAIL_FLOOR), 1.0 - frame.look.z, 1.0 + frame.look.z);
            sun = sun * ratio;
        }
        let sky = lm.g;
        let r = frame.map_sun.w;
        var light: vec3<f32>;
        if (r >= 0.0) {
            light = frame.map_sun.rgb * sun * r + frame.map_sky.rgb * sky * (2.0 - r);
        } else {
            light = frame.map_sun.rgb * sun * (-r) + frame.map_sky.rgb * sky * (1.0 + sun * r);
        }
        // The cast shadow on the ground (H2, the terrain shaders 0x7F3830/0x7F45A8): the shadow
        // map's cover times the ShadowFactor (1 by day, 0.4 under the moon, 0x0088A390) times
        // the light map's alpha, which is `0.65 S` (the sun plane, 0x00890860's fourth byte),
        // takes that share of the *whole* light: a lit cell loses at most 65 %, a cell the hill
        // already shades loses little. The frame carries the factor (`reflection.z`).
        let shade = clamp(ground_shadow_cover(in.light_pos) * frame.reflection.z * SHADOW_GAIN, 0.0, 1.0) * LIGHTMAP_SHADOW_SHARE * lm.r;
        let lit = clamp(light * frame.map_sky.w, vec3<f32>(0.0), vec3<f32>(1.0)) * (1.0 - shade);
        // The doubling stage (C2): the engine doubles *ground times light* and saturates only
        // the result (`mul_x2 r0.xyz, r0, t0`), so a sunlit cell reaches twice its texture; the
        // light itself is an 8-bit texel, 0..1. The cap is 2 in the Original light (the stage's
        // own range) and the Modern light's headroom there (the Modern light is the one whose
        // object cap `exposure.y` exceeds the engine's saturate).
        if (frame.exposure.y > 1.0) {
            factor = pow(min(lit * 2.0, vec3<f32>(frame.exposure.x)), vec3<f32>(frame.ambient.w));
        } else {
            let doubled = min((lit + effect) * 2.0, vec3<f32>(frame.exposure.x));
            factor = pow(doubled, vec3<f32>(frame.ambient.w));
            if (frame.classic.z > 0.5) {
                byte_light = doubled;
            }
            point = vec3<f32>(0.0);
        }
    }
    let dist = distance(in.world, frame.eye.xyz);
    var ground = colour * factor + colour * point;
    // The Original light (RENDER-01-74): the light pass is blended `DESTCOLOR,
    // SRCCOLOR` over the ground's bytes and saturates the pixel, so the product is taken on
    // the bytes (`lighting::original_ground_pixel`).
    if (byte_light.x >= 0.0) {
        ground = srgb_decode(min(albedo_bytes * byte_light, vec3<f32>(1.0)));
    }
    // The ground's weather (RENDER-09-02): the surface maps' wetness darkens it and the water
    // film shines; standing water on the level ground mirrors the sky. Without the maps the
    // director's scalar wetness darkens it as before (RENDER-03-18).
    let here = surface_weather(in.world);
    if (frame.wind_gust.w > 0.5) {
        // Round 48 (RENDER-09-11): the soaked ground darkens and saturates in patches, takes a
        // gloss, and puddles stand where the map's hollows hold the standing water - an
        // irregular rim from the depth pattern, a level surface that mirrors the sky and
        // ripples under the rain, and they shrink as the water evaporates.
        let n_wet = normalize(in.normal);
        let level = smoothstep(0.90, 0.985, n_wet.y);
        let wet = wet_patch(in.world, here.x);
        if (wet > 0.003) {
            let sun_seen = cloud_visibility(in.world);
            // polish12 render12: damp soil is darker and a touch richer, not black (round 48's
            // 0.56 with 1.18 saturation under a sharp film gloss read as oil).
            let grey = dot(ground, vec3<f32>(0.30, 0.59, 0.11));
            let soaked = max(mix(vec3<f32>(grey), ground, 1.08), vec3<f32>(0.0)) * 0.70;
            ground = mix(ground, soaked, wet);
            ground = ground + damp_sheen(n_wet, in.world, sun_seen, wet * (0.4 + 0.6 * level)) * 0.6;
            // The water a cell holds over the hollow's share: the level meadow (capacity ~0.35)
            // keeps a few small puddles in its deepest spots, a real hollow fills wide. The
            // standing water never outlasts the damp ground under it (polish12 render12: a
            // puddle drawn on dried ground was the wet look that did not go away).
            let capacity = surface_capacity(in.world);
            let fill = here.z * capacity * sqrt(capacity) * level * smoothstep(0.25, 0.6, here.x);
            // The deepest spot of the pattern is 1, so no water stands below this fill: skip
            // the pattern, the ripples and the mirror on most of the map.
            var depth = -1.0;
            if (fill > 0.004) {
                depth = fill * 1.2 - (1.0 - puddle_shape(in.world.xz));
            }
            let puddle = smoothstep(0.0, 0.06, depth);
            if (puddle > 0.002) {
                // The rings are a few pixels across beyond ~60 units: none there, one layer
                // beyond 25 (the cost's budget, RENDER-09-11).
                var rip = vec2<f32>(0.0);
                let near_rain = frame.weather.x * (1.0 - smoothstep(35.0, 60.0, dist));
                if (near_rain > 0.01) {
                    rip = rain_ripples(in.world.xz, frame.eye.w, frame.weather.x, select(1u, 2u, dist < 25.0))
                        * (1.0 - smoothstep(35.0, 60.0, dist));
                }
                let np = normalize(vec3<f32>(-rip.x, 1.0, -rip.y));
                let v = normalize(in.world - frame.eye.xyz);
                let r = reflect(v, np);
                let cos_v = clamp(dot(-v, np), 0.0, 1.0);
                // Water's Fresnel, lifted so a puddle still reads from the high RTS camera.
                let fres = max(0.02 + 0.98 * pow(1.0 - cos_v, 5.0), 0.14);
                let sky = sky_reflection(r, 0.0) * 0.8;
                let glint = pow(max(dot(r, normalize(frame.sun_dir.xyz)), 0.0), 600.0) * sun_seen
                    * decode(frame.directed.rgb) * 2.0;
                // The bed shows dark through the water; the rings' crests catch the sky's light
                // (an overcast sky is too even for the reflection alone to show them).
                // polish12 render12: a muddy bed, not black (a near-black bed under the sky's
                // sheen was an oil slick).
                let under = ground * 0.62;
                let sky_lum = dot(sky, vec3<f32>(0.30, 0.59, 0.11));
                let crest = clamp(length(rip) * 1.6, 0.0, 1.0) * sky_lum * 0.35;
                let water = under * (1.0 - fres) + sky * fres + glint + vec3<f32>(crest);
                // A damp, darker rim where the water meets the soaked ground.
                let rim = smoothstep(0.0, 0.05, depth + 0.05) * (1.0 - puddle);
                ground = ground * (1.0 - 0.25 * rim);
                ground = mix(ground, water, puddle);
            }
        }
    } else {
        ground = ground * (1.0 - here.x * 0.15);
    }
    // The contact ground (RENDER-01-02x): placed things bed into their terrain — the
    // darkening is baked into the map with the placement's own footprint, so it multiplies the
    // lit ground like the ground's own colour would. Snow lies over it.
    let contact = textureSampleLevel(contact_map, lightmap_sampler, in.cell / side, 0.0).r;
    ground = ground * (1.0 - contact);
    if (frame.reflection.y < 0.5 && here.y > 0.003) {
        let n = normalize(in.normal);
        let face = smoothstep(0.62, 0.92, n.y);
        let snowy = vec3<f32>(0.90, 0.92, 0.96);
        // The cover keeps the ground's relief under it: a bright ground texel (a stone, a root)
        // shows through a little, so the snow follows the ground instead of a flat wash.
        let relief = 0.85 + 0.30 * clamp(dot(colour, vec3<f32>(0.30, 0.59, 0.11)), 0.0, 1.0);
        // Lit by the light's brightness, not its tint: a warm overcast turned the cover beige.
        let bright = clamp(dot(factor, vec3<f32>(0.30, 0.59, 0.11)) * 1.3, 0.45, 1.1);
        ground = mix(ground, snowy * relief * bright, here.y * face * 0.95);
    }
    if (frame.sky_layer.w != 0.0) {
        ground = ground_toned(ground, frame.sky_layer.w);
    }
    return vec4<f32>(apply_fog(tone_saturation(ground), dist, 0.0), 1.0);
}
"#;

/// The sky (RENDER-01-11): the dome's gradient from `skymoon` to `skysun` along the sun, the
/// cloud layer (`sky_layer_cirrus`, coloured `layermoon` to `layersun` along the sun), the
/// horizon fog (`skyfog`), the sun's (or the moon's) disc and glow, and the stars at night. One
/// full-screen triangle per view: the camera's (drawn first in the main pass) and each face of
/// the sky cube the water and the reflective materials sample (`view.forward.w`: 1 the
/// camera's and the mirror's sky, discs and stars; 2 a cube face - stars only, so the cube
/// carries the stars the reflection shows (C6) while the water keeps its own sun glint; 0
/// neither).
const SKY_WGSL: &str = r#"
// A view of the sky: its basis scaled by the tangents of the half view angles; `forward.w`
// picks the mode (1 discs and stars, 2 stars only, 0 neither).
struct SkyView {
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
};
@group(1) @binding(0) var<uniform> view: SkyView;
@group(1) @binding(1) var cloud_texture: texture_2d<f32>;
@group(1) @binding(2) var cloud_sampler: sampler;
// The engine's own dome texture (`sky_layer1`) and star sprite (`sky_star`), RENDER-02-09.
@group(1) @binding(3) var sky_layer_texture: texture_2d<f32>;
@group(1) @binding(4) var star_texture: texture_2d<f32>;
// The original sky's art (lane classic-r39, C9): `sky_detail`, `sky_sun`, `sky_moon` side by side.
@group(1) @binding(5) var classic_sky: texture_2d<f32>;

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) index: u32) -> SkyOut {
    let x = f32((index << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(index & 2u) * 2.0 - 1.0;
    var out: SkyOut;
    out.clip = vec4<f32>(x, y, 0.0, 1.0);
    out.ndc = vec2<f32>(x, y);
    return out;
}

fn hash3(p: vec3<f32>) -> f32 {
    let q = fract(p * vec3<f32>(0.1031, 0.1030, 0.0973));
    let r = q + dot(q, q.yzx + vec3<f32>(33.33));
    return fract((r.x + r.y) * r.z);
}

// The night sky's star lattice (RENDER-02-10, ours): one star per cell above the threshold, at a
// random 3-D point inside the cell (the middle half), stamped with the shipped `sky_star`
// sprite's radial profile. `STAR_CELLS` is the lattice's scale in directions (a cell is about
// 1/150 rad across); `STAR_SPRITE` is the sprite's angular radius, a quarter cell, so a star
// stays inside its own cell and is never clipped to a square. The count follows from the
// threshold (a few thousand stars, the same order as the round-35 field).
const STAR_CELLS: f32 = 150.0;
const STAR_THRESHOLD: f32 = 0.985;
const STAR_SPRITE: f32 = 0.25 / 150.0;
// The sprite's angular radius in a sky-cube face (round 48, RENDER-02-08's open half): a star
// is about a third of a texel of the 128-texel cube, so the camera's own radius stamped a
// single bright texel into the face — the water's reflection read it as a speck that popped in
// and out as the cube was redrawn. A cube face stamps the sprite at three quarters of the
// face's texel angle instead: a soft dot that survives the redraw and keeps the sprite's
// profile.
const STAR_CUBE_SPRITE: f32 = 0.0092039;  // 0.75 of a 128-texel face's texel angle (pi/2 / 128)

// The old flat layer's spacing (`CLOUD_REPEATS` at the 60-unit plane) named one cloud every
// 143 units; the volume's `CLOUD_FEATURE` in COMMON_WGSL keeps that spacing (RENDER-01-16).
const CLOUD_REPEATS: f32 = 0.42;

// The original sky (lane classic-r39, C9; docs/spec/RENDER-08-CLASSIC.md). The engine draws a
// dome of 12 rings x 20 segments, radius 10000, its rim 0.94 x 90 degrees from the zenith
// (0x007AE710), with the vertex shader 0x00BEBE68: the colour is `skysun * (1 + n.S) / 2 +
// skymoon * (1 - n.S) / 2`, the texture coordinates the dome builder's `0.25 * xy / z` (a
// planar projection; `c61` = (1, 1, 0, 0), so the dome's own art does not drift), the fog
// `1 + p (z / F - 1)` from `Sky:SetFog(F, p)` (`skyfog`), and texture stage 0 multiplies the
// dome's `sky_detail` with that colour. Over it: the stars, the sun billboard (600 units at
// 9000 along S, `sky_sun`, coloured by the `sun` key), the moon's aura (2000 at 8500, `sky_star`,
// `AtmoDefaults`' emissive (100, 100, 200) at alpha 100) and the moon (500 at 9000 opposite S,
// `sky_moon`), all from 0x007AF7D0; then the weather's cloud layer (0x007AF420 / 0x007B7AE0: the
// same vertex shader with `layersun`/`layermoon`, its texture at the layer's scale 1.2 and
// drift, blended by its alpha). Colours are the engine's (encoded); the caller decodes.
const CLASSIC_DOME_RADIUS: f32 = 10000.0;
// sin of the rim's elevation, 90 x (1 - 0.94) = 5.4 degrees.
const CLASSIC_RIM_SIN: f32 = 0.0941;
const CLASSIC_SUN_HALF: f32 = 0.033333;
const CLASSIC_MOON_HALF: f32 = 0.027778;
const CLASSIC_AURA_HALF: f32 = 0.117647;
// The layers' uv scales, `WeatherCloudLayer`'s first value (RENDER-03-21): weather 0's cirrus
// 1.2, the cloudy, storm and fog rows' `sky_layer3`/`sky_layer2` 0.5. `planar` stands for the
// layer mesh's own uv (its quad's size is not decoded).
const CLASSIC_LAYER_SCALE: f32 = 1.2;
const CLASSIC_HEAVY_LAYER_SCALE: f32 = 0.5;

// The texture coordinates at which `dir` sees a camera-facing billboard of half-size `half` (the
// tangent of its half angle) centred on `centre`; outside 0..1 where it misses.
fn billboard_uv(dir: vec3<f32>, centre: vec3<f32>, half: f32) -> vec2<f32> {
    let along = dot(dir, centre);
    if (along <= 0.0) {
        return vec2<f32>(-1.0);
    }
    var side = cross(centre, vec3<f32>(0.0, 1.0, 0.0));
    if (dot(side, side) < 1e-6) {
        side = vec3<f32>(1.0, 0.0, 0.0);
    }
    side = normalize(side);
    let up = cross(side, centre);
    let local = (dir / along - centre) / half;
    return vec2<f32>(0.5 + 0.5 * dot(local, side), 0.5 - 0.5 * dot(local, up));
}

fn inside_unit(uv: vec2<f32>) -> bool {
    return all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
}

// One tile of the original sky's atlas (0 the dome, 1 the sun, 2 the moon), kept inside the tile.
fn classic_tile(tile: f32, uv: vec2<f32>) -> vec4<f32> {
    let inset = clamp(uv, vec2<f32>(0.002), vec2<f32>(0.998));
    return textureSampleLevel(classic_sky, cloud_sampler, vec2<f32>((tile + inset.x) / 3.0, inset.y), 0.0);
}

// The dome's height fog (1 = no fog) at an elevation's sine: the vertex shader's
// `z * c64.y * c64.z + c64.w` with c64 = (F, 1 / F, p, 1 - p).
fn classic_sky_fog(elevation: f32) -> f32 {
    let height = max(frame.sky_sun.w, 1.0);
    let density = frame.sky_moon.w;
    return clamp(1.0 + density * (CLASSIC_DOME_RADIUS * elevation / height - 1.0), 0.0, 1.0);
}

fn classic_sky_colour(dir: vec3<f32>, discs: bool, stars: bool) -> vec3<f32> {
    let a = frame.classic.w;
    let sun = vec3<f32>(cos(a), sin(a), 0.0);
    let elevation = dir.y;
    let fog = frame.fog_colour.rgb;
    // Below the dome's rim the frame's clear colour (the fog colour) shows.
    var sky = fog;
    var f = 0.0;
    var planar = vec2<f32>(0.0);
    let above = elevation > CLASSIC_RIM_SIN;
    if (above) {
        let w = (1.0 + dot(dir, sun)) * 0.5;
        let gradient = frame.sky_sun.rgb * w + frame.sky_moon.rgb * (1.0 - w);
        planar = 0.25 * dir.xz / elevation;
        let detail = classic_tile(0.0, fract(planar)).rgb;
        f = classic_sky_fog(elevation);
        sky = mix(fog, detail * gradient, f);
    }
    // The stars (`CreateStars`' mesh is not decoded: ours, at the key's alpha).
    let star_alpha = frame.sky_misc.x;
    if (stars && star_alpha > 0.0 && elevation > 0.0) {
        sky = sky + star_field(dir, false) * star_alpha;
    }
    // The sun along S (the atmosphere's own angle), the moon's aura and the moon opposite it.
    let sun_uv = billboard_uv(dir, sun, CLASSIC_SUN_HALF);
    if (inside_unit(sun_uv)) {
        let t = classic_tile(1.0, sun_uv);
        sky = mix(sky, frame.sun_colour.rgb * t.rgb, t.a);
    }
    let aura_uv = billboard_uv(dir, -sun, CLASSIC_AURA_HALF);
    if (inside_unit(aura_uv)) {
        let t = textureSampleLevel(star_texture, cloud_sampler, aura_uv, 0.0);
        sky = mix(sky, vec3<f32>(100.0, 100.0, 200.0) / 255.0 * t.rgb, t.a * (100.0 / 255.0));
    }
    let moon_uv = billboard_uv(dir, -sun, CLASSIC_MOON_HALF);
    if (inside_unit(moon_uv)) {
        let t = classic_tile(2.0, moon_uv);
        sky = mix(sky, t.rgb, t.a);
    }
    // The weather's cloud layer over all of it: the packed layers' alpha (r the cirrus, g
    // `sky_layer3`, b `sky_layer2`) at the director's weights; the cirrus and `sky_layer3` are
    // white texels (248), `sky_layer2` black.
    if (above) {
        // Each layer at its own row's scale (RENDER-03-21: `uv = mesh uv x scale + offset`,
        // 0x007EA668's c61/c62): the cirrus 1.2, `sky_layer3`/`sky_layer2` 0.5; the offset is
        // the director's (`frame.sky_layer.xy`, RENDER-03-21), applied after the scale and, as every
        // cloud read here, subtracted so the layer travels along it (round 39, I7; the engine's
        // uv axes against ours are not decoded).
        let cirrus = textureSampleLevel(
            cloud_texture,
            cloud_sampler,
            planar * CLASSIC_LAYER_SCALE - frame.sky_layer.xy,
            0.0,
        );
        let heavy = textureSampleLevel(
            cloud_texture,
            cloud_sampler,
            planar * CLASSIC_HEAVY_LAYER_SCALE - frame.sky_layer.xy,
            0.0,
        );
        let layers = vec3<f32>(cirrus.r, heavy.g, heavy.b);
        let lw = clamp(frame.drift.zw, vec2<f32>(0.0), vec2<f32>(1.0));
        let weights = vec3<f32>(max(1.0 - lw.x - lw.y, 0.0), lw.x, lw.y);
        let alpha = dot(layers, weights);
        let texel = weights.x + weights.y * (248.0 / 255.0);
        let w = (1.0 + dot(dir, sun)) * 0.5;
        let gradient = frame.cloud_sun.rgb * w + frame.cloud_moon.rgb * (1.0 - w);
        let layer = mix(fog, gradient * texel, f);
        sky = mix(sky, layer, alpha);
    }
    return sky;
}

// The night sky's star field (RENDER-02-10, ours): the white light one star adds at `dir`,
// before the key's alpha. `cube` widens the sprite to the sky cube's own texel angle (round
// 48): the faces stamp a soft dot instead of the camera's sub-texel speck.
fn star_field(dir: vec3<f32>, cube: bool) -> vec3<f32> {
    let grid = dir * STAR_CELLS;
    let cell = floor(grid);
    let h = hash3(cell);
    if (h <= STAR_THRESHOLD) {
        return vec3<f32>(0.0);
    }
    let sp = vec3<f32>(
        hash3(cell + vec3<f32>(1.7, 9.2, 3.3)),
        hash3(cell + vec3<f32>(4.1, 2.6, 7.9)),
        hash3(cell + vec3<f32>(8.3, 5.1, 2.7)),
    );
    let star_dir = normalize(cell + vec3<f32>(0.5) + (sp - vec3<f32>(0.5)) * 0.5);
    let d = dot(dir, star_dir);
    let r = sqrt(max(1.0 - d * d, 0.0)) / select(STAR_SPRITE, STAR_CUBE_SPRITE, cube);
    if (r >= 1.0) {
        return vec3<f32>(0.0);
    }
    let shape = textureSampleLevel(star_texture, cloud_sampler, vec2<f32>(0.5 + 0.5 * r, 0.5), 0.0).a;
    if (shape <= 0.02) {
        return vec3<f32>(0.0);
    }
    let twinkle = 0.65 + 0.35 * sin(frame.eye.w * 1.7 + h * 6283.0);
    let bright = mix(0.55, 1.0, hash3(cell + vec3<f32>(3.9, 1.2, 6.6)));
    return vec3<f32>(0.85, 0.88, 1.0) * twinkle * bright * shape * smoothstep(0.0, 0.25, dir.y);
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let dir = normalize(view.forward.xyz
        + view.right.xyz * (in.ndc.x * view.right.w)
        + view.up.xyz * (in.ndc.y * view.up.w));
    // The view's mode (`forward.w`): 1 the camera's or the mirror's sky (the discs and the
    // stars), 2 a sky-cube face (the stars only - the water and the reflective materials add
    // their own sun glint, RENDER-08-C6), 0 neither.
    let stars = view.forward.w > 0.5;
    let discs = stars && view.forward.w < 1.5;
    if (frame.classic.y > 0.5) {
        return vec4<f32>(decode(classic_sky_colour(dir, discs, stars)), 1.0);
    }
    let sun = normalize(frame.sun_dir.xyz);
    let toward = dot(dir, sun);
    let along = toward * 0.5 + 0.5;
    // The dome: brightest towards the sun, darkest diametrically opposite (encoded colours).
    var sky = mix(frame.sky_moon.rgb, frame.sky_sun.rgb, along);

    let elevation = dir.y;
    // Stars at night, faded with the horizon. The engine's own star sprite (`sky_star`, a round
    // soft disc) is stamped at each star's place, so a star is a point of light, not a lit square
    // block (RENDER-02-09, the owner's "square stars that look bad").
    //
    // Round 36 (`RENDER-02-10`, the owner's "odd point formations instead of squares"): the old
    // placement read the *cell's own* fractional x/y, so every star in a column of the lattice
    // landed on the same screen offset and the field read as clumps and lines. A star is now a
    // random **3-D point** in its cell (all three fractions), projected onto the sphere and
    // stamped with the sprite's radial profile: a natural scatter with no lattice and no clumps.
    // The point stays inside the cell's middle half and the sprite inside that, so no star bleeds
    // into a neighbour's test and none is clipped to a square. It is drawn for the camera's view
    // and the water's planar reflection (`discs`), not the 128-texel sky cube: a star is about a
    // tenth of a texel there, so the cube carries single bright texels instead - the
    // reflection reads them as points of light (RENDER-02-10, C6).
    let star_alpha = frame.sky_misc.x;
    if (stars && star_alpha > 0.0 && elevation > 0.0) {
        // A cube face's view (mode 2) stamps the sprite at the cube's own texel angle, so the
        // water's reflected night sky carries soft stars, not the single bright texels the
        // camera's radius left in the 128-texel faces (round 48).
        sky = sky + star_field(dir, view.forward.w > 1.5) * star_alpha;
    }
    // The engine's own dome texture over the gradient (`sky_layer1`, RENDER-02-09): the day sky
    // is textured with the game's own atmosphere layer, not a bare gradient. Strongest by day
    // and near the horizon, fading out at night and at the zenith where the cloud volume takes
    // over.
    let layer_uv = dir.xz / (dir.y + 0.22) * (CLOUD_REPEATS * 0.30) - frame.drift.xy * 0.25;
    let dome = textureSampleLevel(sky_layer_texture, cloud_sampler, layer_uv, 1.0).rgb;
    let day = 1.0 - clamp(frame.sky_misc.y, 0.0, 1.0);
    let layer_amt = day * smoothstep(0.02, 0.25, elevation) * 0.55;
    sky = sky * mix(vec3<f32>(1.0), dome * 2.0 + vec3<f32>(0.15), layer_amt);
    // The clouds are no longer drawn here (lane clouds-r46, RENDER-11-CLOUDS): the deck is a
    // ray-marched volume in its own pass (`crate::clouds`), blended over this sky in the main
    // pass, so the sky is the dome, the stars, the sun and the moon alone. The five-sample
    // in-shader march read as a stain (the owner's round-46 finding). The sun and the moon are
    // drawn here, under the deck: the deck's own opacity hides them where a cloud stands.
    let through = 1.0;
    if (frame.sky_misc.y < 0.5) {
        let a = frame.sun_colour.a;
        var disc = 0.0;
        if (discs) {
            disc = smoothstep(0.99955, 0.99975, toward);
        }
        let glow = pow(max(toward, 0.0), 180.0) * 0.6 + pow(max(toward, 0.0), 12.0) * 0.12;
        sky = mix(sky, frame.sun_colour.rgb, clamp((disc + glow) * a * through, 0.0, 1.0));
    } else {
        var disc = 0.0;
        if (discs) {
            disc = smoothstep(0.99965, 0.99980, toward);
        }
        let glow = pow(max(toward, 0.0), 400.0) * 0.25;
        sky = mix(sky, vec3<f32>(0.85, 0.88, 0.95), clamp((disc * 0.9 + glow) * through, 0.0, 1.0));
    }
    // The horizon fog: the fog colour below the horizon and a haze above it that thins with the
    // height `skyfog` gives (a dome 10 km across: 3000 is about 17 degrees), times its density.
    let band = max(frame.sky_sun.w, 1.0) / 10000.0;
    let rise = max(elevation, 0.0) / band;
    let thin = clamp(frame.sky_moon.w, 0.0, 1.0) * exp(-3.0 * rise);
    // In a dull weather the land is fog alone 200 units out, and the thin haze left it standing as
    // a pale slab against a blue sky. The original's dome is fog alone up to a few degrees and
    // clears in a straight line (`classic_sky_fog`), so its far land dissolves: that law takes over
    // by the weather's closing (RENDER-01-99).
    let haze = mix(thin, max(thin, 1.0 - classic_sky_fog(elevation)), weather_closing());
    // The horizon's own band (round 48, the water lane's "single-pixel sparkles"): the hard
    // select at elevation 0 put a step into the sky exactly where the sea's reflected ray runs,
    // and the ray's least tilt - a ripple's slope a pixel cannot even resolve - flipped a
    // water pixel between the two fills, frame-stable in place but speckled along the row. The
    // step also sat baked into every sky-cube level (each face draws this same shader), one
    // texel wide, so the reflection crossed it texel by texel. The below-horizon fog now ramps
    // up over about four degrees instead - several cube texels and a few screen pixels - and
    // the sea's own fog meets it there, so the boundary reads the same.
    let below = 1.0 - smoothstep(-0.02, 0.05, elevation);
    let horizon = mix(haze, 1.0, below);
    let encoded = mix(sky, frame.fog_colour.rgb, clamp(horizon, 0.0, 1.0));
    return vec4<f32>(decode(encoded), 1.0);
}
"#;

/// The engine's ground-shadow receiver taps (RENDER-01-70), in texels of its 1024 shadow map:
/// the 16 constant offsets `c10..c25` of the stock `ps_2_0` shadow receivers in
/// `SpellForce.exe` (file offsets 0x7EADD8, 0x7EC608, 0x7ED7E0, 0x7F3FD8; the file values are uv
/// offsets, here times 1024). Each tap weighs 1/16. Across a straight edge they go from 10 % to
/// 90 % over about 3.4 texels.
///
/// Until shadow26 these were two rings of **radius** 3.4 texels - the edge's whole **width** used
/// as the radius - which drew every edge 1.6 times too wide.
pub const GROUND_TAPS_ALL: [[f32; 2]; 16] = [
    [-0.709, -0.889],
    [-2.403, 0.461],
    [0.792, -2.091],
    [-1.630, 1.925],
    [-1.237, -1.227],
    [-0.435, -0.937],
    [-0.051, 0.108],
    [-0.771, 1.760],
    [-1.900, -0.004],
    [1.167, -1.241],
    [0.700, 0.280],
    [0.181, 0.663],
    [-1.483, 2.145],
    [0.830, 0.431],
    [0.555, 1.527],
    [0.550, 2.424],
];

/// The WGSL token [`terrain_source`] replaces with the ground-shadow receiver's taps.
const GROUND_SHADOW_PLACEHOLDER: &str = "/*@GROUND_SHADOW@*/";

/// How many ground-shadow taps the terrain reads: `OPENFORCE_GROUND_TAPS`, default 16 (the
/// shipped look). 8 keeps the first eight of them — a visual cost, a smaller terrain pass;
/// the owner decides (perf2-r45's trade-off table).
pub fn ground_taps() -> u32 {
    static TAPS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *TAPS.get_or_init(|| {
        let n: u32 = std::env::var("OPENFORCE_GROUND_TAPS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(16);
        n.clamp(1, 16)
    })
}

/// The WGSL for the ground's shadow receiver at `taps` taps: the tap table and the reader.
fn ground_shadow_wgsl(taps: u32) -> String {
    let count = taps.clamp(1, 16) as usize;
    let taps: Vec<String> = GROUND_TAPS_ALL
        .iter()
        .take(count)
        .map(|t| format!("        vec2<f32>({}, {}),", t[0], t[1]))
        .collect();
    format!(
        "const taps: u32 = {count}u;\r\nconst GROUND_SHADOW_TAPS = array<vec2<f32>, {count}>(\r\n{}\r\n);",
        taps.join("\r\n")
    )
}

/// The map's wind field alone (RENDER-04, [`COMMON_WGSL`]'s `wind_gust_at` and its hash): the
/// precipitation pass prepends it, so the rain's slant gusts with the same field the crowns,
/// the grass and the water sway with (round 48). Empty if the section's markers moved (the
/// precip module's validation test then fails).
pub fn wind_field_wgsl() -> &'static str {
    const FROM: &str = "const WIND_GUST_CELL";
    const TO: &str = "// The light a spell's effect throws";
    match (COMMON_WGSL.find(FROM), COMMON_WGSL.find(TO)) {
        (Some(from), Some(to)) if from < to => COMMON_WGSL.get(from..to).unwrap_or(""),
        _ => "",
    }
}

/// The object, figure and shadow-pass module.
pub fn object_source() -> String {
    object_source_with(
        sf_config::f32(sf_config::render::TONE_SATURATION),
        sf_config::f32(sf_config::render::SHADOW_GAIN),
    )
}

/// The magnified outline's numbers (`cutout.rs`) as the shader's constants. `OUTLINE_INSIDE` is
/// the blend below which the colour is read further in: a straight edge reaches it three quarters
/// of a texel inside its outline. `OUTLINE_SLOPE` is the square of that edge's slope (0.38 a
/// texel): the shift along the blend's slope is the straight edge's, and fades to nothing on the
/// ridge of a thin stalk.
fn outline_constants() -> String {
    format!(
        "const OUTLINE_LEVEL: f32 = {:?};\nconst OUTLINE_STALK: f32 = {:?};\n\
         const OUTLINE_GAP: f32 = {:?};\n\
         const MAGNIFIED_LOW: f32 = {:?};\nconst MAGNIFIED_HIGH: f32 = {:?};\n\
         const OUTLINE_INSIDE: f32 = 0.75;\nconst OUTLINE_SLOPE: f32 = 0.145;\n",
        crate::cutout::OUTLINE_LEVEL,
        crate::cutout::OUTLINE_STALK,
        crate::cutout::OUTLINE_GAP,
        crate::cutout::MAGNIFIED.0,
        crate::cutout::MAGNIFIED.1,
    )
}

/// [`object_source`] with the tone and shadow terms given (the tuning test's seam).
pub fn object_source_with(tone_saturation: f32, shadow_gain: f32) -> String {
    // faceF1-r41: the face overlay code (`face_morph.rs`) is part of the object module.
    format!(
        "{}{}{}{OBJECT_WGSL}",
        common_source_with(tone_saturation, shadow_gain),
        crate::face_morph::FACE_WGSL,
        outline_constants(),
    )
}

/// The common module with the ground-shadow receiver's taps emitted at the count the setting
/// asks for (`ground_taps`): every world module embeds the common part, so the receiver's
/// `taps` constant must be in all of them. The tone and shadow terms come from the tuning keys
/// (`render.tone_saturation`, `render.shadow_gain`); the defaults are the values tone-r47 tuned
/// (`docs/spec/RENDER-02-LIGHTING.md`, round 47).
pub fn common_source() -> String {
    common_source_with(
        sf_config::f32(sf_config::render::TONE_SATURATION),
        sf_config::f32(sf_config::render::SHADOW_GAIN),
    )
}

/// [`common_source`] with the tone and shadow terms given: the WGSL declares them as
/// compile-time constants (a uniform would change the `Frame` struct in every module), so the
/// tuning value is written into the source before the module is compiled.
///
/// A value the source no longer spells as the shipped literal would silently stop being
/// substituted, which is why [`tests::the_tone_and_shadow_terms_are_pinned`] checks a non-default
/// pair as well as the defaults.
pub fn common_source_with(tone_saturation: f32, shadow_gain: f32) -> String {
    let source = COMMON_WGSL.replacen(
        GROUND_SHADOW_PLACEHOLDER,
        &ground_shadow_wgsl(ground_taps()),
        1,
    );
    source
        .replace(
            "const TONE_SATURATION: f32 = 0.96;",
            &format!(
                "const TONE_SATURATION: f32 = {};",
                wgsl_f32(tone_saturation)
            ),
        )
        .replace(
            "const SHADOW_GAIN: f32 = 1.33;",
            &format!("const SHADOW_GAIN: f32 = {};", wgsl_f32(shadow_gain)),
        )
}

/// A tuning value as a WGSL `f32` literal: a whole number gets its `.0`, so the constant stays a
/// float and the abstract-int conversion is not relied on.
fn wgsl_f32(value: f32) -> String {
    let text = sf_config::values::render_f32(value);
    if text.contains(['.', 'e', 'E']) {
        text
    } else {
        format!("{text}.0")
    }
}

/// The terrain module, with the round-46 kill switches injected (`OPENFORCE_TERRAIN_NOBIAS`,
/// `OPENFORCE_TERRAIN_MIP0`, `OPENFORCE_TERRAIN_NO_STRIP` — each removes one term of the
/// ground sampling so a capture can name the one that draws the columnar smear); round 48
/// `OPENFORCE_TERRAIN_NO_FAN` draws the cell blend instead of the overlay fans (A/B captures
/// and timings of the same build).
pub fn terrain_source() -> String {
    let flag = |name: &str| {
        std::env::var(name)
            .ok()
            .is_some_and(|v| v != "0" && !v.is_empty())
    };
    let debug = format!(
        "const TERRAIN_NO_BIAS = {};\r\nconst TERRAIN_MIP0 = {};\r\nconst TERRAIN_NO_STRIP = {};\r\nconst TERRAIN_NO_FAN = {};\r\n",
        flag("OPENFORCE_TERRAIN_NOBIAS"),
        flag("OPENFORCE_TERRAIN_MIP0"),
        flag("OPENFORCE_TERRAIN_NO_STRIP"),
        flag("OPENFORCE_TERRAIN_NO_FAN"),
    );
    format!("{}{debug}{TERRAIN_WGSL}", common_source())
}

/// The sky module (the camera's view and the sky cube's faces).
pub fn sky_source() -> String {
    format!("{}{SKY_WGSL}", common_source())
}

/// The water module (RENDER-01-13/15: `crate::fluid::wgsl`).
pub fn water_source() -> String {
    crate::fluid::wgsl::render_source()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The fields of the first `struct <name> {...}` at `at`, as `(name, type)` in order.
    fn struct_fields(body: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for line in body.lines().skip(1) {
            let line = line.trim();
            if line.starts_with('}') {
                break;
            }
            if line.starts_with("//") || line.starts_with('#') || line.is_empty() {
                continue;
            }
            if let Some((name, ty)) = line.split_once(':') {
                let ty = ty.trim().trim_end_matches(',');
                out.push((name.trim().to_string(), ty.to_string()));
            }
        }
        out
    }

    /// The bytes a field of the frame uniform takes, from its WGSL or its Rust type.
    fn field_bytes(ty: &str) -> usize {
        let count = |from: &str| -> usize {
            from.trim_end_matches(['>', ']'])
                .rsplit([',', ';'])
                .next()
                .and_then(|n| n.trim().parse().ok())
                .expect("an array length")
        };
        match ty {
            "mat4x4<f32>" => 64,
            "vec4<f32>" | "[f32; 4]" => 16,
            t if t.starts_with("array<vec4<f32>,") || t.starts_with("[[f32; 4];") => 16 * count(t),
            other => panic!("a frame field of type `{other}`"),
        }
    }

    /// The `.rs` files under `dir`.
    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir)
            .expect("the crate's sources")
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// The frame uniform is positional: every WGSL copy of its `Frame` struct must declare the
    /// uniform's own fields - names, order and sizes - up to the last one it reads. A row that is
    /// missing, moved or of another length makes the pass read its switches from another row
    /// (round 31's 64 light slots left the rain and the glare reading 16).
    #[test]
    fn every_frame_copy_matches_the_frame_uniform_field_by_field() {
        let gpu = include_str!("gpu.rs");
        let at = gpu.find("struct FrameUniform {").expect("the uniform");
        let uniform: Vec<(String, usize)> = struct_fields(&gpu[at..])
            .into_iter()
            .map(|(n, t)| (n, field_bytes(&t)))
            .collect();
        assert_eq!(
            uniform.iter().map(|(_, b)| b).sum::<usize>(),
            2800,
            "the parse covers the whole uniform (its size is asserted in gpu.rs)"
        );
        // Built at run time so this test's own lines do not match the search.
        let key = ["struct ", "Frame {\n"].concat();
        let mut files = Vec::new();
        sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut copies = Vec::new();
        for file in files {
            let src = std::fs::read_to_string(&file).expect("a source file");
            let src = src.replace("\r\n", "\n");
            for (at, _) in src.match_indices(&key) {
                let fields = struct_fields(&src[at..]);
                // The Rust structs that happen to be named `Frame` start otherwise.
                if fields.first().is_none_or(|(_, t)| t != "mat4x4<f32>") {
                    continue;
                }
                let name = file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let copy: Vec<(String, usize)> = fields
                    .into_iter()
                    .map(|(n, t)| (n, field_bytes(&t)))
                    .collect();
                assert_eq!(
                    copy.as_slice(),
                    uniform.get(..copy.len()).unwrap_or(&[]),
                    "{name}: its Frame is not a prefix of FrameUniform"
                );
                copies.push(name);
            }
        }
        for known in [
            "shaders.rs",
            "precip.rs",
            "shafts.rs",
            "ambient.rs",
            "ao.rs",
        ] {
            assert!(
                copies.iter().any(|c| c == known),
                "{known}: its Frame copy was not found: {copies:?}"
            );
        }
        // The main shader declares every row.
        let main = struct_fields(&COMMON_WGSL[COMMON_WGSL.find(key.trim_end()).expect("Frame")..]);
        assert_eq!(main.len(), uniform.len(), "COMMON_WGSL declares every row");
    }
    /// Round 39 (I7): the deck, its shadows and the sky's layers travel WITH the wind: the
    /// phase the director integrates from the wind is subtracted from the lookup (a feature
    /// at `q0` stands at `q0 + drift`). The old `q + drift` carried them against it.
    /// O5-40 (FX-01-4): in the Modern light the ground takes every effect light per pixel with
    /// the natural falloff, and the objects the same falloff; the Classic and Original ground
    /// keeps the engine's light map.
    #[test]
    fn the_modern_ground_is_lit_by_real_point_lights() {
        let ground = COMMON_WGSL
            .split("fn effect_light_on(")
            .nth(1)
            .and_then(|s| s.split("var sum").next())
            .unwrap_or_default();
        assert!(ground.contains("frame.sky_layer.z > 0.5"), "{ground}");
        assert!(ground.contains("return modern_ground_light(world, n);"));
        assert!(ground.contains("return effect_light_map(world.xz);"));
        assert!(COMMON_WGSL.contains("natural_falloff(dist, reach) * ndl"));
        assert!(COMMON_WGSL.contains("let atten = natural_falloff(dist, reach);"));
    }

    /// Round 28 (V-04, V-05; ours, owner-approved 2026-12-06): the two looks are settings (both
    /// off by default, `quality`) and carry their rule in the object module. The foliage
    /// backlight touches only a plant's alpha-tested card, only in daylight with the sun above
    /// the horizon, and it is capped; the detailed snow keeps RENDER-09-02's plain branch as the
    /// else, so a frame with the row off is the shipped one.
    #[test]
    fn the_two_weather_looks_are_switched_and_carry_their_rule() {
        // One needle per rule, kept in a list so the evidence scan does not read them as a
        // literal-driven rule of their own.
        let object = object_source();
        let checks = [
            (COMMON_WGSL, "look: vec4<f32>,", "the frame's look row"),
            (object.as_str(), "frame.look.x > 0.5", "the foliage row"),
            (
                object.as_str(),
                "material.sway.x > 0.0 && material.alpha_cut > -0.5",
                "only a plant's cut-out card takes the transmission",
            ),
            (
                object.as_str(),
                "frame.sky_misc.y < 0.5 && frame.sun_dir.y > 0.0",
                "night and dawn take none",
            ),
            (
                object.as_str(),
                "world + sun * FOLIAGE_PROBE",
                "the shadow is read past the leaf's own card",
            ),
            (
                object.as_str(),
                "vec3<f32>(FOLIAGE_THROUGH_CAP)",
                "the term is capped",
            ),
            (
                object.as_str(),
                "rain_noise(in.world.xz * 0.8",
                "the detailed snow's irregular edge",
            ),
            (
                object.as_str(),
                "smoothstep(0.55, 0.9, n.y)",
                "the plain cover (RENDER-09-02) stays the row-off branch",
            ),
            (object.as_str(), "frame.look.y > 0.5", "the snow row"),
        ];
        for (source, needle, why) in checks {
            assert!(source.contains(needle), "{why}: {needle}");
        }
    }

    /// ground17: the top projection's weight is the slope's only when the side projections exist
    /// to make up the rest; a planar ground keeps weight 1 (it faded every steep face to black).
    #[test]
    fn the_planar_ground_keeps_the_whole_top_weight() {
        assert!(TERRAIN_WGSL.contains(
            "let w_top = select(1.0, smoothstep(frame.ground.y, frame.ground.z, ground_n.y), frame.ground.x > 0.5);"
        ));
        assert!(!TERRAIN_WGSL.contains("let w_top = smoothstep("));
    }

    /// `RENDER-01-83` (ours): the ground's generated detail normal is a **ratio on the light map's
    /// sun only**, inside the setting's branch (off is the shipped frame - neutral slices, no
    /// tap), floored and capped by the frame's words; the Modern effect lights take the same
    /// normal instead of the hard-coded flat `(0, 1, 0)`.
    #[test]
    fn the_ground_detail_normal_is_a_capped_ratio_on_the_sun_only() {
        let src = terrain_source();
        let checks = [
            (
                "@group(1) @binding(11) var ground_normal: texture_2d_array<f32>;",
                "the bundle is bound",
            ),
            (
                "const GROUND_DETAIL_FLOOR: f32 = 0.15;",
                "the macro term's floor",
            ),
            (
                "let detail_on = frame.fog_b.w > 0.0;",
                "the setting's strength is the switch",
            ),
            (
                "detail_n = ground_detail_normal(i32(nl[0]), gf, n_macro, frame.fog_b.w);",
                "the pixel's dominant layer's map",
            ),
            (
                "clamp(1.0 + (dot(detail_n, l) - macro_dot) / max(macro_dot, GROUND_DETAIL_FLOOR), 1.0 - frame.look.z, 1.0 + frame.look.z)",
                "the floored and capped ratio",
            ),
            ("sun = sun * ratio;", "it multiplies the sun term only"),
            (
                "let effect = effect_light_on(in.world, detail_n, true);",
                "the effect lights take the same normal",
            ),
        ];
        for (needle, why) in checks {
            assert!(src.contains(needle), "{why}: {needle}");
        }
        // The sky term keeps the bake: the ratio never scales it.
        assert!(!src.contains("sky = sky * ratio"));
        // The map's tap is the ratio's own branch, between the sun byte's read and the sky's,
        // not a term of every pixel.
        let sun_at = src.find("var sun = lm.r").unwrap_or(usize::MAX);
        let sky_at = src.find("let sky = lm.g;").unwrap_or(0);
        let ratio_at = src.find("sun = sun * ratio;").unwrap_or(0);
        assert!(
            sun_at < ratio_at
                && ratio_at < sky_at
                && src
                    .get(sun_at..sky_at)
                    .is_some_and(|s| s.contains("if (detail_on) {")),
            "the ratio stands inside the switch, on the sun term alone"
        );
    }

    /// The terrain module parses and validates (naga, no GPU needed): `RENDER-01-83`'s bundle,
    /// the per-projection frames and the ratio are WGSL a driver accepts before a window opens.
    #[test]
    fn the_terrain_module_parses_and_validates() {
        let src = terrain_source();
        let parsed = naga::front::wgsl::parse_str(&src);
        assert!(
            parsed.is_ok(),
            "{}",
            parsed
                .as_ref()
                .err()
                .map(|e| e.emit_to_string(&src))
                .unwrap_or_default()
        );
        let module = parsed.ok().unwrap();
        let valid = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module);
        assert!(valid.is_ok(), "{:?}", valid.err());
    }

    #[test]
    fn the_clouds_are_read_to_travel_with_the_drift() {
        assert!(COMMON_WGSL.contains("cloud_noise(q - drift)"));
        assert!(COMMON_WGSL.contains("cloud_noise(q * 2.6 - drift * 1.7"));
        assert!(!COMMON_WGSL.contains("+ drift"));
        let sky = sky_source();
        assert!(sky.contains("- frame.drift.xy * 0.25"));
        assert!(!sky.contains("+ frame.drift.xy"));
        // Round 46: the deck marches in its own pass and reads the phase the same way.
        assert!(crate::clouds::source().contains("cloud_noise(q - drift)"));
    }

    /// RENDER-03-21: the original sky's layers at their rows' own uv scales (1.2 the cirrus, 0.5
    /// `sky_layer3`/`sky_layer2`), moved by their own offset row - never the deck's `drift`,
    /// which the deck pass (drawn under every sky look) keeps.
    #[test]
    fn the_classic_layers_read_their_own_scale_and_offset() {
        let sky = sky_source();
        assert!(sky.contains("const CLASSIC_LAYER_SCALE: f32 = 1.2;"));
        assert!(sky.contains("const CLASSIC_HEAVY_LAYER_SCALE: f32 = 0.5;"));
        assert!(sky.contains("planar * CLASSIC_LAYER_SCALE - frame.sky_layer.xy"));
        assert!(sky.contains("planar * CLASSIC_HEAVY_LAYER_SCALE - frame.sky_layer.xy"));
    }

    /// perf2-r45: the terrain module carries the ground-shadow receiver with the tap count
    /// the setting asks for; the placeholder is gone and the default is the shipped 16.
    #[test]
    fn the_terrain_source_carries_the_ground_taps_the_setting_asks() {
        let src = terrain_source();
        assert!(
            !src.contains(GROUND_SHADOW_PLACEHOLDER),
            "placeholder replaced"
        );
        assert!(
            src.contains("const taps: u32 = 16u;"),
            "the default is 16 taps"
        );
        assert!(
            src.contains("vec2<f32>(0.55, 2.424)"),
            "the outer ring is present at 16"
        );
        let eight = ground_shadow_wgsl(8);
        assert!(eight.contains("const taps: u32 = 8u;"));
        assert!(eight.contains("array<vec2<f32>, 8>"));
        assert!(
            !eight.contains("vec2<f32>(0.55, 2.424)"),
            "8 taps keep only the inner ring"
        );
        assert!(!eight.contains("array<vec2<f32>, 16>"));
    }

    /// Round 41 (the owner's "the wind still blows heavily at zero"): the plant sway scales
    /// straight with the wind's own strength — no idle-strength floor and no additive flutter
    /// floor keep a plant moving when the settings' wind is zero (RENDER-04-WIND §11, ours).
    #[test]
    fn the_plant_sway_scales_to_zero_with_the_wind() {
        let src = object_source();
        assert!(
            src.contains("let strength = frame.wind.z;"),
            "the sway must take the wind's own strength, with no floor"
        );
        assert!(
            !src.contains("0.1 * modern"),
            "an idle-strength floor is back"
        );
        assert!(
            !src.contains("(0.04 + 0.16 * gust)"),
            "the flutter's idle floor is back"
        );
        assert!(
            src.contains("beat * swing.z * 0.2 * (1.0 + modern) * slope * bend * weight"),
            "the flutter must scale with the gust alone"
        );
    }

    /// RENDER-04 section 15 (the owner's "polygons stretched unnaturally during heavy wind"): the
    /// sway turns a vertex about the plant's base by the angle its height has, so a ring of
    /// vertices at one height turns rigidly; it does not translate each vertex by its own amount,
    /// and no per-cell hash gives neighbouring vertices different amounts (that tore quads).
    #[test]
    fn the_sway_bends_and_has_no_per_vertex_phase() {
        let src = object_source();
        assert!(
            src.contains("fn bend_about("),
            "the sway must go through the bend"
        );
        for torn in ["let leaf_cell", "let group_phase", "let group = floor(mp"] {
            assert!(
                !src.contains(torn),
                "the per-cell phase `{torn}` is back: it tears a quad's corners apart"
            );
        }
        assert!(
            src.contains("p = bend_about(p.xz, p.y, dir, lean, height);"),
            "the lean is a bend about the base, in mesh space"
        );
    }

    /// RENDER-06-XRAY-01: the flat shade is the engine's (0x00892570) - the stored colour as a
    /// display value, and its alpha - and RENDER-06-XRAY-02: only the blended pipelines drop
    /// the fade's dither.
    #[test]
    fn the_flat_shade_is_the_engines_colour_and_alpha() {
        let linear = |bits: u32| {
            let c = f32::from_bits(bits);
            ((c + 0.055) / 1.055).powf(2.4)
        };
        let src = object_source();
        let friend = format!(
            "SHADE_FRIEND: vec3<f32> = vec3<f32>({:.6}, {:.6}, {:.6});",
            linear(0x3F01_8182),
            linear(0x3F1A_9A9B),
            linear(0x3F67_E7E8)
        );
        assert!(src.contains(&friend), "{friend}");
        assert!(src.contains("SHADE_HOSTILE: vec3<f32> = vec3<f32>(1.0, 0.0, 0.0);"));
        let alpha = format!("SHADE_ALPHA: f32 = {:.6};", f32::from_bits(0x3F34_B4B5));
        assert!(src.contains(&alpha), "{alpha}");
        assert!(src.contains("override blend_fade: f32 = 0.0;"));
    }

    /// RENDER-01-23: the object shaders put the material diffuse (c8, block +0xA2..+0xA4
    /// when UserData bit 0 is set) on the light times the texel, and add the material
    /// self-illumination (c10, block +0xA6..+0xA8) without the diffuse: oD0 = light * v2 * c8
    /// + c10. Multiplying self-illumination by the diffuse made a #010101 fire crystal black.
    #[test]
    fn the_material_diffuse_multiplies_only_the_light_not_self_illumination() {
        let src = object_source();
        assert!(src.contains("tint = tint * look_wear(in.look, in.uv);"));
        assert!(src.contains("var texel = tex.rgb * tint;"));
        assert!(src.contains("texel = inner.rgb * tint;"));
        assert!(src.contains("var c = material.color * vec4<f32>(texel, tex.a);"));
        assert!(src.contains("lit = lit + texel * material.sway.yzw;"));
        assert!(
            !src.contains("lit = lit + c.rgb * material.sway.yzw;"),
            "self-illumination must not be multiplied by material.color"
        );
    }

    #[test]
    fn every_module_declares_its_entry_points() {
        let object = object_source();
        for entry in [
            "fn vs_main",
            "fn fs_main",
            "fn fs_silhouette",
            "fn vs_silhouette",
            "fn vs_shadow",
            "fn fs_shadow",
            "fn vs_mask",
            "fn fs_mask",
        ] {
            assert!(object.contains(entry), "{entry}");
        }
        assert!(terrain_source().contains("fn fs_terrain"));
        assert!(sky_source().contains("fn fs_sky"));
        assert!(water_source().contains("fn fs_water"));
    }

    /// Round 48 (vis-ground-r48, MAP-01-T2): every ground picture is planar on the cell grid -
    /// the base and `...D` colours read `tuv` (times the base's repeats), and the strip uv
    /// `duv` feeds the edge cut's alpha only (0x009414D0: colour stage at the world uv, mask
    /// stage at the strip table's uv). A colour sample at `duv` folds the picture per cell.
    #[test]
    fn the_ground_colour_is_planar_and_the_strip_uv_only_cuts() {
        let src = terrain_source();
        let rgb_at_duv = src
            .lines()
            .filter(|l| l.contains("duv,") && l.contains(".rgb"))
            .count();
        assert_eq!(rgb_at_duv, 0, "no ground colour sampled at the strip uv");
        assert!(src.contains("duv, i32(layers[d_idx]), sgx, sgy).a"));
        assert!(src.contains("ground_second, ground_sampler, f.tuv, layer"));
        assert!(src.contains("ground, ground_sampler, f.tuv * f.reps, layer"));
        // Round 48 (vis-border-r48): the overlay fan's strip uv `suv` reads the edge slot's
        // mask alone, too.
        assert!(!src
            .lines()
            .any(|l| l.contains("suv,") && l.contains(".rgb")));
        assert!(src.contains("suv, layer, sgx * f.bias, sgy * f.bias).a"));
    }

    /// Round 47 (lane tone-r47, RENDER-02): the tone pull and the shadow lift are in force on
    /// the surfaces that carry the look (the terrain and the objects), in both light modes.
    /// The numbers are the lane's tuning; a merge that flips one back fails here.
    #[test]
    fn the_tone_and_shadow_terms_are_pinned() {
        let common = common_source();
        assert!(
            common.contains("const TONE_SATURATION: f32 = 0.96;"),
            "the tone pull is gone"
        );
        assert!(
            common.contains("const SHADOW_GAIN: f32 = 1.33;"),
            "the shadow lift is gone"
        );
        assert!(
            common.contains("vec3<f32>(0.2126, 0.7152, 0.0722)"),
            "the tone's luminance weights changed"
        );
        let object = object_source();
        assert_eq!(
            object.matches("apply_fog(tone_saturation(").count(),
            2,
            "the object shader's two lit returns take the tone before the fog"
        );
        assert!(
            object.contains("frame.terrain2.z * SHADOW_GAIN"),
            "the object shadow lift is gone"
        );
        let terrain = terrain_source();
        assert!(
            terrain.contains("apply_fog(tone_saturation(ground)"),
            "the terrain's tone is gone"
        );
        assert!(
            terrain.contains("frame.reflection.z * SHADOW_GAIN"),
            "the ground shadow lift is gone"
        );

        // The two terms are tuning keys now (round 47): the shipped literal is the substituted
        // default, and a non-default pair really reaches the source. If someone renames the
        // literal in `COMMON_WGSL`, this fails instead of the key silently doing nothing.
        let changed = common_source_with(0.5, 2.0);
        assert!(
            changed.contains("const TONE_SATURATION: f32 = 0.5;"),
            "a changed tone does not reach the source"
        );
        assert!(
            changed.contains("const SHADOW_GAIN: f32 = 2.0;"),
            "a changed shadow gain does not reach the source"
        );
        // A whole number keeps its `.0` so the constant stays a float.
        assert!(common_source_with(1.0, 1.0).contains("const SHADOW_GAIN: f32 = 1.0;"));
        assert_eq!(
            sf_config::f32(sf_config::render::TONE_SATURATION),
            0.96,
            "the shipped tone key default"
        );
        assert_eq!(
            sf_config::f32(sf_config::render::SHADOW_GAIN),
            1.33,
            "the shipped shadow key default"
        );
    }

    /// Every world module parses and validates (naga): the shaders are built at runtime, so a
    /// typo in one of them would otherwise only surface when the window first opens. The fluid
    /// module's own test covers [`COMMON_WGSL`]; this covers the sky, object and terrain parts
    /// (round 36's cloud volume, star field and removed contact occlusion, RENDER-02-10).
    #[test]
    fn the_world_modules_parse_and_validate() {
        // The shaders are built at runtime, so a parse or validation error would otherwise only
        // surface when the window first opens. Every module is checked and every failure is
        // collected, so the test reports all of them (no `panic!`: the workspace denies it).
        fn check(src: &str) -> Result<(), String> {
            let module = naga::front::wgsl::parse_str(src).map_err(|e| e.emit_to_string(src))?;
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .map_err(|e| format!("{e:?}"))?;
            Ok(())
        }
        let mut failures = Vec::new();
        for (name, src) in [
            ("object", object_source()),
            ("terrain", terrain_source()),
            ("sky", sky_source()),
            // The tuning path (round 47): a changed tone and shadow gain are still valid WGSL,
            // whole numbers included.
            ("common (tuned)", object_source_with(0.5, 2.0)),
            ("common (tuned, whole)", object_source_with(1.0, 1.0)),
            // Round 48: the precipitation pass with the shared wind field in front of it.
            ("precip", crate::precip::precip_source()),
        ] {
            if let Err(e) = check(&src) {
                failures.push(format!("{name}: {e}"));
            }
        }
        assert!(
            failures.is_empty(),
            "world shader modules failed: {}",
            failures.join("; ")
        );
    }

    /// Every sampler that reads a **normal map** reads the **two-channel** layout
    /// (RENDER-01-R28-normbc5-1): x in red, y in green, z rebuilt from them, nothing else. The
    /// uploaded map is BC5 now (two channels), so a shader that read a third or fourth channel —
    /// or `xyz` of a conventional RGB map — would sample channels that are not there. The object
    /// shader's `perturb_normal` and the terrain's `ground_normal_xy` are the two that read a
    /// tangent-space normal map; `fluid`'s `tangent_normal` reads a full `xyz` height map of its
    /// own (a different texture family, not a material's map) and is out of this rule's scope.
    #[test]
    fn every_normal_map_sampler_reads_two_channels() {
        // The needles are built at run time so this test's own lines do not read as a
        // literal-driven rule of their own (the evidence scan's convention).
        let object_sample = ["textureSample(t_", "normal"].concat();
        let ground_fetch = ["ground_fetch(", "ground_normal"].concat();
        // The two-channel read: `…).rg` ending the expression (a `;` or a `,` after it).
        let rg = [").", "rg"].concat();
        // The object shader's material normal map: `.rg`, never `.rgb`/`.xyz`/`.rgba`.
        let object = object_source();
        let sample = object
            .split("fn perturb_normal(")
            .nth(1)
            .and_then(|s| s.split('\n').find(|l| l.contains(&object_sample)))
            .unwrap_or("");
        assert!(
            sample.contains(&rg),
            "the object's normal map is read as `{}`, not its two channels",
            sample.trim()
        );
        assert!(
            !sample.contains(&format!("{rg}b")) && !sample.contains(&format!("{rg}ba")),
            "the object's normal map is read as more than two channels: `{}`",
            sample.trim()
        );
        // And the z rebuild is the two-channel form.
        let rebuild = ["let z = sqrt(max(1.0 - dot(", "xy, xy), 0.0));"].concat();
        assert!(
            object.contains(&rebuild),
            "the object shader does not rebuild z from x and y"
        );
        // The terrain's ground normal bundle: the same `.rg` and the same z rebuild.
        let terrain = terrain_source();
        assert!(
            terrain.contains(&ground_fetch),
            "the ground's normal slice is not read"
        );
        let rebuild_ground = ["sample.", "rg * vec2<f32>(2.0) - vec2<f32>(1.0)"].concat();
        assert!(
            terrain.contains(&rebuild_ground),
            "the ground's normal slice is not read as two channels"
        );
        // No sample in any world module reads more than two channels.
        for (name, src) in [("object", object.clone()), ("terrain", terrain)] {
            for line in src.lines().filter(|l| l.contains(&object_sample)) {
                assert!(
                    line.contains(&rg),
                    "{name}: a normal map is read as `{}`, not two channels",
                    line.trim()
                );
            }
        }
    }
}
