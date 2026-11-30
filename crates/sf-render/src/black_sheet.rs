// SPDX-License-Identifier: GPL-3.0-or-later
//! The black-sheet verdicts of a scene's object textures (RENDER-01-07), made once per texture
//! and, for a whole map's objects, in parallel (PERF-01-VRAM).
//!
//! The rule (`texprep::is_black_sheet_cut_out`) reads decoded texels. A curated HD texture is a
//! 2048² BC7 block image, and its verdict costs a full software decode of mip 0: Greyfell's HD
//! scene build spent 26 of its 47 s (release) deciding the same textures again for every submesh
//! that draws them. The texels judged are still the drawn ones (the HD copy when HD is on): an
//! upscale can darken a faint edge, and the shipped file's verdict differs for about a hundred
//! of the campaign's HD tree and building textures.

use crate::scene::{Blend, Scene, TextureData};
use std::collections::BTreeMap;

/// Whether `data`'s texels make an opaque black sheet; a fully opaque texture never does, without
/// a decode.
pub fn is_black_sheet(data: &TextureData) -> bool {
    // The verdict is taken once, when the texels are in hand, and kept after their release
    // (PERF-01-RAM): a streamed texture answers it without pixels.
    if let Some(verdicts) = data.verdicts {
        return verdicts.black_sheet;
    }
    if data.is_fully_opaque() {
        return false;
    }
    let Ok(texels) = data.texels() else {
        return false;
    };
    is_black_sheet_texels(&texels, data.width as usize, data.height as usize)
}

/// [`is_black_sheet`] on a texture's mip-0 texels (the converter's own scan, PERF-01-RAM).
pub fn is_black_sheet_texels(texels: &[u8], width: usize, height: usize) -> bool {
    crate::texprep::is_black_sheet_cut_out(texels, width, height)
}

/// [`is_ground_decal_sheet`] on a texture's mip-0 texels (the converter's own scan).
pub fn is_ground_decal_sheet_texels(texels: &[u8], width: usize, height: usize) -> bool {
    if texels.as_chunks::<4>().0.iter().all(|px| px[3] == 255) {
        return false;
    }
    let (mut drawn, mut solid) = (0usize, 0usize);
    let mut luma = 0f64;
    for px in texels.as_chunks::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        drawn += 1;
        if px[3] == 255 {
            solid += 1;
        }
        luma += f64::from(px[0]) + f64::from(px[1]) + f64::from(px[2]);
    }
    if drawn == 0 || width == 0 || height == 0 {
        return false;
    }
    let total = texels.len() / 4;
    let holes = (total - drawn) as f64 / total as f64;
    let opaque_share = solid as f64 / drawn as f64;
    let mean = luma / (3.0 * drawn as f64);
    mean <= DECAL_SHEET_LUMA && opaque_share <= CUT_OUT_SOLID_SHARE && holes <= CUT_OUT_HOLE_SHARE
}

/// Whether `data` is a **ground decal's** texture: its whole quad is a dark, see-through wash —
/// mostly see-through texels, a picture that is not a solid one, and a dark mean colour.
///
/// The decal textures are the one family the black-sheet rule must not touch (round 45). The rule
/// exists for a cut-out whose faint edge keeps a black colour: drawn alpha-blended, that edge sits
/// at its own 1..19 % opacity and the black rim is gone (RENDER-01-07). A decal has no rim to fix —
/// it is a wash over the ground — and blending it with `SRCALPHA, INVSRCALPHA` paints its pictures
/// as a near-solid dark patch instead of the engine's multiply: the owner's rocks, monoliths and
/// gates stand in solid black ground patches (round 45). The decal element draws by its own rule
/// (`objects::append_part`: alpha-blended, `RENDER-01-29` §3), and the sheet rule leaves it alone.
///
/// Measured on the shipped textures (mip 0): the decals `worlditem_portal_decal` (64 % holes,
/// 36 % of the picture opaque, mean 46/255), `worlditem_obelisk_decal` (43 % holes, 57 % opaque,
/// mean 101), the ruin decals (50..87 % holes, 50 % opaque, mean 103), `landscape_swampground_decal`
/// (82 % holes, 6.5 % opaque, mean 72) — against the cut-outs the rule was written for, the dead
/// trees' cards (59 % holes, 39 % opaque, mean 100 under a black, translucent edge) and the
/// mountain pine's (84 % holes, 14 % opaque, mean 130).
pub fn is_ground_decal_sheet(data: &TextureData) -> bool {
    if let Some(verdicts) = data.verdicts {
        return verdicts.ground_decal;
    }
    if data.is_fully_opaque() {
        return false;
    }
    let Ok(texels) = data.texels() else {
        return false;
    };
    let (mut drawn, mut solid) = (0usize, 0usize);
    let mut luma = 0f64;
    for px in texels.as_chunks::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        drawn += 1;
        if px[3] == 255 {
            solid += 1;
        }
        luma += f64::from(px[0]) + f64::from(px[1]) + f64::from(px[2]);
    }
    if drawn == 0 {
        return false;
    }
    let total = texels.len() / 4;
    let holes = (total - drawn) as f64 / total as f64;
    let opaque_share = solid as f64 / drawn as f64;
    let mean = luma / (3.0 * drawn as f64);
    mean <= DECAL_SHEET_LUMA && opaque_share <= CUT_OUT_SOLID_SHARE && holes <= CUT_OUT_HOLE_SHARE
}

/// The mean channel at or below which a decal's picture reads as a dark wash (see
/// [`is_ground_decal_sheet`]): the shipped decals' 46..103, the cut-outs' own pictures 100..160.
const DECAL_SHEET_LUMA: f64 = 110.0;

/// The share of a texture's drawn texels that must be fully opaque for it to be a **cut-out**
/// rather than a wash: a leaf card, a hair card or a flag is a solid picture with a cut edge, a
/// ground decal's picture is mostly see-through (`worlditem_portal_decal` 35.9 % opaque,
/// `worlditem_obelisk_decal` 56.7 %, the ruin decals 50 %; the dead trees' cards 38.6 % — the
/// cut-out the black-sheet rule was written for, a solid picture under a black, translucent edge).
const CUT_OUT_SOLID_SHARE: f64 = 0.6;

/// The share of a texture's texels that must be a hole (alpha 0) for it to be a **cut-out**: a
/// leaf or a card is mostly air around a shape, a decal's wash is not (`worlditem_portal_decal`
/// 64 % holes, the ruin decals 50..87 % — but the dead trees' cards 59 %).
const CUT_OUT_HOLE_SHARE: f64 = 0.5;

/// The verdicts known so far, by scene texture index, and the materials waiting for one.
#[derive(Default)]
pub struct BlackSheets {
    known: BTreeMap<usize, bool>,
    /// While set, [`BlackSheets::ask`] queues the material instead of deciding now.
    deferring: bool,
    /// `(material, texture)` pairs queued while deferring.
    pending: Vec<(usize, usize)>,
    /// The names of the textures queued while deferring, by scene texture index: a verdict is
    /// made from the **file**, not from the scene's copy, so the copy can be dropped before the
    /// verdict (PERF-01-RAM: the build's texture bytes are released as it goes).
    queued: BTreeMap<usize, String>,
}

impl BlackSheets {
    /// Queue the verdicts from here until [`BlackSheets::settle`] (a whole map's objects).
    pub(crate) fn defer(&mut self) {
        self.deferring = true;
    }

    /// Note that texture `index` of the scene (named `name`) is drawn by an opaque material:
    /// its verdict is made at the next [`BlackSheets::settle`], from its file.
    pub(crate) fn queue(&mut self, index: usize, name: &str) {
        self.queued.entry(index).or_insert_with(|| name.to_string());
    }

    /// Material `material` (already in the scene) draws texture `texture` with the alpha test:
    /// turn it alpha-blended when the texture is a black sheet — now, or at the next settle.
    pub(crate) fn ask(&mut self, scene: &mut Scene, material: usize, texture: usize) {
        if self.deferring && !self.known.contains_key(&texture) {
            self.pending.push((material, texture));
            return;
        }
        let verdict = match self.known.get(&texture) {
            Some(v) => *v,
            None => {
                let v = scene
                    .textures
                    .get(texture)
                    .is_some_and(|t| !is_ground_decal_sheet(t) && is_black_sheet(t));
                self.known.insert(texture, v);
                v
            }
        };
        if verdict {
            blend(scene, material);
        }
    }

    /// Decide the queued textures, each once, over the machine's cores, then apply them; stop
    /// deferring. A queued texture whose copy the scene no longer holds (its pixels were
    /// released) is decided from the file `art` reads for it, which is the copy it held.
    pub fn settle(&mut self, scene: &mut Scene, art: &crate::art::Art) {
        // The files are read up front, one at a time, then judged over the cores: the art is
        // not shared between threads (its lookups are single-threaded).
        let names: Vec<String> = self
            .pending
            .iter()
            .map(|&(_, t)| t)
            .filter(|t| !self.known.contains_key(t))
            .filter(|t| scene.textures.get(*t).is_none_or(|d| !judged_in_place(d)))
            .filter_map(|t| self.queued.get(&t).cloned())
            .collect();
        let mut read: std::collections::HashMap<String, Option<TextureData>> =
            std::collections::HashMap::new();
        for name in &names {
            if !read.contains_key(name) {
                read.insert(name.clone(), art.texture(name));
            }
        }
        let texture = |name: &str| read.get(name).cloned().flatten();
        self.settle_with(scene, &texture);
    }

    /// [`BlackSheets::settle`] with the file a released texture is read from given as a
    /// function (the tests' scenes have no install).
    fn settle_with(
        &mut self,
        scene: &mut Scene,
        texture: &(dyn Fn(&str) -> Option<TextureData> + Sync),
    ) {
        self.deferring = false;
        let mut todo: Vec<usize> = self
            .pending
            .iter()
            .map(|&(_, t)| t)
            .filter(|t| !self.known.contains_key(t))
            .collect();
        todo.sort_unstable();
        todo.dedup();
        // The ones the scene still holds are judged as they are; the rest, from their file.
        let (held, gone): (Vec<usize>, Vec<usize>) = todo
            .iter()
            .copied()
            .partition(|t| scene.textures.get(*t).is_some_and(judged_in_place));
        let mut verdicts = decide_parallel(&scene.textures, &held);
        let names: Vec<String> = gone
            .iter()
            .map(|t| self.queued.get(t).cloned().unwrap_or_default())
            .collect();
        verdicts.extend(decide_named(texture, &names));
        let order: Vec<usize> = held.into_iter().chain(gone).collect();
        self.known.extend(order.into_iter().zip(verdicts));
        self.queued.clear();
        for (material, index) in std::mem::take(&mut self.pending) {
            if self.known.get(&index).copied().unwrap_or(false) {
                blend(scene, material);
            }
        }
    }
}

/// Whether the scene's copy of a texture answers its verdict itself: it still holds its pixels, or
/// it carries the verdicts its file gave (a streamed texture, PERF-01-RAM). Those verdicts are the
/// ones a read of the file would give again (they are a pure function of the file), so the file is
/// not read a second time (perf-r68: Greyfell's 437 queued textures were read and decoded again
/// one after another, 2.4 s of the build); a released copy without them is judged from its file.
fn judged_in_place(texture: &TextureData) -> bool {
    !texture.pixels_released() || texture.verdicts.is_some()
}

fn blend(scene: &mut Scene, material: usize) {
    if let Some(m) = scene.materials.get_mut(material) {
        if m.blend == Blend::Opaque {
            m.blend = Blend::Alpha;
            m.coverage_sheet = true;
        }
    }
}

/// [`is_black_sheet`] of `textures[i]` for each `i` of `indices`, in order, the work split over
/// the available cores. The verdict of one texture does not depend on another, so the split
/// cannot change an answer. A ground decal's texture is never a black sheet (round 45,
/// [`is_ground_decal_sheet`]).
fn decide_parallel(textures: &[TextureData], indices: &[usize]) -> Vec<bool> {
    let one = |i: &usize| {
        textures
            .get(*i)
            .is_some_and(|t| !is_ground_decal_sheet(t) && is_black_sheet(t))
    };
    over_cores(indices, one)
}

/// [`decide_parallel`] for textures the scene no longer holds: each is read from its file as the
/// build read it ([`crate::art::Art::texture`]), judged, and dropped again, so a map's verdicts
/// cost one texture's bytes at a time rather than the whole map's.
fn decide_named(
    texture: &(dyn Fn(&str) -> Option<TextureData> + Sync),
    names: &[String],
) -> Vec<bool> {
    let one = |name: &String| {
        texture(name).is_some_and(|t| !is_ground_decal_sheet(&t) && is_black_sheet(&t))
    };
    over_cores(names, one)
}

/// `one` over `items`, in order, split over the available cores (the answers do not depend on
/// each other, so the split cannot change one).
fn over_cores<T: Sync, F: Fn(&T) -> bool + Sync>(items: &[T], one: F) -> Vec<bool> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(items.len())
        .max(1);
    if workers <= 1 {
        return items.iter().map(one).collect();
    }
    let chunk = items.len().div_ceil(workers);
    std::thread::scope(|s| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| s.spawn(|| part.iter().map(&one).collect::<Vec<bool>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::scene::{Material, TexturePixels};

    /// A **cut-out** as the shipped ones are (the dead trees' branch cards): a solid picture
    /// (31.6 % of the texture, fully opaque) under a black, translucent edge (14.6 %, alpha 20),
    /// the rest holes (53.6 %).
    fn card(name: &str) -> TextureData {
        card_with(name, 152)
    }

    /// [`card`] with `black` of its 150 edge texels black.
    fn card_with(name: &str, black: usize) -> TextureData {
        let mut px = vec![0u8; 32 * 32 * 4];
        for (i, p) in px.chunks_mut(4).enumerate() {
            let (alpha, luma) = match i {
                0..=323 => (255, 200),
                324..=473 => (20, if i < 324 + black { 0 } else { 200 }),
                474..=1023 => (0, 0),
                _ => (17, 10),
            };
            p.copy_from_slice(&[luma, luma, luma, alpha]);
        }
        TextureData {
            name: name.to_string(),
            width: 32,
            height: 32,
            pixels: TexturePixels::Rgba8(px),
            verdicts: None,
        }
    }

    fn scene_with(textures: Vec<TextureData>, materials: usize) -> Scene {
        let mut scene = Scene::empty();
        scene.textures = textures;
        for _ in 0..materials {
            scene
                .materials
                .push(Material::flat(Some("m".to_string()), [1.0; 4]));
        }
        scene
    }

    /// A ground decal's texture as the shipped ones are: a dark wash with holes, a black texture
    /// alpha and no fully opaque texel (`worlditem_portal_decal`: 46/255 mean, 35.9 % drawn).
    fn decal(name: &str) -> TextureData {
        let mut px = vec![0u8; 16 * 16 * 4];
        for (i, p) in px.chunks_mut(4).enumerate() {
            let (alpha, luma) = match i {
                0..=90 => (255, 46),
                91..=200 => (20, 10),
                201..=240 => (0, 0),
                _ => (17, 10),
            };
            p.copy_from_slice(&[luma, luma, luma, alpha]);
        }
        TextureData {
            name: name.to_string(),
            width: 16,
            height: 16,
            pixels: TexturePixels::Rgba8(px),
            verdicts: None,
        }
    }

    #[test]
    fn a_ground_decals_dark_wash_is_not_a_black_sheet() {
        // Round 45: the decal element has its own rule (`objects::append_part`, alpha-blended,
        // RENDER-01-29 §3). The black-sheet rule read the decal's black texture alpha as a
        // cut-out's rim and blended the whole quad, which painted the owner's rocks, monoliths
        // and gates as solid black ground patches.
        let d = decal("worlditem_portal_decal");
        assert!(is_black_sheet(&d), "the raw rule would blend it");
        assert!(is_ground_decal_sheet(&d));
        let mut scene = scene_with(vec![d], 1);
        let mut sheets = BlackSheets::default();
        sheets.ask(&mut scene, 0, 0);
        assert_eq!(scene.materials[0].blend, Blend::Opaque);
        // A cut-out (the dead trees' cards) keeps its verdict: a black rim under the alpha test
        // is what the rule exists for.
        let card = card("nature_tree_burned_large_id2");
        let mut scene = scene_with(vec![card], 1);
        let mut sheets = BlackSheets::default();
        sheets.ask(&mut scene, 0, 0);
        assert_eq!(scene.materials[0].blend, Blend::Alpha);
    }

    #[test]
    fn deferred_and_immediate_verdicts_agree() {
        let textures = vec![card("black"), card_with("leaf", 0), card("black2")];
        let pairs = [(0, 0), (1, 1), (2, 2), (3, 0), (4, 1)];
        let mut now = scene_with(textures.clone(), 5);
        let mut immediate = BlackSheets::default();
        for (m, t) in pairs {
            immediate.ask(&mut now, m, t);
        }
        let mut later = scene_with(textures, 5);
        let mut deferred = BlackSheets::default();
        deferred.defer();
        for (m, t) in pairs {
            deferred.ask(&mut later, m, t);
        }
        assert!(later.materials.iter().all(|m| m.blend == Blend::Opaque));
        // Every texture here is held by the scene, so the verdicts need no file: the source is
        // never asked.
        let no_files = |_: &str| None;
        deferred.settle_with(&mut later, &no_files);
        let blends = |s: &Scene| s.materials.iter().map(|m| m.blend).collect::<Vec<_>>();
        assert_eq!(blends(&now), blends(&later));
        assert_eq!(
            blends(&later),
            [
                Blend::Alpha,
                Blend::Opaque,
                Blend::Alpha,
                Blend::Alpha,
                Blend::Opaque
            ]
        );
    }

    #[test]
    fn a_released_texture_with_its_verdicts_is_judged_without_its_file() {
        let held = vec![card("black"), card_with("leaf", 0)];
        let mut released = held.clone();
        for t in &mut released {
            t.release_pixels();
        }
        assert!(released
            .iter()
            .all(|t| t.pixels_released() && t.verdicts.is_some()));
        let pairs = [(0, 0), (1, 1)];
        let run = |textures: Vec<TextureData>,
                   files: &(dyn Fn(&str) -> Option<TextureData> + Sync)| {
            let mut scene = scene_with(textures, 2);
            let mut sheets = BlackSheets::default();
            sheets.defer();
            for (m, t) in pairs {
                sheets.queue(t, if t == 0 { "black" } else { "leaf" });
                sheets.ask(&mut scene, m, t);
            }
            sheets.settle_with(&mut scene, files);
            scene.materials.iter().map(|m| m.blend).collect::<Vec<_>>()
        };
        // The released copies answer from their verdicts: the files are never read.
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let count = |_: &str| {
            asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            None
        };
        let from_verdicts = run(released, &count);
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 0);
        // The same answers as the copies that still hold their texels.
        assert_eq!(from_verdicts, run(held, &|_: &str| None));
        assert_eq!(from_verdicts, [Blend::Alpha, Blend::Opaque]);
    }

    #[test]
    fn the_parallel_split_keeps_the_order() {
        let textures: Vec<_> = (0..37)
            .map(|i| {
                if i % 3 == 0 {
                    card("t")
                } else {
                    card_with("t", 0)
                }
            })
            .collect();
        let indices: Vec<usize> = (0..37).rev().collect();
        let want: Vec<bool> = indices.iter().map(|i| i % 3 == 0).collect();
        assert_eq!(decide_parallel(&textures, &indices), want);
    }
}
