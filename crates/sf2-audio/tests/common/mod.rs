// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared corpus plumbing: the three installs' mounts. Nothing is written anywhere.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// The Gold install, when `SPELLFORCE2_INSTALL` names one.
pub fn install() -> Option<PathBuf> {
    from_env("SPELLFORCE2_INSTALL")
}

/// The Faith in Destiny install, when `SPELLFORCE2_FID_INSTALL` names one.
pub fn fid_install() -> Option<PathBuf> {
    from_env("SPELLFORCE2_FID_INSTALL")
}

/// The Demons of the Past install, when `SPELLFORCE2_DOTP_INSTALL` names one.
pub fn dotp_install() -> Option<PathBuf> {
    from_env("SPELLFORCE2_DOTP_INSTALL")
}

fn from_env(name: &str) -> Option<PathBuf> {
    let raw = std::env::var(name).ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

/// Mount every layer's `pak` folder an install has, then its loose tree on top - the order the
/// engine searches in (`SF2-PAK-MOUNT`).
pub fn mount(install: &Path) -> sf2_pak::Mount {
    let mut mount = sf2_pak::Mount::new();
    for dir in [
        "base/pak",
        "addon1/pak",
        "addon2/pak",
        "addon3/pak",
        "mod/pak",
        "dlc/pak",
        "pak",
    ] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    mount.mount_loose(install);
    mount
}
