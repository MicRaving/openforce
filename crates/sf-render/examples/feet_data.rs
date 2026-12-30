// SPDX-License-Identifier: GPL-3.0-or-later
//! Dump the race rows (chunk 2022), the units (chunk 2024) with their creature race and scaling
//! and the hero's leg items, for the feet review (tools/feet/README, feet236 step 1). A tool.
//!
//!     feet_data OUT.txt   with SPELLFORCE_INSTALL set.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("out.txt"));
    let install =
        PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("SPELLFORCE_INSTALL"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = sf_render::Art::open(&install, &db).unwrap();
    let mut text = String::new();
    text.push_str("== racevalues (chunk 2022)\n");
    if let Some(t) = db.table(2022) {
        for (i, r) in t.iter().enumerate() {
            let id = r.u16("StringID").unwrap_or(0);
            let name = db
                .text(id, 1)
                .or_else(|| db.text(id, 0))
                .unwrap_or_default();
            text.push_str(&format!(
                "row {:3} CreoID {:5} StringID {:#06x} Flags {:#04x} Faction {} name {:?}\n",
                i,
                r.u16("CreoID").unwrap_or(0),
                id,
                r.u8("Flags").unwrap_or(0),
                r.u16("Faction").unwrap_or(0),
                name
            ));
        }
    }
    // Creatures: Race and Scaling by CreoID (chunk 2005).
    let mut creatures: Vec<(u16, u8, u16, u8)> = Vec::new();
    if let Some(t) = db.table(2005) {
        for r in t.iter() {
            creatures.push((
                r.u16("CreoID").unwrap_or(0),
                r.u8("Race").unwrap_or(0),
                r.u16("Scaling").unwrap_or(0),
                r.u8("Flags").unwrap_or(0),
            ));
        }
    }
    text.push_str(&format!(
        "\n== creatures (chunk 2005): {} rows\n",
        creatures.len()
    ));
    text.push_str("\n== units (chunk 2024)\n");
    if let Some(t) = db.table(2024) {
        for r in t.iter() {
            let unit = r.u16("UnitID").unwrap_or(0);
            let sid = r.u16("StringID").unwrap_or(0);
            let creo = r.u16("CreoID").unwrap_or(0);
            let name = db
                .text(sid, 1)
                .or_else(|| db.text(sid, 0))
                .unwrap_or_default();
            let c = creatures.iter().find(|c| c.0 == creo);
            let (race, scaling) = c.map_or((255, 0), |c| (c.1, c.2));
            let recipe = art.dress(
                &sf_game::Figure {
                    unit_id: unit,
                    ..Default::default()
                },
                sf_render::HeroLook::default(),
            );
            let meshes = recipe.map_or_else(String::new, |r| r.meshes.join("+"));
            text.push_str(&format!(
                "unit {:5} creo {:5} race {:3} scaling {:3} name {:?} meshes {}\n",
                unit, creo, race, scaling, name, meshes
            ));
        }
    }
    text.push_str("\n== hero leg items (sql_item.lua cat 1 subcat 3, with names)\n");
    let items = std::fs::read_to_string(
        PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").expect("SPELLFORCE_CORPUS"))
            .join("script/sql_item.lua"),
    )
    .unwrap_or_default();
    for line in items.lines() {
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        let Some((id, body)) = rest.split_once("] = {") else {
            continue;
        };
        let Ok(id) = id.trim().parse::<u16>() else {
            continue;
        };
        if !body.contains("subcat=3,") || !body.contains("cat=1,") {
            continue;
        }
        let field = |k: &str| {
            body.split_once(k)
                .and_then(|(_, r)| {
                    r.split_once('"')
                        .map(|(_, r)| r.split('"').next().unwrap_or(""))
                })
                .unwrap_or("")
                .to_string()
        };
        let male = field("meshmalewarm=");
        let name = db.item_name(id).unwrap_or_default();
        text.push_str(&format!("item {:5} name {:?} mesh {}\n", id, name, male));
    }
    std::fs::write(&out, text).unwrap();
    println!("wrote {}", out.display());
}
