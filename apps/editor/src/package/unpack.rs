// SPDX-License-Identifier: GPL-3.0-or-later
//! Open a campaign pack in the editor (`docs/spec/CAMPAIGN-PACK.md`, CAMPAIGN-PACK-3): the editor
//! writes files, so a pack is unpacked into a project folder and the project stays a folder.
//!
//! What is written: every file of the pack into `<dest>/<mod id>/`, byte for byte, then the
//! project file `<mod id>.sfedit` beside them (the pack does not carry one: [`super::export`]
//! leaves `.sfedit` out). Nothing is overwritten: a folder that already exists is refused. The pack
//! is checked end to end first ([`sf_mod::package::verify`]); a pack without `campaign.json` at its
//! root is not a campaign and is refused.

use std::path::{Path, PathBuf};

use crate::project::Project;

/// What [`unpack_campaign`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unpacked {
    /// The project folder (`<dest>/<mod id>`).
    pub dir: PathBuf,
    /// The project file inside it, ready for "Open project".
    pub project_file: PathBuf,
    /// The pack's files written (the index and the project file are not counted).
    pub files: usize,
}

/// Unpack the campaign pack at `pack` into a new project folder under `dest`.
pub fn unpack_campaign(pack: &Path, dest: &Path) -> Result<Unpacked, String> {
    let opened = sf_mod::package::verify(pack)?;
    let manifest_name = sf_mod::MANIFEST_FILE;
    if !opened.index.files.iter().any(|f| f.rel == manifest_name) {
        return Err(format!(
            "{} has no {manifest_name} at its root: it is a mod, not a campaign",
            pack.display()
        ));
    }
    let id = opened.index.mod_id.clone();
    let dir = dest.join(&id);
    if dir.exists() {
        return Err(format!(
            "{} already exists; remove it or open the project there",
            dir.display()
        ));
    }
    let staging = dest.join(format!(".{id}.unpacking"));
    let _ = std::fs::remove_dir_all(&staging);
    let result = write_files(&opened, &staging).and_then(|files| {
        std::fs::rename(&staging, &dir)
            .map_err(|e| format!("cannot move the project into {}: {e}", dir.display()))?;
        Ok(files)
    });
    let files = match result {
        Ok(files) => files,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };

    let mut project = Project::new();
    project.mod_id = id.clone();
    project.display_name = opened.manifest.name.clone();
    project.version = opened.index.version.clone();
    project.dependencies = opened
        .manifest
        .depends
        .iter()
        .map(|d| d.id.clone())
        .collect();
    for file in &opened.index.files {
        if file.rel.starts_with("map/") && file.rel.ends_with(".map") {
            project.add_content(file.rel.clone(), "map");
        } else if file.rel.starts_with("data/") && file.rel.ends_with(".json") {
            project.add_content(file.rel.clone(), "overlay");
        }
    }
    let project_file = dir.join(format!("{id}.sfedit"));
    if let Err(e) = project.save(&project_file) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("cannot write the project file: {e}"));
    }
    Ok(Unpacked {
        dir,
        project_file,
        files,
    })
}

/// Write every indexed file of `opened` under `root`, creating the folders.
fn write_files(opened: &sf_mod::package::Package, root: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    let mut count = 0usize;
    for file in &opened.index.files {
        // `open` has checked that the name is a plain relative path.
        let bytes = opened
            .archive
            .read(&file.rel)
            .map_err(|e| format!("cannot read {}: {e:?}", file.rel))?;
        let target = root.join(&file.rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        std::fs::write(&target, &bytes)
            .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("unpack_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pack(dir: &Path, with_campaign: bool) -> PathBuf {
        let mut files: Vec<(String, Vec<u8>)> = vec![
            (
                "sfmod.json".into(),
                br#"{"id":"demo","name":"Demo Road","version":"1.0.0"}"#.to_vec(),
            ),
            ("map/Demo/a.map".into(), vec![1, 2, 3]),
            ("script/p901/n0.lua".into(), b"-- n0".to_vec()),
        ];
        if with_campaign {
            files.push((
                "campaign.json".into(),
                br#"{"name":"Demo Road","campaign_folder":"Demo","start_map":"a"}"#.to_vec(),
            ));
        }
        let bytes = sf_mod::package::build("demo", "1.0.0", None, files).unwrap();
        let path = dir.join("demo-1.0.0.ofpak");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_campaign_pack_unpacks_into_a_project_folder() {
        let root = scratch("roundtrip");
        let pak = pack(&root, true);
        let done = unpack_campaign(&pak, &root.join("projects")).unwrap();
        assert_eq!(done.files, 4);
        assert_eq!(
            std::fs::read(done.dir.join("map/Demo/a.map")).unwrap(),
            [1, 2, 3]
        );
        assert!(done.project_file.is_file());
        let project = Project::load(&done.project_file).unwrap();
        assert_eq!(project.mod_id, "demo");
        assert_eq!(project.display_name, "Demo Road");
        assert!(project.content.iter().any(|c| c.path == "map/Demo/a.map"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_mod_without_a_campaign_manifest_and_an_existing_folder_are_refused() {
        let root = scratch("refused");
        let plain = pack(&root, false);
        let dest = root.join("projects");
        let err = unpack_campaign(&plain, &dest).unwrap_err();
        assert!(err.contains("not a campaign"), "{err}");
        assert!(!dest.join("demo").exists());

        let pak = pack(&root, true);
        unpack_campaign(&pak, &dest).unwrap();
        let again = unpack_campaign(&pak, &dest).unwrap_err();
        assert!(again.contains("already exists"), "{again}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
