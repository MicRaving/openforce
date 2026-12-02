// SPDX-License-Identifier: GPL-3.0-or-later
//! The asset/licence gate (`AGENTS.md`, rules "Licence" and "Never commit game data", `docs/PARITY.md` B.5).
//!
//! Zero tolerance for game data and binaries in the repository: the corpora are referenced
//! by path and hash, never copied. The only permitted non-text files are small, original,
//! **registered** test fixtures under a `fixtures/` directory, listed in `docs/ASSETS.md`.

use std::path::Path;

/// Files that are game data or third-party binaries: never in the repo.
const DENY_EXTENSIONS: &[&str] = &[
    "pak", "cff", "sav", "map", "msb", "msh", "bob", "bor", "bsi", "des", "atm", "bin", "set",
    "dds", "tga", "bik", "mp3", "wav", "exe", "dll", "asi", "pdb", "obj", "dat", "lua", "fbx",
    "mss", "a3d",
];

/// Permitted fixture extensions when the file is small and registered. `ofpak` is a package of the
/// project's own files (the shipped mod, packed the way the setup installs it); its registration row
/// names the folder it is packed from and the test that keeps the two equal.
const FIXTURE_EXTENSIONS: &[&str] = &[
    "chunk", "json", "jsonl", "txt", "md", "bin", "sample", "h264", "ofpak",
];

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
                // The same exception as a fixture's: an authored **text** file in a game format
                // (a mod's own `.lua` script), registered by path in docs/ASSETS.md. A binary or an
                // unregistered file is never let through.
                let authored_text = registered.iter().any(|r| r == &rel)
                    && std::fs::read(&path)
                        .map(|b| b.len() as u64 <= MAX_FILE_BYTES && !b.contains(&0))
                        .unwrap_or(false);
                if !authored_text {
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

    /// A mod's own Lua script passes only when it is registered and is text; an unregistered one
    /// or a binary with the same extension is refused.
    #[test]
    fn a_registered_authored_text_script_passes_and_nothing_else_does() {
        let base = std::env::temp_dir().join(format!("of-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mods = base.join("assets").join("mods").join("m");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::create_dir_all(base.join("docs")).unwrap();
        std::fs::write(mods.join("ours.lua"), "-- ours\n").unwrap();
        std::fs::write(mods.join("other.lua"), "-- not registered\n").unwrap();
        std::fs::write(mods.join("bin.lua"), [0u8, 1, 2]).unwrap();
        std::fs::write(
            base.join("docs").join("ASSETS.md"),
            "| path | kind | author | licence | notes |\n\
             | assets/mods/m/ours.lua | mod script | us | GPL | authored |\n\
             | assets/mods/m/bin.lua | mod script | us | GPL | authored |\n",
        )
        .unwrap();
        let mut found: Vec<String> = scan_path(&base).into_iter().map(|v| v.path).collect();
        found.sort();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(found, ["assets/mods/m/bin.lua", "assets/mods/m/other.lua"]);
    }
}
