// SPDX-License-Identifier: GPL-3.0-or-later
//! The head bone's descendants per figure (FACE-02-26 survey): for each stem, every bone under
//! the head bone in the `.bor` forest and how many mesh vertices it carries any weight on / the
//! larger share of.
//!
//! `cargo run -p sf-face --example headbones -- <stems.txt>` (SPELLFORCE_CORPUS).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::needless_range_loop
)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use std::path::PathBuf;

fn main() {
    let list = std::env::args().nth(1).expect("stems file");
    let corpus = PathBuf::from(std::env::var("SPELLFORCE_CORPUS").expect("SPELLFORCE_CORPUS"));
    for stem in std::fs::read_to_string(list).expect("list").lines() {
        let stem = stem.trim();
        let read = |p: String| std::fs::read(corpus.join(p)).ok();
        let (Some(m), Some(b), Some(o)) = (
            read(format!("skinning/b20/{stem}.msb")),
            read(format!("skinning/b20/{stem}.bsi")),
            read(format!("animation/{stem}.bor")),
        ) else {
            println!("{stem}\tmissing");
            continue;
        };
        let (Ok(msb), Ok(bsi), Ok(bor)) = (
            MsbDocument::parse(&m),
            BsiDocument::parse(&b),
            BorDocument::parse(&o),
        ) else {
            println!("{stem}\tparse");
            continue;
        };
        let names = bor.bone_names();
        let forest = match bor.forest() {
            Ok(f) => f,
            Err(e) => {
                println!("{stem}\tforest {e:?}");
                continue;
            }
        };
        let heads: Vec<usize> = (0..names.len())
            .filter(|i| sf_face::head::is_head_bone(&names[*i]))
            .collect();
        let mut desc = Vec::new();
        let mut stack: Vec<usize> = heads
            .iter()
            .flat_map(|h| forest.children(*h).to_vec())
            .collect();
        while let Some(b) = stack.pop() {
            desc.push(b);
            stack.extend(forest.children(b).iter().copied());
        }
        desc.sort_unstable();
        let mut any = vec![0usize; names.len()];
        let mut major = vec![0usize; names.len()];
        let mut sum = vec![[0f32; 3]; names.len()];
        let mut shared = vec![0usize; names.len()];
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for (s, sub) in msb.submeshes.iter().enumerate() {
            let map = bsi.map(s).unwrap_or(&[]);
            for v in &sub.vertices {
                let total: f32 = v.weights.iter().map(|&w| f32::from(w)).sum();
                let ids: Vec<usize> = v
                    .weights
                    .iter()
                    .zip(v.bone_indices)
                    .filter(|(w, _)| **w > 0)
                    .filter_map(|(_, b)| map.get(usize::from(b)).map(|i| *i as usize))
                    .collect();
                if ids.iter().any(|i| heads.contains(i)) {
                    for i in &ids {
                        if let Some(s) = shared.get_mut(*i) {
                            *s += 1;
                        }
                    }
                }
                for (&w, bi) in v.weights.iter().zip(v.bone_indices) {
                    if w == 0 {
                        continue;
                    }
                    if let Some(&id) = map.get(usize::from(bi)) {
                        let id = id as usize;
                        if id < names.len() {
                            any[id] += 1;
                            if f32::from(w) / total >= 0.5 {
                                major[id] += 1;
                                for k in 0..3 {
                                    sum[id][k] += v.position[k];
                                }
                                if heads.contains(&id) {
                                    for k in 0..3 {
                                        lo[k] = lo[k].min(v.position[k]);
                                        hi[k] = hi[k].max(v.position[k]);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let head_names: Vec<String> = heads.iter().map(|h| names[*h].clone()).collect();
        let d: Vec<String> = desc
            .iter()
            .filter(|b| major[**b] > 0)
            .map(|b| {
                let c: Vec<String> = (0..3)
                    .map(|k| {
                        format!(
                            "{:.2}",
                            (sum[*b][k] / major[*b] as f32 - lo[k]) / (hi[k] - lo[k]).max(1e-6)
                        )
                    })
                    .collect();
                format!(
                    "{}:{}/{} sh {} d {} at {}",
                    names[*b],
                    any[*b],
                    major[*b],
                    shared[*b],
                    forest.depth(*b).unwrap_or(0),
                    c.join(",")
                )
            })
            .collect();
        let carried: usize = desc.iter().map(|b| any[*b]).sum();
        let jaws: Vec<&String> = sf_face::head::jaw_bones(&msb, &bsi, &bor)
            .iter()
            .filter_map(|j| names.get(*j))
            .collect();
        println!(
            "{stem}\t{head_names:?}\tcarried {carried}\t{}\tjaws {jaws:?}",
            d.join(" | ")
        );
    }
}
