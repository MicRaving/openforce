// SPDX-License-Identifier: GPL-3.0-or-later
//! A delivery's **delta patch** (`docs/spec/ASSETS-04-PACK.md`, ASSETS-04-PACK-10): one
//! `.ofpak` holding only the files a fix changed, in the namespace of the folder packs and the
//! base pack (`textures_hd/<stem>.ktx2`, `sound/...`, `script/...`). The setup installs it under
//! `<install>/patches/`; the game mounts that folder over the base pack and the folder packs,
//! below the mod layers (`sf_assets::gamedata::patch_packs`, `mount_install_base`).
//!
//! # The pack's own record
//!
//! A patch carries [`PATCH_INFO`] (`patch.json`) as an entry:
//!
//! ```json
//! {"format":"openforce.patch.v1","id":"matfix","version":3}
//! ```
//!
//! * **`id`** names the fix. Two deliveries with the same id are the same fix: installing a
//!   higher `version` replaces the older pack (and removes its file, so the stack has one copy),
//!   a lower one is refused while the newer is installed, and an equal one is replaced only when
//!   its bytes differ (a rebuilt delivery of the same version).
//! * **`version`** is a `u32`, ascending within an id.
//!
//! A pack without `patch.json` (a hand-made or first-step patch) is identified by its file stem
//! and counts as version 0; it still installs and is removed by [`remove`] through that name.
//!
//! The id is restricted to `[a-z0-9._-]`, 1..=64 bytes, so it can be a file name and the setup's
//! log line needs no escaping.
//!
//! `patch.json` itself is not a game file: the mount serves every entry by name, and no reader
//! asks for `patch.json`, so it costs one small entry. The packer writes it first in `xtask
//! package patch`.

use sf_pack::Archive;

/// The entry that names a patch and its version.
pub const PATCH_INFO: &str = "patch.json";

/// The `format` string the reader accepts.
pub const PATCH_FORMAT: &str = "openforce.patch.v1";

/// A patch's identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchInfo {
    /// The fix's name, `[a-z0-9._-]+`, at most 64 bytes.
    pub id: String,
    /// Ascending within an id.
    pub version: u32,
}

impl PatchInfo {
    /// The identity of a pack, or `None` for an id or version the format refuses.
    pub fn new(id: &str, version: u32) -> Option<PatchInfo> {
        let ok = !id.is_empty()
            && id.len() <= 64
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
        ok.then(|| PatchInfo {
            id: id.to_string(),
            version,
        })
    }

    /// The `patch.json` text: one line, deterministic (no clock, no environment).
    pub fn encode(&self) -> String {
        format!(
            "{{\"format\":\"{PATCH_FORMAT}\",\"id\":\"{}\",\"version\":{}}}\n",
            self.id, self.version
        )
    }

    /// Parse a `patch.json` text. `None` for a foreign format, a refused id or a malformed body.
    pub fn parse(bytes: &[u8]) -> Option<PatchInfo> {
        let text = std::str::from_utf8(bytes).ok()?;
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        if value.get("format").and_then(serde_json::Value::as_str)? != PATCH_FORMAT {
            return None;
        }
        let id = value.get("id").and_then(serde_json::Value::as_str)?;
        let version = value.get("version").and_then(serde_json::Value::as_u64)?;
        let version = u32::try_from(version).ok()?;
        PatchInfo::new(id, version)
    }
}

/// The identity a patch archive carries, `None` when it has no readable `patch.json`.
pub fn read(archive: &Archive) -> Option<PatchInfo> {
    PatchInfo::parse(&archive.read(PATCH_INFO).ok()?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use sf_pack::{EntryInput, PackWriter};

    #[test]
    fn a_patch_names_itself_and_refuses_a_foreign_or_malformed_record() {
        let info = PatchInfo::new("matfix", 3).unwrap();
        assert_eq!(
            info.encode(),
            "{\"format\":\"openforce.patch.v1\",\"id\":\"matfix\",\"version\":3}\n"
        );
        assert_eq!(PatchInfo::parse(info.encode().as_bytes()), Some(info));
        assert!(PatchInfo::new("Mat Fix", 1).is_none());
        assert!(PatchInfo::new("", 1).is_none());
        assert!(PatchInfo::new(&"a".repeat(65), 1).is_none());
        assert!(PatchInfo::parse(br#"{"format":"other","id":"a","version":1}"#).is_none());
        assert!(PatchInfo::parse(br#"{"format":"openforce.patch.v1","id":"a"}"#).is_none());
        assert!(PatchInfo::parse(b"not json").is_none());
    }

    #[test]
    fn the_archive_entry_is_read_and_a_pack_without_one_has_none() {
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new(
            PATCH_INFO,
            PatchInfo::new("matfix", 7).unwrap().encode().into_bytes(),
        ));
        writer.add(EntryInput::new("textures_hd/x.ktx2", vec![1u8; 80]));
        let bytes = writer.finish().unwrap();
        let dir = std::env::temp_dir().join(format!("of-patch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("p.ofpak"), bytes).unwrap();
        let archive = Archive::open(dir.join("p.ofpak")).unwrap();
        assert_eq!(read(&archive), PatchInfo::new("matfix", 7));

        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("textures_hd/x.ktx2", vec![1u8; 80]));
        std::fs::write(dir.join("q.ofpak"), writer.finish().unwrap()).unwrap();
        let archive = Archive::open(dir.join("q.ofpak")).unwrap();
        assert_eq!(read(&archive), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
