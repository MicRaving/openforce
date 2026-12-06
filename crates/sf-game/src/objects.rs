// SPDX-License-Identifier: GPL-3.0-or-later
//! The map-object table (SCRIPT-02-06): the `.map`'s `0x1D` world objects, `0x23` portals and
//! `0x1E` special objects as objects with an identity the scripts can find, change, place and
//! remove.
//!
//! The engine numbers the object table in load order (`0x006BC980`, SAVE-01-T3): every `0x1D`
//! record whose type the campaign loader places, then the `0x23` portals (object `0x30A`), then
//! the `0x1E` specials (`0x301`, `0x303..=0x309`), numbered from 1 and skipping a record whose
//! anchor cell already holds an object (`0x006C0260`). The values come from the map alone, so a
//! map and a save built at step 0 agree.
//!
//! `ObjectExistXY{X, Y, ObjectId}` (0x008C7620, test 0x008E9230) is true when the anchor cell
//! carries the Object cell flag and the object standing there has that object type. `SetObject`
//! (0x008C8EB0, `PlaceObject`/`RemoveObject` in `GdsActions.lua`) places or removes a **misc**
//! object (`0x300..=0x3EB`, `0x780..=0x87F`); `ChangeObject` (0x008C0F70) turns the object at
//! the cell into a misc one (the old object may be any non-special prop, e.g. p101's blockade
//! `2572`).

use std::collections::{BTreeMap, BTreeSet};

use crate::figure::Cell;
use crate::footprint::{special_placed, world_object_placed};

/// The object type of a `0x23` portal (CAMPAIGN-01-01).
pub const PORTAL_OBJECT: u16 = 0x30A;

/// The object types the engine lets a script place, change or remove (0x006BC860, OBJECT-01-14):
/// `0x300..=0x3FF`, `0x780..=0x87F` and `0x980..=0xFFF`, less the portal `0x30A`, `0xB2B`, the
/// bindstone `0x301`, the monuments `0x303..=0x309` and the blocks `0x500..=0x5FF`. The official
/// Lua's comment names only 768-1003 and 1920-2175, which leaves out every gate of the palisade,
/// elf, dark-elf, fire-elf, empyrian, indoor and metal kinds (2583..=3241); the engine checks the
/// table above, not that comment.
pub fn is_misc(kind: u16) -> bool {
    let in_range = (0x300..=0x3FF).contains(&kind)
        || (0x780..=0x87F).contains(&kind)
        || (0x980..=0xFFF).contains(&kind);
    let excluded = matches!(kind, 0x30A | 0xB2B | 0x301 | 0x303..=0x309 | 0x500..=0x5FF);
    in_range && !excluded
}

/// A special object (`0x1E`: a bindstone or a monument) or a portal. The scripts' place/change
/// actions never touch one, and the engine keeps them in their own slot table, so the table
/// protects them.
pub fn is_special(kind: u16) -> bool {
    crate::rts::objects::special_kind(kind) || kind == PORTAL_OBJECT
}

/// One row of a save's object table (chunk `0x12`, SAVE-01-T3): what the table keeps of an
/// object. The row's other bytes (its flag byte, the resource-data reference and the rect) are
/// not modelled here; the writers carry or derive them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedObject {
    pub id: u16,
    pub kind: u16,
    pub cell: Cell,
    pub angle: u16,
    /// The row's flag byte bit 8: the object's script registers a dialog (SAVE-01-T3,
    /// CAMPAIGN-WALK-05 3).
    pub dialog: bool,
}

/// One map object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapObject {
    /// Its object-manager id (the script's handle; SAVE-01-T3's numbering).
    pub id: u16,
    /// The chunk-2050 `ObjectID` (`0x1D`'s type, `0x30A` for a portal, the special's id).
    pub kind: u16,
    /// The anchor cell.
    pub cell: Cell,
    /// Degrees about the vertical.
    pub angle: u16,
    /// `0x1D`'s fifth word low half: the object's script id (0 when it has none).
    pub script_id: u32,
    /// The extra data a placed object carries: `0x1F` is a portal's table-2053 id
    /// (CAMPAIGN-01-01).
    pub xdata: BTreeMap<u8, u32>,
    /// The object has a dialog the player can open (the object record's flag byte bit 8): its
    /// script registers a dialog begin. The script host sets it ([`MapObjectTable::mark_dialogs`]);
    /// a map's records carry none (SAVE-01-T3 / CAMPAIGN-WALK-05 3).
    pub dialog: bool,
}

/// The map's objects, by object-manager id, with the anchor cell index.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MapObjectTable {
    by_id: BTreeMap<u16, MapObject>,
    at: BTreeMap<Cell, u16>,
    used: BTreeSet<u16>,
    /// The highest id given out (the allocator's cursor, 0x0071C3A0).
    last_id: u16,
    /// A `destroy_npc` placement that asks the world to clear a figure from this cell.
    pending_kill: Option<Cell>,
    /// Whether the table's dialog bits came from a save's object rows ([`MapObjectTable::load_saved`]):
    /// the bits are then the saved world's, and a load that re-reads the machines' `DialogBegin`
    /// conditions marks nothing, so a dialog a script took away (`RemoveDialogFromNpc` on a spent
    /// gate or chest, DIALOG-01-07) stays away across a load (UI-01-R30-talkstate30-1).
    dialog_known: bool,
}

/// The table's state as the derived form would print it, without `dialog_known`: that flag says
/// where the bits came from (a save), not what the world is, so the sync hash
/// ([`crate::sync`], which hashes this text) of a loaded world equals the world that never left.
impl std::fmt::Debug for MapObjectTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapObjectTable")
            .field("by_id", &self.by_id)
            .field("at", &self.at)
            .field("used", &self.used)
            .field("last_id", &self.last_id)
            .field("pending_kill", &self.pending_kill)
            .finish()
    }
}

impl MapObjectTable {
    /// Mark the objects whose script id is in `script_ids` as having a dialog (flag byte 8).
    /// Returns how many objects were marked.
    ///
    /// A table loaded from a save takes no mark: its rows already carry the bits the scripts left
    /// (UI-01-R30-talkstate30-1). A map's own records carry none (SAVE-01-T3), so a first load marks
    /// what the machines wait on.
    pub fn mark_dialogs(&mut self, script_ids: &BTreeSet<u32>) -> usize {
        if self.dialog_known {
            return 0;
        }
        let mut n = 0;
        for o in self.by_id.values_mut() {
            if o.script_id != 0 && script_ids.contains(&o.script_id) && !o.dialog {
                o.dialog = true;
                n += 1;
            }
        }
        n
    }

    /// Set or clear the dialog bit of every object whose script id is `script_id` (the script's
    /// `FigureSetDialogFlag` / `FigureClearDialogFlag` on a scripted object, e.g. Liannon's
    /// locked chest n2494: its dialog ends with `RemoveDialogFromNpc`). Returns whether an
    /// object carries that script id.
    pub fn set_dialog_by_script(&mut self, script_id: u32, dialog: bool) -> bool {
        let mut found = false;
        if script_id == 0 {
            return false;
        }
        for o in self.by_id.values_mut().filter(|o| o.script_id == script_id) {
            o.dialog = dialog;
            found = true;
        }
        found
    }

    /// Whether the dialog bits came from a save ([`MapObjectTable::mark_dialogs`] then leaves them
    /// alone, UI-01-R30-talkstate30-1).
    pub fn dialogs_known(&self) -> bool {
        self.dialog_known
    }

    /// The first object standing on `cell` with chunk-2050 id `kind` (a chest's world object).
    pub fn object_at_kind(&self, cell: Cell, kind: u16) -> Option<&MapObject> {
        self.by_id
            .values()
            .find(|o| o.cell == cell && o.kind == kind)
    }

    /// Number the map's objects as the engine does and keep them.
    pub fn from_map(doc: &sf_map::MapDocument) -> MapObjectTable {
        let mut out = MapObjectTable::default();
        for o in &doc.views.world_objects {
            if !world_object_placed(o.object_type) {
                continue;
            }
            let script_id = o.v17.map_or(0, |v| v & 0xFFFF);
            out.add(MapObject {
                id: 0,
                kind: o.object_type,
                cell: Cell::new(o.id_low, o.id_high),
                angle: o.pos,
                script_id,
                xdata: BTreeMap::new(),
                dialog: false,
            });
        }
        for p in &doc.views.portals {
            let mut xdata = BTreeMap::new();
            if p.prop != 0 {
                // X-data key `0x1F`: the portal's row in table 2053 (CAMPAIGN-01-01).
                xdata.insert(0x1F, u32::from(p.prop));
            }
            out.add(MapObject {
                id: 0,
                kind: PORTAL_OBJECT,
                cell: Cell::new(p.cell.x(), p.cell.y()),
                angle: p.x,
                script_id: 0,
                xdata,
                dialog: false,
            });
        }
        for s in &doc.views.specials {
            let kind = s.object_id();
            if !special_placed(kind) {
                continue;
            }
            out.add(MapObject {
                id: 0,
                kind,
                cell: Cell::new(s.id_low, s.id_high),
                angle: s.x,
                script_id: 0,
                xdata: BTreeMap::new(),
                dialog: false,
            });
        }
        out
    }

    /// Add one object at the next free id, unless its anchor already holds one.
    fn add(&mut self, mut object: MapObject) -> bool {
        if self.at.contains_key(&object.cell) {
            return false;
        }
        let Some(id) = self.next_free_id() else {
            return false;
        };
        object.id = id;
        self.used.insert(id);
        self.last_id = id;
        self.at.insert(object.cell, id);
        self.by_id.insert(id, object);
        true
    }

    /// Enter an object at an id the allocator already gave (0x006C0260 fills the id 0x0071C3A0
    /// chose, and the RTS side allocates that id first, [`crate::rts::MapObjects::allocate`]): a
    /// tree grown back 0x006C0560, a farmer's sown field 0x006C0180. The anchor takes one object
    /// (the add's own rule), and a taken id is refused. `false` when neither can be done.
    pub fn place_at(&mut self, id: u16, object: MapObject) -> bool {
        if self.by_id.contains_key(&id) || self.at.contains_key(&object.cell) {
            return false;
        }
        self.used.insert(id);
        self.last_id = self.last_id.max(id);
        self.at.insert(object.cell, id);
        self.by_id.insert(id, MapObject { id, ..object });
        true
    }

    /// The object leaves the table at its teardown (0x006BFC50): the row goes with it, and its
    /// anchor and id are free again. The engine's removal is the object's own - a cut tree
    /// (0x006BFF50), an over-ripe field (0x006BFAB0), a script's `RemoveObject`.
    pub fn remove_row(&mut self, id: u16) -> Option<MapObject> {
        self.remove_id(id)
    }

    /// The object standing on `cell`.
    pub fn at(&self, cell: Cell) -> Option<&MapObject> {
        self.at.get(&cell).and_then(|id| self.by_id.get(id))
    }

    /// The object with object-manager id `id`.
    pub fn object(&self, id: u16) -> Option<&MapObject> {
        self.by_id.get(&id)
    }

    /// Give the object `id` the script id its saved row's data packet names (SAVE-01-T33): a save
    /// of the original keeps a scripted object's script id in the packet, not in the row id,
    /// which a script's `ChangeObject` renumbers. `false` when no object has the id.
    pub fn set_script_id(&mut self, id: u16, script_id: u32) -> bool {
        match self.by_id.get_mut(&id) {
            Some(o) => {
                o.script_id = script_id;
                true
            }
            None => false,
        }
    }

    /// The allocator's cursor: the id the map or the scripts gave out last (the engine's
    /// `+0x4C008` word, chunk `0x12`'s first header word).
    pub fn last_id(&self) -> u16 {
        self.last_id
    }

    /// Every object in id order.
    pub fn iter(&self) -> impl Iterator<Item = &MapObject> {
        self.by_id.values()
    }

    /// The number of objects.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// `ObjectExistXY{X, Y, ObjectId}`: an object of type `kind` stands on `cell`.
    pub fn exists(&self, cell: Cell, kind: u16) -> bool {
        self.at(cell).is_some_and(|o| o.kind == kind)
    }

    /// `ChangeObject{X, Y, Object, Angle}`: the misc object on `cell` becomes `kind`; its angle
    /// A map object's angle as the object manager stores it (0x0071E040, SCRIPT-02-40): a value
    /// below 0x167 (359) is stored, anything else becomes 0, so 359+ degrees wrap to 0 and the
    /// stored domain is 0..=358.
    pub fn stored_angle(angle: u16) -> u16 {
        if angle < 0x167 {
            angle
        } else {
            0
        }
    }

    /// `ChangeObject{X, Y, Object, Angle}`: a changeable object type there becomes `kind`; the
    /// angle changes only when one is given. An object that scripts may not change keeps its type.
    pub fn change(&mut self, cell: Cell, kind: u16, angle: Option<u16>) -> bool {
        if !is_misc(kind) {
            return false;
        }
        let Some(id) = self.at.get(&cell).copied() else {
            return false;
        };
        let Some(object) = self.by_id.get_mut(&id) else {
            return false;
        };
        // The handler (0x00757240) tests the standing object's type with the same predicate
        // as the new one: a tree, a block or a special is not changed.
        if is_special(object.kind) || !is_misc(object.kind) {
            return false;
        }
        object.kind = kind;
        if let Some(a) = angle {
            // 0x00757240's ChangeAngle branch runs the manager's setter 0x0071E040.
            object.angle = MapObjectTable::stored_angle(a);
        }
        true
    }

    /// `SetObject`/`RemoveObject`: place a misc object on the cell, or remove the one there.
    ///
    /// `delete` removes the object when `kind` is 0 or matches it (the script's `Object`
    /// argument; `RemoveObject` names the type). Otherwise a misc object is placed on a free
    /// anchor (the loader refuses an occupied cell, 0x006C0260). `destroy_npc` takes a figure
    /// standing on the cell out of the world.
    pub fn set(
        &mut self,
        cell: Cell,
        kind: u16,
        angle: u16,
        delete: bool,
        destroy_npc: bool,
    ) -> bool {
        if delete {
            let Some(id) = self.at.get(&cell).copied() else {
                return false;
            };
            let Some(object) = self.by_id.get(&id) else {
                return false;
            };
            // `RemoveObject` names the type; 0 removes whatever stands there. A bindstone,
            // monument or portal stays (the engine's special slots have their own loaders).
            if is_special(object.kind) || (kind != 0 && object.kind != kind) {
                return false;
            }
            self.remove_id(id);
            return true;
        }
        if !is_misc(kind) || cell == Cell::new(0, 0) {
            return false;
        }
        // The loader's add refuses an anchor that already holds an object (0x006C0260);
        // `ChangeObject` is the action that replaces one.
        if self.at.contains_key(&cell) {
            return false;
        }
        let added = self.add(MapObject {
            id: 0,
            kind,
            cell,
            // The placement path 0x006C0260 runs the manager's angle setter 0x0071E040 too
            // (SCRIPT-02-40), so a script's out-of-domain angle lands as 0.
            angle: MapObjectTable::stored_angle(angle),
            script_id: 0,
            xdata: BTreeMap::new(),
            dialog: false,
        });
        if added && destroy_npc {
            self.pending_kill = Some(cell);
        }
        added
    }

    /// `SpecialSetObject`: several `(x, y, object, angle)` placements; returns how many were
    /// accepted.
    pub fn set_many(&mut self, objects: &[(u16, u16, u16, u16)]) -> usize {
        objects
            .iter()
            .filter(|&&(x, y, kind, angle)| self.set(Cell::new(x, y), kind, angle, false, false))
            .count()
    }

    /// The cell a `destroy_npc` placement wants cleared, once.
    pub fn take_pending_kill(&mut self) -> Option<Cell> {
        self.pending_kill.take()
    }

    /// The id the allocator gives next (0x0071C3A0): the first free id after `last_id`,
    /// wrapping from `0x3FFF` to 1.
    pub fn next_free_id(&self) -> Option<u16> {
        // `>=` rather than `id + 1`: a save's cursor word can hold any value, 0xFFFF included.
        let after = |id: u16| if id >= 0x3FFF { 1 } else { id + 1 };
        let mut id = after(self.last_id);
        for _ in 1..0x4000 {
            if !self.used.contains(&id) {
                return Some(id);
            }
            id = after(id);
        }
        None
    }

    /// Replace the table with the rows of a save's object chunk (SAVE-01-T3): the save carries
    /// the world's table, so what a script changed, placed or removed before the save is what
    /// stands after the load. A map object's script id and portal x-data survive by id (the
    /// rows do not carry them; they belong to the map record the id was given from). `cursor`
    /// is the save's allocator word; the table's cursor never goes below it or below a row id.
    pub fn load_saved(&mut self, rows: impl IntoIterator<Item = SavedObject>, cursor: u16) {
        let mut by_id = BTreeMap::new();
        let mut at = BTreeMap::new();
        let mut used = BTreeSet::new();
        let mut last = self.last_id.max(cursor);
        for row in rows {
            let (script_id, xdata, marked) = match self.by_id.get(&row.id) {
                Some(old) => (old.script_id, old.xdata.clone(), old.dialog),
                None => (0, BTreeMap::new(), false),
            };
            last = last.max(row.id);
            used.insert(row.id);
            at.insert(row.cell, row.id);
            by_id.insert(
                row.id,
                MapObject {
                    id: row.id,
                    kind: row.kind,
                    cell: row.cell,
                    angle: row.angle,
                    script_id,
                    xdata,
                    // The saved bit, or a mark the script host already set on this object.
                    dialog: row.dialog || marked,
                },
            );
        }
        self.by_id = by_id;
        self.at = at;
        self.used = used;
        self.last_id = last;
        // The rows' bits are the saved state: the dialogs a script took away stay away
        // (UI-01-R30-talkstate30-1).
        self.dialog_known = true;
    }

    fn remove_id(&mut self, id: u16) -> Option<MapObject> {
        let object = self.by_id.remove(&id)?;
        self.at.remove(&object.cell);
        self.used.remove(&id);
        Some(object)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn object(id: u16, kind: u16, cell: Cell, angle: u16) -> MapObject {
        MapObject {
            id,
            kind,
            cell,
            angle,
            script_id: 0,
            xdata: BTreeMap::new(),
            dialog: false,
        }
    }

    /// SCRIPT-02-40: the object manager's angle setter (0x0071E040) stores a value below 0x167
    /// and 0 for anything else - a script's 359 / 720 / 0xFFFF lands as 0, on both the placement
    /// and the change path.
    #[test]
    fn an_out_of_domain_angle_is_stored_as_zero() {
        assert_eq!(MapObjectTable::stored_angle(358), 358);
        assert_eq!(MapObjectTable::stored_angle(359), 0);
        assert_eq!(MapObjectTable::stored_angle(720), 0);
        assert_eq!(MapObjectTable::stored_angle(u16::MAX), 0);
        let mut t = MapObjectTable::default();
        let mut gate = object(0, 803, Cell::new(4, 4), 90);
        t.add(gate.clone());
        assert!(t.change(Cell::new(4, 4), 803, Some(361)));
        assert_eq!(t.at(Cell::new(4, 4)).map(|o| o.angle), Some(0));
        assert!(t.change(Cell::new(4, 4), 803, Some(180)));
        assert_eq!(t.at(Cell::new(4, 4)).map(|o| o.angle), Some(180));
        // The placement path runs the same setter.
        gate.cell = Cell::new(6, 6);
        gate.angle = 400;
        assert!(t.set(Cell::new(6, 6), 803, 400, false, false));
        assert_eq!(t.at(Cell::new(6, 6)).map(|o| o.angle), Some(0));
    }

    #[test]
    fn a_scripts_dialog_flag_reaches_the_object_with_that_script_id() {
        let mut t = MapObjectTable::default();
        let mut chest = object(0, 928, Cell::new(5, 5), 0);
        chest.script_id = 2494;
        t.add(chest);
        t.add(object(0, 929, Cell::new(6, 6), 0));
        assert!(!t.set_dialog_by_script(0, true), "script id 0 is no object");
        assert!(!t.set_dialog_by_script(7, true), "no such script id");
        assert!(t.set_dialog_by_script(2494, true));
        assert!(t.object_at_kind(Cell::new(5, 5), 928).unwrap().dialog);
        assert!(!t.object_at_kind(Cell::new(6, 6), 929).unwrap().dialog);
        assert!(t.object_at_kind(Cell::new(5, 5), 929).is_none());
        assert!(t.set_dialog_by_script(2494, false));
        assert!(!t.object_at_kind(Cell::new(5, 5), 928).unwrap().dialog);
    }

    #[test]
    fn a_dialog_a_script_took_away_stays_away_across_a_load() {
        // UI-01-R30-talkstate30-1: a first load marks what the machines wait on; a loaded save's
        // rows carry the bits the scripts left, and the load's re-mark does not raise them again.
        let mut t = MapObjectTable::default();
        let mut chest = object(0, 928, Cell::new(5, 5), 0);
        chest.script_id = 2494;
        assert!(t.add(chest));
        let id = t.object_at_kind(Cell::new(5, 5), 928).unwrap().id;
        let waits = BTreeSet::from([2494]);
        assert_eq!(t.mark_dialogs(&waits), 1, "a fresh map takes the mark");
        assert!(t.set_dialog_by_script(2494, false), "the key dialog ends");
        t.load_saved(
            [SavedObject {
                id,
                kind: 928,
                cell: Cell::new(5, 5),
                angle: 0,
                dialog: false,
            }],
            id,
        );
        assert!(t.dialogs_known());
        assert_eq!(t.mark_dialogs(&waits), 0, "a loaded save takes no mark");
        assert!(!t.object(id).unwrap().dialog, "the spent chest stays spent");
    }

    #[test]
    fn the_misc_ranges_are_the_engines() {
        // Retired: the Lua comment's ranges (768-1003, 1920-2175), which refused every gate from
        // the elf gate (2583) up. 0x006BC860 is the rule (OBJECT-01-14).
        assert!(is_misc(0x300));
        assert!(is_misc(0x3EB));
        assert!(is_misc(0x3EC), "the engine takes up to 0x3FF");
        assert!(is_misc(0x3FF));
        assert!(!is_misc(0x400));
        assert!(is_misc(0x780));
        assert!(is_misc(0x87F));
        assert!(!is_misc(0x880));
        assert!(!is_misc(0x205));
        // The gates the shipped scripts name, closed and open: palisade, elf, dark elf, fire
        // elf, indoor, empyria, metal.
        for gate in [
            2607, 2608, 2583, 2584, 2602, 2603, 2756, 2772, 3071, 3072, 3014, 3022, 3158, 3159,
            3160, 3161, 3240, 3241,
        ] {
            assert!(is_misc(gate), "gate {gate}");
        }
        for not in [
            0x301, 0x303, 0x309, 0x30A, 0xB2B, 0x500, 0x5FF, 0x97F, 0x1000,
        ] {
            assert!(!is_misc(not), "{not:#x}");
        }
    }

    #[test]
    fn an_anchor_takes_one_object_and_the_ids_follow_file_order() {
        let mut t = MapObjectTable::default();
        t.add(object(0, 0x205, Cell::new(3, 4), 0));
        t.add(object(0, 0x206, Cell::new(3, 4), 0));
        t.add(object(0, 0x207, Cell::new(5, 6), 90));
        assert_eq!(t.len(), 2);
        assert_eq!(
            t.at(Cell::new(3, 4)).map(|o| (o.id, o.kind)),
            Some((1, 0x205))
        );
        assert_eq!(
            t.at(Cell::new(5, 6)).map(|o| (o.id, o.angle)),
            Some((2, 90))
        );
        assert!(t.exists(Cell::new(3, 4), 0x205));
        assert!(!t.exists(Cell::new(3, 4), 0x206));
    }

    #[test]
    fn change_and_remove_only_touch_misc_objects() {
        let mut t = MapObjectTable::default();
        t.add(object(0, 0x301, Cell::new(1, 1), 0));
        t.add(object(0, 800, Cell::new(2, 2), 30));
        assert!(
            !t.change(Cell::new(1, 1), 801, None),
            "a bindstone is no misc"
        );
        assert!(t.change(Cell::new(2, 2), 803, None));
        assert_eq!(t.at(Cell::new(2, 2)).map(|o| o.kind), Some(803));
        assert_eq!(t.at(Cell::new(2, 2)).map(|o| o.angle), Some(30));
        assert!(t.change(Cell::new(2, 2), 809, Some(45)));
        assert_eq!(t.at(Cell::new(2, 2)).map(|o| o.angle), Some(45));
        assert!(
            !t.set(Cell::new(2, 2), 803, 0, true, false),
            "the type must match"
        );
        assert!(t.set(Cell::new(2, 2), 809, 0, true, false));
        assert!(t.at(Cell::new(2, 2)).is_none());
        assert!(
            !t.set(Cell::new(1, 1), 0, 0, true, false),
            "the bindstone stays"
        );
    }

    #[test]
    fn a_gate_above_the_lua_comments_range_changes() {
        // The palisade gate (closed 2607, open 2608) and the elf gate (2583/2584) are outside
        // the ranges the Lua comment names; the engine changes them (0x006BC860).
        let mut t = MapObjectTable::default();
        t.add(object(0, 2607, Cell::new(9, 9), 140));
        assert!(t.change(Cell::new(9, 9), 2608, None));
        assert_eq!(t.at(Cell::new(9, 9)).map(|o| o.kind), Some(2608));
        // A standing object the engine does not take (a block, 0x500..=0x5FF) keeps its type.
        t.add(object(0, 0x520, Cell::new(10, 10), 0));
        assert!(!t.change(Cell::new(10, 10), 2608, None));
    }

    #[test]
    fn place_at_fills_the_allocator_s_id_and_the_teardown_frees_the_row_again() {
        let mut t = MapObjectTable::default();
        t.add(object(0, 800, Cell::new(1, 1), 0));
        assert!(
            !t.place_at(1, object(0, 0x205, Cell::new(2, 2), 0)),
            "a taken id is refused"
        );
        assert!(t.place_at(7, object(0, 0x205, Cell::new(2, 2), 0)));
        assert_eq!(
            t.at(Cell::new(2, 2)).map(|o| (o.id, o.kind)),
            Some((7, 0x205)),
            "the row takes the id the allocator gave"
        );
        assert_eq!(t.last_id(), 7);
        assert!(
            !t.place_at(8, object(0, 0x205, Cell::new(2, 2), 0)),
            "one object per anchor"
        );
        assert_eq!(t.remove_row(7).map(|o| (o.id, o.kind)), Some((7, 0x205)));
        assert!(t.at(Cell::new(2, 2)).is_none());
        assert!(t.place_at(7, object(0, 0x205, Cell::new(2, 2), 0)));
    }

    #[test]
    fn a_saved_cursor_past_the_id_range_wraps_to_one() {
        let mut t = MapObjectTable::default();
        t.load_saved(std::iter::empty(), u16::MAX);
        assert_eq!(t.next_free_id(), Some(1));
    }

    #[test]
    fn placing_takes_the_next_free_id_and_refuses_an_occupied_anchor() {
        let mut t = MapObjectTable::default();
        t.add(object(0, 800, Cell::new(1, 1), 0));
        t.add(object(0, 801, Cell::new(2, 2), 0));
        assert!(
            !t.set(Cell::new(1, 1), 0x780, 15, false, false),
            "one object per anchor"
        );
        assert!(t.set(Cell::new(9, 9), 0x781, 15, false, false));
        assert_eq!(
            t.at(Cell::new(9, 9)).map(|o| (o.id, o.kind, o.angle)),
            Some((3, 0x781, 15))
        );
        assert!(
            !t.set(Cell::new(8, 8), 0x205, 0, false, false),
            "not a misc object"
        );
    }

    #[test]
    fn a_destroy_npc_request_is_kept_for_the_world() {
        let mut t = MapObjectTable::default();
        assert!(t.set(Cell::new(4, 5), 800, 0, false, true));
        assert_eq!(t.take_pending_kill(), Some(Cell::new(4, 5)));
        assert_eq!(t.take_pending_kill(), None);
    }

    #[test]
    fn loading_a_save_replaces_the_table_and_keeps_the_map_records_script_ids() {
        let mut t = MapObjectTable::default();
        t.add(object(0, 800, Cell::new(1, 1), 0));
        t.add(object(0, 801, Cell::new(2, 2), 30));
        assert!(t.change(Cell::new(2, 2), 803, None), "the gate opens");
        assert!(t.set(Cell::new(9, 9), 805, 15, false, false), "one placed");
        let placed = t.at(Cell::new(9, 9)).map(|o| o.id).unwrap();

        // The save of that world: the gate opened, a prop removed, the placed object kept.
        t.load_saved(
            [
                SavedObject {
                    id: 1,
                    kind: 800,
                    cell: Cell::new(1, 1),
                    angle: 0,
                    dialog: false,
                },
                SavedObject {
                    id: 2,
                    kind: 803,
                    cell: Cell::new(2, 2),
                    angle: 30,
                    dialog: false,
                },
                SavedObject {
                    id: placed,
                    kind: 805,
                    cell: Cell::new(9, 9),
                    angle: 15,
                    dialog: false,
                },
            ],
            12,
        );
        assert_eq!(t.len(), 3);
        assert_eq!(t.at(Cell::new(2, 2)).map(|o| o.kind), Some(803));
        assert_eq!(t.at(Cell::new(9, 9)).map(|o| o.id), Some(placed));
        assert_eq!(t.last_id(), 12, "the save's allocator cursor");
        assert!(t.at(Cell::new(1, 1)).is_some());
        // The round trip is stable: loading the same rows again changes nothing.
        let before = t.clone();
        t.load_saved(
            [
                SavedObject {
                    id: 1,
                    kind: 800,
                    cell: Cell::new(1, 1),
                    angle: 0,
                    dialog: false,
                },
                SavedObject {
                    id: 2,
                    kind: 803,
                    cell: Cell::new(2, 2),
                    angle: 30,
                    dialog: false,
                },
                SavedObject {
                    id: placed,
                    kind: 805,
                    cell: Cell::new(9, 9),
                    angle: 15,
                    dialog: false,
                },
            ],
            12,
        );
        assert_eq!(t, before);
    }
}
