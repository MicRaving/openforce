// SPDX-License-Identifier: GPL-3.0-or-later
//! Head-region hashes per host (FACE-02-26): for each stem, a hash of the head weights, the
//! shipped region's triangles, the drawn surface (HD when present) and the rig, plus the head
//! bone's descendants and how many vertices each carries. Two runs (before / after a region
//! change) diff line by line.
//!
//! `cargo run -p sf-facefit --example regionhash -- <stems.txt>` (SPELLFORCE_CORPUS,
//! OPENFORCE_MODELS_HD).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_facefit::host::{self, Host};

fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn main() {
    let list = std::env::args().nth(1).expect("stems file");
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let hd = host::hd_dir();
    for stem in std::fs::read_to_string(list).expect("list").lines() {
        let stem = stem.trim();
        if stem.is_empty() {
            continue;
        }
        let loaded = match &hd {
            Some(dir) => Host::load_hd(&corpus, stem, dir).or_else(|_| Host::load(&corpus, stem)),
            None => Host::load(&corpus, stem),
        };
        let h = match loaded {
            Ok(h) => h,
            Err(e) => {
                println!("{stem}\terror\t{e}");
                continue;
            }
        };
        let weights = fnv(h.head.head_weight.iter().flat_map(|w| w.to_le_bytes()));
        let region = fnv(h
            .region
            .triangles
            .iter()
            .flatten()
            .flat_map(|i| i.to_le_bytes()));
        let smooth = fnv(h
            .smooth_origin
            .iter()
            .flat_map(|(a, b)| [*a, *b])
            .chain(h.smooth.triangles.iter().flatten().copied())
            .flat_map(|i| i.to_le_bytes()));
        let rig = fnv(format!("{:?}", h.rig).into_bytes());
        println!(
            "{stem}\t{weights:016x}\t{region:016x}\t{smooth:016x}\t{rig:016x}\t{:?}\t{}\t{}\t{}",
            h.version.source,
            h.head.head_vertex_count(),
            h.region.triangles.len(),
            h.smooth.triangles.len(),
        );
    }
}
