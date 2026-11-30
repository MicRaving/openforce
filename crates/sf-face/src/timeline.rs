// SPDX-License-Identifier: GPL-3.0-or-later
//! The viseme timeline picture of one analysed clip: waveform, level and silence threshold,
//! formants, the viseme strip and the articulation channels.

use crate::dsp::Mono;
use crate::lipsync::Analysis;
use crate::plot::{Canvas, Rgba};
use crate::track::{Channel, Viseme};

const BG: Rgba = [24, 26, 30, 255];
const GRID: Rgba = [70, 74, 82, 255];
const TEXT: Rgba = [220, 220, 220, 255];

fn viseme_colour(v: Viseme) -> Rgba {
    match v {
        Viseme::Rest => [50, 50, 50, 255],
        Viseme::Mbp => [230, 60, 60, 255],
        Viseme::Fv => [240, 150, 40, 255],
        Viseme::Sz => [240, 230, 60, 255],
        Viseme::Sh => [170, 220, 60, 255],
        Viseme::Aa => [60, 200, 120, 255],
        Viseme::Eh => [60, 200, 200, 255],
        Viseme::Iy => [80, 140, 240, 255],
        Viseme::Oh => [150, 90, 240, 255],
        Viseme::Uw => [230, 90, 220, 255],
        Viseme::Dn => [140, 140, 140, 255],
    }
}

fn channel_colour(c: Channel) -> Rgba {
    match c {
        Channel::JawOpen => [60, 220, 120, 255],
        Channel::LipWide => [80, 150, 255, 255],
        Channel::LipRound => [220, 100, 230, 255],
        Channel::LipClose => [240, 70, 70, 255],
        Channel::LipTuck => [250, 160, 40, 255],
        Channel::Emphasis => [200, 200, 200, 255],
    }
}

/// Draw the timeline, `px_per_second` wide. `title` and `caption` (the line's text) go on top.
pub fn draw(mono: &Mono, a: &Analysis, title: &str, caption: &str, px_per_second: u32) -> Canvas {
    let secs = mono.seconds().max(0.1);
    let left = 70i32;
    let width = left as u32 + (secs * px_per_second as f32).ceil() as u32 + 20;
    let height = 760u32;
    let mut c = Canvas::new(width, height, BG);
    c.text(8, 8, 3, title, TEXT);
    c.text(8, 30, 2, caption, [180, 180, 140, 255]);
    let x_of = |t: f32| left as f32 + t * px_per_second as f32;
    // Second grid.
    for s in 0..=(secs.ceil() as i32) {
        let x = x_of(s as f32);
        c.line(x, 50.0, x, height as f32 - 10.0, GRID);
        c.text(x as i32 + 2, height as i32 - 22, 2, &format!("{s}S"), TEXT);
    }
    // Waveform band, y 60..160.
    c.text(4, 100, 2, "WAVE", TEXT);
    let mid = 110.0f32;
    if mono.rate > 0 {
        let per_px = (mono.rate as f32 / px_per_second as f32).max(1.0) as usize;
        for (px, chunk) in mono.samples.chunks(per_px).enumerate() {
            let peak = chunk.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            let x = left as f32 + px as f32;
            c.line(
                x,
                mid - peak * 50.0,
                x,
                mid + peak * 50.0,
                [120, 160, 200, 255],
            );
        }
    }
    // Level band, y 170..270: level and the silence threshold, -70..0 dB.
    c.text(4, 215, 2, "LEVEL", TEXT);
    let y_db = |d: f32| 270.0 - ((d + 70.0) / 70.0).clamp(0.0, 1.0) * 100.0;
    let thr = y_db(a.levels.silence_db);
    c.line(
        left as f32,
        thr,
        width as f32 - 20.0,
        thr,
        [200, 80, 80, 255],
    );
    let hop = 0.01f32;
    for (i, w) in a.frames.windows(2).enumerate() {
        if let [p, q] = w {
            c.line(
                x_of(i as f32 * hop),
                y_db(p.level_db),
                x_of((i + 1) as f32 * hop),
                y_db(q.level_db),
                [230, 230, 230, 255],
            );
        }
    }
    // Formant band, y 280..400: F1 (green) and F2 (blue), 0..3200 Hz.
    c.text(4, 335, 2, "F1 F2", TEXT);
    let y_hz = |f: f32| 400.0 - (f / 3200.0).clamp(0.0, 1.0) * 120.0;
    for (i, (f, v)) in a.frames.iter().zip(&a.visemes).enumerate() {
        if *v == Viseme::Rest {
            continue;
        }
        let x = x_of(i as f32 * hop);
        if f.f1 > 0.0 {
            c.dot(x, y_hz(f.f1), 1, [80, 220, 120, 255]);
        }
        if f.f2 > 0.0 {
            c.dot(x, y_hz(f.f2), 1, [90, 150, 255, 255]);
        }
    }
    // Viseme strip, y 410..460, labelled.
    c.text(4, 428, 2, "VIS", TEXT);
    let mut last_label_x = -100i32;
    let mut i = 0usize;
    while i < a.visemes.len() {
        let v = a.visemes.get(i).copied().unwrap_or(Viseme::Rest);
        let mut j = i;
        while a.visemes.get(j) == Some(&v) {
            j += 1;
        }
        let (x0, x1) = (x_of(i as f32 * hop), x_of(j as f32 * hop));
        c.rect(
            x0 as i32,
            410,
            (x1 as i32 - 1).max(x0 as i32),
            450,
            viseme_colour(v),
        );
        if v != Viseme::Rest && x0 as i32 >= last_label_x {
            c.text(x0 as i32 + 1, 454, 2, v.label(), viseme_colour(v));
            last_label_x = x0 as i32 + 4 * 2 * v.label().len() as i32 + 2;
        }
        i = j;
    }
    // Channels, y 480..730.
    let (top, bottom) = (480.0f32, 730.0f32);
    c.line(left as f32, bottom, width as f32 - 20.0, bottom, GRID);
    c.line(left as f32, top, width as f32 - 20.0, top, GRID);
    let tr = &a.track;
    let dt = 1.0 / f32::from(tr.frame_rate.max(1));
    for (k, ch) in Channel::ALL.iter().enumerate() {
        c.text(4, 490 + 16 * k as i32, 2, ch.label(), channel_colour(*ch));
        for f in 1..tr.frame_count() {
            let (a0, a1) = (tr.value(*ch, f - 1), tr.value(*ch, f));
            c.line(
                x_of((f - 1) as f32 * dt),
                bottom - a0 * (bottom - top),
                x_of(f as f32 * dt),
                bottom - a1 * (bottom - top),
                channel_colour(*ch),
            );
        }
    }
    c
}
