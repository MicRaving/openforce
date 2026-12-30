// SPDX-License-Identifier: GPL-3.0-or-later
//! Legacy (unconverted) mods: a folder under `mods/` in the original game's own layout, with no
//! `sfmod.json` (MOD-02-50 .. MOD-02-56, `docs/spec/MOD-02-CUSTOM-CAMPAIGNS.md` section 7).
//!
//! # What the original does, and what OpenForce does instead
//!
//! The original installs a mod by unpacking it **over the game folder**: its `data\GameData.cff`,
//! `map\...`, `script\...`, `texture\...` replace the game's in place and the next start plays
//! them. OpenForce never writes over the install, so a download is normally imported and
//! converted into `<mods>\<id>.ofpak` by the setup. A player may still simply unpack one into
//! `mods\<name>\` and expect it to show up (the owner's request, 2026-12-21). Such a folder has
//! no manifest; this module recognises it by its layout and describes it as a mod:
//!
//! * the wrapper folders an archive ships with are stripped (`SpellForce Resurrection 3.0\`),
//! * the tree is classified by what it holds ([`classify`]): an overhaul (`data\GameData.cff`, or
//!   replaced campaign maps), a campaign (`campaign.json`, `sfsf\campaigns\*.json`), a map pack
//!   (only maps) or an overlay (textures, meshes, scripts, sounds, ...),
//! * the id and the version come from the folder's title ([`canonical_id`], [`version_in`]), so
//!   one mod under two version names ("SpellForce Resurrection 3.0" and "... (4.0) 87 4 ...") is
//!   one identity, and a converted package of the same title shares it.
//!
//! Nothing is written into the player's folder and no file's bytes are read to classify: the
//! walk looks at names only and is bounded in depth, entries and time ([`MAX_ENTRIES`],
//! [`MAX_WALK_DEPTH`], [`WALK_BUDGET_MS`]).

use crate::manifest::{ModKind, ModManifest, ModVersion, MANIFEST_NAME, MAX_ID_LEN};
use std::path::{Path, PathBuf};

/// The most file names one legacy folder's walk collects.
pub const MAX_ENTRIES: usize = 100_000;
/// The deepest folder level the walk enters.
pub const MAX_WALK_DEPTH: usize = 6;
/// The wrapper levels stripped above the game tree.
pub const MAX_WRAPPERS: usize = 2;
/// The wall-clock budget of one folder's walk, in milliseconds (a hostile or huge folder).
pub const WALK_BUDGET_MS: u128 = 15_000;
/// The most legacy mods the mods folder lists.
pub const MAX_LEGACY_MODS: usize = 32;

/// The folders a game tree has at its top level: a level holding one is the game tree itself,
/// not a wrapper around it (the setup's list, MOD-02-32's layout).
pub const GAME_FOLDERS: [&str; 22] = [
    "ai",
    "animation",
    "assets",
    "cursor",
    "data",
    "figure_template",
    "font",
    "fonts",
    "interface",
    "light",
    "map",
    "mesh",
    "mod",
    "music",
    "object",
    "pak",
    "script",
    "sfsf",
    "shader",
    "skinning",
    "sound",
    "texture",
];

/// The folders that hold documentation, not game files: they do not stop the wrapper strip.
const METADATA_FOLDERS: [&str; 6] = ["manual", "manuals", "docs", "doc", "readme", "changelog"];

/// The file extensions that are documentation: they do not stop the wrapper strip.
const METADATA_EXTENSIONS: [&str; 17] = [
    "bmp", "cfg", "doc", "docx", "gif", "htm", "html", "ini", "jpeg", "jpg", "lnk", "md", "nfo",
    "pdf", "png", "rtf", "txt",
];

/// The archive extensions a download's file name carries; they are not part of the title.
const ARCHIVE_EXTENSIONS: [&str; 8] = [
    ".7z", ".zip", ".rar", ".tar", ".gz", ".pak", ".ofpak", ".exe",
];

/// One legacy mod found in a folder of the mods folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyMod {
    /// The folder as found (`mods\<name>`).
    pub folder: PathBuf,
    /// The game tree after the wrapper folders are stripped: the folder that mirrors the game
    /// folder (`data\`, `map\`, `script\`, ...). Its relative paths are the mod's logical paths.
    pub root: PathBuf,
    /// The display title: the wrapper folder's title with its version stripped, else the folder
    /// name's.
    pub title: String,
    /// The identity ([`canonical_id`] of the title): one mod under every version name.
    pub id: String,
    /// The version the title names, else `0`.
    pub version: ModVersion,
    /// What the folder is: `overhaul`, `campaign`, `pack` (a map pack) or `overlay`.
    pub kind: ModKind,
}

impl LegacyMod {
    /// The manifest the mod would have: synthesised in memory, never written into the player's
    /// folder. `legacy` is set, `kind` is the classified one, the author and description are
    /// empty (nothing declares them).
    pub fn manifest(&self) -> ModManifest {
        ModManifest {
            kind: self.kind,
            id: self.id.clone(),
            name: self.title.clone(),
            version: self.version,
            depends: Vec::new(),
            load_after: Vec::new(),
            author: String::new(),
            description: String::new(),
            licence: String::new(),
            options: Vec::new(),
            claims: Default::default(),
            addons: Vec::new(),
            scripts: Vec::new(),
            overlays: Vec::new(),
            legacy: true,
        }
    }
}

/// What a scan of a legacy folder (or of the mods folder) found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LegacyScan {
    /// The mods, sorted by folder path.
    pub mods: Vec<LegacyMod>,
    /// What could not be classified, for the log (one line per folder).
    pub notes: Vec<String>,
}

/// Every legacy mod directly under `mods_dir`: each sub-folder without `sfmod.json` that is a
/// mod of the original's layout. A missing folder finds nothing. Dot-folders are skipped (the
/// mod repository's own `.repo/` is housekeeping, never a mod).
pub fn scan(mods_dir: &Path) -> LegacyScan {
    let mut scan = LegacyScan::default();
    let Ok(entries) = std::fs::read_dir(mods_dir) else {
        return scan;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let is_dot = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if is_dot || !path.is_dir() {
            continue;
        }
        let found = detect(&path);
        scan.notes.extend(found.notes);
        for legacy in found.mods {
            if scan.mods.len() >= MAX_LEGACY_MODS {
                scan.notes.push(format!(
                    "{mods_dir}: more than {MAX_LEGACY_MODS} legacy mods; the rest are not listed",
                    mods_dir = mods_dir.display()
                ));
                return scan;
            }
            scan.mods.push(legacy);
        }
    }
    scan
}

/// The legacy mods one folder holds: normally one (the folder itself), or several when it is a
/// container of version folders (`mods\resurrection\` holding 3.0 and 4.0) - each is its own
/// mod and the identity rules pick one of them. A folder with `sfmod.json` holds none: it is a
/// regular mod.
pub fn detect(folder: &Path) -> LegacyScan {
    let mut scan = LegacyScan::default();
    if !folder.is_dir() || folder.join(MANIFEST_NAME).is_file() {
        return scan;
    }
    let (root, wrapper) = strip_wrappers(folder);
    let fallback = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let named = wrapper.as_deref().unwrap_or(&fallback);
    // A level with no game folder of its own is not a game tree: it may be a container of
    // several mods (a version folder beside another), each of which is one legacy mod.
    let mut subs: Vec<PathBuf> = std::fs::read_dir(&root)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    !e.file_name().to_string_lossy().starts_with('.')
                        && std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir())
                })
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    subs.sort();
    let holds_game_folder = subs.iter().any(|sub| {
        sub.file_name()
            .map(|n| is_game_folder(&n.to_string_lossy().to_ascii_lowercase()))
            .unwrap_or(false)
    });
    if !holds_game_folder {
        let mut found: Vec<LegacyMod> = Vec::new();
        for sub in subs.iter().take(MAX_WRAPPERS * 4) {
            // A subfolder with its own manifest is a real mod, not this folder's legacy
            // content: its declared id is the truth, and synthesising one from the folder
            // name would shadow it with a second id that cannot load.
            if sub.join(MANIFEST_NAME).is_file() {
                continue;
            }
            let (sub_root, sub_wrapper) = strip_wrappers(sub);
            let sub_tree = walk(&sub_root);
            if sub_tree.truncated {
                continue;
            }
            let Some(kind) = classify(&sub_tree.files) else {
                continue;
            };
            let sub_name = sub_wrapper
                .or_else(|| sub.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            found.push(legacy_mod(folder, sub_root, &sub_name, kind));
        }
        if !found.is_empty() {
            if found.len() > 1 {
                scan.notes.push(format!(
                    "{}: {} mods inside one folder; one source per id loads",
                    folder.display(),
                    found.len()
                ));
            }
            scan.mods = found;
            return scan;
        }
    }
    let tree = walk(&root);
    if tree.truncated {
        scan.notes.push(format!(
            "{}: too large to examine (the walk is bounded to {MAX_ENTRIES} entries, \
             {MAX_WALK_DEPTH} levels, {WALK_BUDGET_MS} ms); ignored",
            folder.display()
        ));
        return scan;
    }
    // A real manifest anywhere in the tree means a real mod sits here: its declared id is the
    // truth, and a legacy title synthesised from a folder name would only shadow it.
    if tree
        .files
        .iter()
        .any(|f| f == MANIFEST_NAME || f.ends_with(&format!("/{MANIFEST_NAME}")))
    {
        return scan;
    }
    if let Some(kind) = classify(&tree.files) {
        scan.mods.push(legacy_mod(folder, root, named, kind));
    }
    scan
}

/// One legacy mod from its stripped root and the title it was found under.
fn legacy_mod(folder: &Path, root: PathBuf, named: &str, kind: ModKind) -> LegacyMod {
    let title = title_of(named);
    let id = canonical_id(&title);
    let version = version_in(named).unwrap_or_default();
    LegacyMod {
        folder: folder.to_path_buf(),
        root,
        title,
        id,
        version,
        kind,
    }
}

/// The tree after the wrapper folders: `root` and the last wrapper's name, when one was
/// stripped. A level is a wrapper when it holds exactly one candidate folder (not a game folder,
/// not a documentation folder), at most [`MAX_WRAPPERS`] levels, and no game file of its own
/// (documentation files such as the changelog pdf are allowed).
fn strip_wrappers(folder: &Path) -> (PathBuf, Option<String>) {
    let mut root = folder.to_path_buf();
    let mut wrapper: Option<String> = None;
    for _ in 0..MAX_WRAPPERS {
        let Ok(entries) = std::fs::read_dir(&root) else {
            break;
        };
        let mut candidates: Vec<(String, PathBuf)> = Vec::new();
        let mut game_file = false;
        for entry in entries.flatten() {
            let raw_name = entry.file_name().to_string_lossy().into_owned();
            let name = raw_name.to_ascii_lowercase();
            if name.starts_with('.') {
                continue;
            }
            // A junction is a folder here (the owner may mount a huge mod through one): the
            // metadata call follows it, and the walk's depth bound is what stops a loop.
            let Ok(meta) = std::fs::metadata(entry.path()) else {
                continue;
            };
            if meta.is_dir() {
                if is_game_folder(&name) {
                    game_file = true;
                    break;
                }
                if METADATA_FOLDERS.contains(&name.as_str()) {
                    continue;
                }
                candidates.push((raw_name, entry.path()));
            } else if !is_metadata_file(&name) {
                game_file = true;
                break;
            }
        }
        if game_file || candidates.len() != 1 {
            break;
        }
        let Some((name, path)) = candidates.pop() else {
            break;
        };
        root = path;
        wrapper = Some(name);
    }
    (root, wrapper)
}

fn is_game_folder(name: &str) -> bool {
    GAME_FOLDERS.contains(&name)
}

fn is_metadata_file(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| METADATA_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// One folder's file names, relative to it, lower case, `/` separators.
struct Walked {
    files: Vec<String>,
    truncated: bool,
}

/// Walk `root` collecting file names only (no bytes), bounded in depth, entries and time. A
/// junction is read as the folder it points at; the depth bound stops a loop.
fn walk(root: &Path) -> Walked {
    let start = std::time::Instant::now();
    let mut files: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if files.len() >= MAX_ENTRIES || start.elapsed().as_millis() > WALK_BUDGET_MS {
            truncated = true;
            break;
        }
        // A deep folder is pruned, not a truncation: the game tree is shallow where it matters
        // (the classification reads the top level), and a real overhaul has deep texture paths.
        if depth > MAX_WALK_DEPTH {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if files.len() >= MAX_ENTRIES {
                truncated = true;
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let rel = match dir.strip_prefix(root) {
                Ok(prefix) if prefix.as_os_str().is_empty() => name.clone(),
                Ok(prefix) => format!("{}/{}", prefix.to_string_lossy().replace('\\', "/"), name),
                Err(_) => name.clone(),
            };
            // A junction is a folder here (the owner may mount a huge mod through one): a
            // reparse point is asked of `metadata` (which follows it), everything else of the
            // cheap directory entry - the walk's depth bound stops a loop.
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let is_dir = if file_type.is_dir() {
                true
            } else if file_type.is_symlink() {
                std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir())
            } else {
                false
            };
            if is_dir {
                stack.push((entry.path(), depth + 1));
            } else if file_type.is_file() {
                files.push(rel.to_ascii_lowercase());
            }
        }
    }
    files.sort();
    files.dedup();
    Walked { files, truncated }
}

/// What a legacy tree is, from its file names, in this order: an overhaul (a replacement
/// database, or maps under the original campaign folders), a campaign (its manifest), a map
/// pack (maps and nothing else), or an overlay (any other game file). `None`: nothing of a game.
pub fn classify(files: &[String]) -> Option<ModKind> {
    let has = |path: &str| files.iter().any(|f| f == path);
    let under = |prefix: &str| files.iter().any(|f| f.starts_with(prefix));
    // A database, or a map where the original campaign keeps its own: the mod replaces the game.
    if has("data/gamedata.cff")
        || (["map/campaign/", "map/campaign2/", "map/campaign3/"]
            .iter()
            .any(|p| {
                under(p)
                    && files
                        .iter()
                        .any(|f| f.starts_with(p) && f.ends_with(".map"))
            }))
    {
        return Some(ModKind::Overhaul);
    }
    if has("campaign.json")
        || (under("sfsf/campaigns/")
            && files
                .iter()
                .any(|f| f.starts_with("sfsf/campaigns/") && f.ends_with(".json")))
    {
        return Some(ModKind::Campaign);
    }
    let maps = files
        .iter()
        .any(|f| f.starts_with("map/") && f.ends_with(".map"));
    let other_game = files
        .iter()
        .any(|f| is_game_content(f) && !f.starts_with("map/"));
    if maps && !other_game {
        return Some(ModKind::Pack);
    }
    if maps || other_game {
        return Some(ModKind::Overlay);
    }
    None
}

/// Whether a logical path is game content (a folder of the game tree, or a game file kind).
fn is_game_content(path: &str) -> bool {
    const CONTENT: [&str; 20] = [
        "texture/",
        "textures/",
        "mesh/",
        "script/",
        "sound/",
        "speech/",
        "animation/",
        "cursor/",
        "skinning/",
        "data/",
        "object/",
        "figure_template/",
        "ui/",
        "pak/",
        "font/",
        "fonts/",
        "videos/",
        "video/",
        "ai/",
        "mod/",
    ];
    CONTENT.iter().any(|p| path.starts_with(p))
        || path.ends_with(".pak")
        || path.ends_with(".lua")
        || path.ends_with(".cff")
}

/// The identity of a mod from its title or folder name (MOD-02-51): lower case, the version
/// tokens and the download suffixes removed, punctuation a `-`. One mod under two version names
/// (or a converted package and its legacy folder) has the same id:
///
/// * `SpellForce Resurrection 3.0` -> `spellforce-resurrection`,
/// * `SpellForce Resurrection (4.0) 87 4 2026-08-30T15-17Z VnzRGa9NA` -> `spellforce-resurrection`.
///
/// The result is always a plain id ([`crate::is_plain_id`]): `mod` for a name with nothing left,
/// at most [`MAX_ID_LEN`] characters.
pub fn canonical_id(name: &str) -> String {
    let mut id = String::new();
    for word in kept_words(name) {
        for c in word.chars() {
            let c = if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                // A dot or a dash inside a word is a separator in the id.
                '-'
            };
            if c == '-' && (id.is_empty() || id.ends_with('-')) {
                continue;
            }
            id.push(c);
        }
        if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    while id.ends_with('-') {
        id.pop();
    }
    let id: String = id.chars().take(MAX_ID_LEN).collect();
    let id = id.trim_end_matches('-').to_string();
    if id.is_empty() {
        "mod".to_string()
    } else {
        id
    }
}

/// The title with its version suffix removed (`SpellForce Resurrection`), the case as written.
pub fn strip_version(name: &str) -> String {
    kept_words(name).join(" ")
}

/// [`strip_version`], falling back to the whole name when nothing would be left.
fn title_of(name: &str) -> String {
    let stripped = strip_version(name);
    if stripped.trim().is_empty() {
        name.trim().to_string()
    } else {
        stripped
    }
}

/// The version a title names (`SpellForce Resurrection (4.0) ...` -> `4.0`), the first version
/// word of it; `None` when it names none.
pub fn version_in(name: &str) -> Option<ModVersion> {
    words(name).iter().find_map(|word| {
        if !is_version_word(word) {
            return None;
        }
        let bare = word.strip_prefix('v').unwrap_or(word);
        ModVersion::parse(bare)
    })
}

/// The words of a name that stay when the version suffix is removed: everything before the
/// first version word when the rest is only download noise, else every word that is not a
/// version.
fn kept_words(name: &str) -> Vec<String> {
    let raw = raw_words(name);
    let lowered: Vec<String> = raw.iter().map(|w| w.to_ascii_lowercase()).collect();
    let Some(first) = lowered.iter().position(|w| is_version_word(w)) else {
        return raw;
    };
    let tail = lowered.get(first + 1..).unwrap_or(&[]);
    if tail.iter().all(|w| is_noise(w)) {
        return raw.get(..first).map(<[String]>::to_vec).unwrap_or_default();
    }
    raw.iter()
        .zip(lowered.iter())
        .filter(|(_, lower)| !is_version_word(lower))
        .map(|(word, _)| word.clone())
        .collect()
}

/// The words of a name, case kept: the archive extension dropped, runs of letters, digits, `.`
/// and `-` (so `3.0` and `2026-08-30T15-17Z` are one word each). Non-ASCII letters are folded to
/// their Latin-1 ASCII kin where they have one (`ä` -> `a`) and are separators otherwise.
fn raw_words(name: &str) -> Vec<String> {
    let mut text = name.trim().to_string();
    let lower = text.to_ascii_lowercase();
    for ext in ARCHIVE_EXTENSIONS {
        if lower.ends_with(ext) {
            text.truncate(text.len().saturating_sub(ext.len()));
            break;
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        let c = fold(c);
        match c {
            Some(c) if c.is_ascii_alphanumeric() || c == '.' || c == '-' => current.push(c),
            _ => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out.into_iter()
        .map(|w| w.trim_matches(['.', '-']).to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// [`raw_words`] lower-cased.
fn words(name: &str) -> Vec<String> {
    raw_words(name)
        .into_iter()
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

/// The ASCII kin of a Latin-1 letter (`None` for anything that is not a letter a plain id can
/// keep): `canonical_id` never carries an accent into a file name.
fn fold(c: char) -> Option<char> {
    if c.is_ascii() {
        return Some(c);
    }
    let lowered = c.to_lowercase().next().unwrap_or(c);
    let out = match lowered {
        'ä' | 'à' | 'á' | 'â' | 'ã' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ö' | 'ò' | 'ó' | 'ô' | 'õ' | 'ø' => 'o',
        'ß' => 's',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        'ż' | 'ź' => 'z',
        'ł' => 'l',
        'ś' => 's',
        'ć' => 'c',
        'ń' => 'n',
        'ą' => 'a',
        'ę' => 'e',
        other => {
            if other.is_ascii() {
                other
            } else {
                return None;
            }
        }
    };
    Some(out)
}

/// A version word: `v` and then one or more dotted numbers (`3`, `3.0`, `v4.0`, `1.2.3`).
fn is_version_word(word: &str) -> bool {
    let bare = word.strip_prefix('v').unwrap_or(word);
    bare.split('.').all(|part| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) && part.len() <= 10
    }) && bare.chars().any(|c| c.is_ascii_digit())
}

/// Download noise after a version: another number, a timestamp, a random hash, a short
/// extension remnant.
fn is_noise(word: &str) -> bool {
    if is_version_word(word) {
        return true;
    }
    let digits = word.chars().filter(char::is_ascii_digit).count();
    let letters = word.chars().filter(char::is_ascii_alphabetic).count();
    if word.contains('-') && digits >= 4 {
        // A date, or its time part (2026-08-30, 15-17z)
        return true;
    }
    if digits > 0 && (word.contains('t') || word.ends_with('z')) && word.len() <= 10 {
        // A clock fragment (30t15, 17z)
        return true;
    }
    if word.len() >= 6 && digits > 0 && letters > 0 {
        // A random hash (VnzRGa9NA, a1b2c3d4)
        return true;
    }
    if word.len() <= 3 && digits > 0 && letters > 0 {
        // An archive extension remnant (7z)
        return true;
    }
    false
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

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-legacy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// MOD-02-51: the real download names and their converted form are one id; the table adds
    /// invented names for each rule (version token, Nexus suffix, punctuation, extension).
    #[test]
    fn the_identity_table_real_names_and_invented_ones() {
        let table: [(&str, &str); 13] = [
            // The real names: the 3.0 folder, the 4.0 Nexus archive and the converted package.
            ("SpellForce Resurrection 3.0", "spellforce-resurrection"),
            (
                "SpellForce Resurrection (4.0) 87 4 2026-08-30T15-17Z VnzRGa9NA",
                "spellforce-resurrection",
            ),
            ("SpellForce Resurrection", "spellforce-resurrection"),
            // Invented ones.
            ("Greyfell Extended", "greyfell-extended"),
            ("Greyfell Extended v1.2", "greyfell-extended"),
            (
                "Greyfell Extended (1.2.3) 42 7 2025-01-02T03-04Z AbCdEf123",
                "greyfell-extended",
            ),
            ("Campaign Mod 2 Enhanced", "campaign-mod-enhanced"),
            ("The Balance Overhaul - 2.0", "the-balance-overhaul"),
            ("Texture Pack.zip", "texture-pack"),
            ("My_Mod_v3", "my-mod"),
            ("SpellForce 2 Anniversary", "spellforce-anniversary"),
            ("Some Mod (Final)", "some-mod-final"),
            ("Ärger Mod 1.0", "arger-mod"),
        ];
        for (name, want) in table {
            assert_eq!(canonical_id(name), want, "{name}");
            // The id is always a plain id (the manifest's rule).
            assert!(crate::is_plain_id(&canonical_id(name)), "{name}");
        }
        assert_eq!(canonical_id(""), "mod");
        assert_eq!(canonical_id("((("), "mod");
        let long = canonical_id(&"a very long name ".repeat(20));
        assert!(long.len() <= MAX_ID_LEN, "{}: {long}", long.len());
        assert!(crate::is_plain_id(&long));
    }

    #[test]
    fn a_version_is_read_from_the_title() {
        assert_eq!(
            version_in("SpellForce Resurrection 3.0"),
            ModVersion::parse("3.0")
        );
        assert_eq!(
            version_in("SpellForce Resurrection (4.0) 87 4 2026-08-30T15-17Z VnzRGa9NA"),
            ModVersion::parse("4.0"),
            "the title's version, not the Nexus file index"
        );
        assert_eq!(version_in("No Version Here"), None);
        assert_eq!(
            strip_version("SpellForce Resurrection 3.0"),
            "SpellForce Resurrection"
        );
        assert_eq!(
            strip_version("SpellForce Resurrection (4.0) 87 4 2026-08-30T15-17Z VnzRGa9NA"),
            "SpellForce Resurrection"
        );
        assert_eq!(
            strip_version("Campaign Mod 2 Enhanced"),
            "Campaign Mod Enhanced"
        );
    }

    /// MOD-02-50: a wrapper folder is stripped and the tree is classified by its layout.
    #[test]
    fn a_wrapped_overhaul_is_found_and_classified() {
        let root = temp("overhaul");
        write(
            &root,
            "mods/resurrection/SpellForce Resurrection 3.0/data/GameData.cff",
            "cff",
        );
        write(
            &root,
            "mods/resurrection/SpellForce Resurrection 3.0/map/campaign/001.map",
            "m",
        );
        write(
            &root,
            "mods/resurrection/SpellForce Resurrection 3.0/texture/a.dds",
            "t",
        );
        write(&root, "mods/resurrection/Changelog (3.0).pdf", "pdf");
        let scan = scan(&root.join("mods"));
        assert_eq!(scan.mods.len(), 1, "{:?}", scan.notes);
        let m = &scan.mods[0];
        assert_eq!(m.id, "spellforce-resurrection");
        assert_eq!(m.title, "SpellForce Resurrection");
        assert_eq!(m.version, ModVersion::parse("3.0").unwrap());
        assert_eq!(m.kind, ModKind::Overhaul);
        assert_eq!(
            m.root,
            root.join("mods/resurrection/SpellForce Resurrection 3.0")
        );
        assert!(m.manifest().legacy);
        assert_eq!(m.manifest().kind, ModKind::Overhaul);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A folder of only new maps is a map pack; textures and scripts are an overlay; a folder
    /// with nothing of the game is not a mod.
    #[test]
    fn the_classification_follows_the_layout() {
        let root = temp("kinds");
        write(&root, "mods/maps/map/lanfreegame/new.map", "m");
        write(&root, "mods/tex/texture/a.dds", "t");
        write(&root, "mods/scripts/script/p63/a.lua", "l");
        write(&root, "mods/none/readme.txt", "r");
        let scan = scan(&root.join("mods"));
        let kinds: Vec<(&str, ModKind)> =
            scan.mods.iter().map(|m| (m.id.as_str(), m.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("maps", ModKind::Pack),
                ("scripts", ModKind::Overlay),
                ("tex", ModKind::Overlay)
            ],
            "{:?}",
            scan.notes
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A campaign manifest is a campaign; a folder with `sfmod.json` is a regular mod, not
    /// legacy.
    #[test]
    fn a_campaign_and_a_manifest_folder() {
        let root = temp("campaign");
        write(&root, "mods/camp/campaign.json", "{}");
        write(&root, "mods/camp/map/camp/x.map", "m");
        write(
            &root,
            "mods/regular/sfmod.json",
            r#"{"id":"regular","kind":"overhaul"}"#,
        );
        write(&root, "mods/regular/game/map/x.map", "m");
        let scan = scan(&root.join("mods"));
        assert_eq!(scan.mods.len(), 1);
        assert_eq!(scan.mods[0].id, "camp");
        assert_eq!(scan.mods[0].kind, ModKind::Campaign);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A real unconverted overhaul folder, named by `OPENFORCE_LEGACY_ROOT` (the mods folder a
    /// junction points into), is one overhaul - and the walk stays quick. Skips without the
    /// variable (nothing of the game is committed).
    #[test]
    fn a_real_legacy_folder_is_one_overhaul_quickly() {
        let Some(root) = std::env::var_os("OPENFORCE_LEGACY_ROOT").map(PathBuf::from) else {
            return;
        };
        if !root.is_dir() {
            return;
        }
        let started = std::time::Instant::now();
        let scan = scan(&root);
        let elapsed = started.elapsed();
        eprintln!(
            "legacy scan of {}: {:?} in {} ms {:?}",
            root.display(),
            scan.mods
                .iter()
                .map(|m| (m.id.as_str(), m.kind, m.version.to_string()))
                .collect::<Vec<_>>(),
            elapsed.as_millis(),
            scan.notes
        );
        assert_eq!(scan.mods.len(), 1, "{:?}", scan.notes);
        assert_eq!(scan.mods[0].kind, ModKind::Overhaul);
        assert!(elapsed.as_millis() < WALK_BUDGET_MS, "{elapsed:?}");
    }

    /// Two version folders inside one container are two legacy mods of one id.
    #[test]
    fn two_versions_in_one_container_are_two_mods_of_one_id() {
        let root = temp("versions");
        write(
            &root,
            "mods/res/SpellForce Resurrection 3.0/data/GameData.cff",
            "cff",
        );
        write(
            &root,
            "mods/res/SpellForce Resurrection (4.0) 87 4 2026-08-30T15-17Z VnzRGa9NA/data/GameData.cff",
            "cff",
        );
        let scan = scan(&root.join("mods"));
        assert_eq!(scan.mods.len(), 2, "{:?}", scan.notes);
        assert!(scan.mods.iter().all(|m| m.id == "spellforce-resurrection"));
        let versions: Vec<String> = scan.mods.iter().map(|m| m.version.to_string()).collect();
        let mut versions = versions;
        versions.sort();
        assert_eq!(versions, ["3.0", "4.0"]);
        assert!(scan.notes.iter().any(|n| n.contains("one source per id")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
