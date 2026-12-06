// SPDX-License-Identifier: GPL-3.0-or-later
//! The Gold install as the corpus tests read it. Without `SPELLFORCE2_INSTALL` they skip.

// Each test module takes the helpers it needs.
#![allow(dead_code)]

use std::path::PathBuf;

pub fn install() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var("SPELLFORCE2_INSTALL").ok()?);
    path.is_dir().then_some(path)
}

pub fn mount(install: &std::path::Path) -> sf2_pak::Mount {
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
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

pub fn map_keys(mount: &sf2_pak::Mount) -> Vec<String> {
    mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .map(str::to_owned)
        .collect()
}

/// One unit of the base database as the figure loader takes it.
pub struct Unit {
    pub chunk: u16,
    pub parts: sf2_assets::UnitParts,
    /// The record's figure path: the figure whose animation set moves the body.
    pub figure: String,
}

/// The NPC (9005) and RTS (9006) units of the base database. Where a unit lists a body per
/// gender, the first gender's entries are taken.
pub fn units(mount: &sf2_pak::Mount) -> Vec<Unit> {
    let bytes = mount
        .read("base/data/gamedata.cff")
        .expect("the base database");
    let database = sf2_data::Database::from_bytes(&bytes).expect("the database reads");
    let mut out = Vec::new();
    for chunk in [9005u16, 9006] {
        for record in database.records(chunk).expect("a unit chunk") {
            let Some(share) = sf2_data::tables::unit::UnitShare::of(record) else {
                continue;
            };
            let attachments = share.attachments();
            let male_body = attachments.iter().any(|a| a.slot == 5 && a.gender == 0);
            let parts = sf2_assets::UnitParts::from_parts(
                share.id().unwrap_or(0),
                share.display_name().unwrap_or("").trim().to_string(),
                attachments
                    .iter()
                    .filter(|a| !a.path.is_empty() && (a.gender == 0 || !male_body))
                    .map(|a| (u16::from(a.slot), a.path.clone())),
            );
            out.push(Unit {
                chunk,
                parts,
                figure: share.figure_path().unwrap_or("").to_string(),
            });
        }
    }
    out
}

pub fn team_colours(mount: &sf2_pak::Mount) -> sf2_render::team::TeamColours {
    let bytes = mount
        .read(sf2_render::team::TEAM_COLOURS_PATH)
        .expect("teamColors.xml");
    sf2_render::team::TeamColours::parse(&bytes).expect("the colour table reads")
}
