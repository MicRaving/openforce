// SPDX-License-Identifier: GPL-3.0-or-later
//! The wind's shared state on top of the weather machine (RENDER-04): the scenario override,
//! the gust field that is a pure function of time and position, and spell gushes.
//!
//! * **The base is the weather's.** Direction and speed belong to the climate machine
//!   (`crate::weather`, RENDER-03): its per-kind wind rows blend into the `Wind` the frame
//!   carries, and the shipped cloud layer stands under them (`environment::wind()`). Nothing
//!   here owns a base wind.
//! * **The override.** A scenario's `wind` step (a harness fixture, also the spell/API seam)
//!   pins direction and speed over the machine until [`reset`], which every run's start calls.
//!   `frame_wind` folds the override over whatever base the frame has; `environment::wind()`
//!   honours it too, so the water's spectrum and the cloud deck turn with a demo's wind.
//! * **The gust field.** `gust_field(x, z, t)` is two octaves of value noise over a fixed
//!   lattice, hashed from position and time — no wall clock, no RNG. The foliage shader
//!   carries the same WGSL function (`wind_gust_at` in `shaders.rs`); this Rust twin is what
//!   the tests read. A value near `1` is the weather's own strength; the state's **gustiness**
//!   (a fraction of the field, `0..=1`) mixes it in.
//! * **The gushes.** A spell's blast (`gush`, `gush_cell`) stores an origin (renderer space),
//!   a radius and a strength, born at the caller's clock; the push swells fast and decays over
//!   [`GUSH_LINGER`]. The strength curve and the species' response live elsewhere
//!   (`environment::Wind::sway_strength`, `environment::SwingKind`) — this module is the
//!   field, not the plants.
//!
//! Everything here is deterministic: a pure function of the override, of `(position, time)`
//! and of the clock the caller hands in.

use crate::environment::Wind;
use crate::math::Vec3;
use crate::std_camera::{to_render, CELL_SIZE};
use std::sync::Mutex;

/// The hash salt of the gust field's noise, ours: any fixed u32; it only spreads the lattice.
pub const GUST_SEED: u32 = 0x5A17_B1E9;
/// World units per gust-noise lattice cell (ours): a gust crest travels about this far.
pub const GUST_CELL: f32 = 14.0;
/// Seconds per cell of the gust field's time axis (ours): a gust crest passes in a few seconds.
pub const GUST_CELL_TIME: f32 = 3.2;
/// The gustiness a run carries when nothing set one (ours): a quiet day's variation.
pub const GUSTINESS_DEFAULT: f32 = 0.35;
/// How long a gush pushes after its birth, seconds (ours): a fast swell and a longer tail.
pub const GUSH_LINGER: f32 = 2.2;

/// A scenario's wind override (RENDER-04): direction and speed pinned over the weather
/// machine's, and the gustiness the field mixes in (`0..=1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindOverride {
    pub wind: Wind,
    pub gustiness: f32,
}

impl WindOverride {
    /// The gustiness clamped into range; a non-finite reads as the default.
    pub fn gustiness_value(self) -> f32 {
        if self.gustiness.is_finite() {
            self.gustiness.clamp(0.0, 1.0)
        } else {
            GUSTINESS_DEFAULT
        }
    }
}

static OVERRIDE_WIND: Mutex<Option<WindOverride>> = Mutex::new(None);

/// Pin the wind over the weather machine (a scenario's `wind` step). A non-finite direction
/// or speed is refused. The override stands until [`reset`].
pub fn set_wind_override(wind: Wind, gustiness: f32) {
    if !wind.direction.iter().all(|d| d.is_finite()) || !wind.speed.is_finite() {
        return;
    }
    let direction = wind.direction;
    let len = (direction[0] * direction[0] + direction[1] * direction[1]).sqrt();
    let wind = Wind {
        direction: if len > f32::EPSILON {
            [direction[0] / len, direction[1] / len]
        } else {
            [0.0, 1.0]
        },
        speed: wind.speed.max(0.0),
    };
    *OVERRIDE_WIND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some(WindOverride { wind, gustiness });
}

/// The override a scenario pinned, if any.
pub fn override_wind() -> Option<WindOverride> {
    OVERRIDE_WIND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .copied()
}

/// Drop every override: the weather machine's wind stands again and every gush is forgotten.
/// A scenario run's start calls this, so the previous run's state cannot leak.
pub fn reset() {
    *OVERRIDE_WIND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    if let Ok(mut gushes) = GUSHES.lock() {
        gushes.clear();
    }
    if let Ok(mut peak) = PROBE_PEAK.lock() {
        *peak = 0.0;
    }
    crate::wind_schedule::set_override(None);
}

/// The frame's wind: the override when one stands, else `base` — the weather machine's blend
/// (`weather::Profile.mix().wind`), or the shipped cloud layer where the sky is off. Returns
/// the row the shader's `Frame.wind` carries, in RENDER-03-12's packing — direction (x, z),
/// the gust strength `0..=1` (`Wind::sway_strength` of the effective wind), the speed — and
/// the gustiness beside it.
pub fn frame_wind(base: Wind) -> ([f32; 4], f32) {
    match override_wind() {
        Some(over) => {
            let wind = over.wind;
            (
                [
                    wind.direction[0],
                    wind.direction[1],
                    wind.sway_strength(),
                    wind.speed,
                ],
                over.gustiness_value(),
            )
        }
        None => (
            [
                base.direction[0],
                base.direction[1],
                base.sway_strength(),
                base.speed,
            ],
            GUSTINESS_DEFAULT,
        ),
    }
}

/// A u32 hash rounds (a xorshift-multiply mixer): both the Rust field and the shader's run the
/// same three rounds, bitwise.
fn hash(x: u32) -> u32 {
    let mut h = x;
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    h
}

/// One lattice sample at integer coordinates, `0..=1`: the mixed hash's low 24 bits over
/// `2^24 - 1`. The salt goes into the first mix so no axis pair shares a pattern.
fn sample(i: u32, j: u32, k: u32) -> f32 {
    let first = hash(i.wrapping_add(GUST_SEED));
    let second = hash(j ^ 0x9E37_79B9);
    let mixed = hash(first.wrapping_add(second) ^ hash(k));
    (mixed & 0x00FF_FFFF) as f32 / 16_777_215.0
}

/// The value-noise interpolation weight `f f (3 - 2 f)`, `0..=1` in, `0..=1` out.
fn fade(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The lattice the coordinates wrap into: a huge world position cannot run the hash off the
/// low-bit end. 2^20 cells along every axis, wrapping when a map keeps going.
const LATTICE: i64 = 1 << 20;

/// One value-noise octave at the float lattice `(px, pz, pt)`: the eight surrounding samples,
/// smoothly mixed (the hash fades with `fade`).
fn octave(px: f32, pz: f32, pt: f32) -> f32 {
    let xi = px.floor() as i64;
    let zi = pz.floor() as i64;
    let ti = pt.floor() as i64;
    let fx = fade(px - px.floor());
    let fz = fade(pz - pz.floor());
    let ft = fade(pt - pt.floor());
    let at = |di: i64, dj: i64, dk: i64| -> f32 {
        sample(
            xi.wrapping_add(di).rem_euclid(LATTICE) as u32,
            zi.wrapping_add(dj).rem_euclid(LATTICE) as u32,
            ti.wrapping_add(dk).rem_euclid(LATTICE) as u32,
        )
    };
    let west = at(0, 0, 0) + (at(1, 0, 0) - at(0, 0, 0)) * fx;
    let east = at(0, 1, 0) + (at(1, 1, 0) - at(0, 1, 0)) * fx;
    let north = west + (east - west) * fz;
    let high_west = at(0, 0, 1) + (at(1, 0, 1) - at(0, 0, 1)) * fx;
    let high_east = at(0, 1, 1) + (at(1, 1, 1) - at(0, 1, 1)) * fx;
    let high_north = high_west + (high_east - high_west) * fz;
    north + (high_north - north) * ft
}

/// The gust field at renderer-space ground position `(x, z)` and clock `t` (seconds), or
/// "still air" for a non-finite position; values `0..=2` with a mean near 1 (the weather's own
/// strength). Pure: the same algorithm runs bitwise in the shader, so the leaves and the
/// water read one field.
pub fn gust_field(x: f32, z: f32, t: f32) -> f32 {
    if !(x.is_finite() && z.is_finite()) {
        return 1.0;
    }
    let t = if t.is_finite() { t.max(0.0) } else { 0.0 };
    let px = x / GUST_CELL;
    let pz = z / GUST_CELL;
    let pt = t / GUST_CELL_TIME;
    // Two octaves, the second sharpened: the low one carries the storm's whole sweep, the high
    // one the tremble, mixed 2:1.
    let base = octave(px, pz, pt);
    let detail = octave((px + 0.31) * 2.1, (pz + 0.63) * 2.1, (pt + 0.17) * 2.1);
    ((base * 0.65 + detail * 0.35) * 2.05).clamp(0.35, 1.9)
}

/// One spell gush: foliage within `radius` of the origin (renderer space) is pushed outward,
/// harder the greater the strength. Everything about a frame's push is a pure function of the
/// clock passed in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gush {
    /// The origin, renderer space xz (the push is around the vertical axis; height is unused).
    pub origin: [f32; 2],
    pub radius: f32,
    pub strength: f32,
    /// The clock the gush was born at, seconds. `None` until the first frame that reads the
    /// field stamps it (the renderer's own clock, so a caller may stay vague about it).
    pub birth: Option<f32>,
}

impl Gush {
    /// The push's growing and decaying envelope `0..=1` at clock `now`: a fast rise (a tenth
    /// of the linger), then an eased decay over the rest of [`GUSH_LINGER`].
    pub fn envelope(self, now: f32) -> f32 {
        match self.birth {
            Some(birth) => {
                let age = (now - birth).clamp(0.0, GUSH_LINGER);
                if age >= GUSH_LINGER {
                    return 0.0;
                }
                let rise = (age / (GUSH_LINGER * 0.1)).min(1.0);
                let fall = 1.0 - age / GUSH_LINGER;
                (rise * rise * fall * fall).clamp(0.0, 1.0)
            }
            None => 0.0,
        }
    }

    /// The push at ground point `at` (renderer space xz): a unit vector away from the blast's
    /// centre and its scalar weight `0..=1`, the bell over the radius times the envelope.
    /// `(0, 0)`, `0` outside the radius or before the gush swells.
    pub fn push(self, at: [f32; 2], now: f32) -> ([f32; 2], f32) {
        let envelope = self.envelope(now);
        if envelope <= 0.0 {
            return ([0.0, 0.0], 0.0);
        }
        let d = [at[0] - self.origin[0], at[1] - self.origin[1]];
        let dist = (d[0] * d[0] + d[1] * d[1]).sqrt();
        let reach = self.radius.max(0.01);
        if dist >= reach {
            return ([0.0, 0.0], 0.0);
        }
        // A smooth bell over the radius: a plant at the centre takes the full push.
        let k = 1.0 - dist / reach;
        let bell = k * k * (3.0 - 2.0 * k);
        let dir = if dist > 1e-4 {
            [d[0] / dist, d[1] / dist]
        } else {
            // Dead centre: push along +x (still outward, still deterministic; the shader's own
            // fallback reads the frame's wind, this one needs no state).
            [1.0, 0.0]
        };
        (dir, bell * envelope)
    }
}

static GUSHES: Mutex<Vec<Gush>> = Mutex::new(Vec::new());

// A live window's own thread holds the gushes its app makes until the frame they belong to is
// handed to the render half (FOG-01's rule for frame state): pushed straight into [`GUSHES`],
// one could reach the frame still drawing, a frame early, and be born at its clock.
thread_local! {
    static ORDERS: std::cell::RefCell<Option<Vec<Gush>>> = const { std::cell::RefCell::new(None) };
}

/// Hold this thread's gushes for [`take_orders`] (`true`), or let them take effect at once again.
pub(crate) fn defer_orders(on: bool) {
    ORDERS.with(|orders| *orders.borrow_mut() = on.then(Vec::new));
}

/// The gushes made on this thread since the last call, while [`defer_orders`] holds them.
pub(crate) fn take_orders() -> Vec<Gush> {
    ORDERS.with(|orders| {
        orders
            .borrow_mut()
            .as_mut()
            .map_or_else(Vec::new, std::mem::take)
    })
}

/// Put gushes on the list the frames read; the list keeps the newest [`GUSH_MAX`].
pub(crate) fn admit(new: Vec<Gush>) {
    if new.is_empty() {
        return;
    }
    let mut gushes = GUSHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    gushes.extend(new);
    if gushes.len() > GUSH_MAX {
        let cursor = gushes.len() - GUSH_MAX;
        gushes.drain(..cursor);
    }
}
/// How many gushes the table keeps (ours, RENDER-04): the oldest drops out past it.
const GUSH_MAX: usize = 32;

/// A spell gush at renderer-space `origin` (RENDER-04). A radius of 0 or less, a non-finite, or
/// a push stronger than 4 is refused. The list keeps the newest [`GUSH_MAX`] and expiry sweeps
/// happen when a frame reads the field.
pub fn gush(origin: Vec3, radius: f32, strength: f32, now: Option<f32>) {
    let radius = radius.is_finite().then_some(radius).filter(|r| *r > 0.0);
    let strength = strength
        .is_finite()
        .then(|| strength.clamp(0.0, 4.0).abs())
        .filter(|s| *s > 0.0);
    if let (Some(radius), Some(strength)) = (radius, strength) {
        let gush = Gush {
            origin: [origin.x, origin.z],
            radius,
            strength,
            birth: now,
        };
        let now_due = ORDERS.with(|orders| match orders.borrow_mut().as_mut() {
            Some(held) => {
                held.push(gush);
                None
            }
            None => Some(gush),
        });
        if let Some(gush) = now_due {
            admit(vec![gush]);
        }
    }
}

/// A gush at a map cell (the scenario's `gush` step and the shock wave): the cell's game-space
/// centre turned into renderer space and handed to [`gush`]. The vertical stays the ground's
/// own. `radius` is in **cells**, like the origin and a spell's `Params[4]`, and is scaled by
/// `CELL_SIZE` into the renderer's world units the push is tested in (gush25).
pub fn gush_cell(x: f32, y: f32, radius: f32, strength: f32, now: Option<f32>) {
    if !(x.is_finite() && y.is_finite()) {
        return;
    }
    gush(
        to_render(Vec3::new(x * CELL_SIZE, y * CELL_SIZE, 0.0)),
        radius * CELL_SIZE,
        strength,
        now,
    );
}

/// The reach of a plant's push at full hinge, world units (the shader's `0.36`: 1.2x the
/// strongest species' amplitude).
pub const GUSH_PLANT_PUSH: f32 = 0.36;
/// The offset, in cells east of a blast's centre, the probe `render.gush_push` samples at.
pub const GUSH_PROBE_CELLS: f32 = 8.0;

/// The push the plant shader gives a plant at full hinge whose root stands at renderer-space
/// `at`, from a frame's gush rows `(origin x, origin z, radius, weight)` - the CPU twin of the
/// vertex shader's loop (the pushes summed, then capped), in world units. For the probe and the
/// tests.
pub fn plant_push(rows: &[[f32; 4]], at: [f32; 2]) -> f32 {
    let mut sum = [0.0f32; 2];
    for row in rows {
        let [ox, oz, radius, weight] = *row;
        if radius <= 0.0 || weight <= 0.0 {
            continue;
        }
        let d = [at[0] - ox, at[1] - oz];
        let dist = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if dist >= radius {
            continue;
        }
        let k = 1.0 - dist / radius;
        let bell = k * k * (3.0 - 2.0 * k);
        let out = if dist > 1e-4 {
            [d[0] / dist, d[1] / dist]
        } else {
            [1.0, 0.0]
        };
        sum[0] += out[0] * bell * weight * GUSH_PLANT_PUSH;
        sum[1] += out[1] * bell * weight * GUSH_PLANT_PUSH;
    }
    (sum[0] * sum[0] + sum[1] * sum[1])
        .sqrt()
        .min(GUSH_PLANT_PUSH)
}

/// The greatest plant push [`GUSH_PROBE_CELLS`] cells east of a drawn blast's centre since the
/// last [`reset`], world units.
static PROBE_PEAK: Mutex<f32> = Mutex::new(0.0);

/// Bend a plant's vertex by `angle` radians at the crown, turning it about the plant's base round
/// the horizontal axis across `axis`: the CPU twin of the shader's `bend_about` (RENDER-04
/// section 15). `p` is mesh space, (x, z) its ground offset from the root, y its height. A ring
/// of vertices at one height turns rigidly, so the mesh leans instead of stretching.
pub fn bend_vertex(p: [f32; 3], axis: [f32; 2], angle: f32, _height: f32) -> [f32; 3] {
    let across = [-axis[1], axis[0]];
    let along = p[0] * axis[0] + p[2] * axis[1];
    let sideways = p[0] * across[0] + p[2] * across[1];
    if axis[0] * axis[0] + axis[1] * axis[1] < 0.25 || angle.abs() < 1e-5 {
        return p;
    }
    let (s, c) = angle.sin_cos();
    let along2 = along * c + p[1] * s;
    let up2 = -along * s + p[1] * c;
    [
        axis[0] * along2 + across[0] * sideways,
        up2,
        axis[1] * along2 + across[1] * sideways,
    ]
}

/// The sway's pre-fix displacement, the measure's "before" (rounds 40..45): every vertex moved
/// along the wind by its own height's share (`(y/height)^1.6`) of the crown's travel - a shear,
/// so two neighbouring vertices moved by different amounts and their edge stretched.
pub fn shear_vertex(p: [f32; 3], dir: [f32; 2], travel: f32, height: f32) -> [f32; 3] {
    let crown = (p[1] / height.max(0.5)).clamp(0.0, 1.0);
    let bend = crown.powf(1.6);
    [
        p[0] + dir[0] * travel * bend,
        p[1],
        p[2] + dir[1] * travel * bend,
    ]
}

/// The frame's gush rows, as the renderer uploads them: raises the probe's peak.
pub(crate) fn note_frame_gushes(rows: &[[f32; 4]]) {
    let peak = rows
        .iter()
        .filter(|r| r[2] > 0.0 && r[3] > 0.0)
        .map(|r| plant_push(rows, [r[0] + GUSH_PROBE_CELLS * CELL_SIZE, r[1]]))
        .fold(0.0f32, f32::max);
    let mut held = PROBE_PEAK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *held = held.max(peak);
}

/// See [`PROBE_PEAK`]'s doc: the probe `render.gush_push`.
pub fn gush_probe_peak() -> f32 {
    *PROBE_PEAK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The gushes alive at clock `now`, oldest first. Expired ones ([`GUSH_LINGER`] past their
/// birth) are dropped here; unnamed births (never stamped) are stamped at `now` on first read,
/// so a caller may hand the clock at first draw.
pub fn gushes_active(now: f32) -> Vec<Gush> {
    let mut list = GUSHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    list.retain(|g| match g.birth {
        Some(birth) => now >= birth && now - birth < GUSH_LINGER,
        None => true,
    });
    // Stamp unnamed births so the next frame's sweep owns a real age.
    let mut stamped = false;
    let alive: Vec<Gush> = list
        .iter()
        .map(|g| {
            if g.birth.is_none() {
                stamped = true;
                Gush {
                    birth: Some(now),
                    ..*g
                }
            } else {
                *g
            }
        })
        .collect();
    if stamped {
        *list = alive.clone();
    }
    alive
}

/// The number of gushes currently on the list, alive or not (a test convenience).
pub fn gush_count() -> usize {
    GUSHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .len()
}

/// The state's test lock: the override and the gush list are process-global, and the tests
/// that read `environment::wind()` or `State::mix` (which compare against the shipped
/// weather's own values) take the same lock, so this module's tests cannot set an override
/// under them.
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::expect_used)]
mod tests {
    use super::*;

    // The state statics are process-global: every test here sets and resets around itself and
    // holds the crate's TEST_LOCK (in `super`), so a test that reads the shipped weather
    // (`environment.rs`'s, `weather.rs`'s) cannot see an override land under it.

    const CALM: Wind = Wind {
        direction: [0.0, 1.0],
        speed: 6.0,
    };

    /// Without an override the frame's wind is the base given — the weather machine's blend or
    /// the shipped cloud layer; nothing here owns a default wind.
    #[test]
    fn without_an_override_the_frame_takes_the_base() {
        let _lock = TEST_LOCK.lock().unwrap();
        reset();
        let (row, gustiness) = frame_wind(CALM);
        assert!(
            (row[0] - 0.0).abs() < 1e-5 && (row[1] - 1.0).abs() < 1e-5,
            "{row:?}"
        );
        assert!((row[2] - CALM.sway_strength()).abs() < 1e-5, "{row:?}");
        assert!((row[3] - 6.0).abs() < 1e-5, "{row:?}");
        assert!((gustiness - GUSTINESS_DEFAULT).abs() < 1e-5);
        reset();
    }

    /// The override pins direction and speed over the base and clamps the gustiness.
    #[test]
    fn the_override_stands_over_the_base() {
        let _lock = TEST_LOCK.lock().unwrap();
        reset();
        set_wind_override(
            Wind {
                direction: [3.0, 0.0],
                speed: 30.0,
            },
            1.7,
        );
        let (row, gustiness) = frame_wind(CALM);
        assert!(
            (row[0] - 1.0).abs() < 1e-5 && row[1].abs() < 1e-5,
            "{row:?}"
        );
        assert!((row[3] - 30.0).abs() < 1e-5, "{row:?}");
        assert!((gustiness - 1.0).abs() < 1e-5, "{gustiness}");
        assert!(override_wind().is_some());
        reset();
        assert!(override_wind().is_none());
        let (row, _) = frame_wind(CALM);
        assert!((row[1] - 1.0).abs() < 1e-5, "{row:?}");
    }

    /// A non-finite or zero-length direction is refused, and a negative speed clamps to calm.
    #[test]
    fn bad_overrides_are_refused() {
        let _lock = TEST_LOCK.lock().unwrap();
        reset();
        set_wind_override(
            Wind {
                direction: [f32::NAN, 1.0],
                speed: 6.0,
            },
            0.3,
        );
        assert!(override_wind().is_none(), "a NaN direction is refused");
        set_wind_override(
            Wind {
                direction: [0.0, 0.0],
                speed: -4.0,
            },
            0.3,
        );
        let over = override_wind().expect("a zero direction falls back, not refuses");
        assert!((over.wind.direction[1] - 1.0).abs() < 1e-5, "{over:?}");
        assert!((over.wind.speed - 0.0).abs() < 1e-5, "{over:?}");
        reset();
    }

    /// The gust field is a pure function of `(position, time)`, stays in range and moves with
    /// both.
    #[test]
    fn the_gust_field_is_deterministic_and_moves() {
        for (x, z, t) in [(0.0, 0.0, 0.0), (12.0, -5.0, 3.0), (-140.5, 220.25, 61.5)] {
            let a = gust_field(x, z, t);
            let b = gust_field(x, z, t);
            assert!((a - b).abs() < f32::EPSILON * 4.0, "({x},{z},{t})");
            assert!(
                (0.3..=1.9).contains(&a),
                "({x},{z},{t}) gives {a}, out of range"
            );
            assert!(
                (a - gust_field(x + GUST_CELL, z, t)).abs() > 1e-4
                    || (a - gust_field(x, z + GUST_CELL, t)).abs() > 1e-4,
                "the field does not move with the position"
            );
        }
        let a = gust_field(0.0, 0.0, 0.0);
        let later = gust_field(0.0, 0.0, GUST_CELL_TIME * 3.0);
        assert!(a != later, "{a} does not move over {GUST_CELL_TIME} * 3 s");
    }

    /// A gush pushes outward, weighs to the bell over the radius and fades with the envelope.
    #[test]
    fn a_gush_pushes_outward_and_fades() {
        let at = [3.0, 4.0];
        let mid = Gush {
            origin: [0.0, 0.0],
            radius: 10.0,
            strength: 1.0,
            birth: Some(0.0),
        };
        let (dir, mid_value) = mid.push(at, GUSH_LINGER * 0.1);
        assert!(mid_value > 0.0 && mid_value <= 1.0, "{mid_value}");
        // Outward: towards the plant.
        let along = (dir[0] * 3.0 + dir[1] * 4.0) / 5.0;
        assert!((along - 1.0).abs() < 1e-5, "{dir:?}");
        // The tail is over before the linger ends.
        assert!(
            mid.push(at, GUSH_LINGER).1 == 0.0,
            "no push after the linger"
        );
        // The bell over the radius: half-way from the centre (dist 7.5, radius 10) reads
        // k = 0.25 and k k (3 - 2 k) = 0.15625, which next to the centre's k = 0.5 (bell 0.5)
        // is exactly 0.3125 of it.
        let (half_dir, half_value) = mid.push([4.5, 6.0], GUSH_LINGER * 0.1);
        assert!(
            (half_value - mid_value * 0.3125).abs() < 1e-4,
            "{half_value}"
        );
        let half_along = (half_dir[0] * 4.5 + half_dir[1] * 6.0) / 7.5;
        assert!((half_along - 1.0).abs() < 1e-5, "{half_dir:?}");
        let void = mid.push([30.0, 40.0], GUSH_LINGER * 0.1);
        assert_eq!(void, ([0.0, 0.0], 0.0), "beyond the radius no push, no dir");
    }

    /// A cell gush's radius is in cells (gush25): a plant 8 cells from a 10-cell blast is pushed
    /// (11.2 world units of 14), one 10.1 cells out is not.
    #[test]
    fn a_cell_gush_reaches_its_radius_in_cells() {
        let _lock = TEST_LOCK.lock().unwrap();
        reset();
        gush_cell(100.0, 100.0, 10.0, 1.0, Some(0.0));
        let live = gushes_active(GUSH_LINGER * 0.1);
        let g = live.first().copied().unwrap();
        assert!((g.radius - 10.0 * CELL_SIZE).abs() < 1e-4, "{}", g.radius);
        let weight = g.strength * g.envelope(GUSH_LINGER * 0.1);
        let rows = [[g.origin[0], g.origin[1], g.radius, weight]];
        let at = |cells: f32| [g.origin[0] + cells * CELL_SIZE, g.origin[1]];
        assert!(plant_push(&rows, at(8.0)) > 0.01);
        assert!(g.push(at(8.0), GUSH_LINGER * 0.1).1 > 0.0);
        assert_eq!(plant_push(&rows, at(10.1)), 0.0);
        // The probe's peak is the push 8 cells out, and reset forgets it.
        assert_eq!(gush_probe_peak(), 0.0);
        note_frame_gushes(&rows);
        assert!((gush_probe_peak() - plant_push(&rows, at(8.0))).abs() < 1e-6);
        reset();
        assert_eq!(gush_probe_peak(), 0.0);
    }

    /// A gush's list survives a hail: it caps at [`GUSH_MAX`] and sweeps on read.
    #[test]
    fn the_gush_list_stays_bounded() {
        let _lock = TEST_LOCK.lock().unwrap();
        reset();
        for i in 0..(GUSH_MAX * 3) {
            gush(
                Vec3::new(i as f32, 0.0, 0.0),
                1.0 + i as f32,
                1.0,
                Some(0.0),
            );
        }
        assert!(gush_count() <= GUSH_MAX, "{}", gush_count());
        reset();
    }

    /// An unnamed birth is stamped at first read, so the same clock always sees the same age
    /// and the sweep keeps the stamped value.
    #[test]
    fn an_unnamed_birth_stamps_at_first_read() {
        let _lock = TEST_LOCK.lock().unwrap();
        reset();
        gush(Vec3::new(0.0, 0.0, 0.0), 4.0, 1.0, None);
        let first = gushes_active(12.0);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].birth, Some(12.0), "stamped at the first read");
        assert_eq!(first[0].envelope(12.0), 0.0, "newly born, not yet swelling");
        // A moment later it is swelling, on the stamp the first read gave it.
        let second = gushes_active(12.5);
        assert_eq!(second[0].birth, Some(12.0), "the stamp survives");
        assert!(second[0].envelope(12.5) > 0.0);
        // And it dies GUSH_LINGER past its birth.
        let late = gushes_active(12.0 + GUSH_LINGER + 0.001);
        assert!(late.is_empty());
        reset();
    }

    #[test]
    fn the_sway_bends_a_tree_and_does_not_stretch_it() {
        // The owner's finding (round 30): heavy wind stretched the trees' polygons. The old rule
        // moved every vertex along the wind by its own height's share of the crown's travel, so
        // an edge spanning two heights changed length by the difference; the bend turns each
        // height about the plant's base instead. Measure a tree-like mesh's longest edge change
        // (a tapered trunk and a crown, rings joined up and around) at the strongest gust.
        let height = 9.0f32;
        let rings = 18;
        let around = 6;
        let mut mesh: Vec<[f32; 3]> = Vec::new();
        for r in 0..=rings {
            let y = height * r as f32 / rings as f32;
            // A trunk a fifteenth of the height wide, opening into a crown a seventh.
            let radius = if y < 0.35 * height {
                0.12
            } else {
                0.12 + 1.1 * ((y - 0.35 * height) / (0.65 * height))
            };
            for k in 0..around {
                let a = std::f32::consts::TAU * k as f32 / around as f32;
                mesh.push([radius * a.cos(), y, radius * a.sin()]);
            }
        }
        let index = |r: usize, k: usize| r * around + k % around;
        let mut edges: Vec<(usize, usize)> = Vec::new();
        for r in 0..rings {
            for k in 0..around {
                edges.push((index(r, k), index(r + 1, k)));
                edges.push((index(r, k), index(r, k + 1)));
            }
        }
        let length = |a: [f32; 3], b: [f32; 3]| {
            let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
        };
        let worst = |moved: &dyn Fn([f32; 3]) -> [f32; 3]| {
            edges
                .iter()
                .map(|(a, b)| {
                    let (a, b) = (mesh[*a], mesh[*b]);
                    let was = length(a, b);
                    let now = length(moved(a), moved(b));
                    if was > 1e-4 {
                        (now - was).abs() / was
                    } else {
                        0.0
                    }
                })
                .fold(0.0f32, f32::max)
        };
        // The strongest storm: a full gust strength, the field's crest 1.9, the Modern slope 0.1
        // (a tenth of the height) at the crown - and the same measure for the old shear, whose
        // crown travel is the same distance.
        let dir = [1.0f32, 0.0];
        let slope = 0.1f32;
        let field = 1.9f32;
        // The bend's angle at a height is the Modern slope over its power curve, at the storm's
        // strongest field - the same crown travel the table names as a distance.
        let bend = |p: [f32; 3]| {
            let crown = (p[1] / height).clamp(0.0, 1.0);
            bend_vertex(p, dir, slope * crown.powf(1.6) * field, height)
        };
        let old = |p: [f32; 3]| shear_vertex(p, dir, slope * height * field, height);
        let new_stretch = worst(&bend);
        let old_stretch = worst(&old);
        eprintln!(
            "the sway's worst edge change at a storm: {:.1}% (the old shear: {:.1}%)",
            new_stretch * 100.0,
            old_stretch * 100.0
        );
        assert!(
            new_stretch < 0.06,
            "the bend keeps every edge within a few per cent: {new_stretch} (the shear: {old_stretch})"
        );
        assert!(
            old_stretch > 0.08,
            "the old shear stretched the same mesh ({old_stretch}); the measure can see it"
        );
        // The old rule's per-cell hashes (the leaf's phase over the mesh's 0.35-unit grid, the
        // branch groups over a fifth of the plant) gave the corners of one leaf quad different
        // amounts: the tear the owner saw, far larger than the shear's. One quad at the crown,
        // 0.5 units wide, under the old flutter alone.
        let quad = [
            [0.0f32, 8.8, 0.0],
            [0.5, 8.8, 0.0],
            [0.0, 9.0, 0.0],
            [0.5, 9.0, 0.0],
        ];
        let flutter_share = 0.35f32;
        let gust = 1.0f32;
        let hash01 = |cell: [f32; 3]| {
            let d = cell[0] * 12.9898 + cell[1] * 78.233 + cell[2] * 37.719;
            (d.sin() * 43_758.547).fract().abs()
        };
        let old_flutter = |p: [f32; 3]| {
            let crown = (p[1] / height).clamp(0.0, 1.0);
            let bend = crown.powf(1.6);
            let cell = [
                (p[0] / 0.35).floor(),
                (p[1] / 0.35).floor(),
                (p[2] / 0.35).floor(),
            ];
            let phase = hash01(cell);
            let beat = (std::f32::consts::TAU * 3.0 / (0.45 + 0.8 * (1.0 - flutter_share))
                + phase * std::f32::consts::TAU)
                .sin();
            let amount = flutter_share * bend * bend * 0.2 * gust * field * 2.0;
            [
                p[0] + dir[0] * beat * amount,
                p[1],
                p[2] + dir[1] * beat * amount,
            ]
        };
        let mut tear = 0.0f32;
        for (i, a) in quad.iter().enumerate() {
            for b in quad.iter().skip(i + 1) {
                let was = length(*a, *b);
                let now = length(old_flutter(*a), old_flutter(*b));
                tear = tear.max((now - was).abs() / was);
            }
        }
        assert!(
            tear > 0.5,
            "the old per-cell phase tore a leaf quad by {tear}; the measure sees the defect"
        );
        // The sway stays visible: the crown still travels about a tenth of the tree's height,
        // and the root does not move at all.
        let crown = bend([0.0, height, 0.0]);
        let root = bend([0.12, 0.0, 0.0]);
        assert!(
            crown[0] > 0.08 * height,
            "a heavy wind still leans the crown: {}",
            crown[0]
        );
        assert!(
            crown[1] < height,
            "the crown dips as it leans (the arc, not a slide)"
        );
        assert!(
            (root[0] - 0.12).abs() < 1e-5 && root[1].abs() < 1e-6,
            "the root stays planted"
        );
        // And two vertices at one height keep their distance exactly: the rotation is rigid.
        let a = bend([0.5, 3.0, 0.0]);
        let b = bend([-0.5, 3.0, 0.0]);
        assert!(
            (length(a, b) - 1.0).abs() < 1e-5,
            "one height turns together"
        );
    }
}
