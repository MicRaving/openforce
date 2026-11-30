// SPDX-License-Identifier: GPL-3.0-or-later
//! Which expansions are installed (`UI-01-10`, `UI-01-11`).
//!
//! The menu asks a two-flag set (the engine's helper at `0x005F7D00`, arguments 1 and 2):
//! flag 1 = *The Breath of Winter*, flag 2 = *The Shadow of the Phoenix*. The flags come from
//! the engine's virtual file system: the marker entries `data\addon01.sem` and
//! `data\addon02.sem` (strings at `0x00B8FA04` / `0x00B8FA18`) are present when the add-on is
//! installed. A marker may be a loose file under `data\` or an entry of a small archive; the
//! stock install keeps them in `pak\sf27.pak` (4 KiB, `addon01.sem` + `gold.sem`).
//!
//! **Draft:** which archive carries `addon02.sem` in a full Platinum install is not known, and
//! the install in the corpus carries only `addon01.sem`. [`AddOns::detect`] therefore only
//! looks at loose files and at *small* archives (<= [`MARKER_PAK_LIMIT`] bytes, where the
//! marker archives live) instead of mounting the multi-gigabyte data archives; an app that has
//! mounted the full VFS can use [`AddOns::from_lookup`] with the real lookup.

use std::path::Path;

use sf_io::pak::PakArchive;
use sf_io::vfs::normalise;

/// Marker entry of add-on 1 (`UI-01-10`).
pub const ADDON1_MARKER: &str = "data/addon01.sem";
/// Marker entry of add-on 2.
pub const ADDON2_MARKER: &str = "data/addon02.sem";
/// The marker of the Platinum edition (v1.66: the base game with both expansions built in).
/// **Draft**: the executable never names this file (only the two add-on markers), but the
/// install carries `data\platinum.sem` and the owner's original shows the Shadow of the
/// Phoenix menu and its campaign button on it, so the marker stands for both flags.
pub const PLATINUM_MARKER: &str = "data/platinum.sem";
/// Archives larger than this are not opened by [`AddOns::detect`].
pub const MARKER_PAK_LIMIT: u64 = 1 << 20;

/// The installed expansions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AddOns {
    /// The Breath of Winter (flag 1).
    pub addon1: bool,
    /// The Shadow of the Phoenix (flag 2).
    pub addon2: bool,
}

impl AddOns {
    /// The base game only.
    pub const NONE: AddOns = AddOns {
        addon1: false,
        addon2: false,
    };
    /// Both expansions.
    pub const BOTH: AddOns = AddOns {
        addon1: true,
        addon2: true,
    };

    /// Flags from any lookup of the marker paths (a mounted VFS, a test double).
    pub fn from_lookup(has: impl Fn(&str) -> bool) -> AddOns {
        AddOns {
            addon1: has(ADDON1_MARKER),
            addon2: has(ADDON2_MARKER),
        }
    }

    /// Detect the expansions of an install directory (the folder holding `SpellForce.exe`).
    pub fn detect(install: &Path) -> AddOns {
        let paks = marker_entries(install);
        let has = |marker: &str| {
            let loose = marker
                .split('/')
                .fold(install.to_path_buf(), |p, part| p.join(part));
            loose.is_file() || paks.iter().any(|entry| entry == marker)
        };
        if has(PLATINUM_MARKER) {
            return AddOns::BOTH;
        }
        AddOns::from_lookup(has)
    }

    /// The main-menu background mesh: add-on 2 wins over add-on 1 over the base picture.
    pub fn background_mesh(&self) -> &'static str {
        if self.addon2 {
            "ui_mainmenu_bg_sf1addon02"
        } else if self.addon1 {
            "ui_mainmenu_bg_sf1addon01"
        } else {
            "ui_mainmenu_bg_sf1"
        }
    }
}

/// Normalised entry names of every small archive under `<install>/pak`, and of the packed
/// install's `base.ofpak` (which holds the paks' entries; the owner's install has no `pak/`).
fn marker_entries(install: &Path) -> Vec<String> {
    let mut names = sf_assets::gamedata::base_pack_names(install);
    let Ok(dir) = std::fs::read_dir(install.join("pak")) else {
        return names;
    };
    let mut files: Vec<_> = dir.flatten().map(|e| e.path()).collect();
    files.sort();
    for path in files {
        let is_pak = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pak"));
        let small = std::fs::metadata(&path).is_ok_and(|m| m.len() <= MARKER_PAK_LIMIT);
        if !is_pak || !small {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if let Ok(archive) = PakArchive::parse(&bytes) {
            names.extend(archive.entries().iter().map(|e| normalise(&e.full_path())));
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_follow_the_lookup() {
        let only1 = AddOns::from_lookup(|m| m == ADDON1_MARKER);
        assert_eq!(
            only1,
            AddOns {
                addon1: true,
                addon2: false
            }
        );
        assert_eq!(AddOns::from_lookup(|_| false), AddOns::NONE);
        assert_eq!(AddOns::from_lookup(|_| true), AddOns::BOTH);
    }

    #[test]
    fn the_background_follows_the_selection_rule() {
        assert_eq!(AddOns::NONE.background_mesh(), "ui_mainmenu_bg_sf1");
        assert_eq!(
            AddOns {
                addon1: true,
                addon2: false
            }
            .background_mesh(),
            "ui_mainmenu_bg_sf1addon01"
        );
        assert_eq!(
            AddOns {
                addon1: false,
                addon2: true
            }
            .background_mesh(),
            "ui_mainmenu_bg_sf1addon02"
        );
        assert_eq!(AddOns::BOTH.background_mesh(), "ui_mainmenu_bg_sf1addon02");
    }

    #[test]
    fn a_missing_install_has_no_addons() {
        assert_eq!(
            AddOns::detect(Path::new("definitely/not/an/install")),
            AddOns::NONE
        );
    }
}
