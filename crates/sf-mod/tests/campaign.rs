// SPDX-License-Identifier: GPL-3.0-or-later
//! MOD-02 tests: the SFSF custom-campaign manifest, its discovery and its resolution.
//!
//! The trees here are **authored by the tests** (stub `.map` files are empty files; the
//! discovery only checks existence), except the committed manifests under
//! `tests/fixtures/campaigns/`, which the scenario `custom_r41.scn` also points at.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_mod::campaign::{
    default_openforce_dir, discover_campaigns, discover_campaigns_with_mods,
    discover_campaigns_with_packs, folder_violation, is_plain_name, parse_manifest, CampaignDef,
    CampaignOrigin, AVATAR_TYPE_MAX, AVATAR_TYPE_MIN, MAX_CAMPAIGNS, RESERVED_FOLDERS,
    SFSF_CAMPAIGNS_DIR,
};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-campaign-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, bytes).unwrap();
}

/// A stub map: the discovery checks existence, never content.
fn stub_map(root: &Path, folder: &str, map: &str) {
    write(root, &format!("map/{folder}/{map}.map"), b"stub");
}

fn manifest(folder: &str, map: &str) -> String {
    format!(
        r#"{{
            "name": "{folder}",
            "author": "OpenForce",
            "description": "test campaign",
            "campaign_folder": "{folder}",
            "start_map": "{map}"
        }}"#
    )
}

// ----- the manifest --------------------------------------------------------------------------

#[test]
fn the_readme_example_parses_field_for_field() {
    // The example from the SFSF README's "Custom Campaigns" section.
    let def = parse_manifest(
        br#"{
            "name": "My Campaign",
            "author": "Your Name",
            "description": "A short description shown in the detail panel.",
            "campaign_folder": "mycampaign",
            "start_map": "mycampaign_start",
            "tutorial_map": "mycampaign_tutorial",
            "starterkit": "SK_mycampaign.des",
            "campaign_name_id": 6543,
            "avatar_type": 8
        }"#,
    )
    .unwrap();
    assert_eq!(
        def,
        CampaignDef {
            name: "My Campaign".into(),
            author: "Your Name".into(),
            description: "A short description shown in the detail panel.".into(),
            campaign_folder: "mycampaign".into(),
            start_map: "mycampaign_start".into(),
            tutorial_map: "mycampaign_tutorial".into(),
            starterkit: "SK_mycampaign.des".into(),
            campaign_name_id: Some(6543),
            avatar_type: Some(8),
            intro_video: String::new(),
        }
    );
}

#[test]
fn broken_input_never_panics_and_says_why() {
    for broken in [
        &b""[..],
        b"{",
        b"null",
        b"[]",
        b"{\"name\": 1}",
        b"{\"avatar_type\": \"x\"}",
        b"{\"campaign_name_id\": 99999}",
    ] {
        let err = parse_manifest(broken).unwrap_err();
        assert!(
            !err.is_empty(),
            "{:?} must name its reason",
            String::from_utf8_lossy(broken)
        );
    }
}

#[test]
fn the_reserved_folders_and_the_escapes_are_rejected() {
    assert_eq!(folder_violation("mycampaign"), Ok(()));
    assert_eq!(folder_violation("campaign"), Ok(()));
    for bad in [
        "save",
        "temp",
        "char",
        "campaign2",
        "campaign3",
        "SAVE",
        "..",
        "a/b",
        "a\\b",
        "a:b",
        "x..y",
    ] {
        assert!(folder_violation(bad).is_err(), "{bad} must be rejected");
    }
    assert_eq!(RESERVED_FOLDERS.len(), 5);
    assert!(is_plain_name("000_Greyfell"));
    assert!(!is_plain_name("map/000_Greyfell"));
}

#[test]
fn the_avatar_range_is_the_custom_one() {
    assert_eq!(AVATAR_TYPE_MIN, 8);
    assert_eq!(AVATAR_TYPE_MAX, 23);
    // SFSF writes -1 for "unset"; it is not a campaign type to validate or register.
    assert_eq!(
        parse_manifest(br#"{"avatar_type": -1}"#)
            .unwrap()
            .avatar_type,
        None
    );
}

// ----- discovery -----------------------------------------------------------------------------

#[test]
fn an_install_layout_campaign_is_found_with_the_install_as_payload_root() {
    let install = scratch("install-layout");
    write(
        &install,
        &format!("{SFSF_CAMPAIGNS_DIR}/demo.json"),
        manifest("demofolder", "demo_start").as_bytes(),
    );
    stub_map(&install, "demofolder", "demo_start");

    let list = discover_campaigns(&install, &[], &[]);
    assert_eq!(list.campaigns.len(), 1, "{list:?}");
    let entry = &list.campaigns[0];
    assert_eq!(entry.origin, CampaignOrigin::InstallSfsf);
    assert_eq!(entry.payload_root, install);
    assert_eq!(entry.def.campaign_folder, "demofolder");
    assert!(entry.start_map_candidates()[0].starts_with(&install));
}

#[test]
fn a_selfcontained_folder_campaign_is_found_with_its_own_root() {
    let openforce = scratch("openforce-folder");
    write(
        &openforce.join("my_campaign"),
        "manifest.json",
        manifest("mypack", "mypack_start").as_bytes(),
    );
    stub_map(&openforce.join("my_campaign"), "mypack", "mypack_start");

    let list = discover_campaigns(
        &scratch("empty-install"),
        std::slice::from_ref(&openforce),
        &[],
    );
    assert_eq!(list.campaigns.len(), 1, "{list:?}");
    let entry = &list.campaigns[0];
    assert_eq!(entry.origin, CampaignOrigin::OpenForceFolder);
    assert_eq!(entry.payload_root, openforce.join("my_campaign"));
}

#[test]
fn a_mod_sfsf_campaign_is_found_with_the_mod_folder_as_payload_root() {
    let install = scratch("mod-install");
    let mod_dir = scratch("mod-folder");
    write(
        &mod_dir,
        &format!("{SFSF_CAMPAIGNS_DIR}/demo.json"),
        manifest("modcampaign", "mod_start").as_bytes(),
    );
    stub_map(&mod_dir, "modcampaign", "mod_start");

    let list =
        discover_campaigns_with_mods(&install, &[], &[], std::slice::from_ref(&mod_dir), &[]);
    assert_eq!(list.campaigns.len(), 1, "{list:?}");
    let entry = &list.campaigns[0];
    assert_eq!(entry.origin, CampaignOrigin::ModSfsf);
    assert_eq!(entry.payload_root, mod_dir);
    assert_eq!(
        entry.manifest,
        mod_dir.join(SFSF_CAMPAIGNS_DIR).join("demo.json")
    );
    assert!(entry.resolve_map("mod_start").is_some());
}

#[test]
fn a_missing_map_rejects_the_campaign_with_the_framework_reason() {
    let install = scratch("missing-map");
    write(
        &install,
        &format!("{SFSF_CAMPAIGNS_DIR}/demo.json"),
        manifest("demofolder", "demo_start").as_bytes(),
    );
    let list = discover_campaigns(&install, &[], &[]);
    assert!(list.campaigns.is_empty());
    assert_eq!(list.skipped.len(), 1);
    assert!(
        list.skipped[0].reasons[0].contains("start_map \"demo_start\" not found"),
        "{list:?}"
    );
}

#[test]
fn a_map_may_resolve_through_the_later_roots() {
    // The scenario's shape: a self-contained manifest whose maps live in the corpus/install.
    let corpus = scratch("corpus");
    stub_map(&corpus, "campaign", "000_Greyfell");
    let dir = scratch("demo-dir");
    write(
        &dir,
        "greyfell_demo.json",
        br#"{ "name": "Greyfell Demo", "campaign_folder": "campaign", "start_map": "000_Greyfell" }"#,
    );
    let install = scratch("install2");
    let list = discover_campaigns(&install, &[dir], &[corpus.clone(), install.clone()]);
    assert_eq!(list.campaigns.len(), 1, "{list:?}");
    let resolved = list.campaigns[0].resolve_map("000_Greyfell").unwrap();
    assert_eq!(
        resolved,
        corpus.join("map").join("campaign").join("000_Greyfell.map")
    );
}

#[test]
fn the_payload_root_shadows_the_later_roots() {
    let corpus = scratch("corpus2");
    stub_map(&corpus, "pack", "start");
    let dir = scratch("pack-dir");
    write(&dir, "pack.json", manifest("pack", "start").as_bytes());
    stub_map(&dir, "pack", "start"); // the campaign's own copy
    let list = discover_campaigns(&scratch("install3"), std::slice::from_ref(&dir), &[corpus]);
    assert_eq!(list.campaigns.len(), 1);
    assert_eq!(
        list.campaigns[0].resolve_map("start").unwrap(),
        dir.join("map").join("pack").join("start.map"),
        "the campaign's own map wins"
    );
}

#[test]
fn the_committed_broken_fixtures_are_skipped_with_reasons() {
    // The manifests the scenario's search folder also carries; the demo's map is a corpus stub.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/campaigns");
    let corpus = scratch("fixture-corpus");
    stub_map(&corpus, "campaign", "000_Greyfell");
    let list = discover_campaigns(&scratch("install4"), &[fixtures], &[corpus]);
    assert!(
        list.campaigns.iter().any(|c| c.def.name == "Greyfell Demo"),
        "{list:?}"
    );
    let no_name = list
        .skipped
        .iter()
        .find(|s| s.manifest.file_name().unwrap() == "broken_no_name.json")
        .unwrap();
    assert!(
        no_name.reasons.iter().any(|r| r.contains("\"name\"")),
        "{no_name:?}"
    );
    let bad_folder = list
        .skipped
        .iter()
        .find(|s| s.manifest.file_name().unwrap() == "broken_bad_folder.json")
        .unwrap();
    assert!(
        bad_folder
            .reasons
            .iter()
            .any(|r| r.contains("no \"..\"") || r.contains("plain folder name")),
        "{bad_folder:?}"
    );
}

#[test]
fn duplicate_folders_collide_and_duplicate_names_only_warn() {
    let install = scratch("conflicts");
    let campaigns = install.join(SFSF_CAMPAIGNS_DIR);
    // a and b share the name (a warning); a and c share the folder (a rejection).
    write(
        &campaigns,
        "a.json",
        br#"{ "name": "Same Name", "campaign_folder": "pack", "start_map": "start" }"#,
    );
    write(
        &campaigns,
        "b.json",
        br#"{ "name": "Same Name", "campaign_folder": "pack2", "start_map": "start" }"#,
    );
    write(
        &campaigns,
        "c.json",
        br#"{ "name": "Other", "campaign_folder": "pack", "start_map": "other" }"#,
    );
    stub_map(&install, "pack", "start");
    stub_map(&install, "pack2", "start");
    stub_map(&install, "pack", "other");

    let list = discover_campaigns(&install, &[], &[]);
    assert_eq!(list.campaigns.len(), 2, "{list:?}");
    assert_eq!(list.skipped.len(), 1, "{list:?}");
    assert!(
        list.campaigns[1]
            .notes
            .iter()
            .any(|n| n.contains("reuses the name")),
        "b.json's shared name warns: {list:?}"
    );
    assert!(list.skipped[0].reasons[0].contains("already claimed"));
}

#[test]
fn the_registry_is_capped_at_sixteen() {
    let install = scratch("cap");
    let campaigns = install.join(SFSF_CAMPAIGNS_DIR);
    for i in 0..18 {
        write(
            &campaigns,
            &format!("c{i:02}.json"),
            manifest(&format!("pack{i:02}"), "start").as_bytes(),
        );
        stub_map(&install, &format!("pack{i:02}"), "start");
    }
    let list = discover_campaigns(&install, &[], &[]);
    assert_eq!(list.campaigns.len(), MAX_CAMPAIGNS);
    assert_eq!(list.skipped.len(), 2);
    assert!(list.skipped[0].reasons[0].contains("full"));
}

#[test]
fn a_missing_documents_folder_is_an_outcome_not_an_error() {
    let nowhere = scratch("nowhere").join("no").join("such").join("dir");
    let list = discover_campaigns(&scratch("install5"), &[nowhere], &[]);
    assert!(list.campaigns.is_empty());
    assert!(list.skipped.is_empty());
}

#[test]
fn the_default_openforce_dir_is_the_save_roots_sibling() {
    // Only meaningful with a home; the shape is what the shell relies on.
    if let Some(dir) = default_openforce_dir() {
        assert!(dir.ends_with("OpenForce/campaigns"), "{dir:?}");
    }
}

#[test]
fn campaign_types_and_save_folders_follow_the_hooks() {
    let install = scratch("types");
    write(
        &install,
        &format!("{SFSF_CAMPAIGNS_DIR}/demo.json"),
        manifest("pack", "start").as_bytes(),
    );
    stub_map(&install, "pack", "start");
    let list = discover_campaigns(&install, &[], &[]);
    let entry = &list.campaigns[0];
    assert_eq!(entry.campaign_type(0), 3, "the first custom type is 3");
    assert_eq!(
        entry.save_folder(Path::new("/saves")),
        Path::new("/saves").join("pack")
    );
}

// --- A campaign as one pack (CAMPAIGN-PACK lane B) -------------------------------------------

/// A campaign pack at `dir/<file>`: `campaign.json` at the root, the maps and one script. The
/// archive is built directly (these tests need no mod index, only the pack format).
fn campaign_pack(dir: &Path, file: &str, folder: &str, map: &str) -> PathBuf {
    let mut writer = sf_pack::PackWriter::new();
    writer.add(sf_pack::EntryInput::new(
        "campaign.json",
        manifest(folder, map).into_bytes(),
    ));
    writer.add(sf_pack::EntryInput::new(
        format!("map/{folder}/{map}.map"),
        b"packed map".to_vec(),
    ));
    writer.add(sf_pack::EntryInput::new(
        "script/p901/n0.lua",
        b"-- packed".to_vec(),
    ));
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(file);
    std::fs::write(&path, writer.finish().unwrap()).unwrap();
    path
}

#[test]
fn a_campaign_pack_in_the_campaigns_folder_registers_with_its_maps_read_from_inside() {
    let root = scratch("pack-found");
    let campaigns = root.join("campaigns");
    let pack = campaign_pack(&campaigns, "ember.ofpak", "EmberRoad", "e1");
    let list = discover_campaigns(&root, std::slice::from_ref(&campaigns), &[]);
    assert!(list.skipped.is_empty(), "{:?}", list.skipped);
    let entry = &list.campaigns[0];
    assert_eq!(entry.payload_root, pack);
    assert_eq!(entry.manifest, pack);
    assert_eq!(entry.origin, CampaignOrigin::OpenForceFolder);
    // The start map is found by its logical name; the cache file keeps the manifest's case.
    let map = entry.resolve_map("e1").unwrap();
    assert!(map.ends_with("map/EmberRoad/e1.map"), "{}", map.display());
    assert_eq!(std::fs::read(map).unwrap(), b"packed map");
    // The payload mounts as an overlay: a script by its logical name.
    assert!(sf_mod::campaign::payload_has(&pack, "script/p901/n0.lua"));
    assert!(!sf_mod::campaign::payload_has(&pack, "script/p901/n1.lua"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_pack_without_a_manifest_is_not_a_campaign_and_a_bad_manifest_says_why() {
    let root = scratch("pack-odd");
    let campaigns = root.join("campaigns");
    std::fs::create_dir_all(&campaigns).unwrap();
    let mut writer = sf_pack::PackWriter::new();
    writer.add(sf_pack::EntryInput::new("data/12.json", b"[]".to_vec()));
    std::fs::write(campaigns.join("plain.ofpak"), writer.finish().unwrap()).unwrap();
    let mut writer = sf_pack::PackWriter::new();
    writer.add(sf_pack::EntryInput::new(
        "campaign.json",
        b"{not json".to_vec(),
    ));
    std::fs::write(campaigns.join("broken.ofpak"), writer.finish().unwrap()).unwrap();
    let list = discover_campaigns(&root, std::slice::from_ref(&campaigns), &[]);
    assert!(list.campaigns.is_empty());
    assert_eq!(list.skipped.len(), 1, "the broken manifest is listed");
    assert!(list.skipped[0].manifest.ends_with("broken.ofpak"));
    assert!(list
        .notes
        .iter()
        .any(|n| n.contains("plain.ofpak") && n.contains("not a campaign")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_pack_and_a_folder_of_the_same_campaign_folder_collide() {
    let root = scratch("pack-collide");
    let campaigns = root.join("campaigns");
    write(
        &campaigns,
        "first/campaign.json",
        manifest("Same", "m").as_bytes(),
    );
    stub_map(&campaigns.join("first"), "Same", "m");
    campaign_pack(&campaigns, "second.ofpak", "Same", "m");
    let list = discover_campaigns(&root, std::slice::from_ref(&campaigns), &[]);
    assert_eq!(list.campaigns.len(), 1);
    assert_eq!(list.skipped.len(), 1);
    assert!(list.skipped[0].reasons[0].contains("already claimed"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_campaign_pack_in_the_mods_folder_is_listed_once_and_other_mod_packs_are_left_alone() {
    let root = scratch("pack-in-mods");
    let mods = root.join("mods");
    let pack = campaign_pack(&mods, "ember.ofpak", "EmberRoad", "e1");
    let mut writer = sf_pack::PackWriter::new();
    writer.add(sf_pack::EntryInput::new("data/12.json", b"[]".to_vec()));
    std::fs::write(mods.join("rows.ofpak"), writer.finish().unwrap()).unwrap();
    let list = discover_campaigns_with_packs(&root, &[], std::slice::from_ref(&mods), &[]);
    assert!(list.skipped.is_empty(), "{:?}", list.skipped);
    assert_eq!(
        list.campaigns.len(),
        1,
        "the mod pack that is no campaign is not listed"
    );
    assert_eq!(list.campaigns[0].payload_root, pack);
    assert!(list.notes.iter().all(|n| !n.contains("rows.ofpak")));
    // The same pack kept in a campaigns folder as well: the second claim is refused, not listed.
    let campaigns = root.join("campaigns");
    campaign_pack(&campaigns, "ember.ofpak", "EmberRoad", "e1");
    let both = discover_campaigns_with_packs(
        &root,
        std::slice::from_ref(&campaigns),
        std::slice::from_ref(&mods),
        &[],
    );
    assert_eq!(both.campaigns.len(), 1);
    assert_eq!(both.skipped.len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_mods_root_is_one_scan_without_its_registry_and_with_each_pack_once() {
    let root = scratch("mods-root");
    let mods = root.join("mods");
    let pack = campaign_pack(&mods, "ember.ofpak", "EmberRoad", "e1");
    write(&mods, "mods.json", br#"{"mods":[]}"#);
    // The mods root is both a campaigns folder and a pack folder (as the game passes it).
    let list = discover_campaigns_with_packs(
        &root,
        std::slice::from_ref(&mods),
        std::slice::from_ref(&mods),
        &[],
    );
    assert!(list.skipped.is_empty(), "{:?}", list.skipped);
    assert_eq!(list.campaigns.len(), 1);
    assert_eq!(list.campaigns[0].manifest, pack);
    let _ = std::fs::remove_dir_all(&root);
}
