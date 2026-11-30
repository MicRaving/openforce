// SPDX-License-Identifier: GPL-3.0-or-later
//! Test corpora on one read-only master (`docs/TESTING.md`, "Test corpora").
//!
//! A test that needs to **write** into a corpus (a patched `GameData.cff`, a save, a mod folder)
//! today copies the whole shard: 22,858 files and 9.15 GB for `gamefiles_shard`, 53,416 files and
//! 6.42 GB for `unpacked`. Where the copy only needs to *read* the corpus, one master can serve
//! every working copy:
//!
//! * **a directory** becomes a junction (Windows; a symbolic link elsewhere) to the master's
//!   directory - one entry, no bytes;
//! * **a file** becomes a hard link on the same volume - one directory entry, no bytes;
//! * **a writable path** ([`SHARD_WRITABLE`], or the caller's list) is copied, and every directory
//!   above it is a real directory rather than a junction, so a write through the working copy
//!   never reaches the master.
//!
//! The fallbacks are stated, never silent: a junction the platform refuses (or a caller that
//! switched it off) copies that directory tree and adds the reason to
//! [`ShardReport::fallbacks`]; a hard link that fails (another volume) copies the file.
//!
//! Removing a shard removes the **links**: a junction is unlinked with `remove_dir`, never
//! followed, and a hard-linked file is just its own directory entry. [`remove_shard`] never calls
//! `remove_dir_all` - that is the one call that could walk into a junction and delete the master.
//!
//! `cargo xtask shard` drives it (`--action link|check|remove`).

use std::path::{Path, PathBuf};

/// `OPENFORCE_SHARD_NOJUNCTIONS=1`: create real directories instead of junctions (a machine
/// without the privilege `mklink /J` needs; the report says so).
pub const NO_JUNCTIONS_ENV: &str = "OPENFORCE_SHARD_NOJUNCTIONS";
/// `OPENFORCE_SHARD_NOLINKS=1`: copy files instead of hard-linking them (another volume).
pub const NO_LINKS_ENV: &str = "OPENFORCE_SHARD_NOLINKS";
/// The paths a test corpus shard copies instead of linking: the database a test patches, the
/// settings and mod list a run rewrites, and the save and mod folders. Everything else stays the
/// master's.
pub const SHARD_WRITABLE: [&str; 5] = [
    "data/GameData.cff",
    "openforce.cfg",
    "mods.json",
    "save",
    "mods",
];
/// The deepest source tree a shard walks: a junction loop in the master stops here.
pub const MAX_DEPTH: u32 = 16;
/// The files one shard may mirror (a bound on the report's allocations, `AGENTS.md` rule "No
/// panics on input").
pub const MAX_ENTRIES: usize = 2_000_000;

/// What a shard may share. Both default to on; the environment ([`NO_JUNCTIONS_ENV`],
/// [`NO_LINKS_ENV`]) or the caller can switch either off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Junction the directories (`false`: real directories, recursion).
    pub junctions: bool,
    /// Hard-link the files (`false`: copy them).
    pub links: bool,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            junctions: true,
            links: true,
        }
    }
}

impl Policy {
    /// The shipped policy: both sharing forms on unless the machine's environment switches one
    /// off.
    pub fn from_environment() -> Policy {
        let off = |name: &str| std::env::var_os(name).is_some_and(|value| value == "1");
        Policy {
            junctions: !off(NO_JUNCTIONS_ENV),
            links: !off(NO_LINKS_ENV),
        }
    }
}

/// What a shard's links cost: the entries it shares, what it had to copy, and why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShardReport {
    /// The shard root.
    pub root: PathBuf,
    /// Directories that are junctions/symlinks to the master.
    pub junctioned_dirs: usize,
    /// Files that are hard links to the master.
    pub linked_files: usize,
    /// Directories copied whole (a fallback, or a writable folder).
    pub copied_dirs: usize,
    /// Files copied (writable ones and fallbacks).
    pub copied_files: usize,
    /// One line per fallback: the relative path and why the link was not made.
    pub fallbacks: Vec<String>,
}

impl ShardReport {
    /// The directory entries the shard shares with the master (links, not bytes).
    pub fn shared_entries(&self) -> usize {
        self.junctioned_dirs + self.linked_files
    }

    /// One line for a log: what was shared, what was copied, and every fallback.
    pub fn describe(&self) -> String {
        let mut line = format!(
            "shard {}: {} directory junction(s), {} hard link(s), {} copied file(s) in {} \
             copied folder(s)",
            self.root.display(),
            self.junctioned_dirs,
            self.linked_files,
            self.copied_files,
            self.copied_dirs
        );
        if !self.fallbacks.is_empty() {
            line.push_str(&format!("; {} fallback(s):", self.fallbacks.len()));
            for fallback in self.fallbacks.iter().take(8) {
                line.push(' ');
                line.push_str(fallback);
            }
            if self.fallbacks.len() > 8 {
                line.push_str(" ...");
            }
        }
        line
    }
}

/// What [`verify`] found comparing a shard with its master.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyReport {
    /// Files on both sides (the master's count; the shard must have the same).
    pub files: usize,
    /// Junctioned directories met while walking the shard.
    pub junctioned_dirs: usize,
    /// The first mismatches: a name only one side has, or a differing size.
    pub problems: Vec<String>,
}

impl VerifyReport {
    /// Whether the shard reads exactly like its master.
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Normalise a writable path: `/` separators, no leading or trailing separator, lower case
/// (Windows' file names are case-insensitive; a corpus is written by its own tools).
fn normalise(path: &str) -> String {
    path.replace('\\', "/")
        .trim_matches('/')
        .to_ascii_lowercase()
}

fn joined(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_ascii_lowercase()
    } else {
        format!(
            "{}/{}",
            prefix.to_ascii_lowercase(),
            name.to_ascii_lowercase()
        )
    }
}

/// Whether `rel` is a writable path or inside one.
fn is_writable(rel: &str, writable: &[String]) -> bool {
    writable
        .iter()
        .any(|w| rel == w || rel.starts_with(&format!("{w}/")))
}

/// Whether a writable path is inside `rel`, so `rel` must be a real directory.
fn holds_writable(rel: &str, writable: &[String]) -> bool {
    writable.iter().any(|w| w.starts_with(&format!("{rel}/")))
}

/// Mirror `master` at `root` (`docs/TESTING.md`, "Test corpora"). `root` must not exist yet or be
/// an empty folder, and neither tree may contain the other.
pub fn link_shard(master: &Path, root: &Path, writable: &[&str]) -> std::io::Result<ShardReport> {
    link_shard_with(master, root, writable, Policy::from_environment())
}

/// [`link_shard`] with the policy handed in (the testable form).
pub fn link_shard_with(
    master: &Path,
    root: &Path,
    writable: &[&str],
    policy: Policy,
) -> std::io::Result<ShardReport> {
    if !master.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("the master {} is not a folder", master.display()),
        ));
    }
    let master_abs = std::path::absolute(master)?;
    let root_abs = std::path::absolute(root)?;
    if root_abs.starts_with(&master_abs) || master_abs.starts_with(&root_abs) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "the shard {} and the master {} contain one another",
                root_abs.display(),
                master_abs.display()
            ),
        ));
    }
    if root_abs.exists() {
        let empty = std::fs::read_dir(&root_abs).is_ok_and(|mut entries| entries.next().is_none());
        if !empty {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!(
                    "the shard {} is not empty; remove it first",
                    root_abs.display()
                ),
            ));
        }
    }
    std::fs::create_dir_all(&root_abs)?;
    let writable: Vec<String> = writable
        .iter()
        .map(|path| normalise(path))
        .filter(|path| !path.is_empty())
        .collect();
    let mut report = ShardReport {
        root: root_abs.clone(),
        ..ShardReport::default()
    };
    link_dir(
        &master_abs,
        &root_abs,
        "",
        &writable,
        policy,
        0,
        &mut report,
    )?;
    Ok(report)
}

fn link_dir(
    master: &Path,
    root: &Path,
    prefix: &str,
    writable: &[String],
    policy: Policy,
    depth: u32,
    report: &mut ShardReport,
) -> std::io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("the master's tree below {prefix}/ is deeper than {MAX_DEPTH}"),
        ));
    }
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(master)?.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy().into_owned();
        let rel = joined(prefix, &name);
        let from = entry.path();
        let to = root.join(&name);
        // `is_dir`/`is_file` follow a link in the master; `entry.metadata()` reports a junction's
        // own metadata on Windows, where `is_dir` can be false.
        if from.is_dir() {
            // A writable folder is copied whole: every file in it may be written.
            if is_writable(&rel, writable) {
                copy_tree(&from, &to, depth)?;
                report.copied_dirs += 1;
                report.copied_files += count_files(&from, depth)?;
                continue;
            }
            // A folder that holds a writable path is a real directory, so that path can be a
            // copy while its siblings stay the master's.
            if holds_writable(&rel, writable) {
                std::fs::create_dir_all(&to)?;
                link_dir(&from, &to, &rel, writable, policy, depth + 1, report)?;
                continue;
            }
            if policy.junctions {
                match make_dir_link(&to, &from) {
                    Ok(()) => {
                        report.junctioned_dirs += 1;
                        continue;
                    }
                    Err(reason) => say_copy_dir(&rel, &reason, report),
                }
            } else {
                say_copy_dir(&rel, "junctions switched off", report);
            }
            copy_tree(&from, &to, depth)?;
            report.copied_dirs += 1;
            report.copied_files += count_files(&from, depth)?;
        } else if from.is_file() {
            if is_writable(&rel, writable) {
                std::fs::copy(&from, &to)?;
                make_writable(&to);
                report.copied_files += 1;
                continue;
            }
            if policy.links {
                match std::fs::hard_link(&from, &to) {
                    Ok(()) => {
                        report.linked_files += 1;
                        continue;
                    }
                    Err(e) => report
                        .fallbacks
                        .push(format!("{rel}: hard link: {e}; copied")),
                }
            } else {
                report
                    .fallbacks
                    .push(format!("{rel}: hard links switched off; copied"));
            }
            std::fs::copy(&from, &to)?;
            make_writable(&to);
            report.copied_files += 1;
        }
        // Every other entry kind (a device, a broken link) is not part of a corpus: skipped.
    }
    Ok(())
}

fn say_copy_dir(rel: &str, reason: &str, report: &mut ShardReport) {
    report.fallbacks.push(format!("{rel}/: {reason}; copied"));
}

/// Make `link` a junction to `target` (Windows) or a symbolic link (elsewhere). A junction needs
/// no privilege, unlike a directory symlink; `mklink /J` is the one supported way to make one.
fn make_dir_link(link: &Path, target: &Path) -> Result<(), String> {
    let target = std::path::absolute(target).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(&target)
            .output()
            .map_err(|e| format!("mklink /J: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        let said = format!(
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Err(format!("mklink /J: {}", said.trim()))
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(&target, link).map_err(|e| format!("symlink: {e}"))
    }
}

/// Copy a directory tree whole (a writable folder, or a junction fallback).
fn copy_tree(from: &Path, to: &Path, depth: u32) -> std::io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} is deeper than {MAX_DEPTH}", from.display()),
        ));
    }
    std::fs::create_dir_all(to)?;
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(from)?.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &target, depth + 1)?;
        } else if path.is_file() {
            std::fs::copy(&path, &target)?;
            make_writable(&target);
        }
    }
    Ok(())
}

/// A copied file or folder must be writable: the master may carry the read-only attribute (an
/// install copied from a read-only medium), and `std::fs::copy` keeps it.
fn make_writable(path: &Path) {
    let Ok(metadata) = std::fs::metadata(path) else {
        return;
    };
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

/// The files below `dir` (for the report's copied count).
fn count_files(dir: &Path, depth: u32) -> std::io::Result<usize> {
    if depth > MAX_DEPTH {
        return Ok(0);
    }
    let mut count = 0usize;
    for entry in std::fs::read_dir(dir)?.flatten() {
        if count > MAX_ENTRIES {
            break;
        }
        let path = entry.path();
        if path.is_dir() {
            count += count_files(&path, depth + 1)?;
        } else if path.is_file() {
            count += 1;
        }
    }
    Ok(count)
}

/// Whether `path` is a link itself: a junction or a symbolic link. A hard link's own name is
/// indistinguishable from a file and is always safe to remove.
pub fn is_link(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => is_link_metadata(path, &meta),
        Err(_) => false,
    }
}

/// [`is_link`] on metadata already read. On Windows the **reparse-point attribute** is checked
/// as well as `is_symlink`: a junction must never be walked into, whatever the standard library's
/// file-type answer is for it that version.
fn is_link_metadata(path: &Path, meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        let _ = path;
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = (path, meta);
        false
    }
}

/// Remove a shard, unlinking its junctions and never following one. Returns how many directory
/// links were unlinked. **Never** calls `remove_dir_all`: a junction inside the tree would take
/// the master with it.
pub fn remove_shard(root: &Path) -> std::io::Result<usize> {
    if !root.is_dir() {
        return Ok(0);
    }
    let mut unlinked = 0usize;
    remove_children(root, &mut unlinked)?;
    std::fs::remove_dir(root)?;
    Ok(unlinked)
}

fn remove_children(dir: &Path, unlinked: &mut usize) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        let own = std::fs::symlink_metadata(&path)?;
        if is_link_metadata(&path, &own) {
            // A directory link is unlinked with `remove_dir` (the junction only); a file link
            // with `remove_file`. The target is never opened. Whether the link points at a folder
            // is asked of the path (which follows it once), not of the reparse point's own
            // metadata, which does not always carry the directory bit.
            // Elsewhere every symbolic link is unlinked as a file, whatever it points at:
            // `remove_dir` on one is refused (`ENOTDIR`).
            if cfg!(windows) && (own.is_dir() || path.is_dir()) {
                std::fs::remove_dir(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
            *unlinked += 1;
        } else if file_type.is_dir() {
            remove_children(&path, unlinked)?;
            std::fs::remove_dir(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Compare a shard with its master: the same relative names with the same sizes, read through the
/// shard's junctions. A shard that passes this behaves like the master for every reader.
pub fn verify(master: &Path, shard: &Path) -> std::io::Result<VerifyReport> {
    let mut expected: Vec<(String, u64)> = Vec::new();
    let mut master_links = 0usize;
    walk_files(master, "", 0, &mut expected, &mut master_links)?;
    let mut junctions = 0usize;
    let mut found: Vec<(String, u64)> = Vec::new();
    walk_files(shard, "", 0, &mut found, &mut junctions)?;
    expected.sort();
    found.sort();
    let mut report = VerifyReport {
        files: expected.len(),
        junctioned_dirs: junctions,
        ..VerifyReport::default()
    };
    for (name, size) in &expected {
        match found.binary_search_by(|(other, _)| other.cmp(name)) {
            Ok(at) => match found.get(at) {
                Some((_, have)) if have != size => report.problems.push(format!(
                    "{name}: {size} byte(s) in the master, {have} in the shard"
                )),
                _ => {}
            },
            Err(_) => report
                .problems
                .push(format!("{name}: missing in the shard")),
        }
        if report.problems.len() >= 20 {
            break;
        }
    }
    for (name, _) in &found {
        if expected
            .binary_search_by(|(other, _)| other.cmp(name))
            .is_err()
        {
            report.problems.push(format!("{name}: only in the shard"));
        }
        if report.problems.len() >= 20 {
            break;
        }
    }
    Ok(report)
}

fn walk_files(
    dir: &Path,
    prefix: &str,
    depth: u32,
    out: &mut Vec<(String, u64)>,
    junctions: &mut usize,
) -> std::io::Result<()> {
    if depth > MAX_DEPTH || out.len() >= MAX_ENTRIES {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if is_link(&path) && path.is_dir() {
            *junctions += 1;
        }
        // The type is asked of the path (which follows a junction) rather than of the entry's own
        // metadata: on Windows a junction's own metadata may not say "directory".
        if path.is_dir() {
            walk_files(&path, &rel, depth + 1, out, junctions)?;
        } else if path.is_file() {
            let size = std::fs::metadata(&path)?.len();
            out.push((rel, size));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scratch(name: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sf-shard-{}-{name}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// A synthetic master with a writable database, a writable save folder and read-only art.
    fn master(root: &Path) -> PathBuf {
        let master = root.join("Master");
        for (name, bytes) in [
            ("data/GameData.cff", b"cff".as_slice()),
            ("data/jobdata.des", b"des".as_slice()),
            ("map/campaign/a.map", b"map".as_slice()),
            ("script/p63/n1.lua", b"x = 1".as_slice()),
            ("save/slot1.sav", b"save".as_slice()),
            ("pak/sf0.pak", b"pak".as_slice()),
        ] {
            write(&master.join(name), bytes);
        }
        master
    }

    /// The shard shares directories and files, copies the writable paths, reads like its master,
    /// and a write through it stays in the shard. Removing it unlinks the junctions and leaves
    /// the master whole.
    #[test]
    fn a_shard_shares_directories_and_files_and_a_write_stays_in_it() {
        let root = scratch("share");
        let master = master(&root);
        let shard = root.join("Shard");
        let report = link_shard_with(
            &master,
            &shard,
            &["data/GameData.cff", "save"],
            Policy::default(),
        )
        .unwrap();
        // `map/`, `script/` and `pak/` are junctions; their files are never materialised. The
        // writable database is a copy, its read-only neighbour a hard link.
        if report.junctioned_dirs == 0 {
            assert!(
                !report.fallbacks.is_empty(),
                "no junction and no reason: {}",
                report.describe()
            );
        } else {
            assert_eq!(report.junctioned_dirs, 3, "{}", report.describe());
        }
        assert_eq!(report.linked_files, 1, "{}", report.describe()); // data/jobdata.des
        assert_eq!(report.copied_files, 2, "{}", report.describe()); // GameData.cff, slot1.sav
        assert!(!is_link(&shard.join("data/GameData.cff")));
        let check = verify(&master, &shard).unwrap();
        assert!(check.ok(), "{:?}", check.problems);
        assert_eq!(check.files, 6);

        // A write through the shard's copy never reaches the master.
        std::fs::write(shard.join("data/GameData.cff"), b"patched").unwrap();
        std::fs::write(shard.join("save/slot1.sav"), b"new save").unwrap();
        assert_eq!(
            std::fs::read(master.join("data/GameData.cff")).unwrap(),
            b"cff"
        );
        assert_eq!(
            std::fs::read(master.join("save/slot1.sav")).unwrap(),
            b"save"
        );

        // Removing the shard unlinks its junctions and touches nothing of the master.
        let unlinked = remove_shard(&shard).unwrap();
        assert_eq!(unlinked, report.junctioned_dirs);
        assert!(!shard.exists());
        for name in [
            "data/GameData.cff",
            "data/jobdata.des",
            "map/campaign/a.map",
            "script/p63/n1.lua",
            "save/slot1.sav",
            "pak/sf0.pak",
        ] {
            assert!(master.join(name).is_file(), "{name} survives the shard");
        }
        assert!(master.join("map/campaign").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A machine (or a caller) without junctions copies the folders and says so; with hard links
    /// off the files are copies too. The shard still reads like its master.
    #[test]
    fn without_junctions_or_links_the_shard_is_copied_and_the_report_says_so() {
        let root = scratch("fallback");
        let master = master(&root);
        let shard = root.join("Shard");
        let report = link_shard_with(
            &master,
            &shard,
            &["data/GameData.cff", "save"],
            Policy {
                junctions: false,
                links: false,
            },
        )
        .unwrap();
        assert_eq!(report.junctioned_dirs, 0);
        assert_eq!(report.linked_files, 0);
        assert_eq!(report.copied_files, 6);
        assert!(!is_link(&shard.join("map")), "a copied folder is no link");
        assert!(
            report
                .fallbacks
                .iter()
                .any(|line| line.contains("junctions switched off")),
            "{}",
            report.describe()
        );
        assert!(
            report
                .fallbacks
                .iter()
                .any(|line| line.contains("hard links switched off")),
            "{}",
            report.describe()
        );
        let check = verify(&master, &shard).unwrap();
        assert!(check.ok(), "{:?}", check.problems);
        // A copied file is separate: writing to it leaves the master alone.
        std::fs::write(shard.join("data/jobdata.des"), b"locally changed").unwrap();
        assert_eq!(
            std::fs::read(master.join("data/jobdata.des")).unwrap(),
            b"des"
        );
        remove_shard(&shard).unwrap();
        assert!(master.join("data/jobdata.des").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The corpus itself: a shard of `SPELLFORCE_INSTALL` reads exactly like its master (every
    /// relative name and size), the real database bytes are equal, and removing it leaves the
    /// master whole. Skips without the corpus, or when the target folder is on another volume
    /// (hard links need the same one; a copy of 9 GB is not a test).
    #[test]
    fn a_linked_corpus_reads_the_same_as_its_master() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
        let volume = |path: &Path| {
            path.components()
                .next()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        if volume(&install) != volume(&target) {
            println!(
                "skip: the corpus is on {} and the target on {}, so files could not be linked",
                volume(&install),
                volume(&target)
            );
            return;
        }
        let shard = target.join(format!("shared-shard-{}", std::process::id()));
        let _ = remove_shard(&shard);
        let report = link_shard(&install, &shard, &SHARD_WRITABLE).unwrap();
        let check = verify(&install, &shard).unwrap();
        assert!(check.ok(), "{:?}", check.problems);
        assert!(report.shared_entries() > 0, "{}", report.describe());
        // The database a run reads is byte for byte the master's (a copy or a hard link).
        assert_eq!(
            std::fs::read(install.join("data/GameData.cff")).unwrap(),
            std::fs::read(shard.join("data/GameData.cff")).unwrap()
        );
        // The probe set of a corpus test: the paks and the scripts resolve through the shard.
        assert_eq!(
            std::fs::read_dir(shard.join("pak")).unwrap().count(),
            std::fs::read_dir(install.join("pak")).unwrap().count()
        );
        assert!(shard.join("script").is_dir());
        let unlinked = remove_shard(&shard).unwrap();
        assert!(unlinked > 0, "{}", report.describe());
        assert!(install.join("data/GameData.cff").is_file());
        assert!(install.join("pak").is_dir());
        assert!(install.join("script").is_dir());
    }
}
