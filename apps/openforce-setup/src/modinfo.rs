// SPDX-License-Identifier: GPL-3.0-or-later
//! What the Mods page shows about one mod, beyond its place in the list (lane mods19): its
//! details (title, author, version, description), the compatibility verdict and its reasons,
//! the files it contains (for the conflict view), whether its Steam item changed since import and
//! whether it was converted with other settings than the setup has now.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_mod::compat::{self, Context, Kind, Verdict};

use crate::mods::ModRow;

/// How many files per mod are kept for the conflict view.
const MAX_LISTED: usize = 200_000;

/// What the page knows about one mod.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub id: String,
    pub title: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub kind: Kind,
    pub verdict: Verdict,
    /// Every reason, most serious first.
    pub reasons: Vec<String>,
    /// The package or folder's size in bytes.
    pub size: u64,
    pub path: PathBuf,
    /// The Steam Workshop item it was imported from.
    pub workshop_item: Option<String>,
    /// The source's stamp when it was imported.
    pub source_stamp: Option<String>,
    /// The conversion settings it was made with.
    pub settings_key: Option<String>,
    /// Where it was imported from.
    pub source: Option<String>,
    /// Every file in the mod (lower case, `/`).
    pub files: Vec<String>,
    /// The package could not be read.
    pub problem: Option<String>,
}

fn size_of(path: &Path) -> u64 {
    if path.is_file() {
        return std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(e.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

/// Read what the page shows about `row` (a package or a folder under the install `root`).
pub fn read(root: &Path, row: &ModRow) -> Info {
    let path = {
        let p = Path::new(&row.path);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        }
    };
    let mut info = Info {
        id: row.id.clone(),
        title: row.name.clone(),
        version: row.version.clone(),
        author: String::new(),
        description: String::new(),
        kind: Kind::Overlay,
        verdict: Verdict::Compatible,
        reasons: Vec::new(),
        size: size_of(&path),
        path: path.clone(),
        workshop_item: None,
        source_stamp: None,
        settings_key: None,
        source: None,
        files: Vec::new(),
        problem: None,
    };
    // The manifest, raw (for the keys the setup writes) and parsed (for the author's fields).
    let raw: Option<serde_json::Value> = if path.is_file() {
        sf_pack::Archive::open(&path)
            .ok()
            .and_then(|a| a.read("sfmod.json").ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
    } else {
        std::fs::read(path.join("sfmod.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
    };
    if let Some(raw) = &raw {
        let text = |key: &str| raw.get(key).and_then(|v| v.as_str()).map(str::to_string);
        info.author = text("author").unwrap_or_default();
        info.description = text("description").unwrap_or_default();
        if let Some(name) = text("name") {
            info.title = name;
        }
        info.workshop_item = text("workshop_item");
        if let Some(kind) = text("kind").and_then(|k| Kind::parse(&k)) {
            info.kind = kind;
        }
        if let Some(conv) = raw.get(crate::modconv::CONVERT_KEY) {
            let c = |key: &str| conv.get(key).and_then(|v| v.as_str()).map(str::to_string);
            info.source_stamp = c("source_stamp");
            info.settings_key = c("settings");
            info.source = c("source");
            if let Some(v) = c("verdict").and_then(|v| Verdict::parse(&v)) {
                info.verdict = v;
            }
            if let Some(list) = conv.get("reasons").and_then(|v| v.as_array()) {
                info.reasons = list
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
            }
        }
    }
    // The file list, and (when the setup did not record a verdict) the analysis itself.
    let have_verdict = info.settings_key.is_some() && !info.reasons.is_empty();
    let files: Result<Box<dyn compat::Files>, String> = if path.is_file() {
        compat::OfpakFiles::open(&path).map(|f| Box::new(f) as Box<dyn compat::Files>)
    } else if path.is_dir() {
        Ok(Box::new(compat::DirFiles::new(&path)))
    } else {
        Err(format!("{} is missing", path.display()))
    };
    match files {
        Ok(files) => {
            info.files = files
                .names()
                .into_iter()
                .take(MAX_LISTED)
                .map(|n| n.replace('\\', "/").to_ascii_lowercase())
                .collect();
            if !have_verdict {
                let report = compat::analyze(files.as_ref(), &Context::default());
                info.kind = report.kind;
                info.verdict = report.verdict;
                info.reasons = report.details();
            }
        }
        Err(e) => info.problem = Some(e),
    }
    info
}

/// Read every row on a worker.
pub fn read_all(root: &Path, rows: &[ModRow]) -> BTreeMap<String, Info> {
    rows.iter().map(|r| (r.id.clone(), read(root, r))).collect()
}

/// What an imported Workshop mod has fallen behind on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stale {
    Current,
    /// The Steam item changed since the import: re-import offered.
    SourceChanged,
    /// Converted with other upscale / detail settings than the setup has now.
    SettingsChanged,
}

/// Compare a mod's recorded import with the Steam item's stamp now and the settings now.
pub fn stale(info: &Info, source_stamp_now: Option<&str>, settings_now: &str) -> Stale {
    if let (Some(then), Some(now)) = (info.source_stamp.as_deref(), source_stamp_now) {
        if then != now {
            return Stale::SourceChanged;
        }
    }
    match info.settings_key.as_deref() {
        Some(then) if then != settings_now => Stale::SettingsChanged,
        _ => Stale::Current,
    }
}

/// One path two or more enabled mods contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileConflict {
    pub path: String,
    /// The mods that contain it, in load order; the last one wins.
    pub mods: Vec<String>,
}

impl FileConflict {
    pub fn winner(&self) -> &str {
        self.mods.last().map_or("", String::as_str)
    }
}

/// Files two or more of `mods` (in load order, enabled ones only) contain. The manifest and the
/// package index are not content. Sorted by path.
pub fn file_conflicts(mods: &[(String, &[String])]) -> Vec<FileConflict> {
    let mut seen: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (id, files) in mods {
        for file in files.iter() {
            if file == "sfmod.json" || file == "contents.txt" {
                continue;
            }
            seen.entry(file.as_str()).or_default().push(id.as_str());
        }
    }
    seen.into_iter()
        .filter(|(_, ids)| ids.len() > 1)
        .map(|(path, ids)| FileConflict {
            path: path.to_string(),
            mods: ids.into_iter().map(str::to_string).collect(),
        })
        .collect()
}

/// Open a folder in the system's file browser.
pub fn open_folder(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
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

    fn info(stamp: Option<&str>, settings: Option<&str>) -> Info {
        Info {
            id: "m".into(),
            title: "m".into(),
            version: String::new(),
            author: String::new(),
            description: String::new(),
            kind: Kind::Pack,
            verdict: Verdict::Compatible,
            reasons: Vec::new(),
            size: 0,
            path: PathBuf::new(),
            workshop_item: None,
            source_stamp: stamp.map(str::to_string),
            settings_key: settings.map(str::to_string),
            source: None,
            files: Vec::new(),
            problem: None,
        }
    }

    #[test]
    fn a_changed_steam_item_or_other_settings_make_a_mod_stale() {
        let a = info(Some("100:5"), Some("upscale=x2"));
        assert_eq!(stale(&a, Some("100:5"), "upscale=x2"), Stale::Current);
        assert_eq!(stale(&a, Some("101:6"), "upscale=x2"), Stale::SourceChanged);
        assert_eq!(
            stale(&a, Some("100:5"), "upscale=-"),
            Stale::SettingsChanged
        );
        // No Steam item to compare with (an imported archive): only the settings count.
        assert_eq!(stale(&a, None, "upscale=x2"), Stale::Current);
    }

    #[test]
    fn the_later_mod_wins_each_shared_file() {
        let a: Vec<String> = ["script/p1/n1.lua", "sfmod.json", "sound/a.wav"]
            .map(String::from)
            .to_vec();
        let b: Vec<String> = ["script/p1/n1.lua", "sfmod.json", "mesh/x.msb"]
            .map(String::from)
            .to_vec();
        let c: Vec<String> = ["sound/a.wav", "script/p1/n1.lua"]
            .map(String::from)
            .to_vec();
        let list = file_conflicts(&[
            ("a".into(), a.as_slice()),
            ("b".into(), b.as_slice()),
            ("c".into(), c.as_slice()),
        ]);
        assert_eq!(list.len(), 2, "{list:?}");
        let lua = list.iter().find(|c| c.path.ends_with("n1.lua")).unwrap();
        assert_eq!(lua.mods, vec!["a", "b", "c"]);
        assert_eq!(lua.winner(), "c");
        let wav = list.iter().find(|c| c.path == "sound/a.wav").unwrap();
        assert_eq!(wav.mods, vec!["a", "c"]);
        // The manifest is not content.
        assert!(!list.iter().any(|c| c.path == "sfmod.json"));
    }
}
