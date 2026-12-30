// SPDX-License-Identifier: GPL-3.0-or-later
//! Footprint shapes by race (ours, `docs/spec/TRACES-01.md` rule TRACES-01-10, feet236 step 2).
//!
//! Our own small height pictures (`crates/sf-render/assets/feet`, 128 x 128, painted by
//! `tools/feet/foot_shapes.py`): the press depth of a footprint, 0 (ground untouched) to 255 (the
//! deepest press), left foot and its mirror. A figure stamps the shape of its race; the print's
//! size, position, depth, life and counts are the approved ones, only the shape inside changes.
//!
//! A race is the creature table's (chunk 2005) `Race` number. Mixed races (an "MP Enemies"
//! goblin beside a skeleton, a bear in the demon race, a player pet, the prisoner and tutorial
//! buckets) take the shape of their body's home race: the race with the most units wearing the
//! same body item (the chest slot's item of `unit_equipment`, chunk 2025), computed from the unit
//! catalog at load; a tie goes to the lowest race number. Three data rules keep the count honest,
//! all from the tables, never from a unit's or mesh's name:
//!
//! * a unit whose creature row (`CreoID`) is worn in three or more different body items is a
//!   placeholder figure (the merchant and test puppets borrow one creature row for dozens of
//!   bodies): it does not vote;
//! * units of the mixed races ([`MIXED_RACES`]) do not vote while any other race wears the body,
//!   so an ice bear in the small-dragon race cannot make that body draconic; when only mixed
//!   races wear a body they vote (a lizardman's own body stays the lizardman's);
//! * a body nobody real wears (only merchant/test placeholders) takes the default, boots.
//!
//! A second, small table ([`BODY_SHAPES`]) names bodies whose race says nothing (the ghost
//! drakeling and goblin ghost whose home races are goblin and spectre, the dark elf swarm bat
//! that carries a player race, the elementals whose race mixes air, earth and fire bodies, the
//! six titan bodies that carry the player races, the beastman and the succubus); each row
//! carries its reason. It is checked after the race shape for the unit's body item.

use std::collections::{BTreeMap, BTreeSet};

use sf_game::UnitCatalog;

/// One painted footprint shape (a left foot; the right is its mirror in the next layer).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum FootShape {
    /// Bare foot, five toes.
    Bare5 = 0,
    /// Broad bare foot, three toes.
    Bare3 = 1,
    /// Clawed foot: three clawed toes on a pad.
    Claw = 2,
    /// Bony foot: heel, thin metatarsals, toes in phalanges.
    Bony = 3,
    /// Boot: the painted boot, joined sole, slightly pressed waist.
    Boot = 4,
    /// Animal paw: four toes and a three-lobed pad.
    Paw = 5,
    /// Cloven hoof: two lobes.
    ClovenHoof = 6,
}

/// Every shape, in the order of the texture's layers.
pub const SHAPES: [FootShape; 7] = [
    FootShape::Bare5,
    FootShape::Bare3,
    FootShape::Claw,
    FootShape::Bony,
    FootShape::Boot,
    FootShape::Paw,
    FootShape::ClovenHoof,
];

/// The pictures' size in texels (one layer each).
pub const SHAPE_SIZE: u32 = 128;
/// Texture layers: each shape's left and right pictures.
pub const SHAPE_LAYERS: u32 = 14;
/// The mip levels of one layer: 128, 64, 32, 16, 8 and 4 texels. The chain stops at 4 x 4
/// because every level keeps a one-texel zero border: a 2 x 2 or 1 x 1 level has no interior
/// texel left for the averaged height. Each level is the box average of the one above, with
/// its border zeroed and the interior scaled (capped at 255) so the layer's mean press depth
/// is kept; the GPU samples with `textureSampleGrad` and linear mip filtering.
pub const SHAPE_MIP_LEVELS: u32 = 6;

/// Races that are buckets holding figures of other races (MP waves, prisoners, pets, tutorials,
/// quest NPCs, test/egg races, and the demon/small-dragon/lizardman races that carry foreign
/// bodies too). Researched from the race table and the unit rows; a unit of one of these takes
/// its body's home race instead of its own. They still vote when no other race wears the body.
pub const MIXED_RACES: [u8; 17] = [
    0, 107, 121, 149, 152, 170, 171, 172, 176, 177, 180, 185, 186, 206, 215, 219, 220,
];

/// Whether `race` is one of the mixed bucket races.
pub fn is_mixed(race: u8) -> bool {
    MIXED_RACES.contains(&race)
}

/// Bodies whose race says nothing, keyed by the chest-slot body item id: the shape and why.
/// Each row is a body the unit table cannot place by race: a ghost wearing a goblin or drakeling
/// mesh under the wrong race bucket, a flying swarm bat whose race is a player race, the
/// elementals whose one race covers air, earth and fire bodies.
pub const BODY_SHAPES: [(u16, Option<FootShape>, &str); 17] = [
    (
        3557,
        Some(FootShape::Claw),
        "ghost drakeling body: home 100 goblin is a tie with 107 mixed; a drakeling reads claw",
    ),
    (
        3354,
        Some(FootShape::Bare3),
        "goblin ghost body: home 117 spectre; a walking goblin ghost reads bare3",
    ),
    (
        7261,
        None,
        "dark elf swarm bat body: race 6 player says nothing; it flies, no print",
    ),
    (
        428,
        None,
        "air elemental body: it floats, no feet on the ground, no print",
    ),
    (
        430,
        None,
        "fire elemental body: it floats, no feet on the ground, no print",
    ),
    (
        431,
        None,
        "ice elemental body: it floats, no feet on the ground, no print",
    ),
    (
        429,
        Some(FootShape::Boot),
        "earth elemental body: it stands on boots",
    ),
    (
        2730,
        Some(FootShape::Boot),
        "orc titan body (unit 1047): stands on boots",
    ),
    (
        2984,
        Some(FootShape::Bare3),
        "troll titan body (unit 1098): three broad bare toes, bare3",
    ),
    (
        3185,
        Some(FootShape::Boot),
        "human titan body (unit 1099): stands on boots",
    ),
    (
        3258,
        Some(FootShape::Boot),
        "dwarf titan body (unit 1100): stands on boots",
    ),
    (
        3378,
        None,
        "dark elf titan body (unit 1101): its legs end in spikes, no print",
    ),
    (
        2892,
        Some(FootShape::Claw),
        "elf titan body (unit 1079): clawed feet",
    ),
    (
        424,
        Some(FootShape::ClovenHoof),
        "beastman body: the side view shows a hoof under the hair",
    ),
    (
        425,
        Some(FootShape::ClovenHoof),
        "beastman body: the side view shows a hoof under the hair",
    ),
    (
        426,
        Some(FootShape::ClovenHoof),
        "beastman body (unit 215): the side view shows a hoof under the hair",
    ),
    (
        458,
        Some(FootShape::Boot),
        "succubus body (unit 337): stands on boots",
    ),
];

/// The body-item override for the shape of `item`, if [`BODY_SHAPES`] names it.
pub fn body_shape_override(item: u16) -> Option<Option<FootShape>> {
    BODY_SHAPES
        .iter()
        .find(|(id, _, _)| *id == item)
        .map(|(_, shape, _)| *shape)
}

impl FootShape {
    /// The texture layer of this shape's `left` picture (0-based, in [`SHAPES`] order: each shape
    /// has its left layer and then its right one).
    pub fn layer(self, left: bool) -> u32 {
        (self as u32) * 2 + u32::from(!left)
    }

    /// The pictures of every layer, left then right per shape, as the script wrote them.
    pub const PNGS: [&'static [u8]; SHAPE_LAYERS as usize] = [
        include_bytes!("../assets/feet/bare5_L.png"),
        include_bytes!("../assets/feet/bare5_R.png"),
        include_bytes!("../assets/feet/bare3_L.png"),
        include_bytes!("../assets/feet/bare3_R.png"),
        include_bytes!("../assets/feet/claw_L.png"),
        include_bytes!("../assets/feet/claw_R.png"),
        include_bytes!("../assets/feet/bony_L.png"),
        include_bytes!("../assets/feet/bony_R.png"),
        include_bytes!("../assets/feet/boot_L.png"),
        include_bytes!("../assets/feet/boot_R.png"),
        include_bytes!("../assets/feet/paw_L.png"),
        include_bytes!("../assets/feet/paw_R.png"),
        include_bytes!("../assets/feet/cloven_hoof_L.png"),
        include_bytes!("../assets/feet/cloven_hoof_R.png"),
    ];

    /// The shape's own stamp length:width (how much longer the stamp is than it is wide).
    /// The accepted proportions stay: long boot-like shapes on two legs (bare5, bare3, bony,
    /// boot), the wide paw and claw stamps (paw, claw), and the near-square cloven hoof (1:1,
    /// letting the painted hoof's own length:width, at most 1.25:1, show). One ratio per shape
    /// whichever rig wears it, so a claw on two legs or four is not stretched differently.
    pub const fn stamp_length_width(self) -> f32 {
        match self {
            FootShape::Bare5 | FootShape::Bare3 | FootShape::Bony | FootShape::Boot => 50.0 / 23.0,
            FootShape::Claw | FootShape::Paw => 10.0 / 9.0,
            FootShape::ClovenHoof => 1.0,
        }
    }

    /// Half width and half length of a footprint stamp. For every shape the stamp's length
    /// comes from the foot's length (`foot_half`, from its sole bones); the width follows the
    /// shape's own [`FootShape::stamp_length_width`]. The cloven hoof is the exception: it is
    /// near-square, so its length is derived from the approved footprint width (`foot_half`
    /// times the two-legged `0.46` or four-legged `0.9` width ratio) instead of the foot's
    /// length, which made a surfboard of a minotaur's hoof.
    pub fn stamp_half(self, foot_half: f32, width_ratio: f32) -> [f32; 2] {
        let aspect = self.stamp_length_width();
        match self {
            FootShape::ClovenHoof => {
                let width = foot_half * width_ratio;
                [width, width * aspect]
            }
            _ => [foot_half / aspect, foot_half],
        }
    }

    /// The press-depth texels of layer `layer`: 128 x 128, row 0 the toes' side (the top of the
    /// picture). `None` for a layer past [`SHAPE_LAYERS`] or a picture that does not decode.
    pub fn layer_pixels(layer: u32) -> Option<Vec<u8>> {
        let png = Self::PNGS.get(layer as usize)?;
        decode_png(png)
    }

    /// The mip chain of layer `layer` (see [`SHAPE_MIP_LEVELS`]): level 0 the decoded picture,
    /// each next level half its width and height, averaged heights with a zero border and the
    /// layer's average press depth preserved as far as the zero border and 255 allow.
    pub fn layer_mips(layer: u32) -> Option<Vec<Vec<u8>>> {
        let base = Self::layer_pixels(layer)?;
        let n = SHAPE_SIZE as usize;
        let mean = base.iter().map(|v| f32::from(*v)).sum::<f32>() / (n * n) as f32;
        let mut levels = vec![base.clone()];
        let mut current = base;
        let mut side = n;
        while side > 4 {
            let half = side / 2;
            let mut coarse = vec![0.0f32; half * half];
            for y in 0..half {
                for x in 0..half {
                    let mut sum = 0.0f32;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let row = 2 * y + dy;
                            let col = 2 * x + dx;
                            let value = current.get(row * side + col)?;
                            sum += f32::from(*value);
                        }
                    }
                    if let Some(slot) = coarse.get_mut(y * half + x) {
                        *slot = sum * 0.25;
                    }
                }
            }
            // A one-texel zero border on every side.
            for y in 0..half {
                for x in 0..half {
                    if y == 0 || x == 0 || y + 1 == half || x + 1 == half {
                        if let Some(slot) = coarse.get_mut(y * half + x) {
                            *slot = 0.0;
                        }
                    }
                }
            }
            // Scale the interior (saturating at 255) so the mean over the whole level stays
            // the picture's mean: the saved weight lands in the interior, the border stays 0.
            let target = mean * (half * half) as f32;
            let interior: Vec<f32> = (0..half * half)
                .filter_map(|i| {
                    let y = i / half;
                    let x = i % half;
                    (y > 0 && x > 0 && y + 1 < half && x + 1 < half)
                        .then(|| coarse.get(i).copied())
                        .flatten()
                })
                .collect();
            let total_at = |factor: f32| -> f32 {
                interior
                    .iter()
                    .map(|w| (w * factor).min(255.0))
                    .sum::<f32>()
            };
            let mut lo = 0.0f32;
            let mut hi = 1.0f32;
            while total_at(hi) < target && hi < 1.0e6 {
                hi *= 2.0;
            }
            for _ in 0..48 {
                let mid = (lo + hi) * 0.5;
                if total_at(mid) < target {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let factor = hi;
            let mut next = vec![0u8; half * half];
            for (i, w) in coarse.iter().enumerate() {
                if let Some(slot) = next.get_mut(i) {
                    *slot = (w * factor).min(255.0).round() as u8;
                }
            }
            levels.push(next.clone());
            current = next;
            side = half;
        }
        Some(levels)
    }
}

/// The grey texels of a 128 x 128, 8-bit grey/RGB/RGBA PNG.
fn decode_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    if w != SHAPE_SIZE || h != SHAPE_SIZE {
        return None;
    }
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return None,
    };
    let stride = w as usize * channels;
    let mut out = Vec::with_capacity((w * h) as usize);
    for row in 0..h as usize {
        let line = buf.get(row * stride..(row + 1) * stride)?;
        for texel in line.chunks_exact(channels) {
            out.push(*texel.first()?);
        }
    }
    Some(out)
}

/// The footprint shape of race number `race` (the creature table's `Race`, the low byte of the
/// 2022 race row's id): the lead's table by race, never by unit or mesh name. `None` leaves no
/// print (the spectre, the saurian and the spider). Every other race, known or not, wears boots.
pub fn shape_of_race(race: u8) -> Option<FootShape> {
    Some(match race {
        // Bare feet with five toes: ogre, zombie, ghoul.
        104 | 115 | 116 => FootShape::Bare5,
        // Broad bare feet with three toes: goblin, undead goblin, the two troll races.
        100 | 101 | 140 | 141 => FootShape::Bare3,
        // Clawed feet: gargoyle (and its special), demon (and its second race), the small
        // dragons 107 and 162 and the friendly dragon 151, the lizardmen, and the giant beetle.
        102 | 218 | 121 | 213 | 107 | 162 | 151 | 206 | 110 => FootShape::Claw,
        // Bony feet: skeletons, risen dead, wraiths.
        114 | 173 | 118 => FootShape::Bony,
        // Cloven hooves: minotaur, deer, cattle, wildboar/swine, buffalo (and the lone "bird"
        // figure that wears the cattle body).
        119 | 131 | 132 | 128 | 129 | 127 => FootShape::ClovenHoof,
        // Paws: wolf (and its demon-faction race), bear, rabbit, sabretooth, monkey/ape, toad,
        // werewolf, and the other four-legged animals without hooves (manticore, basilisk,
        // griffon).
        130 | 197 | 126 | 125 | 181 | 202 | 189 | 195 | 108 | 198 | 122 | 169 => FootShape::Paw,
        // No print at all: spectre, saurian, spider, medusa (snake body) and the vampire bat.
        117 | 204 | 109 | 112 | 221 => return None,
        // Everything else on two legs, and any unknown race number: boots.
        _ => FootShape::Boot,
    })
}

/// The body item a unit wears in its chest slot (slot 2 of `unit_equipment`, chunk 2025), if
/// any: the item that names the whole figure model or the hero chest.
pub fn body_item(unit: &sf_game::UnitDef) -> Option<u16> {
    unit.equipment
        .iter()
        .find(|(slot, item)| *slot == 2 && *item != 0)
        .map(|(_, item)| *item)
}

/// Creature rows (`CreoID`) worn with three or more different body items: the placeholder
/// creature rows the merchant and test puppets borrow (copies of one row across many bodies).
/// Their units say nothing about a body's race.
pub fn placeholder_creos(catalog: &UnitCatalog) -> BTreeSet<u16> {
    let mut worn: BTreeMap<u16, BTreeSet<u16>> = BTreeMap::new();
    for id in catalog.unit_ids() {
        let Some(unit) = catalog.unit(id) else {
            continue;
        };
        let Some(item) = body_item(unit) else {
            continue;
        };
        if unit.creo_id != 0 {
            worn.entry(unit.creo_id).or_default().insert(item);
        }
    }
    worn.into_iter()
        .filter(|(_, items)| items.len() >= 3)
        .map(|(creo, _)| creo)
        .collect()
}

/// Who wears one body item, counted three ways so the rule can be checked: every unit row; the
/// real-creature units of races that are not mixed (the votes that decide); and the
/// real-creature units of every race (the fallback for a body worn only by mixed races).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BodyTally {
    /// All unit rows wearing the body (races 0 and 255 left out).
    pub all: BTreeMap<u8, u32>,
    /// Real-creature units of non-mixed races: the deciding votes.
    pub clean: BTreeMap<u8, u32>,
    /// Real-creature units of every race, mixed included.
    pub clean_all: BTreeMap<u8, u32>,
}

impl BodyTally {
    /// The race that decides this body's shape: the deciding votes if any, else the mixed races
    /// too; `None` when only placeholder units wear it (the default: boots).
    pub fn home(&self) -> Option<u8> {
        home_race(&self.clean).or_else(|| home_race(&self.clean_all))
    }
}

/// For every body item, the units wearing it by race (units of chunk 2024 joined to their
/// creature row's `Race` and their chest-slot item).
pub fn body_tally(catalog: &UnitCatalog) -> BTreeMap<u16, BodyTally> {
    let placeholders = placeholder_creos(catalog);
    let mut out: BTreeMap<u16, BodyTally> = BTreeMap::new();
    for id in catalog.unit_ids() {
        let Some(unit) = catalog.unit(id) else {
            continue;
        };
        let Some(item) = body_item(unit) else {
            continue;
        };
        // Race 0 ("Race Player") and 255 (the cold hero templates) are placeholders, never a
        // body's home.
        if unit.race == 0 || unit.race == 255 {
            continue;
        }
        let tally = out.entry(item).or_default();
        *tally.all.entry(unit.race).or_insert(0) += 1;
        if !placeholders.contains(&unit.creo_id) {
            *tally.clean_all.entry(unit.race).or_insert(0) += 1;
            if !is_mixed(unit.race) {
                *tally.clean.entry(unit.race).or_insert(0) += 1;
            }
        }
    }
    out
}

/// The home race of a body: the race with the most units wearing it; a tie goes to the lowest
/// race number. `None` for no counts at all.
pub fn home_race(counts: &BTreeMap<u8, u32>) -> Option<u8> {
    counts
        .iter()
        .max_by(|(ra, ca), (rb, cb)| ca.cmp(cb).then(rb.cmp(ra)))
        .map(|(race, _)| *race)
}

/// The footprint shape of every catalog unit, by its body's home race, from the unit catalog
/// read at load.
#[derive(Clone, Debug, Default)]
pub struct ShapeBook {
    units: BTreeMap<u16, Option<FootShape>>,
    bodies: BTreeMap<u16, (Option<u8>, Option<FootShape>)>,
}

impl ShapeBook {
    /// Read the book from the unit catalog (the game data as loaded).
    pub fn from_catalog(catalog: &UnitCatalog) -> ShapeBook {
        let tallies = body_tally(catalog);
        let bodies: BTreeMap<u16, (Option<u8>, Option<FootShape>)> = tallies
            .into_iter()
            .map(|(item, tally)| {
                let home = tally.home();
                let shape = match body_shape_override(item) {
                    Some(shape) => shape,
                    None => home.map_or(Some(FootShape::Boot), shape_of_race),
                };
                (item, (home, shape))
            })
            .collect();
        let mut units = BTreeMap::new();
        for id in catalog.unit_ids() {
            let Some(unit) = catalog.unit(id) else {
                continue;
            };
            let shape = match body_item(unit).and_then(|item| match body_shape_override(item) {
                Some(shape) => Some(shape),
                None => bodies.get(&item).map(|(_, shape)| *shape),
            }) {
                Some(shape) => shape,
                None => shape_of_race(unit.race),
            };
            units.insert(id, shape);
        }
        ShapeBook { units, bodies }
    }

    /// The shape a figure leaves: its unit's body home race when the unit is in the book, else
    /// its race (a hero, a figure the catalog does not list).
    pub fn shape_of(&self, unit_id: u16, race: u8) -> Option<FootShape> {
        match self.units.get(&unit_id) {
            Some(shape) => *shape,
            None => shape_of_race(race),
        }
    }

    /// The home race and shape of a body item in this book, for the table.
    pub fn body_shape(&self, item: u16) -> Option<(Option<u8>, Option<FootShape>)> {
        self.bodies.get(&item).copied()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn the_shape_table_is_the_given_races_to_their_shapes() {
        for (race, shape) in [
            (104, FootShape::Bare5),
            (115, FootShape::Bare5),
            (116, FootShape::Bare5),
            (100, FootShape::Bare3),
            (101, FootShape::Bare3),
            (140, FootShape::Bare3),
            (141, FootShape::Bare3),
            (102, FootShape::Claw),
            (218, FootShape::Claw),
            (121, FootShape::Claw),
            (213, FootShape::Claw),
            (107, FootShape::Claw),
            (162, FootShape::Claw),
            (151, FootShape::Claw),
            (206, FootShape::Claw),
            (110, FootShape::Claw),
            (114, FootShape::Bony),
            (173, FootShape::Bony),
            (118, FootShape::Bony),
            (119, FootShape::ClovenHoof),
            (131, FootShape::ClovenHoof),
            (132, FootShape::ClovenHoof),
            (128, FootShape::ClovenHoof),
            (129, FootShape::ClovenHoof),
            (127, FootShape::ClovenHoof),
            (130, FootShape::Paw),
            (197, FootShape::Paw),
            (126, FootShape::Paw),
            (125, FootShape::Paw),
            (181, FootShape::Paw),
            (202, FootShape::Paw),
            (189, FootShape::Paw),
            (195, FootShape::Paw),
            (108, FootShape::Paw),
            (198, FootShape::Paw),
            (122, FootShape::Paw),
            (169, FootShape::Paw),
        ] {
            assert_eq!(shape_of_race(race), Some(shape), "race {race}");
        }
    }

    #[test]
    fn a_race_without_a_print_leaves_none() {
        assert_eq!(shape_of_race(117), None, "spectre");
        assert_eq!(shape_of_race(204), None, "saurian");
        assert_eq!(shape_of_race(109), None, "spider");
        assert_eq!(shape_of_race(112), None, "medusa");
        assert_eq!(shape_of_race(221), None, "vampire bat");
    }

    #[test]
    fn an_unknown_race_wears_boot() {
        assert_eq!(shape_of_race(255), Some(FootShape::Boot));
        assert_eq!(shape_of_race(250), Some(FootShape::Boot));
        assert_eq!(shape_of_race(1), Some(FootShape::Boot), "human");
        assert_eq!(
            shape_of_race(0),
            Some(FootShape::Boot),
            "race player (the hero)"
        );
        assert_eq!(shape_of_race(136), Some(FootShape::Boot), "orc");
    }

    #[test]
    fn every_shape_has_a_left_and_a_right_layer_and_they_are_mirrors() {
        let mut layers = Vec::new();
        for shape in SHAPES {
            let (l, r) = (shape.layer(true), shape.layer(false));
            layers.extend([l, r]);
            let left = FootShape::layer_pixels(l).expect("left picture decodes");
            let right = FootShape::layer_pixels(r).expect("right picture decodes");
            assert_eq!(left.len(), (SHAPE_SIZE * SHAPE_SIZE) as usize);
            for row in 0..SHAPE_SIZE as usize {
                for col in 0..SHAPE_SIZE as usize {
                    assert_eq!(
                        left[row * SHAPE_SIZE as usize + col],
                        right[row * SHAPE_SIZE as usize + (SHAPE_SIZE as usize - 1 - col)],
                        "{shape:?} row {row} col {col}"
                    );
                }
            }
            // The picture keeps a 6 texel margin free on every side.
            let inked = |pixels: &[u8]| {
                let n = SHAPE_SIZE as usize;
                let mut lo = (n, n);
                let mut hi = (0usize, 0usize);
                for (row, line) in pixels.chunks_exact(n).enumerate() {
                    for (col, v) in line.iter().enumerate() {
                        if *v > 5 {
                            lo = (lo.0.min(col), lo.1.min(row));
                            hi = (hi.0.max(col), hi.1.max(row));
                        }
                    }
                }
                let n = SHAPE_SIZE as usize - 1;
                (lo.0, lo.1, n - hi.0, n - hi.1)
            };
            let (left_m, top_m, right_m, bottom_m) = inked(&left);
            assert!(
                left_m >= 6 && right_m >= 6 && top_m >= 6 && bottom_m >= 6,
                "{shape:?} margins: left {left_m} right {right_m} top {top_m} bottom {bottom_m}"
            );
        }
        layers.sort_unstable();
        layers.dedup();
        assert_eq!(layers.len() as u32, SHAPE_LAYERS);
        assert!(FootShape::layer_pixels(SHAPE_LAYERS).is_none());
    }

    #[test]
    fn a_tie_for_the_home_race_goes_to_the_lowest_race_number() {
        let counts = BTreeMap::from([(130u8, 2u32), (104, 2), (121, 2)]);
        assert_eq!(home_race(&counts), Some(104));
        let counts = BTreeMap::from([(130u8, 3u32), (104, 2)]);
        assert_eq!(home_race(&counts), Some(130));
        assert_eq!(home_race(&BTreeMap::new()), None);
    }

    /// A model of a unit's catalog from the install (the corpus); `None` without one.
    fn catalog() -> Option<UnitCatalog> {
        let install = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        Some(UnitCatalog::from_database(&db))
    }

    /// Mixed races take their body's home race: a goblin in "MP Enemies" is a goblin's bare
    /// three-toed foot, a skeleton in the same race is bony, a black bear in the demon race is a
    /// paw, an ice bear in the small-dragon race is a paw and not a claw, a wolf in the
    /// small-dragon race is a paw; the hero is boots; saurian leaves none.
    #[test]
    fn a_mixed_race_takes_its_bodys_home_race() {
        let Some(cat) = catalog() else {
            println!("skip: no install");
            return;
        };
        let book = ShapeBook::from_catalog(&cat);
        let race = |unit: u16| cat.unit(unit).map(|d| d.race).unwrap_or(255);
        let shape = |unit: u16| book.shape_of(unit, race(unit));
        // Goblin Firedancer (unit 268) is race 180 "MP Enemies" with the goblin body: home 100.
        assert_ne!(race(268), 100);
        assert_eq!(
            shape(268),
            Some(FootShape::Bare3),
            "goblin in race {}",
            race(268)
        );
        // Skeleton Torturer (unit 603) is race 180 with the skeleton body: home 114.
        assert_ne!(race(603), 114);
        assert_eq!(
            shape(603),
            Some(FootShape::Bony),
            "skeleton in race {}",
            race(603)
        );
        // A bear in the demon race (unit 2071, race 121) and a wolf in the small-dragon race
        // (unit 1939, race 107) are paws; an ice bear in the small-dragon race (unit 1901) is a
        // paw too, never a claw.
        assert_ne!(race(2071), 126);
        assert_eq!(
            shape(2071),
            Some(FootShape::Paw),
            "bear in race {}",
            race(2071)
        );
        assert_ne!(race(1939), 130);
        assert_eq!(
            shape(1939),
            Some(FootShape::Paw),
            "wolf in race {}",
            race(1939)
        );
        assert_ne!(race(1901), 126);
        assert_eq!(
            shape(1901),
            Some(FootShape::Paw),
            "ice bear in race {}",
            race(1901)
        );
        // The plain bodies by their own races.
        assert_eq!(shape(783), Some(FootShape::Bare3), "goblin");
        assert_eq!(shape(390), Some(FootShape::Boot), "orc");
        assert_eq!(shape(449), Some(FootShape::Bare3), "troll");
        assert_eq!(shape(269), Some(FootShape::ClovenHoof), "minotaur");
        assert_eq!(shape(354), Some(FootShape::ClovenHoof), "deer");
        assert_eq!(shape(356), Some(FootShape::ClovenHoof), "cow");
        assert_eq!(shape(349), Some(FootShape::Paw), "wolf");
        assert_eq!(shape(344), Some(FootShape::Paw), "bear");
        assert_eq!(shape(153), None, "spectre leaves none");
        assert_eq!(shape(2662), None, "saurian leaves none");
        assert_eq!(shape(202), None, "spider leaves none");
        // The body-item table: ghost drakeling claw, goblin ghost bare3, flying swarm bat none,
        // elementals air/fire/ice none and earth boot; werewolf paw; medusa none; bat none.
        assert_eq!(shape(1353), Some(FootShape::Claw), "ghost drakeling body");
        assert_eq!(shape(1764), Some(FootShape::Bare3), "goblin ghost body");
        assert_eq!(shape(2220), None, "dark elf swarm bat body");
        assert_eq!(shape(588), None, "air elemental");
        assert_eq!(shape(589), Some(FootShape::Boot), "earth elemental");
        assert_eq!(shape(590), None, "fire elemental");
        assert_eq!(shape(807), None, "ice elemental");
        assert_eq!(shape(1639), Some(FootShape::Paw), "werewolf");
        assert_eq!(shape(126), None, "medusa");
        assert_eq!(shape(2989), None, "vampire bat");
        // The titan, beastman and succubus bodies ruled on the step-3 sheet.
        for (unit, body, shape) in [
            (1047u16, 2730u16, Some(FootShape::Boot)),
            (1098, 2984, Some(FootShape::Bare3)),
            (1099, 3185, Some(FootShape::Boot)),
            (1100, 3258, Some(FootShape::Boot)),
            (1101, 3378, None),
            (1079, 2892, Some(FootShape::Claw)),
            (215, 426, Some(FootShape::ClovenHoof)),
            (670, 424, Some(FootShape::ClovenHoof)),
            (689, 425, Some(FootShape::ClovenHoof)),
            (337, 458, Some(FootShape::Boot)),
        ] {
            let u = cat.unit(unit).expect("unit");
            assert_eq!(body_item(u), Some(body), "unit {unit} body");
            assert_eq!(book.shape_of(unit, u.race), shape, "unit {unit}");
        }
        // The hero (unit 0, not in the catalog) takes its race: boots.
        assert_eq!(book.shape_of(0, 0), Some(FootShape::Boot));
        assert_eq!(book.shape_of(0, 1), Some(FootShape::Boot));
    }

    /// The home race comes from the unit rows: placeholder creature rows (the merchants' creo
    /// 25 and friends) do not vote, mixed races vote only when no other race wears the body,
    /// and a body worn only by placeholders takes the default boots.
    #[test]
    fn the_body_home_race_is_read_from_the_tables() {
        let Some(cat) = catalog() else {
            println!("skip: no install");
            return;
        };
        assert!(
            placeholder_creos(&cat).contains(&25),
            "the merchants' dummy"
        );
        let tally = body_tally(&cat);
        let home = |item: u16| tally.get(&item).and_then(BodyTally::home);
        // Animal bodies keep their own race even when pet (172) or mixed (107, 121) units
        // outnumber it in the raw rows.
        for (item, race) in [
            (399u16, 126u8),
            (400, 126),
            (401, 126),
            (410, 130),
            (411, 130),
            (412, 130),
            (95, 100),
            (453, 114),
        ] {
            assert_eq!(home(item), Some(race), "item {item}");
            let t = &tally[&item];
            assert!(t.clean.get(&race).copied().unwrap_or(0) > 0, "item {item}");
        }
        // A body worn only by mixed races: the lizardman's own body stays 206.
        assert_eq!(tally[&4586].clean, BTreeMap::new());
        assert_eq!(home(4586), Some(206));
        // A hero shirt worn only by placeholder units: no home race, default boots.
        assert_eq!(home(562), None);
        // The mixed races' own shapes and the default.
        let book = ShapeBook::from_catalog(&cat);
        assert_eq!(book.body_shape(562), Some((None, Some(FootShape::Boot))));
        assert_eq!(
            book.body_shape(4586),
            Some((Some(206), Some(FootShape::Claw)))
        );
        assert_eq!(
            book.body_shape(400),
            Some((Some(126), Some(FootShape::Paw)))
        );
        // The body-item table: 3557 claw, 3354 bare3, 7261 none, 428/430/431 none, 429 boot.
        assert_eq!(
            book.body_shape(3557),
            Some((Some(100), Some(FootShape::Claw)))
        );
        assert_eq!(
            book.body_shape(3354),
            Some((Some(117), Some(FootShape::Bare3)))
        );
        assert_eq!(book.body_shape(7261), Some((Some(6), None)));
        assert_eq!(book.body_shape(428), Some((Some(133), None)));
        assert_eq!(
            book.body_shape(429),
            Some((Some(133), Some(FootShape::Boot)))
        );
        assert_eq!(book.body_shape(430), Some((Some(133), None)));
        assert_eq!(book.body_shape(431), Some((Some(178), None)));
        // The step-3 sheet rulings: titan bodies, beastman bodies, succubus.
        assert_eq!(
            book.body_shape(2730),
            Some((Some(5), Some(FootShape::Boot)))
        );
        assert_eq!(
            book.body_shape(2984),
            Some((Some(4), Some(FootShape::Bare3)))
        );
        assert_eq!(
            book.body_shape(3185),
            Some((Some(1), Some(FootShape::Boot)))
        );
        assert_eq!(
            book.body_shape(3258),
            Some((Some(2), Some(FootShape::Boot)))
        );
        assert_eq!(book.body_shape(3378), Some((Some(6), None)));
        assert_eq!(
            book.body_shape(2892),
            Some((Some(3), Some(FootShape::Claw)))
        );
        for body in [424u16, 425, 426] {
            assert_eq!(
                body_shape_override(body),
                Some(Some(FootShape::ClovenHoof)),
                "beastman body {body}"
            );
        }
        assert_eq!(
            book.body_shape(458),
            Some((Some(123), Some(FootShape::Boot)))
        );
    }

    /// Every layer's mip chain is the averaged height picture with a zero border at every
    /// level, and its average press depth is kept as far as the border and 255 allow.
    #[test]
    fn every_layer_mip_keeps_a_zero_border_and_the_pictures_mean() {
        for shape in SHAPES {
            for left in [true, false] {
                let layer = shape.layer(left);
                let base = FootShape::layer_pixels(layer).expect("picture");
                let mean = base.iter().map(|v| f32::from(*v)).sum::<f32>() / base.len() as f32;
                let mips = FootShape::layer_mips(layer).expect("mips");
                assert_eq!(mips.len() as u32, SHAPE_MIP_LEVELS, "{shape:?}");
                assert_eq!(mips.first(), Some(&base), "{shape:?} level 0");
                for (k, level) in mips.iter().enumerate() {
                    let side = (SHAPE_SIZE >> k) as usize;
                    assert_eq!(level.len(), side * side, "{shape:?} level {k}");
                    let mip_mean =
                        level.iter().map(|v| f32::from(*v)).sum::<f32>() / level.len() as f32;
                    assert!(
                        (mip_mean - mean).abs() <= 5.0,
                        "{shape:?} level {k} mean {mip_mean} vs {mean}"
                    );
                    for y in 0..side {
                        for x in 0..side {
                            if y == 0 || x == 0 || y + 1 == side || x + 1 == side {
                                assert_eq!(
                                    level[y * side + x],
                                    0,
                                    "{shape:?} level {k} border at ({x},{y})"
                                );
                            }
                        }
                    }
                }
                assert_eq!(
                    mips.last().map(|m| m.len()),
                    Some(16),
                    "{shape:?} highest mip is 4 x 4"
                );
            }
        }
    }
}
