// SPDX-License-Identifier: GPL-3.0-or-later
//! End to end on the CPU: a head mesh's face rig driven by a voice line's lipsync track, drawn
//! as a film strip (one frame every `step` seconds) with blinks, and optionally every frame as
//! numbered PNGs for a video. `talk_strip out.png stem clip.mp3 [step] [frames_dir]` with
//! `SPELLFORCE_CORPUS` set. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_face::blend::pose;
use sf_face::dsp::Mono;
use sf_face::head::HeadMesh;
use sf_face::landmarks::find_rig;
use sf_face::lipsync::analyse_with_text;
use sf_face::plot::Canvas;
use sf_face::preview::Texture;
use sf_face::shapes::BakedShapes;
use sf_face::sheet::{pose_picture, CELL};
use sf_face::track::fnv1a64;
use std::path::PathBuf;

fn main() {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap());
    let stem = args.next().unwrap();
    let clip = PathBuf::from(args.next().unwrap());
    let step: f32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(0.1);
    let frames_dir = args.next().map(PathBuf::from);

    let msb_bytes = std::fs::read(corpus.join(format!("skinning/b20/{stem}.msb"))).unwrap();
    let msb = MsbDocument::parse(&msb_bytes).unwrap();
    let bsi = BsiDocument::load(&corpus.join(format!("skinning/b20/{stem}.bsi"))).unwrap();
    let bor = BorDocument::load(&corpus.join(format!("animation/{stem}.bor"))).unwrap();
    let head = HeadMesh::extract(&msb, &bsi, &bor);
    let tex = head.face_texture.as_ref().and_then(|n| {
        let bytes = std::fs::read(corpus.join(format!("texture/{n}.dds"))).ok()?;
        sf_image::decode_dds(&bytes).ok()
    });
    let t = tex.as_ref().map(|d| Texture {
        width: d.width,
        height: d.height,
        rgba: &d.pixels,
    });
    let rig = find_rig(&stem, 0, &head, t.as_ref()).unwrap();
    // The rig comes from the original head; `REFINE=1` draws the locally refined one (WP-F7).
    let head = if std::env::var_os("REFINE").is_some() {
        sf_face::refine::refine_head(&head, &rig).0
    } else {
        head
    };
    let baked = BakedShapes::bake(&rig, &head.positions, Some(&head.head_weight));

    let bytes = std::fs::read(&clip).unwrap();
    let mono = Mono::from_decoded(&sf_audio::decode::decode(&bytes).unwrap());
    // The line's text (when `SPELLFORCE_INSTALL` is set) guides the analysis (FACE-01-12).
    let tag = clip
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .to_ascii_lowercase();
    let text = std::env::var_os("SPELLFORCE_INSTALL")
        .and_then(|i| {
            sf_data::Database::load(&PathBuf::from(i).join("data").join("GameData.cff")).ok()
        })
        .and_then(|db| sf_face::texts::tag_texts(&db, 1).remove(&tag));
    let analysis = analyse_with_text(&mono, fnv1a64(&bytes), text.as_deref());
    println!(
        "{tag}: text {:?}, aligned {}",
        text,
        analysis.text.is_some()
    );
    let track = analysis.track;

    let n = (track.seconds() / step).ceil() as u32;
    let half = CELL / 2;
    let cols = 10u32;
    let rows = n.div_ceil(cols);
    let mut strip = Canvas::new(cols * half, rows * (half + 12) + 20, [10, 10, 12, 255]);
    strip.text(
        4,
        4,
        2,
        &format!("{stem} / {}", clip.file_stem().unwrap().to_string_lossy()),
        [255, 255, 255, 255],
    );
    for i in 0..n {
        let now = i as f32 * step;
        let p = pose(Some((&track, 0.0)), now, 11, 1.0);
        let pic = pose_picture(&head, &rig, &baked, t.as_ref(), &p, 0.0);
        if let Some(dir) = &frames_dir {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(format!("f{i:04}.png")), pic.to_png().unwrap()).unwrap();
        }
        let (cx, cy) = ((i % cols) * half, (i / cols) * (half + 12) + 20);
        for y in 0..half {
            for x in 0..half {
                let s = ((2 * y * CELL + 2 * x) * 4) as usize;
                let px = &pic.pixels[s..s + 4];
                strip.put(
                    (cx + x) as i32,
                    (cy + 12 + y) as i32,
                    [px[0], px[1], px[2], 255],
                );
            }
        }
        let label = format!("{now:.1} {}", track.viseme_at(now).label());
        strip.text(cx as i32 + 2, cy as i32 + 2, 2, &label, [255, 255, 0, 255]);
    }
    std::fs::write(&out, strip.to_png().unwrap()).unwrap();
    println!("{} frames of {:.2}s", n, track.seconds());
}
