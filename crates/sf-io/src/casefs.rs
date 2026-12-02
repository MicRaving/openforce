// SPDX-License-Identifier: GPL-3.0-or-later
//! A relative file lookup that finds a name whose case differs from the request.
//!
//! The game data spells its files in mixed case (`script/P63/n0.lua`, `modding/Original
//! Scripts`, the art sheets of a retail install) while a caller usually asks for the lower-case
//! virtual name, which the Windows file system answers anyway. A direct `std::fs` read is exact
//! on Linux, where `texture/UI_x.dds` and `texture/ui_x.dds` are different names, so a loose
//! install or the unpacked corpus would answer "not found" for a file that is there.
//!
//! [`read`] and [`resolve`] try the exact path first. Only when it is absent do they walk the
//! components and match each name ignoring ASCII case - a miss costs one directory listing per
//! component, a hit costs nothing. Names are the game's own, so the walk is bounded to a sane
//! depth ([`MAX_PARTS`]) and refuses `..` like every other reader of a virtual path.

use std::path::{Path, PathBuf};

/// The most components a lookup may join (the longest shipped script path has six).
pub const MAX_PARTS: usize = 32;

/// The components of a virtual path, with `.` and empty parts dropped; `None` for a path that is
/// rooted or climbs out (`..`), which never reaches the disk. Both separators split: a game name
/// may carry `\` on any platform.
fn parts(relative: &str) -> Option<Vec<&str>> {
    let mut out: Vec<&str> = Vec::new();
    for part in relative.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            name => out.push(name),
        }
    }
    (!out.is_empty() && out.len() <= MAX_PARTS).then_some(out)
}

/// The path `relative` names under `root`, exactly as written (no case matching).
fn exact(root: &Path, relative: &str) -> Option<PathBuf> {
    let parts = parts(relative)?;
    let mut path = root.to_path_buf();
    for part in parts {
        if Path::new(part).is_absolute() || part.contains(':') {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

/// The first of `entries` whose own name equals `want` ignoring ASCII case.
fn pick<I: Iterator<Item = PathBuf>>(entries: I, want: &str) -> Option<PathBuf> {
    entries.into_iter().find(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(want))
    })
}

/// The real entry `want` names inside `dir`: the exact name when it exists, else the first
/// listing entry that matches it ignoring ASCII case.
fn child(dir: &Path, want: &str) -> Option<PathBuf> {
    let exact = dir.join(want);
    if exact.exists() {
        return Some(exact);
    }
    // Windows answers an exact `read` for any case; only the case-sensitive file systems need
    // the listing, and a miss there is where the cost belongs.
    if cfg!(windows) {
        return None;
    }
    pick(
        std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|entry| entry.path()),
        want,
    )
}

/// The real path of the file or folder `relative` names under `root`, by the rule above.
pub fn resolve(root: &Path, relative: &str) -> Option<PathBuf> {
    let parts = parts(relative)?;
    let mut at = root.to_path_buf();
    for part in parts {
        if Path::new(part).is_absolute() || part.contains(':') {
            return None;
        }
        at = child(&at, part)?;
    }
    Some(at)
}

/// The bytes of the file `relative` names under `root`, by the rule above.
pub fn read(root: &Path, relative: &str) -> Option<Vec<u8>> {
    if let Some(path) = exact(root, relative) {
        if let Ok(bytes) = std::fs::read(&path) {
            return Some(bytes);
        }
    }
    std::fs::read(resolve(root, relative)?).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sfio-casefs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The game's spelling wins over the caller's: a lower-case request finds `P63/N0.Lua`.
    #[test]
    fn a_lower_case_request_finds_the_games_own_spelling() {
        let dir = scratch("mixed");
        std::fs::create_dir_all(dir.join("Script").join("P63")).unwrap();
        std::fs::write(dir.join("Script/P63/N0.Lua"), b"n0").unwrap();
        assert_eq!(read(&dir, "script/p63/n0.lua").as_deref(), Some(&b"n0"[..]));
        let resolved = resolve(&dir, "SCRIPT\\p63\\n0.lua").expect("found");
        assert!(resolved.is_file());
        // A case-insensitive file system answers the requested spelling itself; only the
        // case-sensitive one has to walk to the name on disk.
        if !cfg!(windows) {
            assert_eq!(resolved, dir.join("Script/P63/N0.Lua"));
        }
        // The exact path is still the first answer and the cheap one.
        assert_eq!(read(&dir, "Script/P63/N0.Lua").as_deref(), Some(&b"n0"[..]));
        // A name no entry has is a miss, not an error.
        assert!(read(&dir, "script/p63/missing.lua").is_none());
        assert!(read(&dir, "script/missing/n0.lua").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The listing match the walk uses is proved on every platform (the walk itself is only
    /// reached on a case-sensitive file system, where the exact path misses).
    #[test]
    fn the_listing_match_ignores_case() {
        let entries = vec![PathBuf::from("/x/Script"), PathBuf::from("/x/other")];
        assert_eq!(
            pick(entries.into_iter(), "script"),
            Some(PathBuf::from("/x/Script"))
        );
        assert_eq!(pick(std::iter::empty::<PathBuf>(), "script"), None);
    }

    /// A path that leaves the tree never reaches the disk.
    #[test]
    fn a_path_that_climbs_out_is_refused() {
        let dir = scratch("climb");
        assert!(read(&dir, "../etc/passwd").is_none());
        assert!(resolve(&dir, "script/../../x").is_none());
        assert!(read(&dir, "").is_none());
        assert!(read(&dir, "a/./b").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The walk is bounded: a path with more parts than any shipped name is refused.
    #[test]
    fn an_absurdly_deep_path_is_refused() {
        let dir = scratch("deep");
        let deep = (0..=MAX_PARTS).map(|_| "a").collect::<Vec<_>>().join("/");
        assert!(resolve(&dir, &deep).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
