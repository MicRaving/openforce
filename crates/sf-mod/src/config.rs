// SPDX-License-Identifier: GPL-3.0-or-later
//! `mod\config.des` — the installation's mod declaration (T16.1).
//!
//! # The schema, and where it comes from
//!
//! The recovered schema (`[RW]`, `rewrite/docs/61_wf_03_mod_directory_evidence.md` §2, read
//! out of `SpellForce.exe`'s `mod` config parser at `0x0078a9d0` and its key literals in
//! `.rdata` at `0x00BCF794…0x00BCF834`) is:
//!
//! ```text
//! [ModData]
//! {
//!     [AvailableMods] { NumOfMods = <int>;  <NumOfMods> records }
//!     [InstalledMods] { NumOfMods = <int>;  <NumOfMods> indices }
//! }
//! ```
//!
//! A record's keys are `Name`, `Location`, `AssetsSize`, `AssetsMD5`, `DataSize` and
//! `DataMD5`; `Location` is the mod directory. `InstalledMods` holds indices into
//! `AvailableMods`.
//!
//! # What is *ours* here, said plainly
//!
//! The shipped installation declares **zero** mods — `gamefiles_shard/mod/config.des` (119 B)
//! carries `NumOfMods = 0` in both sections — so no real file on this machine exercises the
//! record spelling. The `[RW]` recovery names the keys but not the block spelling of the
//! per-record array (the rewrite's pseudocode writes `M[0] = { … }`, which in a DES file is
//! neither a proven header nor a proven record). This reader therefore reads the
//! `[AvailableMods]` **child blocks in source order** as the record array, and the
//! `[InstalledMods]` **child blocks in source order**, each contributing its `ID` record.
//! That spelling is a stated choice: it is the reading the DES grammar can express, it is
//! exercised only against shapes this crate itself authors, and the zero-mod shipped file
//! makes `NumOfMods` the only part of the schema with a real sample behind it.
//!
//! The parser is a *view* over the text: `sf_assets::des` is the one corpus-proven DES-family
//! reader (2,011 files), so this module adds no second grammar.

use sf_assets::des::{DesBlock, DesDocument};
use sf_core::error::{Error, ErrorKind, R};
use std::path::{Path, PathBuf};

/// The largest `mod\config.des` this reader will load. Real files are ~119 B; the bound exists
/// so a corrupt path cannot drive an allocation (`AGENTS.md`, rule "No panics on input").
pub const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// The most mods this crate will model. A real installation declares a handful; the bound
/// keeps a hostile config from growing the mount list without limit.
pub const MAX_MODS: usize = 256;

/// One `[AvailableMods]` record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModRecord {
    /// `Name` — the display name.
    pub name: String,
    /// `Location` — the mod directory, as declared (relative to the game directory).
    pub location: String,
    /// `AssetsSize` (int).
    pub assets_size: Option<u32>,
    /// `AssetsMD5` (32 chars) — the distributor's integrity manifest, never consulted by the
    /// engine's boot path (`[RW]` §4.3).
    pub assets_md5: Option<String>,
    /// `DataSize` (int, optional).
    pub data_size: Option<u32>,
    /// `DataMD5` (32 chars, optional; copied by the parser only when `DataSize != 0`).
    pub data_md5: Option<String>,
}

/// A parsed `mod\config.des`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModConfig {
    /// `[AvailableMods]/NumOfMods`, when declared. `None` is "the file did not say", which is
    /// deliberately different from a declared `0`.
    pub available_count: Option<u32>,
    /// `[InstalledMods]/NumOfMods`, when declared.
    pub installed_count: Option<u32>,
    /// The available-mod records, in source order.
    pub available: Vec<ModRecord>,
    /// The installed-mod indices, in source order (`[InstalledMods]` entries point into
    /// [`ModConfig::available`]).
    pub installed_ids: Vec<u32>,
}

impl ModConfig {
    /// Parse a `mod\config.des` image.
    pub fn parse(bytes: &[u8]) -> R<ModConfig> {
        let doc = DesDocument::parse(bytes).map_err(|e| {
            Error::new(ErrorKind::Parse)
                .context("mod/config.des did not parse")
                .context(e.to_string())
        })?;
        let root = &doc.root;
        // A config with no `[ModData]` block declares nothing; that is an outcome, not an
        // error (the shipped file has the block; a hand-made fixture need not).
        let Some(mod_data) = root.child("ModData") else {
            return Ok(ModConfig::default());
        };
        let available_block = mod_data.child("AvailableMods");
        let installed_block = mod_data.child("InstalledMods");

        let available = available_block
            .map(read_available)
            .unwrap_or_default()
            .into_iter()
            .take(MAX_MODS)
            .collect::<Vec<_>>();

        let installed_ids = installed_block
            .map(read_installed)
            .unwrap_or_default()
            .into_iter()
            .take(MAX_MODS)
            .collect::<Vec<_>>();

        Ok(ModConfig {
            available_count: available_block.and_then(|b| count_of(b, "NumOfMods")),
            installed_count: installed_block.and_then(|b| count_of(b, "NumOfMods")),
            available,
            installed_ids,
        })
    }

    /// Load and parse from disk.
    pub fn load(path: &Path) -> R<ModConfig> {
        let meta = std::fs::metadata(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("stat {}", path.display()))
                .context(e.to_string())
        })?;
        if meta.len() > MAX_CONFIG_BYTES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "{} is {} bytes; the maximum is {MAX_CONFIG_BYTES}",
                path.display(),
                meta.len()
            )));
        }
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes)
    }

    /// The installed list resolved against the available records, in `[InstalledMods]` order.
    ///
    /// An index with no `[AvailableMods]` record is returned as `None` — that is the
    /// The availables-index bounds miss (`0x0078A670`) the engine skips (`[RW]` §4.1),
    /// recorded rather than
    /// guessed away.
    pub fn installed(&self) -> Vec<(u32, Option<&ModRecord>)> {
        self.installed_ids
            .iter()
            .map(|id| (*id, self.available.get(*id as usize)))
            .collect()
    }

    /// The declared path of `mod\config.des` under a mount root.
    pub fn path_for(root: &Path) -> PathBuf {
        root.join("mod").join("config.des")
    }
}

fn read_available(block: &DesBlock) -> Vec<ModRecord> {
    block.children().map(read_record).collect()
}

fn read_record(block: &DesBlock) -> ModRecord {
    let text = |key: &str| {
        block
            .record(key)
            .map(|r| r.value.trim().to_string())
            .unwrap_or_default()
    };
    let number = |key: &str| block.record(key).and_then(|r| r.as_u32());
    ModRecord {
        name: text("Name"),
        location: text("Location"),
        assets_size: number("AssetsSize"),
        assets_md5: optional_digest(block.record("AssetsMD5").map(|r| r.value.as_str())),
        data_size: number("DataSize"),
        data_md5: optional_digest(block.record("DataMD5").map(|r| r.value.as_str())),
    }
}

/// A digest value kept only when it looks like the attested 32-character hex field; anything
/// else is recorded as `None` rather than passed through as a claim.
fn optional_digest(value: Option<&str>) -> Option<String> {
    let v = value?.trim().trim_matches('"');
    (v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit())).then(|| v.to_ascii_lowercase())
}

fn count_of(block: &DesBlock, key: &str) -> Option<u32> {
    block.record(key).and_then(|r| r.as_u32())
}

/// The installed indices: each `[InstalledMods]` child block's `ID` record, in source order.
/// When a config carries no child blocks but indexed `ID<n>` records, those are read in
/// numeric order. This spelling choice is documented in the module doc.
fn read_installed(block: &DesBlock) -> Vec<u32> {
    let mut ids: Vec<u32> = Vec::new();
    for child in block.children() {
        if let Some(id) = child.record("ID").and_then(|r| r.as_u32()) {
            ids.push(id);
            continue;
        }
        for record in child.all_records() {
            if record.key.eq_ignore_ascii_case("ID") {
                if let Some(id) = record.as_u32() {
                    ids.push(id);
                }
            }
        }
    }
    if !ids.is_empty() {
        return ids;
    }
    let mut indexed: Vec<(u64, u32)> = block
        .all_records()
        .filter_map(|r| {
            let key = r.key.trim();
            let (head, tail) = key.split_at_checked(2)?;
            if !head.eq_ignore_ascii_case("ID") || tail.is_empty() {
                return None;
            }
            let n = tail.parse::<u64>().ok()?;
            Some((n, r.as_u32()?))
        })
        .collect();
    indexed.sort_unstable();
    indexed.into_iter().map(|(_, id)| id).collect()
}
