// SPDX-License-Identifier: GPL-3.0-or-later
//! The `0x2C` corpus census: the map's byte list, now decoded as the atmosphere's weather
//! roulette.
//!
//! Chunk `0x2C` was carried as an opaque blob with an unknown meaning. Wave AL closed its
//! **framing** and measured the values (`evidence/wave-al-04-2c.md`); Wave AO read the
//! **consumer** out of the shipped binary and closed the **semantics**
//! (`evidence/wave-ao-04-left.md`):
//!
//! * the chunk is in **181 of 181** corpus maps, one per map, and **every one** closes as a
//!   `u8 count` + `count` values - a framing the **shipped Editor v1.52** reader
//!   (`0x0066FAD0`) and the game's **second** map driver (`0x7286F0` -> `0x6AD100`) attest to;
//! * the values **always sum to 100** (181 / 181), because the consumer `0x6ACCF0` rolls a
//!   byte uniformly from `0..100` and subtracts the weights until one catches the roll;
//! * the selected slot is one of the atmosphere's ten weather entries (`0x8791B0` applies
//!   it), so the values are **percentage weights of weather states**;
//! * **which weather a slot names stays `unknown`**, and the documented `0x1F40` weather byte
//!   is **refuted** as the slot index by measurement (the null below).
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

use sf_map::{ByteList, MapDocument};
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

/// The map's `0x2C` chunk: its raw payload and the projected view.
struct Facts {
    name: String,
    payload: Vec<u8>,
    list: ByteList,
}

fn facts_for(path: &std::path::Path) -> Facts {
    let doc = MapDocument::load(path).expect("a readable map");
    let chunks = doc.chunks_with(0x2C);
    assert_eq!(chunks.len(), 1, "{} carries one 0x2C", path.display());
    let payload = chunks[0].payload.clone();
    let list = doc
        .views
        .byte_list
        .clone()
        .unwrap_or_else(|| panic!("{} projects a byte list", path.display()));
    Facts {
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        payload,
        list,
    }
}

/// The non-zero values of a byte list.
fn non_zero(list: &ByteList) -> Vec<u8> {
    list.values.iter().copied().filter(|v| *v != 0).collect()
}

/// The indices of the non-zero values of a byte list.
fn non_zero_indices(list: &ByteList) -> BTreeSet<usize> {
    list.values
        .iter()
        .enumerate()
        .filter(|(_, v)| **v != 0)
        .map(|(i, _)| i)
        .collect()
}

/// The id spaces a map carries, each as a set of numbers.
struct IdSpaces {
    sp_w0: BTreeSet<u32>,
    sp_w1: BTreeSet<u32>,
    sp_w2: BTreeSet<u32>,
    obj_script: BTreeSet<u32>,
    obj_owner: BTreeSet<u32>,
    world_type: BTreeSet<u32>,
    special_type: BTreeSet<u32>,
    portal_cell_x: BTreeSet<u32>,
    clan_ids: BTreeSet<u32>,
}

fn id_spaces(doc: &MapDocument) -> IdSpaces {
    let mut s = IdSpaces {
        sp_w0: BTreeSet::new(),
        sp_w1: BTreeSet::new(),
        sp_w2: BTreeSet::new(),
        obj_script: BTreeSet::new(),
        obj_owner: BTreeSet::new(),
        world_type: BTreeSet::new(),
        special_type: BTreeSet::new(),
        portal_cell_x: BTreeSet::new(),
        clan_ids: BTreeSet::new(),
    };
    for p in &doc.views.start_points {
        s.sp_w0.insert(u32::from(p.w0));
        s.sp_w1.insert(u32::from(p.w1));
        s.sp_w2.insert(p.w2);
    }
    for o in &doc.views.objects {
        s.obj_script.insert(u32::from(o.w4));
        if let Some(owner) = o.owner_clan() {
            if owner != 0 {
                s.obj_owner.insert(u32::from(owner));
            }
        }
    }
    for w in &doc.views.world_objects {
        s.world_type.insert(u32::from(w.object_type));
    }
    for sp in &doc.views.specials {
        s.special_type.insert(u32::from(sp.special_type));
    }
    for p in &doc.views.portals {
        s.portal_cell_x.insert(u32::from(p.cell.x()));
    }
    if let Some(clans) = &doc.views.clan_ids {
        for c in &clans.bytes {
            s.clan_ids.insert(u32::from(*c));
        }
    }
    s
}

/// A ChunkFile v3 container with one raw chunk — for the framing tests.
fn container(base_id: u16, version: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72DD12u32.to_le_bytes()); // magic
    out.extend_from_slice(&3u32.to_le_bytes()); // container version
    out.extend_from_slice(&1u32.to_le_bytes()); // file type
    out.extend_from_slice(&1u32.to_le_bytes()); // informational count
    out.extend_from_slice(&0u32.to_le_bytes()); // pad
    out.extend_from_slice(&u32::from(base_id).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // flags: raw
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

#[test]
fn the_byte_list_is_in_every_map_and_closes() {
    let Some(root) = corpus_root() else {
        eprintln!("SPELLFORCE_CORPUS unset - skipping");
        return;
    };
    let maps = corpus_maps(&root);
    assert_eq!(maps.len(), 181, "the documented corpus");
    assert_eq!(maps.len(), 181, "the documented corpus");

    let mut sizes: BTreeMap<usize, usize> = BTreeMap::new();
    let mut versions: BTreeMap<u16, usize> = BTreeMap::new();
    let mut closed = 0usize;
    let mut agrees = 0usize;
    for path in &maps {
        let f = facts_for(path);
        assert_eq!(f.payload[0] as usize + 1, f.payload.len(), "{}", f.name);
        closed += 1;
        assert_eq!(f.list.count(), f.payload.len() - 1, "{}", f.name);
        assert_eq!(f.list.values, f.payload[1..].to_vec(), "{}", f.name);
        agrees += 1;
        *sizes.entry(f.payload.len()).or_insert(0) += 1;
        let doc = MapDocument::load(path).expect("a readable map");
        for c in doc.chunks_with(0x2C) {
            *versions.entry(c.version).or_insert(0) += 1;
        }
    }
    assert_eq!(closed, 181);
    assert_eq!(agrees, 181);
    // the payload length histogram: 2…9 bytes, never 3, 5 or 7
    assert_eq!(
        sizes.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(),
        vec![(2, 66), (4, 7), (6, 4), (7, 6), (8, 87), (9, 11)]
    );
    // every chunk is version 1
    assert_eq!(
        versions.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(),
        vec![(1, 181)]
    );
}

#[test]
fn the_byte_list_values_always_sum_to_one_hundred() {
    let Some(root) = corpus_root() else {
        eprintln!("SPELLFORCE_CORPUS unset - skipping");
        return;
    };
    let maps = corpus_maps(&root);
    assert_eq!(maps.len(), 181, "the documented corpus");

    let mut at_100 = 0usize;
    let mut with_count_at_100 = 0usize;
    let mut clan_at_100 = 0usize;
    let mut vocabulary: BTreeSet<u8> = BTreeSet::new();
    let mut non_zero_hist: BTreeMap<usize, usize> = BTreeMap::new();
    let mut odd: BTreeMap<u8, usize> = BTreeMap::new();
    for path in &maps {
        let f = facts_for(path);
        assert_eq!(f.list.total(), 100, "{} sums to 100", f.name);
        at_100 += 1;
        // null A: the count byte is not part of the list - including it breaks the total
        let with_count: u32 = f.payload.iter().map(|b| u32::from(*b)).sum();
        if with_count == 100 {
            with_count_at_100 += 1;
        }
        assert!(
            with_count > 100,
            "{}: the count byte adds to the total",
            f.name
        );
        // null B: the sibling 0x2E clan list, same framing, no such invariant
        let doc = MapDocument::load(path).expect("a readable map");
        if let Some(clans) = &doc.views.clan_ids {
            let sum: u32 = clans.bytes.iter().map(|b| u32::from(*b)).sum();
            if sum == 100 {
                clan_at_100 += 1;
            }
        }
        for v in &f.list.values {
            vocabulary.insert(*v);
            if v % 5 != 0 {
                *odd.entry(*v).or_insert(0) += 1;
            }
        }
        *non_zero_hist.entry(non_zero(&f.list).len()).or_insert(0) += 1;
    }
    assert_eq!(at_100, 181);
    assert_eq!(
        with_count_at_100, 0,
        "the count byte is not part of the list"
    );
    assert_eq!(clan_at_100, 0, "the clan list has no such invariant");
    // the value vocabulary: 14 values, all multiples of 5 except a 34/66 pair
    assert_eq!(
        vocabulary.iter().copied().collect::<Vec<_>>(),
        vec![0, 10, 20, 25, 30, 34, 35, 40, 50, 60, 66, 70, 80, 100]
    );
    assert_eq!(
        odd.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(),
        vec![(34, 3), (66, 3)]
    );
    // how many slots carry a share
    assert_eq!(
        non_zero_hist
            .iter()
            .map(|(k, v)| (*k, *v))
            .collect::<Vec<_>>(),
        vec![(1, 92), (2, 53), (3, 32), (4, 4)]
    );
}

#[test]
fn the_byte_list_matches_no_id_space_in_the_map() {
    let Some(root) = corpus_root() else {
        eprintln!("SPELLFORCE_CORPUS unset - skipping");
        return;
    };
    let maps = corpus_maps(&root);
    assert_eq!(maps.len(), 181, "the documented corpus");

    let mut hits: BTreeMap<&str, usize> = BTreeMap::new();
    for name in [
        "0x37.w0",
        "0x37.w1",
        "0x37.w2",
        "0x0C.script",
        "0x0C.owner",
        "0x1D.type",
        "0x1E.type",
        "0x23.cellX",
        "0x2E.clans",
    ] {
        hits.insert(name, 0);
    }
    let mut clan_index_hits = 0usize;
    let mut clan_index_expected = 0.0f64;
    for path in &maps {
        let doc = MapDocument::load(path).expect("a readable map");
        let list = doc.views.byte_list.as_ref().expect("a byte list");
        let values: BTreeSet<u32> = non_zero(list).into_iter().map(u32::from).collect();
        let indices = non_zero_indices(list);
        let s = id_spaces(&doc);
        let spaces: Vec<(&str, &BTreeSet<u32>)> = vec![
            ("0x37.w0", &s.sp_w0),
            ("0x37.w1", &s.sp_w1),
            ("0x37.w2", &s.sp_w2),
            ("0x0C.script", &s.obj_script),
            ("0x0C.owner", &s.obj_owner),
            ("0x1D.type", &s.world_type),
            ("0x1E.type", &s.special_type),
            ("0x23.cellX", &s.portal_cell_x),
            ("0x2E.clans", &s.clan_ids),
        ];
        for (name, space) in spaces {
            if !values.is_empty() && values.is_subset(space) {
                *hits.entry(name).or_insert(0) += 1;
            }
        }
        // the index reading: the non-zero slots are clan ids of the same map?
        let clan_ids: BTreeSet<usize> = s.clan_ids.iter().map(|c| *c as usize).collect();
        if indices.iter().all(|i| clan_ids.contains(i)) {
            clan_index_hits += 1;
        }
        // the null for that reading: the indices drawn uniformly from 0..8
        let covered = clan_ids.iter().filter(|c| **c < 8).count() as f64;
        clan_index_expected += (covered / 8.0).powi(indices.len() as i32);
    }
    // no id space explains the values
    assert_eq!(
        hits.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(),
        vec![
            ("0x0C.owner", 0),
            ("0x0C.script", 4),
            ("0x1D.type", 0),
            ("0x1E.type", 0),
            ("0x23.cellX", 1),
            ("0x2E.clans", 0),
            ("0x37.w0", 4),
            ("0x37.w1", 2),
            ("0x37.w2", 0),
        ]
    );
    // the clan-index reading is at chance: 132 observed against 128 expected
    assert_eq!(clan_index_hits, 132);
    assert!(
        (clan_index_expected - 128.0).abs() < 5.0,
        "the null expectation moved: {clan_index_expected}"
    );
}

#[test]
fn the_byte_list_is_invariant_under_the_variant_and_is_not_map_unique() {
    let Some(root) = corpus_root() else {
        eprintln!("SPELLFORCE_CORPUS unset - skipping");
        return;
    };
    let maps = corpus_maps(&root);
    assert_eq!(maps.len(), 181, "the documented corpus");

    // the _dark/_light pairs: the byte list is the same in both, the time of day is not
    let mut groups: BTreeMap<String, Vec<&PathBuf>> = BTreeMap::new();
    for path in &maps {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let stem = name.replace("_dark", "").replace("_light", "");
        groups.entry(stem).or_default().push(path);
    }
    let mut pairs = 0usize;
    let mut same_list = 0usize;
    let mut same_settings = 0usize;
    for paths in groups.values() {
        if paths.len() != 2 {
            continue;
        }
        pairs += 1;
        let a = facts_for(paths[0]);
        let b = facts_for(paths[1]);
        if a.payload == b.payload {
            same_list += 1;
        }
        let sa = MapDocument::load(paths[0]).expect("a readable map");
        let sb = MapDocument::load(paths[1]).expect("a readable map");
        let ka = sa
            .chunks_with(0x1F40)
            .first()
            .map(|c| c.payload.clone())
            .unwrap_or_default();
        let kb = sb
            .chunks_with(0x1F40)
            .first()
            .map(|c| c.payload.clone())
            .unwrap_or_default();
        if ka == kb {
            same_settings += 1;
        }
    }
    assert_eq!(pairs, 40);
    assert_eq!(same_list, 39, "the byte list is the same in 39 of 40 pairs");
    assert_eq!(same_settings, 34, "the map settings differ more often");
    // the byte list is not a per-map-unique block
    let mut distinct: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut seen: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
    for path in &maps {
        let f = facts_for(path);
        distinct.insert(f.payload.clone());
        *seen.entry(f.payload.clone()).or_insert(0) += 1;
    }
    assert_eq!(distinct.len(), 41, "41 distinct payloads over the corpus");
    let shared_maps = seen.values().filter(|n| **n > 1).sum::<usize>();
    assert_eq!(
        shared_maps, 168,
        "168 maps share their payload with another map"
    );
}

#[test]
fn the_roulette_covers_every_roll_of_rand_100() {
    let Some(root) = corpus_root() else {
        eprintln!("SPELLFORCE_CORPUS unset - skipping");
        return;
    };
    let maps = corpus_maps(&root);
    assert_eq!(maps.len(), 181, "the documented corpus");

    let mut rolls_checked = 0usize;
    let mut out_of_range = 0usize;
    let mut closed_form_mismatches = 0usize;
    for path in &maps {
        let f = facts_for(path);
        let values = &f.list.values;
        assert!(!values.is_empty(), "{} has a slot", f.name);
        // the closed form of the shipped loop: the first slot whose cumulative weight
        // reaches the roll
        let cumulative: Vec<u32> = values
            .iter()
            .scan(0u32, |sum, &v| {
                *sum += u32::from(v);
                Some(*sum)
            })
            .collect();
        let mut tally = vec![0usize; values.len()];
        for roll in 0..100u8 {
            let slot = usize::from(f.list.pick(roll));
            rolls_checked += 1;
            if slot >= values.len() {
                out_of_range += 1;
                continue;
            }
            tally[slot] += 1;
            let want = cumulative
                .iter()
                .position(|c| u32::from(roll) <= *c)
                .unwrap_or(0);
            if want != slot {
                closed_form_mismatches += 1;
            }
        }
        // The tally is the weight vector itself, up to the two boundaries of a `<=` test over
        // a roll of `0..100`: slot 0 also catches roll 0, and the slot whose cumulative weight
        // reaches 100 never sees roll 100.
        let mut expected: Vec<usize> = values.iter().map(|&w| usize::from(w)).collect();
        expected[0] += 1;
        match cumulative.iter().position(|c| *c == 100) {
            Some(0) => expected[0] = 100,
            Some(last) => expected[last] -= 1,
            None => {}
        }
        assert_eq!(tally, expected, "{} carries weights {:?}", f.name, values);
        assert_eq!(tally.iter().sum::<usize>(), 100, "{}", f.name);
    }
    assert_eq!(rolls_checked, 18_100, "181 maps x 100 rolls");
    assert_eq!(
        out_of_range, 0,
        "the sum-100 invariant is what covers every roll"
    );
    assert_eq!(closed_form_mismatches, 0);
}

#[test]
fn the_roulette_is_the_shipped_loop() {
    // one slot holding everything catches every roll
    let list = ByteList { values: vec![100] };
    assert!((0..100).all(|roll| list.pick(roll) == 0));

    // the `<=` boundary: slot 0 catches roll 0 even when its weight is 0
    let list = ByteList {
        values: vec![0, 100],
    };
    assert_eq!(list.pick(0), 0);
    assert!((1..100).all(|roll| list.pick(roll) == 1));

    // 70 / 30 -> slot 0 takes 71 rolls, slot 1 takes 29
    let list = ByteList {
        values: vec![70, 30],
    };
    let mut tally = [0usize; 2];
    for roll in 0..100u8 {
        tally[usize::from(list.pick(roll))] += 1;
    }
    assert_eq!(tally, [71, 29]);

    // 25 / 25 / 50 -> 26 / 25 / 49
    let list = ByteList {
        values: vec![25, 25, 50],
    };
    let mut tally = [0usize; 3];
    for roll in 0..100u8 {
        tally[usize::from(list.pick(roll))] += 1;
    }
    assert_eq!(tally, [26, 25, 49]);

    // a list that does NOT sum to 100 (a modded map): the rolls past the total fall through
    // to slot 0, exactly as the engine's initialised result does - the closure is what makes
    // the roulette total, and the parser does not enforce it
    let list = ByteList {
        values: vec![40, 40],
    };
    let mut tally = [0usize; 2];
    for roll in 0..100u8 {
        tally[usize::from(list.pick(roll))] += 1;
    }
    assert_eq!(tally, [60, 40], "20 rolls are not caught by the weights");

    // an empty list has no slot; the engine's initialised result is 0
    let empty = ByteList { values: vec![] };
    assert_eq!(empty.pick(0), 0);
    assert_eq!(empty.pick(200), 0);
}

#[test]
fn the_settings_weather_byte_is_not_the_slot_index() {
    let Some(root) = corpus_root() else {
        eprintln!("SPELLFORCE_CORPUS unset - skipping");
        return;
    };
    let maps = corpus_maps(&root);
    assert_eq!(maps.len(), 181, "the documented corpus");

    // The obvious map-side reading of "which weather is slot i" is the documented `0x1F40`
    // weather byte (`MapSettings::weather`, the payload's second byte). It is measured here
    // and REFUTED: 35 of the 149 settings-carrying maps name a slot past the end of their own
    // weight list, so the byte cannot be the list's index. What it does mean stays `unknown`.
    let mut carry_settings = 0usize;
    let mut carry_weather = 0usize;
    let mut weather_vocab: BTreeMap<u8, usize> = BTreeMap::new();
    let mut format_vocab: BTreeMap<u8, usize> = BTreeMap::new();
    let mut in_range = 0usize;
    let mut non_zero = 0usize;
    let mut argmax = 0usize;
    let mut argmax_below_three = 0usize;
    let mut single_slot = 0usize;
    let mut single_with_weather = 0usize;
    let mut single_zero = 0usize;
    for path in &maps {
        let doc = MapDocument::load(path).expect("a readable map");
        let list = doc.views.byte_list.as_ref().expect("a byte list");
        let values = &list.values;
        if values.len() == 1 {
            single_slot += 1;
        }
        let Some(settings) = &doc.views.settings else {
            continue;
        };
        carry_settings += 1;
        let Some(weather) = settings.weather else {
            continue;
        };
        carry_weather += 1;
        *weather_vocab.entry(weather).or_insert(0) += 1;
        if let Some(format) = settings.settings_format {
            *format_vocab.entry(format).or_insert(0) += 1;
        }
        if values.len() == 1 {
            single_with_weather += 1;
            if weather == 0 {
                single_zero += 1;
            }
        }
        let index = usize::from(weather);
        if index < values.len() {
            in_range += 1;
            if values[index] > 0 {
                non_zero += 1;
            }
        }
        let heaviest = values
            .iter()
            .enumerate()
            .max_by_key(|(i, w)| (**w, std::cmp::Reverse(*i)))
            .map(|(i, _)| i)
            .unwrap_or(0);
        if heaviest == index {
            argmax += 1;
        }
        if heaviest < 3 {
            argmax_below_three += 1;
        }
    }
    assert_eq!(carry_settings, 167, "maps carrying 0x1F40");
    assert_eq!(carry_weather, 149, "maps carrying a weather byte");
    assert_eq!(
        weather_vocab
            .iter()
            .map(|(k, v)| (*k, *v))
            .collect::<Vec<_>>(),
        vec![(0, 40), (1, 16), (2, 93)],
        "the weather byte's whole corpus vocabulary"
    );
    assert_eq!(
        format_vocab
            .iter()
            .map(|(k, v)| (*k, *v))
            .collect::<Vec<_>>(),
        vec![(0, 146), (1, 3)]
    );
    // the reading fails on every test that would make it an index: in range 114/149,
    // non-zero 64/149, heaviest 31/149
    assert_eq!(in_range, 114);
    assert_eq!(non_zero, 64);
    assert_eq!(argmax, 31);
    // and it is *below* the chance level: 105 maps have a heaviest slot among the byte's own
    // three values, so a byte drawn uniformly from {0, 1, 2} would land on it 105/3 = 35.0
    // times; the corpus lands 31
    assert_eq!(argmax_below_three, 105);
    assert!(
        (argmax as f64) < (argmax_below_three as f64) / 3.0,
        "31 against an expected 35.0"
    );
    assert_eq!(
        in_range - non_zero,
        50,
        "50 maps weight their own byte at 0"
    );
    // and the sharpest case: a map with a single slot of 100 still names weather 1 or 2 in
    // 35 of 61 settings-carrying single-slot maps
    assert_eq!(single_slot, 66);
    assert_eq!(single_with_weather, 61);
    assert_eq!(single_zero, 26);
}

#[test]
fn the_framing_is_refused_rather_than_truncated() {
    // a well-formed payload
    let ok = ByteList::parse(0x2C, &[0x01, 0x64]).expect("a byte list");
    assert_eq!(ok.values, vec![0x64]);
    assert_eq!(ok.count(), 1);
    assert_eq!(ok.total(), 100);

    // an empty payload has no count byte
    assert!(ByteList::parse(0x2C, &[]).is_err());
    // a count that over-runs the payload
    assert!(ByteList::parse(0x2C, &[0x07, 0x00]).is_err());
    // trailing bytes beyond the count
    assert!(ByteList::parse(0x2C, &[0x01, 0x64, 0x00]).is_err());
    // a zero count is an empty list, not an error
    let empty = ByteList::parse(0x2C, &[0x00]).expect("an empty list");
    assert!(empty.values.is_empty());
    assert_eq!(empty.total(), 0);

    // a malformed chunk is preserved, not dropped: the document keeps it as undecoded
    let bytes = container(0x2C, 1, &[0x07, 0x00]);
    let doc = MapDocument::parse(&bytes).expect("a container");
    assert!(
        doc.views.byte_list.is_none(),
        "the bad chunk is not projected"
    );
    assert_eq!(doc.views.undecoded.len(), 1);
    assert_eq!(doc.views.undecoded[0].bytes, vec![0x07, 0x00]);
    assert_eq!(doc.views.undecoded[0].chunk_id, 0x2C);
    // and it survives the re-encode
    let again = MapDocument::parse(&doc.encode()).expect("a container");
    assert_eq!(again.chunks[0].payload, vec![0x07, 0x00]);
    assert_eq!(again.views.undecoded.len(), 1);
}
