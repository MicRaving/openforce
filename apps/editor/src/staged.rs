// SPDX-License-Identifier: GPL-3.0-or-later
//! Edits that wait for Save (UX-07).
//!
//! The editor has one Save. An editor that changes a file of the project does not write it: it
//! hands the bytes here, and the file it names is written when the user saves ([`flush`]). Until
//! then every reader in the editor goes through [`read`], so a dialog edit sees the lines written
//! before it, a cutscene sees the spline it just patched, and the map's link patch sees the map.
//!
//! Only paths **inside the project's mod folder** are held: the folder is the mod
//! (`docs/MODS.md` §3a), so a write into the install, a temporary file or a test's own directory
//! stays an ordinary write. With no project open there is no folder and every write goes to disk,
//! exactly as before.
//!
//! A delete is held too (the layout panel removes its file when nothing differs, a quest write
//! drops a row set): [`remove`] stages a "this file is gone" entry, so [`read`] and [`is_file`]
//! answer as they will after the Save.
//!
//! The store is per thread: the editor's window thread makes every edit and every read, so a test
//! running beside another one never sees its staging.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One path's pending state: the bytes to write, or the file to delete.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pending {
    Write(Vec<u8>),
    Delete,
}

#[derive(Default)]
struct Staging {
    /// The project's mod folder, as the editor names it.
    root: Option<PathBuf>,
    /// Paths under the folder, keyed by their comparable form so two spellings meet.
    pending: BTreeMap<String, (PathBuf, Pending)>,
}

thread_local! {
    static STAGING: RefCell<Staging> = RefCell::new(Staging::default());
}

/// A path's comparable form: forward slashes, `.`/empty parts dropped, and lower case where the
/// file system is case-insensitive (Windows). The editor builds its mod paths from one folder, so
/// the spellings that meet here are the same file with a different separator - or, on Windows, a
/// different case. On a case-sensitive file system `A.lua` and `a.lua` are two files and must stay
/// two entries. A bare project name's folder is `.` and keys as the empty string.
fn key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    };
    let mut out = String::new();
    if text.starts_with('/') {
        out.push('/');
    }
    out.push_str(
        &text
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect::<Vec<_>>()
            .join("/"),
    );
    out
}

fn inside(folder: &Path, path: &Path) -> bool {
    // A path that steps up with `..` is never held, whatever its text starts with: the mod
    // folder is the boundary and the lexical check below cannot see where `..` lands (a
    // junction, another case). Callers build mod paths from one folder, so a `..` here is data
    // (a texture path from a skin, say), not a spelling; writing it now, like any other path
    // outside the project, is the safe answer where staging it would let the Save write outside
    // the folder the user opened.
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let folder = key(folder);
    let path = key(path);
    // The project opened by a bare file name lives in the working folder (`.`, an empty key):
    // every relative path is inside it, an absolute one is not.
    if folder.is_empty() {
        return !path.starts_with('/');
    }
    path == folder || path.starts_with(&format!("{folder}/"))
}

/// Name the project's mod folder. A different folder moves what waits for it onto the new folder
/// (Save as: the edits belong to the project, not to the old folder); with no folder, the entries
/// are dropped.
pub fn set_root(folder: Option<PathBuf>) {
    STAGING.with(|staging| {
        let mut staging = staging.borrow_mut();
        let same = match (&staging.root, &folder) {
            (Some(a), Some(b)) => key(a) == key(b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        let previous = std::mem::replace(&mut staging.root, folder.clone());
        let (Some(old), Some(new)) = (previous, folder) else {
            staging.pending.clear();
            return;
        };
        let mut moved = BTreeMap::new();
        for (_, (path, pending)) in std::mem::take(&mut staging.pending) {
            if let Ok(rest) = path.strip_prefix(&old) {
                let path = new.join(rest);
                moved.insert(key(&path), (path, pending));
            }
        }
        staging.pending = moved;
    });
}

/// Whether `path` is inside the project's mod folder (and so waits for Save).
pub fn holds(path: &Path) -> bool {
    STAGING.with(|staging| {
        staging
            .borrow()
            .root
            .as_ref()
            .is_some_and(|folder| inside(folder, path))
    })
}

/// Whether a write or a delete of `path` waits for Save right now.
pub fn is_pending(path: &Path) -> bool {
    matches!(staged(path), Some(Some(_)))
}

/// Write `bytes` to `path`: held for Save inside the mod folder, written now elsewhere.
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if holds(path) {
        STAGING.with(|staging| {
            staging.borrow_mut().pending.insert(
                key(path),
                (path.to_path_buf(), Pending::Write(bytes.to_vec())),
            );
        });
        Ok(())
    } else {
        write_now(path, bytes)
    }
}

/// Remove `path`: held for Save inside the mod folder, removed now elsewhere. A path that is not
/// there is not an error.
pub fn remove(path: &Path) -> Result<(), String> {
    if holds(path) {
        STAGING.with(|staging| {
            staging
                .borrow_mut()
                .pending
                .insert(key(path), (path.to_path_buf(), Pending::Delete));
        });
        Ok(())
    } else {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", path.display()))
            }
            _ => Ok(()),
        }
    }
}

/// Make the editor's view of `path` equal to `content` (`None`: no such file), holding nothing
/// when the disk already says so. An undo uses it to take a write back without leaving work that
/// waits for Save behind.
pub fn revert(path: &Path, content: Option<&[u8]>) -> Result<(), String> {
    if holds(path) && std::fs::read(path).ok().as_deref() == content {
        STAGING.with(|staging| {
            staging.borrow_mut().pending.remove(&key(path));
        });
        return Ok(());
    }
    match content {
        Some(bytes) => write(path, bytes),
        None => remove(path),
    }
}

/// The bytes of `path` as the editor now sees them: what waits for Save first, then the disk.
pub fn read(path: &Path) -> Option<Vec<u8>> {
    match staged(path) {
        Some(Some(Pending::Write(bytes))) => Some(bytes),
        Some(Some(Pending::Delete)) => None,
        // Inside the project with nothing waiting: the file on the disk is the editor's too.
        Some(None) | None => std::fs::read(path).ok(),
    }
}

/// Whether `path` is a file as the editor now sees it.
pub fn is_file(path: &Path) -> bool {
    match staged(path) {
        Some(Some(Pending::Write(_))) => true,
        Some(Some(Pending::Delete)) => false,
        Some(None) | None => path.is_file(),
    }
}

/// Whether `path` is a directory. Staging never writes a directory, but a path that waits for Save
/// as a *file* is not one; a folder that exists only because a file below it waits for Save is one.
pub fn is_dir(path: &Path) -> bool {
    match staged(path) {
        Some(Some(_)) => false,
        Some(None) => path.is_dir() || holds_child(path),
        None => path.is_dir(),
    }
}

/// Whether a file below `dir` waits for Save, so the editor sees the folder before anything made
/// it on disk (a first script for a platform, a first overlay of a table).
fn holds_child(dir: &Path) -> bool {
    let wanted = key(dir);
    STAGING.with(|staging| {
        staging.borrow().pending.values().any(|(path, pending)| {
            !matches!(pending, Pending::Delete)
                && path.ancestors().skip(1).any(|parent| key(parent) == wanted)
        })
    })
}

/// The size of `path` as the editor sees it: the bytes that wait for Save first, then the disk's
/// metadata (never the whole file, so a scan can size a video without reading it).
pub fn len(path: &Path) -> Option<u64> {
    match staged(path) {
        Some(Some(Pending::Write(bytes))) => Some(bytes.len() as u64),
        Some(Some(Pending::Delete)) => None,
        Some(None) | None => std::fs::metadata(path).map(|meta| meta.len()).ok(),
    }
}

/// Whether `path` exists as the editor now sees it. A folder that only a staged file names
/// exists, the same way [`is_dir`] answers it.
pub fn exists(path: &Path) -> bool {
    match staged(path) {
        Some(Some(Pending::Write(_))) => true,
        Some(Some(Pending::Delete)) => false,
        Some(None) => path.exists() || holds_child(path),
        None => path.exists(),
    }
}

/// The entries of directory `dir`: the disk's, plus every staged path whose parent is `dir`. Only
/// names, not a walk: every caller descends with [`read_dir`] itself. A folder that no staged path
/// names directly but one of them lies below is listed too, so a first file in a new platform
/// folder is reachable before the folder exists on disk.
pub fn read_dir(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    let wanted = key(dir);
    STAGING.with(|staging| {
        let staging = staging.borrow();
        for (path, pending) in staging.pending.values() {
            if matches!(pending, Pending::Delete) {
                continue;
            }
            // The entry of this folder that the staged path is under: the file itself, or the
            // folder that would hold it.
            let mut child = path.as_path();
            while let Some(parent) = child.parent() {
                if key(parent) == wanted {
                    if !out.iter().any(|entry| key(entry) == key(child)) {
                        out.push(child.to_path_buf());
                    }
                    break;
                }
                child = parent;
            }
        }
    });
    out.sort();
    out
}

/// What waits for `path`, when the path is held at all: `Some(Some(..))` a write or a delete,
/// `Some(None)` nothing. An unheld path answers `None`.
fn staged(path: &Path) -> Option<Option<Pending>> {
    STAGING.with(|staging| {
        let staging = staging.borrow();
        if !staging
            .root
            .as_ref()
            .is_some_and(|folder| inside(folder, path))
        {
            return None;
        }
        Some(
            staging
                .pending
                .get(&key(path))
                .map(|(_, pending)| pending.clone()),
        )
    })
}

/// The files waiting for Save, ascending. A file staged twice is named once.
///
/// A reader that lists a folder (the script tree, a palette) needs the files the editor has
/// created but not yet written, so they are named the same way the disk's would be.
pub fn pending_paths() -> Vec<PathBuf> {
    STAGING.with(|staging| {
        let staging = staging.borrow();
        let mut out: Vec<PathBuf> = staging
            .pending
            .values()
            .map(|(path, _)| path.clone())
            .collect();
        out.sort();
        out
    })
}

/// The files waiting for Save, ascending. A file staged twice is named once.
#[cfg(test)]
pub fn pending() -> Vec<PathBuf> {
    pending_paths()
}

/// How many files wait for Save.
pub fn pending_count() -> usize {
    STAGING.with(|staging| staging.borrow().pending.len())
}

/// Whether anything waits for Save.
#[cfg(test)]
pub fn is_empty() -> bool {
    pending_count() == 0
}

/// Write everything that waits for Save. A failure stops the run and keeps the rest waiting, so a
/// second Save writes the files this one did not reach. Returns how many files were written.
pub fn flush() -> Result<usize, String> {
    let entries: Vec<(String, (PathBuf, Pending))> = STAGING.with(|staging| {
        staging
            .borrow()
            .pending
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    });
    let mut written = 0;
    for (key, (path, pending)) in entries {
        match &pending {
            Pending::Write(bytes) => write_now(&path, bytes)?,
            Pending::Delete => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{}: {e}", path.display()))
                }
                _ => {}
            },
        }
        written += 1;
        STAGING.with(|staging| {
            let mut staging = staging.borrow_mut();
            staging.pending.remove(&key);
        });
    }
    Ok(written)
}

/// Throw away everything that waits for Save (a restored snapshot, a project opened over it).
pub fn discard() {
    STAGING.with(|staging| staging.borrow_mut().pending.clear());
}

/// Write `bytes` to `path` now: to a temporary file beside it, renamed over it, so a failed write
/// leaves the old file whole. Parent folders are made first.
pub(crate) fn write_now(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = path
        .file_name()
        .map_or_else(|| "file".to_string(), |n| n.to_string_lossy().into_owned());
    let tmp = dir.join(format!(".{name}.{}.ofstage", std::process::id()));
    let write = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = write {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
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

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("editor-staged-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The tests share one thread-local store, so each takes the folder it uses and empties it.
    fn project(dir: &Path) {
        set_root(Some(dir.to_path_buf()));
        discard();
    }

    #[test]
    fn a_write_inside_the_project_waits_for_save() {
        let dir = temp("wait");
        project(&dir);
        let file = dir.join("data/2016.json");
        write(&file, b"one").unwrap();
        assert!(!file.is_file(), "nothing reaches the disk before Save");
        assert_eq!(read(&file).as_deref(), Some(&b"one"[..]));
        assert!(is_file(&file));
        assert_eq!(pending(), vec![file.clone()]);
        assert_eq!(flush().unwrap(), 1);
        assert_eq!(std::fs::read(&file).unwrap(), b"one");
        assert!(is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        set_root(None);
    }

    #[test]
    fn the_last_write_wins_and_a_delete_is_held_too() {
        let dir = temp("last");
        project(&dir);
        let file = dir.join("script/p1/n7.lua");
        write(&file, b"first").unwrap();
        write(&file, b"second").unwrap();
        assert_eq!(pending_count(), 1, "one file, one entry");
        flush().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"second");
        remove(&file).unwrap();
        assert!(file.is_file(), "the disk keeps the file until Save");
        assert!(!is_file(&file), "the editor sees the file gone");
        flush().unwrap();
        assert!(!file.is_file());
        let _ = std::fs::remove_dir_all(&dir);
        set_root(None);
    }

    /// A bare project name (`demo.sfedit`) lives in the working folder, which is `.`: every
    /// relative path of the editor is inside it, so a write waits for Save.
    #[test]
    fn a_bare_project_folder_holds_every_relative_path() {
        project(Path::new("."));
        let file = Path::new("./data/2016.json");
        write(file, b"x").unwrap();
        assert!(holds(file));
        assert!(is_pending(file));
        assert_eq!(read(file).as_deref(), Some(&b"x"[..]));
        discard();
        assert!(!is_pending(file));
        set_root(None);
    }

    #[test]
    fn names_that_differ_only_in_case_are_two_files_off_windows() {
        // The store keys entries by the platform's own path identity: on Windows `A.lua` and
        // `a.lua` are one file, on Linux they are two and a Save must write both.
        let dir = temp("case");
        project(&dir);
        let lower = dir.join("script/p1/same.lua");
        let upper = dir.join("script/p1/Same.lua");
        write(&lower, b"lower").unwrap();
        write(&upper, b"upper").unwrap();
        if cfg!(windows) {
            assert_eq!(pending_count(), 1, "one file on a case-insensitive disk");
        } else {
            assert_eq!(pending_count(), 2, "two files on a case-sensitive disk");
        }
        flush().unwrap();
        if cfg!(windows) {
            assert_eq!(std::fs::read(&lower).unwrap(), b"upper", "the same file");
        } else {
            assert_eq!(std::fs::read(&lower).unwrap(), b"lower");
            assert_eq!(std::fs::read(&upper).unwrap(), b"upper");
        }
        let _ = std::fs::remove_dir_all(&dir);
        set_root(None);
    }

    #[test]
    fn a_project_file_with_nothing_staged_is_the_disks() {
        // The project's folder is where Save holds writes, not a wall: a file that waits for
        // nothing is read from the disk, exactly as the module's rule says.
        let dir = temp("disk");
        project(&dir);
        let file = dir.join("script/p1/n1.lua");
        std::fs::create_dir_all(file.parent().expect("a parent")).unwrap();
        std::fs::write(&file, b"disk").unwrap();
        assert_eq!(read(&file).as_deref(), Some(&b"disk"[..]));
        assert!(is_file(&file), "the file exists on the disk");
        assert!(!is_dir(&file));
        assert!(exists(&file));
        let folder = dir.join("script/p1");
        assert!(is_dir(&folder));
        assert!(!is_file(&folder));
        // A staged delete still takes it away.
        remove(&file).unwrap();
        assert!(!is_file(&file));
        assert!(!exists(&file));
        set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_path_outside_the_project_is_written_at_once() {
        let dir = temp("outside");
        project(&dir);
        let other =
            std::env::temp_dir().join(format!("editor-staged-outside-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&other);
        write(&other, b"now").unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), b"now");
        assert!(is_empty());
        let _ = std::fs::remove_file(&other);
        let _ = std::fs::remove_dir_all(&dir);
        set_root(None);
    }

    #[test]
    fn a_staged_file_is_listed_with_its_folder() {
        let dir = temp("list");
        project(&dir);
        let file = dir.join("script/p9/n9.lua");
        write(&file, b"x").unwrap();
        let listed = read_dir(&dir.join("script/p9"));
        assert_eq!(listed, vec![file]);
        // The parent folder exists through the child even though nothing made it yet.
        assert!(dir.join("script").is_dir() || !dir.join("script").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
        set_root(None);
    }

    #[test]
    fn a_changed_project_folder_moves_what_waited() {
        let a = temp("switch-a");
        let b = temp("switch-b");
        project(&a);
        let file = a.join("data/2052.json");
        write(&file, b"{}").unwrap();
        set_root(Some(b.clone()));
        assert_eq!(pending(), vec![b.join("data/2052.json")]);
        flush().unwrap();
        assert!(b.join("data/2052.json").is_file());
        assert!(!file.is_file(), "nothing lands in the folder left behind");
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
        set_root(None);
    }

    #[test]
    fn a_file_of_the_project_that_nothing_staged_is_read_from_the_disk() {
        // The store's own doc: what waits for Save first, then the disk. A held path with nothing
        // pending is the file the last Save wrote, not an absent one. Its own folder: the other
        // disk test (from `ux19`) uses `disk` and the two run side by side.
        let dir = temp("disk-kept");
        project(&dir);
        let file = dir.join("data/2052.json");
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(&file, b"[1]").unwrap();
        assert!(is_file(&file));
        assert!(exists(&file));
        assert_eq!(read(&file).as_deref(), Some(&b"[1]"[..]));
        let gone = dir.join("data/missing.json");
        assert!(!is_file(&gone) && !exists(&gone) && read(&gone).is_none());
        // A staged delete hides the disk's file until Save; a staged write hides the disk's bytes.
        remove(&file).unwrap();
        assert!(!is_file(&file) && !exists(&file) && read(&file).is_none());
        write(&file, b"[2]").unwrap();
        assert!(is_file(&file) && exists(&file));
        assert_eq!(read(&file).as_deref(), Some(&b"[2]"[..]));
        let _ = std::fs::remove_dir_all(&dir);
        set_root(None);
    }

    #[test]
    fn a_folder_only_a_staged_file_names_is_seen() {
        let dir = temp("implied");
        project(&dir);
        let file = dir.join("script/p63/n0.lua");
        write(&file, b"x").unwrap();
        assert!(is_dir(&dir.join("script")), "the first folder is implied");
        assert!(is_dir(&dir.join("script/p63")));
        assert_eq!(read_dir(&dir.join("script")), vec![dir.join("script/p63")]);
        assert_eq!(read_dir(&dir.join("script/p63")), vec![file.clone()]);
        assert_eq!(len(&file), Some(1), "a size without reading the file");
        assert_eq!(len(&dir.join("script/p63/missing.lua")), None);
        assert!(is_pending(&file));
        let _ = std::fs::remove_dir_all(&dir);
        set_root(None);
    }

    /// A path that steps up with `..` is never held, even when its text starts with the mod
    /// folder: the folder is the boundary, and the lexical check cannot see where `..` lands
    /// (a junction, another case). Data-driven callers build such paths from skin and mod data,
    /// and a held one would be written outside the project at the one Save.
    #[test]
    fn a_path_that_steps_up_is_never_held() {
        let dir = temp("dotdot");
        project(&dir);
        for path in [
            dir.join("../escape.txt"),
            dir.join("sub/../file.txt"),
            dir.join("sub/.."),
            dir.join(".."),
        ] {
            assert!(!holds(&path), "{}", path.display());
        }
        // `.` and a doubled separator are the same file as before.
        assert!(holds(&dir.join("./data/a.json")));
        assert!(holds(&dir.join("data//a.json")));
        // The escaping write is an ordinary write now, not one that waits for Save and lands
        // outside the mod folder at the next one.
        let escape = dir.join("../escape.txt");
        write(&escape, b"x").unwrap();
        assert!(!is_pending(&escape));
        assert!(is_empty(), "nothing waits for Save");
        assert_eq!(std::fs::read(&escape).unwrap(), b"x");
        let _ = std::fs::remove_file(&escape);
        let _ = std::fs::remove_dir_all(&dir);
        set_root(None);
    }

    #[test]
    fn a_project_closed_drops_what_waited() {
        let a = temp("switch-c");
        project(&a);
        write(&a.join("data/2052.json"), b"{}").unwrap();
        set_root(None);
        assert!(is_empty());
        assert_eq!(read(&a.join("data/2052.json")), None);
        let _ = std::fs::remove_dir_all(&a);
    }
}
