// SPDX-License-Identifier: GPL-3.0-or-later
//! The `0x35` corpus census: the lightmap raster.
//!
//! Chunk `0x35` was carried as an opaque blob. This wave closes its **framing** and measures
//! what the raster is, with a falsifiable check and its own nulls
//! (`evidence/wave-ak-04-mapbytes.md`):
//!
//! * the payload closes as `{prefix} + u32 width + u32 height + width·height·3` RGB bytes —
//!   **121 of the 181** corpus maps carry exactly one such chunk and **every one** closes on
//!   **128 × 128 × 3 = 49,152 B**, with the tuple **uniquely** located;
//! * the raster **does not scale with the map** (a 256², a 512² and a 1024² map carry the same
//!   block), so the engine must address it at the map's own scale-down;
//! * and at that frame — and at no other — the raster's uniform-colour region coincides with
//!   the map's own void region.
//!
//! Every number below is **measured** on the corpus and pinned with its own null, so a wrong
//! reading cannot pass.
//!
//! The corpus tests skip when `SPELLFORCE_CORPUS` is unset or not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_map::{Lightmap, MapDocument};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The 181 documented samples: `map\` (158) plus `Editor\maps\` (23), walked by
/// [`sf_map::census`] — the reader's own recursive traversal.
fn corpus_maps(corpus: &std::path::Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let Ok(c) = sf_map::census(&corpus.join(rel)) else {
            continue;
        };
        for row in &c.files {
            files.push(PathBuf::from(&row.path));
        }
    }
    files.sort();
    files.dedup();
    files
}

fn corpus_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// One map's lightmap facts.
struct Facts {
    name: String,
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    /// The map's void mask at the raster's own resolution (a texel is void when more than half
    /// of the cells it covers are void, i.e. a height byte of zero).
    void: Vec<bool>,
}

fn facts_for(path: &std::path::Path) -> Option<Facts> {
    let doc = MapDocument::load(path).expect("a readable map");
    let lm = doc.views.lightmap.as_ref()?;
    let side = doc
        .views
        .tile_layer
        .as_ref()
        .expect("a tile layer")
        .map_size as usize;
    let w = lm.width as usize;
    let h = lm.height as usize;
    let k = side / h.max(1);
    let mut void = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut n = 0usize;
            let mut tot = 0usize;
            for yy in (y * k)..((y + 1) * k) {
                for xx in (x * k)..((x + 1) * k) {
                    tot += 1;
                    if lm_void(&doc, xx, yy) {
                        n += 1;
                    }
                }
            }
            void[y * w + x] = tot > 0 && n * 2 > tot;
        }
    }
    Some(Facts {
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        width: w,
        height: h,
        pixels: lm.pixels.clone(),
        void,
    })
}

/// The heightmap byte at `(x, y)`; `0` is the void (the map's own "no terrain here").
fn lm_void(doc: &MapDocument, x: usize, y: usize) -> bool {
    let hm = doc.views.tile_layer.as_ref().expect("a tile layer");
    hm.tile_at(x, y).map(|h| h == 0).unwrap_or(false)
}

/// The modal colour of the raster, and the mask of the texels that carry it.
fn modal_mask(pixels: &[u8], w: usize, h: usize) -> (Vec<u8>, Vec<bool>) {
    let mut counts: BTreeMap<[u8; 3], usize> = BTreeMap::new();
    for i in 0..(w * h) {
        let px = [
            *pixels.get(i * 3).unwrap_or(&0),
            *pixels.get(i * 3 + 1).unwrap_or(&0),
            *pixels.get(i * 3 + 2).unwrap_or(&0),
        ];
        *counts.entry(px).or_insert(0) += 1;
    }
    let (modal, _) = counts
        .into_iter()
        .max_by_key(|(px, n)| (*n, std::cmp::Reverse(*px)))
        .expect("a raster");
    let mut mask = vec![false; w * h];
    for (i, m) in mask.iter_mut().enumerate() {
        let px = [
            *pixels.get(i * 3).unwrap_or(&0),
            *pixels.get(i * 3 + 1).unwrap_or(&0),
            *pixels.get(i * 3 + 2).unwrap_or(&0),
        ];
        *m = px == modal;
    }
    (modal.to_vec(), mask)
}

/// The intersection over union of two masks.
fn iou(a: &[bool], b: &[bool]) -> f64 {
    let mut inter = 0usize;
    let mut union = 0usize;
    for i in 0..a.len().min(b.len()) {
        if a[i] && b[i] {
            inter += 1;
        }
        if a[i] || b[i] {
            union += 1;
        }
    }
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

/// The mask's own outline: a texel of the mask with a non-mask 4-neighbour.
fn boundary(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut b = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if !mask[i] {
                continue;
            }
            let mut edge = false;
            if x > 0 && !mask[i - 1] {
                edge = true;
            }
            if x + 1 < w && !mask[i + 1] {
                edge = true;
            }
            if y > 0 && !mask[i - w] {
                edge = true;
            }
            if y + 1 < h && !mask[i + w] {
                edge = true;
            }
            b[i] = edge;
        }
    }
    b
}

/// The mask dilated by one texel in the four directions (no wrap-around).
fn dilate(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut d = mask.to_vec();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if !mask[i] {
                continue;
            }
            if x > 0 {
                d[i - 1] = true;
            }
            if x + 1 < w {
                d[i + 1] = true;
            }
            if y > 0 {
                d[i - w] = true;
            }
            if y + 1 < h {
                d[i + w] = true;
            }
        }
    }
    d
}

/// The frame test: the fraction of the raster's own outline that lies within one texel of the
/// map's void outline.
fn edge_score(rgb: &[bool], w: usize, h: usize, void: &[bool]) -> f64 {
    let rb = boundary(rgb, w, h);
    let mb = boundary(void, w, h);
    let near = dilate(&mb, w, h);
    let hit = rb
        .iter()
        .zip(near.iter())
        .filter(|(a, b)| **a && **b)
        .count();
    let n = rb.iter().filter(|x| **x).count();
    if n == 0 {
        0.0
    } else {
        hit as f64 / n as f64
    }
}

/// The null permutation: a fixed odd-stride walk over the texels (a permutation, because the
/// stride is odd and the raster has a power-of-two number of texels).
fn stride_walk(n: usize) -> Vec<usize> {
    let mut out = Vec::with_capacity(n);
    let mut i = 0usize;
    while out.len() < n {
        out.push(i);
        i = (i + 7919) % n.max(1);
    }
    out
}

/// The raster with its texels permuted by the null walk.
fn shuffled_pixels(pixels: &[u8], w: usize, h: usize) -> Vec<u8> {
    let order = stride_walk(w * h);
    let mut out = vec![0u8; w * h * 3];
    for (dst, src) in order.iter().enumerate() {
        for c in 0..3 {
            out[dst * 3 + c] = *pixels.get(src * 3 + c).unwrap_or(&0);
        }
    }
    out
}

/// The mean absolute difference to the right-hand neighbour of the red channel: a smooth image
/// scores low, a shuffled one high.
fn roughness(pixels: &[u8], w: usize, h: usize) -> f64 {
    let mut sum = 0f64;
    let mut n = 0f64;
    for y in 0..h {
        for x in 0..w {
            if x + 1 >= w {
                continue;
            }
            let a = pixels.get((y * w + x) * 3).copied().unwrap_or(0) as f64;
            let b = pixels.get((y * w + x + 1) * 3).copied().unwrap_or(0) as f64;
            sum += (a - b).abs();
            n += 1.0;
        }
    }
    if n == 0.0 {
        0.0
    } else {
        sum / n
    }
}

/// The chunk closes as a prefix plus a unique `width`/`height` tuple plus the RGB raster — and
/// the raster does not scale with the map.
#[test]
fn the_lightmap_closes_as_a_128_by_128_rgb_raster() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let maps = corpus_maps(&corpus);
    assert_eq!(maps.len(), 181, "the 181 documented samples");

    let mut with = 0usize;
    let mut versions: BTreeMap<u16, usize> = BTreeMap::new();
    let mut sides: BTreeMap<usize, usize> = BTreeMap::new();
    let mut prefixes: BTreeSet<usize> = BTreeSet::new();
    let mut distinct_prefixes: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut raster_bytes: BTreeSet<usize> = BTreeSet::new();
    let mut instances = 0usize;

    for path in &maps {
        let doc = MapDocument::load(path).expect("a readable map");
        let n = doc.chunks.iter().filter(|c| c.id & 0xFFFF == 0x35).count();
        instances += n;
        if n == 0 {
            continue;
        }
        with += 1;
        assert_eq!(n, 1, "{}: exactly one 0x35 chunk per map", path.display());
        let lm = doc.views.lightmap.as_ref().expect("a lightmap view");
        assert_eq!(lm.width, 128, "the raster width");
        assert_eq!(lm.height, 128, "the raster height");
        assert_eq!(lm.pixels.len(), 128 * 128 * 3, "the raster size");
        raster_bytes.insert(lm.pixels.len());
        prefixes.insert(lm.prefix.len());
        distinct_prefixes.insert(lm.prefix.clone());
        *versions
            .entry(
                doc.chunks
                    .iter()
                    .find(|c| c.id & 0xFFFF == 0x35)
                    .unwrap()
                    .version,
            )
            .or_insert(0) += 1;
        let side = doc
            .views
            .tile_layer
            .as_ref()
            .expect("a tile layer")
            .map_size as usize;
        *sides.entry(side).or_insert(0) += 1;
        // The prefix is preserved verbatim: it is the part the format does not close on.
        assert!(
            lm.prefix.len() >= 40 && lm.prefix.len() <= 160,
            "{}: the prefix is {} B",
            path.display(),
            lm.prefix.len()
        );
    }

    assert_eq!(with, 121, "the maps that carry a lightmap");
    assert_eq!(instances, 121, "one lightmap chunk per carrying map");
    assert_eq!(raster_bytes.len(), 1, "one raster size only");
    assert_eq!(raster_bytes.iter().next().copied(), Some(49_152));
    assert_eq!(
        versions.keys().copied().collect::<Vec<_>>(),
        vec![2, 4],
        "the chunk versions"
    );
    assert_eq!(versions.get(&2).copied(), Some(12));
    assert_eq!(versions.get(&4).copied(), Some(109));
    // The raster does NOT scale with the map: 256, 512 and 1024 all carry the same 128x128.
    assert_eq!(sides.get(&256).copied(), Some(18));
    assert_eq!(sides.get(&512).copied(), Some(102));
    assert_eq!(sides.get(&1024).copied(), Some(1));
    assert_eq!(prefixes.len(), 18, "the distinct prefix lengths");
    assert_eq!(distinct_prefixes.len(), 111, "the distinct prefixes");
}

/// The framing is *located*, not assumed: a payload with two closing tuples is refused, and a
/// truncated one is an error — never a panic, never a mis-slice.
#[test]
fn the_lightmap_framing_is_located_not_assumed() {
    // A well-formed payload: a 3-byte prefix, the tuple, 2x2 RGB.
    let mut p = vec![1u8, 2, 3];
    p.extend_from_slice(&2u32.to_le_bytes());
    p.extend_from_slice(&2u32.to_le_bytes());
    p.extend_from_slice(&[9u8; 12]);
    let lm = Lightmap::parse(0x35, &p).expect("a closed payload");
    assert_eq!(lm.width, 2);
    assert_eq!(lm.height, 2);
    assert_eq!(lm.prefix, vec![1, 2, 3]);
    assert_eq!(lm.pixels.len(), 12);
    assert_eq!(lm.texel(1, 1), Some([9, 9, 9]));
    assert_eq!(lm.texel(2, 0), None);

    // Two closing tuples: refused, not guessed. The two tuples must not overlap, or the
    // second one's width word would inherit the first one's zero bytes: here the first tuple
    // is (4, 1) at offset 0 and the second is (1, 1) at offset 9, and both leave exactly the
    // 20-byte payload's remainder.
    let mut two = Vec::new();
    two.extend_from_slice(&4u32.to_le_bytes());
    two.extend_from_slice(&1u32.to_le_bytes());
    two.push(0);
    two.extend_from_slice(&1u32.to_le_bytes());
    two.extend_from_slice(&1u32.to_le_bytes());
    two.extend_from_slice(&[8u8; 3]);
    assert_eq!(two.len(), 20);
    assert!(
        Lightmap::parse(0x35, &two).is_err(),
        "two tuples are a refusal"
    );

    // Truncations and junk: an error, never a panic.
    for cut in 0..p.len() {
        let r = Lightmap::parse(0x35, p.get(..cut).unwrap_or(&[]));
        assert!(r.is_err(), "a truncation at {cut} must fail");
    }
    assert!(Lightmap::parse(0x35, &[]).is_err());
    assert!(Lightmap::parse(0x35, &[0u8; 64]).is_err());
}

/// The raster is an image **of its own map**: at the map's scale-down frame its uniform-colour
/// region is the map's void region — and at no other frame.
#[test]
fn the_raster_agrees_with_its_own_map_at_the_scale_down_frame() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let maps = corpus_maps(&corpus);
    let mut facts = Vec::new();
    for path in &maps {
        if let Some(f) = facts_for(path) {
            facts.push(f);
        }
    }
    assert_eq!(facts.len(), 121, "the maps that carry a lightmap");

    // The crate's own accessor must read the map's cell at the scale-down frame.
    {
        let doc = MapDocument::load(&maps[0]).expect("a readable map");
        let side = doc
            .views
            .tile_layer
            .as_ref()
            .expect("a tile layer")
            .map_size as usize;
        let lm = doc.views.lightmap.as_ref().expect("a lightmap");
        let (x, y) = (17usize, 29usize);
        let expect = lm.texel(x * lm.width as usize / side, y * lm.height as usize / side);
        assert_eq!(
            doc.views.lightmap_texel_at(x, y, side),
            expect,
            "the accessor reads the map's cell at the scale-down frame"
        );
        assert_eq!(
            doc.views.lightmap_texel_at(side, 0, side),
            None,
            "a cell outside the map names no texel"
        );
    }

    let mut identity = Vec::new();
    let mut transposed = Vec::new();
    let mut flipped = Vec::new();
    let mut shuffled = Vec::new();
    let mut against_land = Vec::new();
    let mut edge_identity = Vec::new();
    let mut edge_transposed = Vec::new();
    let mut edge_shifted = Vec::new();
    let mut edge_shuffled = Vec::new();
    let mut rough_real = Vec::new();
    let mut rough_null = Vec::new();

    for f in &facts {
        let w = f.width;
        let h = f.height;
        let (_modal, mask) = modal_mask(&f.pixels, w, h);
        identity.push(iou(&mask, &f.void));
        against_land.push(iou(&mask, &f.void.iter().map(|v| !v).collect::<Vec<_>>()));

        // the wrong frames: transposed, flipped, and shifted by one texel
        let mut tr = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                tr[y * w + x] = mask[x * h + y];
            }
        }
        transposed.push(iou(&tr, &f.void));
        let mut fl = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                fl[y * w + x] = mask[y * w + (w - 1 - x)];
            }
        }
        flipped.push(iou(&fl, &f.void));

        // the null: the same raster, its texels permuted
        let sh = shuffled_pixels(&f.pixels, w, h);
        let (_sm, smask) = modal_mask(&sh, w, h);
        shuffled.push(iou(&smask, &f.void));

        // the sub-texel frame test
        edge_identity.push(edge_score(&mask, w, h, &f.void));
        edge_transposed.push(edge_score(&tr, w, h, &f.void));
        let mut shifted = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                shifted[y * w + x] = if x + 1 < w {
                    mask[y * w + x + 1]
                } else {
                    false
                };
            }
        }
        edge_shifted.push(edge_score(&shifted, w, h, &f.void));
        edge_shuffled.push(edge_score(&smask, w, h, &f.void));

        rough_real.push(roughness(&f.pixels, w, h));
        rough_null.push(roughness(&sh, w, h));
    }

    let mean = |v: &Vec<f64>| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let above = |v: &Vec<f64>, t: f64| v.iter().filter(|x| **x > t).count();

    println!(
        "lightmap frames over {} maps: identity IoU {:.4} ({} > 0.5) | shuffled {:.4} | \
         transposed {:.4} | flipped {:.4} | vs land {:.4} | edge: identity {:.4} | \
         transposed {:.4} | shifted+1 {:.4} | shuffled {:.4}",
        facts.len(),
        mean(&identity),
        above(&identity, 0.5),
        mean(&shuffled),
        mean(&transposed),
        mean(&flipped),
        mean(&against_land),
        mean(&edge_identity),
        mean(&edge_transposed),
        mean(&edge_shifted),
        mean(&edge_shuffled),
    );
    println!(
        "lightmap roughness: real min {:.3} max {:.3} mean {:.3} | shuffled null min {:.3} \
         max {:.3} mean {:.3}",
        rough_real.iter().cloned().fold(f64::INFINITY, f64::min),
        rough_real.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
        mean(&rough_real),
        rough_null.iter().cloned().fold(f64::INFINITY, f64::min),
        rough_null.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
        mean(&rough_null),
    );

    // The region test: the uniform-colour region is the map's VOID region.
    assert!(
        (mean(&identity) - 0.8629).abs() < 0.002,
        "the identity frame's mean IoU is {}",
        mean(&identity)
    );
    assert_eq!(above(&identity, 0.5), 120, "120 of 121 maps agree");
    assert!(
        mean(&against_land) < 0.01,
        "the competing reading (the uniform region is the land) is {}",
        mean(&against_land)
    );
    assert_eq!(above(&against_land, 0.5), 0, "the land reading never wins");
    // The nulls.
    assert!(
        mean(&shuffled) < 0.30,
        "the shuffled raster's mean IoU is {}",
        mean(&shuffled)
    );
    assert!(
        mean(&transposed) < mean(&identity) - 0.20,
        "the transposed frame is {}",
        mean(&transposed)
    );
    assert!(
        mean(&flipped) < mean(&identity) - 0.20,
        "the flipped frame is {}",
        mean(&flipped)
    );

    // The frame test, at a texel's resolution: the raster's own outline against the map's.
    assert!(
        (mean(&edge_identity) - 0.5319).abs() < 0.005,
        "the identity frame's mean edge score is {}",
        mean(&edge_identity)
    );
    assert!(
        mean(&edge_transposed) < 0.30,
        "the transposed frame's mean edge score is {}",
        mean(&edge_transposed)
    );
    assert!(
        mean(&edge_shifted) < mean(&edge_identity) - 0.05,
        "a one-texel shift costs the frame: {}",
        mean(&edge_shifted)
    );
    assert!(
        mean(&edge_shuffled) < 0.15,
        "the shuffled raster's mean edge score is {}",
        mean(&edge_shuffled)
    );

    // The raster is a smooth image, not noise: every map is smoother than its own shuffle.
    for (i, (r, n)) in rough_real.iter().zip(rough_null.iter()).enumerate() {
        assert!(
            r < n,
            "map {i}: the raster is rougher ({r}) than its own shuffle ({n})"
        );
    }
}

/// The raster carries the map's *variant*, not only its shape: the `_dark` / `_light` pairs of
/// one map stem share the terrain's outline and differ in the raster's values.
#[test]
fn the_dark_and_light_variants_share_the_outline_and_differ_in_the_values() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let maps = corpus_maps(&corpus);
    let mut facts = BTreeMap::new();
    for path in &maps {
        if let Some(f) = facts_for(path) {
            facts.insert(f.name.clone(), f);
        }
    }

    let mut pairs = 0usize;
    let mut same_outline = 0usize;
    let mut min_diff = usize::MAX;
    let mut max_diff = 0usize;
    let mut total_diff = 0usize;
    for (name, f) in &facts {
        if !name.contains("_dark") {
            continue;
        }
        let other = name.replace("_dark", "_light");
        let Some(g) = facts.get(&other) else {
            continue;
        };
        pairs += 1;
        if f.void == g.void {
            same_outline += 1;
        }
        let mut diff = 0usize;
        for i in 0..(f.pixels.len() / 3) {
            let a = &f.pixels[i * 3..i * 3 + 3];
            let b = &g.pixels[i * 3..i * 3 + 3];
            if a != b {
                diff += 1;
            }
        }
        let texels = diff;
        min_diff = min_diff.min(texels);
        max_diff = max_diff.max(texels);
        total_diff += texels;
    }
    assert_eq!(pairs, 39, "the _dark/_light pairs");
    assert_eq!(same_outline, 38, "the pairs share the terrain's outline");
    assert_eq!(min_diff, 1, "the least a pair differs by");
    assert_eq!(max_diff, 14_160, "the most a pair differs by");
    assert!(
        (total_diff as f64 / pairs as f64 - 2711.5).abs() < 1.0,
        "the pairs differ in {} texels on average",
        total_diff as f64 / pairs as f64
    );
}

/// There is **no second page and no per-vertex reference**: the lightmap is one chunk, and no
/// other chunk in the corpus carries a second 49,152-byte raster.
#[test]
fn there_is_no_second_page_and_no_per_vertex_reference() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let maps = corpus_maps(&corpus);
    let mut chunk_ids: BTreeSet<u16> = BTreeSet::new();
    let mut raster_sized: BTreeSet<u16> = BTreeSet::new();
    let mut with_35 = 0usize;
    let mut with_3b_and_35 = 0usize;
    let mut with_3b_only = 0usize;
    let mut coop = 0usize;
    let mut coop_with_3b = 0usize;
    for path in &maps {
        let doc = MapDocument::load(path).expect("a readable map");
        let has35 = doc.chunks.iter().any(|c| c.id & 0xFFFF == 0x35);
        let has3b = doc.chunks.iter().any(|c| c.id & 0xFFFF == 0x3B);
        if has35 {
            with_35 += 1;
            if has3b {
                with_3b_and_35 += 1;
            }
        } else if has3b {
            with_3b_only += 1;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.starts_with("Coop") {
            coop += 1;
            if has3b {
                coop_with_3b += 1;
            }
        }
        for c in &doc.chunks {
            chunk_ids.insert(c.base_id);
            // A second page would be another payload of the lightmap's own size: the raster is
            // 49,152 B and the prefix makes the chunk 49,200..49,320 B.
            if (49_152..=49_320).contains(&c.payload.len()) {
                raster_sized.insert(c.base_id);
            }
        }
    }
    assert_eq!(with_35, 121, "the maps that carry a lightmap");
    assert_eq!(
        raster_sized.iter().copied().collect::<Vec<_>>(),
        vec![0x35],
        "only the lightmap carries a raster-sized payload"
    );
    let _ = chunk_ids.len();
    // The 48-byte block `0x3B` co-occurs with the lightmap in 93 of 121 maps — but that is a
    // map-family effect, not a lightmap reference: it is in 91 of 91 Coop maps and in none of
    // the 28 non-Coop lightmap maps.
    assert_eq!(with_3b_and_35, 93, "the maps carrying both 0x35 and 0x3B");
    assert_eq!(with_3b_only, 0, "no map carries 0x3B without 0x35");
    assert_eq!(coop, 91, "the Coop maps");
    assert_eq!(coop_with_3b, 91, "every Coop map carries 0x3B");
}
