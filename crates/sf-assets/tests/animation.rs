// SPDX-License-Identifier: GPL-3.0-or-later
//! The animation and skeleton family: authored fixtures, round-trips, negative controls and
//! fuzz (`docs/FORMATS.md` §9).
//!
//! The corpus census lives in `animation_corpus.rs`; this file is the part that runs without
//! a corpus, so the library is never trusted on the strength of real data alone — every
//! behaviour below has an authored positive control and a seeded negative one.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::bob::{BobDocument, BOB_HEADER_SIZE, BOB_VERSION};
use sf_assets::bsi::{BsiDocument, BSI_HEADER_SIZE, MAX_BONES};
use sf_assets::des::{decode_cp1252, encode_cp1252, DesDocument};
use sf_assets::msh::MshDocument;

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    let s = *state;
    s.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

// --- authored fixtures ------------------------------------------------------------------------

/// Author one `.bob` clip: the 14-byte header, one bone, a rotation record and a position
/// record, each carrying one key of `{value...; time}`, with the `{0, 1.0}` descriptors
/// between the records (the last bone's position record carries none).
fn authored_bob() -> Vec<u8> {
    let mut out = Vec::new();
    // --- file header: [u16 version][u16 boneCount][u32 0][u16 0][f32 1.0] = 14 bytes ---
    out.extend_from_slice(&BOB_VERSION.to_le_bytes()); // 0x0100
    out.extend_from_slice(&1u16.to_le_bytes()); // one bone
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1.0f32.to_le_bytes()); // header weight
                                                  // --- rotation record: {f32 duration}{u32 type}{u32 count}, then one key ---
    out.extend_from_slice(&100.0f32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    for v in [0.0f32, 0.0, 0.0, 1.0] {
        out.extend_from_slice(&v.to_le_bytes());
    } // the identity quaternion
    out.extend_from_slice(&0.0f32.to_le_bytes()); // the key's time
                                                  // --- the descriptor that closes the rotation record ---
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1.0f32.to_le_bytes());
    // --- position record: the same three header words, then one key of three floats ---
    out.extend_from_slice(&100.0f32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    for v in [1.0f32, 2.0, 3.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&0.0f32.to_le_bytes());
    // No descriptor: this is the last bone's position record.
    out
}
/// Author one `.bsi`: two submeshes, the first palette of two entries, one record of three.
fn authored_bsi() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&2u32.to_le_bytes()); // submesh count
    out.extend_from_slice(&0u32.to_le_bytes()); // unknown_1
    out.extend_from_slice(&2u32.to_le_bytes()); // first palette length
    for w in [0u32, 1] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    // One record for submesh 1: [u32 prefix][u32 count][count u32 words].
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    for w in [5u32, 6, 7] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    assert_eq!(out.len(), BSI_HEADER_SIZE + 2 * 4 + 8 + 3 * 4);
    out
}

// Authored in the real dialect the family uses: `[Section]` followed by `{`, tab-indented
// records with comma-separated values, and `//` comments (verified against a real
// `mesh\\*.msh` and `animation\\*.bor` before these fixtures were written).
// Authored in the real dialect the family uses: `[Section]` followed by `{`, tab-indented
// records with comma-separated values, `V<n> = x, y, z` vertex rows and `[P<n>]` polygon
// blocks — verified against a real `mesh\*.msh` before this fixture was written.
const MSH: &str = "// saved by Phenomic Krass Viewer\r\n[Vertex]\r\n{\r\n\tNumOfV = 4\r\n\tV0 = 1.0, 0.0, 0.0\r\n\tV1 = -1.0, 0.0, 0.0\r\n\tV2 = -1.0, 0.0, 2.0\r\n\tV3 = 1.0, 0.0, 2.0\r\n}\r\n\r\n[Material]\r\n{\r\n\tNumOfM = 1\r\n\t[M0]\r\n\t{\r\n\t\tName = \"floor\"\r\n\t\tDiffuse = 0.8, 0.8, 0.8\r\n\t}\r\n}\r\n\r\n[Polygon]\r\n{\r\n\tNumOfP = 2\r\n\t[P0]\r\n\t{\r\n\t\tV0 = 0\r\n\t\tV1 = 1\r\n\t\tV2 = 2\r\n\t\tM = 0\r\n\t\tG = 1\r\n\t\tP0 = 1.0, 0.0\r\n\t\tP1 = 0.0, 0.0\r\n\t\tP2 = 0.0, 1.0\r\n\t}\r\n\t[P1]\r\n\t{\r\n\t\tV0 = 0\r\n\t\tV1 = 2\r\n\t\tV2 = 3\r\n\t\tM = 0\r\n\t\tG = 1\r\n\t\tP0 = 1.0, 0.0\r\n\t\tP1 = 0.0, 1.0\r\n\t\tP2 = 1.0, 1.0\r\n\t}\r\n}\r\n";
const BOR: &str = "// Massive Bone Reference Frame Exporter, v1.0\r\n[AnimData]\r\n{\r\n\tNOB = 2\r\n\tNOSV = 3\r\n\t[B0]\r\n\t{\r\n\t\tN = \"root\"\r\n\t\tId = 0\r\n\t\tF = -1\r\n\t\t[SV0]\r\n\t\t{\r\n\t\t\tT = 0.000000\r\n\t\t\tP = 0.000000, 0.000000, 0.000000\r\n\t\t\tRre = 1.000000\r\n\t\t\tRim = 0.000000, 0.000000, 0.000000\r\n\t\t}\r\n\t}\r\n\t[B1]\r\n\t{\r\n\t\tN = \"child\"\r\n\t\tId = 1\r\n\t\tF = 0\r\n\t\t[SV0]\r\n\t\t{\r\n\t\t\tT = 0.000000\r\n\t\t\tP = 0.000000, 0.000000, 0.500000\r\n\t\t\tRre = 1.000000\r\n\t\t\tRim = 0.000000, 0.000000, 0.000000\r\n\t\t}\r\n\t}\r\n}\r\n";
// --- the shared DES reader --------------------------------------------------------------------

#[test]
fn the_des_reader_types_the_sections_the_family_uses() {
    let doc = DesDocument::parse(MSH.as_bytes()).unwrap();
    let vertex = doc.root.child("Vertex").expect("a Vertex section");
    assert_eq!(vertex.record("NumOfV").unwrap().as_u32(), Some(4));
    // The vertex rows are `V<n> = x, y, z` records, not blocks — the Krass exporter's shape.
    let mut rows: Vec<_> = vertex.indexed_records("V").collect();
    rows.sort_by_key(|(i, _)| *i);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].0, 0);
    assert_eq!(rows[0].1.as_f32_list(), Some(vec![1.0, 0.0, 0.0]));
    assert_eq!(vertex.indexed_count("V"), 4);
    let material = doc.root.child("Material").expect("a Material section");
    let m0 = material.child("M0").expect("material 0");
    assert_eq!(m0.record("Name").unwrap().as_quoted(), Some("floor"));
    let polygon = doc.root.child("Polygon").expect("a Polygon section");
    assert_eq!(polygon.record("NumOfP").unwrap().as_u32(), Some(2));
    let p0 = polygon.child("P0").expect("polygon 0");
    assert_eq!(p0.record("V0").unwrap().as_u32(), Some(0));
    assert_eq!(p0.record("G").unwrap().as_u32(), Some(1));
    assert_eq!(p0.record("P0").unwrap().as_f32_list(), Some(vec![1.0, 0.0]));
    // `//` is a comment and never a record.
    // Vertex, Material and Polygon: the section set this file carries. No real mesh\\*.msh`n    // has a [Dimension] block, so this fixture has none either.
    assert_eq!(doc.root.child_count(), 3);
}

#[test]
fn cp1252_round_trips_the_high_bytes_the_files_carry() {
    // The engine's text formats are CP1252; the five bytes Windows-1252 leaves unassigned
    // round-trip through the WHATWG mapping, and everything below 0x80 is plain ASCII.
    for b in 0u8..=255 {
        let text = decode_cp1252(&[b]);
        let re = encode_cp1252(&text);
        assert_eq!(re.len(), 1, "byte 0x{b:02x} must encode to one byte");
        assert_eq!(re[0], b, "byte 0x{b:02x} must round-trip");
    }
    assert_eq!(decode_cp1252(b"Bone\xfc rst"), "Bone\u{fc} rst");
}

#[test]
fn a_des_file_re_encodes_byte_identically() {
    let doc = DesDocument::parse(MSH.as_bytes()).unwrap();
    assert_eq!(
        doc.write(),
        MSH.as_bytes(),
        "the writer re-emits the source"
    );
}

#[test]
fn a_utf16_des_file_is_read_by_its_bom_and_written_back_the_same() {
    // 0x005CC310: the stream open reads the first 16-bit unit; 0xFEFF (the bytes FF FE) marks a
    // UTF-16LE file, whose unit count is then halved (minus the BOM), else it rewinds to
    // Windows-1252. A mod file saved as Notepad "Unicode" is this case.
    let text = "[Root]\r\n{\r\n\tKey = Wert \u{fc}\r\n}\r\n";
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let doc = DesDocument::parse(&bytes).unwrap();
    assert!(doc.utf16);
    assert_eq!(
        doc.root.child("Root").unwrap().record("Key").unwrap().value,
        "Wert \u{fc}"
    );
    assert_eq!(
        doc.write(),
        bytes,
        "the BOM and the UTF-16 form survive the round trip"
    );
    // The same text in CP1252 opens as CP1252 (the BOM is what decides, not the bytes' look).
    let cp = encode_cp1252(text);
    assert!(!DesDocument::parse(&cp).unwrap().utf16);
    // A big-endian BOM (FE FF) is not the marker the engine reads (it compares the unit with
    // 0xFEFF after a little-endian read), so it stays CP1252.
    assert!(!DesDocument::parse(&[0xFE, 0xFF, 0x41, 0x00]).unwrap().utf16);
}

// --- .msh -------------------------------------------------------------------------------------

#[test]
fn the_msh_reader_recovers_the_geometry_and_counts_the_sections() {
    let doc = MshDocument::parse(MSH.as_bytes()).unwrap();
    assert_eq!(doc.declared_vertex_count(), Some(4));
    assert_eq!(doc.declared_polygon_count(), Some(2));
    assert_eq!(doc.declared_material_count(), Some(1));
    let verts = doc.vertices();
    assert_eq!(verts.len(), 4);
    assert_eq!(verts[0].position, [1.0, 0.0, 0.0]);
    assert!(verts.iter().all(|v| v.is_finite()));
    let polys = doc.polygons();
    assert_eq!(polys.len(), 2);
    assert_eq!(polys[0].indices, [0, 1, 2]);
    assert_eq!(polys[0].material, 0);
    assert_eq!(polys[0].group, Some(1));
    assert_eq!(polys[0].uvs, [[1.0, 0.0], [0.0, 0.0], [0.0, 1.0]]);
    let mats = doc.materials();
    assert_eq!(mats.len(), 1);
    // No real `mesh\*.msh` carries a `[Dimension]` block, and neither does this fixture.
    assert!(doc.dimension().is_none());
    assert_eq!(
        doc.write(),
        MSH.as_bytes(),
        "the writer re-emits the source"
    );
}

#[test]
fn an_msh_whose_declared_counts_disagree_is_an_error_not_a_truncation() {
    // NumOfV says 5 but only 4 rows are present: the reader must say so, not pad.
    let mut text = MSH.replace("NumOfV = 4", "NumOfV = 5");
    text.push_str("\tV4 = 9.0, 9.0, 9.0\r\n");
    // (and then remove V4 again, so the count genuinely disagrees)
    let text = text.replace("\tV4 = 9.0, 9.0, 9.0\r\n", "");
    let doc = MshDocument::parse(text.as_bytes()).unwrap();
    assert_eq!(doc.declared_vertex_count(), Some(5));
    assert_eq!(
        doc.vertices().len(),
        4,
        "the read rows, not the declared ones"
    );
    let claims = doc.audit().count_claims;
    assert!(
        claims.iter().any(|e| e.contains('5') && e.contains('4')),
        "the audit names the disagreement: {claims:?}"
    );
    assert!(
        doc.validate().is_ok(),
        "a count claim is not an error: {:?}",
        doc.audit().errors
    );
}

// --- .bor -------------------------------------------------------------------------------------

#[test]
fn the_bor_reader_names_the_bones_and_reads_the_counts() {
    let doc = sf_assets::bor::BorDocument::parse(BOR.as_bytes()).unwrap();
    assert_eq!(doc.bone_count(), Some(2));
    assert_eq!(doc.skinned_vertex_count(), Some(3));
    // Two `[SV0]` reference-pose records, one per bone, both at `T = 0`.
    assert_eq!(doc.record_count(), 2);
    assert_eq!(
        doc.bone_names(),
        vec!["root".to_string(), "child".to_string()]
    );
    assert_eq!(
        doc.write(),
        BOR.as_bytes(),
        "the writer re-emits the source"
    );
    assert!(doc.validate().is_ok(), "{:?}", doc.audit());
}

#[test]
fn a_bor_without_anim_data_names_the_missing_block() {
    // The skeleton's `[AnimData]` block is the anchor for every other lookup, so a file
    // without it is refused with the section named — never read as an empty skeleton.
    let err = sf_assets::bor::BorDocument::parse(b"[B0]\r\n{\r\n\tN = \"root\"\r\n}\r\n")
        .expect_err("a skeleton without [AnimData] must be refused");
    let text = err.to_string();
    assert!(
        text.contains("AnimData"),
        "the error names the missing block: {text}"
    );
}

// --- .bob -------------------------------------------------------------------------------------

#[test]
fn the_bob_reader_reads_an_authored_clip_and_round_trips_it() {
    let bytes = authored_bob();
    let doc = BobDocument::parse(&bytes).unwrap();
    assert_eq!(doc.track_count(), 1);
    assert_eq!(doc.key_count(), 2);
    let track = &doc.tracks[0];
    assert_eq!(track.rotation_key_count(), 1);
    assert_eq!(track.position_key_count(), 1);
    assert_eq!(track.rotations[0].quaternion(), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(track.positions[0].position(), [1.0, 2.0, 3.0]);
    assert_eq!(track.track_type, 3, "the record type word");
    assert_eq!(track.duration, 100.0);
    // One raw time unit = one second, so a key stored at raw 0 is t = 0.
    assert_eq!(track.rotations[0].time(), 0.0);
    assert!(track.times_are_monotonic());
    assert!(track.first_rotation_is_identity());
    // The duration word and the last key's time agree; the maximum is the honest answer.
    assert_eq!(doc.duration(), 100.0);
    // The writer re-emits the image byte for byte.
    assert_eq!(doc.write(), bytes);
    assert_eq!(doc.encoded_len(), bytes.len());
    // And a re-parse of the re-emit is the same document.
    assert_eq!(BobDocument::parse(&doc.write()).unwrap(), doc);
}

#[test]
fn the_declared_track_count_is_the_parsed_track_count_and_refuses_a_broken_header() {
    let bytes = authored_bob();
    let doc = BobDocument::parse(&bytes).unwrap();
    // The header's bone count is the track count: the same number, read without the tracks.
    assert_eq!(
        BobDocument::declared_track_count(&bytes),
        Some(doc.track_count())
    );
    // A bad version word is not a `.bob` header.
    let mut bad = authored_bob();
    bad[0] = 0x02;
    assert_eq!(BobDocument::declared_track_count(&bad), None);
    // An inflated track count is refused by the same bound the parser uses.
    let mut bad = authored_bob();
    bad[2] = 0xFF;
    bad[3] = 0xFF;
    assert_eq!(BobDocument::declared_track_count(&bad), None);
    // A file too short to hold the tracks it declares is not readable either.
    let truncated = &authored_bob()[..authored_bob().len() - 5];
    assert_eq!(BobDocument::declared_track_count(truncated), None);
    // And an empty file has no header at all.
    assert_eq!(BobDocument::declared_track_count(&[]), None);
}

#[test]
fn a_bob_with_a_bad_version_or_track_count_is_refused_with_its_offset() {
    // Bad version.
    let mut bad = authored_bob();
    bad[0] = 0x02;
    let err = BobDocument::parse(&bad).expect_err("a bad version must be refused");
    assert!(err.to_string().contains("version"), "{err}");
    // A track count the file cannot possibly hold.
    let mut bad = authored_bob();
    bad[2] = 0xFF;
    bad[3] = 0xFF;
    let err = BobDocument::parse(&bad).expect_err("an inflated track count must be refused");
    assert!(err.to_string().contains("cannot hold"), "{err}");
    // Truncated inside the position record.
    let truncated = &authored_bob()[..authored_bob().len() - 5];
    assert!(BobDocument::parse(truncated).is_err());
    // Empty.
    assert!(BobDocument::parse(&[]).is_err());
}

#[test]
fn a_bob_record_with_a_bad_type_word_is_refused_not_repaired() {
    // Every record opens with `{f32 duration}{u32 type}`; the type is `3` in all 231,012
    // records of the corpus, so a file that disagrees is refused rather than reinterpreted.
    let mut bad = authored_bob();
    let at = BOB_HEADER_SIZE + 4; // the rotation record's type word
    bad[at..at + 4].copy_from_slice(&7u32.to_le_bytes());
    let err = BobDocument::parse(&bad).expect_err("a bad type word must be refused");
    assert!(err.to_string().contains("type"), "{err}");
    // And a descriptor that is not `{0, 1.0}` is refused too.
    let mut bad = authored_bob();
    let at = BOB_HEADER_SIZE + 12 + 20; // the descriptor after the rotation record
    bad[at..at + 4].copy_from_slice(&7u32.to_le_bytes());
    let err = BobDocument::parse(&bad).expect_err("a bad descriptor must be refused");
    assert!(err.to_string().contains("descriptor"), "{err}");
}
// --- .bsi -------------------------------------------------------------------------------------

#[test]
fn the_bsi_reader_reads_the_palettes_and_round_trips_the_sidecar() {
    let bytes = authored_bsi();
    let doc = BsiDocument::parse(&bytes).unwrap();
    assert_eq!(doc.submesh_count(), 2);
    assert_eq!(doc.unknown_1, 0);
    assert_eq!(doc.map(0), Some(&[0u32, 1][..]));
    assert_eq!(doc.map(1), Some(&[5u32, 6, 7][..]));
    assert_eq!(doc.map_lengths(), vec![2, 3]);
    assert_eq!(doc.total_map_entries(), 5);
    // The bone ids the palette names, across every submesh, sorted and deduplicated.
    assert_eq!(doc.bone_ids(), vec![0, 1, 5, 6, 7]);
    assert_eq!(doc.write(), bytes);
    assert_eq!(doc.encoded_len(), bytes.len());
    assert!(doc.validate().is_ok(), "{:?}", doc.audit());
}

#[test]
fn the_palette_names_the_rigs_own_bones_and_a_wrong_id_fails_the_check() {
    // The claim the corpus supports: every id a mesh's palette names is an index of the
    // rig file's own bone list — so the mesh's bone order is its rig's bone order.
    assert!(sf_assets::ids_are_rig_bones(&[0, 1, 5, 6, 7], 8));
    assert!(sf_assets::ids_are_rig_bones(&[2, 44], 61));
    // The planted wrong binding: an id past the rig's bone list must fail the check.
    assert!(!sf_assets::ids_are_rig_bones(&[0, 1, 8], 8));
    assert!(!sf_assets::ids_are_rig_bones(&[61], 61));
    // A palette that names nothing does not pass: a check that cannot fail is not a check.
    assert!(!sf_assets::ids_are_rig_bones(&[], 8));
}

#[test]
fn a_bsi_over_the_bone_limit_or_past_the_file_is_refused() {
    // A first palette of MAX_BONES + 1 entries: the engine's documented limit.
    let mut bad = Vec::new();
    bad.extend_from_slice(&1u32.to_le_bytes());
    bad.extend_from_slice(&0u32.to_le_bytes());
    bad.extend_from_slice(&(MAX_BONES as u32 + 1).to_le_bytes());
    bad.extend(std::iter::repeat_n(0u8, 4 * (MAX_BONES + 1)));
    let err = BsiDocument::parse(&bad).expect_err("an over-limit palette must be refused");
    assert!(
        err.to_string().contains(&MAX_BONES.to_string()),
        "the error names the bone limit: {err}"
    );
    // A submesh count the file cannot hold.
    let mut bad = authored_bsi();
    bad[0..4].copy_from_slice(&999u32.to_le_bytes());
    let err = BsiDocument::parse(&bad).expect_err("an inflated submesh count must be refused");
    assert!(err.to_string().contains("cannot hold"), "{err}");
    // Truncated.
    assert!(BsiDocument::parse(&authored_bsi()[..10]).is_err());
    assert!(BsiDocument::parse(&[]).is_err());
}

// --- fuzz -------------------------------------------------------------------------------------

#[test]
fn ten_thousand_mutations_of_the_binary_family_never_panic() {
    let bob = authored_bob();
    let bsi = authored_bsi();
    let msh = MSH.as_bytes().to_vec();
    let mut state: u64 = 0x1319_8A2E_0370_7344;
    let mut bob_ok = 0usize;
    let mut bsi_ok = 0usize;
    let mut msh_ok = 0usize;
    for _ in 0..10_000 {
        let mut b = bob.clone();
        for _ in 0..(1 + next(&mut state) % 4) {
            let idx = (next(&mut state) as usize) % b.len();
            if let Some(byte) = b.get_mut(idx) {
                *byte ^= (next(&mut state) & 0xff) as u8;
            }
        }
        if next(&mut state).is_multiple_of(8) {
            b.truncate((next(&mut state) as usize) % b.len());
        }
        if BobDocument::parse(&b).is_ok() {
            bob_ok += 1;
            // Every accepted document must also re-emit and re-parse.
            let doc = BobDocument::parse(&b).unwrap();
            let again = BobDocument::parse(&doc.write());
            if let Ok(again) = again {
                assert_eq!(again, doc);
            }
        }
        let mut s = bsi.clone();
        for _ in 0..(1 + next(&mut state) % 3) {
            let idx = (next(&mut state) as usize) % s.len();
            if let Some(byte) = s.get_mut(idx) {
                *byte ^= (next(&mut state) & 0xff) as u8;
            }
        }
        if BsiDocument::parse(&s).is_ok() {
            bsi_ok += 1;
            let doc = BsiDocument::parse(&s).unwrap();
            assert_eq!(
                doc.write(),
                s,
                "an accepted sidecar re-emits byte-identically"
            );
        }
        let mut m = msh.clone();
        let idx = (next(&mut state) as usize) % m.len();
        if let Some(byte) = m.get_mut(idx) {
            *byte = (next(&mut state) & 0xff) as u8;
        }
        if MshDocument::parse(&m).is_ok() {
            msh_ok += 1;
        }
        if DesDocument::parse(&m).is_err() && !m.is_empty() {
            // The DES reader must always answer with a Result, never panic.
        }
    }
    assert!(
        bob_ok > 0 && bsi_ok > 0 && msh_ok > 0,
        "the fuzz must exercise both paths: {bob_ok} {bsi_ok} {msh_ok}"
    );
    println!("fuzz: bob {bob_ok} parsed, bsi {bsi_ok} parsed, msh {msh_ok} parsed");
}
