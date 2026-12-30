// SPDX-License-Identifier: GPL-3.0-or-later
//! The guard against shipped game text (GAMEDATA-UNDEAD).
//!
//! The repository holds only the project's own data. What the game ships - the Lua sources'
//! strings, the `GameData.cff` texts (chunk 2016, every language) and the script tables' lines
//! above all - is read from the player's install at run time, never committed. This module is
//! the guard: it lifts the install's text into three needle sets and walks every tracked file
//! for them.
//!
//! * **Literals** - every string literal of the install's Lua sources, twelve bytes and
//!   longer. Reference by id, key or stem (`building_darkelf_monument_main`) is allowed and
//!   stays off the list; a literal that names an install file (`script/p63/n0_....lua`) is a
//!   stem, so literals carrying a `/` stay off too.
//! * **CFF texts** - every chunk 2016 row's content in every language, twenty characters and
//!   longer, as the shipped code-page bytes and as their UTF-8 spelling (a document quotes the
//!   words, not the code page). Needles that name a file (`script/...`) stay off, like the
//!   literals'.
//! * **Script lines** - the install's script lines, whitespace-normalised. A tracked file
//!   whose eight or more non-trivial lines in a row are all shipped lines is a copied table.
//!
//! The repository test walks every tracked file through [`Shipped::scan`]; the self-test walks
//! a file in a temporary folder through the same scan, so what the self-test proves is what
//! the guard runs. A "clean" scan is one that read every file: unreadable tracked files are
//! named, never swallowed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What kind of shipped text a hit carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    /// A string literal of the install's Lua sources.
    Literal,
    /// A chunk 2016 text, any language, twenty characters and longer.
    CffText,
    /// A run of eight or more equal script lines, whitespace-normalised.
    ScriptLines,
}

/// One hit: the kind and its first forty bytes - enough to name the text, never enough to
/// re-ship it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hit {
    pub kind: Kind,
    pub evidence: String,
}

/// A quotation the repository may carry: the file, why, and at most how many hits. Every file
/// not listed fails the guard, and a listed file with more hits than allowed fails too - so a
/// new quotation is a conscious edit to the allowlist, and the lead sees it.
pub(crate) struct Allowed {
    pub path: &'static str,
    pub reason: &'static str,
    pub max: usize,
}

/// What one scan over a file list counted and found.
#[derive(Default)]
pub(crate) struct Report {
    /// Files read in full.
    pub read: usize,
    /// Files skipped as binary (a NUL byte in the first 4 KiB).
    pub binary: usize,
    /// Tracked files absent from the work tree (deleted, not yet committed).
    pub missing: usize,
    /// Files that exist but could not be read: `(file, error)`. The scan refuses to stay
    /// silent about them - "clean" must mean every file was looked at.
    pub unreadable: Vec<(String, String)>,
    /// Per file, the hits found.
    pub hits: BTreeMap<String, Vec<Hit>>,
}

/// The install's shipped text, lifted once: the byte needles (Literals and CFF texts) under a
/// twelve-byte prefix index, and the normalised script lines.
pub(crate) struct Shipped {
    needles: Vec<Vec<u8>>,
    kinds: Vec<Kind>,
    index: HashMap<[u8; 12], Vec<usize>>,
    lines: HashSet<Vec<u8>>,
}

/// Whether a candidate needle is guarded text: it has an alphanumeric byte and is prose - a
/// space (every English sentence has one) or a non-ASCII byte (German, Russian, Polish names
/// and sentences carry neither ASCII nor a space, an engine stem like `figure_hero_male` or
/// `CameraScript` carries neither either). Pure punctuation (`-----`) and identifiers the
/// project must spell to reference them stay off the list, the philosophy the module doc
/// keeps: reference by id, key or stem is allowed; the game's words are what is guarded.
fn guarded(needle: &[u8]) -> bool {
    needle.iter().any(u8::is_ascii_alphanumeric)
        && (needle.contains(&b' ') || needle.iter().any(|b| *b >= 0x80))
}

impl Shipped {
    /// Lift the shipped text of the install. Fails when the install's Lua sources or
    /// `GameData.cff` are absent or unreadable - a guard that lifted nothing guards nothing.
    pub fn lift(install: &Path) -> Result<Shipped, String> {
        let lua_root = crate::luadata::sources::root(install);
        let mut needles: Vec<(Vec<u8>, Kind)> = shipped_literals(&lua_root)?
            .into_iter()
            .map(|literal| (literal, Kind::Literal))
            .collect();
        needles.extend(
            cff_phrases(install)?
                .into_iter()
                .map(|text| (text, Kind::CffText)),
        );
        needles.retain(|(needle, _)| guarded(needle));
        needles.sort();
        needles.dedup();
        let mut index: HashMap<[u8; 12], Vec<usize>> = HashMap::new();
        for (which, (needle, _)) in needles.iter().enumerate() {
            if needle.len() < 12 {
                continue;
            }
            index.entry(key12(needle)).or_default().push(which);
        }
        let lines = shipped_lines(&lua_root)?;
        let (needles, kinds): (Vec<Vec<u8>>, Vec<Kind>) = needles.into_iter().unzip();
        Ok(Shipped {
            needles,
            kinds,
            index,
            lines,
        })
    }

    /// Every hit in one file's bytes: a byte-window walk for the needles, a line walk for the
    /// copied-table runs.
    pub fn hits_in_file(&self, bytes: &[u8]) -> Vec<Hit> {
        let mut hits = Vec::new();
        if bytes.len() >= 12 {
            for at in 0..=bytes.len() - 12 {
                let Some(window) = bytes.get(at..at + 12) else {
                    continue;
                };
                let key: [u8; 12] = window.try_into().unwrap_or([0; 12]);
                let Some(candidates) = self.index.get(&key) else {
                    continue;
                };
                for &which in candidates {
                    let needle = &self.needles[which];
                    if bytes.get(at..at + needle.len()) == Some(needle.as_slice()) {
                        hits.push(Hit {
                            kind: self.kinds[which],
                            evidence: evidence(needle),
                        });
                        break;
                    }
                }
            }
        }
        let mut run = 0usize;
        for line in bytes.split(|b| b == &b'\n') {
            let normalised = normalise(line);
            if non_trivial(&normalised) && self.lines.contains(&normalised) {
                run += 1;
                if run == 8 {
                    hits.push(Hit {
                        kind: Kind::ScriptLines,
                        evidence: evidence(&normalised),
                    });
                }
            } else {
                run = 0;
            }
        }
        hits
    }

    /// The scan over `files` - `(name shown in the report, path on disk)` - the one code path
    /// both the repository test and the self-test walk. Every existing file is read; a read
    /// failure is reported, never swallowed.
    pub fn scan(&self, files: &[(String, PathBuf)]) -> Report {
        let mut report = Report::default();
        for (name, path) in files {
            if !path.exists() {
                report.missing += 1;
                continue;
            }
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    report.unreadable.push((name.clone(), e.to_string()));
                    continue;
                }
            };
            report.read += 1;
            if bytes[..bytes.len().min(4096)].contains(&0) {
                report.binary += 1;
                continue;
            }
            let hits = self.hits_in_file(&bytes);
            if !hits.is_empty() {
                report.hits.entry(name.clone()).or_default().extend(hits);
            }
        }
        report
    }
}

/// The first forty bytes of a needle, as text (lossy: the shipped text is not UTF-8).
fn evidence(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(40)]).into_owned()
}

/// A needle's first twelve bytes, the index key; the caller checked the length.
fn key12(needle: &[u8]) -> [u8; 12] {
    let mut key = [0u8; 12];
    key.copy_from_slice(&needle[..12]);
    key
}

/// One line with every run of whitespace folded to one space.
fn normalise(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(line.len());
    let mut space = false;
    for b in line {
        if b.is_ascii_whitespace() {
            space = !out.is_empty();
        } else {
            if space {
                out.push(b' ');
                space = false;
            }
            out.push(*b);
        }
    }
    out
}

/// A line the run walk counts: ten bytes and more, at least one alphanumeric.
fn non_trivial(line: &[u8]) -> bool {
    line.len() >= 10 && line.iter().any(u8::is_ascii_alphanumeric)
}

/// The `.lua` files under `lua_root`'s `script/` folder, depth first.
fn lua_sources(lua_root: &Path, what: &str) -> Result<Vec<PathBuf>, String> {
    let script = lua_root.join("script");
    let mut stack = vec![script.clone()];
    let mut files = Vec::new();
    while let Some(folder) = stack.pop() {
        let entries =
            std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "lua") {
                files.push(path);
            }
        }
    }
    if files.is_empty() {
        return Err(format!(
            "{} holds no Lua sources ({what})",
            script.display()
        ));
    }
    Ok(files)
}

/// The shipped string literals (as bytes: the shipped text is not UTF-8), from the install's
/// Lua sources.
fn shipped_literals(lua_root: &Path) -> Result<Vec<Vec<u8>>, String> {
    let mut literals = Vec::new();
    for path in lua_sources(lua_root, "literals")? {
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut at = 0;
        while let Some(open) = bytes[at..].iter().position(|b| *b == b'"') {
            let open = at + open;
            let rest = &bytes[open + 1..];
            let close = rest.iter().position(|b| *b == b'"' || b == &b'\n');
            match close {
                Some(0) | None => {
                    at = open + 1;
                }
                Some(rel) if rest[rel - 1] == b'\\' => {
                    at = open + 1;
                }
                Some(rel) => {
                    let text = &rest[..rel];
                    let is_path = text.contains(&b'/');
                    if rel >= 12 && !is_path {
                        literals.push(text.to_vec());
                    }
                    at = open + 1 + rel + 1;
                }
            }
        }
    }
    Ok(literals)
}

/// `GameData.cff`: `shard0/data/GameData.cff` (the shard layout), else `data/GameData.cff` -
/// the two places `dbedit::model::TableDoc::load_install` reads it.
fn cff_path(install: &Path) -> Result<PathBuf, String> {
    let candidates = [
        install.join("shard0").join("data").join("GameData.cff"),
        install.join("data").join("GameData.cff"),
    ];
    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .ok_or_else(|| format!("no GameData.cff under {}", install.display()))
}

/// The chunk 2016 texts of every language, twenty characters and longer, as the shipped
/// code-page bytes and as their UTF-8 spelling. Needles that name a file (`script/...`) stay
/// off, like the literals'.
fn cff_phrases(install: &Path) -> Result<Vec<Vec<u8>>, String> {
    let path = cff_path(install)?;
    let database = sf_data::Database::load(&path)
        .map_err(|e| format!("{} does not read: {e}", path.display()))?;
    let Some(table) = database.text_table() else {
        return Err(format!("{} has no text chunk (2016)", path.display()));
    };
    let mut out = Vec::new();
    for row in table.iter() {
        let Some(language) = row.u8("LanguageID") else {
            continue;
        };
        let Some(decoded) = row.text_in("Content", language) else {
            continue;
        };
        if decoded.chars().count() < 20 {
            continue;
        }
        // The row's shipped bytes, NUL-cut: the content field is fixed-width, the padding is
        // NULs.
        let raw = row
            .raw_field("Content")
            .unwrap_or(&[])
            .split(|b| *b == 0)
            .next()
            .unwrap_or(&[])
            .to_vec();
        if !raw.contains(&b'/') {
            out.push(raw);
        }
        let utf8 = decoded.as_bytes().to_vec();
        if !utf8.contains(&b'/') {
            out.push(utf8);
        }
    }
    Ok(out)
}

/// The install's script lines, whitespace-normalised, ten bytes and longer, with at least one
/// alphanumeric: the set a copied table's eight-line run is measured against.
fn shipped_lines(lua_root: &Path) -> Result<HashSet<Vec<u8>>, String> {
    let mut out = HashSet::new();
    for path in lua_sources(lua_root, "script lines")? {
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        for line in bytes.split(|b| b == &b'\n') {
            let normalised = normalise(line);
            if non_trivial(&normalised) {
                out.insert(normalised);
            }
        }
    }
    Ok(out)
}

/// The repository's tracked files (`git ls-files`), as paths relative to the repository root;
/// without git, the working tree's files (without `.git` and `target`), also relative.
pub(crate) fn tracked_files(repo: &Path) -> Vec<String> {
    if let Ok(out) = std::process::Command::new("git")
        .current_dir(repo)
        .args(["ls-files", "-z"])
        .output()
    {
        if out.status.success() {
            return out
                .stdout
                .split(|b| b == &0)
                .filter(|p| !p.is_empty())
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect();
        }
    }
    let mut out = Vec::new();
    let mut stack = vec![repo.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                if name != ".git" && name != "target" {
                    stack.push(path);
                }
            } else if let Ok(relative) = path.strip_prefix(repo) {
                out.push(relative.to_string_lossy().into_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::{tracked_files, Allowed, Kind, Shipped};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    fn lifted() -> Option<Shipped> {
        Shipped::lift(&install()?).ok()
    }

    /// The scan finds shipped text in a file on disk: a literal from the install and a
    /// copied-table run of eight shipped lines, embedded in a file in a temporary folder and
    /// walked through the same `scan` the repository test runs - not only a buffer.
    #[test]
    fn the_scan_finds_shipped_text() {
        let Some(shipped) = lifted() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let dir = std::env::temp_dir().join(format!("undead184-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut text = b"-- an innocent file\n".to_vec();
        let needle = shipped
            .needles
            .iter()
            .find(|n| n.len() >= 12 && !n.contains(&b'/'))
            .unwrap();
        text.extend_from_slice(needle);
        text.push(b'\n');
        let line = shipped
            .lines
            .iter()
            .find(|l| l.iter().any(u8::is_ascii_alphanumeric))
            .unwrap();
        for _ in 0..8 {
            text.extend_from_slice(line);
            text.push(b'\n');
        }
        let path = dir.join("probe.txt");
        std::fs::write(&path, &text).unwrap();
        let report = shipped.scan(&[("probe.txt".to_string(), path)]);
        assert_eq!(report.read, 1);
        assert!(report.unreadable.is_empty(), "{:?}", report.unreadable);
        let hits = &report.hits["probe.txt"];
        assert!(
            hits.iter().any(|h| h.kind == Kind::Literal),
            "the embedded shipped literal is found: {hits:?}"
        );
        assert!(
            hits.iter().any(|h| h.kind == Kind::ScriptLines),
            "the copied-table run is found: {hits:?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file that exists but cannot be read is named, never swallowed: through the same
    /// `scan`, an unreadable file is reported and the readable one beside it is still scanned.
    #[test]
    fn the_scan_names_an_unreadable_file() {
        let Some(shipped) = lifted() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let dir = std::env::temp_dir().join(format!("unreadable184-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("locked.txt");
        std::fs::write(&file, b"innocent\n").unwrap();
        // A folder where the file should be: `read` fails, `exists` holds.
        let blocked = dir.join("blocked.txt");
        std::fs::create_dir_all(&blocked).unwrap();
        let report = shipped.scan(&[
            ("locked.txt".to_string(), file),
            ("blocked.txt".to_string(), blocked),
        ]);
        assert_eq!(report.read, 1);
        assert!(report.hits.is_empty(), "{:?}", report.hits);
        assert_eq!(report.unreadable.len(), 1, "{:?}", report.unreadable);
        assert_eq!(report.unreadable[0].0, "blocked.txt");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// GAMEDATA-UNDEAD item 6: no shipped game text is committed anywhere in the repository.
    /// Every tracked file - joined to the repository root, so the folder cargo runs the tests
    /// from does not matter - is read through the same scan, the counts are asserted (a scan
    /// that read nothing proved nothing), and every hit is named against the allowlist: a file
    /// the table does not list fails, a listed file with more hits than allowed fails too.
    #[test]
    fn no_shipped_text_is_committed() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(shipped) = lifted() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let files: Vec<(String, PathBuf)> = tracked_files(&repo)
            .into_iter()
            .map(|relative| {
                let path = repo.join(&relative);
                (relative, path)
            })
            .collect();
        assert!(
            files.len() >= 3000,
            "the repository lists {} tracked files",
            files.len()
        );
        let report = shipped.scan(&files);
        assert!(
            report.read >= 3000,
            "the scan read only {} of {} tracked files ({} binary, {} missing)",
            report.read,
            files.len(),
            report.binary,
            report.missing
        );
        assert!(
            report.unreadable.is_empty(),
            "tracked files that could not be read: {:?}",
            report.unreadable
        );
        let mut failures = Vec::new();
        for (file, hits) in &report.hits {
            match allowed().iter().find(|a| a.path == file) {
                Some(entry) => {
                    if hits.len() > entry.max {
                        failures.push(format!(
                            "{file} carries {} hits, the allowlist allows {} ({})",
                            hits.len(),
                            entry.max,
                            entry.reason
                        ));
                    }
                }
                None => {
                    for hit in hits.iter().take(5) {
                        failures.push(format!(
                            "{file} carries shipped text ({:?}) {:?}",
                            hit.kind, hit.evidence
                        ));
                    }
                }
            }
            if failures.len() >= 100 {
                break;
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The quotations the repository carries, with the reason and the maximum hit count: a new
    /// file, or a file whose hits grow past its maximum, fails the guard and edits this table
    /// consciously. Filled from the guard's own listing (`list_every_hit`); the first round's
    /// appendices, which quoted the hits, are not committed any more - the evidence lives
    /// uncommitted under `target/undead184/`.
    fn allowed() -> Vec<Allowed> {
        vec![
    Allowed { path: "CHANGELOG.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "apps/editor/src/campaign/dialog.rs", reason: "own error wording that coincides with a shipped message fragment", max: 2 },
    Allowed { path: "apps/editor/src/campaign/scripts.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "apps/editor/src/catalog/kinds/tests.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "apps/editor/src/cinematic/edit.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "apps/editor/src/cinematic/parse.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 5 },
    Allowed { path: "apps/editor/src/cinematic/player.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "apps/editor/src/cinematic/view.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "apps/editor/src/cinematic/writer.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "apps/editor/src/dbedit/loot.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "apps/editor/src/dbedit/model.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 2 },
    Allowed { path: "apps/openforce/scenarios/ai_change_goal.scn", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "apps/openforce/scenarios/auras_r70.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/dialog_keys.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/dialog_portraits.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/fixtures/scripts/change_goal_clan4.lua", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "apps/openforce/scenarios/golden/mp_rejoin/mp_rejoin_lost.json", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/hud_r70_monument.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/icons_r70_status.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 2 },
    Allowed { path: "apps/openforce/scenarios/lang_word25.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/portrait_effects.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/predefined_r47.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/predefined_sotp_r47.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/pregame_r40.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 2 },
    Allowed { path: "apps/openforce/scenarios/quest201_de.scn", reason: "a scenario fixture quotes the shipped text it plays (the portal name the quest line shows)", max: 1 },
    Allowed { path: "apps/openforce/scenarios/restore_coldmark.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 2 },
    Allowed { path: "apps/openforce/scenarios/restore_hirin.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 2 },
    Allowed { path: "apps/openforce/scenarios/restore_quest740.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/restore_wares.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/restore_wares_pack.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/rts26_team_notice.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 6 },
    Allowed { path: "apps/openforce/scenarios/shell_r65_confirm.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 3 },
    Allowed { path: "apps/openforce/scenarios/talk_r47.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/talkend_r47.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/tips170_sheet.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 1 },
    Allowed { path: "apps/openforce/scenarios/tower_shooter.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 2 },
    Allowed { path: "apps/openforce/scenarios/trade_merchant.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 2 },
    Allowed { path: "apps/openforce/scenarios/widgets17_trade_4k.scn", reason: "a scenario fixture quotes the shipped text it plays", max: 2 },
    Allowed { path: "apps/openforce/src/ingame.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "apps/openforce/src/ingame/tests.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "apps/openforce/src/play/mp.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 3 },
    Allowed { path: "apps/openforce/src/play/notices.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 3 },
    Allowed { path: "apps/openforce/src/play/rtsplay.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 8 },
    Allowed { path: "apps/openforce/src/play/sync.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 2 },
    Allowed { path: "apps/openforce/src/shell.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "apps/openforce/src/shell/freegame.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 3 },
    Allowed { path: "apps/openforce/src/shell/saving.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 4 },
    Allowed { path: "apps/openforce/tests/shell_smoke.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "assets/mods/restored-content/script/p208/restore_rewards.lua", reason: "the add-on matches the shipped misspelled reward flags it repairs, Prinzessin1..5Befreit and Wolfcamp1..7Zerstoert with their trailing spaces, by their exact names", max: 12 },
    Allowed { path: "assets/mods/restored-content/sfmod.json", reason: "the mod's own description names the expansion chapter it repairs", max: 1 },
    // assets/mods/restored-content/data/wares/2016.json was here with 633 hits (owner decision
    // pending): the item names shipped the game's own line names. Since RESTORE-02-35 the rows
    // name the install's text rows (`{"install_text": <id>}`) and the file carries none of the
    // game's words, so the entry is gone; the guard proves it by finding nothing.
    Allowed { path: "crates/sf-audio/src/cues.rs", reason: "own error wording that coincides with a shipped message fragment", max: 2 },
    Allowed { path: "crates/sf-audio/src/speech.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 5 },
    Allowed { path: "crates/sf-audio/src/stream.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-data/src/strings.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "crates/sf-data/tests/database.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-data/tests/language.rs", reason: "a test quotes the shipped text it asserts against", max: 6 },
    Allowed { path: "crates/sf-face/src/g2p.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "crates/sf-face/tests/align_corpus.rs", reason: "a test quotes the shipped text it asserts against", max: 3 },
    Allowed { path: "crates/sf-face/tests/lipsync.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-game/src/campaign.rs", reason: "a test quotes the portal names it matches against the install's text", max: 3 },
    Allowed { path: "crates/sf-game/src/rts/catalog.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "crates/sf-game/src/rts/upgrades.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 2 },
    Allowed { path: "crates/sf-game/src/spells/families.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 2 },
    Allowed { path: "crates/sf-game/src/spells/mod.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "crates/sf-game/src/spells/scenarios.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "crates/sf-game/tests/heroes.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-game/tests/party_r47_handover.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-game/tests/party_r47_items.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-game/tests/race_values.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-game/tests/spells_selfcast_r62.rs", reason: "a test quotes the shipped text it asserts against", max: 2 },
    Allowed { path: "crates/sf-image/tests/textures.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-map/src/views.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "crates/sf-map/tests/placement_gate.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-modrepo/src/root.rs", reason: "own error wording that coincides with a shipped message fragment", max: 2 },
    Allowed { path: "crates/sf-modrepo/src/trust.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-render/tests/dress_corpus.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-render/tests/metal_corpus.rs", reason: "own error wording that coincides with a shipped message fragment", max: 5 },
    Allowed { path: "crates/sf-render/tests/scene.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-render/tests/textures.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-script/examples/instance_surface_scan.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-script/examples/member_surface_scan.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-script/src/host.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-script/src/instance_surface_table.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-script/src/interproc_scan.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-script/src/member_scan.rs", reason: "own error wording that coincides with a shipped message fragment", max: 2 },
    Allowed { path: "crates/sf-script/src/member_surface_table.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-script/tests/host.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-scriptapi/src/pump.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 2 },
    Allowed { path: "crates/sf-scriptapi/tests/eloni_first_visit_fires.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-scriptapi/tests/gds_a_replay.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-scriptapi/tests/ghost_respawn.rs", reason: "a test quotes the shipped text it asserts against", max: 2 },
    Allowed { path: "crates/sf-scriptapi/tests/liannon_fish.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-scriptapi/tests/lost_rewards.rs", reason: "a test quotes the shipped reward flag name with its trailing space that it asserts against", max: 6 },
    Allowed { path: "crates/sf-scriptapi/tests/object_dialogs_final.rs", reason: "a test quotes the shipped text it asserts against", max: 1 },
    Allowed { path: "crates/sf-scriptapi/tests/persist_roundtrip_all.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-scriptapi/tests/restore_addons.rs", reason: "a test quotes the shipped text it asserts against", max: 2 },
    Allowed { path: "crates/sf-ui/assets/own_text.json", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 5 },
    Allowed { path: "crates/sf-ui/src/charwin.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "crates/sf-ui/src/dialog.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 4 },
    Allowed { path: "crates/sf-ui/src/endgame.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 9 },
    Allowed { path: "crates/sf-ui/src/freegame.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 3 },
    Allowed { path: "crates/sf-ui/src/hud.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 2 },
    Allowed { path: "crates/sf-ui/src/loading.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf-ui/src/mod_ui.rs", reason: "own error wording that coincides with a shipped message fragment", max: 2 },
    Allowed { path: "crates/sf-ui/src/pregame.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "crates/sf-ui/src/quest_maps.rs", reason: "a test quotes the longest portal label it wraps", max: 2 },
    Allowed { path: "crates/sf-ui/src/questbook.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 2 },
    Allowed { path: "crates/sf-ui/src/save_load.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 2 },
    Allowed { path: "crates/sf-ui/src/spelltip.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 3 },
    Allowed { path: "crates/sf-ui/src/trade.rs", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 3 },
    Allowed { path: "crates/sf-ui/src/travel.rs", reason: "a test quotes the shipped text it asserts against", max: 2 },
    Allowed { path: "crates/sf-ui/tests/hud_capture.rs", reason: "a test quotes the shipped text it asserts against", max: 3 },
    Allowed { path: "crates/sf-walk/src/plan.rs", reason: "own error wording that coincides with a shipped message fragment", max: 2 },
    Allowed { path: "crates/sf2-script/src/game_world.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "crates/sf2-script/src/runtime/state.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/KB-GAP.md", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/KB-IMPL-RTS.md", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/MODS.md", reason: "a short quotation as evidence in a document", max: 2 },
    Allowed { path: "docs/PARITY.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/audit/unimpaudit130/UNIMPLEMENTED.proposed.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/audit/unimpaudit130/unimpaudit130.csv", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/design/editor-audit-1221.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/design/ui-redesign/uimock135.md", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/kb/INDEX-app.md", reason: "a short quotation as evidence in a document", max: 2 },
    Allowed { path: "docs/kb/INDEX-misc.md", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/kb/INDEX-net.md", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/kb/INDEX-render.md", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/kb/INDEX-script.md", reason: "own error wording that coincides with a shipped message fragment", max: 2 },
    Allowed { path: "docs/kb/INDEX-ui.md", reason: "a short quotation as evidence in a document", max: 4 },
    Allowed { path: "docs/kb/app.jsonl", reason: "a short quotation as evidence in a document", max: 2 },
    Allowed { path: "docs/kb/misc.jsonl", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/kb/net.jsonl", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/kb/render.jsonl", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/kb/script.jsonl", reason: "own error wording that coincides with a shipped message fragment", max: 2 },
    Allowed { path: "docs/kb/ui.jsonl", reason: "a short quotation as evidence in a document", max: 4 },
    Allowed { path: "docs/sf2/SF2-PLAN-REVIEW.md", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "docs/spec/CAMPAIGN-CHAIN.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/COMBAT-01.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/CUTSCENE-01.md", reason: "a short quotation as evidence in a document", max: 3 },
    Allowed { path: "docs/spec/DIALOG-01.md", reason: "a short quotation as evidence in a document", max: 4 },
    Allowed { path: "docs/spec/FACE-01.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/FIG-STAT.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/FREEGAME-01.md", reason: "a short quotation as evidence in a document", max: 6 },
    Allowed { path: "docs/spec/HERO-01.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/HINTS-01.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/ITEM-01.md", reason: "a short quotation as evidence in a document", max: 17 },
    Allowed { path: "docs/spec/LANG-01.md", reason: "a short quotation as evidence in a document", max: 2 },
    Allowed { path: "docs/spec/LOOT-01.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/MAP-01.md", reason: "a short quotation as evidence in a document", max: 5 },
    Allowed { path: "docs/spec/MOD-02-CUSTOM-CAMPAIGNS.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/MP-01.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/PLAY-01.md", reason: "a short quotation as evidence in a document", max: 2 },
    Allowed { path: "docs/spec/QUEST-01.md", reason: "a short quotation as evidence in a document", max: 3 },
    Allowed { path: "docs/spec/RENDER-01.md", reason: "a short quotation as evidence in a document", max: 8 },
    Allowed { path: "docs/spec/RENDER-03-WEATHER.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/RENDER-06-FIGURES.md", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "docs/spec/RESTORE-01.md", reason: "a short quotation as evidence in a document", max: 2 },
    Allowed { path: "docs/spec/RESTORE-02.md", reason: "a short quotation as evidence in a document", max: 20 },
    Allowed { path: "docs/spec/RESTORE-03.md", reason: "a short quotation as evidence in a document", max: 11 },
    Allowed { path: "docs/spec/RTS-01.md", reason: "a short quotation as evidence in a document", max: 6 },
    Allowed { path: "docs/spec/SAVE-01.md", reason: "a short quotation as evidence in a document", max: 6 },
    Allowed { path: "docs/spec/SCRIPT-01.md", reason: "a short quotation as evidence in a document", max: 8 },
    Allowed { path: "docs/spec/SCRIPT-02.md", reason: "a short quotation as evidence in a document", max: 2 },
    Allowed { path: "docs/spec/SF2-SCRIPT.md", reason: "own error wording that coincides with a shipped message fragment", max: 4 },
    Allowed { path: "docs/spec/SPELL-01.md", reason: "a short quotation as evidence in a document", max: 4 },
    Allowed { path: "docs/spec/UI-01.md", reason: "a short quotation as evidence in a document", max: 59 },
    Allowed { path: "tools/restore/gen_restored_wares.py", reason: "own wording, equal to the shipped one on purpose (parity) or by coincidence; the comments and specs carry the evidence", max: 1 },
    Allowed { path: "tools/trace/GDS-TRACE.md", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "tools/trace/gds_decode.py", reason: "a short quotation as evidence in a document", max: 1 },
    Allowed { path: "xtask/src/kb/coverage.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
    Allowed { path: "xtask/src/native.rs", reason: "own error wording that coincides with a shipped message fragment", max: 1 },
        ]
    }

    /// GAMEDATA-UNDEAD item 3, the lead's listing: every hit over the whole repository, written
    /// to `target/undead184/shipped-hits.md` - per file, the size, the counts by kind and the
    /// first forty characters of the first hits. The ledger's input, never an assertion.
    #[test]
    #[ignore = "a listing for the ledger, not an assertion; run once"]
    fn list_every_hit() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(shipped) = lifted() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let files: Vec<(String, PathBuf)> = tracked_files(&repo)
            .into_iter()
            .map(|relative| {
                let path = repo.join(&relative);
                (relative, path)
            })
            .collect();
        let report = shipped.scan(&files);
        let out =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/undead184/shipped-hits.md");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let mut text = String::from("# Shipped-text hits over the whole repository\n\n");
        text.push_str(&format!(
            "files: {} tracked, {} read, {} binary, {} missing, {} unreadable\n\n",
            files.len(),
            report.read,
            report.binary,
            report.missing,
            report.unreadable.len()
        ));
        for (file, hits) in &report.hits {
            let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
            for hit in hits {
                *kinds
                    .entry(match hit.kind {
                        Kind::Literal => "literal",
                        Kind::CffText => "cff text",
                        Kind::ScriptLines => "script lines",
                    })
                    .or_default() += 1;
            }
            let size = std::fs::metadata(repo.join(file))
                .map(|m| m.len())
                .unwrap_or(0);
            text.push_str(&format!(
                "- `{file}` ({} bytes): {} hits ({})\n",
                size,
                hits.len(),
                kinds
                    .into_iter()
                    .map(|(kind, count)| format!("{kind} {count}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            for hit in hits.iter().take(3) {
                text.push_str(&format!("  - {:?}\n", hit.evidence));
            }
            if hits.len() > 3 {
                text.push_str(&format!("  - and {} more\n", hits.len() - 3));
            }
        }
        std::fs::write(&out, text).unwrap();
        println!("wrote {}", out.display());
    }

    /// For the lead's history rewrite: every blob on `main` that `origin/main` does not have -
    /// ever existed, deleted ones included - that carries shipped text by the same three
    /// checks. The blobs are read in one `git cat-file --batch` stream over the object list of
    /// `git rev-list --objects --filter=object:type=blob`; the listing goes to
    /// `target/undead184/shipped-history-blobs.md` (object, size, path, counts, first
    /// evidence). Never an assertion.
    #[test]
    #[ignore = "a listing for the lead's history rewrite; run once"]
    fn list_history_blobs_with_copied_data() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(shipped) = lifted() else {
            println!("skip: SPELLFORCE_INSTALL is absent or unreadable");
            return;
        };
        let run = |args: &[&str], stdin_path: Option<&Path>| -> Option<Vec<u8>> {
            use std::io::Read;
            use std::process::{Command, Stdio};
            let mut command = Command::new("git");
            command.current_dir(&repo).args(args).stdout(Stdio::piped());
            match stdin_path {
                Some(path) => {
                    let file = std::fs::File::open(path).ok()?;
                    command.stdin(Stdio::from(file));
                }
                None => {
                    command.stdin(Stdio::null());
                }
            }
            let mut child = command.spawn().ok()?;
            let mut out = Vec::new();
            child.stdout.take()?.read_to_end(&mut out).ok()?;
            let _ = child.wait().ok();
            Some(out)
        };
        // Which objects ever existed on main that origin/main does not have.
        let Some(out) = run(
            &[
                "rev-list",
                "--objects",
                "--filter=object:type=blob",
                "origin/main..main",
            ],
            None,
        ) else {
            println!("skip: git could not list origin/main..main");
            return;
        };
        let mut objects: Vec<(String, String)> = Vec::new();
        for line in String::from_utf8_lossy(&out).lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (oid, path) = line.split_once(' ').unwrap_or((line, ""));
            if oid.len() == 40 {
                objects.push((oid.to_string(), path.to_string()));
            }
        }
        // One batch stream: `oid type size` then the bytes, for every object asked for. The
        // oids go through a file, so a big object list cannot deadlock the pipe.
        let feed = objects
            .iter()
            .map(|(oid, _)| oid.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let feed_path =
            std::env::temp_dir().join(format!("undead184-gitin-{}", std::process::id()));
        if std::fs::write(&feed_path, feed.as_bytes()).is_err() {
            println!("skip: could not write the oid feed");
            return;
        }
        let out = run(&["cat-file", "--batch"], Some(&feed_path));
        let _ = std::fs::remove_file(&feed_path);
        let Some(out) = out else {
            println!("skip: git cat-file --batch failed");
            return;
        };
        let mut blobs: Vec<(String, String, Vec<u8>)> = Vec::new();
        {
            let mut at = 0usize;
            let bytes = &out;
            while at < bytes.len() {
                let Some(end) = bytes[at..].iter().position(|b| *b == b'\n') else {
                    break;
                };
                let header = String::from_utf8_lossy(&bytes[at..at + end]).into_owned();
                at += end + 1;
                let mut parts = header.split_whitespace();
                let oid = parts.next().unwrap_or("").to_string();
                let kind = parts.next().unwrap_or("");
                let size: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                if kind != "blob" || at + size > bytes.len() {
                    at += size + 1;
                    continue;
                }
                let content = bytes[at..at + size].to_vec();
                at += size + 1;
                let path = objects
                    .iter()
                    .find(|(o, _)| o == &oid)
                    .map(|(_, p)| p.clone())
                    .unwrap_or_default();
                blobs.push((oid, path, content));
            }
        }
        let mut text = String::from(
            "# Blobs with shipped text ever committed on main, not on origin/main\n\n",
        );
        let mut carrying = 0usize;
        for (oid, path, content) in &blobs {
            if content[..content.len().min(4096)].contains(&0) {
                continue;
            }
            let hits = shipped.hits_in_file(content);
            if hits.is_empty() {
                continue;
            }
            carrying += 1;
            let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
            for hit in &hits {
                *kinds
                    .entry(match hit.kind {
                        Kind::Literal => "literal",
                        Kind::CffText => "cff text",
                        Kind::ScriptLines => "script lines",
                    })
                    .or_default() += 1;
            }
            text.push_str(&format!(
                "- {} {} bytes `{}`: {} hits ({})\n",
                oid,
                content.len(),
                path,
                hits.len(),
                kinds
                    .into_iter()
                    .map(|(kind, count)| format!("{kind} {count}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            for hit in hits.iter().take(3) {
                text.push_str(&format!("  - {:?}\n", hit.evidence));
            }
            if hits.len() > 3 {
                text.push_str(&format!("  - and {} more\n", hits.len() - 3));
            }
        }
        text.push_str(&format!(
            "\n{} blobs ever committed on main beyond origin/main, {} carry shipped text\n",
            blobs.len(),
            carrying
        ));
        let out = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/undead184/shipped-history-blobs.md");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        std::fs::write(&out, text).unwrap();
        println!("wrote {}", out.display());
    }
}
