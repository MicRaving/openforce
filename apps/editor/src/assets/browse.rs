// SPDX-License-Identifier: GPL-3.0-or-later
//! What the Assets hub lists: the mod's own files and the install's, by kind.
//!
//! The walk is bounded ([`super::MAX_WALK`] files per kind per root) and skips hidden folders, so
//! a mod folder with a build tree in it cannot flood the grid. Pictures, models and the mod's
//! loose sounds and videos are found by their folders and extensions; the install's sounds and
//! movies come from the media module's own list ([`crate::media::library`]), which reads the
//! packed install the way the game does — the browser and the player then agree on every name.

use std::path::{Path, PathBuf};

use crate::import::manifest::ImportRecord;
use crate::media::library::{category_of, Library, Origin};

use super::{Asset, Category, Playable, MAX_WALK};

/// How deep the walk goes below a root (`sound/speech/` is one level).
const DEPTH: usize = 4;

/// The picture extensions the browser lists (the mod's converted `.ktx2` included).
const PICTURES: &[&str] = &["ktx2", "dds", "tga", "png", "jpg", "jpeg"];
/// The model extensions (`mesh/<name>.msb`; the skinning palette is a sidecar, not a mesh).
const MODELS: &[&str] = &["msb"];
/// The loose sound extensions (the packed install's list comes from `crate::media`).
const SOUNDS: &[&str] = &["wav", "mp3", "ogg", "opus", "aac", "flac"];
/// The loose movie extensions.
const VIDEOS: &[&str] = &["av1", "h264", "bik", "webm", "mp4"];

/// Everything the hub lists for one install and mod folder.
pub fn scan(
    install: Option<&Path>,
    mod_dir: Option<&Path>,
    library: Option<&Library>,
) -> Vec<Asset> {
    let mut assets: Vec<Asset> = Vec::new();
    if let Some(dir) = mod_dir {
        walk_into(
            &mut assets,
            dir,
            "texture",
            PICTURES,
            Category::Pictures,
            true,
        );
        walk_into(&mut assets, dir, "mesh", MODELS, Category::Models, true);
        walk_into(&mut assets, dir, "skinning", MODELS, Category::Models, true);
        walk_into(&mut assets, dir, "videos", VIDEOS, Category::Videos, true);
        if library.is_none() {
            walk_into(&mut assets, dir, "sound", SOUNDS, Category::Sounds, true);
        }
    }
    if let Some(dir) = install {
        walk_into(
            &mut assets,
            dir,
            "texture",
            PICTURES,
            Category::Pictures,
            false,
        );
        walk_into(&mut assets, dir, "mesh", MODELS, Category::Models, false);
        if library.is_none() {
            walk_into(&mut assets, dir, "sound", SOUNDS, Category::Sounds, false);
            walk_into(&mut assets, dir, "videos", VIDEOS, Category::Videos, false);
        }
    }
    if let Some(library) = library {
        // A packed sound has no loose file to measure: the audio source knows its length.
        let sizes = library
            .source
            .sound_sizes(library.sounds.iter().map(|sound| sound.name.as_str()));
        for (sound, packed) in library.sounds.iter().zip(sizes) {
            let own = mod_file(mod_dir, &sound.name);
            let from_mod = own.is_some();
            // The mod's file may still wait for Save, where only the editor's view sees it.
            let bytes = own.as_deref().map_or(packed, file_size);
            let file = own.unwrap_or_else(|| install_join(install, &sound.name));
            assets.push(Asset {
                name: sound.name.clone(),
                file,
                category: Category::Sounds,
                from_mod,
                detail: format!("{} · {}", sound.category.label(), size_text(bytes)),
                bytes,
                playable: Some(Playable::Sound(sound.name.clone())),
                licence: String::new(),
                author: String::new(),
                date: String::new(),
            });
        }
        for movie in &library.movies {
            let origin = match &movie.origin {
                Origin::Pack(path) | Origin::Dir(path) => path.clone(),
            };
            let from_mod = mod_dir.is_some_and(|dir| origin.starts_with(dir));
            assets.push(Asset {
                name: format!("videos/{}", movie.stem),
                file: origin.clone(),
                category: Category::Videos,
                from_mod,
                detail: movie.detail(),
                bytes: file_size(&origin),
                playable: movie
                    .playable()
                    .then(|| Playable::Movie(movie.stem.clone())),
                licence: String::new(),
                author: String::new(),
                date: String::new(),
            });
        }
    }
    assets
}

/// Put each import record's licence and author on the asset it names.
pub fn apply_records(assets: &mut [Asset], records: &[ImportRecord]) {
    for asset in assets.iter_mut() {
        let Some(record) = records.iter().find(|record| record.target == asset.name) else {
            continue;
        };
        asset.licence = record.licence.clone();
        asset.author = record.author.clone();
        asset.date = record.date.clone();
        asset.from_mod = true;
    }
}

/// The file a sound lists as, when the mod holds one of that name.
fn mod_file(mod_dir: Option<&Path>, name: &str) -> Option<PathBuf> {
    let path = mod_dir?.join(name);
    crate::staged::is_file(&path).then_some(path)
}

/// The install's copy of a virtual path (a packed install has no loose file: the archive's own
/// path stands in and only the media player can read it).
fn install_join(install: Option<&Path>, name: &str) -> PathBuf {
    install.map_or_else(PathBuf::new, |dir| dir.join(name))
}

/// Walk `root/relative` and add every file whose extension is one of `extensions`. The walk is the
/// editor's own view ([`crate::staged`]), so a file an import staged for the one Save is listed
/// before Save writes it (B6).
fn walk_into(
    assets: &mut Vec<Asset>,
    root: &Path,
    relative: &str,
    extensions: &[&str],
    category: Category,
    from_mod: bool,
) {
    let base = root.join(relative);
    if !crate::staged::is_dir(&base) {
        return;
    }
    let mut found = 0usize;
    let mut stack = vec![(base.clone(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if found >= MAX_WALK || depth > DEPTH {
            continue;
        }
        let mut paths: Vec<PathBuf> = crate::staged::read_dir(&dir);
        paths.sort();
        for path in paths {
            if found >= MAX_WALK {
                break;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if crate::staged::is_dir(&path) {
                stack.push((path, depth + 1));
                continue;
            }
            if !crate::staged::is_file(&path) {
                continue;
            }
            let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
                continue;
            };
            if !extensions
                .iter()
                .any(|wanted| extension.eq_ignore_ascii_case(wanted))
            {
                continue;
            }
            let Ok(inside) = path.strip_prefix(root) else {
                continue;
            };
            let name = inside
                .components()
                .filter_map(|part| part.as_os_str().to_str())
                .collect::<Vec<_>>()
                .join("/");
            if name.is_empty() {
                continue;
            }
            let bytes = file_size(&path);
            let detail = match category {
                Category::Sounds => {
                    format!("{} · {}", category_of(&name).label(), size_text(bytes))
                }
                _ => format!("{} · {}", extension.to_ascii_uppercase(), size_text(bytes)),
            };
            assets.push(Asset {
                name,
                file: path,
                category,
                from_mod,
                detail,
                bytes,
                playable: None,
                licence: String::new(),
                author: String::new(),
                date: String::new(),
            });
            found += 1;
        }
    }
}

/// A file's size, or 0 when it cannot be read. A file waiting for Save is sized as it will be.
fn file_size(path: &Path) -> u64 {
    crate::staged::len(path).unwrap_or(0)
}

/// `12.4 KB`, `3.1 MB`, `812 B`.
pub fn size_text(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("of_assets_browse_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_walk_lists_each_kind_and_skips_hidden_folders() {
        let root = scratch("kinds");
        std::fs::create_dir_all(root.join("texture/atlas")).unwrap();
        std::fs::create_dir_all(root.join(".autosave")).unwrap();
        std::fs::create_dir_all(root.join("mesh")).unwrap();
        std::fs::write(root.join("texture/tile.dds"), b"dds").unwrap();
        std::fs::write(root.join("texture/atlas/ui.dds"), b"dds").unwrap();
        std::fs::write(root.join("texture/notes.txt"), b"no").unwrap();
        std::fs::write(root.join(".autosave/old.dds"), b"no").unwrap();
        std::fs::write(root.join("mesh/gate.msb"), b"mesh").unwrap();
        let mut assets = Vec::new();
        walk_into(
            &mut assets,
            &root,
            "texture",
            PICTURES,
            Category::Pictures,
            true,
        );
        walk_into(&mut assets, &root, "mesh", MODELS, Category::Models, true);
        let mut names: Vec<&str> = assets.iter().map(|asset| asset.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["mesh/gate.msb", "texture/atlas/ui.dds", "texture/tile.dds"]
        );
        assert!(assets.iter().all(|asset| asset.from_mod));
        assert!(assets
            .iter()
            .any(|asset| asset.detail.starts_with("DDS · ")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A sound only an archive holds is listed with the archive entry's length, a loose one with
    /// its file's: not 0 B for want of a file on disk.
    #[test]
    fn a_sounds_size_is_the_length_of_the_file_the_game_plays() {
        let root = scratch("sound_size");
        let mut pack = sf_pack::PackWriter::new();
        pack.add(sf_pack::EntryInput::new(
            "audio/sound/of_test_packed.wav",
            vec![7u8; 3000],
        ));
        std::fs::write(root.join("audio.ofpak"), pack.finish().unwrap()).unwrap();
        std::fs::create_dir_all(root.join("sound")).unwrap();
        std::fs::write(root.join("sound/of_test_loose.wav"), vec![1u8; 1234]).unwrap();
        let library = Library::open(&root, None);
        let assets = scan(Some(&root), None, Some(&library));
        let of = |name: &str| {
            assets
                .iter()
                .find(|asset| asset.name == name)
                .unwrap_or_else(|| panic!("{name} is listed"))
        };
        let packed = of("sound/of_test_packed.wav");
        assert_eq!(packed.bytes, 3000);
        assert!(packed.detail.ends_with("2.9 KB"), "{}", packed.detail);
        assert_eq!(of("sound/of_test_loose.wav").bytes, 1234);
        drop(library);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_record_marks_its_asset_and_sizes_read_in_words() {
        let asset = Asset {
            name: "texture/tile.ktx2".to_string(),
            file: PathBuf::new(),
            category: Category::Pictures,
            from_mod: false,
            detail: String::new(),
            bytes: 0,
            playable: None,
            licence: String::new(),
            author: String::new(),
            date: String::new(),
        };
        let records = vec![ImportRecord {
            source_name: "tile.png".to_string(),
            source_hash: "0".to_string(),
            target: "texture/tile.ktx2".to_string(),
            kind: "texture".to_string(),
            licence: "CC0".to_string(),
            author: "tester".to_string(),
            attribution: String::new(),
            date: "2026-11-09".to_string(),
            sidecar: None,
            textures: Vec::new(),
        }];
        let mut assets = vec![asset];
        apply_records(&mut assets, &records);
        assert_eq!(assets[0].licence, "CC0");
        assert!(assets[0].from_mod, "a record is the mod's own file");
        assert_eq!(size_text(812), "812 B");
        assert_eq!(size_text(2048), "2.0 KB");
        assert_eq!(size_text(3 * 1024 * 1024), "3.0 MB");
    }
}
