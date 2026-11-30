// SPDX-License-Identifier: GPL-3.0-or-later
//! Binding a map's records to the campaign's data and scripts (M-E9, round 59).
//!
//! Two record fields tie a placed thing to the rest of the campaign, and the Map tab's placement
//! tool cannot set either (`docs/spec/CAMPAIGN-01.md` CAMPAIGN-01-01, `CUTSCENE-01-23`):
//!
//! * a **portal** (chunk `0x23`) carries the id of a row of table 2053 - the row says which
//!   platform it leads to and where the player arrives. A portal placed with the tool has id 0,
//!   which is no row, so a placed portal never leaves its map;
//! * a **unit** (chunk `0xC`) carries in its `+8` word the NPC id the platform's scripts name
//!   (`script/p<N>/n<id>.lua`, `FigureDead{NpcId=}`, `CutSceneSay{NpcId=}`). A unit placed with
//!   the tool has 0, so no script reaches it.
//!
//! Both are plain fields of records the project format already models, so the functions here
//! split the map (`sf_map::project`), change the field of the record at a cell and join it back;
//! every other byte is the source's (an unedited project joins byte for byte).

use sf_map::project::{self, EntityChunk, EntityRecords};
use sf_map::MapDocument;

/// Which record a link names: the cell it stands on.
pub type Cell = (u16, u16);

/// What a link wrote: the number of records changed (always 1 on success).
fn edit<F>(map: &[u8], change: F) -> Result<Vec<u8>, String>
where
    F: FnOnce(&mut Vec<EntityChunk>) -> Result<(), String>,
{
    let doc = MapDocument::parse(map).map_err(|e| format!("the map does not parse: {e}"))?;
    let mut split = project::split(&doc, map).map_err(|e| format!("cannot split the map: {e}"))?;
    change(&mut split.entities.chunks)?;
    project::join(&split).map_err(|e| format!("cannot join the map: {e}"))
}

/// Give the portal standing on `cell` the id `portal_id` (a key of table 2053).
///
/// Refuses an id of 0 (no row has it), a cell with no portal and a cell with several.
pub fn set_portal_id(map: &[u8], cell: Cell, portal_id: u16) -> Result<Vec<u8>, String> {
    if portal_id == 0 {
        return Err("portal id 0 is no row of table 2053".to_string());
    }
    edit(map, |chunks| {
        let mut hits = 0;
        for chunk in chunks.iter_mut() {
            if let EntityRecords::Portals(portals) = &mut chunk.body {
                for portal in portals.iter_mut().filter(|p| (p.x, p.y) == cell) {
                    portal.prop = portal_id;
                    hits += 1;
                }
            }
        }
        one_hit(hits, "portal", cell)
    })
}

/// Give the unit standing on `cell` the NPC id `npc` (what the platform's scripts name).
///
/// Refuses an id of 0 (the avatar), a cell with no unit and a cell with several.
pub fn set_unit_npc(map: &[u8], cell: Cell, npc: u16) -> Result<Vec<u8>, String> {
    if npc == 0 {
        return Err("NPC id 0 is the avatar".to_string());
    }
    edit(map, |chunks| {
        let mut hits = 0;
        for chunk in chunks.iter_mut() {
            if let EntityRecords::Units(units) = &mut chunk.body {
                for unit in units.iter_mut().filter(|u| (u.x, u.y) == cell) {
                    unit.word8 = npc;
                    hits += 1;
                }
            }
        }
        one_hit(hits, "unit", cell)
    })
}

/// Put the unit standing on `cell` into the map's clan `clan` (`0x2E` clan list id; 1..=27 are
/// the AI clans the battle rules set against the player). The placement tool places a unit with
/// clan 0, which the rules treat as neutral wildlife, so a unit meant as an enemy needs this.
///
/// Refuses a clan outside 1..=27, a cell with no unit and a cell with several.
pub fn set_unit_clan(map: &[u8], cell: Cell, clan: u8) -> Result<Vec<u8>, String> {
    if !(1..=27).contains(&clan) {
        return Err(format!("clan {clan} is not an AI clan (1..=27)"));
    }
    edit(map, |chunks| {
        let mut hits = 0;
        for chunk in chunks.iter_mut() {
            if let EntityRecords::Units(units) = &mut chunk.body {
                for unit in units.iter_mut().filter(|u| (u.x, u.y) == cell) {
                    unit.owner_clan = clan;
                    hits += 1;
                }
            }
        }
        one_hit(hits, "unit", cell)
    })
}

fn one_hit(hits: usize, what: &str, cell: Cell) -> Result<(), String> {
    match hits {
        1 => Ok(()),
        0 => Err(format!("no {what} stands on cell {},{}", cell.0, cell.1)),
        n => Err(format!(
            "{n} {what}s stand on cell {},{}; move one first",
            cell.0, cell.1
        )),
    }
}

/// The portals of a map as `(cell, id)`, in file order.
pub fn portals_of(map: &[u8]) -> Result<Vec<(Cell, u16)>, String> {
    let doc = MapDocument::parse(map).map_err(|e| format!("the map does not parse: {e}"))?;
    let split = project::split(&doc, map).map_err(|e| format!("cannot split the map: {e}"))?;
    let mut out = Vec::new();
    for chunk in &split.entities.chunks {
        if let EntityRecords::Portals(portals) = &chunk.body {
            out.extend(portals.iter().map(|p| ((p.x, p.y), p.prop)));
        }
    }
    Ok(out)
}

/// The units with an NPC id as `(cell, unit id, npc id)`, in file order.
pub fn npcs_of(map: &[u8]) -> Result<Vec<(Cell, u16, u16)>, String> {
    let doc = MapDocument::parse(map).map_err(|e| format!("the map does not parse: {e}"))?;
    let split = project::split(&doc, map).map_err(|e| format!("cannot split the map: {e}"))?;
    let mut out = Vec::new();
    for chunk in &split.entities.chunks {
        if let EntityRecords::Units(units) = &chunk.body {
            out.extend(
                units
                    .iter()
                    .filter(|u| u.word8 != 0)
                    .map(|u| ((u.x, u.y), u.unit, u.word8)),
            );
        }
    }
    Ok(out)
}

/// One map object (chunk `0x1D`): its cell, its table-2050 type and its script id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapObjectFact {
    pub cell: Cell,
    pub object: u16,
    /// The low half of the record's bytes 8..12: the npc id its script is loaded under
    /// (`script/p<P>/n<id>.lua`, SCRIPT-01-30 step 4b); 0 when it has none, and always 0 on the
    /// 8-byte v1-v3 records, which carry no such word.
    pub script: u16,
}

/// The map objects of a map, in file order.
pub fn objects_of(map: &[u8]) -> Result<Vec<MapObjectFact>, String> {
    let doc = MapDocument::parse(map).map_err(|e| format!("the map does not parse: {e}"))?;
    let split = project::split(&doc, map).map_err(|e| format!("cannot split the map: {e}"))?;
    let mut out = Vec::new();
    for chunk in &split.entities.chunks {
        if let EntityRecords::WorldObjects(objects) = &chunk.body {
            out.extend(objects.iter().map(|o| MapObjectFact {
                cell: (o.x, o.y),
                object: o.object,
                script: o.dword8.map_or(0, |d| (d & 0xFFFF) as u16),
            }));
        }
    }
    Ok(out)
}

/// Give the map object of type `object` on `cell` the script id `script` (the npc id its
/// `n<id>.lua` is loaded under; SCRIPT-01-30 step 4b). The high half of the word is kept.
///
/// Refuses id 0, a cell with no such object (or several), and an 8-byte record that has no
/// script word.
pub fn set_object_script(
    map: &[u8],
    cell: Cell,
    object: u16,
    script: u16,
) -> Result<Vec<u8>, String> {
    if script == 0 {
        return Err("script id 0 is no script".to_string());
    }
    edit(map, |chunks| {
        let mut hits = 0;
        for chunk in chunks.iter_mut() {
            if let EntityRecords::WorldObjects(objects) = &mut chunk.body {
                for o in objects
                    .iter_mut()
                    .filter(|o| (o.x, o.y) == cell && o.object == object)
                {
                    let Some(word) = o.dword8 else {
                        return Err(format!(
                            "the object on {},{} is an 8-byte record with no script word",
                            cell.0, cell.1
                        ));
                    };
                    o.dword8 = Some((word & 0xFFFF_0000) | u32::from(script));
                    hits += 1;
                }
            }
        }
        one_hit(hits, "object", cell)
    })
}

/// Add a map object of type `object` on `cell` with the script id `script` (0 for none) to the
/// map's first object chunk, shaped as that chunk's version wants (the trailing words 0).
///
/// Refuses a map with no object chunk, an 8-byte chunk when a script id is asked for, and a cell
/// that already has an object of the type.
pub fn add_object(map: &[u8], cell: Cell, object: u16, script: u16) -> Result<Vec<u8>, String> {
    edit(map, |chunks| {
        let Some(chunk) = chunks
            .iter_mut()
            .find(|c| matches!(c.body, EntityRecords::WorldObjects(_)))
        else {
            return Err("the map has no object chunk (0x1D) to add to".to_string());
        };
        let version = chunk.version;
        if version < 4 && script != 0 {
            return Err(format!(
                "the map's object chunk is version {version}; its records carry no script word"
            ));
        }
        if let EntityRecords::WorldObjects(objects) = &mut chunk.body {
            if objects
                .iter()
                .any(|o| (o.x, o.y) == cell && o.object == object)
            {
                return Err(format!(
                    "an object of type {object} already stands on {},{}",
                    cell.0, cell.1
                ));
            }
            objects.push(project::WorldObject {
                x: cell.0,
                y: cell.1,
                object,
                pos: 0,
                dword8: (version >= 4).then_some(u32::from(script)),
                word12: (version >= 5).then_some(0),
                word14: (version >= 6).then_some(0),
            });
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_takes_a_script_id_and_a_new_gate_is_added() {
        let Some(map) = liannon() else { return };
        let objects = objects_of(&map).expect("objects");
        // Liannon's Eloni gate: a PortalKeep (2013 closed) with the script id 3132 at (66,203)
        // (`script/p1/n3132.lua`, SCRIPT-01-30 4b).
        assert!(
            objects
                .iter()
                .any(|o| o.script == 3132 && o.cell == (66, 203)),
            "the Eloni gate: {:?}",
            objects.iter().filter(|o| o.script != 0).collect::<Vec<_>>()
        );
        let gate = objects
            .iter()
            .find(|o| o.script == 3132)
            .copied()
            .expect("gate");
        let moved = set_object_script(&map, gate.cell, gate.object, 62001).expect("script");
        let after = objects_of(&moved).expect("objects");
        assert_eq!(after.len(), objects.len());
        assert!(after
            .iter()
            .any(|o| o.script == 62001 && o.cell == gate.cell));
        assert!(set_object_script(&map, (1, 1), 2013, 5).is_err());
        let added = add_object(&map, (10, 10), 2013, 62002).expect("add");
        let more = objects_of(&added).expect("objects");
        assert_eq!(more.len(), objects.len() + 1);
        assert!(more.iter().any(|o| o.cell == (10, 10) && o.script == 62002));
        assert!(add_object(&added, (10, 10), 2013, 1).is_err());
    }

    /// The corpus map the tests link on, when the corpus is there.
    fn liannon() -> Option<Vec<u8>> {
        let root = std::env::var_os("SPELLFORCE_CORPUS")?;
        std::fs::read(std::path::Path::new(&root).join("map/campaign/001_liannon.map")).ok()
    }

    #[test]
    fn a_portal_and_a_unit_take_their_ids_and_the_rest_is_untouched() {
        let Some(map) = liannon() else { return };
        // An unlinked split/join is the source.
        let same = edit(&map, |_| Ok(())).expect("edit");
        assert_eq!(same, map);
        let portals = portals_of(&map).expect("portals");
        let (cell, _) = portals[0];
        let linked = set_portal_id(&map, cell, 4242).expect("link");
        assert_ne!(linked, map);
        let now = portals_of(&linked).expect("portals");
        assert_eq!(now[0], (cell, 4242));
        assert_eq!(now[1..], portals[1..]);
        // A cell with no portal is refused, and so is the unusable id 0.
        assert!(set_portal_id(&map, (1, 1), 7).is_err());
        assert!(set_portal_id(&map, cell, 0).is_err());
        let npcs = npcs_of(&map).expect("npcs");
        let (ncell, _, npc) = npcs[0];
        let moved = set_unit_npc(&map, ncell, 61000).expect("npc");
        let after = npcs_of(&moved).expect("npcs");
        assert_eq!(after[0].2, 61000);
        assert_ne!(npc, 61000);
        assert_eq!(after[1..], npcs[1..]);
        assert!(set_unit_npc(&map, ncell, 0).is_err());
    }
}
