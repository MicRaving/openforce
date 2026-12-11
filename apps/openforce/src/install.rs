// SPDX-License-Identifier: GPL-3.0-or-later
//! Where this run's game files are: the install and OpenForce's own curated game folder.
//!
//! A shipped exe is a **drop-in**: copied into the player's `SpellForce Platinum` folder it must
//! work with no argument, no environment variable and no development path. That is one rule, so
//! it lives in one crate ([`sf_install`]) and this module applies it in the two places the game
//! needs it:
//!
//! * [`install`] - the installation, found beside the exe, in the settings file, in the
//!   installers' registry keys or in the Steam libraries (`docs/DECISIONS.md` D15);
//! * [`point_at_gamedata`] - the curated game folder the setup programme converted into
//!   (`textures/`, `textures_hd/`, `models_hd/`, `faces/`), pointed at once at boot through
//!   `OPENFORCE_GAMEDATA` when the player has not named one. Every consumer of the folder
//!   (`sf_assets::GamedataDir::resolve`, the renderer's curated textures and HD models, the
//!   faces and the migrated scripts) reads that variable, so one pointer serves them all.
//!
//! The environment variables stay the documented overrides (`SPELLFORCE_INSTALL`,
//! `OPENFORCE_GAMEDATA`, the corpus lanes' fixtures); nothing here *needs* them.

use std::path::{Path, PathBuf};

/// The install search for this run: `SPELLFORCE_INSTALL` when the caller set it (the
/// development override), otherwise the shipped order from beside the exe to the Steam
/// libraries. `config` names the settings file when the run was given one.
pub fn search(config: Option<PathBuf>) -> sf_install::Search {
    sf_install::Search {
        flag: None,
        env: std::env::var_os(sf_install::INSTALL_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        exe_dir: sf_install::exe_dir(),
        config: config.or_else(sf_install::default_config_path),
        steam: true,
        registry: true,
    }
}

/// The installation this run plays from: `flag` (`--install DIR`) first, then [`search`].
pub fn install(flag: Option<&str>, config: Option<PathBuf>) -> Option<sf_install::Found> {
    if let Some(flag) = flag {
        let root = PathBuf::from(flag);
        return Some(sf_install::Found {
            root,
            source: sf_install::Source::Flag,
        });
    }
    sf_install::locate(&search(config))
}

/// The words for a run that found no installation: where it looked and the ways to fix it,
/// each one a thing a player who double-clicked the exe can do (FEATURE-014). `config` is the
/// settings file the run read, `None` for the player's own.
pub fn not_found_message(config: Option<&Path>) -> String {
    let settings = config
        .map(Path::to_path_buf)
        .or_else(sf_install::default_config_path)
        .map_or_else(
            || format!("({})", sf_install::CONFIG_FILE),
            |p| p.display().to_string(),
        );
    let beside = sf_install::exe_dir().map_or_else(
        || "the folder of openforce.exe".to_string(),
        |d| d.display().to_string(),
    );
    format!(
        "No SpellForce Platinum installation was found (the game folder is the one that holds \
         the folder `pak`).\n\
         \n\
         It looked in: {beside} and its parent folder, the settings file {settings}, the Windows \
         registry entries of the retail installer, your Steam libraries and the usual GOG and \
         retail folders (GOG Galaxy\\Games, GOG Games, JoWooD).\n\
         \n\
         To fix it, do one of these:\n\
         - copy openforce.exe into your SpellForce Platinum folder and start it from there;\n\
         - or add the line   Game.Install = \"<your SpellForce Platinum folder>\"   to {settings};\n\
         - or start it with   --install \"<your SpellForce Platinum folder>\"."
    )
}

/// Refuse a start with no installation, with [`not_found_message`]: the same search the game's
/// own start uses (`shell::options_from`), made first so the player is told what to do.
/// `--install DIR` is taken as given, as it always was.
pub fn require(flag: Option<&str>, config: Option<&Path>) -> sf_render::R<()> {
    refuse_unless(
        install(flag, config.map(Path::to_path_buf)).as_ref(),
        config,
    )
}

/// [`require`] over an answer already found (the testable form).
fn refuse_unless(found: Option<&sf_install::Found>, config: Option<&Path>) -> sf_render::R<()> {
    match found {
        Some(_) => Ok(()),
        None => Err(sf_render::err(
            sf_render::ErrorKind::Schema,
            not_found_message(config),
        )),
    }
}

/// The setup programme a packaged copy (Flatpak, macOS bundle) hands its first start to: `Some`
/// when the exe stands in a package ([`sf_install::is_package_dir`]) that carries the setup and
/// none of the places the converted data can be in holds any (`SETUP-01-R26-pack29-1`). A package
/// has no folder to drop the exe into and no console for [`not_found_message`].
fn first_start_setup(exe: Option<&Path>, converted: &[PathBuf]) -> Option<PathBuf> {
    let exe = exe.filter(|dir| sf_install::is_package_dir(dir))?;
    if converted.iter().any(|dir| sf_install::holds_converted(dir)) {
        return None;
    }
    Some(exe.join(sf_install::program_file("openforce-setup"))).filter(|setup| setup.is_file())
}

/// On a start with no argument (a menu entry, a double click): when [`first_start_setup`] names
/// the setup, this process becomes it (Unix) or waits for it, and `true` is returned; `false`
/// goes on into the game, also when the setup could not be started.
pub fn lead_to_setup() -> bool {
    let exe = sf_install::exe_dir();
    if !exe.as_deref().is_some_and(sf_install::is_package_dir) {
        return false;
    }
    let found = install(None, None);
    let config = sf_install::default_config_path();
    let places = sf_install::gamedata_candidates(
        found.as_ref().map(|f| f.root.as_path()),
        exe.as_deref(),
        config.as_deref(),
    );
    let Some(setup) = first_start_setup(exe.as_deref(), &places) else {
        return false;
    };
    eprintln!(
        "spellforce: no converted game data yet: starting OpenForce Setup ({}). To play the \
         installation unconverted, start openforce with --install DIR",
        setup.display()
    );
    let mut command = std::process::Command::new(&setup);
    // `exec` keeps one process: a Flatpak sandbox and a macOS launch both follow it.
    #[cfg(unix)]
    let failed = std::os::unix::process::CommandExt::exec(&mut command);
    #[cfg(not(unix))]
    let failed = match command.status() {
        Ok(_) => return true,
        Err(e) => e,
    };
    eprintln!("spellforce: could not start {}: {failed}", setup.display());
    false
}

/// Point the curated-folder lookups at what exists, once, before anything opens art or a model:
/// the first of `OPENFORCE_GAMEDATA`, the settings file's `Game.Gamedata`, `<exe>/gamedata`,
/// `<install>/gamedata` and the player's cache. A variable the caller already set is left alone.
///
/// The call is made at boot, before the window's threads start, so the process-wide variable is
/// written once and only read afterwards.
pub fn point_at_gamedata(install: Option<&Path>, config: Option<&Path>) {
    // A unit test names the variable's value for its own thread (`tests::THREAD_GAMEDATA`): the
    // environment is the whole test process's, and a fixture path set there reached every
    // parallel test's game-folder lookup (flake48).
    #[cfg(test)]
    let named_by_test = tests::THREAD_GAMEDATA.with(|d| d.borrow().clone());
    #[cfg(not(test))]
    let named_by_test: Option<std::ffi::OsString> = None;
    if let Some(named) = named_by_test
        .or_else(|| std::env::var_os(sf_install::GAMEDATA_ENV))
        .filter(|v| !v.is_empty())
    {
        note_figure_segments(Path::new(&named), install);
        return;
    }
    // `--config` names another settings file; without it the player's own is the one that may
    // record `Game.Gamedata`.
    let config = config
        .map(|p| p.to_path_buf())
        .or_else(sf_install::default_config_path);
    let exe = sf_install::exe_dir();
    if let Some(dir) = sf_install::gamedata(install, exe.as_deref(), config.as_deref()) {
        std::env::set_var(sf_install::GAMEDATA_ENV, &dir);
        eprintln!("spellforce: curated game folder: {}", dir.display());
        if let Some(note) = stale_conversion_note(&dir) {
            eprintln!("spellforce: {note}");
        }
        if let Some(note) = old_ground_plan_note(&dir) {
            eprintln!("spellforce: {note}");
        }
        note_figure_segments(&dir, install);
    }
}

/// Tell the settings screen what the game folder's HD figures are (O5-42, ASSETS-03-18): for the
/// base set what the setup's record says, and when it says nothing (a downloaded pack carries no
/// stamp), what the files themselves are, measured against the install's meshes; and 4 when the
/// folder also holds the second, 4-segment set.
fn note_figure_segments(gamedata: &Path, install: Option<&Path>) {
    let mut paks = None;
    let mut measure = |set: &str| -> Option<u32> {
        // Mounting the install's paks is only worth it when there is a set to measure.
        let names = hd_figure_names(gamedata, set);
        if names.is_empty() {
            return None;
        }
        if paks.is_none() {
            paks = Some(crate::play::mount_base_paks(install?).ok()?);
        }
        let paks = paks.as_ref()?;
        let started = std::time::Instant::now();
        let measured =
            measured_figure_segments(gamedata, set, &names, |path| paks.read_virtual(path).ok());
        if let Some(n) = measured {
            eprintln!(
                "spellforce: HD figures ({set}): {n} segments per edge (measured from the files \
                 in {} ms)",
                started.elapsed().as_millis()
            );
        }
        measured
    };
    let mut installed = Vec::new();
    installed.extend(installed_figure_segments(gamedata).or_else(|| measure(sf_meshhd::BASE_SET)));
    // The second set says 4 by being there; with the install at hand its files are asked too.
    if !hd_figure_names(gamedata, sf_meshhd::EXTREME_SET).is_empty() {
        installed.push(measure(sf_meshhd::EXTREME_SET).unwrap_or(sf_meshhd::FIGURE_SEGMENTS_HIGH));
    }
    sf_ui::options_levels::set_installed_figure_segments(&installed);
}

/// How many figure files a measurement reads: spread over the names, so one odd model or one
/// leftover of an older conversion does not decide.
const FIGURE_SAMPLES: usize = 9;

/// The stems of the HD figures the game folder serves of `set` (`models_hd` or
/// `models_hd_extreme`), loose or packed.
fn hd_figure_names(gamedata: &Path, set: &str) -> Vec<String> {
    let stem_of = |file: &str| {
        let lower = file.to_ascii_lowercase();
        lower
            .strip_suffix(".glb")
            .filter(|stem| sf_meshhd::Category::of_name(stem) == sf_meshhd::Category::Figure)
            .map(str::to_string)
    };
    let mut names = std::collections::BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(gamedata.join(set)) {
        names.extend(
            entries
                .flatten()
                .filter_map(|e| stem_of(&e.file_name().to_string_lossy())),
        );
    }
    if let Ok(pack) = sf_pack::Archive::open(gamedata.join(format!("{set}.ofpak"))) {
        let prefix = format!("{set}/");
        names.extend(
            pack.entries()
                .iter()
                .filter_map(|e| e.name.strip_prefix(&prefix).and_then(stem_of)),
        );
    }
    names.into_iter().collect()
}

/// The segments per source edge the HD figures of `gamedata` were refined at: each source triangle
/// became `segments * segments` of them, so the count is read back from the triangle ratio of the
/// HD file to the mesh it was made from (`source` reads the install's files). The majority of a
/// few samples; `None` when nothing could be compared.
fn measured_figure_segments(
    gamedata: &Path,
    set: &str,
    names: &[String],
    source: impl Fn(&str) -> Option<Vec<u8>>,
) -> Option<u32> {
    let pack = sf_pack::Archive::open(gamedata.join(format!("{set}.ofpak"))).ok();
    let step = (names.len() / FIGURE_SAMPLES).max(1);
    let mut votes = std::collections::BTreeMap::<u32, usize>::new();
    for stem in names.iter().step_by(step).take(FIGURE_SAMPLES) {
        let file = format!("{stem}.glb");
        // The loose folder wins over the pack, as the renderer reads it.
        let hd = std::fs::read(gamedata.join(set).join(&file))
            .ok()
            .or_else(|| pack.as_ref()?.read(&format!("{set}/{file}")).ok())
            .and_then(|bytes| sf_assets::gltf::read_glb(&bytes).ok());
        // The converter's own source order: a skinned part's mesh lives under `skinning/b20`.
        let mesh = source(&format!("skinning/b20/{stem}.msb"))
            .or_else(|| source(&format!("mesh/{stem}.msb")))
            .and_then(|bytes| sf_assets::msb::MsbDocument::parse(&bytes).ok());
        let (Some(hd), Some(mesh)) = (hd, mesh) else {
            continue;
        };
        let refined: usize = hd.submeshes.iter().map(|sm| sm.indices.len() / 3).sum();
        let plain = mesh.triangle_count();
        if plain == 0 {
            continue;
        }
        let segments = (refined as f64 / plain as f64).sqrt().round() as u32;
        let known = sf_meshhd::FIGURE_SEGMENTS_DEFAULT..=sf_meshhd::FIGURE_SEGMENTS_HIGH;
        if known.contains(&segments) {
            *votes.entry(segments).or_default() += 1;
        }
    }
    votes.into_iter().max_by_key(|(_, n)| *n).map(|(s, _)| s)
}

/// The setup programme's own record in the game folder (`apps/openforce-setup/src/manifest.rs`).
const SETUP_MANIFEST: &str = "openforce-setup.json";

/// The folders this run reads its game files from: the install and, for `data/` and `script/`,
/// the original installation the setup's record names (`sf_install::game_files`, SETUP-01-1). One
/// line says which layout is in effect, and one warning says when the recorded original can no
/// longer serve a folder the install does not carry - a re-run of the setup restores the copy.
pub fn game_files(install: &Path) -> sf_install::GameFiles {
    let files = sf_install::game_files(install);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        let shared: Vec<&str> = sf_install::SHARED_DIRS
            .into_iter()
            .filter(|name| files.reads_original(name))
            .collect();
        if let Some(original) = files.original().filter(|_| !shared.is_empty()) {
            eprintln!(
                "spellforce: game files: {} read from {} (the setup's record)",
                shared
                    .iter()
                    .map(|name| format!("{name}/"))
                    .collect::<Vec<_>>()
                    .join(" and "),
                original.display()
            );
        }
        // The record names an original but neither it nor the install can serve a folder: the
        // start would otherwise fail on a missing GameData.cff with no reason given.
        for name in sf_install::SHARED_DIRS {
            if files.original().is_some()
                && !files.reads_original(name)
                && !files.install().join(name).is_dir()
            {
                eprintln!(
                    "spellforce: warning: no {name}/ in {} and the original the setup's record \
                     names ({}) cannot serve it; install the original again and re-run \
                     openforce-setup",
                    files.install().display(),
                    files.original().unwrap_or(Path::new("none")).display()
                );
            }
        }
    });
    files
}

/// Where `GameData.cff` and the other tables of this run are read from (`data/` of the install,
/// or of the original the setup's record names).
pub fn data_dir(install: &Path) -> PathBuf {
    game_files(install).data()
}

/// Where the official scripts of this run are read from (`script/` of the install or the
/// original).
pub fn script_dir(install: &Path) -> PathBuf {
    game_files(install).script()
}

/// The segments per source edge the setup converted the HD figures at (O5-42): the number after
/// "figure_segments" in the models stage's recorded settings. A record without it (converted
/// before the setting existed), or no manifest, says nothing: the settings screen then shows no
/// note.
pub fn installed_figure_segments(gamedata: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(gamedata.join(SETUP_MANIFEST)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let stage = value.get("stages")?.get("models_hd")?;
    let settings = stage.get("settings")?.as_str()?;
    settings
        .split_whitespace()
        .skip_while(|w| *w != "figure_segments")
        .nth(1)?
        .parse()
        .ok()
}

/// One line naming the converted stages whose recorded converter version is older than the one
/// this build ships, or `None` when they are current - or the folder was not converted by the
/// setup at all (no manifest). The two stages whose shipped version is a constant this build
/// links are compared: `textures` (`texfmt-N ...`) and `models_hd` (`sf-meshhd N`). The sound and
/// cutscene stages carry no comparable version (the setup re-checks them by source mtime/hash),
/// so they are left to the setup.
fn stale_conversion_note(gamedata: &Path) -> Option<String> {
    let text = std::fs::read_to_string(gamedata.join(SETUP_MANIFEST)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let stages = value.get("stages")?.as_object()?;
    let shipped: [(&str, &str); 2] = [
        ("textures", sf_assets::curated_textures::CONVERTER_TOOL),
        ("models_hd", sf_meshhd::TOOL_VERSION),
    ];
    let stale: Vec<&str> = shipped
        .into_iter()
        .filter(|(stage, current)| {
            stages
                .get(*stage)
                .and_then(|record| record.get("tool"))
                .and_then(|tool| tool.as_str())
                .is_some_and(|tool| tool != *current)
        })
        .map(|(stage, _)| stage)
        .collect();
    if stale.is_empty() {
        return None;
    }
    Some(format!(
        "the converted game folder is stale ({}); re-run openforce-setup to refresh it - the \
         converter would write different output",
        stale.join(", ")
    ))
}

/// One line when the game folder's `textures_hd` was built by the **old ground plan** (ASSETS-02-7):
/// its ground textures are 4x upscales of the far chart's 64 px thumbnails, not of the `.dds` the
/// near ground draws, so the ground is soft. `None` when the folder is current, absent, or its
/// grounds cannot be judged (the install serves no `.dds`).
///
/// The reading is the one rule the setup and the converter share
/// ([`sf_assets::curated_textures::grounds_from_levels_only`]): a ground the install ships a
/// `.dds` for that the folder serves only as `<ground>_l<N>.ktx2`. The folder's own record's
/// source plan is not read here - a pack a player placed carries none, and the stems are what the
/// renderer actually gets. One line, no dialog: the setup's HD stage converts the grounds again.
fn old_ground_plan_note(gamedata: &Path) -> Option<String> {
    // A cheap gate first: no HD folder and no HD pack, nothing to say (and no pack to open).
    let hd_pack = gamedata.join(format!("textures_hd.{}", sf_pack::PACK_EXTENSION));
    if !gamedata.join("textures_hd").is_dir() && !hd_pack.is_file() {
        return None;
    }
    let dir = sf_assets::GamedataDir::at(gamedata.to_path_buf());
    let hd = sf_assets::curated_textures::stems_in_sources(&dir.sources(), "textures_hd");
    if hd.is_empty() {
        return None;
    }
    // The ground stems the install ships a `.dds` for. The game reads the converted folder, not
    // the original, so the shapes are taken from the folder's own `textures/` listing: the
    // converter writes one file per install texture, and a ground's `.dds` is among them. A
    // folder whose converted set is absent falls back to the install's tree.
    let dds: Vec<String> = ground_dds_of(gamedata);
    if dds.is_empty() {
        return None;
    }
    let old =
        sf_assets::curated_textures::grounds_from_levels_only(&hd, dds.iter().map(String::as_str));
    if old.is_empty() {
        return None;
    }
    Some(format!(
        "the HD ground textures are from the old plan ({} ground(s) upscaled from the far chart's \
         thumbnails, e.g. {}); re-run openforce-setup - it rebuilds them from the grounds' own \
         .dds",
        old.len(),
        old.first().map(String::as_str).unwrap_or("")
    ))
}

/// The ground stems the game folder's install ships a `.dds` for (`texture/landscape_<n>_<kind>.dds`).
/// The converted `textures/` listing names one file per install texture, so it answers without
/// walking the original's tree; an install with no converted set is asked through its own mount.
fn ground_dds_of(gamedata: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let sources = sf_assets::GamedataDir::at(gamedata.to_path_buf()).sources();
    for name in sources.names_under("textures/") {
        let Some(file) = name.strip_prefix("textures/") else {
            continue;
        };
        let Some(stem) = file.strip_suffix(".ktx2") else {
            continue;
        };
        if sf_assets::curated_textures::is_ground_stem(stem)
            && !sf_assets::curated_textures::is_terrain_level_stem(stem)
        {
            out.push(stem.to_string());
        }
    }
    if !out.is_empty() {
        out.sort();
        out.dedup();
        return out;
    }
    // No converted tier: the install's own tree (`data/` of the install, the original's if the
    // setup recorded one) names the grounds.
    let mut vfs = sf_io::vfs::Vfs::new();
    if sf_assets::gamedata::mount_install_base(&mut vfs, gamedata, "").is_err() {
        return out;
    }
    for key in vfs.keys() {
        let Some(file) = key.strip_prefix("texture/") else {
            continue;
        };
        if file.contains('/') || !file.ends_with(".dds") {
            continue;
        }
        let stem = sf_assets::curated_textures::texture_stem(file);
        if sf_assets::curated_textures::is_ground_stem(&stem) {
            out.push(stem);
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    thread_local! {
        /// The `OPENFORCE_GAMEDATA` value this thread's `point_at_gamedata` sees ahead of the
        /// environment (`None`: the environment's).
        pub(super) static THREAD_GAMEDATA: std::cell::RefCell<Option<std::ffi::OsString>> =
            const { std::cell::RefCell::new(None) };
    }

    #[test]
    fn a_named_flag_wins_over_every_search() {
        let found = install(Some("C:/nowhere"), None);
        let found = found.expect("a flag is taken as given");
        assert_eq!(found.source, sf_install::Source::Flag);
        assert_eq!(found.root, PathBuf::from("C:/nowhere"));
    }

    /// FEATURE-014: with no installation anywhere the message says where it looked and gives three
    /// fixes, one of which names the settings file and its key.
    #[test]
    fn a_missing_install_names_the_places_and_the_fixes() {
        let config = PathBuf::from("C:/Games/OpenForce/openforce.cfg");
        let text = not_found_message(Some(&config));
        assert!(
            text.contains("No SpellForce Platinum installation was found"),
            "{text}"
        );
        assert!(text.contains("`pak`"), "{text}");
        assert!(
            text.contains("copy openforce.exe into your SpellForce Platinum folder"),
            "{text}"
        );
        assert!(text.contains("Game.Install"), "{text}");
        assert!(
            text.contains("C:/Games/OpenForce/openforce.cfg")
                || text.contains("C:\\Games\\OpenForce\\openforce.cfg"),
            "{text}"
        );
        assert!(text.contains("--install"), "{text}");
        assert!(text.contains("Steam") && text.contains("GOG"), "{text}");
    }

    /// A run given an install by `--install` is never refused here; a search that found nothing
    /// is refused with the message (the failing branch, whatever this machine has installed).
    #[test]
    fn an_explicit_install_passes_the_check_and_a_search_that_found_nothing_fails_it() {
        assert!(require(Some("C:/nowhere"), None).is_ok());
        assert!(refuse_unless(None, None).is_err_and(|e| e
            .to_string()
            .contains("No SpellForce Platinum installation was found")));
        let found = sf_install::Found {
            root: PathBuf::from("C:/Game"),
            source: sf_install::Source::Common,
        };
        assert!(refuse_unless(Some(&found), None).is_ok());
    }

    /// SETUP-01-1: the game reads `data/` and `script/` from the original the setup's record
    /// names, an install's own copy wins, and a recorded original that is gone leaves the copy
    /// (the install's own folder) as the answer.
    #[test]
    fn the_game_reads_data_and_script_from_the_recorded_original_and_falls_back() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "of-install-shared-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("OpenForce");
        let original = root.join("SpellForce Platinum");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join(sf_install::BASE_PACK), b"OFPACK").unwrap();
        std::fs::create_dir_all(original.join("data")).unwrap();
        std::fs::create_dir_all(original.join("script/p63")).unwrap();
        std::fs::write(original.join("data/GameData.cff"), b"cff").unwrap();
        std::fs::write(original.join("script/p63/n1.lua"), b"x = 1").unwrap();
        let record = format!(
            r#"{{"format":1,"setup_version":"test","install":"{}"}}"#,
            original.display().to_string().replace('\\', "\\\\")
        );
        std::fs::write(install.join(sf_install::SETUP_RECORD), record).unwrap();
        assert_eq!(data_dir(&install), original.join("data"));
        assert_eq!(script_dir(&install), original.join("script"));

        // The install's own copy of `data/` wins (an older install keeps its files); the script
        // is still read from the original.
        std::fs::create_dir_all(install.join("data")).unwrap();
        std::fs::write(install.join("data/GameData.cff"), b"copy").unwrap();
        assert_eq!(data_dir(&install), install.join("data"));
        assert_eq!(script_dir(&install), original.join("script"));

        // The original is gone: the copy stays, and a folder the install does not carry falls
        // back to the install's own path (the caller reports it).
        std::fs::remove_dir_all(&original).unwrap();
        assert_eq!(data_dir(&install), install.join("data"));
        assert_eq!(script_dir(&install), install.join("script"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// SETUP-01-R26-pack29-1: a packaged copy with nothing converted hands its first start to the
    /// setup it carries; converted data, or a copy that is no package, plays as before.
    #[test]
    fn a_packaged_first_start_without_converted_data_goes_to_the_setup() {
        let root = std::env::temp_dir().join(format!("of-install-first-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join("OpenForce.app/Contents/MacOS");
        let plain = root.join("folder");
        let data = root.join("gamedata");
        for dir in [&exe, &plain, &data] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let setup = sf_install::program_file("openforce-setup");
        std::fs::write(plain.join(&setup), b"x").unwrap();
        let places = vec![data.clone()];
        assert_eq!(
            first_start_setup(Some(&exe), &places),
            None,
            "no setup carried"
        );
        std::fs::write(exe.join(&setup), b"x").unwrap();
        assert_eq!(
            first_start_setup(Some(&exe), &places),
            Some(exe.join(&setup))
        );
        assert_eq!(first_start_setup(Some(&plain), &places), None);
        std::fs::write(data.join(SETUP_MANIFEST), b"{}").unwrap();
        assert_eq!(first_start_setup(Some(&exe), &places), None, "converted");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_gamedata_pointer_is_never_written_twice() {
        // A value the caller set stands: the boot hook skips it (the fixtures' switch). The value
        // is named for this thread alone (`THREAD_GAMEDATA`): set in the environment, the fixture
        // path reached every parallel test's game-folder lookup.
        let before = std::env::var_os(sf_install::GAMEDATA_ENV);
        THREAD_GAMEDATA.with(|d| *d.borrow_mut() = Some("C:/fixture/gamedata".into()));
        point_at_gamedata(None, None);
        THREAD_GAMEDATA.with(|d| *d.borrow_mut() = None);
        assert_eq!(
            std::env::var_os(sf_install::GAMEDATA_ENV),
            before,
            "the hook wrote the variable over a value the caller set"
        );
    }

    #[test]
    fn the_converted_figure_detail_is_read_from_the_setup_record() {
        let root = std::env::temp_dir().join(format!("of-install-fig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let record = |settings: &str| {
            format!(
                r#"{{"format":1,"stages":{{"models_hd":{{"tool":"sf-meshhd 10","settings":"{settings}"}}}}}}"#
            )
        };
        let read = |settings: &str| {
            std::fs::write(root.join(SETUP_MANIFEST), record(settings)).unwrap();
            installed_figure_segments(&root)
        };
        assert_eq!(read("building+nature+figure figure_segments 3"), Some(3));
        assert_eq!(read("building+nature+figure figure_segments 4"), Some(4));
        assert_eq!(
            read("building+nature+figure"),
            None,
            "an older record says nothing"
        );
        assert_eq!(installed_figure_segments(&root.join("absent")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A downloaded pack says nothing about its figures: the segments are read back from the
    /// refined files against the install's own meshes. Skips without `SPELLFORCE_CORPUS`.
    #[test]
    fn an_unstamped_set_of_figures_is_measured() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let corpus = PathBuf::from(corpus);
        let stems = [
            "figure_animal_bear_black",
            "figure_animal_deer_old",
            "figure_animal_cattle",
        ];
        let source = |path: &str| std::fs::read(corpus.join(path)).ok();
        for wanted in [3u32, 4] {
            let root = std::env::temp_dir().join(format!(
                "of-install-measure-{wanted}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("models_hd")).unwrap();
            let mut writer = sf_pack::PackWriter::new();
            for stem in stems {
                let bytes = source(&format!("skinning/b20/{stem}.msb"))
                    .or_else(|| source(&format!("mesh/{stem}.msb")))
                    .unwrap();
                let msb = sf_assets::msb::MsbDocument::parse(&bytes).unwrap();
                let opts = sf_meshhd::HdOptions {
                    figure_segments: Some(wanted),
                    ..sf_meshhd::HdOptions::default()
                };
                let (hd, _) =
                    sf_meshhd::build(&msb, None, None, sf_meshhd::Category::Figure, &opts);
                writer.add(sf_pack::EntryInput::new(
                    format!("models_hd/{stem}.glb"),
                    sf_assets::gltf::write_glb(&hd),
                ));
            }
            std::fs::write(root.join("models_hd.ofpak"), writer.finish().unwrap()).unwrap();
            let names = hd_figure_names(&root, "models_hd");
            assert_eq!(names.len(), stems.len());
            assert_eq!(
                measured_figure_segments(&root, "models_hd", &names, source),
                Some(wanted)
            );
            // Without the source meshes nothing is claimed.
            assert_eq!(
                measured_figure_segments(&root, "models_hd", &names, |_| None),
                None
            );
            // ASSETS-03-18: the second set is looked for under its own name.
            assert!(hd_figure_names(&root, sf_meshhd::EXTREME_SET).is_empty());
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_stale_conversion_names_the_stage() {
        let root = std::env::temp_dir().join(format!("of-install-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // A folder the setup converted with an older texture tool: the textures stage is stale,
        // the models stage is current.
        let text = format!(
            r#"{{"format":1,"stages":{{"textures":{{"tool":"texfmt-0 old"}},"models_hd":{{"tool":"{}"}}}}}}"#,
            sf_meshhd::TOOL_VERSION
        );
        std::fs::write(root.join(SETUP_MANIFEST), text).unwrap();
        let note = stale_conversion_note(&root).expect("the stale textures stage is named");
        assert!(note.contains("textures"), "{note}");
        assert!(!note.contains("models_hd"), "{note}");
        // A folder with no setup manifest (never converted by the setup) says nothing.
        assert!(stale_conversion_note(&root.join("absent")).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ASSETS-02-7: an old-plan HD pack is named in one line, and a folder whose grounds were
    /// rebuilt says nothing. The read is the shared rule, so the game names exactly the grounds
    /// the setup converts again.
    #[test]
    fn an_old_ground_plan_is_named_in_one_line() {
        let root = std::env::temp_dir().join(format!("of-install-grounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("textures_hd")).unwrap();
        std::fs::create_dir_all(root.join("textures")).unwrap();
        // The converted tier names the grounds' pictures (one file per install texture).
        for stem in [
            "textures/landscape_island_005_grass.ktx2",
            "textures/landscape_island_008_rock.ktx2",
        ] {
            std::fs::write(root.join(stem), b"ktx2").unwrap();
        }
        // The old plan's HD folder: each ground only as its chart level.
        for stem in [
            "textures_hd/landscape_island_005_grass_l8.ktx2",
            "textures_hd/landscape_island_008_rock_l8.ktx2",
        ] {
            std::fs::write(root.join(stem), b"ktx2").unwrap();
        }
        let note = old_ground_plan_note(&root).expect("the old plan is named");
        assert!(note.contains("2 ground(s)"), "{note}");
        assert!(note.contains("openforce-setup"), "{note}");
        assert!(note.contains("landscape_island_005_grass"), "{note}");
        // The grounds rebuilt from their own `.dds`: nothing to say.
        std::fs::write(
            root.join("textures_hd/landscape_island_005_grass.ktx2"),
            b"ktx2",
        )
        .unwrap();
        std::fs::write(
            root.join("textures_hd/landscape_island_008_rock.ktx2"),
            b"ktx2",
        )
        .unwrap();
        assert!(old_ground_plan_note(&root).is_none());
        // No HD folder, or no converted tier to name the grounds by: nothing to say.
        let _ = std::fs::remove_dir_all(root.join("textures_hd"));
        assert!(old_ground_plan_note(&root).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
