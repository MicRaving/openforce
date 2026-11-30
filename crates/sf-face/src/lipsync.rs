// SPDX-License-Identifier: GPL-3.0-or-later
//! Speech audio to a lipsync track (FACE-01-03, FACE-02-04): frame features, a class per frame,
//! cleaned-up segments, articulation targets, coarticulation smoothing, and the 50 Hz track.
//!
//! The audio alone names the coarse visemes FACE-01 knew (eleven). The line's text, aligned over
//! the frames, names all eighteen [`Class`]es (FACE-02-04), and version 3 stores those plus a
//! per-segment stress and three prosody channels; the shape curves are made at load
//! ([`crate::synth`]).
//!
//! Every threshold and target here is **ours** (the original game has no lipsync; its faces do
//! not move). They are tuned by eye on shipped voice lines and listed in FACE-01-03.

use crate::align::{self, Aligned};
use crate::dsp::Mono;
use crate::features::{frames, Frame, HOP_SECONDS};
use crate::g2p::{self, Token};
use crate::track::{Channel, Class, LipTrack, Segment, Viseme, LOUDNESS_ID};

/// Bumped whenever the analysis changes its output, so the converter re-runs. 2: text-guided
/// alignment (WP-F4). 3: the eighteen classes, per-segment stress and the three prosody channels
/// of track v3 (FACE-02-04).
pub const ANALYZER_VERSION: u16 = 3;
/// The rate tracks are written at.
pub const TRACK_RATE: u16 = 50;

/// Articulation targets of a viseme: jaw, wide, round, close, tuck.
pub fn targets(v: Viseme) -> [f32; 5] {
    match v {
        Viseme::Rest => [0.0, 0.0, 0.0, 0.0, 0.0],
        Viseme::Mbp => [0.0, 0.0, 0.0, 1.0, 0.0],
        Viseme::Fv => [0.12, 0.1, 0.0, 0.0, 1.0],
        Viseme::Sz => [0.12, 0.45, 0.0, 0.0, 0.0],
        Viseme::Sh => [0.15, 0.0, 0.65, 0.0, 0.0],
        Viseme::Aa => [0.85, 0.15, 0.0, 0.0, 0.0],
        Viseme::Eh => [0.5, 0.45, 0.0, 0.0, 0.0],
        Viseme::Iy => [0.22, 0.8, 0.0, 0.0, 0.0],
        Viseme::Oh => [0.6, 0.0, 0.65, 0.0, 0.0],
        Viseme::Uw => [0.2, 0.0, 1.0, 0.0, 0.0],
        Viseme::Dn => [0.3, 0.15, 0.0, 0.0, 0.0],
    }
}

/// The level statistics of a clip that the per-frame decisions are relative to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    /// The 95th percentile of the frame level: "speaking loudly" for this clip.
    pub speech_db: f32,
    /// The 10th percentile: the clip's floor.
    pub floor_db: f32,
    /// Frames below this are silence.
    pub silence_db: f32,
}

impl Levels {
    pub fn of(frames: &[Frame]) -> Self {
        let mut l: Vec<f32> = frames.iter().map(|f| f.level_db).collect();
        l.sort_by(f32::total_cmp);
        let pick = |q: f32| -> f32 {
            if l.is_empty() {
                -100.0
            } else {
                let i = ((l.len() - 1) as f32 * q).round() as usize;
                l.get(i).copied().unwrap_or(-100.0)
            }
        };
        let speech_db = pick(0.95);
        let floor_db = pick(0.10);
        let silence_db = (speech_db - 38.0).max((floor_db + 8.0).min(speech_db - 16.0));
        Self {
            speech_db,
            floor_db,
            silence_db,
        }
    }
}

/// The speaker's vowel space: median F1 and F2 over clearly voiced loud frames, used to
/// normalise the formant thresholds (a female or child voice has higher formants).
fn vowel_medians(frames: &[Frame], levels: &Levels) -> (f32, f32) {
    let mut f1: Vec<f32> = Vec::new();
    let mut f2: Vec<f32> = Vec::new();
    for f in frames {
        if f.periodicity > 0.5 && f.level_db > levels.speech_db - 12.0 && f.f1 > 0.0 && f.f2 > 0.0 {
            f1.push(f.f1);
            f2.push(f.f2);
        }
    }
    let med = |v: &mut Vec<f32>, default: f32| {
        if v.len() < 5 {
            return default;
        }
        v.sort_by(f32::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(default)
    };
    // The defaults are a neutral adult vowel (schwa).
    (med(&mut f1, 550.0), med(&mut f2, 1500.0))
}

/// The speaker's formant scale against a neutral adult male vowel (F1 550, F2 1500 Hz): the
/// geometric mean of the two ratios, held to 0.9..1.2 (a shorter vocal tract scales every
/// formant alike; the clamp keeps a clip that is all one vowel from being normalised away).
pub fn speaker_scale(medians: (f32, f32)) -> f32 {
    ((medians.0 / 550.0) * (medians.1 / 1500.0))
        .sqrt()
        .clamp(0.9, 1.2)
}

/// The viseme of one frame, before any context. `speaker` is [`speaker_scale`].
pub fn classify(f: &Frame, levels: &Levels, speaker: f32) -> Viseme {
    if f.level_db < levels.silence_db {
        return Viseme::Rest;
    }
    let rel = f.level_db - levels.speech_db;
    let [lo, _mid, hi, top] = f.band_share;
    if hi + top > 0.55 && lo < 0.35 {
        // Fricative noise (voiced or not: a Z or V keeps some low band).
        if top > 0.3 && rel > -24.0 {
            return Viseme::Sz;
        }
        if hi > top && f.centroid < 4200.0 && rel > -24.0 {
            return Viseme::Sh;
        }
        return Viseme::Fv;
    }
    if lo > 0.85 && rel < -14.0 {
        // Nasal or voiced-stop murmur: quiet, energy only below 900 Hz.
        return Viseme::Dn;
    }
    if rel < -22.0 {
        // Weak non-fricative sound: aspiration, a burst tail, a fading consonant.
        return Viseme::Dn;
    }
    // Anything else is vocalic, voiced or breathy (a whispered vowel still has formants).
    if f.f1 <= 0.0 || f.f2 <= 0.0 {
        return Viseme::Eh;
    }
    // Normalise to an adult male's vowel space.
    let f1 = f.f1 / speaker;
    let f2 = f.f2 / speaker;
    if f1 > 680.0 {
        if f2 < 1050.0 {
            Viseme::Oh
        } else {
            Viseme::Aa
        }
    } else if f1 < 430.0 && f2 > 1850.0 {
        Viseme::Iy
    } else if f1 < 460.0 && f2 < 1050.0 {
        Viseme::Uw
    } else if f2 < 1150.0 {
        Viseme::Oh
    } else if f2 > 1700.0 {
        Viseme::Iy
    } else {
        Viseme::Eh
    }
}

/// Is the closure `start..end` (frames) labial? Three cues, two must agree: a low release burst
/// (a labial burst is diffuse and falling, alveolar and velar ones are higher), F2 rising out of
/// the closure and F2 falling into it (the labial F2 locus is low, near 800 Hz).
fn labial(f: &[Frame], start: usize, end: usize, cues_needed: u8) -> bool {
    let burst: Vec<&Frame> = f.iter().skip(end).take(3).collect();
    let centroid = burst.iter().map(|b| b.centroid).sum::<f32>() / burst.len().max(1) as f32;
    let f2_at = |i: usize| f.get(i).map_or(0.0, |x| x.f2);
    let rising = {
        let (a, b) = (f2_at(end + 1), f2_at(end + 5));
        a > 0.0 && b > a + 120.0
    };
    let falling = start >= 5 && {
        let (a, b) = (f2_at(start - 5), f2_at(start - 1));
        b > 0.0 && a > b + 120.0
    };
    u8::from(centroid < 2000.0) + u8::from(rising) + u8::from(falling) >= cues_needed
}

/// Marks stop closures inside speech (30..160 ms): runs that fell below the silence threshold
/// between two sounds, and dips at least 18 dB below the local peak (within 120 ms each way)
/// that never reach silence (a voiced closure, or one masked by reverberation), and nasal murmur
/// (voiced, quiet, energy only below 900 Hz: M or N). A labial
/// closure becomes MBP, any other one DN.
fn mark_closures(v: &mut [Viseme], f: &[Frame], levels: &Levels) {
    let n = v.len();
    let level = |i: usize| f.get(i).map_or(-100.0, |x| x.level_db);
    let murmur: Vec<bool> = f
        .iter()
        .map(|x| {
            x.periodicity > 0.3 && x.band_share[0] > 0.85 && x.level_db < levels.speech_db - 14.0
        })
        .collect();
    let dip: Vec<bool> = (0..n)
        .map(|i| {
            let lo = i.saturating_sub(12);
            let hi = (i + 12).min(n.saturating_sub(1));
            let peak_before = (lo..i).map(level).fold(-100.0f32, f32::max);
            let peak_after = (i + 1..=hi).map(level).fold(-100.0f32, f32::max);
            let l = level(i);
            l < peak_before - 18.0 && l < peak_after - 18.0
        })
        .collect();
    let mut i = 0;
    while i < n {
        let closed = |k: usize| {
            v.get(k) == Some(&Viseme::Rest)
                || dip.get(k) == Some(&true)
                || murmur.get(k) == Some(&true)
        };
        if !closed(i) {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && closed(i) {
            i += 1;
        }
        let len = i - start;
        let inside = start > 0 && i < n;
        if inside && (3..=16).contains(&len) {
            // A nasal murmur has no burst, so one transition cue is enough for it.
            let silent = (start..i).any(|k| v.get(k) == Some(&Viseme::Rest));
            let all_murmur = (start..i).all(|k| murmur.get(k) == Some(&true));
            let cues = if all_murmur && !silent { 1 } else { 2 };
            let fill = if labial(f, start, i, cues) {
                Viseme::Mbp
            } else {
                Viseme::Dn
            };
            for x in v.iter_mut().skip(start).take(len) {
                *x = fill;
            }
        }
    }
}

/// A 5-frame majority vote, then runs shorter than 3 frames merge into the longer neighbour.
/// Closures (MBP) are never voted away: a short closure is the whole point of a P.
fn clean(v: &[Viseme]) -> Vec<Viseme> {
    let n = v.len();
    let mut out: Vec<Viseme> = (0..n)
        .map(|i| {
            let here = v.get(i).copied().unwrap_or(Viseme::Rest);
            if here == Viseme::Mbp {
                return here;
            }
            let mut counts = [0u8; 11];
            for j in i.saturating_sub(2)..(i + 3).min(n) {
                if let Some(c) = v.get(j).and_then(|x| counts.get_mut(*x as usize)) {
                    *c += 1;
                }
            }
            let best = counts
                .iter()
                .enumerate()
                .max_by_key(|(k, c)| (**c, *k == here as usize))
                .map_or(0, |(k, _)| k);
            Viseme::from_id(best as u8).unwrap_or(here)
        })
        .collect();
    let mut segs = runs(&out);
    for k in 0..segs.len() {
        let Some(&(start, len, vis)) = segs.get(k) else {
            continue;
        };
        if len >= 3 || vis == Viseme::Mbp {
            continue;
        }
        let before = k.checked_sub(1).and_then(|p| segs.get(p)).copied();
        let after = segs.get(k + 1).copied();
        let into = match (before, after) {
            (Some(b), Some(a)) => Some(if b.1 >= a.1 { b.2 } else { a.2 }),
            (Some(b), None) => Some(b.2),
            (None, Some(a)) => Some(a.2),
            (None, None) => None,
        };
        if let Some(into) = into {
            for x in out.iter_mut().skip(start).take(len) {
                *x = into;
            }
            if let Some(s) = segs.get_mut(k) {
                s.2 = into;
            }
        }
    }
    out
}

/// `(start, len, value)` runs.
fn runs<T: Copy + PartialEq>(v: &[T]) -> Vec<(usize, usize, T)> {
    let mut out: Vec<(usize, usize, T)> = Vec::new();
    for (i, &x) in v.iter().enumerate() {
        match out.last_mut() {
            Some(last) if last.2 == x => last.1 += 1,
            _ => out.push((i, 1, x)),
        }
    }
    out
}

/// Zero-phase exponential smoothing: forward then backward with time constant `tau` seconds at
/// the analysis hop. The backward pass is what makes the mouth anticipate the next sound.
fn smooth(x: &mut [f32], tau: f32) {
    let a = 1.0 - (-HOP_SECONDS / tau).exp();
    let mut y = x.first().copied().unwrap_or(0.0);
    for v in x.iter_mut() {
        y += a * (*v - y);
        *v = y;
    }
    let mut y = x.last().copied().unwrap_or(0.0);
    for v in x.iter_mut().rev() {
        y += a * (*v - y);
        *v = y;
    }
}

/// The full analysis result: per-frame features and visemes at 100 Hz, and the track.
pub struct Analysis {
    pub frames: Vec<Frame>,
    pub levels: Levels,
    /// The coarse mouth classes of FACE-01 (the audio-only path's eleven).
    pub visemes: Vec<Viseme>,
    /// The eighteen fine classes: the coarse ones, with the aligned text's own class over the
    /// frames it owns (FACE-02-04).
    pub classes: Vec<Class>,
    pub track: LipTrack,
    /// The expected sounds of the line's text and where they were found in the clip; `None`
    /// when no text was given, it was empty, or it did not fit the audio.
    pub text: Option<TextAlignment>,
}

/// The text-guided part of an [`Analysis`] (FACE-01-12).
pub struct TextAlignment {
    pub tokens: Vec<Token>,
    pub aligned: Aligned,
}

/// Analyse a mono clip from the audio alone.
pub fn analyse(mono: &Mono, source_hash: u64) -> Analysis {
    analyse_with_text(mono, source_hash, None)
}

/// Analyse a mono clip, guided by the line's text when it is given and fits the audio (WP-F4):
/// the text says where the closures and the rounded vowels are, the audio says when.
pub fn analyse_with_text(mono: &Mono, source_hash: u64, text: Option<&str>) -> Analysis {
    let fr = frames(mono);
    let levels = Levels::of(&fr);
    let speaker = speaker_scale(vowel_medians(&fr, &levels));
    let mut vis: Vec<Viseme> = fr.iter().map(|f| classify(f, &levels, speaker)).collect();
    mark_closures(&mut vis, &fr, &levels);
    let text = text.and_then(|t| {
        let tokens = g2p::tokens(t);
        let aligned = align::align(&tokens, &fr, &levels, speaker)?;
        (aligned.sound_cost <= align::MAX_SOUND_COST).then_some(TextAlignment { tokens, aligned })
    });
    if let Some(t) = &text {
        align::apply(&mut vis, &fr, &levels, &t.tokens, &t.aligned);
    }
    let vis = clean(&vis);

    let n = fr.len();
    let mut ch: [Vec<f32>; 6] = std::array::from_fn(|_| vec![0.0f32; n]);
    let mut loud = vec![0.0f32; n];
    for (i, (f, v)) in fr.iter().zip(&vis).enumerate() {
        let t = targets(*v);
        let rel = f.level_db - levels.speech_db;
        let l = ((rel + 25.0) / 25.0).clamp(0.0, 1.0);
        if let Some(x) = loud.get_mut(i) {
            *x = l;
        }
        let mut jaw = t[0];
        if matches!(
            v,
            Viseme::Aa | Viseme::Eh | Viseme::Iy | Viseme::Oh | Viseme::Uw
        ) && f.f1 > 0.0
        {
            let f1 = f.f1 / speaker;
            let continuous = ((f1 - 300.0) / 500.0).clamp(0.0, 1.0);
            jaw = 0.5 * jaw + 0.5 * continuous;
        }
        jaw *= 0.55 + 0.45 * l;
        let vals = [jaw, t[1], t[2], t[3], t[4], l];
        for (c, val) in ch.iter_mut().zip(vals) {
            if let Some(slot) = c.get_mut(i) {
                *slot = val;
            }
        }
    }
    // Coarticulation: jaw and lips move with ~40 ms lag both ways; closures snap a bit faster.
    let taus = [0.040, 0.050, 0.055, 0.025, 0.030, 0.080];
    let raw_close = ch[3].clone();
    for (c, tau) in ch.iter_mut().zip(taus) {
        smooth(c, tau);
    }
    // A closure must actually close: the smoothed press is at least the raw one, and the jaw
    // gives way to it.
    let emphasis_slow = {
        let mut s = ch[5].clone();
        smooth(&mut s, 0.6);
        s
    };
    for i in 0..n {
        let close = ch[3]
            .get(i)
            .copied()
            .unwrap_or(0.0)
            .max(raw_close.get(i).copied().unwrap_or(0.0));
        if let Some(c) = ch[3].get_mut(i) {
            *c = close;
        }
        if let Some(j) = ch[0].get_mut(i) {
            *j *= 1.0 - close;
        }
        if let (Some(e), Some(s)) = (ch[5].get_mut(i), emphasis_slow.get(i)) {
            *e = ((*e - s) * 3.0).clamp(0.0, 1.0);
        }
    }

    // The fine classes: the audio-only coarse ones, then the aligned text's own class over the
    // frames the alignment gave each sound (FACE-02-04).
    let mut classes: Vec<Class> = vis.iter().map(|v| Class::from(*v)).collect();
    if let Some(t) = &text {
        for (tok, &(a, b)) in t.tokens.iter().zip(&t.aligned.spans) {
            if let Token::Phone(p) = tok {
                for c in classes.iter_mut().take(b.min(n)).skip(a) {
                    *c = p.class;
                }
            }
        }
    }

    // Down to the track rate: three prosody channels - the jaw from F1 and loudness, the
    // emphasis, and the loudness itself (FACE-02-04).
    let step = ((1.0 / HOP_SECONDS) as usize / usize::from(TRACK_RATE)).max(1);
    let out_frames = n.div_ceil(step);
    let downsample = |c: &[f32]| -> Vec<f32> {
        (0..out_frames)
            .map(|o| {
                let w = c.get(o * step..((o + 1) * step).min(n)).unwrap_or(&[]);
                if w.is_empty() {
                    0.0
                } else {
                    w.iter().sum::<f32>() / w.len() as f32
                }
            })
            .collect()
    };
    let jaw_out = downsample(&ch[0]);
    let emphasis_out = downsample(&ch[5]);
    let loud_out = downsample(&loud);
    let mut values = Vec::with_capacity(out_frames * 3);
    let quantise = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    for o in 0..out_frames {
        values.push(quantise(jaw_out.get(o).copied().unwrap_or(0.0)));
        values.push(quantise(emphasis_out.get(o).copied().unwrap_or(0.0)));
        values.push(quantise(loud_out.get(o).copied().unwrap_or(0.0)));
    }
    // Stress (ours): a segment is primary when it is within 5 dB of the line's loud speech,
    // secondary within 12 dB, otherwise unstressed.
    let stress_of = |a: usize, b: usize| -> u8 {
        let w = loud.get(a..b.min(n)).unwrap_or(&[]);
        if w.is_empty() {
            return 0;
        }
        let m = w.iter().sum::<f32>() / w.len() as f32;
        if m >= 0.8 {
            2
        } else if m >= 0.5 {
            1
        } else {
            0
        }
    };
    let segments = runs(&classes)
        .into_iter()
        .filter(|r| r.2 != Class::Rest)
        .map(|(start, len, class)| {
            let s = (start / step) as u32;
            let e = (start + len).div_ceil(step) as u32;
            Segment::new(
                s,
                e.saturating_sub(s).max(1),
                class,
                stress_of(start, start + len),
            )
        })
        .collect();
    let track = LipTrack {
        frame_rate: TRACK_RATE,
        analyzer_version: ANALYZER_VERSION,
        source_hash,
        channel_ids: vec![Channel::JawOpen as u8, Channel::Emphasis as u8, LOUDNESS_ID],
        values,
        segments,
    };
    Analysis {
        frames: fr,
        levels,
        visemes: vis,
        classes,
        track,
        text,
    }
}

/// The runtime fallback when no precomputed track exists and no analysis can run: a jaw that
/// follows the clip's loudness envelope (FACE-01-05). `rms_db` is one level per 10 ms.
pub fn jaw_from_amplitude(rms_db: &[f32], speech_db: f32) -> Vec<f32> {
    let mut jaw: Vec<f32> = rms_db
        .iter()
        .map(|&d| ((d - speech_db + 30.0) / 30.0).clamp(0.0, 1.0) * 0.7)
        .collect();
    smooth(&mut jaw, 0.04);
    jaw
}
