// SPDX-License-Identifier: GPL-3.0-or-later
//! The tech graph's saved node positions.
//!
//! A node's position is a **project** fact, not a game-data one: dragging a building to a free
//! spot must not write a byte of `GameData.cff`. The positions live in
//! `<project>/layout/racetree.json` (the project folder the overlay export uses) and only ever
//! hold `(race, building) -> [x, y]` pairs. A project without that file (or with a race missing
//! from it) lays its tree out automatically every time; a "reset layout" deletes the file's race
//! entry.
//!
//! The file is shared by the faction tech graph (`crate::faction::tech`) and the old Buildings
//! panel's canvas (`crate::dbedit::racetree`): both show a race's building rows, so one dragged
//! position is the same position in both.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The layout file, relative to the project folder.
pub const FILE: &str = "layout/racetree.json";

/// The saved node positions of one race, in graph coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RaceLayout {
    /// `building id -> (x, y)`.
    pub positions: BTreeMap<u16, [f32; 2]>,
}

/// Every race's saved positions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeLayouts {
    /// `race -> its dragged positions` (the parent module reads them for the auto layout).
    pub(crate) races: BTreeMap<u8, RaceLayout>,
    /// The folder the file is read from and written to; `None` while no project is open (the
    /// positions of that session stay in memory only).
    dir: Option<PathBuf>,
    /// Whether the last save failed (shown once, then cleared on the next successful save).
    pub error: Option<String>,
}

impl TreeLayouts {
    /// Load the project's file; a missing file or folder is an empty layout, not an error.
    pub fn load(dir: Option<&Path>) -> TreeLayouts {
        let mut layouts = TreeLayouts {
            dir: dir.map(Path::to_path_buf),
            ..TreeLayouts::default()
        };
        let Some(dir) = dir else {
            return layouts;
        };
        let Some(bytes) = crate::staged::read(&dir.join(FILE)) else {
            return layouts;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            return layouts;
        };
        let Value::Object(races) = value else {
            return layouts;
        };
        for (race, nodes) in races {
            let Ok(race) = race.parse::<u8>() else {
                continue;
            };
            let Value::Object(nodes) = nodes else {
                continue;
            };
            let mut positions = BTreeMap::new();
            for (building, at) in nodes {
                let Ok(building) = building.parse::<u16>() else {
                    continue;
                };
                let Some([x, y]) = at.as_array().map(|a| a.as_slice()) else {
                    continue;
                };
                let (Some(x), Some(y)) = (x.as_f64(), y.as_f64()) else {
                    continue;
                };
                positions.insert(building, [x as f32, y as f32]);
            }
            layouts.races.insert(race, RaceLayout { positions });
        }
        layouts
    }

    /// Point the layouts at another project folder and read it (the Data tab re-sets this when
    /// the project changes).
    pub fn set_dir(&mut self, dir: Option<&Path>) {
        *self = TreeLayouts::load(dir);
    }

    /// A node's saved position, if the project saved one.
    pub fn position(&self, race: u8, building: u16) -> Option<[f32; 2]> {
        self.races
            .get(&race)
            .and_then(|r| r.positions.get(&building))
            .copied()
    }

    /// Save a node's dragged position (per race).
    pub fn set_position(&mut self, race: u8, building: u16, at: [f32; 2]) {
        self.races
            .entry(race)
            .or_default()
            .positions
            .insert(building, at);
        self.save();
    }

    /// Move a node in memory only (a drag's frames); [`Self::flush`] writes the file.
    pub fn stage(&mut self, race: u8, building: u16, at: [f32; 2]) {
        self.races
            .entry(race)
            .or_default()
            .positions
            .insert(building, at);
    }

    /// Write the staged positions (a no-op without a project folder).
    pub fn flush(&mut self) {
        self.save();
    }

    /// Drop a race's saved positions (the tree lays itself out automatically again).
    pub fn reset(&mut self, race: u8) {
        self.races.remove(&race);
        self.save();
    }

    /// Write the file (best effort: a failure is shown, the drag still worked in memory).
    fn save(&mut self) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let mut races = serde_json::Map::new();
        for (race, layout) in &self.races {
            let mut nodes = serde_json::Map::new();
            for (building, [x, y]) in &layout.positions {
                nodes.insert(
                    building.to_string(),
                    json!([x.round() as i64, y.round() as i64]),
                );
            }
            races.insert(race.to_string(), Value::Object(nodes));
        }
        let bytes = serde_json::to_vec_pretty(&Value::Object(races));
        let result = bytes
            .map_err(|e| e.to_string())
            .and_then(|bytes| crate::staged::write(&dir.join(FILE), &bytes));
        self.error = result.err();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn positions_round_trip_through_the_file() {
        let dir = std::env::temp_dir().join(format!("racetree_layout_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut layouts = TreeLayouts::load(Some(&dir));
        layouts.set_position(1, 30, [120.0, 40.0]);
        layouts.set_position(1, 31, [-50.0, 260.0]);
        layouts.set_position(2, 58, [0.0, 0.0]);
        assert!(layouts.error.is_none(), "{:?}", layouts.error);

        let mut read = TreeLayouts::load(Some(&dir));
        assert_eq!(read.position(1, 30), Some([120.0, 40.0]));
        assert_eq!(read.position(1, 31), Some([-50.0, 260.0]));
        assert_eq!(read.position(2, 58), Some([0.0, 0.0]));
        assert_eq!(read.position(3, 2), None);
        assert_eq!(read.position(1, 99), None);

        read.reset(1);
        let after = TreeLayouts::load(Some(&dir));
        assert_eq!(
            after.position(1, 30),
            None,
            "the race's drags are forgotten"
        );
        assert_eq!(after.position(2, 58), Some([0.0, 0.0]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_is_an_empty_layout_not_an_error() {
        let dir = std::env::temp_dir().join(format!("racetree_layout_bad_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("layout")).unwrap();
        std::fs::write(dir.join(FILE), b"{not json").unwrap();
        let layouts = TreeLayouts::load(Some(&dir));
        assert!(layouts.races.is_empty(), "{layouts:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
