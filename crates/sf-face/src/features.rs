// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-frame acoustic features of a speech clip (FACE-01-03): level, band energies, voicing,
//! zero crossings and the first two formants. All constants here are ours.

use crate::dsp::{hann, lpc, lpc_envelope, power_spectrum, Mono};

/// The rate the analyser works at: enough for fricative energy up to 8 kHz.
pub const ANALYSIS_RATE: u32 = 16_000;
/// Hop between frames, seconds (100 frames a second).
pub const HOP_SECONDS: f32 = 0.010;
/// Analysis window, samples at [`ANALYSIS_RATE`] (25 ms).
pub const WINDOW: usize = 400;
/// FFT size for the band energies.
pub const FFT: usize = 512;
/// LPC order for the formant envelope at 16 kHz.
pub const LPC_ORDER: usize = 18;

/// Band edges in Hz: low (voicing, F1), mid (F2), high (sibilant), top (s/f noise).
pub const BANDS: [(f32, f32); 4] = [
    (100.0, 900.0),
    (900.0, 2500.0),
    (2500.0, 5000.0),
    (5000.0, 8000.0),
];

/// One analysis frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// Level in dB full scale.
    pub level_db: f32,
    /// Energy share of each of [`BANDS`] (sums to <= 1).
    pub band_share: [f32; 4],
    /// Spectral centroid in Hz.
    pub centroid: f32,
    /// Zero crossings per sample.
    pub zcr: f32,
    /// Normalised autocorrelation peak in the pitch range (0..1).
    pub periodicity: f32,
    /// First and second formant in Hz (0 when not found).
    pub f1: f32,
    pub f2: f32,
}

/// The frames of a clip, 100 per second.
pub fn frames(mono: &Mono) -> Vec<Frame> {
    let x = mono.resampled(ANALYSIS_RATE);
    let hop = (HOP_SECONDS * ANALYSIS_RATE as f32) as usize;
    let window = hann(WINDOW);
    let count = x.samples.len().div_ceil(hop);
    let mut out = Vec::with_capacity(count);
    let mut buf = vec![0.0f32; WINDOW];
    let mut pre = vec![0.0f32; WINDOW];
    for i in 0..count {
        let centre = i * hop;
        let start = centre as i64 - (WINDOW / 2) as i64;
        for (k, b) in buf.iter_mut().enumerate() {
            let j = start + k as i64;
            *b = if j < 0 {
                0.0
            } else {
                x.samples.get(j as usize).copied().unwrap_or(0.0)
            };
        }
        out.push(frame(&buf, &mut pre, &window));
    }
    out
}

fn frame(buf: &[f32], pre: &mut [f32], window: &[f32]) -> Frame {
    let ms = buf.iter().map(|s| s * s).sum::<f32>() / buf.len().max(1) as f32;
    let level_db = 10.0 * (ms + 1e-10).log10();
    let spec = power_spectrum(buf, window, FFT);
    let bin_hz = ANALYSIS_RATE as f32 / FFT as f32;
    let total: f32 = spec.iter().skip(1).sum::<f32>().max(1e-12);
    let mut band_share = [0.0f32; 4];
    for (share, (lo, hi)) in band_share.iter_mut().zip(BANDS) {
        let e: f32 = spec
            .iter()
            .enumerate()
            .filter(|(b, _)| {
                let f = *b as f32 * bin_hz;
                f >= lo && f < hi
            })
            .map(|(_, p)| p)
            .sum();
        *share = e / total;
    }
    let centroid = spec
        .iter()
        .enumerate()
        .skip(1)
        .map(|(b, p)| b as f32 * bin_hz * p)
        .sum::<f32>()
        / total;
    let zcr = buf
        .windows(2)
        .filter(|w| matches!(w, [a, b] if (*a >= 0.0) != (*b >= 0.0)))
        .count() as f32
        / buf.len().max(1) as f32;
    let periodicity = periodicity(buf);
    // Formants from the pre-emphasised, windowed frame.
    let mut prev = 0.0f32;
    for ((p, &s), &w) in pre.iter_mut().zip(buf).zip(window) {
        *p = (s - 0.97 * prev) * w;
        prev = s;
    }
    let (f1, f2) = match lpc(pre, LPC_ORDER) {
        Some(a) => formants(&lpc_envelope(&a, 257)),
        None => (0.0, 0.0),
    };
    Frame {
        level_db,
        band_share,
        centroid,
        zcr,
        periodicity,
        f1,
        f2,
    }
}

/// The normalised autocorrelation peak over pitch lags 70..400 Hz.
fn periodicity(buf: &[f32]) -> f32 {
    let r0: f32 = buf.iter().map(|s| s * s).sum();
    if r0 <= 1e-9 {
        return 0.0;
    }
    let min_lag = (ANALYSIS_RATE / 400) as usize;
    let max_lag = (ANALYSIS_RATE / 70) as usize;
    let mut best = 0.0f32;
    for lag in min_lag..=max_lag.min(buf.len().saturating_sub(1)) {
        let mut num = 0.0f32;
        let mut e1 = 0.0f32;
        let mut e2 = 0.0f32;
        for (a, b) in buf.iter().zip(buf.iter().skip(lag)) {
            num += a * b;
            e1 += a * a;
            e2 += b * b;
        }
        let r = num / (e1 * e2).sqrt().max(1e-9);
        best = best.max(r);
    }
    best
}

/// F1 and F2 from an LPC envelope over 0..8 kHz: F1 is the first peak in 250..1000 Hz that is
/// at least a tenth of the strongest peak there (a back vowel's F2 can outweigh its F1, and a
/// weak ripple below F1 is no formant); F2 the next such peak at least 200 Hz above, to 2900 Hz.
fn formants(env: &[f32]) -> (f32, f32) {
    let hz = |i: usize| i as f32 * (ANALYSIS_RATE as f32 / 2.0) / (env.len().max(2) - 1) as f32;
    let peaks: Vec<(f32, f32)> = env
        .windows(3)
        .enumerate()
        .filter_map(|(i, w)| match w {
            [a, b, c] if b > a && b >= c => Some((hz(i + 1), *b)),
            _ => None,
        })
        .collect();
    let first_significant = |lo: f32, hi: f32| {
        let max = peaks
            .iter()
            .filter(|(f, _)| *f >= lo && *f <= hi)
            .fold(0.0f32, |m, p| m.max(p.1));
        peaks
            .iter()
            .find(|(f, a)| *f >= lo && *f <= hi && *a >= 0.1 * max)
            .map_or(0.0, |p| p.0)
    };
    let f1 = first_significant(250.0, 1000.0);
    let f2 = if f1 > 0.0 {
        first_significant((f1 + 200.0).max(600.0), 2900.0)
    } else {
        0.0
    };
    (f1, f2)
}
