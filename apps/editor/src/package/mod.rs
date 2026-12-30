// SPDX-License-Identifier: GPL-3.0-or-later
//! Packaging and publishing (M-E9): check a mod, export it as an `.ofpak`, install an `.ofpak`.
//!
//! * [`validate`] - the pre-export check: findings with severities; an error blocks export.
//! * [`export`] - `<id>-<version>.ofpak`: the mod folder packed by `sf_mod::package` (the
//!   `CONTENTS.txt` index with each file's hash, and the mod-set hash); `publish` writes the same
//!   package into the game's mods folder as `<id>.ofpak`, the id its manifest carries.
//! * [`install`] - check an `.ofpak` end to end and copy it into a mods folder as it is, naming it
//!   in `mods.json`.
//!
//! The format itself lives in `sf_mod::package` (`docs/MODS.md` 8).
//!
//! The shell's wiring is `package::show(ui, &mut PackageState, project, mods_dir)`, with `project`
//! the `.sfedit` file and `mods_dir` the game's mods folder when the editor knows an install, and
//! `PackageState::set_mods_root` when the mods root is known.

pub mod export;
pub mod install;
pub mod publish;
pub mod steps;
pub mod unpack;
pub mod validate;
pub mod view;

pub use view::{show, PackageState};
