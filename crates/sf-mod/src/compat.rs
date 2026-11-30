// SPDX-License-Identifier: GPL-3.0-or-later
//! Mod compatibility analysis (lane mods19): what a mod *is*, and whether OpenForce can run it.
//!
//! The setup's Mods page shows one verdict per mod - **compatible**, **partly**, **incompatible**
//! or **not needed** (OpenForce already has what the mod adds) - with reasons a player can read.
//! Everything here is pure: a mod is read through the [`Files`] trait (a folder, a `.pak`, an
//! in-memory set for tests) and nothing is written.
//!
//! # What is checked, and against what
//!
//! * **Scripts** (`*.lua`, source or Lua 4 bytecode) are scanned for the engine names they use.
//!   The names are looked up in the engine's own register (`sf_script::surface::SURFACE`, 757
//!   tolua declarations, and the host globals `sf_script::host`): a name only the original's UI
//!   classes carry (`CMnu*`, `CUi*`, `CAppMenu`, `Screen`, `Ui*` form helpers) belongs to Lua-built
//!   screens, which OpenForce never runs - it draws its own native screens
//!   (`docs/spec/UI-01.md`, UI-01-01: the shipped screens are C++-built, Lua only drives a demo
//!   form). A script that replaces one of the original's boot or UI scripts is reported too. The
//!   condition and action classes of the state-machine scripts are checked against
//!   `sf_scriptapi::api` (`Exact`/`Draft`/`Stub`/`Missing`).
//! * **Native code** (`.asi`, `.dll`, `.exe`, ...) is never loaded (`docs/MODS.md` 5).
//! * **`GameData.cff`** is parsed with `sf_data::Database`; a file that does not parse, or a chunk
//!   whose record size is not the one OpenForce reads, is a finding.
//! * **File types** OpenForce cannot read are listed (ignored files).
//!
//! A *not needed* verdict is a table of native features ([`NATIVE_FEATURES`]): the mod's only
//! engine effect is something OpenForce does itself, and the finding names how to use it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_script::host;
use sf_script::surface::SURFACE;
use sf_scriptapi::api::{status_of, Status, GDS_CLASSES};

use crate::scripts::{is_sfsf_asi_bootstrap, LUA_DUMP_SIGNATURE};

/// The largest file this analysis reads into memory.
pub const MAX_READ: usize = 8 * 1024 * 1024;
/// The largest `.cff` read (the shipped database is 101 MB).
pub const MAX_CFF: usize = 256 * 1024 * 1024;
/// The most files one mod is analysed over (a bound for a hostile archive).
pub const MAX_FILES: usize = 200_000;

/// What a mod is, in the way the setup has to treat it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Assets only (textures, models, sounds): loaded as files, nothing to run.
    Pack,
    /// Scripts, data rows or tuning layered over the game.
    Overlay,
    /// A custom campaign: its own maps (and scripts) in a folder of their own.
    Campaign,
    /// Replaces the game's database and/or the original maps ("SpellForce Resurrection" style:
    /// unpacked over the game folder).
    Overhaul,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Pack => "asset pack",
            Kind::Overlay => "mod",
            Kind::Campaign => "custom campaign",
            Kind::Overhaul => "overhaul",
        }
    }

    /// The word written into `sfmod.json` (`"kind"`).
    pub fn key(self) -> &'static str {
        match self {
            Kind::Pack => "pack",
            Kind::Overlay => "overlay",
            Kind::Campaign => "campaign",
            Kind::Overhaul => "overhaul",
        }
    }

    pub fn parse(text: &str) -> Option<Kind> {
        match text.trim().to_ascii_lowercase().as_str() {
            "pack" => Some(Kind::Pack),
            "overlay" | "mod" => Some(Kind::Overlay),
            "campaign" => Some(Kind::Campaign),
            "overhaul" => Some(Kind::Overhaul),
            _ => None,
        }
    }
}

/// The verdict shown next to a mod.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Everything it contains is something OpenForce reads and runs.
    Compatible,
    /// OpenForce has what the mod adds natively; the mod itself does nothing it needs.
    NotNeeded,
    /// Some of it works; the reasons say what does not.
    Partly,
    /// It cannot work here.
    Incompatible,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Compatible => "compatible",
            Verdict::NotNeeded => "not needed",
            Verdict::Partly => "partly",
            Verdict::Incompatible => "incompatible",
        }
    }

    /// The word [`Verdict::label`] wrote.
    pub fn parse(text: &str) -> Option<Verdict> {
        [
            Verdict::Compatible,
            Verdict::NotNeeded,
            Verdict::Partly,
            Verdict::Incompatible,
        ]
        .into_iter()
        .find(|v| v.label() == text.trim())
    }
}

/// How one finding weighs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Information; changes nothing.
    Note,
    /// OpenForce has this natively.
    Native,
    /// Part of the mod will not work.
    Partly,
    /// The mod cannot work.
    Incompatible,
}

/// What a finding is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    Scripts,
    Ui,
    NativeCode,
    Database,
    Files,
    Maps,
}

/// One reason, in a sentence a player understands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub topic: Topic,
    pub text: String,
}

/// The analysis of one mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub kind: Kind,
    pub verdict: Verdict,
    pub findings: Vec<Finding>,
    /// Files seen.
    pub files: usize,
}

impl Report {
    /// The one line shown beside the badge.
    pub fn one_line(&self) -> String {
        let pick = |level: Level| self.findings.iter().find(|f| f.level == level);
        let main = match self.verdict {
            Verdict::Compatible => None,
            Verdict::NotNeeded => pick(Level::Native),
            Verdict::Partly => pick(Level::Partly),
            Verdict::Incompatible => pick(Level::Incompatible),
        };
        match main {
            Some(f) => f.text.clone(),
            None => format!("a {} OpenForce can load", self.kind.label()),
        }
    }

    /// Every finding, most serious first, as lines for a details view.
    pub fn details(&self) -> Vec<String> {
        let mut sorted: Vec<&Finding> = self.findings.iter().collect();
        // What makes the verdict comes first: for "not needed" that is the native feature.
        let first = |f: &Finding| self.verdict == Verdict::NotNeeded && f.level == Level::Native;
        sorted.sort_by_key(|f| (std::cmp::Reverse(first(f)), std::cmp::Reverse(f.level)));
        sorted.iter().map(|f| f.text.clone()).collect()
    }
}

/// The files of a mod, read the same way whether it is a folder, a `.pak` or a test set.
pub trait Files {
    /// Every file, as `/`-separated relative paths (any case).
    fn names(&self) -> Vec<String>;
    /// A file's bytes, at most `max` of them (`None`: unreadable or absent).
    fn read(&self, name: &str, max: usize) -> Option<Vec<u8>>;
}

/// An in-memory file set (tests and archives that were already unpacked into memory).
#[derive(Default)]
pub struct MemFiles(pub BTreeMap<String, Vec<u8>>);

impl MemFiles {
    pub fn with(mut self, name: &str, bytes: &[u8]) -> MemFiles {
        self.0.insert(name.to_string(), bytes.to_vec());
        self
    }
}

impl Files for MemFiles {
    fn names(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, name: &str, max: usize) -> Option<Vec<u8>> {
        let want = norm(name);
        self.0
            .iter()
            .find(|(k, _)| norm(k) == want)
            .map(|(_, v)| v.iter().copied().take(max).collect())
    }
}

/// A folder on the disk.
pub struct DirFiles {
    root: PathBuf,
}

impl DirFiles {
    pub fn new(root: &Path) -> DirFiles {
        DirFiles {
            root: root.to_path_buf(),
        }
    }
}

impl Files for DirFiles {
    fn names(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(rel) = path.strip_prefix(&self.root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                    if out.len() >= MAX_FILES {
                        return out;
                    }
                }
            }
        }
        out.sort();
        out
    }
    fn read(&self, name: &str, max: usize) -> Option<Vec<u8>> {
        use std::io::Read;
        let file = std::fs::File::open(self.root.join(name)).ok()?;
        let mut buf = Vec::new();
        file.take(max as u64).read_to_end(&mut buf).ok()?;
        Some(buf)
    }
}

/// A game `.pak` (a Workshop item's `assets.pak`).
pub struct PakFiles {
    vfs: sf_io::vfs::Vfs,
}

impl PakFiles {
    pub fn open(path: &Path) -> Result<PakFiles, String> {
        let mut vfs = sf_io::vfs::Vfs::new();
        vfs.add_pak("", path).map_err(|e| e.to_string())?;
        Ok(PakFiles { vfs })
    }
}

impl Files for PakFiles {
    fn names(&self) -> Vec<String> {
        self.vfs
            .keys()
            .into_iter()
            .take(MAX_FILES)
            .map(str::to_string)
            .collect()
    }
    fn read(&self, name: &str, max: usize) -> Option<Vec<u8>> {
        let bytes = self.vfs.read_virtual(name).ok()?;
        Some(bytes.into_iter().take(max).collect())
    }
}

/// A mod package (`.ofpak`), read in place.
pub struct OfpakFiles {
    archive: sf_pack::Archive,
}

impl OfpakFiles {
    pub fn open(path: &Path) -> Result<OfpakFiles, String> {
        sf_pack::Archive::open(path)
            .map(|archive| OfpakFiles { archive })
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

impl Files for OfpakFiles {
    fn names(&self) -> Vec<String> {
        self.archive
            .entries()
            .iter()
            .take(MAX_FILES)
            .map(|e| e.name.clone())
            .filter(|n| n != "contents.txt")
            .collect()
    }
    fn read(&self, name: &str, max: usize) -> Option<Vec<u8>> {
        let entry = self.archive.entry(name)?;
        if entry.original_size > max as u64 {
            return None;
        }
        self.archive.read_entry(entry).ok()
    }
}

/// Several sources as one (a mod folder that also holds a `assets.pak`).
pub struct Layered(pub Vec<Box<dyn Files>>);

impl Files for Layered {
    fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = self.0.iter().flat_map(|f| f.names()).collect();
        out.sort();
        out.dedup();
        out
    }
    fn read(&self, name: &str, max: usize) -> Option<Vec<u8>> {
        self.0.iter().rev().find_map(|f| f.read(name, max))
    }
}

/// What the caller knows beyond the mod.
#[derive(Default)]
pub struct Context<'a> {
    /// Every global the installed game's own scripts define (when known): a call to a name that is
    /// neither this, the engine's register nor the mod's own is then reported.
    pub known_globals: Option<&'a BTreeSet<String>>,
}

fn norm(name: &str) -> String {
    name.replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn extension(name: &str) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    match file.rfind('.') {
        Some(i) => file.get(i + 1..).unwrap_or("").to_ascii_lowercase(),
        None => String::new(),
    }
}

/// Native code: loaded by the operating system, never by OpenForce.
const NATIVE_EXTENSIONS: [&str; 7] = ["asi", "dll", "exe", "so", "dylib", "bat", "cmd"];
/// Files that carry no game content (readme, preview, licence).
const HARMLESS: [&str; 14] = [
    "txt", "md", "rtf", "pdf", "url", "html", "htm", "jpg", "jpeg", "gif", "log", "lnk", "nfo",
    "doc",
];
/// Everything the engine and the converter read: assets, scripts, data, packs.
const READABLE: [&str; 41] = [
    "msb", "bor", "bsi", "msh", "dds", "tga", "png", "bmp", "ktx2", "wav", "mp3", "ogg", "flac",
    "opus", "lua", "cff", "map", "des", "ini", "conf", "json", "pak", "ofpak", "glb", "bik", "mp4",
    "webm", "fnt", "xml", "csv", "sav", "scn", "mod", "bin", "sgd", "psd", "tfx", "sdb", "cfg",
    "lst", "sem",
];

/// What the game does for a mod's `.cff` file name: the full database or an overlay.
fn is_full_database_name(name: &str) -> bool {
    norm(name)
        .rsplit('/')
        .next()
        .is_some_and(|f| f == "gamedata.cff")
}

/// Engine scripts the original boots by name; OpenForce does not run them (it initialises the
/// matching part natively), so a mod replacing one changes nothing here.
fn boot_script_kind(file: &str) -> Option<&'static str> {
    let lower = file.to_ascii_lowercase();
    if lower.starts_with("ui") {
        return Some("a screen script of the original's Lua UI");
    }
    for (prefix, what) in [
        ("con", "a boot script"),
        ("drw", "a drawing-engine script"),
        ("snd", "a sound-engine script"),
        ("editor", "an editor script"),
        ("effectlist", "the effect list"),
    ] {
        if lower.starts_with(prefix) && lower != "conuserinit.lua" {
            return Some(what);
        }
    }
    None
}

/// Native features: what a mod's engine call gives the player, and where OpenForce has it.
pub struct NativeFeature {
    /// The engine names that mean this feature.
    pub names: &'static [&'static str],
    pub feature: &'static str,
    /// How the player reaches it in OpenForce.
    pub how: &'static str,
}

/// Game speed: `AppSession:SetTimeMultiplier` is a script-side debug call in the original (no stock
/// option, CORE-01); OpenForce's developer menu has the same control. The 0.25x-8x choices are
/// `apps/openforce/src/play/devmenu/mod.rs` (`SPEED_LABELS`).
pub const NATIVE_FEATURES: &[NativeFeature] = &[NativeFeature {
    names: &["SetTimeMultiplier", "ModulateTimeMultiplier"],
    feature: "game speed",
    how: "press Ctrl+Insert in a game for the developer menu and change \"Game speed\" (0.25x to 8x) with Left/Right",
}];

// ---- the engine's names -----------------------------------------------------------------

/// Whether a class of the register belongs to the original's Lua-built UI.
fn is_ui_class(class: &str) -> bool {
    class.starts_with("CMnu") || class.starts_with("CUi") || class == "CAppMenu"
}

/// The names the register gives, by kind.
struct Engine {
    /// Method name -> classes carrying it.
    methods: BTreeMap<&'static str, Vec<&'static str>>,
    /// Free-function names.
    free: BTreeSet<&'static str>,
}

impl Engine {
    fn build() -> Engine {
        let mut methods: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
        let mut free = BTreeSet::new();
        for entry in SURFACE.iter() {
            match entry.class {
                Some(class) => methods.entry(entry.name).or_default().push(class),
                None => {
                    free.insert(entry.name);
                }
            }
        }
        Engine { methods, free }
    }

    /// A method name only the UI classes carry.
    fn ui_method(&self, name: &str) -> bool {
        self.methods
            .get(name)
            .is_some_and(|classes| !classes.is_empty() && classes.iter().all(|c| is_ui_class(c)))
    }

    fn game_method(&self, name: &str) -> bool {
        self.methods
            .get(name)
            .is_some_and(|classes| classes.iter().any(|c| !is_ui_class(c)))
    }
}

/// Globals that exist in the Lua 4 standard library, or that every script may use.
const LUA_BUILTINS: &[&str] = &[
    "and",
    "break",
    "do",
    "else",
    "elseif",
    "end",
    "for",
    "function",
    "if",
    "in",
    "local",
    "nil",
    "not",
    "or",
    "repeat",
    "return",
    "then",
    "until",
    "while",
    "self",
    "this",
    "arg",
    "call",
    "assert",
    "dofile",
    "dostring",
    "error",
    "foreach",
    "foreachi",
    "getglobal",
    "getn",
    "gsub",
    "setglobal",
    "next",
    "print",
    "rawget",
    "rawset",
    "tonumber",
    "tostring",
    "type",
    "tinsert",
    "tremove",
    "sort",
    "strlen",
    "strsub",
    "strlower",
    "strupper",
    "strrep",
    "strfind",
    "strbyte",
    "strchar",
    "format",
    "getinfo",
    "tag",
    "settag",
    "settagmethod",
    "gettagmethod",
    "newtag",
    "random",
    "randomseed",
    "floor",
    "ceil",
    "abs",
    "min",
    "max",
    "sqrt",
    "sin",
    "cos",
    "tan",
    "mod",
    "pow",
    "rad",
    "deg",
    "log",
    "log10",
    "exp",
    "atan",
    "atan2",
    "asin",
    "acos",
    "PI",
    "date",
    "clock",
    "time",
    "openfile",
    "closefile",
    "readfrom",
    "writeto",
    "appendto",
    "read",
    "write",
    "remove",
    "rename",
    "tmpname",
    "getenv",
    "execute",
    "flush",
    "seek",
    "_G",
    "_VERSION",
    "_ALERT",
    "_ERRORMESSAGE",
    "_TRACEBACK",
    "_INPUT",
    "_OUTPUT",
    "_STDIN",
    "_STDOUT",
    "_STDERR",
    "tolua",
    "cast",
    "new",
    "delete",
    "string",
    "table",
    "math",
    "io",
    "os",
    "TRUE",
    "FALSE",
    "true",
    "false",
];

// ---- scanning a Lua file ----------------------------------------------------------------

/// What a script's text mentions.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct LuaNames {
    /// `owner`, `name`: every `Owner:name` / `Owner.name` / bare `name` seen (owner empty if none).
    pub uses: BTreeSet<(String, String)>,
    /// Names the script defines (`function name`, `name = ...`).
    pub defined: BTreeSet<String>,
    /// The script is a compiled Lua 4 chunk: names come from its constant strings.
    pub bytecode: bool,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Read the names a Lua file uses. Source files are lexed (comments and strings skipped); a Lua 4
/// bytecode chunk is read for its identifier-shaped constant strings.
pub fn scan_lua(bytes: &[u8]) -> LuaNames {
    let mut out = LuaNames::default();
    if bytes.starts_with(&LUA_DUMP_SIGNATURE) {
        out.bytecode = true;
        let mut run = Vec::new();
        for &b in bytes.iter().chain(std::iter::once(&0u8)) {
            if is_ident(b) {
                run.push(b);
                continue;
            }
            if run.len() >= 3 && run.first().is_some_and(|f| is_ident_start(*f)) {
                out.uses
                    .insert((String::new(), String::from_utf8_lossy(&run).into_owned()));
            }
            run.clear();
        }
        return out;
    }
    let n = bytes.len();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut i = 0usize;
    let mut owner = String::new();
    let mut after_function = false;
    let mut prev_ident = String::new();
    let mut prev_sep = false;
    while i < n {
        let b = at(i);
        // Comments.
        if b == b'-' && at(i + 1) == b'-' {
            i += 2;
            if at(i) == b'[' && at(i + 1) == b'[' {
                while i < n && !(at(i) == b']' && at(i + 1) == b']') {
                    i += 1;
                }
                i += 2;
            } else {
                while i < n && at(i) != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        // Strings.
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            while i < n && at(i) != quote && at(i) != b'\n' {
                if at(i) == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            prev_sep = false;
            owner.clear();
            continue;
        }
        if b == b'[' && at(i + 1) == b'[' {
            i += 2;
            while i < n && !(at(i) == b']' && at(i + 1) == b']') {
                i += 1;
            }
            i += 2;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            while i < n && is_ident(at(i)) {
                i += 1;
            }
            let word = String::from_utf8_lossy(bytes.get(start..i).unwrap_or(&[])).into_owned();
            let own = if prev_sep {
                owner.clone()
            } else {
                String::new()
            };
            if after_function {
                out.defined.insert(word.clone());
                after_function = false;
            } else {
                // `name =` at statement level defines a global.
                let mut j = i;
                while at(j) == b' ' || at(j) == b'\t' {
                    j += 1;
                }
                if at(j) == b'=' && at(j + 1) != b'=' && own.is_empty() {
                    out.defined.insert(word.clone());
                }
                out.uses.insert((own, word.clone()));
            }
            if word == "function" {
                after_function = true;
            }
            owner = word.clone();
            prev_ident = word;
            prev_sep = false;
            continue;
        }
        if (b == b':' || b == b'.') && !prev_ident.is_empty() && at(i + 1) != b'.' {
            prev_sep = true;
            i += 1;
            continue;
        }
        if !b.is_ascii_whitespace() {
            prev_sep = false;
            prev_ident.clear();
            owner.clear();
        } else if prev_sep {
            // `Owner: name` with a blank: keep the link.
        }
        i += 1;
    }
    out
}

// ---- the analysis -----------------------------------------------------------------------

struct Collector {
    findings: Vec<Finding>,
}

impl Collector {
    fn add(&mut self, level: Level, topic: Topic, text: String) {
        if !self.findings.iter().any(|f| f.text == text) {
            self.findings.push(Finding { level, topic, text });
        }
    }
}

fn list_some(names: &[String], limit: usize) -> String {
    let shown: Vec<&str> = names.iter().take(limit).map(String::as_str).collect();
    if names.len() > limit {
        format!("{} and {} more", shown.join(", "), names.len() - limit)
    } else {
        shown.join(", ")
    }
}

/// Classify a mod from its files.
pub fn analyze(files: &dyn Files, ctx: &Context<'_>) -> Report {
    let names = files.names();
    let lowered: Vec<String> = names.iter().map(|n| norm(n)).collect();
    let has = |pred: &dyn Fn(&str) -> bool| lowered.iter().any(|n| pred(n));
    let mut c = Collector {
        findings: Vec::new(),
    };

    // ---- what it is
    let cffs: Vec<&String> = lowered.iter().filter(|n| extension(n) == "cff").collect();
    let maps: Vec<&String> = lowered.iter().filter(|n| extension(n) == "map").collect();
    let original_map_folder = |n: &str| {
        let mut parts = n.split('/');
        let first = parts.next().unwrap_or("");
        let second = parts.next().unwrap_or("");
        (first == "map") && matches!(second, "campaign" | "campaign2" | "campaign3" | "multi")
    };
    let replaces_maps = maps.iter().any(|m| original_map_folder(m));
    let custom_maps = maps.iter().any(|m| !original_map_folder(m));
    let campaign_json = lowered
        .iter()
        .any(|n| n.starts_with("sfsf/campaigns/") && extension(n) == "json");
    let full_db = cffs.iter().any(|n| is_full_database_name(n));
    let scripts: Vec<&String> = lowered.iter().filter(|n| extension(n) == "lua").collect();
    let overlay_files = has(&|n| {
        n == "sfmod.json"
            || n == "tuning.conf"
            || (n.starts_with("data/") && extension(n) == "json")
    });
    let kind = if full_db || replaces_maps {
        Kind::Overhaul
    } else if campaign_json || custom_maps {
        Kind::Campaign
    } else if !scripts.is_empty() || !cffs.is_empty() || overlay_files {
        Kind::Overlay
    } else {
        Kind::Pack
    };
    match kind {
        Kind::Overhaul => c.add(
            Level::Note,
            Topic::Maps,
            if full_db && replaces_maps {
                "an overhaul: it replaces the game's database and the original maps".to_string()
            } else if full_db {
                "an overhaul: it replaces the game's database (GameData.cff)".to_string()
            } else {
                "an overhaul: it replaces the original campaign maps".to_string()
            },
        ),
        Kind::Campaign => c.add(
            Level::Note,
            Topic::Maps,
            "a custom campaign: its maps run through the Custom Campaigns screen".to_string(),
        ),
        _ => {}
    }

    // ---- native code
    let native: Vec<String> = names
        .iter()
        .filter(|n| NATIVE_EXTENSIONS.contains(&extension(n).as_str()))
        .cloned()
        .collect();
    let mut sfsf_bootstrap = false;
    for (name, lower) in names.iter().zip(&lowered) {
        if extension(lower) == "lua" && lower.rsplit('/').next() == Some("conuserinit.lua") {
            if let Some(bytes) = files.read(name, MAX_READ) {
                if is_sfsf_asi_bootstrap(&bytes) {
                    sfsf_bootstrap = true;
                }
            }
        }
    }
    if sfsf_bootstrap {
        c.add(
            Level::Native,
            Topic::NativeCode,
            "installs the SFSF framework (a native sfsf.asi): OpenForce has its own SFSF-compatible \
             custom campaigns and never loads native code, so the installer is skipped"
                .to_string(),
        );
    } else if !native.is_empty() {
        c.add(
            Level::Incompatible,
            Topic::NativeCode,
            format!(
                "contains native code ({}): OpenForce never loads .asi/.dll plugins",
                list_some(&native, 3)
            ),
        );
    }

    // ---- the database
    for (name, lower) in names.iter().zip(&lowered) {
        if extension(lower) != "cff" {
            continue;
        }
        match files.read(name, MAX_CFF) {
            None => c.add(
                Level::Incompatible,
                Topic::Database,
                format!("{name} could not be read"),
            ),
            Some(bytes) => match sf_data::Database::parse(&bytes) {
                Err(e) => c.add(
                    Level::Incompatible,
                    Topic::Database,
                    format!(
                        "{name} is not a database OpenForce can read ({})",
                        short(&e.to_string())
                    ),
                ),
                Ok(db) => {
                    let odd: Vec<String> = db
                        .tables
                        .iter()
                        .filter(|t| t.variant != 0 || !t.trailing.is_empty())
                        .map(|t| t.id.to_string())
                        .collect();
                    if odd.is_empty() {
                        c.add(
                            Level::Note,
                            Topic::Database,
                            format!(
                                "{name}: {} tables, {} rows, read with the layout OpenForce knows",
                                db.tables.len(),
                                db.total_records()
                            ),
                        );
                    } else {
                        c.add(
                            Level::Partly,
                            Topic::Database,
                            format!(
                                "{name}: chunk(s) {} have a record layout OpenForce does not know; \
                                 those rows are read with a remainder and may be wrong",
                                list_some(&odd, 6)
                            ),
                        );
                    }
                    if !db.undecoded.is_empty() && !is_full_database_name(lower) {
                        let ids: Vec<String> =
                            db.undecoded.iter().map(|u| u.id.to_string()).collect();
                        c.add(
                            Level::Note,
                            Topic::Database,
                            format!(
                                "{name}: chunk(s) {} are carried but not decoded",
                                list_some(&ids, 6)
                            ),
                        );
                    }
                }
            },
        }
    }

    // ---- scripts
    let engine = Engine::build();
    let mut ui_names: BTreeSet<String> = BTreeSet::new();
    let mut native_hits: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let mut other_engine: BTreeSet<String> = BTreeSet::new();
    let mut unresolved: BTreeSet<String> = BTreeSet::new();
    let mut gds_missing: BTreeSet<String> = BTreeSet::new();
    let mut gds_stub: BTreeSet<String> = BTreeSet::new();
    let mut replaced_boot: Vec<String> = Vec::new();
    let mut ui_scripts = 0usize;
    let mut any_bytecode = false;
    for (name, lower) in names.iter().zip(&lowered) {
        if extension(lower) != "lua" {
            continue;
        }
        let file = lower.rsplit('/').next().unwrap_or(lower);
        let top_level = lower.starts_with("script/") && lower.matches('/').count() == 1;
        if top_level {
            if let Some(what) = boot_script_kind(file) {
                replaced_boot.push(format!("{file} ({what})"));
                if file.starts_with("ui") {
                    ui_scripts += 1;
                }
            }
        }
        let Some(bytes) = files.read(name, MAX_READ) else {
            continue;
        };
        if is_sfsf_asi_bootstrap(&bytes) {
            continue;
        }
        let scan = scan_lua(&bytes);
        any_bytecode |= scan.bytecode;
        for (owner, word) in &scan.uses {
            if scan.defined.contains(word) || LUA_BUILTINS.contains(&word.as_str()) {
                continue;
            }
            // Gds condition and action classes.
            if GDS_CLASSES.contains(&word.as_str()) || GDS_CLASSES.contains(&owner.as_str()) {
                let class = if GDS_CLASSES.contains(&word.as_str()) {
                    word
                } else {
                    owner
                };
                match status_of(class) {
                    Status::Missing => {
                        gds_missing.insert(class.clone());
                    }
                    Status::Stub => {
                        gds_stub.insert(class.clone());
                    }
                    _ => {}
                }
                continue;
            }
            let ui_owner = owner == "Screen"
                || owner == "Application"
                || owner.starts_with("CMnu")
                || owner.starts_with("CUi")
                || owner == "CAppMenu";
            let ui_word = word == "Screen"
                || word == "Application"
                || word.starts_with("CMnu")
                || word.starts_with("CUi")
                || word == "CAppMenu"
                || word.starts_with("kMnu_")
                || word.starts_with("INP_")
                || (word.starts_with("Ui")
                    && word
                        .chars()
                        .nth(2)
                        .is_some_and(|ch| ch.is_ascii_uppercase()))
                || (!ui_owner && engine.ui_method(word) && !engine.game_method(word));
            if ui_owner || ui_word {
                if !matches!(word.as_str(), "new" | "cast") {
                    ui_names.insert(word.clone());
                }
                continue;
            }
            if let Some(i) = NATIVE_FEATURES
                .iter()
                .position(|f| f.names.contains(&word.as_str()))
            {
                native_hits.entry(i).or_default().insert(word.clone());
                continue;
            }
            if engine.game_method(word)
                || engine.free.contains(word.as_str())
                || host::is_host_name(word)
                || host::is_host_name(owner)
            {
                other_engine.insert(word.clone());
                continue;
            }
            if let Some(known) = ctx.known_globals {
                if !word.starts_with("OnGlobalShortcut") && !known.contains(word) {
                    // Only a call-looking name is worth a line: lower-case locals are noise.
                    if word.chars().next().is_some_and(char::is_uppercase) && owner.is_empty() {
                        unresolved.insert(word.clone());
                    }
                }
            }
        }
    }
    if ui_scripts > 0 || !replaced_boot.is_empty() {
        c.add(
            if ui_scripts > 0 {
                Level::Partly
            } else {
                Level::Note
            },
            if ui_scripts > 0 {
                Topic::Ui
            } else {
                Topic::Scripts
            },
            format!(
                "replaces {} of the original's engine scripts: OpenForce initialises that part \
                 natively and ignores the file",
                list_some(&replaced_boot, 3)
            ),
        );
    }
    let has_ui = !ui_names.is_empty();
    if has_ui {
        let shown: Vec<String> = ui_names.iter().cloned().collect();
        c.add(
            Level::Incompatible,
            Topic::Ui,
            format!(
                "builds its own screens, buttons or key shortcuts with the original's Lua UI \
                 ({}); OpenForce draws its own native screens and never runs those scripts",
                list_some(&shown, 4)
            ),
        );
    }
    for (index, hits) in &native_hits {
        let Some(feature) = NATIVE_FEATURES.get(*index) else {
            continue;
        };
        let used: Vec<String> = hits.iter().cloned().collect();
        c.add(
            Level::Native,
            Topic::Scripts,
            format!(
                "adds {} ({}): OpenForce has it - {}",
                feature.feature,
                list_some(&used, 2),
                feature.how
            ),
        );
    }
    if !gds_missing.is_empty() {
        let list: Vec<String> = gds_missing.iter().cloned().collect();
        c.add(
            Level::Partly,
            Topic::Scripts,
            format!(
                "uses script conditions/actions OpenForce does not implement yet ({}): they read \
                 false or do nothing",
                list_some(&list, 4)
            ),
        );
    }
    if !gds_stub.is_empty() {
        let list: Vec<String> = gds_stub.iter().cloned().collect();
        c.add(
            Level::Partly,
            Topic::Scripts,
            format!(
                "uses script conditions/actions OpenForce only answers with a fixed value ({})",
                list_some(&list, 4)
            ),
        );
    }
    if !unresolved.is_empty() {
        let list: Vec<String> = unresolved.iter().cloned().collect();
        c.add(
            Level::Partly,
            Topic::Scripts,
            format!(
                "calls functions neither the game's scripts nor OpenForce provide ({})",
                list_some(&list, 4)
            ),
        );
    }
    if !scripts.is_empty() && !has_ui && gds_missing.is_empty() && unresolved.is_empty() {
        c.add(
            Level::Note,
            Topic::Scripts,
            if other_engine.is_empty() {
                format!(
                    "{} script(s) that use only the language itself",
                    scripts.len()
                )
            } else {
                format!(
                    "{} script(s) calling {} engine function(s) OpenForce's script host knows; a \
                     call it cannot carry out is logged as a \"script gap\"",
                    scripts.len(),
                    other_engine.len()
                )
            },
        );
    }
    if any_bytecode {
        c.add(
            Level::Note,
            Topic::Scripts,
            "some scripts are compiled Lua 4 chunks: their names were read from the constants, \
             so the script check is approximate"
                .to_string(),
        );
    }

    // ---- file types OpenForce cannot read
    let mut unknown: BTreeMap<String, usize> = BTreeMap::new();
    for lower in &lowered {
        let ext = extension(lower);
        if ext.is_empty()
            || READABLE.contains(&ext.as_str())
            || HARMLESS.contains(&ext.as_str())
            || NATIVE_EXTENSIONS.contains(&ext.as_str())
            || lower == "contents.txt"
        {
            continue;
        }
        *unknown.entry(ext).or_insert(0) += 1;
    }
    if !unknown.is_empty() {
        let list: Vec<String> = unknown.iter().map(|(e, n)| format!(".{e} x{n}")).collect();
        c.add(
            Level::Partly,
            Topic::Files,
            format!(
                "files OpenForce does not know how to read are ignored ({})",
                list_some(&list, 5)
            ),
        );
    }

    // ---- the verdict
    let worst = c
        .findings
        .iter()
        .map(|f| f.level)
        .max()
        .unwrap_or(Level::Note);
    let native_feature = c.findings.iter().any(|f| f.level == Level::Native);
    // The mod's only trouble is its own screens/keys, and OpenForce has what it is for.
    let only_ui_blocks = c
        .findings
        .iter()
        .filter(|f| f.level >= Level::Partly)
        .all(|f| f.topic == Topic::Ui);
    let partly = c.findings.iter().any(|f| f.level == Level::Partly);
    let verdict = if worst == Level::Incompatible && !(native_feature && only_ui_blocks) {
        Verdict::Incompatible
    } else if partly && !(native_feature && only_ui_blocks) {
        Verdict::Partly
    } else if native_feature {
        Verdict::NotNeeded
    } else {
        Verdict::Compatible
    };
    let files_seen = names.len();
    Report {
        kind,
        verdict,
        findings: c.findings,
        files: files_seen,
    }
}

fn short(text: &str) -> String {
    text.chars().take(120).collect()
}

/// Analyse a mod folder or `.pak` file on disk. A folder that also holds an `assets.pak` is read
/// as the folder plus the pak (the later layer wins).
pub fn analyze_path(path: &Path, ctx: &Context<'_>) -> Result<Report, String> {
    if path.is_dir() {
        let mut layers: Vec<Box<dyn Files>> = vec![Box::new(DirFiles::new(path))];
        for pak in ["assets.pak", "Assets.pak"] {
            let p = path.join(pak);
            if p.is_file() {
                layers.insert(0, Box::new(PakFiles::open(&p)?));
                break;
            }
        }
        Ok(analyze(&Layered(layers), ctx))
    } else if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
    {
        Ok(analyze(&PakFiles::open(path)?, ctx))
    } else if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ofpak"))
    {
        Ok(analyze(&OfpakFiles::open(path)?, ctx))
    } else {
        Err(format!("{} is not a folder or a .pak", path.display()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn lua(src: &str) -> Vec<u8> {
        src.as_bytes().to_vec()
    }

    #[test]
    fn an_asset_only_mod_is_a_compatible_pack() {
        let files = MemFiles::default()
            .with("mesh/tree.msb", b"x")
            .with("sound/a.wav", b"x")
            .with("readme.txt", b"hello");
        let r = analyze(&files, &Context::default());
        assert_eq!(r.kind, Kind::Pack);
        assert_eq!(r.verdict, Verdict::Compatible);
    }

    #[test]
    fn native_code_is_incompatible_and_says_why() {
        let files = MemFiles::default()
            .with("sfsf.asi", b"MZ")
            .with("script/a.lua", &lua("x = 1"));
        let r = analyze(&files, &Context::default());
        assert_eq!(r.verdict, Verdict::Incompatible);
        assert!(r.one_line().contains("native code"), "{}", r.one_line());
    }

    #[test]
    fn an_unreadable_file_type_makes_a_mod_partly() {
        let files = MemFiles::default()
            .with("mesh/tree.msb", b"x")
            .with("extra/thing.xyz", b"x");
        let r = analyze(&files, &Context::default());
        assert_eq!(r.verdict, Verdict::Partly);
        assert!(r.one_line().contains(".xyz"));
    }

    #[test]
    fn ui_scripts_are_incompatible() {
        let src = "function Go()\n  b = CMnuButton:new()\n  b:SetCaption(\"+\")\n  UiCreateForm(def)\nend\n";
        let files = MemFiles::default().with("script/x.lua", &lua(src));
        let r = analyze(&files, &Context::default());
        assert_eq!(r.verdict, Verdict::Incompatible);
        assert!(r.one_line().contains("Lua UI"), "{}", r.one_line());
    }

    #[test]
    fn a_plain_script_calling_the_engine_is_compatible() {
        let src = "-- comment CMnuButton\nfunction F()\n  local s = \"UiCreateForm\"\n  x = getn(t)\nend\n";
        let files = MemFiles::default().with("script/p5/n1.lua", &lua(src));
        let r = analyze(&files, &Context::default());
        assert_eq!(r.verdict, Verdict::Compatible, "{:?}", r.findings);
    }

    #[test]
    fn the_scanner_skips_comments_and_strings_and_finds_owners() {
        let n = scan_lua(b"-- Foo()\nx = \"Bar()\"\nAppSession:SetTimeMultiplier(2)\n");
        assert!(n
            .uses
            .contains(&("AppSession".to_string(), "SetTimeMultiplier".to_string())));
        assert!(!n.uses.iter().any(|(_, w)| w == "Foo" || w == "Bar"));
        assert!(n.defined.contains("x"));
    }

    #[test]
    fn a_speed_key_mod_is_not_needed() {
        // The shape of the real item: UI scaffolding around SetTimeMultiplier.
        let src = "function Plus()\n AppSession:SetTimeMultiplier(2)\nend\n\
                   b = CMnuButton:new()\nUiCreateGlobalShortcut(t)\nplus.OnClick = Application:MakeCallbackConsole(\"Plus\")\n";
        let files = MemFiles::default().with("script/timecontrolmod.lua", &lua(src));
        let r = analyze(&files, &Context::default());
        assert_eq!(r.verdict, Verdict::NotNeeded, "{:?}", r.findings);
        assert!(r.one_line().contains("Ctrl+Insert"), "{}", r.one_line());
    }

    #[test]
    fn replacing_an_original_ui_script_is_reported() {
        let files = MemFiles::default().with("script/uigamemenu.lua", &lua("x = 1"));
        let r = analyze(&files, &Context::default());
        assert_eq!(r.verdict, Verdict::Partly);
        assert!(r.details().iter().any(|d| d.contains("uigamemenu.lua")));
    }

    #[test]
    fn a_broken_database_is_incompatible() {
        let files = MemFiles::default().with("data/GameData.cff", b"not a database at all");
        let r = analyze(&files, &Context::default());
        assert_eq!(r.verdict, Verdict::Incompatible);
        assert_eq!(r.kind, Kind::Overhaul);
    }

    #[test]
    fn kinds_follow_the_files() {
        let campaign = MemFiles::default().with("sfsf/campaigns/x.json", b"{}");
        assert_eq!(analyze(&campaign, &Context::default()).kind, Kind::Campaign);
        let custom = MemFiles::default().with("map/mycamp/start.map", b"x");
        assert_eq!(analyze(&custom, &Context::default()).kind, Kind::Campaign);
        let orig = MemFiles::default().with("map/campaign/000_greyfell.map", b"x");
        assert_eq!(analyze(&orig, &Context::default()).kind, Kind::Overhaul);
        let overlay = MemFiles::default().with("sfmod.json", b"{}");
        assert_eq!(analyze(&overlay, &Context::default()).kind, Kind::Overlay);
        for k in [Kind::Pack, Kind::Overlay, Kind::Campaign, Kind::Overhaul] {
            assert_eq!(Kind::parse(k.key()), Some(k));
        }
    }

    #[test]
    fn an_unknown_helper_is_reported_only_when_the_game_scripts_are_known() {
        let files =
            MemFiles::default().with("script/a.lua", &lua("function F()\n Mystery()\nend\n"));
        let unknown = analyze(&files, &Context::default());
        assert_eq!(unknown.verdict, Verdict::Compatible);
        let known: BTreeSet<String> = ["Other".to_string()].into();
        let r = analyze(
            &files,
            &Context {
                known_globals: Some(&known),
            },
        );
        assert_eq!(r.verdict, Verdict::Partly);
        assert!(r.one_line().contains("Mystery"));
    }

    #[test]
    fn a_missing_script_class_is_partly() {
        let missing: Vec<&&str> = GDS_CLASSES
            .iter()
            .filter(|c| status_of(c) == Status::Missing)
            .collect();
        if let Some(class) = missing.first() {
            let src = format!("function F()\n x = {class}:new()\nend\n");
            let files = MemFiles::default().with("script/a.lua", &lua(&src));
            let r = analyze(&files, &Context::default());
            assert_eq!(r.verdict, Verdict::Partly, "{:?}", r.findings);
        }
    }

    #[test]
    fn the_real_workshop_time_control_item_is_not_needed() {
        let pak = Path::new(
            r"D:\Program Files\Steam\steamapps\workshop\content\39540\3483794328\assets.pak",
        );
        if !pak.is_file() {
            return;
        }
        let r = analyze_path(pak, &Context::default()).unwrap();
        assert_eq!(r.kind, Kind::Overlay);
        assert_eq!(r.verdict, Verdict::NotNeeded, "{:#?}", r.findings);
        assert!(r.one_line().contains("Ctrl+Insert"));
        assert!(
            r.details().iter().any(|d| d.contains("Lua UI")),
            "{:#?}",
            r.findings
        );
    }

    #[test]
    fn the_real_original_database_is_read_with_the_known_layout() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            return;
        };
        let cff = Path::new(&install).join("data").join("GameData.cff");
        if !cff.is_file() {
            return;
        }
        let bytes = std::fs::read(&cff).unwrap();
        let files = MemFiles::default().with("data/GameData.cff", &bytes);
        let r = analyze(&files, &Context::default());
        assert_eq!(r.kind, Kind::Overhaul);
        assert_ne!(r.verdict, Verdict::Incompatible, "{:#?}", r.findings);
    }
}
