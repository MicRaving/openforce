// SPDX-License-Identifier: GPL-3.0-or-later
//! The playback front (layer 4): the sample path from a decoded cue to a sink.
//!
//! `docs/ARCHITECTURE.md` §2 puts decode at layer 2 and playback at layer 4, in this crate.
//! This module is the layer-4 half: it takes the PCM the decoder produced ([`DecodedAudio`],
//! interleaved `i16`) and produces the interleaved `i16` a [`Sink`](crate::sink::Sink) is
//! handed, at that sink's own [`OutputFormat`].
//!
//! # The sample-path guarantee
//!
//! When the sink's format equals the cue's decoded format and no position is given, [`render`]
//! returns the decoder's samples **unchanged** — no resampling, no gain, no trimming, not even a
//! rounding step. That is the property the device path and the capture both rely on, and
//! `tests/playback.rs` asserts it by byte equality against `decode`. Every other case is a
//! *stated* conversion, and the [`RenderReport`] names which ones ran:
//!
//! | conversion | when | rule |
//! |---|---|---|
//! | `remixed` | sink channels ≠ decoded channels | [`map_channels`] — mono↔stereo, and beyond two channels the first two are the pair and the rest are zero |
//! | `positioned` | a [`Source`] and a [`Listener`] are both given | [`PositionalRule`] — ours, see below |
//! | `resampled` | sink rate ≠ decoded rate | linear interpolation |
//!
//! # The positional rule: two endpoints are the engine's data, the shape is OURS
//!
//! The original's 3D audio model (Miles Sound System's `Mss32.dll`) is **not recovered**: the
//! engine shipped Miles' 3D provider DLLs (`game_data\unpacked\miles\{Mssa3d,mssds3d,mssdx7,
//! Msseax,msssoft}.m3d`), so the curve depended on whichever provider the machine selected, and
//! no parameter set is in the knowledge base. `docs/PARITY.md` §4 accepts the 3D model as a
//! stated approximation (E-18), and the rewrite records the same refusal
//! (`rewrite\docs\plan\P08_audio_runtime.md` §2.3 R2: "Spatialisation constants are rewrite
//! policy, **not** Miles reference distance / rolloff / pan law").
//!
//! **What the engine's own shipped data does fix** (`script\DrwSound.lua`, a GPL release of the
//! shipped scripts): every Drw cue carries `Volume`, `FallOffMin` and `FallOffMax`, with the
//! script's own defaults `FallOffMin = 15`, `FallOffMax = 100`, `Volume = 1`
//! (`DrwSound.lua:978-982`). Those three numbers are the **endpoints** of the rule and are
//! established data, not invented — see [`crate::spatial`]. `SndSystemInit.lua:511-516` adds a
//! named override: when `iCamStd == 1` (the standard camera) every Drw sound uses
//! `FallOffMin = 10`, `FallOffMax = 70` regardless of its own values.
//!
//! **What is OURS** is the *shape* between the endpoints and the pan law. The rule here is
//! written down and owned by this project:
//!
//! * **attenuation** is the chosen [`Rolloff`] shape (`ref_distance` = the cue's `FallOffMin`,
//!   `max_distance` = its `FallOffMax`), scaled by the cue's `volume`, zero at or beyond
//!   `max_distance` and monotone non-increasing in distance;
//! * **pan** is the source direction projected onto the listener's right vector,
//!   `pan = dot(normalize(source - listener), right)`, clamped to `[-1, 1]`, where
//!   `right = normalize(up × forward)` (the project's space is left-handed, so facing `+Z` with
//!   up `+Y` puts right at `+X`);
//! * the pair is applied with a **constant-power** law: `left = gain·√((1−pan)/2)`,
//!   `right = gain·√((1+pan)/2)`.
//!
//! It is deliberately simple and monotone (nearer is louder, right of the listener is louder on
//! the right), so a reviewer can check it by reading it. No retail fidelity is claimed for it,
//! and the shape is the one thing that would change if the engine's curve were recovered.
//!
//! # Where a position comes from
//!
//! The game world carries integer grid cells (`sf_game::Cell`, x/y; the height is the grid's) and no
//! listener pose. The playback front therefore takes the **source** position and the **listener**
//! pose from the caller (the `audio.play`/`audio.capture` commands marshal them, and may take the
//! source from a figure's cell). What the engine actually used for either is not recovered.

use sf_core::error::{Error, ErrorKind, R};

use crate::decode::{self, DecodedAudio};

/// The largest interleaved buffer any conversion will build, so a crafted rate or a damaged
/// payload cannot drive an allocation without bound (`AGENTS.md`, rule "No panics on input").
pub const MAX_OUT_FRAMES: usize = 1 << 28;

/// The shape a sink (or a capture) is fed at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputFormat {
    /// Samples per second.
    pub sample_rate: u32,
    /// Interleaved channel count.
    pub channels: u16,
}

impl OutputFormat {
    /// A validated shape. A zero rate or a channel count outside `1..=32` is refused rather than
    /// carried into an allocation.
    pub fn new(sample_rate: u32, channels: u16) -> R<Self> {
        if sample_rate == 0 || sample_rate > 384_000 {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "output format: sample rate {sample_rate} is outside 1..=384000"
            )));
        }
        if channels == 0 || channels > 32 {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "output format: {channels} channels is outside 1..=32"
            )));
        }
        Ok(Self {
            sample_rate,
            channels,
        })
    }

    /// The shape a decoded payload already has.
    pub fn of(audio: &DecodedAudio) -> R<Self> {
        Self::new(audio.sample_rate, audio.channels)
    }

    /// `44100 Hz, 2 ch`, for a report.
    pub fn label(&self) -> String {
        format!("{} Hz, {} ch", self.sample_rate, self.channels)
    }
}

/// A point in the audio front's own space. Units are the caller's; the rule is scale-free apart
/// from `ref_distance` and `max_distance`, which the caller sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    /// True when every component is finite; a NaN or an infinity is refused before it reaches a
    /// comparison or a cast.
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }

    fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    /// The unit vector, or `None` when the vector is zero or not finite.
    fn normalized(self) -> Option<Self> {
        let len = self.length();
        if !len.is_finite() || len <= 0.0 {
            return None;
        }
        Some(Self::new(self.x / len, self.y / len, self.z / len))
    }
}

/// A listener pose: where the ears are and which way they face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

impl Listener {
    /// A pose from a position, a facing and an up vector. The forward and up vectors are
    /// normalised here; a zero or non-finite vector is refused rather than silently treated as
    /// forward.
    pub fn new(position: Vec3, forward: Vec3, up: Vec3) -> R<Self> {
        if !position.is_finite() || !forward.is_finite() || !up.is_finite() {
            return Err(Error::new(ErrorKind::Schema)
                .context("listener: position, forward and up must all be finite"));
        }
        let forward = forward
            .normalized()
            .ok_or_else(|| Error::new(ErrorKind::Schema).context("listener: forward is zero"))?;
        let up = up
            .normalized()
            .ok_or_else(|| Error::new(ErrorKind::Schema).context("listener: up is zero"))?;
        Ok(Self {
            position,
            forward,
            up,
        })
    }

    /// The listener's right vector: `normalize(up × forward)`.
    ///
    /// This project's space is **left-handed** (`sf-core`'s math), so facing `+Z` with up `+Y`
    /// puts right at `+X` — the convention `right = normalize(up × forward)` produces, and the
    /// one the pan sign is defined against. `None` when forward and up are parallel, in which
    /// case pan is reported as 0 rather than guessed.
    pub fn right(&self) -> Option<Vec3> {
        self.up.cross(self.forward).normalized()
    }
}

/// A positioned source.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub position: Vec3,
}

impl Source {
    pub fn new(position: Vec3) -> R<Self> {
        if !position.is_finite() {
            return Err(Error::new(ErrorKind::Schema).context("source: position must be finite"));
        }
        Ok(Self { position })
    }
}

/// The attenuation shape between `ref_distance` and `max_distance`. **OURS**, not the engine's:
/// the original's curve is not recovered (see the module docs and `docs/PARITY.md` §4 / E-18).
/// Both shapes are monotone non-increasing in distance, bounded below by `0` at or beyond
/// `max_distance`, and agree at the endpoints, so the choice cannot make a cue louder as it moves
/// away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rolloff {
    /// `gain = 1 / (1 + d / ref_distance)` inside `max_distance`, `0` at or beyond it. The rule
    /// this project has shipped since Wave M; the default.
    #[default]
    InverseDistance,
    /// The "fade distance" reading of the Miles API the engine links
    /// (`AIL_set_3D_sample_n_rolloff` / `GetMasterFadeDistance`, `rewrite\docs\plan\
    /// P08_audio_runtime.md` §3.5): full volume inside `ref_distance`, a straight line to `0` at
    /// `max_distance`. Offered as the labelled alternative, not as a parity claim.
    LinearFade,
    /// The **measured** curve of the middleware's own software positional provider
    /// (`msssoft.m3d`, "Miles Fast 2D Positional Audio"), the fallback of the engine's four
    /// provider choices: its per-sample update is at module RVA 0x00001A50 and the ramp at RVA
    /// 0x00001AFA..0x00001B3F, executed under an x87 harness because the branch polarity could
    /// not be read (`..\rewrite\build_reports\ig20k_IG20K_REPORT.md` §2.5). Unity up to the
    /// maximum, an inverse-distance law anchored there, `rolloff = 1.0` (the shipped value):
    ///
    /// ```text
    /// effective_max = max(max_distance, 1e-4)
    /// gain = 1                       , distance <= effective_max
    /// gain = effective_max / distance, distance >  effective_max
    /// ```
    ///
    /// The cue's `ref_distance` (its `FallOffMin`) is not part of this curve. The measured
    /// samples (`max=25`: `d=5 -> 1`, `d=25 -> 1`, `d=30 -> 0.8333`, `d=100 -> 0.25`) are the
    /// test `miles_software_samples_hold`. Offered, not the default: the engine prefers the
    /// hardware providers (EAX/DS3D), whose attenuation is delegated to the OS and is not
    /// recovered, so this is one of the providers, not "the" game's curve.
    MilesSoftware,
}

impl Rolloff {
    /// The shape's value at `distance`, in `[0, 1]`, before the cue's `volume` is applied.
    /// Monotone non-increasing in `distance` for the variants that do not silence below the
    /// reference distance.
    fn shape(&self, distance: f32, ref_distance: f32, max_distance: f32) -> f32 {
        match self {
            Rolloff::InverseDistance => {
                if distance >= max_distance {
                    0.0
                } else {
                    (1.0 / (1.0 + distance / ref_distance)).clamp(0.0, 1.0)
                }
            }
            Rolloff::LinearFade => {
                if distance <= ref_distance {
                    1.0
                } else {
                    ((max_distance - distance) / (max_distance - ref_distance)).clamp(0.0, 1.0)
                }
            }
            // The measured middleware law (see the variant's doc).
            Rolloff::MilesSoftware => {
                let effective_max = max_distance.max(1.0e-4);
                (effective_max / distance.max(effective_max)).clamp(0.0, 1.0)
            }
        }
    }
}

/// The attenuation/pan rule, and its parameters. See the module docs: the endpoints are the
/// engine's own cue data ([`crate::spatial::CueSpatial`]); the shape is **ours**.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionalRule {
    /// The cue's `FallOffMin`: the distance at which the attenuation starts to fall away.
    pub ref_distance: f32,
    /// The cue's `FallOffMax`: at or beyond this distance the source is silent.
    pub max_distance: f32,
    /// The cue's `Volume`: a per-cue gain multiplier (the shipped data carries values above `1`,
    /// e.g. `object_colosseum_cheers` has `Volume = 3`). `1.0` is no change.
    pub volume: f32,
    /// The attenuation shape — see [`Rolloff`].
    pub rolloff: Rolloff,
}

impl Default for PositionalRule {
    fn default() -> Self {
        Self {
            ref_distance: 1.0,
            max_distance: 4096.0,
            volume: 1.0,
            rolloff: Rolloff::InverseDistance,
        }
    }
}

impl PositionalRule {
    /// A rule with explicit endpoints, no volume change, and the default shape. Both distances
    /// must be positive and finite; `max_distance` must exceed `ref_distance`.
    pub fn new(ref_distance: f32, max_distance: f32) -> R<Self> {
        Self::with_volume(ref_distance, max_distance, 1.0)
    }

    /// A rule with a per-cue `volume` (the engine's `DrwSound.lua` `Volume` field).
    pub fn with_volume(ref_distance: f32, max_distance: f32, volume: f32) -> R<Self> {
        Self::shaped(ref_distance, max_distance, volume, Rolloff::default())
    }

    /// A rule with an explicit shape as well. This is the one constructor a reviewer must read to
    /// see every parameter of the rule.
    pub fn shaped(ref_distance: f32, max_distance: f32, volume: f32, rolloff: Rolloff) -> R<Self> {
        if !ref_distance.is_finite() || ref_distance <= 0.0 {
            return Err(Error::new(ErrorKind::Schema)
                .context("positional rule: ref_distance must be positive and finite"));
        }
        if !max_distance.is_finite() || max_distance <= ref_distance {
            return Err(Error::new(ErrorKind::Schema)
                .context("positional rule: max_distance must exceed ref_distance"));
        }
        if !volume.is_finite() || volume < 0.0 {
            return Err(Error::new(ErrorKind::Schema)
                .context("positional rule: volume must be finite and non-negative"));
        }
        Ok(Self {
            ref_distance,
            max_distance,
            volume,
            rolloff,
        })
    }

    /// The `(gain, pan)` pair this rule gives a source, before the constant-power split. `gain`
    /// lies in `[0, volume]` and is monotone non-increasing in distance; for the shapes that end
    /// at the maximum it is exactly `0` at or beyond `max_distance`.
    pub fn gains(&self, listener: &Listener, source: &Source) -> (f32, f32) {
        let delta = source.position.sub(listener.position);
        let distance = delta.length();
        if !distance.is_finite() {
            return (0.0, 0.0);
        }
        let scaled = self
            .rolloff
            .shape(distance, self.ref_distance, self.max_distance)
            * self.volume;
        let gain = if scaled.is_finite() {
            scaled.max(0.0)
        } else {
            0.0
        };
        let pan = match (delta.normalized(), listener.right()) {
            (Some(direction), Some(right)) => direction.dot(right).clamp(-1.0, 1.0),
            _ => 0.0,
        };
        (gain, pan)
    }
}

/// What a render did, so a report never has to guess whether the samples are the decode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderReport {
    /// The shape the cue decoded at.
    pub decoded_format: OutputFormat,
    /// The frame count the decoder reported.
    pub decoded_frames: u64,
    /// The frame count this render produced.
    pub frames: u64,
    /// The attenuation applied (`1.0` when nothing was positioned). Carries the cue's `volume`
    /// when a positioned render used a [`crate::spatial::CueSpatial`]-derived rule.
    pub gain: f32,
    /// Pan applied, `-1` left … `+1` right (`0.0` when nothing was positioned).
    pub pan: f32,
    /// A [`Source`] and a [`Listener`] were both supplied.
    pub positioned: bool,
    /// The channel count changed.
    pub remixed: bool,
    /// The sample rate changed.
    pub resampled: bool,
    /// The decoder's frame count and the PCM length disagree — recorded, never hidden.
    pub pcm_frame_mismatch: bool,
}

impl RenderReport {
    /// True when the samples handed on are the decoder's own, byte for byte.
    pub fn is_exact(&self) -> bool {
        !self.positioned
            && !self.remixed
            && !self.resampled
            && !self.pcm_frame_mismatch
            && self.frames == self.decoded_frames
    }
}

/// The interleaved samples a render produced, with the report of how.
#[derive(Clone, Debug)]
pub struct RenderedAudio {
    pub format: OutputFormat,
    pub samples: Vec<i16>,
    pub report: RenderReport,
}

/// What [`render`] should do: the target shape, an optional source and listener, and the rule.
pub struct RenderOptions<'a> {
    pub format: OutputFormat,
    pub source: Option<&'a Source>,
    pub listener: Option<&'a Listener>,
    pub rule: PositionalRule,
}

impl<'a> RenderOptions<'a> {
    /// Render to `format` with no position: the plain playback/capture path.
    pub fn plain(format: OutputFormat) -> Self {
        Self {
            format,
            source: None,
            listener: None,
            rule: PositionalRule::default(),
        }
    }
}

/// The decoder's interleaved `i16` samples.
///
/// `DecodedAudio::raw` is little-endian interleaved `i16`; this is a read of it, not a
/// conversion, so `samples_i16(&a)` and the bytes of `a.raw` agree bit for bit.
pub fn samples_i16(audio: &DecodedAudio) -> Vec<i16> {
    audio
        .raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
        .collect()
}

/// Render a decoded cue to a sink's format, applying the stated conversions in the module docs.
pub fn render(audio: &DecodedAudio, options: &RenderOptions<'_>) -> R<RenderedAudio> {
    let out = OutputFormat::new(options.format.sample_rate, options.format.channels)?;
    let decoded_format = OutputFormat::of(audio)?;
    let in_channels = usize::from(audio.channels);
    let out_channels = usize::from(out.channels);
    let samples = samples_i16(audio);
    let decoded_frames = audio.frames;
    let pcm_frames = u64::try_from(samples.len() / in_channels).unwrap_or(u64::MAX);
    let pcm_frame_mismatch = pcm_frames != decoded_frames;

    let (gain, pan) = match (options.source, options.listener) {
        (Some(source), Some(listener)) => options.rule.gains(listener, source),
        _ => (1.0, 0.0),
    };
    let positioned = options.source.is_some() && options.listener.is_some();

    // Channel stage first, then position on the final pair, then rate: each step is the one the
    // report names, and each is a no-op when its condition does not hold.
    let remixed = in_channels != out_channels;
    let mut current = if remixed {
        map_channels(&samples, in_channels, out_channels)?
    } else {
        samples
    };

    if positioned {
        apply_position(&mut current, out_channels, gain, pan);
    }

    let resampled = decoded_format.sample_rate != out.sample_rate;
    if resampled {
        current = resample(
            &current,
            out_channels,
            decoded_format.sample_rate,
            out.sample_rate,
        )?;
    }

    let frames = u64::try_from(current.len() / out_channels).unwrap_or(u64::MAX);
    Ok(RenderedAudio {
        format: out,
        samples: current,
        report: RenderReport {
            decoded_format,
            decoded_frames,
            frames,
            gain,
            pan,
            positioned,
            remixed,
            resampled,
            pcm_frame_mismatch,
        },
    })
}

/// Our channel rule, stated: the first two input channels are the pair (a mono input is its own
/// pair); a mono output is the mean of the pair; channels beyond the second in a wider output are
/// zero. The corpus is mono and stereo only.
fn map_channels(samples: &[i16], in_channels: usize, out_channels: usize) -> R<Vec<i16>> {
    if in_channels == 0 || out_channels == 0 {
        return Err(Error::new(ErrorKind::Internal).context("audio: a zero channel count"));
    }
    if in_channels == out_channels {
        return Ok(samples.to_vec());
    }
    let frames = samples.len() / in_channels;
    if frames > MAX_OUT_FRAMES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "audio: {frames} frames exceed the {MAX_OUT_FRAMES} bound"
        )));
    }
    let mut out = Vec::with_capacity(frames.saturating_mul(out_channels));
    for frame in 0..frames {
        let base = frame.saturating_mul(in_channels);
        let left = samples.get(base).copied().unwrap_or(0);
        let right = if in_channels >= 2 {
            samples.get(base.saturating_add(1)).copied().unwrap_or(left)
        } else {
            left
        };
        for channel in 0..out_channels {
            let value = match channel {
                0 if out_channels == 1 => {
                    i16::try_from((i32::from(left) + i32::from(right)) / 2).unwrap_or(0)
                }
                0 => left,
                1 => right,
                _ => 0,
            };
            out.push(value);
        }
    }
    Ok(out)
}

/// Apply the constant-power split to the first pair of an already-mapped buffer.
fn apply_position(samples: &mut [i16], channels: usize, gain: f32, pan: f32) {
    if channels == 0 {
        return;
    }
    let left = ((1.0 - pan).max(0.0) * 0.5).sqrt() * gain;
    let right = ((1.0 + pan).max(0.0) * 0.5).sqrt() * gain;
    let frames = samples.len() / channels;
    for frame in 0..frames {
        let base = frame.saturating_mul(channels);
        if let Some(sample) = samples.get_mut(base) {
            *sample = scale(*sample, left);
        }
        if channels >= 2 {
            if let Some(sample) = samples.get_mut(base.saturating_add(1)) {
                *sample = scale(*sample, right);
            }
        }
    }
}

/// One sample scaled by a finite gain, clamped to the `i16` range.
fn scale(sample: i16, gain: f32) -> i16 {
    if !gain.is_finite() {
        return 0;
    }
    clamp_i16(f64::from(sample) * f64::from(gain))
}

/// A finite `f64` rounded and clamped into `i16`.
fn clamp_i16(value: f64) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    if value >= f64::from(i16::MAX) {
        i16::MAX
    } else if value <= f64::from(i16::MIN) {
        i16::MIN
    } else {
        value.round() as i16
    }
}

/// Linear-interpolation resampling, our stated rule when the sink's rate differs from the cue's.
fn resample(samples: &[i16], channels: usize, in_rate: u32, out_rate: u32) -> R<Vec<i16>> {
    if in_rate == out_rate {
        return Ok(samples.to_vec());
    }
    if channels == 0 || in_rate == 0 || out_rate == 0 {
        return Err(Error::new(ErrorKind::Internal)
            .context("audio: resample with a zero rate or channel count"));
    }
    let in_frames = samples.len() / channels;
    let wanted = (in_frames as f64) * (f64::from(out_rate) / f64::from(in_rate));
    if !wanted.is_finite() || wanted < 0.0 {
        return Err(
            Error::new(ErrorKind::Limit).context("audio: resample produced no finite length")
        );
    }
    let out_frames = wanted.round() as usize;
    if out_frames > MAX_OUT_FRAMES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "audio: resample would build {out_frames} frames, over the {MAX_OUT_FRAMES} bound"
        )));
    }
    let step = f64::from(in_rate) / f64::from(out_rate);
    let last = in_frames.saturating_sub(1);
    let mut out = Vec::with_capacity(out_frames.saturating_mul(channels));
    for index in 0..out_frames {
        let position = index as f64 * step;
        let base = position.floor();
        let frac = position - base;
        let i0 = base as usize;
        let i1 = i0.saturating_add(1).min(last);
        for channel in 0..channels {
            let a = f64::from(
                samples
                    .get(i0.saturating_mul(channels).saturating_add(channel))
                    .copied()
                    .unwrap_or(0),
            );
            let b = f64::from(
                samples
                    .get(i1.saturating_mul(channels).saturating_add(channel))
                    .copied()
                    .unwrap_or(0),
            );
            out.push(clamp_i16(a + (b - a) * frac));
        }
    }
    Ok(out)
}

/// Read a cue from a file and decode it. **The one decoder entry point of the playback front**:
/// `audio.play` and `audio.capture` both call this, so a capture cannot come from a second
/// decoder (`docs/AGENT_SURFACE.md` §3, "no second API").
///
/// A missing file is refused with its name; a payload the decoder refuses carries the decoder's
/// own reason.
pub fn load_cue(path: &std::path::Path) -> R<DecodedAudio> {
    let meta = std::fs::metadata(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("cue {}", path.display()))
            .context(e.to_string())
    })?;
    if !meta.is_file() {
        return Err(
            Error::new(ErrorKind::Schema).context(format!("cue {} is not a file", path.display()))
        );
    }
    if meta.len() > MAX_CUE_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "cue {} is {} bytes; the maximum is {MAX_CUE_BYTES}",
            path.display(),
            meta.len()
        )));
    }
    let bytes = std::fs::read(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read cue {}", path.display()))
            .context(e.to_string())
    })?;
    decode::decode(&bytes).map_err(|e| e.context(format!("cue {}", path.display())))
}

/// The largest cue file the playback front will read into memory.
pub const MAX_CUE_BYTES: u64 = 512 * 1024 * 1024;

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// A stereo ramp at a stated shape, as a `DecodedAudio` (the shape the decoder returns).
    fn ramp(frames: usize, rate: u32, channels: u16) -> DecodedAudio {
        let mut raw = Vec::with_capacity(frames * usize::from(channels) * 2);
        for frame in 0..frames {
            for channel in 0..usize::from(channels) {
                let value = i16::try_from((frame * 7 + channel * 3) % 2000).unwrap_or(0);
                raw.extend_from_slice(&value.to_le_bytes());
            }
        }
        DecodedAudio {
            format: decode::AudioFormat::Wav,
            sample_rate: rate,
            channels,
            frames: frames as u64,
            skipped_bytes: 0,
            raw,
        }
    }

    #[test]
    fn an_unpositioned_matching_render_is_the_decode_byte_for_byte() {
        let audio = ramp(64, 44_100, 2);
        let format = OutputFormat::of(&audio).unwrap();
        let rendered = render(&audio, &RenderOptions::plain(format)).unwrap();
        assert_eq!(rendered.samples, samples_i16(&audio));
        assert!(rendered.report.is_exact());
        assert_eq!(rendered.report.frames, 64);
        assert!(!rendered.report.positioned);
        assert!(!rendered.report.remixed);
        assert!(!rendered.report.resampled);
    }

    #[test]
    fn a_right_of_the_listener_source_pans_right_and_a_far_one_is_quieter() {
        // Facing +Z, up +Y => right = normalize(forward × up) = +X.
        let listener = Listener::new(
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 0.0),
        )
        .unwrap();
        let rule = PositionalRule::default();
        let near = Source::new(Vec3::new(1.0, 0.0, 0.0)).unwrap();
        let (gain_near, pan_near) = rule.gains(&listener, &near);
        assert!(pan_near > 0.9, "a source to +X pans right: {pan_near}");
        assert!(gain_near > 0.4 && gain_near < 0.6, "1/(1+1): {gain_near}");
        let far = Source::new(Vec3::new(64.0, 0.0, 0.0)).unwrap();
        let (gain_far, _) = rule.gains(&listener, &far);
        assert!(gain_far < gain_near, "{gain_far} < {gain_near}");
        let beyond = Source::new(Vec3::new(4096.0, 0.0, 0.0)).unwrap();
        assert_eq!(rule.gains(&listener, &beyond).0, 0.0);
    }

    #[test]
    fn a_mono_cue_becomes_a_stereo_pair_and_a_mono_sink_is_the_mean() {
        let audio = ramp(8, 44_100, 1);
        let up = render(
            &audio,
            &RenderOptions::plain(OutputFormat::new(44_100, 2).unwrap()),
        )
        .unwrap();
        assert!(up.report.remixed);
        assert_eq!(up.samples.len(), 16);
        for frame in 0..8 {
            assert_eq!(up.samples[frame * 2], up.samples[frame * 2 + 1]);
        }
        let down = render(
            &audio,
            &RenderOptions::plain(OutputFormat::new(44_100, 1).unwrap()),
        )
        .unwrap();
        assert_eq!(down.samples.len(), 8);
    }

    #[test]
    fn a_changed_rate_is_stated_and_a_changed_shape_is_refused_when_absurd() {
        let audio = ramp(441, 44_100, 1);
        let out = render(
            &audio,
            &RenderOptions::plain(OutputFormat::new(22_050, 1).unwrap()),
        )
        .unwrap();
        assert!(out.report.resampled);
        assert_eq!(out.report.frames, 221); // 441 * 22050/44100 rounded
        assert!(OutputFormat::new(0, 2).is_err());
        assert!(OutputFormat::new(44_100, 0).is_err());
    }

    #[test]
    fn a_listener_with_a_zero_forward_is_refused() {
        assert!(Listener::new(
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0)
        )
        .is_err());
        assert!(Source::new(Vec3::new(f32::NAN, 0.0, 0.0)).is_err());
    }

    /// The middleware's own software 3-D curve, at the samples its x87 probe measured
    /// (`ig20k_IG20K_REPORT.md` §2.5): unity up to the maximum, `max / distance` beyond.
    #[test]
    fn miles_software_samples_hold() {
        let rule = PositionalRule::shaped(2.0, 25.0, 1.0, Rolloff::MilesSoftware).unwrap();
        let at = |d: f32| rule.rolloff.shape(d, rule.ref_distance, rule.max_distance);
        assert_eq!(at(5.0), 1.0);
        assert_eq!(at(24.9999), 1.0);
        assert_eq!(at(25.0), 1.0);
        assert!((at(30.0) - 25.0 / 30.0).abs() < 1e-6, "{}", at(30.0));
        assert!((at(100.0) - 0.25).abs() < 1e-6);
        // A second measured pair, max = 2: 2 / 10.
        let r2 = PositionalRule::shaped(1.0, 2.0, 1.0, Rolloff::MilesSoftware).unwrap();
        assert!((r2.rolloff.shape(10.0, 1.0, 2.0) - 0.2).abs() < 1e-6);
        // The curve falls (weakly) with distance and never exceeds 1.
        let near = at(26.0);
        let far = at(260.0);
        assert!(near > far && far > 0.0);
        assert!(at(0.0) <= 1.0);
    }
}
