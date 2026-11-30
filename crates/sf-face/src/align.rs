// SPDX-License-Identifier: GPL-3.0-or-later
//! Text-guided alignment (FACE-01-12, WP-F4): the expected sounds of a line ([`crate::g2p`]) are
//! laid over the clip's frames by dynamic programming, so the closures of P, B, M and the
//! rounding of O and U land where the speaker says them, and silence is never mistaken for a
//! closure. Everything here is ours: the per-frame costs are rough acoustic likelihoods, tuned by
//! eye on the shipped lines and listed in FACE-01-12.
//!
//! Each expected sound is a left-to-right chain of states (as many as its shortest duration), the
//! last of which may repeat; a gap between words is a state that may be skipped. A frame's cost
//! in a state says how badly the frame sounds like that sound (0 is a perfect match, 2.5 is
//! hopeless). The cheapest path through the chain is the alignment.
//!
//! FACE-02-04's eighteen classes all have a state chain, but the cost functions know only their
//! [`Manner`] and their vowel centre: classes the acoustics cannot tell apart share the nearest
//! FACE-01 cost (TH with FV, TDN, L, KG and R with the voiced murmur DN; FACE-02-11). The chain
//! still says which frame belongs to which fine class, which is what the v3 segments store.

use crate::features::Frame;
use crate::g2p::{Manner, Pause, Phone, Token};
use crate::lipsync::Levels;
use crate::track::{Class, Viseme};

/// Cells (frames x states) beyond which the alignment is not attempted.
const MAX_CELLS: usize = 24_000_000;
const INF: f32 = 1.0e30;

/// An alignment of a token sequence over a clip.
#[derive(Clone, Debug, PartialEq)]
pub struct Aligned {
    /// Per token (the caller's list): the frames `[start, end)` it was assigned; empty for a
    /// pause that was skipped.
    pub spans: Vec<(usize, usize)>,
    /// Mean cost per frame over the whole path (0 perfect). A text that does not belong to the
    /// clip costs clearly more.
    pub mean_cost: f32,
    /// Mean cost per frame over the frames of sounds only (pauses left out).
    pub sound_cost: f32,
}

/// The vowel centres (F1, F2 in Hz, for an adult male voice) of the vowel classes. The three
/// classes FACE-01's acoustics could not name (AE, ER and the rhotic mid vowel) are ours
/// (FACE-02-11): AE sits between EH and AA, ER behind the neutral schwa with a low F3 we cannot
/// measure here, so its F2 is the schwa's.
fn vowel_centre(v: Class) -> (f32, f32) {
    match v {
        Class::Aa => (750.0, 1250.0),
        Class::Ae => (660.0, 1720.0),
        Class::Eh => (560.0, 1750.0),
        Class::Iy => (330.0, 2200.0),
        Class::Oh => (520.0, 900.0),
        Class::Uw => (350.0, 850.0),
        Class::Er => (500.0, 1350.0),
        _ => (350.0, 850.0),
    }
}

/// What the cost functions need to know about one frame.
#[derive(Clone, Copy, Debug, Default)]
struct Info {
    silent: bool,
    /// Level relative to the clip's loud speech (dB, <= about 0).
    rel: f32,
    voiced: bool,
    /// Energy share below 900 Hz.
    lo: f32,
    /// Energy share above 2.5 kHz.
    high: f32,
    /// Quiet voiced low-band sound: M or N.
    murmur: bool,
    /// At least 18 dB under the louder sounds within 120 ms either side.
    dip: bool,
    f1: f32,
    f2: f32,
}

fn infos(frames: &[Frame], levels: &Levels, speaker: f32) -> Vec<Info> {
    let n = frames.len();
    let level = |i: usize| frames.get(i).map_or(-100.0, |f| f.level_db);
    (0..n)
        .map(|i| {
            let f = frames.get(i).copied().unwrap_or_default();
            let lo = i.saturating_sub(12);
            let hi = (i + 12).min(n.saturating_sub(1));
            let before = (lo..i).map(level).fold(-100.0f32, f32::max);
            let after = (i + 1..=hi).map(level).fold(-100.0f32, f32::max);
            let rel = f.level_db - levels.speech_db;
            Info {
                silent: f.level_db < levels.silence_db,
                rel,
                voiced: f.periodicity > 0.45,
                lo: f.band_share[0],
                high: f.band_share[2] + f.band_share[3],
                murmur: f.periodicity > 0.3 && f.band_share[0] > 0.75 && rel < -8.0,
                dip: f.level_db < before - 18.0 && f.level_db < after - 18.0,
                f1: f.f1 / speaker,
                f2: f.f2 / speaker,
            }
        })
        .collect()
}

/// How badly the frame sounds like the token.
fn cost(tok: Option<Phone>, pause: bool, x: &Info) -> f32 {
    if pause {
        return if x.silent {
            0.0
        } else if x.rel < -24.0 {
            0.6
        } else {
            2.5
        };
    }
    let Some(p) = tok else { return 0.0 };
    match p.manner {
        Manner::Vowel => {
            if x.silent {
                return 2.5;
            }
            let mut c = 0.0;
            if !x.voiced {
                c += 1.0;
            }
            if x.rel < -20.0 {
                c += 0.8;
            } else if x.rel < -12.0 {
                c += 0.3;
            }
            if x.high > 0.55 {
                c += 1.2;
            }
            if x.f1 > 0.0 && x.f2 > 0.0 {
                let (f1, f2) = vowel_centre(p.class);
                let d = ((x.f1 / f1).ln().powi(2) + (x.f2 / f2).ln().powi(2)).sqrt();
                c += (d * 2.0).min(1.0);
            }
            c
        }
        Manner::Glide => {
            if x.silent {
                2.5
            } else if x.voiced && x.rel > -24.0 {
                0.4
            } else {
                1.6
            }
        }
        Manner::Liquid => {
            if x.silent {
                2.2
            } else if x.voiced && x.rel > -26.0 {
                0.6
            } else {
                1.4
            }
        }
        Manner::Nasal => {
            if x.silent {
                1.5
            } else if x.voiced && x.lo > 0.7 && x.rel > -30.0 && x.rel < -6.0 {
                0.2
            } else if x.voiced && (x.dip || x.rel < -18.0) {
                0.5
            } else {
                1.8
            }
        }
        Manner::Stop => {
            let labial = p.class == Class::Mbp;
            if x.silent {
                if labial {
                    0.0
                } else {
                    0.2
                }
            } else if x.dip {
                0.2
            } else if x.rel < -22.0 {
                if labial {
                    0.2
                } else {
                    0.4
                }
            } else if x.murmur {
                0.5
            } else if !labial && x.high > 0.4 {
                0.6
            } else if x.voiced && x.rel > -10.0 {
                2.2
            } else {
                1.6
            }
        }
        Manner::Fricative => {
            // A labiodental or dental fricative is diffuse: no strong band above 2.5 kHz.
            let weak = matches!(p.class, Class::Fv | Class::Th);
            if x.silent {
                2.5
            } else if x.high > 0.5 && x.rel > -30.0 {
                0.1
            } else if x.high > if weak { 0.3 } else { 0.35 } {
                if weak {
                    0.3
                } else {
                    0.8
                }
            } else if weak && x.lo > 0.5 && x.rel < -8.0 {
                0.8
            } else {
                2.2
            }
        }
    }
}

/// The shortest stay in a sound's state chain, in 10 ms frames, and the cost of each frame beyond.
fn timing(p: Phone) -> (usize, f32) {
    match p.manner {
        Manner::Vowel => (3, 0.0),
        Manner::Glide => (2, 0.05),
        Manner::Stop => (3, 0.15),
        Manner::Nasal => (3, 0.05),
        Manner::Fricative => (4, 0.08),
        Manner::Liquid => (2, 0.05),
    }
}

#[derive(Clone, Copy)]
struct State {
    /// Index into the extended token list (a leading and a trailing pause around the caller's).
    tok: usize,
    phone: Option<Phone>,
    /// May be left for the next state's token and repeated.
    last: bool,
    /// A pause: may be skipped altogether.
    optional: bool,
    dwell: f32,
}

/// Align `tokens` over `frames`. `None` when the text is empty, cannot fit the clip, or the
/// problem is too large.
// The tables are `frames x states` and every index is a loop variable bounded by their sizes.
#[allow(clippy::indexing_slicing)]
pub fn align(tokens: &[Token], frames: &[Frame], levels: &Levels, speaker: f32) -> Option<Aligned> {
    if tokens.is_empty() || frames.is_empty() {
        return None;
    }
    let mut states: Vec<State> = Vec::new();
    let push_pause = |tok: usize, states: &mut Vec<State>| {
        states.push(State {
            tok,
            phone: None,
            last: true,
            optional: true,
            dwell: 0.0,
        });
    };
    push_pause(0, &mut states);
    for (k, t) in tokens.iter().enumerate() {
        match t {
            Token::Pause(_) => push_pause(k + 1, &mut states),
            Token::Phone(p) => {
                let (min, dwell) = timing(*p);
                for m in 0..min {
                    states.push(State {
                        tok: k + 1,
                        phone: Some(*p),
                        last: m + 1 == min,
                        optional: false,
                        dwell,
                    });
                }
            }
        }
    }
    push_pause(tokens.len() + 1, &mut states);
    let (t_n, s_n) = (frames.len(), states.len());
    let sound_states = states.iter().filter(|s| !s.optional).count();
    if sound_states > t_n || t_n.saturating_mul(s_n) > MAX_CELLS {
        return None;
    }
    let info = infos(frames, levels, speaker);
    let at = |f: usize, s: usize| -> f32 {
        match (info.get(f), states.get(s)) {
            (Some(x), Some(st)) => cost(st.phone, st.optional, x),
            _ => INF,
        }
    };
    let mut back = vec![u32::MAX; t_n * s_n];
    let mut prev = vec![INF; s_n];
    let mut cur = vec![INF; s_n];
    prev[0] = at(0, 0);
    if states.first().is_some_and(|s| s.optional) && s_n > 1 {
        prev[1] = at(0, 1);
    }
    for f in 1..t_n {
        for s in 0..s_n {
            let st = states[s];
            let mut best = INF;
            let mut arg = u32::MAX;
            if st.last && prev[s] < INF {
                best = prev[s] + st.dwell;
                arg = s as u32;
            }
            if s >= 1 && prev[s - 1] < best {
                best = prev[s - 1];
                arg = (s - 1) as u32;
            }
            if s >= 2 && states[s - 1].optional && prev[s - 2] < best {
                best = prev[s - 2];
                arg = (s - 2) as u32;
            }
            cur[s] = if best < INF { best + at(f, s) } else { INF };
            back[f * s_n + s] = arg;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let mut end = s_n - 1;
    if s_n >= 2 && states[s_n - 1].optional && prev[s_n - 2] < prev[end] {
        end = s_n - 2;
    }
    if prev[end] >= INF {
        return None;
    }
    // Trace the path back: the state of every frame.
    let mut path = vec![0usize; t_n];
    let mut s = end;
    for f in (0..t_n).rev() {
        path[f] = s;
        if f > 0 {
            s = back[f * s_n + s] as usize;
            if s >= s_n {
                return None;
            }
        }
    }
    let mut spans = vec![(0usize, 0usize); tokens.len()];
    let mut total = 0.0f32;
    let mut sound_total = 0.0f32;
    let mut sound_frames = 0usize;
    for (f, &s) in path.iter().enumerate() {
        let st = states[s];
        let c = at(f, s);
        total += c;
        if !st.optional {
            sound_total += c;
            sound_frames += 1;
        }
        if st.tok >= 1 && st.tok <= tokens.len() {
            if let Some(sp) = spans.get_mut(st.tok - 1) {
                if sp.0 == sp.1 {
                    *sp = (f, f + 1);
                } else {
                    sp.1 = f + 1;
                }
            }
        }
    }
    Some(Aligned {
        spans,
        mean_cost: total / t_n as f32,
        sound_cost: sound_total / sound_frames.max(1) as f32,
    })
}

/// The mean sound cost under which an alignment is trusted. A line whose text is not the clip's
/// (a stage direction recorded differently, a mod's changed text) costs more.
pub const MAX_SOUND_COST: f32 = 0.85;

/// Does the audio show a closure inside the frames `[a, b)`: silence, a deep dip, or nasal
/// murmur?
pub fn closure_support(frames: &[Frame], levels: &Levels, a: usize, b: usize) -> bool {
    let info = infos(frames, levels, 1.0);
    info.get(a..b.min(info.len()))
        .is_some_and(|w| w.iter().any(|x| x.silent || x.dip || x.murmur))
}

/// Frames `[a, b)` of the closure inside a sound's span: the whole span when short, else the
/// quietest 7 frames (the closure is the quietest part of a stop).
pub fn closure_core(frames: &[Frame], a: usize, b: usize) -> (usize, usize) {
    let n = frames.len();
    let len = b.saturating_sub(a);
    if len > 7 {
        let level = |i: usize| frames.get(i).map_or(0.0, |f| f.level_db);
        let mut best = (f32::MAX, a);
        for s in a..=b - 7 {
            let m: f32 = (s..s + 7).map(level).sum();
            if m < best.0 {
                best = (m, s);
            }
        }
        return (best.1, best.1 + 7);
    }
    // At least three frames (30 ms): widen a thin span evenly.
    let (mut a, mut b) = (a, b);
    while b - a < 3 && (a > 0 || b < n) {
        a = a.saturating_sub(1);
        if b - a < 3 && b < n {
            b += 1;
        }
    }
    (a, b)
}

/// Bring the audio-only visemes into line with the aligned text, in place: closures of P, B, M
/// where the text says them (and none elsewhere), silence in pauses, rounding on the rounded
/// vowels, the lip tuck on F and V.
pub fn apply(
    vis: &mut [Viseme],
    frames: &[Frame],
    levels: &Levels,
    tokens: &[Token],
    al: &Aligned,
) {
    let n = vis.len();
    let silent = |i: usize| frames.get(i).is_none_or(|f| f.level_db < levels.silence_db);
    // 1. Rounding and tuck, from the text.
    for (t, &(a, b)) in tokens.iter().zip(&al.spans) {
        let Token::Phone(p) = t else { continue };
        for i in a..b.min(n) {
            let Some(v) = vis.get_mut(i) else { continue };
            match p.class {
                Class::Uw | Class::W if matches!(p.manner, Manner::Vowel | Manner::Glide) => {
                    if matches!(*v, Viseme::Eh | Viseme::Dn | Viseme::Oh) {
                        *v = Viseme::Uw;
                    }
                }
                Class::Oh if p.manner == Manner::Vowel => {
                    if matches!(*v, Viseme::Eh | Viseme::Dn | Viseme::Aa) {
                        *v = Viseme::Oh;
                    }
                }
                Class::Fv | Class::Th => {
                    let noisy = frames
                        .get(i)
                        .is_some_and(|f| f.band_share[2] + f.band_share[3] > 0.3);
                    if noisy && matches!(*v, Viseme::Sz | Viseme::Sh | Viseme::Dn) {
                        *v = Viseme::Fv;
                    }
                }
                // AE and ER keep the vowel the audio found (they differ from EH in the tongue,
                // which the painted lips do not show; FACE-02-11 says so).
                _ => {}
            }
        }
    }
    // 2. Closures: where the text asks for one, and only there.
    let windows: Vec<(usize, usize)> = tokens
        .iter()
        .zip(&al.spans)
        .filter(|(t, (a, b))| matches!(t, Token::Phone(p) if p.is_closure()) && b > a)
        .map(|(_, &(a, b))| closure_core(frames, a, b))
        .collect();
    let near = |i: usize| {
        windows
            .iter()
            .any(|&(a, b)| i + 4 >= a && i < b.saturating_add(4))
    };
    for i in 0..n {
        if vis.get(i) == Some(&Viseme::Mbp) && !near(i) {
            if let Some(v) = vis.get_mut(i) {
                *v = Viseme::Dn;
            }
        }
    }
    for &(a, b) in &windows {
        for v in vis.iter_mut().take(b).skip(a) {
            *v = Viseme::Mbp;
        }
    }
    // 3. Pauses: silent frames inside a pause are rest, and a closure is never held in one.
    for (t, &(a, b)) in tokens.iter().zip(&al.spans) {
        if matches!(t, Token::Pause(_)) {
            for i in a..b.min(n) {
                if let Some(v) = vis.get_mut(i) {
                    if silent(i) || *v == Viseme::Mbp {
                        *v = Viseme::Rest;
                    }
                }
            }
        }
    }
}

/// Pause lengths, for pictures: seconds a pause of this kind is expected to last at most.
pub fn expected_pause_seconds(p: Pause) -> f32 {
    match p {
        Pause::Word => 0.25,
        Pause::Comma => 0.6,
        Pause::Sentence => 1.5,
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::g2p::tokens;

    fn vowel() -> Frame {
        Frame {
            level_db: -20.0,
            band_share: [0.7, 0.25, 0.04, 0.01],
            centroid: 600.0,
            zcr: 0.05,
            periodicity: 0.9,
            f1: 700.0,
            f2: 1200.0,
        }
    }
    fn quiet() -> Frame {
        Frame {
            level_db: -80.0,
            band_share: [0.25; 4],
            centroid: 3000.0,
            zcr: 0.3,
            periodicity: 0.0,
            f1: 0.0,
            f2: 0.0,
        }
    }

    fn clip() -> Vec<Frame> {
        let mut f = vec![quiet(); 20];
        f.extend(vec![vowel(); 15]);
        f.extend(vec![quiet(); 6]);
        f.extend(vec![vowel(); 15]);
        f.extend(vec![quiet(); 20]);
        f
    }

    #[test]
    fn a_closure_lands_in_the_gap() {
        let frames = clip();
        let levels = Levels::of(&frames);
        let toks = tokens("ama");
        let al = align(&toks, &frames, &levels, 1.0).expect("aligns");
        // tokens: E m A
        let (a, b) = al.spans[1];
        assert!(a >= 33 && b <= 43 && b > a, "m span {a}..{b}");
        assert!(closure_support(&frames, &levels, a, b));
    }

    #[test]
    fn apply_marks_the_closure_and_only_it() {
        let frames = clip();
        let levels = Levels::of(&frames);
        let toks = tokens("ama");
        let al = align(&toks, &frames, &levels, 1.0).expect("aligns");
        // Audio-only had put a false closure in the leading silence.
        let mut vis: Vec<Viseme> = frames
            .iter()
            .map(|f| {
                if f.level_db < levels.silence_db {
                    Viseme::Rest
                } else {
                    Viseme::Aa
                }
            })
            .collect();
        for v in vis.iter_mut().take(14).skip(8) {
            *v = Viseme::Mbp;
        }
        apply(&mut vis, &frames, &levels, &toks, &al);
        let closed: Vec<usize> = (0..vis.len()).filter(|&i| vis[i] == Viseme::Mbp).collect();
        assert!(closed.len() >= 3);
        assert!(closed.iter().all(|&i| (33..43).contains(&i)), "{closed:?}");
    }

    #[test]
    fn text_longer_than_the_clip_does_not_align() {
        let frames = vec![quiet(); 10];
        let levels = Levels::of(&frames);
        assert!(align(
            &tokens("a very long sentence indeed"),
            &frames,
            &levels,
            1.0
        )
        .is_none());
        assert!(align(&[], &frames, &levels, 1.0).is_none());
    }
}
