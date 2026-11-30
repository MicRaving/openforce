// SPDX-License-Identifier: GPL-3.0-or-later
//! Rewriting a sealed folder pack: new entries into `<folder>.ofpak` without unpacking it.
//!
//! The setup seals `textures_hd/` into `textures_hd.ofpak` and removes the loose folder
//! (`docs/spec/SETUP-01-INSTALL.md`). Two later jobs still have to change that archive:
//!
//! * a **ready-made pack** placed from a download gets the converter's per-output record
//!   written into it (the record must travel in the pack, `ASSETS-04-PACK-8`; a loose record
//!   would be removed by the next pack stage or make the placed pack look like a folder to
//!   repack);
//! * a **repair** replaces a few flagged outputs and updates that record.
//!
//! The rewrite itself is [`sf_pack::patch_archive`] (`ASSETS-04-PACK-12`): every kept entry's
//! payload is copied as a **byte range** - a stored texture is never inflated or recompressed, a
//! zstd entry keeps its own frame - the replacement files are framed by the packer's rule, the
//! result is verified entry by entry (size and crc32), and only then is the temporary renamed
//! over the pack. A stop or a failure leaves the old pack untouched.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};
use sf_pack::Archive;

/// What one rewrite produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rewritten {
    /// The entries in the new pack.
    pub entries: usize,
    /// Entries replaced or added from the caller's files.
    pub replaced: usize,
    /// Entries the caller dropped.
    pub removed: usize,
    /// The archive's size on disk after the rewrite.
    pub bytes: u64,
}

fn pack_error(what: &str, path: &Path, e: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Io)
        .context(format!("{what} {}", path.display()))
        .context(e.to_string())
}

/// Rewrite `<root>/<folder>.ofpak`: replace or add the entries named in `replaced` (relative to
/// the folder, the bytes read from the files they name), drop `removed`, keep every other entry
/// as it is. The new pack is verified entry by entry before it replaces the old one, and the
/// replaced files (which live under the folder) are removed once the pack holds them.
///
/// `progress` gets the bytes copied, written and checked and returns `false` to stop; a stop is
/// an error and leaves the old pack as it was.
pub fn rewrite_folder_pack(
    root: &Path,
    folder: &str,
    replaced: &BTreeMap<String, PathBuf>,
    removed: &BTreeSet<String>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> R<Rewritten> {
    let pack = root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION));
    let archive = Archive::open(&pack).map_err(|e| pack_error("read", &pack, e))?;
    let prefix = format!("{folder}/");
    let mut plan = sf_pack::PatchPlan::new();
    for relative in removed {
        let name = format!("{prefix}{relative}");
        // The caller lists names that should be gone; one the pack no longer holds is no work.
        if archive.contains(&name) {
            plan.remove(name);
        }
    }
    for (relative, path) in replaced {
        plan.replace(format!("{prefix}{relative}"), path);
    }
    let report = sf_pack::patch_archive(&pack, &plan, None, progress)
        .map_err(|e| pack_error("rewrite", &pack, e))?;
    // The pack holds the replaced files now: the loose copies are the stale half of a pair.
    for relative in replaced.keys() {
        let _ = std::fs::remove_file(root.join(folder).join(relative));
    }
    Ok(Rewritten {
        entries: report.entries,
        replaced: report.replaced + report.added,
        removed: report.removed,
        bytes: report.archive_bytes,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_pack::{EntryInput, PackWriter};

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sfkit-packwrite-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pack(root: &Path, entries: &[(&str, Vec<u8>)]) {
        let mut writer = PackWriter::new();
        for (name, bytes) in entries {
            writer.add(EntryInput::new(name.to_string(), bytes.clone()));
        }
        std::fs::write(root.join("textures_hd.ofpak"), writer.finish().unwrap()).unwrap();
    }

    #[test]
    fn a_rewrite_replaces_adds_and_drops_without_touching_the_rest() {
        let root = scratch("basic");
        let kept = vec![7u8; 128];
        // A stored entry (a texture) and a compressed one (text), so both copy paths run.
        let text = b"a line of the record ".repeat(64);
        pack(
            &root,
            &[
                ("textures_hd/a.ktx2", kept.clone()),
                ("textures_hd/notes.txt", text.clone()),
                ("textures_hd/gone.ktx2", vec![1u8; 32]),
            ],
        );
        std::fs::create_dir_all(root.join("textures_hd")).unwrap();
        std::fs::write(root.join("textures_hd/a.ktx2"), vec![9u8; 256]).unwrap();
        std::fs::write(root.join("textures_hd/manifest.json"), b"{\"entries\":{}}").unwrap();
        let mut replaced = BTreeMap::new();
        replaced.insert("a.ktx2".to_string(), root.join("textures_hd/a.ktx2"));
        replaced.insert(
            "manifest.json".to_string(),
            root.join("textures_hd/manifest.json"),
        );
        let removed: BTreeSet<String> = ["gone.ktx2".to_string()].into_iter().collect();
        let rewritten =
            rewrite_folder_pack(&root, "textures_hd", &replaced, &removed, &mut |_| true).unwrap();
        assert_eq!(rewritten.entries, 3, "a, notes and the record");
        assert_eq!(rewritten.replaced, 2);
        assert_eq!(rewritten.removed, 1);
        let archive = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        assert_eq!(archive.read("textures_hd/a.ktx2").unwrap(), vec![9u8; 256]);
        assert_eq!(archive.read("textures_hd/notes.txt").unwrap(), text);
        assert_eq!(
            archive.read("textures_hd/manifest.json").unwrap(),
            b"{\"entries\":{}}"
        );
        assert!(!archive.contains("textures_hd/gone.ktx2"));
        // The replaced loose files went with the pack that holds them.
        assert!(!root.join("textures_hd/a.ktx2").exists());
        assert!(!root.join("textures_hd/manifest.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_refusal_leaves_the_old_pack_and_its_loose_files_alone() {
        let root = scratch("refuse");
        pack(&root, &[("textures_hd/a.ktx2", vec![7u8; 32])]);
        let before = std::fs::read(root.join("textures_hd.ofpak")).unwrap();
        std::fs::create_dir_all(root.join("textures_hd")).unwrap();
        let mut replaced = BTreeMap::new();
        // A replacement that is not there: the rewrite refuses before it writes anything.
        replaced.insert("a.ktx2".to_string(), root.join("textures_hd/absent.ktx2"));
        assert!(rewrite_folder_pack(
            &root,
            "textures_hd",
            &replaced,
            &BTreeSet::new(),
            &mut |_| true
        )
        .is_err());
        assert_eq!(
            std::fs::read(root.join("textures_hd.ofpak")).unwrap(),
            before
        );
        assert!(!root.join("textures_hd.ofpak.tmp").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_record_written_into_the_pack_is_read_back() {
        let root = scratch("record");
        pack(&root, &[("textures_hd/a.ktx2", vec![7u8; 32])]);
        std::fs::create_dir_all(root.join("textures_hd")).unwrap();
        let record = br#"{"version":1,"entries":{"hd:a":{"upscale":"placed"}}}"#;
        std::fs::write(root.join("textures_hd/manifest.json"), record).unwrap();
        let mut replaced = BTreeMap::new();
        replaced.insert(
            "manifest.json".to_string(),
            root.join("textures_hd/manifest.json"),
        );
        rewrite_folder_pack(
            &root,
            "textures_hd",
            &replaced,
            &BTreeSet::new(),
            &mut |_| true,
        )
        .unwrap();
        let archive = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        assert_eq!(archive.read("textures_hd/manifest.json").unwrap(), record);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_removal_the_pack_no_longer_holds_is_no_work() {
        let root = scratch("gone");
        pack(
            &root,
            &[
                ("textures_hd/a.ktx2", vec![7u8; 32]),
                ("textures_hd/b.ktx2", vec![8u8; 32]),
            ],
        );
        let removed: BTreeSet<String> = ["absent.ktx2".to_string()].into_iter().collect();
        let rewritten = rewrite_folder_pack(
            &root,
            "textures_hd",
            &BTreeMap::new(),
            &removed,
            &mut |_| true,
        )
        .unwrap();
        assert_eq!(rewritten.entries, 2);
        assert_eq!(rewritten.removed, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_kept_compressed_entry_moves_with_its_own_frame() {
        let root = scratch("frame");
        let text = b"the record line that zstd makes small. ".repeat(64);
        pack(
            &root,
            &[
                ("textures_hd/a.ktx2", vec![7u8; 32]),
                ("textures_hd/notes.txt", text.clone()),
            ],
        );
        let before = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        let frame_before = before.entry("textures_hd/notes.txt").unwrap().clone();
        std::fs::create_dir_all(root.join("textures_hd")).unwrap();
        std::fs::write(root.join("textures_hd/a.ktx2"), vec![9u8; 64]).unwrap();
        let mut replaced = BTreeMap::new();
        replaced.insert("a.ktx2".to_string(), root.join("textures_hd/a.ktx2"));
        rewrite_folder_pack(
            &root,
            "textures_hd",
            &replaced,
            &BTreeSet::new(),
            &mut |_| true,
        )
        .unwrap();
        let after = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        let frame_after = after.entry("textures_hd/notes.txt").unwrap();
        // Copied by range: the same frame, the same crc, the same stored length.
        assert_eq!(frame_after.compression, frame_before.compression);
        assert_eq!(frame_after.stored_size, frame_before.stored_size);
        assert_eq!(frame_after.crc32, frame_before.crc32);
        assert_eq!(after.read("textures_hd/notes.txt").unwrap(), text);
        let _ = std::fs::remove_dir_all(&root);
    }
}
