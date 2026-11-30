// SPDX-License-Identifier: GPL-3.0-or-later
//! Signal helpers for the lipsync analyser: mono conversion, resampling, a radix-2 FFT, linear
//! prediction and its spectral envelope. Plain textbook DSP; nothing here comes from the game.

use sf_audio::decode::DecodedAudio;

/// Mono samples in `[-1, 1]` at `rate` Hz.
#[derive(Clone, Debug, Default)]
pub struct Mono {
    pub rate: u32,
    pub samples: Vec<f32>,
}

impl Mono {
    /// Average the channels of a decoded clip.
    pub fn from_decoded(audio: &DecodedAudio) -> Self {
        let ch = usize::from(audio.channels.max(1));
        let frame_bytes = ch * 2;
        let mut samples = Vec::with_capacity(audio.raw.len() / frame_bytes.max(1));
        for frame in audio.raw.chunks_exact(frame_bytes) {
            let sum: f32 = frame
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)))
                .sum();
            samples.push(sum / (ch as f32 * 32768.0));
        }
        Self {
            rate: audio.sample_rate,
            samples,
        }
    }

    /// Duration in seconds.
    pub fn seconds(&self) -> f32 {
        if self.rate == 0 {
            0.0
        } else {
            self.samples.len() as f32 / self.rate as f32
        }
    }

    /// Resample to `rate` Hz: a windowed-sinc low-pass at 0.45 x the lower rate, then linear
    /// interpolation. Good enough for formant tracking; not for listening.
    pub fn resampled(&self, rate: u32) -> Self {
        if self.rate == rate || self.rate == 0 || rate == 0 {
            return self.clone();
        }
        let src = if rate < self.rate {
            low_pass(&self.samples, 0.45 * rate as f32 / self.rate as f32)
        } else {
            self.samples.clone()
        };
        let ratio = self.rate as f64 / rate as f64;
        let n = ((src.len() as f64) / ratio).floor() as usize;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let x = i as f64 * ratio;
            let j = x.floor() as usize;
            let f = (x - j as f64) as f32;
            let a = src.get(j).copied().unwrap_or(0.0);
            let b = src.get(j + 1).copied().unwrap_or(a);
            out.push(a + (b - a) * f);
        }
        Self { rate, samples: out }
    }
}

/// A windowed-sinc FIR low-pass; `cutoff` is a fraction of the sample rate (0..0.5).
pub fn low_pass(x: &[f32], cutoff: f32) -> Vec<f32> {
    const HALF: i32 = 32;
    let taps: Vec<f32> = (-HALF..=HALF)
        .map(|k| {
            let t = k as f32;
            let sinc = if k == 0 {
                2.0 * cutoff
            } else {
                (2.0 * std::f32::consts::PI * cutoff * t).sin() / (std::f32::consts::PI * t)
            };
            let w = 0.42
                + 0.5 * (std::f32::consts::PI * t / HALF as f32).cos()
                + 0.08 * (2.0 * std::f32::consts::PI * t / HALF as f32).cos();
            sinc * w
        })
        .collect();
    let gain: f32 = taps.iter().sum();
    let mut out = vec![0.0; x.len()];
    for (i, o) in out.iter_mut().enumerate() {
        let mut acc = 0.0;
        for (k, &h) in taps.iter().enumerate() {
            let j = i as i64 + k as i64 - i64::from(HALF);
            if j >= 0 {
                if let Some(&s) = x.get(j as usize) {
                    acc += s * h;
                }
            }
        }
        *o = acc / gain;
    }
    out
}

/// The Hann window of length `n`.
pub fn hann(n: usize) -> Vec<f32> {
    if n < 2 {
        return vec![1.0; n];
    }
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos())
        .collect()
}

/// In-place iterative radix-2 FFT over `(re, im)`. Lengths that are not a power of two are left
/// unchanged (callers always pass one).
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    if n < 2 || !n.is_power_of_two() || im.len() != n {
        return;
    }
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        let mut start = 0;
        while start < n {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                if let (Some(&br), Some(&bi), Some(&ar), Some(&ai)) =
                    (re.get(b), im.get(b), re.get(a), im.get(a))
                {
                    let tr = br * cr - bi * ci;
                    let ti = br * ci + bi * cr;
                    if let (Some(x), Some(y)) = (re.get_mut(b), im.get_mut(b)) {
                        *x = ar - tr;
                        *y = ai - ti;
                    }
                    if let (Some(x), Some(y)) = (re.get_mut(a), im.get_mut(a)) {
                        *x = ar + tr;
                        *y = ai + ti;
                    }
                }
                let nr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = nr;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Power spectrum (`n/2 + 1` bins) of a windowed frame zero-padded to `n` (a power of two).
pub fn power_spectrum(frame: &[f32], window: &[f32], n: usize) -> Vec<f32> {
    let mut re = vec![0.0f32; n];
    let mut im = vec![0.0f32; n];
    for ((r, &s), &w) in re.iter_mut().zip(frame).zip(window) {
        *r = s * w;
    }
    fft(&mut re, &mut im);
    re.iter()
        .zip(&im)
        .take(n / 2 + 1)
        .map(|(r, i)| r * r + i * i)
        .collect()
}

/// Linear-prediction coefficients `a[1..=order]` (with `a[0] = 1` implied) by autocorrelation
/// and Levinson-Durbin. `None` for a silent frame.
// Every index is bounded by `order`, the length of both vectors allocated here.
#[allow(clippy::indexing_slicing)]
pub fn lpc(frame: &[f32], order: usize) -> Option<Vec<f32>> {
    let n = frame.len();
    if n <= order {
        return None;
    }
    let mut r = vec![0.0f64; order + 1];
    for (lag, rv) in r.iter_mut().enumerate() {
        *rv = frame
            .iter()
            .zip(frame.iter().skip(lag))
            .map(|(&a, &b)| f64::from(a) * f64::from(b))
            .sum();
    }
    let r0 = *r.first()?;
    if r0 <= 1e-10 {
        return None;
    }
    // A touch of white-noise correction keeps the recursion stable on clipped frames.
    if let Some(r0m) = r.first_mut() {
        *r0m *= 1.0 + 1e-6;
    }
    let mut a = vec![0.0f64; order + 1];
    a[0] = 1.0;
    let mut err = r[0];
    for i in 1..=order {
        let mut acc = r[i];
        for j in 1..i {
            acc += a[j] * r[i - j];
        }
        let k = -acc / err;
        let prev = a.clone();
        for j in 1..i {
            a[j] = prev[j] + k * prev[i - j];
        }
        a[i] = k;
        err *= 1.0 - k * k;
        if err <= 0.0 {
            return None;
        }
    }
    Some(a.iter().skip(1).map(|&v| v as f32).collect())
}

/// The LPC envelope `1 / |A(e^{jw})|^2` on `points` frequencies from 0 to `rate / 2`.
pub fn lpc_envelope(a: &[f32], points: usize) -> Vec<f32> {
    (0..points)
        .map(|p| {
            let w = std::f32::consts::PI * p as f32 / (points.max(2) - 1) as f32;
            let (mut re, mut im) = (1.0f32, 0.0f32);
            for (k, &c) in a.iter().enumerate() {
                let ang = w * (k + 1) as f32;
                re += c * ang.cos();
                im -= c * ang.sin();
            }
            1.0 / (re * re + im * im).max(1e-12)
        })
        .collect()
}
