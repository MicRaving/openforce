// SPDX-License-Identifier: GPL-3.0-or-later
//! The asset/licence gate (`AGENTS.md`, rules "Licence" and "Never commit game data", `docs/PARITY.md` B.5).
//!
//! Zero tolerance for game data and binaries in the repository: the corpora are referenced
//! by path and hash, never copied. The only permitted non-text files are small, original,
//! **registered** test fixtures under a `fixtures/` directory, listed in `docs/ASSETS.md`, and the
//! extra recordings of `assets/audio_extra/sound/`, each pinned by its SHA-256 ([`RECORDING_SUMS`]).
//! Our own files of a kind that could as well be the game's or a stranger's ([`PINNED_EXTENSIONS`])
//! need both: a row in `docs/ASSETS.md` and their hash in [`OWN_SUMS`].

use std::path::Path;

/// Files that are game data or third-party binaries: never in the repo.
const DENY_EXTENSIONS: &[&str] = &[
    "pak", "cff", "sav", "map", "msb", "msh", "bob", "bor", "bsi", "des", "atm", "bin", "set",
    "dds", "tga", "bik", "mp3", "wav", "exe", "dll", "asi", "pdb", "obj", "dat", "lua", "fbx",
    "mss", "a3d",
];

/// Permitted fixture extensions when the file is small and registered.
const FIXTURE_EXTENSIONS: &[&str] = &[
    "chunk", "json", "jsonl", "txt", "md", "bin", "sample", "h264",
];

/// The folder of the extra recordings the setup ships (CC0 / CC BY, `tools/sounds/sources.json`),
/// the only place a `.wav` may lie.
const RECORDINGS_DIR: &str = "assets/audio_extra/sound/";
/// The checksums `tools/sounds/build_pack.py` wrote with them: `<sha256>  <name>.wav` lines.
const RECORDING_SUMS: &str = "tools/sounds/SHA256SUMS";

/// Whether `rel` is one of the shipped recordings, byte for byte. A sound of the game put into
/// that folder has no line, and a changed file has the wrong one.
fn is_pinned_recording(base: &Path, rel: &str, path: &Path) -> bool {
    let Some(name) = rel.strip_prefix(RECORDINGS_DIR) else {
        return false;
    };
    let (Ok(sums), Ok(bytes)) = (
        std::fs::read_to_string(base.join(RECORDING_SUMS)),
        std::fs::read(path),
    ) else {
        return false;
    };
    let line = format!("{}  {name}", sf_modrepo::text::sha256_hex(&bytes));
    bytes.len() as u64 <= MAX_FILE_BYTES && sums.lines().any(|l| l == line)
}

/// Kinds our own work shares with game data or other people's mods. Such a file passes, in a
/// `fixtures/` folder or elsewhere, only at a registered path and with the pinned hash.
const PINNED_EXTENSIONS: &[&str] = &["lua", "ofpak", "sfedit", "orig", "sha256"];
/// Their checksums: `<sha256>  <path>` lines. A text is hashed with LF line ends, so that a
/// checkout with CRLF has the same hash. Add a line only after reading the file.
const OWN_SUMS: &str = "xtask/own-files.sums";

/// Why the file `rel` of a pinned kind is refused, `None` when it is registered and pinned.
fn own_file_problem(base: &Path, rel: &str, path: &Path, registered: &[String]) -> Option<String> {
    if !registered.iter().any(|r| r == rel) {
        return Some("own file is not registered in docs/ASSETS.md".to_string());
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) if bytes.len() as u64 <= MAX_FILE_BYTES => bytes,
        Ok(_) => return Some("file is over the 1 MiB committed-file limit".to_string()),
        Err(e) => return Some(format!("cannot be read: {e}")),
    };
    let line = format!("{}  {rel}", own_file_hash(&bytes));
    let sums = std::fs::read_to_string(base.join(OWN_SUMS)).unwrap_or_default();
    (!sums.lines().any(|l| l == line)).then(|| {
        format!(
            "not pinned: if it is our own work and holds no game data, {OWN_SUMS} needs `{line}`"
        )
    })
}

fn own_file_hash(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) if !bytes.contains(&0) => {
            sf_modrepo::text::sha256_hex(text.replace("\r\n", "\n").as_bytes())
        }
        _ => sf_modrepo::text::sha256_hex(bytes),
    }
}

/// Files above this size are refused regardless of extension.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug)]
pub struct Violation {
    pub path: String,
    pub why: String,
}

/// The registered fixture list from `docs/ASSETS.md` (relative paths, forward slashes).
pub fn registered_fixtures(assets_md: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in assets_md.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('|') {
            let cols: Vec<&str> = rest.split('|').map(|c| c.trim()).collect();
            if cols.len() >= 3 {
                let candidate = cols.first().copied().unwrap_or("");
                let rest = cols.get(1).copied().unwrap_or("");
                // Only rows whose second column is a file kind are asset rows.
                if !rest.is_empty() && candidate.contains('.') && !candidate.contains(' ') {
                    out.push(candidate.to_string());
                }
            }
        }
    }
    out
}

/// Scan a tree. `base` is the workspace root containing `docs/ASSETS.md`.
pub fn scan_path(base: &Path) -> Vec<Violation> {
    let assets_path = base.join("docs").join("ASSETS.md");
    let registered = std::fs::read_to_string(&assets_path)
        .map(|t| registered_fixtures(&t))
        .unwrap_or_default();
    let mut out = Vec::new();
    walk(base, base, &registered, &mut out, 0);
    out
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.why)
    }
}

fn is_fixture_path(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "fixtures")
}

fn walk(base: &Path, dir: &Path, registered: &[String], out: &mut Vec<Violation>, depth: usize) {
    if depth > 10 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // `.openforce-runs` is a **gitignored run directory** (`cargo xtask rundirs`): it holds
            // derived captures of the game's own data (a `.wav` capture IS the game's audio
            // rendered), and nothing in it is ever committed. Scanning it would make `ci` fail
            // for any audio capture, which is the gate over-reaching rather than a defect in the
            // capture. What would be committed is what this gate is about.
            if name == ".git"
                || name == "target"
                // Per-agent build folders (`CARGO_TARGET_DIR=target-<lane>`).
                || name.starts_with("target-")
                || name == "node_modules"
                || name == ".openforce-runs"
                // Agent worktrees (gitignored): full checkouts with their own build folders.
                || name == ".claude"
                // The owner's reference screenshots (gitignored, never committed).
                || name == "Screenshots"
                // The owner's local mods (an SFSF checkout with its IDE caches; gitignored).
                || (depth == 0 && name == "mods")
            {
                continue;
            }
            walk(base, &path, registered, out, depth.saturating_add(1));
        } else if ft.is_file() {
            let rel = path
                .strip_prefix(base)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| path.to_string_lossy().into_owned());
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if PINNED_EXTENSIONS.contains(&ext.as_str()) {
                if let Some(why) = own_file_problem(base, &rel, &path, registered) {
                    out.push(Violation { path: rel, why });
                }
                continue;
            }
            if is_fixture_path(&path) {
                // Fixtures are the only permitted binaries, and never game data.
                // The one exception: an authored **text** file in a game format (a starter kit
                // `.des` a mod test reads), registered by path. A binary is never let through.
                let authored_text = registered.iter().any(|r| r == &rel)
                    && std::fs::read(&path)
                        .map(|b| b.len() as u64 <= MAX_FILE_BYTES && !b.contains(&0))
                        .unwrap_or(false);
                if DENY_EXTENSIONS.contains(&ext.as_str()) {
                    if !authored_text {
                        out.push(Violation {
                            path: rel,
                            why: format!("fixture extension '.{ext}' is game data"),
                        });
                    }
                    continue;
                }
                let ok_ext = FIXTURE_EXTENSIONS.contains(&ext.as_str());
                if !ok_ext {
                    out.push(Violation {
                        path: rel.clone(),
                        why: format!("fixture extension '.{ext}' is not a permitted fixture kind"),
                    });
                    continue;
                }
                if !registered.iter().any(|r| r == &rel) {
                    out.push(Violation {
                        path: rel,
                        why: "fixture is not registered in docs/ASSETS.md".to_string(),
                    });
                }
                continue;
            }
            if DENY_EXTENSIONS.contains(&ext.as_str()) {
                // The same exception as a fixture's: an authored **text** file in a game format,
                // registered by path in docs/ASSETS.md. A binary or an unregistered file is never
                // let through.
                let authored_text = registered.iter().any(|r| r == &rel)
                    && std::fs::read(&path)
                        .map(|b| b.len() as u64 <= MAX_FILE_BYTES && !b.contains(&0))
                        .unwrap_or(false);
                if !authored_text && !is_pinned_recording(base, &rel, &path) {
                    out.push(Violation {
                        path: rel,
                        why: format!("extension '.{ext}' is game data or a third-party binary"),
                    });
                }
                continue;
            }
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if size > MAX_FILE_BYTES {
                out.push(Violation {
                    path: rel,
                    why: format!("file is {size} bytes, over the 1 MiB committed-file limit"),
                });
                continue;
            }
            if is_fixture_path(&path) {
                let ok_ext = FIXTURE_EXTENSIONS.contains(&ext.as_str());
                if !ok_ext {
                    out.push(Violation {
                        path: rel.clone(),
                        why: format!("fixture extension '.{ext}' is not a permitted fixture kind"),
                    });
                    continue;
                }
                if !registered.iter().any(|r| r == &rel) {
                    out.push(Violation {
                        path: rel,
                        why: "fixture is not registered in docs/ASSETS.md".to_string(),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A mod's own Lua script passes only when it is registered and has the pinned hash, with LF
    /// or CRLF line ends alike; an unregistered, an unpinned or a changed one is refused, and so
    /// is a pack in a `fixtures/` folder.
    #[test]
    fn a_registered_and_pinned_own_file_passes_and_nothing_else_does() {
        let base = std::env::temp_dir().join(format!("of-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("assets").join("mods").join("m");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::create_dir_all(base.join("docs")).unwrap();
        std::fs::write(mods.join("ours.lua"), "-- ours\n").unwrap();
        std::fs::write(mods.join("other.lua"), "-- not registered\n").unwrap();
        std::fs::write(mods.join("bin.lua"), [0u8, 1, 2]).unwrap();
        std::fs::write(mods.join("crlf.lua"), "-- ours\r\n").unwrap();
        std::fs::write(mods.join("changed.lua"), "-- game text\n").unwrap();
        let fixtures = base.join("fixtures");
        std::fs::create_dir_all(&fixtures).unwrap();
        std::fs::write(fixtures.join("a.ofpak"), [0u8, 1, 2]).unwrap();
        std::fs::write(fixtures.join("b.ofpak"), [0u8, 13, 10]).unwrap();
        let ours = own_file_hash(b"-- ours\n");
        std::fs::create_dir_all(base.join("xtask")).unwrap();
        std::fs::write(
            base.join(OWN_SUMS),
            format!(
                "{ours}  assets/mods/m/ours.lua\n{ours}  assets/mods/m/crlf.lua\n\
                 {ours}  assets/mods/m/other.lua\n{ours}  assets/mods/m/changed.lua\n\
                 {}  fixtures/a.ofpak\n",
                own_file_hash(&[0u8, 1, 2])
            ),
        )
        .unwrap();
        std::fs::write(
            base.join("docs").join("ASSETS.md"),
            "| path | kind | author | licence | notes |\n\
             | assets/mods/m/ours.lua | mod script | us | GPL | authored |\n\
             | assets/mods/m/bin.lua | mod script | us | GPL | authored |\n\
             | assets/mods/m/crlf.lua | mod script | us | GPL | authored |\n\
             | assets/mods/m/changed.lua | mod script | us | GPL | authored |\n\
             | fixtures/a.ofpak | fixture | us | GPL | authored |\n\
             | fixtures/b.ofpak | fixture | us | GPL | authored |\n",
        )
        .unwrap();
        let mut found: Vec<String> = scan_path(&base).into_iter().map(|v| v.path).collect();
        found.sort();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(
            found,
            [
                "assets/mods/m/bin.lua",
                "assets/mods/m/changed.lua",
                "assets/mods/m/other.lua",
                "fixtures/b.ofpak"
            ]
        );
    }

    /// A recording passes only in its folder and only with the bytes the checksum list pins.
    #[test]
    fn only_a_pinned_recording_in_its_own_folder_passes() {
        let base = std::env::temp_dir().join(format!("of-assets-wav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let sound = base.join("assets").join("audio_extra").join("sound");
        std::fs::create_dir_all(&sound).unwrap();
        std::fs::create_dir_all(base.join("tools").join("sounds")).unwrap();
        for name in ["of_a.wav", "of_changed.wav", "game.wav"] {
            std::fs::write(sound.join(name), name).unwrap();
        }
        std::fs::write(base.join("assets").join("of_a.wav"), "of_a.wav").unwrap();
        let sum = sf_modrepo::text::sha256_hex(b"of_a.wav");
        std::fs::write(
            base.join(RECORDING_SUMS),
            format!("{sum}  of_a.wav\n{sum}  of_changed.wav\n"),
        )
        .unwrap();
        let mut found: Vec<String> = scan_path(&base).into_iter().map(|v| v.path).collect();
        found.sort();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(
            found,
            [
                "assets/audio_extra/sound/game.wav",
                "assets/audio_extra/sound/of_changed.wav",
                "assets/of_a.wav"
            ]
        );
    }
}
