// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a map comes from (shared by the game, the campaign discovery and, later, the editor): a
//! map is found by its name (`map/campaign/000_Greyfell.map`) in the
//! first source that holds it - a folder root with the file loose, or the same root's `map.ofpak`
//! (the installer's pack of the `map/` folder, `docs/spec/SETUP-01-INSTALL.md` SETUP-01-9;
//! `docs/spec/CAMPAIGN-PACK.md`).
//!
//! The logical name of a map never includes the pack: a save records `map\Campaign\...`, and the
//! same save loads whether the map is loose or packed. The map loader and the world builders take
//! a file, so a packed map's verified bytes are written once to a **content-addressed cache**
//! (`<cache>/<crc32>-<size>/<name as asked>`) and that file is handed on; the path keeps the
//! `map/<folder>/<file>` tail the save code derives its logical name from, in the case the caller
//! asked for (a pack's index is lower case, a table-2052 path is not).

use std::path::{Path, PathBuf};

use sf_pack::Archive;

/// The pack of a root's `map/` folder: `<root>/map.ofpak`, entries named `map/<path>`.
pub const MAP_PACK: &str = "map.ofpak";

/// The cache of unpacked maps: `OPENFORCE_MAP_CACHE`, else `%LOCALAPPDATA%\OpenForce\cache\maps`,
/// else the temp folder.
pub fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("OPENFORCE_MAP_CACHE").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    match std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        Some(local) => PathBuf::from(local)
            .join("OpenForce")
            .join("cache")
            .join("maps"),
        None => std::env::temp_dir().join("openforce-map-cache"),
    }
}

/// One folder root and, when it has one, its opened map pack.
struct Root {
    dir: PathBuf,
    pack: Option<Archive>,
}

/// The ordered sources of maps. Cheap to build (a pack's index is read once).
pub struct MapSources {
    roots: Vec<Root>,
    cache: PathBuf,
}

fn slashes(rel: &str) -> String {
    rel.replace('\\', "/")
}

impl MapSources {
    /// The sources of `roots`, in order; a root's loose file wins over its own pack.
    pub fn new(roots: &[PathBuf]) -> MapSources {
        MapSources::with_cache(roots, cache_dir())
    }

    /// As [`MapSources::new`] with an explicit cache folder (tests).
    pub fn with_cache(roots: &[PathBuf], cache: PathBuf) -> MapSources {
        let roots = roots
            .iter()
            .map(|dir| {
                // A root that is itself a pack file (a campaign's `.ofpak`): its entries are
                // named `map/<folder>/<name>.map`. A folder root has its own `map.ofpak`.
                let file = if dir.is_file() {
                    dir.clone()
                } else {
                    dir.join(MAP_PACK)
                };
                let pack = if file.is_file() {
                    match Archive::open(&file) {
                        Ok(pack) => Some(pack),
                        Err(e) => {
                            eprintln!("spellforce: note: {} is not read: {e}", file.display());
                            None
                        }
                    }
                } else {
                    None
                };
                Root {
                    dir: dir.clone(),
                    pack,
                }
            })
            .collect();
        MapSources { roots, cache }
    }

    /// Whether any source holds `rel` (`map/<name>.map`).
    pub fn contains(&self, rel: &str) -> bool {
        let rel = slashes(rel);
        self.roots.iter().any(|r| {
            sf_io::casefs::resolve(&r.dir, &rel).is_some_and(|p| p.is_file())
                || r.pack.as_ref().is_some_and(|p| p.contains(&rel))
        })
    }

    /// The verified bytes of `rel` from the first source that holds it.
    pub fn read(&self, rel: &str) -> Option<Vec<u8>> {
        let rel = slashes(rel);
        for root in &self.roots {
            // The table's spelling is not the tree's (`map/Campaign/...` vs `map/campaign/...`):
            // a loose file is found ignoring case, as Windows does.
            if let Some(bytes) = sf_io::casefs::read(&root.dir, &rel) {
                return Some(bytes);
            }
            if let Some(bytes) = root.pack.as_ref().and_then(|p| p.read(&rel).ok()) {
                return Some(bytes);
            }
        }
        None
    }

    /// A readable file for `rel`: the loose file itself, or the packed entry unpacked into the
    /// cache (once; the cache key is the entry's hash and size, so a changed map is a new file).
    pub fn find(&self, rel: &str) -> Option<PathBuf> {
        let rel = slashes(rel);
        for root in &self.roots {
            if let Some(loose) = sf_io::casefs::resolve(&root.dir, &rel).filter(|p| p.is_file()) {
                return Some(loose);
            }
            if let Some(path) = root.pack.as_ref().and_then(|p| self.unpack(p, &rel, &rel)) {
                return Some(path);
            }
        }
        None
    }

    fn unpack(&self, pack: &Archive, entry_name: &str, asked: &str) -> Option<PathBuf> {
        let entry = pack.entry(entry_name)?;
        let key = format!("{:08x}-{}", entry.crc32, entry.original_size);
        self.unpack_into(pack, entry_name, &key, asked)
    }

    fn unpack_into(
        &self,
        pack: &Archive,
        entry_name: &str,
        key: &str,
        asked: &str,
    ) -> Option<PathBuf> {
        let entry = pack.entry(entry_name)?;
        let target = self.cache.join(key).join(asked);
        if target.is_file()
            && std::fs::metadata(&target).is_ok_and(|m| m.len() == entry.original_size)
        {
            return Some(target);
        }
        let bytes = pack.read_entry(entry).ok()?;
        std::fs::create_dir_all(target.parent()?).ok()?;
        // Written beside the target and renamed, so a second process never reads half a file.
        let temp = target.with_extension(format!("map.{}.tmp", std::process::id()));
        std::fs::write(&temp, &bytes).ok()?;
        if std::fs::rename(&temp, &target).is_err() {
            let _ = std::fs::remove_file(&temp);
            // Another process won the rename: its file is the same bytes.
            return target.is_file().then_some(target);
        }
        Some(target)
    }

    /// A folder that holds the `.map` files of `dir_rel` (`map/lanfreegame`): the first root with
    /// the folder loose, else the first pack holding entries under it - unpacked into the cache
    /// (the names in the pack's own lower case).
    pub fn folder_of(&self, dir_rel: &str) -> Option<PathBuf> {
        let dir_rel = slashes(dir_rel);
        let prefix = format!("{}/", dir_rel.trim_end_matches('/').to_ascii_lowercase());
        for root in &self.roots {
            let loose = root.dir.join(&dir_rel);
            if loose.is_dir() {
                return Some(loose);
            }
            let Some(pack) = root.pack.as_ref() else {
                continue;
            };
            let names: Vec<&str> = pack
                .entries()
                .iter()
                .map(|e| e.name.as_str())
                .filter(|n| n.starts_with(&prefix))
                .collect();
            if names.is_empty() {
                continue;
            }
            // One folder key for the whole pack: the entries' hashes folded together.
            let key = pack
                .entries()
                .iter()
                .fold(0u32, |acc, e| acc.rotate_left(5) ^ e.crc32);
            let key = format!("folder-{key:08x}-{}", pack.original_bytes());
            let mut target: Option<PathBuf> = None;
            for name in names {
                if let Some(path) = self.unpack_into(pack, name, &key, name) {
                    target = path.parent().map(Path::to_path_buf);
                }
            }
            return target;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use sf_pack::{EntryInput, PackWriter};

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-mapsrc-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pack_of(root: &Path, entries: &[(&str, &[u8])]) {
        let mut writer = PackWriter::new();
        for (name, bytes) in entries {
            writer.add(EntryInput::new(*name, bytes.to_vec()));
        }
        std::fs::write(root.join(MAP_PACK), writer.finish().unwrap()).unwrap();
    }

    #[test]
    fn a_packed_map_is_found_by_its_name_with_the_asked_case() {
        let root = scratch("packed");
        pack_of(
            &root,
            &[("map/Campaign/000_Greyfell.map", b"grey".as_slice())],
        );
        let sources = MapSources::with_cache(std::slice::from_ref(&root), root.join("cache"));
        let rel = "map\\Campaign\\000_Greyfell.map";
        assert!(sources.contains(rel));
        assert_eq!(sources.read(rel).unwrap(), b"grey");
        let path = sources.find(rel).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"grey");
        assert!(path.ends_with("map/Campaign/000_Greyfell.map"));
        // Asked again, the cached file stands.
        assert_eq!(sources.find(rel).unwrap(), path);
        assert!(sources.find("map/campaign/missing.map").is_none());
    }

    #[test]
    fn a_loose_file_beats_the_pack_of_the_same_root_and_roots_keep_their_order() {
        let first = scratch("loose-a");
        let second = scratch("loose-b");
        pack_of(&first, &[("map/x.map", b"packed".as_slice())]);
        std::fs::create_dir_all(first.join("map")).unwrap();
        std::fs::write(first.join("map").join("x.map"), b"loose").unwrap();
        pack_of(&second, &[("map/y.map", b"second".as_slice())]);
        let sources = MapSources::with_cache(&[first.clone(), second.clone()], first.join("cache"));
        assert_eq!(sources.read("map/x.map").unwrap(), b"loose");
        assert_eq!(sources.find("map/x.map").unwrap(), first.join("map/x.map"));
        assert_eq!(sources.read("map/y.map").unwrap(), b"second");
    }

    #[test]
    fn a_packed_folder_is_unpacked_to_one_directory() {
        let root = scratch("folder");
        pack_of(
            &root,
            &[
                ("map/lanfreegame/a.map", b"a".as_slice()),
                ("map/lanfreegame/b.map", b"b".as_slice()),
                ("map/campaign/c.map", b"c".as_slice()),
            ],
        );
        let sources = MapSources::with_cache(std::slice::from_ref(&root), root.join("cache"));
        let dir = sources.folder_of("map/lanfreegame").unwrap();
        assert_eq!(std::fs::read(dir.join("a.map")).unwrap(), b"a");
        assert_eq!(std::fs::read(dir.join("b.map")).unwrap(), b"b");
        assert!(!dir.join("c.map").exists());
    }
}
