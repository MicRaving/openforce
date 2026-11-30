// SPDX-License-Identifier: GPL-3.0-or-later
//! Install a package into a mods folder (M-E9): copy an `.ofpak` into `<mods>/<id>.ofpak` and name
//! it in `mods.json`. The package is never unpacked.
//!
//! # What is checked before anything is written
//!
//! [`sf_mod::package::verify`] checks the archive end to end: the names are plain relative paths,
//! the index lists exactly the files the archive holds, every file has its listed size and hash
//! (and the archive's own crc32 on read), and `sfmod.json` names the same mod id as the index.
//! Install is where a package is put into a mods folder, so it pays for that check once; the
//! game's boot opens the same package with the cheap [`sf_mod::package::open`], which reads the
//! index and nothing else.
//!
//! # What is written
//!
//! 1. The file is copied to a staging name beside the target, its length checked against the
//!    source, and renamed to `<mods>/<id>.ofpak`. Installing never overwrites: a file that is
//!    already there is refused, and the player removes the old package first.
//! 2. `mods.json` in the same folder gets the mod: a new enabled entry at the end of the list, or
//!    the path of the existing entry with this id repointed at the package. Every other entry
//!    keeps its place. A `mods.json` that does not parse is refused, not replaced.
//! 3. If the list cannot be written, the package just installed is removed again.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// What an install wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub mod_id: String,
    pub version: String,
    /// The package file now in the mods folder.
    pub path: PathBuf,
    /// The number of mod files the package carries (the index is not counted).
    pub files: usize,
    /// The package's size on disk, in bytes.
    pub bytes: u64,
}

/// Check a package and install it into `mods_dir`.
pub fn install(package: &Path, mods_dir: &Path) -> Result<Installed, String> {
    let (id, version, files) = {
        let opened = sf_mod::package::verify(package)?;
        (
            opened.index.mod_id.clone(),
            opened.index.version.clone(),
            opened.index.files.len(),
        )
    };

    std::fs::create_dir_all(mods_dir)
        .map_err(|e| format!("cannot create {}: {e}", mods_dir.display()))?;
    let file_name = sf_mod::package::file_name_for(&id);
    let target = mods_dir.join(&file_name);
    if target.exists() {
        return Err(format!(
            "{} already exists; remove the installed mod first",
            target.display()
        ));
    }
    let staging = mods_dir.join(format!(".{file_name}.installing"));
    if staging.exists() {
        return Err(format!(
            "{} is left over from an earlier install; remove it first",
            staging.display()
        ));
    }
    let source_len = std::fs::metadata(package)
        .map_err(|e| format!("cannot read {}: {e}", package.display()))?
        .len();
    let copied = std::fs::copy(package, &staging).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("cannot copy into {}: {e}", staging.display())
    })?;
    if copied != source_len {
        let _ = std::fs::remove_file(&staging);
        return Err(format!(
            "the copy is {copied} bytes; the package is {source_len}"
        ));
    }
    std::fs::rename(&staging, &target).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("cannot move the package into {}: {e}", target.display())
    })?;

    if let Err(e) = name_in_load_list(mods_dir, &id, &file_name) {
        let _ = std::fs::remove_file(&target);
        return Err(e);
    }

    Ok(Installed {
        mod_id: id,
        version,
        path: target,
        files,
        bytes: source_len,
    })
}

/// What [`install_campaign`] installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignInstalled {
    /// The campaign pack now in the campaigns folder (`<campaigns>/<mod id>.ofpak`): the game's
    /// campaign payload, read as it is.
    pub dir: PathBuf,
    /// The files the pack carries (the index is not counted).
    pub files: usize,
}

/// Install the campaign in a package where the game's Custom Campaigns screen looks
/// (`sf_mod::default_openforce_dir`, MOD-02): the pack is **copied** to `<campaigns_dir>/<mod
/// id>.ofpak` and checked again there. Nothing is unpacked: the game reads the campaign's maps and
/// platform scripts from the pack itself (`docs/spec/CAMPAIGN-PACK.md`, CAMPAIGN-PACK-3); the data
/// rows the campaign adds (platforms, portals, quests, texts) still reach the game through the
/// load list, from the same file installed by [`install`]. Returns `None` when the package has no
/// `campaign.json` (a mod that is not a campaign).
///
/// Refused: a pack or a folder of that id already in the campaigns folder (an older install
/// unpacked into `<campaigns>/<mod id>/`: the player removes it first, or the two would claim the
/// same campaign folder), a `campaign.json` that is not a manifest object. The copy goes to a
/// staging name, its length is compared, it is renamed, and the renamed file is opened with
/// [`sf_mod::package::verify`] again; a failure removes it.
pub fn install_campaign(
    package: &Path,
    campaigns_dir: &Path,
) -> Result<Option<CampaignInstalled>, String> {
    let (id, files) = {
        let opened = sf_mod::package::verify(package)?;
        let manifest = sf_mod::MANIFEST_FILE;
        if !opened.archive.entries().iter().any(|e| e.name == manifest) {
            return Ok(None);
        }
        let bytes = opened
            .archive
            .read(manifest)
            .map_err(|e| format!("cannot read {manifest}: {e:?}"))?;
        sf_mod::parse_manifest(&bytes).map_err(|e| format!("{manifest}: {e}"))?;
        (opened.index.mod_id.clone(), opened.index.files.len())
    };
    let file_name = sf_mod::package::file_name_for(&id);
    let target = campaigns_dir.join(&file_name);
    let old_folder = campaigns_dir.join(&id);
    if target.exists() || old_folder.exists() {
        return Err(format!(
            "{} already exists; remove the installed campaign first",
            if target.exists() {
                target.display()
            } else {
                old_folder.display()
            }
        ));
    }
    std::fs::create_dir_all(campaigns_dir)
        .map_err(|e| format!("cannot create {}: {e}", campaigns_dir.display()))?;
    let staging = campaigns_dir.join(format!(".{file_name}.installing"));
    let _ = std::fs::remove_file(&staging);
    let source_len = std::fs::metadata(package)
        .map_err(|e| format!("cannot read {}: {e}", package.display()))?
        .len();
    let copied = std::fs::copy(package, &staging).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("cannot copy into {}: {e}", staging.display())
    })?;
    if copied != source_len {
        let _ = std::fs::remove_file(&staging);
        return Err(format!(
            "the copy is {copied} bytes; the package is {source_len}"
        ));
    }
    std::fs::rename(&staging, &target).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("cannot move the pack into {}: {e}", target.display())
    })?;
    // The check on the installed file: the game reads exactly this one, end to end.
    if let Err(e) = sf_mod::package::verify(&target) {
        let _ = std::fs::remove_file(&target);
        return Err(format!("the installed pack does not check: {e}"));
    }
    Ok(Some(CampaignInstalled { dir: target, files }))
}
/// Add the mod to `mods.json` under `mods_dir`, or repoint its entry at the package.
fn name_in_load_list(mods_dir: &Path, id: &str, file_name: &str) -> Result<(), String> {
    let list_path = mods_dir.join(sf_mod::LOAD_LIST_NAME);
    let mut value: Value = if list_path.exists() {
        // The list must parse with the game's own reader before it is rewritten.
        let bytes = std::fs::read(&list_path)
            .map_err(|e| format!("cannot read {}: {e}", list_path.display()))?;
        sf_mod::LoadList::parse(&bytes)
            .map_err(|e| format!("{} is not a load list: {e}", list_path.display()))?;
        serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} is not JSON: {e}", list_path.display()))?
    } else {
        json!({ "mods": [] })
    };
    let object = value
        .as_object_mut()
        .ok_or_else(|| format!("{} must be one JSON object", list_path.display()))?;
    let mods = object
        .entry("mods")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| format!("{}: \"mods\" must be an array", list_path.display()))?;
    let position = mods
        .iter()
        .position(|e| e.get("id").and_then(Value::as_str) == Some(id));
    match position {
        Some(i) => {
            // The list parsed above, so an entry with an id is an object.
            if let Some(entry) = mods.get_mut(i).and_then(Value::as_object_mut) {
                entry.insert("path".to_string(), json!(file_name));
            }
        }
        None => mods.push(json!({ "id": id, "path": file_name })),
    }

    let text = serde_json::to_string_pretty(&value)
        .map_err(|e| format!("cannot write {}: {e}", list_path.display()))?;
    let staging = mods_dir.join(format!(".{}.tmp", sf_mod::LOAD_LIST_NAME));
    std::fs::write(&staging, text.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", staging.display()))?;
    std::fs::rename(&staging, &list_path).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("cannot update {}: {e}", list_path.display())
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use sf_pack::{EntryInput, PackWriter};

    fn package_bytes(files: Vec<(String, Vec<u8>)>) -> Vec<u8> {
        sf_mod::package::build("demo", "1.0.0", None, files).expect("build")
    }

    fn manifest() -> (String, Vec<u8>) {
        (
            sf_mod::MANIFEST_NAME.to_string(),
            br#"{"id":"demo","name":"Demo","version":"1.0.0"}"#.to_vec(),
        )
    }

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        root
    }

    #[test]
    fn a_valid_package_installs_and_is_named_in_the_load_list() {
        let root = scratch("ofpak-install-ok");
        let pkg = root.join("demo-1.0.0.ofpak");
        std::fs::write(
            &pkg,
            package_bytes(vec![manifest(), ("data/12.json".into(), b"[]".to_vec())]),
        )
        .expect("write");
        let mods = root.join("mods");
        std::fs::create_dir_all(&mods).expect("dir");
        std::fs::write(
            mods.join(sf_mod::LOAD_LIST_NAME),
            br#"{"mods":[{"id":"other","path":"other"}]}"#,
        )
        .expect("write list");

        let done = install(&pkg, &mods).expect("install");
        assert_eq!(done.files, 2);
        assert_eq!(done.path, mods.join("demo.ofpak"));
        assert!(!mods.join(".demo.ofpak.installing").exists());
        let list = sf_mod::LoadList::load(&mods).expect("load").expect("some");
        let ids: Vec<&str> = list.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["other", "demo"], "the other entry keeps its place");
        assert_eq!(list.entries[1].path, "demo.ofpak");
        assert!(list.entries[1].enabled);

        // A second install of the same mod is refused, and the file is not replaced.
        let before = std::fs::read(mods.join("demo.ofpak")).expect("read");
        assert!(install(&pkg, &mods).is_err());
        assert_eq!(
            std::fs::read(mods.join("demo.ofpak")).expect("read"),
            before
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_campaign_package_is_copied_as_one_pack_and_the_game_discovers_it() {
        let root = scratch("ofpak-install-campaign");
        let pkg = root.join("demo-1.0.0.ofpak");
        std::fs::write(
            &pkg,
            package_bytes(vec![
                manifest(),
                ("data/2052.json".into(), b"{}".to_vec()),
                (
                    "campaign.json".into(),
                    br#"{"name":"D","campaign_folder":"Demo","start_map":"a"}"#.to_vec(),
                ),
                ("map/Demo/a.map".into(), vec![1, 2, 3]),
                ("script/p901/n0.lua".into(), b"-- x".to_vec()),
            ]),
        )
        .expect("write");
        let campaigns = root.join("campaigns");
        let done = install_campaign(&pkg, &campaigns)
            .expect("install")
            .expect("it is a campaign");
        assert_eq!(done.dir, campaigns.join("demo.ofpak"));
        assert_eq!(done.files, 5, "every file of the pack");
        assert_eq!(
            std::fs::read(&done.dir).expect("read"),
            std::fs::read(&pkg).expect("read"),
            "the pack is copied as it is, not unpacked"
        );
        assert!(!campaigns.join("demo").exists(), "no folder is written");
        assert!(!campaigns.join(".demo.ofpak.installing").exists());
        // The game's discovery reads the pack: manifest from its root, the map by name from inside.
        let list = sf_mod::discover_campaigns(&root, std::slice::from_ref(&campaigns), &[]);
        assert!(list.skipped.is_empty(), "{:?}", list.skipped);
        let entry = list.campaigns.first().expect("registered");
        assert_eq!(entry.def.name, "D");
        assert_eq!(entry.payload_root, done.dir);
        assert!(entry.resolve_map("a").is_some_and(|p| p.is_file()));
        // The pack is never overwritten, and an old unpacked folder of the same id blocks it too.
        assert!(install_campaign(&pkg, &campaigns).is_err());
        std::fs::remove_file(&done.dir).expect("remove");
        std::fs::create_dir_all(campaigns.join("demo")).expect("dir");
        assert!(install_campaign(&pkg, &campaigns).is_err());
        // A package that is not a campaign installs nothing.
        let plain = root.join("plain.ofpak");
        std::fs::write(&plain, package_bytes(vec![manifest()])).expect("write");
        assert_eq!(install_campaign(&plain, &campaigns).expect("ok"), None);
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn a_damaged_package_is_refused_and_nothing_is_installed() {
        let root = scratch("ofpak-install-damaged");
        let bytes = package_bytes(vec![manifest(), ("data/12.json".into(), b"[]".to_vec())]);
        let pkg_path = root.join("demo.ofpak");
        std::fs::write(&pkg_path, &bytes).expect("write");
        let at = sf_mod::package::open(&pkg_path)
            .expect("open")
            .archive
            .entry("data/12.json")
            .expect("entry")
            .payload_offset as usize;
        let mut damaged = bytes.clone();
        damaged[at] ^= 0xFF;
        let bad = root.join("bad.ofpak");
        std::fs::write(&bad, &damaged).expect("write");
        let mods = root.join("mods");
        assert!(install(&bad, &mods).is_err());
        assert!(!mods.join("demo.ofpak").exists());
        assert!(!mods.join(sf_mod::LOAD_LIST_NAME).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_hostile_entry_name_is_refused() {
        let root = scratch("ofpak-install-hostile");
        // The packer refuses `..`, so the hostile name is a drive-letter path the packer accepts.
        let index = sf_mod::package::index_text(
            "demo",
            "1.0.0",
            None,
            &[sf_mod::package::IndexFile {
                rel: "sfmod.json".to_string(),
                hash: sf_mod::package::file_hash(b"{}"),
                bytes: 2,
            }],
        );
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new(
            sf_mod::package::INDEX_NAME,
            index.into_bytes(),
        ));
        writer.add(EntryInput::new("C:/evil.txt", b"pwned".to_vec()));
        writer.add(EntryInput::new(sf_mod::MANIFEST_NAME, b"{}".to_vec()));
        let pkg = root.join("evil.ofpak");
        std::fs::write(&pkg, writer.finish().expect("write")).expect("write");
        let mods = root.join("mods");
        assert!(install(&pkg, &mods).is_err());
        assert!(!mods.exists() || std::fs::read_dir(&mods).expect("dir").next().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A project with an overlay, a script copy and a texture goes through export, install and the
    /// loader, and every file reads back identical. The texture is copied as bytes (the import
    /// pipeline is not run here). Skips without `SPELLFORCE_INSTALL`, so no game data is needed to
    /// run the suite; the install is only the gate.
    #[test]
    fn a_project_round_trips_through_export_install_and_the_loader() {
        let Some(_install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            println!("skip: SPELLFORCE_INSTALL unset");
            return;
        };
        let root = scratch("ofpak-round-trip");
        let src = root.join("src");
        let files: Vec<(&str, Vec<u8>)> = vec![
            (
                sf_mod::MANIFEST_NAME,
                br#"{"id":"demo","name":"Demo","version":"1.0.0"}"#.to_vec(),
            ),
            (
                "data/2026.json",
                br#"{"chunk":2026,"row_sets":[{"key":1,"rows":[{"fields":{"Count":0,"SpellID":3553}}]}]}"#
                    .to_vec(),
            ),
            ("script/greet.lua", b"greeting = \"hello\"\n".to_vec()),
            (
                "texture/tile.dds",
                vec![0x44, 0x44, 0x53, 0x20, 1, 2, 3, 255, 0, 9],
            ),
        ];
        for (rel, bytes) in &files {
            let path = src.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            std::fs::write(&path, bytes).expect("write");
        }
        let project = crate::project::Project {
            mod_id: "demo".to_string(),
            version: "1.0.0".to_string(),
            ..crate::project::Project::new()
        };
        let project_file = src.join("demo.sfedit");
        std::fs::write(&project_file, project.to_json().expect("json")).expect("write");

        let package = crate::package::export::export(&project_file, &root.join("out"), None)
            .expect("export")
            .path;
        let mods = root.join("mods");
        install(&package, &mods).expect("install");

        let set = sf_mod::ModSet::resolve(&mods);
        assert_eq!(set.ids(), vec!["demo".to_string()], "{:?}", set.notes());
        let mut vfs = sf_io::vfs::Vfs::new();
        let notes = set.mount(&mut vfs);
        assert!(notes.is_empty(), "the mount is clean: {notes:?}");
        for (rel, bytes) in &files {
            let read = vfs.read_virtual(rel).expect(rel);
            assert_eq!(&read, bytes, "{rel} reads back identical");
        }
        let scripts = set.script_files().expect("scripts");
        assert_eq!(scripts.len(), 1, "one script");
        assert_eq!(scripts[0].key, "script/greet.lua");
        assert_eq!(scripts[0].bytes, files[2].1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
