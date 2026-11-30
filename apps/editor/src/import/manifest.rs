// SPDX-License-Identifier: GPL-3.0-or-later
//! `imports.json`: where every imported file came from.
//!
//! The file sits in the mod folder and lists one record per target path: the source file's name
//! and hash, the target path inside the mod, the licence, the author, the attribution text and the
//! date. Importing a source onto an existing target replaces that target's record, so the file
//! always says who made what is in the mod now.
//!
//! The file is JSON with a schema tag, read with a size cap and a list cap, and unknown fields are
//! refused so a typo in a hand edit is reported instead of dropped.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{Error, MAX_ATTRIBUTION_BYTES, MAX_FIELD_BYTES};

/// The schema tag the file carries.
pub const SCHEMA: &str = "openforce.imports.v1";

/// The file's name in the mod folder.
pub const FILE_NAME: &str = "imports.json";

/// The largest manifest read, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;

/// The most records one manifest holds.
pub const MAX_RECORDS: usize = 16_384;

/// One imported file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRecord {
    /// The source file's name (not its folder).
    pub source_name: String,
    /// FNV-1a 64 of the source bytes, 16 lower-case hex digits.
    pub source_hash: String,
    /// The file the import made, relative to the mod folder, `/` separated.
    pub target: String,
    /// `texture`, `audio` or `model`.
    pub kind: String,
    pub licence: String,
    pub author: String,
    /// The credit line; empty when none is needed.
    #[serde(default)]
    pub attribution: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// The second file written beside the target, relative to the mod folder: a BC4/BC5 sidecar of
    /// a grey or normal-map texture, or a skinned model's `.bsi` palette. Absent for a colour
    /// texture, a static model, and every record an older build wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidecar: Option<String>,
    /// A model's own textures, relative to the mod folder (`texture/<stem>.dds`): the images its
    /// materials name. Empty for the other kinds and for every record an older build wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub textures: Vec<String>,
}

/// The records of one mod.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportManifest {
    /// [`SCHEMA`]; checked on read.
    pub schema: String,
    pub imports: Vec<ImportRecord>,
}

impl Default for ImportManifest {
    fn default() -> Self {
        Self {
            schema: SCHEMA.to_string(),
            imports: Vec::new(),
        }
    }
}

/// Whether `target` is a relative, `/`-separated path with no empty, `.` or `..` part.
pub fn is_valid_target(target: &str) -> bool {
    !target.is_empty()
        && target.len() <= 1024
        && !target.contains('\\')
        && !target.contains(':')
        && target
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

impl ImportRecord {
    /// Check the fields a hand-edited or corrupt file could get wrong.
    pub fn validate(&self) -> Result<(), Error> {
        let bad = |m: &str| Error::Manifest(format!("{}: {m}", self.target));
        if !is_valid_target(&self.target) {
            return Err(Error::Manifest(format!(
                "'{}' is not a relative path inside the mod",
                self.target
            )));
        }
        if self.source_name.is_empty() || self.source_name.len() > MAX_FIELD_BYTES {
            return Err(bad("source name missing or too long"));
        }
        if self.source_hash.len() != 16 || !self.source_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(bad("source hash is not 16 hex digits"));
        }
        if super::Kind::from_label(&self.kind).is_none() {
            return Err(bad("kind is neither texture nor audio"));
        }
        if self.licence.trim().is_empty() || self.licence.len() > MAX_FIELD_BYTES {
            return Err(bad("licence missing or too long"));
        }
        if self.author.trim().is_empty() || self.author.len() > MAX_FIELD_BYTES {
            return Err(bad("author missing or too long"));
        }
        if self.attribution.len() > MAX_ATTRIBUTION_BYTES {
            return Err(bad("attribution too long"));
        }
        if !is_date(&self.date) {
            return Err(bad("date is not YYYY-MM-DD"));
        }
        if let Some(sidecar) = &self.sidecar {
            if !is_valid_target(sidecar) || sidecar == &self.target {
                return Err(bad("sidecar is not another relative path inside the mod"));
            }
        }
        for texture in &self.textures {
            if !is_valid_target(texture) || *texture == self.target {
                return Err(bad("a texture is not another relative path inside the mod"));
            }
            if self.sidecar.as_deref() == Some(texture.as_str()) {
                return Err(bad("a texture is also the record's sidecar"));
            }
            if self.textures.iter().filter(|t| *t == texture).count() > 1 {
                return Err(bad("a texture is listed twice"));
            }
        }
        Ok(())
    }
}

/// `YYYY-MM-DD` with plausible digits.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, &c)| match i {
            4 | 7 => c == b'-',
            _ => c.is_ascii_digit(),
        })
}

impl ImportManifest {
    /// An empty manifest.
    pub fn new() -> Self {
        Self::default()
    }

    /// The record for a target path, if any.
    pub fn find(&self, target: &str) -> Option<&ImportRecord> {
        self.imports.iter().find(|r| r.target == target)
    }

    /// Drop the record for a target path and return it, if there was one.
    pub fn take(&mut self, target: &str) -> Option<ImportRecord> {
        let at = self.imports.iter().position(|r| r.target == target)?;
        Some(self.imports.remove(at))
    }

    /// Add a record, replacing the one with the same target. Returns whether one was replaced.
    pub fn record(&mut self, record: ImportRecord) -> Result<bool, Error> {
        record.validate()?;
        if let Some(slot) = self.imports.iter_mut().find(|r| r.target == record.target) {
            *slot = record;
            return Ok(true);
        }
        if self.imports.len() >= MAX_RECORDS {
            return Err(Error::Manifest(format!(
                "{FILE_NAME} already holds {MAX_RECORDS} records"
            )));
        }
        self.imports.push(record);
        Ok(false)
    }

    /// The JSON text: two-space indentation, fields in declaration order.
    pub fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string_pretty(self)
            .map(|mut s| {
                s.push('\n');
                s
            })
            .map_err(|e| Error::Manifest(format!("{FILE_NAME}: {e}")))
    }

    /// Parse and validate. A wrong schema, an unknown field, a bad record or too many records is
    /// an error.
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let m: ImportManifest =
            serde_json::from_str(text).map_err(|e| Error::Manifest(format!("{FILE_NAME}: {e}")))?;
        if m.schema != SCHEMA {
            return Err(Error::Manifest(format!(
                "{FILE_NAME}: schema '{}' is not '{SCHEMA}'",
                m.schema
            )));
        }
        if m.imports.len() > MAX_RECORDS {
            return Err(Error::Manifest(format!(
                "{FILE_NAME}: more than {MAX_RECORDS} records"
            )));
        }
        for (i, r) in m.imports.iter().enumerate() {
            r.validate()?;
            if m.imports.iter().take(i).any(|p| p.target == r.target) {
                return Err(Error::Manifest(format!(
                    "{FILE_NAME}: '{}' is listed twice",
                    r.target
                )));
            }
        }
        Ok(m)
    }

    /// Read `<mod_dir>/imports.json`; a missing file is an empty manifest. The editor's own view
    /// comes first, so a second import of one session sees the record the first one staged (B6).
    pub fn load(mod_dir: &Path) -> Result<Self, Error> {
        let path = mod_dir.join(FILE_NAME);
        let Some(bytes) = crate::staged::read(&path) else {
            // A file that is there but cannot be read is an error, not an empty manifest: the
            // next Save would otherwise drop every record.
            if crate::staged::is_file(&path) {
                return Err(Error::Manifest(format!("{FILE_NAME} cannot be read")));
            }
            return Ok(Self::new());
        };
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(Error::Manifest(format!(
                "{FILE_NAME} is {} bytes, over the {MAX_MANIFEST_BYTES}-byte limit",
                bytes.len()
            )));
        }
        let text = String::from_utf8(bytes)
            .map_err(|e| Error::Manifest(format!("{FILE_NAME} is not UTF-8: {e}")))?;
        Self::from_json(&text)
    }

    /// Write `<mod_dir>/imports.json`. Inside the project's mod folder it waits for the one Save.
    pub fn save(&self, mod_dir: &Path) -> Result<(), Error> {
        let text = self.to_json()?;
        super::write_staged(&mod_dir.join(FILE_NAME), text.as_bytes())
    }
}

/// Today's date (UTC) as `YYYY-MM-DD`.
pub fn today() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    date_of_unix(secs)
}

/// The UTC calendar date of a Unix time, `YYYY-MM-DD` (days-from-civil, proleptic Gregorian).
pub fn date_of_unix(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(target: &str, licence: &str) -> ImportRecord {
        ImportRecord {
            source_name: "tree.png".to_string(),
            source_hash: "0123456789abcdef".to_string(),
            target: target.to_string(),
            kind: "texture".to_string(),
            licence: licence.to_string(),
            author: "A. Author".to_string(),
            attribution: "Tree by A. Author".to_string(),
            date: "2026-11-07".to_string(),
            sidecar: None,
            textures: Vec::new(),
        }
    }

    /// A manifest written before the `sidecar` field existed loads, with no sidecar; a record
    /// without one writes no `sidecar` key, so an old reader sees the file it always saw.
    #[test]
    fn an_old_manifest_without_the_sidecar_field_loads() {
        let old = format!(
            r#"{{
  "schema": "{SCHEMA}",
  "imports": [
    {{
      "source_name": "tree.png",
      "source_hash": "0123456789abcdef",
      "target": "texture/tree.ktx2",
      "kind": "texture",
      "licence": "CC0",
      "author": "A. Author",
      "attribution": "",
      "date": "2026-11-07"
    }}
  ]
}}
"#
        );
        let m = ImportManifest::from_json(&old).expect("an old manifest reads");
        assert_eq!(m.imports.len(), 1);
        assert_eq!(m.imports[0].sidecar, None);
        let text = m.to_json().unwrap();
        assert!(
            !text.contains("sidecar"),
            "no sidecar key is written: {text}"
        );
    }

    #[test]
    fn a_sidecar_round_trips_and_must_be_a_relative_path() {
        let mut m = ImportManifest::new();
        let mut r = record("texture/mask.ktx2", "CC0");
        r.sidecar = Some("texture/mask.r.ktx2".to_string());
        m.record(r).unwrap();
        let text = m.to_json().unwrap();
        assert!(text.contains("\"sidecar\": \"texture/mask.r.ktx2\""));
        assert_eq!(ImportManifest::from_json(&text).unwrap(), m);
        let mut bad = record("texture/mask.ktx2", "CC0");
        bad.sidecar = Some("../escape.r.ktx2".to_string());
        assert!(bad.validate().is_err());
    }

    #[test]
    fn a_record_lists_its_textures_and_an_old_one_has_none() {
        let mut m = ImportManifest::new();
        let mut r = record("mesh/lamp.msb", "CC0");
        r.textures = vec![
            "texture/cloth.dds".to_string(),
            "texture/iron.dds".to_string(),
        ];
        m.record(r).unwrap();
        let text = m.to_json().unwrap();
        assert!(text.contains("\"textures\""));
        assert_eq!(ImportManifest::from_json(&text).unwrap(), m);

        // A record without textures writes no key, so an old reader sees the file it always saw.
        let mut plain = ImportManifest::new();
        plain.record(record("texture/tree.ktx2", "CC0")).unwrap();
        assert!(!plain.to_json().unwrap().contains("textures"));

        // A texture path must stay inside the mod, be unique and not be the sidecar.
        for bad in [
            "../escape.dds",
            "/abs.dds",
            "texture/cloth.dds\ntexture/cloth.dds",
        ] {
            let mut r = record("mesh/lamp.msb", "CC0");
            r.textures = bad.split('\n').map(str::to_string).collect();
            let mut m = ImportManifest::new();
            assert!(m.record(r).is_err(), "{bad} must be refused");
        }
        let mut r = record("mesh/lamp.msb", "CC0");
        r.sidecar = Some("texture/cloth.dds".to_string());
        r.textures = vec!["texture/cloth.dds".to_string()];
        assert!(ImportManifest::new().record(r).is_err());
    }

    #[test]
    fn round_trip_is_stable() {
        let mut m = ImportManifest::new();
        assert!(!m.record(record("texture/tree.ktx2", "CC0")).unwrap());
        assert!(!m.record(record("sound/bell.wav", "CC-BY-4.0")).unwrap());
        let text = m.to_json().unwrap();
        let back = ImportManifest::from_json(&text).unwrap();
        assert_eq!(back, m);
        assert_eq!(back.to_json().unwrap(), text);
    }

    #[test]
    fn reimport_replaces_by_target() {
        let mut m = ImportManifest::new();
        m.record(record("texture/tree.ktx2", "CC0")).unwrap();
        assert!(m.record(record("texture/tree.ktx2", "CC-BY-4.0")).unwrap());
        assert_eq!(m.imports.len(), 1);
        assert_eq!(m.find("texture/tree.ktx2").unwrap().licence, "CC-BY-4.0");
    }

    #[test]
    fn bad_records_are_refused() {
        let mut m = ImportManifest::new();
        assert!(m.record(record("../escape.ktx2", "CC0")).is_err());
        assert!(m.record(record("/abs.ktx2", "CC0")).is_err());
        assert!(m.record(record("a\\b.ktx2", "CC0")).is_err());
        assert!(m.record(record("texture/x.ktx2", "  ")).is_err());
        let mut r = record("texture/x.ktx2", "CC0");
        r.date = "yesterday".to_string();
        assert!(m.record(r).is_err());
        let mut r = record("texture/x.ktx2", "CC0");
        r.source_hash = "nothex".to_string();
        assert!(m.record(r).is_err());
        assert!(m.imports.is_empty());
    }

    #[test]
    fn bad_files_are_errors() {
        assert!(ImportManifest::from_json("not json").is_err());
        assert!(ImportManifest::from_json(r#"{"schema":"other","imports":[]}"#).is_err());
        assert!(ImportManifest::from_json(&format!(
            r#"{{"schema":"{SCHEMA}","imports":[],"x":1}}"#
        ))
        .is_err());
        // The same target twice.
        let mut m = ImportManifest::new();
        m.imports.push(record("texture/a.ktx2", "CC0"));
        m.imports.push(record("texture/a.ktx2", "CC0"));
        assert!(ImportManifest::from_json(&m.to_json().unwrap()).is_err());
    }

    #[test]
    fn dates_are_civil() {
        assert_eq!(date_of_unix(0), "1970-01-01");
        assert_eq!(date_of_unix(951_782_400), "2000-02-29");
        assert_eq!(date_of_unix(1_762_473_600), "2025-11-07");
        assert!(is_date(&today()));
    }

    #[test]
    fn load_and_save_use_the_mod_folder() {
        let dir = std::env::temp_dir().join(format!("of_import_manifest_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(ImportManifest::load(&dir).unwrap().imports.is_empty());
        let mut m = ImportManifest::new();
        m.record(record("texture/tree.ktx2", "CC0")).unwrap();
        m.save(&dir).unwrap();
        assert_eq!(ImportManifest::load(&dir).unwrap(), m);
        std::fs::write(dir.join(FILE_NAME), "{").unwrap();
        assert!(ImportManifest::load(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
