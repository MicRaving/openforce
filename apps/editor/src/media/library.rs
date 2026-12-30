// SPDX-License-Identifier: GPL-3.0-or-later
//! What the media window lists: every sound the editor's audio source holds and every movie in
//! the install's `videos.ofpak` (or a loose `videos/` folder) and in the mod.
//!
//! # Sounds
//!
//! The list is [`Source::sound_files`]: the install's base pack, the converted `audio.ofpak`, the
//! enabled mods' audio, the loose folders and the unpacked corpus, in the game's mount order, each
//! sound once. The groups are the file name's own (the game's sound scripts name their cues the
//! same way: `atmo_` ambience, `battle_`/`step_`/`idle_`/`work_` units and combat, `spell_`,
//! `ui_`/`mnu_`, `object_`/`destroy_`/`landscape_`/`thunder_`/`world_` the world, a run of three
//! digits is a spoken line, any other `.mp3` is a music track). They are a way to find a sound, not a
//! rule of the engine.
//!
//! # Movies
//!
//! The setup converts each Bink movie into a pair `videos/<stem>.av1` (or an older `.h264`) +
//! `.opus` (or `.aac`) with a `.meta` sidecar that records the frame rate and length the Bink
//! header declared (`sf_io::bik_transcode::VideoMeta`). That is what the game's intro player
//! reads (`apps/openforce/src/intro.rs`); this module finds the same entries. A movie only
//! present as the original `.bik` is listed with the reason it cannot play: decoding Bink needs
//! the setup's conversion.

use std::path::{Path, PathBuf};

use sf_io::bik_transcode::VideoMeta;

use crate::cinematic::audio::Source;

/// A group of sounds in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    /// `atmo_*`: the map's ambience.
    Ambience,
    /// `battle_*`, `step_*`, `idle_*`, `work_*`: what units do.
    Units,
    /// `spell_*`: casts, hits and resolves.
    Spells,
    /// `ui_*`, `mnu_*`: the interface's clicks and jingles.
    Interface,
    /// `object_*`, `destroy_*`, `landscape_*`, `thunder_*`, `world_*`.
    World,
    /// Music tracks: the other `.mp3` files directly under `sound/`.
    Music,
    /// Spoken lines: `sound/speech/` and the numbered lines beside the tracks.
    Speech,
    /// Everything else.
    Other,
}

impl Category {
    /// Every group, in the order the filter lists them.
    pub const ALL: [Category; 8] = [
        Category::Ambience,
        Category::Units,
        Category::Spells,
        Category::Interface,
        Category::World,
        Category::Music,
        Category::Speech,
        Category::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Ambience => "Ambience",
            Category::Units => "Units and combat",
            Category::Spells => "Spells",
            Category::Interface => "Interface",
            Category::World => "World and objects",
            Category::Music => "Music",
            Category::Speech => "Speech",
            Category::Other => "Other",
        }
    }

    /// A stable word for script steps (`media:category=music`).
    pub fn id(self) -> &'static str {
        match self {
            Category::Ambience => "ambience",
            Category::Units => "units",
            Category::Spells => "spells",
            Category::Interface => "interface",
            Category::World => "world",
            Category::Music => "music",
            Category::Speech => "speech",
            Category::Other => "other",
        }
    }

    /// The group a script step names (`all` and unknown words are `None`).
    pub fn from_id(word: &str) -> Option<Category> {
        let word = word.trim().to_ascii_lowercase();
        Category::ALL.into_iter().find(|c| c.id() == word)
    }
}

/// The group of a sound by its virtual name (`sound/step_titan_01.wav`).
pub fn category_of(name: &str) -> Category {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("sound/speech/") {
        return Category::Speech;
    }
    let leaf = lower.rsplit('/').next().unwrap_or(&lower);
    let stem = leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem);
    // The streamed battle tracks (`battle_music1.mp3`, `battle_on.mp3`) are music; the
    // `battle_*.wav` files are the one-shot sounds.
    if leaf.ends_with(".mp3") && stem.starts_with("battle_") {
        return Category::Music;
    }
    for (prefix, category) in [
        ("atmo_", Category::Ambience),
        ("battle_", Category::Units),
        ("step_", Category::Units),
        ("idle_", Category::Units),
        ("work_", Category::Units),
        ("spell_", Category::Spells),
        ("ui_", Category::Interface),
        ("mnu_", Category::Interface),
        ("object_", Category::World),
        ("destroy_", Category::World),
        ("landscape_", Category::World),
        ("thunder_", Category::World),
        ("world_", Category::World),
    ] {
        if stem.starts_with(prefix) {
            return category;
        }
    }
    // A numbered line (`darius105_001`, `mechlan004`): three digits in a row.
    let mut run = 0;
    for c in stem.chars() {
        run = if c.is_ascii_digit() { run + 1 } else { 0 };
        if run >= 3 {
            return Category::Speech;
        }
    }
    if leaf.ends_with(".mp3") || leaf.ends_with(".opus") || leaf.ends_with(".ogg") {
        return Category::Music;
    }
    Category::Other
}

/// One sound in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sound {
    /// The virtual name, lowercase (`sound/step_titan_01.wav`).
    pub name: String,
    pub category: Category,
}

/// Where a movie's entries are read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// An `.ofpak` whose entries are `videos/<stem>.<ext>`.
    Pack(PathBuf),
    /// A folder holding `<stem>.<ext>` (a loose `videos/`).
    Dir(PathBuf),
}

impl Origin {
    /// The bytes of `<stem>.<ext>`.
    pub fn read(&self, stem: &str, extension: &str) -> Option<Vec<u8>> {
        match self {
            Origin::Pack(path) => {
                let archive = sf_pack::Archive::open(path).ok()?;
                let name = format!("videos/{stem}.{extension}");
                match archive.open_stored(&name) {
                    Ok(mut entry) => entry.read_all().ok(),
                    Err(_) => archive.read(&name).ok(),
                }
            }
            Origin::Dir(dir) => std::fs::read(dir.join(format!("{stem}.{extension}"))).ok(),
        }
    }

    /// A short word for the list: the file the movie lives in.
    pub fn label(&self) -> String {
        let path = match self {
            Origin::Pack(path) | Origin::Dir(path) => path,
        };
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        match self {
            Origin::Pack(_) => name,
            Origin::Dir(_) => {
                let parent = path
                    .parent()
                    .and_then(Path::file_name)
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                format!("{parent}/{name}")
            }
        }
    }
}

/// One movie in the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Movie {
    /// The stem (`intro`, `extro2`).
    pub stem: String,
    pub origin: Origin,
    /// `av1` or `h264`; `None` when only the original `.bik` is there.
    pub video: Option<&'static str>,
    /// `opus` or `aac`.
    pub audio: Option<&'static str>,
    /// The frame rate and length the `.meta` sidecar records.
    pub meta: Option<VideoMeta>,
}

impl Movie {
    /// Whether the movie can be decoded here.
    pub fn playable(&self) -> bool {
        self.video.is_some()
    }

    /// The line under the name: the file, the form and the length.
    pub fn detail(&self) -> String {
        let form = match (self.video, self.audio) {
            (Some(video), Some(audio)) => format!("{video} + {audio}"),
            (Some(video), None) => format!("{video}, no sound"),
            (None, _) => "Bink original, not converted: run the setup's video step".to_string(),
        };
        let length = self.meta.map_or_else(String::new, |meta| {
            format!(
                ", {:.0} s at {:.2} fps",
                meta.duration_seconds,
                f64::from(meta.fps_numerator) / f64::from(meta.fps_denominator.max(1))
            )
        });
        format!("{} ({form}{length})", self.origin.label())
    }
}

/// The sounds and movies of one install and mod folder.
pub struct Library {
    /// The mounted sources: shared with the readers that search them (the Assets hub's
    /// "where is this used"), so the archives are indexed once per install.
    pub source: std::sync::Arc<Source>,
    pub sounds: Vec<Sound>,
    pub movies: Vec<Movie>,
}

impl Library {
    /// Mount `install` (and `mod_dir` over it) and list what is there. An empty install lists
    /// nothing, never fails.
    pub fn open(install: &Path, mod_dir: Option<&Path>) -> Library {
        let started = std::time::Instant::now();
        let source = Source::open(install, mod_dir);
        let sounds: Vec<Sound> = source
            .sound_files()
            .into_iter()
            .map(|name| Sound {
                category: category_of(&name),
                name,
            })
            .collect();
        let movies = list_movies(install, mod_dir);
        eprintln!(
            "editor: media: {} sound{}, {} movie{} listed in {:.2} s ({} mount{})",
            sounds.len(),
            crate::ui::widgets::plural_suffix(sounds.len()),
            movies.len(),
            crate::ui::widgets::plural_suffix(movies.len()),
            started.elapsed().as_secs_f64(),
            source.mounts(),
            crate::ui::widgets::plural_suffix(source.mounts())
        );
        Library {
            source: std::sync::Arc::new(source),
            sounds,
            movies,
        }
    }

    /// How many sounds each group holds.
    pub fn counts(&self) -> Vec<(Category, usize)> {
        Category::ALL
            .into_iter()
            .map(|category| {
                (
                    category,
                    self.sounds
                        .iter()
                        .filter(|s| s.category == category)
                        .count(),
                )
            })
            .collect()
    }
}

/// The places a movie may be, in the order the game reads them: the mod's `videos/`, the install's
/// loose `videos/`, the curated folder's `videos.ofpak` and `videos/`.
fn origins(install: &Path, mod_dir: Option<&Path>) -> Vec<Origin> {
    let mut found: Vec<Origin> = Vec::new();
    let push = |origin: Origin, found: &mut Vec<Origin>| {
        if !found.contains(&origin) {
            found.push(origin);
        }
    };
    if let Some(dir) = mod_dir {
        for base in [dir.join("payload").join("videos"), dir.join("videos")] {
            if base.is_dir() {
                push(Origin::Dir(base), &mut found);
            }
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if !install.as_os_str().is_empty() {
        roots.push(install.to_path_buf());
        // The enabled mods' packages and loose roots.
        let mods = sf_mod::ModSet::resolve(&sf_mod::mods_root(install));
        for path in mods.package_paths() {
            if sf_pack::Archive::open(&path)
                .is_ok_and(|a| a.entries().iter().any(|e| e.name.starts_with("videos/")))
            {
                push(Origin::Pack(path), &mut found);
            }
        }
        for root in mods.loose_roots() {
            let dir = root.join("videos");
            if dir.is_dir() {
                push(Origin::Dir(dir), &mut found);
            }
        }
    }
    if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
        if !roots.iter().any(|r| r == gamedata.root()) {
            roots.push(gamedata.root().to_path_buf());
        }
    }
    for root in roots {
        let pack = sf_assets::gamedata::videos_pack_path(&root);
        if pack.is_file() {
            push(Origin::Pack(pack), &mut found);
        }
        let dir = root.join("videos");
        if dir.is_dir() {
            push(Origin::Dir(dir), &mut found);
        }
    }
    found
}

/// Every movie the origins hold, each stem once (the first origin that has it wins).
pub fn list_movies(install: &Path, mod_dir: Option<&Path>) -> Vec<Movie> {
    let mut movies: Vec<Movie> = Vec::new();
    for origin in origins(install, mod_dir) {
        let mut entries: Vec<String> = Vec::new();
        match &origin {
            Origin::Pack(path) => {
                if let Ok(archive) = sf_pack::Archive::open(path) {
                    entries = archive
                        .entries()
                        .iter()
                        .filter_map(|e| e.name.strip_prefix("videos/").map(str::to_string))
                        .collect();
                }
            }
            Origin::Dir(dir) => {
                if let Ok(read) = std::fs::read_dir(dir) {
                    entries = read
                        .flatten()
                        .filter_map(|e| e.file_name().into_string().ok())
                        .collect();
                }
            }
        }
        let has = |stem: &str, extension: &str| {
            entries
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&format!("{stem}.{extension}")))
        };
        let mut stems: Vec<String> = entries
            .iter()
            .filter(|name| !name.contains('/'))
            .filter_map(|name| name.rsplit_once('.'))
            .filter(|(_, extension)| {
                ["av1", "h264", "bik"]
                    .iter()
                    .any(|e| extension.eq_ignore_ascii_case(e))
            })
            .map(|(stem, _)| stem.to_string())
            .collect();
        stems.sort();
        stems.dedup();
        for stem in stems {
            if movies.iter().any(|m| m.stem.eq_ignore_ascii_case(&stem)) {
                continue;
            }
            let video = ["av1", "h264"].into_iter().find(|e| has(&stem, e));
            let audio = ["opus", "aac"].into_iter().find(|e| has(&stem, e));
            let meta = origin
                .read(&stem, "meta")
                .and_then(|bytes| VideoMeta::parse(&bytes));
            movies.push(Movie {
                stem,
                origin: origin.clone(),
                video,
                audio,
                meta,
            });
        }
    }
    movies.sort_by(|a, b| a.stem.cmp(&b.stem));
    movies
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf_pack::{EntryInput, PackWriter};

    #[test]
    fn a_sound_is_grouped_by_its_name() {
        assert_eq!(
            category_of("sound/atmo_grass_loop_day.wav"),
            Category::Ambience
        );
        assert_eq!(category_of("sound/step_titan_01.wav"), Category::Units);
        assert_eq!(
            category_of("sound/battle_npc_wolf_die.wav"),
            Category::Units
        );
        assert_eq!(category_of("sound/spell_cast_fire.wav"), Category::Spells);
        assert_eq!(
            category_of("sound/ui_default_click.wav"),
            Category::Interface
        );
        assert_eq!(
            category_of("sound/object_torch_loop_01.wav"),
            Category::World
        );
        assert_eq!(category_of("sound/speech/anything.mp3"), Category::Speech);
        assert_eq!(category_of("sound/darius105_001.mp3"), Category::Speech);
        assert_eq!(category_of("sound/mechlan004.mp3"), Category::Speech);
        assert_eq!(category_of("sound/sharrowdale.mp3"), Category::Music);
        assert_eq!(category_of("sound/battle_music1.mp3"), Category::Music);
        assert_eq!(category_of("sound/dummy_silence.wav"), Category::Other);
    }

    #[test]
    fn a_group_word_round_trips() {
        for category in Category::ALL {
            assert_eq!(Category::from_id(category.id()), Some(category));
        }
        assert_eq!(Category::from_id("all"), None);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("editav12-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_videos_pack_lists_its_pairs_with_the_length_the_meta_records() {
        let root = scratch("pack");
        let meta = VideoMeta {
            fps_numerator: 25,
            fps_denominator: 1,
            duration_seconds: 12.0,
            audio: true,
        };
        let mut pack = PackWriter::new();
        pack.add(EntryInput::new("videos/intro.av1", b"video".to_vec()));
        pack.add(EntryInput::new("videos/intro.opus", b"audio".to_vec()));
        pack.add(EntryInput::new(
            "videos/intro.meta",
            meta.to_text().into_bytes(),
        ));
        pack.add(EntryInput::new("videos/old.h264", b"video".to_vec()));
        std::fs::write(root.join("videos.ofpak"), pack.finish().unwrap()).unwrap();
        // A loose original that was never converted.
        std::fs::create_dir_all(root.join("videos")).unwrap();
        std::fs::write(root.join("videos/credits.bik"), b"bink").unwrap();

        let movies = list_movies(&root, None);
        let stems: Vec<&str> = movies.iter().map(|m| m.stem.as_str()).collect();
        assert_eq!(stems, ["credits", "intro", "old"]);
        let intro = &movies[1];
        assert!(intro.playable());
        assert_eq!((intro.video, intro.audio), (Some("av1"), Some("opus")));
        assert_eq!(intro.meta.map(|m| m.duration_seconds), Some(12.0));
        assert_eq!(
            intro.origin.read("intro", "av1").as_deref(),
            Some(&b"video"[..])
        );
        assert!(intro.detail().contains("av1 + opus"), "{}", intro.detail());
        let old = &movies[2];
        assert_eq!((old.video, old.audio), (Some("h264"), None));
        let credits = &movies[0];
        assert!(!credits.playable());
        assert!(credits.detail().contains("not converted"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_mods_videos_folder_is_listed_and_an_install_without_videos_lists_none() {
        let root = scratch("mod");
        let mod_dir = root.join("mymod");
        std::fs::create_dir_all(mod_dir.join("videos")).unwrap();
        std::fs::write(mod_dir.join("videos/trailer.av1"), b"v").unwrap();
        std::fs::write(mod_dir.join("videos/trailer.opus"), b"a").unwrap();
        let none = list_movies(&root, None);
        assert!(none.iter().all(|m| m.stem != "trailer"));
        let movies = list_movies(&root, Some(&mod_dir));
        let trailer = movies.iter().find(|m| m.stem == "trailer").unwrap();
        assert!(trailer.playable());
        assert!(matches!(trailer.origin, Origin::Dir(_)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
