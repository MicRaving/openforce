// SPDX-License-Identifier: GPL-3.0-or-later
//! `mouth_check <host.glb> <head.glb> [reference.glb]`: the picture-free mouth check (FACE-02-72,
//! check a) on a written cut head, optionally against a reference head of the same host.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use sf_face::head_asset::read_glb;
use sf_facefit::cut::gate::{mouth_check, mouth_views};

fn load(path: &str) -> sf_face::head_asset::HeadAsset {
    let bytes = std::fs::read(PathBuf::from(path)).expect("head file");
    read_glb(&bytes).expect("a cut head")
}

fn main() {
    let mut args = std::env::args().skip(1);
    let host_path = args.next().expect("host.glb");
    let head_path = args.next().expect("head.glb");
    let reference_path = args.next();
    let host_bytes = std::fs::read(&host_path).expect("host file");
    let mesh = sf_assets::gltf::read_glb(&host_bytes).expect("host mesh");
    let head = load(&head_path);
    let name = PathBuf::from(&head_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("head")
        .to_string();
    if let Some(reference_path) = reference_path {
        let reference = load(&reference_path);
        let check = mouth_check(&head, &mesh, &reference);
        for (a, b) in check.now.iter().zip(&check.reference) {
            println!(
                "{name}: jaw {:.2} yaw {:>2}: opening {:>4}, mouth {:>4}, teeth {:>3}, head {:>3}, host {:>3}, other {:>3}, bg {:>3}, bad {:>3}; ref mouth {:>4} teeth {:>3} bad {:>3} opening {:>4} covered {:>5}; covered {:>5}",
                a.jaw, a.yaw, a.opening_px, a.mouth_px, a.teeth_px, a.head_skin_px, a.host_px, a.other_px, a.background_px, a.bad(),
                b.mouth_px, b.teeth_px, b.bad(), b.opening_px, a.covered_px, b.covered_px
            );
        }
        if check.fails.is_empty() {
            println!("{name}: mouth OK");
        } else {
            println!("{name}: mouth FAIL: {}", check.fails.join(","));
        }
    } else {
        for v in mouth_views(&head, &mesh) {
            println!(
                "{name}: jaw {:.2} yaw {:>2}: opening {:>4}, mouth {:>4}, teeth {:>3}, head {:>3}, host {:>3}, other {:>3}, bg {:>3}, bad {:>3}, covered {:>5}",
                v.jaw, v.yaw, v.opening_px, v.mouth_px, v.teeth_px, v.head_skin_px, v.host_px, v.other_px, v.background_px, v.bad(), v.covered_px
            );
        }
    }
}
