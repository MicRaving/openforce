// SPDX-License-Identifier: GPL-3.0-or-later
//! Where OpenForce keeps its saves, what they are called, and how a save becomes a world.
//!
//! OpenForce owns its save folder. Normally that is `%USERPROFILE%\Documents\OpenForce\SAVE`; a
//! **portable** copy - one with a `saves` folder beside `openforce.exe` - keeps its saves (and
//! its saved characters) in that folder instead, so the folder can be moved or backed up whole.
//! It never writes into the original's `Documents\SpellForce` folder (SAVE-01-T2): a retail save
//! is read from wherever it is, a save OpenForce writes lands in its own folder. Names follow the
//! original: `<player>~QUICKSAVE.sav` (the `~` separates player and label).

mod import;
pub use import::{
    apply as apply_import, find as find_importable, from_bytes as import_from_bytes,
    from_file as import_from_file, from_savegame as import_from_savegame, ImportedAvatar,
};

use crate::play::Catalogs;
use sf_game::World;
use sf_gamesave::{LoadContext, SaveSession};
use sf_render::{err, ErrorKind, R};
use std::path::{Path, PathBuf};

/// The player name of a game that did not start from a save.
pub const DEFAULT_PLAYER: &str = "OpenForce";

/// The label of the quicksave slot.
const QUICKSAVE_LABEL: &str = "QUICKSAVE";

/// The default save folder, `%USERPROFILE%\Documents\OpenForce\SAVE` (`None` without a home).
pub fn default_save_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    if home.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join("Documents")
            .join("OpenForce")
            .join("SAVE"),
    )
}

/// The portable save folder of this copy: `saves` in the game folder (`sf1` beside the running
/// exe, `sf_install::state_dir`), when it exists
/// (`sf_install::portable_saves`), or the folder the copy's own settings file records
/// (`Game.SaveDir`, written by the setup programme at install time) - made at first use, so a
/// copy installed by the setup is portable before its first save. `None` means the usual
/// per-user folder.
pub fn portable_save_dir() -> Option<PathBuf> {
    let exe = sf_install::state_dir(&sf_install::exe_dir()?);
    if let Some(dir) = sf_install::portable_saves(Some(&exe)) {
        return Some(dir);
    }
    let config = sf_install::config_file_beside(&exe);
    let recorded = sf_install::recorded_portable_saves(&exe, &config)?;
    // The record is the setup's; the folder it names is the game's to make.
    std::fs::create_dir_all(&recorded).ok()?;
    Some(recorded)
}

/// The save root a run uses, in the order the game documents it:
///
/// 1. `--save-dir` (the player or a test named it),
/// 2. the settings file's `Game.SaveDir` (a player-chosen folder),
/// 3. the `saves` folder beside the exe (a portable copy),
/// 4. `Documents\OpenForce\SAVE` (the usual per-user folder).
///
/// Pure over its inputs, so the rule is testable without an exe folder.
pub fn choose_save_root(
    explicit: Option<&Path>,
    configured: Option<&Path>,
    portable: Option<&Path>,
    documents: Option<&Path>,
) -> Option<PathBuf> {
    explicit
        .or(configured)
        .or(portable)
        .or(documents)
        .map(Path::to_path_buf)
}

/// The save root this run uses (see [`choose_save_root`]): a flag or the settings file first, and
/// only then the portable folder (which may be made on the way) and the per-user folder.
pub fn save_root(explicit: Option<&Path>, configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(root) = choose_save_root(explicit, configured, None, None) {
        return Some(root);
    }
    portable_save_dir().or_else(default_save_dir)
}

/// The player name a save file name carries: the text before the first `~`.
pub fn player_of(file: &Path) -> Option<String> {
    // The last segment after either separator: a save name the engine spelled with `\` is split
    // the same on every host.
    let text = file.to_string_lossy();
    let name = text.rsplit(['/', '\\']).next()?;
    let (player, _) = name.split_once('~')?;
    let player = clean_player(player);
    (!player.is_empty()).then_some(player)
}

/// A player name usable in a file name.
pub fn clean_player(name: &str) -> String {
    name.chars()
        .filter(|c| {
            !matches!(
                c,
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '~'
            )
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// `<player>~QUICKSAVE.sav`.
pub fn quicksave_name(player: &str) -> String {
    let player = clean_player(player);
    let player = if player.is_empty() {
        DEFAULT_PLAYER.to_string()
    } else {
        player
    };
    format!("{player}~{QUICKSAVE_LABEL}.sav")
}

/// Refuse a save folder that is the original's or inside the install - except the portable
/// folder itself (`<exe dir>\saves`), which a self-contained copy deliberately keeps inside its
/// own tree, and which is a `saves` folder beside the exe by definition.
pub fn check_save_dir(dir: &Path, install: &Path, portable: Option<&Path>) -> R<()> {
    if let Some(portable) = portable {
        if same_or_inside(dir, portable) {
            return Ok(());
        }
    }
    let lower = dir
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    if lower.contains("\\documents\\spellforce\\") || lower.ends_with("\\documents\\spellforce") {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "{} is the original game's save folder; OpenForce writes to its own",
                dir.display()
            ),
        ));
    }
    // The folder may not exist yet: test its nearest existing ancestor.
    let existing = dir.ancestors().find(|a| a.exists());
    if let (Some(existing), Ok(install)) = (existing, install.canonicalize()) {
        if existing
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&install))
        {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "{} is inside the install; saves never go there",
                    dir.display()
                ),
            ));
        }
    }
    Ok(())
}

/// Whether `path` is `root` or lies below it, with links and junctions resolved: a file reached
/// through a link that leads outside `root` is not inside it. The deepest existing part of each
/// path is canonicalised and the rest is appended as written, so a folder that does not exist
/// yet still compares.
pub(crate) fn same_or_inside(path: &Path, root: &Path) -> bool {
    let path = resolved(path);
    let root = resolved(root);
    if cfg!(windows) {
        let lower = |p: &Path| p.to_string_lossy().to_ascii_lowercase();
        lower(&path) == lower(&root) || lower(&path).starts_with(&format!("{}\\", lower(&root)))
    } else {
        path == root || path.starts_with(&root)
    }
}

/// `path` with its existing part canonicalised (links and junctions followed) and the part that
/// does not exist yet appended as it was written.
fn resolved(path: &Path) -> PathBuf {
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(real) = cur.canonicalize() {
            let mut out = plain(real);
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                cur = parent;
            }
            _ => {
                let mut out = std::path::absolute(cur).unwrap_or_else(|_| cur.to_path_buf());
                for part in rest.iter().rev() {
                    out.push(part);
                }
                return out;
            }
        }
    }
}

/// A canonical path without Windows' verbatim prefix, so it compares with a path that was only
/// made absolute.
fn plain(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest.to_string());
        }
    }
    path
}

/// Write `bytes` as `dir/name` through a temporary file, so a failed write never leaves half a
/// save under the real name. Creates the folder.
pub fn write_save(dir: &Path, name: &str, bytes: &[u8]) -> R<PathBuf> {
    std::fs::create_dir_all(dir)
        .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", dir.display())))?;
    let target = dir.join(name);
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, bytes)
        .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, &target)
        .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", target.display())))?;
    Ok(target)
}

/// The characters the pre-game screens list: the saved-character folder of a portable copy
/// (`<exe>\saves\char`) first, then the install's own `save\CHAR` (read only, the shipped
/// avatars), one entry per hero name - the portable copy's row wins. A file that does not parse
/// as a char save is skipped.
pub fn list_characters(install: &Path, portable: Option<&Path>) -> Vec<sf_ui::CharEntry> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(root) = portable {
        if let Some(dir) = child_named(root, "char") {
            dirs.push(dir);
        }
    }
    if let Some(dir) = find_char_dir(install) {
        dirs.push(dir);
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        for entry in characters_of(&dir) {
            if seen.insert(entry.name.clone()) {
                out.push(entry);
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The readable char saves of one folder, one entry per `*.sav`, sorted by file name.
fn characters_of(dir: &Path) -> Vec<sf_ui::CharEntry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = read
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sav")))
        .collect();
    files.sort();
    files.iter().filter_map(|p| char_entry(p)).collect()
}

/// The folder `name` under `parent`, whatever the case of the name on disk.
pub(crate) fn child_named(parent: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(parent)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| {
            p.is_dir()
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
        })
}

/// The `char` folder under a save root, whatever the case of its name.
pub fn char_dir_of(root: &Path) -> Option<PathBuf> {
    child_named(root, "char")
}

/// `<install>/save/char`, whatever the case of the folder names on disk.
fn find_char_dir(install: &Path) -> Option<PathBuf> {
    let save = child_named(install, "save")?;
    child_named(&save, "char")
}

/// One char save as the creation screen lists it.
fn char_entry(path: &Path) -> Option<sf_ui::CharEntry> {
    let file = sf_save::SaveFile::load(path).ok()?;
    let hero = &file.char_save()?.hero;
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let label = stem
        .split_once('~')
        .map_or(stem.clone(), |(_, label)| label.to_string());
    // The base words are Agility, Charisma, Dexterity, Intelligence, Stamina, Strength, Wisdom
    // first (the order of `sf_game::Stat::ALL`).
    let mut stats = [0u16; 7];
    for (slot, word) in stats.iter_mut().zip(hero.base_stats) {
        *slot = word;
    }
    let [school, spec, _] = hero.ability_slots.first().copied().unwrap_or([0xFF; 3]);
    let spec = hero
        .ability_slots
        .get(1)
        .filter(|s| s.first() == Some(&school))
        .and_then(|s| s.get(1).copied())
        .unwrap_or(spec);
    Some(sf_ui::CharEntry {
        name: hero.name.clone(),
        label,
        level: hero.level,
        stats,
        school: (school != 0xFF).then_some(school),
        spec,
    })
}

/// A world built from a save, with the map file the save names.
pub struct LoadedSave {
    pub world: World,
    pub session: SaveSession,
    /// The `.map` file the save's dump names, resolved under the roots.
    pub map: PathBuf,
}

/// Open the save at `path`: the retail map named by its dump is read from the first root that has
/// it (the unpacked tree, then the install).
pub fn load_save(path: &Path, catalogs: &Catalogs, roots: &[PathBuf]) -> R<LoadedSave> {
    // A save of another game variant is refused, whatever route brought it here (MOD-02-34).
    if let Some(reason) = variant_refusal(path) {
        return Err(err(ErrorKind::Schema, reason));
    }
    // The map by its logical name, from the first root that holds it loose or in its `map.ofpak`.
    let sources = sf_mod::MapSources::new(roots);
    let resolve = |name: &str| -> Option<PathBuf> { sources.find(name) };
    let read_map = |name: &str| sources.read(name);
    let ctx = LoadContext {
        jobs: catalogs.jobs.clone(),
        footprints: catalogs.footprints.as_ref(),
        map_bytes: &read_map,
    };
    let (mut world, mut session) = sf_gamesave::load_file(path, &ctx)
        .map_err(|e| err(ErrorKind::Parse, format!("{}: {e}", path.display())))?;
    // A free game whose seats chose their races (FACTION-02-4): the save's object table holds the
    // re-kinded monuments. The original reads that table over the map (SAVE-01-09); ours builds
    // the grid and the slots from the map, so the map is re-kinded the same way and the save is
    // read again over it.
    let mut played: Option<(sf_map::MapDocument, Vec<sf_game::rts::substitute::Rekind>)> = None;
    if let Some(mut doc) = sources
        .read(session.map_path())
        .and_then(|bytes| sf_map::MapDocument::parse(&bytes).ok())
    {
        use sf_game::rts::substitute;
        let saved: Vec<substitute::MonumentAt> = world
            .map_objects
            .iter()
            .filter(|o| substitute::race_monument(o.kind))
            .map(|o| (o.cell.x, o.cell.y, o.kind))
            .collect();
        let rekinds = substitute::saved_rekinds(&substitute::map_monuments(&doc), &saved);
        if !rekinds.is_empty() {
            substitute::apply(&mut doc, &rekinds);
            let bytes = doc.encode();
            let patched = |_: &str| Some(bytes.clone());
            let again = LoadContext {
                jobs: catalogs.jobs.clone(),
                footprints: catalogs.footprints.as_ref(),
                map_bytes: &patched,
            };
            (world, session) = sf_gamesave::load_file(path, &again)
                .map_err(|e| err(ErrorKind::Parse, format!("{}: {e}", path.display())))?;
            played = Some((doc, rekinds));
        }
    }
    // The footprint tables a script's `ChangeObject` restamps with (SCRIPT-02-06), as a fresh map
    // has them (`play::build_world`). r69: a loaded world had none, so a gate opened after a load
    // changed its kind and kept its closed footprint (Liannon's gates stayed shut).
    world.footprints = catalogs.footprints_shared.clone();
    // The unit table, and with it the spell book of every figure whose unit knows spells (chunk
    // 2026 at figure creation; `platform::apply` fills a revisit's the same way). A book the save
    // restored is kept. Without this a loaded caster had no spells to cast (SAVE-01-T16). The
    // spell catalogue the books are read from comes with it (`arm_world` keeps it).
    world.units = catalogs.units.clone();
    if let Some(spells) = catalogs.spells.clone() {
        world.handlers.spells = spells;
    }
    world.learn_unit_spells();
    let map = resolve(session.map_path()).ok_or_else(|| {
        err(
            ErrorKind::Io,
            format!(
                "{} is not under the install or the corpus",
                session.map_path()
            ),
        )
    })?;
    // The platform the map runs as: table 2052's number for the path the dump names
    // (CAMPAIGN-01-03) — Liannon 1, Greyfell 63.
    world.platform = catalogs
        .campaign
        .platform_of_map(session.map_path())
        .unwrap_or(0);
    // The map's start point is the map's own (CAMPAIGN-01-B3): a world built from the map has it
    // in `map_start` (and a bind point), and the hash of a reloaded world must hold it too
    // (SAVE-01-T18). `build_world` sets it the same way for a map starting fresh.
    if world.platform != 0 {
        if let Ok(doc) = sf_map::MapDocument::load(&map) {
            if let Some(cell) = sf_game::campaign_bind_point(&doc) {
                world.map_start = Some(cell);
            }
        }
    }
    // The RTS part: the map's objects and slots, then the save's buildings, goods and owners.
    // A free game with chosen races builds them from the re-kinded map (FACTION-02-4).
    let (played_doc, rekinds) = match played {
        Some((doc, rekinds)) => (Ok(doc), rekinds),
        None => (sf_map::MapDocument::load(&map), Vec::new()),
    };
    match played_doc {
        Ok(doc) => {
            world.init_rts(
                &doc,
                catalogs.rts.clone(),
                catalogs.footprints_shared.clone(),
            );
            world.rts.rekinds = rekinds;
            for note in &world.rts.map_notes {
                eprintln!("spellforce: note: {note}");
            }
            match session.apply_rts(&mut world) {
                Ok(ended) => session.add_load_issues(ended),
                Err(e) => eprintln!("spellforce: note: the save's RTS state is not read: {e}"),
            }
        }
        Err(e) => eprintln!("spellforce: note: no RTS state ({}: {e})", map.display()),
    }
    Ok(LoadedSave {
        world,
        session,
        map,
    })
}

/// The file name of `path` without its extension (empty when it has none).
fn file_stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// One save as the save/load window lists it, read from the file at `path`.
pub fn row_from_file(path: &Path) -> sf_ui::SaveRow {
    let mut row = row_from_file_inner(path);
    row.player = player_of_path(path);
    row.path = path.to_string_lossy().into_owned();
    row
}

/// The hero a save file belongs to: the file name's player prefix, else the folder it lies in
/// (the original keeps one folder per hero), else [`DEFAULT_PLAYER`].
pub fn player_of_path(path: &Path) -> String {
    player_of(path)
        .or_else(|| {
            path.parent()
                .and_then(|d| d.file_name())
                .map(|n| clean_player(&n.to_string_lossy()))
                .filter(|n| !n.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_PLAYER.to_string())
}

/// The largest `*.sav` a save row is built from. The biggest retail saves seen are about
/// 1.8 GiB (a long campaign), so 4 GiB leaves room while a bogus file - a sparse image, a
/// truncated copy - is refused before it is read into memory whole.
const MAX_SAVE_ROW_BYTES: u64 = 4 << 30;

fn row_from_file_inner(path: &Path) -> sf_ui::SaveRow {
    let len = std::fs::metadata(path).map(|m| m.len()).ok();
    if let Some(len) = len.filter(|len| *len > MAX_SAVE_ROW_BYTES) {
        return sf_ui::SaveRow {
            label: file_stem_of(path),
            map: String::new(),
            level: 0,
            timestamp: 0,
            is_char: false,
            player: String::new(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: Some(format!(
                "parse: {len} bytes is more than the {MAX_SAVE_ROW_BYTES} a save row reads"
            )),
            tuning: None,
            path: String::new(),
        };
    }
    let read = std::fs::read(path);
    let bytes = match read {
        Ok(b) => b,
        Err(e) => {
            return sf_ui::SaveRow {
                label: file_stem_of(path),
                map: String::new(),
                level: 0,
                timestamp: 0,
                is_char: false,
                player: String::new(),
                frame: None,
                equipment: Vec::new(),
                look: None,
                damaged: Some(format!("read: {e}")),
                tuning: None,
                path: String::new(),
            };
        }
    };
    let file = match sf_save::SaveFile::parse(&bytes) {
        Ok(f) => f,
        Err(e) => {
            return sf_ui::SaveRow {
                label: file_stem_of(path),
                map: String::new(),
                level: 0,
                timestamp: 0,
                is_char: false,
                player: String::new(),
                frame: None,
                equipment: Vec::new(),
                look: None,
                damaged: Some(format!("parse: {e}")),
                tuning: None,
                path: String::new(),
            };
        }
    };
    let tuning = save_tuning(&file);
    match file.kind {
        sf_save::SaveKind::Map => {
            let info = file.map_info();
            let frame = info.and_then(|i| {
                let export = i.display_export();
                (export.width() == 128 && export.height() == 128 && !export.is_empty())
                    .then(|| std::sync::Arc::new(export.bytes().to_vec()))
            });
            let (label, map, level, ts) = match info {
                Some(i) => (
                    if i.label.text.is_empty() {
                        file_stem_of(path)
                    } else {
                        i.label.text.clone()
                    },
                    i.map_path.text.clone(),
                    i.avatar_level,
                    i.timestamp,
                ),
                None => (file_stem_of(path), String::new(), 0u8, 0u32),
            };
            sf_ui::SaveRow {
                label,
                map: if map.is_empty() { NO_MAP.into() } else { map },
                level,
                timestamp: ts,
                is_char: false,
                player: String::new(),
                frame,
                equipment: info.map(|i| i.equipment.to_vec()).unwrap_or_default(),
                look: info.and_then(save_look),
                damaged: if info.is_none() {
                    Some("no save-info chunk".into())
                } else {
                    None
                },
                tuning: tuning.clone(),
                path: String::new(),
            }
        }
        sf_save::SaveKind::Char => {
            let save = file.char_save();
            let hero = save.map(|c| &c.hero);
            let name = hero.map(|h| h.name.clone()).unwrap_or_default();
            let level = hero.map(|h| h.level).unwrap_or(0);
            let label = path
                .file_stem()
                .and_then(|s| {
                    s.to_string_lossy()
                        .split_once('~')
                        .map(|(_, l)| l.to_string())
                })
                .unwrap_or_else(|| {
                    if name.is_empty() {
                        file_stem_of(path)
                    } else {
                        name.clone()
                    }
                });
            let ts = char_row_stamp(path, save);
            sf_ui::SaveRow {
                label,
                map: "(new character)".into(),
                level,
                timestamp: ts,
                is_char: true,
                player: String::new(),
                frame: None,
                equipment: Vec::new(),
                look: None,
                damaged: None,
                tuning: None,
                path: String::new(),
            }
        }
        sf_save::SaveKind::Unknown => sf_ui::SaveRow {
            label: file_stem_of(path),
            map: String::new(),
            level: 0,
            timestamp: 0,
            is_char: false,
            player: String::new(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: Some("unknown save kind".into()),
            tuning: None,
            path: String::new(),
        },
    }
}

/// The hero's sex and head out of a save-info chunk (SAVE-01-04: bit 11 of the figure's flags and
/// the head word at record +180). A save written without an avatar names no head.
fn save_look(info: &sf_save::MapInfo) -> Option<sf_ui::SaveLook> {
    (info.word_one != 0).then_some(sf_ui::SaveLook {
        female: info.byte_after_timestamp != 0,
        head: info.word_one,
    })
}

/// The date a character save's row shows (SAVE-01-79): a pinned scenario run writes its
/// character saves during the run, so their file time is the run's and two runs of one script
/// would differ; the save's own recorded stamp (written from the scenario clock) is shown then.
/// A played game, and a save whose recorded stamp is 0 (a retail save), show the file's modified
/// time.
fn char_row_stamp(path: &Path, save: Option<&sf_save::charsave::CharSave>) -> u32 {
    if crate::scenario::is_pinned() {
        if let Some(ts) = save.map(|s| s.timestamp).filter(|t| *t != 0) {
            return ts;
        }
    }
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0)
}

/// The mods and the rules hash a save recorded, from OpenForce's extras image in the outer save
/// trailer (`0x1B5A`): `None` for a retail save or one played on the shipped rules with no mods.
/// The load list warns when this differs from the running game (`docs/MODS.md` 6.2, UI-01-64).
fn save_tuning(file: &sf_save::SaveFile) -> Option<sf_ui::SaveTuning> {
    let payload = &file.chunk(sf_gamesave::platform::TRAILER_CHUNK, 0)?.payload;
    // The lossy reader: a dump of another map that does not read must not hide the tuning the
    // image behind it records (SAVE-01-R2); a trailer whose image does not read gives none.
    let image = sf_gamesave::platform::read_trailer_lossy(payload).extras;
    let record = sf_gamesave::extras::tuning_of_image(&image).ok()??;
    Some(sf_ui::SaveTuning {
        mods: record.mods,
        rules_hash: record.rules_hash,
        mods_hash: record.mods_hash,
    })
}

/// The folders of the two add-on campaigns under a save root (PLAY-01-11: the original keeps
/// `SAVE\CAMPAIGN2` and `SAVE\CAMPAIGN3` beside the base campaign's saves). A list of the base
/// campaign must not descend into them; a list of an add-on starts inside its own.
///
/// The third folder is the game variants' (MOD-02-34): `variants\<id>\` holds each overhaul's own
/// saves, which the original's list must never show.
const ADDON_SAVE_DIRS: [&str; 3] = ["campaign2", "campaign3", sf_mod::variant::SAVE_VARIANTS_DIR];

/// Why the save at `path` may not be loaded in the running game variant (MOD-02-34): it belongs
/// to another variant, or to the original while a variant runs, or the reverse. `None` for a
/// fitting save and for any save that cannot be read here (the loader reports that itself).
pub fn variant_refusal(path: &Path) -> Option<String> {
    variant_refusal_for(path, running_variant().as_deref())
}

/// The game variant the load check holds a save to: the process's
/// ([`sf_mod::variant::active_id`]). A unit test names its own for its thread
/// (`tests::VariantForThisThread`): the process-wide pick is every parallel test's, and one
/// test's "other" variant made another's retail save load fail (flake48).
fn running_variant() -> Option<String> {
    #[cfg(test)]
    if let Some(picked) = tests::THREAD_VARIANT.with(|v| v.borrow().clone()) {
        return picked;
    }
    sf_mod::variant::active_id()
}

/// [`variant_refusal`] for an explicit running variant (`None`: the original game).
pub fn variant_refusal_for(path: &Path, active: Option<&str>) -> Option<String> {
    let file = sf_save::SaveFile::load(path).ok()?;
    let saved = save_tuning(&file).map(|t| t.mods).unwrap_or_default();
    sf_mod::variant::check_save(&saved, active).err()
}

/// The deepest folder below a save root the list descends into.
const SAV_WALK_MAX_DEPTH: usize = 12;
/// The most folders one save root may hold (a mount loop would otherwise repeat them).
const SAV_WALK_MAX_DIRS: usize = 4096;
/// The most `*.sav` files one save root lists.
const SAV_WALK_MAX_FILES: usize = 10_000;

/// Every `*.sav` under `root` (recursively) except those in an add-on's folder below it.
///
/// A link or junction is never followed, a folder is read once (by its real path) and the walk
/// is bounded in depth, folders and files: a link loop cannot make it repeat a tree, and a
/// mounted folder that leads back into it is skipped.
fn collect_sav_files_of_campaign(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut seen = std::collections::HashSet::new();
    let mut dirs = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > SAV_WALK_MAX_DEPTH
            || dirs >= SAV_WALK_MAX_DIRS
            || out.len() >= SAV_WALK_MAX_FILES
        {
            continue;
        }
        let key = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        if !seen.insert(key) {
            continue;
        }
        dirs += 1;
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            if is_link_entry(&entry) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                let other_campaign = path.file_name().is_some_and(|n| {
                    let n = n.to_string_lossy();
                    ADDON_SAVE_DIRS.iter().any(|a| n.eq_ignore_ascii_case(a))
                });
                if !other_campaign {
                    stack.push((path, depth + 1));
                }
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("sav"))
            {
                out.push(path);
            }
        }
    }
    out
}

/// Whether an entry is a link or a junction: the save walk never descends through one.
fn is_link_entry(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().is_ok_and(|t| t.is_symlink()) || is_windows_reparse_point(entry)
}

/// A junction or other reparse point that Windows does not report as a symlink.
#[cfg(windows)]
fn is_windows_reparse_point(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    entry
        .metadata()
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_windows_reparse_point(_entry: &std::fs::DirEntry) -> bool {
    false
}

/// Which campaign a save's map belongs to, by the folder of its map path (`map\campaign2\...`):
/// 1 and 2 for the add-ons, 0 for everything else.
pub fn campaign_of_map(map_path: &str) -> u8 {
    let lower = map_path.replace('\\', "/").to_ascii_lowercase();
    if lower.contains("/campaign2/") || lower.starts_with("campaign2/") {
        1
    } else if lower.contains("/campaign3/") || lower.starts_with("campaign3/") {
        2
    } else {
        0
    }
}

/// Whether a map is one of the versus maps (its folder is `map\\lan`, whatever the case and
/// separators).
pub fn is_versus_map(map_path: &std::path::Path) -> bool {
    let path = map_path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('\\', "/");
    let mut parts = path.rsplit('/');
    parts.next().is_some() && parts.next() == Some("lan")
}

/// Whether a save's own map path lies in the free game's map folder (`map\LanFreeGame\`, the
/// engine's string at 0x00B91214, used by the free-game map reader 0x005423C2).
pub fn is_free_game_map(map_path: &str) -> bool {
    let lower = map_path.replace('\\', "/").to_ascii_lowercase();
    lower.contains("lanfreegame/")
}

/// The map a save row was made on: a savegame's recorded map path, else the map a character save
/// names. The engine writes a character save as `<Hero>~<Label>.sav` (`save\char\`, SAVE-01-17),
/// and when a session ends it labels it after the map it left - `MicRaving~Coop_02_dark.sav` for
/// `map\lanfreegame\Coop_02_dark.map`, `MicRaving~Questplace.sav` for `LanFreeGame\Questplace`
/// (the install's `save\CHAR`; the owner: "the literal map names in the saves. It says COOP").
pub fn row_map_name(row: &sf_ui::SaveRow) -> &str {
    if row.is_char {
        &row.label
    } else {
        &row.map
    }
}

/// Whether the row is a free game's save - one made on a Coop or another `map\LanFreeGame\` map -
/// and so cannot belong to a campaign's list (owner, round 69): the savegame's map path lies in
/// that folder, or the name a character save carries is one of those maps (`free_maps`, their
/// file stems without `.map`, as the install's `map\lanfreegame` folder lists them).
///
/// A name of the Coop family (`Coop_<n>_<variant>`, the maps the free game's platform 6666 runs,
/// FREEGAME-01-02) counts even when `free_maps` is empty: an install whose map folder is missing
/// (a stripped copy, an unreadable folder) must not silently put the Coop saves back into a
/// campaign's list. Only a map that is neither in the folder nor of that family stays unchecked.
pub fn is_free_game_row(row: &sf_ui::SaveRow, free_maps: &[String]) -> bool {
    let name = row_map_name(row).replace('\\', "/");
    if is_free_game_map(&name) {
        return true;
    }
    let last = name.rsplit('/').next().unwrap_or(&name);
    let stem = match last.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("map") => stem,
        _ => last,
    };
    is_coop_map_name(stem) || free_maps.iter().any(|m| m.eq_ignore_ascii_case(stem))
}

/// Whether `name` is of the shipped Coop map family: `Coop_` and a number (`Coop_02_dark`,
/// `Coop_17_light`; `map\lanfreegame\` holds the 36 maps, CAMPAIGN-01-03/FREEGAME-01-02).
fn is_coop_map_name(name: &str) -> bool {
    name.strip_prefix("Coop_")
        .or_else(|| name.strip_prefix("coop_"))
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// The file stems of the `*.map` files in `dir` (`map\lanfreegame` of a root), lower case. A
/// missing folder is an empty list: the map set only decides which rows the campaign hides.
pub fn map_stems(dir: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("map")))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The free-game map stems of the first root that has a `map\lanfreegame` folder, whatever the
/// case of either name on disk (the install mixes case: `save\CHAR`, `map\lanfreegame`; a
/// case-sensitive filesystem would otherwise find nothing). The engine's folder string is
/// 0x00B91214, the free-game map reader 0x005423C2. Empty when no root has the folder - then
/// [`is_free_game_row`] still knows the Coop family by its name.
pub fn free_game_map_stems(roots: &[PathBuf]) -> Vec<String> {
    for root in roots {
        let folder = child_named(root, "map").and_then(|m| child_named(&m, "lanfreegame"));
        if let Some(dir) = folder {
            return map_stems(&dir);
        }
    }
    Vec::new()
}

/// The rows of the base campaign's pre-load list (`free_game == false`) or of the free game's
/// (`free_game == true`) out of the rows of the shared root folder (FREEGAME-01-03, SAVE-01-L2).
/// The pre-load screen's per-hero list (mode 1) asks the save manager for one of two lists by the
/// session's free-game flag (+0x230, 0x00576530; set only by the menu's Free Game choice,
/// 0x00584FA0, and cleared on every other, 0x0058FC20):
/// - clear (the campaigns): 0x00A04950 -> 0x00A051E0 -> 0x005875F0, the hero's **savegames**
///   (`<hero>~*.sav`) of the game type's own folder (0x005B89D0: `save\` for the base campaign) -
///   never `save\char\`. A free game's savegame lies in `save\` beside them and is no campaign row
///   by its map (r69 below).
/// - set (the free game): 0x00A04870 -> 0x00A056C0 -> 0x00587C10, the hero's **character
///   saves** (`save\char\<hero>~*.sav`) - the "Coop_02_dark" rows a hero carries out of the
///   multiplayer maps - and no savegame.
///
/// A save made on a free game's map is never a campaign row, whatever folder it lies in: the
/// literal map name says so (owner, round 69 - "It says COOP. This CANNOT be a Campaign map"),
/// so the campaign's list keeps its savegames and - round 68's deviation - the character saves of
/// campaign maps only, while the free game keeps the character saves. Before r68 the root list's
/// recursive walk put the `save\CHAR` character saves into the base campaign's list and the free
/// game listed its savegames instead (the owner's MicRaving).
pub fn rows_of_root_list(
    rows: Vec<sf_ui::SaveRow>,
    free_game: bool,
    free_maps: &[String],
) -> Vec<sf_ui::SaveRow> {
    // The character save written beside a savegame (the same hero and name, SAVE-01-19) is the
    // savegame's twin, not a second entry of the campaign's list.
    let twin = |r: &sf_ui::SaveRow| {
        (
            clean_player(&r.player).to_lowercase(),
            clean_player(&r.label).to_lowercase(),
        )
    };
    let savegames: std::collections::BTreeSet<_> =
        rows.iter().filter(|r| !r.is_char).map(twin).collect();
    rows.into_iter()
        .filter(|r| {
            if free_game {
                r.is_char
            } else {
                !is_free_game_row(r, free_maps) && !(r.is_char && savegames.contains(&twin(r)))
            }
        })
        .collect()
}

/// What deleting a hero did (SAVE-01-D1).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HeroDeletion {
    /// The files removed.
    pub removed: Vec<PathBuf>,
    /// Files that could not be removed (read-only, in use), with the reason.
    pub failed: Vec<String>,
    /// Savegames of the hero that lie in a folder OpenForce never deletes from (the install's
    /// `save\`, the original's `Documents\SpellForce`) and were left alone.
    pub protected: usize,
}

/// Delete the hero `player` as the original's Delete Character does (SAVE-01-D1): every
/// `<Hero>~*.sav` of the game type's own save folder `list_dir`, plus the hero's character saves in
/// `char_dirs`. Only files inside `own_roots` are ever touched; a file in `protected_roots` (the
/// install's `save\`, the original's `Documents\SpellForce`) is counted and kept, even when a
/// player's chosen save folder lies inside one. `read_only` lists the folders that are only read
/// for the lists (they hold heroes the delete cannot remove). `dry_run` removes nothing and
/// reports what would go.
pub fn delete_hero(
    player: &str,
    list_dir: &Path,
    char_dirs: &[PathBuf],
    own_roots: &[PathBuf],
    protected_roots: &[PathBuf],
    read_only: &[PathBuf],
    dry_run: bool,
) -> HeroDeletion {
    let key = |name: &str| clean_player(name).to_lowercase();
    let wanted = key(player);
    let mut out = HeroDeletion::default();
    let mut candidates = collect_sav_files_all(&[list_dir.to_path_buf()]);
    for dir in char_dirs {
        candidates.extend(collect_sav_files_all(std::slice::from_ref(dir)));
    }
    candidates.sort();
    candidates.dedup();
    for file in candidates {
        if key(&player_of_path(&file)) != wanted {
            continue;
        }
        let safe = own_roots.iter().any(|r| same_or_inside(&file, r))
            && !protected_roots.iter().any(|r| same_or_inside(&file, r));
        if !safe {
            out.protected += 1;
            continue;
        }
        if dry_run {
            out.removed.push(file);
            continue;
        }
        match std::fs::remove_file(&file) {
            Ok(()) => out.removed.push(file),
            Err(e) => out.failed.push(format!("{}: {e}", file.display())),
        }
    }
    // The hero's saves in the read-only folders: counted so the caller can say they stay.
    for dir in read_only {
        out.protected += collect_sav_files_all(std::slice::from_ref(dir))
            .iter()
            .filter(|f| key(&player_of_path(f)) == wanted)
            .count();
    }
    out
}
/// Collect the `*.sav` of the campaign each of `dirs` belongs to (recursively, add-on folders
/// below it left out), sorted, duplicates removed.
pub fn collect_sav_files_all(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = dirs
        .iter()
        .flat_map(|d| collect_sav_files_of_campaign(d))
        .collect();
    files.sort();
    files.dedup();
    files
}

/// The save/load rows of the folders `dirs` (recursively), in the order the engine lists them. A
/// file that does not parse stays in the list as a damaged row (a named refusal, not a silent
/// skip).
///
/// The order is the save manager's, not a sort of ours: `0x00A09B70` reads the folder with
/// `*.sav` (`FindFirstFile`, 0x00B93AC8) and appends every readable record in the order the
/// directory returns them; nothing re-sorts the list afterwards. A directory returns its names
/// in name order, so that is what [`collect_sav_files_all`] gives us (UI-01-64).
pub fn rows_from_dirs(dirs: &[PathBuf]) -> Vec<sf_ui::SaveRow> {
    let mut rows: Vec<sf_ui::SaveRow> = collect_sav_files_all(dirs)
        .iter()
        .map(|p| cached_row_from_file(p))
        .collect();
    sort_newest_first(&mut rows);
    rows
}

/// The add-on import panel's rows, pass by pass: `0x00A09870` runs the save reader `0x00A09B70`
/// for folder types 0 and 1 (`save\` and `save\campaign2\`) and colours the rows of the two
/// passes apart. The engine lists the **savegames**, not the character saves under `save\char\`
/// (SAVE-01-64), in the directory's name order; the flag marks the add-on folder's pass.
pub fn import_rows(dirs: &[PathBuf]) -> Vec<(sf_ui::SaveRow, bool)> {
    from_rows(rows_from_dirs(dirs))
}

/// [`import_rows`] of rows already parsed (the warm worker's cache): each row's own folder says
/// its pass - the add-on's `campaign2` is pass 1, a row in no add-on folder pass 0, and a
/// `campaign3`/variant row is in neither list (the engine's reader runs for folder types 0 and 1
/// alone). Each pass is in the folder's name order (0x00A09B70's `FindFirstFile`).
pub fn from_rows(rows: impl IntoIterator<Item = sf_ui::SaveRow>) -> Vec<(sf_ui::SaveRow, bool)> {
    let mut first = Vec::new();
    let mut second = Vec::new();
    for row in rows {
        if row.path.is_empty() {
            continue;
        }
        let addon = std::path::Path::new(&row.path).components().find_map(|c| {
            let name = c.as_os_str().to_string_lossy();
            ADDON_SAVE_DIRS
                .iter()
                .copied()
                .find(|a| name.eq_ignore_ascii_case(a))
        });
        match addon {
            None => first.push(row),
            Some("campaign2") => second.push(row),
            Some(_) => {}
        }
    }
    first.sort_by(|a: &sf_ui::SaveRow, b| a.path.cmp(&b.path));
    second.sort_by(|a: &sf_ui::SaveRow, b| a.path.cmp(&b.path));
    first
        .into_iter()
        .map(|r| (r, false))
        .chain(second.into_iter().map(|r| (r, true)))
        .collect()
}

/// The parsed row of every save file seen so far, keyed by path and checked against the file's
/// size and modified time: a list built again after a save parses only the new file, not the
/// whole folder. (A folder of a hundred saves takes tens of seconds to parse; the Load window
/// opened after a save waited for all of it.)
type RowCache = std::collections::HashMap<PathBuf, (u64, std::time::SystemTime, sf_ui::SaveRow)>;

fn row_cache() -> &'static std::sync::Mutex<RowCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<RowCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached_row_from_file(path: &Path) -> sf_ui::SaveRow {
    let stamp = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok().map(|t| (m.len(), t)));
    if let Some((len, time)) = stamp {
        if let Ok(cache) = row_cache().lock() {
            if let Some((l, t, row)) = cache.get(path) {
                if *l == len && *t == time {
                    return row.clone();
                }
            }
        }
    }
    let row = row_from_file(path);
    if let Some((len, time)) = stamp {
        if let Ok(mut cache) = row_cache().lock() {
            cache.insert(path.to_path_buf(), (len, time, row.clone()));
        }
    }
    row
}

/// The map column of a row whose save names no map (it sorts last).
const NO_MAP: &str = "(map)";

/// The owner's choice (2026-11-18, UNIMPLEMENTED "save/load menus sorted by date, newest on top";
/// it replaces the 11-15 map-first grouping): the list is ordered by the date each save shows,
/// newest first; rows with the same date (and the rows with none - a damaged file shows no date,
/// so it sinks to the bottom) keep the folder's name order, because the sort is stable. The
/// engine's own list is the unsorted directory order (SAVE-01-L2) - this is a deliberate
/// deviation (`docs/PARITY.md`).
fn sort_newest_first(rows: &mut [sf_ui::SaveRow]) {
    rows.sort_by_key(|r| std::cmp::Reverse(r.timestamp));
}

/// The hero the lists should preselect: the `remembered` name when a hero of that name is in
/// `names` (compared as the file names compare, ignoring case and the characters a file name
/// cannot hold), else `None` - a deleted or never-seen hero leaves the first hero shown.
pub fn remembered_hero(names: &[String], remembered: Option<&str>) -> Option<usize> {
    let key = |name: &str| clean_player(name).to_lowercase();
    let wanted = key(remembered.filter(|n| !n.trim().is_empty())?);
    names.iter().position(|n| key(n) == wanted)
}

/// The settings key (section `Game`) that keeps the avatar played last. It is OpenForce's own
/// setting: neither the original's files nor its `config.lua` hold it.
pub const LAST_AVATAR_KEY: (&str, &str) = ("Game", "LastAvatar");

/// Whether a hero name can be stored in the settings file as it is (the file quotes text values
/// and reads a line at a time).
pub fn storable_hero_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains(['"', '\n', '\r'])
}

/// The newest savegame among `files` by modification time (ties: the later path), skipping what
/// `playable` refuses (a character save, a damaged file, a file of another folder kind). Files
/// are tried newest first, so only the first few are ever read. `None` when none is playable.
pub fn newest_save_file(
    files: &[PathBuf],
    mut playable: impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    let mut stamped: Vec<(std::time::SystemTime, &PathBuf)> = files
        .iter()
        .filter_map(|p| Some((std::fs::metadata(p).ok()?.modified().ok()?, p)))
        .collect();
    stamped.sort_by(|a, b| b.cmp(a));
    stamped
        .into_iter()
        .map(|(_, p)| p)
        .find(|p| playable(p))
        .cloned()
}

/// The character save a free game starts with (owner 2026-12-02, UI-01-327): the newest
/// by file time among the character saves (`char\` under any of `dirs`) that `readable` accepts.
/// `None` when there is none.
pub fn newest_character_save(
    dirs: &[PathBuf],
    readable: impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    let files: Vec<PathBuf> = collect_sav_files_all(dirs)
        .into_iter()
        .filter(|f| in_char_folder(f, Path::new("")))
        .collect();
    newest_save_file(&files, readable)
}

#[cfg(test)]
mod newest_character_tests {
    #![allow(clippy::expect_used)]
    use super::*;

    /// The newest readable character save wins by file time, whatever its name; a map save beside
    /// the folder and an unreadable newer file do not.
    #[test]
    fn the_free_game_takes_the_newest_readable_character_save() {
        let root = std::env::temp_dir().join(format!("netui29-newest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let chars = root.join("char");
        std::fs::create_dir_all(&chars).expect("the folder");
        let file = |path: PathBuf, age_s: u64| {
            std::fs::write(&path, b"x").expect("a file");
            let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age_s);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .and_then(|f| f.set_modified(when))
                .expect("its time");
            path
        };
        let dirs = [root.clone()];
        assert_eq!(newest_character_save(&dirs, |_| true), None, "no save");
        let older = file(chars.join("Zed~a.sav"), 300);
        let newer = file(chars.join("Abe~b.sav"), 200);
        file(root.join("Abe~game.sav"), 10);
        let broken = file(chars.join("Bad~c.sav"), 5);
        assert_eq!(
            newest_character_save(&dirs, |p| p != broken),
            Some(newer.clone())
        );
        assert_eq!(
            newest_character_save(&dirs, |p| p != broken && p != newer),
            Some(older)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Whether a save file is a savegame the Quickload button may load: it parses, it is a map save
/// (not a character save) and it is not marked damaged.
pub fn is_loadable_game(path: &Path) -> bool {
    let row = cached_row_from_file(path);
    row.damaged.is_none() && !row.is_char
}

/// Whether `file` lies in a character-save folder (`save\CHAR`): those hold heroes, not games.
pub fn in_char_folder(file: &Path, root: &Path) -> bool {
    /// The saved-character folder's name in the original's save layout (`save\CHAR`, SAVE-01).
    const CHAR_FOLDER: &str = "char";
    let inside = file.strip_prefix(root).unwrap_or(file);
    inside
        .parent()
        .into_iter()
        .flat_map(|p| p.components())
        .any(|c| c.as_os_str().eq_ignore_ascii_case(CHAR_FOLDER))
}

/// The rows of the in-game save and load window (SAVE-01-L1): only the savegames of the avatar
/// being played, never another hero's and never a character save (those are not games to load).
/// The main menu's load list is the pre-game screen's own per-hero list (its arrows pick the
/// avatar), not this one. Names compare as the file names do: without the characters a file name
/// cannot hold, ignoring case.
pub fn rows_of_player(rows: Vec<sf_ui::SaveRow>, player: &str) -> Vec<sf_ui::SaveRow> {
    let key = |name: &str| clean_player(name).to_lowercase();
    let wanted = key(player);
    rows.into_iter()
        .filter(|r| !r.is_char && key(&r.player) == wanted)
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    thread_local! {
        /// The variant this thread's load checks hold a save to (`None`: the process's own).
        pub(super) static THREAD_VARIANT: std::cell::RefCell<Option<Option<String>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Names the running game variant for this test's thread alone (`Some(None)`: the original
    /// game) and puts the thread back on the process's on drop, also when the test fails. The
    /// process-wide `sf_mod::variant::set_active` is never touched, so no parallel test's load
    /// sees this test's variant.
    pub(super) struct VariantForThisThread;

    impl VariantForThisThread {
        pub(super) fn set(id: Option<&str>) -> Self {
            THREAD_VARIANT.with(|v| *v.borrow_mut() = Some(id.map(str::to_string)));
            VariantForThisThread
        }
    }

    impl Drop for VariantForThisThread {
        fn drop(&mut self) {
            THREAD_VARIANT.with(|v| *v.borrow_mut() = None);
        }
    }

    /// SAVE-01-75: the import list is the two folder passes (base first, then the
    /// add-on's `campaign2`), each in name order; a `campaign3` or variant row is in neither, as
    /// the engine's reader runs for folder types 0 and 1 alone.
    #[test]
    fn the_import_list_is_the_two_folder_passes_in_name_order() {
        let row = |path: &str| sf_ui::SaveRow {
            label: "AUTOSAVE".to_string(),
            map: String::new(),
            level: 25,
            timestamp: 0,
            is_char: false,
            player: "Grarg".to_string(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: None,
            tuning: None,
            path: path.to_string(),
        };
        // `/` separates the folders on every platform (a `\` is part of a file name on Linux).
        let rows = from_rows(vec![
            row("D:/s/b.sav"),
            row("D:/s/a.sav"),
            row("D:/s/campaign2/z.sav"),
            row("D:/s/campaign2/y.sav"),
            row("D:/s/campaign3/q.sav"),
            row(""),
        ]);
        let seen: Vec<(&str, bool)> = rows
            .iter()
            .map(|(r, second)| (r.path.as_str(), *second))
            .collect();
        assert_eq!(
            seen,
            [
                ("D:/s/a.sav", false),
                ("D:/s/b.sav", false),
                ("D:/s/campaign2/y.sav", true),
                ("D:/s/campaign2/z.sav", true)
            ]
        );
    }

    #[test]
    fn a_versus_map_is_one_whose_folder_is_map_lan() {
        use std::path::Path;
        assert!(super::is_versus_map(Path::new(
            r"C:\game\map\Lan\The_Pit.map"
        )));
        assert!(super::is_versus_map(Path::new("map/lan/High_Frontier.map")));
        assert!(!super::is_versus_map(Path::new(
            "map/lanfreegame/Marketplace.map"
        )));
        assert!(!super::is_versus_map(Path::new(
            "map/campaign/001_liannon.map"
        )));
    }

    #[test]
    fn the_list_is_newest_first_with_name_order_kept_among_equal_dates() {
        let row = |label: &str, timestamp: u32| sf_ui::SaveRow {
            label: label.to_string(),
            map: "map\\Any.map".to_string(),
            level: 1,
            timestamp,
            is_char: false,
            player: String::new(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: None,
            tuning: None,
            path: String::new(),
        };
        let mut rows = vec![
            row("a", 1_700_000_000),
            row("b", 1_800_000_000),
            row("c", 0),
            row("d", 1_700_000_000),
            row("e", 1_900_000_000),
        ];
        sort_newest_first(&mut rows);
        let labels: Vec<_> = rows.iter().map(|r| r.label.as_str()).collect();
        // Newest first; a and d share a date and keep their order; the undated row is last.
        assert_eq!(labels, ["e", "b", "a", "d", "c"]);
    }

    #[test]
    fn the_remembered_hero_is_found_ignoring_case_and_a_missing_one_is_none() {
        let names: Vec<String> = ["Aaron", "Grarg", "Zed"].map(String::from).to_vec();
        assert_eq!(remembered_hero(&names, Some("Grarg")), Some(1));
        assert_eq!(remembered_hero(&names, Some("zed")), Some(2));
        assert_eq!(remembered_hero(&names, Some("Deleted")), None);
        assert_eq!(remembered_hero(&names, Some("  ")), None);
        assert_eq!(remembered_hero(&names, None), None);
        assert_eq!(remembered_hero(&[], Some("Grarg")), None);
        assert!(storable_hero_name("Grarg"));
        assert!(!storable_hero_name("say \"hi\""));
        assert!(!storable_hero_name(""));
    }

    #[test]
    fn the_newest_save_across_campaigns_wins_and_a_char_or_damaged_one_is_skipped() {
        let base = std::env::temp_dir().join(format!("openforce-newest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let at = |secs: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        let make = |rel: &str, secs: u64| {
            let p = base.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(at(secs))
                .unwrap();
            p
        };
        let order = make("Hero~order.sav", 1_000);
        let winter = make("campaign2/Hero~winter.sav", 3_000);
        let phoenix = make("campaign3/Hero~phoenix.sav", 2_000);
        let char_save = make("CHAR/Hero~char.sav", 9_000);
        let files = vec![order.clone(), winter.clone(), phoenix, char_save.clone()];
        // The character folder is no game: it is refused by its place, whatever its age.
        let playable = |p: &Path| !in_char_folder(p, &base);
        assert_eq!(newest_save_file(&files, playable), Some(winter.clone()));
        // The newest file is refused (damaged): the next newest is taken.
        let skip_winter = |p: &Path| p != winter && !in_char_folder(p, &base);
        assert_eq!(
            newest_save_file(&files, skip_winter).and_then(|p| p.file_name().map(|n| n.to_owned())),
            Some("Hero~phoenix.sav".into())
        );
        assert_eq!(newest_save_file(&[], |_| true), None);
        assert_eq!(newest_save_file(&files, |_| false), None);
        assert!(in_char_folder(&char_save, &base));
        assert!(!in_char_folder(&order, &base));
        // A damaged file is not a loadable game.
        assert!(!is_loadable_game(&order));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_in_game_lists_hold_only_the_current_avatars_saves() {
        let row = |player: &str, is_char: bool| sf_ui::SaveRow {
            label: format!("{player}-{is_char}"),
            map: String::new(),
            level: 1,
            timestamp: 0,
            is_char,
            player: player.to_string(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: None,
            tuning: None,
            path: String::new(),
        };
        let rows = vec![
            row("Grarg", false),
            row("Hans", false),
            row("grarg", false),
            row("Grarg", true),
        ];
        let mine = rows_of_player(rows.clone(), "Grarg");
        let labels: Vec<_> = mine.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Grarg-false", "grarg-false"],
            "no Hans, no char save"
        );
        assert!(rows_of_player(rows, "Nobody").is_empty());
    }

    #[test]
    fn the_retail_saves_sort_into_their_campaigns() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            return;
        };
        let root = install.join("save");
        let addon = root.join("campaign3");
        if !addon.is_dir() {
            return;
        }
        // The add-on's folder holds Shadow of the Phoenix saves: every save names a campaign3 map.
        let rows = rows_from_dirs(std::slice::from_ref(&addon));
        assert!(!rows.is_empty());
        for row in &rows {
            assert_eq!(campaign_of_map(&row.map), 2, "{}: {}", row.label, row.map);
            assert!(!is_free_game_map(&row.map));
        }
        // The root list never descends into the add-on's folder; its savegames are the base
        // campaign's, its character saves (`save\CHAR`) the free game's (FREEGAME-01-03).
        let all = rows_from_dirs(std::slice::from_ref(&root));
        let free_maps = free_game_map_stems(std::slice::from_ref(&install));
        assert!(!free_maps.is_empty(), "the install ships free-game maps");
        let base = rows_of_root_list(all.clone(), false, &free_maps);
        assert!(base.iter().all(|r| campaign_of_map(&r.map) == 0));
        assert!(base.iter().all(|r| !is_free_game_row(r, &free_maps)));
        let free = rows_of_root_list(all, true, &free_maps);
        assert!(free.iter().all(|r| r.is_char));
        // The install's real rows (`save\CHAR`: 17 `Coop_*`, `Questplace` and one `AUTOSAVE`):
        // the campaign keeps the `AUTOSAVE` character save, the free game all 19.
        let base_chars = base.iter().filter(|r| r.is_char).count();
        assert_eq!(free.len(), 19, "the install ships 19 character saves");
        assert_eq!(base_chars, 1, "one of them names a campaign map: AUTOSAVE");
        assert_eq!(base.len(), 1, "and no base-campaign savegame");
        assert_eq!(
            free.iter()
                .filter(|r| is_free_game_row(r, &free_maps))
                .count(),
            18,
            "17 Coop rows and Questplace are the free game's"
        );
        // The install ships character saves in `save\CHAR`: they are the free game's rows (the
        // base put them into the campaign's list and gave the free game none).
        if child_named(&root, "char").is_some() {
            assert!(!free.is_empty(), "the shipped character saves");
        }
    }

    /// FREEGAME-01-03 (r68/r69): the campaign's pre-load list holds its savegames and the
    /// character saves of campaign maps; a save made on a free game's map - the literal map name
    /// says `Coop_*`, or the map path lies in `map\lanfreegame\` - is never a campaign row (the
    /// owner, round 69) and is listed by the free game. Replaces r62's
    /// `the_free_game_is_told_from_the_base_campaign_by_its_map`, which split the lists by the
    /// map (a free-game map's savegames to the free game, the character saves to the campaign):
    /// 0x005875F0 / 0x00587C10 read the folders, not the maps.
    #[test]
    fn the_campaign_list_leaves_out_the_free_games_saves() {
        let row = |label: &str, map: &str, is_char: bool| sf_ui::SaveRow {
            label: label.to_string(),
            map: map.to_string(),
            level: 1,
            timestamp: 0,
            is_char,
            player: "MicRaving".to_string(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: None,
            tuning: None,
            path: String::new(),
        };
        let free_maps = ["coop_02_dark".to_string(), "questplace".to_string()];
        let rows = vec![
            row("000_Greyfell", r"Campaign\000_Greyfell", false),
            row("Skirmish_4", r"map\lanfreegame\Skirmish_4", false),
            row("Coop_02_dark", "(new character)", true),
            row("Questplace", "(new character)", true),
            row("AUTOSAVE", "(new character)", true),
            row("", "", false),
        ];
        let labels = |rows: Vec<sf_ui::SaveRow>| -> Vec<String> {
            rows.into_iter().map(|r| r.label).collect()
        };
        assert_eq!(
            labels(rows_of_root_list(rows.clone(), false, &free_maps)),
            ["000_Greyfell", "AUTOSAVE", ""],
            "the Coop and free-game map saves are no campaign rows"
        );
        assert_eq!(
            labels(rows_of_root_list(rows, true, &free_maps)),
            ["Coop_02_dark", "Questplace", "AUTOSAVE"],
            "the free game keeps the character saves, Coop rows included"
        );
        // A savegame's own map path is enough: the lanfreegame folder is the engine's
        // free-game map folder (0x00B91214), whatever the row is called.
        let savegame = row("anything", r"map\lanfreegame\Coop_02_dark.map", false);
        assert!(is_free_game_row(&savegame, &[]));
    }

    /// The map stems the campaign list judges a character save by are the folder's `.map` names,
    /// lower case (`Coop_02_dark.map` -> `coop_02_dark`); anything else in the folder is ignored.
    #[test]
    fn the_free_game_map_stems_are_the_folders_map_names() {
        let dir = scratch("unit-free-maps");
        touch(&dir.join("Coop_02_dark.map"));
        touch(&dir.join("Questplace.MAP"));
        touch(&dir.join("readme.txt"));
        assert_eq!(
            map_stems(&dir),
            ["coop_02_dark".to_string(), "questplace".to_string()]
        );
        assert!(map_stems(&dir.join("missing")).is_empty());
    }

    /// The free-game folder is found whatever the case of its two names (`Map\LanFreeGame`, an
    /// install that mixes case like `save\CHAR`): a case-sensitive lookup would find no maps and
    /// let the Coop character saves back into a campaign's list.
    #[test]
    fn the_free_game_folder_is_found_in_any_case() {
        let root = scratch("unit-free-maps-case");
        let folder = root.join("Map").join("LanFreeGame");
        touch(&folder.join("Coop_02_dark.map"));
        touch(&folder.join("QuestPlace.MAP"));
        assert_eq!(
            free_game_map_stems(std::slice::from_ref(&root)),
            ["coop_02_dark".to_string(), "questplace".to_string()]
        );
        // The first root with the folder answers; a root without one is passed over.
        let empty = scratch("unit-free-maps-none");
        assert_eq!(
            free_game_map_stems(&[empty, root]),
            ["coop_02_dark".to_string(), "questplace".to_string()]
        );
        assert!(free_game_map_stems(&[]).is_empty());
    }

    /// Without a `map\lanfreegame` folder (a stripped copy) the Coop saves stay out of a
    /// campaign's list by their family name; nothing silently rejoins it. A name of no known
    /// family has nothing to judge it by and stays.
    #[test]
    fn a_missing_free_game_folder_keeps_the_coop_rows_out() {
        let row = |label: &str, is_char: bool| sf_ui::SaveRow {
            label: label.to_string(),
            map: "(new character)".to_string(),
            level: 1,
            timestamp: 0,
            is_char,
            player: "MicRaving".to_string(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: None,
            tuning: None,
            path: String::new(),
        };
        let coop = row("Coop_17_light", true);
        let autosave = row("AUTOSAVE", true);
        assert!(is_free_game_row(&coop, &[]));
        assert!(!is_free_game_row(&autosave, &[]));
        let kept: Vec<String> = rows_of_root_list(vec![coop.clone(), autosave], false, &[])
            .into_iter()
            .map(|r| r.label)
            .collect();
        assert_eq!(kept, ["AUTOSAVE"]);
        assert_eq!(rows_of_root_list(vec![coop], true, &[]).len(), 1);
        // A savegame's path names the folder itself, so it needs no listing.
        let savegame = sf_ui::SaveRow {
            label: "Quicksave".into(),
            map: r"map\lanfreegame\Coop_02_dark.map".into(),
            is_char: false,
            path: String::new(),
            ..row("", false)
        };
        assert!(is_free_game_row(&savegame, &[]));
    }

    /// SAVE-01-65: the character save written beside a savegame is not a second row
    /// of the campaign's list; a character save with no savegame of its name stays.
    #[test]
    fn a_savegames_own_character_save_is_not_a_second_campaign_row() {
        let row = |player: &str, label: &str, is_char: bool| sf_ui::SaveRow {
            label: label.to_string(),
            map: r"map\campaign\000_Greyfell.map".to_string(),
            level: 3,
            timestamp: 0,
            is_char,
            player: player.to_string(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: None,
            tuning: None,
            path: String::new(),
        };
        let rows = vec![
            row("Grarg", "QUICKSAVE", false),
            row("Grarg", "QUICKSAVE", true),
            row("Grarg", "Old hero", true),
            row("Other", "QUICKSAVE", true),
        ];
        let kept: Vec<_> = rows_of_root_list(rows.clone(), false, &[])
            .into_iter()
            .map(|r| (r.player, r.label, r.is_char))
            .collect();
        assert_eq!(
            kept,
            [
                ("Grarg".into(), "QUICKSAVE".into(), false),
                ("Grarg".into(), "Old hero".into(), true),
                ("Other".into(), "QUICKSAVE".into(), true),
            ]
        );
        assert_eq!(rows_of_root_list(rows, true, &[]).len(), 3);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("save-r62")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    }

    #[test]
    fn deleting_a_hero_removes_his_games_and_character_in_our_folder_only() {
        let base = scratch("unit-delete");
        let own = base.join("own");
        let original = base.join("original");
        for f in [
            "Zed~a.sav",
            "zed~b.sav",
            "Other~a.sav",
            "campaign2/Zed~c.sav",
            "char/Zed~AUTOSAVE.sav",
        ] {
            touch(&own.join(f));
        }
        touch(&original.join("Zed~p.sav"));
        let dry = delete_hero(
            "Zed",
            &own,
            &[own.join("char")],
            std::slice::from_ref(&own),
            std::slice::from_ref(&original),
            std::slice::from_ref(&original),
            true,
        );
        assert_eq!(dry.removed.len(), 3, "a dry run reports");
        assert!(own.join("Zed~a.sav").is_file(), "and removes nothing");
        let done = delete_hero(
            "Zed",
            &own,
            &[own.join("char")],
            std::slice::from_ref(&own),
            std::slice::from_ref(&original),
            std::slice::from_ref(&original),
            false,
        );
        assert_eq!(done.removed.len(), 3);
        assert!(done.failed.is_empty());
        assert_eq!(done.protected, 1, "the original's folder is only counted");
        assert!(!own.join("Zed~a.sav").exists());
        assert!(!own.join("zed~b.sav").exists());
        assert!(!own.join("char/Zed~AUTOSAVE.sav").exists());
        // The add-on's folder is another list (the original deletes in one game type's folder),
        // another hero's saves stay, and nothing in the original's folder is touched.
        assert!(own.join("campaign2/Zed~c.sav").is_file());
        assert!(own.join("Other~a.sav").is_file());
        assert!(original.join("Zed~p.sav").is_file());
    }

    #[test]
    fn a_save_folder_pointed_into_a_protected_one_deletes_nothing() {
        let base = scratch("unit-delete-protected");
        let protected = base.join("Documents").join("SpellForce");
        touch(&protected.join("Zed~a.sav"));
        let own_inside = protected.join("mine");
        touch(&own_inside.join("Zed~b.sav"));
        let done = delete_hero(
            "Zed",
            &own_inside,
            &[],
            std::slice::from_ref(&own_inside),
            std::slice::from_ref(&protected),
            &[],
            false,
        );
        assert!(done.removed.is_empty());
        assert_eq!(done.protected, 1);
        assert!(own_inside.join("Zed~b.sav").is_file());
    }

    /// Make `link` a junction to `target` (Windows; no privilege needed) or a symbolic link
    /// (elsewhere). `false` when the platform refuses, and the test says it skipped.
    fn make_dir_link(link: &Path, target: &Path) -> bool {
        let target = std::path::absolute(target).unwrap_or_else(|_| target.to_path_buf());
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(&target)
                .output()
                .is_ok_and(|out| out.status.success())
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(&target, link).is_ok()
        }
    }

    /// Remove a directory link itself, never what it points at.
    fn remove_dir_link(link: &Path) {
        #[cfg(windows)]
        let _ = std::fs::remove_dir(link);
        #[cfg(not(windows))]
        let _ = std::fs::remove_file(link);
    }

    /// A link that leads back into the save root is neither followed nor repeated: the walk
    /// lists each save once and returns (it used to descend `loop/loop/...` until the platform
    /// refused the path).
    #[test]
    fn a_save_walk_does_not_repeat_a_link_loop() {
        let base = scratch("unit-walk-loop");
        let root = base.join("root");
        std::fs::create_dir_all(&root).unwrap();
        touch(&root.join("a.sav"));
        let link = root.join("loop");
        if !make_dir_link(&link, &root) {
            eprintln!("skipped: the platform refused a directory link");
            return;
        }
        let files = collect_sav_files_all(std::slice::from_ref(&root));
        assert_eq!(files, vec![root.join("a.sav")]);
        remove_dir_link(&link);
    }

    /// `same_or_inside` resolves a junction: a file under `own/link` that really lies in the
    /// protected folder is inside the protected one, not the own one.
    #[test]
    fn same_or_inside_resolves_a_link() {
        let base = scratch("unit-inside-link");
        let own = base.join("own");
        let protected = base.join("protected");
        std::fs::create_dir_all(&own).unwrap();
        touch(&protected.join("Zed~a.sav"));
        let link = own.join("link");
        if !make_dir_link(&link, &protected) {
            eprintln!("skipped: the platform refused a directory link");
            return;
        }
        let through = link.join("Zed~a.sav");
        assert!(same_or_inside(&through, &protected));
        assert!(!same_or_inside(&through, &own));
        remove_dir_link(&link);
    }

    /// A save folder reached through a junction into a protected one is counted and kept, not
    /// deleted (the path is lexically under `own` but really inside `protected`).
    #[test]
    fn deleting_a_hero_never_deletes_through_a_link_into_a_protected_folder() {
        let base = scratch("unit-delete-link");
        let own = base.join("own");
        let protected = base.join("Documents").join("SpellForce");
        std::fs::create_dir_all(&own).unwrap();
        touch(&protected.join("Zed~a.sav"));
        let char_dir = own.join("char");
        if !make_dir_link(&char_dir, &protected) {
            eprintln!("skipped: the platform refused a directory link");
            return;
        }
        let done = delete_hero(
            "Zed",
            &own,
            std::slice::from_ref(&char_dir),
            std::slice::from_ref(&own),
            std::slice::from_ref(&protected),
            &[],
            false,
        );
        assert!(done.removed.is_empty());
        assert_eq!(done.protected, 1);
        assert!(protected.join("Zed~a.sav").is_file(), "the save is kept");
        remove_dir_link(&char_dir);
    }

    /// A `*.sav` larger than the row cap is a damaged row, refused from its metadata: it is
    /// never read into memory whole.
    #[test]
    fn an_oversized_save_is_a_damaged_row_without_being_read() {
        let dir = scratch("unit-row-cap");
        let path = dir.join("Big~huge.sav");
        let len = MAX_SAVE_ROW_BYTES + 1;
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(len).unwrap();
        drop(file);
        let row = row_from_file(&path);
        assert_eq!(row.label, "Big~huge");
        let damaged = row.damaged.unwrap_or_default();
        assert!(
            damaged.contains(&len.to_string()),
            "the row names the file's length, not a parse of zeros: {damaged}"
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn names_follow_the_original() {
        assert_eq!(quicksave_name("Grarg"), "Grarg~QUICKSAVE.sav");
        assert_eq!(quicksave_name("a/b:c"), "abc~QUICKSAVE.sav");
        assert_eq!(quicksave_name(""), "OpenForce~QUICKSAVE.sav");
        assert_eq!(
            player_of(Path::new(r"x\Grarg~000_Greyfell levelup.sav")).as_deref(),
            Some("Grarg")
        );
        assert_eq!(player_of(Path::new("nosep.sav")), None);
    }

    /// The retail install's `save\CHAR` lists its characters (skips without the install).
    #[test]
    fn the_install_char_saves_are_listed() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.join("save").is_dir())
        else {
            eprintln!("skipped: no install");
            return;
        };
        let list = list_characters(&install, None);
        assert!(!list.is_empty(), "the install ships char saves");
        let first = list.iter().find(|e| e.name == "MicRaving").unwrap();
        assert!(first.level >= 1);
        assert_eq!(first.school, Some(2));
        assert!(first.stats.iter().all(|s| *s >= 25));
        assert!(!first.label.contains('~'));
    }

    /// A portable copy's characters come from `<exe>\saves\char` first: a char save there is
    /// listed even when the install folder is absent, and its row wins over the install's file of
    /// the same hero.
    #[test]
    fn the_portable_characters_are_listed_first() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        let Some(source) = find_char_dir(&install).and_then(|dir| {
            std::fs::read_dir(&dir)
                .ok()?
                .filter_map(|e| e.ok())
                .find_map(|e| {
                    let p = e.path();
                    p.extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("sav"))
                        .then_some(p)
                })
        }) else {
            eprintln!("skipped: no char save");
            return;
        };
        let root = std::env::temp_dir().join(format!("openforce-charport-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let portable = root.join("saves");
        std::fs::create_dir_all(portable.join("char")).unwrap();
        // Keep the hero name, rename the label: the portable copy's row must be the one shown.
        let hero = char_entry(&source).expect("a readable char save").name;
        let target = portable
            .join("char")
            .join(format!("{hero}~PORTABLECHAR.sav"));
        std::fs::copy(&source, &target).unwrap();
        let list = list_characters(Path::new("nowhere"), Some(&portable));
        let row = list
            .iter()
            .find(|e| e.name == hero)
            .expect("the portable character is listed without an install");
        assert_eq!(row.label, "PORTABLECHAR");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The base campaign's list leaves the add-ons' folders out; an add-on's list starts inside its own.
    #[test]
    fn a_campaigns_list_holds_its_own_saves_only() {
        let root = std::env::temp_dir().join(format!("openforce-campaigns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["", "CAMPAIGN2", "campaign3", "Hero/nested"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "a.sav",
            "CAMPAIGN2/b.sav",
            "campaign3/c.sav",
            "Hero/nested/d.sav",
        ] {
            std::fs::write(root.join(file), b"x").unwrap();
        }
        let names = |dir: PathBuf| -> Vec<String> {
            let mut v: Vec<String> = collect_sav_files_all(&[dir])
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        assert_eq!(names(root.clone()), ["a.sav", "d.sav"]);
        assert_eq!(names(root.join("CAMPAIGN2")), ["b.sav"]);
        assert_eq!(names(root.join("campaign3")), ["c.sav"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_maps_campaign_follows_its_folder() {
        assert_eq!(campaign_of_map(r"map\campaign2\P101_Mirraw_Thur.map"), 1);
        assert_eq!(
            campaign_of_map("map/campaign3/P201_Blackwater_Coast.map"),
            2
        );
        assert_eq!(campaign_of_map(r"map\campaign\000_Greyfell.map"), 0);
    }

    #[test]
    fn the_originals_folder_is_refused() {
        let install = Path::new("nowhere");
        let bad = Path::new(r"C:\Users\x\Documents\SpellForce\SAVE");
        assert!(check_save_dir(bad, install, None).is_err());
        let ok = Path::new(r"C:\Users\x\Documents\OpenForce\SAVE");
        assert!(check_save_dir(ok, install, None).is_ok());
    }

    /// A portable copy writes into `<exe>\saves`, which may lie inside the copy's own install
    /// folder (the drop-in case: the exe sits in the install root). The portable folder is the
    /// one exception to "never inside the install"; another folder in there stays refused.
    #[test]
    fn the_portable_folder_is_allowed_inside_the_install() {
        let root = std::env::temp_dir().join(format!("openforce-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("OpenForce");
        std::fs::create_dir_all(install.join("pak")).unwrap();
        let portable = install.join("saves");
        std::fs::create_dir_all(&portable).unwrap();
        assert!(check_save_dir(&portable, &install, Some(&portable)).is_ok());
        assert!(check_save_dir(&portable.join("campaign2"), &install, Some(&portable)).is_ok());
        // A folder inside the install that is not the portable one is still refused.
        let elsewhere = install.join("save");
        assert!(check_save_dir(&elsewhere, &install, Some(&portable)).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A folder inside the install is refused outright when it is not the portable one (game data
    /// is never a save folder), and the test proves it against a real install tree, not a name
    /// that cannot be canonicalised.
    #[test]
    fn a_save_folder_inside_the_install_is_refused() {
        let root =
            std::env::temp_dir().join(format!("openforce-installsave-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("OpenForce");
        std::fs::create_dir_all(install.join("pak")).unwrap();
        assert!(check_save_dir(&install.join("saves"), &install, None).is_err());
        assert!(check_save_dir(&install.join("my-saves"), &install, None).is_err());
        // A folder outside the install is fine.
        assert!(check_save_dir(&root.join("Saves"), &install, None).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The save root's order: `--save-dir`, the settings file's `Game.SaveDir`, the portable
    /// folder, then the per-user folder.
    #[test]
    fn the_save_root_follows_the_documented_order() {
        let explicit = Path::new(r"C:\explicit");
        let configured = Path::new(r"D:\from-config");
        let portable = Path::new(r"E:\copy\saves");
        let documents = Path::new(r"C:\Users\x\Documents\OpenForce\SAVE");
        assert_eq!(
            choose_save_root(
                Some(explicit),
                Some(configured),
                Some(portable),
                Some(documents)
            ),
            Some(explicit.to_path_buf())
        );
        assert_eq!(
            choose_save_root(None, Some(configured), Some(portable), Some(documents)),
            Some(configured.to_path_buf())
        );
        assert_eq!(
            choose_save_root(None, None, Some(portable), Some(documents)),
            Some(portable.to_path_buf())
        );
        assert_eq!(
            choose_save_root(None, None, None, Some(documents)),
            Some(documents.to_path_buf())
        );
        assert_eq!(choose_save_root(None, None, None, None), None);
    }

    #[test]
    fn the_save_list_keeps_the_folders_name_order_and_marks_a_damaged_file() {
        let dir = std::env::temp_dir().join(format!("openforce-savelist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // a valid OpenForce save (copy a retail map save if available) is not required here; build
        // the rows by writing damaged files whose names order the list (UI-01-64: the engine
        // appends the folder's `*.sav` in the order the directory returns them, no sort).
        std::fs::write(dir.join("Zeta~z.sav"), b"not a save").unwrap();
        std::fs::write(dir.join("Alpha~a.sav"), b"not a save").unwrap();
        std::fs::write(dir.join("Mike~m.sav"), b"not a save").unwrap();
        let rows = rows_from_dirs(std::slice::from_ref(&dir));
        assert_eq!(
            rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
            ["Alpha~a", "Mike~m", "Zeta~z"]
        );
        assert!(
            rows.iter().all(|r| r.damaged.is_some()),
            "damaged files are named refusals"
        );
        assert!(rows.iter().all(|r| !r.label.is_empty()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_list_built_again_reparses_only_the_files_that_changed() {
        let dir = std::env::temp_dir().join(format!("openforce-rowcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("Hero~old.sav");
        std::fs::write(&old, b"not a save").unwrap();
        let first = rows_from_dirs(std::slice::from_ref(&dir));
        assert_eq!(first.len(), 1);
        // The cache holds the old file's row: its damaged text is the one a parse gave.
        let key = row_cache()
            .lock()
            .unwrap()
            .get(&old)
            .map(|e| e.2.label.clone());
        assert_eq!(key.as_deref(), Some("Hero~old"));
        // A save written after is parsed; the old one is served from the cache.
        std::fs::write(dir.join("Hero~new.sav"), b"also not a save").unwrap();
        let second = rows_from_dirs(std::slice::from_ref(&dir));
        assert_eq!(second.len(), 2);
        // A file whose size changed is parsed again.
        std::fs::write(&old, b"a longer file than before").unwrap();
        let third = rows_from_dirs(std::slice::from_ref(&dir));
        let len = row_cache().lock().unwrap().get(&old).map(|e| e.0);
        assert_eq!(len, Some(25));
        assert_eq!(third.len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_retail_map_save_loads_into_a_world() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        let save = install
            .join("save")
            .join("campaign3")
            .join("MicRaving~AUTOSAVE.sav");
        if !save.is_file() {
            eprintln!("skipped: retail save missing");
            return;
        }
        let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
        let roots = vec![install.clone()];
        let loaded = load_save(&save, &catalogs, &roots).unwrap();
        assert!(loaded.world.figures().count() > 0);
        assert!(!loaded.session.map_path().is_empty());
    }

    #[test]
    fn a_save_row_carries_the_mods_it_was_played_with() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        let save = install
            .join("save")
            .join("campaign3")
            .join("MicRaving~AUTOSAVE.sav");
        if !save.is_file() {
            eprintln!("skipped: retail save missing");
            return;
        }
        // A retail save records no tuning; one played under a mod set does (`docs/MODS.md` 6.2).
        assert!(
            row_from_file(&save).tuning.is_none(),
            "a retail save records no mods"
        );
        let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
        let loaded = load_save(&save, &catalogs, std::slice::from_ref(&install)).unwrap();
        let mut world = loaded.world;
        let rules = sf_game::Rules {
            loot_reach: 12,
            ..sf_game::Rules::default()
        };
        world.apply_tuning(rules, vec!["balance".to_string()], String::new());
        let bytes = loaded.session.save(&world).unwrap();
        let dir = std::env::temp_dir().join(format!("openforce-modrow-{}", std::process::id()));
        let path = write_save(&dir, "Grarg~MODDED.sav", &bytes).unwrap();
        let tuning = row_from_file(&path)
            .tuning
            .expect("the row carries the save's tuning");
        assert_eq!(tuning.mods, ["balance"]);
        assert_eq!(tuning.rules_hash, rules.hash());
        // The list's warning: this save against a game on the shipped rules.
        let warning = sf_ui::mod_mismatch(Some(&tuning), None).expect("a mismatch is a warning");
        assert!(warning[0].contains("balance"), "{}", warning[0]);
        assert!(warning[1].contains("no mods"), "{}", warning[1]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// MOD-02-34: a save records the variant it was played in, and is refused in any other.
    #[test]
    fn a_save_of_one_variant_is_refused_in_another() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        let retail = install
            .join("save")
            .join("campaign3")
            .join("MicRaving~AUTOSAVE.sav");
        if !retail.is_file() {
            eprintln!("skipped: retail save missing");
            return;
        }
        let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
        let loaded = load_save(&retail, &catalogs, std::slice::from_ref(&install)).unwrap();
        let mut world = loaded.world;
        world.apply_tuning(
            sf_game::Rules::default(),
            vec![
                sf_mod::variant::save_marker("synthetic"),
                "balance".to_string(),
            ],
            "00ff".to_string(),
        );
        let bytes = loaded.session.save(&world).unwrap();
        let dir = std::env::temp_dir().join(format!("openforce-variant-{}", std::process::id()));
        let own = write_save(
            &dir.join("variants").join("synthetic"),
            "Grarg~V.sav",
            &bytes,
        )
        .unwrap();
        // Its own variant loads; another variant, and the original, refuse it.
        assert_eq!(variant_refusal_for(&own, Some("synthetic")), None);
        let other = variant_refusal_for(&own, Some("other")).expect("another variant refuses");
        assert!(
            other.contains("\"synthetic\"") && other.contains("\"other\""),
            "{other}"
        );
        let original = variant_refusal_for(&own, None).expect("the original refuses");
        assert!(original.contains("start that variant"), "{original}");
        // A retail save (no variant) is the original's: a variant refuses it, the original loads it.
        assert_eq!(variant_refusal_for(&retail, None), None);
        let in_variant = variant_refusal_for(&retail, Some("synthetic")).expect("refused");
        assert!(in_variant.contains("original game"), "{in_variant}");
        // The load path refuses it too, whatever brought the file (`--load`, a copied file).
        // The variant is this thread's alone (a process-wide pick leaked into the parallel
        // `a_save_row_carries_the_mods_it_was_played_with`, whose retail save was refused).
        let refused = {
            let _other = VariantForThisThread::set(Some("other"));
            load_save(&own, &catalogs, std::slice::from_ref(&install))
        };
        assert!(
            refused.is_err(),
            "the loader refuses a save of another variant"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_is_written_whole_into_a_made_folder() {
        let dir = std::env::temp_dir().join(format!("openforce-saves-{}", std::process::id()));
        let path = write_save(&dir.join("SAVE"), "P~QUICKSAVE.sav", b"abc").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        assert!(!dir.join("SAVE").join("P~QUICKSAVE.sav.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
