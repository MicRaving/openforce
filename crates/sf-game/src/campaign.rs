// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign's map objects and what a player carries from map to map (CAMPAIGN-01).
//!
//! Portals are the map's chunk `0x23` records (CAMPAIGN-01-01): one object of type `0x30A` per
//! record at the record's cell, with the portal id in x-data `0x1F`. Using one (job 102, INPUT-01-07)
//! raises the change-map request (CAMPAIGN-01-05); the app resolves the id through `GameData.cff`
//! table 2053 (`portals`) and table 2052 (`platforms`) and builds the next map
//! (CAMPAIGN-01-03/-18).
//!
//! The player's bind points are the entry list of `DB` chunk `0x815` v4 (CAMPAIGN-01-13): the last
//! entry is the active one, the avatar comes back there after death (CAMPAIGN-01-16), and a claimed
//! bindstone appends one (CAMPAIGN-01-15).
//!
//! The player's own state — the avatar figure, the purse and backpack, experience and ability
//! slots, the rune board and the memorised spells, the bind points — is the player database
//! (CAMPAIGN-01-12) and is never rebuilt when the map changes: [`PlayerCarry`] takes it out of one
//! world and [`World::give_player_carry`] hands it to the next. The map's RTS state (stock, rune
//! power, army level, upgrades) is **not** the player database: it is the map's own player slot
//! (`0x15`) and stays with the map (r63, O5-23, final-fix12).

use std::collections::BTreeMap;

use sf_map::MapDocument;

use crate::effects::EffectAt;
use crate::figure::{figure_flags, Cell, Figure};
use crate::job::{job_flags, JobId, JobRecord, JobTarget};
use crate::loot::Inventory;
use crate::rts::objects::SpecialObject;
use crate::spellmemory::MEMORY_SLOTS;
use crate::world::World;

/// The portal object type of chunk `0x23` (and of the tutorial's chunk-`0x1D` records).
pub const PORTAL_OBJECT: u16 = 0x30A;
/// The second type the job-102 arrival accepts (none in the campaign corpus).
pub const PORTAL_OBJECT_ALT: u16 = 0xB2B;
/// The bindstone's chunk-2050 object id (`0x1E`, CAMPAIGN-01-02).
pub const BINDSTONE_OBJECT: u16 = 0x301;

/// The player's initial bind point on a campaign map: the map's **first bindstone object** in
/// chunk `0x1E` order (`BINDSTONE_OBJECT`), which is also the map start a death with no claimed
/// stone returns to (CAMPAIGN-01-B3). `AppMenu::StartGame` (0x00599040) collects every `0x1E`
/// record whose object id is `0x301` (`0x00969B31`, the filter 0x00969860) and takes the **first**
/// cell of that list; `0x005A1A40` writes it into the hero block at `+0x5D`. The map's chunk-`0x37`
/// start-point records are the same stones on Greyfell and Liannon but not on Mirraw Thur, where
/// the first `0x37` record (34,431) lies 400 cells from the start monument the campaign opens on
/// and the first `0x1E` bindstone is the one beside it (47,66).
pub fn campaign_bind_point(doc: &sf_map::MapDocument) -> Option<Cell> {
    doc.views
        .specials
        .iter()
        .find(|o| o.special_type == BINDSTONE_OBJECT)
        .map(|o| Cell::new(o.id_low, o.id_high))
}
/// Job 102 WalkToPortal (INPUT-01-07): the job that walks the avatar onto a portal.
pub const WALK_TO_PORTAL: JobId = JobId::WALK_TO_PORTAL;

/// The portal's ring in cells: the mouse-over/selection ring is `max(1, select_size) * 0.5`
/// world units (0x00887F30, UI-01-43), a portal (object `0x30A`) has select size 8.0, so 4.0 world
/// units - at the renderer's 1.4 world units per cell (`sf_render::std_camera::CELL_SIZE`; the
/// app's `portal_ring_matches_the_renderers_cell` test pins the pair). The circle a click picks
/// and the circle the avatar travels in (O5-32, CAMPAIGN-01-05b).
pub const PORTAL_RING_CELLS: f32 = 4.0 / 1.4;

// How far from the bind point the avatar's re-entry searches for a free cell: the engine's
// free-place search 0x0074E9A0 takes a ring range `{first, last}` and every avatar placement
// passes `{0, 10}` (the local teleport 0x00727760, the respawn 0x00755AE0 / 0x007580B0, the
// placement 0x006BA730), a 21 x 21 square (CAMPAIGN-01-14). The radius is the
// `campaign.bind_search_radius` rule.

/// The effect a local teleport plays on the avatar (event 0x1C, CAMPAIGN-01-14).
pub const TELEPORT_EFFECT: u16 = 0x1C;

/// A figure the player takes across a map change besides the avatar (CAMPAIGN-01-12): a summoned
/// rune hero or another of the player's companions. The engine keeps heroes in the player
/// One portal object: where it stands, its angle and the portal id of its x-data `0x1F`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortalObject {
    pub cell: Cell,
    pub angle: u16,
    /// A row key of `GameData.cff` table 2053; 0 means the object does nothing (CAMPAIGN-01-05).
    pub portal_id: u16,
}

/// One entry of the player's bind point list (`DB` chunk `0x815` v4): a platform and a cell.
/// The DB record is `{u32 platform, u16 x, u16 y}`, 8 bytes (CAMPAIGN-01-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BindPoint {
    pub platform: u32,
    pub x: u16,
    pub y: u16,
}

impl BindPoint {
    pub fn at(platform: u32, cell: Cell) -> Self {
        Self {
            platform,
            x: cell.x,
            y: cell.y,
        }
    }

    pub fn cell(self) -> Cell {
        Cell::new(self.x, self.y)
    }
}

/// A player's request to change the map, raised when the avatar arrives on a portal
/// (`0x1B` in the engine's event table, CAMPAIGN-01-05).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapChange {
    pub portal_id: u16,
    pub player: u16,
}

// How often the engine re-queues a pending player-respawn event while the player slot is in use
// (`0x00758E00`: `clock + 200`, CAMPAIGN-01-16). 20 s at the 10-step-a-second tick (CORE-01-10);
// the value is the `campaign.respawn_heartbeat_ticks` rule.

/// One player-respawn entry of the world's scheduled-event queue (the engine's event id 7, a
/// `{u32 due tick, 0x48-byte event}` record, CAMPAIGN-01-16). `due` is the tick the entry runs;
/// `requested` says the app answered it (command `0xFF1`), so the run is the placement instead of
/// a repeating notice. One entry per player; a death opens it, the placement ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingRespawn {
    pub player: u16,
    pub due: u64,
    pub requested: bool,
}

/// The first platform id of the two add-on campaigns (Breath of Winter 101.., Shadow of the
/// Phoenix 200..); the base campaign and the tutorial (platforms below) keep their start rule.
const ADDON_PLATFORMS: u32 = 100;

/// Where a portal id leads: table 2053's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortalTarget {
    pub platform: u32,
    pub x: u16,
    pub y: u16,
    /// Table 2053's `Flags` byte; the meaning is not established (the rewrite calls it
    /// "is default"), so nothing reads it but the table dump.
    pub flags: u8,
}

/// Tables 2052 `platforms` and 2053 `portals` of `GameData.cff`, read once per install.
#[derive(Clone, Debug, Default)]
pub struct CampaignTables {
    portals: BTreeMap<u16, PortalTarget>,
    /// PlatformID -> the map path without the extension (`Campaign\001_liannon`).
    platforms: BTreeMap<u32, String>,
}

impl CampaignTables {
    /// Read both tables; a missing table leaves the map's portals inert.
    pub fn from_database(db: &sf_data::Database) -> Self {
        let mut tables = Self::default();
        if let Some(table) = db.table(2053) {
            for row in table.iter() {
                let (Some(id), Some(platform)) = (row.u16("PortalID"), row.u32("PlatformID"))
                else {
                    continue;
                };
                tables.portals.insert(
                    id,
                    PortalTarget {
                        platform,
                        x: row.u16("TargetX").unwrap_or(0),
                        y: row.u16("TargetY").unwrap_or(0),
                        flags: row.u8("Flags").unwrap_or(0),
                    },
                );
            }
        }
        if let Some(table) = db.table(2052) {
            for row in table.iter() {
                let (Some(id), Some(file)) =
                    (row.u32("PlatformID"), row.string_display("Filename"))
                else {
                    continue;
                };
                if !file.is_empty() {
                    tables.platforms.insert(id, file);
                }
            }
        }
        tables
    }

    /// Where `portal_id` leads (`None` for a portal the table does not know).
    pub fn target(&self, portal_id: u16) -> Option<PortalTarget> {
        self.portals.get(&portal_id).copied()
    }

    /// The platform's default arrival: the cell of table 2053's `IsDefault` row (`Flags` 1) of
    /// that platform, the lowest portal id when it has several (SCRIPT-01-60).
    pub fn default_arrival(&self, platform: u32) -> Option<Cell> {
        self.portals
            .iter()
            .find(|(_, t)| t.platform == platform && t.flags == 1)
            .map(|(_, t)| Cell::new(t.x, t.y))
    }

    /// The map path (without `.map`) of a platform: `Campaign\001_liannon`.
    pub fn map_file(&self, platform: u32) -> Option<&str> {
        self.platforms.get(&platform).map(String::as_str)
    }

    /// Every platform the table names, ascending, with its map path (`Campaign\001_liannon`).
    /// The dev menu's map list uses it; a caller still checks that the map file exists.
    pub fn platforms(&self) -> impl Iterator<Item = (u32, &str)> + '_ {
        self.platforms.iter().map(|(id, file)| (*id, file.as_str()))
    }

    /// A short name for a platform, from table 2052's file (`Campaign\001_liannon` -> `Liannon`).
    /// The table's own `StringID` is not the map name in this install (it resolves to quest text or
    /// no text at all), so the name is the file's last component without its file-number prefix
    /// (ours; the editor's `campaign::data::map_title` applies the same rule).
    pub fn map_title(&self, platform: u32) -> Option<String> {
        let file = self.map_file(platform)?;
        let stem = file.rsplit(['\\', '/']).next().unwrap_or(file);
        let stem = stem.strip_suffix(".map").unwrap_or(stem);
        let stem = stem.split_once('_').map_or(stem, |(prefix, rest)| {
            match map_name_prefix(prefix, rest) {
                true => rest,
                false => stem,
            }
        });
        let mut out = String::new();
        for part in stem.split('_') {
            if !out.is_empty() {
                out.push(' ');
            }
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// Which platform a map path names (`map\Campaign\001_liannon.map`,
    /// `Campaign\001_liannon` and a full disk path all match table 2052's file), compared
    /// case-insensitively as Windows does.
    pub fn platform_of_map(&self, map_path: &str) -> Option<u32> {
        let normal = map_path.replace('/', "\\").to_ascii_lowercase();
        let normal = normal.strip_suffix(".map").unwrap_or(&normal);
        self.platforms.iter().find_map(|(id, file)| {
            let file = file.replace('/', "\\").to_ascii_lowercase();
            let file = file.strip_suffix(".map").unwrap_or(&file).to_string();
            (normal == file || normal.ends_with(&format!("\\{file}"))).then_some(*id)
        })
    }

    /// Every portal row, for the tools and the tests.
    pub fn portals(&self) -> impl Iterator<Item = (u16, PortalTarget)> + '_ {
        self.portals.iter().map(|(id, t)| (*id, *t))
    }
}

/// Whether a map file's first underscore-separated part is the install's file number rather than
/// part of the name: at least one digit and nothing but digits and capital letters (`000`,
/// `P101`, `008NP`). A part with any other character (`Coop`, `SotP-The`) is a name.
fn map_name_prefix(prefix: &str, rest: &str) -> bool {
    !prefix.is_empty()
        && !rest.is_empty()
        && prefix.chars().any(|c| c.is_ascii_digit())
        && prefix
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
}

/// The player's state that crosses a map change (the player database, CAMPAIGN-01-12): the avatar
/// figure and its account. The old map's dynamic state stays behind in its platform dump.
#[derive(Clone, Debug)]
pub struct PlayerCarry {
    pub player: u16,
    pub figure: Figure,
    /// The hero's display name (the engine's hero block name; SAVE-01-T17): the shell's typed
    /// name, carried so a map change cannot lose it (pt-bow3 Y6).
    pub name: String,
    pub inventory: Option<Inventory>,
    pub copper: u32,
    pub progress: Option<crate::experience::HeroProgress>,
    pub abilities: Option<Vec<[u8; 3]>>,
    pub kills: Vec<(u16, u32)>,
    pub board: Option<crate::heroes::RuneBoard>,
    pub equipment: Vec<(u8, [u16; 16])>,
    pub memory: Vec<(u8, [u16; MEMORY_SLOTS])>,
    pub heroes: Vec<(u8, crate::heroes::HeroRecord)>,
    /// What the merchants hold once a trade or a load changed it (`None` while it is the tables'
    /// own). The goods are one table for the whole game (player database chunk `0x7FA`, ITEM-01-4),
    /// so a map built for the change would otherwise start every merchant from the tables again
    /// and a revisit would lose the trades.
    pub merchant_goods:
        Option<std::collections::BTreeMap<u16, std::collections::BTreeMap<u16, u16>>>,
    /// `DB` chunk `0x815` v4: the entries in acquisition order, last = active.
    pub bind_points: Vec<BindPoint>,
    /// The player's statistics record: the engine's table is one for the whole game, so it
    /// crosses a map change (SAVE-01-T29).
    pub stats: Option<crate::player_stats::PlayerStats>,
}

impl World {
    /// Place the map's portal objects (CAMPAIGN-01-01): one [`PortalObject`] per chunk-`0x23`
    /// record, in file order, with the portal id in x-data `0x1F`. The cell's object footprint is
    /// already stamped by the grid's placement pass.
    pub fn place_campaign_objects(&mut self, doc: &MapDocument) {
        // The object table of the map (SCRIPT-02-06): the `0x1D` objects, the portals and the
        // specials, numbered as the save numbers them (SAVE-01-T3).
        self.map_objects = crate::objects::MapObjectTable::from_map(doc);
        self.portals = doc
            .views
            .portals
            .iter()
            .map(|p| PortalObject {
                cell: Cell::new(p.cell.x(), p.cell.y()),
                angle: p.x,
                portal_id: p.prop,
            })
            .collect();
    }

    /// The index of the portal object standing on `cell`.
    pub fn portal_at(&self, cell: Cell) -> Option<usize> {
        self.portals.iter().position(|p| p.cell == cell)
    }

    /// The portal whose ring holds `cell` ([`PORTAL_RING_CELLS`]): the circle a click uses and the
    /// circle the avatar travels in (O5-32).
    pub fn portal_in_ring(&self, cell: Cell) -> Option<usize> {
        self.portal_near(cell, PORTAL_RING_CELLS)
    }

    /// The nearest portal within `radius` cells of `cell`, ties going to the earlier portal.
    ///
    /// The original picks an object anywhere inside its **select size**, not only on its own
    /// ground cell: the mouse-over/selection ring is `max(1, select_size) * 0.5` world units
    /// (`0x00887F30` reads the object's virtual `+0x2C`; UI-01-43). A world portal is object
    /// `0x30A`, whose select size is 8.0, so its radius is 4.0 world units - about 2.9 cells at
    /// `sf_render::std_camera::CELL_SIZE`. Picking the portal's cell alone made portals almost
    /// impossible to use (r63, item 14).
    pub fn portal_near(&self, cell: Cell, radius: f32) -> Option<usize> {
        let r2 = radius * radius;
        self.portals
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let dx = f32::from(cell.x.abs_diff(p.cell.x));
                let dy = f32::from(cell.y.abs_diff(p.cell.y));
                let d2 = dx * dx + dy * dy;
                (d2 <= r2).then_some((i, d2))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(i, _)| i)
    }

    /// The portal object whose id is `portal_id` (the job target carries the index, this finds it
    /// again when a save or a rebuild changed the list).
    pub fn portal_with_id(&self, portal_id: u16) -> Option<usize> {
        self.portals.iter().position(|p| p.portal_id == portal_id)
    }

    /// Order `index` to walk onto the portal object at `portal` (job 102, INPUT-01-07): the
    /// target is the object (type 3) at the portal's cell. On arrival the job raises the map
    /// change (CAMPAIGN-01-05).
    pub fn order_use_portal(&mut self, index: u16, portal: usize) -> bool {
        let Some(object) = self.portals.get(portal).copied() else {
            return false;
        };
        self.leave_formation(index);
        self.leave_through_door(index);
        if let Some(f) = self.figure_mut(index) {
            f.next_job = JobRecord {
                id: WALK_TO_PORTAL,
                flags: job_flags::MANUAL_JOB_CHANGE | job_flags::RUN_MODE,
                walking_mode: 1,
                target: JobTarget {
                    kind: 3,
                    index: u16::try_from(portal).unwrap_or(0),
                    x: object.cell.x,
                    y: object.cell.y,
                },
                walk_to: (object.cell.x, object.cell.y),
                ..JobRecord::default()
            };
        }
        true
    }

    /// The change-map request the last portal arrival raised, once (`0x1B`, CAMPAIGN-01-05). The
    /// app resolves it and rebuilds the world on the portal's platform.
    pub fn take_map_change(&mut self) -> Option<MapChange> {
        self.map_change.take()
    }

    /// The change-map request without taking it (the probes read it).
    pub fn map_change(&self) -> Option<MapChange> {
        self.map_change
    }

    /// Append a bind point (`DB 0x815` add, CAMPAIGN-01-13): a duplicate of the same platform and
    /// cell is refused. Returns whether the list grew.
    pub fn add_bind_point(&mut self, point: BindPoint) -> bool {
        if self.bind_points.contains(&point) {
            return false;
        }
        self.bind_points.push(point);
        true
    }

    /// Append a bind point to `player`'s list. The engine keeps the list on each player record
    /// (the vector at player record `+0x14`, CAMPAIGN-01-13); the save's `DB 0x815` chunk is the
    /// save player's, so the local player's list is [`World::bind_points`] and the other clans'
    /// lists live in [`World::foreign_bind_points`] (not saved — a foreign player's list across
    /// a save/load is unmodelled, draft).
    pub fn add_bind_point_for(&mut self, player: u16, point: BindPoint) -> bool {
        if player == crate::avatar::HERO_OWNER {
            return self.add_bind_point(point);
        }
        let list = self.foreign_bind_points.entry(player).or_default();
        if list.contains(&point) {
            return false;
        }
        list.push(point);
        true
    }

    /// `player`'s bind points: the save player's list, or their own for another clan.
    pub fn bind_points_of(&self, player: u16) -> &[BindPoint] {
        if player == crate::avatar::HERO_OWNER {
            &self.bind_points
        } else {
            self.foreign_bind_points
                .get(&player)
                .map_or(&[], Vec::as_slice)
        }
    }

    /// The active bind point (`DB 0x815`'s last entry, CAMPAIGN-01-13): **one point for the
    /// player, on whatever map it was claimed on**. The engine keeps it in the player record at
    /// `+0x71` and makes the list's last entry active (`0x0064FC40` reads it, `0x00650710` sets
    /// it, `0x0064FA40` falls back to the list's new last entry when it is removed).
    pub fn active_bind_point(&self) -> Option<BindPoint> {
        self.bind_points.last().copied()
    }

    /// Where the player comes back after death **on this map** (CAMPAIGN-01-16b): the active bind
    /// point when it lies here, else the map's first start point (chunk `0x37`, the campaign's
    /// initial bind point, 01-B3) when the player holds no point at all. `None` when the active
    /// point is on **another platform** - that death is a map change
    /// ([`World::respawn_map_change`]), never a cell of that map used here (by construction:
    /// no caller can receive another platform's cell as a target).
    pub fn respawn_target(&self) -> Option<Cell> {
        match self.active_bind_point() {
            Some(p) if p.platform == self.platform => Some(p.cell()),
            Some(_) => None,
            None => self.map_start,
        }
    }

    /// The map change a death asks for (CAMPAIGN-01-16b, `0x00628630`): the player's active bind
    /// point when its platform is not this world's. The engine compares the two (`0x00650980`,
    /// vtable `+0x1B0`), and on a difference sends command `0x1F77` with the point instead of
    /// placing the avatar locally; the avatar then arrives on the point's own map, so a
    /// coordinate of one platform is never used as a cell of another.
    pub fn respawn_map_change(&self, player: u16) -> Option<BindPoint> {
        let active = self.bind_points_of(player).last().copied()?;
        (active.platform != self.platform).then_some(active)
    }

    /// The map changes a death asked for since the last call: `(player, bind point)`.
    pub fn take_respawn_map_changes(&mut self) -> Vec<(u16, BindPoint)> {
        std::mem::take(&mut self.respawn_map_changes)
    }

    /// Command `0xFF1` (CAMPAIGN-01-16): the player closes the post-mortem screen. The engine's
    /// handler only re-times the player's pending respawn entry in the scheduled-event queue to
    /// the world clock, so the frame's pass runs it; OpenForce does the same and the placement
    /// follows in [`World::respawn_pass`] on the next tick. `false` when the player has no avatar.
    pub fn request_respawn(&mut self, player: u16) -> bool {
        if self.avatar_of(player).is_none() {
            return false;
        }
        let now = self.tick;
        match self.respawns.iter_mut().find(|r| r.player == player) {
            Some(entry) => {
                entry.due = now;
                entry.requested = true;
            }
            None => self.respawns.push(PendingRespawn {
                player,
                due: now,
                requested: true,
            }),
        }
        true
    }

    /// The respawn entries the world holds (the probes read them): one per dead player.
    pub fn pending_respawns(&self) -> &[PendingRespawn] {
        &self.respawns
    }

    /// Put back the respawn entries a save held (the entries of the saved map's dead players).
    pub fn set_pending_respawns(&mut self, entries: Vec<PendingRespawn>) {
        self.respawns = entries;
    }

    /// The respawn notices raised since the last call (the engine's message `0x1F94`, one per
    /// heartbeat while the avatar is dead).
    pub fn take_respawn_notices(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.respawn_notices)
    }

    /// The placements made since the last call: `(player, cell)`. The app reads them to move the
    /// camera and the drawn figure and to tell the scripts.
    pub fn take_respawned(&mut self) -> Vec<(u16, Cell)> {
        std::mem::take(&mut self.respawned)
    }

    /// The player death/respawn pass (CAMPAIGN-01-16), once per tick after the figures ran:
    ///
    /// 1. a fresh avatar death queues the player's respawn entry, due after the
    ///    `campaign.respawn_heartbeat_ticks` rule - the engine's event id 7 (`0x00758E00`);
    /// 2. an entry that is due and was not asked for raises a notice and re-arms itself another
    ///    heartbeat later (the engine's repeating `0x1F94`);
    /// 3. an entry the app asked for (`0xFF1`) places the avatar and ends.
    ///
    /// Deterministic: one entry per player, tick-ordered, no random draw.
    pub(crate) fn respawn_pass(&mut self) {
        let now = self.tick;
        // 1. A dead avatar opens the entry (the engine schedules event 7 on the player's death).
        if let Some(avatar) = self.avatar() {
            let owner = self.figure(avatar).map(|f| f.owner);
            if let Some(owner) = owner.filter(|_| {
                self.figure(avatar)
                    .is_some_and(|f| f.has_flag(figure_flags::DEAD))
            }) {
                if !self.respawns.iter().any(|r| r.player == owner) {
                    self.respawns.push(PendingRespawn {
                        player: owner,
                        due: now + self.rules.respawn_heartbeat_ticks,
                        requested: false,
                    });
                }
            }
        }
        // 2./3. Run the due entries in queue order.
        let mut keep = Vec::with_capacity(self.respawns.len());
        for mut entry in std::mem::take(&mut self.respawns) {
            if entry.due > now {
                keep.push(entry);
                continue;
            }
            if entry.requested {
                // The screen was closed: this is the placement. The entry ends here (ours; the
                // engine's copy keeps firing its notice, CAMPAIGN-01-16).
                // A bind point on another map is a map change, not a placement here
                // (CAMPAIGN-01-16b, 0x00628630 sends 0x1F77): the 5 % penalty comes off now
                // (the receiver takes it before the request) and the app travels; the arrival
                // revives the carried avatar (`give_player_carry`).
                if let Some(point) = self.respawn_map_change(entry.player) {
                    self.xp.lose_death_penalty(entry.player);
                    self.respawn_map_changes.push((entry.player, point));
                    continue;
                }
                if let Some(cell) = self.respawn_player(entry.player) {
                    self.respawned.push((entry.player, cell));
                }
                continue;
            }
            self.respawn_notices.push(entry.player);
            entry.due = now + self.rules.respawn_heartbeat_ticks;
            keep.push(entry);
        }
        self.respawns = keep;
    }

    /// Put a dead player's avatar back (the placement `0x1F94` leads to, ours; CAMPAIGN-01-16):
    /// the same figure is revived on the free standing place nearest [`World::respawn_target`]
    /// (the placement search 0x0074E9A0 ring), its life, mana and stamina are filled again, its
    /// corpse pose is dropped and it stands idle. The death penalty (0x00628630) comes off the
    /// hero's experience first. `None` when the player has no avatar or no place is free.
    pub fn respawn_player(&mut self, player: u16) -> Option<Cell> {
        let avatar = self.avatar_of(player)?;
        // A player who holds bindstones of the map (a free game or multiplayer seat) comes back
        // at the one nearest where it died (RTS-01-04: a bindstone is the respawn place; ours
        // the choice of the nearest); the campaign's player at its bind point.
        let died = self.figure(avatar).map(|f| f.cell);
        let own_stone = self
            .rts
            .monuments
            .values()
            .filter(|m| m.owner == player && m.is_bindstone())
            .map(|m| m.cell)
            .min_by_key(|c| died.map_or(0, |d| crate::buildings::engine_distance(*c, d)));
        let target = match own_stone {
            Some(c)
                if player
                    != self
                        .avatar()
                        .and_then(|a| self.figure(a))
                        .map_or(0, |f| f.owner) =>
            {
                c
            }
            _ => self.respawn_target()?,
        };
        // The placement search 0x0074E9A0 takes a sector filter; the engine's placements of the
        // avatar pass 0xFFFF (any sector, as the local teleport 0x00727760 does), so the place
        // need not be in the sector the avatar died in (a death across a cliff or a closed gate
        // from the bind point would otherwise never respawn).
        let cell =
            self.free_standing_near_except(target, 0, self.rules.bind_search_radius, avatar)?;
        if let Some(f) = self.figure_mut(avatar) {
            f.flags &= !(figure_flags::DEAD | figure_flags::HAS_LOOT | figure_flags::AGGROED);
            f.hate = Default::default();
            f.next_job = JobRecord::default();
            f.path_code = crate::direction::PathCode::default();
            f.path_direction = crate::direction::Direction::default();
            f.path_wish = 0;
            f.path_wait = 0;
            f.master = 0;
            f.flags &= !figure_flags::FOLLOW;
            f.stats.life.used = 0;
            f.stats.mana.used = 0;
            f.stats.stamina.used = 0;
            f.cell = cell;
            f.destination = cell;
            f.corpse = None;
        }
        self.clear_route(avatar);
        self.start_idle(avatar);
        self.respawns.retain(|r| r.player != player);
        // The death penalty comes off once the avatar stands again (0x00628630).
        self.xp.lose_death_penalty(player);
        Some(cell)
    }

    /// The standing place nearest `cell` within `radius` for figure `index`: walkable, in the
    /// figure's sector, not held by a figure that stays put. `None` when the ring search finds
    /// nothing.
    pub fn standing_place_near(&self, index: u16, cell: Cell, radius: u16) -> Option<Cell> {
        let found = self.nudge(index, cell, radius);
        (found != Cell::new(0, 0)).then_some(found)
    }

    /// The job-102 arrival (0x006EEDE0, CAMPAIGN-01-05): a figure that stood on its portal
    /// raises the change-map request with the portal's x-data id and its owner's player number.
    /// A portal id of 0 does nothing; the handler runs on arrival only, not while walking.
    ///
    /// **The portal's circle (owner O5-32, 2026-11-22; OURS - the engine's walk ends at the
    /// object, 0x006EEDE0 runs on that arrival):** the figure counts as arrived as soon as it
    /// stands inside the portal's ring, [`PORTAL_RING_CELLS`] around the portal's cell - the drawn
    /// circle the player clicks in - not only on the one cell the object's footprint leaves
    /// free. It is checked before every step, so an order given from inside the circle travels
    /// at once and a walk toward the portal travels on its first step into the circle.
    pub(crate) fn walk_to_portal(&mut self, index: u16, planner: &mut dyn crate::world::Planner) {
        if self.in_portal_ring(index) {
            self.raise_portal_change(index);
            self.enter_idle(index);
            return;
        }
        match self.walk_step(index, planner) {
            crate::collision::Walked::Moving => {}
            crate::collision::Walked::Arrived => {
                self.raise_portal_change(index);
                self.enter_idle(index);
            }
            // No way to the portal: the same cancel as every walk (the figure must not stay in
            // job 102 and fail again each tick).
            crate::collision::Walked::NoWay => self.walk_failed(index),
        }
    }

    /// The portal a figure's job 102 targets (the job's type-3 target carries the index).
    fn job_portal(&self, index: u16) -> Option<PortalObject> {
        let job = self.figure(index)?.job;
        if job.target.kind != 3 {
            return None;
        }
        self.portals.get(usize::from(job.target.index)).copied()
    }

    /// Whether figure `index` stands inside the ring of the portal its job 102 targets.
    fn in_portal_ring(&self, index: u16) -> bool {
        let (Some(portal), Some(figure)) = (self.job_portal(index), self.figure(index)) else {
            return false;
        };
        let dx = f32::from(figure.cell.x.abs_diff(portal.cell.x));
        let dy = f32::from(figure.cell.y.abs_diff(portal.cell.y));
        dx * dx + dy * dy <= PORTAL_RING_CELLS * PORTAL_RING_CELLS
    }

    /// Raise the change-map request of the portal figure `index`'s job 102 targets, for the
    /// figure's owner (a portal id of 0 does nothing).
    fn raise_portal_change(&mut self, index: u16) {
        let (Some(portal), Some(player)) =
            (self.job_portal(index), self.figure(index).map(|f| f.owner))
        else {
            return;
        };
        if portal.portal_id != 0 {
            self.map_change = Some(MapChange {
                portal_id: portal.portal_id,
                player,
            });
        }
    }

    /// Take the player's state out of this world for a map change: the avatar figure, the
    /// player's **heroes**, the purse, backpack, experience, ability slots, kill counters, rune
    /// board, hero records, memorised spells and the bind points. The map's own
    /// state (the other figures, the buildings, the grid, and the player slot's RTS state - the
    /// stock, the rune power, the army level and the upgrades) stays, so the caller can keep this
    /// world as the map's platform dump. `None` when the player has no avatar.
    ///
    /// Who travels is the player database's hero block, not ownership: only a figure the player
    /// has a **hero slot** for (`heroes.summoned`) is rebuilt on the next platform
    /// (CAMPAIGN-01-12: "the engine re-creates the hero from its player record"). Ordinary units
    /// the scripts hand to the player - Greyfell's seven Order knights are the owner's example -
    /// are map figures and stay with their map's dump, as a unit given by a script never carries
    /// a hero record; so does a summon without a slot (a spell's creature) and a civilian worker.
    /// A dead figure stays in the old map, and one still waiting inside a monument
    /// (`RESERVED_ONLY`) keeps its slot. A rune hero keeps its player hero slot so the next
    /// platform maps the slot to the carried figure.
    pub fn take_player_carry(&mut self, player: u16) -> Option<PlayerCarry> {
        let avatar = self.avatar_of(player)?;
        let figure = self.take_figure(avatar)?;
        // **No hero figure crosses** (r63 item 3). A hero becomes a figure only through the
        // summon - message 0x1F50, `FUN_006261B0` -> template 0x00624D70, the template's only
        // caller in the binary - and the map dump `0x15` keeps five hero figures per player *per
        // map* (HERO-01-10). Nothing on the arrival path creates one, so a summoned hero stays
        // with its map (its dump restores it on a revisit) and the next map's player summons it
        // from the rune board, which crosses in the player database below.
        let carry = PlayerCarry {
            player,
            figure,
            name: self.player_name.clone(),
            inventory: self.loot.inventory(player).cloned(),
            copper: self.loot.copper(player),
            progress: self.xp.hero(player),
            abilities: self.xp.abilities(player).map(<[[u8; 3]]>::to_vec),
            kills: self.xp.kill_counts(player).collect(),
            board: self.heroes.boards.get(&player).copied(),
            equipment: self
                .heroes
                .equipment
                .iter()
                .filter(|((o, _), _)| *o == player)
                .map(|((_, c), items)| (*c, *items))
                .collect(),
            memory: self
                .heroes
                .memory
                .iter()
                .filter(|((o, _), _)| *o == player)
                .map(|((_, c), memory)| (*c, *memory))
                .collect(),
            heroes: self
                .heroes
                .records
                .iter()
                .filter(|((o, _), _)| *o == player)
                .map(|((_, slot), record)| (*slot, record.clone()))
                .collect(),
            merchant_goods: (!self.trade.is_pristine()).then(|| self.trade.all_goods().clone()),
            bind_points: std::mem::take(&mut self.bind_points),
            stats: self.player_stats.get(player).cloned(),
        };
        Some(carry)
    }

    /// Put a player's state into this world on arrival (CAMPAIGN-01-12): the avatar figure is
    /// placed at `arrival` in the lowest free slot and stands idle; the purse, backpack,
    /// experience, abilities, rune board, hero records, spells and bind points are set. The RTS
    /// state stays the map's own (r63, O5-23, final-fix12): the arrival's dump holds its stock,
    /// rune power, army level and upgrades, and a first visit starts from the map's scripts.
    /// Returns the avatar's slot, `None` when the figure table is full.
    ///
    /// The avatar keeps the arrival cell when it is a standing place; a bind point's own cell is
    /// blocked by its stone, so the free-place search (0x0074E9A0) moves it to the ring around it.
    /// **Heroes do not arrive with it** (r63 item 3): the rune board and the hero records cross in
    /// the player database and the player summons a hero on the new map (0x1F50). The companion
    /// list stays for the callers that build one; the engine's carry path does not fill it.
    pub fn give_player_carry(&mut self, carry: PlayerCarry, arrival: Cell) -> Option<u16> {
        let PlayerCarry {
            player,
            mut figure,
            name,
            inventory,
            copper,
            progress,
            abilities,
            kills,
            board,
            equipment,
            memory,
            heroes,
            merchant_goods,
            bind_points,
            stats,
        } = carry;
        figure.cell = arrival;
        figure.destination = arrival;
        // A death whose active bind point lay on another map arrives here: the carried avatar is
        // still dead, and this is its rebirth (CAMPAIGN-01-16b) - the same refill the local
        // placement makes (01-16, ours).
        let was_dead = figure.has_flag(figure_flags::DEAD);
        figure.flags &= !(figure_flags::DEAD | figure_flags::HAS_LOOT | figure_flags::AGGROED);
        figure.hate = Default::default();
        figure.next_job = JobRecord::default();
        figure.path_code = crate::direction::PathCode::default();
        figure.path_direction = crate::direction::Direction::default();
        figure.path_wish = 0;
        figure.path_wait = 0;
        if was_dead {
            figure.stats.life.used = 0;
            figure.stats.mana.used = 0;
            figure.stats.stamina.used = 0;
            figure.corpse = None;
        }
        let slot = self.free_slot()?;
        self.insert(slot, figure);
        if let Some(cell) =
            self.free_standing_near_except(arrival, 0, self.rules.bind_search_radius, slot)
        {
            if let Some(f) = self.figure_mut(slot) {
                f.cell = cell;
                f.destination = cell;
            }
        }
        self.start_idle(slot);
        // The avatar itself never follows a companion.
        if let Some(f) = self.figure_mut(slot) {
            f.master = 0;
            f.flags &= !figure_flags::FOLLOW;
        }
        if let Some(inventory) = inventory {
            self.loot.set_inventory(player, inventory);
        }
        self.loot.set_copper(player, copper);
        if let Some(progress) = progress {
            self.xp.set_hero(player, progress);
        }
        if let Some(abilities) = abilities {
            self.xp.set_abilities(player, abilities);
        }
        for (unit, count) in kills {
            self.xp.set_kills(player, unit, count);
        }
        if let Some(board) = board {
            self.heroes.boards.insert(player, board);
        }
        for (character, items) in equipment {
            self.heroes.equipment.insert((player, character), items);
        }
        for (character, memory) in memory {
            self.heroes.memory.insert((player, character), memory);
        }
        for (hero_slot, record) in heroes {
            self.heroes.records.insert((player, hero_slot), record);
        }
        if let Some(goods) = merchant_goods {
            self.trade.set_goods(goods);
        }
        // The placement 0x006BA730 finds or creates the statistics record and writes the lobby
        // team; the counters are the game's, carried from the old map (SAVE-01-T29).
        if let Some(stats) = stats {
            self.player_stats.set(player, stats);
        }
        self.start_player_stats(player);
        // The RTS state is not carried (r63, O5-23, final-fix12): the stock, the rune power, the
        // army level, the upgrade lists, the production counters and the bank flags are the
        // player slot of the **map's** own `0x15` record (RTS-01-178, SAVE-01-13) - restored above
        // from the destination's dump, or a first visit's own fresh state (power 10000/10000,
        // 0x006A1820). The player database has no such field (SAVE-01-15).
        if player == crate::avatar::HERO_OWNER {
            self.bind_points = bind_points;
        } else {
            self.foreign_bind_points.insert(player, bind_points);
        }
        self.player_name = name;
        Some(slot)
    }

    /// The player database's hero name (the engine's hero block name, SAVE-01-T17): set once the
    /// shell resolved it (a typed name, a loaded save's, a template's) and carried across a map
    /// change by [`PlayerCarry::name`].
    pub fn player_name(&self) -> &str {
        &self.player_name
    }

    /// Set the player's display name (the shell's resolved hero name).
    pub fn set_player_name(&mut self, name: impl Into<String>) {
        self.player_name = name.into();
    }

    /// The avatar teleports inside the map (command `0xFF8`, `0x00727760`, CAMPAIGN-01-14): it is
    /// put on the free standing place nearest `target` (the placement search 0x0074E9A0), its job
    /// is cancelled with job 3 and it stands idle; the teleport effect 0x1C plays on it. The
    /// caller raises event 0x33 (the script's `AvatarLocalTeleport`), which is what companions'
    /// `Umspawn` chains wait for. `None` when the player has no avatar or no standing place is
    /// near the target.
    pub fn teleport_player(&mut self, player: u16, target: Cell) -> Option<Cell> {
        let avatar = self.avatar_of(player)?;
        let cell =
            self.free_standing_near_except(target, 0, self.rules.bind_search_radius, avatar)?;
        if let Some(f) = self.figure_mut(avatar) {
            f.cell = cell;
            f.destination = cell;
            f.flags &= !(figure_flags::AGGROED
                | figure_flags::RETREATING
                | figure_flags::NO_WAY_TO_TARGET
                | figure_flags::IS_SWAPPING
                | figure_flags::WALK_JOB_WAIT);
            f.next_job = JobRecord::default();
            f.path_code = crate::direction::PathCode::default();
            f.path_direction = crate::direction::Direction::default();
            f.path_wish = 0;
            f.path_wait = 0;
        }
        self.clear_route(avatar);
        self.start_idle(avatar);
        self.add_visual_effect(
            TELEPORT_EFFECT,
            0,
            EffectAt::Figure(avatar),
            EffectAt::Figure(avatar),
            30,
        );
        Some(cell)
    }

    /// A mod's per-figure teleport (`SFSF.Figure.Teleport`, the plugin's `figureTeleportTo`): the
    /// figure is put on the nearest free standing cell to `near` - the engine's placement search
    /// 0x0074E9A0 with its ring range `{0, 10}` (the avatar teleport's, `bind_search_radius`),
    /// the figure's own cell not counting as taken - its job is cancelled with job 3 and it
    /// stands idle, as [`World::teleport_player`] resets the avatar. `None` when the figure is
    /// gone or nothing within the rings is free. No effect: the plugin's engine function plays
    /// none either.
    pub fn teleport_figure(&mut self, index: u16, near: Cell) -> Option<Cell> {
        self.figure(index)?;
        let cell = self.free_standing_near_except(near, 0, self.rules.bind_search_radius, index)?;
        if let Some(f) = self.figure_mut(index) {
            f.cell = cell;
            f.destination = cell;
            f.flags &= !(figure_flags::AGGROED
                | figure_flags::RETREATING
                | figure_flags::NO_WAY_TO_TARGET
                | figure_flags::IS_SWAPPING
                | figure_flags::WALK_JOB_WAIT);
            f.next_job = JobRecord::default();
            f.path_code = crate::direction::PathCode::default();
            f.path_direction = crate::direction::Direction::default();
            f.path_wish = 0;
            f.path_wait = 0;
        }
        self.clear_route(index);
        self.start_idle(index);
        Some(cell)
    }

    /// Where a new campaign's avatar is placed: [`crate::campaign_start_cell`] (SCRIPT-01-14),
    /// then the nearest free standing cell to it, as every avatar placement searches
    /// (0x0074E9A0, any sector). On Greyfell the start cell (69,265) is free and kept; on
    /// `P101_Mirraw_Thur` the cell in front of the start monument and on `P201_Blackwater_Coast`
    /// the bindstone's own cell are not standing cells, and an avatar put there could never walk
    /// (lane walk-r37). `None` when the map names no start or nothing near it is free.
    pub fn campaign_start_place(&self, doc: &MapDocument) -> Option<Cell> {
        // An add-on map without a start monument starts the avatar on its default arrival
        // (SCRIPT-01-60), not on the first bindstone.
        let monument = doc
            .views
            .world_objects
            .iter()
            .any(|o| o.object_type == crate::avatar::START_MONUMENT_TYPE);
        let cell = match self.default_arrival {
            Some(cell) if self.platform >= ADDON_PLATFORMS && !monument => Some(cell),
            _ => crate::campaign_start_cell(doc, self.grid.size()),
        }
        .filter(|c| c.x < self.grid.size() && c.y < self.grid.size())?;
        self.free_standing_near(cell, 0, self.rules.bind_search_radius)
    }

    /// The nearest free standing cell to `centre`, searched outward in square rings from
    /// `first_ring` to `radius`: walkable, not a work-marked field and not held by a live figure.
    /// `None` when the ring search finds nothing.
    pub fn free_standing_near(&self, centre: Cell, first_ring: u16, radius: u16) -> Option<Cell> {
        self.free_standing_near_except(centre, first_ring, radius, u16::MAX)
    }

    /// [`World::free_standing_near`] ignoring the figure in `except` (the avatar looking for its
    /// own arrival cell).
    fn free_standing_near_except(
        &self,
        centre: Cell,
        first_ring: u16,
        radius: u16,
        except: u16,
    ) -> Option<Cell> {
        let occupants = self.occupants(except);
        let size = i32::from(self.grid.size());
        let last = i32::from(radius);
        for ring in i32::from(first_ring)..=last {
            for dy in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs().max(dy.abs()) != ring {
                        continue;
                    }
                    let (x, y) = (i32::from(centre.x) + dx, i32::from(centre.y) + dy);
                    if x < 0 || y < 0 || x >= size || y >= size {
                        continue;
                    }
                    let cell = Cell::new(x as u16, y as u16);
                    let Some(c) = self.grid.cell(cell) else {
                        continue;
                    };
                    if c.path_bits == 0
                        || c.flags
                            & (crate::map::cell_flags::WORK | crate::map::cell_flags::BLOCKED)
                            != 0
                    {
                        continue;
                    }
                    if occupants.contains_key(&cell) {
                        continue;
                    }
                    return Some(cell);
                }
            }
        }
        None
    }

    /// The engine's site check for a special object (0x006B9B50): every cell of the object's
    /// footprint mask (any non-empty bit, rotated 0) must be free of the building-field, blocked,
    /// figure, object (`0x36`) and work (`0x100`) flags. Without footprint tables only the
    /// anchor is tested.
    fn bindstone_site_free(&self, at: Cell) -> bool {
        const REFUSED: u16 = crate::map::cell_flags::BUILDING_FIELD
            | crate::map::cell_flags::BLOCKED
            | crate::map::cell_flags::FIGURE
            | crate::map::cell_flags::OBJECT
            | crate::map::cell_flags::WORK;
        let free = |cell: Cell| self.grid.cell(cell).is_some_and(|c| c.flags & REFUSED == 0);
        let Some(shape) = self
            .rts
            .footprints
            .as_deref()
            .and_then(|c| c.objects.get(&BINDSTONE_OBJECT))
        else {
            return free(at);
        };
        let size = i32::from(self.grid.size());
        shape.mask(0).cells().all(|(dx, dy, _)| {
            let (x, y) = (i32::from(at.x) + dx, i32::from(at.y) + dy);
            x < 0 || y < 0 || x >= size || y >= size || free(Cell::new(x as u16, y as u16))
        })
    }

    /// `CGdsAddBindPoint{X,Y}` through the sim command `0xFFF` (0x00757010, CAMPAIGN-01-17): a
    /// bindstone object (`0x301`) is created **at exactly `(x, y)`** when the footprint check
    /// (0x006B9B50) passes, and gets an empty slot; nothing near is searched (the 61 x 61 of the
    /// engine's check is the footprint raster's window, not a scan; corrected by sim-r38 F7). It does
    /// **not** write the player's bind-point list; claiming the stone does (CAMPAIGN-01-15).
    /// Returns the object id and the cell; `None` when the footprint is not free or the object
    /// table is full.
    pub fn spawn_bindstone(&mut self, at: Cell) -> Option<(u16, Cell)> {
        if !self.bindstone_site_free(at) {
            return None;
        }
        let cell = at;
        let mut id = self.rts.objects.last_id;
        let mut found = None;
        for _ in 0..u16::MAX {
            id = id.checked_add(1).unwrap_or(1);
            if id != 0 && !self.rts.objects.used.contains(&id) {
                found = Some(id);
                break;
            }
        }
        let id = found?;
        self.rts.objects.used.insert(id);
        self.rts.objects.last_id = id;
        let special = SpecialObject {
            id,
            kind: BINDSTONE_OBJECT,
            cell,
            angle: 0,
            capacity: 1,
        };
        if let Some(footprints) = self.rts.footprints.clone() {
            crate::footprint::add_object(&mut self.grid, &footprints, cell, BINDSTONE_OBJECT, 0);
        } else {
            self.grid.or_flags(cell, crate::map::cell_flags::OBJECT);
        }
        self.rts.objects.specials.push(special);
        self.rts.monuments.insert(
            id,
            crate::rts::Monument::placed_with(&special, self.rules.slot_timer),
        );
        Some((id, cell))
    }
}

/// The named places of one map: the entries of its chunk `0x37`, which the bind-point window
/// uses to name a bindstone (`UI-01-72`, `CUiMonument` opener `0x009E5EE0`, lookup `0x009E70D0`).
///
/// A bind point takes the **first** entry whose cell is within [`BindLabels::REACH`] of the bind
/// point's cell by the engine's octagonal distance `max + (min * 13 >> 5)`; the label is that
/// entry's text id. Entries are kept in `(x, y)` order (the engine's ordered set).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BindLabels {
    entries: Vec<(u16, u16, u16)>,
}

impl BindLabels {
    /// An entry within this distance of a bind point names it (the engine tests `< 3`).
    pub const REACH: u16 = 3;

    /// Build from `(x, y, text id)` entries (chunk `0x37`'s `{u16, u16, u32}` records, the text id
    /// read as the low 16 bits the lookup stores).
    pub fn new(entries: impl IntoIterator<Item = (u16, u16, u16)>) -> Self {
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_by_key(|&(x, y, _)| (x, y));
        Self { entries }
    }

    /// The octagonal distance the lookup measures.
    pub fn distance(a: (u16, u16), b: (u16, u16)) -> u16 {
        let dx = a.0.abs_diff(b.0);
        let dy = a.1.abs_diff(b.1);
        let (hi, lo) = if dx < dy { (dy, dx) } else { (dx, dy) };
        hi.wrapping_add(u16::try_from((u32::from(lo) * 13) >> 5).unwrap_or(u16::MAX))
    }

    /// The text id naming the bind point at `cell`, `None` when no entry is within reach.
    pub fn text_id_at(&self, cell: (u16, u16)) -> Option<u16> {
        self.entries
            .iter()
            .find(|&&(x, y, _)| Self::distance(cell, (x, y)) < Self::REACH)
            .map(|&(_, _, text)| text)
    }

    /// Whether the map names no place.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::job::JobTable;
    use crate::map::MapGrid;

    fn world() -> World {
        let doc = sf_assets::DesDocument::parse(
            b"[JobData]
{
	J0 = 0
}
",
        )
        .unwrap();
        World::new(MapGrid::flat(32), JobTable::from_des(&doc).unwrap())
    }

    #[test]
    fn a_map_files_number_prefix_is_not_part_of_its_name() {
        // The install's file numbering: digits, and capitals after them (`008NP`); a campaign's
        // own folder or a free-game name is not a number and stays.
        assert!(map_name_prefix("000", "Greyfell"));
        assert!(map_name_prefix("P101", "Mirraw_Thur"));
        assert!(map_name_prefix("008NP", "stoneblade_mountain"));
        assert!(!map_name_prefix("Coop", "01_rpg"));
        assert!(!map_name_prefix("SotP-The", "Barrens"));
        assert!(!map_name_prefix("P", "named"), "no digit is not a number");
        assert!(!map_name_prefix("", "named"));
        assert!(!map_name_prefix("000", ""));
    }

    #[test]
    fn a_bind_point_is_added_once_and_the_last_one_is_active() {
        let mut w = world();
        w.platform = 63;
        assert!(w.add_bind_point(BindPoint::at(63, Cell::new(62, 249))));
        assert!(!w.add_bind_point(BindPoint::at(63, Cell::new(62, 249))));
        assert!(w.add_bind_point(BindPoint::at(63, Cell::new(187, 293))));
        assert_eq!(
            w.active_bind_point(),
            Some(BindPoint::at(63, Cell::new(187, 293)))
        );
        // The active point is the list's last entry **on any map** (CAMPAIGN-01-13, 0x0064FC40
        // reads the player record's one point): a stone claimed on another platform is active.
        assert!(w.add_bind_point(BindPoint::at(1, Cell::new(131, 116))));
        assert_eq!(
            w.active_bind_point(),
            Some(BindPoint::at(1, Cell::new(131, 116)))
        );
    }

    #[test]
    fn a_death_with_the_stone_on_another_map_asks_for_that_map() {
        // CAMPAIGN-01-16b: the 0x1F94 receiver compares the active point's platform with the
        // player's (0x00650980) and sends 0x1F77 instead of placing the avatar here. The cell
        // of the other map is never a target of this world.
        let mut w = world();
        w.platform = 102;
        w.map_start = Some(Cell::new(370, 119));
        let hero = w.spawn_figure(0, Cell::new(111, 104), 1).unwrap();
        w.add_bind_point(BindPoint::at(101, Cell::new(47, 66)));
        assert_eq!(
            w.active_bind_point(),
            Some(BindPoint::at(101, Cell::new(47, 66)))
        );
        assert_eq!(
            w.respawn_target(),
            None,
            "another platform's cell is not a cell of this map"
        );
        assert_eq!(
            w.respawn_map_change(1),
            Some(BindPoint::at(101, Cell::new(47, 66)))
        );
        w.deal_damage(0, hero, 0x7FFF);
        let mut planner = crate::world::GridPlanner;
        w.step(&mut planner);
        assert!(w.request_respawn(1));
        w.step(&mut planner);
        assert_eq!(
            w.take_respawn_map_changes(),
            vec![(1, BindPoint::at(101, Cell::new(47, 66)))]
        );
        assert!(
            w.take_respawned().is_empty(),
            "nothing is placed on this map"
        );
        assert!(
            w.figure(hero).unwrap().has_flag(figure_flags::DEAD),
            "the avatar travels dead and is revived on the point's map"
        );
        // The last entry is on this map again: the death is a local placement there.
        w.add_bind_point(BindPoint::at(102, Cell::new(20, 20)));
        assert_eq!(w.respawn_target(), Some(Cell::new(20, 20)));
        assert_eq!(w.respawn_map_change(1), None);
        assert_eq!(w.respawn_player(1), Some(Cell::new(20, 20)));
        assert!(!w.figure(hero).unwrap().has_flag(figure_flags::DEAD));
    }

    #[test]
    fn a_portal_order_is_job_102_at_the_portal_cell() {
        let mut w = world();
        w.portals.push(PortalObject {
            cell: Cell::new(10, 10),
            angle: 0,
            portal_id: 1117,
        });
        assert_eq!(w.portal_at(Cell::new(10, 10)), Some(0));
        // A click beside the portal picks it, inside its 4-world-unit select radius (2.86 cells
        // at CELL_SIZE 1.4) and not outside it (r63, item 14).
        assert_eq!(w.portal_near(Cell::new(11, 11), 4.0 / 1.4), Some(0));
        assert_eq!(w.portal_near(Cell::new(12, 12), 4.0 / 1.4), Some(0));
        assert_eq!(w.portal_near(Cell::new(13, 10), 4.0 / 1.4), None);
        let hero = w.spawn_figure(0, Cell::new(3, 3), 1).unwrap();
        assert!(w.order_use_portal(hero, 0));
        let f = w.figure(hero).unwrap();
        assert_eq!(f.next_job.id, WALK_TO_PORTAL);
        assert_eq!(f.next_job.target.kind, 3);
        assert_eq!(f.next_job.walk_to, (10, 10));
    }

    #[test]
    fn the_carry_keeps_the_purse_the_progress_and_the_bind_points() {
        let mut w = world();
        w.platform = 63;
        let hero = w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        w.loot.set_copper(1, 4711);
        w.xp.set_hero(
            1,
            crate::experience::HeroProgress {
                level: 3,
                xp: 100,
                stat_points: 2,
                ability_points: 4,
            },
        );
        w.add_bind_point(BindPoint::at(63, Cell::new(62, 249)));
        let carry = w.take_player_carry(1).unwrap();
        assert_eq!(carry.copper, 4711);
        assert_eq!(carry.progress.unwrap().level, 3);
        assert!(w.figure(hero).is_none(), "the avatar left the old map");
        assert!(w.bind_points.is_empty(), "the list travels with the player");
        let mut next = world();
        next.platform = 1;
        let slot = next.give_player_carry(carry, Cell::new(114, 23)).unwrap();
        assert_eq!(next.figure(slot).unwrap().cell, Cell::new(114, 23));
        assert_eq!(next.loot.copper(1), 4711);
        assert_eq!(next.xp.hero(1).unwrap().level, 3);
        assert_eq!(
            next.active_bind_point(),
            Some(BindPoint::at(63, Cell::new(62, 249)))
        );
    }

    /// Only the travelling player's account crosses a change; another player's stock on the
    /// The goods stay with the map (r63, the owner's row "Resources carry over between maps":
    /// the original resets them on a new map). The RTS stock is the map's - it is in the map's own
    /// save/dump (SAVE-01-13) and the new map starts from its dump or from its scripts - while
    /// the player database holds the purse (`copper`), the inventory, the hero records and the
    /// bind points. Before r63 `PlayerCarry` carried the travelling player's stock entry, so a
    /// change kept the old map's goods.
    #[test]
    fn goods_stay_with_the_map_they_were_gathered_on() {
        let mut w = world();
        w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        w.rts.stocks.get_mut(1).add(0, crate::rts::good::WOOD, 70);
        let carry = w.take_player_carry(1).unwrap();
        let mut next = world();
        next.rts.stocks.get_mut(1).add(0, crate::rts::good::WOOD, 1);
        next.give_player_carry(carry, Cell::new(6, 6)).unwrap();
        assert_eq!(
            next.rts.stocks.get(1).amount(0, crate::rts::good::WOOD),
            1,
            "the arrival map keeps its own stock; the old map's 70 did not cross"
        );
    }

    /// The rune power is the map's like the goods and the army level (final-fix12, owner 11-24):
    /// the pair is the player slot's `+0x17D`/`+0x181` (RTS-01-178) in the map's own `0x15`
    /// record (SAVE-01-13), and the player database carries no such field (SAVE-01-15). Before,
    /// `PlayerCarry::power` wrote the old map's pair over the destination dump, so a map change
    /// kept a rune power spent on the map left.
    #[test]
    fn rune_power_stays_with_the_map_it_was_spent_on() {
        let mut w = world();
        w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        w.rts
            .power
            .insert(1, (3_000, crate::rts::monument::POWER_MAX));
        let carry = w.take_player_carry(1).unwrap();
        assert_eq!(
            w.rts.power_of(1),
            (3_000, crate::rts::monument::POWER_MAX),
            "the map left keeps its own spent pair"
        );
        let mut first_visit = world();
        first_visit
            .give_player_carry(carry, Cell::new(6, 6))
            .unwrap();
        assert_eq!(
            first_visit.rts.power_of(1),
            (
                crate::rts::monument::POWER_MAX,
                crate::rts::monument::POWER_MAX
            ),
            "a first visit starts at the engine's full pair (10000/10000, 0x006A1820)"
        );
        // A revisit: the destination's dump holds its own spent pair, and the map left does not
        // write over it.
        let mut source = world();
        source.spawn_figure(0, Cell::new(1, 1), 1).unwrap();
        source.rts.power.insert(1, (2_000, 9_000));
        let carry = source.take_player_carry(1).unwrap();
        let mut revisit = world();
        revisit.rts.power.insert(1, (7_500, 9_000));
        revisit.give_player_carry(carry, Cell::new(2, 2)).unwrap();
        assert_eq!(
            revisit.rts.power_of(1),
            (7_500, 9_000),
            "the revisited map keeps the pair its own dump restored"
        );
    }

    /// O5-23: the army level (the headquarters' Upgrade button) and the building-upgrade list
    /// are the map's: a change of map does not carry them, the arrival map keeps its own.
    #[test]
    fn upgrades_stay_with_the_map_they_were_bought_on() {
        let mut w = world();
        w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        w.rts.army_level.insert((1, 0), 4);
        w.rts.upgrades.entry(1).or_default().insert(7, 1);
        let carry = w.take_player_carry(1).unwrap();
        let mut next = world();
        next.give_player_carry(carry, Cell::new(6, 6)).unwrap();
        assert_eq!(next.army_level_of(1, 0), 0, "the army level stays behind");
        assert!(!next.holds_upgrade(1, 7), "the upgrade list stays behind");
        assert_eq!(w.army_level_of(1, 0), 4, "the old map keeps its own");
    }

    /// STATS-TRAVEL: the statistics are the game's, not the map's. The counters cross a change
    /// and the arrival's placement (0x006BA730) writes the lobby team again, also for a player
    /// whose old map held no record at all.
    #[test]
    fn the_statistics_cross_a_map_change_with_the_players_team() {
        let mut w = world();
        w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        w.start_player_stats(1);
        w.player_stats.of(1).created_units = 7;
        let carry = w.take_player_carry(1).unwrap();
        let mut next = world();
        next.give_player_carry(carry, Cell::new(6, 6)).unwrap();
        let s = next.player_stats.get(1).cloned().unwrap_or_default();
        assert_eq!(
            (s.created_units, s.lobby_team),
            (7, 100),
            "counters and team arrive"
        );
        let mut bare = world();
        bare.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        let carry = bare.take_player_carry(1).unwrap();
        let mut next = world();
        next.give_player_carry(carry, Cell::new(6, 6)).unwrap();
        assert_eq!(
            next.player_stats.get(1).map(|s| s.lobby_team),
            Some(100),
            "an arrival creates the record like the placement"
        );
    }

    /// The merchants' goods cross a change with the player: a trade made on the map left stands
    /// when a map built afresh (a revisit) takes the carry (r42; ITEM-01-4).
    #[test]
    fn a_trade_survives_the_change_to_a_map_built_afresh() {
        let mut catalog = crate::trade::TradeCatalog::default();
        catalog.insert_goods(5, 100, 3);
        catalog.insert_goods(5, 101, 1);
        let catalog = std::sync::Arc::new(catalog);
        let mut w = world();
        w.trade.install(catalog.clone());
        w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        assert!(w.trade.is_pristine());
        assert!(w.take_player_carry(1).unwrap().merchant_goods.is_none());
        let mut w = world();
        w.trade.install(catalog.clone());
        w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        // The player bought two of item 100 and sold a 102.
        let mut traded = w.trade.all_goods().clone();
        traded.entry(5).or_default().insert(100, 1);
        traded.entry(5).or_default().insert(102, 1);
        w.trade.set_goods(traded.clone());
        let carry = w.take_player_carry(1).unwrap();
        let mut next = world();
        next.trade.install(catalog);
        assert_ne!(
            *next.trade.all_goods(),
            traded,
            "a fresh map starts from the tables"
        );
        next.give_player_carry(carry, Cell::new(6, 6)).unwrap();
        assert_eq!(*next.trade.all_goods(), traded);
        assert_eq!(next.trade.count(5, 100), 1);
        assert_eq!(next.trade.count(5, 102), 1);
    }
    #[test]
    fn the_avatar_respawns_at_the_active_bind_point() {
        let mut w = world();
        w.platform = 63;
        let hero = w.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
        w.add_bind_point(BindPoint::at(63, Cell::new(5, 5)));
        w.deal_damage(0, hero, 0x7FFF);
        let cell = w.respawn_player(1).unwrap();
        assert_eq!(cell, Cell::new(5, 5));
        let f = w.figure(hero).unwrap();
        assert!(!f.has_flag(figure_flags::DEAD));
        assert_eq!(f.stats.life.current(), i32::from(f.stats.life.max()));
    }

    /// The placement takes any sector (0x0074E9A0 called with 0xFFFF): an avatar that died in
    /// another walk sector than its bind point still comes back (lane walk-r37: three campaign
    /// maps kept a dead avatar forever).
    #[test]
    fn the_avatar_respawns_across_walk_sectors() {
        let mut w = world();
        w.platform = 63;
        let hero = w.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
        w.add_bind_point(BindPoint::at(63, Cell::new(5, 5)));
        // The bind point's ring lies in a sector of its own.
        for y in 0..12 {
            for x in 0..12 {
                assert!(w.grid.set_dynamic(Cell::new(x, y), 0, 77, 0xFF));
            }
        }
        assert_ne!(
            w.grid.sector(Cell::new(5, 5)),
            w.grid.sector(Cell::new(20, 20))
        );
        w.deal_damage(0, hero, 0x7FFF);
        let xp_before = w.xp.hero(1).map(|p| p.xp);
        assert_eq!(w.respawn_player(1), Some(Cell::new(5, 5)));
        // Without a level table the penalty is nothing; with one it is the span's 5%
        // (experience.rs tests); the respawn never raises the total.
        assert!(w.xp.hero(1).map(|p| p.xp) <= xp_before);
        assert!(!w.figure(hero).unwrap().has_flag(figure_flags::DEAD));
    }

    #[test]
    fn a_dead_avatar_queues_the_respawn_after_the_engine_heartbeat() {
        // CAMPAIGN-01-16: the death opens the player's respawn entry due at death + 200
        // (0x00758E00), and the heartbeat places nothing until the app answers.
        let mut w = world();
        w.platform = 63;
        let hero = w.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
        w.add_bind_point(BindPoint::at(63, Cell::new(5, 5)));
        w.deal_damage(0, hero, 0x7FFF);
        let mut planner = crate::world::GridPlanner;
        w.step(&mut planner);
        let pending = w.pending_respawns().to_vec();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].player, 1);
        assert!(!pending[0].requested);
        assert_eq!(pending[0].due, w.tick + w.rules.respawn_heartbeat_ticks);
        assert!(
            w.take_respawned().is_empty(),
            "the heartbeat places nothing"
        );
        assert!(w.figure(hero).unwrap().has_flag(figure_flags::DEAD));
        // The heartbeat raises its notice every 200 ticks and re-arms itself.
        for _ in 0..w.rules.respawn_heartbeat_ticks {
            w.step(&mut planner);
        }
        assert_eq!(w.take_respawn_notices(), vec![1]);
        assert_eq!(
            w.pending_respawns()[0].due,
            w.tick + w.rules.respawn_heartbeat_ticks
        );
        assert!(w.take_respawned().is_empty());
    }

    #[test]
    fn the_screen_close_makes_the_respawn_due_and_the_next_tick_places_the_avatar() {
        // Command 0xFF1 only re-times the entry; the placement is the world's next pass.
        let mut w = world();
        w.platform = 63;
        let hero = w.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
        w.add_bind_point(BindPoint::at(63, Cell::new(5, 5)));
        w.deal_damage(0, hero, 0x7FFF);
        let mut planner = crate::world::GridPlanner;
        w.step(&mut planner);
        assert!(w.request_respawn(1));
        assert!(
            w.take_respawned().is_empty(),
            "not the frame of the request"
        );
        w.step(&mut planner);
        assert_eq!(w.take_respawned(), vec![(1, Cell::new(5, 5))]);
        assert!(
            w.pending_respawns().is_empty(),
            "the entry ends with the placement"
        );
        let f = w.figure(hero).unwrap();
        assert!(!f.has_flag(figure_flags::DEAD));
        assert!(f.corpse.is_none(), "the rest pose is dropped");
        assert_eq!(f.stats.life.current(), i32::from(f.stats.life.max()));
    }

    #[test]
    fn the_map_start_is_the_respawn_point_without_a_bind_point() {
        // CAMPAIGN-01-16: the map's first start point is the fallback (the initial bind point,
        // 01-04).
        let mut w = world();
        w.platform = 63;
        w.map_start = Some(Cell::new(3, 4));
        let hero = w.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
        w.deal_damage(0, hero, 0x7FFF);
        assert_eq!(w.respawn_target(), Some(Cell::new(3, 4)));
        assert_eq!(w.respawn_player(1), Some(Cell::new(3, 4)));
        assert!(!w.figure(hero).unwrap().has_flag(figure_flags::DEAD));
    }

    #[test]
    fn the_hero_keeps_the_purse_and_the_progress_through_a_death() {
        let mut w = world();
        w.platform = 63;
        let hero = w.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
        w.add_bind_point(BindPoint::at(63, Cell::new(5, 5)));
        w.loot.set_copper(1, 4711);
        w.xp.set_hero(
            1,
            crate::experience::HeroProgress {
                level: 3,
                xp: 100,
                stat_points: 2,
                ability_points: 4,
            },
        );
        w.deal_damage(0, hero, 0x7FFF);
        assert!(w.respawn_player(1).is_some());
        assert_eq!(w.loot.copper(1), 4711, "no copper fee");
        assert_eq!(w.xp.hero(1).unwrap().level, 3, "no experience loss");
        assert_eq!(w.xp.hero(1).unwrap().xp, 100);
    }

    /// CAMPAIGN-01-12 (r63 item 3): the player database's hero block crosses - records, board,
    /// worn set, memory - but **no hero figure does**. A hero is a figure only through the summon
    /// (0x1F50, template 0x624D70's only caller), and its map's dump keeps it; the next map's
    /// player summons it again. A script-handed unit (Greyfell's Order knights), a summon without
    /// a hero slot and a worker stay with their map.
    #[test]
    fn heroes_stay_with_their_map_and_only_the_board_crosses() {
        let mut w = world();
        w.platform = 63;
        let avatar = w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        let hero = w.spawn_figure(0, Cell::new(6, 5), 1).unwrap();
        w.figure_mut(hero).unwrap().job.task = crate::heroes::KIND_HERO;
        w.heroes.summoned.insert((1, 0), hero);
        let summon = w.spawn_figure(5, Cell::new(7, 5), 1).unwrap();
        w.figure_mut(summon).unwrap().master = hero;
        w.figure_mut(summon).unwrap().flags |= figure_flags::FOLLOW;
        // A unit a script handed to the player (`ChangeOwner{Owner = OwnerPlayer}`): owner 1,
        // no hero slot - Greyfell's knights.
        let knight = w.spawn_figure(873, Cell::new(9, 5), 1).unwrap();
        w.figure_mut(knight).unwrap().clan = 28;
        let worker = w.spawn_figure(0, Cell::new(8, 5), 1).unwrap();
        w.figure_mut(worker).unwrap().job.task = crate::rts::task::WORKER;
        let carry = w.take_player_carry(1).unwrap();
        assert!(w.figure(avatar).is_none(), "the avatar left");
        assert!(
            w.figure(hero).is_some(),
            "the hero figure stays with its map (the map dump keeps it)"
        );
        assert_eq!(
            w.heroes.summoned.get(&(1, 0)),
            Some(&hero),
            "the old map still knows the summoned hero"
        );
        assert!(w.figure(worker).is_some(), "a worker stays at its building");
        assert!(
            w.figure(knight).is_some(),
            "a script-handed unit has no hero slot and stays on its map"
        );
        assert!(w.figure(summon).is_some(), "a summon without a slot stays");
        let mut next = world();
        next.platform = 1;
        let slot = next.give_player_carry(carry, Cell::new(10, 10)).unwrap();
        assert_eq!(next.figure(slot).unwrap().cell, Cell::new(10, 10));
        assert_eq!(
            next.figures().count(),
            1,
            "the avatar alone arrives; the hero is summoned here"
        );
        assert_eq!(
            next.heroes.summoned.get(&(1, 0)),
            None,
            "nothing is summoned on arrival"
        );
    }

    #[test]
    fn a_local_teleport_puts_the_avatar_at_the_standing_place() {
        let mut w = world();
        w.platform = 63;
        let avatar = w.spawn_figure(0, Cell::new(5, 5), 1).unwrap();
        let cell = w.teleport_player(1, Cell::new(20, 20)).unwrap();
        assert_eq!(cell, Cell::new(20, 20));
        assert_eq!(w.figure(avatar).unwrap().cell, cell);
        assert!(w
            .visual_effects
            .iter()
            .any(|(_, e)| e.kind == TELEPORT_EFFECT && e.target == EffectAt::Figure(avatar)));
    }

    #[test]
    fn the_script_action_spawns_a_bindstone_that_a_claim_turns_into_a_point() {
        let mut w = world();
        w.platform = 63;
        let (object, cell) = w.spawn_bindstone(Cell::new(10, 10)).unwrap();
        assert_eq!(cell, Cell::new(10, 10));
        let slot = w.rts.monuments.get(&object).unwrap();
        assert_eq!(slot.kind, BINDSTONE_OBJECT);
        assert_eq!(slot.owner, 0, "the stone is unclaimed");
        assert!(w.bind_points.is_empty(), "spawning writes no bind point");
        let avatar = w.spawn_figure(0, Cell::new(8, 10), 1).unwrap();
        assert!(w.figure(avatar).is_some());
        w.claim_monument(1, object).unwrap();
        assert_eq!(w.bind_points, vec![BindPoint::at(63, cell)]);
    }

    #[test]
    fn a_bindstone_stands_only_at_the_asked_cell_and_only_when_it_is_free() {
        let mut w = world();
        w.grid
            .or_flags(Cell::new(10, 10), crate::map::cell_flags::BLOCKED);
        assert_eq!(
            w.spawn_bindstone(Cell::new(10, 10)),
            None,
            "no nearby choice"
        );
        assert!(w.rts.monuments.is_empty());
        assert_eq!(
            w.spawn_bindstone(Cell::new(12, 10)).map(|(_, c)| c),
            Some(Cell::new(12, 10))
        );
    }

    #[test]
    fn a_bind_point_takes_the_first_place_within_reach() {
        let labels = BindLabels::new([(187, 293, 28639), (62, 249, 27237), (64, 249, 5)]);
        // The octagonal metric: straight 2 is in, a diagonal of 2 is 2 + (2*13>>5) = 2 -> in,
        // straight 3 is out, a diagonal (2, 3) is 3 + (2*13>>5 = 0) = 3 -> out.
        assert_eq!(BindLabels::distance((10, 10), (12, 12)), 2);
        assert_eq!(BindLabels::distance((10, 10), (13, 10)), 3);
        assert_eq!(BindLabels::distance((10, 10), (12, 13)), 3);
        assert_eq!(BindLabels::distance((0, 0), (10, 10)), 14);
        assert_eq!(labels.text_id_at((187, 295)), Some(28639));
        assert_eq!(labels.text_id_at((62, 249)), Some(27237));
        assert_eq!(labels.text_id_at((190, 293)), None);
        assert!(BindLabels::default().text_id_at((1, 1)).is_none());
    }
}
